use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TomlSyntaxError {
    pub range: Range<usize>,
    pub message: String,
}

pub fn validate_toml(source: &str) -> Vec<TomlSyntaxError> {
    taplo::parser::parse(source)
        .errors
        .into_iter()
        .map(|error| TomlSyntaxError {
            range: u32::from(error.range.start()) as usize..u32::from(error.range.end()) as usize,
            message: error.message,
        })
        .collect()
}

pub fn format_toml(source: &str) -> String {
    taplo::formatter::format(source, taplo::formatter::Options::default())
}
