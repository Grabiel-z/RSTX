use super::*;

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

pub(crate) fn collect_fold_ranges(node: tree_sitter::Node<'_>, ranges: &mut Vec<FoldRange>) {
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
