use gpui::{Font, FontWeight, TextRun, rgb};
use ide_theme::Theme;

const SCROLLBACK_LINES: usize = 1000;

/// One styled cell run inside a terminal row.
pub(crate) struct TerminalRun {
    pub(crate) text: String,
    pub(crate) fg: gpui::Rgba,
    pub(crate) bold: bool,
}

/// One visible terminal row.
pub(crate) struct TerminalRow {
    pub(crate) runs: Vec<TerminalRun>,
    pub(crate) text: String,
}

/// VT-compatible terminal screen backed by the maintained `vt100` emulator.
pub(crate) struct TerminalEmulator {
    parser: vt100::Parser,
    cols: u16,
    rows: u16,
}

impl Default for TerminalEmulator {
    fn default() -> Self {
        Self::new(100, 24)
    }
}

impl TerminalEmulator {
    pub(crate) fn new(cols: u16, rows: u16) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let cols_nonzero = std::num::NonZeroU16::new(cols).expect("cols is at least 2");
        let rows_nonzero = std::num::NonZeroU16::new(rows).expect("rows is at least 1");
        Self {
            parser: vt100::Parser::new(rows_nonzero, cols_nonzero, SCROLLBACK_LINES),
            cols,
            rows,
        }
    }

    pub(crate) fn process(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if self.cols == cols && self.rows == rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        let cols = std::num::NonZeroU16::new(cols).expect("cols is at least 2");
        let rows = std::num::NonZeroU16::new(rows).expect("rows is at least 1");
        self.parser.set_size(rows, cols);
    }

    pub(crate) fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// Number of rows currently stored in scrollback history.
    #[cfg(test)]
    pub(crate) fn history_len(&self) -> usize {
        self.parser.screen().scrollback_len()
    }

    /// Plain text of the visible screen, including scrollback history.
    #[cfg(test)]
    pub(crate) fn plain_text(&self) -> String {
        let screen = self.parser.screen();
        let mut output = screen.contents();
        if screen.scrollback() > 0 {
            output = screen.contents();
        }
        output
    }

    /// Visible rows with ANSI foreground colors and cursor styling.
    pub(crate) fn rows(&self, theme: &Theme) -> Vec<TerminalRow> {
        let screen = self.parser.screen();
        let (cursor_row, cursor_col) = screen.cursor_position();
        let mut rows = Vec::with_capacity(self.rows as usize);
        for row_index in 0..self.rows {
            let mut runs: Vec<TerminalRun> = Vec::new();
            let mut text = String::new();
            let mut current: Option<TerminalRun> = None;
            for col_index in 0..self.cols {
                let Some(cell) = screen.cell(row_index, col_index) else {
                    continue;
                };
                let raw = if cell.contents().is_empty() {
                    " "
                } else {
                    cell.contents()
                };
                let mut fg = color_to_rgba(cell.fgcolor(), theme);
                let mut bold = cell.bold();
                if cell.inverse() {
                    fg = color_to_rgba(cell.bgcolor(), theme);
                    bold = !bold;
                }
                if row_index == cursor_row && col_index == cursor_col {
                    let cursor = rgb(0x528bff);
                    if current
                        .as_ref()
                        .is_some_and(|run| run.fg != cursor && run.text.ends_with(' '))
                    {
                        // The cursor sits on a blank cell already appended.
                    }
                    if let Some(run) = current.as_mut()
                        && run.fg == cursor
                    {
                        run.text.push_str(raw);
                        text.push_str(raw);
                        continue;
                    }
                    if let Some(run) = current.take() {
                        runs.push(run);
                    }
                    current = Some(TerminalRun {
                        text: raw.to_owned(),
                        fg: cursor,
                        bold: true,
                    });
                    text.push_str(raw);
                    continue;
                }
                if let Some(run) = current.as_mut()
                    && run.fg == fg
                    && run.bold == bold
                {
                    run.text.push_str(raw);
                    text.push_str(raw);
                    continue;
                }
                if let Some(run) = current.take() {
                    runs.push(run);
                }
                current = Some(TerminalRun {
                    text: raw.to_owned(),
                    fg,
                    bold,
                });
                text.push_str(raw);
            }
            if let Some(run) = current {
                runs.push(run);
            }
            rows.push(TerminalRow { runs, text });
        }
        rows
    }
}

fn color_to_rgba(color: vt100::Color, theme: &Theme) -> gpui::Rgba {
    match color {
        vt100::Color::Default => rgb(theme.foreground),
        vt100::Color::Idx(index) => palette_color(index),
        vt100::Color::Rgb(red, green, blue) => {
            rgb((u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue))
        }
    }
}

fn palette_color(index: u8) -> gpui::Rgba {
    const ANSI: [u32; 16] = [
        0x1b1f24, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xc8ccd4, 0x5c6370,
        0xff7b86, 0xb5e890, 0xffd68a, 0x82c2ff, 0xdc9bef, 0x7fd6e1, 0xffffff,
    ];
    if (index as usize) < ANSI.len() {
        return rgb(ANSI[index as usize]);
    }
    if index >= 232 {
        let level = u32::from(index - 232) * 10 + 8;
        return rgb((level << 16) | (level << 8) | level);
    }
    let value = index - 16;
    let red = cube_level(value / 36);
    let green = cube_level((value / 6) % 6);
    let blue = cube_level(value % 6);
    rgb((red << 16) | (green << 8) | blue)
}

fn cube_level(value: u8) -> u32 {
    if value == 0 {
        0
    } else {
        u32::from(value) * 40 + 55
    }
}

/// Converts terminal rows into GPUI text runs for a fixed monospace font.
pub(crate) fn terminal_text_runs(row: &TerminalRow, font: &Font) -> Vec<TextRun> {
    row.runs
        .iter()
        .map(|run| TextRun {
            len: run.text.len(),
            font: Font {
                weight: if run.bold {
                    FontWeight::BOLD
                } else {
                    font.weight
                },
                ..font.clone()
            },
            color: run.fg.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect()
}
