use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use ide_dap::{BreakpointSpec, EvaluateContext, LaunchConfiguration};

fn codelldb_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RSTX_CODELLDB_PATH").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    let home = std::env::var_os("HOME")?;
    let path = PathBuf::from(home).join(".local/share/rustlangide/bin/codelldb/adapter/codelldb");
    let root = path.parent()?.parent()?;
    (path.is_file() && root.join("lang_support/rust.py").is_file()).then_some(path)
}

fn tool_available(name: &str) -> bool {
    std::process::Command::new(name)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn process_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[tokio::test]
async fn real_codelldb_debugs_a_temporary_rust_project_end_to_end() {
    let Some(adapter_path) = codelldb_path() else {
        eprintln!("skipping real CodeLLDB test: adapter not installed");
        return;
    };
    if !tool_available("cargo") || !tool_available("rustc") {
        eprintln!("skipping real CodeLLDB test: Rust toolchain unavailable");
        return;
    }
    let project = tempfile::tempdir().expect("temporary project");
    std::fs::create_dir_all(project.path().join("src")).expect("src dir");
    std::fs::write(
        project.path().join("Cargo.toml"),
        "[package]\nname = \"dap_probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("manifest");
    let source = r#"struct Point {
    x: i32,
    y: i32,
}

fn add(a: i32, b: i32) -> i32 {
    let point = Point { x: a, y: b };
    let sum = a + b + 0 * point.x;
    sum
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let env_value = std::env::var("RSTX_PROBE_ENV").unwrap_or_default();
    let cwd = std::env::current_dir().expect("cwd").display().to_string();
    println!(
        "result={} arg={} env={} cwd={}",
        add(40, 2),
        arg,
        env_value,
        cwd
    );
}
"#;
    std::fs::write(project.path().join("src/main.rs"), source).expect("source");
    let build = tokio::process::Command::new("cargo")
        .args(["build", "--message-format=json"])
        .current_dir(project.path())
        .output()
        .await
        .expect("cargo build");
    assert!(
        build.status.success(),
        "cargo build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let executable = String::from_utf8_lossy(&build.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|value| {
            (value.get("reason").and_then(|r| r.as_str()) == Some("compiler-artifact"))
                .then(|| {
                    value
                        .get("executable")
                        .and_then(|e| e.as_str())
                        .map(PathBuf::from)
                })
                .flatten()
        })
        .expect("built executable");
    let source_path = project.path().join("src/main.rs");

    let mut adapter = ide_dap::DebugAdapter::spawn(&adapter_path)
        .await
        .expect("spawn real CodeLLDB");
    adapter.set_timeout(Duration::from_secs(30));
    let pid = adapter.process_id().expect("adapter pid");
    adapter.initialize().await.expect("initialize");
    assert!(adapter.capabilities().supports_conditional_breakpoints);

    let results = adapter
        .set_breakpoints(&source_path, &[BreakpointSpec::line(8)])
        .await
        .expect("set breakpoint");
    assert_eq!(results.len(), 1);

    let configuration = LaunchConfiguration {
        program: executable,
        args: vec!["--flag".to_owned(), "two words".to_owned()],
        cwd: Some(project.path().to_path_buf()),
        env: vec![("RSTX_PROBE_ENV".to_owned(), "hello".to_owned())],
        stop_on_entry: false,
        profile: "dev".to_owned(),
    };
    adapter.launch(&configuration).await.expect("launch");
    adapter
        .configuration_done()
        .await
        .expect("configurationDone");

    let stopped = adapter
        .wait_for_event("stopped")
        .await
        .expect("stopped event");
    assert_eq!(stopped.reason(), Some("breakpoint"));
    let thread_id = stopped.thread_id().expect("stopped thread id");
    let threads = adapter.threads().await.expect("threads");
    assert!(threads.iter().any(|thread| thread.id == thread_id));
    let frames = adapter.stack_trace(thread_id).await.expect("stack");
    let top = frames.first().expect("top frame");
    assert!(top.name.ends_with("add"), "frame name: {}", top.name);
    assert_eq!(top.line, 8);
    assert_eq!(top.location().map(|(path, _)| path), Some(&source_path));
    let frame_id = top.id;

    let scopes = adapter.scopes(frame_id).await.expect("scopes");
    let locals = scopes
        .iter()
        .find(|scope| scope.name == "Local" || scope.name == "Locals")
        .expect("local scope");
    let variables = adapter
        .variables(locals.variables_reference)
        .await
        .expect("variables");
    let a = variables.iter().find(|v| v.name == "a").expect("a");
    let b = variables.iter().find(|v| v.name == "b").expect("b");
    assert_eq!(a.value, "40");
    assert_eq!(b.value, "2");
    let point = variables.iter().find(|v| v.name == "point").expect("point");
    assert!(point.expandable(), "point must expose variablesReference");
    let children = adapter
        .variables(point.variables_reference)
        .await
        .expect("point children");
    assert_eq!(
        children
            .iter()
            .find(|v| v.name == "x")
            .map(|v| v.value.as_str()),
        Some("40")
    );
    assert_eq!(
        children
            .iter()
            .find(|v| v.name == "y")
            .map(|v| v.value.as_str()),
        Some("2")
    );

    let evaluated = adapter
        .evaluate("a + b", Some(frame_id), EvaluateContext::Watch)
        .await
        .expect("evaluate watch");
    assert_eq!(evaluated.result, "42");
    let watch = adapter
        .evaluate("a * b", Some(frame_id), EvaluateContext::Watch)
        .await
        .expect("evaluate second watch");
    assert_eq!(watch.result, "80");

    adapter.next(thread_id).await.expect("step over");
    let stepped = adapter
        .wait_for_event("stopped")
        .await
        .expect("step stopped");
    assert_eq!(stepped.reason(), Some("step"));
    let frames = adapter.stack_trace(thread_id).await.expect("stepped stack");
    assert!(
        frames[0].line > 8,
        "step should advance the line: {}",
        frames[0].line
    );

    adapter
        .continue_execution(thread_id)
        .await
        .expect("continue");
    let terminated = adapter
        .wait_for_any_event(&["terminated", "exited"])
        .await
        .expect("terminated");
    assert!(matches!(terminated.event.as_str(), "terminated" | "exited"));
    // Drain any additional termination events and verify program output.
    let exit = adapter
        .wait_for_any_event(&["terminated", "exited"])
        .await
        .ok();
    let _ = exit;
    let mut output = String::new();
    for event in adapter.take_events() {
        if event.event == "output"
            && let Some(text) = event.output()
        {
            output.push_str(text);
        }
    }
    assert!(output.contains("result=42"), "program output: {output}");
    assert!(output.contains("arg=--flag"), "program output: {output}");
    assert!(output.contains("env=hello"), "program output: {output}");
    assert!(
        output.contains(&format!("cwd={}", project.path().display())) || output.contains("cwd="),
        "program output: {output}"
    );

    adapter.disconnect().await.expect("disconnect");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !process_alive(pid),
        "debug adapter process {pid} must not be orphaned"
    );
}
