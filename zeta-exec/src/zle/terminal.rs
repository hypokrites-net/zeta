//! The editor consumes a timed byte stream. Another program can supply the same interface.
use std::{io, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Byte(u8),
    Timeout,
    Resize,
    Eof,
}

pub trait Terminal {
    /// Hosts without a VT response channel can opt out.
    fn supports_queries(&self) -> bool {
        false
    }
    fn bracketed_paste(&mut self, _enabled: bool) {}
    /// Whether ^S and ^Q keep stopping and starting the output while a line
    /// is edited, where the terminal was set up that way.
    fn flow_control(&mut self, _enabled: bool) {}
    /// Whether ^C, or the key set in its place, comes as a signal while the
    /// editor waits for a key.
    fn interrupts(&self) -> bool {
        false
    }
    /// Functions of the user run now, or have ended. ^C is a signal meanwhile.
    fn user_code(&mut self, _running: bool) {}
    /// A transferable writer allows a widget to paint directly, including from
    /// a nested evaluation stack. Thread-affine host terminals use the relay.
    fn widget_writer(&mut self) -> Option<&mut (dyn Terminal + Send)> {
        None
    }
    #[cfg(windows)]
    fn preparation_probe(&mut self) -> Option<std::path::PathBuf> {
        None
    }
    /// Buffered terminal bytes and a non-consuming query for newly arrived input.
    fn pending_input(&self) -> (usize, fn() -> usize) {
        (0, || 0)
    }
    fn enter(&mut self) -> io::Result<()>;
    fn start_input(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()>;
    /// Restore the terminal between two lines. Until `release` its input may
    /// keep what only an editor understands, so nothing else may read it.
    fn pause(&mut self) -> io::Result<()> {
        self.restore()
    }
    /// A command, a hook or the end of the shell follows `pause`.
    fn release(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// Write before the editor takes the terminal over.
    fn write_cooked(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write(bytes)
    }
    fn size(&self) -> io::Result<(usize, usize)>;
    /// Size reported by the terminal. A zero axis has no reported size.
    fn reported_size(&self) -> io::Result<(usize, usize)> {
        self.size()
    }
    fn read(&mut self, timeout: Option<Duration>) -> io::Result<Input>;
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::Console;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Console, performance_nanos};

impl Terminal for Console {
    fn supports_queries(&self) -> bool {
        true
    }
    fn bracketed_paste(&mut self, enabled: bool) {
        self.disable_paste = !enabled;
    }
    #[cfg(unix)]
    fn flow_control(&mut self, enabled: bool) {
        self.flow_control = enabled;
    }
    #[cfg(unix)]
    fn interrupts(&self) -> bool {
        true
    }
    fn user_code(&mut self, running: bool) {
        // The next read reports a terminal that has gone.
        #[cfg(windows)]
        let _ = self.heed_interrupts(running);
        #[cfg(unix)]
        if !running {
            let _ = self.raw_again();
        }
    }
    #[cfg(windows)]
    fn write_cooked(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.with_sequences(|console| console.write(bytes))
    }
    fn pending_input(&self) -> (usize, fn() -> usize) {
        #[cfg(windows)]
        let buffered = self.buffered_bytes();
        #[cfg(unix)]
        let buffered = 0;
        (buffered, Self::available_bytes)
    }
    fn widget_writer(&mut self) -> Option<&mut (dyn Terminal + Send)> {
        Some(self)
    }
    #[cfg(windows)]
    fn preparation_probe(&mut self) -> Option<std::path::PathBuf> {
        self.prepare_probe.take()
    }
    fn enter(&mut self) -> io::Result<()> {
        self.raw()
    }
    fn start_input(&mut self) -> io::Result<()> {
        if self.disable_paste {
            return Ok(());
        }
        self.write(b"\x1b[?2004h")
    }
    fn restore(&mut self) -> io::Result<()> {
        if self.saved.is_none() {
            return Ok(());
        }
        if self.disable_paste {
            return self.cooked();
        }
        let paste = self.write(b"\x1b[?2004l");
        self.cooked().and(paste)
    }
    #[cfg(windows)]
    fn pause(&mut self) -> io::Result<()> {
        self.hold_sequences();
        self.restore()
    }
    #[cfg(windows)]
    fn release(&mut self) -> io::Result<()> {
        self.release_sequences()
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        self.reported_size().map(drawing_size)
    }
    fn reported_size(&self) -> io::Result<(usize, usize)> {
        self.dimensions()
    }
    fn read(&mut self, timeout: Option<Duration>) -> io::Result<Input> {
        self.input(timeout)
    }
    #[cfg(unix)]
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write_screen(bytes)
    }
    #[cfg(windows)]
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        use std::io::Write;
        if self.output.is_some() {
            self.tty_write(bytes)?;
        } else {
            let mut output = io::stderr().lock();
            output.write_all(bytes)?;
            output.flush()?;
        }
        self.record_write();
        Ok(())
    }
}

pub(crate) fn drawing_size((cols, rows): (usize, usize)) -> (usize, usize) {
    let or = |size, default| if size == 0 { default } else { size };
    (or(cols, 80), or(rows, 24))
}
impl Drop for Console {
    fn drop(&mut self) {
        if self.saved.is_some() {
            let _ = self.restore();
        }
        #[cfg(unix)]
        crate::platform::apply_deferred_terminal_modes();
    }
}

use crate::{Data, Descriptors, Shell};

fn attributes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x1b[?")
        && bytes.ends_with(b"c")
        && bytes.len() > 4
        && bytes[3..bytes.len() - 1]
            .iter()
            .all(|b| b.is_ascii_digit() || *b == b';')
}

pub(super) fn query(
    term: &mut dyn Terminal,
    shell: &mut Shell,
    fds: &Descriptors,
    decoder: &mut super::Decoder,
    mut extensions: Vec<Vec<u8>>,
) -> io::Result<()> {
    if extensions.iter().any(|s| s == b"-query") {
        return Ok(());
    }
    let mut request = String::new();
    for (feature, code) in [
        ("bg", "\x1b]11;?\x1b\\"),
        ("fg", "\x1b]10;?\x1b\\"),
        ("cursorcolor", "\x1b]12;?\x1b\\"),
        ("modkeys-kitty", "\x1b[?u"),
        ("truecolor", "\x1bP+q524742\x1b\\"),
        ("id", "\x1b[>0q"),
    ] {
        let enabled = extensions
            .iter()
            .filter_map(|s| std::str::from_utf8(s).ok())
            .find_map(|s| {
                if s.strip_prefix("query-") == Some(feature) {
                    Some(true)
                } else if s.strip_prefix("-query-") == Some(feature)
                    || s.trim_start_matches('-') == feature
                {
                    Some(false)
                } else {
                    None
                }
            })
            .unwrap_or(feature != "modkeys-kitty");
        if enabled {
            request.push_str(code);
        }
    }
    if request.is_empty() {
        return Ok(());
    }
    // Primary device attributes delimit the replies. Erase stray query text.
    request.push_str("\x1b[c  \r");
    term.write(request.as_bytes())?;
    let wait = query_wait(shell);
    read_query(term, decoder, wait, |replies, b| {
        replies.feed(b, shell, fds, &mut extensions)
    })
}

fn query_wait(shell: &mut Shell) -> Duration {
    let wait = shell
        .setting(".term.querywait", "50")
        .parse::<u64>()
        .unwrap_or(50)
        .clamp(1, 100);
    Duration::from_millis(wait * 10)
}

fn read_query(
    term: &mut dyn Terminal,
    decoder: &mut super::Decoder,
    wait: Duration,
    mut feed: impl FnMut(&mut Replies, u8) -> bool,
) -> io::Result<()> {
    let deadline = std::time::Instant::now() + wait;
    let mut replies = Replies::default();
    for _ in 0..8192 {
        let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        // A DA1 can follow a submitted line. Allow the console reader to
        // skip key-up records (a zero timeout stops on the first one),
        // without waiting out the query deadline on an ordinary Enter.
        #[cfg(windows)]
        let left = if matches!(replies.phase, QueryPhase::Submitted) {
            left.min(Duration::from_millis(1))
        } else {
            left
        };
        match term.read(Some(left))? {
            Input::Timeout | Input::Eof => break,
            Input::Resize => continue,
            Input::Byte(b) => {
                if feed(&mut replies, b) {
                    break;
                }
            }
        }
    }
    decoder.push(&replies.keys);
    Ok(())
}

/// Semantic markers are for VT terminals, independent of query negotiation.
#[derive(Default)]
pub(super) struct Integration {
    pub prompt: bool,
    pub output: bool,
    pub pwd: bool,
    pub modkeys: bool,
}

impl Integration {
    pub fn new(vt: bool, extensions: &[Vec<u8>]) -> Self {
        let has = |name: &[u8]| extensions.iter().any(|e| e == name);
        let enabled = vt && !has(b"-integration");
        Self {
            prompt: enabled && !has(b"-integration-prompt"),
            output: enabled && !has(b"-integration-output"),
            pwd: enabled && !has(b"-integration-pwd"),
            modkeys: vt && has(b"modkeys-xterm") && !has(b"-modkeys"),
        }
    }

    pub fn begin_prompt(&self, term: &mut dyn Terminal, secondary: bool) -> io::Result<()> {
        if !self.prompt {
            return Ok(());
        }
        let id = encode(&std::process::id().to_be_bytes());
        let kind = if secondary { 's' } else { 'i' };
        term.write(
            format!(
                "\x1b]133;A;cl=m;aid=z{}\x1b\\\x1b[0m\x1b]133;P;k={kind}\x1b\\",
                &id[..6]
            )
            .as_bytes(),
        )
    }

    pub fn directory(&self, term: &mut dyn Terminal, cwd: &std::path::Path) -> io::Result<()> {
        use std::fmt::Write;
        let mut uri = String::from("\x1b]7;file://");
        let host = super::host_name("");
        if host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            uri.push_str(&host);
        }
        let path = crate::word::directory_bytes(cwd);
        if !path.starts_with(b"/") {
            uri.push('/');
        }
        for b in path {
            if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
                uri.push(b as char);
            } else {
                write!(uri, "%{b:02X}").unwrap();
            }
        }
        uri.push_str("\x1b\\");
        term.write(uri.as_bytes())
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut word = [0; 4];
        word[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(word);
        for i in 0..4 {
            out.push(if i > chunk.len() {
                '='
            } else {
                BASE64[((bits >> (18 - i * 6)) & 63) as usize] as char
            });
        }
    }
    out
}

pub(super) fn copy_clipboard(term: &mut dyn Terminal, reg: char, bytes: &[u8]) -> io::Result<()> {
    if term.supports_queries() {
        let selection = if reg == '*' { 'p' } else { 'c' };
        term.write(format!("\x1b]52;{selection};{}\x1b\\", encode(bytes)).as_bytes())?;
    }
    Ok(())
}

pub(super) fn clipboard(
    term: &mut dyn Terminal,
    shell: &mut Shell,
    decoder: &mut super::Decoder,
    selection: char,
) -> io::Result<Option<Vec<char>>> {
    if !term.supports_queries() {
        return Ok(None);
    }
    let prefix = format!("\x1b]52;{selection};");
    term.write(format!("{prefix}?\x1b\\").as_bytes())?;
    let mut text = None;
    read_query(term, decoder, query_wait(shell), |r, b| {
        // An ESC can introduce a new reply or be the first byte of ST.
        if b == 27 {
            r.keys.push(b);
            return false;
        }
        if r.keys.last() == Some(&27) && b != b'\\' {
            r.start = r.keys.len() - 1;
        }
        r.keys.push(b);
        let seq = &r.keys[r.start..];
        let Some(payload) = seq
            .strip_suffix(b"\x07")
            .or_else(|| seq.strip_suffix(b"\x1b\\"))
            .and_then(|body| body.strip_prefix(prefix.as_bytes()))
        else {
            return false;
        };
        text = decode_clipboard(payload);
        r.keys.truncate(r.start);
        true
    })?;
    Ok(text)
}

fn decode_clipboard(encoded: &[u8]) -> Option<Vec<char>> {
    let mut bytes = Vec::new();
    let mut bits = 0;
    let mut acc = 0u16;
    let end = encoded
        .iter()
        .position(|&b| b == b'=')
        .unwrap_or(encoded.len());
    if end % 4 == 1
        || (end < encoded.len()
            && (!encoded.len().is_multiple_of(4) || !matches!(&encoded[end..], b"=" | b"==")))
    {
        return None;
    }
    for &b in &encoded[..end] {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u16::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((acc >> bits) as u8);
        }
    }
    Some(String::from_utf8(bytes).ok()?.chars().collect())
}

#[cfg(windows)]
#[derive(Default)]
enum QueryPhase {
    #[default]
    Initial,
    Host,
    LocalDa,
    Submitted,
}

#[derive(Default)]
struct Replies {
    // Keep unfinished sequences with typeahead until positively identified.
    keys: Vec<u8>,
    start: usize,
    #[cfg(windows)]
    phase: QueryPhase,
}

impl Replies {
    /// Return true to end negotiation. An ESC inside OSC or DCS may start ST,
    /// so wait for its second byte even across terminal reads.
    fn feed(
        &mut self,
        b: u8,
        shell: &mut Shell,
        fds: &Descriptors,
        extensions: &mut Vec<Vec<u8>>,
    ) -> bool {
        const ESC: u8 = 27;
        // A new introducer cancels an unterminated string. Keep its prefix
        // as input and start parsing again at the embedded ESC.
        let pending = &self.keys[self.start..];
        if matches!(pending, [ESC, b']' | b'P', .., ESC]) && !matches!(b, b'\\' | ESC) {
            self.start = self.keys.len() - 1;
        }
        self.keys.push(b);
        let seq = &self.keys[self.start..];
        let complete = match seq {
            // Don't consume a string belonging to a later widget.
            #[cfg(windows)]
            [ESC, b']' | b'P'] if matches!(self.phase, QueryPhase::Submitted) => return true,
            [ESC] | [ESC, b'[' | b']' | b'P'] | [ESC, b'[', b'?'] => false,
            [ESC, b'[', b'?', ..] => !b.is_ascii_digit() && b != b';',
            [ESC, b']' | b'P', ..] => b == 7 || seq[seq.len() - 2] == ESC,
            _ => true,
        };
        if !complete && seq.len() < 514 {
            return false;
        }
        let da = attributes(seq);
        #[cfg(windows)]
        match self.phase {
            // ConPTY answers DA1 before the host sees the forwarded queries.
            // The feature list varies by console version. Only a DA1 at
            // stream offset zero is local, even across resize events.
            QueryPhase::Initial if da && self.start == 0 => {
                self.phase = QueryPhase::LocalDa;
                self.keys.clear();
                return false;
            }
            QueryPhase::Initial => self.phase = QueryPhase::Host,
            QueryPhase::Submitted if !da => return true,
            QueryPhase::LocalDa if matches!(b, b'\r' | b'\n') => {
                self.phase = QueryPhase::Submitted;
            }
            _ => {}
        }
        if da {
            self.keys.truncate(self.start);
            return true;
        }
        if seq.starts_with(&[ESC])
            && let Some(n) = reply(&seq[1..], shell, fds, extensions)
        {
            self.keys.drain(self.start..self.start + 1 + n);
        }
        // A malformed or short terminator may already include the next ESC.
        self.start = self.keys.len() - usize::from(self.keys.last() == Some(&ESC));
        false
    }
}

fn reply(
    bytes: &[u8],
    shell: &mut Shell,
    fds: &Descriptors,
    extensions: &mut Vec<Vec<u8>>,
) -> Option<usize> {
    let mut set = |name, value: &str| {
        let _ = shell.assign(name, Data::Scalar(value.as_bytes().to_vec()), false, fds);
    };
    let (feature, used) = if let Some(flags) = bytes.strip_prefix(b"[?") {
        let n = flags.iter().take_while(|b| b.is_ascii_digit()).count();
        if n == 0 || flags.get(n) != Some(&b'u') {
            return None;
        }
        ("modkeys-kitty", n + 3)
    } else {
        let end = bytes.iter().take(512).position(|b| matches!(b, 7 | 27))?;
        let body = std::str::from_utf8(&bytes[..end]).ok()?;
        let st = bytes[end..].starts_with(b"\x1b\\");
        let used = end + 1 + usize::from(st);
        if let Some(color) = body.strip_prefix(']') {
            // Some terminals omit the backslash of ST for OSC colors.
            let (code, rgb) = color.split_once(";rgb:")?;
            let name = match code {
                "10" => ".term.fg",
                "11" => ".term.bg",
                "12" => ".term.cursor",
                _ => return None,
            };
            let mut parts = rgb.split('/');
            let mut component = || {
                let s = parts.next()?;
                if !(1..=4).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                u8::from_str_radix(&s[..s.len().min(2)], 16).ok()
            };
            let (r, g, b) = (component()?, component()?, component()?);
            if parts.next().is_some() {
                return None;
            }
            set(name, &format!("#{r:02x}{g:02x}{b:02x}"));
            if code == "11" {
                let brightness = 2126 * u32::from(r) + 7152 * u32::from(g) + 722 * u32::from(b);
                set(
                    ".term.mode",
                    if brightness <= 1270000 {
                        "dark"
                    } else {
                        "light"
                    },
                );
            }
            return Some(used);
        }
        if !st {
            return None;
        }
        if let Some(version) = body.strip_prefix("P>|") {
            if version.is_empty() || !version.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
                return None;
            }
            if let Some((id, v)) = version.split_once(['(', ' ']) {
                set(".term.id", id);
                set(".term.version", v.trim_end_matches(')'));
            } else {
                set(".term.id", version);
            }
            return Some(used);
        }
        if matches!(body, "P0+r" | "P0+r524742") {
            return Some(used);
        }
        let rgb = body.strip_prefix("P1+r524742=")?;
        if rgb.is_empty() || !rgb.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        ("truecolor", used)
    };
    if !extensions
        .iter()
        .any(|s| s.strip_prefix(b"-").unwrap_or(s) == feature.as_bytes())
    {
        extensions.push(feature.as_bytes().to_vec());
        let _ = shell.assign(
            ".term.extensions",
            Data::Array(extensions.clone()),
            false,
            fds,
        );
    }
    Some(used)
}
