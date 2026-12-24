// Follows zsh Src/Modules/tcp.c and Src/Modules/socket.c. Peter Stephenson's
// notices apply. See THIRD-PARTY-NOTICES.md.
use super::*;
use platform::socket;
use std::{fs::File, net::SocketAddr};

#[derive(Clone)]
pub(super) enum Entry {
    Local,
    Tcp(char, SocketAddr, SocketAddr),
}

pub(super) fn port(s: &str) -> Result<u16> {
    match s {
        "ftp" => Ok(21),
        "telnet" => Ok(23),
        "http" => Ok(80),
        "https" => Ok(443),
        _ if s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().map_err(|_| Fault::error("invalid port"))
        }
        _ => {
            #[cfg(unix)]
            let services = std::path::PathBuf::from("/etc/services");
            #[cfg(windows)]
            let services = platform::system_directory()?.join("drivers/etc/services");
            let data = std::fs::read_to_string(services)?;
            data.lines()
                .find_map(|line| {
                    let mut fields = line.split('#').next()?.split_ascii_whitespace();
                    let name = fields.next()?;
                    let port = fields.next()?.strip_suffix("/tcp")?;
                    if name == s || fields.any(|alias| alias == s) {
                        port.parse().ok()
                    } else {
                        None
                    }
                })
                .ok_or_else(|| Fault::error("unknown TCP service"))
        }
    }
}
fn tcp_error(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("ztcp"),
        ..Fault::error(message)
    }
}

// The module reads decimal prefixes (including a sign) even when a
// descriptor has trailing text. Zero denotes a failed conversion.
fn decimal(s: &str) -> i32 {
    let s = s.trim_start();
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    let n = digits.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 {
        return 0;
    }
    s[..s.len() - digits.len() + n]
        .parse::<i64>()
        .unwrap_or(if s.starts_with('-') {
            i64::MIN
        } else {
            i64::MAX
        }) as i32
}

fn tcp_fd(s: &str, flag: char) -> Result<i32> {
    match decimal(s) {
        0 if flag == 'a' => Err(tcp_error("invalid numerical argument")),
        0 => Err(tcp_error(format!("{s} is an invalid argument to -{flag}"))),
        n => Ok(n),
    }
}
fn socket_error(message: impl Into<String>) -> Fault {
    system::named("zsocket", message)
}
impl Shell<'_> {
    pub(crate) fn forget_socket(&mut self, fd: i32) {
        if self.modules.sockets.contains_key(&fd)
            && matches!(
                Arc::make_mut(&mut self.modules.sockets).remove(&fd),
                Some(Entry::Tcp('Z', ..))
            )
        {
            Arc::make_mut(&mut self.modules.ftp).forget(fd);
        }
    }
    pub(super) fn unload_sockets(&mut self, module: &str) {
        for (&fd, entry) in self.modules.sockets.clone().iter() {
            if matches!(
                (module, entry),
                ("zsh/net/tcp", Entry::Tcp(..)) | ("zsh/zftp", Entry::Tcp('Z', ..))
            ) {
                self.persist_descriptor(fd, None);
            }
        }
    }
    pub(super) fn register_socket(&mut self, fd: i32, file: File, entry: Entry) {
        self.persist_descriptor(fd, Some(Arc::new(file)));
        Arc::make_mut(&mut self.modules.sockets).insert(fd, entry);
    }
    pub(super) fn socket_builtin(
        &mut self,
        name: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let tcp = name == "ztcp";
        let fail = |message: String| {
            if tcp {
                tcp_error(message)
            } else {
                socket_error(message)
            }
        };
        let bad = || fail("invalid arguments".into());
        let words = args
            .iter()
            .map(|v| std::str::from_utf8(v).map_err(|_| bad()))
            .collect::<Result<Vec<_>>>()?;
        let mut rest = words.as_slice();
        let mut flags = String::new();
        let mut dest = None;
        let mut address = "0.0.0.0";
        let mut interface = None;
        while let [arg, tail @ ..] = rest {
            let Some(opts) = arg.strip_prefix('-') else {
                break;
            };
            if tcp && opts.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                break;
            }
            rest = tail;
            if opts == "-" || tcp && opts.is_empty() {
                break;
            }
            let opts = if tcp {
                opts.strip_prefix('-').unwrap_or(opts)
            } else {
                opts
            };
            for (i, c) in opts.char_indices() {
                if !(if tcp { "abcdfilLrstv" } else { "adltv" }).contains(c) {
                    return Err(fail(format!("bad option: -{c}")));
                }
                flags.push(c);
                if matches!(c, 'd' | 'b' | 'i') {
                    let mut value = &opts[i + 1..];
                    if value.is_empty() {
                        let Some((v, t)) = rest.split_first() else {
                            return Err(fail(format!("argument expected: -{c}")));
                        };
                        value = v;
                        rest = t;
                    }
                    match c {
                        'b' => address = value,
                        'i' => interface = Some(value),
                        _ => dest = Some(value),
                    }
                    break;
                }
            }
        }
        let has = |c| flags.contains(c);
        if tcp && rest.len() > 2 {
            return Err(tcp_error("too many arguments"));
        }
        let dest = dest
            .map(|s| match decimal(s) {
                0 => Err(fail(format!("{s} is an invalid argument to -d"))),
                n => Ok(n),
            })
            .transpose()?;
        if !tcp {
            if rest.is_empty() {
                return Err(fail(
                    match (has('l'), has('a')) {
                        (true, _) => "-l requires an argument",
                        (_, true) => "-a requires an argument",
                        _ => "zsocket requires an argument",
                    }
                    .into(),
                ));
            }
            rest = &rest[..1];
        } else {
            for flag in ['r', 'b', 'i'] {
                if has(flag) && !has('l') {
                    return Err(tcp_error(format!("-{flag} is only valid with -l")));
                }
            }
            if has('s') || has('c') {
                let Some(source) = rest.first() else {
                    if has('s') {
                        return Err(tcp_error("-s requires an argument"));
                    }
                    for (&fd, entry) in self.modules.sockets.clone().iter() {
                        if matches!(entry,Entry::Tcp(kind, ..) if *kind != 'Z') {
                            self.persist_descriptor(fd, None);
                        }
                    }
                    return Ok(0);
                };
                let fd = tcp_fd(source, if has('s') { 's' } else { 'c' })?;
                let Some(Entry::Tcp(kind, ..)) = self.modules.sockets.get(&fd) else {
                    return Err(tcp_error(format!("fd {source} not found in tcp table")));
                };
                if has('s') {
                    let warning = match kind {
                        'L' => Some("can't shutdown a listening socket".to_owned()),
                        'S' => Some("session is already shutdown".to_owned()),
                        _ => {
                            let result = socket::shutdown_write(platform::file(fds, fd)?);
                            if *kind != 'Z'
                                && let Some(Entry::Tcp(k, ..)) =
                                    Arc::make_mut(&mut self.modules.sockets).get_mut(&fd)
                            {
                                *k = 'S';
                            }
                            result
                                .err()
                                .map(|e| format!("shutdown failed: {}", system_text(&e)))
                        }
                    };
                    if let Some(message) = warning {
                        self.report_at(Fault::error(message), fds, self.line);
                    }
                } else {
                    if *kind == 'Z' && !has('f') {
                        return Err(tcp_error(
                            "use -f to force closure of a zftp control connection",
                        ));
                    }
                    self.persist_descriptor(fd, None);
                }
                return Ok(0);
            }
            if has('l') || has('a') {
                let flag = if has('l') { 'l' } else { 'a' };
                if rest.is_empty() {
                    return Err(tcp_error(format!("-{flag} requires an argument")));
                }
                rest = &rest[..1];
            } else if rest.is_empty() {
                let mut out = platform::file(fds, 1)?;
                for (&fd, entry) in self.modules.sockets.iter() {
                    let Entry::Tcp(kind, local, peer) = entry else {
                        continue;
                    };
                    if has('L') {
                        writeln!(
                            out,
                            "{fd} {kind} {} {} {} {}",
                            local.ip(),
                            local.port(),
                            peer.ip(),
                            peer.port()
                        )?;
                    } else {
                        let arrow = match kind {
                            'L' => "-<",
                            'I' => "<-",
                            'S' => "<>",
                            _ => "->",
                        };
                        let label = if *kind == 'Z' { " ZFTP" } else { "" };
                        writeln!(out, "{local} {arrow} {peer} is on fd {fd}{label}")?;
                    }
                }
                return Ok(0);
            }
        }
        let fd = dest.unwrap_or(self.unused_descriptor(fds)?);
        let (file, entry) = match rest {
            [source] if has('a') && !has('l') => {
                let n = match decimal(source) {
                    0 => return Err(fail("invalid numerical argument".into())),
                    n => n,
                };
                match (tcp, self.modules.sockets.get(&n)) {
                    (true, Some(Entry::Tcp('L', ..))) | (false, Some(Entry::Local)) => (),
                    (true, Some(Entry::Tcp(..))) => {
                        return Err(tcp_error("tcp connection not a listener"));
                    }
                    (true, _) => {
                        return Err(tcp_error(format!(
                            "fd {source} is not registered as a tcp connection"
                        )));
                    }
                    _ if platform::file(fds, n).is_err() => {
                        let text = "could not accept connection: Bad file descriptor";
                        return Err(fail(text.into()));
                    }
                    _ => {
                        let text = "could not accept connection: Socket operation on non-socket";
                        return Err(fail(text.into()));
                    }
                }
                let file = match socket::accept(platform::file(fds, n)?, has('t')) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(1),
                    r => r.map_err(|e| {
                        fail(format!("could not accept connection: {}", system_text(&e)))
                    })?,
                };
                let entry = if tcp {
                    let (l, p) = socket::addresses(&file)?;
                    Entry::Tcp('I', l, p)
                } else {
                    Entry::Local
                };
                (file, entry)
            }
            [path] if !tcp => {
                let listen = has('l');
                let file = socket::local(&self.cwd.join(path), listen).map_err(|e| {
                    let text = system_text(&e);
                    fail(if listen {
                        format!("could not bind to {path}: {text}")
                    } else {
                        format!("connection failed: {text}")
                    })
                })?;
                (file, Entry::Local)
            }
            [p] if has('l') => {
                let port = port(p).unwrap_or_else(|_| decimal(p) as u16);
                if port == 0 {
                    return Err(tcp_error("bad service name or port number"));
                }
                if let Some(iface) = interface {
                    if iface.is_empty() {
                        return Err(tcp_error("argument can't be empty: -i"));
                    }
                    if iface.len() > 15 {
                        return Err(tcp_error(format!(
                            "interface name too long (max 15 bytes): {iface}"
                        )));
                    }
                }
                let ip = address
                    .parse::<std::net::Ipv4Addr>()
                    .map_err(|_| tcp_error(format!("bad address: {address}")))?;
                let listener = socket::listen_tcp(ip, port, has('r'), interface)
                    .map_err(|e| tcp_error(system_text(&e)))?;
                let local = listener.local_addr()?;
                (
                    socket::file(listener),
                    Entry::Tcp('L', local, ([0; 4], 0).into()),
                )
            }
            [host, ..] if !has('a') && !has('l') && tcp => {
                use std::net::ToSocketAddrs;
                let service = rest.get(1).unwrap_or(&"23");
                let port = port(service).unwrap_or_else(|_| decimal(service) as u16);
                if (*host, port).to_socket_addrs().is_err() {
                    return Err(tcp_error(format!("host resolution failure: {host}")));
                }
                let stream = socket::tcp(host, port, false)
                    .map_err(|e| tcp_error(format!("connection failed: {}", system_text(&e))))?;
                let entry = Entry::Tcp('O', stream.local_addr()?, stream.peer_addr()?);
                (socket::file(stream), entry)
            }
            _ => return Err(bad()),
        };
        self.assign(
            "REPLY",
            Data::Scalar(fd.to_string().into_bytes()),
            false,
            fds,
        )?;
        self.register_socket(fd, file, entry);
        if has('v') {
            let mut out = platform::file(fds, 1)?;
            match &self.modules.sockets[&fd] {
                Entry::Tcp('L', local, _) => {
                    writeln!(out, "{} listener is on fd {fd}", local.port())?
                }
                Entry::Tcp('I', _, peer) => writeln!(out, "{} is on fd {fd}", peer.port())?,
                Entry::Tcp(_, _, peer) => {
                    writeln!(out, "{}:{} is now on fd {fd}", rest[0], peer.port().to_be())?
                }
                Entry::Local => writeln!(out, "{name}: {} on fd {fd}", rest.join(" "))?,
            }
        }
        Ok(0)
    }
}
