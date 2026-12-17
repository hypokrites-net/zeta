use super::*;
use std::{
    io::{BufRead, BufReader, Read},
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    sync::Mutex,
    time::Duration,
};

#[derive(Clone, Default)]
struct Session {
    params: Vec<String>,
    control: Option<Arc<Mutex<BufReader<TcpStream>>>>,
    fd: Option<i32>,
    vars: BTreeMap<String, String>,
}
#[derive(Clone)]
pub(super) struct Sessions {
    current: String,
    names: Vec<String>,
    sessions: BTreeMap<String, Session>,
    code: String,
    reply: String,
}
impl Default for Sessions {
    fn default() -> Self {
        Self {
            current: "default".into(),
            names: vec!["default".into()],
            sessions: BTreeMap::from([("default".into(), Session::default())]),
            code: String::new(),
            reply: String::new(),
        }
    }
}
impl Sessions {
    pub(super) fn parameter(&self, n: &str) -> Option<Data> {
        let value = match n {
            "ZFTP_SESSION" => &self.current,
            "ZFTP_CODE" => &self.code,
            "ZFTP_REPLY" => &self.reply,
            "ZFTP_VERBOSE" => "450",
            "ZFTP_PREFS" => "PS",
            "ZFTP_TMOUT" => "60",
            _ => self
                .sessions
                .get(&self.current)?
                .vars
                .get(n.strip_prefix("ZFTP_")?)?,
        };
        Some(Data::Scalar(value.as_bytes().to_vec()))
    }
    pub(super) fn forget(&mut self, fd: i32) {
        for s in self.sessions.values_mut() {
            if s.fd == Some(fd) {
                s.clear()
            }
        }
    }
}
impl Session {
    fn clear(&mut self) {
        self.control = None;
        self.fd = None;
        self.vars.clear();
    }
}

struct Progress<'a> {
    file: &'a str,
    direction: &'static str,
    count: u64,
    size: Option<u64>,
}
struct Client<'a> {
    progress: &'a mut dyn FnMut(&Progress<'_>),
    session: &'a mut Session,
    code: &'a mut String,
    reply: &'a mut String,
    fds: &'a Descriptors,
    timeout: Option<Duration>,
    prefs: String,
    verbose: String,
}
fn invalid() -> Fault {
    Fault::error("zftp: invalid arguments")
}
fn connect(addr: SocketAddr, timeout: Option<Duration>) -> io::Result<TcpStream> {
    let s = if let Some(t) = timeout {
        TcpStream::connect_timeout(&addr, t)?
    } else {
        TcpStream::connect(addr)?
    };
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    Ok(s)
}
impl Client<'_> {
    fn command(&mut self, line: &str) -> Result<u16> {
        if line.contains(['\r', '\n', '\0']) {
            return Err(invalid());
        }
        let result = self.exchange(line);
        if result.is_err() || matches!(result, Ok(421)) {
            self.session.clear();
        }
        result
    }
    fn exchange(&mut self, line: &str) -> Result<u16> {
        let mut reader = self
            .session
            .control
            .as_ref()
            .ok_or_else(|| Fault::error("zftp: not connected"))?
            .lock()
            .map_err(|_| Fault::error("FTP session interrupted"))?;
        reader.get_ref().set_read_timeout(self.timeout)?;
        reader.get_ref().set_write_timeout(self.timeout)?;
        if !line.is_empty() {
            reader
                .get_mut()
                .write_all(format!("{line}\r\n").as_bytes())?;
        }
        let mut prefix = String::new();
        for _ in 0..1024 {
            let mut bytes = Vec::new();
            (&mut *reader).take(8192).read_until(b'\n', &mut bytes)?;
            if bytes.last() != Some(&b'\n') {
                return Err(Fault::error("invalid or incomplete FTP reply"));
            }
            let text = String::from_utf8_lossy(&bytes);
            let text = text.trim_end_matches(['\r', '\n']);
            if prefix.is_empty() {
                prefix = text
                    .get(..3)
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or_else(|| Fault::error("invalid FTP reply"))?
                    .into();
            }
            let last = text
                .strip_prefix(&prefix)
                .is_some_and(|s| s.is_empty() || s.starts_with(' '));
            if self.verbose.contains(&prefix[..1]) {
                writeln!(platform::file(self.fds, 2)?, "{text}")?;
            } else if !last && self.verbose.contains('0') {
                writeln!(
                    platform::file(self.fds, 2)?,
                    "{}",
                    text.strip_prefix(&prefix)
                        .and_then(|s| s.strip_prefix('-'))
                        .unwrap_or(text)
                )?;
            }
            if last {
                *self.reply = text.into();
                *self.code = prefix;
                return self.code.parse().map_err(|_| invalid());
            }
        }
        Err(Fault::error("FTP reply too long"))
    }
    fn ok(&mut self, line: &str) -> Result<bool> {
        Ok(self.command(line)? / 100 == 2)
    }
    fn set(&mut self, key: &str, val: impl ToString) {
        self.session.vars.insert(key.into(), val.to_string());
    }
    fn pwd(&mut self) -> Result<()> {
        if !self.prefs.contains('D') && self.ok("PWD")? {
            let text = self.reply.get(4..).unwrap_or("");
            let path = if let Some(rest) = text.strip_prefix('"') {
                let mut path = String::new();
                let mut chars = rest.chars().peekable();
                while let Some(c) = chars.next() {
                    if c == '"' {
                        if chars.peek() != Some(&'"') {
                            break;
                        }
                        chars.next();
                    }
                    path.push(c);
                }
                path
            } else {
                text.into()
            };
            self.set("PWD", path);
        }
        Ok(())
    }
    fn login(&mut self, args: &[String]) -> Result<i32> {
        let [user, ..] = args else {
            return Err(invalid());
        };
        if args.len() > 3 {
            return Err(invalid());
        }
        if self.session.vars.contains_key("USER") {
            if !self.ok("REIN")? {
                return Ok(1);
            }
            for k in ["USER", "PWD", "ACCOUNT"] {
                self.session.vars.remove(k);
            }
        }
        let mut status = self.command(&format!("USER {user}"))?;
        if status == 331 {
            let pass = if let Some(p) = args.get(1) {
                p.clone()
            } else {
                self.input(true)?
            };
            status = self.command(&format!("PASS {pass}"))?;
        }
        if status == 332 {
            let acct = if let Some(a) = args.get(2) {
                a.clone()
            } else {
                self.input(false)?
            };
            status = self.command(&format!("ACCT {acct}"))?;
        }
        if status / 100 != 2 {
            return Ok(1);
        }
        self.set("USER", user);
        if let Some(a) = args.get(2) {
            self.set("ACCOUNT", a)
        }
        self.pwd()?;
        Ok(0)
    }
    fn input(&self, secret: bool) -> Result<String> {
        let mut buf = Vec::new();
        let mut input = platform::file(self.fds, 0)?;
        let _echo = if secret {
            platform::socket::hide_echo(input)?
        } else {
            None
        };
        for _ in 0..8192 {
            let mut b = [0];
            input.read_exact(&mut b)?;
            if b[0] == b'\n' {
                return String::from_utf8(buf).map_err(|_| invalid());
            }
            if b[0] != b'\r' {
                buf.push(b[0])
            }
        }
        Err(invalid())
    }
    fn open(&mut self, args: &[String]) -> Result<i32> {
        let mut values = if args.is_empty() {
            self.session.params.clone()
        } else {
            args.to_vec()
        };
        if values.is_empty() || values.len() > 4 {
            return Err(invalid());
        }
        for (index, v) in values.iter_mut().enumerate() {
            if let Some(prompt) = v.strip_prefix('?') {
                write!(platform::file(self.fds, 2)?, "{prompt}")?;
                *v = self.input(index == 2)?
            } else if v.starts_with('\\') {
                v.remove(0);
            }
        }
        let address = &values[0];
        let (host, port) = match address.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h, net::port(p)?),
            _ => (address.as_str(), 21),
        };
        let host = host.trim_matches(['[', ']']);
        if self.session.control.is_some() {
            self.close()?;
        }
        let mut connected = Err(io::Error::from(io::ErrorKind::AddrNotAvailable));
        for addr in (host, port).to_socket_addrs()? {
            connected = connect(addr, self.timeout);
            if connected.is_ok() {
                break;
            }
        }
        let stream = connected?;
        self.set("IP", stream.peer_addr()?.ip());
        self.set("HOST", host);
        self.set("PORT", port);
        self.set("MODE", "S");
        self.set("TYPE", "A");
        self.session.control = Some(Arc::new(Mutex::new(BufReader::new(stream))));
        let mut greeting = self.command("")?;
        if greeting == 120 {
            greeting = self.command("")?
        }
        if greeting != 220 {
            self.session.clear();
            return Ok(1);
        }
        if !self.prefs.contains('D') && self.ok("SYST")? {
            let system = self.reply.get(4..).unwrap_or("").to_string();
            if system.to_ascii_uppercase().starts_with("UNIX TYPE: L8") {
                self.set("TYPE", "I")
            }
            self.set("SYSTEM", system);
        }
        if values.len() > 1 {
            self.login(&values[1..])
        } else {
            Ok(0)
        }
    }
    fn close(&mut self) -> Result<i32> {
        if self.session.control.is_none() {
            return Ok(0);
        }
        let r = self.ok("QUIT");
        self.session.clear();
        Ok(i32::from(!r?))
    }
    fn test(&mut self) -> Result<i32> {
        let Some(control) = &self.session.control else {
            return Ok(1);
        };
        let closed = {
            let reader = control.lock().map_err(|_| invalid())?;
            let s = reader.get_ref();
            s.set_nonblocking(true)?;
            let pending = s.peek(&mut [0; 1]);
            s.set_nonblocking(false)?;
            match pending {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => !reader.buffer().is_empty(),
                _ => true,
            }
        };
        if closed {
            let _ = self.command("");
            self.session.clear();
            return Ok(2);
        }
        Ok(0)
    }

    fn passive(&mut self, mut peer: SocketAddr) -> Result<Option<TcpStream>> {
        let port = if peer.is_ipv4() && self.command("PASV")? == 227 {
            let fields = self
                .reply
                .split_once('(')
                .and_then(|(_, s)| s.split_once(')'))
                .ok_or_else(invalid)?
                .0;
            let nums = fields
                .split(',')
                .map(|s| s.trim().parse::<u8>().map_err(|_| invalid()))
                .collect::<Result<Vec<_>>>()?;
            let [_, _, _, _, hi, lo] = nums[..] else {
                return Err(invalid());
            };
            u16::from_be_bytes([hi, lo])
        } else if self.command("EPSV")? == 229 {
            let field = self.reply.split_once('(').ok_or_else(invalid)?.1;
            field
                .split(field.chars().next().ok_or_else(invalid)?)
                .nth(3)
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?
        } else {
            return Ok(None);
        };
        peer.set_port(port);
        Ok(Some(connect(peer, self.timeout)?))
    }
    fn transfer(&mut self, verb: &str, arg: &str, restart: Option<u64>) -> Result<i32> {
        let listing = matches!(verb, "LIST" | "NLST");
        let ascii = listing || self.session.vars["TYPE"] == "A";
        if !self.ok(if ascii { "TYPE A" } else { "TYPE I" })? {
            return Ok(1);
        }
        let (peer, mut local) = {
            let ctrl = self
                .session
                .control
                .as_ref()
                .ok_or_else(invalid)?
                .lock()
                .map_err(|_| invalid())?;
            (ctrl.get_ref().peer_addr()?, ctrl.get_ref().local_addr()?)
        };
        let mut data = None;
        let mut listener = None;
        for pref in self.prefs.clone().chars() {
            match pref {
                'P' => {
                    data = self.passive(peer)?;
                    if data.is_some() {
                        break;
                    }
                }
                'S' => {
                    local.set_port(0);
                    let l = TcpListener::bind(local)?;
                    let a = l.local_addr()?;
                    let line = if a.is_ipv4() {
                        format!(
                            "PORT {},{},{}",
                            a.ip().to_string().replace('.', ","),
                            a.port() / 256,
                            a.port() % 256
                        )
                    } else {
                        format!("EPRT |2|{}|{}|", a.ip(), a.port())
                    };
                    if self.ok(&line)? {
                        listener = Some(l);
                        break;
                    }
                }
                _ => {}
            }
        }
        if data.is_none() && listener.is_none() {
            return Ok(1);
        }
        if let Some(offset) = restart
            && self.command(&format!("REST {offset}"))? != 350
        {
            return Ok(1);
        }
        let cmd = if arg.is_empty() {
            verb.to_string()
        } else {
            format!("{verb} {arg}")
        };
        if self.command(&cmd)? / 100 != 1 {
            return Ok(1);
        }
        let mut stream = if let Some(data) = data {
            data
        } else {
            let l = listener.ok_or_else(invalid)?;
            l.set_nonblocking(true)?;
            let start = std::time::Instant::now();
            loop {
                if self.timeout.is_some_and(|t| start.elapsed() >= t) {
                    return Err(io::Error::from(io::ErrorKind::TimedOut).into());
                }
                match l.accept() {
                    Ok((s, a)) if a.ip() == peer.ip() => break s,
                    Ok(_) => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };
        stream.set_read_timeout(self.timeout)?;
        stream.set_write_timeout(self.timeout)?;
        let block = self.session.vars["MODE"] == "B";
        let sending = matches!(verb, "STOR" | "APPE");
        let size = if sending {
            platform::file(self.fds, 0)?
                .metadata()
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len())
        } else {
            self.reply
                .split_once('(')
                .and_then(|(_, s)| s.split_whitespace().next()?.parse().ok())
        };
        let mut progress = Progress {
            file: arg,
            direction: if sending { "P" } else { "G" },
            count: 0,
            size,
        };
        if !listing {
            (self.progress)(&progress)
        }
        let update = |n: usize| {
            if !listing && n > 0 {
                progress.count += n as u64;
                (self.progress)(&progress)
            }
        };
        let result = if sending {
            upload(
                platform::file(self.fds, 0)?,
                &mut stream,
                ascii,
                block,
                update,
            )
        } else {
            download(
                &mut stream,
                platform::file(self.fds, 1)?,
                ascii,
                block,
                update,
            )
        };
        drop(stream);
        if let Err(e) = result {
            // A pending completion reply would desynchronize the next command.
            self.session.clear();
            return Err(e.into());
        }
        let done = self.ok("")?;
        if !listing {
            progress.direction = if sending { "PF" } else { "GF" };
            (self.progress)(&progress);
        }
        Ok(i32::from(!done))
    }
    fn run(&mut self, cmd: &str, args: &[String]) -> Result<i32> {
        match cmd {
            "params" if args.len() <= 4 => {
                if args.is_empty() {
                    for (i, v) in self.session.params.iter().enumerate() {
                        writeln!(
                            platform::file(self.fds, 1)?,
                            "{}",
                            if i == 2 { "********" } else { v }
                        )?;
                    }
                    return Ok(i32::from(self.session.params.is_empty()));
                }
                self.session.params = if args == ["-"] { vec![] } else { args.to_vec() };
                return Ok(0);
            }
            "open" => return self.open(args),
            "close" if args.is_empty() => return self.close(),
            "test" if args.is_empty() => return self.test(),
            _ if self.session.control.is_none() => return Ok(1),
            "site" if !args.is_empty() => {
                return Ok(i32::from(!self.ok(&format!("SITE {}", args.join(" ")))?));
            }
            "remote" if !args.is_empty() => {
                for path in args {
                    let mut fields = Vec::new();
                    for verb in ["SIZE", "MDTM"] {
                        let code = self.command(&format!("{verb} {path}"))?;
                        if code != 213 {
                            return Ok(if matches!(code, 500 | 502 | 504) {
                                2
                            } else {
                                1
                            });
                        }
                        let field = self
                            .reply
                            .get(4..)
                            .and_then(|s| s.split('.').next())
                            .ok_or_else(invalid)?;
                        if field.is_empty()
                            || !field.bytes().all(|b| b.is_ascii_digit())
                            || verb == "MDTM" && field.len() != 14
                        {
                            return Err(invalid());
                        }
                        fields.push(field.to_owned());
                    }
                    let mut out = platform::file(self.fds, 1)?;
                    if args.len() > 1 {
                        write!(out, "{path} ")?
                    }
                    writeln!(out, "{}", fields.join(" "))?;
                }
            }
            "getat" | "putat" | "appendat" if args.len() == 2 => {
                let verb = match cmd {
                    "getat" => "RETR",
                    "putat" => "STOR",
                    _ => "APPE",
                };
                return self.transfer(
                    verb,
                    &args[0],
                    Some(args[1].parse().map_err(|_| invalid())?),
                );
            }
            "login" | "user" if args.is_empty() => return self.login(&[self.input(false)?]),
            "login" | "user" => return self.login(args),
            "cd" | "cdup" if args.len() == usize::from(cmd == "cd") => {
                let line = if cmd == "cdup" {
                    "CDUP".into()
                } else {
                    format!("CWD {}", args[0])
                };
                if !self.ok(&line)? {
                    return Ok(1);
                }
                self.pwd()?;
            }
            "type" | "mode" if args.len() <= 1 => {
                let key = cmd.to_ascii_uppercase();
                let Some(arg) = args.first() else {
                    writeln!(platform::file(self.fds, 1)?, "{}", self.session.vars[&key])?;
                    return Ok(0);
                };
                let value = arg.to_ascii_uppercase();
                match (cmd, value.as_str()) {
                    ("type", "A" | "I") => self.set("TYPE", value),
                    ("type", "B") => self.set("TYPE", "I"),
                    ("mode", "S" | "B") => {
                        if !self.ok(&format!("MODE {value}"))? {
                            return Ok(1);
                        }
                        self.set("MODE", value)
                    }
                    _ => return Err(invalid()),
                }
            }
            "ascii" | "binary" if args.is_empty() => {
                self.set("TYPE", if cmd == "ascii" { "A" } else { "I" })
            }
            "dir" | "ls" => {
                return self.transfer(
                    if cmd == "dir" { "LIST" } else { "NLST" },
                    &args.join(" "),
                    None,
                );
            }
            "get" | "put" | "append" if !args.is_empty() => {
                let verb = match cmd {
                    "get" => "RETR",
                    "put" => "STOR",
                    _ => "APPE",
                };
                for path in args {
                    if self.transfer(verb, path, None)? != 0 {
                        return Ok(1);
                    }
                }
            }
            "rename" if args.len() == 2 => {
                if self.command(&format!("RNFR {}", args[0]))? != 350
                    || !self.ok(&format!("RNTO {}", args[1]))?
                {
                    return Ok(1);
                }
            }
            "delete" | "mkdir" | "rmdir"
                if args.len() == 1 || cmd == "delete" && !args.is_empty() =>
            {
                let verb = match cmd {
                    "delete" => "DELE",
                    "mkdir" => "MKD",
                    _ => "RMD",
                };
                for arg in args {
                    if !self.ok(&format!("{verb} {arg}"))? {
                        return Ok(1);
                    }
                }
            }
            "quote" if !args.is_empty() => return Ok(i32::from(!self.ok(&args.join(" "))?)),
            _ => return Err(invalid()),
        }
        Ok(0)
    }
}

fn upload(
    mut input: impl Read,
    mut out: impl Write,
    ascii: bool,
    block: bool,
    mut update: impl FnMut(usize),
) -> io::Result<()> {
    let mut buf = [0; 8192];
    let mut encoded = Vec::new();
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        encoded.clear();
        for &b in &buf[..n] {
            if ascii && b == b'\n' {
                encoded.push(b'\r')
            }
            encoded.push(b)
        }
        if block {
            out.write_all(&[0])?;
            out.write_all(&(encoded.len() as u16).to_be_bytes())?
        }
        out.write_all(&encoded)?;
        update(n);
    }
    if block {
        out.write_all(&[64, 0, 0])?
    }
    Ok(())
}
fn download(
    mut input: impl Read,
    mut out: impl Write,
    ascii: bool,
    block: bool,
    mut update: impl FnMut(usize),
) -> io::Result<()> {
    let mut buf = vec![0; 65535];
    let mut cr = false;
    let mut decoded = Vec::new();
    loop {
        let (n, last) = if block {
            let mut header = [0; 3];
            input.read_exact(&mut header)?;
            let n = u16::from_be_bytes([header[1], header[2]]) as usize;
            input.read_exact(&mut buf[..n])?;
            if header[0] & 32 != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if header[0] & 16 != 0 {
                continue;
            }
            (n, header[0] & 64 != 0)
        } else {
            let n = input.read(&mut buf)?;
            (n, n == 0)
        };
        if ascii {
            decoded.clear();
            for &b in &buf[..n] {
                if cr && b != b'\n' {
                    decoded.push(b'\r')
                }
                cr = b == b'\r';
                if !cr {
                    decoded.push(b)
                }
            }
            out.write_all(&decoded)?;
        } else {
            out.write_all(&buf[..n])?
        }
        update(n);
        if last {
            break;
        }
    }
    if cr {
        out.write_all(b"\r")?
    }
    Ok(())
}

impl Shell<'_> {
    pub(super) fn zftp(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let words = args
            .iter()
            .map(|a| String::from_utf8(a.clone()).map_err(|_| invalid()))
            .collect::<Result<Vec<_>>>()?;
        let [cmd, args @ ..] = words.as_slice() else {
            return Err(invalid());
        };
        if cmd == "local" {
            for i in 0..args.len().max(1) {
                let info = if let Some(path) = args.get(i) {
                    std::fs::metadata(self.cwd.join(path))?
                } else {
                    platform::file(fds, 0)?.metadata()?
                };
                let time = info
                    .modified()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| invalid())?;
                let stamp =
                    format_time(b"%Y%m%d%H%M%S", time.as_secs(), 0, Some(&(0, "UTC".into())))?;
                let mut out = platform::file(fds, 1)?;
                if args.len() > 1 {
                    write!(out, "{} ", args[i])?
                }
                writeln!(out, "{} {stamp}", info.len())?;
            }
            return Ok(0);
        }
        let mut option = |name: &str| {
            self.get(name)
                .map(|d| String::from_utf8_lossy(&d.scalar()).into_owned())
                .unwrap_or_default()
        };
        let seconds = option("ZFTP_TMOUT").parse::<u32>().map_err(|_| invalid())?;
        let prefs = option("ZFTP_PREFS");
        let verbose = option("ZFTP_VERBOSE");
        let mut state = self.modules.ftp.clone();
        let ftp = Arc::make_mut(&mut state);
        if cmd == "session" && args.len() <= 1 {
            if let Some(name) = args.first() {
                if !ftp.sessions.contains_key(name) {
                    ftp.names.push(name.clone());
                    ftp.sessions.insert(name.clone(), Session::default());
                }
                ftp.current = name.clone();
            } else {
                for n in &ftp.names {
                    writeln!(platform::file(fds, 1)?, "{n}")?
                }
            }
            self.modules.ftp = state;
            return Ok(0);
        }
        let remove = cmd == "rmsession";
        if remove && args.len() > 1 {
            return Err(invalid());
        }
        let name = if remove {
            args.first().unwrap_or(&ftp.current)
        } else {
            &ftp.current
        }
        .clone();
        let Some(session) = ftp.sessions.get_mut(&name) else {
            return Ok(1);
        };
        let old = session.fd;
        let was_logged_in = session.vars.contains_key("USER");
        let has_progress = self.functions.contains_key(b"zftp_progress".as_slice());
        let mut progress = |p: &Progress<'_>| {
            if !has_progress {
                return;
            }
            let state = Arc::make_mut(&mut self.modules.ftp);
            let vars = &mut state.sessions.get_mut(&state.current).unwrap().vars;
            vars.insert("FILE".into(), p.file.into());
            vars.insert("TRANSFER".into(), p.direction.into());
            vars.insert("COUNT".into(), p.count.to_string());
            vars.remove("SIZE");
            if let Some(n) = p.size {
                vars.insert("SIZE".into(), n.to_string());
            }
            self.run_hook("zftp_progress", &[], fds);
        };
        let mut client = Client {
            progress: &mut progress,
            session,
            code: &mut ftp.code,
            reply: &mut ftp.reply,
            fds,
            timeout: (seconds != 0).then(|| Duration::from_secs(seconds.into())),
            prefs,
            verbose,
        };
        let result = if remove {
            client.close()
        } else {
            client.run(cmd, args)
        };
        let changed_dir = name == ftp.current
            && ((matches!(result, Ok(0))
                && matches!(cmd.as_str(), "open" | "login" | "user" | "cd" | "cdup")
                && session.vars.contains_key("USER"))
                || (was_logged_in && session.control.is_none()));
        if let Some(fd) = old
            && session.fd.is_none()
        {
            self.persist_descriptor(fd, None)
        }
        if remove {
            ftp.sessions.remove(&name);
            ftp.names.retain(|n| n != &name);
            if ftp.names.is_empty() {
                ftp.names.push("default".into());
                ftp.sessions.insert("default".into(), Session::default());
            }
            if ftp.current == name {
                ftp.current = ftp.names[0].clone()
            }
        } else if session.fd.is_none()
            && let Some(control) = &session.control
        {
            let s = control.lock().map_err(|_| invalid())?;
            let stream = s.get_ref();
            let fd = self.unused_descriptor(fds)?;
            self.register_socket(
                fd,
                platform::socket::file(stream.try_clone()?),
                net::Entry::Tcp('Z', stream.local_addr()?, stream.peer_addr()?),
            );
            session.fd = Some(fd);
        }
        self.modules.ftp = state;
        if changed_dir {
            self.run_hook("zftp_chpwd", &[], fds);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn network_block_transfer() {
        let mut wire = vec![];
        upload(&b"line\n"[..], &mut wire, true, true, |_| {}).unwrap();
        assert_eq!(wire, b"\0\0\x06line\r\n\x40\0\0");
        let mut output = vec![];
        download(
            &b"\0\0\x02a\r\x40\0\x02\nb"[..],
            &mut output,
            true,
            true,
            |_| {},
        )
        .unwrap();
        assert_eq!(output, b"a\nb");
        assert!(download(&b"\0\0\x02a"[..], io::sink(), false, true, |_| {}).is_err());
    }
}
