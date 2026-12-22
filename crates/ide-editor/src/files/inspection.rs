use super::*;

pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;
pub const LARGE_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const LARGE_LINE_CHARS: usize = 10_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InspectedFile {
    Text { text: String, large_file_mode: bool },
    Binary,
}

pub fn is_binary_prefix(prefix: &[u8]) -> bool {
    if prefix.contains(&0) {
        return true;
    }
    match std::str::from_utf8(prefix) {
        Ok(_) => false,
        Err(error) => error.error_len().is_some(),
    }
}

pub fn has_long_line(text: &str) -> bool {
    text.lines()
        .any(|line| line.chars().count() > LARGE_LINE_CHARS)
}

pub fn large_file_mode(size: u64, text: &str) -> bool {
    size > LARGE_FILE_BYTES || has_long_line(text)
}

pub fn inspect_file(path: &Path) -> std::io::Result<InspectedFile> {
    let size = std::fs::metadata(path)?.len();
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(BINARY_SNIFF_BYTES as u64)
        .read_to_end(&mut bytes)?;
    if is_binary_prefix(&bytes) {
        return Ok(InspectedFile::Binary);
    }
    file.read_to_end(&mut bytes)?;
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(InspectedFile::Binary);
    };
    if text.contains('\0') {
        return Ok(InspectedFile::Binary);
    }
    let large_file_mode = large_file_mode(size, &text);
    Ok(InspectedFile::Text {
        text,
        large_file_mode,
    })
}
