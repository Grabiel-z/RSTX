use super::*;

/// Which SCM section is focused in the Source Control panel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum GitSection {
    #[default]
    Changes,
    History,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingDiscard {
    pub(crate) path: PathBuf,
    pub(crate) untracked: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct GitDiffView {
    pub(crate) title: String,
    pub(crate) path: Option<PathBuf>,
    pub(crate) text: String,
    pub(crate) error: Option<String>,
}

/// Git-owned state: gutter/blame plus the Source Control panel model.
pub(crate) struct GitState {
    pub(crate) gutter: HashMap<PathBuf, Vec<(usize, ide_git::GutterMark)>>,
    pub(crate) line_blame: Option<(PathBuf, usize, String)>,
    pub(crate) status: Option<ide_git::RepoStatus>,
    pub(crate) branches: Vec<ide_git::BranchInfo>,
    pub(crate) history: Vec<ide_git::CommitInfo>,
    pub(crate) history_limit: usize,
    pub(crate) section: GitSection,
    pub(crate) selected_file: Option<(PathBuf, bool)>,
    pub(crate) diff: Option<GitDiffView>,
    pub(crate) diff_generation: u64,
    pub(crate) selected_commit: Option<ide_git::CommitDetail>,
    pub(crate) commit_message: String,
    pub(crate) new_branch_name: String,
    pub(crate) pending_discard: Option<PendingDiscard>,
    pub(crate) busy: bool,
    pub(crate) refreshing: bool,
    pub(crate) pending_refresh: bool,
    pub(crate) refresh_immediate: bool,
    pub(crate) debounce_scheduled: bool,
    pub(crate) last_refresh: Option<std::time::Instant>,
    pub(crate) error: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) last_commit: Option<String>,
}

impl Default for GitState {
    fn default() -> Self {
        Self {
            gutter: HashMap::new(),
            line_blame: None,
            status: None,
            branches: Vec::new(),
            history: Vec::new(),
            history_limit: 50,
            section: GitSection::Changes,
            selected_file: None,
            diff: None,
            diff_generation: 0,
            selected_commit: None,
            commit_message: String::new(),
            new_branch_name: String::new(),
            pending_discard: None,
            busy: false,
            refreshing: false,
            pending_refresh: false,
            refresh_immediate: false,
            debounce_scheduled: false,
            last_refresh: None,
            error: None,
            message: None,
            last_commit: None,
        }
    }
}

impl GitState {
    pub(crate) fn branch_label(&self) -> String {
        let Some(status) = &self.status else {
            return String::new();
        };
        if !status.is_repository {
            return String::new();
        }
        if status.detached {
            let short = status
                .head
                .as_deref()
                .map(|head| head.chars().take(7).collect::<String>())
                .unwrap_or_else(|| "?".to_owned());
            return format!("HEAD@{short}");
        }
        status.branch.clone().unwrap_or_default()
    }

    pub(crate) fn selected_diff_for(&self, path: &Path, staged: bool) -> bool {
        self.selected_file
            .as_ref()
            .is_some_and(|(selected, selected_staged)| {
                selected == path && *selected_staged == staged
            })
    }

    pub(crate) fn clear_file_selection(&mut self) {
        self.selected_file = None;
        self.diff = None;
        self.diff_generation = self.diff_generation.wrapping_add(1);
    }

    pub(crate) fn clear_stale_selection(&mut self) {
        let previous = self.selected_file.clone();
        let still_exists = match (&self.status, &previous) {
            (Some(status), Some((path, staged))) => status.files.iter().any(|entry| {
                &entry.path == path
                    && if *staged {
                        entry.staged()
                    } else {
                        entry.unstaged()
                    }
            }),
            _ => false,
        };
        if !still_exists {
            self.selected_file = None;
            self.diff = None;
            self.diff_generation = self.diff_generation.wrapping_add(1);
        }
    }
}

/// Breakpoints persisted per project under `.rstx/breakpoints.json`.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredBreakpoints {
    #[serde(default)]
    pub(crate) files:
        std::collections::BTreeMap<String, std::collections::BTreeMap<u32, Breakpoint>>,
}
