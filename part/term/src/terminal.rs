use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::sync::{Mutex, Once};

pub const ENTER_ALTERNATE_SCREEN: &str = "\x1b[?1049h";
pub const LEAVE_ALTERNATE_SCREEN: &str = "\x1b[?1049l";
pub const HIDE_CURSOR: &str = "\x1b[?25l";
pub const SHOW_CURSOR: &str = "\x1b[?25h";
pub const ENABLE_MOUSE: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h";
pub const DISABLE_MOUSE: &str = "\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
pub const ENABLE_BRACKETED_PASTE: &str = "\x1b[?2004h";
pub const DISABLE_BRACKETED_PASTE: &str = "\x1b[?2004l";

static ORIGINAL_TERMIOS: Mutex<Option<libc::termios>> = Mutex::new(None);
static PANIC_HOOK: Once = Once::new();

pub fn terminal_size() -> io::Result<(u16, u16)> {
    let mut size = unsafe { std::mem::zeroed::<libc::winsize>() };
    let result = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((size.ws_col.max(1), size.ws_row.max(1)))
}

pub fn write_enter<W: Write>(out: &mut W) -> io::Result<()> {
    out.write_all(ENTER_ALTERNATE_SCREEN.as_bytes())?;
    out.write_all(ENABLE_BRACKETED_PASTE.as_bytes())?;
    out.write_all(ENABLE_MOUSE.as_bytes())?;
    out.write_all(HIDE_CURSOR.as_bytes())?;
    out.flush()
}

pub fn write_leave<W: Write>(out: &mut W) -> io::Result<()> {
    out.write_all(SHOW_CURSOR.as_bytes())?;
    out.write_all(DISABLE_MOUSE.as_bytes())?;
    out.write_all(DISABLE_BRACKETED_PASTE.as_bytes())?;
    out.write_all(LEAVE_ALTERNATE_SCREEN.as_bytes())?;
    out.flush()
}

fn read_termios() -> io::Result<libc::termios> {
    let mut termios = MaybeUninit::<libc::termios>::uninit();
    let result = unsafe { libc::tcgetattr(libc::STDIN_FILENO, termios.as_mut_ptr()) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { termios.assume_init() })
}

fn apply_termios(termios: &libc::termios) -> io::Result<()> {
    let result = unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, termios) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn restore_terminal_state() {
    let mut stdout = io::stdout();
    let _ = write_leave(&mut stdout);
    let original = ORIGINAL_TERMIOS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(original) = original {
        let _ = apply_termios(&original);
    }
}

fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal_state();
            previous(info);
        }));
    });
}

pub struct Terminal {
    original: Option<libc::termios>,
    active: bool,
}

impl Terminal {
    pub fn enter() -> io::Result<Self> {
        let original = read_termios()?;
        let mut raw = original;
        unsafe { libc::cfmakeraw(&mut raw) };
        apply_termios(&raw)?;
        {
            let mut guard = ORIGINAL_TERMIOS
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = Some(original);
        }
        install_panic_hook();
        let mut stdout = io::stdout();
        if let Err(error) = write_enter(&mut stdout) {
            let _ = apply_termios(&original);
            let mut guard = ORIGINAL_TERMIOS
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = None;
            return Err(error);
        }
        Ok(Self {
            original: Some(original),
            active: true,
        })
    }

    pub fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let mut stdout = io::stdout();
        let mut result = write_leave(&mut stdout);
        if let Some(original) = self.original.take() {
            if let Err(error) = apply_termios(&original) {
                if result.is_ok() {
                    result = Err(error);
                }
            }
        }
        {
            let mut guard = ORIGINAL_TERMIOS
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = None;
        }
        result
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_and_leave_emit_expected_sequences() {
        let mut enter = Vec::new();
        write_enter(&mut enter).unwrap();
        let enter = String::from_utf8(enter).unwrap();
        assert!(enter.contains(ENTER_ALTERNATE_SCREEN));
        assert!(enter.contains(ENABLE_MOUSE));
        assert!(enter.contains(ENABLE_BRACKETED_PASTE));
        assert!(enter.contains(HIDE_CURSOR));
        let mut leave = Vec::new();
        write_leave(&mut leave).unwrap();
        let leave = String::from_utf8(leave).unwrap();
        assert!(leave.contains(LEAVE_ALTERNATE_SCREEN));
        assert!(leave.contains(DISABLE_MOUSE));
        assert!(leave.contains(DISABLE_BRACKETED_PASTE));
        assert!(leave.contains(SHOW_CURSOR));
        assert!(leave.find(SHOW_CURSOR).unwrap() < leave.find(LEAVE_ALTERNATE_SCREEN).unwrap());
    }
}
