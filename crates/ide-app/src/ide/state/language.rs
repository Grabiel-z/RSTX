use super::*;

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
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start Tokio runtime: {error}"))?;
    Ok(runtime.block_on(future))
}

pub(crate) enum LspCommand {
    Restart {
        documents: Vec<(PathBuf, String)>,
    },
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
        reply: tokio::sync::oneshot::Sender<Option<String>>,
    },
}

/// Language intelligence state: LSP actor, diagnostics, completion, hover,
/// inlay hints, quick fixes, rename and request identifiers.
#[derive(Default)]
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
    pub(crate) hover_blocks: Vec<HoverBlock>,
    pub(crate) hover_generation: u64,
    pub(crate) last_hover_position: Option<(PathBuf, u32, u32)>,
    pub(crate) hover_anchor: Option<HoverAnchor>,
    pub(crate) path_completions: Vec<String>,
    pub(crate) path_completion_generation: u64,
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
