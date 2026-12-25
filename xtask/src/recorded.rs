//! zsh's suites against their recorded results: `exec-corpus --recorded`.
//!
//! `xtask/tests/suites.tsv` says for each suite how many of its cases give
//! what zsh expects, on Linux and on Windows. A run leaves a suite as
//! recorded, better or worse. Each suite runs in a process of its own, the
//! one that `exec-corpus --suites NAME` starts, and several run side by side.
use super::{build_bins, runner, terminal};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fs, io,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Instant,
};
use terminal::TallyCounts;

/// The table, from the root of the repository.
pub(super) const TABLE: &str = "xtask/tests/suites.tsv";

/// The field of this system in a line of the table, and its name.
const COLUMN: Option<(usize, &str)> = if cfg!(windows) {
    Some((3, "windows"))
} else if cfg!(target_os = "linux") {
    Some((2, "linux"))
} else {
    None
};

/// One line of the table: the cases of a suite, and how many of them give
/// what zsh expects on this system.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    line: usize,
    cases: usize,
    expected: usize,
}

/// The lines of the table by suite. `name` is the file, for the messages.
fn rows(text: &str, name: &str, column: usize) -> io::Result<BTreeMap<String, Row>> {
    let mut rows = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |why: &str| io::Error::other(format!("{name}:{}: {why}", index + 1));
        let fields: Vec<_> = line.split('\t').collect();
        if fields.len() != 4 {
            return Err(bad(
                "a line is a suite, its cases, and the cases as zsh expects on Linux and on Windows, with tabs between",
            ));
        }
        let mut counts = [0; 4];
        for (count, field) in counts.iter_mut().zip(&fields).skip(1) {
            *count = field
                .parse()
                .map_err(|_| bad(&format!("{field:?} is not a number")))?;
        }
        if counts[2] > counts[1] || counts[3] > counts[1] {
            return Err(bad("more cases as zsh expects than the suite has"));
        }
        let row = Row {
            line: index + 1,
            cases: counts[1],
            expected: counts[column],
        };
        if rows.insert(fields[0].to_owned(), row).is_some() {
            return Err(bad("the suite has a line already"));
        }
    }
    Ok(rows)
}

/// What one run of a suite gave.
#[derive(Debug, PartialEq, Eq)]
struct Run {
    /// What the runner counted, when the suite got that far.
    counts: Option<TallyCounts>,
    /// Why the suite did not get to its end, when it did not.
    unfinished: Option<String>,
}

/// Reads what `exec-corpus --suites SUITE` printed and how it ended.
fn measured(suite: &str, status: Option<i32>, stdout: &str, stderr: &str) -> Run {
    let prefix = format!("{suite} (zeta) ");
    let results = || stdout.lines().filter_map(|line| line.strip_prefix(&prefix));
    let counts = results().filter_map(terminal::tally_counts).next_back();
    // `Passed (exit status: 0)`, `NotApplicable(3) (exit code: 1)` and the like:
    // the verdict of the runner, and in brackets how zsh's driver ended.
    let end = results()
        .rfind(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
        .and_then(|rest| {
            let (verdict, driver) = rest.split_once(" (")?;
            let verdict = verdict.split('(').next()?;
            Some((verdict, driver.strip_suffix(')').unwrap_or(driver)))
        });
    let unfinished = if stdout
        .lines()
        .any(|line| line.starts_with(&format!("{suite} FAILED (timeout)")))
    {
        Some("the time limit ended it".to_owned())
    } else if !matches!(status, Some(0 | 1)) {
        let last = stderr.lines().rfind(|line| !line.trim().is_empty());
        Some(format!(
            "the runner gave up: {}",
            last.unwrap_or("it printed no reason")
        ))
    } else {
        match (counts, end) {
            (None, _) | (_, None) => Some("it printed no result".to_owned()),
            // After a case that differs the driver ends with 1 and nothing else.
            (_, Some(("Failed", driver)))
                if !matches!(driver, "exit status: 1" | "exit code: 1") =>
            {
                Some(format!("zsh's driver ended with {driver}"))
            }
            (Some(counts), Some((verdict, _))) if counts.unstarted > 0 && verdict != "Skipped" => {
                Some(format!("{} cases were not started", counts.unstarted))
            }
            (Some(counts), Some((verdict, _)))
                if counts.matched == counts.cases && verdict != "Passed" =>
            {
                Some(format!("the suite ended as {verdict} after its last case"))
            }
            _ => None,
        }
    };
    Run { counts, unfinished }
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum Verdict {
    Same(String),
    Better(String),
    Worse(String),
}

impl Verdict {
    fn line(&self) -> &str {
        let (Self::Same(line) | Self::Better(line) | Self::Worse(line)) = self;
        line
    }
}

/// Compares a run with the line of the suite. `table` and `column` say where
/// that line is, for whoever has to change it.
fn verdict(suite: &str, row: Option<&Row>, run: &Run, table: &str, column: &str) -> Verdict {
    let unfinished = run.unfinished.as_deref();
    let figures = run.counts.map(|counts| {
        let mut text = format!(
            "{} of {} cases as zsh expects",
            counts.matched, counts.cases
        );
        if counts.xpassed > 0 {
            text += &format!(
                " ({} more where zsh expects a failure and there is none)",
                counts.xpassed
            );
        }
        text
    });
    let Some(row) = row else {
        return Verdict::Worse(format!(
            "{suite}: no line in {table}. It needs one: {}",
            match (&figures, unfinished) {
                (Some(figures), None) => format!("{figures}, column {column}"),
                _ => "run the suite to its end for the figures".into(),
            }
        ));
    };
    let (expected, line) = (row.expected, row.line);
    let (Some(counts), Some(figures)) = (run.counts, figures) else {
        return Verdict::Worse(format!(
            "{suite}: did not finish ({}), recorded {expected} of {} cases as zsh expects",
            unfinished.unwrap_or("it printed no result"),
            row.cases
        ));
    };
    let (matched, cases) = (counts.matched, counts.cases);
    if cases != row.cases {
        Verdict::Worse(format!(
            "{suite}: has {cases} cases, line {line} of {table} says {}: the table is for other tests",
            row.cases
        ))
    } else if let Some(why) = unfinished {
        Verdict::Worse(format!(
            "{suite}: did not finish ({why}): {figures}, recorded {expected}"
        ))
    } else if matched < expected {
        Verdict::Worse(format!(
            "{suite}: worse than recorded: {figures}, recorded {expected}"
        ))
    } else if matched > expected {
        Verdict::Better(format!(
            "{suite}: better than recorded: {figures}, recorded {expected}. \
             Change {expected} to {matched} in line {line} of {table}, column {column}"
        ))
    } else {
        Verdict::Same(format!("{suite}: as recorded, {figures}"))
    }
}

/// The suites that drive a terminal of their own. They run one at a time:
/// beside others a slow answer of the terminal could look like a wrong one.
fn drives_a_terminal(suite: &str) -> bool {
    suite.starts_with(['X', 'Y']) || matches!(suite, "V08zpty" | "W02jobs" | "W03jobparameters")
}

fn jobs(value: Option<&OsStr>) -> io::Result<usize> {
    let Some(value) = value else {
        return Ok(thread::available_parallelism().map_or(1, usize::from));
    };
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| io::Error::other("ZETA_SUITE_JOBS requires a positive whole number"))
}

/// Does `work` for every name, `jobs` of them at a time. The results come
/// in the order of the names.
fn side_by_side<T: Send>(names: &[&str], jobs: usize, work: impl Fn(&str) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..jobs.min(names.len()) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(name) = names.get(at) else { break };
                    let result = work(name);
                    done.lock().unwrap().push((at, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

/// Every suite once: those that drive a terminal one at a time, the others
/// `jobs` side by side. One that came out worse runs once more, alone, and
/// that run counts: on a busy machine a suite can be late and nothing else.
/// `run` gets the suite and whether this is its second run. The verdicts
/// come in the order of the suites.
fn all<E: Send>(
    suites: &[&str],
    jobs: usize,
    run: impl Fn(&str, bool) -> Result<Verdict, E> + Sync,
) -> Result<Vec<Verdict>, E> {
    let (alone, beside): (Vec<&str>, Vec<&str>) = suites
        .iter()
        .copied()
        .partition(|suite| drives_a_terminal(suite));
    let mut first: Vec<_> = side_by_side(&beside, jobs, |suite| run(suite, false))
        .into_iter()
        .zip(&beside)
        .collect();
    for suite in &alone {
        first.push((run(suite, false), suite));
    }
    let mut verdicts = BTreeMap::new();
    for (verdict, suite) in first {
        let mut verdict = verdict?;
        if matches!(verdict, Verdict::Worse(_)) {
            verdict = run(suite, true)?;
        }
        verdicts.insert(*suite, verdict);
    }
    Ok(suites.iter().map(|suite| verdicts[suite].clone()).collect())
}

/// The last lines of a run, and whether nothing is worse than recorded.
/// A line of the table without a suite is as wrong as a suite without a line.
fn conclusion(
    verdicts: &[Verdict],
    rows: &BTreeMap<String, Row>,
    has_suite: impl Fn(&str) -> bool,
    table: &str,
) -> (Vec<String>, bool) {
    let (mut same, mut better, mut worse) = (0, 0, 0);
    let mut lines = vec![];
    for verdict in verdicts {
        *match verdict {
            Verdict::Same(_) => &mut same,
            Verdict::Better(_) => &mut better,
            Verdict::Worse(_) => &mut worse,
        } += 1;
        lines.push(verdict.line().to_owned());
    }
    for (suite, row) in rows {
        if !has_suite(suite) {
            worse += 1;
            lines.push(format!(
                "{suite}: line {} of {table} has no suite",
                row.line
            ));
        }
    }
    lines.push(format!(
        "{} suites: {same} as recorded, {better} better, {worse} worse or not finished",
        verdicts.len()
    ));
    (lines, worse == 0)
}

/// Runs one suite in a process of its own and prints what it printed, in one piece.
fn one(xtask: &Path, suite: &str, again: bool) -> io::Result<(Run, String)> {
    let start = Instant::now();
    let mut command = Command::new(xtask);
    command
        .args(["exec-corpus", "--suites", suite])
        .stdin(Stdio::null());
    let output = runner::capture(&mut command, None)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let took = format!(
        "{:.1} s{}",
        start.elapsed().as_secs_f64(),
        if again { ", its second run" } else { "" }
    );
    let run = measured(suite, output.status.code(), &stdout, &stderr);
    Ok((run, format!("{stdout}{stderr}{suite}: {took}\n")))
}

pub(super) fn run(suites: &[String], table: &Path, shown: &str) -> io::Result<bool> {
    let (column, system) = COLUMN.ok_or_else(|| {
        io::Error::other(format!("{shown} has figures for Linux and Windows only"))
    })?;
    let text = fs::read_to_string(table).map_err(|e| io::Error::other(format!("{shown}: {e}")))?;
    let rows = rows(&text, shown, column)?;
    let jobs = jobs(env::var_os("ZETA_SUITE_JOBS").as_deref())?;
    // What every suite would refuse is refused here, once.
    let dir = terminal::check(suites)?;
    let has_suite = |suite: &str| dir.join(format!("{suite}.ztst")).is_file();
    let mut names: Vec<&str> = vec![];
    for suite in suites {
        if !has_suite(suite) {
            // Without the mark that Windows puts before a resolved path.
            let folder = dir.to_string_lossy();
            return Err(io::Error::other(format!(
                "no suite {suite} in {}",
                folder.trim_start_matches(r"\\?\")
            )));
        }
        if !names.contains(&suite.as_str()) {
            names.push(suite);
        }
    }
    // Built here, so that the suites do not wait for one another's build.
    build_bins(false)?;
    let xtask = env::current_exe()?;
    let started = Instant::now();
    let verdicts = all(&names, jobs, |suite, again| {
        let (run, report) = one(&xtask, suite, again)?;
        let verdict = verdict(suite, rows.get(suite), &run, shown, system);
        // In one piece, and its verdict at once: a run that is cut off has
        // shown how far it came.
        let mut out = io::stdout().lock();
        writeln!(out, "{report}{}", verdict.line())?;
        out.flush()?;
        Ok::<_, io::Error>(verdict)
    })?;
    let (lines, ok) = conclusion(&verdicts, &rows, has_suite, shown);
    println!(
        "\nAll suites, after {:.0} s:",
        started.elapsed().as_secs_f64()
    );
    for line in lines {
        println!("{line}");
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Condvar, time::Duration};

    const TEXT: &str =
        "# suite\tcases\tlinux\twindows\nA01grammar\t113\t113\t110\n\nB02typeset\t98\t86\t85\n";

    #[test]
    fn the_table_gives_each_system_its_own_figures() {
        let linux = rows(TEXT, "t", 2).unwrap();
        let windows = rows(TEXT, "t", 3).unwrap();
        assert_eq!(linux.len(), 2);
        let row = |line, cases, expected| Row {
            line,
            cases,
            expected,
        };
        assert_eq!(linux["A01grammar"], row(2, 113, 113));
        assert_eq!(windows["A01grammar"], row(2, 113, 110));
        assert_eq!(linux["B02typeset"], row(4, 98, 86));
        assert_eq!(windows["B02typeset"], row(4, 98, 85));
        for (bad, why) in [
            ("A01\t1\t1\n", "t:1: a line is a suite"),
            ("A01\t1\t1\t1\t1\n", "t:1: a line is a suite"),
            ("A01\t2\tall\t1\n", "t:1: \"all\" is not a number"),
            ("A01\t2\t3\t1\n", "t:1: more cases as zsh expects"),
            ("A01\t2\t1\t3\n", "t:1: more cases as zsh expects"),
            (
                "A01\t2\t1\t1\n# x\nA01\t2\t1\t1\n",
                "t:3: the suite has a line already",
            ),
        ] {
            let error = rows(bad, "t", 2).unwrap_err().to_string();
            assert!(error.starts_with(why), "{error}");
        }
    }

    fn counts(matched: usize, cases: usize) -> TallyCounts {
        TallyCounts {
            matched,
            cases,
            xpassed: 0,
            unstarted: 0,
        }
    }

    fn report(tally: &str, end: &str) -> String {
        format!(
            "S01x (zeta)\nS01x.ztst: starting.\nS01x (zeta) {tally}\n{end}\n0/1 suites passed\n"
        )
    }

    #[test]
    fn a_run_is_read_from_what_the_suite_runner_printed() {
        let tally = "7/9 cases matched, 1 failed, 0 xpassed, 1 skipped, 0 not started";
        for end in ["Failed (exit status: 1)", "Failed (exit code: 1)"] {
            let failed = report(tally, &format!("S01x (zeta) {end}"));
            let run = measured("S01x", Some(1), &failed, "");
            assert_eq!((run.counts, run.unfinished), (Some(counts(7, 9)), None));
            // Another suite's lines do not count for this one.
            assert_eq!(
                measured("S01", Some(1), &failed, "").unfinished.as_deref(),
                Some("it printed no result")
            );
        }
        // The driver broke down, though no case is left and none is new among those that differ.
        for (end, why) in [
            (
                "Failed (exit status: 139)",
                "zsh's driver ended with exit status: 139",
            ),
            (
                "Failed (signal: 11 (SIGSEGV) (core dumped))",
                "zsh's driver ended with signal: 11 (SIGSEGV) (core dumped)",
            ),
            (
                "Failed (exit code: 0xc0000005)",
                "zsh's driver ended with exit code: 0xc0000005",
            ),
        ] {
            let broken = report(tally, &format!("S01x (zeta) {end}"));
            let run = measured("S01x", Some(1), &broken, "");
            assert_eq!(run.counts, Some(counts(7, 9)));
            assert_eq!(run.unfinished.as_deref(), Some(why));
        }

        let all = "9/9 cases matched, 0 failed, 0 xpassed, 0 skipped, 0 not started";
        let passed = report(all, "S01x (zeta) Passed (exit code: 0)");
        assert_eq!(measured("S01x", Some(0), &passed, "").unfinished, None);
        // All cases, but the driver did not say so at its end.
        let silent = report(all, "S01x (zeta) Failed (exit status: 1)");
        assert_eq!(
            measured("S01x", Some(1), &silent, "").unfinished.as_deref(),
            Some("the suite ended as Failed after its last case")
        );

        // A suite that skips itself as a whole has finished.
        let none = "0/8 cases matched, 0 failed, 0 xpassed, 0 skipped, 8 not started";
        let skipped = report(none, "S01x (zeta) Skipped (exit status: 2)");
        let run = measured("S01x", Some(0), &skipped, "");
        assert_eq!(run.unfinished, None);
        assert_eq!(
            run.counts,
            Some(TallyCounts {
                unstarted: 8,
                ..counts(0, 8)
            })
        );
        // One that stops in the middle has not.
        let part = "5/9 cases matched, 1 failed, 0 xpassed, 0 skipped, 3 not started";
        let stopped = report(part, "S01x (zeta) Failed (exit status: 1)");
        assert_eq!(
            measured("S01x", Some(1), &stopped, "")
                .unfinished
                .as_deref(),
            Some("3 cases were not started")
        );
        let windows =
            "6/9 cases matched, 0 failed, 0 xpassed, 0 skipped, 0 not started, 3 not applicable";
        let na = report(windows, "S01x (zeta) NotApplicable(3) (exit code: 1)");
        let run = measured("S01x", Some(0), &na, "");
        assert_eq!((run.counts, run.unfinished), (Some(counts(6, 9)), None));
        let unexpected = "8/9 cases matched, 0 failed, 1 xpassed, 0 skipped, 0 not started";
        let xpassed = report(unexpected, "S01x (zeta) XPassed (exit status: 1)");
        let run = measured("S01x", Some(0), &xpassed, "");
        assert_eq!(run.unfinished, None);
        assert_eq!(
            run.counts,
            Some(TallyCounts {
                xpassed: 1,
                ..counts(8, 9)
            })
        );

        let late = report(part, "S01x FAILED (timeout) after 300.004s");
        let run = measured("S01x", Some(1), &late, "");
        assert_eq!(run.counts.map(|counts| counts.matched), Some(5));
        assert_eq!(run.unfinished.as_deref(), Some("the time limit ended it"));

        let run = measured("S01x", Some(2), "", "warning\nno zsh here\n\n");
        assert_eq!(run.counts, None);
        assert_eq!(
            run.unfinished.as_deref(),
            Some("the runner gave up: no zsh here")
        );
        let killed = measured("S01x", None, &passed, "");
        assert_eq!(
            killed.unfinished.as_deref(),
            Some("the runner gave up: it printed no reason")
        );
    }

    #[test]
    fn a_suite_is_as_recorded_better_or_worse() {
        let row = Row {
            line: 12,
            cases: 20,
            expected: 16,
        };
        let run = |matched, cases| Run {
            counts: Some(counts(matched, cases)),
            unfinished: None,
        };
        let judge = |run: &Run| verdict("D01prompt", Some(&row), run, "the/table", "linux");
        assert_eq!(
            judge(&run(16, 20)),
            Verdict::Same("D01prompt: as recorded, 16 of 20 cases as zsh expects".into())
        );
        assert_eq!(
            judge(&run(15, 20)),
            Verdict::Worse(
                "D01prompt: worse than recorded: 15 of 20 cases as zsh expects, recorded 16".into()
            )
        );
        assert_eq!(
            judge(&run(17, 20)),
            Verdict::Better(
                "D01prompt: better than recorded: 17 of 20 cases as zsh expects, recorded 16. \
                 Change 16 to 17 in line 12 of the/table, column linux"
                    .into()
            )
        );
        assert_eq!(
            judge(&run(16, 21)),
            Verdict::Worse(
                "D01prompt: has 21 cases, line 12 of the/table says 20: the table is for other tests"
                    .into()
            )
        );
        // A case that passes where zsh expects a failure is not as zsh expects.
        let xpassed = Run {
            counts: Some(TallyCounts {
                xpassed: 1,
                ..counts(15, 20)
            }),
            unfinished: None,
        };
        assert_eq!(
            judge(&xpassed),
            Verdict::Worse(
                "D01prompt: worse than recorded: 15 of 20 cases as zsh expects \
                 (1 more where zsh expects a failure and there is none), recorded 16"
                    .into()
            )
        );
        // Not finished is worse, whatever it had counted until then.
        for matched in [15, 16, 17] {
            let late = Run {
                unfinished: Some("the time limit ended it".into()),
                ..run(matched, 20)
            };
            assert_eq!(
                judge(&late),
                Verdict::Worse(format!(
                    "D01prompt: did not finish (the time limit ended it): \
                     {matched} of 20 cases as zsh expects, recorded 16"
                ))
            );
        }
        let nothing = Run {
            counts: None,
            unfinished: Some("the runner gave up: no zsh here".into()),
        };
        assert_eq!(
            judge(&nothing),
            Verdict::Worse(
                "D01prompt: did not finish (the runner gave up: no zsh here), \
                 recorded 16 of 20 cases as zsh expects"
                    .into()
            )
        );
        let unknown = |run: &Run| verdict("V17new", None, run, "the/table", "linux");
        assert_eq!(
            unknown(&run(3, 3)),
            Verdict::Worse(
                "V17new: no line in the/table. It needs one: 3 of 3 cases as zsh expects, column linux"
                    .into()
            )
        );
        assert_eq!(
            unknown(&nothing),
            Verdict::Worse(
                "V17new: no line in the/table. It needs one: run the suite to its end for the figures"
                    .into()
            )
        );
    }

    /// Counts how many are inside at once.
    #[derive(Default)]
    struct Inside {
        now: Mutex<(usize, usize)>,
        changed: Condvar,
    }

    impl Inside {
        /// Comes in, waits until `wanted` are inside together or until it
        /// has waited long enough, stays a moment and leaves.
        fn pass(&self, wanted: usize) {
            let mut now = self.now.lock().unwrap();
            now.0 += 1;
            now.1 = now.1.max(now.0);
            self.changed.notify_all();
            let patience = Duration::from_secs(5);
            let (waited, _) = self
                .changed
                .wait_timeout_while(now, patience, |now| now.1 < wanted)
                .unwrap();
            drop(waited);
            // One too many would come in during this moment and be counted.
            thread::sleep(Duration::from_millis(40));
            self.now.lock().unwrap().0 -= 1;
        }

        fn most(&self) -> usize {
            self.now.lock().unwrap().1
        }
    }

    #[test]
    fn suites_run_side_by_side_up_to_the_number_asked_for() {
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        for jobs in [1, 3] {
            let inside = Inside::default();
            let results = side_by_side(&names, jobs, |name| {
                inside.pass(jobs);
                name.to_uppercase()
            });
            assert_eq!(results, ["A", "B", "C", "D", "E", "F", "G"]);
            assert_eq!(inside.most(), jobs);
        }
        assert!(side_by_side(&[], 4, |name| name.len()).is_empty());
    }

    #[test]
    fn a_worse_suite_runs_once_more_alone_and_that_run_counts() {
        let suites = [
            "A01late", "A02bad", "A03good", "B01good", "X01late", "Y01bad", "Y02good",
        ];
        let calls = Mutex::new(Vec::new());
        let inside = Inside::default();
        // Beside others: how many were inside when one came in that must be alone.
        let company = Mutex::new(Vec::new());
        let verdicts = all(&suites, 3, |suite, again| {
            calls.lock().unwrap().push((suite.to_owned(), again));
            if again || drives_a_terminal(suite) {
                company.lock().unwrap().push(inside.now.lock().unwrap().0);
                inside.pass(1);
            } else {
                inside.pass(3);
            }
            Ok::<_, ()>(if suite.ends_with("good") {
                Verdict::Same(format!("{suite} good"))
            } else if suite.ends_with("late") && again {
                Verdict::Better(format!("{suite} in time"))
            } else {
                Verdict::Worse(format!("{suite} {again}"))
            })
        })
        .unwrap();
        let lines: Vec<_> = verdicts.iter().map(Verdict::line).collect();
        assert_eq!(
            lines,
            [
                "A01late in time",
                "A02bad true",
                "A03good good",
                "B01good good",
                "X01late in time",
                "Y01bad true",
                "Y02good good"
            ]
        );
        assert_eq!(verdicts[0], Verdict::Better("A01late in time".into()));
        assert_eq!(verdicts[1], Verdict::Worse("A02bad true".into()));
        let mut calls = calls.into_inner().unwrap();
        // The second runs come after every first run, in the order of the first runs.
        let second: Vec<_> = calls.split_off(7).into_iter().collect();
        let name = |suite: &str, again| (suite.to_owned(), again);
        assert_eq!(
            second,
            [
                name("A01late", true),
                name("A02bad", true),
                name("X01late", true),
                name("Y01bad", true)
            ]
        );
        assert_eq!(
            calls[4..],
            [
                name("X01late", false),
                name("Y01bad", false),
                name("Y02good", false)
            ]
        );
        calls.sort();
        assert_eq!(calls, suites.map(|suite| name(suite, false)));
        // Three of the four others were inside together, and nobody beside a
        // terminal suite or a second run.
        assert_eq!(inside.most(), 3);
        assert_eq!(*company.lock().unwrap(), [0; 7]);

        let failed = all(&suites, 3, |suite, _| {
            if suite == "B01good" {
                Err("no such program")
            } else {
                Ok(Verdict::Same(String::new()))
            }
        });
        assert_eq!(failed, Err("no such program"));
    }

    #[test]
    fn a_run_fails_for_a_worse_suite_and_for_a_line_without_a_suite() {
        let rows = rows(TEXT, "t", 2).unwrap();
        let same = Verdict::Same("A01grammar: as recorded".into());
        let better = Verdict::Better("B02typeset: better".into());
        let worse = Verdict::Worse("B02typeset: worse".into());
        let (lines, ok) = conclusion(&[same.clone(), better], &rows, |_| true, "t");
        assert!(ok);
        assert_eq!(
            lines,
            [
                "A01grammar: as recorded",
                "B02typeset: better",
                "2 suites: 1 as recorded, 1 better, 0 worse or not finished"
            ]
        );
        let (lines, ok) = conclusion(&[same.clone(), worse], &rows, |_| true, "t");
        assert!(!ok);
        assert_eq!(
            lines[1..],
            [
                "B02typeset: worse",
                "2 suites: 1 as recorded, 0 better, 1 worse or not finished"
            ]
        );
        // Only some suites ran, and the folder has no B02typeset.
        let (lines, ok) = conclusion(&[same], &rows, |suite| suite != "B02typeset", "t");
        assert!(!ok);
        assert_eq!(
            lines[1..],
            [
                "B02typeset: line 4 of t has no suite",
                "1 suites: 1 as recorded, 0 better, 1 worse or not finished"
            ]
        );
    }

    #[test]
    fn the_number_of_suites_side_by_side_can_be_set() {
        assert!(jobs(None).unwrap() >= 1);
        assert_eq!(jobs(Some("3".as_ref())).unwrap(), 3);
        for bad in ["0", "-1", "", "two"] {
            assert!(jobs(Some(bad.as_ref())).is_err(), "{bad}");
        }
    }

    #[test]
    fn terminal_suites_are_the_ones_that_run_alone() {
        let alone: Vec<_> = [
            "A01grammar",
            "V08zpty",
            "V09datetime",
            "W01history",
            "W02jobs",
            "W03jobparameters",
            "X02zlevi",
            "Y01completion",
            "Z01is-at-least",
        ]
        .into_iter()
        .filter(|suite| drives_a_terminal(suite))
        .collect();
        assert_eq!(
            alone,
            [
                "V08zpty",
                "W02jobs",
                "W03jobparameters",
                "X02zlevi",
                "Y01completion"
            ]
        );
    }

    /// The table of the repository, as both systems read it.
    fn table() -> [BTreeMap<String, Row>; 2] {
        let text = include_str!("../tests/suites.tsv");
        [2, 3].map(|column| rows(text, TABLE, column).unwrap())
    }

    #[test]
    fn the_table_has_the_suites_and_cases_of_zsh() {
        let [linux, _] = table();
        let name = "the_table_has_the_suites_and_cases_of_zsh";
        let Some(dir) = xtask::or_skip(name, xtask::test_dir()) else {
            return;
        };
        let mut found = BTreeMap::new();
        for file in xtask::suite_files(&dir).unwrap() {
            let suite = file.file_stem().unwrap().to_string_lossy().into_owned();
            found.insert(suite, terminal::declared_cases(&fs::read(&file).unwrap()));
        }
        let recorded: BTreeMap<_, _> = linux
            .into_iter()
            .map(|(suite, row)| (suite, row.cases))
            .collect();
        assert_eq!(recorded, found);
    }

    #[test]
    fn the_page_about_compatibility_has_the_figures_of_the_table() {
        let page = include_str!("../../docs/COMPATIBILITY.md");
        let (_, rest) = page.split_once("<!-- suites -->").unwrap();
        let (listed, _) = rest.split_once("<!-- end of suites -->").unwrap();
        let [linux, windows] = table();
        let mut suites = 0;
        for line in listed.lines().filter(|line| line.starts_with("| ")) {
            let cells: Vec<_> = line.split('|').map(str::trim).collect();
            let [_, suite, cases, on_linux, on_windows, ..] = cells.as_slice() else {
                panic!("{line}");
            };
            if *suite == "Suite" {
                continue;
            }
            suites += 1;
            let row = linux
                .get(*suite)
                .unwrap_or_else(|| panic!("{suite} is not in {TABLE}"));
            // The page says `all` where every case is as zsh expects.
            let shown = |expected: usize| {
                if expected == row.cases {
                    "all".to_owned()
                } else {
                    expected.to_string()
                }
            };
            assert_eq!(
                (*cases, *on_linux, *on_windows),
                (
                    row.cases.to_string().as_str(),
                    shown(row.expected).as_str(),
                    shown(windows[*suite].expected).as_str()
                ),
                "{suite}"
            );
        }
        assert_eq!(suites, linux.len());
    }
}
