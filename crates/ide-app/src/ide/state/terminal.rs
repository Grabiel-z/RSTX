use super::*;

/// Terminal-owned state: PTY session, VT screen and input focus.
#[derive(Default)]
pub(crate) struct TerminalState {
    pub(crate) session: Option<TerminalSession>,
    pub(crate) output: TerminalEmulator,
    pub(crate) focused: bool,
    pub(crate) running: bool,
}
