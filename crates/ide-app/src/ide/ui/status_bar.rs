use super::*;

pub(crate) fn status_bar(ide: &RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let location = ide.active_document().map_or_else(
        || {
            format!(
                "{} 1, {} 1",
                ide.preferences.i18n.t("status.ln"),
                ide.preferences.i18n.t("status.col")
            )
        },
        |tab| {
            let rope = tab.buffer.text();
            let cursor = tab.buffer.cursor().min(rope.len_chars());
            let line = rope.char_to_line(cursor);
            let line_start = rope.line_to_char(line);
            format!(
                "{} {}, {} {}",
                ide.preferences.i18n.t("status.ln"),
                line + 1,
                ide.preferences.i18n.t("status.col"),
                cursor.saturating_sub(line_start) + 1
            )
        },
    );
    let ra = if ide.language.lsp_sender.is_some() {
        ide.preferences.i18n.t("status.ra_ready").to_owned()
    } else if ide.build.tool_status.contains("Downloading") {
        ide.preferences.i18n.t("status.ra_downloading").to_owned()
    } else {
        ide.preferences.i18n.t("status.ra_offline").to_owned()
    };
    let lldb = if ide.debugger.debug_sender.is_some() {
        ide.preferences.i18n.t("status.lldb_ready").to_owned()
    } else {
        ide.preferences.i18n.t("status.lldb_offline").to_owned()
    };
    let tools_missing = ide.language.lsp_sender.is_none() || ide.debugger.debug_sender.is_none();
    let downloading = ide.build.tool_status.contains("Downloading");
    let show_retry = ide.build.tool_error || (tools_missing && !downloading);
    let language_label = match ide
        .active_document()
        .map(|tab| SourceLanguage::from_path(&tab.path))
    {
        Some(SourceLanguage::Rust) => "Rust".to_owned(),
        Some(SourceLanguage::Toml) => "TOML".to_owned(),
        _ => ide.preferences.i18n.t("status.plain_text").to_owned(),
    };
    div()
        .h(px(22.))
        .px_3()
        .flex()
        .items_center()
        .gap_4()
        .bg(rgb(theme.panel))
        .text_xs()
        .text_color(rgb(theme.foreground))
        .child(
            div()
                .id("status-sidebar-toggle")
                .mr_1()
                .px_1()
                .cursor_pointer()
                .text_color(rgb(theme.comment))
                .hover(|style| style.text_color(rgb(theme.foreground)))
                .child("☰")
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.execute_command(IdeCommand::ToggleSidebar, None, cx);
                })),
        )
        .child(location)
        .child(ra)
        .child(lldb)
        .child(
            div()
                .id("workspace-trust")
                .px_1()
                .text_size(px(11.))
                .cursor_pointer()
                .text_color(rgb(if ide.workspace.trusted {
                    theme.comment
                } else {
                    theme.question
                }))
                .child(if ide.workspace.trusted {
                    ide.preferences.i18n.t("status.trusted").to_owned()
                } else {
                    ide.preferences.i18n.t("status.untrusted").to_owned()
                })
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.execute_command(IdeCommand::ToggleWorkspaceTrust, None, cx);
                })),
        )
        .child(
            div()
                .id("retry-tool-download")
                .px_1()
                .text_size(px(11.))
                .cursor_pointer()
                .text_color(rgb(theme.question))
                .child(if show_retry {
                    ide.preferences.i18n.t("status.retry_download").to_owned()
                } else {
                    String::new()
                })
                .on_click(cx.listener(|ide, _, _, cx| {
                    ide.execute_command(IdeCommand::RetryDownloads, None, cx);
                })),
        )
        .child(
            if ide.active_document().is_some_and(|tab| tab.large_file_mode) {
                div()
                    .px_1()
                    .rounded(px(3.))
                    .bg(rgb(0x3e4451))
                    .text_color(rgb(0xe5c07b))
                    .child(ide.preferences.i18n.t("editor.large_file").to_owned())
                    .into_any_element()
            } else {
                div().into_any_element()
            },
        )
        .child(div().flex_1())
        .child(format!(
            "{}{}   UTF-8   {}",
            ide.preferences
                .i18n
                .t("status.spaces")
                .trim_end_matches(|character: char| character.is_ascii_digit()),
            ide.preferences.tab_size,
            language_label
        ))
}
