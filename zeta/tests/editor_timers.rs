//! TMOUT and `sched` while the line editor waits in a real terminal.
use std::{
    ffi::OsStr,
    io::{self, Read, Write},
    sync::mpsc,
    time::Duration,
};

/// Type `setup`, then `keys` at the prompt that follows, and wait for the
/// shell to end by itself. Returns its status and what the terminal showed.
fn idle_shell(setup: &str, keys: &str) -> (String, String) {
    let home = tempfile::tempdir().unwrap();
    let path = Some(home.path().as_os_str());
    let (send, output) = mpsc::channel();
    let result = zeta_exec::drive_pty_with_args(
        OsStr::new(env!("CARGO_BIN_EXE_zeta")),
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
            input.write_all(format!("{setup}; PS1=RE''ADY\r").as_bytes())?;
            let mut shown = Vec::new();
            while !String::from_utf8_lossy(&shown).contains("READY") {
                let more = output.recv_timeout(Duration::from_secs(30));
                shown.extend(more.map_err(io::Error::other)?);
            }
            input.write_all(keys.as_bytes())
        },
    );
    let status = result.map_or_else(|error| error.to_string(), |()| "0".into());
    let mut shown = Vec::new();
    while let Ok(more) = output.recv_timeout(Duration::from_secs(1)) {
        shown.extend(more);
    }
    let status = status.replace("shell exited with status ", "");
    (status, String::from_utf8_lossy(&shown).into_owned())
}

#[test]
fn an_idle_shell_ends_after_tmout_whatever_the_editor_waits_for() {
    let widget = |body: &str| format!("w() {{ {body} }}; zle -N w; bindkey '^T' w; TMOUT=1");
    for (setup, keys) in [
        ("TMOUT=0+1".to_owned(), "abc"),
        // The rest of a key sequence.
        ("TMOUT=1".into(), "\x18"),
        ("TMOUT=1".into(), "\x12abc"),
        (widget("zle .read-command"), "\x14"),
        (widget("zle .recursive-edit"), "\x14"),
        (widget("zle .recursive-edit"), "\x14\x18"),
        (widget("read -k key"), "\x14"),
        ("TMOUT=1; v() { local v; vared v; print no }".into(), "v\r"),
    ] {
        let setup = format!("trap \"print by''e\" EXIT; {setup}");
        let (status, shown) = idle_shell(&setup, keys);
        assert_eq!(status, "14", "{setup}: {shown:?}");
        let (_, after) = shown.split_once(": timeout").expect(&shown);
        assert!(after.contains("bye"), "{setup}: {shown:?}");
        assert!(!shown.contains("interrupted"), "{setup}: {shown:?}");
    }
}

#[test]
fn the_alarm_trap_and_scheduled_commands_run_while_the_editor_waits() {
    for (setup, keys, status) in [
        ("TMOUT=1; TRAPALRM() { ((++n == 2)) && exit 3 }", "abc", "3"),
        (
            "w() { read -k key }; zle -N w; bindkey '^T' w; TMOUT=1; TRAPALRM() { ((++n == 2)) && exit 4 }",
            "\x14",
            "4",
        ),
        ("sched +1 'sched +1 exit 5'", "abc", "5"),
    ] {
        let (ended, shown) = idle_shell(setup, keys);
        assert_eq!(ended, status, "{setup}: {shown:?}");
        assert!(!shown.contains("timeout"), "{setup}: {shown:?}");
    }
}
