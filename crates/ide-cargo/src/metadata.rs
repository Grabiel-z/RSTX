use std::{
    fmt,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use tokio::process::Command;

#[derive(Debug)]
pub enum CargoError {
    Io(std::io::Error),
    Metadata(String),
    InvalidRequest(String),
    Process(String),
}

impl fmt::Display for CargoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Metadata(message) | Self::InvalidRequest(message) | Self::Process(message) => {
                write!(formatter, "{message}")
            }
        }
    }
}

impl std::error::Error for CargoError {}

impl From<std::io::Error> for CargoError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TargetKind {
    Lib,
    Bin,
    Example,
    Test,
    Bench,
    Other,
}

impl TargetKind {
    pub fn from_cargo_kinds(kinds: &[String]) -> Self {
        for kind in kinds {
            match kind.as_str() {
                "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro" => {
                    return Self::Lib;
                }
                "bin" => return Self::Bin,
                "example" => return Self::Example,
                "test" => return Self::Test,
                "bench" => return Self::Bench,
                _ => {}
            }
        }
        Self::Other
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lib => "lib",
            Self::Bin => "bin",
            Self::Example => "example",
            Self::Test => "test",
            Self::Bench => "bench",
            Self::Other => "target",
        }
    }

    pub const fn selector_flag(self) -> Option<&'static str> {
        match self {
            Self::Lib => Some("--lib"),
            Self::Bin => Some("--bin"),
            Self::Example => Some("--example"),
            Self::Test => Some("--test"),
            Self::Bench => Some("--bench"),
            Self::Other => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoTarget {
    pub name: String,
    pub kind: TargetKind,
    pub src_path: PathBuf,
    pub test: bool,
    pub doctest: bool,
}

impl CargoTarget {
    pub fn reference(&self) -> TargetRef {
        TargetRef {
            name: self.name.clone(),
            kind: self.kind,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct TargetRef {
    pub name: String,
    pub kind: TargetKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoPackage {
    pub name: String,
    pub manifest_path: PathBuf,
    pub directory: PathBuf,
    pub targets: Vec<CargoTarget>,
}

impl CargoPackage {
    pub fn target(&self, reference: &TargetRef) -> Option<&CargoTarget> {
        self.targets
            .iter()
            .find(|target| target.name == reference.name && target.kind == reference.kind)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoProject {
    pub workspace_root: PathBuf,
    pub workspace_name: String,
    pub packages: Vec<CargoPackage>,
}

impl CargoProject {
    pub fn package(&self, name: &str) -> Option<&CargoPackage> {
        self.packages.iter().find(|package| package.name == name)
    }
}

#[derive(Deserialize)]
struct RawMetadata {
    packages: Vec<RawPackage>,
    workspace_members: Vec<String>,
    workspace_root: String,
}

#[derive(Deserialize)]
struct RawPackage {
    id: String,
    name: String,
    manifest_path: String,
    targets: Vec<RawTarget>,
}

#[derive(Deserialize)]
struct RawTarget {
    name: String,
    kind: Vec<String>,
    src_path: String,
    #[serde(default)]
    test: bool,
    #[serde(default)]
    doctest: bool,
}

pub fn parse_metadata(json: &str) -> Result<CargoProject, CargoError> {
    let raw: RawMetadata = serde_json::from_str(json)
        .map_err(|error| CargoError::Metadata(format!("invalid cargo metadata JSON: {error}")))?;
    let workspace_root = PathBuf::from(&raw.workspace_root);
    let mut packages = Vec::new();
    for package in raw.packages {
        if !raw
            .workspace_members
            .iter()
            .any(|member| member == &package.id)
        {
            continue;
        }
        let manifest_path = PathBuf::from(package.manifest_path);
        let directory = manifest_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| workspace_root.clone());
        let targets = package
            .targets
            .into_iter()
            .map(|target| CargoTarget {
                name: target.name,
                kind: TargetKind::from_cargo_kinds(&target.kind),
                src_path: PathBuf::from(target.src_path),
                test: target.test,
                doctest: target.doctest,
            })
            .collect();
        packages.push(CargoPackage {
            name: package.name,
            manifest_path,
            directory,
            targets,
        });
    }
    if packages.is_empty() {
        return Err(CargoError::Metadata(
            "cargo metadata returned no workspace packages".to_owned(),
        ));
    }
    let workspace_name = packages
        .iter()
        .find(|package| package.manifest_path == workspace_root.join("Cargo.toml"))
        .map(|package| package.name.clone())
        .or_else(|| {
            workspace_root
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "workspace".to_owned());
    Ok(CargoProject {
        workspace_root,
        workspace_name,
        packages,
    })
}

pub async fn load_metadata(directory: &Path) -> Result<CargoProject, CargoError> {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(directory)
        .env("CARGO_TERM_COLOR", "never")
        .kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(CargoError::Metadata(format!(
            "cargo metadata failed: {}",
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_metadata(&stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_library_and_binaries_with_target_kinds() {
        let json = r#"{
            "workspace_root": "/tmp/demo",
            "workspace_members": ["p1", "p2"],
            "packages": [
                {"id":"p1","name":"app","manifest_path":"/tmp/demo/Cargo.toml","targets":[
                    {"name":"app","kind":["lib"],"src_path":"/tmp/demo/src/lib.rs","test":true,"doctest":true},
                    {"name":"server","kind":["bin"],"src_path":"/tmp/demo/src/bin/server.rs","test":true,"doctest":false},
                    {"name":"demo","kind":["example"],"src_path":"/tmp/demo/examples/demo.rs","test":false,"doctest":false}
                ]},
                {"id":"p2","name":"cli","manifest_path":"/tmp/demo/cli/Cargo.toml","targets":[
                    {"name":"cli","kind":["bin"],"src_path":"/tmp/demo/cli/src/main.rs","test":true,"doctest":false}
                ]},
                {"id":"external","name":"dep","manifest_path":"/tmp/other/Cargo.toml","targets":[
                    {"name":"dep","kind":["lib"],"src_path":"/tmp/other/src/lib.rs","test":true,"doctest":true}
                ]}
            ]
        }"#;
        let project = parse_metadata(json).expect("metadata parses");
        assert_eq!(project.workspace_name, "app");
        assert_eq!(project.packages.len(), 2);
        assert_eq!(project.packages[0].name, "app");
        assert_eq!(project.packages[0].targets[0].kind, TargetKind::Lib);
        assert_eq!(project.packages[0].targets[1].kind, TargetKind::Bin);
        assert_eq!(project.packages[0].targets[2].kind, TargetKind::Example);
        assert_eq!(project.packages[1].name, "cli");
        assert_eq!(project.packages[1].targets[0].kind, TargetKind::Bin);
    }

    #[test]
    fn workspace_without_root_package_uses_directory_name() {
        let json = r#"{
            "workspace_root": "/tmp/My Workspace",
            "workspace_members": ["a"],
            "packages": [
                {"id":"a","name":"member","manifest_path":"/tmp/My Workspace/member/Cargo.toml","targets":[
                    {"name":"api","kind":["test"],"src_path":"/tmp/My Workspace/member/tests/api.rs","test":true}
                ]}
            ]
        }"#;
        let project = parse_metadata(json).expect("metadata parses");
        assert_eq!(project.workspace_name, "My Workspace");
        assert_eq!(project.packages[0].targets[0].kind, TargetKind::Test);
        assert!(!project.packages[0].targets[0].doctest);
    }

    #[test]
    fn malformed_and_empty_metadata_are_rejected() {
        assert!(matches!(
            parse_metadata("{not json"),
            Err(CargoError::Metadata(_))
        ));
        let empty = r#"{"workspace_root": "/tmp/x", "workspace_members": [], "packages": []}"#;
        assert!(matches!(
            parse_metadata(empty),
            Err(CargoError::Metadata(_))
        ));
    }
}
