use super::*;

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
    /// Optional range returned in `textEdit` (already in UTF-16 LSP
    /// coordinates). When present it replaces the typed word on accept.
    pub edit_range: Option<Range>,
    /// `CompletionItem.additionalTextEdits`, for example Auto Import edits.
    pub additional_text_edits: Vec<TextEdit>,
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
        .take(200)
        .map(|item| {
            let (raw_insert, edit_range) = match &item.text_edit {
                Some(lsp_types::CompletionTextEdit::Edit(edit)) => {
                    (Some(edit.new_text.clone()), Some(edit.range))
                }
                Some(lsp_types::CompletionTextEdit::InsertAndReplace(edit)) => {
                    (Some(edit.new_text.clone()), Some(edit.replace))
                }
                None => (item.insert_text.clone(), None),
            };
            let (insert_text, tabstops) = raw_insert.map_or_else(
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
                edit_range,
                additional_text_edits: item.additional_text_edits.unwrap_or_default(),
            }
        })
        .collect()
}

/// Builds the `WorkspaceEdit` that inserts a completion and applies its
/// additional edits (for example `use` imports) in one transaction.
#[allow(clippy::mutable_key_type)]
pub fn completion_workspace_edit(
    uri: &Uri,
    entry: &CompletionEntry,
    insertion: TextEdit,
) -> WorkspaceEdit {
    let mut edits = entry.additional_text_edits.clone();
    edits.push(insertion);
    let mut changes = HashMap::new();
    changes.insert(uri.clone(), edits);
    WorkspaceEdit {
        changes: Some(changes),
        document_changes: None,
        change_annotations: None,
    }
}

/// Applies a completion (additional edits plus insertion) to in-memory text.
///
/// Returns the final document and the character offset where the inserted
/// completion starts, so snippet tabstops can be selected after the edit.
pub fn apply_completion_edits(
    source: &str,
    insertion: &TextEdit,
    entry: &CompletionEntry,
) -> (String, usize) {
    let insertion_start = utf16_position_to_char(source, insertion.range.start);
    let shift = entry
        .additional_text_edits
        .iter()
        .filter(|edit| edit.range.end <= insertion.range.start)
        .map(|edit| {
            let start = utf16_position_to_char(source, edit.range.start);
            let end = utf16_position_to_char(source, edit.range.end);
            edit.new_text.chars().count() as isize - (end - start) as isize
        })
        .sum::<isize>();
    let mut edits = entry.additional_text_edits.clone();
    edits.push(insertion.clone());
    let text = apply_lsp_text_edits(source, &edits);
    let start = (insertion_start as isize + shift).max(0) as usize;
    (text, start)
}

pub(crate) fn completion_kind_name(kind: Option<CompletionItemKind>) -> String {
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
        Some(CompletionItemKind::INTERFACE) => "trait".to_owned(),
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
