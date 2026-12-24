//! The builtin `clone` of zsh/clone, after zshmodules(1). This file is original.
//!
//! The running shell goes on twice: in this process, and in a copy of it that
//! has another terminal. The copy is a fork, because the rest of the command
//! line runs in both: what is under way lives on this thread's stack, in the
//! syntax trees and scopes that each call above this one borrows, and no
//! packet for a new process could carry that. The state of a subshell that
//! `jobs.rs` sends to a worker starts at the beginning of a command.
//!
//! A fork takes only the calling thread along, so it is safe where nothing the
//! copy will use depends on another one:
//!
//! - Threads. The shell waits until no other thread evaluates, scans PATH or
//!   starts a worker. The others copy a pipe or wait for a process and hold no
//!   lock. The copy never waits for them (`Relay::join`, `forget_reapers`). If
//!   a deep evaluation went on in a thread for the sake of its stack, the copy
//!   would have no thread to return to, and `clone` fails. While zsh/clone is
//!   loaded such a thread starts only when the stack at hand is used up.
//! - Subshells. One that runs on the shell's own thread moves to a process
//!   first (`isolate`), as the copy must end where the subshell ends. While
//!   zsh/clone is loaded, the stages of a pipeline are processes for the same
//!   reason.
//! - Output. The shell writes to its descriptors without a buffer, so nothing
//!   can appear twice.
//! - What the first shell owns: jobs, their processes, idle workers, sessions
//!   of zpty and temporary files. The copy forgets them without running their
//!   destructors, which would signal, wait or remove.
//! - Descriptors. Those further up the stack lead to the first terminal or keep
//!   a pipe open. `enter_terminal` gives them another file.
//! - The editor reads standard input and asks the system for the size and the
//!   modes of the terminal at each prompt. It has no state of the terminal but
//!   the modes to put back, and these are restored before the fork.
use super::*;

fn failed(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("clone"),
        ..Fault::error(message)
    }
}

impl Shell<'_> {
    pub(super) fn clone_builtin(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        // Argument errors return before any terminal is opened.
        let [tty] = args.strip_prefix(&[b"--".to_vec()]).unwrap_or(args) else {
            return Err(failed("usage: clone tty"));
        };
        #[cfg(not(unix))]
        {
            let _ = (tty, fds);
            Err(failed("not supported on this system"))
        }
        #[cfg(unix)]
        self.clone_to(tty, fds)
    }

    #[cfg(unix)]
    fn clone_to(&mut self, tty: &[u8], fds: &Descriptors) -> Result<i32> {
        let name = String::from_utf8_lossy(tty);
        let path = word::native(tty).map_err(|e| failed(e.message))?;
        let path = if tty.is_empty() {
            // Not the current directory.
            path.into()
        } else {
            word::file_path(&self.cwd, path)
        };
        let file = platform::open_terminal(&path)
            .map_err(|e| failed(format!("{name}: {}", privileges::error_words(&e))))?;
        self.fork_alone()?;
        let copy = platform::fork_session()
            .map_err(|e| failed(format!("fork failed: {}", privileges::error_words(&e))))?;
        match copy {
            Some(pid) => self.last_pid = pid,
            None => self.second_shell(file, &name, fds),
        }
        Ok(0)
    }

    /// Make sure that this thread can go on alone in a copy of the process, and
    /// that the process is this shell's.
    #[cfg(unix)]
    fn fork_alone(&mut self) -> Result<()> {
        // A scan of a slow PATH may still be running.
        const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);
        #[cfg(target_os = "linux")]
        self.finish_standby_launches();
        let Some(ids) = self.credentials.clone() else {
            return Err(failed("the process is not the shell's own"));
        };
        let start = std::time::Instant::now();
        while !ids.alone(self.threads()) {
            if start.elapsed() > PATIENCE {
                return Err(failed("another part of the shell is still running"));
            }
        }
        if !self.isolate() {
            return Err(failed("the subshell has no process of its own"));
        }
        if self.stacked != 0 {
            return Err(failed("too many functions and lists around it"));
        }
        Ok(())
    }

    /// What is different in the copy: its terminal, its IDs, and that nothing
    /// the first shell started belongs to it.
    #[cfg(unix)]
    fn second_shell(&mut self, tty: std::fs::File, name: &str, fds: &Descriptors) {
        use std::os::fd::AsRawFd;
        self.shell_pid = std::process::id();
        self.parent_pid = platform::readiness::parent_pid();
        self.last_pid = 0;
        self.leave_first_shell();

        let raw = |fd: &i32, file: &Option<Arc<std::fs::File>>| {
            file.as_ref()
                .filter(|_| *fd > 2)
                .map(|file| file.as_raw_fd())
        };
        // A lock belongs to the open file. If the copy kept it, the first shell
        // could not give it up.
        let locks = std::mem::take(&mut self.modules.locks);
        let (release, keep): (Vec<_>, Vec<_>) = fds
            .iter()
            .chain(self.permanent_fds.iter().map(|(fd, (_, file))| (fd, file)))
            .filter_map(|(fd, file)| Some((locks.contains_key(fd), raw(fd, file)?)))
            .partition(|(locked, _)| *locked);
        let release: Vec<_> = release.into_iter().map(|(_, fd)| fd).collect();
        let mut keep: Vec<_> = keep.into_iter().map(|(_, fd)| fd).collect();
        keep.extend(self.substitution_pipes.iter().map(|pipe| pipe.as_raw_fd()));

        let Ok((streams, controlling)) = platform::enter_terminal(tty, &keep, &release) else {
            // Without streams there is nothing to say and nobody to say it to.
            platform::exit_continuation(1);
        };
        for &fd in locks.keys() {
            self.persist_descriptor(fd, None);
        }
        // Every list further up takes these over when it goes on.
        let mut own = Descriptors::new();
        for (fd, file) in (0..).zip(streams) {
            let file = Some(Arc::new(file));
            own.insert(fd, file.clone());
            self.persist_descriptor(fd, file);
        }
        if !controlling {
            let message = format!("could not make {name} my controlling tty, job control disabled");
            self.report_at(failed(message), &own, self.line);
            self.options.remove_id(opt!("monitor"));
        }
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            self.options.remove_id(opt!("zle"));
            self.without_terminal = true;
        }
    }

    /// Forget what belongs to the first shell, and leave it as it is there.
    #[cfg(unix)]
    fn leave_first_shell(&mut self) {
        // The threads that worked for it stayed there.
        self.helpers = 0;
        jobs::forget_reapers();
        std::mem::forget(std::mem::take(&mut self.persistent_relays));
        self.jobs.forget();
        self.inherited_jobs = false;
        self.substitutions.forget();
        self.output_substitutions.forget();
        std::mem::forget(std::mem::take(&mut self.substitution_files));
        std::mem::forget(std::mem::take(&mut self.ptys));
        // The first shell's workers end when all handles of their input close.
        #[cfg(target_os = "linux")]
        {
            self.standby.clear();
            jobs::forget_retired();
        }
        self.coprocess = None;
        self.pipeline_result = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_errors_and_a_shell_inside_another_program() {
        let dir = tempfile::tempdir().unwrap();
        let mut shell =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let mut fails = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(|s| s.as_bytes().to_vec()).collect();
            let error = shell.shell.clone_builtin(&args, &shell.fds).unwrap_err();
            assert_eq!(error.builtin, Some("clone"));
            (error.code, error.message)
        };
        for args in [&[][..], &["--"], &["a", "b"]] {
            assert_eq!(fails(args), (1, "usage: clone tty".into()));
        }
        if cfg!(unix) {
            assert_eq!(
                fails(&["--", "/no/such/tty"]),
                (1, "/no/such/tty: no such file or directory".into())
            );
            assert_eq!(
                fails(&["/dev/null"]),
                (1, "the process is not the shell's own".into())
            );
        } else {
            assert_eq!(
                fails(&["/dev/null"]),
                (1, "not supported on this system".into())
            );
        }
    }
}
