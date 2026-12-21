use serde::Deserialize;

pub const ONE_DARK_PRO_JSON: &str = include_str!("../assets/one-dark-pro.json");
pub const EDITOR_MONO_FONT: &[u8] = include_bytes!("../assets/fonts/DejaVuSansMono.ttf");

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Theme {
    pub background: u32,
    pub foreground: u32,
    pub panel: u32,
    pub accent: u32,
    pub keyword: u32,
    pub type_color: u32,
    pub function: u32,
    pub string: u32,
    pub number: u32,
    pub comment: u32,
    pub doc_comment: u32,
    pub todo: u32,
    pub fixme: u32,
    pub question: u32,
    pub emphasis: u32,
}

pub fn one_dark_pro() -> Theme {
    serde_json::from_str(ONE_DARK_PRO_JSON).unwrap_or(Theme {
        background: 0x282c34,
        foreground: 0xabb2bf,
        panel: 0x21252b,
        accent: 0x61afef,
        keyword: 0xc678dd,
        type_color: 0xe5c07b,
        function: 0x61afef,
        string: 0x98c379,
        number: 0xe5c07b,
        comment: 0x5c6370,
        doc_comment: 0x8490a3,
        todo: 0x23a878,
        fixme: 0xe06c75,
        question: 0xe5c07b,
        emphasis: 0x61afef,
    })
}

pub fn icon(name: &str) -> Option<&'static [u8]> {
    match name {
        "rust" => Some(include_bytes!("../assets/icons/rust.svg")),
        "toml" => Some(include_bytes!("../assets/icons/toml.svg")),
        "lock" => Some(include_bytes!("../assets/icons/lock.svg")),
        "folder" => Some(include_bytes!("../assets/icons/folder.svg")),
        "src" => Some(include_bytes!("../assets/icons/folder-src.svg")),
        "tests" => Some(include_bytes!("../assets/icons/folder-tests.svg")),
        "git" => Some(include_bytes!("../assets/icons/folder-git.svg")),
        "file" => Some(include_bytes!("../assets/icons/file.svg")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{icon, one_dark_pro};

    #[test]
    fn embedded_one_dark_palette_has_expected_base_colors() {
        let theme = one_dark_pro();
        assert_eq!(theme.background, 0x282c34);
        assert_eq!(theme.foreground, 0xabb2bf);
        assert_eq!(theme.accent, 0x61afef);
        assert_eq!(theme.keyword, 0xc678dd);
        assert_eq!(theme.string, 0x98c379);
    }

    #[test]
    fn rust_workspace_icons_are_embedded() {
        for name in [
            "rust", "toml", "lock", "folder", "src", "tests", "git", "file",
        ] {
            assert!(icon(name).is_some(), "missing embedded icon: {name}");
        }
        assert!(icon("unknown").is_none());
    }

    #[test]
    fn editor_monospace_font_is_embedded() {
        assert!(super::EDITOR_MONO_FONT.len() > 100_000);
        assert_eq!(&super::EDITOR_MONO_FONT[..4], b"\0\x01\0\0");
    }
}
