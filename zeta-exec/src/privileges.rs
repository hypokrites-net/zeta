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
    /// Whether nothing but this evaluation, which `readers` threads collect
    /// the output of, runs in the process.
    fn alone(&self, readers: usize) -> bool;
    /// Go on in a child. The parent gets the status the child ended with.
    fn fork(&self) -> io::Result<Option<i32>>;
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
fn error_words(error: &io::Error) -> String {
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
            let status = match result {
                Ok(Ok(())) => self.last,
                Ok(Err(fault)) => self.report_at(fault, fds, self.line),
                Err(_) => 1,
            };
            end_process(status);
        }
        result.unwrap_or_else(|payload| match payload.downcast::<Moved>() {
            Ok(moved) => {
                self.last = moved.0;
                Ok(())
            }
            Err(payload) => resume_unwind(payload),
        })
    }

    /// Make sure that a change of the IDs reaches this shell alone. A subshell
    /// goes on in a process of its own, where zsh would have forked before.
    /// Returns false if others would share the change.
    fn isolate(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        self.finish_standby_launches();
        let Some(ids) = self.credentials.clone() else {
            return false;
        };
        if self.isolation == Isolation::Shared || !ids.alone(self.capture_readers) {
            return false;
        }
        if self.isolation == Isolation::Contained {
            match ids.fork() {
                Ok(None) => self.own_process(),
                // Nothing of the subshell may run here a second time.
                Ok(Some(status)) => std::panic::resume_unwind(Box::new(Moved(status))),
                Err(_) => return false,
            }
        }
        true
    }

    /// An external command's assignments are made in its own process. True if
    /// one of `names` could change the IDs for good, so that the command has to
    /// move there before.
    pub(super) fn moves_command<'n>(&self, mut names: impl Iterator<Item = &'n str>) -> bool {
        let Some(ids) = &self.credentials else {
            return false;
        };
        names.any(|name| matches!(name, "UID" | "GID" | "USERNAME")) && {
            // Without other rights there is nothing to change.
            let (users, groups) = (ids.users(), ids.groups());
            users.real == 0 || users.borrowed() || groups.borrowed()
        }
    }

    /// Go on with an external command in a process of its own, which
    /// `leave_moved_command` ends. In the shell the error carries the status.
    pub(super) fn move_command(&mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        self.finish_standby_launches();
        let Some(ids) = self.credentials.clone() else {
            return Ok(());
        };
        if !ids.alone(self.capture_readers) {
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
            Some(status) => Err(Fault {
                code: status,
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

    /// After a fork: the threads stayed in the other process.
    fn own_process(&mut self) {
        self.isolation = Isolation::Own;
        self.capture_readers = 0;
    }

    fn credentials_changed(&mut self) {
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
            // Where the subshell cannot have its own process, the whole shell
            // gives up its rights: less than asked for would leave some.
            self.isolate();
            let ids = self.credentials.clone().expect("checked above");
            let dropped = drop_privileges(&*ids, &mut |message| warnings.push(message));
            self.credentials_changed();
            dropped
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
            if self.isolate() {
                let ids = self.credentials.clone().expect("checked above");
                self.credentials_changed();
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
        if !self.isolate() {
            return Err(failed("user ID", refused(user.uid)));
        }
        self.credentials_changed();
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
#[path = "tests/privileges.rs"]
mod tests;
