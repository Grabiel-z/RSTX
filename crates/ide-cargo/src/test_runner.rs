use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use tokio::{process::Command, sync::watch};

use crate::{
    CargoError, CargoEvent, CargoExit, CargoProject, TargetKind, TargetRef,
    command::parse_test_list, command::run_process, command::strip_ansi,
};

const FAILURE_OUTPUT_LIMIT: usize = 16 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TestLocation {
    pub path: PathBuf,
    pub line: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscoveredTest {
    pub package: String,
    pub target: TargetRef,
    pub name: String,
    pub is_doctest: bool,
    pub location: Option<TestLocation>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum TestScope {
    #[default]
    Workspace,
    Package(String),
    Target {
        package: String,
        target: TargetRef,
    },
    Test {
        package: String,
        target: TargetRef,
        name: String,
        is_doctest: bool,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TestRunRequest {
    pub scope: TestScope,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestOutcome {
    Passed,
    Failed,
    Ignored,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestSummary {
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub measured: usize,
    pub filtered_out: usize,
    pub duration_secs: Option<f64>,
    pub success: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TestStreamEvent {
    TargetStarted {
        target_name: String,
        is_doctest: bool,
    },
    Status {
        name: String,
        outcome: TestOutcome,
    },
    FailureOutput {
        name: String,
        output: String,
    },
    Summary(TestSummary),
}

pub enum TestRunEvent {
    Cargo(CargoEvent),
    Stream(TestStreamEvent),
}

fn push_target_flag(arguments: &mut Vec<String>, target: &TargetRef) -> Result<(), CargoError> {
    let flag = target.kind.selector_flag().ok_or_else(|| {
        CargoError::InvalidRequest(format!(
            "target '{}' of kind '{}' cannot be tested",
            target.name,
            target.kind.label()
        ))
    })?;
    arguments.push(flag.to_owned());
    if target.kind != TargetKind::Lib {
        arguments.push(target.name.clone());
    }
    Ok(())
}

/// Builds independent Cargo arguments for a test run. Exact matching is used
/// for regular libtest tests; doctests use the unique rustdoc test name.
pub fn test_arguments(request: &TestRunRequest) -> Result<Vec<String>, CargoError> {
    let mut arguments = vec!["test".to_owned(), "--message-format=json".to_owned()];
    match &request.scope {
        TestScope::Workspace => {
            arguments.push("--no-fail-fast".to_owned());
            arguments.push("--workspace".to_owned());
        }
        TestScope::Package(package) => {
            arguments.push("--no-fail-fast".to_owned());
            arguments.push("-p".to_owned());
            arguments.push(package.clone());
        }
        TestScope::Target { package, target } => {
            arguments.push("--no-fail-fast".to_owned());
            arguments.push("-p".to_owned());
            arguments.push(package.clone());
            push_target_flag(&mut arguments, target)?;
        }
        TestScope::Test {
            package,
            target,
            name,
            is_doctest,
        } => {
            arguments.push("-p".to_owned());
            arguments.push(package.clone());
            if *is_doctest || target.kind == TargetKind::Lib && name.contains(" - ") {
                arguments.push("--doc".to_owned());
                arguments.extend(["--".to_owned(), name.clone()]);
            } else {
                push_target_flag(&mut arguments, target)?;
                arguments.extend(["--".to_owned(), "--exact".to_owned(), name.clone()]);
            }
        }
    }
    Ok(arguments)
}

#[derive(Default)]
pub struct TestOutputParser {
    in_failure: bool,
    failure_name: String,
    failure_lines: Vec<String>,
}

impl TestOutputParser {
    pub fn feed(&mut self, raw_line: &str) -> Vec<TestStreamEvent> {
        let line = strip_ansi(raw_line);
        let mut events = Vec::new();
        if let Some(name) = failure_header(&line) {
            self.flush_failure(&mut events);
            self.in_failure = true;
            self.failure_name = name;
            return events;
        }
        if self.in_failure {
            let trimmed = line.trim();
            if trimmed == "failures:" || line.trim_start().starts_with("test result:") {
                self.flush_failure(&mut events);
            } else {
                self.failure_lines.push(line);
                return events;
            }
        }
        if let Some(event) = parse_test_status(&line) {
            events.push(event);
        } else if let Some(summary) = parse_summary(&line) {
            events.push(TestStreamEvent::Summary(summary));
        }
        events
    }

    pub fn finish(&mut self) -> Vec<TestStreamEvent> {
        let mut events = Vec::new();
        self.flush_failure(&mut events);
        events
    }

    fn flush_failure(&mut self, events: &mut Vec<TestStreamEvent>) {
        if !self.in_failure {
            return;
        }
        self.in_failure = false;
        let mut lines = std::mem::take(&mut self.failure_lines);
        while lines.first().is_some_and(|line| line.trim().is_empty()) {
            lines.remove(0);
        }
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        let mut output = lines.join("\n");
        if output.len() > FAILURE_OUTPUT_LIMIT {
            let mut end = FAILURE_OUTPUT_LIMIT;
            while !output.is_char_boundary(end) {
                end -= 1;
            }
            output.truncate(end);
        }
        events.push(TestStreamEvent::FailureOutput {
            name: std::mem::take(&mut self.failure_name),
            output,
        });
    }
}

fn failure_header(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let inner = trimmed
        .strip_prefix("---- ")?
        .strip_suffix(" stdout ----")?;
    let name = inner.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn parse_test_status(line: &str) -> Option<TestStreamEvent> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix("test ")?;
    let (name, status) = rest.rsplit_once(" ... ")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let status = status.trim();
    let outcome = if status == "ok" {
        TestOutcome::Passed
    } else if status == "FAILED" {
        TestOutcome::Failed
    } else if status == "ignored" || status.starts_with("ignored,") {
        TestOutcome::Ignored
    } else {
        return None;
    };
    Some(TestStreamEvent::Status {
        name: name.to_owned(),
        outcome,
    })
}

fn parse_summary(line: &str) -> Option<TestSummary> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("test result:")?.trim();
    if !rest.starts_with("ok") && !rest.starts_with("FAILED") {
        return None;
    }
    let success = rest.starts_with("ok");
    let count = |keyword: &str| -> usize {
        rest.split(';')
            .find(|segment| segment.contains(keyword))
            .and_then(|segment| {
                segment
                    .split_whitespace()
                    .find_map(|word| word.parse::<usize>().ok())
            })
            .unwrap_or(0)
    };
    let duration_secs = rest.rsplit_once("finished in").and_then(|(_, tail)| {
        tail.trim()
            .trim_end_matches(|character: char| !character.is_ascii_digit() && character != '.')
            .parse::<f64>()
            .ok()
    });
    Some(TestSummary {
        passed: count("passed"),
        failed: count("failed"),
        ignored: count("ignored"),
        measured: count("measured"),
        filtered_out: rest
            .split(';')
            .find(|segment| segment.contains("filtered out"))
            .and_then(|segment| {
                segment
                    .split_whitespace()
                    .find_map(|word| word.parse::<usize>().ok())
            })
            .unwrap_or(0),
        duration_secs,
        success,
    })
}

async fn run_capture(
    arguments: &[String],
    workspace: &Path,
) -> Result<(bool, String, String), CargoError> {
    let output = Command::new("cargo")
        .args(arguments)
        .current_dir(workspace)
        .env("CARGO_TERM_COLOR", "never")
        .kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .await?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

fn stderr_tail(stderr: &str) -> String {
    let mut tail = stderr.trim().to_owned();
    if tail.len() > 2000 {
        let mut start = tail.len() - 2000;
        while !tail.is_char_boundary(start) {
            start += 1;
        }
        tail = tail[start..].to_owned();
    }
    tail
}

/// Discovers tests with Cargo's real harnesses (`cargo test -- --list`), one
/// target at a time so a package or workspace is never run as a whole.
pub async fn discover_tests(
    project: &CargoProject,
    package_filter: Option<&str>,
) -> Result<Vec<DiscoveredTest>, CargoError> {
    let mut discovered = Vec::new();
    // Discovery compiles targets, so Cargo would happily rewrite a stale
    // `Cargo.lock`. Never touch the user's lock file: with a lock present the
    // commands run `--locked` and fail loudly instead of updating it.
    let locked = project.workspace_root.join("Cargo.lock").is_file();
    let start_test_command = |arguments: &mut Vec<String>| {
        arguments.push("test".to_owned());
        if locked {
            arguments.push("--locked".to_owned());
        }
    };
    for package in &project.packages {
        if package_filter.is_some_and(|filter| filter != package.name) {
            continue;
        }
        let mut has_test_target = false;
        let mut has_doctests = false;
        for target in &package.targets {
            if target.test && target.kind != TargetKind::Other {
                has_test_target = true;
            }
            if target.kind == TargetKind::Lib && target.doctest {
                has_doctests = true;
            }
        }
        if has_test_target || has_doctests {
            let mut no_run = Vec::new();
            start_test_command(&mut no_run);
            no_run.extend(["--no-run".to_owned(), "-p".to_owned(), package.name.clone()]);
            let (success, _, stderr) = run_capture(&no_run, &project.workspace_root).await?;
            if !success {
                return Err(CargoError::Process(format!(
                    "cargo test --no-run failed for {}: {}",
                    package.name,
                    stderr_tail(&stderr)
                )));
            }
        }
        for target in &package.targets {
            if !target.test || target.kind == TargetKind::Other {
                continue;
            }
            let Some(flag) = target.kind.selector_flag() else {
                continue;
            };
            let mut arguments = Vec::new();
            start_test_command(&mut arguments);
            arguments.extend(["-p".to_owned(), package.name.clone(), flag.to_owned()]);
            if target.kind != TargetKind::Lib {
                arguments.push(target.name.clone());
            }
            arguments.extend(["--".to_owned(), "--list".to_owned()]);
            let (success, stdout, stderr) =
                run_capture(&arguments, &project.workspace_root).await?;
            if !success {
                return Err(CargoError::Process(format!(
                    "cargo test --list failed for {} (target {}): {}",
                    package.name,
                    target.name,
                    stderr_tail(&stderr)
                )));
            }
            for name in parse_test_list(&stdout) {
                let location = find_test_location(package, target, &name);
                discovered.push(DiscoveredTest {
                    package: package.name.clone(),
                    target: target.reference(),
                    name,
                    is_doctest: false,
                    location,
                });
            }
        }
        if has_doctests {
            let mut arguments = Vec::new();
            start_test_command(&mut arguments);
            arguments.extend(["-p".to_owned(), package.name.clone(), "--doc".to_owned()]);
            arguments.extend(["--".to_owned(), "--list".to_owned()]);
            let (success, stdout, stderr) =
                run_capture(&arguments, &project.workspace_root).await?;
            if !success {
                return Err(CargoError::Process(format!(
                    "cargo test --doc --list failed for {}: {}",
                    package.name,
                    stderr_tail(&stderr)
                )));
            }
            let doc_target = package
                .targets
                .iter()
                .find(|target| target.kind == TargetKind::Lib && target.doctest)
                .map(|target| target.reference())
                .unwrap_or(TargetRef {
                    name: package.name.clone(),
                    kind: TargetKind::Lib,
                });
            for name in parse_test_list(&stdout) {
                let location = parse_doctest_location(&name).map(|(path, line)| TestLocation {
                    path: package.directory.join(path),
                    line,
                });
                discovered.push(DiscoveredTest {
                    package: package.name.clone(),
                    target: doc_target.clone(),
                    name,
                    is_doctest: true,
                    location,
                });
            }
        }
    }
    Ok(discovered)
}

fn parse_doctest_location(name: &str) -> Option<(PathBuf, usize)> {
    let (path, rest) = name.split_once(" - ")?;
    let line = rest
        .rsplit_once("(line ")
        .and_then(|(_, tail)| tail.trim_end_matches(')').trim().parse::<usize>().ok())?;
    Some((PathBuf::from(path.trim()), line))
}

fn find_test_location(
    _package: &crate::CargoPackage,
    target: &crate::CargoTarget,
    test_name: &str,
) -> Option<TestLocation> {
    let leaf = test_name.rsplit("::").next().unwrap_or(test_name);
    if leaf.is_empty() {
        return None;
    }
    let search_root = target.src_path.parent()?;
    let needle = format!("fn {leaf}");
    let mut files = Vec::new();
    collect_rust_files(search_root, 0, &mut files);
    files.sort();
    for file in files {
        let Ok(metadata) = std::fs::metadata(&file) else {
            continue;
        };
        if metadata.len() > 1024 * 1024 {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&file) else {
            continue;
        };
        for (index, line) in content.lines().enumerate() {
            let Some(position) = line.find(&needle) else {
                continue;
            };
            let before_ok = line[..position]
                .chars()
                .next_back()
                .is_none_or(|character| !character.is_alphanumeric() && character != '_');
            let after_ok = line[position + needle.len()..]
                .chars()
                .next()
                .is_none_or(|character| !character.is_alphanumeric() && character != '_');
            if before_ok && after_ok {
                return Some(TestLocation {
                    path: file,
                    line: index + 1,
                });
            }
        }
    }
    None
}

fn collect_rust_files(directory: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    if depth > 6 || files.len() >= 400 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "target" || name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_rust_files(&path, depth + 1, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

pub fn parse_target_marker(line: &str) -> Option<(String, bool)> {
    let line = strip_ansi(line);
    let trimmed = line.trim();
    if let Some(name) = trimmed.strip_prefix("Doc-tests ") {
        let name = name.trim();
        if !name.is_empty() {
            return Some((name.to_owned(), true));
        }
    }
    if trimmed.starts_with("Running ") {
        let executable = trimmed
            .rsplit_once(" (")
            .and_then(|(_, tail)| tail.strip_suffix(')'))?;
        let stem = Path::new(executable).file_stem()?.to_str()?;
        let target = match stem.rsplit_once('-') {
            Some((name, hash))
                if !name.is_empty()
                    && !hash.is_empty()
                    && hash.chars().all(|character| character.is_ascii_hexdigit()) =>
            {
                name
            }
            _ => stem,
        };
        return Some((target.to_owned(), false));
    }
    None
}

pub async fn run_test_request(
    request: &TestRunRequest,
    workspace: &Path,
    cancel: watch::Receiver<bool>,
    mut on_event: impl FnMut(TestRunEvent) + Send,
) -> Result<CargoExit, CargoError> {
    let arguments = test_arguments(request)?;
    let parser = Arc::new(Mutex::new(TestOutputParser::default()));
    let parser_for_events = Arc::clone(&parser);
    let exit = {
        let on_event = &mut on_event;
        run_process(arguments, workspace, true, Some(cancel), move |event| {
            match &event {
                CargoEvent::Stdout(line) => {
                    let stream_events = parser_for_events
                        .lock()
                        .map(|mut parser| parser.feed(line))
                        .unwrap_or_default();
                    for stream_event in stream_events {
                        on_event(TestRunEvent::Stream(stream_event));
                    }
                }
                CargoEvent::Stderr(line) => {
                    if let Some((target_name, is_doctest)) = parse_target_marker(line) {
                        on_event(TestRunEvent::Stream(TestStreamEvent::TargetStarted {
                            target_name,
                            is_doctest,
                        }));
                    }
                }
                CargoEvent::Diagnostic(_) => {}
            }
            on_event(TestRunEvent::Cargo(event));
        })
        .await?
        .exit
    };
    let remaining = parser
        .lock()
        .map(|mut parser| parser.finish())
        .unwrap_or_default();
    for stream_event in remaining {
        on_event(TestRunEvent::Stream(stream_event));
    }
    Ok(exit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_test_arguments_isolate_package_target_and_name() {
        let request = TestRunRequest {
            scope: TestScope::Test {
                package: "package-a".to_owned(),
                target: TargetRef {
                    name: "package_a".to_owned(),
                    kind: TargetKind::Lib,
                },
                name: "tests::calculator::adds_numbers".to_owned(),
                is_doctest: false,
            },
        };
        assert_eq!(
            test_arguments(&request).unwrap(),
            [
                "test",
                "--message-format=json",
                "-p",
                "package-a",
                "--lib",
                "--",
                "--exact",
                "tests::calculator::adds_numbers"
            ]
        );
    }

    #[test]
    fn workspace_and_target_arguments_use_workspace_and_selector() {
        let workspace = TestRunRequest::default();
        assert_eq!(
            test_arguments(&workspace).unwrap(),
            [
                "test",
                "--message-format=json",
                "--no-fail-fast",
                "--workspace"
            ]
        );
        let target = TestRunRequest {
            scope: TestScope::Target {
                package: "package-a".to_owned(),
                target: TargetRef {
                    name: "api".to_owned(),
                    kind: TargetKind::Test,
                },
            },
        };
        assert_eq!(
            test_arguments(&target).unwrap(),
            [
                "test",
                "--message-format=json",
                "--no-fail-fast",
                "-p",
                "package-a",
                "--test",
                "api"
            ]
        );
    }

    #[test]
    fn doctest_arguments_do_not_use_exact_flag() {
        let request = TestRunRequest {
            scope: TestScope::Test {
                package: "probe".to_owned(),
                target: TargetRef {
                    name: "probe".to_owned(),
                    kind: TargetKind::Lib,
                },
                name: "src/lib.rs - add (line 2)".to_owned(),
                is_doctest: true,
            },
        };
        assert_eq!(
            test_arguments(&request).unwrap(),
            [
                "test",
                "--message-format=json",
                "-p",
                "probe",
                "--doc",
                "--",
                "src/lib.rs - add (line 2)"
            ]
        );
    }

    #[test]
    fn parses_passed_failed_ignored_and_failure_output() {
        let mut parser = TestOutputParser::default();
        let mut events = Vec::new();
        let lines = [
            "",
            "running 4 tests",
            "test a ... ok",
            "test b ... FAILED",
            "test c ... ignored",
            "test d ... ignored, slow",
            "",
            "failures:",
            "",
            "---- b stdout ----",
            "",
            "thread 'b' panicked at src/lib.rs:9:22:",
            "assertion `left == right` failed",
            "",
            "",
            "failures:",
            "    b",
            "",
            "test result: FAILED. 1 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.03s",
        ];
        for line in lines {
            events.extend(parser.feed(line));
        }
        events.extend(parser.finish());
        assert!(events.contains(&TestStreamEvent::Status {
            name: "a".to_owned(),
            outcome: TestOutcome::Passed
        }));
        assert!(events.contains(&TestStreamEvent::Status {
            name: "b".to_owned(),
            outcome: TestOutcome::Failed
        }));
        assert!(events.contains(&TestStreamEvent::Status {
            name: "c".to_owned(),
            outcome: TestOutcome::Ignored
        }));
        assert!(
            events.contains(&TestStreamEvent::FailureOutput {
                name: "b".to_owned(),
                output: "thread 'b' panicked at src/lib.rs:9:22:\nassertion `left == right` failed"
                    .to_owned()
            })
        );
        assert!(events.contains(&TestStreamEvent::Summary(TestSummary {
            passed: 1,
            failed: 1,
            ignored: 2,
            measured: 0,
            filtered_out: 0,
            duration_secs: Some(0.03),
            success: false,
        })));
    }

    #[test]
    fn ignores_malformed_lines_and_preserves_doctest_names_with_spaces() {
        let mut parser = TestOutputParser::default();
        let events = parser.feed("test src/lib.rs - add (line 2) ... ok");
        assert_eq!(
            events,
            vec![TestStreamEvent::Status {
                name: "src/lib.rs - add (line 2)".to_owned(),
                outcome: TestOutcome::Passed
            }]
        );
        assert!(parser.feed("not a test line").is_empty());
        assert!(parser.feed("test  ... ok").is_empty());
        assert!(parser.feed("test foo ... benchmark").is_empty());
        assert!(parser.feed("test result: nonsense").is_empty());
    }

    #[test]
    fn parses_cargo_target_markers_from_stderr() {
        assert_eq!(
            parse_target_marker(
                "     Running unittests src/lib.rs (target/debug/deps/package_a-02c40cad)"
            ),
            Some(("package_a".to_owned(), false))
        );
        assert_eq!(
            parse_target_marker("     Running tests/api.rs (target/debug/deps/api-abcdef12)"),
            Some(("api".to_owned(), false))
        );
        assert_eq!(
            parse_target_marker("   Doc-tests package_a"),
            Some(("package_a".to_owned(), true))
        );
        assert_eq!(parse_target_marker("   Compiling package-a v0.1.0"), None);
    }

    #[test]
    fn parses_doctest_location() {
        let (path, line) = parse_doctest_location("src/lib.rs - add (line 2)").unwrap();
        assert_eq!(path, PathBuf::from("src/lib.rs"));
        assert_eq!(line, 2);
        assert!(parse_doctest_location("weird name").is_none());
    }
}
