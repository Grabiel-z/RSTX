use std::{path::Path, str::FromStr};

use anyhow::{Context, Result, bail};
use lsp_types::{CompletionResponse, GotoDefinitionResponse, Hover};
pub use lsp_types::{
    Diagnostic, DiagnosticSeverity, DocumentChanges, InlayHint, OneOf, Position, Range, TextEdit,
    Uri, WorkspaceEdit,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub struct LspClient {
    child: Child,
    input: ChildStdin,
    messages: tokio::sync::mpsc::UnboundedReceiver<Result<Value, String>>,
    next_id: u64,
    workspace_uri: Uri,
    diagnostics: Vec<(Uri, Vec<Diagnostic>)>,
    notifications: Vec<Value>,
}

impl LspClient {
    pub async fn restart(&mut self, server: &Path, workspace: &Path) -> Result<()> {
        let replacement = Self::spawn(server, workspace).await?;
        let previous = std::mem::replace(self, replacement);
        let _ = previous.shutdown().await;
        Ok(())
    }

    pub async fn spawn(server: &Path, workspace: &Path) -> Result<Self> {
        let mut child = Command::new(server)
            .arg("--stdio")
            .current_dir(workspace)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .with_context(|| format!("could not start language server {}", server.display()))?;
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
        let mut client = Self {
            child,
            input,
            messages,
            next_id: 1,
            workspace_uri: workspace_uri.clone(),
            diagnostics: Vec::new(),
            notifications: Vec::new(),
        };
        let root_uri = workspace_uri;
        let _: Value = client
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri,
                    "capabilities": {
                        "textDocument": {
                            "completion": { "completionItem": { "snippetSupport": true } },
                            "hover": { "contentFormat": ["markdown", "plaintext"] },
                            "definition": {},
                            "publishDiagnostics": { "relatedInformation": true },
                            "inlayHint": { "dynamicRegistration": false },
                            "codeAction": { "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["quickfix", "refactor"] } } }
                        },
                        "workspace": { "applyEdit": true, "workspaceFolders": true }
                    },
                    "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }]
                }),
            )
            .await?;
        client.notify("initialized", json!({})).await?;
        Ok(client)
    }

    pub async fn completion(
        &mut self,
        uri: &Uri,
        position: Position,
    ) -> Result<Option<CompletionResponse>> {
        self.request("textDocument/completion", text_position(uri, position))
            .await
    }

    pub async fn did_open(
        &mut self,
        uri: &Uri,
        language_id: &str,
        version: i32,
        text: &str,
    ) -> Result<()> {
        self.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": language_id, "version": version, "text": text}})).await
    }

    pub async fn did_change(&mut self, uri: &Uri, version: i32, text: &str) -> Result<()> {
        self.notify("textDocument/didChange", json!({"textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]})).await
    }

    pub async fn did_save(&mut self, uri: &Uri, text: Option<&str>) -> Result<()> {
        self.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri}, "text": text}),
        )
        .await
    }

    pub async fn hover(&mut self, uri: &Uri, position: Position) -> Result<Option<Hover>> {
        self.request("textDocument/hover", text_position(uri, position))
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

    pub async fn inlay_hints(
        &mut self,
        uri: &Uri,
        start: Position,
        end: Position,
    ) -> Result<Vec<lsp_types::InlayHint>> {
        self.request(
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
                "context": { "diagnostics": diagnostics, "only": ["quickfix"] }
            }),
        )
        .await
    }

    pub fn take_diagnostics(&mut self) -> Vec<(Uri, Vec<Diagnostic>)> {
        std::mem::take(&mut self.diagnostics)
    }

    pub fn take_notifications(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.notifications)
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
        self.write_message(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    async fn request<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> Result<T> {
        let id = self.next_id;
        self.next_id += 1;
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
        let payload = serde_json::to_vec(message).context("could not encode LSP message")?;
        self.input
            .write_all(format!("Content-Length: {}\r\n\r\n", payload.len()).as_bytes())
            .await
            .context("could not write LSP header")?;
        self.input
            .write_all(&payload)
            .await
            .context("could not write LSP message")?;
        self.input
            .flush()
            .await
            .context("could not flush LSP message")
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
                .map_or_else(Vec::new, |items| vec![Value::Null; items.len()]),
        ),
        "workspace/workspaceFolders" => json!([{ "uri": workspace, "name": "workspace" }]),
        "workspace/applyEdit" => {
            json!({"applied": false, "failureReason": "Workspace edits are applied by the IDE action UI"})
        }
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
            item.insert_text.map_or(item.label, |text| {
                if item.insert_text_format == Some(lsp_types::InsertTextFormat::SNIPPET) {
                    expand_snippet(&text)
                } else {
                    text
                }
            })
        })
        .collect()
}

fn expand_snippet(snippet: &str) -> String {
    let mut output = String::new();
    let mut chars = snippet.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '$' {
            if chars.peek() == Some(&'{') {
                chars.next();
                let mut body = String::new();
                for next in chars.by_ref() {
                    if next == '}' {
                        break;
                    }
                    body.push(next);
                }
                if let Some((_, default)) = body.split_once(':') {
                    output.push_str(default);
                }
            } else {
                while chars.peek().is_some_and(|next| next.is_ascii_digit()) {
                    chars.next();
                }
            }
        } else if character == '\\' {
            if let Some(escaped) = chars.next() {
                output.push(escaped);
            }
        } else {
            output.push(character);
        }
    }
    output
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
    use super::text_position;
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
            &json!({"items":[{}, {}, {}]}),
            &workspace,
        );
        assert_eq!(result, json!([null, null, null]));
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
