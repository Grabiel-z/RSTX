use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::*;

/// Real debug session lifecycle shared by the DAP actor, commands and UI.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DebugLifecycle {
    #[default]
    Idle,
    Building,
    Starting,
    Running,
    Stopped,
    Terminating,
    Terminated,
    Failed,
}

impl DebugLifecycle {
    pub(crate) fn is_active(self) -> bool {
        matches!(
            self,
            Self::Building | Self::Starting | Self::Running | Self::Stopped | Self::Terminating
        )
    }

    pub(crate) fn can_start(self) -> bool {
        !self.is_active()
    }

    pub(crate) fn can_continue(self) -> bool {
        matches!(self, Self::Stopped)
    }

    pub(crate) fn can_pause(self) -> bool {
        matches!(self, Self::Running)
    }

    pub(crate) fn can_step(self) -> bool {
        matches!(self, Self::Stopped)
    }

    pub(crate) fn can_stop(self) -> bool {
        self.is_active()
    }

    pub(crate) fn can_restart(self) -> bool {
        matches!(
            self,
            Self::Running | Self::Stopped | Self::Terminated | Self::Failed
        )
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::Idle => "debug.state.idle",
            Self::Building => "debug.state.building",
            Self::Starting => "debug.state.starting",
            Self::Running => "debug.state.running",
            Self::Stopped => "debug.state.stopped",
            Self::Terminating => "debug.state.terminating",
            Self::Terminated => "debug.state.terminated",
            Self::Failed => "debug.state.failed",
        }
    }
}

/// Structured breakpoint owned by RSTX, synchronized with the adapter.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Breakpoint {
    pub(crate) condition: String,
    pub(crate) hit_condition: String,
    pub(crate) log_message: String,
    #[serde(default = "Breakpoint::enabled_default_bool")]
    pub(crate) enabled: bool,
    pub(crate) verified: Option<bool>,
    pub(crate) message: Option<String>,
    #[serde(skip)]
    pub(crate) dap_id: Option<i64>,
}

impl Breakpoint {
    fn enabled_default_bool() -> bool {
        true
    }

    pub(crate) fn enabled_default() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    pub(crate) fn clear_verification(&mut self) {
        self.verified = None;
        self.message = None;
        self.dap_id = None;
    }

    pub(crate) fn spec(&self, line: u32) -> ide_dap::BreakpointSpec {
        ide_dap::BreakpointSpec {
            line,
            column: None,
            condition: non_empty(&self.condition),
            hit_condition: non_empty(&self.hit_condition),
            log_message: non_empty(&self.log_message),
        }
    }
}

pub(crate) fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// A lazily expandable variable tree node (scopes are root nodes too).
#[derive(Clone, Debug, Default)]
pub(crate) struct VariableNode {
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) ty: Option<String>,
    pub(crate) reference: i64,
    pub(crate) expanded: bool,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) children: Vec<VariableNode>,
}

impl VariableNode {
    pub(crate) fn from_scope(scope: &ide_dap::Scope, loaded: Option<&[ide_dap::Variable]>) -> Self {
        let mut node = Self {
            name: scope.name.clone(),
            value: String::new(),
            ty: None,
            reference: scope.variables_reference,
            expanded: loaded.is_some(),
            loading: false,
            error: None,
            children: loaded.map(map_variables).unwrap_or_default(),
        };
        if node.reference <= 0 {
            node.expanded = false;
        }
        node
    }

    pub(crate) fn expandable(&self) -> bool {
        self.reference > 0
    }
}

pub(crate) fn map_variables(variables: &[ide_dap::Variable]) -> Vec<VariableNode> {
    variables
        .iter()
        .map(|variable| VariableNode {
            name: variable.name.clone(),
            value: variable.value.clone(),
            ty: variable.ty.clone(),
            reference: variable.variables_reference,
            expanded: false,
            loading: false,
            error: None,
            children: Vec::new(),
        })
        .collect()
}

pub(crate) fn find_node_mut(
    nodes: &mut [VariableNode],
    reference: i64,
) -> Option<&mut VariableNode> {
    for node in nodes {
        if node.reference == reference && node.reference > 0 {
            return Some(node);
        }
        if let Some(found) = find_node_mut(&mut node.children, reference) {
            return Some(found);
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WatchState {
    pub(crate) expression: String,
    pub(crate) result: Option<String>,
    pub(crate) ty: Option<String>,
    pub(crate) error: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConsoleKind {
    Output,
    Input,
    Info,
    Error,
}

#[derive(Clone, Debug)]
pub(crate) struct DebugConsoleLine {
    pub(crate) kind: ConsoleKind,
    pub(crate) text: String,
}

pub(crate) const MAX_CONSOLE_LINES: usize = 500;
pub(crate) const MAX_CONSOLE_HISTORY: usize = 100;

/// Launch request sent from the app state to the background DAP actor.
#[derive(Clone, Debug)]
pub(crate) struct DebugStartRequest {
    pub(crate) root: PathBuf,
    pub(crate) build: ide_cargo::BuildOptions,
    pub(crate) launch: ide_dap::LaunchConfiguration,
    pub(crate) inherit_env: bool,
    pub(crate) breakpoints: Vec<(PathBuf, Vec<ide_dap::BreakpointSpec>)>,
    pub(crate) watches: Vec<String>,
}

pub(crate) enum DebugCommand {
    SetExecutable(PathBuf),
    Start(Box<DebugStartRequest>),
    Stop,
    Restart,
    Continue,
    Pause,
    StepOver,
    StepIn,
    StepOut,
    SetBreakpoints {
        path: PathBuf,
        specs: Vec<ide_dap::BreakpointSpec>,
    },
    SelectThread(i64),
    SelectFrame(i64),
    ExpandVariable(i64),
    Evaluate {
        expression: String,
        context: ide_dap::EvaluateContext,
    },
    SetWatches(Vec<String>),
}

#[derive(Debug)]
pub(crate) enum DebugUpdate {
    Lifecycle {
        lifecycle: DebugLifecycle,
        message: Option<String>,
    },
    Capabilities(ide_dap::DapCapabilities),
    Console(DebugConsoleLine),
    BreakpointResults {
        path: PathBuf,
        results: Vec<ide_dap::BreakpointResult>,
    },
    Threads {
        threads: Vec<ide_dap::ThreadInfo>,
        selected: Option<i64>,
    },
    Frames {
        thread_id: i64,
        frames: Vec<ide_dap::StackFrame>,
        selected_frame: Option<i64>,
    },
    SelectedFrame {
        frame_id: Option<i64>,
        scopes: Vec<ide_dap::Scope>,
        initial: Vec<(i64, Result<Vec<ide_dap::Variable>, String>)>,
        location: Option<(PathBuf, usize)>,
    },
    Variables {
        reference: i64,
        result: Result<Vec<ide_dap::Variable>, String>,
    },
    Evaluate {
        expression: String,
        context: ide_dap::EvaluateContext,
        result: Result<ide_dap::EvaluateResult, String>,
    },
    Watches(Vec<(String, Result<ide_dap::EvaluateResult, String>)>),
    Location(Option<(PathBuf, usize)>),
    BreakpointChanged {
        id: i64,
        verified: bool,
        message: Option<String>,
    },
}

/// Debugger-owned state: DAP actor, breakpoints, threads, frames, variables,
/// watches, console and execution location.
pub(crate) struct DebuggerState {
    pub(crate) debug_sender: Option<tokio::sync::mpsc::UnboundedSender<DebugCommand>>,
    pub(crate) lifecycle: DebugLifecycle,
    pub(crate) status_message: Option<String>,
    pub(crate) capabilities: ide_dap::DapCapabilities,
    pub(crate) breakpoints: BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>>,
    pub(crate) selected_breakpoint: Option<(PathBuf, u32)>,
    pub(crate) threads: Vec<ide_dap::ThreadInfo>,
    pub(crate) selected_thread: Option<i64>,
    pub(crate) frames: Vec<ide_dap::StackFrame>,
    pub(crate) selected_frame: Option<i64>,
    pub(crate) variables: Vec<VariableNode>,
    pub(crate) watches: Vec<WatchState>,
    pub(crate) console: VecDeque<DebugConsoleLine>,
    pub(crate) console_history: VecDeque<String>,
    pub(crate) console_history_index: Option<usize>,
    pub(crate) console_input: String,
    pub(crate) watch_input: String,
    pub(crate) execution_location: Option<(PathBuf, usize)>,
}

impl DebuggerState {
    pub(crate) fn new() -> Self {
        Self {
            debug_sender: None,
            lifecycle: DebugLifecycle::Idle,
            status_message: None,
            capabilities: ide_dap::DapCapabilities::default(),
            breakpoints: BTreeMap::new(),
            selected_breakpoint: None,
            threads: Vec::new(),
            selected_thread: None,
            frames: Vec::new(),
            selected_frame: None,
            variables: Vec::new(),
            watches: Vec::new(),
            console: VecDeque::new(),
            console_history: VecDeque::new(),
            console_history_index: None,
            console_input: String::new(),
            watch_input: String::new(),
            execution_location: None,
        }
    }

    pub(crate) fn breakpoint(&self, path: &Path, line: u32) -> Option<&Breakpoint> {
        self.breakpoints
            .get(path)
            .and_then(|lines| lines.get(&line))
    }

    pub(crate) fn specs_for_path(&self, path: &Path) -> Vec<ide_dap::BreakpointSpec> {
        self.breakpoints
            .get(path)
            .map(|lines| {
                lines
                    .iter()
                    .filter(|(_, breakpoint)| breakpoint.enabled)
                    .map(|(line, breakpoint)| breakpoint.spec(*line))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn all_breakpoints(&self) -> Vec<(PathBuf, Vec<ide_dap::BreakpointSpec>)> {
        self.breakpoints
            .keys()
            .filter_map(|path| {
                let specs = self.specs_for_path(path);
                (!specs.is_empty()).then(|| (path.clone(), specs))
            })
            .collect()
    }

    pub(crate) fn all_breakpoint_rows(&self) -> Vec<(PathBuf, u32, Breakpoint)> {
        let mut rows = Vec::new();
        for (path, lines) in &self.breakpoints {
            for (line, breakpoint) in lines {
                rows.push((path.clone(), *line, breakpoint.clone()));
            }
        }
        rows
    }

    pub(crate) fn toggle_breakpoint(&mut self, path: &Path, line: u32) -> bool {
        let lines = self.breakpoints.entry(path.to_path_buf()).or_default();
        if lines.remove(&line).is_some() {
            if self
                .selected_breakpoint
                .as_ref()
                .is_some_and(|(selected, selected_line)| selected == path && *selected_line == line)
            {
                self.selected_breakpoint = None;
            }
            if lines.is_empty() {
                self.breakpoints.remove(path);
            }
            false
        } else {
            lines.insert(line, Breakpoint::enabled_default());
            self.selected_breakpoint = Some((path.to_path_buf(), line));
            true
        }
    }

    pub(crate) fn remove_breakpoint(&mut self, path: &Path, line: u32) {
        if let Some(lines) = self.breakpoints.get_mut(path) {
            lines.remove(&line);
            if lines.is_empty() {
                self.breakpoints.remove(path);
            }
        }
        if self
            .selected_breakpoint
            .as_ref()
            .is_some_and(|(selected, selected_line)| selected == path && *selected_line == line)
        {
            self.selected_breakpoint = None;
        }
    }

    pub(crate) fn breakpoint_mut(&mut self, path: &Path, line: u32) -> Option<&mut Breakpoint> {
        self.breakpoints.get_mut(path)?.get_mut(&line)
    }

    pub(crate) fn apply_breakpoint_changed(
        &mut self,
        id: i64,
        verified: bool,
        message: Option<String>,
    ) {
        for lines in self.breakpoints.values_mut() {
            for breakpoint in lines.values_mut() {
                if breakpoint.dap_id == Some(id) {
                    breakpoint.verified = Some(verified);
                    breakpoint.message = message.clone();
                }
            }
        }
    }

    pub(crate) fn apply_breakpoint_results(
        &mut self,
        path: &Path,
        results: &[ide_dap::BreakpointResult],
    ) {
        let Some(lines) = self.breakpoints.get_mut(path) else {
            return;
        };
        let enabled_lines = lines
            .iter()
            .filter(|(_, breakpoint)| breakpoint.enabled)
            .map(|(line, _)| *line)
            .collect::<Vec<_>>();
        for (line, result) in enabled_lines.into_iter().zip(results.iter()) {
            if let Some(breakpoint) = lines.get_mut(&line) {
                breakpoint.verified = Some(result.verified);
                breakpoint.message = result.message.clone();
                breakpoint.dap_id = result.id;
            }
        }
    }

    pub(crate) fn push_console(&mut self, kind: ConsoleKind, text: impl Into<String>) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.console.push_back(DebugConsoleLine { kind, text });
        while self.console.len() > MAX_CONSOLE_LINES {
            self.console.pop_front();
        }
    }

    pub(crate) fn push_history(&mut self, expression: String) {
        if expression.trim().is_empty() {
            return;
        }
        if self.console_history.back() != Some(&expression) {
            self.console_history.push_back(expression);
            while self.console_history.len() > MAX_CONSOLE_HISTORY {
                self.console_history.pop_front();
            }
        }
        self.console_history_index = None;
    }

    pub(crate) fn history_previous(&mut self) -> Option<String> {
        if self.console_history.is_empty() {
            return None;
        }
        let index = match self.console_history_index {
            Some(index) => index.saturating_sub(1),
            None => self.console_history.len().saturating_sub(1),
        };
        self.console_history_index = Some(index);
        self.console_history.get(index).cloned()
    }

    pub(crate) fn history_next(&mut self) -> Option<String> {
        let index = self.console_history_index?;
        if index + 1 >= self.console_history.len() {
            self.console_history_index = None;
            return Some(String::new());
        }
        let next = index + 1;
        self.console_history_index = Some(next);
        self.console_history.get(next).cloned()
    }

    pub(crate) fn clear_session_data(&mut self) {
        self.threads.clear();
        self.selected_thread = None;
        self.frames.clear();
        self.selected_frame = None;
        self.variables.clear();
        self.execution_location = None;
        for watch in &mut self.watches {
            watch.result = None;
            watch.ty = None;
            watch.error = None;
        }
    }

    pub(crate) fn apply_update(&mut self, update: DebugUpdate) {
        match update {
            DebugUpdate::Lifecycle { lifecycle, message } => {
                self.lifecycle = lifecycle;
                if message.is_some() {
                    self.status_message = message.clone();
                }
                match lifecycle {
                    DebugLifecycle::Idle | DebugLifecycle::Building | DebugLifecycle::Starting => {
                        self.clear_session_data();
                    }
                    DebugLifecycle::Running => {
                        self.frames.clear();
                        self.selected_frame = None;
                        self.variables.clear();
                        self.execution_location = None;
                    }
                    DebugLifecycle::Terminated | DebugLifecycle::Failed => {
                        self.clear_session_data();
                    }
                    _ => {}
                }
            }
            DebugUpdate::Capabilities(capabilities) => self.capabilities = capabilities,
            DebugUpdate::Console(line) => self.push_console(line.kind, line.text),
            DebugUpdate::BreakpointResults { path, results } => {
                self.apply_breakpoint_results(&path, &results);
            }
            DebugUpdate::Threads { threads, selected } => {
                self.threads = threads;
                let selected = selected.filter(|id| self.threads.iter().any(|t| t.id == *id));
                self.selected_thread = selected.or_else(|| self.threads.first().map(|t| t.id));
            }
            DebugUpdate::Frames {
                thread_id,
                frames,
                selected_frame,
            } => {
                if self.selected_thread.is_none() || self.selected_thread == Some(thread_id) {
                    self.frames = frames;
                    self.selected_frame =
                        selected_frame.or_else(|| self.frames.first().map(|f| f.id));
                }
            }
            DebugUpdate::SelectedFrame {
                frame_id,
                scopes,
                initial,
                location,
            } => {
                self.selected_frame = frame_id;
                self.variables = scopes
                    .iter()
                    .map(|scope| {
                        let found = initial
                            .iter()
                            .find(|(reference, _)| *reference == scope.variables_reference);
                        let loaded = found.and_then(|(_, result)| result.as_ref().ok());
                        let mut node = VariableNode::from_scope(scope, loaded.map(Vec::as_slice));
                        if let Some((_, Err(error))) = found {
                            node.error = Some(error.clone());
                        }
                        node
                    })
                    .collect();
                self.execution_location = location;
            }
            DebugUpdate::Variables { reference, result } => {
                if let Some(node) = find_node_mut(&mut self.variables, reference) {
                    node.loading = false;
                    match result {
                        Ok(variables) => {
                            node.children = map_variables(&variables);
                            node.expanded = true;
                            node.error = None;
                        }
                        Err(error) => {
                            node.error = Some(error);
                            node.expanded = false;
                        }
                    }
                }
            }
            DebugUpdate::Evaluate {
                expression,
                context,
                result,
            } => match result {
                Ok(result) => {
                    if context == ide_dap::EvaluateContext::Repl {
                        self.push_console(ConsoleKind::Output, result.result.clone());
                    }
                    if context == ide_dap::EvaluateContext::Watch
                        && let Some(watch) = self
                            .watches
                            .iter_mut()
                            .find(|watch| watch.expression == expression)
                    {
                        watch.result = Some(result.result);
                        watch.ty = result.ty;
                        watch.error = None;
                    }
                }
                Err(error) => {
                    if context == ide_dap::EvaluateContext::Repl {
                        self.push_console(ConsoleKind::Error, error.clone());
                    }
                    if context == ide_dap::EvaluateContext::Watch
                        && let Some(watch) = self
                            .watches
                            .iter_mut()
                            .find(|watch| watch.expression == expression)
                    {
                        watch.result = None;
                        watch.error = Some(error);
                    }
                }
            },
            DebugUpdate::Watches(results) => {
                for (expression, result) in results {
                    if let Some(watch) = self
                        .watches
                        .iter_mut()
                        .find(|watch| watch.expression == expression)
                    {
                        match result {
                            Ok(result) => {
                                watch.result = Some(result.result);
                                watch.ty = result.ty;
                                watch.error = None;
                            }
                            Err(error) => {
                                watch.result = None;
                                watch.error = Some(error);
                            }
                        }
                    }
                }
            }
            DebugUpdate::Location(location) => self.execution_location = location,
            DebugUpdate::BreakpointChanged {
                id,
                verified,
                message,
            } => self.apply_breakpoint_changed(id, verified, message),
        }
    }
}
