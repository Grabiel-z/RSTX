use super::*;

impl RustIde {
    pub(crate) fn toggle_fold(&mut self, tab_index: usize, line: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.workspace.tabs.get_mut(tab_index) else {
            return;
        };
        tab.ensure_fold_ranges();
        if !tab
            .fold_ranges
            .iter()
            .any(|range| range.start_line == line && range.end_line > range.start_line)
        {
            return;
        }
        if !tab.folded_lines.remove(&line) {
            tab.folded_lines.insert(line);
        }
        cx.notify();
    }
}
