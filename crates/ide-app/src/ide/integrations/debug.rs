use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    time::Duration,
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use super::*;

const MAX_WATCH_EVALUATIONS: usize = 64;

pub(crate) fn parse_env_entries(text: &str) -> Vec<(String, String)> {
    text.split(['\n', ';'])
        .filter_map(|entry| {
            let entry = entry.trim();
            if entry.is_empty() {
                return None;
            }
            let (key, value) = entry.split_once('=')?;
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            Some((key.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn breakpoints_file(root: &Path) -> PathBuf {
    root.join(".rstx").join("breakpoints.json")
}

pub(crate) fn load_project_breakpoints(
    root: &Path,
) -> BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>> {
    let Ok(text) = std::fs::read_to_string(breakpoints_file(root)) else {
        return BTreeMap::new();
    };
    let Ok(stored) = serde_json::from_str::<StoredBreakpoints>(&text) else {
        return BTreeMap::new();
    };
    stored
        .files
        .into_iter()
        .filter(|(_, lines)| !lines.is_empty())
        .map(|(path, lines)| {
            let path = PathBuf::from(path);
            let path = if path.is_absolute() {
                path
            } else {
                root.join(path)
            };
            (path, lines)
        })
        .collect()
}

pub(crate) fn save_project_breakpoints(
    root: &Path,
    breakpoints: &BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>>,
) {
    let mut stored = StoredBreakpoints::default();
    for (path, lines) in breakpoints {
        if lines.is_empty() {
            continue;
        }
        let key = path
            .strip_prefix(root)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| path.clone())
            .display()
            .to_string();
        let lines = lines
            .iter()
            .map(|(line, breakpoint)| {
                let mut breakpoint = breakpoint.clone();
                breakpoint.verified = None;
                breakpoint.message = None;
                breakpoint.dap_id = None;
                (*line, breakpoint)
            })
            .collect();
        stored.files.insert(key, lines);
    }
    let path = breakpoints_file(root);
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        let _ = error;
        return;
    }
    if stored.files.is_empty() {
        if path.exists() {
            let _ = ide_editor::write_file_atomic(&path, "{\n  \"files\": {}\n}\n");
        }
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(&stored) else {
        return;
    };
    let _ = ide_editor::write_file_atomic(&path, &format!("{text}\n"));
}

/// Polls a startup step while still listening for a Stop request so a long
/// build or a slow adapter handshake can be cancelled immediately.
async fn cancelable_start<F: std::future::Future>(
    future: F,
    receiver: &mut UnboundedReceiver<DebugCommand>,
    deferred: &mut VecDeque<DebugCommand>,
) -> Option<F::Output> {
    tokio::pin!(future);
    loop {
        tokio::select! {
            result = &mut future => return Some(result),
            command = receiver.recv() => match command {
                Some(DebugCommand::Stop) | None => return None,
                Some(command) => deferred.push_back(command),
            },
        }
    }
}

struct DebugActor {
    adapter_path: PathBuf,
    adapter: Option<ide_dap::DebugAdapter>,
    selected_thread: Option<i64>,
    selected_frame: Option<i64>,
    watches: Vec<String>,
    last_start: Option<DebugStartRequest>,
}

impl DebugActor {
    fn new(adapter_path: PathBuf) -> Self {
        Self {
            adapter_path,
            adapter: None,
            selected_thread: None,
            selected_frame: None,
            watches: Vec::new(),
            last_start: None,
        }
    }

    fn send(&self, updates: &UnboundedSender<DebugUpdate>, update: DebugUpdate) {
        let _ = updates.send(update);
    }

    fn console(
        &self,
        updates: &UnboundedSender<DebugUpdate>,
        kind: ConsoleKind,
        text: impl Into<String>,
    ) {
        self.send(
            updates,
            DebugUpdate::Console(DebugConsoleLine {
                kind,
                text: text.into(),
            }),
        );
    }

    fn lifecycle(
        &self,
        updates: &UnboundedSender<DebugUpdate>,
        lifecycle: DebugLifecycle,
        message: Option<String>,
    ) {
        self.send(updates, DebugUpdate::Lifecycle { lifecycle, message });
    }

    async fn start(
        &mut self,
        request: DebugStartRequest,
        updates: &UnboundedSender<DebugUpdate>,
        receiver: &mut UnboundedReceiver<DebugCommand>,
        deferred: &mut VecDeque<DebugCommand>,
    ) {
        let DebugStartRequest {
            root,
            build,
            mut launch,
            inherit_env,
            breakpoints,
            watches,
        } = request;
        if let Some(previous) = self.adapter.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), previous.kill()).await;
        }
        self.selected_thread = None;
        self.selected_frame = None;
        self.watches = watches.clone();
        self.lifecycle(updates, DebugLifecycle::Building, None);
        self.console(
            updates,
            ConsoleKind::Info,
            format!("Building with profile '{}'…", build.profile),
        );

        let Some(build_result) = cancelable_start(
            ide_cargo::build_executable_with_options(&root, &build),
            receiver,
            deferred,
        )
        .await
        else {
            self.console(updates, ConsoleKind::Info, "Debug start cancelled");
            self.lifecycle(
                updates,
                DebugLifecycle::Terminated,
                Some("Debug start cancelled".to_owned()),
            );
            return;
        };
        let program = match build_result {
            Ok(program) => program,
            Err(error) => {
                let message = error.to_string();
                self.console(updates, ConsoleKind::Error, message.clone());
                self.lifecycle(updates, DebugLifecycle::Failed, Some(message));
                return;
            }
        };
        self.lifecycle(updates, DebugLifecycle::Starting, None);
        self.console(
            updates,
            ConsoleKind::Info,
            format!("Launching {}", program.display()),
        );

        let adapter_path = self.adapter_path.clone();
        let spawn = async {
            if inherit_env {
                ide_dap::DebugAdapter::spawn(&adapter_path).await
            } else {
                let mut command = tokio::process::Command::new(&adapter_path);
                command.env_clear();
                command.envs(launch.env.iter().cloned());
                ide_dap::DebugAdapter::spawn_command(command).await
            }
        };
        let Some(spawn_result) = cancelable_start(spawn, receiver, deferred).await else {
            self.console(updates, ConsoleKind::Info, "Debug start cancelled");
            self.lifecycle(
                updates,
                DebugLifecycle::Terminated,
                Some("Debug start cancelled".to_owned()),
            );
            return;
        };
        let mut session = match spawn_result {
            Ok(session) => session,
            Err(error) => {
                let message = format!("Could not start debug adapter: {error}");
                self.console(updates, ConsoleKind::Error, message.clone());
                self.lifecycle(updates, DebugLifecycle::Failed, Some(message));
                return;
            }
        };
        session.set_timeout(Duration::from_secs(30));

        let setup = async {
            session
                .initialize()
                .await
                .map_err(|error| format!("initialize failed: {error}"))?;
            self.send(
                updates,
                DebugUpdate::Capabilities(session.capabilities().clone()),
            );
            for (path, specs) in &breakpoints {
                let results = session
                    .set_breakpoints(path, specs)
                    .await
                    .map_err(|error| format!("setBreakpoints failed: {error}"))?;
                self.send(
                    updates,
                    DebugUpdate::BreakpointResults {
                        path: path.clone(),
                        results,
                    },
                );
            }
            launch.program = program;
            // When inheriting the environment the adapter already inherits the
            // IDE environment, so only explicit overrides are passed. When not
            // inheriting, the adapter was spawned with an empty environment and
            // receives exactly these variables.
            session
                .launch(&launch)
                .await
                .map_err(|error| format!("launch failed: {error}"))?;
            session
                .configuration_done()
                .await
                .map_err(|error| format!("configurationDone failed: {error}"))?;
            Ok::<(), String>(())
        };
        let Some(setup) = cancelable_start(setup, receiver, deferred).await else {
            let _ = tokio::time::timeout(Duration::from_secs(2), session.kill()).await;
            self.console(updates, ConsoleKind::Info, "Debug start cancelled");
            self.lifecycle(
                updates,
                DebugLifecycle::Terminated,
                Some("Debug start cancelled".to_owned()),
            );
            return;
        };
        if let Err(message) = setup {
            let _ = session.kill().await;
            self.console(updates, ConsoleKind::Error, message.clone());
            self.lifecycle(updates, DebugLifecycle::Failed, Some(message));
            return;
        }
        self.adapter = Some(session);
        self.lifecycle(updates, DebugLifecycle::Running, None);
    }

    async fn selected_thread_id(&mut self) -> Option<i64> {
        if let Some(thread_id) = self.selected_thread {
            return Some(thread_id);
        }
        let session = self.adapter.as_mut()?;
        match session.threads().await {
            Ok(threads) => {
                let id = threads.first().map(|thread| thread.id);
                self.selected_thread = id;
                id
            }
            Err(_) => None,
        }
    }

    async fn refresh_threads(
        &mut self,
        prefer_thread: Option<i64>,
        updates: &UnboundedSender<DebugUpdate>,
    ) {
        let Some(session) = self.adapter.as_mut() else {
            return;
        };
        let threads = match session.threads().await {
            Ok(threads) => threads,
            Err(error) => {
                let error = error.to_string();
                self.console(updates, ConsoleKind::Error, error);
                return;
            }
        };
        let selected = prefer_thread
            .or(self.selected_thread)
            .filter(|id| threads.iter().any(|thread| thread.id == *id))
            .or_else(|| threads.first().map(|thread| thread.id));
        self.selected_thread = selected;
        self.send(updates, DebugUpdate::Threads { threads, selected });
    }

    async fn load_frame(
        &mut self,
        frame_id: i64,
        location: Option<(PathBuf, usize)>,
        updates: &UnboundedSender<DebugUpdate>,
    ) {
        let (scopes, initial, scope_error) = {
            let Some(session) = self.adapter.as_mut() else {
                return;
            };
            let (scopes, scope_error) = match session.scopes(frame_id).await {
                Ok(scopes) => (scopes, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            };
            let mut initial = Vec::new();
            for scope in &scopes {
                if scope.variables_reference <= 0 || scope.expensive {
                    continue;
                }
                let result = session
                    .variables(scope.variables_reference)
                    .await
                    .map_err(|error| error.to_string());
                initial.push((scope.variables_reference, result));
            }
            (scopes, initial, scope_error)
        };
        if let Some(error) = scope_error {
            self.console(updates, ConsoleKind::Error, error);
        }
        self.selected_frame = Some(frame_id);
        self.send(
            updates,
            DebugUpdate::SelectedFrame {
                frame_id: Some(frame_id),
                scopes,
                initial,
                location: location.clone(),
            },
        );
        self.send(updates, DebugUpdate::Location(location));
    }

    async fn refresh_stopped(
        &mut self,
        thread_id: Option<i64>,
        updates: &UnboundedSender<DebugUpdate>,
    ) {
        self.refresh_threads(thread_id, updates).await;
        let Some(session) = self.adapter.as_mut() else {
            return;
        };
        let Some(thread_id) = self.selected_thread else {
            return;
        };
        let (frames, stack_error) = match session.stack_trace(thread_id).await {
            Ok(frames) => (frames, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        if let Some(error) = stack_error {
            self.console(updates, ConsoleKind::Error, error);
        }
        let selected = frames.first().map(|frame| frame.id);
        self.send(
            updates,
            DebugUpdate::Frames {
                thread_id,
                frames: frames.clone(),
                selected_frame: selected,
            },
        );
        if let Some(frame) = frames.first() {
            let location = frame.location().map(|(path, line)| (path.clone(), line));
            self.load_frame(frame.id, location, updates).await;
        } else {
            self.send(
                updates,
                DebugUpdate::SelectedFrame {
                    frame_id: None,
                    scopes: Vec::new(),
                    initial: Vec::new(),
                    location: None,
                },
            );
        }
        self.evaluate_watches(updates).await;
    }

    async fn evaluate_watches(&mut self, updates: &UnboundedSender<DebugUpdate>) {
        let watches = self
            .watches
            .iter()
            .take(MAX_WATCH_EVALUATIONS)
            .cloned()
            .collect::<Vec<_>>();
        if watches.is_empty() {
            return;
        }
        let Some(session) = self.adapter.as_mut() else {
            return;
        };
        let frame = self.selected_frame;
        let mut results = Vec::new();
        for expression in watches {
            let result = session
                .evaluate(&expression, frame, ide_dap::EvaluateContext::Watch)
                .await
                .map_err(|error| error.to_string());
            results.push((expression, result));
        }
        self.send(updates, DebugUpdate::Watches(results));
    }

    async fn process_events(&mut self, updates: &UnboundedSender<DebugUpdate>) {
        let events = match self.adapter.as_mut() {
            Some(session) => session.take_events(),
            None => return,
        };
        if events.is_empty() {
            return;
        }
        self.process_event_batch(events, updates).await;
    }

    async fn process_event_batch(
        &mut self,
        events: Vec<ide_dap::DapEvent>,
        updates: &UnboundedSender<DebugUpdate>,
    ) {
        let mut stopped_thread = None;
        let mut refresh_threads = false;
        let mut terminated = false;
        for event in events {
            match event.event.as_str() {
                "initialized" => {
                    self.console(updates, ConsoleKind::Info, "Debug adapter initialized");
                }
                "stopped" => {
                    let reason = event.reason().unwrap_or("unknown");
                    let thread_id = event.thread_id().or(self.selected_thread);
                    if thread_id.is_some() {
                        self.selected_thread = thread_id;
                    }
                    self.console(updates, ConsoleKind::Info, format!("Paused ({reason})"));
                    self.lifecycle(
                        updates,
                        DebugLifecycle::Stopped,
                        Some(format!("Paused ({reason})")),
                    );
                    stopped_thread = Some(thread_id);
                }
                "continued" => {
                    self.lifecycle(updates, DebugLifecycle::Running, None);
                    self.send(updates, DebugUpdate::Location(None));
                }
                "output" => {
                    let text = event.output().unwrap_or_default();
                    let kind = if event.category() == Some("stderr") {
                        ConsoleKind::Error
                    } else {
                        ConsoleKind::Output
                    };
                    for line in text.split_inclusive('\n') {
                        let trimmed = line.trim_end_matches(['\r', '\n']);
                        if !trimmed.is_empty() {
                            self.console(updates, kind, trimmed.to_owned());
                        }
                    }
                }
                "breakpoint" => {
                    let breakpoint = event.body.get("breakpoint");
                    if let Some(id) = breakpoint
                        .and_then(|point| point.get("id"))
                        .and_then(serde_json::Value::as_i64)
                    {
                        let verified = breakpoint
                            .and_then(|point| point.get("verified"))
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false);
                        let message = breakpoint
                            .and_then(|point| point.get("message"))
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned);
                        self.send(
                            updates,
                            DebugUpdate::BreakpointChanged {
                                id,
                                verified,
                                message,
                            },
                        );
                    }
                }
                "thread" => {
                    let reason = event.reason().unwrap_or("changed");
                    self.console(updates, ConsoleKind::Info, format!("Thread {reason}"));
                    refresh_threads = true;
                }
                "module" => {
                    let reason = event.reason().unwrap_or("changed");
                    let name = event
                        .body
                        .get("module")
                        .and_then(|module| module.get("name"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("module");
                    self.console(updates, ConsoleKind::Info, format!("{name} {reason}"));
                }
                "exited" => {
                    let code = event
                        .body
                        .get("exitCode")
                        .and_then(serde_json::Value::as_i64);
                    self.console(
                        updates,
                        ConsoleKind::Info,
                        match code {
                            Some(code) => format!("Process exited with code {code}"),
                            None => "Process exited".to_owned(),
                        },
                    );
                }
                "terminated" => {
                    terminated = true;
                }
                other => {
                    self.console(updates, ConsoleKind::Info, format!("Event: {other}"));
                }
            }
        }
        if let Some(thread_id) = stopped_thread {
            self.refresh_stopped(thread_id, updates).await;
        } else if refresh_threads {
            self.refresh_threads(None, updates).await;
        }
        if terminated {
            if let Some(session) = self.adapter.take() {
                let _ = tokio::time::timeout(Duration::from_secs(2), session.kill()).await;
            }
            self.selected_thread = None;
            self.selected_frame = None;
            self.lifecycle(
                updates,
                DebugLifecycle::Terminated,
                Some("Debug session ended".to_owned()),
            );
        }
    }

    async fn handle_command(
        &mut self,
        command: DebugCommand,
        updates: &UnboundedSender<DebugUpdate>,
        receiver: &mut UnboundedReceiver<DebugCommand>,
        deferred: &mut VecDeque<DebugCommand>,
    ) {
        match command {
            DebugCommand::SetExecutable(new_path) => {
                self.adapter_path = new_path;
            }
            DebugCommand::Start(request) => {
                self.last_start = Some((*request).clone());
                self.start(*request, updates, receiver, deferred).await;
            }
            DebugCommand::Restart => {
                let Some(request) = self.last_start.clone() else {
                    self.lifecycle(
                        updates,
                        DebugLifecycle::Failed,
                        Some("There is no previous debug session to restart".to_owned()),
                    );
                    return;
                };
                if let Some(session) = self.adapter.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(2), session.kill()).await;
                }
                self.start(request, updates, receiver, deferred).await;
            }
            DebugCommand::Stop => {
                self.lifecycle(updates, DebugLifecycle::Terminating, None);
                if let Some(session) = self.adapter.take() {
                    let _ = session.disconnect().await;
                }
                self.selected_thread = None;
                self.selected_frame = None;
                self.lifecycle(
                    updates,
                    DebugLifecycle::Terminated,
                    Some("Debugger stopped".to_owned()),
                );
            }
            DebugCommand::Continue => {
                let Some(thread_id) = self.selected_thread_id().await else {
                    self.console(updates, ConsoleKind::Error, "No stopped thread to continue");
                    return;
                };
                let result = match self.adapter.as_mut() {
                    Some(session) => session.continue_execution(thread_id).await,
                    None => return,
                };
                match result {
                    Ok(_) => self.lifecycle(updates, DebugLifecycle::Running, None),
                    Err(error) => {
                        self.console(updates, ConsoleKind::Error, error.to_string());
                    }
                }
            }
            DebugCommand::Pause => {
                let Some(thread_id) = self.selected_thread_id().await else {
                    self.console(updates, ConsoleKind::Error, "No running thread to pause");
                    return;
                };
                let result = match self.adapter.as_mut() {
                    Some(session) => session.pause(thread_id).await,
                    None => return,
                };
                if let Err(error) = result {
                    self.console(updates, ConsoleKind::Error, error.to_string());
                }
            }
            DebugCommand::StepOver | DebugCommand::StepIn | DebugCommand::StepOut => {
                let Some(thread_id) = self.selected_thread_id().await else {
                    self.console(updates, ConsoleKind::Error, "No stopped thread to step");
                    return;
                };
                let result = match (self.adapter.as_mut(), command) {
                    (Some(session), DebugCommand::StepOver) => session.next(thread_id).await,
                    (Some(session), DebugCommand::StepIn) => session.step_in(thread_id).await,
                    (Some(session), DebugCommand::StepOut) => session.step_out(thread_id).await,
                    _ => return,
                };
                match result {
                    Ok(_) => self.lifecycle(updates, DebugLifecycle::Running, None),
                    Err(error) => {
                        self.console(updates, ConsoleKind::Error, error.to_string());
                    }
                }
            }
            DebugCommand::SetBreakpoints { path, specs } => {
                let Some(session) = self.adapter.as_mut() else {
                    return;
                };
                match session.set_breakpoints(&path, &specs).await {
                    Ok(results) => {
                        self.send(updates, DebugUpdate::BreakpointResults { path, results });
                    }
                    Err(error) => {
                        self.console(updates, ConsoleKind::Error, error.to_string());
                    }
                }
            }
            DebugCommand::SelectThread(thread_id) => {
                self.selected_thread = Some(thread_id);
                self.selected_frame = None;
                let Some(session) = self.adapter.as_mut() else {
                    return;
                };
                let frames = match session.stack_trace(thread_id).await {
                    Ok(frames) => frames,
                    Err(error) => {
                        let error = error.to_string();
                        self.console(updates, ConsoleKind::Error, error);
                        Vec::new()
                    }
                };
                let selected = frames.first().map(|frame| frame.id);
                self.send(
                    updates,
                    DebugUpdate::Frames {
                        thread_id,
                        frames: frames.clone(),
                        selected_frame: selected,
                    },
                );
                if let Some(frame) = frames.first() {
                    let location = frame.location().map(|(path, line)| (path.clone(), line));
                    self.load_frame(frame.id, location, updates).await;
                }
                self.evaluate_watches(updates).await;
            }
            DebugCommand::SelectFrame(frame_id) => {
                let location = {
                    let Some(session) = self.adapter.as_mut() else {
                        return;
                    };
                    let Some(thread_id) = self.selected_thread else {
                        return;
                    };
                    session
                        .stack_trace(thread_id)
                        .await
                        .ok()
                        .and_then(|frames| {
                            frames
                                .into_iter()
                                .find(|frame| frame.id == frame_id)
                                .and_then(|frame| frame.location().map(|(p, l)| (p.clone(), l)))
                        })
                };
                self.load_frame(frame_id, location, updates).await;
                self.evaluate_watches(updates).await;
            }
            DebugCommand::ExpandVariable(reference) => {
                let Some(session) = self.adapter.as_mut() else {
                    return;
                };
                let result = session
                    .variables(reference)
                    .await
                    .map_err(|error| error.to_string());
                self.send(updates, DebugUpdate::Variables { reference, result });
            }
            DebugCommand::Evaluate {
                expression,
                context,
            } => {
                let Some(session) = self.adapter.as_mut() else {
                    let error = "No active debug session".to_owned();
                    self.send(
                        updates,
                        DebugUpdate::Evaluate {
                            expression,
                            context,
                            result: Err(error),
                        },
                    );
                    return;
                };
                let frame = self.selected_frame;
                let mut result = session
                    .evaluate(&expression, frame, context)
                    .await
                    .map_err(|error| error.to_string());
                // CodeLLDB's REPL context defaults to LLDB command syntax and
                // requires `?` for Rust expressions. Retry once on failure so
                // the console accepts natural expressions while still letting
                // adapter-backed commands (like `bt`) work as-is.
                if context == ide_dap::EvaluateContext::Repl
                    && result.is_err()
                    && !expression.trim_start().starts_with('?')
                {
                    let expression_syntax = format!("?{expression}");
                    if let Ok(value) = session.evaluate(&expression_syntax, frame, context).await {
                        result = Ok(value);
                    }
                }
                self.send(
                    updates,
                    DebugUpdate::Evaluate {
                        expression,
                        context,
                        result,
                    },
                );
            }
            DebugCommand::SetWatches(watches) => {
                self.watches = watches.into_iter().take(MAX_WATCH_EVALUATIONS).collect();
                self.evaluate_watches(updates).await;
            }
        }
    }
}

enum ActorWake {
    Command(Option<DebugCommand>),
    Adapter(Result<ide_dap::DapEvent, String>),
}

async fn debug_actor_loop(
    adapter_path: PathBuf,
    mut receiver: UnboundedReceiver<DebugCommand>,
    updates: UnboundedSender<DebugUpdate>,
) {
    let mut actor = DebugActor::new(adapter_path);
    let mut deferred = VecDeque::new();
    loop {
        actor.process_events(&updates).await;
        if let Some(command) = deferred.pop_front() {
            actor
                .handle_command(command, &updates, &mut receiver, &mut deferred)
                .await;
            continue;
        }
        let wake = if let Some(session) = actor.adapter.as_mut() {
            tokio::select! {
                biased;
                command = receiver.recv() => ActorWake::Command(command),
                result = session.wait_for_any_event(&[]) => {
                    ActorWake::Adapter(result.map_err(|error| error.to_string()))
                },
            }
        } else {
            ActorWake::Command(receiver.recv().await)
        };
        match wake {
            ActorWake::Command(Some(command)) => {
                actor
                    .handle_command(command, &updates, &mut receiver, &mut deferred)
                    .await
            }
            ActorWake::Command(None) => {
                if let Some(session) = actor.adapter.take() {
                    let _ = session.kill().await;
                }
                break;
            }
            ActorWake::Adapter(Ok(event)) => {
                actor.process_event_batch(vec![event], &updates).await;
            }
            ActorWake::Adapter(Err(error)) => {
                if let Some(session) = actor.adapter.take() {
                    let _ = session.kill().await;
                }
                actor.selected_thread = None;
                actor.selected_frame = None;
                let message = format!("Debug adapter closed: {error}");
                actor.console(&updates, ConsoleKind::Error, message.clone());
                actor.lifecycle(&updates, DebugLifecycle::Failed, Some(message));
            }
        }
    }
}

impl RustIde {
    pub(crate) fn start_debug_actor(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<DebugCommand>();
        self.debugger.debug_sender = Some(sender);
        let (updates, mut update_receiver) = tokio::sync::mpsc::unbounded_channel::<DebugUpdate>();
        cx.spawn(async move |this, cx| {
            while let Some(update) = update_receiver.recv().await {
                let updated = this.update(cx, |ide, cx| ide.apply_debug_update(update, cx));
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        let actor_task = cx.background_spawn(async move {
            run_tokio_runtime(debug_actor_loop(path, receiver, updates))
        });
        actor_task.detach();
    }

    pub(crate) fn apply_debug_update(&mut self, update: DebugUpdate, cx: &mut Context<Self>) {
        let location = match &update {
            DebugUpdate::SelectedFrame { location, .. } => location.clone(),
            DebugUpdate::Location(location) => location.clone(),
            _ => None,
        };
        let should_reveal = matches!(
            update,
            DebugUpdate::SelectedFrame { .. } | DebugUpdate::Location(_)
        );
        if let DebugUpdate::Lifecycle { lifecycle, .. } = &update
            && matches!(
                lifecycle,
                DebugLifecycle::Stopped | DebugLifecycle::Running | DebugLifecycle::Building
            )
        {
            self.ui.panel_open = true;
            self.ui.panel_tab = PanelTab::Debug;
        }
        self.debugger.apply_update(update);
        if should_reveal
            && let Some((path, line)) = location
            && path.is_file()
        {
            self.open_file_at(path, line, cx);
        }
        cx.notify();
    }

    pub(crate) fn debug_config_snapshot(&self) -> DebugConfig {
        self.preferences.debug_config.clone()
    }

    pub(crate) fn start_debug(&mut self, cx: &mut Context<Self>) {
        if let Some(previous) = self.ui.panel_input {
            self.finish_debug_panel_input(previous, cx);
            self.persist_preferences();
        }
        let Some(sender) = self.debugger.debug_sender.clone() else {
            let message = self.preferences.i18n.t("debug.unavailable").to_owned();
            self.debugger.lifecycle = DebugLifecycle::Failed;
            self.debugger.status_message = Some(message.clone());
            self.debugger.push_console(ConsoleKind::Error, message);
            cx.notify();
            return;
        };
        let config = self.debug_config_snapshot();
        let root = self.workspace.root.clone();
        let active = self.active_document().map(|tab| tab.path.clone());
        let selected_bin = active.as_deref().and_then(|path| selected_bin(&root, path));
        let bin = config
            .binary
            .trim()
            .is_empty()
            .then_some(selected_bin.clone())
            .flatten();
        let package = (!config.package.trim().is_empty()).then(|| config.package.trim().to_owned());
        let build = ide_cargo::BuildOptions {
            package: package.clone(),
            bin,
            profile: config.profile.clone(),
            extra_args: split_program_arguments(&config.cargo_args),
        };
        let cwd = if config.cwd.trim().is_empty() {
            None
        } else {
            let path = PathBuf::from(config.cwd.trim());
            Some(if path.is_absolute() {
                path
            } else {
                root.join(path)
            })
        };
        let env = parse_env_entries(&config.env);
        let launch = ide_dap::LaunchConfiguration {
            program: PathBuf::new(),
            args: split_program_arguments(&config.program_args),
            cwd,
            env,
            stop_on_entry: config.stop_on_entry,
            profile: config.profile.clone(),
        };
        let breakpoints = self.debugger.all_breakpoints();
        let watches = self
            .debugger
            .watches
            .iter()
            .map(|watch| watch.expression.clone())
            .collect::<Vec<_>>();
        let request = DebugStartRequest {
            root,
            build,
            launch,
            inherit_env: config.inherit_env,
            breakpoints,
            watches,
        };
        let _ = sender.send(DebugCommand::Start(Box::new(request)));
        self.debugger.lifecycle = DebugLifecycle::Building;
        self.debugger.status_message =
            Some(self.preferences.i18n.t("debug.status.starting").to_owned());
        self.ui.panel_open = true;
        self.ui.panel_tab = PanelTab::Debug;
        self.terminal.focused = false;
        cx.notify();
    }

    pub(crate) fn debug_command(&mut self, command: DebugCommand, cx: &mut Context<Self>) {
        if let Some(sender) = &self.debugger.debug_sender {
            let _ = sender.send(command);
        }
        cx.notify();
    }

    pub(crate) fn run_debug_step(&mut self, action: DebugButton, cx: &mut Context<Self>) {
        let lifecycle = self.debugger.lifecycle;
        match action {
            DebugButton::Continue if lifecycle.can_continue() => {
                self.debug_command(DebugCommand::Continue, cx);
            }
            DebugButton::Pause if lifecycle.can_pause() => {
                self.debug_command(DebugCommand::Pause, cx);
            }
            DebugButton::Next if lifecycle.can_step() => {
                self.debugger.lifecycle = DebugLifecycle::Running;
                self.debug_command(DebugCommand::StepOver, cx);
            }
            DebugButton::StepIn if lifecycle.can_step() => {
                self.debugger.lifecycle = DebugLifecycle::Running;
                self.debug_command(DebugCommand::StepIn, cx);
            }
            DebugButton::StepOut if lifecycle.can_step() => {
                self.debugger.lifecycle = DebugLifecycle::Running;
                self.debug_command(DebugCommand::StepOut, cx);
            }
            DebugButton::Restart if lifecycle.can_restart() => {
                self.restart_debug(cx);
            }
            DebugButton::Stop if lifecycle.can_stop() => {
                self.stop_debug(cx);
            }
            DebugButton::Start if lifecycle.can_start() => {
                self.start_debug(cx);
            }
            _ => {}
        }
    }

    pub(crate) fn stop_debug(&mut self, cx: &mut Context<Self>) {
        if self.debugger.lifecycle.can_stop() {
            self.debugger.lifecycle = DebugLifecycle::Terminating;
            self.debug_command(DebugCommand::Stop, cx);
        }
    }

    pub(crate) fn restart_debug(&mut self, cx: &mut Context<Self>) {
        if self.debugger.lifecycle.can_restart() {
            self.debugger.lifecycle = DebugLifecycle::Building;
            self.debug_command(DebugCommand::Restart, cx);
        } else if self.debugger.lifecycle.can_start() {
            self.start_debug(cx);
        }
    }

    pub(crate) fn select_debug_thread(&mut self, thread_id: i64, cx: &mut Context<Self>) {
        self.debugger.selected_thread = Some(thread_id);
        self.debug_command(DebugCommand::SelectThread(thread_id), cx);
    }

    pub(crate) fn select_debug_frame(
        &mut self,
        frame: &ide_dap::StackFrame,
        cx: &mut Context<Self>,
    ) {
        self.debugger.selected_frame = Some(frame.id);
        if let Some((path, line)) = frame.location()
            && path.is_file()
        {
            self.open_file_at(path.clone(), line, cx);
        }
        self.debug_command(DebugCommand::SelectFrame(frame.id), cx);
    }

    pub(crate) fn toggle_variable(&mut self, reference: i64, cx: &mut Context<Self>) {
        let Some(node) = find_node_mut(&mut self.debugger.variables, reference) else {
            return;
        };
        if node.expanded {
            node.expanded = false;
        } else if node.expandable() {
            node.loading = true;
            node.error = None;
            self.debug_command(DebugCommand::ExpandVariable(reference), cx);
        }
        cx.notify();
    }

    pub(crate) fn submit_debug_console(&mut self, cx: &mut Context<Self>) {
        let expression = self.debugger.console_input.trim().to_owned();
        if expression.is_empty() {
            return;
        }
        self.debugger.console_input.clear();
        self.debugger
            .push_console(ConsoleKind::Input, format!("> {expression}"));
        self.debugger.push_history(expression.clone());
        self.debug_command(
            DebugCommand::Evaluate {
                expression,
                context: ide_dap::EvaluateContext::Repl,
            },
            cx,
        );
    }

    pub(crate) fn add_debug_watch(&mut self, cx: &mut Context<Self>) {
        let expression = self.debugger.watch_input.trim().to_owned();
        if expression.is_empty() {
            return;
        }
        self.debugger.watch_input.clear();
        if !self
            .debugger
            .watches
            .iter()
            .any(|watch| watch.expression == expression)
        {
            self.debugger.watches.push(WatchState {
                expression,
                ..WatchState::default()
            });
        }
        self.sync_debug_watches(cx);
    }

    pub(crate) fn remove_debug_watch(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.debugger.watches.len() {
            self.debugger.watches.remove(index);
            self.sync_debug_watches(cx);
        }
    }

    fn sync_debug_watches(&mut self, cx: &mut Context<Self>) {
        let watches = self
            .debugger
            .watches
            .iter()
            .map(|watch| watch.expression.clone())
            .collect();
        if self.debugger.lifecycle.is_active() && self.debugger.debug_sender.is_some() {
            self.debug_command(DebugCommand::SetWatches(watches), cx);
        }
        cx.notify();
    }

    pub(crate) fn toggle_breakpoint_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_document() else {
            return;
        };
        let path = tab.path.clone();
        let cursor = tab.buffer.cursor();
        let line = tab.buffer.text().char_to_line(cursor);
        self.toggle_breakpoint(path, line, cx);
    }

    pub(crate) fn toggle_breakpoint(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        let line_number = (line + 1) as u32;
        let added = self.debugger.toggle_breakpoint(&path, line_number);
        if added {
            self.debugger.push_console(
                ConsoleKind::Info,
                format!(
                    "Breakpoint added at {}:{}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    line_number
                ),
            );
        }
        self.sync_breakpoints_for_path(path, cx);
        save_project_breakpoints(&self.workspace.root, &self.debugger.breakpoints);
        cx.notify();
    }

    pub(crate) fn toggle_breakpoint_enabled(
        &mut self,
        path: &Path,
        line: u32,
        cx: &mut Context<Self>,
    ) {
        if let Some(breakpoint) = self.debugger.breakpoint_mut(path, line) {
            breakpoint.enabled = !breakpoint.enabled;
            breakpoint.clear_verification();
        }
        self.sync_breakpoints_for_path(path.to_path_buf(), cx);
        save_project_breakpoints(&self.workspace.root, &self.debugger.breakpoints);
        cx.notify();
    }

    pub(crate) fn remove_breakpoint(&mut self, path: &Path, line: u32, cx: &mut Context<Self>) {
        self.debugger.remove_breakpoint(path, line);
        self.sync_breakpoints_for_path(path.to_path_buf(), cx);
        save_project_breakpoints(&self.workspace.root, &self.debugger.breakpoints);
        cx.notify();
    }

    pub(crate) fn sync_breakpoints_for_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.debugger.lifecycle.is_active() {
            return;
        }
        let specs = self.debugger.specs_for_path(&path);
        self.debug_command(DebugCommand::SetBreakpoints { path, specs }, cx);
    }

    pub(crate) fn select_breakpoint(&mut self, path: PathBuf, line: u32, cx: &mut Context<Self>) {
        self.debugger.selected_breakpoint = Some((path, line));
        cx.notify();
    }

    pub(crate) fn debug_panel_input_char(&mut self, input: PanelInput, character: char) {
        let config = &mut self.preferences.debug_config;
        match input {
            PanelInput::DebugPackage => config.package.push(character),
            PanelInput::DebugBinary => config.binary.push(character),
            PanelInput::DebugProgramArgs => config.program_args.push(character),
            PanelInput::DebugCargoArgs => config.cargo_args.push(character),
            PanelInput::DebugCwd => config.cwd.push(character),
            PanelInput::DebugEnv => config.env.push(character),
            PanelInput::DebugConsole => self.debugger.console_input.push(character),
            PanelInput::DebugWatchInput => self.debugger.watch_input.push(character),
            PanelInput::BreakpointCondition
            | PanelInput::BreakpointHit
            | PanelInput::BreakpointLog => {
                let Some((path, line)) = self.debugger.selected_breakpoint.clone() else {
                    return;
                };
                if let Some(breakpoint) = self.debugger.breakpoint_mut(&path, line) {
                    match input {
                        PanelInput::BreakpointCondition => breakpoint.condition.push(character),
                        PanelInput::BreakpointHit => breakpoint.hit_condition.push(character),
                        PanelInput::BreakpointLog => breakpoint.log_message.push(character),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn debug_panel_input_backspace(&mut self, input: PanelInput) {
        let config = &mut self.preferences.debug_config;
        match input {
            PanelInput::DebugPackage => {
                config.package.pop();
            }
            PanelInput::DebugBinary => {
                config.binary.pop();
            }
            PanelInput::DebugProgramArgs => {
                config.program_args.pop();
            }
            PanelInput::DebugCargoArgs => {
                config.cargo_args.pop();
            }
            PanelInput::DebugCwd => {
                config.cwd.pop();
            }
            PanelInput::DebugEnv => {
                config.env.pop();
            }
            PanelInput::DebugConsole => {
                self.debugger.console_input.pop();
            }
            PanelInput::DebugWatchInput => {
                self.debugger.watch_input.pop();
            }
            PanelInput::BreakpointCondition
            | PanelInput::BreakpointHit
            | PanelInput::BreakpointLog => {
                let Some((path, line)) = self.debugger.selected_breakpoint.clone() else {
                    return;
                };
                if let Some(breakpoint) = self.debugger.breakpoint_mut(&path, line) {
                    match input {
                        PanelInput::BreakpointCondition => {
                            breakpoint.condition.pop();
                        }
                        PanelInput::BreakpointHit => {
                            breakpoint.hit_condition.pop();
                        }
                        PanelInput::BreakpointLog => {
                            breakpoint.log_message.pop();
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn finish_debug_panel_input(&mut self, input: PanelInput, cx: &mut Context<Self>) {
        match input {
            PanelInput::DebugPackage
            | PanelInput::DebugBinary
            | PanelInput::DebugProgramArgs
            | PanelInput::DebugCargoArgs
            | PanelInput::DebugCwd
            | PanelInput::DebugEnv => {
                self.preferences.debug_config.profile = self
                    .preferences
                    .debug_config
                    .profile
                    .trim()
                    .to_ascii_lowercase();
                self.persist_preferences();
            }
            PanelInput::BreakpointCondition
            | PanelInput::BreakpointHit
            | PanelInput::BreakpointLog => {
                if let Some((path, line)) = self.debugger.selected_breakpoint.clone() {
                    if let Some(breakpoint) = self.debugger.breakpoint_mut(&path, line) {
                        breakpoint.clear_verification();
                    }
                    self.sync_breakpoints_for_path(path, cx);
                }
                save_project_breakpoints(&self.workspace.root, &self.debugger.breakpoints);
            }
            _ => {}
        }
    }

    pub(crate) fn toggle_debug_config_flag(&mut self, key: &'static str, cx: &mut Context<Self>) {
        match key {
            "inherit_env" => {
                self.preferences.debug_config.inherit_env =
                    !self.preferences.debug_config.inherit_env;
            }
            "stop_on_entry" => {
                self.preferences.debug_config.stop_on_entry =
                    !self.preferences.debug_config.stop_on_entry;
            }
            "profile" => {
                self.preferences.debug_config.profile =
                    if self.preferences.debug_config.profile == "release" {
                        "dev".to_owned()
                    } else {
                        "release".to_owned()
                    };
            }
            _ => return,
        }
        self.persist_preferences();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codelldb_path() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("RSTX_CODELLDB_PATH").map(PathBuf::from)
            && path.is_file()
        {
            return Some(path);
        }
        let home = std::env::var_os("HOME")?;
        let path =
            PathBuf::from(home).join(".local/share/rustlangide/bin/codelldb/adapter/codelldb");
        let root = path.parent()?.parent()?;
        (path.is_file() && root.join("lang_support/rust.py").is_file()).then_some(path)
    }

    fn tool_available(name: &str) -> bool {
        std::process::Command::new(name)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    async fn collect_until(
        receiver: &mut UnboundedReceiver<DebugUpdate>,
        timeout: Duration,
        mut done: impl FnMut(&[DebugUpdate]) -> bool,
    ) -> Vec<DebugUpdate> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut collected = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                panic!("timed out waiting for debug update; got {collected:#?}");
            }
            let update = tokio::time::timeout(remaining, receiver.recv())
                .await
                .expect("debug update timed out")
                .expect("update channel stayed open");
            collected.push(update);
            if done(&collected) {
                return collected;
            }
        }
    }

    #[test]
    fn env_parsing_trims_and_skips_invalid_entries() {
        assert_eq!(
            parse_env_entries(" RUST_LOG = debug ;KEY=value\nBAD\n=NOPE\nEMPTY="),
            vec![
                ("RUST_LOG".to_owned(), "debug".to_owned()),
                ("KEY".to_owned(), "value".to_owned()),
                ("EMPTY".to_owned(), String::new()),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_codelldb_debug_actor_runs_breakpoints_watches_steps_and_cleanup() {
        let Some(adapter_path) = codelldb_path() else {
            eprintln!("skipping app CodeLLDB actor test: adapter not installed");
            return;
        };
        if !tool_available("cargo") || !tool_available("rustc") {
            eprintln!("skipping app CodeLLDB actor test: Rust toolchain unavailable");
            return;
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let project =
            std::env::temp_dir().join(format!("rstx-debug-actor-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(project.join("src")).expect("create project");
        std::fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"app_dap_probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .expect("manifest");
        let source_path = project.join("src/main.rs");
        std::fs::write(
            &source_path,
            r#"struct Point {
    x: i32,
    y: i32,
}

fn add(a: i32, b: i32) -> i32 {
    let point = Point { x: a, y: b };
    let sum = a + b + 0 * point.x;
    sum
}

fn main() {
    let env_value = std::env::var("RSTX_PROBE_ENV").unwrap_or_default();
    println!("result={} env={}", add(40, 2), env_value);
}
"#,
        )
        .expect("source");

        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (update_tx, mut update_rx) = tokio::sync::mpsc::unbounded_channel();
        let actor_path = adapter_path.clone();
        let actor = tokio::spawn(async move {
            debug_actor_loop(actor_path, command_rx, update_tx).await;
        });

        let request = DebugStartRequest {
            root: project.clone(),
            build: ide_cargo::BuildOptions {
                package: None,
                bin: None,
                profile: "dev".to_owned(),
                extra_args: Vec::new(),
            },
            launch: ide_dap::LaunchConfiguration {
                program: PathBuf::new(),
                args: vec!["--flag".to_owned()],
                cwd: Some(project.clone()),
                env: vec![("RSTX_PROBE_ENV".to_owned(), "hello".to_owned())],
                stop_on_entry: false,
                profile: "dev".to_owned(),
            },
            inherit_env: true,
            breakpoints: vec![(source_path.clone(), vec![ide_dap::BreakpointSpec::line(8)])],
            watches: vec!["a + b".to_owned(), "a * b".to_owned()],
        };
        command_tx
            .send(DebugCommand::Start(Box::new(request)))
            .expect("send start");

        let updates = collect_until(&mut update_rx, Duration::from_secs(120), |updates| {
            updates
                .iter()
                .any(|update| matches!(update, DebugUpdate::Watches(_)))
        })
        .await;
        assert!(
            updates.iter().any(|update| matches!(
                update,
                DebugUpdate::BreakpointResults { results, .. } if !results.is_empty()
            )),
            "expected breakpoint results: {updates:#?}"
        );
        assert!(
            updates
                .iter()
                .any(|update| matches!(update, DebugUpdate::Capabilities(_))),
            "expected adapter capabilities"
        );
        let stopped = updates.iter().any(|update| {
            matches!(
                update,
                DebugUpdate::Lifecycle {
                    lifecycle: DebugLifecycle::Stopped,
                    ..
                }
            )
        });
        assert!(stopped, "expected Stopped lifecycle");

        let mut variables = Vec::new();
        let mut frame_line = None;
        let mut point_reference = None;
        let mut watch_results = Vec::new();
        for update in &updates {
            match update {
                DebugUpdate::SelectedFrame {
                    location, initial, ..
                } => {
                    frame_line = location.as_ref().map(|(_, line)| *line);
                    for (_, result) in initial {
                        if let Ok(vars) = result {
                            variables.extend(vars.iter().map(|v| v.name.clone()));
                            if let Some(point) =
                                vars.iter().find(|variable| variable.name == "point")
                            {
                                point_reference = Some(point.variables_reference);
                            }
                        }
                    }
                }
                DebugUpdate::Watches(results) => {
                    for (expression, result) in results {
                        if let Ok(result) = result {
                            watch_results.push((expression.clone(), result.result.clone()));
                        }
                    }
                }
                _ => {}
            }
        }
        assert_eq!(frame_line, Some(8));
        assert!(variables.iter().any(|name| name == "point"));
        assert!(variables.iter().any(|name| name == "a"));
        assert!(
            watch_results
                .iter()
                .any(|(expression, value)| expression == "a + b" && value == "42"),
            "watch results: {watch_results:?}"
        );
        assert!(
            watch_results
                .iter()
                .any(|(expression, value)| expression == "a * b" && value == "80"),
            "watch results: {watch_results:?}"
        );
        let point_reference = point_reference.expect("point reference");

        command_tx
            .send(DebugCommand::ExpandVariable(point_reference))
            .expect("send expand");
        let expanded = collect_until(&mut update_rx, Duration::from_secs(15), |updates| {
            updates
                .iter()
                .any(|update| matches!(update, DebugUpdate::Variables { .. }))
        })
        .await;
        let children = expanded
            .iter()
            .find_map(|update| match update {
                DebugUpdate::Variables {
                    result: Ok(vars), ..
                } => Some(vars.clone()),
                _ => None,
            })
            .expect("expanded variables");
        assert_eq!(
            children
                .iter()
                .find(|variable| variable.name == "x")
                .map(|variable| variable.value.as_str()),
            Some("40")
        );
        assert_eq!(
            children
                .iter()
                .find(|variable| variable.name == "y")
                .map(|variable| variable.value.as_str()),
            Some("2")
        );

        command_tx
            .send(DebugCommand::Evaluate {
                expression: "a + b".to_owned(),
                context: ide_dap::EvaluateContext::Repl,
            })
            .expect("send evaluate");
        let evaluated = collect_until(&mut update_rx, Duration::from_secs(15), |updates| {
            updates
                .iter()
                .any(|update| matches!(update, DebugUpdate::Evaluate { .. }))
        })
        .await;
        let result = evaluated
            .iter()
            .find_map(|update| match update {
                DebugUpdate::Evaluate {
                    result: Ok(result), ..
                } => Some(result.result.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("evaluate result: {evaluated:#?}"));
        assert_eq!(result, "42");

        command_tx.send(DebugCommand::StepOver).expect("send step");
        let stepped = collect_until(&mut update_rx, Duration::from_secs(15), |updates| {
            updates
                .iter()
                .any(|update| matches!(update, DebugUpdate::Watches(_)))
        })
        .await;
        assert!(stepped.iter().any(|update| matches!(
            update,
            DebugUpdate::Location(Some((_, line))) if *line > 8
        )));

        command_tx
            .send(DebugCommand::Continue)
            .expect("send continue");
        let finished = collect_until(&mut update_rx, Duration::from_secs(15), |updates| {
            updates.iter().any(|update| {
                matches!(
                    update,
                    DebugUpdate::Lifecycle {
                        lifecycle: DebugLifecycle::Terminated,
                        ..
                    }
                )
            })
        })
        .await;
        let output = finished
            .iter()
            .filter_map(|update| match update {
                DebugUpdate::Console(line) if line.kind == ConsoleKind::Output => {
                    Some(line.text.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(output.contains("result=42"), "program output: {output}");
        assert!(output.contains("env=hello"), "program output: {output}");

        drop(command_tx);
        tokio::time::timeout(Duration::from_secs(5), actor)
            .await
            .expect("debug actor exits")
            .expect("actor task completes");
        let _ = std::fs::remove_dir_all(&project);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_cancels_a_start_during_build_without_spawning_the_adapter() {
        if !tool_available("cargo") || !tool_available("rustc") {
            eprintln!("skipping app cancel test: Rust toolchain unavailable");
            return;
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let project =
            std::env::temp_dir().join(format!("rstx-debug-cancel-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(project.join("src")).expect("create project");
        std::fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"app_cancel_probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .expect("manifest");
        std::fs::write(project.join("src/main.rs"), "fn main() {}\n").expect("source");

        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (update_tx, mut update_rx) = tokio::sync::mpsc::unbounded_channel();
        let actor = tokio::spawn(async move {
            debug_actor_loop(
                PathBuf::from("/nonexistent/rstx-cancel-adapter"),
                command_rx,
                update_tx,
            )
            .await;
        });
        let request = DebugStartRequest {
            root: project.clone(),
            build: ide_cargo::BuildOptions {
                profile: "dev".to_owned(),
                ..Default::default()
            },
            launch: ide_dap::LaunchConfiguration {
                program: PathBuf::new(),
                args: Vec::new(),
                cwd: None,
                env: Vec::new(),
                stop_on_entry: false,
                profile: "dev".to_owned(),
            },
            inherit_env: true,
            breakpoints: Vec::new(),
            watches: Vec::new(),
        };
        command_tx
            .send(DebugCommand::Start(Box::new(request)))
            .expect("send start");
        command_tx.send(DebugCommand::Stop).expect("send stop");

        let updates = collect_until(&mut update_rx, Duration::from_secs(15), |updates| {
            updates.iter().any(|update| {
                matches!(
                    update,
                    DebugUpdate::Lifecycle {
                        lifecycle: DebugLifecycle::Terminated,
                        ..
                    }
                )
            })
        })
        .await;
        assert!(
            updates.iter().any(|update| matches!(
                update,
                DebugUpdate::Lifecycle {
                    lifecycle: DebugLifecycle::Building,
                    ..
                }
            )),
            "startup should enter Building first: {updates:#?}"
        );
        assert!(
            !updates.iter().any(|update| matches!(
                update,
                DebugUpdate::Lifecycle {
                    lifecycle: DebugLifecycle::Failed,
                    ..
                } | DebugUpdate::Lifecycle {
                    lifecycle: DebugLifecycle::Starting,
                    ..
                }
            )),
            "stop must cancel before adapter launch: {updates:#?}"
        );
        drop(command_tx);
        tokio::time::timeout(Duration::from_secs(5), actor)
            .await
            .expect("debug actor exits after cancellation")
            .expect("actor task completes");
        let _ = std::fs::remove_dir_all(&project);
    }
}
