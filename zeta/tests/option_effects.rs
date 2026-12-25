// SPDX-License-Identifier: BSD-3-Clause
//! What an option changes, seen from outside: each case runs with the option
//! on and off. The expected text is zsh 5.9.3's: set ZETA_ORACLE_ZSH to a zsh
//! to run the same cases with it.
mod common;
use std::{
    ffi::OsString,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::tempdir;

fn shell() -> OsString {
    std::env::var_os("ZETA_ORACLE_ZSH").unwrap_or_else(|| env!("CARGO_BIN_EXE_zeta").into())
}

#[cfg(windows)]
const NORMAL_PRIORITY_CLASS: u32 = 0x20;

/// Standard output and error of the shell, with `input` on standard input.
fn run_in(home: &Path, args: &[&str], input: &str) -> (String, String) {
    let mut command = if std::env::var_os("ZETA_ORACLE_ZSH").is_some() {
        // An interactive zsh prefers the terminal to its standard input.
        let mut command = Command::new("setsid");
        command.arg("-w").arg(shell());
        command
    } else {
        Command::new(shell())
    };
    common::isolate(&mut command, home);
    // A shell started from a program of low priority would have that as well.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, NORMAL_PRIORITY_CLASS);
    let mut child = command
        .current_dir(home)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    (text(&output.stdout), text(&output.stderr))
}

fn run(args: &[&str], input: &str) -> String {
    run_in(tempdir().unwrap().path(), args, input).0
}

/// Run `script` after `setopt OPTION` and after `unsetopt OPTION`.
fn compare(option: &str, script: &str, on: &str, off: &str) {
    for (command, expected) in [("setopt", on), ("unsetopt", off)] {
        let script = format!("{command} {option}\n{script}");
        // zsh 5.9.3 adds this line for ALIAS_FUNC_DEF, later versions do not.
        let output = run(&["-fc", &script], "").replace("(eval):1: parse error near `()'\n", "");
        assert_eq!(output, expected, "{command} {option}");
    }
}

#[test]
fn sh_option_letters_give_the_letters_of_sh() {
    compare(
        "shoptionletters",
        "set -a; print $options[allexport] $options[autolist]; set -f; print $options[glob]
         set -C; print $options[clobber]; set +C; print -r -- ${(M)-:#*[afX]*}
         set -T; print $options[trapsasync] $options[cdablevars]",
        "on on\noff\noff\nabf\non off\n",
        "on on\non\noff\n569Xaf\noff on\n",
    );
}

#[test]
fn single_command_ends_the_shell_after_one_command() {
    let input = "\n# note\nfor i in 1 2; do\nprint $i\ndone\nprint two\n";
    assert_eq!(run(&["-ft"], input), "1\n2\n");
    assert_eq!(run(&["-f", "-o", "singlecommand"], input), "1\n2\n");
    assert_eq!(run(&["-f"], input), "1\n2\ntwo\n");
    assert_eq!(run(&["-fi", "-t"], "\nprint a\nprint b\n"), "a\n");
}

#[test]
fn set_letters_and_names_refuse_what_only_the_start_decides() {
    let script = "setopt singlecommand; print $?; unsetopt singlecommand; print $?
        setopt shinstdin; print $?; print $options[singlecommand] $options[shinstdin]";
    assert_eq!(run(&["-fc", script], ""), "1\n0\n1\noff off\n");
}

#[test]
fn vi_and_emacs_at_startup_come_before_the_editor_variable() {
    let script = "export EDITOR=vi; for o in '' '-o emacs' '-o vi'; do
        print 'bindkey -lL main' | \"$1\" -f ${=o} -i 2>/dev/null; done";
    let shell = shell().into_string().unwrap();
    assert_eq!(
        run(&["-fc", script, "sh", &shell], ""),
        "bindkey -A viins main\nbindkey -A emacs main\nbindkey -A viins main\n"
    );
}

#[test]
fn alias_func_def_lets_an_alias_name_a_function() {
    compare(
        "aliasfuncdef",
        "alias foo=bar\neval 'foo() { print hi }' 2>&1; print $?\n(( $+functions[bar] )) && bar",
        "0\nhi\n",
        "(eval):1: defining function based on alias `foo'\n1\n",
    );
}

#[test]
fn print_eight_bit_shows_bytes_as_they_are() {
    let script =
        "x=$'a\\x80b'; y=${(V)x}; print ${#y}; alias k=$x; [[ $(alias k) == *$'\\x80'* ]]; print $?
        [[ ${(q+)x} == *$'\\x80'* ]]; print $?; x=$'a\\nb'; print -r -- ${(V)x}";
    compare(
        "printeightbit",
        script,
        "3\n0\n0\na\\nb\n",
        "7\n1\n1\na\\nb\n",
    );
}

#[test]
fn case_paths_keep_literal_components_exact() {
    // A file system that ignores case has the directory `foo` itself.
    let exact = if cfg!(windows) {
        "Foo/x.TXT Foo/y.txt\nfoo/x.TXT foo/y.txt\nFoo/x.TXT\n"
    } else {
        "Foo/x.TXT Foo/y.txt\n\nFoo/x.TXT\n"
    };
    compare(
        "casepaths",
        "unsetopt caseglob; setopt nullglob; mkdir Foo; : > Foo/x.TXT > Foo/y.txt
         print -r -- fo*/*.txt; print -r -- foo/*.txt; print -r -- Foo/X.*",
        exact,
        "Foo/x.TXT Foo/y.txt\nFoo/x.TXT Foo/y.txt\nFoo/x.TXT\n",
    );
}

#[test]
fn privileged_reads_no_file_of_the_users() {
    let home = tempdir().unwrap();
    fs::write(home.path().join(".zshenv"), "print env\n").unwrap();
    fs::write(home.path().join(".zprofile"), "print profile\n").unwrap();
    let script = "print $options[privileged]; unsetopt privileged; print $options[privileged]";
    assert_eq!(run_in(home.path(), &["-dplc", script], "").0, "on\noff\n");
    assert_eq!(
        run_in(home.path(), &["-dlc", script], "").0,
        "env\nprofile\noff\noff\n"
    );
}

#[test]
fn privileged_outlives_the_function_that_changes_it() {
    let script = "f() { setopt localoptions privileged }; f; print $options[privileged]
        g() { setopt localoptions; unsetopt privileged }; g; print $options[privileged]";
    assert_eq!(run(&["-fc", script], ""), "on\noff\n");
}

/// The IDs belong to the process. A subshell that sets them is one of its own,
/// also in zeta, which otherwise runs it inside the shell.
#[cfg(target_os = "linux")]
#[test]
fn a_subshell_that_sets_its_ids_is_a_process() {
    let script = "zmodload zsh/system; x=out
        moved() { [[ $sysparams[pid] != $$ ]] && print moved }
        (trap 'print bye' EXIT; EUID=$EUID; moved; x=in; print $x; exit 3)
        print $? $x
        y=$(EUID=$EUID; UID=$UID; moved; print a; exit 4); print $? $y
        cat =(EGID=$EGID; moved)
        ((EUID=$EUID; exit 5); print $?; GID=$GID; moved; exit 6); print $?
        (unsetopt privileged; moved; exec /bin/sh -c 'exit 7'); print $?
        moved; print $?";
    assert_eq!(
        run(&["-fc", script], ""),
        "moved\nin\nbye\n3 out\n4 moved\na\nmoved\n5\nmoved\n6\nmoved\n7\n1\n"
    );
}

/// So does a stage of a pipeline, wherever it stands: with its descriptors,
/// parameters, traps, jobs and status.
#[cfg(target_os = "linux")]
#[test]
fn a_pipeline_stage_that_sets_its_ids_is_a_process() {
    for (script, expected) in [
        (
            "(EUID=$EUID; moved; exit 3) | cat; print $pipestatus",
            "moved\n3 0\n",
        ),
        (
            "x=1; { EUID=$EUID; x=2; print $x; return 4 } | { cat; UID=$UID; x+=3 }
             print $pipestatus $x",
            "2\n4 0 13\n",
        ),
        (
            "{ EGID=$EGID; print err >&2; print out } |& sed s/^/p:/",
            "p:err\np:out\n",
        ),
        (
            "for i in 1 2; do (GID=$GID; print $i; exit $i) | cat; print $pipestatus; done",
            "1\n1 0\n2\n2 0\n",
        ),
        (
            "f() { { UID=$UID; print in $1; return 4 } | cat; print $pipestatus }
             print \"$(f a; print ${(j:,:)pipestatus})\"",
            "in a\n4 0\n0\n",
        ),
        (
            "setopt pipefail; (EUID=$EUID; exit 5) | (EUID=$EUID; exit 6) | :; print $?",
            "6\n",
        ),
        (
            "print a | (EUID=$EUID; cat; print b) | (EUID=$EUID; cat; print c) | cat",
            "a\nb\nc\n",
        ),
        (
            "(print a | { read x; EUID=$EUID; moved; print $x; exit 3 }); print $?
             (print a | { set() { EUID=$EUID }; sleep 0.05; set; read x; print $x }); print $?",
            "moved\na\n3\na\n0\n",
        ),
        // Whoever writes to a stage that is gone has to notice.
        (
            "{ EUID=$EUID; while :; do print y; done } | (EUID=$EUID; head -1) | cat",
            "y\n",
        ),
        (
            "exec 5>&1; { EUID=$EUID; print a >&5; exec 5>&-; print b } | sed s/^/p:/
             print c >&5",
            "a\np:b\nc\n",
        ),
        (
            "trap 'print bye' EXIT
             { EUID=$EUID; print a } | cat; { trap 'print in' EXIT; EUID=$EUID } | cat; print z",
            "a\nin\nz\nbye\n",
        ),
        // A group keeps the traps, a subshell does not.
        (
            "trap 'print usr' USR1; { EUID=$EUID; kill -USR1 $sysparams[pid]; print a } | cat
             (EUID=$EUID; kill -USR1 $sysparams[pid]; print a) | cat; print $pipestatus
             (EUID=$EUID; kill -USR1 $sysparams[pid]; print a); print $?",
            "usr\na\n138 0\n138\n",
        ),
        (
            "{ EUID=$EUID; trap 'print int' INT; kill -INT $sysparams[pid]; print a } | cat
             (EUID=$EUID; kill -INT $sysparams[pid]; print a) | cat; print $pipestatus",
            "int\na\n130 0\n",
        ),
        // Only the process that started a job can wait for it.
        (
            "sleep 0.1 & p=$!; { EUID=$EUID; wait $p 2>/dev/null; print $?
               sleep 0.01 & wait $!; print $? } | cat; wait $p; print $?",
            "127\n0\n0\n",
        ),
        (
            "emulate sh; x=1; echo a | { EUID=$EUID; read x; echo $x; exit 5; }; echo $? $x",
            "a\n5 1\n",
        ),
        (
            "command_not_found_handler() { EUID=$EUID; moved; x=2; return 5 }; x=1
             no-such-command; print $? $x",
            "moved\n5 1\n",
        ),
    ] {
        let source = format!(
            "zmodload zsh/system; moved() {{ [[ $sysparams[pid] != $$ ]] && print moved }}
             {script}"
        );
        assert_eq!(run(&["-fc", &source], ""), expected, "{script}");
    }
}

/// A subshell that stops takes the shell that waits for it along. Here nobody
/// could go on with them, so the system stops neither.
#[cfg(target_os = "linux")]
#[test]
fn suspend_stops_no_subshell_alone() {
    let shell = shell().into_string().unwrap();
    let output = Command::new("setsid")
        .args(["-w", "timeout", "20", &shell, "-fc"])
        .arg("(EUID=$EUID; suspend); print $?; { EUID=$EUID; suspend } | cat; print $pipestatus")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "0\n0 0\n");
}

/// `unset` leaves these parameters empty, also in other processes.
#[cfg(target_os = "linux")]
#[test]
fn an_unset_id_stays_unset_in_a_background_job() {
    let script = "unset UID EUID GID EGID USERNAME PS4
        show() { print $+UID$+EUID$+GID$+EGID$+USERNAME$+PS4 }
        show; (show); show | cat; show & wait $!; cat <(show); UID=$(id -u); show";
    assert_eq!(
        run(&["-fc", script], ""),
        "000000\n000000\n000000\n000000\n000000\n100000\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_privileged_shell_does_not_take_ps4_from_the_environment() {
    for (options, expected) in [
        ("-fc", "foo\nfoo\nfoo\nfoo\n"),
        ("-pfc", "+%N:%i>\n+%N:%i>\n+%N:%i>\nfoo\n"),
    ] {
        let shell = shell().into_string().unwrap();
        let script = format!(
            "PS4=foo {shell} {options} 'print ${{PS4% }}; (print ${{PS4% }})
             {{ print ${{PS4% }} }} & wait $!; sh -c \"echo \\$PS4\"'"
        );
        assert_eq!(run(&["-fc", &script], ""), expected, "{options}");
    }
}

/// A background job gets the attributes of these parameters, and its IDs from
/// the process that started it.
#[cfg(target_os = "linux")]
#[test]
fn a_background_job_keeps_its_ids() {
    let home = tempdir().unwrap();
    let script = "typeset -r EUID; typeset -x EGID; ids=$UID/$EUID/$GID/$EGID; name=$USERNAME
        { [[ $UID/$EUID/$GID/$EGID == $ids && $USERNAME == $name ]] && print same
          print ${(t)EUID}; EUID=$EUID } & wait $!; print $?";
    let (out, err) = run_in(home.path(), &["-fc", script], "");
    assert_eq!(out, "same\ninteger-readonly-special\n1\n");
    assert!(err.ends_with("read-only variable: EUID\n"), "{err}");
}

#[test]
fn csh_junkie_history_repeats_words_of_the_last_command() {
    for (command, expected) in [
        ("setopt", "one two\nthree four\ntwo three\n"),
        ("unsetopt", "one two\nthree four\ntwo one\n"),
    ] {
        let input = format!(
            "{command} cshjunkiehistory\nprint one two\nprint three four\nprint !-2:2 !:1\n"
        );
        assert_eq!(run(&["-fi"], &input), expected, "{command}");
    }
}

#[test]
fn hist_allow_clobber_keeps_the_bar_in_the_history() {
    for (command, expected) in [
        (
            "setopt",
            "print a >| o; [[ a > b ]] >>| o; print $(print a >| o)\n",
        ),
        (
            "unsetopt",
            "print a > o; [[ a > b ]] >> o; print $(print a > o)\n",
        ),
    ] {
        let input = format!(
            "{command} histallowclobber\nprint a > o; [[ a > b ]] >> o; print $(print a > o)\nfc -ln -1\n"
        );
        assert_eq!(run(&["-fi"], &input), format!("\n{expected}"), "{command}");
    }
}

#[test]
fn ignore_eof_refuses_nine_ends_of_file() {
    for (command, expected) in [("setopt", 9), ("unsetopt", 0)] {
        let home = tempdir().unwrap();
        let input = format!("unsetopt promptsp; {command} ignoreeof\nprint a\n");
        let (out, err) = run_in(home.path(), &["-fi"], &input);
        assert_eq!(out, "a\n");
        assert_eq!(
            err.matches("zsh: use 'exit' to exit.").count(),
            expected,
            "{err}"
        );
    }
}

#[cfg(unix)]
#[test]
fn bg_nice_lowers_the_priority_of_background_jobs() {
    compare(
        "bgnice",
        "start=$(nice); (print $(( $(nice) - start ))) & wait; print $(( $(nice) - start ))
         { print $(( $(nice) - start )) } | cat & wait; nice > n & wait; print $(( $(<n) - start ))",
        "5\n0\n5\n5\n",
        "0\n0\n0\n0\n",
    );
}

#[cfg(windows)]
#[test]
fn bg_nice_lowers_the_priority_of_background_jobs() {
    compare(
        "bgnice",
        "powershell.exe -NoProfile -Command '(Get-Process -Id $PID).PriorityClass' & wait",
        "BelowNormal\n",
        "Normal\n",
    );
}

#[cfg(unix)]
#[test]
fn traps_async_runs_a_trap_before_the_command_ends() {
    compare(
        "trapsasync",
        "trap 'print trap' USR1; sh -c 'kill -USR1 $PPID; sleep 0.3; echo child'; print done",
        "trap\nchild\ndone\n",
        "child\ntrap\ndone\n",
    );
}

/// What the shell writes to the file `out` while `keys` are typed at a
/// terminal. A pair is a text to wait for on the screen and the keys to type.
#[cfg(unix)]
fn typed(setup: &str, keys: &[(&str, &str)]) -> String {
    use std::{
        io::Read,
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };
    let home = tempdir().unwrap();
    let setup = format!("PS1='<'\"$((1+0))\"'>'; exec 3>out; unsetopt promptsp; {setup}\r");
    let screen = Arc::new(Mutex::new(String::new()));
    let seen = screen.clone();
    zeta_exec::drive_pty_with_args(
        &shell(),
        &["-if".as_ref()],
        home.path(),
        &[
            ("HOME", Some(home.path().as_os_str())),
            ("ZDOTDIR", Some(home.path().as_os_str())),
            ("TERM", Some("xterm".as_ref())),
        ],
        |mut output, input| {
            std::thread::spawn(move || {
                let mut bytes = [0; 4096];
                while let Ok(n @ 1..) = output.read(&mut bytes) {
                    let text = String::from_utf8_lossy(&bytes[..n]).into_owned();
                    seen.lock().unwrap().push_str(&text);
                }
            });
            input.write_all(setup.as_bytes())?;
            for (wait, keys) in keys {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !screen.lock().unwrap().contains(wait) {
                    assert!(
                        Instant::now() < deadline,
                        "no {wait:?} in {:?}",
                        screen.lock().unwrap()
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                screen.lock().unwrap().clear();
                std::thread::sleep(Duration::from_millis(100));
                input.write_all(keys.as_bytes())?;
            }
            input.write_all(b"\x03\rexit 0\r")
        },
    )
    .unwrap();
    fs::read_to_string(home.path().join("out")).unwrap()
}

#[cfg(unix)]
#[test]
fn auto_resume_continues_a_job_by_its_name() {
    for (command, expected) in [("setopt", ""), ("unsetopt", "[1]  + suspended  cat\n")] {
        let got = typed(
            &format!("{command} autoresume"),
            &[
                ("<1>", "cat\r"),
                ("cat", "\x1a"),
                ("<1>", "cat\r"),
                ("cat", "\x03"),
                ("<1>", "jobs >&3\r"),
                ("<1>", ""),
            ],
        );
        assert_eq!(got, expected, "{command}");
    }
    // Quoted, the same word starts a program.
    let got = typed(
        "setopt autoresume",
        &[
            ("<1>", "cat\r"),
            ("cat", "\x1a"),
            ("<1>", "\\cat\r"),
            ("cat", "\x03"),
            ("<1>", "jobs >&3\r"),
            ("<1>", ""),
        ],
    );
    assert_eq!(got, "[1]  + suspended  cat\n");
}

#[cfg(unix)]
#[test]
fn flow_control_leaves_the_stop_key_to_the_terminal() {
    for (command, expected) in [("setopt", ""), ("unsetopt", "got\n")] {
        let got = typed(
            &format!(
                "stty ixon; stop() {{ print got >&3 }}; zle -N stop; bindkey '^S' stop; {command} flowcontrol"
            ),
            &[("<1>", "\x13\x11:\r"), ("<1>", "")],
        );
        assert_eq!(got, expected, "{command}");
    }
}
