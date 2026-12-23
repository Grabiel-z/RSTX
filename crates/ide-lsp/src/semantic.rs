use super::*;

/// Maximum number of semantic tokens kept per document response.
pub const MAX_SEMANTIC_TOKENS: usize = 50_000;

/// Semantic token legend advertised by the language server in `initialize`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SemanticTokensLegend {
    pub token_types: Vec<String>,
    pub token_modifiers: Vec<String>,
}

/// One decoded semantic token in LSP coordinates (zero-based line, UTF-16
/// character offset, UTF-16 length).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SemanticToken {
    pub line: u32,
    pub start: u32,
    pub length: u32,
    pub token_type: String,
    pub modifiers: Vec<String>,
}

/// Server capabilities relevant to Rust intelligence features.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ServerCapabilities {
    pub semantic_tokens_legend: Option<SemanticTokensLegend>,
    pub supports_call_hierarchy: bool,
    pub supports_workspace_symbols: bool,
    pub supports_type_definition: bool,
    pub supports_implementation: bool,
}

pub(crate) fn server_capabilities_from_initialize(initialize_result: &Value) -> ServerCapabilities {
    let capabilities = initialize_result.get("capabilities");
    let provider_enabled = |key: &str| {
        capabilities
            .and_then(|capabilities| capabilities.get(key))
            .is_some_and(|value| !value.is_null() && value != &Value::Bool(false))
    };
    let semantic_tokens_legend = capabilities
        .and_then(|capabilities| capabilities.get("semanticTokensProvider"))
        .and_then(semantic_tokens_legend_from_value);
    ServerCapabilities {
        semantic_tokens_legend,
        supports_call_hierarchy: provider_enabled("callHierarchyProvider"),
        supports_workspace_symbols: provider_enabled("workspaceSymbolProvider"),
        supports_type_definition: provider_enabled("typeDefinitionProvider"),
        supports_implementation: provider_enabled("implementationProvider"),
    }
}

pub(crate) fn semantic_tokens_legend_from_value(value: &Value) -> Option<SemanticTokensLegend> {
    let legend = if value.get("legend").is_some() {
        value.get("legend")?
    } else {
        value
    };
    if value.get("full") == Some(&Value::Bool(false)) && value.get("legend").is_some() {
        return None;
    }
    let token_types = legend
        .get("tokenTypes")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let token_modifiers = legend
        .get("tokenModifiers")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |modifiers| {
            modifiers
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    Some(SemanticTokensLegend {
        token_types,
        token_modifiers,
    })
}

/// Decodes the relative `data` array of `textDocument/semanticTokens/full`
/// with the legend returned by the server.
pub fn decode_semantic_tokens(data: &[u32], legend: &SemanticTokensLegend) -> Vec<SemanticToken> {
    let mut tokens = Vec::new();
    let mut line = 0u32;
    let mut start = 0u32;
    for chunk in data.as_chunks::<5>().0 {
        let &[delta_line, delta_start, length, token_type, modifiers] = chunk;
        if delta_line > 0 {
            line = line.saturating_add(delta_line);
            start = delta_start;
        } else {
            start = start.saturating_add(delta_start);
        }
        let Some(name) = legend.token_types.get(token_type as usize) else {
            continue;
        };
        let modifiers = (0..32)
            .filter(|bit| modifiers & (1 << bit) != 0)
            .filter_map(|bit| legend.token_modifiers.get(bit as usize).cloned())
            .collect();
        tokens.push(SemanticToken {
            line,
            start,
            length,
            token_type: name.clone(),
            modifiers,
        });
        if tokens.len() >= MAX_SEMANTIC_TOKENS {
            break;
        }
    }
    tokens
}
