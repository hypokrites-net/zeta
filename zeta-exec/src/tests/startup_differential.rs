use super::*;
use crate::tests::tempfile;
use std::{
    ffi::OsString,
    fs,
    io::{Read, Seek},
};
use tempfile::tempdir;

// Recorded with the 5.9.999 fork in a fresh directory, TERM=dumb, LC_ALL=C,
// HOME=ZDOTDIR=home, ENV=envrc, and ZLE off for stdin.
const BODY: &str = "echo body:$?; if [[ -o globalrcs ]]; then echo global; fi; exit 7";
const IDENTITY: &str = "echo id:\"$0\":\"$*\":\"${ZSH_SCRIPT-unset}\"; if [[ -o shinstdin ]]; then echo stdin; fi; emulate";
const FILES: &[&str] = &[".zshenv", ".zprofile", ".zshrc", ".zlogin", ".zlogout"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Command,
    Script,
    Stdin,
    ExplicitStdin,
}
use Kind::*;

type FileEdits<'a> = &'a [(&'a str, &'a str)];
type Outcome = (i32, &'static str, &'static str);
struct Case<'a> {
    argv0: &'a str,
    flags: &'a [&'a str],
    kind: Kind,
    body: &'a str,
    args: &'a [&'a str],
    edits: FileEdits<'a>,
}

impl Default for Case<'_> {
    fn default() -> Self {
        Self {
            argv0: "zsh",
            flags: &["-li"],
            kind: Command,
            body: BODY,
            args: &[],
            edits: &[],
        }
    }
}

/// `/etc` names a folder of the current drive or share on Windows, which any
/// user may have made. Nothing in it runs, at the start or at the end.
#[cfg(windows)]
#[test]
fn no_file_of_the_current_drive_is_a_system_startup_file() {
    let dir = tempdir().unwrap();
    let etc = dir.path().join("etc");
    fs::create_dir(&etc).unwrap();
    for file in [
        "zshenv", "zprofile", "zshrc", "zlogin", "zlogout", "profile",
    ] {
        fs::write(etc.join(file), "print planted\n").unwrap();
    }
    let (_drive, root) = platform::TestDrive::new("etc", dir.path());
    let system = platform::system_files();
    assert!(system.as_os_str().is_empty() || system.is_absolute());
    let run = |etc: &Path| {
        let output = Arc::new(tempfile().unwrap());
        let mut fds = Descriptors::new();
        fds.insert(1, Some(output.clone()));
        let mut session = Interactive::with_io(root.clone(), fds, false).unwrap();
        // Not the startup files of whoever runs the test.
        session
            .submit_with(b"HOME=. ZDOTDIR=.", true, |_| Ok(()))
            .unwrap();
        session.shell.options.insert_id(opt!("login"));
        session.source_input_startup(etc, true).unwrap();
        session.close_at(etc).unwrap();
        let mut output = &*output;
        output.rewind().unwrap();
        let mut text = String::new();
        output.read_to_string(&mut text).unwrap();
        text
    };
    assert!(root.join(Path::new("/etc").join("zshenv")).is_file());
    assert_eq!(run(Path::new("/etc")), "");
    assert_eq!(run(&etc), "planted\n".repeat(5));
}

/// Leave `plain` as it is, but older than its compiled form, which has `code`.
fn compile_beside(root: &std::path::Path, plain: &str, code: &str) {
    let path = root.join(plain);
    let before = fs::read(&path).unwrap();
    fs::write(&path, code).unwrap();
    let (status, _, err) = crate::tests::eval_at(&format!("zcompile {plain}"), root);
    assert_eq!((status.last, err.as_str()), (0, ""));
    fs::write(&path, before).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH).unwrap();
}

fn check(case: Case<'_>, expected: Outcome) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let etc = root.join("etc");
    fs::create_dir(&etc).unwrap();
    for directory in ["home", "next"] {
        fs::create_dir(root.join(directory)).unwrap();
        for file in FILES {
            let path = format!("{directory}/{file}");
            fs::write(root.join(&path), format!("echo {path}\n")).unwrap();
        }
    }
    fs::write(root.join("home/.profile"), "echo home/.profile\n").unwrap();
    fs::write(root.join("envrc"), "echo envrc\n").unwrap();
    for (file, code) in case.edits {
        if let Some(plain) = file.strip_suffix(".zwc").filter(|_| !file.starts_with('=')) {
            compile_beside(root, plain, code);
        } else if let Some(file) = file.strip_prefix('-') {
            fs::remove_file(root.join(file)).unwrap();
        } else {
            let file = file.strip_prefix('=').unwrap_or(file);
            fs::write(root.join(file), code).unwrap();
        }
    }

    let (emulation, login) = crate::compat::invocation_name(case.argv0.as_ref());
    let mut invocation = crate::compat::InvocationFlags::new(login);
    let mut flags = case.flags.iter();
    while let Some(&flag) = flags.next() {
        match flag {
            "-o" | "+o" => {
                let option = flags.next().unwrap().to_ascii_lowercase().replace('_', "");
                assert!(invocation.set_named(&option, flag == "-o"));
            }
            short => {
                for letter in short[1..].chars().filter(|&letter| letter != 'c') {
                    assert!(invocation.set_short(letter, short.starts_with('-')));
                }
            }
        }
    }
    if case.kind == ExplicitStdin {
        invocation.set_short('s', true);
    }
    let interactive = invocation.interactive.unwrap_or(false);
    let startup = invocation.session(
        StartupOptions {
            emulation,
            ..Default::default()
        },
        case.argv0.as_ref(),
    );

    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut session = Interactive::with_io(root.into(), fds.clone(), false).unwrap();
    let (name, args, input) = match case.kind {
        Command if invocation.stdin || case.args.is_empty() => {
            (case.argv0, case.args, CliInput::CommandWithProcessName)
        }
        Command => (case.args[0], &case.args[1..], CliInput::Command),
        Script => ("body.zsh", case.args, CliInput::Script),
        Stdin | ExplicitStdin => ("zsh", case.args, CliInput::Stdin),
    };
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    let mut environment = platform::Environment::default();
    for (key, value) in [
        ("HOME", "home"),
        ("ZDOTDIR", "home"),
        ("ENV", "envrc"),
        ("ZETA_NO_CACHE", "1"),
    ] {
        environment.set(key, value.as_ref());
    }
    session.shell.state = ShellState::Owned(Box::new(runtime_from_environment(
        name,
        root.into(),
        &args,
        environment,
    )));
    let status = if matches!(case.kind, Stdin | ExplicitStdin) {
        session.prepare_input(startup, interactive, &args).unwrap();
        session.source_input_startup(&etc, interactive).unwrap();
        if interactive {
            for line in case.body.lines() {
                if session.exited() {
                    break;
                }
                session
                    .submit_with(line.as_bytes(), true, |_| Ok(()))
                    .unwrap();
            }
        } else {
            let mut stdin = platform::file(&fds, 0).unwrap();
            writeln!(stdin, "{}", case.body).unwrap();
            stdin.rewind().unwrap();
            session.read_script_input().unwrap();
        }
        session.close_at(&etc).unwrap()
    } else {
        let source = zeta_parse::decode_source(case.body.as_bytes());
        let stdin = startup.command_stdin;
        let mut fds = session.fds;
        let mut shell = session.shell;
        startup
            .apply_input(&mut shell, &fds, interactive, stdin, false)
            .unwrap();
        let parameter = match input {
            CliInput::Command | CliInput::CommandWithProcessName => {
                ("ZSH_EXECUTION_STRING", case.body.as_bytes().to_vec())
            }
            CliInput::Script => ("ZSH_SCRIPT", name.as_bytes().to_vec()),
            CliInput::Stdin => unreachable!(),
        };
        SessionOptions::set_input_parameter(&mut shell, &fds, Some(parameter)).unwrap();
        shell.startup_files(&mut fds, &etc).unwrap();
        if shell.jump == Some(Jump::EndInput) {
            shell.jump = Some(Jump::ExpansionExit);
        }
        if matches!(input, CliInput::Command | CliInput::CommandWithProcessName) {
            shell.eval_context = vec!["cmdarg".into()];
        }
        let state = &mut shell.state;
        if input == CliInput::Script {
            let mut text = ScriptText::new(case.body.as_bytes().to_vec());
            SessionOptions::finish_file(&mut text, name, state, fds, &etc).unwrap()
        } else {
            SessionOptions::finish_command(&source, name, interactive, state, fds, &etc).unwrap()
        }
    };
    let capture = |fd| {
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        let mut output = String::new();
        file.read_to_string(&mut output).unwrap();
        output
    };
    let (stdout, stderr) = (capture(1), capture(2));
    assert_eq!(
        (status, stdout.as_str(), stderr.as_str()),
        expected,
        "argv0={:?}, flags={:?}, input={:?}, args={:?}, body={:?}, files={:?}",
        case.argv0,
        case.flags,
        case.kind,
        case.args,
        case.body,
        case.edits,
    );
}

#[test]
fn startup_flags_across_input_modes() {
    #[rustfmt::skip]
    let rows: &[(&[&str], Outcome)] = &[
        (&[], (7, "home/.zshenv\nbody:0\nglobal\n", "")),
        (&["-l"], (7, "home/.zshenv\nhome/.zprofile\nhome/.zlogin\nbody:0\nglobal\n", "")),
        (&["-i"], (7, "home/.zshenv\nhome/.zshrc\nbody:0\nglobal\n", "")),
        (&["-li"], (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&["-f"], (7, "body:0\nglobal\n", "")),
        (&["-lif"], (7, "body:0\nglobal\n", "")),
        (&["-d"], (7, "home/.zshenv\nbody:0\n", "")),
        (&["-lid"], (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nhome/.zlogout\n", "")),
        (&["-o", "LOGIN", "-o", "INTERACTIVE"], (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&["-li", "+o", "INTERACTIVE"], (7, "home/.zshenv\nhome/.zprofile\nhome/.zlogin\nbody:0\nglobal\n", "")),
        (&["-lif", "-o", "RCS"], (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&["-lid", "-o", "GLOBAL_RCS"], (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
    ];
    for kind in [Command, Script, Stdin, ExplicitStdin] {
        for &(flags, expected) in rows {
            check(
                Case {
                    flags,
                    kind,
                    ..Case::default()
                },
                expected,
            );
        }
    }
}

#[test]
fn startup_file_control_flow_and_options() {
    #[rustfmt::skip]
    let rows: &[(FileEdits<'_>, Outcome)] = &[
        (&[("home/.zshenv", "return 13; echo unreachable\n")],
         (7, "home/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zshenv", "exit 12; echo unreachable\n")],
         (12, "home/.zlogout\n", "")),
        (&[("home/.zshenv", "false\n")],
         (7, "home/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zshenv", "echo started\n)\n")],
         (7, "started\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "home/.zshenv:2: parse error near `)'\n")),
        (&[("home/.zshenv", "setopt Zeta_missing_option; echo continued\n")],
         (7, "continued\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "home/.zshenv:setopt:1: no such option: Zeta_missing_option\n")),
        (&[("home/.zshenv", "echo ${Zeta_unset:?startup_error}; echo unreachable\n")],
         (1, "home/.zlogout\n", "home/.zshenv:1: Zeta_unset: startup_error\n")),
        (&[("home/.zprofile", "return 13; echo unreachable\n")],
         (7, "home/.zshenv\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zprofile", "exit 12; echo unreachable\n")],
         (12, "home/.zshenv\nhome/.zlogout\n", "")),
        (&[("home/.zprofile", "false\n")],
         (7, "home/.zshenv\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zprofile", "echo started\n)\n")],
         (7, "home/.zshenv\nstarted\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "home/.zprofile:2: parse error near `)'\n")),
        (&[("home/.zprofile", "setopt Zeta_missing_option; echo continued\n")],
         (7, "home/.zshenv\ncontinued\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "home/.zprofile:setopt:1: no such option: Zeta_missing_option\n")),
        (&[("home/.zprofile", "echo ${Zeta_unset:?startup_error}; echo unreachable\n")],
         (1, "home/.zshenv\nhome/.zlogout\n", "home/.zprofile:1: Zeta_unset: startup_error\n")),
        (&[("home/.zshrc", "return 13; echo unreachable\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zshrc", "exit 12; echo unreachable\n")],
         (12, "home/.zshenv\nhome/.zprofile\nhome/.zlogout\n", "")),
        (&[("home/.zshrc", "false\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zshrc", "echo started\n)\n")],
         (7, "home/.zshenv\nhome/.zprofile\nstarted\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "home/.zshrc:2: parse error near `)'\n")),
        (&[("home/.zshrc", "setopt Zeta_missing_option; echo continued\n")],
         (7, "home/.zshenv\nhome/.zprofile\ncontinued\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "home/.zshrc:setopt:1: no such option: Zeta_missing_option\n")),
        (&[("home/.zshrc", "echo ${Zeta_unset:?startup_error}; echo unreachable\n")],
         (1, "home/.zshenv\nhome/.zprofile\nhome/.zlogout\n", "home/.zshrc:1: Zeta_unset: startup_error\n")),
        (&[("home/.zlogin", "return 13; echo unreachable\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nbody:13\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zlogin", "exit 12; echo unreachable\n")],
         (12, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogout\n", "")),
        (&[("home/.zlogin", "false\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nbody:1\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zlogin", "echo started\n)\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nstarted\nbody:0\nglobal\nhome/.zlogout\n", "home/.zlogin:2: parse error near `)'\n")),
        (&[("home/.zlogin", "setopt Zeta_missing_option; echo continued\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\ncontinued\nbody:0\nglobal\nhome/.zlogout\n", "home/.zlogin:setopt:1: no such option: Zeta_missing_option\n")),
        (&[("home/.zlogin", "echo ${Zeta_unset:?startup_error}; echo unreachable\n")],
         (1, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogout\n", "home/.zlogin:1: Zeta_unset: startup_error\n")),
        (&[("home/.zlogout", "return 13; echo unreachable\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\n", "")),
        (&[("home/.zlogout", "exit 12; echo unreachable\n")],
         (12, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\n", "")),
        (&[("home/.zlogout", "false\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\n", "")),
        (&[("home/.zlogout", "echo started\n)\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nstarted\n", "home/.zlogout:2: parse error near `)'\n")),
        (&[("home/.zlogout", "setopt Zeta_missing_option; echo continued\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\ncontinued\n", "home/.zlogout:setopt:1: no such option: Zeta_missing_option\n")),
        (&[("home/.zlogout", "echo ${Zeta_unset:?startup_error}; echo unreachable\n")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\n", "home/.zlogout:1: Zeta_unset: startup_error\n")),
        (&[("home/.zshenv", "echo move; ZDOTDIR=next")],
         (7, "move\nnext/.zprofile\nnext/.zshrc\nnext/.zlogin\nbody:0\nglobal\nnext/.zlogout\n", "")),
        (&[("home/.zshenv", "echo reset; unset ZDOTDIR")],
         (7, "reset\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zshenv", "echo empty; ZDOTDIR=")],
         (7, "empty\nbody:0\nglobal\n", "")),
        (&[("home/.zshenv", "echo no-rcs; unsetopt rcs")],
         (7, "no-rcs\nbody:0\nglobal\n", "")),
        (&[("home/.zshenv", "echo no-global; unsetopt globalrcs")],
         (7, "no-global\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nhome/.zlogout\n", "")),
        (&[("home/.zshenv", "echo no-global; unsetopt globalrcs"), ("home/.zprofile", "echo restore-global; setopt globalrcs")],
         (7, "no-global\nrestore-global\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
        (&[("home/.zlogin", "echo no-logout; unsetopt rcs")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nno-logout\nbody:0\nglobal\n", "")),
        (&[("home/.zlogout", "echo no-global-logout; unsetopt globalrcs")],
         (7, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nno-global-logout\n", "")),
        (&[("home/.zshenv", "trap 'echo trap:$?' EXIT"), ("home/.zlogout", "echo logout:$?; exit 18")],
         (18, "home/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nlogout:0\ntrap:18\n", "")),
        (&[("home/.zshenv", "trap 'echo trap:$?' EXIT"), ("home/.zlogout", "echo logout:$?; return 18")],
         (7, "home/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nlogout:0\ntrap:7\n", "")),
        (&[("home/.zshenv", "trap 'echo trap:$?' EXIT; exit 19")],
         (19, "home/.zlogout\ntrap:19\n", "")),
    ];
    for &(edits, expected) in rows {
        check(
            Case {
                edits,
                ..Case::default()
            },
            expected,
        );
    }
}

#[test]
fn process_names_and_inputs() {
    #[rustfmt::skip]
    let rows = [
        (Case { kind: Command, flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nhome/.zshrc\nid:arg0:one two:unset\nzsh\n", "")),
        (Case { kind: Script, flags: &["-i"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nhome/.zshrc\nid:body.zsh:one two:body.zsh\nzsh\n", "")),
        (Case { kind: ExplicitStdin, flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nhome/.zshrc\nid:zsh:arg0 one two:unset\nstdin\nzsh\n", "")),
        (Case { kind: Command, flags: &[], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nid:zsh::unset\nzsh\n", "")),
        (Case { kind: Command, argv0: "-zsh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nid:arg0:one two:unset\nzsh\nhome/.zlogout\n", "")),
        (Case { kind: Script, argv0: "-zsh", flags: &["-i"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nid:body.zsh:one two:body.zsh\nzsh\nhome/.zlogout\n", "")),
        (Case { kind: ExplicitStdin, argv0: "-zsh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nid:-zsh:arg0 one two:unset\nstdin\nzsh\nhome/.zlogout\n", "")),
        (Case { kind: Command, argv0: "-zsh", flags: &[], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nhome/.zprofile\nhome/.zlogin\nid:-zsh::unset\nzsh\n", "")),
        (Case { kind: Command, argv0: "sh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:arg0:one two:unset\nsh\n", "")),
        (Case { kind: Script, argv0: "sh", flags: &["-i"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:body.zsh:one two:body.zsh\nsh\n", "")),
        (Case { kind: ExplicitStdin, argv0: "sh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:sh:arg0 one two:unset\nstdin\nsh\n", "")),
        (Case { kind: Command, argv0: "sh", flags: &[], body: IDENTITY, ..Case::default() },
         (0, "id:sh::unset\nsh\n", "")),
        (Case { kind: Command, argv0: "-sh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nenvrc\nid:arg0:one two:unset\nsh\nhome/.zlogout\n", "")),
        (Case { kind: Script, argv0: "-sh", flags: &["-i"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nenvrc\nid:body.zsh:one two:body.zsh\nsh\nhome/.zlogout\n", "")),
        (Case { kind: ExplicitStdin, argv0: "-sh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nenvrc\nid:-sh:arg0 one two:unset\nstdin\nsh\nhome/.zlogout\n", "")),
        (Case { kind: Command, argv0: "-sh", flags: &[], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nid:-sh::unset\nsh\n", "")),
        (Case { kind: Command, argv0: "ksh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:arg0:one two:unset\nksh\n", "")),
        (Case { kind: Script, argv0: "ksh", flags: &["-i"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:body.zsh:one two:body.zsh\nksh\n", "")),
        (Case { kind: ExplicitStdin, argv0: "ksh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:ksh:arg0 one two:unset\nstdin\nksh\n", "")),
        (Case { kind: Command, argv0: "ksh", flags: &[], body: IDENTITY, ..Case::default() },
         (0, "id:ksh::unset\nksh\n", "")),
        (Case { kind: Command, argv0: "-ksh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nenvrc\nid:arg0:one two:unset\nksh\nhome/.zlogout\n", "")),
        (Case { kind: Script, argv0: "-ksh", flags: &["-i"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nenvrc\nid:body.zsh:one two:body.zsh\nksh\nhome/.zlogout\n", "")),
        (Case { kind: ExplicitStdin, argv0: "-ksh", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nenvrc\nid:-ksh:arg0 one two:unset\nstdin\nksh\nhome/.zlogout\n", "")),
        (Case { kind: Command, argv0: "-ksh", flags: &[], body: IDENTITY, ..Case::default() },
         (0, "home/.profile\nid:-ksh::unset\nksh\n", "")),
        (Case { kind: Command, argv0: "bash", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:arg0:one two:unset\nsh\n", "")),
        (Case { kind: Script, argv0: "bash", flags: &["-i"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:body.zsh:one two:body.zsh\nsh\n", "")),
        (Case { kind: ExplicitStdin, argv0: "bash", flags: &["-i"], args: &["arg0", "one", "two"], body: IDENTITY, ..Case::default() },
         (0, "envrc\nid:bash:arg0 one two:unset\nstdin\nsh\n", "")),
        (Case { kind: Command, argv0: "bash", flags: &[], body: IDENTITY, ..Case::default() },
         (0, "id:bash::unset\nsh\n", "")),
        (Case { kind: Command, flags: &["-sc"], args: &["arg0", "one"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nid:zsh:arg0 one:unset\nstdin\nzsh\n", "")),
        (Case { kind: ExplicitStdin, flags: &["-s"], args: &["one", "two"], body: IDENTITY, ..Case::default() },
         (0, "home/.zshenv\nid:zsh:one two:unset\nstdin\nzsh\n", "")),
        (Case { kind: Stdin, flags: &["-l"], body: "false", ..Case::default() },
         (1, "home/.zshenv\nhome/.zprofile\nhome/.zlogin\n", "")),
        (Case { kind: Stdin, body: "false", ..Case::default() },
         (1, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nhome/.zlogout\n", "")),
        (Case { kind: Command, body: "false", ..Case::default() },
         (1, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nhome/.zlogout\n", "")),
        (Case { kind: Script, body: "false", ..Case::default() },
         (1, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nhome/.zlogout\n", "")),
        (Case { kind: Command, flags: &[], edits: &[("home/.zshenv", "exit 22")], ..Case::default() },
         (22, "", "")),
        (Case { kind: Command, flags: &[], edits: &[("home/.zshenv", "echo ${Zeta_unset:?startup_error}")], ..Case::default() },
         (1, "", "home/.zshenv:1: Zeta_unset: startup_error\n")),
        (Case { kind: Command, edits: &[("home/.zlogout", "echo logout:$?")], body: "false; exit", ..Case::default() },
         (1, "home/.zshenv\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nlogout:1\n", "")),
        (Case { kind: Command, edits: &[("home/.zshenv", "setopt errexit; false; echo unreachable")], ..Case::default() },
         (7, "unreachable\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n", "")),
    ];
    for (case, expected) in rows {
        check(case, expected);
    }
}

#[test]
fn startup_reads_a_large_event_and_many_short_events_in_linear_work() {
    let dir = tempdir().unwrap();
    let mut fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    session.shell.no_cache = true;
    for (input, max_parses) in [
        (format!("() {{\n{}}}\n", ":\n".repeat(2_000)), 2),
        (":\n".repeat(2_000), 2_000),
        (
            format!("alias unused=true\n() {{\n{}}}\n", ":\n".repeat(2_000)),
            20,
        ),
        (format!("alias short=:\n{}", "short\n".repeat(2_000)), 4_002),
    ] {
        let before = cache::file_parse_count();
        session
            .shell
            .run_file(
                &mut ScriptText::new(input.into_bytes()),
                None,
                "startup",
                &mut fds,
            )
            .unwrap();
        assert_eq!(session.shell.last, 0);
        let parses = cache::file_parse_count() - before;
        assert!(
            (1..=max_parses).contains(&parses),
            "{parses} parses, limit {max_parses}"
        );
    }
}

#[test]
fn redirected_stdin_uses_the_event_reader_and_keeps_crlf_out_of_commands() {
    let dir = tempdir().unwrap();
    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    session.shell.options.remove_id(opt!("interactive"));
    let mut input = platform::file(&fds, 0).unwrap();
    // Only Windows drops the carriage returns, see the next test.
    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
    let script = format!("() {{\n{}}}\nprint -- $LINENO\n", ":\n".repeat(2_000));
    input
        .write_all(script.replace('\n', newline).as_bytes())
        .unwrap();
    input.rewind().unwrap();
    let before = cache::file_parse_count();
    session.read_script_input().unwrap();
    assert_eq!(cache::file_parse_count() - before, 2);
    assert_eq!(session.shell.last, 0);
    let mut stdout = platform::file(&fds, 1).unwrap();
    stdout.rewind().unwrap();
    let mut result = String::new();
    stdout.read_to_string(&mut result).unwrap();
    assert_eq!(result, "2003\n");
}

#[test]
fn a_carriage_return_on_standard_input_belongs_to_the_word_outside_windows() {
    let expected = if cfg!(windows) {
        "a\nb\n"
    } else {
        "a\r\nb\r\n"
    };
    for piped in [false, true] {
        let dir = tempdir().unwrap();
        let mut fds: Descriptors = (0..3)
            .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
            .collect();
        if piped {
            let (read, mut write) = platform::pipe().unwrap();
            write.write_all(b"echo a\r\necho b\r\n").unwrap();
            fds.insert(0, Some(Arc::new(read)));
        } else {
            let mut input = platform::file(&fds, 0).unwrap();
            input.write_all(b"echo a\r\necho b\r\n").unwrap();
            input.rewind().unwrap();
        }
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        session.shell.options.remove_id(opt!("interactive"));
        session.read_script_input().unwrap();
        let mut stdout = platform::file(&fds, 1).unwrap();
        stdout.rewind().unwrap();
        let mut result = String::new();
        stdout.read_to_string(&mut result).unwrap();
        assert_eq!(result, expected, "piped: {piped}");
    }
}

#[test]
fn startup_reads_aliases_and_parser_options_between_events() {
    check(
        Case {
            edits: &[(
                "home/.zshenv",
                concat!(
                    "alias begin='if true; then' close=fi say='echo alias'\n",
                    "begin\n",
                    "  say continued \\\n",
                    "    over lines\n",
                    "close\n",
                    "setopt ignoreclosebraces\n",
                    "echo }\n",
                    "echo line:$LINENO\n",
                    "false; )\n",
                ),
            )],
            ..Case::default()
        },
        (
            7,
            "alias continued over lines\n}\nline:8\nhome/.zprofile\nhome/.zshrc\nhome/.zlogin\nbody:0\nglobal\nhome/.zlogout\n",
            "home/.zshenv:9: parse error near `)'\n",
        ),
    );
}

#[test]
fn compiled_startup_files_are_read() {
    let code = "echo compiled $ZSH_EVAL_CONTEXT $LINENO\nfalse\n";
    check(
        Case {
            edits: &[
                ("home/.zshenv.zwc", code),
                ("-home/.zshenv", ""),
                ("home/.zshrc.zwc", code),
                ("home/.zlogin.zwc", "alias no=echo\nno\n"),
                ("-home/.zlogin", ""),
                ("home/.zlogout.zwc", "echo out; echo *none*; echo no"),
            ],
            ..Case::default()
        },
        (
            7,
            "compiled filecode 1\nhome/.zprofile\ncompiled filecode 1\nbody:127\nglobal\nout\n",
            "home/.zlogin:2: command not found: no\nhome/.zlogout:1: no matches found: *none*\n",
        ),
    );
    // One that is no dump file leaves the plain file, or nothing.
    check(
        Case {
            flags: &["-l"],
            edits: &[
                ("=home/.zshenv.zwc", "echo no"),
                ("=home/.zprofile.zwc", "echo no"),
                ("-home/.zprofile", ""),
            ],
            ..Case::default()
        },
        (7, "home/.zshenv\nhome/.zlogin\nbody:0\nglobal\n", ""),
    );
}
