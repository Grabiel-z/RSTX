use super::*;

pub(crate) fn explorer(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let root_name = ide
        .workspace
        .root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let mut panel = div()
        .w(px(220.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(0x21252b))
        .border_r_1()
        .border_color(rgb(0x181a1f))
        .child(
            div()
                .h(px(30.))
                .px_4()
                .flex()
                .items_center()
                .text_xs()
                .text_color(rgb(0x9da5b4))
                .child(ide.preferences.i18n.t("explorer.folders").to_owned()),
        )
        .child(
            div()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(rgb(0xe5c07b))
                .child(format!("⌄  {root_name}")),
        );
    if ide.workspace.loading {
        panel = panel.child(
            div()
                .px_4()
                .py_2()
                .text_sm()
                .text_color(rgb(0x7f8793))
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
        let is_dir = entry.is_dir;
        let selected = ide
            .active_document()
            .is_some_and(|document| document.path == entry.path);
        let row = div()
            .h(px(24.))
            .pl(px(10. + depth as f32 * 12.))
            .pr_2()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(12.))
            .bg(if selected {
                rgb(0x343b48)
            } else {
                rgb(0x21252b)
            })
            .border_l_1()
            .border_color(if depth > 0 {
                rgb(0x343b48)
            } else {
                rgb(0x21252b)
            })
            .text_color(if entry.is_dir {
                rgb(0xe5c07b)
            } else {
                rgb(0xb8bec9)
            })
            .hover(|style| style.bg(rgb(0x353b45)))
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
                    .text_color(rgb(if entry.is_dir {
                        0x61afef
                    } else {
                        match icon_name {
                            "rust" => 0xdea584,
                            "toml" | "lock" => 0xe5c07b,
                            _ => 0xabb2bf,
                        }
                    }))
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(
                        entry
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string(),
                    ),
            );
        let row = if is_dir {
            row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    if !ide.workspace.collapsed.insert(path.clone()) {
                        ide.workspace.collapsed.remove(&path);
                    }
                    cx.notify();
                }),
            )
        } else {
            row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| ide.open_file(path.clone(), cx)),
            )
        };
        panel = panel.child(row);
    }
    panel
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
