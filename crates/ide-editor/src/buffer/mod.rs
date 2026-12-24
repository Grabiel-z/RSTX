use super::*;

mod cursor;
mod history;

use cursor::CursorState;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BufferChange {
    pub start_char: usize,
    pub old_end_char: usize,
    pub new_end_char: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    text: Rope,
    cursors: Vec<CursorState>,
}

#[derive(Clone, Debug)]
struct EditSpec {
    start: usize,
    old_end: usize,
    insert: String,
    new_anchor: usize,
    new_head: usize,
    primary: bool,
}

#[derive(Debug)]
pub struct EditorBuffer {
    text: Rope,
    cursors: Vec<CursorState>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    saved_text: Rope,
}

impl EditorBuffer {
    pub fn new(text: &str) -> Self {
        let text = Rope::from_str(text);
        Self {
            saved_text: text.clone(),
            text,
            cursors: vec![CursorState::caret(0, true)],
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    fn primary_index(&self) -> usize {
        self.cursors
            .iter()
            .position(|cursor| cursor.primary)
            .unwrap_or(0)
    }

    pub fn cursor(&self) -> usize {
        let index = self.primary_index();
        self.cursors.get(index).map_or(0, |cursor| cursor.head)
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        let index = self.primary_index();
        self.cursors.get(index).and_then(CursorState::range)
    }

    pub fn selections(&self) -> Vec<Range<usize>> {
        let mut selections = self
            .cursors
            .iter()
            .filter_map(CursorState::range)
            .collect::<Vec<_>>();
        selections.sort_by_key(|range| (range.start, range.end));
        selections
    }

    pub fn cursor_count(&self) -> usize {
        self.cursors.len()
    }

    pub fn cursor_positions(&self) -> Vec<usize> {
        let mut positions = self
            .cursors
            .iter()
            .map(|cursor| cursor.head)
            .collect::<Vec<_>>();
        positions.sort_unstable();
        positions
    }

    pub fn has_multiple_cursors(&self) -> bool {
        self.cursors.len() > 1
    }

    /// Restores cursor positions from a saved session without touching the text.
    pub fn restore_cursors(&mut self, positions: &[usize], primary: usize) {
        let len = self.text.len_chars();
        let primary = primary.min(len);
        let mut positions = positions
            .iter()
            .map(|position| (*position).min(len))
            .collect::<Vec<_>>();
        positions.push(primary);
        positions.sort_unstable();
        positions.dedup();
        self.cursors = positions
            .iter()
            .map(|position| CursorState::caret(*position, *position == primary))
            .collect();
        if !self.cursors.iter().any(|cursor| cursor.primary)
            && let Some(first) = self.cursors.first_mut()
        {
            first.primary = true;
        }
        self.normalize_cursors();
    }

    pub fn is_modified(&self) -> bool {
        self.text != self.saved_text
    }

    pub fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    pub fn line(&self, line: usize) -> Option<String> {
        (line < self.text.len_lines()).then(|| self.text.line(line).to_string())
    }

    fn normalize_cursors(&mut self) {
        let len = self.text.len_chars();
        if self.cursors.is_empty() {
            self.cursors.push(CursorState::caret(0, true));
            return;
        }
        for cursor in &mut self.cursors {
            cursor.anchor = cursor.anchor.min(len);
            cursor.head = cursor.head.min(len);
        }
        self.cursors
            .sort_by_key(|cursor| (cursor.start(), cursor.end()));
        let mut merged: Vec<CursorState> = Vec::new();
        for cursor in self.cursors.drain(..) {
            let start = cursor.start();
            let end = cursor.end();
            let merge_into_last = merged.last().is_some_and(|last| {
                let last_start = last.start();
                let last_end = last.end();
                let overlap = start < last_end && end > last_start;
                overlap
                    || (start == last_start && end == last_end)
                    || (start == end && start == last_start)
                    || (start == end && start == last_end)
                    || (last_start == last_end && start == last_start)
            });
            if merge_into_last {
                let last = merged.last_mut().expect("merged cursor exists");
                let start = last.start().min(start);
                let end = last.end().max(end);
                last.anchor = start;
                last.head = end;
                last.primary |= cursor.primary;
            } else {
                merged.push(cursor);
            }
        }
        let mut primary_seen = false;
        for cursor in &mut merged {
            if cursor.primary && !primary_seen {
                primary_seen = true;
            } else {
                cursor.primary = false;
            }
        }
        if !primary_seen && let Some(first) = merged.first_mut() {
            first.primary = true;
        }
        self.cursors = merged;
    }

    pub fn move_cursor(&mut self, char_index: usize, extend_selection: bool) {
        let target = char_index.min(self.text.len_chars());
        let anchor = if extend_selection {
            self.cursors
                .get(self.primary_index())
                .map_or(target, |cursor| cursor.anchor)
        } else {
            target
        };
        self.cursors = vec![CursorState::selection(anchor, target, true)];
        self.normalize_cursors();
    }

    pub fn move_horizontal(&mut self, right: bool, extend_selection: bool) {
        let rope = self.text.clone();
        let len = rope.len_chars();
        for cursor in &mut self.cursors {
            let head = cursor.head.min(len);
            let anchor = cursor.anchor.min(len);
            if !extend_selection && anchor != head {
                // Collapse an existing selection to the edge matching the
                // direction instead of stepping from the head into it.
                let target = if right {
                    anchor.max(head)
                } else {
                    anchor.min(head)
                };
                cursor.anchor = target;
                cursor.head = target;
                continue;
            }
            let target = if right {
                (head + 1).min(len)
            } else {
                head.saturating_sub(1)
            };
            if !extend_selection {
                cursor.anchor = target;
            }
            cursor.head = target;
        }
        self.normalize_cursors();
    }

    pub fn move_line_edge(&mut self, end: bool, extend_selection: bool) {
        let rope = self.text.clone();
        let len = rope.len_chars();
        for cursor in &mut self.cursors {
            let head = cursor.head.min(len);
            let line_index = rope.char_to_line(head);
            let line_start = rope.line_to_char(line_index);
            let target = if end {
                line_start + line_content_chars(rope.line(line_index))
            } else {
                line_start
            };
            if !extend_selection {
                cursor.anchor = target;
            }
            cursor.head = target;
        }
        self.normalize_cursors();
    }

    pub fn move_vertical(&mut self, down: bool, extend_selection: bool) {
        let rope = self.text.clone();
        let len = rope.len_chars();
        let last_line = rope.len_lines().saturating_sub(1);
        for cursor in &mut self.cursors {
            let head = cursor.head.min(len);
            let line_index = rope.char_to_line(head);
            let column = head.saturating_sub(rope.line_to_char(line_index));
            let target_line = if down {
                (line_index + 1).min(last_line)
            } else {
                line_index.saturating_sub(1)
            };
            let line_start = rope.line_to_char(target_line);
            let target_column = column.min(line_content_chars(rope.line(target_line)));
            let target = line_start + target_column;
            if !extend_selection {
                cursor.anchor = target;
            }
            cursor.head = target;
        }
        self.normalize_cursors();
    }

    pub fn add_cursor(&mut self, char_index: usize) {
        let position = char_index.min(self.text.len_chars());
        if !self.cursors.iter().any(|cursor| cursor.primary)
            && let Some(first) = self.cursors.first_mut()
        {
            first.primary = true;
        }
        self.cursors.push(CursorState::caret(position, false));
        self.normalize_cursors();
    }

    pub fn toggle_cursor_at(&mut self, char_index: usize) {
        let position = char_index.min(self.text.len_chars());
        let existing = self
            .cursors
            .iter()
            .position(|cursor| cursor.head == position)
            .or_else(|| {
                self.cursors.iter().position(|cursor| {
                    cursor.start() <= position
                        && position <= cursor.end()
                        && cursor.start() != cursor.end()
                })
            });
        if let Some(index) = existing {
            if self.cursors.len() > 1 {
                self.cursors.remove(index);
                self.normalize_cursors();
                return;
            }
            if self.cursors[index].range().is_none() {
                return;
            }
        }
        self.add_cursor(position);
    }

    pub fn collapse_cursors(&mut self) -> bool {
        if self.cursors.len() > 1 {
            let index = self.primary_index();
            let primary = self.cursors[index].clone();
            self.cursors = vec![CursorState {
                anchor: primary.anchor,
                head: primary.head,
                primary: true,
            }];
            return true;
        }
        if let Some(cursor) = self.cursors.first_mut()
            && cursor.range().is_some()
        {
            cursor.anchor = cursor.head;
            return true;
        }
        false
    }

    pub fn select_word_or_next_occurrence(&mut self) -> bool {
        let chars = self.text.chars().collect::<Vec<_>>();
        if chars.is_empty() {
            return false;
        }
        let primary = self.cursors[self.primary_index()].clone();
        if let Some(range) = primary.range() {
            let Some(needle) = self
                .text
                .slice(range.start.min(chars.len())..range.end.min(chars.len()))
                .as_str()
            else {
                return false;
            };
            let needle_chars = needle.chars().collect::<Vec<_>>();
            if needle_chars.is_empty() {
                return false;
            }
            let max_end = self
                .cursors
                .iter()
                .map(CursorState::end)
                .max()
                .unwrap_or(range.end)
                .min(chars.len());
            let found = (max_end..=chars.len().saturating_sub(needle_chars.len()))
                .find(|start| chars[*start..*start + needle_chars.len()] == needle_chars[..]);
            let Some(start) = found else {
                return false;
            };
            if !self.cursors.iter().any(|cursor| cursor.primary)
                && let Some(first) = self.cursors.first_mut()
            {
                first.primary = true;
            }
            self.cursors.push(CursorState::selection(
                start,
                start + needle_chars.len(),
                false,
            ));
            self.normalize_cursors();
            return true;
        }
        let is_word = |character: char| character.is_alphanumeric() || character == '_';
        let cursor = primary.head.min(chars.len());
        let mut start = cursor;
        let mut end = cursor;
        if start < chars.len() && is_word(chars[start]) {
            while start > 0 && is_word(chars[start - 1]) {
                start -= 1;
            }
            while end < chars.len() && is_word(chars[end]) {
                end += 1;
            }
        } else if start > 0 && is_word(chars[start - 1]) {
            start -= 1;
            while start > 0 && is_word(chars[start - 1]) {
                start -= 1;
            }
            end = cursor;
            while end < chars.len() && is_word(chars[end]) {
                end += 1;
            }
        } else {
            while end < chars.len() && !is_word(chars[end]) && !chars[end].is_whitespace() {
                end += 1;
            }
            if start == end {
                while end < chars.len() && chars[end].is_whitespace() {
                    end += 1;
                }
            }
        }
        if start >= end {
            return false;
        }
        self.cursors = vec![CursorState::selection(start, end, true)];
        true
    }

    pub fn selected_text(&self) -> Option<String> {
        let mut texts = Vec::new();
        let rope = self.text.clone();
        let len = rope.len_chars();
        let mut cursors = self.cursors.clone();
        cursors.sort_by_key(|cursor| (cursor.start(), cursor.end()));
        for cursor in cursors {
            if let Some(range) = cursor.range() {
                let start = range.start.min(len);
                let end = range.end.min(len);
                if start < end {
                    texts.push(rope.slice(start..end).to_string());
                }
            }
        }
        (!texts.is_empty()).then(|| texts.join("\n"))
    }

    fn apply_edit_specs(&mut self, mut specs: Vec<EditSpec>) -> Option<BufferChange> {
        if specs.is_empty() {
            return None;
        }
        let old_len = self.text.len_chars();
        let mut has_text_edit = false;
        let mut old_min = usize::MAX;
        let mut old_max = 0usize;
        specs.sort_by_key(|spec| (spec.start, spec.old_end));
        let mut delta = 0isize;
        let mut new_cursors = Vec::with_capacity(specs.len());
        for spec in &specs {
            let insert_len = spec.insert.chars().count() as isize;
            let removed = spec.old_end.saturating_sub(spec.start) as isize;
            let base = (spec.start as isize + delta).max(0) as usize;
            let anchor = (base as isize + spec.new_anchor as isize).max(0) as usize;
            let head = (base as isize + spec.new_head as isize).max(0) as usize;
            new_cursors.push(CursorState::selection(anchor, head, spec.primary));
            delta += insert_len - removed;
            if spec.old_end > spec.start || !spec.insert.is_empty() {
                has_text_edit = true;
                old_min = old_min.min(spec.start);
                old_max = old_max.max(spec.old_end);
            }
        }
        let applied_specs = specs.clone();
        if has_text_edit {
            self.undo.push(self.snapshot());
            self.redo.clear();
            for spec in applied_specs.iter().rev() {
                if spec.old_end == spec.start && spec.insert.is_empty() {
                    continue;
                }
                let start = spec.start.min(self.text.len_chars());
                let end = spec.old_end.min(self.text.len_chars()).max(start);
                self.text.remove(start..end);
                self.text.insert(start, &spec.insert);
            }
        }
        self.cursors = new_cursors;
        self.normalize_cursors();
        if !has_text_edit {
            return None;
        }
        let new_len = self.text.len_chars();
        let suffix = old_len.saturating_sub(old_max);
        let new_end_char = new_len.saturating_sub(suffix);
        Some(BufferChange {
            start_char: old_min,
            old_end_char: old_max,
            new_end_char,
        })
    }

    pub fn replace_selection(&mut self, replacement: &str) -> BufferChange {
        let replacement_len = replacement.chars().count();
        let specs = self
            .cursors
            .iter()
            .map(|cursor| {
                let range = cursor.range().unwrap_or(cursor.head..cursor.head);
                EditSpec {
                    start: range.start,
                    old_end: range.end,
                    insert: replacement.to_owned(),
                    new_anchor: replacement_len,
                    new_head: replacement_len,
                    primary: cursor.primary,
                }
            })
            .collect::<Vec<_>>();
        self.apply_edit_specs(specs.clone()).unwrap_or_else(|| {
            let position = self.cursor();
            BufferChange {
                start_char: position,
                old_end_char: position,
                new_end_char: position,
            }
        })
    }

    pub fn replace(&mut self, range: Range<usize>, replacement: &str) -> BufferChange {
        let start = range.start.min(self.text.len_chars());
        let end = range.end.min(self.text.len_chars()).max(start);
        let inserted = replacement.chars().count();
        let specs = vec![EditSpec {
            start,
            old_end: end,
            insert: replacement.to_owned(),
            new_anchor: inserted,
            new_head: inserted,
            primary: true,
        }];
        let change = self.apply_edit_specs(specs);
        if let Some(change) = change {
            change
        } else {
            self.cursors = vec![CursorState::caret(start, true)];
            BufferChange {
                start_char: start,
                old_end_char: start,
                new_end_char: start,
            }
        }
    }

    pub fn type_character(&mut self, character: &str) -> Option<BufferChange> {
        let chars = character.chars().collect::<Vec<_>>();
        if chars.len() != 1 {
            let change = self.replace_selection(character);
            return (change.old_end_char != change.start_char
                || change.new_end_char != change.start_char)
                .then_some(change);
        }
        let ch = chars[0];
        let pair = match ch {
            '(' => Some(('(', ')')),
            '[' => Some(('[', ']')),
            '{' => Some(('{', '}')),
            '"' => Some(('"', '"')),
            '\'' => Some(('\'', '\'')),
            _ => None,
        };
        let closing = matches!(ch, ')' | ']' | '}' | '"' | '\'');
        let rope = self.text.clone();
        let len = rope.len_chars();
        let mut specs = Vec::with_capacity(self.cursors.len());
        for cursor in &self.cursors {
            if let Some(range) = cursor.range() {
                let start = range.start.min(len);
                let end = range.end.min(len);
                if let Some((open, close)) = pair {
                    let inner = rope.slice(start..end).to_string();
                    let inner_len = inner.chars().count();
                    let insert = format!("{open}{inner}{close}");
                    specs.push(EditSpec {
                        start,
                        old_end: end,
                        insert,
                        new_anchor: 1,
                        new_head: 1 + inner_len,
                        primary: cursor.primary,
                    });
                } else {
                    let insert_len = 1;
                    specs.push(EditSpec {
                        start,
                        old_end: end,
                        insert: ch.to_string(),
                        new_anchor: insert_len,
                        new_head: insert_len,
                        primary: cursor.primary,
                    });
                }
                continue;
            }
            let head = cursor.head.min(len);
            if closing && head < len && rope.char(head) == ch {
                specs.push(EditSpec {
                    start: head + 1,
                    old_end: head + 1,
                    insert: String::new(),
                    new_anchor: 0,
                    new_head: 0,
                    primary: cursor.primary,
                });
                continue;
            }
            if let Some((open, close)) = pair {
                specs.push(EditSpec {
                    start: head,
                    old_end: head,
                    insert: format!("{open}{close}"),
                    new_anchor: 1,
                    new_head: 1,
                    primary: cursor.primary,
                });
            } else {
                specs.push(EditSpec {
                    start: head,
                    old_end: head,
                    insert: ch.to_string(),
                    new_anchor: 1,
                    new_head: 1,
                    primary: cursor.primary,
                });
            }
        }
        self.apply_edit_specs(specs)
    }

    pub fn backspace(&mut self) -> Option<BufferChange> {
        let rope = self.text.clone();
        let len = rope.len_chars();
        let mut specs = Vec::with_capacity(self.cursors.len());
        for cursor in &self.cursors {
            if let Some(range) = cursor.range() {
                let start = range.start.min(len);
                let end = range.end.min(len);
                specs.push(EditSpec {
                    start,
                    old_end: end,
                    insert: String::new(),
                    new_anchor: 0,
                    new_head: 0,
                    primary: cursor.primary,
                });
                continue;
            }
            let head = cursor.head.min(len);
            if head == 0 {
                specs.push(EditSpec {
                    start: 0,
                    old_end: 0,
                    insert: String::new(),
                    new_anchor: 0,
                    new_head: 0,
                    primary: cursor.primary,
                });
                continue;
            }
            let before = rope.char(head - 1);
            let matching_close = match before {
                '(' => Some(')'),
                '[' => Some(']'),
                '{' => Some('}'),
                '"' => Some('"'),
                '\'' => Some('\''),
                _ => None,
            };
            if let Some(close) = matching_close
                && head < len
                && rope.char(head) == close
            {
                specs.push(EditSpec {
                    start: head - 1,
                    old_end: head + 1,
                    insert: String::new(),
                    new_anchor: 0,
                    new_head: 0,
                    primary: cursor.primary,
                });
            } else {
                specs.push(EditSpec {
                    start: head - 1,
                    old_end: head,
                    insert: String::new(),
                    new_anchor: 0,
                    new_head: 0,
                    primary: cursor.primary,
                });
            }
        }
        self.apply_edit_specs(specs)
    }

    pub fn delete_forward(&mut self) -> Option<BufferChange> {
        let len = self.text.len_chars();
        let specs = self
            .cursors
            .iter()
            .map(|cursor| {
                if let Some(range) = cursor.range() {
                    EditSpec {
                        start: range.start.min(len),
                        old_end: range.end.min(len),
                        insert: String::new(),
                        new_anchor: 0,
                        new_head: 0,
                        primary: cursor.primary,
                    }
                } else {
                    let head = cursor.head.min(len);
                    let end = (head + 1).min(len);
                    EditSpec {
                        start: head,
                        old_end: end,
                        insert: String::new(),
                        new_anchor: 0,
                        new_head: 0,
                        primary: cursor.primary,
                    }
                }
            })
            .collect();
        self.apply_edit_specs(specs)
    }

    pub fn move_lines(&mut self, up: bool) -> Option<BufferChange> {
        let rope = self.text.clone();
        let total_lines = rope.len_lines();
        if total_lines <= 1 {
            return None;
        }
        let primary = self.cursors[self.primary_index()].clone();
        let had_selection = primary.range().is_some();
        let start_char = primary.start().min(rope.len_chars());
        let end_char = primary.end().min(rope.len_chars());
        let start_line = rope.char_to_line(start_char);
        let mut end_line = rope.char_to_line(end_char);
        if end_char > start_char && end_line > start_line && end_char == rope.line_to_char(end_line)
        {
            end_line -= 1;
        }
        if (up && start_line == 0) || (!up && end_line >= last_content_line(&rope)) {
            return None;
        }
        let first_affected = if up { start_line - 1 } else { start_line };
        let last_affected = if up { end_line } else { end_line + 1 };
        let region_start = rope.line_to_char(first_affected);
        let region_end = if last_affected + 1 < total_lines {
            rope.line_to_char(last_affected + 1)
        } else {
            rope.len_chars()
        };
        // Rotate line contents while keeping each line's original terminator,
        // so CRLF files stay CRLF and the text length never changes.
        let mut contents = Vec::with_capacity(last_affected - first_affected + 1);
        let mut terminators = Vec::with_capacity(contents.capacity());
        for index in first_affected..=last_affected {
            let line = rope.line(index).to_string();
            let content_end = line.trim_end_matches(['\r', '\n']).len();
            contents.push(line[..content_end].to_owned());
            terminators.push(line[content_end..].to_owned());
        }
        if up {
            let previous = contents.remove(0);
            contents.push(previous);
        } else {
            let next = contents.pop().expect("affected range has a next line");
            contents.insert(0, next);
        }
        let mut replacement = String::new();
        for (content, terminator) in contents.into_iter().zip(terminators) {
            replacement.push_str(&content);
            replacement.push_str(&terminator);
        }
        let start_column = start_char.saturating_sub(rope.line_to_char(start_line));
        let end_column = end_char.saturating_sub(rope.line_to_char(end_line));
        let change = self.replace(region_start..region_end, &replacement);
        let new_rope = self.text.clone();
        let last_line = new_rope.len_lines().saturating_sub(1);
        let new_start_line = if up { start_line - 1 } else { start_line + 1 };
        let new_end_line = if up { end_line - 1 } else { end_line + 1 };
        let start_line_index = new_start_line.min(last_line);
        let new_start = new_rope.line_to_char(start_line_index)
            + start_column.min(line_content_chars(new_rope.line(start_line_index)));
        let end_line_index = new_end_line.min(last_line);
        let new_end = new_rope.line_to_char(end_line_index)
            + end_column.min(line_content_chars(new_rope.line(end_line_index)));
        if had_selection {
            self.cursors = vec![CursorState::selection(new_start, new_end, true)];
        } else {
            self.cursors = vec![CursorState::caret(new_start, true)];
        }
        Some(change)
    }

    pub fn duplicate_line_or_selection(&mut self) -> Option<BufferChange> {
        let rope = self.text.clone();
        let len = rope.len_chars();
        let primary = self.cursors[self.primary_index()].clone();
        if let Some(range) = primary.range() {
            let start = range.start.min(len);
            let end = range.end.min(len);
            if start < end {
                let selected = rope.slice(start..end).to_string();
                let selected_len = selected.chars().count();
                let change = self.replace(range, &format!("{selected}{selected}"));
                let new_start = start + selected_len;
                let new_end = start + selected_len * 2;
                self.cursors = vec![CursorState::selection(new_start, new_end, true)];
                return Some(change);
            }
        }
        let cursor = primary.head.min(len);
        let line_index = rope.char_to_line(cursor);
        let line_start = rope.line_to_char(line_index);
        let line_end = if line_index + 1 < rope.len_lines() {
            rope.line_to_char(line_index + 1)
        } else {
            len
        };
        let line_text = rope.slice(line_start..line_end).to_string();
        let column = cursor.saturating_sub(line_start);
        let (insert_at, insertion, new_cursor) = if line_text.ends_with('\n') {
            (line_end, line_text.clone(), line_end + column)
        } else {
            // Keep the file's line-ending style when duplicating the last line.
            let terminator =
                if line_index > 0 && rope.line(line_index - 1).to_string().ends_with("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
            (
                line_end,
                format!("{terminator}{line_text}"),
                line_end + terminator.chars().count() + column.min(line_text.chars().count()),
            )
        };
        let change = self.replace(insert_at..insert_at, &insertion);
        self.cursors = vec![CursorState::caret(
            new_cursor.min(self.text.len_chars()),
            true,
        )];
        Some(change)
    }

    pub fn toggle_line_comment(&mut self) -> Option<BufferChange> {
        let rope = self.text.clone();
        let len = rope.len_chars();
        let line_count = rope.len_lines();
        if line_count == 0 {
            return None;
        }
        let mut lines = std::collections::BTreeSet::new();
        for cursor in &self.cursors {
            let start = cursor.start().min(len);
            let end = cursor.end().min(len);
            let start_line = rope.char_to_line(start).min(line_count - 1);
            let mut end_line = rope.char_to_line(end).min(line_count - 1);
            if end > start && end_line > start_line && end == rope.line_to_char(end_line) {
                end_line -= 1;
            }
            for line in start_line..=end_line {
                lines.insert(line);
            }
        }
        if lines.is_empty() {
            return None;
        }
        let line_info = lines
            .iter()
            .map(|&line| {
                let line_start = rope.line_to_char(line);
                let line_text = rope.line(line).to_string();
                let content = line_text.trim_end_matches(['\r', '\n']);
                let indent = content
                    .chars()
                    .take_while(|character| character.is_whitespace())
                    .count();
                let prefix = content.chars().skip(indent).collect::<String>();
                (line, line_start, indent, prefix.starts_with("//"))
            })
            .collect::<Vec<_>>();
        let uncomment = line_info.iter().all(|(_, _, _, commented)| *commented);
        let mut edits = Vec::new();
        for (_, line_start, indent, commented) in line_info {
            if uncomment {
                let line_text = rope.line(rope.char_to_line(line_start)).to_string();
                let content = line_text.trim_end_matches(['\r', '\n']);
                let mut remove_start = line_start + indent.min(content.chars().count());
                let mut remove_len = 2usize;
                let rest = content.chars().skip(indent).collect::<String>();
                // `////` is a decorative separator, not a doc comment.
                let is_doc = rest.starts_with("//!")
                    || (rest.starts_with("///") && !rest.starts_with("////"));
                if is_doc {
                    remove_len = 3;
                    if rest.chars().nth(3) == Some(' ') {
                        remove_len = 4;
                    }
                } else if rest.chars().nth(2) == Some(' ') {
                    remove_len = 3;
                }
                if !commented {
                    continue;
                }
                remove_start = remove_start.min(len);
                let remove_end = (remove_start + remove_len).min(len);
                edits.push((remove_start, remove_end, String::new()));
            } else if !commented {
                edits.push((line_start, line_start, "// ".to_owned()));
            }
        }
        self.apply_prefix_edits(&mut edits)
    }

    fn apply_prefix_edits(&mut self, edits: &mut [(usize, usize, String)]) -> Option<BufferChange> {
        if edits.is_empty() {
            return None;
        }
        edits.sort_by_key(|(start, end, _)| (*start, *end));
        let old_len = self.text.len_chars();
        let mut has_edit = false;
        let mut old_min = usize::MAX;
        let mut old_max = 0usize;
        for (start, end, insertion) in edits.iter() {
            let start = (*start).min(old_len);
            let end = (*end).min(old_len).max(start);
            if end > start || !insertion.is_empty() {
                has_edit = true;
                old_min = old_min.min(start);
                old_max = old_max.max(end);
            }
        }
        if !has_edit {
            return None;
        }
        let map_position = |original: usize| -> usize {
            let original = original.min(old_len);
            let mut position = original;
            let mut delta = 0isize;
            for (start, end, insertion) in edits.iter() {
                let start = (*start).min(old_len);
                let end = (*end).min(old_len).max(start);
                if original < start {
                    break;
                }
                let insert_len = insertion.chars().count() as isize;
                let removed = end.saturating_sub(start) as isize;
                if original >= start && original <= end {
                    position = (start as isize + delta + insert_len).max(0) as usize;
                } else {
                    delta += insert_len - removed;
                    position = (original as isize + delta).max(0) as usize;
                }
            }
            position
        };
        let mut mapped = self.cursors.clone();
        for cursor in &mut mapped {
            cursor.anchor = map_position(cursor.anchor);
            cursor.head = map_position(cursor.head);
        }
        self.undo.push(self.snapshot());
        self.redo.clear();
        for (start, end, insertion) in edits.iter().rev() {
            let start = (*start).min(self.text.len_chars());
            let end = (*end).min(self.text.len_chars()).max(start);
            self.text.remove(start..end);
            self.text.insert(start, insertion);
        }
        self.cursors = mapped;
        self.normalize_cursors();
        let new_len = self.text.len_chars();
        let suffix = old_len.saturating_sub(old_max);
        let new_end_char = new_len.saturating_sub(suffix);
        Some(BufferChange {
            start_char: old_min,
            old_end_char: old_max,
            new_end_char,
        })
    }
}

impl fmt::Display for EditorBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.text, formatter)
    }
}

/// Last line that holds content: the phantom empty line after a final line
/// break (any of ropey's break characters) cannot be moved down into.
fn last_content_line(rope: &ropey::Rope) -> usize {
    let last = rope.len_lines().saturating_sub(1);
    if last > 0 && rope.line(last).len_chars() == 0 {
        last - 1
    } else {
        last
    }
}

fn line_content_chars(line: ropey::RopeSlice<'_>) -> usize {
    let mut chars = line.len_chars();
    if chars > 0 && line.char(chars - 1) == '\n' {
        chars -= 1;
        if chars > 0 && line.char(chars - 1) == '\r' {
            chars -= 1;
        }
    }
    chars
}
