use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Deserialize;
use tokio::process::Command;

/// Runtime limit for `cargo metadata` requests started by the inspector.
pub const METADATA_TIMEOUT: Duration = Duration::from_secs(60);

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

/// Kind of a declared or resolved Cargo dependency.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Ord, PartialOrd)]
pub enum DependencyKind {
    Normal,
    Development,
    Build,
}

impl DependencyKind {
    pub fn from_cargo_kind(kind: Option<&str>) -> Self {
        match kind {
            Some("dev") => Self::Development,
            Some("build") => Self::Build,
            _ => Self::Normal,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Development => "dev",
            Self::Build => "build",
        }
    }
}

/// A dependency declared in a package manifest, as reported by Cargo Metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageDependency {
    /// Name used in the manifest (the rename when `package = "..."` is present).
    pub name: String,
    /// Actual package name in the registry, Git repository or path.
    pub package: String,
    /// Version requirement written in the manifest.
    pub requirement: String,
    pub kind: DependencyKind,
    pub optional: bool,
    pub uses_default_features: bool,
    pub features: Vec<String>,
    pub target: Option<String>,
    pub path: Option<PathBuf>,
    pub source: Option<String>,
}

impl PackageDependency {
    pub const fn is_local(&self) -> bool {
        self.path.is_some()
    }

    pub fn is_git(&self) -> bool {
        self.source
            .as_deref()
            .is_some_and(|source| const_str_starts_with(source, "git+"))
    }
}

const fn const_str_starts_with(value: &str, prefix: &str) -> bool {
    let value = value.as_bytes();
    let prefix = prefix.as_bytes();
    if value.len() < prefix.len() {
        return false;
    }
    let mut index = 0;
    while index < prefix.len() {
        if value[index] != prefix[index] {
            return false;
        }
        index += 1;
    }
    true
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoPackage {
    pub id: String,
    pub name: String,
    pub version: String,
    pub edition: Option<String>,
    pub manifest_path: PathBuf,
    pub directory: PathBuf,
    pub targets: Vec<CargoTarget>,
    pub dependencies: Vec<PackageDependency>,
    pub features: BTreeMap<String, Vec<String>>,
}

impl CargoPackage {
    pub fn target(&self, reference: &TargetRef) -> Option<&CargoTarget> {
        self.targets
            .iter()
            .find(|target| target.name == reference.name && target.kind == reference.kind)
    }

    pub fn crate_roots(&self) -> Vec<&CargoTarget> {
        self.targets
            .iter()
            .filter(|target| matches!(target.kind, TargetKind::Lib | TargetKind::Bin))
            .collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoProject {
    pub workspace_root: PathBuf,
    pub workspace_name: String,
    pub workspace_manifest: PathBuf,
    pub packages: Vec<CargoPackage>,
}

impl CargoProject {
    pub fn package(&self, name: &str) -> Option<&CargoPackage> {
        self.packages.iter().find(|package| package.name == name)
    }
}

pub(crate) fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub(crate) struct RawMetadata {
    pub(crate) packages: Vec<RawPackage>,
    pub(crate) workspace_members: Vec<String>,
    pub(crate) workspace_root: String,
    #[serde(default)]
    pub(crate) resolve: Option<RawResolve>,
}

#[derive(Deserialize)]
pub(crate) struct RawResolve {
    pub(crate) nodes: Vec<RawResolveNode>,
}

#[derive(Deserialize)]
pub(crate) struct RawResolveNode {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) dependencies: Vec<String>,
    #[serde(default)]
    pub(crate) deps: Vec<RawResolvedDep>,
    #[serde(default)]
    pub(crate) features: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct RawResolvedDep {
    pub(crate) name: String,
    pub(crate) pkg: String,
    #[serde(default)]
    pub(crate) dep_kinds: Vec<RawDepKind>,
}

#[derive(Deserialize)]
pub(crate) struct RawDepKind {
    #[serde(default)]
    pub(crate) kind: Option<String>,
    #[serde(default)]
    pub(crate) target: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RawPackage {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) edition: Option<String>,
    pub(crate) manifest_path: String,
    #[serde(default)]
    pub(crate) source: Option<String>,
    pub(crate) targets: Vec<RawTarget>,
    #[serde(default)]
    pub(crate) dependencies: Vec<RawDependency>,
    #[serde(default)]
    pub(crate) features: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct RawDependency {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) rename: Option<String>,
    #[serde(default)]
    pub(crate) req: String,
    #[serde(default)]
    pub(crate) kind: Option<String>,
    #[serde(default)]
    pub(crate) optional: bool,
    #[serde(default = "default_true")]
    pub(crate) uses_default_features: bool,
    #[serde(default)]
    pub(crate) features: Vec<String>,
    #[serde(default)]
    pub(crate) target: Option<String>,
    #[serde(default)]
    pub(crate) path: Option<String>,
    #[serde(default)]
    pub(crate) source: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RawTarget {
    pub(crate) name: String,
    pub(crate) kind: Vec<String>,
    pub(crate) src_path: String,
    #[serde(default)]
    pub(crate) test: bool,
    #[serde(default)]
    pub(crate) doctest: bool,
}

pub(crate) fn parse_raw_metadata(json: &str) -> Result<RawMetadata, CargoError> {
    serde_json::from_str(json)
        .map_err(|error| CargoError::Metadata(format!("invalid cargo metadata JSON: {error}")))
}

fn package_dependencies(raw: Vec<RawDependency>) -> Vec<PackageDependency> {
    raw.into_iter()
        .map(|dependency| {
            let name = dependency
                .rename
                .clone()
                .unwrap_or_else(|| dependency.name.clone());
            PackageDependency {
                name,
                package: dependency.name,
                requirement: dependency.req,
                kind: DependencyKind::from_cargo_kind(dependency.kind.as_deref()),
                optional: dependency.optional,
                uses_default_features: dependency.uses_default_features,
                features: dependency.features,
                target: dependency.target,
                path: dependency.path.map(PathBuf::from),
                source: dependency.source,
            }
        })
        .collect()
}

pub fn parse_metadata(json: &str) -> Result<CargoProject, CargoError> {
    let raw = parse_raw_metadata(json)?;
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
            id: package.id,
            name: package.name,
            version: package.version,
            edition: package.edition,
            manifest_path,
            directory,
            targets,
            dependencies: package_dependencies(package.dependencies),
            features: package.features,
        });
    }
    if packages.is_empty() {
        return Err(CargoError::Metadata(
            "cargo metadata returned no workspace packages".to_owned(),
        ));
    }
    let workspace_manifest = workspace_root.join("Cargo.toml");
    let workspace_name = packages
        .iter()
        .find(|package| package.manifest_path == workspace_manifest)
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
        workspace_manifest,
        packages,
    })
}

pub async fn load_metadata(directory: &Path) -> Result<CargoProject, CargoError> {
    let output = tokio::time::timeout(
        METADATA_TIMEOUT,
        Command::new("cargo")
            // `--no-deps` never resolves dependencies, so `--locked` cannot
            // fail here; it only guarantees metadata can never rewrite the lock.
            .args(["metadata", "--format-version", "1", "--no-deps", "--locked"])
            .current_dir(directory)
            .env("CARGO_TERM_COLOR", "never")
            .kill_on_drop(true)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output(),
    )
    .await
    .map_err(|_| CargoError::Process("cargo metadata timed out".to_owned()))??;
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

/// Finds the line of a dependency declaration inside a `Cargo.toml` text.
///
/// Only table keys and inline declarations in dependency tables are matched;
/// the returned line number is 1-based for editor navigation.
pub fn dependency_declaration_line(manifest: &str, dependency: &str) -> Option<usize> {
    let mut in_dependency_table = false;
    for (index, line) in manifest.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let header = trimmed.trim_start_matches('[').trim_end_matches(']').trim();
            in_dependency_table = is_dependency_table(header);
            continue;
        }
        if !in_dependency_table || trimmed.starts_with('#') {
            continue;
        }
        if let Some(key) = dependency_table_key(trimmed)
            && key == dependency
        {
            return Some(index + 1);
        }
    }
    None
}

fn is_dependency_table(header: &str) -> bool {
    if matches!(
        header,
        "dependencies" | "dev-dependencies" | "build-dependencies"
    ) {
        return true;
    }
    if let Some(rest) = header.strip_prefix("workspace.") {
        return matches!(
            rest,
            "dependencies" | "dev-dependencies" | "build-dependencies"
        );
    }
    header.starts_with("target.")
        && (header.ends_with(".dependencies")
            || header.ends_with(".dev-dependencies")
            || header.ends_with(".build-dependencies"))
}

fn dependency_table_key(trimmed: &str) -> Option<String> {
    let (key, _) = trimmed.split_once('=')?;
    let key = key.trim().trim_matches('"').trim_matches('\'').trim();
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    Some(key.to_owned())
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
                {"id":"p1","name":"app","version":"0.1.0","edition":"2024","manifest_path":"/tmp/demo/Cargo.toml","targets":[
                    {"name":"app","kind":["lib"],"src_path":"/tmp/demo/src/lib.rs","test":true,"doctest":true},
                    {"name":"server","kind":["bin"],"src_path":"/tmp/demo/src/bin/server.rs","test":true,"doctest":false},
                    {"name":"demo","kind":["example"],"src_path":"/tmp/demo/examples/demo.rs","test":false,"doctest":false}
                ],"dependencies":[
                    {"name":"serde","req":"^1.0","features":["derive"],"optional":true},
                    {"name":"mylib","rename":"local","req":"*","kind":"dev","path":"/tmp/demo/mylib"},
                    {"name":"cc","req":"1","kind":"build"}
                ],"features":{"default":["std"],"std":[]}},
                {"id":"p2","name":"cli","version":"0.2.0","manifest_path":"/tmp/demo/cli/Cargo.toml","targets":[
                    {"name":"cli","kind":["bin"],"src_path":"/tmp/demo/cli/src/main.rs","test":true,"doctest":false}
                ]},
                {"id":"external","name":"dep","manifest_path":"/tmp/other/Cargo.toml","targets":[
                    {"name":"dep","kind":["lib"],"src_path":"/tmp/other/src/lib.rs","test":true,"doctest":true}
                ]}
            ]
        }"#;
        let project = parse_metadata(json).expect("metadata parses");
        assert_eq!(project.workspace_name, "app");
        assert_eq!(
            project.workspace_manifest,
            PathBuf::from("/tmp/demo/Cargo.toml")
        );
        assert_eq!(project.packages.len(), 2);
        assert_eq!(project.packages[0].name, "app");
        assert_eq!(project.packages[0].version, "0.1.0");
        assert_eq!(project.packages[0].edition.as_deref(), Some("2024"));
        assert_eq!(project.packages[0].targets[0].kind, TargetKind::Lib);
        assert_eq!(project.packages[0].targets[1].kind, TargetKind::Bin);
        assert_eq!(project.packages[0].targets[2].kind, TargetKind::Example);
        assert_eq!(project.packages[1].name, "cli");
        assert_eq!(project.packages[1].targets[0].kind, TargetKind::Bin);
        let dependencies = &project.packages[0].dependencies;
        assert_eq!(dependencies.len(), 3);
        assert_eq!(dependencies[0].name, "serde");
        assert_eq!(dependencies[0].kind, DependencyKind::Normal);
        assert!(dependencies[0].optional);
        assert_eq!(dependencies[0].features, ["derive"]);
        assert_eq!(dependencies[1].name, "local");
        assert_eq!(dependencies[1].package, "mylib");
        assert_eq!(dependencies[1].kind, DependencyKind::Development);
        assert!(dependencies[1].is_local());
        assert_eq!(
            dependencies[1].path.as_deref(),
            Some(Path::new("/tmp/demo/mylib"))
        );
        assert_eq!(dependencies[2].kind, DependencyKind::Build);
        assert_eq!(project.packages[0].features["default"], ["std"]);
        assert_eq!(project.packages[0].crate_roots().len(), 2);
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
        assert_eq!(project.packages[0].version, "");
        assert!(project.packages[0].dependencies.is_empty());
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

    #[test]
    fn dependency_source_classification() {
        let git = PackageDependency {
            name: "serde".to_owned(),
            package: "serde".to_owned(),
            requirement: "1".to_owned(),
            kind: DependencyKind::Normal,
            optional: false,
            uses_default_features: true,
            features: Vec::new(),
            target: None,
            path: None,
            source: Some("git+https://github.com/serde-rs/serde#abc".to_owned()),
        };
        assert!(git.is_git());
        assert!(!git.is_local());
        let registry = PackageDependency {
            source: Some("registry+https://github.com/rust-lang/crates.io-index".to_owned()),
            ..git
        };
        assert!(!registry.is_git());
        assert!(!registry.is_local());
    }

    #[test]
    fn finds_dependency_declarations_in_manifest_sections() {
        let manifest = r#"[package]
name = "demo"
version = "0.1.0"

[dependencies]
serde = { version = "1", features = ["derive"] }
"tokio" = "1"

[dev-dependencies]
tempfile = "3"

[target.'cfg(unix)'.dependencies]
libc = "0.2"

[workspace.dependencies]
anyhow = "1"
"#;
        assert_eq!(dependency_declaration_line(manifest, "serde"), Some(6));
        assert_eq!(dependency_declaration_line(manifest, "tokio"), Some(7));
        assert_eq!(dependency_declaration_line(manifest, "tempfile"), Some(10));
        assert_eq!(dependency_declaration_line(manifest, "libc"), Some(13));
        assert_eq!(dependency_declaration_line(manifest, "anyhow"), Some(16));
        assert_eq!(dependency_declaration_line(manifest, "name"), None);
        assert_eq!(dependency_declaration_line(manifest, "missing"), None);
    }
}
