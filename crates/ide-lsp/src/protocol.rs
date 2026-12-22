use super::*;

pub(crate) fn server_supports_incremental_sync(initialize_result: &Value) -> bool {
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

pub(crate) fn did_change_full_params(uri: &Uri, version: i32, text: &str) -> Value {
    json!({
        "textDocument": { "uri": uri, "version": version },
        "contentChanges": [{ "text": text }]
    })
}

pub(crate) fn did_change_incremental_params(
    uri: &Uri,
    version: i32,
    range: Range,
    text: &str,
) -> Value {
    json!({
        "textDocument": { "uri": uri, "version": version },
        "contentChanges": [{ "range": range, "text": text }]
    })
}

pub(crate) fn did_change_incremental_notification(
    uri: &Uri,
    version: i32,
    range: Range,
    text: &str,
) -> Value {
    json_rpc_notification(
        "textDocument/didChange",
        did_change_incremental_params(uri, version, range, text),
    )
}

pub(crate) fn server_request_result(method: &str, params: &Value, workspace: &Uri) -> Value {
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

pub(crate) fn collect_symbol(item: &Value, symbols: &mut Vec<SymbolEntry>) {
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

pub(crate) fn symbol_kind_name(kind: u64) -> &'static str {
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

pub(crate) fn marked_string(marked: lsp_types::MarkedString) -> String {
    match marked {
        lsp_types::MarkedString::String(text) => text,
        lsp_types::MarkedString::LanguageString(language) => {
            format!("```{}\n{}\n```", language.language, language.value)
        }
    }
}

pub(crate) fn text_position(uri: &Uri, position: Position) -> Value {
    json!({ "textDocument": { "uri": uri }, "position": position })
}
