use super::*;

impl RustIde {
    pub(crate) fn handle_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let command = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let shift = event.keystroke.modifiers.shift;
        let alt = event.keystroke.modifiers.alt;
        if key == "escape" && self.ui.open_menu.is_some() {
            self.ui.open_menu = None;
            self.ui.open_submenu = None;
            cx.notify();
            return;
        }
        if self.terminal.focused {
            if command && key.eq_ignore_ascii_case("j") {
                self.ui.panel_open = !self.ui.panel_open;
                if !self.ui.panel_open {
                    self.terminal.focused = false;
                }
                cx.notify();
                return;
            }
            if key == "escape" {
                self.terminal.focused = false;
                cx.notify();
                return;
            }
            self.send_terminal_key(event);
            cx.notify();
            return;
        }
        if self.language.rename_prompt.is_some() {
            if key == "escape" {
                self.language.rename_prompt = None;
                cx.notify();
                return;
            }
            if key == "enter" {
                self.submit_rename(cx);
                return;
            }
            if key == "backspace" {
                if let Some(prompt) = self.language.rename_prompt.as_mut() {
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
                if let Some(prompt) = self.language.rename_prompt.as_mut() {
                    prompt.text.push_str(character);
                }
                cx.notify();
            }
            return;
        }
        if self.ui.modal.is_none()
            && let Some(input) = self.ui.panel_input
        {
            let is_debug_or_git = matches!(
                input,
                PanelInput::GitCommitMessage
                    | PanelInput::GitBranchName
                    | PanelInput::DebugConsole
                    | PanelInput::DebugWatchInput
                    | PanelInput::DebugPackage
                    | PanelInput::DebugBinary
                    | PanelInput::DebugProgramArgs
                    | PanelInput::DebugCargoArgs
                    | PanelInput::DebugCwd
                    | PanelInput::DebugEnv
                    | PanelInput::BreakpointCondition
                    | PanelInput::BreakpointHit
                    | PanelInput::BreakpointLog
            );
            if matches!(key, "escape" | "enter") {
                if key == "enter" {
                    match input {
                        PanelInput::DebugConsole => {
                            self.finish_debug_panel_input(input, cx);
                            self.submit_debug_console(cx);
                        }
                        PanelInput::DebugWatchInput => {
                            self.add_debug_watch(cx);
                        }
                        PanelInput::GitCommitMessage => {
                            self.finish_git_panel_input(input, cx);
                            self.git_commit(cx);
                        }
                        PanelInput::GitBranchName => {
                            self.finish_git_panel_input(input, cx);
                            self.git_create_branch(cx);
                        }
                        PanelInput::DebugPackage
                        | PanelInput::DebugBinary
                        | PanelInput::DebugProgramArgs
                        | PanelInput::DebugCargoArgs
                        | PanelInput::DebugCwd
                        | PanelInput::DebugEnv
                        | PanelInput::BreakpointCondition
                        | PanelInput::BreakpointHit
                        | PanelInput::BreakpointLog => {
                            self.finish_debug_panel_input(input, cx);
                        }
                        _ => {}
                    }
                }
                self.ui.panel_input = None;
                cx.notify();
                return;
            }
            if is_debug_or_git && input == PanelInput::DebugConsole && matches!(key, "up" | "down")
            {
                if key == "up" {
                    if let Some(entry) = self.debugger.history_previous() {
                        self.debugger.console_input = entry;
                    }
                } else if let Some(entry) = self.debugger.history_next() {
                    self.debugger.console_input = entry;
                }
                cx.notify();
                return;
            }
            if key == "backspace" {
                if is_debug_or_git {
                    if matches!(
                        input,
                        PanelInput::GitCommitMessage | PanelInput::GitBranchName
                    ) {
                        self.git_panel_input_backspace(input);
                    } else {
                        self.debug_panel_input_backspace(input);
                    }
                } else {
                    match input {
                        PanelInput::CargoArgs => {
                            self.cargo_center.program_args.pop();
                        }
                        PanelInput::TestFilter => {
                            self.tests.discovery.query.pop();
                        }
                        PanelInput::InspectorSearch => {
                            if let Some(query) = self.inspector.active_query_mut() {
                                query.pop();
                            }
                        }
                        _ => {}
                    }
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
                if is_debug_or_git {
                    if matches!(
                        input,
                        PanelInput::GitCommitMessage | PanelInput::GitBranchName
                    ) {
                        for ch in character.chars() {
                            self.git_panel_input_char(input, ch);
                        }
                    } else {
                        for ch in character.chars() {
                            self.debug_panel_input_char(input, ch);
                        }
                    }
                } else {
                    match input {
                        PanelInput::CargoArgs => self.cargo_center.program_args.push_str(character),
                        PanelInput::TestFilter => self.tests.discovery.query.push_str(character),
                        PanelInput::InspectorSearch => {
                            if let Some(query) = self.inspector.active_query_mut() {
                                query.push_str(character);
                            }
                        }
                        _ => {}
                    }
                }
                cx.notify();
            }
            return;
        }
        if let Some(modal) = self.ui.modal {
            match modal {
                Modal::CodeView => {
                    if key == "escape" || (command && key.eq_ignore_ascii_case("w")) {
                        self.close_code_view(cx);
                    } else if command && key.eq_ignore_ascii_case("c") {
                        self.copy_code_view(cx);
                    }
                    return;
                }
                Modal::CallHierarchy => {
                    if key == "escape" {
                        self.language.call_hierarchy = None;
                        self.ui.modal = None;
                    } else if key == "down" {
                        if let Some(state) = self.language.call_hierarchy.as_mut() {
                            state.index =
                                (state.index + 1).min(state.items.len().saturating_sub(1));
                        }
                    } else if key == "up" {
                        if let Some(state) = self.language.call_hierarchy.as_mut() {
                            state.index = state.index.saturating_sub(1);
                        }
                    } else if key == "enter" {
                        self.select_call_hierarchy(cx);
                    } else if !command && !alt && event.keystroke.key_char.as_deref() == Some("i") {
                        self.expand_call_hierarchy(CallDirection::Incoming, cx);
                    } else if !command && !alt && event.keystroke.key_char.as_deref() == Some("o") {
                        self.expand_call_hierarchy(CallDirection::Outgoing, cx);
                    }
                    cx.notify();
                    return;
                }
                Modal::NavigationPicker => {
                    if key == "escape" {
                        self.ui.navigation_picker.clear();
                        self.ui.modal = None;
                    } else if key == "down" {
                        self.ui.command_index = (self.ui.command_index + 1)
                            .min(self.ui.navigation_picker.len().saturating_sub(1));
                    } else if key == "up" {
                        self.ui.command_index = self.ui.command_index.saturating_sub(1);
                    } else if key == "enter" {
                        self.open_navigation_selection(cx);
                    }
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        if key == "f11" {
            self.execute_command(IdeCommand::FullScreen, Some(window), cx);
            return;
        }
        if key == "f2" {
            self.execute_command(IdeCommand::RenameSymbol, None, cx);
            return;
        }
        if command && alt && key.eq_ignore_ascii_case("p") {
            self.execute_command(IdeCommand::SwitchProject, None, cx);
            return;
        }
        if command && shift && key.eq_ignore_ascii_case("s") {
            self.execute_command(IdeCommand::SaveAs, None, cx);
            return;
        }
        if command && shift && key.eq_ignore_ascii_case("i") {
            self.execute_command(IdeCommand::FormatDocument, None, cx);
            return;
        }
        if command && (key == "/" || key == "?") {
            self.execute_command(IdeCommand::ToggleLineComment, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("m") {
            self.execute_command(IdeCommand::GotoMatchingBracket, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("b") {
            self.execute_command(IdeCommand::ToggleSidebar, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("j") {
            self.execute_command(IdeCommand::ToggleOutputPanel, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("w") {
            self.execute_command(IdeCommand::CloseTab, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("n") {
            self.execute_command(IdeCommand::NewFile, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("o") {
            self.execute_command(IdeCommand::OpenFile, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("q") {
            self.execute_command(IdeCommand::Quit, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("r") {
            self.execute_command(IdeCommand::GotoSymbol, None, cx);
            return;
        }
        if command && key == "\\" {
            self.execute_command(IdeCommand::ToggleSplit, None, cx);
            return;
        }
        if command && key == "`" {
            self.execute_command(IdeCommand::ToggleTerminal, None, cx);
            return;
        }
        if command && !shift && key.eq_ignore_ascii_case("f") {
            self.execute_command(IdeCommand::Find, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("h") {
            self.execute_command(IdeCommand::Replace, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("g") {
            self.execute_command(IdeCommand::GotoLine, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("l") {
            self.execute_command(IdeCommand::ExpandLine, None, cx);
            return;
        }
        if command && shift && key.eq_ignore_ascii_case("d") {
            self.execute_command(IdeCommand::DuplicateLine, None, cx);
            return;
        }
        if command && key.eq_ignore_ascii_case("d") {
            self.execute_command(IdeCommand::ExpandWord, None, cx);
            return;
        }
        if alt && !command && matches!(key, "up" | "down") {
            let command = if key == "up" {
                IdeCommand::MoveLineUp
            } else {
                IdeCommand::MoveLineDown
            };
            self.execute_command(command, None, cx);
            return;
        }
        if command && (key == "=" || key == "+") {
            self.execute_command(IdeCommand::FontLarger, None, cx);
            return;
        }
        if command && key == "-" {
            self.execute_command(IdeCommand::FontSmaller, None, cx);
            return;
        }
        if command && key == "0" {
            self.execute_command(IdeCommand::FontReset, None, cx);
            return;
        }
        if key == "f3" {
            let command = if shift {
                IdeCommand::FindPrev
            } else {
                IdeCommand::FindNext
            };
            self.execute_command(command, None, cx);
            return;
        }
        let revision_before = self.active_document().map_or(0, |tab| tab.revision);
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.language.hover_generation = self.language.hover_generation.wrapping_add(1);
        self.language.last_hover_position = None;
        self.set_hover_text(None);
        self.git.line_blame = None;
        if self.language.completions.is_empty() && key != "tab" {
            self.language.snippet_tabstops.clear();
        }
        if !self.language.path_completions.is_empty() && key == "escape" {
            self.language.path_completions.clear();
        } else if !self.language.path_completions.is_empty() && matches!(key, "enter" | "tab") {
            if let Some(choice) = self.language.path_completions.first().cloned() {
                self.accept_path_completion(&choice, cx);
            }
        } else if command && shift && key.eq_ignore_ascii_case("p") {
            self.execute_command(IdeCommand::OpenCommandPalette, None, cx);
        } else if matches!(
            self.ui.modal,
            Some(Modal::Commands | Modal::GotoSymbol | Modal::WorkspaceSymbols)
        ) && key == "escape"
        {
            self.cancel_search();
            self.language.workspace_symbols.clear();
            self.ui.modal = None;
        } else if matches!(
            self.ui.modal,
            Some(Modal::Commands | Modal::GotoSymbol | Modal::WorkspaceSymbols)
        ) && key == "down"
        {
            let query = self.ui.query.to_lowercase();
            let count = match self.ui.modal {
                Some(Modal::Commands) => COMMANDS
                    .iter()
                    .filter(|command| palette_matches(command, &query))
                    .count(),
                Some(Modal::GotoSymbol) => self
                    .language
                    .symbols
                    .iter()
                    .filter(|symbol| symbol_matches(symbol, &query))
                    .count(),
                Some(Modal::WorkspaceSymbols) => self
                    .language
                    .workspace_symbols
                    .iter()
                    .filter(|symbol| workspace_symbol_matches(symbol, &query))
                    .count(),
                _ => 0,
            };
            self.ui.command_index = (self.ui.command_index + 1).min(count.saturating_sub(1));
        } else if matches!(
            self.ui.modal,
            Some(Modal::Commands | Modal::GotoSymbol | Modal::WorkspaceSymbols)
        ) && key == "up"
        {
            self.ui.command_index = self.ui.command_index.saturating_sub(1);
        } else if self.ui.modal == Some(Modal::Commands) && key == "enter" {
            self.execute_palette_command(window, cx);
        } else if self.ui.modal == Some(Modal::GotoSymbol) && key == "enter" {
            self.open_symbol_selection(cx);
        } else if self.ui.modal == Some(Modal::WorkspaceSymbols) && key == "enter" {
            self.open_workspace_symbol_selection(cx);
        } else if matches!(self.ui.modal, Some(Modal::Find | Modal::Replace)) && key == "enter" {
            self.cancel_search();
            self.ui.modal = None;
            self.execute_command(IdeCommand::FindNext, None, cx);
        } else if self.ui.modal == Some(Modal::GotoLine) && key == "enter" {
            self.goto_line_selection(cx);
        } else if command && key == "." {
            self.execute_command(IdeCommand::QuickFix, None, cx);
        } else if key == "f12" {
            let command = if shift {
                IdeCommand::GotoReference
            } else {
                IdeCommand::GotoDefinition
            };
            self.execute_command(command, None, cx);
        } else if self.language.completions.is_empty()
            && key == "tab"
            && !self.language.snippet_tabstops.is_empty()
        {
            self.move_snippet_tabstop(!shift);
        } else if !self.language.completions.is_empty() && key == "escape" {
            self.language.completions.clear();
        } else if !self.language.completions.is_empty() && key == "down" {
            self.language.completion_index = (self.language.completion_index + 1)
                .min(self.language.completions.len().saturating_sub(1));
        } else if !self.language.completions.is_empty() && key == "up" {
            self.language.completion_index = self.language.completion_index.saturating_sub(1);
        } else if !self.language.completions.is_empty() && matches!(key, "enter" | "tab") {
            let choice = self
                .language
                .completions
                .get(self.language.completion_index)
                .cloned();
            self.language.completions.clear();
            if let Some(choice) = choice {
                self.accept_completion_entry(&choice, cx);
            }
        } else if command && key.eq_ignore_ascii_case("p") {
            self.execute_command(IdeCommand::GotoAnything, None, cx);
        } else if command && shift && key.eq_ignore_ascii_case("f") {
            self.execute_command(IdeCommand::FindInFiles, None, cx);
        } else if self.ui.modal.is_some() && key == "escape" {
            self.cancel_search();
            self.ui.modal = None;
            self.ui.code_view = None;
            self.ui.navigation_picker.clear();
        } else if self.ui.modal.is_some_and(Modal::accepts_text) && key == "backspace" {
            self.ui.query.pop();
            self.ui.command_index = 0;
            if self.ui.modal == Some(Modal::WorkspaceSymbols) {
                self.update_workspace_symbols(cx);
            } else {
                self.update_search(cx);
            }
        } else if self.ui.modal.is_some_and(Modal::accepts_text)
            && !command
            && !event.keystroke.modifiers.alt
            && let Some(character) = event.keystroke.key_char.as_deref()
            && !character.is_empty()
            && character.chars().all(|ch| !ch.is_control())
        {
            self.ui.query.push_str(character);
            self.ui.command_index = 0;
            if self.ui.modal == Some(Modal::WorkspaceSymbols) {
                self.update_workspace_symbols(cx);
            } else {
                self.update_search(cx);
            }
        } else if command && key.eq_ignore_ascii_case("s") {
            self.execute_command(IdeCommand::Save, None, cx);
        } else if command && key.eq_ignore_ascii_case("z") {
            if shift {
                self.execute_command(IdeCommand::Redo, None, cx);
            } else {
                self.execute_command(IdeCommand::Undo, None, cx);
            }
        } else if command && key.eq_ignore_ascii_case("y") {
            self.execute_command(IdeCommand::Redo, None, cx);
        } else if command && key.eq_ignore_ascii_case("a") {
            self.execute_command(IdeCommand::SelectAll, None, cx);
        } else if command && key.eq_ignore_ascii_case("c") {
            self.execute_command(IdeCommand::Copy, None, cx);
        } else if command && key.eq_ignore_ascii_case("x") {
            self.execute_command(IdeCommand::Cut, None, cx);
        } else if command && key.eq_ignore_ascii_case("v") {
            self.execute_command(IdeCommand::Paste, None, cx);
        } else if key == "backspace" {
            self.remove_backward(cx);
        } else if key == "delete" {
            let Some(index) = self.editor.active else {
                return;
            };
            if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
                return;
            }
            let edit = {
                let Some(tab) = self.workspace.tabs.get_mut(index) else {
                    return;
                };
                let old_rope = tab.buffer.text().clone();
                tab.buffer.delete_forward().map(|change| (old_rope, change))
            };
            if let Some((old_rope, change)) = edit {
                self.finish_tab_edit(index, &old_rope, &change, cx);
            }
        } else if key == "escape" {
            self.execute_command(IdeCommand::SingleCursor, None, cx);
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
            let indent = " ".repeat(self.preferences.tab_size.max(1));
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

    pub(crate) fn click_line(
        &mut self,
        tab_index: usize,
        line: usize,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.ui.panel_input = None;
        let sidebar_open = self.ui.sidebar_open;
        if let Some(tab) = self.workspace.tabs.get_mut(tab_index) {
            let prefix_chars = tab
                .buffer
                .text()
                .line_to_char(line.min(tab.buffer.line_count().saturating_sub(1)));
            let line_text = tab.buffer.line(line).unwrap_or_default();
            let relative_x = ((event.position.x - px(320.)) / px(8.)).max(0.) as usize;
            let target = prefix_chars + relative_x.min(line_text.chars().count());
            if event.modifiers.alt {
                tab.buffer.toggle_cursor_at(target);
                self.editor.selecting = false;
            } else {
                tab.buffer.move_cursor(target, event.modifiers.shift);
                self.editor.selecting = true;
            }
        }
        self.language.hover_anchor = Some(HoverAnchor {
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

    pub(crate) fn drag_line(
        &mut self,
        tab_index: usize,
        line: usize,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let mut hover = None;
        let selecting = self.editor.selecting;
        if let Some(tab) = self.workspace.tabs.get_mut(tab_index) {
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
            self.language.hover_anchor = Some(HoverAnchor {
                line: line as usize,
                local_x: f32::from(event.position.x) - editor_left_inset(self.ui.sidebar_open),
            });
            self.schedule_hover_at(path, line, character, cx);
        }
    }

    pub(crate) fn end_selection(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.editor.selecting = false;
    }
}
