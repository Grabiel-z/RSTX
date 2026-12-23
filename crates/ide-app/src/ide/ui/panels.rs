use super::*;

pub(crate) fn top_bar(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let mut bar = div()
        .h(px(33.))
        .min_h(px(33.))
        .flex()
        .items_center()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_b_1()
        .border_color(rgb(0x181a1f));
    for (index, tab) in ide.workspace.tabs.iter().enumerate() {
        let name = tab
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let dirty = tab.buffer.is_modified();
        let active = ide.editor.active == Some(index);
        let secondary = ide.editor.split_view && ide.editor.split_tab == Some(index);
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
                    if ide.editor.split_view && ide.editor.split_active {
                        ide.editor.split_tab = ide.editor.active;
                    }
                    ide.editor.active = Some(index);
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
                        if let Some(index) = ide
                            .workspace
                            .tabs
                            .iter()
                            .position(|tab| tab.path == close_path)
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
            .on_click(cx.listener(|ide, _, _, cx| {
                ide.execute_command(IdeCommand::NewFile, None, cx);
            })),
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
            .mx_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .text_size(px(12.))
            .text_color(rgb(0xaeb6c2))
            .hover(|style| style.bg(rgb(0x2c313a)))
            .cursor_pointer()
            .on_click(cx.listener(|ide, _, _, cx| {
                ide.execute_command(IdeCommand::WorkspaceInspector, None, cx);
            }))
            .child(ide.preferences.i18n.t("toolbar.inspector").to_owned()),
    )
    .child(
        div()
            .id("toolbar-cargo-center")
            .mx_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .text_size(px(12.))
            .text_color(rgb(0xaeb6c2))
            .hover(|style| style.bg(rgb(0x2c313a)))
            .cursor_pointer()
            .on_click(cx.listener(|ide, _, _, cx| {
                ide.execute_command(IdeCommand::CargoCenter, None, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(toolbar_icon("run"))
                    .child(ide.preferences.i18n.t("toolbar.cargo").to_owned()),
            ),
    )
    .child(
        div()
            .id("toolbar-test-explorer")
            .mx_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .text_size(px(12.))
            .text_color(rgb(0xaeb6c2))
            .hover(|style| style.bg(rgb(0x2c313a)))
            .cursor_pointer()
            .on_click(cx.listener(|ide, _, _, cx| {
                ide.execute_command(IdeCommand::TestExplorer, None, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(toolbar_icon("test"))
                    .child(ide.preferences.i18n.t("toolbar.tests").to_owned()),
            ),
    )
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
                    .child(ide.preferences.i18n.t("toolbar.panel").to_owned()),
            )
            .on_click(cx.listener(|ide, _, _, cx| {
                ide.execute_command(IdeCommand::ToggleOutputPanel, None, cx);
            })),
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
        .on_click(cx.listener(move |ide, _, _, cx| {
            let command = match action {
                DebugButton::Start => IdeCommand::DebugStart,
                DebugButton::Continue => IdeCommand::DebugContinue,
                DebugButton::Pause => IdeCommand::DebugPause,
                DebugButton::Restart => IdeCommand::DebugRestart,
                DebugButton::Next => IdeCommand::DebugStepOver,
                DebugButton::StepIn => IdeCommand::DebugStepInto,
                DebugButton::StepOut => IdeCommand::DebugStepOut,
                DebugButton::Stop => IdeCommand::DebugStop,
            };
            ide.execute_command(command, None, cx);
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

pub(crate) fn cargo_button(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
    key: &'static str,
    icon: &'static str,
    action: CargoAction,
) -> impl IntoElement {
    let label = ide.preferences.i18n.t(key).to_owned();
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
        .on_click(cx.listener(move |ide, _, _, cx| {
            ide.execute_command(IdeCommand::from_cargo_action(action), None, cx);
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(toolbar_icon(icon))
                .child(label),
        )
}

pub(crate) fn toolbar_icon(name: &str) -> impl IntoElement {
    svg()
        .data(ide_theme::icon(name).unwrap_or_default())
        .size(px(14.))
        .text_color(rgb(0xaeb6c2))
        .flex_shrink_0()
}

pub(crate) fn bottom_panel(
    ide: &mut RustIde,
    window: &mut Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    if !ide.ui.panel_open {
        return div().h(px(0.)).into_any_element();
    }
    let panel_height = bottom_panel_height(ide);
    let mut panel = div()
        .h(px(panel_height))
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
                                rgb(0x9da5b4)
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
                        .hover(|style| style.text_color(rgb(0xd7dae0)))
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
    if ide.ui.panel_tab == PanelTab::Terminal {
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
        let mut visible = rows.iter().collect::<Vec<_>>();
        while visible.len() > 1 && visible.last().is_some_and(|row| row.text.trim().is_empty()) {
            visible.pop();
        }
        let start = visible.len().saturating_sub(8);
        for row in &visible[start..] {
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
                .hover(|style| style.bg(rgb(0x2c313a)))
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
                        .hover(|style| style.bg(rgb(0x2c313a)))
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
        panel = panel.child(div().px_3().text_xs().text_color(rgb(0xb8bec9)).child(line));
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
