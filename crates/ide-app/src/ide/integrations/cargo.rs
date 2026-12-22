use super::*;

impl RustIde {
    pub(crate) fn run_cargo(&mut self, action: CargoAction, cx: &mut Context<Self>) {
        if self.preferences.save_all_on_build {
            self.save_all_documents(cx);
        }
        self.ui.panel_open = true;
        self.ui.panel_tab = if action == CargoAction::Check {
            PanelTab::Problems
        } else {
            PanelTab::Output
        };
        self.build.cargo_output.clear();
        self.build.problems.clear();
        self.ui.status = format!(
            "Running cargo {}…",
            action.arguments().first().copied().unwrap_or("")
        );
        let root = self.workspace.root.clone();
        let bin_name = self
            .active_document()
            .and_then(|document| selected_bin(&root, &document.path));
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let task = cx.background_spawn(async move {
            run_tokio_runtime(async move {
                let on_event = move |event| {
                    let _ = sender.send(event);
                };
                if let Some(bin_name) = bin_name.as_deref() {
                    ide_cargo::run_bin(action, &root, bin_name, on_event).await
                } else {
                    ide_cargo::run(action, &root, on_event).await
                }
            })
            .and_then(|status| status.map_err(|error| error.to_string()))
        });
        cx.spawn(async move |this, cx| {
            tokio::pin!(task);
            let status = loop {
                tokio::select! {
                    result = &mut task => break result,
                    event = receiver.recv() => if let Some(event) = event {
                        this.update(cx, |ide, cx| {
                            match event {
                                CargoEvent::Stdout(line) | CargoEvent::Stderr(line) => ide.build.cargo_output.push(line),
                                CargoEvent::Diagnostic(diagnostic) => ide.build.problems.push(diagnostic),
                            }
                            if ide.build.cargo_output.len() > 3000 { ide.build.cargo_output.drain(..1000); }
                            cx.notify();
                        }).ok();
                    }
                }
            };
            this.update(cx, |ide, cx| {
                while let Ok(event) = receiver.try_recv() {
                    match event {
                        CargoEvent::Stdout(line) | CargoEvent::Stderr(line) => {
                            ide.build.cargo_output.push(line)
                        }
                        CargoEvent::Diagnostic(diagnostic) => ide.build.problems.push(diagnostic),
                    }
                }
                ide.ui.status = match status {
                    Ok(status) => format!("Cargo exited: {status}"),
                    Err(error) => format!("Cargo failed: {error}"),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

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
