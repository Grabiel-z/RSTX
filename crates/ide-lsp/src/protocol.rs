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
        1 => "file",
        2 | 3 => "mod",
        4 => "crate",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "trait",
        12 => "fn",
        13 => "var",
        14 => "const",
        19 => "object",
        22 => "enum_member",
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

/// Carries the language server's hover text together with its declared format and range.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HoverInfo {
    /// Original contents returned by the language server.
    pub text: String,
    /// Format declared by the server or implied by `MarkedString`.
    pub format: HoverFormat,
    /// Optional symbol range returned by the server.
    pub range: Option<Range>,
}

/// The format declared by the language server for hover contents.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HoverFormat {
    #[default]
    Markdown,
    PlainText,
}

pub fn hover_info(hover: Option<Hover>) -> Option<HoverInfo> {
    let hover = hover?;
    let range = hover.range;
    let (text, format) = match hover.contents {
        lsp_types::HoverContents::Markup(markup) => (
            markup.value,
            match markup.kind {
                lsp_types::MarkupKind::Markdown => HoverFormat::Markdown,
                lsp_types::MarkupKind::PlainText => HoverFormat::PlainText,
            },
        ),
        lsp_types::HoverContents::Scalar(marked) => (marked_string(marked), HoverFormat::Markdown),
        lsp_types::HoverContents::Array(marked) => (
            marked
                .into_iter()
                .map(marked_string)
                .collect::<Vec<_>>()
                .join("\n\n"),
            HoverFormat::Markdown,
        ),
    };
    (!text.is_empty()).then_some(HoverInfo {
        text,
        format,
        range,
    })
}

pub fn hover_text(hover: Option<Hover>) -> Option<String> {
    hover_info(hover).map(|info| info.text)
}

pub(crate) fn marked_string(marked: lsp_types::MarkedString) -> String {
    match marked {
        lsp_types::MarkedString::String(text) => text,
        lsp_types::MarkedString::LanguageString(language) => {
            format!("```{}\n{}\n```", language.language, language.value)
        }
    }
}

fn uri_path_from_value(value: &Value) -> Option<std::path::PathBuf> {
    let uri = Uri::from_str(value.as_str()?).ok()?;
    uri_path(&uri)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NavigationTarget {
    pub path: std::path::PathBuf,
    /// One-based line for the editor.
    pub line: usize,
    /// Zero-based UTF-16 character offset on that line.
    pub character: usize,
}

fn target_from_location_value(location: &Value) -> Option<NavigationTarget> {
    let path = uri_path_from_value(location.get("uri").or_else(|| location.get("targetUri"))?)?;
    let start = location
        .get("range")
        .and_then(|range| range.get("start"))
        .or_else(|| {
            location
                .get("targetSelectionRange")
                .and_then(|range| range.get("start"))
        })
        .or_else(|| {
            location
                .get("targetRange")
                .and_then(|range| range.get("start"))
        })?;
    Some(NavigationTarget {
        path,
        line: start.get("line").and_then(Value::as_u64).unwrap_or(0) as usize + 1,
        character: start.get("character").and_then(Value::as_u64).unwrap_or(0) as usize,
    })
}

/// Parses `Location`, `LocationLink`, arrays and empty responses from
/// type definition and implementation requests.
pub fn navigation_targets_from_value(value: &Value) -> Vec<NavigationTarget> {
    let Some(items) = value.as_array() else {
        return value
            .is_object()
            .then(|| target_from_location_value(value))
            .into_iter()
            .flatten()
            .collect();
    };
    items
        .iter()
        .filter_map(target_from_location_value)
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceSymbolEntry {
    pub name: String,
    pub kind: String,
    pub container: String,
    pub path: std::path::PathBuf,
    pub line: usize,
    pub character: usize,
}

/// Parses `workspace/symbol` responses (`WorkspaceSymbol` and legacy
/// `SymbolInformation`) into navigable entries.
pub fn workspace_symbols_from_value(value: &Value) -> Vec<WorkspaceSymbolEntry> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .take(200)
        .filter_map(|item| {
            let name = item.get("name").and_then(Value::as_str)?.to_owned();
            let kind =
                symbol_kind_name(item.get("kind").and_then(Value::as_u64).unwrap_or(0)).to_owned();
            let container = item
                .get("containerName")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let location = item.get("location")?;
            let path = match uri_path_from_value(location.get("uri")?) {
                Some(path) => path,
                None => {
                    let target = target_from_location_value(location)?;
                    target.path
                }
            };
            let start = location.get("range").and_then(|range| range.get("start"))?;
            Some(WorkspaceSymbolEntry {
                name,
                kind,
                container,
                path,
                line: start.get("line").and_then(Value::as_u64).unwrap_or(0) as usize + 1,
                character: start.get("character").and_then(Value::as_u64).unwrap_or(0) as usize,
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct CallHierarchySymbol {
    pub name: String,
    pub kind: String,
    pub detail: String,
    pub path: std::path::PathBuf,
    pub line: usize,
    pub character: usize,
    /// Raw LSP item, preserved to request incoming or outgoing calls.
    pub item: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CallHierarchyCall {
    pub symbol: CallHierarchySymbol,
    /// One-based lines where the call appears inside `symbol`.
    pub call_lines: Vec<usize>,
}

fn call_hierarchy_symbol_from_value(value: &Value) -> Option<CallHierarchySymbol> {
    let name = value.get("name").and_then(Value::as_str)?.to_owned();
    let path = uri_path_from_value(value.get("uri")?)?;
    let start = value
        .get("selectionRange")
        .and_then(|range| range.get("start"))
        .or_else(|| value.get("range").and_then(|range| range.get("start")))?;
    Some(CallHierarchySymbol {
        name,
        kind: symbol_kind_name(value.get("kind").and_then(Value::as_u64).unwrap_or(0)).to_owned(),
        detail: value
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        path,
        line: start.get("line").and_then(Value::as_u64).unwrap_or(0) as usize + 1,
        character: start.get("character").and_then(Value::as_u64).unwrap_or(0) as usize,
        item: value.clone(),
    })
}

pub fn call_hierarchy_symbols_from_value(value: &Value) -> Vec<CallHierarchySymbol> {
    value.as_array().map_or_else(Vec::new, |items| {
        items
            .iter()
            .take(50)
            .filter_map(call_hierarchy_symbol_from_value)
            .collect()
    })
}

/// Parses incoming (`from`) or outgoing (`to`) call hierarchy responses.
pub fn call_hierarchy_calls_from_value(value: &Value) -> Vec<CallHierarchyCall> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .take(50)
        .filter_map(|call| {
            let symbol = call
                .get("from")
                .or_else(|| call.get("to"))
                .and_then(call_hierarchy_symbol_from_value)?;
            let call_lines = call
                .get("fromRanges")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |ranges| {
                    ranges
                        .iter()
                        .filter_map(|range| {
                            range
                                .get("start")
                                .and_then(|start| start.get("line"))
                                .and_then(Value::as_u64)
                                .map(|line| line as usize + 1)
                        })
                        .collect()
                });
            Some(CallHierarchyCall { symbol, call_lines })
        })
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MacroExpansion {
    pub name: String,
    pub expansion: String,
}

pub fn macro_expansion_from_value(value: &Value) -> Option<MacroExpansion> {
    let name = value.get("name").and_then(Value::as_str)?.to_owned();
    let expansion = value.get("expansion").and_then(Value::as_str)?.to_owned();
    (!expansion.is_empty()).then_some(MacroExpansion { name, expansion })
}

pub(crate) fn text_position(uri: &Uri, position: Position) -> Value {
    json!({ "textDocument": { "uri": uri }, "position": position })
}
