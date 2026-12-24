use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use ide_dap::{BreakpointSpec, DEFAULT_TIMEOUT, EvaluateContext, LaunchConfiguration};

fn python_available() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

async fn spawn_fake(log: &Path) -> ide_dap::DebugAdapter {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake_adapter.py");
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg(script)
        .env("RUSTLANGIDE_FAKE_DAP_LOG", log)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    ide_dap::DebugAdapter::spawn_command(command)
        .await
        .expect("fake adapter should start")
}

fn read_log(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .expect("adapter log")
        .lines()
        .map(|line| serde_json::from_str(line).expect("log line"))
        .collect()
}

#[tokio::test]
async fn structured_session_keeps_protocol_state_and_arguments() {
    if !python_available() {
        eprintln!("skipping fake adapter test: python3 is unavailable");
        return;
    }
    let directory = tempfile::tempdir().expect("temporary directory");
    let log = directory.path().join("dap.log");
    let mut adapter = spawn_fake(&log).await;
    adapter.set_timeout(Duration::from_secs(5));

    adapter.initialize().await.expect("initialize");
    let capabilities = adapter.capabilities();
    assert!(capabilities.supports_conditional_breakpoints);
    assert!(capabilities.supports_log_points);
    assert!(capabilities.supports_restart_request);
    assert!(capabilities.supports_hit_conditional_breakpoints);

    let breakpoints = vec![
        BreakpointSpec {
            line: 10,
            condition: Some("x > 2".to_owned()),
            hit_condition: Some(">= 2".to_owned()),
            log_message: Some("x is {x}".to_owned()),
            ..BreakpointSpec::default()
        },
        BreakpointSpec::line(999),
    ];
    let results = adapter
        .set_breakpoints(Path::new("/tmp/project/src/main.rs"), &breakpoints)
        .await
        .expect("setBreakpoints");
    assert_eq!(results.len(), 2);
    assert!(results[0].verified);
    assert_eq!(results[0].id, Some(1));
    assert!(!results[1].verified);
    assert_eq!(
        results[1].message.as_deref(),
        Some("no executable code at line 999")
    );

    let mut launch = LaunchConfiguration::new("/tmp/project/target/debug/server");
    launch.args = vec![
        "--port".to_owned(),
        "8080".to_owned(),
        "--verbose".to_owned(),
    ];
    launch.cwd = Some(PathBuf::from("/tmp/project"));
    launch.env = vec![
        ("RUST_LOG".to_owned(), "debug".to_owned()),
        ("RSTX_TEST".to_owned(), "1".to_owned()),
    ];
    launch.stop_on_entry = false;
    adapter.launch(&launch).await.expect("launch");
    adapter
        .configuration_done()
        .await
        .expect("configurationDone");

    let stopped = adapter
        .wait_for_event("stopped")
        .await
        .expect("stopped event");
    assert_eq!(stopped.reason(), Some("breakpoint"));
    assert_eq!(stopped.thread_id(), Some(7));

    // Events received before the stop must not be lost.
    let queued = adapter.take_events();
    assert!(
        queued
            .iter()
            .any(|event| event.event == "output" && event.output() == Some("fixture started\n"))
    );
    assert!(queued.iter().any(|event| event.event == "breakpoint"));

    let threads = adapter.threads().await.expect("threads");
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[1].name, "worker");

    let frames = adapter.stack_trace(7).await.expect("stackTrace");
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].id, 101);
    assert_eq!(frames[0].name, "main");
    assert_eq!(
        frames[0]
            .location()
            .map(|(path, line)| (path.to_path_buf(), line)),
        Some((PathBuf::from("/tmp/project/src/main.rs"), 10))
    );

    let scopes = adapter.scopes(101).await.expect("scopes");
    assert_eq!(scopes.len(), 2);
    assert_eq!(scopes[0].name, "Locals");
    assert_eq!(scopes[0].variables_reference, 1001);

    let locals = adapter.variables(1001).await.expect("variables");
    assert_eq!(locals.len(), 2);
    assert_eq!(locals[0].value, "42");
    assert_eq!(locals[1].ty.as_deref(), Some("Point"));
    assert!(locals[1].expandable());
    let nested = adapter.variables(5001).await.expect("nested variables");
    assert_eq!(nested.len(), 2);
    assert_eq!(nested[1].name, "y");

    let evaluated = adapter
        .evaluate("x + 1", Some(101), EvaluateContext::Watch)
        .await
        .expect("evaluate");
    assert_eq!(evaluated.result, "x + 1 = 0");
    assert_eq!(evaluated.ty.as_deref(), Some("i64"));
    assert!(
        adapter
            .evaluate("boom()", None, EvaluateContext::Repl)
            .await
            .is_err()
    );

    adapter.pause(7).await.expect("pause");
    adapter.restart(None).await.expect("restart");
    adapter.next(7).await.expect("next");
    adapter.step_in(7).await.expect("stepIn");
    adapter.step_out(7).await.expect("stepOut");
    adapter.continue_execution(7).await.expect("continue");
    adapter.terminate().await.expect("terminate");
    adapter.disconnect().await.expect("disconnect");

    let log = read_log(&log);
    let commands = log
        .iter()
        .map(|entry| entry["command"].as_str().expect("command"))
        .collect::<Vec<_>>();
    assert_eq!(
        commands,
        [
            "initialize",
            "setBreakpoints",
            "launch",
            "configurationDone",
            "threads",
            "stackTrace",
            "scopes",
            "variables",
            "variables",
            "evaluate",
            "evaluate",
            "pause",
            "restart",
            "next",
            "stepIn",
            "stepOut",
            "continue",
            "terminate",
            "disconnect",
        ]
    );

    let launch = log
        .iter()
        .find(|entry| entry["command"] == "launch")
        .expect("launch entry");
    assert_eq!(launch["arguments"]["args"][0], "--port");
    assert_eq!(launch["arguments"]["args"][1], "8080");
    assert_eq!(launch["arguments"]["env"]["RUST_LOG"], "debug");
    assert_eq!(launch["arguments"]["cwd"], "/tmp/project");
    assert_eq!(launch["arguments"]["stopOnEntry"], false);

    let set = log
        .iter()
        .find(|entry| entry["command"] == "setBreakpoints")
        .expect("setBreakpoints entry");
    assert_eq!(set["arguments"]["breakpoints"][0]["condition"], "x > 2");
    assert_eq!(set["arguments"]["breakpoints"][0]["hitCondition"], ">= 2");
    assert_eq!(set["arguments"]["breakpoints"][0]["logMessage"], "x is {x}");

    let evaluate = log
        .iter()
        .find(|entry| entry["command"] == "evaluate")
        .expect("evaluate entry");
    assert_eq!(evaluate["arguments"]["context"], "watch");
    assert_eq!(evaluate["arguments"]["frameId"], 101);
}

#[tokio::test]
async fn timeout_and_closed_adapter_report_errors() {
    if !python_available() {
        eprintln!("skipping fake adapter test: python3 is unavailable");
        return;
    }
    let script = r#"import sys, time
while True:
    time.sleep(1)
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut adapter = ide_dap::DebugAdapter::spawn_command(command)
        .await
        .expect("adapter");
    adapter.set_timeout(Duration::from_millis(150));
    let error = adapter.initialize().await.expect_err("must time out");
    assert!(error.to_string().contains("timed out"), "{error}");
    adapter.kill().await;

    let script = r#"import sys
sys.stdout.buffer.write(b"Content-Length: 200\r\n\r\n{\"seq\":1")
sys.stdout.buffer.flush()
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut adapter = ide_dap::DebugAdapter::spawn_command(command)
        .await
        .expect("adapter");
    adapter.set_timeout(Duration::from_secs(2));
    let error = adapter.initialize().await.expect_err("truncated message");
    assert!(error.to_string().contains("truncated"), "{error}");
    assert_eq!(DEFAULT_TIMEOUT, Duration::from_secs(30));
}

#[tokio::test]
async fn framing_sequence_errors_and_events_during_requests_are_preserved() {
    if !python_available() {
        eprintln!("skipping fake adapter test: python3 is unavailable");
        return;
    }
    let script = r#"import json, sys
seq = 0
def send(obj):
    global seq
    seq += 1
    obj["seq"] = seq
    body = json.dumps(obj).encode()
    sys.stdout.buffer.write(b"Content-Length: " + str(len(body)).encode() + b"\r\nContent-Type: application/vscode-jsonrpc\r\n\r\n" + body)
    sys.stdout.buffer.flush()
while True:
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        if line in (b"\r\n", b"\n"):
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    incoming = json.loads(sys.stdin.buffer.read(length))
    if incoming.get("type") != "request":
        continue
    if incoming["command"] == "initialize":
        send({"type": "event", "event": "output", "body": {"category": "console", "output": "early\n"}})
        send({"type": "response", "request_seq": incoming["seq"], "success": True, "command": "initialize", "body": {}})
    elif incoming["command"] == "threads":
        send({"type": "event", "event": "thread", "body": {"reason": "started", "threadId": 9}})
        send({"type": "response", "request_seq": incoming["seq"], "success": True, "command": "threads", "body": {"threads": [{"id": 9, "name": "main"}]}})
    elif incoming["command"] == "evaluate":
        send({"type": "response", "request_seq": incoming["seq"], "success": False, "command": "evaluate", "message": "evaluation denied"})
    else:
        send({"type": "response", "request_seq": incoming["seq"], "success": True, "command": incoming["command"], "body": {}})
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut adapter = ide_dap::DebugAdapter::spawn_command(command)
        .await
        .expect("adapter");
    adapter.set_timeout(Duration::from_secs(3));
    adapter.initialize().await.expect("initialize");
    let threads = adapter.threads().await.expect("threads");
    assert_eq!(threads[0].id, 9);
    // Events delivered before responses remain queued and ordered.
    let events = adapter.take_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].event, "output");
    assert_eq!(events[0].output(), Some("early\n"));
    assert_eq!(events[1].event, "thread");
    let error = adapter
        .evaluate("nope", None, EvaluateContext::Repl)
        .await
        .expect_err("failed response must be an error");
    assert!(error.to_string().contains("evaluation denied"), "{error}");
    assert_eq!(adapter.queued_events(), 0);
    adapter.kill().await;
}

#[tokio::test]
async fn unexpected_close_and_missing_content_length_report_errors() {
    if !python_available() {
        eprintln!("skipping fake adapter test: python3 is unavailable");
        return;
    }
    let script = r#"import sys
sys.stdout.buffer.flush()
sys.exit(0)
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut adapter = ide_dap::DebugAdapter::spawn_command(command)
        .await
        .expect("adapter");
    adapter.set_timeout(Duration::from_secs(2));
    let error = adapter.initialize().await.expect_err("closed adapter");
    assert!(error.to_string().contains("closed"), "{error}");

    let script = r#"import sys
sys.stdout.buffer.write(b"X-Unknown: 1\r\n\r\n{}")
sys.stdout.buffer.flush()
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut adapter = ide_dap::DebugAdapter::spawn_command(command)
        .await
        .expect("adapter");
    adapter.set_timeout(Duration::from_secs(2));
    let error = adapter.initialize().await.expect_err("missing length");
    assert!(error.to_string().contains("Content-Length"), "{error}");
}

#[tokio::test]
async fn waiting_for_an_event_that_never_arrives_times_out() {
    if !python_available() {
        eprintln!("skipping fake adapter test: python3 is unavailable");
        return;
    }
    let directory = tempfile::tempdir().expect("temporary directory");
    let log = directory.path().join("dap.log");
    let mut adapter = spawn_fake(&log).await;
    let started = std::time::Instant::now();
    let error = adapter
        .wait_for_any_event_timeout(&["never-sent"], Duration::from_millis(300))
        .await
        .expect_err("waiting forever for an event must time out");
    assert!(error.to_string().contains("timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
    // A timed-out wait must leave the stream usable.
    adapter
        .initialize()
        .await
        .expect("initialize after timeout");
    adapter.kill().await;
}
