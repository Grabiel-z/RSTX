use std::{
    collections::HashMap,
    ops::Range as StdRange,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context, Result, bail};
pub use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionResponse, Diagnostic, DiagnosticSeverity,
    DocumentChanges, InlayHint, NumberOrString, OneOf, Position, Range, TextEdit, Uri,
    WorkspaceEdit,
};
use lsp_types::{GotoDefinitionResponse, Hover};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex as AsyncMutex,
};

pub struct LspClient {
    child: Child,
    handle: LspHandle,
    messages: tokio::sync::mpsc::UnboundedReceiver<Result<Value, String>>,
    workspace_uri: Uri,
    diagnostics: Vec<(Uri, Vec<Diagnostic>)>,
    notifications: Vec<Value>,
    open_documents: HashMap<Uri, String>,
    workspace_updates: Vec<(Uri, String)>,
    workspace_resource_updates: Vec<WorkspaceResourceUpdate>,
    incremental_sync: bool,
}

#[derive(Clone)]
pub struct LspHandle {
    input: Arc<AsyncMutex<ChildStdin>>,
    next_id: Arc<AtomicU64>,
}

impl LspHandle {
    pub fn allocate_request_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn cancel_request(&self, id: u64) -> Result<()> {
        self.write_message(&cancel_request_notification(id)).await
    }

    async fn write_message(&self, message: &Value) -> Result<()> {
        let framed = encode_framed_message(message)?;
        let mut input = self.input.lock().await;
        input
            .write_all(&framed)
            .await
            .context("could not write LSP message")?;
        input.flush().await.context("could not flush LSP message")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceResourceUpdate {
    Created(Uri),
    Renamed { old_uri: Uri, new_uri: Uri },
    Deleted(Uri),
}

impl LspClient {
    pub async fn restart(&mut self, server: &Path, workspace: &Path) -> Result<()> {
        let replacement = Self::spawn(server, workspace).await?;
        let previous = std::mem::replace(self, replacement);
        let _ = previous.shutdown().await;
        Ok(())
    }

    pub async fn spawn(server: &Path, workspace: &Path) -> Result<Self> {
        Self::spawn_command(Command::new(server), workspace).await
    }

    pub async fn spawn_command(mut command: Command, workspace: &Path) -> Result<Self> {
        let mut child = command
            .current_dir(workspace)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("could not start language server")?;
        let input = child
            .stdin
            .take()
            .context("LSP process has no stdin pipe")?;
        let output = child
            .stdout
            .take()
            .context("LSP process has no stdout pipe")?;
        let (message_sender, messages) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut output = BufReader::new(output);
            loop {
                let result = read_framed_message(&mut output)
                    .await
                    .map_err(|error| error.to_string());
                let ended = result.is_err();
                if message_sender.send(result).is_err() || ended {
                    break;
                }
            }
        });
        let root_uri = url::Url::from_directory_path(workspace)
            .map_err(|_| anyhow::anyhow!("workspace path cannot be converted to an LSP URI"))?;
        let workspace_uri =
            Uri::from_str(root_uri.as_str()).context("invalid workspace LSP URI")?;
        let handle = LspHandle {
            input: Arc::new(AsyncMutex::new(input)),
            next_id: Arc::new(AtomicU64::new(1)),
        };
        let mut client = Self {
            child,
            handle,
            messages,
            workspace_uri: workspace_uri.clone(),
            diagnostics: Vec::new(),
            notifications: Vec::new(),
            open_documents: HashMap::new(),
            workspace_updates: Vec::new(),
            workspace_resource_updates: Vec::new(),
            incremental_sync: false,
        };
        let root_uri = workspace_uri;
        let initialize: Value = client
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri,
                    "initializationOptions": {
                        "lru": { "capacity": 64 }
                    },
                    "capabilities": {
                        "textDocument": {
                            "completion": { "completionItem": { "snippetSupport": true } },
                            "hover": { "contentFormat": ["markdown", "plaintext"] },
                            "definition": {},
                            "publishDiagnostics": { "relatedInformation": true },
                            "inlayHint": { "dynamicRegistration": false },
                            "rename": { "prepareSupport": true },
                            "formatting": { "dynamicRegistration": false },
                            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                            "codeAction": { "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["quickfix", "refactor", "source.fixAll"] } } }
                        },
                        "workspace": { "applyEdit": true, "workspaceFolders": true }
                    },
                    "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }]
                }),
            )
            .await?;
        client.incremental_sync = server_supports_incremental_sync(&initialize);
        client.notify("initialized", json!({})).await?;
        Ok(client)
    }

    pub fn handle(&self) -> LspHandle {
        self.handle.clone()
    }

    pub fn supports_incremental_sync(&self) -> bool {
        self.incremental_sync
    }

    pub async fn cancel_request(&mut self, id: u64) -> Result<()> {
        self.handle.cancel_request(id).await
    }

    pub async fn completion(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<CompletionResponse>> {
        self.completion_with_id(None, uri, position).await
    }

    pub async fn completion_with_id(
        &mut self,
        request_id: Option<u64>,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<CompletionResponse>> {
        self.request_with_id(
            request_id,
            "textDocument/completion",
            text_position(uri, position),
        )
        .await
    }

    pub async fn did_open(
        &mut self,
        uri: &Uri,
        language_id: &str,
        version: i32,
        text: &str,
    ) -> Result<()> {
        self.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": language_id, "version": version, "text": text}})).await?;
        self.open_documents.insert(uri.clone(), text.to_owned());
        Ok(())
    }

    pub async fn did_change(&mut self, uri: &Uri, version: i32, text: &str) -> Result<()> {
        self.notify(
            "textDocument/didChange",
            did_change_full_params(uri, version, text),
        )
        .await?;
        if let Some(document) = self.open_documents.get_mut(uri) {
            *document = text.to_owned();
        }
        Ok(())
    }

    pub async fn did_change_incremental(
        &mut self,
        uri: &Uri,
        version: i32,
        range: Option<Range>,
        text: &str,
    ) -> Result<()> {
        let Some(range) = range else {
            return self.did_change(uri, version, text).await;
        };
        if !self.incremental_sync {
            let Some(document) = self.open_documents.get(uri) else {
                bail!("cannot rebuild full document for incremental change: document is not open")
            };
            let updated = apply_lsp_text_edits(
                document,
                &[TextEdit {
                    range,
                    new_text: text.to_owned(),
                }],
            );
            return self.did_change(uri, version, &updated).await;
        }
        self.write_message(&did_change_incremental_notification(
            uri, version, range, text,
        ))
        .await?;
        if let Some(document) = self.open_documents.get_mut(uri) {
            *document = apply_lsp_text_edits(
                document,
                &[TextEdit {
                    range,
                    new_text: text.to_owned(),
                }],
            );
        }
        Ok(())
    }

    pub async fn did_save(&mut self, uri: &Uri, text: Option<&str>) -> Result<()> {
        self.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri}, "text": text}),
        )
        .await
    }

    pub async fn did_close(&mut self, uri: &Uri) -> Result<()> {
        self.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        )
        .await?;
        self.open_documents.remove(uri);
        self.diagnostics
            .retain(|(diagnostic_uri, _)| diagnostic_uri != uri);
        Ok(())
    }

    pub async fn hover(&mut self, uri: &Uri, position: Position) -> Result<Option<Hover>> {
        self.hover_with_id(None, uri, position).await
    }

    pub async fn hover_with_id(
        &mut self,
        request_id: Option<u64>,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<Hover>> {
        self.request_with_id(
            request_id,
            "textDocument/hover",
            text_position(uri, position),
        )
        .await
    }

    pub async fn definition(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<GotoDefinitionResponse>> {
        self.request("textDocument/definition", text_position(uri, position))
            .await
    }

    pub async fn references(
        &mut self,
        uri: &Uri,
        position: Position,
        include_declaration: bool,
    ) -> Result<Option<Vec<lsp_types::Location>>> {
        self.request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": uri },
                "position": position,
                "context": { "includeDeclaration": include_declaration }
            }),
        )
        .await
    }

    pub async fn inlay_hints(
        &mut self,
        uri: &Uri,
        start: Position,
        end: Position,
    ) -> Result<Vec<lsp_types::InlayHint>> {
        self.inlay_hints_with_id(None, uri, start, end).await
    }

    pub async fn inlay_hints_with_id(
        &mut self,
        request_id: Option<u64>,
        uri: &Uri,
        start: Position,
        end: Position,
    ) -> Result<Vec<lsp_types::InlayHint>> {
        self.request_with_id(
            request_id,
            "textDocument/inlayHint",
            json!({ "textDocument": { "uri": uri }, "range": { "start": start, "end": end } }),
        )
        .await
    }

    pub async fn code_actions(
        &mut self,
        uri: &Uri,
        start: Position,
        end: Position,
        diagnostics: Vec<Diagnostic>,
    ) -> Result<Option<Vec<lsp_types::CodeActionOrCommand>>> {
        self.request(
            "textDocument/codeAction",
            json!({
                "textDocument": { "uri": uri },
                "range": { "start": start, "end": end },
                "context": { "diagnostics": diagnostics, "only": ["quickfix", "refactor"] }
            }),
        )
        .await
    }

    pub async fn prepare_rename(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<String>> {
        let value: Value = self
            .request("textDocument/prepareRename", text_position(uri, position))
            .await?;
        Ok(prepare_rename_placeholder(&value))
    }

    pub async fn rename(
        &mut self,
        uri: &Uri,
        position: Position,
        new_name: &str,
    ) -> Result<Option<WorkspaceEdit>> {
        self.request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri },
                "position": position,
                "newName": new_name
            }),
        )
        .await
    }

    pub async fn document_symbols(&mut self, uri: &Uri) -> Result<Vec<SymbolEntry>> {
        let value: Value = self
            .request(
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": uri } }),
            )
            .await?;
        Ok(document_symbols_from_value(&value))
    }

    pub async fn formatting(
        &mut self,
        uri: &Uri,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Result<Vec<TextEdit>> {
        let edits: Option<Vec<TextEdit>> = self
            .request(
                "textDocument/formatting",
                json!({
                    "textDocument": { "uri": uri },
                    "options": { "tabSize": tab_size, "insertSpaces": insert_spaces }
                }),
            )
            .await?;
        Ok(edits.unwrap_or_default())
    }

    pub fn take_diagnostics(&mut self) -> Vec<(Uri, Vec<Diagnostic>)> {
        std::mem::take(&mut self.diagnostics)
    }

    pub fn take_notifications(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.notifications)
    }

    pub fn take_workspace_updates(&mut self) -> Vec<(Uri, String)> {
        std::mem::take(&mut self.workspace_updates)
    }

    pub fn take_workspace_resource_updates(&mut self) -> Vec<WorkspaceResourceUpdate> {
        std::mem::take(&mut self.workspace_resource_updates)
    }

    pub async fn poll_notification(&mut self) -> Result<()> {
        let message = self
            .messages
            .recv()
            .await
            .context("language server message reader stopped")?
            .map_err(|error| anyhow::anyhow!(error))?;
        self.process_message(message).await?;
        Ok(())
    }

    async fn process_message(&mut self, message: Value) -> Result<()> {
        if message.get("method").is_some() && message.get("id").is_some() {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            if method == "workspace/applyEdit" {
                let result = message
                    .get("params")
                    .and_then(|params| params.get("edit"))
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("workspace/applyEdit omitted edit"))
                    .and_then(|edit| {
                        serde_json::from_value::<WorkspaceEdit>(edit)
                            .context("invalid workspace/applyEdit payload")
                    })
                    .and_then(|edit| self.apply_workspace_text_edit(edit));
                let response = match result {
                    Ok(()) => json!({"applied": true}),
                    Err(error) => json!({"applied": false, "failureReason": error.to_string()}),
                };
                return self
                    .write_message(&json!({"jsonrpc":"2.0", "id":id, "result":response}))
                    .await;
            }
            let result = server_request_result(
                method,
                message.get("params").unwrap_or(&Value::Null),
                &self.workspace_uri,
            );
            return self
                .write_message(&json!({"jsonrpc":"2.0", "id":id, "result":result}))
                .await;
        }
        if !process_diagnostics(&message, &mut self.diagnostics) {
            self.notifications.push(message);
        }
        Ok(())
    }

    fn apply_workspace_text_edit(&mut self, edit: WorkspaceEdit) -> Result<()> {
        let mut edits_by_uri = HashMap::<String, (Uri, Vec<TextEdit>)>::new();
        let mut operations = Vec::new();
        if let Some(changes) = edit.changes {
            for (uri, edits) in changes {
                edits_by_uri
                    .entry(uri.as_str().to_owned())
                    .or_insert_with(|| (uri, Vec::new()))
                    .1
                    .extend(edits);
            }
        }
        if let Some(changes) = edit.document_changes {
            match changes {
                DocumentChanges::Edits(documents) => {
                    for document in documents {
                        edits_by_uri
                            .entry(document.text_document.uri.as_str().to_owned())
                            .or_insert_with(|| (document.text_document.uri, Vec::new()))
                            .1
                            .extend(document.edits.into_iter().map(|edit| match edit {
                                OneOf::Left(edit) => edit,
                                OneOf::Right(edit) => edit.text_edit,
                            }));
                    }
                }
                DocumentChanges::Operations(changes) => {
                    for change in changes {
                        match change {
                            lsp_types::DocumentChangeOperation::Edit(document) => {
                                edits_by_uri
                                    .entry(document.text_document.uri.as_str().to_owned())
                                    .or_insert_with(|| (document.text_document.uri, Vec::new()))
                                    .1
                                    .extend(document.edits.into_iter().map(|edit| match edit {
                                        OneOf::Left(edit) => edit,
                                        OneOf::Right(edit) => edit.text_edit,
                                    }));
                            }
                            lsp_types::DocumentChangeOperation::Op(operation) => {
                                operations.push(operation);
                            }
                        }
                    }
                }
            }
        }

        let mut disk_updates = Vec::new();
        let mut open_updates = Vec::new();
        for (_, (uri, edits)) in edits_by_uri {
            let path = uri_path(&uri).context("workspace edit URI is not a local file")?;
            let resolved = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            let root = uri_path(&self.workspace_uri).context("invalid workspace root URI")?;
            if !resolved.starts_with(root) {
                bail!("workspace edit targets a file outside the workspace")
            }
            let (source, is_open) = match self.open_documents.get(&uri) {
                Some(source) => (source.clone(), true),
                None => (std::fs::read_to_string(&path)?, false),
            };
            let updated = apply_lsp_text_edits(&source, &edits);
            if is_open {
                open_updates.push((uri, updated));
            } else {
                disk_updates.push((path, updated));
            }
        }
        let root = uri_path(&self.workspace_uri).context("invalid workspace root URI")?;
        let resource_updates = commit_workspace_edit(&root, &disk_updates, &operations)?;
        for (uri, text) in open_updates {
            self.open_documents.insert(uri.clone(), text.clone());
            self.workspace_updates.push((uri, text));
        }
        for update in resource_updates {
            match &update {
                WorkspaceResourceUpdate::Created(_) => {}
                WorkspaceResourceUpdate::Renamed { old_uri, new_uri } => {
                    if let Some(text) = self.open_documents.remove(old_uri) {
                        self.open_documents.insert(new_uri.clone(), text.clone());
                        self.workspace_updates.push((new_uri.clone(), text));
                    }
                }
                WorkspaceResourceUpdate::Deleted(uri) => {
                    self.open_documents.remove(uri);
                }
            }
            self.workspace_resource_updates.push(update);
        }
        Ok(())
    }

    pub async fn shutdown(mut self) -> Result<()> {
        let _: Value = self.request("shutdown", Value::Null).await?;
        self.notify("exit", Value::Null).await?;
        let status = self
            .child
            .wait()
            .await
            .context("could not wait for LSP shutdown")?;
        if status.success() {
            Ok(())
        } else {
            bail!("language server exited with {status}")
        }
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.write_message(&json_rpc_notification(method, params))
            .await
    }

    async fn request<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> Result<T> {
        self.request_with_id(None, method, params).await
    }

    async fn request_with_id<T: DeserializeOwned>(
        &mut self,
        request_id: Option<u64>,
        method: &str,
        params: Value,
    ) -> Result<T> {
        let id = request_id.unwrap_or_else(|| self.handle.allocate_request_id());
        self.write_message(
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )
        .await?;
        loop {
            let message = self
                .messages
                .recv()
                .await
                .context("language server message reader stopped")?
                .map_err(|error| anyhow::anyhow!(error))?;
            if message.get("method").and_then(Value::as_str)
                == Some("textDocument/publishDiagnostics")
            {
                if let Ok(diagnostics) = serde_json::from_value::<lsp_types::PublishDiagnosticsParams>(
                    message.get("params").cloned().unwrap_or(Value::Null),
                ) {
                    self.diagnostics
                        .push((diagnostics.uri, diagnostics.diagnostics));
                }
                continue;
            }
            if message.get("method").is_some() && message.get("id").is_some() {
                self.process_message(message).await?;
                continue;
            }
            if message.get("method").is_some() && message.get("id").is_none() {
                self.notifications.push(message);
                continue;
            }
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                bail!("LSP request {method} failed: {error}");
            }
            return serde_json::from_value(message.get("result").cloned().unwrap_or(Value::Null))
                .with_context(|| format!("invalid response for LSP request {method}"));
        }
    }

    async fn write_message(&mut self, message: &Value) -> Result<()> {
        self.handle.write_message(message).await
    }
}

fn json_rpc_notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

fn cancel_request_notification(id: u64) -> Value {
    json_rpc_notification("$/cancelRequest", json!({ "id": id }))
}

fn encode_framed_message(message: &Value) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(message).context("could not encode LSP message")?;
    let mut framed = format!("Content-Length: {}\r\n\r\n", payload.len()).into_bytes();
    framed.extend_from_slice(&payload);
    Ok(framed)
}

fn server_supports_incremental_sync(initialize_result: &Value) -> bool {
    // LSP `TextDocumentSyncKind::INCREMENTAL` is 2.
    const INCREMENTAL: u64 = 2;
    match initialize_result
        .get("capabilities")
        .and_then(|capabilities| capabilities.get("textDocumentSync"))
    {
        Some(Value::Number(kind)) => kind.as_u64() == Some(INCREMENTAL),
        Some(Value::Object(sync)) => {
            sync.get("change").and_then(Value::as_u64) == Some(INCREMENTAL)
        }
        _ => false,
    }
}

fn did_change_full_params(uri: &Uri, version: i32, text: &str) -> Value {
    json!({
        "textDocument": { "uri": uri, "version": version },
        "contentChanges": [{ "text": text }]
    })
}

fn did_change_incremental_params(uri: &Uri, version: i32, range: Range, text: &str) -> Value {
    json!({
        "textDocument": { "uri": uri, "version": version },
        "contentChanges": [{ "range": range, "text": text }]
    })
}

fn did_change_incremental_notification(uri: &Uri, version: i32, range: Range, text: &str) -> Value {
    json_rpc_notification(
        "textDocument/didChange",
        did_change_incremental_params(uri, version, range, text),
    )
}

pub fn utf16_position(source: &str, char_index: usize) -> Position {
    let mut line = 0;
    let mut character = 0;
    for (index, character_value) in source.chars().enumerate() {
        if index >= char_index {
            break;
        }
        if character_value == '\n' {
            line += 1;
            character = 0;
        } else {
            character += character_value.len_utf16();
        }
    }
    Position::new(line as u32, character as u32)
}

pub fn text_change_range(source: &str, start_char: usize, old_end_char: usize) -> Range {
    Range::new(
        utf16_position(source, start_char),
        utf16_position(source, old_end_char),
    )
}

pub fn apply_lsp_text_edits(source: &str, edits: &[TextEdit]) -> String {
    let mut edits = edits
        .iter()
        .map(|edit| {
            (
                lsp_position_to_byte(source, edit.range.start),
                lsp_position_to_byte(source, edit.range.end),
                edit.new_text.as_str(),
            )
        })
        .collect::<Vec<_>>();
    edits.sort_by_key(|(start, end, _)| (std::cmp::Reverse(*start), std::cmp::Reverse(*end)));
    let mut result = source.to_owned();
    for (start, end, replacement) in edits {
        result.replace_range(start..end.max(start), replacement);
    }
    result
}

/// Collects all text edits of a `WorkspaceEdit` per local file path.
///
/// Resource operations (create/rename/delete) are intentionally ignored here;
/// callers that need them use the LSP client's transaction path instead.
pub fn workspace_edit_text_edits(edit: &WorkspaceEdit) -> Vec<(PathBuf, Vec<TextEdit>)> {
    let mut edits_by_path = std::collections::BTreeMap::<PathBuf, Vec<TextEdit>>::new();
    if let Some(changes) = &edit.changes {
        for (uri, edits) in changes {
            if let Some(path) = uri_path(uri) {
                edits_by_path
                    .entry(path)
                    .or_default()
                    .extend(edits.iter().cloned());
            }
        }
    }
    let mut add_document = |document: &lsp_types::TextDocumentEdit| {
        if let Some(path) = uri_path(&document.text_document.uri) {
            edits_by_path
                .entry(path)
                .or_default()
                .extend(document.edits.iter().map(|edit| match edit {
                    OneOf::Left(edit) => edit.clone(),
                    OneOf::Right(edit) => edit.text_edit.clone(),
                }));
        }
    };
    if let Some(document_changes) = &edit.document_changes {
        match document_changes {
            DocumentChanges::Edits(documents) => {
                for document in documents {
                    add_document(document);
                }
            }
            DocumentChanges::Operations(operations) => {
                for operation in operations {
                    if let lsp_types::DocumentChangeOperation::Edit(document) = operation {
                        add_document(document);
                    }
                }
            }
        }
    }
    edits_by_path.into_iter().collect()
}

pub fn prepare_rename_placeholder(value: &Value) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let placeholder = value
        .get("placeholder")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(placeholder.to_owned())
}

fn lsp_position_to_byte(source: &str, position: Position) -> usize {
    let mut line_start = 0;
    for _ in 0..position.line {
        let Some(newline) = source[line_start..].find('\n') else {
            return source.len();
        };
        line_start += newline + 1;
    }
    let line = source[line_start..]
        .split_once('\n')
        .map_or(&source[line_start..], |(line, _)| line);
    let mut utf16 = 0;
    for (byte, character) in line.char_indices() {
        if utf16 + character.len_utf16() > position.character as usize {
            return line_start + byte;
        }
        utf16 += character.len_utf16();
        if utf16 == position.character as usize {
            return line_start + byte + character.len_utf8();
        }
    }
    line_start + line.len()
}

enum WorkspaceUndo {
    Remove(PathBuf),
    Restore { backup: PathBuf, original: PathBuf },
    RenameBack { from: PathBuf, to: PathBuf },
}

struct StagedWorkspaceParts(Vec<PathBuf>);

impl Drop for StagedWorkspaceParts {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn commit_workspace_edit(
    root: &Path,
    text_updates: &[(PathBuf, String)],
    operations: &[lsp_types::ResourceOp],
) -> Result<Vec<WorkspaceResourceUpdate>> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TRANSACTION: AtomicU64 = AtomicU64::new(1);
    let transaction = NEXT_TRANSACTION.fetch_add(1, Ordering::Relaxed);
    let root = std::fs::canonicalize(root).context("workspace root is unavailable")?;
    let mut actions = Vec::new();
    for (path, text) in text_updates {
        validate_workspace_resource_path(&root, path, false)?;
        actions.push((path.clone(), text.clone(), false));
    }
    let mut updates = Vec::new();
    let mut resource_actions = Vec::new();
    for operation in operations {
        match operation {
            lsp_types::ResourceOp::Create(create) => {
                let path = uri_path(&create.uri).context("create URI is not a local file")?;
                validate_workspace_resource_path(&root, &path, true)?;
                let options = create.options.as_ref();
                if path.exists()
                    && options.is_some_and(|options| options.ignore_if_exists == Some(true))
                {
                    continue;
                }
                if path.exists() && options.is_none_or(|options| options.overwrite != Some(true)) {
                    bail!("create target already exists: {}", path.display())
                }
                resource_actions.push((path.clone(), None, true));
                updates.push(WorkspaceResourceUpdate::Created(create.uri.clone()));
            }
            lsp_types::ResourceOp::Rename(rename) => {
                let old =
                    uri_path(&rename.old_uri).context("rename source URI is not a local file")?;
                let new =
                    uri_path(&rename.new_uri).context("rename target URI is not a local file")?;
                validate_workspace_resource_path(&root, &old, false)?;
                validate_workspace_resource_path(&root, &new, true)?;
                let options = rename.options.as_ref();
                if new.exists()
                    && options.is_some_and(|options| options.ignore_if_exists == Some(true))
                {
                    continue;
                }
                if new.exists() && options.is_none_or(|options| options.overwrite != Some(true)) {
                    bail!("rename target already exists: {}", new.display())
                }
                resource_actions.push((
                    old,
                    Some(new),
                    options.is_some_and(|options| options.overwrite == Some(true)),
                ));
                updates.push(WorkspaceResourceUpdate::Renamed {
                    old_uri: rename.old_uri.clone(),
                    new_uri: rename.new_uri.clone(),
                });
            }
            lsp_types::ResourceOp::Delete(delete) => {
                let path = uri_path(&delete.uri).context("delete URI is not a local file")?;
                if !path.exists()
                    && delete
                        .options
                        .as_ref()
                        .is_some_and(|options| options.ignore_if_not_exists == Some(true))
                {
                    continue;
                }
                validate_workspace_resource_path(&root, &path, false)?;
                if path.is_dir()
                    && !delete
                        .options
                        .as_ref()
                        .is_some_and(|options| options.recursive == Some(true))
                {
                    bail!("directory deletion requires the recursive option");
                }
                resource_actions.push((path.clone(), None, false));
                updates.push(WorkspaceResourceUpdate::Deleted(delete.uri.clone()));
            }
        }
    }

    let mut staged = StagedWorkspaceParts(Vec::new());
    for (index, (path, text, _)) in actions.iter().enumerate() {
        let parent = path.parent().context("workspace resource has no parent")?;
        if !parent.is_dir() {
            bail!(
                "workspace resource parent does not exist: {}",
                parent.display()
            )
        }
        let part = parent.join(format!(
            ".rstx-lsp-{}-{transaction}-{index}.part",
            std::process::id()
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        staged.0.push(part.clone());
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        if let Ok(metadata) = std::fs::metadata(path) {
            std::fs::set_permissions(&part, metadata.permissions())?;
        }
    }
    let mut resource_parts = Vec::new();
    for (index, (path, target, create_only)) in resource_actions.iter().enumerate() {
        if target.is_some() || !create_only {
            resource_parts.push(None);
            continue;
        }
        let parent = path.parent().context("workspace resource has no parent")?;
        let part = parent.join(format!(
            ".rstx-lsp-{}-{transaction}-resource-{index}.part",
            std::process::id()
        ));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        staged.0.push(part.clone());
        file.sync_all()?;
        resource_parts.push(Some(part));
    }

    let mut undo = Vec::new();
    let apply_result = (|| -> Result<()> {
        for (staged_index, (path, _, _)) in actions.iter().enumerate() {
            backup_workspace_path(path, transaction, staged_index, &mut undo)?;
            let part = &staged.0[staged_index];
            std::fs::rename(part, path)
                .with_context(|| format!("could not write {}", path.display()))?;
            undo.push(WorkspaceUndo::Remove(path.clone()));
        }
        for ((source, target, overwrite), part) in resource_actions.iter().zip(&resource_parts) {
            if let Some(target) = target {
                if target.exists() && *overwrite {
                    backup_workspace_path(target, transaction, undo.len(), &mut undo)?;
                }
                std::fs::rename(source, target)
                    .with_context(|| format!("could not rename {}", source.display()))?;
                undo.push(WorkspaceUndo::RenameBack {
                    from: target.clone(),
                    to: source.clone(),
                });
            } else if *overwrite {
                backup_workspace_path(source, transaction, undo.len(), &mut undo)?;
                let part = part
                    .as_ref()
                    .context("create operation has no staging file")?;
                std::fs::rename(part, source)?;
                undo.push(WorkspaceUndo::Remove(source.clone()));
            } else {
                let backup = unique_backup_path(source, transaction, undo.len());
                std::fs::rename(source, &backup)
                    .with_context(|| format!("could not remove {}", source.display()))?;
                undo.push(WorkspaceUndo::Restore {
                    backup,
                    original: source.clone(),
                });
            }
        }
        Ok(())
    })();
    if let Err(error) = apply_result {
        rollback_workspace_edit(&mut undo);
        return Err(error);
    }
    for action in &undo {
        if let WorkspaceUndo::Restore { backup, .. } = action {
            remove_any_path(backup);
        }
    }
    Ok(updates)
}

fn validate_workspace_resource_path(root: &Path, path: &Path, allow_missing: bool) -> Result<()> {
    let resolved = if path.exists() {
        std::fs::canonicalize(path)?
    } else {
        if !allow_missing {
            bail!("workspace resource does not exist: {}", path.display());
        }
        let parent = path.parent().context("workspace resource has no parent")?;
        std::fs::canonicalize(parent)?
            .join(path.file_name().context("workspace resource has no name")?)
    };
    if !resolved.starts_with(root) {
        bail!("workspace edit targets a resource outside the workspace");
    }
    if path.exists() && std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        bail!("workspace resource operations do not follow symlinks");
    }
    Ok(())
}

fn unique_backup_path(path: &Path, transaction: u64, index: usize) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(
        ".{name}.rstx-lsp-{}-{transaction}-{index}.backup",
        std::process::id()
    ))
}

fn backup_workspace_path(
    path: &Path,
    transaction: u64,
    index: usize,
    undo: &mut Vec<WorkspaceUndo>,
) -> Result<()> {
    if path.exists() {
        let backup = unique_backup_path(path, transaction, index);
        std::fs::rename(path, &backup)?;
        undo.push(WorkspaceUndo::Restore {
            backup,
            original: path.to_path_buf(),
        });
    }
    Ok(())
}

fn rollback_workspace_edit(undo: &mut Vec<WorkspaceUndo>) {
    for action in undo.drain(..).rev() {
        match action {
            WorkspaceUndo::Remove(path) => remove_any_path(&path),
            WorkspaceUndo::Restore { backup, original } => {
                let _ = std::fs::rename(backup, original);
            }
            WorkspaceUndo::RenameBack { from, to } => {
                let _ = std::fs::rename(from, to);
            }
        }
    }
}

fn remove_any_path(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

fn process_diagnostics(message: &Value, diagnostics: &mut Vec<(Uri, Vec<Diagnostic>)>) -> bool {
    if message.get("method").and_then(Value::as_str) != Some("textDocument/publishDiagnostics") {
        return false;
    }
    if let Ok(published) = serde_json::from_value::<lsp_types::PublishDiagnosticsParams>(
        message.get("params").cloned().unwrap_or(Value::Null),
    ) {
        diagnostics.push((published.uri, published.diagnostics));
    }
    true
}

fn server_request_result(method: &str, params: &Value, workspace: &Uri) -> Value {
    match method {
        "workspace/configuration" => Value::Array(
            params
                .get("items")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |items| {
                    items
                        .iter()
                        .map(|item| {
                            match item.get("section").and_then(Value::as_str).unwrap_or("") {
                                "rust-analyzer" => json!({
                                    "check": { "command": "check" },
                                    "cargo": { "buildScripts": { "enable": true }, "features": "all" },
                                    "procMacro": { "enable": true },
                                }),
                                "rust-analyzer.check" => json!({ "command": "check" }),
                                "rust-analyzer.cargo" => json!({ "buildScripts": { "enable": true }, "features": "all" }),
                                "rust-analyzer.procMacro" => json!({ "enable": true }),
                                _ => Value::Null,
                            }
                        })
                        .collect()
                }),
        ),
        "workspace/workspaceFolders" => json!([{ "uri": workspace, "name": "workspace" }]),
        "client/registerCapability"
        | "client/unregisterCapability"
        | "window/workDoneProgress/create" => Value::Null,
        _ => Value::Null,
    }
}

async fn read_framed_message(output: &mut BufReader<ChildStdout>) -> Result<Value> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        let read = output
            .read_line(&mut line)
            .await
            .context("could not read LSP header")?;
        if read == 0 {
            bail!("language server closed its output")
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.trim().split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .context("invalid LSP content length")?,
            );
        }
    }
    let length = content_length.context("LSP message omitted Content-Length")?;
    let mut payload = vec![0; length];
    output
        .read_exact(&mut payload)
        .await
        .context("truncated LSP message body")?;
    serde_json::from_slice(&payload).context("invalid JSON-RPC message from language server")
}

pub fn file_uri(path: &Path) -> Result<Uri> {
    let url = url::Url::from_file_path(path)
        .map_err(|_| anyhow::anyhow!("path cannot be represented as a file URI"))?;
    Uri::from_str(url.as_str()).context("invalid file URI")
}

pub fn uri_path(uri: &Uri) -> Option<std::path::PathBuf> {
    url::Url::parse(uri.as_str()).ok()?.to_file_path().ok()
}

pub fn completion_labels(response: Option<CompletionResponse>) -> Vec<String> {
    completion_entries(response)
        .into_iter()
        .map(|item| item.insert_text)
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletionEntry {
    pub label: String,
    pub insert_text: String,
    pub tabstops: Vec<StdRange<usize>>,
    pub kind: String,
    pub detail: String,
}

pub fn completion_entries(response: Option<CompletionResponse>) -> Vec<CompletionEntry> {
    let Some(response) = response else {
        return Vec::new();
    };
    let items = match response {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    items
        .into_iter()
        .take(30)
        .map(|item| {
            let (insert_text, tabstops) = item.insert_text.map_or_else(
                || (item.label.clone(), Vec::new()),
                |text| {
                    if item.insert_text_format == Some(lsp_types::InsertTextFormat::SNIPPET) {
                        parse_snippet(&text)
                    } else {
                        (text, Vec::new())
                    }
                },
            );
            CompletionEntry {
                label: item.label,
                insert_text,
                tabstops,
                kind: completion_kind_name(item.kind),
                detail: item.detail.unwrap_or_default(),
            }
        })
        .collect()
}

fn completion_kind_name(kind: Option<CompletionItemKind>) -> String {
    match kind {
        Some(CompletionItemKind::FUNCTION) => "fn".to_owned(),
        Some(CompletionItemKind::METHOD) => "method".to_owned(),
        Some(CompletionItemKind::STRUCT) => "struct".to_owned(),
        Some(CompletionItemKind::KEYWORD) => "kw".to_owned(),
        Some(CompletionItemKind::VARIABLE) => "var".to_owned(),
        Some(CompletionItemKind::MODULE) => "mod".to_owned(),
        Some(CompletionItemKind::ENUM) => "enum".to_owned(),
        Some(CompletionItemKind::FIELD) => "field".to_owned(),
        Some(CompletionItemKind::CONSTANT) => "const".to_owned(),
        _ => "item".to_owned(),
    }
}

pub fn parse_snippet(snippet: &str) -> (String, Vec<StdRange<usize>>) {
    let mut output = String::new();
    let mut tabstops = Vec::new();
    let mut index = 0;
    while index < snippet.len() {
        let tail = &snippet[index..];
        if tail.starts_with("\\$") {
            output.push('$');
            index += 2;
            continue;
        }
        if let Some(body) = tail.strip_prefix("${")
            && let Some(end) = body.find('}')
        {
            let placeholder = &body[..end];
            let (number, default) = placeholder
                .split_once(':')
                .map_or((placeholder, ""), |(number, default)| (number, default));
            if let Ok(number) = number.parse::<u32>() {
                let start = output.chars().count();
                output.push_str(default);
                let finish = output.chars().count();
                tabstops.push((number, start..finish));
                index += 2 + end + 1;
                continue;
            }
        }
        if let Some(after_dollar) = tail.strip_prefix('$') {
            let digits = after_dollar
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>();
            if !digits.is_empty() {
                if let Ok(number) = digits.parse::<u32>() {
                    let cursor = output.chars().count();
                    tabstops.push((number, cursor..cursor));
                }
                index += 1 + digits.len();
                continue;
            }
        }
        let character = tail.chars().next().unwrap_or_default();
        output.push(character);
        index += character.len_utf8();
    }
    tabstops.sort_by_key(|(number, _)| if *number == 0 { u32::MAX } else { *number });
    tabstops.dedup_by_key(|(number, _)| *number);
    (
        output,
        tabstops.into_iter().map(|(_, range)| range).collect(),
    )
}

pub fn definition_path_line(
    response: Option<GotoDefinitionResponse>,
) -> Option<(std::path::PathBuf, usize)> {
    let location = match response? {
        GotoDefinitionResponse::Scalar(location) => location,
        GotoDefinitionResponse::Array(mut locations) => locations.drain(..).next()?,
        GotoDefinitionResponse::Link(mut links) => {
            let link = links.drain(..).next()?;
            lsp_types::Location {
                uri: link.target_uri,
                range: link.target_selection_range,
            }
        }
    };
    Some((
        uri_path(&location.uri)?,
        location.range.start.line as usize + 1,
    ))
}

#[derive(Clone, Debug)]
pub struct QuickFix {
    pub title: String,
    pub edit: lsp_types::WorkspaceEdit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SymbolEntry {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub character: usize,
}

/// Parses both hierarchical `DocumentSymbol` and flat `SymbolInformation` responses.
pub fn document_symbols_from_value(value: &Value) -> Vec<SymbolEntry> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut symbols = Vec::new();
    for item in items {
        collect_symbol(item, &mut symbols);
    }
    symbols
}

fn collect_symbol(item: &Value, symbols: &mut Vec<SymbolEntry>) {
    let Some(name) = item.get("name").and_then(Value::as_str) else {
        return;
    };
    let kind = symbol_kind_name(item.get("kind").and_then(Value::as_u64).unwrap_or(0));
    let position = item
        .get("selectionRange")
        .and_then(|range| range.get("start"))
        .or_else(|| item.get("range").and_then(|range| range.get("start")))
        .or_else(|| {
            item.get("location")
                .and_then(|location| location.get("range"))
                .and_then(|range| range.get("start"))
        });
    if let Some(position) = position {
        symbols.push(SymbolEntry {
            name: name.to_owned(),
            kind: kind.to_owned(),
            line: position.get("line").and_then(Value::as_u64).unwrap_or(0) as usize,
            character: position
                .get("character")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
        });
    }
    if let Some(children) = item.get("children").and_then(Value::as_array) {
        for child in children {
            collect_symbol(child, symbols);
        }
    }
}

fn symbol_kind_name(kind: u64) -> &'static str {
    match kind {
        2 => "mod",
        5 => "class",
        6 => "method",
        10 => "enum",
        11 => "trait",
        12 => "fn",
        13 => "var",
        14 => "const",
        23 => "struct",
        26 => "type",
        _ => "sym",
    }
}

pub fn references_paths(
    response: Option<Vec<lsp_types::Location>>,
) -> Vec<(std::path::PathBuf, usize)> {
    response
        .unwrap_or_default()
        .into_iter()
        .filter_map(|location| {
            Some((
                uri_path(&location.uri)?,
                location.range.start.line as usize + 1,
            ))
        })
        .collect()
}

pub fn quick_fixes(response: Vec<lsp_types::CodeActionOrCommand>) -> Vec<QuickFix> {
    response
        .into_iter()
        .filter_map(|item| match item {
            lsp_types::CodeActionOrCommand::CodeAction(action) => {
                action.edit.map(|edit| QuickFix {
                    title: action.title,
                    edit,
                })
            }
            lsp_types::CodeActionOrCommand::Command(_) => None,
        })
        .collect()
}

pub fn inlay_hint_text(hint: &lsp_types::InlayHint) -> String {
    match &hint.label {
        lsp_types::InlayHintLabel::String(label) => label.clone(),
        lsp_types::InlayHintLabel::LabelParts(parts) => {
            parts.iter().map(|part| part.value.as_str()).collect()
        }
    }
}

pub fn hover_text(hover: Option<Hover>) -> Option<String> {
    let hover = hover?;
    let text = match hover.contents {
        lsp_types::HoverContents::Markup(markup) => markup.value,
        lsp_types::HoverContents::Scalar(marked) => marked_string(marked),
        lsp_types::HoverContents::Array(marked) => marked
            .into_iter()
            .map(marked_string)
            .collect::<Vec<_>>()
            .join("\n\n"),
    };
    (!text.is_empty()).then_some(text)
}

fn marked_string(marked: lsp_types::MarkedString) -> String {
    match marked {
        lsp_types::MarkedString::String(text) => text,
        lsp_types::MarkedString::LanguageString(language) => {
            format!("```{}\n{}\n```", language.language, language.value)
        }
    }
}

fn text_position(uri: &Uri, position: Position) -> Value {
    json!({ "textDocument": { "uri": uri }, "position": position })
}

#[cfg(test)]
mod tests {
    use super::{Range, TextEdit, text_position};
    use lsp_types::{Position, Uri};
    use serde_json::json;
    use std::str::FromStr;

    #[test]
    fn completion_position_uses_lsp_zero_based_coordinates() {
        let uri = Uri::from_str("file:///workspace/src/main.rs").expect("valid URI");
        let value = text_position(&uri, Position::new(2, 4));
        assert_eq!(value["position"]["line"], 2);
        assert_eq!(value["position"]["character"], 4);
        assert_eq!(value["textDocument"]["uri"], uri.as_str());
    }

    #[test]
    fn file_uri_round_trips_local_paths() {
        let path = std::env::temp_dir().join("Rust source.rs");
        let uri = super::file_uri(&path).expect("file URI");
        assert_eq!(super::uri_path(&uri), Some(path));
    }

    #[test]
    fn completion_response_exposes_completion_labels() {
        let response = lsp_types::CompletionResponse::Array(vec![lsp_types::CompletionItem {
            label: "println!".to_owned(),
            ..Default::default()
        }]);
        assert_eq!(super::completion_labels(Some(response)), vec!["println!"]);
    }

    #[test]
    fn completion_response_expands_snippet_defaults() {
        let response = lsp_types::CompletionResponse::Array(vec![lsp_types::CompletionItem {
            label: "fn".to_owned(),
            insert_text: Some("fn ${1:name}() { $0 }".to_owned()),
            insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
            ..Default::default()
        }]);
        assert_eq!(
            super::completion_labels(Some(response)),
            vec!["fn name() {  }"]
        );
    }

    #[test]
    fn completion_entries_keep_ordered_snippet_tabstops() {
        let response = lsp_types::CompletionResponse::Array(vec![lsp_types::CompletionItem {
            label: "function".to_owned(),
            insert_text: Some("fn ${2:méthode}(${1:arg}: i32) { $0 }".to_owned()),
            insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
            ..Default::default()
        }]);
        let entry = super::completion_entries(Some(response))
            .pop()
            .expect("completion entry");
        assert_eq!(entry.insert_text, "fn méthode(arg: i32) {  }");
        assert_eq!(entry.tabstops, [11..14, 3..10, 23..23]);
    }

    #[test]
    fn workspace_text_edits_use_utf16_columns_with_unicode() {
        let source = "a🦀z\n";
        let edit = TextEdit {
            range: Range::new(Position::new(0, 1), Position::new(0, 3)),
            new_text: "x".to_owned(),
        };
        assert_eq!(super::apply_lsp_text_edits(source, &[edit]), "axz\n");
    }

    #[test]
    fn workspace_resource_operations_create_rename_and_delete_files() {
        let root = tempfile::tempdir().expect("workspace");
        let source = root.path().join("old.rs");
        let removed = root.path().join("remove.rs");
        let created = root.path().join("new.rs");
        let renamed = root.path().join("renamed.rs");
        std::fs::write(&source, "fn old() {}\n").expect("source file");
        std::fs::write(&removed, "fn remove() {}\n").expect("remove file");
        let operations = vec![
            lsp_types::ResourceOp::Create(lsp_types::CreateFile {
                uri: super::file_uri(&created).expect("create URI"),
                options: None,
                annotation_id: None,
            }),
            lsp_types::ResourceOp::Rename(lsp_types::RenameFile {
                old_uri: super::file_uri(&source).expect("source URI"),
                new_uri: super::file_uri(&renamed).expect("destination URI"),
                options: None,
                annotation_id: None,
            }),
            lsp_types::ResourceOp::Delete(lsp_types::DeleteFile {
                uri: super::file_uri(&removed).expect("delete URI"),
                options: None,
            }),
        ];
        let updates = super::commit_workspace_edit(root.path(), &[], &operations)
            .expect("resource operations commit");
        assert!(created.is_file());
        assert_eq!(
            std::fs::read_to_string(&renamed).expect("renamed file"),
            "fn old() {}\n"
        );
        assert!(!source.exists());
        assert!(!removed.exists());
        assert_eq!(updates.len(), 3);
    }

    #[test]
    fn workspace_resource_failure_rolls_back_text_and_prior_file_operations() {
        let root = tempfile::tempdir().expect("workspace");
        let source = root.path().join("source.rs");
        std::fs::write(&source, "fn before() {}\n").expect("source file");
        let uri = super::file_uri(&source).expect("source URI");
        let operations = vec![
            lsp_types::ResourceOp::Delete(lsp_types::DeleteFile {
                uri: uri.clone(),
                options: None,
            }),
            lsp_types::ResourceOp::Delete(lsp_types::DeleteFile { uri, options: None }),
        ];
        let result = super::commit_workspace_edit(
            root.path(),
            &[(source.clone(), "fn after() {}\n".to_owned())],
            &operations,
        );
        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(source).expect("restored source"),
            "fn before() {}\n"
        );
    }

    #[test]
    fn async_diagnostic_notifications_are_parsed_without_a_request_response() {
        let notification = json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": "file:///tmp/main.rs",
                "diagnostics": [{
                    "range": { "start": { "line": 2, "character": 1 }, "end": { "line": 2, "character": 4 } },
                    "severity": 1,
                    "message": "type mismatch"
                }]
            }
        });
        let mut diagnostics = Vec::new();
        assert!(super::process_diagnostics(&notification, &mut diagnostics));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].1[0].message, "type mismatch");
        assert_eq!(diagnostics[0].1[0].range.start.line, 2);
    }

    #[test]
    fn server_configuration_requests_receive_one_result_per_item() {
        let workspace = Uri::from_str("file:///workspace").expect("workspace URI");
        let result = super::server_request_result(
            "workspace/configuration",
            &json!({"items":[{"section":"rust-analyzer"}, {}, {"section":"rust-analyzer.check"}]}),
            &workspace,
        );
        assert_eq!(result[0]["check"]["command"], "check");
        assert_eq!(result[0]["procMacro"]["enable"], true);
        assert_eq!(result[1], json!(null));
        assert_eq!(result[2]["command"], "check");
        assert_eq!(
            super::server_request_result("workspace/workspaceFolders", &json!({}), &workspace)[0]["uri"],
            "file:///workspace"
        );
    }

    #[test]
    fn definition_response_converts_to_one_based_editor_line() {
        let uri = Uri::from_str("file:///tmp/lib.rs").expect("file URI");
        let location = lsp_types::Location {
            uri,
            range: lsp_types::Range::new(Position::new(4, 0), Position::new(4, 2)),
        };
        assert_eq!(
            super::definition_path_line(Some(lsp_types::GotoDefinitionResponse::Scalar(location))),
            Some((std::path::PathBuf::from("/tmp/lib.rs"), 5))
        );
    }

    #[test]
    fn initialize_capabilities_detect_incremental_text_sync() {
        assert!(super::server_supports_incremental_sync(&json!({
            "capabilities": { "textDocumentSync": 2 }
        })));
        assert!(super::server_supports_incremental_sync(&json!({
            "capabilities": { "textDocumentSync": { "openClose": true, "change": 2 } }
        })));
        assert!(!super::server_supports_incremental_sync(&json!({
            "capabilities": { "textDocumentSync": 1 }
        })));
        assert!(!super::server_supports_incremental_sync(&json!({
            "capabilities": { "textDocumentSync": { "change": 1 } }
        })));
        assert!(!super::server_supports_incremental_sync(&json!({})));
    }

    #[test]
    fn incremental_did_change_payload_uses_utf16_positions() {
        let source = "a🦀b\nñc";
        let range = super::text_change_range(source, 1, 3);
        assert_eq!(range.start, Position::new(0, 1));
        assert_eq!(range.end, Position::new(0, 4));
        let uri = Uri::from_str("file:///workspace/src/main.rs").expect("valid URI");
        let notification = super::did_change_incremental_notification(&uri, 7, range, "x");
        assert_eq!(notification["jsonrpc"], "2.0");
        assert_eq!(notification["method"], "textDocument/didChange");
        assert_eq!(notification["params"]["textDocument"]["uri"], uri.as_str());
        assert_eq!(notification["params"]["textDocument"]["version"], 7);
        let change = &notification["params"]["contentChanges"][0];
        assert_eq!(change["range"]["start"]["line"], 0);
        assert_eq!(change["range"]["start"]["character"], 1);
        assert_eq!(change["range"]["end"]["line"], 0);
        assert_eq!(change["range"]["end"]["character"], 4);
        assert_eq!(change["text"], "x");
        let second_line = super::text_change_range(source, 4, 5);
        assert_eq!(second_line.start, Position::new(1, 0));
        assert_eq!(second_line.end, Position::new(1, 1));
    }

    #[test]
    fn cancel_request_payload_is_framed_and_uses_json_rpc() {
        let notification = super::cancel_request_notification(42);
        assert_eq!(notification["jsonrpc"], "2.0");
        assert_eq!(notification["method"], "$/cancelRequest");
        assert_eq!(notification["params"]["id"], 42);
        let framed = super::encode_framed_message(&notification).expect("framed message");
        let header_end = framed
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("header terminator");
        let header = std::str::from_utf8(&framed[..header_end]).expect("header text");
        let payload = &framed[header_end + 4..];
        assert_eq!(header, format!("Content-Length: {}", payload.len()));
        let decoded: serde_json::Value = serde_json::from_slice(payload).expect("valid JSON body");
        assert_eq!(decoded, notification);
    }

    #[test]
    fn workspace_edit_collects_changes_and_document_changes_per_file() {
        let first = Uri::from_str("file:///workspace/src/main.rs").expect("valid URI");
        let second = Uri::from_str("file:///workspace/src/lib.rs").expect("valid URI");
        let edit = lsp_types::WorkspaceEdit {
            changes: Some(std::collections::HashMap::from([(
                first.clone(),
                vec![TextEdit {
                    range: Range::new(Position::new(0, 0), Position::new(0, 4)),
                    new_text: "call".to_owned(),
                }],
            )])),
            document_changes: Some(lsp_types::DocumentChanges::Edits(vec![
                lsp_types::TextDocumentEdit {
                    text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                        uri: first.clone(),
                        version: None,
                    },
                    edits: vec![lsp_types::OneOf::Left(TextEdit {
                        range: Range::new(Position::new(1, 0), Position::new(1, 2)),
                        new_text: "ok".to_owned(),
                    })],
                },
                lsp_types::TextDocumentEdit {
                    text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                        uri: second.clone(),
                        version: None,
                    },
                    edits: vec![lsp_types::OneOf::Right(lsp_types::AnnotatedTextEdit {
                        text_edit: TextEdit {
                            range: Range::new(Position::new(0, 0), Position::new(0, 1)),
                            new_text: "x".to_owned(),
                        },
                        annotation_id: "import".to_owned(),
                    })],
                },
            ])),
            ..Default::default()
        };
        let collected = super::workspace_edit_text_edits(&edit);
        assert_eq!(collected.len(), 2);
        let main = collected
            .iter()
            .find(|(path, _)| path.ends_with("main.rs"))
            .expect("main edit");
        assert_eq!(main.1.len(), 2);
        assert_eq!(main.1[0].new_text, "call");
        assert_eq!(main.1[1].new_text, "ok");
        let lib = collected
            .iter()
            .find(|(path, _)| path.ends_with("lib.rs"))
            .expect("lib edit");
        assert_eq!(lib.1.len(), 1);
        assert_eq!(lib.1[0].new_text, "x");
    }

    #[test]
    fn workspace_edit_text_edits_apply_in_reverse_utf16_order() {
        let source = "let x = 1;\nlet x = 2;\n";
        let edits = vec![
            TextEdit {
                range: Range::new(Position::new(0, 4), Position::new(0, 5)),
                new_text: "value".to_owned(),
            },
            TextEdit {
                range: Range::new(Position::new(1, 4), Position::new(1, 5)),
                new_text: "other".to_owned(),
            },
        ];
        assert_eq!(
            super::apply_lsp_text_edits(source, &edits),
            "let value = 1;\nlet other = 2;\n"
        );
    }

    #[test]
    fn document_symbols_support_hierarchical_and_flat_responses() {
        let hierarchical = json!([{
            "name": "Data",
            "kind": 23,
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 5, "character": 1}},
            "selectionRange": {"start": {"line": 1, "character": 6}, "end": {"line": 1, "character": 10}},
            "children": [{
                "name": "method",
                "kind": 6,
                "range": {"start": {"line": 2, "character": 4}, "end": {"line": 4, "character": 5}},
                "selectionRange": {"start": {"line": 2, "character": 8}, "end": {"line": 2, "character": 14}}
            }]
        }]);
        let symbols = super::document_symbols_from_value(&hierarchical);
        assert_eq!(symbols.len(), 2);
        assert_eq!(symbols[0].name, "Data");
        assert_eq!(symbols[0].kind, "struct");
        assert_eq!(symbols[0].line, 1);
        assert_eq!(symbols[1].name, "method");
        assert_eq!(symbols[1].kind, "method");
        assert_eq!(symbols[1].line, 2);
        assert_eq!(symbols[1].character, 8);

        let flat = json!([{
            "name": "main",
            "kind": 12,
            "location": {
                "uri": "file:///workspace/src/main.rs",
                "range": {"start": {"line": 8, "character": 3}, "end": {"line": 8, "character": 7}}
            }
        }]);
        let symbols = super::document_symbols_from_value(&flat);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "main");
        assert_eq!(symbols[0].kind, "fn");
        assert_eq!(symbols[0].line, 8);
        assert_eq!(symbols[0].character, 3);
        assert!(super::document_symbols_from_value(&json!(null)).is_empty());
    }

    #[test]
    fn prepare_rename_placeholder_reads_optional_response() {
        assert_eq!(super::prepare_rename_placeholder(&json!(null)), None);
        assert_eq!(
            super::prepare_rename_placeholder(&json!({"placeholder": "valor"})),
            Some("valor".to_owned())
        );
        assert_eq!(
            super::prepare_rename_placeholder(&json!({})),
            Some(String::new())
        );
    }

    #[test]
    fn hover_markdown_is_exposed_as_popup_text() {
        let hover = lsp_types::Hover {
            contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                kind: lsp_types::MarkupKind::Markdown,
                value: "`fn main()`".to_owned(),
            }),
            range: None,
        };
        assert_eq!(
            super::hover_text(Some(hover)),
            Some("`fn main()`".to_owned())
        );
    }
}
