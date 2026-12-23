use super::*;

const PANEL_TEXT: u32 = 0xd7dae0;
const PANEL_MUTED: u32 = 0x7f8793;
const PANEL_SURFACE: u32 = 0x1e2228;
const PANEL_BORDER: u32 = 0x3e4451;
const PANEL_SELECTED: u32 = 0x2c313a;

#[allow(clippy::too_many_arguments)]
fn text_field_with_state(
    cx: &mut Context<RustIde>,
    id: &'static str,
    label: String,
    value: String,
    hint: &str,
    input: PanelInput,
    width: f32,
    active: bool,
) -> gpui::AnyElement {
    let empty = value.is_empty();
    let display = if empty { hint.to_owned() } else { value };
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(div().text_color(rgb(PANEL_MUTED)).child(label))
        .child(
            div()
                .id(id)
                .px_2()
                .py(px(1.))
                .w(px(width))
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(if active { 0x61afef } else { PANEL_BORDER }))
                .bg(rgb(PANEL_SURFACE))
                .text_color(rgb(if empty { 0x636d83 } else { PANEL_TEXT }))
                .cursor_text()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(display)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, window, cx| {
                        if let Some(previous) = ide.ui.panel_input
                            && previous != input
                        {
                            ide.finish_debug_panel_input(previous, cx);
                            if matches!(
                                previous,
                                PanelInput::DebugPackage
                                    | PanelInput::DebugBinary
                                    | PanelInput::DebugProgramArgs
                                    | PanelInput::DebugCargoArgs
                                    | PanelInput::DebugCwd
                                    | PanelInput::DebugEnv
                            ) {
                                ide.persist_preferences();
                            }
                        }
                        ide.terminal.focused = false;
                        ide.ui.panel_input = Some(input);
                        window.focus(&ide.focus_handle, cx);
                        cx.notify();
                    }),
                ),
        )
        .into_any_element()
}

fn small_button(
    cx: &mut Context<RustIde>,
    id: &'static str,
    label: String,
    enabled: bool,
    on_click: impl Fn(&mut RustIde, &mut Context<RustIde>) + 'static,
) -> gpui::AnyElement {
    let mut button = div()
        .id(id)
        .px_2()
        .py(px(1.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(PANEL_BORDER))
        .bg(rgb(PANEL_SELECTED))
        .text_color(rgb(if enabled { PANEL_TEXT } else { 0x5c6370 }))
        .child(label);
    if enabled {
        button = button
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x3e4451)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| on_click(ide, cx)),
            );
    }
    button.into_any_element()
}

fn variable_rows(
    nodes: &[VariableNode],
    depth: usize,
    cx: &mut Context<RustIde>,
) -> Vec<gpui::AnyElement> {
    let mut rows = Vec::new();
    for node in nodes {
        let reference = node.reference;
        let expandable = node.expandable();
        let expanded = node.expanded;
        let indent = 8.0 + depth as f32 * 12.0;
        let marker = if node.loading {
            "…".to_owned()
        } else if expandable {
            if expanded {
                "▾".to_owned()
            } else {
                "▸".to_owned()
            }
        } else {
            String::new()
        };
        let name_color = if depth == 0 { 0xc678dd } else { 0x61afef };
        let mut row = div()
            .id(format!("var-{reference}-{depth}"))
            .pl(px(indent))
            .pr_2()
            .py(px(1.))
            .flex()
            .items_start()
            .gap_1()
            .text_xs()
            .hover(|style| style.bg(rgb(PANEL_SELECTED)))
            .child(
                div()
                    .w(px(12.))
                    .flex_shrink_0()
                    .text_color(rgb(PANEL_MUTED))
                    .child(marker),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(name_color))
                    .child(if depth == 0 {
                        node.name.clone()
                    } else {
                        format!("{} =", node.name)
                    }),
            );
        if depth > 0 && !node.value.is_empty() {
            row = row.child(
                div()
                    .min_w(px(0.))
                    .text_color(rgb(PANEL_TEXT))
                    .child(node.value.clone()),
            );
        }
        if let Some(ty) = node.ty.as_ref().filter(|ty| !ty.is_empty() && depth > 0) {
            row = row.child(div().text_color(rgb(PANEL_MUTED)).child(format!(": {ty}")));
        }
        if expandable {
            row = row.cursor_pointer().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    cx.stop_propagation();
                    ide.toggle_variable(reference, cx);
                }),
            );
        }
        rows.push(row.into_any_element());
        if let Some(error) = &node.error {
            rows.push(
                div()
                    .pl(px(indent + 14.0))
                    .pr_2()
                    .text_xs()
                    .text_color(rgb(0xe06c75))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if expanded {
            rows.extend(variable_rows(&node.children, depth + 1, cx));
        }
    }
    rows
}

pub(crate) fn debug_panel_body(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    ide.terminal.focused = false;
    let i18n = &ide.preferences.i18n;
    let state_label = i18n.t(ide.debugger.lifecycle.label_key()).to_owned();
    let status = ide.debugger.status_message.clone().unwrap_or_default();
    let status_colors = match ide.debugger.lifecycle {
        DebugLifecycle::Failed => 0xe06c75,
        DebugLifecycle::Stopped => 0xe5c07b,
        DebugLifecycle::Running | DebugLifecycle::Building | DebugLifecycle::Starting => 0x61afef,
        DebugLifecycle::Terminated => 0x98c379,
        _ => PANEL_MUTED,
    };
    let config = ide.preferences.debug_config.clone();
    let active_input = ide.ui.panel_input;

    let header = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(0x181a1f))
        .text_xs()
        .child(
            div()
                .px_2()
                .rounded(px(3.))
                .bg(rgb(0x282c34))
                .text_color(rgb(status_colors))
                .child(format!("{}: {state_label}", i18n.t("debug.state"))),
        )
        .child(div().text_color(rgb(PANEL_MUTED)).child(status))
        .child(div().flex_1())
        .child(div().text_color(rgb(PANEL_MUTED)).child(format!(
            "{}: {}={} {}={} {}={}",
            i18n.t("debug.capabilities"),
            i18n.t("debug.capabilities.conditional"),
            ide.debugger.capabilities.supports_conditional_breakpoints,
            i18n.t("debug.capabilities.logpoints"),
            ide.debugger.capabilities.supports_log_points,
            i18n.t("debug.capabilities.restart"),
            ide.debugger.capabilities.supports_restart_request
        )));

    let config_row = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_3()
        .flex_wrap()
        .border_b_1()
        .border_color(rgb(0x181a1f))
        .text_xs()
        .child(text_field_with_state(
            cx,
            "debug-package",
            i18n.t("debug.config.package").to_owned(),
            config.package.clone(),
            i18n.t("debug.config.package_hint"),
            PanelInput::DebugPackage,
            110.,
            active_input == Some(PanelInput::DebugPackage),
        ))
        .child(text_field_with_state(
            cx,
            "debug-binary",
            i18n.t("debug.config.binary").to_owned(),
            config.binary.clone(),
            i18n.t("debug.config.binary_hint"),
            PanelInput::DebugBinary,
            110.,
            active_input == Some(PanelInput::DebugBinary),
        ))
        .child(text_field_with_state(
            cx,
            "debug-program-args",
            i18n.t("debug.config.program_args").to_owned(),
            config.program_args.clone(),
            i18n.t("debug.config.args_hint"),
            PanelInput::DebugProgramArgs,
            160.,
            active_input == Some(PanelInput::DebugProgramArgs),
        ))
        .child(text_field_with_state(
            cx,
            "debug-cargo-args",
            i18n.t("debug.config.cargo_args").to_owned(),
            config.cargo_args.clone(),
            i18n.t("debug.config.cargo_args_hint"),
            PanelInput::DebugCargoArgs,
            140.,
            active_input == Some(PanelInput::DebugCargoArgs),
        ))
        .child(text_field_with_state(
            cx,
            "debug-cwd",
            i18n.t("debug.config.cwd").to_owned(),
            config.cwd.clone(),
            i18n.t("debug.config.cwd_hint"),
            PanelInput::DebugCwd,
            120.,
            active_input == Some(PanelInput::DebugCwd),
        ))
        .child(text_field_with_state(
            cx,
            "debug-env",
            i18n.t("debug.config.env").to_owned(),
            config.env.clone(),
            i18n.t("debug.config.env_hint"),
            PanelInput::DebugEnv,
            150.,
            active_input == Some(PanelInput::DebugEnv),
        ))
        .child(small_button(
            cx,
            "debug-profile-toggle",
            format!("{}: {}", i18n.t("debug.config.profile"), config.profile),
            true,
            |ide, cx| ide.toggle_debug_config_flag("profile", cx),
        ))
        .child(small_button(
            cx,
            "debug-inherit-env-toggle",
            format!(
                "{}: {}",
                i18n.t("debug.config.inherit_env"),
                if config.inherit_env {
                    i18n.t("debug.toggle.on")
                } else {
                    i18n.t("debug.toggle.off")
                }
            ),
            true,
            |ide, cx| ide.toggle_debug_config_flag("inherit_env", cx),
        ))
        .child(small_button(
            cx,
            "debug-stop-on-entry-toggle",
            format!(
                "{}: {}",
                i18n.t("debug.config.stop_on_entry"),
                if config.stop_on_entry {
                    i18n.t("debug.toggle.on")
                } else {
                    i18n.t("debug.toggle.off")
                }
            ),
            true,
            |ide, cx| ide.toggle_debug_config_flag("stop_on_entry", cx),
        ));

    // Threads / frames / breakpoints column.
    let threads = ide.debugger.threads.clone();
    let selected_thread = ide.debugger.selected_thread;
    let mut threads_col = div()
        .id("debug-threads-scroll")
        .w(px(210.))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.))
        .overflow_y_scroll()
        .border_r_1()
        .border_color(rgb(0x181a1f))
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .text_xs();
    threads_col = threads_col.child(
        div()
            .text_color(rgb(PANEL_MUTED))
            .child(i18n.t("panel.threads").to_owned()),
    );
    if threads.is_empty() {
        threads_col = threads_col.child(
            div()
                .text_color(rgb(0x5c6370))
                .child(i18n.t("debug.no_threads").to_owned()),
        );
    }
    for thread in &threads {
        let thread_id = thread.id;
        let selected = selected_thread == Some(thread_id);
        threads_col = threads_col.child(
            div()
                .id(format!("debug-thread-{thread_id}"))
                .px_2()
                .py(px(1.))
                .rounded(px(3.))
                .bg(rgb(if selected { 0x3e4451 } else { 0x21252b }))
                .text_color(rgb(if selected { 0xffffff } else { PANEL_TEXT }))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(PANEL_SELECTED)))
                .child(format!("#{} {}", thread.id, thread.name))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.select_debug_thread(thread_id, cx);
                    }),
                ),
        );
    }
    threads_col = threads_col.child(
        div()
            .pt_2()
            .text_color(rgb(PANEL_MUTED))
            .child(i18n.t("panel.call_stack").to_owned()),
    );
    let frames = ide.debugger.frames.clone();
    let selected_frame = ide.debugger.selected_frame;
    if frames.is_empty() {
        threads_col = threads_col.child(
            div()
                .text_color(rgb(0x5c6370))
                .child(i18n.t("debug.no_frames").to_owned()),
        );
    }
    for frame in frames.iter().take(40) {
        let selected = selected_frame == Some(frame.id);
        let frame_clone = frame.clone();
        threads_col = threads_col.child(
            div()
                .id(format!("debug-frame-{}", frame.id))
                .px_2()
                .py(px(1.))
                .rounded(px(3.))
                .bg(rgb(if selected { 0x3e4451 } else { 0x21252b }))
                .text_color(rgb(if selected { 0xffffff } else { PANEL_TEXT }))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(PANEL_SELECTED)))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(format!("{}:{}", frame.name, frame.line))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.select_debug_frame(&frame_clone, cx);
                    }),
                ),
        );
    }
    let breakpoint_rows = ide.debugger.all_breakpoint_rows();
    let selected_breakpoint = ide.debugger.selected_breakpoint.clone();
    threads_col = threads_col.child(
        div()
            .pt_2()
            .text_color(rgb(PANEL_MUTED))
            .child(i18n.t("panel.breakpoints").to_owned()),
    );
    if breakpoint_rows.is_empty() {
        threads_col = threads_col.child(
            div()
                .text_color(rgb(0x5c6370))
                .child(i18n.t("debug.no_breakpoints").to_owned()),
        );
    }
    for (path, line, breakpoint) in breakpoint_rows.iter().take(40) {
        let path = path.clone();
        let line = *line;
        let selected = selected_breakpoint
            .as_ref()
            .is_some_and(|(p, l)| p == &path && *l == line);
        let indicator_color = if !breakpoint.enabled {
            0x5c6370
        } else {
            match breakpoint.verified {
                Some(true) => 0x98c379,
                Some(false) => 0xe06c75,
                None => 0xe5c07b,
            }
        };
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let row = div()
            .id(format!("breakpoint-{line}-{name}"))
            .px_2()
            .py(px(1.))
            .rounded(px(3.))
            .bg(rgb(if selected { 0x3e4451 } else { 0x21252b }))
            .flex()
            .items_center()
            .gap_1()
            .hover(|style| style.bg(rgb(PANEL_SELECTED)))
            .child(
                div()
                    .w(px(8.))
                    .h(px(8.))
                    .rounded_full()
                    .bg(rgb(indicator_color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_color(rgb(PANEL_TEXT))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(format!("{name}:{line}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let path = path.clone();
                            move |ide, _, _, cx| {
                                ide.select_breakpoint(path.clone(), line, cx);
                                if path.is_file() {
                                    ide.open_file_at(path.clone(), line as usize, cx);
                                }
                            }
                        }),
                    ),
            )
            .child(
                div()
                    .id(format!("breakpoint-toggle-{name}-{line}"))
                    .px_1()
                    .cursor_pointer()
                    .text_color(rgb(if breakpoint.enabled {
                        0x98c379
                    } else {
                        0x5c6370
                    }))
                    .child(if breakpoint.enabled { "◉" } else { "○" })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let path = path.clone();
                            move |ide, _, _, cx| {
                                cx.stop_propagation();
                                ide.toggle_breakpoint_enabled(&path, line, cx);
                            }
                        }),
                    ),
            )
            .child(
                div()
                    .id(format!("breakpoint-remove-{name}-{line}"))
                    .px_1()
                    .cursor_pointer()
                    .text_color(rgb(PANEL_MUTED))
                    .child("×")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let path = path.clone();
                            move |ide, _, _, cx| {
                                cx.stop_propagation();
                                ide.remove_breakpoint(&path, line, cx);
                            }
                        }),
                    ),
            );
        threads_col = threads_col.child(row);
    }
    if let Some((path, line)) = selected_breakpoint.clone()
        && let Some(breakpoint) = ide.debugger.breakpoint(&path, line).cloned()
    {
        threads_col = threads_col
            .child(div().pt_2().text_color(rgb(PANEL_MUTED)).child(format!(
                "{} {}:{}",
                i18n.t("debug.breakpoint.selected"),
                path.file_name().unwrap_or_default().to_string_lossy(),
                line
            )))
            .child(text_field_with_state(
                cx,
                "breakpoint-condition",
                i18n.t("debug.breakpoint.condition").to_owned(),
                breakpoint.condition.clone(),
                i18n.t("debug.breakpoint.condition_hint"),
                PanelInput::BreakpointCondition,
                170.,
                active_input == Some(PanelInput::BreakpointCondition),
            ))
            .child(text_field_with_state(
                cx,
                "breakpoint-hit-condition",
                i18n.t("debug.breakpoint.hit").to_owned(),
                breakpoint.hit_condition.clone(),
                i18n.t("debug.breakpoint.hit_hint"),
                PanelInput::BreakpointHit,
                170.,
                active_input == Some(PanelInput::BreakpointHit),
            ))
            .child(text_field_with_state(
                cx,
                "breakpoint-log-message",
                i18n.t("debug.breakpoint.log").to_owned(),
                breakpoint.log_message.clone(),
                i18n.t("debug.breakpoint.log_hint"),
                PanelInput::BreakpointLog,
                170.,
                active_input == Some(PanelInput::BreakpointLog),
            ));
        if let Some(message) = &breakpoint.message {
            threads_col = threads_col.child(div().text_color(rgb(0xe06c75)).child(message.clone()));
        }
    }

    // Variables and watches column.
    let variables = ide.debugger.variables.clone();
    let watches = ide.debugger.watches.clone();
    let watch_input = ide.debugger.watch_input.clone();
    let mut vars_col = div()
        .id("debug-vars-scroll")
        .w(px(300.))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.))
        .overflow_y_scroll()
        .border_r_1()
        .border_color(rgb(0x181a1f))
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .text_xs();
    vars_col = vars_col.child(
        div()
            .text_color(rgb(PANEL_MUTED))
            .child(i18n.t("panel.local_variables").to_owned()),
    );
    if variables.is_empty() {
        vars_col = vars_col.child(
            div()
                .text_color(rgb(0x5c6370))
                .child(i18n.t("debug.no_variables").to_owned()),
        );
    } else {
        for row in variable_rows(&variables, 0, cx) {
            vars_col = vars_col.child(row);
        }
    }
    vars_col = vars_col.child(
        div()
            .pt_2()
            .text_color(rgb(PANEL_MUTED))
            .child(i18n.t("panel.watches").to_owned()),
    );
    for (index, watch) in watches.iter().enumerate() {
        let value_color = if watch.error.is_some() {
            0xe06c75
        } else {
            PANEL_TEXT
        };
        let value = watch
            .error
            .clone()
            .or_else(|| watch.result.clone())
            .unwrap_or_else(|| i18n.t("debug.watch.empty").to_owned());
        vars_col = vars_col.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .flex()
                        .gap_1()
                        .child(
                            div()
                                .text_color(rgb(0x61afef))
                                .child(format!("{} =", watch.expression)),
                        )
                        .child(div().text_color(rgb(value_color)).child(value)),
                )
                .child(
                    div()
                        .id(format!("watch-remove-{index}"))
                        .cursor_pointer()
                        .text_color(rgb(PANEL_MUTED))
                        .child("×")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                ide.remove_debug_watch(index, cx);
                            }),
                        ),
                ),
        );
    }
    vars_col = vars_col
        .child(text_field_with_state(
            cx,
            "debug-watch-input",
            i18n.t("debug.watch.add").to_owned(),
            watch_input,
            i18n.t("debug.watch.hint"),
            PanelInput::DebugWatchInput,
            190.,
            active_input == Some(PanelInput::DebugWatchInput),
        ))
        .child(small_button(
            cx,
            "debug-watch-add-button",
            i18n.t("debug.watch.button").to_owned(),
            true,
            |ide, cx| ide.add_debug_watch(cx),
        ));

    // Console column.
    let console = ide.debugger.console.clone();
    let console_input = ide.debugger.console_input.clone();
    let mut console_col = div()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .text_xs();
    let mut lines = div()
        .id("debug-console-lines")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .p_2()
        .flex()
        .flex_col()
        .gap(px(1.))
        .bg(rgb(0x1b1f24));
    if console.is_empty() {
        lines = lines.child(
            div()
                .text_color(rgb(0x5c6370))
                .child(i18n.t("debug.console.empty").to_owned()),
        );
    }
    for line in console.iter() {
        let color = match line.kind {
            ConsoleKind::Output => PANEL_TEXT,
            ConsoleKind::Input => 0x61afef,
            ConsoleKind::Info => PANEL_MUTED,
            ConsoleKind::Error => 0xe06c75,
        };
        lines = lines.child(
            div()
                .text_color(rgb(color))
                .whitespace_nowrap()
                .child(line.text.clone()),
        );
    }
    console_col = console_col.child(lines).child(
        div()
            .p_2()
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(rgb(0x181a1f))
            .child(text_field_with_state(
                cx,
                "debug-console-input",
                i18n.t("debug.console.input").to_owned(),
                console_input,
                i18n.t("debug.console.hint"),
                PanelInput::DebugConsole,
                280.,
                active_input == Some(PanelInput::DebugConsole),
            ))
            .child(small_button(
                cx,
                "debug-console-evaluate",
                i18n.t("debug.console.evaluate").to_owned(),
                true,
                |ide, cx| ide.submit_debug_console(cx),
            )),
    );

    let columns = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .overflow_hidden()
        .child(threads_col)
        .child(vars_col)
        .child(console_col);

    div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(config_row)
        .child(columns)
        .into_any_element()
}
