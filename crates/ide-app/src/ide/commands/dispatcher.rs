use super::*;

impl RustIde {
    /// Single execution path for keyboard shortcuts, menus, the command palette
    /// and toolbar buttons.
    pub(crate) fn execute_command(
        &mut self,
        command: IdeCommand,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match command {
            IdeCommand::NewFile => self.new_untitled_tab(cx),
            IdeCommand::OpenFile => self.open_file_dialog(cx),
            IdeCommand::OpenFolder => self.open_folder_dialog(cx),
            IdeCommand::Save => self.save_active(cx),
            IdeCommand::SaveAs => self.save_active_as(cx),
            IdeCommand::SaveAll => self.save_all_documents(cx),
            IdeCommand::CloseTab => self.close_active_tab(cx),
            IdeCommand::CloseAllTabs => self.close_all_tabs(cx),
            IdeCommand::Revert => self.revert_active_tab(cx),
            IdeCommand::Quit => {
                self.save_session_now();
                cx.quit();
            }
            IdeCommand::Undo => self.undo_redo_active(false, cx),
            IdeCommand::Redo => self.undo_redo_active(true, cx),
            IdeCommand::Cut => {
                if let Some(text) = self
                    .active_document()
                    .and_then(|tab| tab.buffer.selected_text())
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.edit_active("", cx);
                }
            }
            IdeCommand::Copy => {
                if let Some(text) = self
                    .active_document()
                    .and_then(|tab| tab.buffer.selected_text())
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
            IdeCommand::Paste => {
                if let Some(text) = cx
                    .read_from_clipboard()
                    .and_then(|clipboard| clipboard.text())
                {
                    self.edit_active(&text, cx);
                }
            }
            IdeCommand::ToggleLineComment => self.toggle_comment(cx),
            IdeCommand::DuplicateLine => self.duplicate_line_active(cx),
            IdeCommand::MoveLineUp => self.move_lines_active(true, cx),
            IdeCommand::MoveLineDown => self.move_lines_active(false, cx),
            IdeCommand::QuickFix => self.request_quick_fixes(cx),
            IdeCommand::RenameSymbol => self.request_rename(cx),
            IdeCommand::FormatDocument | IdeCommand::FormatRustfmt => {
                self.run_cargo(CargoAction::Fmt, cx)
            }
            IdeCommand::SelectAll => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.move_cursor(tab.buffer.text().len_chars(), false);
                    tab.buffer.move_cursor(0, true);
                }
            }
            IdeCommand::ExpandLine => {
                if let Some(tab) = self.active_document_mut() {
                    let cursor = tab.buffer.cursor();
                    let rope = tab.buffer.text().clone();
                    let line = rope.char_to_line(cursor.min(rope.len_chars()));
                    let start = rope.line_to_char(line);
                    let end = if line + 1 < rope.len_lines() {
                        rope.line_to_char(line + 1)
                    } else {
                        rope.len_chars()
                    };
                    tab.buffer.move_cursor(start, false);
                    tab.buffer.move_cursor(end, true);
                }
            }
            IdeCommand::ExpandWord => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.select_word_or_next_occurrence();
                }
            }
            IdeCommand::SingleCursor => {
                if let Some(tab) = self.active_document_mut() {
                    tab.buffer.collapse_cursors();
                }
                self.language.quick_fixes.clear();
            }
            IdeCommand::Find => {
                self.cancel_search();
                self.ui.modal = Some(Modal::Find);
                self.ui.query.clear();
            }
            IdeCommand::FindNext => self.find_next_occurrence(false, cx),
            IdeCommand::FindPrev => self.find_next_occurrence(true, cx),
            IdeCommand::Replace => {
                self.cancel_search();
                self.ui.modal = Some(Modal::Replace);
                self.ui.query.clear();
            }
            IdeCommand::FindInFiles => self.choose_modal(Modal::Search),
            IdeCommand::ToggleSidebar => self.ui.sidebar_open = !self.ui.sidebar_open,
            IdeCommand::ToggleMinimap => {
                self.preferences.minimap_open = !self.preferences.minimap_open;
                self.write_config();
            }
            IdeCommand::ToggleStatusBar => self.ui.status_bar_open = !self.ui.status_bar_open,
            IdeCommand::ToggleOutputPanel => self.ui.panel_open = !self.ui.panel_open,
            IdeCommand::ShowProblems => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::Problems;
            }
            IdeCommand::ShowDebugConsole => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::Debug;
            }
            IdeCommand::ShowLspLogs => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::LspLogs;
            }
            IdeCommand::ToggleTerminal => self.toggle_terminal_panel(cx),
            IdeCommand::ToggleSplit => self.toggle_split(cx),
            IdeCommand::ToggleWordWrap => {
                if !self.active_safe_mode() {
                    self.preferences.word_wrap = !self.preferences.word_wrap;
                    self.write_config();
                }
            }
            IdeCommand::FullScreen => {
                if let Some(window) = window {
                    window.toggle_fullscreen();
                }
            }
            IdeCommand::GotoAnything => self.choose_modal(Modal::QuickOpen),
            IdeCommand::GotoDefinition => self.go_to_definition(cx),
            IdeCommand::GotoTypeDefinition => self.go_to_type_definition(cx),
            IdeCommand::GotoImplementation => self.go_to_implementation(cx),
            IdeCommand::GotoReference => self.go_to_reference(cx),
            IdeCommand::GotoLine => {
                self.ui.modal = Some(Modal::GotoLine);
                self.ui.query.clear();
            }
            IdeCommand::GotoMatchingBracket => self.jump_to_matching_bracket(cx),
            IdeCommand::GotoSymbol => self.open_goto_symbol(cx),
            IdeCommand::WorkspaceSymbols => self.open_workspace_symbols(cx),
            IdeCommand::ExpandMacro => self.expand_macro_at_cursor(cx),
            IdeCommand::CallHierarchy => self.open_call_hierarchy(CallDirection::Incoming, cx),
            IdeCommand::IncomingCalls => self.open_call_hierarchy(CallDirection::Incoming, cx),
            IdeCommand::OutgoingCalls => self.open_call_hierarchy(CallDirection::Outgoing, cx),
            IdeCommand::ExplainError => self.explain_error_at_cursor(cx),
            IdeCommand::OpenCommandPalette => self.choose_modal(Modal::Commands),
            IdeCommand::RetryDownloads => self.retry_toolchain(cx),
            IdeCommand::RestartLsp => self.restart_lsp(cx),
            IdeCommand::ToggleWorkspaceTrust => self.toggle_workspace_trust(cx),
            IdeCommand::CargoRun => self.run_cargo(CargoAction::Run, cx),
            IdeCommand::CargoTest => self.run_cargo(CargoAction::Test, cx),
            IdeCommand::CargoCheck => {
                self.ui.panel_tab = PanelTab::Problems;
                self.run_cargo(CargoAction::Check, cx);
            }
            IdeCommand::CargoClippy => self.run_cargo(CargoAction::Clippy, cx),
            IdeCommand::CargoCenter => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::CargoCenter;
                self.ui.panel_input = None;
                if self.cargo_center.metadata_status == MetadataStatus::Failed {
                    self.reload_cargo_center(cx);
                }
            }
            IdeCommand::CargoBuild => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::CargoCenter;
                self.start_cargo_operation(ide_cargo::CargoOperation::Build, cx);
            }
            IdeCommand::CargoBuildRelease => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::CargoCenter;
                self.start_cargo_operation(ide_cargo::CargoOperation::BuildRelease, cx);
            }
            IdeCommand::CargoCancel => self.cancel_cargo_operation(cx),
            IdeCommand::TestExplorer => self.open_test_explorer(false, cx),
            IdeCommand::TestRunAll => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::TestExplorer;
                if self.tests.discovery.status == TestDiscoveryStatus::Ready {
                    self.run_all_tests(cx);
                } else {
                    self.tests.pending_run_all = true;
                    self.open_test_explorer(false, cx);
                }
            }
            IdeCommand::TestRunFailed => {
                self.ui.panel_open = true;
                self.ui.panel_tab = PanelTab::TestExplorer;
                if self.tests.discovery.status == TestDiscoveryStatus::Ready {
                    self.rerun_failed_tests(cx);
                } else {
                    self.open_test_explorer(false, cx);
                }
            }
            IdeCommand::WorkspaceInspector => self.open_workspace_inspector(cx),
            IdeCommand::RefreshInspector => self.refresh_inspector(cx),
            IdeCommand::DebugStart => self.start_debug(cx),
            IdeCommand::DebugContinue => self.run_debug_step(DebugButton::Continue, cx),
            IdeCommand::DebugStepOver => self.run_debug_step(DebugButton::Next, cx),
            IdeCommand::DebugStepInto => self.run_debug_step(DebugButton::StepIn, cx),
            IdeCommand::DebugStepOut => self.run_debug_step(DebugButton::StepOut, cx),
            IdeCommand::DebugPause => self.run_debug_step(DebugButton::Pause, cx),
            IdeCommand::DebugRestart => self.restart_debug(cx),
            IdeCommand::DebugToggleBreakpoint => self.toggle_breakpoint_at_cursor(cx),
            IdeCommand::DebugStop => self.stop_debug(cx),
            IdeCommand::GitOpenSourceControl => self.open_source_control(cx),
            IdeCommand::GitRefresh => self.request_git_refresh(true, cx),
            IdeCommand::GitStageAll => self.git_stage_all(cx),
            IdeCommand::GitUnstageAll => self.git_unstage_all(cx),
            IdeCommand::GitCommit => self.git_commit(cx),
            IdeCommand::GitCreateBranch => self.git_create_branch(cx),
            IdeCommand::OpenSettings => self.open_settings(cx),
            IdeCommand::OpenConfigToml => self.open_config(cx),
            IdeCommand::ToggleTheme => {
                let current_theme = self.preferences.theme.trim().to_ascii_lowercase();
                let is_light = matches!(
                    current_theme.as_str(),
                    "one-light" | "one-light-pro" | "one light"
                );
                self.preferences.theme = if is_light {
                    "one-dark-pro".to_owned()
                } else {
                    "one-light".to_owned()
                };
                self.persist_preferences();
            }
            IdeCommand::ToggleFormatOnSave => {
                self.preferences.format_on_save = !self.preferences.format_on_save;
                self.persist_preferences();
            }
            IdeCommand::ToggleInlayHints => {
                self.preferences.inlay_hints_enabled = !self.preferences.inlay_hints_enabled;
                self.language.last_inlay_window = None;
                self.language.pending_inlay_window = None;
                self.language.inlay_generation = self.language.inlay_generation.wrapping_add(1);
                self.persist_preferences();
            }
            IdeCommand::ShowToolchainStatus => self.show_toolchain_status(cx),
            IdeCommand::ShowKeyboardShortcuts => self.show_keyboard_shortcuts(cx),
            IdeCommand::ShowAbout => self.show_about(cx),
            IdeCommand::ToggleCompletions => {
                self.sync_lsp(cx, true, false);
            }
            IdeCommand::SaveAllOnBuild => {
                self.preferences.save_all_on_build = !self.preferences.save_all_on_build;
                self.persist_preferences();
            }
            IdeCommand::SwitchProject => self.open_folder_dialog(cx),
            IdeCommand::RefreshProject => self.refresh_workspace_entries(cx),
            IdeCommand::FontLarger => self.change_font_size(1.0, cx),
            IdeCommand::FontSmaller => self.change_font_size(-1.0, cx),
            IdeCommand::FontReset => {
                self.preferences.font_size = 13.0;
                self.persist_preferences();
            }
            IdeCommand::LanguageSpanish => {
                self.preferences.i18n.set_language(Language::Es);
                self.refresh_hover_translation();
                self.persist_preferences();
            }
            IdeCommand::LanguageEnglish => {
                self.preferences.i18n.set_language(Language::En);
                self.refresh_hover_translation();
                self.persist_preferences();
            }
            IdeCommand::ClearRecent => {
                self.workspace.recent.clear();
                save_recent(&self.build.toolchain.root, &self.workspace.recent);
                self.ui.status = "Recent items cleared".to_owned();
            }
        }
        cx.notify();
    }

    pub(crate) fn execute_palette_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.ui.query.to_lowercase();
        let Some(command) = COMMANDS
            .iter()
            .filter(|command| palette_matches(command, &query))
            .nth(self.ui.command_index)
            .copied()
            .and_then(IdeCommand::from_palette_label)
        else {
            return;
        };
        self.cancel_search();
        self.ui.modal = None;
        self.execute_command(command, Some(window), cx);
    }

    pub(crate) fn run_menu_action(
        &mut self,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ui.open_menu = None;
        self.ui.open_submenu = None;
        let command = match action {
            MenuAction::OpenRecent(index) => {
                if let Some(path) = self.workspace.recent.get(index).cloned() {
                    if path.is_dir() {
                        self.open_folder(path, cx);
                    } else {
                        self.open_file(path, cx);
                    }
                }
                return;
            }
            MenuAction::Named(id) => match IdeCommand::from_action_id(id) {
                Some(command) => command,
                None => return,
            },
        };
        self.execute_command(command, Some(window), cx);
    }
}
