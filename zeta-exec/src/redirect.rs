// Follows zsh Src/exec.c (addfd and multios). See LICENSE.md.
use crate::{
    Fault, Result, Shell,
    platform::{self, Descriptors},
    word,
};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    sync::{Arc, Mutex, Weak},
    thread,
};
use zeta_parse::ast::Redirect;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Direction {
    Input,
    Output,
}
pub(crate) type Connected = BTreeMap<i32, Direction>;

struct Relay {
    endpoint: Weak<File>,
    worker: thread::JoinHandle<io::Result<()>>,
}

impl Relay {
    fn join(self) -> io::Result<()> {
        self.worker.join().expect("descriptor relay panicked")
    }
}

pub(crate) struct PendingRelays(Vec<Relay>);

impl PendingRelays {
    pub(crate) fn is_finished(&self) -> bool {
        self.0.iter().all(|relay| relay.worker.is_finished())
    }

    pub(crate) fn finish(self) -> io::Result<()> {
        let mut result = Ok(());
        for relay in self.0 {
            result = result.and(relay.join());
        }
        result
    }

    #[cfg(test)]
    pub(crate) fn simulated(worker: impl FnOnce() -> io::Result<()> + Send + 'static) -> Self {
        Self(vec![Relay {
            endpoint: Weak::new(),
            worker: thread::spawn(worker),
        }])
    }
}

fn relay<const N: usize>(
    direction: Direction,
    mut source: impl Read,
    writers: [&mut dyn Write; N],
) -> io::Result<()> {
    let mut active = writers.map(Some);
    let mut result = Ok(());
    let mut buf = [0; 8192];
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => return result,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return result.and(Err(e)),
        };
        for slot in &mut active {
            if let Some(writer) = slot
                && let Err(e) = writer.write_all(&buf[..n])
            {
                // Only the command reading a concatenated input can cancel early.
                if direction == Direction::Input && e.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                result = result.and(Err(e));
                *slot = None;
            }
        }
        if active.iter().all(Option::is_none) {
            return result;
        }
    }
}

#[derive(Default)]
pub(super) struct PersistentRelays(Mutex<Vec<Relay>>);

impl PersistentRelays {
    #[cfg(unix)]
    pub fn active(&self) -> bool {
        !self.0.lock().unwrap().is_empty()
    }

    pub fn reap_closed(&self) -> io::Result<()> {
        let mut result = Ok(());
        loop {
            // Release the lock before joining. The outer relay of a multio
            // chain may itself own the last writer to an inner relay.
            let relay = {
                let mut relays = self.0.lock().unwrap();
                let Some(i) = relays.iter().rposition(|r| r.endpoint.strong_count() == 0) else {
                    break;
                };
                relays.swap_remove(i)
            };
            if let Err(e) = relay.join() {
                result = Err(e);
            }
        }
        result
    }
}

// Keep every relay's join handle until the command drops its descriptor table.
// This also guarantees file output is complete before the next list item.
pub(crate) struct Redirections {
    pub fds: Descriptors,
    connected: Connected,
    pub changed: std::collections::BTreeSet<i32>,
    workers: Vec<Relay>,
}
fn open_exclusive(
    path: &std::path::Path,
    allow_empty: bool,
    env: &platform::Environment,
) -> io::Result<File> {
    let options = platform::FileOpen {
        write: true,
        exclusive: true,
        ..Default::default()
    };
    match options.open(path, env) {
        Err(exists) if exists.kind() == io::ErrorKind::AlreadyExists => {
            let file = OpenOptions::new().write(true).open(path)?;
            let meta = file.metadata()?;
            if meta.is_file() && !(allow_empty && meta.len() == 0) {
                Err(exists)
            } else {
                Ok(file)
            }
        }
        result => result,
    }
}

fn open_target(shell: &Shell<'_>, operator: &str, bytes: &[u8]) -> Result<Arc<File>> {
    let mut opts = platform::FileOpen::default();
    match operator {
        "<" => opts.read = true,
        "<>" => {
            opts.read = true;
            opts.write = true;
            opts.create = true;
        }
        "&>>" | ">>&" | ">>" => {
            opts.append = true;
            opts.create = shell.options.contains("clobber");
        }
        ">>|" | ">>!" | ">>&|" | ">>&!" | "&>>|" | "&>>!" => {
            opts.append = true;
            opts.create = true;
        }
        _ => {
            opts.write = true;
            opts.truncate = true;
            opts.create = true;
        }
    };
    let path = word::file_path(&shell.cwd, word::native(bytes)?);
    let exclusive = matches!(operator, ">" | ">&" | "&>") && !shell.options.contains("clobber");
    let allow_empty = shell.options.contains("clobberempty");
    let file = if exclusive {
        open_exclusive(&path, allow_empty, &shell.environment)
    } else {
        opts.open(&path, &shell.environment)
    };
    Ok(Arc::new(file.map_err(|e| {
        Fault::path(&String::from_utf8_lossy(bytes), e)
    })?))
}

impl Redirections {
    fn here_input(&mut self, bytes: Vec<u8>, limit: usize) -> io::Result<Arc<File>> {
        if bytes.len() > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "here input too large",
            ));
        }
        let (read, mut write) = platform::pipe()?;
        let endpoint = Arc::new(read);
        // read -t must see a here-string immediately. Prime an empty pipe
        // with at most the minimum atomic pipe write before starting a relay.
        let prefix = bytes.len().min(512);
        write.write_all(&bytes[..prefix])?;
        if prefix == bytes.len() {
            return Ok(endpoint);
        }
        let worker = thread::Builder::new()
            .spawn(move || relay(Direction::Input, &bytes[prefix..], [&mut write]))?;
        self.workers.push(Relay {
            endpoint: Arc::downgrade(&endpoint),
            worker,
        });
        Ok(endpoint)
    }
    pub fn new(fds: Descriptors, connected: Connected) -> Self {
        Self {
            fds,
            connected,
            changed: Default::default(),
            workers: Vec::new(),
        }
    }
    pub fn apply(&mut self, shell: &mut Shell<'_>, redirects: &[Redirect<'_>]) -> Result<()> {
        if redirects.is_empty() {
            return Ok(());
        }
        let producer = self.connected.get(&1) == Some(&Direction::Output);
        let saved_stderr = if producer {
            None
        } else {
            self.fds.get(&2).and_then(Clone::clone)
        };
        self.apply_inner(shell, redirects, saved_stderr.as_ref())?;
        // A producer runs in its own subshell. Closing its pipe leaves no
        // saved stdout to restore, so a builtin must report a failed write.
        if producer && self.fds.get(&1).is_some_and(Option::is_none) {
            self.changed.remove(&1);
        }
        Ok(())
    }

    pub fn apply_stage(
        &mut self,
        shell: &mut Shell<'_>,
        redirects: &[Redirect<'_>],
        pipe_err: bool,
    ) -> Result<()> {
        self.apply_inner(shell, redirects, None)?;
        if pipe_err {
            self.pipe_stderr()?;
        }
        Ok(())
    }

    fn apply_inner(
        &mut self,
        shell: &mut Shell<'_>,
        redirects: &[Redirect<'_>],
        saved_stderr: Option<&Arc<File>>,
    ) -> Result<()> {
        for redir in redirects {
            let input = redir.operator.starts_with('<');
            let fd = match redir.fd {
                Some(s) if s.starts_with('{') && s.ends_with('}') => {
                    let key = &s[1..s.len() - 1];
                    if matches!(redir.operator, "<&" | ">&") && redir.target == "-" {
                        let fd = shell
                            .get(key)
                            .and_then(|v| String::from_utf8(v.scalar()).ok()?.parse::<i32>().ok())
                            .filter(|n| *n >= 0)
                            .ok_or_else(|| Fault::error("invalid descriptor parameter"))?;
                        if self.fds.get(&fd).is_none_or(Option::is_none) {
                            return Err(Fault::error(format!(
                                "failed to close file descriptor {fd}"
                            )));
                        }
                        fd
                    } else {
                        if !shell.options.contains("clobber")
                            && let Some(n) = shell.get(key).and_then(|v| {
                                String::from_utf8(v.scalar()).ok()?.parse::<i32>().ok()
                            })
                            && n >= 10
                            && self.fds.get(&n).is_some_and(Option::is_some)
                        {
                            return Err(Fault::error(format!(
                                "can't clobber parameter {key} containing file descriptor {n}"
                            )));
                        }
                        let fd = shell.unused_descriptor(&self.fds)?;
                        shell.assign(
                            key,
                            super::Data::Scalar(fd.to_string().into_bytes()),
                            false,
                            &self.fds,
                        )?;
                        fd
                    }
                }
                Some(s) => s
                    .parse::<i32>()
                    .ok()
                    .filter(|n| *n >= 0)
                    .ok_or_else(|| Fault::unsupported(format!("descriptor {s}")))?,
                None => i32::from(!input),
            };
            let mut both = redir.operator.starts_with("&>")
                || redir.operator.starts_with(">>&")
                || matches!(redir.operator, ">&|" | ">&!");
            let file = if redir.operator == "<"
                && let Some(code) = redir
                    .target
                    .strip_prefix("<(")
                    .and_then(|s| s.strip_suffix(')'))
            {
                key_span!(Spawn);
                Arc::new(shell.substitution_reader(&word::bytes(code, shell.encoding), &self.fds)?)
            } else if let Some(i) = redir.document {
                let doc = &shell.script.documents[i];
                let body = if doc.quoted {
                    word::bytes(&doc.text, shell.encoding)
                } else {
                    shell
                        .fields(&doc.text, &self.fds, crate::expansion::Mode::HereDoc)?
                        .into_iter()
                        .map(|f| f.bytes)
                        .collect::<Vec<_>>()
                        .join(&b' ')
                };
                self.here_input(body, 64 << 20)?
            } else {
                if !matches!(redir.operator, "<<<" | ">&" | "<&") {
                    let names = if shell.options.contains("multios") {
                        shell.expand_words(&[redir.target], &self.fds)?
                    } else {
                        vec![shell.scalar(redir.target, &self.fds)?]
                    };
                    if names.is_empty() {
                        return Err(Fault::error(format!(
                            "redirection failed (no match): {}",
                            redir.target
                        )));
                    }
                    for bytes in names {
                        let file = open_target(shell, redir.operator, &bytes)?;
                        self.attach(shell, fd, file, input, both)?;
                    }
                    continue;
                }
                let bytes = shell.scalar(redir.target, &self.fds)?;
                let name = String::from_utf8_lossy(&bytes);
                match redir.operator {
                    "<<<" => {
                        let mut bytes = bytes;
                        bytes.push(b'\n');
                        self.here_input(bytes, 64 << 20)?
                    }
                    ">&" | "<&" if name == "p" => shell.coprocess_fd(!input)?,
                    ">&" | "<&" if name == "-" => {
                        self.changed.insert(fd);
                        self.fds.insert(fd, None);
                        self.connected.remove(&fd);
                        continue;
                    }
                    ">&" | "<&" if let Ok(from) = name.parse::<i32>() => {
                        self.duplicate(from, saved_stderr)?
                    }
                    ">&" => {
                        both = true;
                        open_target(shell, redir.operator, &bytes)?
                    }
                    op => return Err(Fault::unsupported(format!("redirection {op} {name}"))),
                }
            };
            self.attach(shell, fd, file, input, both)?;
        }
        Ok(())
    }

    fn attach(
        &mut self,
        shell: &Shell<'_>,
        fd: i32,
        file: Arc<File>,
        input: bool,
        both: bool,
    ) -> Result<()> {
        self.changed.insert(fd);
        if !shell.options.contains("multios") {
            self.connected.remove(&fd);
        }
        if both {
            if !shell.options.contains("multios") {
                self.connected.remove(&2);
            }
            self.changed.insert(2);
            self.connect(2, file.clone(), Direction::Output)?;
        }
        self.connect(
            fd,
            file,
            if input {
                Direction::Input
            } else {
                Direction::Output
            },
        )?;
        Ok(())
    }

    fn duplicate(&mut self, from: i32, saved_stderr: Option<&Arc<File>>) -> Result<Arc<File>> {
        if let Some(Some(file)) = self.fds.get(&from) {
            return Ok(file.clone());
        }
        // zsh unwinds earlier stderr redirections before reporting a failed
        // dup. A separate pipeline stage has no saved stderr to restore.
        if self.changed.contains(&2) {
            self.fds.insert(2, saved_stderr.cloned());
        }
        Err(Fault::error(format!("{from}: bad file descriptor")))
    }

    pub fn pipe_stderr(&mut self) -> Result<()> {
        let stdout = self.duplicate(1, None)?;
        self.connect(2, stdout, Direction::Output)
    }

    fn connect(&mut self, fd: i32, file: Arc<File>, dir: Direction) -> Result<()> {
        if let Some(old_dir) = self.connected.insert(fd, dir) {
            if old_dir != dir {
                return Err(Fault::error("file mode mismatch on fd"));
            }
            let old = self.fds.get(&fd).and_then(Clone::clone).unwrap();
            let (read, mut write) = platform::pipe()?;
            let (endpoint, worker) = match dir {
                Direction::Input => {
                    let worker = thread::Builder::new()
                        .spawn(move || relay(dir, (&*old).chain(&*file), [&mut write]))?;
                    (read, worker)
                }
                Direction::Output => {
                    let worker = thread::Builder::new()
                        .spawn(move || relay(dir, read, [&mut &*old, &mut &*file]))?;
                    (write, worker)
                }
            };
            let endpoint = Arc::new(endpoint);
            self.workers.push(Relay {
                endpoint: Arc::downgrade(&endpoint),
                worker,
            });
            self.fds.insert(fd, Some(endpoint));
        } else {
            self.fds.insert(fd, Some(file));
        }
        Ok(())
    }
    pub fn has_relays(&self) -> bool {
        !self.workers.is_empty()
    }
    pub fn persist(&mut self, relays: &PersistentRelays) {
        relays.0.lock().unwrap().append(&mut self.workers);
    }
    pub fn into_relays(self) -> PendingRelays {
        // Release the launcher's pipe ends before waiting for the child.
        PendingRelays(self.workers)
    }
    pub fn finish(self) -> io::Result<()> {
        self.into_relays().finish()
    }
}

/// Write `bytes` to `fd`.
///
/// An inherited close or a closed pipeline output warns without changing
/// status. A temporary close on the builtin itself discards the write.
pub(crate) fn write_fd(
    shell: &mut Shell<'_>,
    fds: &Descriptors,
    fd: i32,
    bytes: &[u8],
) -> Result<()> {
    if let Ok(mut out) = platform::file(fds, fd) {
        out.write_all(bytes)?;
        return Ok(());
    }
    if !bytes.is_empty() && !shell.command_redirections.contains(&fd) {
        shell.report_at(
            Fault::error("write error: bad file descriptor"),
            fds,
            shell.line,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;

    #[test]
    fn here_inputs_are_bounded_and_drained_without_a_file() {
        let mut io = Redirections::new(Default::default(), Default::default());
        assert!(io.here_input(vec![0; 5], 4).is_err());
        assert!(!io.has_relays());
        let immediate = io.here_input(b"now\n".to_vec(), 4).unwrap();
        assert!(platform::ready(&immediate, std::time::Duration::ZERO).unwrap());
        assert!(!io.has_relays());
        let bytes = vec![b'h'; 128 << 10];
        let input = io.here_input(bytes.clone(), bytes.len()).unwrap();
        assert!(io.has_relays());
        let mut result = vec![];
        input.as_ref().read_to_end(&mut result).unwrap();
        assert_eq!(result, bytes);
        io.finish().unwrap();
    }

    #[test]
    fn broken_multio_output_preserves_sibling_and_reports_failure() {
        let (reader, broken) = platform::pipe().unwrap();
        drop(reader);
        let mut healthy = tempfile::tempfile().unwrap();
        let mut io = Redirections::new(Default::default(), Default::default());
        io.connect(1, Arc::new(broken), Direction::Output).unwrap();
        io.connect(1, Arc::new(healthy.try_clone().unwrap()), Direction::Output)
            .unwrap();
        let payload = vec![b'x'; 32 * 1024];
        let mut writer = io.fds[&1].as_deref().unwrap();
        writer.write_all(&payload).unwrap();
        assert_eq!(io.finish().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        healthy.rewind().unwrap();
        let mut received = Vec::new();
        healthy.read_to_end(&mut received).unwrap();
        assert_eq!(received, payload);
    }

    fn run_with_pipes(source: &str) -> (i32, String, String) {
        let script = zeta_parse::parse(source).unwrap();
        let (stdin_read, stdin_write) = platform::pipe().unwrap();
        drop(stdin_write);
        let (mut stdout_read, stdout_write) = platform::pipe().unwrap();
        let (mut stderr_read, stderr_write) = platform::pipe().unwrap();
        let mut fds = Descriptors::new();
        fds.insert(0, Some(Arc::new(stdin_read)));
        fds.insert(1, Some(Arc::new(stdout_write)));
        fds.insert(2, Some(Arc::new(stderr_write)));
        let mut state = crate::new_runtime("zsh", std::env::temp_dir(), &[]);
        let status = crate::run(&script, source, "zsh", &mut state, fds);
        let mut out = Vec::new();
        let mut err = String::new();
        stdout_read.read_to_end(&mut out).unwrap();
        stderr_read.read_to_string(&mut err).unwrap();
        (status.last, String::from_utf8(out).unwrap(), err)
    }

    #[test]
    fn closed_stdout_reports_on_memory_descriptors() {
        let (status, out, err) = run_with_pipes("(exec >&-\nprint message\necho also)");
        assert_eq!(status, 0, "{err}");
        assert_eq!(out, "");
        assert_eq!(
            err,
            "zsh:2: write error: bad file descriptor\nzsh:3: write error: bad file descriptor\n"
        );
        let (status, out, err) = run_with_pipes("{\nprint grouped\necho grouped\n} >&-");
        assert_eq!(status, 0, "{err}");
        assert_eq!(out, "");
        assert_eq!(
            err,
            "zsh:2: write error: bad file descriptor\nzsh:3: write error: bad file descriptor\n"
        );
        let (status, out, err) = run_with_pipes(
            "print local >&-\necho local >&-\nexec >&-\nprint hidden >&-\necho hidden >&-\ntrue",
        );
        assert_eq!((status, out, err), (0, String::new(), String::new()));
    }

    // Status, stdout and stderr from zsh 5.9 -fc.
    fn check_output(source: &str, expected: (i32, &str, &str)) {
        let (status, out, err) = run_with_pipes(source);
        assert_eq!((status, out.as_str(), err.as_str()), expected, "{source}");
    }

    #[test]
    fn closed_stdout_duplication_fails_before_execution() {
        for source in [
            "{ print x } >&- 2>&1",
            "print hi >&- 2>&01",
            "print hi 1>&- 0<&1",
            "print hi 2>&1 >&- 3>&1",
            "print hi 2>&- >&- 3>&1",
        ] {
            check_output(source, (1, "", "zsh:1: 1: bad file descriptor\n"));
        }
        check_output(
            "f() { print hi 2>&1 }; f >&-",
            (1, "", "f: 1: bad file descriptor\n"),
        );
        check_output(
            "{ print x } 2>&1 >&-",
            (0, "zsh:1: write error: bad file descriptor\n", ""),
        );
    }

    #[test]
    fn closed_stdout_distinguishes_writes_from_explicit_fd_selection() {
        check_output("print hi >&-", (0, "", ""));
        check_output(
            "print -u1 hi >&-",
            (1, "", "zsh:print:1: bad file number: 1\n"),
        );
        check_output(
            "exec >&-; printf foo",
            (0, "", "zsh:1: write error: bad file descriptor\n"),
        );
        check_output(
            "f() { print hi; false }; f >&-",
            (1, "", "f: write error: bad file descriptor\n"),
        );
    }

    #[test]
    fn closed_stdout_on_a_pipe_warns_only_for_a_producer_write() {
        for source in [
            "print hi >&- | :; print $pipestatus",
            "echo hi >&- | :; print $pipestatus",
            "printf hi >&- | :; print $pipestatus",
        ] {
            check_output(
                source,
                (0, "0 0\n", "zsh:1: write error: bad file descriptor\n"),
            );
        }
        for source in [
            ": | print hi >&-; print $pipestatus",
            "{ print hi >&- } | :; print $pipestatus",
            "print -n >&- | :; print $pipestatus",
        ] {
            check_output(source, (0, "0 0\n", ""));
        }
        check_output(
            "print hi 2>&1 >&- | read x; print $pipestatus $x",
            (0, "0 0 zsh:1: write error: bad file descriptor\n", ""),
        );
    }

    #[test]
    fn closed_stdout_pipe_stderr_matches_explicit_duplication() {
        for source in [
            "print hi >&- |& read x; print $pipestatus",
            "print hi >&- 2>&1 | read x; print $pipestatus",
        ] {
            check_output(source, (0, "1 1\n", "zsh:1: 1: bad file descriptor\n"));
        }
        check_output(
            "print hi 2>&1 >&- |& read x; print $pipestatus $x",
            (0, "1 1\n", ""),
        );
        check_output(
            "setopt pipefail; print hi >&- |& :",
            (1, "", "zsh:1: 1: bad file descriptor\n"),
        );
    }

    #[test]
    fn multio_input_allows_an_early_reader_close() {
        let mut io = Redirections::new(Default::default(), Default::default());
        let input = tempfile::tempfile().unwrap();
        input.set_len(128 * 1024).unwrap();
        io.connect(0, Arc::new(input), Direction::Input).unwrap();
        io.connect(0, Arc::new(tempfile::tempfile().unwrap()), Direction::Input)
            .unwrap();
        io.finish().unwrap();
    }
}
