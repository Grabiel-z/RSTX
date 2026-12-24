use super::*;

const HOVER_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(450);
const LSP_START_ATTEMPTS: u32 = 5;
const LSP_START_BACKOFF: std::time::Duration = std::time::Duration::from_millis(500);
const LSP_START_BACKOFF_MAX: std::time::Duration = std::time::Duration::from_secs(8);

impl RustIde {
    pub(crate) fn start_lsp_actor(&mut self, server_path: PathBuf, cx: &mut Context<Self>) {
        let root = self.workspace.root.clone();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<LspCommand>();
        self.language.lsp_sender = Some(sender);
        let (updates, mut update_receiver) =
            tokio::sync::mpsc::unbounded_channel::<LspActorUpdate>();
        cx.spawn(async move |this, cx| {
            while let Some(update) = update_receiver.recv().await {
                this.update(cx, |ide, cx| match update {
                    LspActorUpdate::Diagnostics(batch) => {
                        for (path, diagnostics) in batch {
                            ide.language
                                .lsp_diagnostics
                                .retain(|(old_path, _)| old_path != &path);
                            ide.language.lsp_diagnostics.push((path, diagnostics));
                        }
                    }
                    LspActorUpdate::WorkspaceText(documents) => {
                        for (path, text) in documents {
                            if let Some(index) =
                                ide.workspace.tabs.iter().position(|tab| tab.path == path)
                            {
                                let chars = ide.workspace.tabs[index].buffer.text().len_chars();
                                let old_rope = ide.workspace.tabs[index].buffer.text().clone();
                                let change =
                                    ide.workspace.tabs[index].buffer.replace(0..chars, &text);
                                ide.finish_tab_edit(index, &old_rope, &change, cx);
                            }
                        }
                    }
                    LspActorUpdate::WorkspaceResources(resources) => {
                        ide.apply_workspace_resources(resources, cx);
                    }
                    LspActorUpdate::Control(control) => {
                        ide.language.lsp_control = Some(control);
                        ide.language.hover_request_id = None;
                        ide.language.completion_request_id = None;
                        ide.language.inlay_request_id = None;
                        ide.language.semantic_request_id = None;
                        ide.language.semantic_supported = None;
                        ide.language.semantic_generation =
                            ide.language.semantic_generation.wrapping_add(1);
                        for tab in &mut ide.workspace.tabs {
                            tab.clear_semantic_spans();
                        }
                        ide.schedule_semantic_tokens(cx);
                    }
                    LspActorUpdate::StartFailed(message) => {
                        ide.language.lsp_control = None;
                        ide.language.lsp_sender = None;
                        ide.language.lsp_state = LspServerState::Failed;
                        ide.language.lsp_last_error = Some(message.clone());
                        ide.build.tool_error = true;
                        ide.build.tool_status = message;
                    }
                    LspActorUpdate::ServerInfo(info) => {
                        if let Some((name, version)) = info {
                            ide.language.lsp_server_name = Some(name);
                            ide.language.lsp_server_version = version;
                        }
                    }
                    LspActorUpdate::StderrBatch(lines) => {
                        ide.language.lsp_stderr.extend(lines);
                        if ide.language.lsp_stderr.len() > 2000 {
                            let excess = ide.language.lsp_stderr.len() - 2000;
                            ide.language.lsp_stderr.drain(0..excess);
                        }
                    }
                    LspActorUpdate::State(state) => {
                        ide.language.lsp_state = state;
                    }
                })
                .ok();
                this.update(cx, |_, cx| cx.notify()).ok();
            }
        })
        .detach();
        let opened = self
            .workspace
            .tabs
            .iter()
            .filter(|tab| tab.lsp_enabled())
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect::<Vec<_>>();
        for (path, text) in opened {
            if let Some(sender) = &self.language.lsp_sender {
                let _ = sender.send(LspCommand::Open { path, text });
            }
        }
        let trusted = self.workspace.trusted;
        let actor_task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                let mut trusted = trusted;
                let mut client = {
                    let _ = updates.send(LspActorUpdate::State(LspServerState::Starting));
                    let mut attempt = 0;
                    loop {
                        match LspClient::spawn(&server_path, &root).await {
                            Ok(client) => break client,
                            Err(error) => {
                                attempt += 1;
                                if attempt >= LSP_START_ATTEMPTS {
                                    let _ = updates.send(LspActorUpdate::StartFailed(format!(
                                        "rust-analyzer could not start after {attempt} attempts: {error}"
                                    )));
                                    return;
                                }
                                let delay = (LSP_START_BACKOFF * 2u32.pow(attempt - 1))
                                    .min(LSP_START_BACKOFF_MAX);
                                tokio::time::sleep(delay).await;
                            }
                        }
                    }
                };
                let _ = updates.send(LspActorUpdate::State(LspServerState::Initializing));
                client.set_allow_destructive_edits(trusted);
                install_lsp_control(&client, &updates);
                let info = client.server_info().map(|(n, v)| (n.to_owned(), v.map(str::to_owned)));
                let _ = updates.send(LspActorUpdate::ServerInfo(info));
                let _ = updates.send(LspActorUpdate::State(LspServerState::Running));
                let mut version = 1_i32;
                let mut server_alive = true;
                loop {
                    let command = tokio::select! {
                        command = receiver.recv() => command,
                        result = client.poll_notification(), if server_alive => {
                            if result.is_err() { server_alive = false; let _ = updates.send(LspActorUpdate::State(LspServerState::Failed)); continue; }
                            let diagnostics = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                            let stderr = client.take_stderr_log();
                            if !stderr.is_empty() { let _ = updates.send(LspActorUpdate::StderrBatch(stderr)); }
                            let _ = updates.send(LspActorUpdate::Diagnostics(diagnostics));
                            let resources = client.take_workspace_resource_updates();
                            if !resources.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceResources(resources)); }
                            let documents: Vec<(PathBuf, String)> = client.take_workspace_updates().into_iter().filter_map(|(uri, text)| ide_lsp::uri_path(&uri).map(|path| (path, text))).collect();
                            if !documents.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceText(documents)); }
                            continue;
                        }
                    };
                    let Some(command) = command else { break; };
                    match command {
                        LspCommand::SetTrust(value) => {
                            trusted = value;
                            client.set_allow_destructive_edits(value);
                        }
                        LspCommand::Restart { documents } => {
                            if client.restart(&server_path, &root).await.is_err() {
                                server_alive = false;
                                let _ = updates.send(LspActorUpdate::StartFailed(
                                    "rust-analyzer could not be restarted".to_owned(),
                                ));
                                continue;
                            }
                            server_alive = true;
                            let _ = updates.send(LspActorUpdate::State(LspServerState::Running));
                            client.set_allow_destructive_edits(trusted);
                            install_lsp_control(&client, &updates);
                            for (file, contents) in documents {
                                if let Ok(uri) = ide_lsp::file_uri(&file) {
                                    let language = if file
                                        .extension()
                                        .is_some_and(|extension| extension == "toml")
                                    {
                                        "toml"
                                    } else {
                                        "rust"
                                    };
                                    let _ = client.did_open(&uri, language, 1, &contents).await;
                                }
                            }
                        }
                        LspCommand::Open { path, text } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                let language = if path
                                    .extension()
                                    .is_some_and(|extension| extension == "toml")
                                {
                                    "toml"
                                } else {
                                    "rust"
                                };
                                let _ = client.did_open(&uri, language, 1, &text).await;
                            }
                        }
                        LspCommand::Change { path, range, text } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                version += 1;
                                let _ = client
                                    .did_change_incremental(&uri, version, range, &text)
                                    .await;
                            }
                        }
                        LspCommand::Save { path, text } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                let _ = client.did_save(&uri, Some(&text)).await;
                            }
                        }
                        LspCommand::Close { path } => {
                            if let Ok(uri) = ide_lsp::file_uri(&path) {
                                let _ = client.did_close(&uri).await;
                            }
                        }
                        LspCommand::Complete { path, position, request_id, reply } => {
                            let labels = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.completion_with_id(request_id, &uri, position).await.map(ide_lsp::completion_entries).unwrap_or_default()
                            } else { Vec::new() };
                            let diagnostics = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                            let _ = reply.send((labels, diagnostics));
                        }
                        LspCommand::InlayHints { path, start, end, request_id, reply } => {
                            let hints = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.inlay_hints_with_id(request_id, &uri, start, end).await.unwrap_or_default()
                            } else { Vec::new() };
                            let diagnostics = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                            let _ = reply.send((hints, diagnostics));
                        }
                        LspCommand::Definition { path, position, reply } => {
                            let location = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.definition(&uri, position).await.ok().flatten().and_then(|response| ide_lsp::definition_path_line(Some(response)))
                            } else { None };
                            let _ = reply.send(location);
                        }
                        LspCommand::References { path, position, reply } => {
                            let locations = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.references(&uri, position, true).await.ok().flatten()
                            } else { None };
                            let _ = reply.send(ide_lsp::references_paths(locations));
                        }
                        LspCommand::CodeActions { path, position, diagnostics, reply } => {
                            let fixes = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.code_actions(&uri, position, position, diagnostics).await.ok().flatten().map(ide_lsp::quick_fixes).unwrap_or_default()
                            } else { Vec::new() };
                            let _ = reply.send(fixes);
                        }
                        LspCommand::PrepareRename { path, position, reply } => {
                            let placeholder = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.prepare_rename(&uri, position).await.ok().flatten()
                            } else { None };
                            let _ = reply.send(placeholder);
                        }
                        LspCommand::Rename { path, position, new_name, reply } => {
                            let edit = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.rename(&uri, position, &new_name).await.ok().flatten()
                            } else { None };
                            let _ = reply.send(edit);
                        }
                        LspCommand::Formatting { path, tab_size, insert_spaces, reply } => {
                            let result = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.formatting(&uri, tab_size, insert_spaces).await.map_err(|error| error.to_string())
                            } else { Ok(Vec::new()) };
                            let _ = reply.send(result);
                        }
                        LspCommand::DocumentSymbols { path, reply } => {
                            let symbols = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.document_symbols(&uri).await.unwrap_or_default()
                            } else { Vec::new() };
                            let _ = reply.send(symbols);
                        }
                        LspCommand::Hover { path, position, request_id, reply } => {
                            let info = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.hover_with_id(request_id, &uri, position).await.ok().flatten().and_then(|hover| ide_lsp::hover_info(Some(hover)))
                            } else { None };
                            let _ = reply.send(info);
                        }
                        LspCommand::TypeDefinition { path, position, reply } => {
                            let targets = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.type_definition(&uri, position).await.unwrap_or_default()
                            } else { Vec::new() };
                            let _ = reply.send(targets);
                        }
                        LspCommand::Implementation { path, position, reply } => {
                            let targets = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.implementation(&uri, position).await.unwrap_or_default()
                            } else { Vec::new() };
                            let _ = reply.send(targets);
                        }
                        LspCommand::WorkspaceSymbols { query, request_id, reply } => {
                            let result = if !client.capabilities().supports_workspace_symbols {
                                Err("language server does not support workspace symbols".to_owned())
                            } else {
                                client.workspace_symbols_with_id(request_id, &query).await.map_err(|error| error.to_string())
                            };
                            let _ = reply.send(result);
                        }
                        LspCommand::PrepareCallHierarchy { path, position, reply } => {
                            let result = if !client.capabilities().supports_call_hierarchy {
                                Err("language server does not support call hierarchy".to_owned())
                            } else if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.prepare_call_hierarchy(&uri, position).await.map_err(|error| error.to_string())
                            } else { Ok(Vec::new()) };
                            let _ = reply.send(result);
                        }
                        LspCommand::IncomingCalls { item, reply } => {
                            let result = if !client.capabilities().supports_call_hierarchy {
                                Err("language server does not support call hierarchy".to_owned())
                            } else {
                                client.incoming_calls(&item).await.map_err(|error| error.to_string())
                            };
                            let _ = reply.send(result);
                        }
                        LspCommand::OutgoingCalls { item, reply } => {
                            let result = if !client.capabilities().supports_call_hierarchy {
                                Err("language server does not support call hierarchy".to_owned())
                            } else {
                                client.outgoing_calls(&item).await.map_err(|error| error.to_string())
                            };
                            let _ = reply.send(result);
                        }
                        LspCommand::ExpandMacro { path, position, request_id, reply } => {
                            let result = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.expand_macro_with_id(request_id, &uri, position).await.map_err(|error| error.to_string())
                            } else { Ok(None) };
                            let _ = reply.send(result);
                        }
                        LspCommand::SemanticTokens { path, revision, request_id, reply } => {
                            let _ = request_id;
                            let result = if let Ok(uri) = ide_lsp::file_uri(&path) {
                                client.semantic_tokens_full(&uri).await
                                    .map(|tokens| tokens.map(|tokens| (revision, tokens)))
                                    .map_err(|error| error.to_string())
                            } else { Ok(None) };
                            let _ = reply.send(result);
                        }
                    }
                    let diagnostics: Vec<(PathBuf, Vec<ide_lsp::Diagnostic>)> = client.take_diagnostics().into_iter().filter_map(|(uri, diagnostics)| ide_lsp::uri_path(&uri).map(|path| (path, diagnostics))).collect();
                    if !diagnostics.is_empty() { let _ = updates.send(LspActorUpdate::Diagnostics(diagnostics)); }
                    let resources = client.take_workspace_resource_updates();
                    if !resources.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceResources(resources)); }
                    let documents = client.take_workspace_updates().into_iter().filter_map(|(uri, text)| ide_lsp::uri_path(&uri).map(|path| (path, text))).collect::<Vec<_>>();
                    if !documents.is_empty() { let _ = updates.send(LspActorUpdate::WorkspaceText(documents)); }
                }
            })
        });
        actor_task.detach();
    }

    pub(crate) fn retry_toolchain(&mut self, cx: &mut Context<Self>) {
        self.build.tool_status = "Downloading Rust tools…".to_owned();
        self.build.tool_error = false;
        let toolchain = self.build.toolchain.clone();
        let task = cx.background_spawn(async move {
            let analyzer = install_rust_analyzer(&toolchain).map_err(|error| error.to_string())?;
            let debugger = install_codelldb(&toolchain).map_err(|error| error.to_string())?;
            Ok::<_, String>((analyzer, debugger))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok((analyzer, debugger)) => {
                        let documents = ide
                            .workspace
                            .tabs
                            .iter()
                            .filter(|tab| tab.lsp_enabled())
                            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
                            .collect();
                        let restarted = ide.language.lsp_sender.as_ref().is_some_and(|sender| {
                            sender.send(LspCommand::Restart { documents }).is_ok()
                        });
                        if !restarted {
                            ide.start_lsp_actor(analyzer.clone(), cx);
                        }
                        if let Some(sender) = &ide.debugger.debug_sender {
                            let _ = sender.send(DebugCommand::SetExecutable(debugger.clone()));
                        } else {
                            ide.start_debug_actor(debugger.clone(), cx);
                        }
                        ide.build.tool_status = "RA: Ready · LLDB: Ready".to_owned();
                        ide.debugger.status_message = Some("LLDB: Ready".to_owned());
                        ide.build.tool_error = false;
                    }
                    Err(error) => {
                        ide.build.tool_status = format!("Tool download failed: {error}");
                        ide.build.tool_error = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn restart_lsp(&mut self, cx: &mut Context<Self>) {
        let Some(sender) = &self.language.lsp_sender else {
            self.build.tool_status = "rust-analyzer is unavailable".to_owned();
            cx.notify();
            return;
        };
        let documents = self
            .workspace
            .tabs
            .iter()
            .filter(|tab| tab.lsp_enabled())
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect();
        if sender.send(LspCommand::Restart { documents }).is_ok() {
            self.build.tool_status = "Restarting rust-analyzer".to_owned();
        } else {
            self.build.tool_status = "Could not restart rust-analyzer".to_owned();
        }
        cx.notify();
    }

    pub(crate) fn toggle_workspace_trust(&mut self, cx: &mut Context<Self>) {
        let trusted = !self.workspace.trusted;
        set_workspace_trusted(&self.workspace.root, trusted);
        self.workspace.trusted = trusted;
        if let Some(sender) = &self.language.lsp_sender {
            let _ = sender.send(LspCommand::SetTrust(trusted));
        }
        self.ui.status = if trusted {
            "Workspace trusted".to_owned()
        } else {
            "Workspace untrusted".to_owned()
        };
        cx.notify();
    }

    pub(crate) fn start_lsp_request(&mut self) -> Option<u64> {
        self.language
            .lsp_control
            .as_ref()
            .map(|control| control.handle.allocate_request_id())
    }

    pub(crate) fn cancel_lsp_request(&mut self, kind: LspRequestKind) {
        let id = match kind {
            LspRequestKind::Hover => self.language.hover_request_id.take(),
            LspRequestKind::Completion => self.language.completion_request_id.take(),
            LspRequestKind::InlayHints => self.language.inlay_request_id.take(),
            LspRequestKind::WorkspaceSymbols => self.language.workspace_symbol_request_id.take(),
            LspRequestKind::MacroExpansion => self.language.macro_request_id.take(),
            LspRequestKind::SemanticTokens => self.language.semantic_request_id.take(),
        };
        if let (Some(id), Some(control)) = (id, &self.language.lsp_control) {
            let _ = control.cancel.send(id);
        }
    }

    pub(crate) fn sync_lsp(
        &mut self,
        cx: &mut Context<Self>,
        request_completion: bool,
        text_changed: bool,
    ) {
        if self.active_document().is_some_and(|tab| !tab.lsp_enabled()) {
            self.language.completions.clear();
            self.language.path_completions.clear();
            return;
        }
        let (path, cursor, position, pending_change, fallback_text) = {
            let Some(tab) = self.active_document_mut() else {
                return;
            };
            let pending_change = if text_changed {
                tab.last_lsp_change.take()
            } else {
                None
            };
            let fallback_text =
                (text_changed && pending_change.is_none()).then(|| tab.buffer.to_string());
            (
                tab.path.clone(),
                tab.buffer.cursor(),
                cursor_lsp_position(&tab.buffer),
                pending_change,
                fallback_text,
            )
        };
        self.language.completion_anchor = (
            320.0 + position.character as f32 * 7.8,
            56.0 + position.line as f32 * 22.0,
        );
        self.update_path_completions(path.clone(), cursor, cx);
        if text_changed {
            self.cancel_lsp_request(LspRequestKind::Completion);
            self.cancel_lsp_request(LspRequestKind::Hover);
            self.cancel_lsp_request(LspRequestKind::InlayHints);
            self.schedule_semantic_tokens(cx);
        }
        let Some(sender) = self.language.lsp_sender.clone() else {
            return;
        };
        if let Some((range, text)) = pending_change {
            let _ = sender.send(LspCommand::Change {
                path: path.clone(),
                range: Some(range),
                text,
            });
        } else if let Some(text) = fallback_text {
            let _ = sender.send(LspCommand::Change {
                path: path.clone(),
                range: None,
                text,
            });
        }
        if request_completion {
            self.cancel_lsp_request(LspRequestKind::Completion);
            let request_id = self.start_lsp_request();
            self.language.completion_request_id = request_id;
            self.language.completion_generation += 1;
            let generation = self.language.completion_generation;
            let (reply, response) = tokio::sync::oneshot::channel();
            let _ = sender.send(LspCommand::Complete {
                path: path.clone(),
                position,
                request_id,
                reply,
            });
            cx.spawn(async move |this, cx| {
                if let Ok((labels, diagnostics)) = response.await {
                    this.update(cx, |ide, cx| {
                        if ide.language.completion_generation == generation {
                            ide.language.completion_request_id = None;
                            ide.language.completions = labels;
                            ide.language.completion_index = 0;
                            for (path, diagnostics) in diagnostics {
                                ide.language
                                    .lsp_diagnostics
                                    .retain(|(old_path, _)| old_path != &path);
                                ide.language.lsp_diagnostics.push((path, diagnostics));
                            }
                            cx.notify();
                        }
                    })
                    .ok();
                }
            })
            .detach();
        }
    }

    pub(crate) fn update_path_completions(
        &mut self,
        path: PathBuf,
        cursor: usize,
        cx: &mut Context<Self>,
    ) {
        let prefix = self
            .active_document()
            .filter(|tab| tab.path == path)
            .and_then(|tab| string_path_prefix_in_line(tab.buffer.text(), cursor));
        let Some((start, typed)) = prefix else {
            self.language.path_completions.clear();
            return;
        };
        let root = self.workspace.root.clone();
        self.language.path_completion_generation += 1;
        let generation = self.language.path_completion_generation;
        let task =
            cx.background_spawn(async move { complete_project_paths(&root, &path, &typed, start) });
        cx.spawn(async move |this, cx| {
            let matches = task.await;
            this.update(cx, |ide, cx| {
                if ide.language.path_completion_generation == generation {
                    ide.language.path_completions = matches;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn request_inlay_hints(
        &mut self,
        path: PathBuf,
        start: ide_lsp::Position,
        end: ide_lsp::Position,
        cx: &mut Context<Self>,
    ) {
        if !self.preferences.inlay_hints_enabled {
            return;
        }
        let Some(tab) = self.workspace.tabs.iter().find(|tab| tab.path == path) else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let last_line = tab.buffer.line_count().saturating_sub(1) as u32;
        let mut start_line = start
            .line
            .saturating_sub(INLAY_HINT_MARGIN_LINES)
            .min(last_line);
        let mut end_line = end
            .line
            .saturating_add(INLAY_HINT_MARGIN_LINES)
            .min(last_line);
        if let Some(pending) = self
            .language
            .pending_inlay_window
            .as_ref()
            .filter(|pending| pending.path == path)
        {
            start_line = start_line.min(pending.start_line);
            end_line = end_line.max(pending.end_line);
        }
        let end_character = if end_line == end.line {
            end.character
        } else {
            tab.buffer
                .line(end_line as usize)
                .map_or(0, |line| line.encode_utf16().count()) as u32
        };
        let start = ide_lsp::Position::new(start_line, 0);
        let end = ide_lsp::Position::new(end_line, end_character);
        let rope = tab.buffer.text();
        let source = rope
            .slice(rope.line_to_char(start_line as usize)..rope.line_to_char(end_line as usize + 1))
            .to_string();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&source, &mut hasher);
        let fingerprint = std::hash::Hasher::finish(&hasher);
        let window = InlayWindow {
            path: path.clone(),
            start_line,
            end_line,
            fingerprint,
            start,
            end,
        };
        if self.language.last_inlay_window.as_ref() == Some(&window) {
            if self
                .language
                .pending_inlay_window
                .as_ref()
                .is_some_and(|pending| pending.path == path)
            {
                self.language.pending_inlay_window = None;
                self.language.inlay_generation = self.language.inlay_generation.wrapping_add(1);
            }
            return;
        }
        if self.language.pending_inlay_window.as_ref() == Some(&window) {
            return;
        }
        self.cancel_lsp_request(LspRequestKind::InlayHints);
        self.language.pending_inlay_window = Some(window);
        let Some(sender) = self.language.lsp_sender.clone() else {
            return;
        };
        self.language.inlay_generation = self.language.inlay_generation.wrapping_add(1);
        let generation = self.language.inlay_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let request = this
                .update(cx, |ide, _| {
                    if ide.language.inlay_generation != generation {
                        return None;
                    }
                    let pending = ide.language.pending_inlay_window.take()?;
                    ide.language.last_inlay_window = Some(pending.clone());
                    ide.cancel_lsp_request(LspRequestKind::InlayHints);
                    let request_id = ide.start_lsp_request();
                    ide.language.inlay_request_id = request_id;
                    let (reply, response) = tokio::sync::oneshot::channel();
                    let _ = sender.send(LspCommand::InlayHints {
                        path: pending.path.clone(),
                        start: pending.start,
                        end: pending.end,
                        request_id,
                        reply,
                    });
                    Some((pending.path, response))
                })
                .ok()
                .flatten();
            if let Some((path, response)) = request
                && let Ok((hints, diagnostics)) = response.await
            {
                this.update(cx, |ide, cx| {
                    if ide.language.inlay_generation == generation {
                        ide.language.inlay_request_id = None;
                        ide.language
                            .inlay_hints
                            .retain(|(hint_path, _)| hint_path != &path);
                        ide.language.inlay_hints.push((path.clone(), hints));
                        for (path, diagnostics) in diagnostics {
                            ide.language
                                .lsp_diagnostics
                                .retain(|(old_path, _)| old_path != &path);
                            ide.language.lsp_diagnostics.push((path, diagnostics));
                        }
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn go_to_definition(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let Some(sender) = self.language.lsp_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::Definition {
            path,
            position,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Some((path, line))) = response.await {
                this.update(cx, |ide, cx| ide.open_file_at(path, line, cx))
                    .ok();
            }
        })
        .detach();
    }

    pub(crate) fn go_to_reference(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let Some(sender) = self.language.lsp_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::References {
            path,
            position,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(locations) = response.await {
                this.update(cx, |ide, cx| {
                    if let Some((path, line)) = locations.first().cloned() {
                        ide.open_file_at(path, line, cx);
                    } else {
                        ide.ui.status = "No references found".to_owned();
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn request_quick_fixes(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let diagnostics = self
            .language
            .lsp_diagnostics
            .iter()
            .filter(|(diagnostic_path, _)| diagnostic_path == &path)
            .flat_map(|(_, diagnostics)| {
                diagnostics
                    .iter()
                    .filter(|diagnostic| {
                        diagnostic.range.start.line <= position.line
                            && diagnostic.range.end.line >= position.line
                    })
                    .cloned()
            })
            .collect();
        let anchor = popup_anchor_at(&tab.buffer, self.preferences.font_size);
        let Some(sender) = self.language.lsp_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::CodeActions {
            path,
            position,
            diagnostics,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(fixes) = response.await {
                this.update(cx, |ide, cx| {
                    ide.language.quick_fixes = fixes;
                    ide.language.quick_fixes_anchor = anchor;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn request_rename(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if tab.binary {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let anchor = popup_anchor_at(&tab.buffer, self.preferences.font_size);
        let fallback = word_at_cursor(&tab.buffer);
        let Some(sender) = self.language.lsp_sender.clone() else {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::PrepareRename {
            path: path.clone(),
            position,
            reply,
        });
        cx.spawn(async move |this, cx| {
            let placeholder = response.await.ok().flatten().unwrap_or_default();
            let text = if placeholder.is_empty() {
                fallback
            } else {
                placeholder
            };
            this.update(cx, |ide, cx| {
                if !text.is_empty() {
                    ide.language.rename_prompt = Some(RenamePrompt {
                        path,
                        position,
                        text,
                        anchor,
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.language.rename_prompt.take() else {
            return;
        };
        let new_name = prompt.text.trim().to_owned();
        if new_name.is_empty() {
            cx.notify();
            return;
        }
        let Some(sender) = self.language.lsp_sender.clone() else {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::Rename {
            path: prompt.path,
            position: prompt.position,
            new_name,
            reply,
        });
        cx.spawn(async move |this, cx| {
            let result = response.await;
            this.update(cx, |ide, cx| match result {
                Ok(Some(edit)) => ide.apply_workspace_edit(edit, "Renamed symbol", cx),
                _ => {
                    ide.ui.status = ide.preferences.i18n.t("rename.failed").to_owned();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn set_hover_text(&mut self, text: Option<String>) {
        self.set_hover_info(text.map(|text| ide_lsp::HoverInfo {
            text,
            format: ide_lsp::HoverFormat::Markdown,
            range: None,
        }));
    }

    pub(crate) fn set_hover_info(&mut self, info: Option<ide_lsp::HoverInfo>) {
        self.language.hover_blocks.clear();
        self.language.hover_format = info
            .as_ref()
            .map_or(ide_lsp::HoverFormat::Markdown, |info| info.format);
        self.language.hover_range = info.as_ref().and_then(|info| info.range);
        if let Some(info) = &info {
            let translated = self.preferences.i18n.translate_hover(&info.text);
            self.language.hover_blocks = match info.format {
                ide_lsp::HoverFormat::Markdown => parse_hover_markdown(&translated),
                ide_lsp::HoverFormat::PlainText => vec![HoverBlock::Paragraph(translated)],
            };
        }
        self.language.hover_text = info.map(|info| info.text);
    }

    pub(crate) fn refresh_hover_translation(&mut self) {
        if self.language.hover_text.is_some() {
            let info = self
                .language
                .hover_text
                .clone()
                .map(|text| ide_lsp::HoverInfo {
                    text,
                    format: self.language.hover_format,
                    range: self.language.hover_range,
                });
            self.set_hover_info(info);
        }
    }

    pub(crate) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        let had_hover = self.language.hover_text.is_some();
        if self.language.hover_text.is_none()
            && self.language.last_hover_position.is_none()
            && self.language.hover_request_id.is_none()
        {
            return;
        }
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.language.hover_generation = self.language.hover_generation.wrapping_add(1);
        self.language.last_hover_position = None;
        self.language.hover_anchor = None;
        self.set_hover_text(None);
        if had_hover {
            cx.notify();
        }
    }

    pub(crate) fn schedule_hover_at(
        &mut self,
        path: PathBuf,
        line: u32,
        character: u32,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace
            .tabs
            .iter()
            .any(|tab| tab.path == path && !tab.lsp_enabled())
        {
            return;
        }
        let position = (path, line, character);
        if self.language.last_hover_position.as_ref() == Some(&position) {
            return;
        }
        self.cancel_lsp_request(LspRequestKind::Hover);
        self.language.last_hover_position = Some(position.clone());
        self.language.hover_generation = self.language.hover_generation.wrapping_add(1);
        let generation = self.language.hover_generation;
        if self.language.hover_text.is_some() {
            self.set_hover_text(None);
            cx.notify();
        }
        let (path, line, character) = position;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DEBOUNCE).await;
            this.update(cx, |ide, cx| {
                if ide.language.hover_generation == generation
                    && matches!(
                        ide.language.last_hover_position.as_ref(),
                        Some((current_path, current_line, current_character))
                            if current_path == &path
                                && *current_line == line
                                && *current_character == character
                    )
                {
                    ide.send_hover_request(path, line, character, generation, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn send_hover_request(
        &mut self,
        path: PathBuf,
        line: u32,
        character: u32,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace
            .tabs
            .iter()
            .any(|tab| tab.path == path && !tab.lsp_enabled())
        {
            return;
        }
        let position = ide_lsp::Position::new(line, character);
        let Some(sender) = self.language.lsp_sender.clone() else {
            return;
        };
        self.cancel_lsp_request(LspRequestKind::Hover);
        let request_id = self.start_lsp_request();
        self.language.hover_request_id = request_id;
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(LspCommand::Hover {
            path,
            position,
            request_id,
            reply,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(text) = response.await {
                this.update(cx, |ide, cx| {
                    if ide.language.hover_generation == generation {
                        ide.language.hover_request_id = None;
                        ide.set_hover_info(text);
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn apply_quick_fix(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.active_document().is_some_and(OpenDocument::safe_mode) {
            return;
        }
        let Some(fix) = self.language.quick_fixes.get(index).cloned() else {
            return;
        };
        self.language.quick_fixes.clear();
        self.apply_workspace_edit(fix.edit, &format!("Quick fix: {}", fix.title), cx);
    }

    /// Applies a `WorkspaceEdit` to closed files (atomically on disk) and then
    /// to open buffers, notifying the language server of each updated buffer.
    pub(crate) fn apply_workspace_edit(
        &mut self,
        edit: ide_lsp::WorkspaceEdit,
        action: &str,
        cx: &mut Context<Self>,
    ) {
        let root = self.workspace.root.clone();
        let open_documents = self
            .workspace
            .tabs
            .iter()
            .map(|tab| (tab.path.clone(), tab.buffer.to_string()))
            .collect::<HashMap<_, _>>();
        let action = action.to_owned();
        let task = cx.background_spawn(async move {
            ide_lsp::apply_workspace_edit(&root, &edit, &open_documents)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| match result {
                Ok(outcome) => {
                    // Rename/delete resources first so open buffers match the
                    // final paths before their updated text is applied.
                    if !outcome.resource_updates.is_empty() {
                        ide.apply_workspace_resources(outcome.resource_updates, cx);
                    }
                    let mut gutter_updates = Vec::new();
                    for (path, new) in outcome.open_updates {
                        let Some(index) =
                            ide.workspace.tabs.iter().position(|tab| tab.path == path)
                        else {
                            continue;
                        };
                        if ide.workspace.tabs[index].safe_mode() {
                            continue;
                        }
                        let old_rope = ide.workspace.tabs[index].buffer.text().clone();
                        let chars = ide.workspace.tabs[index].buffer.text().len_chars();
                        let change = ide.workspace.tabs[index].buffer.replace(0..chars, &new);
                        ide.finish_tab_edit(index, &old_rope, &change, cx);
                        if let Some(sender) = &ide.language.lsp_sender {
                            let _ = sender.send(LspCommand::Change {
                                path: path.clone(),
                                range: None,
                                text: new.clone(),
                            });
                        }
                        gutter_updates.push((path, new));
                    }
                    for (path, text) in gutter_updates {
                        ide.request_git_gutter(path, text, cx);
                    }
                    ide.ui.status = action;
                }
                Err(error) => ide.ui.status = format!("{action} failed: {error}"),
            })
            .ok();
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn open_goto_symbol(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let fallback = if tab.safe_mode() {
            Vec::new()
        } else {
            let text = tab.buffer.to_string();
            tab.syntax
                .outline_symbols(&text)
                .into_iter()
                .map(|symbol| SymbolItem {
                    name: symbol.name,
                    kind: symbol.kind,
                    line: symbol.line,
                })
                .collect()
        };
        let lsp_enabled = tab.lsp_enabled();
        self.language.symbols = fallback;
        self.cancel_search();
        self.ui.modal = Some(Modal::GotoSymbol);
        self.ui.query.clear();
        self.ui.command_index = 0;
        if lsp_enabled && let Some(sender) = self.language.lsp_sender.clone() {
            let (reply, response) = tokio::sync::oneshot::channel();
            let _ = sender.send(LspCommand::DocumentSymbols { path, reply });
            cx.spawn(async move |this, cx| {
                if let Ok(symbols) = response.await
                    && !symbols.is_empty()
                {
                    this.update(cx, |ide, cx| {
                        ide.language.symbols = symbols
                            .into_iter()
                            .map(|symbol| SymbolItem {
                                name: symbol.name,
                                kind: symbol.kind,
                                line: symbol.line,
                            })
                            .collect();
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn open_symbol_selection(&mut self, cx: &mut Context<Self>) {
        let query = self.ui.query.to_lowercase();
        let Some(symbol) = self
            .language
            .symbols
            .iter()
            .filter(|symbol| symbol_matches(symbol, &query))
            .nth(self.ui.command_index)
            .cloned()
        else {
            self.ui.modal = None;
            cx.notify();
            return;
        };
        let Some(path) = self.active_document().map(|tab| tab.path.clone()) else {
            self.ui.modal = None;
            cx.notify();
            return;
        };
        self.open_file_at(path, symbol.line + 1, cx);
    }
}

impl RustIde {
    pub(crate) fn apply_workspace_resources(
        &mut self,
        resources: Vec<ide_lsp::WorkspaceResourceUpdate>,
        cx: &mut Context<Self>,
    ) {
        for resource in resources {
            match resource {
                ide_lsp::WorkspaceResourceUpdate::Created(_) => {}
                ide_lsp::WorkspaceResourceUpdate::Renamed { old_uri, new_uri } => {
                    if let (Some(old), Some(new)) =
                        (ide_lsp::uri_path(&old_uri), ide_lsp::uri_path(&new_uri))
                    {
                        for entry in &mut self.workspace.entries {
                            if let Ok(relative) = entry.path.strip_prefix(&old) {
                                entry.path = new.join(relative);
                                entry.relative = entry
                                    .path
                                    .strip_prefix(&self.workspace.root)
                                    .unwrap_or(&entry.path)
                                    .to_path_buf();
                            }
                        }
                        for tab in &mut self.workspace.tabs {
                            if let Ok(relative) = tab.path.strip_prefix(&old) {
                                tab.path = new.join(relative);
                            }
                        }
                    }
                }
                ide_lsp::WorkspaceResourceUpdate::Deleted(uri) => {
                    if let Some(deleted) = ide_lsp::uri_path(&uri) {
                        self.capture_document_scrolls();
                        self.workspace
                            .entries
                            .retain(|entry| !entry.path.starts_with(&deleted));
                        let active_path = self.active_document().map(|tab| tab.path.clone());
                        let removed_paths = self
                            .workspace
                            .tabs
                            .iter()
                            .filter(|tab| tab.path.starts_with(&deleted))
                            .map(|tab| tab.path.clone())
                            .collect::<Vec<_>>();
                        self.workspace
                            .tabs
                            .retain(|tab| !tab.path.starts_with(&deleted));
                        for path in removed_paths {
                            self.release_document_state(&path);
                        }
                        self.editor.active = active_path
                            .and_then(|path| {
                                self.workspace.tabs.iter().position(|tab| tab.path == path)
                            })
                            .or_else(|| (!self.workspace.tabs.is_empty()).then_some(0));
                        if self.editor.split_view {
                            self.editor.split_tab = self
                                .editor
                                .split_tab
                                .filter(|index| *index < self.workspace.tabs.len())
                                .or(self.editor.active);
                        }
                        self.restore_document_scrolls();
                    }
                }
            }
        }
        self.refresh_workspace_entries(cx);
    }
}

pub(crate) fn string_path_prefix(prefix: &str) -> Option<(usize, String)> {
    let quote = prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| *ch == '"' || *ch == '\'')?;
    let tail = &prefix[quote.0 + quote.1.len_utf8()..];
    if tail.contains(quote.1) {
        return None;
    }
    let replace_start = quote.0 + quote.1.len_utf8();
    Some((prefix[..replace_start].chars().count(), tail.to_owned()))
}

pub(crate) fn string_path_prefix_in_line(
    rope: &ropey::Rope,
    cursor: usize,
) -> Option<(usize, String)> {
    let cursor = cursor.min(rope.len_chars());
    let line = rope.char_to_line(cursor);
    let line_start = rope.line_to_char(line);
    let prefix = rope.slice(line_start..cursor).to_string();
    let (start, typed) = string_path_prefix(&prefix)?;
    Some((line_start + start, typed))
}

pub(crate) fn cursor_lsp_position(buffer: &EditorBuffer) -> ide_lsp::Position {
    let rope = buffer.text();
    let cursor = buffer.cursor().min(rope.len_chars());
    let line = rope.char_to_line(cursor);
    let line_start = rope.line_to_char(line);
    let character = rope
        .slice(line_start..cursor)
        .chars()
        .map(char::len_utf16)
        .sum::<usize>() as u32;
    ide_lsp::Position::new(line as u32, character)
}

pub(crate) fn popup_anchor_at(buffer: &EditorBuffer, font_size: f32) -> (f32, f32) {
    let rope = buffer.text();
    let cursor = buffer.cursor().min(rope.len_chars());
    let line = rope.char_to_line(cursor);
    let line_start = rope.line_to_char(line);
    let column = rope.slice(line_start..cursor).chars().count();
    (
        320.0 + column as f32 * font_size * 0.602,
        56.0 + line as f32 * (font_size * 1.7).round(),
    )
}

pub(crate) fn word_at_cursor(buffer: &EditorBuffer) -> String {
    let rope = buffer.text();
    let chars = rope.chars().collect::<Vec<_>>();
    let mut cursor = buffer.cursor().min(chars.len());
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    if cursor < chars.len() && !is_word(chars[cursor]) && cursor > 0 && is_word(chars[cursor - 1]) {
        cursor -= 1;
    }
    let mut start = cursor;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = cursor;
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    chars[start..end].iter().collect()
}

pub(crate) fn complete_project_paths(
    root: &Path,
    source: &Path,
    typed: &str,
    _replace_start: usize,
) -> Vec<String> {
    let source_dir = source.parent().unwrap_or(root);
    let (parent, partial) = typed
        .rsplit_once('/')
        .map_or(("", typed), |(parent, partial)| (parent, partial));
    let search_dir = source_dir.join(parent);
    let Ok(relative_dir) = search_dir.strip_prefix(root) else {
        return Vec::new();
    };
    let max_depth = relative_dir.components().count().saturating_add(1);
    let mut matches = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .max_depth(Some(max_depth))
        .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some("target" | ".git")))
        .build()
        .flatten()
        .filter(|entry| entry.path().parent() == Some(search_dir.as_path()))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_lowercase().starts_with(&partial.to_lowercase()) {
                return None;
            }
            let is_dir = entry.file_type()?.is_dir();
            let mut candidate = if parent.is_empty() {
                name
            } else {
                format!("{parent}/{name}")
            };
            if is_dir {
                candidate.push('/');
            }
            Some(candidate)
        })
        .collect::<Vec<_>>();
    matches.sort();
    matches.truncate(40);
    matches
}

#[derive(Clone, Copy)]
pub(crate) enum NavigationDestination {
    TypeDefinition,
    Implementation,
}

impl RustIde {
    pub(crate) fn go_to_type_definition(&mut self, cx: &mut Context<Self>) {
        self.request_navigation(NavigationDestination::TypeDefinition, cx);
    }

    pub(crate) fn go_to_implementation(&mut self, cx: &mut Context<Self>) {
        self.request_navigation(NavigationDestination::Implementation, cx);
    }

    fn request_navigation(&mut self, destination: NavigationDestination, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let Some(sender) = self.language.lsp_sender.clone() else {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let sent = match destination {
            NavigationDestination::TypeDefinition => sender.send(LspCommand::TypeDefinition {
                path,
                position,
                reply,
            }),
            NavigationDestination::Implementation => sender.send(LspCommand::Implementation {
                path,
                position,
                reply,
            }),
        };
        if sent.is_err() {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        }
        let title = self.preferences.i18n.t(match destination {
            NavigationDestination::TypeDefinition => "goto.type_definition",
            NavigationDestination::Implementation => "goto.implementation",
        });
        let title = title.to_owned();
        cx.spawn(async move |this, cx| {
            let targets = response.await.unwrap_or_default();
            this.update(cx, |ide, cx| {
                ide.present_navigation_targets(targets, &title, cx)
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn present_navigation_targets(
        &mut self,
        targets: Vec<ide_lsp::NavigationTarget>,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        match targets.len() {
            0 => {
                self.ui.status = self.preferences.i18n.t("lsp.no_results").to_owned();
            }
            1 => self.open_location(&targets[0], cx),
            _ => {
                self.cancel_search();
                self.ui.navigation_title = title.to_owned();
                self.ui.navigation_picker = targets;
                self.ui.command_index = 0;
                self.ui.query.clear();
                self.ui.code_view = None;
                self.ui.modal = Some(Modal::NavigationPicker);
            }
        }
        cx.notify();
    }

    pub(crate) fn open_navigation_selection(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self
            .ui
            .navigation_picker
            .get(self.ui.command_index)
            .cloned()
        else {
            self.ui.modal = None;
            cx.notify();
            return;
        };
        self.ui.navigation_picker.clear();
        self.open_location(&target, cx);
        cx.notify();
    }

    pub(crate) fn open_workspace_symbols(&mut self, cx: &mut Context<Self>) {
        self.cancel_search();
        self.ui.modal = Some(Modal::WorkspaceSymbols);
        self.ui.query.clear();
        self.ui.command_index = 0;
        self.ui.code_view = None;
        self.language.workspace_symbols.clear();
        if self.language.lsp_sender.is_none() {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        }
        self.request_workspace_symbols(cx);
        cx.notify();
    }

    pub(crate) fn update_workspace_symbols(&mut self, cx: &mut Context<Self>) {
        if self.language.workspace_symbol_generation == 0 && self.ui.query.is_empty() {
            return;
        }
        self.request_workspace_symbols(cx);
    }

    fn request_workspace_symbols(&mut self, cx: &mut Context<Self>) {
        self.cancel_lsp_request(LspRequestKind::WorkspaceSymbols);
        let Some(sender) = self.language.lsp_sender.clone() else {
            return;
        };
        self.language.workspace_symbol_generation =
            self.language.workspace_symbol_generation.wrapping_add(1);
        let generation = self.language.workspace_symbol_generation;
        let query = self.ui.query.trim().to_owned();
        let request_id = self.start_lsp_request();
        self.language.workspace_symbol_request_id = request_id;
        let (reply, response) = tokio::sync::oneshot::channel();
        if sender
            .send(LspCommand::WorkspaceSymbols {
                query,
                request_id,
                reply,
            })
            .is_err()
        {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = response
                .await
                .unwrap_or_else(|_| Err("language server unavailable".to_owned()));
            this.update(cx, |ide, cx| {
                if ide.language.workspace_symbol_generation != generation {
                    return;
                }
                ide.language.workspace_symbol_request_id = None;
                match result {
                    Ok(symbols) => {
                        let root = &ide.workspace.root;
                        ide.language.workspace_symbols = symbols
                            .into_iter()
                            .filter(|symbol| symbol.path.starts_with(root))
                            .collect();
                        ide.ui.command_index = 0;
                    }
                    Err(error) => {
                        ide.ui.status = format!(
                            "{}: {error}",
                            ide.preferences.i18n.t("workspace_symbols.unavailable")
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn open_workspace_symbol_selection(&mut self, cx: &mut Context<Self>) {
        let query = self.ui.query.to_lowercase();
        let Some(symbol) = self
            .language
            .workspace_symbols
            .iter()
            .filter(|symbol| workspace_symbol_matches(symbol, &query))
            .nth(self.ui.command_index)
            .cloned()
        else {
            self.ui.modal = None;
            cx.notify();
            return;
        };
        let target = ide_lsp::NavigationTarget {
            path: symbol.path,
            line: symbol.line,
            character: symbol.character,
        };
        self.open_location(&target, cx);
        cx.notify();
    }

    pub(crate) fn open_call_hierarchy(&mut self, direction: CallDirection, cx: &mut Context<Self>) {
        if self.ui.modal == Some(Modal::CallHierarchy) && self.language.call_hierarchy.is_some() {
            self.expand_call_hierarchy(direction, cx);
            return;
        }
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let Some(sender) = self.language.lsp_sender.clone() else {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        if sender
            .send(LspCommand::PrepareCallHierarchy {
                path,
                position,
                reply,
            })
            .is_err()
        {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = response
                .await
                .unwrap_or_else(|_| Err("language server unavailable".to_owned()));
            this.update(cx, |ide, cx| match result {
                Ok(symbols) => {
                    if let Some(symbol) = symbols.into_iter().next() {
                        ide.request_call_hierarchy(symbol, direction, cx);
                    } else {
                        ide.ui.status = ide
                            .preferences
                            .i18n
                            .t("call_hierarchy.no_symbol")
                            .to_owned();
                    }
                }
                Err(error) => {
                    ide.ui.status = format!(
                        "{}: {error}",
                        ide.preferences.i18n.t("call_hierarchy.unavailable")
                    );
                }
            })
            .ok();
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn expand_call_hierarchy(
        &mut self,
        direction: CallDirection,
        cx: &mut Context<Self>,
    ) {
        let selected = self.language.call_hierarchy.as_ref().and_then(|state| {
            state
                .items
                .get(state.index)
                .map(|call| call.symbol.clone())
                .or_else(|| state.items.is_empty().then(|| state.root.clone()))
        });
        if let Some(symbol) = selected {
            self.request_call_hierarchy(symbol, direction, cx);
        }
    }

    pub(crate) fn request_call_hierarchy(
        &mut self,
        symbol: ide_lsp::CallHierarchySymbol,
        direction: CallDirection,
        cx: &mut Context<Self>,
    ) {
        let Some(sender) = self.language.lsp_sender.clone() else {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        self.cancel_search();
        self.ui.query.clear();
        self.ui.code_view = None;
        self.language.call_hierarchy_generation =
            self.language.call_hierarchy_generation.wrapping_add(1);
        let generation = self.language.call_hierarchy_generation;
        self.language.call_hierarchy = Some(CallHierarchyState {
            root: symbol.clone(),
            direction,
            items: Vec::new(),
            index: 0,
            loading: true,
        });
        self.ui.modal = Some(Modal::CallHierarchy);
        let (reply, response) = tokio::sync::oneshot::channel();
        let sent = match direction {
            CallDirection::Incoming => sender.send(LspCommand::IncomingCalls {
                item: symbol,
                reply,
            }),
            CallDirection::Outgoing => sender.send(LspCommand::OutgoingCalls {
                item: symbol,
                reply,
            }),
        };
        if sent.is_err() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = response
                .await
                .unwrap_or_else(|_| Err("language server unavailable".to_owned()));
            this.update(cx, |ide, cx| {
                if ide.language.call_hierarchy_generation != generation {
                    return;
                }
                let message = match &result {
                    Ok(_) => None,
                    Err(error) => Some(format!(
                        "{}: {error}",
                        ide.preferences.i18n.t("call_hierarchy.unavailable")
                    )),
                };
                if let Some(state) = ide.language.call_hierarchy.as_mut() {
                    state.loading = false;
                    match result {
                        Ok(calls) => {
                            state.items = calls;
                            state.index = 0;
                        }
                        Err(_) => {
                            state.items.clear();
                        }
                    }
                }
                if let Some(message) = message {
                    ide.ui.status = message;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn select_call_hierarchy(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self
            .language
            .call_hierarchy
            .as_ref()
            .and_then(|state| state.items.get(state.index))
            .map(|call| ide_lsp::NavigationTarget {
                path: call.symbol.path.clone(),
                line: call.call_lines.first().copied().unwrap_or(call.symbol.line),
                character: call.symbol.character,
            })
        else {
            return;
        };
        self.language.call_hierarchy = None;
        self.open_location(&target, cx);
        cx.notify();
    }

    pub(crate) fn expand_macro_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled() {
            return;
        }
        let path = tab.path.clone();
        let position = cursor_lsp_position(&tab.buffer);
        let Some(sender) = self.language.lsp_sender.clone() else {
            self.ui.status = self.preferences.i18n.t("lsp.unavailable").to_owned();
            cx.notify();
            return;
        };
        self.cancel_lsp_request(LspRequestKind::MacroExpansion);
        self.language.macro_generation = self.language.macro_generation.wrapping_add(1);
        let generation = self.language.macro_generation;
        let request_id = self.start_lsp_request();
        self.language.macro_request_id = request_id;
        let (reply, response) = tokio::sync::oneshot::channel();
        if sender
            .send(LspCommand::ExpandMacro {
                path,
                position,
                request_id,
                reply,
            })
            .is_err()
        {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = response
                .await
                .unwrap_or_else(|_| Err("language server unavailable".to_owned()));
            this.update(cx, |ide, cx| {
                if ide.language.macro_generation != generation {
                    return;
                }
                ide.language.macro_request_id = None;
                match result {
                    Ok(Some(expansion)) => {
                        let title = ide.preferences.i18n.t("macro.title").to_owned();
                        ide.ui.code_view = Some(CodeView {
                            title: format!("{title} · {}", expansion.name),
                            subtitle: expansion.name,
                            code: expansion.expansion,
                            language: SourceLanguage::Rust,
                            copyable: true,
                        });
                        ide.ui.modal = Some(Modal::CodeView);
                        ide.ui.query.clear();
                    }
                    Ok(None) => {
                        ide.ui.status = ide.preferences.i18n.t("macro.no_expansion").to_owned();
                    }
                    Err(error) => {
                        ide.ui.status =
                            format!("{}: {error}", ide.preferences.i18n.t("macro.failed"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn schedule_semantic_tokens(&mut self, cx: &mut Context<Self>) {
        if self.language.semantic_supported == Some(false) {
            return;
        }
        let Some(tab) = self.active_document() else {
            return;
        };
        if !tab.lsp_enabled()
            || tab
                .path
                .extension()
                .is_none_or(|extension| extension != "rs")
        {
            return;
        }
        let path = tab.path.clone();
        let revision = tab.revision;
        self.cancel_lsp_request(LspRequestKind::SemanticTokens);
        self.language.semantic_generation = self.language.semantic_generation.wrapping_add(1);
        let generation = self.language.semantic_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            let request = this
                .update(cx, |ide, _| {
                    if ide.language.semantic_generation != generation {
                        return None;
                    }
                    let sender = ide.language.lsp_sender.clone()?;
                    let tab = ide
                        .workspace
                        .tabs
                        .iter()
                        .find(|tab| tab.path == path && tab.revision == revision)?;
                    let _ = tab;
                    ide.cancel_lsp_request(LspRequestKind::SemanticTokens);
                    let request_id = ide.start_lsp_request();
                    ide.language.semantic_request_id = request_id;
                    let (reply, response) = tokio::sync::oneshot::channel();
                    sender
                        .send(LspCommand::SemanticTokens {
                            path: path.clone(),
                            revision,
                            request_id,
                            reply,
                        })
                        .ok()?;
                    Some(response)
                })
                .ok()
                .flatten();
            let Some(response) = request else {
                return;
            };
            let result = response
                .await
                .unwrap_or_else(|_| Err("language server unavailable".to_owned()));
            this.update(cx, |ide, cx| {
                if ide.language.semantic_generation != generation {
                    return;
                }
                ide.language.semantic_request_id = None;
                match result {
                    Ok(Some((revision, tokens))) => {
                        ide.language.semantic_supported = Some(true);
                        if let Some(tab) =
                            ide.workspace.tabs.iter_mut().find(|tab| tab.path == path)
                            && tab.revision == revision
                        {
                            let rope = tab.buffer.text().clone();
                            let spans = semantic_spans_from_tokens(&rope, &tokens);
                            if tab.set_semantic_spans(revision, spans) {
                                cx.notify();
                            }
                        }
                    }
                    Ok(None) => {
                        ide.language.semantic_supported = Some(false);
                        for tab in &mut ide.workspace.tabs {
                            tab.clear_semantic_spans();
                        }
                        cx.notify();
                    }
                    Err(_) => {
                        // Keep the Tree-sitter highlighting as the fallback.
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn copy_code_view(&mut self, cx: &mut Context<Self>) {
        if let Some(code) = self.ui.code_view.as_ref().map(|view| view.code.clone()) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(code));
            self.ui.status = self.preferences.i18n.t("intel.copied").to_owned();
            cx.notify();
        }
    }

    pub(crate) fn close_code_view(&mut self, cx: &mut Context<Self>) {
        if self.ui.modal == Some(Modal::CodeView) {
            self.ui.modal = None;
            self.ui.code_view = None;
            cx.notify();
        }
    }
}

pub(crate) fn workspace_symbol_matches(
    symbol: &ide_lsp::WorkspaceSymbolEntry,
    query: &str,
) -> bool {
    if query.is_empty() {
        return true;
    }
    fuzzy_match(&symbol.name, query)
        || fuzzy_match(&symbol.container, query)
        || fuzzy_match(&symbol.kind, query)
        || fuzzy_match(&symbol.path.to_string_lossy(), query)
}
