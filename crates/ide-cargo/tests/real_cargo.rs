use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ide_cargo::{
    CargoExit, CargoProject, DependencyKind, DiscoveredTest, TargetKind, TestOutcome, TestRunEvent,
    TestRunRequest, TestScope, TestStreamEvent, TestSummary, discover_tests, load_dependency_graph,
    load_metadata, run_test_request,
};
use tokio::sync::watch;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("rstx-f2-{label}-{}-{nonce}", std::process::id()))
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create fixture directory");
    }
    std::fs::write(path, content).expect("write fixture file");
}

fn create_workspace_fixture() -> PathBuf {
    let root = unique_temp_dir("workspace");
    write(
        &root.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"package-a\", \"package-b\"]\n",
    );
    write(
        &root.join("package-a/Cargo.toml"),
        "[package]\nname = \"package-a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root.join("package-a/src/lib.rs"),
        r#"/// Adds two numbers.
///
/// ```
/// assert_eq!(package_a::add(2, 3), 5);
/// ```
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_numbers() {
        assert_eq!(add(2, 2), 4);
    }

    #[test]
    fn fails_on_purpose() {
        assert_eq!(add(2, 2), 5);
    }

    #[test]
    #[ignore = "intentional ignored test"]
    fn ignored_test() {}
}
"#,
    );
    write(
        &root.join("package-a/tests/api.rs"),
        r#"#[test]
fn creates_user() {
    assert_eq!(package_a::add(1, 1), 2);
}
"#,
    );
    write(
        &root.join("package-b/Cargo.toml"),
        "[package]\nname = \"package-b\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root.join("package-b/src/main.rs"),
        r#"fn main() {
    println!("cli");
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_arguments() {
        assert_eq!(1 + 1, 2);
    }
}
"#,
    );
    root
}

struct RunCapture {
    exit: CargoExit,
    stream: Vec<TestStreamEvent>,
    output: Vec<String>,
}

async fn run_tests(workspace: &Path, scope: TestScope) -> RunCapture {
    let (sender, receiver) = watch::channel(false);
    drop(sender);
    let stream = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::new(Mutex::new(Vec::new()));
    let stream_sink = Arc::clone(&stream);
    let output_sink = Arc::clone(&output);
    let request = TestRunRequest { scope };
    let exit = run_test_request(&request, workspace, receiver, move |event| match event {
        TestRunEvent::Stream(event) => stream_sink.lock().unwrap().push(event),
        TestRunEvent::Cargo(ide_cargo::CargoEvent::Stdout(line))
        | TestRunEvent::Cargo(ide_cargo::CargoEvent::Stderr(line)) => {
            output_sink.lock().unwrap().push(line);
        }
        TestRunEvent::Cargo(ide_cargo::CargoEvent::Diagnostic(_)) => {}
    })
    .await
    .expect("test run should start");
    RunCapture {
        exit,
        stream: stream.lock().unwrap().clone(),
        output: output.lock().unwrap().clone(),
    }
}

fn statuses(events: &[TestStreamEvent]) -> Vec<(String, TestOutcome)> {
    events
        .iter()
        .filter_map(|event| match event {
            TestStreamEvent::Status { name, outcome } => Some((name.clone(), *outcome)),
            _ => None,
        })
        .collect()
}

fn summaries(events: &[TestStreamEvent]) -> Vec<&TestSummary> {
    events
        .iter()
        .filter_map(|event| match event {
            TestStreamEvent::Summary(summary) => Some(summary),
            _ => None,
        })
        .collect()
}

fn failure_output<'a>(events: &'a [TestStreamEvent], name: &str) -> Option<&'a str> {
    events.iter().find_map(|event| match event {
        TestStreamEvent::FailureOutput {
            name: output_name,
            output,
        } if output_name == name => Some(output.as_str()),
        _ => None,
    })
}

fn find_test<'a>(
    tests: &'a [DiscoveredTest],
    package: &str,
    target_kind: TargetKind,
    name: &str,
) -> &'a DiscoveredTest {
    tests
        .iter()
        .find(|test| {
            test.package == package
                && test.target.kind == target_kind
                && test.name == name
                && !test.is_doctest
        })
        .unwrap_or_else(|| {
            panic!(
                "missing discovered test {package} {target_kind:?} {name}; got {:?}",
                tests
                    .iter()
                    .map(|test| (&test.package, &test.target, &test.name, test.is_doctest))
                    .collect::<Vec<_>>()
            )
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn real_cargo_center_and_test_explorer_flow() {
    let root = create_workspace_fixture();
    let project: CargoProject = load_metadata(&root).await.expect("metadata loads");
    assert_eq!(project.packages.len(), 2);
    assert!(
        project
            .packages
            .iter()
            .any(|package| package.name == "package-a")
    );
    assert!(
        project
            .packages
            .iter()
            .any(|package| package.name == "package-b")
    );
    let package_a = project.package("package-a").expect("package-a exists");
    assert!(
        package_a
            .targets
            .iter()
            .any(|target| target.kind == TargetKind::Lib)
    );
    assert!(
        package_a
            .targets
            .iter()
            .any(|target| target.kind == TargetKind::Test && target.name == "api")
    );
    let package_b = project.package("package-b").expect("package-b exists");
    assert!(package_b.targets.iter().any(|target| {
        target.kind == TargetKind::Bin && target.src_path.ends_with("src/main.rs")
    }));

    let tests = discover_tests(&project, None)
        .await
        .expect("tests are discovered");
    let adds = find_test(&tests, "package-a", TargetKind::Lib, "tests::adds_numbers");
    assert_eq!(adds.target.name, "package_a");
    assert!(
        adds.location
            .as_ref()
            .is_some_and(|location| location.path.ends_with("package-a/src/lib.rs"))
    );
    let fails = find_test(
        &tests,
        "package-a",
        TargetKind::Lib,
        "tests::fails_on_purpose",
    );
    let ignored = find_test(&tests, "package-a", TargetKind::Lib, "tests::ignored_test");
    let integration = find_test(&tests, "package-a", TargetKind::Test, "creates_user");
    assert_eq!(integration.target.name, "api");
    let cli = find_test(
        &tests,
        "package-b",
        TargetKind::Bin,
        "tests::parses_arguments",
    );
    let doctest = tests
        .iter()
        .find(|test| test.package == "package-a" && test.is_doctest)
        .expect("doctest is discovered");
    assert!(doctest.name.contains("src/lib.rs - add (line "));
    assert!(!doctest.name.ends_with(": test"));
    assert!(
        doctest
            .location
            .as_ref()
            .is_some_and(|location| location.path.ends_with("package-a/src/lib.rs"))
    );

    // Individual passing test: exact match, only that test runs.
    let passing = run_tests(
        &root,
        TestScope::Test {
            package: adds.package.clone(),
            target: adds.target.clone(),
            name: adds.name.clone(),
            is_doctest: false,
        },
    )
    .await;
    assert!(passing.exit.is_success(), "passing test exits 0");
    assert_eq!(
        statuses(&passing.stream),
        vec![(adds.name.clone(), TestOutcome::Passed)]
    );
    let passing_summaries = summaries(&passing.stream);
    assert_eq!(passing_summaries.len(), 1);
    assert_eq!(passing_summaries[0].passed, 1);
    assert_eq!(passing_summaries[0].failed, 0);
    assert!(passing_summaries[0].filtered_out >= 1);

    // Individual failing test: failure output is captured.
    let failing = run_tests(
        &root,
        TestScope::Test {
            package: fails.package.clone(),
            target: fails.target.clone(),
            name: fails.name.clone(),
            is_doctest: false,
        },
    )
    .await;
    assert!(!failing.output.is_empty(), "cargo output is captured");
    assert!(!failing.exit.is_success());
    assert_eq!(
        statuses(&failing.stream),
        vec![(fails.name.clone(), TestOutcome::Failed)]
    );
    let failure_text = failure_output(&failing.stream, &fails.name).expect("failure output");
    assert!(failure_text.contains("panicked at"));
    assert!(failure_text.contains("assertion"));
    assert_eq!(summaries(&failing.stream)[0].failed, 1);

    // Individual doctest.
    let doc_run = run_tests(
        &root,
        TestScope::Test {
            package: doctest.package.clone(),
            target: doctest.target.clone(),
            name: doctest.name.clone(),
            is_doctest: true,
        },
    )
    .await;
    assert!(doc_run.exit.is_success(), "doctest exits 0");
    assert_eq!(
        statuses(&doc_run.stream),
        vec![(doctest.name.clone(), TestOutcome::Passed)]
    );
    assert_eq!(summaries(&doc_run.stream)[0].passed, 1);

    // Target scope: only integration target runs.
    let target_run = run_tests(
        &root,
        TestScope::Target {
            package: integration.package.clone(),
            target: integration.target.clone(),
        },
    )
    .await;
    assert!(target_run.exit.is_success());
    let target_statuses = statuses(&target_run.stream);
    assert_eq!(
        target_statuses,
        vec![("creates_user".to_owned(), TestOutcome::Passed)]
    );

    // Package scope: unit, integration and doctests for package-a, not package-b.
    let package_run = run_tests(&root, TestScope::Package("package-a".to_owned())).await;
    assert!(
        !package_run.exit.is_success(),
        "package-a has a failing test"
    );
    let package_statuses = statuses(&package_run.stream);
    assert!(package_statuses.contains(&(adds.name.clone(), TestOutcome::Passed)));
    assert!(package_statuses.contains(&(fails.name.clone(), TestOutcome::Failed)));
    assert!(package_statuses.contains(&(ignored.name.clone(), TestOutcome::Ignored)));
    assert!(package_statuses.contains(&("creates_user".to_owned(), TestOutcome::Passed)));
    assert!(package_statuses.contains(&(doctest.name.clone(), TestOutcome::Passed)));
    assert!(
        !package_statuses
            .iter()
            .any(|(name, _)| name == "tests::parses_arguments"),
        "package scope must not run other packages"
    );
    let package_summaries = summaries(&package_run.stream);
    assert!(package_summaries.iter().any(|summary| summary.failed == 1));
    assert!(package_summaries.iter().any(|summary| summary.ignored == 1));
    assert!(package_summaries.iter().any(|summary| summary.passed >= 1));
    assert!(
        package_summaries
            .iter()
            .any(|summary| summary.duration_secs.is_some())
    );

    // Workspace scope: includes package-b.
    let workspace_run = run_tests(&root, TestScope::Workspace).await;
    assert!(!workspace_run.exit.is_success());
    let workspace_statuses = statuses(&workspace_run.stream);
    assert!(
        workspace_statuses.contains(&(cli.name.clone(), TestOutcome::Passed)),
        "workspace scope runs package-b tests"
    );
    assert!(workspace_statuses.contains(&(fails.name.clone(), TestOutcome::Failed)));

    // Rerun failed only: failing test alone, no passing tests from the suite.
    let failed_rerun = run_tests(
        &root,
        TestScope::Test {
            package: fails.package.clone(),
            target: fails.target.clone(),
            name: fails.name.clone(),
            is_doctest: false,
        },
    )
    .await;
    let rerun_statuses = statuses(&failed_rerun.stream);
    assert_eq!(
        rerun_statuses,
        vec![(fails.name.clone(), TestOutcome::Failed)]
    );
    let rerun_summary = summaries(&failed_rerun.stream)[0];
    assert_eq!(rerun_summary.passed, 0);
    assert_eq!(rerun_summary.failed, 1);
    assert!(rerun_summary.filtered_out >= 2);

    std::fs::remove_dir_all(root).expect("remove fixture");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_kills_cargo_and_the_running_test_process() {
    let root = unique_temp_dir("cancel");
    write(
        &root.join("Cargo.toml"),
        "[package]\nname = \"slowpkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root.join("src/lib.rs"),
        r#"#[cfg(test)]
mod tests {
    #[test]
    fn slow() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("slow.pid");
        std::fs::write(path, std::process::id().to_string()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
}
"#,
    );
    let project = load_metadata(&root).await.expect("metadata loads");
    let tests = discover_tests(&project, None)
        .await
        .expect("slow test is discovered");
    let slow = find_test(&tests, "slowpkg", TargetKind::Lib, "tests::slow");
    let (sender, receiver) = watch::channel(false);
    let request = TestRunRequest {
        scope: TestScope::Test {
            package: slow.package.clone(),
            target: slow.target.clone(),
            name: slow.name.clone(),
            is_doctest: false,
        },
    };
    let started = Instant::now();
    let run_root = root.clone();
    let run =
        tokio::spawn(async move { run_test_request(&request, &run_root, receiver, |_| {}).await });
    let pid_file = root.join("slow.pid");
    let mut pid = None;
    for _ in 0..600 {
        if let Ok(text) = std::fs::read_to_string(&pid_file)
            && let Ok(value) = text.trim().parse::<u32>()
        {
            pid = Some(value);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid = pid.expect("slow test process wrote its pid");
    sender.send(true).expect("cancel signal is sent");
    let exit = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("cancellation returns quickly")
        .expect("task joins")
        .expect("cargo was launched");
    assert_eq!(exit, CargoExit::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "cancelled run must not wait for the 30 second sleep"
    );
    let mut stopped = false;
    for _ in 0..60 {
        if !Path::new(&format!("/proc/{pid}")).exists() {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        stopped,
        "test process {pid} must be killed after cancellation"
    );
    std::fs::remove_dir_all(root).expect("remove fixture");
}

fn create_inspector_workspace_fixture() -> PathBuf {
    let root = unique_temp_dir("inspector-workspace");
    write(
        &root.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"math\", \"helper\"]\n",
    );
    write(
        &root.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\ndefault = []\nextra = []\n\n[dependencies]\nmath = { path = \"../math\" }\n\n[build-dependencies]\nmath = { path = \"../math\" }\n",
    );
    write(
        &root.join("app/src/main.rs"),
        "fn main() { println!(\"{}\", math::number()); }\n",
    );
    write(
        &root.join("math/Cargo.toml"),
        "[package]\nname = \"math\"\nversion = \"0.2.0\"\nedition = \"2021\"\n\n[features]\ndefault = []\nfancy_enabled = []\n\n[dependencies]\nhelper = { path = \"../helper\", features = [\"fancy\"] }\n\n[dev-dependencies]\nhelper = { path = \"../helper\" }\n",
    );
    write(
        &root.join("math/src/lib.rs"),
        "pub fn number() -> u32 { helper::value() }\n",
    );
    write(
        &root.join("helper/Cargo.toml"),
        "[package]\nname = \"helper\"\nversion = \"0.3.0\"\nedition = \"2021\"\n\n[features]\nfancy = []\n",
    );
    write(
        &root.join("helper/src/lib.rs"),
        "pub fn value() -> u32 { 42 }\n",
    );
    let status = std::process::Command::new("cargo")
        .args(["generate-lockfile"])
        .current_dir(&root)
        .env("CARGO_TERM_COLOR", "never")
        .status()
        .expect("cargo generate-lockfile runs");
    assert!(status.success(), "fixture lockfile generation succeeds");
    root
}

#[tokio::test]
async fn real_workspace_inspector_reads_metadata_and_dependency_graph() {
    let root = create_inspector_workspace_fixture();
    let project = load_metadata(&root).await.expect("metadata loads");
    assert_eq!(project.packages.len(), 3);
    let app = project.package("app").expect("app package");
    assert_eq!(app.version, "0.1.0");
    assert_eq!(app.edition.as_deref(), Some("2024"));
    assert_eq!(app.targets.len(), 1);
    assert_eq!(app.targets[0].kind, TargetKind::Bin);
    assert!(app.features.contains_key("default"));
    let app_math_kinds = app
        .dependencies
        .iter()
        .filter(|dep| dep.name == "math")
        .map(|dep| dep.kind)
        .collect::<Vec<_>>();
    assert!(app_math_kinds.contains(&DependencyKind::Normal));
    assert!(app_math_kinds.contains(&DependencyKind::Build));
    let app_math = app
        .dependencies
        .iter()
        .find(|dep| dep.name == "math" && dep.kind == DependencyKind::Normal)
        .expect("normal math dependency");
    assert!(app_math.is_local());
    assert_eq!(app_math.path.as_deref(), Some(root.join("math").as_path()));

    let math = project.package("math").expect("math package");
    assert_eq!(math.version, "0.2.0");
    let helper_normal = math
        .dependencies
        .iter()
        .find(|dep| dep.name == "helper" && dep.kind == DependencyKind::Normal)
        .expect("normal helper dependency");
    assert_eq!(helper_normal.features, ["fancy"]);
    assert!(
        math.dependencies
            .iter()
            .any(|dep| dep.name == "helper" && dep.kind == DependencyKind::Development)
    );

    let graph = load_dependency_graph(&root, false)
        .await
        .expect("dependency graph loads");
    assert!(graph.workspace_nodes().count() >= 3);
    let app_node = graph.node(&app.id).expect("app graph node");
    let math_node = graph.node(&math.id).expect("math graph node");
    assert_eq!(
        app_node.kinds_for(&math.id),
        [DependencyKind::Normal, DependencyKind::Build]
    );
    let helper_id = math_node
        .dependencies
        .iter()
        .find(|edge| {
            graph
                .node(&edge.package_id)
                .is_some_and(|node| node.name == "helper")
        })
        .map(|edge| edge.package_id.clone())
        .expect("helper resolved node");
    let helper_kinds = math_node.kinds_for(&helper_id);
    assert!(helper_kinds.contains(&DependencyKind::Normal));
    assert!(helper_kinds.contains(&DependencyKind::Development));
    let helper_node = graph.node(&helper_id).expect("helper graph node");
    assert_eq!(helper_node.version, "0.3.0");
    assert!(helper_node.is_local());
    let reachable = graph.reachable_dependencies(&app.id, 8, 100);
    assert!(
        reachable
            .iter()
            .any(|entry| entry.package_id == math.id && entry.depth == 1)
    );
    assert!(
        reachable
            .iter()
            .any(|entry| entry.package_id == helper_id && entry.depth == 2)
    );
    assert!(!reachable.iter().any(|entry| entry.package_id == app.id));

    let offline = load_dependency_graph(&root, true)
        .await
        .expect("offline graph uses local path dependencies");
    assert_eq!(offline.nodes.len(), graph.nodes.len());

    let missing_lock = unique_temp_dir("missing-lock");
    write(
        &missing_lock.join("Cargo.toml"),
        "[package]\nname = \"missing-lock\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&missing_lock.join("src/lib.rs"), "");
    let error = load_dependency_graph(&missing_lock, false)
        .await
        .expect_err("missing lockfile is reported");
    assert!(error.to_string().contains("Cargo.lock"));
    std::fs::remove_dir_all(&root).expect("remove fixture");
    std::fs::remove_dir_all(&missing_lock).expect("remove fixture");
}

#[tokio::test]
async fn metadata_and_discovery_never_rewrite_the_lockfile() {
    let root = create_inspector_workspace_fixture();
    let lock = root.join("Cargo.lock");
    let before = std::fs::read(&lock).expect("fixture lockfile exists");

    let project = load_metadata(&root).await.expect("metadata loads");
    assert_eq!(
        before,
        std::fs::read(&lock).expect("lockfile still exists"),
        "load_metadata must not modify Cargo.lock"
    );

    let _discovered = discover_tests(&project, None)
        .await
        .expect("discovery succeeds with an up-to-date lockfile");
    assert_eq!(
        before,
        std::fs::read(&lock).expect("lockfile still exists"),
        "discover_tests must not modify Cargo.lock"
    );

    // A stale lock must produce a Cargo error instead of being rewritten.
    let manifest = root.join("app/Cargo.toml");
    let mut contents = std::fs::read_to_string(&manifest).expect("app manifest");
    contents.push_str("\n[dev-dependencies]\nhelper = { path = \"../helper\" }\n");
    std::fs::write(&manifest, contents).expect("stale app manifest");
    let stale = discover_tests(&project, None)
        .await
        .expect_err("stale lockfile is reported, not rewritten");
    assert!(
        stale.to_string().contains("--locked") || stale.to_string().contains("lock file"),
        "unexpected error: {stale}"
    );
    assert_eq!(
        before,
        std::fs::read(&lock).expect("lockfile still exists"),
        "discovery must leave a stale Cargo.lock untouched"
    );
    std::fs::remove_dir_all(&root).expect("remove fixture");
}
