// SPDX-License-Identifier: 0BSD
//! What ^C, ^Z and fg do in an interactive shell, typed at a terminal. The
//! expected text is zsh 5.9.3's: set ZETA_ORACLE_ZSH to a zsh to run the same
//! cases with it.
//!
//! A line prints `u'':p`, `N:$((1+1))` and the like, so that the text a test
//! waits for (`u:p`, `N:2`) is never the terminal's echo of the typed line.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn oracle() -> Option<OsString> {
    std::env::var_os("ZETA_ORACLE_ZSH")
}

fn shell() -> OsString {
    oracle().unwrap_or_else(|| env!("CARGO_BIN_EXE_zeta").into())
}

struct Terminal<'a> {
    input: &'a mut File,
    output: Arc<Mutex<String>>,
    #[cfg(unix)]
    home: &'a std::path::Path,
    /// The process ID of the shell.
    pid: String,
    /// The text before this place has been waited for.
    seen: usize,
}

impl Terminal<'_> {
    fn keys(&mut self, keys: &str) -> io::Result<()> {
        self.input.write_all(keys.as_bytes())
    }

    /// Press `key` when what has just printed something has the terminal: the
    /// shell gives it to a program right after its start.
    fn key(&mut self, key: &str) -> io::Result<()> {
        std::thread::sleep(Duration::from_millis(100));
        self.keys(key)
    }

    fn signal(&self, name: &str) {
        let _ = Command::new(env!("CARGO_BIN_EXE_zeta"))
            .args(["-fc", &format!("kill -{name} {}", self.pid)])
            .status();
    }

    fn line(&mut self, line: &str) -> io::Result<()> {
        self.keys(line)?;
        self.keys("\r")
    }

    /// Wait for `text` and return what came before it.
    fn until(&mut self, text: &str) -> io::Result<String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            {
                let output = self.output.lock().unwrap();
                if let Some(at) = output[self.seen..].find(text) {
                    let before = output[self.seen..self.seen + at].to_owned();
                    self.seen += at + text.len();
                    return Ok(before);
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::other(format!("no {text:?} in {output:?}")));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Type `line`, press `key` once it has printed `u:p`, and return what is
    /// printed from there up to the status of the line, asked for at the next
    /// prompt: the key and what it interrupts may discard waiting input.
    fn press(&mut self, line: &str, key: &str) -> io::Result<String> {
        self.line(line)?;
        self.until("u:p")?;
        self.key(key)?;
        let mut text = self.until("R> ")?;
        text.push_str(&self.status()?);
        Ok(text)
    }

    fn status(&mut self) -> io::Result<String> {
        self.line("print -r -- s''t=$?.")?;
        let mut text = self.until("st=")?;
        text.push_str("st=");
        text.push_str(&self.until(".")?);
        Ok(text)
    }
}

fn session(options: &[&str], drive: impl FnOnce(&mut Terminal) -> io::Result<()>) {
    try_session(options, drive).unwrap();
}

/// Run an interactive shell at a terminal of its own, below a new folder. It
/// is an error if the shell ends with another status than 0.
fn try_session(
    options: &[&str],
    drive: impl FnOnce(&mut Terminal) -> io::Result<()>,
) -> io::Result<()> {
    let home = tempfile::tempdir().unwrap();
    let mut args = vec![OsStr::new("-f"), OsStr::new("-i")];
    args.extend(options.iter().map(OsStr::new));
    let path = home.path().as_os_str();
    zeta_exec::drive_pty_with_args(
        &shell(),
        &args,
        home.path(),
        &[
            ("HOME", Some(path)),
            ("ZDOTDIR", Some(path)),
            ("HISTFILE", None),
            ("SHELL_UNDER_TEST", Some(&shell())),
            ("TERM", Some(OsStr::new("xterm"))),
            #[cfg(unix)]
            ("PATH", Some(OsStr::new("/usr/bin:/bin"))),
        ],
        |mut reader, input| {
            let output = Arc::new(Mutex::new(String::new()));
            let written = Arc::clone(&output);
            std::thread::spawn(move || {
                let mut bytes = [0; 4096];
                // Linux returns EIO at slave close.
                while let Ok(length @ 1..) = reader.read(&mut bytes) {
                    let text = String::from_utf8_lossy(&bytes[..length]);
                    written.lock().unwrap().push_str(&text);
                }
            });
            let mut terminal = Terminal {
                input,
                output,
                #[cfg(unix)]
                home: home.path(),
                pid: String::new(),
                seen: 0,
            };
            terminal.line("PS1='R''> '; print -r -- p''id=$$.")?;
            terminal.until("pid=")?;
            terminal.pid = terminal.until(".")?;
            let result = drive(&mut terminal);
            if result.is_ok() {
                // The shell can have ended already.
                let _ = terminal.line("exit 0");
            } else {
                // A shell that ^C did not reach would not leave by itself.
                terminal.signal("KILL");
            }
            result
        },
    )
}

/// ^C ends the whole line: nothing behind the interrupted command runs.
fn assert_ended(line: &str) {
    session(&[], |terminal| {
        let text = terminal.press(line, "\x03")?;
        assert!(!text.contains("N:2"), "{line}: {text:?}");
        // Where the signal meets a builtin the status of zsh varies.
        assert!(
            oracle().is_some() || text.ends_with("st=130"),
            "{line}: {text:?}"
        );
        Ok(())
    });
}

#[test]
fn an_interrupt_ends_a_subshell_and_the_line_around_it() {
    for line in [
        "(print u'':p; while :; do :; done; print N:$((1+1))); print N:$((1+1))",
        "((print u'':p; while :; do :; done); print N:$((1+1))) || print N:$((1+1))",
        "(print u'':p; read x; print N:$((1+1))); print N:$((1+1))",
        "f() { (print u'':p; while :; do :; done); print N:$((1+1)) }; f; print N:$((1+1))",
        "f() { $SHELL_UNDER_TEST -fc 'print u\"\":p; while :; do :; done'; print N:$((1+1)) }; \
         f; print N:$((1+1))",
        "($SHELL_UNDER_TEST -fc 'print u\"\":p; while :; do :; done'; print N:$((1+1))); \
         print N:$((1+1))",
    ] {
        assert_ended(line);
    }
}

#[test]
fn a_subshell_answers_an_interrupt_with_its_own_trap() {
    session(&[], |terminal| {
        let text = terminal.press(
            "(trap 'print T:$((1+1)); go=1' INT; print u'':p; \
             while [[ -z $go ]]; do :; done; print N:$((1+1))); print M:$((1+1))",
            "\x03",
        )?;
        let place = |word| {
            text.find(word)
                .unwrap_or_else(|| panic!("{word}: {text:?}"))
        };
        assert!(place("T:2") < place("N:2") && place("N:2") < place("M:2"));
        assert!(text.ends_with("st=0"), "{text:?}");
        terminal.line("(trap '' INT; print u'':p; read x; print N:$x.); print M:$((1+1))")?;
        terminal.until("u:p")?;
        terminal.key("\x03")?;
        std::thread::sleep(Duration::from_millis(300));
        terminal.line("5")?;
        terminal.until("N:5.")?;
        terminal.until("M:2")?;
        Ok(())
    });
}

#[test]
fn a_subshell_does_not_call_the_trap_function_of_the_shell() {
    session(&[], |terminal| {
        terminal.line("TRAPINT() { print T:$((1+1)); return 0 }")?;
        let text = terminal.press(
            "(print u'':p; while :; do :; done; print N:$((1+1)))",
            "\x03",
        )?;
        assert_eq!(text.matches("T:2").count(), 1, "{text:?}");
        assert!(!text.contains("N:2"), "{text:?}");
        Ok(())
    });
}

#[test]
fn an_interrupt_ends_a_substitution_and_a_loop() {
    for line in [
        "x=$(print -u2 u'':p; while :; do :; done); print N:$((1+1))",
        "print N:$((1+1))$(print -u2 u'':p; while :; do :; done)",
        "print u'':p; while :; do :; done",
        "print u'':p; while read x; do :; done; print N:$((1+1))",
        "print u'':p; for ((;;)); do :; done; print N:$((1+1))",
    ] {
        assert_ended(line);
    }
}

#[test]
fn an_interrupt_ends_builtins_that_wait() {
    if oracle().is_none() {
        // zsh 5.9.3 has no sleep builtin.
        assert_ended("zmodload zsh/sleep; print u'':p; sleep 60; print N:$((1+1))");
        assert_ended("zmodload zsh/sleep; (print u'':p; sleep 60; print N:$((1+1)))");
        session(&[], |terminal| {
            let text = terminal.press(
                "zmodload zsh/sleep; trap 'print T:$((1+1))' INT; print u'':p; sleep 60",
                "\x03",
            )?;
            assert!(text.contains("T:2") && text.ends_with("st=1"), "{text:?}");
            Ok(())
        });
    }
    assert_ended("select x in u'':p; do :; done; print N:$((1+1))");
    assert_ended("zmodload zsh/system; print u'':p; sysread -t 60 x; print N:$((1+1))");
    assert_ended("zmodload zsh/zselect; (print u'':p; zselect -t 6000; print N:$((1+1)))");
}

#[test]
fn an_always_block_sees_and_can_clear_an_interrupt() {
    session(&[], |terminal| {
        let text = terminal.press(
            "{ print u'':p; while :; do :; done } always \
             { print A:$TRY_BLOCK_INTERRUPT }; print N:$((1+1))",
            "\x03",
        )?;
        assert!(text.contains("A:1") && !text.contains("N:2"), "{text:?}");
        assert!(!text.ends_with("st=0"), "{text:?}");
        let text = terminal.press(
            "{ print u'':p; while :; do :; done } always \
             { TRY_BLOCK_INTERRUPT=0 }; print N:$((1+1))",
            "\x03",
        )?;
        assert!(text.contains("N:2") && text.ends_with("st=0"), "{text:?}");
        Ok(())
    });
}

#[test]
fn an_interrupt_counts_as_an_error_for_errexit() {
    let result = try_session(&["-e"], |terminal| {
        terminal.line("$SHELL_UNDER_TEST -fc 'print u\"\":p; while :; do :; done'")?;
        terminal.until("u:p")?;
        terminal.key("\x03")?;
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    });
    assert_eq!(
        result.unwrap_err().to_string(),
        "shell exited with status 130"
    );
}

#[test]
fn the_line_after_an_interrupted_hook_runs() {
    the_line_after_a_hook(&[]);
    #[cfg(unix)]
    the_line_after_a_hook(&["+Z"]);
}

fn the_line_after_a_hook(options: &[&str]) {
    session(options, |terminal| {
        terminal.line("precmd() { print u'':p; while [[ -z $go ]]; do :; done; go= }")?;
        for _ in 0..2 {
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            terminal.until("R> ")?;
            terminal.line("print O:$((1+1))")?;
            terminal.until("O:2")?;
        }
        terminal.until("u:p")?;
        terminal.key("\x03")?;
        terminal.until("R> ")?;
        terminal.line("unfunction precmd; zmodload zsh/sched")?;
        terminal.line("sched +00:00:00 'print u\"\":p; while :; do :; done'")?;
        terminal.until("u:p")?;
        terminal.key("\x03")?;
        terminal.until("R> ")?;
        terminal.line("print P:$((1+1))")?;
        terminal.until("P:2")?;
        // ^C in this one takes the command back as well.
        terminal.line("preexec() { unfunction preexec; print u'':p; while :; do :; done }")?;
        terminal.line("print N:$((1+1))")?;
        terminal.until("u:p")?;
        terminal.key("\x03")?;
        assert!(!terminal.status()?.contains("N:2"));
        Ok(())
    });
}

#[test]
fn the_line_after_an_interrupted_one_runs() {
    session(&[], |terminal| {
        terminal.line("TRAPINT() { print T:$((1+1)); return 1 }")?;
        terminal.line("print r''eady")?;
        terminal.until("ready")?;
        terminal.keys("ab''c")?;
        terminal.until("ab''c")?;
        terminal.key("\x03")?;
        terminal.until("T:2")?;
        terminal.line("print O:$((1+1))")?;
        terminal.until("O:2")?;
        Ok(())
    });
}

#[cfg(unix)]
mod jobs {
    use super::*;

    const SLEEP: &str = "/bin/sh -c 'echo u\"\":p; exec sleep 60'";

    /// A command that waits for the file `go`.
    const WAIT: &str = "/bin/sh -c 'echo u\"\":p; until [ -e go ]; do sleep 0.05; done'";

    /// Reports whether these signals are ignored.
    const HIT: &str = "/bin/sh -c 'for s in HUP TERM USR1 PIPE INT; \
                       do kill -$s $$; done; echo safe'";

    impl Terminal<'_> {
        fn go(&self) -> io::Result<()> {
            std::fs::write(self.home.join("go"), "")
        }
    }

    fn run(script: &str) -> String {
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(shell())
            .args(["-fc", script])
            .current_dir(home.path())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn an_interrupted_job_ends_the_line() {
        for line in [
            format!("{SLEEP}; print N:$((1+1))"),
            format!("{SLEEP} || print N:$((1+1))"),
            format!("! {SLEEP}; print N:$((1+1))"),
            format!("while :; do {SLEEP}; done; print N:$((1+1))"),
            format!("f() {{ {SLEEP}; print N:$((1+1)) }}; f; print N:$((1+1))"),
            format!("{SLEEP} | /bin/cat; print N:$((1+1))"),
            format!("({SLEEP}; print N:$((1+1))); print N:$((1+1))"),
            format!("({SLEEP}); print N:$((1+1))"),
        ] {
            assert_ended(&line);
        }
        session(&[], |terminal| {
            // The first process of a pipeline decides, whatever the status is.
            let line = format!("{SLEEP} | /bin/sh -c 'trap : INT; cat; cat; exit 0'");
            let text = terminal.press(&format!("{line}; print N:$((1+1))"), "\x03")?;
            assert!(!text.contains("N:2"), "{text:?}");
            let text = terminal.press(&format!("{SLEEP}; print N:$((1+1))"), "\x1c")?;
            assert!(
                !text.contains("N:2") && text.ends_with("st=131"),
                "{text:?}"
            );
            Ok(())
        });
    }

    #[test]
    fn an_interrupted_job_runs_the_trap() {
        session(&[], |terminal| {
            let line = format!("trap 'print T:$((1+1))' INT; {SLEEP}; print N:$((1+1))");
            let text = terminal.press(&line, "\x03")?;
            assert!(text.contains("T:2"), "{text:?}");
            Ok(())
        });
    }

    #[test]
    fn an_interrupted_job_ends_the_line_of_fg() {
        session(&[], |terminal| {
            terminal.line(&format!("{SLEEP} &"))?;
            terminal.until("u:p")?;
            terminal.line("print f''g; fg; print N:$((1+1))")?;
            terminal.until("fg")?;
            terminal.until("sleep")?;
            std::thread::sleep(Duration::from_millis(300));
            terminal.key("\x03")?;
            let text = terminal.status()?;
            assert!(
                !text.contains("N:2") && text.ends_with("st=130"),
                "{text:?}"
            );
            Ok(())
        });
    }

    #[test]
    fn a_job_that_survives_an_interrupt_leaves_the_line_alone() {
        session(&[], |terminal| {
            let job = "/bin/sh -c 'x=; trap x=1 INT; echo u\"\":p; \
                       until [ $x ]; do sleep 0.05; done; exit 5'";
            // The last command takes the place of its subshell.
            for line in [format!("({job})"), format!("( ({job}) )")] {
                let line = format!("{line}; print M:$?; print N:$((1+1))");
                let text = terminal.press(&line, "\x03")?;
                assert!(text.contains("M:5") && text.contains("N:2"), "{text:?}");
            }
            Ok(())
        });
    }

    #[test]
    fn a_subshell_is_suspended_and_continued_as_a_job() {
        for options in [&[][..], &["+Z"]] {
            session(options, |terminal| {
                let line = format!("({WAIT}; print N:$((1+1)); exit 7)");
                let text = terminal.press(&line, "\x1a")?;
                assert!(text.contains("suspended"), "{text:?}");
                assert!(text.ends_with("st=148"), "{text:?}");
                assert!(!text.contains("N:2"), "{text:?}");
                terminal.go()?;
                terminal.line("fg")?;
                terminal.until("N:2")?;
                assert!(terminal.status()?.ends_with("st=7"));
                Ok(())
            });
        }
    }

    #[test]
    fn a_subshell_is_a_job_while_the_editor_looks_through_path() {
        session(&[], |terminal| {
            terminal.line("dots=; repeat 50 { path+=(/usr/bin$dots); dots+=/../bin }")?;
            let text = terminal.press(&format!("({WAIT}; exit 7)"), "\x1a")?;
            assert!(text.contains("suspended"), "{text:?}");
            terminal.go()?;
            terminal.line("fg")?;
            assert!(terminal.status()?.ends_with("st=7"));
            Ok(())
        });
    }

    #[test]
    fn a_subshell_in_the_shell_itself_goes_on_after_a_stop() {
        if oracle().is_some() {
            // zsh suspends it.
            return;
        }
        // Two outputs keep this subshell inside the shell's own process. The
        // system stops no process of a session's first shell, so use another.
        session(&[], |terminal| {
            terminal.line("export PS1; print u'':p; $SHELL_UNDER_TEST -f -i")?;
            terminal.until("u:p")?;
            terminal.until("R> ")?;
            terminal.line("(/bin/sh -c 'echo u\"\":p; read x; echo N:$x.' >/dev/tty) >one >two")?;
            terminal.until("u:p")?;
            terminal.key("\x1a")?;
            std::thread::sleep(Duration::from_millis(300));
            terminal.line("5")?;
            terminal.until("N:5.")?;
            terminal.line(&format!("({SLEEP} >/dev/tty) >one >two; print N:$((1+1))"))?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            let text = terminal.status()?;
            assert!(
                !text.contains("N:2") && text.ends_with("st=130"),
                "{text:?}"
            );
            terminal.line("exit 0")
        });
    }

    #[test]
    fn fg_gives_a_background_job_the_terminal_as_the_shell_found_it() {
        session(&[], |terminal| {
            let job = WAIT.replace("; done'", "; done; stty -a; echo e\"\"nd'");
            terminal.line(&format!("{job} &"))?;
            terminal.until("u:p")?;
            terminal.line("print f''g; fg")?;
            terminal.until("fg")?;
            // zsh does not name such a job.
            terminal.until("running")?;
            terminal.go()?;
            let modes = terminal.until("end")?;
            let modes: Vec<_> = modes.split_whitespace().collect();
            for mode in ["isig", "icanon", "echo", "icrnl", "opost"] {
                assert!(modes.contains(&mode), "{mode}: {modes:?}");
            }
            Ok(())
        });
    }

    #[test]
    fn a_trapped_signal_does_not_end_fg() {
        session(&[], |terminal| {
            terminal.line("TRAPUSR1() { print U:$((1+1)) }")?;
            terminal.line(&format!("{WAIT} &"))?;
            terminal.until("u:p")?;
            terminal.line("(sleep 0.6; kill -USR1 $$) &!")?;
            terminal.line("print f''g; fg; print N:$((1+1))")?;
            terminal.until("until")?;
            std::thread::sleep(Duration::from_millis(1000));
            assert!(!terminal.output.lock().unwrap().contains("N:2"));
            terminal.go()?;
            terminal.until("N:2")?;
            assert!(terminal.output.lock().unwrap().contains("U:2"));
            Ok(())
        });
    }

    #[test]
    fn the_line_after_a_trap_that_fails_runs() {
        session(&[], |terminal| {
            terminal.line("TRAPUSR1() { print T:$((1+1)); return 1 }")?;
            // The trap ends the line that is being typed, and that alone.
            terminal.line("print r''eady")?;
            terminal.until("ready")?;
            terminal.keys("ab''c")?;
            terminal.until("ab''c")?;
            terminal.signal("USR1");
            terminal.until("T:2")?;
            terminal.line("print O:$((1+1))")?;
            terminal.until("O:2")?;
            Ok(())
        });
    }

    #[test]
    fn a_trap_that_fails_does_not_take_the_next_line() {
        if oracle().is_some() {
            // Without the editor zsh loses that line.
            return;
        }
        session(&["+Z"], |terminal| {
            terminal.line("TRAPUSR1() { print T:$((1+1)); return 1 }")?;
            terminal.line("print r''eady")?;
            terminal.until("ready")?;
            terminal.until("R> ")?;
            terminal.signal("USR1");
            terminal.line("print O:$((1+1))")?;
            terminal.until("T:2")?;
            terminal.until("O:2")?;
            Ok(())
        });
    }

    #[test]
    fn a_killed_program_does_not_leave_its_terminal_modes() {
        const SHOW: &str = "/bin/sh -c 'stty -a; echo e\"\"nd'";
        session(&[], |terminal| {
            terminal.line("/bin/sh -c 'stty -echo -icanon -isig tostop; kill -KILL $$'")?;
            terminal.line(SHOW)?;
            terminal.until("speed")?;
            let modes = terminal.until("end")?;
            assert!(modes.contains(" echo ") && modes.contains(" icanon "));
            if oracle().is_none() {
                // zsh resets those two only.
                assert!(
                    !modes.contains("-isig") && modes.contains("-tostop"),
                    "{modes}"
                );
            }
            if oracle().is_none() {
                terminal
                    .line("/bin/sh -c 'echo u\"\":p; kill -STOP $$; stty tostop; kill -KILL $$'")?;
                terminal.until("u:p")?;
                terminal.line("fg")?;
                terminal.line(SHOW)?;
                terminal.until("speed")?;
                assert!(terminal.until("end")?.contains("-tostop"));
            }
            // One that ended keeps them, but for those the shell needs.
            terminal.line("/bin/sh -c 'stty -echo -icanon tostop'")?;
            terminal.line(SHOW)?;
            terminal.until("speed")?;
            let modes = terminal.until("end")?;
            for mode in [" echo ", " icanon ", " tostop"] {
                assert!(modes.contains(mode), "{mode}: {modes:?}");
            }
            Ok(())
        });
    }

    #[test]
    fn an_ignored_signal_is_ignored_by_commands_too() {
        let ignore = "trap '' HUP TERM USR1 PIPE INT";
        for (script, expected) in [
            ("{HIT}", "safe"),
            ("{HIT} | cat", "safe"),
            ("{ {HIT} } | cat", "safe"),
            ("f() { {HIT} }; f | cat", "safe"),
            ("print x | { {HIT} }", "safe"),
            // Src/exec.c, entersubsh: a subshell has the signals reset.
            ("({HIT})", ""),
            ("( { {HIT} } | cat )", ""),
            ("{HIT} & wait", ""),
            ("{ {HIT} } & wait", ""),
            ("cat <({HIT})", ""),
            ("cat =({HIT})", ""),
            ("print a$({HIT})", "a"),
            (
                "setopt posixtraps; ({HIT}); print $({HIT}); {HIT} & wait",
                "safe\nsafe\nsafe",
            ),
        ] {
            let output = run(&format!("{ignore}; {}", script.replace("{HIT}", HIT)));
            assert_eq!(output.trim_end(), expected, "{script}");
        }
        // Inherited by the shell, and passed on.
        for (script, expected) in [
            ("{HIT}", "safe"),
            ("{ {HIT} } | cat", "safe"),
            ("({HIT}); print end", "end"),
            ("print a$({HIT})", "a"),
            ("cat <({HIT}); print end", "end"),
        ] {
            let output = Command::new("/bin/sh")
                .args(["-c", &format!("{ignore}; exec \"$0\" -fc \"$1\"")])
                .arg(shell())
                .arg(script.replace("{HIT}", HIT))
                .output()
                .unwrap();
            let output = String::from_utf8_lossy(&output.stdout);
            assert_eq!(output.trim_end(), expected, "inherited: {script}");
        }
        // A fault's signal can be ignored, too, though never handled.
        assert_eq!(
            run("exec 2>&1; f() { setopt localtraps; trap - SEGV }; trap '' SEGV; f; print end"),
            "end\n"
        );
        // With job control the stages of a pipeline start in another way.
        session(&[], |terminal| {
            terminal.line("trap '' USR1")?;
            terminal
                .line("{ /bin/sh -c 'kill -USR1 $$; echo s\"\"afe' } | cat; print M:$((1+1))")?;
            assert!(terminal.until("M:2")?.contains("safe"));
            Ok(())
        });
        // A signal with a trap of its own is not ignored.
        assert_eq!(run(&format!("trap : USR1; {HIT}; print end")), "end\n");
    }

    #[test]
    fn a_trapped_signal_leaves_a_timed_sysread_waiting() {
        assert_eq!(
            run("zmodload zsh/system; trap 'print trap' USR1; \
                 /bin/sh -c 'sleep 0.3; kill -USR1 '$$'; sleep 0.3; echo hi' | \
                 sysread -t 20 x; print $? $x"),
            "trap\n0 hi\n\n"
        );
    }
}
