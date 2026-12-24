mod common;
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::tempdir;
const SHELL: &str = env!("CARGO_BIN_EXE_zeta");

#[cfg(windows)]
#[test]
fn subshell_signal_targets() {
    let ipc = tempdir().unwrap();
    let output = shell_command()
        .env("LIMINAL_IPC_DIR", ipc.path())
        .args([
            "-fc",
            r#"
            zmodload zsh/system || exit 10
            trap 'print parent-trap' TERM
            (kill -TERM $$; print unreachable)
            print term:$?
            (kill -INT $sysparams[pid]; print unreachable)
            print int:$?
            (trap 'print inner-trap' TERM; "$1" -fc 'kill -TERM $1' sender $$; exit 37)
            print trapped:$?
            kill -TERM $$
            (
                outer=$sysparams[pid]
                ( [[ $$ != $outer ]] || exit 11; kill -INT $$; print unreachable )
                print nested:$?
                kill -TERM $outer
                print unreachable
            )
            print outer:$?
            value=$(kill -TERM $$; print unreachable)
            print substitution:$?:$value
            (kill -KILL $$; print unreachable)
            print killed:$?
            (trap '' TERM; kill -TERM $$; exit 41)
            print ignored:$?
            ("$1" -fc 'kill -TERM $1' sender $sysparams[pid]; print unreachable)
            print remote:$?
            exit 23
        "#,
            "receiver",
            SHELL,
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(23), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "term:143\nint:130\ninner-trap\ntrapped:37\nparent-trap\nnested:130\nouter:143\n\
         substitution:143:\nkilled:137\nignored:41\nremote:143\n"
    );
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// `read` takes a file in pieces. A trap that runs in the middle of it finds
/// the file where the bytes taken so far end, and `read` goes on after what
/// the trap took.
#[cfg(unix)]
#[test]
fn a_trap_reads_on_where_the_interrupted_read_is() {
    let dir = tempdir().unwrap();
    let output = shell_command()
        .args([
            "-fc",
            r#"
            { repeat 40000 print -n 0123456789; print } > long
            integer good
            for turn in 1 2 3 4 5 6 7 8; do
                x= first=1
                trap '(( first )) && { first=0; read -u3 -k 7 x }' USR1
                exec 3< long
                { sleep 0.00$turn; kill -USR1 $$ } &
                read -u3 a
                wait
                (( ${#a} + ${#x} == 400000 || ${#a} == 400000 )) && (( good++ ))
                [[ $a$x = *([^0-9])* ]] && print other
            done
            print $good
            "#,
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "8\n", "{output:?}");
}

/// What runs in the shell itself still becomes a job when it is told to.
/// The answers are those of zsh 5.9.3.
#[test]
fn compound_commands_run_beside_the_shell() {
    for (script, expected) in [
        (
            "coproc { read -r x; print -r -- \"got $x\" }; print -p hi; read -rp y; print -r -- $y; coproc (( 1 )); wait; print -r -- $?",
            "got hi\n0\n",
        ),
        (
            "coproc { print -r -- out }; read -rp y; coproc [[ -n $y ]]; wait $!; print -r -- $? $y",
            "0 out\n",
        ),
        (
            "x=1; { x=2; (( x++ )) } & wait; print -r -- $x; (( x++ )) | while read -r l; do :; done; print -r -- $x; true | (( x++ )); print -r -- $x; true | { x=9 }; print -r -- $x; { x=10 } | true; print -r -- $x",
            "1\n1\n2\n9\n9\n",
        ),
        (
            "(( 1 )) & wait $!; print -r -- $?; (( 0 )) & wait $!; print -r -- $?; [[ a = b ]] & wait $!; print -r -- $?; { return 5 } & wait $!; print -r -- $?",
            "0\n1\n1\n5\n",
        ),
    ] {
        let output = shell_command().args(["-fc", script]).output().unwrap();
        assert_eq!(
            (
                String::from_utf8_lossy(&output.stdout).as_ref(),
                String::from_utf8_lossy(&output.stderr).as_ref()
            ),
            (expected, ""),
            "{script}"
        );
    }
}

fn shell_command() -> Command {
    thread_local! { static HOME: tempfile::TempDir = tempdir().unwrap(); }
    HOME.with(|home| {
        let mut command = Command::new(SHELL);
        common::isolate(&mut command, home.path());
        command
    })
}

/// A driver that waits for its pseudoterminal must not hold up the run.
fn succeeds_in_time(mut child: std::process::Child) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "zpty driver exited with {status}");
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("zpty driver timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_command_string_takes_the_size_of_its_terminal_at_the_start_and_after_a_job() {
    let child = shell_command()
        .args([
            "-fc",
            r#"
            zmodload zsh/zpty || exit 10
            code='print -r -- "start=$COLUMNS"; COLUMNS=40; print -r -- "set=$COLUMNS"'
            code+='; "$1" -fc :; print -r -- "after=$COLUMNS."'
            # Only job control takes the terminal back after a job.
            for mode size in -fmc 80 -fc 40; do
                zpty p ${(q)1} $mode ${(qq)code} sh ${(q)1} || exit 11
                zpty -rm p REPLY "*after=*." || exit 12
                [[ $REPLY == *start=80*set=40*after=$size.* ]] || {
                    print -ru2 -- "$mode: ${(V)REPLY}"
                    exit 13
                }
                zpty -d p
            done
            # A script on standard input, then no stream on the terminal.
            code='print -r -- "start=$COLUMNS."'
            for run in "print -r -- ${(qq)code} | ${(q)1} -f" \
                "${(q)1} -fc ${(qq)code} </dev/null 2>/dev/null | { read -r line; print -r -- \$line }"
            do
                zpty p $run || exit 14
                zpty -rm p REPLY "*start=*." || exit 15
                [[ $REPLY == *start=80.* ]] || {
                    print -ru2 -- "$run: ${(V)REPLY}"
                    exit 16
                }
                zpty -d p
            done
        "#,
            "driver",
            SHELL,
        ])
        .spawn()
        .unwrap();
    succeeds_in_time(child);
}

#[test]
fn zpty_drives_a_child_and_drains_its_reply_through_a_pipe() {
    let child = shell_command()
        .args([
            "-fc",
            r#"
            zmodload zsh/zpty || exit 10
            zpty p 'print -n READY; read -r line; print -r -- "received=$line"' || exit 11
            zpty -rm p REPLY '*READY' || exit 12
            [[ $REPLY == *READY ]] || exit 13
            zpty -n -w p ab ef || exit 14
            zpty -w p cd || exit 15
            { zpty -r p } | while read -r line; do
                [[ $line == *'received=ab efcd'* ]] && found=yes
            done
            [[ $found == yes ]] || exit 16
            zpty -r p REPLY && exit 17
            [[ -z $REPLY ]] || exit 18
            zpty -d p || exit 19
            zpty p 'print again' || exit 20
            zpty -r p REPLY '*again' || exit 21
            zpty -d
        "#,
        ])
        .spawn()
        .unwrap();
    succeeds_in_time(child);
}

#[test]
fn cli_fixture_discards_parent_history_trace_and_startup_settings() {
    let home = tempdir().unwrap();
    let parent = tempdir().unwrap();
    let mut cmd = Command::new(SHELL);
    for name in [
        "HISTFILE",
        "ZETA_TRACE_KEYS",
        "FPATH",
        "ZETA_FPATH",
        "ZDOTDIR",
    ] {
        cmd.env(name, parent.path());
    }
    cmd.env("SAVEHIST", "10");
    common::isolate(&mut cmd, home.path());
    let vars: std::collections::BTreeMap<_, _> = cmd.get_envs().collect();
    for name in [
        "HISTFILE",
        "SAVEHIST",
        "ZETA_TRACE_KEYS",
        "FPATH",
        "ZETA_FPATH",
    ] {
        assert!(!vars.contains_key(std::ffi::OsStr::new(name)), "{name}");
    }
    for name in ["HOME", "ZDOTDIR", "XDG_CACHE_HOME", "LOCALAPPDATA"] {
        assert_eq!(
            vars[std::ffi::OsStr::new(name)],
            Some(home.path().as_os_str())
        );
    }
}
/// The unit tests of the search leave out where the program itself lies.
#[test]
fn functions_beside_the_program_are_loaded() {
    // The folder for temporary files may be one that others can change.
    let dir = tempfile::tempdir_in(std::env::home_dir().unwrap()).unwrap();
    let program = dir
        .path()
        .join(std::path::Path::new(SHELL).file_name().unwrap());
    fs::copy(SHELL, &program).unwrap();
    let functions = dir.path().join("functions");
    fs::create_dir(&functions).unwrap();
    let function = functions.join("is-at-least");
    fs::write(&function, "print -r -- mine $1\n").unwrap();
    #[cfg(unix)]
    for (path, mode) in [(&functions, 0o755), (&function, 0o644)] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    let mut command = Command::new(&program);
    common::isolate(&mut command, dir.path());
    command.args(["-fc", "autoload -Uz is-at-least; is-at-least 1"]);
    check(command.output().unwrap(), 0, b"mine 1\n");
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn check(out: Output, status: i32, stdout: &[u8]) {
    assert_eq!(
        out.status.code(),
        Some(status),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        stdout,
        "stderr: {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty(), "{:?}", out.stderr);
}

#[test]
fn script_parse_only_and_execution_use_the_same_source() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("script with spaces");
    fs::write(&path, b"print ran >marker\nexit 7\n").unwrap();
    let run = |args: &[&str]| {
        shell_command()
            .args(args)
            .arg(&path)
            .current_dir(tmp.path())
            .output()
            .unwrap()
    };
    check(run(&["-n"]), 0, b"");
    assert!(!tmp.path().join("marker").exists());
    check(run(&[]), 7, b"");
    assert_eq!(fs::read(tmp.path().join("marker")).unwrap(), b"ran\n");
}

#[test]
fn nested_compound_commands_fit_the_main_stack() {
    let code = r#"f() {
        if (( $1 )); then
            { while true; do eval "f $(( $1 - 1 ))"; return; done } always { : }
        else
            print bottom
        fi
    }
    f 60"#;
    let out = shell_command().args(["-f", "-c", code]).output().unwrap();
    check(out, 0, b"bottom\n");
}

/// A line that history expansion changed is shown before it runs: on the
/// terminal of the shell, or on the standard error when it has none.
#[test]
fn an_expanded_line_is_shown() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("lines");
    fs::write(&path, "PS1= PS2=\nprint a b\nprint !!\n").unwrap();
    let out = shell_command()
        .args(["-f", "-i", "+o", "zle", "+o", "promptsp", "+o", "promptcr"])
        .stdin(fs::File::open(&path).unwrap())
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"a b\nprint a b\n");
    let shown = String::from_utf8_lossy(&out.stderr);
    let terminal = if cfg!(windows) { "CONOUT$" } else { "/dev/tty" };
    let has_terminal = fs::File::options().write(true).open(terminal).is_ok();
    assert_eq!(
        shown.ends_with("print print a b\n"),
        !has_terminal,
        "{shown}"
    );
}

#[test]
fn funcnest_stops_command_script_stdin_and_sh_emulation() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("recursion");
    let code = "FUNCNEST=2; f() { f; echo lost; }; f\necho lost\n";
    fs::write(&path, code).unwrap();
    let sh = format!("emulate sh; {code}");
    for output in [
        shell_command().args(["-f", "-c", code]).output(),
        shell_command().arg("-f").arg(&path).output(),
        shell_command()
            .arg("-f")
            .stdin(fs::File::open(&path).unwrap())
            .output(),
        shell_command().args(["-f", "-c", &sh]).output(),
    ] {
        let out = output.unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&out.stderr)
                .matches("maximum nested function level reached")
                .count(),
            1
        );
    }
}

/// zsh makes the file names of an external command in its child, so only that
/// command fails.
#[test]
fn a_script_goes_on_after_a_file_pattern_without_a_match() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("script");
    let code = "ls *.nosuch\nprint next $?\n";
    fs::write(&path, code).unwrap();
    for output in [
        shell_command().args(["-f", "-c", code]).output(),
        shell_command().arg("-f").arg(&path).output(),
        shell_command()
            .arg("-f")
            .stdin(fs::File::open(&path).unwrap())
            .output(),
    ] {
        let out = output.unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(out.stdout, b"next 1\n");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.ends_with("no matches found: *.nosuch\n"), "{err}");
    }
}

#[test]
fn native_children_preserve_argv_and_descriptor_numbers() {
    let tmp = tempdir().unwrap();
    let exe = quote(SHELL);
    let child = format!(
        r#"[[ $0 = {} ]] || exit 9; print -rl -- 'two words' '' 'x"y' 'trail\' '$*' >&7"#,
        quote(&format!("-{SHELL}"))
    );
    let code = format!(
        "- {exe} -c {} 7>log && <log; {exe} -c 'exit 39'; print $?",
        quote(&child)
    );
    check(
        shell_command()
            .args(["-c", &code])
            .env_remove("ARGV0")
            .current_dir(tmp.path())
            .output()
            .unwrap(),
        0,
        b"two words\n\nx\"y\ntrail\\\n$*\n39\n",
    );
}

#[test]
fn named_descriptors_skip_live_substitution_pipes() {
    // Reserve a slot before creating the pipe, then free it to force a second
    // allocation even when the runner has no extra descriptors open.
    let setup = r#"exec {gap}>/dev/null || exit 1
    advance() {
        local x=0 previous limit=$1
        exec {gap}>&- || return 1
        repeat $limit {
            previous=$x
            exec {x}>/dev/null || return 1
            (( x <= previous || x >= limit )) && break
        }
        (( x > limit )) || {
            print -u2 "named descriptor $x failed to advance past pipe $limit"
            return 1
        }
    }"#;
    #[cfg(unix)]
    let probe = r#"f() { advance ${1:t} && cat "$1"; }; f <(print collide)"#;
    // Windows supports process substitution as an input redirect, without /dev/fd.
    #[cfg(windows)]
    let probe = r#"exec {pipe}< <(print collide)
        advance $pipe && read -r value <&$pipe && print "$value""#;
    let code = format!("{setup}\n{probe}");
    check(
        shell_command().args(["-f", "-c", &code]).output().unwrap(),
        0,
        b"collide\n",
    );
}

#[cfg(unix)]
#[test]
fn external_cat_inherits_substitution_pipes_directly_and_through_a_function() {
    for code in ["cat <(print hi)", r#"f() { cat "$1"; }; f <(print hi)"#] {
        check(
            shell_command().args(["-f", "-c", code]).output().unwrap(),
            0,
            b"hi\n",
        );
    }
}

#[cfg(unix)]
#[test]
fn later_children_see_the_original_descriptor_table() {
    if !std::path::Path::new("/proc/self/fd").is_dir() {
        return;
    }
    let dir = tempdir().unwrap();
    let code = r#"ls -1 /proc/self/fd >before
        cat <(print direct) && ls -1 /proc/self/fd >after_direct
        f() { cat "$1"; }; f <(print function) && ls -1 /proc/self/fd >after_function"#;
    check(
        shell_command()
            .args(["-f", "-c", code])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        0,
        b"direct\nfunction\n",
    );
    let before = fs::read(dir.path().join("before")).unwrap();
    assert!(!before.is_empty());
    for name in ["after_direct", "after_function"] {
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), before, "{name}");
    }
}

#[test]
fn script_literals_and_heredocs_preserve_source_bytes() {
    let dir = tempdir().unwrap();
    let script = dir.path().join("bytes.zsh");
    fs::write(
        &script,
        b"print -r -- '\xe9' $'\\xc3\\xa9'; <<'E'\n\xff\xc3\xa9\nE\n",
    )
    .unwrap();
    check(
        shell_command().arg(script).output().unwrap(),
        0,
        b"\xe9 \xc3\xa9\n\xff\xc3\xa9\n",
    );
}

#[test]
fn background_job_owns_file_substitutions_until_wait() {
    let dir = tempdir().unwrap();
    // Use the shell binary as a portable external reader. The parent opens
    // the gate only after the background launch and its expansion have returned.
    let code = r#"zeta -f -c 'repeat 10000; do [[ -e ready ]] && break; done
        print -r -- "$1" >name
        <"$1"' reader =(print bg) &
        : >ready
        wait $! || exit 1
        read -r saved <name && [[ -n $saved && ! -e $saved ]]"#;
    check(
        shell_command()
            .args(["-f", "-c", code])
            .env("PATH", std::path::Path::new(SHELL).parent().unwrap())
            .current_dir(dir.path())
            .output()
            .unwrap(),
        0,
        b"bg\n",
    );
}

#[test]
fn background_file_substitution_is_cleaned_after_the_launching_shell_exits() {
    let dir = tempdir().unwrap();
    let code = r#"zeta -f -c 'repeat 10000; do [[ -e ready ]] && break; done
        [[ -e ready ]] || { print -u2 "ready not seen: $(print -r -- *)"; exit 1 }
        print -r -- "$1" >name; <"$1"' reader =(print bg) &"#;
    let mut shell = shell_command()
        .args(["-f", "-c", code])
        .env("PATH", std::path::Path::new(SHELL).parent().unwrap())
        .current_dir(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    assert!(shell.wait().unwrap().success());
    fs::write(dir.path().join("ready"), "").unwrap();
    check(shell.wait_with_output().unwrap(), 0, b"bg\n");
    let saved = fs::read_to_string(dir.path().join("name")).unwrap();
    assert!(!saved.trim_end().is_empty());
    assert!(!std::path::Path::new(saved.trim_end()).exists());
}

#[test]
fn embedded_native_job_retains_expanded_files_without_a_worker() {
    let dir = tempdir().unwrap();
    let path = |p: &std::path::Path| quote(&p.to_string_lossy().replace('\\', "/"));
    let code = format!(
        r#"cd {}; path=({})
        zeta -f -c 'repeat 10000; do [[ -e ready ]] && break; done
            print -r -- "$1" >name; <"$1" >content' reader =(print bg) &
        : >ready
        wait $!"#,
        path(dir.path()),
        path(std::path::Path::new(SHELL).parent().unwrap())
    );
    let script = zeta_parse::parse(code.as_str()).unwrap();
    let status = zeta_exec::execute(&script, code.as_str(), "zsh").unwrap();
    assert_eq!(status.last, 0);
    assert_eq!(fs::read(dir.path().join("content")).unwrap(), b"bg\n");
    let saved = fs::read_to_string(dir.path().join("name")).unwrap();
    assert!(!std::path::Path::new(saved.trim_end()).exists());
}

#[test]
fn unsupported_arguments_fail_before_truncating_output() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("keep"), b"original").unwrap();
    let out = shell_command()
        .current_dir(dir.path())
        .args(["-c", "echo ${x:?missing value} >keep; echo lost"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing value"));
    assert_eq!(fs::read(dir.path().join("keep")).unwrap(), b"original");
}

#[test]
fn external_stages_stream_to_eof_without_retaining_neighbour_handles() {
    let exe = quote(SHELL);
    let tmp = tempdir().unwrap();
    let text = "x".repeat(256 * 1024);
    fs::write(tmp.path().join("in"), &text).unwrap();
    let code = format!("{exe} -c '<in' | {exe} -c '<&0' | {exe} -c '<&0'");
    check(
        shell_command()
            .args(["-c", &code])
            .current_dir(tmp.path())
            .output()
            .unwrap(),
        0,
        text.as_bytes(),
    );
}

#[test]
fn lookup_returns_126_and_127() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("plain.txt"), b"plain text").unwrap();
    for (name, code) in [("./missing", 127), ("./plain.txt", 126)] {
        let out = shell_command()
            .args(["-c", name])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code));
        assert!(!out.stderr.is_empty());
    }
}

#[cfg(windows)]
#[test]
fn pathext_uses_shell_cwd_and_native_executables() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::copy(SHELL, bin.join("tool.custom")).unwrap();
    check(
        shell_command()
            .args(["-c", "cd bin; tool -c 'echo found'"])
            .current_dir(dir.path())
            .env("PATH", ".")
            .env("PATHEXT", ".CUSTOM;.EXE")
            .output()
            .unwrap(),
        0,
        b"found\n",
    );
}

#[cfg(unix)]
#[test]
fn signal_death_is_reported_in_shell_status() {
    #[cfg(target_os = "linux")]
    let (script, stdout) = (
        "trap '' INT
         sh -c 'kill -INT $$; echo survived; kill -TERM $$'; echo $?
         (sh -c 'kill -INT $$; echo survived'); echo st=$?
         print x$(sh -c 'kill -INT $$; echo survived')
         sh -c 'kill -INT $$; echo pipeline' | cat
         cat < <(sh -c 'kill -INT $$; echo procsubst')",
        &b"survived\n143\nst=130\nx\npipeline\nprocsubst\n"[..],
    );
    #[cfg(not(target_os = "linux"))]
    let (script, stdout) = ("sh -c 'kill -TERM $$'; echo $?", &b"143\n"[..]);
    check(
        shell_command().args(["-c", script]).output().unwrap(),
        0,
        stdout,
    );
}

#[cfg(windows)]
#[test]
fn batch_lookup_inherits_numbered_descriptors_and_shell_environment() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(
        bin.join("helper.cmd"),
        b"@echo off\r\necho %T61VALUE% [%~1]>&5\r\nexit /b 33\r\n",
    )
    .unwrap();
    let out = shell_command()
        .args([
            "-c",
            "cd bin; for T61VALUE in first second; do helper 'two words' 5>>f; done; print $?; <f",
        ])
        .env("PATH", ".")
        .env("PATHEXT", ".CMD")
        .env("T61VALUE", "old")
        .current_dir(dir.path())
        .output()
        .unwrap();
    check(out, 0, b"33\nfirst [two words]\r\nsecond [two words]\r\n");
}

#[cfg(windows)]
#[test]
fn native_cmd_receives_ordinary_switches_and_exit_arguments() {
    check(
        shell_command()
            .args(["-c", "cmd /d /c exit 37"])
            .output()
            .unwrap(),
        37,
        b"",
    );
}

#[test]
fn exported_values_follow_the_dynamic_function_scope_into_a_nested_shell() {
    let dir = tempdir().unwrap();
    let code = r#"export T62CHILD=outer; f() { local -x T62CHILD='two words'; zeta -c 'print -r -- "$T62CHILD"; exit 41'; }; f; print $?; zeta -c 'print -r -- "$T62CHILD"'; unset T62CHILD; zeta -c 'print ${T62CHILD:-absent}'"#;
    let bin = std::path::Path::new(SHELL).parent().unwrap();
    check(
        shell_command()
            .args(["-c", code])
            .current_dir(dir.path())
            .env("PATH", bin)
            .output()
            .unwrap(),
        0,
        b"two words\n41\nouter\nabsent\n",
    );
}

#[cfg(windows)]
#[test]
fn batch_forwards_tricky_arguments_and_native_status() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("argv.zsh"),
        b"print -rl -- \"$@\"\nexit 38\n",
    )
    .unwrap();
    let paths =
        std::env::join_paths([dir.path(), std::path::Path::new(SHELL).parent().unwrap()]).unwrap();
    for ext in ["bat", "cmd"] {
        fs::write(
            dir.path().join(format!("args.{ext}")),
            b"@echo off\r\nzeta.exe argv.zsh %*\r\nexit /b %errorlevel%\r\n",
        )
        .unwrap();
        let code = format!(
            r#"args.{ext} 'two words' 'x"y' 'a&b' '%T62VALUE%' 'a^b' '' >out; print $?; <out"#
        );
        check(
            shell_command()
                .args(["-c", &code])
                .env("PATH", &paths)
                .env("T62VALUE", "expanded")
                .current_dir(dir.path())
                .output()
                .unwrap(),
            0,
            b"38\ntwo words\nx\"y\na&b\n%T62VALUE%\na^b\n\n",
        );
    }
}

#[cfg(windows)]
#[test]
fn powershell_pipes_redirects_and_returns_its_status() {
    let dir = tempdir().unwrap();
    let script = r#"print -n 'shell input' | powershell -NoProfile -Command '[Console]::Out.Write([Console]::In.ReadToEnd().ToUpperInvariant()); exit 37' >result; print $pipestatus; powershell -NoProfile -Command '[Console]::Out.Write([Console]::In.ReadToEnd()); exit 29' <result | { <&0; }; print " $pipestatus""#;
    check(
        shell_command()
            .args(["-c", script])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        0,
        b"0 37\nSHELL INPUT 29 0\n",
    );
}

#[cfg(windows)]
#[test]
fn native_exit_codes_survive_pipelines_and_the_cli() {
    check(
        shell_command()
            .args([
                "-c",
                "cmd /d /c exit 513 | true; print $pipestatus; cmd /d /c exit 514",
            ])
            .output()
            .unwrap(),
        514,
        b"513 0\n",
    );
}

#[cfg(windows)]
#[test]
fn an_unknown_command_of_any_characters_does_not_end_the_shell() {
    let output = shell_command()
        .args([
            "-fc",
            "for name in 日本 é1 🦀🦀; do $name a; command $name; ($name); x=$($name); print $?; done; print after",
        ])
        .output()
        .unwrap();
    let answer = String::from_utf8_lossy(&output.stdout);
    assert_eq!(answer, "127\n127\n127\nafter\n", "{output:?}");
    assert!(output.status.success());
}

#[cfg(windows)]
#[test]
fn cmd_by_a_path_with_slashes_and_batch_names_that_windows_shortens() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("t.bat"), b"@echo off\r\necho [%1]\r\n").unwrap();
    let output = shell_command()
        .args([
            "-fc",
            r#"
            cmd=${SystemRoot//\\//}/System32/cmd.exe
            $cmd /c echo path a; =cmd /c echo equals; $commands[cmd] /c echo table
            $cmd /d /c exit 7; print $?
            for name in ./t.bat './t.bat ' '.\t.bat.' "$PWD/t.bat"; do
                $name 'x&echo made>made.txt&'
            done
            print -l *(D)
        "#,
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let batch = "[\"x&echo made>made.txt&\"]\r\n".repeat(4);
    check(
        output,
        0,
        format!("path a\r\nequals\r\ntable\r\n7\n{batch}t.bat\n").as_bytes(),
    );
}

#[cfg(windows)]
#[test]
fn a_timed_read_sees_the_end_of_nul_at_once() {
    check(
        shell_command()
            .args([
                "-fc",
                "read -t 30 x </dev/null; print $?; read -t 30 x <NUL; print $(( SECONDS < 20 ))",
            ])
            .output()
            .unwrap(),
        0,
        b"1\n1\n",
    );
}

#[cfg(windows)]
#[test]
fn an_ended_shell_leaves_no_entry_in_the_signal_groups() {
    use std::time::{Duration, Instant};
    let ipc = tempdir().unwrap();
    let groups = ipc.path().join("signal-groups");
    let run = |script: &str| {
        let wait = "until entry=(${LIMINAL_IPC_DIR//\\\\//}/signal-groups/*/$$/$$(N)); (( $#entry )); do (( SECONDS < 20 )) || exit 9; sleep 0.01; done; ";
        shell_command()
            .env("LIMINAL_IPC_DIR", ipc.path())
            .args(["-fc", &format!("{wait}{script}")])
            .output()
            .unwrap()
    };
    let left = || -> Vec<_> {
        let scope = fs::read_dir(&groups).unwrap().next().unwrap().unwrap();
        let folders = fs::read_dir(scope.path()).unwrap();
        folders.map(|e| e.unwrap().file_name()).collect()
    };
    check(run("print hi; exit 3"), 3, b"hi\n");
    assert!(left().is_empty(), "{:?}", left());
    // A signal ends it while a subshell is registered too.
    let output = run(
        "zmodload zsh/system; outer=$$; ( : $sysparams[pid]; kill -TERM $outer; print unreachable )",
    );
    check(output, 143, b"");
    assert!(left().is_empty(), "{:?}", left());

    // What a killed shell left is taken away by a later one.
    let mut dead = Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
    let ended = dead.id().to_string();
    dead.wait().unwrap();
    let alive = std::process::id().to_string();
    let scope = fs::read_dir(&groups)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    for (group, member) in [
        (&ended, ended.as_str()),
        (&ended, "1073741825"), // a subshell
        (&alive, ended.as_str()),
        (&alive, alive.as_str()),
    ] {
        fs::create_dir_all(scope.join(group)).unwrap();
        fs::write(scope.join(group).join(member), b"").unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while left().len() > 1 && Instant::now() < deadline {
        run("sleep 0.2");
    }
    assert_eq!(left(), [alive.as_str()]);
    assert!(scope.join(&alive).join(&alive).exists());
}

#[test]
fn a_missing_script_is_named_without_its_control_characters() {
    let output = shell_command()
        .args(["-f", "no\x1b]0;such\x07file"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(127), "{output:?}");
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.ends_with(": can't open input file: no^[]0;such^Gfile\n"),
        "{message:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_failed_exec_names_the_program_without_its_control_characters() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir().unwrap();
    let program = dir.path().join("a\x1b]0;b\x07");
    fs::write(&program, b"\x7fELF\x02\x01\x01\0 no program").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let output = shell_command()
        .args(["-fc", "exec $1", "sh"])
        .arg(&program)
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("a^[]0;b^G"), "{message:?}");
    assert!(!message.contains('\x1b'), "{message:?}");
}

/// `local PATH=...` in a function makes a `PATH` that programs do not get.
/// Commands are still looked for in it, by every kind of subshell too.
#[cfg(windows)]
#[test]
fn a_folder_in_path_that_windows_cannot_have_is_passed_over() {
    let output = shell_command()
        .args(["-fc", "PATH=\"C:/a*b;$PATH\"; no-such-program"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(127));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.trim(), "zsh:1: command not found: no-such-program");
}

#[test]
fn commands_are_found_in_a_path_that_is_not_exported() {
    let dir = tempdir().unwrap();
    for (folder, says) in [("one", "first"), ("two", "second")] {
        fs::create_dir(dir.path().join(folder)).unwrap();
        #[cfg(windows)]
        fs::write(
            dir.path().join(folder).join("tool.cmd"),
            format!("@echo {says}[%PATH%]\r\n"),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let tool = dir.path().join(folder).join("tool");
            fs::write(&tool, format!("#!/bin/sh\necho \"{says}[$PATH]\"\n")).unwrap();
            fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let output = shell_command()
        .current_dir(dir.path())
        .args([
            "-fc",
            r#"
            short() { local line; while read -r line; do print -r -- "$1 ${line%%\[*}"; done }
            path=($PWD/one)
            tool | short outer
            inner() {
                local PATH=$PWD/two:$PATH
                tool | short local
                PATH=$PWD/two:$PATH
                tool | short assigned
                print -r -- "$(tool)" | short substituted
                ( tool; : ) | short subshell
                tool > file & wait $!; short background < file
                [[ $commands[tool] == */two/* ]] && print commands
                PATH=$PWD/one tool | short prefix
                tool | short again
            }
            inner
            tool | short back
            typeset +x PATH
            tool | short unexported
            [[ $(tool) != *$PWD* ]] && print absent
            hidden() { local -h PATH=$PWD/two; tool | short hidden }
            hidden
            unset PATH
            tool
            print $?
            "#,
        ])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "outer first\nlocal second\nassigned second\nsubstituted second\nsubshell second\n\
         background second\ncommands\nprefix first\nagain second\nback first\n\
         unexported first\nabsent\nhidden first\n127\n",
        "{output:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "zsh:25: command not found: tool\n"
    );
}

/// As in zsh 5.9.3. Its completion of commands declares `local -A +h commands`.
#[test]
fn a_local_table_with_plus_h_and_the_second_names_of_options() {
    let output = shell_command()
        .args([
            "-fc",
            r#"
            zmodload zsh/parameter
            here() { :; }
            shown() { local -A +h functions; print $+functions[here] $(( $#functions > 2 )) }
            hidden() { local -A functions; print $+functions[here] $#functions }
            shown; hidden; print $+functions[here]
            print ${(ok)options[(I)(braceexpand|log|stdin|trackall)]}
            setopt ignorebraces hashcmds
            typeset -A o=(${(kv)options}); print $o[braceexpand] $o[trackall]
            "#,
        ])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1 1\n0 0\n1\nbraceexpand log stdin trackall\noff on\n",
        "{output:?}"
    );
}
