// Follows zsh Src/exec.c (addfd and multios). See THIRD-PARTY-NOTICES.md.
use crate::{
    Data, Fault, Result, Shell, bounds,
    params::Numeric,
    platform::{self, Descriptors},
    word,
};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    sync::{Arc, Mutex, Weak, mpsc},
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
    outputs: Option<mpsc::Sender<Arc<File>>>,
    worker: thread::JoinHandle<io::Result<()>>,
    process: u32,
}

impl Relay {
    fn join(self) -> io::Result<()> {
        if self.process != std::process::id() {
            // In the copy that `clone` made. The thread stayed in the first
            // shell, which waits for it.
            std::mem::forget(self.worker);
            return Ok(());
        }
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
            outputs: None,
            worker: thread::spawn(worker),
            process: std::process::id(),
        }])
    }
}

fn relay_input(mut source: impl Read, mut writer: File) -> io::Result<()> {
    match io::copy(&mut source, &mut writer) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map(|_| ()),
    }
}

fn relay_output(
    mut source: impl Read,
    mut active: Vec<Arc<File>>,
    outputs: mpsc::Receiver<Arc<File>>,
) -> io::Result<()> {
    let mut result = Ok(());
    let mut buf = [0; 8192];
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => return result,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return result.and(Err(e)),
        };
        active.extend(outputs.try_iter());
        active.retain(|file| {
            if let Err(e) = file.as_ref().write_all(&buf[..n]) {
                if result.is_ok() {
                    result = Err(e);
                }
                return false;
            }
            true
        });
        if active.is_empty() {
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

    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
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
    #[cfg(windows)]
    pub relay_append: bool,
}
/// An error in the text of a redirection ends the list, which a file that
/// does not open does not.
fn text_fault(error: Fault) -> Fault {
    Fault {
        ends_list: true,
        ..error
    }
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
            // What cannot be opened either, such as a directory, exists all the same.
            let Ok(file) = OpenOptions::new().write(true).open(path) else {
                return Err(exists);
            };
            unprotected(file, allow_empty)?.ok_or(exists)
        }
        // Windows denies access to a directory before it says that it exists.
        #[cfg(windows)]
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && path.is_dir() => {
            Err(io::ErrorKind::AlreadyExists.into())
        }
        result => result,
    }
}

/// The file, unless NO_CLOBBER keeps it from being overwritten.
fn unprotected(file: File, allow_empty: bool) -> io::Result<Option<File>> {
    // Windows takes a pipe for a file.
    let regular = platform::is_small_regular_file(&file, u64::MAX);
    Ok((!regular || allow_empty && file.metadata()?.len() == 0).then_some(file))
}

fn open_target(
    shell: &Shell<'_>,
    operator: &str,
    bytes: &[u8],
    fds: &Descriptors,
) -> Result<Arc<File>> {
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
            opts.create = shell.options.contains_id(opt!("clobber"))
                || shell.options.contains_id(opt!("appendcreate"));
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
    // An empty word names no file. Joined to the directory it would open that.
    if bytes.is_empty() {
        return Err(Fault::path("", io::ErrorKind::NotFound.into()));
    }
    let native = word::native(bytes)?;
    let path = word::file_path(&shell.place(), native);
    // Completion of host names reads this file, and Windows has it elsewhere.
    #[cfg(windows)]
    let path = match (operator, bytes) {
        ("<", b"/etc/hosts") => platform::system_directory()?.join(r"drivers\etc\hosts"),
        _ => path,
    };
    let exclusive =
        matches!(operator, ">" | ">&" | "&>") && !shell.options.contains_id(opt!("clobber"));
    let allow_empty = shell.options.contains_id(opt!("clobberempty"));
    let file = if !exclusive {
        shell.open_file(native, &path, &opts, fds)
    } else if shell.named_descriptor(native, fds).is_some() {
        opts.truncate = false;
        shell
            .open_file(native, &path, &opts, fds)
            .and_then(|file| unprotected(file, allow_empty))
            .and_then(|file| file.ok_or(io::ErrorKind::AlreadyExists.into()))
    } else {
        open_exclusive(&path, allow_empty, &shell.environment)
    };
    Ok(Arc::new(file.map_err(|e| {
        let name = String::from_utf8_lossy(bytes);
        #[cfg(windows)]
        if let Some(text) = posix_open_error(&path, &e) {
            return Fault::error(format!("{text}: {name}"));
        }
        Fault::path(&name, e)
    })?))
}

/// The POSIX text of an open failure that Windows reports under another
/// code: a directory as a denied access, a file used as a directory as a
/// missing path, a symbolic link loop and an overlong name.
#[cfg(windows)]
fn posix_open_error(path: &std::path::Path, e: &io::Error) -> Option<&'static str> {
    use windows_sys::Win32::Foundation::{
        ERROR_CANT_RESOLVE_FILENAME, ERROR_FILENAME_EXCED_RANGE, ERROR_INVALID_NAME,
    };
    const NAME_MAX: usize = 255;
    Some(match e.kind() {
        io::ErrorKind::PermissionDenied if path.is_dir() => "Is a directory",
        io::ErrorKind::NotFound
            if path
                .ancestors()
                .skip(1)
                .find(|p| p.exists())
                .is_some_and(|p| !p.is_dir()) =>
        {
            "Not a directory"
        }
        _ => match e.raw_os_error()?.cast_unsigned() {
            ERROR_CANT_RESOLVE_FILENAME => "Too many levels of symbolic links",
            ERROR_FILENAME_EXCED_RANGE => "File name too long",
            ERROR_INVALID_NAME
                if path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().encode_utf16().count() > NAME_MAX) =>
            {
                "File name too long"
            }
            _ => return None,
        },
    })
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
        let worker = thread::Builder::new().spawn(move || relay_input(&bytes[prefix..], write))?;
        self.workers.push(Relay {
            endpoint: Arc::downgrade(&endpoint),
            outputs: None,
            worker,
            process: std::process::id(),
        });
        Ok(endpoint)
    }
    pub fn new(fds: Descriptors, connected: Connected) -> Self {
        Self {
            fds,
            connected,
            changed: Default::default(),
            workers: Vec::new(),
            #[cfg(windows)]
            relay_append: false,
        }
    }
    pub fn apply(&mut self, shell: &mut Shell<'_>, redirects: &[Redirect<'_>]) -> Result<()> {
        if redirects.is_empty() {
            return Ok(());
        }
        let producer = self.connected.get(&1) == Some(&Direction::Output);
        self.apply_inner(shell, redirects)?;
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
        #[cfg(windows)]
        {
            self.relay_append = true;
        }
        let inherited = self.fds.clone();
        self.apply_inner(shell, redirects)
            .and_then(|()| if pipe_err { self.pipe_stderr() } else { Ok(()) })
            .inspect_err(|_| self.fds = inherited)
    }

    fn apply_inner(&mut self, shell: &mut Shell<'_>, redirects: &[Redirect<'_>]) -> Result<()> {
        for redir in redirects {
            let input = redir.operator.starts_with('<');
            let mut allocate = None;
            let fd = match redir.fd {
                Some(s) if s.starts_with('{') && s.ends_with('}') => {
                    let key = &s[1..s.len() - 1];
                    let closing = matches!(redir.operator, "<&" | ">&") && redir.target == "-";
                    if shell.current(key).readonly {
                        let action = if closing {
                            "close file descriptor from"
                        } else {
                            "allocate file descriptor to"
                        };
                        return Err(Fault::error(format!(
                            "can't {action} readonly parameter {key}"
                        )));
                    }
                    if closing {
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
                        if !shell.options.contains_id(opt!("clobber"))
                            && let Some(n) = shell.get(key).and_then(descriptor_value)
                            // Standard streams and allocated descriptors are protected.
                            // Explicit single-digit redirects (3..9) are not.
                            && (matches!(n, 0..=2) || n >= 10)
                            && self.fds.get(&n).is_some_and(Option::is_some)
                        {
                            return Err(Fault::error(format!(
                                "can't clobber parameter {key} containing file descriptor {n}"
                            )));
                        }
                        allocate = Some(key);
                        shell.unused_descriptor(&self.fds)?
                    }
                }
                Some(s) => s
                    .parse::<i32>()
                    .ok()
                    .filter(|n| *n >= 0)
                    .ok_or_else(|| Fault::unsupported(format!("descriptor {s}")))?,
                None => i32::from(!input),
            };
            self.apply_one(shell, redir, fd, input)?;
            // The target can refer to the old value. A failed open or dup
            // must leave that value intact.
            if let Some(key) = allocate {
                let new = !shell.variables.contains_key(key) && shell.get(key).is_none();
                shell.assign(
                    key,
                    Data::Scalar(fd.to_string().into_bytes()),
                    false,
                    &self.fds,
                )?;
                if new && let Some(param) = shell.variables.get_mut(key) {
                    param.number = Numeric::Integer(10);
                    param.numeric_value = Some(crate::arithmetic::Number::Int(fd.into()));
                }
            }
            // Brace descriptors belong to the shell, even on ordinary
            // commands. A dup can retain an earlier relay, including a chain
            // of multios. Reap those workers when their endpoints close.
            if redir.fd.is_some_and(|s| s.starts_with('{')) {
                let file = self.fds.get(&fd).cloned().flatten();
                if let Some(endpoint) = &file
                    && self
                        .workers
                        .iter()
                        .any(|r| r.endpoint.as_ptr() == Arc::as_ptr(endpoint))
                {
                    self.persist(&shell.persistent_relays);
                }
                shell.persist_descriptor(fd, file);
            }
        }
        Ok(())
    }

    fn apply_one(
        &mut self,
        shell: &mut Shell<'_>,
        redir: &Redirect<'_>,
        fd: i32,
        input: bool,
    ) -> Result<()> {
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
                    .fields(&doc.text, &self.fds, crate::expansion::Mode::HereDoc)
                    .map_err(text_fault)?
                    .into_iter()
                    .map(|f| f.bytes)
                    .collect::<Vec<_>>()
                    .join(&b' ')
            };
            self.here_input(body, bounds::MEMORY)?
        } else {
            if !matches!(redir.operator, "<<<" | ">&" | "<&") {
                let names = if shell.options.contains_id(opt!("multios")) {
                    shell
                        .expand_words(&[redir.target], &self.fds)
                        .map_err(text_fault)?
                } else {
                    vec![shell.scalar(redir.target, &self.fds).map_err(text_fault)?]
                };
                if names.is_empty() {
                    return Err(text_fault(Fault::error(format!(
                        "redirection failed (no match): {}",
                        redir.target
                    ))));
                }
                for bytes in names {
                    let file = open_target(shell, redir.operator, &bytes, &self.fds)?;
                    #[cfg(windows)]
                    let file = if self.relay_append
                        && fd < 10
                        && (both
                            || !shell.options.contains_id(opt!("multios"))
                            || !self.connected.contains_key(&fd))
                        && (redir.operator.starts_with(">>") || redir.operator.starts_with("&>>"))
                    {
                        self.output_pipe(vec![file])?
                    } else {
                        file
                    };
                    self.attach(shell, fd, file, input, both)?;
                }
                return Ok(());
            }
            let bytes = shell.scalar(redir.target, &self.fds).map_err(text_fault)?;
            let name = String::from_utf8_lossy(&bytes);
            match redir.operator {
                "<<<" => {
                    let mut bytes = bytes;
                    bytes.push(b'\n');
                    self.here_input(bytes, bounds::MEMORY)?
                }
                ">&" | "<&" if name == "p" => shell.coprocess_fd(!input)?,
                ">&" | "<&" if name == "-" => {
                    self.changed.insert(fd);
                    self.fds.insert(fd, None);
                    self.connected.remove(&fd);
                    return Ok(());
                }
                ">&" | "<&" if let Ok(from) = name.parse::<i32>() => self.duplicate(from)?,
                // A number too large for a descriptor is no file name either.
                ">&" | "<&" if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) => {
                    return Err(Fault::error(format!("{name}: bad file descriptor")));
                }
                ">&" => {
                    both = true;
                    open_target(shell, redir.operator, &bytes, &self.fds)?
                }
                op => return Err(Fault::unsupported(format!("redirection {op} {name}"))),
            }
        };
        self.attach(shell, fd, file, input, both)
    }

    // MSYS treats an inherited FILE_APPEND_DATA handle without FILE_WRITE_DATA
    // as unwritable. Keep atomic append in the shell and give the command a pipe.
    fn output_pipe(&mut self, files: Vec<Arc<File>>) -> io::Result<Arc<File>> {
        let (read, write) = platform::pipe()?;
        let endpoint = Arc::new(write);
        let (send, receive) = mpsc::channel();
        let worker = thread::Builder::new().spawn(move || relay_output(read, files, receive))?;
        self.workers.push(Relay {
            endpoint: Arc::downgrade(&endpoint),
            outputs: Some(send),
            worker,
            process: std::process::id(),
        });
        Ok(endpoint)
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
        if !shell.options.contains_id(opt!("multios")) {
            self.connected.remove(&fd);
        }
        if both {
            if !shell.options.contains_id(opt!("multios")) {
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

    fn duplicate(&self, from: i32) -> Result<Arc<File>> {
        if let Some(Some(file)) = self.fds.get(&from) {
            return Ok(file.clone());
        }
        Err(Fault::error(format!("{from}: Bad file descriptor")))
    }

    pub fn pipe_stderr(&mut self) -> Result<()> {
        let stdout = self.duplicate(1)?;
        self.connect(2, stdout, Direction::Output)
    }

    fn connect(&mut self, fd: i32, file: Arc<File>, dir: Direction) -> Result<()> {
        if let Some(old_dir) = self.connected.insert(fd, dir) {
            if old_dir != dir {
                return Err(Fault::error("file mode mismatch on fd"));
            }
            let old = self.fds[&fd].as_ref().unwrap();
            let endpoint = match dir {
                Direction::Input => {
                    let old = old.clone();
                    let (read, write) = platform::pipe()?;
                    let worker = thread::Builder::new()
                        .spawn(move || relay_input((&*old).chain(&*file), write))?;
                    let endpoint = Arc::new(read);
                    self.workers.push(Relay {
                        endpoint: Arc::downgrade(&endpoint),
                        outputs: None,
                        worker,
                        process: std::process::id(),
                    });
                    endpoint
                }
                Direction::Output => {
                    // A chain of pipes lets a later append race an earlier
                    // write. Extend the same writer unless a dup still needs
                    // the original set of outputs.
                    if Arc::strong_count(old) == 1
                        && let Some(sender) = self
                            .workers
                            .iter()
                            .find(|relay| relay.endpoint.as_ptr() == Arc::as_ptr(old))
                            .and_then(|relay| relay.outputs.as_ref())
                    {
                        sender
                            .send(file)
                            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
                        return Ok(());
                    }
                    self.output_pipe(vec![old.clone(), file])?
                }
            };
            self.fds.insert(fd, Some(endpoint));
        } else {
            self.fds.insert(fd, Some(file));
        }
        Ok(())
    }
    pub fn has_relays(&self) -> bool {
        self.relays() != 0
    }
    pub fn relays(&self) -> usize {
        self.workers.len()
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

// zsh accepts a decimal value with leading whitespace, including an empty
// scalar as zero. An expression such as "12+0" isn't a descriptor number.
fn descriptor_value(value: Data) -> Option<i32> {
    let bytes = value.scalar();
    let text = std::str::from_utf8(bytes.trim_ascii_start()).ok()?;
    if text.is_empty() {
        Some(0)
    } else {
        text.parse().ok()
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
            Fault::error("write error: Bad file descriptor"),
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

    fn check_redirect(source: &str, expected: (i32, &str, &str), files: &[(&str, &str)]) {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at(source, dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            expected,
            "{source}"
        );
        for (name, contents) in files {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(name)).unwrap(),
                *contents,
                "{source}"
            );
        }
    }

    #[test]
    fn setup_errors_use_inherited_stderr() {
        let error = "zsh:1: No such file or directory: missing\n";
        for source in [
            "print a 2>err <missing",
            "print a &>err <missing",
            "x=1 2>err <missing",
            "f(){ :; }; f 2>err <missing",
            "{ print a; } 2>err <missing",
            "if true; then print a; fi 2>err <missing",
            "exec 2>err <missing",
            "cat 2>err <missing",
            "( print a ) 2>err <missing",
        ] {
            check_redirect(source, (1, "", error), &[("err", "")]);
        }
        check_redirect("{ print a 2>&- <missing }", (1, "", error), &[]);
        check_redirect(
            "{ print a 2>err <missing; } 2>outer",
            (1, "", ""),
            &[("err", ""), ("outer", error)],
        );
        check_redirect(
            "print x 2>err >>missing/y | :; print $pipestatus",
            (0, "1 0\n", "zsh:1: No such file or directory: missing/y\n"),
            &[("err", "")],
        );
    }

    #[test]
    fn failed_stage_restores_the_original_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let err = Arc::new(crate::tests::tempfile().unwrap());
        let mut fds = Descriptors::new();
        fds.insert(2, Some(err.clone()));
        let mut io = Redirections::new(fds, Connected::new());
        let script = zeta_parse::parse("cat 2>err <missing").unwrap();
        let redirects = &script.list[0].first.commands[0].redirections;
        assert!(
            io.apply_stage(&mut session.shell, redirects, false)
                .is_err()
        );
        assert!(std::ptr::eq(&*err, platform::file(&io.fds, 2).unwrap()));
    }

    #[test]
    fn setup_errors_point_to_the_command_start() {
        for command in [
            "{\n print a; }",
            "( print a )",
            "if true; then print a; fi",
            "for i in a; do print a; done",
            "while false; do :; done",
            "case a in a) print a;; esac",
            "f",
        ] {
            check_redirect(
                &format!("f(){{ :; }}\n{command} >missing/x"),
                (1, "", "zsh:2: No such file or directory: missing/x\n"),
                &[],
            );
        }
    }

    #[test]
    fn multio_uses_one_writer_for_ordered_outputs() {
        let mut io = Redirections::new(Default::default(), Default::default());
        let first = Arc::new(crate::tests::tempfile().unwrap());
        let second = Arc::new(crate::tests::tempfile().unwrap());
        for file in [first.clone(), second, first] {
            io.connect(1, file, Direction::Output).unwrap();
        }
        assert_eq!(io.relays(), 1);
        io.finish().unwrap();
    }

    #[test]
    fn multio_appends_after_the_earlier_output() {
        check_redirect(
            "print a >one >two >>one",
            (0, "", ""),
            &[("one", "a\na\n"), ("two", "a\n")],
        );
    }

    #[test]
    fn a_later_output_does_not_reach_an_earlier_duplicate() {
        check_redirect(
            "{ print b >&3; } >one >two 3>&1 >three",
            (0, "", ""),
            &[("one", "b\n"), ("two", "b\n"), ("three", "")],
        );
    }

    #[test]
    fn redirect_clobber_overrides() {
        for option in ["clobber", "no_clobber"] {
            for op in [">|", ">!"] {
                check_redirect(
                    &format!(
                        "setopt {option}; print original >f; print x {op}f; print y >>|f; print z >>|g"
                    ),
                    (0, "", ""),
                    &[("f", "x\ny\n"), ("g", "z\n")],
                );
            }
        }
    }

    #[test]
    fn redirect_both_streams_and_clobber_errors() {
        check_redirect(
            "setopt clobber; print original >f; { print a; print -u2 b; } &>f; setopt noclobber; { print c; print -u2 d; } &>>f; print blocked &>f",
            (1, "", "zsh:1: File exists: f\n"),
            &[("f", "a\nb\nc\nd\n")],
        );
        check_redirect(
            "setopt noclobber noappendcreate; print blocked &>>missing",
            (1, "", "zsh:1: No such file or directory: missing\n"),
            &[],
        );
    }

    #[test]
    fn redirect_append_create_without_clobber() {
        check_redirect(
            "setopt noclobber appendcreate; print a >>f; print -u2 b &>>g",
            (0, "", ""),
            &[("f", "a\n"), ("g", "b\n")],
        );
    }

    #[test]
    fn redirect_read_write_creates_and_preserves_tail() {
        check_redirect(
            "setopt noclobber; print -u3 abcdef 3<>f; { read -k 1 -u3 ch; print -nu3 X; print $ch; } 3<>f",
            (0, "a\n", ""),
            &[("f", "aXcdef\n")],
        );
    }

    #[test]
    fn redirect_close_resets_multios() {
        check_redirect(
            "setopt multios; print ok >a >b >&- >c >d",
            (0, "", ""),
            &[("a", ""), ("b", ""), ("c", "ok\n"), ("d", "ok\n")],
        );
    }

    #[test]
    fn redirect_named_close_persists_and_keeps_parameter() {
        check_redirect(
            "exec {fd}>f; print ok >&$fd; : {fd}>&-; print $fd; print bad >&$fd",
            (1, "10\n", "zsh:1: 10: Bad file descriptor\n"),
            &[("f", "ok\n")],
        );
    }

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
        let mut healthy = crate::tests::tempfile().unwrap();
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
            "zsh:2: write error: Bad file descriptor\nzsh:3: write error: Bad file descriptor\n"
        );
        let (status, out, err) = run_with_pipes("{\nprint grouped\necho grouped\n} >&-");
        assert_eq!(status, 0, "{err}");
        assert_eq!(out, "");
        assert_eq!(
            err,
            "zsh:2: write error: Bad file descriptor\nzsh:3: write error: Bad file descriptor\n"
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
    #[cfg(windows)]
    fn allocated_copy_of_append_output_keeps_the_relay_alive() {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let mut io = Redirections::new(Descriptors::new(), Connected::new());
        let script = zeta_parse::parse(": >>out {fd}>&1").unwrap();
        let redirects = &script.list[0].first.commands[0].redirections;
        io.apply_stage(&mut session.shell, redirects, false)
            .unwrap();
        // Joining this relay at command completion would wait for the
        // descriptor that the next command is about to use.
        assert!(!io.has_relays());
        io.finish().unwrap();
        session.shell.update_descriptors(0, &mut session.fds);
        session
            .shell
            .evaluate(b"print ok >&$fd; : {fd}>&-", "zsh", &session.fds)
            .unwrap();
        session.fds.clear();
        session.shell.close_redirections().unwrap();
        assert_eq!(std::fs::read(dir.path().join("out")).unwrap(), b"ok\n");
    }

    #[test]
    #[cfg(windows)]
    fn append_stage_relays_writes_to_an_append_only_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        std::fs::write(&path, b"first\n").unwrap();
        let mut session =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let mut io = Redirections::new(Descriptors::new(), Connected::new());
        let redirect = Redirect {
            fd: None,
            operator: ">>",
            target: "out",
            document: None,
        };
        io.apply_stage(&mut session.shell, &[redirect], false)
            .unwrap();
        assert!(io.has_relays());
        platform::file(&io.fds, 1)
            .unwrap()
            .write_all(b"second\n")
            .unwrap();
        io.finish().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"first\nsecond\n");
    }

    #[test]
    fn noclobber_protects_open_descriptor_parameters() {
        for (cmd, op) in [("exec", ">"), ("exec", ">|"), (":", ">")] {
            let dir = tempfile::tempdir().unwrap();
            let source =
                format!("setopt noclobber; {cmd} {{fd}}>first; print $fd; {cmd} {{fd}}{op}second");
            let (status, out, err) = crate::tests::eval_at(&source, dir.path());
            // The actual number depends on the descriptors inherited by zsh.
            let fd: i32 = out.trim().parse().unwrap();
            assert_eq!(status.last, 1);
            assert_eq!(
                err,
                format!("zsh:1: can't clobber parameter fd containing file descriptor {fd}\n")
            );
            assert!(!dir.path().join("second").exists());
        }
        for (value, fd) in [("1", 1), ("\" 1\"", 1), ("", 0)] {
            check_output(
                &format!("setopt noclobber; fd={value}; exec {{fd}}>&1"),
                (
                    1,
                    "",
                    &format!("zsh:1: can't clobber parameter fd containing file descriptor {fd}\n"),
                ),
            );
        }
    }

    #[test]
    fn descriptor_parameters_preserve_existing_types() {
        check_output(
            "setopt noclobber; exec {fd}>&1; print ${(t)fd}; exec {fd}>&-",
            (0, "integer\n", ""),
        );
        check_output(
            "setopt noclobber; fd=85; exec {fd}>&1; print ${(t)fd}; exec {fd}>&-",
            (0, "scalar\n", ""),
        );
    }

    #[test]
    fn redirect_only_exec_restores_prefix_assignments_unless_posix() {
        for (prefix, expected) in [("", "before\n"), ("setopt posixbuiltins; ", "after\n")] {
            let dir = tempfile::tempdir().unwrap();
            let source = format!(
                "({prefix}x=before; x=after exec >log; print $x); read line <log; print $line"
            );
            let (status, out, err) = crate::tests::eval_at(&source, dir.path());
            assert_eq!((status.last, out.as_str(), err.as_str()), (0, expected, ""));
        }
    }

    #[test]
    fn descriptor_allocation_uses_the_old_value_until_open_succeeds() {
        for source in [
            r#"setopt noclobber; exec {fd}>first; other="${fd}+0"; exec {other}>second; print ok >&$other; read line <second; print $line"#,
            "setopt noclobber; exec {fd}>first; exec {fd}>&-; exec {fd}>second; print ok >&$fd; read line <second; print $line",
            "setopt noclobber; : {fd}>first; : {fd}>&-; : {fd}>second; print ok >&$fd; read line <second; print $line",
            "fd=target; exec {fd}>$fd; print ok >&$fd; read line <target; print $line",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (status, out, err) = crate::tests::eval_at(source, dir.path());
            assert_eq!(
                (status.last, out.as_str(), err.as_str()),
                (0, "ok\n", ""),
                "{source}"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) =
            crate::tests::eval_at("fd=old; exec {fd}>bad/path; print $fd", dir.path());
        assert_eq!((status.last, out.as_str()), (0, "old\n"));
        assert_eq!(err, "zsh:1: No such file or directory: bad/path\n");
    }

    #[test]
    fn readonly_descriptor_parameters_reject_open_and_close() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) =
            crate::tests::eval_at("typeset -r fd; print skip {fd}>hidden", dir.path());
        assert_eq!((status.last, out.as_str()), (1, ""));
        assert_eq!(
            err,
            "zsh:1: can't allocate file descriptor to readonly parameter fd\n"
        );
        assert!(!dir.path().join("hidden").exists());
        check_output(
            "exec {fd}>&1\ntypeset -r fd\nexec {fd}>&-",
            (
                1,
                "",
                "zsh:3: can't close file descriptor from readonly parameter fd\n",
            ),
        );
    }

    #[test]
    fn startup_posix_builtins_controls_redirect_errors() {
        for (enabled, expected) in [(true, 1), (false, 0)] {
            let dir = tempfile::tempdir().unwrap();
            let mut session =
                crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
            session.shell.options.remove("interactive");
            let mut options = crate::StartupOptions::default().session(false, false, true);
            options.posix_builtins = Some(enabled);
            options.apply(&mut session.shell, &session.fds).unwrap();
            let status = session
                .shell
                .evaluate(b"set >&9; print after", "zsh", &session.fds)
                .unwrap();
            assert_eq!(status, expected);
        }
    }

    #[test]
    fn posix_special_builtin_redirect_failures_end_the_script() {
        for (cmd, status, out) in [
            ("exec", 1, ""),
            ("set", 1, ""),
            ("command set", 0, "output\n"),
            ("echo", 0, "output\n"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let source =
                format!("setopt posixbuiltins\n{cmd} >./nonexistent/nonexistent\necho output");
            let (result, stdout, stderr) = crate::tests::eval_at(&source, dir.path());
            assert_eq!((result.last, stdout.as_str()), (status, out), "{source}");
            assert_eq!(
                stderr,
                "zsh:2: No such file or directory: ./nonexistent/nonexistent\n"
            );
        }
        check_output(
            "setopt posixbuiltins; set >&9 || print or; print after",
            (1, "", "zsh:1: 9: Bad file descriptor\n"),
        );
        check_output(
            "setopt posixbuiltins; set() { print shadow; }; set >&9; print after",
            (0, "after\n", "zsh:1: 9: Bad file descriptor\n"),
        );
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
            check_output(source, (1, "", "zsh:1: 1: Bad file descriptor\n"));
        }
        check_output(
            "f() { print hi 2>&1 }; f >&-",
            (1, "", "f: 1: Bad file descriptor\n"),
        );
        check_output(
            "{ print x } 2>&1 >&-",
            (0, "zsh:1: write error: Bad file descriptor\n", ""),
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
            (0, "", "zsh:1: write error: Bad file descriptor\n"),
        );
        check_output(
            "f() { print hi; false }; f >&-",
            (1, "", "f: write error: Bad file descriptor\n"),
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
                (0, "0 0\n", "zsh:1: write error: Bad file descriptor\n"),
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
            (0, "0 0 zsh:1: write error: Bad file descriptor\n", ""),
        );
    }

    #[test]
    fn closed_stdout_pipe_stderr_matches_explicit_duplication() {
        for source in [
            "print hi >&- |& read x; print $pipestatus",
            "print hi >&- 2>&1 | read x; print $pipestatus",
        ] {
            check_output(source, (0, "1 1\n", "zsh:1: 1: Bad file descriptor\n"));
        }
        check_output(
            "print hi 2>&1 >&- |& read x; print $pipestatus $x",
            (0, "1 1\n", "zsh:1: 1: Bad file descriptor\n"),
        );
        check_output(
            "setopt pipefail; print hi >&- |& :",
            (1, "", "zsh:1: 1: Bad file descriptor\n"),
        );
    }

    #[test]
    fn multio_input_allows_an_early_reader_close() {
        let mut io = Redirections::new(Default::default(), Default::default());
        let input = crate::tests::tempfile().unwrap();
        input.set_len(128 * 1024).unwrap();
        io.connect(0, Arc::new(input), Direction::Input).unwrap();
        io.connect(
            0,
            Arc::new(crate::tests::tempfile().unwrap()),
            Direction::Input,
        )
        .unwrap();
        io.finish().unwrap();
    }
}
