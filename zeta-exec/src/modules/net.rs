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
fn descriptor(s: &str) -> Result<i32> {
    s.parse()
        .ok()
        .filter(|n| *n >= 0)
        .ok_or_else(|| Fault::error("invalid descriptor"))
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
        let bad = || Fault::error(format!("{name}: invalid arguments"));
        let words = args
            .iter()
            .map(|v| std::str::from_utf8(v).map_err(|_| bad()))
            .collect::<Result<Vec<_>>>()?;
        let mut rest = words.as_slice();
        let mut flags = String::new();
        let mut dest = None;
        while let [arg, tail @ ..] = rest {
            let Some(opts) = arg.strip_prefix('-') else {
                break;
            };
            rest = tail;
            if opts == "-" {
                break;
            }
            for (i, c) in opts.char_indices() {
                if c == 'd' {
                    let mut value = &opts[i + 1..];
                    if value.is_empty() {
                        let Some((v, t)) = rest.split_first() else {
                            return Err(bad());
                        };
                        value = v;
                        rest = t;
                    }
                    dest = Some(descriptor(value)?);
                    break;
                }
                if !(if tcp { "acflLtv" } else { "altv" }).contains(c) {
                    return Err(bad());
                }
                flags.push(c);
            }
        }
        let has = |c| flags.contains(c);
        if [has('a'), has('l'), has('c')]
            .into_iter()
            .filter(|v| *v)
            .count()
            > 1
            || has('t') && !has('a')
        {
            return Err(bad());
        }
        if tcp && !has('a') && !has('l') && (rest.is_empty() || has('c')) {
            if rest.len() > 1 {
                return Err(bad());
            }
            let target = rest.first().map(|s| descriptor(s)).transpose()?;
            let mut found = false;
            for (&fd, entry) in self.modules.sockets.clone().iter() {
                let Entry::Tcp(kind, local, peer) = entry else {
                    continue;
                };
                if target.is_some_and(|n| n != fd) {
                    continue;
                }
                found = true;
                if has('c') {
                    if *kind == 'Z' && !has('f') {
                        if target.is_some() {
                            return Err(Fault::error("protected FTP session"));
                        }
                        continue;
                    }
                    self.persist_descriptor(fd, None);
                    if has('v') {
                        writeln!(platform::file(fds, 1)?, "closed fd {fd}")?
                    }
                } else if has('L') {
                    writeln!(
                        platform::file(fds, 1)?,
                        "{fd} {kind} {} {} {} {}",
                        local.ip(),
                        local.port(),
                        peer.ip(),
                        peer.port()
                    )?;
                } else {
                    writeln!(platform::file(fds, 1)?, "{fd} {kind} {local} -> {peer}")?;
                }
            }
            return Ok(i32::from(target.is_some() && !found));
        }
        let fd = dest.unwrap_or(self.unused_descriptor(fds)?);
        let (file, entry) = match rest {
            [source] if has('a') => {
                let n = descriptor(source)?;
                if !matches!(
                    (tcp, self.modules.sockets.get(&n)),
                    (true, Some(Entry::Tcp('L', ..))) | (false, Some(Entry::Local))
                ) {
                    return Err(bad());
                }
                let file = match socket::accept(platform::file(fds, n)?, has('t')) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(1),
                    r => r?,
                };
                let entry = if tcp {
                    let (l, p) = socket::addresses(&file)?;
                    Entry::Tcp('I', l, p)
                } else {
                    Entry::Local
                };
                (file, entry)
            }
            [path] if !tcp => (socket::local(&self.cwd.join(path), has('l'))?, Entry::Local),
            [p] if has('l') => {
                let listener = socket::tcp("0.0.0.0", port(p)?, true)?;
                let local = listener.local_addr()?;
                (
                    socket::file(listener),
                    Entry::Tcp('L', local, ([0; 4], 0).into()),
                )
            }
            [host] | [host, _] if !has('a') && !has('l') && tcp => {
                let stream = socket::tcp(host, port(rest.get(1).unwrap_or(&"23"))?, false)?;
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
            writeln!(
                platform::file(fds, 1)?,
                "{name}: {} on fd {fd}",
                rest.join(" ")
            )?;
        }
        Ok(0)
    }
}
