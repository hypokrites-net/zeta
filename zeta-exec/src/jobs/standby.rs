//! A one-shot process substitution with its state restored while ZLE is idle.
//! The control pipe reaches EOF on cancellation, including parent shutdown.
//!
//! On Linux the editor would otherwise fork for each request. A fork write-
//! protects every page of the shell, so the rest of the key (and the next
//! ones) pays a copy-on-write fault for each page it touches: about 0.7 ms
//! per autosuggest request under WSL. A standby worker is a separate process
//! started with posix_spawn, which shares nothing.
use super::*;
use std::{collections::VecDeque, fs::File, sync::mpsc};

struct Worker {
    // Taken by a dispatch. On Linux a worker dropped before that is reaped later.
    process: Option<platform::Child>,
    control: File,
    // Linux: one byte once the baseline is restored, read without blocking
    // (no thread waits for it, so the shell can fork again meanwhile).
    #[cfg(target_os = "linux")]
    ack: File,
}

// Linux: idle workers that were never dispatched. Each sees EOF on its
// control socket and exits; the shell collects its status later, so none is
// left a zombie.
#[cfg(target_os = "linux")]
static RETIRED: Mutex<Vec<platform::Child>> = Mutex::new(Vec::new());

// Threads still spawning a standby worker, each with the process that started it.
#[cfg(target_os = "linux")]
pub(crate) type StandbyLaunches = Arc<Mutex<Vec<(u32, thread::JoinHandle<io::Result<()>>)>>>;

#[cfg(target_os = "linux")]
impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(process) = self.process.take() {
            RETIRED.lock().unwrap().push(process);
        }
    }
}

/// After a fork: the idle workers are the other process's children.
#[cfg(target_os = "linux")]
pub(crate) fn forget_retired() {
    std::mem::forget(std::mem::take(&mut *RETIRED.lock().unwrap()));
}

/// Collect the idle workers that have ended. True if there was one.
#[cfg(target_os = "linux")]
pub(crate) fn reap_retired() -> bool {
    let mut retired = RETIRED.lock().unwrap();
    let before = retired.len();
    retired.retain(|child| {
        matches!(
            child.event(false),
            Ok(None | Some(JobState::Stopped(_) | JobState::Running))
        )
    });
    retired.len() != before
}

pub(in crate::jobs) struct Baseline {
    state: WorkerState,
    environment: platform::Environment,
    cwd: PathBuf,
    group: bool,
}
impl Baseline {
    pub(super) fn capture(sh: &Shell<'_>) -> Self {
        Self {
            state: WorkerState::capture(sh, true),
            environment: sh.environment.clone(),
            cwd: sh.cwd.clone(),
            group: sh.options.contains_id(opt!("monitor")),
        }
    }

    fn compatible(&self, sh: &Shell<'_>) -> bool {
        !(self.cwd != sh.cwd
            || !self.environment.same_values(&sh.environment)
            || self.group != sh.options.contains_id(opt!("monitor"))
            || !self.state.functions.same(&sh.functions)
            || self.state.aliases != sh.aliases
            || self.state.global_aliases != sh.global_aliases
            || self.state.suffix_aliases != sh.suffix_aliases
            || self.state.named_dirs != sh.named_dirs
            || self.state.dir_stack != sh.dir_stack
            || self.state.styles != sh.styles
            || self.state.editor != zle::Carried::capture(sh)
            || self.state.ids != privileges::current_ids()
            || self.state.automatic_fpath != sh.automatic_fpath
            || self.state.modules != sh.modules.snapshot()
            || self
                .state
                .kept_traps
                .iter()
                .map(|(name, body)| (name, body))
                .ne(kept_traps(sh))
            || self.state.ignored.iter().ne(worker_ignores(sh, true)))
    }

    pub(super) fn job(&self, sh: &Shell<'_>, source: &[u8]) -> io::Result<Option<Vec<u8>>> {
        if !self.compatible(sh) {
            return Ok(None);
        }
        let mut job = vec![0; 4]; // Transferred descriptor count, filled at dispatch.
        for n in [
            sh.last_pid,
            sh.last as u32,
            sh.subshell_level + 1,
            u32::from(sh.exiting),
        ] {
            job.extend(n.to_le_bytes());
        }
        write_field(&mut job, sh.eval_context.join(":").as_bytes())?;
        write_field(&mut job, &sh.invocation_name)?;
        write_field(&mut job, &sh.argzero)?;
        write_field(
            &mut job,
            &sh.options
                .iter()
                .map(str::as_bytes)
                .filter(|s| !matches!(*s, b"interactive" | b"monitor" | b"zle"))
                .collect::<Vec<_>>()
                .join(&0),
        )?;
        write_field(&mut job, &sh.history.delta(&self.state.history)?)?;
        let mut positional = vec![];
        for value in sh.positional.iter() {
            write_field(&mut positional, value)?;
        }
        write_field(&mut job, &positional)?;
        write_field(&mut job, &sh.subshell_jobs().encode()?)?;
        let mut reset = vec![];
        self.state.variables.changes(&sh.variables, |name, _| {
            write_field(&mut reset, name.as_bytes())
        })?;
        write_field(&mut job, &reset)?;
        let mut prelude = vec![];
        sh.variables.changes(&self.state.variables, |name, p| {
            if params::identifier(name)
                && let Some(text) = sh.variables.carried(name, p)
            {
                prelude.extend(text);
                prelude.push(b'\n');
            }
            Ok(())
        })?;
        write_field(&mut job, &prelude)?;
        job.extend(source);
        Ok(Some(job))
    }
}
// Idle workers kept for editor substitutions. A Windows worker takes about
// two typing intervals at 20 ms per key to become ready (process start plus
// baseline restore), so two would both still be starting during fast typing
// and the autosuggest request would fall back to a cold launch.
pub(crate) const STANDBY_POOL: usize = 6;
pub(crate) struct Standby {
    base: Arc<Baseline>,
    fds: BTreeMap<i32, std::sync::Weak<File>>,
    ready: Mutex<mpsc::Receiver<Worker>>,
    // Linux: a spawned worker whose acknowledgement has not arrived yet.
    #[cfg(target_os = "linux")]
    started: Mutex<Option<Worker>>,
    pipe: Mutex<Option<(File, Arc<File>)>>,
}

impl Shell<'_> {
    pub(crate) fn prepare_substitution(&mut self, fds: &Descriptors) {
        #[cfg(target_os = "linux")]
        crate::signals::collect_quietly();
        let Some((standby, launch)) = self.plan_standby(fds) else {
            return;
        };
        if let Ok(handle) = thread::Builder::new()
            .name("zeta-standby".into())
            .spawn(launch)
        {
            #[cfg(target_os = "linux")]
            self.standby_launches
                .lock()
                .unwrap()
                .push((std::process::id(), handle));
            #[cfg(windows)]
            drop(handle);
            self.standby.push_back(Arc::new(standby));
        }
    }

    // Linux: a fork needs the shell to be its only thread. A standby launch
    // thread ends right after its spawn, so wait for those still running.
    #[cfg(target_os = "linux")]
    pub(crate) fn finish_standby_launches(&self) {
        let launches = std::mem::take(&mut *self.standby_launches.lock().unwrap());
        for (pid, handle) in launches {
            // A forked copy holds handles of threads that are not its own.
            if pid == std::process::id() {
                let _ = handle.join();
            } else {
                std::mem::forget(handle);
            }
        }
    }

    pub(super) fn plan_standby(
        &self,
        fds: &Descriptors,
    ) -> Option<(Standby, impl FnOnce() -> io::Result<()> + Send + use<>)> {
        if self.standby.len() >= STANDBY_POOL || !self.owns_process || self.subshell_level != 0 {
            return None;
        }
        // The worker is told the directory by its name.
        #[cfg(target_os = "linux")]
        if *self.place() != *self.cwd {
            return None;
        }
        let exe = self.worker.clone()?;
        // Never keep an unrelated pipe or a redirected file open in an idle child.
        use std::io::IsTerminal;
        let mut inherited = fds.clone();
        // Transfer additional descriptors at dispatch. Idle children never
        // extend the lifetime of a handler pipe or a redirected file.
        inherited.retain(|fd, _| *fd <= 2);
        if inherited
            .iter()
            .any(|(&fd, f)| fd != 1 && f.as_ref().is_some_and(|f| !f.is_terminal()))
        {
            return None;
        }
        key_span!(Worker);
        let base = Arc::new(Baseline::capture(self));
        let snapshot = base.clone();
        let env = self.child_environment();

        let group = base.group;
        let descriptors = inherited
            .iter()
            .filter_map(|(&fd, f)| (fd != 1).then_some((fd, Arc::downgrade(f.as_ref()?))))
            .collect();
        let (tx, rx) = mpsc::channel();
        let (output, writer) = platform::pipe().ok()?;
        let writer = Arc::new(writer);
        inherited.insert(1, Some(writer.clone()));
        let spawn = move || -> io::Result<()> {
            let terminal = substitution_terminal(&inherited, &env);
            substitution_stdin(&mut inherited, group, terminal)?;
            // Linux passes a job's extra descriptors over the control socket.
            #[cfg(windows)]
            let (reader, control) = platform::pipe()?;
            #[cfg(target_os = "linux")]
            let (reader, control) = platform::socket_pair()?;
            #[cfg_attr(target_os = "linux", allow(unused_mut))]
            let (mut ready, acknowledge) = platform::pipe()?;
            let ctrl = 10i32;
            inherited.insert(ctrl, Some(Arc::new(reader)));
            let mut packet = Vec::new();
            packet.write_all(&[if group { STANDBY } else { ASYNC_STANDBY }])?;
            packet.write_all(&ctrl.to_le_bytes())?;
            let ack_fd = 12i32;
            packet.write_all(&ack_fd.to_le_bytes())?;
            inherited.insert(ack_fd, Some(Arc::new(acknowledge)));
            write_field(&mut packet, snapshot.cwd.as_os_str().as_encoded_bytes())?;
            snapshot
                .state
                .write(&mut packet, !group)
                .map_err(|e| io::Error::other(e.message))?;
            #[cfg(windows)]
            {
                let (input, mut state_writer) = platform::pipe()?;
                inherited.insert(11, Some(Arc::new(input)));
                let process = platform::spawn(
                    exe.as_os_str(),
                    &[OsStr::new("--zeta-worker"), OsStr::new("11")],
                    &platform::system_directory()?,
                    &inherited,
                    &env,
                    platform::Launch::Group,
                )?;
                drop(inherited);
                send_packet(&mut state_writer, &packet)?;
                drop(state_writer);
                // The child has finished restoring the baseline and owns its
                // control pipe. EOF here sends dispatch to the ordinary launcher.
                let mut ack = [0];
                ready.read_exact(&mut ack)?;
                let _ = tx.send(Worker {
                    process: Some(process),
                    control,
                });
            }
            #[cfg(target_os = "linux")]
            {
                // The whole packet is written before the spawn, so this thread
                // ends at once; the acknowledgement is polled at dispatch.
                let mut input = platform::anonymous_file()?;
                send_packet(&mut input, &packet)?;
                input.rewind()?;
                inherited.insert(11, Some(Arc::new(input)));
                let process = platform::spawn(
                    exe.as_os_str(),
                    &[OsStr::new("--zeta-worker"), OsStr::new("11")],
                    &snapshot.cwd,
                    &inherited,
                    &env,
                    platform::Launch::Group,
                )?;
                drop(inherited);
                let _ = tx.send(Worker {
                    process: Some(process),
                    control,
                    ack: ready,
                });
            }
            Ok(())
        };
        Some((
            Standby {
                base,
                fds: descriptors,
                ready: Mutex::new(rx),
                #[cfg(target_os = "linux")]
                started: Mutex::new(None),
                pipe: Mutex::new(Some((output, writer))),
            },
            spawn,
        ))
    }
}

/// How long a request waits for the oldest standby that is still starting.
/// It started before this request, so it is normally ready well before a
/// cold launch could restore the same state (about 45 ms on Windows).
#[cfg(windows)]
const STANDBY_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// Linux: remove and return the first worker that has restored its baseline,
/// without waiting (the fork fallback is quick). A worker that exited or
/// closed its acknowledgement is dropped with its standby.
#[cfg(target_os = "linux")]
fn take_acknowledged(pool: &mut VecDeque<Arc<Standby>>) -> Option<(Arc<Standby>, Worker)> {
    enum State {
        Starting,
        Ready(Worker),
        Gone,
    }
    let poll = |standby: &Standby| {
        let mut started = standby.started.lock().unwrap();
        if started.is_none() {
            match standby.ready.lock().unwrap().try_recv() {
                Ok(worker) => *started = Some(worker),
                Err(mpsc::TryRecvError::Empty) => return State::Starting,
                Err(mpsc::TryRecvError::Disconnected) => return State::Gone,
            }
        }
        let Some(worker) = started.as_ref() else {
            return State::Gone;
        };
        match platform::read_event(&worker.ack, std::time::Duration::ZERO) {
            Ok(None) => State::Starting,
            Ok(Some(platform::ReadEvent::Data)) if (&worker.ack).read(&mut [0]).ok() == Some(1) => {
                started.take().map_or(State::Gone, State::Ready)
            }
            _ => State::Gone,
        }
    };
    let mut index = 0;
    while index < pool.len() {
        match poll(&pool[index]) {
            State::Starting => index += 1,
            State::Ready(worker) => return Some((pool.remove(index)?, worker)),
            State::Gone => {
                pool.remove(index);
            }
        }
    }
    None
}

/// Remove and return the first ready worker. When every live standby is still
/// starting, wait up to `wait` for the oldest one instead of a cold launch.
#[cfg(windows)]
fn take_ready<S, W>(
    pool: &mut VecDeque<S>,
    ready: impl Fn(&S) -> &Mutex<mpsc::Receiver<W>>,
    wait: std::time::Duration,
) -> Option<(S, W)> {
    let mut index = 0;
    while index < pool.len() {
        let polled = ready(&pool[index]).lock().unwrap().try_recv();
        match polled {
            Ok(worker) => return Some((pool.remove(index)?, worker)),
            Err(mpsc::TryRecvError::Empty) => index += 1,
            Err(mpsc::TryRecvError::Disconnected) => {
                pool.remove(index);
            }
        }
    }
    let worker = ready(pool.front()?).lock().unwrap().recv_timeout(wait);
    match worker {
        Ok(worker) => Some((pool.pop_front()?, worker)),
        Err(mpsc::RecvTimeoutError::Timeout) => None,
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            pool.pop_front();
            None
        }
    }
}

#[cfg(windows)]
pub(crate) type LaunchingSubstitution = std::sync::OnceLock<platform::Child>;

impl Shell<'_> {
    pub(crate) fn warm_prompt_substitution(&mut self, fds: &Descriptors) {
        let mut pool = std::mem::take(&mut self.standby);
        pool.retain(|s| s.base.compatible(self) && s.matches_fds(fds));
        self.standby = pool;
        if self.standby.is_empty() {
            self.prepare_substitution(fds);
        }
    }

    #[cfg(windows)]
    pub(super) fn signal_editor_substitution(&self, pid: u32, sig: i32) -> Option<io::Result<()>> {
        self.launching_substitutions
            .iter()
            .filter_map(|s| s.get())
            .find(|c| c.pid() == pid)
            .map(|c| c.signal(sig))
    }

    /// Hand `code` to a ready standby worker. `None` when there is none, or
    /// the request cannot use it; the caller then launches another way.
    pub(super) fn standby_substitution(&mut self, code: &[u8], fds: &Descriptors) -> Option<File> {
        // Do not let an incompatible or dead older snapshot displace a
        // compatible ready one. A widget may have changed functions or cwd.
        let mut pool = std::mem::take(&mut self.standby);
        pool.retain(|s| s.matches_fds(fds) && s.base.compatible(self));
        #[cfg(windows)]
        let selected = take_ready(&mut pool, |s| &s.ready, STANDBY_WAIT);
        #[cfg(target_os = "linux")]
        let selected = take_acknowledged(&mut pool);
        self.standby = pool;
        let (standby, worker) = selected?;
        let job = standby.job(self, code, fds)?;
        let (reader, _writer) = standby.pipe.lock().unwrap().take()?;
        let own_input = standby.has(fds, 0);
        let extra: Vec<_> = fds
            .iter()
            .filter(|&(&fd, _)| fd > 2 || fd == 0 && !own_input)
            .filter_map(|(&fd, f)| Some((fd, f.as_ref()?.clone())))
            .collect();
        let child = worker.start_editor(&job, &extra)?;
        self.substitution_child(child);
        Some(reader)
    }

    #[cfg(windows)]
    pub(super) fn editor_substitution(&mut self, code: &[u8], fds: &Descriptors) -> Result<File> {
        self.launching_substitutions.retain(|slot| {
            slot.get().map_or_else(
                || Arc::strong_count(slot) > 1,
                |child| matches!(child.event(false), Ok(None)),
            )
        });
        if let Some(reader) = self.standby_substitution(code, fds) {
            return Ok(reader);
        }
        let (reader, writer) = platform::pipe()?;
        let group = self.options.contains_id(opt!("monitor"));
        let slot = Arc::new(LaunchingSubstitution::new());
        let mut launch = WorkerLaunch::capture(self, true)?;
        launch.env.launch_slot = Some(slot.clone());
        let mut inherited = fds.clone();
        inherited.insert(1, Some(Arc::new(writer)));
        substitution_stdin(
            &mut inherited,
            group,
            substitution_terminal(fds, &self.environment),
        )?;
        let code = code.to_owned();
        thread::Builder::new()
            .name("zeta-substitution".into())
            .spawn(move || {
                let err = inherited.get(&2).cloned().flatten();
                let result = launch.spawn(&code, inherited, platform::Launch::Group, None);
                match result {
                    Ok(_) => {}
                    Err(fault) => {
                        if let Some(err) = err {
                            let _ =
                                writeln!(&*err, "zeta: process substitution: {}", fault.message);
                        }
                    }
                }
            })?;
        self.launching_substitutions.push(slot);
        Ok(reader)
    }
}

impl Standby {
    fn matches_fds(&self, fds: &Descriptors) -> bool {
        self.has(fds, 2) && (self.has(fds, 0) || Self::input(fds).is_some())
    }
    fn has(&self, fds: &Descriptors, fd: i32) -> bool {
        let file = fds.get(&fd).and_then(Option::as_ref);
        file.map(Arc::as_ptr) == self.fds.get(&fd).map(std::sync::Weak::as_ptr)
    }
    /// An input that can go to the worker with the job, as the `/dev/null` of a
    /// widget. What a job reads from a terminal depends on job control.
    fn input(fds: &Descriptors) -> Option<&Arc<File>> {
        let input = fds.get(&0)?.as_ref()?;
        (!std::io::IsTerminal::is_terminal(&**input)).then_some(input)
    }
    fn job(&self, sh: &Shell<'_>, code: &[u8], fds: &Descriptors) -> Option<Vec<u8>> {
        if !self.matches_fds(fds) {
            return None;
        }
        self.base.job(sh, code).ok()?
    }
}

impl Worker {
    #[cfg_attr(target_os = "linux", allow(unused_mut))]
    fn start_editor(mut self, job: &[u8], extra: &[(i32, Arc<File>)]) -> Option<platform::Child> {
        key_span!(Worker);
        let mut packet;
        // Linux sends the descriptors with the frame; each entry names its
        // position among them instead of a handle in the worker.
        #[cfg(target_os = "linux")]
        let mut passed = Vec::with_capacity(extra.len());
        let job = if extra.is_empty() {
            job
        } else {
            packet = Vec::with_capacity(job.len() + extra.len() * 12);
            packet.extend(u32::try_from(extra.len()).ok()?.to_le_bytes());
            for (fd, file) in extra {
                packet.extend(fd.to_le_bytes());
                #[cfg(windows)]
                packet.extend((self.process.as_ref()?.copy_fd(file).ok()? as u64).to_le_bytes());
                #[cfg(target_os = "linux")]
                {
                    use std::os::fd::AsRawFd;
                    packet.extend((passed.len() as u64).to_le_bytes());
                    passed.push(file.as_raw_fd());
                }
            }
            packet.extend(&job[4..]);
            &packet
        };
        #[cfg(windows)]
        let sent = send_job(self.process.as_ref()?, &mut self.control, job);
        #[cfg(target_os = "linux")]
        let sent = send_job_with_fds(self.process.as_ref()?, &self.control, job, &passed);
        if !sent {
            return None;
        }
        self.process.take()
    }
}
fn send_job(child: &dyn JobBackend, control: &mut impl Write, job: &[u8]) -> bool {
    // An incomplete frame must never evaluate a prefix of the source on EOF.
    let Ok(length) = u32::try_from(job.len()) else {
        return false;
    };
    matches!(child.event(false), Ok(None))
        && control.write_all(&length.to_le_bytes()).is_ok()
        && control.write_all(job).is_ok()
        && matches!(child.event(false), Ok(None))
}
// The descriptors travel with the frame's length.
#[cfg(target_os = "linux")]
fn send_job_with_fds(child: &dyn JobBackend, control: &File, job: &[u8], fds: &[i32]) -> bool {
    if fds.is_empty() {
        return send_job(child, &mut &*control, job);
    }
    let Ok(length) = u32::try_from(job.len()) else {
        return false;
    };
    matches!(child.event(false), Ok(None))
        && platform::send_with_fds(control, &length.to_le_bytes(), fds).is_ok()
        && (&*control).write_all(job).is_ok()
        && matches!(child.event(false), Ok(None))
}

pub(super) fn run_job(
    sh: &mut Shell<'_>,
    mut fds: Descriptors,
    control: &File,
    shell_pid: u32,
) -> io::Result<i32> {
    #[cfg(windows)]
    let job = zeta_lex::read_bounded(control, MAX_PACKET)?;
    #[cfg(target_os = "linux")]
    let (job, mut passed) = {
        let (job, passed) = platform::read_with_fds(control, MAX_PACKET)?;
        (job, passed.into_iter().map(Some).collect::<Vec<_>>())
    };
    if job.is_empty() {
        return Ok(0);
    }
    key_span!(Worker);
    let mut frame = job.as_slice();
    let mut bytes = read_field(&mut frame)?;
    if !frame.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let count = read_number(&mut bytes)?;
    for _ in 0..count {
        let fd = read_number(&mut bytes)? as i32;
        let mut handle = [0; 8];
        bytes.read_exact(&mut handle)?;
        #[cfg(windows)]
        let file = platform::receive_fd(u64::from_le_bytes(handle) as usize)?;
        #[cfg(target_os = "linux")]
        let file = passed
            .get_mut(u64::from_le_bytes(handle) as usize)
            .and_then(Option::take)
            .ok_or(io::ErrorKind::InvalidData)?;
        fds.insert(fd, Some(Arc::new(file)));
    }
    let last_pid = read_number(&mut bytes)?;
    let last = read_number(&mut bytes)? as i32;
    let level = read_number(&mut bytes)?;
    let exiting = read_number(&mut bytes)? != 0;
    let contexts = read_field(&mut bytes)?;
    let invocation = read_field(&mut bytes)?;
    let zero = read_field(&mut bytes)?;
    let options = read_field(&mut bytes)?;
    let history = read_field(&mut bytes)?;
    let mut positional = read_field(&mut bytes)?;
    let jobs = Table::decode(read_field(&mut bytes)?)?;
    let mut reset = read_field(&mut bytes)?;
    let changes = read_field(&mut bytes)?;
    while !reset.is_empty() {
        sh.variables
            .remove(std::str::from_utf8(read_field(&mut reset)?).map_err(io::Error::other)?);
    }
    if !changes.is_empty() {
        let aliases = std::mem::take(&mut sh.aliases);
        let global = std::mem::take(&mut sh.global_aliases);
        let suffix = std::mem::take(&mut sh.suffix_aliases);
        sh.restore_state(changes, &fds)?;
        sh.aliases = aliases;
        sh.global_aliases = global;
        sh.suffix_aliases = suffix;
    }
    sh.jobs = jobs;
    sh.history.apply_delta(history)?;
    let mut args = vec![];
    while !positional.is_empty() {
        args.push(read_field(&mut positional)?.into());
    }
    sh.positional = Arc::new(args);
    sh.options = options
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    sh.eval_context = String::from_utf8_lossy(contexts)
        .split(':')
        .map(eval_context_entry)
        .collect();
    sh.invocation_name = invocation.into();
    sh.argzero = zero.into();
    sh.owns_process = true;
    sh.isolation = privileges::Isolation::Own;
    sh.shell_pid = shell_pid;
    sh.last_pid = last_pid;
    sh.last = last;
    sh.subshell_level = level;
    sh.exiting = exiting;
    let source = zeta_parse::decode_source(bytes);
    let script = zeta_parse::parse(&source).map_err(|e| io::Error::other(e.message))?;
    Ok(run(&script, &source, "zsh", &mut sh.state, fds).last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_directory_stack_retires_a_standby() {
        let tmp = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(tmp.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        let base = Baseline::capture(sh);
        assert!(base.compatible(sh));
        sh.dir_stack = Shared::new(vec![b"/x".to_vec()]);
        assert!(!base.compatible(sh));
    }

    #[test]
    fn a_changed_style_widget_or_key_retires_a_standby() {
        let tmp = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(tmp.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        let set = |sh: &mut Shell<'_>, words: &[&str]| {
            let words: Vec<_> = words.iter().map(|s| s.as_bytes().to_vec()).collect();
            assert_eq!(sh.zstyle(&words, &Descriptors::new()).unwrap(), 0);
        };
        set(sh, &[":a", "b", "c"]);
        let base = Baseline::capture(sh);
        assert!(base.compatible(sh));
        set(sh, &[":a", "b", "d"]);
        assert!(!base.compatible(sh));
        let base = Baseline::capture(sh);
        sh.widgets.insert("w".into(), b"w".to_vec());
        assert!(!base.compatible(sh));
        let base = Baseline::capture(sh);
        assert!(base.compatible(sh));
        sh.keymaps.select(true);
        assert!(!base.compatible(sh));
    }

    // It is told the directory by a name that leads elsewhere by now.
    #[cfg(target_os = "linux")]
    #[test]
    fn no_standby_starts_in_a_directory_that_was_renamed() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("old");
        std::fs::create_dir(&cwd).unwrap();
        let mut session = Interactive::with_io(cwd.clone(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        sh.worker = Some("simulated".into());
        sh.owns_process = true;
        sh.cwd_anchor = platform::DirectoryAnchor::open(&cwd).map(Arc::new);
        let fds = Descriptors::new();
        assert!(sh.plan_standby(&fds).is_some());
        std::fs::rename(&cwd, tmp.path().join("new")).unwrap();
        std::fs::create_dir(&cwd).unwrap();
        assert!(sh.plan_standby(&fds).is_none());
    }

    #[test]
    fn a_standby_from_before_a_kept_trap_is_retired() {
        let tmp = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(tmp.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        let fds = Descriptors::new();
        for trap in [b"trap : ZERR", b"trap : DEBUG".as_slice()] {
            let base = Baseline::capture(sh);
            assert_eq!(sh.evaluate(trap, "trap", &fds).unwrap(), 0);
            assert!(!base.compatible(sh));
            assert!(Baseline::capture(sh).compatible(sh));
        }
    }

    #[test]
    fn a_standby_from_before_a_change_of_the_ids_is_retired() {
        let tmp = tempfile::tempdir().unwrap();
        let session = Interactive::with_io(tmp.path().into(), Descriptors::new(), false).unwrap();
        for id in 0..4 {
            let mut base = Baseline::capture(&session.shell);
            base.state.ids[id] ^= 1;
            assert!(!base.compatible(&session.shell));
        }
    }

    #[cfg(windows)]
    #[test]
    fn request_waits_for_a_starting_standby_instead_of_missing_it() {
        // Every standby is still starting when the request arrives. The oldest
        // one becomes ready shortly after; the request must take it.
        let pool_of = |n: usize| {
            let (senders, receivers): (Vec<_>, VecDeque<_>) = (0..n)
                .map(|_| {
                    let (tx, rx) = mpsc::channel::<u32>();
                    (tx, Mutex::new(rx))
                })
                .unzip();
            (senders, receivers)
        };
        let (senders, mut pool) = pool_of(3);
        let mut senders = senders.into_iter();
        let oldest = senders.next().unwrap();
        let rest: Vec<_> = senders.collect();
        let starter = thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(20));
            oldest.send(7).unwrap();
        });
        let (_, worker) = take_ready(&mut pool, |s| s, STANDBY_WAIT)
            .expect("a standby starting before the request was not used");
        assert_eq!(worker, 7);
        assert_eq!(pool.len(), 2);
        starter.join().unwrap();

        // A ready later standby is taken without waiting; a dead one is dropped.
        let (senders, mut pool) = pool_of(3);
        drop(rest);
        let mut senders = senders.into_iter();
        drop(senders.next());
        let _starting = senders.next();
        senders.next().unwrap().send(9).unwrap();
        let begin = std::time::Instant::now();
        let (_, worker) = take_ready(&mut pool, |s| s, STANDBY_WAIT).unwrap();
        assert_eq!(worker, 9);
        assert!(begin.elapsed() < STANDBY_WAIT);
        assert_eq!(pool.len(), 1);

        // Nothing ever becomes ready: give up after the bounded wait.
        assert!(take_ready(&mut pool, |s| s, std::time::Duration::from_millis(5)).is_none());
        assert_eq!(pool.len(), 1);
    }

    // The input of a request is not the one that the worker started with, as in
    // a widget, which reads nothing from the terminal.
    fn with_input(mut fds: Descriptors) -> Descriptors {
        let mut input = crate::tests::tempfile().unwrap();
        input.write_all(b"typed\n").unwrap();
        input.rewind().unwrap();
        fds.insert(0, Some(Arc::new(input)));
        fds
    }

    #[cfg(windows)]
    #[test]
    fn ready_worker_runs_in_job_cwd_with_live_handler_fds() {
        let tmp = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(tmp.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        sh.worker = Some("simulated".into());
        sh.owns_process = true;
        let (done, completed) = mpsc::channel();
        sh.environment.worker_probe = Some(Arc::new(move |args, cwd, fds, _, _| {
            assert_eq!(args[1], "11", "unexpected cold launch");
            assert!(!fds.contains_key(&17), "idle worker owns a handler");
            assert_eq!(cwd, platform::system_directory().unwrap());
            // An empty control pipe waits for bytes. A disk snapshot is readable.
            assert!(platform::read_event(fds[&11].as_ref().unwrap(), Duration::ZERO)?.is_none());
            let fds = fds.clone();
            let done = done.clone();
            thread::spawn(move || {
                done.send(execute_worker_with(11, fds, false)).unwrap();
            });
            Ok(platform::Child::test_process())
        }));
        let handler = Arc::new(crate::tests::tempfile().unwrap());
        let fds = Descriptors::from([(17, Some(handler.clone()))]);
        sh.fd_handlers.insert(17, (b"handler".to_vec(), false));
        std::fs::write(tmp.path().join("in-job-dir"), []).unwrap();
        let (standby, launch) = sh.plan_standby(&fds).unwrap();
        launch().unwrap();
        sh.standby.push_back(Arc::new(standby));
        let fds = with_input(fds);
        let mut output = sh
            .editor_substitution(
                b"read x; [[ -f in-job-dir ]] && print -u17 handed; print restored $x",
                &fds,
            )
            .unwrap();
        assert!(sh.launching_substitutions.is_empty());
        let status = completed
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(status, 0);
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"restored typed\n");
        bytes.clear();
        (&*handler).rewind().unwrap();
        (&*handler).read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"handed\n");
    }

    // A file goes to the worker in the place of its input. Another terminal does
    // not: without job control the request must not read it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_standby_takes_another_input_unless_it_is_a_terminal() {
        let tmp = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(tmp.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        sh.worker = Some("simulated".into());
        sh.owns_process = true;
        let fds = Descriptors::new();
        let (standby, _launch) = sh.plan_standby(&fds).unwrap();
        assert!(standby.matches_fds(&fds));
        assert!(standby.matches_fds(&with_input(fds.clone())));
        let mut options = File::options();
        let terminal = options.read(true).write(true).open("/dev/ptmx").unwrap();
        let terminal = Some(Arc::new(terminal));
        assert!(!standby.matches_fds(&Descriptors::from([(0, terminal)])));
        let errors = with_input(fds).remove(&0).unwrap();
        assert!(!standby.matches_fds(&Descriptors::from([(2, errors)])));
    }

    // On Linux an editor request runs on a ready standby worker instead
    // of forking (a fork makes the rest of the key pay copy-on-write faults).
    // The job's extra descriptor reaches the worker over the control socket.
    // Any other route here launches a cold worker, which the probe refuses.
    #[cfg(target_os = "linux")]
    #[test]
    fn editor_request_runs_on_a_ready_standby_with_passed_fds() {
        let tmp = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(tmp.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        sh.worker = Some("simulated".into());
        sh.owns_process = true;
        let (done, completed) = mpsc::channel();
        let job_dir = tmp.path().to_owned();
        sh.environment.worker_probe = Some(Arc::new(move |args, cwd, fds, _, _| {
            assert_eq!(args[1], "11", "unexpected cold launch");
            assert!(!fds.contains_key(&17), "idle worker owns a handler");
            assert_eq!(cwd, job_dir.as_path());
            let fds = fds.clone();
            let done = done.clone();
            thread::spawn(move || {
                done.send(execute_worker_with(11, fds, false)).unwrap();
            });
            Ok(platform::Child::test_process())
        }));
        let handler = Arc::new(crate::tests::tempfile().unwrap());
        let fds = Descriptors::from([(17, Some(handler.clone()))]);
        sh.fd_handlers.insert(17, (b"handler".to_vec(), false));
        std::fs::write(tmp.path().join("in-job-dir"), []).unwrap();
        sh.prepare_substitution(&fds);
        sh.finish_standby_launches();
        // The worker acknowledges once its baseline is restored.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let standby = &sh.standby[0];
            let mut started = standby.started.lock().unwrap();
            if started.is_none() {
                *started = standby.ready.lock().unwrap().try_recv().ok();
            }
            if let Some(worker) = started.as_ref()
                && platform::read_event(&worker.ack, Duration::ZERO)
                    .unwrap()
                    .is_some()
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no acknowledgement");
            drop(started);
            thread::sleep(Duration::from_millis(1));
        }
        sh.editor = Some(crate::zle::test_editor());
        let fds = with_input(fds);
        let mut output = sh
            .substitution_reader(
                b"read x; [[ -f in-job-dir ]] && print -u17 handed; print restored $x",
                &fds,
            )
            .unwrap();
        sh.editor = None;
        assert!(sh.standby.is_empty(), "the standby was not used");
        let status = completed
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap();
        assert_eq!(status, 0);
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"restored typed\n");
        bytes.clear();
        (&*handler).rewind().unwrap();
        (&*handler).read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"handed\n");
    }

    // A descriptor sent with a frame arrives with it, in order; a file
    // or pipe carries the frame alone.
    #[cfg(target_os = "linux")]
    #[test]
    fn control_socket_carries_descriptors_with_the_frame() {
        let (reader, writer) = platform::socket_pair().unwrap();
        let (mut a, a_writer) = platform::pipe().unwrap();
        let mut b = crate::tests::tempfile().unwrap();
        {
            use std::os::fd::AsRawFd;
            let fds = [a_writer.as_raw_fd(), b.as_raw_fd()];
            platform::send_with_fds(&writer, b"head", &fds).unwrap();
        }
        (&writer).write_all(b"tail").unwrap();
        drop((writer, a_writer));
        let (bytes, passed) = platform::read_with_fds(&reader, MAX_PACKET).unwrap();
        assert_eq!(bytes, b"headtail");
        assert_eq!(passed.len(), 2);
        (&passed[0]).write_all(b"x").unwrap();
        drop(passed);
        let mut seen = Vec::new();
        a.read_to_end(&mut seen).unwrap();
        assert_eq!(seen, b"x");
        b.rewind().unwrap();
        let mut file = crate::tests::tempfile().unwrap();
        file.write_all(b"plain").unwrap();
        file.rewind().unwrap();
        let (bytes, passed) = platform::read_with_fds(&file, MAX_PACKET).unwrap();
        assert_eq!((bytes.as_slice(), passed.len()), (&b"plain"[..], 0));
    }

    #[test]
    fn dead_workers_and_closed_control_pipes_decline_dispatch() {
        struct Stub(Option<JobState>);
        impl JobBackend for Stub {
            fn pid(&self) -> u32 {
                1
            }
            fn event(&self, _: bool) -> io::Result<Option<JobState>> {
                Ok(self.0)
            }
            fn signal(&self, _: i32) -> io::Result<()> {
                unreachable!()
            }
        }
        for (status, broken) in [
            (None, true),
            (Some(JobState::Done(1)), false),
            (None, false),
        ] {
            let (reader, writer) = platform::pipe().unwrap();
            let mut reader = (!broken).then_some(reader);
            let mut writer = writer;
            let accepted = send_job(&Stub(status), &mut writer, b"echo ready");
            drop(writer);
            assert_eq!(accepted, status.is_none() && !broken);
            if let Some(reader) = &mut reader {
                let mut bytes = Vec::new();
                reader.read_to_end(&mut bytes).unwrap();
                if accepted {
                    assert!(
                        read_field(&mut bytes.as_slice())
                            .unwrap()
                            .ends_with(b"echo ready")
                    );
                } else {
                    assert!(bytes.is_empty());
                }
            }
        }
    }

    // A quote cannot join a Windows PATH list.
    #[cfg(windows)]
    #[test]
    fn standby_preparation_defers_packet_encoding_until_launch() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.owns_process = true;
        sh.worker = Some(dir.path().join("unused"));
        let invalid = PathBuf::from("invalid\"component");
        sh.automatic_fpath = HashSet::from([invalid.clone()]).into();
        let (_, launch) = sh.plan_standby(&fds).unwrap();
        let expected = env::join_paths([invalid]).unwrap_err().to_string();
        assert_eq!(launch().unwrap_err().to_string(), expected);
    }

    #[test]
    fn standby_snapshot_shares_variables_until_the_next_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        let base = Baseline::capture(sh);
        let name = "ZSH_VERSION";
        let untouched = base.state.variables.get(name).unwrap();
        sh.variables.remove("OSTYPE");
        assert!(std::ptr::eq(sh.variables.get(name).unwrap(), untouched));
        sh.variables.get_mut(name).unwrap().data = Data::Scalar(b"changed".to_vec());
        assert!(sh.variables.get(name) != Some(untouched));
        assert!(base.state.variables.contains_key("OSTYPE"));
    }

    #[test]
    fn standby_job_restores_deltas_and_rejects_a_different_function_table() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let parent = &mut session.shell;
        parent
            .evaluate(b"to_remove=x; value=old; f() { :; }", "test", &fds)
            .unwrap();
        parent.history.inject(&vec![b'x'; 16_384]);
        parent.options.insert_id(opt!("monitor"));
        let mut child = parent.subshell(false);
        let base = Baseline::capture(parent);
        parent
            .evaluate(
                b"unset to_remove; value=new; set -- one two; print -s remembered",
                "test",
                &fds,
            )
            .unwrap();
        parent.last_pid = 777;
        parent.exiting = true;
        crate::jobs::tests::Simulated::insert(&mut parent.jobs, 71, "other", None);
        assert!(
            base.state
                .variables
                .fpath()
                .is_none_or(|preset| !preset.searched())
        );
        let job = base
            .job(
                parent,
                b"[[ -z $to_remove && $value = new && $2 = two && $! = 777 \
                    && $jobtexts[1] = other ]]",
            )
            .unwrap()
            .unwrap();
        assert!(job.len() < 4096, "unchanged history was serialized");
        assert!(
            base.state
                .variables
                .fpath()
                .is_none_or(|preset| !preset.searched())
        );
        let mut file = crate::tests::tempfile().unwrap();
        file.write_all(&(job.len() as u32).to_le_bytes()).unwrap();
        file.write_all(&job).unwrap();
        file.rewind().unwrap();
        assert_eq!(
            run_job(&mut child, fds.clone(), &file, parent.shell_pid).unwrap(),
            0
        );
        assert_eq!(child.history.entries(), parent.history.entries());
        assert!(child.exiting);
        parent
            .evaluate(b"alias -s txt=print", "test", &fds)
            .unwrap();
        assert!(base.job(parent, b":").unwrap().is_none());
        parent.evaluate(b"unalias -s txt", "test", &fds).unwrap();
        assert!(base.job(parent, b":").unwrap().is_some());
        parent.evaluate(b"f() { return 2; }", "test", &fds).unwrap();
        assert!(base.job(parent, b":").unwrap().is_none());
    }
}
