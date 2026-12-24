//! How a session starts and ends, whatever its history file is like.
use std::{
    fs::{self, File},
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, SystemTime},
};
mod common;

/// Run zeta with the folder `home` as its home and `input` as its standard input.
fn zeta(home: &Path, args: &[&str], input: &str) -> Output {
    fs::write(home.join("input"), input).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
    common::isolate(&mut command, home);
    command
        .current_dir(home)
        .args(args)
        .stdin(File::open(home.join("input")).unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace('\r', "")
}

fn home(rc: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    fs::write(
        home.path().join(".zshrc"),
        format!("PS1= PS2=; unsetopt promptsp\n{rc}\n"),
    )
    .unwrap();
    home
}

const HISTORY: &str = "HISTFILE=$ZDOTDIR/hist HISTSIZE=100 SAVEHIST=100";

/// Start with the history that `prepare` left, and end with the status of the
/// last command. The messages are the lines about the history.
fn session(rc: &str, prepare: impl Fn(&Path)) -> (tempfile::TempDir, String) {
    let home = home(&format!("{HISTORY}\n{rc}"));
    prepare(home.path());
    let result = zeta(home.path(), &["-di", "+m"], "print started\n(exit 3)\n");
    let messages = text(&result.stderr);
    assert_eq!(text(&result.stdout), "started\n", "{messages}");
    assert_eq!(result.status.code(), Some(3), "{messages}");
    (home, messages)
}

#[test]
fn a_bad_history_file_never_stops_the_shell_or_changes_its_status() {
    let old = |home: &Path| fs::write(home.join("hist"), "print old\n").unwrap();
    let saved = |home: &Path| fs::read_to_string(home.join("hist")).unwrap();
    let all = "print old\nprint started\n(exit 3)\n";

    // Nothing is wrong.
    let (home, messages) = session("", old);
    assert_eq!((saved(home.path()).as_str(), messages.as_str()), (all, ""));

    // The marker of another shell, from the future after a change of the clock.
    let (home, messages) = session("", |home| {
        old(home);
        let marker = File::create(home.join("hist.LOCK")).unwrap();
        let tomorrow = SystemTime::now() + Duration::from_secs(86400);
        marker.set_modified(tomorrow).unwrap();
    });
    assert_eq!(saved(home.path()), "print old\n");
    let lines: Vec<_> = messages.lines().collect();
    assert_eq!(lines.len(), 2, "{messages}");
    assert!(
        lines[0].starts_with("zsh: locking failed for "),
        "{messages}"
    );
    assert!(
        lines[0].ends_with("hist: file exists: reading anyway"),
        "{messages}"
    );
    assert!(
        lines[1].starts_with("zsh: failed to write history file "),
        "{messages}"
    );
    assert!(lines[1].ends_with("hist: file exists"), "{messages}");

    // A lock file that this user cannot open, as one that root left.
    let (home, messages) = session("", |home| {
        old(home);
        let guard = home.join("hist.zeta-lock");
        fs::write(&guard, "").unwrap();
        let mut rights = fs::metadata(&guard).unwrap().permissions();
        rights.set_readonly(true);
        fs::set_permissions(guard, rights).unwrap();
    });
    assert_eq!((saved(home.path()).as_str(), messages.as_str()), (all, ""));

    // More lines than zeta reads at once: the newest are there.
    let (home, messages) = session(
        "print -r -- $#history $history[$((HISTCMD-1))] >count",
        |home| {
            fs::write(home.join("hist"), "a\n".repeat(1_000_000) + "print last\n").unwrap();
        },
    );
    assert_eq!(messages, "");
    assert!(saved(home.path()).ends_with("a\nprint last\nprint started\n(exit 3)\n"));

    // The null device keeps nothing, and that is no fault.
    for null in ["/dev/null", "NUL"] {
        let (_home, messages) = session(&format!("HISTFILE={null}"), |_| {});
        assert_eq!(messages, "", "{null}");
    }
}

/// A folder and a file that this user may read but not write or not read.
#[cfg(unix)]
#[test]
fn a_history_without_the_rights_never_stops_the_shell() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let rc = "HISTFILE=$ZDOTDIR/shut/hist";
    let prepare = |folder, file| {
        move |home: &Path| {
            let shut = home.join("shut");
            fs::create_dir(&shut).unwrap();
            fs::write(shut.join("hist"), "print old\n").unwrap();
            mode(&shut.join("hist"), file);
            mode(&shut, folder);
        }
    };
    let (home, messages) = session(rc, prepare(0o500, 0o600));
    let shut = home.path().join("shut");
    if File::create(shut.join("probe")).is_ok() {
        return; // Nothing is closed to root.
    }
    mode(&shut, 0o700);
    let lines: Vec<_> = messages.lines().collect();
    assert_eq!(lines.len(), 2, "{messages}");
    assert!(
        lines[0].starts_with("zsh: locking failed for "),
        "{messages}"
    );
    assert!(
        lines[0].ends_with("shut/hist: permission denied: reading anyway"),
        "{messages}"
    );
    assert!(
        lines[1].ends_with("shut/hist: permission denied"),
        "{messages}"
    );

    // What cannot be read is not replaced by what this session typed.
    let (home, messages) = session(rc, prepare(0o700, 0o000));
    let hist = home.path().join("shut/hist");
    mode(&hist, 0o600);
    assert_eq!(fs::read_to_string(hist).unwrap(), "print old\n");
    let lines: Vec<_> = messages.lines().collect();
    assert_eq!(lines.len(), 2, "{messages}");
    assert!(
        lines[0].starts_with("zsh: failed to read history file "),
        "{messages}"
    );
    assert!(
        lines[0].ends_with("shut/hist: permission denied"),
        "{messages}"
    );
    assert!(
        lines[1].starts_with("zsh: failed to write history file "),
        "{messages}"
    );
}

/// Which lines the list holds, after files with repeated lines were read.
#[test]
fn the_list_is_that_of_zsh_after_reading_repeated_lines() {
    let cases = include_str!("history_5_9_3.txt").replace('\r', "");
    let mut count = 0;
    for case in cases.split("\n\n").skip(1) {
        let mut parts = ["rc:", "h1:", "h2:", "in:", "is:"]
            .iter()
            .zip(case.lines())
            .map(|(name, line)| {
                let line = line.strip_prefix(name).unwrap();
                line.strip_prefix(' ').unwrap_or(line).replace('|', "\n")
            });
        let mut part = || parts.next().unwrap();
        let home = home(&part());
        fs::write(home.path().join("h1"), part()).unwrap();
        fs::write(home.path().join("h2"), part()).unwrap();
        let result = zeta(home.path(), &["-di", "+m"], &part());
        assert_eq!(
            text(&result.stdout),
            part(),
            "{case}\n{}",
            text(&result.stderr)
        );
        count += 1;
    }
    assert_eq!(count, 61);
}

/// `zshexit` and the functions of the array of that name. Answers of zsh 5.9.3.
#[test]
fn the_exit_hooks_run_last() {
    for (script, status, out) in [
        (
            "zshexit() { print bye $? }; print hi; (exit 4)",
            4,
            "hi\nbye 4\n",
        ),
        (
            "zshexit() { print bye $? }; trap 'print trap' EXIT; exit 5",
            5,
            "trap\nbye 5\n",
        ),
        (
            "zshexit() { print a }; b() { print b }; zshexit_functions=(b nosuch); print hi",
            0,
            "hi\na\nb\n",
        ),
        ("zshexit() { exit 7 }; exit 5", 7, ""),
        ("zshexit() { return 7 }; exit 5", 5, ""),
        (
            "zshexit() { (exit 7); print more; exit }; exit 5",
            0,
            "more\n",
        ),
        (
            "b() { print b; exit 9 }; c() { print c }; zshexit_functions=(b c); (exit 3)",
            9,
            "b\nc\n",
        ),
        (
            "zshexit() { print bye }; ( print sub ); x=$(print in); print $x; print p | read y; : & wait",
            0,
            "sub\nin\nbye\n",
        ),
    ] {
        let home = home("");
        let result = zeta(home.path(), &["-fc", script], "");
        assert_eq!(
            (result.status.code(), text(&result.stdout).as_str()),
            (Some(status), out),
            "{script}\n{}",
            text(&result.stderr)
        );
        // The same from standard input, in a script and in a session.
        for args in ["-fs", "-dfi"] {
            let result = zeta(home.path(), &[args, "+m"], &format!("PS1=\n{script}\n"));
            let shown = text(&result.stdout);
            assert_eq!(result.status.code(), Some(status), "{args} {script}");
            assert!(shown.ends_with(out), "{args} {script}: {shown}");
        }
    }
}

/// What a last hook or a logout file does cannot cost the history.
#[test]
fn the_history_is_saved_before_the_last_hooks() {
    let home = home(&format!(
        "{HISTORY}\nzshexit() {{ print -r -- hook \"$(<$HISTFILE)\" }}"
    ));
    let logout = "print -r -- logout \"$(<$HISTFILE)\"\n";
    fs::write(home.path().join(".zlogout"), logout).unwrap();
    let result = zeta(home.path(), &["-dil", "+m"], "true typed\n");
    assert_eq!(text(&result.stdout), "logout true typed\nhook true typed\n");
}

/// Restricted mode is missing, so no shell may seem to have it.
#[test]
fn nothing_starts_a_restricted_shell() {
    let refused = |result: Output, what: &str| {
        let messages = text(&result.stderr);
        assert_eq!(text(&result.stdout), "", "{what}: {messages}");
        assert_eq!(result.status.code(), Some(1), "{what}: {messages}");
        assert!(messages.contains("restricted"), "{what}: {messages}");
    };
    let home = home("");
    let run = "print ran";
    for args in [
        &["-fr", "-c", run][..],
        &["-f", "-o", "restricted", "-c", run],
        &["-fc", "setopt restricted; print ran"],
        &["-fc", "set -r; print ran"],
        &["-fc", "set -o restricted; print ran"],
        &["-fc", "options[restricted]=on; print ran"],
        &["-fc", "emulate zsh -o restricted; print ran"],
        &[
            "-fc",
            "f() { setopt localoptions restricted }; f; print ran",
        ],
        &["-fc", "eval 'setopt restricted'; print ran"],
        &["-fc", "setopt restricted || print ran; print ran"],
    ] {
        refused(zeta(home.path(), args, ""), args.last().unwrap());
    }
    // From a startup file, for a session.
    fs::write(home.path().join(".zshrc"), "setopt restricted\n").unwrap();
    refused(zeta(home.path(), &["-di", "+m"], "print ran\n"), ".zshrc");
    #[cfg(unix)]
    for name in ["rzsh", "-rzsh", "rzeta", "/bin/rzsh", "rsh"] {
        use std::os::unix::process::CommandExt;
        let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
        common::isolate(&mut command, home.path());
        command.arg0(name).args(["-fc", run]);
        refused(command.output().unwrap(), name);
    }
    // Neither is what only asks or switches it off.
    let result = zeta(
        home.path(),
        &[
            "-fc",
            "unsetopt restricted; print -r -- $options[restricted]; print ran",
        ],
        "",
    );
    assert!(text(&result.stdout).ends_with("ran\n"));
}
