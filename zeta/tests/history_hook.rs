// SPDX-License-Identifier: 0BSD
//! The hook `zshaddhistory`, and which typed lines the history keeps. Every
//! expected answer was printed by zsh 5.9.3.
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
mod common;

/// The start of every `.zshrc` here.
const RC: &str = r"unsetopt promptsp promptcr
PS1= PS2=
HISTFILE=$ZDOTDIR/hist HISTSIZE=100 SAVEHIST=100
unsetopt sharehistory extendedhistory
rt() { return $1 }
";

/// What a session with these typed lines prints, and the files it leaves in
/// its folder. The times of an extended history are cut out.
fn session(rc: &str, input: &str) -> String {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    // Where add-zsh-hook is.
    let functions = concat!(env!("CARGO_MANIFEST_DIR"), "/../functions").replace('\\', "/");
    let start = format!("{RC}fpath=('{functions}' $fpath)\n");
    fs::write(path.join(".zshrc"), start + rc).unwrap();
    fs::write(path.join("input"), input).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
    common::isolate(&mut command, path);
    let result = command
        .current_dir(path)
        .args(["-di", "+m"])
        .stdin(fs::File::open(path.join("input")).unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace('\r', "");
    let mut shown = format!(
        "OUT\n{}ERR\n{}STATUS {}\n",
        text(&result.stdout),
        text(&result.stderr),
        result.status.code().unwrap_or(-1)
    );
    let mut files: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|file| file.is_file() && file.metadata().unwrap().len() > 0)
        .collect();
    files.sort();
    for file in files {
        let name = file.file_name().unwrap().to_str().unwrap();
        if name != ".zshrc" && name != "input" && !name.ends_with(".zeta-lock") {
            let written = text(&fs::read(&file).unwrap());
            shown.push_str(&format!("FILE {name}\n{written}"));
        }
    }
    without_times(&shown)
}

/// `: 1700000000:0;print a` becomes `: T:0;print a`.
fn without_times(text: &str) -> String {
    let cut = |line: &str| {
        let time = line.strip_prefix(": ")?.split(':').next()?;
        let digits = time.len() == 10 && time.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| format!(": T{}", &line[2 + time.len()..]))
    };
    text.split_inclusive('\n')
        .map(|line| cut(line).unwrap_or_else(|| line.to_owned()))
        .collect()
}

/// Only the messages of the standard error. An expanded line is shown there
/// too, but on the terminal where there is one.
fn without_echo(text: &str) -> String {
    let (out, rest) = text.split_once("\nERR\n").unwrap();
    let (messages, rest) = rest.split_once("STATUS ").unwrap();
    let messages: String = messages
        .split_inclusive('\n')
        .filter(|line| line.contains(": "))
        .collect();
    format!("{out}\nERR\n{messages}STATUS {}", rest.trim_end())
}

/// Each case is a `.zshrc`, the typed lines, and what zsh made of them.
#[test]
fn the_history_keeps_the_lines_that_zsh_keeps() {
    let text = include_str!("history_hook_5_9_3.txt").replace('\r', "");
    let cases: Vec<_> = text.split("=== ").skip(1).collect();
    assert_eq!(cases.len(), 128);
    let next = Mutex::new(cases.iter());
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let Some(case) = next.lock().unwrap().next() else {
                        break;
                    };
                    // Windows has no signal to send. The key ^C is tested below.
                    if cfg!(windows) && case.contains("kill -INT") {
                        continue;
                    }
                    let (name, case) = case.split_once('\n').unwrap();
                    let mut parts = case.splitn(3, "---\n");
                    let mut part = || parts.next().unwrap();
                    let (rc, input, expected) = (part(), part(), without_echo(part()));
                    let shown = without_echo(&session(rc, input));
                    if shown != expected {
                        let text = format!("{name}\nzsh:\n{expected}\nzeta:\n{shown}\n");
                        wrong.lock().unwrap().push(text);
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Press keys at a terminal, each when the text before it has appeared, and
/// return what the functions wrote with `L`.
fn typed(rc: &str, steps: &[(&str, &str)]) -> String {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let start = "PS1='R> ' PS2='C> '\nunsetopt promptsp\n\
         HISTFILE=$ZDOTDIR/hist HISTSIZE=100 SAVEHIST=100\n\
         L() { print -r -- \"$@\" >>$ZDOTDIR/log }\nrt() { return $1 }\n";
    fs::write(path.join(".zshrc"), format!("{start}{rc}")).unwrap();
    let mut variables = vec![
        ("HISTFILE", None),
        ("TERM", Some(OsStr::new("xterm"))),
        #[cfg(unix)]
        ("PATH", Some(OsStr::new("/usr/bin:/bin"))),
    ];
    for name in [
        "HOME",
        "ZDOTDIR",
        "XDG_CACHE_HOME",
        "LOCALAPPDATA",
        "USERPROFILE",
        "APPDATA",
    ] {
        variables.push((name, Some(path.as_os_str())));
    }
    zeta_exec::drive_pty_with_args(
        OsStr::new(env!("CARGO_BIN_EXE_zeta")),
        &[OsStr::new("-di")],
        path,
        &variables,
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
            let mut seen = 0;
            for (text, keys) in steps.iter().chain(&[("R> ", "exit 0\r")]) {
                let deadline = Instant::now() + Duration::from_secs(20);
                loop {
                    let output = output.lock().unwrap();
                    if let Some(at) = output[seen..].find(text) {
                        seen += at + text.len();
                        break;
                    }
                    if Instant::now() >= deadline {
                        let error = format!("no {text:?} in {:?}", &output[seen..]);
                        return Err(io::Error::other(error));
                    }
                    drop(output);
                    std::thread::sleep(Duration::from_millis(5));
                }
                // The shell gives the terminal away and takes it back.
                std::thread::sleep(Duration::from_millis(100));
                io::Write::write_all(input, keys.as_bytes())?;
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}\n{}", log(path)));
    log(path)
}

fn log(home: &Path) -> String {
    let text = fs::read_to_string(home.join("log")).unwrap_or_default();
    text.replace('\r', "")
}

/// ^C ends the hook and takes the line along, and nobody waits any longer.
#[test]
fn an_interrupt_in_the_hook_takes_the_line_back() {
    let shown = typed(
        r#"
zshaddhistory() {
  L "hook ${(qqqq)1} $? $HISTCMD"
  [[ $1 = *stop* ]] && { print u'':p; read -r x; L never }
  return 0
}
later() { L later }
zshaddhistory_functions=(later)
preexec() { L "preexec $1 $HISTCMD" }
precmd() { L "precmd $? $HISTCMD" }
"#,
        &[
            ("R> ", "rt 5\r"),
            ("R> ", "L stop\r"),
            ("u:p", "\x03"),
            ("R> ", "L status $?\r"),
            ("R> ", "L all $(fc -ln 1)\r"),
        ],
    );
    assert_eq!(
        shown,
        r"precmd 0 1
hook $'rt 5\n' 0 0
later
preexec rt 5 1
precmd 5 2
hook $'L stop\n' 5 1
precmd 5 3
hook $'L status $?\n' 5 2
later
preexec L status $? 2
status 5
precmd 0 3
hook $'L all $(fc -ln 1)\n' 0 2
later
preexec L all $(fc -ln 1) 3
all rt 5 L status $?
precmd 0 4
hook $'exit 0\n' 0 3
later
preexec exit 0 4
"
    );
}

/// `${name?}` ends a line whose hook runs into it. An earlier one does not count
/// when ^Z ends the hook: the line runs.
#[cfg(unix)]
#[test]
fn a_stop_in_the_hook_lets_the_line_run() {
    let shown = typed(
        r#"
setopt monitor nocheckjobs
zshaddhistory() { [[ $1 = *stop* ]] && { print u'':p; sleep 60 }; return 0 }
precmd() { L "precmd $? $HISTCMD" }
"#,
        &[
            ("R> ", "L a ${nope?x}\r"),
            ("R> ", "L stop\r"),
            ("u:p", "\x1a"),
            ("R> ", "L b; kill -9 %1\r"),
        ],
    );
    assert_eq!(
        shown,
        "precmd 0 1\nprecmd 1 2\nstop\nprecmd 0 3\nb\nprecmd 0 3\n"
    );
}

/// ^P finds a refused line until the next one comes. An empty line leaves it
/// there, one that begins with a space takes it away.
#[test]
fn a_refused_line_is_at_hand_until_the_next() {
    let shown = typed(
        r#"zshaddhistory() { L "hook ${(qqqq)1} $HISTCMD"; [[ $1 != *no* ]] }"#,
        &[
            ("R> ", "L a\r"),
            ("R> ", "L no 1\r"),
            ("R> ", "\x10 again\r"),
            ("R> ", "\x10\x10\r"),
            ("R> ", "L no 2\r"),
            ("R> ", "\r"),
            ("R> ", "\x10 x\r"),
            ("R> ", " \r"),
            ("R> ", "\x10 y\r"),
            ("R> ", "L all $(fc -ln 1)\r"),
        ],
    );
    assert_eq!(
        shown,
        r"hook $'L a\n' 0
a
hook $'L no 1\n' 1
no 1
hook $'L no 1 again\n' 2
no 1 again
hook $'L a\n' 2
a
hook $'L no 2\n' 2
no 2
hook $'\n' 3
hook $'L no 2 x\n' 3
no 2 x
hook $' \n' 3
hook $'L a y\n' 2
a y
hook $'L all $(fc -ln 1)\n' 3
all L a L a L a y
hook $'exit 0\n' 4
"
    );
}

/// ^C at the second prompt leaves what was typed so far in the history. The
/// hook is asked about that too.
#[test]
fn an_unfinished_line_that_is_taken_back_stays() {
    let shown = typed(
        r#"zshaddhistory() { L "hook ${(qqqq)1} $? $HISTCMD"; [[ $1 != *no* ]] }"#,
        &[
            ("R> ", "L a\r"),
            ("R> ", "if L !!\r"),
            ("C> ", "\x03"),
            ("R> ", "{ L no\r"),
            ("C> ", "\x03"),
            ("R> ", "'one\r"),
            ("C> ", "\x03"),
            ("R> ", "\x10; }\r"),
            ("R> ", "L all $(fc -ln 1)\r"),
        ],
    );
    assert_eq!(
        shown,
        r"hook $'L a\n' 0 0
a
hook $'if L L a\n' 130 1
hook $'{ L no\n' 130 2
hook $'\'one\n' 130 3
hook $'{ L no; }\n' 130 3
no
hook $'L all $(fc -ln 1)\n' 0 3
all L a if L L a
hook $'exit 0\n' 0 3
"
    );
}
