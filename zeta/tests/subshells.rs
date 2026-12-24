//! Subshells, jobs and the end of both against zsh 5.9.3.
//!
//! `subshells_5_9_3.txt` holds what that release answered to each script, run as
//! `zsh -fc "$SETUP$SCRIPT" zsh` in an empty directory. `### SCRIPT` starts a
//! case, `+++ ` goes on with the script, `= N` is its status (128 and the number
//! for a signal), `1|` and `2|` are lines of its output and of its errors.
//! `@unix` marks a case that needs processes as Unix has them, `@tty` one that
//! needs a terminal too, `@interactive` one that ran there with `-i`, and `@file`
//! one that ran there as the file `s`. PID stands for a process number. To record
//! a case again, run it in zsh 5.9.3; never take zeta's own answer.
mod common;

use std::{
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

const SETUP: &str = "zmodload zsh/zselect zsh/system; ";

struct Case {
    script: String,
    unix: bool,
    /// The options for a run in a terminal.
    tty: Option<&'static str>,
    answer: (i32, String, String),
}

fn cases() -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for line in include_str!("subshells_5_9_3.txt").lines() {
        if let Some(script) = line.strip_prefix("### ") {
            cases.push(Case {
                script: script.to_owned(),
                unix: false,
                tty: None,
                answer: Default::default(),
            });
            continue;
        }
        let case = cases.last_mut().unwrap();
        if let Some(text) = line.strip_prefix("+++ ") {
            case.script += &format!("\n{text}");
        } else if let Some(status) = line.strip_prefix("= ") {
            case.answer.0 = status.parse().unwrap();
        } else if let Some(text) = line.strip_prefix("1|") {
            case.answer.1 += &format!("{text}\n");
        } else if let Some(text) = line.strip_prefix("2|") {
            case.answer.2 += &format!("{text}\n");
        } else {
            case.tty = match line {
                "@tty" => Some("-fc \"$1\" zsh"),
                "@interactive" => Some("-fic \"$1\" zsh"),
                "@file" => Some("-f s"),
                _ => None,
            };
            case.unix = true;
        }
    }
    cases
}

/// PID for the number in `[1] 99`, `pid 99 is` and `:99=`.
fn nameless(text: &str) -> String {
    let mut out = String::new();
    for line in text.replace('\r', "").lines() {
        let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let mut line = line.to_owned();
        if let Some((job, pid)) = line.split_once("] ")
            && job.starts_with('[')
            && number(pid)
        {
            line = format!("{job}] PID");
        }
        for (before, after) in [("pid ", " is"), (":", "=")] {
            if let Some((start, rest)) = line.split_once(before)
                && let Some((pid, end)) = rest.split_once(after)
                && number(pid)
            {
                line = format!("{start}{before}PID{after}{end}");
            }
        }
        out += &line;
        out.push('\n');
    }
    out
}

fn answer(case: &Case) -> (i32, String, String) {
    let home = tempfile::tempdir().unwrap();
    let script = format!("{SETUP}{}", case.script);
    #[cfg(unix)]
    if let Some(options) = case.tty {
        return in_terminal(&script, options, home.path());
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
    common::isolate(&mut command, home.path());
    let child = command
        .current_dir(home.path())
        .env("LIMINAL_IPC_DIR", home.path())
        .env("LC_ALL", "C.UTF-8")
        .args(["-fc", &script, "zsh"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The output ends with the last process that a script leaves behind.
    let (send, ended) = mpsc::channel();
    std::thread::spawn(move || send.send(child.wait_with_output()));
    let output = ended
        .recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("still running: {}", case.script))
        .unwrap();
    let status = output.status.code();
    #[cfg(unix)]
    let status = status
        .or_else(|| std::os::unix::process::ExitStatusExt::signal(&output.status).map(|n| 128 + n));
    (
        status.unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// The same with a terminal to control, and the two streams in files.
#[cfg(unix)]
fn in_terminal(script: &str, options: &str, home: &std::path::Path) -> (i32, String, String) {
    use std::{ffi::OsStr, io::Read};
    let path = Some(home.as_os_str());
    std::fs::write(home.join("s"), format!("{script}\n")).unwrap();
    let start = format!("exec \"$0\" {options} >out 2>err");
    let result = zeta_exec::drive_pty_with_args(
        OsStr::new("/bin/sh"),
        &[
            OsStr::new("-c"),
            OsStr::new(&start),
            OsStr::new(env!("CARGO_BIN_EXE_zeta")),
            OsStr::new(script),
        ],
        home,
        &[
            ("HOME", path),
            ("ZDOTDIR", path),
            ("XDG_CACHE_HOME", path),
            ("LIMINAL_IPC_DIR", path),
            ("LC_ALL", Some(OsStr::new("C.UTF-8"))),
        ],
        |mut terminal, _| {
            std::thread::spawn(move || {
                let mut bytes = [0; 4096];
                while let Ok(1..) = terminal.read(&mut bytes) {}
            });
            Ok(())
        },
    );
    let status = result.map_or_else(
        |error| {
            let error = error.to_string();
            let status = error.strip_prefix("shell exited with status ");
            status.unwrap_or(&error).parse().expect(&error)
        },
        |()| 0,
    );
    let read = |name| std::fs::read_to_string(home.join(name)).unwrap();
    (status, read("out"), read("err"))
}

#[test]
fn subshells_answer_as_zsh_5_9_3() {
    let cases = cases();
    assert!(cases.len() > 200);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..5 {
            scope.spawn(|| {
                while let Some(case) =
                    cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    if case.unix && !cfg!(unix) {
                        continue;
                    }
                    let (status, out, err) = answer(case);
                    let got = (status, nameless(&out), nameless(&err));
                    if got != case.answer {
                        wrong.lock().unwrap().push(format!(
                            "{}\n  zsh  {:?}\n  zeta {got:?}",
                            case.script, case.answer
                        ));
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(
        wrong.is_empty(),
        "{} differ\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Without a terminal a script has no jobs to end, whatever it has set. zsh
/// refuses the option there and goes on in the same way.
#[cfg(target_os = "linux")]
#[test]
fn a_script_without_a_terminal_leaves_its_jobs_alone() {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new("setsid");
    common::isolate(&mut command, home.path());
    let output = command
        .current_dir(home.path())
        .args(["-w", env!("CARGO_BIN_EXE_zeta"), "-fc"])
        .arg("setopt monitor; { sleep 0.3; print late >&2 } & exit 3")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "late\n");
}
