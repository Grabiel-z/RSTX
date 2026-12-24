use super::*;

mod emulator;
mod session;

pub(crate) use emulator::*;
pub(crate) use session::*;

impl RustIde {
    pub(crate) fn toggle_terminal_panel(&mut self, cx: &mut Context<Self>) {
        if self.ui.panel_open && self.ui.panel_tab == PanelTab::Terminal && self.terminal.focused {
            self.ui.panel_open = false;
            self.terminal.focused = false;
        } else {
            self.open_terminal(cx);
            return;
        }
        cx.notify();
    }

    pub(crate) fn open_terminal(&mut self, cx: &mut Context<Self>) {
        self.start_terminal(cx);
        self.ui.panel_open = true;
        self.ui.panel_tab = PanelTab::Terminal;
        self.terminal.focused = true;
        self.language.rename_prompt = None;
        self.language.completions.clear();
        self.language.quick_fixes.clear();
        cx.notify();
    }

    pub(crate) fn start_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal.session.is_some() {
            return;
        }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_owned());
        let (session, mut receiver) =
            match TerminalSession::spawn(&self.workspace.root, &shell, 100, 24) {
                Ok(created) => created,
                Err(error) => {
                    self.terminal.running = false;
                    self.ui.status = format!("Terminal failed: {error}");
                    return;
                }
            };
        self.terminal.session = Some(session);
        self.terminal.output = TerminalEmulator::new(100, 24);
        self.terminal.running = true;
        self.terminal.generation = self.terminal.generation.wrapping_add(1);
        let generation = self.terminal.generation;
        cx.spawn(async move |this, cx| {
            while let Some(chunk) = receiver.recv().await {
                this.update(cx, |ide, cx| {
                    if ide.terminal.generation != generation {
                        return;
                    }
                    ide.terminal.output.process(&chunk);
                    cx.notify();
                })
                .ok();
            }
            this.update(cx, |ide, cx| {
                if ide.terminal.generation != generation {
                    return;
                }
                ide.terminal.running = false;
                ide.terminal.session = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
        self.ui.status = "Terminal started".to_owned();
        cx.notify();
    }

    pub(crate) fn terminal_rows(&self) -> Vec<TerminalRow> {
        let theme = ide_theme::from_name(&self.preferences.theme);
        self.terminal.output.rows(&theme)
    }

    pub(crate) fn send_terminal_key(&mut self, event: &KeyDownEvent) {
        let key = event.keystroke.key.as_str();
        let command = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let bytes = if command {
            match key.to_ascii_lowercase().as_str() {
                "c" => vec![0x03],
                "d" => vec![0x04],
                "z" => vec![0x1a],
                "l" => vec![0x0c],
                _ => event
                    .keystroke
                    .key_char
                    .as_deref()
                    .map_or_else(Vec::new, |text| text.as_bytes().to_vec()),
            }
        } else {
            match key {
                "enter" => b"\r".to_vec(),
                "backspace" => vec![0x7f],
                "tab" => b"\t".to_vec(),
                "escape" => vec![0x1b],
                "up" => b"\x1b[A".to_vec(),
                "down" => b"\x1b[B".to_vec(),
                "right" => b"\x1b[C".to_vec(),
                "left" => b"\x1b[D".to_vec(),
                "home" => b"\x1b[H".to_vec(),
                "end" => b"\x1b[F".to_vec(),
                "delete" => b"\x1b[3~".to_vec(),
                _ => event
                    .keystroke
                    .key_char
                    .as_deref()
                    .map_or_else(Vec::new, |text| text.as_bytes().to_vec()),
            }
        };
        if bytes.is_empty() {
            return;
        }
        if let Some(session) = &self.terminal.session {
            session.write(&bytes);
        }
    }

    pub(crate) fn resize_terminal(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(20);
        let rows = rows.max(4);
        self.terminal.output.resize(cols, rows);
        if let Some(session) = self.terminal.session.as_mut() {
            session.resize(cols, rows);
        }
    }

    /// Current terminal geometry, from the PTY when alive or the screen otherwise.
    pub(crate) fn terminal_size(&self) -> (u16, u16) {
        self.terminal
            .session
            .as_ref()
            .map_or_else(|| self.terminal.output.size(), TerminalSession::size)
    }

    /// Stops the shell and clears the screen; the reader task is fenced by the
    /// generation counter so it cannot clobber a newer session.
    #[allow(dead_code)]
    pub(crate) fn stop_terminal(&mut self, cx: &mut Context<Self>) {
        self.terminal.generation = self.terminal.generation.wrapping_add(1);
        self.terminal.session = None;
        self.terminal.output = TerminalEmulator::new(100, 24);
        self.terminal.running = false;
        cx.notify();
    }

    /// Restarts the shell when the workspace root changes, so the terminal
    /// never keeps operating on the previous project directory.
    #[allow(dead_code)]
    pub(crate) fn restart_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal.session.is_some() || self.terminal.running {
            self.stop_terminal(cx);
        }
        if self.ui.panel_open && self.ui.panel_tab == PanelTab::Terminal {
            self.start_terminal(cx);
        }
    }
}
