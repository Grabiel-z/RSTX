use std::{path::Path, process::Stdio};

use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
};

use crate::{CargoDiagnostic, CargoError, CargoEvent, TargetKind, TargetRef, parse_diagnostic};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CargoOperation {
    #[default]
    Build,
    BuildRelease,
    Run,
    Check,
    Test,
    Clippy,
    Fmt,
}

impl CargoOperation {
    pub const ALL: &'static [CargoOperation] = &[
        Self::Build,
        Self::BuildRelease,
        Self::Run,
        Self::Check,
        Self::Test,
        Self::Clippy,
        Self::Fmt,
    ];

    pub const fn subcommand(self) -> &'static str {
        match self {
            Self::Build | Self::BuildRelease => "build",
            Self::Run => "run",
            Self::Check => "check",
            Self::Test => "test",
            Self::Clippy => "clippy",
            Self::Fmt => "fmt",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Build => "cargo_center.op.build",
            Self::BuildRelease => "cargo_center.op.build_release",
            Self::Run => "cargo_center.op.run",
            Self::Check => "cargo_center.op.check",
            Self::Test => "cargo_center.op.test",
            Self::Clippy => "cargo_center.op.clippy",
            Self::Fmt => "cargo_center.op.fmt",
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CargoRequest {
    pub operation: CargoOperation,
    pub package: Option<String>,
    pub target: Option<TargetRef>,
    pub release: bool,
    pub program_args: Vec<String>,
}

fn push_target_selector(
    arguments: &mut Vec<String>,
    target: &TargetRef,
    allow_all_kinds: bool,
) -> Result<(), CargoError> {
    let flag = target.kind.selector_flag().ok_or_else(|| {
        CargoError::InvalidRequest(format!(
            "target '{}' of kind '{}' cannot be selected for this operation",
            target.name,
            target.kind.label()
        ))
    })?;
    if !allow_all_kinds && !matches!(target.kind, TargetKind::Bin | TargetKind::Example) {
        return Err(CargoError::InvalidRequest(format!(
            "cannot run target '{}' of kind '{}'",
            target.name,
            target.kind.label()
        )));
    }
    arguments.push(flag.to_owned());
    if target.kind != TargetKind::Lib {
        arguments.push(target.name.clone());
    }
    Ok(())
}

/// Builds independent Cargo arguments. No argument is ever passed through a shell.
pub fn cargo_arguments(request: &CargoRequest) -> Result<Vec<String>, CargoError> {
    if !request.program_args.is_empty() && request.operation != CargoOperation::Run {
        return Err(CargoError::InvalidRequest(
            "program arguments are only valid for cargo run".to_owned(),
        ));
    }
    if request.operation == CargoOperation::Fmt {
        return Ok(vec!["fmt".to_owned(), "--all".to_owned()]);
    }
    let mut arguments = vec![request.operation.subcommand().to_owned()];
    let release = request.release || request.operation == CargoOperation::BuildRelease;
    match request.operation {
        CargoOperation::Run => {
            if release {
                arguments.push("--release".to_owned());
            }
            arguments.push("--message-format=json".to_owned());
            if let Some(package) = &request.package {
                arguments.push("-p".to_owned());
                arguments.push(package.clone());
            }
            if let Some(target) = &request.target {
                push_target_selector(&mut arguments, target, false)?;
            }
            if !request.program_args.is_empty() {
                arguments.push("--".to_owned());
                arguments.extend(request.program_args.iter().cloned());
            }
        }
        CargoOperation::Build | CargoOperation::BuildRelease | CargoOperation::Check => {
            if release {
                arguments.push("--release".to_owned());
            }
            arguments.push("--message-format=json".to_owned());
            if let Some(package) = &request.package {
                arguments.push("-p".to_owned());
                arguments.push(package.clone());
            }
            if let Some(target) = &request.target {
                push_target_selector(&mut arguments, target, true)?;
            }
        }
        CargoOperation::Test => {
            arguments.push("--message-format=json".to_owned());
            arguments.push("--no-fail-fast".to_owned());
            if let Some(package) = &request.package {
                arguments.push("-p".to_owned());
                arguments.push(package.clone());
            }
            if let Some(target) = &request.target {
                push_target_selector(&mut arguments, target, true)?;
            }
        }
        CargoOperation::Clippy => {
            arguments.push("--message-format=json".to_owned());
            if let Some(package) = &request.package {
                arguments.push("-p".to_owned());
                arguments.push(package.clone());
            } else {
                arguments.push("--workspace".to_owned());
            }
            if let Some(target) = &request.target {
                push_target_selector(&mut arguments, target, true)?;
            }
            arguments.extend(["--".to_owned(), "-D".to_owned(), "warnings".to_owned()]);
        }
        CargoOperation::Fmt => unreachable!("format handled above"),
    }
    Ok(arguments)
}

/// Human-readable command line for display only. Execution uses `cargo_arguments`.
pub fn display_command_line(arguments: &[String]) -> String {
    let mut line = String::from("cargo");
    for argument in arguments {
        line.push(' ');
        if argument.is_empty() || argument.chars().any(char::is_whitespace) {
            line.push('"');
            line.push_str(&argument.replace('"', "\\\""));
            line.push('"');
        } else {
            line.push_str(argument);
        }
    }
    line
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CargoExit {
    Exited { code: Option<i32>, success: bool },
    Cancelled,
}

impl CargoExit {
    pub const fn is_success(self) -> bool {
        matches!(self, Self::Exited { success: true, .. })
    }

    pub const fn is_cancelled(self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

pub enum StdoutLine {
    Diagnostic(CargoDiagnostic),
    JsonMetadata,
    Text,
}

pub fn classify_stdout_line(line: &str) -> StdoutLine {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('{') {
        return StdoutLine::Text;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return StdoutLine::Text;
    };
    let Some(reason) = value.get("reason").and_then(serde_json::Value::as_str) else {
        return StdoutLine::Text;
    };
    match reason {
        "compiler-message" => {
            parse_diagnostic(trimmed).map_or(StdoutLine::Text, StdoutLine::Diagnostic)
        }
        "compiler-artifact" | "build-finished" | "build-script-executed" => {
            StdoutLine::JsonMetadata
        }
        _ => StdoutLine::Text,
    }
}

pub(crate) struct ProcessEnd {
    pub(crate) exit: CargoExit,
}

#[cfg(unix)]
fn kill_process_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        // The child is started as its own process group leader, so the negative
        // pid also terminates rustc and test binaries spawned by Cargo.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.start_kill();
}

#[cfg(not(unix))]
fn kill_process_tree(child: &mut tokio::process::Child) {
    let _ = child.start_kill();
}

pub(crate) async fn run_process(
    arguments: Vec<String>,
    workspace: &Path,
    parse_json: bool,
    mut cancel: Option<watch::Receiver<bool>>,
    mut on_event: impl FnMut(CargoEvent) + Send,
) -> Result<ProcessEnd, CargoError> {
    let mut command = Command::new("cargo");
    command
        .args(&arguments)
        .current_dir(workspace)
        .env("CARGO_TERM_COLOR", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CargoError::Io(std::io::Error::other("cargo started without stdout")))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| CargoError::Io(std::io::Error::other("cargo started without stderr")))?;
    let (sender, mut receiver) = mpsc::channel::<CargoEvent>(128);
    let stdout_sender = sender.clone();
    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stdout).lines();
        while let Some(line) = reader.next_line().await? {
            let event = if parse_json {
                match classify_stdout_line(&line) {
                    StdoutLine::Diagnostic(diagnostic) => CargoEvent::Diagnostic(diagnostic),
                    StdoutLine::JsonMetadata => continue,
                    StdoutLine::Text => CargoEvent::Stdout(line),
                }
            } else {
                CargoEvent::Stdout(line)
            };
            if stdout_sender.send(event).await.is_err() {
                break;
            }
        }
        Ok::<_, std::io::Error>(())
    });
    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Some(line) = reader.next_line().await? {
            if sender.send(CargoEvent::Stderr(line)).await.is_err() {
                break;
            }
        }
        Ok::<_, std::io::Error>(())
    });
    let mut status = None;
    let mut cancelled = false;
    let mut streams_closed = false;
    let mut cancel_open = cancel.is_some();
    while status.is_none() || !streams_closed {
        let cancel_change = async {
            match cancel.as_mut() {
                Some(receiver) => receiver.changed().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            result = child.wait(), if status.is_none() => {
                status = Some(result?);
            }
            changed = cancel_change, if cancel_open && !cancelled => {
                match changed {
                    Ok(()) => {
                        if cancel.as_ref().is_some_and(|receiver| *receiver.borrow()) {
                            cancelled = true;
                            cancel_open = false;
                            kill_process_tree(&mut child);
                        }
                    }
                    Err(_) => {
                        cancel_open = false;
                    }
                }
            }
            event = receiver.recv(), if !streams_closed => match event {
                Some(event) => on_event(event),
                None => streams_closed = true,
            }
        }
    }
    stdout_task.await.map_err(std::io::Error::other)??;
    stderr_task.await.map_err(std::io::Error::other)??;
    let status =
        status.ok_or_else(|| CargoError::Process("cargo ended without status".to_owned()))?;
    let exit = if cancelled {
        CargoExit::Cancelled
    } else {
        CargoExit::Exited {
            code: status.code(),
            success: status.success(),
        }
    };
    Ok(ProcessEnd { exit })
}

pub async fn run_request(
    request: &CargoRequest,
    workspace: &Path,
    cancel: watch::Receiver<bool>,
    on_event: impl FnMut(CargoEvent) + Send,
) -> Result<CargoExit, CargoError> {
    let arguments = cargo_arguments(request)?;
    let end = run_process(arguments, workspace, true, Some(cancel), on_event).await?;
    Ok(end.exit)
}

pub fn parse_test_list(output: &str) -> Vec<String> {
    let mut tests = Vec::new();
    for raw_line in output.lines() {
        let line = strip_ansi(raw_line);
        let line = line.trim();
        if let Some(name) = line.strip_suffix(": test") {
            let name = name.trim();
            if !name.is_empty() && !tests.iter().any(|existing| existing == name) {
                tests.push(name.to_owned());
            }
        }
    }
    tests
}

pub fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else if character != '\r' {
            output.push(character);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(name: &str, kind: TargetKind) -> TargetRef {
        TargetRef {
            name: name.to_owned(),
            kind,
        }
    }

    fn request(operation: CargoOperation) -> CargoRequest {
        CargoRequest {
            operation,
            ..CargoRequest::default()
        }
    }

    #[test]
    fn builds_workspace_build_and_release_arguments() {
        assert_eq!(
            cargo_arguments(&request(CargoOperation::Build)).unwrap(),
            ["build", "--message-format=json"]
        );
        assert_eq!(
            cargo_arguments(&request(CargoOperation::BuildRelease)).unwrap(),
            ["build", "--release", "--message-format=json"]
        );
    }

    #[test]
    fn selects_package_and_concrete_binary_without_ambiguity() {
        let mut run = request(CargoOperation::Run);
        run.package = Some("package-b".to_owned());
        run.target = Some(target("cli", TargetKind::Bin));
        run.release = true;
        run.program_args = vec!["--port".to_owned(), "8080".to_owned()];
        assert_eq!(
            cargo_arguments(&run).unwrap(),
            [
                "run",
                "--release",
                "--message-format=json",
                "-p",
                "package-b",
                "--bin",
                "cli",
                "--",
                "--port",
                "8080"
            ]
        );

        let mut test = request(CargoOperation::Test);
        test.package = Some("package-b".to_owned());
        test.target = Some(target("cli", TargetKind::Bin));
        assert_eq!(
            cargo_arguments(&test).unwrap(),
            [
                "test",
                "--message-format=json",
                "--no-fail-fast",
                "-p",
                "package-b",
                "--bin",
                "cli"
            ]
        );
    }

    #[test]
    fn rejects_incompatible_run_targets_and_program_arguments() {
        let mut run = request(CargoOperation::Run);
        run.target = Some(target("app", TargetKind::Lib));
        assert!(matches!(
            cargo_arguments(&run),
            Err(CargoError::InvalidRequest(_))
        ));
        let mut build = request(CargoOperation::Build);
        build.program_args = vec!["--oops".to_owned()];
        assert!(matches!(
            cargo_arguments(&build),
            Err(CargoError::InvalidRequest(_))
        ));
    }

    #[test]
    fn clippy_uses_workspace_or_explicit_selection() {
        assert_eq!(
            cargo_arguments(&request(CargoOperation::Clippy)).unwrap(),
            [
                "clippy",
                "--message-format=json",
                "--workspace",
                "--",
                "-D",
                "warnings"
            ]
        );
        let mut selected = request(CargoOperation::Clippy);
        selected.package = Some("package-a".to_owned());
        assert_eq!(
            cargo_arguments(&selected).unwrap(),
            [
                "clippy",
                "--message-format=json",
                "-p",
                "package-a",
                "--",
                "-D",
                "warnings"
            ]
        );
    }

    #[test]
    fn fmt_is_always_workspace_wide() {
        assert_eq!(
            cargo_arguments(&request(CargoOperation::Fmt)).unwrap(),
            ["fmt", "--all"]
        );
    }

    #[test]
    fn parses_libtest_listings_and_ignores_summary_lines() {
        let output = "tests::ok: test\ntests::skipped: test\n\n2 tests, 0 benchmarks\n";
        assert_eq!(parse_test_list(output), ["tests::ok", "tests::skipped"]);
        assert_eq!(
            parse_test_list("src/lib.rs - add (line 2): test\n1 test, 0 benchmarks\n"),
            ["src/lib.rs - add (line 2)"]
        );
        assert!(parse_test_list("garbage\r\n: test\r\n").is_empty());
    }

    #[test]
    fn displays_arguments_with_quotes_when_needed() {
        let line =
            display_command_line(&["run".to_owned(), "--".to_owned(), "hello world".to_owned()]);
        assert_eq!(line, "cargo run -- \"hello world\"");
    }
}
