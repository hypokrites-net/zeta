use super::*;
use std::{
    fs::{OpenOptions, TryLockError},
    time::{Duration, Instant},
};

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
        let mut modes = b"r".as_slice();
        while !args.is_empty() {
            let arg = operand(&mut args)?;
            match arg {
                b"-a" => array = name(operand(&mut args)?)?,
                b"-A" => assoc = Some(name(operand(&mut args)?)?),
                b"-t" => {
                    let ticks = number::<u64>(operand(&mut args)?)?;
                    timeout = Some(Duration::from_millis(
                        ticks
                            .checked_mul(10)
                            .ok_or_else(|| Fault::error("timeout too large"))?,
                    ))
                }
                [b'-', flags @ ..]
                    if !flags.is_empty() && flags.iter().all(|b| b"rwe".contains(b)) =>
                {
                    modes = flags
                }
                _ => {
                    if !arg.iter().all(u8::is_ascii_digit) {
                        return Err(Fault::error("invalid descriptor or option"));
                    }
                    let fd = number::<i32>(arg)?;
                    platform::file(fds, fd)?;
                    watch.entry(fd).or_default().extend(modes);
                }
            }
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
            if self.host.is_some() && signals::pending() {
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
        match operand(&mut args)? {
            b"supports" => {
                return Ok(match args {
                    [cmd] => i32::from(!matches!(cmd.as_slice(), b"flock" | b"supports")),
                    _ => 255,
                });
            }
            b"flock" => {}
            _ => return Err(Fault::error("unknown zsystem subcommand")),
        }
        let mut dest = None;
        let mut shared = false;
        let mut timeout = None;
        let mut interval = Duration::from_secs(1);
        let mut unlock = false;
        while args.first().is_some_and(|a| a.starts_with(b"-")) {
            let option = operand(&mut args)?;
            if option == b"--" {
                break;
            }
            match option {
                b"-f" => dest = Some(name(operand(&mut args)?)?),
                b"-r" => shared = true,
                b"-u" => unlock = true,
                b"-t" | b"-i" => {
                    let secs = number::<f64>(operand(&mut args)?)?;
                    if !(0.0..=1073741823.0).contains(&secs) {
                        return Err(Fault::error("invalid timeout"));
                    }
                    let d = Duration::from_secs_f64(secs);
                    if option == b"-t" {
                        timeout = Some(d)
                    } else if d.is_zero() {
                        return Err(Fault::error("invalid interval"));
                    } else {
                        interval = d
                    }
                }
                _ => return Err(Fault::error("invalid flock option")),
            }
        }
        let [path] = args else {
            return Err(Fault::error("expected one flock operand"));
        };
        if unlock {
            let fd = i32::try_from(self.math(&String::from_utf8_lossy(path))?.integer())
                .map_err(|_| Fault::error("invalid descriptor"))?;
            if !self.modules.locks.contains_key(&fd) {
                return Err(Fault::error("not a lock descriptor"));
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
        let file = OpenOptions::new()
            .read(true)
            .write(!shared)
            .open(self.cwd.join(word::native(path)?))?;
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
        while let Some(arg) = args.first() {
            match arg.as_slice() {
                b"-p" => {
                    args = &args[1..];
                    msg = operand(&mut args)?.to_vec()
                }
                b"-e" => {
                    args = &args[1..];
                    dest = Some(name(operand(&mut args)?)?)
                }
                _ => break,
            }
        }
        let code = match args {
            [] => self
                .get("ERRNO")
                .map(|v| number(&v.scalar()))
                .transpose()?
                .unwrap_or(self.modules.last_errno),
            [arg] if arg.first().is_some_and(u8::is_ascii_alphabetic) => {
                let Some(index) = errnos().iter().position(|s| s == arg) else {
                    return Ok(2);
                };
                index as i32 + 1
            }
            [arg] => number(arg)?,
            _ => return Err(Fault::error("too many arguments")),
        };
        msg.extend(platform::readiness::error_text(code));
        if let Some(var) = dest {
            self.assign(var, Data::Scalar(msg), false, fds)?;
        } else {
            msg.push(b'\n');
            platform::file(fds, 2)?.write_all(&msg)?;
        }
        Ok(0)
    }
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
        ENOTSUP,
        EOVERFLOW,
        EOWNERDEAD,
        EPROTO,
        EPROTONOSUPPORT,
        EPROTOTYPE,
        ETIMEDOUT,
        ETXTBSY,
        EWOULDBLOCK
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
