// Follows Src/Modules/zpty.c. Copyright (c) 2000 Sven Wischnowsky.
// See LICENSE.md.
use super::*;
use platform::{JobBackend, JobState};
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
    startup: ConsoleStartup,
}

// ConPTY paints a blank screen before the worker's first output. The
// initial title and cursor restore can arrive *inside* that output. Only
// recognize the startup frame at stream offset zero, never strip ordinary
// terminal escapes from the worker's transcript.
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
struct ConsoleStartup {
    phase: StartupPhase,
    held: Vec<u8>,
    ready: std::collections::VecDeque<u8>,
}

#[cfg(windows)]
impl ConsoleStartup {
    fn done(&self) -> bool {
        matches!(self.phase, StartupPhase::Done)
    }

    fn finish(&mut self) {
        self.phase = StartupPhase::Done;
        self.ready.extend(self.held.drain(..));
    }

    fn push(&mut self, byte: u8) {
        const SCREEN: &[u8] = b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[";
        const TITLE: &[u8] = b"\x1b]0;";
        const HIDE: &[u8] = b"\x1b[?25l";
        const SHOW: &[u8] = b"\x1b[?25h";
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
                    self.ready.extend(self.held.drain(..end));
                }
            }
            StartupPhase::Paint => {
                if self.held.ends_with(SHOW) {
                    if let Some(lines) = self
                        .held
                        .strip_prefix(HIDE)
                        .and_then(|body| body.strip_suffix(SHOW))
                        .and_then(Self::painted_lines)
                    {
                        self.held = lines;
                    }
                    self.finish();
                } else if !HIDE.starts_with(&self.held) && !self.held.starts_with(HIDE) {
                    self.finish();
                }
            }
            StartupPhase::Done => unreachable!(),
        }
    }

    // The first repaint can batch lines using absolute positions instead
    // of newlines. Accept only a complete, forward, first-column redraw.
    fn painted_lines(mut body: &[u8]) -> Option<Vec<u8>> {
        if !body.ends_with(b"\r\n") {
            return None;
        }
        let mut lines = Vec::new();
        let mut row = 0;
        while let Some(pos) = body.iter().position(|&b| b == 0x1b) {
            lines.extend_from_slice(&body[..pos]);
            body = body[pos..].strip_prefix(b"\x1b[")?;
            let sep = body.iter().position(|&b| b == b';')?;
            let next = std::str::from_utf8(&body[..sep])
                .ok()?
                .parse::<u16>()
                .ok()?;
            if next <= row {
                return None;
            }
            row = next;
            body = body[sep..].strip_prefix(b";1H")?;
            lines.extend_from_slice(b"\r\n");
        }
        lines.extend_from_slice(body);
        Some(lines)
    }
}

pub(super) struct Session {
    order: usize,
    state: Mutex<State>,
    // Reads must have exclusive access to the partially matched line, and
    // writers must not interleave. Neither direction owns the lifecycle lock.
    reader: Mutex<Reader>,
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
        // ConPTY holds an unfinished CSI in its input parser and can drop it
        // when the next key arrives. Send its ESC as a Win32 key-down event
        // so the child receives the prefix and can apply its own key timeout.
        const ESC_KEY_DOWN: &[u8] = b"\x1b[0;0;27;1;0;1_";
        let mut encoded = Vec::new();
        let mut copied = 0;
        for (index, _) in data
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| *pair == b"\x1b[")
        {
            let end = data[index + 2..]
                .iter()
                .copied()
                .find(|byte| !(0x20..=0x3f).contains(byte));
            if matches!(end, Some(0x40..=0x7e)) {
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
        let mut byte = [0];
        match self.read_output(&mut reader, &mut byte, self.nonblocking, interruptible) {
            Ok(0) => {
                reader.finished = true;
                Ok(false)
            }
            Ok(_) => {
                reader.lookahead = Some(byte[0]);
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
        while !self.closing.load(Ordering::Acquire) {
            if interruptible && signals::pending() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            #[cfg(windows)]
            if let Some(byte) = reader.startup.ready.pop_front() {
                buf[0] = byte;
                return Ok(1);
            }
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
            let buf = if reader.startup.done() {
                &mut *buf
            } else {
                &mut buf[..1]
            };
            let n = match self.output.as_ref().read(buf) {
                Err(e) if pty_eof(&e) => 0,
                result => result?,
            };
            if n == 0 {
                self.pid()?;
            }
            #[cfg(windows)]
            if !reader.startup.done() {
                if n == 0 {
                    reader.startup.finish();
                } else {
                    reader.startup.push(buf[0]);
                    // Do not wait for a cursor restore from an interactive
                    // application that is waiting for input with it hidden.
                    if matches!(reader.startup.phase, StartupPhase::Paint)
                        && !reader.startup.held.is_empty()
                        && !platform::ready(&self.output, Duration::ZERO)?
                    {
                        reader.startup.finish();
                    }
                }
                continue;
            }
            return Ok(n);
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
    fn pid(&self) -> io::Result<Option<u32>> {
        let mut state = self.state.lock().unwrap();
        if !self.closing.load(Ordering::Acquire)
            && let Some(child) = &state.child
            && child
                .event(false)?
                .and_then(JobState::exit_status)
                .is_some()
        {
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
    e.kind() == io::ErrorKind::BrokenPipe || cfg!(unix) && e.raw_os_error() == Some(5)
}
impl Drop for Session {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap();
        #[cfg(windows)]
        {
            state.input.take();
            state.stop_writer.take();
            let mut child = state.child.take();
            let mut console = state.console.take();
            let output = self.output.clone();
            if child.is_some() || console.is_some() {
                // Drop has no caller to retry a timeout. Keep reading until EOF so
                // a worker flushing during shutdown cannot block on a full pipe.
                thread::spawn(move || drain_close(&mut child, &mut console, &output, None));
            }
        }
        #[cfg(unix)]
        if let Some(child) = state.child.take() {
            let _ = child.signal(1);
            thread::spawn(move || child.wait());
        }
        if let Some(console) = state.console.take() {
            thread::spawn(move || drop(console));
        }
    }
}
#[cfg(windows)]
fn close_timeout() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "PTY close timed out; retry zpty -d or force with zpty -df",
    )
}

#[cfg(windows)]
fn drain_close(
    child: &mut Option<Box<dyn JobBackend>>,
    console: &mut Option<platform::Pty>,
    mut output: &File,
    deadline: Option<std::time::Instant>,
) -> io::Result<()> {
    let mut eof = false;
    let mut done = child.is_none();
    let mut buffer = [0; 8192];
    loop {
        let tick = Duration::from_millis(10).min(deadline.map_or(Duration::MAX, |end| {
            end.saturating_duration_since(std::time::Instant::now())
        }));
        if !done && let Some(job) = child {
            done = job.event(false)?.and_then(JobState::exit_status).is_some();
        }
        if done {
            if let Some(console) = console.take() {
                thread::spawn(move || drop(console));
            }
            if eof {
                child.take();
                return Ok(());
            }
        }
        if eof {
            thread::sleep(tick);
        } else if platform::ready(output, tick)? {
            match output.read(&mut buffer) {
                Ok(0) => eof = true,
                Err(e) if pty_eof(&e) => eof = true,
                Err(e) => return Err(e),
                Ok(_) => (),
            }
        }
        if deadline.is_some_and(|end| std::time::Instant::now() >= end) {
            return Err(close_timeout());
        }
    }
}
#[cfg(windows)]
fn lock_until<T>(
    lock: &Mutex<T>,
    deadline: std::time::Instant,
) -> io::Result<std::sync::MutexGuard<'_, T>> {
    loop {
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(io::Error::other("PTY lock poisoned"));
            }
            Err(std::sync::TryLockError::WouldBlock) => (),
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(close_timeout());
        }
        thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

#[cfg(windows)]
impl Session {
    fn close(&self, force: bool, timeout: Duration) -> io::Result<()> {
        let deadline = std::time::Instant::now() + timeout;
        self.closing.store(true, Ordering::Release);
        {
            let mut state = lock_until(&self.state, deadline)?;
            state.input.take();
            state.stop_writer.take();
        }
        // Do not race an existing reader for the final flush. Give it the
        // same deadline as shutdown and keep the job available after a timeout.
        let _reader = lock_until(&self.reader, deadline)?;
        let (mut child, mut console) = {
            let mut state = lock_until(&self.state, deadline)?;
            if force && let Some(child) = &state.child {
                child.signal(9)?;
            }
            (state.child.take(), state.console.take())
        };
        let result = drain_close(&mut child, &mut console, &self.output, Some(deadline));
        if result.is_err() {
            let mut state = self.state.lock().unwrap();
            state.child = child;
            state.console = console;
        }
        result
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
        reader: Mutex::default(),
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
                let fd = {
                    let Some(p) = self.ptys.get(&name) else {
                        status = self.report_at(missing_pty(&name), fds, self.line);
                        continue;
                    };
                    #[cfg(windows)]
                    p.close(has('f'), Duration::from_secs(2))?;
                    #[cfg(unix)]
                    {
                        p.closing.store(true, Ordering::Release);
                        p.state.lock().unwrap().input.take();
                    }
                    p.fd
                };
                self.ptys.remove(&name);
                self.persist_descriptor(fd, None);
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
                reader: Mutex::default(),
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
                reader: Mutex::default(),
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
        output.write_all(b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[2;1H\x1b]0;worker.exe\x07\x1b[?25h\x1b[?25lhello\x1b[4;1Hhello\r\n\x1b[?25h").unwrap();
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
            reader: Mutex::default(),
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
        acknowledge: Arc<AtomicBool>,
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
            if !self.acknowledge.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if let Some(mut out) = self.output.lock().unwrap().take() {
                out.write_all(b"final flush")?;
            }
            Ok(Some(JobState::Done(0)))
        }
        fn signal(&self, sig: i32) -> io::Result<()> {
            self.events.send(WorkerEvent::Signal(sig)).unwrap();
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
    fn session(acknowledge: Arc<AtomicBool>) -> (Session, mpsc::Receiver<WorkerEvent>) {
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
            reader: Mutex::default(),
            writer: Mutex::default(),
            closing: AtomicBool::default(),
        };
        (session, observed)
    }

    #[test]
    fn close_deadline_includes_reader_contention_and_allows_retry() {
        let (session, observed) = session(Arc::new(AtomicBool::new(true)));
        let (finished, report) = mpsc::channel();
        thread::scope(|scope| {
            let busy = session.reader.lock().unwrap();
            scope.spawn(|| finished.send(session.close(false, Duration::ZERO)).unwrap());
            let result = report.recv_timeout(Duration::from_secs(1));
            drop(busy);
            assert_eq!(result.unwrap().unwrap_err().kind(), io::ErrorKind::TimedOut);
        });
        assert_eq!(session.pid().unwrap(), Some(42));
        session.close(false, Duration::from_secs(1)).unwrap();
        assert_eq!(
            observed.try_recv(),
            Ok(WorkerEvent::Released { drained: true })
        );
    }

    #[test]
    fn drop_drains_the_worker_without_signaling_it() {
        let (session, observed) = session(Arc::new(AtomicBool::new(true)));
        drop(session);
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(2)),
            Ok(WorkerEvent::Released { drained: true })
        );
    }

    #[test]
    fn graceful_removal_drains_the_flush_and_retains_a_slow_job() {
        for delayed in [false, true] {
            let acknowledge = Arc::new(AtomicBool::new(!delayed));
            let (session, observed) = session(acknowledge.clone());
            if delayed {
                assert_eq!(
                    session.close(false, Duration::ZERO).unwrap_err().kind(),
                    io::ErrorKind::TimedOut
                );
                assert_eq!(
                    session.state.lock().unwrap().child.as_ref().unwrap().pid(),
                    42
                );
                acknowledge.store(true, Ordering::Relaxed);
            }
            session.close(false, Duration::from_secs(1)).unwrap();
            assert!(session.state.lock().unwrap().child.is_none());
            assert_eq!(
                observed.try_recv(),
                Ok(WorkerEvent::Released { drained: true })
            );
        }
    }
}
