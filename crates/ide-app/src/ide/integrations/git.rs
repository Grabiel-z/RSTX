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
}
