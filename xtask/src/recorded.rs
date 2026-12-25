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
    /// The cases as zsh expects and all cases, when the suite got as far as counting.
    counts: Option<(usize, usize)>,
    /// Why the suite did not get to its end, when it did not.
    unfinished: Option<String>,
}

/// Reads what `exec-corpus --suites SUITE` printed and how it ended.
fn measured(suite: &str, status: Option<i32>, stdout: &str, stderr: &str) -> Run {
    let prefix = format!("{suite} (zeta) ");
    let results = || stdout.lines().filter_map(|line| line.strip_prefix(&prefix));
    let tally = results().filter_map(terminal::tally_counts).next_back();
    // `Passed (exit status: 0)`, `NotApplicable(3) (exit code: 1)` and the like.
    let outcome = results()
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
        .filter_map(|rest| rest.split([' ', '(']).next())
        .next_back();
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
        match (tally, outcome) {
            (None, _) | (_, None) => Some("it printed no result".to_owned()),
            (Some(tally), Some(outcome)) if tally.unstarted > 0 && outcome != "Skipped" => {
                Some(format!("{} cases were not started", tally.unstarted))
            }
            (Some(tally), Some(outcome)) if tally.matched == tally.cases && outcome != "Passed" => {
                Some(format!("the suite ended as {outcome} after its last case"))
            }
            _ => None,
        }
    };
    Run {
        counts: tally.map(|tally| (tally.matched, tally.cases)),
        unfinished,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Same(String),
    Better(String),
    Worse(String),
}

/// Compares a run with the line of the suite. `table` and `column` say where
/// that line is, for whoever has to change it.
fn verdict(suite: &str, row: Option<&Row>, run: &Run, table: &str, column: &str) -> Verdict {
    let Some(row) = row else {
        return Verdict::Worse(format!("{suite}: not in {table}. Add a line for the suite"));
    };
    let (expected, line) = (row.expected, row.line);
    let unfinished = run.unfinished.as_deref();
    let Some((matched, cases)) = run.counts else {
        return Verdict::Worse(format!(
            "{suite}: did not finish ({}), recorded {expected} of {} cases as zsh expects",
            unfinished.unwrap_or("it printed no result"),
            row.cases
        ));
    };
    let figures = format!("{matched} of {cases} cases as zsh expects, recorded {expected}");
    if cases != row.cases {
        Verdict::Worse(format!(
            "{suite}: has {cases} cases, line {line} of {table} says {}: the table is for other tests",
            row.cases
        ))
    } else if let Some(why) = unfinished {
        Verdict::Worse(format!("{suite}: did not finish ({why}): {figures}"))
    } else if matched < expected {
        Verdict::Worse(format!("{suite}: worse than recorded: {figures}"))
    } else if matched > expected {
        Verdict::Better(format!(
            "{suite}: better than recorded: {figures}. Change {expected} to {matched} in line {line} of {table}, column {column}"
        ))
    } else {
        Verdict::Same(format!(
            "{suite}: as recorded, {matched} of {cases} cases as zsh expects"
        ))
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

/// Runs one suite in a process of its own and prints what it printed, in one piece.
fn one(xtask: &Path, suite: &str, note: &str) -> io::Result<Run> {
    let start = Instant::now();
    let mut command = Command::new(xtask);
    command
        .args(["exec-corpus", "--suites", suite])
        .stdin(Stdio::null());
    let output = runner::capture(&mut command, None)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut out = io::stdout().lock();
    write!(out, "{stdout}{stderr}")?;
    writeln!(out, "{suite}: {:.1} s{note}", start.elapsed().as_secs_f64())?;
    out.flush()?;
    Ok(measured(suite, output.status.code(), &stdout, &stderr))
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
    // Built here, so that the suites do not wait for one another's build.
    build_bins(false)?;
    let xtask = env::current_exe()?;
    let started = Instant::now();
    let (alone, beside): (Vec<&str>, Vec<&str>) = suites
        .iter()
        .map(String::as_str)
        .partition(|suite| drives_a_terminal(suite));
    let judge = |suite: &str, run: &Run| verdict(suite, rows.get(suite), run, shown, system);
    let mut verdicts = BTreeMap::new();
    let first = side_by_side(&beside, jobs, |suite| one(&xtask, suite, ""));
    for (suite, run) in beside.iter().zip(first) {
        let mut verdict = judge(suite, &run?);
        if matches!(verdict, Verdict::Worse(_)) && jobs > 1 && beside.len() > 1 {
            // The others took time from it. Alone it shows what it does.
            verdict = judge(suite, &one(&xtask, suite, ", again and alone")?);
        }
        verdicts.insert(*suite, verdict);
    }
    for suite in alone {
        verdicts.insert(suite, judge(suite, &one(&xtask, suite, "")?));
    }
    let (mut same, mut better, mut worse) = (0, 0, 0);
    let mut lines = vec![];
    for verdict in verdicts.into_values() {
        let (count, line) = match verdict {
            Verdict::Same(line) => (&mut same, line),
            Verdict::Better(line) => (&mut better, line),
            Verdict::Worse(line) => (&mut worse, line),
        };
        *count += 1;
        lines.push(line);
    }
    // A line of the table without a suite is as wrong as a suite without a line.
    for (suite, row) in &rows {
        if !dir.join(format!("{suite}.ztst")).is_file() {
            worse += 1;
            lines.push(format!(
                "{suite}: line {} of {shown} has no suite in {}",
                row.line,
                dir.display()
            ));
        }
    }
    for line in lines {
        println!("{line}");
    }
    println!(
        "{} suites in {:.0} s: {same} as recorded, {better} better, {worse} worse or not finished",
        suites.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(worse == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long a test waits for other threads at most.
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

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

    fn report(tally: &str, end: &str) -> String {
        format!(
            "S01x (zeta)\nS01x.ztst: starting.\nS01x (zeta) {tally}\n{end}\n0/1 suites passed\n"
        )
    }

    #[test]
    fn a_run_is_read_from_what_the_suite_runner_printed() {
        let tally = "7/9 cases matched, 1 failed, 0 xpassed, 1 skipped, 0 not started";
        let failed = report(tally, "S01x (zeta) Failed (exit status: 1)");
        let run = measured("S01x", Some(1), &failed, "");
        assert_eq!((run.counts, run.unfinished), (Some((7, 9)), None));
        // Another suite's lines do not count for this one.
        assert_eq!(
            measured("S01", Some(1), &failed, "").unfinished.as_deref(),
            Some("it printed no result")
        );

        let all = "9/9 cases matched, 0 failed, 0 xpassed, 0 skipped, 0 not started";
        let passed = report(all, "S01x (zeta) Passed (exit code: 0)");
        assert_eq!(measured("S01x", Some(0), &passed, "").unfinished, None);
        // All cases, but no verdict of the driver at its end.
        let crashed = report(all, "S01x (zeta) Failed (exit status: 139)");
        assert_eq!(
            measured("S01x", Some(1), &crashed, "")
                .unfinished
                .as_deref(),
            Some("the suite ended as Failed after its last case")
        );

        // A suite that skips itself as a whole has finished.
        let none = "0/8 cases matched, 0 failed, 0 xpassed, 0 skipped, 8 not started";
        let skipped = report(none, "S01x (zeta) Skipped (exit status: 2)");
        let run = measured("S01x", Some(0), &skipped, "");
        assert_eq!((run.counts, run.unfinished), (Some((0, 8)), None));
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
        assert_eq!((run.counts, run.unfinished), (Some((6, 9)), None));

        let late = report(part, "S01x FAILED (timeout) after 300.004s");
        let run = measured("S01x", Some(1), &late, "");
        assert_eq!(run.counts, Some((5, 9)));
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
            counts: Some((matched, cases)),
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
        assert_eq!(
            verdict("V17new", None, &run(3, 3), "the/table", "linux"),
            Verdict::Worse("V17new: not in the/table. Add a line for the suite".into())
        );
    }

    #[test]
    fn suites_run_side_by_side_up_to_the_number_asked_for() {
        use std::sync::{Barrier, mpsc};
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        for jobs in [1, 3] {
            let running = AtomicUsize::new(0);
            let most = AtomicUsize::new(0);
            // With three at a time the first three wait for one another:
            // fewer than three side by side would never get past here.
            let gate = Barrier::new(jobs);
            let entered = AtomicUsize::new(0);
            let (ended, watch) = mpsc::channel();
            let results = thread::scope(|scope| {
                let all = scope.spawn(|| {
                    let results = side_by_side(&names, jobs, |name| {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        if entered.fetch_add(1, Ordering::SeqCst) < jobs {
                            gate.wait();
                        }
                        running.fetch_sub(1, Ordering::SeqCst);
                        name.to_uppercase()
                    });
                    ended.send(()).unwrap();
                    results
                });
                assert!(
                    watch.recv_timeout(PATIENCE).is_ok(),
                    "{jobs} at a time did not come together"
                );
                all.join().unwrap()
            });
            assert_eq!(results, ["A", "B", "C", "D", "E", "F", "G"]);
            assert_eq!(most.load(Ordering::SeqCst), jobs);
        }
        assert!(side_by_side(&[], 4, |name| name.len()).is_empty());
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
        let Some(dir) = xtask::or_skip(
            "the_table_has_the_suites_and_cases_of_zsh",
            xtask::test_dir(),
        ) else {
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
