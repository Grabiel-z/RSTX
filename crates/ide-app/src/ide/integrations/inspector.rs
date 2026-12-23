use super::*;

use ide_cargo::DependencyGraph;
use ide_editor::{CrateRoot, analyze_workspace, impl_summary_at};
use ide_toolchain::inspect_toolchain;

enum DependencyLoadResult {
    Ready(DependencyGraph),
    Cancelled,
    Failed(String),
}

impl RustIde {
    pub(crate) fn inspector_is_active(&self) -> bool {
        self.inspector.loaded_once
            || (self.ui.panel_open && self.ui.panel_tab == PanelTab::Inspector)
    }

    pub(crate) fn open_workspace_inspector(&mut self, cx: &mut Context<Self>) {
        self.ui.panel_open = true;
        self.ui.panel_tab = PanelTab::Inspector;
        self.ui.panel_input = None;
        self.terminal.focused = false;
        self.inspector.loaded_once = true;
        if self.inspector.needs_load() {
            self.reload_inspector_data(cx);
        }
        cx.notify();
    }

    pub(crate) fn refresh_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector.loaded_once = true;
        if !self.cargo_center.operation_running()
            && !self.tests.run_running()
            && self.cargo_center.metadata_status != MetadataStatus::Loading
        {
            self.reload_cargo_center(cx);
        } else {
            self.reload_inspector_data(cx);
        }
        cx.notify();
    }

    /// Called after `cargo metadata` finishes for the current workspace.
    pub(crate) fn on_inspector_project_changed(&mut self, cx: &mut Context<Self>) {
        let active = self.inspector_is_active();
        self.inspector.reset_workspace_data();
        if active {
            self.reload_inspector_data(cx);
        }
    }

    /// Called when `cargo metadata` fails for the current workspace.
    pub(crate) fn on_inspector_metadata_failed(&mut self, error: &str, cx: &mut Context<Self>) {
        let active = self.inspector_is_active();
        self.inspector.reset_workspace_data();
        if active {
            self.inspector.analysis.status = InspectorLoadState::Failed;
            self.inspector.analysis.error = Some(error.to_owned());
            self.inspector.dependencies.status = InspectorLoadState::Failed;
            self.inspector.dependencies.error = Some(error.to_owned());
            self.reload_inspector_toolchain(cx);
        }
        cx.notify();
    }

    pub(crate) fn reload_inspector_data(&mut self, cx: &mut Context<Self>) {
        self.reload_inspector_analysis(cx);
        self.reload_inspector_dependencies(cx);
        self.reload_inspector_toolchain(cx);
    }

    pub(crate) fn reload_inspector_analysis(&mut self, cx: &mut Context<Self>) {
        let generation = self.inspector.analysis.generation.wrapping_add(1);
        let Some(project) = self.cargo_center.project.clone() else {
            let error = self.cargo_center.metadata_error.clone().unwrap_or_else(|| {
                self.preferences
                    .i18n
                    .t("inspector.workspace.no_manifest")
                    .to_owned()
            });
            self.inspector.analysis = AnalysisState {
                generation,
                status: InspectorLoadState::Failed,
                error: Some(error),
                ..AnalysisState::default()
            };
            return;
        };
        let root = self.workspace.root.clone();
        let crates = project
            .packages
            .iter()
            .flat_map(|package| {
                package
                    .crate_roots()
                    .into_iter()
                    .map(move |target| CrateRoot {
                        package: package.name.clone(),
                        crate_name: target.name.clone(),
                        src_path: target.src_path.clone(),
                    })
            })
            .collect::<Vec<_>>();
        self.inspector.analysis = AnalysisState {
            generation,
            status: InspectorLoadState::Loading,
            ..AnalysisState::default()
        };
        let task = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let analysis = analyze_workspace(&root, &crates);
            (analysis, started.elapsed().as_millis(), root)
        });
        cx.spawn(async move |this, cx| {
            let (analysis, elapsed, root) = task.await;
            this.update(cx, |ide, cx| {
                if ide.workspace.root != root || ide.inspector.analysis.generation != generation {
                    return;
                }
                let module_still_valid = ide
                    .inspector
                    .module_selection
                    .as_ref()
                    .is_some_and(|reference| module_at(&analysis.modules, reference).is_some());
                let trait_still_valid = ide
                    .inspector
                    .trait_selection
                    .is_some_and(|index| index < analysis.traits.len());
                ide.inspector.analysis.modules = analysis.modules;
                ide.inspector.analysis.traits = analysis.traits;
                ide.inspector.analysis.files_scanned = analysis.files_scanned;
                ide.inspector.analysis.truncated = analysis.truncated;
                ide.inspector.analysis.elapsed_ms = Some(elapsed);
                ide.inspector.analysis.error = None;
                ide.inspector.analysis.status = InspectorLoadState::Ready;
                if !module_still_valid {
                    ide.inspector.module_selection = None;
                }
                if !trait_still_valid {
                    ide.inspector.trait_selection = None;
                    ide.inspector.invalidate_implementations();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn reload_inspector_dependencies(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.inspector.dependencies.cancel.take() {
            let _ = cancel.send(true);
        }
        let generation = self.inspector.dependencies.generation.wrapping_add(1);
        let offline = self.inspector.dependencies.offline;
        let Some(project) = self.cargo_center.project.clone() else {
            let error = self.cargo_center.metadata_error.clone().unwrap_or_else(|| {
                self.preferences
                    .i18n
                    .t("inspector.workspace.no_manifest")
                    .to_owned()
            });
            self.inspector.dependencies = DependenciesState {
                generation,
                offline,
                status: InspectorLoadState::Failed,
                error: Some(error),
                ..DependenciesState::default()
            };
            return;
        };
        let root = project.workspace_root.clone();
        let task_root = root.clone();
        self.inspector.dependencies = DependenciesState {
            generation,
            offline,
            status: InspectorLoadState::Loading,
            ..DependenciesState::default()
        };
        let (cancel_sender, mut cancel_receiver) = tokio::sync::watch::channel(false);
        self.inspector.dependencies.cancel = Some(cancel_sender);
        let task = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let outcome = run_tokio_runtime(async move {
                tokio::select! {
                    _ = cancel_receiver.changed() => DependencyLoadResult::Cancelled,
                    result = ide_cargo::load_dependency_graph(&root, offline) => match result {
                        Ok(graph) => DependencyLoadResult::Ready(graph),
                        Err(error) => DependencyLoadResult::Failed(error.to_string()),
                    },
                }
            });
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) => DependencyLoadResult::Failed(error),
            };
            (outcome, started.elapsed().as_millis(), task_root)
        });
        cx.spawn(async move |this, cx| {
            let (outcome, elapsed, root) = task.await;
            this.update(cx, |ide, cx| {
                if ide.inspector.dependencies.generation != generation || ide.workspace.root != root
                {
                    return;
                }
                ide.inspector.dependencies.cancel = None;
                match outcome {
                    DependencyLoadResult::Ready(graph) => {
                        ide.inspector.dependencies.graph = Some(graph);
                        ide.inspector.dependencies.elapsed_ms = Some(elapsed);
                        ide.inspector.dependencies.error = None;
                        ide.inspector.dependencies.status = InspectorLoadState::Ready;
                        let selection_valid =
                            ide.inspector.dependencies.selection.as_ref().is_some_and(
                                |selection| {
                                    let Some(graph) = ide.inspector.dependencies.graph.as_ref()
                                    else {
                                        return false;
                                    };
                                    selection
                                        .node_id
                                        .as_ref()
                                        .is_none_or(|node_id| graph.node(node_id).is_some())
                                },
                            );
                        if !selection_valid {
                            ide.inspector.dependencies.selection = None;
                        }
                    }
                    DependencyLoadResult::Cancelled => {
                        if ide.inspector.dependencies.status == InspectorLoadState::Loading {
                            ide.inspector.dependencies.status = InspectorLoadState::Idle;
                        }
                    }
                    DependencyLoadResult::Failed(error) => {
                        ide.inspector.dependencies.status = InspectorLoadState::Failed;
                        ide.inspector.dependencies.error = Some(error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn reload_inspector_toolchain(&mut self, cx: &mut Context<Self>) {
        let generation = self.inspector.toolchain.generation.wrapping_add(1);
        self.inspector.toolchain = ToolchainState {
            generation,
            status: InspectorLoadState::Loading,
            ..ToolchainState::default()
        };
        let root = self.workspace.root.clone();
        let directories = self.build.toolchain.clone();
        let task = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let result = run_tokio_runtime(inspect_toolchain(&root, &directories))
                .map_err(|error| error.to_string());
            (result, started.elapsed().as_millis(), root)
        });
        cx.spawn(async move |this, cx| {
            let (result, elapsed, root) = task.await;
            this.update(cx, |ide, cx| {
                if ide.workspace.root != root || ide.inspector.toolchain.generation != generation {
                    return;
                }
                ide.inspector.toolchain.elapsed_ms = Some(elapsed);
                match result {
                    Ok(report) => {
                        ide.inspector.toolchain.report = Some(report);
                        ide.inspector.toolchain.error = None;
                        ide.inspector.toolchain.status = InspectorLoadState::Ready;
                    }
                    Err(error) => {
                        ide.inspector.toolchain.status = InspectorLoadState::Failed;
                        ide.inspector.toolchain.error = Some(error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn toggle_inspector_offline(&mut self, cx: &mut Context<Self>) {
        self.inspector.dependencies.offline = !self.inspector.dependencies.offline;
        self.reload_inspector_dependencies(cx);
        cx.notify();
    }

    pub(crate) fn select_inspector_dependency(
        &mut self,
        selection: Option<DependencySelection>,
        cx: &mut Context<Self>,
    ) {
        self.inspector.dependencies.selection = selection;
        cx.notify();
    }

    pub(crate) fn select_inspector_trait(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.inspector.trait_selection == Some(index)
            && self.inspector.implementations.status != InspectorLoadState::Idle
        {
            return;
        }
        self.inspector.trait_selection = Some(index);
        self.request_trait_implementations(index, cx);
        cx.notify();
    }

    pub(crate) fn retry_trait_implementations(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.inspector.trait_selection {
            self.request_trait_implementations(index, cx);
            cx.notify();
        }
    }

    fn request_trait_implementations(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.inspector.analysis.traits.get(index).cloned() else {
            self.inspector.invalidate_implementations();
            return;
        };
        let generation = self.inspector.implementations.generation.wrapping_add(1);
        self.inspector.implementations = ImplementationState {
            generation,
            status: InspectorLoadState::Loading,
            ..ImplementationState::default()
        };
        let Some(sender) = self.language.lsp_sender.clone() else {
            self.inspector.implementations.status = InspectorLoadState::Failed;
            self.inspector.implementations.error = Some(
                self.preferences
                    .i18n
                    .t("inspector.traits.lsp_unavailable")
                    .to_owned(),
            );
            return;
        };
        let position = ide_lsp::Position::new(entry.line.saturating_sub(1) as u32, entry.column);
        let (reply, response) = tokio::sync::oneshot::channel();
        if sender
            .send(LspCommand::Implementation {
                path: entry.file.clone(),
                position,
                reply,
            })
            .is_err()
        {
            self.inspector.implementations.status = InspectorLoadState::Failed;
            self.inspector.implementations.error = Some(
                self.preferences
                    .i18n
                    .t("inspector.traits.lsp_unavailable")
                    .to_owned(),
            );
            return;
        }
        let root = self.workspace.root.clone();
        cx.spawn(async move |this, cx| {
            let targets = response.await.unwrap_or_default();
            this.update(cx, |ide, cx| {
                if ide.inspector.implementations.generation != generation
                    || ide.inspector.trait_selection != Some(index)
                {
                    return;
                }
                let count = targets.len();
                ide.inspector.implementations.targets = targets.clone();
                ide.inspector.implementations.summaries = vec![None; count];
                ide.inspector.implementations.error = None;
                ide.inspector.implementations.status = InspectorLoadState::Ready;
                let summary_task = cx.background_spawn(async move {
                    targets
                        .iter()
                        .map(|target| {
                            if target.path.starts_with(&root)
                                && target
                                    .path
                                    .extension()
                                    .is_some_and(|extension| extension == "rs")
                            {
                                impl_summary_at(&target.path, target.line)
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                });
                cx.spawn(async move |this, cx| {
                    let summaries = summary_task.await;
                    this.update(cx, |ide, cx| {
                        if ide.inspector.implementations.generation == generation
                            && ide.inspector.implementations.status == InspectorLoadState::Ready
                        {
                            ide.inspector.implementations.summaries = summaries;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn inspector_open_file(
        &mut self,
        path: PathBuf,
        line: usize,
        cx: &mut Context<Self>,
    ) {
        self.open_file_at(path, line.max(1), cx);
        cx.notify();
    }

    pub(crate) fn inspector_open_declaration(
        &mut self,
        manifest: PathBuf,
        dependency: &str,
        cx: &mut Context<Self>,
    ) {
        match std::fs::read_to_string(&manifest) {
            Ok(text) => {
                let line = ide_cargo::dependency_declaration_line(&text, dependency).unwrap_or(1);
                self.open_file_at(manifest, line, cx);
            }
            Err(error) => {
                self.ui.status =
                    format!("{}: {error}", self.preferences.i18n.t("inspector.failed"));
            }
        }
        cx.notify();
    }

    pub(crate) fn inspector_copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.ui.status = self.preferences.i18n.t("inspector.copied").to_owned();
        cx.notify();
    }
}
