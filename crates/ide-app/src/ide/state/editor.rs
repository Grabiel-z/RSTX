use super::*;

pub(crate) const HIGHLIGHT_CACHE_MARGIN_LINES: usize = 50;

pub(crate) struct HighlightCache {
    pub(crate) revision: u64,
    pub(crate) line_range: Range<usize>,
    pub(crate) spans: Vec<SyntaxSpan>,
}

pub(crate) const LINE_CACHE_LIMIT: usize = 256;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct LineCacheKey {
    pub(crate) path: PathBuf,
    pub(crate) revision: u64,
    pub(crate) font_size_bits: u32,
    pub(crate) selections: Vec<(usize, usize)>,
    pub(crate) theme: u64,
    pub(crate) annotations: u64,
}

#[derive(Clone)]
pub(crate) struct CachedLine {
    pub(crate) text: SharedString,
    pub(crate) runs: Vec<TextRun>,
    pub(crate) line_start: usize,
    pub(crate) line_end: usize,
}

#[derive(Default)]
pub(crate) struct LineCache {
    pub(crate) key: Option<LineCacheKey>,
    pub(crate) entries: HashMap<usize, CachedLine>,
    pub(crate) order: VecDeque<usize>,
}

impl LineCache {
    pub(crate) fn prepare(&mut self, key: LineCacheKey) {
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.entries.clear();
            self.order.clear();
        }
    }

    pub(crate) fn get(&self, line_index: usize) -> Option<CachedLine> {
        self.entries.get(&line_index).cloned()
    }

    pub(crate) fn insert(&mut self, line_index: usize, line: CachedLine) {
        if !self.entries.contains_key(&line_index) {
            while self.entries.len() >= LINE_CACHE_LIMIT {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&oldest);
            }
            self.order.push_back(line_index);
        }
        self.entries.insert(line_index, line);
    }

    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.entries.clear();
        self.order.clear();
    }
}

pub(crate) struct OpenDocument {
    pub(crate) path: PathBuf,
    pub(crate) buffer: EditorBuffer,
    pub(crate) syntax: SyntaxDocument,
    pub(crate) revision: u64,
    pub(crate) syntax_version: u64,
    pub(crate) pending_syntax_edits: Vec<ide_editor::InputEdit>,
    pub(crate) syntax_pending: bool,
    pub(crate) binary: bool,
    pub(crate) large_file_mode: bool,
    pub(crate) highlight_cache: HighlightCache,
    pub(crate) last_lsp_change: Option<(ide_lsp::Range, String)>,
    pub(crate) fold_ranges: Vec<FoldRange>,
    pub(crate) fold_version: u64,
    pub(crate) folded_lines: HashSet<usize>,
}

impl OpenDocument {
    pub(crate) fn new(
        path: PathBuf,
        buffer: EditorBuffer,
        syntax: SyntaxDocument,
        binary: bool,
        large_file_mode: bool,
    ) -> Self {
        Self {
            path,
            buffer,
            syntax,
            revision: 0,
            syntax_version: 0,
            pending_syntax_edits: Vec::new(),
            syntax_pending: false,
            binary,
            large_file_mode,
            highlight_cache: HighlightCache {
                revision: 0,
                line_range: 0..0,
                spans: Vec::new(),
            },
            last_lsp_change: None,
            fold_ranges: Vec::new(),
            fold_version: u64::MAX,
            folded_lines: HashSet::new(),
        }
    }

    pub(crate) fn ensure_fold_ranges(&mut self) {
        if self.fold_version == self.syntax_version {
            return;
        }
        self.fold_ranges = self.syntax.fold_ranges();
        self.fold_version = self.syntax_version;
        let fold_ranges = &self.fold_ranges;
        self.folded_lines.retain(|line| {
            fold_ranges
                .iter()
                .any(|range| range.start_line == *line && range.end_line > range.start_line)
        });
    }

    pub(crate) fn safe_mode(&self) -> bool {
        self.binary || self.large_file_mode
    }

    pub(crate) fn lsp_enabled(&self) -> bool {
        !self.safe_mode()
    }

    pub(crate) fn record_edit(&mut self, old_rope: &Rope, change: &BufferChange) -> bool {
        self.revision = self.revision.wrapping_add(1);
        self.folded_lines.clear();
        let new_rope = self.buffer.text().clone();
        let edit = ide_editor::input_edit_for_change(old_rope, &new_rope, change);
        self.last_lsp_change = self
            .lsp_enabled()
            .then(|| lsp_change_for_ropes(old_rope, &new_rope, change));
        let should_background = self.syntax.has_tree()
            && (ide_editor::should_parse_in_background(&new_rope)
                || self.syntax_pending
                || !self.pending_syntax_edits.is_empty());
        if should_background {
            self.pending_syntax_edits.push(edit);
            return !self.syntax_pending;
        }
        self.syntax.update_with_edit(&new_rope, &edit);
        self.syntax_version = self.revision;
        self.invalidate_highlight_cache();
        false
    }

    pub(crate) fn invalidate_highlight_cache(&mut self) {
        self.highlight_cache.line_range = 0..0;
        self.highlight_cache.spans.clear();
    }

    pub(crate) fn highlight_spans(&mut self, visible_range: Range<usize>) -> Vec<SyntaxSpan> {
        if self.safe_mode() {
            return Vec::new();
        }
        let line_count = self.buffer.line_count();
        if visible_range.start >= visible_range.end || line_count == 0 {
            return Vec::new();
        }
        let cache_start = visible_range
            .start
            .min(line_count)
            .saturating_sub(HIGHLIGHT_CACHE_MARGIN_LINES);
        let cache_end = visible_range
            .end
            .min(line_count)
            .saturating_add(HIGHLIGHT_CACHE_MARGIN_LINES)
            .min(line_count);
        let cache_is_valid = self.highlight_cache.revision == self.revision
            && self.highlight_cache.line_range.start <= cache_start
            && self.highlight_cache.line_range.end >= cache_end;
        if !cache_is_valid {
            let spans = self
                .syntax
                .highlight_line_range(&self.buffer, cache_start..cache_end);
            self.highlight_cache = HighlightCache {
                revision: self.revision,
                line_range: cache_start..cache_end,
                spans,
            };
        }
        self.highlight_cache.spans.clone()
    }
}

/// Editor-owned visual state: active tab, split view, scroll handles and the
/// render line cache.
pub(crate) struct EditorState {
    pub(crate) active: Option<usize>,
    pub(crate) selecting: bool,
    pub(crate) split_view: bool,
    pub(crate) split_active: bool,
    pub(crate) split_tab: Option<usize>,
    pub(crate) split_scroll: UniformListScrollHandle,
    pub(crate) editor_scroll: UniformListScrollHandle,
    pub(crate) line_cache: RefCell<LineCache>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            active: None,
            selecting: false,
            split_view: false,
            split_active: false,
            split_tab: None,
            split_scroll: UniformListScrollHandle::new(),
            editor_scroll: UniformListScrollHandle::new(),
            line_cache: RefCell::new(LineCache::default()),
        }
    }
}
