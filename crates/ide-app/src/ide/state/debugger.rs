use super::*;

#[derive(Clone, Debug, Default)]
pub(crate) struct DebugSnapshot {
    pub(crate) stack: Vec<String>,
    pub(crate) variables: Vec<String>,
    pub(crate) location: Option<(PathBuf, usize)>,
    pub(crate) terminated: bool,
}

pub(crate) async fn wait_for_debug_snapshot(
    adapter: &mut ide_dap::DebugAdapter,
) -> Result<DebugSnapshot, String> {
    let event = adapter
        .wait_for_any_event(&["stopped", "terminated", "exited"])
        .await
        .map_err(|error| error.to_string())?;
    if event.get("event").and_then(serde_json::Value::as_str) == Some("stopped") {
        read_debug_snapshot(adapter).await
    } else {
        Ok(DebugSnapshot {
            terminated: true,
            ..DebugSnapshot::default()
        })
    }
}

pub(crate) enum DebugCommand {
    SetExecutable(PathBuf),
    Start {
        root: PathBuf,
        bin_name: Option<String>,
        breakpoints: Vec<(PathBuf, Vec<u32>)>,
        reply: tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>,
    },
    Continue(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    Next(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    StepIn(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    StepOut(tokio::sync::oneshot::Sender<Result<DebugSnapshot, String>>),
    Stop,
    SetBreakpoints {
        path: PathBuf,
        lines: Vec<u32>,
    },
}

pub(crate) async fn read_debug_snapshot(
    adapter: &mut ide_dap::DebugAdapter,
) -> Result<DebugSnapshot, String> {
    let Some(thread) = adapter
        .first_thread_id()
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(DebugSnapshot::default());
    };
    let trace = adapter
        .stack_trace(thread)
        .await
        .map_err(|error| error.to_string())?;
    let frames = trace
        .get("stackFrames")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut snapshot = DebugSnapshot::default();
    for frame in &frames {
        let name = frame
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("frame");
        let line = frame
            .get("line")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as usize;
        let path = frame
            .get("source")
            .and_then(|source| source.get("path"))
            .and_then(serde_json::Value::as_str)
            .map(PathBuf::from);
        snapshot.stack.push(path.as_ref().map_or_else(
            || name.to_owned(),
            |path| format!("{name} — {}:{line}", path.display()),
        ));
        if snapshot.location.is_none()
            && let Some(path) = path
        {
            snapshot.location = Some((path, line));
        }
    }
    if let Some(frame) = frames
        .first()
        .and_then(|frame| frame.get("id"))
        .and_then(serde_json::Value::as_i64)
    {
        let scopes = adapter
            .scopes(frame)
            .await
            .map_err(|error| error.to_string())?;
        let scopes = scopes
            .get("scopes")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        for scope in scopes {
            let reference = scope
                .get("variablesReference")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            if reference == 0 {
                continue;
            }
            let variables = adapter
                .variables(reference)
                .await
                .map_err(|error| error.to_string())?;
            if let Some(items) = variables
                .get("variables")
                .and_then(serde_json::Value::as_array)
            {
                snapshot.variables.extend(items.iter().map(|item| {
                    format!(
                        "{} = {}",
                        item.get("name")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("?"),
                        item.get("value")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("?")
                    )
                }));
            }
        }
    }
    let _ = adapter.take_events();
    Ok(snapshot)
}

/// Debugger-owned state: DAP actor, breakpoints, stack and execution location.
pub(crate) struct DebuggerState {
    pub(crate) debug_sender: Option<tokio::sync::mpsc::UnboundedSender<DebugCommand>>,
    pub(crate) debug_status: String,
    pub(crate) breakpoints: HashMap<PathBuf, HashSet<usize>>,
    pub(crate) debug_stack: Vec<String>,
    pub(crate) debug_variables: Vec<String>,
    pub(crate) execution_location: Option<(PathBuf, usize)>,
}

impl DebuggerState {
    pub(crate) fn new() -> Self {
        Self {
            debug_sender: None,
            debug_status: "Debugger unavailable".to_owned(),
            breakpoints: HashMap::new(),
            debug_stack: Vec::new(),
            debug_variables: Vec::new(),
            execution_location: None,
        }
    }
}
