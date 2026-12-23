use super::*;

use ide_cargo::DependencyGraph;
use ide_editor::{ImplSummary, ModuleNode, TraitEntry};
use ide_toolchain::ToolchainReport;

/// Sections of the unified Rust Workspace Inspector panel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum InspectorTab {
    #[default]
    Workspace,
    Modules,
    Dependencies,
    Traits,
    Toolchain,
}

impl InspectorTab {
    pub(crate) const ALL: &'static [InspectorTab] = &[
        Self::Workspace,
        Self::Modules,
        Self::Dependencies,
        Self::Traits,
        Self::Toolchain,
    ];

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            Self::Workspace => "inspector.tab.workspace",
            Self::Modules => "inspector.tab.modules",
            Self::Dependencies => "inspector.tab.dependencies",
            Self::Traits => "inspector.tab.traits",
            Self::Toolchain => "inspector.tab.toolchain",
        }
    }

    pub(crate) const fn supports_search(self) -> bool {
        matches!(self, Self::Modules | Self::Dependencies | Self::Traits)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum InspectorLoadState {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum WorkspaceSelection {
    #[default]
    Root,
    Package(usize),
    Target {
        package: usize,
        target: usize,
    },
}

/// Stable path to a module inside the analyzed module forests.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ModuleRef {
    pub(crate) root: usize,
    pub(crate) path: Vec<usize>,
}

impl ModuleRef {
    pub(crate) fn root(root: usize) -> Self {
        Self {
            root,
            path: Vec::new(),
        }
    }

    pub(crate) fn child(&self, index: usize) -> Self {
        let mut path = self.path.clone();
        path.push(index);
        Self {
            root: self.root,
            path,
        }
    }

    pub(crate) fn key(&self) -> String {
        let mut key = self.root.to_string();
        for index in &self.path {
            key.push('/');
            key.push_str(&index.to_string());
        }
        key
    }

    pub(crate) fn parent(&self) -> Option<Self> {
        let mut path = self.path.clone();
        path.pop()?;
        Some(Self {
            root: self.root,
            path,
        })
    }
}

pub(crate) fn module_at<'a>(
    roots: &'a [ModuleNode],
    reference: &ModuleRef,
) -> Option<&'a ModuleNode> {
    let mut node = roots.get(reference.root)?;
    for index in &reference.path {
        node = node.children.get(*index)?;
    }
    Some(node)
}

pub(crate) fn module_parent<'a>(
    roots: &'a [ModuleNode],
    reference: &ModuleRef,
) -> Option<&'a ModuleNode> {
    reference
        .parent()
        .and_then(|parent| module_at(roots, &parent))
}

/// Selected dependency in the Dependency Inspector tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DependencySelection {
    /// Workspace package that owns the selection.
    pub(crate) package: String,
    /// Index into the package's declared dependencies for direct entries.
    pub(crate) declared: Option<usize>,
    /// Resolved node identifier in the dependency graph.
    pub(crate) node_id: Option<String>,
    /// Consumer node identifier used to display edge kinds.
    pub(crate) parent_id: Option<String>,
}

#[derive(Default)]
pub(crate) struct ImplementationState {
    pub(crate) status: InspectorLoadState,
    pub(crate) targets: Vec<ide_lsp::NavigationTarget>,
    pub(crate) summaries: Vec<Option<ImplSummary>>,
    pub(crate) error: Option<String>,
    pub(crate) generation: u64,
}

#[derive(Default)]
pub(crate) struct AnalysisState {
    pub(crate) status: InspectorLoadState,
    pub(crate) error: Option<String>,
    pub(crate) modules: Vec<ModuleNode>,
    pub(crate) traits: Vec<TraitEntry>,
    pub(crate) files_scanned: usize,
    pub(crate) truncated: bool,
    pub(crate) elapsed_ms: Option<u128>,
    pub(crate) generation: u64,
}

#[derive(Default)]
pub(crate) struct DependenciesState {
    pub(crate) status: InspectorLoadState,
    pub(crate) error: Option<String>,
    pub(crate) graph: Option<DependencyGraph>,
    pub(crate) elapsed_ms: Option<u128>,
    pub(crate) offline: bool,
    pub(crate) query: String,
    pub(crate) collapsed: HashSet<String>,
    pub(crate) selection: Option<DependencySelection>,
    pub(crate) generation: u64,
    pub(crate) cancel: Option<tokio::sync::watch::Sender<bool>>,
}

#[derive(Default)]
pub(crate) struct ToolchainState {
    pub(crate) status: InspectorLoadState,
    pub(crate) error: Option<String>,
    pub(crate) report: Option<ToolchainReport>,
    pub(crate) elapsed_ms: Option<u128>,
    pub(crate) generation: u64,
}

/// State of the unified Rust Workspace Inspector: five sections, cached
/// Cargo/rust-analyzer/toolchain queries and per-query generations.
pub(crate) struct InspectorState {
    pub(crate) tab: InspectorTab,
    pub(crate) loaded_once: bool,
    pub(crate) workspace_selection: WorkspaceSelection,
    pub(crate) workspace_collapsed: HashSet<String>,
    pub(crate) module_selection: Option<ModuleRef>,
    pub(crate) module_collapsed: HashSet<String>,
    pub(crate) module_query: String,
    pub(crate) trait_selection: Option<usize>,
    pub(crate) trait_query: String,
    pub(crate) implementations: ImplementationState,
    pub(crate) analysis: AnalysisState,
    pub(crate) dependencies: DependenciesState,
    pub(crate) toolchain: ToolchainState,
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            tab: InspectorTab::Workspace,
            loaded_once: false,
            workspace_selection: WorkspaceSelection::Root,
            workspace_collapsed: HashSet::new(),
            module_selection: None,
            module_collapsed: HashSet::new(),
            module_query: String::new(),
            trait_selection: None,
            trait_query: String::new(),
            implementations: ImplementationState::default(),
            analysis: AnalysisState::default(),
            dependencies: DependenciesState::default(),
            toolchain: ToolchainState::default(),
        }
    }
}

impl InspectorState {
    /// Drops cached results tied to the previous workspace or manifest set.
    pub(crate) fn reset_workspace_data(&mut self) {
        self.workspace_selection = WorkspaceSelection::Root;
        self.workspace_collapsed.clear();
        self.module_selection = None;
        self.module_collapsed.clear();
        self.module_query.clear();
        self.trait_selection = None;
        self.trait_query.clear();
        self.implementations = ImplementationState::default();
        self.analysis.generation = self.analysis.generation.wrapping_add(1);
        self.analysis = AnalysisState {
            generation: self.analysis.generation,
            ..AnalysisState::default()
        };
        let offline = self.dependencies.offline;
        let generation = self.dependencies.generation.wrapping_add(1);
        if let Some(cancel) = self.dependencies.cancel.take() {
            let _ = cancel.send(true);
        }
        self.dependencies = DependenciesState {
            offline,
            generation,
            ..DependenciesState::default()
        };
        self.toolchain = ToolchainState {
            generation: self.toolchain.generation.wrapping_add(1),
            ..ToolchainState::default()
        };
    }

    pub(crate) fn invalidate_implementations(&mut self) {
        self.implementations.generation = self.implementations.generation.wrapping_add(1);
        self.implementations = ImplementationState {
            generation: self.implementations.generation,
            ..ImplementationState::default()
        };
    }

    pub(crate) fn active_query_mut(&mut self) -> Option<&mut String> {
        match self.tab {
            InspectorTab::Modules => Some(&mut self.module_query),
            InspectorTab::Dependencies => Some(&mut self.dependencies.query),
            InspectorTab::Traits => Some(&mut self.trait_query),
            InspectorTab::Workspace | InspectorTab::Toolchain => None,
        }
    }

    pub(crate) fn active_query(&self) -> &str {
        match self.tab {
            InspectorTab::Modules => &self.module_query,
            InspectorTab::Dependencies => &self.dependencies.query,
            InspectorTab::Traits => &self.trait_query,
            InspectorTab::Workspace | InspectorTab::Toolchain => "",
        }
    }

    pub(crate) fn needs_load(&self) -> bool {
        self.analysis.status == InspectorLoadState::Idle
            || self.analysis.status == InspectorLoadState::Failed
            || self.dependencies.status == InspectorLoadState::Idle
            || self.toolchain.status == InspectorLoadState::Idle
    }
}

/// Case-insensitive trait filter over name, module path and package.
pub(crate) fn trait_matches(entry: &TraitEntry, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    entry.name.to_lowercase().contains(&query)
        || entry.module_path.to_lowercase().contains(&query)
        || entry.package.to_lowercase().contains(&query)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_node(name: &str, children: Vec<ModuleNode>) -> ModuleNode {
        ModuleNode {
            crate_name: "demo".to_owned(),
            package: "demo".to_owned(),
            name: name.to_owned(),
            visibility: "pub".to_owned(),
            module_path: format!("crate::{name}"),
            file: PathBuf::from("/tmp/demo/src/lib.rs"),
            declaration_line: 1,
            declaration_column: 0,
            resolved_file: Some(PathBuf::from("/tmp/demo/src/lib.rs")),
            inline: false,
            cfg: Vec::new(),
            status: ide_editor::ModuleStatus::Resolved,
            children,
        }
    }

    fn sample_trait(name: &str, module: &str) -> TraitEntry {
        TraitEntry {
            name: name.to_owned(),
            package: "demo".to_owned(),
            crate_name: "demo".to_owned(),
            module_path: module.to_owned(),
            visibility: "pub".to_owned(),
            file: PathBuf::from("/tmp/demo/src/lib.rs"),
            line: 1,
            column: 0,
            supertraits: Vec::new(),
            required_methods: Vec::new(),
            default_methods: Vec::new(),
            associated_types: Vec::new(),
            associated_consts: Vec::new(),
        }
    }

    #[test]
    fn module_references_navigate_the_tree() {
        let roots = vec![sample_node(
            "demo",
            vec![sample_node(
                "app",
                vec![sample_node("commands", Vec::new())],
            )],
        )];
        let root_ref = ModuleRef::root(0);
        assert_eq!(
            module_at(&roots, &root_ref).map(|node| node.name.as_str()),
            Some("demo")
        );
        let app_ref = root_ref.child(0);
        let commands_ref = app_ref.child(0);
        assert_eq!(commands_ref.key(), "0/0/0");
        assert_eq!(
            module_at(&roots, &commands_ref).map(|node| node.name.as_str()),
            Some("commands")
        );
        assert_eq!(
            module_parent(&roots, &commands_ref).map(|node| node.name.as_str()),
            Some("app")
        );
        assert!(module_parent(&roots, &root_ref).is_none());
        assert_eq!(root_ref.child(5).parent(), Some(root_ref.clone()));
        assert!(module_at(&roots, &commands_ref.child(0)).is_none());
        assert!(module_at(&roots, &ModuleRef::root(2)).is_none());
        assert!(module_ref_returns_none_for_invalid_path());
    }

    fn module_ref_returns_none_for_invalid_path() -> bool {
        let roots = vec![sample_node("demo", Vec::new())];
        module_at(&roots, &ModuleRef::root(0).child(0)).is_none()
    }

    #[test]
    fn trait_filter_matches_name_module_and_package() {
        let entry = sample_trait("Shape", "crate::shapes");
        assert!(trait_matches(&entry, ""));
        assert!(trait_matches(&entry, "  SHA "));
        assert!(trait_matches(&entry, "shapes"));
        assert!(trait_matches(&entry, "demo"));
        assert!(!trait_matches(&entry, "iterator"));
    }

    #[test]
    fn active_query_targets_the_selected_tab_only() {
        let mut state = InspectorState {
            module_query: "modules".to_owned(),
            trait_query: "traits".to_owned(),
            dependencies: DependenciesState {
                query: "deps".to_owned(),
                ..DependenciesState::default()
            },
            ..InspectorState::default()
        };
        state.tab = InspectorTab::Modules;
        assert_eq!(state.active_query(), "modules");
        state.active_query_mut().expect("module query").push('!');
        assert_eq!(state.module_query, "modules!");
        state.tab = InspectorTab::Dependencies;
        assert_eq!(state.active_query(), "deps");
        state.tab = InspectorTab::Traits;
        assert_eq!(state.active_query(), "traits");
        state.tab = InspectorTab::Toolchain;
        assert!(state.active_query_mut().is_none());
        assert_eq!(state.active_query(), "");
        assert!(InspectorTab::Modules.supports_search());
        assert!(!InspectorTab::Workspace.supports_search());
    }

    #[test]
    fn reset_clears_cached_results_but_keeps_tab_and_offline_flag() {
        let mut state = InspectorState {
            loaded_once: true,
            tab: InspectorTab::Dependencies,
            dependencies: DependenciesState {
                offline: true,
                query: "serde".to_owned(),
                ..DependenciesState::default()
            },
            ..InspectorState::default()
        };
        state.analysis.status = InspectorLoadState::Ready;
        state.toolchain.status = InspectorLoadState::Ready;
        state.module_selection = Some(ModuleRef::root(0));
        state.trait_selection = Some(2);
        let analysis_generation = state.analysis.generation;
        let deps_generation = state.dependencies.generation;
        let toolchain_generation = state.toolchain.generation;
        state.reset_workspace_data();
        assert!(state.loaded_once);
        assert_eq!(state.tab, InspectorTab::Dependencies);
        assert!(state.dependencies.offline);
        assert!(state.dependencies.query.is_empty());
        assert_eq!(state.analysis.status, InspectorLoadState::Idle);
        assert_eq!(
            state.analysis.generation,
            analysis_generation.wrapping_add(1)
        );
        assert_eq!(
            state.dependencies.generation,
            deps_generation.wrapping_add(1)
        );
        assert_eq!(
            state.toolchain.generation,
            toolchain_generation.wrapping_add(1)
        );
        assert_eq!(state.toolchain.status, InspectorLoadState::Idle);
        assert!(state.module_selection.is_none());
        assert!(state.trait_selection.is_none());
        assert!(state.needs_load());
    }

    #[test]
    fn implementation_generation_advances_on_invalidate() {
        let mut state = InspectorState::default();
        let generation = state.implementations.generation;
        state.implementations.status = InspectorLoadState::Ready;
        state.invalidate_implementations();
        assert_eq!(state.implementations.generation, generation.wrapping_add(1));
        assert_eq!(state.implementations.status, InspectorLoadState::Idle);
    }
}
