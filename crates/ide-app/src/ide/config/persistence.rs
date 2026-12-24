use super::*;

fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("org", "RustlangIDE", "RustlangIDE")
}

/// Unified application data root, shared with the toolchain manager so every
/// component writes under one directory tree.
pub(crate) fn rstx_data_dir() -> PathBuf {
    project_dirs()
        .map(|dirs| dirs.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Copies data written by older versions into the unified directories.
/// Existing destinations always win and nothing is deleted.
pub(crate) fn migrate_legacy_paths() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    migrate_legacy_paths_from(
        &home.join(".local").join("share").join("rstx"),
        &home.join(".config").join("rstx").join("config.toml"),
        &rstx_data_dir(),
        &config_file_path(),
    );
}

pub(crate) fn migrate_legacy_paths_from(
    legacy_data: &Path,
    legacy_config: &Path,
    data: &Path,
    config: &Path,
) {
    for name in ["session.json", "recent.json", "session-migration-v1"] {
        copy_if_missing(&legacy_data.join(name), &data.join(name));
    }
    if let Ok(entries) = std::fs::read_dir(legacy_data.join("sessions")) {
        for entry in entries.flatten() {
            if entry.path().is_file() {
                copy_if_missing(
                    &entry.path(),
                    &data.join("sessions").join(entry.file_name()),
                );
            }
        }
    }
    copy_if_missing(legacy_config, config);
}

fn copy_if_missing(source: &Path, destination: &Path) {
    if destination.exists() || !source.is_file() {
        return;
    }
    if let Some(parent) = destination.parent() {
        let _ = std::fs::create_dir_all(parent);
        restrict_permissions(parent, 0o700);
    }
    if std::fs::copy(source, destination).is_ok() {
        restrict_permissions(destination, 0o600);
    }
}

/// Restricts permissions on private state. No-op outside Unix.
fn restrict_permissions(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

pub(crate) fn session_file_path() -> PathBuf {
    rstx_data_dir().join("session.json")
}

pub(crate) fn session_file_path_for(root: &Path) -> PathBuf {
    // FNV-1a keeps the filename deterministic across runs and toolchain versions.
    let normalized_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut hash = 0xcbf29ce484222325u64;
    for byte in normalized_root.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    rstx_data_dir()
        .join("sessions")
        .join(format!("{hash:016x}.json"))
}

pub(crate) fn session_migration_marker_path() -> PathBuf {
    rstx_data_dir().join("session-migration-v1")
}

pub(crate) fn save_session_to(path: &Path, session: &SessionData) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        restrict_permissions(parent, 0o700);
    }
    let text = serde_json::to_string_pretty(session)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    ide_editor::write_file_atomic(path, &text)?;
    restrict_permissions(path, 0o600);
    Ok(())
}

pub(crate) fn load_session_from(path: &Path) -> Option<SessionData> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub(crate) fn config_file_path() -> PathBuf {
    project_dirs()
        .map(|dirs| dirs.config_dir().join("config.toml"))
        .unwrap_or_else(|| PathBuf::from("config.toml"))
}

pub(crate) fn default_config_text() -> String {
    let body = toml::to_string_pretty(&Config::default()).unwrap_or_default();
    format!("# RSTX (Rust Text) configuration\n{body}")
}

/// Loads `config.toml`, creating it with defaults when absent. Unknown fields
/// are ignored by serde, missing fields use defaults, and invalid TOML falls
/// back to defaults without overwriting the user's file.
pub(crate) fn load_or_create_config(path: &Path) -> Config {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
            restrict_permissions(parent, 0o700);
        }
        let _ = ide_editor::write_file_atomic(path, &default_config_text());
        restrict_permissions(path, 0o600);
        return Config::default();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::default();
    };
    restrict_permissions(path, 0o600);
    toml::from_str::<Config>(&text)
        .map(Config::validate)
        .unwrap_or_default()
}

/// Migrates legacy `settings.json` into `config.toml` once, without deleting
/// the old file.
///
/// If `config.toml` does not exist yet, the legacy values become the new
/// configuration. If `config.toml` already exists, its values always win and
/// only keys that are absent from it are filled from `settings.json` (old
/// versions stored `inlay_hints` and `save_all_on_build` only in the JSON file).
pub(crate) fn migrate_legacy_preferences(config_path: &Path, legacy_path: &Path) {
    if !legacy_path.exists() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(legacy_path) else {
        return;
    };
    let Ok(preferences) = serde_json::from_str::<Preferences>(&text) else {
        return;
    };
    if !config_path.exists() {
        let _ = save_config_to(config_path, &preferences.into_config());
        return;
    }
    let Ok(config_text) = std::fs::read_to_string(config_path) else {
        return;
    };
    let Ok(parsed) = toml::from_str::<toml::Value>(&config_text) else {
        return;
    };
    let Some(table) = parsed.as_table() else {
        return;
    };
    let Ok(mut config) = toml::from_str::<Config>(&config_text) else {
        return;
    };
    let mut changed = false;
    if !table.contains_key("font_size") {
        config.font_size = preferences.font_size;
        changed = true;
    }
    if !table.contains_key("format_on_save") {
        config.format_on_save = preferences.format_on_save;
        changed = true;
    }
    if !table.contains_key("inlay_hints") {
        config.inlay_hints = preferences.inlay_hints;
        changed = true;
    }
    if !table.contains_key("save_all_on_build") {
        config.save_all_on_build = preferences.save_all_on_build;
        changed = true;
    }
    if !table.contains_key("language") {
        config.language = preferences.language;
        changed = true;
    }
    if changed {
        let _ = save_config_to(config_path, &config.validate());
    }
}

/// Loads user configuration and migrates `settings.json` from the legacy
/// application data directory (`DataDirectories::root`) when present.
pub(crate) fn load_user_config(legacy_root: &Path) -> Config {
    let path = config_file_path();
    let legacy = legacy_root.join("settings.json");
    migrate_legacy_preferences(&path, &legacy);
    load_or_create_config(&path)
}

pub(crate) fn save_config_to(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        restrict_permissions(parent, 0o700);
    }
    let body =
        toml::to_string_pretty(config).map_err(|error| std::io::Error::other(error.to_string()))?;
    ide_editor::write_file_atomic(path, &format!("# RSTX (Rust Text) configuration\n{body}"))?;
    restrict_permissions(path, 0o600);
    Ok(())
}

pub(crate) fn config_file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

pub(crate) fn load_recent(root: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(root.join("recent.json")) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub(crate) fn save_recent(root: &Path, items: &[PathBuf]) {
    if let Ok(text) = serde_json::to_string_pretty(items) {
        let _ = std::fs::create_dir_all(root);
        restrict_permissions(root, 0o700);
        if ide_editor::write_file_atomic(&root.join("recent.json"), &text).is_ok() {
            restrict_permissions(&root.join("recent.json"), 0o600);
        }
    }
}

fn trusted_workspaces_path() -> PathBuf {
    rstx_data_dir().join("trusted-workspaces.json")
}

fn workspace_key(root: &Path) -> PathBuf {
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}

fn load_trusted_workspaces(path: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn is_workspace_trusted_in(path: &Path, root: &Path) -> bool {
    let key = workspace_key(root);
    load_trusted_workspaces(path)
        .iter()
        .any(|workspace| workspace_key(workspace) == key)
}

pub(crate) fn is_workspace_trusted(root: &Path) -> bool {
    is_workspace_trusted_in(&trusted_workspaces_path(), root)
}

fn set_workspace_trusted_in(path: &Path, root: &Path, trusted: bool) {
    let key = workspace_key(root);
    let mut workspaces = load_trusted_workspaces(path);
    workspaces.retain(|workspace| workspace_key(workspace) != key);
    if trusted {
        workspaces.push(key);
    }
    let Ok(text) = serde_json::to_string_pretty(&workspaces) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
        restrict_permissions(parent, 0o700);
    }
    if ide_editor::write_file_atomic(path, &text).is_ok() {
        restrict_permissions(path, 0o600);
    }
}

pub(crate) fn set_workspace_trusted(root: &Path, trusted: bool) {
    set_workspace_trusted_in(&trusted_workspaces_path(), root, trusted);
}

#[cfg(test)]
mod tests {
    use super::{
        RecoverySnapshot, clear_recovery_snapshots, is_workspace_trusted_in,
        load_recovery_snapshots, load_trusted_workspaces, save_recovery_snapshots,
        set_workspace_trusted_in,
    };

    #[test]
    fn workspace_trust_is_persisted_per_canonical_path() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rstx-trust-{}-{nonce}", std::process::id()));
        let workspace = root.join("workspace");
        let other = root.join("other");
        std::fs::create_dir_all(&workspace).expect("workspace");
        std::fs::create_dir_all(&other).expect("other");
        let store = root.join("trusted-workspaces.json");

        assert!(!is_workspace_trusted_in(&store, &workspace));
        set_workspace_trusted_in(&store, &workspace, true);
        assert!(is_workspace_trusted_in(&store, &workspace));
        assert!(!is_workspace_trusted_in(&store, &other));
        // The same directory spelled differently matches after canonicalization.
        assert!(is_workspace_trusted_in(&store, &workspace.join(".")));

        set_workspace_trusted_in(&store, &workspace, false);
        assert!(!is_workspace_trusted_in(&store, &workspace));
        assert_eq!(
            load_trusted_workspaces(&store),
            Vec::<std::path::PathBuf>::new()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            set_workspace_trusted_in(&store, &workspace, true);
            let mode = std::fs::metadata(&store)
                .expect("trust store metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "trust store must be private");
        }
        std::fs::remove_dir_all(&root).expect("remove trust root");
    }

    #[test]
    fn recovery_snapshots_round_trip() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("rstx-recovery-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&root).expect("recovery root");
        let file = root.join("a.rs");
        let snapshots = vec![RecoverySnapshot {
            path: file.clone(),
            text: "fn main() {}".to_owned(),
            revision: 7,
            saved_at: 42,
        }];
        save_recovery_snapshots(&root, &snapshots).expect("save snapshots");
        let loaded = load_recovery_snapshots(&root).expect("load snapshots");
        assert_eq!(loaded, snapshots);
        // Empty save clears the file.
        save_recovery_snapshots(&root, &[]).expect("clear via empty");
        assert!(load_recovery_snapshots(&root).is_none());
        // clear_recovery_snapshots is idempotent.
        clear_recovery_snapshots(&root);
        assert!(load_recovery_snapshots(&root).is_none());

        // A corrupt snapshot file is treated as "no recovery".
        let corrupt = recovery_file_path(&root);
        std::fs::create_dir_all(corrupt.parent().expect("recovery dir")).expect("recovery dir");
        std::fs::write(&corrupt, "{not json").expect("corrupt snapshot");
        assert!(load_recovery_snapshots(&root).is_none());

        // An incomplete snapshot (missing required fields) is rejected.
        std::fs::write(&corrupt, r#"[{"path":"/tmp/a.rs"}]"#).expect("incomplete snapshot");
        assert!(load_recovery_snapshots(&root).is_none());

        // A snapshot whose file changed externally must not overwrite the disk file.
        let conflict_root = root.join("conflict");
        std::fs::create_dir_all(&conflict_root).expect("conflict root");
        let conflict_file = conflict_root.join("a.rs");
        std::fs::write(&conflict_file, "original").expect("original");
        let snapshot = RecoverySnapshot {
            path: conflict_file.clone(),
            text: "recovered".to_owned(),
            revision: 1,
            saved_at: 1,
        };
        save_recovery_snapshots(&conflict_root, std::slice::from_ref(&snapshot))
            .expect("save conflict snapshot");
        // Simulate an external edit: mtime changes.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&conflict_file, "external").expect("external");
        // The snapshot still loads (conflict detection happens at restore time).
        let loaded = load_recovery_snapshots(&conflict_root).expect("load");
        assert_eq!(loaded[0].text, "recovered");
        // The disk file must remain untouched by load (no write happens here).
        assert_eq!(std::fs::read_to_string(&conflict_file).expect("disk"), "external");

        std::fs::remove_dir_all(&root).expect("remove recovery root");
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RecoverySnapshot {
    pub path: PathBuf,
    pub text: String,
    pub revision: u64,
    pub saved_at: u64,
}

fn recovery_hash(root: &Path) -> u64 {
    let normalized = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut hash = 0xcbf29ce484222325u64;
    for byte in normalized.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(crate) fn recovery_dir() -> PathBuf {
    rstx_data_dir().join("recovery")
}

pub(crate) fn recovery_file_path(root: &Path) -> PathBuf {
    recovery_dir().join(format!("{:016x}.json", recovery_hash(root)))
}

pub(crate) fn save_recovery_snapshots(
    root: &Path,
    snapshots: &[RecoverySnapshot],
) -> std::io::Result<()> {
    let path = recovery_file_path(root);
    if snapshots.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        restrict_permissions(parent, 0o700);
    }
    let text = serde_json::to_string_pretty(snapshots)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    ide_editor::write_file_atomic(&path, &text)?;
    restrict_permissions(&path, 0o600);
    Ok(())
}

pub(crate) fn load_recovery_snapshots(root: &Path) -> Option<Vec<RecoverySnapshot>> {
    let path = recovery_file_path(root);
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub(crate) fn clear_recovery_snapshots(root: &Path) {
    let _ = std::fs::remove_file(recovery_file_path(root));
}
