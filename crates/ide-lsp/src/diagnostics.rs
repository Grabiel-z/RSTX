use super::*;

pub(crate) fn process_diagnostics(
    message: &Value,
    diagnostics: &mut Vec<(Uri, Vec<Diagnostic>)>,
) -> bool {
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
