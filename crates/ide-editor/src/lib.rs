use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;
use std::{ops::Range, path::Path};

use ropey::Rope;
pub use tree_sitter::InputEdit;
use tree_sitter::{Language, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

mod buffer;
mod files;
mod insight;
mod syntax;
mod toml;

#[cfg(test)]
mod tests;

pub use buffer::{BufferChange, EditorBuffer};
pub use files::*;
pub use insight::{
    CrateRoot, ImplSummary, ModuleNode, ModuleStatus, TraitEntry, WorkspaceAnalysis,
    analyze_workspace, impl_summary_at,
};
pub use syntax::{
    FoldRange, OutlineSymbol, SemanticModifiers, SourceLanguage, SyntaxDocument, SyntaxParseJob,
    SyntaxSpan, TokenKind, actual_to_visible_line, fold_range_for_line, hidden_line_ranges,
    input_edit_for_change, merge_syntax_spans, should_parse_in_background, visible_line_count,
    visible_to_actual_line,
};
pub use toml::{TomlSyntaxError, format_toml, validate_toml};
