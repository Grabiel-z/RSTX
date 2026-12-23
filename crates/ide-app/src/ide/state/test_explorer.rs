use super::*;

use std::{collections::HashSet, time::Instant};

use ide_cargo::{DiscoveredTest, TargetRef, TestLocation, TestSummary};
use tokio::sync::watch;

use crate::ide::state::cargo_center::MAX_OPERATION_OUTPUT_LINES;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct TestId {
    pub(crate) package: String,
    pub(crate) target: TargetRef,
    pub(crate) name: String,
    pub(crate) is_doctest: bool,
}

impl TestId {
    pub(crate) fn from_discovered(test: &DiscoveredTest) -> Self {
        Self {
            package: test.package.clone(),
            target: test.target.clone(),
            name: test.name.clone(),
            is_doctest: test.is_doctest,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TestStatus {
    #[default]
    NotRun,
    Running,
    Passed,
    Failed,
    Ignored,
}

impl TestStatus {
    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            Self::NotRun => "tests.status.not_run",
            Self::Running => "tests.status.running",
            Self::Passed => "tests.status.passed",
            Self::Failed => "tests.status.failed",
            Self::Ignored => "tests.status.ignored",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TestCaseState {
    pub(crate) id: TestId,
    pub(crate) location: Option<TestLocation>,
    pub(crate) status: TestStatus,
    pub(crate) output: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TestDiscoveryStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TestDiscoveryState {
    pub(crate) status: TestDiscoveryStatus,
    pub(crate) error: Option<String>,
    pub(crate) tests: Vec<TestCaseState>,
    pub(crate) generation: u64,
    pub(crate) elapsed_ms: Option<u128>,
    pub(crate) query: String,
    pub(crate) selected: Option<TestId>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TestRunSummary {
    pub(crate) total: usize,
    pub(crate) passed: usize,
    pub(crate) failed: usize,
    pub(crate) ignored: usize,
    pub(crate) duration_secs: f64,
}

impl TestRunSummary {
    pub(crate) fn add(&mut self, summary: &TestSummary) {
        self.total += summary.passed + summary.failed + summary.ignored;
        self.passed += summary.passed;
        self.failed += summary.failed;
        self.ignored += summary.ignored;
        self.duration_secs += summary.duration_secs.unwrap_or(0.0);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TestRunState {
    pub(crate) run_id: u64,
    pub(crate) label: String,
    pub(crate) running: bool,
    pub(crate) status: OperationStatus,
    pub(crate) started: Instant,
    pub(crate) finished: Option<Instant>,
    pub(crate) summary: TestRunSummary,
    pub(crate) output: VecDeque<String>,
    pub(crate) error: Option<String>,
    pub(crate) cancelled: bool,
}

impl TestRunState {
    pub(crate) fn push_output(&mut self, line: String) {
        self.output.push_back(line);
        while self.output.len() > MAX_OPERATION_OUTPUT_LINES {
            self.output.pop_front();
        }
    }

    pub(crate) fn elapsed_secs(&self) -> f64 {
        self.finished
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
            .as_secs_f64()
    }
}

#[derive(Default)]
pub(crate) struct TestExplorerState {
    pub(crate) discovery: TestDiscoveryState,
    pub(crate) run: Option<TestRunState>,
    pub(crate) last_failed: Vec<TestId>,
    pub(crate) cancel: Option<watch::Sender<bool>>,
    pub(crate) collapsed: HashSet<String>,
    pub(crate) run_scope: HashSet<TestId>,
    pub(crate) forced_test: Option<TestId>,
    pub(crate) target_hint: Option<(String, bool)>,
    pub(crate) run_id: u64,
    pub(crate) pending_run_all: bool,
}

impl TestExplorerState {
    pub(crate) fn run_running(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.running)
    }

    pub(crate) fn reset(&mut self) {
        self.discovery = TestDiscoveryState::default();
        self.run = None;
        self.last_failed.clear();
        self.cancel = None;
        self.collapsed.clear();
        self.run_scope.clear();
        self.forced_test = None;
        self.target_hint = None;
        self.pending_run_all = false;
    }
}
