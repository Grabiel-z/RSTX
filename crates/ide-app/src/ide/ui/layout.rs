use super::*;
use gpui::Role;

pub(crate) const MENU_BAR_HEIGHT: f32 = 27.0;
pub(crate) const TOP_BAR_HEIGHT: f32 = 33.0;
pub(crate) const BOTTOM_PANEL_HEIGHT: f32 = 150.0;
pub(crate) const CARGO_CENTER_PANEL_HEIGHT: f32 = 340.0;
pub(crate) const INSPECTOR_PANEL_HEIGHT: f32 = 420.0;
pub(crate) const DEBUGGER_PANEL_HEIGHT: f32 = 330.0;
pub(crate) const SOURCE_CONTROL_PANEL_HEIGHT: f32 = 320.0;
pub(crate) const STATUS_BAR_HEIGHT: f32 = 22.0;
pub(crate) const EXPLORER_WIDTH: f32 = 220.0;
pub(crate) const EDITOR_TAB_STRIP_HEIGHT: f32 = 32.0;
pub(crate) const EDITOR_CONTENT_TOP_INSET: f32 = 1.0;
pub(crate) const HOVER_GAP: f32 = 6.0;
pub(crate) const HOVER_EDGE_MARGIN: f32 = 8.0;
pub(crate) const HOVER_POPUP_WIDTH: f32 = 520.0;
pub(crate) const HOVER_POPUP_MAX_HEIGHT: f32 = 340.0;

pub(crate) fn bottom_panel_height(ide: &RustIde) -> f32 {
    if !ide.ui.panel_open {
        0.0
    } else if matches!(
        ide.ui.panel_tab,
        PanelTab::CargoCenter | PanelTab::TestExplorer
    ) {
        CARGO_CENTER_PANEL_HEIGHT
    } else if ide.ui.panel_tab == PanelTab::Inspector {
        INSPECTOR_PANEL_HEIGHT
    } else if ide.ui.panel_tab == PanelTab::Debug {
        DEBUGGER_PANEL_HEIGHT
    } else if ide.ui.panel_tab == PanelTab::SourceControl {
        SOURCE_CONTROL_PANEL_HEIGHT
    } else {
        BOTTOM_PANEL_HEIGHT
    }
}

pub(crate) fn editor_left_inset(sidebar_open: bool) -> f32 {
    if sidebar_open { EXPLORER_WIDTH } else { 0.0 }
}

impl Render for RustIde {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ide_theme::from_name(&self.preferences.theme);
        div()
            .id("rstx-application")
            .role(Role::Application)
            .aria_label(self.preferences.i18n.t("a11y.application"))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ide, _, _, cx| {
                    if ide.ui.open_menu.is_some() {
                        ide.ui.open_menu = None;
                        ide.ui.open_submenu = None;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|ide, _, _, cx| ide.clear_hover(cx)))
            .child(main_area(self, window, cx))
            .child(completion_popup(self, cx))
            .child(path_completion_popup(self, cx))
            .child(quick_fixes_popup(self, cx))
            .child(rename_popup(self, cx))
            .child(menu_overlay(self, cx))
    }
}

pub(crate) fn main_area(
    ide: &mut RustIde,
    window: &mut Window,
    cx: &mut Context<RustIde>,
) -> impl IntoElement {
    let layout = div()
        .flex_1()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(menu_bar(ide, cx));
    let mut body = div().flex_1().flex().overflow_hidden();
    if ide.ui.sidebar_open {
        body = body.child(explorer(ide, cx));
    }
    let mut workspace = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(top_bar(ide, cx))
        .child(editor_tab_strip(ide, cx))
        .child(editor_area(ide, window, cx));
    workspace = workspace.child(bottom_panel(ide, window, cx));
    if ide.ui.status_bar_open {
        workspace = workspace.child(status_bar(ide, cx));
    }
    layout
        .child(body.child(workspace))
        .child(modal_overlay(ide, cx))
        .child(pending_close_overlay(ide, cx))
        .child(recovery_overlay(ide, cx))
}
