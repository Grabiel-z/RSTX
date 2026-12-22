use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;
use std::{ops::Range, path::Path};

use ropey::Rope;
pub use tree_sitter::InputEdit;
use tree_sitter::{Language, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

const BACKGROUND_PARSE_LINE_THRESHOLD: usize = 2_000;
const BACKGROUND_PARSE_BYTE_THRESHOLD: usize = 100 * 1024;
pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;
pub const LARGE_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const LARGE_LINE_CHARS: usize = 10_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InspectedFile {
    Text { text: String, large_file_mode: bool },
    Binary,
}

pub fn is_binary_prefix(prefix: &[u8]) -> bool {
    if prefix.contains(&0) {
        return true;
    }
    match std::str::from_utf8(prefix) {
        Ok(_) => false,
        Err(error) => error.error_len().is_some(),
    }
}

pub fn has_long_line(text: &str) -> bool {
    text.lines()
        .any(|line| line.chars().count() > LARGE_LINE_CHARS)
}

pub fn large_file_mode(size: u64, text: &str) -> bool {
    size > LARGE_FILE_BYTES || has_long_line(text)
}

pub fn inspect_file(path: &Path) -> std::io::Result<InspectedFile> {
    let size = std::fs::metadata(path)?.len();
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(BINARY_SNIFF_BYTES as u64)
        .read_to_end(&mut bytes)?;
    if is_binary_prefix(&bytes) {
        return Ok(InspectedFile::Binary);
    }
    file.read_to_end(&mut bytes)?;
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(InspectedFile::Binary);
    };
    if text.contains('\0') {
        return Ok(InspectedFile::Binary);
    }
    let large_file_mode = large_file_mode(size, &text);
    Ok(InspectedFile::Text {
        text,
        large_file_mode,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TomlSyntaxError {
    pub range: Range<usize>,
    pub message: String,
}

pub fn validate_toml(source: &str) -> Vec<TomlSyntaxError> {
    taplo::parser::parse(source)
        .errors
        .into_iter()
        .map(|error| TomlSyntaxError {
            range: u32::from(error.range.start()) as usize..u32::from(error.range.end()) as usize,
            message: error.message,
        })
        .collect()
}

pub fn format_toml(source: &str) -> String {
    taplo::formatter::format(source, taplo::formatter::Options::default())
}

pub fn write_file_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination path has no file name",
        )
    })?;
    let temp = parent.join(format!(".{}.rstx.tmp", name.to_string_lossy()));
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        if let Ok(metadata) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&temp, metadata.permissions());
        }
        drop(file);
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BufferChange {
    pub start_char: usize,
    pub old_end_char: usize,
    pub new_end_char: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CursorState {
    anchor: usize,
    head: usize,
    primary: bool,
}

impl CursorState {
    fn caret(position: usize, primary: bool) -> Self {
        Self {
            anchor: position,
            head: position,
            primary,
        }
    }

    fn selection(anchor: usize, head: usize, primary: bool) -> Self {
        Self {
            anchor,
            head,
            primary,
        }
    }

    fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    fn range(&self) -> Option<Range<usize>> {
        (self.anchor != self.head).then(|| self.start()..self.end())
    }
}

#[derive(Clone, Debug)]
struct Snapshot {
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
        if (up && start_line == 0) || (!up && end_line + 1 >= total_lines) {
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
        let had_trailing_newline = region_end > region_start && rope.char(region_end - 1) == '\n';
        let mut lines = (first_affected..=last_affected)
            .map(|index| {
                let line = rope.line(index).to_string();
                line.trim_end_matches(['\r', '\n']).to_owned()
            })
            .collect::<Vec<_>>();
        if up {
            let previous = lines.remove(0);
            lines.push(previous);
        } else {
            let next = lines.pop().expect("affected range has a next line");
            lines.insert(0, next);
        }
        let mut replacement = lines.join("\n");
        if had_trailing_newline {
            replacement.push('\n');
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
            (
                line_end,
                format!("\n{line_text}"),
                line_end + 1 + column.min(line_text.chars().count()),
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
                let after_slashes = content.chars().nth(indent + 2);
                if after_slashes == Some(' ') {
                    remove_len = 3;
                }
                if !commented {
                    continue;
                }
                remove_start = remove_start.min(len);
                let remove_end = (remove_start + remove_len).min(len);
                edits.push((remove_start, remove_end, String::new()));
            } else {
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

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(snapshot);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(snapshot);
        true
    }

    pub fn mark_saved(&mut self) {
        self.saved_text = self.text.clone();
    }

    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        write_file_atomic(path, &self.text.to_string())?;
        self.mark_saved();
        Ok(())
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursors: self.cursors.clone(),
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursors = snapshot.cursors;
        self.normalize_cursors();
    }
}

impl fmt::Display for EditorBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.text, formatter)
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceLanguage {
    Rust,
    Toml,
    PlainText,
}

impl SourceLanguage {
    pub fn from_path(path: &Path) -> Self {
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("rs") => Self::Rust,
            Some("toml") => Self::Toml,
            _ => Self::PlainText,
        }
    }

    fn tree_sitter(self) -> Option<Language> {
        match self {
            Self::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
            Self::Toml => Some(tree_sitter_toml_ng::LANGUAGE.into()),
            Self::PlainText => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenKind {
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    DocComment,
    Todo,
    Fixme,
    Question,
    Emphasis,
    Plain,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

pub struct SyntaxParseJob {
    grammar: Language,
    base_tree: Arc<Tree>,
    edits: Vec<InputEdit>,
    rope: Rope,
}

impl SyntaxParseJob {
    pub fn run(self) -> Option<Arc<Tree>> {
        let mut parser = Parser::new();
        parser.set_language(&self.grammar).ok()?;
        let mut tree = (*self.base_tree).clone();
        for edit in &self.edits {
            tree.edit(edit);
        }
        let source = self.rope.to_string();
        parser.parse(source, Some(&tree)).map(Arc::new)
    }
}

pub fn should_parse_in_background(rope: &Rope) -> bool {
    rope.len_lines() > BACKGROUND_PARSE_LINE_THRESHOLD
        || rope.len_bytes() > BACKGROUND_PARSE_BYTE_THRESHOLD
}

pub fn input_edit_for_change(old: &Rope, new: &Rope, change: &BufferChange) -> InputEdit {
    let old_chars = old.len_chars();
    let start_char = change.start_char.min(old_chars);
    let old_end_char = change.old_end_char.min(old_chars).max(start_char);
    let new_chars = new.len_chars();
    let new_start_char = start_char.min(new_chars);
    let new_end_char = change.new_end_char.min(new_chars).max(new_start_char);
    let start_byte = old.char_to_byte(start_char);
    let start_line = old.char_to_line(start_char);
    let start_position = Point::new(start_line, start_byte - old.line_to_byte(start_line));
    let old_end_byte = old.char_to_byte(old_end_char);
    let old_end_line = old.char_to_line(old_end_char);
    let old_end_position = Point::new(old_end_line, old_end_byte - old.line_to_byte(old_end_line));
    let new_end_byte = new.char_to_byte(new_end_char);
    let new_end_line = new.char_to_line(new_end_char);
    let new_end_position = Point::new(new_end_line, new_end_byte - new.line_to_byte(new_end_line));
    InputEdit {
        start_byte,
        old_end_byte,
        new_end_byte,
        start_position,
        old_end_position,
        new_end_position,
    }
}

pub struct SyntaxDocument {
    parser: Parser,
    tree: Option<Arc<Tree>>,
    language: SourceLanguage,
    query: Option<Query>,
}

impl SyntaxDocument {
    pub fn new(language: SourceLanguage, text: &str) -> Result<Self, tree_sitter::LanguageError> {
        let mut parser = Parser::new();
        let grammar = language.tree_sitter();
        if let Some(grammar) = &grammar {
            parser.set_language(grammar)?;
        }
        let tree = grammar
            .as_ref()
            .and_then(|_| parser.parse(text, None))
            .map(Arc::new);
        let query = grammar
            .as_ref()
            .and_then(|grammar| Query::new(grammar, "_ @token").ok());
        Ok(Self {
            parser,
            tree,
            language,
            query,
        })
    }

    pub fn update(&mut self, old_text: &str, new_text: &str, change: &BufferChange) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let (start_byte, start_position) = byte_and_point_for_char(old_text, change.start_char);
        let old_end_byte = advance_byte(
            old_text,
            start_byte,
            change.old_end_char.saturating_sub(change.start_char),
        );
        let old_end_position = advance_point(
            start_position,
            old_text.get(start_byte..old_end_byte).unwrap_or_default(),
        );
        let new_end_byte = advance_byte(
            new_text,
            start_byte,
            change.new_end_char.saturating_sub(change.start_char),
        );
        let new_end_position = advance_point(
            start_position,
            new_text.get(start_byte..new_end_byte).unwrap_or_default(),
        );
        let edit = InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position,
        };
        let mut edited = (*tree).clone();
        edited.edit(&edit);
        self.tree = self.parser.parse(new_text, Some(&edited)).map(Arc::new);
    }

    pub fn update_with_edit(&mut self, new_rope: &Rope, edit: &InputEdit) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let mut edited = (*tree).clone();
        edited.edit(edit);
        let source = new_rope.to_string();
        self.tree = self.parser.parse(source, Some(&edited)).map(Arc::new);
    }

    pub fn update_rope(&mut self, old_rope: &Rope, new_rope: &Rope, change: &BufferChange) {
        let edit = input_edit_for_change(old_rope, new_rope, change);
        self.update_with_edit(new_rope, &edit);
    }

    pub fn has_tree(&self) -> bool {
        self.tree.is_some()
    }

    pub fn replace_tree(&mut self, tree: Arc<Tree>) {
        self.tree = Some(tree);
    }

    pub fn prepare_background_parse(
        &self,
        edits: Vec<InputEdit>,
        rope: Rope,
    ) -> Option<SyntaxParseJob> {
        let grammar = self.language.tree_sitter()?;
        let base_tree = self.tree.as_ref()?.clone();
        Some(SyntaxParseJob {
            grammar,
            base_tree,
            edits,
            rope,
        })
    }

    pub fn spans(&self, text: &str) -> Vec<SyntaxSpan> {
        self.spans_in_range(text, 0..text.len())
    }

    pub fn spans_in_range(&self, text: &str, range: Range<usize>) -> Vec<SyntaxSpan> {
        let rope = Rope::from_str(text);
        self.highlight_byte_range(&rope, range)
    }

    pub fn spans_in_rope_range(&self, rope: &Rope, range: Range<usize>) -> Vec<SyntaxSpan> {
        self.highlight_byte_range(rope, range)
    }

    pub fn highlight_byte_range(&self, source: &Rope, byte_range: Range<usize>) -> Vec<SyntaxSpan> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        let Some(query) = self.query.as_ref() else {
            return Vec::new();
        };
        let source_len = source.len_bytes();
        let start = byte_range.start.min(source_len);
        let end = byte_range.end.min(source_len);
        if start >= end {
            return Vec::new();
        }
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(start..end);
        let comment_style = |node_range: Range<usize>| {
            let node_end = node_range.end.min(source_len);
            let node_start = node_range.start.min(node_end);
            comment_kind(&source.byte_slice(node_start..node_end).to_string())
        };
        let mut spans = Vec::new();
        let mut matches = cursor.matches(query, tree.root_node(), |node: tree_sitter::Node| {
            let node_range = node.byte_range();
            let node_end = node_range.end.min(source_len);
            let node_start = node_range.start.min(node_end);
            std::iter::once(source.byte_slice(node_start..node_end).to_string())
        });
        while let Some(matched) = matches.next() {
            for capture in matched.captures() {
                let node = capture.node;
                let Some(kind) = span_kind_for_node(node, self.language, &comment_style) else {
                    continue;
                };
                let node_range = node.byte_range();
                let clipped_start = node_range.start.max(start);
                let clipped_end = node_range.end.min(end);
                if clipped_start < clipped_end {
                    spans.push(SyntaxSpan {
                        range: clipped_start..clipped_end,
                        kind,
                    });
                }
            }
        }
        spans.sort_by_key(|span| (span.range.start, span.range.end));
        spans.dedup();
        spans
    }

    pub fn highlight_line_range(
        &self,
        buffer: &EditorBuffer,
        line_range: Range<usize>,
    ) -> Vec<SyntaxSpan> {
        let line_count = buffer.line_count();
        let start_line = line_range.start.min(line_count);
        let end_line = line_range.end.min(line_count);
        if start_line >= end_line || line_count == 0 {
            return Vec::new();
        }
        let rope = buffer.text();
        let start_byte = rope.line_to_byte(start_line);
        let end_byte = if end_line >= line_count {
            rope.len_bytes()
        } else {
            rope.line_to_byte(end_line)
        };
        self.highlight_byte_range(rope, start_byte..end_byte)
    }

    pub fn fold_ranges(&self) -> Vec<FoldRange> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        let mut ranges = Vec::new();
        collect_fold_ranges(tree.root_node(), &mut ranges);
        ranges.sort_by_key(|range| (range.start_line, range.end_line));
        ranges.dedup();
        ranges
    }

    /// Returns a flat outline of declarations for the Goto Symbol fallback.
    pub fn outline_symbols(&self, source: &str) -> Vec<OutlineSymbol> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        let mut symbols = Vec::new();
        collect_outline_symbols(tree.root_node(), source.as_bytes(), &mut symbols);
        symbols.sort_by_key(|symbol| (symbol.line, symbol.name.clone()));
        symbols
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutlineSymbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
}

fn collect_outline_symbols(
    node: tree_sitter::Node<'_>,
    source: &[u8],
    symbols: &mut Vec<OutlineSymbol>,
) {
    let kind = match node.kind() {
        "function_item" => Some("fn"),
        "struct_item" => Some("struct"),
        "enum_item" => Some("enum"),
        "trait_item" => Some("trait"),
        "impl_item" => Some("impl"),
        "mod_item" => Some("mod"),
        "const_item" => Some("const"),
        "static_item" => Some("static"),
        "type_item" => Some("type"),
        _ => None,
    };
    if let Some(kind) = kind {
        let name_node = node
            .child_by_field_name("name")
            .or_else(|| node.child_by_field_name("type"));
        if let Some(name_node) = name_node
            && let Ok(name) = name_node.utf8_text(source)
            && !name.is_empty()
        {
            symbols.push(OutlineSymbol {
                name: name.to_owned(),
                kind: kind.to_owned(),
                line: node.start_position().row,
            });
        }
    }
    for index in 0..node.child_count() {
        if let Some(child) = node.child(index) {
            collect_outline_symbols(child, source, symbols);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FoldRange {
    pub start_line: usize,
    pub end_line: usize,
}

impl FoldRange {
    pub fn hidden_lines(self) -> Range<usize> {
        (self.start_line + 1)..(self.end_line + 1)
    }

    pub fn contains_line(self, line: usize) -> bool {
        (self.start_line + 1..=self.end_line).contains(&line)
    }
}

fn collect_fold_ranges(node: tree_sitter::Node<'_>, ranges: &mut Vec<FoldRange>) {
    let foldable = matches!(
        node.kind(),
        "function_item"
            | "impl_item"
            | "struct_item"
            | "enum_item"
            | "match_expression"
            | "use_declaration"
            | "block"
            | "mod_item"
            | "trait_item"
    );
    if foldable {
        let start_line = node.start_position().row;
        let end_line = node.end_position().row;
        if end_line > start_line {
            ranges.push(FoldRange {
                start_line,
                end_line,
            });
        }
    }
    for index in 0..node.child_count() {
        if let Some(child) = node.child(index) {
            collect_fold_ranges(child, ranges);
        }
    }
}

pub fn hidden_line_ranges(
    ranges: &[FoldRange],
    folded_starts: &std::collections::HashSet<usize>,
) -> Vec<Range<usize>> {
    let mut hidden = ranges
        .iter()
        .copied()
        .filter(|range| folded_starts.contains(&range.start_line))
        .map(FoldRange::hidden_lines)
        .filter(|range| !range.is_empty())
        .collect::<Vec<_>>();
    hidden.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in hidden {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

pub fn fold_range_for_line(ranges: &[FoldRange], line: usize) -> Option<FoldRange> {
    ranges
        .iter()
        .copied()
        .filter(|range| range.start_line == line)
        .max_by_key(|range| range.end_line)
}

pub fn visible_line_count(total_lines: usize, hidden: &[Range<usize>]) -> usize {
    let hidden_count = hidden
        .iter()
        .map(|range| {
            let start = range.start.min(total_lines);
            let end = range.end.min(total_lines);
            end.saturating_sub(start)
        })
        .sum::<usize>();
    total_lines.saturating_sub(hidden_count)
}

pub fn visible_to_actual_line(visible_index: usize, hidden: &[Range<usize>]) -> usize {
    let mut actual = visible_index;
    for range in hidden {
        if actual >= range.start {
            actual += range.end.saturating_sub(range.start);
        } else {
            break;
        }
    }
    actual
}

pub fn actual_to_visible_line(actual_line: usize, hidden: &[Range<usize>]) -> usize {
    let mut hidden_before = 0usize;
    for range in hidden {
        if actual_line >= range.end {
            hidden_before += range.end.saturating_sub(range.start);
        } else if actual_line >= range.start {
            return range.start.saturating_sub(1).saturating_sub(hidden_before);
        } else {
            break;
        }
    }
    actual_line.saturating_sub(hidden_before)
}

fn byte_and_point_for_char(text: &str, char_index: usize) -> (usize, Point) {
    let mut byte = 0usize;
    let mut row = 0usize;
    let mut column = 0usize;
    for (index, character) in text.chars().enumerate() {
        if index >= char_index {
            break;
        }
        let length = character.len_utf8();
        byte += length;
        if character == '\n' {
            row += 1;
            column = 0;
        } else {
            column += length;
        }
    }
    (byte, Point::new(row, column))
}

fn advance_byte(text: &str, start_byte: usize, chars: usize) -> usize {
    if chars == 0 {
        return start_byte.min(text.len());
    }
    let Some(rest) = text.get(start_byte..) else {
        return text.len();
    };
    rest.char_indices()
        .nth(chars)
        .map_or(text.len(), |(offset, _)| start_byte + offset)
}

fn advance_point(start: Point, text: &str) -> Point {
    let mut row = start.row;
    let mut column = start.column;
    for character in text.chars() {
        if character == '\n' {
            row += 1;
            column = 0;
        } else {
            column += character.len_utf8();
        }
    }
    Point::new(row, column)
}

fn span_kind_for_node(
    node: tree_sitter::Node<'_>,
    language: SourceLanguage,
    comment_style: &dyn Fn(Range<usize>) -> TokenKind,
) -> Option<TokenKind> {
    let kind = node.kind();
    let is_function_name = kind == "identifier"
        && node.parent().is_some_and(|parent| {
            parent.kind() == "function_item"
                && parent
                    .child_by_field_name("name")
                    .is_some_and(|name| name.id() == node.id())
        });
    match kind {
        "line_comment" | "block_comment" => Some(comment_style(node.byte_range())),
        "string_literal" | "raw_string_literal" | "string" | "quoted_string" => {
            Some(TokenKind::String)
        }
        "integer_literal" | "float_literal" | "integer" | "float" => Some(TokenKind::Number),
        "type_identifier" | "primitive_type" | "type" => Some(TokenKind::Type),
        _ if is_function_name => Some(TokenKind::Function),
        "let" | "fn" | "struct" | "enum" | "impl" | "mod" | "pub" | "use" | "trait" | "const"
        | "static" | "mut" | "async" | "await" | "return" | "if" | "else" | "match" | "for"
        | "while" | "loop" | "in" | "where" => Some(TokenKind::Keyword),
        _ if language == SourceLanguage::Toml && (kind.contains("key") || kind == "bare_key") => {
            Some(TokenKind::Type)
        }
        _ => None,
    }
}

fn comment_kind(comment: &str) -> TokenKind {
    let trimmed = comment.trim_start();
    if trimmed.starts_with("//!") || trimmed.starts_with("///") || trimmed.starts_with("/*!") {
        TokenKind::DocComment
    } else if trimmed.starts_with("// TODO:") || trimmed.starts_with("/* TODO:") {
        TokenKind::Todo
    } else if trimmed.starts_with("// FIXME:") || trimmed.starts_with("/* FIXME:") {
        TokenKind::Fixme
    } else if trimmed.starts_with("// ?") || trimmed.starts_with("/* ?") {
        TokenKind::Question
    } else if trimmed.starts_with("// *") || trimmed.starts_with("/* *") {
        TokenKind::Emphasis
    } else {
        TokenKind::Comment
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EditorBuffer, InspectedFile, LARGE_FILE_BYTES, LARGE_LINE_CHARS, SourceLanguage,
        SyntaxDocument, TokenKind, format_toml, inspect_file, is_binary_prefix, large_file_mode,
        validate_toml,
    };
    use std::path::Path;

    #[test]
    fn rope_buffer_inserts_and_deletes_unicode_safely() {
        let mut buffer = EditorBuffer::new("a🦀b");
        buffer.move_cursor(2, false);
        buffer.replace_selection("!");
        assert_eq!(buffer.to_string(), "a🦀!b");
        buffer.replace(1..2, "");
        assert_eq!(buffer.to_string(), "a!b");
    }

    #[test]
    fn undo_redo_restores_text_and_cursor_state() {
        let mut buffer = EditorBuffer::new("abc");
        buffer.move_cursor(3, false);
        buffer.replace_selection("d");
        assert_eq!(buffer.to_string(), "abcd");
        assert!(buffer.undo());
        assert_eq!(buffer.to_string(), "abc");
        assert!(buffer.redo());
        assert_eq!(buffer.to_string(), "abcd");
    }

    #[test]
    fn save_is_atomic_and_leaves_no_temp_files() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("rustlangide-atomic-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create test directory");
        let path = dir.join("demo.rs");
        std::fs::write(&path, "fn old() {}\n").expect("write initial file");
        let mut buffer = EditorBuffer::new("fn new() {}\n");
        buffer.replace(0..0, "// top\n");
        buffer.save(&path).expect("save file");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read saved file"),
            buffer.to_string()
        );
        assert!(!buffer.is_modified());
        let leftovers = std::fs::read_dir(&dir)
            .expect("read test directory")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect::<Vec<_>>();
        assert!(leftovers.is_empty(), "orphan temp files: {leftovers:?}");
        std::fs::remove_dir_all(dir).expect("remove test directory");
    }

    #[test]
    fn background_parse_job_matches_sync_incremental_update() {
        let before = "fn alpha() {}\n";
        let after = "fn bravo() {}\n";
        let change = super::BufferChange {
            start_char: 3,
            old_end_char: 8,
            new_end_char: 8,
        };
        let old_rope = ropey::Rope::from_str(before);
        let new_rope = ropey::Rope::from_str(after);
        let edit = super::input_edit_for_change(&old_rope, &new_rope, &change);
        let syntax = SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
        assert!(!super::should_parse_in_background(&old_rope));
        assert!(super::should_parse_in_background(&ropey::Rope::from_str(
            &"line\n".repeat(2_001)
        )));
        assert!(super::should_parse_in_background(&ropey::Rope::from_str(
            &"x".repeat(100 * 1024 + 1)
        )));
        let job = syntax
            .prepare_background_parse(vec![edit], new_rope.clone())
            .expect("background parse job");
        let tree = job.run().expect("background tree");
        let mut background =
            SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
        background.replace_tree(tree);
        let mut synchronous =
            SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
        synchronous.update_rope(&old_rope, &new_rope, &change);
        assert_eq!(background.spans(after), synchronous.spans(after));
        assert!(background.spans(after).iter().any(|span| {
            span.kind == TokenKind::Function && &after[span.range.clone()] == "bravo"
        }));
    }

    #[test]
    fn detects_binary_files_from_prefix_or_invalid_utf8() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("rustlangide-binary-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create test directory");
        let nul_path = dir.join("nul.bin");
        std::fs::write(&nul_path, b"abc\0def").expect("write nul file");
        assert_eq!(
            inspect_file(&nul_path).expect("inspect nul file"),
            InspectedFile::Binary
        );
        let invalid_path = dir.join("invalid.bin");
        std::fs::write(&invalid_path, [0xff, 0xfe, 0xfd]).expect("write invalid utf8 file");
        assert_eq!(
            inspect_file(&invalid_path).expect("inspect invalid file"),
            InspectedFile::Binary
        );
        assert!(is_binary_prefix(b"hello\0world"));
        assert!(!is_binary_prefix("hola🦀".as_bytes()));
        assert!(!is_binary_prefix(&[b'a', 0xc3]));
        std::fs::remove_dir_all(dir).expect("remove test directory");
    }

    #[test]
    fn detects_large_files_and_minified_lines() {
        use std::io::Write;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("rustlangide-large-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create test directory");
        let long_line = "x".repeat(LARGE_LINE_CHARS + 1);
        assert!(large_file_mode(10, &long_line));
        assert!(!large_file_mode(10, &"x".repeat(LARGE_LINE_CHARS)));
        assert!(large_file_mode(LARGE_FILE_BYTES + 1, "small"));
        assert!(!large_file_mode(LARGE_FILE_BYTES, "small"));
        let minified_path = dir.join("minified.js");
        std::fs::write(&minified_path, &long_line).expect("write minified file");
        assert_eq!(
            inspect_file(&minified_path).expect("inspect minified file"),
            InspectedFile::Text {
                text: long_line,
                large_file_mode: true,
            }
        );
        let large_path = dir.join("large.txt");
        let mut file = std::fs::File::create(&large_path).expect("create large file");
        let chunk = vec![b'a'; 64 * 1024];
        let mut remaining = LARGE_FILE_BYTES + 1;
        while remaining > 0 {
            let take = remaining.min(chunk.len() as u64) as usize;
            file.write_all(&chunk[..take]).expect("write large file");
            remaining -= take as u64;
        }
        drop(file);
        match inspect_file(&large_path).expect("inspect large file") {
            InspectedFile::Text {
                large_file_mode, ..
            } => assert!(large_file_mode),
            InspectedFile::Binary => panic!("large text file was classified as binary"),
        }
        let small_path = dir.join("small.rs");
        std::fs::write(&small_path, "fn main() {}\n").expect("write small file");
        assert_eq!(
            inspect_file(&small_path).expect("inspect small file"),
            InspectedFile::Text {
                text: "fn main() {}\n".to_owned(),
                large_file_mode: false,
            }
        );
        std::fs::remove_dir_all(dir).expect("remove test directory");
    }

    #[test]
    fn save_persists_buffer_and_clears_modified_state() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rustlangide-editor-{}-{}.rs",
            std::process::id(),
            nonce
        ));
        let mut buffer = EditorBuffer::new("fn saved() {}\n");
        buffer.replace(0..0, "// written\n");
        assert!(buffer.is_modified());
        buffer.save(&path).expect("save file");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read file"),
            buffer.to_string()
        );
        assert!(!buffer.is_modified());
        std::fs::remove_file(path).expect("remove test file");
    }

    #[test]
    fn cursor_moves_by_line_without_losing_column() {
        let mut buffer = EditorBuffer::new("abc\nx\n1234");
        buffer.move_cursor(2, false);
        buffer.move_vertical(true, false);
        assert_eq!(buffer.cursor(), 5);
        buffer.move_vertical(true, false);
        assert_eq!(buffer.cursor(), 7);
        buffer.move_line_edge(false, false);
        assert_eq!(buffer.cursor(), 6);
        buffer.move_line_edge(true, false);
        assert_eq!(buffer.cursor(), 10);
    }

    #[test]
    fn detects_better_comment_markers() {
        let source =
            "//! docs\n/// item\n// TODO: work\n// FIXME: bug\n// ? check\n// * note\n// plain";
        let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
        let kinds = syntax
            .spans(source)
            .into_iter()
            .map(|span| span.kind)
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                TokenKind::DocComment,
                TokenKind::DocComment,
                TokenKind::Todo,
                TokenKind::Fixme,
                TokenKind::Question,
                TokenKind::Emphasis,
                TokenKind::Comment,
            ]
        );
    }

    #[test]
    fn incremental_edit_updates_syntax_tree() {
        let before = "fn alpha() {}";
        let after = "fn bravo() {}";
        let mut syntax = SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
        syntax.update(
            before,
            after,
            &super::BufferChange {
                start_char: 3,
                old_end_char: 8,
                new_end_char: 8,
            },
        );
        assert!(syntax.spans(after).iter().any(|span| {
            span.kind == TokenKind::Function && &after[span.range.clone()] == "bravo"
        }));
    }

    #[test]
    fn spans_in_range_matches_full_spans_sorted() {
        let source = "fn alpha() -> i32 {\n    let value = 42;\n    // TODO: demo\n    value\n}\n\nfn beta() {\n    println!(\"hi\");\n}\n";
        let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
        let all = syntax.spans(source);
        assert!(
            all.windows(2)
                .all(|pair| pair[0].range.start < pair[1].range.start)
        );
        let rope = ropey::Rope::from_str(source);
        let start = rope.line_to_byte(1);
        let end = rope.line_to_byte(5);
        let expected = all
            .iter()
            .filter(|span| span.range.start < end && span.range.end > start)
            .cloned()
            .collect::<Vec<_>>();
        assert!(!expected.is_empty());
        assert_eq!(syntax.spans_in_range(source, start..end), expected);
        assert_eq!(syntax.spans_in_rope_range(&rope, start..end), expected);
    }

    #[test]
    fn highlight_line_range_only_returns_spans_inside_requested_range() {
        let mut source = String::new();
        for index in 0..600 {
            source.push_str(&format!(
                "fn bloque_{index}(x: i64) -> i64 {{\n    let valor = x + {index};\n    println!(\"valor {{}}\", valor);\n    valor\n}}\n\n"
            ));
        }
        let syntax = SyntaxDocument::new(SourceLanguage::Rust, &source).expect("Rust grammar");
        let buffer = EditorBuffer::new(&source);
        let line_range = 450..520;
        let spans = syntax.highlight_line_range(&buffer, line_range.clone());
        let all_spans = syntax.spans(&source);
        let rope = buffer.text();
        let start_byte = rope.line_to_byte(line_range.start);
        let end_byte = rope.line_to_byte(line_range.end);
        assert!(!spans.is_empty());
        assert!(spans.len() < all_spans.len());
        assert!(spans.iter().all(|span| {
            span.range.start >= start_byte
                && span.range.end <= end_byte
                && span.range.start < span.range.end
        }));
        assert!(spans.iter().any(|span| span.kind == TokenKind::Keyword));
    }

    #[test]
    fn multiline_tokens_crossing_viewport_are_clipped_and_colored() {
        let comment_source = "fn antes() {}\n/*\nlinea dos\nlinea tres\n*/\nfn despues() {}\n";
        let comment_syntax =
            SyntaxDocument::new(SourceLanguage::Rust, comment_source).expect("Rust grammar");
        let comment_buffer = EditorBuffer::new(comment_source);
        let comment_rope = comment_buffer.text();
        let start_byte = comment_rope.line_to_byte(2);
        let end_byte = comment_rope.line_to_byte(4);
        let comment_spans = comment_syntax.highlight_line_range(&comment_buffer, 2..4);
        assert!(comment_spans.iter().all(|span| {
            span.range.start >= start_byte
                && span.range.end <= end_byte
                && span.range.start < span.range.end
        }));
        let comment = comment_spans
            .iter()
            .find(|span| span.kind == TokenKind::Comment)
            .expect("block comment span inside viewport");
        assert_eq!(comment.range, start_byte..end_byte);

        let raw_source = "fn antes() {}\nconst TEXTO: &str = r#\"inicio\nlinea dos\nlinea tres\n\"#;\nfn despues() {}\n";
        let raw_syntax =
            SyntaxDocument::new(SourceLanguage::Rust, raw_source).expect("Rust grammar");
        let raw_buffer = EditorBuffer::new(raw_source);
        let raw_rope = raw_buffer.text();
        let start_byte = raw_rope.line_to_byte(2);
        let end_byte = raw_rope.line_to_byte(4);
        let raw_spans = raw_syntax.highlight_line_range(&raw_buffer, 2..4);
        assert!(raw_spans.iter().all(|span| {
            span.range.start >= start_byte
                && span.range.end <= end_byte
                && span.range.start < span.range.end
        }));
        let string = raw_spans
            .iter()
            .find(|span| span.kind == TokenKind::String)
            .expect("raw string span inside viewport");
        assert_eq!(string.range, start_byte..end_byte);
    }

    #[test]
    fn selects_toml_parser_from_file_extension() {
        assert_eq!(
            SourceLanguage::from_path(Path::new("Cargo.toml")),
            SourceLanguage::Toml
        );
        let source = "[package]\nname = \"rustlangide\"\n";
        let syntax = SyntaxDocument::new(SourceLanguage::Toml, source).expect("TOML grammar");
        assert!(
            syntax
                .spans(source)
                .iter()
                .any(|span| span.kind == TokenKind::String)
        );
    }

    #[test]
    fn taplo_formats_and_reports_toml_syntax_errors() {
        assert_eq!(
            format_toml("[package]\nname='demo'\nversion='0.1.0'"),
            "[package]\nname = 'demo'\nversion = '0.1.0'\n"
        );
        let errors = validate_toml("[package\nname = 'demo'\n");
        assert!(!errors.is_empty());
        assert!(!errors[0].message.is_empty());
    }

    #[test]
    fn multi_cursor_selects_next_matches_edits_and_undoes_together() {
        let mut buffer = EditorBuffer::new("foo bar foo baz foo");
        assert!(buffer.select_word_or_next_occurrence());
        assert_eq!(buffer.selection(), Some(0..3));
        assert!(buffer.select_word_or_next_occurrence());
        assert_eq!(buffer.cursor_count(), 2);
        assert!(buffer.select_word_or_next_occurrence());
        assert_eq!(buffer.cursor_count(), 3);
        assert_eq!(buffer.select_word_or_next_occurrence(), false);
        assert_eq!(buffer.selected_text().as_deref(), Some("foo\nfoo\nfoo"));
        buffer.replace_selection("qux");
        assert_eq!(buffer.to_string(), "qux bar qux baz qux");
        assert_eq!(buffer.cursor_positions(), vec![3, 11, 19]);
        assert!(buffer.undo());
        assert_eq!(buffer.to_string(), "foo bar foo baz foo");
        assert_eq!(buffer.cursor_count(), 3);
    }

    #[test]
    fn restore_cursors_recreates_multi_cursor_positions() {
        let mut buffer = EditorBuffer::new("alpha beta gamma");
        buffer.restore_cursors(&[12, 0, 5], 5);
        assert_eq!(buffer.cursor_count(), 3);
        assert_eq!(buffer.cursor_positions(), vec![0, 5, 12]);
        assert_eq!(buffer.cursor(), 5);
        buffer.restore_cursors(&[], 4);
        assert_eq!(buffer.cursor_count(), 1);
        assert_eq!(buffer.cursor(), 4);
    }

    #[test]
    fn multi_cursor_merges_duplicate_and_overlapping_cursors() {
        let mut buffer = EditorBuffer::new("alpha beta gamma");
        buffer.add_cursor(2);
        buffer.add_cursor(2);
        assert_eq!(buffer.cursor_count(), 2);
        buffer.toggle_cursor_at(2);
        assert_eq!(buffer.cursor_count(), 1);
        buffer.move_cursor(0, false);
        buffer.move_cursor(5, true);
        buffer.toggle_cursor_at(2);
        assert_eq!(buffer.cursor_count(), 1);
        assert_eq!(buffer.selection(), Some(0..5));
        buffer.move_cursor(10, false);
        buffer.add_cursor(15);
        assert_eq!(buffer.cursor_count(), 2);
        buffer.toggle_cursor_at(15);
        assert_eq!(buffer.cursor_count(), 1);
        buffer.add_cursor(15);
        assert!(buffer.collapse_cursors());
        assert_eq!(buffer.cursor_count(), 1);
        assert_eq!(buffer.cursor(), 10);
    }

    #[test]
    fn multi_cursor_typing_backspace_and_delete_apply_to_all_cursors() {
        let mut buffer = EditorBuffer::new("a b");
        buffer.move_cursor(3, false);
        buffer.add_cursor(1);
        buffer.replace_selection("x");
        assert_eq!(buffer.to_string(), "ax bx");
        assert_eq!(buffer.cursor_positions(), vec![2, 5]);
        buffer.backspace();
        assert_eq!(buffer.to_string(), "a b");
        assert_eq!(buffer.cursor_positions(), vec![1, 3]);
        assert!(buffer.undo());
        assert_eq!(buffer.to_string(), "ax bx");

        let mut delete = EditorBuffer::new("abcd");
        delete.move_cursor(0, false);
        delete.add_cursor(2);
        delete.delete_forward();
        assert_eq!(delete.to_string(), "bd");
        assert_eq!(delete.cursor_positions(), vec![0, 1]);
        delete.replace_selection("!");
        assert_eq!(delete.to_string(), "!b!d");
    }

    #[test]
    fn auto_pairs_insert_skip_backspace_and_wrap_selections() {
        let mut buffer = EditorBuffer::new("");
        buffer.type_character("(");
        assert_eq!(buffer.to_string(), "()");
        assert_eq!(buffer.cursor(), 1);
        buffer.type_character(")");
        assert_eq!(buffer.to_string(), "()");
        assert_eq!(buffer.cursor(), 2);
        buffer.type_character("{");
        assert_eq!(buffer.to_string(), "(){}");
        assert_eq!(buffer.cursor(), 3);
        buffer.backspace();
        assert_eq!(buffer.to_string(), "()");

        let mut quotes = EditorBuffer::new("");
        quotes.type_character("\"");
        assert_eq!(quotes.to_string(), "\"\"");
        quotes.type_character("\"");
        assert_eq!(quotes.to_string(), "\"\"");
        assert_eq!(quotes.cursor(), 2);

        let mut wrapped = EditorBuffer::new("hello");
        wrapped.move_cursor(0, false);
        wrapped.move_cursor(5, true);
        wrapped.type_character("(");
        assert_eq!(wrapped.to_string(), "(hello)");
        assert_eq!(wrapped.selection(), Some(1..6));
        wrapped.type_character("\"");
        assert_eq!(wrapped.to_string(), "(\"hello\")");
        assert_eq!(wrapped.selection(), Some(2..7));
    }

    #[test]
    fn line_actions_move_and_duplicate_lines_and_selections() {
        let mut buffer = EditorBuffer::new("one\ntwo\nthree\n");
        buffer.move_cursor(5, false);
        let change = buffer.move_lines(true).expect("line moves up");
        assert_eq!(buffer.to_string(), "two\none\nthree\n");
        assert_eq!(change.start_char, 0);
        assert_eq!(buffer.cursor(), 1);
        buffer.move_lines(false).expect("line moves down");
        assert_eq!(buffer.to_string(), "one\ntwo\nthree\n");
        assert_eq!(buffer.cursor(), 5);

        let mut duplicate = EditorBuffer::new("abc\ndef");
        duplicate.move_cursor(1, false);
        duplicate
            .duplicate_line_or_selection()
            .expect("duplicate line");
        assert_eq!(duplicate.to_string(), "abc\nabc\ndef");
        assert_eq!(duplicate.cursor(), 5);

        let mut last = EditorBuffer::new("abc");
        last.move_cursor(1, false);
        last.duplicate_line_or_selection()
            .expect("duplicate last line");
        assert_eq!(last.to_string(), "abc\nabc");
        assert_eq!(last.cursor(), 5);

        let mut selection = EditorBuffer::new("hello world");
        selection.move_cursor(0, false);
        selection.move_cursor(5, true);
        selection
            .duplicate_line_or_selection()
            .expect("duplicate selection");
        assert_eq!(selection.to_string(), "hellohello world");
        assert_eq!(selection.selection(), Some(5..10));
    }

    #[test]
    fn toggle_line_comment_comments_and_uncomments_with_cursor_mapping() {
        let mut buffer = EditorBuffer::new("fn main() {\n    let x = 1;\n}");
        buffer.move_cursor(0, false);
        buffer.move_cursor(26, true);
        let change = buffer.toggle_line_comment().expect("comment lines");
        assert_eq!(buffer.to_string(), "// fn main() {\n//     let x = 1;\n}");
        assert_eq!(change.start_char, 0);
        assert_eq!(change.old_end_char, 12);
        assert_eq!(change.new_end_char, 18);
        assert_eq!(buffer.selection(), Some(3..32));
        buffer.toggle_line_comment().expect("uncomment lines");
        assert_eq!(buffer.to_string(), "fn main() {\n    let x = 1;\n}");
        assert_eq!(buffer.selection(), Some(0..26));
        assert!(buffer.undo());
        assert_eq!(buffer.to_string(), "// fn main() {\n//     let x = 1;\n}");
    }

    #[test]
    fn tree_sitter_outline_lists_rust_declarations() {
        let source = "struct Data {\n    value: i32,\n}\n\nimpl Data {\n    fn method(&self) {\n        let _ = self.value;\n    }\n}\n\nfn free() {}\n";
        let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
        let symbols = syntax.outline_symbols(source);
        assert!(symbols.contains(&super::OutlineSymbol {
            name: "Data".to_owned(),
            kind: "struct".to_owned(),
            line: 0,
        }));
        assert!(symbols.contains(&super::OutlineSymbol {
            name: "Data".to_owned(),
            kind: "impl".to_owned(),
            line: 4,
        }));
        assert!(symbols.contains(&super::OutlineSymbol {
            name: "method".to_owned(),
            kind: "fn".to_owned(),
            line: 5,
        }));
        assert!(symbols.contains(&super::OutlineSymbol {
            name: "free".to_owned(),
            kind: "fn".to_owned(),
            line: 10,
        }));
    }

    #[test]
    fn tree_sitter_folds_rust_blocks_and_maps_visible_lines() {
        let source = "fn alpha() {\n    let x = 1;\n}\n\nstruct Data {\n    value: i32,\n}\n\nenum Mode {\n    On,\n}\n\nimpl Data {\n    fn method(&self) {\n        match self.value {\n            0 => {},\n            _ => {},\n        }\n    }\n}\n\nuse std::{\n    collections::HashMap,\n    fs,\n};\n";
        let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
        let ranges = syntax.fold_ranges();
        assert!(ranges.contains(&super::FoldRange {
            start_line: 0,
            end_line: 2
        }));
        assert!(ranges.contains(&super::FoldRange {
            start_line: 4,
            end_line: 6
        }));
        assert!(ranges.contains(&super::FoldRange {
            start_line: 8,
            end_line: 10
        }));
        assert!(ranges.contains(&super::FoldRange {
            start_line: 12,
            end_line: 19
        }));
        assert!(ranges.contains(&super::FoldRange {
            start_line: 13,
            end_line: 18
        }));
        assert!(ranges.contains(&super::FoldRange {
            start_line: 14,
            end_line: 17
        }));
        assert!(ranges.contains(&super::FoldRange {
            start_line: 21,
            end_line: 24
        }));
        assert!(ranges.iter().all(|range| range.end_line > range.start_line));

        let fold = super::fold_range_for_line(&ranges, 0).expect("fold at function");
        assert_eq!(fold.start_line, 0);
        assert_eq!(fold.end_line, 2);
        let mut folded = std::collections::HashSet::<usize>::new();
        folded.insert(0usize);
        let hidden = super::hidden_line_ranges(&ranges, &folded);
        assert_eq!(hidden, vec![1..3]);
        assert_eq!(super::visible_line_count(6, &hidden), 4);
        let visible = (0..4)
            .map(|index| super::visible_to_actual_line(index, &hidden))
            .collect::<Vec<_>>();
        assert_eq!(visible, vec![0, 3, 4, 5]);
        assert_eq!(super::actual_to_visible_line(0, &hidden), 0);
        assert_eq!(super::actual_to_visible_line(2, &hidden), 0);
        assert_eq!(super::actual_to_visible_line(3, &hidden), 1);
        assert_eq!(super::actual_to_visible_line(5, &hidden), 3);
    }
}
