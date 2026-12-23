use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use crate::DataDirectories;

/// Time limit for each read-only toolchain probe command.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolStatus {
    Available,
    Missing,
    Failed,
}

impl ToolStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Missing => "missing",
            Self::Failed => "failed",
        }
    }
}

/// Result of inspecting one Rust tool.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub status: ToolStatus,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub error: Option<String>,
    /// Active toolchain that provides the tool, when it can be determined.
    pub toolchain: Option<String>,
    /// True when RSTX downloaded and manages the executable.
    pub managed_by_rstx: bool,
    /// Version or channel expected for the active project, when known.
    pub expected: Option<String>,
    pub version_mismatch: bool,
    /// Official installation command shown when the tool is missing.
    pub install_hint: Option<String>,
}

impl ToolInfo {
    pub fn available(&self) -> bool {
        self.status == ToolStatus::Available
    }
}

/// Toolchain settings declared by the project files.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ToolchainConfig {
    pub channel: Option<String>,
    pub components: Vec<String>,
    pub targets: Vec<String>,
    pub profile: Option<String>,
}

/// Parsed output of `rustup show active-toolchain`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveToolchain {
    pub name: String,
    pub source: String,
}

/// Parsed output of `rustc --version --verbose`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RustcVerbose {
    pub release: Option<String>,
    pub host: Option<String>,
    pub channel: Option<String>,
    pub commit_hash: Option<String>,
    pub commit_date: Option<String>,
    pub llvm_version: Option<String>,
}

/// Project toolchain environment shown by the Toolchain Inspector.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProjectToolchain {
    pub toolchain_file: Option<PathBuf>,
    pub configured: Option<ToolchainConfig>,
    pub active_toolchain: Option<String>,
    pub override_source: Option<String>,
    pub host: Option<String>,
    pub rustc_release: Option<String>,
    pub rustc_channel: Option<String>,
    pub targets: Vec<String>,
    pub components: Vec<String>,
    pub warnings: Vec<String>,
}

/// Full result of the Toolchain Inspector probe.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolchainReport {
    pub tools: Vec<ToolInfo>,
    pub project: ProjectToolchain,
    pub managed_rust_analyzer: PathBuf,
    pub managed_codelldb: PathBuf,
}

/// Returns the first non-empty trimmed line of a version command output.
pub fn version_line(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// Parses a `rust-toolchain` or `rust-toolchain.toml` document.
pub fn parse_toolchain_file(contents: &str, toml_file: bool) -> Result<ToolchainConfig, String> {
    if !toml_file {
        let channel = contents
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned);
        let Some(channel) = channel else {
            return Err("toolchain file has no channel".to_owned());
        };
        return Ok(ToolchainConfig {
            channel: Some(channel),
            ..ToolchainConfig::default()
        });
    }
    let value: toml::Value =
        toml::from_str(contents).map_err(|error| format!("invalid toolchain TOML: {error}"))?;
    if let Some(toolchain) = value.get("toolchain") {
        return Err(format!(
            "legacy [toolchain] table is not supported in rust-toolchain.toml: {}",
            toolchain
        ));
    }
    let string_list = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(toml::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(toml::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let channel = value
        .get("channel")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|channel| !channel.is_empty())
        .map(str::to_owned);
    if channel.is_none() {
        return Err("rust-toolchain.toml has no channel".to_owned());
    }
    Ok(ToolchainConfig {
        channel,
        components: string_list("components"),
        targets: string_list("targets"),
        profile: value
            .get("profile")
            .and_then(toml::Value::as_str)
            .map(str::to_owned),
    })
}

/// Parses `rustc --version --verbose` output.
pub fn parse_rustc_verbose(output: &str) -> RustcVerbose {
    let mut verbose = RustcVerbose::default();
    for line in output.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "release" => verbose.release = Some(value.to_owned()),
            "host" => verbose.host = Some(value.to_owned()),
            "commit-hash" => verbose.commit_hash = Some(value.to_owned()),
            "commit-date" => verbose.commit_date = Some(value.to_owned()),
            "LLVM version" => verbose.llvm_version = Some(value.to_owned()),
            _ => {}
        }
    }
    verbose.channel = verbose.release.as_deref().and_then(channel_from_release);
    verbose
}

/// Derives the release channel from a rustc release string.
pub fn channel_from_release(release: &str) -> Option<String> {
    for channel in ["nightly", "beta", "stable"] {
        if release.contains(channel) {
            return Some(channel.to_owned());
        }
    }
    if release.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return Some("stable".to_owned());
    }
    None
}

/// Parses `rustup show active-toolchain` output.
pub fn parse_active_toolchain(output: &str) -> Option<ActiveToolchain> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let line = line
        .strip_prefix("no active toolchain")
        .map_or(line, |_| "");
    if line.is_empty() {
        return None;
    }
    let (name, source) = match line.split_once('(') {
        Some((name, rest)) => {
            let parenthesized = rest.trim_end_matches(')').trim();
            let source = if parenthesized.contains("override") {
                if parenthesized.contains("environment") {
                    "environment"
                } else {
                    "override"
                }
            } else if parenthesized.contains("default") {
                "default"
            } else {
                "other"
            };
            (name.trim(), source)
        }
        None => (line, "unknown"),
    };
    if name.is_empty() {
        return None;
    }
    Some(ActiveToolchain {
        name: name.to_owned(),
        source: source.to_owned(),
    })
}

/// Parses `rustup target list --installed` or `component list --installed`.
pub fn parse_installed_list(output: &str) -> Vec<String> {
    let mut items = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>();
    items.sort();
    items.dedup();
    items
}

/// Reads the project toolchain file, if present.
pub fn read_project_toolchain(
    workspace_root: &Path,
) -> (Option<PathBuf>, Option<ToolchainConfig>, Option<String>) {
    for filename in ["rust-toolchain.toml", "rust-toolchain"] {
        let path = workspace_root.join(filename);
        if !path.is_file() {
            continue;
        }
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) => {
                return (
                    Some(path),
                    None,
                    Some(format!("could not read {filename}: {error}")),
                );
            }
        };
        return match parse_toolchain_file(&contents, filename.ends_with(".toml")) {
            Ok(config) => (Some(path), Some(config), None),
            Err(error) => (Some(path), None, Some(error)),
        };
    }
    (None, None, None)
}

/// Locates an executable on `PATH`.
pub fn find_executable(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

/// Runs a command without a shell and with a hard timeout.
async fn run_command(
    program: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<String, ToolStatus> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(_)) => return Err(ToolStatus::Missing),
        Err(_) => return Err(ToolStatus::Failed),
    };
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(ToolStatus::Failed)
    }
}

/// Runs a single read-only probe and builds a [`ToolInfo`] entry.
pub async fn probe_tool(
    name: &str,
    program: &Path,
    args: &[&str],
    managed_by_rstx: bool,
    install_hint: Option<&str>,
) -> ToolInfo {
    let base = ToolInfo {
        name: name.to_owned(),
        status: ToolStatus::Missing,
        path: None,
        version: None,
        error: None,
        toolchain: None,
        managed_by_rstx,
        expected: None,
        version_mismatch: false,
        install_hint: install_hint.map(str::to_owned),
    };
    if !program.is_file() {
        return base;
    }
    match run_command(program, args, None, PROBE_TIMEOUT).await {
        Ok(output) => ToolInfo {
            status: ToolStatus::Available,
            path: Some(program.to_path_buf()),
            version: version_line(&output),
            ..base
        },
        Err(ToolStatus::Missing) => base,
        Err(_) => ToolInfo {
            status: ToolStatus::Failed,
            path: Some(program.to_path_buf()),
            error: Some(format!(
                "{} {} did not complete successfully",
                program.display(),
                args.join(" ")
            )),
            ..base
        },
    }
}

fn codelldb_adapter_path(directories: &DataDirectories) -> PathBuf {
    directories
        .bin
        .join("codelldb")
        .join("adapter")
        .join(if cfg!(windows) {
            "codelldb.exe"
        } else {
            "codelldb"
        })
}

fn expected_release_from_toolchain(name: &str) -> Option<String> {
    let prefix = name.split('-').next().unwrap_or_default();
    let looks_like_release = prefix.chars().next().is_some_and(|ch| ch.is_ascii_digit());
    looks_like_release.then(|| prefix.to_owned())
}

/// Reads the environment and tool list without installing or changing anything.
pub async fn inspect_toolchain(
    workspace_root: &Path,
    directories: &DataDirectories,
) -> ToolchainReport {
    let cargo = find_executable("cargo");
    let rustc = find_executable("rustc");
    let rustup = find_executable("rustup");
    let rustfmt = find_executable("rustfmt");
    let managed_analyzer = directories.rust_analyzer_path();
    let analyzer_program = if managed_analyzer.is_file() {
        managed_analyzer.clone()
    } else {
        find_executable("rust-analyzer").unwrap_or_default()
    };
    let analyzer_managed = managed_analyzer.is_file();
    let adapter = codelldb_adapter_path(directories);

    let rustc_probe = match &rustc {
        Some(program) => run_command(
            program,
            &["--version", "--verbose"],
            Some(workspace_root),
            PROBE_TIMEOUT,
        )
        .await
        .ok(),
        None => None,
    };
    let active_probe = match &rustup {
        Some(program) => run_command(
            program,
            &["show", "active-toolchain"],
            Some(workspace_root),
            PROBE_TIMEOUT,
        )
        .await
        .ok(),
        None => None,
    };
    let targets_probe = match &rustup {
        Some(program) => run_command(
            program,
            &["target", "list", "--installed"],
            Some(workspace_root),
            PROBE_TIMEOUT,
        )
        .await
        .ok(),
        None => None,
    };
    let components_probe = match &rustup {
        Some(program) => run_command(
            program,
            &["component", "list", "--installed"],
            Some(workspace_root),
            PROBE_TIMEOUT,
        )
        .await
        .ok(),
        None => None,
    };

    let verbose = rustc_probe
        .as_deref()
        .map(parse_rustc_verbose)
        .unwrap_or_default();
    let active = active_probe.as_deref().and_then(parse_active_toolchain);
    let active_name = active.as_ref().map(|active| active.name.clone());
    let (toolchain_file, configured, toolchain_warning) = read_project_toolchain(workspace_root);

    let cargo_probe = match &cargo {
        Some(program) => probe_tool("cargo", program, &["--version"], false, None).await,
        None => ToolInfo {
            name: "cargo".to_owned(),
            status: ToolStatus::Missing,
            path: None,
            version: None,
            error: None,
            toolchain: None,
            managed_by_rstx: false,
            expected: None,
            version_mismatch: false,
            install_hint: Some("https://rustup.rs".to_owned()),
        },
    };
    let rustc_tool = match &rustc {
        Some(program) => probe_tool("rustc", program, &["--version"], false, None).await,
        None => ToolInfo {
            name: "rustc".to_owned(),
            status: ToolStatus::Missing,
            path: None,
            version: None,
            error: None,
            toolchain: None,
            managed_by_rstx: false,
            expected: None,
            version_mismatch: false,
            install_hint: Some("https://rustup.rs".to_owned()),
        },
    };
    let rustup_tool = match &rustup {
        Some(program) => probe_tool("rustup", program, &["--version"], false, None).await,
        None => ToolInfo {
            name: "rustup".to_owned(),
            status: ToolStatus::Missing,
            path: None,
            version: None,
            error: None,
            toolchain: None,
            managed_by_rstx: false,
            expected: None,
            version_mismatch: false,
            install_hint: Some("https://rustup.rs".to_owned()),
        },
    };
    let rustfmt_tool = match &rustfmt {
        Some(program) => {
            probe_tool(
                "rustfmt",
                program,
                &["--version"],
                false,
                Some("rustup component add rustfmt"),
            )
            .await
        }
        None => ToolInfo {
            name: "rustfmt".to_owned(),
            status: ToolStatus::Missing,
            path: None,
            version: None,
            error: None,
            toolchain: None,
            managed_by_rstx: false,
            expected: None,
            version_mismatch: false,
            install_hint: Some("rustup component add rustfmt".to_owned()),
        },
    };
    let clippy_tool = match &cargo {
        Some(program) => {
            let mut tool = probe_tool(
                "clippy",
                program,
                &["clippy", "--version"],
                false,
                Some("rustup component add clippy"),
            )
            .await;
            if tool.status == ToolStatus::Failed {
                tool.status = ToolStatus::Missing;
                tool.error = None;
            }
            tool
        }
        None => ToolInfo {
            name: "clippy".to_owned(),
            status: ToolStatus::Missing,
            path: None,
            version: None,
            error: None,
            toolchain: None,
            managed_by_rstx: false,
            expected: None,
            version_mismatch: false,
            install_hint: Some("rustup component add clippy".to_owned()),
        },
    };
    let analyzer_tool = probe_tool(
        "rust-analyzer",
        &analyzer_program,
        &["--version"],
        analyzer_managed,
        Some("https://rust-lang.github.io/rust-analyzer/installation.html"),
    )
    .await;
    let lldb_tool = if adapter.is_file() {
        ToolInfo {
            name: "CodeLLDB".to_owned(),
            status: ToolStatus::Available,
            path: Some(adapter.clone()),
            version: None,
            error: None,
            toolchain: None,
            managed_by_rstx: true,
            expected: None,
            version_mismatch: false,
            install_hint: None,
        }
    } else {
        ToolInfo {
            name: "CodeLLDB".to_owned(),
            status: ToolStatus::Missing,
            path: None,
            version: None,
            error: None,
            toolchain: None,
            managed_by_rstx: false,
            expected: None,
            version_mismatch: false,
            install_hint: Some("Tools: Retry Downloads".to_owned()),
        }
    };

    let expected_release = active_name
        .as_deref()
        .and_then(expected_release_from_toolchain);
    let mut tools = vec![
        rustc_tool,
        cargo_probe,
        rustup_tool,
        rustfmt_tool,
        clippy_tool,
        analyzer_tool,
        lldb_tool,
    ];
    if let Some(expected) = &expected_release {
        for tool in &mut tools {
            if matches!(tool.name.as_str(), "rustc" | "cargo")
                && let Some(version) = &tool.version
                && let Some(actual) = parse_release_from_version_line(version)
                && actual != *expected
            {
                tool.expected = Some(expected.clone());
                tool.version_mismatch = true;
            }
        }
    }
    for tool in &mut tools {
        if matches!(tool.name.as_str(), "rustc" | "cargo" | "rustfmt" | "clippy") {
            tool.toolchain = active_name.clone();
        }
    }

    let mut warnings = Vec::new();
    if let Some(warning) = toolchain_warning {
        warnings.push(warning);
    }
    if rustup.is_none() {
        warnings.push("rustup is not available on PATH; toolchain detection is limited".to_owned());
    }
    if let Some(channel) = configured
        .as_ref()
        .and_then(|config| config.channel.as_ref())
        && let Some(active) = active.as_ref()
        && !active.name.starts_with(channel)
        && active.name != *channel
    {
        warnings.push(format!(
            "rust-toolchain requests {channel}, but the active toolchain is {}",
            active.name
        ));
    }

    ToolchainReport {
        tools,
        project: ProjectToolchain {
            toolchain_file,
            configured,
            active_toolchain: active_name,
            override_source: active.map(|active| active.source),
            host: verbose.host.clone(),
            rustc_release: verbose.release.clone(),
            rustc_channel: verbose.channel.clone(),
            targets: targets_probe
                .as_deref()
                .map(parse_installed_list)
                .unwrap_or_default(),
            components: components_probe
                .as_deref()
                .map(parse_installed_list)
                .unwrap_or_default(),
            warnings,
        },
        managed_rust_analyzer: managed_analyzer,
        managed_codelldb: adapter,
    }
}

/// Extracts the release prefix from a version line such as
/// `cargo 1.85.0 (4d91de4e4 2025-02-17)`.
pub fn parse_release_from_version_line(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    let _tool = words.next()?;
    let version = words.next()?;
    let release = version.split('-').next().unwrap_or(version);
    let starts_with_digit = release.chars().next().is_some_and(|ch| ch.is_ascii_digit());
    starts_with_digit.then(|| release.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_lines_and_ignores_blank_output() {
        assert_eq!(
            version_line("\ncargo 1.85.0 (4d91de4e4 2025-02-17)\nextra\n").as_deref(),
            Some("cargo 1.85.0 (4d91de4e4 2025-02-17)")
        );
        assert_eq!(version_line("   \n\n"), None);
        assert_eq!(
            parse_release_from_version_line("cargo 1.85.0 (4d91de4e4 2025-02-17)").as_deref(),
            Some("1.85.0")
        );
        assert_eq!(
            parse_release_from_version_line("rustc 1.87.0-nightly (abc 2025-03-01)").as_deref(),
            Some("1.87.0")
        );
        assert_eq!(parse_release_from_version_line("unknown"), None);
    }

    #[test]
    fn parses_toml_and_legacy_toolchain_files() {
        let toml_file = r#"# project toolchain
[toolchain]
"#;
        assert!(parse_toolchain_file(toml_file, true).is_err());

        let toml = r#"
channel = "1.85.0"
components = ["rustfmt", "clippy"]
targets = ["wasm32-unknown-unknown"]
profile = "minimal"
"#;
        let config = parse_toolchain_file(toml, true).expect("toolchain toml");
        assert_eq!(config.channel.as_deref(), Some("1.85.0"));
        assert_eq!(config.components, ["rustfmt", "clippy"]);
        assert_eq!(config.targets, ["wasm32-unknown-unknown"]);
        assert_eq!(config.profile.as_deref(), Some("minimal"));

        let missing_channel = "components = [\"clippy\"]\n";
        assert!(parse_toolchain_file(missing_channel, true).is_err());
        let invalid = "channel = ";
        assert!(parse_toolchain_file(invalid, true).is_err());

        let legacy = parse_toolchain_file("# comment\n\n nightly-2025-01-01 \n", false)
            .expect("legacy toolchain");
        assert_eq!(legacy.channel.as_deref(), Some("nightly-2025-01-01"));
        assert!(parse_toolchain_file("# only comments\n", false).is_err());
    }

    #[test]
    fn parses_verbose_rustc_output_and_derives_channel() {
        let stable = "rustc 1.85.0 (4d91de4e4 2025-02-17)\nbinary: rustc\ncommit-hash: 4d91de4e4\ncommit-date: 2025-02-17\nhost: x86_64-unknown-linux-gnu\nrelease: 1.85.0\nLLVM version: 19.1.1\n";
        let verbose = parse_rustc_verbose(stable);
        assert_eq!(verbose.release.as_deref(), Some("1.85.0"));
        assert_eq!(verbose.host.as_deref(), Some("x86_64-unknown-linux-gnu"));
        assert_eq!(verbose.channel.as_deref(), Some("stable"));
        assert_eq!(verbose.commit_hash.as_deref(), Some("4d91de4e4"));
        assert_eq!(verbose.commit_date.as_deref(), Some("2025-02-17"));
        assert_eq!(verbose.llvm_version.as_deref(), Some("19.1.1"));

        let nightly = parse_rustc_verbose("release: 1.87.0-nightly\nhost: aarch64-apple-darwin\n");
        assert_eq!(nightly.channel.as_deref(), Some("nightly"));
        assert_eq!(nightly.release.as_deref(), Some("1.87.0-nightly"));
        assert!(parse_rustc_verbose("").release.is_none());
        assert!(parse_rustc_verbose("garbage").host.is_none());
        assert_eq!(channel_from_release("stable"), Some("stable".to_owned()));
        assert_eq!(channel_from_release("custom"), None);
    }

    #[test]
    fn parses_active_toolchain_and_lists() {
        let active = parse_active_toolchain("stable-x86_64-unknown-linux-gnu (default)\n")
            .expect("active toolchain");
        assert_eq!(active.name, "stable-x86_64-unknown-linux-gnu");
        assert_eq!(active.source, "default");
        let override_active = parse_active_toolchain(
            "1.85.0-x86_64-unknown-linux-gnu (directory override for '/tmp/x')",
        )
        .expect("override toolchain");
        assert_eq!(override_active.source, "override");
        let env_active =
            parse_active_toolchain("nightly (environment override by RUSTUP_TOOLCHAIN)")
                .expect("env toolchain");
        assert_eq!(env_active.source, "environment");
        assert!(parse_active_toolchain("no active toolchain").is_none());
        assert!(parse_active_toolchain("").is_none());

        let targets = parse_installed_list(
            "x86_64-unknown-linux-gnu\nwasm32-unknown-unknown\nx86_64-unknown-linux-gnu\n",
        );
        assert_eq!(
            targets,
            ["wasm32-unknown-unknown", "x86_64-unknown-linux-gnu"]
        );
        let components = parse_installed_list(
            "clippy-x86_64-unknown-linux-gnu (installed)\nrustfmt-x86_64-unknown-linux-gnu\n",
        );
        assert_eq!(
            components,
            [
                "clippy-x86_64-unknown-linux-gnu",
                "rustfmt-x86_64-unknown-linux-gnu"
            ]
        );
        assert!(parse_installed_list("  ").is_empty());
    }

    #[test]
    fn reads_project_toolchain_files_and_reports_invalid_ones() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (file, config, warning) = read_project_toolchain(temp.path());
        assert!(file.is_none());
        assert!(config.is_none());
        assert!(warning.is_none());

        std::fs::write(
            temp.path().join("rust-toolchain.toml"),
            "channel = \"beta\"\ncomponents = [\"clippy\"]\n",
        )
        .expect("write toolchain");
        let (file, config, warning) = read_project_toolchain(temp.path());
        assert_eq!(file, Some(temp.path().join("rust-toolchain.toml")));
        let config = config.expect("toolchain config");
        assert_eq!(config.channel.as_deref(), Some("beta"));
        assert_eq!(config.components, ["clippy"]);
        assert!(warning.is_none());

        let broken = tempfile::tempdir().expect("temp dir");
        std::fs::write(broken.path().join("rust-toolchain"), "# nothing\n").expect("write legacy");
        let (file, config, warning) = read_project_toolchain(broken.path());
        assert_eq!(file, Some(broken.path().join("rust-toolchain")));
        assert!(config.is_none());
        assert!(warning.is_some());
    }

    #[test]
    fn derives_expected_release_from_active_toolchain_names() {
        assert_eq!(
            expected_release_from_toolchain("1.85.0-x86_64-unknown-linux-gnu").as_deref(),
            Some("1.85.0")
        );
        assert_eq!(expected_release_from_toolchain("stable-x86_64"), None);
        assert_eq!(expected_release_from_toolchain("nightly"), None);
    }

    #[tokio::test]
    async fn probes_missing_and_failing_tools_without_panicking() {
        let temp = tempfile::tempdir().expect("temp dir");
        let missing = probe_tool(
            "missing",
            &temp.path().join("does-not-exist"),
            &["--version"],
            false,
            Some("install me"),
        )
        .await;
        assert_eq!(missing.status, ToolStatus::Missing);
        assert_eq!(missing.install_hint.as_deref(), Some("install me"));
        assert!(missing.path.is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let fake = temp.path().join("fake-tool");
            std::fs::write(&fake, "#!/bin/sh\necho 'fake 1.2.3'\n").expect("write script");
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
                .expect("make executable");
            let available = probe_tool("fake", &fake, &["--version"], true, None).await;
            assert_eq!(available.status, ToolStatus::Available);
            assert_eq!(available.version.as_deref(), Some("fake 1.2.3"));
            assert!(available.managed_by_rstx);
            assert!(available.available());

            let failing = temp.path().join("failing-tool");
            std::fs::write(&failing, "#!/bin/sh\necho 'boom' >&2\nexit 3\n")
                .expect("write failing script");
            std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755))
                .expect("make executable");
            let failed = probe_tool("failing", &failing, &["--version"], false, None).await;
            assert_eq!(failed.status, ToolStatus::Failed);
            assert!(failed.error.is_some());
            assert!(!failed.available());
        }
    }
}
