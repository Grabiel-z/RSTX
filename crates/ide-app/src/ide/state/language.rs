use super::*;

pub(crate) type SemanticTokensReply = Result<Option<(u64, Vec<ide_lsp::SemanticToken>)>, String>;

#[derive(Clone, Copy, Debug)]
pub(crate) struct HoverAnchor {
    pub(crate) line: usize,
    pub(crate) local_x: f32,
}

pub(crate) const INLAY_HINT_MARGIN_LINES: u32 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlayWindow {
    pub(crate) path: PathBuf,
    pub(crate) start_line: u32,
    pub(crate) end_line: u32,
    pub(crate) fingerprint: u64,
    pub(crate) start: ide_lsp::Position,
    pub(crate) end: ide_lsp::Position,
}

#[derive(Clone)]
pub(crate) struct LspControl {
    pub(crate) handle: ide_lsp::LspHandle,
    pub(crate) cancel: tokio::sync::mpsc::UnboundedSender<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LspRequestKind {
    Hover,
    Completion,
    InlayHints,
    WorkspaceSymbols,
    MacroExpansion,
    SemanticTokens,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CallDirection {
    Incoming,
    Outgoing,
}

#[derive(Clone, Debug)]
pub(crate) struct CallHierarchyState {
    pub(crate) root: ide_lsp::CallHierarchySymbol,
    pub(crate) direction: CallDirection,
    pub(crate) items: Vec<ide_lsp::CallHierarchyCall>,
    pub(crate) index: usize,
    pub(crate) loading: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct RenamePrompt {
    pub(crate) path: PathBuf,
    pub(crate) position: ide_lsp::Position,
    pub(crate) text: String,
    pub(crate) anchor: (f32, f32),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SymbolItem {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) line: usize,
}

pub(crate) type LspCompletionResult = (
    Vec<ide_lsp::CompletionEntry>,
    Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
);
pub(crate) enum LspActorUpdate {
    Diagnostics(Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>),
    WorkspaceText(Vec<(PathBuf, String)>),
    WorkspaceResources(Vec<ide_lsp::WorkspaceResourceUpdate>),
    Control(LspControl),
    StartFailed(String),
    StderrBatch(Vec<String>),
    ServerInfo(Option<(String, Option<String>)>),
    State(LspServerState),
}

pub(crate) fn install_lsp_control(
    client: &LspClient,
    updates: &tokio::sync::mpsc::UnboundedSender<LspActorUpdate>,
) {
    let (cancel_sender, mut cancel_receiver) = tokio::sync::mpsc::unbounded_channel::<u64>();
    let handle = client.handle();
    let cancel_handle = handle.clone();
    tokio::spawn(async move {
        while let Some(id) = cancel_receiver.recv().await {
            if cancel_handle.cancel_request(id).await.is_err() {
                break;
            }
        }
    });
    let _ = updates.send(LspActorUpdate::Control(LspControl {
        handle,
        cancel: cancel_sender,
    }));
}
pub(crate) type LspInlayResult = (
    Vec<ide_lsp::InlayHint>,
    Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
);

pub(crate) fn run_tokio_runtime<F: Future>(future: F) -> Result<F::Output, String> {
    static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("could not start Tokio runtime: {error}"))
    });
    match runtime {
        Ok(runtime) => Ok(runtime.block_on(future)),
        Err(error) => Err(error.clone()),
    }
}

pub(crate) enum LspCommand {
    Restart {
        documents: Vec<(PathBuf, String)>,
    },
    SetTrust(bool),
    Open {
        path: PathBuf,
        text: String,
    },
    Change {
        path: PathBuf,
        range: Option<ide_lsp::Range>,
        text: String,
    },
    Save {
        path: PathBuf,
        text: String,
    },
    Close {
        path: PathBuf,
    },
    Complete {
        path: PathBuf,
        position: ide_lsp::Position,
        request_id: Option<u64>,
        reply: tokio::sync::oneshot::Sender<LspCompletionResult>,
    },
    InlayHints {
        path: PathBuf,
        start: ide_lsp::Position,
        end: ide_lsp::Position,
        request_id: Option<u64>,
        reply: tokio::sync::oneshot::Sender<LspInlayResult>,
    },
    Definition {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Option<(PathBuf, usize)>>,
    },
    References {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Vec<(PathBuf, usize)>>,
    },
    CodeActions {
        path: PathBuf,
        position: ide_lsp::Position,
        diagnostics: Vec<ide_lsp::Diagnostic>,
        reply: tokio::sync::oneshot::Sender<Vec<ide_lsp::QuickFix>>,
    },
    PrepareRename {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Option<String>>,
    },
    Rename {
        path: PathBuf,
        position: ide_lsp::Position,
        new_name: String,
        reply: tokio::sync::oneshot::Sender<Option<ide_lsp::WorkspaceEdit>>,
    },
    DocumentSymbols {
        path: PathBuf,
        reply: tokio::sync::oneshot::Sender<Vec<ide_lsp::SymbolEntry>>,
    },
    Formatting {
        path: PathBuf,
        tab_size: u32,
        insert_spaces: bool,
        reply: tokio::sync::oneshot::Sender<Result<Vec<ide_lsp::TextEdit>, String>>,
    },
    Hover {
        path: PathBuf,
        position: ide_lsp::Position,
        request_id: Option<u64>,
        reply: tokio::sync::oneshot::Sender<Option<ide_lsp::HoverInfo>>,
    },
    TypeDefinition {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Vec<ide_lsp::NavigationTarget>>,
    },
    Implementation {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Vec<ide_lsp::NavigationTarget>>,
    },
    WorkspaceSymbols {
        query: String,
        request_id: Option<u64>,
        reply: tokio::sync::oneshot::Sender<Result<Vec<ide_lsp::WorkspaceSymbolEntry>, String>>,
    },
    PrepareCallHierarchy {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Result<Vec<ide_lsp::CallHierarchySymbol>, String>>,
    },
    IncomingCalls {
        item: ide_lsp::CallHierarchySymbol,
        reply: tokio::sync::oneshot::Sender<Result<Vec<ide_lsp::CallHierarchyCall>, String>>,
    },
    OutgoingCalls {
        item: ide_lsp::CallHierarchySymbol,
        reply: tokio::sync::oneshot::Sender<Result<Vec<ide_lsp::CallHierarchyCall>, String>>,
    },
    ExpandMacro {
        path: PathBuf,
        position: ide_lsp::Position,
        request_id: Option<u64>,
        reply: tokio::sync::oneshot::Sender<Result<Option<ide_lsp::MacroExpansion>, String>>,
    },
    SemanticTokens {
        path: PathBuf,
        revision: u64,
        request_id: Option<u64>,
        reply: tokio::sync::oneshot::Sender<SemanticTokensReply>,
    },
}

/// LSP server lifecycle state exposed to the UI.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[allow(dead_code)]
pub(crate) enum LspServerState {
    #[default]
    NotStarted,
    NotInstalled,
    Starting,
    Initializing,
    Running,
    Restarting,
    Failed,
    Stopped,
}
pub(crate) struct LanguageState {
    pub(crate) lsp_sender: Option<tokio::sync::mpsc::UnboundedSender<LspCommand>>,
    pub(crate) lsp_control: Option<LspControl>,
    pub(crate) hover_request_id: Option<u64>,
    pub(crate) completion_request_id: Option<u64>,
    pub(crate) inlay_request_id: Option<u64>,
    pub(crate) completions: Vec<ide_lsp::CompletionEntry>,
    pub(crate) completion_index: usize,
    pub(crate) snippet_tabstops: Vec<std::ops::Range<usize>>,
    pub(crate) snippet_index: usize,
    pub(crate) snippet_start: usize,
    pub(crate) completion_anchor: (f32, f32),
    pub(crate) lsp_diagnostics: Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
    pub(crate) completion_generation: u64,
    pub(crate) inlay_generation: u64,
    pub(crate) last_inlay_window: Option<InlayWindow>,
    pub(crate) pending_inlay_window: Option<InlayWindow>,
    pub(crate) quick_fixes: Vec<ide_lsp::QuickFix>,
    pub(crate) quick_fixes_anchor: (f32, f32),
    pub(crate) rename_prompt: Option<RenamePrompt>,
    pub(crate) symbols: Vec<SymbolItem>,
    pub(crate) inlay_hints: Vec<(PathBuf, Vec<ide_lsp::InlayHint>)>,
    pub(crate) hover_text: Option<String>,
    pub(crate) hover_format: ide_lsp::HoverFormat,
    pub(crate) hover_range: Option<ide_lsp::Range>,
    pub(crate) hover_blocks: Vec<HoverBlock>,
    pub(crate) hover_generation: u64,
    pub(crate) last_hover_position: Option<(PathBuf, u32, u32)>,
    pub(crate) hover_anchor: Option<HoverAnchor>,
    pub(crate) path_completions: Vec<String>,
    pub(crate) path_completion_generation: u64,
    pub(crate) workspace_symbol_request_id: Option<u64>,
    pub(crate) workspace_symbol_generation: u64,
    pub(crate) workspace_symbols: Vec<ide_lsp::WorkspaceSymbolEntry>,
    pub(crate) call_hierarchy: Option<CallHierarchyState>,
    pub(crate) call_hierarchy_generation: u64,
    pub(crate) macro_request_id: Option<u64>,
    pub(crate) macro_generation: u64,
    pub(crate) semantic_request_id: Option<u64>,
    pub(crate) semantic_generation: u64,
    pub(crate) semantic_supported: Option<bool>,
    pub(crate) error_explanations: Vec<(String, String)>,
    /// LSP server lifecycle state for UI display.
    #[allow(dead_code)]
    pub(crate) lsp_state: LspServerState,
    /// Captured stderr lines from rust-analyzer.
    #[allow(dead_code)]
    pub(crate) lsp_stderr: Vec<String>,
    #[allow(dead_code)]
    pub(crate) lsp_server_name: Option<String>,
    #[allow(dead_code)]
    pub(crate) lsp_server_version: Option<String>,
    #[allow(dead_code)]
    pub(crate) lsp_last_error: Option<String>,
}

impl LanguageState {
    pub(crate) fn new() -> Self {
        Self {
            completion_anchor: (320.0, 56.0),
            quick_fixes_anchor: (420.0, 90.0),
            ..Self::default()
        }
    }
}

impl Default for LanguageState {
    fn default() -> Self {
        Self {
            lsp_sender: None,
            lsp_control: None,
            hover_request_id: None,
            completion_request_id: None,
            inlay_request_id: None,
            completions: Vec::new(),
            completion_index: 0,
            snippet_tabstops: Vec::new(),
            snippet_index: 0,
            snippet_start: 0,
            completion_anchor: (320.0, 56.0),
            lsp_diagnostics: Vec::new(),
            completion_generation: 0,
            inlay_generation: 0,
            last_inlay_window: None,
            pending_inlay_window: None,
            quick_fixes: Vec::new(),
            quick_fixes_anchor: (420.0, 90.0),
            rename_prompt: None,
            symbols: Vec::new(),
            inlay_hints: Vec::new(),
            hover_text: None,
            hover_format: ide_lsp::HoverFormat::default(),
            hover_range: None,
            hover_blocks: Vec::new(),
            hover_generation: 0,
            last_hover_position: None,
            hover_anchor: None,
            path_completions: Vec::new(),
            path_completion_generation: 0,
            workspace_symbol_request_id: None,
            workspace_symbol_generation: 0,
            workspace_symbols: Vec::new(),
            call_hierarchy: None,
            call_hierarchy_generation: 0,
            macro_request_id: None,
            macro_generation: 0,
            semantic_request_id: None,
            semantic_generation: 0,
            semantic_supported: None,
            error_explanations: Vec::new(),
            lsp_state: LspServerState::NotStarted,
            lsp_stderr: Vec::new(),
            lsp_server_name: None,
            lsp_server_version: None,
            lsp_last_error: None,
        }
    }
}

/// Maps a semantic token type name from the server legend to an editor role.
pub(crate) fn semantic_token_kind(token_type: &str) -> TokenKind {
    match token_type {
        "namespace" | "module" | "toolModule" => TokenKind::Module,
        "type" | "class" | "enum" | "interface" | "struct" | "union" | "typeParameter"
        | "typeAlias" | "builtin" => TokenKind::Type,
        "parameter" => TokenKind::Parameter,
        "variable" | "selfKeyword" | "local" => TokenKind::Variable,
        "property" | "enumMember" | "field" | "event" => TokenKind::Property,
        "function" => TokenKind::Function,
        "method" => TokenKind::Method,
        "macro" | "procMacro" | "derive" | "deriveHelper" => TokenKind::Macro,
        "keyword" | "modifier" | "operator" => TokenKind::Keyword,
        "comment" | "documentation" => TokenKind::Comment,
        "string" | "regexp" | "formatSpecifier" | "escapeSequence" => TokenKind::String,
        "number" => TokenKind::Number,
        "lifetime" | "label" => TokenKind::Lifetime,
        "attribute" | "builtinAttribute" | "decorator" => TokenKind::Attribute,
        _ => TokenKind::Plain,
    }
}

fn utf16_column_to_chars(line: &str, column: u32) -> usize {
    let mut utf16 = 0u32;
    let mut chars = 0usize;
    for character in line.chars() {
        if utf16 >= column {
            break;
        }
        utf16 = utf16.saturating_add(character.len_utf16() as u32);
        chars += 1;
    }
    chars
}

/// Converts semantic tokens (UTF-16 LSP coordinates) into byte spans for the
/// current document text.
pub(crate) fn semantic_spans_from_tokens(
    rope: &Rope,
    tokens: &[ide_lsp::SemanticToken],
) -> Vec<SyntaxSpan> {
    let mut spans = Vec::with_capacity(tokens.len());
    for token in tokens.iter().take(ide_lsp::MAX_SEMANTIC_TOKENS) {
        let line_index = token.line as usize;
        if line_index >= rope.len_lines() || token.length == 0 {
            continue;
        }
        let line = rope.line(line_index).to_string();
        let start_chars = utf16_column_to_chars(&line, token.start);
        let end_chars = utf16_column_to_chars(&line, token.start.saturating_add(token.length));
        if end_chars <= start_chars {
            continue;
        }
        let line_start = rope.line_to_char(line_index);
        let start = rope.char_to_byte((line_start + start_chars).min(rope.len_chars()));
        let end = rope.char_to_byte((line_start + end_chars).min(rope.len_chars()));
        if start >= end {
            continue;
        }
        spans.push(SyntaxSpan {
            range: start..end,
            kind: semantic_token_kind(&token.token_type),
            modifiers: SemanticModifiers::from_names(&token.modifiers),
        });
    }
    spans
}
