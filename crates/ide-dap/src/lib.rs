use std::{collections::VecDeque, path::Path, process::Stdio, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

mod model;

pub use model::{
    BreakpointResult, BreakpointSpec, DapCapabilities, DapEvent, EvaluateContext, EvaluateResult,
    LaunchConfiguration, Scope, Source, StackFrame, ThreadInfo, Variable,
};

/// Default timeout for a single DAP request/response round trip.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// A single DAP client over a child adapter process (CodeLLDB compatible).
///
/// The adapter owns the only reader of the child's `stdout`; events read while
/// waiting for a response stay queued so no valid event is lost.
pub struct DebugAdapter {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_sequence: u64,
    events: VecDeque<Value>,
    capabilities: DapCapabilities,
    timeout: Duration,
    disconnected: bool,
    read_buffer: Vec<u8>,
    /// Responses that arrived while waiting for another request, keyed by
    /// `request_seq`, so out-of-order responses are never dropped.
    pending_responses: Vec<(u64, Value)>,
    /// Result of a `configurationDone` request that `launch` had to send to
    /// unblock adapters (CodeLLDB) that answer `launch` only after it.
    pending_configuration: Option<std::result::Result<Value, String>>,
}

impl DebugAdapter {
    pub async fn spawn(executable: &Path) -> Result<Self> {
        Self::spawn_command(Command::new(executable)).await
    }

    pub async fn spawn_command(mut command: Command) -> Result<Self> {
        let mut process = command
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("could not start debug adapter process")?;
        let input = process
            .stdin
            .take()
            .context("debug adapter has no stdin pipe")?;
        let output = process
            .stdout
            .take()
            .context("debug adapter has no stdout pipe")?;
        Ok(Self {
            process,
            input,
            output: BufReader::new(output),
            next_sequence: 1,
            events: VecDeque::new(),
            capabilities: DapCapabilities::default(),
            timeout: DEFAULT_TIMEOUT,
            disconnected: false,
            read_buffer: Vec::new(),
            pending_responses: Vec::new(),
            pending_configuration: None,
        })
    }

    pub fn process_id(&self) -> Option<u32> {
        self.process.id()
    }

    /// Replaces the per-request timeout. Useful for tests and short probes.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub fn capabilities(&self) -> &DapCapabilities {
        &self.capabilities
    }

    pub async fn initialize(&mut self) -> Result<Value> {
        let result = self
            .request(
                "initialize",
                json!({
                    "clientID": "rstx",
                    "clientName": "RSTX",
                    "adapterID": "lldb",
                    "pathFormat": "path",
                    "linesStartAt1": true,
                    "columnsStartAt1": true,
                    "supportsVariableType": true,
                    "supportsVariablePaging": false,
                    "supportsRunInTerminalRequest": false,
                    "supportsProgressReporting": false,
                    "supportsMemoryReferences": false
                }),
            )
            .await?;
        self.capabilities = serde_json::from_value(result.clone()).unwrap_or_default();
        self.notify("initialized", json!({})).await?;
        Ok(result)
    }

    /// Sends the real launch configuration: program, arguments, environment and
    /// working directory are kept separate on purpose.
    ///
    /// DAP allows adapters to send the `initialized` event before answering
    /// `launch`; CodeLLDB only answers after `configurationDone`. When the
    /// adapter behaves that way this method sends `configurationDone` as soon
    /// as `initialized` arrives so `launch` never deadlocks, and
    /// [`Self::configuration_done`] later returns the stored result. Adapters
    /// that answer `launch` immediately keep the classic two-step flow.
    pub async fn launch(&mut self, configuration: &LaunchConfiguration) -> Result<Value> {
        let env = configuration
            .env
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect::<serde_json::Map<_, _>>();
        let mut arguments = json!({
            "program": configuration.program,
            "args": configuration.args,
            "stopOnEntry": configuration.stop_on_entry,
            "runInTerminal": false,
            "sourceLanguages": ["rust"],
            "env": env,
        });
        if let Some(cwd) = configuration.cwd.as_ref()
            && let Some(object) = arguments.as_object_mut()
        {
            object.insert("cwd".to_owned(), json!(cwd));
        }
        let seq = self.send_request("launch", arguments).await?;
        loop {
            if let Some(index) = self
                .pending_responses
                .iter()
                .position(|(request_seq, _)| *request_seq == seq)
            {
                let (_, response) = self.pending_responses.remove(index);
                return check_response("launch", &response);
            }
            let message = tokio::time::timeout(self.timeout, self.read())
                .await
                .map_err(|_| anyhow!("DAP request launch timed out"))??;
            match message["type"].as_str() {
                Some("event") => {
                    let initialized = message["event"].as_str() == Some("initialized");
                    self.events.push_back(message);
                    if initialized {
                        let config_seq = self.send_request("configurationDone", json!({})).await?;
                        let launch_response = self.wait_response(seq, "launch").await?;
                        let config_response =
                            self.wait_response(config_seq, "configurationDone").await;
                        self.pending_configuration =
                            Some(config_response.map_err(|error| error.to_string()));
                        return Ok(launch_response);
                    }
                }
                Some("response") => {
                    if message["request_seq"].as_u64() == Some(seq) {
                        return check_response("launch", &message);
                    }
                    let request_seq = message["request_seq"].as_u64().unwrap_or(0);
                    self.pending_responses.push((request_seq, message));
                }
                _ => {}
            }
        }
    }

    /// Sends breakpoints with conditions, hit conditions and log messages when
    /// the adapter supports them.
    pub async fn set_breakpoints(
        &mut self,
        file: &Path,
        breakpoints: &[BreakpointSpec],
    ) -> Result<Vec<BreakpointResult>> {
        let points = breakpoints
            .iter()
            .map(|spec| {
                let mut point = serde_json::Map::new();
                point.insert("line".to_owned(), json!(spec.line));
                if let Some(column) = spec.column {
                    point.insert("column".to_owned(), json!(column));
                }
                if let Some(condition) = spec.condition.as_deref().filter(|text| !text.is_empty()) {
                    point.insert("condition".to_owned(), json!(condition));
                }
                if let Some(hit) = spec
                    .hit_condition
                    .as_deref()
                    .filter(|text| !text.is_empty())
                {
                    point.insert("hitCondition".to_owned(), json!(hit));
                }
                if let Some(message) = spec.log_message.as_deref().filter(|text| !text.is_empty()) {
                    point.insert("logMessage".to_owned(), json!(message));
                }
                Value::Object(point)
            })
            .collect::<Vec<_>>();
        let body = self
            .request(
                "setBreakpoints",
                json!({
                    "source": { "path": file },
                    "breakpoints": points,
                    "sourceModified": false
                }),
            )
            .await?;
        let results = body
            .get("breakpoints")
            .and_then(Value::as_array)
            .map(|points| {
                points
                    .iter()
                    .filter_map(|point| serde_json::from_value(point.clone()).ok())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Ok(results)
    }

    pub async fn set_exception_breakpoints(&mut self, filters: &[String]) -> Result<Value> {
        self.request("setExceptionBreakpoints", json!({ "filters": filters }))
            .await
    }

    pub async fn configuration_done(&mut self) -> Result<Value> {
        if let Some(result) = self.pending_configuration.take() {
            return result.map_err(|error| anyhow!(error));
        }
        self.request("configurationDone", json!({})).await
    }

    pub async fn continue_execution(&mut self, thread_id: i64) -> Result<Value> {
        self.request("continue", json!({ "threadId": thread_id }))
            .await
    }

    pub async fn next(&mut self, thread_id: i64) -> Result<Value> {
        self.request("next", json!({ "threadId": thread_id })).await
    }

    pub async fn step_in(&mut self, thread_id: i64) -> Result<Value> {
        self.request("stepIn", json!({ "threadId": thread_id }))
            .await
    }

    pub async fn step_out(&mut self, thread_id: i64) -> Result<Value> {
        self.request("stepOut", json!({ "threadId": thread_id }))
            .await
    }

    pub async fn pause(&mut self, thread_id: i64) -> Result<Value> {
        self.request("pause", json!({ "threadId": thread_id }))
            .await
    }

    pub async fn restart(&mut self, arguments: Option<Value>) -> Result<Value> {
        self.request("restart", arguments.unwrap_or_else(|| json!({})))
            .await
    }

    pub async fn threads(&mut self) -> Result<Vec<ThreadInfo>> {
        let body = self.request("threads", json!({})).await?;
        Ok(body
            .get("threads")
            .and_then(Value::as_array)
            .map(|threads| {
                threads
                    .iter()
                    .filter_map(|thread| serde_json::from_value(thread.clone()).ok())
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn first_thread_id(&mut self) -> Result<Option<i64>> {
        Ok(self.threads().await?.first().map(|thread| thread.id))
    }

    pub async fn stack_trace(&mut self, thread_id: i64) -> Result<Vec<StackFrame>> {
        let body = self
            .request(
                "stackTrace",
                json!({ "threadId": thread_id, "startFrame": 0, "levels": 200 }),
            )
            .await?;
        Ok(body
            .get("stackFrames")
            .and_then(Value::as_array)
            .map(|frames| {
                frames
                    .iter()
                    .filter_map(|frame| serde_json::from_value(frame.clone()).ok())
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn scopes(&mut self, frame_id: i64) -> Result<Vec<Scope>> {
        let body = self
            .request("scopes", json!({ "frameId": frame_id }))
            .await?;
        Ok(body
            .get("scopes")
            .and_then(Value::as_array)
            .map(|scopes| {
                scopes
                    .iter()
                    .filter_map(|scope| serde_json::from_value(scope.clone()).ok())
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn variables(&mut self, variables_reference: i64) -> Result<Vec<Variable>> {
        let body = self
            .request(
                "variables",
                json!({ "variablesReference": variables_reference }),
            )
            .await?;
        Ok(body
            .get("variables")
            .and_then(Value::as_array)
            .map(|variables| {
                variables
                    .iter()
                    .filter_map(|variable| serde_json::from_value(variable.clone()).ok())
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn evaluate(
        &mut self,
        expression: &str,
        frame_id: Option<i64>,
        context: EvaluateContext,
    ) -> Result<EvaluateResult> {
        let mut arguments = json!({ "expression": expression, "context": context.as_str() });
        if let Some(frame_id) = frame_id
            && let Some(object) = arguments.as_object_mut()
        {
            object.insert("frameId".to_owned(), json!(frame_id));
        }
        let body = self.request("evaluate", arguments).await?;
        serde_json::from_value(body).context("invalid evaluate response")
    }

    pub fn take_events(&mut self) -> Vec<DapEvent> {
        std::mem::take(&mut self.events)
            .into_iter()
            .filter_map(|event| serde_json::from_value(event).ok())
            .collect()
    }

    pub fn queued_events(&self) -> usize {
        self.events.len()
    }

    pub async fn wait_for_event(&mut self, name: &str) -> Result<DapEvent> {
        self.wait_for_any_event(&[name]).await
    }

    /// Waits for the next matching event without a deadline; callers cancel it
    /// through their own `select!` (the debug actor does).
    pub async fn wait_for_any_event(&mut self, names: &[&str]) -> Result<DapEvent> {
        self.wait_for_any_event_until(names, None).await
    }

    /// Like [`Self::wait_for_any_event`], but fails after `timeout` without a
    /// matching event. The deadline covers the whole wait, not each read.
    pub async fn wait_for_any_event_timeout(
        &mut self,
        names: &[&str],
        timeout: Duration,
    ) -> Result<DapEvent> {
        self.wait_for_any_event_until(names, Some(timeout)).await
    }

    async fn wait_for_any_event_until(
        &mut self,
        names: &[&str],
        timeout: Option<Duration>,
    ) -> Result<DapEvent> {
        let deadline = timeout.map(|timeout| tokio::time::Instant::now() + timeout);
        if let Some(index) = self.events.iter().position(|event| {
            event
                .get("event")
                .and_then(Value::as_str)
                .is_some_and(|name| names.is_empty() || names.contains(&name))
        }) {
            let event = self.events.remove(index).expect("event exists");
            return serde_json::from_value(event).context("invalid DAP event");
        }
        loop {
            let read = self.read();
            let message = match deadline {
                Some(deadline) => {
                    tokio::time::timeout_at(deadline, read)
                        .await
                        .map_err(|_| {
                            anyhow!("timed out waiting for DAP event: {}", names.join(", "))
                        })??
                }
                None => read.await?,
            };
            if message["type"] == "event" {
                if message
                    .get("event")
                    .and_then(Value::as_str)
                    .is_some_and(|name| names.is_empty() || names.contains(&name))
                {
                    return serde_json::from_value(message).context("invalid DAP event");
                }
                self.events.push_back(message);
            }
        }
    }

    /// Drains events that are already buffered without waiting for new input.
    pub fn drain_events(&mut self) -> Vec<DapEvent> {
        self.take_events()
    }

    pub async fn terminate(&mut self) -> Result<Value> {
        self.request("terminate", json!({})).await
    }

    pub async fn disconnect(mut self) -> Result<()> {
        self.disconnect_inner().await
    }

    async fn disconnect_inner(&mut self) -> Result<()> {
        if self.disconnected {
            return Ok(());
        }
        self.disconnected = true;
        let _ = self
            .request_with_timeout(
                "disconnect",
                json!({ "terminateDebuggee": true }),
                Duration::from_secs(3),
            )
            .await;
        let _ = self.process.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(3), self.process.wait()).await;
        Ok(())
    }

    /// Terminates the adapter process tree without a protocol handshake.
    pub async fn kill(mut self) {
        self.disconnected = true;
        let _ = self.process.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.process.wait()).await;
    }

    async fn notify(&mut self, event: &str, body: Value) -> Result<()> {
        let seq = self.sequence();
        self.write(&json!({ "seq": seq, "type": "event", "event": event, "body": body }))
            .await
    }

    async fn request(&mut self, command: &str, arguments: Value) -> Result<Value> {
        self.request_with_timeout(command, arguments, self.timeout)
            .await
    }

    async fn send_request(&mut self, command: &str, arguments: Value) -> Result<u64> {
        let seq = self.sequence();
        self.write(
            &json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments }),
        )
        .await?;
        Ok(seq)
    }

    async fn wait_response(&mut self, seq: u64, command: &str) -> Result<Value> {
        let timeout = self.timeout;
        self.wait_response_with_timeout(seq, command, timeout).await
    }

    async fn wait_response_with_timeout(
        &mut self,
        seq: u64,
        command: &str,
        timeout: Duration,
    ) -> Result<Value> {
        loop {
            if let Some(index) = self
                .pending_responses
                .iter()
                .position(|(request_seq, _)| *request_seq == seq)
            {
                let (_, response) = self.pending_responses.remove(index);
                return check_response(command, &response);
            }
            let message = tokio::time::timeout(timeout, self.read())
                .await
                .map_err(|_| anyhow!("DAP request {command} timed out"))??;
            match message["type"].as_str() {
                Some("event") => self.events.push_back(message),
                Some("response") => {
                    if message["request_seq"].as_u64() == Some(seq) {
                        return check_response(command, &message);
                    }
                    let request_seq = message["request_seq"].as_u64().unwrap_or(0);
                    self.pending_responses.push((request_seq, message));
                }
                Some("request") => {
                    // Reverse requests are not used by this client; answer with
                    // an error so the adapter never blocks waiting for a reply.
                    let reply = json!({
                        "seq": self.sequence(),
                        "type": "response",
                        "request_seq": message["seq"],
                        "success": false,
                        "command": message["command"],
                        "message": "unsupported reverse request",
                    });
                    let body =
                        serde_json::to_vec(&reply).context("could not encode DAP response")?;
                    self.input
                        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
                        .await?;
                    self.input.write_all(&body).await?;
                    self.input.flush().await?;
                }
                _ => {}
            }
        }
    }

    async fn request_with_timeout(
        &mut self,
        command: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let seq = self.send_request(command, arguments).await?;
        self.wait_response_with_timeout(seq, command, timeout).await
    }

    fn sequence(&mut self) -> u64 {
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        sequence
    }

    async fn write(&mut self, message: &Value) -> Result<()> {
        let body = serde_json::to_vec(message).context("could not encode DAP message")?;
        self.input
            .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
            .await?;
        self.input.write_all(&body).await?;
        self.input
            .flush()
            .await
            .context("could not flush DAP message")
    }

    async fn read(&mut self) -> Result<Value> {
        loop {
            if let Some(message) = parse_buffered_message(&mut self.read_buffer)? {
                return Ok(message);
            }
            let mut chunk = [0u8; 8 * 1024];
            let read = self.output.read(&mut chunk).await?;
            if read == 0 {
                if self.read_buffer.is_empty() {
                    bail!("debug adapter closed its output");
                }
                bail!("truncated DAP message");
            }
            self.read_buffer.extend_from_slice(&chunk[..read]);
        }
    }
}

fn check_response(command: &str, message: &Value) -> Result<Value> {
    if message["success"] == false {
        bail!(
            "DAP request {command} failed: {}",
            message["message"].as_str().unwrap_or("unknown error")
        );
    }
    Ok(message.get("body").cloned().unwrap_or(Value::Null))
}

/// Attempts to decode one complete Content-Length framed JSON message from a
/// persistent byte buffer. Keeping the buffer in `DebugAdapter` makes reads
/// cancellation-safe when the application selects between adapter events and
/// UI commands.
fn parse_buffered_message(buffer: &mut Vec<u8>) -> Result<Option<Value>> {
    let Some(header_end) = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .or_else(|| buffer.windows(2).position(|window| window == b"\n\n"))
    else {
        return Ok(None);
    };
    let separator_len = if buffer[header_end..].starts_with(b"\r\n\r\n") {
        4
    } else {
        2
    };
    let header = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut length = None;
    for line in header.lines() {
        if let Some((name, value)) = line.trim().split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .context("invalid DAP Content-Length")?,
            );
        }
    }
    let length = length.context("DAP message omitted Content-Length")?;
    let body_start = header_end + separator_len;
    if buffer.len() < body_start + length {
        return Ok(None);
    }
    let body = buffer[body_start..body_start + length].to_vec();
    buffer.drain(..body_start + length);
    Ok(Some(
        serde_json::from_slice(&body).context("invalid DAP JSON message")?,
    ))
}

impl Drop for DebugAdapter {
    fn drop(&mut self) {
        // Best effort reaping: `start_kill` never blocks the UI thread.
        let _ = self.process.start_kill();
    }
}
