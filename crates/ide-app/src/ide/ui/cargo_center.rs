use super::*;

fn status_color(status: OperationStatus) -> u32 {
    match status {
        OperationStatus::Running => 0x61afef,
        OperationStatus::Succeeded => 0x98c379,
        OperationStatus::Failed => 0xe06c75,
        OperationStatus::Cancelled => 0xe5c07b,
    }
}

pub(crate) fn panel_button<F>(
    id: String,
    label: String,
    active: bool,
    enabled: bool,
    action: F,
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement
where
    F: Fn(&mut RustIde, &mut Context<RustIde>) + 'static,
{
    let mut button = div()
        .id(id)
        .px_2()
        .py(px(1.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if active { 0x61afef } else { 0x3e4451 }))
        .bg(rgb(if active { 0x2c313a } else { 0x282c34 }))
        .text_size(px(11.))
        .text_color(rgb(if enabled { 0xd7dae0 } else { 0x5c6370 }))
        .child(label);
    if enabled {
        button = button
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x2c313a)).text_color(rgb(0xffffff)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    cx.stop_propagation();
                    action(ide, cx);
                }),
            );
    }
    button.into_any_element()
}

struct TreeRowStyle {
    selected: bool,
    bold: bool,
    color: u32,
}

fn tree_row<F>(
    id: String,
    label: String,
    style: TreeRowStyle,
    indent: f32,
    action: F,
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement
where
    F: Fn(&mut RustIde, &mut Context<RustIde>) + 'static,
{
    let mut row = div()
        .id(id)
        .h(px(22.))
        .pl(px(indent))
        .pr_2()
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .text_size(px(12.))
        .bg(rgb(if style.selected { 0x3e4451 } else { 0x21252b }))
        .text_color(rgb(if style.selected {
            0xd7dae0
        } else {
            style.color
        }))
        .hover(|style| style.bg(rgb(0x2c313a)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ide, _, _, cx| {
                cx.stop_propagation();
                action(ide, cx);
            }),
        );
    if style.bold {
        row = row.font_weight(FontWeight::SEMIBOLD);
    }
    row.child(
        div()
            .flex_1()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(label),
    )
    .into_any_element()
}

pub(crate) fn cargo_center_body(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let i18n = ide.preferences.i18n.clone();
    let t = |key: &'static str| i18n.t(key).to_owned();
    let mut body = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(theme.panel))
        .text_xs()
        .text_color(rgb(theme.foreground));
    let mut top = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(0x181a1f));
    match (&ide.cargo_center.project, ide.cargo_center.metadata_status) {
        (Some(project), _) => {
            top = top
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(0xe5c07b))
                        .child(format!(
                            "{}: {}",
                            t("cargo_center.workspace"),
                            project.workspace_name
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_color(rgb(0x7f8793))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(project.workspace_root.display().to_string()),
                );
        }
        (None, MetadataStatus::Loading) => {
            top = top.child(t("cargo_center.loading"));
        }
        (None, MetadataStatus::Failed) => {
            top = top.child(div().text_color(rgb(0xe06c75)).child(format!(
                        "{}: {}",
                        t("cargo_center.failed"),
                        ide.cargo_center
                            .metadata_error
                            .clone()
                            .unwrap_or_else(|| t("cargo_center.no_manifest"))
                    )));
        }
        (None, MetadataStatus::Ready) => {
            top = top.child(t("cargo_center.no_manifest"));
        }
    }
    let mut button_group = div()
        .flex()
        .items_center()
        .gap_2()
        .flex_shrink_0()
        .child(panel_button(
            "cargo-center-refresh".to_owned(),
            t("cargo_center.refresh"),
            false,
            true,
            |ide, cx| ide.refresh_cargo_center(cx),
            cx,
        ));
    if ide.cargo_center.operation_running() {
        button_group = button_group.child(panel_button(
            "cargo-center-cancel".to_owned(),
            t("cargo_center.cancel"),
            false,
            true,
            |ide, cx| ide.cancel_cargo_operation(cx),
            cx,
        ));
    }
    top = top.child(button_group);
    body = body.child(top);
    let Some(project) = ide.cargo_center.project.clone() else {
        body = body.child(div().flex_1().p_3().text_color(rgb(0x7f8793)).child(
            match ide.cargo_center.metadata_status {
                MetadataStatus::Loading => t("cargo_center.loading"),
                _ => t("cargo_center.no_manifest"),
            },
        ));
        return body.into_any_element();
    };

    let selected_package = ide.cargo_center.selected_package.clone();
    let selected_target = ide.cargo_center.selected_target.clone();
    let mut split = div().flex_1().min_h(px(0.)).flex().overflow_hidden();
    let mut left = div()
        .id("cargo-center-tree")
        .w(px(250.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py_1()
        .border_r_1()
        .border_color(rgb(0x181a1f));
    let workspace_selected = selected_package.is_none() && selected_target.is_none();
    left = left.child(tree_row(
        "cargo-workspace-row".to_owned(),
        format!("⌄ {}", project.workspace_name),
        TreeRowStyle {
            selected: workspace_selected,
            bold: true,
            color: 0xe5c07b,
        },
        8.,
        |ide, cx| ide.select_cargo_package(None, cx),
        cx,
    ));
    for package in &project.packages {
        let package_name = package.name.clone();
        let package_selected =
            selected_package.as_deref() == Some(package.name.as_str()) && selected_target.is_none();
        left = left.child(tree_row(
            format!("cargo-package-{}", package.name),
            format!("  {} ({})", package.name, package.targets.len()),
            TreeRowStyle {
                selected: package_selected,
                bold: true,
                color: 0xd7dae0,
            },
            14.,
            move |ide, cx| ide.select_cargo_package(Some(package_name.clone()), cx),
            cx,
        ));
        for target in &package.targets {
            let reference = target.reference();
            let target_selected = selected_target.as_ref() == Some(&reference)
                && selected_package.as_deref() == Some(package.name.as_str());
            let package_name = package.name.clone();
            left = left.child(tree_row(
                format!(
                    "cargo-target-{}-{}-{}",
                    package.name,
                    target.kind.label(),
                    target.name
                ),
                format!("    {}  {}", target.kind.label(), target.name),
                TreeRowStyle {
                    selected: target_selected,
                    bold: false,
                    color: 0xb8bec9,
                },
                26.,
                move |ide, cx| {
                    ide.select_cargo_target(package_name.clone(), reference.clone(), cx);
                },
                cx,
            ));
        }
    }
    split = split.child(left);

    let mut right = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden();
    let mut operations = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_1()
        .border_b_1()
        .border_color(rgb(0x181a1f));
    for operation in ide_cargo::CargoOperation::ALL {
        let operation = *operation;
        operations = operations.child(panel_button(
            format!("cargo-op-{}", operation.subcommand()),
            t(operation.label_key()),
            false,
            true,
            move |ide, cx| ide.start_cargo_operation(operation, cx),
            cx,
        ));
    }
    right = right.child(operations);

    let scope_label = match (&selected_package, &selected_target) {
        (Some(package), Some(target)) => {
            format!("{}  {} · {package}", target.kind.label(), target.name)
        }
        (Some(package), None) => format!("{}: {package}", t("tests.label.package")),
        _ => t("cargo_center.whole_workspace"),
    };
    let args_active = ide.ui.panel_input == Some(PanelInput::CargoArgs);
    let args_empty = ide.cargo_center.program_args.is_empty();
    let args_text = if args_empty {
        t("cargo_center.args_hint")
    } else {
        ide.cargo_center.program_args.clone()
    };
    let release = ide.cargo_center.release;
    let mut options = div().px_3().py_1().flex().items_center().gap_2();
    options = options
        .child(
            div()
                .text_color(rgb(0x7f8793))
                .child(format!("{}:", t("cargo_center.selection"))),
        )
        .child(div().text_color(rgb(0xd7dae0)).child(scope_label))
        .child(div().flex_1())
        .child(panel_button(
            "cargo-release-toggle".to_owned(),
            format!(
                "{}: {}",
                t("cargo_center.release"),
                if release {
                    t("cargo_center.on")
                } else {
                    t("cargo_center.off")
                }
            ),
            release,
            true,
            |ide, cx| ide.toggle_cargo_release(cx),
            cx,
        ))
        .child(
            div()
                .text_color(rgb(0x7f8793))
                .child(format!("{}:", t("cargo_center.args"))),
        )
        .child(
            div()
                .id("cargo-args-input")
                .px_2()
                .py(px(1.))
                .min_w(px(110.))
                .max_w(px(220.))
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(if args_active { 0x61afef } else { 0x3e4451 }))
                .bg(rgb(0x1e2228))
                .text_color(rgb(if args_empty { 0x636d83 } else { 0xd7dae0 }))
                .cursor_text()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(args_text)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|ide, _, window, cx| {
                        ide.terminal.focused = false;
                        ide.ui.panel_input = Some(PanelInput::CargoArgs);
                        window.focus(&ide.focus_handle, cx);
                        cx.notify();
                    }),
                ),
        );
    right = right.child(options);

    let operation = ide.cargo_center.operation.as_ref().map(|operation| {
        let keep = 180usize;
        let output = operation
            .output
            .iter()
            .rev()
            .take(keep)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>();
        let diagnostics = operation
            .diagnostics
            .iter()
            .rev()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>();
        (
            operation.status,
            operation.cancelling,
            operation.command_line.clone(),
            operation.exit_code,
            operation.elapsed_secs(),
            output,
            diagnostics,
        )
    });
    if let Some((status, cancelling, command_line, exit_code, elapsed, output, diagnostics)) =
        operation
    {
        let status_label = if cancelling {
            t("cargo_center.cancelling")
        } else {
            t(status.label_key())
        };
        let mut status_row = div()
            .px_3()
            .pb_1()
            .flex()
            .items_center()
            .gap_2()
            .text_color(rgb(0x9da5b4));
        status_row = status_row
            .child(
                div()
                    .px_1()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(status_color(status)))
                    .text_color(rgb(status_color(status)))
                    .child(status_label),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family("DejaVu Sans Mono")
                    .child(command_line),
            )
            .child(div().child(format!(
                    "{} {} · {:.1}s",
                    t("cargo_center.exit"),
                    exit_code
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "—".to_owned()),
                    elapsed
                )));
        right = right.child(status_row);
        let mut output_view = div()
            .id("cargo-center-output")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px_3()
            .py_1()
            .bg(rgb(0x1b1f24))
            .font_family("DejaVu Sans Mono")
            .text_color(rgb(0xd7dae0));
        for diagnostic in diagnostics {
            let file = diagnostic.file.clone();
            let line = diagnostic.line.unwrap_or(1) as usize;
            let location = format!(
                "{}:{}:{}",
                diagnostic.file.as_deref().unwrap_or("cargo"),
                diagnostic.line.unwrap_or(0),
                diagnostic.column.unwrap_or(0)
            );
            let code = diagnostic
                .code
                .as_ref()
                .map(|code| format!("[{code}] "))
                .unwrap_or_default();
            let severity_color = match diagnostic.severity.as_deref() {
                Some("error") => 0xe06c75,
                Some("warning") => 0xe5c07b,
                _ => 0x61afef,
            };
            let row = div()
                .id(format!("cargo-diag-{location}"))
                .whitespace_nowrap()
                .text_color(rgb(severity_color))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(0x2c313a)))
                .child(format!("{location}: {code}{}", diagnostic.message))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        if let Some(file) = file.as_ref() {
                            let path = PathBuf::from(file);
                            let path = if path.is_absolute() {
                                path
                            } else {
                                ide.workspace.root.join(path)
                            };
                            ide.open_file_at(path, line, cx);
                        }
                    }),
                );
            output_view = output_view.child(row);
        }
        for line in output {
            output_view = output_view.child(div().whitespace_nowrap().child(line));
        }
        right = right.child(output_view);
    } else {
        right = right.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0x636d83))
                .child(t("cargo_center.no_operation")),
        );
    }
    split = split.child(right);
    body = body.child(split);
    body.into_any_element()
}
