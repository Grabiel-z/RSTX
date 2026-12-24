use super::*;

/// Terminal-owned state: PTY session, VT screen and input focus.
#[derive(Default)]
pub(crate) struct TerminalState {
    pub(crate) session: Option<TerminalSession>,
    pub(crate) output: TerminalEmulator,
    pub(crate) focused: bool,
    pub(crate) running: bool,
    /// Fences reader tasks: an old task can never overwrite a newer session.
    pub(crate) generation: u64,
}
