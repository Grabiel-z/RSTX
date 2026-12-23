use std::{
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
    AppContext, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, ScrollStrategy, UniformListScrollHandle,
    Window, WindowControlArea, div, prelude::*, px, rgb, rgba, svg, uniform_list,
};
use gpui::{Font, FontStyle, FontWeight, SharedString, StyledText, TextRun};
use ide_cargo::{CargoAction, CargoDiagnostic, CargoEvent};
use ide_editor::{
    BufferChange, EditorBuffer, FoldRange, SemanticModifiers, SourceLanguage, SyntaxDocument,
    SyntaxSpan, TokenKind, actual_to_visible_line, fold_range_for_line, hidden_line_ranges,
    visible_line_count, visible_to_actual_line,
};
use ide_i18n::{I18n, Language};
use ide_lsp::LspClient;
use ide_toolchain::{DataDirectories, install_codelldb, install_rust_analyzer};
use ignore::{WalkBuilder, WalkState};
use ropey::Rope;

mod commands;
mod config;
mod editor;
mod integrations;
mod state;
mod terminal;
mod ui;
mod workspace;
mod workspace_edit;

#[cfg(test)]
mod tests;

use commands::*;
use config::*;
use editor::*;
use integrations::*;
use state::*;
use terminal::*;
use ui::*;
use workspace::*;
use workspace_edit::*;

pub(crate) struct RustIde {
    focus_handle: FocusHandle,
    workspace: WorkspaceState,
    editor: EditorState,
    language: LanguageState,
    build: BuildState,
    cargo_center: CargoCenterState,
    tests: TestExplorerState,
    inspector: InspectorState,
    debugger: DebuggerState,
    terminal: TerminalState,
    git: GitState,
    ui: UiState,
    preferences: PreferencesState,
}

impl RustIde {
    pub(crate) fn new(
        root: PathBuf,
        toolchain: DataDirectories,
        restore_session: bool,
        open_file: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let recent = load_recent(&toolchain.root);
        let config_path = config_file_path();
        let config = load_user_config(&toolchain.root);
        let config_modified = config_file_mtime(&config_path);
        let mut ide = Self {
            focus_handle: cx.focus_handle(),
            workspace: WorkspaceState::new(root.clone(), recent),
            editor: EditorState::default(),
            language: LanguageState::new(),
            build: BuildState::new(toolchain.clone()),
            cargo_center: CargoCenterState::default(),
            tests: TestExplorerState::default(),
            inspector: InspectorState::default(),
            debugger: DebuggerState::new(),
            terminal: TerminalState::default(),
            git: GitState::default(),
            ui: UiState::default(),
            preferences: PreferencesState::from_config(config, config_modified),
        };
        ide.debugger.breakpoints = load_project_breakpoints(&root);
        if restore_session {
            ide.restore_session(cx);
        }
        if let Some(file) = open_file {
            ide.open_file(file, cx);
        }
        ide.watch_config(cx);
        ide.reload_cargo_center(cx);
        ide.watch_cargo_manifests(cx);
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
                        ide.build.tool_status = "RA: Ready".to_owned();
                        ide.build.tool_error = false;
                        ide.start_lsp_actor(path, cx);
                    }
                    Err(error) => {
                        ide.build.tool_status = format!("Tool download failed: {error}");
                        ide.build.tool_error = true;
                    }
                }
                match debugger {
                    Ok(path) => {
                        ide.debugger.status_message = Some("LLDB: Ready".to_owned());
                        ide.start_debug_actor(path, cx);
                    }
                    Err(error) => {
                        ide.debugger.status_message =
                            Some(format!("CodeLLDB unavailable: {error}"));
                        ide.build.tool_error = true;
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
                    ide.workspace.entries = entries;
                    ide.workspace.loading = false;
                    ide.ui.status = "Workspace ready".to_owned();
                    ide.request_git_refresh(true, cx);
                    if let Some(path) = ide
                        .workspace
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
                    ide.workspace.loading = false;
                    ide.ui.status = "Could not read workspace".to_owned();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        ide
    }
}

impl Drop for RustIde {
    fn drop(&mut self) {
        if let Some(session) = &mut self.terminal.session {
            session.close();
        }
        self.save_session_now();
    }
}
