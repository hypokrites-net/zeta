//! A closed terminal ends the shell as `exit` does: the history is saved, the
//! last hooks run and no job stays behind. Answers of zsh 5.9.3.
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

const SETUP: &str = "PS1='%% '; unsetopt promptsp; HISTFILE=$ZDOTDIR/hist SAVEHIST=100\n\
    zshexit() { print hook $? >>$ZDOTDIR/log }; trap 'print trap >>$ZDOTDIR/log' EXIT\n";

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Type a line at a terminal, wait for the file `ready` and close the
/// terminal. Returns the folder of the shell once the shell is gone.
fn close_after(rc: &str, line: &str, status: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join(".zshrc"), format!("{SETUP}{rc}\n")).unwrap();
    let result = zeta_exec::drive_pty_with_args(
        OsStr::new(env!("CARGO_BIN_EXE_zeta")),
        &[OsStr::new("-di")],
        home.path(),
        &[
            ("HOME", Some(home.path().as_os_str())),
            ("ZDOTDIR", Some(home.path().as_os_str())),
            ("TERM", Some(OsStr::new("xterm"))),
            ("ZETA", Some(OsStr::new(env!("CARGO_BIN_EXE_zeta")))),
        ],
        |mut output, input| {
            let (close, closed) = std::sync::mpsc::channel::<()>();
            let reader = std::thread::spawn(move || {
                let mut bytes = [0; 4096];
                // Linux returns EIO at slave close.
                while closed.try_recv().is_err() && matches!(output.read(&mut bytes), Ok(1..)) {}
            });
            input.write_all(line.as_bytes())?;
            wait_for("line", || home.path().join("ready").exists());
            // The shell may need a moment to come back to the prompt.
            std::thread::sleep(Duration::from_millis(300));
            if cfg!(unix) {
                // The terminal hangs up when both ends of its driver are shut.
                let _ = close.send(());
                // The shell may have ended by itself.
                let _ = input.write_all(b" ");
                reader.join().unwrap();
            }
            *input = File::open(if cfg!(unix) { "/dev/null" } else { "NUL" })?;
            Ok(())
        },
    );
    assert_ended(result, status);
    home
}

fn assert_ended(result: io::Result<()>, status: &str) {
    let error = result.expect_err("a hangup is no success").to_string();
    assert_eq!(error, format!("shell exited with status {status}"));
}

fn text(home: &Path, name: &str) -> String {
    fs::read_to_string(home.join(name)).unwrap_or_default()
}

#[test]
fn a_closed_terminal_saves_the_history_and_runs_the_last_hooks() {
    let line = "print one >ready\r";
    let home = close_after("", line, "1");
    assert_eq!(text(home.path(), "hist"), "print one >ready\n");
    assert_eq!(text(home.path(), "log"), "trap\nhook 1\n");
}

/// A program that would run for a minute.
const LONG: &str = "$ZETA -fc 'zmodload zsh/zselect; print $$ >ready; zselect -t 6000'";

#[test]
fn a_closed_terminal_ends_a_shell_that_waits() {
    for line in [
        // The builtin read, the prompt without the editor, a program.
        "print one >ready; read x",
        "unsetopt zle; print one >ready",
        LONG,
        &format!("{LONG} | $ZETA -fc 'read x'"),
        &format!("x=$({LONG})"),
        // Builtins that wait in a subshell, forked or in the shell's process.
        "( zmodload zsh/zselect; print one >ready; zselect -t 6000; print never >>log )",
        // The terminal is closed after its next output.
        "( zmodload zsh/zselect; print one >ready; zselect -t 100; print -u2 x; \
         zselect -t 6000; print never >>log ) >a >b",
        // Windows ends the program first, and the next command may still run.
        &format!(
            "( {LONG}; {} )",
            if cfg!(unix) { "print never >>log" } else { ":" }
        ),
    ] {
        let home = close_after("", &format!("{line}\r"), "1");
        assert_eq!(text(home.path(), "hist"), format!("{line}\n"));
        assert_eq!(text(home.path(), "log"), "trap\nhook 1\n", "{line}");
        #[cfg(target_os = "linux")]
        if line.contains("ZETA") {
            assert_gone(text(home.path(), "ready").trim());
        }
    }
}

#[cfg(target_os = "linux")]
fn assert_gone(pid: &str) {
    pid.parse::<u32>().unwrap();
    wait_for("end of the job", || {
        fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| stat.contains(") Z "))
    });
}

/// Without the editor the system reads the line, and half of one is typed.
#[test]
fn a_closed_terminal_ends_a_shell_in_the_middle_of_a_line() {
    let home = close_after("unsetopt zle", "print one >ready\rprint tw", "1");
    assert_eq!(text(home.path(), "hist"), "print one >ready\n");
    assert_eq!(text(home.path(), "log"), "trap\nhook 1\n");
}

/// Jobs in the background get HUP too, unless NO_HUP is set or the shell
/// handles HUP itself.
#[cfg(target_os = "linux")]
#[test]
fn a_closed_terminal_ends_the_jobs_in_the_background() {
    let home = close_after("", &format!("{LONG} &\r"), "1");
    assert_gone(text(home.path(), "ready").trim());
}

/// The last hook goes on without the terminal, one command after the other.
#[cfg(unix)]
#[test]
fn the_last_hook_waits_for_its_programs_without_a_terminal() {
    let rc = "zshexit() { /bin/sh -c 'sleep 1; echo program' >>$ZDOTDIR/log; print hook >>$ZDOTDIR/log }";
    let home = close_after(rc, "print one >ready\r", "1");
    assert_eq!(text(home.path(), "log"), "trap\nprogram\nhook\n");
}

/// HUP that a trap takes does not end the shell, one without a trap does.
#[cfg(unix)]
#[test]
fn hup_is_a_signal_that_can_be_trapped() {
    let line = "trap 'print hup >>log' HUP; print one >ready\r";
    let home = close_after("", line, "1");
    assert_eq!(text(home.path(), "log"), "hup\ntrap\nhook 1\n");
    assert_eq!(text(home.path(), "hist"), line.replace('\r', "\n"));

    let line = "trap 'exit 4' HUP; print one >ready; kill -HUP $$; print never >>log\r";
    let home = close_after("", line, "4");
    assert!(!text(home.path(), "log").contains("never"));

    let line = "print one >ready; kill -HUP $$; print never >>log\r";
    let home = close_after("", line, "1");
    assert_eq!(text(home.path(), "log"), "trap\nhook 1\n");
    assert_eq!(text(home.path(), "hist"), line.replace('\r', "\n"));
}
