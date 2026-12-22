use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque, hash_map::DefaultHasher},
    future::Future,
    hash::{Hash, Hasher},
    io::{Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
};

use gpui::{
    App, AppContext, Bounds, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, QuitMode, Render, ScrollStrategy,
    TaskExt, UniformListScrollHandle, Window, WindowBounds, WindowControlArea, WindowOptions, div,
    prelude::*, px, rgb, rgba, size, svg, uniform_list,
};
use gpui::{AssetSource, Font, SharedString, StyledText, TextRun};
use gpui_platform::application;
use ide_cargo::{CargoAction, CargoDiagnostic, CargoEvent};
use ide_editor::{
    BufferChange, EditorBuffer, FoldRange, SourceLanguage, SyntaxDocument, SyntaxSpan, TokenKind,
    actual_to_visible_line, fold_range_for_line, hidden_line_ranges, visible_line_count,
    visible_to_actual_line,
};
use ide_i18n::{I18n, Language};
use ide_lsp::LspClient;
use ide_toolchain::{DataDirectories, install_codelldb, install_rust_analyzer};
use ignore::{WalkBuilder, WalkState};
use ropey::Rope;

#[derive(Clone, Debug)]
struct TreeEntry {
    path: PathBuf,
    relative: PathBuf,
    is_dir: bool,
}

const HIGHLIGHT_CACHE_MARGIN_LINES: usize = 50;

struct HighlightCache {
    revision: u64,
    line_range: Range<usize>,
    spans: Vec<SyntaxSpan>,
}

const LINE_CACHE_LIMIT: usize = 256;

#[derive(Clone, PartialEq, Eq)]
struct LineCacheKey {
    path: PathBuf,
    revision: u64,
    font_size_bits: u32,
    selections: Vec<(usize, usize)>,
    theme: u64,
    annotations: u64,
}

#[derive(Clone)]
struct CachedLine {
    text: SharedString,
    runs: Vec<TextRun>,
    line_start: usize,
    line_end: usize,
}

#[derive(Default)]
struct LineCache {
    key: Option<LineCacheKey>,
    entries: HashMap<usize, CachedLine>,
    order: VecDeque<usize>,
}

impl LineCache {
    fn prepare(&mut self, key: LineCacheKey) {
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.entries.clear();
            self.order.clear();
        }
    }

    fn get(&self, line_index: usize) -> Option<CachedLine> {
        self.entries.get(&line_index).cloned()
    }

    fn insert(&mut self, line_index: usize, line: CachedLine) {
        if !self.entries.contains_key(&line_index) {
            while self.entries.len() >= LINE_CACHE_LIMIT {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&oldest);
            }
            self.order.push_back(line_index);
        }
        self.entries.insert(line_index, line);
    }

    fn clear(&mut self) {
        self.key = None;
        self.entries.clear();
        self.order.clear();
    }
}

struct OpenDocument {
    path: PathBuf,
    buffer: EditorBuffer,
    syntax: SyntaxDocument,
    revision: u64,
    syntax_version: u64,
    pending_syntax_edits: Vec<ide_editor::InputEdit>,
    syntax_pending: bool,
    binary: bool,
    large_file_mode: bool,
    highlight_cache: HighlightCache,
    last_lsp_change: Option<(ide_lsp::Range, String)>,
    fold_ranges: Vec<FoldRange>,
    fold_version: u64,
    folded_lines: HashSet<usize>,
}

impl OpenDocument {
    fn new(
        path: PathBuf,
        buffer: EditorBuffer,
        syntax: SyntaxDocument,
        binary: bool,
        large_file_mode: bool,
    ) -> Self {
        Self {
            path,
            buffer,
            syntax,
            revision: 0,
            syntax_version: 0,
            pending_syntax_edits: Vec::new(),
            syntax_pending: false,
            binary,
            large_file_mode,
            highlight_cache: HighlightCache {
                revision: 0,
                line_range: 0..0,
                spans: Vec::new(),
            },
            last_lsp_change: None,
            fold_ranges: Vec::new(),
            fold_version: u64::MAX,
            folded_lines: HashSet::new(),
        }
    }

    fn ensure_fold_ranges(&mut self) {
        if self.fold_version == self.syntax_version {
            return;
        }
        self.fold_ranges = self.syntax.fold_ranges();
        self.fold_version = self.syntax_version;
        let fold_ranges = &self.fold_ranges;
        self.folded_lines.retain(|line| {
            fold_ranges
                .iter()
                .any(|range| range.start_line == *line && range.end_line > range.start_line)
        });
    }

    fn safe_mode(&self) -> bool {
        self.binary || self.large_file_mode
    }

    fn lsp_enabled(&self) -> bool {
        !self.safe_mode()
    }

    fn record_edit(&mut self, old_rope: &Rope, change: &BufferChange) -> bool {
        self.revision = self.revision.wrapping_add(1);
        self.folded_lines.clear();
        let new_rope = self.buffer.text().clone();
        let edit = ide_editor::input_edit_for_change(old_rope, &new_rope, change);
        self.last_lsp_change = self
            .lsp_enabled()
            .then(|| lsp_change_for_ropes(old_rope, &new_rope, change));
        let should_background = self.syntax.has_tree()
            && (ide_editor::should_parse_in_background(&new_rope)
                || self.syntax_pending
                || !self.pending_syntax_edits.is_empty());
        if should_background {
            self.pending_syntax_edits.push(edit);
            return !self.syntax_pending;
        }
        self.syntax.update_with_edit(&new_rope, &edit);
        self.syntax_version = self.revision;
        self.invalidate_highlight_cache();
        false
    }

    fn invalidate_highlight_cache(&mut self) {
        self.highlight_cache.line_range = 0..0;
        self.highlight_cache.spans.clear();
    }

    fn highlight_spans(&mut self, visible_range: Range<usize>) -> Vec<SyntaxSpan> {
        if self.safe_mode() {
            return Vec::new();
        }
        let line_count = self.buffer.line_count();
        if visible_range.start >= visible_range.end || line_count == 0 {
            return Vec::new();
        }
        let cache_start = visible_range
            .start
            .min(line_count)
            .saturating_sub(HIGHLIGHT_CACHE_MARGIN_LINES);
        let cache_end = visible_range
            .end
            .min(line_count)
            .saturating_add(HIGHLIGHT_CACHE_MARGIN_LINES)
            .min(line_count);
        let cache_is_valid = self.highlight_cache.revision == self.revision
            && self.highlight_cache.line_range.start <= cache_start
            && self.highlight_cache.line_range.end >= cache_end;
        if !cache_is_valid {
            let spans = self
                .syntax
                .highlight_line_range(&self.buffer, cache_start..cache_end);
            self.highlight_cache = HighlightCache {
                revision: self.revision,
                line_range: cache_start..cache_end,
                spans,
            };
        }
        self.highlight_cache.spans.clone()
    }
}

#[derive(Clone, Copy, Debug)]
struct HoverAnchor {
    line: usize,
    local_x: f32,
}

const INLAY_HINT_MARGIN_LINES: u32 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
struct InlayWindow {
    path: PathBuf,
    start_line: u32,
    end_line: u32,
    fingerprint: u64,
    start: ide_lsp::Position,
    end: ide_lsp::Position,
}

fn default_font_size() -> f32 {
    13.0
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Preferences {
    #[serde(default = "default_font_size")]
    font_size: f32,
    #[serde(default = "default_true")]
    format_on_save: bool,
    #[serde(default = "default_true")]
    inlay_hints: bool,
    #[serde(default = "default_true")]
    save_all_on_build: bool,
    #[serde(default)]
    language: Language,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            font_size: default_font_size(),
            format_on_save: true,
            inlay_hints: true,
            save_all_on_build: true,
            language: Language::default(),
        }
    }
}

fn load_preferences(root: &Path) -> Preferences {
    std::fs::read_to_string(root.join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Preferences>(&text).ok())
        .unwrap_or_default()
}

#[derive(Clone)]
struct LspControl {
    handle: ide_lsp::LspHandle,
    cancel: tokio::sync::mpsc::UnboundedSender<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LspRequestKind {
    Hover,
    Completion,
    InlayHints,
}

struct RustIde {
    focus_handle: FocusHandle,
    selecting: bool,
    root: PathBuf,
    entries: Vec<TreeEntry>,
    collapsed: HashSet<PathBuf>,
    tabs: Vec<OpenDocument>,
    active: Option<usize>,
    loading: bool,
    status: String,
    toolchain: DataDirectories,
    tool_status: String,
    tool_error: bool,
    panel_open: bool,
    panel_tab: PanelTab,
    cargo_output: Vec<String>,
    problems: Vec<CargoDiagnostic>,
    modal: Option<Modal>,
    query: String,
    lsp_sender: Option<tokio::sync::mpsc::UnboundedSender<LspCommand>>,
    lsp_control: Option<LspControl>,
    hover_request_id: Option<u64>,
    completion_request_id: Option<u64>,
    inlay_request_id: Option<u64>,
    completions: Vec<ide_lsp::CompletionEntry>,
    completion_index: usize,
    snippet_tabstops: Vec<std::ops::Range<usize>>,
    snippet_index: usize,
    snippet_start: usize,
    completion_anchor: (f32, f32),
    lsp_diagnostics: Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
    search_results: Vec<SearchResult>,
    search_generation: u64,
    search_cancel: Arc<AtomicBool>,
    pending_line: Option<(PathBuf, usize)>,
    debug_sender: Option<tokio::sync::mpsc::UnboundedSender<DebugCommand>>,
    debug_status: String,
    breakpoints: std::collections::HashMap<PathBuf, HashSet<usize>>,
    debug_stack: Vec<String>,
    debug_variables: Vec<String>,
    execution_location: Option<(PathBuf, usize)>,
    completion_generation: u64,
    inlay_generation: u64,
    last_inlay_window: Option<InlayWindow>,
    pending_inlay_window: Option<InlayWindow>,
    command_index: usize,
    quick_fixes: Vec<ide_lsp::QuickFix>,
    quick_fixes_anchor: (f32, f32),
    rename_prompt: Option<RenamePrompt>,
    symbols: Vec<SymbolItem>,
    terminal: Option<TerminalSession>,
    terminal_output: String,
    terminal_focused: bool,
    split_view: bool,
    split_active: bool,
    split_tab: Option<usize>,
    split_scroll: UniformListScrollHandle,
    git_gutter: HashMap<PathBuf, Vec<(usize, ide_git::GutterMark)>>,
    inlay_hints: Vec<(PathBuf, Vec<ide_lsp::InlayHint>)>,
    hover_text: Option<String>,
    hover_blocks: Vec<HoverBlock>,
    hover_generation: u64,
    last_hover_position: Option<(PathBuf, u32, u32)>,
    hover_anchor: Option<HoverAnchor>,
    editor_scroll: UniformListScrollHandle,
    line_cache: RefCell<LineCache>,
    line_blame: Option<(PathBuf, usize, String)>,
    dependencies: Vec<DependencyStatus>,
    path_completions: Vec<String>,
    path_completion_generation: u64,
    open_menu: Option<MenuId>,
    open_submenu: Option<&'static str>,
    sidebar_open: bool,
    status_bar_open: bool,
    minimap_open: bool,
    word_wrap: bool,
    font_family: String,
    tab_size: usize,
    theme: String,
    config_modified: Option<std::time::SystemTime>,
    save_all_on_build: bool,
    format_on_save: bool,
    inlay_hints_enabled: bool,
    font_size: f32,
    i18n: I18n,
    recent: Vec<PathBuf>,
    modal_lines: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MenuId {
    File,
    Edit,
    Selection,
    Find,
    View,
    Goto,
    Tools,
    Project,
    Preferences,
    Help,
}

impl MenuId {
    fn label(self, i18n: &I18n) -> &str {
        i18n.t(match self {
            MenuId::File => "menu.file",
            MenuId::Edit => "menu.edit",
            MenuId::Selection => "menu.selection",
            MenuId::Find => "menu.find",
            MenuId::View => "menu.view",
            MenuId::Goto => "menu.goto",
            MenuId::Tools => "menu.tools",
            MenuId::Project => "menu.project",
            MenuId::Preferences => "menu.preferences",
            MenuId::Help => "menu.help",
        })
    }
}

#[derive(Clone, Debug)]
enum MenuAction {
    Named(&'static str),
    OpenRecent(usize),
}

const MENU_IDS: &[MenuId] = &[
    MenuId::File,
    MenuId::Edit,
    MenuId::Selection,
    MenuId::Find,
    MenuId::View,
    MenuId::Goto,
    MenuId::Tools,
    MenuId::Project,
    MenuId::Preferences,
    MenuId::Help,
];

fn load_recent(root: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(root.join("recent.json")) else {
        return Vec::new();
    };
    let Ok(values) = serde_json::from_str::<Vec<String>>(&text) else {
        return Vec::new();
    };
    values.into_iter().map(PathBuf::from).collect()
}

fn save_recent(root: &Path, items: &[PathBuf]) {
    let values = items
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    if let Ok(text) = serde_json::to_string_pretty(&values) {
        let _ = std::fs::write(root.join("recent.json"), text);
    }
}

#[derive(Clone, Debug, Default)]
struct DebugSnapshot {
    stack: Vec<String>,
    variables: Vec<String>,
    location: Option<(PathBuf, usize)>,
    terminated: bool,
}

async fn wait_for_debug_snapshot(
    adapter: &mut ide_dap::DebugAdapter,
) -> Result<DebugSnapshot, String> {
    let event = adapter
        .wait_for_any_event(&["stopped", "terminated", "exited"])
        .await
        .map_err(|error| error.to_string())?;
    if event.get("event").and_then(serde_json::Value::as_str) == Some("stopped") {
        read_debug_snapshot(adapter).await
    } else {
        Ok(DebugSnapshot {
            terminated: true,
            ..DebugSnapshot::default()
        })
    }
}

#[derive(Clone, Debug)]
struct RenamePrompt {
    path: PathBuf,
    position: ide_lsp::Position,
    text: String,
    anchor: (f32, f32),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SymbolItem {
    name: String,
    kind: String,
    line: usize,
}

struct TerminalSession {
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Arc<std::sync::Mutex<Box<dyn Write + Send>>>,
    _child: Box<dyn portable_pty::Child + Send + Sync>,
    cols: u16,
    rows: u16,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct SessionData {
    #[serde(default)]
    tabs: Vec<SessionTab>,
    #[serde(default)]
    active: Option<usize>,
    #[serde(default)]
    split_view: bool,
    #[serde(default)]
    split_active: bool,
    #[serde(default)]
    split_tab: Option<usize>,
    #[serde(default)]
    scroll_line: usize,
    #[serde(default)]
    split_scroll_line: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct SessionTab {
    path: PathBuf,
    #[serde(default)]
    draft: Option<String>,
    #[serde(default)]
    cursors: Vec<usize>,
    #[serde(default)]
    primary_cursor: usize,
}

fn rstx_data_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("rstx")
}

fn session_file_path() -> PathBuf {
    rstx_data_dir().join("session.json")
}

fn save_session_to(path: &Path, session: &SessionData) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(session)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    ide_editor::write_file_atomic(path, &text)
}

fn load_session_from(path: &Path) -> Option<SessionData> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

const DEFAULT_FONT_FAMILY: &str = "DejaVu Sans Mono";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Config {
    font_family: String,
    font_size: f32,
    tab_size: usize,
    language: Language,
    theme: String,
    format_on_save: bool,
    show_minimap: bool,
    word_wrap: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_family: DEFAULT_FONT_FAMILY.to_owned(),
            font_size: default_font_size(),
            tab_size: 4,
            language: Language::Es,
            theme: "one-dark-pro".to_owned(),
            format_on_save: true,
            show_minimap: false,
            word_wrap: false,
        }
    }
}

fn config_file_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("rstx")
        .join("config.toml")
}

fn default_config_text() -> String {
    let body = toml::to_string_pretty(&Config::default()).unwrap_or_default();
    format!("# RSTX (Rust Text) configuration\n{body}")
}

fn load_or_create_config(path: &Path) -> Config {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = ide_editor::write_file_atomic(path, &default_config_text());
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::default();
    };
    toml::from_str(&text).unwrap_or_default()
}

fn save_config_to(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body =
        toml::to_string_pretty(config).map_err(|error| std::io::Error::other(error.to_string()))?;
    ide_editor::write_file_atomic(path, &format!("# RSTX (Rust Text) configuration\n{body}"))
}

fn config_file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

#[derive(Clone, Debug)]
struct SearchResult {
    path: PathBuf,
    line: usize,
    text: String,
}

#[derive(Clone, Debug)]
struct DependencyStatus {
    path: PathBuf,
    line: usize,
    name: String,
    required: String,
    latest: String,
}

type LspCompletionResult = (
    Vec<ide_lsp::CompletionEntry>,
    Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
);
enum LspActorUpdate {
    Diagnostics(Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>),
    WorkspaceText(Vec<(PathBuf, String)>),
    WorkspaceResources(Vec<ide_lsp::WorkspaceResourceUpdate>),
    Control(LspControl),
}

fn install_lsp_control(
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
type LspInlayResult = (
    Vec<ide_lsp::InlayHint>,
    Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
);

fn run_tokio_runtime<F: Future>(future: F) -> Result<F::Output, String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start Tokio runtime: {error}"))?;
    Ok(runtime.block_on(future))
}

struct ThemeAssets;

impl AssetSource for ThemeAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let stripped = path.strip_prefix("icons/").unwrap_or(path);
        let name = stripped.strip_suffix(".svg").unwrap_or(stripped);
        let name = match name {
            "folder-src" => "src",
            "folder-tests" => "tests",
            "folder-git" => "git",
            other => other,
        };
        Ok(ide_theme::icon(name).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        if path == "icons" {
            Ok([
                "file.svg",
                "folder.svg",
                "folder-git.svg",
                "folder-src.svg",
                "folder-tests.svg",
                "lock.svg",
                "rust.svg",
                "toml.svg",
            ]
            .into_iter()
            .map(SharedString::from)
            .collect())
        } else {
            Ok(Vec::new())
        }
    }
}

enum LspCommand {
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

enum DebugCommand {
    SetExecutable(PathBuf),
    Start {
        root: PathBuf,
        bin_name: Option<String>,
        breakpoints: Vec<(PathBuf, Vec<u32>)>,
        reply: tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>,
    },
    Continue(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    Next(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    StepIn(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    StepOut(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    Stop,
    SetBreakpoints {
        path: PathBuf,
        lines: Vec<u32>,
    },
}

async fn read_debug_snapshot(adapter: &mut ide_dap::DebugAdapter) -> Result<DebugSnapshot, String> {
    let Some(thread) = adapter
        .first_thread_id()
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(DebugSnapshot::default());
    };
    let trace = adapter
        .stack_trace(thread)
        .await
        .map_err(|error| error.to_string())?;
    let frames = trace
        .get("stackFrames")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut snapshot = DebugSnapshot::default();
    for frame in &frames {
        let name = frame
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("frame");
        let line = frame
            .get("line")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as usize;
        let path = frame
            .get("source")
            .and_then(|source| source.get("path"))
            .and_then(serde_json::Value::as_str)
            .map(PathBuf::from);
        snapshot.stack.push(path.as_ref().map_or_else(
            || name.to_owned(),
            |path| format!("{name} — {}:{line}", path.display()),
        ));
        if snapshot.location.is_none()
            && let Some(path) = path
        {
            snapshot.location = Some((path, line));
        }
    }
    if let Some(frame) = frames
        .first()
        .and_then(|frame| frame.get("id"))
        .and_then(serde_json::Value::as_i64)
    {
        let scopes = adapter
            .scopes(frame)
            .await
            .map_err(|error| error.to_string())?;
        let scopes = scopes
            .get("scopes")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        for scope in scopes {
            let reference = scope
                .get("variablesReference")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            if reference == 0 {
                continue;
            }
            let variables = adapter
                .variables(reference)
                .await
                .map_err(|error| error.to_string())?;
            if let Some(items) = variables
                .get("variables")
                .and_then(serde_json::Value::as_array)
            {
                snapshot.variables.extend(items.iter().map(|item| {
                    format!(
                        "{} = {}",
                        item.get("name")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("?"),
                        item.get("value")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("?")
                    )
                }));
            }
        }
    }
    let _ = adapter.take_events();
    Ok(snapshot)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Modal {
    QuickOpen,
    Find,
    Search,
    Replace,
    Commands,
    GotoSymbol,
    GotoLine,
    Status,
    Shortcuts,
    About,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PanelTab {
    #[default]
    Output,
    Problems,
    Debug,
    Terminal,
}

const COMMANDS: &[&str] = &[
    "File: New File",
    "File: Open File",
    "File: Open Folder",
    "File: Save",
    "File: Save As",
    "File: Save All",
    "File: Close Tab",
    "File: Close All Tabs",
    "File: Revert",
    "File: Quit",
    "Edit: Undo",
    "Edit: Redo",
    "Edit: Cut",
    "Edit: Copy",
    "Edit: Paste",
    "Edit: Toggle Line Comment",
    "Edit: Duplicate Line",
    "Edit: Move Line Up",
    "Edit: Move Line Down",
    "Edit: Quick Fix",
    "Edit: Rename Symbol",
    "Edit: Format Document",
    "Selection: Select All",
    "Selection: Expand to Line",
    "Selection: Expand to Word",
    "Selection: Single Cursor",
    "Find: Find",
    "Find: Find Next",
    "Find: Find Previous",
    "Find: Replace",
    "Find: Find in Files",
    "View: Toggle Sidebar",
    "View: Toggle Minimap",
    "View: Toggle Status Bar",
    "View: Toggle Output Panel",
    "View: Show Problems",
    "View: Show Debug Console",
    "View: Toggle Terminal",
    "View: Toggle Split Editor",
    "View: Toggle Word Wrap",
    "View: Full Screen",
    "Goto: Anything",
    "Goto: Definition",
    "Goto: Reference",
    "Goto: Line",
    "Goto: Matching Bracket",
    "Goto: Symbol",
    "Tools: Command Palette",
    "Tools: Retry Downloads",
    "LSP: Restart Server",
    "Cargo: Run",
    "Cargo: Test",
    "Cargo: Check",
    "Cargo: Clippy",
    "Format: rustfmt",
    "Debug: Start",
    "Debug: Continue",
    "Debug: Step Over",
    "Debug: Step Into",
    "Debug: Step Out",
    "Debug: Stop",
    "Preferences: Open Settings",
    "Preferences: Open config.toml",
    "Preferences: Format on Save",
    "Preferences: Inlay Hints",
    "Help: Toolchain Status",
    "Help: Keyboard Shortcuts",
    "Help: About",
];

fn command_shortcut(command: &str) -> &'static str {
    match command {
        "File: New File" => "Ctrl+N",
        "File: Open File" => "Ctrl+O",
        "File: Save" => "Ctrl+S",
        "File: Save As" => "Ctrl+Shift+S",
        "File: Close Tab" => "Ctrl+W",
        "File: Quit" => "Ctrl+Q",
        "Edit: Undo" => "Ctrl+Z",
        "Edit: Redo" => "Ctrl+Y",
        "Edit: Cut" => "Ctrl+X",
        "Edit: Copy" => "Ctrl+C",
        "Edit: Paste" => "Ctrl+V",
        "Edit: Toggle Line Comment" => "Ctrl+/",
        "Edit: Duplicate Line" => "Ctrl+Shift+D",
        "Edit: Move Line Up" => "Alt+Up",
        "Edit: Move Line Down" => "Alt+Down",
        "Edit: Quick Fix" => "Ctrl+.",
        "Edit: Rename Symbol" => "F2",
        "Edit: Format Document" => "Ctrl+Shift+I",
        "Selection: Select All" => "Ctrl+A",
        "Selection: Expand to Line" => "Ctrl+L",
        "Selection: Expand to Word" => "Ctrl+D",
        "Selection: Single Cursor" => "Esc",
        "Find: Find" => "Ctrl+F",
        "Find: Find Next" => "F3",
        "Find: Find Previous" => "Shift+F3",
        "Find: Replace" => "Ctrl+H",
        "Find: Find in Files" => "Ctrl+Shift+F",
        "View: Toggle Sidebar" => "Ctrl+B",
        "View: Toggle Output Panel" => "Ctrl+J",
        "View: Toggle Terminal" => "Ctrl+`",
        "View: Toggle Split Editor" => "Ctrl+\\",
        "View: Full Screen" => "F11",
        "Goto: Anything" => "Ctrl+P",
        "Goto: Definition" => "F12",
        "Goto: Reference" => "Shift+F12",
        "Goto: Line" => "Ctrl+G",
        "Goto: Matching Bracket" => "Ctrl+M",
        "Goto: Symbol" => "Ctrl+R",
        "Tools: Command Palette" => "Ctrl+Shift+P",
        _ => "",
    }
}

fn palette_matches(command: &str, query: &str) -> bool {
    fuzzy_match(command, query) || fuzzy_match(command_shortcut(command), query)
}

impl RustIde {
    fn new(
        root: PathBuf,
        toolchain: DataDirectories,
        restore_session: bool,
        open_file: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let recent = load_recent(&toolchain.root);
        let preferences = load_preferences(&toolchain.root);
        let config_path = config_file_path();
        let config = load_or_create_config(&config_path);
        let config_modified = config_file_mtime(&config_path);
        let mut ide = Self {
            focus_handle: cx.focus_handle(),
            selecting: false,
            root: root.clone(),
            entries: Vec::new(),
            collapsed: HashSet::new(),
            tabs: Vec::new(),
            active: None,
            loading: true,
            status: "Loading workspace…".to_owned(),
            toolchain: toolchain.clone(),
            tool_status: "Checking Rust tools…".to_owned(),
            tool_error: false,
            panel_open: false,
            panel_tab: PanelTab::Output,
            cargo_output: Vec::new(),
            problems: Vec::new(),
            modal: None,
            query: String::new(),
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
            search_results: Vec::new(),
            search_generation: 0,
            search_cancel: Arc::new(AtomicBool::new(false)),
            pending_line: None,
            debug_sender: None,
            debug_status: "Debugger unavailable".to_owned(),
            breakpoints: std::collections::HashMap::new(),
            debug_stack: Vec::new(),
            debug_variables: Vec::new(),
            execution_location: None,
            completion_generation: 0,
            inlay_generation: 0,
            last_inlay_window: None,
            pending_inlay_window: None,
            command_index: 0,
            quick_fixes: Vec::new(),
            quick_fixes_anchor: (420.0, 90.0),
            rename_prompt: None,
            symbols: Vec::new(),
            terminal: None,
            terminal_output: String::new(),
            terminal_focused: false,
            split_view: false,
            split_active: false,
            split_tab: None,
            split_scroll: UniformListScrollHandle::new(),
            git_gutter: HashMap::new(),
            inlay_hints: Vec::new(),
            hover_text: None,
            hover_blocks: Vec::new(),
            hover_generation: 0,
            last_hover_position: None,
            hover_anchor: None,
            editor_scroll: UniformListScrollHandle::new(),
            line_cache: RefCell::new(LineCache::default()),
            line_blame: None,
            dependencies: Vec::new(),
            path_completions: Vec::new(),
            path_completion_generation: 0,
            open_menu: None,
            open_submenu: None,
            sidebar_open: true,
            status_bar_open: true,
            minimap_open: config.show_minimap,
            word_wrap: config.word_wrap,
            font_family: config.font_family.clone(),
            tab_size: config.tab_size.clamp(1, 16),
            theme: config.theme.clone(),
            config_modified,
            save_all_on_build: preferences.save_all_on_build,
            format_on_save: config.format_on_save,
            inlay_hints_enabled: preferences.inlay_hints,
            font_size: config.font_size.clamp(9.0, 32.0),
            i18n: I18n::new(config.language),
            recent,
            modal_lines: Vec::new(),
        };
        if restore_session {
            ide.restore_session(cx);
        }
        if let Some(file) = open_file {
            ide.open_file(file, cx);
        }
        ide.watch_config(cx);
        let toolchain_task = cx.background_spawn(async move {
            let analyzer = install_rust_analyzer(&toolchain);
            let debugger = install_codelldb(&toolchain);
            (analyzer, debugger)
        });
        cx.spawn(async move |this, cx| {
            let (result, debugger) = toolchain_task.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok(path) => {
                        ide.tool_status = "RA: Ready".to_owned();
                        ide.tool_error = false;
                        ide.start_lsp_actor(path, cx);
                    }
                    Err(error) => {
                        ide.tool_status = format!("Tool download failed: {error}");
                        ide.tool_error = true;
                    }
                }
                match debugger {
                    Ok(path) => {
                        ide.debug_status = "LLDB: Ready".to_owned();
                        ide.start_debug_actor(path, cx);
                    }
                    Err(error) => {
                        ide.debug_status = format!("CodeLLDB unavailable: {error}");
                        ide.tool_error = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        let scan_root = root.clone();
        let scan = cx.background_spawn(async move { scan_workspace(&scan_root) });
        cx.spawn(async move |this, cx| {
            let entries = scan.await;
            if let Ok(entries) = entries {
                this.update(cx, |ide, cx| {
                    ide.entries = entries;
                    ide.loading = false;
                    ide.status = "Workspace ready".to_owned();
                    if let Some(path) = ide
                        .entries
                        .iter()
                        .find(|entry| {
                            !entry.is_dir && entry.path.extension().is_some_and(|ext| ext == "rs")
                        })
                        .map(|entry| entry.path.clone())
                    {
                        ide.open_file(path, cx);
                    }
                    cx.notify();
                })
                .ok();
            } else {
                this.update(cx, |ide, cx| {
                    ide.loading = false;
                    ide.status = "Could not read workspace".to_owned();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        ide
    }

    fn open_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.record_recent(&path);
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            if self.active != Some(index) {
                self.cancel_lsp_request(LspRequestKind::Hover);
                self.cancel_lsp_request(LspRequestKind::Completion);
                self.cancel_lsp_request(LspRequestKind::InlayHints);
                self.hover_generation = self.hover_generation.wrapping_add(1);
                self.inlay_generation = self.inlay_generation.wrapping_add(1);
            }
            self.active = Some(index);
            if self.tabs.get(index).is_some_and(|tab| tab.large_file_mode) {
                self.word_wrap = false;
            }
            if self.tabs.get(index).is_some_and(OpenDocument::safe_mode) {
                self.line_blame = None;
                self.set_hover_text(None);
                self.hover_anchor = None;
                self.completions.clear();
                self.path_completions.clear();
                self.quick_fixes.clear();
            }
            if let Some((pending, line)) = self.pending_line.take()
                && pending == path
                && let Some(tab) = self.tabs.get_mut(index)
            {
                let position = tab
                    .buffer
                    .text()
                    .line_to_char(line.min(tab.buffer.line_count() - 1));
                tab.buffer.move_cursor(position, false);
            }
            if !self.git_gutter.contains_key(&path)
                && let Some(tab) = self.tabs.get(index)
                && !tab.binary
            {
                let text = tab.buffer.to_string();
                self.request_git_gutter(path.clone(), text, cx);
            }
            cx.notify();
            return;
        }
        self.status = format!(
            "Opening {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let read_path = path.clone();
        let read = cx.background_spawn(async move { ide_editor::inspect_file(&read_path) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |ide, cx| match result {
                Ok(ide_editor::InspectedFile::Binary) => {
                    let Ok(syntax) = SyntaxDocument::new(SourceLanguage::PlainText, "") else {
                        ide.status = "Syntax parser error".to_owned();
                        return;
                    };
                    ide.tabs.push(OpenDocument::new(
                        path.clone(),
                        EditorBuffer::new(""),
                        syntax,
                        true,
                        false,
                    ));
                    ide.active = Some(ide.tabs.len() - 1);
                    ide.pending_line = None;
                    ide.word_wrap = false;
                    ide.line_blame = None;
                    ide.set_hover_text(None);
                    ide.hover_anchor = None;
                    ide.completions.clear();
                    ide.path_completions.clear();
                    ide.quick_fixes.clear();
                    ide.status = ide.i18n.t("binary.preview_unavailable").to_owned();
                }
                Ok(ide_editor::InspectedFile::Text {
                    text,
                    large_file_mode,
                }) => {
                    let language = if large_file_mode {
                        SourceLanguage::PlainText
                    } else {
                        SourceLanguage::from_path(&path)
                    };
                    let syntax =
                        SyntaxDocument::new(language, if large_file_mode { "" } else { &text });
                    match syntax {
                        Ok(syntax) => {
                            ide.tabs.push(OpenDocument::new(
                                path.clone(),
                                EditorBuffer::new(&text),
                                syntax,
                                false,
                                large_file_mode,
                            ));
                            if !large_file_mode
                                && path.file_name().is_some_and(|name| name == "Cargo.toml")
                            {
                                ide.load_dependency_status(&path, &text, cx);
                            }
                            if !large_file_mode && let Some(sender) = &ide.lsp_sender {
                                let _ = sender.send(LspCommand::Open {
                                    path: path.clone(),
                                    text: text.clone(),
                                });
                            }
                            ide.active = Some(ide.tabs.len() - 1);
                            ide.line_blame = None;
                            ide.set_hover_text(None);
                            ide.hover_anchor = None;
                            if large_file_mode {
                                ide.word_wrap = false;
                                ide.cancel_lsp_request(LspRequestKind::Hover);
                                ide.cancel_lsp_request(LspRequestKind::Completion);
                                ide.cancel_lsp_request(LspRequestKind::InlayHints);
                                ide.hover_generation = ide.hover_generation.wrapping_add(1);
                                ide.inlay_generation = ide.inlay_generation.wrapping_add(1);
                                ide.completions.clear();
                                ide.path_completions.clear();
                                ide.quick_fixes.clear();
                            }
                            if let Some((pending, line)) = ide.pending_line.take()
                                && pending == path
                                && let Some(tab) = ide.tabs.last_mut()
                            {
                                let position = tab
                                    .buffer
                                    .text()
                                    .line_to_char(line.min(tab.buffer.line_count() - 1));
                                tab.buffer.move_cursor(position, false);
                            }
                            if !large_file_mode {
                                ide.request_git_gutter(path.clone(), text, cx);
                            }
                            ide.status = format!(
                                "Opened {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            );
                        }
                        Err(error) => ide.status = format!("Syntax parser error: {error}"),
                    }
                }
                Err(error) => ide.status = format!("Could not open {}: {error}", path.display()),
            })
            .ok();
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn active_document(&self) -> Option<&OpenDocument> {
        self.active.and_then(|index| self.tabs.get(index))
    }

    fn active_document_mut(&mut self) -> Option<&mut OpenDocument> {
        self.active.and_then(|index| self.tabs.get_mut(index))
    }

    fn active_safe_mode(&self) -> bool {
        self.active_document().is_some_and(OpenDocument::safe_mode)
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(|tab| tab.binary) {
            self.status = self.i18n.t("binary.preview_unavailable").to_owned();
            return;
        }
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let saved_revision = tab.revision;
        let original = tab.buffer.to_string();
        let format_on_save = self.format_on_save;
        let tab_size = self.tab_size as u32;
        let lsp_format = format_on_save
            && path.extension().is_some_and(|extension| extension == "rs")
            && tab.lsp_enabled();
        let lsp_sender = self.lsp_sender.clone();
        cx.spawn(async move |this, cx| {
            let mut lsp_formatted = None;
            if lsp_format && let Some(sender) = lsp_sender {
                let (reply, response) = tokio::sync::oneshot::channel();
                if sender
                    .send(LspCommand::Formatting {
                        path: path.clone(),
                        tab_size,
                        insert_spaces: true,
                        reply,
                    })
                    .is_ok()
                    && let Ok(Ok(edits)) = response.await
                    && !edits.is_empty()
                {
                    lsp_formatted = Some((
                        apply_text_edits(&original, &edits),
                        "formatted with LSP".to_owned(),
                    ));
                }
            }
            let save_path = path.clone();
            let save = cx.background_spawn(async move {
                let (content, format_status) = if let Some(formatted) = lsp_formatted {
                    formatted
                } else if save_path
                    .extension()
                    .is_some_and(|extension| extension == "toml")
                {
                    (
                        ide_editor::format_toml(&original),
                        "formatted with Taplo".to_owned(),
                    )
                } else if format_on_save
                    && save_path
                        .extension()
                        .is_some_and(|extension| extension == "rs")
                {
                    match format_rust_with_rustfmt(&save_path, &original) {
                        Ok(formatted) => (formatted, "formatted with rustfmt".to_owned()),
                        Err(error) => {
                            let format_status = if error.kind() == std::io::ErrorKind::NotFound {
                                "rustfmt unavailable"
                            } else {
                                "rustfmt failed"
                            };
                            (original.clone(), format_status.to_owned())
                        }
                    }
                } else {
                    (original.clone(), "not applicable".to_owned())
                };
                let text_changed = content != original;
                ide_editor::write_file_atomic(&save_path, &content)?;
                Ok::<_, std::io::Error>((save_path, content, format_status, text_changed))
            });
            let result = save.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok((path, text, format_status, text_changed)) => {
                        let unchanged = if let Some(index) =
                            ide.tabs.iter().position(|tab| tab.path == path)
                        {
                            if ide.tabs[index].revision == saved_revision {
                                if text_changed {
                                    let chars = ide.tabs[index].buffer.text().len_chars();
                                    let old_rope = ide.tabs[index].buffer.text().clone();
                                    let change = ide.tabs[index].buffer.replace(0..chars, &text);
                                    ide.finish_tab_edit(index, &old_rope, &change, cx);
                                }
                                ide.tabs[index].buffer.mark_saved();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if path == config_file_path()
                            && let Ok(config) = toml::from_str::<Config>(&text)
                        {
                            ide.config_modified = config_file_mtime(&path);
                            ide.apply_config(config, cx);
                        }
                        if path == ide.toolchain.root.join("settings.json")
                            && let Ok(preferences) = serde_json::from_str::<Preferences>(&text)
                        {
                            ide.font_size = preferences.font_size;
                            ide.format_on_save = preferences.format_on_save;
                            if ide.inlay_hints_enabled != preferences.inlay_hints {
                                ide.inlay_hints_enabled = preferences.inlay_hints;
                                ide.last_inlay_window = None;
                                ide.pending_inlay_window = None;
                                ide.inlay_generation = ide.inlay_generation.wrapping_add(1);
                            }
                            ide.save_all_on_build = preferences.save_all_on_build;
                            ide.i18n.set_language(preferences.language);
                            ide.refresh_hover_translation();
                        }
                        ide.status = format!(
                            "Saved {} ({format_status})",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                        );
                        if unchanged {
                            if let Some(sender) = &ide.lsp_sender {
                                let _ = sender.send(LspCommand::Save {
                                    path: path.clone(),
                                    text: text.clone(),
                                });
                            }
                            ide.request_git_gutter(path, text, cx);
                        }
                    }
                    Err(error) => ide.status = format!("Save failed: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_lsp_actor(&mut self, server_path: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<LspCommand>();
        self.lsp_sender = Some(sender);
        let (updates, mut update_receiver) =
            tokio::sync::mpsc::unbounded_channel::<LspActorUpdate>();
        cx.spawn(async move |this, cx| {
            while let Some(update) = update_receiver.recv().await {
                this.update(cx, |ide, cx| match update {
                    LspActorUpdate::Diagnostics(batch) => {
                        for (path, diagnostics) in batch {
                            ide.lsp_diagnostics
                                .retain(|(old_path, _)| old_path != &path);
                            ide.lsp_diagnostics.push((path, diagnostics));
                        }
                    }
                    LspActorUpdate::WorkspaceText(documents) => {
                        for (path, text) in documents {
                            if let Some(index) = ide.tabs.iter().position(|tab| tab.path == path) {
                                let chars = ide.tabs[index].buffer.text().len_chars();
                                let old_rope = ide.tabs[index].buffer.text().clone();
                                let change = ide.tabs[index].buffer.replace(0..chars, &text);
                                ide.finish_tab_edit(index, &old_rope, &change, cx);
                            }
                        }
                    }
                    LspActorUpdate::WorkspaceResources(resources) => {
                        for resource in resources {
                            match resource {
                                ide_lsp::WorkspaceResourceUpdate::Created(_) => {}
                                ide_lsp::WorkspaceResourceUpdate::Renamed { old_uri, new_uri } => {
                                    if let (Some(old), Some(new)) =
                                        (ide_lsp::uri_path(&old_uri), ide_lsp::uri_path(&new_uri))
                                    {
                                        for entry in &mut ide.entries {
                                            if let Ok(relative) = entry.path.strip_prefix(&old) {
                                                entry.path = new.join(relative);
                                                entry.relative = entry
                                                    .path
                                                    .strip_prefix(&ide.root)
                                                    .unwrap_or(&entry.path)
                                                    .to_path_buf();
                                            }
                                        }
                                        for tab in &mut ide.tabs {
                                            if let Ok(relative) = tab.path.strip_prefix(&old) {
                                                tab.path = new.join(relative);
                                            }
                                        }
                                    }
                                }
                                ide_lsp::WorkspaceResourceUpdate::Deleted(uri) => {
                                    if let Some(deleted) = ide_lsp::uri_path(&uri) {
                                        ide.entries
                                            .retain(|entry| !entry.path.starts_with(&deleted));
                                        let active_path =
                                            ide.active_document().map(|tab| tab.path.clone());
                                        let removed_paths = ide
                                            .tabs
                                            .iter()
                                            .filter(|tab| tab.path.starts_with(&deleted))
                                            .map(|tab| tab.path.clone())
                                            .collect::<Vec<_>>();
                                        ide.tabs.retain(|tab| !tab.path.starts_with(&deleted));
                                        for path in removed_paths {
                                            ide.release_document_state(&path);
                                        }
                                        ide.active = active_path
                                            .and_then(|path| {
                                                ide.tabs.iter().position(|tab| tab.path == path)
                                            })
                                            .or_else(|| (!ide.tabs.is_empty()).then_some(0));
                                    }
                                }
                            }
                        }
                        ide.refresh_workspace_entries(cx);
                    }
                    LspActorUpdate::Control(control) => {
                        ide.lsp_control = Some(control);
                        ide.hover_request_id = None;
                        ide.completion_request_id = None;
                        ide.inlay_request_id = None;
                    }
                })
                .ok();
                this.update(cx, |_, cx| cx.notify()).ok();
            }
        })
        .detach();
        let opened = self
            .tabs
            .iter()
            .filter(|tab| tab.lsp_enabled())
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect::<Vec<_>>();
        for (path, text) in opened {
            if let Some(sender) = &self.lsp_sender {
                let _ = sender.send(LspCommand::Open { path, text });
            }
        }
        let actor_task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                let mut client = loop {
                    match LspClient::spawn(&server_path, &root).await {
                        Ok(client) => break client,
                        Err(_) => tokio::time::sleep(std::time::Duration::from_secs(2)).await,
                    }
                };
                install_lsp_control(&client, &updates);
                let mut version = 1_i32;
                let mut server_alive = true;
                loop {
                    let command = tokio::select! {
                        command = receiver.recv() => command,
                        result = client.poll_notification(), if server_alive => {
                            if result.is_err() { server_alive = false; continue; }
                            let diagnostics = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                            let _ = updates.send(LspActorUpdate::Diagnostics(diagnostics));
                            let resources = client.take_workspace_resource_updates();
                            if !resources.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceResources(resources)); }
                            let documents: Vec<(PathBuf, String)> = client.take_workspace_updates().into_iter().filter_map(|(uri, text)| ide_lsp::uri_path(&uri).map(|path| (path, text))).collect();
                            if !documents.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceText(documents)); }
                            continue;
                        }
                    };
                    let Some(command) = command else { break; };
                    match command {
                        LspCommand::Restart { documents } => {
                            if client.restart(&server_path, &root).await.is_err() {
                                server_alive = false;
                                continue;
                            }
                            server_alive = true;
                            install_lsp_control(&client, &updates);
                            for (file, contents) in documents {
                                if let Ok(uri) = ide_lsp::file_uri(&file) {
                                    let language = if file
                                        .extension()
                                        .is_some_and(|extension| extension == "toml")
                                    {
                                        "toml"
                                    } else {
                                        "rust"
                                    };
                                    let _ = client.did_open(&uri, language, 1, &contents).await;
                                }
                            }
                        }
                        LspCommand::Open { path, text } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                let language = if path
                                    .extension()
                                    .is_some_and(|extension| extension == "toml")
                                {
                                    "toml"
                                } else {
                                    "rust"
                                };
                                let _ = client.did_open(&uri, language, 1, &text).await;
                            }
                        }
                        LspCommand::Change { path, range, text } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                version += 1;
                                let _ = client
                                    .did_change_incremental(&uri, version, range, &text)
                                    .await;
                            }
                        }
                        LspCommand::Save { path, text } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                let _ = client.did_save(&uri, Some(&text)).await;
                            }
                        }
                        LspCommand::Close { path } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                let _ = client.did_close(&uri).await;
                            }
                        }
                        LspCommand::Complete { path, position, request_id, reply } => {
                            let labels = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.completion_with_id(request_id, &uri, position).await.map(ide_lsp::completion_entries).unwrap_or_default()
                            } else { Vec::new() };
                            let diagnostics = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                            let _ = reply.send((labels, diagnostics));
                        }
                        LspCommand::InlayHints { path, start, end, request_id, reply } => {
                            let hints = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.inlay_hints_with_id(request_id, &uri, start, end).await.unwrap_or_default()
                            } else { Vec::new() };
                            let diagnostics = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                            let _ = reply.send((hints, diagnostics));
                        }
                        LspCommand::Definition { path, position, reply } => {
                            let location = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.definition(&uri, position).await.ok().flatten().and_then(|response| ide_lsp::definition_path_line(Some(response)))
                            } else { None };
                            let _ = reply.send(location);
                        }
                        LspCommand::References { path, position, reply } => {
                            let locations = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.references(&uri, position, true).await.ok().flatten()
                            } else { None };
                            let _ = reply.send(ide_lsp::references_paths(locations));
                        }
                        LspCommand::CodeActions { path, position, diagnostics, reply } => {
                            let fixes = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.code_actions(&uri, position, position, diagnostics).await.ok().flatten().map(ide_lsp::quick_fixes).unwrap_or_default()
                            } else { Vec::new() };
                            let _ = reply.send(fixes);
                        }
                        LspCommand::PrepareRename { path, position, reply } => {
                            let placeholder = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.prepare_rename(&uri, position).await.ok().flatten()
                            } else { None };
                            let _ = reply.send(placeholder);
                        }
                        LspCommand::Rename { path, position, new_name, reply } => {
                            let edit = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.rename(&uri, position, &new_name).await.ok().flatten()
                            } else { None };
                            let _ = reply.send(edit);
                        }
                        LspCommand::Formatting { path, tab_size, insert_spaces, reply } => {
                            let result = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.formatting(&uri, tab_size, insert_spaces).await.map_err(|error| error.to_string())
                            } else { Ok(Vec::new()) };
                            let _ = reply.send(result);
                        }
                        LspCommand::DocumentSymbols { path, reply } => {
                            let symbols = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.document_symbols(&uri).await.unwrap_or_default()
                            } else { Vec::new() };
                            let _ = reply.send(symbols);
                        }
                        LspCommand::Hover { path, position, request_id, reply } => {
                            let text = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.hover_with_id(request_id, &uri, position).await.ok().flatten().and_then(|hover| ide_lsp::hover_text(Some(hover)))
                            } else { None };
                            let _ = reply.send(text);
                        }
                    }
                    let diagnostics: Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)> = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                    if !diagnostics.is_empty() { let _ = updates.send(LspActorUpdate::Diagnostics(diagnostics)); }
                    let resources = client.take_workspace_resource_updates();
                    if !resources.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceResources(resources)); }
                    let documents = client.take_workspace_updates().into_iter().filter_map(|(uri, text)| ide_lsp::uri_path(&uri).map(|path| (path, text))).collect::<Vec<_>>();
                    if !documents.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceText(documents)); }
                }
            })
        });
        actor_task.detach();
    }

    fn refresh_workspace_entries(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let scan = cx.background_spawn(async move { scan_workspace(&root) });
        cx.spawn(async move |this, cx| {
            if let Ok(entries) = scan.await {
                this.update(cx, |ide, cx| {
                    ide.entries = entries;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn start_debug_actor(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<DebugCommand>();
        self.debug_sender = Some(sender);
        let debug_task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                let mut adapter_path = path;
                let mut adapter: Option<ide_dap::DebugAdapter> = None;
                while let Some(command) = receiver.recv().await {
                    match command {
                        DebugCommand::SetExecutable(new_path) => {
                            adapter = None;
                            adapter_path = new_path;
                        }
                        DebugCommand::Start {
                            root,
                            bin_name,
                            breakpoints,
                            reply,
                        } => {
                            let result = async {
                                let program =
                                    ide_cargo::build_executable_for_bin(&root, bin_name.as_deref())
                                        .await
                                        .map_err(|error| error.to_string())?;
                                let mut session = ide_dap::DebugAdapter::spawn(&adapter_path)
                                    .await
                                    .map_err(|error| error.to_string())?;
                                session
                                    .initialize()
                                    .await
                                    .map_err(|error| error.to_string())?;
                                for (file, lines) in breakpoints {
                                    session
                                        .set_breakpoints(&file, &lines)
                                        .await
                                        .map_err(|error| error.to_string())?;
                                }
                                session
                                    .launch(&program, &root)
                                    .await
                                    .map_err(|error| error.to_string())?;
                                session
                                    .configuration_done()
                                    .await
                                    .map_err(|error| error.to_string())?;
                                let snapshot = wait_for_debug_snapshot(&mut session).await?;
                                adapter = Some(session);
                                Ok::<DebugSnapshot, String>(snapshot)
                            }
                            .await;
                            if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                adapter = None;
                            }
                            let _ = reply.send(result);
                        }
                        DebugCommand::Continue(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .continue_execution(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::Next(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .next(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::StepIn(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .step_in(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::StepOut(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .step_out(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::Stop => {
                            if let Some(session) = adapter.take() {
                                let _ = session.disconnect().await;
                            }
                        }
                        DebugCommand::SetBreakpoints { path, lines } => {
                            if let Some(session) = &mut adapter {
                                let _ = session.set_breakpoints(&path, &lines).await;
                            }
                        }
                    }
                }
            })
        });
        debug_task.detach();
    }

    fn retry_toolchain(&mut self, cx: &mut Context<Self>) {
        self.tool_status = "Downloading Rust tools…".to_owned();
        self.tool_error = false;
        let toolchain = self.toolchain.clone();
        let task = cx.background_spawn(async move {
            let analyzer = install_rust_analyzer(&toolchain).map_err(|error| error.to_string())?;
            let debugger = install_codelldb(&toolchain).map_err(|error| error.to_string())?;
            Ok::<_, String>((analyzer, debugger))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok((analyzer, debugger)) => {
                        let documents = ide
                            .tabs
                            .iter()
                            .filter(|tab| tab.lsp_enabled())
                            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
                            .collect();
                        let restarted = ide.lsp_sender.as_ref().is_some_and(|sender| {
                            sender.send(LspCommand::Restart { documents }).is_ok()
                        });
                        if !restarted {
                            ide.start_lsp_actor(analyzer.clone(), cx);
                        }
                        if let Some(sender) = &ide.debug_sender {
                            let _ = sender.send(DebugCommand::SetExecutable(debugger.clone()));
                        } else {
                            ide.start_debug_actor(debugger.clone(), cx);
                        }
                        ide.tool_status = "RA: Ready · LLDB: Ready".to_owned();
                        ide.debug_status = "LLDB: Ready".to_owned();
                        ide.tool_error = false;
                    }
                    Err(error) => {
                        ide.tool_status = format!("Tool download failed: {error}");
                        ide.tool_error = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn restart_lsp(&mut self, cx: &mut Context<Self>) {
        let Some(sender) = &self.lsp_sender else {
            self.tool_status = "rust-analyzer is unavailable".to_owned();
            cx.notify();
            return;
        };
        let documents = self
            .tabs
            .iter()
            .filter(|tab| tab.lsp_enabled())
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect();
        if sender.send(LspCommand::Restart { documents }).is_ok() {
            self.tool_status = "rust-analyzer restarted".to_owned();
        } else {
            self.tool_status = "Could not restart rust-analyzer".to_owned();
        }
        cx.notify();
    }

    fn run_cargo(&mut self, action: CargoAction, cx: &mut Context<Self>) {
        if self.save_all_on_build {
            self.save_all_documents(cx);
        }
        self.panel_open = true;
        self.panel_tab = if action == CargoAction::Check {
            PanelTab::Problems
        } else {
            PanelTab::Output
        };
        self.cargo_output.clear();
        self.problems.clear();
        self.status = format!(
            "Running cargo {}…",
            action.arguments().first().copied().unwrap_or("")
        );
        let root = self.root.clone();
        let bin_name = self
            .active_document()
            .and_then(|document| selected_bin(&root, &document.path));
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                let on_event = move |event| {
                    let _ = sender.send(event);
                };
                if let Some(bin_name) = bin_name.as_deref() {
                    ide_cargo::run_bin(action, &root, bin_name, on_event).await
                } else {
                    ide_cargo::run(action, &root, on_event).await
                }
            })
            .and_then(|status| status.map_err(|error| error.to_string()))
        });
        cx.spawn(async move |this, cx| {
            tokio::pin!(task);
            let status = loop {
                tokio::select! {
                    result = &mut task => break result,
                    event = receiver.recv() => if let Some(event) = event {
                        this.update(cx, |ide, cx| {
                            match event {
                                CargoEvent::Stdout(line) | CargoEvent::Stderr(line) => ide.cargo_output.push(line),
                                CargoEvent::Diagnostic(diagnostic) => ide.problems.push(diagnostic),
                            }
                            if ide.cargo_output.len() > 3000 { ide.cargo_output.drain(..1000); }
                            cx.notify();
                        }).ok();
                    }
                }
            };
            this.update(cx, |ide, cx| {
                while let Ok(event) = receiver.try_recv() {
                    match event {
                        CargoEvent::Stdout(line) | CargoEvent::Stderr(line) => {
                            ide.cargo_output.push(line)
                        }
                        CargoEvent::Diagnostic(diagnostic) => ide.problems.push(diagnostic),
                    }
                }
                ide.status = match status {
                    Ok(status) => format!("Cargo exited: {status}"),
                    Err(error) => format!("Cargo failed: {error}"),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn start_debug(&mut self, cx: &mut Context<Self>) {
        let Some(sender) = self.debug_sender.clone() else {
            self.debug_status = "CodeLLDB is not ready".to_owned();
            cx.notify();
            return;
        };
        let root = self.root.clone();
        let bin_name = self
            .active_document()
            .and_then(|document| selected_bin(&root, &document.path));
        let breakpoints = self
            .breakpoints
            .iter()
            .map(|(path, lines)| {
                (
                    path.clone(),
                    lines.iter().map(|line| *line as u32).collect(),
                )
            })
            .collect();
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(DebugCommand::Start {
            root,
            bin_name,
            breakpoints,
            reply,
        });
        self.debug_status = "Building and starting debugger…".to_owned();
        cx.spawn(async move |this, cx| {
            let result = response.await;
            this.update(cx, |ide, cx| {
                ide.debug_status = match result {
                    Ok(Ok(snapshot)) => {
                        ide.apply_debug_snapshot(snapshot);
                        ide.debug_status.clone()
                    }
                    Ok(Err(error)) => format!("Debug failed: {error}"),
                    Err(_) => "Debugger stopped unexpectedly".to_owned(),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn debug_command(&mut self, command: DebugCommand, cx: &mut Context<Self>) {
        if let Some(sender) = &self.debug_sender {
            let _ = sender.send(command);
        }
        cx.notify();
    }

    fn run_debug_step(&mut self, action: DebugButton, cx: &mut Context<Self>) {
        let Some(sender) = self.debug_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let command = match action {
            DebugButton::Continue => DebugCommand::Continue(reply),
            DebugButton::Next => DebugCommand::Next(reply),
            DebugButton::StepIn => DebugCommand::StepIn(reply),
            DebugButton::StepOut => DebugCommand::StepOut(reply),
            _ => return,
        };
        let _ = sender.send(command);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(snapshot)) = response.await {
                this.update(cx, |ide, cx| {
                    ide.apply_debug_snapshot(snapshot);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn apply_debug_snapshot(&mut self, snapshot: DebugSnapshot) {
        self.debug_stack = snapshot.stack;
        self.debug_variables = snapshot.variables;
        self.execution_location = snapshot.location;
        self.debug_status = if snapshot.terminated {
            "Debug session ended".to_owned()
        } else {
            "Debugging".to_owned()
        };
        self.panel_open = true;
    }

    fn toggle_breakpoint(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        let lines = self.breakpoints.entry(path.clone()).or_default();
        if !lines.insert(line + 1) {
            lines.remove(&(line + 1));
        }
        let updated = lines.iter().map(|line| *line as u32).collect::<Vec<_>>();
        if self.debug_status == "Debugging" {
            self.debug_command(
                DebugCommand::SetBreakpoints {
                    path,
                    lines: updated,
                },
                cx,
            );
        }
        cx.notify();
    }

    fn choose_modal(&mut self, modal: Modal) {
        self.cancel_search();
        self.modal = Some(modal);
        self.query.clear();
        self.search_results.clear();
        self.command_index = 0;
    }

    fn cancel_search(&mut self) {
        self.search_cancel.store(true, AtomicOrdering::Relaxed);
        self.search_cancel = Arc::new(AtomicBool::new(false));
        self.search_generation = self.search_generation.wrapping_add(1);
    }

    fn execute_palette_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.to_lowercase();
        let Some(command) = COMMANDS
            .iter()
            .filter(|command| palette_matches(command, &query))
            .nth(self.command_index)
            .copied()
        else {
            return;
        };
        self.cancel_search();
        self.modal = None;
        match command {
            "File: New File" => self.new_untitled_tab(cx),
            "File: Open File" => self.open_file_dialog(cx),
            "File: Open Folder" => self.open_folder_dialog(cx),
            "File: Save" => self.save_active(cx),
            "File: Save As" => self.save_active_as(cx),
            "File: Save All" => self.save_all_documents(cx),
            "File: Close Tab" => self.close_active_tab(cx),
            "File: Close All Tabs" => self.close_all_tabs(cx),
            "File: Revert" => self.revert_active_tab(cx),
            "File: Quit" => {
                self.save_session_now();
                cx.quit();
            }
            "Edit: Undo" => self.undo_redo_active(false, cx),
            "Edit: Redo" => self.undo_redo_active(true, cx),
            "Edit: Cut" => {
                if let Some(text) = self
                    .active_document()
                    .and_then(|tab| tab.buffer.selected_text())
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.edit_active("", cx);
                }
            }
            "Edit: Copy" => {
                if let Some(text) = self
                    .active_document()
                    .and_then(|tab| tab.buffer.selected_text())
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
            "Edit: Paste" => {
                if let Some(text) = cx
                    .read_from_clipboard()
                    .and_then(|clipboard| clipboard.text())
                {
                    self.edit_active(&text, cx);
                }
            }
            "Edit: Toggle Line Comment" => self.toggle_comment(cx),
            "Edit: Duplicate Line" => self.duplicate_line_active(cx),
            "Edit: Move Line Up" => self.move_lines_active(true, cx),
            "Edit: Move Line Down" => self.move_lines_active(false, cx),
            "Edit: Quick Fix" => self.request_quick_fixes(cx),
            "Edit: Rename Symbol" => self.request_rename(cx),
            "Edit: Format Document" => self.run_cargo(CargoAction::Fmt, cx),
            "Selection: Select All" => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.move_cursor(tab.buffer.text().len_chars(), false);
                    tab.buffer.move_cursor(0, true);
                }
            }
            "Selection: Expand to Line" => {
                if let Some(tab) = self.active_document_mut() {
                    let cursor = tab.buffer.cursor();
                    let rope = tab.buffer.text().clone();
                    let line = rope.char_to_line(cursor.min(rope.len_chars()));
                    let start = rope.line_to_char(line);
                    let end = rope.line_to_char((line + 1).min(rope.len_lines().saturating_sub(1)));
                    tab.buffer.move_cursor(start, false);
                    tab.buffer.move_cursor(end, true);
                }
            }
            "Selection: Expand to Word" => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.select_word_or_next_occurrence();
                }
            }
            "Selection: Single Cursor" => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.collapse_cursors();
                }
            }
            "Find: Find" => {
                self.cancel_search();
                self.modal = Some(Modal::Find);
                self.query.clear();
            }
            "Find: Find Next" => self.find_next_occurrence(false, cx),
            "Find: Find Previous" => self.find_next_occurrence(true, cx),
            "Find: Replace" => {
                self.cancel_search();
                self.modal = Some(Modal::Replace);
                self.query.clear();
            }
            "Find: Find in Files" => self.choose_modal(Modal::Search),
            "View: Toggle Sidebar" => self.sidebar_open = !self.sidebar_open,
            "View: Toggle Minimap" => {
                self.minimap_open = !self.minimap_open;
                self.write_config();
            }
            "View: Toggle Status Bar" => self.status_bar_open = !self.status_bar_open,
            "View: Toggle Output Panel" => self.panel_open = !self.panel_open,
            "View: Show Problems" => {
                self.panel_open = true;
                self.panel_tab = PanelTab::Problems;
            }
            "View: Show Debug Console" => {
                self.panel_open = true;
                self.panel_tab = PanelTab::Debug;
            }
            "View: Toggle Terminal" => self.toggle_terminal_panel(cx),
            "View: Toggle Split Editor" => self.toggle_split(cx),
            "View: Toggle Word Wrap" => {
                if !self.active_safe_mode() {
                    self.word_wrap = !self.word_wrap;
                    self.write_config();
                }
            }
            "View: Full Screen" => {
                window.toggle_fullscreen();
            }
            "Goto: Anything" => self.choose_modal(Modal::QuickOpen),
            "Goto: Definition" => self.go_to_definition(cx),
            "Goto: Reference" => self.go_to_reference(cx),
            "Goto: Line" => {
                self.modal = Some(Modal::GotoLine);
                self.query.clear();
            }
            "Goto: Matching Bracket" => self.jump_to_matching_bracket(cx),
            "Goto: Symbol" => self.open_goto_symbol(cx),
            "Tools: Command Palette" => self.choose_modal(Modal::Commands),
            "Tools: Retry Downloads" => self.retry_toolchain(cx),
            "LSP: Restart Server" => self.restart_lsp(cx),
            "Cargo: Run" => self.run_cargo(CargoAction::Run, cx),
            "Cargo: Test" => self.run_cargo(CargoAction::Test, cx),
            "Cargo: Check" => {
                self.panel_tab = PanelTab::Problems;
                self.run_cargo(CargoAction::Check, cx);
            }
            "Cargo: Clippy" => self.run_cargo(CargoAction::Clippy, cx),
            "Format: rustfmt" => self.run_cargo(CargoAction::Fmt, cx),
            "Debug: Start" => self.start_debug(cx),
            "Debug: Continue" => self.run_debug_step(DebugButton::Continue, cx),
            "Debug: Step Over" => self.run_debug_step(DebugButton::Next, cx),
            "Debug: Step Into" => self.run_debug_step(DebugButton::StepIn, cx),
            "Debug: Step Out" => self.run_debug_step(DebugButton::StepOut, cx),
            "Debug: Stop" => {
                self.debug_command(DebugCommand::Stop, cx);
                self.debug_status = "Debugger stopped".to_owned();
            }
            "Preferences: Open Settings" => self.open_settings(cx),
            "Preferences: Open config.toml" => self.open_config(cx),
            "Preferences: Format on Save" => {
                self.format_on_save = !self.format_on_save;
                self.persist_preferences();
                self.write_config();
            }
            "Preferences: Inlay Hints" => {
                self.inlay_hints_enabled = !self.inlay_hints_enabled;
                self.last_inlay_window = None;
                self.pending_inlay_window = None;
                self.inlay_generation = self.inlay_generation.wrapping_add(1);
                self.persist_preferences();
            }
            "Help: Toolchain Status" => self.show_toolchain_status(cx),
            "Help: Keyboard Shortcuts" => self.show_keyboard_shortcuts(cx),
            "Help: About" => self.show_about(cx),
            _ => {}
        }
        cx.notify();
    }

    fn open_file_at(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        self.pending_line = Some((path.clone(), line.saturating_sub(1)));
        self.cancel_search();
        self.modal = None;
        self.open_file(path, cx);
    }

    fn update_search(&mut self, cx: &mut Context<Self>) {
        if self.modal != Some(Modal::Search) {
            return;
        }
        self.cancel_search();
        if self.query.is_empty() {
            self.search_results.clear();
            cx.notify();
            return;
        }
        let generation = self.search_generation;
        let root = self.root.clone();
        let query = self.query.to_lowercase();
        let cancel = Arc::clone(&self.search_cancel);
        let task = cx.background_spawn(async move { search_workspace(&root, &query, cancel) });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |ide, cx| {
                if ide.search_generation == generation {
                    ide.search_results = results
                        .into_iter()
                        .map(|(path, line, text)| SearchResult { path, line, text })
                        .collect();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn commit_edit(
        &mut self,
        index: usize,
        old_rope: &Rope,
        change: &BufferChange,
        cx: &mut Context<Self>,
    ) {
        self.finish_tab_edit(index, old_rope, change, cx);
        self.sync_lsp(cx, false, true);
    }

    fn finish_tab_edit(
        &mut self,
        index: usize,
        old_rope: &Rope,
        change: &BufferChange,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let needs_background = tab.record_edit(old_rope, change);
        if needs_background {
            self.start_background_syntax_parse(index, cx);
        }
    }

    fn start_background_syntax_parse(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        if tab.syntax_pending || tab.pending_syntax_edits.is_empty() {
            return;
        }
        let edits = tab.pending_syntax_edits.clone();
        let rope = tab.buffer.text().clone();
        let version = tab.revision;
        let path = tab.path.clone();
        let Some(job) = tab.syntax.prepare_background_parse(edits, rope) else {
            return;
        };
        tab.syntax_pending = true;
        let task = cx.background_spawn(async move { (version, job.run()) });
        cx.spawn(async move |this, cx| {
            let (version, tree) = task.await;
            this.update(cx, |ide, cx| {
                let Some(index) = ide.tabs.iter().position(|tab| tab.path == path) else {
                    return;
                };
                let mut restart = false;
                let mut notify = false;
                if let Some(tab) = ide.tabs.get_mut(index) {
                    tab.syntax_pending = false;
                    if version == tab.revision && tree.is_some() {
                        if let Some(tree) = tree {
                            tab.syntax.replace_tree(tree);
                            tab.syntax_version = version;
                            tab.pending_syntax_edits.clear();
                            tab.invalidate_highlight_cache();
                            notify = true;
                        }
                    } else if tree.is_none() {
                        tab.pending_syntax_edits.clear();
                    } else {
                        restart = !tab.pending_syntax_edits.is_empty();
                    }
                }
                if restart {
                    ide.start_background_syntax_parse(index, cx);
                }
                if notify {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn edit_active(&mut self, replacement: &str, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        if self.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let (old_rope, change) = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let change = tab.buffer.replace_selection(replacement);
            (old_rope, change)
        };
        self.finish_tab_edit(index, &old_rope, &change, cx);
    }

    fn type_character_active(&mut self, character: &str, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        if self.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer
                .type_character(character)
                .map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.finish_tab_edit(index, &old_rope, &change, cx);
        }
    }

    fn undo_redo_active(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        if self.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let changed = if redo {
                tab.buffer.redo()
            } else {
                tab.buffer.undo()
            };
            if changed {
                let change = BufferChange {
                    start_char: 0,
                    old_end_char: old_rope.len_chars(),
                    new_end_char: tab.buffer.text().len_chars(),
                };
                Some((old_rope, change))
            } else {
                None
            }
        };
        if let Some((old_rope, change)) = edit {
            self.finish_tab_edit(index, &old_rope, &change, cx);
        }
    }

    fn start_lsp_request(&mut self) -> Option<u64> {
        self.lsp_control
            .as_ref()
            .map(|control| control.handle.allocate_request_id())
    }

    fn cancel_lsp_request(&mut self, kind: LspRequestKind) {
        let id = match kind {
            LspRequestKind::Hover => self.hover_request_id.take(),
            LspRequestKind::Completion => self.completion_request_id.take(),
            LspRequestKind::InlayHints => self.inlay_request_id.take(),
        };
        if let (Some(id), Some(control)) = (id, &self.lsp_control) {
            let _ = control.cancel.send(id);
        }
    }

    fn sync_lsp(&mut self, cx: &mut Context<Self>, request_completion: bool, text_changed: bool) {
        if self.active_document().is_some_and(|tab| !tab.lsp_enabled()) {
            self.completions.clear();
            self.path_completions.clear();
            return;
        }
        let (path, cursor, position, pending_change, fallback_text) = {
            let Some(tab) = self.active_document_mut() else {
                return;
            };
            let pending_change = if text_changed {
                tab.last_lsp_change.take()
            } else {
                None
            };
            let fallback_text =
                (text_changed && pending_change.is_none()).then(|| tab.buffer.to_string());
            (
                tab.path.clone(),
                tab.buffer.cursor(),
                cursor_lsp_position(&tab.buffer),
                pending_change,
                fallback_text,
            )
        };
        self.completion_anchor = (
            320.0 + position.character as f32 * 7.8,
            56.0 + position.line as f32 * 22.0,
        );
        self.update_path_completions(path.clone(), cursor, cx);
        if text_changed {
            self.cancel_lsp_request(LspRequestKind::Completion);
            self.cancel_lsp_request(LspRequestKind::Hover);
            self.cancel_lsp_request(LspRequestKind::InlayHints);
        }
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        if let Some((range, text)) = pending_change {
            let _ = sender.send(LspCommand::Change {
                path: path.clone(),
                range: Some(range),
                text,
            });
        } else if let Some(text) = fallback_text {
            let _ = sender.send(LspCommand::Change {
                path: path.clone(),
                range: None,
                text,
            });
        }
        if request_completion {
            self.cancel_lsp_request(LspRequestKind::Completion);
            let request_id = self.start_lsp_request();
            self.completion_request_id = request_id;
            self.completion_generation += 1;
            let generation = self.completion_generation;
            let (reply, response) = tokio::sync::oneshot::channel();
            let _ = sender.send(LspCommand::Complete {
                path: path.clone(),
                position,
                request_id,
                reply,
            });
            cx.spawn(async move |this, cx| {
                if let Ok((labels, diagnostics)) = response.await {
                    this.update(cx, |ide, cx| {
                        if ide.completion_generation == generation {
                            ide.completion_request_id = None;
                            ide.completions = labels;
                            ide.completion_index = 0;
                            for (path, diagnostics) in diagnostics {
                                ide.lsp_diagnostics
                                    .retain(|(old_path, _)| old_path != &path);
                                ide.lsp_diagnostics.push((path, diagnostics));
                            }
                            cx.notify();
                        }
                    })
                    .ok();
                }
            })
            .detach();
        }
    }

    fn update_path_completions(&mut self, path: PathBuf, cursor: usize, cx: &mut Context<Self>) {
        let prefix = self
            .active_document()
            .filter(|tab| tab.path == path)
            .and_then(|tab| string_path_prefix_in_line(tab.buffer.text(), cursor));
        let Some((start, typed)) = prefix else {
            self.path_completions.clear();
            return;
        };
        let root = self.root.clone();
        self.path_completion_generation += 1;
        let generation = self.path_completion_generation;
        let task =
            cx.background_spawn(async move { complete_project_paths(&root, &path, &typed, start) });
        cx.spawn(async move |this, cx| {
            let matches = task.await;
            this.update(cx, |ide, cx| {
                if ide.path_completion_generation == generation {
                    ide.path_completions = matches;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn request_inlay_hints(
        &mut self,
        path: PathBuf,
        start: ide_lsp::Position,
        end: ide_lsp::Position,
        cx: &mut Context<Self>,
    ) {
        if !self.inlay_hints_enabled {
            return;
        }
        let Some(tab) = self.tabs.iter().find(|tab| tab.path == path) else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let last_line = tab.buffer.line_count().saturating_sub(1) as u32;
        let mut start_line = start
            .line
            .saturating_sub(INLAY_HINT_MARGIN_LINES)
            .min(last_line);
        let mut end_line = end
            .line
            .saturating_add(INLAY_HINT_MARGIN_LINES)
            .min(last_line);
        if let Some(pending) = self
            .pending_inlay_window
            .as_ref()
            .filter(|pending| pending.path == path)
        {
            start_line = start_line.min(pending.start_line);
            end_line = end_line.max(pending.end_line);
        }
        let end_character = if end_line == end.line {
            end.character
        } else {
            tab.buffer
                .line(end_line as usize)
                .map_or(0, |line| line.encode_utf16().count()) as u32
        };
        let start = ide_lsp::Position::new(start_line, 0);
        let end = ide_lsp::Position::new(end_line, end_character);
        let rope = tab.buffer.text();
        let source = rope
            .slice(rope.line_to_char(start_line as usize)..rope.line_to_char(end_line as usize + 1))
            .to_string();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&source, &mut hasher);
        let fingerprint = std::hash::Hasher::finish(&hasher);
        let window = InlayWindow {
            path: path.clone(),
            start_line,
            end_line,
            fingerprint,
            start,
            end,
        };
        if self.last_inlay_window.as_ref() == Some(&window) {
            if self
                .pending_inlay_window
                .as_ref()
                .is_some_and(|pending| pending.path == path)
            {
                self.pending_inlay_window = None;
                self.inlay_generation = self.inlay_generation.wrapping_add(1);
            }
            return;
        }
        if self.pending_inlay_window.as_ref() == Some(&window) {
            return;
        }
        self.cancel_lsp_request(LspRequestKind::InlayHints);
        self.pending_inlay_window = Some(window);
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        self.inlay_generation = self.inlay_generation.wrapping_add(1);
        let generation = self.inlay_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let request = this
                .update(cx, |ide, _| {
                    if ide.inlay_generation != generation {
                        return None;
                    }
                    let pending = ide.pending_inlay_window.take()?;
                    ide.last_inlay_window = Some(pending.clone());
                    ide.cancel_lsp_request(LspRequestKind::InlayHints);
                    let request_id = ide.start_lsp_request();
                    ide.inlay_request_id = request_id;
                    let (reply, response) = tokio::sync::oneshot::channel();
                    let _ = sender.send(LspCommand::InlayHints {
                        path: pending.path.clone(),
                        start: pending.start,
                        end: pending.end,
                        request_id,
                        reply,
                    });
                    Some((pending.path, response))
                })
                .ok()
                .flatten();
            if let Some((path, response)) = request
                && let Ok((hints, diagnostics)) = response.await
            {
                this.update(cx, |ide, cx| {
                    if ide.inlay_generation == generation {
                        ide.inlay_request_id = None;
                        ide.inlay_hints.retain(|(hint_path, _)| hint_path != &path);
                        ide.inlay_hints.push((path.clone(), hints));
                        for (path, diagnostics) in diagnostics {
                            ide.lsp_diagnostics
                                .retain(|(old_path, _)| old_path != &path);
                            ide.lsp_diagnostics.push((path, diagnostics));
                        }
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn go_to_definition(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::Definition {
            path,
            position,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Some((path, line))) = response.await {
                this.update(cx, |ide, cx| ide.open_file_at(path, line, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn go_to_reference(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::References {
            path,
            position,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(locations) = response.await {
                this.update(cx, |ide, cx| {
                    if let Some((path, line)) = locations.first().cloned() {
                        ide.open_file_at(path, line, cx);
                    } else {
                        ide.status = "No references found".to_owned();
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn request_quick_fixes(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let diagnostics = self
            .lsp_diagnostics
            .iter()
            .filter(|(diagnostic_path, _)| diagnostic_path == &path)
            .flat_map(|(_, diagnostics)| {
                diagnostics
                    .iter()
                    .filter(|diagnostic| {
                        diagnostic.range.start.line <= position.line
                            && diagnostic.range.end.line >= position.line
                    })
                    .cloned()
            })
            .collect();
        let anchor = popup_anchor_at(&tab.buffer, self.font_size);
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::CodeActions {
            path,
            position,
            diagnostics,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(fixes) = response.await {
                this.update(cx, |ide, cx| {
                    ide.quick_fixes = fixes;
                    ide.quick_fixes_anchor = anchor;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn request_rename(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if tab.binary {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let anchor = popup_anchor_at(&tab.buffer, self.font_size);
        let fallback = word_at_cursor(&tab.buffer);
        let Some(sender) = self.lsp_sender.clone() else {
            self.status = self.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::PrepareRename {
            path: path.clone(),
            position,
            reply,
        });
        cx.spawn(async move |this, cx| {
            let placeholder = response.await.ok().flatten().unwrap_or_default();
            let text = if placeholder.is_empty() {
                fallback
            } else {
                placeholder
            };
            this.update(cx, |ide, cx| {
                if !text.is_empty() {
                    ide.rename_prompt = Some(RenamePrompt {
                        path,
                        position,
                        text,
                        anchor,
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.rename_prompt.take() else {
            return;
        };
        let new_name = prompt.text.trim().to_owned();
        if new_name.is_empty() {
            cx.notify();
            return;
        }
        let Some(sender) = self.lsp_sender.clone() else {
            self.status = self.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::Rename {
            path: prompt.path,
            position: prompt.position,
            new_name,
            reply,
        });
        cx.spawn(async move |this, cx| {
            let result = response.await;
            this.update(cx, |ide, cx| match result {
                Ok(Some(edit)) => ide.apply_workspace_edit(edit, "Renamed symbol", cx),
                _ => {
                    ide.status = ide.i18n.t("rename.failed").to_owned();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn request_git_gutter(&mut self, path: PathBuf, text: String, cx: &mut Context<Self>) {
        let workspace = self.root.clone();
        let task_path = path.clone();
        let task =
            cx.background_spawn(async move { ide_git::git_gutter(&workspace, &task_path, &text) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                if ide.tabs.iter().any(|tab| tab.path == path) {
                    match result {
                        Ok(marks) => {
                            ide.git_gutter.insert(path, marks);
                        }
                        Err(_) => {
                            ide.git_gutter.remove(&path);
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn request_hover(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        self.request_hover_at(path, position.line, position.character, cx);
    }

    fn set_hover_text(&mut self, text: Option<String>) {
        self.hover_blocks.clear();
        if let Some(text) = &text {
            let translated = self.i18n.translate_hover(text);
            self.hover_blocks = parse_hover_markdown(&translated);
        }
        self.hover_text = text;
    }

    fn refresh_hover_translation(&mut self) {
        if self.hover_text.is_some() {
            let text = self.hover_text.clone();
            self.set_hover_text(text);
        }
    }

    fn request_hover_at(
        &mut self,
        path: PathBuf,
        line: u32,
        character: u32,
        cx: &mut Context<Self>,
    ) {
        if self
            .tabs
            .iter()
            .any(|tab| tab.path == path && !tab.lsp_enabled())
        {
            return;
        }
        if self.last_hover_position.as_ref() == Some(&(path.clone(), line, character)) {
            return;
        }
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.last_hover_position = Some((path.clone(), line, character));
        self.hover_generation = self.hover_generation.wrapping_add(1);
        let generation = self.hover_generation;
        self.set_hover_text(None);
        self.send_hover_request(path, line, character, generation, cx);
    }

    fn schedule_hover_at(
        &mut self,
        path: PathBuf,
        line: u32,
        character: u32,
        cx: &mut Context<Self>,
    ) {
        if self
            .tabs
            .iter()
            .any(|tab| tab.path == path && !tab.lsp_enabled())
        {
            return;
        }
        let position = (path, line, character);
        if self.last_hover_position.as_ref() == Some(&position) {
            return;
        }
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.last_hover_position = Some(position.clone());
        self.hover_generation = self.hover_generation.wrapping_add(1);
        let generation = self.hover_generation;
        if self.hover_text.is_some() {
            self.set_hover_text(None);
            cx.notify();
        }
        let (path, line, character) = position;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            this.update(cx, |ide, cx| {
                if ide.hover_generation == generation
                    && matches!(
                        ide.last_hover_position.as_ref(),
                        Some((current_path, current_line, current_character))
                            if current_path == &path
                                && *current_line == line
                                && *current_character == character
                    )
                {
                    ide.send_hover_request(path, line, character, generation, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn send_hover_request(
        &mut self,
        path: PathBuf,
        line: u32,
        character: u32,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self
            .tabs
            .iter()
            .any(|tab| tab.path == path && !tab.lsp_enabled())
        {
            return;
        }
        let position = ide_lsp::Position::new(line, character);
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        self.cancel_lsp_request(LspRequestKind::Hover);
        let request_id = self.start_lsp_request();
        self.hover_request_id = request_id;
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::Hover {
            path,
            position,
            request_id,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(text) = response.await {
                this.update(cx, |ide, cx| {
                    if ide.hover_generation == generation {
                        ide.hover_request_id = None;
                        ide.set_hover_text(text);
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn request_blame(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if tab.safe_mode() {
            return;
        }
        let path = tab.path.clone();
        let workspace = self.root.clone();
        let blame_path = path.clone();
        let task =
            cx.background_spawn(
                async move { ide_git::blame_line(&workspace, &blame_path, line + 1) },
            );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                if ide.active_document().is_some_and(|tab| {
                    tab.path == path && tab.buffer.text().char_to_line(tab.buffer.cursor()) == line
                }) {
                    ide.line_blame = result.ok().flatten().map(|blame| {
                        (
                            path,
                            line,
                            format!(
                                "{} · {} · {}",
                                blame.author, blame.relative_time, blame.commit_summary
                            ),
                        )
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn load_dependency_status(&mut self, path: &Path, manifest: &str, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        let directories = self.toolchain.clone();
        let source = manifest.to_owned();
        let lookup_source = source.clone();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(ide_toolchain::dependency_versions(
                &directories,
                &lookup_source,
            ))?
            .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok(versions) => {
                        ide.dependencies = versions
                            .into_iter()
                            .filter_map(|(name, required, latest)| {
                                let line = source.lines().enumerate().find_map(
                                    |(line, source_line)| {
                                        source_line.split_once('=').and_then(|(dependency, _)| {
                                            (dependency.trim().trim_matches('"') == name)
                                                .then_some(line)
                                        })
                                    },
                                )?;
                                Some(DependencyStatus {
                                    path: path.clone(),
                                    line,
                                    name,
                                    required,
                                    latest,
                                })
                            })
                            .collect();
                    }
                    Err(error) => ide.status = format!("Dependency lookup failed: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_quick_fix(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(OpenDocument::safe_mode) {
            return;
        }
        let Some(fix) = self.quick_fixes.get(index).cloned() else {
            return;
        };
        self.quick_fixes.clear();
        self.apply_workspace_edit(fix.edit, &format!("Quick fix: {}", fix.title), cx);
    }

    /// Applies a `WorkspaceEdit` to closed files (atomically on disk) and then
    /// to open buffers, notifying the language server of each updated buffer.
    fn apply_workspace_edit(
        &mut self,
        edit: ide_lsp::WorkspaceEdit,
        action: &str,
        cx: &mut Context<Self>,
    ) {
        let edits_by_path = ide_lsp::workspace_edit_text_edits(&edit)
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        if edits_by_path.is_empty() {
            self.status = format!("{action}: no changes");
            cx.notify();
            return;
        }
        if edits_by_path.keys().any(|path| {
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            !resolved.starts_with(&self.root)
        }) {
            self.status = format!("{action}: target is outside this workspace");
            cx.notify();
            return;
        }
        let mut disk_edits = std::collections::BTreeMap::new();
        let mut open_edits = std::collections::BTreeMap::new();
        for (path, edits) in edits_by_path {
            if self.tabs.iter().any(|tab| tab.path == path) {
                open_edits.insert(path, edits);
            } else {
                disk_edits.insert(path, edits);
            }
        }
        let action = action.to_owned();
        let task = cx.background_spawn(async move {
            apply_disk_text_edits(&disk_edits)?;
            Ok::<_, std::io::Error>(open_edits)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| match result {
                Ok(open_edits) => {
                    let mut changed_documents = Vec::new();
                    let mut gutter_updates = Vec::new();
                    for (path, edits) in open_edits {
                        if let Some(index) = ide.tabs.iter().position(|tab| tab.path == path) {
                            if ide.tabs[index].safe_mode() {
                                continue;
                            }
                            let old_rope = ide.tabs[index].buffer.text().clone();
                            let new = apply_text_edits(&old_rope.to_string(), &edits);
                            let chars = ide.tabs[index].buffer.text().len_chars();
                            let change = ide.tabs[index].buffer.replace(0..chars, &new);
                            ide.finish_tab_edit(index, &old_rope, &change, cx);
                            changed_documents.push((path.clone(), new.clone()));
                            gutter_updates.push((path, new));
                        }
                    }
                    if let Some(sender) = &ide.lsp_sender {
                        for (path, text) in changed_documents {
                            let _ = sender.send(LspCommand::Change {
                                path,
                                range: None,
                                text,
                            });
                        }
                    }
                    for (path, text) in gutter_updates {
                        ide.request_git_gutter(path, text, cx);
                    }
                    ide.status = action;
                }
                Err(error) => ide.status = format!("{action} failed: {error}"),
            })
            .ok();
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    fn accept_completion(
        &mut self,
        insert_text: &str,
        tabstops: &[std::ops::Range<usize>],
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.active else {
            return;
        };
        let (insertion_start, old_rope, change) = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let cursor = tab.buffer.cursor();
            let mut insertion_start = cursor;
            while insertion_start > 0 {
                let character = tab.buffer.text().char(insertion_start - 1);
                if character.is_alphanumeric() || character == '_' {
                    insertion_start -= 1;
                } else {
                    break;
                }
            }
            let change = tab.buffer.replace(insertion_start..cursor, insert_text);
            (insertion_start, old_rope, change)
        };
        self.finish_tab_edit(index, &old_rope, &change, cx);
        self.snippet_tabstops = tabstops.to_vec();
        self.snippet_index = 0;
        self.snippet_start = insertion_start;
        self.select_snippet_tabstop(insertion_start);
    }

    fn select_snippet_tabstop(&mut self, insertion_start: usize) {
        let Some(range) = self.snippet_tabstops.get(self.snippet_index).cloned() else {
            self.snippet_tabstops.clear();
            return;
        };
        let mut completed = false;
        if let Some(tab) = self.active_document_mut() {
            let start = insertion_start + range.start;
            let end = insertion_start + range.end;
            tab.buffer.move_cursor(start, false);
            if end > start {
                tab.buffer.move_cursor(end, true);
            } else if self.snippet_index + 1 == self.snippet_tabstops.len() {
                completed = true;
            }
        }
        if completed {
            self.snippet_tabstops.clear();
        }
    }

    fn move_snippet_tabstop(&mut self, forward: bool) {
        if self.snippet_tabstops.is_empty() {
            return;
        }
        if forward {
            if self.snippet_index + 1 >= self.snippet_tabstops.len() {
                self.snippet_tabstops.clear();
                return;
            }
            self.snippet_index += 1;
        } else {
            self.snippet_index = self.snippet_index.saturating_sub(1);
        }
        let Some(range) = self.snippet_tabstops.get(self.snippet_index).cloned() else {
            self.snippet_tabstops.clear();
            return;
        };
        let insertion_start = self.snippet_start;
        let start = insertion_start + range.start;
        let end = insertion_start + range.end;
        let final_empty = end == start && self.snippet_index + 1 == self.snippet_tabstops.len();
        if let Some(tab) = self.active_document_mut() {
            tab.buffer.move_cursor(start, false);
            if end > start {
                tab.buffer.move_cursor(end, true);
            }
        }
        if final_empty {
            self.snippet_tabstops.clear();
        }
    }

    fn accept_path_completion(&mut self, label: &str, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        let (old_rope, change) = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let cursor = tab.buffer.cursor();
            let Some((start, _)) = string_path_prefix_in_line(tab.buffer.text(), cursor) else {
                return;
            };
            let change = tab.buffer.replace(start..cursor, label);
            (old_rope, change)
        };
        self.finish_tab_edit(index, &old_rope, &change, cx);
        self.path_completions.clear();
    }

    fn remove_backward(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        if self.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer.backspace().map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.finish_tab_edit(index, &old_rope, &change, cx);
        }
    }

    fn handle_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let command = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let shift = event.keystroke.modifiers.shift;
        let alt = event.keystroke.modifiers.alt;
        if key == "escape" && self.open_menu.is_some() {
            self.open_menu = None;
            self.open_submenu = None;
            cx.notify();
            return;
        }
        if self.terminal_focused {
            if command && key.eq_ignore_ascii_case("j") {
                self.panel_open = !self.panel_open;
                if !self.panel_open {
                    self.terminal_focused = false;
                }
                cx.notify();
                return;
            }
            if key == "escape" {
                self.terminal_focused = false;
                cx.notify();
                return;
            }
            self.send_terminal_key(event);
            cx.notify();
            return;
        }
        if self.rename_prompt.is_some() {
            if key == "escape" {
                self.rename_prompt = None;
                cx.notify();
                return;
            }
            if key == "enter" {
                self.submit_rename(cx);
                return;
            }
            if key == "backspace" {
                if let Some(prompt) = self.rename_prompt.as_mut() {
                    prompt.text.pop();
                }
                cx.notify();
                return;
            }
            if !command
                && !alt
                && let Some(character) = event.keystroke.key_char.as_deref()
                && !character.is_empty()
                && character.chars().all(|ch| !ch.is_control())
            {
                if let Some(prompt) = self.rename_prompt.as_mut() {
                    prompt.text.push_str(character);
                }
                cx.notify();
            }
            return;
        }
        if key == "f11" {
            window.toggle_fullscreen();
            return;
        }
        if key == "f2" {
            self.request_rename(cx);
            return;
        }
        if command && alt && key.eq_ignore_ascii_case("p") {
            self.open_folder_dialog(cx);
            return;
        }
        if command && shift && key.eq_ignore_ascii_case("s") {
            self.save_active_as(cx);
            return;
        }
        if command && shift && key.eq_ignore_ascii_case("i") {
            self.run_cargo(CargoAction::Fmt, cx);
            return;
        }
        if command && (key == "/" || key == "?") {
            self.toggle_comment(cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("m") {
            self.jump_to_matching_bracket(cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("b") {
            self.sidebar_open = !self.sidebar_open;
            cx.notify();
            return;
        }
        if command && key.eq_ignore_ascii_case("j") {
            self.panel_open = !self.panel_open;
            cx.notify();
            return;
        }
        if command && key.eq_ignore_ascii_case("w") {
            self.close_active_tab(cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("n") {
            self.new_untitled_tab(cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("o") {
            self.open_file_dialog(cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("q") {
            self.save_session_now();
            cx.quit();
            return;
        }
        if command && key.eq_ignore_ascii_case("r") {
            self.open_goto_symbol(cx);
            return;
        }
        if command && key == "\\" {
            self.toggle_split(cx);
            return;
        }
        if command && key == "`" {
            self.toggle_terminal_panel(cx);
            return;
        }
        if command && !shift && key.eq_ignore_ascii_case("f") {
            self.cancel_search();
            self.modal = Some(Modal::Find);
            self.query.clear();
            cx.notify();
            return;
        }
        if command && key.eq_ignore_ascii_case("h") {
            self.cancel_search();
            self.modal = Some(Modal::Replace);
            self.query.clear();
            cx.notify();
            return;
        }
        if command && key.eq_ignore_ascii_case("g") {
            self.cancel_search();
            self.modal = Some(Modal::GotoLine);
            self.query.clear();
            cx.notify();
            return;
        }
        if command && key.eq_ignore_ascii_case("l") {
            if let Some(tab) = self.active_document_mut() {
                let cursor = tab.buffer.cursor();
                let rope = tab.buffer.text().clone();
                let line = rope.char_to_line(cursor.min(rope.len_chars()));
                let start = rope.line_to_char(line);
                let end = rope.line_to_char((line + 1).min(rope.len_lines().saturating_sub(1)));
                tab.buffer.move_cursor(start, false);
                tab.buffer.move_cursor(end, true);
            }
            cx.notify();
            return;
        }
        if command && shift && key.eq_ignore_ascii_case("d") {
            self.duplicate_line_active(cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("d") {
            if let Some(tab) = self.active_document_mut() {
                tab.buffer.select_word_or_next_occurrence();
            }
            cx.notify();
            return;
        }
        if alt && !command && matches!(key, "up" | "down") {
            self.move_lines_active(key == "up", cx);
            return;
        }
        if command && (key == "=" || key == "+") {
            self.change_font_size(1.0, cx);
            return;
        }
        if command && key == "-" {
            self.change_font_size(-1.0, cx);
            return;
        }
        if command && key == "0" {
            self.font_size = 13.0;
            self.persist_preferences();
            cx.notify();
            return;
        }
        if key == "f3" {
            self.find_next_occurrence(shift, cx);
            return;
        }
        let revision_before = self.active_document().map_or(0, |tab| tab.revision);
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.hover_generation = self.hover_generation.wrapping_add(1);
        self.last_hover_position = None;
        self.set_hover_text(None);
        self.line_blame = None;
        if self.completions.is_empty() && key != "tab" {
            self.snippet_tabstops.clear();
        }
        if !self.path_completions.is_empty() && key == "escape" {
            self.path_completions.clear();
        } else if !self.path_completions.is_empty() && matches!(key, "enter" | "tab") {
            if let Some(choice) = self.path_completions.first().cloned() {
                self.accept_path_completion(&choice, cx);
            }
        } else if command && shift && key.eq_ignore_ascii_case("p") {
            self.choose_modal(Modal::Commands);
        } else if matches!(self.modal, Some(Modal::Commands | Modal::GotoSymbol)) && key == "escape"
        {
            self.cancel_search();
            self.modal = None;
        } else if matches!(self.modal, Some(Modal::Commands | Modal::GotoSymbol)) && key == "down" {
            let query = self.query.to_lowercase();
            let count = if self.modal == Some(Modal::Commands) {
                COMMANDS
                    .iter()
                    .filter(|command| palette_matches(command, &query))
                    .count()
            } else {
                self.symbols
                    .iter()
                    .filter(|symbol| symbol_matches(symbol, &query))
                    .count()
            };
            self.command_index = (self.command_index + 1).min(count.saturating_sub(1));
        } else if matches!(self.modal, Some(Modal::Commands | Modal::GotoSymbol)) && key == "up" {
            self.command_index = self.command_index.saturating_sub(1);
        } else if self.modal == Some(Modal::Commands) && key == "enter" {
            self.execute_palette_command(window, cx);
        } else if self.modal == Some(Modal::GotoSymbol) && key == "enter" {
            self.open_symbol_selection(cx);
        } else if matches!(self.modal, Some(Modal::Find | Modal::Replace)) && key == "enter" {
            self.cancel_search();
            self.modal = None;
            self.find_next_occurrence(false, cx);
        } else if self.modal == Some(Modal::GotoLine) && key == "enter" {
            self.goto_line_selection(cx);
        } else if command && key == "." {
            self.request_quick_fixes(cx);
        } else if key == "f12" {
            if shift {
                self.go_to_reference(cx);
            } else {
                self.go_to_definition(cx);
            }
        } else if self.completions.is_empty() && key == "tab" && !self.snippet_tabstops.is_empty() {
            self.move_snippet_tabstop(!shift);
        } else if !self.completions.is_empty() && key == "escape" {
            self.completions.clear();
        } else if !self.completions.is_empty() && key == "down" {
            self.completion_index =
                (self.completion_index + 1).min(self.completions.len().saturating_sub(1));
        } else if !self.completions.is_empty() && key == "up" {
            self.completion_index = self.completion_index.saturating_sub(1);
        } else if !self.completions.is_empty() && matches!(key, "enter" | "tab") {
            let choice = self.completions.get(self.completion_index).cloned();
            self.completions.clear();
            if let Some(choice) = choice {
                self.accept_completion(&choice.insert_text, &choice.tabstops, cx);
            }
        } else if command && key.eq_ignore_ascii_case("p") {
            self.choose_modal(Modal::QuickOpen);
        } else if command && shift && key.eq_ignore_ascii_case("f") {
            self.choose_modal(Modal::Search);
        } else if self.modal.is_some() && key == "escape" {
            self.cancel_search();
            self.modal = None;
        } else if self.modal.is_some() && key == "backspace" {
            self.query.pop();
            self.command_index = 0;
            self.update_search(cx);
        } else if self.modal.is_some()
            && !command
            && !event.keystroke.modifiers.alt
            && let Some(character) = event.keystroke.key_char.as_deref()
            && !character.is_empty()
            && character.chars().all(|ch| !ch.is_control())
        {
            self.query.push_str(character);
            self.command_index = 0;
            self.update_search(cx);
        } else if command && key.eq_ignore_ascii_case("s") {
            self.save_active(cx);
        } else if command && key.eq_ignore_ascii_case("z") {
            self.undo_redo_active(shift, cx);
        } else if command && key.eq_ignore_ascii_case("y") {
            self.undo_redo_active(true, cx);
        } else if command && key.eq_ignore_ascii_case("a") {
            if let Some(tab) = self.active_document_mut() {
                tab.buffer.move_cursor(tab.buffer.text().len_chars(), false);
                tab.buffer.move_cursor(0, true);
            }
        } else if command && key.eq_ignore_ascii_case("c") {
            if let Some(text) = self
                .active_document()
                .and_then(|tab| tab.buffer.selected_text())
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        } else if command && key.eq_ignore_ascii_case("x") {
            if let Some(text) = self
                .active_document()
                .and_then(|tab| tab.buffer.selected_text())
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.edit_active("", cx);
            }
        } else if command && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx
                .read_from_clipboard()
                .and_then(|clipboard| clipboard.text())
            {
                self.edit_active(&text, cx);
            }
        } else if key == "backspace" {
            self.remove_backward(cx);
        } else if key == "delete" {
            let Some(index) = self.active else {
                return;
            };
            if self.tabs.get(index).is_none_or(|tab| tab.binary) {
                return;
            }
            let edit = {
                let Some(tab) = self.tabs.get_mut(index) else {
                    return;
                };
                let old_rope = tab.buffer.text().clone();
                tab.buffer.delete_forward().map(|change| (old_rope, change))
            };
            if let Some((old_rope, change)) = edit {
                self.finish_tab_edit(index, &old_rope, &change, cx);
            }
        } else if key == "escape" {
            if let Some(tab) = self.active_document_mut() {
                tab.buffer.collapse_cursors();
            }
            self.quick_fixes.clear();
        } else if matches!(key, "left" | "right" | "up" | "down" | "home" | "end") {
            if let Some(tab) = self.active_document_mut() {
                match key {
                    "left" => tab.buffer.move_horizontal(false, shift),
                    "right" => tab.buffer.move_horizontal(true, shift),
                    "up" => tab.buffer.move_vertical(false, shift),
                    "down" => tab.buffer.move_vertical(true, shift),
                    "home" => tab.buffer.move_line_edge(false, shift),
                    "end" => tab.buffer.move_line_edge(true, shift),
                    _ => {}
                }
            }
        } else if key == "enter" {
            self.edit_active("\n", cx);
        } else if key == "tab" {
            let indent = " ".repeat(self.tab_size.max(1));
            self.edit_active(&indent, cx);
        } else if !command
            && !event.keystroke.modifiers.alt
            && let Some(character) = event.keystroke.key_char.as_deref()
            && !character.is_empty()
            && character.chars().all(|ch| !ch.is_control())
        {
            self.type_character_active(character, cx);
        }
        let completion_trigger = (command && key.eq_ignore_ascii_case("space"))
            || event
                .keystroke
                .key_char
                .as_deref()
                .is_some_and(|character| {
                    character
                        .chars()
                        .any(|ch| ch.is_alphanumeric() || ch == '.' || ch == ':')
                });
        let text_changed = self
            .active_document()
            .is_some_and(|tab| tab.revision != revision_before);
        self.sync_lsp(cx, completion_trigger, text_changed);
        cx.notify();
    }

    fn click_line(
        &mut self,
        tab_index: usize,
        line: usize,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let sidebar_open = self.sidebar_open;
        if let Some(tab) = self.tabs.get_mut(tab_index) {
            let prefix_chars = tab
                .buffer
                .text()
                .line_to_char(line.min(tab.buffer.line_count().saturating_sub(1)));
            let line_text = tab.buffer.line(line).unwrap_or_default();
            let relative_x = ((event.position.x - px(320.)) / px(8.)).max(0.) as usize;
            let target = prefix_chars + relative_x.min(line_text.chars().count());
            if event.modifiers.alt {
                tab.buffer.toggle_cursor_at(target);
                self.selecting = false;
            } else {
                tab.buffer.move_cursor(target, event.modifiers.shift);
                self.selecting = true;
            }
        }
        self.hover_anchor = Some(HoverAnchor {
            line,
            local_x: f32::from(event.position.x) - editor_left_inset(sidebar_open),
        });
        if event.modifiers.control || event.modifiers.platform {
            self.go_to_definition(cx);
            return;
        }
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.request_hover(cx);
        self.request_blame(line, cx);
    }

    fn drag_line(
        &mut self,
        tab_index: usize,
        line: usize,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let mut hover = None;
        let selecting = self.selecting;
        if let Some(tab) = self.tabs.get_mut(tab_index) {
            let line_index = line.min(tab.buffer.line_count().saturating_sub(1));
            let line_text = tab.buffer.line(line_index).unwrap_or_default();
            let relative_x = ((event.position.x - px(320.)) / px(8.)).max(0.) as usize;
            let character = relative_x.min(line_text.chars().count());
            if selecting {
                let prefix_chars = tab.buffer.text().line_to_char(line_index);
                tab.buffer.move_cursor(prefix_chars + character, true);
            } else {
                let hover_column = line_text
                    .chars()
                    .take(character)
                    .map(char::len_utf16)
                    .sum::<usize>() as u32;
                hover = Some((tab.path.clone(), line_index as u32, hover_column));
            }
        }
        if let Some((path, line, character)) = hover {
            self.hover_anchor = Some(HoverAnchor {
                line: line as usize,
                local_x: f32::from(event.position.x) - editor_left_inset(self.sidebar_open),
            });
            self.schedule_hover_at(path, line, character, cx);
        }
    }

    fn end_selection(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }
}

impl RustIde {
    fn record_recent(&mut self, path: &Path) {
        self.recent.retain(|item| item != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(12);
        save_recent(&self.toolchain.root, &self.recent);
    }

    fn new_untitled_tab(&mut self, cx: &mut Context<Self>) {
        let existing = self
            .tabs
            .iter()
            .filter(|tab| {
                tab.path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("untitled"))
            })
            .count();
        let name = if existing == 0 {
            "untitled".to_owned()
        } else {
            format!("untitled-{existing}")
        };
        let path = self.root.join(&name);
        match SyntaxDocument::new(SourceLanguage::PlainText, "") {
            Ok(syntax) => {
                self.tabs.push(OpenDocument::new(
                    path,
                    EditorBuffer::new(""),
                    syntax,
                    false,
                    false,
                ));
                self.active = Some(self.tabs.len() - 1);
                self.status = format!("New file {name}");
                self.cancel_search();
                self.modal = None;
            }
            Err(error) => self.status = format!("Could not create new file: {error}"),
        }
        cx.notify();
    }

    fn toggle_split(&mut self, cx: &mut Context<Self>) {
        if self.split_view {
            self.split_view = false;
            self.split_active = false;
            self.split_tab = None;
        } else {
            let active = self.active;
            let other = self
                .tabs
                .iter()
                .enumerate()
                .find(|(index, _)| Some(*index) != active)
                .map(|(index, _)| index)
                .or(active);
            self.split_view = true;
            self.split_tab = other;
            self.split_active = false;
            self.cancel_lsp_request(LspRequestKind::Hover);
            self.cancel_lsp_request(LspRequestKind::Completion);
            self.cancel_lsp_request(LspRequestKind::InlayHints);
            self.completions.clear();
            self.quick_fixes.clear();
        }
        self.status = if self.split_view {
            "Split editor enabled".to_owned()
        } else {
            "Split editor disabled".to_owned()
        };
        cx.notify();
    }

    fn focus_pane(&mut self, right: bool, cx: &mut Context<Self>) {
        if !self.split_view || self.split_active == right {
            return;
        }
        std::mem::swap(&mut self.active, &mut self.split_tab);
        self.split_active = right;
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.cancel_lsp_request(LspRequestKind::InlayHints);
        self.completions.clear();
        self.quick_fixes.clear();
        self.rename_prompt = None;
        self.set_hover_text(None);
        self.hover_anchor = None;
        cx.notify();
    }

    fn toggle_terminal_panel(&mut self, cx: &mut Context<Self>) {
        if self.panel_open && self.panel_tab == PanelTab::Terminal && self.terminal_focused {
            self.panel_open = false;
            self.terminal_focused = false;
        } else {
            self.open_terminal(cx);
            return;
        }
        cx.notify();
    }

    fn open_terminal(&mut self, cx: &mut Context<Self>) {
        self.start_terminal(cx);
        self.panel_open = true;
        self.panel_tab = PanelTab::Terminal;
        self.terminal_focused = true;
        self.rename_prompt = None;
        self.completions.clear();
        self.quick_fixes.clear();
        cx.notify();
    }

    fn start_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal.is_some() {
            return;
        }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_owned());
        let size = portable_pty::PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = match portable_pty::native_pty_system().openpty(size) {
            Ok(pair) => pair,
            Err(error) => {
                self.status = format!("Terminal failed: {error}");
                return;
            }
        };
        let mut command = portable_pty::CommandBuilder::new(&shell);
        command.cwd(&self.root);
        let child = match pair.slave.spawn_command(command) {
            Ok(child) => child,
            Err(error) => {
                self.status = format!("Terminal failed: {error}");
                return;
            }
        };
        drop(pair.slave);
        let mut reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                self.status = format!("Terminal failed: {error}");
                return;
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                self.status = format!("Terminal failed: {error}");
                return;
            }
        };
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        let chunk = strip_ansi(&String::from_utf8_lossy(&buffer[..count]));
                        if !chunk.is_empty() && sender.send(chunk).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        self.terminal = Some(TerminalSession {
            master: pair.master,
            writer: Arc::new(std::sync::Mutex::new(writer)),
            _child: child,
            cols: 100,
            rows: 24,
        });
        cx.spawn(async move |this, cx| {
            while let Some(chunk) = receiver.recv().await {
                this.update(cx, |ide, cx| {
                    ide.terminal_output.push_str(&chunk);
                    if ide.terminal_output.len() > 60_000 {
                        let cut = ide.terminal_output.len() - 60_000;
                        let boundary = ide
                            .terminal_output
                            .char_indices()
                            .find(|(index, _)| *index >= cut)
                            .map_or(ide.terminal_output.len(), |(index, _)| index);
                        ide.terminal_output.drain(..boundary);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        self.status = "Terminal started".to_owned();
        cx.notify();
    }

    fn send_terminal_key(&mut self, event: &KeyDownEvent) {
        let key = event.keystroke.key.as_str();
        let command = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let bytes = if command {
            match key.to_ascii_lowercase().as_str() {
                "c" => vec![0x03],
                "d" => vec![0x04],
                "z" => vec![0x1a],
                "l" => vec![0x0c],
                _ => event
                    .keystroke
                    .key_char
                    .as_deref()
                    .map_or_else(Vec::new, |text| text.as_bytes().to_vec()),
            }
        } else {
            match key {
                "enter" => b"\r".to_vec(),
                "backspace" => vec![0x7f],
                "tab" => b"\t".to_vec(),
                "escape" => vec![0x1b],
                "up" => b"\x1b[A".to_vec(),
                "down" => b"\x1b[B".to_vec(),
                "right" => b"\x1b[C".to_vec(),
                "left" => b"\x1b[D".to_vec(),
                "home" => b"\x1b[H".to_vec(),
                "end" => b"\x1b[F".to_vec(),
                "delete" => b"\x1b[3~".to_vec(),
                _ => event
                    .keystroke
                    .key_char
                    .as_deref()
                    .map_or_else(Vec::new, |text| text.as_bytes().to_vec()),
            }
        };
        if bytes.is_empty() {
            return;
        }
        if let Some(terminal) = &self.terminal
            && let Ok(mut writer) = terminal.writer.lock()
        {
            let _ = writer.write_all(&bytes);
            let _ = writer.flush();
        }
    }

    fn resize_terminal(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(20);
        let rows = rows.max(4);
        let Some(terminal) = &mut self.terminal else {
            return;
        };
        if terminal.cols == cols && terminal.rows == rows {
            return;
        }
        let _ = terminal.master.resize(portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        terminal.cols = cols;
        terminal.rows = rows;
    }

    fn open_goto_symbol(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let fallback = if tab.safe_mode() {
            Vec::new()
        } else {
            let text = tab.buffer.to_string();
            tab.syntax
                .outline_symbols(&text)
                .into_iter()
                .map(|symbol| SymbolItem {
                    name: symbol.name,
                    kind: symbol.kind,
                    line: symbol.line,
                })
                .collect()
        };
        let lsp_enabled = tab.lsp_enabled();
        self.symbols = fallback;
        self.cancel_search();
        self.modal = Some(Modal::GotoSymbol);
        self.query.clear();
        self.command_index = 0;
        if lsp_enabled && let Some(sender) = self.lsp_sender.clone() {
            let (reply, response) = tokio::sync::oneshot::channel();
            let _ = sender.send(LspCommand::DocumentSymbols { path, reply });
            cx.spawn(async move |this, cx| {
                if let Ok(symbols) = response.await
                    && !symbols.is_empty()
                {
                    this.update(cx, |ide, cx| {
                        ide.symbols = symbols
                            .into_iter()
                            .map(|symbol| SymbolItem {
                                name: symbol.name,
                                kind: symbol.kind,
                                line: symbol.line,
                            })
                            .collect();
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn open_symbol_selection(&mut self, cx: &mut Context<Self>) {
        let query = self.query.to_lowercase();
        let Some(symbol) = self
            .symbols
            .iter()
            .filter(|symbol| symbol_matches(symbol, &query))
            .nth(self.command_index)
            .cloned()
        else {
            self.modal = None;
            cx.notify();
            return;
        };
        let Some(path) = self.active_document().map(|tab| tab.path.clone()) else {
            self.modal = None;
            cx.notify();
            return;
        };
        self.open_file_at(path, symbol.line + 1, cx);
    }

    fn session_data(&self) -> SessionData {
        let line_height = (self.font_size * 1.7).round().max(1.0);
        let scroll_line = ((-f32::from(self.editor_scroll.0.borrow().base_handle.offset().y))
            / line_height)
            .max(0.0) as usize;
        let split_scroll_line = ((-f32::from(self.split_scroll.0.borrow().base_handle.offset().y))
            / line_height)
            .max(0.0) as usize;
        SessionData {
            tabs: self
                .tabs
                .iter()
                .map(|tab| SessionTab {
                    path: tab.path.clone(),
                    draft: tab.buffer.is_modified().then(|| tab.buffer.to_string()),
                    cursors: tab.buffer.cursor_positions(),
                    primary_cursor: tab.buffer.cursor(),
                })
                .collect(),
            active: self.active,
            split_view: self.split_view,
            split_active: self.split_active,
            split_tab: self.split_tab,
            scroll_line,
            split_scroll_line,
        }
    }

    fn save_session_now(&self) {
        let _ = save_session_to(&session_file_path(), &self.session_data());
    }

    fn restore_session(&mut self, cx: &mut Context<Self>) {
        let Some(session) = load_session_from(&session_file_path()) else {
            return;
        };
        for saved in session.tabs {
            let language = SourceLanguage::from_path(&saved.path);
            let (disk_text, large_file_mode) = if saved.path.exists() {
                match ide_editor::inspect_file(&saved.path) {
                    Ok(ide_editor::InspectedFile::Text {
                        text,
                        large_file_mode,
                    }) => (text, large_file_mode),
                    Ok(ide_editor::InspectedFile::Binary) | Err(_) => (String::new(), false),
                }
            } else {
                (String::new(), false)
            };
            let mut buffer = EditorBuffer::new(&disk_text);
            if let Some(draft) = saved.draft
                && draft != disk_text
            {
                let chars = buffer.text().len_chars();
                buffer.replace(0..chars, &draft);
            }
            buffer.restore_cursors(&saved.cursors, saved.primary_cursor);
            let source_language = if large_file_mode {
                SourceLanguage::PlainText
            } else {
                language
            };
            let buffer_text = buffer.to_string();
            let Ok(syntax) = SyntaxDocument::new(
                source_language,
                if large_file_mode { "" } else { &buffer_text },
            ) else {
                continue;
            };
            self.tabs.push(OpenDocument::new(
                saved.path,
                buffer,
                syntax,
                false,
                large_file_mode,
            ));
        }
        self.active = session
            .active
            .filter(|index| *index < self.tabs.len())
            .or_else(|| (!self.tabs.is_empty()).then_some(0));
        self.split_view = session.split_view && self.tabs.len() > 1;
        self.split_tab = session.split_tab.filter(|index| *index < self.tabs.len());
        self.split_active = session.split_active && self.split_view;
        self.editor_scroll
            .scroll_to_item_strict(session.scroll_line, ScrollStrategy::Top);
        self.split_scroll
            .scroll_to_item_strict(session.split_scroll_line, ScrollStrategy::Top);
        let gutter_jobs = self
            .tabs
            .iter()
            .filter(|tab| !tab.binary && !tab.large_file_mode)
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect::<Vec<_>>();
        for (path, text) in gutter_jobs {
            self.request_git_gutter(path, text, cx);
        }
        if !self.tabs.is_empty() {
            self.status = format!("Restored {} tab(s)", self.tabs.len());
        }
    }

    fn open_file_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.record_recent(&path);
            self.open_file(path, cx);
        }
    }

    fn open_folder_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            self.open_folder(folder, cx);
        }
    }

    fn open_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.root = folder.clone();
        self.collapsed.clear();
        self.record_recent(&folder);
        self.refresh_workspace_entries(cx);
        self.start_lsp_actor(self.toolchain.rust_analyzer_path(), cx);
        self.status = format!("Workspace: {}", folder.display());
        cx.notify();
    }

    fn save_active_as(&mut self, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(|tab| tab.binary) {
            self.status = self.i18n.t("binary.preview_unavailable").to_owned();
            return;
        }
        let Some(tab) = self.active_document() else {
            return;
        };
        let name = tab
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("untitled")
            .to_owned();
        if let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() {
            if let Some(tab) = self.active_document_mut() {
                tab.path = path.clone();
            }
            self.record_recent(&path);
            self.save_active(cx);
        }
    }

    fn save_all_documents(&mut self, cx: &mut Context<Self>) {
        let pending = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.buffer.is_modified() && !tab.binary)
            .map(|(index, tab)| {
                (
                    index,
                    tab.path.clone(),
                    tab.buffer.text().clone(),
                    tab.revision,
                )
            })
            .collect::<Vec<_>>();
        if pending.is_empty() {
            self.status = "Saved 0 file(s)".to_owned();
            cx.notify();
            return;
        }
        let task = cx.background_spawn(async move {
            let mut results = Vec::new();
            for (index, path, rope, revision) in pending {
                let content = rope.to_string();
                let result = ide_editor::write_file_atomic(&path, &content);
                results.push((index, path, revision, result));
            }
            results
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |ide, cx| {
                let mut saved = 0usize;
                let mut first_error = None;
                for (index, path, revision, result) in results {
                    match result {
                        Ok(()) => {
                            if let Some(tab) = ide.tabs.get_mut(index)
                                && tab.path == path
                                && tab.revision == revision
                            {
                                tab.buffer.mark_saved();
                                saved += 1;
                            }
                        }
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    }
                }
                ide.status = match first_error {
                    Some(error) => format!("Save failed: {error}"),
                    None => format!("Saved {saved} file(s)"),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn release_document_state(&mut self, path: &Path) {
        self.line_cache.borrow_mut().clear();
        if let Some(sender) = &self.lsp_sender {
            let _ = sender.send(LspCommand::Close {
                path: path.to_path_buf(),
            });
        }
        self.lsp_diagnostics
            .retain(|(diagnostic_path, _)| diagnostic_path != path);
        self.inlay_hints.retain(|(hint_path, _)| hint_path != path);
        self.dependencies
            .retain(|dependency| dependency.path != path);
        if self
            .last_inlay_window
            .as_ref()
            .is_some_and(|window| window.path == path)
        {
            self.last_inlay_window = None;
        }
        if self
            .pending_inlay_window
            .as_ref()
            .is_some_and(|window| window.path == path)
        {
            self.pending_inlay_window = None;
        }
        if self
            .last_hover_position
            .as_ref()
            .is_some_and(|(hover_path, _, _)| hover_path == path)
        {
            self.last_hover_position = None;
            self.set_hover_text(None);
            self.hover_anchor = None;
        }
        if self
            .pending_line
            .as_ref()
            .is_some_and(|(pending_path, _)| pending_path == path)
        {
            self.pending_line = None;
        }
        if self
            .line_blame
            .as_ref()
            .is_some_and(|(blame_path, _, _)| blame_path == path)
        {
            self.line_blame = None;
        }
        if self.active_document().is_none_or(|tab| tab.path != path) {
            self.quick_fixes.clear();
            self.completions.clear();
            self.path_completions.clear();
        }
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.cancel_lsp_request(LspRequestKind::InlayHints);
        self.inlay_generation = self.inlay_generation.wrapping_add(1);
        self.hover_generation = self.hover_generation.wrapping_add(1);
    }

    fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let path = self.tabs.remove(index).path;
        self.release_document_state(&path);
        self.git_gutter.remove(&path);
        self.active = match self.active {
            None => None,
            Some(_) if self.tabs.is_empty() => None,
            Some(active) if active > index => Some(active - 1),
            Some(active) if active == index => Some(index.min(self.tabs.len().saturating_sub(1))),
            Some(active) => Some(active),
        };
        self.split_tab = match self.split_tab {
            Some(tab) if tab > index => Some(tab - 1),
            Some(tab) if tab == index => self
                .tabs
                .iter()
                .enumerate()
                .find(|(candidate, _)| Some(*candidate) != self.active)
                .map(|(candidate, _)| candidate)
                .or(self.active),
            other => other,
        };
        if self.tabs.is_empty() {
            self.active = None;
            self.split_tab = None;
            self.split_view = false;
            self.split_active = false;
        } else if self.split_view && self.split_tab.is_none() {
            self.split_tab = self.active;
        }
        cx.notify();
    }

    fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.active
            && index < self.tabs.len()
        {
            self.close_tab(index, cx);
        }
    }

    fn close_all_tabs(&mut self, cx: &mut Context<Self>) {
        let paths = self.tabs.drain(..).map(|tab| tab.path).collect::<Vec<_>>();
        for path in &paths {
            self.release_document_state(path);
        }
        self.active = None;
        self.split_tab = None;
        self.split_view = false;
        self.split_active = false;
        self.git_gutter.clear();
        self.set_hover_text(None);
        self.hover_anchor = None;
        cx.notify();
    }

    fn revert_active_tab(&mut self, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(|tab| tab.binary) {
            return;
        }
        let Some(path) = self.active_document().map(|tab| tab.path.clone()) else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        if let Some(index) = self.active {
            let (old_rope, change) = {
                let Some(tab) = self.tabs.get_mut(index) else {
                    return;
                };
                let old_rope = tab.buffer.text().clone();
                let chars = tab.buffer.text().len_chars();
                let change = tab.buffer.replace(0..chars, &text);
                (old_rope, change)
            };
            self.finish_tab_edit(index, &old_rope, &change, cx);
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.buffer.mark_saved();
            }
            self.status = "Reverted file".to_owned();
        }
        cx.notify();
    }

    fn toggle_comment(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        if self.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer
                .toggle_line_comment()
                .map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.commit_edit(index, &old_rope, &change, cx);
        }
        cx.notify();
    }

    fn duplicate_line_active(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        if self.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer
                .duplicate_line_or_selection()
                .map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.commit_edit(index, &old_rope, &change, cx);
        }
        cx.notify();
    }

    fn move_lines_active(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(index) = self.active else {
            return;
        };
        if self.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer.move_lines(up).map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.commit_edit(index, &old_rope, &change, cx);
        }
        cx.notify();
    }

    fn toggle_fold(&mut self, tab_index: usize, line: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(tab_index) else {
            return;
        };
        tab.ensure_fold_ranges();
        if !tab
            .fold_ranges
            .iter()
            .any(|range| range.start_line == line && range.end_line > range.start_line)
        {
            return;
        }
        if !tab.folded_lines.remove(&line) {
            tab.folded_lines.insert(line);
        }
        cx.notify();
    }

    fn minimap_navigate_in(
        &mut self,
        tab_index: usize,
        pane_right: bool,
        line: usize,
        cx: &mut Context<Self>,
    ) {
        if self.split_view {
            self.focus_pane(pane_right, cx);
        }
        let visible_index = {
            let Some(tab) = self.tabs.get_mut(tab_index) else {
                return;
            };
            tab.ensure_fold_ranges();
            let line_count = tab.buffer.line_count();
            if line_count == 0 {
                return;
            }
            let target = line.min(line_count - 1);
            let hidden = hidden_line_ranges(&tab.fold_ranges, &tab.folded_lines);
            let visible_index = actual_to_visible_line(target, &hidden);
            let actual_target = visible_to_actual_line(visible_index, &hidden).min(line_count - 1);
            let position = tab.buffer.text().line_to_char(actual_target);
            tab.buffer.move_cursor(position, false);
            visible_index
        };
        let scroll = if pane_right {
            &self.split_scroll
        } else {
            &self.editor_scroll
        };
        scroll.scroll_to_item_strict(visible_index, ScrollStrategy::Top);
        cx.notify();
    }

    fn find_next_occurrence(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let query = self.query.clone();
        if query.is_empty() {
            return;
        }
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        let text = tab.buffer.to_string();
        let cursor = tab.buffer.cursor();
        let byte_cursor = char_to_byte(&text, cursor.min(text.chars().count()));
        let found = if backwards {
            text[..byte_cursor].rfind(&query)
        } else {
            text[byte_cursor.saturating_add(1).min(text.len())..]
                .find(&query)
                .map(|index| index + byte_cursor.saturating_add(1).min(text.len()))
        };
        if let Some(byte) = found {
            let start_char = text[..byte].chars().count();
            tab.buffer.move_cursor(start_char, false);
            tab.buffer
                .move_cursor(start_char + query.chars().count(), true);
            let line = byte_offset_position(&text, byte).line as usize + 1;
            self.status = format!("Match at line {line}");
        } else {
            self.status = format!("No match for {query}");
        }
        cx.notify();
    }

    fn goto_line_selection(&mut self, cx: &mut Context<Self>) {
        let line = self.query.trim().parse::<usize>().ok();
        if let Some(tab) = self.active_document_mut() {
            let target = line.unwrap_or(1).saturating_sub(1);
            let target = target.min(tab.buffer.line_count().saturating_sub(1));
            let position = tab.buffer.text().line_to_char(target);
            tab.buffer.move_cursor(position, false);
        }
        self.cancel_search();
        self.modal = None;
        cx.notify();
    }

    fn jump_to_matching_bracket(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        let text = tab.buffer.to_string();
        let chars = text.chars().collect::<Vec<_>>();
        let cursor = tab.buffer.cursor().min(chars.len());
        let pairs = [('(', ')'), ('[', ']'), ('{', '}')];
        let mut found = None;
        for (index, character) in chars.iter().enumerate().skip(cursor) {
            if pairs
                .iter()
                .any(|(open, close)| character == open || character == close)
            {
                found = Some(index);
                break;
            }
        }
        if let Some(index) = found {
            let character = chars[index];
            for (open, close) in pairs {
                if character == open {
                    let mut depth = 0i32;
                    for (step, current) in chars.iter().enumerate().skip(index) {
                        if *current == open {
                            depth += 1;
                        } else if *current == close {
                            depth -= 1;
                            if depth == 0 {
                                tab.buffer.move_cursor(step, false);
                                self.status = "Matched bracket".to_owned();
                                cx.notify();
                                return;
                            }
                        }
                    }
                } else if character == close {
                    let mut depth = 0i32;
                    for (step, current) in chars.iter().enumerate().take(index + 1).rev() {
                        if *current == close {
                            depth += 1;
                        } else if *current == open {
                            depth -= 1;
                            if depth == 0 {
                                tab.buffer.move_cursor(step, false);
                                self.status = "Matched bracket".to_owned();
                                cx.notify();
                                return;
                            }
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    fn persist_preferences(&self) {
        let settings = Preferences {
            font_size: self.font_size,
            format_on_save: self.format_on_save,
            inlay_hints: self.inlay_hints_enabled,
            save_all_on_build: self.save_all_on_build,
            language: self.i18n.language(),
        };
        if let Ok(text) = serde_json::to_string_pretty(&settings) {
            let _ = std::fs::write(self.toolchain.root.join("settings.json"), text);
        }
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        let path = self.toolchain.root.join("settings.json");
        if !path.exists() {
            self.persist_preferences();
        }
        self.cancel_search();
        self.modal = None;
        self.open_file(path, cx);
    }

    fn config_snapshot(&self) -> Config {
        Config {
            font_family: self.font_family.clone(),
            font_size: self.font_size,
            tab_size: self.tab_size,
            language: self.i18n.language(),
            theme: self.theme.clone(),
            format_on_save: self.format_on_save,
            show_minimap: self.minimap_open,
            word_wrap: self.word_wrap,
        }
    }

    fn write_config(&mut self) {
        let path = config_file_path();
        if save_config_to(&path, &self.config_snapshot()).is_ok() {
            self.config_modified = config_file_mtime(&path);
        }
    }

    fn apply_config(&mut self, config: Config, cx: &mut Context<Self>) {
        self.font_family = if config.font_family.trim().is_empty() {
            DEFAULT_FONT_FAMILY.to_owned()
        } else {
            config.font_family
        };
        self.font_size = config.font_size.clamp(9.0, 32.0);
        self.tab_size = config.tab_size.clamp(1, 16);
        self.theme = config.theme;
        self.format_on_save = config.format_on_save;
        self.minimap_open = config.show_minimap;
        if !self.active_safe_mode() {
            self.word_wrap = config.word_wrap;
        }
        self.i18n.set_language(config.language);
        self.refresh_hover_translation();
        self.last_inlay_window = None;
        self.pending_inlay_window = None;
        self.inlay_generation = self.inlay_generation.wrapping_add(1);
        self.line_cache.borrow_mut().clear();
        self.config_modified = config_file_mtime(&config_file_path());
        self.status = self.i18n.t("config.reloaded").to_owned();
        cx.notify();
    }

    fn open_config(&mut self, cx: &mut Context<Self>) {
        let path = config_file_path();
        load_or_create_config(&path);
        self.open_file(path, cx);
    }

    fn watch_config(&mut self, cx: &mut Context<Self>) {
        let path = config_file_path();
        let mut last = self.config_modified;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(600))
                    .await;
                let current = config_file_mtime(&path);
                if current.is_some() && current != last {
                    let config = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|text| toml::from_str::<Config>(&text).ok());
                    last = current;
                    if let Some(config) = config {
                        let updated = this
                            .update(cx, |ide, cx| {
                                ide.config_modified = current;
                                ide.apply_config(config, cx);
                            })
                            .is_ok();
                        if !updated {
                            break;
                        }
                    }
                }
            }
        })
        .detach();
    }

    fn change_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.font_size = (self.font_size + delta).clamp(9.0, 32.0);
        self.persist_preferences();
        self.write_config();
        self.status = format!("Font size {:.0}px", self.font_size);
        cx.notify();
    }

    fn show_toolchain_status(&mut self, cx: &mut Context<Self>) {
        let available = self.i18n.t("toolchain.available").to_owned();
        let not_installed = self.i18n.t("toolchain.not_installed").to_owned();
        let installed = self.i18n.t("toolchain.installed").to_owned();
        let unavailable = self.i18n.t("toolchain.unavailable").to_owned();
        let analyzer = self.toolchain.rust_analyzer_path();
        let analyzer_line = if analyzer.is_file() {
            command_version(&analyzer, &["--version"]).unwrap_or(available)
        } else {
            not_installed.clone()
        };
        let adapter = self
            .toolchain
            .bin
            .join("codelldb")
            .join("adapter")
            .join(if cfg!(windows) {
                "codelldb.exe"
            } else {
                "codelldb"
            });
        let lldb_line = if adapter.is_file() {
            installed
        } else {
            not_installed
        };
        let cargo_line =
            command_version(Path::new("cargo"), &["--version"]).unwrap_or(unavailable.clone());
        let rustc_line = command_version(Path::new("rustc"), &["--version"]).unwrap_or(unavailable);
        let data_dir_label = self.i18n.t("toolchain.data_dir").to_owned();
        self.modal_lines = vec![
            format!("rust-analyzer: {analyzer_line}"),
            format!("CodeLLDB: {lldb_line}"),
            format!("cargo: {cargo_line}"),
            format!("rustc: {rustc_line}"),
            format!("{data_dir_label}: {}", self.toolchain.root.display()),
        ];
        self.modal = Some(Modal::Status);
        self.query.clear();
        cx.notify();
    }

    fn show_keyboard_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.modal_lines = KEYBOARD_SHORTCUTS
            .iter()
            .map(|(keys, action)| format!("{keys:<20} {}", self.i18n.t(action)))
            .collect();
        self.modal = Some(Modal::Shortcuts);
        self.query.clear();
        cx.notify();
    }

    fn show_about(&mut self, cx: &mut Context<Self>) {
        self.modal_lines = vec![
            format!("RSTX (Rust Text) {}", env!("CARGO_PKG_VERSION")),
            self.i18n.t("about.line1").to_owned(),
            self.i18n.t("about.line2").to_owned(),
            self.i18n.t("about.line3").to_owned(),
            self.i18n.t("about.line4").to_owned(),
        ];
        self.modal = Some(Modal::About);
        self.query.clear();
        cx.notify();
    }

    fn run_menu_action(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.open_submenu = None;
        let action_id = match action {
            MenuAction::Named(name) => {
                if name == "file.open_recent.clear" {
                    self.recent.clear();
                    save_recent(&self.toolchain.root, &self.recent);
                    self.status = "Recent items cleared".to_owned();
                    cx.notify();
                    return;
                }
                name
            }
            MenuAction::OpenRecent(index) => {
                if let Some(path) = self.recent.get(index).cloned() {
                    if path.is_dir() {
                        self.open_folder(path, cx);
                    } else {
                        self.open_file(path, cx);
                    }
                }
                return;
            }
        };
        match action_id {
            "file.new" => self.new_untitled_tab(cx),
            "file.open" => self.open_file_dialog(cx),
            "file.open_folder" => self.open_folder_dialog(cx),
            "file.save" => self.save_active(cx),
            "file.save_as" => self.save_active_as(cx),
            "file.save_all" => self.save_all_documents(cx),
            "file.close" => self.close_active_tab(cx),
            "file.close_all" => self.close_all_tabs(cx),
            "file.revert" => self.revert_active_tab(cx),
            "file.quit" => {
                self.save_session_now();
                cx.quit();
            }
            "edit.undo" | "edit.redo" => {
                let redo = action_id == "edit.redo";
                self.undo_redo_active(redo, cx);
                cx.notify();
            }
            "edit.cut" => {
                if let Some(text) = self
                    .active_document()
                    .and_then(|tab| tab.buffer.selected_text())
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.edit_active("", cx);
                }
                cx.notify();
            }
            "edit.copy" => {
                if let Some(text) = self
                    .active_document()
                    .and_then(|tab| tab.buffer.selected_text())
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
                cx.notify();
            }
            "edit.paste" => {
                if let Some(text) = cx
                    .read_from_clipboard()
                    .and_then(|clipboard| clipboard.text())
                {
                    self.edit_active(&text, cx);
                }
                cx.notify();
            }
            "edit.toggle_comment" => self.toggle_comment(cx),
            "edit.duplicate_line" => self.duplicate_line_active(cx),
            "edit.move_line_up" => self.move_lines_active(true, cx),
            "edit.move_line_down" => self.move_lines_active(false, cx),
            "edit.format" => self.run_cargo(CargoAction::Fmt, cx),
            "edit.quick_fix" => self.request_quick_fixes(cx),
            "edit.rename" => self.request_rename(cx),
            "edit.completions" => {
                self.sync_lsp(cx, true, false);
                cx.notify();
            }
            "selection.all" => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.move_cursor(tab.buffer.text().len_chars(), false);
                    tab.buffer.move_cursor(0, true);
                }
                cx.notify();
            }
            "selection.line" => {
                if let Some(tab) = self.active_document_mut() {
                    let cursor = tab.buffer.cursor();
                    let rope = tab.buffer.text().clone();
                    let line = rope.char_to_line(cursor.min(rope.len_chars()));
                    let start = rope.line_to_char(line);
                    let end = rope.line_to_char((line + 1).min(rope.len_lines().saturating_sub(1)));
                    tab.buffer.move_cursor(start, false);
                    tab.buffer.move_cursor(end, true);
                }
                cx.notify();
            }
            "selection.word" => {
                if let Some(tab) = self.active_document_mut() {
                    let text = tab.buffer.to_string();
                    let chars = text.chars().collect::<Vec<_>>();
                    let cursor = tab.buffer.cursor().min(chars.len());
                    let is_word = |character: char| character.is_alphanumeric() || character == '_';
                    let mut start = cursor;
                    while start > 0 && is_word(chars[start - 1]) {
                        start -= 1;
                    }
                    let mut end = cursor;
                    while end < chars.len() && is_word(chars[end]) {
                        end += 1;
                    }
                    tab.buffer.move_cursor(start, false);
                    tab.buffer.move_cursor(end, true);
                }
                cx.notify();
            }
            "selection.single" => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.collapse_cursors();
                }
                cx.notify();
            }
            "find.open" => {
                self.cancel_search();
                self.modal = Some(Modal::Find);
                self.query.clear();
                cx.notify();
            }
            "find.next" => self.find_next_occurrence(false, cx),
            "find.prev" => self.find_next_occurrence(true, cx),
            "find.replace" => {
                self.cancel_search();
                self.modal = Some(Modal::Replace);
                self.query.clear();
                cx.notify();
            }
            "find.in_files" => {
                self.choose_modal(Modal::Search);
                cx.notify();
            }
            "view.sidebar" => {
                self.sidebar_open = !self.sidebar_open;
                cx.notify();
            }
            "view.minimap" => {
                self.minimap_open = !self.minimap_open;
                self.write_config();
                cx.notify();
            }
            "view.split" => self.toggle_split(cx),
            "view.terminal" => self.toggle_terminal_panel(cx),
            "view.status_bar" => {
                self.status_bar_open = !self.status_bar_open;
                cx.notify();
            }
            "view.panel" => {
                self.panel_open = !self.panel_open;
                cx.notify();
            }
            "view.word_wrap" => {
                if !self.active_safe_mode() {
                    self.word_wrap = !self.word_wrap;
                    self.write_config();
                }
                cx.notify();
            }
            "view.fullscreen" => {
                window.toggle_fullscreen();
                cx.notify();
            }
            "goto.anything" => {
                self.choose_modal(Modal::QuickOpen);
                cx.notify();
            }
            "goto.definition" => self.go_to_definition(cx),
            "goto.reference" => self.go_to_reference(cx),
            "goto.line" => {
                self.modal = Some(Modal::GotoLine);
                self.query.clear();
                cx.notify();
            }
            "goto.bracket" => self.jump_to_matching_bracket(cx),
            "goto.symbol" => self.open_goto_symbol(cx),
            "tools.palette" => {
                self.choose_modal(Modal::Commands);
                cx.notify();
            }
            "cargo.run" => self.run_cargo(CargoAction::Run, cx),
            "cargo.check" => self.run_cargo(CargoAction::Check, cx),
            "cargo.test" => self.run_cargo(CargoAction::Test, cx),
            "cargo.clippy" => self.run_cargo(CargoAction::Clippy, cx),
            "debug.start" => self.start_debug(cx),
            "tools.save_all_on_build" => {
                self.save_all_on_build = !self.save_all_on_build;
                self.persist_preferences();
                cx.notify();
            }
            "project.switch" => self.open_folder_dialog(cx),
            "project.refresh" => self.refresh_workspace_entries(cx),
            "prefs.settings" => self.open_settings(cx),
            "prefs.config" => self.open_config(cx),
            "prefs.font_larger" => self.change_font_size(1.0, cx),
            "prefs.font_smaller" => self.change_font_size(-1.0, cx),
            "prefs.font_reset" => {
                self.font_size = 13.0;
                self.persist_preferences();
                self.write_config();
                cx.notify();
            }
            "prefs.format_on_save" => {
                self.format_on_save = !self.format_on_save;
                self.persist_preferences();
                self.write_config();
                cx.notify();
            }
            "prefs.inlay_hints" => {
                self.inlay_hints_enabled = !self.inlay_hints_enabled;
                self.last_inlay_window = None;
                self.pending_inlay_window = None;
                self.inlay_generation = self.inlay_generation.wrapping_add(1);
                self.persist_preferences();
                cx.notify();
            }
            "prefs.language.es" => {
                self.i18n.set_language(Language::Es);
                self.refresh_hover_translation();
                self.persist_preferences();
                self.write_config();
                cx.notify();
            }
            "prefs.language.en" => {
                self.i18n.set_language(Language::En);
                self.refresh_hover_translation();
                self.persist_preferences();
                self.write_config();
                cx.notify();
            }
            "help.status" => self.show_toolchain_status(cx),
            "help.shortcuts" => self.show_keyboard_shortcuts(cx),
            "help.about" => self.show_about(cx),
            _ => {}
        }
    }
}

const KEYBOARD_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+N", "shortcut.new_file"),
    ("Ctrl+O", "shortcut.open_file"),
    ("Ctrl+S", "shortcut.save"),
    ("Ctrl+Shift+S", "shortcut.save_as"),
    ("Ctrl+W", "shortcut.close_file"),
    ("Ctrl+Q", "shortcut.quit"),
    ("Ctrl+Z", "shortcut.undo"),
    ("Ctrl+Y", "shortcut.redo"),
    ("Ctrl+X", "shortcut.cut"),
    ("Ctrl+C", "shortcut.copy"),
    ("Ctrl+V", "shortcut.paste"),
    ("Ctrl+/", "shortcut.toggle_comment"),
    ("Ctrl+Shift+I", "shortcut.format_document"),
    ("Ctrl+Space", "shortcut.show_completions"),
    ("Ctrl+A", "shortcut.select_all"),
    ("Ctrl+L", "shortcut.expand_line"),
    ("Ctrl+D", "shortcut.expand_word"),
    ("Esc", "shortcut.single_selection"),
    ("Ctrl+F", "shortcut.find"),
    ("F3", "shortcut.find_next"),
    ("Shift+F3", "shortcut.find_previous"),
    ("Ctrl+H", "shortcut.replace"),
    ("Ctrl+Shift+F", "shortcut.find_in_files"),
    ("Ctrl+B", "shortcut.toggle_sidebar"),
    ("Ctrl+J", "shortcut.toggle_panel"),
    ("F11", "shortcut.full_screen"),
    ("Ctrl+P", "shortcut.goto_anything"),
    ("F12", "shortcut.goto_definition"),
    ("Shift+F12", "shortcut.goto_reference"),
    ("Ctrl+G", "shortcut.goto_line"),
    ("Ctrl+M", "shortcut.matching_bracket"),
    ("Ctrl+Shift+P", "shortcut.command_palette"),
    ("Ctrl+R", "shortcut.goto_symbol"),
    ("Ctrl+\\", "shortcut.split_view"),
    ("Ctrl+`", "shortcut.terminal"),
    ("Ctrl+.", "shortcut.quick_fix"),
    ("F2", "shortcut.rename"),
    ("Ctrl+Shift+D", "shortcut.duplicate_line"),
    ("Alt+Up", "shortcut.move_line_up"),
    ("Alt+Down", "shortcut.move_line_down"),
    ("Ctrl+Alt+P", "shortcut.switch_project"),
    ("Ctrl+=", "shortcut.increase_font"),
    ("Ctrl+-", "shortcut.decrease_font"),
    ("Ctrl+0", "shortcut.reset_font"),
];

fn command_version(program: &Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

impl Drop for RustIde {
    fn drop(&mut self) {
        self.save_session_now();
    }
}

impl Render for RustIde {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ide_theme::one_dark_pro();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ide, _, _, cx| {
                    if ide.open_menu.is_some() {
                        ide.open_menu = None;
                        ide.open_submenu = None;
                        cx.notify();
                    }
                }),
            )
            .child(main_area(self, window, cx))
            .child(completion_popup(self, cx))
            .child(path_completion_popup(self, cx))
            .child(quick_fixes_popup(self, cx))
            .child(rename_popup(self, cx))
            .child(menu_overlay(self, cx))
    }
}

fn completion_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    if ide.completions.is_empty() {
        return div().into_any_element();
    }
    let mut popup = div()
        .absolute()
        .top(px(ide.completion_anchor.1))
        .left(px(ide.completion_anchor.0))
        .w(px(340.))
        .max_h(px(260.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(0x21252b))
        .border_1()
        .border_color(rgb(0x3e4451))
        .shadow_lg();
    for (index, item) in ide.completions.iter().take(12).enumerate() {
        let completion = item.clone();
        popup = popup.child(
            div()
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.))
                .bg(if index == ide.completion_index {
                    rgb(0x2c313c)
                } else {
                    rgb(0x21252b)
                })
                .text_color(rgb(0xd7dae0))
                .child(
                    div()
                        .w(px(42.))
                        .text_color(rgb(0x61afef))
                        .child(item.kind.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(item.label.clone()),
                )
                .child(
                    div()
                        .max_w(px(130.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(rgb(0x7f8793))
                        .child(item.detail.clone()),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.accept_completion(&completion.insert_text, &completion.tabstops, cx);
                        ide.completions.clear();
                        cx.notify();
                    }),
                ),
        );
    }
    popup.into_any_element()
}

fn path_completion_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    if ide.path_completions.is_empty() {
        return div().into_any_element();
    }
    let mut popup = div()
        .absolute()
        .top(px(90.))
        .left(px(310.))
        .w(px(360.))
        .max_h(px(220.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(0x1e2228))
        .border_1()
        .border_color(rgb(0x56b6c2));
    for path in ide.path_completions.iter().take(12) {
        let choice = path.clone();
        popup = popup.child(
            div()
                .px_2()
                .py_1()
                .text_sm()
                .child(path.clone())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.accept_path_completion(&choice, cx);
                        cx.notify();
                    }),
                ),
        );
    }
    popup.into_any_element()
}

fn quick_fixes_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    if ide.quick_fixes.is_empty() {
        return div().into_any_element();
    }
    let mut popup = div()
        .absolute()
        .top(px(ide.quick_fixes_anchor.1))
        .left(px(ide.quick_fixes_anchor.0))
        .w(px(460.))
        .max_h(px(280.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(0x1e2228))
        .border_1()
        .border_color(rgb(0xe5c07b))
        .shadow_lg()
        .child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(rgb(0xe5c07b))
                .child(ide.i18n.t("quick_fixes.title").to_owned()),
        );
    for (index, fix) in ide.quick_fixes.iter().enumerate() {
        let title = fix.title.clone();
        popup = popup.child(
            div()
                .px_3()
                .py_1()
                .text_sm()
                .hover(|style| style.bg(rgb(0x2c313a)))
                .child(title)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| ide.apply_quick_fix(index, cx)),
                ),
        );
    }
    popup.into_any_element()
}

fn rename_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let Some(prompt) = ide.rename_prompt.clone() else {
        return div().into_any_element();
    };
    let _ = cx;
    div()
        .absolute()
        .top(px(prompt.anchor.1))
        .left(px(prompt.anchor.0))
        .w(px(320.))
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .bg(rgb(0x21252b))
        .border_1()
        .border_color(rgb(0x61afef))
        .shadow_lg()
        .child(
            div()
                .text_xs()
                .text_color(rgb(0x7f8793))
                .child(ide.i18n.t("rename.title").to_owned()),
        )
        .child(
            div()
                .px_1()
                .py_1()
                .bg(rgb(0x1e2228))
                .border_1()
                .border_color(rgb(0x3e4451))
                .text_sm()
                .text_color(rgb(0xd7dae0))
                .child(format!("{}▏", prompt.text)),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(0x636d83))
                .child(ide.i18n.t("rename.hint").to_owned()),
        )
        .into_any_element()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HoverBlock {
    Code { language: String, code: String },
    Rule,
    Paragraph(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HoverInline {
    Text(String),
    Code(String),
    Link(String),
}

fn parse_hover_markdown(source: &str) -> Vec<HoverBlock> {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    let mut paragraph = Vec::new();
    let mut code_language = String::new();
    let mut code_lines = Vec::new();
    let mut in_code = false;
    for line in normalized.lines() {
        let trimmed = line.trim();
        if in_code {
            if trimmed.starts_with("```") {
                blocks.push(HoverBlock::Code {
                    language: std::mem::take(&mut code_language),
                    code: code_lines.join("\n"),
                });
                code_lines.clear();
                in_code = false;
            } else {
                code_lines.push(line.to_owned());
            }
            continue;
        }
        if trimmed.starts_with("```") {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            in_code = true;
            code_language = trimmed
                .trim_start_matches('`')
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned();
            continue;
        }
        if is_hover_separator(trimmed) {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            blocks.push(HoverBlock::Rule);
            continue;
        }
        if trimmed.is_empty() {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            continue;
        }
        paragraph.push(trimmed.to_owned());
    }
    if in_code {
        blocks.push(HoverBlock::Code {
            language: code_language,
            code: code_lines.join("\n"),
        });
    }
    flush_hover_paragraph(&mut paragraph, &mut blocks);
    blocks
}

fn flush_hover_paragraph(paragraph: &mut Vec<String>, blocks: &mut Vec<HoverBlock>) {
    if !paragraph.is_empty() {
        blocks.push(HoverBlock::Paragraph(paragraph.join(" ")));
        paragraph.clear();
    }
}

fn is_hover_separator(line: &str) -> bool {
    line.len() >= 3
        && (line.chars().all(|character| character == '-')
            || line.chars().all(|character| character == '*')
            || line.chars().all(|character| character == '_'))
}

fn parse_hover_inline(text: &str) -> Vec<HoverInline> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut index = 0usize;
    while index < text.len() {
        let rest = &text[index..];
        if rest.starts_with('\\')
            && let Some(character) = rest[1..].chars().next()
        {
            plain.push(character);
            index += 1 + character.len_utf8();
            continue;
        }
        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|byte| *byte == b'`').count();
            let closing = "`".repeat(ticks);
            let after = &rest[ticks..];
            if let Some(end) = after.find(&closing) {
                let code = &after[..end];
                push_hover_plain(&mut spans, &mut plain);
                if !code.is_empty() {
                    spans.push(HoverInline::Code(code.trim().to_owned()));
                }
                index += ticks + end + ticks;
                continue;
            }
        }
        if rest.starts_with('[')
            && let Some((label, consumed)) = parse_hover_link(rest)
        {
            push_hover_plain(&mut spans, &mut plain);
            if !label.is_empty() {
                spans.push(HoverInline::Link(label.to_owned()));
            }
            index += consumed;
            continue;
        }
        let Some(character) = rest.chars().next() else {
            break;
        };
        plain.push(character);
        index += character.len_utf8();
    }
    push_hover_plain(&mut spans, &mut plain);
    spans
}

fn push_hover_plain(spans: &mut Vec<HoverInline>, plain: &mut String) {
    if !plain.is_empty() {
        spans.push(HoverInline::Text(std::mem::take(plain)));
    }
}

fn parse_hover_link(source: &str) -> Option<(&str, usize)> {
    let label_end = source.find("](")?;
    let label = &source[1..label_end];
    if label.is_empty() || label.contains('\n') {
        return None;
    }
    let url_start = label_end + 2;
    let url_end = source[url_start..].find(')')? + url_start;
    if source[url_start..url_end].trim().is_empty() {
        return None;
    }
    Some((label, url_end + 1))
}

fn split_hover_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    for character in text.chars() {
        if character == '\n' || character == '\r' {
            if in_word {
                tokens.push(std::mem::take(&mut current));
                in_word = false;
            } else {
                current.push(' ');
            }
            continue;
        }
        current.push(character);
        if character.is_whitespace() {
            if in_word {
                tokens.push(std::mem::take(&mut current));
                in_word = false;
            }
        } else {
            in_word = true;
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn hover_paragraph(paragraph: &str) -> gpui::AnyElement {
    let mut row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .text_size(px(12.5))
        .line_height(px(18.))
        .text_color(rgb(0xabb2bf));
    for inline in parse_hover_inline(paragraph) {
        match inline {
            HoverInline::Text(text) => {
                for token in split_hover_tokens(&text) {
                    row = row.child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(rgb(0xabb2bf))
                            .child(token),
                    );
                }
            }
            HoverInline::Link(label) => {
                for token in split_hover_tokens(&label) {
                    row = row.child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(rgb(0x61afef))
                            .child(token),
                    );
                }
            }
            HoverInline::Code(code) => {
                row = row.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .px(px(4.))
                        .rounded(px(3.))
                        .bg(rgb(0x2c313a))
                        .font_family("DejaVu Sans Mono")
                        .text_size(px(11.5))
                        .text_color(rgb(0xd7dae0))
                        .child(code),
                );
            }
        }
    }
    row.into_any_element()
}

fn hover_code_line(
    line: &str,
    line_start: usize,
    line_end: usize,
    spans: &[SyntaxSpan],
    theme: ide_theme::Theme,
) -> impl IntoElement {
    let mut row = div()
        .flex()
        .flex_none()
        .items_center()
        .whitespace_nowrap()
        .min_h(px(18.))
        .font_family("DejaVu Sans Mono")
        .text_size(px(12.))
        .line_height(px(18.));
    if line.is_empty() {
        return row.child(div().child(" "));
    }
    let first_span = spans.partition_point(|span| span.range.end <= line_start);
    let relevant = spans[first_span..]
        .iter()
        .take_while(|span| span.range.start < line_end)
        .collect::<Vec<_>>();
    let mut boundaries = relevant
        .iter()
        .flat_map(|span| {
            [
                span.range.start.max(line_start),
                span.range.end.min(line_end),
            ]
        })
        .collect::<Vec<_>>();
    boundaries.extend([line_start, line_end]);
    boundaries.sort_unstable();
    boundaries.dedup();
    for pair in boundaries.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }
        let segment = line
            .get(start - line_start..end - line_start)
            .unwrap_or_default();
        let kind = relevant
            .iter()
            .find(|span| span.range.start <= start && span.range.end >= end)
            .map_or(TokenKind::Plain, |span| span.kind);
        let color = token_color(kind, theme);
        row = row.child(div().text_color(rgb(color)).child(segment.to_owned()));
    }
    row
}

fn hover_code_block(
    index: usize,
    language: &str,
    code: &str,
    theme: ide_theme::Theme,
) -> gpui::AnyElement {
    let source_language = match language.to_ascii_lowercase().as_str() {
        "toml" => SourceLanguage::Toml,
        "" | "rust" | "rs" => SourceLanguage::Rust,
        _ => SourceLanguage::PlainText,
    };
    let spans = SyntaxDocument::new(source_language, code)
        .map(|syntax| syntax.spans(code))
        .unwrap_or_default();
    let mut block = div()
        .id(("hover-code", index))
        .min_w(px(0.))
        .flex()
        .flex_col()
        .px(px(8.))
        .py(px(6.))
        .rounded(px(4.))
        .bg(rgb(0x282c34))
        .overflow_x_scroll()
        .font_family("DejaVu Sans Mono")
        .text_size(px(12.))
        .line_height(px(18.));
    let mut line_start = 0usize;
    for line in code.split('\n') {
        let line_end = line_start + line.len();
        block = block.child(hover_code_line(line, line_start, line_end, &spans, theme));
        line_start = line_end + 1;
    }
    block.into_any_element()
}

const MENU_BAR_HEIGHT: f32 = 27.0;
const TOP_BAR_HEIGHT: f32 = 33.0;
const BOTTOM_PANEL_HEIGHT: f32 = 150.0;
const STATUS_BAR_HEIGHT: f32 = 22.0;
const EXPLORER_WIDTH: f32 = 220.0;
const EDITOR_TAB_STRIP_HEIGHT: f32 = 1.0;
const HOVER_GAP: f32 = 6.0;
const HOVER_EDGE_MARGIN: f32 = 8.0;
const HOVER_POPUP_WIDTH: f32 = 520.0;
const HOVER_POPUP_MAX_HEIGHT: f32 = 340.0;

fn editor_left_inset(sidebar_open: bool) -> f32 {
    if sidebar_open { EXPLORER_WIDTH } else { 0.0 }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum HoverPopupVertical {
    Above { bottom_offset: f32 },
    Below { top_offset: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HoverPopupPlacement {
    left: f32,
    vertical: HoverPopupVertical,
}

#[derive(Clone, Copy, Debug)]
struct HoverPopupGeometry {
    line: usize,
    line_height: f32,
    scroll_y: f32,
    editor_width: f32,
    editor_height: f32,
    local_mouse_x: f32,
    popup_width: f32,
    popup_height: f32,
}

fn hover_popup_placement(geometry: HoverPopupGeometry) -> HoverPopupPlacement {
    let token_top =
        EDITOR_TAB_STRIP_HEIGHT + geometry.line as f32 * geometry.line_height + geometry.scroll_y;
    let token_bottom = token_top + geometry.line_height;
    let left = geometry.local_mouse_x.clamp(
        HOVER_EDGE_MARGIN,
        (geometry.editor_width - geometry.popup_width - HOVER_EDGE_MARGIN).max(HOVER_EDGE_MARGIN),
    );
    let space_above = token_top - HOVER_GAP;
    let vertical = if space_above >= geometry.popup_height {
        HoverPopupVertical::Above {
            bottom_offset: geometry.editor_height - space_above,
        }
    } else {
        HoverPopupVertical::Below {
            top_offset: token_bottom + HOVER_GAP,
        }
    };
    HoverPopupPlacement { left, vertical }
}

fn hover_popup_estimated_height(blocks: &[HoverBlock]) -> f32 {
    const PADDING: f32 = 20.0;
    const BLOCK_GAP: f32 = 4.0;
    const LINE_HEIGHT: f32 = 18.0;
    const CODE_PADDING: f32 = 12.0;
    const RULE_HEIGHT: f32 = 13.0;
    const PARAGRAPH_CHARS_PER_LINE: usize = 78;
    let mut height = PADDING;
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            height += BLOCK_GAP;
        }
        height += match block {
            HoverBlock::Rule => RULE_HEIGHT,
            HoverBlock::Paragraph(paragraph) => {
                let lines = paragraph
                    .chars()
                    .count()
                    .div_ceil(PARAGRAPH_CHARS_PER_LINE)
                    .max(1);
                lines as f32 * LINE_HEIGHT
            }
            HoverBlock::Code { code, .. } => {
                let lines = code.lines().count().max(1);
                lines as f32 * LINE_HEIGHT + CODE_PADDING
            }
        };
    }
    height.min(HOVER_POPUP_MAX_HEIGHT)
}

fn hover_popup(ide: &RustIde, window: &Window) -> impl IntoElement {
    if ide.hover_text.is_none() {
        return div().into_any_element();
    }
    let theme = ide_theme::one_dark_pro();
    let blocks = &ide.hover_blocks;
    let popup_height = hover_popup_estimated_height(blocks);
    let anchor = ide.hover_anchor.unwrap_or_else(|| {
        let line = ide.active_document().map_or(0, |tab| {
            let rope = tab.buffer.text();
            rope.char_to_line(tab.buffer.cursor().min(rope.len_chars()))
        });
        HoverAnchor {
            line,
            local_x: HOVER_EDGE_MARGIN,
        }
    });
    let viewport = window.viewport_size();
    let editor_width = f32::from(viewport.width) - editor_left_inset(ide.sidebar_open);
    let editor_height = f32::from(viewport.height)
        - MENU_BAR_HEIGHT
        - TOP_BAR_HEIGHT
        - if ide.panel_open {
            BOTTOM_PANEL_HEIGHT
        } else {
            0.0
        }
        - if ide.status_bar_open {
            STATUS_BAR_HEIGHT
        } else {
            0.0
        };
    let line_height = (ide.font_size * 1.7).round();
    let scroll_y = f32::from(ide.editor_scroll.0.borrow().base_handle.offset().y);
    let placement = hover_popup_placement(HoverPopupGeometry {
        line: anchor.line,
        line_height,
        scroll_y,
        editor_width,
        editor_height,
        local_mouse_x: anchor.local_x,
        popup_width: HOVER_POPUP_WIDTH,
        popup_height,
    });
    let mut popup = div()
        .id("hover-popup-content")
        .absolute()
        .left(px(placement.left));
    popup = match placement.vertical {
        HoverPopupVertical::Above { bottom_offset } => popup.bottom(px(bottom_offset)),
        HoverPopupVertical::Below { top_offset } => popup.top(px(top_offset)),
    };
    popup = popup
        .min_w(px(180.))
        .max_w(px(HOVER_POPUP_WIDTH))
        .max_h(px(HOVER_POPUP_MAX_HEIGHT))
        .overflow_y_scroll()
        .overflow_x_hidden()
        .p(px(10.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .bg(rgb(0x21252b))
        .border_1()
        .border_color(rgb(0x3e4451))
        .rounded(px(6.))
        .shadow_lg()
        .text_size(px(12.5))
        .text_color(rgb(0xabb2bf));
    for (index, block) in blocks.iter().enumerate() {
        match block {
            HoverBlock::Rule => {
                popup = popup.child(div().flex_none().h(px(1.)).my(px(6.)).bg(rgb(0x3e4451)));
            }
            HoverBlock::Paragraph(paragraph) => {
                popup = popup.child(hover_paragraph(paragraph));
            }
            HoverBlock::Code { language, code } => {
                popup = popup.child(hover_code_block(index, language, code, theme));
            }
        }
    }
    popup.into_any_element()
}

fn top_bar(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let mut bar = div()
        .h(px(33.))
        .min_h(px(33.))
        .flex()
        .items_center()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_b_1()
        .border_color(rgb(0x181a1f));
    for (index, tab) in ide.tabs.iter().enumerate() {
        let name = tab
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let dirty = tab.buffer.is_modified();
        let active = ide.active == Some(index);
        let secondary = ide.split_view && ide.split_tab == Some(index);
        let tab_path = tab.path.clone();
        let mut item = div()
            .id(format!("top-tab-{index}"))
            .h(px(33.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .bg(if active { rgb(0x282c34) } else { rgb(0x21252b) })
            .border_t_1()
            .border_color(if active { rgb(0x4b5263) } else { rgb(0x21252b) })
            .text_size(px(12.))
            .text_color(if active {
                rgb(0xd7dae0)
            } else if secondary {
                rgb(0x61afef)
            } else {
                rgb(0x9da5b4)
            })
            .child(if dirty { format!("{name} •") } else { name })
            .on_click(cx.listener(move |ide, _, _, cx| {
                if let Some(index) = ide.tabs.iter().position(|tab| tab.path == tab_path)
                    && ide.active != Some(index)
                {
                    ide.cancel_lsp_request(LspRequestKind::Hover);
                    ide.cancel_lsp_request(LspRequestKind::Completion);
                    ide.cancel_lsp_request(LspRequestKind::InlayHints);
                    ide.hover_generation = ide.hover_generation.wrapping_add(1);
                    ide.inlay_generation = ide.inlay_generation.wrapping_add(1);
                    if ide.split_view && ide.split_active {
                        ide.split_tab = ide.active;
                    }
                    ide.active = Some(index);
                }
                cx.notify();
            }));
        let close_path = tab.path.clone();
        item = item.child(
            div()
                .px_1()
                .text_color(rgb(0x7f8793))
                .hover(|style| style.text_color(rgb(0xd7dae0)))
                .child(toolbar_icon("close"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        if let Some(index) = ide.tabs.iter().position(|tab| tab.path == close_path)
                        {
                            ide.close_tab(index, cx);
                        }
                    }),
                ),
        );
        bar = bar.child(item);
    }
    bar = bar.child(
        div()
            .id("new-tab-button")
            .h(px(33.))
            .px_2()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(px(16.))
            .text_color(rgb(0x9da5b4))
            .hover(|style| style.bg(rgb(0x2c313a)).text_color(rgb(0xd7dae0)))
            .child("+")
            .on_click(cx.listener(|ide, _, _, cx| ide.new_untitled_tab(cx))),
    );
    bar.child(
        div()
            .flex_1()
            .h_full()
            .window_control_area(WindowControlArea::Drag),
    )
    .child(cargo_button(
        ide,
        cx,
        "toolbar.run",
        "run",
        CargoAction::Run,
    ))
    .child(debug_button(
        ide,
        cx,
        if ide.debug_status == "Debugging" {
            "toolbar.continue"
        } else {
            "toolbar.debug"
        },
        if ide.debug_status == "Debugging" {
            DebugButton::Continue
        } else {
            DebugButton::Start
        },
    ))
    .child(cargo_button(
        ide,
        cx,
        "toolbar.check",
        "check",
        CargoAction::Check,
    ))
    .child(cargo_button(
        ide,
        cx,
        "toolbar.test",
        "test",
        CargoAction::Test,
    ))
    .child(debug_button(ide, cx, "toolbar.over", DebugButton::Next))
    .child(debug_button(ide, cx, "toolbar.into", DebugButton::StepIn))
    .child(debug_button(ide, cx, "toolbar.out", DebugButton::StepOut))
    .child(debug_button(ide, cx, "toolbar.stop", DebugButton::Stop))
    .child(
        div()
            .id("panel-toggle")
            .mx_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .text_size(px(12.))
            .text_color(rgb(0xaeb6c2))
            .hover(|style| style.bg(rgb(0x2c313a)))
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(toolbar_icon("panel"))
                    .child(ide.i18n.t("toolbar.panel").to_owned()),
            )
            .on_click(cx.listener(|ide, _, _, cx| {
                ide.panel_open = !ide.panel_open;
                cx.notify();
            })),
    )
}

#[derive(Clone, Copy)]
enum DebugButton {
    Start,
    Continue,
    Next,
    StepIn,
    StepOut,
    Stop,
}

fn debug_button(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
    key: &'static str,
    action: DebugButton,
) -> gpui::AnyElement {
    if !matches!(action, DebugButton::Start) && ide.debug_status != "Debugging" {
        return div().into_any_element();
    }
    let label = ide.i18n.t(key).to_owned();
    div()
        .id(format!("debug-{key}"))
        .mx_1()
        .px_2()
        .py_1()
        .rounded_md()
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(0xb8bec9))
        .rounded_sm()
        .hover(|style| style.bg(rgb(0x2c313a)))
        .on_click(cx.listener(move |ide, _, _, cx| match action {
            DebugButton::Start => ide.start_debug(cx),
            DebugButton::Continue
            | DebugButton::Next
            | DebugButton::StepIn
            | DebugButton::StepOut => ide.run_debug_step(action, cx),
            DebugButton::Stop => {
                ide.debug_command(DebugCommand::Stop, cx);
                ide.debug_status = "Debugger stopped".to_owned();
                ide.execution_location = None;
                ide.debug_stack.clear();
                ide.debug_variables.clear();
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(toolbar_icon("debug"))
                .child(label),
        )
        .into_any_element()
}

fn cargo_button(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
    key: &'static str,
    icon: &'static str,
    action: CargoAction,
) -> impl IntoElement {
    let label = ide.i18n.t(key).to_owned();
    div()
        .id(format!("cargo-{icon}"))
        .mx_1()
        .px_2()
        .py_1()
        .rounded_sm()
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(0xb8bec9))
        .hover(|style| style.bg(rgb(0x2c313a)))
        .on_click(cx.listener(move |ide, _, _, cx| ide.run_cargo(action, cx)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(toolbar_icon(icon))
                .child(label),
        )
}

fn toolbar_icon(name: &str) -> impl IntoElement {
    svg()
        .data(ide_theme::icon(name).unwrap_or_default())
        .size(px(14.))
        .text_color(rgb(0xaeb6c2))
        .flex_shrink_0()
}

fn bottom_panel(
    ide: &mut RustIde,
    window: &mut Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    if !ide.panel_open {
        return div().h(px(0.)).into_any_element();
    }
    let mut panel = div()
        .h(px(150.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_t_1()
        .border_color(rgb(0x181a1f))
        .child(
            div()
                .h(px(28.))
                .px_3()
                .flex()
                .items_center()
                .gap_4()
                .text_xs()
                .text_color(rgb(0x9da5b4))
                .child(
                    div()
                        .cursor_pointer()
                        .child(ide.i18n.t("panel.output").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.panel_tab = PanelTab::Output;
                                ide.terminal_focused = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .cursor_pointer()
                        .child(ide.i18n.t("panel.problems").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.panel_tab = PanelTab::Problems;
                                ide.terminal_focused = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .cursor_pointer()
                        .child(ide.i18n.t("panel.debug").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.panel_tab = PanelTab::Debug;
                                ide.terminal_focused = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .cursor_pointer()
                        .child(ide.i18n.t("panel.terminal").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, window, cx| {
                                ide.open_terminal(cx);
                                window.focus(&ide.focus_handle, cx);
                            }),
                        ),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .px_2()
                        .cursor_pointer()
                        .hover(|style| style.text_color(rgb(0xd7dae0)))
                        .child("×")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.panel_open = false;
                                ide.terminal_focused = false;
                                cx.notify();
                            }),
                        ),
                ),
        );
    if ide.panel_tab == PanelTab::Terminal {
        let viewport = window.viewport_size();
        let cols = ((f32::from(viewport.width) - 330.0) / 8.0).max(20.0) as u16;
        let rows = (((150.0_f32 - 28.0) / 16.0).max(4.0)) as u16;
        ide.resize_terminal(cols, rows);
        let mut output = div()
            .id("terminal-output")
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .px_3()
            .py_1()
            .flex()
            .flex_col()
            .bg(rgb(0x1b1f24))
            .font_family("DejaVu Sans Mono")
            .text_xs()
            .text_color(rgb(0xd7dae0))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ide, _, window, cx| {
                    ide.terminal_focused = true;
                    window.focus(&ide.focus_handle, cx);
                    cx.notify();
                }),
            );
        let lines = ide
            .terminal_output
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>();
        for line in lines.into_iter().rev() {
            output = output.child(div().whitespace_nowrap().child(line.to_owned()));
        }
        panel = panel.child(output);
        return panel.into_any_element();
    }
    if ide.panel_tab == PanelTab::Problems {
        ide.terminal_focused = false;
        for problem in &ide.problems {
            let problem = problem.clone();
            let (label, tip) = problem_label(&ide.i18n, &problem);
            let mut row = div()
                .px_3()
                .text_xs()
                .hover(|style| style.bg(rgb(0x2c313a)))
                .child(label);
            if let Some(tip) = tip {
                row = row.child(div().text_color(rgb(0x7f8793)).child(tip));
            }
            panel = panel.child(row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    if let Some(file) = problem.file.as_ref() {
                        let path = PathBuf::from(file);
                        let path = if path.is_absolute() {
                            path
                        } else {
                            ide.root.join(path)
                        };
                        ide.open_file_at(path, problem.line.unwrap_or(1) as usize, cx);
                    }
                }),
            ));
        }
        return panel.into_any_element();
    }
    if ide.panel_tab == PanelTab::Debug {
        ide.terminal_focused = false;
        panel = panel.child(div().px_3().text_xs().child(ide.debug_status.clone()));
        for frame in &ide.debug_stack {
            panel = panel.child(div().px_3().text_xs().child(frame.clone()));
        }
        for variable in &ide.debug_variables {
            panel = panel.child(div().px_3().text_xs().child(variable.clone()));
        }
        return panel.into_any_element();
    }
    let lines = if ide.problems.is_empty() {
        ide.cargo_output
            .iter()
            .rev()
            .take(80)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
    } else {
        ide.problems
            .iter()
            .flat_map(|problem| {
                let (label, tip) = problem_label(&ide.i18n, problem);
                match tip {
                    Some(tip) => vec![label, tip],
                    None => vec![label],
                }
            })
            .collect()
    };
    for line in lines {
        panel = panel.child(div().px_3().text_xs().text_color(rgb(0xb8bec9)).child(line));
    }
    if !ide.debug_stack.is_empty() || !ide.debug_variables.is_empty() {
        panel = panel.child(
            div()
                .px_3()
                .pt_2()
                .text_xs()
                .text_color(rgb(0xc678dd))
                .child(ide.i18n.t("panel.call_stack").to_owned()),
        );
        for frame in ide.debug_stack.iter().take(8) {
            panel = panel.child(div().px_3().text_xs().child(frame.clone()));
        }
        panel = panel.child(
            div()
                .px_3()
                .pt_2()
                .text_xs()
                .text_color(rgb(0xc678dd))
                .child(ide.i18n.t("panel.local_variables").to_owned()),
        );
        for variable in ide.debug_variables.iter().take(24) {
            panel = panel.child(div().px_3().text_xs().child(variable.clone()));
        }
    }
    panel.into_any_element()
}

fn localized_diagnostic(i18n: &I18n, diagnostic: &ide_lsp::Diagnostic) -> String {
    if i18n.language() == Language::Es
        && let Some(ide_lsp::NumberOrString::String(code)) = diagnostic.code.as_ref()
        && let Some(translation) = i18n.explain_diagnostic(code)
    {
        return format!("{}: {}", translation.title, diagnostic.message);
    }
    diagnostic.message.clone()
}

fn problem_label(i18n: &I18n, problem: &CargoDiagnostic) -> (String, Option<String>) {
    let location = format!(
        "{}:{}:{}",
        problem.file.as_deref().unwrap_or("cargo"),
        problem.line.unwrap_or(0),
        problem.column.unwrap_or(0)
    );
    if i18n.language() == Language::Es
        && let Some(code) = problem.code.as_deref()
        && let Some(translation) = i18n.explain_diagnostic(code)
    {
        return (
            format!("{location}: {}: {}", translation.title, problem.message),
            Some(format!("    {code}: {}", translation.tip)),
        );
    }
    (format!("{location}: {}", problem.message), None)
}

fn modal_overlay(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let Some(modal) = ide.modal else {
        return div().into_any_element();
    };
    let query = ide.query.to_lowercase();
    let title = match modal {
        Modal::QuickOpen => format!("{}: {}", ide.i18n.t("modal.quick_open"), ide.query),
        Modal::Find => format!("{}: {}", ide.i18n.t("modal.find"), ide.query),
        Modal::Search => format!("{}: {}", ide.i18n.t("modal.search"), ide.query),
        Modal::Replace => format!("{}: {}", ide.i18n.t("modal.replace"), ide.query),
        Modal::Commands => format!("{}: {}", ide.i18n.t("modal.commands"), ide.query),
        Modal::GotoSymbol => format!("{}: {}", ide.i18n.t("modal.goto_symbol"), ide.query),
        Modal::GotoLine => format!("{}: {}", ide.i18n.t("modal.goto_line"), ide.query),
        Modal::Status => ide.i18n.t("modal.status").to_owned(),
        Modal::Shortcuts => ide.i18n.t("modal.shortcuts").to_owned(),
        Modal::About => ide.i18n.t("modal.about").to_owned(),
    };
    let mut panel = div()
        .absolute()
        .top(px(65.))
        .left(px(340.))
        .w(px(520.))
        .max_h(px(500.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(0x1e2228))
        .border_1()
        .border_color(rgb(0x61afef))
        .shadow_lg()
        .child(
            div()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(rgb(0xd7dae0))
                .child(title),
        );
    if matches!(modal, Modal::Status | Modal::Shortcuts | Modal::About) {
        for line in &ide.modal_lines {
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_size(px(12.))
                    .text_color(rgb(0xc8ccd4))
                    .font_family("DejaVu Sans Mono")
                    .child(line.clone()),
            );
        }
        panel = panel.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(rgb(0x7f8793))
                .child(ide.i18n.t("modal.close_hint").to_owned()),
        );
    } else if modal == Modal::Commands {
        let matching = COMMANDS
            .iter()
            .filter(|command| palette_matches(command, &query))
            .enumerate()
            .collect::<Vec<_>>();
        for (index, command) in matching {
            let label = ide.i18n.t(command).to_owned();
            let shortcut = command_shortcut(command).to_owned();
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .bg(if index == ide.command_index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(div().flex_1().child(label))
                    .child(div().text_xs().text_color(rgb(0x7f8793)).child(shortcut))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, window, cx| {
                            ide.command_index = index;
                            ide.execute_palette_command(window, cx);
                        }),
                    ),
            );
        }
    } else if modal == Modal::GotoSymbol {
        let matching = ide
            .symbols
            .iter()
            .filter(|symbol| symbol_matches(symbol, &query))
            .take(50)
            .cloned()
            .collect::<Vec<_>>();
        for (index, symbol) in matching.into_iter().enumerate() {
            let display = format!("{}  {}", symbol.kind, symbol.name);
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .bg(if index == ide.command_index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(div().flex_1().child(display))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x7f8793))
                            .child((symbol.line + 1).to_string()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.command_index = index;
                            ide.open_symbol_selection(cx);
                        }),
                    ),
            );
        }
    } else if modal == Modal::Search && !query.is_empty() {
        let root = ide.root.clone();
        for result in ide.search_results.iter().take(20) {
            let path = result.path.clone();
            let line = result.line;
            let display = format!(
                "{}:{line}  {}",
                path.strip_prefix(&root).unwrap_or(&path).display(),
                result.text.trim()
            );
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .hover(|s| s.bg(rgb(0x2c313a)))
                    .child(display)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| ide.open_file_at(path.clone(), line, cx)),
                    ),
            );
        }
    } else if modal == Modal::QuickOpen {
        for entry in ide
            .entries
            .iter()
            .filter(|entry| !entry.is_dir && fuzzy_match(&entry.relative.to_string_lossy(), &query))
            .take(20)
        {
            let path = entry.path.clone();
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .hover(|s| s.bg(rgb(0x2c313a)))
                    .child(entry.relative.to_string_lossy().to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.modal = None;
                            ide.open_file(path.clone(), cx);
                        }),
                    ),
            );
        }
    }
    panel.into_any_element()
}

fn fuzzy_match(candidate: &str, query: &str) -> bool {
    let lowercase = candidate.to_lowercase();
    let mut chars = lowercase.chars();
    query
        .chars()
        .all(|wanted| chars.by_ref().any(|got| got == wanted))
}

fn symbol_matches(symbol: &SymbolItem, query: &str) -> bool {
    fuzzy_match(&symbol.name, query) || fuzzy_match(&symbol.kind, query)
}

fn strip_ansi(input: &str) -> String {
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some('(' | ')') => {
                    chars.next();
                    chars.next();
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if character == '\r' {
            continue;
        } else if character == '\n' || character == '\t' || !character.is_control() {
            output.push(character);
        }
    }
    output
}

fn string_path_prefix(prefix: &str) -> Option<(usize, String)> {
    let quote = prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| *ch == '"' || *ch == '\'')?;
    let tail = &prefix[quote.0 + quote.1.len_utf8()..];
    if tail.contains(quote.1) {
        return None;
    }
    let replace_start = quote.0 + quote.1.len_utf8();
    Some((prefix[..replace_start].chars().count(), tail.to_owned()))
}

fn string_path_prefix_in_line(rope: &ropey::Rope, cursor: usize) -> Option<(usize, String)> {
    let cursor = cursor.min(rope.len_chars());
    let line = rope.char_to_line(cursor);
    let line_start = rope.line_to_char(line);
    let prefix = rope.slice(line_start..cursor).to_string();
    let (start, typed) = string_path_prefix(&prefix)?;
    Some((line_start + start, typed))
}

fn cursor_lsp_position(buffer: &EditorBuffer) -> ide_lsp::Position {
    let rope = buffer.text();
    let cursor = buffer.cursor().min(rope.len_chars());
    let line = rope.char_to_line(cursor);
    let line_start = rope.line_to_char(line);
    let character = rope
        .slice(line_start..cursor)
        .chars()
        .map(char::len_utf16)
        .sum::<usize>() as u32;
    ide_lsp::Position::new(line as u32, character)
}

fn popup_anchor_at(buffer: &EditorBuffer, font_size: f32) -> (f32, f32) {
    let rope = buffer.text();
    let cursor = buffer.cursor().min(rope.len_chars());
    let line = rope.char_to_line(cursor);
    let line_start = rope.line_to_char(line);
    let column = rope.slice(line_start..cursor).chars().count();
    (
        320.0 + column as f32 * font_size * 0.602,
        56.0 + line as f32 * (font_size * 1.7).round(),
    )
}

fn word_at_cursor(buffer: &EditorBuffer) -> String {
    let rope = buffer.text();
    let chars = rope.chars().collect::<Vec<_>>();
    let mut cursor = buffer.cursor().min(chars.len());
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    if cursor < chars.len() && !is_word(chars[cursor]) && cursor > 0 && is_word(chars[cursor - 1]) {
        cursor -= 1;
    }
    let mut start = cursor;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = cursor;
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    chars[start..end].iter().collect()
}

fn complete_project_paths(
    root: &Path,
    source: &Path,
    typed: &str,
    _replace_start: usize,
) -> Vec<String> {
    let source_dir = source.parent().unwrap_or(root);
    let (parent, partial) = typed
        .rsplit_once('/')
        .map_or(("", typed), |(parent, partial)| (parent, partial));
    let search_dir = source_dir.join(parent);
    let Ok(relative_dir) = search_dir.strip_prefix(root) else {
        return Vec::new();
    };
    let max_depth = relative_dir.components().count().saturating_add(1);
    let mut matches = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .max_depth(Some(max_depth))
        .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some("target" | ".git")))
        .build()
        .flatten()
        .filter(|entry| entry.path().parent() == Some(search_dir.as_path()))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_lowercase().starts_with(&partial.to_lowercase()) {
                return None;
            }
            let is_dir = entry.file_type()?.is_dir();
            let mut candidate = if parent.is_empty() {
                name
            } else {
                format!("{parent}/{name}")
            };
            if is_dir {
                candidate.push('/');
            }
            Some(candidate)
        })
        .collect::<Vec<_>>();
    matches.sort();
    matches.truncate(40);
    matches
}

fn lsp_position_to_char(text: &ropey::Rope, position: ide_lsp::Position) -> usize {
    let line = (position.line as usize).min(text.len_lines().saturating_sub(1));
    let line_start = text.line_to_char(line);
    let mut utf16 = 0usize;
    let mut chars = 0usize;
    for character in text.line(line).chars() {
        if utf16 >= position.character as usize || character == '\n' {
            break;
        }
        utf16 += character.len_utf16();
        chars += 1;
    }
    line_start + chars
}

fn byte_offset_position(text: &str, offset: usize) -> ide_lsp::Position {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &text[..end];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let character = prefix
        .rsplit('\n')
        .next()
        .map_or(0, |tail| tail.encode_utf16().count()) as u32;
    ide_lsp::Position::new(line, character)
}

fn apply_text_edits(source: &str, edits: &[ide_lsp::TextEdit]) -> String {
    let rope = ropey::Rope::from_str(source);
    let mut edits = edits.to_vec();
    edits.sort_by_key(|edit| std::cmp::Reverse(lsp_position_to_char(&rope, edit.range.start)));
    let mut result = rope;
    for edit in edits {
        let start = lsp_position_to_char(&result, edit.range.start);
        let end = lsp_position_to_char(&result, edit.range.end);
        result.remove(start..end);
        result.insert(start, &edit.new_text);
    }
    result.to_string()
}

fn apply_disk_text_edits(
    edits_by_path: &std::collections::BTreeMap<PathBuf, Vec<ide_lsp::TextEdit>>,
) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TRANSACTION: AtomicU64 = AtomicU64::new(1);
    let transaction = NEXT_TRANSACTION.fetch_add(1, Ordering::Relaxed);
    let mut staged = Vec::new();
    for (index, (path, edits)) in edits_by_path.iter().enumerate() {
        match stage_disk_text_edit(path, edits, transaction, index) {
            Ok(item) => staged.push(item),
            Err(error) => {
                cleanup_staged(&staged);
                return Err(error);
            }
        }
    }

    let mut committed = Vec::new();
    for (path, temp, backup) in &staged {
        if let Err(error) = std::fs::rename(path, backup) {
            rollback_disk_edits(&committed);
            cleanup_staged(&staged);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(temp, path) {
            let _ = std::fs::rename(backup, path);
            rollback_disk_edits(&committed);
            cleanup_staged(&staged);
            return Err(error);
        }
        committed.push((path.clone(), backup.clone()));
    }
    for (_, backup) in committed {
        let _ = std::fs::remove_file(backup);
    }
    Ok(())
}

fn stage_disk_text_edit(
    path: &Path,
    edits: &[ide_lsp::TextEdit],
    transaction: u64,
    index: usize,
) -> std::io::Result<(PathBuf, PathBuf, PathBuf)> {
    use std::io::Write;

    let original = std::fs::read_to_string(path)?;
    let updated = apply_text_edits(&original, edits);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = parent.join(format!(
        ".{name}.rstx-{}-{transaction}-{index}.part",
        std::process::id()
    ));
    let backup = parent.join(format!(
        ".{name}.rstx-{}-{transaction}-{index}.backup",
        std::process::id()
    ));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(updated.as_bytes())?;
        file.sync_all()?;
        if let Ok(metadata) = std::fs::metadata(path) {
            std::fs::set_permissions(&temp, metadata.permissions())?;
        }
        Ok((path.to_path_buf(), temp.clone(), backup))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

fn rollback_disk_edits(committed: &[(PathBuf, PathBuf)]) {
    for (path, backup) in committed.iter().rev() {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::rename(backup, path);
    }
}

fn cleanup_staged(staged: &[(PathBuf, PathBuf, PathBuf)]) {
    for (_, temp, _) in staged {
        let _ = std::fs::remove_file(temp);
    }
}

fn format_rust_with_rustfmt(path: &Path, content: &str) -> std::io::Result<String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .current_dir(path.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take()
        && let Err(error) = stdin.write_all(content.as_bytes())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(std::io::Error::other("rustfmt returned an error"));
    }
    String::from_utf8(output.stdout).map_err(|error| std::io::Error::other(error.to_string()))
}

fn lsp_position_for_char(rope: &Rope, char_index: usize) -> ide_lsp::Position {
    let index = char_index.min(rope.len_chars());
    let line = rope.char_to_line(index);
    let line_start = rope.line_to_char(line);
    let character = rope
        .slice(line_start..index)
        .chars()
        .map(char::len_utf16)
        .sum::<usize>() as u32;
    ide_lsp::Position::new(line as u32, character)
}

fn lsp_change_for_ropes(old: &Rope, new: &Rope, change: &BufferChange) -> (ide_lsp::Range, String) {
    let old_len = old.len_chars();
    let start = change.start_char.min(old_len);
    let old_end = change.old_end_char.min(old_len).max(start);
    let new_len = new.len_chars();
    let new_start = start.min(new_len);
    let new_end = change.new_end_char.min(new_len).max(new_start);
    (
        ide_lsp::Range::new(
            lsp_position_for_char(old, start),
            lsp_position_for_char(old, old_end),
        ),
        new.slice(new_start..new_end).to_string(),
    )
}

fn search_workspace(
    root: &Path,
    query: &str,
    cancel: Arc<AtomicBool>,
) -> Vec<(PathBuf, usize, String)> {
    if query.is_empty() || cancel.load(AtomicOrdering::Relaxed) {
        return Vec::new();
    }
    let needle = Arc::new(query.to_lowercase());
    let results = Arc::new(std::sync::Mutex::new(Vec::new()));
    let found = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some("target" | ".git")))
        .build_parallel();
    walker.run(|| {
        let needle = Arc::clone(&needle);
        let results = Arc::clone(&results);
        let found = Arc::clone(&found);
        let cancel = Arc::clone(&cancel);
        Box::new(move |entry| {
            if cancel.load(AtomicOrdering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return WalkState::Continue;
            }
            if entry
                .metadata()
                .is_ok_and(|metadata| metadata.len() > 2 * 1024 * 1024)
            {
                return WalkState::Continue;
            }
            let Ok(content) = std::fs::read_to_string(entry.path()) else {
                return WalkState::Continue;
            };
            let mut local = Vec::new();
            for (index, line) in content.lines().enumerate() {
                if cancel.load(AtomicOrdering::Relaxed) {
                    return WalkState::Quit;
                }
                if line.to_lowercase().contains(needle.as_str()) {
                    local.push((entry.path().to_path_buf(), index + 1, line.to_owned()));
                    if found.fetch_add(1, AtomicOrdering::Relaxed) + 1 >= 3_000 {
                        cancel.store(true, AtomicOrdering::Relaxed);
                        break;
                    }
                }
            }
            if !local.is_empty()
                && let Ok(mut guard) = results.lock()
            {
                let remaining = 3_000usize.saturating_sub(guard.len());
                guard.extend(local.into_iter().take(remaining));
            }
            if cancel.load(AtomicOrdering::Relaxed) {
                WalkState::Quit
            } else {
                WalkState::Continue
            }
        })
    });
    let mut results = results
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    results.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    results.truncate(3_000);
    results
}

fn dependency_is_current(required: &str, latest: &str) -> bool {
    let Ok(requirement) = semver::VersionReq::parse(required) else {
        return true;
    };
    let Ok(version) = semver::Version::parse(latest) else {
        return true;
    };
    requirement.matches(&version)
}

enum MenuEntry {
    Separator,
    Item {
        label: String,
        shortcut: String,
        action: MenuAction,
        enabled: bool,
        checked: Option<bool>,
    },
    Submenu {
        label: String,
        key: &'static str,
    },
}

fn menu_entry(
    label: &str,
    shortcut: &str,
    action: &'static str,
    enabled: bool,
    checked: Option<bool>,
) -> MenuEntry {
    MenuEntry::Item {
        label: label.to_owned(),
        shortcut: shortcut.to_owned(),
        action: MenuAction::Named(action),
        enabled,
        checked,
    }
}

fn menu_entries(menu: MenuId, ide: &RustIde) -> Vec<MenuEntry> {
    let t = |key: &'static str| ide.i18n.t(key);
    match menu {
        MenuId::File => vec![
            menu_entry(t("file.new"), "Ctrl+N", "file.new", true, None),
            menu_entry(t("file.open"), "Ctrl+O", "file.open", true, None),
            menu_entry(t("file.open_folder"), "", "file.open_folder", true, None),
            MenuEntry::Submenu {
                label: t("file.open_recent").to_owned(),
                key: "recent",
            },
            MenuEntry::Separator,
            menu_entry(t("file.save"), "Ctrl+S", "file.save", true, None),
            menu_entry(
                t("file.save_as"),
                "Ctrl+Shift+S",
                "file.save_as",
                true,
                None,
            ),
            menu_entry(t("file.save_all"), "", "file.save_all", true, None),
            MenuEntry::Separator,
            menu_entry(t("file.close"), "Ctrl+W", "file.close", true, None),
            menu_entry(t("file.close_all"), "", "file.close_all", true, None),
            menu_entry(t("file.revert"), "", "file.revert", true, None),
            MenuEntry::Separator,
            menu_entry(t("file.quit"), "Ctrl+Q", "file.quit", true, None),
        ],
        MenuId::Edit => {
            let undo_enabled = ide
                .active_document()
                .is_some_and(|tab| tab.buffer.is_modified());
            let has_document = ide.active_document().is_some();
            vec![
                menu_entry(t("edit.undo"), "Ctrl+Z", "edit.undo", undo_enabled, None),
                menu_entry(t("edit.redo"), "Ctrl+Y", "edit.redo", undo_enabled, None),
                MenuEntry::Separator,
                menu_entry(t("edit.cut"), "Ctrl+X", "edit.cut", has_document, None),
                menu_entry(t("edit.copy"), "Ctrl+C", "edit.copy", has_document, None),
                menu_entry(t("edit.paste"), "Ctrl+V", "edit.paste", has_document, None),
                MenuEntry::Separator,
                menu_entry(
                    t("edit.toggle_comment"),
                    "Ctrl+/",
                    "edit.toggle_comment",
                    has_document,
                    None,
                ),
                menu_entry(
                    t("edit.format"),
                    "Ctrl+Shift+I",
                    "edit.format",
                    has_document,
                    None,
                ),
                menu_entry(
                    t("edit.completions"),
                    "Ctrl+Space",
                    "edit.completions",
                    has_document,
                    None,
                ),
                menu_entry(
                    t("edit.quick_fix"),
                    "Ctrl+.",
                    "edit.quick_fix",
                    has_document && ide.lsp_sender.is_some(),
                    None,
                ),
                menu_entry(
                    t("edit.rename"),
                    "F2",
                    "edit.rename",
                    has_document && ide.lsp_sender.is_some(),
                    None,
                ),
            ]
        }
        MenuId::Selection => {
            let has_document = ide.active_document().is_some();
            vec![
                menu_entry(
                    t("selection.all"),
                    "Ctrl+A",
                    "selection.all",
                    has_document,
                    None,
                ),
                menu_entry(
                    t("selection.line"),
                    "Ctrl+L",
                    "selection.line",
                    has_document,
                    None,
                ),
                menu_entry(
                    t("selection.word"),
                    "Ctrl+D",
                    "selection.word",
                    has_document,
                    None,
                ),
                menu_entry(
                    t("selection.single"),
                    "Esc",
                    "selection.single",
                    has_document,
                    None,
                ),
            ]
        }
        MenuId::Find => vec![
            menu_entry(t("find.open"), "Ctrl+F", "find.open", true, None),
            menu_entry(t("find.next"), "F3", "find.next", true, None),
            menu_entry(t("find.prev"), "Shift+F3", "find.prev", true, None),
            MenuEntry::Separator,
            menu_entry(t("find.replace"), "Ctrl+H", "find.replace", true, None),
            MenuEntry::Separator,
            menu_entry(
                t("find.in_files"),
                "Ctrl+Shift+F",
                "find.in_files",
                true,
                None,
            ),
        ],
        MenuId::View => vec![
            menu_entry(
                t("view.sidebar"),
                "Ctrl+B",
                "view.sidebar",
                true,
                Some(ide.sidebar_open),
            ),
            menu_entry(
                t("view.minimap"),
                "",
                "view.minimap",
                true,
                Some(ide.minimap_open),
            ),
            menu_entry(
                t("view.split"),
                "Ctrl+\\",
                "view.split",
                ide.tabs.len() > 1,
                Some(ide.split_view),
            ),
            menu_entry(
                t("view.terminal"),
                "Ctrl+`",
                "view.terminal",
                true,
                Some(ide.panel_open && ide.panel_tab == PanelTab::Terminal),
            ),
            menu_entry(
                t("view.status_bar"),
                "",
                "view.status_bar",
                true,
                Some(ide.status_bar_open),
            ),
            menu_entry(
                t("view.panel"),
                "Ctrl+J",
                "view.panel",
                true,
                Some(ide.panel_open),
            ),
            MenuEntry::Separator,
            menu_entry(
                t("view.word_wrap"),
                "",
                "view.word_wrap",
                true,
                Some(ide.word_wrap && !ide.active_safe_mode()),
            ),
            menu_entry(t("view.fullscreen"), "F11", "view.fullscreen", true, None),
        ],
        MenuId::Goto => vec![
            menu_entry(t("goto.anything"), "Ctrl+P", "goto.anything", true, None),
            menu_entry(
                t("goto.definition"),
                "F12",
                "goto.definition",
                ide.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("goto.reference"),
                "Shift+F12",
                "goto.reference",
                ide.lsp_sender.is_some(),
                None,
            ),
            menu_entry(t("goto.line"), "Ctrl+G", "goto.line", true, None),
            menu_entry(
                t("goto.symbol"),
                "Ctrl+R",
                "goto.symbol",
                ide.active_document().is_some(),
                None,
            ),
            menu_entry(
                t("goto.bracket"),
                "Ctrl+M",
                "goto.bracket",
                ide.active_document().is_some(),
                None,
            ),
        ],
        MenuId::Tools => vec![
            menu_entry(
                t("tools.palette"),
                "Ctrl+Shift+P",
                "tools.palette",
                true,
                None,
            ),
            MenuEntry::Separator,
            menu_entry(t("cargo.run"), "", "cargo.run", true, None),
            menu_entry(t("cargo.check"), "", "cargo.check", true, None),
            menu_entry(t("cargo.test"), "", "cargo.test", true, None),
            menu_entry(t("cargo.clippy"), "", "cargo.clippy", true, None),
            menu_entry(t("debug.start"), "", "debug.start", true, None),
            menu_entry(
                t("tools.save_all_on_build"),
                "",
                "tools.save_all_on_build",
                true,
                Some(ide.save_all_on_build),
            ),
        ],
        MenuId::Project => vec![
            menu_entry(
                t("project.switch"),
                "Ctrl+Alt+P",
                "project.switch",
                true,
                None,
            ),
            menu_entry(t("project.refresh"), "", "project.refresh", true, None),
        ],
        MenuId::Preferences => vec![
            menu_entry(t("prefs.settings"), "", "prefs.settings", true, None),
            menu_entry(t("prefs.config"), "", "prefs.config", true, None),
            MenuEntry::Separator,
            MenuEntry::Submenu {
                label: t("prefs.font").to_owned(),
                key: "font",
            },
            MenuEntry::Submenu {
                label: t("prefs.language").to_owned(),
                key: "language",
            },
            MenuEntry::Separator,
            menu_entry(
                t("prefs.format_on_save"),
                "",
                "prefs.format_on_save",
                true,
                Some(ide.format_on_save),
            ),
            menu_entry(
                t("prefs.inlay_hints"),
                "",
                "prefs.inlay_hints",
                true,
                Some(ide.inlay_hints_enabled),
            ),
        ],
        MenuId::Help => vec![
            menu_entry(t("help.status"), "", "help.status", true, None),
            menu_entry(t("help.shortcuts"), "", "help.shortcuts", true, None),
            MenuEntry::Separator,
            menu_entry(t("help.about"), "", "help.about", true, None),
        ],
    }
}

fn submenu_entries(key: &str, ide: &RustIde) -> Vec<MenuEntry> {
    match key {
        "recent" => {
            let mut entries = Vec::new();
            for (index, path) in ide.recent.iter().enumerate() {
                entries.push(MenuEntry::Item {
                    label: path.display().to_string(),
                    shortcut: String::new(),
                    action: MenuAction::OpenRecent(index),
                    enabled: true,
                    checked: None,
                });
            }
            if !ide.recent.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            entries.push(menu_entry(
                ide.i18n.t("file.open_recent.clear"),
                "",
                "file.open_recent.clear",
                true,
                None,
            ));
            entries
        }
        "font" => vec![
            menu_entry(
                ide.i18n.t("prefs.font.larger"),
                "Ctrl+=",
                "prefs.font_larger",
                true,
                None,
            ),
            menu_entry(
                ide.i18n.t("prefs.font.smaller"),
                "Ctrl+-",
                "prefs.font_smaller",
                true,
                None,
            ),
            menu_entry(
                ide.i18n.t("prefs.font.reset"),
                "Ctrl+0",
                "prefs.font_reset",
                true,
                None,
            ),
        ],
        "language" => vec![
            menu_entry(
                ide.i18n.t("prefs.language.es"),
                "",
                "prefs.language.es",
                true,
                Some(ide.i18n.language() == Language::Es),
            ),
            menu_entry(
                ide.i18n.t("prefs.language.en"),
                "",
                "prefs.language.en",
                true,
                Some(ide.i18n.language() == Language::En),
            ),
        ],
        _ => Vec::new(),
    }
}

fn menu_left(menu: MenuId, i18n: &I18n) -> f32 {
    let mut left = 4.0;
    for item in MENU_IDS {
        if *item == menu {
            return left;
        }
        left += item.label(i18n).chars().count() as f32 * 6.8 + 16.0;
    }
    4.0
}

fn menu_bar(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let mut bar = div()
        .h(px(27.))
        .min_h(px(27.))
        .flex()
        .items_center()
        .bg(rgb(0x1e2228))
        .border_b_1()
        .border_color(rgb(0x181a1f))
        .text_size(px(12.));
    for menu in MENU_IDS {
        let active = ide.open_menu == Some(*menu);
        let label = menu.label(&ide.i18n).to_owned();
        bar = bar.child(
            div()
                .id(format!("menu-{label}"))
                .h(px(27.))
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(if active { rgb(0xffffff) } else { rgb(0xc8ccd4) })
                .bg(if active { rgb(0x2c313a) } else { rgb(0x1e2228) })
                .hover(|style| style.bg(rgb(0x2c313a)))
                .child(label)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        cx.stop_propagation();
                        if ide.open_menu == Some(*menu) {
                            ide.open_menu = None;
                            ide.open_submenu = None;
                        } else {
                            ide.open_menu = Some(*menu);
                            ide.open_submenu = None;
                        }
                        cx.notify();
                    }),
                ),
        );
    }
    bar = bar.child(
        div()
            .flex_1()
            .h_full()
            .window_control_area(WindowControlArea::Drag),
    );
    bar = bar.child(
        div()
            .id("window-minimize")
            .px_2()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(0xb8bec9))
            .hover(|style| style.bg(rgb(0x2c313a)))
            .child(toolbar_icon("minimize"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, cx| {
                    cx.stop_propagation();
                    window.minimize_window();
                }),
            ),
    );
    bar = bar.child(
        div()
            .id("window-maximize")
            .px_2()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(0xb8bec9))
            .hover(|style| style.bg(rgb(0x2c313a)))
            .child(toolbar_icon("maximize"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, cx| {
                    cx.stop_propagation();
                    window.zoom_window();
                }),
            ),
    );
    bar = bar.child(
        div()
            .id("window-close")
            .px_2()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(0xb8bec9))
            .hover(|style| style.bg(rgb(0xe06c75)).text_color(rgb(0xffffff)))
            .child(toolbar_icon("close"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ide, _, window, cx| {
                    cx.stop_propagation();
                    ide.save_session_now();
                    window.remove_window();
                }),
            ),
    );
    bar
}

fn menu_item_row(
    cx: &mut Context<RustIde>,
    label: String,
    shortcut: String,
    action: MenuAction,
    enabled: bool,
    checked: Option<bool>,
    indent: f32,
) -> gpui::AnyElement {
    let text_color = if enabled { 0xd7dae0 } else { 0x5c6370 };
    let row = div()
        .h(px(24.))
        .pl(px(indent))
        .pr_3()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(12.))
        .text_color(rgb(text_color))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(0x2c313a)))
        .child(
            div()
                .w(px(14.))
                .text_color(rgb(0x98c379))
                .child(match checked {
                    Some(true) => "✓".to_owned(),
                    Some(false) => " ".to_owned(),
                    None => String::new(),
                }),
        )
        .child(div().flex_1().child(label))
        .child(div().text_color(rgb(0x7f8793)).child(shortcut));
    if enabled {
        row.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ide, _, window, cx| {
                cx.stop_propagation();
                ide.run_menu_action(action.clone(), window, cx);
                cx.notify();
            }),
        )
        .into_any_element()
    } else {
        row.on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }),
        )
        .into_any_element()
    }
}

fn menu_overlay(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    let Some(open) = ide.open_menu else {
        return div().into_any_element();
    };
    let mut panel = div()
        .id("menu-dropdown")
        .absolute()
        .top(px(27.))
        .left(px(menu_left(open, &ide.i18n)))
        .w(px(290.))
        .flex()
        .flex_col()
        .py_1()
        .bg(rgb(0x21252b))
        .border_1()
        .border_color(rgb(0x3e4451))
        .shadow_lg()
        .text_size(px(12.))
        .text_color(rgb(0xd7dae0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| cx.stop_propagation()),
        );
    for entry in menu_entries(open, ide) {
        match entry {
            MenuEntry::Separator => {
                panel = panel.child(div().h(px(1.)).mx_2().my_1().bg(rgb(0x3e4451)));
            }
            MenuEntry::Item {
                label,
                shortcut,
                action,
                enabled,
                checked,
            } => {
                panel = panel.child(menu_item_row(
                    cx, label, shortcut, action, enabled, checked, 10.,
                ));
            }
            MenuEntry::Submenu { label, key } => {
                let is_open = ide.open_submenu == Some(key);
                panel = panel.child(
                    div()
                        .h(px(24.))
                        .pl(px(10.))
                        .pr_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(rgb(0xd7dae0))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .child(div().w(px(14.)).child(if is_open { "▾" } else { "›" }))
                        .child(div().flex_1().child(label))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                cx.stop_propagation();
                                ide.open_submenu = if ide.open_submenu == Some(key) {
                                    None
                                } else {
                                    Some(key)
                                };
                                cx.notify();
                            }),
                        ),
                );
                if is_open {
                    for sub in submenu_entries(key, ide) {
                        match sub {
                            MenuEntry::Separator => {
                                panel =
                                    panel.child(div().h(px(1.)).mx_2().my_1().bg(rgb(0x3e4451)));
                            }
                            MenuEntry::Item {
                                label,
                                shortcut,
                                action,
                                enabled,
                                checked,
                            } => {
                                panel = panel.child(menu_item_row(
                                    cx, label, shortcut, action, enabled, checked, 28.,
                                ));
                            }
                            MenuEntry::Submenu { .. } => {}
                        }
                    }
                }
            }
        }
    }
    panel.into_any_element()
}

fn main_area(
    ide: &mut RustIde,
    window: &mut Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    let mut layout = div().flex_1().flex().flex_col().overflow_hidden();
    layout = layout.child(menu_bar(ide, cx));
    layout = layout.child(top_bar(ide, cx));
    let mut body = div().flex_1().flex().overflow_hidden();
    if ide.sidebar_open {
        body = body.child(explorer(ide, cx));
    }
    layout = layout.child(body.child(editor_area(ide, window, cx)));
    layout = layout.child(bottom_panel(ide, window, cx));
    if ide.status_bar_open {
        layout = layout.child(status_bar(ide, cx));
    }
    layout.child(modal_overlay(ide, cx))
}

fn explorer(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let root_name = ide
        .root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let mut panel = div()
        .w(px(220.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_r_1()
        .border_color(rgb(0x181a1f))
        .child(
            div()
                .h(px(30.))
                .px_4()
                .flex()
                .items_center()
                .text_xs()
                .text_color(rgb(0x9da5b4))
                .child(ide.i18n.t("explorer.folders").to_owned()),
        )
        .child(
            div()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(rgb(0xe5c07b))
                .child(format!("⌄  {root_name}")),
        );
    if ide.loading {
        panel = panel.child(
            div()
                .px_4()
                .py_2()
                .text_sm()
                .text_color(rgb(0x7f8793))
                .child(ide.i18n.t("explorer.reading").to_owned()),
        );
    }
    for entry in &ide.entries {
        if is_hidden_by_collapsed(ide, &entry.path) {
            continue;
        }
        let depth = entry.relative.components().count().saturating_sub(1);
        let collapsed = ide.collapsed.contains(&entry.path);
        let folder_kind = entry
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let icon_name = if entry.is_dir {
            if folder_kind == "src" {
                "src"
            } else if matches!(folder_kind, "tests" | "test") {
                "tests"
            } else if folder_kind == ".git" {
                "git"
            } else {
                "folder"
            }
        } else {
            icon_key(&entry.path)
        };
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        let selected = ide
            .active_document()
            .is_some_and(|document| document.path == entry.path);
        let row = div()
            .h(px(24.))
            .pl(px(10. + depth as f32 * 12.))
            .pr_2()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(12.))
            .bg(if selected {
                rgb(0x343b48)
            } else {
                rgb(0x21252b)
            })
            .border_l_1()
            .border_color(if depth > 0 {
                rgb(0x343b48)
            } else {
                rgb(0x21252b)
            })
            .text_color(if entry.is_dir {
                rgb(0xe5c07b)
            } else {
                rgb(0xb8bec9)
            })
            .hover(|style| style.bg(rgb(0x353b45)))
            .child(if entry.is_dir {
                if collapsed { "›" } else { "⌄" }
            } else {
                ""
            })
            .child(
                svg()
                    .data(
                        ide_theme::icon(icon_name)
                            .unwrap_or(ide_theme::icon("file").unwrap_or_default()),
                    )
                    .size(px(15.))
                    .text_color(rgb(if entry.is_dir {
                        0x61afef
                    } else {
                        match icon_name {
                            "rust" => 0xdea584,
                            "toml" | "lock" => 0xe5c07b,
                            _ => 0xabb2bf,
                        }
                    }))
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(
                        entry
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string(),
                    ),
            );
        let row = if is_dir {
            row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    if !ide.collapsed.insert(path.clone()) {
                        ide.collapsed.remove(&path);
                    }
                    cx.notify();
                }),
            )
        } else {
            row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| ide.open_file(path.clone(), cx)),
            )
        };
        panel = panel.child(row);
    }
    panel
}

fn is_hidden_by_collapsed(ide: &RustIde, path: &Path) -> bool {
    ide.collapsed
        .iter()
        .any(|collapsed| path != collapsed && path.starts_with(collapsed))
}

fn editor_area(
    ide: &mut RustIde,
    window: &mut Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    let mut area = div()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(0x282c34))
        .track_focus(&ide.focus_handle)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|ide, _, window, cx| window.focus(&ide.focus_handle, cx)),
        )
        .on_key_down(cx.listener(|ide, event, window, cx| ide.handle_key(event, window, cx)));
    if ide.split_view {
        let left_tab = if ide.split_active {
            ide.split_tab
        } else {
            ide.active
        };
        let right_tab = if ide.split_active {
            ide.active
        } else {
            ide.split_tab
        };
        let left_scroll = ide.editor_scroll.clone();
        let right_scroll = ide.split_scroll.clone();
        let left = editor_pane(
            ide,
            window,
            left_tab,
            left_scroll,
            false,
            !ide.split_active,
            cx,
        );
        let right = editor_pane(
            ide,
            window,
            right_tab,
            right_scroll,
            true,
            ide.split_active,
            cx,
        );
        area = area.child(
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .overflow_hidden()
                .child(left)
                .child(div().w(px(1.)).h_full().bg(rgb(0x181a1f)))
                .child(right),
        );
    } else {
        let tab = ide.active;
        let scroll = ide.editor_scroll.clone();
        area = area.child(editor_pane(ide, window, tab, scroll, false, true, cx));
    }
    area.child(hover_popup(ide, window))
}

#[allow(clippy::too_many_arguments)]
fn editor_pane(
    ide: &mut RustIde,
    window: &mut Window,
    tab_index: Option<usize>,
    scroll: UniformListScrollHandle,
    pane_right: bool,
    focused: bool,
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement {
    let mut area = div()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(0x282c34))
        .border_1()
        .border_color(if focused && ide.split_view {
            rgb(0x4b5263)
        } else {
            rgb(0x282c34)
        })
        .track_focus(&ide.focus_handle)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ide, _, window, cx| {
                window.focus(&ide.focus_handle, cx);
                ide.terminal_focused = false;
                if ide.split_view {
                    ide.focus_pane(pane_right, cx);
                }
            }),
        )
        .on_key_down(cx.listener(|ide, event, window, cx| ide.handle_key(event, window, cx)));
    let tab_bar = div()
        .h(px(1.))
        .flex()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_b_1()
        .border_color(rgb(0x181a1f));
    area = area.child(tab_bar);
    let active_binary = tab_index
        .and_then(|index| ide.tabs.get(index))
        .filter(|tab| tab.binary)
        .map(|tab| {
            (
                ide.i18n.t("binary.preview_unavailable").to_owned(),
                tab.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            )
        });
    if let Some((message, file_name)) = active_binary {
        area = area.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(rgb(0x7f8793))
                .child(div().text_size(px(14.)).child(message))
                .child(div().text_xs().text_color(rgb(0x636d83)).child(file_name)),
        );
    } else if tab_index.is_some_and(|index| ide.tabs.get(index).is_some()) {
        let (fold_ranges, folded_lines, hidden, total_lines) = {
            let tab = tab_index
                .and_then(|index| ide.tabs.get_mut(index))
                .expect("pane document checked above");
            tab.ensure_fold_ranges();
            let total_lines = tab.buffer.line_count();
            let fold_ranges = tab.fold_ranges.clone();
            let folded_lines = tab.folded_lines.clone();
            let hidden = hidden_line_ranges(&fold_ranges, &folded_lines);
            (fold_ranges, folded_lines, hidden, total_lines)
        };
        let visible_count = visible_line_count(total_lines, &hidden).max(1);
        let list_hidden = hidden.clone();
        let list_fold_ranges = fold_ranges.clone();
        let list_folded = folded_lines.clone();
        let list_id = if pane_right {
            "editor-scroll-right"
        } else {
            "editor-scroll-left"
        };
        let editor = uniform_list(
            list_id,
            visible_count,
            cx.processor(move |ide, range: Range<usize>, window, cx| {
                let Some(tab_index) = tab_index else {
                    return Vec::new();
                };
                let start_visible = range.start;
                let end_visible = range.end.saturating_sub(1).max(start_visible);
                let start_actual = visible_to_actual_line(start_visible, &list_hidden);
                let end_actual = visible_to_actual_line(end_visible, &list_hidden);
                if let Some(tab) = ide.tabs.get(tab_index) {
                    let last_line = tab.buffer.line_count().saturating_sub(1);
                    let start_line = start_actual.min(last_line) as u32;
                    let end_line = end_actual.min(last_line) as u32;
                    let end_character = tab
                        .buffer
                        .line(end_line as usize)
                        .map_or(0, |line| line.encode_utf16().count())
                        as u32;
                    ide.request_inlay_hints(
                        tab.path.clone(),
                        ide_lsp::Position::new(start_line, 0),
                        ide_lsp::Position::new(end_line, end_character),
                        cx,
                    );
                }
                let Some(tab) = ide.tabs.get(tab_index) else {
                    return Vec::new();
                };
                let active_path = tab.path.clone();
                let gutter_marks = ide
                    .git_gutter
                    .get(&active_path)
                    .cloned()
                    .unwrap_or_default();
                let breakpoints = ide
                    .breakpoints
                    .get(&active_path)
                    .cloned()
                    .unwrap_or_default();
                let execution_line = ide
                    .execution_location
                    .as_ref()
                    .filter(|(path, _)| path == &active_path)
                    .map(|(_, line)| *line);
                let rope = tab.buffer.text();
                let mut diagnostics = if tab.safe_mode() {
                    Vec::new()
                } else {
                    ide.lsp_diagnostics
                        .iter()
                        .filter(|(path, _)| path == &tab.path)
                        .flat_map(|(_, diagnostics)| {
                            diagnostics.iter().map(|diagnostic| {
                                let color = match diagnostic.severity {
                                    Some(severity)
                                        if severity == ide_lsp::DiagnosticSeverity::ERROR =>
                                    {
                                        0xe06c75
                                    }
                                    Some(severity)
                                        if severity == ide_lsp::DiagnosticSeverity::WARNING =>
                                    {
                                        0xe5c07b
                                    }
                                    _ => 0x61afef,
                                };
                                (
                                    diagnostic.range.start.line as usize,
                                    localized_diagnostic(&ide.i18n, diagnostic),
                                    color,
                                )
                            })
                        })
                        .collect::<Vec<_>>()
                };
                if !tab.safe_mode()
                    && tab
                        .path
                        .extension()
                        .is_some_and(|extension| extension == "toml")
                {
                    let text = tab.buffer.to_string();
                    diagnostics.extend(ide_editor::validate_toml(&text).into_iter().map(|error| {
                        let start = byte_offset_position(&text, error.range.start);
                        (start.line as usize, error.message, 0xe06c75)
                    }));
                }
                let mut hints = if ide.inlay_hints_enabled && !tab.safe_mode() {
                    ide.inlay_hints
                        .iter()
                        .filter(|(path, _)| path == &tab.path)
                        .flat_map(|(_, hints)| {
                            hints.iter().map(|hint| {
                                let character = lsp_position_to_char(rope, hint.position);
                                let byte = rope.char_to_byte(character.min(rope.len_chars()));
                                (
                                    hint.position.line as usize,
                                    byte,
                                    ide_lsp::inlay_hint_text(hint),
                                    0x7f8793,
                                )
                            })
                        })
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                if !tab.safe_mode()
                    && let Some((path, line, blame)) = &ide.line_blame
                    && path == &tab.path
                    && ide.completions.is_empty()
                {
                    let target_line = (*line).min(tab.buffer.line_count().saturating_sub(1));
                    let line_start = rope.line_to_byte(target_line);
                    let line_end = line_start
                        + tab
                            .buffer
                            .line(target_line)
                            .map_or(0, |text| text.trim_end_matches(['\r', '\n']).len());
                    hints.push((*line, line_end, blame.clone(), 0x5c6370));
                }
                for dependency in ide
                    .dependencies
                    .iter()
                    .filter(|dependency| !tab.safe_mode() && dependency.path == tab.path)
                {
                    let color = if dependency_is_current(&dependency.required, &dependency.latest) {
                        0x98c379
                    } else {
                        0xe5c07b
                    };
                    let target_line = dependency
                        .line
                        .min(tab.buffer.line_count().saturating_sub(1));
                    let line_start = rope.line_to_byte(target_line);
                    let line_end = line_start
                        + tab
                            .buffer
                            .line(target_line)
                            .map_or(0, |text| text.trim_end_matches(['\r', '\n']).len());
                    hints.push((
                        dependency.line,
                        line_end,
                        format!("{} → {}", dependency.name, dependency.latest),
                        color,
                    ));
                }
                let theme = ide_theme::one_dark_pro();
                let mut annotation_hasher = DefaultHasher::new();
                diagnostics.len().hash(&mut annotation_hasher);
                for (line, message, color) in &diagnostics {
                    line.hash(&mut annotation_hasher);
                    message.hash(&mut annotation_hasher);
                    color.hash(&mut annotation_hasher);
                }
                hints.len().hash(&mut annotation_hasher);
                for (line, byte, hint, color) in &hints {
                    line.hash(&mut annotation_hasher);
                    byte.hash(&mut annotation_hasher);
                    hint.hash(&mut annotation_hasher);
                    color.hash(&mut annotation_hasher);
                }
                let spans = ide
                    .tabs
                    .get_mut(tab_index)
                    .map(|tab| tab.highlight_spans(start_actual..end_actual.saturating_add(1)))
                    .unwrap_or_default();
                let Some(tab) = ide.tabs.get(tab_index) else {
                    return Vec::new();
                };
                let rope = tab.buffer.text();
                let font_size = ide.font_size;
                let line_height = (font_size * 1.7).round();
                let len_chars = rope.len_chars();
                let selection_chars = tab.buffer.selections();
                let selections = selection_chars
                    .iter()
                    .map(|range| {
                        rope.char_to_byte(range.start.min(len_chars))
                            ..rope.char_to_byte(range.end.min(len_chars))
                    })
                    .collect::<Vec<_>>();
                let cursor_bytes = tab
                    .buffer
                    .cursor_positions()
                    .into_iter()
                    .map(|position| rope.char_to_byte(position.min(len_chars)))
                    .collect::<Vec<_>>();
                ide.line_cache.borrow_mut().prepare(LineCacheKey {
                    path: active_path.clone(),
                    revision: tab.revision,
                    font_size_bits: font_size.to_bits(),
                    selections: selection_chars
                        .iter()
                        .map(|range| (range.start, range.end))
                        .collect(),
                    theme: theme_fingerprint(&theme),
                    annotations: annotation_hasher.finish(),
                });
                let font_family = ide.font_family.clone();
                let font = gpui::font(font_family.clone());
                let char_advance = {
                    let font_id = window.text_system().resolve_font(&font);
                    window
                        .text_system()
                        .ch_advance(font_id, px(font_size))
                        .unwrap_or_else(|_| px(font_size * 0.602))
                };
                let mut rows = Vec::with_capacity(range.len());
                for visible_index in range {
                    let line_index = visible_to_actual_line(visible_index, &list_hidden);
                    let line_index = line_index.min(tab.buffer.line_count().saturating_sub(1));
                    let cached = ide.line_cache.borrow().get(line_index);
                    let prepared = if let Some(prepared) = cached {
                        prepared
                    } else {
                        let line = tab.buffer.line(line_index).unwrap_or_default();
                        let visible = line.trim_end_matches(['\r', '\n']);
                        let byte_start = rope.line_to_byte(line_index);
                        let line_end = byte_start + visible.len();
                        let prepared = build_prepared_line(
                            line_index,
                            visible,
                            byte_start,
                            line_end,
                            &spans,
                            &selections,
                            &diagnostics,
                            &hints,
                            theme,
                            &font,
                        );
                        ide.line_cache
                            .borrow_mut()
                            .insert(line_index, prepared.clone());
                        prepared
                    };
                    let mut cursor_columns = cursor_bytes
                        .iter()
                        .filter(|&&cursor_byte| {
                            prepared.line_start <= cursor_byte && cursor_byte <= prepared.line_end
                        })
                        .map(|&cursor_byte| {
                            let code_chars = rope
                                .byte_to_char(cursor_byte)
                                .saturating_sub(rope.byte_to_char(prepared.line_start));
                            let hint_chars = hints
                                .iter()
                                .filter(|(hint_line, byte, ..)| {
                                    *hint_line == line_index
                                        && *byte >= prepared.line_start
                                        && *byte < cursor_byte
                                })
                                .map(|(_, _, hint, _)| hint.chars().count())
                                .sum::<usize>();
                            code_chars + hint_chars
                        })
                        .collect::<Vec<_>>();
                    cursor_columns.sort_unstable();
                    cursor_columns.dedup();
                    let is_cursor_line = !cursor_columns.is_empty();
                    let mut content = div()
                        .relative()
                        .flex()
                        .flex_1()
                        .min_w(px(0.))
                        .whitespace_nowrap()
                        .font_family(font_family.clone())
                        .text_size(px(font_size))
                        .line_height(px(line_height))
                        .child(
                            StyledText::new(prepared.text.clone()).with_runs(prepared.runs.clone()),
                        );
                    for column in cursor_columns {
                        content = content.child(
                            div()
                                .absolute()
                                .left(char_advance * column)
                                .top(px(0.))
                                .text_color(rgb(0xd7dae0))
                                .child("▏"),
                        );
                    }
                    let fold = fold_range_for_line(&list_fold_ranges, line_index);
                    let fold_symbol = if fold.is_some() {
                        if list_folded.contains(&line_index) {
                            "▸"
                        } else {
                            "▾"
                        }
                    } else {
                        " "
                    };
                    let row = div()
                        .id(line_index)
                        .h(px(line_height))
                        .min_h(px(line_height))
                        .flex()
                        .items_center()
                        .font_family("DejaVu Sans Mono")
                        .text_size(px(font_size))
                        .line_height(px(line_height))
                        .bg(if execution_line == Some(line_index + 1) {
                            rgb(0x4b3b20)
                        } else if is_cursor_line {
                            rgb(0x2c313c)
                        } else {
                            rgb(0x282c34)
                        })
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, event, _, cx| {
                                ide.click_line(tab_index, line_index, event, cx)
                            }),
                        )
                        .on_mouse_move(cx.listener(move |ide, event, _, cx| {
                            ide.drag_line(tab_index, line_index, event, cx)
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(RustIde::end_selection))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(RustIde::end_selection))
                        .child(
                            div()
                                .w(px(14.))
                                .text_center()
                                .cursor_pointer()
                                .text_color(if fold.is_some() {
                                    rgb(0x7f8793)
                                } else {
                                    rgb(0x282c34)
                                })
                                .child(fold_symbol)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |ide, _, _, cx| {
                                        if ide.split_view {
                                            ide.focus_pane(pane_right, cx);
                                        }
                                        ide.toggle_fold(tab_index, line_index, cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .w(px(18.))
                                .text_center()
                                .text_color(if breakpoints.contains(&(line_index + 1)) {
                                    rgb(0xe06c75)
                                } else {
                                    rgb(0x636d83)
                                })
                                .child(if breakpoints.contains(&(line_index + 1)) {
                                    "●"
                                } else {
                                    " "
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener({
                                        let path = active_path.clone();
                                        move |ide, _, _, cx| {
                                            ide.toggle_breakpoint(path.clone(), line_index, cx);
                                            cx.stop_propagation();
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div().w(px(3.)).h(px(line_height)).bg(gutter_marks
                                .iter()
                                .find(|(line, _)| *line == line_index + 1)
                                .map_or(rgb(0x282c34), |(_, mark)| match mark {
                                    ide_git::GutterMark::Added => rgb(0x98c379),
                                    ide_git::GutterMark::Modified => rgb(0x61afef),
                                    ide_git::GutterMark::Deleted => rgb(0xe06c75),
                                })),
                        )
                        .child(
                            div()
                                .w(px(35.))
                                .pr_3()
                                .text_right()
                                .text_color(rgb(0x636d83))
                                .child((line_index + 1).to_string()),
                        )
                        .child(content);
                    rows.push(row);
                }
                rows
            }),
        )
        .track_scroll(&scroll)
        .flex_1()
        .min_w(px(0.));
        let mut content_row = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .overflow_hidden()
            .child(editor);
        if ide.minimap_open && focused {
            content_row = content_row.child(minimap(
                ide,
                window,
                tab_index.expect("pane document checked above"),
                &scroll,
                pane_right,
                &hidden,
                cx,
            ));
        }
        area = area.child(content_row);
    } else {
        area = area.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0x7f8793))
                .child(ide.i18n.t("editor.open_hint").to_owned()),
        );
    }
    area = area.child(hover_popup(ide, window));
    area.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn minimap(
    ide: &RustIde,
    window: &Window,
    tab_index: usize,
    scroll: &UniformListScrollHandle,
    pane_right: bool,
    hidden: &[Range<usize>],
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement {
    let Some(tab) = ide.tabs.get(tab_index) else {
        return div().into_any_element();
    };
    let total_lines = tab.buffer.line_count().max(1);
    let viewport = window.viewport_size();
    let editor_height = (f32::from(viewport.height)
        - MENU_BAR_HEIGHT
        - TOP_BAR_HEIGHT
        - EDITOR_TAB_STRIP_HEIGHT
        - if ide.panel_open {
            BOTTOM_PANEL_HEIGHT
        } else {
            0.0
        }
        - if ide.status_bar_open {
            STATUS_BAR_HEIGHT
        } else {
            0.0
        })
    .max(80.0);
    let max_rows = ((editor_height / 2.0).floor() as usize).clamp(1, 320);
    let row_count = total_lines.min(max_rows).max(1);
    let line_height = (ide.font_size * 1.7).round();
    let scroll_y = f32::from(scroll.0.borrow().base_handle.offset().y);
    let top_visible_index = ((-scroll_y) / line_height).max(0.0).floor() as usize;
    let visible_line_count = ((editor_height / line_height).ceil() as usize).max(1);
    let visible_total = if hidden.is_empty() {
        total_lines
    } else {
        visible_line_count_of(total_lines, hidden).max(1)
    };
    let top_visible = top_visible_index.min(visible_total.saturating_sub(1));
    let bottom_visible = (top_visible + visible_line_count).min(visible_total.saturating_sub(1));
    let top_actual = visible_to_actual_line(top_visible, hidden).min(total_lines - 1);
    let bottom_actual = visible_to_actual_line(bottom_visible, hidden).min(total_lines - 1);
    let viewport_top =
        (top_actual as f32 / total_lines as f32 * editor_height).clamp(0.0, editor_height);
    let viewport_height = (((bottom_actual.saturating_sub(top_actual) + 1) as f32
        / total_lines as f32)
        * editor_height)
        .clamp(10.0, editor_height - viewport_top.max(0.0))
        .max(10.0);
    let mut samples = Vec::with_capacity(row_count);
    let mut max_chars = 1usize;
    for row in 0..row_count {
        let line_index = if row_count >= total_lines {
            row
        } else {
            row * total_lines / row_count
        };
        let line = tab.buffer.line(line_index).unwrap_or_default();
        let content = line.trim_end_matches(['\r', '\n']);
        let trimmed = content.trim_start();
        let indent = content
            .chars()
            .count()
            .saturating_sub(trimmed.chars().count());
        let visible_chars = trimmed.chars().count();
        max_chars = max_chars.max(visible_chars);
        let color = if trimmed.starts_with("//") {
            0x5c6370
        } else if trimmed.starts_with("fn ")
            || trimmed.starts_with("pub fn ")
            || trimmed.starts_with("impl ")
            || trimmed.starts_with("struct ")
            || trimmed.starts_with("enum ")
            || trimmed.starts_with("trait ")
        {
            0x61afef
        } else if trimmed.starts_with("use ") || trimmed.starts_with("mod ") {
            0xc678dd
        } else {
            0x7f8793
        };
        samples.push((line_index, indent, visible_chars, color));
    }
    let max_chars = max_chars.clamp(1, 120) as f32;
    let mut panel = div()
        .id("editor-minimap")
        .relative()
        .w(px(84.))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_l_1()
        .border_color(rgb(0x181a1f));
    for (line_index, indent, visible_chars, color) in samples {
        let indent_px = (indent as f32 * 1.0).min(28.0);
        let width = ((visible_chars as f32 / max_chars) * (78.0 - indent_px)).clamp(2.0, 78.0);
        let map_line = line_index;
        panel = panel.child(
            div()
                .w_full()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.minimap_navigate_in(tab_index, pane_right, map_line, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_move(cx.listener(move |ide, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() {
                        ide.minimap_navigate_in(tab_index, pane_right, map_line, cx);
                    }
                }))
                .child(
                    div()
                        .ml(px(2.0 + indent_px))
                        .w(px(width))
                        .h(px(2.))
                        .bg(rgb(color)),
                ),
        );
    }
    panel = panel.child(
        div()
            .absolute()
            .left(px(0.))
            .top(px(viewport_top))
            .w_full()
            .h(px(viewport_height))
            .bg(rgba(0x61afef22))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(0x61afef)),
    );
    panel.into_any_element()
}

fn visible_line_count_of(total_lines: usize, hidden: &[Range<usize>]) -> usize {
    visible_line_count(total_lines, hidden)
}

fn theme_fingerprint(theme: &ide_theme::Theme) -> u64 {
    let mut hasher = DefaultHasher::new();
    theme.background.hash(&mut hasher);
    theme.foreground.hash(&mut hasher);
    theme.panel.hash(&mut hasher);
    theme.accent.hash(&mut hasher);
    theme.keyword.hash(&mut hasher);
    theme.type_color.hash(&mut hasher);
    theme.function.hash(&mut hasher);
    theme.string.hash(&mut hasher);
    theme.number.hash(&mut hasher);
    theme.comment.hash(&mut hasher);
    theme.doc_comment.hash(&mut hasher);
    theme.todo.hash(&mut hasher);
    theme.fixme.hash(&mut hasher);
    theme.question.hash(&mut hasher);
    theme.emphasis.hash(&mut hasher);
    hasher.finish()
}

fn push_text_run(
    runs: &mut Vec<TextRun>,
    text: &str,
    color: u32,
    background: Option<u32>,
    font: &Font,
) {
    if text.is_empty() {
        return;
    }
    let color: gpui::Hsla = rgb(color).into();
    let background: Option<gpui::Hsla> = background.map(|background| rgb(background).into());
    if let Some(last) = runs.last_mut()
        && last.color == color
        && last.background_color == background
    {
        last.len += text.len();
        return;
    }
    runs.push(TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: background,
        underline: None,
        strikethrough: None,
    });
}

#[allow(clippy::too_many_arguments)]
fn build_prepared_line(
    line_index: usize,
    line: &str,
    line_start: usize,
    line_end: usize,
    spans: &[SyntaxSpan],
    selections: &[Range<usize>],
    diagnostics: &[(usize, String, u32)],
    hints: &[(usize, usize, String, u32)],
    theme: ide_theme::Theme,
    font: &Font,
) -> CachedLine {
    let line_hints = hints
        .iter()
        .filter(|(hint_line, _, _, _)| *hint_line == line_index)
        .map(|(_, byte, hint, color)| (*byte, hint.as_str(), *color))
        .collect::<Vec<_>>();
    let first_span = spans.partition_point(|span| span.range.end <= line_start);
    let relevant = spans[first_span..]
        .iter()
        .take_while(|span| span.range.start < line_end)
        .collect::<Vec<_>>();
    let mut boundaries = relevant
        .iter()
        .flat_map(|span| {
            [
                span.range.start.max(line_start),
                span.range.end.min(line_end),
            ]
        })
        .collect::<Vec<_>>();
    boundaries.extend([line_start, line_end]);
    for selection in selections {
        boundaries.push(selection.start.clamp(line_start, line_end));
        boundaries.push(selection.end.clamp(line_start, line_end));
    }
    for (byte, _, _) in &line_hints {
        if *byte >= line_start && *byte < line_end {
            boundaries.push(*byte);
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut text = String::with_capacity(line.len() + 32);
    let mut runs = Vec::new();
    for pair in boundaries.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }
        for (hint_byte, hint, color) in &line_hints {
            if *hint_byte == start && *hint_byte >= line_start && *hint_byte < line_end {
                text.push_str(hint);
                push_text_run(&mut runs, hint, *color, None, font);
            }
        }
        let left = start.saturating_sub(line_start);
        let right = end.saturating_sub(line_start);
        let segment = line.get(left..right).unwrap_or("");
        if segment.is_empty() {
            continue;
        }
        let kind = relevant
            .iter()
            .find(|span| span.range.start <= start && span.range.end >= end)
            .map_or(TokenKind::Plain, |span| span.kind);
        let color = token_color(kind, theme);
        let selected = selections
            .iter()
            .any(|selection| start < selection.end && end > selection.start);
        text.push_str(segment);
        push_text_run(
            &mut runs,
            segment,
            color,
            selected.then_some(0x3e4451),
            font,
        );
    }
    for (diagnostic_line, message, color) in diagnostics {
        if *diagnostic_line == line_index {
            let annotation = format!("  // {message}");
            text.push_str(&annotation);
            push_text_run(&mut runs, &annotation, *color, None, font);
        }
    }
    for (hint_byte, hint, color) in &line_hints {
        if *hint_byte >= line_end {
            let margin = if *color == 0x5c6370 { "     " } else { " " };
            let annotation = format!("{margin}{hint}");
            text.push_str(&annotation);
            push_text_run(&mut runs, &annotation, *color, None, font);
        }
    }
    CachedLine {
        text: SharedString::from(text),
        runs,
        line_start,
        line_end,
    }
}

fn token_color(kind: TokenKind, theme: ide_theme::Theme) -> u32 {
    match kind {
        TokenKind::Keyword => theme.keyword,
        TokenKind::Type => theme.type_color,
        TokenKind::Function => theme.function,
        TokenKind::String => theme.string,
        TokenKind::Number => theme.number,
        TokenKind::Comment => theme.comment,
        TokenKind::DocComment => theme.doc_comment,
        TokenKind::Todo => theme.todo,
        TokenKind::Fixme => theme.fixme,
        TokenKind::Question => theme.question,
        TokenKind::Emphasis => theme.emphasis,
        TokenKind::Plain => theme.foreground,
    }
}

fn status_bar(ide: &RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let location = ide.active_document().map_or_else(
        || {
            format!(
                "{} 1, {} 1",
                ide.i18n.t("status.ln"),
                ide.i18n.t("status.col")
            )
        },
        |tab| {
            let rope = tab.buffer.text();
            let cursor = tab.buffer.cursor().min(rope.len_chars());
            let line = rope.char_to_line(cursor);
            let line_start = rope.line_to_char(line);
            format!(
                "{} {}, {} {}",
                ide.i18n.t("status.ln"),
                line + 1,
                ide.i18n.t("status.col"),
                cursor.saturating_sub(line_start) + 1
            )
        },
    );
    let ra = if ide.lsp_sender.is_some() {
        ide.i18n.t("status.ra_ready").to_owned()
    } else if ide.tool_status.contains("Downloading") {
        ide.i18n.t("status.ra_downloading").to_owned()
    } else {
        ide.i18n.t("status.ra_offline").to_owned()
    };
    let lldb = if ide.debug_sender.is_some() {
        ide.i18n.t("status.lldb_ready").to_owned()
    } else {
        ide.i18n.t("status.lldb_offline").to_owned()
    };
    let language_label = match ide
        .active_document()
        .map(|tab| SourceLanguage::from_path(&tab.path))
    {
        Some(SourceLanguage::Rust) => "Rust".to_owned(),
        Some(SourceLanguage::Toml) => "TOML".to_owned(),
        _ => ide.i18n.t("status.plain_text").to_owned(),
    };
    div()
        .h(px(22.))
        .px_3()
        .flex()
        .items_center()
        .gap_4()
        .bg(rgb(0x21252b))
        .text_xs()
        .text_color(rgb(0xd7dae0))
        .child(
            div()
                .id("status-sidebar-toggle")
                .mr_1()
                .px_1()
                .cursor_pointer()
                .text_color(rgb(0x7f8793))
                .hover(|style| style.text_color(rgb(0xd7dae0)))
                .child("☰")
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.sidebar_open = !ide.sidebar_open;
                    cx.notify();
                })),
        )
        .child(location)
        .child(ra)
        .child(lldb)
        .child(
            div()
                .id("retry-tool-download")
                .px_1()
                .text_size(px(11.))
                .cursor_pointer()
                .text_color(rgb(0xe5c07b))
                .child(if ide.tool_error {
                    ide.i18n.t("status.retry_download").to_owned()
                } else {
                    String::new()
                })
                .on_click(cx.listener(|ide, _, _, cx| ide.retry_toolchain(cx))),
        )
        .child(
            if ide.active_document().is_some_and(|tab| tab.large_file_mode) {
                div()
                    .px_1()
                    .rounded(px(3.))
                    .bg(rgb(0x3e4451))
                    .text_color(rgb(0xe5c07b))
                    .child(ide.i18n.t("editor.large_file").to_owned())
                    .into_any_element()
            } else {
                div().into_any_element()
            },
        )
        .child(div().flex_1())
        .child(format!(
            "{}{}   UTF-8   {}",
            ide.i18n
                .t("status.spaces")
                .trim_end_matches(|character: char| character.is_ascii_digit()),
            ide.tab_size,
            language_label
        ))
}

fn scan_workspace(root: &Path) -> std::io::Result<Vec<TreeEntry>> {
    let mut entries = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some("target" | ".git")))
        .build();
    for result in walker {
        let entry = result.map_err(std::io::Error::other)?;
        let path = entry.path();
        if path == root {
            continue;
        }
        let relative = path.strip_prefix(root).unwrap_or(path).to_path_buf();
        if relative
            .components()
            .any(|component| component.as_os_str() == "target")
        {
            continue;
        }
        let metadata = entry.metadata().map_err(std::io::Error::other)?;
        if metadata.is_dir() || metadata.is_file() {
            entries.push(TreeEntry {
                path: path.to_path_buf(),
                relative,
                is_dir: metadata.is_dir(),
            });
        }
    }
    entries.sort_by(|left, right| {
        natural_cmp(
            &left.relative.to_string_lossy(),
            &right.relative.to_string_lossy(),
        )
    });
    Ok(entries)
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut digits = String::new();
    while let Some(character) = chars.peek().copied() {
        if !character.is_ascii_digit() {
            break;
        }
        digits.push(character);
        chars.next();
    }
    digits
}

fn natural_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let mut left = left.chars().peekable();
    let mut right = right.chars().peekable();
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(lc), Some(rc)) => {
                if lc.is_ascii_digit() && rc.is_ascii_digit() {
                    let lnum = take_digits(&mut left);
                    let rnum = take_digits(&mut right);
                    let ltrim = lnum.trim_start_matches('0');
                    let rtrim = rnum.trim_start_matches('0');
                    let ordering = ltrim
                        .len()
                        .cmp(&rtrim.len())
                        .then_with(|| ltrim.cmp(rtrim))
                        .then_with(|| lnum.len().cmp(&rnum.len()));
                    if ordering != std::cmp::Ordering::Equal {
                        return ordering;
                    }
                } else {
                    let ordering = lc.cmp(&rc);
                    if ordering != std::cmp::Ordering::Equal {
                        return ordering;
                    }
                    left.next();
                    right.next();
                }
            }
        }
    }
}

fn selected_bin(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    if relative.parent()? != Path::new("src/bin") || relative.extension()? != "rs" {
        return None;
    }
    relative.file_stem()?.to_str().map(str::to_owned)
}

fn icon_key(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("rs") => "rust",
        Some("toml") => "toml",
        _ if path.file_name().is_some_and(|name| name == "Cargo.lock") => "lock",
        _ => "file",
    }
}

#[cfg(test)]
fn char_slice(text: &str, range: Range<usize>) -> String {
    text.chars()
        .skip(range.start)
        .take(range.end.saturating_sub(range.start))
        .collect()
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CliArgs {
    root: Option<PathBuf>,
    open_file: Option<PathBuf>,
    restore_session: bool,
    version: bool,
    help: bool,
}

fn parse_cli_args<I>(args: I) -> CliArgs
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let mut parsed = CliArgs {
        root: None,
        open_file: None,
        restore_session: true,
        version: false,
        help: false,
    };
    for arg in args {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--version" | "-V" => parsed.version = true,
            "--help" | "-h" => parsed.help = true,
            _ if text.starts_with('-') => {}
            _ => {
                if parsed.root.is_none() && parsed.open_file.is_none() {
                    let path = PathBuf::from(&arg);
                    parsed.restore_session = false;
                    if path.is_dir() || path.extension().is_none() {
                        parsed.root = Some(path);
                    } else {
                        parsed.open_file = Some(path);
                    }
                }
            }
        }
    }
    parsed
}

fn cli_help_text() -> String {
    format!(
        "RSTX (Rust Text) {}\n\nUso:\n  rstx                 Abre el último workspace restaurando la sesión (Hot Exit)\n  rstx .               Abre el directorio actual como workspace\n  rstx archivo.rs      Abre un archivo en su workspace\n  rstx --version       Muestra la versión\n  rstx --help          Muestra esta ayuda\n\nConfiguración: ~/.config/rstx/config.toml\nSesión:        ~/.local/share/rstx/session.json\n",
        env!("CARGO_PKG_VERSION")
    )
}

fn main() {
    let cli = parse_cli_args(std::env::args_os().skip(1));
    if cli.version {
        println!("rstx {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if cli.help {
        println!("{}", cli_help_text());
        return;
    }
    let toolchain = match DataDirectories::initialize() {
        Ok(toolchain) => toolchain,
        Err(error) => {
            eprintln!("Could not initialize IDE data directories: {error}");
            return;
        }
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let open_file = cli.open_file.map(|file| {
        if file.is_absolute() {
            file
        } else {
            cwd.join(file)
        }
    });
    let root_candidate = if let Some(root) = cli.root {
        if root.is_absolute() {
            root
        } else {
            cwd.join(root)
        }
    } else if let Some(file) = &open_file {
        file.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cwd.clone())
    } else {
        cwd.clone()
    };
    let root = std::fs::canonicalize(&root_candidate).unwrap_or(root_candidate);
    let open_file = open_file.map(|file| std::fs::canonicalize(&file).unwrap_or(file));
    let restore_session = cli.restore_session;
    application()
        .with_assets(ThemeAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            if let Err(error) = cx
                .text_system()
                .add_fonts(vec![Cow::Borrowed(ide_theme::EDITOR_MONO_FONT)])
            {
                eprintln!("Could not register embedded editor font: {error}");
            }
            let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |_, cx| {
                    cx.new(|cx| {
                        RustIde::new(
                            root.clone(),
                            toolchain.clone(),
                            restore_session,
                            open_file.clone(),
                            cx,
                        )
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::{
        COMMANDS, CliArgs, Config, HoverBlock, HoverInline, HoverPopupGeometry, HoverPopupVertical,
        Language, SessionData, SessionTab, SymbolItem, apply_disk_text_edits, apply_text_edits,
        byte_offset_position, char_slice, cli_help_text, command_shortcut, complete_project_paths,
        config_file_path, default_config_text, dependency_is_current, fuzzy_match,
        hover_popup_placement, load_or_create_config, load_session_from, lsp_position_to_char,
        palette_matches, parse_cli_args, parse_hover_inline, parse_hover_markdown, save_config_to,
        save_session_to, scan_workspace, search_workspace, selected_bin, split_hover_tokens,
        string_path_prefix, strip_ansi, symbol_matches,
    };
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, atomic::AtomicBool};

    #[test]
    fn hover_markdown_parses_code_rules_and_paragraphs() {
        let source = "```rust\npub fn demo() -> i32 {\n    1\n}\n```\n\n---\n\nReturns `Result` with [docs](https://example.com).\n\n***\n\nSecond paragraph\nwith wrap.";
        assert_eq!(
            parse_hover_markdown(source),
            vec![
                HoverBlock::Code {
                    language: "rust".to_owned(),
                    code: "pub fn demo() -> i32 {\n    1\n}".to_owned(),
                },
                HoverBlock::Rule,
                HoverBlock::Paragraph(
                    "Returns `Result` with [docs](https://example.com).".to_owned()
                ),
                HoverBlock::Rule,
                HoverBlock::Paragraph("Second paragraph with wrap.".to_owned()),
            ]
        );
        assert_eq!(
            parse_hover_markdown("```\nlet x = 1;\n```"),
            vec![HoverBlock::Code {
                language: String::new(),
                code: "let x = 1;".to_owned(),
            }]
        );
    }

    #[test]
    fn hover_inline_parses_code_links_and_escapes() {
        assert_eq!(
            parse_hover_inline("Use `Result<T>` and [the docs](https://doc.rust-lang.org)."),
            vec![
                HoverInline::Text("Use ".to_owned()),
                HoverInline::Code("Result<T>".to_owned()),
                HoverInline::Text(" and ".to_owned()),
                HoverInline::Link("the docs".to_owned()),
                HoverInline::Text(".".to_owned()),
            ]
        );
        assert_eq!(
            parse_hover_inline(r"literal \`tick\`"),
            vec![HoverInline::Text("literal `tick`".to_owned())]
        );
    }

    #[test]
    fn hover_tokens_preserve_spacing_for_wrapping() {
        assert_eq!(
            split_hover_tokens("Returns the value."),
            vec!["Returns ", "the ", "value."]
        );
        assert_eq!(split_hover_tokens(" of the"), vec![" of ", "the"]);
    }

    #[test]
    fn hover_popup_sits_above_token_and_flips_below_near_top() {
        let geometry = |line: usize, scroll_y: f32, editor_width: f32, local_mouse_x: f32| {
            HoverPopupGeometry {
                line,
                line_height: 22.0,
                scroll_y,
                editor_width,
                editor_height: 800.0,
                local_mouse_x,
                popup_width: 520.0,
                popup_height: 120.0,
            }
        };
        let above = hover_popup_placement(geometry(10, 0.0, 1000.0, 300.0));
        assert_eq!(above.left, 300.0);
        assert_eq!(
            above.vertical,
            HoverPopupVertical::Above {
                bottom_offset: 585.0
            }
        );
        let scrolled = hover_popup_placement(geometry(16, -220.0, 1000.0, 300.0));
        assert_eq!(
            scrolled.vertical,
            HoverPopupVertical::Above {
                bottom_offset: 673.0
            }
        );
        let flipped = hover_popup_placement(geometry(0, 0.0, 1000.0, 300.0));
        assert_eq!(
            flipped.vertical,
            HoverPopupVertical::Below { top_offset: 29.0 }
        );
        let right_edge = hover_popup_placement(geometry(10, 0.0, 1000.0, 990.0));
        assert_eq!(right_edge.left, 472.0);
        let left_edge = hover_popup_placement(geometry(10, 0.0, 400.0, -15.0));
        assert_eq!(left_edge.left, 8.0);
    }

    #[test]
    fn fuzzy_quick_open_matches_ordered_subsequence() {
        assert!(fuzzy_match("crates/ide-editor/src/lib.rs", "iesr"));
        assert!(!fuzzy_match("Cargo.toml", "ctz"));
    }

    #[test]
    fn lsp_utf16_columns_map_to_ropey_character_indices() {
        let text = ropey::Rope::from_str("a🦀b\nx");
        assert_eq!(lsp_position_to_char(&text, ide_lsp::Position::new(0, 3)), 2);
        assert_eq!(lsp_position_to_char(&text, ide_lsp::Position::new(1, 1)), 5);
    }

    #[test]
    fn byte_offsets_map_to_utf16_lsp_columns() {
        let source = "🦀x\ny";
        assert_eq!(
            byte_offset_position(source, 4),
            ide_lsp::Position::new(0, 2)
        );
        assert_eq!(
            byte_offset_position(source, source.len()),
            ide_lsp::Position::new(1, 1)
        );
    }

    #[test]
    fn source_bin_paths_select_the_matching_cargo_target() {
        let root = Path::new("/workspace");
        assert_eq!(
            selected_bin(root, Path::new("/workspace/src/bin/ejercicio_20.rs")),
            Some("ejercicio_20".to_owned())
        );
        assert_eq!(
            selected_bin(root, Path::new("/workspace/src/main.rs")),
            None
        );
    }

    #[test]
    fn workspace_text_edits_apply_in_utf16_coordinates() {
        let source = "a🦀b\nold\n";
        let edits = vec![
            ide_lsp::TextEdit {
                range: ide_lsp::Range::new(
                    ide_lsp::Position::new(0, 3),
                    ide_lsp::Position::new(0, 4),
                ),
                new_text: "c".to_owned(),
            },
            ide_lsp::TextEdit {
                range: ide_lsp::Range::new(
                    ide_lsp::Position::new(1, 0),
                    ide_lsp::Position::new(1, 3),
                ),
                new_text: "new".to_owned(),
            },
        ];
        assert_eq!(apply_text_edits(source, &edits), "a🦀c\nnew\n");
    }

    #[test]
    fn disk_workspace_edits_update_multiple_files_and_leave_inputs_unchanged_on_prepare_failure() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rstx-workspace-edit-{nonce}"));
        std::fs::create_dir_all(&root).expect("temporary workspace");
        let first = root.join("a.rs");
        let second = root.join("b.rs");
        std::fs::write(&first, "fn first() {}\n").expect("first file");
        std::fs::write(&second, "fn other() {}\n").expect("second file");
        let edit = |replacement: &str| ide_lsp::TextEdit {
            range: ide_lsp::Range::new(ide_lsp::Position::new(0, 3), ide_lsp::Position::new(0, 8)),
            new_text: replacement.to_owned(),
        };
        let edits = [
            (first.clone(), vec![edit("alpha")]),
            (second.clone(), vec![edit("bravo")]),
        ]
        .into_iter()
        .collect();
        apply_disk_text_edits(&edits).expect("all file edits should commit");
        assert_eq!(
            std::fs::read_to_string(&first).expect("first updated"),
            "fn alpha() {}\n"
        );
        assert_eq!(
            std::fs::read_to_string(&second).expect("second updated"),
            "fn bravo() {}\n"
        );

        std::fs::write(&first, "fn first() {}\n").expect("restore first file");
        let missing = root.join("missing.rs");
        let failing = [
            (first.clone(), vec![edit("alpha")]),
            (missing, vec![edit("bravo")]),
        ]
        .into_iter()
        .collect();
        assert!(apply_disk_text_edits(&failing).is_err());
        assert_eq!(
            std::fs::read_to_string(&first).expect("first unchanged"),
            "fn first() {}\n"
        );
        std::fs::remove_dir_all(root).expect("remove temporary workspace");
    }

    #[test]
    fn dependency_requirement_detects_newer_compatible_versions() {
        assert!(dependency_is_current("^1.2", "1.9.0"));
        assert!(!dependency_is_current("^1.2", "2.0.0"));
        assert!(dependency_is_current("*", "0.1.0"));
    }

    #[test]
    fn command_palette_filters_actions_and_shortcuts_fuzzily() {
        let matches = COMMANDS
            .iter()
            .filter(|command| palette_matches(command, "fmt"))
            .copied()
            .collect::<Vec<_>>();
        assert!(matches.contains(&"Format: rustfmt"));
        assert!(matches.contains(&"Edit: Format Document"));
        let shortcuts = COMMANDS
            .iter()
            .filter(|command| palette_matches(command, "ctrl+shift+d"))
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(shortcuts, vec!["Edit: Duplicate Line"]);
        assert_eq!(command_shortcut("Edit: Rename Symbol"), "F2");
    }

    #[test]
    fn goto_symbol_filters_by_name_and_kind() {
        let symbols = vec![
            SymbolItem {
                name: "load_config".to_owned(),
                kind: "fn".to_owned(),
                line: 10,
            },
            SymbolItem {
                name: "Config".to_owned(),
                kind: "struct".to_owned(),
                line: 2,
            },
            SymbolItem {
                name: "save_session".to_owned(),
                kind: "fn".to_owned(),
                line: 20,
            },
        ];
        let by_name = symbols
            .iter()
            .filter(|symbol| symbol_matches(symbol, "ldcfg"))
            .map(|symbol| symbol.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(by_name, vec!["load_config"]);
        let by_kind = symbols
            .iter()
            .filter(|symbol| symbol_matches(symbol, "struct"))
            .map(|symbol| symbol.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(by_kind, vec!["Config"]);
        assert!(
            symbols
                .iter()
                .filter(|symbol| symbol_matches(symbol, "ss"))
                .count()
                >= 1
        );
    }

    #[test]
    fn session_round_trip_preserves_tabs_drafts_cursors_and_split() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rstx-session-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create session dir");
        let path = dir.join("session.json");
        let session = SessionData {
            tabs: vec![
                SessionTab {
                    path: PathBuf::from("/workspace/src/main.rs"),
                    draft: Some("fn draft() {}\n".to_owned()),
                    cursors: vec![0, 5, 12],
                    primary_cursor: 5,
                },
                SessionTab {
                    path: PathBuf::from("/workspace/src/lib.rs"),
                    draft: None,
                    cursors: vec![3],
                    primary_cursor: 3,
                },
            ],
            active: Some(1),
            split_view: true,
            split_active: true,
            split_tab: Some(0),
            scroll_line: 42,
            split_scroll_line: 7,
        };
        save_session_to(&path, &session).expect("save session");
        let loaded = load_session_from(&path).expect("load session");
        assert_eq!(loaded, session);
        assert_eq!(loaded.tabs[0].draft.as_deref(), Some("fn draft() {}\n"));
        assert_eq!(loaded.tabs[0].cursors, vec![0, 5, 12]);
        assert!(loaded.split_view && loaded.split_active);
        assert_eq!(loaded.scroll_line, 42);
        assert!(load_session_from(&dir.join("missing.json")).is_none());
        std::fs::remove_dir_all(&dir).expect("remove session dir");
    }

    #[test]
    fn ansi_escape_stripping_keeps_plain_terminal_text() {
        assert_eq!(
            strip_ansi("\x1b[31mred\x1b[0m\r\nnext\x1b]0;title\x07\x1b[1;32mok"),
            "red\nnextok"
        );
        assert_eq!(strip_ansi("\x1b(Bplain"), "plain");
    }

    #[test]
    fn config_default_is_created_and_round_trips() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rstx-config-{}-{nonce}", std::process::id()));
        let path = dir.join("nested").join("config.toml");
        let created = load_or_create_config(&path);
        assert!(path.exists());
        assert_eq!(created, Config::default());
        assert_eq!(created.font_family, "DejaVu Sans Mono");
        assert_eq!(created.font_size, 13.0);
        assert_eq!(created.tab_size, 4);
        assert!(created.format_on_save);
        assert!(!created.show_minimap);
        assert!(!created.word_wrap);
        let text = std::fs::read_to_string(&path).expect("read default config");
        assert!(text.contains("font_family = \"DejaVu Sans Mono\""));
        let updated = Config {
            font_family: "Fira Code".to_owned(),
            font_size: 16.0,
            tab_size: 2,
            language: Language::En,
            theme: "one-dark-pro".to_owned(),
            format_on_save: false,
            show_minimap: true,
            word_wrap: true,
        };
        save_config_to(&path, &updated).expect("save config");
        assert_eq!(load_or_create_config(&path), updated);
        let partial: Config = toml::from_str("font_size = 18.0\nword_wrap = true\n")
            .expect("partial config uses defaults");
        assert_eq!(partial.font_size, 18.0);
        assert!(partial.word_wrap);
        assert_eq!(partial.tab_size, 4);
        assert_eq!(partial.language, Language::Es);
        assert!(default_config_text().contains("tab_size = 4"));
        assert!(config_file_path().ends_with(".config/rstx/config.toml"));
        let invalid = dir.join("invalid.toml");
        std::fs::write(&invalid, "font_size = [broken").expect("write invalid config");
        assert_eq!(load_or_create_config(&invalid), Config::default());
        std::fs::remove_dir_all(&dir).expect("remove config dir");
    }

    #[test]
    fn cli_arguments_parse_workspace_file_version_and_help() {
        let empty = parse_cli_args(Vec::<OsString>::new());
        assert_eq!(
            empty,
            CliArgs {
                root: None,
                open_file: None,
                restore_session: true,
                version: false,
                help: false,
            }
        );
        let workspace = parse_cli_args([OsString::from(".")]);
        assert_eq!(workspace.root, Some(PathBuf::from(".")));
        assert!(workspace.open_file.is_none());
        assert!(!workspace.restore_session);
        let file = parse_cli_args([OsString::from("archivo.rs")]);
        assert_eq!(file.open_file, Some(PathBuf::from("archivo.rs")));
        assert!(file.root.is_none());
        assert!(!file.restore_session);
        let version = parse_cli_args([OsString::from("--version")]);
        assert!(version.version && !version.help && version.restore_session);
        let help = parse_cli_args([OsString::from("--help")]);
        assert!(help.help && !help.version);
        let text = cli_help_text();
        assert!(text.contains("rstx archivo.rs"));
        assert!(text.contains("~/.config/rstx/config.toml"));
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn path_completion_detects_string_literal_and_lists_project_paths() {
        assert_eq!(
            string_path_prefix("include_str!(\"src/ma"),
            Some((14, "src/ma".to_owned()))
        );
        let prefix = "include_str!(\"src/ma";
        let start = string_path_prefix(prefix).expect("string path prefix").0;
        assert_eq!(
            format!("{}src/main.rs", char_slice(prefix, 0..start)),
            "include_str!(\"src/main.rs"
        );
        assert_eq!(string_path_prefix("let x = 7;"), None);
        let root = std::env::temp_dir().join(format!("rustlangide-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("create source dir");
        std::fs::write(root.join("src/main.rs"), "").expect("create source file");
        std::fs::write(root.join("src/manifest.txt"), "").expect("create matching file");
        std::fs::write(root.join("src/blocked.txt"), "").expect("create ignored file");
        std::fs::write(root.join(".gitignore"), "src/blocked.txt\ntarget/\n")
            .expect("write ignore rules");
        let matches = complete_project_paths(&root, &root.join("src/main.rs"), "ma", 0);
        assert!(matches.contains(&"manifest.txt".to_owned()));
        let ignored = complete_project_paths(&root, &root.join("src/main.rs"), "bl", 0);
        assert!(ignored.is_empty());
        std::fs::remove_dir_all(root).expect("remove temporary directory");
    }

    #[test]
    fn global_search_respects_ignore_rules_and_skips_large_files() {
        let root = std::env::temp_dir().join(format!("rustlangide-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("target")).expect("target directory");
        std::fs::write(root.join(".gitignore"), "ignored.rs\ntarget/\n").expect("ignore rules");
        std::fs::write(root.join("small.rs"), "needle here\n").expect("small file");
        std::fs::write(root.join("ignored.rs"), "needle hidden\n").expect("ignored file");
        std::fs::write(root.join("target/generated.rs"), "needle generated\n")
            .expect("generated file");
        std::fs::write(
            root.join("large.rs"),
            format!("{}needle\n", "x".repeat(2 * 1024 * 1024)),
        )
        .expect("large file");
        let results = search_workspace(&root, "needle", Arc::new(AtomicBool::new(false)));
        assert_eq!(results.len(), 1);
        assert!(results[0].0.ends_with("small.rs"));
        std::fs::remove_dir_all(root).expect("remove temporary workspace");
    }

    #[test]
    fn global_search_stops_when_cancelled() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rustlangide-search-cancel-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create search directory");
        std::fs::write(root.join("small.rs"), "needle here\n").expect("write searchable file");
        let cancel = Arc::new(AtomicBool::new(true));
        let results = search_workspace(&root, "needle", cancel);
        assert!(results.is_empty());
        std::fs::remove_dir_all(root).expect("remove temporary workspace");
    }

    #[test]
    fn explorer_respects_gitignore_and_prunes_target() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("rustlangide-scan-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).expect("create source directory");
        std::fs::create_dir_all(root.join("target/debug")).expect("create target directory");
        std::fs::write(root.join(".gitignore"), "ignored.rs\n").expect("write ignore rules");
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write source");
        std::fs::write(root.join("ignored.rs"), "ignored").expect("write ignored source");
        std::fs::write(root.join("target/debug/generated.rs"), "generated")
            .expect("write target source");
        std::fs::write(root.join("src/lib.rs"), "pub fn visible_search_term() {}\n")
            .expect("write searchable source");

        let entries = scan_workspace(&root).expect("scan workspace");
        let relative = entries
            .iter()
            .map(|entry| entry.relative.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert!(relative.contains(&"src/main.rs".to_owned()));
        assert!(!relative.contains(&"ignored.rs".to_owned()));
        assert!(!relative.iter().any(|path| path.starts_with("target/")));
        let results = search_workspace(
            &root,
            "visible_search_term",
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1, 1);
        std::fs::remove_dir_all(root).expect("remove test workspace");
    }
}
