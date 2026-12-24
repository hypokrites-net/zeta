//! The user and group IDs of the shell: unsetting PRIVILEGED (Src/options.c,
//! dosetopt) and assigning UID, EUID, GID, EGID and USERNAME (Src/params.c).
//!
//! The system calls go through [`Credentials`], so the rules run in tests
//! without another user's rights.
use super::*;
use std::sync::Mutex;

/// The three IDs a process has of each kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ids {
    pub real: u32,
    pub effective: u32,
    pub saved: u32,
}
impl Ids {
    pub(crate) fn all(id: u32) -> Self {
        Self {
            real: id,
            effective: id,
            saved: id,
        }
    }
    /// Whether the process has, or can take back, more than its real ID.
    pub(crate) fn borrowed(self) -> bool {
        self != Self::all(self.real)
    }
}

/// An entry of the user database.
#[derive(Clone, Debug)]
pub(crate) struct User {
    pub name: Vec<u8>,
    pub uid: u32,
    pub gid: u32,
}

/// The system calls that read and change the IDs of the whole process.
pub(crate) trait Credentials: Send + Sync {
    fn users(&self) -> Ids;
    fn groups(&self) -> Ids;
    /// setresuid
    fn set_users(&self, ids: Ids) -> io::Result<()>;
    /// setresgid
    fn set_groups(&self, ids: Ids) -> io::Result<()>;
    fn setuid(&self, uid: u32) -> io::Result<()>;
    fn seteuid(&self, uid: u32) -> io::Result<()>;
    fn setgid(&self, gid: u32) -> io::Result<()>;
    fn setegid(&self, gid: u32) -> io::Result<()>;
    fn initgroups(&self, user: &[u8], gid: u32) -> io::Result<()>;
    fn user(&self, uid: u32) -> io::Result<Option<User>>;
    fn user_named(&self, name: &[u8]) -> io::Result<Option<User>>;
    /// Whether nothing but this evaluation runs in the process, apart from
    /// `helpers` threads that copy a pipe or wait.
    fn alone(&self, helpers: usize) -> bool;
    /// Whether the process may set user or group IDs it does not have.
    fn capable(&self) -> bool;
    /// Go on in a child as well. The parent gets its ID, to `wait` for.
    fn fork(&self) -> io::Result<Option<u32>>;
    /// The status a child ended with, and what it used.
    fn wait(&self, child: u32) -> io::Result<(i32, Option<timing::ProcessUsage>)>;

    /// Whether a call could change an ID. Without other rights than those of
    /// the one user and group it only succeeds or fails.
    fn rights(&self) -> bool {
        let (users, groups) = (self.users(), self.groups());
        users.real == 0 || users.borrowed() || groups.borrowed() || self.capable()
    }
}

/// Whose IDs an evaluator would change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Isolation {
    /// The process is this shell's.
    #[default]
    Own,
    /// The process is another shell's, and runs on after this subshell.
    Shared,
    /// A worker reads the state of the shell that started it, and has the
    /// right IDs already. A declaration in that state must not change them.
    Restoring,
    /// The process is another shell's, but `contain` waits for this subshell further up the stack,
    /// so that the rest of it can move to a process of its own.
    Contained,
}

/// USERNAME: the user ID the shell last looked up and that user's name, which
/// is read on demand (Src/utils.c, get_username).
#[derive(Default)]
pub(crate) struct Username(Mutex<Option<(u32, Option<Vec<u8>>)>>);
impl Clone for Username {
    fn clone(&self) -> Self {
        Self(Mutex::new(self.0.lock().unwrap().clone()))
    }
}
impl Username {
    pub(crate) fn new(uid: u32) -> Self {
        Self(Mutex::new(Some((uid, None))))
    }
    fn uid(&self) -> Option<u32> {
        self.0.lock().unwrap().as_ref().map(|(uid, _)| *uid)
    }
    fn get(&self, credentials: &dyn Credentials) -> Vec<u8> {
        let uid = credentials.users().real;
        let mut cached = self.0.lock().unwrap();
        if let Some((known, Some(name))) = &*cached
            && *known == uid
        {
            return name.clone();
        }
        let user = credentials.user(uid).ok().flatten();
        let name = user.map(|user| user.name).unwrap_or_default();
        *cached = Some((uid, Some(name.clone())));
        name
    }
    fn set(&self, user: User) {
        *self.0.lock().unwrap() = Some((user.uid, Some(user.name)));
    }
}

/// A system error as zsh's %e prints it.
pub(super) fn error_words(error: &io::Error) -> String {
    let text = system_text(error);
    // EIO: "I/O error" keeps its capital.
    if error.raw_os_error() == Some(5) {
        return text;
    }
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

/// Give up every right the real user and group do not have, for good. Each
/// problem goes to `warn`; false if one was found. The IDs are then as far
/// down as the system let them go, and PRIVILEGED has to stay on.
fn drop_privileges(ids: &dyn Credentials, warn: &mut dyn FnMut(String)) -> bool {
    let users = ids.users();
    let groups = ids.groups();
    let (uid, gid) = (users.real, groups.real);
    let mut dropped = true;
    // The group first: without the user's rights it could not change.
    if let Err(error) = ids.set_groups(Ids::all(gid)) {
        warn(if error.kind() == io::ErrorKind::Unsupported {
            "PRIVILEGED: can't drop privileges; setresgid() and friends not available".into()
        } else {
            format!(
                "PRIVILEGED: can't drop privileges; failed to change group ID: {}",
                error_words(&error)
            )
        });
        return false;
    }
    if users.effective == 0 {
        match ids.user(uid) {
            Ok(Some(user)) => {
                if let Err(error) = ids.initgroups(&user.name, gid) {
                    warn(format!(
                        "can't drop privileges; failed to set supplementary group list: {}",
                        error_words(&error)
                    ));
                    return false;
                }
            }
            missing => {
                // getpwuid leaves errno at 0 for a user it does not know.
                let reason = missing
                    .err()
                    .map_or_else(|| "success".into(), |error| error_words(&error));
                warn(format!(
                    "can't drop privileges; failed to get user information for uid {uid}: {reason}"
                ));
                dropped = false;
            }
        }
    } else if uid != 0 && (users.borrowed() || groups.borrowed()) {
        // zsh does not look at the saved IDs here. After `EUID=$UID` in a
        // setuid shell it says nothing, though the groups are still root's.
        warn(format!(
            "PRIVILEGED: supplementary group list not changed due to lack of permissions: EUID={}",
            users.effective
        ));
        dropped = false;
    }
    if let Err(error) = ids.set_users(Ids::all(uid)) {
        warn(format!(
            "PRIVILEGED: can't drop privileges; failed to change user ID: {}",
            error_words(&error)
        ));
        return false;
    }
    // The system said yes: see that it is so.
    if ids.groups() != Ids::all(gid) {
        warn("PRIVILEGED: can't drop privileges; the group ID did not change".into());
        return false;
    }
    if ids.users() != Ids::all(uid) {
        warn("PRIVILEGED: can't drop privileges; the user ID did not change".into());
        return false;
    }
    // And that there is no way back.
    if uid != 0 {
        for old in [groups.effective, groups.saved] {
            if old != gid && (ids.setgid(old).is_ok() || ids.setegid(old).is_ok()) {
                let _ = ids.set_groups(Ids::all(gid));
                warn("PRIVILEGED: can't drop privileges; was able to restore the egid".into());
                return false;
            }
        }
        for old in [users.effective, users.saved] {
            if old != uid && (ids.setuid(old).is_ok() || ids.seteuid(old).is_ok()) {
                let _ = ids.set_users(Ids::all(uid));
                warn("PRIVILEGED: can't drop privileges; was able to restore the euid".into());
                return false;
            }
        }
    }
    dropped
}

/// Take the IDs of the shell that started this process. The executable may be
/// setuid, and starting it would then undo what the shell gave up.
fn adopt(ids: &dyn Credentials, users: Ids, groups: Ids) -> io::Result<()> {
    if ids.users() == users && ids.groups() == groups {
        return Ok(());
    }
    ids.set_groups(groups)?;
    ids.set_users(users)?;
    if ids.users() != users || ids.groups() != groups {
        return Err(io::Error::other("the user and group IDs did not change"));
    }
    Ok(())
}

/// The parameters whose value is the process's own.
pub(crate) fn is_identity(name: &str) -> bool {
    matches!(name, "UID" | "EUID" | "GID" | "EGID" | "USERNAME")
}

/// The status of a subshell that went on in a process of its own.
struct Moved(i32);

fn end_process(status: i32) -> ! {
    let status = platform::process_status(status);
    #[cfg(unix)]
    platform::exit_continuation(status);
    #[cfg(not(unix))]
    exit(status)
}

/// UID, EUID, GID and EGID, for another run of this executable.
pub(crate) fn current_ids() -> [u32; 4] {
    ["UID", "EUID", "GID", "EGID"].map(platform::identity)
}
pub(crate) fn adopt_ids([uid, euid, gid, egid]: [u32; 4]) -> io::Result<()> {
    let ids = |real, effective| Ids {
        real,
        effective,
        saved: effective,
    };
    match platform::credentials() {
        Some(own) => adopt(&*own, ids(uid, euid), ids(gid, egid)),
        None => Ok(()),
    }
}
/// The same as an argument of the command line.
#[cfg(target_os = "linux")]
pub(crate) fn ids_text() -> String {
    current_ids().map(|id| id.to_string()).join(",")
}
#[cfg(target_os = "linux")]
pub(crate) fn adopt_text(text: &str) -> io::Result<()> {
    let ids: Option<Vec<u32>> = text.split(',').map(|id| id.parse().ok()).collect();
    let ids = ids.and_then(|ids| ids.try_into().ok());
    adopt_ids(ids.ok_or_else(|| io::Error::other("invalid limited exec arguments"))?)
}

impl Runtime {
    /// This shell is the process, and may change whose it is.
    pub(super) fn own_process_ids(&mut self) {
        self.credentials = platform::credentials();
        self.username = Username::new(platform::identity("UID"));
    }
}

impl Shell<'_> {
    pub(super) fn identity(&self, name: &str) -> u32 {
        let Some(ids) = &self.credentials else {
            return platform::identity(name);
        };
        match name {
            "UID" => ids.users().real,
            "EUID" => ids.users().effective,
            "GID" => ids.groups().real,
            _ => ids.groups().effective,
        }
    }

    /// The value of USERNAME. A shell inside another program keeps what its
    /// environment says.
    pub(super) fn username(&self) -> Option<Vec<u8>> {
        let ids = self.credentials.as_deref()?;
        Some(self.username.get(ids))
    }

    /// Run a subshell's body. It may go on in a process of its own; its status
    /// is then in `last` as if it had run here.
    pub(super) fn contain(
        &mut self,
        fds: &Descriptors,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
        if self.credentials.is_none() {
            return body(self);
        }
        self.isolation = Isolation::Contained;
        let result = catch_unwind(AssertUnwindSafe(|| body(self)));
        if self.isolation == Isolation::Own {
            // This is the subshell's own process, and the end of it.
            self.end_own_process(result, fds);
        }
        result.unwrap_or_else(|payload| match payload.downcast::<Moved>() {
            Ok(moved) => {
                self.last = moved.0;
                Ok(())
            }
            Err(payload) => resume_unwind(payload),
        })
    }

    fn end_own_process(&mut self, result: thread::Result<Result<()>>, fds: &Descriptors) -> ! {
        let status = match result {
            Ok(Ok(())) => self.last,
            Ok(Err(fault)) => self.report_at(fault, fds, self.line),
            Err(_) => 1,
        };
        end_process(status)
    }

    /// The calls to run the stages of a pipeline with, all but the last one, if
    /// each needs a process as in zsh. On threads of the shell's process none
    /// of them could change its IDs, and neither could the last one.
    pub(super) fn stage_processes(
        &mut self,
        pipeline: &Pipeline<'_>,
    ) -> Option<Arc<dyn Credentials>> {
        let ids = self.credentials.clone()?;
        // Without rights only a stage that shows a need for it gets one, like
        // any other subshell with an assignment.
        let has = |text: &str| pipeline.source.contains(text);
        let assigns = || ["UID", "GID", "USERNAME"].iter().any(|name| has(name));
        // One that sends a signal to the shell must not get it too.
        let signals = || has("sysparams") || has("kill") && has("$$");
        // A copy of the shell cannot take the threads of the others along.
        let clones = self.modules.available('b', "clone");
        if !ids.rights() && !assigns() && !signals() && !clones {
            return None;
        }
        #[cfg(target_os = "linux")]
        self.finish_standby_launches();
        // Whoever starts the stages has to wait for them. For the sake of a
        // signal alone a subshell does not lose its jobs.
        let needed = ids.rights() || assigns() || clones;
        if self.isolation == Isolation::Contained && (needed || !self.has_own_jobs()) {
            self.isolate();
        }
        let alone = if clones {
            self.wait_until_alone(&*ids)
        } else {
            ids.alone(self.threads())
        };
        alone.then_some(ids)
    }

    /// Wait until a scan of PATH in the background is over, so that nothing but
    /// this evaluation runs in the process. False if that takes too long.
    pub(super) fn wait_until_alone(&self, ids: &dyn Credentials) -> bool {
        const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);
        let start = std::time::Instant::now();
        while !ids.alone(self.threads()) {
            if start.elapsed() > PATIENCE {
                return false;
            }
        }
        true
    }

    /// The other threads of the process that evaluate nothing: they copy a
    /// pipe, wait for a job, or wait until this one has done its part.
    pub(super) fn threads(&self) -> usize {
        self.helpers + self.crossed + self.persistent_relays.count() + jobs::reapers()
    }

    /// Before a thread starts or takes over that the rest of a subshell needs:
    /// afterwards it could not move without that thread.
    pub(super) fn isolate_early(&mut self) {
        if self.isolation == Isolation::Contained
            && self.credentials.as_ref().is_some_and(|ids| ids.rights())
        {
            self.isolate();
        }
    }

    /// Run a stage of a pipeline in a process of its own, for which the caller
    /// waits. `next` is the caller's end of the pipe that the stage writes to.
    pub(super) fn start_stage(
        mut self,
        ids: &dyn Credentials,
        next: &mut Option<Arc<std::fs::File>>,
        fds: Descriptors,
        run: impl FnOnce(&mut Self, Descriptors) -> Result<()>,
    ) -> io::Result<u32> {
        if let Some(child) = ids.fork()? {
            return Ok(child);
        }
        // The stage has to notice when nobody reads any more.
        *next = None;
        self.own_process();
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut self, fds.clone())));
        self.end_own_process(result, &fds)
    }

    /// Make sure that a change of the IDs reaches this shell alone. A subshell
    /// goes on in a process of its own, where zsh would have forked before.
    /// Returns false if others would share the change.
    pub(super) fn isolate(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        self.finish_standby_launches();
        let Some(ids) = self.credentials.clone() else {
            return false;
        };
        if self.isolation == Isolation::Shared || !ids.alone(self.threads()) {
            return false;
        }
        if self.isolation == Isolation::Contained {
            if self.crossed + self.waiting != 0 {
                return false;
            }
            match ids.fork() {
                Ok(None) => self.own_process(),
                // Nothing of the subshell may run here a second time.
                Ok(Some(child)) => {
                    let status = ids.wait(child).map_or(1, |(status, _)| status);
                    std::panic::resume_unwind(Box::new(Moved(status)))
                }
                Err(_) => return false,
            }
        }
        true
    }

    /// `$$` and the signals sent to it are the shell's. Where they must not mean
    /// this subshell too, it goes on in a process of its own.
    #[cfg(unix)]
    pub(super) fn leave_shell_process(&mut self) {
        if self.isolation == Isolation::Contained && std::process::id() == self.shell_pid {
            #[cfg(target_os = "linux")]
            crate::commands::finish_searches();
            self.isolate();
        }
    }

    /// Jobs that only the process that started them can wait for.
    fn has_own_jobs(&self) -> bool {
        !self.jobs.inherited && self.jobs.count() != 0
    }

    /// `$sysparams[pid]` is about to be read: that of a subshell is not `$$`.
    /// One with jobs keeps the shell's, as only the process that started them
    /// can wait for them.
    #[cfg(unix)]
    pub(super) fn own_process_id(&mut self) {
        if self.isolation == Isolation::Contained
            && self.modules.available('p', "sysparams")
            && !self.has_own_jobs()
        {
            self.leave_shell_process();
        }
    }

    /// An external command's assignments are made in its own process. True if
    /// one of `names` could change the IDs for good, so that the command has to
    /// move there before.
    pub(super) fn moves_command<'n>(&self, mut names: impl Iterator<Item = &'n str>) -> bool {
        let Some(ids) = &self.credentials else {
            return false;
        };
        names.any(|name| matches!(name, "UID" | "GID" | "USERNAME")) && ids.rights()
    }

    /// Go on with an external command in a process of its own, which
    /// `leave_moved_command` ends. In the shell the error carries the status.
    pub(super) fn move_command(&mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        self.finish_standby_launches();
        let Some(ids) = self.credentials.clone() else {
            return Ok(());
        };
        if !ids.alone(self.threads()) {
            // The assignment fails, and with it the command.
            return Ok(());
        }
        match ids.fork()? {
            None => {
                self.own_process();
                self.moved_command = true;
                self.options.remove_id(opt!("monitor"));
                Ok(())
            }
            Some(child) => Err(Fault {
                code: ids.wait(child)?.0,
                keep_command_list: true,
                ..Fault::error("")
            }),
        }
    }

    /// The end of a command that `move_command` moved.
    pub(super) fn leave_moved_command(&self, status: i32) {
        if self.moved_command {
            end_process(status);
        }
    }

    /// After a fork: the threads stayed in the other process, and so did the
    /// traps that a subshell does not have.
    fn own_process(&mut self) {
        self.isolation = Isolation::Own;
        self.leave_threads();
        #[cfg(unix)]
        {
            self.own_signals();
            self.jobs.leave_to_parent();
        }
    }

    /// After a fork: this thread is the only one.
    pub(super) fn leave_threads(&mut self) {
        (self.helpers, self.crossed, self.stacked) = (0, 0, 0);
        jobs::forget_reapers();
        // Nobody here can wait for the threads behind them.
        std::mem::forget(std::mem::take(&mut self.persistent_relays));
    }

    fn credentials_change(&mut self) {
        // Whom the function directories must belong to is decided as at start.
        self.automatic_fpath.settle();
        // An idle worker still has the old rights.
        #[cfg(any(windows, target_os = "linux"))]
        self.standby.clear();
    }

    /// Unsetting PRIVILEGED makes the shell unprivileged. False if that
    /// failed, wholly or in part; every reason is then printed.
    pub(super) fn drop_privileges(&mut self, fds: &Descriptors, line: usize) -> bool {
        if self.isolation == Isolation::Restoring {
            return true;
        }
        let mut warnings = Vec::new();
        let dropped = if self.credentials.is_some() {
            let alone = self.isolate();
            let ids = self.credentials.clone().expect("checked above");
            if alone || self.isolation == Isolation::Own || !ids.rights() {
                self.credentials_change();
                drop_privileges(&*ids, &mut |message| warnings.push(message))
            } else {
                // The shell that this one is a part of has not asked for it.
                warnings.push(
                    "PRIVILEGED: can't drop privileges; the subshell has no process of its own"
                        .into(),
                );
                false
            }
        } else if platform::borrowed_rights() {
            // They belong to the program this shell runs in.
            warnings.push(
                "PRIVILEGED: can't drop privileges; the process is not the shell's own".into(),
            );
            false
        } else {
            true
        };
        for message in warnings {
            let warning = Fault {
                builtin: Some("unsetopt"),
                ..Fault::error(message)
            };
            self.report_at(warning, fds, line);
        }
        dropped
    }

    /// Assign UID, EUID, GID or EGID.
    pub(super) fn set_identity(&mut self, name: &str, value: i64) -> Result<()> {
        if self.isolation == Isolation::Restoring {
            return Ok(());
        }
        let what = match name {
            "UID" => "user ID",
            "EUID" => "effective user ID",
            "GID" => "group ID",
            _ => "effective group ID",
        };
        // As the cast to uid_t.
        let id = value as u32;
        let result = if self.credentials.is_some() {
            let alone = self.isolate();
            let ids = self.credentials.clone().expect("checked above");
            if alone || !ids.rights() {
                self.credentials_change();
                match name {
                    "UID" => ids.setuid(id),
                    "EUID" => ids.seteuid(id),
                    "GID" => ids.setgid(id),
                    _ => ids.setegid(id),
                }
            } else {
                Err(refused(id))
            }
        } else if id == self.identity(name) {
            Ok(())
        } else {
            // An embedded shell must leave its host's credentials alone.
            Err(refused(id))
        };
        result.map_err(|error| {
            Fault::error(format!("failed to change {what}: {}", error_words(&error)))
        })
    }

    /// Assign USERNAME: become that user, if there is one and it is another.
    /// A failure is a warning.
    pub(super) fn set_username(&mut self, name: &[u8], fds: &Descriptors) {
        let Some(ids) = self.credentials.clone() else {
            return;
        };
        if self.isolation == Isolation::Restoring {
            return;
        }
        let Ok(Some(user)) = ids.user_named(name) else {
            return;
        };
        if self.username.uid() == Some(user.uid) {
            return;
        }
        if let Err(warning) = self.become_user(&*ids, user) {
            self.report_at(warning, fds, self.line);
        }
    }

    fn become_user(&mut self, ids: &dyn Credentials, user: User) -> Result<()> {
        let failed = |what: &str, error: io::Error| {
            Fault::error(format!("failed to change {what}: {}", error_words(&error)))
        };
        if !self.isolate() && ids.rights() {
            return Err(failed("user ID", refused(user.uid)));
        }
        self.credentials_change();
        // zsh does not look at the result. Nobody but root can set the list;
        // root must not hand on its own groups without a word.
        if let Err(error) = ids.initgroups(&user.name, user.gid)
            && ids.users().effective == 0
        {
            return Err(failed("supplementary group list", error));
        }
        ids.setgid(user.gid)
            .map_err(|error| failed("group ID", error))?;
        ids.setuid(user.uid)
            .map_err(|error| failed("user ID", error))?;
        self.username.set(user);
        Ok(())
    }

    /// The value a local of this name puts back when it ends.
    pub(super) fn saved_identity(&self, name: &str) -> Option<u32> {
        self.credentials.as_ref()?;
        if !is_identity(name) || self.variables.get(name).is_some_and(|p| p.hide_special) {
            return None;
        }
        // Reading the user's name can be slow. The real ID says who it is.
        let id = if name == "USERNAME" { "UID" } else { name };
        Some(self.identity(id))
    }

    /// Put the IDs back that locals or a command's assignments had changed.
    /// Effective user 0 comes first, as the others may need its rights.
    pub(super) fn restore_identities(&mut self, mut saved: Vec<(String, u32)>) {
        saved.sort_by_key(|(name, id)| match (name.as_str(), id) {
            ("EUID", 0) => 0,
            ("EGID", _) => 1,
            ("GID", _) => 2,
            ("EUID", _) => 3,
            ("UID", _) => 4,
            _ => 5,
        });
        for (name, id) in saved {
            if self.saved_identity(&name).is_none_or(|now| now == id) {
                continue;
            }
            let result = if name == "USERNAME" {
                let ids = self.credentials.clone().expect("checked above");
                match ids.user(id) {
                    Ok(Some(user)) => self.become_user(&*ids, user),
                    _ => Ok(()),
                }
            } else {
                self.set_identity(&name, i64::from(id))
                    .map_err(|fault| Fault {
                        ends_list: true,
                        ..fault
                    })
            };
            self.identity_errors.extend(result.err());
        }
    }

    /// The function whose locals left these errors says so.
    pub(super) fn name_identity_errors(&mut self, function: Option<&[u8]>) {
        if self.identity_errors.is_empty() {
            return;
        }
        let name: Arc<str> = String::from_utf8_lossy(function.unwrap_or(b"(anon)")).into();
        let line = self.line;
        for fault in &mut self.identity_errors {
            fault.location.get_or_insert_with(|| (name.clone(), line));
        }
    }

    /// Report what `restore_identities` could not put back.
    pub(super) fn report_identity_errors(&mut self, fds: &Descriptors) {
        for fault in std::mem::take(&mut self.identity_errors) {
            self.report_at(fault, fds, self.line);
        }
    }
}

/// The system's answer to an ID that the shell does not even ask for.
fn refused(id: u32) -> io::Error {
    // setuid(-1) is an error of its own.
    let (code, text) = if id == u32::MAX {
        (libc::EINVAL, "Invalid argument")
    } else {
        (libc::EPERM, "Operation not permitted")
    };
    if cfg!(unix) {
        io::Error::from_raw_os_error(code)
    } else {
        io::Error::other(text)
    }
}

#[cfg(test)]
#[path = "tests/privileges_leftovers.rs"]
mod leftovers;
#[cfg(test)]
#[path = "tests/privileges.rs"]
mod tests;
