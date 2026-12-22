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

pub fn file_uri(path: &Path) -> Result<Uri> {
    let url = url::Url::from_file_path(path)
        .map_err(|_| anyhow::anyhow!("path cannot be represented as a file URI"))?;
    Uri::from_str(url.as_str()).context("invalid file URI")
}

pub fn uri_path(uri: &Uri) -> Option<std::path::PathBuf> {
    url::Url::parse(uri.as_str()).ok()?.to_file_path().ok()
}
