use super::*;

#[derive(Clone, Debug)]
pub(crate) struct DependencyStatus {
    pub(crate) path: PathBuf,
    pub(crate) line: usize,
    pub(crate) name: String,
    pub(crate) required: String,
    pub(crate) latest: String,
}

/// Build-owned state: toolchain, Cargo output, problems and dependency status.
pub(crate) struct BuildState {
    pub(crate) toolchain: DataDirectories,
    pub(crate) tool_status: String,
    pub(crate) tool_error: bool,
    pub(crate) cargo_output: Vec<String>,
    pub(crate) problems: Vec<CargoDiagnostic>,
    pub(crate) dependencies: Vec<DependencyStatus>,
}

impl BuildState {
    pub(crate) fn new(toolchain: DataDirectories) -> Self {
        Self {
            toolchain,
            tool_status: "Checking Rust tools…".to_owned(),
            tool_error: false,
            cargo_output: Vec::new(),
            problems: Vec::new(),
            dependencies: Vec::new(),
        }
    }
}
