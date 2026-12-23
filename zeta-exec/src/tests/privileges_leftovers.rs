//! IDs in the stages of a pipeline, in the environment and after `unset`, on
//! the model of a process.
use super::tests::*;
use super::*;

const NO_PROCESS: &str =
    "PRIVILEGED: can't drop privileges; the subshell has no process of its own";

/// The calls of `process` that change an ID, whether they worked or not.
fn changes(process: &Process) -> Vec<&str> {
    let calls = process.calls.iter().map(String::as_str);
    calls
        .filter(|call| call.starts_with("set") || call.starts_with("initgroups"))
        .collect()
}
fn forks(process: &Process) -> usize {
    process.calls.iter().filter(|call| *call == "fork").count()
}

/// Pipelines with STAGE as one that is a subshell in zsh, and what the last
/// line prints when that stage ends with status 9.
const PIPELINES: &[(&str, &str)] = &[
    ("(STAGE) | :; print $pipestatus", "9 0\n"),
    ("{ STAGE } | :; print $pipestatus", "9 0\n"),
    ("(STAGE) |& :; print $pipestatus", "9 0\n"),
    ("STAGE | :; print $pipestatus", "9 0\n"),
    ("(STAGE) | (STAGE) | :; print $pipestatus", "9 9 0\n"),
    ("repeat 2 { (STAGE) | :; print $pipestatus }", "9 0\n9 0\n"),
    ("f() { (STAGE) | :; print $pipestatus }; f", "9 0\n"),
    ("f() { STAGE }; f | :; print $pipestatus", "9 0\n"),
    ("setopt pipefail; (STAGE) | :; print $?", "9\n"),
    ("eval '(STAGE) | :; print $pipestatus'", "9 0\n"),
    // Here the substitution is the process, and starts the stage itself.
    ("print \"$( (STAGE) | :; print $pipestatus )\"", "\n"),
    ("{ (STAGE) | :; print $pipestatus }", "9 0\n"),
    ("(STAGE) | : && print $pipestatus", "9 0\n"),
    ("! (STAGE) | :; print $pipestatus", "9 0\n"),
    ("f() { x=$1; STAGE }; : | f a; print $?", "9\n"),
];
const ASSIGNMENTS: [&str; 6] = [
    "UID=2",
    "EUID=1",
    "GID=2",
    "EGID=2",
    "USERNAME=two",
    "unsetopt privileged",
];

#[test]
fn a_stage_without_a_process_leaves_the_shells_rights_alone() {
    for (pipeline, _) in PIPELINES {
        // The last stage runs in the shell itself, except as sh does it.
        let sh = pipeline.contains(": | f a");
        for assignment in ASSIGNMENTS {
            let mut process = started((1, 0), (1, 0));
            process.busy = true;
            let pipeline = pipeline.replace("STAGE", assignment);
            let source = if sh {
                format!("emulate sh; {pipeline}")
            } else {
                pipeline
            };
            let (_, _, err, after) = run_as(process.clone(), &source);
            assert_eq!(changes(&after), Vec::<&str>::new(), "{source}");
            assert_eq!(
                (after.users, after.groups, &after.list),
                (process.users, process.groups, &process.list),
                "{source}"
            );
            // `|&` sends the message down the pipe.
            if !source.contains("|&") {
                let said = if assignment.starts_with("unsetopt") {
                    NO_PROCESS
                } else {
                    "failed to change "
                };
                assert!(err.contains(said), "{source}: {err}");
            }
        }
    }
}

#[test]
fn a_refused_stage_keeps_the_option_too() {
    let mut process = started((1, 0), (1, 0));
    process.busy = true;
    let source = "zmodload zsh/parameter
        { unsetopt privileged; print $? $options[privileged] $EUID } | { read x; print -r $x }
        print $options[privileged] $EUID";
    let (_, out, err, _) = run_as(process, source);
    assert_eq!(out, "1 on 0\non 0\n");
    assert_eq!(
        err,
        format!("zsh:unsetopt:2: {NO_PROCESS}\nzsh:unsetopt:2: can't change option: privileged\n")
    );
}

#[test]
fn every_stage_but_the_last_has_a_process_while_the_shell_has_rights() {
    for (pipeline, status) in PIPELINES {
        if pipeline.contains(": | f a") {
            continue;
        }
        for assignment in ASSIGNMENTS.into_iter().chain(["print a"]) {
            let mut process = started((1, 0), (1, 0));
            process.forked = Some(9);
            let source = pipeline.replace("STAGE", assignment);
            let (_, out, err, after) = run_as(process, &source);
            assert_eq!((out.as_str(), err.as_str()), (*status, ""), "{source}");
            assert_eq!(changes(&after), Vec::<&str>::new(), "{source}");
            assert_ne!(forks(&after), 0, "{source}");
        }
    }
}

#[test]
fn the_last_stage_changes_the_shell_or_as_sh_its_own_process() {
    let mut process = started((1, 0), (1, 0));
    process.forked = Some(9);
    let (_, _, err, after) = run_as(process.clone(), ": | unsetopt privileged");
    assert_eq!((err.as_str(), after.users), ("", Ids::all(1)));
    let source = "emulate sh; : | { unsetopt privileged; print a; }; print $? $EUID";
    let (_, out, err, after) = run_as(process.clone(), source);
    assert_eq!((out.as_str(), err.as_str()), ("9 0\n", ""));
    assert_eq!((forks(&after), after.users), (2, process.users));
    let source = "command_not_found_handler() { EUID=1; print a }; no-such-command; print $? $EUID";
    let (_, out, err, after) = run_as(process.clone(), source);
    assert_eq!((out.as_str(), err.as_str()), ("9 0\n", ""));
    assert_eq!((forks(&after), after.users), (1, process.users));
}

/// Such a subshell is a process before a thread starts that the rest of it
/// could not leave.
#[test]
fn a_subshell_moves_before_it_needs_another_thread() {
    let deep = |body: &str| format!("{}{body}{}", "{ ".repeat(60), " }".repeat(60));
    let long = "x".repeat(2000);
    for source in [
        format!("({}); print $?", deep("UID=2; print a")),
        format!("{}; print $?", deep("(UID=2; print a)")),
        format!("{}; print $?", deep("(UID=2; print a) | :")),
        format!("(: <<< a; {{ UID=2; read x }} <<< {long}); print $?"),
        format!("f() {{ UID=2; read x }} <<< {long}; (f); print $?"),
        format!("{{ (UID=2; print a); print $? }} <<< {long}"),
        format!("({{ unsetopt privileged }} <<< {long}); print $?"),
        // The process that starts a stage has to be the one that waits.
        "(: | UID=2); print $?".into(),
        "(: | { print a; UID=2 }); print $?".into(),
    ] {
        let mut process = started((1, 0), (1, 0));
        process.forked = Some(9);
        let source = format!("setopt pipefail; {source}");
        let (_, out, err, after) = run_as(process.clone(), &source);
        assert_eq!((out.as_str(), err.as_str()), ("9\n", ""), "{source}");
        assert_eq!(changes(&after), Vec::<&str>::new(), "{source}");
        assert_eq!(after.users, process.users, "{source}");
    }
    // Without rights there is no reason to.
    let mut process = started((1, 1), (1, 1));
    process.forked = Some(9);
    let source = format!("({}); print $?", deep("print a"));
    let (_, out, _, after) = run_as(process, &source);
    assert_eq!((out.as_str(), forks(&after)), ("a\n0\n", 0));
}

#[test]
fn a_stage_that_gets_no_process_does_not_run() {
    for assignment in ASSIGNMENTS {
        let process = started((1, 0), (1, 0));
        let source = format!("(print a; {assignment}) | :; print $?");
        let (_, out, err, after) = run_as(process.clone(), &source);
        assert_eq!(out, "1\n", "{source}");
        assert!(!err.is_empty(), "{source}");
        assert_eq!(changes(&after), Vec::<&str>::new(), "{source}");
        assert_eq!(after.users, process.users, "{source}");
    }
}

#[test]
fn stages_without_rights_need_no_process() {
    let mut process = started((1, 1), (1, 1));
    process.forked = Some(9);
    let source = "print a | { read x; print $x }; unsetopt privileged | :; print $pipestatus";
    let (_, out, err, after) = run_as(process.clone(), source);
    assert_eq!((out.as_str(), err.as_str()), ("a\n0 0\n", ""));
    assert_eq!(forks(&after), 0);
    // Where a stage assigns an ID it is a process, as other subshells are.
    let (_, out, _, after) = run_as(process.clone(), "(EUID=1) | :; print $pipestatus");
    assert_eq!((out.as_str(), forks(&after)), ("9 0\n", 1));
    // And without one the system decides: nothing can change.
    process.busy = true;
    let source = "f() { EUID=$1; print a }; f 1 | { read x; print $x }; f 0 | :; print $pipestatus";
    let (_, out, err, after) = run_as(process.clone(), source);
    assert_eq!(out, "a\n1 0\n");
    assert_eq!(
        err,
        "f: failed to change effective user ID: operation not permitted\n"
    );
    assert_eq!(after.users, process.users);
    let source = "f() { USERNAME=$1; print $? }; f two | { read x; print $x }";
    let (_, out, err, after) = run_as(process.clone(), source);
    assert_eq!(out, "0\n");
    assert_eq!(
        err,
        "f: failed to change group ID: operation not permitted\n"
    );
    assert_eq!(after.groups, process.groups);
    // A subshell does not leave the stages that it has started.
    process.busy = false;
    let source = "f() { EUID=$1; print a }; setopt pipefail; (: | f 0); print $?";
    let (_, out, err, after) = run_as(process.clone(), source);
    assert_eq!((out.as_str(), forks(&after)), ("1\n", 0));
    assert!(err.starts_with("f: failed to change "), "{err}");
    process.busy = true;
    // The capability is a right like any other.
    process.capable = true;
    let (_, _, err, after) = run_as(process, "f() { EUID=1; print a }; f | :");
    assert!(err.starts_with("f: failed to change "), "{err}");
    assert_eq!(changes(&after), Vec::<&str>::new());
}

/// A session with `ps4` in its environment that starts with these options.
fn started_with(process: &Process, ps4: &str, options: &[(&str, bool)]) -> (Interactive, String) {
    let model = process.clone().model();
    let mut session = Interactive::with_io(
        env::current_dir().unwrap(),
        [(2, Some(Arc::new(crate::tests::tempfile().unwrap())))].into(),
        false,
    )
    .unwrap();
    let sh = &mut session.shell;
    if process.users.real != process.users.effective {
        sh.options.insert_id(opt!("privileged"));
    }
    sh.credentials = Some(model);
    sh.environment.set("PS4", ps4.as_ref());
    let mut startup = StartupOptions::default().session(false, false, false);
    startup.options = options
        .iter()
        .map(|&(name, on)| (name.into(), on))
        .collect();
    startup.apply(sh, &session.fds).unwrap();
    let value = sh.get("PS4").unwrap().scalar();
    (session, String::from_utf8(value).unwrap())
}

#[test]
fn a_privileged_shell_does_not_take_ps4_from_the_environment() {
    let own = "+%N:%i> ";
    let plain = started((1, 1), (1, 1));
    let setuid = started((1, 0), (1, 0));
    let mut stuck = setuid.clone();
    stuck.fails = vec!["setresuid"];
    for (process, options, expected) in [
        (&plain, &[][..], "evil"),
        (&plain, &[("privileged", true)], own),
        (
            &plain,
            &[("privileged", true), ("privileged", false)],
            "evil",
        ),
        (&setuid, &[], own),
        (&setuid, &[("privileged", false)], "evil"),
        // The rights stayed, and so did the option.
        (&stuck, &[("privileged", false)], own),
    ] {
        let (mut session, value) = started_with(process, "evil", options);
        assert_eq!(value, expected, "{options:?}");
        let sh = &mut session.shell;
        // Other programs get what the shell got.
        assert_eq!(sh.environment.get("PS4").unwrap(), "evil");
        assert_eq!(sh.current("PS4").exported, expected == "evil");
        assert_eq!(sh.get("PROMPT4").unwrap().scalar(), expected.as_bytes());
        // Giving the rights up later brings nothing back.
        sh.evaluate(
            b"unsetopt privileged; x=$PS4; PS4=mine",
            "test",
            &session.fds,
        )
        .unwrap();
        assert_eq!(sh.get("x").unwrap().scalar(), expected.as_bytes());
        assert_eq!(sh.get("PROMPT4").unwrap().scalar(), b"mine");
    }
}

#[test]
fn a_privileged_shell_reads_no_startup_file_of_the_user() {
    let dir = tempfile::tempdir().unwrap();
    let etc = dir.path().join("etc");
    std::fs::create_dir(&etc).unwrap();
    for file in ["zshenv", "zprofile", "zshrc", "zlogin", "profile"] {
        std::fs::write(etc.join(file), format!("read+=/{file}\n")).unwrap();
        std::fs::write(dir.path().join(format!(".{file}")), "read+=user\n").unwrap();
    }
    std::fs::write(etc.join("suid_profile"), "read+=/suid_profile\n").unwrap();
    std::fs::write(dir.path().join("envrc"), "read+=env\n").unwrap();
    for (emulation, privileged, expected) in [
        ("zsh", true, "/zshenv/zprofile/zshrc/zlogin"),
        ("sh", true, "/profile/suid_profile"),
        ("ksh", true, "/profile/suid_profile"),
        ("sh", false, "/profileuserenv"),
        ("ksh", false, "/profileuserenv"),
    ] {
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        let source = format!("emulate {emulation}; read=; HOME=.; ZDOTDIR=.; ENV=./envrc");
        sh.evaluate(source.as_bytes(), "test", &session.fds)
            .unwrap();
        for option in [opt!("login"), opt!("interactive")] {
            sh.options.insert_id(option);
        }
        if privileged {
            sh.options.insert_id(opt!("privileged"));
        }
        sh.startup_files(&mut session.fds, &etc).unwrap();
        assert_eq!(
            String::from_utf8(sh.get("read").unwrap().scalar()).unwrap(),
            expected,
            "{emulation}"
        );
    }
}

#[test]
fn an_unset_id_is_empty_until_it_is_assigned() {
    let root = || started((0, 0), (0, 0));
    for (name, number, call) in [
        ("UID", 2, "setuid 2"),
        ("EUID", 2, "seteuid 2"),
        ("GID", 2, "setgid 2"),
        ("EGID", 2, "setegid 2"),
    ] {
        let source = format!(
            "unset {name}; print \"[${name}] $+{name} ${{(t){name}}} ${{{name}-none}} $(( {name} + 1 ))\"
             (print \"[${name}]\"); {name}={number}; print ${name} $+{name} ${{(t){name}}}"
        );
        let (status, out, err, after) = run_as(root(), &source);
        assert_eq!((status, err.as_str()), (0, ""), "{name}");
        assert_eq!(out, "[] 0  none 1\n[]\n2 1 integer-special\n");
        assert_eq!(changes(&after), [call]);
    }
    let source = "unset USERNAME; print \"[$USERNAME] $+USERNAME\"; USERNAME=root
        print $USERNAME; unset USERNAME; USERNAME=two; print $USERNAME $UID";
    let (_, out, err, after) = run_as(root(), source);
    assert_eq!((out.as_str(), err.as_str()), ("[] 0\nroot\ntwo 2\n", ""));
    assert_eq!(after.users, Ids::all(2));
    // The call is made, and it can fail.
    let (status, out, err, _) = run_as(started((1, 1), (1, 1)), "unset EUID; EUID=0; print $EUID");
    assert_eq!((status, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "zsh:1: failed to change effective user ID: operation not permitted\n"
    );
}

#[test]
fn an_unset_id_stays_unset_around_a_local() {
    let source = "zmodload zsh/parameter
        f() { local EUID; print \"[$EUID]\"; EUID=2; print \"[$EUID]\" }
        g() { typeset -i EUID; print \"[$EUID]\" }
        h() { local EUID; unset EUID; print \"[$EUID]\" }
        h; print $EUID; unset EUID; f; print \"[$EUID] $+EUID\"; g; print $+EUID
        print ${(k)parameters[(I)EUID]}; typeset -p EUID; unset -m '*UID'; print $+UID$+EUID";
    let (_, out, err, after) = run_as(started((0, 0), (0, 0)), source);
    assert_eq!(err, "");
    assert_eq!(out, "[]\n0\n[0]\n[2]\n[] 0\n[0]\n0\n\n00\n");
    assert_eq!(after.users, Ids::all(0));
    // A local with another base starts with the process's ID, not with 0.
    let source = "unset GID; f() { local -i 16 GID; print $GID }; f; print $+GID";
    let (_, out, err, _) = run_as(started((1, 1), (1, 1)), source);
    assert_eq!((out.as_str(), err.as_str()), ("16#1\n0\n", ""));
}

#[test]
fn an_exported_id_reaches_the_commands_as_it_is() {
    let model = started((0, 0), (0, 0)).model();
    let mut session =
        Interactive::with_io(env::current_dir().unwrap(), Descriptors::new(), false).unwrap();
    let sh = &mut session.shell;
    sh.credentials = Some(model);
    for (source, expected) in [
        ("export EUID", Some("0")),
        ("EUID=2", Some("2")),
        ("unset EUID", None),
        ("EUID=0", Some("0")),
    ] {
        sh.evaluate(source.as_bytes(), "test", &session.fds)
            .unwrap();
        let value = sh.environment.get("EUID").and_then(|value| value.to_str());
        assert_eq!(value, expected, "{source}");
    }
}

#[test]
fn a_worker_has_the_unset_parameters_of_its_shell() {
    let mut state = shell(&started((0, 0), (0, 0)).model());
    state.isolation = Isolation::Restoring;
    // What the state of a shell says about them.
    let source = "unset EUID; unset USERNAME; print \"$+EUID$+USERNAME [$EUID]\"";
    let (_, out, err) = crate::tests::eval_in(source, state);
    assert_eq!((out.as_str(), err.as_str()), ("00 []\n", ""));
}

#[test]
fn rights_that_are_only_saved_are_dropped_with_a_message() {
    let source = "zmodload zsh/parameter; unsetopt privileged; print $? $options[privileged]
        print $UID/$EUID $GID/$EGID; EUID=0; print lost";
    for (users, groups) in [((1, 1, 0), (1, 1, 1)), ((1, 1, 1), (1, 1, 0))] {
        let mut process = started((1, 1), (1, 1));
        process.users = ids(users.0, users.1, users.2);
        process.groups = ids(groups.0, groups.1, groups.2);
        let (_, out, err, after) = run_as(process, &format!("setopt privileged; {source}"));
        assert_eq!(out, "1 on\n1/1 1/1\n");
        let list = NO_GROUPS.replace("EUID=2", "EUID=1");
        assert_eq!(
            err,
            format!(
                "zsh:unsetopt:1: {list}\nzsh:unsetopt:1: can't change option: privileged\n\
                 zsh:2: failed to change effective user ID: operation not permitted\n"
            )
        );
        assert_eq!((after.users, after.groups), (Ids::all(1), Ids::all(1)));
    }
}

#[test]
fn username_stops_before_it_hands_on_the_groups_of_root() {
    let mut process = started((0, 0), (0, 0));
    process.fails = vec!["initgroups"];
    let source = "USERNAME=two; print $? $USERNAME $UID/$EUID $GID/$EGID";
    let (_, out, err, after) = run_as(process.clone(), source);
    assert_eq!(out, "0 root 0/0 0/0\n");
    assert_eq!(
        err,
        "zsh:1: failed to change supplementary group list: operation not permitted\n"
    );
    assert_eq!(changes(&after), ["initgroups two 2"]);
    assert_eq!((after.users, after.list), (process.users, process.list));
}

#[test]
fn the_function_of_a_local_names_what_could_not_be_put_back() {
    let said = "failed to change user ID: operation not permitted";
    for (source, name) in [
        ("f() { local UID=2 }; f; print lost", "f:1"),
        ("f() { local UID=2 }\n\nf; print lost", "f:3"),
        ("() { local UID=2 }; print lost", "(anon):1"),
        ("f() { local UID=2 }; g() {\nf; print lost }; g", "f:1"),
        ("eval 'f() { local UID=2 }; f'", "f:1"),
    ] {
        let (_, out, err, after) = run_as(started((0, 0), (0, 0)), source);
        assert_eq!((out.as_str(), after.users), ("", Ids::all(2)), "{source}");
        assert_eq!(err, format!("{name}: {said}\n"), "{source}");
    }
}
