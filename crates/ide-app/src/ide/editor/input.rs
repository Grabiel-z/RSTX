use super::*;

#[derive(Clone)]
pub(crate) struct EditorLinePointer {
    pub(crate) code_text_origin_x: f32,
    pub(crate) char_advance: f32,
    pub(crate) line_char_count: usize,
    pub(crate) line_text: SharedString,
}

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
        if !(key == "escape" && self.ui.modal.is_some())
            && let Some(command) = command_for_key_event(event)
        {
            if command == IdeCommand::FullScreen {
                self.execute_command(command, Some(window), cx);
            } else {
                self.execute_command(command, None, cx);
            }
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
        pointer: &EditorLinePointer,
        cx: &mut Context<Self>,
    ) {
        // Hover is pointer-driven; clicking a line must never open documentation.
        self.clear_hover(cx);
        self.ui.panel_input = None;
        let pointer_x = f32::from(event.position.x) - pointer.code_text_origin_x;
        let relative_x = pointer_x.max(0.0);
        let character = (relative_x / pointer.char_advance.max(1.0)).floor() as usize;
        {
            let Some(tab) = self.workspace.tabs.get_mut(tab_index) else {
                return;
            };
            let line_index = line.min(tab.buffer.line_count().saturating_sub(1));
            let prefix_chars = tab.buffer.text().line_to_char(line_index);
            let character = character.min(pointer.line_char_count);
            if event.modifiers.alt {
                tab.buffer.toggle_cursor_at(prefix_chars + character);
                self.editor.selecting = false;
            } else {
                tab.buffer
                    .move_cursor(prefix_chars + character, event.modifiers.shift);
                self.editor.selecting = true;
            }
        };
        if event.modifiers.control || event.modifiers.platform {
            self.clear_hover(cx);
            self.go_to_definition(cx);
            return;
        }
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.request_blame(line, cx);
    }

    pub(crate) fn drag_line(
        &mut self,
        tab_index: usize,
        line: usize,
        event: &MouseMoveEvent,
        pointer: &EditorLinePointer,
        cx: &mut Context<Self>,
    ) -> bool {
        let relative_x = f32::from(event.position.x) - pointer.code_text_origin_x;
        let visible_chars = pointer.line_char_count;
        let character = if relative_x <= 0.0 {
            0
        } else {
            (relative_x / pointer.char_advance.max(1.0)).floor() as usize
        };
        let selecting = self.editor.selecting;
        if selecting {
            if let Some(tab) = self.workspace.tabs.get_mut(tab_index) {
                let line_index = line.min(tab.buffer.line_count().saturating_sub(1));
                let prefix_chars = tab.buffer.text().line_to_char(line_index);
                tab.buffer
                    .move_cursor(prefix_chars + character.min(visible_chars), true);
            }
            self.clear_hover(cx);
            return false;
        }

        if relative_x >= 0.0
            && character < visible_chars
            && let Some(hover_character) = hover_character_at(pointer.line_text.as_ref(), character)
            && let Some(path) = self
                .workspace
                .tabs
                .get(tab_index)
                .map(|tab| tab.path.clone())
        {
            self.language.hover_anchor = Some(HoverAnchor {
                line,
                local_x: f32::from(event.position.x) - editor_left_inset(self.ui.sidebar_open),
            });
            self.schedule_hover_at(path, line as u32, hover_character, cx);
            true
        } else {
            self.clear_hover(cx);
            false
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

fn hover_character_at(line_text: &str, character: usize) -> Option<u32> {
    let mut utf16 = 0usize;
    for (index, value) in line_text.chars().enumerate() {
        if index == character {
            return (value == '_' || value.is_alphanumeric()).then_some(utf16 as u32);
        }
        utf16 += value.len_utf16();
    }
    None
}
