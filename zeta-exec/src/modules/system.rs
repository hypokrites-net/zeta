// Follows zsh Src/Modules/system.c. Peter Stephenson's notice applies.
// See THIRD-PARTY-NOTICES.md.
use super::*;
use std::{
    fs::TryLockError,
    time::{Duration, Instant},
};

pub(super) fn host_errno(error: &io::Error) -> i32 {
    match error.kind() {
        io::ErrorKind::NotFound => libc::ENOENT,
        io::ErrorKind::PermissionDenied => libc::EACCES,
        io::ErrorKind::AlreadyExists => libc::EEXIST,
        io::ErrorKind::InvalidInput => libc::EINVAL,
        io::ErrorKind::BrokenPipe => libc::EPIPE,
        _ => error.raw_os_error().unwrap_or(libc::EIO),
    }
}

pub(super) fn errno_diagnostic(code: i32) -> String {
    let mut text = platform::readiness::error_text(code);
    text.make_ascii_lowercase();
    String::from_utf8_lossy(&text).into_owned()
}

fn flock_error(message: impl std::fmt::Display) -> Fault {
    Fault {
        builtin: Some("zsystem"),
        ..Fault::error(format!("flock: {message}"))
    }
}

/// An error of a builtin of zsh/system, zsh/datetime or zsh/net.
pub(super) fn named(builtin: &'static str, message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some(builtin),
        ..Fault::error(message)
    }
}

fn name(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|s| params::identifier(s))
        .ok_or_else(|| Fault::error("invalid variable name"))
}
fn number<T: std::str::FromStr>(bytes: &[u8]) -> Result<T> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Fault::error("invalid number"))
}
fn operand<'a>(args: &mut &'a [Vec<u8>]) -> Result<&'a [u8]> {
    args.split_off_first()
        .map(Vec::as_slice)
        .ok_or_else(|| Fault::error("missing option argument"))
}

impl Shell<'_> {
    pub(super) fn zselect(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut array = "reply";
        let mut assoc = None;
        let mut timeout = None;
        let mut watch = BTreeMap::<i32, BTreeSet<u8>>::new();
        let mut mode = b'r';
        while !args.is_empty() {
            let arg = operand(&mut args)?;
            let fd = if let Some(mut flags) = arg.strip_prefix(b"-") {
                loop {
                    match flags {
                        [] => break None,
                        [flag @ (b'r' | b'w' | b'e'), tail @ ..] => {
                            mode = *flag;
                            flags = tail;
                        }
                        [flag @ (b'a' | b'A' | b't'), tail @ ..] => {
                            let value = if tail.is_empty() {
                                operand(&mut args).map_err(|_| {
                                    Fault::error(format!(
                                        "argument expected after -{}",
                                        *flag as char
                                    ))
                                })?
                            } else {
                                tail
                            };
                            if *flag == b't' {
                                let (digits, suffix) = decimal_prefix(value);
                                if digits.is_empty() {
                                    return Err(Fault::error("number expected after -t"));
                                }
                                if !suffix.is_empty() {
                                    return Err(Fault::error(format!(
                                        "garbage after -t argument: {}",
                                        String::from_utf8_lossy(suffix)
                                    )));
                                }
                                let ticks = number::<u64>(digits)?;
                                timeout = Some(Duration::new(
                                    ticks / 100,
                                    (ticks % 100) as u32 * 10_000_000,
                                ));
                            } else {
                                let target = name(value).map_err(|_| {
                                    Fault::error(format!(
                                        "invalid array name: {}",
                                        String::from_utf8_lossy(value)
                                    ))
                                })?;
                                if *flag == b'a' {
                                    array = target;
                                } else {
                                    assoc = Some(target);
                                }
                            }
                            break None;
                        }
                        _ => break Some(flags),
                    }
                }
            } else {
                Some(arg)
            };
            if let Some(value) = fd {
                let (digits, suffix) = decimal_prefix(value);
                if digits.is_empty() {
                    return Err(Fault::error(format!(
                        "expecting file descriptor: {}",
                        String::from_utf8_lossy(value)
                    )));
                }
                let fd = number::<i64>(digits)?;
                if fd >= 1024 {
                    return Err(Fault::error(format!(
                        "file descriptor out of range [0-1023]: {fd}"
                    )));
                }
                if !suffix.is_empty() {
                    return Err(Fault::error(format!(
                        "garbage after file descriptor: {}",
                        String::from_utf8_lossy(suffix)
                    )));
                }
                watch.entry(fd as i32).or_default().insert(mode);
            }
        }
        if watch.keys().any(|&fd| platform::file(fds, fd).is_err()) {
            self.modules.last_errno = libc::EBADF;
            return Err(Fault::error("error on select: bad file descriptor"));
        }
        let start = Instant::now();
        loop {
            let mut entries = BTreeMap::<Vec<u8>, Vec<u8>>::new();
            let mut words = Vec::new();
            for &mode in b"rwe" {
                let mut first = true;
                for (&fd, wanted) in &watch {
                    if wanted.contains(&mode)
                        && platform::readiness::check(
                            platform::file(fds, fd)?,
                            mode,
                            self.modules.sockets.contains_key(&fd),
                        )?
                    {
                        let key = fd.to_string().into_bytes();
                        if first {
                            words.push(vec![b'-', mode]);
                            first = false;
                        }
                        words.push(key.clone());
                        entries.entry(key).or_default().push(mode);
                    }
                }
            }
            if !words.is_empty() {
                if let Some(dest) = assoc {
                    self.assign(dest, Data::association(entries), false, fds)?;
                } else {
                    self.assign(array, Data::Array(words), false, fds)?;
                }
                return Ok(0);
            }
            if self.polls_signals() && self.signal_ready() {
                self.pending_signals(fds);
                if self.jump.is_some() {
                    return Ok(self.last);
                }
            }
            let delay = timeout
                .map(|t| t.saturating_sub(start.elapsed()))
                .unwrap_or(Duration::MAX);
            if delay.is_zero() {
                return Ok(1);
            }
            std::thread::sleep(delay.min(Duration::from_millis(2)));
        }
    }

    pub(super) fn zsystem(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        match operand(&mut args).map_err(|_| Fault::error("not enough arguments"))? {
            b"supports" => {
                return Ok(match args {
                    [cmd] => i32::from(!matches!(cmd.as_slice(), b"flock" | b"supports")),
                    _ => {
                        let quantity = if args.is_empty() {
                            "not enough"
                        } else {
                            "too many"
                        };
                        return Err(Fault {
                            code: 255,
                            ..Fault::error(format!("supports: {quantity} arguments"))
                        });
                    }
                });
            }
            b"flock" => {}
            cmd => {
                return Err(Fault {
                    builtin: Some("zsystem"),
                    ..Fault::error(format!(
                        "unknown subcommand: {}",
                        String::from_utf8_lossy(cmd)
                    ))
                });
            }
        }
        let mut dest = None;
        let mut shared = false;
        let mut timeout = None;
        let mut interval = Duration::from_secs(1);
        let mut unlock = false;
        while args.first().is_some_and(|a| a.starts_with(b"-")) {
            let option = operand(&mut args)?;
            if matches!(option, b"-" | b"--") {
                break;
            }
            for (index, &flag) in option.iter().enumerate().skip(1) {
                match flag {
                    b'r' => shared = true,
                    b'u' => unlock = true,
                    b'f' | b't' | b'i' => {
                        // An option taking a value consumes the rest of the word.
                        let value = match &option[index + 1..] {
                            [] => operand(&mut args).map_err(|_| {
                                flock_error(match flag {
                                    b'f' => "option f requires a variable name",
                                    b't' => "option t requires a numeric timeout",
                                    _ => "option i requires a numeric retry interval",
                                })
                            })?,
                            rest => rest,
                        };
                        if flag == b'f' {
                            dest =
                                Some(name(value).map_err(|_| {
                                    flock_error("option f requires a variable name")
                                })?);
                            break;
                        }
                        let expr = String::from_utf8_lossy(value);
                        let seconds = self.math(&expr)?.float();
                        if flag == b't' {
                            if !seconds.is_finite() || seconds > 1_073_741_823.0 {
                                return Err(flock_error(format!(
                                    "invalid timeout value: '{expr}'"
                                )));
                            }
                            timeout = (seconds >= 0.0).then(|| Duration::from_secs_f64(seconds));
                        } else {
                            // Match zsh's 64-bit signed microsecond limit on both hosts.
                            let micros = (seconds * 1e6).ceil();
                            if !(1.0..=0.999 * i64::MAX as f64).contains(&micros) {
                                return Err(flock_error(format!(
                                    "invalid interval value: '{expr}'"
                                )));
                            }
                            interval = Duration::from_micros(micros as u64);
                        }
                        break;
                    }
                    _ => {
                        let flag = char::from(flag);
                        return Err(flock_error(format!("unknown option: {flag}")));
                    }
                }
            }
        }
        let [path] = args else {
            let quantity = if args.is_empty() {
                "not enough"
            } else {
                "too many"
            };
            return Err(flock_error(format!("{quantity} arguments")));
        };
        if unlock {
            let fd = i32::try_from(self.math(&String::from_utf8_lossy(path))?.integer())
                .map_err(|_| Fault::error("invalid descriptor"))?;
            if !self.modules.locks.contains_key(&fd) {
                return Err(flock_error(format!(
                    "file descriptor {fd} not in use for locking"
                )));
            }
            let locked = platform::file(fds, fd)?;
            if !self.modules.locks.keys().any(|&other| {
                other != fd && platform::file(fds, other).is_ok_and(|f| std::ptr::eq(f, locked))
            }) {
                locked.unlock()?;
            }
            self.persist_descriptor(fd, None);
            return Ok(0);
        }
        let fd = self.unused_descriptor(fds)?;
        let native = word::native(path)?;
        let opts = platform::FileOpen {
            read: true,
            write: !shared,
            ..Default::default()
        };
        let file = self
            .open_file(native, &self.locate(native), &opts, fds)
            .map_err(|error| {
                let action = if shared { "reading" } else { "writing" };
                let path = String::from_utf8_lossy(path);
                self.modules.last_errno = host_errno(&error);
                Fault::error(format!(
                    "failed to open {path} for {action}: {}",
                    errno_diagnostic(self.modules.last_errno)
                ))
            })?;
        // Reacquiring our exclusive lock through another open file description
        // would block on ourselves. Keep the lock alive until the last alias closes.
        let owner = (std::process::id(), shared);
        let mut existing = None;
        if !shared {
            for (&other, &held) in self.modules.locks.iter() {
                if held != owner {
                    continue;
                }
                let Some(Some(open)) = fds.get(&other) else {
                    continue;
                };
                #[cfg(unix)]
                let same = {
                    use std::os::unix::fs::MetadataExt;
                    let (a, b) = (open.metadata()?, file.metadata()?);
                    (a.dev(), a.ino()) == (b.dev(), b.ino())
                };
                #[cfg(windows)]
                let same = platform::same_history_file(open, &file)?;
                if same {
                    existing = Some(open.clone());
                    break;
                }
            }
        }
        let file = if let Some(open) = existing {
            open
        } else {
            if let Some(limit) = timeout {
                let start = Instant::now();
                loop {
                    match if shared {
                        file.try_lock_shared()
                    } else {
                        file.try_lock()
                    } {
                        Ok(()) => break,
                        Err(TryLockError::Error(e)) => return Err(e.into()),
                        Err(TryLockError::WouldBlock) => {
                            let left = limit.saturating_sub(start.elapsed());
                            if left.is_zero() {
                                return Ok(2);
                            }
                            std::thread::sleep(interval.min(left));
                        }
                    }
                }
            } else if shared {
                file.lock_shared()?
            } else {
                file.lock()?
            }
            Arc::new(file)
        };
        if let Some(var) = dest {
            self.assign(var, Data::Scalar(fd.to_string().into_bytes()), false, fds)?;
        }
        self.persist_descriptor(fd, Some(file));
        Arc::make_mut(&mut self.modules.locks).insert(fd, owner);
        Ok(0)
    }

    pub(super) fn example(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut flags = BTreeSet::new();
        while let Some([b'-', opts @ ..]) = args.first().map(Vec::as_slice) {
            if opts.is_empty() {
                break;
            }
            args = &args[1..];
            if opts == b"-" {
                break;
            }
            for &flag in opts {
                if !b"flags".contains(&flag) {
                    return Err(Fault::error("bad example option"));
                }
                flags.insert(flag);
            }
        }
        let mut out = platform::file(fds, 1)?;
        out.write_all(b"Options: ")?;
        out.write_all(&flags.into_iter().collect::<Vec<_>>())?;
        out.write_all(b"\nArguments:")?;
        for arg in args {
            out.write_all(b" ")?;
            out.write_all(arg)?;
        }
        out.write_all(b"\nName: example\n")?;
        for (label, key) in [
            ("Integer", "exint"),
            ("String", "exstr"),
            ("Array", "exarr"),
        ] {
            write!(out, "\n{label} Parameter:")?;
            for field in self.current(key).data.fields() {
                out.write_all(b" ")?;
                out.write_all(&field)?;
            }
        }
        writeln!(out)?;
        self.assign(
            "exint",
            Data::Scalar(args.len().to_string().into_bytes()),
            false,
            fds,
        )?;
        self.assign(
            "exstr",
            Data::Scalar(args.first().cloned().unwrap_or_default()),
            false,
            fds,
        )?;
        self.assign("exarr", Data::Array(args.to_vec()), false, fds)?;
        Ok(0)
    }

    pub(super) fn syserror(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut dest = None;
        let mut msg = Vec::new();
        while let Some([b'-', flag @ (b'p' | b'e'), tail @ ..]) = args.first().map(Vec::as_slice) {
            args = &args[1..];
            let value = if tail.is_empty() {
                operand(&mut args)?
            } else {
                tail
            };
            if *flag == b'p' {
                msg = value.to_vec();
            } else {
                dest = Some(name(value).map_err(|_| {
                    Fault::error(format!(
                        "not an identifier: {}",
                        String::from_utf8_lossy(value)
                    ))
                })?);
            }
        }
        if args
            .first()
            .is_some_and(|arg| matches!(arg.as_slice(), b"-" | b"--"))
        {
            args = &args[1..];
        }
        let code = match args {
            [] => self
                .get("ERRNO")
                .map(|v| number(&v.scalar()))
                .transpose()?
                .unwrap_or(self.modules.last_errno),
            [arg] if arg.is_empty() || !arg.iter().all(u8::is_ascii_digit) => {
                let Some(index) = errnos().iter().position(|s| s == arg) else {
                    return Ok(2);
                };
                index as i32 + 1
            }
            [arg] => number(arg)?,
            _ => return Err(Fault::error("too many arguments")),
        };
        if code == 0 {
            msg.extend(b"Success");
        } else {
            msg.extend(platform::readiness::error_text(code));
        }
        if let Some(var) = dest {
            self.assign(var, Data::Scalar(msg), false, fds)?;
        } else {
            msg.push(b'\n');
            platform::file(fds, 2)?.write_all(&msg)?;
        }
        Ok(0)
    }
}

fn decimal_prefix(bytes: &[u8]) -> (&[u8], &[u8]) {
    bytes.split_at(bytes.iter().take_while(|b| b.is_ascii_digit()).count())
}

pub(super) fn errnos() -> Vec<Vec<u8>> {
    let mut values = BTreeMap::new();
    macro_rules! include_errors{($($e:ident),*)=>{$(values.entry(libc::$e).or_insert(stringify!($e));)*}}
    include_errors!(
        EPERM,
        ENOENT,
        ESRCH,
        EINTR,
        EIO,
        ENXIO,
        E2BIG,
        ENOEXEC,
        EBADF,
        ECHILD,
        EAGAIN,
        ENOMEM,
        EACCES,
        EFAULT,
        EBUSY,
        EEXIST,
        EXDEV,
        ENODEV,
        ENOTDIR,
        EISDIR,
        EINVAL,
        ENFILE,
        EMFILE,
        ENOTTY,
        EFBIG,
        ENOSPC,
        ESPIPE,
        EROFS,
        EMLINK,
        EPIPE,
        EDOM,
        ERANGE,
        EDEADLK,
        ENAMETOOLONG,
        ENOLCK,
        ENOSYS,
        ENOTEMPTY,
        EILSEQ,
        EADDRINUSE,
        EADDRNOTAVAIL,
        EAFNOSUPPORT,
        EALREADY,
        EBADMSG,
        ECANCELED,
        ECONNABORTED,
        ECONNREFUSED,
        ECONNRESET,
        EDESTADDRREQ,
        EHOSTUNREACH,
        EIDRM,
        EINPROGRESS,
        EISCONN,
        ELOOP,
        EMSGSIZE,
        ENETDOWN,
        ENETRESET,
        ENETUNREACH,
        ENOBUFS,
        ENOLINK,
        ENOMSG,
        ENOPROTOOPT,
        ENOTCONN,
        ENOTRECOVERABLE,
        ENOTSOCK,
        EOPNOTSUPP,
        EOVERFLOW,
        EOWNERDEAD,
        EPROTO,
        EPROTONOSUPPORT,
        EPROTOTYPE,
        ETIMEDOUT,
        ETXTBSY
    );
    #[cfg(any(windows, target_os = "linux"))]
    include_errors!(ENODATA, ENOSR, ENOSTR, ETIME);
    #[cfg(target_os = "linux")]
    include_errors!(
        ENOTBLK,
        ECHRNG,
        EL2NSYNC,
        EL3HLT,
        EL3RST,
        ELNRNG,
        EUNATCH,
        ENOCSI,
        EL2HLT,
        EBADE,
        EBADR,
        EXFULL,
        ENOANO,
        EBADRQC,
        EBADSLT,
        EBFONT,
        ENONET,
        ENOPKG,
        EREMOTE,
        EADV,
        ESRMNT,
        ECOMM,
        EMULTIHOP,
        EDOTDOT,
        ENOTUNIQ,
        EBADFD,
        EREMCHG,
        ELIBACC,
        ELIBBAD,
        ELIBSCN,
        ELIBMAX,
        ELIBEXEC,
        ERESTART,
        ESTRPIPE,
        EUSERS,
        ESOCKTNOSUPPORT,
        EPFNOSUPPORT,
        ESHUTDOWN,
        ETOOMANYREFS,
        EHOSTDOWN,
        ESTALE,
        EUCLEAN,
        ENOTNAM,
        ENAVAIL,
        EISNAM,
        EREMOTEIO,
        EDQUOT,
        ENOMEDIUM,
        EMEDIUMTYPE,
        ENOKEY,
        EKEYEXPIRED,
        EKEYREVOKED,
        EKEYREJECTED,
        ERFKILL,
        EHWPOISON
    );
    (1..=*values.keys().next_back().unwrap())
        .map(|n| {
            values
                .get(&n)
                .map_or_else(|| format!("E{n}").into_bytes(), |s| s.as_bytes().to_vec())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;

    #[test]
    fn flock_time_errors_preserve_expression_and_status() {
        let dir = tempfile::tempdir().unwrap();
        for (args, message) in [
            ("-t 1073741824 file", "invalid timeout value: '1073741824'"),
            ("-t'2**31' file", "invalid timeout value: '2**31'"),
            ("-i -3 file", "invalid interval value: '-3'"),
            ("-i0 file", "invalid interval value: '0'"),
            ("-i 1e14 file", "invalid interval value: '1e14'"),
            ("-z file", "unknown option: z"),
            ("-uq file", "unknown option: q"),
            ("-t", "option t requires a numeric timeout"),
            ("-i", "option i requires a numeric retry interval"),
        ] {
            let (status, out, err) = eval_at(
                &format!("zmodload zsh/system\nzsystem flock {args}"),
                dir.path(),
            );
            assert_eq!(status.last, 1, "{args}");
            assert!(out.is_empty());
            assert_eq!(err, format!("zsh:zsystem:2: flock: {message}\n"));
        }
    }

    #[test]
    fn flock_accepts_time_boundaries_and_attached_arguments() {
        let dir = tempfile::tempdir().unwrap();
        for args in ["-t 1073741823 -i 1e-12", "-rt0 -i1e10", "-t-1 -i 1.0/3"] {
            let (status, out, err) = eval_at(
                &format!(
                    "zmodload zsh/system; : >lock; zsystem flock {args} -ffd lock && zsystem flock -u $fd"
                ),
                dir.path(),
            );
            assert_eq!(status.last, 0, "{args}: {err}");
            assert!(out.is_empty() && err.is_empty(), "{args}: {err}");
        }
    }
}
