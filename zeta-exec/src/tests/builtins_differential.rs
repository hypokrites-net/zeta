//! Builtins against zsh 5.9.3: `builtins_5_9_3.txt` holds what that release
//! answered to each line, run as `TERM=xterm zsh -fc LINE` in an empty
//! directory. The lines start no process and read no terminal.
//!
//! In the table `### LINE` starts a case, `= N` is its status, `1|` and `2|`
//! are lines of its output and of its errors. `@unix` marks a case whose
//! answer depends on the system. To record a case again, run the line in
//! zsh 5.9.3; never take zeta's own answer.

struct Case<'a> {
    source: &'a str,
    unix: bool,
    status: i32,
    out: String,
    err: String,
}

fn cases(table: &str) -> Vec<Case<'_>> {
    let mut cases: Vec<Case<'_>> = Vec::new();
    for line in table.lines() {
        if let Some(source) = line.strip_prefix("### ") {
            cases.push(Case {
                source,
                unix: false,
                status: 0,
                out: String::new(),
                err: String::new(),
            });
        } else if let Some(case) = cases.last_mut() {
            if let Some(text) = line.strip_prefix("1|") {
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
    let mut wrong = Vec::new();
    for case in &cases {
        if case.unix && cfg!(windows) {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at(case.source, dir.path());
        // `sched 25:00` is one o'clock tomorrow, and the record has the day it was made.
        let undated = |text: &str| match text.split_once("  1:00:00 x") {
            Some((before, after)) if case.source.contains("sched 25:00") => {
                let day = before.len() - "Wed Dec 23".len();
                format!("{}DAY{after}", &before[..day])
            }
            _ => text.to_owned(),
        };
        // The system's words keep their capital, as zsh has them since 55277.
        if (status.last, undated(&out)) != (case.status, undated(&case.out))
            || !err.eq_ignore_ascii_case(&case.err)
        {
            wrong.push(format!(
                "### {}\nzsh  {} {:?} {:?}\nzeta {} {out:?} {err:?}",
                case.source, case.status, case.out, case.err, status.last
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
