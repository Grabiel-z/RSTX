use super::*;

impl RustIde {
    pub(crate) fn request_git_gutter(
        &mut self,
        path: PathBuf,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.root.clone();
        let task_path = path.clone();
        let task =
            cx.background_spawn(async move { ide_git::git_gutter(&workspace, &task_path, &text) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                if ide.workspace.tabs.iter().any(|tab| tab.path == path) {
                    match result {
                        Ok(marks) => {
                            ide.git.gutter.insert(path, marks);
                        }
                        Err(_) => {
                            ide.git.gutter.remove(&path);
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn request_blame(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if tab.safe_mode() {
            return;
        }
        let path = tab.path.clone();
        let workspace = self.workspace.root.clone();
        let blame_path = path.clone();
        let task =
            cx.background_spawn(
                async move { ide_git::blame_line(&workspace, &blame_path, line + 1) },
            );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                if ide.active_document().is_some_and(|tab| {
                    tab.path == path && tab.buffer.text().char_to_line(tab.buffer.cursor()) == line
                }) {
                    ide.git.line_blame = result.ok().flatten().map(|blame| {
                        (
                            path,
                            line,
                            format!(
                                "{} · {} · {}",
                                blame.author, blame.relative_time, blame.commit_summary
                            ),
                        )
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn open_source_control(&mut self, cx: &mut Context<Self>) {
        self.ui.panel_open = true;
        self.ui.panel_tab = PanelTab::SourceControl;
        self.ui.panel_input = None;
        self.terminal.focused = false;
        self.request_git_refresh(true, cx);
        cx.notify();
    }

    /// Coalesced background refresh of branch, status and history. `immediate`
    /// skips the debounce delay for explicit user actions.
    pub(crate) fn request_git_refresh(&mut self, immediate: bool, cx: &mut Context<Self>) {
        if self.git.refreshing {
            self.git.pending_refresh = true;
            self.git.refresh_immediate |= immediate;
            return;
        }
        if !immediate
            && let Some(last) = self.git.last_refresh
            && last.elapsed() < std::time::Duration::from_millis(150)
        {
            if !self.git.debounce_scheduled {
                self.git.debounce_scheduled = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(150))
                        .await;
                    this.update(cx, |ide, cx| {
                        ide.git.debounce_scheduled = false;
                        ide.request_git_refresh(false, cx);
                    })
                    .ok();
                })
                .detach();
            }
            return;
        }
        let root = self.workspace.root.clone();
        let limit = self.git.history_limit;
        self.git.refreshing = true;
        let task = cx.background_spawn(async move {
            let status = ide_git::status(&root);
            if !status.is_repository {
                return (root, status, Vec::new(), Vec::new());
            }
            let branches = ide_git::branches(&root).unwrap_or_default();
            let history = ide_git::history(&root, limit, 0).unwrap_or_default();
            (root, status, branches, history)
        });
        cx.spawn(async move |this, cx| {
            let (root, status, branches, history) = task.await;
            this.update(cx, |ide, cx| {
                ide.git.refreshing = false;
                if ide.workspace.root != root {
                    if ide.git.pending_refresh {
                        let immediate = ide.git.refresh_immediate;
                        ide.git.pending_refresh = false;
                        ide.git.refresh_immediate = false;
                        ide.request_git_refresh(immediate, cx);
                    }
                    cx.notify();
                    return;
                }
                ide.git.last_refresh = Some(std::time::Instant::now());
                ide.git.status = Some(status.clone());
                ide.git.branches = branches;
                ide.git.history = history;
                ide.git.error = if status.is_repository {
                    None
                } else {
                    status.error.clone()
                };
                if status.is_repository {
                    // Drop views whose files disappeared after staging/commit.
                    ide.git.clear_stale_selection();
                    if let Some((path, staged)) = ide.git.selected_file.clone() {
                        ide.request_git_diff_file(path, staged, cx);
                    }
                    if let Some(commit) = ide
                        .git
                        .selected_commit
                        .as_ref()
                        .and_then(|detail| detail.info.as_ref())
                        .map(|info| info.id.clone())
                    {
                        ide.request_commit_detail(commit, cx);
                    }
                } else {
                    ide.git.clear_file_selection();
                }
                if ide.git.pending_refresh {
                    let immediate = ide.git.refresh_immediate;
                    ide.git.pending_refresh = false;
                    ide.git.refresh_immediate = false;
                    ide.request_git_refresh(immediate, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn git_mutation(
        &mut self,
        cx: &mut Context<Self>,
        operation: impl FnOnce(&Path) -> ide_git::GitResult<Option<String>> + Send + 'static,
    ) {
        if self.git.busy {
            return;
        }
        let root = self.workspace.root.clone();
        self.git.busy = true;
        self.git.error = None;
        self.git.message = None;
        let task = cx.background_spawn(async move {
            let result = operation(&root).map_err(|error| error.to_string());
            (root, result)
        });
        cx.spawn(async move |this, cx| {
            let (root, result) = task.await;
            this.update(cx, |ide, cx| {
                ide.git.busy = false;
                if ide.workspace.root != root {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(message) => {
                        if let Some(message) = message {
                            ide.git.message = Some(message);
                        }
                        ide.request_git_refresh(true, cx);
                        ide.refresh_git_gutter(cx);
                    }
                    Err(error) => {
                        ide.git.error = Some(error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn refresh_git_gutter(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if tab.safe_mode() || tab.binary {
            return;
        }
        let path = tab.path.clone();
        let text = tab.buffer.to_string();
        self.request_git_gutter(path, text, cx);
    }

    fn reload_discarded_document(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(index) = self.workspace.tabs.iter().position(|tab| tab.path == path) else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let old_rope = self.workspace.tabs[index].buffer.text().clone();
        let chars = old_rope.len_chars();
        let change = self.workspace.tabs[index].buffer.replace(0..chars, &text);
        self.finish_tab_edit(index, &old_rope, &change, cx);
        if let Some(tab) = self.workspace.tabs.get_mut(index) {
            tab.buffer.mark_saved();
        }
    }

    fn git_root(&self) -> PathBuf {
        self.git
            .status
            .as_ref()
            .filter(|status| status.is_repository && !status.root.as_os_str().is_empty())
            .map(|status| status.root.clone())
            .unwrap_or_else(|| self.workspace.root.clone())
    }

    pub(crate) fn git_select_file(&mut self, path: PathBuf, staged: bool, cx: &mut Context<Self>) {
        self.git.section = GitSection::Changes;
        self.request_git_diff_file(path, staged, cx);
    }

    fn request_git_diff_file(&mut self, path: PathBuf, staged: bool, cx: &mut Context<Self>) {
        let root = self.git_root();
        let generation = self.git.diff_generation.wrapping_add(1);
        self.git.diff_generation = generation;
        self.git.selected_file = Some((path.clone(), staged));
        let label = if staged {
            self.preferences.i18n.t("git.diff.staged").to_owned()
        } else {
            self.preferences.i18n.t("git.diff.unstaged").to_owned()
        };
        let title = format!("{} · {label}", path.display());
        self.git.diff = Some(GitDiffView {
            title: title.clone(),
            path: Some(path.clone()),
            text: String::new(),
            error: None,
        });
        let task_root = root.clone();
        let task_path = path.clone();
        let task = cx.background_spawn(async move {
            ide_git::diff_file(&task_root, &task_path, staged).map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                if ide.git.diff_generation != generation
                    || ide.git.selected_file.as_ref() != Some(&(path.clone(), staged))
                {
                    return;
                }
                ide.git.diff = Some(GitDiffView {
                    title,
                    path: Some(path),
                    text: result.as_ref().cloned().unwrap_or_default(),
                    error: result.err(),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn git_select_commit(&mut self, id: String, cx: &mut Context<Self>) {
        self.git.section = GitSection::History;
        self.request_commit_detail(id, cx);
    }

    fn request_commit_detail(&mut self, id: String, cx: &mut Context<Self>) {
        let root = self.git_root();
        let task = cx.background_spawn(async move {
            ide_git::commit_detail(&root, &id).map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok(detail) => {
                        ide.git.selected_commit = Some(detail);
                        ide.git.error = None;
                    }
                    Err(error) => {
                        ide.git.error = Some(error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn git_stage_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.git_mutation(cx, move |root| {
            ide_git::stage_path(root, &path)?;
            Ok(None)
        });
    }

    pub(crate) fn git_unstage_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.git_mutation(cx, move |root| {
            ide_git::unstage_path(root, &path)?;
            Ok(None)
        });
    }

    pub(crate) fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        self.git_mutation(cx, move |root| {
            ide_git::stage_all(root)?;
            Ok(None)
        });
    }

    pub(crate) fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        self.git_mutation(cx, move |root| {
            ide_git::unstage_all(root)?;
            Ok(None)
        });
    }

    pub(crate) fn git_request_discard(
        &mut self,
        path: PathBuf,
        untracked: bool,
        cx: &mut Context<Self>,
    ) {
        self.git.pending_discard = Some(PendingDiscard { path, untracked });
        cx.notify();
    }

    pub(crate) fn git_cancel_discard(&mut self, cx: &mut Context<Self>) {
        self.git.pending_discard = None;
        cx.notify();
    }

    pub(crate) fn git_confirm_discard(&mut self, cx: &mut Context<Self>) {
        if self.git.busy {
            return;
        }
        let Some(pending) = self.git.pending_discard.take() else {
            return;
        };
        self.git.busy = true;
        let root = self.git_root();
        let absolute = root.join(&pending.path);
        let path = pending.path.clone();
        let untracked = pending.untracked;
        let task_root = root.clone();
        let task = cx.background_spawn(async move {
            let result = if untracked {
                ide_git::delete_untracked(&task_root, &path)
            } else {
                ide_git::discard_unstaged(&task_root, &path)
            };
            result.map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                ide.git.busy = false;
                if ide.workspace.root != root {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(()) => {
                        if !untracked {
                            ide.reload_discarded_document(&absolute, cx);
                        }
                        ide.git.message = Some(
                            ide.preferences
                                .i18n
                                .t(if untracked {
                                    "git.deleted"
                                } else {
                                    "git.discarded"
                                })
                                .to_owned(),
                        );
                        ide.request_git_refresh(true, cx);
                        ide.refresh_git_gutter(cx);
                    }
                    Err(error) => ide.git.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn git_commit(&mut self, cx: &mut Context<Self>) {
        if self.git.busy {
            return;
        }
        let message = self.git.commit_message.trim().to_owned();
        if message.is_empty() {
            self.git.error = Some(
                self.preferences
                    .i18n
                    .t("git.error.empty_message")
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        let root = self.workspace.root.clone();
        self.git.busy = true;
        self.git.error = None;
        self.git.message = None;
        let task = cx.background_spawn(async move {
            let result = ide_git::commit(&root, &message);
            (root, result)
        });
        cx.spawn(async move |this, cx| {
            let (root, result) = task.await;
            this.update(cx, |ide, cx| {
                ide.git.busy = false;
                if ide.workspace.root != root {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(hash) => {
                        ide.git.commit_message.clear();
                        ide.git.last_commit = Some(hash.clone());
                        ide.git.message = Some(format!(
                            "{} {hash}",
                            ide.preferences.i18n.t("git.committed")
                        ));
                        ide.request_git_refresh(true, cx);
                        ide.refresh_git_gutter(cx);
                    }
                    Err(error) => {
                        ide.git.error = Some(error.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn git_create_branch(&mut self, cx: &mut Context<Self>) {
        let name = self.git.new_branch_name.trim().to_owned();
        if name.is_empty() {
            self.git.error = Some(self.preferences.i18n.t("git.error.empty_branch").to_owned());
            cx.notify();
            return;
        }
        let root = self.workspace.root.clone();
        self.git.busy = true;
        self.git.error = None;
        let task = cx.background_spawn(async move {
            let result = ide_git::create_branch(&root, &name);
            (root, result)
        });
        cx.spawn(async move |this, cx| {
            let (root, result) = task.await;
            this.update(cx, |ide, cx| {
                ide.git.busy = false;
                if ide.workspace.root != root {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(()) => {
                        ide.git.new_branch_name.clear();
                        ide.git.message =
                            Some(ide.preferences.i18n.t("git.branch_created").to_owned());
                        ide.request_git_refresh(true, cx);
                    }
                    Err(error) => ide.git.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn git_checkout_branch(&mut self, name: String, cx: &mut Context<Self>) {
        if self.git.busy {
            return;
        }
        let root = self.workspace.root.clone();
        self.git.busy = true;
        self.git.error = None;
        self.git.message = None;
        let task = cx.background_spawn(async move {
            let result = ide_git::checkout_branch(&root, &name);
            (root, result)
        });
        cx.spawn(async move |this, cx| {
            let (root, result) = task.await;
            this.update(cx, |ide, cx| {
                ide.git.busy = false;
                if ide.workspace.root != root {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(()) => {
                        ide.git.message =
                            Some(ide.preferences.i18n.t("git.branch_checked_out").to_owned());
                        ide.request_git_refresh(true, cx);
                        ide.refresh_git_gutter(cx);
                    }
                    Err(error) => ide.git.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn git_panel_input_char(&mut self, input: PanelInput, character: char) {
        match input {
            PanelInput::GitCommitMessage => self.git.commit_message.push(character),
            PanelInput::GitBranchName => self.git.new_branch_name.push(character),
            _ => {}
        }
    }

    pub(crate) fn git_panel_input_backspace(&mut self, input: PanelInput) {
        match input {
            PanelInput::GitCommitMessage => {
                self.git.commit_message.pop();
            }
            PanelInput::GitBranchName => {
                self.git.new_branch_name.pop();
            }
            _ => {}
        }
    }

    pub(crate) fn finish_git_panel_input(&mut self, _input: PanelInput, _cx: &mut Context<Self>) {}
}
