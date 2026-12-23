use super::*;

/// Effective user preferences loaded from `config.toml`.
pub(crate) struct PreferencesState {
    pub(crate) font_family: String,
    pub(crate) font_size: f32,
    pub(crate) tab_size: usize,
    pub(crate) theme: String,
    pub(crate) config_modified: Option<std::time::SystemTime>,
    pub(crate) save_all_on_build: bool,
    pub(crate) format_on_save: bool,
    pub(crate) inlay_hints_enabled: bool,
    pub(crate) minimap_open: bool,
    pub(crate) word_wrap: bool,
    pub(crate) debug_config: DebugConfig,
    pub(crate) i18n: I18n,
}

impl PreferencesState {
    pub(crate) fn from_config(
        config: Config,
        config_modified: Option<std::time::SystemTime>,
    ) -> Self {
        Self {
            font_family: config.font_family,
            font_size: config.font_size,
            tab_size: config.tab_size,
            theme: config.theme,
            config_modified,
            save_all_on_build: config.save_all_on_build,
            format_on_save: config.format_on_save,
            inlay_hints_enabled: config.inlay_hints,
            minimap_open: config.show_minimap,
            word_wrap: config.word_wrap,
            debug_config: config.debug,
            i18n: I18n::new(config.language),
        }
    }
}
