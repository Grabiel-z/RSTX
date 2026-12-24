use super::*;

mod folding;
mod input;
mod overlays;
mod view;

pub(crate) use input::EditorLinePointer;
pub(crate) use overlays::*;
pub(crate) use view::*;

impl RustIde {
    pub(crate) fn commit_edit(
        &mut self,
        index: usize,
        old_rope: &Rope,
        change: &BufferChange,
        cx: &mut Context<Self>,
    ) {
        self.finish_tab_edit(index, old_rope, change, cx);
        self.sync_lsp(cx, false, true);
    }

    pub(crate) fn finish_tab_edit(
        &mut self,
        index: usize,
        old_rope: &Rope,
        change: &BufferChange,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.workspace.tabs.get_mut(index) else {
            return;
        };
        let needs_background = tab.record_edit(old_rope, change);
        if needs_background {
            self.start_background_syntax_parse(index, cx);
        }
    }

    pub(crate) fn start_background_syntax_parse(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.workspace.tabs.get_mut(index) else {
            return;
        };
        if tab.syntax_pending || tab.pending_syntax_edits.is_empty() {
            return;
        }
        let edits = tab.pending_syntax_edits.clone();
        let rope = tab.buffer.text().clone();
        let version = tab.revision;
        let path = tab.path.clone();
        let Some(job) = tab.syntax.prepare_background_parse(edits, rope) else {
            return;
        };
        tab.syntax_pending = true;
        let task = cx.background_spawn(async move { (version, job.run()) });
        cx.spawn(async move |this, cx| {
            let (version, tree) = task.await;
            this.update(cx, |ide, cx| {
                let Some(index) = ide.workspace.tabs.iter().position(|tab| tab.path == path) else {
                    return;
                };
                let mut restart = false;
                let mut notify = false;
                if let Some(tab) = ide.workspace.tabs.get_mut(index) {
                    tab.syntax_pending = false;
                    if version == tab.revision && tree.is_some() {
                        if let Some(tree) = tree {
                            tab.syntax.replace_tree(tree);
                            tab.syntax_version = version;
                            tab.pending_syntax_edits.clear();
                            tab.invalidate_highlight_cache();
                            notify = true;
                        }
                    } else if tree.is_none() {
                        tab.pending_syntax_edits.clear();
                    } else {
                        restart = !tab.pending_syntax_edits.is_empty();
                    }
                }
                if restart {
                    ide.start_background_syntax_parse(index, cx);
                }
                if notify {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn edit_active(&mut self, replacement: &str, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let (old_rope, change) = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let change = tab.buffer.replace_selection(replacement);
            (old_rope, change)
        };
        self.finish_tab_edit(index, &old_rope, &change, cx);
    }

    pub(crate) fn type_character_active(&mut self, character: &str, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer
                .type_character(character)
                .map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.finish_tab_edit(index, &old_rope, &change, cx);
        }
    }

    pub(crate) fn undo_redo_active(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let changed = if redo {
                tab.buffer.redo()
            } else {
                tab.buffer.undo()
            };
            if changed {
                let change = BufferChange {
                    start_char: 0,
                    old_end_char: old_rope.len_chars(),
                    new_end_char: tab.buffer.text().len_chars(),
                };
                Some((old_rope, change))
            } else {
                None
            }
        };
        if let Some((old_rope, change)) = edit {
            self.finish_tab_edit(index, &old_rope, &change, cx);
        }
    }

    pub(crate) fn accept_completion(
        &mut self,
        insert_text: &str,
        tabstops: &[std::ops::Range<usize>],
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.editor.active else {
            return;
        };
        let (insertion_start, old_rope, change) = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let cursor = tab.buffer.cursor();
            let mut insertion_start = cursor;
            while insertion_start > 0 {
                let character = tab.buffer.text().char(insertion_start - 1);
                if character.is_alphanumeric() || character == '_' {
                    insertion_start -= 1;
                } else {
                    break;
                }
            }
            let change = tab.buffer.replace(insertion_start..cursor, insert_text);
            (insertion_start, old_rope, change)
        };
        self.finish_tab_edit(index, &old_rope, &change, cx);
        self.language.snippet_tabstops = tabstops.to_vec();
        self.language.snippet_index = 0;
        self.language.snippet_start = insertion_start;
        self.select_snippet_tabstop(insertion_start);
    }

    /// Accepts a completion item. Items with `additionalTextEdits` (Auto
    /// Import) or an explicit `textEdit` range are applied through the shared
    /// transactional WorkspaceEdit engine so a failure leaves the buffer intact.
    pub(crate) fn accept_completion_entry(
        &mut self,
        entry: &ide_lsp::CompletionEntry,
        cx: &mut Context<Self>,
    ) {
        if self.active_document().is_some_and(OpenDocument::safe_mode) {
            return;
        }
        if entry.additional_text_edits.is_empty() && entry.edit_range.is_none() {
            self.accept_completion(&entry.insert_text, &entry.tabstops, cx);
            return;
        }
        let Some(index) = self.editor.active else {
            return;
        };
        let Some(tab) = self.workspace.tabs.get(index) else {
            return;
        };
        let path = tab.path.clone();
        let Ok(uri) = ide_lsp::file_uri(&path) else {
            return;
        };
        let revision = tab.revision;
        let source = tab.buffer.to_string();
        let cursor = tab.buffer.cursor();
        let mut word_start = cursor;
        while word_start > 0 {
            let character = tab.buffer.text().char(word_start - 1);
            if character.is_alphanumeric() || character == '_' {
                word_start -= 1;
            } else {
                break;
            }
        }
        let insertion = if let Some(range) = entry.edit_range {
            ide_lsp::TextEdit {
                range,
                new_text: entry.insert_text.clone(),
            }
        } else {
            ide_lsp::TextEdit {
                range: ide_lsp::Range::new(
                    ide_lsp::utf16_position(&source, word_start),
                    ide_lsp::utf16_position(&source, cursor),
                ),
                new_text: entry.insert_text.clone(),
            }
        };
        let (_, insertion_start) = ide_lsp::apply_completion_edits(&source, &insertion, entry);
        let edit = ide_lsp::completion_workspace_edit(&uri, entry, insertion);
        let root = self.workspace.root.clone();
        let open_documents = self
            .workspace
            .tabs
            .iter()
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect::<HashMap<_, _>>();
        let tabstops = entry.tabstops.clone();
        let task = cx.background_spawn(async move {
            ide_lsp::apply_workspace_edit(&root, &edit, &open_documents)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok(outcome) => {
                        let Some(new_text) = outcome
                            .open_updates
                            .into_iter()
                            .find(|(updated, _)| updated == &path)
                            .map(|(_, text)| text)
                        else {
                            ide.ui.status = ide.preferences.i18n.t("completion.failed").to_owned();
                            cx.notify();
                            return;
                        };
                        let Some(index) =
                            ide.workspace.tabs.iter().position(|tab| tab.path == path)
                        else {
                            return;
                        };
                        if ide.workspace.tabs[index].revision != revision {
                            ide.ui.status = ide.preferences.i18n.t("completion.stale").to_owned();
                            cx.notify();
                            return;
                        }
                        if ide.workspace.tabs[index].safe_mode() {
                            return;
                        }
                        let old_rope = ide.workspace.tabs[index].buffer.text().clone();
                        let chars = ide.workspace.tabs[index].buffer.text().len_chars();
                        let change = ide.workspace.tabs[index]
                            .buffer
                            .replace(0..chars, &new_text);
                        ide.finish_tab_edit(index, &old_rope, &change, cx);
                        if let Some(sender) = &ide.language.lsp_sender {
                            let _ = sender.send(LspCommand::Change {
                                path: path.clone(),
                                range: None,
                                text: new_text,
                            });
                        }
                        ide.language.snippet_tabstops = tabstops;
                        ide.language.snippet_index = 0;
                        ide.language.snippet_start = insertion_start;
                        ide.select_snippet_tabstop(insertion_start);
                        ide.ui.status = ide.preferences.i18n.t("completion.applied").to_owned();
                    }
                    Err(error) => {
                        ide.ui.status =
                            format!("{}: {error}", ide.preferences.i18n.t("completion.failed"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn select_snippet_tabstop(&mut self, insertion_start: usize) {
        let Some(range) = self
            .language
            .snippet_tabstops
            .get(self.language.snippet_index)
            .cloned()
        else {
            self.language.snippet_tabstops.clear();
            return;
        };
        let mut completed = false;
        if let Some(tab) = self.active_document_mut() {
            let start = insertion_start + range.start;
            let end = insertion_start + range.end;
            tab.buffer.move_cursor(start, false);
            if end > start {
                tab.buffer.move_cursor(end, true);
            } else if self.language.snippet_index + 1 == self.language.snippet_tabstops.len() {
                completed = true;
            }
        }
        if completed {
            self.language.snippet_tabstops.clear();
        }
    }

    pub(crate) fn move_snippet_tabstop(&mut self, forward: bool) {
        if self.language.snippet_tabstops.is_empty() {
            return;
        }
        if forward {
            if self.language.snippet_index + 1 >= self.language.snippet_tabstops.len() {
                self.language.snippet_tabstops.clear();
                return;
            }
            self.language.snippet_index += 1;
        } else {
            self.language.snippet_index = self.language.snippet_index.saturating_sub(1);
        }
        let Some(range) = self
            .language
            .snippet_tabstops
            .get(self.language.snippet_index)
            .cloned()
        else {
            self.language.snippet_tabstops.clear();
            return;
        };
        let insertion_start = self.language.snippet_start;
        let start = insertion_start + range.start;
        let end = insertion_start + range.end;
        let final_empty =
            end == start && self.language.snippet_index + 1 == self.language.snippet_tabstops.len();
        if let Some(tab) = self.active_document_mut() {
            tab.buffer.move_cursor(start, false);
            if end > start {
                tab.buffer.move_cursor(end, true);
            }
        }
        if final_empty {
            self.language.snippet_tabstops.clear();
        }
    }

    pub(crate) fn accept_path_completion(&mut self, label: &str, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        let (old_rope, change) = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            let cursor = tab.buffer.cursor();
            let Some((start, _)) = string_path_prefix_in_line(tab.buffer.text(), cursor) else {
                return;
            };
            let change = tab.buffer.replace(start..cursor, label);
            (old_rope, change)
        };
        self.finish_tab_edit(index, &old_rope, &change, cx);
        self.language.path_completions.clear();
    }

    pub(crate) fn remove_backward(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer.backspace().map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.finish_tab_edit(index, &old_rope, &change, cx);
        }
    }

    pub(crate) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.capture_document_scrolls();
        if self.editor.split_view {
            self.editor.split_view = false;
            self.editor.split_active = false;
            self.editor.split_tab = None;
        } else {
            let active = self.editor.active;
            let other = self
                .workspace
                .tabs
                .iter()
                .enumerate()
                .find(|(index, _)| Some(*index) != active)
                .map(|(index, _)| index)
                .or(active);
            self.editor.split_view = true;
            self.editor.split_tab = other;
            self.editor.split_active = false;
            self.cancel_lsp_request(LspRequestKind::Hover);
            self.cancel_lsp_request(LspRequestKind::Completion);
            self.cancel_lsp_request(LspRequestKind::InlayHints);
            self.language.completions.clear();
            self.language.quick_fixes.clear();
        }
        self.restore_document_scrolls();
        self.ui.status = if self.editor.split_view {
            "Split editor enabled".to_owned()
        } else {
            "Split editor disabled".to_owned()
        };
        cx.notify();
    }

    pub(crate) fn focus_pane(&mut self, right: bool, cx: &mut Context<Self>) {
        if !self.editor.split_view || self.editor.split_active == right {
            return;
        }
        std::mem::swap(&mut self.editor.active, &mut self.editor.split_tab);
        self.editor.split_active = right;
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.cancel_lsp_request(LspRequestKind::InlayHints);
        self.language.completions.clear();
        self.language.quick_fixes.clear();
        self.language.rename_prompt = None;
        self.set_hover_text(None);
        self.language.hover_anchor = None;
        cx.notify();
    }

    pub(crate) fn toggle_comment(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer
                .toggle_line_comment()
                .map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.commit_edit(index, &old_rope, &change, cx);
        }
        cx.notify();
    }

    pub(crate) fn duplicate_line_active(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer
                .duplicate_line_or_selection()
                .map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.commit_edit(index, &old_rope, &change, cx);
        }
        cx.notify();
    }

    pub(crate) fn move_lines_active(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(index) = self.editor.active else {
            return;
        };
        if self.workspace.tabs.get(index).is_none_or(|tab| tab.binary) {
            return;
        }
        let edit = {
            let Some(tab) = self.workspace.tabs.get_mut(index) else {
                return;
            };
            let old_rope = tab.buffer.text().clone();
            tab.buffer.move_lines(up).map(|change| (old_rope, change))
        };
        if let Some((old_rope, change)) = edit {
            self.commit_edit(index, &old_rope, &change, cx);
        }
        cx.notify();
    }

    pub(crate) fn find_next_occurrence(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let query = self.ui.query.clone();
        if query.is_empty() {
            return;
        }
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        let text = tab.buffer.to_string();
        let cursor = tab.buffer.cursor();
        let byte_cursor = char_to_byte(&text, cursor.min(text.chars().count()));
        let search_start = forward_search_start(&text, byte_cursor);
        let found = if backwards {
            text[..byte_cursor].rfind(&query)
        } else {
            text[search_start..]
                .find(&query)
                .map(|index| index + search_start)
        };
        if let Some(byte) = found {
            let start_char = text[..byte].chars().count();
            tab.buffer.move_cursor(start_char, false);
            tab.buffer
                .move_cursor(start_char + query.chars().count(), true);
            let line = byte_offset_position(&text, byte).line as usize + 1;
            self.ui.status = format!("Match at line {line}");
        } else {
            self.ui.status = format!("No match for {query}");
        }
        cx.notify();
    }

    pub(crate) fn goto_line_selection(&mut self, cx: &mut Context<Self>) {
        let line = self.ui.query.trim().parse::<usize>().ok();
        if let Some(tab) = self.active_document_mut() {
            let target = line.unwrap_or(1).saturating_sub(1);
            let target = target.min(tab.buffer.line_count().saturating_sub(1));
            let position = tab.buffer.text().line_to_char(target);
            tab.buffer.move_cursor(position, false);
        }
        self.cancel_search();
        self.ui.modal = None;
        cx.notify();
    }

    pub(crate) fn jump_to_matching_bracket(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document_mut() else {
            return;
        };
        let text = tab.buffer.to_string();
        let chars = text.chars().collect::<Vec<_>>();
        let cursor = tab.buffer.cursor().min(chars.len());
        let pairs = [('(', ')'), ('[', ']'), ('{', '}')];
        let mut found = None;
        for (index, character) in chars.iter().enumerate().skip(cursor) {
            if pairs
                .iter()
                .any(|(open, close)| character == open || character == close)
            {
                found = Some(index);
                break;
            }
        }
        if let Some(index) = found {
            let character = chars[index];
            for (open, close) in pairs {
                if character == open {
                    let mut depth = 0i32;
                    for (step, current) in chars.iter().enumerate().skip(index) {
                        if *current == open {
                            depth += 1;
                        } else if *current == close {
                            depth -= 1;
                            if depth == 0 {
                                tab.buffer.move_cursor(step, false);
                                self.ui.status = "Matched bracket".to_owned();
                                cx.notify();
                                return;
                            }
                        }
                    }
                } else if character == close {
                    let mut depth = 0i32;
                    for (step, current) in chars.iter().enumerate().take(index + 1).rev() {
                        if *current == close {
                            depth += 1;
                        } else if *current == open {
                            depth -= 1;
                            if depth == 0 {
                                tab.buffer.move_cursor(step, false);
                                self.ui.status = "Matched bracket".to_owned();
                                cx.notify();
                                return;
                            }
                        }
                    }
                }
            }
        }
        cx.notify();
    }
}

/// Byte offset where a forward search starts: just past the character under
/// the cursor. Snaps to a character boundary so it can never split UTF-8.
fn forward_search_start(text: &str, byte_cursor: usize) -> usize {
    let mut start = byte_cursor.min(text.len());
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..]
        .chars()
        .next()
        .map_or(start, |character| start + character.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::forward_search_start;

    #[test]
    fn forward_search_start_never_splits_multibyte_characters() {
        let text = "a🦀b";
        assert_eq!(forward_search_start(text, 0), 1);
        assert_eq!(forward_search_start(text, 1), 5);
        assert!(text.is_char_boundary(forward_search_start(text, 1)));
        // A cursor inside a multibyte character snaps to the next boundary.
        assert_eq!(forward_search_start(text, 2), 6);
        assert_eq!(forward_search_start(text, text.len()), text.len());
    }
}
