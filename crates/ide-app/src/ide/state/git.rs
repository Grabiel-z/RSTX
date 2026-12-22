use super::*;

/// Git-owned state: gutter markers and blame for the current line.
#[derive(Default)]
pub(crate) struct GitState {
    pub(crate) gutter: HashMap<PathBuf, Vec<(usize, ide_git::GutterMark)>>,
    pub(crate) line_blame: Option<(PathBuf, usize, String)>,
}
