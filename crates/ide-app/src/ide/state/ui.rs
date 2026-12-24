use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MenuId {
    File,
    Edit,
    Selection,
    Find,
    View,
    Goto,
    Tools,
    Project,
    Preferences,
    Help,
}

impl MenuId {
    pub(crate) fn label(self, i18n: &I18n) -> &str {
        i18n.t(match self {
            MenuId::File => "menu.file",
            MenuId::Edit => "menu.edit",
            MenuId::Selection => "menu.selection",
            MenuId::Find => "menu.find",
            MenuId::View => "menu.view",
            MenuId::Goto => "menu.goto",
            MenuId::Tools => "menu.tools",
            MenuId::Project => "menu.project",
            MenuId::Preferences => "menu.preferences",
            MenuId::Help => "menu.help",
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) enum MenuAction {
    Named(&'static str),
    OpenRecent(usize),
}

pub(crate) const MENU_IDS: &[MenuId] = &[
    MenuId::File,
    MenuId::Edit,
    MenuId::Selection,
    MenuId::Find,
    MenuId::View,
    MenuId::Goto,
    MenuId::Tools,
    MenuId::Project,
    MenuId::Preferences,
    MenuId::Help,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Modal {
    QuickOpen,
    Find,
    Search,
    Replace,
    Commands,
    GotoSymbol,
    GotoLine,
    Status,
    Shortcuts,
    About,
    WorkspaceSymbols,
    NavigationPicker,
    CallHierarchy,
    CodeView,
}

impl Modal {
    pub(crate) fn accepts_text(self) -> bool {
        matches!(
            self,
            Modal::QuickOpen
                | Modal::Find
                | Modal::Search
                | Modal::Replace
                | Modal::Commands
                | Modal::GotoSymbol
                | Modal::GotoLine
                | Modal::WorkspaceSymbols
        )
    }
}

/// Read-only overlay content used for macro expansions and error explanations.
#[derive(Clone, Debug)]
pub(crate) struct CodeView {
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) code: String,
    pub(crate) language: SourceLanguage,
    pub(crate) copyable: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum PanelTab {
    #[default]
    Output,
    Problems,
    Debug,
    Terminal,
    CargoCenter,
    TestExplorer,
    Inspector,
    SourceControl,
    LspLogs,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PanelInput {
    CargoArgs,
    TestFilter,
    InspectorSearch,
    GitCommitMessage,
    GitBranchName,
    DebugConsole,
    DebugWatchInput,
    DebugPackage,
    DebugBinary,
    DebugProgramArgs,
    DebugCargoArgs,
    DebugCwd,
    DebugEnv,
    BreakpointCondition,
    BreakpointHit,
    BreakpointLog,
}

/// UI-only state: modals, menus, panels, layout flags and status message.
pub(crate) struct UiState {
    pub(crate) modal: Option<Modal>,
    pub(crate) query: String,
    pub(crate) command_index: usize,
    pub(crate) modal_lines: Vec<String>,
    pub(crate) code_view: Option<CodeView>,
    pub(crate) navigation_picker: Vec<ide_lsp::NavigationTarget>,
    pub(crate) navigation_title: String,
    pub(crate) open_menu: Option<MenuId>,
    pub(crate) open_submenu: Option<&'static str>,
    pub(crate) sidebar_open: bool,
    pub(crate) toolbar_collapsed: bool,
    pub(crate) status_bar_open: bool,
    pub(crate) panel_open: bool,
    pub(crate) panel_tab: PanelTab,
    pub(crate) panel_input: Option<PanelInput>,
    pub(crate) status: String,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            modal: None,
            query: String::new(),
            command_index: 0,
            modal_lines: Vec::new(),
            code_view: None,
            navigation_picker: Vec::new(),
            navigation_title: String::new(),
            open_menu: None,
            open_submenu: None,
            sidebar_open: true,
            toolbar_collapsed: false,
            status_bar_open: true,
            panel_open: false,
            panel_tab: PanelTab::Output,
            panel_input: None,
            status: "Loading workspace…".to_owned(),
        }
    }
}
