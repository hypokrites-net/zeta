// zsh/watch: the log builtin and the watch, WATCH, WATCHFMT and LOGCHECK
// parameters. Behaviour follows zshmodules(1) and zshparam(1). This file is
// original. See THIRD-PARTY-NOTICES.md.
use std::io::Write;
#[cfg(test)]
use std::sync::Arc;

use super::*;
use platform::{LoginError, LoginRecord};

const DEFAULT_FMT: &[u8] = b"%n has %a %l from %m.";

fn named(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("log"),
        ..Fault::error(message)
    }
}

fn split_watch(value: &[u8]) -> Vec<Vec<u8>> {
    if value.is_empty() {
        return Vec::new();
    }
    value.split(|b| *b == b':').map(<[u8]>::to_vec).collect()
}

fn line_name(line: &[u8]) -> &[u8] {
    line.strip_prefix(b"tty").unwrap_or(line)
}

fn short_host(host: &[u8]) -> &[u8] {
    let end = host.iter().enumerate().find_map(|(i, byte)| {
        (*byte == b'.' && !host.get(i + 1).is_some_and(u8::is_ascii_digit)).then_some(i)
    });
    &host[..end.unwrap_or(host.len())]
}

struct WatchFormat<'a> {
    record: &'a LoginRecord,
    on: bool,
    stamp: i64,
    zone: Option<&'a (i64, String)>,
}

fn braces(fmt: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut rest = fmt.strip_prefix(b"{")?;
    let mut value = Vec::new();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte == b'}' {
            return Some((value, rest));
        }
        if byte == b'\\' {
            let (&literal, tail) = rest.split_first()?;
            value.push(literal);
            rest = tail;
        } else {
            value.push(byte);
        }
    }
    None
}

impl WatchFormat<'_> {
    fn date(&self, fmt: &[u8]) -> String {
        let Ok(stamp) = u64::try_from(self.stamp) else {
            return String::new();
        };
        modules::format_time(fmt, stamp, 0, self.zone).unwrap_or_default()
    }

    fn render<'a>(
        &self,
        mut fmt: &'a [u8],
        stop: Option<u8>,
        out: &mut Vec<u8>,
        emit: bool,
        depth: usize,
        style: &mut impl FnMut(&[u8], &mut Vec<u8>),
    ) -> &'a [u8] {
        let rec = self.record;
        while let Some((&byte, tail)) = fmt.split_first() {
            fmt = tail;
            if byte == b'\\' {
                if let Some((&literal, tail)) = fmt.split_first() {
                    fmt = tail;
                    if emit {
                        out.push(literal);
                    }
                }
                continue;
            }
            if Some(byte) == stop {
                return fmt;
            }
            if byte != b'%' {
                if emit {
                    out.push(byte);
                }
                continue;
            }
            let Some((&code, tail)) = fmt.split_first() else {
                if emit {
                    out.push(b'%');
                }
                break;
            };
            fmt = tail;
            if code == b'(' {
                let [condition, separator, tail @ ..] = fmt else {
                    return &[];
                };
                if depth == 128 {
                    return &[];
                }
                let truth = match condition {
                    b'n' => Some(!rec.user.is_empty()),
                    b'a' => Some(self.on),
                    b'l' => Some(!line_name(&rec.line).is_empty()),
                    b'm' | b'M' => Some(!rec.host.is_empty()),
                    _ => None,
                };
                let tail = self.render(
                    tail,
                    Some(*separator),
                    out,
                    emit && truth == Some(true),
                    depth + 1,
                    style,
                );
                fmt = self.render(
                    tail,
                    Some(b')'),
                    out,
                    emit && truth == Some(false),
                    depth + 1,
                    style,
                );
                continue;
            }
            let spec = if matches!(code, b'D' | b'F' | b'K' | b'H') {
                braces(fmt).map(|(value, tail)| {
                    fmt = tail;
                    value
                })
            } else {
                None
            };
            if !emit {
                continue;
            }
            let date = match code {
                b't' | b'@' => Some(b"%L:%M%p".as_slice()),
                b'T' => Some(b"%K:%M".as_slice()),
                b'w' => Some(b"%a %f".as_slice()),
                b'W' => Some(b"%m/%d/%y".as_slice()),
                b'D' => Some(spec.as_deref().unwrap_or(b"%y-%m-%d")),
                _ => None,
            };
            if let Some(date) = date {
                let text = self.date(date);
                out.extend_from_slice(text.strip_prefix(' ').unwrap_or(&text).as_bytes());
                continue;
            }
            match code {
                b'%' => out.push(b'%'),
                b'n' => out.extend_from_slice(&rec.user),
                b'a' => out.extend_from_slice(if self.on { b"logged on" } else { b"logged off" }),
                b'l' => out.extend_from_slice(line_name(&rec.line)),
                b'M' => out.extend_from_slice(&rec.host),
                b'm' => out.extend_from_slice(short_host(&rec.host)),
                b'F' | b'K' | b'H' => {
                    if let Some(spec) = spec {
                        let mut directive = vec![b'%', code, b'{'];
                        directive.extend(spec);
                        directive.push(b'}');
                        style(&directive, out);
                    }
                }
                b'f' | b'k' | b'S' | b's' | b'B' | b'b' | b'U' | b'u' => style(&[b'%', code], out),
                other => out.extend([b'%', other]),
            }
        }
        &[]
    }
}

fn session_order(left: &LoginRecord, right: &LoginRecord) -> std::cmp::Ordering {
    left.time
        .cmp(&right.time)
        .then_with(|| left.line.cmp(&right.line))
}

impl Shell<'_> {
    pub(super) fn install_watch_defaults(&mut self) {
        if self.watch_booted || !self.modules.loaded.contains_key("zsh/watch") {
            return;
        }
        self.watch_booted = true;
        if !self.variables.contains_key("LOGCHECK") {
            self.variables.insert(
                "LOGCHECK".into(),
                Parameter {
                    data: Data::Scalar(b"60".to_vec()),
                    number: params::Numeric::Integer(10),
                    numeric_value: Some(arithmetic::Number::Int(60)),
                    ..Parameter::default()
                },
            );
        }
        if !self.variables.contains_key("WATCHFMT") {
            self.variables.insert(
                "WATCHFMT".into(),
                Parameter {
                    data: Data::Scalar(DEFAULT_FMT.to_vec()),
                    ..Parameter::default()
                },
            );
        }
    }

    pub(super) fn clear_watch_state(&mut self) {
        for name in ["watch", "WATCH"] {
            self.variables.remove(name);
        }
        self.watch_seen.clear();
        self.watch_checked = None;
        self.watch_booted = false;
    }

    /// `watch` is the array and `WATCH` is the colon-separated scalar.
    pub(super) fn normalize_watch_assignment(&mut self, name: &str, param: &mut Parameter) {
        if !matches!(name, "watch" | "WATCH") {
            return;
        }
        // Assigning either one uses its autoload, so the pair is tied at once.
        if !self.variables.contains_key(name) && self.modules.resolve('p', name) {
            self.install_watch_defaults();
        }
        if !self.modules.loaded.contains_key("zsh/watch") {
            return;
        }
        match name {
            "watch" => {
                if let Data::Scalar(value) = &param.data {
                    let fields = split_watch(value);
                    param.data = Data::Array(fields);
                }
            }
            "WATCH" => {
                if let Data::Array(value) = &param.data {
                    param.data = Data::Scalar(value.join(&b':'));
                }
            }
            _ => return,
        }
        if !matches!(param.data, Data::Scalar(_) | Data::Array(_)) {
            return;
        }
        let peer = if name == "watch" { "WATCH" } else { "watch" };
        if param.tied_to.is_none() {
            param.tied_to = Some((peer.to_owned(), b':'));
        }
        if self
            .variables
            .get(peer)
            .is_none_or(|other| other.tied_to.is_none())
        {
            let mut other = self
                .variables
                .get(peer)
                .cloned()
                .unwrap_or_else(|| Parameter {
                    data: if peer == "watch" {
                        Data::Array(Vec::new())
                    } else {
                        Data::Scalar(Vec::new())
                    },
                    ..Parameter::default()
                });
            other.tied_to = Some((name.to_owned(), b':'));
            self.variables.insert(peer.to_owned(), other);
        }
    }

    #[cfg(test)]
    pub(crate) fn install_logins(&mut self, source: Arc<dyn platform::LoginSource>) {
        self.login_source = Some(source);
    }

    pub(super) fn log_builtin(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        if !args.is_empty() && !matches!(args, [arg] if arg == b"--") {
            return Err(named("too many arguments"));
        }
        self.check_logins(fds, true)
    }

    pub(super) fn check_logins(&mut self, fds: &Descriptors, force: bool) -> Result<i32> {
        if !force && !self.modules.loaded.contains_key("zsh/watch") {
            return Ok(0);
        }
        self.install_watch_defaults();
        let Some(patterns) = self.watch_patterns() else {
            return Ok(0);
        };
        let now = self.wall_secs();
        if !force
            && let Some(prev) = self.watch_checked
            && now.saturating_sub(prev) <= self.logcheck_secs()
        {
            return Ok(0);
        }
        let mut records = match self.login_rows() {
            Ok(rows) => rows,
            Err(LoginError::Unsupported) if !force => {
                self.watch_checked = Some(now);
                return Ok(0);
            }
            Err(LoginError::Unsupported) => {
                return Err(named("login records are not supported"));
            }
            Err(LoginError::Failed(msg)) => {
                if !force {
                    self.watch_checked = Some(now);
                }
                return Err(named(format!("cannot read login records: {msg}")));
            }
        };
        records.sort_by(session_order);
        if !force && self.watch_checked.is_some() && records == self.watch_seen {
            return Ok(0);
        }
        let previous = std::mem::take(&mut self.watch_seen);
        if !force && self.watch_checked.is_none() {
            self.watch_seen = records;
            self.watch_checked = Some(now);
            return Ok(0);
        }

        let mut old = if force { &[][..] } else { previous.as_slice() };
        let mut new = records.as_slice();
        let render = self.watch_format();
        let zone = self
            .get("TZ")
            .and_then(|value| modules::fixed_zone(&value.scalar()));
        let terminal = self.options.contains_id(opt!("interactive"))
            && self
                .get("TERM")
                .is_some_and(|term| !matches!(term.scalar().as_slice(), b"" | b"dumb"));
        let mut output = Vec::new();
        while !old.is_empty() || !new.is_empty() {
            use std::cmp::Ordering::*;
            let (rec, on) = match (old.split_first(), new.split_first()) {
                (Some((before, tail)), Some((after, _)))
                    if session_order(before, after) == Less =>
                {
                    old = tail;
                    (before, false)
                }
                (Some((before, a)), Some((after, b))) if session_order(before, after) == Equal => {
                    old = a;
                    new = b;
                    continue;
                }
                (_, Some((after, tail))) => {
                    new = tail;
                    (after, true)
                }
                (Some((before, tail)), None) => {
                    old = tail;
                    (before, false)
                }
                (None, None) => break,
            };
            if !rec.user.is_empty() && self.matches_watch(&patterns, rec) {
                let format = WatchFormat {
                    record: rec,
                    on,
                    stamp: if on { rec.time } else { now },
                    zone: zone.as_ref(),
                };
                format.render(
                    &render,
                    None,
                    &mut output,
                    true,
                    0,
                    &mut |directive, out| {
                        if terminal {
                            out.extend(
                                self.expand_prompt_percent(
                                    &String::from_utf8_lossy(directive),
                                    fds,
                                )
                                .bytes(),
                            );
                        }
                    },
                );
                output.push(b'\n');
            }
        }
        if !output.is_empty()
            && let Ok(mut out) = platform::file(fds, 1)
        {
            let _ = out.write_all(&output);
        }
        self.watch_seen = records;
        self.watch_checked = Some(now);
        Ok(0)
    }

    fn login_rows(&self) -> std::result::Result<Vec<LoginRecord>, LoginError> {
        if let Some(source) = &self.login_source {
            source.records()
        } else {
            platform::host_logins()
        }
    }

    fn logcheck_secs(&mut self) -> i64 {
        let Some(data) = self.get("LOGCHECK") else {
            return 0;
        };
        let bytes = data.scalar();
        let text = String::from_utf8_lossy(&bytes);
        text.trim().parse::<i64>().unwrap_or(0)
    }

    fn watch_patterns(&mut self) -> Option<Vec<Vec<u8>>> {
        match self.get("watch") {
            Some(Data::Array(items)) => Some(items),
            Some(Data::Scalar(value)) => Some(split_watch(&value)),
            _ => self.get("WATCH").map(|data| split_watch(&data.scalar())),
        }
    }

    fn matches_watch(&mut self, patterns: &[Vec<u8>], rec: &LoginRecord) -> bool {
        match patterns.first().map(Vec::as_slice) {
            Some(b"all") => return true,
            Some(b"notme") if rec.user != self.current_login_name() => return true,
            _ => (),
        }
        patterns.iter().any(|p| self.entry_matches(p, rec))
    }

    fn current_login_name(&mut self) -> Vec<u8> {
        for name in ["USERNAME", "USER", "LOGNAME"] {
            if let Some(data) = self.get(name) {
                let bytes = data.scalar();
                if !bytes.is_empty() {
                    return bytes;
                }
            }
        }
        Vec::new()
    }

    fn entry_matches(&mut self, pattern: &[u8], rec: &LoginRecord) -> bool {
        let mut end = pattern
            .iter()
            .position(|b| matches!(b, b'@' | b'%'))
            .unwrap_or(pattern.len());
        if end != 0 && !self.glob_eq(&pattern[..end], &rec.user) {
            return false;
        }
        let mut fields = &pattern[end..];
        while let Some((&kind, rest)) = fields.split_first() {
            let (delimiter, text) = if kind == b'@' {
                (b'%', &rec.host)
            } else {
                (b'@', &rec.line)
            };
            end = rest
                .iter()
                .position(|b| *b == delimiter)
                .unwrap_or(rest.len());
            let piece = &rest[..end];
            if !self.glob_eq(piece, text) {
                return false;
            }
            fields = &rest[end..];
        }
        !pattern.is_empty()
    }

    fn glob_eq(&mut self, pattern: &[u8], text: &[u8]) -> bool {
        self.compile_pattern(pattern)
            .is_ok_and(|compiled| compiled.matches(text))
    }

    fn watch_format(&mut self) -> Vec<u8> {
        self.get("WATCHFMT")
            .map(Data::scalar)
            .unwrap_or_else(|| DEFAULT_FMT.to_vec())
    }
}
