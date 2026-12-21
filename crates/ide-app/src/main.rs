use std::{
    borrow::Cow,
    collections::HashSet,
    future::Future,
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    App, AppContext, Bounds, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, QuitMode, Render, TaskExt, Window,
    WindowBounds, WindowControlArea, WindowOptions, div, prelude::*, px, rgb, size, svg,
    uniform_list,
};
use gpui::{AssetSource, SharedString};
use gpui_platform::application;
use ide_cargo::{CargoAction, CargoDiagnostic, CargoEvent};
use ide_editor::{EditorBuffer, SourceLanguage, SyntaxDocument, SyntaxSpan, TokenKind};
use ide_lsp::LspClient;
use ide_toolchain::{DataDirectories, install_codelldb, install_rust_analyzer};
use ignore::WalkBuilder;

#[derive(Clone, Debug)]
struct TreeEntry {
    path: PathBuf,
    relative: PathBuf,
    is_dir: bool,
}

struct OpenDocument {
    path: PathBuf,
    buffer: EditorBuffer,
    syntax: SyntaxDocument,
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
    completions: Vec<String>,
    completion_index: usize,
    lsp_diagnostics: Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
    search_results: Vec<SearchResult>,
    search_generation: u64,
    pending_line: Option<(PathBuf, usize)>,
    debug_sender: Option<tokio::sync::mpsc::UnboundedSender<DebugCommand>>,
    debug_status: String,
    breakpoints: std::collections::HashMap<PathBuf, HashSet<usize>>,
    debug_stack: Vec<String>,
    debug_variables: Vec<String>,
    execution_location: Option<(PathBuf, usize)>,
    completion_generation: u64,
    command_index: usize,
    quick_fixes: Vec<ide_lsp::QuickFix>,
    inlay_hints: Vec<(PathBuf, Vec<ide_lsp::InlayHint>)>,
    hover_text: Option<String>,
    line_blame: Option<(PathBuf, usize, String)>,
    dependencies: Vec<DependencyStatus>,
    path_completions: Vec<String>,
    path_completion_generation: u64,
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
    Vec<String>,
    Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>,
    Vec<ide_lsp::InlayHint>,
);
type RenderAnnotations<'a> = (&'a [(&'a str, u32)], &'a [(&'a str, u32)]);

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
        text: String,
    },
    Save {
        path: PathBuf,
        text: String,
    },
    Complete {
        path: PathBuf,
        position: ide_lsp::Position,
        end_line: u32,
        end_character: u32,
        reply: tokio::sync::oneshot::Sender<LspCompletionResult>,
    },
    Definition {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Option<(PathBuf, usize)>>,
    },
    CodeActions {
        path: PathBuf,
        position: ide_lsp::Position,
        diagnostics: Vec<ide_lsp::Diagnostic>,
        reply: tokio::sync::oneshot::Sender<Vec<ide_lsp::QuickFix>>,
    },
    Hover {
        path: PathBuf,
        position: ide_lsp::Position,
        reply: tokio::sync::oneshot::Sender<Option<String>>,
    },
}

enum DebugCommand {
    Start {
        root: PathBuf,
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
    Search,
    Commands,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PanelTab {
    #[default]
    Output,
    Problems,
    Debug,
}

const COMMANDS: &[&str] = &[
    "Cargo: Run",
    "Cargo: Test",
    "Cargo: Check",
    "Cargo: Clippy",
    "Format: rustfmt",
    "Tools: Retry Downloads",
    "LSP: Restart Server",
    "View: Toggle Output Panel",
    "View: Show Problems",
    "View: Show Debug Console",
    "Debug: Start",
    "Debug: Continue",
    "Debug: Step Over",
    "Debug: Step Into",
    "Debug: Step Out",
    "Debug: Stop",
];

impl RustIde {
    fn new(root: PathBuf, toolchain: DataDirectories, cx: &mut Context<Self>) -> Self {
        let ide = Self {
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
            completions: Vec::new(),
            completion_index: 0,
            lsp_diagnostics: Vec::new(),
            search_results: Vec::new(),
            search_generation: 0,
            pending_line: None,
            debug_sender: None,
            debug_status: "Debugger unavailable".to_owned(),
            breakpoints: std::collections::HashMap::new(),
            debug_stack: Vec::new(),
            debug_variables: Vec::new(),
            execution_location: None,
            completion_generation: 0,
            command_index: 0,
            quick_fixes: Vec::new(),
            inlay_hints: Vec::new(),
            hover_text: None,
            line_blame: None,
            dependencies: Vec::new(),
            path_completions: Vec::new(),
            path_completion_generation: 0,
        };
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
                        ide.tool_status = format!("rust-analyzer: {}", path.display());
                        ide.tool_error = false;
                        let root = ide.root.clone();
                        let (sender, mut receiver) =
                            tokio::sync::mpsc::unbounded_channel::<LspCommand>();
                        ide.lsp_sender = Some(sender);
                        let (updates, mut update_receiver) = tokio::sync::mpsc::unbounded_channel::<Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)>>();
                        cx.spawn(async move |this, cx| {
                            while let Some(batch) = update_receiver.recv().await {
                                this.update(cx, |ide, cx| {
                                    for (path, diagnostics) in batch {
                                        ide.lsp_diagnostics.retain(|(old_path, _)| old_path != &path);
                                        ide.lsp_diagnostics.push((path, diagnostics));
                                    }
                                    cx.notify();
                                }).ok();
                            }
                        }).detach();
                        let opened = ide
                            .tabs
                            .iter()
                            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
                            .collect::<Vec<_>>();
                        for (file, contents) in opened {
                            if let Some(sender) = &ide.lsp_sender {
                                let _ = sender.send(LspCommand::Open {
                                    path: file,
                                    text: contents,
                                });
                            }
                        }
                        let server_path = path.clone();
                        let actor_task = cx.background_spawn(async move {
                            run_tokio_runtime(async move {
                            let client = LspClient::spawn(&server_path, &root).await;
                            let Ok(mut client) = client else {
                                return;
                            };
                            let mut version = 1_i32;
                            let mut server_alive = true;
                            loop {
                                let command = tokio::select! {
                                    command = receiver.recv() => command,
                                    result = client.poll_notification(), if server_alive => {
                                        if result.is_err() { server_alive = false; continue; }
                                        let diagnostics = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                                        let _ = updates.send(diagnostics);
                                        continue;
                                    }
                                };
                                let Some(command) = command else { break; };
                                match command {
                                    LspCommand::Restart { documents } => {
                                        if client.restart(&server_path, &root).await.is_err() {
                                            break;
                                        }
                                        server_alive = true;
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
                                                let _ = client
                                                    .did_open(&uri, language, 1, &contents)
                                                    .await;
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
                                    LspCommand::Change { path, text } => {
                                        if let Ok(uri) = ide_lsp::file_uri(&path) {
                                            version += 1;
                                            let _ = client.did_change(&uri, version, &text).await;
                                        }
                                    }
                                    LspCommand::Save { path, text } => {
                                        if let Ok(uri) = ide_lsp::file_uri(&path) {
                                            let _ = client.did_save(&uri, Some(&text)).await;
                                        }
                                    }
                                    LspCommand::Complete {
                                        path,
                                        position,
                                        end_line,
                                        end_character,
                                        reply,
                                    } => {
                                        let labels = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                            client
                                                .completion(&uri, position)
                                                .await
                                                .map(ide_lsp::completion_labels)
                                                .unwrap_or_default()
                                        } else {
                                            Vec::new()
                                        };
                                        let diagnostics = client
                                            .take_diagnostics()
                                            .into_iter()
                                            .filter_map(|(uri, diagnostics)| {
                                                ide_lsp::uri_path(&uri)
                                                    .map(|path| (path, diagnostics))
                                            })
                                            .collect();
                                        let hints = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                            client
                                                .inlay_hints(
                                                    &uri,
                                                    ide_lsp::Position::new(0, 0),
                                                    ide_lsp::Position::new(end_line, end_character),
                                                )
                                                .await
                                                .unwrap_or_default()
                                        } else {
                                            Vec::new()
                                        };
                                        let _ = reply.send((labels, diagnostics, hints));
                                    }
                                    LspCommand::Definition {
                                        path,
                                        position,
                                        reply,
                                    } => {
                                        let location = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                            client
                                                .definition(&uri, position)
                                                .await
                                                .ok()
                                                .flatten()
                                                .and_then(|response| {
                                                    ide_lsp::definition_path_line(Some(response))
                                                })
                                        } else {
                                            None
                                        };
                                        let _ = reply.send(location);
                                    }
                                    LspCommand::CodeActions {
                                        path,
                                        position,
                                        diagnostics,
                                        reply,
                                    } => {
                                        let fixes = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                            client
                                                .code_actions(&uri, position, position, diagnostics)
                                                .await
                                                .ok()
                                                .flatten()
                                                .map(ide_lsp::quick_fixes)
                                                .unwrap_or_default()
                                        } else {
                                            Vec::new()
                                        };
                                        let _ = reply.send(fixes);
                                    }
                                    LspCommand::Hover {
                                        path,
                                        position,
                                        reply,
                                    } => {
                                        let text = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                            client
                                                .hover(&uri, position)
                                                .await
                                                .ok()
                                                .flatten()
                                                .and_then(|hover| ide_lsp::hover_text(Some(hover)))
                                        } else {
                                            None
                                        };
                                        let _ = reply.send(text);
                                    }
                                }
                                let diagnostics: Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)> = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                                if !diagnostics.is_empty() { let _ = updates.send(diagnostics); }
                            }
                            })
                        });
                        actor_task.detach();
                    }
                    Err(error) => {
                        ide.tool_status = format!("Tool download failed: {error}");
                        ide.tool_error = true;
                    }
                }
                match debugger {
                    Ok(path) => {
                        ide.debug_status = format!("CodeLLDB: {}", path.display());
                        let (sender, mut receiver) =
                            tokio::sync::mpsc::unbounded_channel::<DebugCommand>();
                        ide.debug_sender = Some(sender);
                        let debug_task = cx.background_spawn(async move {
                            run_tokio_runtime(async move {
                            let mut adapter: Option<ide_dap::DebugAdapter> = None;
                            while let Some(command) = receiver.recv().await {
                                match command {
                                    DebugCommand::Start {
                                        root,
                                        breakpoints,
                                        reply,
                                    } => {
                                        let result = async {
                                            let program = ide_cargo::build_executable(&root)
                                                .await
                                                .map_err(|error| error.to_string())?;
                                            let mut session = ide_dap::DebugAdapter::spawn(&path)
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
                                        if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) { adapter = None; }
                                        let _ = reply.send(result);
                                    }
                                    DebugCommand::Continue(reply) => {
                                        if let Some(session) = &mut adapter
                                            && let Ok(Some(thread)) =
                                                session.first_thread_id().await
                                        {
                                            let result = session
                                                .continue_execution(thread)
                                                .await
                                                .map_err(|error| error.to_string());
                                            let result = match result {
                                                Ok(_) => {
                                                    wait_for_debug_snapshot(session).await
                                                }
                                                Err(error) => Err(error),
                                            };
                                            if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) { adapter = None; }
                                            let _ = reply.send(result);
                                        }
                                    }
                                    DebugCommand::Next(reply) => {
                                        if let Some(session) = &mut adapter
                                            && let Ok(Some(thread)) =
                                                session.first_thread_id().await
                                        {
                                            let result = session
                                                .next(thread)
                                                .await
                                                .map_err(|error| error.to_string());
                                            let result = match result {
                                                Ok(_) => {
                                                    wait_for_debug_snapshot(session).await
                                                }
                                                Err(error) => Err(error),
                                            };
                                            if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) { adapter = None; }
                                            let _ = reply.send(result);
                                        }
                                    }
                                    DebugCommand::StepIn(reply) => {
                                        if let Some(session) = &mut adapter
                                            && let Ok(Some(thread)) =
                                                session.first_thread_id().await
                                        {
                                            let result = session
                                                .step_in(thread)
                                                .await
                                                .map_err(|error| error.to_string());
                                            let result = match result {
                                                Ok(_) => {
                                                    wait_for_debug_snapshot(session).await
                                                }
                                                Err(error) => Err(error),
                                            };
                                            if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) { adapter = None; }
                                            let _ = reply.send(result);
                                        }
                                    }
                                    DebugCommand::StepOut(reply) => {
                                        if let Some(session) = &mut adapter
                                            && let Ok(Some(thread)) =
                                                session.first_thread_id().await
                                        {
                                            let result = session
                                                .step_out(thread)
                                                .await
                                                .map_err(|error| error.to_string());
                                            let result = match result {
                                                Ok(_) => {
                                                    wait_for_debug_snapshot(session).await
                                                }
                                                Err(error) => Err(error),
                                            };
                                            if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) { adapter = None; }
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
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            self.active = Some(index);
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
            cx.notify();
            return;
        }
        self.status = format!(
            "Opening {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let read_path = path.clone();
        let read = cx.background_spawn(async move { std::fs::read_to_string(&read_path) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |ide, cx| match result {
                Ok(text) => {
                    let language = SourceLanguage::from_path(&path);
                    match SyntaxDocument::new(language, &text) {
                        Ok(syntax) => {
                            ide.tabs.push(OpenDocument {
                                path: path.clone(),
                                buffer: EditorBuffer::new(&text),
                                syntax,
                            });
                            if path.file_name().is_some_and(|name| name == "Cargo.toml") {
                                ide.load_dependency_status(&path, &text, cx);
                            }
                            if let Some(sender) = &ide.lsp_sender {
                                let _ = sender.send(LspCommand::Open {
                                    path: path.clone(),
                                    text: text.clone(),
                                });
                            }
                            ide.active = Some(ide.tabs.len() - 1);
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

    fn save_active(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let content = tab.buffer.to_string();
        let save = cx.background_spawn(async move {
            std::fs::write(&path, &content)?;
            let format_status = if path.extension().is_some_and(|extension| extension == "rs") {
                match std::process::Command::new("rustfmt")
                    .args(["--edition", "2024"])
                    .arg(&path)
                    .current_dir(path.parent().unwrap_or(Path::new(".")))
                    .status()
                {
                    Ok(status) if status.success() => "formatted",
                    Ok(_) => "format failed",
                    Err(_) => "rustfmt unavailable",
                }
            } else {
                "not applicable"
            };
            let text = std::fs::read_to_string(&path)?;
            Ok::<_, std::io::Error>((path, text, format_status, content))
        });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok((path, text, format_status, original)) => {
                        let unchanged =
                            if let Some(tab) = ide.tabs.iter_mut().find(|tab| tab.path == path) {
                                if tab.buffer.to_string() == original {
                                    let old = tab.buffer.to_string();
                                    let change =
                                        tab.buffer.replace(0..tab.buffer.text().len_chars(), &text);
                                    tab.syntax.update(&old, &text, &change);
                                    tab.buffer.mark_saved();
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                        ide.status = format!(
                            "Saved {} ({format_status})",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                        );
                        if unchanged && let Some(sender) = &ide.lsp_sender {
                            let _ = sender.send(LspCommand::Save { path, text });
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
                        ide.tool_status = if ide.lsp_sender.is_none() || ide.debug_sender.is_none()
                        {
                            "Tools installed; restart RustlangIDE to activate them".to_owned()
                        } else {
                            format!(
                                "Tools ready: {}, {}",
                                analyzer.display(),
                                debugger.display()
                            )
                        };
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
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                ide_cargo::run(action, &root, move |event| {
                    let _ = sender.send(event);
                })
                .await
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
        self.modal = Some(modal);
        self.query.clear();
        self.search_results.clear();
        self.command_index = 0;
    }

    fn execute_palette_command(&mut self, cx: &mut Context<Self>) {
        let Some(command) = COMMANDS
            .iter()
            .filter(|command| fuzzy_match(command, &self.query.to_lowercase()))
            .nth(self.command_index)
            .copied()
        else {
            return;
        };
        self.modal = None;
        match command {
            "Cargo: Run" => self.run_cargo(CargoAction::Run, cx),
            "Cargo: Test" => self.run_cargo(CargoAction::Test, cx),
            "Cargo: Check" => {
                self.panel_tab = PanelTab::Problems;
                self.run_cargo(CargoAction::Check, cx)
            }
            "Cargo: Clippy" => self.run_cargo(CargoAction::Clippy, cx),
            "Format: rustfmt" => self.run_cargo(CargoAction::Fmt, cx),
            "Tools: Retry Downloads" => self.retry_toolchain(cx),
            "LSP: Restart Server" => self.restart_lsp(cx),
            "View: Toggle Output Panel" => self.panel_open = !self.panel_open,
            "View: Show Problems" => {
                self.panel_open = true;
                self.panel_tab = PanelTab::Problems;
            }
            "View: Show Debug Console" => {
                self.panel_open = true;
                self.panel_tab = PanelTab::Debug;
            }
            "Debug: Start" => self.start_debug(cx),
            "Debug: Continue" => self.run_debug_step(DebugButton::Continue, cx),
            "Debug: Step Over" => self.run_debug_step(DebugButton::Next, cx),
            "Debug: Step Into" => self.run_debug_step(DebugButton::StepIn, cx),
            "Debug: Step Out" => self.run_debug_step(DebugButton::StepOut, cx),
            "Debug: Stop" => {
                self.debug_command(DebugCommand::Stop, cx);
                self.debug_status = "Debugger stopped".to_owned();
            }
            _ => {}
        }
        cx.notify();
    }

    fn open_file_at(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        self.pending_line = Some((path.clone(), line.saturating_sub(1)));
        self.modal = None;
        self.open_file(path, cx);
    }

    fn update_search(&mut self, cx: &mut Context<Self>) {
        if self.modal != Some(Modal::Search) {
            return;
        }
        self.search_generation += 1;
        let generation = self.search_generation;
        let root = self.root.clone();
        let query = self.query.to_lowercase();
        let task = cx.background_spawn(async move { search_workspace(&root, &query) });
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

    fn edit_active(&mut self, replacement: &str) {
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        let old = tab.buffer.to_string();
        let change = tab.buffer.replace_selection(replacement);
        let new = tab.buffer.to_string();
        tab.syntax.update(&old, &new, &change);
    }

    fn sync_lsp(&mut self, cx: &mut Context<Self>, request_completion: bool) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let text = tab.buffer.to_string();
        let cursor = tab.buffer.cursor();
        let end_line = tab.buffer.line_count().saturating_sub(1) as u32;
        let end_character = tab
            .buffer
            .line(tab.buffer.line_count().saturating_sub(1))
            .map_or(0, |line| line.encode_utf16().count()) as u32;
        let prefix = tab.buffer.text().slice(..cursor).to_string();
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
        let character = prefix
            .rsplit('\n')
            .next()
            .map_or(0, |tail| tail.encode_utf16().count()) as u32;
        self.update_path_completions(path.clone(), prefix, cx);
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        let _ = sender.send(LspCommand::Change {
            path: path.clone(),
            text,
        });
        if request_completion {
            self.completion_generation += 1;
            let generation = self.completion_generation;
            let (reply, response) = tokio::sync::oneshot::channel();
            let _ = sender.send(LspCommand::Complete {
                path,
                position: ide_lsp::Position::new(line, character),
                end_line,
                end_character,
                reply,
            });
            cx.spawn(async move |this, cx| {
                if let Ok((labels, diagnostics, hints)) = response.await {
                    this.update(cx, |ide, cx| {
                        if ide.completion_generation == generation {
                            ide.completions = labels;
                            ide.completion_index = 0;
                            if let Some(path) = ide.active_document().map(|tab| tab.path.clone()) {
                                ide.inlay_hints.retain(|(hint_path, _)| hint_path != &path);
                                ide.inlay_hints.push((path, hints));
                            }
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

    fn update_path_completions(&mut self, path: PathBuf, prefix: String, cx: &mut Context<Self>) {
        let Some((start, typed)) = string_path_prefix(&prefix) else {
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

    fn go_to_definition(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let prefix = tab.buffer.text().slice(..tab.buffer.cursor()).to_string();
        let position = ide_lsp::Position::new(
            prefix.bytes().filter(|byte| *byte == b'\n').count() as u32,
            prefix
                .rsplit('\n')
                .next()
                .map_or(0, |tail| tail.encode_utf16().count()) as u32,
        );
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

    fn request_quick_fixes(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let prefix = tab.buffer.text().slice(..tab.buffer.cursor()).to_string();
        let position = ide_lsp::Position::new(
            prefix.bytes().filter(|byte| *byte == b'\n').count() as u32,
            prefix
                .rsplit('\n')
                .next()
                .map_or(0, |tail| tail.encode_utf16().count()) as u32,
        );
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
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn request_hover(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let prefix = tab.buffer.text().slice(..tab.buffer.cursor()).to_string();
        let position = ide_lsp::Position::new(
            prefix.bytes().filter(|byte| *byte == b'\n').count() as u32,
            prefix
                .rsplit('\n')
                .next()
                .map_or(0, |tail| tail.encode_utf16().count()) as u32,
        );
        let Some(sender) = self.lsp_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::Hover {
            path,
            position,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(text) = response.await {
                this.update(cx, |ide, cx| {
                    ide.hover_text = text;
                    cx.notify();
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
        let Some(fix) = self.quick_fixes.get(index).cloned() else {
            return;
        };
        self.quick_fixes.clear();
        let mut edits_by_path =
            std::collections::BTreeMap::<PathBuf, Vec<ide_lsp::TextEdit>>::new();
        if let Some(changes) = fix.edit.changes {
            for (uri, edits) in changes {
                if let Some(path) = ide_lsp::uri_path(&uri) {
                    edits_by_path.entry(path).or_default().extend(edits);
                }
            }
        }
        if let Some(ide_lsp::DocumentChanges::Edits(documents)) = fix.edit.document_changes {
            for document in documents {
                if let Some(path) = ide_lsp::uri_path(&document.text_document.uri) {
                    edits_by_path
                        .entry(path)
                        .or_default()
                        .extend(document.edits.into_iter().map(|edit| match edit {
                            ide_lsp::OneOf::Left(edit) => edit,
                            ide_lsp::OneOf::Right(edit) => edit.text_edit,
                        }));
                }
            }
        }
        let mut disk_edits = Vec::new();
        let mut changed_documents = Vec::new();
        for (path, edits) in edits_by_path {
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) {
                let old = tab.buffer.to_string();
                let new = apply_text_edits(&old, &edits);
                let change = tab.buffer.replace(0..tab.buffer.text().len_chars(), &new);
                tab.syntax.update(&old, &new, &change);
                changed_documents.push((path, new));
            } else {
                disk_edits.push((path, edits));
            }
        }
        if !disk_edits.is_empty() {
            let task = cx.background_spawn(async move {
                for (path, edits) in disk_edits {
                    let text = std::fs::read_to_string(&path)?;
                    std::fs::write(path, apply_text_edits(&text, &edits))?;
                }
                Ok::<_, std::io::Error>(())
            });
            cx.spawn(async move |this, cx| {
                if let Err(error) = task.await {
                    this.update(cx, |ide, cx| {
                        ide.status = format!("Quick fix failed: {error}");
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
        if let Some(sender) = &self.lsp_sender {
            for (path, text) in changed_documents {
                let _ = sender.send(LspCommand::Change { path, text });
            }
        }
        cx.notify();
    }

    fn accept_completion(&mut self, label: &str) {
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        let old = tab.buffer.to_string();
        let cursor = tab.buffer.cursor();
        let prefix = tab.buffer.text().slice(..cursor).to_string();
        let start = prefix
            .char_indices()
            .rev()
            .take_while(|(_, character)| character.is_alphanumeric() || *character == '_')
            .count();
        let change = tab
            .buffer
            .replace(cursor.saturating_sub(start)..cursor, label);
        let new = tab.buffer.to_string();
        tab.syntax.update(&old, &new, &change);
    }

    fn accept_path_completion(&mut self, label: &str) {
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        let old = tab.buffer.to_string();
        let cursor = tab.buffer.cursor();
        let prefix = tab.buffer.text().slice(..cursor).to_string();
        let Some((start, _)) = string_path_prefix(&prefix) else {
            return;
        };
        let change = tab.buffer.replace(start..cursor, label);
        let new = tab.buffer.to_string();
        tab.syntax.update(&old, &new, &change);
        self.path_completions.clear();
    }

    fn remove_backward(&mut self) {
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        if tab.buffer.selection().is_some() {
            let old = tab.buffer.to_string();
            let change = tab.buffer.replace_selection("");
            let new = tab.buffer.to_string();
            tab.syntax.update(&old, &new, &change);
        } else if tab.buffer.cursor() > 0 {
            let old = tab.buffer.to_string();
            let cursor = tab.buffer.cursor();
            let change = tab.buffer.replace(cursor - 1..cursor, "");
            let new = tab.buffer.to_string();
            tab.syntax.update(&old, &new, &change);
        }
    }

    fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let command = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let shift = event.keystroke.modifiers.shift;
        self.hover_text = None;
        if !self.path_completions.is_empty() && key == "escape" {
            self.path_completions.clear();
        } else if !self.path_completions.is_empty() && matches!(key, "enter" | "tab") {
            if let Some(choice) = self.path_completions.first().cloned() {
                self.accept_path_completion(&choice);
            }
        } else if command && shift && key.eq_ignore_ascii_case("p") {
            self.choose_modal(Modal::Commands);
        } else if self.modal == Some(Modal::Commands) && key == "escape" {
            self.modal = None;
        } else if self.modal == Some(Modal::Commands) && key == "down" {
            let count = COMMANDS
                .iter()
                .filter(|command| fuzzy_match(command, &self.query.to_lowercase()))
                .count();
            self.command_index = (self.command_index + 1).min(count.saturating_sub(1));
        } else if self.modal == Some(Modal::Commands) && key == "up" {
            self.command_index = self.command_index.saturating_sub(1);
        } else if self.modal == Some(Modal::Commands) && key == "enter" {
            self.execute_palette_command(cx);
        } else if command && key == "." {
            self.request_quick_fixes(cx);
        } else if key == "f12" {
            self.go_to_definition(cx);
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
                self.accept_completion(&choice);
            }
        } else if command && key.eq_ignore_ascii_case("p") {
            self.choose_modal(Modal::QuickOpen);
        } else if command && shift && key.eq_ignore_ascii_case("f") {
            self.choose_modal(Modal::Search);
        } else if self.modal.is_some() && key == "escape" {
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
            if let Some(tab) = self.active_document_mut() {
                let old = tab.buffer.to_string();
                let changed = if shift {
                    tab.buffer.redo()
                } else {
                    tab.buffer.undo()
                };
                if changed {
                    let new = tab.buffer.to_string();
                    let change = ide_editor::BufferChange {
                        start_char: 0,
                        old_end_char: old.chars().count(),
                        new_end_char: new.chars().count(),
                    };
                    tab.syntax.update(&old, &new, &change);
                }
            }
        } else if command && key.eq_ignore_ascii_case("y") {
            if let Some(tab) = self.active_document_mut() {
                let old = tab.buffer.to_string();
                if tab.buffer.redo() {
                    let new = tab.buffer.to_string();
                    let change = ide_editor::BufferChange {
                        start_char: 0,
                        old_end_char: old.chars().count(),
                        new_end_char: new.chars().count(),
                    };
                    tab.syntax.update(&old, &new, &change);
                }
            }
        } else if command && key.eq_ignore_ascii_case("a") {
            if let Some(tab) = self.active_document_mut() {
                tab.buffer.move_cursor(tab.buffer.text().len_chars(), false);
                tab.buffer.move_cursor(0, true);
            }
        } else if command && key.eq_ignore_ascii_case("c") {
            if let Some(text) = self.active_document().and_then(|tab| {
                tab.buffer
                    .selection()
                    .map(|range| char_slice(&tab.buffer.to_string(), range))
            }) {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        } else if command && key.eq_ignore_ascii_case("x") {
            if let Some(text) = self.active_document().and_then(|tab| {
                tab.buffer
                    .selection()
                    .map(|range| char_slice(&tab.buffer.to_string(), range))
            }) {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.edit_active("");
            }
        } else if command && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx
                .read_from_clipboard()
                .and_then(|clipboard| clipboard.text())
            {
                self.edit_active(&text);
            }
        } else if key == "backspace" {
            self.remove_backward();
        } else if key == "delete" {
            let Some(tab) = self.active_document_mut() else {
                return;
            };
            let cursor = tab.buffer.cursor();
            if tab.buffer.selection().is_some() {
                self.edit_active("");
            } else if cursor < tab.buffer.text().len_chars() {
                let old = tab.buffer.to_string();
                let change = tab.buffer.replace(cursor..cursor + 1, "");
                let new = tab.buffer.to_string();
                tab.syntax.update(&old, &new, &change);
            }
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
            self.edit_active("\n");
        } else if key == "tab" {
            self.edit_active("    ");
        } else if !command
            && !event.keystroke.modifiers.alt
            && let Some(character) = event.keystroke.key_char.as_deref()
            && !character.is_empty()
            && character.chars().all(|ch| !ch.is_control())
        {
            self.edit_active(character);
        }
        let completion_trigger = event
            .keystroke
            .key_char
            .as_deref()
            .is_some_and(|character| {
                character
                    .chars()
                    .any(|ch| ch.is_alphanumeric() || ch == '.' || ch == ':')
            });
        self.sync_lsp(cx, completion_trigger);
        cx.notify();
    }

    fn click_line(&mut self, line: usize, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_document_mut() {
            let prefix_chars = tab
                .buffer
                .text()
                .line_to_char(line.min(tab.buffer.line_count() - 1));
            let line_text = tab.buffer.line(line).unwrap_or_default();
            let relative_x = ((event.position.x - px(306.)) / px(8.)).max(0.) as usize;
            let target = prefix_chars + relative_x.min(line_text.chars().count());
            tab.buffer.move_cursor(target, event.modifiers.shift);
            self.selecting = true;
        }
        if event.modifiers.control || event.modifiers.platform {
            self.go_to_definition(cx);
            return;
        }
        self.request_hover(cx);
        self.request_blame(line, cx);
    }

    fn drag_line(&mut self, line: usize, event: &MouseMoveEvent) {
        if !self.selecting {
            return;
        }
        if let Some(tab) = self.active_document_mut() {
            let prefix_chars = tab
                .buffer
                .text()
                .line_to_char(line.min(tab.buffer.line_count() - 1));
            let line_text = tab.buffer.line(line).unwrap_or_default();
            let relative_x = ((event.position.x - px(306.)) / px(8.)).max(0.) as usize;
            tab.buffer.move_cursor(
                prefix_chars + relative_x.min(line_text.chars().count()),
                true,
            );
        }
    }

    fn end_selection(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }
}

impl Render for RustIde {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ide_theme::one_dark_pro();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .child(main_area(self, cx))
            .child(completion_popup(self, cx))
            .child(path_completion_popup(self, cx))
            .child(quick_fixes_popup(self, cx))
            .child(hover_popup(self))
    }
}

fn completion_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    if ide.completions.is_empty() {
        return div().into_any_element();
    }
    let mut popup = div()
        .absolute()
        .top(px(90.))
        .left(px(310.))
        .w(px(340.))
        .max_h(px(260.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(0x1e2228))
        .border_1()
        .border_color(rgb(0x61afef))
        .shadow_lg();
    for (index, label) in ide.completions.iter().take(12).enumerate() {
        let text = label.clone();
        popup = popup.child(
            div()
                .px_2()
                .py_1()
                .text_sm()
                .bg(if index == ide.completion_index {
                    rgb(0x3e4451)
                } else {
                    rgb(0x1e2228)
                })
                .text_color(rgb(0xd7dae0))
                .child(label.clone())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.accept_completion(&text);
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
                        ide.accept_path_completion(&choice);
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
        .top(px(90.))
        .left(px(420.))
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
                .child("QUICK FIXES"),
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

fn hover_popup(ide: &RustIde) -> impl IntoElement {
    let Some(text) = &ide.hover_text else {
        return div().into_any_element();
    };
    div()
        .absolute()
        .top(px(150.))
        .left(px(600.))
        .w(px(430.))
        .max_h(px(220.))
        .overflow_hidden()
        .px_3()
        .py_2()
        .bg(rgb(0x1e2228))
        .border_1()
        .border_color(rgb(0x5c6370))
        .text_sm()
        .text_color(rgb(0xd7dae0))
        .child(text.clone())
        .into_any_element()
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
            .text_color(if active { rgb(0xd7dae0) } else { rgb(0x9da5b4) })
            .child(if dirty { format!("{name} •") } else { name })
            .on_click(cx.listener(move |ide, _, _, cx| {
                if let Some(index) = ide.tabs.iter().position(|tab| tab.path == tab_path) {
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
                .child("×")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        if let Some(index) = ide.tabs.iter().position(|tab| tab.path == close_path)
                        {
                            ide.tabs.remove(index);
                            ide.active = if ide.tabs.is_empty() {
                                None
                            } else {
                                Some(index.min(ide.tabs.len() - 1))
                            };
                            cx.notify();
                        }
                    }),
                ),
        );
        bar = bar.child(item);
    }
    bar.child(
        div()
            .flex_1()
            .h_full()
            .window_control_area(WindowControlArea::Drag),
    )
    .child(cargo_button(ide, cx, "▶ Run", CargoAction::Run))
    .child(debug_button(
        ide,
        cx,
        if ide.debug_status == "Debugging" {
            "Continue"
        } else {
            "⚙ Debug"
        },
        if ide.debug_status == "Debugging" {
            DebugButton::Continue
        } else {
            DebugButton::Start
        },
    ))
    .child(cargo_button(ide, cx, "✓ Check", CargoAction::Check))
    .child(cargo_button(ide, cx, "▷ Test", CargoAction::Test))
    .child(debug_button(ide, cx, "Over", DebugButton::Next))
    .child(debug_button(ide, cx, "Into", DebugButton::StepIn))
    .child(debug_button(ide, cx, "Out", DebugButton::StepOut))
    .child(debug_button(ide, cx, "Stop", DebugButton::Stop))
    .child(
        div()
            .id("panel-toggle")
            .mx_1()
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(12.))
            .text_color(rgb(0xaeb6c2))
            .bg(rgb(0x2c313a))
            .hover(|style| style.bg(rgb(0x353b45)))
            .cursor_pointer()
            .child("▤ Panel")
            .on_click(cx.listener(|ide, _, _, cx| {
                ide.panel_open = !ide.panel_open;
                cx.notify();
            })),
    )
    .child(
        div()
            .id("window-minimize")
            .px_2()
            .py_1()
            .cursor_pointer()
            .text_color(rgb(0xb8bec9))
            .hover(|s| s.bg(rgb(0x353b45)))
            .child("−")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, _| window.minimize_window()),
            ),
    )
    .child(
        div()
            .id("window-maximize")
            .px_2()
            .py_1()
            .cursor_pointer()
            .text_color(rgb(0xb8bec9))
            .hover(|s| s.bg(rgb(0x353b45)))
            .child("□")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, _| window.zoom_window()),
            ),
    )
    .child(
        div()
            .id("window-close")
            .px_2()
            .py_1()
            .cursor_pointer()
            .text_color(rgb(0xb8bec9))
            .hover(|s| s.bg(rgb(0xe06c75)).text_color(rgb(0xffffff)))
            .child("×")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, _| window.remove_window()),
            ),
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
    label: &'static str,
    action: DebugButton,
) -> gpui::AnyElement {
    if !matches!(action, DebugButton::Start) && ide.debug_status != "Debugging" {
        return div().into_any_element();
    }
    div()
        .id(format!("debug-{label}"))
        .mx_1()
        .px_2()
        .py_1()
        .rounded_md()
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(0xb8bec9))
        .bg(rgb(0x2c313a))
        .hover(|style| style.bg(rgb(0x353b45)))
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
        .child(label)
        .into_any_element()
}

fn cargo_button(
    _ide: &mut RustIde,
    cx: &mut Context<RustIde>,
    label: &'static str,
    action: CargoAction,
) -> impl IntoElement {
    div()
        .id(format!("cargo-{label}"))
        .mx_1()
        .px_2()
        .py_1()
        .rounded_md()
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(0xb8bec9))
        .bg(rgb(0x2c313a))
        .hover(|style| style.bg(rgb(0x353b45)))
        .on_click(cx.listener(move |ide, _, _, cx| ide.run_cargo(action, cx)))
        .child(label)
}

fn bottom_panel(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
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
                .child(div().cursor_pointer().child("CARGO OUTPUT").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|ide, _, _, cx| {
                        ide.panel_tab = PanelTab::Output;
                        cx.notify();
                    }),
                ))
                .child(div().cursor_pointer().child("PROBLEMS").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|ide, _, _, cx| {
                        ide.panel_tab = PanelTab::Problems;
                        cx.notify();
                    }),
                ))
                .child(div().cursor_pointer().child("DEBUG").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|ide, _, _, cx| {
                        ide.panel_tab = PanelTab::Debug;
                        cx.notify();
                    }),
                ))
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
                                cx.notify();
                            }),
                        ),
                ),
        );
    if ide.panel_tab == PanelTab::Problems {
        for problem in &ide.problems {
            let problem = problem.clone();
            let label = format!(
                "{}:{}:{}: {}",
                problem.file.as_deref().unwrap_or("cargo"),
                problem.line.unwrap_or(0),
                problem.column.unwrap_or(0),
                problem.message
            );
            panel = panel.child(
                div()
                    .px_3()
                    .text_xs()
                    .hover(|style| style.bg(rgb(0x2c313a)))
                    .child(label)
                    .on_mouse_down(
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
                    ),
            );
        }
        return panel.into_any_element();
    }
    if ide.panel_tab == PanelTab::Debug {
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
            .map(|p| {
                format!(
                    "{}:{}:{}: {}",
                    p.file.as_deref().unwrap_or("cargo"),
                    p.line.unwrap_or(0),
                    p.column.unwrap_or(0),
                    p.message
                )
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
                .child("CALL STACK"),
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
                .child("LOCAL VARIABLES"),
        );
        for variable in ide.debug_variables.iter().take(24) {
            panel = panel.child(div().px_3().text_xs().child(variable.clone()));
        }
    }
    panel.into_any_element()
}

fn modal_overlay(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let Some(modal) = ide.modal else {
        return div().into_any_element();
    };
    let query = ide.query.to_lowercase();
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
                .child(match modal {
                    Modal::QuickOpen => format!("Open file: {}", ide.query),
                    Modal::Search => format!("Search: {}", ide.query),
                    Modal::Commands => format!("Commands: {}", ide.query),
                }),
        );
    if modal == Modal::Commands {
        let matching = COMMANDS
            .iter()
            .filter(|command| fuzzy_match(command, &query))
            .enumerate()
            .collect::<Vec<_>>();
        for (index, command) in matching {
            let command = *command;
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .bg(if index == ide.command_index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(command)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.command_index = index;
                            ide.execute_palette_command(cx);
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
    let Ok(entries) = std::fs::read_dir(search_dir) else {
        return Vec::new();
    };
    let mut matches = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_lowercase().starts_with(&partial.to_lowercase()) {
                return None;
            }
            let is_dir = entry.file_type().ok()?.is_dir();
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

fn search_workspace(root: &Path, query: &str) -> Vec<(PathBuf, usize, String)> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for entry in WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != "target")
        .build()
        .flatten()
    {
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(entry.path()) {
            for (index, line) in content.lines().enumerate() {
                if line.to_lowercase().contains(query) {
                    results.push((entry.path().to_path_buf(), index + 1, line.to_owned()));
                }
            }
        }
    }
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

fn main_area(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let mut layout = div().flex_1().flex().flex_col().overflow_hidden();
    layout = layout.child(top_bar(ide, cx));
    layout = layout.child(
        div()
            .flex_1()
            .flex()
            .overflow_hidden()
            .child(explorer(ide, cx))
            .child(editor_area(ide, cx)),
    );
    layout
        .child(bottom_panel(ide, cx))
        .child(status_bar(ide, cx))
        .child(modal_overlay(ide, cx))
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
                .child("EXPLORER"),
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
                .child("Reading files…"),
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

fn editor_area(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let mut area = div()
        .flex_1()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(0x282c34))
        .track_focus(&ide.focus_handle)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|ide, _, window, cx| window.focus(&ide.focus_handle, cx)),
        )
        .on_key_down(cx.listener(|ide, event, _, cx| ide.handle_key(event, cx)));
    let tab_bar = div()
        .h(px(1.))
        .flex()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_b_1()
        .border_color(rgb(0x181a1f));
    area = area.child(tab_bar);
    if let Some(tab) = ide.active_document() {
        let line_count = tab.buffer.line_count();
        area = area.child(
            uniform_list(
                "editor-scroll",
                line_count,
                cx.processor(|ide, range: Range<usize>, _, cx| {
                    let Some(tab) = ide.active_document() else {
                        return Vec::new();
                    };
                    let active_path = tab.path.clone();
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
                    let text = tab.buffer.to_string();
                    let diagnostics = ide
                        .lsp_diagnostics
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
                                    diagnostic.message.clone(),
                                    color,
                                )
                            })
                        })
                        .collect::<Vec<_>>();
                    let mut hints = ide
                        .inlay_hints
                        .iter()
                        .filter(|(path, _)| path == &tab.path)
                        .flat_map(|(_, hints)| {
                            hints.iter().map(|hint| {
                                (
                                    hint.position.line as usize,
                                    ide_lsp::inlay_hint_text(hint),
                                    0x7f8793,
                                )
                            })
                        })
                        .collect::<Vec<_>>();
                    if let Some((path, line, blame)) = &ide.line_blame
                        && path == &tab.path
                    {
                        hints.push((*line, blame.clone(), 0x7f8793));
                    }
                    for dependency in ide
                        .dependencies
                        .iter()
                        .filter(|dependency| dependency.path == tab.path)
                    {
                        let color =
                            if dependency_is_current(&dependency.required, &dependency.latest) {
                                0x98c379
                            } else {
                                0xe5c07b
                            };
                        hints.push((
                            dependency.line,
                            format!("{} → {}", dependency.name, dependency.latest),
                            color,
                        ));
                    }
                    let spans = tab.syntax.spans(&text);
                    let selection = tab.buffer.selection().map(|range| {
                        char_to_byte(&text, range.start)..char_to_byte(&text, range.end)
                    });
                    let cursor_byte = char_to_byte(&text, tab.buffer.cursor());
                    let mut rows = Vec::with_capacity(range.len());
                    for line_index in range {
                        let line = tab.buffer.line(line_index).unwrap_or_default();
                        let visible = line.trim_end_matches(['\r', '\n']);
                        let byte_start = tab.buffer.text().line_to_byte(line_index);
                        let line_end = byte_start + visible.len();
                        let is_cursor_line = byte_start <= cursor_byte && cursor_byte <= line_end;
                        let row = div()
                            .id(line_index)
                            .h(px(22.))
                            .min_h(px(22.))
                            .flex()
                            .items_center()
                            .font_family("DejaVu Sans Mono")
                            .text_size(px(13.))
                            .line_height(px(22.))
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
                                    ide.click_line(line_index, event, cx)
                                }),
                            )
                            .on_mouse_move(
                                cx.listener(move |ide, event, _, _| {
                                    ide.drag_line(line_index, event)
                                }),
                            )
                            .on_mouse_up(MouseButton::Left, cx.listener(RustIde::end_selection))
                            .on_mouse_up_out(MouseButton::Left, cx.listener(RustIde::end_selection))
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
                                                ide.toggle_breakpoint(path.clone(), line_index, cx)
                                            }
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(38.))
                                    .pr_3()
                                    .text_right()
                                    .text_color(rgb(0x636d83))
                                    .child((line_index + 1).to_string()),
                            )
                            .child(render_line(
                                visible,
                                byte_start,
                                line_end,
                                &spans,
                                selection.as_ref(),
                                (byte_start..=line_end)
                                    .contains(&cursor_byte)
                                    .then_some(cursor_byte),
                                (
                                    diagnostics
                                        .iter()
                                        .filter(|(diagnostic_line, _, _)| {
                                            *diagnostic_line == line_index
                                        })
                                        .map(|(_, message, color)| (message.as_str(), *color))
                                        .collect::<Vec<_>>()
                                        .as_slice(),
                                    hints
                                        .iter()
                                        .filter(|(hint_line, _, _)| *hint_line == line_index)
                                        .map(|(_, hint, color)| (hint.as_str(), *color))
                                        .collect::<Vec<_>>()
                                        .as_slice(),
                                ),
                            ));
                        rows.push(row);
                    }
                    rows
                }),
            )
            .flex_1(),
        );
    } else {
        area = area.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0x7f8793))
                .child("Open a file from the explorer"),
        );
    }
    area
}

fn render_line(
    line: &str,
    line_start: usize,
    line_end: usize,
    spans: &[SyntaxSpan],
    selection: Option<&Range<usize>>,
    cursor_byte: Option<usize>,
    annotations: RenderAnnotations<'_>,
) -> impl IntoElement {
    let (diagnostics, hints) = annotations;
    let theme = ide_theme::one_dark_pro();
    let mut row = div()
        .flex()
        .flex_1()
        .whitespace_nowrap()
        .font_family("DejaVu Sans Mono")
        .text_size(px(13.))
        .line_height(px(22.));
    let mut offset = line_start;
    let selected_start = selection.map_or(usize::MAX, |range| range.start);
    let selected_end = selection.map_or(usize::MAX, |range| range.end);
    let relevant = spans
        .iter()
        .filter(|span| span.range.start < line_end && span.range.end > line_start)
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
    if let Some(selection) = selection {
        boundaries.push(selection.start.clamp(line_start, line_end));
        boundaries.push(selection.end.clamp(line_start, line_end));
    }
    if let Some(cursor) = cursor_byte {
        boundaries.push(cursor);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    if line.is_empty() {
        if cursor_byte == Some(line_start) {
            row = row.child(div().text_color(rgb(0xd7dae0)).child("▏"));
        }
        return row;
    }
    for pair in boundaries.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }
        let left = start.saturating_sub(line_start);
        let right = end.saturating_sub(line_start);
        let text = line.get(left..right).unwrap_or("");
        if cursor_byte == Some(start) {
            row = row.child(div().text_color(rgb(0xd7dae0)).child("▏"));
        }
        let kind = relevant
            .iter()
            .find(|span| span.range.start <= start && span.range.end >= end)
            .map_or(TokenKind::Plain, |span| span.kind);
        let color = token_color(kind, theme);
        let selected = start < selected_end && end > selected_start;
        row = row.child(
            div()
                .text_color(rgb(color))
                .bg(if selected {
                    rgb(0x3e4451)
                } else {
                    rgb(0x282c34)
                })
                .child(text.to_string()),
        );
        offset = end;
    }
    if offset < line_end {
        row = row.child(
            div()
                .text_color(rgb(theme.foreground))
                .child(line.get(offset - line_start..).unwrap_or("").to_owned()),
        );
    }
    if cursor_byte == Some(line_end) {
        row = row.child(div().text_color(rgb(0xd7dae0)).child("▏"));
    }
    for (message, color) in diagnostics {
        row = row.child(
            div()
                .pl_3()
                .text_color(rgb(*color))
                .child(format!("// {message}")),
        );
    }
    for (hint, color) in hints {
        row = row.child(
            div()
                .pl_2()
                .text_color(rgb(*color))
                .child((*hint).to_owned()),
        );
    }
    row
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
        || "Ln 1, Col 1".to_owned(),
        |tab| {
            let prefix = tab.buffer.text().slice(..tab.buffer.cursor()).to_string();
            let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
            let column = prefix
                .rsplit('\n')
                .next()
                .map_or(1, |last| last.chars().count() + 1);
            format!("Ln {line}, Col {column}")
        },
    );
    let ra = if ide.lsp_sender.is_some() {
        "RA: Ready"
    } else if ide.tool_status.contains("Downloading") {
        "RA: Downloading…"
    } else {
        "RA: Offline"
    };
    let lldb = if ide.debug_sender.is_some() {
        "LLDB: Ready"
    } else {
        "LLDB: Offline"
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
                .child(if ide.tool_error { "Retry download" } else { "" })
                .on_click(cx.listener(|ide, _, _, cx| ide.retry_toolchain(cx))),
        )
        .child(div().flex_1())
        .child(format!(
            "Spaces: 4   UTF-8   {}",
            ide.active_document().map_or("Plain Text", |tab| {
                match SourceLanguage::from_path(&tab.path) {
                    SourceLanguage::Rust => "Rust",
                    SourceLanguage::Toml => "TOML",
                    SourceLanguage::PlainText => "Plain Text",
                }
            })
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
    entries.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(entries)
}

fn icon_key(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("rs") => "rust",
        Some("toml") => "toml",
        _ if path.file_name().is_some_and(|name| name == "Cargo.lock") => "lock",
        _ => "file",
    }
}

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

fn main() {
    let toolchain = match DataDirectories::initialize() {
        Ok(toolchain) => toolchain,
        Err(error) => {
            eprintln!("Could not initialize IDE data directories: {error}");
            return;
        }
    };
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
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
                move |_, cx| cx.new(|cx| RustIde::new(root.clone(), toolchain.clone(), cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::{
        COMMANDS, apply_text_edits, char_slice, complete_project_paths, dependency_is_current,
        fuzzy_match, lsp_position_to_char, scan_workspace, search_workspace, string_path_prefix,
    };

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
    fn dependency_requirement_detects_newer_compatible_versions() {
        assert!(dependency_is_current("^1.2", "1.9.0"));
        assert!(!dependency_is_current("^1.2", "2.0.0"));
        assert!(dependency_is_current("*", "0.1.0"));
    }

    #[test]
    fn command_palette_filters_existing_actions() {
        let matches = COMMANDS
            .iter()
            .filter(|command| fuzzy_match(command, "fmt"))
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(matches, vec!["Format: rustfmt"]);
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
        let matches = complete_project_paths(&root, &root.join("src/main.rs"), "ma", 0);
        assert!(matches.contains(&"manifest.txt".to_owned()));
        std::fs::remove_dir_all(root).expect("remove temporary directory");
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
        let results = search_workspace(&root, "visible_search_term");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1, 1);
        std::fs::remove_dir_all(root).expect("remove test workspace");
    }
}
