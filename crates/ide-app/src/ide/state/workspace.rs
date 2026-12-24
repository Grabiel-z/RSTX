use super::*;

#[derive(Clone, Debug)]
pub(crate) struct TreeEntry {
    pub(crate) path: PathBuf,
    pub(crate) relative: PathBuf,
    pub(crate) is_dir: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct SearchResult {
    pub(crate) path: PathBuf,
    pub(crate) line: usize,
    pub(crate) text: String,
}

/// Workspace-owned state: root path, explorer tree, open tabs and search.
pub(crate) struct WorkspaceState {
    pub(crate) root: PathBuf,
    pub(crate) entries: Vec<TreeEntry>,
    pub(crate) collapsed: HashSet<PathBuf>,
    pub(crate) tabs: Vec<OpenDocument>,
    pub(crate) loading: bool,
    pub(crate) pending_line: Option<(PathBuf, usize)>,
    pub(crate) pending_character: Option<usize>,
    pub(crate) search_results: Vec<SearchResult>,
    pub(crate) search_generation: u64,
    pub(crate) search_cancel: Arc<AtomicBool>,
    pub(crate) recent: Vec<PathBuf>,
    /// Whether the user authorized destructive operations in this workspace.
    pub(crate) trusted: bool,
}

impl WorkspaceState {
    pub(crate) fn new(root: PathBuf, recent: Vec<PathBuf>) -> Self {
        let trusted = is_workspace_trusted(&root);
        Self {
            root,
            entries: Vec::new(),
            collapsed: HashSet::new(),
            tabs: Vec::new(),
            loading: true,
            pending_line: None,
            pending_character: None,
            search_results: Vec::new(),
            search_generation: 0,
            search_cancel: Arc::new(AtomicBool::new(false)),
            recent,
            trusted,
        }
    }
}
