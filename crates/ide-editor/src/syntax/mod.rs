use super::*;

mod folding;

pub use folding::*;

const BACKGROUND_PARSE_LINE_THRESHOLD: usize = 2_000;
const BACKGROUND_PARSE_BYTE_THRESHOLD: usize = 100 * 1024;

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
    Variable,
    Parameter,
    Property,
    Macro,
    Module,
    Method,
    Lifetime,
    Attribute,
}

/// Semantic token modifiers from the language server legend, mapped to the
/// modifiers the editor can distinguish visually.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SemanticModifiers(u16);

impl SemanticModifiers {
    pub const ASYNC: Self = Self(1 << 0);
    pub const UNSAFE: Self = Self(1 << 1);
    pub const MUTABLE: Self = Self(1 << 2);
    pub const PUBLIC: Self = Self(1 << 3);
    pub const STATIC: Self = Self(1 << 4);
    pub const READONLY: Self = Self(1 << 5);
    pub const DEPRECATED: Self = Self(1 << 6);
    pub const DECLARATION: Self = Self(1 << 7);
    pub const DEFAULT_LIBRARY: Self = Self(1 << 8);
    pub const DOCUMENTATION: Self = Self(1 << 9);

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn from_names(names: &[String]) -> Self {
        let mut modifiers = Self::empty();
        for name in names {
            modifiers = modifiers.union(match name.as_str() {
                "async" => Self::ASYNC,
                "unsafe" => Self::UNSAFE,
                "mutable" | "modification" => Self::MUTABLE,
                "public" => Self::PUBLIC,
                "static" => Self::STATIC,
                "readonly" => Self::READONLY,
                "deprecated" => Self::DEPRECATED,
                "declaration" => Self::DECLARATION,
                "defaultLibrary" => Self::DEFAULT_LIBRARY,
                "documentation" => Self::DOCUMENTATION,
                _ => Self::empty(),
            });
        }
        modifiers
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
    pub modifiers: SemanticModifiers,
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
                        modifiers: SemanticModifiers::empty(),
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

/// Combines syntax (Tree-sitter) spans with semantic spans. Semantic spans
/// take precedence and base spans are split so no two output spans overlap.
pub fn merge_syntax_spans(base: &[SyntaxSpan], semantic: &[SyntaxSpan]) -> Vec<SyntaxSpan> {
    if semantic.is_empty() {
        return base.to_vec();
    }
    let mut boundaries = Vec::with_capacity((base.len() + semantic.len()) * 2);
    for span in base.iter().chain(semantic.iter()) {
        if span.range.start < span.range.end {
            boundaries.push(span.range.start);
            boundaries.push(span.range.end);
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    // Sweep each span set once in start order instead of rescanning it for
    // every boundary interval: highlighting stays cheap on large files while
    // preserving the "last started span wins" precedence for nested captures.
    let mut semantic_spans = semantic.iter().collect::<Vec<_>>();
    semantic_spans.sort_by_key(|span| span.range.start);
    let mut base_spans = base.iter().collect::<Vec<_>>();
    base_spans.sort_by_key(|span| span.range.start);
    let mut semantic_active = ActiveSpans::default();
    let mut base_active = ActiveSpans::default();

    let mut merged: Vec<SyntaxSpan> = Vec::new();
    for pair in boundaries.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }
        let covering = semantic_active
            .covering(&semantic_spans, start, end)
            .or_else(|| base_active.covering(&base_spans, start, end));
        let Some(covering) = covering else {
            continue;
        };
        if let Some(last) = merged.last_mut()
            && last.range.end == start
            && last.kind == covering.kind
            && last.modifiers == covering.modifiers
        {
            last.range.end = end;
        } else {
            merged.push(SyntaxSpan {
                range: start..end,
                kind: covering.kind,
                modifiers: covering.modifiers,
            });
        }
    }
    merged
}

/// Sliding window of spans that start at or before the current interval.
#[derive(Default)]
struct ActiveSpans<'a> {
    active: Vec<&'a SyntaxSpan>,
    next: usize,
}

impl<'a> ActiveSpans<'a> {
    fn covering(
        &mut self,
        spans: &[&'a SyntaxSpan],
        start: usize,
        end: usize,
    ) -> Option<&'a SyntaxSpan> {
        while let Some(span) = spans.get(self.next) {
            if span.range.start > start {
                break;
            }
            self.active.push(span);
            self.next += 1;
        }
        self.active.retain(|span| span.range.end > start);
        self.active
            .iter()
            .rev()
            .find(|span| span.range.end >= end)
            .copied()
    }
}
