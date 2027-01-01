use std::io::{self, Write};
use std::sync::{Mutex, Once};

pub const ENTER_ALTERNATE_SCREEN: &str = "\x1b[?1049h";
pub const LEAVE_ALTERNATE_SCREEN: &str = "\x1b[?1049l";
pub const HIDE_CURSOR: &str = "\x1b[?25l";
pub const SHOW_CURSOR: &str = "\x1b[?25h";
pub const ENABLE_MOUSE: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h";
pub const DISABLE_MOUSE: &str = "\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
pub const ENABLE_BRACKETED_PASTE: &str = "\x1b[?2004h";
pub const DISABLE_BRACKETED_PASTE: &str = "\x1b[?2004l";

#[cfg(unix)]
type Saved = libc::termios;
#[cfg(windows)]
type Saved = u32;
#[cfg(not(any(unix, windows)))]
type Saved = ();

static ORIGINAL_STATE: Mutex<Option<Saved>> = Mutex::new(None);
static PANIC_HOOK: Once = Once::new();

#[cfg(unix)]
pub fn terminal_size() -> io::Result<(u16, u16)> {
    let mut size = unsafe { std::mem::zeroed::<libc::winsize>() };
    let result = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((size.ws_col.max(1), size.ws_row.max(1)))
}

#[cfg(windows)]
pub fn terminal_size() -> io::Result<(u16, u16)> {
    console::size()
}

#[cfg(not(any(unix, windows)))]
pub fn terminal_size() -> io::Result<(u16, u16)> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "terminal size is not available on this platform",
    ))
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

#[cfg(unix)]
fn read_original() -> io::Result<Saved> {
    let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
    let result = unsafe { libc::tcgetattr(libc::STDIN_FILENO, termios.as_mut_ptr()) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { termios.assume_init() })
}

#[cfg(unix)]
fn apply_raw(saved: &Saved) -> io::Result<()> {
    let mut raw = *saved;
    unsafe { libc::cfmakeraw(&mut raw) };
    apply_saved(&raw)
}

#[cfg(unix)]
fn apply_saved(saved: &Saved) -> io::Result<()> {
    let result = unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, saved) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn read_original() -> io::Result<Saved> {
    console::input_mode()
}

#[cfg(windows)]
fn apply_raw(saved: &Saved) -> io::Result<()> {
    console::enable_virtual_terminal_output();
    console::set_raw_input(*saved)
}

#[cfg(windows)]
fn apply_saved(saved: &Saved) -> io::Result<()> {
    console::set_input_mode(*saved)
}

#[cfg(not(any(unix, windows)))]
fn read_original() -> io::Result<Saved> {
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn apply_raw(_saved: &Saved) -> io::Result<()> {
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn apply_saved(_saved: &Saved) -> io::Result<()> {
    Ok(())
}

fn store_original(saved: Saved) {
    let mut guard = ORIGINAL_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    *guard = Some(saved);
}

fn take_original() -> Option<Saved> {
    ORIGINAL_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
}

fn restore_terminal_state() {
    let mut stdout = io::stdout();
    let _ = write_leave(&mut stdout);
    if let Some(saved) = take_original() {
        let _ = apply_saved(&saved);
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
    active: bool,
}

impl Terminal {
    pub fn enter() -> io::Result<Self> {
        let original = read_original()?;
        apply_raw(&original)?;
        store_original(original);
        install_panic_hook();
        let mut stdout = io::stdout();
        if let Err(error) = write_enter(&mut stdout) {
            if let Some(saved) = take_original() {
                let _ = apply_saved(&saved);
            }
            return Err(error);
        }
        Ok(Self { active: true })
    }

    pub fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let mut stdout = io::stdout();
        let mut result = write_leave(&mut stdout);
        if let Some(saved) = take_original() {
            if let Err(error) = apply_saved(&saved) {
                if result.is_ok() {
                    result = Err(error);
                }
            }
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

#[cfg(windows)]
mod console {
    use std::ffi::c_void;
    use std::io;

    type Handle = *mut c_void;

    #[repr(C)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    struct SmallRect {
        left: i16,
        top: i16,
        right: i16,
        bottom: i16,
    }

    #[repr(C)]
    struct ScreenBufferInfo {
        size: Coord,
        cursor_position: Coord,
        attributes: u16,
        window: SmallRect,
        maximum_window_size: Coord,
    }

    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;

    extern "system" {
        fn GetStdHandle(std_handle: u32) -> Handle;
        fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: Handle, mode: u32) -> i32;
        fn GetConsoleScreenBufferInfo(handle: Handle, info: *mut ScreenBufferInfo) -> i32;
    }

    fn input_handle() -> Handle {
        unsafe { GetStdHandle(STD_INPUT_HANDLE) }
    }

    fn output_handle() -> Handle {
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }
    }

    pub fn input_mode() -> io::Result<u32> {
        let mut mode = 0u32;
        let ok = unsafe { GetConsoleMode(input_handle(), &mut mode) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(mode)
    }

    pub fn set_input_mode(mode: u32) -> io::Result<()> {
        let ok = unsafe { SetConsoleMode(input_handle(), mode) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn set_raw_input(saved: u32) -> io::Result<()> {
        set_input_mode(saved | ENABLE_VIRTUAL_TERMINAL_INPUT)
    }

    pub fn enable_virtual_terminal_output() {
        let handle = output_handle();
        let mut mode = 0u32;
        let ok = unsafe { GetConsoleMode(handle, &mut mode) };
        if ok != 0 {
            let _ = unsafe { SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) };
        }
    }

    pub fn size() -> io::Result<(u16, u16)> {
        let mut info: ScreenBufferInfo = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetConsoleScreenBufferInfo(output_handle(), &mut info) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let width = (info.window.right - info.window.left + 1).max(1);
        let height = (info.window.bottom - info.window.top + 1).max(1);
        Ok((width as u16, height as u16))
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
