use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use tokio::process::Command;

use crate::metadata::{
    CargoError, DependencyKind, METADATA_TIMEOUT, RawMetadata, parse_raw_metadata,
};

/// Kinds and target filters attached to a resolved dependency edge.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ResolvedDependencyKind {
    pub kind: DependencyKind,
    pub target: Option<String>,
}

/// An edge between two resolved packages.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphEdge {
    /// Name used by the consumer to refer to the dependency.
    pub name: String,
    pub package_id: String,
    pub kinds: Vec<ResolvedDependencyKind>,
}

/// A package resolved by Cargo, including workspace members and dependencies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphNode {
    pub id: String,
    pub name: String,
    pub version: String,
    pub source: Option<String>,
    pub manifest_path: Option<PathBuf>,
    pub is_workspace_member: bool,
    pub active_features: Vec<String>,
    pub dependencies: Vec<GraphEdge>,
}

impl GraphNode {
    /// Path dependencies and workspace members have no registry or Git source.
    pub fn is_local(&self) -> bool {
        self.source.is_none()
    }

    pub fn is_git(&self) -> bool {
        self.source
            .as_deref()
            .is_some_and(|source| source.starts_with("git+"))
    }

    pub fn kinds_for(&self, package_id: &str) -> Vec<DependencyKind> {
        let mut kinds = self
            .dependencies
            .iter()
            .filter(|edge| edge.package_id == package_id)
            .flat_map(|edge| edge.kinds.iter().map(|kind| kind.kind))
            .collect::<Vec<_>>();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }
}

/// Resolved dependency graph produced by Cargo Metadata without `--no-deps`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyGraph {
    pub workspace_root: PathBuf,
    pub workspace_manifest: PathBuf,
    pub workspace_member_ids: Vec<String>,
    pub nodes: Vec<GraphNode>,
}

/// A dependency reachable from a workspace package, with its shortest depth.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReachableDependency {
    pub package_id: String,
    pub depth: usize,
}

impl DependencyGraph {
    pub fn node(&self, package_id: &str) -> Option<&GraphNode> {
        self.nodes.iter().find(|node| node.id == package_id)
    }

    pub fn workspace_nodes(&self) -> impl Iterator<Item = &GraphNode> {
        self.nodes.iter().filter(|node| node.is_workspace_member)
    }

    /// Breadth-first reachable dependencies, excluding the root package.
    ///
    /// Each package appears once with its shortest depth. `max_depth` and
    /// `limit` bound the traversal so the UI never builds huge trees.
    pub fn reachable_dependencies(
        &self,
        package_id: &str,
        max_depth: usize,
        limit: usize,
    ) -> Vec<ReachableDependency> {
        let mut by_id = HashMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            by_id.insert(node.id.as_str(), index);
        }
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        if by_id.contains_key(package_id) {
            visited.insert(package_id.to_owned());
            queue.push_back((package_id.to_owned(), 0usize));
        }
        let mut output = Vec::new();
        while let Some((current, depth)) = queue.pop_front() {
            if depth >= max_depth || output.len() >= limit {
                continue;
            }
            let Some(node) = self.node(&current) else {
                continue;
            };
            let mut edges = node.dependencies.iter().collect::<Vec<_>>();
            edges.sort_by(|left, right| {
                left.name
                    .cmp(&right.name)
                    .then_with(|| left.package_id.cmp(&right.package_id))
            });
            for edge in edges {
                if !by_id.contains_key(edge.package_id.as_str())
                    || !visited.insert(edge.package_id.clone())
                {
                    continue;
                }
                if output.len() >= limit {
                    break;
                }
                output.push(ReachableDependency {
                    package_id: edge.package_id.clone(),
                    depth: depth + 1,
                });
                queue.push_back((edge.package_id.clone(), depth + 1));
            }
        }
        output
    }
}

/// Parses a full `cargo metadata` document, including resolved dependencies.
pub fn parse_dependency_graph(json: &str) -> Result<DependencyGraph, CargoError> {
    let raw = parse_raw_metadata(json)?;
    graph_from_raw(raw)
}

fn graph_from_raw(raw: RawMetadata) -> Result<DependencyGraph, CargoError> {
    let resolve = raw.resolve.ok_or_else(|| {
        CargoError::Metadata("cargo metadata did not include resolved dependencies".to_owned())
    })?;
    let workspace_root = PathBuf::from(&raw.workspace_root);
    let workspace_manifest = workspace_root.join("Cargo.toml");
    let members = raw
        .workspace_members
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let mut resolved = HashMap::new();
    for node in resolve.nodes {
        resolved.insert(node.id.clone(), node);
    }
    let mut nodes = Vec::with_capacity(raw.packages.len());
    for package in raw.packages {
        let node = resolved.get(&package.id);
        let mut dependencies = Vec::new();
        let raw_edges = match node {
            Some(node) if !node.deps.is_empty() => node
                .deps
                .iter()
                .map(|dep| {
                    (
                        dep.name.clone(),
                        dep.pkg.clone(),
                        dep.dep_kinds
                            .iter()
                            .map(|kind| ResolvedDependencyKind {
                                kind: DependencyKind::from_cargo_kind(kind.kind.as_deref()),
                                target: kind.target.clone(),
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>(),
            Some(node) => node
                .dependencies
                .iter()
                .map(|id| {
                    let name = resolved
                        .get(id)
                        .map(|target| target.id.clone())
                        .unwrap_or_else(|| id.clone());
                    (name.clone(), id.clone(), Vec::new())
                })
                .collect(),
            None => Vec::new(),
        };
        for (name, package_id, mut kinds) in raw_edges {
            kinds.sort();
            kinds.dedup();
            dependencies.push(GraphEdge {
                name,
                package_id,
                kinds,
            });
        }
        dependencies.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.package_id.cmp(&right.package_id))
        });
        nodes.push(GraphNode {
            is_workspace_member: members.contains(&package.id),
            active_features: node.map(|node| node.features.clone()).unwrap_or_default(),
            id: package.id,
            name: package.name,
            version: package.version,
            source: package.source,
            manifest_path: Some(PathBuf::from(package.manifest_path)),
            dependencies,
        });
    }
    if nodes.is_empty() {
        return Err(CargoError::Metadata(
            "cargo metadata returned no packages".to_owned(),
        ));
    }
    nodes.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.version.cmp(&right.version))
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(DependencyGraph {
        workspace_root,
        workspace_manifest,
        workspace_member_ids: raw.workspace_members,
        nodes,
    })
}

/// Loads the resolved dependency graph with a locked, non-mutating command.
///
/// The command never updates `Cargo.lock` and never runs `cargo update`.
/// `offline` adds `--offline` so Cargo reports what is missing without network.
pub async fn load_dependency_graph(
    workspace_root: &Path,
    offline: bool,
) -> Result<DependencyGraph, CargoError> {
    let lock = workspace_root.join("Cargo.lock");
    if !lock.is_file() {
        return Err(CargoError::Metadata(format!(
            "Cargo.lock is missing in {}; run cargo generate-lockfile or cargo check to resolve dependencies",
            workspace_root.display()
        )));
    }
    let mut arguments = vec!["metadata", "--format-version", "1", "--locked"];
    if offline {
        arguments.push("--offline");
    }
    let output = tokio::time::timeout(
        METADATA_TIMEOUT,
        Command::new("cargo")
            .args(&arguments)
            .current_dir(workspace_root)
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
    parse_dependency_graph(&stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_metadata() -> &'static str {
        r#"{
            "workspace_root": "/tmp/demo",
            "workspace_members": ["member-a 0.1.0", "member-b 0.1.0"],
            "packages": [
                {
                    "id": "member-a 0.1.0",
                    "name": "member-a",
                    "version": "0.1.0",
                    "manifest_path": "/tmp/demo/member-a/Cargo.toml",
                    "targets": [{"name":"member-a","kind":["lib"],"src_path":"/tmp/demo/member-a/src/lib.rs"}],
                    "dependencies": [{"name":"member-b","req":"*","path":"/tmp/demo/member-b"}]
                },
                {
                    "id": "member-b 0.1.0",
                    "name": "member-b",
                    "version": "0.1.0",
                    "manifest_path": "/tmp/demo/member-b/Cargo.toml",
                    "targets": [{"name":"member-b","kind":["lib"],"src_path":"/tmp/demo/member-b/src/lib.rs"}],
                    "dependencies": [{"name":"serde","req":"^1.0"}]
                },
                {
                    "id": "registry#serde@1.0.200",
                    "name": "serde",
                    "version": "1.0.200",
                    "source": "registry+https://github.com/rust-lang/crates.io-index",
                    "manifest_path": "/home/user/.cargo/registry/src/serde-1.0.200/Cargo.toml",
                    "targets": [{"name":"serde","kind":["lib"],"src_path":"/home/user/.cargo/registry/src/serde-1.0.200/src/lib.rs"}]
                },
                {
                    "id": "registry#serde_json@1.0.120",
                    "name": "serde_json",
                    "version": "1.0.120",
                    "source": "registry+https://github.com/rust-lang/crates.io-index",
                    "manifest_path": "/home/user/.cargo/registry/src/serde_json-1.0.120/Cargo.toml",
                    "targets": [{"name":"serde_json","kind":["lib"],"src_path":"/home/user/.cargo/registry/src/serde_json-1.0.120/src/lib.rs"}]
                },
                {
                    "id": "git+https://example.com/tool#abc",
                    "name": "tool",
                    "version": "0.2.0",
                    "source": "git+https://example.com/tool#abc",
                    "manifest_path": "/home/user/.cargo/git/checkouts/tool/Cargo.toml",
                    "targets": [{"name":"tool","kind":["lib"],"src_path":"/home/user/.cargo/git/checkouts/tool/src/lib.rs"}]
                }
            ],
            "resolve": {
                "nodes": [
                    {
                        "id": "member-a 0.1.0",
                        "deps": [{"name":"member-b","pkg":"member-b 0.1.0","dep_kinds":[{"kind":null,"target":null}]}],
                        "features": ["default"]
                    },
                    {
                        "id": "member-b 0.1.0",
                        "deps": [
                            {"name":"serde","pkg":"registry#serde@1.0.200","dep_kinds":[{"kind":null,"target":null}]},
                            {"name":"serde_json","pkg":"registry#serde_json@1.0.120","dep_kinds":[{"kind":"dev","target":null}]},
                            {"name":"tool","pkg":"git+https://example.com/tool#abc","dep_kinds":[{"kind":"build","target":"cfg(unix)"}]}
                        ],
                        "features": ["default", "std"]
                    },
                    {
                        "id": "registry#serde@1.0.200",
                        "deps": [],
                        "features": []
                    },
                    {
                        "id": "registry#serde_json@1.0.120",
                        "deps": [],
                        "features": []
                    },
                    {
                        "id": "git+https://example.com/tool#abc",
                        "deps": [],
                        "features": []
                    }
                ]
            }
        }"#
    }

    #[test]
    fn parses_resolved_graph_and_distinguishes_kinds_and_sources() {
        let graph = parse_dependency_graph(sample_metadata()).expect("graph parses");
        assert_eq!(graph.workspace_root, PathBuf::from("/tmp/demo"));
        assert_eq!(
            graph.workspace_manifest,
            PathBuf::from("/tmp/demo/Cargo.toml")
        );
        assert_eq!(graph.workspace_nodes().count(), 2);
        let member_b = graph.node("member-b 0.1.0").expect("member-b node");
        assert!(member_b.is_local());
        assert_eq!(member_b.active_features, ["default", "std"]);
        assert_eq!(member_b.dependencies.len(), 3);
        let dev = member_b
            .dependencies
            .iter()
            .find(|edge| edge.name == "serde_json")
            .expect("dev edge");
        assert_eq!(dev.kinds[0].kind, DependencyKind::Development);
        let build = member_b
            .dependencies
            .iter()
            .find(|edge| edge.name == "tool")
            .expect("build edge");
        assert_eq!(build.kinds[0].kind, DependencyKind::Build);
        assert_eq!(build.kinds[0].target.as_deref(), Some("cfg(unix)"));
        let tool = graph.node(&build.package_id).expect("git dependency node");
        assert!(tool.is_git());
        assert!(!tool.is_local());
        let serde = graph.node("registry#serde@1.0.200").expect("serde node");
        assert!(!serde.is_local());
        assert_eq!(serde.version, "1.0.200");
    }

    #[test]
    fn computes_direct_and_transitive_dependencies_with_bounds() {
        let graph = parse_dependency_graph(sample_metadata()).expect("graph parses");
        let reachable = graph.reachable_dependencies("member-a 0.1.0", 8, 100);
        let ids = reachable
            .iter()
            .map(|entry| (entry.package_id.as_str(), entry.depth))
            .collect::<Vec<_>>();
        assert!(ids.contains(&("member-b 0.1.0", 1)));
        assert!(ids.contains(&("registry#serde@1.0.200", 2)));
        assert!(ids.contains(&("registry#serde_json@1.0.120", 2)));
        assert!(ids.contains(&("git+https://example.com/tool#abc", 2)));
        assert!(!ids.iter().any(|(id, _)| *id == "member-a 0.1.0"));
        let direct_only = graph.reachable_dependencies("member-a 0.1.0", 1, 100);
        assert_eq!(direct_only.len(), 1);
        assert_eq!(direct_only[0].package_id, "member-b 0.1.0");
        let limited = graph.reachable_dependencies("member-a 0.1.0", 8, 2);
        assert_eq!(limited.len(), 2);
        assert!(graph.reachable_dependencies("missing", 8, 100).is_empty());
    }

    #[test]
    fn metadata_without_resolve_nodes_is_rejected() {
        let json = r#"{"workspace_root": "/tmp/x", "workspace_members": [], "packages": []}"#;
        assert!(matches!(
            parse_dependency_graph(json),
            Err(CargoError::Metadata(_))
        ));
        assert!(matches!(
            parse_dependency_graph("{broken"),
            Err(CargoError::Metadata(_))
        ));
    }

    #[test]
    fn handles_cycles_without_looping_forever() {
        let json = r#"{
            "workspace_root": "/tmp/cycle",
            "workspace_members": ["cycle 0.1.0"],
            "packages": [
                {"id":"cycle 0.1.0","name":"cycle","version":"0.1.0","manifest_path":"/tmp/cycle/Cargo.toml","targets":[{"name":"cycle","kind":["lib"],"src_path":"/tmp/cycle/src/lib.rs"}]},
                {"id":"a 1.0.0","name":"a","version":"1.0.0","manifest_path":"/tmp/cycle/a/Cargo.toml","targets":[{"name":"a","kind":["lib"],"src_path":"/tmp/cycle/a/src/lib.rs"}]}
            ],
            "resolve":{"nodes":[
                {"id":"cycle 0.1.0","deps":[{"name":"a","pkg":"a 1.0.0"}],"features":[]},
                {"id":"a 1.0.0","deps":[{"name":"cycle","pkg":"cycle 0.1.0"}],"features":[]}
            ]}
        }"#;
        let graph = parse_dependency_graph(json).expect("cycle graph parses");
        let reachable = graph.reachable_dependencies("cycle 0.1.0", 10, 100);
        assert_eq!(reachable.len(), 1);
        assert_eq!(reachable[0].package_id, "a 1.0.0");
        // Legacy `dependencies` arrays without `deps` are still traversed.
        let legacy = r#"{
            "workspace_root": "/tmp/legacy",
            "workspace_members": ["root 0.1.0"],
            "packages": [
                {"id":"root 0.1.0","name":"root","version":"0.1.0","manifest_path":"/tmp/legacy/Cargo.toml","targets":[{"name":"root","kind":["bin"],"src_path":"/tmp/legacy/src/main.rs"}]},
                {"id":"leaf 1.0.0","name":"leaf","version":"1.0.0","manifest_path":"/tmp/legacy/leaf/Cargo.toml","targets":[{"name":"leaf","kind":["lib"],"src_path":"/tmp/legacy/leaf/src/lib.rs"}]}
            ],
            "resolve":{"nodes":[
                {"id":"root 0.1.0","dependencies":["leaf 1.0.0"],"features":[]},
                {"id":"leaf 1.0.0","dependencies":[],"features":[]}
            ]}
        }"#;
        let legacy_graph = parse_dependency_graph(legacy).expect("legacy graph parses");
        let edge = &legacy_graph
            .node("root 0.1.0")
            .expect("root node")
            .dependencies[0];
        assert_eq!(edge.package_id, "leaf 1.0.0");
        assert_eq!(
            legacy_graph
                .reachable_dependencies("root 0.1.0", 4, 10)
                .len(),
            1
        );
    }
}
