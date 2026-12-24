use super::*;
use gpui::{InteractiveElement, Role, Styled, Toggled};

struct TabPathTooltip {
    path: String,
    theme: ide_theme::Theme,
}

struct ActionTooltip {
    text: String,
    theme: ide_theme::Theme,
}

impl Render for ActionTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(self.theme.panel))
            .border_1()
            .border_color(rgb(self.theme.comment))
            .text_size(px(11.))
            .text_color(rgb(self.theme.foreground))
            .child(self.text.clone())
    }
}

impl Render for TabPathTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(self.theme.panel))
            .border_1()
            .border_color(rgb(self.theme.comment))
            .text_size(px(11.))
            .text_color(rgb(self.theme.foreground))
            .child(self.path.clone())
    }
}

pub(crate) fn top_bar(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let inspector_label = ide.preferences.i18n.t("toolbar.inspector").to_owned();
    let cargo_label = ide.preferences.i18n.t("toolbar.cargo").to_owned();
    let tests_label = ide.preferences.i18n.t("toolbar.tests").to_owned();
    let panel_label = ide.preferences.i18n.t("toolbar.panel").to_owned();
    let toolbar = div()
        .id("action-toolbar")
        .h(px(TOP_BAR_HEIGHT))
        .min_h(px(TOP_BAR_HEIGHT))
        .flex()
        .items_center()
        .overflow_x_scroll()
        .role(Role::Toolbar)
        .aria_label(ide.preferences.i18n.t("a11y.toolbar"))
        .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "tab" {
                if event.keystroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
        }))
        .bg(rgb(theme.panel))
        .border_b_1()
        .border_color(rgb(theme.background));
    if ide.ui.toolbar_collapsed {
        return toolbar
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(toolbar_toggle_button(ide, cx, theme))
            .into_any_element();
    }
    toolbar
        .child(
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
        .child(debug_button(ide, cx, "toolbar.debug", DebugButton::Start))
        .child(debug_button(
            ide,
            cx,
            "toolbar.continue",
            DebugButton::Continue,
        ))
        .child(debug_button(ide, cx, "toolbar.pause", DebugButton::Pause))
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
        .child(debug_button(
            ide,
            cx,
            "toolbar.restart",
            DebugButton::Restart,
        ))
        .child(debug_button(ide, cx, "toolbar.stop", DebugButton::Stop))
        .child(
            div()
                .id("toolbar-inspector")
                .mx_0()
                .px_1()
                .py_1()
                .rounded_sm()
                .text_size(px(12.))
                .text_color(rgb(theme.comment))
                .bg(
                    if ide.ui.panel_open && ide.ui.panel_tab == PanelTab::Inspector {
                        rgb(theme.background)
                    } else {
                        rgb(theme.panel)
                    },
                )
                .hover(|style| style.bg(rgb(theme.background)))
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .role(Role::Button)
                .aria_label(inspector_label.clone())
                .tooltip(move |_, cx| {
                    cx.new(|_| ActionTooltip {
                        text: inspector_label.clone(),
                        theme,
                    })
                    .into()
                })
                .aria_toggled(
                    if ide.ui.panel_open && ide.ui.panel_tab == PanelTab::Inspector {
                        Toggled::True
                    } else {
                        Toggled::False
                    },
                )
                .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
                .on_key_down(cx.listener(|ide, event: &KeyDownEvent, _, cx| {
                    run_toolbar_key(ide, event, cx, IdeCommand::WorkspaceInspector);
                }))
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.execute_command(IdeCommand::WorkspaceInspector, None, cx);
                }))
                .child(toolbar_icon("inspector")),
        )
        .child(
            div()
                .id("toolbar-cargo-center")
                .mx_0()
                .px_1()
                .py_1()
                .rounded_sm()
                .text_size(px(12.))
                .text_color(rgb(theme.comment))
                .bg(
                    if ide.ui.panel_open && ide.ui.panel_tab == PanelTab::CargoCenter {
                        rgb(theme.background)
                    } else {
                        rgb(theme.panel)
                    },
                )
                .hover(|style| style.bg(rgb(theme.background)))
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .role(Role::Button)
                .aria_label(cargo_label.clone())
                .tooltip(move |_, cx| {
                    cx.new(|_| ActionTooltip {
                        text: cargo_label.clone(),
                        theme,
                    })
                    .into()
                })
                .aria_toggled(
                    if ide.ui.panel_open && ide.ui.panel_tab == PanelTab::CargoCenter {
                        Toggled::True
                    } else {
                        Toggled::False
                    },
                )
                .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
                .on_key_down(cx.listener(|ide, event: &KeyDownEvent, _, cx| {
                    run_toolbar_key(ide, event, cx, IdeCommand::CargoCenter);
                }))
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.execute_command(IdeCommand::CargoCenter, None, cx);
                }))
                .child(toolbar_icon("run")),
        )
        .child(
            div()
                .id("toolbar-test-explorer")
                .mx_0()
                .px_1()
                .py_1()
                .rounded_sm()
                .text_size(px(12.))
                .text_color(rgb(theme.comment))
                .bg(
                    if ide.ui.panel_open && ide.ui.panel_tab == PanelTab::TestExplorer {
                        rgb(theme.background)
                    } else {
                        rgb(theme.panel)
                    },
                )
                .hover(|style| style.bg(rgb(theme.background)))
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .role(Role::Button)
                .aria_label(tests_label.clone())
                .tooltip(move |_, cx| {
                    cx.new(|_| ActionTooltip {
                        text: tests_label.clone(),
                        theme,
                    })
                    .into()
                })
                .aria_toggled(
                    if ide.ui.panel_open && ide.ui.panel_tab == PanelTab::TestExplorer {
                        Toggled::True
                    } else {
                        Toggled::False
                    },
                )
                .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
                .on_key_down(cx.listener(|ide, event: &KeyDownEvent, _, cx| {
                    run_toolbar_key(ide, event, cx, IdeCommand::TestExplorer);
                }))
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.execute_command(IdeCommand::TestExplorer, None, cx);
                }))
                .child(toolbar_icon("test")),
        )
        .child(
            div()
                .id("panel-toggle")
                .mx_0()
                .px_1()
                .py_1()
                .rounded_sm()
                .text_size(px(12.))
                .text_color(rgb(theme.comment))
                .bg(if ide.ui.panel_open {
                    rgb(theme.background)
                } else {
                    rgb(theme.panel)
                })
                .hover(|style| style.bg(rgb(theme.background)))
                .cursor_pointer()
                .child(toolbar_icon("panel"))
                .focusable()
                .tab_stop(true)
                .role(Role::Button)
                .aria_label(panel_label.clone())
                .tooltip(move |_, cx| {
                    cx.new(|_| ActionTooltip {
                        text: panel_label.clone(),
                        theme,
                    })
                    .into()
                })
                .aria_toggled(if ide.ui.panel_open {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
                .on_key_down(cx.listener(|ide, event: &KeyDownEvent, _, cx| {
                    run_toolbar_key(ide, event, cx, IdeCommand::ToggleOutputPanel);
                }))
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.execute_command(IdeCommand::ToggleOutputPanel, None, cx);
                })),
        )
        .child(toolbar_toggle_button(ide, cx, theme))
        .into_any_element()
}

fn toolbar_toggle_button(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
    theme: ide_theme::Theme,
) -> gpui::AnyElement {
    let collapsed = ide.ui.toolbar_collapsed;
    let label = ide
        .preferences
        .i18n
        .t(if collapsed {
            "toolbar.show"
        } else {
            "toolbar.hide"
        })
        .to_owned();
    div()
        .id("toolbar-collapse-toggle")
        .mx_0()
        .px_1()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .text_color(rgb(theme.comment))
        .hover(|style| {
            style
                .bg(rgb(theme.background))
                .text_color(rgb(theme.foreground))
        })
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(move |_, cx| {
            cx.new(|_| ActionTooltip {
                text: label.clone(),
                theme,
            })
            .into()
        })
        .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
        .on_click(cx.listener(|ide, _, _, cx| {
            ide.ui.toolbar_collapsed = !ide.ui.toolbar_collapsed;
            cx.notify();
        }))
        .on_key_down(cx.listener(|ide, event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                ide.ui.toolbar_collapsed = !ide.ui.toolbar_collapsed;
                cx.notify();
            }
        }))
        .child(toolbar_icon(if collapsed {
            "chevron-down"
        } else {
            "chevron-up"
        }))
        .into_any_element()
}

pub(crate) fn editor_tab_strip(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let mut strip = div()
        .id("editor-tab-strip")
        .h(px(EDITOR_TAB_STRIP_HEIGHT))
        .min_h(px(EDITOR_TAB_STRIP_HEIGHT))
        .flex()
        .items_center()
        .overflow_x_scroll()
        .role(Role::TabList)
        .aria_label(ide.preferences.i18n.t("a11y.open_documents"))
        .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "tab" {
                if event.keystroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
        }))
        .bg(rgb(theme.panel))
        .border_b_1()
        .border_color(rgb(theme.background));
    for (index, tab) in ide.workspace.tabs.iter().enumerate() {
        let file_name = tab
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let duplicate_name = ide
            .workspace
            .tabs
            .iter()
            .filter(|other| {
                other
                    .path
                    .file_name()
                    .is_some_and(|name| name == file_name.as_str())
            })
            .count()
            > 1;
        let name = if duplicate_name {
            tab.path
                .strip_prefix(&ide.workspace.root)
                .unwrap_or(&tab.path)
                .display()
                .to_string()
        } else {
            file_name
        };
        let dirty = tab.buffer.is_modified();
        let active = ide.editor.active == Some(index);
        let secondary = ide.editor.split_view && ide.editor.split_tab == Some(index);
        let tab_path = tab.path.clone();
        let keyboard_path = tab.path.clone();
        let tooltip_path = tab.path.display().to_string();
        let mut item = div()
            .id(format!("editor-tab-{index}"))
            .h(px(EDITOR_TAB_STRIP_HEIGHT))
            .px_3()
            .flex_none()
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .role(Role::Tab)
            .aria_label(if dirty {
                format!("{name}, modified")
            } else {
                name.clone()
            })
            .aria_selected(active)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(ide.workspace.tabs.len())
            .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
            .flex()
            .items_center()
            .gap_2()
            .bg(if active {
                rgb(theme.background)
            } else {
                rgb(theme.panel)
            })
            .border_t_1()
            .border_color(if active {
                rgb(theme.accent)
            } else {
                rgb(theme.panel)
            })
            .text_size(px(12.))
            .text_color(if active {
                rgb(theme.foreground)
            } else if secondary {
                rgb(0x61afef)
            } else {
                rgb(theme.comment)
            })
            .tooltip(move |_, cx| {
                cx.new(|_| TabPathTooltip {
                    path: tooltip_path.clone(),
                    theme,
                })
                .into()
            })
            .child(if dirty {
                format!("{name} •")
            } else {
                name.clone()
            })
            .on_click(cx.listener(move |ide, _, _, cx| {
                if let Some(index) = ide
                    .workspace
                    .tabs
                    .iter()
                    .position(|tab| tab.path == tab_path)
                    && ide.editor.active != Some(index)
                {
                    ide.cancel_lsp_request(LspRequestKind::Hover);
                    ide.cancel_lsp_request(LspRequestKind::Completion);
                    ide.cancel_lsp_request(LspRequestKind::InlayHints);
                    ide.language.hover_generation = ide.language.hover_generation.wrapping_add(1);
                    ide.language.inlay_generation = ide.language.inlay_generation.wrapping_add(1);
                    ide.activate_document_tab(index);
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(move |ide, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "enter" | "space" => {
                        if let Some(index) = ide
                            .workspace
                            .tabs
                            .iter()
                            .position(|tab| tab.path == keyboard_path)
                        {
                            ide.activate_document_tab(index);
                            cx.notify();
                        }
                    }
                    "delete" | "backspace" => {
                        if let Some(index) = ide
                            .workspace
                            .tabs
                            .iter()
                            .position(|tab| tab.path == keyboard_path)
                        {
                            ide.close_tab(index, cx);
                        }
                    }
                    _ => {}
                }
            }));
        let close_path = tab.path.clone();
        let close_keyboard_path = tab.path.clone();
        item = item.child(
            div()
                .id(format!("close-tab-{index}"))
                .px_1()
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .role(Role::Button)
                .aria_label(format!(
                    "{}: {name}",
                    ide.preferences.i18n.t("a11y.close_tab")
                ))
                .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
                .text_color(rgb(0x7f8793))
                .hover(|style| style.text_color(rgb(theme.foreground)))
                .child(toolbar_icon("close"))
                .on_click(cx.listener(move |ide, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(index) = ide
                        .workspace
                        .tabs
                        .iter()
                        .position(|tab| tab.path == close_path)
                    {
                        ide.close_tab(index, cx);
                    }
                }))
                .on_key_down(cx.listener(move |ide, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                        cx.stop_propagation();
                        if let Some(index) = ide
                            .workspace
                            .tabs
                            .iter()
                            .position(|tab| tab.path == close_keyboard_path)
                        {
                            ide.close_tab(index, cx);
                        }
                    }
                })),
        );
        strip = strip.child(item);
    }
    strip.child(
        div()
            .id("new-tab-button")
            .h(px(EDITOR_TAB_STRIP_HEIGHT))
            .px_2()
            .flex_none()
            .flex()
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(ide.preferences.i18n.t("a11y.new_tab"))
            .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
            .items_center()
            .cursor_pointer()
            .focusable()
            .text_size(px(16.))
            .text_color(rgb(theme.comment))
            .hover(|style| {
                style
                    .bg(rgb(theme.background))
                    .text_color(rgb(theme.foreground))
            })
            .child("+")
            .focusable()
            .on_key_down(cx.listener(|ide, event: &KeyDownEvent, _, cx| {
                run_toolbar_key(ide, event, cx, IdeCommand::NewFile);
            }))
            .on_click(
                cx.listener(|ide, _, _, cx| ide.execute_command(IdeCommand::NewFile, None, cx)),
            ),
    )
}

#[derive(Clone, Copy)]
pub(crate) enum DebugButton {
    Start,
    Continue,
    Pause,
    Restart,
    Next,
    StepIn,
    StepOut,
    Stop,
}

pub(crate) fn debug_button(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
    key: &'static str,
    action: DebugButton,
) -> gpui::AnyElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let lifecycle = ide.debugger.lifecycle;
    let available = match action {
        DebugButton::Start => lifecycle.can_start(),
        DebugButton::Continue => lifecycle.can_continue(),
        DebugButton::Pause => lifecycle.can_pause(),
        DebugButton::Restart => lifecycle.can_restart(),
        DebugButton::Next | DebugButton::StepIn | DebugButton::StepOut => lifecycle.can_step(),
        DebugButton::Stop => lifecycle.can_stop(),
    };
    if !available {
        return div().into_any_element();
    }
    let label = ide.preferences.i18n.t(key).to_owned();
    let command = debug_button_command(action);
    let shortcut = command.shortcut();
    let tooltip = if shortcut.is_empty() {
        label.clone()
    } else {
        format!("{label} · {shortcut}")
    };
    div()
        .id(format!("debug-{key}"))
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(label.clone())
        .when(!shortcut.is_empty(), |button| {
            button.aria_keyshortcuts(shortcut.clone())
        })
        .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
        .tooltip(move |_, cx| {
            cx.new(|_| ActionTooltip {
                text: tooltip.clone(),
                theme,
            })
            .into()
        })
        .mx_0()
        .px_1()
        .py_1()
        .rounded_md()
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(theme.foreground))
        .rounded_sm()
        .hover(|style| style.bg(rgb(theme.background)))
        .focusable()
        .on_click(cx.listener(move |ide, _, _, cx| {
            ide.execute_command(debug_button_command(action), None, cx);
        }))
        .on_key_down(cx.listener(move |ide, event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                ide.execute_command(debug_button_command(action), None, cx);
            }
        }))
        .child(toolbar_icon(debug_button_icon(action)))
        .into_any_element()
}

pub(crate) fn cargo_button(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
    key: &'static str,
    icon: &'static str,
    action: CargoAction,
) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let label = ide.preferences.i18n.t(key).to_owned();
    let command = IdeCommand::from_cargo_action(action);
    let shortcut = command.shortcut();
    let tooltip = if shortcut.is_empty() {
        label.clone()
    } else {
        format!("{label} · {shortcut}")
    };
    div()
        .id(format!("cargo-{icon}"))
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(label.clone())
        .when(!shortcut.is_empty(), |button| {
            button.aria_keyshortcuts(shortcut.clone())
        })
        .focus_visible(|style| style.border_1().border_color(rgb(theme.accent)))
        .tooltip(move |_, cx| {
            cx.new(|_| ActionTooltip {
                text: tooltip.clone(),
                theme,
            })
            .into()
        })
        .mx_0()
        .px_1()
        .py_1()
        .rounded_sm()
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(theme.foreground))
        .hover(|style| style.bg(rgb(theme.background)))
        .on_click(cx.listener(move |ide, _, _, cx| {
            ide.execute_command(IdeCommand::from_cargo_action(action), None, cx);
        }))
        .on_key_down(cx.listener(move |ide, event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                ide.execute_command(IdeCommand::from_cargo_action(action), None, cx);
            }
        }))
        .child(toolbar_icon(icon))
}

fn debug_button_icon(action: DebugButton) -> &'static str {
    match action {
        DebugButton::Start => "debug",
        DebugButton::Continue => "run",
        DebugButton::Pause => "pause",
        DebugButton::Restart => "restart",
        DebugButton::Next => "step-over",
        DebugButton::StepIn => "step-into",
        DebugButton::StepOut => "step-out",
        DebugButton::Stop => "stop",
    }
}

fn debug_button_command(action: DebugButton) -> IdeCommand {
    match action {
        DebugButton::Start => IdeCommand::DebugStart,
        DebugButton::Continue => IdeCommand::DebugContinue,
        DebugButton::Pause => IdeCommand::DebugPause,
        DebugButton::Restart => IdeCommand::DebugRestart,
        DebugButton::Next => IdeCommand::DebugStepOver,
        DebugButton::StepIn => IdeCommand::DebugStepInto,
        DebugButton::StepOut => IdeCommand::DebugStepOut,
        DebugButton::Stop => IdeCommand::DebugStop,
    }
}

fn run_toolbar_key(
    ide: &mut RustIde,
    event: &KeyDownEvent,
    cx: &mut Context<RustIde>,
    command: IdeCommand,
) {
    if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
        ide.execute_command(command, None, cx);
    }
}

pub(crate) fn toolbar_icon(name: &str) -> impl IntoElement {
    svg()
        .data(ide_theme::icon(name).unwrap_or_default())
        .size(px(15.))
        .text_color(rgb(0x7f8793))
        .flex_shrink_0()
}

pub(crate) fn bottom_panel(
    ide: &mut RustIde,
    window: &mut Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    if !ide.ui.panel_open {
        return div().h(px(0.)).into_any_element();
    }
    let panel_height = bottom_panel_height(ide);
    let mut panel = div()
        .h(px(panel_height))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(theme.panel))
        .border_t_1()
        .border_color(rgb(theme.background))
        .child(
            div()
                .h(px(28.))
                .px_3()
                .flex()
                .items_center()
                .gap_4()
                .text_xs()
                .text_color(rgb(theme.comment))
                .child(
                    div()
                        .id("panel-tab-inspector")
                        .cursor_pointer()
                        .child(ide.preferences.i18n.t("panel.inspector").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.open_workspace_inspector(cx);
                            }),
                        ),
                )
                .child(
                    div()
                        .id("panel-tab-cargo")
                        .cursor_pointer()
                        .child(ide.preferences.i18n.t("panel.cargo_center").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.ui.panel_tab = PanelTab::CargoCenter;
                                ide.ui.panel_input = None;
                                ide.terminal.focused = false;
                                if ide.cargo_center.metadata_status == MetadataStatus::Failed {
                                    ide.reload_cargo_center(cx);
                                }
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("panel-tab-tests")
                        .cursor_pointer()
                        .child(ide.preferences.i18n.t("panel.test_explorer").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.open_test_explorer(false, cx);
                            }),
                        ),
                )
                .child(
                    div()
                        .cursor_pointer()
                        .child(ide.preferences.i18n.t("panel.output").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.ui.panel_tab = PanelTab::Output;
                                ide.terminal.focused = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .cursor_pointer()
                        .child(ide.preferences.i18n.t("panel.problems").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.ui.panel_tab = PanelTab::Problems;
                                ide.terminal.focused = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("panel-tab-debug")
                        .cursor_pointer()
                        .text_color(
                            if matches!(
                                ide.debugger.lifecycle,
                                DebugLifecycle::Building
                                    | DebugLifecycle::Starting
                                    | DebugLifecycle::Running
                                    | DebugLifecycle::Stopped
                            ) {
                                rgb(0xe5c07b)
                            } else {
                                rgb(theme.comment)
                            },
                        )
                        .child(format!(
                            "{}{}",
                            if ide.debugger.lifecycle.is_active() {
                                "● "
                            } else {
                                ""
                            },
                            ide.preferences.i18n.t("panel.debug")
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.ui.panel_tab = PanelTab::Debug;
                                ide.terminal.focused = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("panel-tab-source-control")
                        .cursor_pointer()
                        .child(ide.preferences.i18n.t("panel.source_control").to_owned())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.open_source_control(cx);
                            }),
                        ),
                )
                .child(
                    div()
                        .cursor_pointer()
                        .child(ide.preferences.i18n.t("panel.terminal").to_owned())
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
                        .hover(|style| style.text_color(rgb(theme.foreground)))
                        .child("×")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| {
                                ide.ui.panel_open = false;
                                ide.terminal.focused = false;
                                cx.notify();
                            }),
                        ),
                ),
        );
    if ide.ui.panel_tab == PanelTab::Inspector {
        ide.terminal.focused = false;
        panel = panel.child(inspector_body(ide, cx));
        return panel.into_any_element();
    }
    if ide.ui.panel_tab == PanelTab::CargoCenter {
        ide.terminal.focused = false;
        panel = panel.child(cargo_center_body(ide, cx));
        return panel.into_any_element();
    }
    if ide.ui.panel_tab == PanelTab::TestExplorer {
        ide.terminal.focused = false;
        panel = panel.child(test_explorer_body(ide, cx));
        return panel.into_any_element();
    }
    if ide.ui.panel_tab == PanelTab::Debug {
        panel = panel.child(debug_panel_body(ide, cx));
        return panel.into_any_element();
    }
    if ide.ui.panel_tab == PanelTab::SourceControl {
        panel = panel.child(source_control_body(ide, cx));
        return panel.into_any_element();
    }
    if ide.ui.panel_tab == PanelTab::LspLogs {
        panel = panel.child(lsp_logs_body(ide, cx));
        return panel.into_any_element();
    }
    if ide.ui.panel_tab == PanelTab::Terminal {
        // Geometry is applied after layout, never during render: `resize`
        // issues a PTY ioctl and can reflow the whole terminal screen.
        let viewport = window.viewport_size();
        let available_width = f32::from(viewport.width)
            - if ide.ui.sidebar_open {
                EXPLORER_WIDTH
            } else {
                0.0
            }
            - 24.0;
        let cols = (available_width / 8.0).max(20.0) as u16;
        let rows = ((bottom_panel_height(ide) - 28.0 - 8.0) / 16.0).max(4.0) as u16;
        if ide.terminal_size() != (cols, rows) {
            let ide_handle = cx.weak_entity();
            window.defer(cx, move |_, cx| {
                ide_handle
                    .update(cx, |ide, _| ide.resize_terminal(cols, rows))
                    .ok();
            });
        }
        let mut output = div()
            .id("terminal-output")
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .px_3()
            .py_1()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .font_family("DejaVu Sans Mono")
            .text_xs()
            .line_height(px(16.))
            .text_color(rgb(theme.foreground))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ide, _, window, cx| {
                    ide.terminal.focused = true;
                    window.focus(&ide.focus_handle, cx);
                    cx.notify();
                }),
            );
        let font = Font {
            family: "DejaVu Sans Mono".into(),
            ..Font::default()
        };
        let rows = ide.terminal_rows();
        for row in &rows {
            let runs = terminal_text_runs(row, &font);
            output = output.child(
                div()
                    .whitespace_nowrap()
                    .child(StyledText::new(row.text.clone()).with_runs(runs)),
            );
        }
        panel = panel.child(output);
        return panel.into_any_element();
    }
    if ide.ui.panel_tab == PanelTab::Problems {
        ide.terminal.focused = false;
        for problem in &ide.build.problems {
            let problem = problem.clone();
            let (label, tip) = problem_label(&ide.preferences.i18n, &problem);
            let mut row = div()
                .px_3()
                .text_xs()
                .hover(|style| style.bg(rgb(theme.background)))
                .child(label);
            if let Some(tip) = tip {
                row = row.child(div().text_color(rgb(0x7f8793)).child(tip));
            }
            if let Some(code) = problem
                .code
                .as_deref()
                .filter(|code| valid_error_code(code))
                .map(str::to_owned)
            {
                let label = ide.preferences.i18n.t("intel.explain").to_owned();
                row = row.child(
                    div()
                        .id(format!("explain-{code}"))
                        .ml_2()
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(0x3e4451))
                        .text_color(rgb(0x61afef))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.background)))
                        .child(label)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                cx.stop_propagation();
                                ide.explain_error_code(&code, cx);
                            }),
                        ),
                );
            }
            panel = panel.child(row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    if let Some(file) = problem.file.as_ref() {
                        let path = PathBuf::from(file);
                        let path = if path.is_absolute() {
                            path
                        } else {
                            ide.workspace.root.join(path)
                        };
                        ide.open_file_at(path, problem.line.unwrap_or(1) as usize, cx);
                    }
                }),
            ));
        }
        return panel.into_any_element();
    }
    let lines = if ide.build.problems.is_empty() {
        ide.build
            .cargo_output
            .iter()
            .rev()
            .take(80)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
    } else {
        ide.build
            .problems
            .iter()
            .flat_map(|problem| {
                let (label, tip) = problem_label(&ide.preferences.i18n, problem);
                match tip {
                    Some(tip) => vec![label, tip],
                    None => vec![label],
                }
            })
            .collect()
    };
    for line in lines {
        panel = panel.child(
            div()
                .px_3()
                .text_xs()
                .text_color(rgb(theme.foreground))
                .child(line),
        );
    }
    panel.into_any_element()
}

pub(crate) fn localized_diagnostic(i18n: &I18n, diagnostic: &ide_lsp::Diagnostic) -> String {
    if i18n.language() == Language::Es
        && let Some(ide_lsp::NumberOrString::String(code)) = diagnostic.code.as_ref()
        && let Some(translation) = i18n.explain_diagnostic(code)
    {
        return format!("{}: {}", translation.title, diagnostic.message);
    }
    diagnostic.message.clone()
}

pub(crate) fn problem_label(i18n: &I18n, problem: &CargoDiagnostic) -> (String, Option<String>) {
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

pub(crate) fn pending_close_overlay(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    let Some(pending) = ide.editor.pending_close.clone() else {
        return div().into_any_element();
    };
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let count = pending.tabs.len();
    let title = ide.preferences.i18n.t("pending_close.title").to_owned();
    let message = ide.preferences.i18n.t("pending_close.message").to_owned();
    let save_label = ide.preferences.i18n.t("pending_close.save").to_owned();
    let discard_label = ide.preferences.i18n.t("pending_close.discard").to_owned();
    let cancel_label = ide.preferences.i18n.t("pending_close.cancel").to_owned();
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000088))
        .child(
            div()
                .w(px(420.))
                .rounded_md()
                .bg(rgb(theme.panel))
                .border_1()
                .border_color(rgb(theme.comment))
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(theme.foreground))
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.comment))
                        .child(format!("{message} ({count})")),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            div()
                                .id("pending-close-save")
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(theme.accent))
                                .text_color(rgb(theme.background))
                                .cursor_pointer()
                                .child(save_label)
                                .on_click(cx.listener(|ide, _, _, cx| {
                                    ide.confirm_pending_close_save(cx);
                                })),
                        )
                        .child(
                            div()
                                .id("pending-close-discard")
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(theme.panel))
                                .border_1()
                                .border_color(rgb(theme.comment))
                                .text_color(rgb(theme.foreground))
                                .cursor_pointer()
                                .child(discard_label)
                                .on_click(cx.listener(|ide, _, _, cx| {
                                    ide.confirm_pending_close_discard(cx);
                                })),
                        )
                        .child(
                            div()
                                .id("pending-close-cancel")
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(theme.panel))
                                .border_1()
                                .border_color(rgb(theme.comment))
                                .text_color(rgb(theme.foreground))
                                .cursor_pointer()
                                .child(cancel_label)
                                .on_click(cx.listener(|ide, _, _, cx| {
                                    ide.cancel_pending_close(cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}

pub(crate) fn recovery_overlay(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    if ide.editor.recovery.is_none() {
        return div().into_any_element();
    }
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let count = ide.editor.recovery.as_ref().map_or(0, Vec::len);
    let title = ide.preferences.i18n.t("recovery.title").to_owned();
    let restore_label = ide.preferences.i18n.t("recovery.restore").to_owned();
    let discard_label = ide.preferences.i18n.t("recovery.discard").to_owned();
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000088))
        .child(
            div()
                .w(px(420.))
                .rounded_md()
                .bg(rgb(theme.panel))
                .border_1()
                .border_color(rgb(theme.comment))
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(theme.foreground))
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.comment))
                        .child(format!("{} documents", count)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            div()
                                .id("recovery-restore")
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(theme.accent))
                                .text_color(rgb(theme.background))
                                .cursor_pointer()
                                .child(restore_label)
                                .on_click(cx.listener(|ide, _, _, cx| {
                                    ide.restore_recovery_snapshots(cx);
                                })),
                        )
                        .child(
                            div()
                                .id("recovery-discard")
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(theme.panel))
                                .border_1()
                                .border_color(rgb(theme.comment))
                                .text_color(rgb(theme.foreground))
                                .cursor_pointer()
                                .child(discard_label)
                                .on_click(cx.listener(|ide, _, _, cx| {
                                    ide.clear_recovery_snapshots();
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .into_any_element()
}

pub(crate) fn lsp_logs_body(ide: &mut RustIde, _cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let logs = ide.language.lsp_stderr.clone();
    let state = ide.language.lsp_state;
    let server = ide
        .language
        .lsp_server_name
        .clone()
        .unwrap_or_else(|| "rust-analyzer".to_owned());
    let version = ide
        .language
        .lsp_server_version
        .clone()
        .unwrap_or_else(|| "unknown".to_owned());
    let last_error = ide.language.lsp_last_error.clone();
    let status = match state {
        LspServerState::NotStarted => "Not started",
        LspServerState::NotInstalled => "Not installed",
        LspServerState::Starting => "Starting…",
        LspServerState::Initializing => "Initializing…",
        LspServerState::Running => "Running",
        LspServerState::Restarting => "Restarting…",
        LspServerState::Failed => "Failed",
        LspServerState::Stopped => "Stopped",
    };
    let mut panel = div()
        .flex_1()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(theme.background))
        .child(
            div()
                .h(px(28.))
                .px_3()
                .flex()
                .items_center()
                .gap_3()
                .text_xs()
                .text_color(rgb(theme.comment))
                .child(format!("Rust Analyzer Logs — {status}")),
        )
        .child(
            div()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(theme.comment))
                .child(format!("{server} {version}")),
        );
    if let Some(error) = &last_error {
        panel = panel.child(
            div()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(0xe06c75))
                .child(format!("Last error: {error}")),
        );
    }
    if logs.is_empty() {
        panel = panel.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(rgb(theme.comment))
                .child("No logs yet."),
        );
    } else {
        for line in logs.iter().rev().take(200) {
            panel = panel.child(
                div()
                    .px_3()
                    .text_xs()
                    .text_color(rgb(theme.foreground))
                    .child(line.clone()),
            );
        }
    }
    panel
}
