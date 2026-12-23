use super::*;
use gpui::{InteractiveElement, Role, StatefulInteractiveElement, Styled};

pub(crate) fn explorer(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let root_name = ide
        .workspace
        .root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let root_path = ide.workspace.root.display().to_string();
    let panel = div()
        .w(px(EXPLORER_WIDTH))
        .min_w(px(EXPLORER_WIDTH))
        .h_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(theme.panel))
        .border_r_1()
        .border_color(rgb(theme.background))
        .child(
            div()
                .id("project-explorer-heading")
                .h(px(34.))
                .min_h(px(34.))
                .px_4()
                .flex()
                .items_center()
                .role(Role::Heading)
                .aria_label(ide.preferences.i18n.t("explorer.project"))
                .aria_level(2)
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme.comment))
                .child(ide.preferences.i18n.t("explorer.project").to_owned()),
        )
        .child(
            div()
                .id("project-explorer-root")
                .mx_2()
                .mb_1()
                .px_2()
                .h(px(30.))
                .flex()
                .items_center()
                .gap_2()
                .rounded_sm()
                .role(Role::TreeItem)
                .aria_label(root_path)
                .aria_expanded(true)
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme.foreground))
                .bg(rgb(theme.background).opacity(0.45))
                .child(
                    svg()
                        .data(ide_theme::icon("folder").unwrap_or_default())
                        .size(px(15.))
                        .text_color(rgb(theme.accent))
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(root_name),
                ),
        );
    let mut tree = div()
        .id("project-explorer-tree")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .role(Role::Tree)
        .aria_label(ide.preferences.i18n.t("explorer.project"));
    if ide.workspace.loading {
        tree = tree.child(
            div()
                .px_4()
                .py_2()
                .text_sm()
                .text_color(rgb(theme.comment))
                .child(ide.preferences.i18n.t("explorer.reading").to_owned()),
        );
    }
    for entry in &ide.workspace.entries {
        if is_hidden_by_collapsed(ide, &entry.path) {
            continue;
        }
        let depth = entry.relative.components().count().saturating_sub(1);
        let collapsed = ide.workspace.collapsed.contains(&entry.path);
        let folder_kind = entry
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let icon_name = if entry.is_dir {
            if folder_kind == "src" {
                "src"
            } else if matches!(folder_kind, "tests" | "test") {
                "tests"
            } else if folder_kind == ".git" {
                "git"
            } else {
                "folder"
            }
        } else {
            icon_key(&entry.path)
        };
        let path = entry.path.clone();
        let keyboard_path = path.clone();
        let is_dir = entry.is_dir;
        let selected = ide
            .active_document()
            .is_some_and(|document| document.path == entry.path);
        let row_name = entry
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let row = div()
            .id(format!("project-entry-{}", entry.relative.display()))
            .h(px(26.))
            .min_h(px(26.))
            .pl(px(12. + depth as f32 * 13.))
            .pr_2()
            .flex()
            .items_center()
            .gap_2()
            .role(Role::TreeItem)
            .aria_label(entry.path.display().to_string())
            .aria_selected(selected)
            .when(is_dir, |row| row.aria_expanded(!collapsed))
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| style.bg(rgb(theme.accent).opacity(0.2)))
            .text_size(px(12.))
            .bg(if selected {
                rgb(theme.accent).opacity(0.2)
            } else {
                rgb(theme.panel)
            })
            .border_l_2()
            .border_color(if selected {
                rgb(theme.accent)
            } else if depth > 0 {
                rgb(theme.comment).opacity(0.14)
            } else {
                rgb(theme.panel)
            })
            .text_color(if entry.is_dir {
                rgb(theme.type_color)
            } else {
                rgb(theme.foreground)
            })
            .hover(|style| style.bg(rgb(theme.background)))
            .child(if entry.is_dir {
                if collapsed { "›" } else { "⌄" }
            } else {
                ""
            })
            .child(
                svg()
                    .data(
                        ide_theme::icon(icon_name)
                            .unwrap_or(ide_theme::icon("file").unwrap_or_default()),
                    )
                    .size(px(15.))
                    .text_color(if entry.is_dir {
                        rgb(theme.accent)
                    } else {
                        rgb(match icon_name {
                            "rust" => theme.function,
                            "toml" | "lock" => theme.number,
                            _ => theme.comment,
                        })
                    })
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(row_name),
            );
        let row = row.on_key_down(cx.listener(move |ide, event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | " ") {
                if is_dir {
                    if !ide.workspace.collapsed.insert(keyboard_path.clone()) {
                        ide.workspace.collapsed.remove(&keyboard_path);
                    }
                    cx.notify();
                } else {
                    ide.open_file(keyboard_path.clone(), cx);
                }
            }
        }));
        let row = if is_dir {
            row.on_click(cx.listener(move |ide, _, _, cx| {
                if !ide.workspace.collapsed.insert(path.clone()) {
                    ide.workspace.collapsed.remove(&path);
                }
                cx.notify();
            }))
        } else {
            row.on_click(cx.listener(move |ide, _, _, cx| ide.open_file(path.clone(), cx)))
        };
        tree = tree.child(row);
    }
    panel.child(tree)
}

pub(crate) fn is_hidden_by_collapsed(ide: &RustIde, path: &Path) -> bool {
    ide.workspace
        .collapsed
        .iter()
        .any(|collapsed| path != collapsed && path.starts_with(collapsed))
}

pub(crate) fn scan_workspace(root: &Path) -> std::io::Result<Vec<TreeEntry>> {
    let mut entries = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some("target" | ".git")))
        .build();
    for result in walker {
        let entry = result.map_err(std::io::Error::other)?;
        let path = entry.path();
        if path == root {
            continue;
        }
        let relative = path.strip_prefix(root).unwrap_or(path).to_path_buf();
        if relative
            .components()
            .any(|component| component.as_os_str() == "target")
        {
            continue;
        }
        let metadata = entry.metadata().map_err(std::io::Error::other)?;
        if metadata.is_dir() || metadata.is_file() {
            entries.push(TreeEntry {
                path: path.to_path_buf(),
                relative,
                is_dir: metadata.is_dir(),
            });
        }
    }
    entries.sort_by(|left, right| {
        natural_cmp(
            &left.relative.to_string_lossy(),
            &right.relative.to_string_lossy(),
        )
    });
    Ok(entries)
}

pub(crate) fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut digits = String::new();
    while let Some(character) = chars.peek().copied() {
        if !character.is_ascii_digit() {
            break;
        }
        digits.push(character);
        chars.next();
    }
    digits
}

pub(crate) fn natural_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let mut left = left.chars().peekable();
    let mut right = right.chars().peekable();
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(lc), Some(rc)) => {
                if lc.is_ascii_digit() && rc.is_ascii_digit() {
                    let lnum = take_digits(&mut left);
                    let rnum = take_digits(&mut right);
                    let ltrim = lnum.trim_start_matches('0');
                    let rtrim = rnum.trim_start_matches('0');
                    let ordering = ltrim
                        .len()
                        .cmp(&rtrim.len())
                        .then_with(|| ltrim.cmp(rtrim))
                        .then_with(|| lnum.len().cmp(&rnum.len()));
                    if ordering != std::cmp::Ordering::Equal {
                        return ordering;
                    }
                } else {
                    let ordering = lc.cmp(&rc);
                    if ordering != std::cmp::Ordering::Equal {
                        return ordering;
                    }
                    left.next();
                    right.next();
                }
            }
        }
    }
}

pub(crate) fn icon_key(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("rs") => "rust",
        Some("toml") => "toml",
        _ if path.file_name().is_some_and(|name| name == "Cargo.lock") => "lock",
        _ => "file",
    }
}
