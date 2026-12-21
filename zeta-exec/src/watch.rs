// zsh/watch: the log builtin and the watch, WATCH, WATCHFMT and LOGCHECK
// parameters. Behaviour follows zshmodules(1) and zshparam(1). This file is
// original. See LICENSE.md.
use std::io::Write;
#[cfg(test)]
use std::sync::Arc;

use super::*;
use platform::{LoginError, LoginRecord};

const DEFAULT_FMT: &[u8] = b"%n has %a %l from %m";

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
    if host.is_empty() || host.contains(&b':') {
        return host;
    }
    if host.iter().all(|b| b.is_ascii_digit() || *b == b'.') {
        return host;
    }
    match host.iter().position(|b| *b == b'.') {
        Some(dot) => &host[..dot],
        None => host,
    }
}

fn format_watch(fmt: &[u8], rec: &LoginRecord, on: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(fmt.len() + rec.user.len());
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            out.push(fmt[i]);
            i += 1;
            continue;
        }
        let Some(code) = fmt.get(i + 1).copied() else {
            out.push(b'%');
            break;
        };
        i += 2;
        match code {
            b'%' => out.push(b'%'),
            b'n' => out.extend_from_slice(&rec.user),
            b'a' => out.extend_from_slice(if on { b"logged on" } else { b"logged off" }),
            b'l' => out.extend_from_slice(line_name(&rec.line)),
            b'M' => out.extend_from_slice(&rec.host),
            b'm' => out.extend_from_slice(short_host(&rec.host)),
            other => {
                out.push(b'%');
                out.push(other);
            }
        }
    }
    out
}

fn same_session(left: &LoginRecord, right: &LoginRecord) -> bool {
    left.user == right.user && left.line == right.line
}

impl Shell<'_> {
    pub(super) fn install_watch_defaults(&mut self) {
        if !self.modules.loaded.contains_key("zsh/watch") {
            return;
        }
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
        for name in ["watch", "WATCH", "WATCHFMT", "LOGCHECK"] {
            self.variables.remove(name);
        }
        self.watch_seen.clear();
        self.watch_checked = None;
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
        if !args.is_empty() {
            return Err(named("too many arguments"));
        }
        self.check_logins(fds, true)
    }

    pub(super) fn check_logins(&mut self, fds: &Descriptors, force: bool) -> Result<i32> {
        if !force && !self.modules.loaded.contains_key("zsh/watch") {
            return Ok(0);
        }
        self.install_watch_defaults();
        let patterns = self.watch_patterns();
        if patterns.is_empty() && !force {
            return Ok(0);
        }
        let now = self.wall_secs();
        if !force
            && let Some(prev) = self.watch_checked
            && now.saturating_sub(prev) < self.logcheck_secs()
        {
            return Ok(0);
        }
        let records = match self.login_rows() {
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
        if force {
            let matched: Vec<_> = records
                .iter()
                .filter(|rec| self.matches_watch(&patterns, rec))
                .cloned()
                .collect();
            for rec in &matched {
                self.write_watch(fds, rec, true)?;
            }
        } else {
            let arrived: Vec<_> = records
                .iter()
                .filter(|rec| {
                    !self.watch_seen.iter().any(|old| same_session(old, rec))
                        && self.matches_watch(&patterns, rec)
                })
                .cloned()
                .collect();
            let seen = self.watch_seen.clone();
            let gone: Vec<_> = seen
                .iter()
                .filter(|old| {
                    !records.iter().any(|rec| same_session(old, rec))
                        && self.matches_watch(&patterns, old)
                })
                .cloned()
                .collect();
            for rec in &arrived {
                self.write_watch(fds, rec, true)?;
            }
            for rec in &gone {
                self.write_watch(fds, rec, false)?;
            }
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
            return 60;
        };
        let bytes = data.scalar();
        let text = String::from_utf8_lossy(&bytes);
        text.trim().parse::<i64>().unwrap_or(60).max(0)
    }

    fn watch_patterns(&mut self) -> Vec<Vec<u8>> {
        if let Some(data) = self.get("watch") {
            return match data {
                Data::Array(items) => items.into_iter().filter(|item| !item.is_empty()).collect(),
                Data::Scalar(value) => split_watch(&value)
                    .into_iter()
                    .filter(|item| !item.is_empty())
                    .collect(),
                Data::Association(_) => Vec::new(),
            };
        }
        self.get("WATCH")
            .map(|data| {
                split_watch(&data.scalar())
                    .into_iter()
                    .filter(|item| !item.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn matches_watch(&mut self, patterns: &[Vec<u8>], rec: &LoginRecord) -> bool {
        if patterns.iter().any(|p| p.as_slice() == b"all") {
            return true;
        }
        let me = self.current_login_name();
        if patterns.iter().any(|p| p.as_slice() == b"notme") && rec.user != me {
            return true;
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
        if pattern.is_empty() || pattern == b"all" || pattern == b"notme" {
            return false;
        }
        let host_at = pattern.iter().position(|b| *b == b'@');
        let line_at = pattern.iter().position(|b| *b == b'%');
        let user_end = match (host_at, line_at) {
            (Some(host), Some(line)) => host.min(line),
            (Some(host), None) => host,
            (None, Some(line)) => line,
            (None, None) => pattern.len(),
        };
        let user = &pattern[..user_end];
        let host = host_at.map(|at| {
            let rest = &pattern[at + 1..];
            let end = rest.iter().position(|b| *b == b'%').unwrap_or(rest.len());
            &rest[..end]
        });
        let line = line_at.map(|at| &pattern[at + 1..]);
        if user.is_empty() && host.is_none() && line.is_none() {
            return false;
        }
        if !user.is_empty() && !self.glob_eq(user, &rec.user) {
            return false;
        }
        if let Some(host) = host
            && !self.glob_eq(host, &rec.host)
        {
            return false;
        }
        if let Some(line) = line
            && !self.glob_eq(line, &rec.line)
        {
            return false;
        }
        true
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

    fn write_watch(&mut self, fds: &Descriptors, rec: &LoginRecord, on: bool) -> Result<()> {
        let fmt = self.watch_format();
        let mut line = format_watch(&fmt, rec, on);
        line.push(b'\n');
        platform::file(fds, 2)?.write_all(&line)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(user: &[u8], line: &[u8], host: &[u8], time: i64) -> LoginRecord {
        LoginRecord {
            user: user.to_vec(),
            line: line.to_vec(),
            host: host.to_vec(),
            time,
        }
    }

    #[test]
    fn split_preserves_empty_fields_except_empty_input() {
        assert!(split_watch(b"").is_empty());
        assert_eq!(
            split_watch(b":alice::bob:"),
            vec![
                b"".to_vec(),
                b"alice".to_vec(),
                b"".to_vec(),
                b"bob".to_vec(),
                b"".to_vec()
            ]
        );
        assert_eq!(split_watch(b"one"), vec![b"one".to_vec()]);
    }

    #[test]
    fn names_and_hosts_handle_boundaries() {
        assert_eq!(line_name(b"tty42"), b"42");
        assert_eq!(line_name(b"tty"), b"");
        assert_eq!(line_name(b"pts/3"), b"pts/3");
        for (host, expected) in [
            (b"".as_slice(), b"".as_slice()),
            (b"node.example", b"node"),
            (b"192.0.2.7", b"192.0.2.7"),
            (b"2001:db8::1", b"2001:db8::1"),
            (b".example", b""),
            (b"localhost", b"localhost"),
        ] {
            assert_eq!(short_host(host), expected);
        }
    }

    #[test]
    fn formatting_handles_codes_unknown_and_trailing_percent() {
        let rec = record(b"ana", b"tty7", b"host.example", 19);
        assert_eq!(
            format_watch(b"%n %a %l %M %m %% %q %", &rec, true),
            b"ana logged on 7 host.example host % %q %"
        );
        assert_eq!(format_watch(b"%a:%n", &rec, false), b"logged off:ana");
        assert!(format_watch(b"", &rec, false).is_empty());
    }

    #[test]
    fn session_identity_uses_user_and_line() {
        let rec = record(b"ana", b"tty7", b"host", 1);
        assert!(same_session(&rec, &record(b"ana", b"tty7", b"other", 99)));
        assert!(!same_session(&rec, &record(b"bob", b"tty7", b"host", 1)));
        assert!(!same_session(&rec, &record(b"ana", b"tty8", b"host", 1)));
    }
}
