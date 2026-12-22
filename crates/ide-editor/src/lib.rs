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

#[derive(Clone, Debug)]
struct Snapshot {
    text: Rope,
    cursor: usize,
    selection: Option<Range<usize>>,
}

#[derive(Debug)]
pub struct EditorBuffer {
    text: Rope,
    cursor: usize,
    selection: Option<Range<usize>>,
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
            cursor: 0,
            selection: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        self.selection.clone()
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

    pub fn move_cursor(&mut self, char_index: usize, extend_selection: bool) {
        let target = char_index.min(self.text.len_chars());
        if extend_selection {
            let anchor = self.selection.as_ref().map_or(self.cursor, |range| {
                if self.cursor == range.start {
                    range.end
                } else {
                    range.start
                }
            });
            self.selection = (anchor != target).then(|| anchor.min(target)..anchor.max(target));
        } else {
            self.selection = None;
        }
        self.cursor = target;
    }

    pub fn move_horizontal(&mut self, right: bool, extend_selection: bool) {
        let target = if right {
            (self.cursor + 1).min(self.text.len_chars())
        } else {
            self.cursor.saturating_sub(1)
        };
        self.move_cursor(target, extend_selection);
    }

    pub fn move_line_edge(&mut self, end: bool, extend_selection: bool) {
        let line_index = self
            .text
            .char_to_line(self.cursor.min(self.text.len_chars()));
        let line_start = self.text.line_to_char(line_index);
        let target = if end {
            line_start + line_content_chars(self.text.line(line_index))
        } else {
            line_start
        };
        self.move_cursor(target, extend_selection);
    }

    pub fn move_vertical(&mut self, down: bool, extend_selection: bool) {
        let line_index = self
            .text
            .char_to_line(self.cursor.min(self.text.len_chars()));
        let column = self
            .cursor
            .saturating_sub(self.text.line_to_char(line_index));
        let target_line = if down {
            (line_index + 1).min(self.text.len_lines().saturating_sub(1))
        } else {
            line_index.saturating_sub(1)
        };
        let line_start = self.text.line_to_char(target_line);
        let target_column = column.min(line_content_chars(self.text.line(target_line)));
        self.move_cursor(line_start + target_column, extend_selection);
    }

    pub fn replace_selection(&mut self, replacement: &str) -> BufferChange {
        let range = self.selection.clone().unwrap_or(self.cursor..self.cursor);
        self.replace(range, replacement)
    }

    pub fn replace(&mut self, range: Range<usize>, replacement: &str) -> BufferChange {
        let start = range.start.min(self.text.len_chars());
        let end = range.end.min(self.text.len_chars()).max(start);
        self.undo.push(self.snapshot());
        self.redo.clear();
        self.text.remove(start..end);
        self.text.insert(start, replacement);
        let inserted = replacement.chars().count();
        self.cursor = start + inserted;
        self.selection = None;
        BufferChange {
            start_char: start,
            old_end_char: end,
            new_end_char: start + inserted,
        }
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
            cursor: self.cursor,
            selection: self.selection.clone(),
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor;
        self.selection = snapshot.selection;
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
}
