use std::{collections::HashMap, sync::LazyLock};

use serde::{Deserialize, Serialize};

const UI_ES_JSON: &str = include_str!("../locales/es/ui.json");
const UI_EN_JSON: &str = include_str!("../locales/en/ui.json");
const DIAGNOSTICS_ES_JSON: &str = include_str!("../locales/es/diagnostics.json");
const HOVER_ES_JSON: &str = include_str!("../locales/es/hover_std.json");

static UI_ES: LazyLock<HashMap<String, String>> = LazyLock::new(|| parse_map(UI_ES_JSON));
static UI_EN: LazyLock<HashMap<String, String>> = LazyLock::new(|| parse_map(UI_EN_JSON));
static DIAGNOSTICS_ES: LazyLock<HashMap<String, DiagnosticTranslation>> =
    LazyLock::new(|| parse_map(DIAGNOSTICS_ES_JSON));
static HOVER_ES: LazyLock<HashMap<String, String>> = LazyLock::new(|| parse_map(HOVER_ES_JSON));

fn parse_map<T: for<'de> Deserialize<'de>>(source: &str) -> HashMap<String, T> {
    serde_json::from_str(source).expect("embedded i18n dictionary must be valid JSON")
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Es,
    En,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct DiagnosticTranslation {
    pub title: String,
    pub tip: String,
}

#[derive(Clone, Debug, Default)]
pub struct I18n {
    language: Language,
}

impl I18n {
    pub fn new(language: Language) -> Self {
        Self { language }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        let dictionary = match self.language {
            Language::Es => &*UI_ES,
            Language::En => &*UI_EN,
        };
        dictionary.get(key).map_or(key, String::as_str)
    }

    pub fn explain_diagnostic(&self, code: &str) -> Option<DiagnosticTranslation> {
        if self.language != Language::Es {
            return None;
        }
        DIAGNOSTICS_ES.get(code).cloned()
    }

    pub fn translate_hover(&self, raw_markdown: &str) -> String {
        if self.language == Language::En {
            return raw_markdown.to_owned();
        }
        let Some(entry) = hover_explanation(raw_markdown) else {
            return raw_markdown.to_owned();
        };
        format!("{entry}\n\n{raw_markdown}")
    }
}

fn hover_explanation(raw_markdown: &str) -> Option<&'static str> {
    let code = first_rust_code_block(raw_markdown)?;
    let symbol = main_hover_symbol(&code)?;
    HOVER_ES.get(&symbol).map(String::as_str)
}

fn first_rust_code_block(markdown: &str) -> Option<String> {
    let mut lines = markdown.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        let Some(info) = trimmed.strip_prefix("```") else {
            continue;
        };
        let language = info.split_whitespace().next().unwrap_or("");
        let mut code = String::new();
        for body_line in lines.by_ref() {
            if body_line.trim() == "```" {
                break;
            }
            code.push_str(body_line);
            code.push('\n');
        }
        if language.eq_ignore_ascii_case("rust") {
            return Some(code);
        }
    }
    None
}

fn main_hover_symbol(code: &str) -> Option<String> {
    const DECL_KEYWORDS: &[&str] = &[
        "fn", "struct", "enum", "trait", "type", "const", "static", "mod", "union",
    ];
    let header = code.lines().map(str::trim).find(|line| !line.is_empty())?;
    if header.starts_with('[') && header.contains(']') && HOVER_ES.contains_key("Slice") {
        return Some("Slice".to_owned());
    }
    let tokens = hover_tokens(header);
    if tokens.len() == 1 && HOVER_ES.contains_key(&tokens[0]) {
        return Some(tokens[0].clone());
    }
    let has_declaration = tokens
        .iter()
        .any(|token| DECL_KEYWORDS.contains(&token.as_str()));
    if has_declaration {
        for pair in tokens.windows(2) {
            let name = &pair[1];
            if DECL_KEYWORDS.contains(&pair[0].as_str())
                && !DECL_KEYWORDS.contains(&name.as_str())
                && HOVER_ES.contains_key(name)
            {
                return Some(name.clone());
            }
        }
        return None;
    }
    let head = header
        .chars()
        .take_while(|character| {
            character.is_alphanumeric() || *character == '_' || *character == ':'
        })
        .collect::<String>();
    let head = head.trim_end_matches(':');
    let last = head.rsplit("::").next().unwrap_or("");
    if !last.is_empty() && HOVER_ES.contains_key(last) {
        return Some(last.to_owned());
    }
    None
}

fn hover_tokens(text: &str) -> Vec<String> {
    text.split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        DIAGNOSTICS_ES, DIAGNOSTICS_ES_JSON, HOVER_ES, HOVER_ES_JSON, I18n, Language, UI_EN,
        UI_EN_JSON, UI_ES, UI_ES_JSON,
    };
    use std::collections::HashSet;

    #[test]
    fn embedded_dictionaries_parse_and_ui_keys_match() {
        assert!(!UI_ES.is_empty());
        assert!(!UI_EN.is_empty());
        assert!(!DIAGNOSTICS_ES.is_empty());
        assert!(!HOVER_ES.is_empty());
        let _: serde_json::Value = serde_json::from_str(UI_ES_JSON).expect("es ui json");
        let _: serde_json::Value = serde_json::from_str(UI_EN_JSON).expect("en ui json");
        let _: serde_json::Value =
            serde_json::from_str(DIAGNOSTICS_ES_JSON).expect("es diagnostics json");
        let _: serde_json::Value = serde_json::from_str(HOVER_ES_JSON).expect("es hover json");
        let es_keys = UI_ES.keys().collect::<HashSet<_>>();
        let en_keys = UI_EN.keys().collect::<HashSet<_>>();
        assert_eq!(es_keys, en_keys);
        assert_eq!(DIAGNOSTICS_ES.len(), 30);
    }

    #[test]
    fn ui_translation_falls_back_to_original_key() {
        let es = I18n::new(Language::Es);
        let en = I18n::new(Language::En);
        assert_eq!(es.t("menu.file"), "Archivo");
        assert_eq!(en.t("menu.file"), "File");
        assert_eq!(es.t("missing.key"), "missing.key");
        assert_eq!(es.t("status.ln"), "Lín");
        assert_eq!(es.t("toolbar.run"), "Ejecutar");
    }

    #[test]
    fn diagnostics_explain_known_spanish_codes_and_ignore_unknown() {
        let es = I18n::new(Language::Es);
        let translation = es.explain_diagnostic("E0382").expect("E0382 translation");
        assert!(!translation.title.is_empty());
        assert!(translation.tip.contains("clona") || translation.tip.contains("Presta"));
        assert!(es.explain_diagnostic("E9999").is_none());
        let en = I18n::new(Language::En);
        assert!(en.explain_diagnostic("E0382").is_none());
    }

    #[test]
    fn hover_translation_preserves_rust_block_and_falls_back() {
        let raw =
            "```rust\ncore::result::Result\n```\n\nA `Result` is a value that can be Ok or Err.";
        let es = I18n::new(Language::Es);
        let translated = es.translate_hover(raw);
        assert!(translated.contains("```rust\ncore::result::Result\n```"));
        assert!(translated.ends_with(raw));
        assert!(translated.starts_with(&format!("{}\n\n", HOVER_ES["Result"])));
        let unknown = "```rust\npub fn custom_fn(value: i32) -> i32\n```\n\nCustom help.";
        assert_eq!(es.translate_hover(unknown), unknown);
        let en = I18n::new(Language::En);
        assert_eq!(en.translate_hover(raw), raw);
    }

    #[test]
    fn language_serializes_as_lowercase_code_and_defaults_to_spanish() {
        assert_eq!(Language::default(), Language::Es);
        assert_eq!(serde_json::to_string(&Language::Es).unwrap(), "\"es\"");
        assert_eq!(serde_json::to_string(&Language::En).unwrap(), "\"en\"");
        assert_eq!(
            serde_json::from_str::<Language>("\"en\"").unwrap(),
            Language::En
        );
    }
}
