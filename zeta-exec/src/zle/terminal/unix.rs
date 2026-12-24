#![allow(unsafe_code)]
use super::*;
use std::{mem::MaybeUninit, time::Instant};

#[derive(Default)]
pub struct Console {
    pub(super) disable_paste: bool,
    pub(super) flow_control: bool,
    pub(super) saved: Option<libc::termios>,
    /// The modes of the editor.
    raw: Option<libc::termios>,
    /// The terminal exchanges Enter and ^J. A program that a widget starts gets
    /// a newline for Enter, and what is typed before the editor is ready means
    /// the same as after that. The exchange is undone in `input`.
    exchanged: bool,
    pub(super) output: Option<std::fs::File>,
    size: (usize, usize),
}
fn check(ret: libc::c_int) -> io::Result<()> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
impl Console {
    pub(super) fn available_bytes() -> usize {
        let mut count: libc::c_int = 0;
        if unsafe { libc::ioctl(0, libc::FIONREAD, &mut count) } < 0 {
            return 0;
        }
        count.max(0) as usize
    }

    pub(super) fn raw(&mut self) -> io::Result<()> {
        self.set_input_mode(false)
    }

    pub(crate) fn cbreak(&mut self) -> io::Result<()> {
        self.set_input_mode(true)
    }

    fn set_input_mode(&mut self, cbreak: bool) -> io::Result<()> {
        use std::io::IsTerminal;
        if !io::stderr().is_terminal() && self.output.is_none() {
            self.output = Some(std::fs::OpenOptions::new().write(true).open("/dev/tty")?);
        }
        self.size = self.dimensions()?;
        let (saved, raw) = input_modes(0, cbreak, self.flow_control)?;
        (self.saved, self.raw) = (Some(saved), Some(raw));
        self.exchanged = !cbreak;
        Ok(())
    }
    /// A program that a widget started can end, or stop, with other modes.
    pub(super) fn raw_again(&self) -> io::Result<()> {
        let (Some(_), Some(raw)) = (&self.saved, &self.raw) else {
            return Ok(());
        };
        let mut modes = MaybeUninit::uninit();
        // SAFETY: tcgetattr initializes the termios on success.
        unsafe {
            check(libc::tcgetattr(0, modes.as_mut_ptr()))?;
            let now = modes.assume_init();
            let flags = |m: &libc::termios| (m.c_iflag, m.c_oflag, m.c_cflag, m.c_lflag, m.c_cc);
            if flags(&now) != flags(raw) {
                check(libc::tcsetattr(0, libc::TCSANOW, raw))?;
            }
        }
        Ok(())
    }
    pub(super) fn write_screen(&mut self, bytes: &[u8]) -> io::Result<()> {
        use std::io::Write;
        let mut stderr = io::stderr().lock();
        let output: &mut dyn Write = match &mut self.output {
            Some(tty) => tty,
            None => &mut stderr,
        };
        if self
            .saved
            .as_ref()
            .is_some_and(|t| t.c_oflag & libc::OPOST != 0)
        {
            // The display uses explicit CRLF. The tty supplies its own CR for
            // LF in editor mode, including when a shell widget prints to it.
            let mut rest = bytes;
            while let Some(i) = rest.windows(2).position(|s| s == b"\r\n") {
                output.write_all(&rest[..i])?;
                rest = &rest[i + 1..];
            }
            output.write_all(rest)?;
        } else {
            output.write_all(bytes)?;
        }
        output.flush()
    }
    pub(super) fn cooked(&mut self) -> io::Result<()> {
        if let Some(saved) = self.saved.take() {
            crate::platform::defer_terminal_modes(0, &saved)?;
        }
        Ok(())
    }
    pub(super) fn dimensions(&self) -> io::Result<(usize, usize)> {
        dimensions_of(0)
    }
    /// The size of the shell's terminal, found as init_io (Src/init.c) does:
    /// standard input, standard output, then the controlling terminal.
    pub(crate) fn window() -> Option<(usize, usize)> {
        window_of([0, 1], "/dev/tty")
    }
    pub(super) fn input(&mut self, timeout: Option<Duration>) -> io::Result<Input> {
        let start = Instant::now();
        loop {
            let size = self.dimensions()?;
            if size != self.size {
                self.size = size;
                return Ok(Input::Resize);
            }
            let wait = timeout.map_or(100, |d| {
                d.saturating_sub(start.elapsed()).as_millis().min(100) as i32
            });
            let mut fd = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            // Read exactly one byte after poll. The shell and its children share fd 0.
            let ready = unsafe { libc::poll(&mut fd, 1, wait) };
            if ready < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    if timeout.is_some_and(|d| start.elapsed() >= d) {
                        return Ok(Input::Timeout);
                    }
                    continue;
                }
                return Err(err);
            }
            if ready > 0 {
                let mut byte = 0u8;
                // The byte is writable for the duration of read. No buffering.
                match unsafe { libc::read(0, (&raw mut byte).cast(), 1) } {
                    1 => {
                        return Ok(Input::Byte(match byte {
                            b'\r' if self.exchanged => b'\n',
                            b'\n' if self.exchanged => b'\r',
                            byte => byte,
                        }));
                    }
                    0 => return Ok(Input::Eof),
                    _ => {
                        let e = io::Error::last_os_error();
                        if e.kind() != io::ErrorKind::Interrupted {
                            return Err(e);
                        }
                    }
                }
            }
            if timeout.is_some_and(|d| start.elapsed() >= d) {
                return Ok(Input::Timeout);
            }
        }
    }
}

/// Set the modes of the editor. Returns those of the user, and the new ones.
fn input_modes(
    fd: libc::c_int,
    cbreak: bool,
    flow: bool,
) -> io::Result<(libc::termios, libc::termios)> {
    let mut modes = MaybeUninit::uninit();
    // tcgetattr initializes the termios on success. Widgets still print
    // through ordinary shell descriptors while the editor owns the tty.
    unsafe {
        check(libc::tcgetattr(fd, modes.as_mut_ptr()))?;
        // Modes still deferred from the last command are the user's own.
        let mut original = match crate::platform::take_deferred_terminal_modes() {
            Some((deferred, saved)) if deferred == fd => saved,
            other => {
                if let Some((deferred, saved)) = other {
                    libc::tcsetattr(deferred, libc::TCSANOW, &saved);
                }
                modes.assume_init()
            }
        };
        // Src/Zle/zle_main.c, zsetterm: a program that left the terminal
        // without these does not take them away from the next one.
        original.c_lflag |= libc::ICANON | libc::ECHO;
        let mut raw = original;
        if cbreak {
            raw.c_lflag &= !(libc::ICANON | libc::ECHO);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
        } else {
            libc::cfmakeraw(&mut raw);
            raw.c_oflag = original.c_oflag | libc::ONLCR;
            raw.c_iflag |= libc::INLCR | libc::ICRNL;
            // ^C stays a signal, or nothing could end a widget that loops. The
            // other keys that send one are keys of the editor.
            raw.c_lflag |= original.c_lflag & libc::ISIG;
            raw.c_cc[libc::VQUIT] = libc::_POSIX_VDISABLE;
            raw.c_cc[libc::VSUSP] = libc::_POSIX_VDISABLE;
            if flow {
                raw.c_iflag |= original.c_iflag & (libc::IXON | libc::IXOFF);
            }
        }
        check(libc::tcsetattr(fd, libc::TCSANOW, &raw))?;
        Ok((original, raw))
    }
}

#[cfg(test)]
#[test]
fn widget_output_uses_the_pty_newline_mapping_in_editor_mode() {
    use std::{
        fs::File,
        io::{Read, Write},
        os::fd::{AsRawFd, FromRawFd},
        ptr,
    };
    let (mut master, mut slave) = (-1, -1);
    // openpty returns two owned descriptors; this fixture needs no child process.
    let (mut master, mut slave) = unsafe {
        check(libc::openpty(
            &mut master,
            &mut slave,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
        ))
        .unwrap();
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    let (original, _) = input_modes(slave.as_raw_fd(), false, false).unwrap();
    assert_ne!(original.c_oflag & libc::OPOST, 0);
    slave.write_all(b"left\nright\n").unwrap();
    let mut console = Console {
        output: Some(slave),
        saved: Some(original),
        ..Default::default()
    };
    let result = console.write_screen(b"x\r\ny\r\n");
    console.saved = None;
    result.unwrap();
    drop(console);
    let mut bytes = [0; b"left\r\nright\r\nx\r\ny\r\n".len()];
    master.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"left\r\nright\r\nx\r\ny\r\n");
}

/// Keys typed ahead while a builtin runs between two prompts (^Z, ^S,
/// ^R) must reach the next prompt as input. With the user's modes restored at once, the
/// pty's line discipline turned it into SIGTSTP and dropped the byte, and
/// zpty-driven ZLE suites (X03, X05, X08) waited for it forever.
#[cfg(test)]
#[test]
fn suspend_character_typed_between_prompts_stays_input_until_a_child_starts() {
    use std::{
        fs::File,
        io::{Read, Write},
        os::fd::{AsRawFd, FromRawFd},
        ptr,
    };
    let (mut master, mut slave) = (-1, -1);
    // openpty returns two owned descriptors; no process uses this tty.
    let (mut master, mut slave) = unsafe {
        check(libc::openpty(
            &mut master,
            &mut slave,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
        ))
        .unwrap();
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    let fd = slave.as_raw_fd();
    let modes = |fd| unsafe {
        let mut m = MaybeUninit::uninit();
        check(libc::tcgetattr(fd, m.as_mut_ptr())).unwrap();
        m.assume_init()
    };
    let mut user = modes(fd);
    user.c_lflag |= libc::ISIG | libc::ICANON | libc::ECHO | libc::IEXTEN;
    user.c_iflag |= libc::IXON;
    user.c_cc[libc::VSUSP] = 0x1a;
    unsafe { check(libc::tcsetattr(fd, libc::TCSANOW, &user)).unwrap() };
    let (saved, _) = input_modes(fd, true, false).unwrap();
    assert_eq!(modes(fd).c_lflag & libc::ISIG, libc::ISIG);
    assert_eq!(modes(fd).c_lflag & (libc::ICANON | libc::ECHO), 0);
    unsafe { check(libc::tcsetattr(fd, libc::TCSANOW, &saved)).unwrap() };
    crate::platform::defer_terminal_modes(fd, &user).unwrap();
    assert_eq!(modes(fd).c_lflag & libc::ISIG, libc::ISIG);
    assert_eq!(modes(fd).c_cc[libc::VSUSP], libc::_POSIX_VDISABLE);
    assert_eq!(modes(fd).c_cc[libc::VQUIT], libc::_POSIX_VDISABLE);
    // ^C still interrupts a builtin; flow control and line editing are off.
    assert_eq!(modes(fd).c_lflag & (libc::ICANON | libc::ECHO), 0);
    assert_eq!(modes(fd).c_iflag & libc::IXON, 0);
    master.write_all(b"\x1a\x13\x12z").unwrap();
    let mut typed = [0; 4];
    slave.read_exact(&mut typed).unwrap();
    assert_eq!(&typed, b"\x1a\x13\x12z");
    // A process started from a helper thread (a standby worker) never reads
    // the tty and leaves the suspend key disabled.
    std::thread::spawn(crate::platform::apply_deferred_terminal_modes)
        .join()
        .unwrap();
    assert_eq!(modes(fd).c_cc[libc::VSUSP], libc::_POSIX_VDISABLE);
    // A child of the shell's thread (or the editor exiting) gets it back.
    crate::platform::apply_deferred_terminal_modes();
    assert_eq!(modes(fd).c_cc[libc::VSUSP], 0x1a);
    assert_eq!(modes(fd).c_lflag & libc::ICANON, libc::ICANON);
    assert_eq!(modes(fd).c_iflag & libc::IXON, libc::IXON);
}

fn window_of(streams: [libc::c_int; 2], terminal: &str) -> Option<(usize, usize)> {
    use std::os::fd::AsRawFd;
    streams
        .into_iter()
        .find_map(|fd| dimensions_of(fd).ok())
        .or_else(|| dimensions_of(std::fs::File::open(terminal).ok()?.as_raw_fd()).ok())
}

#[cfg(test)]
#[test]
fn the_window_comes_from_input_then_output_then_the_terminal() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let (mut master, mut slave) = (-1, -1);
    let mut name = [0; 128];
    let ws = libc::winsize {
        ws_row: 33,
        ws_col: 111,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // openpty returns two owned descriptors; no process uses this tty.
    let (_master, slave) = unsafe {
        check(libc::openpty(
            &mut master,
            &mut slave,
            name.as_mut_ptr(),
            std::ptr::null(),
            &ws,
        ))
        .unwrap();
        (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
    };
    let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    let name = name.to_str().unwrap();
    let null = std::fs::File::open("/dev/null").unwrap();
    let (null, tty) = (null.as_raw_fd(), slave.as_raw_fd());
    let size = Some((111, 33));
    assert_eq!(window_of([tty, null], "/dev/null"), size);
    assert_eq!(window_of([null, tty], "/dev/null"), size);
    assert_eq!(window_of([null, null], name), size);
    assert_eq!(window_of([null, null], "/dev/null"), None);
}

fn dimensions_of(fd: libc::c_int) -> io::Result<(usize, usize)> {
    let mut ws = MaybeUninit::<libc::winsize>::uninit();
    // SAFETY: ws is writable for a winsize and read only after success.
    let size = unsafe {
        check(libc::ioctl(fd, libc::TIOCGWINSZ, ws.as_mut_ptr()))?;
        ws.assume_init()
    };
    Ok((usize::from(size.ws_col), usize::from(size.ws_row)))
}

#[cfg(test)]
#[test]
fn an_unsized_pty_draws_on_eighty_columns() {
    assert_eq!(drawing_size((0, 0)), (80, 24));
    assert_eq!(drawing_size((132, 0)), (132, 24));
    assert_eq!(drawing_size((1, 2)), (1, 2));
}
