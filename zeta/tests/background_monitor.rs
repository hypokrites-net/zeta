#![cfg(unix)]

use std::ffi::OsStr;
use std::io::{Read, Write};

// The inner shell belongs to a background group without leading it, as below
// `timeout` or in a background pipeline. Like zsh it takes the terminal and
// runs; only the leader of a background job waits to be foregrounded.
#[test]
fn an_interactive_shell_inside_a_background_group_is_not_stopped() {
    let home = tempfile::tempdir().unwrap();
    let zeta = OsStr::new(env!("CARGO_BIN_EXE_zeta"));
    let reader = zeta_exec::drive_pty_with_args(
        zeta,
        &[OsStr::new("-if"), OsStr::new("+Z")],
        home.path(),
        &[
            ("HOME", Some(home.path().as_os_str())),
            ("ZETA", Some(zeta)),
        ],
        |output, input| {
            let reader = std::thread::spawn(move || {
                let mut bytes = vec![];
                // Linux returns EIO at slave close.
                let _ = output.take(65536).read_to_end(&mut bytes);
                String::from_utf8_lossy(&bytes).into_owned()
            });
            input.write_all(
                b"export JOB='print inner $options[monitor] >$HOME/out'; \
                  /bin/sh -c 'echo \"$JOB\" | $ZETA -fis; :' & \
                  for i in {1..100}; do [[ -s $HOME/out ]] && break; sleep 0.1; done; \
                  kill -KILL %1 2>/dev/null; exit 0\nexit 0\n",
            )?;
            Ok(reader)
        },
    )
    .unwrap();
    let output = reader.join().unwrap();
    let inner = std::fs::read_to_string(home.path().join("out")).unwrap_or_default();
    assert_eq!(inner, "inner on\n", "{output}");
}
