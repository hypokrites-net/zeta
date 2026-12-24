// Follows Src/Modules/zpty.c. Copyright (c) 2000 Sven Wischnowsky.
// See THIRD-PARTY-NOTICES.md.
use super::*;
use platform::{JobBackend, JobState};
#[cfg(windows)]
use std::collections::VecDeque;
use std::{
    fs::File,
    io::Read,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

struct State {
    input: Option<Arc<File>>,
    #[cfg(windows)]
    stop_writer: Option<File>,
    console: Option<platform::Pty>,
    #[cfg(unix)]
    child: Option<platform::Child>,
    #[cfg(windows)]
    child: Option<Box<dyn JobBackend>>,
}

#[derive(Default)]
struct Reader {
    partial: Vec<u8>,
    lookahead: Option<u8>,
    // Only an empty read or test marks the session finished. A read that
    // delivers the last bytes still counts as a live command in zsh.
    finished: bool,
    #[cfg(windows)]
    console_output: ConsoleOutput,
}

/// Read one physical line without letting the console echo Enter in
/// no-echo mode. Even a blank repaint can precede the next prompt on a PTY.
pub fn read_cooked_line(
    reader: &mut io::BufReader<File>,
    buffer: &mut Vec<u8>,
) -> io::Result<usize> {
    use std::io::BufRead;
    #[cfg(windows)]
    if reader.buffer().is_empty()
        && let Some(mode) = platform::cooked_input(reader.get_ref())
        && let Some(line) = SilentLine::for_mode(mode)
    {
        return line.read_line(buffer, || {
            if signals::hangup_pending() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            platform::console_key(reader.get_ref())
        });
    }
    reader.read_until(b'\n', buffer)
}

/// A cooked read from an echo-off ConPTY must return the input line without
/// letting conhost paint the Enter key as a line of output.
#[cfg(windows)]
#[derive(Default)]
pub(super) struct SilentLine {
    units: Vec<u16>,
    cursor: usize,
    overwrite: bool,
    bytes: std::vec::IntoIter<u8>,
}

#[cfg(windows)]
impl SilentLine {
    fn read_line(
        mut self,
        buffer: &mut Vec<u8>,
        mut key: impl FnMut() -> io::Result<Option<(u16, u16, u16, u32)>>,
    ) -> io::Result<usize> {
        while self.bytes.len() == 0 {
            if let Some((code, unit, repeat, modifiers)) = key()? {
                self.push_key(code, unit, repeat, modifiers);
            }
        }
        if self.bytes.as_slice().first() == Some(&26) {
            return Ok(0);
        }
        let n = self.bytes.len();
        buffer.extend(self.bytes);
        Ok(n)
    }

    pub(super) fn for_mode(mode: u32) -> Option<Self> {
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
        };
        (mode & (ENABLE_ECHO_INPUT | ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_PROCESSED_INPUT)
            == ENABLE_PROCESSED_INPUT)
            .then(Self::default)
    }

    pub(super) fn read_byte(&mut self, file: &File) -> io::Result<Option<u8>> {
        if self.bytes.len() == 0
            && let Some((key, unit, repeat, modifiers)) = platform::console_key(file)?
        {
            self.push_key(key, unit, repeat, modifiers);
        }
        Ok(self.bytes.next())
    }

    fn push_key(&mut self, key: u16, unit: u16, repeat: u16, modifiers: u32) {
        if self.edit(key, unit, repeat, modifiers) {
            let mut bytes = String::from_utf16_lossy(&self.units).into_bytes();
            bytes.extend(b"\r\n");
            self.units.clear();
            self.cursor = 0;
            self.bytes = bytes.into_iter();
        }
    }

    fn previous(&self, pos: usize) -> usize {
        let p = pos.saturating_sub(1);
        p.saturating_sub(usize::from(
            pos > 0 && (0xdc00..=0xdfff).contains(&self.units[p]),
        ))
    }

    fn next(&self, pos: usize) -> usize {
        let p = (pos + 1).min(self.units.len());
        p + usize::from(
            self.units
                .get(p)
                .is_some_and(|unit| (0xdc00..=0xdfff).contains(unit)),
        )
    }

    fn edit(&mut self, key: u16, unit: u16, repeat: u16, modifiers: u32) -> bool {
        use windows_sys::Win32::System::Console::{LEFT_CTRL_PRESSED, RIGHT_CTRL_PRESSED};

        if unit == 13 {
            return true;
        }
        let ctrl = modifiers & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
        for _ in 0..repeat {
            let pos = self.cursor;
            match key {
                0x1b => {
                    self.units.clear();
                    self.cursor = 0;
                }
                0x23 => {
                    if ctrl {
                        self.units.truncate(pos);
                    }
                    self.cursor = self.units.len();
                }
                0x24 => {
                    if ctrl {
                        self.units.drain(..pos);
                    }
                    self.cursor = 0;
                }
                0x25 => self.cursor = self.previous(pos),
                0x27 => self.cursor = self.next(pos),
                0x2d => self.overwrite = !self.overwrite,
                0x2e => {
                    self.units.drain(pos..self.next(pos));
                }
                _ => match unit {
                    8 => {
                        self.cursor = self.previous(pos);
                        self.units.drain(self.cursor..pos);
                    }
                    0 | 10 => {}
                    _ => {
                        if self.overwrite && !(0xdc00..=0xdfff).contains(&unit) {
                            self.units.drain(pos..self.next(pos));
                        }
                        self.units.insert(pos, unit);
                        self.cursor += 1;
                    }
                },
            }
        }
        false
    }
}

#[cfg(windows)]
#[test]
fn silent_cooked_lines_leave_typeahead_for_the_editor() {
    use windows_sys::Win32::System::Console::ENABLE_PROCESSED_INPUT;
    let mut keys = "one\rtwo\r\u{1b}[A".encode_utf16();
    let mut input = Vec::new();
    for count in [5, 10] {
        let line = SilentLine::for_mode(ENABLE_PROCESSED_INPUT).unwrap();
        let n = line
            .read_line(&mut input, || Ok(Some((0, keys.next().unwrap(), 1, 0))))
            .unwrap();
        assert_eq!(n, 5);
        assert_eq!(input.len(), count);
    }
    assert_eq!(input, b"one\r\ntwo\r\n");
    assert_eq!(keys.next(), Some(27));
}

// ConPTY paints a blank screen before the worker's first output. The
// initial title and cursor restore can arrive *inside* that output. The
// startup frame is recognized only at stream offset zero.
#[cfg(windows)]
#[derive(Default)]
enum StartupPhase {
    #[default]
    Screen,
    Title,
    Paint,
    Done,
}

#[cfg(windows)]
#[derive(Default)]
struct ConsoleOutput {
    phase: StartupPhase,
    shutdown: Option<Vec<u8>>,
    held: Vec<u8>,
    blank: Vec<u8>,
    ready: VecDeque<u8>,
    cursor: ConsoleCursor,
}

#[cfg(all(test, windows))]
pub(crate) fn replay_console_output(wire: &[u8]) -> Vec<u8> {
    let mut output = ConsoleOutput::default();
    for &byte in wire {
        output.push(byte);
    }
    output.eof();
    output.ready.into()
}

#[cfg(windows)]
impl ConsoleOutput {
    const SHUTDOWN: &[u8] = b"\x1b[?9001l\x1b[?1004l";

    fn done(&self) -> bool {
        matches!(self.phase, StartupPhase::Done)
    }

    fn finish(&mut self) {
        self.phase = StartupPhase::Done;
        for byte in self.held.drain(..) {
            self.cursor.push(byte, &mut self.ready);
        }
    }

    fn push(&mut self, byte: u8) {
        // Only a console that enabled both modes at startup owns their
        // reset at EOF. Replay partial matches and in-band resets verbatim.
        if let Some(pending) = &self.shutdown
            && (byte == 0x1b || !pending.is_empty())
        {
            let mut held = self.shutdown.take().unwrap();
            held.push(byte);
            while !Self::SHUTDOWN.starts_with(&held) {
                self.paint(held.remove(0));
            }
            self.shutdown = Some(held);
            return;
        }
        self.paint(byte);
    }

    fn paint(&mut self, byte: u8) {
        const SCREEN: &[u8] = b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[";
        const TITLE: &[u8] = b"\x1b]0;";
        const HIDE: &[u8] = b"\x1b[?25l";
        const SHOW: &[u8] = b"\x1b[?25h";
        if self.done() {
            self.blank(byte);
            return;
        }
        self.held.push(byte);
        if self.held.len() > 4096 {
            self.finish();
            return;
        }
        match self.phase {
            StartupPhase::Screen => {
                if SCREEN.starts_with(&self.held) {
                    return;
                }
                if self.held.starts_with(SCREEN) && self.held.len() <= SCREEN.len() + 12 {
                    if byte.is_ascii_digit() || byte == b';' {
                        return;
                    }
                    if byte == b'H' {
                        self.shutdown = Some(Vec::new());
                        self.cursor.csi(&self.held[SCREEN.len()..]);
                        self.phase = StartupPhase::Title;
                        self.held.clear();
                        return;
                    }
                }
                self.finish();
            }
            StartupPhase::Title => {
                if self.held.ends_with(b"\x07\x1b[?25h") {
                    self.held.clear();
                    self.phase = StartupPhase::Paint;
                } else if !TITLE.starts_with(&self.held) && !self.held.starts_with(TITLE) {
                    // A worker escape may itself be followed by the title.
                    let end = self.held.len() - usize::from(byte == 0x1b);
                    for byte in self.held.drain(..end) {
                        self.cursor.push(byte, &mut self.ready);
                    }
                }
            }
            StartupPhase::Paint => {
                if self.held.ends_with(SHOW) {
                    if let Some(body) = self
                        .held
                        .strip_prefix(HIDE)
                        .and_then(|body| body.strip_suffix(SHOW))
                        .filter(|body| body.ends_with(b"\r\n"))
                    {
                        let mut cursor = self.cursor.clone();
                        let mut lines = VecDeque::new();
                        for &byte in body {
                            cursor.push(byte, &mut lines);
                        }
                        if !lines.contains(&0x1b) {
                            self.cursor = cursor;
                            self.ready.extend(lines);
                            self.held.clear();
                        }
                    }
                    self.finish();
                } else if !HIDE.starts_with(&self.held) && !self.held.starts_with(HIDE) {
                    self.finish();
                }
            }
            StartupPhase::Done => unreachable!(),
        }
    }

    /// When its frame timer fires right after an application cleared the
    /// screen, ConPTY paints the empty screen row by row. These line breaks
    /// are not output of the worker: a clear says the same.
    fn blank(&mut self, byte: u8) {
        self.blank.push(byte);
        while !self.blank.is_empty() && !Self::blank_frame().starts_with(&self.blank) {
            let byte = self.blank.remove(0);
            self.cursor.push(byte, &mut self.ready);
        }
        if self.blank.len() == Self::blank_frame().len() {
            self.blank.clear();
            for &byte in b"\x1b[?25l\x1b[2J\x1b[H" {
                self.cursor.push(byte, &mut self.ready);
            }
        }
    }

    fn blank_frame() -> &'static [u8] {
        static FRAME: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
            let rows = [b"\x1b[K".as_slice(); platform::Pty::ROWS].join(b"\r\n".as_slice());
            [b"\x1b[?25l\x1b[H", rows.as_slice(), b"\x1b[H"].concat()
        });
        &FRAME
    }

    fn eof(&mut self) {
        if let Some(held) = self.shutdown.take()
            && held != Self::SHUTDOWN
        {
            for byte in held {
                self.paint(byte);
            }
        }
        for byte in std::mem::take(&mut self.blank) {
            self.cursor.push(byte, &mut self.ready);
        }
        self.finish();
        if self.cursor.gap.is_some() {
            self.ready.extend(self.cursor.escape.drain(..));
        }
        self.ready.extend(std::iter::repeat_n(
            b' ',
            std::mem::take(&mut self.cursor.spaces),
        ));
        self.ready.extend(self.cursor.escape.drain(..));
    }
}

#[cfg(windows)]
#[derive(Clone, Default)]
struct ConsoleCursor {
    row: usize,
    col: usize,
    escape: Vec<u8>,
    gap: Option<(usize, usize)>, // CRLFs and tabs pending the next painted byte
    spaces: usize,
    hidden: bool,
    string: Option<u8>,
    string_esc: bool,
    utf8: Vec<u8>,
}

#[cfg(windows)]
impl ConsoleCursor {
    const TAB_WIDTH: usize = 8;

    fn push(&mut self, mut byte: u8, out: &mut VecDeque<u8>) {
        if let Some(kind) = self.string {
            if self.string_esc && byte == b'\\' || kind == b']' && byte == 7 {
                self.string = None;
            }
            self.string_esc = byte == 0x1b;
            out.push_back(byte);
            return;
        }
        // A hidden repaint at the origin uses CUP home in place of CR.
        // Hold only leading blanks and a possible home sequence. Leave all
        // other cursor moves (and application escapes) in the stream.
        if self.hidden && self.row == 0 && self.col == 0 && self.gap.is_none() {
            if byte == b' ' && self.escape.is_empty() && self.spaces < platform::Pty::COLUMNS {
                self.spaces += 1;
                return;
            }
            if self.spaces > 0 {
                match (self.escape.as_slice(), byte) {
                    (b"", 27) | (b"\x1b", b'[') => {
                        self.escape.push(byte);
                        return;
                    }
                    (b"\x1b[", b'H') => {
                        self.escape.clear();
                        byte = b'\r';
                    }
                    _ => {}
                }
                if byte == b'\r' && self.escape.is_empty() {
                    out.push_back(b'\r');
                }
                self.col = std::mem::take(&mut self.spaces);
                out.extend(std::iter::repeat_n(b' ', self.col));
            }
        }
        if let Some((lines, tabs)) = self.gap.take() {
            // CUP to the left margin followed by spaces and CR erases
            // cells. It doesn't print the skipped rows. Wait at most one
            // row to distinguish this from indented text.
            if self.hidden
                && lines > 0
                && tabs == 0
                && byte == b' '
                && self.spaces < platform::Pty::COLUMNS
            {
                self.gap = Some((lines, tabs));
                self.spaces += 1;
                self.text(byte);
                return;
            }
            let spaces = std::mem::take(&mut self.spaces);
            // A move followed by paint can encode whitespace. A cursor
            // restore (followed by a control) remains a terminal sequence.
            if spaces > 0 && byte == b'\r' {
                out.push_back(b'\r');
                self.escape.clear();
            } else if spaces > 0 || byte >= b' ' && byte != 0x7f {
                for _ in 0..lines {
                    out.extend(b"\r\n");
                }
                out.extend(std::iter::repeat_n(b'\t', tabs));
                self.escape.clear();
            } else {
                out.extend(self.escape.drain(..));
            }
            out.extend(std::iter::repeat_n(b' ', spaces));
        }
        if !self.escape.is_empty() {
            let is_csi = self.escape.get(1) == Some(&b'[');
            if is_csi && (0x20..=0x3f).contains(&byte) && self.escape.len() < 32 {
                self.escape.push(byte);
                return;
            }
            if is_csi && (0x40..=0x7e).contains(&byte) {
                let mut escape = std::mem::take(&mut self.escape);
                escape.push(byte);
                self.gap = self.csi(&escape[2..]);
                if self.gap.is_none() {
                    out.extend(escape.drain(..));
                }
                self.escape = escape;
                return;
            }
            if self.escape.len() == 1 && byte != 0x1b {
                if byte == b'[' {
                    self.escape.push(byte);
                    return;
                }
                if matches!(byte, b']' | b'P' | b'X' | b'^' | b'_') {
                    self.string = Some(byte);
                    self.string_esc = false;
                }
                out.extend(self.escape.drain(..));
                out.push_back(byte);
                return;
            }
            out.extend(self.escape.drain(..));
        }
        if byte == 0x1b {
            self.utf8.clear();
            self.escape.push(byte);
        } else {
            self.text(byte);
            out.push_back(byte);
        }
    }

    fn text(&mut self, byte: u8) {
        use unicode_width::UnicodeWidthChar;

        let width = if byte.is_ascii() {
            self.utf8.clear();
            match byte {
                b'\r' => self.col = 0,
                b'\n' => self.row = (self.row + 1).min(platform::Pty::ROWS - 1),
                8 => self.col = self.col.saturating_sub(1),
                b'\t' => {
                    self.col = ((self.col / Self::TAB_WIDTH + 1) * Self::TAB_WIDTH)
                        .min(platform::Pty::COLUMNS - 1)
                }
                b' '..=b'~' => {}
                _ => return,
            }
            usize::from((b' '..=b'~').contains(&byte))
        } else {
            self.utf8.push(byte);
            let width = match std::str::from_utf8(&self.utf8) {
                Ok(text) => text.chars().filter_map(UnicodeWidthChar::width).sum(),
                Err(e) if e.error_len().is_none() => return,
                Err(_) => 1,
            };
            self.utf8.clear();
            width
        };
        if width > 0 && self.col + width > platform::Pty::COLUMNS {
            self.row = (self.row + 1).min(platform::Pty::ROWS - 1);
            self.col = 0;
        }
        self.col += width;
    }

    fn csi(&mut self, sequence: &[u8]) -> Option<(usize, usize)> {
        if matches!(sequence, b"?25l" | b"?25h") {
            self.hidden = sequence == b"?25l";
        }
        let (&command, params) = sequence.split_last()?;
        if !params.iter().all(|b| b.is_ascii_digit() || *b == b';') {
            return None;
        }
        let mut params = std::str::from_utf8(params).ok()?.split(';');
        let count = |s: &str| {
            if s.is_empty() {
                Some(1)
            } else {
                s.parse::<u16>().ok().map(|n| usize::from(n.max(1)))
            }
        };
        let n = count(params.next()?)?;
        let max_row = platform::Pty::ROWS - 1;
        let max_col = platform::Pty::COLUMNS - 1;
        match command {
            b'H' | b'f' => {
                let row = (n - 1).min(max_row);
                let col = (count(params.next().unwrap_or(""))? - 1).min(max_col);
                if params.next().is_some() {
                    return None;
                }
                let lines = row.saturating_sub(self.row);
                let gap = (lines > 0 && col.is_multiple_of(Self::TAB_WIDTH))
                    .then_some((lines, col / Self::TAB_WIDTH));
                (self.row, self.col) = (row, col);
                return gap;
            }
            b'A' | b'F' => self.row = self.row.saturating_sub(n),
            b'B' | b'E' => self.row = (self.row + n).min(max_row),
            b'C' => {
                let from = self.col;
                self.col = (self.col + n).min(max_col);
                return (self.col > from && self.col.is_multiple_of(Self::TAB_WIDTH))
                    .then(|| (0, self.col / Self::TAB_WIDTH - from / Self::TAB_WIDTH));
            }
            b'D' => self.col = self.col.min(max_col).saturating_sub(n),
            b'G' => self.col = (n - 1).min(max_col),
            b'd' => self.row = (n - 1).min(max_row),
            _ => {}
        }
        if matches!(command, b'E' | b'F') {
            self.col = 0;
        }
        None
    }
}

pub(super) struct Session {
    order: usize,
    state: Mutex<State>,
    // Reads must have exclusive access to the partially matched line, and
    // writers must not interleave. Neither direction owns the lifecycle lock.
    #[cfg(unix)]
    reader: Mutex<Reader>,
    #[cfg(windows)]
    reader: Arc<Mutex<Reader>>,
    #[cfg(windows)]
    close_gate: Mutex<()>,
    writer: Mutex<()>,
    closing: AtomicBool,
    output: Arc<File>,
    fd: i32,
    command: Vec<Vec<u8>>,
    echo: bool,
    nonblocking: bool,
}
// The shell indexes sessions by name, but zpty lists the newest first.
static NEXT_ORDER: AtomicUsize = AtomicUsize::new(0);

pub(super) fn write_input(mut input: impl Write, data: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        // Use a Win32 key event when ConPTY could hold Escape pending or
        // consume the keys after it as a control string (e.g. ESC P).
        // Leave ordinary Alt keys and complete CSI input to its key decoder.
        const ESC_KEY_DOWN: &[u8] = b"\x1b[0;0;27;1;0;1_";
        let mut encoded = Vec::new();
        let mut copied = 0;
        for (index, _) in data.iter().enumerate().filter(|(_, byte)| **byte == 0x1b) {
            let needs_event = match &data[index + 1..] {
                [b'[', params @ ..] => !matches!(
                    params
                        .iter()
                        .copied()
                        .find(|byte| !(0x20..=0x3f).contains(byte)),
                    Some(0x40..=0x7e)
                ),
                [] | [b'P' | b'X' | b']' | b'^' | b'_' | 0x1b | 0x80..=0xff, ..] => true,
                _ => false,
            };
            if !needs_event {
                continue;
            }
            encoded.extend_from_slice(&data[copied..index]);
            encoded.extend_from_slice(ESC_KEY_DOWN);
            copied = index + 1;
        }
        if copied != 0 {
            encoded.extend_from_slice(&data[copied..]);
            return input.write_all(&encoded);
        }
    }
    input.write_all(data)
}

impl Session {
    fn test(&self, interruptible: bool) -> io::Result<bool> {
        let Ok(mut reader) = self.reader.try_lock() else {
            // Another read is already waiting. Do not compete for its data.
            return Ok(!self.closing.load(Ordering::Acquire));
        };
        if !reader.partial.is_empty() || reader.lookahead.is_some() {
            return Ok(true);
        }
        // On Unix leave the output where the next reader finds it, even one in
        // another process.
        let mut byte = [0; if cfg!(unix) { 0 } else { 1 }];
        match self.read_output(&mut reader, &mut byte, self.nonblocking, interruptible) {
            Ok(0) => {
                reader.finished = true;
                Ok(false)
            }
            Ok(_) => {
                if let [byte] = byte[..] {
                    reader.lookahead = Some(byte);
                }
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(true),
            Err(e) => Err(e),
        }
    }

    fn finished(&self) -> bool {
        self.closing.load(Ordering::Acquire)
            || self.reader.try_lock().is_ok_and(|reader| reader.finished)
    }

    fn input(&self) -> Result<Arc<File>> {
        self.state
            .lock()
            .unwrap()
            .input
            .clone()
            .ok_or_else(|| Fault::error("PTY input closed"))
    }

    fn copy_input(&self, mut source: &File) -> Result<()> {
        let mut buf = [0; 8192];
        while !self.closing.load(Ordering::Acquire) {
            if !platform::ready(source, Duration::from_millis(25))? {
                continue;
            }
            let n = source.read(&mut buf)?;
            if n == 0 {
                break;
            }
            // Do not keep the worker's input open while waiting on stdin.
            write_input(self.input()?.as_ref(), &buf[..n])?;
        }
        Ok(())
    }

    /// Without room in `buf` say only whether there is output.
    fn read_output(
        &self,
        reader: &mut Reader,
        buf: &mut [u8],
        once: bool,
        interruptible: bool,
    ) -> io::Result<usize> {
        if let Some(byte) = reader.lookahead.take() {
            buf[0] = byte;
            return Ok(1);
        }
        let timeout = if once {
            Duration::ZERO
        } else {
            Duration::from_millis(25)
        };
        #[cfg(windows)]
        let started = std::time::Instant::now();
        while !self.closing.load(Ordering::Acquire) {
            if interruptible && signals::pending() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            #[cfg(windows)]
            if !reader.console_output.ready.is_empty() {
                let n = buf.len().min(reader.console_output.ready.len());
                for (dest, byte) in buf.iter_mut().zip(reader.console_output.ready.drain(..n)) {
                    *dest = byte;
                }
                return Ok(n);
            }
            #[cfg(windows)]
            let timeout = if once
                && !self.nonblocking
                && matches!(
                    reader.console_output.phase,
                    StartupPhase::Title | StartupPhase::Paint
                ) {
                // The startup screen can be ready before the initial paint.
                // Give that frame one polling interval to finish translating.
                Duration::from_millis(25).saturating_sub(started.elapsed())
            } else {
                timeout
            };
            if !platform::ready(&self.output, timeout)? {
                // Reaping triggers ConPTY's final flush.
                #[cfg(windows)]
                self.pid()?;
                if once {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                continue;
            }
            #[cfg(windows)]
            let mut frame = [0; 4096];
            // A pattern reader requests one byte at a time. Drain the
            // console frame in one read and keep the suffix in ready.
            #[cfg(windows)]
            let source = if buf.len() < frame.len() {
                &mut frame[..]
            } else {
                &mut *buf
            };
            #[cfg(unix)]
            let mut end = [0];
            #[cfg(unix)]
            let source = if !buf.is_empty() {
                &mut *buf
            } else if platform::has_input(&self.output) {
                return Ok(1);
            } else {
                &mut end[..]
            };
            let n = match self.output.as_ref().read(source) {
                Err(e) if pty_eof(&e) => 0,
                result => result?,
            };
            if n == 0 {
                self.pid()?;
            }
            #[cfg(windows)]
            {
                if n == 0 {
                    reader.console_output.eof();
                    if reader.console_output.ready.is_empty() {
                        return Ok(0);
                    }
                } else {
                    for &byte in &source[..n] {
                        reader.console_output.push(byte);
                    }
                    // Do not wait for a cursor restore from an interactive
                    // application that is waiting for input with it hidden.
                    if matches!(reader.console_output.phase, StartupPhase::Paint)
                        && !reader.console_output.held.is_empty()
                        && !platform::ready(&self.output, Duration::ZERO)?
                    {
                        reader.console_output.finish();
                    }
                }
                continue;
            }
            #[cfg(unix)]
            {
                if buf.is_empty() && n != 0 {
                    reader.lookahead = Some(end[0]);
                }
                return Ok(n);
            }
        }
        Ok(0)
    }

    fn copy_output(
        &self,
        mut out: &std::fs::File,
        test: bool,
        interruptible: bool,
    ) -> io::Result<bool> {
        let mut reader = self.reader.lock().unwrap();
        let mut wrote = !reader.partial.is_empty();
        out.write_all(&reader.partial)?;
        reader.partial.clear();
        let mut buf = [0; 8192];
        loop {
            match self.read_output(
                &mut reader,
                &mut buf,
                test || self.nonblocking,
                interruptible,
            ) {
                Ok(0) => {
                    reader.finished = !wrote;
                    break;
                }
                Ok(n) => {
                    out.write_all(&buf[..n])?;
                    wrote = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(wrote)
    }
    fn ended(child: &dyn JobBackend) -> io::Result<bool> {
        match child.event(false) {
            // A subshell in a process of its own did not start this one.
            #[cfg(unix)]
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                Ok(platform::send_signal(child.pid() as i32, 0).is_err())
            }
            event => Ok(event?.and_then(JobState::exit_status).is_some()),
        }
    }

    fn pid(&self) -> io::Result<Option<u32>> {
        let mut state = self.state.lock().unwrap();
        let ended = match &state.child {
            Some(child) if !self.closing.load(Ordering::Acquire) => {
                #[cfg(windows)]
                let child = child.as_ref();
                Self::ended(child)?
            }
            _ => false,
        };
        if ended {
            state.child = None;
            // ConPTY may flush output while closing. Keep the reader available.
            if let Some(console) = state.console.take() {
                thread::spawn(move || drop(console));
            }
        }
        Ok(state.child.as_ref().map(|child| child.pid()))
    }
    fn read(
        &self,
        test: bool,
        line: bool,
        pattern: Option<(&pattern::Pattern, Option<u8>)>,
        interruptible: bool,
    ) -> io::Result<(Vec<u8>, bool)> {
        let mut reader = self.reader.lock().unwrap();
        let mut bytes = std::mem::take(&mut reader.partial);
        loop {
            let mut b = [0u8];
            match self.read_output(&mut reader, &mut b, self.nonblocking || test, interruptible) {
                Ok(0) => {
                    reader.finished = bytes.is_empty();
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && (test || pattern.is_none()) => {
                    break;
                }
                Err(e) => {
                    reader.partial = bytes;
                    return Err(e);
                }
                Ok(_) => bytes.push(b[0]),
            }
            if let Some((p, last)) = pattern {
                // A match can first appear only on its final literal byte.
                if last.is_none_or(|c| c == b[0]) && p.matches(&bytes) {
                    return Ok((bytes, true));
                }
            } else if line && b[0] == b'\n' {
                break;
            }
            if bytes.len() >= 1024 * 1024 {
                break;
            }
        }
        Ok((bytes, false))
    }
}
/// The byte every match must end with before its trailing stars, when the
/// pattern source makes that certain; `None` means test after every byte.
/// Rematching the whole buffer per byte made `zpty -r -m` quadratic, and a
/// driver that fell behind its pty raced the child's cooked-mode window
/// between commands, where a typed-ahead ^Z became SIGTSTP (T503).
pub(crate) fn final_literal(source: &[u8]) -> Option<u8> {
    let mut body = source;
    while let Some(rest) = body.strip_suffix(b"*") {
        body = rest;
    }
    let (&c, before) = body.split_last()?;
    // Pattern syntax that can change how a match ends (flags, groups,
    // alternatives, exclusions, repeats, brackets, escapes, quoting) keeps
    // the per-byte test.
    if b"\\[]()|~^#?*'\"$`{}".contains(&c) || before.iter().any(|c| b"\\[(|~^#'\"$`{}".contains(c))
    {
        return None;
    }
    // `>` closes a numeric range such as <1-5> or <->; elsewhere it is literal.
    if c == b'>'
        && let Some(open) = before.iter().rposition(|&b| b == b'<')
        && before[open + 1..].contains(&b'-')
        && before[open + 1..]
            .iter()
            .all(|b| b.is_ascii_digit() || *b == b'-')
    {
        return None;
    }
    Some(c)
}

#[test]
fn final_literal_only_for_patterns_whose_match_ends_on_it() {
    for (source, expected) in [
        (&b"*<PROMPT>*"[..], Some(b'>')),
        (b"*<WIDGET><finish>*<PROMPT>*", Some(b'>')),
        (b"*prompt>", Some(b'>')),
        (b"*x<1-5>*", None),
        (b"*<->", None),
        (b"*", None),
        (b"*[ab]*", None),
        (b"(#i)*abc*", None),
        (b"*a|b*", None),
        (b"*a\\*", None),
        (b"*a?*", None),
    ] {
        assert_eq!(
            final_literal(source),
            expected,
            "{}",
            String::from_utf8_lossy(source)
        );
    }
}
fn pty_eof(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::BrokenPipe
        || closed_windows_pipe(e)
        || cfg!(unix) && e.raw_os_error() == Some(5)
}
impl Drop for Session {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap();
        #[cfg(windows)]
        {
            let (child, console) = state.disconnect();
            if child.is_some() || console.is_some() {
                let output = self.output.clone();
                let reader = self.reader.clone();
                // Drop uses the same bounded shutdown as explicit deletion.
                thread::spawn(move || close_windows(child, console, output, reader, false));
            }
        }
        #[cfg(unix)]
        if let Some(child) = state.child.take() {
            let _ = child.signal(1);
            let reaper = jobs::Reaper::new();
            thread::spawn(move || {
                let _reaper = reaper;
                child.wait()
            });
        }
        if let Some(console) = state.console.take() {
            thread::spawn(move || drop(console));
        }
    }
}
#[cfg(windows)]
const CLOSE_GRACE: Duration = Duration::from_secs(2);
#[cfg(windows)]
const CLOSE_REAP: Duration = Duration::from_secs(2);

#[cfg(windows)]
impl State {
    fn disconnect(&mut self) -> (Option<Box<dyn JobBackend>>, Option<platform::Pty>) {
        // EOF on the private stop pipe queues HUP even if a writer still holds
        // an input handle. The worker can handle HUP at its next safe point.
        self.stop_writer.take();
        self.input.take();
        (self.child.take(), self.console.take())
    }
}

#[cfg(windows)]
fn wait_for_pty_job(
    job: &dyn JobBackend,
    force: bool,
    now: impl Fn() -> std::time::Instant,
    mut sleep: impl FnMut(Duration),
) -> io::Result<()> {
    let mut deadline = now() + if force { Duration::ZERO } else { CLOSE_GRACE };
    let mut terminated = false;
    loop {
        // For a native PTY this checks the job's active process count as well
        // as the leader. A descendant can outlive a cooperative leader.
        if job.event(false)?.and_then(JobState::exit_status).is_some() {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(now());
        if !remaining.is_zero() {
            sleep(remaining.min(Duration::from_millis(10)));
        } else if terminated {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "PTY job did not exit",
            ));
        } else {
            job.signal(9)?;
            terminated = true;
            deadline = now() + CLOSE_REAP;
        }
    }
}

#[cfg(windows)]
fn drain_close(
    mut output: &File,
    reader: &Mutex<Reader>,
    deadline: std::time::Instant,
) -> io::Result<()> {
    let mut buffer = [0; 8192];
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "PTY output did not close",
            ));
        }
        let tick = remaining.min(Duration::from_millis(10));
        // Wait for zpty -r to see the close flag and release the stream.
        // Neither that reader nor synchronous pipe I/O can delay the job wait.
        if let Ok(_reader) = reader.try_lock() {
            if platform::ready(output, tick)? {
                match output.read(&mut buffer) {
                    Ok(0) => return Ok(()),
                    Err(e) if pty_eof(&e) => return Ok(()),
                    Err(e) => return Err(e),
                    Ok(_) => (),
                }
            }
        } else {
            thread::sleep(tick);
        }
    }
}

#[cfg(windows)]
fn close_windows(
    child: Option<Box<dyn JobBackend>>,
    console: Option<platform::Pty>,
    output: Arc<File>,
    reader: Arc<Mutex<Reader>>,
    force: bool,
) -> io::Result<()> {
    use std::{sync::mpsc, time::Instant};
    let (send, receive) = mpsc::sync_channel(1);
    let grace = if force { Duration::ZERO } else { CLOSE_GRACE };
    let drain_deadline = Instant::now() + grace + CLOSE_REAP + CLOSE_REAP;
    thread::spawn(move || {
        let _ = send.send(drain_close(&output, &reader, drain_deadline));
    });
    let reaped = child.as_deref().map_or(Ok(()), |job| {
        wait_for_pty_job(job, force, Instant::now, thread::sleep)
    });
    // Even if polling or signaling failed, releasing the native job handle
    // requests termination of any remaining processes.
    let child = if reaped.is_ok() { child } else { None };
    if let Some(console) = console {
        // ClosePseudoConsole can itself wait for the output to be drained.
        thread::spawn(move || drop(console));
    }
    reaped?;
    let result = receive
        .recv_timeout(CLOSE_REAP)
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "PTY output did not close"))?;
    drop(child);
    result
}

#[cfg(windows)]
impl Session {
    fn close(&self, force: bool) -> io::Result<()> {
        let _close = self.close_gate.lock().unwrap();
        if self.closing.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let (child, console) = self.state.lock().unwrap().disconnect();
        close_windows(
            child,
            console,
            self.output.clone(),
            self.reader.clone(),
            force,
        )
    }
}
#[cfg(test)]
#[test]
fn pattern_read_leaves_the_following_line_for_the_next_read() {
    let (read, mut write) = platform::pipe().unwrap();
    write.write_all(b"prompt>next\n").unwrap();
    let s = Session {
        order: NEXT_ORDER.fetch_add(1, Ordering::Relaxed),
        state: Mutex::new(State {
            input: Some(Arc::new(write)),
            #[cfg(windows)]
            stop_writer: None,
            console: None,
            child: None,
        }),
        output: Arc::new(read),
        fd: 10,
        command: vec![],
        echo: false,
        nonblocking: true,
        reader: Default::default(),
        #[cfg(windows)]
        close_gate: Mutex::default(),
        writer: Mutex::default(),
        closing: AtomicBool::default(),
    };
    let p = pattern::Pattern::compile(b"*prompt>", false, Default::default()).unwrap();
    assert_eq!(
        s.read(true, true, Some((&p, final_literal(b"*prompt>"))), false)
            .unwrap(),
        (b"prompt>".to_vec(), true)
    );
    assert_eq!(s.read(true, true, None, false).unwrap().0, b"next\n");
    assert_eq!(s.read(true, true, None, false).unwrap().0, b"");
}

fn missing_pty(name: &[u8]) -> Fault {
    Fault {
        builtin: Some("zpty"),
        ..Fault::error(format!(
            "no such pty command: {}",
            String::from_utf8_lossy(name)
        ))
    }
}

impl Shell<'_> {
    pub(super) fn zpty(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        self.zpty_command(args, fds).map_err(|e| Fault {
            builtin: Some("zpty"),
            ..e
        })
    }

    fn zpty_command(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut flags = String::new();
        while let Some((s, tail)) = args.split_first() {
            if !s.starts_with(b"-") {
                break;
            }
            args = tail;
            if s == b"-" || s == b"--" {
                break;
            }
            for &b in s.strip_prefix(b"--").unwrap_or(&s[1..]) {
                if !(b"bdeLrtwmn".contains(&b) || cfg!(windows) && b == b'f') {
                    return Err(Fault::error(format!("bad option: -{}", char::from(b))));
                }
                flags.push(b as char);
            }
        }
        let has = |c| flags.contains(c);
        let conflict = |active: char, forbid: &str| has(active) && forbid.chars().any(has);
        if conflict('r', "wdbeL")
            || conflict('w', "dbetLm")
            || conflict('n', "bertdLm")
            || conflict('d', "beLtm")
            || conflict('L', "bem")
            || has('f') && !has('d')
        {
            return Err(Fault::error("illegal option combination"));
        }
        if has('d') {
            let names = if args.is_empty() {
                self.ptys.keys().cloned().collect()
            } else {
                args.to_vec()
            };
            let mut status = 0;
            for name in names {
                let (fd, closed) = {
                    let Some(p) = self.ptys.get(&name) else {
                        status = self.report_at(missing_pty(&name), fds, self.line);
                        continue;
                    };
                    #[cfg(windows)]
                    let closed = p.close(has('f'));
                    #[cfg(unix)]
                    {
                        p.closing.store(true, Ordering::Release);
                        p.state.lock().unwrap().input.take();
                    }
                    #[cfg(unix)]
                    let closed = io::Result::Ok(());
                    (p.fd, closed)
                };
                self.ptys.remove(&name);
                self.persist_descriptor(fd, None);
                closed?;
            }
            return Ok(status);
        }
        if args.is_empty() {
            if has('r') || has('w') || has('t') {
                return Err(Fault::error("missing pty command name"));
            }
            let mut sessions: Vec<_> = self.ptys.iter().collect();
            sessions.sort_unstable_by_key(|(_, p)| std::cmp::Reverse(p.order));
            for (name, p) in sessions {
                let mut out = platform::file(fds, 1)?;
                if has('L') {
                    write!(
                        out,
                        "zpty {}{}",
                        if p.echo { "-e " } else { "" },
                        if p.nonblocking { "-b " } else { "" }
                    )?;
                } else if let Some(pid) = p.pid()? {
                    write!(out, "({pid}) ")?;
                } else {
                    out.write_all(b"(finished) ")?;
                }
                out.write_all(name)?;
                if !has('L') {
                    out.write_all(b":")?;
                }
                for a in &p.command {
                    out.write_all(b" ")?;
                    let word =
                        expansion::display_quoted(a, true, self.options.contains("rcquotes"));
                    // zpty also quotes '=' in the middle of a word.
                    if word == *a && a.contains(&b'=') {
                        out.write_all(b"'")?;
                        out.write_all(a)?;
                        out.write_all(b"'")?;
                    } else {
                        out.write_all(&word)?;
                    }
                }
                out.write_all(b"\n")?;
            }
            return Ok(0);
        }
        let (name, args) = args.split_first().unwrap();
        if has('r') || has('w') || has('t') {
            let p = self
                .ptys
                .get(name)
                .cloned()
                .ok_or_else(|| missing_pty(name))?;
            if p.finished() {
                return Ok(if has('r') || has('w') { 2 } else { 1 });
            }
            if has('w') {
                let _writer = p.writer.lock().unwrap();
                if args.is_empty() {
                    p.copy_input(platform::file(fds, 0)?)?;
                } else {
                    let input = p.input()?;
                    let mut input = input.as_ref();
                    for (index, arg) in args.iter().enumerate() {
                        if index != 0 {
                            input.write_all(b" ")?;
                        }
                        // A zero-length write stops zsh before the implicit newline.
                        if arg.is_empty() {
                            return Ok(1);
                        }
                        #[cfg(windows)]
                        if !has('n') && arg.contains(&b'\n') {
                            let mut data = arg.clone();
                            data.iter_mut()
                                .filter(|b| **b == b'\n')
                                .for_each(|b| *b = b'\r');
                            write_input(&mut input, &data)?;
                            continue;
                        }
                        write_input(&mut input, arg)?;
                    }
                    if !has('n') {
                        input.write_all(if cfg!(windows) { b"\r" } else { b"\n" })?;
                    }
                }
                return Ok(0);
            }
            let interruptible = self.host.is_some() && self.active_traps == 0;
            if !has('r') {
                return Ok(i32::from(!p.test(interruptible)?));
            }
            if args.len() > 2 {
                return Err(Fault::error("too many arguments"));
            }
            let pattern = args.get(1).map(|s| self.compile_pattern(s)).transpose()?;
            let last = args.get(1).and_then(|s| final_literal(s));
            loop {
                let result = if args.is_empty() {
                    p.copy_output(platform::file(fds, 1)?, has('t'), interruptible)
                } else {
                    match p.read(
                        has('t'),
                        true,
                        pattern.as_ref().map(|p| (p, last)),
                        interruptible,
                    ) {
                        Ok((bytes, matched)) => {
                            let received = !bytes.is_empty();
                            self.assign(
                                &String::from_utf8_lossy(&args[0]),
                                Data::Scalar(bytes),
                                false,
                                fds,
                            )?;
                            if received && has('m') && pattern.is_some() && !matched {
                                return Ok(1);
                            }
                            Ok(received)
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(1),
                        Err(e) => Err(e),
                    }
                };
                match result {
                    Ok(true) => return Ok(0),
                    Ok(false) => return Ok(if p.finished() { 2 } else { 1 }),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        self.pending_signals(fds);
                        if self.jump.is_some() {
                            return Ok(self.last);
                        }
                        if !self
                            .ptys
                            .get(name)
                            .is_some_and(|current| Arc::ptr_eq(current, &p))
                        {
                            return Ok(2);
                        }
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        if args.is_empty() {
            return Err(Fault::error("missing command"));
        }
        if self.ptys.contains_key(name) {
            return Err(Fault::error(format!(
                "pty command name already used: {}",
                String::from_utf8_lossy(name)
            )));
        }
        let (console, output, input) = platform::Pty::open(has('e'))?;
        #[cfg(windows)]
        let mut console = console;
        let mut child_fds = fds.clone();
        child_fds.retain(|&fd, _| fd > 2);
        let child = self.spawn_worker(
            &args.join(&b' '),
            child_fds,
            platform::Launch::Pty(&console),
        )?;
        let fd = self.unused_descriptor(fds)?;
        let output = Arc::new(output);
        self.persist_descriptor(fd, Some(output.clone()));
        self.ptys.insert(
            name.clone(),
            Arc::new(Session {
                order: NEXT_ORDER.fetch_add(1, Ordering::Relaxed),
                state: Mutex::new(State {
                    input: Some(Arc::new(input)),
                    #[cfg(windows)]
                    stop_writer: console.stop_writer.take(),
                    console: Some(console),
                    #[cfg(windows)]
                    child: Some(Box::new(child)),
                    #[cfg(unix)]
                    child: Some(child),
                }),
                output,
                fd,
                command: args.to_vec(),
                echo: has('e'),
                nonblocking: has('b'),
                reader: Default::default(),
                #[cfg(windows)]
                close_gate: Mutex::default(),
                writer: Mutex::default(),
                closing: AtomicBool::default(),
            }),
        );
        self.assign(
            "REPLY",
            Data::Scalar(fd.to_string().into_bytes()),
            false,
            fds,
        )?;
        Ok(0)
    }
}

#[cfg(test)]
mod driver_tests {
    use super::*;

    // Model a worker whose child still has the slave open after it exits.
    fn driver() -> (Runtime, File, File) {
        let (input, write) = platform::pipe().unwrap();
        let (read, output) = platform::pipe().unwrap();
        let mut runtime = new_runtime("zsh", std::env::current_dir().unwrap(), &[]);
        runtime.ptys.insert(
            b"p".to_vec(),
            Arc::new(Session {
                order: NEXT_ORDER.fetch_add(1, Ordering::Relaxed),
                state: Mutex::new(State {
                    input: Some(Arc::new(write)),
                    #[cfg(windows)]
                    stop_writer: None,
                    console: None,
                    child: None,
                }),
                output: Arc::new(read),
                fd: 10,
                command: vec![],
                echo: false,
                nonblocking: false,
                reader: Default::default(),
                #[cfg(windows)]
                close_gate: Mutex::default(),
                writer: Mutex::default(),
                closing: AtomicBool::default(),
            }),
        );
        (runtime, input, output)
    }

    // zsh 5.9 -fc, with pipes standing in for the two sides of the PTY.
    #[test]
    fn option_and_operand_diagnostics() {
        for (args, message) in [
            ("-r", "missing pty command name"),
            ("-wn", "missing pty command name"),
            ("-t", "missing pty command name"),
            ("-rw", "illegal option combination"),
            ("-tw", "illegal option combination"),
            ("-dt", "illegal option combination"),
            ("-rL", "illegal option combination"),
            ("-nL", "illegal option combination"),
            ("-r -q", "bad option: -q"),
            ("--help", "bad option: -h"),
            ("-r -- -x", "no such pty command: -x"),
            ("-w - -x", "no such pty command: -x"),
            ("-t missing", "no such pty command: missing"),
            ("-L p", "missing command"),
            ("p cat", "pty command name already used: p"),
            ("-r p v a b", "too many arguments"),
            ("-r p v '['", "bad pattern: ["),
        ] {
            let (runtime, _, _output) = driver();
            let (status, out, err) =
                tests::eval_in(&format!("zmodload zsh/zpty; zpty {args}"), runtime);
            assert_eq!(status.last, 1, "{args}");
            assert_eq!(out, "", "{args}");
            assert_eq!(err, format!("zsh:zpty:1: {message}\n"), "{args}");
        }
    }

    #[test]
    fn delete_reports_every_missing_name_and_removes_the_others() {
        let (runtime, _, _) = driver();
        let (status, out, err) = tests::eval_in(
            "zmodload zsh/zpty; zpty -d missing p missing; print $?; zpty -L",
            runtime,
        );
        assert_eq!((status.last, out.as_str()), (0, "1\n"));
        assert_eq!(err, "zsh:zpty:1: no such pty command: missing\n".repeat(2));
    }

    #[test]
    fn list_replays_newest_first_with_quoted_arguments() {
        let (mut runtime, _, _) = driver();
        runtime.ptys.clear();
        for (name, echo, command) in [
            ("p", false, vec!["print hi"]),
            (
                "a b",
                true,
                vec!["print", "hello world", "a*b", "", "a=b", "x~y"],
            ),
            ("z", false, vec!["while read; do echo hello; done"]),
        ] {
            let (mut other, _, _) = driver();
            let mut p = other.ptys.remove(b"p".as_slice()).unwrap();
            let session = Arc::get_mut(&mut p).unwrap();
            session.echo = echo;
            session.nonblocking = true;
            session.command = command.into_iter().map(Vec::from).collect();
            runtime.ptys.insert(name.into(), p);
        }
        let (status, out, err) =
            tests::eval_in("zmodload zsh/zpty; zpty -L; zpty -d; zpty -L", runtime);
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(
            out,
            "zpty -b z 'while read; do echo hello; done'\n\
             zpty -e -b a b print 'hello world' 'a*b' '' 'a=b' 'x~y'\n\
             zpty -b p 'print hi'\n"
        );
    }

    #[test]
    fn test_does_not_consume_or_duplicate_output_before_eof() {
        let (runtime, _, mut output) = driver();
        output.write_all(b"hi\r\n").unwrap();
        drop(output);
        let (status, out, err) = tests::eval_in(
            "zmodload zsh/zpty; zpty -t p; print $?; zpty -t p; print $?; \
             zpty -rm p v; print -rn -- \"$?-$v\"; zpty -rt p; print $?; \
             zpty -t p; print $?; zpty -w p hi; print $?; zpty -d p",
            runtime,
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "0\n0\n0-hi\r\n2\n1\n2\n");
    }

    #[test]
    fn finished_command_short_circuits_reads_and_writes_after_test() {
        let (runtime, _input, output) = driver();
        drop(output);
        let (status, out, err) = tests::eval_in(
            "zmodload zsh/zpty; zpty -w p hi; print $?; zpty -t p; print $?; \
             v=old; zpty -r p v; print \"$?-$v\"; zpty -r p v x y; print $?; \
             zpty -w p hi; print $?; zpty -d p",
            runtime,
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "0\n1\n2-old\n2\n2\n");
    }

    /// A reader in a process of its own would leave a byte kept here behind,
    /// and the next one gave it a second time.
    #[cfg(unix)]
    #[test]
    fn a_test_takes_nothing_from_the_output() {
        let (runtime, _input, mut output) = driver();
        output.write_all(b"ab\n").unwrap();
        let source = runtime.ptys[b"p".as_slice()].output.clone();
        let (status, out, _) = tests::eval_in("zmodload zsh/zpty; zpty -t p; print $?", runtime);
        assert_eq!((status.last, out.as_str()), (0, "0\n"));
        let mut buf = [0; 8];
        assert_eq!(source.as_ref().read(&mut buf).unwrap(), 3);
    }

    #[test]
    fn test_read_distinguishes_idle_from_finished() {
        let (mut runtime, _, _output) = driver();
        Arc::get_mut(runtime.ptys.get_mut(b"p".as_slice()).unwrap())
            .unwrap()
            .nonblocking = true;
        let (status, out, err) = tests::eval_in(
            "zmodload zsh/zpty; zpty -t p; print $?; zpty -rt p",
            runtime,
        );
        assert_eq!((status.last, out.as_str(), err.as_str()), (1, "0\n", ""));
    }

    #[test]
    fn v08_argument_and_stdin_writes() {
        let (runtime, mut input, mut output) = driver();
        // Replay ConPTY's initial screen and its title inside a line.
        #[cfg(windows)]
        output.write_all(b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[Ha\x1b]0;worker.exe\x07\x1b[?25h line of text\r\n").unwrap();
        #[cfg(unix)]
        output.write_all(b"a line of text\r\n").unwrap();
        output.write_all(b"a line of text\r\n").unwrap();
        drop(output);
        let (status, out, err) = tests::eval_in(
            r#"zmodload zsh/zpty
               zpty -w p a line of text
               zpty -r p v; print -rn -- "$?-$v"
               print a line of text | zpty -w p
               zpty -r p v; print -rn -- "$?-$v"
               zpty -d p"#,
            runtime,
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "0-a line of text\r\n0-a line of text\r\n");
        let mut sent = String::new();
        input.read_to_string(&mut sent).unwrap();
        assert_eq!(sent.replace('\r', "\n"), "a line of text\na line of text\n");
    }

    #[test]
    fn v08_test_and_copy_output_deliver_each_line_once() {
        let (runtime, _, mut output) = driver();
        // The first paint can contain several rows in one cursor update.
        #[cfg(windows)]
        output.write_all(b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[2;1H\x1b]0;worker.exe\x07\x1b[?25h\x1b[?25lhello\x1b[3;1Hhello\r\n\x1b[?25h").unwrap();
        #[cfg(unix)]
        output.write_all(b"hello\r\nhello\r\n").unwrap();
        let (status, out, err) = tests::eval_in(
            "zmodload zsh/zpty; zpty -t p; zpty -rt p; print $?; zpty -rt p; print $?",
            runtime,
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "hello\r\nhello\r\n0\n1\n");
    }

    #[test]
    fn worker_escape_sequences_are_data() {
        let (runtime, _, mut output) = driver();
        output.write_all(b"\x1b[31mred\x1b[m\r\n").unwrap();
        let (status, out, err) = tests::eval_in("zmodload zsh/zpty; zpty -rt p", runtime);
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "\x1b[31mred\x1b[m\r\n");
    }

    #[cfg(windows)]
    #[test]
    fn conpty_cursor_moves_recover_blank_lines_and_tabs() {
        let (runtime, _, mut output) = driver();
        output
            .write_all(b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[5;1H\x1b]0;worker\x07\x1b[?25hready\r\n\x1b[?25lBUFFER: \x1b[8Cif\x1b[8;9Hfi\r\nCURSOR: 1\r\n\x1b[?25h")
            .unwrap();
        drop(output);
        let (status, out, err) = tests::eval_in("zmodload zsh/zpty; zpty -r p", runtime);
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(
            out,
            "ready\r\n\x1b[?25lBUFFER: \tif\r\n\r\n\tfi\r\nCURSOR: 1\r\n\x1b[?25h"
        );
    }

    #[cfg(windows)]
    #[test]
    fn conpty_painting_a_cleared_screen_is_no_worker_output() {
        const START: &str =
            "\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[H\x1b]0;w\x07\x1b[?25h";
        let replay = |wire: &str| {
            let out = replay_console_output(format!("{START}{wire}").as_bytes());
            String::from_utf8(out).unwrap()
        };
        // As Windows 11 sent it once in 180 runs of the X02 finish widget.
        let rows = |n| vec!["\x1b[K"; n].join("\r\n");
        let end = "\x1b[H\x1b[?25h<PROMPT>";
        let wire = format!("CURSOR: 2\r\n\x1b[2J\x1b[?25l\x1b[H{}{end}", rows(24));
        assert_eq!(
            replay(&wire),
            format!("CURSOR: 2\r\n\x1b[2J\x1b[?25l\x1b[2J{end}")
        );
        // Fewer rows, or text in one of them, stay as they came.
        for wire in [
            format!("a\r\n\x1b[?25l\x1b[H{}{end}", rows(23)),
            format!("a\r\n\x1b[?25l\x1b[H{}\r\nb{end}", rows(23)),
            format!("a\r\n\x1b[?25l\x1b[H{}", rows(24)),
        ] {
            assert_eq!(replay(&wire), wire);
        }
    }

    #[cfg(windows)]
    #[test]
    fn conpty_tracks_cursor_through_controls_and_wide_text() {
        let mut output = ConsoleOutput::default();
        let wire =
            "\x1b[4;1H\x1b[31m界\x1b[m\x1b[6Ctab\x1b[2;1Hup\x1b[4;1H\x1b[?25h\x1b]0;title\x07\x1b[";
        for byte in wire.bytes() {
            output.push(byte);
        }
        output.eof();
        assert_eq!(
            Vec::from(output.ready),
            "\x1b[4;1H\x1b[31m界\x1b[m\ttab\x1b[2;1Hup\x1b[4;1H\x1b[?25h\x1b]0;title\x07\x1b["
                .as_bytes()
        );
    }

    #[cfg(windows)]
    #[test]
    fn conpty_writes_escape_without_swallowing_the_next_key() {
        let mut wire = Vec::new();
        for keys in [
            b"SE\x1bP\x10".as_slice(),
            b"\x1bX\"ap..",
            b"\x1b",
            b"P\x1b[A\x1bh",
            "\x1bé".as_bytes(),
        ] {
            write_input(&mut wire, keys).unwrap();
        }
        assert_eq!(
            wire,
            "SE\x1b[0;0;27;1;0;1_P\x10\x1b[0;0;27;1;0;1_X\"ap..\x1b[0;0;27;1;0;1_P\x1b[A\x1bh\x1b[0;0;27;1;0;1_é".as_bytes()
        );
    }

    #[test]
    fn pipeline_drains_output_after_worker_exit() {
        let (runtime, _, mut output) = driver();
        output.write_all(b"last reply\n").unwrap();
        drop(output);
        let (status, out, err) = tests::eval_in(
            r#"zmodload zsh/zpty
            { zpty -r p } | while read -r line; do print -r -- "$line"; done
            ! zpty -r p REPLY"#,
            runtime,
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "last reply\n", "{err}");
    }

    #[test]
    fn pipeline_drains_a_reply_larger_than_the_copy_buffer() {
        let (runtime, _, mut output) = driver();
        let reply = "long reply\n".repeat(1024);
        thread::scope(|scope| {
            let bytes = reply.as_bytes();
            scope.spawn(move || output.write_all(bytes).unwrap());
            let (status, out, err) = tests::eval_in(
                r#"zmodload zsh/zpty
                { zpty -r p } | while read -r line; do print -r -- "$line"; done"#,
                runtime,
            );
            assert_eq!(status.last, 0, "{err}");
            assert_eq!(out, reply, "{err}");
        });
    }

    #[test]
    fn pattern_and_pipeline_wait_for_the_stream() {
        let (mut runtime, mut input, mut output) = driver();
        runtime.options.insert("monitor");
        runtime.options.insert("interactive");
        runtime.worker = Some("zeta".into());
        let child = thread::spawn(move || {
            output.write_all(b"\x1bquery").unwrap();
            thread::sleep(Duration::from_millis(100));
            output.write_all(b"\rfirst\n").unwrap();
            let mut reply = [0; 5];
            for byte in &mut reply {
                assert!(platform::ready(&input, Duration::from_secs(3)).unwrap());
                input.read_exact(std::slice::from_mut(byte)).unwrap();
            }
            assert_eq!(&reply, b"a b\0c");
            thread::sleep(Duration::from_millis(100));
            output.write_all(b"second\n").unwrap();
        });
        let (status, out, err) = tests::eval_in(
            r#"
            zmodload zsh/zpty
            setopt extendedglob
            zpty -r p REPLY $'\e*\r'
            print -r -- "$?-$REPLY"
            zpty -n -w p a $'b\0c'
            { zpty -r p } | while read -r line; do print -r -- "$line"; done
            zpty -d
        "#,
            runtime,
        );
        child.join().unwrap();
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "0-\x1bquery\r\nfirst\nsecond\n", "{err}");
    }

    #[test]
    fn failed_match_assigns_the_collected_bytes_and_eof_clears_them() {
        let (runtime, _, mut output) = driver();
        output.write_all(b"unfinished").unwrap();
        drop(output);
        let (_, out, err) = tests::eval_in(
            r#"
            zmodload zsh/zpty
            REPLY=old
            zpty -rm p REPLY '*end'
            print "$?-$REPLY"
            zpty -r p REPLY
            print "$?-$REPLY"
        "#,
            runtime,
        );
        assert_eq!(out, "1-unfinished\n2-\n", "{err}");
    }

    #[test]
    fn empty_argument_stops_write_and_missing_name_does_not_stop_delete() {
        let (runtime, mut input, output) = driver();
        drop(output);
        let (_, out, err) = tests::eval_in(
            r#"
            zmodload zsh/zpty
            zpty -n -w p one '' two
            print $?
            zpty -d missing p
            print $?
            zpty
        "#,
            runtime,
        );
        assert_eq!(out, "1\n1\n", "{err}");
        assert!(err.contains("missing"));
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"one ");
    }
}

#[cfg(all(test, windows))]
mod close_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn waiting_reader_allows_a_writer_to_supply_its_reply() {
        struct Waiting(mpsc::SyncSender<()>, Arc<AtomicBool>);
        impl JobBackend for Waiting {
            fn pid(&self) -> u32 {
                42
            }
            fn event(&self, _: bool) -> io::Result<Option<JobState>> {
                let _ = self.0.try_send(());
                Ok(self.1.load(Ordering::Relaxed).then_some(JobState::Done(0)))
            }
            fn signal(&self, _: i32) -> io::Result<()> {
                panic!("unexpected signal")
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let (read, write) = platform::pipe().unwrap();
        let mut rescue = write.try_clone().unwrap();
        let (waiting, started) = mpsc::sync_channel(1);
        let done = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Session {
            order: NEXT_ORDER.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(State {
                input: Some(Arc::new(write)),
                stop_writer: None,
                console: None,
                child: Some(Box::new(Waiting(waiting, done.clone()))),
            }),
            output: Arc::new(read),
            fd: 10,
            command: vec![],
            echo: false,
            nonblocking: false,
            reader: Default::default(),
            #[cfg(windows)]
            close_gate: Mutex::default(),
            writer: Mutex::default(),
            closing: AtomicBool::default(),
        });
        let run = |op: &[u8], value: &[u8]| {
            let fds = Descriptors::new();
            let mut shell = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
            shell.shell.ptys.insert(b"p".to_vec(), shared.clone());
            shell
                .shell
                .zpty(&[op.to_vec(), b"p".to_vec(), value.to_vec()], &fds)
                .unwrap()
        };
        let (finished, written) = mpsc::channel();
        thread::scope(|scope| {
            let reader = scope.spawn(|| run(b"-r", b"reply"));
            started.recv_timeout(Duration::from_secs(2)).unwrap();
            scope.spawn(|| finished.send(run(b"-wn", b"ok\n")).unwrap());
            let status = written.recv_timeout(Duration::from_secs(2));
            // Release a regressed reader before joining either thread.
            if status.is_err() {
                rescue.write_all(b"abort\n").unwrap();
            }
            assert_eq!(reader.join().unwrap(), 0);
            done.store(true, Ordering::Relaxed);
            assert_eq!(status, Ok(0));
        });
    }
    #[derive(Debug, PartialEq)]
    enum WorkerEvent {
        Signal(i32),
        Released { drained: bool },
    }
    struct Worker {
        input: File,
        shutdown: File,
        output: Mutex<Option<File>>,
        acknowledge: bool,
        reader: Arc<File>,
        events: mpsc::Sender<WorkerEvent>,
    }
    impl JobBackend for Worker {
        fn pid(&self) -> u32 {
            42
        }
        fn event(&self, _: bool) -> io::Result<Option<JobState>> {
            for end in [&self.input, &self.shutdown] {
                assert!(matches!(
                    platform::read_event(end, Duration::ZERO)?,
                    Some(platform::ReadEvent::Hangup)
                ));
            }
            if !self.acknowledge && self.output.lock().unwrap().is_some() {
                return Ok(None);
            }
            if let Some(mut out) = self.output.lock().unwrap().take() {
                out.write_all(b"final flush")?;
            }
            Ok(Some(JobState::Done(0)))
        }
        fn signal(&self, sig: i32) -> io::Result<()> {
            self.events.send(WorkerEvent::Signal(sig)).unwrap();
            self.output.lock().unwrap().take();
            Ok(())
        }
    }
    impl Drop for Worker {
        fn drop(&mut self) {
            let drained = matches!(
                platform::read_event(&self.reader, Duration::ZERO),
                Ok(Some(platform::ReadEvent::Hangup))
            );
            let _ = self.events.send(WorkerEvent::Released { drained });
        }
    }
    fn session(acknowledge: bool) -> (Session, mpsc::Receiver<WorkerEvent>) {
        let (input, write) = platform::pipe().unwrap();
        let (shutdown, stop) = platform::pipe().unwrap();
        let (read, output) = platform::pipe().unwrap();
        let read = Arc::new(read);
        let (events, observed) = mpsc::channel();
        let worker = Worker {
            input,
            shutdown,
            output: Mutex::new(Some(output)),
            acknowledge,
            reader: read.clone(),
            events,
        };
        let session = Session {
            order: NEXT_ORDER.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(State {
                input: Some(Arc::new(write)),
                stop_writer: Some(stop),
                child: Some(Box::new(worker)),
                console: None,
            }),
            output: read,
            fd: 10,
            command: vec![],
            echo: false,
            nonblocking: false,
            reader: Default::default(),
            #[cfg(windows)]
            close_gate: Mutex::default(),
            writer: Mutex::default(),
            closing: AtomicBool::default(),
        };
        (session, observed)
    }

    #[test]
    fn close_escalates_on_schedule_even_with_a_busy_reader() {
        use std::{cell::Cell, time::Instant};

        let (session, observed) = session(false);
        let _busy = session.reader.lock().unwrap();
        let (job, _) = session.state.lock().unwrap().disconnect();
        let job = job.unwrap();
        let clock = Cell::new(Instant::now());
        let start = clock.get();
        wait_for_pty_job(
            job.as_ref(),
            false,
            || clock.get(),
            |tick| {
                assert!(
                    observed.try_recv().is_err(),
                    "job terminated before grace expired"
                );
                clock.set(clock.get() + tick);
            },
        )
        .unwrap();
        assert_eq!(clock.get() - start, CLOSE_GRACE);
        assert_eq!(observed.try_recv(), Ok(WorkerEvent::Signal(9)));
        drop(job);
        assert_eq!(
            observed.try_recv(),
            Ok(WorkerEvent::Released { drained: true })
        );
    }

    #[test]
    fn forced_close_waits_for_the_tree_only_up_to_its_deadline() {
        use std::{cell::Cell, time::Instant};

        // The job backend is shared on Windows; keep the fake clock local to
        // the test and use a separate atomic counter for job events.
        struct Tree(AtomicUsize);
        impl JobBackend for Tree {
            fn pid(&self) -> u32 {
                42
            }
            fn event(&self, block: bool) -> io::Result<Option<JobState>> {
                assert!(!block);
                assert!(self.0.fetch_add(1, Ordering::Relaxed) < 250);
                Ok(None)
            }
            fn signal(&self, signal: i32) -> io::Result<()> {
                assert_eq!(signal, 9);
                assert_eq!(self.0.load(Ordering::Relaxed), 1);
                Ok(())
            }
        }

        let start = Instant::now();
        let clock = Cell::new(start);
        let error = wait_for_pty_job(
            &Tree(AtomicUsize::new(0)),
            true,
            || clock.get(),
            |tick| {
                clock.set(clock.get() + tick);
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(clock.get() - start, CLOSE_REAP);
    }

    #[test]
    fn drop_drains_the_worker_without_signaling_it() {
        let (session, observed) = session(true);
        drop(session);
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(2)),
            Ok(WorkerEvent::Released { drained: true })
        );
    }

    #[test]
    fn graceful_removal_drains_the_flush() {
        let (session, observed) = session(true);
        session.close(false).unwrap();
        assert!(session.state.lock().unwrap().child.is_none());
        assert_eq!(
            observed.try_recv(),
            Ok(WorkerEvent::Released { drained: true })
        );
    }

    #[test]
    fn force_reaps_the_worker_while_a_reader_is_still_leaving() {
        let (session, observed) = session(false);
        let busy = session.reader.lock().unwrap();
        thread::scope(|scope| {
            let close = scope.spawn(|| session.close(true));
            let signal = observed.recv_timeout(Duration::from_secs(1));
            drop(busy);
            assert_eq!(signal, Ok(WorkerEvent::Signal(9)));
            close.join().unwrap().unwrap();
        });
        assert_eq!(
            observed.try_recv(),
            Ok(WorkerEvent::Released { drained: true })
        );
    }
}

#[cfg(test)]
#[path = "tests/v08zpty.rs"]
pub(crate) mod v08zpty;
