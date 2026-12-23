use super::*;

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

/// Converts an LSP UTF-16 position into a character index in `source`.
pub fn utf16_position_to_char(source: &str, position: Position) -> usize {
    let mut line_start = 0usize;
    let mut chars = 0usize;
    for _ in 0..position.line {
        let Some(newline) = source[line_start..].find('\n') else {
            return source.chars().count();
        };
        chars += source[line_start..line_start + newline].chars().count() + 1;
        line_start += newline + 1;
    }
    let line = source[line_start..]
        .split_once('\n')
        .map_or(&source[line_start..], |(line, _)| line);
    let mut utf16 = 0usize;
    let mut line_chars = 0usize;
    for character in line.chars() {
        if utf16 + character.len_utf16() > position.character as usize {
            break;
        }
        utf16 += character.len_utf16();
        line_chars += 1;
        if utf16 == position.character as usize {
            break;
        }
    }
    chars + line_chars
}

pub fn file_uri(path: &Path) -> Result<Uri> {
    let url = url::Url::from_file_path(path)
        .map_err(|_| anyhow::anyhow!("path cannot be represented as a file URI"))?;
    Uri::from_str(url.as_str()).context("invalid file URI")
}

pub fn uri_path(uri: &Uri) -> Option<std::path::PathBuf> {
    url::Url::parse(uri.as_str()).ok()?.to_file_path().ok()
}
