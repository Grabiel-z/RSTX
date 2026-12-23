use super::*;
use gpui::{InteractiveElement, Role, StatefulInteractiveElement, Toggled};

pub(crate) enum MenuEntry {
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

pub(crate) fn menu_entry(
    label: &str,
    shortcut: &str,
    action: &'static str,
    enabled: bool,
    checked: Option<bool>,
) -> MenuEntry {
    MenuEntry::Item {
        label: label.to_owned(),
        shortcut: IdeCommand::from_action_id(action)
            .map(IdeCommand::shortcut)
            .filter(|keys| !keys.is_empty())
            .unwrap_or_else(|| shortcut.to_owned()),
        action: MenuAction::Named(action),
        enabled,
        checked,
    }
}

pub(crate) fn menu_entries(menu: MenuId, ide: &RustIde) -> Vec<MenuEntry> {
    let t = |key: &'static str| ide.preferences.i18n.t(key);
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
                    has_document && ide.language.lsp_sender.is_some(),
                    None,
                ),
                menu_entry(
                    t("edit.rename"),
                    "F2",
                    "edit.rename",
                    has_document && ide.language.lsp_sender.is_some(),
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
                Some(ide.ui.sidebar_open),
            ),
            menu_entry(
                t("view.minimap"),
                "",
                "view.minimap",
                true,
                Some(ide.preferences.minimap_open),
            ),
            menu_entry(
                t("view.split"),
                "Ctrl+\\",
                "view.split",
                ide.workspace.tabs.len() > 1,
                Some(ide.editor.split_view),
            ),
            menu_entry(
                t("view.terminal"),
                "Ctrl+`",
                "view.terminal",
                true,
                Some(ide.ui.panel_open && ide.ui.panel_tab == PanelTab::Terminal),
            ),
            menu_entry(
                t("view.status_bar"),
                "",
                "view.status_bar",
                true,
                Some(ide.ui.status_bar_open),
            ),
            menu_entry(
                t("view.panel"),
                "Ctrl+J",
                "view.panel",
                true,
                Some(ide.ui.panel_open),
            ),
            MenuEntry::Separator,
            menu_entry(
                t("view.word_wrap"),
                "",
                "view.word_wrap",
                true,
                Some(ide.preferences.word_wrap && !ide.active_safe_mode()),
            ),
            menu_entry(t("view.fullscreen"), "F11", "view.fullscreen", true, None),
        ],
        MenuId::Goto => vec![
            menu_entry(t("goto.anything"), "Ctrl+P", "goto.anything", true, None),
            menu_entry(
                t("goto.definition"),
                "F12",
                "goto.definition",
                ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("goto.type_definition"),
                "",
                "goto.type_definition",
                ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("goto.implementation"),
                "",
                "goto.implementation",
                ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("goto.reference"),
                "Shift+F12",
                "goto.reference",
                ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("workspace_symbols.open"),
                "",
                "rust.workspace_symbols",
                ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("rust.expand_macro"),
                "",
                "rust.expand_macro",
                ide.active_document().is_some_and(OpenDocument::lsp_enabled)
                    && ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("rust.call_hierarchy"),
                "",
                "rust.call_hierarchy",
                ide.active_document().is_some_and(OpenDocument::lsp_enabled)
                    && ide.language.lsp_sender.is_some(),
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
            menu_entry(t("cargo.center"), "", "cargo.center", true, None),
            menu_entry(t("cargo.build"), "", "cargo.build", true, None),
            menu_entry(
                t("cargo.build_release"),
                "",
                "cargo.build_release",
                true,
                None,
            ),
            menu_entry(t("cargo.run"), "", "cargo.run", true, None),
            menu_entry(t("cargo.check"), "", "cargo.check", true, None),
            menu_entry(t("cargo.test"), "", "cargo.test", true, None),
            menu_entry(t("cargo.clippy"), "", "cargo.clippy", true, None),
            menu_entry(t("cargo.cancel"), "", "cargo.cancel", true, None),
            MenuEntry::Separator,
            menu_entry(t("tests.open"), "", "tests.open", true, None),
            menu_entry(t("tests.run_all"), "", "tests.run_all", true, None),
            menu_entry(
                t("tests.rerun_failed"),
                "",
                "tests.rerun_failed",
                true,
                None,
            ),
            MenuEntry::Separator,
            menu_entry(t("debug.start"), "", "debug.start", true, None),
            menu_entry(
                t("debug.continue"),
                "",
                "debug.continue",
                ide.debugger.lifecycle.can_continue(),
                None,
            ),
            menu_entry(
                t("debug.pause"),
                "",
                "debug.pause",
                ide.debugger.lifecycle.can_pause(),
                None,
            ),
            menu_entry(
                t("debug.restart"),
                "",
                "debug.restart",
                ide.debugger.lifecycle.can_restart(),
                None,
            ),
            menu_entry(
                t("debug.stop"),
                "",
                "debug.stop",
                ide.debugger.lifecycle.can_stop(),
                None,
            ),
            menu_entry(
                t("debug.toggle_breakpoint"),
                "",
                "debug.toggle_breakpoint",
                ide.active_document().is_some(),
                None,
            ),
            MenuEntry::Separator,
            menu_entry(t("git.open"), "", "git.open", true, None),
            menu_entry(t("git.refresh"), "", "git.refresh", true, None),
            menu_entry(t("git.stage_all"), "", "git.stage_all", true, None),
            menu_entry(t("git.unstage_all"), "", "git.unstage_all", true, None),
            menu_entry(t("git.commit"), "", "git.commit", true, None),
            menu_entry(t("git.create_branch"), "", "git.create_branch", true, None),
            MenuEntry::Separator,
            menu_entry(
                t("rust.incoming_calls"),
                "",
                "rust.incoming_calls",
                ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("rust.outgoing_calls"),
                "",
                "rust.outgoing_calls",
                ide.language.lsp_sender.is_some(),
                None,
            ),
            menu_entry(
                t("rust.explain_error"),
                "",
                "rust.explain_error",
                true,
                None,
            ),
            menu_entry(
                t("tools.save_all_on_build"),
                "",
                "tools.save_all_on_build",
                true,
                Some(ide.preferences.save_all_on_build),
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
            MenuEntry::Submenu {
                label: t("project.open_recent").to_owned(),
                key: "recent-projects",
            },
            MenuEntry::Separator,
            menu_entry(t("project.inspector"), "", "project.inspector", true, None),
            menu_entry(
                t("project.inspector.refresh"),
                "",
                "project.inspector.refresh",
                true,
                None,
            ),
        ],
        MenuId::Preferences => vec![
            menu_entry(t("prefs.settings"), "", "prefs.settings", true, None),
            menu_entry(t("prefs.config"), "", "prefs.config", true, None),
            menu_entry(t("prefs.theme"), "", "prefs.theme", true, None),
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
                Some(ide.preferences.format_on_save),
            ),
            menu_entry(
                t("prefs.inlay_hints"),
                "",
                "prefs.inlay_hints",
                true,
                Some(ide.preferences.inlay_hints_enabled),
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

pub(crate) fn submenu_entries(key: &str, ide: &RustIde) -> Vec<MenuEntry> {
    match key {
        "recent" | "recent-projects" => {
            let projects = key == "recent-projects";
            let mut entries = ide
                .workspace
                .recent
                .iter()
                .enumerate()
                .filter(|(_, path)| {
                    if projects {
                        path.is_dir()
                    } else {
                        path.is_file()
                    }
                })
                .map(|(index, path)| MenuEntry::Item {
                    label: path.display().to_string(),
                    shortcut: String::new(),
                    action: MenuAction::OpenRecent(index),
                    enabled: true,
                    checked: None,
                })
                .collect::<Vec<_>>();
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            entries.push(menu_entry(
                ide.preferences.i18n.t("file.open_recent.clear"),
                "",
                "file.open_recent.clear",
                true,
                None,
            ));
            entries
        }
        "font" => vec![
            menu_entry(
                ide.preferences.i18n.t("prefs.font.larger"),
                "Ctrl+=",
                "prefs.font_larger",
                true,
                None,
            ),
            menu_entry(
                ide.preferences.i18n.t("prefs.font.smaller"),
                "Ctrl+-",
                "prefs.font_smaller",
                true,
                None,
            ),
            menu_entry(
                ide.preferences.i18n.t("prefs.font.reset"),
                "Ctrl+0",
                "prefs.font_reset",
                true,
                None,
            ),
        ],
        "language" => vec![
            menu_entry(
                ide.preferences.i18n.t("prefs.language.es"),
                "",
                "prefs.language.es",
                true,
                Some(ide.preferences.i18n.language() == Language::Es),
            ),
            menu_entry(
                ide.preferences.i18n.t("prefs.language.en"),
                "",
                "prefs.language.en",
                true,
                Some(ide.preferences.i18n.language() == Language::En),
            ),
        ],
        _ => Vec::new(),
    }
}

pub(crate) fn menu_left(menu: MenuId, i18n: &I18n) -> f32 {
    let mut left = 4.0;
    for item in MENU_IDS {
        if *item == menu {
            return left;
        }
        left += item.label(i18n).chars().count() as f32 * 6.8 + 16.0;
    }
    4.0
}

pub(crate) fn menu_bar(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let mut bar = div()
        .id("main-menu-bar")
        .h(px(27.))
        .min_h(px(27.))
        .flex()
        .items_center()
        .bg(rgb(theme.panel))
        .border_b_1()
        .border_color(rgb(theme.background))
        .text_size(px(12.))
        .role(Role::MenuBar)
        .aria_label(ide.preferences.i18n.t("a11y.menu_bar"))
        .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "tab" {
                if event.keystroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
        }));
    for menu in MENU_IDS {
        let active = ide.ui.open_menu == Some(*menu);
        let label = menu.label(&ide.preferences.i18n).to_owned();
        bar = bar.child(
            div()
                .id(format!("menu-{label}"))
                .h(px(27.))
                .focusable()
                .tab_stop(true)
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_expanded(active)
                .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(rgb(theme.foreground))
                .bg(if active {
                    rgb(theme.background)
                } else {
                    rgb(theme.panel)
                })
                .hover(|style| style.bg(rgb(theme.background)))
                .child(label)
                .on_key_down(cx.listener(move |ide, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                        if ide.ui.open_menu == Some(*menu) {
                            ide.ui.open_menu = None;
                            ide.ui.open_submenu = None;
                        } else {
                            ide.ui.open_menu = Some(*menu);
                            ide.ui.open_submenu = None;
                        }
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        cx.stop_propagation();
                        if ide.ui.open_menu == Some(*menu) {
                            ide.ui.open_menu = None;
                            ide.ui.open_submenu = None;
                        } else {
                            ide.ui.open_menu = Some(*menu);
                            ide.ui.open_submenu = None;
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
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(ide.preferences.i18n.t("a11y.minimize"))
            .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
            .px_2()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(theme.foreground))
            .hover(|style| style.bg(rgb(theme.background)))
            .child(toolbar_icon("minimize"))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, _| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                    window.minimize_window();
                }
            }))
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
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(ide.preferences.i18n.t("a11y.maximize"))
            .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
            .px_2()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(theme.foreground))
            .hover(|style| style.bg(rgb(theme.background)))
            .child(toolbar_icon("maximize"))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, _| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                    window.zoom_window();
                }
            }))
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
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(ide.preferences.i18n.t("a11y.close_window"))
            .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
            .px_2()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(theme.foreground))
            .hover(|style| style.bg(rgb(theme.fixme)).text_color(rgb(theme.background)))
            .child(toolbar_icon("close"))
            .on_key_down(cx.listener(|ide, event: &KeyDownEvent, window, _| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                    ide.save_session_now();
                    window.remove_window();
                }
            }))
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

#[derive(Clone, Copy)]
struct MenuRowStyle {
    theme: ide_theme::Theme,
    indent: f32,
}

fn menu_item_row(
    cx: &mut Context<RustIde>,
    style: MenuRowStyle,
    label: String,
    shortcut: String,
    action: MenuAction,
    enabled: bool,
    checked: Option<bool>,
) -> gpui::AnyElement {
    let MenuRowStyle { theme, indent } = style;
    let text_color = if enabled {
        theme.foreground
    } else {
        theme.comment
    };
    let item_label = label.clone();
    let keyshortcuts = shortcut.clone();
    let keyboard_action = action.clone();
    let row = div()
        .id(format!("menu-item-{}", label))
        .focusable()
        .tab_stop(enabled)
        .role(Role::MenuItem)
        .aria_label(item_label)
        .when(!keyshortcuts.is_empty(), |row| {
            row.aria_keyshortcuts(keyshortcuts)
        })
        .when_some(checked, |row, checked| {
            row.aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
        })
        .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
        .on_key_down(cx.listener(move |ide, event: &KeyDownEvent, window, cx| {
            if enabled && matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                cx.stop_propagation();
                ide.run_menu_action(keyboard_action.clone(), window, cx);
                cx.notify();
            }
        }))
        .h(px(24.))
        .pl(px(indent))
        .pr_3()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(12.))
        .text_color(rgb(text_color))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|style| style.bg(rgb(theme.background)))
        })
        .child(
            div()
                .w(px(14.))
                .text_color(rgb(theme.string))
                .child(match checked {
                    Some(true) => "✓".to_owned(),
                    Some(false) => " ".to_owned(),
                    None => String::new(),
                }),
        )
        .child(div().flex_1().child(label))
        .child(div().text_color(rgb(theme.comment)).child(shortcut));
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

pub(crate) fn menu_overlay(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let Some(open) = ide.ui.open_menu else {
        return div().into_any_element();
    };
    let mut panel = div()
        .id("menu-dropdown")
        .absolute()
        .top(px(27.))
        .left(px(menu_left(open, &ide.preferences.i18n)))
        .w(px(290.))
        .flex()
        .flex_col()
        .py_1()
        .bg(rgb(theme.panel))
        .border_1()
        .border_color(rgb(theme.comment))
        .shadow_lg()
        .role(Role::Menu)
        .aria_label(open.label(&ide.preferences.i18n))
        .on_key_down(cx.listener(|ide, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                ide.ui.open_menu = None;
                ide.ui.open_submenu = None;
                cx.notify();
            }
        }))
        .text_size(px(12.))
        .text_color(rgb(theme.foreground))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| cx.stop_propagation()),
        );
    for entry in menu_entries(open, ide) {
        match entry {
            MenuEntry::Separator => {
                panel = panel.child(div().h(px(1.)).mx_2().my_1().bg(rgb(theme.comment)));
            }
            MenuEntry::Item {
                label,
                shortcut,
                action,
                enabled,
                checked,
            } => {
                panel = panel.child(menu_item_row(
                    cx,
                    MenuRowStyle { theme, indent: 10. },
                    label,
                    shortcut,
                    action,
                    enabled,
                    checked,
                ));
            }
            MenuEntry::Submenu { label, key } => {
                let is_open = ide.ui.open_submenu == Some(key);
                panel = panel.child(
                    div()
                        .id(format!("submenu-{key}"))
                        .focusable()
                        .tab_stop(true)
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .aria_expanded(is_open)
                        .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
                        .on_key_down(cx.listener(move |ide, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                                ide.ui.open_submenu = if ide.ui.open_submenu == Some(key) {
                                    None
                                } else {
                                    Some(key)
                                };
                                cx.notify();
                            }
                        }))
                        .h(px(24.))
                        .pl(px(10.))
                        .pr_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(rgb(theme.foreground))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.background)))
                        .child(div().w(px(14.)).child(if is_open { "▾" } else { "›" }))
                        .child(div().flex_1().child(label))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                cx.stop_propagation();
                                ide.ui.open_submenu = if ide.ui.open_submenu == Some(key) {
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
                                panel = panel
                                    .child(div().h(px(1.)).mx_2().my_1().bg(rgb(theme.comment)));
                            }
                            MenuEntry::Item {
                                label,
                                shortcut,
                                action,
                                enabled,
                                checked,
                            } => {
                                panel = panel.child(menu_item_row(
                                    cx,
                                    MenuRowStyle { theme, indent: 28. },
                                    label,
                                    shortcut,
                                    action,
                                    enabled,
                                    checked,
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
