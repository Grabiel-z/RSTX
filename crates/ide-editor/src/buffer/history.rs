use super::*;

impl EditorBuffer {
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

    pub(crate) fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursors: self.cursors.clone(),
        }
    }

    pub(crate) fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursors = snapshot.cursors;
        self.normalize_cursors();
    }
}
