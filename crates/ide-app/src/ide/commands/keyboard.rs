use super::*;

pub(crate) const KEYBOARD_SHORTCUTS: &[(&str, &str)] = &[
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

pub(crate) fn command_version(program: &Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}
