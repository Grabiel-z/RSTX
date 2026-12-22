use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CursorState {
    pub(crate) anchor: usize,
    pub(crate) head: usize,
    pub(crate) primary: bool,
}

impl CursorState {
    pub(crate) fn caret(position: usize, primary: bool) -> Self {
        Self {
            anchor: position,
            head: position,
            primary,
        }
    }

    pub(crate) fn selection(anchor: usize, head: usize, primary: bool) -> Self {
        Self {
            anchor,
            head,
            primary,
        }
    }

    pub(crate) fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub(crate) fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub(crate) fn range(&self) -> Option<Range<usize>> {
        (self.anchor != self.head).then(|| self.start()..self.end())
    }
}
