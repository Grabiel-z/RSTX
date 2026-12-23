use super::*;

mod documents;
mod explorer;

pub(crate) use explorer::*;

impl RustIde {
    fn scroll_line_at(&self, handle: &UniformListScrollHandle) -> usize {
        let line_height = (self.preferences.font_size * 1.7).round().max(1.0);
        ((-f32::from(handle.0.borrow().base_handle.offset().y)) / line_height).max(0.0) as usize
    }

    pub(crate) fn capture_document_scrolls(&mut self) {
        let active_handle = if self.editor.split_view && self.editor.split_active {
            &self.editor.split_scroll
        } else {
            &self.editor.editor_scroll
        };
        let active_line = self.scroll_line_at(active_handle);
        if let Some(index) = self.editor.active
            && let Some(tab) = self.workspace.tabs.get_mut(index)
        {
            tab.scroll_line = active_line;
        }
        if self.editor.split_view {
            let split_handle = if self.editor.split_active {
                &self.editor.editor_scroll
            } else {
                &self.editor.split_scroll
            };
            let split_line = self.scroll_line_at(split_handle);
            if let Some(index) = self.editor.split_tab
                && let Some(tab) = self.workspace.tabs.get_mut(index)
            {
                tab.scroll_line = split_line;
            }
        }
    }

    pub(crate) fn restore_document_scrolls(&self) {
        if let Some(index) = self.editor.active
            && let Some(tab) = self.workspace.tabs.get(index)
        {
            let handle = if self.editor.split_view && self.editor.split_active {
                &self.editor.split_scroll
            } else {
                &self.editor.editor_scroll
            };
            handle.scroll_to_item_strict(tab.scroll_line, ScrollStrategy::Top);
        }
        if self.editor.split_view
            && let Some(index) = self.editor.split_tab
            && let Some(tab) = self.workspace.tabs.get(index)
        {
            let handle = if self.editor.split_active {
                &self.editor.editor_scroll
            } else {
                &self.editor.split_scroll
            };
            handle.scroll_to_item_strict(tab.scroll_line, ScrollStrategy::Top);
        }
    }

    pub(crate) fn activate_document_tab(&mut self, index: usize) {
        if index >= self.workspace.tabs.len() {
            return;
        }
        self.capture_document_scrolls();
        if self.editor.active != Some(index)
            && self.editor.split_view
            && (self.editor.split_active || self.editor.split_tab == Some(index))
        {
            self.editor.split_tab = self.editor.active;
        }
        self.editor.active = Some(index);
        self.restore_document_scrolls();
    }

    pub(crate) fn choose_modal(&mut self, modal: Modal) {
        self.cancel_search();
        self.ui.modal = Some(modal);
        self.ui.panel_input = None;
        self.ui.query.clear();
        self.workspace.search_results.clear();
        self.ui.command_index = 0;
    }

    pub(crate) fn cancel_search(&mut self) {
        self.workspace
            .search_cancel
            .store(true, AtomicOrdering::Relaxed);
        self.workspace.search_cancel = Arc::new(AtomicBool::new(false));
        self.workspace.search_generation = self.workspace.search_generation.wrapping_add(1);
    }

    pub(crate) fn update_search(&mut self, cx: &mut Context<Self>) {
        if self.ui.modal != Some(Modal::Search) {
            return;
        }
        self.cancel_search();
        if self.ui.query.is_empty() {
            self.workspace.search_results.clear();
            cx.notify();
            return;
        }
        let generation = self.workspace.search_generation;
        let root = self.workspace.root.clone();
        let query = self.ui.query.to_lowercase();
        let cancel = Arc::clone(&self.workspace.search_cancel);
        let task = cx.background_spawn(async move { search_workspace(&root, &query, cancel) });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |ide, cx| {
                if ide.workspace.search_generation == generation {
                    ide.workspace.search_results = results
                        .into_iter()
                        .map(|(path, line, text)| SearchResult { path, line, text })
                        .collect();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn session_data(&self) -> SessionData {
        let active_scroll_line =
            self.scroll_line_at(if self.editor.split_view && self.editor.split_active {
                &self.editor.split_scroll
            } else {
                &self.editor.editor_scroll
            });
        let split_scroll_line = self.scroll_line_at(if self.editor.split_active {
            &self.editor.editor_scroll
        } else {
            &self.editor.split_scroll
        });
        SessionData {
            tabs: self
                .workspace
                .tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| SessionTab {
                    path: tab.path.clone(),
                    draft: tab.buffer.is_modified().then(|| tab.buffer.to_string()),
                    cursors: tab.buffer.cursor_positions(),
                    primary_cursor: tab.buffer.cursor(),
                    scroll_line: if self.editor.active == Some(index) {
                        active_scroll_line
                    } else if self.editor.split_tab == Some(index) {
                        split_scroll_line
                    } else {
                        tab.scroll_line
                    },
                })
                .collect(),
            active: self.editor.active,
            split_view: self.editor.split_view,
            split_active: self.editor.split_active,
            split_tab: self.editor.split_tab,
            scroll_line: active_scroll_line,
            split_scroll_line,
        }
    }

    pub(crate) fn save_session_now(&self) {
        let path = session_file_path_for(&self.workspace.root);
        let _ = save_session_to(&path, &self.session_data());
    }

    pub(crate) fn restore_session(&mut self, cx: &mut Context<Self>) {
        let project_session = session_file_path_for(&self.workspace.root);
        let session = load_session_from(&project_session).or_else(|| {
            let marker = session_migration_marker_path();
            if marker.exists() {
                return None;
            }
            let legacy = load_session_from(&session_file_path())?;
            let _ = save_session_to(&project_session, &legacy);
            if let Some(parent) = marker.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(marker, b"migrated\n");
            Some(legacy)
        });
        let Some(session) = session else {
            return;
        };
        for saved in session.tabs {
            let language = SourceLanguage::from_path(&saved.path);
            let (disk_text, large_file_mode, binary) = if saved.path.exists() {
                match ide_editor::inspect_file(&saved.path) {
                    Ok(ide_editor::InspectedFile::Text {
                        text,
                        large_file_mode,
                    }) => (text, large_file_mode, false),
                    Ok(ide_editor::InspectedFile::Binary) => (String::new(), false, true),
                    Err(_) => (String::new(), false, false),
                }
            } else {
                (String::new(), false, false)
            };
            let mut buffer = EditorBuffer::new(&disk_text);
            if !binary {
                if let Some(draft) = saved.draft
                    && draft != disk_text
                {
                    let chars = buffer.text().len_chars();
                    buffer.replace(0..chars, &draft);
                }
                buffer.restore_cursors(&saved.cursors, saved.primary_cursor);
            }
            let source_language = if large_file_mode || binary {
                SourceLanguage::PlainText
            } else {
                language
            };
            let buffer_text = buffer.to_string();
            let Ok(syntax) = SyntaxDocument::new(
                source_language,
                if large_file_mode || binary {
                    ""
                } else {
                    &buffer_text
                },
            ) else {
                continue;
            };
            self.workspace.tabs.push(OpenDocument::new(
                saved.path,
                buffer,
                syntax,
                binary,
                large_file_mode,
            ));
            if let Some(tab) = self.workspace.tabs.last_mut() {
                tab.scroll_line = saved.scroll_line;
            }
        }
        self.editor.active = session
            .active
            .filter(|index| *index < self.workspace.tabs.len())
            .or_else(|| (!self.workspace.tabs.is_empty()).then_some(0));
        self.editor.split_view = session.split_view && self.workspace.tabs.len() > 1;
        self.editor.split_tab = session
            .split_tab
            .filter(|index| *index < self.workspace.tabs.len());
        self.editor.split_active = session.split_active && self.editor.split_view;
        if let Some(index) = self.editor.active
            && let Some(tab) = self.workspace.tabs.get_mut(index)
            && tab.scroll_line == 0
        {
            tab.scroll_line = session.scroll_line;
        }
        if self.editor.split_view
            && let Some(index) = self.editor.split_tab
            && let Some(tab) = self.workspace.tabs.get_mut(index)
            && tab.scroll_line == 0
        {
            tab.scroll_line = session.split_scroll_line;
        }
        self.restore_document_scrolls();
        let gutter_jobs = self
            .workspace
            .tabs
            .iter()
            .filter(|tab| !tab.binary && !tab.large_file_mode)
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect::<Vec<_>>();
        for (path, text) in gutter_jobs {
            self.request_git_gutter(path, text, cx);
        }
        if !self.workspace.tabs.is_empty() {
            self.ui.status = format!("Restored {} tab(s)", self.workspace.tabs.len());
        }
    }
}

pub(crate) fn search_workspace(
    root: &Path,
    query: &str,
    cancel: Arc<AtomicBool>,
) -> Vec<(PathBuf, usize, String)> {
    if query.is_empty() || cancel.load(AtomicOrdering::Relaxed) {
        return Vec::new();
    }
    let needle = Arc::new(query.to_lowercase());
    let results = Arc::new(std::sync::Mutex::new(Vec::new()));
    let found = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some("target" | ".git")))
        .build_parallel();
    walker.run(|| {
        let needle = Arc::clone(&needle);
        let results = Arc::clone(&results);
        let found = Arc::clone(&found);
        let cancel = Arc::clone(&cancel);
        Box::new(move |entry| {
            if cancel.load(AtomicOrdering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return WalkState::Continue;
            }
            if entry
                .metadata()
                .is_ok_and(|metadata| metadata.len() > 2 * 1024 * 1024)
            {
                return WalkState::Continue;
            }
            let Ok(content) = std::fs::read_to_string(entry.path()) else {
                return WalkState::Continue;
            };
            let mut local = Vec::new();
            for (index, line) in content.lines().enumerate() {
                if cancel.load(AtomicOrdering::Relaxed) {
                    return WalkState::Quit;
                }
                if line.to_lowercase().contains(needle.as_str()) {
                    local.push((entry.path().to_path_buf(), index + 1, line.to_owned()));
                    if found.fetch_add(1, AtomicOrdering::Relaxed) + 1 >= 3_000 {
                        cancel.store(true, AtomicOrdering::Relaxed);
                        break;
                    }
                }
            }
            if !local.is_empty()
                && let Ok(mut guard) = results.lock()
            {
                let remaining = 3_000usize.saturating_sub(guard.len());
                guard.extend(local.into_iter().take(remaining));
            }
            if cancel.load(AtomicOrdering::Relaxed) {
                WalkState::Quit
            } else {
                WalkState::Continue
            }
        })
    });
    let mut results = results
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    results.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    results.truncate(3_000);
    results
}

pub(crate) fn selected_bin(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    if relative.parent()? != Path::new("src/bin") || relative.extension()? != "rs" {
        return None;
    }
    relative.file_stem()?.to_str().map(str::to_owned)
}

#[cfg(test)]
pub(crate) fn char_slice(text: &str, range: Range<usize>) -> String {
    text.chars()
        .skip(range.start)
        .take(range.end.saturating_sub(range.start))
        .collect()
}

pub(crate) fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}
