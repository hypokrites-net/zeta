// SPDX-License-Identifier: BSD-3-Clause
//! A start that runs `compinit`: a question is asked where its answer is
//! typed, and the dump of the completions is renewed without a file left
//! beside it, at a terminal and without one.
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[cfg(windows)]
mod common;

/// Type at a terminal, each keys when the text before them has appeared, and
/// return what the terminal showed. `R> ` is the prompt.
fn typed(home: &Path, rc: &str, steps: &[(&str, &str)]) -> String {
    let start = "PS1='R> ' PS2=\nunsetopt promptsp\n";
    fs::write(home.join(".zshrc"), format!("{start}{rc}")).unwrap();
    let mut variables = vec![("TERM", Some(OsStr::new("xterm")))];
    for name in [
        "HOME",
        "ZDOTDIR",
        "XDG_CACHE_HOME",
        "LOCALAPPDATA",
        "USERPROFILE",
        "APPDATA",
    ] {
        variables.push((name, Some(home.as_os_str())));
    }
    let shown = Arc::new(Mutex::new(String::new()));
    let screen = Arc::clone(&shown);
    let ended = zeta_exec::drive_pty_with_args(
        OsStr::new(env!("CARGO_BIN_EXE_zeta")),
        &[OsStr::new("-di")],
        home,
        &variables,
        |mut reader, input| {
            std::thread::spawn(move || {
                let mut bytes = [0; 4096];
                // Linux returns EIO at slave close.
                while let Ok(length @ 1..) = reader.read(&mut bytes) {
                    let text = String::from_utf8_lossy(&bytes[..length]);
                    screen.lock().unwrap().push_str(&text);
                }
            });
            let mut seen = 0;
            for (text, keys) in steps.iter().chain(&[("R> ", "exit 0\r")]) {
                let deadline = Instant::now() + Duration::from_secs(30);
                loop {
                    let shown = shown.lock().unwrap();
                    if let Some(at) = shown[seen..].find(text) {
                        seen += at + text.len();
                        break;
                    }
                    if Instant::now() >= deadline {
                        let error = format!("no {text:?} in {:?}", &shown[seen..]);
                        drop(shown);
                        // Whatever the start file still asks gets an answer,
                        // so that the shell comes to its prompt and can end.
                        for _ in 0..20 {
                            let _ = io::Write::write_all(input, b"\r");
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        return Err(io::Error::other(error));
                    }
                    drop(shown);
                    std::thread::sleep(Duration::from_millis(5));
                }
                io::Write::write_all(input, keys.as_bytes())?;
            }
            Ok(())
        },
    );
    let shown = shown.lock().unwrap().clone();
    if let Err(error) = ended {
        panic!("{error}\n{shown}");
    }
    shown
}

/// `compinit` asks whether to go on with folders that others can write to. A
/// start file that sends its messages away, as `compinit 2>/dev/null` does,
/// must not hide the question: the shell would wait for a key at an empty
/// screen. zsh 5.9.3 shows all of these on the terminal.
#[test]
fn a_question_is_asked_at_the_terminal_whatever_the_error_stream_is() {
    let home = tempfile::tempdir().unwrap();
    let rc = r#"read -q "?one? " 2>/dev/null; print " 1=$REPLY"
read -q "?two? " >/dev/null 2>&1; print " 2=$REPLY"
read -k "?three? " 2>/dev/null; print " 3=$REPLY"
read -q "?four? " </dev/null 2>/dev/null; print " 4=$REPLY"
read "?five? " 2>/dev/null; print " 5=$REPLY"
print " 6=$(read "?six? " 2>&1; print -n $REPLY)"
print " 7=$(read -q "?seven? " 2>&1)"
"#;
    let shown = typed(
        home.path(),
        rc,
        &[
            ("one?", "y"),
            ("1=y", ""),
            ("two?", "n"),
            ("2=n", ""),
            ("three?", "k"),
            ("3=k", ""),
            ("four?", "y"),
            ("4=y", ""),
            ("five?", "word\r"),
            // A subshell asks on its standard error, but for a key.
            ("5=word", "more\r"),
            ("6=six? more", ""),
            ("seven?", "y"),
            ("7=", ""),
        ],
    );
    assert!(!shown.contains("7=seven"), "{shown}");
}

/// The dump as an older zeta or another set of functions left it.
#[cfg(windows)]
const OLD: &str = "#files: 0\tversion: 0\n";

/// A home whose `.zshrc` runs `compinit` with two completions and the `mv` of
/// zsh/files, which `compdump` gets on Windows where no program has the name.
#[cfg(windows)]
fn home(rc: &str) -> (tempfile::TempDir, String) {
    // Under its long name: `compinit` counts no files, in zsh neither, in a
    // folder like `RUNNER~1`, for `~` excludes in its pattern.
    let temporary = std::env::temp_dir().canonicalize().unwrap();
    let temporary = temporary.to_str().unwrap().trim_start_matches(r"\\?\");
    let home = tempfile::tempdir_in(temporary).unwrap();
    let functions = home.path().join("functions");
    fs::create_dir(&functions).unwrap();
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../functions");
    for name in ["compinit", "compdump", "compaudit", "compinstall"] {
        fs::copy(ours.join(name), functions.join(name)).unwrap();
    }
    for name in ["one", "two"] {
        let text = format!("#compdef {name}\n_message {name}\n");
        fs::write(functions.join(format!("_{name}")), text).unwrap();
    }
    let rc = format!(
        "zmodload zsh/files\nfpath=($ZDOTDIR/functions)\n{rc}\n\
         autoload -Uz compinit\ncompinit -u\nprint started $_comps[two]\n"
    );
    (home, rc)
}

/// The names in the home that begin like the dump, and the dump.
#[cfg(windows)]
fn dumps(home: &Path) -> (Vec<String>, String) {
    let mut names: Vec<_> = fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(".zcompdump"))
        .collect();
    names.sort();
    let dump = fs::read_to_string(home.join(".zcompdump")).unwrap_or_default();
    (names, dump)
}

/// Start once without a terminal and once at one. `prepare` makes the state
/// before each start and may keep something until the shell has ended.
#[cfg(windows)]
fn starts<T>(rc: &str, prepare: impl Fn(&Path) -> T) -> Vec<(Vec<String>, String)> {
    let mut found = vec![];
    for terminal in [false, true] {
        let (home, rc) = home(rc);
        let path = home.path();
        let kept = prepare(path);
        if terminal {
            let shown = typed(path, &rc, &[("started _two", "")]);
            assert!(shown.contains("started _two"), "{shown}");
        } else {
            fs::write(path.join(".zshrc"), format!("PS1= PS2=\n{rc}")).unwrap();
            fs::write(path.join("input"), "print typed\n").unwrap();
            let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_zeta"));
            common::isolate(&mut command, path);
            let result = command
                .current_dir(path)
                .args(["-di", "+m"])
                .stdin(fs::File::open(path.join("input")).unwrap())
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&result.stdout).replace('\r', "");
            let messages = String::from_utf8_lossy(&result.stderr);
            assert_eq!(out, "started _two\ntyped\n", "{messages}");
            assert_eq!(result.status.code(), Some(0), "{messages}");
        }
        drop(kept);
        found.push(dumps(path));
    }
    found
}

/// rename(2) replaces a file that nobody may write to, and so does zsh on
/// Linux with a dump like that. Windows refused, the dump stayed old, and
/// every start read all completions again and left one more file.
#[cfg(windows)]
#[test]
fn a_dump_that_is_read_only_is_renewed() {
    let found = starts("", |home| {
        let dump = home.join(".zcompdump");
        fs::write(&dump, OLD).unwrap();
        let mut rights = fs::metadata(&dump).unwrap().permissions();
        rights.set_readonly(true);
        fs::set_permissions(dump, rights).unwrap();
    });
    for (names, dump) in found {
        assert_eq!(names, [".zcompdump"]);
        assert!(dump.starts_with("#files: 2\t"), "{dump}");
        assert!(dump.contains("'two' '_two'"), "{dump}");
    }
}

/// Windows moves no file over one that another program has open and does not
/// share. The old dump stays then, the new one is not left beside it, and
/// the start goes on.
#[cfg(windows)]
#[test]
fn a_dump_that_another_program_has_open_stays_and_nothing_is_left() {
    use std::os::windows::fs::OpenOptionsExt;
    let found = starts("", |home| {
        let dump = home.join(".zcompdump");
        fs::write(&dump, OLD).unwrap();
        // Others may read it, not write or delete it.
        fs::File::options()
            .read(true)
            .share_mode(1)
            .open(dump)
            .unwrap()
    });
    for (names, dump) in found {
        assert_eq!(names, [".zcompdump"]);
        assert_eq!(dump, OLD);
    }
}

/// The same after an `mv` of any other kind that could not do it.
#[cfg(windows)]
#[test]
fn a_dump_that_was_not_moved_is_not_left() {
    let found = starts("mv() { return 1 }", |home| {
        fs::write(home.join(".zcompdump"), OLD).unwrap();
    });
    for (names, dump) in found {
        assert_eq!(names, [".zcompdump"]);
        assert_eq!(dump, OLD);
    }
    // Without a dump there is none afterwards.
    let found = starts("mv() { return 1 }", |_| {});
    for (names, _) in found {
        assert_eq!(names, [""; 0]);
    }
}
