#![cfg(unix)]

use std::ffi::OsStr;
use std::io::{Read, Write};

// One function, two functions, nested functions, a compound command at the
// top level and an `exit` in a resumed function. `st''art` is echoed by the
// terminal as typed but printed as `start`.
const INPUT: &str = r#"PS1=''; unsetopt promptsp; print -r -- st''art
one() { local x=first; /bin/sh -c 'kill -TSTP 0; exit 7'; print $x-$?; return 31; }
two() { /bin/sh -c 'kill -TSTP 0'; print second-tail; }
outer() { one; print outer-$?; }
quit() { /bin/sh -c 'kill -TSTP 0'; exit 6; }
one
jobs
two
jobs
fg %-
print status-$?
fg
outer; print never-$?
fg
{ /bin/sh -c 'kill -TSTP 0; exit 9'; print group-$?; }
fg
quit
fg
print quit-$?
print all-done
exit 0
"#;

#[test]
fn stopped_shell_commands_resume_at_the_interrupted_pipeline() {
    // Use the terminal driver's controlling tty. A self-stop avoids a race
    // between typing ^Z and the foreground process group handoff.
    let home = tempfile::tempdir().unwrap();
    let reader = zeta_exec::drive_pty_with_args(
        OsStr::new(env!("CARGO_BIN_EXE_zeta")),
        &[OsStr::new("-if"), OsStr::new("+Z")],
        home.path(),
        &[("HOME", Some(home.path().as_os_str()))],
        |output, input| {
            let reader = std::thread::spawn(move || {
                let mut bytes = vec![];
                // Linux returns EIO at slave close.
                let _ = output.take(65536).read_to_end(&mut bytes);
                String::from_utf8_lossy(&bytes).replace('\r', "")
            });
            input.write_all(INPUT.as_bytes())?;
            Ok(reader)
        },
    )
    .unwrap();
    let output = reader.join().unwrap();
    // Only what follows the first prompt (printed before PS1 was set), less
    // the terminal's echo of the typed lines.
    let (_, after) = output.split_once("start\n").expect(&output);
    let lines: Vec<_> = after
        .lines()
        .map(str::trim_end)
        .filter(|s| !s.is_empty() && !INPUT.lines().any(|typed| typed == *s))
        .collect();
    // zsh 5.9 prints the same, but for fg's `-` mark on job 1 (zeta's fg
    // reorders %+ and %- before its line, for plain jobs as well).
    assert_eq!(
        lines,
        [
            "zsh: suspended",
            "[1]  + suspended",
            "zsh: suspended",
            "[1]  - suspended",
            "[3]  + suspended",
            "[1]    continued",
            "first-148",
            "status-0",
            "[3]  + continued",
            "second-tail",
            "zsh: suspended",
            "[1]  + continued",
            "first-148",
            "outer-31",
            "zsh: suspended  /bin/sh -c 'kill -TSTP 0; exit 9'",
            "[1]  + continued  /bin/sh -c 'kill -TSTP 0; exit 9'",
            "group-148",
            "zsh: suspended",
            "[1]  + continued",
            "quit-6",
            "all-done",
        ],
        "{output}"
    );
}
