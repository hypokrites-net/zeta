//! Builtins against zsh 5.9.3: `builtins_5_9_3.txt` holds what that release
//! answered to each line, run as `TERM=xterm zsh -fc LINE` in an empty
//! directory. The lines start no process and read no terminal.
//!
//! In the table `### LINE` starts a case, `= N` is its status, `1|` and `2|`
//! are lines of its output and of its errors. `@unix` marks a case whose
//! answer depends on the system. To record a case again, run the line in
//! zsh 5.9.3; never take zeta's own answer.
//!
//! `scripts_5_9_3.txt` holds whole scripts in the same form, found with
//! `tools/compare-scripts.py`: `+++ ` goes on with the script, `1\` or `2\`
//! says that the last line has no newline, `@setup` puts `SETUP` before the
//! script, and `@history` puts `SETUP` and `HISTORY` before it.

use crate::{platform, runtime_from_environment};
use std::fs::File;
use std::io::{Read, Seek};
use std::{path::Path, sync::Arc};

const SETUP: &str = r#"v=foo e= sp="p q" i=3 pt='f*'; a=(b "c d" a); typeset -A h=(k val)
f() { print "f $# $1"; return 2 }
"#;
const HISTORY: &str = r#"HISTSIZE=50 SAVEHIST=50; print -s 'echo one two'; print -s 'print a b c'; print -s -- 'ls -l /usr/lib/x.y'; print -s 'echo "q r" z'
"#;

pub(super) struct Case {
    source: String,
    unix: bool,
    status: i32,
    out: String,
    err: String,
}

pub(super) fn cases(table: &str) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for line in table.lines() {
        if let Some(source) = line.strip_prefix("### ") {
            cases.push(Case {
                source: source.to_owned(),
                unix: false,
                status: 0,
                out: String::new(),
                err: String::new(),
            });
        } else if let Some(case) = cases.last_mut() {
            if let Some(text) = line.strip_prefix("+++ ") {
                case.source.push('\n');
                case.source.push_str(text);
            } else if line == "1\\" {
                case.out.pop();
            } else if line == "2\\" {
                case.err.pop();
            } else if line == "@setup" {
                case.source.insert_str(0, SETUP);
            } else if line == "@history" {
                case.source.insert_str(0, &format!("{SETUP}{HISTORY}"));
            } else if let Some(text) = line.strip_prefix("1|") {
                case.out.push_str(text);
                case.out.push('\n');
            } else if let Some(text) = line.strip_prefix("2|") {
                case.err.push_str(text);
                case.err.push('\n');
            } else if line == "@unix" {
                case.unix = true;
            } else if let Some(status) = line.strip_prefix("= ") {
                case.status = status.parse().unwrap();
            }
        }
    }
    cases
}

#[test]
fn builtins_answer_as_zsh_5_9_3() {
    let cases = cases(include_str!("builtins_5_9_3.txt"));
    assert!(cases.len() > 250);
    check(&cases, |source, dir| {
        let (status, out, err) = crate::tests::eval_at(source, dir);
        (status.last, out, err)
    });
}

#[test]
fn scripts_answer_as_zsh_5_9_3() {
    let cases = cases(include_str!("scripts_5_9_3.txt"));
    assert!(cases.len() > 150);
    check(&cases, command_string);
}

/// `read -q` tells a time that ran out from another answer than `y`.
#[test]
fn read_without_an_answer_in_time_has_status_two() {
    let dir = tempfile::tempdir().unwrap();
    let (input, _open) = platform::pipe().unwrap();
    let source = "read -u0 -qt 0; print $?; read -u0 -t 0; print $?";
    let answer = command_string_from(source, dir.path(), input);
    assert_eq!(answer, (0, "2\n1\n".into(), String::new()));
}

/// Runs `source` as `zsh -fc` does.
pub(super) fn command_string(source: &str, dir: &Path) -> (i32, String, String) {
    command_string_from(source, dir, crate::tests::tempfile().unwrap())
}

fn command_string_from(source: &str, dir: &Path, input: File) -> (i32, String, String) {
    let mut fds: platform::Descriptors = (1..3)
        .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
        .collect();
    fds.insert(0, Some(Arc::new(input)));
    let mut env = platform::Environment::default();
    for (name, value) in [
        ("ZETA_NO_CACHE", "1"),
        ("TERM", "xterm"),
        ("PATH", "lookup"),
        ("HOME", "/h"),
        ("LC_ALL", "C.UTF-8"),
    ] {
        env.set(name, value.as_ref());
    }
    let mut state = runtime_from_environment("zsh", dir.to_owned(), &[], env);
    let status = crate::session::run_command(source, "zsh", &mut state, fds.clone());
    let read = |fd| {
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    (status, read(1), read(2))
}

pub(super) fn check(cases: &[Case], run: impl Fn(&str, &Path) -> (i32, String, String)) {
    let mut wrong = Vec::new();
    for case in cases {
        if case.unix && cfg!(windows) {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = run(&case.source, dir.path());
        // `sched 25:00` is one o'clock tomorrow, and the record has the day it was made.
        let undated = |text: &str| match text.split_once("  1:00:00 x") {
            Some((before, after)) if case.source.contains("sched 25:00") => {
                let day = before.len() - "Wed Dec 23".len();
                format!("{}DAY{after}", &before[..day])
            }
            _ => text.to_owned(),
        };
        // The system's words keep their capital, as zsh has them since 55277.
        if (status, undated(&out)) != (case.status, undated(&case.out))
            || !err.eq_ignore_ascii_case(&case.err)
        {
            wrong.push(format!(
                "### {}\nzsh  {} {:?} {:?}\nzeta {} {out:?} {err:?}",
                case.source, case.status, case.out, case.err, status
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}
