use super::*;

use ide_cargo::{CargoProject, DependencyGraph, DependencyKind};
use ide_editor::{ModuleNode, ModuleStatus};
use ide_toolchain::ToolStatus;

const MAX_DEP_DEPTH: usize = 6;
const MAX_DEP_ROWS: usize = 600;
const MAX_TRAIT_ROWS: usize = 300;

fn push_unique_string(values: &mut Vec<String>, value: String) {
    if !value.is_empty() && !values.contains(&value) {
        values.push(value);
    }
}

fn module_status_key(status: ModuleStatus) -> &'static str {
    match status {
        ModuleStatus::Resolved => "inspector.modules.status.resolved",
        ModuleStatus::Inline => "inspector.modules.status.inline",
        ModuleStatus::Conditional => "inspector.modules.status.conditional",
        ModuleStatus::Unresolved => "inspector.modules.status.unresolved",
    }
}

fn kind_label(i18n: &I18n, kind: DependencyKind) -> String {
    i18n.t(match kind {
        DependencyKind::Normal => "inspector.deps.kind.normal",
        DependencyKind::Development => "inspector.deps.kind.dev",
        DependencyKind::Build => "inspector.deps.kind.build",
    })
    .to_owned()
}

fn detail_section(title: String) -> gpui::AnyElement {
    div()
        .px_3()
        .pt_2()
        .pb(px(1.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xe5c07b))
        .child(title)
        .into_any_element()
}

fn detail_row(label: String, value: String) -> gpui::AnyElement {
    div()
        .px_3()
        .py(px(1.))
        .flex()
        .items_start()
        .gap_2()
        .text_size(px(11.))
        .child(
            div()
                .w(px(126.))
                .flex_shrink_0()
                .text_color(rgb(0x7f8793))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_color(rgb(0xd7dae0))
                .child(value),
        )
        .into_any_element()
}

fn detail_row_colored(label: String, value: String, color: u32) -> gpui::AnyElement {
    div()
        .px_3()
        .py(px(1.))
        .flex()
        .items_start()
        .gap_2()
        .text_size(px(11.))
        .child(
            div()
                .w(px(126.))
                .flex_shrink_0()
                .text_color(rgb(0x7f8793))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_color(rgb(color))
                .child(value),
        )
        .into_any_element()
}

fn state_message(text: String, error: Option<String>) -> gpui::AnyElement {
    let mut message = div()
        .flex_1()
        .min_h(px(0.))
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(px(12.))
        .text_color(rgb(0x7f8793))
        .child(text);
    if let Some(error) = error {
        message = message.child(div().text_color(rgb(0xe06c75)).child(error));
    }
    message.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn inspector_row<F, G>(
    id: String,
    label: String,
    selected: bool,
    bold: bool,
    color: u32,
    indent: f32,
    chevron: Option<bool>,
    on_click: F,
    on_chevron: Option<G>,
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement
where
    F: Fn(&mut RustIde, &mut Context<RustIde>) + 'static,
    G: Fn(&mut RustIde, &mut Context<RustIde>) + 'static,
{
    let mut row = div()
        .id(id.clone())
        .h(px(22.))
        .min_h(px(22.))
        .pl(px(indent))
        .pr_2()
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .text_size(px(12.))
        .bg(rgb(if selected { 0x3e4451 } else { 0x21252b }))
        .text_color(rgb(if selected { 0xd7dae0 } else { color }))
        .hover(|style| style.bg(rgb(0x2c313a)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ide, _, _, cx| {
                cx.stop_propagation();
                on_click(ide, cx);
            }),
        );
    if bold {
        row = row.font_weight(FontWeight::SEMIBOLD);
    }
    if let Some(expanded) = chevron {
        let mut arrow = div()
            .id(format!("{id}-chevron"))
            .w(px(14.))
            .flex_shrink_0()
            .text_color(rgb(0x7f8793))
            .child(if expanded { "▾" } else { "▸" });
        if let Some(toggle) = on_chevron {
            arrow = arrow.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    cx.stop_propagation();
                    toggle(ide, cx);
                }),
            );
        }
        row = row.child(arrow);
    } else {
        row = row.child(div().w(px(14.)).flex_shrink_0());
    }
    row.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(label),
    )
    .into_any_element()
}

fn toggle_set_entry(set: &mut HashSet<String>, key: &str) {
    if !set.insert(key.to_owned()) {
        set.remove(key);
    }
}

#[derive(Clone)]
struct DependencyRow {
    id: String,
    label: String,
    depth: usize,
    selected: bool,
    has_children: bool,
    collapsed: bool,
    key: String,
    is_package: bool,
    selection: Option<DependencySelection>,
    kinds: Vec<DependencyKind>,
    local: bool,
    git: bool,
    optional: bool,
    transitive: bool,
}

#[allow(clippy::too_many_arguments)]
fn collect_transitive_rows(
    graph: &DependencyGraph,
    node_id: &str,
    package: &str,
    declared_index: usize,
    key: &str,
    depth: usize,
    query: &str,
    filtered: bool,
    collapsed: &HashSet<String>,
    selected: Option<&DependencySelection>,
    rows: &mut Vec<DependencyRow>,
    budget: &mut usize,
    truncated: &mut bool,
    ancestors: &mut HashSet<String>,
) -> bool {
    if depth > MAX_DEP_DEPTH {
        return false;
    }
    let Some(node) = graph.node(node_id) else {
        return false;
    };
    let mut any = false;
    for edge in &node.dependencies {
        let Some(child) = graph.node(&edge.package_id) else {
            continue;
        };
        if !ancestors.insert(child.id.clone()) {
            continue;
        }
        let child_key = format!("{key}>{}", child.id);
        let matched = query.is_empty() || child.name.to_lowercase().contains(query);
        let child_collapsed = !filtered && collapsed.contains(&child_key);
        let mut child_rows = Vec::new();
        let mut descendant_match = false;
        if !child_collapsed && depth < MAX_DEP_DEPTH {
            descendant_match = collect_transitive_rows(
                graph,
                &child.id,
                package,
                declared_index,
                &child_key,
                depth + 1,
                query,
                filtered,
                collapsed,
                selected,
                &mut child_rows,
                budget,
                truncated,
                ancestors,
            );
        }
        ancestors.remove(&child.id);
        if !matched && !descendant_match {
            continue;
        }
        if *budget == 0 {
            *truncated = true;
            break;
        }
        *budget -= 1;
        let mut kinds = edge.kinds.iter().map(|kind| kind.kind).collect::<Vec<_>>();
        kinds.sort_unstable();
        kinds.dedup();
        let is_selected = selected.is_some_and(|selection| {
            selection.package == package
                && selection.declared == Some(declared_index)
                && selection.node_id.as_deref() == Some(child.id.as_str())
                && selection.parent_id.as_deref() == Some(node.id.as_str())
        });
        rows.push(DependencyRow {
            id: format!("insp-dep-{child_key}"),
            label: format!("{} {}", child.name, child.version),
            depth: depth + 1,
            selected: is_selected,
            has_children: !child.dependencies.is_empty(),
            collapsed: child_collapsed,
            key: child_key.clone(),
            is_package: false,
            selection: Some(DependencySelection {
                package: package.to_owned(),
                declared: Some(declared_index),
                node_id: Some(child.id.clone()),
                parent_id: Some(node.id.clone()),
            }),
            kinds,
            local: child.is_local(),
            git: child.is_git(),
            optional: false,
            transitive: true,
        });
        if !child_collapsed {
            rows.extend(child_rows);
        }
        any = true;
    }
    any
}

fn build_dependency_rows(
    project: &CargoProject,
    graph: Option<&DependencyGraph>,
    query: &str,
    collapsed: &HashSet<String>,
    selected: Option<&DependencySelection>,
) -> (Vec<DependencyRow>, bool) {
    let query = query.trim().to_lowercase();
    let filtered = !query.is_empty();
    let mut rows = Vec::new();
    let mut budget = MAX_DEP_ROWS;
    let mut truncated = false;
    for package in &project.packages {
        let package_key = format!("pkg:{}", package.name);
        let package_collapsed = !filtered && collapsed.contains(&package_key);
        rows.push(DependencyRow {
            id: format!("insp-dep-{package_key}"),
            label: package.name.clone(),
            depth: 0,
            selected: false,
            has_children: !package.dependencies.is_empty(),
            collapsed: package_collapsed,
            key: package_key,
            is_package: true,
            selection: None,
            kinds: Vec::new(),
            local: true,
            git: false,
            optional: false,
            transitive: false,
        });
        if package_collapsed {
            continue;
        }
        let graph_node = graph.and_then(|graph| {
            graph.node(&package.id).or_else(|| {
                graph
                    .workspace_nodes()
                    .find(|node| node.name == package.name)
            })
        });
        for (index, dep) in package.dependencies.iter().enumerate() {
            if budget == 0 {
                truncated = true;
                break;
            }
            let direct_edge = graph_node.and_then(|node| {
                node.dependencies
                    .iter()
                    .find(|edge| edge.name == dep.name)
                    .or_else(|| {
                        node.dependencies.iter().find(|edge| {
                            graph
                                .and_then(|graph| graph.node(&edge.package_id))
                                .is_some_and(|child| child.name == dep.package)
                        })
                    })
            });
            let resolved_id = direct_edge.map(|edge| edge.package_id.clone());
            let resolved_node = resolved_id
                .as_deref()
                .and_then(|id| graph.and_then(|graph| graph.node(id)));
            let matched = !filtered
                || dep.name.to_lowercase().contains(&query)
                || dep.package.to_lowercase().contains(&query)
                || resolved_node.is_some_and(|node| node.name.to_lowercase().contains(&query));
            let direct_key = format!("dep:{}:{}", package.name, index);
            let expanded = filtered || !collapsed.contains(&direct_key);
            let mut child_rows = Vec::new();
            let mut descendant_match = false;
            if expanded && let (Some(graph), Some(resolved_id)) = (graph, resolved_id.as_deref()) {
                let mut ancestors = HashSet::new();
                ancestors.insert(package.id.clone());
                ancestors.insert(resolved_id.to_owned());
                descendant_match = collect_transitive_rows(
                    graph,
                    resolved_id,
                    &package.name,
                    index,
                    &direct_key,
                    1,
                    &query,
                    filtered,
                    collapsed,
                    selected,
                    &mut child_rows,
                    &mut budget,
                    &mut truncated,
                    &mut ancestors,
                );
            }
            if !matched && !descendant_match {
                continue;
            }
            if budget == 0 {
                truncated = true;
                break;
            }
            budget -= 1;
            let label = resolved_node.map_or_else(
                || dep.name.clone(),
                |node| format!("{} {}", dep.name, node.version),
            );
            let is_selected = selected.is_some_and(|selection| {
                selection.package == package.name
                    && selection.declared == Some(index)
                    && selection.parent_id.as_deref() == Some(package.id.as_str())
                    && selection.node_id.as_deref() == resolved_id.as_deref()
            });
            rows.push(DependencyRow {
                id: format!("insp-dep-{direct_key}"),
                label,
                depth: 1,
                selected: is_selected,
                has_children: resolved_node.is_some_and(|node| !node.dependencies.is_empty()),
                collapsed: !expanded,
                key: direct_key,
                is_package: false,
                selection: Some(DependencySelection {
                    package: package.name.clone(),
                    declared: Some(index),
                    node_id: resolved_id,
                    parent_id: Some(package.id.clone()),
                }),
                kinds: vec![dep.kind],
                local: dep.is_local() || resolved_node.is_some_and(|node| node.is_local()),
                git: dep.is_git() || resolved_node.is_some_and(|node| node.is_git()),
                optional: dep.optional,
                transitive: false,
            });
            if expanded {
                rows.extend(child_rows);
            }
        }
    }
    (rows, truncated)
}

struct ModuleRowData {
    reference: ModuleRef,
    depth: usize,
    name: String,
    status: ModuleStatus,
    has_children: bool,
    collapsed: bool,
    cfg: Vec<String>,
}

fn module_matches(node: &ModuleNode, query: &str) -> bool {
    query.is_empty()
        || node.name.to_lowercase().contains(query)
        || node.module_path.to_lowercase().contains(query)
}

#[allow(clippy::too_many_arguments)]
fn collect_module_rows(
    nodes: &[ModuleNode],
    parent: Option<&ModuleRef>,
    depth: usize,
    query: &str,
    collapsed: &HashSet<String>,
    rows: &mut Vec<ModuleRowData>,
) -> bool {
    let filtered = !query.is_empty();
    let mut any = false;
    for (index, node) in nodes.iter().enumerate() {
        let reference = match parent {
            Some(parent) => parent.child(index),
            None => ModuleRef::root(index),
        };
        let key = reference.key();
        let collapsed_flag = !filtered && collapsed.contains(&key);
        let mut child_rows = Vec::new();
        let child_any = if !node.children.is_empty() && (!collapsed_flag || filtered) {
            collect_module_rows(
                &node.children,
                Some(&reference),
                depth + 1,
                query,
                collapsed,
                &mut child_rows,
            )
        } else {
            false
        };
        let matched = module_matches(node, query);
        if filtered && !matched && !child_any {
            continue;
        }
        rows.push(ModuleRowData {
            reference,
            depth,
            name: node.name.clone(),
            status: node.status,
            has_children: !node.children.is_empty(),
            collapsed: collapsed_flag,
            cfg: node.cfg.clone(),
        });
        if !collapsed_flag {
            rows.extend(child_rows);
        }
        any = true;
    }
    any
}

pub(crate) fn inspector_body(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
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
    let mut header = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(0x181a1f));
    header = header.child(
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xe5c07b))
            .child(t("project.inspector")),
    );
    for tab in InspectorTab::ALL {
        let tab = *tab;
        header = header.child(panel_button(
            format!("inspector-tab-{}", tab.label_key()),
            t(tab.label_key()),
            ide.inspector.tab == tab,
            true,
            move |ide, cx| {
                ide.inspector.tab = tab;
                ide.ui.panel_input = None;
                cx.notify();
            },
            cx,
        ));
    }
    header = header.child(div().flex_1());
    let elapsed = match ide.inspector.tab {
        InspectorTab::Workspace => ide.cargo_center.metadata_ms,
        InspectorTab::Modules | InspectorTab::Traits => ide.inspector.analysis.elapsed_ms,
        InspectorTab::Dependencies => ide.inspector.dependencies.elapsed_ms,
        InspectorTab::Toolchain => ide.inspector.toolchain.elapsed_ms,
    };
    if let Some(elapsed) = elapsed {
        header = header.child(
            div()
                .text_color(rgb(0x7f8793))
                .child(format!("{elapsed} ms")),
        );
    }
    header = header.child(panel_button(
        "inspector-refresh".to_owned(),
        t("inspector.refresh"),
        false,
        true,
        |ide, cx| ide.refresh_inspector(cx),
        cx,
    ));
    body = body.child(header);

    if ide.inspector.tab.supports_search() {
        let active = ide.ui.panel_input == Some(PanelInput::InspectorSearch);
        let query = ide.inspector.active_query().to_owned();
        let text = if query.is_empty() {
            t("inspector.search_hint")
        } else {
            query.clone()
        };
        let mut search = div()
            .px_3()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(0x181a1f));
        search = search
            .child(
                div()
                    .text_color(rgb(0x7f8793))
                    .child(format!("{}:", t("inspector.search"))),
            )
            .child(
                div()
                    .id("inspector-search-input")
                    .flex_1()
                    .px_2()
                    .py(px(1.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(if active { 0x61afef } else { 0x3e4451 }))
                    .bg(rgb(0x1e2228))
                    .text_color(rgb(if query.is_empty() { 0x636d83 } else { 0xd7dae0 }))
                    .cursor_text()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(text)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|ide, _, window, cx| {
                            ide.terminal.focused = false;
                            ide.ui.panel_input = Some(PanelInput::InspectorSearch);
                            window.focus(&ide.focus_handle, cx);
                            cx.notify();
                        }),
                    ),
            );
        body = body.child(search);
    }

    let content = match ide.inspector.tab {
        InspectorTab::Workspace => workspace_tab(ide, cx),
        InspectorTab::Modules => modules_tab(ide, cx),
        InspectorTab::Dependencies => dependencies_tab(ide, cx),
        InspectorTab::Traits => traits_tab(ide, cx),
        InspectorTab::Toolchain => toolchain_tab(ide),
    };
    body.child(content).into_any_element()
}

fn workspace_tab(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    let i18n = ide.preferences.i18n.clone();
    let t = |key: &'static str| i18n.t(key).to_owned();
    let Some(project) = ide.cargo_center.project.clone() else {
        let text = match ide.cargo_center.metadata_status {
            MetadataStatus::Loading => t("inspector.loading"),
            MetadataStatus::Failed => t("inspector.workspace.no_manifest"),
            MetadataStatus::Ready => t("inspector.empty"),
        };
        return state_message(text, ide.cargo_center.metadata_error.clone());
    };
    let selection = ide.inspector.workspace_selection;
    let collapsed = ide.inspector.workspace_collapsed.clone();
    let mut split = div().flex_1().min_h(px(0.)).flex().overflow_hidden();
    let mut left = div()
        .id("inspector-workspace-tree")
        .w(px(270.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py_1()
        .border_r_1()
        .border_color(rgb(0x181a1f));
    left = left.child(inspector_row(
        "inspector-ws-root".to_owned(),
        format!("{} ({})", project.workspace_name, project.packages.len()),
        selection == WorkspaceSelection::Root,
        true,
        0xe5c07b,
        8.,
        None,
        |ide, cx| {
            ide.inspector.workspace_selection = WorkspaceSelection::Root;
            cx.notify();
        },
        None::<fn(&mut RustIde, &mut Context<RustIde>)>,
        cx,
    ));
    for (package_index, package) in project.packages.iter().enumerate() {
        let key = format!("ws-pkg-{package_index}");
        let is_collapsed = collapsed.contains(&key);
        let has_targets = !package.targets.is_empty();
        left = left.child(inspector_row(
            format!("inspector-ws-pkg-{package_index}"),
            package.name.clone(),
            selection == WorkspaceSelection::Package(package_index),
            true,
            0xd7dae0,
            20.,
            has_targets.then_some(!is_collapsed),
            move |ide, cx| {
                ide.inspector.workspace_selection = WorkspaceSelection::Package(package_index);
                cx.notify();
            },
            has_targets.then_some({
                let key = key.clone();
                move |ide: &mut RustIde, cx: &mut Context<RustIde>| {
                    toggle_set_entry(&mut ide.inspector.workspace_collapsed, &key);
                    cx.notify();
                }
            }),
            cx,
        ));
        if is_collapsed {
            continue;
        }
        for (target_index, target) in package.targets.iter().enumerate() {
            let path = target.src_path.clone();
            let target_selection = WorkspaceSelection::Target {
                package: package_index,
                target: target_index,
            };
            let mut label = format!("{}  {}", target.kind.label(), target.name);
            if target_selection == selection {
                label.push_str(" •");
            }
            left = left.child(inspector_row(
                format!("inspector-ws-target-{package_index}-{target_index}"),
                label,
                target_selection == selection,
                false,
                0xb8bec9,
                38.,
                None,
                move |ide, cx| {
                    ide.inspector.workspace_selection = target_selection;
                    ide.inspector_open_file(path.clone(), 1, cx);
                },
                None::<fn(&mut RustIde, &mut Context<RustIde>)>,
                cx,
            ));
        }
    }
    split = split.child(left);

    let mut right = div()
        .id("inspector-workspace-details")
        .flex_1()
        .min_w(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .pb_2();
    match selection {
        WorkspaceSelection::Root => {
            let members = project
                .packages
                .iter()
                .map(|package| package.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            let crates = project
                .packages
                .iter()
                .flat_map(|package| {
                    package
                        .crate_roots()
                        .into_iter()
                        .map(move |target| format!("{} ({})", target.name, target.kind.label()))
                })
                .collect::<Vec<_>>()
                .join(", ");
            let target_count = project
                .packages
                .iter()
                .map(|package| package.targets.len())
                .sum::<usize>();
            let mut directories = Vec::new();
            for package in &project.packages {
                let package_dir = package
                    .directory
                    .strip_prefix(&project.workspace_root)
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|_| package.directory.clone());
                push_unique_string(&mut directories, package_dir.display().to_string());
                for target in &package.targets {
                    if let Some(parent) = target.src_path.parent() {
                        let dir = parent
                            .strip_prefix(&project.workspace_root)
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|_| parent.to_path_buf());
                        push_unique_string(&mut directories, dir.display().to_string());
                    }
                }
            }
            directories.sort();
            let metadata_label = match ide.cargo_center.metadata_status {
                MetadataStatus::Ready => format!(
                    "{} ({} ms)",
                    t("inspector.workspace.ready"),
                    ide.cargo_center.metadata_ms.unwrap_or(0)
                ),
                MetadataStatus::Loading => t("inspector.loading"),
                MetadataStatus::Failed => format!(
                    "{}: {}",
                    t("inspector.failed"),
                    ide.cargo_center.metadata_error.clone().unwrap_or_default()
                ),
            };
            right = right
                .child(detail_section(t("inspector.workspace.title")))
                .child(detail_row(
                    t("inspector.workspace.name"),
                    project.workspace_name.clone(),
                ))
                .child(detail_row(
                    t("inspector.workspace.root"),
                    project.workspace_root.display().to_string(),
                ))
                .child(detail_row(
                    t("inspector.workspace.manifest"),
                    project.workspace_manifest.display().to_string(),
                ))
                .child(detail_row(
                    t("inspector.workspace.packages"),
                    project.packages.len().to_string(),
                ))
                .child(detail_row(t("inspector.workspace.members"), members))
                .child(detail_row(t("inspector.workspace.crate_roots"), crates))
                .child(detail_row(
                    t("inspector.workspace.targets"),
                    target_count.to_string(),
                ))
                .child(detail_row(
                    t("inspector.workspace.directories"),
                    directories.join(" · "),
                ))
                .child(detail_row(
                    t("inspector.workspace.metadata"),
                    metadata_label,
                ));
            let manifest = project.workspace_manifest.clone();
            right = right.child(div().px_3().pt_2().flex().gap_2().child(panel_button(
                "inspector-ws-open-manifest".to_owned(),
                t("inspector.open_manifest"),
                false,
                true,
                move |ide, cx| ide.inspector_open_file(manifest.clone(), 1, cx),
                cx,
            )));
        }
        WorkspaceSelection::Package(package_index) => {
            if let Some(package) = project.packages.get(package_index) {
                let crate_roots = package
                    .crate_roots()
                    .into_iter()
                    .map(|target| {
                        format!(
                            "{} {} — {}",
                            target.kind.label(),
                            target.name,
                            target.src_path.display()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let targets = package
                    .targets
                    .iter()
                    .map(|target| format!("{} {}", target.kind.label(), target.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let dependencies = package
                    .dependencies
                    .iter()
                    .take(24)
                    .map(|dep| {
                        let mut extra = Vec::new();
                        if dep.kind != DependencyKind::Normal {
                            extra.push(kind_label(&i18n, dep.kind));
                        }
                        if dep.optional {
                            extra.push(t("inspector.deps.optional"));
                        }
                        if dep.is_local() {
                            extra.push(t("inspector.deps.local"));
                        }
                        if extra.is_empty() {
                            dep.name.clone()
                        } else {
                            format!("{} [{}]", dep.name, extra.join(", "))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let features = package
                    .features
                    .keys()
                    .take(30)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                right = right
                    .child(detail_section(format!(
                        "{}: {}",
                        t("inspector.workspace.package"),
                        package.name
                    )))
                    .child(detail_row(
                        t("inspector.workspace.version"),
                        if package.version.is_empty() {
                            "—".to_owned()
                        } else {
                            package.version.clone()
                        },
                    ))
                    .child(detail_row(
                        t("inspector.workspace.edition"),
                        package
                            .edition
                            .clone()
                            .unwrap_or_else(|| t("inspector.workspace.unknown")),
                    ))
                    .child(detail_row(
                        t("inspector.workspace.path"),
                        package.directory.display().to_string(),
                    ))
                    .child(detail_row(
                        t("inspector.workspace.crate_roots"),
                        crate_roots,
                    ))
                    .child(detail_row(t("inspector.workspace.targets"), targets))
                    .child(detail_row(
                        t("inspector.workspace.dependencies"),
                        if dependencies.is_empty() {
                            t("inspector.workspace.none")
                        } else {
                            dependencies
                        },
                    ))
                    .child(detail_row(
                        t("inspector.workspace.features"),
                        if features.is_empty() {
                            t("inspector.workspace.none")
                        } else {
                            features
                        },
                    ));
                let manifest = package.manifest_path.clone();
                let first_root = package
                    .crate_roots()
                    .first()
                    .map(|target| target.src_path.clone());
                let copy_text = format!(
                    "{} {}\nedition: {}\npath: {}\nmanifest: {}",
                    package.name,
                    package.version,
                    package.edition.as_deref().unwrap_or("?"),
                    package.directory.display(),
                    package.manifest_path.display()
                );
                let mut actions = div().px_3().pt_2().flex().gap_2().child(panel_button(
                    format!("inspector-ws-pkg-manifest-{package_index}"),
                    t("inspector.open_manifest"),
                    false,
                    true,
                    move |ide, cx| ide.inspector_open_file(manifest.clone(), 1, cx),
                    cx,
                ));
                if let Some(path) = first_root {
                    actions = actions.child(panel_button(
                        format!("inspector-ws-pkg-root-{package_index}"),
                        t("inspector.open_file"),
                        false,
                        true,
                        move |ide, cx| ide.inspector_open_file(path.clone(), 1, cx),
                        cx,
                    ));
                }
                actions = actions.child(panel_button(
                    format!("inspector-ws-pkg-copy-{package_index}"),
                    t("inspector.copy_info"),
                    false,
                    true,
                    move |ide, cx| ide.inspector_copy(copy_text.clone(), cx),
                    cx,
                ));
                right = right.child(actions);
            }
        }
        WorkspaceSelection::Target {
            package: package_index,
            target: target_index,
        } => {
            if let Some(target) = project
                .packages
                .get(package_index)
                .and_then(|package| package.targets.get(target_index))
            {
                let path = target.src_path.clone();
                right = right
                    .child(detail_section(format!(
                        "{}: {}",
                        t("inspector.workspace.target"),
                        target.name
                    )))
                    .child(detail_row(
                        t("inspector.workspace.kind"),
                        target.kind.label().to_owned(),
                    ))
                    .child(detail_row(
                        t("inspector.workspace.package"),
                        project.packages[package_index].name.clone(),
                    ))
                    .child(detail_row(
                        t("inspector.workspace.path"),
                        target.src_path.display().to_string(),
                    ))
                    .child(detail_row(
                        t("inspector.workspace.tests"),
                        format!(
                            "test: {} · doctest: {}",
                            t(if target.test {
                                "inspector.yes"
                            } else {
                                "inspector.no"
                            }),
                            t(if target.doctest {
                                "inspector.yes"
                            } else {
                                "inspector.no"
                            })
                        ),
                    ))
                    .child(div().px_3().pt_2().flex().gap_2().child(panel_button(
                        format!("inspector-ws-target-open-{package_index}-{target_index}"),
                        t("inspector.open_file"),
                        false,
                        true,
                        move |ide, cx| ide.inspector_open_file(path.clone(), 1, cx),
                        cx,
                    )));
            }
        }
    }
    split = split.child(right);
    split.into_any_element()
}

fn modules_tab(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    let i18n = ide.preferences.i18n.clone();
    let t = |key: &'static str| i18n.t(key).to_owned();
    match ide.inspector.analysis.status {
        InspectorLoadState::Idle | InspectorLoadState::Loading => {
            return state_message(t("inspector.loading"), None);
        }
        InspectorLoadState::Failed => {
            return state_message(
                t("inspector.modules.empty"),
                ide.inspector.analysis.error.clone(),
            );
        }
        InspectorLoadState::Ready => {}
    }
    if ide.inspector.analysis.modules.is_empty() {
        return state_message(t("inspector.modules.empty"), None);
    }
    let query = ide.inspector.module_query.trim().to_lowercase();
    let collapsed = ide.inspector.module_collapsed.clone();
    let mut rows = Vec::new();
    collect_module_rows(
        &ide.inspector.analysis.modules,
        None,
        0,
        &query,
        &collapsed,
        &mut rows,
    );
    let selected = ide.inspector.module_selection.clone();
    let mut split = div().flex_1().min_h(px(0.)).flex().overflow_hidden();
    let mut left = div()
        .id("inspector-modules-tree")
        .w(px(320.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py_1()
        .border_r_1()
        .border_color(rgb(0x181a1f));
    if rows.is_empty() {
        left = left.child(
            div()
                .px_3()
                .py_1()
                .text_color(rgb(0x7f8793))
                .child(t("inspector.empty")),
        );
    }
    for row in rows {
        let reference = row.reference.clone();
        let key = row.reference.key();
        let selected_row = selected.as_ref() == Some(&row.reference);
        let color = match row.status {
            ModuleStatus::Resolved => 0xd7dae0,
            ModuleStatus::Inline => 0x98c379,
            ModuleStatus::Conditional => 0xe5c07b,
            ModuleStatus::Unresolved => 0x7f8793,
        };
        let mut label = row.name.clone();
        if !row.cfg.is_empty() {
            label.push_str(&format!("  [{}]", row.cfg.join(", ")));
        }
        if row.status == ModuleStatus::Unresolved {
            label.push_str(&format!("  ({})", t(module_status_key(row.status))));
        }
        left = left.child(inspector_row(
            format!("inspector-module-{key}"),
            label,
            selected_row,
            row.status == ModuleStatus::Resolved,
            color,
            8.0 + row.depth as f32 * 16.0,
            row.has_children.then_some(!row.collapsed),
            move |ide, cx| {
                ide.inspector.module_selection = Some(reference.clone());
                cx.notify();
            },
            row.has_children.then_some({
                let key = key.clone();
                move |ide: &mut RustIde, cx: &mut Context<RustIde>| {
                    toggle_set_entry(&mut ide.inspector.module_collapsed, &key);
                    cx.notify();
                }
            }),
            cx,
        ));
    }
    split = split.child(left);

    let mut right = div()
        .id("inspector-modules-details")
        .flex_1()
        .min_w(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .pb_2();
    right = right.child(detail_row(
        t("inspector.modules.files"),
        ide.inspector.analysis.files_scanned.to_string(),
    ));
    if ide.inspector.analysis.truncated {
        right = right.child(detail_row_colored(
            t("inspector.modules.status_label"),
            t("inspector.modules.truncated"),
            0xe5c07b,
        ));
    }
    match selected
        .as_ref()
        .and_then(|reference| module_at(&ide.inspector.analysis.modules, reference))
    {
        None => {
            right = right.child(
                div()
                    .px_3()
                    .py_2()
                    .text_color(rgb(0x7f8793))
                    .child(t("inspector.modules.select_hint")),
            );
        }
        Some(node) => {
            let reference = selected.clone().expect("selected module exists");
            let parent = module_parent(&ide.inspector.analysis.modules, &reference)
                .map(|parent| parent.module_path.clone())
                .unwrap_or_else(|| "—".to_owned());
            let children = if node.children.is_empty() {
                "—".to_owned()
            } else {
                node.children
                    .iter()
                    .map(|child| child.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let visibility = if node.visibility.is_empty() {
                t("inspector.modules.private")
            } else {
                node.visibility.clone()
            };
            let resolved_file = node
                .resolved_file
                .clone()
                .unwrap_or_else(|| node.file.clone());
            let declaration_file = node.file.clone();
            let declaration_line = node.declaration_line;
            let resolved_exists = node.resolved_file.is_some();
            right = right
                .child(detail_section(format!(
                    "{}: {}",
                    t("inspector.modules.details"),
                    node.name
                )))
                .child(detail_row(
                    t("inspector.modules.status_label"),
                    t(module_status_key(node.status)),
                ))
                .child(detail_row(t("inspector.modules.visibility"), visibility))
                .child(detail_row(
                    t("inspector.modules.path"),
                    node.module_path.clone(),
                ))
                .child(detail_row(
                    t("inspector.modules.file"),
                    resolved_file.display().to_string(),
                ))
                .child(detail_row(t("inspector.modules.parent"), parent))
                .child(detail_row(t("inspector.modules.children"), children))
                .child(detail_row(
                    t("inspector.modules.cfg"),
                    if node.cfg.is_empty() {
                        "—".to_owned()
                    } else {
                        node.cfg.join(", ")
                    },
                ));
            let mut actions = div().px_3().pt_2().flex().gap_2();
            actions = actions.child(panel_button(
                "inspector-module-open-file".to_owned(),
                t("inspector.open_file"),
                false,
                resolved_exists,
                move |ide, cx| ide.inspector_open_file(resolved_file.clone(), 1, cx),
                cx,
            ));
            actions = actions.child(panel_button(
                "inspector-module-open-declaration".to_owned(),
                t("inspector.open_declaration"),
                false,
                true,
                move |ide, cx| {
                    ide.inspector_open_file(declaration_file.clone(), declaration_line, cx);
                },
                cx,
            ));
            right = right.child(actions);
        }
    }
    split = split.child(right);
    split.into_any_element()
}

fn dependencies_tab(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    let i18n = ide.preferences.i18n.clone();
    let t = |key: &'static str| i18n.t(key).to_owned();
    let mut body = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden();
    let offline = ide.inspector.dependencies.offline;
    let mut option_row = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(0x181a1f));
    option_row = option_row
        .child(panel_button(
            "inspector-deps-offline".to_owned(),
            t("inspector.deps.offline"),
            offline,
            true,
            |ide, cx| ide.toggle_inspector_offline(cx),
            cx,
        ))
        .child(div().flex_1().text_color(rgb(0x7f8793)).child(
            match ide.inspector.dependencies.status {
                InspectorLoadState::Loading => t("inspector.loading"),
                InspectorLoadState::Ready => format!(
                    "{}: {}",
                    t("inspector.deps.packages"),
                    ide.cargo_center
                        .project
                        .as_ref()
                        .map_or(0, |project| project.packages.len())
                ),
                InspectorLoadState::Failed => t("inspector.failed"),
                InspectorLoadState::Idle => String::new(),
            },
        ));
    body = body.child(option_row);
    match ide.inspector.dependencies.status {
        InspectorLoadState::Idle | InspectorLoadState::Loading => {
            body = body.child(state_message(t("inspector.loading"), None));
            return body.into_any_element();
        }
        InspectorLoadState::Failed => {
            let error = ide.inspector.dependencies.error.clone();
            let locked = error
                .as_deref()
                .is_some_and(|message| message.contains("Cargo.lock"));
            let text = if locked {
                t("inspector.deps.locked_hint")
            } else {
                t("inspector.empty")
            };
            body = body.child(state_message(text, error));
            return body.into_any_element();
        }
        InspectorLoadState::Ready => {}
    }
    let Some(project) = ide.cargo_center.project.clone() else {
        body = body.child(state_message(t("inspector.workspace.no_manifest"), None));
        return body.into_any_element();
    };
    let query = ide.inspector.dependencies.query.trim().to_lowercase();
    let collapsed = ide.inspector.dependencies.collapsed.clone();
    let selected = ide.inspector.dependencies.selection.clone();
    let (rows, truncated) = build_dependency_rows(
        &project,
        ide.inspector.dependencies.graph.as_ref(),
        &query,
        &collapsed,
        selected.as_ref(),
    );
    let mut split = div().flex_1().min_h(px(0.)).flex().overflow_hidden();
    let mut left = div()
        .id("inspector-deps-tree")
        .w(px(340.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py_1()
        .border_r_1()
        .border_color(rgb(0x181a1f));
    if rows.is_empty() {
        left = left.child(
            div()
                .px_3()
                .py_1()
                .text_color(rgb(0x7f8793))
                .child(t("inspector.deps.empty")),
        );
    }
    if truncated {
        left = left.child(
            div()
                .px_3()
                .py_1()
                .text_color(rgb(0xe5c07b))
                .child(t("inspector.deps.truncated")),
        );
    }
    for row in rows {
        let badge_text = {
            let mut parts = row
                .kinds
                .iter()
                .map(|kind| kind_label(&i18n, *kind))
                .collect::<Vec<_>>();
            if row.transitive {
                parts.push(t("inspector.deps.transitive"));
            } else {
                parts.push(t("inspector.deps.declared"));
            }
            if row.local {
                parts.push(t("inspector.deps.local"));
            }
            if row.git {
                parts.push(t("inspector.deps.git"));
            }
            if row.optional {
                parts.push(t("inspector.deps.optional"));
            }
            parts.join(", ")
        };
        let label = format!("{}  [{}]", row.label, badge_text);
        let color = if row.is_package {
            0xe5c07b
        } else if row.transitive {
            0x9da5b4
        } else {
            0xd7dae0
        };
        let key = row.key.clone();
        let package = row.is_package;
        let selection = row.selection.clone();
        let has_children = row.has_children;
        let collapsed_row = row.collapsed;
        let click_key = key.clone();
        let chevron_key = key;
        left = left.child(inspector_row(
            row.id,
            label,
            row.selected,
            package,
            color,
            8.0 + row.depth as f32 * 16.0,
            has_children.then_some(!collapsed_row),
            move |ide, cx| {
                if package {
                    toggle_set_entry(&mut ide.inspector.dependencies.collapsed, &click_key);
                    cx.notify();
                } else if let Some(selection) = selection.clone() {
                    ide.select_inspector_dependency(Some(selection), cx);
                }
            },
            has_children.then_some(move |ide: &mut RustIde, cx: &mut Context<RustIde>| {
                toggle_set_entry(&mut ide.inspector.dependencies.collapsed, &chevron_key);
                cx.notify();
            }),
            cx,
        ));
    }
    split = split.child(left);

    let mut right = div()
        .id("inspector-deps-details")
        .flex_1()
        .min_w(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .pb_2();
    let Some(selection) = selected else {
        right = right.child(
            div()
                .px_3()
                .py_2()
                .text_color(rgb(0x7f8793))
                .child(t("inspector.select_hint")),
        );
        split = split.child(right);
        return split.into_any_element();
    };
    let Some(package) = project.package(&selection.package) else {
        right = right.child(
            div()
                .px_3()
                .py_2()
                .text_color(rgb(0x7f8793))
                .child(t("inspector.select_hint")),
        );
        split = split.child(right);
        return split.into_any_element();
    };
    let declared = selection
        .declared
        .and_then(|index| package.dependencies.get(index));
    let graph = ide.inspector.dependencies.graph.as_ref();
    let node = selection
        .node_id
        .as_deref()
        .and_then(|node_id| graph.and_then(|graph| graph.node(node_id)));
    let parent = selection
        .parent_id
        .as_deref()
        .and_then(|node_id| graph.and_then(|graph| graph.node(node_id)));
    let name = node
        .map(|node| node.name.clone())
        .or_else(|| declared.map(|dep| dep.name.clone()))
        .unwrap_or_else(|| "—".to_owned());
    let requested = declared
        .map(|dep| dep.requirement.clone())
        .filter(|requirement| !requirement.is_empty())
        .unwrap_or_else(|| "—".to_owned());
    let resolved = node
        .map(|node| node.version.clone())
        .unwrap_or_else(|| t("inspector.deps.no_resolved"));
    let consumer = if selection.parent_id.as_deref() == Some(package.id.as_str()) {
        package.name.clone()
    } else if let Some(parent) = parent {
        format!("{} {}", parent.name, parent.version)
    } else {
        package.name.clone()
    };
    let kinds = if declared.is_some() {
        declared
            .map(|dep| kind_label(&i18n, dep.kind))
            .unwrap_or_else(|| "—".to_owned())
    } else if let (Some(parent), Some(node)) = (parent, node) {
        let kinds = parent.kinds_for(&node.id);
        if kinds.is_empty() {
            "—".to_owned()
        } else {
            kinds
                .into_iter()
                .map(|kind| kind_label(&i18n, kind))
                .collect::<Vec<_>>()
                .join(", ")
        }
    } else {
        "—".to_owned()
    };
    let declared_features = declared.map(|dep| dep.features.clone()).unwrap_or_default();
    let active_features = node
        .map(|node| node.active_features.clone())
        .unwrap_or_default();
    let source = declared
        .and_then(|dep| dep.source.clone())
        .or_else(|| node.and_then(|node| node.source.clone()))
        .unwrap_or_else(|| "—".to_owned());
    let path = declared
        .and_then(|dep| dep.path.clone())
        .map(|path| path.display().to_string())
        .or_else(|| {
            node.filter(|node| node.is_local())
                .and_then(|node| node.manifest_path.as_ref())
                .and_then(|manifest| manifest.parent())
                .map(|directory| directory.display().to_string())
        })
        .unwrap_or_else(|| "—".to_owned());
    let target_filter = declared
        .and_then(|dep| dep.target.clone())
        .unwrap_or_else(|| "—".to_owned());
    let optional = declared.is_some_and(|dep| dep.optional);
    let mut copy_lines = vec![
        format!("{}: {}", t("inspector.deps.name"), name),
        format!("{}: {}", t("inspector.deps.requested"), requested),
        format!("{}: {}", t("inspector.deps.resolved"), resolved),
        format!("{}: {}", t("inspector.deps.consumer"), consumer),
        format!("{}: {}", t("inspector.deps.kind"), kinds),
        format!(
            "{}: {}",
            t("inspector.deps.features"),
            if declared_features.is_empty() {
                "—".to_owned()
            } else {
                declared_features.join(", ")
            }
        ),
        format!(
            "{}: {}",
            t("inspector.deps.active_features"),
            if active_features.is_empty() {
                "—".to_owned()
            } else {
                active_features.join(", ")
            }
        ),
        format!("{}: {}", t("inspector.deps.source"), source),
        format!("{}: {}", t("inspector.deps.path"), path),
        format!(
            "{}: {}",
            t("inspector.deps.optional_label"),
            t(if optional {
                "inspector.yes"
            } else {
                "inspector.no"
            })
        ),
    ];
    if selection.parent_id.as_deref() != Some(package.id.as_str()) {
        copy_lines.insert(0, format!("{}: {}", t("inspector.deps.transitive"), name));
    }
    let copy_text = copy_lines.join("\n");
    right = right
        .child(detail_section(format!(
            "{}: {}",
            t("inspector.deps.name"),
            name
        )))
        .child(detail_row(t("inspector.deps.requested"), requested))
        .child(detail_row(t("inspector.deps.resolved"), resolved))
        .child(detail_row(t("inspector.deps.consumer"), consumer))
        .child(detail_row(t("inspector.deps.kind"), kinds))
        .child(detail_row(
            t("inspector.deps.features"),
            if declared_features.is_empty() {
                "—".to_owned()
            } else {
                declared_features.join(", ")
            },
        ))
        .child(detail_row(
            t("inspector.deps.active_features"),
            if active_features.is_empty() {
                "—".to_owned()
            } else {
                active_features.join(", ")
            },
        ))
        .child(detail_row(t("inspector.deps.source"), source))
        .child(detail_row(t("inspector.deps.path"), path))
        .child(detail_row(
            t("inspector.deps.optional_label"),
            t(if optional {
                "inspector.yes"
            } else {
                "inspector.no"
            }),
        ))
        .child(detail_row(t("inspector.deps.target"), target_filter));
    let mut actions = div().px_3().pt_2().flex().gap_2();
    if let Some(dep) = declared {
        let manifest = package.manifest_path.clone();
        let dependency_name = dep.name.clone();
        actions = actions.child(panel_button(
            "inspector-deps-open-declaration".to_owned(),
            t("inspector.open_declaration"),
            false,
            true,
            move |ide, cx| {
                ide.inspector_open_declaration(manifest.clone(), &dependency_name, cx);
            },
            cx,
        ));
    }
    if let Some(node) = node.filter(|node| node.is_local())
        && let Some(manifest) = node.manifest_path.clone()
    {
        actions = actions.child(panel_button(
            "inspector-deps-open-local".to_owned(),
            t("inspector.deps.open_local"),
            false,
            true,
            move |ide, cx| ide.inspector_open_file(manifest.clone(), 1, cx),
            cx,
        ));
    }
    actions = actions.child(panel_button(
        "inspector-deps-copy".to_owned(),
        t("inspector.copy_info"),
        false,
        true,
        move |ide, cx| ide.inspector_copy(copy_text.clone(), cx),
        cx,
    ));
    right = right.child(actions);
    split = split.child(right);
    split.into_any_element()
}

fn traits_tab(ide: &mut RustIde, cx: &mut Context<RustIde>) -> gpui::AnyElement {
    let i18n = ide.preferences.i18n.clone();
    let t = |key: &'static str| i18n.t(key).to_owned();
    match ide.inspector.analysis.status {
        InspectorLoadState::Idle | InspectorLoadState::Loading => {
            return state_message(t("inspector.loading"), None);
        }
        InspectorLoadState::Failed => {
            return state_message(
                t("inspector.traits.empty"),
                ide.inspector.analysis.error.clone(),
            );
        }
        InspectorLoadState::Ready => {}
    }
    if ide.inspector.analysis.traits.is_empty() {
        return state_message(t("inspector.traits.empty"), None);
    }
    let query = ide.inspector.trait_query.trim().to_lowercase();
    let selected_index = ide.inspector.trait_selection;
    let mut split = div().flex_1().min_h(px(0.)).flex().overflow_hidden();
    let mut left = div()
        .id("inspector-traits-list")
        .w(px(320.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py_1()
        .border_r_1()
        .border_color(rgb(0x181a1f));
    let mut shown = 0usize;
    for (index, entry) in ide.inspector.analysis.traits.iter().enumerate() {
        if !trait_matches(entry, &query) {
            continue;
        }
        if shown >= MAX_TRAIT_ROWS {
            left = left.child(
                div()
                    .px_3()
                    .py_1()
                    .text_color(rgb(0xe5c07b))
                    .child(t("inspector.limited")),
            );
            break;
        }
        shown += 1;
        left = left.child(inspector_row(
            format!("inspector-trait-{index}"),
            format!("{}  · {}", entry.name, entry.module_path),
            selected_index == Some(index),
            true,
            0xd7dae0,
            8.,
            None,
            move |ide, cx| ide.select_inspector_trait(index, cx),
            None::<fn(&mut RustIde, &mut Context<RustIde>)>,
            cx,
        ));
    }
    if shown == 0 {
        left = left.child(
            div()
                .px_3()
                .py_1()
                .text_color(rgb(0x7f8793))
                .child(t("inspector.empty")),
        );
    }
    split = split.child(left);

    let mut right = div()
        .id("inspector-traits-details")
        .flex_1()
        .min_w(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .pb_2();
    let Some(entry) = selected_index.and_then(|index| ide.inspector.analysis.traits.get(index))
    else {
        right = right.child(
            div()
                .px_3()
                .py_2()
                .text_color(rgb(0x7f8793))
                .child(t("inspector.traits.select_hint")),
        );
        split = split.child(right);
        return split.into_any_element();
    };
    let list = |items: &[String]| {
        if items.is_empty() {
            "—".to_owned()
        } else {
            items.join(", ")
        }
    };
    right = right
        .child(detail_section(format!(
            "{}: {}",
            t("inspector.traits.details"),
            entry.name
        )))
        .child(detail_row(t("inspector.traits.name"), entry.name.clone()))
        .child(detail_row(
            t("inspector.traits.visibility"),
            if entry.visibility.is_empty() {
                t("inspector.modules.private")
            } else {
                entry.visibility.clone()
            },
        ))
        .child(detail_row(
            t("inspector.traits.crate"),
            format!("{} ({})", entry.crate_name, entry.package),
        ))
        .child(detail_row(
            t("inspector.traits.module"),
            entry.module_path.clone(),
        ))
        .child(detail_row(
            t("inspector.modules.file"),
            format!("{}:{}", entry.file.display(), entry.line),
        ))
        .child(detail_row(
            t("inspector.traits.supertraits"),
            list(&entry.supertraits),
        ))
        .child(detail_row(
            t("inspector.traits.required"),
            list(&entry.required_methods),
        ))
        .child(detail_row(
            t("inspector.traits.default"),
            list(&entry.default_methods),
        ))
        .child(detail_row(
            t("inspector.traits.assoc_types"),
            list(&entry.associated_types),
        ))
        .child(detail_row(
            t("inspector.traits.assoc_consts"),
            list(&entry.associated_consts),
        ));
    let declaration_file = entry.file.clone();
    let declaration_line = entry.line;
    let mut actions = div().px_3().pt_2().flex().gap_2();
    actions = actions
        .child(panel_button(
            "inspector-trait-open".to_owned(),
            t("inspector.open_declaration"),
            false,
            true,
            move |ide, cx| {
                ide.inspector_open_file(declaration_file.clone(), declaration_line, cx);
            },
            cx,
        ))
        .child(panel_button(
            "inspector-trait-find-impls".to_owned(),
            t("inspector.traits.find_impls"),
            false,
            true,
            |ide, cx| ide.retry_trait_implementations(cx),
            cx,
        ));
    right = right.child(actions);
    right = right.child(detail_section(t("inspector.traits.implementations")));
    match ide.inspector.implementations.status {
        InspectorLoadState::Idle => {
            right = right.child(
                div()
                    .px_3()
                    .text_color(rgb(0x7f8793))
                    .child(t("inspector.traits.select_hint")),
            );
        }
        InspectorLoadState::Loading => {
            right = right.child(
                div()
                    .px_3()
                    .text_color(rgb(0x7f8793))
                    .child(t("inspector.loading")),
            );
        }
        InspectorLoadState::Failed => {
            right = right.child(
                div().px_3().text_color(rgb(0xe06c75)).child(
                    ide.inspector
                        .implementations
                        .error
                        .clone()
                        .unwrap_or_else(|| t("inspector.traits.lsp_unavailable")),
                ),
            );
        }
        InspectorLoadState::Ready => {
            right = right.child(
                div()
                    .px_3()
                    .pb(px(2.))
                    .text_color(rgb(0x7f8793))
                    .child(t("inspector.traits.impl_partial")),
            );
            if ide.inspector.implementations.targets.is_empty() {
                right = right.child(
                    div()
                        .px_3()
                        .text_color(rgb(0x7f8793))
                        .child(t("inspector.traits.impl_empty")),
                );
            }
            let targets = ide.inspector.implementations.targets.clone();
            let root = ide.workspace.root.clone();
            for (index, target) in targets.iter().enumerate() {
                let local = target.path.starts_with(&root);
                let summary = ide
                    .inspector
                    .implementations
                    .summaries
                    .get(index)
                    .and_then(|summary| summary.as_ref());
                let type_name = summary
                    .map(|summary| summary.type_name.clone())
                    .unwrap_or_else(|| "—".to_owned());
                let methods = summary
                    .map(|summary| summary.methods.join(", "))
                    .filter(|methods| !methods.is_empty());
                let file_name = target
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let mut label = format!(
                    "[{}] {} — {}:{}",
                    t(if local {
                        "inspector.traits.impl_local"
                    } else {
                        "inspector.traits.impl_external"
                    }),
                    type_name,
                    file_name,
                    target.line
                );
                if let Some(methods) = methods {
                    label.push_str(&format!("  ({methods})"));
                }
                let target_clone = target.clone();
                right = right.child(inspector_row(
                    format!("inspector-trait-impl-{index}"),
                    label,
                    false,
                    false,
                    if local { 0xd7dae0 } else { 0x9da5b4 },
                    8.,
                    None,
                    move |ide, cx| {
                        ide.open_location(&target_clone, cx);
                        cx.notify();
                    },
                    None::<fn(&mut RustIde, &mut Context<RustIde>)>,
                    cx,
                ));
            }
        }
    }
    split = split.child(right);
    split.into_any_element()
}

fn override_source_label(i18n: &I18n, source: &str) -> String {
    let key = match source {
        "default" => "inspector.toolchain.source.default",
        "override" => "inspector.toolchain.source.override",
        "environment" => "inspector.toolchain.source.environment",
        "other" => "inspector.toolchain.source.other",
        _ => "inspector.toolchain.source.unknown",
    };
    i18n.t(key).to_owned()
}

fn toolchain_tab(ide: &mut RustIde) -> gpui::AnyElement {
    let i18n = ide.preferences.i18n.clone();
    let t = |key: &'static str| i18n.t(key).to_owned();
    match ide.inspector.toolchain.status {
        InspectorLoadState::Idle | InspectorLoadState::Loading => {
            return state_message(t("inspector.loading"), None);
        }
        InspectorLoadState::Failed => {
            return state_message(t("inspector.failed"), ide.inspector.toolchain.error.clone());
        }
        InspectorLoadState::Ready => {}
    }
    let Some(report) = ide.inspector.toolchain.report.clone() else {
        return state_message(t("inspector.empty"), None);
    };
    let mut content = div()
        .id("inspector-toolchain-scroll")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .pb_2();
    content = content.child(detail_section(t("inspector.toolchain.tools")));
    for tool in &report.tools {
        let (status_key, status_color) = match tool.status {
            ToolStatus::Available => ("inspector.toolchain.tool_status.available", 0x98c379),
            ToolStatus::Missing => ("inspector.toolchain.tool_status.missing", 0xe06c75),
            ToolStatus::Failed => ("inspector.toolchain.tool_status.failed", 0xe5c07b),
        };
        let mut header = div()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(12.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xd7dae0))
                    .child(tool.name.clone()),
            )
            .child(
                div()
                    .px_1()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(status_color))
                    .text_color(rgb(status_color))
                    .text_size(px(10.))
                    .child(t(status_key)),
            );
        if let Some(version) = &tool.version {
            header = header.child(div().text_color(rgb(0x9da5b4)).child(version.clone()));
        }
        if tool.managed_by_rstx {
            header = header.child(
                div()
                    .px_1()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(0x61afef))
                    .text_color(rgb(0x61afef))
                    .text_size(px(10.))
                    .child(t("inspector.toolchain.managed")),
            );
        }
        let mut card = div()
            .px_3()
            .py_1()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(11.))
            .border_b_1()
            .border_color(rgb(0x181a1f))
            .child(header);
        if let Some(path) = &tool.path {
            card = card.child(div().text_color(rgb(0x7f8793)).child(format!(
                "{}: {}",
                t("inspector.toolchain.path"),
                path.display()
            )));
        }
        if let Some(toolchain) = &tool.toolchain {
            card = card.child(div().text_color(rgb(0x7f8793)).child(format!(
                "{}: {toolchain}",
                t("inspector.toolchain.toolchain")
            )));
        }
        if let Some(expected) = &tool.expected {
            card = card.child(div().text_color(rgb(0xe5c07b)).child(format!(
                "{}: {expected} — {}",
                t("inspector.toolchain.expected"),
                t("inspector.toolchain.mismatch")
            )));
        }
        if let Some(error) = &tool.error {
            card = card.child(div().text_color(rgb(0xe06c75)).child(error.clone()));
        }
        if let Some(hint) = &tool.install_hint {
            card = card.child(
                div()
                    .text_color(rgb(0x7f8793))
                    .font_family("DejaVu Sans Mono")
                    .child(format!("{}: {hint}", t("inspector.toolchain.install"))),
            );
        }
        content = content.child(card);
    }
    let configured = report.project.configured.clone().unwrap_or_default();
    let none = t("inspector.toolchain.none");
    let join_list = |items: &[String]| {
        if items.is_empty() {
            none.clone()
        } else {
            items
                .iter()
                .take(48)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let toolchain_file = report
        .project
        .toolchain_file
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| none.clone());
    let override_source = report
        .project
        .override_source
        .as_deref()
        .map(|source| override_source_label(&i18n, source))
        .unwrap_or_else(|| none.clone());
    content = content
        .child(detail_section(t("inspector.toolchain.project")))
        .child(detail_row(
            t("inspector.toolchain.toolchain_file"),
            toolchain_file,
        ))
        .child(detail_row(
            t("inspector.toolchain.configured_channel"),
            configured.channel.clone().unwrap_or_else(|| none.clone()),
        ))
        .child(detail_row(
            t("inspector.toolchain.components_requested"),
            join_list(&configured.components),
        ))
        .child(detail_row(
            t("inspector.toolchain.targets_requested"),
            join_list(&configured.targets),
        ))
        .child(detail_row(
            t("inspector.toolchain.active"),
            report
                .project
                .active_toolchain
                .clone()
                .unwrap_or_else(|| none.clone()),
        ))
        .child(detail_row(
            t("inspector.toolchain.override"),
            override_source,
        ))
        .child(detail_row(
            t("inspector.toolchain.host"),
            report.project.host.clone().unwrap_or_else(|| none.clone()),
        ))
        .child(detail_row(
            t("inspector.toolchain.release"),
            report
                .project
                .rustc_release
                .clone()
                .unwrap_or_else(|| none.clone()),
        ))
        .child(detail_row(
            t("inspector.toolchain.channel"),
            report
                .project
                .rustc_channel
                .clone()
                .unwrap_or_else(|| none.clone()),
        ))
        .child(detail_row(
            t("inspector.toolchain.targets"),
            join_list(&report.project.targets),
        ))
        .child(detail_row(
            t("inspector.toolchain.components"),
            join_list(&report.project.components),
        ))
        .child(detail_row(
            t("inspector.toolchain.managed_ra"),
            report.managed_rust_analyzer.display().to_string(),
        ))
        .child(detail_row(
            t("inspector.toolchain.managed_lldb"),
            report.managed_codelldb.display().to_string(),
        ));
    if !report.project.warnings.is_empty() {
        content = content.child(detail_section(t("inspector.toolchain.warnings")));
        for warning in &report.project.warnings {
            content = content.child(detail_row_colored(
                t("inspector.toolchain.warnings"),
                warning.clone(),
                0xe5c07b,
            ));
        }
    }
    content.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_cargo::{
        CargoPackage, CargoTarget, PackageDependency, TargetKind, parse_dependency_graph,
    };

    fn node(name: &str, children: Vec<ModuleNode>) -> ModuleNode {
        ModuleNode {
            crate_name: "demo".to_owned(),
            package: "demo".to_owned(),
            name: name.to_owned(),
            visibility: "pub".to_owned(),
            module_path: format!("crate::{name}"),
            file: PathBuf::from("/tmp/demo/src/lib.rs"),
            declaration_line: 1,
            declaration_column: 0,
            resolved_file: Some(PathBuf::from("/tmp/demo/src/lib.rs")),
            inline: false,
            cfg: Vec::new(),
            status: ModuleStatus::Resolved,
            children,
        }
    }

    #[test]
    fn module_rows_respect_collapse_and_query() {
        let roots = vec![node(
            "demo",
            vec![
                node("app", vec![node("commands", Vec::new())]),
                node("state", Vec::new()),
            ],
        )];
        let mut rows = Vec::new();
        collect_module_rows(&roots, None, 0, "", &HashSet::new(), &mut rows);
        let names = rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["demo", "app", "commands", "state"]);
        assert_eq!(rows[2].depth, 2);

        let mut collapsed = HashSet::new();
        collapsed.insert(ModuleRef::root(0).child(0).key());
        rows.clear();
        collect_module_rows(&roots, None, 0, "", &collapsed, &mut rows);
        let names = rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["demo", "app", "state"]);
        assert!(rows[1].collapsed);

        rows.clear();
        collect_module_rows(&roots, None, 0, "commands", &collapsed, &mut rows);
        let names = rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["demo", "app", "commands"]);
        assert!(!rows[1].collapsed);

        rows.clear();
        collect_module_rows(&roots, None, 0, "missing", &collapsed, &mut rows);
        assert!(rows.is_empty());
    }

    fn dependency_fixture() -> (CargoProject, DependencyGraph) {
        let project = CargoProject {
            workspace_root: PathBuf::from("/tmp/demo"),
            workspace_name: "demo".to_owned(),
            workspace_manifest: PathBuf::from("/tmp/demo/Cargo.toml"),
            packages: vec![CargoPackage {
                id: "a 0.1.0".to_owned(),
                name: "a".to_owned(),
                version: "0.1.0".to_owned(),
                edition: Some("2021".to_owned()),
                manifest_path: PathBuf::from("/tmp/demo/a/Cargo.toml"),
                directory: PathBuf::from("/tmp/demo/a"),
                targets: vec![CargoTarget {
                    name: "a".to_owned(),
                    kind: TargetKind::Lib,
                    src_path: PathBuf::from("/tmp/demo/a/src/lib.rs"),
                    test: true,
                    doctest: true,
                }],
                dependencies: vec![
                    PackageDependency {
                        name: "serde".to_owned(),
                        package: "serde".to_owned(),
                        requirement: "^1.0".to_owned(),
                        kind: DependencyKind::Normal,
                        optional: true,
                        uses_default_features: true,
                        features: vec!["derive".to_owned()],
                        target: None,
                        path: None,
                        source: Some(
                            "registry+https://github.com/rust-lang/crates.io-index".to_owned(),
                        ),
                    },
                    PackageDependency {
                        name: "temp".to_owned(),
                        package: "temp".to_owned(),
                        requirement: "*".to_owned(),
                        kind: DependencyKind::Development,
                        optional: false,
                        uses_default_features: true,
                        features: Vec::new(),
                        target: None,
                        path: Some(PathBuf::from("/tmp/demo/temp")),
                        source: None,
                    },
                ],
                features: Default::default(),
            }],
        };
        let graph = parse_dependency_graph(
            r#"{
                "workspace_root": "/tmp/demo",
                "workspace_members": ["a 0.1.0"],
                "packages": [
                    {"id":"a 0.1.0","name":"a","version":"0.1.0","manifest_path":"/tmp/demo/a/Cargo.toml","targets":[{"name":"a","kind":["lib"],"src_path":"/tmp/demo/a/src/lib.rs"}]},
                    {"id":"serde#1","name":"serde","version":"1.0.200","source":"registry+https://github.com/rust-lang/crates.io-index","manifest_path":"/registry/serde/Cargo.toml","targets":[{"name":"serde","kind":["lib"],"src_path":"/registry/serde/src/lib.rs"}]},
                    {"id":"itoa#1","name":"itoa","version":"1.0.14","source":"registry+https://github.com/rust-lang/crates.io-index","manifest_path":"/registry/itoa/Cargo.toml","targets":[{"name":"itoa","kind":["lib"],"src_path":"/registry/itoa/src/lib.rs"}]},
                    {"id":"temp#1","name":"temp","version":"0.5.0","manifest_path":"/tmp/demo/temp/Cargo.toml","targets":[{"name":"temp","kind":["lib"],"src_path":"/tmp/demo/temp/src/lib.rs"}]}
                ],
                "resolve": {"nodes": [
                    {"id":"a 0.1.0","deps":[{"name":"serde","pkg":"serde#1","dep_kinds":[{"kind":null,"target":null}]},{"name":"temp","pkg":"temp#1","dep_kinds":[{"kind":"dev","target":null}]}],"features":[]},
                    {"id":"serde#1","deps":[{"name":"itoa","pkg":"itoa#1","dep_kinds":[{"kind":null,"target":null}]}],"features":[]},
                    {"id":"itoa#1","deps":[],"features":[]},
                    {"id":"temp#1","deps":[],"features":[]}
                ]}
            }"#,
        )
        .expect("graph fixture parses");
        (project, graph)
    }

    #[test]
    fn dependency_rows_build_hierarchy_kinds_and_filters() {
        let (project, graph) = dependency_fixture();
        let (rows, truncated) =
            build_dependency_rows(&project, Some(&graph), "", &HashSet::new(), None);
        assert!(!truncated);
        let labels = rows
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["a", "serde 1.0.200", "itoa 1.0.14", "temp 0.5.0"]);
        assert_eq!(rows[0].depth, 0);
        assert!(rows[0].is_package);
        assert_eq!(rows[1].depth, 1);
        assert!(rows[1].optional);
        assert!(!rows[1].local);
        assert_eq!(rows[1].kinds, [DependencyKind::Normal]);
        assert_eq!(rows[2].depth, 2);
        assert!(rows[2].transitive);
        assert_eq!(rows[3].kinds, [DependencyKind::Development]);
        assert!(rows[3].local);
        let serde_selection = rows[1].selection.clone();
        let selection = rows[2]
            .selection
            .clone()
            .expect("transitive row has selection");
        assert_eq!(selection.node_id.as_deref(), Some("itoa#1"));
        assert_eq!(selection.parent_id.as_deref(), Some("serde#1"));
        assert_eq!(selection.declared, Some(0));

        let mut collapsed = HashSet::new();
        collapsed.insert("dep:a:0".to_owned());
        let (rows, _) = build_dependency_rows(&project, Some(&graph), "", &collapsed, None);
        let labels = rows
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["a", "serde 1.0.200", "temp 0.5.0"]);
        assert!(rows[1].collapsed);
        assert!(rows[1].has_children);

        let (rows, _) =
            build_dependency_rows(&project, Some(&graph), "itoa", &HashSet::new(), None);
        let labels = rows
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["a", "serde 1.0.200", "itoa 1.0.14"]);

        let (rows, _) =
            build_dependency_rows(&project, Some(&graph), "temp", &HashSet::new(), None);
        let labels = rows
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["a", "temp 0.5.0"]);

        let (rows, _) = build_dependency_rows(
            &project,
            Some(&graph),
            "",
            &HashSet::new(),
            serde_selection.as_ref(),
        );
        assert!(rows[1].selected);
        assert!(!rows[0].selected);
    }
}
