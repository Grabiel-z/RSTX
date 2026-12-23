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
    pub variable: u32,
    pub parameter: u32,
    pub property: u32,
    pub macro_color: u32,
    pub module: u32,
    pub lifetime: u32,
    pub attribute: u32,
}

/// Resolves a built-in palette name, falling back to One Dark Pro for unknown values.
pub fn from_name(name: &str) -> Theme {
    match name.trim().to_ascii_lowercase().as_str() {
        "one-light" | "one-light-pro" | "one light" => one_light(),
        _ => one_dark_pro(),
    }
}

/// Returns the built-in One Light palette.
pub fn one_light() -> Theme {
    Theme {
        background: 0xfafafa,
        foreground: 0x383a42,
        panel: 0xf0f0f1,
        accent: 0x4078f2,
        keyword: 0xa626a4,
        type_color: 0xc18401,
        function: 0x4078f2,
        string: 0x50a14f,
        number: 0x986801,
        comment: 0xa0a1a7,
        doc_comment: 0x6b6f76,
        todo: 0x0184bc,
        fixme: 0xe45649,
        question: 0xc18401,
        emphasis: 0x4078f2,
        variable: 0xe45649,
        parameter: 0x986801,
        property: 0xe45649,
        macro_color: 0xa626a4,
        module: 0xc18401,
        lifetime: 0x0184bc,
        attribute: 0xc18401,
    }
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
        variable: 0xe06c75,
        parameter: 0xd19a66,
        property: 0xe06c75,
        macro_color: 0xc678dd,
        module: 0xe5c07b,
        lifetime: 0x56b6c2,
        attribute: 0xe5c07b,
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
        "run" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M8 5v14l11-7z\" fill=\"currentColor\"/></svg>"),
        "debug" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M8 3 6 5m10-2 2 2M5 9h14M6 13h12m-11 4h10M9 6h6v12a3 3 0 0 1-6 0zM3 10l3 2m12-2 3 2M4 18l3-2m10 0 3 2\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "pause" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M8 5h3v14H8zM15 5h3v14h-3z\" fill=\"currentColor\"/></svg>"),
        "restart" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M20 7v5h-5M19 12a7 7 0 1 1-2-5\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "step-over" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M4 18h8V6h8m-4-4 4 4-4 4\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "step-into" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M4 6h7v12m-4-4 4 4 4-4\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "step-out" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M4 18h7V6m-4 4 4-4 4 4\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "stop" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><rect x=\"6\" y=\"6\" width=\"12\" height=\"12\" rx=\"1.5\" fill=\"currentColor\"/></svg>"),
        "check" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"m5 12 4 4L19 6\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "test" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M9 3h6m-5 0v6l-5 9a2 2 0 0 0 2 3h10a2 2 0 0 0 2-3l-5-9V3M8 15h8\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "panel" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><rect x=\"3\" y=\"4\" width=\"18\" height=\"16\" rx=\"2\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\"/><path d=\"M3 14h18\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\"/></svg>"),
        "inspector" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><circle cx=\"10.5\" cy=\"10.5\" r=\"6.5\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\"/><path d=\"m15.5 15.5 4 4M8 10h5M10.5 7.5v5\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\" stroke-linecap=\"round\"/></svg>"),
        "chevron-up" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"m6 14 6-6 6 6\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "chevron-down" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"m6 10 6 6 6-6\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"),
        "minimize" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M5 12h14\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\" stroke-linecap=\"round\"/></svg>"),
        "maximize" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><rect x=\"5\" y=\"5\" width=\"14\" height=\"14\" rx=\"1.5\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\"/></svg>"),
        "close" => Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"m6 6 12 12M18 6 6 18\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.7\" stroke-linecap=\"round\"/></svg>"),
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
            "rust",
            "toml",
            "lock",
            "folder",
            "src",
            "tests",
            "git",
            "file",
            "run",
            "debug",
            "check",
            "test",
            "panel",
            "inspector",
            "pause",
            "restart",
            "step-over",
            "step-into",
            "step-out",
            "stop",
            "chevron-up",
            "chevron-down",
            "minimize",
            "maximize",
            "close",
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
