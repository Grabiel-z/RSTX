use super::*;

impl RustIde {
    pub(crate) fn open_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.record_recent(&path);
        if let Some(index) = self.workspace.tabs.iter().position(|tab| tab.path == path) {
            if self.editor.active != Some(index) {
                self.cancel_lsp_request(LspRequestKind::Hover);
                self.cancel_lsp_request(LspRequestKind::Completion);
                self.cancel_lsp_request(LspRequestKind::InlayHints);
                self.language.hover_generation = self.language.hover_generation.wrapping_add(1);
                self.language.inlay_generation = self.language.inlay_generation.wrapping_add(1);
            }
            self.activate_document_tab(index);
            if self
                .workspace
                .tabs
                .get(index)
                .is_some_and(|tab| tab.large_file_mode)
            {
                self.preferences.word_wrap = false;
            }
            if self
                .workspace
                .tabs
                .get(index)
                .is_some_and(OpenDocument::safe_mode)
            {
                self.git.line_blame = None;
                self.set_hover_text(None);
                self.language.hover_anchor = None;
                self.language.completions.clear();
                self.language.path_completions.clear();
                self.language.quick_fixes.clear();
            }
            if let Some((pending, line)) = self.workspace.pending_line.take()
                && pending == path
            {
                let character = self.workspace.pending_character.take();
                if let Some(tab) = self.workspace.tabs.get_mut(index) {
                    let line = line.min(tab.buffer.line_count().saturating_sub(1));
                    let mut position = tab.buffer.text().line_to_char(line);
                    if let Some(character) = character {
                        let line_text = tab.buffer.line(line).unwrap_or_default();
                        let mut utf16 = 0usize;
                        let mut chars = 0usize;
                        for value in line_text.chars() {
                            if utf16 >= character {
                                break;
                            }
                            utf16 += value.len_utf16();
                            chars += 1;
                        }
                        position += chars;
                    }
                    tab.buffer.move_cursor(position, false);
                }
            }
            if !self.git.gutter.contains_key(&path)
                && let Some(tab) = self.workspace.tabs.get(index)
                && !tab.binary
            {
                let text = tab.buffer.to_string();
                self.request_git_gutter(path.clone(), text, cx);
            }
            self.schedule_semantic_tokens(cx);
            cx.notify();
            return;
        }
        self.ui.status = format!(
            "Opening {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let read_path = path.clone();
        let read = cx.background_spawn(async move { ide_editor::inspect_file(&read_path) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |ide, cx| match result {
                Ok(ide_editor::InspectedFile::Binary) => {
                    let Ok(syntax) = SyntaxDocument::new(SourceLanguage::PlainText, "") else {
                        ide.ui.status = "Syntax parser error".to_owned();
                        return;
                    };
                    ide.workspace.tabs.push(OpenDocument::new(
                        path.clone(),
                        EditorBuffer::new(""),
                        syntax,
                        true,
                        false,
                    ));
                    let index = ide.workspace.tabs.len() - 1;
                    ide.activate_document_tab(index);
                    ide.workspace.pending_line = None;
                    ide.workspace.pending_character = None;
                    ide.preferences.word_wrap = false;
                    ide.git.line_blame = None;
                    ide.set_hover_text(None);
                    ide.language.hover_anchor = None;
                    ide.language.completions.clear();
                    ide.language.path_completions.clear();
                    ide.language.quick_fixes.clear();
                    ide.ui.status = ide
                        .preferences
                        .i18n
                        .t("binary.preview_unavailable")
                        .to_owned();
                }
                Ok(ide_editor::InspectedFile::Text {
                    text,
                    large_file_mode,
                }) => {
                    let language = if large_file_mode {
                        SourceLanguage::PlainText
                    } else {
                        SourceLanguage::from_path(&path)
                    };
                    let syntax =
                        SyntaxDocument::new(language, if large_file_mode { "" } else { &text });
                    match syntax {
                        Ok(syntax) => {
                            ide.workspace.tabs.push(OpenDocument::new(
                                path.clone(),
                                EditorBuffer::new(&text),
                                syntax,
                                false,
                                large_file_mode,
                            ));
                            if !large_file_mode
                                && path.file_name().is_some_and(|name| name == "Cargo.toml")
                            {
                                ide.load_dependency_status(&path, &text, cx);
                            }
                            if !large_file_mode && let Some(sender) = &ide.language.lsp_sender {
                                let _ = sender.send(LspCommand::Open {
                                    path: path.clone(),
                                    text: text.clone(),
                                });
                            }
                            let index = ide.workspace.tabs.len() - 1;
                            ide.activate_document_tab(index);
                            ide.git.line_blame = None;
                            ide.set_hover_text(None);
                            ide.language.hover_anchor = None;
                            if large_file_mode {
                                ide.preferences.word_wrap = false;
                                ide.cancel_lsp_request(LspRequestKind::Hover);
                                ide.cancel_lsp_request(LspRequestKind::Completion);
                                ide.cancel_lsp_request(LspRequestKind::InlayHints);
                                ide.language.hover_generation =
                                    ide.language.hover_generation.wrapping_add(1);
                                ide.language.inlay_generation =
                                    ide.language.inlay_generation.wrapping_add(1);
                                ide.language.completions.clear();
                                ide.language.path_completions.clear();
                                ide.language.quick_fixes.clear();
                            }
                            if let Some((pending, line)) = ide.workspace.pending_line.take()
                                && pending == path
                            {
                                let character = ide.workspace.pending_character.take();
                                if let Some(tab) = ide.workspace.tabs.last_mut() {
                                    let line = line.min(tab.buffer.line_count().saturating_sub(1));
                                    let mut position = tab.buffer.text().line_to_char(line);
                                    if let Some(character) = character {
                                        let line_text = tab.buffer.line(line).unwrap_or_default();
                                        let mut utf16 = 0usize;
                                        let mut chars = 0usize;
                                        for value in line_text.chars() {
                                            if utf16 >= character {
                                                break;
                                            }
                                            utf16 += value.len_utf16();
                                            chars += 1;
                                        }
                                        position += chars;
                                    }
                                    tab.buffer.move_cursor(position, false);
                                }
                            }
                            if !large_file_mode {
                                ide.request_git_gutter(path.clone(), text, cx);
                            }
                            ide.schedule_semantic_tokens(cx);
                            ide.ui.status = format!(
                                "Opened {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            );
                        }
                        Err(error) => ide.ui.status = format!("Syntax parser error: {error}"),
                    }
                }
                Err(error) => ide.ui.status = format!("Could not open {}: {error}", path.display()),
            })
            .ok();
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    pub(crate) fn active_document(&self) -> Option<&OpenDocument> {
        self.editor
            .active
            .and_then(|index| self.workspace.tabs.get(index))
    }

    pub(crate) fn active_document_mut(&mut self) -> Option<&mut OpenDocument> {
        self.editor
            .active
            .and_then(|index| self.workspace.tabs.get_mut(index))
    }

    pub(crate) fn active_safe_mode(&self) -> bool {
        self.active_document().is_some_and(OpenDocument::safe_mode)
    }

    pub(crate) fn save_active(&mut self, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(|tab| tab.binary) {
            self.ui.status = self
                .preferences
                .i18n
                .t("binary.preview_unavailable")
                .to_owned();
            return;
        }
        let Some(tab) = self.active_document() else {
            return;
        };
        let opened_mtime = tab.opened_mtime;
        let path = tab.path.clone();
        let saved_revision = tab.revision;
        let current_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let (Some(opened), Some(current)) = (opened_mtime, current_mtime)
            && opened != current
        {
            self.ui.status = self
                .preferences
                .i18n
                .t("file.changed_externally")
                .to_owned();
            return;
        }
        let original = tab.buffer.to_string();
        let format_on_save = self.preferences.format_on_save;
        let tab_size = self.preferences.tab_size as u32;
        let lsp_format = format_on_save
            && path.extension().is_some_and(|extension| extension == "rs")
            && tab.lsp_enabled();
        let lsp_sender = self.language.lsp_sender.clone();
        cx.spawn(async move |this, cx| {
            let mut lsp_formatted = None;
            if lsp_format && let Some(sender) = lsp_sender {
                let (reply, response) = tokio::sync::oneshot::channel();
                if sender
                    .send(LspCommand::Formatting {
                        path: path.clone(),
                        tab_size,
                        insert_spaces: true,
                        reply,
                    })
                    .is_ok()
                    && let Ok(Ok(edits)) = response.await
                    && !edits.is_empty()
                {
                    lsp_formatted = Some((
                        apply_text_edits(&original, &edits),
                        "formatted with LSP".to_owned(),
                    ));
                }
            }
            let save_path = path.clone();
            let save = cx.background_spawn(async move {
                let (content, format_status) = if let Some(formatted) = lsp_formatted {
                    formatted
                } else if save_path
                    .extension()
                    .is_some_and(|extension| extension == "toml")
                {
                    (
                        ide_editor::format_toml(&original),
                        "formatted with Taplo".to_owned(),
                    )
                } else if format_on_save
                    && save_path
                        .extension()
                        .is_some_and(|extension| extension == "rs")
                {
                    match format_rust_with_rustfmt(&save_path, &original) {
                        Ok(formatted) => (formatted, "formatted with rustfmt".to_owned()),
                        Err(error) => {
                            let format_status = if error.kind() == std::io::ErrorKind::NotFound {
                                "rustfmt unavailable"
                            } else {
                                "rustfmt failed"
                            };
                            (original.clone(), format_status.to_owned())
                        }
                    }
                } else {
                    (original.clone(), "not applicable".to_owned())
                };
                let text_changed = content != original;
                ide_editor::write_file_atomic(&save_path, &content)?;
                Ok::<_, std::io::Error>((save_path, content, format_status, text_changed))
            });
            let result = save.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok((path, text, format_status, text_changed)) => {
                        let unchanged = if let Some(index) =
                            ide.workspace.tabs.iter().position(|tab| tab.path == path)
                        {
                            if ide.workspace.tabs[index].revision == saved_revision {
                                if text_changed {
                                    let chars = ide.workspace.tabs[index].buffer.text().len_chars();
                                    let old_rope = ide.workspace.tabs[index].buffer.text().clone();
                                    let change =
                                        ide.workspace.tabs[index].buffer.replace(0..chars, &text);
                                    ide.finish_tab_edit(index, &old_rope, &change, cx);
                                }
                                ide.workspace.tabs[index].buffer.mark_saved();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if path == config_file_path()
                            && let Ok(config) = toml::from_str::<Config>(&text)
                        {
                            ide.preferences.config_modified = config_file_mtime(&path);
                            ide.apply_config(config, cx);
                        }
                        ide.ui.status = format!(
                            "Saved {} ({format_status})",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                        );
                        if unchanged {
                            if let Some(sender) = &ide.language.lsp_sender {
                                let _ = sender.send(LspCommand::Save {
                                    path: path.clone(),
                                    text: text.clone(),
                                });
                            }
                            ide.request_git_gutter(path, text, cx);
                            ide.request_git_refresh(false, cx);
                        }
                    }
                    Err(error) => ide.ui.status = format!("Save failed: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn refresh_workspace_entries(&mut self, cx: &mut Context<Self>) {
        let root = self.workspace.root.clone();
        let scan = cx.background_spawn(async move { scan_workspace(&root) });
        cx.spawn(async move |this, cx| {
            if let Ok(entries) = scan.await {
                this.update(cx, |ide, cx| {
                    ide.workspace.entries = entries;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn open_file_at(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        self.workspace.pending_line = Some((path.clone(), line.saturating_sub(1)));
        self.workspace.pending_character = None;
        self.cancel_search();
        self.ui.modal = None;
        self.open_file(path, cx);
    }

    pub(crate) fn open_location(
        &mut self,
        target: &ide_lsp::NavigationTarget,
        cx: &mut Context<Self>,
    ) {
        self.workspace.pending_line = Some((target.path.clone(), target.line.saturating_sub(1)));
        self.workspace.pending_character = Some(target.character);
        self.cancel_search();
        self.ui.modal = None;
        self.ui.code_view = None;
        self.open_file(target.path.clone(), cx);
    }

    pub(crate) fn record_recent(&mut self, path: &Path) {
        self.workspace.recent.retain(|item| item != path);
        self.workspace.recent.insert(0, path.to_path_buf());
        self.workspace.recent.truncate(12);
        save_recent(&self.build.toolchain.root, &self.workspace.recent);
    }

    pub(crate) fn new_untitled_tab(&mut self, cx: &mut Context<Self>) {
        let existing = self
            .workspace
            .tabs
            .iter()
            .filter(|tab| {
                tab.path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("untitled"))
            })
            .count();
        let name = if existing == 0 {
            "untitled".to_owned()
        } else {
            format!("untitled-{existing}")
        };
        let path = self.workspace.root.join(&name);
        match SyntaxDocument::new(SourceLanguage::PlainText, "") {
            Ok(syntax) => {
                self.workspace.tabs.push(OpenDocument::new(
                    path,
                    EditorBuffer::new(""),
                    syntax,
                    false,
                    false,
                ));
                let index = self.workspace.tabs.len() - 1;
                self.activate_document_tab(index);
                self.ui.status = format!("New file {name}");
                self.cancel_search();
                self.ui.modal = None;
            }
            Err(error) => self.ui.status = format!("Could not create new file: {error}"),
        }
        cx.notify();
    }

    pub(crate) fn open_file_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.record_recent(&path);
            self.open_file(path, cx);
        }
    }

    pub(crate) fn open_folder_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            self.open_folder(folder, cx);
        }
    }

    pub(crate) fn open_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if folder == self.workspace.root {
            self.refresh_workspace_entries(cx);
            return;
        }
        let dirty = (0..self.workspace.tabs.len()).collect::<Vec<_>>();
        if dirty.iter().any(|index| {
            let tab = &self.workspace.tabs[*index];
            !tab.binary && tab.buffer.is_modified()
        }) {
            self.editor.pending_close = Some(PendingClose {
                tabs: dirty,
                next_workspace: Some(folder),
            });
            cx.notify();
            return;
        }
        self.open_folder_now(folder, cx);
    }

    /// Opens a folder without asking about unsaved tabs. Used after the user
    /// has already resolved the pending close.
    pub(crate) fn open_folder_now(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if folder == self.workspace.root {
            self.refresh_workspace_entries(cx);
            return;
        }
        self.save_session_now();
        self.close_all_tabs_now(cx);
        self.stop_debug(cx);
        self.workspace.root = folder.clone();
        self.workspace.trusted = is_workspace_trusted(&folder);
        self.workspace.collapsed.clear();
        self.ui.panel_input = None;
        self.record_recent(&folder);
        self.inspector.reset_workspace_data();
        self.debugger.breakpoints = load_project_breakpoints(&folder);
        self.debugger.selected_breakpoint = None;
        self.git.clear_file_selection();
        self.git.status = None;
        self.git.branches.clear();
        self.git.history.clear();
        self.git.selected_commit = None;
        self.git.pending_discard = None;
        self.git.error = None;
        self.git.message = None;
        self.refresh_workspace_entries(cx);
        self.reload_cargo_center(cx);
        let analyzer = self.build.toolchain.rust_analyzer_path();
        if analyzer.is_file() {
            self.start_lsp_actor(analyzer, cx);
        } else {
            self.build.tool_status =
                "rust-analyzer is not installed · run Tools: Retry Downloads".to_owned();
        }
        self.request_git_refresh(true, cx);
        self.restore_session(cx);
        self.ui.status = format!("Workspace: {}", folder.display());
        cx.notify();
    }

    pub(crate) fn close_all_tabs_now(&mut self, cx: &mut Context<Self>) {
        self.capture_document_scrolls();
        let paths = self
            .workspace
            .tabs
            .drain(..)
            .map(|tab| tab.path)
            .collect::<Vec<_>>();
        for path in &paths {
            self.release_document_state(path);
        }
        self.editor.active = None;
        self.editor.split_tab = None;
        self.editor.split_view = false;
        self.editor.split_active = false;
        self.git.gutter.clear();
        self.set_hover_text(None);
        self.language.hover_anchor = None;
        cx.notify();
    }

    pub(crate) fn save_active_as(&mut self, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(|tab| tab.binary) {
            self.ui.status = self
                .preferences
                .i18n
                .t("binary.preview_unavailable")
                .to_owned();
            return;
        }
        let Some(tab) = self.active_document() else {
            return;
        };
        let name = tab
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("untitled")
            .to_owned();
        if let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() {
            if let Some(tab) = self.active_document_mut() {
                tab.path = path.clone();
            }
            self.record_recent(&path);
            self.save_active(cx);
        }
    }

    pub(crate) fn save_all_documents(&mut self, cx: &mut Context<Self>) {
        let pending = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.buffer.is_modified() && !tab.binary)
            .map(|(index, tab)| {
                (
                    index,
                    tab.path.clone(),
                    tab.buffer.text().clone(),
                    tab.revision,
                )
            })
            .collect::<Vec<_>>();
        if pending.is_empty() {
            self.ui.status = "Saved 0 file(s)".to_owned();
            cx.notify();
            return;
        }
        let task = cx.background_spawn(async move {
            let mut results = Vec::new();
            for (index, path, rope, revision) in pending {
                let content = rope.to_string();
                let result = ide_editor::write_file_atomic(&path, &content);
                results.push((index, path, revision, result));
            }
            results
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |ide, cx| {
                let mut saved = 0usize;
                let mut first_error = None;
                for (index, path, revision, result) in results {
                    match result {
                        Ok(()) => {
                            if let Some(tab) = ide.workspace.tabs.get_mut(index)
                                && tab.path == path
                                && tab.revision == revision
                            {
                                tab.buffer.mark_saved();
                                saved += 1;
                            }
                        }
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    }
                }
                ide.ui.status = match first_error {
                    Some(error) => format!("Save failed: {error}"),
                    None => format!("Saved {saved} file(s)"),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn release_document_state(&mut self, path: &Path) {
        self.editor.line_cache.borrow_mut().clear();
        if let Some(sender) = &self.language.lsp_sender {
            let _ = sender.send(LspCommand::Close {
                path: path.to_path_buf(),
            });
        }
        self.language
            .lsp_diagnostics
            .retain(|(diagnostic_path, _)| diagnostic_path != path);
        self.language
            .inlay_hints
            .retain(|(hint_path, _)| hint_path != path);
        self.build
            .dependencies
            .retain(|dependency| dependency.path != path);
        if self
            .language
            .last_inlay_window
            .as_ref()
            .is_some_and(|window| window.path == path)
        {
            self.language.last_inlay_window = None;
        }
        if self
            .language
            .pending_inlay_window
            .as_ref()
            .is_some_and(|window| window.path == path)
        {
            self.language.pending_inlay_window = None;
        }
        if self
            .language
            .last_hover_position
            .as_ref()
            .is_some_and(|(hover_path, _, _)| hover_path == path)
        {
            self.language.last_hover_position = None;
            self.set_hover_text(None);
            self.language.hover_anchor = None;
        }
        if self
            .workspace
            .pending_line
            .as_ref()
            .is_some_and(|(pending_path, _)| pending_path == path)
        {
            self.workspace.pending_line = None;
            self.workspace.pending_character = None;
        }
        if self
            .git
            .line_blame
            .as_ref()
            .is_some_and(|(blame_path, _, _)| blame_path == path)
        {
            self.git.line_blame = None;
        }
        if self.active_document().is_none_or(|tab| tab.path != path) {
            self.language.quick_fixes.clear();
            self.language.completions.clear();
            self.language.path_completions.clear();
        }
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.cancel_lsp_request(LspRequestKind::Completion);
        self.cancel_lsp_request(LspRequestKind::InlayHints);
        self.language.inlay_generation = self.language.inlay_generation.wrapping_add(1);
        self.language.hover_generation = self.language.hover_generation.wrapping_add(1);
    }

    pub(crate) fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.workspace.tabs.len() {
            return;
        }
        if !self.workspace.tabs[index].binary && self.workspace.tabs[index].buffer.is_modified() {
            self.editor.pending_close = Some(PendingClose {
                tabs: vec![index],
                next_workspace: None,
            });
            cx.notify();
            return;
        }
        self.close_tab_now(index, cx);
    }

    pub(crate) fn close_tab_now(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.workspace.tabs.len() {
            return;
        }
        self.capture_document_scrolls();
        let path = self.workspace.tabs.remove(index).path;
        self.release_document_state(&path);
        self.git.gutter.remove(&path);
        self.editor.active = match self.editor.active {
            None => None,
            Some(_) if self.workspace.tabs.is_empty() => None,
            Some(active) if active > index => Some(active - 1),
            Some(active) if active == index => {
                Some(index.min(self.workspace.tabs.len().saturating_sub(1)))
            }
            Some(active) => Some(active),
        };
        self.editor.split_tab = match self.editor.split_tab {
            Some(tab) if tab > index => Some(tab - 1),
            Some(tab) if tab == index => self
                .workspace
                .tabs
                .iter()
                .enumerate()
                .find(|(candidate, _)| Some(*candidate) != self.editor.active)
                .map(|(candidate, _)| candidate)
                .or(self.editor.active),
            other => other,
        };
        if self.workspace.tabs.is_empty() {
            self.editor.active = None;
            self.editor.split_tab = None;
            self.editor.split_view = false;
            self.editor.split_active = false;
        } else if self.editor.split_view && self.editor.split_tab.is_none() {
            self.editor.split_tab = self.editor.active;
        }
        self.restore_document_scrolls();
        cx.notify();
    }

    pub(crate) fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.editor.active
            && index < self.workspace.tabs.len()
        {
            self.close_tab(index, cx);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn pending_close(&self) -> Option<&PendingClose> {
        self.editor.pending_close.as_ref()
    }

    #[allow(dead_code)]
    pub(crate) fn confirm_pending_close_save(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.editor.pending_close.take() else {
            return;
        };
        let mut dirty = Vec::new();
        let mut clean = Vec::new();
        for index in &pending.tabs {
            let Some(tab) = self.workspace.tabs.get(*index) else {
                continue;
            };
            if tab.binary || !tab.buffer.is_modified() {
                clean.push(*index);
            } else {
                dirty.push((
                    *index,
                    tab.path.clone(),
                    tab.buffer.to_string(),
                    tab.revision,
                ));
            }
        }
        for index in clean.into_iter().rev() {
            self.close_tab_now(index, cx);
        }
        if dirty.is_empty() {
            if let Some(folder) = pending.next_workspace {
                self.open_folder_now(folder, cx);
            }
            return;
        }
        let writes = dirty
            .iter()
            .map(|(_, path, text, _)| (path.clone(), text.clone()))
            .collect::<Vec<_>>();
        let written = cx.background_spawn(async move {
            for (path, text) in &writes {
                ide_editor::write_file_atomic(path, text)?;
            }
            Ok::<_, std::io::Error>(())
        });
        cx.spawn(async move |this, cx| {
            let result = written.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok(()) => {
                        let mut kept = false;
                        for (_, path, text, revision) in dirty {
                            let Some(index) =
                                ide.workspace.tabs.iter().position(|tab| tab.path == path)
                            else {
                                continue;
                            };
                            if ide.workspace.tabs[index].revision != revision {
                                kept = true;
                                ide.ui.status =
                                    format!("{} changed while saving; kept open", path.display());
                                continue;
                            }
                            ide.workspace.tabs[index].buffer.mark_saved();
                            if let Some(sender) = &ide.language.lsp_sender {
                                let _ = sender.send(LspCommand::Save {
                                    path: path.clone(),
                                    text,
                                });
                            }
                            ide.close_tab_now(index, cx);
                        }
                        if !kept && let Some(folder) = pending.next_workspace {
                            ide.open_folder_now(folder, cx);
                        }
                    }
                    Err(error) => ide.ui.status = format!("Save failed: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    #[allow(dead_code)]
    pub(crate) fn confirm_pending_close_discard(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.editor.pending_close.take() else {
            return;
        };
        for index in pending.tabs.into_iter().rev() {
            self.close_tab_now(index, cx);
        }
        if let Some(folder) = pending.next_workspace {
            self.open_folder_now(folder, cx);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn cancel_pending_close(&mut self, cx: &mut Context<Self>) {
        if self.editor.pending_close.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn close_all_tabs(&mut self, cx: &mut Context<Self>) {
        let dirty = (0..self.workspace.tabs.len()).collect::<Vec<_>>();
        if dirty.iter().any(|index| {
            let tab = &self.workspace.tabs[*index];
            !tab.binary && tab.buffer.is_modified()
        }) {
            self.editor.pending_close = Some(PendingClose {
                tabs: dirty,
                next_workspace: None,
            });
            cx.notify();
            return;
        }
        self.close_all_tabs_now(cx);
    }

    pub(crate) fn revert_active_tab(&mut self, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(|tab| tab.binary) {
            return;
        }
        let Some(path) = self.active_document().map(|tab| tab.path.clone()) else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        if let Some(index) = self.editor.active {
            let (old_rope, change) = {
                let Some(tab) = self.workspace.tabs.get_mut(index) else {
                    return;
                };
                let old_rope = tab.buffer.text().clone();
                let chars = tab.buffer.text().len_chars();
                let change = tab.buffer.replace(0..chars, &text);
                (old_rope, change)
            };
            self.finish_tab_edit(index, &old_rope, &change, cx);
            if let Some(tab) = self.workspace.tabs.get_mut(index) {
                tab.buffer.mark_saved();
            }
            self.ui.status = "Reverted file".to_owned();
        }
        cx.notify();
    }

    pub(crate) fn write_recovery_snapshots(&mut self) {
        let saved_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let snapshots = self
            .workspace
            .tabs
            .iter()
            .filter(|tab| !tab.binary && tab.buffer.is_modified())
            .map(|tab| RecoverySnapshot {
                path: tab.path.clone(),
                text: tab.buffer.to_string(),
                revision: tab.revision,
                saved_at,
            })
            .collect::<Vec<_>>();
        let _ = save_recovery_snapshots(&self.workspace.root, &snapshots);
    }

    pub(crate) fn clear_recovery_snapshots(&mut self) {
        clear_recovery_snapshots(&self.workspace.root);
        self.editor.recovery = None;
    }

    pub(crate) fn restore_recovery_snapshots(&mut self, cx: &mut Context<Self>) {
        let Some(snapshots) = self.editor.recovery.take() else {
            return;
        };
        for snapshot in snapshots {
            // Never overwrite a file that changed on disk since the snapshot.
            let current_mtime = std::fs::metadata(&snapshot.path)
                .and_then(|m| m.modified())
                .ok();
            let opened_mtime = self
                .workspace
                .tabs
                .iter()
                .find(|tab| tab.path == snapshot.path)
                .and_then(|tab| tab.opened_mtime);
            let conflict = match (opened_mtime, current_mtime) {
                (Some(opened), Some(current)) => opened != current,
                _ => false,
            };
            if conflict {
                self.ui.status =
                    format!("Skipped {} (changed externally)", snapshot.path.display());
                continue;
            }
            if ide_editor::write_file_atomic(&snapshot.path, &snapshot.text).is_ok() {
                self.open_file(snapshot.path.clone(), cx);
            }
        }
        clear_recovery_snapshots(&self.workspace.root);
        self.ui.status = "Recovered unsaved changes".to_owned();
        cx.notify();
    }
}
