use super::*;

mod persistence;

pub(crate) use persistence::*;

pub(crate) const DEFAULT_FONT_FAMILY: &str = "DejaVu Sans Mono";

pub(crate) fn default_font_size() -> f32 {
    13.0
}

pub(crate) fn default_true() -> bool {
    true
}

/// Legacy preferences file (`settings.json`). It is only read to migrate old
/// installations into `config.toml`; RSTX no longer writes it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Preferences {
    #[serde(default = "default_font_size")]
    pub(crate) font_size: f32,
    #[serde(default = "default_true")]
    pub(crate) format_on_save: bool,
    #[serde(default = "default_true")]
    pub(crate) inlay_hints: bool,
    #[serde(default = "default_true")]
    pub(crate) save_all_on_build: bool,
    #[serde(default)]
    pub(crate) language: Language,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            font_size: default_font_size(),
            format_on_save: true,
            inlay_hints: true,
            save_all_on_build: true,
            language: Language::default(),
        }
    }
}

impl Preferences {
    pub(crate) fn into_config(self) -> Config {
        Config {
            font_size: self.font_size,
            format_on_save: self.format_on_save,
            inlay_hints: self.inlay_hints,
            save_all_on_build: self.save_all_on_build,
            language: self.language,
            ..Config::default()
        }
    }
}

/// Debug launch configuration persisted under `[debug]` in `config.toml`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct DebugConfig {
    pub(crate) package: String,
    pub(crate) binary: String,
    pub(crate) program_args: String,
    pub(crate) cargo_args: String,
    pub(crate) cwd: String,
    /// `KEY=VALUE` entries separated by `;` or newlines.
    pub(crate) env: String,
    pub(crate) inherit_env: bool,
    pub(crate) stop_on_entry: bool,
    pub(crate) profile: String,
}

impl Default for DebugConfig {
    fn default() -> Self {
        Self {
            package: String::new(),
            binary: String::new(),
            program_args: String::new(),
            cargo_args: String::new(),
            cwd: String::new(),
            env: String::new(),
            inherit_env: true,
            stop_on_entry: false,
            profile: "dev".to_owned(),
        }
    }
}

/// Single source of truth for user preferences (under the platform
/// configuration directory resolved by `ProjectDirs`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Config {
    pub(crate) font_family: String,
    pub(crate) font_size: f32,
    pub(crate) tab_size: usize,
    pub(crate) language: Language,
    pub(crate) theme: String,
    pub(crate) format_on_save: bool,
    pub(crate) show_minimap: bool,
    pub(crate) word_wrap: bool,
    pub(crate) inlay_hints: bool,
    pub(crate) save_all_on_build: bool,
    pub(crate) debug: DebugConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_family: DEFAULT_FONT_FAMILY.to_owned(),
            font_size: default_font_size(),
            tab_size: 4,
            language: Language::Es,
            theme: "one-dark-pro".to_owned(),
            format_on_save: true,
            show_minimap: false,
            word_wrap: false,
            inlay_hints: true,
            save_all_on_build: true,
            debug: DebugConfig::default(),
        }
    }
}

impl Config {
    /// Clamps out-of-range values and repairs missing identifiers.
    pub(crate) fn validate(mut self) -> Self {
        if self.font_family.trim().is_empty() {
            self.font_family = DEFAULT_FONT_FAMILY.to_owned();
        }
        if !self.font_size.is_finite() {
            self.font_size = default_font_size();
        }
        self.font_size = self.font_size.clamp(9.0, 32.0);
        self.tab_size = self.tab_size.clamp(1, 16);
        if self.theme.trim().is_empty() {
            self.theme = Config::default().theme;
        }
        self.debug.profile = self.debug.profile.trim().to_ascii_lowercase();
        if !matches!(self.debug.profile.as_str(), "dev" | "debug" | "release") {
            self.debug.profile = "dev".to_owned();
        }
        self
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SessionData {
    #[serde(default)]
    pub(crate) tabs: Vec<SessionTab>,
    #[serde(default)]
    pub(crate) active: Option<usize>,
    #[serde(default)]
    pub(crate) split_view: bool,
    #[serde(default)]
    pub(crate) split_active: bool,
    #[serde(default)]
    pub(crate) split_tab: Option<usize>,
    #[serde(default)]
    pub(crate) scroll_line: usize,
    #[serde(default)]
    pub(crate) split_scroll_line: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SessionTab {
    pub(crate) path: PathBuf,
    #[serde(default)]
    pub(crate) draft: Option<String>,
    #[serde(default)]
    pub(crate) cursors: Vec<usize>,
    #[serde(default)]
    pub(crate) primary_cursor: usize,
    #[serde(default)]
    pub(crate) scroll_line: usize,
}

impl RustIde {
    pub(crate) fn persist_preferences(&mut self) {
        let config = self.config_snapshot();
        let path = config_file_path();
        if save_config_to(&path, &config).is_ok() {
            self.preferences.config_modified = config_file_mtime(&path);
        }
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        let path = config_file_path();
        load_or_create_config(&path);
        self.cancel_search();
        self.ui.modal = None;
        self.open_file(path, cx);
    }

    pub(crate) fn config_snapshot(&self) -> Config {
        Config {
            font_family: self.preferences.font_family.clone(),
            font_size: self.preferences.font_size,
            tab_size: self.preferences.tab_size,
            language: self.preferences.i18n.language(),
            theme: self.preferences.theme.clone(),
            format_on_save: self.preferences.format_on_save,
            show_minimap: self.preferences.minimap_open,
            word_wrap: self.preferences.word_wrap,
            inlay_hints: self.preferences.inlay_hints_enabled,
            save_all_on_build: self.preferences.save_all_on_build,
            debug: self.preferences.debug_config.clone(),
        }
    }

    pub(crate) fn write_config(&mut self) {
        let config = self.config_snapshot();
        let path = config_file_path();
        if save_config_to(&path, &config).is_ok() {
            self.preferences.config_modified = config_file_mtime(&path);
        }
    }

    pub(crate) fn apply_config(&mut self, config: Config, cx: &mut Context<Self>) {
        let config = config.validate();
        self.preferences.font_family = config.font_family;
        self.preferences.font_size = config.font_size;
        self.preferences.tab_size = config.tab_size;
        self.preferences.theme = config.theme;
        self.preferences.format_on_save = config.format_on_save;
        self.preferences.minimap_open = config.show_minimap;
        self.preferences.inlay_hints_enabled = config.inlay_hints;
        self.preferences.save_all_on_build = config.save_all_on_build;
        self.preferences.debug_config = config.debug;
        if !self.active_safe_mode() {
            self.preferences.word_wrap = config.word_wrap;
        }
        self.preferences.i18n.set_language(config.language);
        self.refresh_hover_translation();
        self.language.last_inlay_window = None;
        self.language.pending_inlay_window = None;
        self.language.inlay_generation = self.language.inlay_generation.wrapping_add(1);
        self.editor.line_cache.borrow_mut().clear();
        self.preferences.config_modified = config_file_mtime(&config_file_path());
        self.ui.status = self.preferences.i18n.t("config.reloaded").to_owned();
        cx.notify();
    }

    pub(crate) fn open_config(&mut self, cx: &mut Context<Self>) {
        let path = config_file_path();
        load_or_create_config(&path);
        self.open_file(path, cx);
    }

    pub(crate) fn watch_config(&mut self, cx: &mut Context<Self>) {
        let path = config_file_path();
        let mut last = self.preferences.config_modified;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(600))
                    .await;
                let current = config_file_mtime(&path);
                if current.is_some() && current != last {
                    let config = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|text| toml::from_str::<Config>(&text).ok());
                    last = current;
                    if let Some(config) = config {
                        let updated = this
                            .update(cx, |ide, cx| {
                                ide.preferences.config_modified = current;
                                ide.apply_config(config, cx);
                            })
                            .is_ok();
                        if !updated {
                            break;
                        }
                    }
                }
            }
        })
        .detach();
    }

    pub(crate) fn change_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.preferences.font_size = (self.preferences.font_size + delta).clamp(9.0, 32.0);
        self.persist_preferences();
        self.ui.status = format!("Font size {:.0}px", self.preferences.font_size);
        cx.notify();
    }
}
