use std::io;

use tipple_term::Terminal;

pub fn restore_terminal() {
    let mut out = io::stdout();
    let _ = tipple_term::write_leave(&mut out);
}

pub struct TerminalGuard {
    terminal: Option<Terminal>,
}

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        Ok(Self {
            terminal: Some(Terminal::enter()?),
        })
    }

    pub fn restore(&mut self) {
        if let Some(mut terminal) = self.terminal.take() {
            let _ = terminal.restore();
        }
    }

    pub fn resume(&mut self) -> io::Result<()> {
        if self.terminal.is_none() {
            self.terminal = Some(Terminal::enter()?);
        }
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}
