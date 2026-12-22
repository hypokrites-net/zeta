//! zsh 5.9.3, Doc/Zsh/{builtins,jobs}.yo and Src/{jobs,signals}.c.
//! Cargo runs the interpreter and simulated jobs without starting processes.
//! To check the same rows plus real workers and signal delivery, run
//!     rustc --edition 2024 zeta-exec/src/tests/jobs_differential.rs -o target/jobs_diff
//!     target/jobs_diff target/debug/zeta
//! Set ZETA_ORACLE_ZSH to the 5.9.3 executable to check the release snapshots.
//! Run the standalone driver under a timeout as for exec-corpus.

type Case = (&'static str, i32, &'static str, &'static str);

// Only the measurements vary. Require two rows, two fields per row, seconds
// below 60 and exactly two decimal places, including the trailing newline.
fn normalize(mut out: String, expected: &str) -> String {
    if expected.contains("TmS.CCs") {
        for field in out.clone().split_whitespace() {
            let (m, s) = field.split_once('m').unwrap();
            let (s, cs) = s.strip_suffix('s').unwrap().split_once('.').unwrap();
            assert!(m.parse::<u64>().is_ok() && s.parse::<u8>().unwrap() < 60);
            assert!(cs.len() == 2 && cs.bytes().all(|b| b.is_ascii_digit()));
            out = out.replacen(field, "TmS.CCs", 1);
        }
    }
    if expected.contains("PID")
        && let Some((prefix, _)) = out.split_once(" running")
    {
        let pid = prefix.split_whitespace().last().unwrap();
        assert!(pid.parse::<u32>().unwrap() > 0);
        out = out.replacen(&format!(" {pid} running"), " PID running", 1);
    }
    out
}

#[test]
fn jobs_differential() {
    use super::{JobState, tests::Simulated};
    use crate::{new_runtime, tests::eval_in};
    let mut errors = Vec::new();
    for (count, cases) in [(0, SIMPLE), (1, ONE), (2, TWO)] {
        for &(script, code, out, err) in cases {
            let dir = tempfile::tempdir().unwrap();
            let mut state = new_runtime("zsh", dir.path().into(), &[]);
            for (i, name) in ["alpha", "beta"].iter().take(count).enumerate() {
                Simulated::insert(
                    &mut state.jobs,
                    71 + i as u32,
                    name,
                    Some(JobState::Running),
                );
                state.jobs.entries.get_mut(&(i + 1)).unwrap().cwd = dir.path().into();
            }
            let source = if count == 0 {
                script.to_owned()
            } else {
                format!("HOME=$PWD; p=71; {script}")
            };
            let (status, stdout, stderr) = eval_in(&source, state);
            let stdout = normalize(stdout, out);
            if (status.last, stdout.as_str(), stderr.as_str()) != (code, out, err) {
                errors.push(format!("{script} -> {} {stdout:?} {stderr:?}", status.last));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "{} differences\n{}",
        errors.len(),
        errors.join("\n")
    );
}

// A completed job is no longer selectable by jobspec, but its status stays
// available by PID until that PID has been waited for exactly once.
#[test]
fn saved_wait_status_survives_wait_all_and_is_consumed_in_order() {
    use super::{JobState, tests::Simulated};
    use crate::{new_runtime, tests::eval_in};
    for (script, code, err) in [
        ("jobs; wait; wait 71", 19, ""),
        (
            "jobs; wait 99999999 71",
            19,
            "zsh:wait:1: pid 99999999 is not a child of this shell\n",
        ),
        (
            "wait 71 71",
            127,
            "zsh:wait:1: pid 71 is not a child of this shell\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut state = new_runtime("zsh", dir.path().into(), &[]);
        Simulated::insert(&mut state.jobs, 71, "child", None).emit(JobState::Done(19));
        let (status, stdout, stderr) = eval_in(script, state);
        assert_eq!(
            (status.last, stdout.as_str(), stderr.as_str()),
            (code, "", err),
            "{script}"
        );
    }
}

#[test]
fn child_finishing_during_jobs_keeps_its_wait_status() {
    use super::{JobBackend, JobState};
    use crate::{new_runtime, tests::eval_in};
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Child(AtomicBool);
    impl JobBackend for Child {
        fn pid(&self) -> u32 {
            71
        }
        fn signal(&self, _: i32) -> std::io::Result<()> {
            unreachable!()
        }
        fn event(&self, _: bool) -> std::io::Result<Option<JobState>> {
            Ok(self
                .0
                .swap(true, Ordering::Relaxed)
                .then_some(JobState::Done(8)))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    let id = state.jobs.insert(
        dir.path(),
        "child".into(),
        Box::new(Child(AtomicBool::new(false))),
        JobState::Running,
    );
    state.jobs.spawned(id);
    let (status, _, err) = eval_in("jobs; wait 71", state);
    assert_eq!((status.last, err.as_str()), (8, ""));
}

#[cfg(not(test))]
fn main() {
    use std::{env, fs, process::Command};
    let oracle = env::var_os("ZETA_ORACLE_ZSH");
    let release = oracle.is_some();
    let exe = fs::canonicalize(
        oracle
            .or_else(|| env::args_os().nth(1))
            .expect("pass the zeta executable"),
    )
    .unwrap();
    let mut total = 0;
    let mut failures = 0;
    for (count, cases) in [(0, SIMPLE), (1, ONE), (2, TWO), (0, LIVE)] {
        for &(body, code, out, err) in cases {
            total += 1;
            let dir = env::temp_dir().join(format!("zeta-jobs-{}-{total}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            // Keep both jobs alive through the observation. Always release
            // even disowned workers, and preserve the observed exit status.
            let source = if count == 0 {
                body.to_owned()
            } else {
                let second = if count == 2 {
                    "beta() { alpha }; beta & "
                } else {
                    ""
                };
                format!(
                    "HOME=$PWD; alpha() {{ until [[ -e go ]]; do :; done; return 7 }}; alpha & p=$!; {second}{body}; rc=$?; : >go; wait; exit $rc"
                )
            };
            let mut command = Command::new(&exe);
            // Give jobs -Z its own hidden console so it cannot rename the caller's.
            #[cfg(windows)]
            if body.starts_with("jobs -Z ") {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x08000000;
                command.creation_flags(CREATE_NO_WINDOW);
            }
            let result = command
                .args(["-fc", &source, "zsh"])
                .current_dir(&dir)
                .env("LIMINAL_IPC_DIR", &dir)
                .env("LC_ALL", "C")
                .env("COLUMNS", "80")
                .output()
                .unwrap();
            fs::remove_dir_all(dir).unwrap();
            let stdout = normalize(String::from_utf8(result.stdout).unwrap(), out);
            let stderr = String::from_utf8(result.stderr).unwrap();
            let err = if release {
                RELEASE
                    .iter()
                    .find(|(s, _)| *s == body)
                    .map_or(err, |(_, e)| e)
            } else {
                err
            };
            if (result.status.code(), stdout.as_str(), stderr.as_str()) != (Some(code), out, err) {
                failures += 1;
                eprintln!(
                    "{source} -> {:?} {stdout:?} {stderr:?}, expected {code} {out:?} {err:?}",
                    result.status.code()
                );
            }
        }
    }
    println!("{}/{total} matched", total - failures);
    assert_eq!(failures, 0);
}

#[rustfmt::skip]
const SIMPLE: &[Case] = &[
    ("jobs", 0, "", ""),
    ("jobs --", 0, "", ""),
    ("jobs -Z", 1, "", "zsh:jobs:1: -Z requires one argument\n"),
    ("jobs -Z one two", 1, "", "zsh:jobs:1: -Z requires one argument\n"),
    ("jobs -Q", 1, "", "zsh:jobs:1: bad option: -Q\n"),
    ("jobs %1", 127, "", "zsh:jobs:1: %1: no such job\n"),
    ("jobs %0", 127, "", "zsh:jobs:1: %0: no such job\n"),
    ("jobs %+", 127, "", "zsh:jobs:1: no current job\n"),
    ("jobs %%", 127, "", "zsh:jobs:1: no current job\n"),
    ("jobs %-", 127, "", "zsh:jobs:1: no previous job\n"),
    ("jobs %", 127, "", "zsh:jobs:1: no current job\n"),
    ("jobs %nosuch", 127, "", "zsh:jobs:1: job not found: nosuch\n"),
    ("jobs '%?missing'", 127, "", "zsh:jobs:1: job not found: ?missing\n"),
    ("jobs bad", 127, "", "zsh:jobs:1: job not found: bad\n"),
    ("jobs %2 %3", 127, "", "zsh:jobs:1: %2: no such job\n"),
    ("setopt posixbuiltins; jobs %1", 127, "", ""),
    ("fg", 1, "", "zsh:fg:1: no job control in this shell\n"),
    ("fg %1", 1, "", "zsh:fg:1: no job control in this shell\n"),
    ("fg %1 %2", 1, "", "zsh:fg:1: no job control in this shell\n"),
    ("bg", 1, "", "zsh:bg:1: no job control in this shell\n"),
    ("bg %+", 1, "", "zsh:bg:1: no job control in this shell\n"),
    ("bg %1 %-", 1, "", "zsh:bg:1: no job control in this shell\n"),
    ("disown", 1, "", "zsh:disown:1: no current job\n"),
    ("disown %1", 127, "", "zsh:disown:1: %1: no such job\n"),
    ("disown %%", 127, "", "zsh:disown:1: no current job\n"),
    ("suspend -Q", 1, "", "zsh:suspend:1: bad option: -Q\n"),
    ("wait", 0, "", ""),
    ("wait --", 0, "", ""),
    ("wait 99999999", 127, "", "zsh:wait:1: pid 99999999 is not a child of this shell\n"),
    ("wait 99999999 99999998", 127, "", "zsh:wait:1: pid 99999999 is not a child of this shell\nzsh:wait:1: pid 99999998 is not a child of this shell\n"),
    ("wait %1", 127, "", "zsh:wait:1: %1: no such job\n"),
    ("wait %-", 127, "", "zsh:wait:1: %-: no such job\n"),
    ("wait %+", 127, "", "zsh:wait:1: %+: no such job\n"),
    ("wait %%", 127, "", "zsh:wait:1: %%: no such job\n"),
    ("wait %", 127, "", "zsh:wait:1: %%: no such job\n"),
    ("wait %xyz", 127, "", "zsh:wait:1: job not found: xyz\n"),
    ("wait '%?bad'", 127, "", "zsh:wait:1: job not found: ?bad\n"),
    ("wait notapid", 127, "", "zsh:wait:1: job not found: notapid\n"),
    ("wait 99999999 %2", 127, "", "zsh:wait:1: pid 99999999 is not a child of this shell\nzsh:wait:1: %2: no such job\n"),
    ("setopt posixbuiltins; wait 99999999", 127, "", ""),
    ("setopt posixbuiltins; wait %1", 127, "", ""),
    ("setopt posixbuiltins; wait xyz", 127, "", ""),
    ("kill", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -INT", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -l HUP INT QUIT", 0, "1\n2\n3\n", ""),
    ("kill -l sigterm term SIGTERM", 0, "15\n15\n15\n", ""),
    ("kill -l 1 2 3 9 15", 0, "HUP\nINT\nQUIT\nKILL\nTERM\n", ""),
    ("kill -l 0 128 129 130 131", 0, "0\n128\nHUP\nINT\nQUIT\n", ""),
    ("kill -l 137 138 140 143", 0, "KILL\nUSR1\nUSR2\nTERM\n", ""),
    ("kill -l 145 147 148 149 150", 0, "CHLD\nSTOP\nTSTP\nTTIN\nTTOU\n", ""),
    ("kill -l 159 255 256 9009", 0, "SYS\n255\n256\n9009\n", ""),
    ("kill -l 4 5 6 7 8", 0, "ILL\nTRAP\nABRT\nBUS\nFPE\n", ""),
    ("kill -l 10 11 12 13 14", 0, "USR1\nSEGV\nUSR2\nPIPE\nALRM\n", ""),
    ("kill -l 16 17 18 19 20 21 22", 0, "STKFLT\nCHLD\nCONT\nSTOP\nTSTP\nTTIN\nTTOU\n", ""),
    ("kill -l 23 24 25 26 27 28 29 30 31", 0, "URG\nXCPU\nXFSZ\nVTALRM\nPROF\nWINCH\nPOLL\nPWR\nSYS\n", ""),
    ("kill -l IOT CLD POLL", 0, "6\n17\n29\n", ""),
    ("kill -l EXIT", 1, "", "zsh:kill:1: unknown signal: SIGEXIT\n"),
    ("kill -l sig0", 1, "", "zsh:kill:1: unknown signal: SIG0\n"),
    ("kill -l TERM bad 137", 1, "15\nKILL\n", "zsh:kill:1: unknown signal: SIGBAD\n"),
    ("kill -l 6term sig6term", 2, "", "zsh:kill:1: unknown signal: SIG6TERM\nzsh:kill:1: unknown signal: SIG6TERM\n"),
    ("kill -l 01 002 +3 -1", 0, "HUP\nINT\nQUIT\n-1\n", ""),
    ("kill -l 32 33 34 35 63 64 65", 0, "32\n33\nRTMIN\nRTMIN+1\nRTMAX-1\nRTMAX\n65\n", ""),
    ("kill -l RTMIN RTMAX RTMIN+2 RTMAX-2", 0, "34\n64\n36\n62\n", ""),
    ("kill -l 162 192", 0, "RTMIN\nRTMAX\n", ""),
    ("kill -l HUP sigkill SIGusr1 usr2", 0, "1\n9\n10\n12\n", ""),
    ("kill -l PIPE ALRM CHLD CONT", 0, "13\n14\n17\n18\n", ""),
    ("kill -l stop tstp ttin ttou", 0, "19\n20\n21\n22\n", ""),
    ("kill -s", 1, "", "zsh:kill:1: -s: argument expected\n"),
    ("kill -n", 1, "", "zsh:kill:1: -n: argument expected\n"),
    ("kill -", 1, "", "zsh:kill:1: -: signal name expected\n"),
    ("kill -s ''", 1, "", "zsh:kill:1: -: signal name expected\n"),
    ("kill -s bogus", 1, "", "zsh:kill:1: unknown signal: SIGBOGUS\nzsh:kill:1: type kill -L for a list of signals\n"),
    ("kill -n HUP", 1, "", "zsh:kill:1: invalid signal number: HUP\n"),
    ("kill -n 2x", 1, "", "zsh:kill:1: invalid signal number: 2x\n"),
    ("kill -1x", 1, "", "zsh:kill:1: invalid signal number: -1x\n"),
    ("kill -bogus", 1, "", "zsh:kill:1: unknown signal: SIGBOGUS\nzsh:kill:1: type kill -L for a list of signals\n"),
    ("kill -s 9", 1, "", "zsh:kill:1: unknown signal: SIG9\nzsh:kill:1: type kill -L for a list of signals\n"),
    ("kill -s SIGTERM", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -n 15", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -- bad", 1, "", "zsh:kill:1: invalid pid: bad\n"),
    ("kill -0 a b c", 3, "", "zsh:kill:1: invalid pid: a\nzsh:kill:1: invalid pid: b\nzsh:kill:1: invalid pid: c\n"),
    ("kill -0 %1 %2", 2, "", "zsh:kill:1: %1: no such job\nzsh:kill:1: %2: no such job\n"),
    ("kill -0 %+", 1, "", "zsh:kill:1: no current job\n"),
    ("kill -0 '%?unknown'", 1, "", "zsh:kill:1: job not found: ?unknown\n"),
    ("kill -0 ''", 1, "", "zsh:kill:1: invalid pid: \n"),
    ("kill -n 0 bad", 1, "", "zsh:kill:1: invalid pid: bad\n"),
    ("kill -s 0 bad", 1, "", "zsh:kill:1: invalid pid: bad\n"),
    ("trap", 0, "", ""),
    ("trap --", 0, "", ""),
    ("trap -", 0, "", ""),
    ("trap '' INT; trap", 0, "trap -- '' INT\n", ""),
    ("trap '' 2 1 15; trap", 0, "trap -- '' HUP\ntrap -- '' INT\ntrap -- '' TERM\n", ""),
    ("trap '' SIGUSR1 SIGUSR2; trap", 0, "trap -- '' USR1\ntrap -- '' USR2\n", ""),
    ("trap '' int; trap", 0, "", "zsh:trap:1: undefined signal: int\n"),
    ("trap '' sigterm; trap", 0, "", "zsh:trap:1: undefined signal: sigterm\n"),
    ("trap '' SigInt; trap", 0, "", "zsh:trap:1: undefined signal: SigInt\n"),
    ("trap '' HUP TERM; trap - HUP; trap", 0, "trap -- '' TERM\n", ""),
    ("trap '' INT TERM; trap 2; trap", 0, "trap -- '' TERM\n", ""),
    ("trap '' INT TERM; trap INT; trap", 0, "trap -- '' TERM\n", ""),
    ("trap '' INT TERM; trap SIGINT SIGTERM; trap", 0, "", ""),
    ("trap '' HUP USR2 USR1; trap -; trap", 0, "", ""),
    ("trap '' 0; trap", 0, "trap -- '' EXIT\n", ""),
    ("trap '' EXIT ZERR DEBUG; trap", 0, "trap -- '' EXIT\ntrap -- '' ZERR\ntrap -- '' DEBUG\n", ""),
    ("trap '' ERR; trap", 0, "trap -- '' ERR\n", ""),
    ("trap '' err; trap", 0, "", "zsh:trap:1: undefined signal: err\n"),
    ("trap '' debug; trap", 0, "", "zsh:trap:1: undefined signal: debug\n"),
    ("trap '' KILL", 0, "", ""),
    ("trap '' STOP", 0, "", ""),
    ("trap 'print x' BOGUS", 1, "", "zsh:trap:1: undefined signal: BOGUS\n"),
    ("trap - BOGUS", 1, "", "zsh:trap:1: undefined signal: BOGUS\n"),
    ("trap 'print x'", 1, "", "zsh:trap:1: signal expected\n"),
    ("trap SIGBAD", 1, "", "zsh:trap:1: undefined signal: SIGBAD\n"),
    ("trap 777", 1, "", "zsh:trap:1: undefined signal: 777\n"),
    ("trap '' HUP BOGUS USR1; print $?; trap", 0, "1\ntrap -- '' HUP\n", "zsh:trap:1: undefined signal: BOGUS\n"),
    ("trap '' HUP TERM; trap - HUP BOGUS TERM; print $?; trap", 0, "1\ntrap -- '' TERM\n", "zsh:trap:1: undefined signal: BOGUS\n"),
    ("trap -- 'print hi' TERM; trap", 0, "trap -- 'print hi' TERM\n", ""),
    ("trap 'print $?' INT; trap", 0, "trap -- 'print $?' INT\n", ""),
    ("trap \"print 'hello world'\" HUP; trap", 0, "trap -- 'print '\\''hello world'\\' HUP\n", ""),
    ("trap ':' TERM; trap", 0, "trap -- : TERM\n", ""),
    ("trap 'true' ALRM; trap", 0, "trap -- true ALRM\n", ""),
    ("trap 'print a;print b' INT; trap", 0, "trap -- $'print a\\nprint b' INT\n", ""),
    ("trap 'print bye' EXIT; print hello", 0, "hello\nbye\n", ""),
    ("trap 'print status=$?' 0; false", 1, "status=1\n", ""),
    ("trap 'print old' EXIT; trap 'print new' EXIT", 0, "new\n", ""),
    ("trap 'print bad' EXIT; trap - 0; true", 0, "", ""),
    ("trap 'print err:$?' ZERR; false; print after:$?", 0, "err:1\nafter:1\n", ""),
    ("trap 'print error' ERR; false || print caught", 0, "caught\n", ""),
    ("trap 'print fail' ZERR; ! false; true", 0, "", ""),
    ("trap 'print dbg' DEBUG; print before; trap - DEBUG; print after", 0, "dbg\nbefore\ndbg\nafter\n", ""),
    ("trap 'print exit:$?' EXIT; trap 'print err:$?' ZERR; trap 'print debug' DEBUG; false", 1, "debug\nerr:1\nexit:1\n", ""),
    ("trap 'print outer' EXIT; f() { trap 'print inner' EXIT; print body }; f; print done", 0, "body\ninner\ndone\nouter\n", ""),
    ("f() { trap 'print ret:$?' EXIT; return 5 }; f; print status:$?", 0, "ret:5\nstatus:5\n", ""),
    ("trap '' INT; f() { setopt localtraps; trap 'print f' INT; trap }; f; trap", 0, "trap -- 'print f' INT\ntrap -- '' INT\n", ""),
    ("trap '' HUP; f() { setopt localtraps; trap - HUP; trap }; f; trap", 0, "trap -- '' HUP\n", ""),
    ("f() { setopt localtraps; trap 'print err' ZERR; false; true }; f; false", 1, "err\n", ""),
    ("f() { trap 'print global' TERM }; f; trap", 0, "trap -- 'print global' TERM\n", ""),
    ("trap '' INT; (trap); trap", 0, "trap -- '' INT\n", ""),
    ("trap 'print parent' TERM; (trap); trap", 0, "trap -- 'print parent' TERM\n", ""),
    ("trap 'print outer' EXIT; (trap 'print sub' EXIT; print child); print end", 0, "child\nsub\nend\nouter\n", ""),
    ("trap 'print outer' EXIT; (print sub); print end", 0, "sub\nend\nouter\n", ""),
    ("trap '' HUP; (trap - HUP; trap); trap", 0, "trap -- '' HUP\n", ""),
    ("print -r -- \"trap 'print bye' EXIT\" >inc; source ./inc; print after", 0, "after\nbye\n", ""),
    ("print -r -- \"trap '' INT\" >inc; . ./inc; trap", 0, "trap -- '' INT\n", ""),
    ("print -r -- \"trap '' USR1\" >inc; f() { setopt localtraps; source ./inc; trap }; f; trap", 0, "trap -- '' USR1\n", ""),
    ("print -r -- \"trap 'print err' ZERR\" >inc; source ./inc; false; true", 0, "err\n", ""),
    ("times", 0, "TmS.CCs TmS.CCs\nTmS.CCs TmS.CCs\n", ""),
    ("times --", 0, "TmS.CCs TmS.CCs\nTmS.CCs TmS.CCs\n", ""),
    ("times x", 1, "", "zsh:times:1: too many arguments\n"),
    ("times -Q", 1, "", "zsh:times:1: too many arguments\n"),
    ("trap '' KILL STOP; trap", 0, "trap -- '' KILL\ntrap -- '' STOP\n", ""),
    ("trap 'print x' KILL STOP; trap", 0, "trap -- 'print x' KILL\ntrap -- 'print x' STOP\n", ""),
    ("trap '' CLD POLL IOT; trap", 0, "trap -- '' IOT\ntrap -- '' CLD\ntrap -- '' POLL\n", ""),
    ("trap '' IO; trap", 0, "trap -- '' IO\n", ""),
    ("trap '' 29; trap", 0, "trap -- '' POLL\n", ""),
    ("trap '' SIGERR; trap", 0, "trap -- '' ERR\n", ""),
    ("trap '' SIGDEBUG; trap", 0, "trap -- '' DEBUG\n", ""),
    ("trap '' 32 33; trap", 0, "trap -- '' ZERR\ntrap -- '' DEBUG\n", ""),
    ("trap '' 02; trap", 0, "trap -- '' INT\n", ""),
    ("trap '' SIG2; trap", 0, "", "zsh:trap:1: undefined signal: SIG2\n"),
    ("trap '' bad; print $?", 0, "1\n", "zsh:trap:1: undefined signal: bad\n"),
    ("trap '' TERM; trap TERM INT; trap", 0, "", ""),
    ("trap '' EXIT; trap 0; trap", 0, "", ""),
    ("trap 'print a; print b' TERM; trap", 0, "trap -- $'print a\\nprint b' TERM\n", ""),
    ("trap 'print  hello   world' TERM; trap", 0, "trap -- 'print hello world' TERM\n", ""),
    ("trap 'print hi' HUP TERM; trap - HUP; trap", 0, "trap -- 'print hi' TERM\n", ""),
    ("trap '' ZERR ERR; trap", 0, "trap -- '' ERR\n", ""),
    ("kill -l 49 50 51", 0, "RTMIN+15\nRTMAX-14\nRTMAX-13\n", ""),
    ("kill -l IO POLL", 0, "29\n29\n", ""),
    ("kill -s TERM --", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -n 0 --", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -l SIGNAL", 1, "", "zsh:kill:1: unknown signal: SIGNAL\n"),
    ("kill -s sigbad", 1, "", "zsh:kill:1: unknown signal: SIGBAD\nzsh:kill:1: type kill -L for a list of signals\n"),
    ("wait -x", 127, "", "zsh:wait:1: job not found: -x\n"),
    ("kill -q", 1, "", "zsh:kill:1: -q: argument expected\n"),
    ("jobs -rs %1", 127, "", "zsh:jobs:1: %1: no such job\n"),
    ("trap 'print err' ERR; false; true", 0, "err\n", ""),
    ("trap -- '' TERM; trap --", 0, "trap -- '' TERM\n", ""),
    ("setopt rcquotes; trap \"print 'hi'\" INT; trap", 0, "trap -- 'print ''hi''' INT\n", ""),
    ("trap '' HUP; trap - HUP INT; trap", 0, "", ""),
    ("trap '' ZERR; trap '' ERR; trap - ZERR; trap", 0, "", ""),
    ("trap '' ALRM; trap '' 10; trap '' HUP; trap '' TERM; trap", 0, "trap -- '' HUP\ntrap -- '' USR1\ntrap -- '' ALRM\ntrap -- '' TERM\n", ""),
    ("kill -q bad", 1, "", "zsh:kill:1: invalid number: bad\n"),
    ("kill -q 4 -s USR1", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -q 2 -0 %1", 1, "", "zsh:kill:1: %1: no such job\n"),
    ("kill -l bad 1 huh 2", 2, "HUP\nINT\n", "zsh:kill:1: unknown signal: SIGBAD\nzsh:kill:1: unknown signal: SIGHUH\n"),
    ("wait -Q", 127, "", "zsh:wait:1: job not found: -Q\n"),
    ("trap '' 15 SIGINT EXIT; trap", 0, "trap -- '' EXIT\ntrap -- '' INT\ntrap -- '' TERM\n", ""),
    ("trap '' 2; trap - SIGINT; trap", 0, "", ""),
    ("trap 'print a' EXIT; trap -- EXIT; trap", 0, "", ""),
    ("kill -n 9x", 1, "", "zsh:kill:1: invalid signal number: 9x\n"),
    ("kill -s IOT", 1, "", "zsh:kill:1: not enough arguments\n"),
    ("kill -l 28 29 30", 0, "WINCH\nPOLL\nPWR\n", ""),
    ("kill -l sigint bad TERM", 1, "2\n15\n", "zsh:kill:1: unknown signal: SIGBAD\n"),
    ("kill -l 134 139 141 142", 0, "ABRT\nSEGV\nPIPE\nALRM\n", ""),
    ("kill -l 157", 0, "POLL\n", ""),
    ("kill -l 128 0 999", 0, "128\n0\n999\n", ""),
    ("kill -l TRAP", 0, "5\n", ""),
    ("trap '' INT; trap 'print child' INT; trap", 0, "trap -- 'print child' INT\n", ""),
    ("kill -l sigkill KILL term", 0, "9\n9\n15\n", ""),
    ("trap 'print foo' INT; trap -- - INT; trap", 0, "", ""),
];

#[rustfmt::skip]
const ONE: &[Case] = &[
    ("jobs", 0, "[1]  + running    alpha\n", ""),
    ("jobs -r", 0, "[1]  + running    alpha\n", ""),
    ("jobs -s", 0, "", ""),
    ("jobs -rs", 0, "[1]  + running    alpha\n", ""),
    ("jobs -d", 0, "[1]  + running    alpha\n(pwd : ~)\n", ""),
    ("jobs -l", 0, "[1]  + PID running    alpha\n", ""),
    ("jobs -p", 0, "[1]  + PID running    alpha\n", ""),
    ("jobs -lp", 0, "[1]  + PID running    alpha\n", ""),
    ("jobs %1", 0, "[1]  + running    alpha\n", ""),
    ("jobs %al", 0, "[1]  + running    alpha\n", ""),
    ("jobs '%?ph'", 0, "[1]  + running    alpha\n", ""),
    ("jobs %%", 0, "[1]  + running    alpha\n", ""),
    ("jobs %+", 0, "[1]  + running    alpha\n", ""),
    ("jobs %-", 127, "", "zsh:jobs:1: no previous job\n"),
    ("jobs %", 0, "[1]  + running    alpha\n", ""),
    ("jobs alpha", 0, "[1]  + running    alpha\n", ""),
    ("jobs -s %1", 0, "[1]  + running    alpha\n", ""),
    ("jobs %1 %8 %1", 127, "[1]  + running    alpha\n", "zsh:jobs:1: %8: no such job\n"),
    ("jobs %8 %1", 127, "", "zsh:jobs:1: %8: no such job\n"),
    ("kill -0 %1", 0, "", ""),
    ("kill -0 %1 %8 %1", 1, "", "zsh:kill:1: %8: no such job\n"),
    ("disown %1; jobs", 0, "", ""),
    ("disown; wait $p 2>err", 127, "", ""),
    ("disown %1 %8; print $?; jobs", 0, "127\n", "zsh:disown:1: %8: no such job\n"),
];

#[rustfmt::skip]
const TWO: &[Case] = &[
    ("jobs %-", 0, "[1]  - running    alpha\n", ""),
    ("jobs %+", 0, "[2]  + running    beta\n", ""),
    ("jobs %1 %2", 0, "[1]  - running    alpha\n[2]  + running    beta\n", ""),
    ("jobs '%?ta'", 0, "[2]  + running    beta\n", ""),
    ("jobs %- %+", 0, "[1]  - running    alpha\n[2]  + running    beta\n", ""),
    ("disown %1; jobs", 0, "[2]  + running    beta\n", ""),
    ("jobs '%?a'", 0, "[2]  + running    beta\n", ""),
];

#[cfg(not(test))]
#[rustfmt::skip]
const LIVE: &[Case] = &[
    ("jobs -Z title", 0, "", ""),
    ("suspend bogus", 1, "", "zsh:suspend:1: too many arguments\n"),
    ("suspend -f bogus", 1, "", "zsh:suspend:1: too many arguments\n"),
    ("kill -l", 0, "HUP INT QUIT ILL TRAP ABRT BUS FPE KILL USR1 SEGV USR2 PIPE ALRM TERM STKFLT CHLD CONT STOP TSTP TTIN TTOU URG XCPU XFSZ VTALRM PROF WINCH POLL PWR SYS RTMIN RTMIN+1 RTMIN+2 RTMIN+3 RTMIN+4 RTMIN+5 RTMIN+6 RTMIN+7 RTMIN+8 RTMIN+9 RTMIN+10 RTMIN+11 RTMIN+12 RTMIN+13 RTMIN+14 RTMIN+15 RTMAX-14 RTMAX-13 RTMAX-12 RTMAX-11 RTMAX-10 RTMAX-9 RTMAX-8 RTMAX-7 RTMAX-6 RTMAX-5 RTMAX-4 RTMAX-3 RTMAX-2 RTMAX-1 RTMAX\n", ""),
    ("COLUMNS=90; kill -L", 0, " 1 HUP         2 INT         3 QUIT        4 ILL         5 TRAP        6 ABRT      \n 7 BUS         8 FPE         9 KILL       10 USR1       11 SEGV       12 USR2      \n13 PIPE       14 ALRM       15 TERM       16 STKFLT     17 CHLD       18 CONT      \n19 STOP       20 TSTP       21 TTIN       22 TTOU       23 URG        24 XCPU      \n25 XFSZ       26 VTALRM     27 PROF       28 WINCH      29 POLL       30 PWR       \n31 SYS        34 RTMIN      35 RTMIN+1    36 RTMIN+2    37 RTMIN+3    38 RTMIN+4   \n39 RTMIN+5    40 RTMIN+6    41 RTMIN+7    42 RTMIN+8    43 RTMIN+9    44 RTMIN+10  \n45 RTMIN+11   46 RTMIN+12   47 RTMIN+13   48 RTMIN+14   49 RTMIN+15   50 RTMAX-14  \n51 RTMAX-13   52 RTMAX-12   53 RTMAX-11   54 RTMAX-10   55 RTMAX-9    56 RTMAX-8   \n57 RTMAX-7    58 RTMAX-6    59 RTMAX-5    60 RTMAX-4    61 RTMAX-3    62 RTMAX-2   \n63 RTMAX-1    64 RTMAX\n", ""),
    ("kill -0 $$ bad $$", 1, "", "zsh:kill:1: invalid pid: bad\n"),
    ("kill -n 0 $$", 0, "", ""),
    ("kill -s 0 $$", 0, "", ""),
    ("trap 'print got' USR1; kill -s USR1 $$", 0, "got\n", ""),
    ("trap 'print got' USR1; kill -n 10 $$", 0, "got\n", ""),
    ("trap 'print got' USR2; kill -sigusr2 $$", 0, "got\n", ""),
    ("trap '' USR1; kill -USR1 $$; print alive", 0, "alive\n", ""),
    ("(exit 7) & wait $!", 7, "", ""),
    ("(exit 9) & p=$!; wait $p; print $?; wait $p 2>err", 127, "9\n", ""),
    ("(exit 17) & p=$!; while jobs >listing; [[ -s listing ]]; do :; done; jobs; wait $p", 17, "", ""),
    ("(exit 19) & p=$!; while jobs >listing; [[ -s listing ]]; do :; done; wait; wait $p", 19, "", ""),
    ("(exit 21) & p=$!; while jobs >listing; [[ -s listing ]]; do :; done; wait 99999999 $p", 21, "", "zsh:wait:1: pid 99999999 is not a child of this shell\n"),
    ("(exit 23) & p=$!; wait $p 99999999", 127, "", "zsh:wait:1: pid 99999999 is not a child of this shell\n"),
    ("(exit 25) & p=$!; wait $p $p 2>err", 127, "", ""),
    ("jobs -Z -- x", 0, "", ""),
    // Acknowledge each delivery through a file. If the first signal arrives
    // before wait, the child sends another. Release it before ignoring USR1
    // so it cannot be left waiting for an acknowledgement.
    ("n=0; parent=$$; trap '(( ++n )); : >ack$n' USR1; (i=0; while [[ ! -e stop ]]; do (( ++i )); kill -USR1 $parent || exit 93; until [[ -e ack$i || -e stop ]]; do :; done; done; exit 27) & p=$!; wait $p; rc=$?; : >stop; trap '' USR1; wait $p; print $rc:$?", 0, "138:27\n", ""),
    ("kill -n 0 -q 3 $$", 0, "", ""),
    ("kill -q 1 -0 $$", 0, "", ""),
    ("trap 'print got' USR1; kill -q 7 -USR1 $$", 0, "got\n", ""),
    ("parent=$$; trap ': >received' USR1; (kill -q 37 -USR1 $parent || exit 93; until [[ -e received ]]; do :; done) & wait; [[ -e received ]] && print queued", 0, "queued\n", ""),
    ("kill -q 7 -s 0 $$", 0, "", ""),
    ("kill -q 3 -0 -- $$", 0, "", ""),
    ("kill -q 5 -n 0 $$", 0, "", ""),
    ("(exit 8) & p=$!; while jobs >listing; [[ -s listing ]]; do :; done; wait %1; wait $p", 8, "", "zsh:wait:1: %1: no such job\n"),
];

// Deliberate fork diagnostics required by A05execution, B11kill and W02jobs.
// Check the original release wording separately against 5.9.3.
#[cfg(not(test))]
#[rustfmt::skip]
const RELEASE: &[(&str, &str)] = &[
    ("fg", "zsh:fg:1: no job control in this shell.\n"),
    ("fg %1", "zsh:fg:1: no job control in this shell.\n"),
    ("fg %1 %2", "zsh:fg:1: no job control in this shell.\n"),
    ("bg", "zsh:bg:1: no job control in this shell.\n"),
    ("bg %+", "zsh:bg:1: no job control in this shell.\n"),
    ("bg %1 %-", "zsh:bg:1: no job control in this shell.\n"),
    ("wait %-", "zsh:wait:1: no previous job\n"),
    ("wait %+", "zsh:wait:1: no current job\n"),
    ("wait %%", "zsh:wait:1: no current job\n"),
    ("wait %", "zsh:wait:1: no current job\n"),
    ("kill -l 6term sig6term", "zsh:kill:1: unknown signal: SIGterm\nzsh:kill:1: unknown signal: SIG6TERM\n"),
    ("kill -- bad", "zsh:kill:1: illegal pid: bad\n"),
    ("kill -0 a b c", "zsh:kill:1: illegal pid: a\nzsh:kill:1: illegal pid: b\nzsh:kill:1: illegal pid: c\n"),
    ("kill -0 ''", "zsh:kill:1: illegal pid: \n"),
    ("kill -n 0 bad", "zsh:kill:1: illegal pid: bad\n"),
    ("kill -s 0 bad", "zsh:kill:1: illegal pid: bad\n"),
    ("kill -0 $$ bad $$", "zsh:kill:1: illegal pid: bad\n"),
];
