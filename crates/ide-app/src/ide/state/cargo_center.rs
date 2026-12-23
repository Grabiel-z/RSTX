use super::*;

use std::{
    collections::VecDeque,
    time::{Instant, SystemTime},
};

use ide_cargo::{CargoDiagnostic, CargoProject, TargetRef};
use tokio::sync::watch;

pub(crate) const MAX_OPERATION_OUTPUT_LINES: usize = 2_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum MetadataStatus {
    #[default]
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OperationStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl OperationStatus {
    pub(crate) const fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            Self::Running => "cargo_center.running",
            Self::Succeeded => "cargo_center.succeeded",
            Self::Failed => "cargo_center.failed_status",
            Self::Cancelled => "cargo_center.cancelled",
        }
    }
}

pub(crate) struct CargoOperationView {
    pub(crate) id: u64,
    pub(crate) command_line: String,
    pub(crate) started: Instant,
    pub(crate) finished: Option<Instant>,
    pub(crate) status: OperationStatus,
    pub(crate) exit_code: Option<i32>,
    pub(crate) cancelling: bool,
    pub(crate) output: VecDeque<String>,
    pub(crate) diagnostics: Vec<CargoDiagnostic>,
}

impl CargoOperationView {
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

pub(crate) struct CargoCenterState {
    pub(crate) project: Option<CargoProject>,
    pub(crate) metadata_status: MetadataStatus,
    pub(crate) metadata_error: Option<String>,
    pub(crate) metadata_ms: Option<u128>,
    pub(crate) selected_package: Option<String>,
    pub(crate) selected_target: Option<TargetRef>,
    pub(crate) release: bool,
    pub(crate) program_args: String,
    pub(crate) operation: Option<CargoOperationView>,
    pub(crate) cancel: Option<watch::Sender<bool>>,
    pub(crate) operation_id: u64,
    pub(crate) project_generation: u64,
    pub(crate) manifest_stamps: Vec<(PathBuf, Option<SystemTime>)>,
}

impl Default for CargoCenterState {
    fn default() -> Self {
        Self {
            project: None,
            metadata_status: MetadataStatus::Loading,
            metadata_error: None,
            metadata_ms: None,
            selected_package: None,
            selected_target: None,
            release: false,
            program_args: String::new(),
            operation: None,
            cancel: None,
            operation_id: 0,
            project_generation: 0,
            manifest_stamps: Vec::new(),
        }
    }
}

impl CargoCenterState {
    pub(crate) fn operation_running(&self) -> bool {
        self.operation
            .as_ref()
            .is_some_and(|operation| operation.status.is_running())
    }

    pub(crate) fn clear_project(&mut self) {
        self.project = None;
        self.metadata_status = MetadataStatus::Loading;
        self.metadata_error = None;
        self.metadata_ms = None;
        self.selected_package = None;
        self.selected_target = None;
        self.release = false;
        self.program_args.clear();
        self.manifest_stamps.clear();
    }
}
