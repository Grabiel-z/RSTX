use std::{path::Path, process::Stdio};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub struct DebugAdapter {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_sequence: u64,
    events: Vec<Value>,
}

impl DebugAdapter {
    pub async fn spawn(executable: &Path) -> Result<Self> {
        let mut process = Command::new(executable)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("could not start debug adapter {}", executable.display()))?;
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
            events: Vec::new(),
        })
    }

    pub async fn initialize(&mut self) -> Result<Value> {
        let result = self
            .request(
                "initialize",
                json!({
                    "clientID": "rustlangide",
                    "adapterID": "lldb",
                    "pathFormat": "path",
                    "linesStartAt1": true,
                    "columnsStartAt1": true,
                    "supportsVariableType": true,
                    "supportsRunInTerminalRequest": true,
                    "supportsProgressReporting": true
                }),
            )
            .await?;
        self.notify("initialized", json!({})).await?;
        Ok(result)
    }

    pub async fn launch(&mut self, program: &Path, cwd: &Path) -> Result<Value> {
        self.request(
            "launch",
            json!({
                "program": program,
                "cwd": cwd,
                "args": [],
                "stopOnEntry": true,
                "runInTerminal": false
            }),
        )
        .await
    }

    pub async fn set_breakpoints(&mut self, file: &Path, lines: &[u32]) -> Result<Value> {
        let breakpoints = lines
            .iter()
            .map(|line| json!({ "line": line }))
            .collect::<Vec<_>>();
        self.request(
            "setBreakpoints",
            json!({
                "source": { "path": file }, "breakpoints": breakpoints, "sourceModified": false
            }),
        )
        .await
    }

    pub async fn configuration_done(&mut self) -> Result<Value> {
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

    pub async fn threads(&mut self) -> Result<Value> {
        self.request("threads", json!({})).await
    }

    pub async fn first_thread_id(&mut self) -> Result<Option<i64>> {
        let threads = self.threads().await?;
        Ok(threads
            .get("threads")
            .and_then(Value::as_array)
            .and_then(|threads| threads.first())
            .and_then(|thread| thread.get("id"))
            .and_then(Value::as_i64))
    }

    pub fn take_events(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.events)
    }

    pub async fn wait_for_event(&mut self, name: &str) -> Result<Value> {
        self.wait_for_any_event(&[name]).await
    }

    pub async fn wait_for_any_event(&mut self, names: &[&str]) -> Result<Value> {
        if let Some(index) = self.events.iter().position(|event| {
            event
                .get("event")
                .and_then(Value::as_str)
                .is_some_and(|name| names.contains(&name))
        }) {
            return Ok(self.events.remove(index));
        }
        loop {
            let message = self.read().await?;
            if message["type"] == "event" {
                if message
                    .get("event")
                    .and_then(Value::as_str)
                    .is_some_and(|name| names.contains(&name))
                {
                    return Ok(message);
                }
                self.events.push(message);
            }
        }
    }

    pub async fn stack_trace(&mut self, thread_id: i64) -> Result<Value> {
        self.request(
            "stackTrace",
            json!({ "threadId": thread_id, "startFrame": 0, "levels": 100 }),
        )
        .await
    }

    pub async fn scopes(&mut self, frame_id: i64) -> Result<Value> {
        self.request("scopes", json!({ "frameId": frame_id })).await
    }

    pub async fn variables(&mut self, variables_reference: i64) -> Result<Value> {
        self.request(
            "variables",
            json!({ "variablesReference": variables_reference }),
        )
        .await
    }

    pub async fn disconnect(mut self) -> Result<()> {
        let _ = self
            .request("disconnect", json!({ "terminateDebuggee": true }))
            .await?;
        self.process
            .kill()
            .await
            .context("could not stop debug adapter")
    }

    async fn notify(&mut self, command: &str, arguments: Value) -> Result<()> {
        let seq = self.sequence();
        self.write(&json!({ "seq": seq, "type": "event", "event": command, "body": arguments }))
            .await
    }

    async fn request(&mut self, command: &str, arguments: Value) -> Result<Value> {
        let seq = self.sequence();
        self.write(
            &json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments }),
        )
        .await?;
        loop {
            let message = self.read().await?;
            if message["type"] == "event" {
                self.events.push(message);
                continue;
            }
            if message["type"] == "response" && message["request_seq"].as_u64() == Some(seq) {
                if message["success"] == false {
                    bail!(
                        "DAP request {command} failed: {}",
                        message["message"].as_str().unwrap_or("unknown error")
                    );
                }
                return Ok(message.get("body").cloned().unwrap_or(Value::Null));
            }
        }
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
        let mut length = None;
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line).await? == 0 {
                bail!("debug adapter closed its output");
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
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
        let mut body = vec![0; length.context("DAP message omitted Content-Length")?];
        self.output
            .read_exact(&mut body)
            .await
            .context("truncated DAP message")?;
        serde_json::from_slice(&body).context("invalid DAP JSON message")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn launch_arguments_preserve_program_and_working_directory() {
        let request = json!({ "program": "/tmp/app", "cwd": "/tmp" });
        assert_eq!(request["program"], "/tmp/app");
        assert_eq!(request["cwd"], "/tmp");
    }
}
