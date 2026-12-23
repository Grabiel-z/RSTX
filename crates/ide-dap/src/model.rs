use std::path::PathBuf;

use serde::Deserialize;

/// Capabilities advertised by the adapter in the `initialize` response.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DapCapabilities {
    #[serde(default)]
    pub supports_configuration_done_request: bool,
    #[serde(default)]
    pub supports_restart_request: bool,
    #[serde(default)]
    pub supports_terminate_request: bool,
    #[serde(default)]
    pub supports_conditional_breakpoints: bool,
    #[serde(default)]
    pub supports_hit_conditional_breakpoints: bool,
    #[serde(default)]
    pub supports_log_points: bool,
    #[serde(default)]
    pub supports_evaluate_for_hovers: bool,
    #[serde(default)]
    pub supports_set_variable: bool,
}

/// Everything `ide-cargo` needs to build plus what the adapter needs to launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchConfiguration {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub stop_on_entry: bool,
    /// Cargo profile requested by the launch configuration (`dev` or `release`).
    pub profile: String,
}

impl LaunchConfiguration {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            stop_on_entry: true,
            profile: "dev".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BreakpointSpec {
    pub line: u32,
    pub column: Option<u32>,
    pub condition: Option<String>,
    pub hit_condition: Option<String>,
    pub log_message: Option<String>,
}

impl BreakpointSpec {
    pub fn line(line: u32) -> Self {
        Self {
            line,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BreakpointResult {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadInfo {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub path: Option<PathBuf>,
}

impl Source {
    pub fn display_path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StackFrame {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub source: Option<Source>,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub column: u32,
}

impl StackFrame {
    pub fn location(&self) -> Option<(&PathBuf, usize)> {
        self.source
            .as_ref()
            .and_then(|source| source.path.as_ref())
            .map(|path| (path, self.line.max(1) as usize))
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub variables_reference: i64,
    #[serde(default)]
    pub expensive: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    #[serde(default)]
    pub variables_reference: i64,
}

impl Variable {
    pub fn expandable(&self) -> bool {
        self.variables_reference > 0
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateResult {
    #[serde(default)]
    pub result: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    #[serde(default)]
    pub variables_reference: i64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EvaluateContext {
    #[default]
    Repl,
    Watch,
    Hover,
}

impl EvaluateContext {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Repl => "repl",
            Self::Watch => "watch",
            Self::Hover => "hover",
        }
    }
}

/// A `stopped`, `continued`, `output`, `breakpoint`, `thread`, `terminated` or
/// `exited` event kept verbatim for the application layer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DapEvent {
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub body: serde_json::Value,
}

impl DapEvent {
    pub fn reason(&self) -> Option<&str> {
        self.body.get("reason").and_then(serde_json::Value::as_str)
    }

    pub fn thread_id(&self) -> Option<i64> {
        self.body
            .get("threadId")
            .and_then(serde_json::Value::as_i64)
    }

    pub fn output(&self) -> Option<&str> {
        self.body.get("output").and_then(serde_json::Value::as_str)
    }

    pub fn category(&self) -> Option<&str> {
        self.body
            .get("category")
            .and_then(serde_json::Value::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::{DapCapabilities, DapEvent, Source, StackFrame, Variable};

    #[test]
    fn capabilities_and_frames_deserialize_from_dap_json() {
        let capabilities: DapCapabilities = serde_json::from_value(serde_json::json!({
            "supportsConditionalBreakpoints": true,
            "supportsLogPoints": true,
            "supportsRestartRequest": true,
            "supportsHitConditionalBreakpoints": true
        }))
        .expect("capabilities");
        assert!(capabilities.supports_conditional_breakpoints);
        assert!(capabilities.supports_log_points);
        assert!(capabilities.supports_restart_request);
        assert!(!capabilities.supports_terminate_request);

        let frame: StackFrame = serde_json::from_value(serde_json::json!({
            "id": 7,
            "name": "main",
            "source": { "name": "main.rs", "path": "/tmp/app/src/main.rs" },
            "line": 12,
            "column": 5
        }))
        .expect("frame");
        assert_eq!(frame.id, 7);
        assert_eq!(frame.line, 12);
        assert_eq!(
            frame
                .location()
                .map(|(path, line)| (path.to_string_lossy().to_string(), line)),
            Some(("/tmp/app/src/main.rs".to_owned(), 12))
        );
        assert_eq!(
            frame.source.and_then(|source| source.name),
            Some("main.rs".to_owned())
        );
        assert_eq!(Source::default().display_path(), None);
    }

    #[test]
    fn variables_expose_expandability_and_events_expose_bodies() {
        let variable: Variable = serde_json::from_value(serde_json::json!({
            "name": "point",
            "value": "Point { x: 1 }",
            "type": "Point",
            "variablesReference": 42
        }))
        .expect("variable");
        assert!(variable.expandable());
        assert_eq!(variable.ty.as_deref(), Some("Point"));
        assert!(!Variable::default().expandable());

        let event: DapEvent = serde_json::from_value(serde_json::json!({
            "event": "stopped",
            "body": { "reason": "breakpoint", "threadId": 3 }
        }))
        .expect("event");
        assert_eq!(event.reason(), Some("breakpoint"));
        assert_eq!(event.thread_id(), Some(3));
        assert_eq!(event.output(), None);
    }
}
