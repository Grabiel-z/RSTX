use super::*;
use std::{collections::VecDeque, time::Duration};

/// Upper bound for any single LSP round trip, including `initialize`.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
/// Upper bound for server notifications kept while they have no consumer.
const MAX_PENDING_NOTIFICATIONS: usize = 256;
/// Upper bound for captured stderr lines kept in memory.
const MAX_STDERR_LOG_LINES: usize = 2000;

pub struct LspClient {
    child: Child,
    handle: LspHandle,
    messages: tokio::sync::mpsc::UnboundedReceiver<Result<Value, String>>,
    /// Receiver for captured stderr lines, if the process has a stderr pipe.
    stderr_receiver: Option<tokio::sync::mpsc::UnboundedReceiver<String>>,
    workspace_uri: Uri,
    diagnostics: Vec<(Uri, Vec<Diagnostic>)>,
    notifications: Vec<Value>,
    /// Circular buffer of stderr lines captured from the server process.
    stderr_log: VecDeque<String>,
    open_documents: HashMap<Uri, String>,
    workspace_updates: Vec<(Uri, String)>,
    workspace_resource_updates: Vec<WorkspaceResourceUpdate>,
    incremental_sync: bool,
    capabilities: ServerCapabilities,
    server_info: Option<(String, Option<String>)>,
    request_timeout: Duration,
    /// Set when the stream may hold a partially written frame; every later
    /// request fails fast instead of corrupting the protocol.
    poisoned: bool,
    /// Whether `workspace/applyEdit` may create, rename or delete files.
    allow_destructive_edits: bool,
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

impl LspClient {
    pub async fn restart(&mut self, server: &Path, workspace: &Path) -> Result<()> {
        // Stop the previous server before starting the replacement: two
        // rust-analyzer processes must never overlap. If the replacement
        // fails to start, `self` is left stopped and the caller must rebuild
        // the client (the actor reports `StartFailed` and keeps a manual retry).
        self.stop().await.ok();
        let replacement = Self::spawn(server, workspace).await?;
        *self = replacement;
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
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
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
        let stderr = child
            .stderr
            .take()
            .context("LSP process has no stderr pipe")?;
        let (stderr_sender, stderr_receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if stderr_sender.send(line.clone()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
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
            stderr_receiver: Some(stderr_receiver),
            workspace_uri: workspace_uri.clone(),
            diagnostics: Vec::new(),
            notifications: Vec::new(),
            stderr_log: VecDeque::new(),
            open_documents: HashMap::new(),
            workspace_updates: Vec::new(),
            workspace_resource_updates: Vec::new(),
            incremental_sync: false,
            capabilities: ServerCapabilities::default(),
            server_info: None,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            poisoned: false,
            allow_destructive_edits: true,
        };
        let root_uri = workspace_uri;
        let initialize: Value = client
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri,
                    "initializationOptions": {
                        "lru": { "capacity": 64 },
                        "completion": { "autoimport": { "enable": true } }
                    },
                    "capabilities": {
                        "textDocument": {
                            "completion": {
                                "completionItem": {
                                    "snippetSupport": true,
                                    "additionalTextEditsSupport": true,
                                    "insertReplaceSupport": true,
                                    "resolveSupport": { "properties": ["additionalTextEdits"] }
                                }
                            },
                            "hover": { "contentFormat": ["markdown", "plaintext"] },
                            "definition": {},
                            "typeDefinition": { "dynamicRegistration": false, "linkSupport": true },
                            "implementation": { "dynamicRegistration": false, "linkSupport": true },
                            "publishDiagnostics": { "relatedInformation": true },
                            "inlayHint": { "dynamicRegistration": false },
                            "rename": { "prepareSupport": true },
                            "formatting": { "dynamicRegistration": false },
                            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                            "semanticTokens": {
                                "requests": { "full": true },
                                "tokenTypes": [],
                                "tokenModifiers": [],
                                "formats": ["relative"],
                                "overlappingTokenSupport": false,
                                "multilineTokenSupport": false
                            },
                            "callHierarchy": { "dynamicRegistration": false },
                            "codeAction": { "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["quickfix", "refactor", "source.fixAll"] } } }
                        },
                        "workspace": { "applyEdit": true, "workspaceFolders": true, "symbol": { "dynamicRegistration": false } }
                    },
                    "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }]
                }),
            )
            .await?;
        client.incremental_sync = server_supports_incremental_sync(&initialize);
        client.capabilities = server_capabilities_from_initialize(&initialize);
        client.server_info = initialize.get("serverInfo").and_then(|info| {
            let name = info.get("name")?.as_str()?.to_owned();
            let version = info
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some((name, version))
        });
        client.notify("initialized", json!({})).await?;
        Ok(client)
    }

    pub fn handle(&self) -> LspHandle {
        self.handle.clone()
    }

    pub fn supports_incremental_sync(&self) -> bool {
        self.incremental_sync
    }

    pub fn capabilities(&self) -> &ServerCapabilities {
        &self.capabilities
    }

    pub fn server_info(&self) -> Option<(&str, Option<&str>)> {
        self.server_info
            .as_ref()
            .map(|(name, version)| (name.as_str(), version.as_deref()))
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
        let response: Option<CompletionResponse> = self
            .request_with_id(
                request_id,
                "textDocument/completion",
                text_position(uri, position),
            )
            .await?;
        self.resolve_import_completions(response).await
    }

    /// Resolves `completionItem/resolve` for import candidates.
    ///
    /// rust-analyzer defers Auto Import edits to the resolve request. Only
    /// items with `data.imports` are resolved, and the count is bounded so a
    /// completion request stays cheap.
    async fn resolve_import_completions(
        &mut self,
        response: Option<CompletionResponse>,
    ) -> Result<Option<CompletionResponse>> {
        const MAX_RESOLVED_IMPORTS: usize = 16;
        let Some(response) = response else {
            return Ok(None);
        };
        let mut response = response;
        let items = match &mut response {
            CompletionResponse::Array(items) => items,
            CompletionResponse::List(list) => &mut list.items,
        };
        let mut resolved = 0;
        for item in items.iter_mut() {
            if resolved >= MAX_RESOLVED_IMPORTS {
                break;
            }
            let has_additional_edits = item
                .additional_text_edits
                .as_ref()
                .is_some_and(|edits| !edits.is_empty());
            let import_candidate = item
                .data
                .as_ref()
                .and_then(|data| data.get("imports"))
                .and_then(Value::as_array)
                .is_some_and(|imports| !imports.is_empty());
            if has_additional_edits || !import_candidate {
                continue;
            }
            resolved += 1;
            if let Ok(value) = self
                .request::<Value>("completionItem/resolve", json!(item))
                .await
                && let Ok(mut full) = serde_json::from_value::<lsp_types::CompletionItem>(value)
                && full.additional_text_edits.is_some()
            {
                let edits = full.additional_text_edits.take();
                item.additional_text_edits = edits;
            }
        }
        Ok(Some(response))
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

    pub async fn type_definition(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Vec<NavigationTarget>> {
        let value: Value = self
            .request("textDocument/typeDefinition", text_position(uri, position))
            .await?;
        Ok(navigation_targets_from_value(&value))
    }

    pub async fn implementation(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Vec<NavigationTarget>> {
        let value: Value = self
            .request("textDocument/implementation", text_position(uri, position))
            .await?;
        Ok(navigation_targets_from_value(&value))
    }

    pub async fn workspace_symbols_with_id(
        &mut self,
        request_id: Option<u64>,
        query: &str,
    ) -> Result<Vec<WorkspaceSymbolEntry>> {
        let value: Value = self
            .request_with_id(request_id, "workspace/symbol", json!({ "query": query }))
            .await?;
        Ok(workspace_symbols_from_value(&value))
    }

    pub async fn workspace_symbols(&mut self, query: &str) -> Result<Vec<WorkspaceSymbolEntry>> {
        self.workspace_symbols_with_id(None, query).await
    }

    pub async fn prepare_call_hierarchy(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Vec<CallHierarchySymbol>> {
        let value: Value = self
            .request(
                "textDocument/prepareCallHierarchy",
                text_position(uri, position),
            )
            .await?;
        Ok(call_hierarchy_symbols_from_value(&value))
    }

    pub async fn incoming_calls(
        &mut self,
        symbol: &CallHierarchySymbol,
    ) -> Result<Vec<CallHierarchyCall>> {
        let value: Value = self
            .request(
                "callHierarchy/incomingCalls",
                json!({ "item": symbol.item }),
            )
            .await?;
        Ok(call_hierarchy_calls_from_value(&value))
    }

    pub async fn outgoing_calls(
        &mut self,
        symbol: &CallHierarchySymbol,
    ) -> Result<Vec<CallHierarchyCall>> {
        let value: Value = self
            .request(
                "callHierarchy/outgoingCalls",
                json!({ "item": symbol.item }),
            )
            .await?;
        Ok(call_hierarchy_calls_from_value(&value))
    }

    pub async fn expand_macro_with_id(
        &mut self,
        request_id: Option<u64>,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<MacroExpansion>> {
        let value: Value = self
            .request_with_id(
                request_id,
                "rust-analyzer/expandMacro",
                text_position(uri, position),
            )
            .await?;
        Ok(macro_expansion_from_value(&value))
    }

    pub async fn expand_macro(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<MacroExpansion>> {
        self.expand_macro_with_id(None, uri, position).await
    }

    pub async fn semantic_tokens_full(&mut self, uri: &Uri) -> Result<Option<Vec<SemanticToken>>> {
        let Some(legend) = self.capabilities.semantic_tokens_legend.clone() else {
            return Ok(None);
        };
        let value: Value = self
            .request(
                "textDocument/semanticTokens/full",
                json!({ "textDocument": { "uri": uri } }),
            )
            .await?;
        let Some(data) = value.get("data").and_then(Value::as_array) else {
            return Ok(None);
        };
        let data = data
            .iter()
            .filter_map(Value::as_u64)
            .map(|value| value.min(u32::MAX as u64) as u32)
            .collect::<Vec<_>>();
        Ok(Some(decode_semantic_tokens(&data, &legend)))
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

    /// Drains captured stderr lines accumulated since the last call.
    pub fn take_stderr_log(&mut self) -> Vec<String> {
        self.drain_stderr_receiver();
        std::mem::take(&mut self.stderr_log).into()
    }

    /// Current captured stderr lines (non-destructive snapshot).
    pub fn stderr_log(&self) -> Vec<String> {
        self.stderr_log.iter().cloned().collect()
    }

    fn drain_stderr_receiver(&mut self) {
        if let Some(receiver) = &mut self.stderr_receiver {
            while let Ok(line) = receiver.try_recv() {
                let trimmed = line.trim_end_matches(['\n', '\r']).to_owned();
                if self.stderr_log.len() >= MAX_STDERR_LOG_LINES {
                    self.stderr_log.pop_front();
                }
                self.stderr_log.push_back(trimmed);
            }
        }
    }

    pub fn take_workspace_updates(&mut self) -> Vec<(Uri, String)> {
        std::mem::take(&mut self.workspace_updates)
    }

    pub fn take_workspace_resource_updates(&mut self) -> Vec<WorkspaceResourceUpdate> {
        std::mem::take(&mut self.workspace_resource_updates)
    }

    pub async fn poll_notification(&mut self) -> Result<()> {
        self.drain_stderr_receiver();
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
                    .and_then(|edit| {
                        ensure_edit_allowed(self.allow_destructive_edits, &edit)?;
                        self.apply_workspace_text_edit(edit)
                    });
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
        self.drain_stderr_receiver();
        if !process_diagnostics(&message, &mut self.diagnostics) {
            self.push_notification(message);
        }
        Ok(())
    }

    /// Queues a server notification, dropping the oldest one past the cap:
    /// nothing consumes them yet, so the queue must stay bounded.
    fn push_notification(&mut self, message: Value) {
        if self.notifications.len() >= MAX_PENDING_NOTIFICATIONS {
            self.notifications.remove(0);
        }
        self.notifications.push(message);
    }

    fn apply_workspace_text_edit(&mut self, edit: WorkspaceEdit) -> Result<()> {
        let root = uri_path(&self.workspace_uri).context("invalid workspace root URI")?;
        let open_documents = self
            .open_documents
            .iter()
            .filter_map(|(uri, text)| uri_path(uri).map(|path| (path, text.clone())))
            .collect::<HashMap<_, _>>();
        let outcome = apply_workspace_edit(&root, &edit, &open_documents)?;
        // Resource operations run first so followed text edits address the
        // renamed/created paths, then open-buffer contents are delivered.
        for update in outcome.resource_updates {
            match &update {
                WorkspaceResourceUpdate::Created(_) => {}
                WorkspaceResourceUpdate::Renamed { old_uri, new_uri } => {
                    if let Some(text) = self.open_documents.remove(old_uri) {
                        self.open_documents.insert(new_uri.clone(), text);
                    }
                }
                WorkspaceResourceUpdate::Deleted(uri) => {
                    self.open_documents.remove(uri);
                }
            }
            self.workspace_resource_updates.push(update);
        }
        for (path, text) in outcome.open_updates {
            let uri = file_uri(&path)?;
            self.open_documents.insert(uri.clone(), text.clone());
            self.workspace_updates.push((uri, text));
        }
        Ok(())
    }

    /// Replaces the per-request timeout. Useful for tests and short probes.
    pub fn set_request_timeout(&mut self, timeout: Duration) {
        self.request_timeout = timeout;
    }

    /// Controls whether `workspace/applyEdit` may create, rename or delete
    /// files. The application disables it for untrusted workspaces.
    pub fn set_allow_destructive_edits(&mut self, allow: bool) {
        self.allow_destructive_edits = allow;
    }

    /// Politely stops the server, killing it if it does not exit in time.
    async fn stop(&mut self) -> Result<()> {
        let _ = tokio::time::timeout(
            SHUTDOWN_TIMEOUT,
            self.request::<Value>("shutdown", Value::Null),
        )
        .await;
        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, self.notify("exit", Value::Null)).await;
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        }
        Ok(())
    }

    pub async fn shutdown(mut self) -> Result<()> {
        self.stop().await?;
        Ok(())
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
        if self.poisoned {
            bail!("language server connection is no longer usable");
        }
        let timeout = self.request_timeout;
        // One deadline for the whole round trip: a server that keeps sending
        // unrelated messages cannot extend the request forever.
        let deadline = tokio::time::Instant::now() + timeout;
        let write = tokio::time::timeout_at(
            deadline,
            self.write_message(
                &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
            ),
        )
        .await;
        if write.is_err() {
            // A partially written frame desynchronizes the protocol: poison
            // the client so no later request reuses this stream.
            self.poisoned = true;
            let _ = self.child.start_kill();
        }
        write
            .map_err(|_| anyhow::anyhow!("LSP request {method} timed out after {timeout:?}"))??;
        loop {
            let message = tokio::time::timeout_at(deadline, self.messages.recv())
                .await
                .map_err(|_| anyhow::anyhow!("LSP request {method} timed out after {timeout:?}"))?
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
                self.push_notification(message);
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
