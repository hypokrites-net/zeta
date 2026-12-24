//! TMOUT and `sched` while the line editor waits in a real terminal.
use std::{
    ffi::OsStr,
    io::{self, Read, Write},
    sync::mpsc::{self, RecvTimeoutError},
    time::Duration,
};

/// Type `setup`, then `keys` with pauses at the prompt that follows, and wait
/// for the shell to end. Returns its status and what the terminal showed.
fn idle_shell(setup: &str, keys: &[&str]) -> (String, String) {
    let shell = env!("CARGO_BIN_EXE_zeta");
    let home = tempfile::tempdir().unwrap();
    let path = Some(home.path().as_os_str());
    let (send, output) = mpsc::channel();
    let (ended, wait) = mpsc::channel::<()>();
    let result = zeta_exec::drive_pty_with_args(
        OsStr::new(shell),
        &[OsStr::new("-if")],
        home.path(),
        &[
            ("HOME", path),
            ("USERPROFILE", path),
            ("LOCALAPPDATA", path),
            ("XDG_CACHE_HOME", path),
            ("LIMINAL_IPC_DIR", path),
        ],
        |mut terminal, input| {
            std::thread::spawn(move || {
                let mut bytes = [0; 4096];
                // Linux returns EIO when the shell has closed the terminal.
                while let Ok(n @ 1..) = terminal.read(&mut bytes) {
                    if send.send(bytes[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
            // The terminal echoes the quotes, the prompt has none.
            input.write_all(format!("print -n $$ >pid; {setup}; PS1=RE''ADY\r").as_bytes())?;
            let mut shown = Vec::new();
            while !String::from_utf8_lossy(&shown).contains("READY") {
                let more = output.recv_timeout(Duration::from_secs(30));
                shown.extend(more.map_err(io::Error::other)?);
            }
            // A shell that does not end by itself is killed, so that the test
            // fails and leaves nothing behind.
            let pid = std::fs::read_to_string(home.path().join("pid"))?;
            std::thread::spawn(move || {
                if wait.recv_timeout(Duration::from_secs(15)) == Err(RecvTimeoutError::Timeout) {
                    let _ = std::process::Command::new(shell)
                        .args(["-fc", "kill -KILL $1", "sh", &pid])
                        .status();
                }
            });
            for (i, keys) in keys.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(1800));
                }
                input.write_all(keys.as_bytes())?;
            }
            Ok(())
        },
    );
    drop(ended);
    let status = result.map_or_else(|error| error.to_string(), |()| "0".into());
    let mut shown = Vec::new();
    while let Ok(more) = output.recv_timeout(Duration::from_secs(1)) {
        shown.extend(more);
    }
    let status = status.replace("shell exited with status ", "");
    (status, String::from_utf8_lossy(&shown).into_owned())
}

/// Run each case in a shell of its own, all at the same time.
fn together<T: Sync>(cases: &[T], check: impl Fn(&T) + Sync) {
    std::thread::scope(|scope| {
        for case in cases {
            scope.spawn(|| check(case));
        }
    });
}

fn widget(body: &str) -> String {
    format!("w() {{ {body} }}; zle -N w; bindkey '^T' w")
}

#[test]
fn an_idle_shell_ends_after_tmout_whatever_the_editor_waits_for() {
    let cases = [
        ("TMOUT=0+1".to_owned(), "abc"),
        // The rest of a key sequence.
        ("TMOUT=1".into(), "\x18"),
        ("TMOUT=1".into(), "\x12abc"),
        (widget("zle .read-command") + "; TMOUT=1", "\x14"),
        (widget("zle .recursive-edit") + "; TMOUT=1", "\x14"),
        (widget("zle .recursive-edit") + "; TMOUT=1", "\x14\x18"),
        (widget("read -k key") + "; TMOUT=1", "\x14"),
        ("TMOUT=1; v() { local v; vared v; print no }".into(), "v\r"),
    ];
    together(&cases, |(setup, keys)| {
        let setup = format!("trap \"print by''e\" EXIT; {setup}");
        let (status, shown) = idle_shell(&setup, &[keys]);
        assert_eq!(status, "14", "{setup}: {shown:?}");
        let (_, after) = shown.split_once(": timeout").expect(&shown);
        assert!(after.contains("bye"), "{setup}: {shown:?}");
        assert!(!shown.contains("interrupted"), "{setup}: {shown:?}");
    });
}

#[test]
fn every_key_puts_off_the_end() {
    let command = "zle .read-command";
    let cases = [
        ("TMOUT=3".to_owned(), ["a", "b", "\x15exit 7\r"]),
        // The character after ^V.
        ("TMOUT=3".into(), ["\x16", "a", "\x15exit 7\r"]),
        (
            widget("read -k a; read -k b; exit 7") + "; TMOUT=3",
            ["\x14", "a", "b"],
        ),
        (
            widget(&format!("{command}; {command}; exit 7")) + "; TMOUT=3",
            ["\x14", "a", "b"],
        ),
    ];
    together(&cases, |(setup, keys)| {
        let (status, shown) = idle_shell(setup, keys);
        assert_eq!(status, "7", "{setup}: {shown:?}");
    });
}

#[test]
fn the_alarm_trap_and_scheduled_commands_run_while_the_editor_waits() {
    let twice = "TMOUT=1; TRAPALRM() { ((++n == 2)) && exit 3 }";
    let cases = [
        (twice.to_owned(), "abc", "3"),
        (widget("read -k key") + "; " + twice, "\x14", "3"),
        (widget("zle .read-command") + "; " + twice, "\x14", "3"),
        ("sched +1 'sched +1 exit 5'".into(), "abc", "5"),
    ];
    together(&cases, |(setup, keys, status)| {
        let (ended, shown) = idle_shell(setup, &[keys]);
        assert_eq!(ended, *status, "{setup}: {shown:?}");
        assert!(!shown.contains("timeout"), "{setup}: {shown:?}");
    });
}
