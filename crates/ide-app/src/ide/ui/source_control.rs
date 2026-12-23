use super::*;

const SCM_TEXT: u32 = 0xd7dae0;
const SCM_MUTED: u32 = 0x7f8793;
const SCM_SURFACE: u32 = 0x1e2228;
const SCM_BORDER: u32 = 0x3e4451;
const SCM_SELECTED: u32 = 0x2c313a;
const SCM_ADDED: u32 = 0x98c379;
const SCM_MODIFIED: u32 = 0x61afef;
const SCM_DELETED: u32 = 0xe06c75;
const SCM_CONFLICT: u32 = 0xe5c07b;

fn kind_letter(kind: ide_git::StatusKind) -> &'static str {
    match kind {
        ide_git::StatusKind::Unchanged => " ",
        ide_git::StatusKind::New => "A",
        ide_git::StatusKind::Modified => "M",
        ide_git::StatusKind::Deleted => "D",
        ide_git::StatusKind::Renamed => "R",
        ide_git::StatusKind::TypeChange => "T",
        ide_git::StatusKind::Conflict => "!",
        ide_git::StatusKind::Unreadable => "?",
    }
}

fn kind_color(kind: ide_git::StatusKind) -> u32 {
    match kind {
        ide_git::StatusKind::New => SCM_ADDED,
        ide_git::StatusKind::Deleted => SCM_DELETED,
        ide_git::StatusKind::Conflict => SCM_CONFLICT,
        _ => SCM_MODIFIED,
    }
}

fn scm_button(
    cx: &mut Context<RustIde>,
    id: String,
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
        .border_color(rgb(SCM_BORDER))
        .bg(rgb(SCM_SELECTED))
        .text_color(rgb(if enabled { SCM_TEXT } else { 0x5c6370 }))
        .child(label);
    if enabled {
        button = button
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x3e4451)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    cx.stop_propagation();
                    on_click(ide, cx);
                }),
            );
    }
    button.into_any_element()
}

fn scm_input(
    ide: &RustIde,
    cx: &mut Context<RustIde>,
    id: &'static str,
    value: String,
    hint: String,
    input: PanelInput,
    width: Option<f32>,
) -> gpui::AnyElement {
    let empty = value.is_empty();
    let active = ide.ui.panel_input == Some(input);
    let mut field = div()
        .id(id)
        .px_2()
        .py(px(1.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if active { SCM_MODIFIED } else { SCM_BORDER }))
        .bg(rgb(SCM_SURFACE))
        .text_color(rgb(if empty { 0x636d83 } else { SCM_TEXT }))
        .cursor_text()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(if empty { hint } else { value })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ide, _, window, cx| {
                if let Some(previous) = ide.ui.panel_input
                    && previous != input
                {
                    ide.finish_git_panel_input(previous, cx);
                }
                ide.terminal.focused = false;
                ide.ui.panel_input = Some(input);
                window.focus(&ide.focus_handle, cx);
                cx.notify();
            }),
        );
    if let Some(width) = width {
        field = field.w(px(width));
    } else {
        field = field.flex_1().min_w(px(60.));
    }
    field.into_any_element()
}

fn entry_row(
    ide: &RustIde,
    cx: &mut Context<RustIde>,
    entry: &ide_git::StatusEntry,
    staged: bool,
    root: &Path,
) -> gpui::AnyElement {
    let path = entry.path.clone();
    let selected = ide.git.selected_diff_for(&path, staged);
    let display = path.display().to_string();
    let kind = if staged { entry.index } else { entry.worktree };
    let i18n = &ide.preferences.i18n;
    let open_path = root.join(&path);
    let mut row = div()
        .id(format!("scm-entry-{display}-{staged}"))
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .py(px(1.))
        .rounded(px(3.))
        .bg(rgb(if selected { 0x3e4451 } else { 0x21252b }))
        .hover(|style| style.bg(rgb(SCM_SELECTED)))
        .text_color(rgb(SCM_TEXT))
        .child(
            div()
                .w(px(12.))
                .flex_shrink_0()
                .text_color(rgb(kind_color(kind)))
                .child(kind_letter(kind)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .cursor_pointer()
                .child(display.clone())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener({
                        let path = path.clone();
                        move |ide, _, _, cx| {
                            ide.git_select_file(path.clone(), staged, cx);
                        }
                    }),
                ),
        );
    if entry.renamed_from.is_some() {
        row = row.child(div().text_color(rgb(SCM_MUTED)).child("R"));
    }
    row = row.child(
        div()
            .id(format!("scm-open-{display}-{staged}"))
            .px_1()
            .cursor_pointer()
            .text_color(rgb(SCM_MUTED))
            .hover(|style| style.text_color(rgb(SCM_TEXT)))
            .child("↗")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ide, _, _, cx| {
                    cx.stop_propagation();
                    if open_path.is_file() {
                        ide.open_file(open_path.clone(), cx);
                    }
                }),
            ),
    );
    if staged {
        row = row.child(div().child(scm_button(
            cx,
            format!("scm-unstage-{display}"),
            i18n.t("git.unstage").to_owned(),
            true,
            {
                let path = path.clone();
                move |ide, cx| ide.git_unstage_path(path.clone(), cx)
            },
        )));
    } else if entry.untracked() {
        row = row.child(div().child(scm_button(
            cx,
            format!("scm-stage-{display}"),
            i18n.t("git.stage").to_owned(),
            true,
            {
                let path = path.clone();
                move |ide, cx| ide.git_stage_path(path.clone(), cx)
            },
        )));
        row = row.child(div().child(scm_button(
            cx,
            format!("scm-delete-{display}"),
            i18n.t("git.delete").to_owned(),
            true,
            {
                let path = path.clone();
                move |ide, cx| ide.git_request_discard(path.clone(), true, cx)
            },
        )));
    } else if entry.conflicted() {
        row = row.child(div().child(scm_button(
            cx,
            format!("scm-resolve-{display}"),
            i18n.t("git.stage").to_owned(),
            true,
            {
                let path = path.clone();
                move |ide, cx| ide.git_stage_path(path.clone(), cx)
            },
        )));
    } else {
        row = row.child(div().child(scm_button(
            cx,
            format!("scm-stage-{display}"),
            i18n.t("git.stage").to_owned(),
            true,
            {
                let path = path.clone();
                move |ide, cx| ide.git_stage_path(path.clone(), cx)
            },
        )));
        row = row.child(div().child(scm_button(
            cx,
            format!("scm-discard-{display}"),
            i18n.t("git.discard").to_owned(),
            true,
            {
                let path = path.clone();
                move |ide, cx| ide.git_request_discard(path.clone(), false, cx)
            },
        )));
    }
    row.into_any_element()
}

pub(crate) fn source_control_body(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement {
    ide.terminal.focused = false;
    let i18n = &ide.preferences.i18n;
    let status = ide.git.status.clone();
    let branch_label = ide.git.branch_label();
    let refreshing = ide.git.refreshing;
    let busy = ide.git.busy;

    let mut header = div()
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .flex_shrink_0()
        .border_b_1()
        .border_color(rgb(0x181a1f))
        .text_xs()
        .text_color(rgb(SCM_TEXT))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(toolbar_icon("git"))
                .child(i18n.t("panel.source_control").to_owned()),
        );
    if let Some(status) = status.as_ref().filter(|status| status.is_repository) {
        header = header
            .child(
                div()
                    .text_color(rgb(SCM_MODIFIED))
                    .child(branch_label.clone()),
            )
            .child(div().text_color(rgb(SCM_MUTED)).child(if status.detached {
                i18n.t("git.detached").to_owned()
            } else if status.unborn {
                i18n.t("git.unborn").to_owned()
            } else {
                status
                    .head
                    .as_deref()
                    .map(|head| head.chars().take(7).collect::<String>())
                    .unwrap_or_default()
            }));
    }
    header = header.child(div().flex_1());
    if let Some(message) = ide.git.message.clone() {
        header = header.child(div().text_color(rgb(SCM_ADDED)).child(message));
    }
    if let Some(error) = ide.git.error.clone() {
        header = header.child(div().text_color(rgb(SCM_DELETED)).child(error));
    }
    header = header.child(scm_button(
        cx,
        "scm-refresh".to_owned(),
        if refreshing {
            i18n.t("git.refreshing").to_owned()
        } else {
            i18n.t("git.refresh").to_owned()
        },
        !refreshing,
        |ide, cx| ide.request_git_refresh(true, cx),
    ));

    let mut body = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .text_xs();
    body = body.child(header);

    if let Some(pending) = ide.git.pending_discard.clone() {
        let prompt = if pending.untracked {
            format!(
                "{}: {}?",
                i18n.t("git.confirm_delete"),
                pending.path.display()
            )
        } else {
            format!(
                "{}: {}?",
                i18n.t("git.confirm_discard"),
                pending.path.display()
            )
        };
        body = body.child(
            div()
                .px_3()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .bg(rgb(0x3a2f22))
                .border_b_1()
                .border_color(rgb(0x5c4a2e))
                .text_xs()
                .text_color(rgb(SCM_CONFLICT))
                .child(div().flex_1().child(prompt))
                .child(scm_button(
                    cx,
                    "scm-confirm-discard".to_owned(),
                    i18n.t("git.confirm").to_owned(),
                    !busy,
                    |ide, cx| ide.git_confirm_discard(cx),
                ))
                .child(scm_button(
                    cx,
                    "scm-cancel-discard".to_owned(),
                    i18n.t("git.cancel").to_owned(),
                    true,
                    |ide, cx| ide.git_cancel_discard(cx),
                )),
        );
    }

    let Some(status) = status else {
        return body
            .child(
                div()
                    .p_3()
                    .text_color(rgb(SCM_MUTED))
                    .child(i18n.t("git.loading").to_owned()),
            )
            .into_any_element();
    };
    if !status.is_repository {
        return body
            .child(
                div().p_3().text_color(rgb(SCM_MUTED)).child(
                    status
                        .error
                        .clone()
                        .unwrap_or_else(|| i18n.t("git.no_repo").to_owned()),
                ),
            )
            .into_any_element();
    }
    let root = status.root.clone();
    let staged = status
        .files
        .iter()
        .filter(|entry| entry.staged() && !entry.conflicted())
        .cloned()
        .collect::<Vec<_>>();
    let unstaged = status
        .files
        .iter()
        .filter(|entry| entry.unstaged() && !entry.untracked() && !entry.conflicted())
        .cloned()
        .collect::<Vec<_>>();
    let untracked = status
        .files
        .iter()
        .filter(|entry| entry.untracked())
        .cloned()
        .collect::<Vec<_>>();
    let conflicted = status
        .files
        .iter()
        .filter(|entry| entry.conflicted())
        .cloned()
        .collect::<Vec<_>>();

    // Changes column: staged, unstaged, untracked, conflicts.
    let mut changes = div()
        .w(px(270.))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(rgb(0x181a1f));
    let mut staged_col = div()
        .id("scm-staged-list")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .p_2()
        .flex()
        .flex_col()
        .gap(px(1.));
    if !conflicted.is_empty() {
        staged_col = staged_col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_color(rgb(SCM_CONFLICT))
                .child(format!(
                    "{} ({})",
                    i18n.t("git.conflicts"),
                    conflicted.len()
                )),
        );
        for entry in &conflicted {
            staged_col = staged_col.child(entry_row(ide, cx, entry, false, &root));
        }
    }
    staged_col = staged_col.child(
        div()
            .pt_1()
            .flex()
            .items_center()
            .justify_between()
            .text_color(rgb(SCM_MUTED))
            .child(format!(
                "{} ({})",
                i18n.t("git.staged_changes"),
                staged.len()
            ))
            .child(scm_button(
                cx,
                "scm-unstage-all".to_owned(),
                i18n.t("git.unstage_all").to_owned(),
                !staged.is_empty() && !busy,
                |ide, cx| ide.git_unstage_all(cx),
            )),
    );
    if staged.is_empty() {
        staged_col = staged_col.child(
            div()
                .text_color(rgb(0x5c6370))
                .child(i18n.t("git.no_staged").to_owned()),
        );
    }
    for entry in &staged {
        staged_col = staged_col.child(entry_row(ide, cx, entry, true, &root));
    }
    changes = changes.child(
        div()
            .max_h(px(130.))
            .min_h(px(50.))
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(rgb(0x181a1f))
            .child(staged_col),
    );

    let mut worktree_col = div()
        .id("scm-worktree-list")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .p_2()
        .flex()
        .flex_col()
        .gap(px(1.));
    worktree_col = worktree_col.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().text_color(rgb(SCM_MUTED)).child(format!(
                "{} ({})",
                i18n.t("git.changes"),
                unstaged.len() + untracked.len()
            )))
            .child(scm_button(
                cx,
                "scm-stage-all".to_owned(),
                i18n.t("git.stage_all").to_owned(),
                !(unstaged.is_empty() && untracked.is_empty()) && !busy,
                |ide, cx| ide.git_stage_all(cx),
            )),
    );
    if unstaged.is_empty() && untracked.is_empty() {
        worktree_col = worktree_col.child(
            div()
                .text_color(rgb(0x5c6370))
                .child(i18n.t("git.clean").to_owned()),
        );
    }
    for entry in unstaged.iter().chain(untracked.iter()) {
        worktree_col = worktree_col.child(entry_row(ide, cx, entry, false, &root));
    }
    changes = changes.child(worktree_col);

    // Commit and branches column.
    let commit_message = ide.git.commit_message.clone();
    let branch_input = ide.git.new_branch_name.clone();
    let branches = ide.git.branches.clone();
    let mut commit_col = div()
        .id("scm-commit-scroll")
        .w(px(230.))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.))
        .overflow_y_scroll()
        .border_r_1()
        .border_color(rgb(0x181a1f))
        .p_2()
        .flex()
        .flex_col()
        .gap_2();
    commit_col = commit_col
        .child(
            div()
                .text_color(rgb(SCM_MUTED))
                .child(i18n.t("git.commit_message").to_owned()),
        )
        .child(scm_input(
            ide,
            cx,
            "scm-commit-message",
            commit_message,
            i18n.t("git.commit_hint").to_owned(),
            PanelInput::GitCommitMessage,
            None,
        ))
        .child(scm_button(
            cx,
            "scm-commit".to_owned(),
            i18n.t("git.commit").to_owned(),
            !busy,
            |ide, cx| ide.git_commit(cx),
        ));
    if let Some(last_commit) = ide.git.last_commit.clone() {
        commit_col = commit_col.child(
            div()
                .text_color(rgb(SCM_ADDED))
                .child(format!("{} {last_commit}", i18n.t("git.committed"))),
        );
    }
    commit_col = commit_col
        .child(
            div()
                .pt_2()
                .border_t_1()
                .border_color(rgb(0x181a1f))
                .text_color(rgb(SCM_MUTED))
                .child(i18n.t("git.branches").to_owned()),
        )
        .child(scm_input(
            ide,
            cx,
            "scm-branch-name",
            branch_input,
            i18n.t("git.branch_hint").to_owned(),
            PanelInput::GitBranchName,
            None,
        ))
        .child(scm_button(
            cx,
            "scm-branch-create".to_owned(),
            i18n.t("git.create_branch").to_owned(),
            !busy,
            |ide, cx| ide.git_create_branch(cx),
        ));
    for branch in &branches {
        let name = branch.name.clone();
        let is_head = branch.is_head;
        commit_col = commit_col.child(
            div()
                .id(format!("scm-branch-{}", branch.name))
                .px_2()
                .py(px(1.))
                .rounded(px(3.))
                .bg(rgb(if is_head { 0x3e4451 } else { 0x21252b }))
                .text_color(rgb(if is_head { 0xffffff } else { SCM_TEXT }))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(SCM_SELECTED)))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(format!(
                    "{}{}",
                    if is_head { "✓ " } else { "" },
                    branch.name
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        if !is_head {
                            ide.git_checkout_branch(name.clone(), cx);
                        }
                    }),
                ),
        );
    }

    // Diff / history column.
    let section = ide.git.section;
    let mut right = div()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden();
    let mut right_tabs = div()
        .px_2()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .flex_shrink_0()
        .border_b_1()
        .border_color(rgb(0x181a1f))
        .text_color(rgb(SCM_MUTED));
    for (tab, label) in [
        (
            GitSection::Changes,
            i18n.t("git.section.changes").to_owned(),
        ),
        (
            GitSection::History,
            i18n.t("git.section.history").to_owned(),
        ),
    ] {
        right_tabs = right_tabs.child(
            div()
                .id(format!("scm-section-{label}"))
                .px_2()
                .cursor_pointer()
                .text_color(rgb(if section == tab { SCM_TEXT } else { SCM_MUTED }))
                .hover(|style| style.text_color(rgb(SCM_TEXT)))
                .child(label)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.git.section = tab;
                        cx.notify();
                    }),
                ),
        );
    }
    right = right.child(right_tabs);

    if section == GitSection::History {
        let history = ide.git.history.clone();
        let selected_commit = ide.git.selected_commit.clone();
        let mut history_list = div()
            .id("scm-history-list")
            .max_h(px(110.))
            .overflow_y_scroll()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(0x181a1f))
            .p_1()
            .flex()
            .flex_col()
            .gap(px(1.));
        if history.is_empty() {
            history_list = history_list.child(
                div()
                    .p_1()
                    .text_color(rgb(0x5c6370))
                    .child(i18n.t("git.no_history").to_owned()),
            );
        }
        for commit in &history {
            let id = commit.id.clone();
            let selected = selected_commit
                .as_ref()
                .and_then(|detail| detail.info.as_ref())
                .is_some_and(|info| info.id == commit.id);
            history_list = history_list.child(
                div()
                    .id(format!("scm-commit-{}", commit.short_id))
                    .px_2()
                    .py(px(1.))
                    .rounded(px(3.))
                    .bg(rgb(if selected { 0x3e4451 } else { 0x21252b }))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(SCM_SELECTED)))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(format!(
                        "{} {} · {}",
                        commit.short_id, commit.summary, commit.author
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ide, _, _, cx| {
                            ide.git_select_commit(id.clone(), cx);
                        }),
                    ),
            );
        }
        right = right.child(history_list);
        let detail_content = if let Some(detail) = selected_commit {
            let mut lines = Vec::new();
            if let Some(info) = &detail.info {
                lines.push(format!("{} {}", info.short_id, info.summary));
                lines.push(format!("{} <{}>", info.author, info.email));
            }
            lines.push(detail.message.trim().to_owned());
            for file in &detail.files {
                lines.push(format!(
                    "{} {}",
                    kind_letter(file.index),
                    file.path.display()
                ));
            }
            lines.push(String::new());
            lines.push(detail.diff);
            lines.join("\n")
        } else {
            i18n.t("git.select_commit").to_owned()
        };
        right = right.child(
            div()
                .id("scm-commit-detail")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .p_2()
                .font_family("DejaVu Sans Mono")
                .text_color(rgb(SCM_TEXT))
                .child(detail_content),
        );
    } else {
        let diff = ide.git.diff.clone();
        let mut diff_header = div()
            .px_2()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(0x181a1f));
        let content = if let Some(diff) = diff {
            diff_header = diff_header
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(diff.title.clone()),
                )
                .child(if let Some(path) = diff.path.clone() {
                    let open_path = root.join(&path);
                    div()
                        .child(scm_button(
                            cx,
                            "scm-diff-open".to_owned(),
                            i18n.t("git.open_file").to_owned(),
                            open_path.is_file(),
                            move |ide, cx| {
                                if open_path.is_file() {
                                    ide.open_file(open_path.clone(), cx);
                                }
                            },
                        ))
                        .into_any_element()
                } else {
                    div().into_any_element()
                });
            if let Some(error) = diff.error.clone() {
                error
            } else if diff.text.is_empty() {
                i18n.t("git.empty_diff").to_owned()
            } else {
                diff.text
            }
        } else {
            i18n.t("git.select_file").to_owned()
        };
        right = right.child(diff_header).child(
            div()
                .id("scm-diff-view")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .p_2()
                .font_family("DejaVu Sans Mono")
                .text_color(rgb(SCM_TEXT))
                .child(content),
        );
    }

    body.child(
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .overflow_hidden()
            .child(changes)
            .child(commit_col)
            .child(right),
    )
    .into_any_element()
}
