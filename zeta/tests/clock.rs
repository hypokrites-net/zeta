//! What a prompt says about the time and the user. The answers are those of
//! zsh 5.9.3 to the same scripts.
use std::{
    path::Path,
    process::{Command, Stdio},
};
mod common;

/// The output of a script, with the variables of `env` and no others of these.
fn output(env: &[(&str, &str)], script: &str) -> String {
    output_in(tempfile::tempdir().unwrap().path(), env, script)
}

fn output_in(home: &Path, env: &[(&str, &str)], script: &str) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
    common::isolate(&mut command, home);
    for name in ["TZ", "USER", "LOGNAME"] {
        command.env_remove(name);
    }
    if let Some(name) = std::env::var_os("USERNAME").filter(|_| cfg!(windows)) {
        command.env("USERNAME", name);
    }
    let result = command
        .current_dir(home)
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

/// Everything that shows a time, for noon UTC of a day in winter and of one in
/// summer. `history`, `winter` and `summer` are files with these times.
const SHOW: &str = r#"
zmodload zsh/datetime
zmodload -F zsh/stat b:zstat
fc -p history 10 10
show() {
  strftime '%F %H:%M %z %Z' 1767268800
  strftime '%F %H:%M %z %Z' 1782907200
  strftime -r '%F %H:%M' '2026-01-01 12:00'
  strftime -r '%F %H:%M' '2026-07-01 12:00'
  fc -ln -t '%F %H:%M %Z' 1
  fc -ln -i 1
  zstat -F '%F %H:%M %z' +mtime winter summer
}
"#;

fn shown(env: &[(&str, &str)], script: &str) -> String {
    let home = tempfile::tempdir().unwrap();
    let noon = |seconds| std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    for (name, time) in [("winter", 1_767_268_800), ("summer", 1_782_907_200)] {
        let file = std::fs::File::create(home.path().join(name)).unwrap();
        file.set_modified(noon(time)).unwrap();
    }
    let history = ": 1767268800:0;in winter\n: 1782907200:0;in summer\n";
    std::fs::write(home.path().join("history"), history).unwrap();
    output_in(home.path(), env, &format!("{SHOW}{script}"))
}

const BERLIN: &str = "CET-1CEST,M3.5.0,M10.5.0/3";
const IN_BERLIN: &str = "\
2026-01-01 13:00 +0100 CET
2026-07-01 14:00 +0200 CEST
1767265200
1782900000
2026-01-01 13:00 CET  in winter
2026-07-01 14:00 CEST  in summer
2026-01-01 13:00  in winter
2026-07-01 14:00  in summer
winter 2026-01-01 13:00 +0100
summer 2026-07-01 14:00 +0200
";
const IN_TOKYO: &str = "\
2026-01-01 21:00 +0900 JST
2026-07-01 21:00 +0900 JST
1767236400
1782874800
2026-01-01 21:00 JST  in winter
2026-07-01 21:00 JST  in summer
2026-01-01 21:00  in winter
2026-07-01 21:00  in summer
winter 2026-01-01 21:00 +0900
summer 2026-07-01 21:00 +0900
";
const IN_LIMA: &str = "\
2026-01-01 07:00 -0500 EST
2026-07-01 07:00 -0500 EST
1767286800
1782925200
2026-01-01 07:00 EST  in winter
2026-07-01 07:00 EST  in summer
2026-01-01 07:00  in winter
2026-07-01 07:00  in summer
winter 2026-01-01 07:00 -0500
summer 2026-07-01 07:00 -0500
";

#[test]
fn times_follow_the_tz_that_a_script_exports() {
    let other = [("TZ", "EST5")];
    for (env, script) in [
        // From the start, exported later, and in the place of another one.
        (&[("TZ", BERLIN)][..], "show".to_owned()),
        (&[], format!("export TZ='{BERLIN}'; show")),
        (&other, format!("TZ='{BERLIN}'; show")),
        (&other, format!("f() {{ local -x TZ='{BERLIN}'; show }}; f")),
        (&other, format!("TZ='{BERLIN}' show")),
    ] {
        assert_eq!(shown(env, &script), IN_BERLIN, "{env:?} {script}");
    }
    let script = "( export TZ=JST-9; show ); f() { local -x TZ=UTC0 }; f; show";
    assert_eq!(shown(&other, script), format!("{IN_TOKYO}{IN_LIMA}"));
}

#[test]
fn sched_and_zstat_write_times_of_the_zone() {
    let script = format!(
        "export TZ='{BERLIN}'; sched 4102444800 one; sched 4086720000 two
        zstat -s +mtime winter summer; sched; TZ=EST5; zstat -s +mtime winter; sched; zstat -gs +mtime summer"
    );
    assert_eq!(
        shown(&[], &script),
        "winter Thu Jan  1 13:00:00 CET 2026\nsummer Wed Jul  1 14:00:00 CEST 2026
  1 Fri Jul  3  2:00:00 two\n  2 Fri Jan  1  1:00:00 one
Thu Jan  1  7:00:00 EST 2026
  1 Thu Jul  2 19:00:00 two\n  2 Thu Dec 31 19:00:00 one\nWed Jul  1 12:00:00 GMT 2026\n"
    );
}

#[test]
fn a_prompt_follows_an_exported_tz() {
    let script =
        "export TZ=JST-9; print -rP -- '%D{%z %Z}'; typeset +x TZ=EST5; print -rP -- '%D{%z}'";
    let mine = output(&[], "print -rP -- '%D{%z}'");
    // Not exported it does not count, and the computer's own zone holds.
    assert_eq!(output(&[], script), format!("+0900 JST\n{mine}"));
}

#[test]
fn a_tz_that_is_not_exported_counts_for_strftime_only() {
    let mine = shown(&[], "show");
    let after = |text: &str| text.lines().skip(4).map(str::to_owned).collect::<Vec<_>>();
    for tz in ["EST5", "UTC0"] {
        let found = shown(&[("TZ", tz)], "typeset +x TZ=JST-9; show");
        assert!(found.starts_with(&IN_TOKYO[..76]), "{tz} {found}");
        assert_eq!(after(&found), after(&mine), "{tz}");
    }
    // An empty one is UTC when it is exported, and else nothing.
    assert_eq!(shown(&[], "TZ=; show"), mine);
    let script = "zmodload zsh/datetime; export TZ=; strftime '%F %H:%M %z' 1782907200";
    assert_eq!(output(&[], script), "2026-07-01 12:00 +0000\n");
}

#[test]
fn an_assignment_before_strftime_is_its_zone() {
    let script = "zmodload zsh/datetime
        TZ=EST5 strftime '%H %z' 1767268800; strftime '%H %z' 1767268800";
    assert_eq!(output(&[("TZ", "JST-9")], script), "07 -0500\n21 +0900\n");
}
