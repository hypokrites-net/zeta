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
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

fn oracle() -> Option<OsString> {
    std::env::var_os("ZETA_ORACLE_ZSH")
}

fn shell() -> OsString {
    oracle().unwrap_or_else(|| env!("CARGO_BIN_EXE_zeta").into())
}

fn signal(pid: &str, name: &str) {
    let _ = Command::new(env!("CARGO_BIN_EXE_zeta"))
        .args(["-fc", &format!("kill -{name} {pid}")])
        .status();
}

struct Terminal<'a> {
    input: &'a mut File,
    output: Arc<Mutex<String>>,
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
        signal(&self.pid, name);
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
    // It hangs up when the shell has gone.
    let (_running, gone) = mpsc::channel::<()>();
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
                // One that stays, for a job that is left or because it hangs,
                // would be waited for without end.
                let pid = terminal.pid.clone();
                std::thread::spawn(move || {
                    if gone.recv_timeout(Duration::from_secs(20))
                        == Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        signal(&pid, "KILL");
                    }
                });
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

/// What runs while a line is edited.
mod editor {
    use super::*;

    const LOOP: &str = "print u'':p; while :; do :; done; print N:$((1+1))";

    fn quoted(text: &str) -> String {
        format!("'{}'", text.replace('\'', "'\\''"))
    }

    impl Terminal<'_> {
        /// Bind `^T` to a widget that is this function.
        fn widget(&mut self, body: &str) -> io::Result<()> {
            self.line(&format!("w() {{ {body} }}; zle -N w; bindkey ^T w"))
        }

        /// Type `text` at a new prompt and leave it there.
        fn typed(&mut self, text: &str) -> io::Result<()> {
            self.line("print r''eady")?;
            self.until("ready")?;
            self.until("R> ")?;
            self.keys(text)?;
            self.until(text)?;
            Ok(())
        }

        /// Interrupt what has printed `u:p`, and return what is printed up to
        /// the next prompt, with the status that is found there.
        fn interrupt(&mut self) -> io::Result<String> {
            self.until("u:p")?;
            self.key("\x03")?;
            let mut text = self.until("R> ")?;
            text.push_str(&self.status()?);
            Ok(text)
        }

        fn runs_the_next_line(&mut self) -> io::Result<()> {
            self.line("print O:$((1+1))")?;
            self.until("O:2").map(drop)
        }
    }

    #[test]
    fn an_interrupt_ends_a_widget_and_the_line() {
        let program =
            "$SHELL_UNDER_TEST -fc 'print u\"\":p; while :; do :; done'; print N:$((1+1))";
        let mut bodies = vec![
            LOOP,
            program,
            "print u'':p; read -k x; print N:$((1+1))",
            "print u'':p; zselect -t 6000; print N:$((1+1))",
            "x=$(print -u2 u'':p; while :; do :; done); print N:$((1+1))",
            "(print u'':p; while :; do :; done); print N:$((1+1))",
            "zle v; print N:$((1+1))",
            "print u'':p; zle read-command; print N:$((1+1))",
        ];
        if oracle().is_none() {
            // zsh 5.9.3 has no sleep builtin.
            bodies.push("print u'':p; sleep 60; print N:$((1+1))");
        }
        session(&[], |terminal| {
            terminal.line("zmodload zsh/zselect; zmodload zsh/sleep 2>/dev/null")?;
            terminal.line(&format!("v() {{ {LOOP} }}; zle -N v"))?;
            for body in bodies {
                terminal.widget(body)?;
                terminal.typed("print Q:$((1+1))")?;
                terminal.keys("\x14")?;
                let text = terminal.interrupt()?;
                assert!(
                    !text.contains("N:2") && !text.contains("Q:2") && text.ends_with("st=1"),
                    "{body}: {text:?}"
                );
                // Nor does the widget complain.
                assert!(!text.contains("w:"), "{body}: {text:?}");
                terminal.line("print A:$ZLE_LINE_ABORTED.")?;
                terminal.until("A:print Q:$((1+1)).")?;
            }
            Ok(())
        });
    }

    #[test]
    fn a_widget_that_cleans_up_goes_on_after_an_interrupt() {
        session(&[], |terminal| {
            terminal.widget(
                "{ print u'':p; while :; do :; done } always { TRY_BLOCK_INTERRUPT=0 }; \
                 LBUFFER+=2",
            )?;
            terminal.typed("print Q:")?;
            terminal.keys("\x14")?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            terminal.key("\r")?;
            terminal.until("Q:2")?;
            // A recursive edit ends with the status 1.
            terminal.widget("print u'':p; zle recursive-edit; LBUFFER+=$((1+$?))")?;
            terminal.typed("print P:")?;
            terminal.keys("\x14")?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            terminal.key("\r")?;
            terminal.until("P:2")?;
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_ends_the_hooks_of_a_line() {
        session(&[], |terminal| {
            terminal.line(&format!(
                "zle-line-pre-redraw() {{ [[ $BUFFER == *Q ]] || return; {LOOP} }}; \
                 zle-line-finish() {{ [[ $BUFFER == *F ]] || return; {LOOP} }}; \
                 zle-line-init() {{ (( $+I )) || return; unset I; {LOOP} }}; \
                 zle -N zle-line-pre-redraw; zle -N zle-line-finish; zle -N zle-line-init"
            ))?;
            terminal.typed("print N:$((1+1)) ")?;
            terminal.keys("Q")?;
            let text = terminal.interrupt()?;
            assert!(!text.contains("N:2") && text.ends_with("st=1"), "{text:?}");
            terminal.typed("print N:$((1+1)) ")?;
            terminal.keys("F\r")?;
            let text = terminal.interrupt()?;
            assert!(!text.contains("N:2") && text.ends_with("st=1"), "{text:?}");
            // The line that is interrupted has no end of its own.
            terminal.typed("print N:$((1+1)) F")?;
            terminal.key("\x03")?;
            let text = terminal.until("R> ")?;
            assert!(!text.contains("u:p"), "{text:?}");
            terminal.line("I=")?;
            let text = terminal.interrupt()?;
            assert!(!text.contains("N:2") && text.ends_with("st=1"), "{text:?}");
            terminal.runs_the_next_line()
        });
    }

    #[test]
    fn hooks_leave_the_status_alone() {
        session(&[], |terminal| {
            terminal.line("zle-line-init() { return 3 }; zle -N zle-line-init")?;
            assert!(terminal.status()?.ends_with("st=0"));
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_ends_the_handler_of_a_descriptor() {
        session(&[], |terminal| {
            terminal.line(&format!("h() {{ zle -F $1; {LOOP} }}"))?;
            terminal.line("exec {fd}< <(while [[ ! -e go && -e $HOME ]]; do :; done; print x)")?;
            terminal.line("zle -F $fd h")?;
            terminal.typed("print Q:$((1+1))")?;
            std::fs::write(terminal.home.join("go"), "")?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            // zsh notices at the next key.
            terminal.key("\r")?;
            let text = terminal.status()?;
            assert!(!text.contains("N:2") && !text.contains("Q:2"), "{text:?}");
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_ends_a_scheduled_command_and_the_line() {
        session(&[], |terminal| {
            terminal.line("zmodload zsh/sched")?;
            terminal.line(&format!("h() {{ {LOOP} }}; sched +2 h"))?;
            terminal.typed("print Q:$((1+1))")?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            // zsh notices at the next key.
            terminal.key("\r")?;
            let text = terminal.status()?;
            assert!(!text.contains("N:2") && !text.contains("Q:2"), "{text:?}");
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_ends_a_completion_and_leaves_the_line() {
        session(&[], |terminal| {
            terminal.line(&format!(
                "c() {{ compadd abc abd; {LOOP} }}; zle -C cc complete-word c; bindkey ^T cc"
            ))?;
            terminal.typed("print Q:$((1+1)) a")?;
            terminal.keys("\x14")?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            terminal.key("z\r")?;
            // Nothing of the matches found so far is inserted.
            let text = terminal.until("Q:2 az")?;
            assert!(!text.contains("N:2"), "{text:?}");
            // So does a widget that called it.
            terminal.widget("zle cc; LBUFFER+=.$(( $? != 0 )).")?;
            terminal.typed("print P:$((1+1)) a")?;
            terminal.keys("\x14")?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            terminal.key("\r")?;
            terminal.until("P:2 a.1.")?;
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_ends_a_search_and_leaves_the_line() {
        session(&[], |terminal| {
            let searches = [("\x12rea", "bck-i-search:"), ("\x1bxund", "execute:")];
            for (number, (keys, prompt)) in searches.iter().enumerate() {
                let text = format!("print Q{number}:$((1+1))");
                terminal.typed(&text)?;
                terminal.keys(keys)?;
                terminal.until(prompt)?;
                terminal.key("\x03")?;
                terminal.key("\r")?;
                terminal.until(&format!("Q{number}:2"))?;
            }
            Ok(())
        });
    }

    #[test]
    fn a_trap_that_succeeds_keeps_the_text() {
        session(&[], |terminal| {
            for trap in [
                "trap 'print T:$((1+1))' INT",
                "TRAPINT() { print T:$((1+1)) }",
            ] {
                terminal.line(trap)?;
                terminal.typed("print Q:")?;
                terminal.key("\x03")?;
                terminal.until("T:2")?;
                terminal.key("2\r")?;
                terminal.until("Q:2")?;
            }
            terminal.line("trap - INT; trap '' INT")?;
            terminal.typed("print P:")?;
            terminal.key("\x03")?;
            terminal.key("2\r")?;
            terminal.until("P:2")?;
            // The line is drawn again below what the trap prints.
            terminal.line("trap - INT; TRAPINT() { zle -I; print T:$((1+1)) }")?;
            terminal.typed("print Q:")?;
            terminal.key("\x03")?;
            terminal.until("T:2")?;
            terminal.until("R> print Q:")?;
            terminal.key("2\r")?;
            terminal.until("Q:2")?;
            // One that fails ends the line, and tells the status.
            terminal.line("TRAPINT() { return 5 }")?;
            terminal.typed("print N:$((1+1))")?;
            terminal.key("\x03")?;
            let mut text = terminal.until("R> ")?;
            text.push_str(&terminal.status()?);
            assert!(!text.contains("N:2") && text.ends_with("st=5"), "{text:?}");
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_ends_vared_and_the_line_around_it() {
        session(&[], |terminal| {
            terminal.line("v=foo; vared v; print N:$((1+1))")?;
            terminal.until("foo")?;
            terminal.until("foo")?;
            terminal.keys("bar")?;
            terminal.until("bar")?;
            terminal.key("\x03")?;
            let mut text = terminal.until("R> ")?;
            text.push_str(&terminal.status()?);
            assert!(
                !text.contains("N:2") && text.ends_with("st=130"),
                "{text:?}"
            );
            terminal.line("print A:$v:$ZLE_VARED_ABORTED.")?;
            terminal.until("A:foo:foobar.")?;
            // So does the key that breaks off, but that is no failure.
            terminal.line("v=foo; vared v; print N:$((1+1))")?;
            terminal.until("foo")?;
            terminal.until("foo")?;
            terminal.key("\x07")?;
            let mut text = terminal.until("R> ")?;
            text.push_str(&terminal.status()?);
            assert!(!text.contains("N:2") && text.ends_with("st=0"), "{text:?}");
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_ends_what_a_prompt_runs() {
        session(&[], |terminal| {
            // Each substitution is a process, so the file tells the next one.
            terminal.line("setopt promptsubst; f() { [[ -e go ]] && return; : >go; print -u2 u'':p; while :; do :; done }")?;
            terminal.line("PS1='$(f)S''> '")?;
            terminal.until("u:p")?;
            terminal.key("\x03")?;
            // No line had begun that it could end.
            let text = terminal.status()?;
            assert!(text.ends_with("st=0"), "{text:?}");
            terminal.line("print A:${ZLE_LINE_ABORTED-none}.")?;
            terminal.until("A:none.")?;
            terminal.runs_the_next_line()
        });
    }

    #[test]
    fn an_interrupt_ends_a_trap_and_the_line() {
        session(&[], |terminal| {
            terminal.line("TRAPUSR1() { eval $body; print N:$((1+1)) }")?;
            for body in [
                "print u'':p; while :; do :; done",
                "print u'':p; read x",
                "(print u'':p; while :; do :; done)",
            ] {
                terminal.line(&format!("body={}", quoted(body)))?;
                terminal.typed("print Q:$((1+1))")?;
                terminal.signal("USR1");
                let mut text = terminal.interrupt()?;
                terminal.line("kill -USR1 $$; print Q:$((1+1))")?;
                text.push_str(&terminal.interrupt()?);
                assert!(
                    !text.contains("N:2") && !text.contains("Q:2"),
                    "{body}: {text:?}"
                );
                assert_eq!(text.matches("st=1").count(), 2, "{body}: {text:?}");
            }
            terminal.line(&format!("f() {{ trap {} EXIT }}", quoted(LOOP)))?;
            terminal.line("f; print Q:$((1+1))")?;
            let text = terminal.interrupt()?;
            assert!(!text.contains("Q:2") && text.ends_with("st=1"), "{text:?}");
            if oracle().is_none() {
                // An INT trap waits until the other one has run. In zsh it does
                // not wait, and ends what the other one waits for.
                terminal
                    .line("body='print u\"\":p; s=$SECONDS; while ((SECONDS-s<2)); do :; done'")?;
                for trap in [
                    "trap 'print I:$((1+1))' INT",
                    "TRAPINT() { print I:$((1+1)) }",
                ] {
                    terminal.line(&format!("{trap}; kill -USR1 $$"))?;
                    terminal.until("u:p")?;
                    terminal.key("\x03")?;
                    let text = terminal.until("I:2")?;
                    assert!(text.contains("N:2"), "{trap}: {text:?}");
                    terminal.status()?;
                }
                terminal.line("body='print u\"\":p; sleep 1 & wait $!; print W:$?.'")?;
                terminal.line("kill -USR1 $$")?;
                terminal.until("u:p")?;
                terminal.key("\x03")?;
                terminal.until("W:")?;
                assert_ne!(terminal.until(".")?, "130");
                terminal.until("I:2")?;
            }
            Ok(())
        });
    }

    #[test]
    fn an_interrupt_does_not_keep_a_shell_from_its_exit() {
        for exit in [
            "builtin exit 0",
            "f() { builtin exit 0 }; f",
            "f() { trap $t EXIT; builtin exit 0 }; f",
        ] {
            session(&[], |terminal| {
                // So the end of the session does not end the shell.
                terminal.line("exit() { }")?;
                terminal.line(&format!("t={}", quoted(LOOP)))?;
                if !exit.contains("trap") {
                    terminal.line("trap $t EXIT")?;
                }
                terminal.line(exit)?;
                terminal.until("u:p")?;
                terminal.key("\x03")
            });
        }
    }

    #[test]
    fn a_paste_and_a_held_key_arrive_whole() {
        session(&[], |terminal| {
            let held = "x".repeat(1500);
            for (before, after) in [("", ""), ("\x1b[200~", "\x1b[201~")] {
                terminal.line("print r''eady")?;
                terminal.until("ready")?;
                terminal.until("R> ")?;
                terminal.keys(&format!("print L:${{#:-{before}{held}{after}}}.\r"))?;
                terminal.until("L:1500.")?;
            }
            Ok(())
        });
    }

    #[test]
    fn a_line_typed_right_behind_an_interrupt_arrives_whole() {
        if oracle().is_some() {
            // zsh loses the first key.
            return;
        }
        session(&[], |terminal| {
            for number in 0..20 {
                terminal.typed("print N:$((1+1))")?;
                terminal.keys("\x03")?;
                terminal.line(&format!("print O{number}:$((1+1))"))?;
                let text = terminal.until(&format!("O{number}:2"))?;
                assert!(!text.contains("N:2"), "{text:?}");
            }
            Ok(())
        });
    }

    #[test]
    #[cfg(unix)]
    fn an_interrupt_does_not_make_commands_of_a_paste() {
        if oracle().is_some() {
            // zsh runs the lines that arrive after the key.
            return;
        }
        for setup in ["", "p() { zle .bracketed-paste }; zle -N bracketed-paste p"] {
            session(&[], |terminal| {
                terminal.line(setup)?;
                terminal.typed("")?;
                terminal.keys("\x1b[200~print A")?;
                terminal.key("\x03")?;
                terminal.key("\rprint N:$((1+1))\r\x1b[201~")?;
                terminal.key("\x03")?;
                terminal.line("print O:$((1+1))")?;
                let text = terminal.until("O:2")?;
                assert!(!text.contains("N:2"), "{text:?}");
                Ok(())
            });
        }
    }

    #[test]
    fn an_interrupt_at_the_prompt_leaves_jobs_alone() {
        session(&[], |terminal| {
            let job = "while [[ ! -e go && -e $HOME ]]; do :; done; print D:$((1+1))";
            terminal.line(&format!("$SHELL_UNDER_TEST -fc '{job}' &"))?;
            terminal.line(&format!("exec {{fd}}< <({job})"))?;
            terminal.typed("print N:$((1+1))")?;
            terminal.key("\x03")?;
            terminal.until("R> ")?;
            std::fs::write(terminal.home.join("go"), "")?;
            terminal.until("D:2")?;
            terminal.line("read -u $fd x; print E:$x.")?;
            terminal.until("E:D:2.")?;
            // A shell with a running job would not leave at once.
            terminal.line("wait; print W:$((1+1))")?;
            terminal.until("W:2")?;
            Ok(())
        });
    }

    #[test]
    #[cfg(windows)]
    fn a_widget_bound_to_the_interrupt_key_runs() {
        // No setting of the console gives the key to a widget, as stty does.
        session(&[], |terminal| {
            terminal.line("w() { LBUFFER+=2 }; zle -N w; bindkey ^C w")?;
            terminal.typed("print Q:")?;
            terminal.key("\x03")?;
            terminal.key("\r")?;
            terminal.until("Q:2")?;
            Ok(())
        });
    }

    #[test]
    #[cfg(unix)]
    fn stty_decides_which_key_interrupts() {
        session(&[], |terminal| {
            terminal.line("w() { LBUFFER+=2 }; zle -N w; bindkey ^C w ^B w")?;
            for (setting, interrupt, key) in [
                ("intr ^C", "\x03", "\x02"),
                ("intr undef", "", "\x03"),
                ("intr ^B", "\x02", "\x03"),
                ("intr ^C -isig", "", "\x03"),
            ] {
                terminal.line(&format!("stty {setting}"))?;
                terminal.typed("print Q:")?;
                terminal.key(key)?;
                terminal.key("\r")?;
                terminal.until("Q:2")?;
                if !interrupt.is_empty() {
                    terminal.typed("print N:$((1+1))")?;
                    terminal.key(interrupt)?;
                    let text = terminal.until("R> ")?;
                    assert!(!text.contains("N:2"), "{setting}: {text:?}");
                }
            }
            // Without a signal the key means nothing by itself.
            terminal.line("bindkey -r ^C")?;
            terminal.typed("print P:")?;
            terminal.key("\x03")?;
            terminal.key("2\r")?;
            terminal.until("P:2")?;
            // Quoted, it is text.
            terminal.typed("print -r -- ${#:-a")?;
            terminal.key("\x16\x03")?;
            terminal.key("b}.\r")?;
            terminal.until("3.")?;
            // The keys that would stop or quit a program are free.
            terminal.line("stty isig; bindkey $'\\x1a' w $'\\x1c' w")?;
            for key in ["\x1a", "\x1c"] {
                terminal.typed("print S:")?;
                terminal.key(key)?;
                terminal.key("\r")?;
                terminal.until("S:2")?;
            }
            Ok(())
        });
    }

    #[test]
    #[cfg(unix)]
    fn a_program_that_stops_in_a_widget_leaves_the_editor_running() {
        session(&[], |terminal| {
            // In the editor ^Z is a key.
            terminal.widget("print u'':p; /bin/sh -c 'sleep 0.4'; LBUFFER+=$((1+1))")?;
            terminal.typed("print P:")?;
            terminal.keys("\x14")?;
            terminal.until("u:p")?;
            terminal.key("\x1a")?;
            std::thread::sleep(Duration::from_millis(600));
            terminal.key("\r")?;
            terminal.until("P:2")?;
            terminal.line("jobs; print J:$((1+1))")?;
            let text = terminal.until("J:2")?;
            assert!(!text.contains("suspended"), "{text:?}");
            terminal.line("m() { zle -M m:$((1+1)) }; zle -N m; bindkey ^B m")?;
            // One that ends with other modes does not leave the editor deaf.
            terminal.widget("print u'':p; stty icanon echo </dev/tty; LBUFFER+=$((1+1))")?;
            terminal.typed("print R:")?;
            terminal.keys("\x14")?;
            terminal.until("u:p")?;
            terminal.key("\r")?;
            terminal.until("R:2")?;
            for stop in [
                "stty icanon echo susp ^Z </dev/tty; echo u\"\":p; sleep 60",
                "stty icanon echo </dev/tty; echo u\"\":p; kill -STOP $$; exit 3",
            ] {
                terminal.widget(&format!("/bin/sh -c '{stop}'; LBUFFER+=$((1+1))"))?;
                terminal.typed("print Q:")?;
                terminal.keys("\x14")?;
                terminal.until("u:p")?;
                terminal.key("\x1a")?;
                std::thread::sleep(Duration::from_millis(300));
                // The editor reads keys one by one again, and shows them.
                terminal.key("\x02")?;
                terminal.until("m:2")?;
                terminal.key("\x1b[Dx\x7f\x05\r")?;
                terminal.until("Q:2")?;
                terminal.line("jobs")?;
                terminal.until("suspended")?;
                terminal.line("kill -KILL %1; wait 2>/dev/null; print K:$((1+1))")?;
                terminal.until("K:2")?;
            }
            Ok(())
        });
    }
}

#[cfg(unix)]
mod jobs {
    use super::*;

    const SLEEP: &str = "/bin/sh -c 'echo u\"\":p; exec sleep 60'";

    /// A command that waits for the file `go`, as long as the test runs.
    const WAIT: &str = "/bin/sh -c 'echo u\"\":p; until [ -e go -o ! -e ~ ]; do sleep 0.05; done'";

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
    fn a_signal_from_a_subshell_reaches_the_trap_that_runs() {
        let script = "trap 'print A; (kill -USR2 $$); print B' USR1; trap 'print C' USR2; \
                      kill -USR1 $$; print D";
        assert_eq!(run(script), "A\nC\nB\nD\n");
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

/// A program that is killed while it takes single keys leaves the terminal so.
/// On Windows some programs do it when they end as they should.
#[test]
fn a_command_reads_lines_again_after_a_program_that_took_single_keys() {
    session(&[], |terminal| {
        // The inner shell ends while its line editor has the terminal.
        std::fs::write(
            terminal.home.join(".zshrc"),
            "zle-line-init() { kill -9 $$ }; zle -N zle-line-init\n",
        )?;
        for _ in 0..2 {
            terminal.line("$SHELL_UNDER_TEST -i; print -r -- S:$?.")?;
            terminal.until("S:137.")?;
            terminal.line("print u'':p; read x; print -r -- \"<$x>\"")?;
            terminal.until("u:p")?;
            terminal.key("abc\r")?;
            terminal.until("<abc>")?;
        }
        Ok(())
    });
}

#[test]
fn an_interrupt_answers_the_question_of_rm() {
    session(&[], |terminal| {
        terminal.line("print -n >one; rm *; print N:$((1+1))")?;
        terminal.until("[yn]? ")?;
        terminal.key("\x03")?;
        assert!(!terminal.until("R> ")?.contains("N:2"));
        terminal.line("print -r -- L:$(print *)")?;
        terminal.until("L:one")?;
        Ok(())
    });
}

/// CORRECT asks about a word that names nothing. The history and preexec get
/// the line as it is after the answer.
#[test]
fn one_key_answers_the_question_of_correct() {
    session(&[], |terminal| {
        terminal.line(
            "setopt correct histignorespace; SPROMPT='%R for %r? '; \
             preexec() { print -r -- \"P<$1>\" }; print u'':p",
        )?;
        terminal.until("u:p")?;
        let ask = |terminal: &mut Terminal, line: &str, key: &str| {
            terminal.until("R> ")?;
            terminal.line(line)?;
            terminal.until("prnit for print? ")?;
            terminal.key(key)
        };
        ask(terminal, "prnit A:$((1+1))", "y")?;
        terminal.until("P<print A:$((1+1))>")?;
        terminal.until("A:2")?;
        // A key that is no answer rings. Enter is a no.
        ask(terminal, "prnit B", "")?;
        terminal.until("\x07")?;
        terminal.key("x")?;
        terminal.until("\x07")?;
        terminal.key("\r")?;
        terminal.until("P<prnit B>")?;
        terminal.until("command not found: prnit")?;
        // The line is kept and does not run.
        ask(terminal, "prnit C", "a")?;
        assert!(!terminal.until("R> ")?.contains("P<"));
        // The line is dropped.
        terminal.line("prnit D")?;
        terminal.until("prnit for print? ")?;
        terminal.key("\x03")?;
        assert!(!terminal.until("R> ")?.contains("P<"));
        terminal.line(" print -r -- s''t=$?.")?;
        terminal.until("st=130.")?;
        // The line comes back with what was corrected before.
        ask(terminal, "prnit E; prnit F", "y")?;
        terminal.until("prnit for print? ")?;
        terminal.key("e")?;
        terminal.until("R> ")?;
        terminal.key("\r")?;
        terminal.until("prnit for print? ")?;
        terminal.key("y")?;
        terminal.until("P<print E; print F>")?;
        terminal.until("R> ")?;
        terminal.line(" fc -ln 3")?;
        terminal.until("print A:$((1+1))\r\nprnit B\r\nprnit C\r\nprint E; print F\r\n")?;
        Ok(())
    });
}

#[test]
fn the_history_hook_gets_the_line_after_the_question_of_correct() {
    session(&[], |terminal| {
        terminal.line(
            "setopt correct; SPROMPT='%R for %r? '; \
             zshaddhistory() { print -r -- \"H<${(qqqq)1}>\" }; print u'':p",
        )?;
        terminal.until("u:p")?;
        for (line, keys, hook) in [
            ("prnit A", "y", r"print A\n"),
            ("prnit B; prnit C", "yn", r"print B; prnit C\n"),
            ("prnit D", "a", r"prnit D\n"),
            // ^C gives what was read, and the history does not keep one word.
            ("prnit E; prnit F", "y\x03", "print E; prnit"),
            ("prnit G", "\x03", "prnit"),
            // The history does not keep a line that comes back.
            ("prnit I; prnit J", "ye", r"print I; prnit J\n"),
        ] {
            terminal.until("R> ")?;
            terminal.line(line)?;
            for key in keys.chars() {
                let text = terminal.until("prnit for print? ")?;
                assert!(!text.contains("H<"), "{line}: {text:?}");
                terminal.key(&key.to_string())?;
            }
            terminal.until(&format!("H<$'{hook}'>"))?;
        }
        terminal.until("R> ")?;
        terminal.key("\x15")?;
        terminal.line("fc -ln 3")?;
        terminal.until("print A\r\nprint B; prnit C\r\nprnit D\r\nprint E; prnit\r\n")?;
        assert!(!terminal.until("R> ")?.contains("pr"));
        Ok(())
    });
}

#[test]
fn the_question_of_correct_follows_its_parameters() {
    session(&[], |terminal| {
        terminal.line(
            "setopt correct_all; alias go='print A' ga='print B;'; print -n >nowhere; \
             SPROMPT='%%R${:-+}%R%(?.-.+)%r? '; print u'':p",
        )?;
        terminal.until("u:p")?;
        // Where an alias stands before the word it is still found in the line.
        terminal.line("go xprnit; ga prnit 2 nowhere")?;
        terminal.until("%R${:-+}prnit-print? ")?;
        terminal.key("Y")?;
        terminal.until("B\r\n2 nowhere\r\n")?;
        terminal.line("fc -ln -1; setopt promptsubst")?;
        terminal.until("go xprnit; ga print 2 nowhere")?;
        terminal.line("print nowhree")?;
        terminal.until("%R+nowhree-nowhere? ")?;
        terminal.key("y")?;
        terminal.until("nowhere\r\n")?;
        // The second word has moved, and the text in quotes is not it.
        terminal.line("prin 'prnit C'; prnit D")?;
        terminal.until("%R+prin-print? ")?;
        terminal.key("y")?;
        terminal.until("%R+prnit-print? ")?;
        terminal.key("y")?;
        terminal.until("D\r\n")?;
        terminal.line("fc -ln -1")?;
        terminal.until("print 'prnit C'; print D")?;
        // Names that must not be offered, and a name of one letter.
        terminal.line("CORRECT_IGNORE='pr*' CORRECT_IGNORE_FILE='n*'; path=(); a() { : }")?;
        terminal.line("prnit nowhree; b; print u'':p")?;
        let text = terminal.until("u:p")?;
        assert!(!text.contains("? \x07"), "{text:?}");
        Ok(())
    });
}

#[test]
fn vared_edits_in_a_command_string_at_a_terminal() {
    session(&[], |terminal| {
        terminal.line("$SHELL_UNDER_TEST -fc 'v=abc; vared -p \"Q? \" v; print -r \"<$v>\"'")?;
        terminal.until("Q? abc")?;
        terminal.key("X\r")?;
        terminal.until("<abcX>")?;
        // A function there, with a positional parameter.
        terminal.line("$SHELL_UNDER_TEST -fc 'f() { vared 1; print -r \"<$1>\" }; f two'")?;
        terminal.until("\n")?;
        terminal.until("two")?;
        terminal.key("Y\r")?;
        terminal.until("<twoY>")?;
        Ok(())
    });
}

/// Who types on without reading the question has not answered it.
#[test]
fn a_line_typed_ahead_does_not_answer_the_question_of_correct() {
    session(&[], |terminal| {
        terminal.line("setopt correct; SPROMPT='%R for %r? '; print u'':p; read x")?;
        terminal.until("u:p")?;
        terminal.key("\rprnit A\ryes=N:; print $yes$((1+1))\r")?;
        let text = terminal.until("N:2")?;
        assert!(!text.contains("prnit for print? "), "{text:?}");
        assert!(text.contains("command not found: prnit"), "{text:?}");
        Ok(())
    });
}
