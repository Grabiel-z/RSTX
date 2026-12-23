use super::*;

#[derive(Clone, Copy)]
pub(crate) struct KeyboardShortcut {
    pub(crate) keys: &'static str,
    pub(crate) label: &'static str,
    pub(crate) command: IdeCommand,
}

pub(crate) const KEYBOARD_SHORTCUTS: &[KeyboardShortcut] = &[
    KeyboardShortcut {
        keys: "Ctrl+N",
        label: "shortcut.new_file",
        command: IdeCommand::NewFile,
    },
    KeyboardShortcut {
        keys: "Ctrl+O",
        label: "shortcut.open_file",
        command: IdeCommand::OpenFile,
    },
    KeyboardShortcut {
        keys: "Ctrl+S",
        label: "shortcut.save",
        command: IdeCommand::Save,
    },
    KeyboardShortcut {
        keys: "Ctrl+Shift+S",
        label: "shortcut.save_as",
        command: IdeCommand::SaveAs,
    },
    KeyboardShortcut {
        keys: "Ctrl+W",
        label: "shortcut.close_file",
        command: IdeCommand::CloseTab,
    },
    KeyboardShortcut {
        keys: "Ctrl+Q",
        label: "shortcut.quit",
        command: IdeCommand::Quit,
    },
    KeyboardShortcut {
        keys: "Ctrl+Z",
        label: "shortcut.undo",
        command: IdeCommand::Undo,
    },
    KeyboardShortcut {
        keys: "Ctrl+Y",
        label: "shortcut.redo",
        command: IdeCommand::Redo,
    },
    KeyboardShortcut {
        keys: "Ctrl+Shift+Z",
        label: "shortcut.redo_alternate",
        command: IdeCommand::Redo,
    },
    KeyboardShortcut {
        keys: "Ctrl+X",
        label: "shortcut.cut",
        command: IdeCommand::Cut,
    },
    KeyboardShortcut {
        keys: "Ctrl+C",
        label: "shortcut.copy",
        command: IdeCommand::Copy,
    },
    KeyboardShortcut {
        keys: "Ctrl+V",
        label: "shortcut.paste",
        command: IdeCommand::Paste,
    },
    KeyboardShortcut {
        keys: "Ctrl+/",
        label: "shortcut.toggle_comment",
        command: IdeCommand::ToggleLineComment,
    },
    KeyboardShortcut {
        keys: "Ctrl+Shift+I",
        label: "shortcut.format_document",
        command: IdeCommand::FormatDocument,
    },
    KeyboardShortcut {
        keys: "Ctrl+Space",
        label: "shortcut.show_completions",
        command: IdeCommand::ToggleCompletions,
    },
    KeyboardShortcut {
        keys: "Ctrl+A",
        label: "shortcut.select_all",
        command: IdeCommand::SelectAll,
    },
    KeyboardShortcut {
        keys: "Ctrl+L",
        label: "shortcut.expand_line",
        command: IdeCommand::ExpandLine,
    },
    KeyboardShortcut {
        keys: "Ctrl+D",
        label: "shortcut.expand_word",
        command: IdeCommand::ExpandWord,
    },
    KeyboardShortcut {
        keys: "Esc",
        label: "shortcut.single_selection",
        command: IdeCommand::SingleCursor,
    },
    KeyboardShortcut {
        keys: "Ctrl+F",
        label: "shortcut.find",
        command: IdeCommand::Find,
    },
    KeyboardShortcut {
        keys: "F3",
        label: "shortcut.find_next",
        command: IdeCommand::FindNext,
    },
    KeyboardShortcut {
        keys: "Shift+F3",
        label: "shortcut.find_previous",
        command: IdeCommand::FindPrev,
    },
    KeyboardShortcut {
        keys: "Ctrl+H",
        label: "shortcut.replace",
        command: IdeCommand::Replace,
    },
    KeyboardShortcut {
        keys: "Ctrl+Shift+F",
        label: "shortcut.find_in_files",
        command: IdeCommand::FindInFiles,
    },
    KeyboardShortcut {
        keys: "Ctrl+B",
        label: "shortcut.toggle_sidebar",
        command: IdeCommand::ToggleSidebar,
    },
    KeyboardShortcut {
        keys: "Ctrl+J",
        label: "shortcut.toggle_panel",
        command: IdeCommand::ToggleOutputPanel,
    },
    KeyboardShortcut {
        keys: "F11",
        label: "shortcut.full_screen",
        command: IdeCommand::FullScreen,
    },
    KeyboardShortcut {
        keys: "Ctrl+P",
        label: "shortcut.goto_anything",
        command: IdeCommand::GotoAnything,
    },
    KeyboardShortcut {
        keys: "F12",
        label: "shortcut.goto_definition",
        command: IdeCommand::GotoDefinition,
    },
    KeyboardShortcut {
        keys: "Shift+F12",
        label: "shortcut.goto_reference",
        command: IdeCommand::GotoReference,
    },
    KeyboardShortcut {
        keys: "Ctrl+G",
        label: "shortcut.goto_line",
        command: IdeCommand::GotoLine,
    },
    KeyboardShortcut {
        keys: "Ctrl+M",
        label: "shortcut.matching_bracket",
        command: IdeCommand::GotoMatchingBracket,
    },
    KeyboardShortcut {
        keys: "Ctrl+Shift+P",
        label: "shortcut.command_palette",
        command: IdeCommand::OpenCommandPalette,
    },
    KeyboardShortcut {
        keys: "Ctrl+R",
        label: "shortcut.goto_symbol",
        command: IdeCommand::GotoSymbol,
    },
    KeyboardShortcut {
        keys: "Ctrl+\\",
        label: "shortcut.split_view",
        command: IdeCommand::ToggleSplit,
    },
    KeyboardShortcut {
        keys: "Ctrl+`",
        label: "shortcut.terminal",
        command: IdeCommand::ToggleTerminal,
    },
    KeyboardShortcut {
        keys: "Ctrl+.",
        label: "shortcut.quick_fix",
        command: IdeCommand::QuickFix,
    },
    KeyboardShortcut {
        keys: "F2",
        label: "shortcut.rename",
        command: IdeCommand::RenameSymbol,
    },
    KeyboardShortcut {
        keys: "Ctrl+Shift+D",
        label: "shortcut.duplicate_line",
        command: IdeCommand::DuplicateLine,
    },
    KeyboardShortcut {
        keys: "Alt+Up",
        label: "shortcut.move_line_up",
        command: IdeCommand::MoveLineUp,
    },
    KeyboardShortcut {
        keys: "Alt+Down",
        label: "shortcut.move_line_down",
        command: IdeCommand::MoveLineDown,
    },
    KeyboardShortcut {
        keys: "Ctrl+Alt+P",
        label: "shortcut.switch_project",
        command: IdeCommand::SwitchProject,
    },
    KeyboardShortcut {
        keys: "Ctrl+=",
        label: "shortcut.increase_font",
        command: IdeCommand::FontLarger,
    },
    KeyboardShortcut {
        keys: "Ctrl+-",
        label: "shortcut.decrease_font",
        command: IdeCommand::FontSmaller,
    },
    KeyboardShortcut {
        keys: "Ctrl+0",
        label: "shortcut.reset_font",
        command: IdeCommand::FontReset,
    },
];

pub(crate) fn shortcut_for_command(command: IdeCommand) -> String {
    let Some(shortcut) = KEYBOARD_SHORTCUTS
        .iter()
        .find(|shortcut| shortcut.command == command)
    else {
        return String::new();
    };
    display_shortcut(shortcut.keys)
}

pub(crate) fn display_shortcut(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("Ctrl", "Cmd")
    } else {
        keys.to_owned()
    }
}

pub(crate) fn command_for_key_event(event: &KeyDownEvent) -> Option<IdeCommand> {
    KEYBOARD_SHORTCUTS
        .iter()
        .find(|shortcut| shortcut_matches(shortcut.keys, event))
        .map(|shortcut| shortcut.command)
}

fn shortcut_matches(shortcut: &str, event: &KeyDownEvent) -> bool {
    let mut parts = shortcut.split('+').peekable();
    let mut control = false;
    let mut shift = false;
    let mut alt = false;
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            let key = event.keystroke.key.as_str();
            let key_matches = match part.to_ascii_lowercase().as_str() {
                "esc" => key == "escape",
                "space" => key == "space" || key == " ",
                "=" => key == "=" || key == "+",
                "/" => key == "/" || (key == "?" && event.keystroke.modifiers.shift),
                expected => key.eq_ignore_ascii_case(expected),
            };
            let shift_matches = if part == "/" && key == "?" {
                !shift
            } else {
                shift == event.keystroke.modifiers.shift
            };
            return key_matches
                && control
                    == (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
                && shift_matches
                && alt == event.keystroke.modifiers.alt;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" => control = true,
            "shift" => shift = true,
            "alt" => alt = true,
            _ => return false,
        }
    }
    false
}

pub(crate) fn command_version(program: &Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}
