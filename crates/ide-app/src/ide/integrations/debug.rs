use super::*;

impl RustIde {
    pub(crate) fn start_debug_actor(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<DebugCommand>();
        self.debugger.debug_sender = Some(sender);
        let debug_task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                let mut adapter_path = path;
                let mut adapter: Option<ide_dap::DebugAdapter> = None;
                while let Some(command) = receiver.recv().await {
                    match command {
                        DebugCommand::SetExecutable(new_path) => {
                            adapter = None;
                            adapter_path = new_path;
                        }
                        DebugCommand::Start {
                            root,
                            bin_name,
                            breakpoints,
                            reply,
                        } => {
                            let result = async {
                                let program =
                                    ide_cargo::build_executable_for_bin(&root, bin_name.as_deref())
                                        .await
                                        .map_err(|error| error.to_string())?;
                                let mut session = ide_dap::DebugAdapter::spawn(&adapter_path)
                                    .await
                                    .map_err(|error| error.to_string())?;
                                session
                                    .initialize()
                                    .await
                                    .map_err(|error| error.to_string())?;
                                for (file, lines) in breakpoints {
                                    session
                                        .set_breakpoints(&file, &lines)
                                        .await
                                        .map_err(|error| error.to_string())?;
                                }
                                session
                                    .launch(&program, &root)
                                    .await
                                    .map_err(|error| error.to_string())?;
                                session
                                    .configuration_done()
                                    .await
                                    .map_err(|error| error.to_string())?;
                                let snapshot = wait_for_debug_snapshot(&mut session).await?;
                                adapter = Some(session);
                                Ok::<DebugSnapshot, String>(snapshot)
                            }
                            .await;
                            if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                adapter = None;
                            }
                            let _ = reply.send(result);
                        }
                        DebugCommand::Continue(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .continue_execution(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::Next(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .next(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::StepIn(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .step_in(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::StepOut(reply) => {
                            if let Some(session) = &mut adapter
                                && let Ok(Some(thread)) = session.first_thread_id().await
                            {
                                let result = session
                                    .step_out(thread)
                                    .await
                                    .map_err(|error| error.to_string());
                                let result = match result {
                                    Ok(_) => wait_for_debug_snapshot(session).await,
                                    Err(error) => Err(error),
                                };
                                if result.as_ref().is_ok_and(|snapshot| snapshot.terminated) {
                                    adapter = None;
                                }
                                let _ = reply.send(result);
                            }
                        }
                        DebugCommand::Stop => {
                            if let Some(session) = adapter.take() {
                                let _ = session.disconnect().await;
                            }
                        }
                        DebugCommand::SetBreakpoints { path, lines } => {
                            if let Some(session) = &mut adapter {
                                let _ = session.set_breakpoints(&path, &lines).await;
                            }
                        }
                    }
                }
            })
        });
        debug_task.detach();
    }

    pub(crate) fn start_debug(&mut self, cx: &mut Context<Self>) {
        let Some(sender) = self.debugger.debug_sender.clone() else {
            self.debugger.debug_status = "CodeLLDB is not ready".to_owned();
            cx.notify();
            return;
        };
        let root = self.workspace.root.clone();
        let bin_name = self
            .active_document()
            .and_then(|document| selected_bin(&root, &document.path));
        let breakpoints = self
            .debugger
            .breakpoints
            .iter()
            .map(|(path, lines)| {
                (
                    path.clone(),
                    lines.iter().map(|line| *line as u32).collect(),
                )
            })
            .collect();
        let (reply, response) = tokio::sync::oneshot::channel();
        let _ = sender.send(DebugCommand::Start {
            root,
            bin_name,
            breakpoints,
            reply,
        });
        self.debugger.debug_status = "Building and starting debugger…".to_owned();
        cx.spawn(async move |this, cx| {
            let result = response.await;
            this.update(cx, |ide, cx| {
                ide.debugger.debug_status = match result {
                    Ok(Ok(snapshot)) => {
                        ide.apply_debug_snapshot(snapshot);
                        ide.debugger.debug_status.clone()
                    }
                    Ok(Err(error)) => format!("Debug failed: {error}"),
                    Err(_) => "Debugger stopped unexpectedly".to_owned(),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn debug_command(&mut self, command: DebugCommand, cx: &mut Context<Self>) {
        if let Some(sender) = &self.debugger.debug_sender {
            let _ = sender.send(command);
        }
        cx.notify();
    }

    pub(crate) fn run_debug_step(&mut self, action: DebugButton, cx: &mut Context<Self>) {
        let Some(sender) = self.debugger.debug_sender.clone() else {
            return;
        };
        let (reply, response) = tokio::sync::oneshot::channel();
        let command = match action {
            DebugButton::Continue => DebugCommand::Continue(reply),
            DebugButton::Next => DebugCommand::Next(reply),
            DebugButton::StepIn => DebugCommand::StepIn(reply),
            DebugButton::StepOut => DebugCommand::StepOut(reply),
            _ => return,
        };
        let _ = sender.send(command);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(snapshot)) = response.await {
                this.update(cx, |ide, cx| {
                    ide.apply_debug_snapshot(snapshot);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn apply_debug_snapshot(&mut self, snapshot: DebugSnapshot) {
        self.debugger.debug_stack = snapshot.stack;
        self.debugger.debug_variables = snapshot.variables;
        self.debugger.execution_location = snapshot.location;
        self.debugger.debug_status = if snapshot.terminated {
            "Debug session ended".to_owned()
        } else {
            "Debugging".to_owned()
        };
        self.ui.panel_open = true;
    }

    pub(crate) fn toggle_breakpoint(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        let lines = self.debugger.breakpoints.entry(path.clone()).or_default();
        if !lines.insert(line + 1) {
            lines.remove(&(line + 1));
        }
        let updated = lines.iter().map(|line| *line as u32).collect::<Vec<_>>();
        if self.debugger.debug_status == "Debugging" {
            self.debug_command(
                DebugCommand::SetBreakpoints {
                    path,
                    lines: updated,
                },
                cx,
            );
        }
        cx.notify();
    }
}
