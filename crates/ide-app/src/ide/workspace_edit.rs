use super::*;

/// Applies LSP text edits using the shared UTF-16 engine in `ide-lsp`.
pub(crate) fn apply_text_edits(source: &str, edits: &[ide_lsp::TextEdit]) -> String {
    ide_lsp::apply_lsp_text_edits(source, edits)
}

/// Compatibility wrapper around the unified workspace edit service for callers
/// that only have a map of disk edits. All safety checks, staging, backups and
/// rollout are delegated to `ide_lsp::apply_workspace_edit`.
/// `lsp_types::Uri` has interior mutability; the map is built and consumed
/// locally without exposing its keys, so hashing it is safe.
#[allow(clippy::mutable_key_type)]
#[cfg(test)]
pub(crate) fn apply_disk_text_edits(
    edits_by_path: &std::collections::BTreeMap<PathBuf, Vec<ide_lsp::TextEdit>>,
) -> std::io::Result<()> {
    if edits_by_path.is_empty() {
        return Ok(());
    }
    let canonical_parent = |path: &Path| -> std::io::Result<PathBuf> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::canonicalize(parent).map_err(std::io::Error::other)
    };
    let first = edits_by_path.keys().next().expect("map is not empty");
    let mut root = canonical_parent(first)?;
    for path in edits_by_path.keys() {
        let parent = canonical_parent(path)?;
        while !parent.starts_with(&root) {
            let Some(next) = root.parent() else {
                break;
            };
            root = next.to_path_buf();
        }
    }
    let changes = edits_by_path
        .iter()
        .map(|(path, edits)| {
            ide_lsp::file_uri(path)
                .map(|uri| (uri, edits.clone()))
                .map_err(std::io::Error::other)
        })
        .collect::<std::io::Result<HashMap<_, _>>>()?;
    let edit = ide_lsp::WorkspaceEdit {
        changes: Some(changes),
        document_changes: None,
        change_annotations: None,
    };
    ide_lsp::apply_workspace_edit(&root, &edit, &HashMap::new())
        .map(|_| ())
        .map_err(std::io::Error::other)
}

pub(crate) fn format_rust_with_rustfmt(path: &Path, content: &str) -> std::io::Result<String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .current_dir(path.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take()
        && let Err(error) = stdin.write_all(content.as_bytes())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(std::io::Error::other("rustfmt returned an error"));
    }
    String::from_utf8(output.stdout).map_err(|error| std::io::Error::other(error.to_string()))
}

pub(crate) fn lsp_position_for_char(rope: &Rope, char_index: usize) -> ide_lsp::Position {
    let index = char_index.min(rope.len_chars());
    let line = rope.char_to_line(index);
    let line_start = rope.line_to_char(line);
    let character = rope
        .slice(line_start..index)
        .chars()
        .map(char::len_utf16)
        .sum::<usize>() as u32;
    ide_lsp::Position::new(line as u32, character)
}

pub(crate) fn lsp_change_for_ropes(
    old: &Rope,
    new: &Rope,
    change: &BufferChange,
) -> (ide_lsp::Range, String) {
    let old_len = old.len_chars();
    let start = change.start_char.min(old_len);
    let old_end = change.old_end_char.min(old_len).max(start);
    let new_len = new.len_chars();
    let new_start = start.min(new_len);
    let new_end = change.new_end_char.min(new_len).max(new_start);
    (
        ide_lsp::Range::new(
            lsp_position_for_char(old, start),
            lsp_position_for_char(old, old_end),
        ),
        new.slice(new_start..new_end).to_string(),
    )
}

pub(crate) fn lsp_position_to_char(text: &ropey::Rope, position: ide_lsp::Position) -> usize {
    let line = (position.line as usize).min(text.len_lines().saturating_sub(1));
    let line_start = text.line_to_char(line);
    let mut utf16 = 0usize;
    let mut chars = 0usize;
    for character in text.line(line).chars() {
        if utf16 >= position.character as usize || character == '\n' {
            break;
        }
        utf16 += character.len_utf16();
        chars += 1;
    }
    line_start + chars
}

pub(crate) fn byte_offset_position(text: &str, offset: usize) -> ide_lsp::Position {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &text[..end];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let character = prefix
        .rsplit('\n')
        .next()
        .map_or(0, |tail| tail.encode_utf16().count()) as u32;
    ide_lsp::Position::new(line, character)
}
