// SPDX-License-Identifier: BSD-3-Clause
//! What a widget reads, and the editor that `vared` starts, typed at a
//! terminal. The expected text is zsh 5.9.3's: run the program of these tests
//! with ZETA_ORACLE_ZSH naming a zsh to compare that one.
//! `editor_input_5_9_3.txt` has blocks: a name after `#`, `! unix` for what
//! Windows does not have, what is run before after `:`, keys that are typed at
//! once after `>`, each with what it makes the widgets write after `=`.
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    process::Command,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

/// `end_of_file_5_9.txt`, what ^D does on an empty line, was recorded with
/// zsh 5.9.
const CASES: &str = concat!(
    include_str!("editor_input_5_9_3.txt"),
    "\n",
    include_str!("end_of_file_5_9.txt")
);
const COMMON: &str = r#"
unsetopt beep listbeep; PS1='' PS2='' RPS1='' HISTSIZE=100 KEYTIMEOUT=2
OUT=$PWD/out
note() { print -r -- "$*" >>$OUT }
hook() { note "${WIDGET#zle-} $LASTWIDGET $KEYMAP ($*) ${(qqqq)BUFFER} $CURSOR $((HISTNO-HISTCMD))" }
snap() { hook "$@" }
zle -N snap; bindkey '^F' snap; bindkey -a '^F' snap; bindkey -M viins '^F' snap
all() { local w; for w; do zle -N zle-$w hook; done }
print -s 'echo one'; print -s 'echo two'; print -s 'print three'
"#;

fn shell() -> OsString {
    std::env::var_os("ZETA_ORACLE_ZSH").unwrap_or_else(|| env!("CARGO_BIN_EXE_zeta").into())
}

fn kill(pid: &str) {
    let _ = Command::new(env!("CARGO_BIN_EXE_zeta"))
        .args(["-fc", &format!("kill -KILL {pid}")])
        .status();
}

fn typed(keys: &str) -> Vec<u8> {
    let mut out = vec![];
    let mut bytes = keys.replace("\\e", "\x1b").into_bytes().into_iter();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'^' => match bytes.next().unwrap() {
                b'?' => 127,
                c => c & 31,
            },
            _ => b,
        });
    }
    out
}

/// What the widgets of a block write, at a terminal of its own.
fn answer(block: &str) -> io::Result<String> {
    let home = tempfile::tempdir()?;
    let path = home.path().as_os_str();
    let read = |name: &str| fs::read_to_string(home.path().join(name)).unwrap_or_default();
    let setup = block.lines().filter_map(|line| line.strip_prefix(": "));
    let setup = setup.collect::<Vec<_>>().join("\n");
    let driver = format!("{COMMON}{setup}\nprint $$ >pid\n:>$OUT\n");
    fs::write(home.path().join("driver"), driver)?;
    // Wait until as many lines are there, but not for ever.
    let lines = |name: &str, count: usize| {
        let end = Instant::now() + Duration::from_secs(20);
        while read(name).lines().count() < count && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        read(name).lines().count() >= count
    };
    let (_running, gone) = mpsc::channel::<()>();
    let ended = zeta_exec::drive_pty_with_args(
        &shell(),
        &[OsStr::new("-f"), OsStr::new("-i")],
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
            std::thread::spawn(move || {
                let mut bytes = [0; 4096];
                // Linux returns EIO at slave close.
                while matches!(reader.read(&mut bytes), Ok(1..)) {}
            });
            input.write_all(b". ./driver\r")?;
            lines("pid", 1);
            std::thread::sleep(Duration::from_millis(200));
            let mut expected = 0;
            for line in block.lines() {
                if line.starts_with("= ") {
                    expected += 1;
                    if !lines("out", expected) {
                        // The rest would be waited for as long.
                        break;
                    }
                } else if let Some(time) = line.strip_prefix("> sleep ") {
                    std::thread::sleep(Duration::from_secs_f64(time.parse().unwrap()));
                } else if let Some(keys) = line.strip_prefix("> ") {
                    std::thread::sleep(Duration::from_millis(60));
                    input.write_all(&typed(keys))?;
                }
            }
            std::thread::sleep(Duration::from_millis(60));
            let pid = read("pid").trim().to_owned();
            kill(&pid);
            // A process that is left would be waited for without end.
            std::thread::spawn(move || {
                let time = gone.recv_timeout(Duration::from_secs(20));
                if time == Err(mpsc::RecvTimeoutError::Timeout) {
                    kill(&pid);
                }
            });
            Ok(())
        },
    );
    if read("pid").is_empty() {
        // It did not even begin. Otherwise its status is that of `kill`.
        ended?;
    }
    Ok(read("out").replace('\r', ""))
}

#[test]
fn widgets_and_vared_read_as_in_zsh() {
    let cases = CASES.replace('\r', "");
    let blocks: Vec<_> = cases
        .split("\n\n")
        .filter(|block| cfg!(unix) || !block.contains("\n! unix"))
        .collect();
    let next = Mutex::new(blocks.iter());
    let failures = Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let Some(block) = next.lock().unwrap().next() else {
                        break;
                    };
                    let expected = block.lines().filter_map(|line| line.strip_prefix("= "));
                    let expected = expected.map(|line| format!("{line}\n")).collect::<String>();
                    let found = answer(block).unwrap_or_else(|error| error.to_string());
                    if found != expected {
                        let name = block.lines().next().unwrap();
                        let text = format!("{name}\nwant\n{expected}got\n{found}");
                        failures.lock().unwrap().push(text);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(
        failures.is_empty(),
        "{} of {} differ\n{}",
        failures.len(),
        blocks.len(),
        failures.join("\n")
    );
}
