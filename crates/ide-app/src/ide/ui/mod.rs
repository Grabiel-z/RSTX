use super::*;

mod cargo_center;
mod debug_panel;
mod inspector;
mod layout;
mod menu;
mod palette;
mod panels;
mod source_control;
mod status_bar;
mod test_explorer;

pub(crate) use cargo_center::*;
pub(crate) use debug_panel::*;
pub(crate) use inspector::*;
pub(crate) use layout::*;
pub(crate) use menu::*;
pub(crate) use palette::*;
pub(crate) use panels::*;
pub(crate) use source_control::*;
pub(crate) use status_bar::*;
pub(crate) use test_explorer::*;

impl RustIde {
    pub(crate) fn show_toolchain_status(&mut self, cx: &mut Context<Self>) {
        let available = self.preferences.i18n.t("toolchain.available").to_owned();
        let not_installed = self
            .preferences
            .i18n
            .t("toolchain.not_installed")
            .to_owned();
        let installed = self.preferences.i18n.t("toolchain.installed").to_owned();
        let unavailable = self.preferences.i18n.t("toolchain.unavailable").to_owned();
        let analyzer = self.build.toolchain.rust_analyzer_path();
        let analyzer_line = if analyzer.is_file() {
            command_version(&analyzer, &["--version"]).unwrap_or(available)
        } else {
            not_installed.clone()
        };
        let adapter = self
            .build
            .toolchain
            .bin
            .join("codelldb")
            .join("adapter")
            .join(if cfg!(windows) {
                "codelldb.exe"
            } else {
                "codelldb"
            });
        let lldb_line = if adapter.is_file() {
            installed
        } else {
            not_installed
        };
        let cargo_line =
            command_version(Path::new("cargo"), &["--version"]).unwrap_or(unavailable.clone());
        let rustc_line = command_version(Path::new("rustc"), &["--version"]).unwrap_or(unavailable);
        let data_dir_label = self.preferences.i18n.t("toolchain.data_dir").to_owned();
        self.ui.modal_lines = vec![
            format!("rust-analyzer: {analyzer_line}"),
            format!("CodeLLDB: {lldb_line}"),
            format!("cargo: {cargo_line}"),
            format!("rustc: {rustc_line}"),
            format!("{data_dir_label}: {}", self.build.toolchain.root.display()),
        ];
        self.ui.modal = Some(Modal::Status);
        self.ui.query.clear();
        cx.notify();
    }

    pub(crate) fn show_keyboard_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.ui.modal_lines = KEYBOARD_SHORTCUTS
            .iter()
            .map(|shortcut| {
                let keys = display_shortcut(shortcut.keys);
                format!("{keys:<20} {}", self.preferences.i18n.t(shortcut.label))
            })
            .collect();
        self.ui.modal = Some(Modal::Shortcuts);
        self.ui.query.clear();
        cx.notify();
    }

    pub(crate) fn show_about(&mut self, cx: &mut Context<Self>) {
        self.ui.modal_lines = vec![
            format!("RSTX (Rust Text) {}", env!("CARGO_PKG_VERSION")),
            self.preferences.i18n.t("about.line1").to_owned(),
            self.preferences.i18n.t("about.line2").to_owned(),
            self.preferences.i18n.t("about.line3").to_owned(),
            self.preferences.i18n.t("about.line4").to_owned(),
        ];
        self.ui.modal = Some(Modal::About);
        self.ui.query.clear();
        cx.notify();
    }
}
