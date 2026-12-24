use super::*;

pub(crate) fn editor_area(
    ide: &mut RustIde,
    window: &mut Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let mut area = div()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(theme.background))
        .track_focus(&ide.focus_handle)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|ide, _, window, cx| window.focus(&ide.focus_handle, cx)),
        )
        .on_key_down(cx.listener(|ide, event, window, cx| ide.handle_key(event, window, cx)));
    if ide.editor.split_view {
        let left_tab = if ide.editor.split_active {
            ide.editor.split_tab
        } else {
            ide.editor.active
        };
        let right_tab = if ide.editor.split_active {
            ide.editor.active
        } else {
            ide.editor.split_tab
        };
        let left_scroll = ide.editor.editor_scroll.clone();
        let right_scroll = ide.editor.split_scroll.clone();
        let left = editor_pane(
            ide,
            window,
            left_tab,
            left_scroll,
            false,
            !ide.editor.split_active,
            cx,
        );
        let right = editor_pane(
            ide,
            window,
            right_tab,
            right_scroll,
            true,
            ide.editor.split_active,
            cx,
        );
        area = area.child(
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .overflow_hidden()
                .child(left)
                .child(div().w(px(1.)).h_full().bg(rgb(0x181a1f)))
                .child(right),
        );
    } else {
        let tab = ide.editor.active;
        let scroll = ide.editor.editor_scroll.clone();
        area = area.child(editor_pane(ide, window, tab, scroll, false, true, cx));
    }
    area.child(hover_popup(ide, window, cx))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn editor_pane(
    ide: &mut RustIde,
    window: &mut Window,
    tab_index: Option<usize>,
    scroll: UniformListScrollHandle,
    pane_right: bool,
    focused: bool,
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement {
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let viewport_width = f32::from(window.viewport_size().width);
    let editor_inset = editor_left_inset(ide.ui.sidebar_open);
    let split_pane_offset = if ide.editor.split_view && pane_right {
        ((viewport_width - editor_inset - 1.0).max(0.0) / 2.0) + 1.0
    } else {
        0.0
    };
    // One pane border plus fold, breakpoint, git and line-number gutters.
    let code_text_origin_x = editor_inset + split_pane_offset + 71.0;
    let mut area = div()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(theme.background))
        .border_1()
        .border_color(if focused && ide.editor.split_view {
            rgb(theme.accent)
        } else {
            rgb(theme.background)
        })
        .track_focus(&ide.focus_handle)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ide, _, window, cx| {
                window.focus(&ide.focus_handle, cx);
                ide.terminal.focused = false;
                if ide.editor.split_view {
                    ide.focus_pane(pane_right, cx);
                }
            }),
        )
        .on_key_down(cx.listener(|ide, event, window, cx| ide.handle_key(event, window, cx)));
    let tab_bar = div()
        .h(px(1.))
        .flex()
        .overflow_hidden()
        .bg(rgb(theme.panel))
        .border_b_1()
        .border_color(rgb(0x181a1f));
    area = area.child(tab_bar);
    let active_binary = tab_index
        .and_then(|index| ide.workspace.tabs.get(index))
        .filter(|tab| tab.binary)
        .map(|tab| {
            (
                ide.preferences
                    .i18n
                    .t("binary.preview_unavailable")
                    .to_owned(),
                tab.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            )
        });
    if let Some((message, file_name)) = active_binary {
        area = area.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(rgb(0x7f8793))
                .child(div().text_size(px(14.)).child(message))
                .child(div().text_xs().text_color(rgb(0x636d83)).child(file_name)),
        );
    } else if tab_index.is_some_and(|index| ide.workspace.tabs.get(index).is_some()) {
        let (fold_ranges, folded_lines, hidden, total_lines) = {
            let tab = tab_index
                .and_then(|index| ide.workspace.tabs.get_mut(index))
                .expect("pane document checked above");
            tab.ensure_fold_ranges();
            let total_lines = tab.buffer.line_count();
            let fold_ranges = tab.fold_ranges.clone();
            let folded_lines = tab.folded_lines.clone();
            let hidden = hidden_line_ranges(&fold_ranges, &folded_lines);
            (fold_ranges, folded_lines, hidden, total_lines)
        };
        let visible_count = visible_line_count(total_lines, &hidden).max(1);
        let list_hidden = hidden.clone();
        let list_fold_ranges = fold_ranges.clone();
        let list_folded = folded_lines.clone();
        let list_id = if pane_right {
            "editor-scroll-right"
        } else {
            "editor-scroll-left"
        };
        let editor = uniform_list(
            list_id,
            visible_count,
            cx.processor(move |ide, range: Range<usize>, window, cx| {
                let Some(tab_index) = tab_index else {
                    return Vec::new();
                };
                let start_visible = range.start;
                let end_visible = range.end.saturating_sub(1).max(start_visible);
                let start_actual = visible_to_actual_line(start_visible, &list_hidden);
                let end_actual = visible_to_actual_line(end_visible, &list_hidden);
                if let Some(tab) = ide.workspace.tabs.get(tab_index) {
                    let last_line = tab.buffer.line_count().saturating_sub(1);
                    let start_line = start_actual.min(last_line) as u32;
                    let end_line = end_actual.min(last_line) as u32;
                    let end_character = tab
                        .buffer
                        .line(end_line as usize)
                        .map_or(0, |line| line.encode_utf16().count())
                        as u32;
                    ide.request_inlay_hints(
                        tab.path.clone(),
                        ide_lsp::Position::new(start_line, 0),
                        ide_lsp::Position::new(end_line, end_character),
                        cx,
                    );
                }
                let Some(tab) = ide.workspace.tabs.get(tab_index) else {
                    return Vec::new();
                };
                let active_path = tab.path.clone();
                let gutter_marks = ide
                    .git
                    .gutter
                    .get(&active_path)
                    .cloned()
                    .unwrap_or_default();
                let breakpoints = ide
                    .debugger
                    .breakpoints
                    .get(&active_path)
                    .cloned()
                    .unwrap_or_default();
                let execution_line = ide
                    .debugger
                    .execution_location
                    .as_ref()
                    .filter(|(path, _)| path == &active_path)
                    .map(|(_, line)| *line);
                let rope = tab.buffer.text();
                let mut diagnostics = if tab.safe_mode() {
                    Vec::new()
                } else {
                    ide.language
                        .lsp_diagnostics
                        .iter()
                        .filter(|(path, _)| path == &tab.path)
                        .flat_map(|(_, diagnostics)| {
                            diagnostics.iter().map(|diagnostic| {
                                let color = match diagnostic.severity {
                                    Some(severity)
                                        if severity == ide_lsp::DiagnosticSeverity::ERROR =>
                                    {
                                        0xe06c75
                                    }
                                    Some(severity)
                                        if severity == ide_lsp::DiagnosticSeverity::WARNING =>
                                    {
                                        0xe5c07b
                                    }
                                    _ => 0x61afef,
                                };
                                (
                                    diagnostic.range.start.line as usize,
                                    localized_diagnostic(&ide.preferences.i18n, diagnostic),
                                    color,
                                )
                            })
                        })
                        .collect::<Vec<_>>()
                };
                if !tab.safe_mode()
                    && tab
                        .path
                        .extension()
                        .is_some_and(|extension| extension == "toml")
                {
                    let text = tab.buffer.to_string();
                    diagnostics.extend(ide_editor::validate_toml(&text).into_iter().map(|error| {
                        let start = byte_offset_position(&text, error.range.start);
                        (start.line as usize, error.message, 0xe06c75)
                    }));
                }
                let mut hints = if ide.preferences.inlay_hints_enabled && !tab.safe_mode() {
                    ide.language
                        .inlay_hints
                        .iter()
                        .filter(|(path, _)| path == &tab.path)
                        .flat_map(|(_, hints)| {
                            hints.iter().map(|hint| {
                                let character = lsp_position_to_char(rope, hint.position);
                                let byte = rope.char_to_byte(character.min(rope.len_chars()));
                                (
                                    hint.position.line as usize,
                                    byte,
                                    ide_lsp::inlay_hint_text(hint),
                                    0x7f8793,
                                )
                            })
                        })
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                if !tab.safe_mode()
                    && let Some((path, line, blame)) = &ide.git.line_blame
                    && path == &tab.path
                    && ide.language.completions.is_empty()
                {
                    let target_line = (*line).min(tab.buffer.line_count().saturating_sub(1));
                    let line_start = rope.line_to_byte(target_line);
                    let line_end = line_start
                        + tab
                            .buffer
                            .line(target_line)
                            .map_or(0, |text| text.trim_end_matches(['\r', '\n']).len());
                    hints.push((*line, line_end, blame.clone(), 0x5c6370));
                }
                for dependency in ide
                    .build
                    .dependencies
                    .iter()
                    .filter(|dependency| !tab.safe_mode() && dependency.path == tab.path)
                {
                    let color = if dependency_is_current(&dependency.required, &dependency.latest) {
                        0x98c379
                    } else {
                        0xe5c07b
                    };
                    let target_line = dependency
                        .line
                        .min(tab.buffer.line_count().saturating_sub(1));
                    let line_start = rope.line_to_byte(target_line);
                    let line_end = line_start
                        + tab
                            .buffer
                            .line(target_line)
                            .map_or(0, |text| text.trim_end_matches(['\r', '\n']).len());
                    hints.push((
                        dependency.line,
                        line_end,
                        format!("{} → {}", dependency.name, dependency.latest),
                        color,
                    ));
                }
                let theme = ide_theme::from_name(&ide.preferences.theme);
                let mut annotation_hasher = DefaultHasher::new();
                diagnostics.len().hash(&mut annotation_hasher);
                for (line, message, color) in &diagnostics {
                    line.hash(&mut annotation_hasher);
                    message.hash(&mut annotation_hasher);
                    color.hash(&mut annotation_hasher);
                }
                hints.len().hash(&mut annotation_hasher);
                for (line, byte, hint, color) in &hints {
                    line.hash(&mut annotation_hasher);
                    byte.hash(&mut annotation_hasher);
                    hint.hash(&mut annotation_hasher);
                    color.hash(&mut annotation_hasher);
                }
                let spans = ide
                    .workspace
                    .tabs
                    .get_mut(tab_index)
                    .map(|tab| tab.highlight_spans(start_actual..end_actual.saturating_add(1)))
                    .unwrap_or_default();
                let Some(tab) = ide.workspace.tabs.get(tab_index) else {
                    return Vec::new();
                };
                let rope = tab.buffer.text();
                let font_size = ide.preferences.font_size;
                let line_height = (font_size * 1.7).round();
                let len_chars = rope.len_chars();
                let selection_chars = tab.buffer.selections();
                let selections = selection_chars
                    .iter()
                    .map(|range| {
                        rope.char_to_byte(range.start.min(len_chars))
                            ..rope.char_to_byte(range.end.min(len_chars))
                    })
                    .collect::<Vec<_>>();
                let cursor_bytes = tab
                    .buffer
                    .cursor_positions()
                    .into_iter()
                    .map(|position| rope.char_to_byte(position.min(len_chars)))
                    .collect::<Vec<_>>();
                ide.editor.line_cache.borrow_mut().prepare(LineCacheKey {
                    path: active_path.clone(),
                    revision: tab.revision,
                    syntax_version: tab.syntax_version,
                    semantic_revision: tab.semantic_revision,
                    font_size_bits: font_size.to_bits(),
                    selections: selection_chars
                        .iter()
                        .map(|range| (range.start, range.end))
                        .collect(),
                    theme: theme_fingerprint(&theme),
                    annotations: annotation_hasher.finish(),
                });
                let font_family = ide.preferences.font_family.clone();
                let font = gpui::font(font_family.clone());
                let char_advance = {
                    let font_id = window.text_system().resolve_font(&font);
                    window
                        .text_system()
                        .ch_advance(font_id, px(font_size))
                        .unwrap_or_else(|_| px(font_size * 0.602))
                };
                let mut rows = Vec::with_capacity(range.len());
                for visible_index in range {
                    let line_index = visible_to_actual_line(visible_index, &list_hidden);
                    let line_index = line_index.min(tab.buffer.line_count().saturating_sub(1));
                    let cached = ide.editor.line_cache.borrow().get(line_index);
                    let prepared = if let Some(prepared) = cached {
                        prepared
                    } else {
                        let line = tab.buffer.line(line_index).unwrap_or_default();
                        let visible = line.trim_end_matches(['\r', '\n']);
                        let byte_start = rope.line_to_byte(line_index);
                        let line_end = byte_start + visible.len();
                        let prepared = build_prepared_line(
                            line_index,
                            visible,
                            byte_start,
                            line_end,
                            &spans,
                            &selections,
                            &diagnostics,
                            &hints,
                            theme,
                            &font,
                        );
                        ide.editor
                            .line_cache
                            .borrow_mut()
                            .insert(line_index, prepared.clone());
                        prepared
                    };
                    let mut cursor_columns = cursor_bytes
                        .iter()
                        .filter(|&&cursor_byte| {
                            prepared.line_start <= cursor_byte && cursor_byte <= prepared.line_end
                        })
                        .map(|&cursor_byte| {
                            let code_chars = rope
                                .byte_to_char(cursor_byte)
                                .saturating_sub(rope.byte_to_char(prepared.line_start));
                            let hint_chars = hints
                                .iter()
                                .filter(|(hint_line, byte, ..)| {
                                    *hint_line == line_index
                                        && *byte >= prepared.line_start
                                        && *byte < cursor_byte
                                })
                                .map(|(_, _, hint, _)| hint.chars().count())
                                .sum::<usize>();
                            code_chars + hint_chars
                        })
                        .collect::<Vec<_>>();
                    cursor_columns.sort_unstable();
                    cursor_columns.dedup();
                    let is_cursor_line = !cursor_columns.is_empty();
                    let mut content = div()
                        .relative()
                        .flex()
                        .flex_1()
                        .min_w(px(0.))
                        .whitespace_nowrap()
                        .font_family(font_family.clone())
                        .text_size(px(font_size))
                        .line_height(px(line_height))
                        .child(
                            StyledText::new(prepared.text.clone()).with_runs(prepared.runs.clone()),
                        );
                    for column in cursor_columns {
                        content = content.child(
                            div()
                                .absolute()
                                .left(char_advance * column)
                                .top(px(0.))
                                .text_color(rgb(0xd7dae0))
                                .child("▏"),
                        );
                    }
                    let fold = fold_range_for_line(&list_fold_ranges, line_index);
                    let breakpoint = breakpoints.get(&(line_index as u32 + 1));
                    let breakpoint_color = match breakpoint {
                        Some(breakpoint) if !breakpoint.enabled => 0x5c6370,
                        Some(breakpoint) if breakpoint.verified == Some(false) => 0xe06c75,
                        Some(breakpoint) if !breakpoint.log_message.trim().is_empty() => 0x61afef,
                        Some(breakpoint) if !breakpoint.condition.trim().is_empty() => 0xe5c07b,
                        Some(_) => 0xe06c75,
                        None => 0x636d83,
                    };
                    let breakpoint_symbol = match breakpoint {
                        Some(breakpoint) if !breakpoint.enabled => "○",
                        Some(breakpoint) if breakpoint.verified == Some(false) => "×",
                        Some(breakpoint) if !breakpoint.log_message.trim().is_empty() => "◆",
                        Some(_) => "●",
                        None => " ",
                    };
                    let fold_symbol = if fold.is_some() {
                        if list_folded.contains(&line_index) {
                            "▸"
                        } else {
                            "▾"
                        }
                    } else {
                        " "
                    };
                    let line_pointer = EditorLinePointer {
                        code_text_origin_x,
                        char_advance: f32::from(char_advance).max(1.0),
                        line_char_count: prepared.source_text.chars().count(),
                        line_text: prepared.source_text.clone(),
                    };
                    let mouse_pointer = line_pointer.clone();
                    let row = div()
                        .id(line_index)
                        .h(px(line_height))
                        .min_h(px(line_height))
                        .flex()
                        .items_center()
                        .font_family("DejaVu Sans Mono")
                        .text_size(px(font_size))
                        .line_height(px(line_height))
                        .bg(if execution_line == Some(line_index + 1) {
                            rgb(0x4b3b20)
                        } else if is_cursor_line {
                            rgb(0x2c313c)
                        } else {
                            rgb(0x282c34)
                        })
                        .hover(|style| style.bg(rgb(0x2c313a)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ide, event, _, cx| {
                                ide.click_line(tab_index, line_index, event, &line_pointer, cx)
                            }),
                        )
                        .on_mouse_move(cx.listener(move |ide, event, _, cx| {
                            if ide.drag_line(tab_index, line_index, event, &mouse_pointer, cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(RustIde::end_selection))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(RustIde::end_selection))
                        .child(
                            div()
                                .w(px(14.))
                                .text_center()
                                .cursor_pointer()
                                .text_color(if fold.is_some() {
                                    rgb(0x7f8793)
                                } else {
                                    rgb(0x282c34)
                                })
                                .child(fold_symbol)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |ide, _, _, cx| {
                                        if ide.editor.split_view {
                                            ide.focus_pane(pane_right, cx);
                                        }
                                        ide.toggle_fold(tab_index, line_index, cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .w(px(18.))
                                .text_center()
                                .text_color(rgb(breakpoint_color))
                                .child(breakpoint_symbol)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener({
                                        let path = active_path.clone();
                                        move |ide, _, _, cx| {
                                            ide.toggle_breakpoint(path.clone(), line_index, cx);
                                            cx.stop_propagation();
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div().w(px(3.)).h(px(line_height)).bg(gutter_marks
                                .iter()
                                .find(|(line, _)| *line == line_index + 1)
                                .map_or(rgb(0x282c34), |(_, mark)| match mark {
                                    ide_git::GutterMark::Added => rgb(0x98c379),
                                    ide_git::GutterMark::Modified => rgb(0x61afef),
                                    ide_git::GutterMark::Deleted => rgb(0xe06c75),
                                })),
                        )
                        .child(
                            div()
                                .w(px(35.))
                                .pr_3()
                                .text_right()
                                .text_color(rgb(0x636d83))
                                .child((line_index + 1).to_string()),
                        )
                        .child(content);
                    rows.push(row);
                }
                rows
            }),
        )
        .track_scroll(&scroll)
        .flex_1()
        .min_w(px(0.));
        let mut content_row = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .overflow_hidden()
            .child(editor);
        if ide.preferences.minimap_open && focused {
            content_row = content_row.child(minimap(
                ide,
                window,
                tab_index.expect("pane document checked above"),
                &scroll,
                pane_right,
                &hidden,
                cx,
            ));
        }
        area = area.child(content_row);
    } else {
        area = area.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0x7f8793))
                .child(ide.preferences.i18n.t("editor.open_hint").to_owned()),
        );
    }
    area = area.child(hover_popup(ide, window, cx));
    area.into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn minimap(
    ide: &RustIde,
    window: &Window,
    tab_index: usize,
    scroll: &UniformListScrollHandle,
    pane_right: bool,
    hidden: &[Range<usize>],
    cx: &mut Context<RustIde>,
) -> gpui::AnyElement {
    let Some(tab) = ide.workspace.tabs.get(tab_index) else {
        return div().into_any_element();
    };
    let total_lines = tab.buffer.line_count().max(1);
    let viewport = window.viewport_size();
    let editor_height = (f32::from(viewport.height)
        - MENU_BAR_HEIGHT
        - TOP_BAR_HEIGHT
        - EDITOR_TAB_STRIP_HEIGHT
        - bottom_panel_height(ide)
        - if ide.ui.status_bar_open {
            STATUS_BAR_HEIGHT
        } else {
            0.0
        })
    .max(80.0);
    let max_rows = ((editor_height / 2.0).floor() as usize).clamp(1, 320);
    let row_count = total_lines.min(max_rows).max(1);
    let line_height = (ide.preferences.font_size * 1.7).round();
    let scroll_y = f32::from(scroll.0.borrow().base_handle.offset().y);
    let top_visible_index = ((-scroll_y) / line_height).max(0.0).floor() as usize;
    let visible_line_count = ((editor_height / line_height).ceil() as usize).max(1);
    let visible_total = if hidden.is_empty() {
        total_lines
    } else {
        visible_line_count_of(total_lines, hidden).max(1)
    };
    let top_visible = top_visible_index.min(visible_total.saturating_sub(1));
    let bottom_visible = (top_visible + visible_line_count).min(visible_total.saturating_sub(1));
    let top_actual = visible_to_actual_line(top_visible, hidden).min(total_lines - 1);
    let bottom_actual = visible_to_actual_line(bottom_visible, hidden).min(total_lines - 1);
    let viewport_top =
        (top_actual as f32 / total_lines as f32 * editor_height).clamp(0.0, editor_height);
    let viewport_height = ((bottom_actual.saturating_sub(top_actual) + 1) as f32
        / total_lines as f32)
        * editor_height;
    let viewport_height = minimap_viewport_height(editor_height, viewport_top, viewport_height);
    let theme = ide_theme::from_name(&ide.preferences.theme);
    let theme_key = theme_fingerprint(&theme);
    let cached = tab
        .minimap_cache
        .borrow()
        .as_ref()
        .filter(|cache| {
            cache.revision == tab.revision
                && cache.row_count == row_count
                && cache.theme == theme_key
        })
        .cloned();
    let (samples, max_chars) = if let Some(cache) = cached {
        (cache.samples, cache.max_chars)
    } else {
        let mut samples = Vec::with_capacity(row_count);
        let mut max_chars = 1usize;
        for row in 0..row_count {
            let line_index = if row_count >= total_lines {
                row
            } else {
                row * total_lines / row_count
            };
            let line = tab.buffer.line(line_index).unwrap_or_default();
            let content = line.trim_end_matches(['\r', '\n']);
            let trimmed = content.trim_start();
            let indent = content
                .chars()
                .count()
                .saturating_sub(trimmed.chars().count());
            let visible_chars = trimmed.chars().count();
            max_chars = max_chars.max(visible_chars);
            let color = if trimmed.starts_with("//") {
                theme.comment
            } else if trimmed.starts_with("fn ")
                || trimmed.starts_with("pub fn ")
                || trimmed.starts_with("impl ")
                || trimmed.starts_with("struct ")
                || trimmed.starts_with("enum ")
                || trimmed.starts_with("trait ")
            {
                theme.function
            } else if trimmed.starts_with("use ") || trimmed.starts_with("mod ") {
                theme.keyword
            } else {
                theme.foreground
            };
            samples.push(MinimapSample {
                line: line_index,
                indent,
                visible_chars,
                color,
            });
        }
        *tab.minimap_cache.borrow_mut() = Some(MinimapCache {
            revision: tab.revision,
            row_count,
            theme: theme_key,
            max_chars,
            samples: samples.clone(),
        });
        (samples, max_chars)
    };
    let max_chars = max_chars.clamp(1, 120) as f32;
    let mut panel = div()
        .id("editor-minimap")
        .relative()
        .w(px(84.))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(rgb(theme.panel))
        .border_l_1()
        .border_color(rgb(theme.background));
    for sample in samples {
        let indent_px = (sample.indent as f32 * 1.0).min(28.0);
        let width =
            ((sample.visible_chars as f32 / max_chars) * (78.0 - indent_px)).clamp(2.0, 78.0);
        let map_line = sample.line;
        panel = panel.child(
            div()
                .w_full()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ide, _, _, cx| {
                        ide.minimap_navigate_in(tab_index, pane_right, map_line, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_move(cx.listener(move |ide, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() {
                        ide.minimap_navigate_in(tab_index, pane_right, map_line, cx);
                    }
                }))
                .child(
                    div()
                        .ml(px(2.0 + indent_px))
                        .w(px(width))
                        .h(px(2.))
                        .bg(rgb(sample.color)),
                ),
        );
    }
    panel = panel.child(
        div()
            .absolute()
            .left(px(0.))
            .top(px(viewport_top))
            .w_full()
            .h(px(viewport_height))
            .bg(rgba(0x61afef22))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(0x61afef)),
    );
    panel.into_any_element()
}

pub(crate) fn visible_line_count_of(total_lines: usize, hidden: &[Range<usize>]) -> usize {
    visible_line_count(total_lines, hidden)
}

pub(crate) fn theme_fingerprint(theme: &ide_theme::Theme) -> u64 {
    let mut hasher = DefaultHasher::new();
    theme.background.hash(&mut hasher);
    theme.foreground.hash(&mut hasher);
    theme.panel.hash(&mut hasher);
    theme.accent.hash(&mut hasher);
    theme.keyword.hash(&mut hasher);
    theme.type_color.hash(&mut hasher);
    theme.function.hash(&mut hasher);
    theme.string.hash(&mut hasher);
    theme.number.hash(&mut hasher);
    theme.comment.hash(&mut hasher);
    theme.doc_comment.hash(&mut hasher);
    theme.todo.hash(&mut hasher);
    theme.fixme.hash(&mut hasher);
    theme.question.hash(&mut hasher);
    theme.emphasis.hash(&mut hasher);
    theme.variable.hash(&mut hasher);
    theme.parameter.hash(&mut hasher);
    theme.property.hash(&mut hasher);
    theme.macro_color.hash(&mut hasher);
    theme.module.hash(&mut hasher);
    theme.lifetime.hash(&mut hasher);
    theme.attribute.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn push_text_run(
    runs: &mut Vec<TextRun>,
    text: &str,
    color: u32,
    background: Option<u32>,
    font: &Font,
) {
    if text.is_empty() {
        return;
    }
    let color: gpui::Hsla = rgb(color).into();
    let background: Option<gpui::Hsla> = background.map(|background| rgb(background).into());
    if let Some(last) = runs.last_mut()
        && last.color == color
        && last.background_color == background
    {
        last.len += text.len();
        return;
    }
    runs.push(TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: background,
        underline: None,
        strikethrough: None,
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_prepared_line(
    line_index: usize,
    line: &str,
    line_start: usize,
    line_end: usize,
    spans: &[SyntaxSpan],
    selections: &[Range<usize>],
    diagnostics: &[(usize, String, u32)],
    hints: &[(usize, usize, String, u32)],
    theme: ide_theme::Theme,
    font: &Font,
) -> CachedLine {
    let line_hints = hints
        .iter()
        .filter(|(hint_line, _, _, _)| *hint_line == line_index)
        .map(|(_, byte, hint, color)| (*byte, hint.as_str(), *color))
        .collect::<Vec<_>>();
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
    for selection in selections {
        boundaries.push(selection.start.clamp(line_start, line_end));
        boundaries.push(selection.end.clamp(line_start, line_end));
    }
    for (byte, _, _) in &line_hints {
        if *byte >= line_start && *byte < line_end {
            boundaries.push(*byte);
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut text = String::with_capacity(line.len() + 32);
    let mut runs = Vec::new();
    for pair in boundaries.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }
        for (hint_byte, hint, color) in &line_hints {
            if *hint_byte == start && *hint_byte >= line_start && *hint_byte < line_end {
                text.push_str(hint);
                push_text_run(&mut runs, hint, *color, None, font);
            }
        }
        let left = start.saturating_sub(line_start);
        let right = end.saturating_sub(line_start);
        let segment = line.get(left..right).unwrap_or("");
        if segment.is_empty() {
            continue;
        }
        let (kind, modifiers) = relevant
            .iter()
            .find(|span| span.range.start <= start && span.range.end >= end)
            .map_or((TokenKind::Plain, SemanticModifiers::empty()), |span| {
                (span.kind, span.modifiers)
            });
        let color = token_color(kind, theme);
        let selected = selections
            .iter()
            .any(|selection| start < selection.end && end > selection.start);
        text.push_str(segment);
        let token_font = styled_font(font, modifiers);
        push_text_run(
            &mut runs,
            segment,
            color,
            selected.then_some(0x3e4451),
            &token_font,
        );
    }
    for (diagnostic_line, message, color) in diagnostics {
        if *diagnostic_line == line_index {
            // Inline annotations must stay on one visual line; rust-analyzer
            // messages can contain line breaks that would overflow the row.
            let single_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
            let annotation = format!("  // {single_line}");
            text.push_str(&annotation);
            push_text_run(&mut runs, &annotation, *color, None, font);
        }
    }
    for (hint_byte, hint, color) in &line_hints {
        if *hint_byte >= line_end {
            let margin = if *color == 0x5c6370 { "     " } else { " " };
            let annotation = format!("{margin}{hint}");
            text.push_str(&annotation);
            push_text_run(&mut runs, &annotation, *color, None, font);
        }
    }
    CachedLine {
        text: SharedString::from(text),
        source_text: SharedString::from(line),
        runs,
        line_start,
        line_end,
    }
}

pub(crate) fn token_color(kind: TokenKind, theme: ide_theme::Theme) -> u32 {
    match kind {
        TokenKind::Keyword => theme.keyword,
        TokenKind::Type => theme.type_color,
        TokenKind::Function => theme.function,
        TokenKind::String => theme.string,
        TokenKind::Number => theme.number,
        TokenKind::Comment => theme.comment,
        TokenKind::DocComment => theme.doc_comment,
        TokenKind::Todo => theme.todo,
        TokenKind::Fixme => theme.fixme,
        TokenKind::Question => theme.question,
        TokenKind::Emphasis => theme.emphasis,
        TokenKind::Plain => theme.foreground,
        TokenKind::Variable => theme.variable,
        TokenKind::Parameter => theme.parameter,
        TokenKind::Property => theme.property,
        TokenKind::Macro => theme.macro_color,
        TokenKind::Module => theme.module,
        TokenKind::Method => theme.function,
        TokenKind::Lifetime => theme.lifetime,
        TokenKind::Attribute => theme.attribute,
    }
}

/// Applies semantic modifiers (async, unsafe, mutable, public) to the token
/// font so they stay visible without changing the token role color.
pub(crate) fn styled_font(font: &Font, modifiers: SemanticModifiers) -> Font {
    let mut styled = font.clone();
    if modifiers.contains(SemanticModifiers::ASYNC)
        || modifiers.contains(SemanticModifiers::MUTABLE)
    {
        styled.style = FontStyle::Italic;
    }
    if modifiers.contains(SemanticModifiers::UNSAFE) {
        styled.weight = FontWeight::BOLD;
    } else if modifiers.contains(SemanticModifiers::PUBLIC) {
        styled.weight = FontWeight::MEDIUM;
    }
    styled
}

impl RustIde {
    pub(crate) fn minimap_navigate_in(
        &mut self,
        tab_index: usize,
        pane_right: bool,
        line: usize,
        cx: &mut Context<Self>,
    ) {
        if self.editor.split_view {
            self.focus_pane(pane_right, cx);
        }
        let visible_index = {
            let Some(tab) = self.workspace.tabs.get_mut(tab_index) else {
                return;
            };
            tab.ensure_fold_ranges();
            let line_count = tab.buffer.line_count();
            if line_count == 0 {
                return;
            }
            let target = line.min(line_count - 1);
            let hidden = hidden_line_ranges(&tab.fold_ranges, &tab.folded_lines);
            let visible_index = actual_to_visible_line(target, &hidden);
            let actual_target = visible_to_actual_line(visible_index, &hidden).min(line_count - 1);
            let position = tab.buffer.text().line_to_char(actual_target);
            tab.buffer.move_cursor(position, false);
            visible_index
        };
        let scroll = if pane_right {
            &self.editor.split_scroll
        } else {
            &self.editor.editor_scroll
        };
        scroll.scroll_to_item_strict(visible_index, ScrollStrategy::Top);
        cx.notify();
    }
}

/// Height of the minimap viewport thumb, clamped to the minimap area.
///
/// `viewport_top` can reach `editor_height` near the end of a long file, so the
/// upper bound is clamped separately: `f32::clamp` panics when `min > max`.
fn minimap_viewport_height(editor_height: f32, viewport_top: f32, raw_height: f32) -> f32 {
    raw_height
        .clamp(10.0, (editor_height - viewport_top.max(0.0)).max(10.0))
        .max(10.0)
}

#[cfg(test)]
mod tests {
    use super::minimap_viewport_height;

    #[test]
    fn minimap_viewport_height_never_panics_at_the_bottom_of_a_file() {
        assert_eq!(minimap_viewport_height(600.0, 590.0, 300.0), 10.0);
        assert_eq!(minimap_viewport_height(600.0, 0.0, 300.0), 300.0);
        assert_eq!(minimap_viewport_height(600.0, 650.0, 10.0), 10.0);
    }
}
