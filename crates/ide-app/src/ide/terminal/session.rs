use super::*;

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};

pub(crate) struct TerminalSession {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<std::sync::Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn Child + Send + Sync>,
    cols: u16,
    rows: u16,
    closed: bool,
}

impl TerminalSession {
    pub(crate) fn spawn(
        cwd: &Path,
        shell: &str,
        cols: u16,
        rows: u16,
    ) -> std::io::Result<(Self, tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>)> {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = portable_pty::native_pty_system()
            .openpty(size)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let mut command = CommandBuilder::new(shell);
        command.cwd(cwd);
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        drop(pair.slave);
        let master = pair.master;
        let mut reader = master
            .try_clone_reader()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let writer = master
            .take_writer()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        if sender.send(buffer[..count].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok((
            Self {
                master,
                writer: Arc::new(std::sync::Mutex::new(writer)),
                child,
                cols,
                rows,
                closed: false,
            },
            receiver,
        ))
    }

    pub(crate) fn write(&self, bytes: &[u8]) {
        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(20);
        let rows = rows.max(4);
        if self.cols == cols && self.rows == rows {
            return;
        }
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.cols = cols;
        self.rows = rows;
    }

    pub(crate) fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub(crate) fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    #[cfg(test)]
    pub(crate) fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.close();
    }
}
