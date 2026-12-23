//! The rules for the process's IDs, on a model of a process: no test needs
//! another user's rights, and both systems run them all.
use super::*;
use crate::tests::eval_in;
use std::io::{Read, Seek};

/// User n has group n. The two in USERS are in one more group each.
const USERS: [(&str, u32, u32); 3] = [("root", 0, 4), ("one", 1, 101), ("two", 2, 102)];
const UNKNOWN: u32 = 77;

#[derive(Clone, Debug)]
pub(super) struct Process {
    pub(super) users: Ids,
    pub(super) groups: Ids,
    pub(super) list: Vec<u32>,
    /// The calls that fail, or that succeed and change nothing.
    pub(super) fails: Vec<&'static str>,
    lies: Vec<&'static str>,
    /// CAP_SETUID and CAP_SETGID stay when the effective user is not 0.
    pub(super) capable: bool,
    /// Whether other threads evaluate.
    pub(super) busy: bool,
    /// What `fork` gives the parent, with the child's work left out.
    pub(super) forked: Option<i32>,
    pub(super) calls: Vec<String>,
}
pub(super) struct Model(Mutex<Process>);

pub(super) fn ids(real: u32, effective: u32, saved: u32) -> Ids {
    Ids {
        real,
        effective,
        saved,
    }
}
/// A process as the kernel starts a setuid and setgid program for root.
pub(super) fn started(user: (u32, u32), group: (u32, u32)) -> Process {
    Process {
        users: ids(user.0, user.1, user.1),
        groups: ids(group.0, group.1, group.1),
        list: vec![0, 4],
        fails: vec![],
        lies: vec![],
        capable: false,
        busy: false,
        forked: None,
        calls: vec![],
    }
}
impl Process {
    pub(super) fn model(self) -> Arc<Model> {
        Arc::new(Model(Mutex::new(self)))
    }
    fn above(&self) -> bool {
        self.users.effective == 0 || self.capable
    }
    /// Whether any right of another user or group is left.
    fn rights_left(&self) -> bool {
        self.users.borrowed()
            || self.groups.borrowed()
            || self.users.real != 0 && self.list.contains(&0)
    }
}
impl Model {
    fn now(&self) -> Process {
        self.0.lock().unwrap().clone()
    }
    fn call(
        &self,
        name: &'static str,
        text: String,
        change: impl FnOnce(&mut Process) -> bool,
    ) -> io::Result<()> {
        let mut process = self.0.lock().unwrap();
        process.calls.push(format!("{name} {text}"));
        if process.lies.contains(&name) {
            return Ok(());
        }
        if process.fails.contains(&name) || !change(&mut process) {
            return Err(refused(0));
        }
        Ok(())
    }
}
fn set_all(ids: &mut Ids, to: Ids, above: bool) -> bool {
    let own = [ids.real, ids.effective, ids.saved];
    let allowed = above
        || [to.real, to.effective, to.saved]
            .iter()
            .all(|id| own.contains(id));
    if allowed {
        *ids = to;
    }
    allowed
}
fn set_one(ids: &mut Ids, to: u32, above: bool) -> bool {
    if above {
        *ids = Ids::all(to);
        return true;
    }
    set_effective(ids, to, false)
}
fn set_effective(ids: &mut Ids, to: u32, above: bool) -> bool {
    let allowed = above || to == ids.real || to == ids.saved;
    if allowed {
        ids.effective = to;
    }
    allowed
}
impl Credentials for Model {
    fn users(&self) -> Ids {
        self.now().users
    }
    fn groups(&self) -> Ids {
        self.now().groups
    }
    fn set_users(&self, to: Ids) -> io::Result<()> {
        self.call("setresuid", format!("{to:?}"), |p| {
            let above = p.above();
            set_all(&mut p.users, to, above)
        })
    }
    fn set_groups(&self, to: Ids) -> io::Result<()> {
        self.call("setresgid", format!("{to:?}"), |p| {
            let above = p.above();
            set_all(&mut p.groups, to, above)
        })
    }
    fn setuid(&self, uid: u32) -> io::Result<()> {
        self.call("setuid", uid.to_string(), |p| {
            let above = p.above();
            set_one(&mut p.users, uid, above)
        })
    }
    fn seteuid(&self, uid: u32) -> io::Result<()> {
        self.call("seteuid", uid.to_string(), |p| {
            let above = p.above();
            set_effective(&mut p.users, uid, above)
        })
    }
    fn setgid(&self, gid: u32) -> io::Result<()> {
        self.call("setgid", gid.to_string(), |p| {
            let above = p.above();
            set_one(&mut p.groups, gid, above)
        })
    }
    fn setegid(&self, gid: u32) -> io::Result<()> {
        self.call("setegid", gid.to_string(), |p| {
            let above = p.above();
            set_effective(&mut p.groups, gid, above)
        })
    }
    fn initgroups(&self, user: &[u8], gid: u32) -> io::Result<()> {
        let name = String::from_utf8_lossy(user).into_owned();
        self.call("initgroups", format!("{name} {gid}"), |p| {
            let member = USERS.iter().find(|(user, ..)| *user == name);
            if p.above() {
                p.list = [gid].into_iter().chain(member.map(|m| m.2)).collect();
            }
            p.above()
        })
    }
    fn user(&self, uid: u32) -> io::Result<Option<User>> {
        self.call("getpwuid", uid.to_string(), |_| true)?;
        Ok(USERS
            .iter()
            .find(|(_, id, _)| *id == uid)
            .map(|(name, ..)| User {
                name: name.as_bytes().to_vec(),
                uid,
                gid: uid,
            }))
    }
    fn user_named(&self, name: &[u8]) -> io::Result<Option<User>> {
        let user = USERS.iter().find(|(user, ..)| user.as_bytes() == name);
        user.map_or(Ok(None), |(_, uid, _)| self.user(*uid))
    }
    fn alone(&self, _: usize) -> bool {
        !self.now().busy
    }
    fn capable(&self) -> bool {
        self.now().capable
    }
    fn fork(&self) -> io::Result<Option<u32>> {
        let status = self.now().forked.ok_or_else(|| refused(0))?;
        self.0.lock().unwrap().calls.push("fork".into());
        Ok(Some(status as u32))
    }
    fn wait(&self, child: u32) -> io::Result<(i32, Option<timing::ProcessUsage>)> {
        Ok((child as i32, None))
    }
}

/// Drop the rights of `process`: whether that worked, what was said, and the
/// process afterwards.
fn drop_of(process: Process) -> (bool, Vec<String>, Process) {
    let model = process.model();
    let mut said = Vec::new();
    let dropped = drop_privileges(&*model, &mut |message| said.push(message));
    (dropped, said, model.now())
}

/// A shell that has the process to itself.
pub(super) fn shell(model: &Arc<Model>) -> Runtime {
    let mut state = new_runtime("zsh", env::current_dir().unwrap(), &[]);
    let (users, groups) = (model.users(), model.groups());
    if users.real != users.effective || groups.real != groups.effective {
        state.options.insert_id(opt!("privileged"));
    }
    state.credentials = Some(model.clone());
    state.username = Username::new(users.real);
    state
}
pub(super) fn run_as(process: Process, source: &str) -> (i32, String, String, Process) {
    let model = process.model();
    let (status, out, err) = eval_in(source, shell(&model));
    (status.last, out, err, model.now())
}

pub(super) const NO_GROUPS: &str = "PRIVILEGED: supplementary group list not changed \
                         due to lack of permissions: EUID=2";

#[test]
fn the_function_directories_are_searched_for_before_the_ids_change() {
    for (script, searches) in [
        ("print $UID $EUID", false),
        ("EUID=1", true),
        ("UID=1", true),
        ("unsetopt privileged", true),
    ] {
        let model = started((1, 0), (1, 0)).model();
        let mut state = shell(&model);
        let preset = Arc::new(fpath::Preset::of_shell("".as_ref(), "".as_ref()));
        state.variables.preset_fpath(preset.clone());
        state.automatic_fpath = fpath::Automatic::Preset(preset.clone());
        eval_in(script, state);
        assert_eq!(preset.searched(), searches, "{script}");
    }
}

#[test]
fn root_rights_are_dropped_for_good() {
    let (dropped, said, after) = drop_of(started((1, 0), (1, 0)));
    assert!(dropped, "{said:?}");
    assert!(said.is_empty(), "{said:?}");
    assert_eq!((after.users, after.groups), (Ids::all(1), Ids::all(1)));
    assert_eq!(after.list, [1, 101]);
    // The group before the list, and the user last.
    let order: Vec<_> = after
        .calls
        .iter()
        .filter_map(|call| call.split(' ').next())
        .take(4)
        .collect();
    assert_eq!(order, ["setresgid", "getpwuid", "initgroups", "setresuid"]);
}

#[test]
fn rights_of_another_user_leave_the_group_list_and_say_so() {
    let (dropped, said, after) = drop_of(started((1, 2), (1, 1)));
    assert!(!dropped);
    assert_eq!(said, [NO_GROUPS]);
    assert_eq!(after.users, Ids::all(1));
    // The real user 0 may have any list.
    let (dropped, said, after) = drop_of(started((0, 2), (0, 0)));
    assert!(dropped, "{said:?}");
    assert_eq!((said.len(), after.users), (0, Ids::all(0)));
    // Without borrowed rights there is nothing to say.
    let (dropped, said, _) = drop_of(started((1, 1), (1, 1)));
    assert!(dropped && said.is_empty(), "{said:?}");
}

#[test]
fn a_user_id_that_is_only_saved_is_dropped_too() {
    for (users, groups) in [
        (ids(1, 1, 0), Ids::all(1)),
        (Ids::all(1), ids(1, 1, 0)),
        (ids(1, 1, 2), Ids::all(1)),
    ] {
        let (dropped, said, after) = drop_of(Process {
            users,
            groups,
            ..started((1, 1), (1, 1))
        });
        assert_eq!((after.users, after.groups), (Ids::all(1), Ids::all(1)));
        assert!(!dropped, "the groups may be root's");
        assert_eq!(said, [NO_GROUPS.replace("EUID=2", "EUID=1")]);
    }
}

#[test]
fn an_unknown_user_keeps_no_rights_but_the_groups() {
    let (dropped, said, after) = drop_of(started((UNKNOWN, 0), (1, 0)));
    assert!(!dropped);
    assert_eq!(
        said,
        ["can't drop privileges; failed to get user information for uid 77: success"]
    );
    assert_eq!(after.users, Ids::all(UNKNOWN));
    assert_eq!(after.groups, Ids::all(1));
}

#[test]
fn every_failing_call_is_reported() {
    let calls = [
        (
            "setresgid",
            "PRIVILEGED: can't drop privileges; failed to change group ID: ",
        ),
        (
            "getpwuid",
            "can't drop privileges; failed to get user information for uid 1: ",
        ),
        (
            "initgroups",
            "can't drop privileges; failed to set supplementary group list: ",
        ),
        (
            "setresuid",
            "PRIVILEGED: can't drop privileges; failed to change user ID: ",
        ),
    ];
    for (call, message) in calls {
        let mut process = started((1, 0), (1, 0));
        process.fails = vec![call];
        let (dropped, said, _) = drop_of(process);
        assert!(!dropped, "{call}");
        assert_eq!(said, [format!("{message}operation not permitted")]);
    }
}

#[test]
fn success_never_leaves_rights_behind() {
    let calls = [
        "setresgid",
        "getpwuid",
        "initgroups",
        "setresuid",
        "setuid",
        "seteuid",
        "setgid",
        "setegid",
    ];
    let mut good = 0;
    for users in [
        ids(1, 0, 0),
        ids(1, 2, 2),
        ids(1, 1, 0),
        ids(1, 0, 1),
        ids(1, 2, 0),
    ] {
        for groups in [ids(1, 0, 0), ids(1, 2, 2), ids(1, 1, 0), Ids::all(1)] {
            for capable in [false, true] {
                for (kind, call) in [("none", "")]
                    .into_iter()
                    .chain(calls.map(|call| ("fails", call)))
                    .chain(["setresgid", "setresuid"].map(|call| ("lies", call)))
                {
                    let process = Process {
                        users,
                        groups,
                        capable,
                        fails: if kind == "fails" { vec![call] } else { vec![] },
                        lies: if kind == "lies" { vec![call] } else { vec![] },
                        ..started((1, 0), (1, 0))
                    };
                    let (dropped, said, after) = drop_of(process.clone());
                    assert_eq!(dropped, said.is_empty(), "{process:?}");
                    assert!(!dropped || !after.rights_left(), "{process:?}\n{after:?}");
                    good += usize::from(dropped);
                }
            }
        }
    }
    assert!(good > 0);
}

#[test]
fn a_system_that_gives_the_rights_back_is_reported() {
    for (process, which) in [
        (started((1, 0), (1, 1)), "euid"),
        (started((1, 0), (1, 0)), "egid"),
    ] {
        let (dropped, said, after) = drop_of(Process {
            capable: true,
            ..process
        });
        assert!(!dropped);
        assert_eq!(
            said,
            [format!(
                "PRIVILEGED: can't drop privileges; was able to restore the {which}"
            )]
        );
        assert_eq!((after.users, after.groups), (Ids::all(1), Ids::all(1)));
    }
}

#[test]
fn a_system_that_only_says_yes_is_reported() {
    for (call, what) in [("setresgid", "group"), ("setresuid", "user")] {
        let (dropped, said, _) = drop_of(Process {
            lies: vec![call],
            ..started((1, 0), (1, 0))
        });
        assert!(!dropped);
        assert_eq!(
            said,
            [format!(
                "PRIVILEGED: can't drop privileges; the {what} ID did not change"
            )]
        );
    }
}

#[test]
fn the_ids_cannot_come_back() {
    for (assignment, what) in [
        ("UID=2", "user ID"),
        ("EUID=2", "effective user ID"),
        ("(( EUID = 2 ))", "effective user ID"),
        ("read EUID <<< 2", "effective user ID"),
        ("typeset EUID=2", "effective user ID"),
    ] {
        let (status, out, err, after) = run_as(
            started((1, 2), (1, 1)),
            &format!("unsetopt privileged; {assignment}"),
        );
        assert_ne!(status, 0, "{assignment}");
        assert_eq!(out, "");
        assert_eq!(
            err,
            format!(
                "zsh:unsetopt:1: {NO_GROUPS}\nzsh:unsetopt:1: can't change option: privileged\n\
                 zsh:1: failed to change {what}: operation not permitted\n"
            )
        );
        assert!(!after.users.borrowed());
    }
    for (assignment, what) in [("GID=0", "group ID"), ("EGID=0", "effective group ID")] {
        let (status, _, err, after) = run_as(
            started((1, 0), (1, 0)),
            &format!("unsetopt privileged; {assignment}; print lost"),
        );
        assert_eq!(status, 1);
        assert_eq!(
            err,
            format!("zsh:1: failed to change {what}: operation not permitted\n")
        );
        assert!(!after.rights_left());
    }
}

#[test]
fn every_way_to_unset_the_option_drops_the_rights() {
    for source in [
        "unsetopt privileged",
        "unsetopt -p",
        "unsetopt -o privileged",
        "unsetopt -m 'privil*'",
        "setopt no_privileged",
        "setopt NOPRIVILEGED",
        "setopt +p",
        "setopt +o privileged",
        "set +p",
        "set +o privileged",
        "set -o noprivileged",
        "emulate zsh +p",
        "emulate zsh -o noprivileged",
        "emulate sh +o privileged -c 'print $UID/$EUID'",
        "f() { emulate -L zsh +p }; f",
        "f() { setopt localoptions; unsetopt privileged }; f",
        "zmodload zsh/parameter; options[privileged]=off",
        "zmodload zsh/parameter; options=(privileged off)",
    ] {
        let (_, _, err, after) = run_as(started((1, 0), (1, 0)), source);
        assert_eq!(err, "", "{source}");
        assert!(!after.rights_left(), "{source}: {after:?}");
        assert_eq!(after.users, Ids::all(1), "{source}");
    }
}

#[test]
fn a_failed_drop_leaves_the_option_on() {
    for (source, name, option) in [
        ("unsetopt privileged", "unsetopt:1", "privileged"),
        ("setopt no_privileged", "setopt:1", "no_privileged"),
        ("setopt +p", "setopt:1", "-p"),
        ("emulate zsh +p", "emulate:1", "-p"),
        ("emulate zsh -o noprivileged", "emulate:1", "noprivileged"),
        ("options[privileged]=off", "1", "privileged"),
    ] {
        let (_, out, err, after) = run_as(
            started((1, 2), (1, 1)),
            &format!("zmodload zsh/parameter; {source}; print $options[privileged] $UID/$EUID"),
        );
        assert_eq!(out, "on 1/1\n", "{source}");
        assert_eq!(
            err,
            format!("zsh:unsetopt:1: {NO_GROUPS}\nzsh:{name}: can't change option: {option}\n")
        );
        assert!(!after.users.borrowed());
    }
    let (status, _, err, _) = run_as(started((1, 2), (1, 1)), "set +p; print lost");
    assert_eq!(status, 1);
    assert!(
        err.ends_with("zsh:set:1: can't change option: -p\n"),
        "{err}"
    );
}

#[test]
fn an_option_on_the_command_line_drops_the_rights_or_stays_on() {
    for (process, privileged, said) in [
        (started((1, 0), (1, 0)), false, String::new()),
        (
            started((1, 2), (1, 1)),
            true,
            format!("zsh:unsetopt: {NO_GROUPS}\n"),
        ),
    ] {
        let model = process.model();
        let mut session = Interactive::with_io(
            env::current_dir().unwrap(),
            [(2, Some(Arc::new(crate::tests::tempfile().unwrap())))].into(),
            false,
        )
        .unwrap();
        session.shell.credentials = Some(model.clone());
        session.shell.options.insert_id(opt!("privileged"));
        session.shell.options.remove_id(opt!("shinstdin"));
        let mut startup = StartupOptions::default().session(false, false, false);
        startup.options = vec![("noprivileged".into(), true)];
        startup.apply(&mut session.shell, &session.fds).unwrap();
        assert_eq!(
            session.shell.options.contains_id(opt!("privileged")),
            privileged
        );
        assert_eq!(model.users(), Ids::all(1));
        let mut err = String::new();
        let mut file = platform::file(&session.fds, 2).unwrap();
        file.rewind().unwrap();
        file.read_to_string(&mut err).unwrap();
        assert_eq!(err, said);
    }
}

#[test]
fn assignments_make_the_call_of_their_name() {
    for (source, users, groups) in [
        // The real ID again: with root's rights this sets all three.
        ("UID=1", Ids::all(1), ids(1, 0, 0)),
        ("UID=2", Ids::all(2), ids(1, 0, 0)),
        ("EUID=1", ids(1, 1, 0), ids(1, 0, 0)),
        ("EUID+=2", ids(1, 2, 0), ids(1, 0, 0)),
        ("GID=1", ids(1, 0, 0), Ids::all(1)),
        ("EGID=1", ids(1, 0, 0), ids(1, 1, 0)),
        ("EUID=4294967298", ids(1, 2, 0), ids(1, 0, 0)),
    ] {
        let (status, _, err, after) = run_as(started((1, 0), (1, 0)), source);
        assert_eq!((status, err.as_str()), (0, ""), "{source}");
        assert_eq!((after.users, after.groups), (users, groups), "{source}");
    }
}

#[test]
fn a_change_of_the_ids_ends_the_idle_workers() {
    for source in ["EUID=1", "USERNAME=one", "unsetopt privileged"] {
        let model = started((0, 0), (0, 0)).model();
        let mut session =
            Interactive::with_io(env::current_dir().unwrap(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        sh.worker = Some("simulated".into());
        sh.owns_process = true;
        sh.environment.worker_probe = Some(Arc::new(|_, _, _, _, _| {
            Err(io::Error::other("simulated launch"))
        }));
        sh.credentials = Some(model.clone());
        sh.username = Username::new(0);
        sh.prepare_substitution(&session.fds);
        assert_eq!(sh.standby.len(), 1);
        sh.evaluate(source.as_bytes(), "test", &session.fds)
            .unwrap();
        assert!(sh.standby.is_empty(), "{source}");
    }
}

#[test]
fn username_becomes_the_user_with_that_users_groups() {
    let root = || started((0, 0), (0, 0));
    let (_, out, err, after) = run_as(root(), "USERNAME=two; print $USERNAME $UID $EGID");
    assert_eq!((out.as_str(), err.as_str()), ("two 2 2\n", ""));
    assert_eq!((after.users, after.groups), (Ids::all(2), Ids::all(2)));
    assert_eq!(after.list, [2, 102]);
    // Nobody of that name, or the same user: nothing happens.
    let (_, out, err, after) = run_as(root(), "USERNAME=none; USERNAME=root; print $USERNAME");
    assert_eq!((out.as_str(), err.as_str()), ("root\n", ""));
    assert_eq!(after.list, root().list);
    for (call, what) in [
        ("setgid", "group ID"),
        ("setuid", "user ID"),
        ("initgroups", "supplementary group list"),
    ] {
        let mut process = root();
        process.fails = vec![call];
        let (_, out, err, _) = run_as(process, "USERNAME=two; print $? $USERNAME");
        assert_eq!(out, "0 root\n", "{call}");
        assert_eq!(
            err,
            format!("zsh:1: failed to change {what}: operation not permitted\n")
        );
    }
    let (_, out, err, after) = run_as(started((1, 1), (1, 1)), "USERNAME=root; print $USERNAME");
    assert_eq!(out, "one\n");
    assert_eq!(
        err,
        "zsh:1: failed to change group ID: operation not permitted\n"
    );
    assert_eq!(after.users, Ids::all(1));
}

#[test]
fn a_local_or_a_builtin_gives_the_ids_back() {
    let (_, out, err, after) = run_as(
        started((0, 0), (0, 0)),
        "f() { local EGID=2 EUID=2; print $EUID/$EGID }; f; print $EUID/$EGID
         EGID=1 EUID=1 print builtin; print $EUID/$EGID
         f() { local -h EUID=5; EUID=7; print $EUID }; f; print $EUID",
    );
    assert_eq!(err, "");
    assert_eq!(out, "2/2\n0/0\nbuiltin\n0/0\n7\n0\n");
    assert!(!after.rights_left());
    // The user ID is gone for good, and that is no secret.
    for source in [
        "f() { local UID=2 }; f; print lost",
        "f() { local USERNAME=two }; f",
    ] {
        let (_, out, err, after) = run_as(started((0, 0), (0, 0)), source);
        assert_eq!(out, "");
        assert!(err.contains("failed to change "), "{err}");
        assert_eq!(after.users, Ids::all(2));
    }
}

#[test]
fn a_subshell_goes_on_in_its_own_process() {
    let mut process = started((0, 0), (0, 0));
    process.forked = Some(9);
    // The parent runs nothing of what follows the assignment.
    for source in [
        "(print a; UID=2; print b)",
        "(trap 'print c' EXIT; print a; UID=2; print b)",
        "({ print a; UID=2 } always { print c })",
        "(f() { trap 'print c' EXIT; print a; USERNAME=two; print b }; f)",
        "(print a; unsetopt privileged; print b)",
        "print $(UID=2; print b)a; (exit 9)",
    ] {
        let (_, out, err, after) = run_as(process.clone(), &format!("{source}; print $?"));
        assert_eq!((out.as_str(), err.as_str()), ("a\n9\n", ""), "{source}");
        assert_eq!(after.users, Ids::all(0), "{source}");
    }
    // Where it cannot, nobody else's IDs change.
    process.busy = true;
    let (_, out, err, after) = run_as(process, "(UID=2; print b); print $?");
    assert_eq!(out, "1\n");
    assert_eq!(
        err,
        "zsh:1: failed to change user ID: operation not permitted\n"
    );
    assert_eq!(after.users, Ids::all(0));
}

#[test]
fn an_external_command_takes_its_ids_along() {
    let mut process = started((0, 0), (0, 0));
    process.forked = Some(9);
    let (_, out, err, after) = run_as(process.clone(), "UID=2 GID=2 no-such-command; print $?");
    assert_eq!((out.as_str(), err.as_str()), ("9\n", ""));
    assert_eq!((after.users, after.groups), (Ids::all(0), Ids::all(0)));
    // A user without other rights has nothing to take along.
    process.users = Ids::all(1);
    process.groups = Ids::all(1);
    let (_, out, err, _) = run_as(process, "UID=2 no-such-command; print $?");
    assert_eq!(out, "1\n");
    assert_eq!(
        err,
        "zsh:1: failed to change user ID: operation not permitted\n"
    );
}

#[test]
fn a_process_of_a_setuid_executable_takes_the_shells_ids() {
    let model = started((1, 0), (1, 0)).model();
    adopt(&*model, Ids::all(1), Ids::all(1)).unwrap();
    assert_eq!((model.users(), model.groups()), (Ids::all(1), Ids::all(1)));
    // As it is, nothing has to be called.
    let calls = model.now().calls.len();
    adopt(&*model, Ids::all(1), Ids::all(1)).unwrap();
    assert_eq!(model.now().calls.len(), calls);
    assert!(adopt(&*model, Ids::all(0), Ids::all(1)).is_err());
    for call in ["setresuid", "setresgid"] {
        for lies in [false, true] {
            let mut process = started((1, 0), (1, 0));
            if lies {
                process.lies = vec![call];
            } else {
                process.fails = vec![call];
            }
            assert!(adopt(&*process.model(), Ids::all(1), Ids::all(1)).is_err());
        }
    }
}

#[test]
fn a_worker_changes_no_id_while_it_reads_the_shells_state() {
    // Root as another effective user: to drop these rights is to be root.
    let model = started((0, 2), (0, 2)).model();
    let mut state = shell(&model);
    state.isolation = Isolation::Restoring;
    let source = "emulate zsh +o privileged -c 'f() { print $EUID }'
        typeset -r EUID=0; EGID=0; USERNAME=root; f";
    let (_, out, err) = eval_in(source, state);
    assert_eq!((out.as_str(), err.as_str()), ("2\n", ""));
    // Reading a user's name is all that happened.
    let mut calls = model.now().calls;
    calls.retain(|call| !call.starts_with("getpwuid"));
    assert_eq!(calls, Vec::<String>::new());
}

#[test]
fn a_shell_inside_another_program_leaves_its_ids_alone() {
    let dir = env::current_dir().unwrap();
    let id = platform::identity("UID").wrapping_add(1);
    let source = format!("UID=$UID; print $?; UID={id}; print lost");
    let (status, out, err) = eval_in(&source, new_runtime("zsh", dir, &[]));
    assert_eq!((status.last, out.as_str()), (1, "0\n"));
    assert_eq!(
        err,
        "zsh:1: failed to change user ID: operation not permitted\n"
    );
}
