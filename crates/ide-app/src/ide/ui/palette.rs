use super::*;

pub(crate) fn display_location_path(path: &std::path::Path, root: &std::path::Path) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        return relative.display().to_string();
    }
    path.components()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<std::path::PathBuf>()
        .display()
        .to_string()
}

pub(crate) fn modal_overlay(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let Some(modal) = ide.ui.modal else {
        return div().into_any_element();
    };
    let query = ide.ui.query.to_lowercase();
    let title = match modal {
        Modal::QuickOpen => format!(
            "{}: {}",
            ide.preferences.i18n.t("modal.quick_open"),
            ide.ui.query
        ),
        Modal::Find => format!("{}: {}", ide.preferences.i18n.t("modal.find"), ide.ui.query),
        Modal::Search => format!(
            "{}: {}",
            ide.preferences.i18n.t("modal.search"),
            ide.ui.query
        ),
        Modal::Replace => format!(
            "{}: {}",
            ide.preferences.i18n.t("modal.replace"),
            ide.ui.query
        ),
        Modal::Commands => format!(
            "{}: {}",
            ide.preferences.i18n.t("modal.commands"),
            ide.ui.query
        ),
        Modal::GotoSymbol => format!(
            "{}: {}",
            ide.preferences.i18n.t("modal.goto_symbol"),
            ide.ui.query
        ),
        Modal::GotoLine => format!(
            "{}: {}",
            ide.preferences.i18n.t("modal.goto_line"),
            ide.ui.query
        ),
        Modal::Status => ide.preferences.i18n.t("modal.status").to_owned(),
        Modal::Shortcuts => ide.preferences.i18n.t("modal.shortcuts").to_owned(),
        Modal::About => ide.preferences.i18n.t("modal.about").to_owned(),
        Modal::WorkspaceSymbols => format!(
            "{}: {}",
            ide.preferences.i18n.t("modal.workspace_symbols"),
            ide.ui.query
        ),
        Modal::NavigationPicker => ide.ui.navigation_title.clone(),
        Modal::CallHierarchy => ide.preferences.i18n.t("modal.call_hierarchy").to_owned(),
        Modal::CodeView => ide.ui.code_view.as_ref().map_or_else(
            || ide.preferences.i18n.t("modal.explain_error").to_owned(),
            |view| view.title.clone(),
        ),
    };
    let mut panel = div()
        .absolute()
        .top(px(65.))
        .left(px(340.))
        .w(px(520.))
        .max_h(px(500.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(0x1e2228))
        .border_1()
        .border_color(rgb(0x61afef))
        .shadow_lg()
        .child(
            div()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(rgb(0xd7dae0))
                .child(title),
        );
    if modal == Modal::CodeView {
        if let Some(view) = ide.ui.code_view.clone() {
            let mut actions = div()
                .px_3()
                .pb_2()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(0x7f8793))
                        .child(view.subtitle.clone()),
                )
                .child(div().flex_1());
            if view.copyable {
                let copy_label = ide.preferences.i18n.t("intel.copy").to_owned();
                actions = actions.child(
                    div()
                        .id("code-view-copy")
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(0x3e4451))
                        .text_xs()
                        .text_color(rgb(0x61afef))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .child(copy_label)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ide, _, _, cx| ide.copy_code_view(cx)),
                        ),
                );
            }
            let close_label = ide.preferences.i18n.t("intel.close").to_owned();
            actions = actions.child(
                div()
                    .id("code-view-close")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(0x3e4451))
                    .text_xs()
                    .text_color(rgb(0xabb2bf))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x2c313a)))
                    .child(close_label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|ide, _, _, cx| ide.close_code_view(cx)),
                    ),
            );
            panel = panel.child(actions);
            let language = match view.language {
                SourceLanguage::Rust => "rust",
                SourceLanguage::Toml => "toml",
                SourceLanguage::PlainText => "",
            };
            let theme = ide_theme::from_name(&ide.preferences.theme);
            panel = panel.child(
                div()
                    .id("code-view-scroll")
                    .max_h(px(430.))
                    .overflow_y_scroll()
                    .px_3()
                    .child(hover_code_block(0, language, &view.code, theme)),
            );
            panel = panel.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(0x7f8793))
                    .child(ide.preferences.i18n.t("intel.close_hint").to_owned()),
            );
        }
    } else if modal == Modal::CallHierarchy {
        if let Some(state) = ide.language.call_hierarchy.clone() {
            let direction_key = match state.direction {
                CallDirection::Incoming => "call_hierarchy.incoming",
                CallDirection::Outgoing => "call_hierarchy.outgoing",
            };
            let direction_label = ide.preferences.i18n.t(direction_key).to_owned();
            let root = state.root.clone();
            let root_file = root
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let incoming_label = ide
                .preferences
                .i18n
                .t("call_hierarchy.expand_in")
                .to_owned();
            let outgoing_label = ide
                .preferences
                .i18n
                .t("call_hierarchy.expand_out")
                .to_owned();
            let root_in = root.clone();
            let root_out = root.clone();
            panel = panel.child(
                div()
                    .px_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(div().flex_1().text_color(rgb(0xabb2bf)).child(format!(
                        "{direction_label} {} ({}) · {root_file}:{}",
                        root.name, root.kind, root.line
                    )))
                    .child(
                        div()
                            .id("call-hierarchy-root-in")
                            .px_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(0x3e4451))
                            .text_color(rgb(0x61afef))
                            .cursor_pointer()
                            .child(incoming_label.clone())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |ide, _, _, cx| {
                                    cx.stop_propagation();
                                    ide.request_call_hierarchy(
                                        root_in.clone(),
                                        CallDirection::Incoming,
                                        cx,
                                    );
                                }),
                            ),
                    )
                    .child(
                        div()
                            .id("call-hierarchy-root-out")
                            .px_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(0x3e4451))
                            .text_color(rgb(0x61afef))
                            .cursor_pointer()
                            .child(outgoing_label.clone())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |ide, _, _, cx| {
                                    cx.stop_propagation();
                                    ide.request_call_hierarchy(
                                        root_out.clone(),
                                        CallDirection::Outgoing,
                                        cx,
                                    );
                                }),
                            ),
                    ),
            );
            if state.loading {
                panel = panel.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(rgb(0x7f8793))
                        .child(ide.preferences.i18n.t("call_hierarchy.loading").to_owned()),
                );
            } else if state.items.is_empty() {
                panel = panel.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(rgb(0x7f8793))
                        .child(ide.preferences.i18n.t("call_hierarchy.empty").to_owned()),
                );
            }
            let root_path = ide.workspace.root.clone();
            let arrow = match state.direction {
                CallDirection::Incoming => "⬅",
                CallDirection::Outgoing => "➡",
            };
            for (index, call) in state.items.iter().take(50).enumerate() {
                let displayed_line = call.call_lines.first().copied().unwrap_or(call.symbol.line);
                let relative = display_location_path(&call.symbol.path, &root_path);
                let symbol = call.symbol.clone();
                let expand_in = call.symbol.clone();
                let expand_out = call.symbol.clone();
                let incoming_label = ide
                    .preferences
                    .i18n
                    .t("call_hierarchy.expand_in")
                    .to_owned();
                let outgoing_label = ide
                    .preferences
                    .i18n
                    .t("call_hierarchy.expand_out")
                    .to_owned();
                let row = div()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(rgb(0xd7dae0))
                    .bg(if index == state.index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(div().text_color(rgb(0x61afef)).child(arrow))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(
                                if symbol.detail.is_empty() || symbol.detail == symbol.name {
                                    format!("{}  {}", symbol.kind, symbol.name)
                                } else if symbol.detail.contains(&symbol.name) {
                                    symbol.detail.clone()
                                } else {
                                    format!("{}  {}  {}", symbol.kind, symbol.name, symbol.detail)
                                },
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x7f8793))
                            .child(format!("{relative}:{displayed_line}")),
                    )
                    .child(
                        div()
                            .id(format!("call-hierarchy-in-{index}"))
                            .px_1()
                            .text_xs()
                            .text_color(rgb(0x61afef))
                            .cursor_pointer()
                            .child(incoming_label)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |ide, _, _, cx| {
                                    cx.stop_propagation();
                                    ide.request_call_hierarchy(
                                        expand_in.clone(),
                                        CallDirection::Incoming,
                                        cx,
                                    );
                                }),
                            ),
                    )
                    .child(
                        div()
                            .id(format!("call-hierarchy-out-{index}"))
                            .px_1()
                            .text_xs()
                            .text_color(rgb(0x61afef))
                            .cursor_pointer()
                            .child(outgoing_label)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |ide, _, _, cx| {
                                    cx.stop_propagation();
                                    ide.request_call_hierarchy(
                                        expand_out.clone(),
                                        CallDirection::Outgoing,
                                        cx,
                                    );
                                }),
                            ),
                    );
                panel = panel.child(row.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        if let Some(hierarchy) = ide.language.call_hierarchy.as_mut() {
                            hierarchy.index = index;
                        }
                        ide.select_call_hierarchy(cx);
                    }),
                ));
            }
            panel = panel.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(0x7f8793))
                    .child(ide.preferences.i18n.t("call_hierarchy.hint").to_owned()),
            );
        }
    } else if modal == Modal::WorkspaceSymbols {
        let query = ide.ui.query.to_lowercase();
        let matching = ide
            .language
            .workspace_symbols
            .iter()
            .filter(|symbol| workspace_symbol_matches(symbol, &query))
            .take(50)
            .cloned()
            .collect::<Vec<_>>();
        if matching.is_empty() {
            let key = if query.is_empty() {
                "workspace_symbols.loading"
            } else {
                "workspace_symbols.empty"
            };
            panel = panel.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(0x7f8793))
                    .child(ide.preferences.i18n.t(key).to_owned()),
            );
        }
        let root = ide.workspace.root.clone();
        for (index, symbol) in matching.into_iter().enumerate() {
            let relative = display_location_path(&symbol.path, &root);
            let display = format!("{}  {}", symbol.kind, symbol.name);
            let meta = if symbol.container.is_empty() {
                format!("{relative}:{}", symbol.line)
            } else {
                format!("{} · {relative}:{}", symbol.container, symbol.line)
            };
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .bg(if index == ide.ui.command_index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(div().flex_1().child(display))
                    .child(div().text_xs().text_color(rgb(0x7f8793)).child(meta))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.ui.command_index = index;
                            ide.open_workspace_symbol_selection(cx);
                        }),
                    ),
            );
        }
    } else if modal == Modal::NavigationPicker {
        let root = ide.workspace.root.clone();
        let targets = ide.ui.navigation_picker.clone();
        for (index, target) in targets.into_iter().enumerate() {
            let relative = display_location_path(&target.path, &root);
            let display = format!("{relative}:{}:{}", target.line, target.character + 1);
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .bg(if index == ide.ui.command_index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(display)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.ui.command_index = index;
                            ide.open_navigation_selection(cx);
                        }),
                    ),
            );
        }
    } else if matches!(modal, Modal::Status | Modal::Shortcuts | Modal::About) {
        for line in &ide.ui.modal_lines {
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_size(px(12.))
                    .text_color(rgb(0xc8ccd4))
                    .font_family("DejaVu Sans Mono")
                    .child(line.clone()),
            );
        }
        panel = panel.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(rgb(0x7f8793))
                .child(ide.preferences.i18n.t("modal.close_hint").to_owned()),
        );
    } else if modal == Modal::Commands {
        let matching = COMMANDS
            .iter()
            .filter(|command| palette_matches(command, &query))
            .enumerate()
            .collect::<Vec<_>>();
        for (index, command) in matching {
            let label = ide.preferences.i18n.t(command).to_owned();
            let shortcut = command_shortcut(command).to_owned();
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .bg(if index == ide.ui.command_index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(div().flex_1().child(label))
                    .child(div().text_xs().text_color(rgb(0x7f8793)).child(shortcut))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, window, cx| {
                            ide.ui.command_index = index;
                            ide.execute_palette_command(window, cx);
                        }),
                    ),
            );
        }
    } else if modal == Modal::GotoSymbol {
        let matching = ide
            .language
            .symbols
            .iter()
            .filter(|symbol| symbol_matches(symbol, &query))
            .take(50)
            .cloned()
            .collect::<Vec<_>>();
        for (index, symbol) in matching.into_iter().enumerate() {
            let display = format!("{}  {}", symbol.kind, symbol.name);
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .bg(if index == ide.ui.command_index {
                        rgb(0x3e4451)
                    } else {
                        rgb(0x1e2228)
                    })
                    .child(div().flex_1().child(display))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x7f8793))
                            .child((symbol.line + 1).to_string()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.ui.command_index = index;
                            ide.open_symbol_selection(cx);
                        }),
                    ),
            );
        }
    } else if modal == Modal::Search && !query.is_empty() {
        let root = ide.workspace.root.clone();
        for result in ide.workspace.search_results.iter().take(20) {
            let path = result.path.clone();
            let line = result.line;
            let display = format!(
                "{}:{line}  {}",
                path.strip_prefix(&root).unwrap_or(&path).display(),
                result.text.trim()
            );
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .hover(|s| s.bg(rgb(0x2c313a)))
                    .child(display)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| ide.open_file_at(path.clone(), line, cx)),
                    ),
            );
        }
    } else if modal == Modal::QuickOpen {
        for entry in ide
            .workspace
            .entries
            .iter()
            .filter(|entry| !entry.is_dir && fuzzy_match(&entry.relative.to_string_lossy(), &query))
            .take(20)
        {
            let path = entry.path.clone();
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .hover(|s| s.bg(rgb(0x2c313a)))
                    .child(entry.relative.to_string_lossy().to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.ui.modal = None;
                            ide.open_file(path.clone(), cx);
                        }),
                    ),
            );
        }
    }
    panel.into_any_element()
}

pub(crate) fn fuzzy_match(candidate: &str, query: &str) -> bool {
    let lowercase = candidate.to_lowercase();
    let mut chars = lowercase.chars();
    query
        .chars()
        .all(|wanted| chars.by_ref().any(|got| got == wanted))
}

pub(crate) fn symbol_matches(symbol: &SymbolItem, query: &str) -> bool {
    fuzzy_match(&symbol.name, query) || fuzzy_match(&symbol.kind, query)
}
