use std::{path::Path, process::ExitStatus};

use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

mod command;
mod graph;
mod metadata;
mod test_runner;

pub use command::*;
pub use graph::*;
pub use metadata::*;
pub use test_runner::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CargoAction {
    Run,
    Test,
    Check,
    Clippy,
    Fmt,
}

impl CargoAction {
    pub fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Run => &["run"],
            Self::Test => &["test"],
            Self::Check => &["check", "--message-format=json"],
            Self::Clippy => &["clippy", "--workspace", "--", "-D", "warnings"],
            Self::Fmt => &["fmt", "--all"],
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoDiagnostic {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub severity: Option<String>,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CargoEvent {
    Stdout(String),
    Stderr(String),
    Diagnostic(CargoDiagnostic),
}

pub async fn run(
    action: CargoAction,
    workspace: &Path,
    on_event: impl FnMut(CargoEvent) + Send,
) -> std::io::Result<ExitStatus> {
    run_arguments(
        action
            .arguments()
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect(),
        workspace,
        on_event,
    )
    .await
}

pub async fn run_bin(
    action: CargoAction,
    workspace: &Path,
    bin_name: &str,
    on_event: impl FnMut(CargoEvent) + Send,
) -> std::io::Result<ExitStatus> {
    run_arguments(arguments_for_bin(action, bin_name), workspace, on_event).await
}

fn arguments_for_bin(action: CargoAction, bin_name: &str) -> Vec<String> {
    let mut arguments = action
        .arguments()
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect::<Vec<_>>();
    if matches!(action, CargoAction::Run | CargoAction::Test) {
        arguments.extend(["--bin".to_owned(), bin_name.to_owned()]);
    }
    arguments
}

async fn run_arguments(
    arguments: Vec<String>,
    workspace: &Path,
    mut on_event: impl FnMut(CargoEvent) + Send,
) -> std::io::Result<ExitStatus> {
    let parse_json = arguments
        .iter()
        .any(|argument| argument == "--message-format=json");
    let mut command = Command::new("cargo");
    command
        .args(&arguments)
        .current_dir(workspace)
        .env("CARGO_TERM_COLOR", "never")
        .kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("Cargo child was started without a stdout pipe"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("Cargo child was started without a stderr pipe"))?;
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<CargoEvent>(64);
    let stdout_sender = sender.clone();
    let stdout_reader = tokio::spawn(async move {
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
    let stderr_reader = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Some(line) = reader.next_line().await? {
            if sender.send(CargoEvent::Stderr(line)).await.is_err() {
                break;
            }
        }
        Ok::<_, std::io::Error>(())
    });
    let mut status = None;
    let mut streams_closed = false;
    let wait = child.wait();
    tokio::pin!(wait);
    while status.is_none() || !streams_closed {
        tokio::select! {
            result = &mut wait, if status.is_none() => status = Some(result?),
            event = receiver.recv(), if !streams_closed => match event {
                Some(event) => on_event(event),
                None => streams_closed = true,
            },
        }
    }
    stdout_reader.await.map_err(std::io::Error::other)??;
    stderr_reader.await.map_err(std::io::Error::other)??;
    status.ok_or_else(|| std::io::Error::other("Cargo process ended without an exit status"))
}

pub fn parse_diagnostic(line: &str) -> Option<CargoDiagnostic> {
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("reason")?.as_str()? != "compiler-message" {
        return None;
    }
    let message = value.get("message")?;
    let span = message
        .get("spans")?
        .as_array()?
        .iter()
        .find(|span| span.get("is_primary").and_then(Value::as_bool) == Some(true))
        .or_else(|| message.get("spans")?.as_array()?.first());
    Some(CargoDiagnostic {
        file: span
            .and_then(|span| span.get("file_name"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        line: span
            .and_then(|span| span.get("line_start"))
            .and_then(Value::as_u64)
            .map(|line| line as u32),
        column: span
            .and_then(|span| span.get("column_start"))
            .and_then(Value::as_u64)
            .map(|column| column as u32),
        severity: message
            .get("level")
            .and_then(Value::as_str)
            .map(str::to_owned),
        code: message
            .get("code")
            .and_then(|code| {
                code.get("code")
                    .and_then(Value::as_str)
                    .or_else(|| code.as_str())
            })
            .map(str::to_owned),
        message: message
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("compiler diagnostic")
            .to_owned(),
    })
}

pub async fn build_executable(workspace: &Path) -> std::io::Result<std::path::PathBuf> {
    build_executable_for_bin(workspace, None).await
}

pub async fn build_executable_for_bin(
    workspace: &Path,
    bin_name: Option<&str>,
) -> std::io::Result<std::path::PathBuf> {
    let mut command = Command::new("cargo");
    command.args(["build", "--message-format=json"]);
    if let Some(bin_name) = bin_name {
        command.args(["--bin", bin_name]);
    }
    let output = command.current_dir(workspace).output().await?;
    if !output.status.success() {
        return Err(std::io::Error::other(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(Value::as_str) == Some("compiler-artifact")
            && let Some(executable) = value.get("executable").and_then(Value::as_str)
        {
            return Ok(std::path::PathBuf::from(executable));
        }
    }
    Err(std::io::Error::other(
        "cargo build produced no executable artifact",
    ))
}

#[cfg(test)]
mod tests {
    use super::{CargoAction, CargoDiagnostic, arguments_for_bin, parse_diagnostic};

    #[test]
    fn cargo_check_enables_json_messages() {
        assert_eq!(
            CargoAction::Check.arguments(),
            &["check", "--message-format=json"]
        );
    }

    #[test]
    fn run_and_test_can_select_one_binary_target() {
        assert_eq!(
            arguments_for_bin(CargoAction::Run, "ejercicio_20"),
            ["run", "--bin", "ejercicio_20"]
        );
        assert_eq!(
            arguments_for_bin(CargoAction::Test, "ejercicio_20"),
            ["test", "--bin", "ejercicio_20"]
        );
        assert_eq!(
            arguments_for_bin(CargoAction::Check, "ejercicio_20"),
            ["check", "--message-format=json"]
        );
    }

    #[test]
    fn parses_primary_compiler_span() {
        let line = r#"{"reason":"compiler-message","message":{"level":"error","code":{"code":"E0308","explanation":null},"message":"mismatch","spans":[{"file_name":"src/lib.rs","line_start":8,"column_start":3,"is_primary":true}]}}"#;
        assert_eq!(
            parse_diagnostic(line),
            Some(CargoDiagnostic {
                file: Some("src/lib.rs".to_owned()),
                line: Some(8),
                column: Some(3),
                severity: Some("error".to_owned()),
                code: Some("E0308".to_owned()),
                message: "mismatch".to_owned(),
            })
        );
    }
}
