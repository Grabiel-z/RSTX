use super::*;

pub(crate) fn completion_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    if ide.language.completions.is_empty() {
        return div().into_any_element();
    }
    let mut popup = div()
        .absolute()
        .top(px(ide.language.completion_anchor.1))
        .left(px(ide.language.completion_anchor.0))
        .w(px(340.))
        .max_h(px(260.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(theme.panel))
        .border_1()
        .border_color(rgb(theme.comment))
        .shadow_lg();
    for (index, item) in ide.language.completions.iter().take(12).enumerate() {
        let completion = item.clone();
        popup = popup.child(
            div()
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.))
                .bg(if index == ide.language.completion_index {
                    rgb(theme.background)
                } else {
                    rgb(0x21252b)
                })
                .text_color(rgb(theme.foreground))
                .child(
                    div()
                        .w(px(42.))
                        .text_color(rgb(theme.accent))
                        .child(item.kind.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(item.label.clone()),
                )
                .child(
                    div()
                        .max_w(px(130.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(rgb(theme.comment))
                        .child(item.detail.clone()),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.accept_completion_entry(&completion, cx);
                        ide.language.completions.clear();
                        cx.notify();
                    }),
                ),
        );
    }
    popup.into_any_element()
}

pub(crate) fn path_completion_popup(
    ide: &mut RustIde,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    if ide.language.path_completions.is_empty() {
        return div().into_any_element();
    }
    let mut popup = div()
        .absolute()
        .top(px(90.))
        .left(px(310.))
        .w(px(360.))
        .max_h(px(220.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(theme.panel))
        .border_1()
        .border_color(rgb(theme.accent));
    for path in ide.language.path_completions.iter().take(12) {
        let choice = path.clone();
        popup = popup.child(
            div()
                .px_2()
                .py_1()
                .text_sm()
                .child(path.clone())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.accept_path_completion(&choice, cx);
                        cx.notify();
                    }),
                ),
        );
    }
    popup.into_any_element()
}

pub(crate) fn quick_fixes_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    if ide.language.quick_fixes.is_empty() {
        return div().into_any_element();
    }
    let mut popup = div()
        .absolute()
        .top(px(ide.language.quick_fixes_anchor.1))
        .left(px(ide.language.quick_fixes_anchor.0))
        .w(px(460.))
        .max_h(px(280.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .bg(rgb(theme.panel))
        .border_1()
        .border_color(rgb(theme.question))
        .shadow_lg()
        .child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(rgb(theme.question))
                .child(ide.preferences.i18n.t("quick_fixes.title").to_owned()),
        );
    for (index, fix) in ide.language.quick_fixes.iter().enumerate() {
        let title = fix.title.clone();
        popup = popup.child(
            div()
                .px_3()
                .py_1()
                .text_sm()
                .hover(|style| style.bg(rgb(theme.background)))
                .child(title)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| ide.apply_quick_fix(index, cx)),
                ),
        );
    }
    popup.into_any_element()
}

pub(crate) fn rename_popup(ide: &mut RustIde, cx: &mut Context<RustIde>) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let Some(prompt) = ide.language.rename_prompt.clone() else {
        return div().into_any_element();
    };
    let _ = cx;
    div()
        .absolute()
        .top(px(prompt.anchor.1))
        .left(px(prompt.anchor.0))
        .w(px(320.))
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .bg(rgb(theme.panel))
        .border_1()
        .border_color(rgb(theme.accent))
        .shadow_lg()
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme.comment))
                .child(ide.preferences.i18n.t("rename.title").to_owned()),
        )
        .child(
            div()
                .px_1()
                .py_1()
                .bg(rgb(theme.background))
                .border_1()
                .border_color(rgb(0x3e4451))
                .text_sm()
                .text_color(rgb(theme.foreground))
                .child(format!("{}▏", prompt.text)),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(0x636d83))
                .child(ide.preferences.i18n.t("rename.hint").to_owned()),
        )
        .into_any_element()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HoverBlock {
    Code {
        language: String,
        code: String,
    },
    Rule,
    Heading(String),
    Paragraph(String),
    ListItem {
        indent: usize,
        marker: String,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HoverInline {
    Text(String),
    Strong(String),
    Emphasis(String),
    Code(String),
    Link { label: String, destination: String },
}

pub(crate) fn parse_hover_markdown(source: &str) -> Vec<HoverBlock> {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    let mut paragraph = Vec::new();
    let mut code_language = String::new();
    let mut code_lines = Vec::new();
    let mut in_code = false;
    for line in normalized.lines() {
        let trimmed = line.trim();
        if in_code {
            if trimmed.starts_with("```") {
                blocks.push(HoverBlock::Code {
                    language: std::mem::take(&mut code_language),
                    code: code_lines.join("\n"),
                });
                code_lines.clear();
                in_code = false;
            } else {
                code_lines.push(line.to_owned());
            }
            continue;
        }
        if trimmed.starts_with('#') && trimmed.trim_start_matches('#').starts_with(' ') {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            let heading = trimmed.trim_start_matches('#').trim();
            if !heading.is_empty() {
                blocks.push(HoverBlock::Heading(heading.to_owned()));
            }
            continue;
        }
        if trimmed.starts_with("```") {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            in_code = true;
            code_language = trimmed
                .trim_start_matches('`')
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned();
            continue;
        }
        if is_hover_separator(trimmed) {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            blocks.push(HoverBlock::Rule);
            continue;
        }
        if let Some((indent, marker, text)) = parse_hover_list_item(line) {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            blocks.push(HoverBlock::ListItem {
                indent,
                marker,
                text,
            });
            continue;
        }
        if trimmed.is_empty() {
            flush_hover_paragraph(&mut paragraph, &mut blocks);
            continue;
        }
        paragraph.push(trimmed.to_owned());
    }
    if in_code {
        blocks.push(HoverBlock::Code {
            language: code_language,
            code: code_lines.join("\n"),
        });
    }
    flush_hover_paragraph(&mut paragraph, &mut blocks);
    blocks
}

pub(crate) fn parse_hover_list_item(line: &str) -> Option<(usize, String, String)> {
    let indent = line.len() - line.trim_start().len();
    let content = line.trim_start();
    let marker_end =
        if content.starts_with("- ") || content.starts_with("* ") || content.starts_with("+ ") {
            2
        } else {
            let digits = content.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0
                && content.as_bytes().get(digits) == Some(&b'.')
                && content.as_bytes().get(digits + 1) == Some(&b' '))
            .then_some(digits + 2)?
        };
    Some((
        indent,
        content[..marker_end].trim().to_owned(),
        content[marker_end..].trim().to_owned(),
    ))
}

pub(crate) fn flush_hover_paragraph(paragraph: &mut Vec<String>, blocks: &mut Vec<HoverBlock>) {
    if !paragraph.is_empty() {
        blocks.push(HoverBlock::Paragraph(paragraph.join(" ")));
        paragraph.clear();
    }
}

pub(crate) fn is_hover_separator(line: &str) -> bool {
    line.len() >= 3
        && (line.chars().all(|character| character == '-')
            || line.chars().all(|character| character == '*')
            || line.chars().all(|character| character == '_'))
}

pub(crate) fn parse_hover_inline(text: &str) -> Vec<HoverInline> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut index = 0usize;
    while index < text.len() {
        let rest = &text[index..];
        if rest.starts_with('\\')
            && let Some(character) = rest[1..].chars().next()
        {
            plain.push(character);
            index += 1 + character.len_utf8();
            continue;
        }
        if rest.starts_with("**")
            && let Some(end) = rest[2..].find("**")
        {
            let strong = &rest[2..2 + end];
            if !strong.is_empty() {
                push_hover_plain(&mut spans, &mut plain);
                spans.push(HoverInline::Strong(strong.trim().to_owned()));
                index += 2 + end + 2;
                continue;
            }
        }
        if rest.starts_with('*')
            && let Some(marker) = rest.chars().next()
            && let Some(end) = rest[1..].find(marker)
            && end > 0
        {
            push_hover_plain(&mut spans, &mut plain);
            spans.push(HoverInline::Emphasis(rest[1..1 + end].to_owned()));
            index += 2 + end;
            continue;
        }
        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|byte| *byte == b'`').count();
            let closing = "`".repeat(ticks);
            let after = &rest[ticks..];
            if let Some(end) = after.find(&closing) {
                let code = &after[..end];
                push_hover_plain(&mut spans, &mut plain);
                if !code.is_empty() {
                    spans.push(HoverInline::Code(code.trim().to_owned()));
                }
                index += ticks + end + ticks;
                continue;
            }
        }
        if rest.starts_with('[')
            && let Some((label, destination, consumed)) = parse_hover_link(rest)
        {
            push_hover_plain(&mut spans, &mut plain);
            if !label.is_empty() {
                spans.push(HoverInline::Link {
                    label: label.to_owned(),
                    destination: destination.to_owned(),
                });
            }
            index += consumed;
            continue;
        }
        let Some(character) = rest.chars().next() else {
            break;
        };
        plain.push(character);
        index += character.len_utf8();
    }
    push_hover_plain(&mut spans, &mut plain);
    spans
}

pub(crate) fn push_hover_plain(spans: &mut Vec<HoverInline>, plain: &mut String) {
    if !plain.is_empty() {
        spans.push(HoverInline::Text(std::mem::take(plain)));
    }
}

pub(crate) fn parse_hover_link(source: &str) -> Option<(&str, &str, usize)> {
    let label_end = source.find("](")?;
    let label = &source[1..label_end];
    if label.is_empty() || label.contains('\n') {
        return None;
    }
    let url_start = label_end + 2;
    let url_end = source[url_start..].find(')')? + url_start;
    if source[url_start..url_end].trim().is_empty() {
        return None;
    }
    Some((label, source[url_start..url_end].trim(), url_end + 1))
}

pub(crate) fn split_hover_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    for character in text.chars() {
        if character == '\n' || character == '\r' {
            if in_word {
                tokens.push(std::mem::take(&mut current));
                in_word = false;
            } else {
                current.push(' ');
            }
            continue;
        }
        current.push(character);
        if character.is_whitespace() {
            if in_word {
                tokens.push(std::mem::take(&mut current));
                in_word = false;
            }
        } else {
            in_word = true;
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

pub(crate) fn hover_paragraph(paragraph: &str, theme: ide_theme::Theme) -> gpui::AnyElement {
    let mut row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .text_size(px(12.5))
        .line_height(px(18.))
        .text_color(rgb(0xabb2bf));
    for inline in parse_hover_inline(paragraph) {
        match inline {
            HoverInline::Text(text) => {
                for token in split_hover_tokens(&text) {
                    row = row.child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(rgb(0xabb2bf))
                            .child(token),
                    );
                }
            }
            HoverInline::Link { label, destination } => {
                for token in split_hover_tokens(&label) {
                    row = row.child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(rgb(theme.accent))
                            .child(token),
                    );
                }
                row = row.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(rgb(theme.comment))
                        .child(format!("({destination})")),
                );
            }
            HoverInline::Strong(text) => {
                for token in split_hover_tokens(&text) {
                    row = row.child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.foreground))
                            .child(token),
                    );
                }
            }
            HoverInline::Emphasis(text) => {
                row = row.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .italic()
                        .text_color(rgb(theme.foreground))
                        .child(text),
                );
            }
            HoverInline::Code(code) => {
                row = row.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .px(px(4.))
                        .rounded(px(3.))
                        .bg(rgb(theme.background))
                        .font_family("DejaVu Sans Mono")
                        .text_size(px(11.5))
                        .text_color(rgb(theme.foreground))
                        .child(code),
                );
            }
        }
    }
    row.into_any_element()
}

pub(crate) fn hover_code_line(
    line: &str,
    line_start: usize,
    line_end: usize,
    spans: &[SyntaxSpan],
    theme: ide_theme::Theme,
) -> impl IntoElement {
    let mut row = div()
        .flex()
        .flex_none()
        .items_center()
        .whitespace_nowrap()
        .min_h(px(18.))
        .font_family("DejaVu Sans Mono")
        .text_size(px(12.))
        .line_height(px(18.));
    if line.is_empty() {
        return row.child(div().child(" "));
    }
    let first_span = spans.partition_point(|span| span.range.end <= line_start);
    let relevant = spans[first_span..]
        .iter()
        .take_while(|span| span.range.start < line_end)
        .collect::<Vec<_>>();
    let mut boundaries = relevant
        .iter()
        .flat_map(|span| {
            [
                span.range.start.max(line_start),
                span.range.end.min(line_end),
            ]
        })
        .collect::<Vec<_>>();
    boundaries.extend([line_start, line_end]);
    boundaries.sort_unstable();
    boundaries.dedup();
    for pair in boundaries.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }
        let segment = line
            .get(start - line_start..end - line_start)
            .unwrap_or_default();
        let kind = relevant
            .iter()
            .find(|span| span.range.start <= start && span.range.end >= end)
            .map_or(TokenKind::Plain, |span| span.kind);
        let color = token_color(kind, theme);
        row = row.child(div().text_color(rgb(color)).child(segment.to_owned()));
    }
    row
}

pub(crate) fn hover_code_block(
    index: usize,
    language: &str,
    code: &str,
    theme: ide_theme::Theme,
) -> gpui::AnyElement {
    let source_language = match language.to_ascii_lowercase().as_str() {
        "toml" => SourceLanguage::Toml,
        "" | "rust" | "rs" => SourceLanguage::Rust,
        _ => SourceLanguage::PlainText,
    };
    let spans = SyntaxDocument::new(source_language, code)
        .map(|syntax| syntax.spans(code))
        .unwrap_or_default();
    let mut block = div()
        .id(("hover-code", index))
        .min_w(px(0.))
        .flex()
        .flex_col()
        .px(px(8.))
        .py(px(6.))
        .rounded(px(4.))
        .bg(rgb(theme.background))
        .overflow_x_scroll()
        .font_family("DejaVu Sans Mono")
        .text_size(px(12.))
        .line_height(px(18.));
    let mut line_start = 0usize;
    for line in code.split('\n') {
        let line_end = line_start + line.len();
        block = block.child(hover_code_line(line, line_start, line_end, &spans, theme));
        line_start = line_end + 1;
    }
    block.into_any_element()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum HoverPopupVertical {
    Above { bottom_offset: f32 },
    Below { top_offset: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HoverPopupPlacement {
    pub(crate) left: f32,
    pub(crate) vertical: HoverPopupVertical,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct HoverPopupGeometry {
    pub(crate) line: usize,
    pub(crate) line_height: f32,
    pub(crate) scroll_y: f32,
    pub(crate) editor_width: f32,
    pub(crate) editor_height: f32,
    pub(crate) local_mouse_x: f32,
    pub(crate) popup_width: f32,
    pub(crate) popup_height: f32,
}

pub(crate) fn hover_popup_placement(geometry: HoverPopupGeometry) -> HoverPopupPlacement {
    let token_top =
        EDITOR_CONTENT_TOP_INSET + geometry.line as f32 * geometry.line_height + geometry.scroll_y;
    let token_bottom = token_top + geometry.line_height;
    let left = geometry.local_mouse_x.clamp(
        HOVER_EDGE_MARGIN,
        (geometry.editor_width - geometry.popup_width - HOVER_EDGE_MARGIN).max(HOVER_EDGE_MARGIN),
    );
    let space_above = token_top - HOVER_GAP;
    let vertical = if space_above >= geometry.popup_height {
        HoverPopupVertical::Above {
            bottom_offset: geometry.editor_height - space_above,
        }
    } else {
        HoverPopupVertical::Below {
            top_offset: token_bottom + HOVER_GAP,
        }
    };
    HoverPopupPlacement { left, vertical }
}

pub(crate) fn hover_popup_estimated_height(blocks: &[HoverBlock]) -> f32 {
    const PADDING: f32 = 20.0;
    const BLOCK_GAP: f32 = 4.0;
    const LINE_HEIGHT: f32 = 18.0;
    const CODE_PADDING: f32 = 12.0;
    const RULE_HEIGHT: f32 = 13.0;
    const PARAGRAPH_CHARS_PER_LINE: usize = 78;
    let mut height = PADDING;
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            height += BLOCK_GAP;
        }
        height += match block {
            HoverBlock::Rule => RULE_HEIGHT,
            HoverBlock::Heading(heading) => {
                let lines = heading
                    .chars()
                    .count()
                    .div_ceil(PARAGRAPH_CHARS_PER_LINE)
                    .max(1);
                lines as f32 * LINE_HEIGHT + 4.0
            }
            HoverBlock::Paragraph(paragraph) => {
                let lines = paragraph
                    .chars()
                    .count()
                    .div_ceil(PARAGRAPH_CHARS_PER_LINE)
                    .max(1);
                lines as f32 * LINE_HEIGHT
            }
            HoverBlock::ListItem { text, .. } => {
                let lines = text
                    .chars()
                    .count()
                    .div_ceil(PARAGRAPH_CHARS_PER_LINE)
                    .max(1);
                lines as f32 * LINE_HEIGHT
            }
            HoverBlock::Code { code, .. } => {
                let lines = code.lines().count().max(1);
                lines as f32 * LINE_HEIGHT + CODE_PADDING
            }
        };
    }
    height.min(HOVER_POPUP_MAX_HEIGHT)
}

pub(crate) fn hover_popup(
    ide: &RustIde,
    window: &Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    if ide.language.hover_text.is_none() {
        return div().into_any_element();
    }
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let blocks = &ide.language.hover_blocks;
    let popup_height = hover_popup_estimated_height(blocks);
    let anchor = ide.language.hover_anchor.unwrap_or_else(|| {
        let line = ide.active_document().map_or(0, |tab| {
            let rope = tab.buffer.text();
            rope.char_to_line(tab.buffer.cursor().min(rope.len_chars()))
        });
        HoverAnchor {
            line,
            local_x: HOVER_EDGE_MARGIN,
        }
    });
    let viewport = window.viewport_size();
    let editor_width = f32::from(viewport.width) - editor_left_inset(ide.ui.sidebar_open);
    let editor_height = f32::from(viewport.height)
        - MENU_BAR_HEIGHT
        - TOP_BAR_HEIGHT
        - bottom_panel_height(ide)
        - if ide.ui.status_bar_open {
            STATUS_BAR_HEIGHT
        } else {
            0.0
        };
    let popup_width = HOVER_POPUP_WIDTH.min((editor_width - HOVER_EDGE_MARGIN * 2.0).max(180.0));
    let line_height = (ide.preferences.font_size * 1.7).round();
    let scroll_y = f32::from(ide.editor.editor_scroll.0.borrow().base_handle.offset().y);
    let placement = hover_popup_placement(HoverPopupGeometry {
        line: anchor.line,
        line_height,
        scroll_y,
        editor_width,
        editor_height,
        local_mouse_x: anchor.local_x,
        popup_width,
        popup_height,
    });
    let mut popup = div()
        .id("hover-popup-content")
        .absolute()
        .left(px(placement.left));
    popup = match placement.vertical {
        HoverPopupVertical::Above { bottom_offset } => popup.bottom(px(bottom_offset)),
        HoverPopupVertical::Below { top_offset } => popup.top(px(top_offset)),
    };
    popup = popup
        .min_w(px(180.))
        .max_w(px(popup_width))
        .max_h(px(HOVER_POPUP_MAX_HEIGHT))
        .overflow_y_scroll()
        .overflow_x_hidden()
        .p(px(10.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .bg(rgb(theme.panel))
        .border_1()
        .border_color(rgb(theme.comment))
        .rounded(px(6.))
        .shadow_lg()
        .on_mouse_move(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .text_size(px(12.5))
        .text_color(rgb(theme.foreground));
    for (index, block) in blocks.iter().enumerate() {
        match block {
            HoverBlock::Rule => {
                popup = popup.child(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .my(px(6.))
                        .bg(rgb(theme.comment)),
                );
            }
            HoverBlock::Heading(heading) => {
                popup = popup.child(
                    div()
                        .flex_none()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme.foreground))
                        .child(heading.clone()),
                );
            }
            HoverBlock::Paragraph(paragraph) => {
                popup = popup.child(hover_paragraph(paragraph, theme));
            }
            HoverBlock::ListItem {
                indent,
                marker,
                text,
            } => {
                popup = popup.child(
                    div()
                        .ml(px((*indent as f32).min(48.0)))
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme.accent))
                                .child(marker.clone()),
                        )
                        .child(hover_paragraph(text, theme)),
                );
            }
            HoverBlock::Code { language, code } => {
                popup = popup.child(hover_code_block(index, language, code, theme));
            }
        }
    }
    popup.into_any_element()
}
