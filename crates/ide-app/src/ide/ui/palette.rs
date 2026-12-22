use super::*;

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
    if matches!(modal, Modal::Status | Modal::Shortcuts | Modal::About) {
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
