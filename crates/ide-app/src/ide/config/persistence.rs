use super::*;

pub(crate) fn rstx_data_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("rstx")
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
    }
    let text = serde_json::to_string_pretty(session)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    ide_editor::write_file_atomic(path, &text)
}

pub(crate) fn load_session_from(path: &Path) -> Option<SessionData> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub(crate) fn config_file_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("rstx")
        .join("config.toml")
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
        }
        let _ = ide_editor::write_file_atomic(path, &default_config_text());
        return Config::default();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::default();
    };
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
    }
    let body =
        toml::to_string_pretty(config).map_err(|error| std::io::Error::other(error.to_string()))?;
    ide_editor::write_file_atomic(path, &format!("# RSTX (Rust Text) configuration\n{body}"))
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
        let _ = ide_editor::write_file_atomic(&root.join("recent.json"), &text);
    }
}
