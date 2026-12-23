use super::*;

use ide_cargo::{TargetRef, TestLocation};

#[derive(Clone)]
struct TestNode {
    label: String,
    key: String,
    children: Vec<TestNode>,
    leaf: Option<TestId>,
}

fn insert_test_node(nodes: &mut Vec<TestNode>, segments: &[&str], prefix: &str, id: &TestId) {
    let Some((label, rest)) = segments.split_first() else {
        return;
    };
    let key = format!("{prefix}/{label}");
    let position = match nodes.iter().position(|node| node.label == *label) {
        Some(position) => position,
        None => {
            nodes.push(TestNode {
                label: (*label).to_owned(),
                key: key.clone(),
                children: Vec::new(),
                leaf: None,
            });
            nodes.len() - 1
        }
    };
    if rest.is_empty() {
        nodes[position].leaf = Some(id.clone());
    } else {
        insert_test_node(&mut nodes[position].children, rest, &key, id);
    }
}

fn count_leaves(nodes: &[TestNode]) -> usize {
    nodes
        .iter()
        .map(|node| usize::from(node.leaf.is_some()) + count_leaves(&node.children))
        .sum()
}

#[derive(Clone)]
enum TestRow {
    Package {
        key: String,
        label: String,
        collapsed: bool,
        count: usize,
    },
    Target {
        key: String,
        label: String,
        collapsed: bool,
        count: usize,
        package: String,
        target: TargetRef,
    },
    Group {
        key: String,
        label: String,
        depth: usize,
        count: usize,
    },
    Leaf {
        id: TestId,
        label: String,
        depth: usize,
    },
}

fn flatten_nodes(
    nodes: &[TestNode],
    depth: usize,
    collapsed: &HashSet<String>,
    rows: &mut Vec<TestRow>,
) {
    for node in nodes {
        if let Some(id) = &node.leaf {
            rows.push(TestRow::Leaf {
                id: id.clone(),
                label: node.label.clone(),
                depth,
            });
        }
        if node.children.is_empty() {
            continue;
        }
        rows.push(TestRow::Group {
            key: node.key.clone(),
            label: node.label.clone(),
            depth,
            count: count_leaves(&node.children),
        });
        if !collapsed.contains(&node.key) {
            flatten_nodes(&node.children, depth + 1, collapsed, rows);
        }
    }
}

#[derive(Clone)]
struct TestSnapshot {
    id: TestId,
    location: Option<TestLocation>,
    status: TestStatus,
    output: String,
}

fn status_glyph(status: TestStatus) -> (&'static str, u32) {
    match status {
        TestStatus::NotRun => ("○", 0x7f8793),
        TestStatus::Running => ("◌", 0x61afef),
        TestStatus::Passed => ("✓", 0x98c379),
        TestStatus::Failed => ("✗", 0xe06c75),
        TestStatus::Ignored => ("–", 0xe5c07b),
    }
}

fn run_status_color(status: OperationStatus) -> u32 {
    match status {
        OperationStatus::Running => 0x61afef,
        OperationStatus::Succeeded => 0x98c379,
        OperationStatus::Failed => 0xe06c75,
        OperationStatus::Cancelled => 0xe5c07b,
    }
}

pub(crate) fn test_explorer_body(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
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

    let run_snapshot = ide.tests.run.as_ref().map(|run| {
        (
            run.label.clone(),
            run.running,
            run.status,
            run.elapsed_secs(),
            run.summary.clone(),
            run.error.clone(),
            run.output
                .iter()
                .rev()
                .take(80)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>(),
        )
    });

    let mut toolbar = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(0x181a1f));
    match ide.tests.discovery.status {
        TestDiscoveryStatus::Loading | TestDiscoveryStatus::Idle => {
            toolbar = toolbar.child(t("tests.loading"));
        }
        TestDiscoveryStatus::Failed => {
            toolbar = toolbar.child(div().text_color(rgb(0xe06c75)).child(format!(
                "{}: {}",
                t("tests.failed"),
                ide.tests.discovery.error.clone().unwrap_or_default()
            )));
        }
        TestDiscoveryStatus::Ready => {
            toolbar = toolbar.child(format!(
                "{}: {}",
                t("tests.title"),
                ide.tests.discovery.tests.len()
            ));
            if let Some(elapsed) = ide.tests.discovery.elapsed_ms {
                toolbar = toolbar.child(
                    div()
                        .text_color(rgb(0x7f8793))
                        .child(format!("{}: {elapsed} ms", t("tests.discovery"))),
                );
            }
        }
    }
    toolbar = toolbar
        .child(div().flex_1())
        .child(panel_button(
            "tests-refresh".to_owned(),
            t("tests.refresh"),
            false,
            true,
            |ide, cx| ide.open_test_explorer(true, cx),
            cx,
        ))
        .child(panel_button(
            "tests-run-all".to_owned(),
            t("tests.run_all"),
            false,
            !ide.tests.run_running() && !ide.cargo_center.operation_running(),
            |ide, cx| ide.run_all_tests(cx),
            cx,
        ))
        .child(panel_button(
            "tests-rerun-failed".to_owned(),
            t("tests.rerun_failed"),
            false,
            !ide.tests.run_running()
                && !ide.cargo_center.operation_running()
                && !ide.tests.last_failed.is_empty(),
            |ide, cx| ide.rerun_failed_tests(cx),
            cx,
        ));
    if ide.tests.run_running() || ide.cargo_center.operation_running() {
        toolbar = toolbar.child(panel_button(
            "tests-cancel".to_owned(),
            t("tests.cancel"),
            false,
            true,
            |ide, cx| ide.cancel_cargo_operation(cx),
            cx,
        ));
    }
    body = body.child(toolbar);
    if let Some((label, running, status, elapsed, summary, error, _)) = &run_snapshot {
        let status_label = if *running {
            t("tests.running")
        } else {
            t(status.label_key())
        };
        let mut run_info = div()
            .px_3()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(0x181a1f))
            .child(
                div()
                    .px_1()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(run_status_color(*status)))
                    .text_color(rgb(run_status_color(*status)))
                    .child(status_label),
            )
            .child(
                div()
                    .max_w(px(150.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label.clone()),
            )
            .child(div().text_color(rgb(0x98c379)).child(format!(
                "{} {}",
                t("tests.passed"),
                summary.passed
            )))
            .child(div().text_color(rgb(0xe06c75)).child(format!(
                "{} {}",
                t("tests.failed_count"),
                summary.failed
            )))
            .child(div().text_color(rgb(0xe5c07b)).child(format!(
                "{} {}",
                t("tests.ignored"),
                summary.ignored
            )))
            .child(div().child(format!(
                "{} {} · {:.2}s",
                t("tests.total"),
                summary.total,
                summary.duration_secs
            )))
            .child(
                div()
                    .text_color(rgb(0x7f8793))
                    .child(format!("{elapsed:.1}s")),
            );
        if let Some(error) = error {
            run_info = run_info.child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(rgb(0xe06c75))
                    .child(error.clone()),
            );
        }
        body = body.child(run_info);
    }

    let filter_active = ide.ui.panel_input == Some(PanelInput::TestFilter);
    let query = ide.tests.discovery.query.clone();
    let filter_text = if query.is_empty() {
        t("tests.filter_hint")
    } else {
        query.clone()
    };
    let mut filter_row = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(0x181a1f));
    filter_row = filter_row
        .child(
            div()
                .text_color(rgb(0x7f8793))
                .child(format!("{}:", t("tests.filter"))),
        )
        .child(
            div()
                .id("tests-filter-input")
                .flex_1()
                .px_2()
                .py(px(1.))
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(if filter_active { 0x61afef } else { 0x3e4451 }))
                .bg(rgb(0x1e2228))
                .text_color(rgb(if query.is_empty() { 0x636d83 } else { 0xd7dae0 }))
                .cursor_text()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(filter_text)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|ide, _, window, cx| {
                        ide.terminal.focused = false;
                        ide.ui.panel_input = Some(PanelInput::TestFilter);
                        window.focus(&ide.focus_handle, cx);
                        cx.notify();
                    }),
                ),
        );
    body = body.child(filter_row);

    match ide.tests.discovery.status {
        TestDiscoveryStatus::Loading | TestDiscoveryStatus::Idle => {
            body = body.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0x7f8793))
                    .child(t("tests.loading")),
            );
            return body.into_any_element();
        }
        TestDiscoveryStatus::Failed => {
            body = body.child(
                div()
                    .flex_1()
                    .p_3()
                    .text_color(rgb(0xe06c75))
                    .child(format!(
                        "{}: {}",
                        t("tests.failed"),
                        ide.tests.discovery.error.clone().unwrap_or_default()
                    )),
            );
            return body.into_any_element();
        }
        TestDiscoveryStatus::Ready => {}
    }
    if ide.tests.discovery.tests.is_empty() {
        body = body.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0x7f8793))
                .child(t("tests.empty")),
        );
        return body.into_any_element();
    }

    let tests = ide
        .tests
        .discovery
        .tests
        .iter()
        .map(|test| TestSnapshot {
            id: test.id.clone(),
            location: test.location.clone(),
            status: test.status,
            output: test.output.clone(),
        })
        .collect::<Vec<_>>();
    let collapsed = ide.tests.collapsed.clone();
    let workspace_root = ide.workspace.root.clone();
    let selected_id = ide.tests.discovery.selected.clone();
    let query_lower = query.to_lowercase();
    let matches_query = |test: &TestSnapshot| {
        query_lower.is_empty() || test.id.name.to_lowercase().contains(&query_lower)
    };
    let mut rows = Vec::new();
    if let Some(project) = ide.cargo_center.project.clone() {
        for package in &project.packages {
            let package_tests = tests
                .iter()
                .filter(|test| test.id.package == package.name && matches_query(test))
                .collect::<Vec<_>>();
            if package_tests.is_empty() {
                continue;
            }
            let package_key = format!("pkg:{}", package.name);
            let package_collapsed = collapsed.contains(&package_key);
            rows.push(TestRow::Package {
                key: package_key.clone(),
                label: package.name.clone(),
                collapsed: package_collapsed,
                count: package_tests.len(),
            });
            if package_collapsed {
                continue;
            }
            for target in &package.targets {
                let target_ref = target.reference();
                let target_tests = package_tests
                    .iter()
                    .filter(|test| test.id.target == target_ref)
                    .copied()
                    .collect::<Vec<_>>();
                if target_tests.is_empty() {
                    continue;
                }
                let target_key = format!(
                    "target:{}:{}:{}",
                    package.name,
                    target.kind.label(),
                    target.name
                );
                let target_collapsed = collapsed.contains(&target_key);
                rows.push(TestRow::Target {
                    key: target_key.clone(),
                    label: format!("{}  {}", target.kind.label(), target.name),
                    collapsed: target_collapsed,
                    count: target_tests.len(),
                    package: package.name.clone(),
                    target: target_ref.clone(),
                });
                if target_collapsed {
                    continue;
                }
                let mut nodes = Vec::new();
                for test in target_tests {
                    let segments = if test.id.is_doctest || !test.id.name.contains("::") {
                        vec![test.id.name.as_str()]
                    } else {
                        test.id.name.split("::").collect::<Vec<_>>()
                    };
                    insert_test_node(&mut nodes, &segments, &target_key, &test.id);
                }
                flatten_nodes(&nodes, 0, &collapsed, &mut rows);
            }
        }
    }

    let mut split = div().flex_1().min_h(px(0.)).flex().overflow_hidden();
    let mut tree = div()
        .id("tests-tree")
        .w(px(430.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py_1()
        .border_r_1()
        .border_color(rgb(0x181a1f));
    for (index, row) in rows.into_iter().enumerate() {
        match row {
            TestRow::Package {
                key,
                label,
                collapsed,
                count,
            } => {
                let package_name = label.clone();
                let toggle_key = key.clone();
                tree = tree.child(
                    div()
                        .id(format!("test-pkg-{index}"))
                        .h(px(22.))
                        .pl(px(8.))
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xe5c07b))
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                cx.stop_propagation();
                                if !ide.tests.collapsed.remove(&toggle_key) {
                                    ide.tests.collapsed.insert(toggle_key.clone());
                                }
                                cx.notify();
                            }),
                        )
                        .child(if collapsed { "▸" } else { "▾" })
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(label),
                        )
                        .child(div().text_color(rgb(0x7f8793)).child(count.to_string()))
                        .child(panel_button(
                            format!("test-pkg-run-{index}"),
                            "▶".to_owned(),
                            false,
                            true,
                            move |ide, cx| ide.run_test_package(package_name.clone(), cx),
                            cx,
                        )),
                );
            }
            TestRow::Target {
                key,
                label,
                collapsed,
                count,
                package,
                target,
            } => {
                let toggle_key = key.clone();
                tree = tree.child(
                    div()
                        .id(format!("test-target-{index}"))
                        .h(px(22.))
                        .pl(px(22.))
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(rgb(0xb8bec9))
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                cx.stop_propagation();
                                if !ide.tests.collapsed.remove(&toggle_key) {
                                    ide.tests.collapsed.insert(toggle_key.clone());
                                }
                                cx.notify();
                            }),
                        )
                        .child(if collapsed { "▸" } else { "▾" })
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(label),
                        )
                        .child(div().text_color(rgb(0x7f8793)).child(count.to_string()))
                        .child(panel_button(
                            format!("test-target-run-{index}"),
                            "▶".to_owned(),
                            false,
                            true,
                            move |ide, cx| {
                                ide.run_test_target(package.clone(), target.clone(), cx);
                            },
                            cx,
                        )),
                );
            }
            TestRow::Group {
                key,
                label,
                depth,
                count,
            } => {
                let toggle_key = key.clone();
                tree = tree.child(
                    div()
                        .id(format!("test-group-{index}"))
                        .h(px(22.))
                        .pl(px(36. + depth as f32 * 12.))
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(rgb(0xabb2bf))
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                cx.stop_propagation();
                                if !ide.tests.collapsed.remove(&toggle_key) {
                                    ide.tests.collapsed.insert(toggle_key.clone());
                                }
                                cx.notify();
                            }),
                        )
                        .child("▾")
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(format!("{label}::")),
                        )
                        .child(div().text_color(rgb(0x7f8793)).child(count.to_string())),
                );
            }
            TestRow::Leaf { id, label, depth } => {
                let test = tests.iter().find(|test| test.id == id);
                let status = test.map_or(TestStatus::NotRun, |test| test.status);
                let (glyph, glyph_color) = status_glyph(status);
                let selected = selected_id.as_ref() == Some(&id);
                let select_id = id.clone();
                let run_id = id.clone();
                let text_color = if status == TestStatus::Failed {
                    0xe06c75
                } else if status == TestStatus::Ignored {
                    0x9da5b4
                } else {
                    0xd0d4dc
                };
                tree = tree.child(
                    div()
                        .id(format!("test-leaf-{index}"))
                        .h(px(22.))
                        .pl(px(36. + depth as f32 * 12.))
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_size(px(12.))
                        .bg(rgb(if selected { 0x3e4451 } else { 0x21252b }))
                        .text_color(rgb(text_color))
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, _, _, cx| {
                                cx.stop_propagation();
                                ide.tests.discovery.selected = Some(select_id.clone());
                                cx.notify();
                            }),
                        )
                        .child(div().w(px(12.)).text_color(rgb(glyph_color)).child(glyph))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(label),
                        )
                        .child(panel_button(
                            format!("test-leaf-run-{index}"),
                            "▶".to_owned(),
                            false,
                            true,
                            move |ide, cx| {
                                ide.tests.discovery.selected = Some(run_id.clone());
                                ide.run_test_by_id(run_id.clone(), cx);
                            },
                            cx,
                        )),
                );
            }
        }
    }
    split = split.child(tree);

    let mut details = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .px_3()
        .py_1()
        .gap_1();
    let selected_test = selected_id
        .as_ref()
        .and_then(|selected| tests.iter().find(|test| &test.id == selected));
    if let Some(test) = selected_test {
        let (_, glyph_color) = status_glyph(test.status);
        details = details
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xd7dae0))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(test.id.name.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .text_color(rgb(0x9da5b4))
                    .child(format!("{}: {}", t("tests.package"), test.id.package))
                    .child(format!(
                        "{}: {} {}",
                        t("tests.target"),
                        test.id.target.kind.label(),
                        test.id.target.name
                    ))
                    .child(div().text_color(rgb(glyph_color)).child(format!(
                        "{}: {}",
                        t("tests.status"),
                        t(test.status.label_key())
                    )))
                    .child(format!(
                        "{}: {}",
                        t("tests.duration"),
                        if test.status == TestStatus::Passed || test.status == TestStatus::Failed {
                            run_snapshot
                                .as_ref()
                                .filter(|(_, _, _, _, _, _, _)| ide.tests.run_scope.len() == 1)
                                .map(|(_, _, _, _, summary, _, _)| {
                                    format!("{:.2}s", summary.duration_secs)
                                })
                                .unwrap_or_else(|| "—".to_owned())
                        } else {
                            "—".to_owned()
                        }
                    )),
            )
            .child(if let Some(location) = &test.location {
                let relative = display_location_path(&location.path, &workspace_root);
                let path = location.path.clone();
                let line = location.line;
                div()
                    .id("test-detail-location")
                    .cursor_pointer()
                    .text_color(rgb(0x61afef))
                    .hover(|style| style.text_color(rgb(0xd7dae0)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            cx.stop_propagation();
                            ide.open_file_at(path.clone(), line, cx);
                        }),
                    )
                    .child(format!(
                        "{}: {}:{line}  [{}]",
                        t("tests.location"),
                        relative,
                        t("tests.jump")
                    ))
                    .into_any_element()
            } else {
                div()
                    .text_color(rgb(0x636d83))
                    .child(format!(
                        "{}: {}",
                        t("tests.location"),
                        t("tests.no_location")
                    ))
                    .into_any_element()
            });
        let mut output_lines = if !test.output.is_empty() {
            test.output
                .lines()
                .rev()
                .take(120)
                .map(str::to_owned)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
        } else if let Some((_, _, _, _, _, _, run_output)) = &run_snapshot
            && !run_output.is_empty()
            && test.status != TestStatus::Passed
        {
            run_output.clone()
        } else {
            Vec::new()
        };
        if output_lines.is_empty() {
            output_lines.push(t("tests.no_output"));
        }
        let mut output_view = div()
            .id("tests-detail-output")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .mt_1()
            .px_2()
            .py_1()
            .rounded(px(3.))
            .bg(rgb(0x1b1f24))
            .font_family("DejaVu Sans Mono")
            .text_color(rgb(if test.output.is_empty() {
                0x7f8793
            } else {
                0xe6e9ef
            }));
        for line in output_lines {
            output_view = output_view.child(div().whitespace_nowrap().child(line));
        }
        details = details
            .child(div().text_color(rgb(0x7f8793)).child(t("tests.output")))
            .child(output_view);
    } else {
        details = details.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0x636d83))
                .child(t("tests.no_selection")),
        );
    }
    split = split.child(details);
    body = body.child(split);
    body.into_any_element()
}
