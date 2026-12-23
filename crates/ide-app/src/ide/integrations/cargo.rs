use super::*;

use ide_cargo::{
    CargoExit, CargoOperation, CargoRequest, TargetKind, TargetRef, TestOutcome, TestRunEvent,
    TestRunRequest, TestScope, TestStreamEvent,
};

const MANIFEST_WATCH_INTERVAL_MS: u64 = 1_500;

enum AppTestEvent {
    Inner(TestRunEvent),
    Forced(TestId),
}

struct TestJob {
    forced: Option<TestId>,
    request: TestRunRequest,
}

fn manifest_stamps(
    project: &ide_cargo::CargoProject,
) -> Vec<(PathBuf, Option<std::time::SystemTime>)> {
    let mut manifests = vec![project.workspace_root.join("Cargo.toml")];
    manifests.extend(
        project
            .packages
            .iter()
            .map(|package| package.manifest_path.clone()),
    );
    manifests.sort();
    manifests.dedup();
    manifests
        .into_iter()
        .map(|path| {
            let modified = config_file_mtime(&path);
            (path, modified)
        })
        .collect()
}

/// Splits the program arguments text into independent argv entries. Quotes
/// group words; no shell expansion or command substitution is performed.
pub(crate) fn split_program_arguments(input: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for character in input.chars() {
        match quote {
            Some(active) if character == active => {
                quote = None;
            }
            Some(_) => current.push(character),
            None if character == '"' || character == '\'' => {
                quote = Some(character);
                started = true;
            }
            None if character.is_whitespace() => {
                if started {
                    arguments.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => {
                current.push(character);
                started = true;
            }
        }
    }
    if started {
        arguments.push(current);
    }
    arguments
}

impl RustIde {
    pub(crate) fn reload_cargo_center(&mut self, cx: &mut Context<Self>) {
        let root = self.workspace.root.clone();
        if let Some(cancel) = self.cargo_center.cancel.take() {
            let _ = cancel.send(true);
        }
        if let Some(cancel) = self.tests.cancel.take() {
            let _ = cancel.send(true);
        }
        self.cargo_center.operation = None;
        self.tests.run_id = self.tests.run_id.wrapping_add(1);
        self.tests.reset();
        self.cargo_center.project_generation = self.cargo_center.project_generation.wrapping_add(1);
        let generation = self.cargo_center.project_generation;
        self.cargo_center.clear_project();
        let task = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let result = run_tokio_runtime(ide_cargo::load_metadata(&root))
                .and_then(|result| result.map_err(|error| error.to_string()));
            (result, started.elapsed().as_millis(), root)
        });
        cx.spawn(async move |this, cx| {
            let (result, elapsed, root) = task.await;
            this.update(cx, |ide, cx| {
                if ide.workspace.root != root || ide.cargo_center.project_generation != generation {
                    return;
                }
                match result {
                    Ok(project) => {
                        ide.cargo_center.metadata_ms = Some(elapsed);
                        ide.cargo_center.manifest_stamps = manifest_stamps(&project);
                        ide.cargo_center.metadata_status = MetadataStatus::Ready;
                        ide.cargo_center.metadata_error = None;
                        ide.cargo_center.project = Some(project);
                        let tests_open =
                            ide.ui.panel_open && ide.ui.panel_tab == PanelTab::TestExplorer;
                        if ide.tests.discovery.status == TestDiscoveryStatus::Loading
                            || (tests_open
                                && ide.tests.discovery.status == TestDiscoveryStatus::Idle)
                        {
                            ide.start_test_discovery(cx);
                        }
                        ide.on_inspector_project_changed(cx);
                    }
                    Err(error) => {
                        ide.cargo_center.metadata_status = MetadataStatus::Failed;
                        ide.cargo_center.metadata_error = Some(error.clone());
                        ide.ui.status =
                            format!("{}: {error}", ide.preferences.i18n.t("cargo_center.failed"));
                        ide.on_inspector_metadata_failed(&error, cx);
                        if ide.tests.discovery.status == TestDiscoveryStatus::Loading {
                            ide.tests.discovery.status = TestDiscoveryStatus::Failed;
                            ide.tests.discovery.error = Some(error);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn watch_cargo_manifests(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(MANIFEST_WATCH_INTERVAL_MS))
                    .await;
                let alive = this
                    .update(cx, |ide, cx| {
                        let stamps = ide.cargo_center.manifest_stamps.clone();
                        if stamps.is_empty()
                            || ide.cargo_center.operation_running()
                            || ide.tests.run_running()
                        {
                            return;
                        }
                        if stamps
                            .iter()
                            .any(|(path, modified)| config_file_mtime(path) != *modified)
                        {
                            ide.reload_cargo_center(cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn refresh_cargo_center(&mut self, cx: &mut Context<Self>) {
        if self.cargo_center.operation_running() || self.tests.run_running() {
            self.ui.status = self.preferences.i18n.t("cargo_center.busy").to_owned();
            cx.notify();
            return;
        }
        self.reload_cargo_center(cx);
    }

    pub(crate) fn select_cargo_package(&mut self, package: Option<String>, cx: &mut Context<Self>) {
        self.cargo_center.selected_package = package;
        self.cargo_center.selected_target = None;
        self.ui.panel_input = None;
        cx.notify();
    }

    pub(crate) fn select_cargo_target(
        &mut self,
        package: String,
        target: TargetRef,
        cx: &mut Context<Self>,
    ) {
        self.cargo_center.selected_package = Some(package);
        self.cargo_center.selected_target = Some(target);
        self.ui.panel_input = None;
        cx.notify();
    }

    pub(crate) fn toggle_cargo_release(&mut self, cx: &mut Context<Self>) {
        self.cargo_center.release = !self.cargo_center.release;
        cx.notify();
    }

    fn current_cargo_request(
        &self,
        operation: CargoOperation,
        force_release: bool,
    ) -> CargoRequest {
        let mut package = self.cargo_center.selected_package.clone();
        let mut target = self.cargo_center.selected_target.clone();
        if let Some(project) = &self.cargo_center.project {
            match package.as_deref().and_then(|name| project.package(name)) {
                Some(selected_package) => {
                    if target
                        .as_ref()
                        .is_some_and(|target| selected_package.target(target).is_none())
                    {
                        target = None;
                    }
                }
                None => {
                    package = None;
                    target = None;
                }
            }
        }
        let release =
            force_release || self.cargo_center.release || operation == CargoOperation::BuildRelease;
        let program_args = if operation == CargoOperation::Run {
            split_program_arguments(&self.cargo_center.program_args)
        } else {
            Vec::new()
        };
        CargoRequest {
            operation,
            package,
            target,
            release,
            program_args,
        }
    }

    pub(crate) fn run_cargo(&mut self, action: CargoAction, cx: &mut Context<Self>) {
        let operation = match action {
            CargoAction::Run => CargoOperation::Run,
            CargoAction::Test => CargoOperation::Test,
            CargoAction::Check => CargoOperation::Check,
            CargoAction::Clippy => CargoOperation::Clippy,
            CargoAction::Fmt => CargoOperation::Fmt,
        };
        let mut request = self.current_cargo_request(operation, false);
        if matches!(action, CargoAction::Run | CargoAction::Test) && request.target.is_none() {
            let bin_name = self
                .active_document()
                .and_then(|document| selected_bin(&self.workspace.root, &document.path));
            if let Some(bin_name) = bin_name {
                let resolved = self.cargo_center.project.as_ref().and_then(|project| {
                    project.packages.iter().find_map(|package| {
                        package
                            .targets
                            .iter()
                            .find(|target| {
                                target.kind == TargetKind::Bin && target.name == bin_name
                            })
                            .map(|target| (package.name.clone(), target.reference()))
                    })
                });
                match resolved {
                    Some((package, target)) => {
                        request.package = Some(package);
                        request.target = Some(target);
                    }
                    None => {
                        request.target = Some(TargetRef {
                            name: bin_name,
                            kind: TargetKind::Bin,
                        });
                    }
                }
            }
        }
        self.start_cargo_request(request, false, cx);
    }

    pub(crate) fn start_cargo_operation(
        &mut self,
        operation: CargoOperation,
        cx: &mut Context<Self>,
    ) {
        let force_release = operation == CargoOperation::BuildRelease;
        let request = self.current_cargo_request(operation, force_release);
        self.start_cargo_request(request, true, cx);
    }

    pub(crate) fn start_cargo_request(
        &mut self,
        request: CargoRequest,
        from_center: bool,
        cx: &mut Context<Self>,
    ) {
        if self.cargo_center.operation_running() || self.tests.run_running() {
            self.ui.status = self.preferences.i18n.t("cargo_center.busy").to_owned();
            cx.notify();
            return;
        }
        let arguments = match ide_cargo::cargo_arguments(&request) {
            Ok(arguments) => arguments,
            Err(error) => {
                self.ui.status = format!(
                    "{}: {error}",
                    self.preferences.i18n.t("cargo_center.invalid")
                );
                cx.notify();
                return;
            }
        };
        if self.preferences.save_all_on_build {
            self.save_all_documents(cx);
        }
        self.ui.panel_open = true;
        self.ui.panel_input = None;
        if from_center {
            self.ui.panel_tab = PanelTab::CargoCenter;
        } else if request.operation == CargoOperation::Check {
            self.ui.panel_tab = PanelTab::Problems;
        } else {
            self.ui.panel_tab = PanelTab::Output;
        }
        self.build.cargo_output.clear();
        self.build.problems.clear();
        let workspace = self
            .cargo_center
            .project
            .as_ref()
            .map(|project| project.workspace_root.clone())
            .unwrap_or_else(|| self.workspace.root.clone());
        let command_line = ide_cargo::display_command_line(&arguments);
        self.cargo_center.operation_id = self.cargo_center.operation_id.wrapping_add(1);
        let id = self.cargo_center.operation_id;
        self.cargo_center.operation = Some(CargoOperationView {
            id,
            command_line,
            started: std::time::Instant::now(),
            finished: None,
            status: OperationStatus::Running,
            exit_code: None,
            cancelling: false,
            output: std::collections::VecDeque::new(),
            diagnostics: Vec::new(),
        });
        let (cancel_sender, cancel_receiver) = tokio::sync::watch::channel(false);
        self.cargo_center.cancel = Some(cancel_sender);
        self.ui.status = format!(
            "{}: cargo {}",
            self.preferences.i18n.t("cargo_center.running"),
            request.operation.subcommand()
        );
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<CargoEvent>();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(ide_cargo::run_request(
                &request,
                &workspace,
                cancel_receiver,
                move |event| {
                    let _ = sender.send(event);
                },
            ))
            .and_then(|result| result.map_err(|error| error.to_string()))
        });
        cx.spawn(async move |this, cx| {
            tokio::pin!(task);
            let result = loop {
                tokio::select! {
                    result = &mut task => break result,
                    event = receiver.recv() => if let Some(event) = event {
                        this.update(cx, |ide, cx| {
                            ide.apply_cargo_event(id, event);
                            cx.notify();
                        }).ok();
                    }
                }
            };
            this.update(cx, |ide, cx| {
                while let Ok(event) = receiver.try_recv() {
                    ide.apply_cargo_event(id, event);
                }
                ide.finish_cargo_operation(id, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn apply_cargo_event(&mut self, id: u64, event: CargoEvent) {
        match event {
            CargoEvent::Stdout(line) | CargoEvent::Stderr(line) => {
                self.build.cargo_output.push(line.clone());
                if self.build.cargo_output.len() > 3_000 {
                    self.build.cargo_output.drain(..1_000);
                }
                if let Some(operation) = self
                    .cargo_center
                    .operation
                    .as_mut()
                    .filter(|operation| operation.id == id)
                {
                    operation.push_output(line);
                }
            }
            CargoEvent::Diagnostic(diagnostic) => {
                self.build.problems.push(diagnostic.clone());
                if let Some(operation) = self
                    .cargo_center
                    .operation
                    .as_mut()
                    .filter(|operation| operation.id == id)
                {
                    operation.diagnostics.push(diagnostic);
                }
            }
        }
    }

    fn finish_cargo_operation(
        &mut self,
        id: u64,
        result: Result<CargoExit, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(operation) = self
            .cargo_center
            .operation
            .as_mut()
            .filter(|operation| operation.id == id)
        else {
            return;
        };
        operation.finished = Some(std::time::Instant::now());
        operation.cancelling = false;
        match result {
            Ok(CargoExit::Cancelled) => {
                operation.status = OperationStatus::Cancelled;
            }
            Ok(CargoExit::Exited { code, success }) => {
                operation.status = if success {
                    OperationStatus::Succeeded
                } else {
                    OperationStatus::Failed
                };
                operation.exit_code = code;
            }
            Err(error) => {
                operation.status = OperationStatus::Failed;
                operation.push_output(format!("error: {error}"));
            }
        }
        let status = operation.status;
        let exit_code = operation.exit_code;
        let elapsed = operation.elapsed_secs();
        let label = self.preferences.i18n.t(status.label_key()).to_owned();
        self.cargo_center.cancel = None;
        self.ui.status = match status {
            OperationStatus::Failed => match exit_code {
                Some(code) => format!("{label} (exit {code}, {elapsed:.1}s)"),
                None => format!("{label} ({elapsed:.1}s)"),
            },
            _ => format!("{label} ({elapsed:.1}s)"),
        };
        let _ = cx;
    }

    pub(crate) fn cancel_cargo_operation(&mut self, cx: &mut Context<Self>) {
        let mut signalled = false;
        if let Some(cancel) = self.cargo_center.cancel.take() {
            let _ = cancel.send(true);
            signalled = true;
            if let Some(operation) = self.cargo_center.operation.as_mut()
                && operation.status.is_running()
            {
                operation.cancelling = true;
            }
        }
        if let Some(cancel) = self.tests.cancel.take() {
            let _ = cancel.send(true);
            signalled = true;
        }
        if signalled {
            self.ui.status = self
                .preferences
                .i18n
                .t("cargo_center.cancelling")
                .to_owned();
        }
        cx.notify();
    }

    pub(crate) fn open_test_explorer(&mut self, force: bool, cx: &mut Context<Self>) {
        self.ui.panel_open = true;
        self.ui.panel_tab = PanelTab::TestExplorer;
        self.ui.panel_input = None;
        if self.cargo_center.operation_running() || self.tests.run_running() {
            self.ui.status = self.preferences.i18n.t("tests.busy").to_owned();
            cx.notify();
            return;
        }
        match self.cargo_center.metadata_status {
            MetadataStatus::Ready if self.cargo_center.project.is_some() => {
                if force || self.tests.discovery.status != TestDiscoveryStatus::Ready {
                    self.start_test_discovery(cx);
                }
            }
            MetadataStatus::Failed => {
                if force {
                    self.reload_cargo_center(cx);
                    self.tests.discovery.status = TestDiscoveryStatus::Loading;
                    self.tests.discovery.error = None;
                    self.tests.discovery.tests.clear();
                } else if self.tests.discovery.status == TestDiscoveryStatus::Idle {
                    self.tests.discovery.status = TestDiscoveryStatus::Failed;
                    self.tests.discovery.error = self.cargo_center.metadata_error.clone();
                }
            }
            MetadataStatus::Loading | MetadataStatus::Ready => {
                if force || self.tests.discovery.status == TestDiscoveryStatus::Idle {
                    self.tests.discovery.status = TestDiscoveryStatus::Loading;
                    self.tests.discovery.error = None;
                    self.tests.discovery.tests.clear();
                    self.tests.discovery.selected = None;
                    self.tests.last_failed.clear();
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn start_test_discovery(&mut self, cx: &mut Context<Self>) {
        if self.cargo_center.operation_running() || self.tests.run_running() {
            self.ui.status = self.preferences.i18n.t("tests.busy").to_owned();
            cx.notify();
            return;
        }
        let Some(project) = self.cargo_center.project.clone() else {
            self.tests.discovery.status = TestDiscoveryStatus::Loading;
            cx.notify();
            return;
        };
        self.tests.discovery.generation = self.tests.discovery.generation.wrapping_add(1);
        let generation = self.tests.discovery.generation;
        self.tests.discovery.status = TestDiscoveryStatus::Loading;
        self.tests.discovery.error = None;
        self.tests.discovery.tests.clear();
        self.tests.discovery.selected = None;
        self.tests.discovery.elapsed_ms = None;
        self.tests.last_failed.clear();
        self.tests.run = None;
        self.tests.run_scope.clear();
        self.tests.forced_test = None;
        self.tests.target_hint = None;
        self.tests.run_id = self.tests.run_id.wrapping_add(1);
        let root = self.workspace.root.clone();
        self.ui.status = self.preferences.i18n.t("tests.loading").to_owned();
        let task = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let result = run_tokio_runtime(ide_cargo::discover_tests(&project, None))
                .and_then(|result| result.map_err(|error| error.to_string()));
            (result, started.elapsed().as_millis())
        });
        cx.spawn(async move |this, cx| {
            let (result, elapsed) = task.await;
            this.update(cx, |ide, cx| {
                if ide.workspace.root != root || ide.tests.discovery.generation != generation {
                    return;
                }
                match result {
                    Ok(tests) => {
                        ide.tests.discovery.tests = tests
                            .iter()
                            .map(|test| TestCaseState {
                                id: TestId::from_discovered(test),
                                location: test.location.clone(),
                                status: TestStatus::NotRun,
                                output: String::new(),
                            })
                            .collect();
                        ide.tests.discovery.status = TestDiscoveryStatus::Ready;
                        ide.tests.discovery.error = None;
                        ide.tests.discovery.elapsed_ms = Some(elapsed);
                        ide.ui.status = format!(
                            "{}: {} ({} ms)",
                            ide.preferences.i18n.t("tests.discovered"),
                            ide.tests.discovery.tests.len(),
                            elapsed
                        );
                        if ide.tests.pending_run_all {
                            ide.tests.pending_run_all = false;
                            ide.run_all_tests(cx);
                        }
                    }
                    Err(error) => {
                        ide.tests.discovery.status = TestDiscoveryStatus::Failed;
                        ide.tests.discovery.error = Some(error.clone());
                        ide.ui.status =
                            format!("{}: {error}", ide.preferences.i18n.t("tests.failed"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn run_all_tests(&mut self, cx: &mut Context<Self>) {
        self.run_test_scope(TestScope::Workspace, cx);
    }

    pub(crate) fn run_test_package(&mut self, package: String, cx: &mut Context<Self>) {
        self.run_test_scope(TestScope::Package(package), cx);
    }

    pub(crate) fn run_test_target(
        &mut self,
        package: String,
        target: TargetRef,
        cx: &mut Context<Self>,
    ) {
        self.run_test_scope(TestScope::Target { package, target }, cx);
    }

    pub(crate) fn run_test_by_id(&mut self, id: TestId, cx: &mut Context<Self>) {
        let scope = TestScope::Test {
            package: id.package.clone(),
            target: id.target.clone(),
            name: id.name.clone(),
            is_doctest: id.is_doctest,
        };
        self.run_test_scope(scope, cx);
    }

    fn test_scope_label(&self, scope: &TestScope) -> String {
        let i18n = &self.preferences.i18n;
        match scope {
            TestScope::Workspace => i18n.t("tests.label.workspace").to_owned(),
            TestScope::Package(package) => format!("{}: {package}", i18n.t("tests.label.package")),
            TestScope::Target { package, target } => format!(
                "{}: {} ({package})",
                i18n.t("tests.label.target"),
                target.name
            ),
            TestScope::Test { name, .. } => format!("{}: {name}", i18n.t("tests.label.test")),
        }
    }

    fn scope_matches(scope: &TestScope, id: &TestId) -> bool {
        match scope {
            TestScope::Workspace => true,
            TestScope::Package(package) => &id.package == package,
            TestScope::Target { package, target } => &id.package == package && &id.target == target,
            TestScope::Test {
                package,
                target,
                name,
                is_doctest,
            } => {
                &id.package == package
                    && &id.target == target
                    && &id.name == name
                    && id.is_doctest == *is_doctest
            }
        }
    }

    pub(crate) fn run_test_scope(&mut self, scope: TestScope, cx: &mut Context<Self>) {
        if self.cargo_center.operation_running() || self.tests.run_running() {
            self.ui.status = self.preferences.i18n.t("tests.busy").to_owned();
            cx.notify();
            return;
        }
        if self.tests.discovery.status != TestDiscoveryStatus::Ready {
            self.ui.status = self.preferences.i18n.t("tests.not_ready").to_owned();
            cx.notify();
            return;
        }
        let forced = match &scope {
            TestScope::Test {
                package,
                target,
                name,
                is_doctest,
            } => Some(TestId {
                package: package.clone(),
                target: target.clone(),
                name: name.clone(),
                is_doctest: *is_doctest,
            }),
            _ => None,
        };
        let label = self.test_scope_label(&scope);
        let jobs = vec![TestJob {
            forced,
            request: TestRunRequest { scope },
        }];
        self.start_test_jobs(jobs, label, cx);
    }

    pub(crate) fn rerun_failed_tests(&mut self, cx: &mut Context<Self>) {
        if self.cargo_center.operation_running() || self.tests.run_running() {
            self.ui.status = self.preferences.i18n.t("tests.busy").to_owned();
            cx.notify();
            return;
        }
        if self.tests.discovery.status != TestDiscoveryStatus::Ready {
            self.ui.status = self.preferences.i18n.t("tests.not_ready").to_owned();
            cx.notify();
            return;
        }
        let failed = self.tests.last_failed.clone();
        if failed.is_empty() {
            self.ui.status = self.preferences.i18n.t("tests.no_failed").to_owned();
            cx.notify();
            return;
        }
        let label = format!(
            "{} ({})",
            self.preferences.i18n.t("tests.rerun_failed"),
            failed.len()
        );
        let jobs = failed
            .into_iter()
            .map(|id| TestJob {
                forced: Some(id.clone()),
                request: TestRunRequest {
                    scope: TestScope::Test {
                        package: id.package.clone(),
                        target: id.target.clone(),
                        name: id.name.clone(),
                        is_doctest: id.is_doctest,
                    },
                },
            })
            .collect();
        self.start_test_jobs(jobs, label, cx);
    }

    fn start_test_jobs(&mut self, jobs: Vec<TestJob>, label: String, cx: &mut Context<Self>) {
        if self.preferences.save_all_on_build {
            self.save_all_documents(cx);
        }
        let mut scope_ids = std::collections::HashSet::new();
        for job in &jobs {
            if let Some(forced) = &job.forced {
                scope_ids.insert(forced.clone());
            } else {
                for test in &self.tests.discovery.tests {
                    if Self::scope_matches(&job.request.scope, &test.id) {
                        scope_ids.insert(test.id.clone());
                    }
                }
            }
        }
        for test in &mut self.tests.discovery.tests {
            test.status = if scope_ids.contains(&test.id) {
                TestStatus::Running
            } else {
                TestStatus::NotRun
            };
            test.output.clear();
        }
        self.tests.run_id = self.tests.run_id.wrapping_add(1);
        let run_id = self.tests.run_id;
        self.tests.run_scope = scope_ids;
        self.tests.forced_test = None;
        self.tests.target_hint = None;
        self.tests.last_failed.clear();
        self.tests.run = Some(TestRunState {
            run_id,
            label: label.clone(),
            running: true,
            status: OperationStatus::Running,
            started: std::time::Instant::now(),
            finished: None,
            summary: TestRunSummary::default(),
            output: std::collections::VecDeque::new(),
            error: None,
            cancelled: false,
        });
        let (cancel_sender, cancel_receiver) = tokio::sync::watch::channel(false);
        self.tests.cancel = Some(cancel_sender);
        self.ui.panel_open = true;
        self.ui.panel_tab = PanelTab::TestExplorer;
        self.ui.panel_input = None;
        self.ui.status = format!("{}: {label}", self.preferences.i18n.t("tests.running"));
        let workspace = self
            .cargo_center
            .project
            .as_ref()
            .map(|project| project.workspace_root.clone())
            .unwrap_or_else(|| self.workspace.root.clone());
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<AppTestEvent>();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                let mut overall = Ok(CargoExit::Exited {
                    code: Some(0),
                    success: true,
                });
                for job in jobs {
                    if let Some(forced) = job.forced {
                        let _ = sender.send(AppTestEvent::Forced(forced));
                    }
                    let event_sender = sender.clone();
                    let result = ide_cargo::run_test_request(
                        &job.request,
                        &workspace,
                        cancel_receiver.clone(),
                        move |event| {
                            let _ = event_sender.send(AppTestEvent::Inner(event));
                        },
                    )
                    .await;
                    match result {
                        Ok(CargoExit::Cancelled) => {
                            overall = Ok(CargoExit::Cancelled);
                            break;
                        }
                        Ok(exit) => {
                            if !exit.is_success() {
                                overall = Ok(exit);
                            }
                        }
                        Err(error) => {
                            overall = Err(error.to_string());
                            break;
                        }
                    }
                }
                overall
            })
            .and_then(|result| result)
        });
        cx.spawn(async move |this, cx| {
            tokio::pin!(task);
            let result = loop {
                tokio::select! {
                    result = &mut task => break result,
                    event = receiver.recv() => if let Some(event) = event {
                        this.update(cx, |ide, cx| {
                            ide.apply_test_event(run_id, event);
                            cx.notify();
                        }).ok();
                    }
                }
            };
            this.update(cx, |ide, cx| {
                while let Ok(event) = receiver.try_recv() {
                    ide.apply_test_event(run_id, event);
                }
                ide.finish_test_run(run_id, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn resolve_test_for_event(&self, name: &str) -> Option<TestId> {
        if let Some(forced) = &self.tests.forced_test {
            return Some(forced.clone());
        }
        let mut candidates = self
            .tests
            .discovery
            .tests
            .iter()
            .filter(|test| self.tests.run_scope.contains(&test.id) && test.id.name == name);
        if let Some((target_name, is_doctest)) = &self.tests.target_hint {
            let matched = self.tests.discovery.tests.iter().find(|test| {
                self.tests.run_scope.contains(&test.id)
                    && test.id.name == name
                    && &test.id.target.name == target_name
                    && test.id.is_doctest == *is_doctest
            });
            if let Some(test) = matched {
                return Some(test.id.clone());
            }
        }
        candidates.next().map(|test| test.id.clone())
    }

    fn apply_test_event(&mut self, run_id: u64, event: AppTestEvent) {
        if self
            .tests
            .run
            .as_ref()
            .is_none_or(|run| run.run_id != run_id)
        {
            return;
        }
        match event {
            AppTestEvent::Forced(id) => {
                self.tests.forced_test = Some(id);
            }
            AppTestEvent::Inner(TestRunEvent::Cargo(event)) => {
                let line_for_run = match &event {
                    CargoEvent::Stdout(line) | CargoEvent::Stderr(line) => Some(line.clone()),
                    CargoEvent::Diagnostic(diagnostic) => {
                        self.build.problems.push(diagnostic.clone());
                        let location = format!(
                            "{}:{}:{}",
                            diagnostic.file.as_deref().unwrap_or("cargo"),
                            diagnostic.line.unwrap_or(0),
                            diagnostic.column.unwrap_or(0)
                        );
                        Some(format!("{location}: {}", diagnostic.message))
                    }
                };
                if let Some(line) = line_for_run {
                    self.build.cargo_output.push(line.clone());
                    if self.build.cargo_output.len() > 3_000 {
                        self.build.cargo_output.drain(..1_000);
                    }
                    if let Some(run) = self.tests.run.as_mut().filter(|run| run.run_id == run_id) {
                        run.push_output(line);
                    }
                }
            }
            AppTestEvent::Inner(TestRunEvent::Stream(event)) => match event {
                TestStreamEvent::TargetStarted {
                    target_name,
                    is_doctest,
                } => {
                    if self.tests.forced_test.is_none() {
                        self.tests.target_hint = Some((target_name, is_doctest));
                    }
                }
                TestStreamEvent::Status { name, outcome } => {
                    let status = match outcome {
                        TestOutcome::Passed => TestStatus::Passed,
                        TestOutcome::Failed => TestStatus::Failed,
                        TestOutcome::Ignored => TestStatus::Ignored,
                    };
                    if let Some(id) = self.resolve_test_for_event(&name)
                        && let Some(test) = self
                            .tests
                            .discovery
                            .tests
                            .iter_mut()
                            .find(|test| test.id == id)
                    {
                        test.status = status;
                    }
                }
                TestStreamEvent::FailureOutput { name, output } => {
                    if let Some(id) = self.resolve_test_for_event(&name)
                        && let Some(test) = self
                            .tests
                            .discovery
                            .tests
                            .iter_mut()
                            .find(|test| test.id == id)
                    {
                        test.output = output;
                    }
                }
                TestStreamEvent::Summary(summary) => {
                    if let Some(run) = self.tests.run.as_mut().filter(|run| run.run_id == run_id) {
                        run.summary.add(&summary);
                    }
                }
            },
        }
    }

    fn finish_test_run(
        &mut self,
        run_id: u64,
        result: Result<CargoExit, String>,
        cx: &mut Context<Self>,
    ) {
        if self
            .tests
            .run
            .as_ref()
            .is_none_or(|run| run.run_id != run_id)
        {
            return;
        }
        self.tests.cancel = None;
        self.tests.forced_test = None;
        self.tests.target_hint = None;
        let mut failed_ids = Vec::new();
        let scope = self.tests.run_scope.clone();
        for test in &mut self.tests.discovery.tests {
            if test.status == TestStatus::Running {
                test.status = TestStatus::NotRun;
            }
            if test.status == TestStatus::Failed && scope.contains(&test.id) {
                failed_ids.push(test.id.clone());
            }
        }
        self.tests.last_failed = failed_ids;
        let mut status_message = String::new();
        if let Some(run) = self.tests.run.as_mut() {
            run.running = false;
            run.finished = Some(std::time::Instant::now());
            match result {
                Ok(CargoExit::Cancelled) => {
                    run.cancelled = true;
                    run.status = OperationStatus::Cancelled;
                    status_message = format!(
                        "{}: {} ({:.1}s)",
                        run.label,
                        self.preferences.i18n.t("tests.run_cancelled"),
                        run.elapsed_secs()
                    );
                }
                Ok(CargoExit::Exited { code, success }) => {
                    let passed = success && run.summary.failed == 0;
                    run.status = if passed {
                        OperationStatus::Succeeded
                    } else {
                        OperationStatus::Failed
                    };
                    if run.status == OperationStatus::Failed {
                        run.error = code.map(|code| format!("cargo test failed (exit {code})"));
                    }
                    let key = if passed {
                        "tests.run_succeeded"
                    } else {
                        "tests.run_failed"
                    };
                    status_message = format!(
                        "{}: {} ({:.1}s)",
                        run.label,
                        self.preferences.i18n.t(key),
                        run.elapsed_secs()
                    );
                }
                Err(error) => {
                    run.status = OperationStatus::Failed;
                    run.error = Some(error.clone());
                    run.push_output(format!("error: {error}"));
                    status_message = format!(
                        "{}: {} ({error})",
                        run.label,
                        self.preferences.i18n.t("tests.run_failed")
                    );
                }
            }
        }
        if !status_message.is_empty() {
            self.ui.status = status_message;
        }
        let _ = cx;
    }
}

impl RustIde {
    pub(crate) fn load_dependency_status(
        &mut self,
        path: &Path,
        manifest: &str,
        cx: &mut Context<Self>,
    ) {
        let path = path.to_path_buf();
        let directories = self.build.toolchain.clone();
        let source = manifest.to_owned();
        let lookup_source = source.clone();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(ide_toolchain::dependency_versions(
                &directories,
                &lookup_source,
            ))?
            .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ide, cx| {
                match result {
                    Ok(versions) => {
                        ide.build.dependencies = versions
                            .into_iter()
                            .filter_map(|(name, required, latest)| {
                                let line = source.lines().enumerate().find_map(
                                    |(line, source_line)| {
                                        source_line.split_once('=').and_then(|(dependency, _)| {
                                            (dependency.trim().trim_matches('"') == name)
                                                .then_some(line)
                                        })
                                    },
                                )?;
                                Some(DependencyStatus {
                                    path: path.clone(),
                                    line,
                                    name,
                                    required,
                                    latest,
                                })
                            })
                            .collect();
                    }
                    Err(error) => ide.ui.status = format!("Dependency lookup failed: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

pub(crate) fn dependency_is_current(required: &str, latest: &str) -> bool {
    let Ok(requirement) = semver::VersionReq::parse(required) else {
        return true;
    };
    let Ok(version) = semver::Version::parse(latest) else {
        return true;
    };
    requirement.matches(&version)
}
