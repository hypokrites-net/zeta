// Native pipeline groups and source-order wait statuses, following Src/jobs.c.
// Copyright (c) 1992-1997 Paul Falstad. See LICENSE.md.
use super::*;
use crate::redirect::PendingRelays;

// Src/jobs.c STAT_SUPERJOB/STAT_SUBJOB. The forked continuation joins the
// stopped pipeline's process group and blocks on a channel. Once this shell
// has reaped every member of the subjob it sends one byte, and the
// continuation goes on with the rest of the function or compound command
// (Src/exec.c execpline, list_pipe_child). From then on, further stops and
// the final status belong to the continuation.
pub(super) struct Superjob {
    subjob: Box<dyn JobBackend>,
    shell: Box<dyn JobBackend>,
    writer: Mutex<Option<Box<dyn Write + Send + Sync>>>,
    // A stop inside a function shows zsh's empty superjob text. A stop in a
    // compound command at the top level shows the subjob's processes.
    in_function: bool,
}

impl Superjob {
    // The continuation's side: wait until the subjob has ended. An end of
    // the channel (the parent died or the group was killed) also releases it.
    #[cfg(any(unix, test))]
    pub(super) fn wait_subjob(mut reader: impl Read) {
        let _ = reader.read(&mut [0]);
    }

    pub(super) fn new(
        subjob: Box<dyn JobBackend>,
        shell: Box<dyn JobBackend>,
        writer: Box<dyn Write + Send + Sync>,
        in_function: bool,
    ) -> Self {
        Self {
            subjob,
            shell,
            writer: Mutex::new(Some(writer)),
            in_function,
        }
    }
}

impl JobBackend for Superjob {
    fn pid(&self) -> u32 {
        self.subjob.pid()
    }
    fn last_pid(&self) -> u32 {
        self.shell.pid()
    }
    fn has_substitution_files(&self) -> bool {
        self.subjob.has_substitution_files()
    }
    // printjob shows the subjob's processes while it lives, else none: the
    // job table then shows the job's own text (empty in a function).
    fn stages(&self) -> Vec<platform::JobStage> {
        if self.in_function || self.writer.lock().unwrap().is_none() {
            return vec![];
        }
        self.subjob.stages()
    }
    fn signal(&self, sig: i32) -> io::Result<()> {
        // The continuation waits in the subjob's process group, so the
        // subjob's group signal reaches both, as killjb does for a superjob.
        if self.writer.lock().unwrap().is_some() {
            return self.subjob.signal(sig);
        }
        #[cfg(unix)]
        {
            platform::send_signal(-(self.pid() as i32), sig)
        }
        #[cfg(not(unix))]
        self.shell.signal(sig)
    }
    fn event(&self, block: bool) -> io::Result<Option<JobState>> {
        let mut channel = self.writer.lock().unwrap();
        if channel.is_some() {
            let event = self.subjob.event(block)?;
            if event.and_then(JobState::exit_status).is_none() {
                return Ok(event);
            }
            // A group-wide terminating signal can already have closed the
            // reader. Still reap the shell and report its state.
            let _ = channel.take().unwrap().write_all(&[0]);
        }
        drop(channel);
        self.shell.event(block)
    }
}

struct Member<C> {
    pid: u32,
    text: String,
    child: Option<C>,
    state: JobState,
    relays: Option<PendingRelays>,
    relay_error: Option<io::Error>,
}
impl<C: JobBackend> Member<C> {
    fn running(child: C, text: &str, relays: Option<PendingRelays>) -> Self {
        Self {
            pid: child.pid(),
            text: text.into(),
            child: Some(child),
            state: JobState::Running,
            relays,
            relay_error: None,
        }
    }

    fn refresh(&mut self) -> io::Result<()> {
        if let Some(child) = &self.child
            && let Some(event) = child.event(false)?
        {
            self.state = event;
            if event.exit_status().is_some() {
                self.child = None;
            }
        }
        if self.child.is_none() && self.relays.as_ref().is_some_and(PendingRelays::is_finished) {
            self.relay_error = self.relays.take().unwrap().finish().err();
            if self.relay_error.is_some() && self.state == JobState::Done(0) {
                self.state = JobState::Done(1);
            }
        }
        Ok(())
    }
}
pub(super) struct NativePipeline<C = platform::Child> {
    leader: u32,
    last_pid: u32,
    members: Mutex<Vec<Member<C>>>,
    pipefail: bool,
    substitution_files: Vec<Arc<tempfile::TempPath>>,
}
impl<C: JobBackend> NativePipeline<C> {
    fn single(child: C, text: &str, relays: PendingRelays) -> Self {
        let member = Member::running(child, text, Some(relays));
        Self {
            leader: member.pid,
            last_pid: member.pid,
            members: Mutex::new(vec![member]),
            pipefail: false,
            substitution_files: vec![],
        }
    }

    fn report_relay_error(&self, fds: Option<&Descriptors>) {
        let members = self.members.lock().unwrap();
        if let Some(e) = members.iter().find_map(|m| m.relay_error.as_ref())
            && let Some(mut stderr) = fds.and_then(|fds| platform::file(fds, 2).ok())
        {
            let _ = writeln!(stderr, "zsh: multio: {e}");
        }
    }

    fn statuses(&self) -> Vec<i32> {
        self.members
            .lock()
            .unwrap()
            .iter()
            .map(|m| match m.state {
                JobState::Done(n) => n,
                JobState::Stopped(s) | JobState::Signaled(s) => 128 + s,
                JobState::Running => 0,
            })
            .collect()
    }
    fn refresh(&self) -> io::Result<Option<JobState>> {
        let mut members = self.members.lock().unwrap();
        let mut resumed = false;
        for m in &mut *members {
            let stopped = matches!(m.state, JobState::Stopped(_));
            m.refresh()?;
            resumed |= stopped && m.state == JobState::Running;
        }
        if members.iter().any(|m| m.state == JobState::Running) {
            // None leaves the enclosing Process in its previous state. Forward
            // an external continue even when the shell didn't send SIGCONT.
            return Ok(resumed.then_some(JobState::Running));
        }
        if let Some(m) = members
            .iter()
            .find(|m| matches!(m.state, JobState::Stopped(_)))
        {
            return Ok(Some(m.state));
        }
        // A stopped downstream process may be needed to drain the pipe.
        // Only wait for pending output once the whole pipeline has exited.
        if members.iter().any(|m| m.relays.is_some()) {
            return Ok(None);
        }
        let state = members
            .iter()
            .rev()
            .map(|m| m.state)
            .find(|state| !self.pipefail || state.exit_status() != Some(0))
            .unwrap_or(JobState::Done(0));
        Ok(Some(state))
    }
}
impl<C: JobBackend> JobBackend for NativePipeline<C> {
    fn has_substitution_files(&self) -> bool {
        !self.substitution_files.is_empty()
    }

    fn pid(&self) -> u32 {
        self.leader
    }
    fn last_pid(&self) -> u32 {
        self.last_pid
    }
    fn stages(&self) -> Vec<platform::JobStage> {
        self.members
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.pid != 0)
            .map(|m| platform::JobStage {
                pid: m.pid,
                text: m.text.clone(),
                state: if m.child.is_none() && m.relays.is_some() {
                    JobState::Running
                } else {
                    m.state
                },
            })
            .collect()
    }
    fn event(&self, block: bool) -> io::Result<Option<JobState>> {
        loop {
            let event = self.refresh()?;
            if !block || matches!(event, Some(state) if state != JobState::Running) {
                return Ok(event);
            }
            thread::sleep(Duration::from_millis(4));
        }
    }
    fn signal(&self, sig: i32) -> io::Result<()> {
        let mut members = self.members.lock().unwrap();
        if self.leader == 0 || members.iter().all(|m| m.child.is_none()) {
            return Err(io::Error::other("no live process group"));
        }
        #[cfg(unix)]
        platform::send_signal(-(self.leader as i32), sig)?;
        for m in &mut *members {
            #[cfg(windows)]
            if let Some(c) = &m.child {
                c.signal(sig)?;
            }
            if sig == 18 && matches!(m.state, JobState::Stopped(_)) {
                m.state = JobState::Running;
            }
        }
        Ok(())
    }
}
impl<'a> Shell<'a> {
    /// Runs the last stage as a subshell on this thread: its assignments,
    /// `cd` and definitions stay in the child.
    pub(crate) fn subshell_stage(
        &self,
        cmd: &'a Command<'a>,
        fds: Descriptors,
        connected: Connected,
    ) -> Result<(i32, Option<Jump>)> {
        let mut child = self.subshell(true);
        child.contain(&fds.clone(), |child| {
            child.last = child.run_stage(cmd, fds, connected, false)?.0;
            Ok(())
        })?;
        Ok((platform::process_status(child.last), child.jump))
    }
}
#[cfg(target_os = "linux")]
impl<'a> Shell<'a> {
    /// With job control a subshell in the foreground is a job like any program:
    /// ^C ends it with all it runs, and ^Z stops it. None where it has to run in
    /// the shell's own process, because other threads are at work there.
    pub(crate) fn foreground_subshell(
        &mut self,
        cmd: &'a Command<'a>,
        body: &'a List<'a>,
        fds: &Descriptors,
    ) -> Option<Result<i32>> {
        if !self.monitor_foreground() || !self.owns_process || self.editor.is_some() {
            return None;
        }
        let ids = self.credentials.clone()?;
        self.finish_standby_launches();
        crate::commands::finish_searches();
        if !ids.alone(self.threads()) {
            return None;
        }
        platform::apply_deferred_terminal_modes();
        // The subshell waits until it has the terminal, for its keys.
        let (handed, hold) = io::pipe().ok()?;
        let hold = std::cell::Cell::new(Some(hold));
        let run = |child: &mut Self, fds: Descriptors| {
            child.lead_job()?;
            drop(hold.take());
            Superjob::wait_subjob(handed);
            child.last_command = crate::last_command(body)
                .map(|cmd| (std::ptr::from_ref(cmd) as usize, child.subshell_level));
            child.list(body, &fds);
            child.dispatch_trap("EXIT", &fds);
            Ok(child.close_redirections()?)
        };
        let child = self
            .subshell(false)
            .start_stage(&*ids, &mut None, fds.clone(), run)
            .ok()?;
        let child = platform::Child::leading_group(child);
        let text = functions::job_command_text(cmd, &self.script.documents);
        // The subshell itself is no compound command that stops half-way.
        self.current_shell_depth -= 1;
        let take = |pid| {
            let tty = Foreground::take(pid);
            drop(hold.take());
            tty
        };
        let status = |_: &_, state| match state {
            JobState::Stopped(sig) => 128 + sig,
            _ => state.exit_status().unwrap_or(1),
        };
        let result = self.foreground_with(child, &text, Some(fds), take, status);
        self.current_shell_depth += 1;
        self.restore_frozen_tty();
        Some(result.map_err(Into::into))
    }

    /// Go on as the first process of a job of its own.
    fn lead_job(&mut self) -> Result<()> {
        platform::lead_group()?;
        self.owns_process = true;
        if let Some(host) = &self.host {
            let mut host = host.lock().unwrap();
            for sig in [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU] {
                host.reset(sig)?;
            }
            // Src/exec.c, entersubsh: these end the subshell even if a trap
            // function of the shell is there for them.
            for (sig, name) in [
                (libc::SIGINT, "INT"),
                (libc::SIGQUIT, "QUIT"),
                (libc::SIGTERM, "TERM"),
            ] {
                if !self.traps.contains_key(name) {
                    host.reset(sig)?;
                }
            }
        }
        Ok(())
    }
}

/// The file through which the last stage of a pipeline hands its variables back.
fn state_file() -> io::Result<std::fs::File> {
    let mut file = temp::unnamed()?;
    file.write_all(&[1])?;
    Ok(file)
}

impl Shell<'_> {
    pub(crate) fn foreground_relay_child(
        &mut self,
        child: platform::Child,
        text: &str,
        fds: Option<&Descriptors>,
        relays: PendingRelays,
    ) -> io::Result<i32> {
        let group = NativePipeline::single(child, text, relays);
        self.foreground(group, text, fds, |pipeline, _| {
            pipeline.report_relay_error(fds);
            pipeline.statuses()[0]
        })
    }

    pub(crate) fn native_command(&self, cmd: &Command<'_>) -> bool {
        let Form::Simple(parts) = &cmd.form else {
            return false;
        };
        let Some(Part::Word(name)) = parts.iter().find(|p| !matches!(p, Part::Assignment { .. }))
        else {
            return false;
        };
        // On Windows the evaluator must run the output substitution after
        // the stage closes its writers. Direct launch drops the evaluator
        // that queued the consumer before the external command finishes.
        if cfg!(windows) && self.worker.is_some() && cmd.source.contains(">(") {
            return false;
        }
        !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_./:-+".contains(&c))
            && !builtins::is_core_builtin(name)
            && !builtins::DECLARATIONS.contains(name)
            && !self.aliases.contains_key(name.as_bytes())
            && !self.functions.contains_key(name.as_bytes())
            && !self.modules.available('b', name)
    }
    // Running these tails in a process group is equivalent to running them
    // in the shell as long as reads and assignments update the parent at the foreground wait boundary.
    fn copy_back_list(&self, list: &List<'_>, functions: bool) -> Option<bool> {
        let mut copy_back = false;
        for item in list {
            if item.end != Terminator::Sync || !item.pending_documents.is_empty() {
                return None;
            }
            for p in std::iter::once(&item.first).chain(item.rest.iter().map(|(_, p)| p)) {
                let [cmd] = p.commands.as_slice() else {
                    return None;
                };
                if p.prefix == Some(Prefix::Coproc) {
                    return None;
                }
                copy_back |= self.copy_back_tail(cmd, functions)?;
            }
        }
        Some(copy_back)
    }

    fn copy_back_tail(&self, cmd: &Command<'_>, functions: bool) -> Option<bool> {
        if !cmd.redirections.is_empty() {
            return None;
        }
        let parts = match &cmd.form {
            Form::Group(body) => return self.copy_back_list(body, functions),
            Form::If {
                branches,
                otherwise,
            } => {
                let mut copy = false;
                for (condition, body) in branches {
                    copy |= self.copy_back_list(condition, functions)?
                        | self.copy_back_list(body, functions)?;
                }
                if let Some(body) = otherwise {
                    copy |= self.copy_back_list(body, functions)?;
                }
                return Some(copy);
            }
            Form::While {
                condition, body, ..
            } => {
                return Some(
                    self.copy_back_list(condition, functions)?
                        | self.copy_back_list(body, functions)?,
                );
            }
            Form::Simple(parts) => parts,
            _ => return None,
        };
        let simple_value = |word: &str| {
            word.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-. ".contains(&c))
                || word
                    .trim_matches('"')
                    .strip_prefix('$')
                    .is_some_and(params::identifier)
        };
        if !parts.is_empty() && parts.iter().all(|p| matches!(p, Part::Assignment { name, append: false, value: Value::Scalar(v) } if params::identifier(name) && simple_value(v))) {
            return Some(true);
        }
        let (Part::Word(name), args) = parts.split_first()? else {
            return None;
        };
        if self.native_command(cmd)
            && args
                .iter()
                .all(|p| matches!(p, Part::Word(w) if simple_value(w)))
        {
            return Some(false);
        }
        if self.aliases.contains_key(name.as_bytes()) {
            return None;
        }
        if let Some(function) = self.functions.get(name.as_bytes()) {
            if !functions
                || !args
                    .iter()
                    .all(|p| matches!(p, Part::Word(w) if simple_value(w)))
            {
                return None;
            }
            let functions::FunctionKind::Defined(def) = &function.kind else {
                return None;
            };
            let script = def.tree().ok()?.borrow_dependent();
            let [item] = script.list.as_slice() else {
                return None;
            };
            let [definition] = item.first.commands.as_slice() else {
                return None;
            };
            let Form::Function { body, .. } = &definition.form else {
                return None;
            };
            if !definition.redirections.is_empty() || !script.documents.is_empty() {
                return None;
            }
            // A nested function may recurse or install dynamically scoped locals.
            return self.copy_back_list(body, false);
        }
        let mut end_options = false;
        for arg in args {
            let Part::Word(word) = arg else {
                return None;
            };
            let literal = word
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-. ".contains(&c));
            let expanded = word
                .trim_matches('"')
                .strip_prefix('$')
                .is_some_and(params::identifier);
            end_options |= *word == "--";
            let print_value = *name == "print" && end_options;
            if !(literal || expanded && (*name == "echo" || print_value)) {
                return None;
            }
            if !end_options
                && word.starts_with('-')
                && match *name {
                    "read" => !matches!(*word, "-r" | "-A" | "-rA" | "-Ar" | "--"),
                    "print" => !matches!(*word, "-r" | "-n" | "-l" | "--"),
                    _ => false,
                }
            {
                return None;
            }
        }
        match *name {
            "read" => Some(true),
            ":" | "true" | "false" | "echo" | "print" | "pwd" => Some(false),
            _ => None,
        }
    }

    /// zsh's execcmd_exec forks the last stage of a multi-stage pipeline
    /// only under sh emulation (`last1 == 2 && input && EMULATION(EMULATE_SH)`);
    /// other modes, ksh included, run it in the current shell.
    pub(crate) fn last_stage_in_subshell(&self, p: &Pipeline<'_>) -> bool {
        self.emulation == "sh" && p.commands.len() > 1
    }

    pub(crate) fn group_tail(&self, cmd: &Command<'_>) -> bool {
        self.native_command(cmd)
            || self.worker.is_some()
                && (matches!(cmd.form, Form::Subshell(_))
                    || self.copy_back_tail(cmd, true).is_some())
    }

    pub(super) fn launch_pipeline(
        &self,
        p: &Pipeline<'_>,
        fds: &Descriptors,
    ) -> Result<NativePipeline> {
        self.launch_stages(p, fds, None)
    }

    fn launch_stages(
        &self,
        p: &Pipeline<'_>,
        fds: &Descriptors,
        pipeline_result: Option<&Arc<std::fs::File>>,
    ) -> Result<NativePipeline> {
        let mut group = NativePipeline {
            leader: 0,
            last_pid: 0,
            members: Mutex::new(vec![]),
            pipefail: self.options.contains_id(opt!("pipefail")),
            substitution_files: self.substitution_files.clone(),
        };
        let mut input = None;
        for (i, cmd) in p.commands.iter().enumerate() {
            let mut effective = fds.clone();
            let mut connected = Connected::new();
            if let Some(fd) = input.take() {
                effective.insert(0, Some(fd));
                connected.insert(0, Direction::Input);
            }
            let link = p.pipes.get(i);
            let mut relays = None;
            let mut failed_setup = None;
            let launch = (|| {
                if link.is_some() {
                    let (r, w) = platform::pipe()?;
                    input = Some(Arc::new(r));
                    effective.insert(1, Some(Arc::new(w)));
                    connected.insert(1, Direction::Output);
                }
                let launch = if group.leader == 0 {
                    platform::Launch::Group
                } else {
                    platform::Launch::Join(group.leader)
                };
                // Expand a file substitution inside the job when a worker is
                // available. Its command scope then owns the path even if the
                // launching shell exits or disowns the job before it opens it.
                let file_argument = matches!(&cmd.form, Form::Simple(parts) if
                    parts.iter().any(|p| matches!(p, Part::Word(w) if w.starts_with("=("))))
                    || cmd.redirections.iter().any(|r| r.target.starts_with("=("));
                if !self.native_command(cmd)
                    || self.worker.is_some() && p.commands.len() == 1 && file_argument
                {
                    let mut source = word::bytes(cmd.source, self.encoding);
                    if link == Some(&Pipe::StdoutStderr) {
                        source.extend(b" 2>&1");
                    }
                    return self.spawn_stage(
                        &source,
                        effective,
                        launch,
                        pipeline_result.filter(|_| link.is_none()),
                    );
                }
                let mut shell = self.clone();
                let Form::Simple(parts) = &cmd.form else {
                    unreachable!()
                };
                let prepared = shell.prepare(
                    parts,
                    !cmd.redirections.is_empty(),
                    &effective,
                    &mut HashMap::new(),
                    &mut None,
                )?;
                let mut io = Redirections::new(effective, connected);
                if let Err(e) = io.apply_stage(
                    &mut shell,
                    &cmd.redirections,
                    link == Some(&Pipe::StdoutStderr),
                ) {
                    failed_setup = Some(io.fds);
                    return Err(e);
                }
                let (name, args) = prepared
                    .words
                    .split_first()
                    .ok_or_else(|| Fault::error("missing command"))?;
                let result = shell.launch_external(
                    name,
                    args,
                    &io.fds,
                    &Default::default(),
                    shell.child_environment(),
                    launch,
                );
                if result.is_ok() {
                    // Stage expansion runs in a short-lived clone. Keep its new
                    // paths until the whole pipeline has finished.
                    group.substitution_files.extend(
                        shell
                            .substitution_files
                            .drain(self.substitution_files.len()..),
                    );
                }
                if io.has_relays() {
                    relays = Some(io.into_relays());
                }
                result
            })();
            let member = match launch {
                Ok(c) => {
                    if group.leader == 0 {
                        group.leader = c.pid();
                    }
                    group.last_pid = c.pid();
                    Member::running(
                        c,
                        &functions::job_command_text(cmd, &self.script.documents),
                        relays,
                    )
                }
                Err(e) => {
                    let code = self.clone().report(
                        e,
                        failed_setup.as_ref().unwrap_or(fds),
                        Some(cmd.source),
                    );
                    Member {
                        pid: 0,
                        text: functions::job_command_text(cmd, &self.script.documents),
                        child: None,
                        state: JobState::Done(code),
                        relays,
                        relay_error: None,
                    }
                }
            };
            group.members.get_mut().unwrap().push(member);
        }
        Ok(group)
    }
    pub(crate) fn start_coprocess(
        &mut self,
        p: &Pipeline<'_>,
        fds: &Descriptors,
    ) -> Result<Vec<i32>> {
        let (input, writer) = platform::pipe()?;
        let (reader, output) = platform::pipe()?;
        let mut child_fds = fds.clone();
        child_fds.insert(0, Some(Arc::new(input)));
        child_fds.insert(1, Some(Arc::new(output)));
        self.environment.background_job = true;
        let group = self.launch_pipeline(p, &child_fds);
        self.environment.background_job = false;
        let group = group?;
        if group.pid() == 0 {
            return Ok(group.statuses());
        }
        self.coprocess = Some([Arc::new(reader), Arc::new(writer)]);
        self.last_pid = group.last_pid();
        self.local_job_table();
        self.job_warning_delay = 0;
        let runtime = &mut *self.state;
        let id = runtime.jobs.insert(
            &runtime.cwd,
            functions::job_pipeline_text(p, &self.script.documents),
            Box::new(group),
            JobState::Running,
        );
        self.jobs.spawned(id);
        if self.options.contains_id(opt!("monitor")) {
            writeln!(platform::file(fds, 2)?, "{}", self.jobs.spawn_line(id))?;
        }
        Ok(vec![0])
    }

    pub(crate) fn coprocess_fd(&self, output: bool) -> Result<Arc<std::fs::File>> {
        self.coprocess
            .as_ref()
            .map(|pair| pair[usize::from(output)].clone())
            .ok_or_else(|| Fault::error("no coprocess"))
    }

    pub(crate) fn foreground_pipeline(
        &mut self,
        p: &Pipeline<'_>,
        fds: &Descriptors,
    ) -> Result<Vec<i32>> {
        let capture = p
            .commands
            .last()
            .is_some_and(|cmd| self.copy_back_tail(cmd, true) == Some(true))
            && !self.last_stage_in_subshell(p);
        let file = if capture {
            Some(Arc::new(state_file()?))
        } else {
            None
        };
        let group = self.launch_stages(p, fds, file.as_ref())?;
        if group.leader == 0 {
            return Ok(group.statuses());
        }
        let (mut statuses, state) = self.foreground(
            group,
            &functions::job_pipeline_text(p, &self.script.documents),
            Some(fds),
            |pipeline, state| {
                pipeline.report_relay_error(Some(fds));
                (pipeline.statuses(), state)
            },
        )?;
        if let Some(file) = file {
            if matches!(state, JobState::Stopped(_)) {
                // Mutations made after fg/bg belong to the resumed shell.
                // Clear the header without moving the worker's write offset.
                #[cfg(unix)]
                std::os::unix::fs::FileExt::write_all_at(file.as_ref(), &[0], 0)?;
            }
            if let Err(e) = self.restore_pipeline_result(&file, fds) {
                *statuses.last_mut().unwrap() = self.report(e, fds, None);
            }
        }
        Ok(statuses)
    }

    pub(crate) fn restore_pipeline_result(
        &mut self,
        mut file: &std::fs::File,
        fds: &Descriptors,
    ) -> Result<()> {
        file.seek(io::SeekFrom::Start(1))?;
        let mut reader = io::BufReader::new(file);
        loop {
            let mut size = [0; 4];
            if let Err(e) = reader.read_exact(&mut size) {
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    return Ok(());
                }
                return Err(e.into());
            }
            let len = u32::from_le_bytes(size);
            let mut buffer = Vec::new();
            reader
                .by_ref()
                .take(u64::from(len))
                .read_to_end(&mut buffer)?;
            // A stopped or signalled process can leave an incomplete final record.
            if buffer.len() != len as usize {
                return Ok(());
            }
            let mut record = buffer.as_slice();
            let name = std::str::from_utf8(read_field(&mut record)?).map_err(io::Error::other)?;
            let count = read_number(&mut record)?;
            let value = if count == u32::MAX {
                Data::Scalar(read_field(&mut record)?.to_vec())
            } else {
                let mut values = Vec::new();
                for _ in 0..count {
                    values.push(read_field(&mut record)?.to_vec());
                }
                Data::Array(values)
            };
            self.assign(name, value, false, fds)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, sync::mpsc};

    #[cfg(windows)]
    #[test]
    fn stage_with_an_output_substitution_keeps_an_evaluator() {
        let source = "writer ordinary | writer prefix,>(read line),suffix | writer > >(read line)";
        let script = zeta_parse::parse(source).unwrap();
        let mut state = new_runtime("zsh", std::env::temp_dir(), &[]);
        state.worker = Some(PathBuf::from("worker"));
        let shell = Shell {
            script: &script,
            source,
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding: source.source().1,
            name: "zsh",
            state: ShellState::Borrowed(&mut state),
            widget_refresh: None,
        };
        let commands = &script.list[0].first.commands;
        assert!(shell.native_command(&commands[0]));
        assert!(!shell.native_command(&commands[1]));
        assert!(!shell.native_command(&commands[2]));
    }

    #[test]
    fn closed_stdout_native_setup_reports_on_the_stage_line() {
        // Both stages fail during redirection, before any process launch.
        // Preserve both diagnostics even though the first stage closed stderr.
        let source = ":\nmissing_command 2>&- >&- |& missing_command >&- 2>&1";
        let script = zeta_parse::parse(source).unwrap();
        let mut state = new_runtime("zsh", std::env::temp_dir(), &[]);
        let shell = Shell {
            script: &script,
            source,
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding: source.source().1,
            name: "zsh",
            state: ShellState::Borrowed(&mut state),
            widget_refresh: None,
        };
        let (mut reader, writer) = platform::pipe().unwrap();
        let fds = Descriptors::from([(2, Some(Arc::new(writer)))]);
        let job = shell.launch_pipeline(&script.list[1].first, &fds).unwrap();
        assert_eq!(job.statuses(), [1, 1]);
        drop(fds);
        let mut err = String::new();
        reader.read_to_string(&mut err).unwrap();
        assert_eq!(err, "zsh:2: 1: Bad file descriptor\n".repeat(2));
    }

    struct Scripted(u32, Mutex<VecDeque<JobState>>);

    impl JobBackend for Scripted {
        fn pid(&self) -> u32 {
            self.0
        }
        fn event(&self, block: bool) -> io::Result<Option<JobState>> {
            assert!(!block);
            Ok(Some(
                self.1
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("child already reaped"),
            ))
        }
        fn signal(&self, _: i32) -> io::Result<()> {
            unreachable!()
        }
    }

    #[test]
    fn superjob_releases_the_continuation_after_the_subjob_ends() {
        use JobState::{Done, Running, Stopped};
        let producer = Scripted(10, Mutex::new([Done(7)].into()));
        let consumer = Scripted(11, Mutex::new([Stopped(20), Running, Done(0)].into()));
        let pipeline = NativePipeline {
            leader: 10,
            last_pid: 11,
            pipefail: true,
            substitution_files: vec![],
            members: Mutex::new(vec![
                Member::running(producer, "produce", None),
                Member::running(consumer, "consume", None),
            ]),
        };
        let shell = Scripted(12, Mutex::new([Stopped(19), Done(33)].into()));
        let mut file = crate::tests::tempfile().unwrap();
        let job = Superjob::new(
            Box::new(pipeline),
            Box::new(shell),
            Box::new(file.try_clone().unwrap()),
            false,
        );
        assert_eq!(job.event(false).unwrap(), Some(Stopped(20)));
        // A live subjob outside a function shows its own processes.
        let texts = |job: &Superjob| job.stages().into_iter().map(|s| s.text).collect::<Vec<_>>();
        assert_eq!(texts(&job), ["produce", "consume"]);
        assert_eq!(job.event(false).unwrap(), Some(Running));
        assert_eq!(file.metadata().unwrap().len(), 0);
        assert_eq!(job.event(false).unwrap(), Some(Stopped(19)));
        assert!(texts(&job).is_empty());
        file.rewind().unwrap();
        let mut bytes = vec![];
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, [0]);
        file.rewind().unwrap();
        Superjob::wait_subjob(file);
        assert_eq!(job.event(false).unwrap(), Some(Done(33)));
    }

    #[test]
    fn the_state_file_gets_over_a_denied_name() {
        crate::temp::tests::check_denials(&std::env::temp_dir(), || match state_file() {
            Ok(_) => String::new(),
            Err(e) => e.to_string(),
        });
    }

    #[test]
    fn monitored_child_waits_for_the_last_relay_byte() {
        let mut output = crate::tests::tempfile().unwrap();
        let mut writer = output.try_clone().unwrap();
        let (release, gate) = mpsc::channel();
        let relays = PendingRelays::simulated(move || {
            let _ = gate.recv();
            writer.write_all(b"last")
        });
        let child = Scripted(10, Mutex::new([JobState::Done(0)].into()));
        let job = NativePipeline::single(child, "one", relays);
        assert_eq!(job.event(false).unwrap(), None);
        assert_eq!(job.stages()[0].state, JobState::Running);
        release.send(()).unwrap();
        assert_eq!(job.event(true).unwrap(), Some(JobState::Done(0)));
        output.rewind().unwrap();
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"last");
    }

    #[test]
    fn stopped_pipeline_keeps_relays_and_reports_failure_after_resume() {
        let (release, gate) = mpsc::channel();
        let relays = PendingRelays::simulated(move || {
            let _ = gate.recv();
            Err(io::Error::other("short write"))
        });
        let producer = Scripted(10, Mutex::new([JobState::Done(0)].into()));
        let mut job = NativePipeline::single(producer, "producer", relays);
        let events = [JobState::Stopped(19), JobState::Running, JobState::Done(0)];
        let consumer = Scripted(11, Mutex::new(events.into()));
        job.members
            .get_mut()
            .unwrap()
            .push(Member::running(consumer, "consumer", None));
        job.pipefail = true;
        assert_eq!(job.event(false).unwrap(), Some(JobState::Stopped(19)));
        assert_eq!(job.event(false).unwrap(), Some(JobState::Running));
        assert_eq!(job.event(false).unwrap(), None);
        release.send(()).unwrap();
        assert_eq!(job.event(true).unwrap(), Some(JobState::Done(1)));
        assert_eq!(job.statuses(), [1, 0]);
        job.pipefail = false;
        assert_eq!(job.event(false).unwrap(), Some(JobState::Done(0)));
        let mut stderr = crate::tests::tempfile().unwrap();
        let fds = Descriptors::from([(2, Some(Arc::new(stderr.try_clone().unwrap())))]);
        job.report_relay_error(Some(&fds));
        stderr.rewind().unwrap();
        let mut diagnostic = String::new();
        stderr.read_to_string(&mut diagnostic).unwrap();
        assert!(diagnostic.contains("multio: short write"));
    }
}

#[cfg(test)]
#[path = "../tests/d03_pipeline_fds.rs"]
mod d03_pipeline_fds;
