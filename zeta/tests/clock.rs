//! What a prompt says about the time and the user. The answers are those of
//! zsh 5.9.3 to the same scripts.
use std::process::{Command, Stdio};
mod common;

/// The output of a script, with the variables of `env` and no others of these.
fn output(env: &[(&str, &str)], script: &str) -> String {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
    common::isolate(&mut command, home.path());
    for name in ["TZ", "USER", "LOGNAME"] {
        command.env_remove(name);
    }
    if let Some(name) = std::env::var_os("USERNAME").filter(|_| cfg!(windows)) {
        command.env("USERNAME", name);
    }
    let result = command
        .envs(env.iter().copied())
        .args(["-f", "-c", script])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace('\r', "");
    assert_eq!(text(&result.stderr), "", "{env:?} {script}");
    text(&result.stdout)
}

/// Each way of a prompt to tell the time beside what `strftime` says. When
/// the minute changes in between, it is done again.
const SAME: &str = r#"
zmodload zsh/datetime
while
  strftime -s before '%H:%M %z' $EPOCHSECONDS
  print -v seen -rP -- '%D{%H:%M %z}|%T|%D{%H}%(${before[1,2]}T.. not) now|%D{%z}'
  hour=${(%):-"%(${before[1,2]}T.yes.no)"} minute=${(%):-"%(${before[4,5]}t.yes.no)"}
  strftime -s after '%H:%M %z' $EPOCHSECONDS
  [[ $before != $after ]]
do :; done
clock=${before[1,5]} parts=("${(@s:|:)seen}")
[[ $parts[1] == $before && ${(l:5::0:)parts[2]} == $clock ]] && print the same time, $hour $minute
"#;

#[test]
fn a_prompt_tells_the_time_of_the_shells_zone() {
    let zone = |tz: &str| output(&[("TZ", tz)], "print -rP -- '%D{%z %Z}'");
    for env in [
        &[][..],
        &[("TZ", "")],
        &[("TZ", "EST5")],
        &[("TZ", "IST-5:30")],
    ] {
        assert_eq!(output(env, SAME), "the same time, yes yes\n", "{env:?}");
    }
    assert_eq!(zone("EST5"), "-0500 EST\n");
    assert_eq!(zone("IST-5:30"), "+0530 IST\n");
    assert_eq!(zone("UTC0"), "+0000 UTC\n");
}

#[test]
fn a_prompt_names_the_account_whatever_user_says() {
    let named = output(&[], "print -r -- $USERNAME");
    assert_ne!(named, "\n");
    for env in [&[][..], &[("USER", "somebody"), ("LOGNAME", "another")]] {
        assert_eq!(output(env, "print -rP -- %n"), named, "{env:?}");
        assert_eq!(
            output(env, "USER=third; print -r -- ${(%):-%n}"),
            named,
            "{env:?}"
        );
    }
}
