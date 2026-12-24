use super::*;
use crate::tests::tempfile;
use std::{
    fs,
    io::{Read, Seek},
};
use tempfile::tempdir;

#[path = "../tests/history_session.rs"]
mod history_session;

fn session(cwd: &std::path::Path) -> Interactive {
    let fds = (0..3)
        .map(|n| (n, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    Interactive::with_io(cwd.to_owned(), fds, true).unwrap()
}
fn submit(s: &mut Interactive, line: &str) {
    assert!(matches!(
        s.submit(line.as_bytes(), false).unwrap(),
        InputResult::Complete
    ));
}
fn stream(s: &Interactive, fd: i32) -> String {
    let mut f = platform::file(&s.fds, fd).unwrap();
    f.rewind().unwrap();
    let mut out = String::new();
    f.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn word_splitting_overrides_emulation_defaults() {
    let dir = tempdir().unwrap();
    for (mode, enabled) in [("sh", false), ("zsh", true)] {
        let mut s = session(dir.path());
        let mut options = StartupOptions {
            emulation: Some(mode),
            ..Default::default()
        }
        .session(false, false, false);
        options.sh_word_split = Some(enabled);
        options.apply(&mut s.shell, &s.fds).unwrap();
        submit(&mut s, "value='one two'; set -- $value; echo $#");
        assert_eq!(stream(&s, 1), if enabled { "2\n" } else { "1\n" });
    }
}

#[test]
fn interactive_correction_obeys_nocorrect_until_next_submission() {
    for (typo, name) in [("grete", "greet"), ("salut", "salute")] {
        let dir = tempdir().unwrap();
        let mut s = session(dir.path());
        submit(
            &mut s,
            &format!("path=(); {name}() {{ print ok; }}; setopt correct"),
        );
        let mut input = s.stdin().unwrap();
        input.write_all(b"y\n").unwrap();
        input.rewind().unwrap();
        submit(&mut s, &format!("nocorrect print start; {typo}"));
        assert!(!stream(&s, 2).contains("correct '"));
        assert_eq!(input.stream_position().unwrap(), 0);
        submit(&mut s, typo);
        assert!(stream(&s, 2).contains(&format!("correct '{typo}' to '{name}'")));
        assert_eq!(stream(&s, 1), "start\nok\n");
    }
}

#[test]
fn interactive_correction_follows_group_order_and_continued_modifier() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    fs::write(dir.path().join("résumé"), "").unwrap();
    let mut input = s.stdin().unwrap();
    input.write_all(b"y\ny\n").unwrap();
    input.rewind().unwrap();
    submit(&mut s, "path=(); setopt correct_all");
    submit(
        &mut s,
        "{ print nocorrect résum; no\\\ncorrect print résum; }; print résum",
    );
    assert_eq!(stream(&s, 1), "nocorrect résumé\nrésum\nrésum\n");
    assert_eq!(input.stream_position().unwrap(), 2);
}

#[test]
fn interactive_correction_files_accept_decline_and_skip_literals() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    for name in ["notes", "draft.txt"] {
        fs::write(dir.path().join(name), "").unwrap();
    }
    let mut input = s.stdin().unwrap();
    input.write_all(b"n\ny\ny\n").unwrap();
    input.rewind().unwrap();
    submit(&mut s, "path=(); setopt correct");
    submit(&mut s, "print notex; setopt correct_all");
    submit(&mut s, "nocorrect print notex; print drafft.txt");
    submit(&mut s, "print 'notex' notes xyz; print notex drafft.txt");
    submit(&mut s, "pritn notexx");
    assert_eq!(
        stream(&s, 1),
        "notex\nnotex\ndrafft.txt\nnotex notes xyz\nnotex draft.txt\nnotexx\n"
    );
    let prompts = stream(&s, 2);
    assert_eq!(prompts.matches("correct '").count(), 3, "{prompts}");
    assert!(prompts.contains("correct 'notex' to 'notes'"));
    assert!(prompts.contains("correct 'drafft.txt' to 'draft.txt'"));
    assert!(prompts.contains("correct 'pritn' to 'print'"));
}

#[test]
fn aliases_expand_once_per_input_word() {
    for interactive in [true, false] {
        let dir = tempdir().unwrap();
        let mut s = session(dir.path());
        if !interactive {
            s.shell.options.remove_id(opt!("interactive"));
        }
        for line in [
            "alias print='print X'",
            "print a; print b",
            "alias print='echo left' echo='print right'",
            "print c; echo d",
            "alias -g G='G tag'",
            "alias print='print G >>log'",
            "print G e; print f",
            "unalias print",
            "print g",
        ] {
            if interactive {
                submit(&mut s, line);
            } else {
                assert!(matches!(
                    s.submit_script(line.as_bytes(), false).unwrap(),
                    InputResult::Complete
                ));
            }
        }
        assert_eq!(stream(&s, 2), "");
        assert_eq!(stream(&s, 1), "X a\nX b\nright left c\nleft right d\ng\n");
        assert_eq!(
            fs::read(dir.path().join("log")).unwrap(),
            b"G tag G tag e\nG tag f\n"
        );
    }
}

#[test]
fn sourced_script_can_define_an_alias_for_later_lines() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    fs::write(
        dir.path().join("defs"),
        "alias print='print file'\nprint one\n",
    )
    .unwrap();
    submit(&mut s, "alias echo='echo old'");
    submit(&mut s, "source ./defs");
    submit(&mut s, "print two");
    assert_eq!(stream(&s, 1), "file one\nfile two\n");
    assert_eq!(stream(&s, 2), "");
}

#[test]
fn interactive_and_command_input_expand_startup_global_aliases() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "alias -g G='; print filtered'");
    submit(&mut s, "print 'G' G word");
    assert_eq!(stream(&s, 1), "G\nfiltered word\n");
    assert_eq!(
        s.shell.history.entries().last().unwrap().command,
        b"print 'G' G word"
    );
    let (status, out, _) = crate::tests::eval_in("print G word", (*s.shell.state).clone());
    assert_eq!((status.last, out.as_str()), (0, "\nfiltered word\n"));
}

#[test]
fn stdin_script_shares_its_offset_with_shell_reads() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    s.shell.options.remove_id(opt!("interactive"));
    let mut input = platform::file(&s.fds, 0).unwrap();
    input.write_all(b"f() {\nread -r line\nprint -- \"$line\"\n}\nprint $LINENO\nf\nthis is data\nexit 7\nprint unreachable\n").unwrap();
    input.rewind().unwrap();
    s.read_script_input().unwrap();
    assert_eq!(s.shell.last, 7);
    assert_eq!(stream(&s, 1), "5\nthis is data\n");
    assert!(stream(&s, 2).is_empty());
}

#[test]
fn exported_tie_supplies_the_scalar_to_child_environments() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(
        &mut s,
        "setopt typesettounset; export tied_list=old; typeset -xT TIED_LIST tied_list; tied_list=(red green)",
    );
    assert_eq!(
        s.shell.child_environment().get("TIED_LIST"),
        Some(std::ffi::OsStr::new("red:green"))
    );
    assert!(!s.shell.current("tied_list").exported);
    assert!(
        s.shell
            .child_environment()
            .names()
            .any(|name| name == "TIED_LIST")
    );
}

#[test]
fn interactive_expansion_errors_return_to_the_next_input() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "f() {\n print ${1:?missing}; print unreachable;\n}");
    submit(&mut s, "f; print unreachable");
    submit(&mut s, "print next");
    assert_eq!(stream(&s, 1), "next\n");
    assert_eq!(stream(&s, 2), "f:1: 1: missing\n");
}

#[test]
fn interactive_expansion_aborts_only_the_execution_context_that_failed() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(
        &mut s,
        "(print ${x?bad}; print unreachable); print after $?",
    );
    submit(
        &mut s,
        "{ print ${x?bad}; print unreachable; } | true; print stages $pipestatus",
    );
    submit(&mut s, "eval 'print ${x?bad}'; print unreachable");
    submit(&mut s, "print next");
    assert_eq!(stream(&s, 1), "after 1\nstages 1 0\nnext\n");
    assert_eq!(
        stream(&s, 2)
            .lines()
            .filter(|l| l.contains("x: bad"))
            .count(),
        3
    );
}

#[test]
fn exported_case_attributes_preserve_an_unpadded_environment_value() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(
        &mut s,
        "typeset -R6 -ux fruit=pear; typeset -p fruit; print \"[$fruit]\"",
    );
    assert_eq!(
        s.shell.environment.get("fruit"),
        Some(std::ffi::OsStr::new("PEAR"))
    );
    assert_eq!(stream(&s, 1), "export -R6 -u fruit=pear\n[  PEAR]\n");
}

#[test]
fn editor_can_recall_print_continue_and_accept() {
    let d = tempdir().unwrap();
    let mut s = session(d.path());
    submit(&mut s, "setopt histverify");
    submit(&mut s, "echo one");
    let InputResult::Recall(buf) = s.submit(b"!!", false).unwrap() else {
        panic!("missing recall")
    };
    assert_eq!(buf, b"echo one");
    assert_eq!(s.history().entries().len(), 2);
    submit(&mut s, "echo edited");
    submit(&mut s, "unsetopt histverify");
    let InputResult::Print(buf) = s.submit(b"!2:p", false).unwrap() else {
        panic!("missing print")
    };
    assert_eq!(buf, b"echo one");
    assert!(matches!(
        s.submit(b"if true; then\n", false).unwrap(),
        InputResult::Continue
    ));
    submit(&mut s, "if true; then\necho two\nfi");
    assert_eq!(
        s.history().entries().last().unwrap().command,
        b"if true; then\necho two\nfi"
    );
    submit(&mut s, "unsetopt banghist");
    submit(&mut s, "echo !!");
    assert_eq!(stream(&s, 1), "one\nedited\ntwo\n!!\n");
    assert!(stream(&s, 2).is_empty());
}
#[test]
fn fc_lists_replays_edits_and_restores_contexts() {
    let d = tempdir().unwrap();
    let mut s = session(d.path());
    for line in [
        "echo red red",
        "echo blue",
        " history -nr 1 2",
        " fc -s red=green 1",
        " r green=gold",
        " change() { print 'echo edited' > \"$1\"; }",
        " fc -e change 1",
        " fc -e - 2",
        " fc -p nested 12 4",
        " print $HISTFILE $HISTSIZE $SAVEHIST",
        "echo nested",
        " fc -P",
        " print $HISTSIZE $SAVEHIST",
    ] {
        submit(&mut s, line);
    }
    // Each command is shown before it runs.
    assert_eq!(
        stream(&s, 2),
        "echo green green\necho gold gold\necho edited\necho blue\n"
    );
    assert_eq!(
        stream(&s, 1),
        "red red\nblue\necho blue\necho red red\ngreen green\ngold gold\nedited\nblue\nnested 12 4\nnested\n30 0\n"
    );
    assert_eq!(fs::read(d.path().join("nested")).unwrap(), b"echo nested\n");
}
#[test]
fn fc_read_write_append_incrementally_and_list_dates() {
    let d = tempdir().unwrap();
    let mut s = session(d.path());
    fs::write(d.path().join("seed"), b": 1609556640:62;echo loaded\n").unwrap();
    for line in [
        " SAVEHIST=10",
        " fc -R seed",
        " fc -RI seed",
        " fc -lnD 1 1",
        " fc -lnd 1 1",
        " fc -lnf 1 1",
        " fc -lni 1 1",
        " fc -lnE 1 1",
        "echo fresh",
        " fc -lnI 1 2",
        " fc -WI new",
        " fc -AI new",
        "echo later",
        " fc -AI new",
        " fc -W full",
        " fc -A full",
    ] {
        submit(&mut s, line);
    }
    let t = crate::zone::Zone::Host.calendar(1609556640).unwrap();
    let (y, m, dn, h, min) = (
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
    );
    assert_eq!(stream(&s, 2), "");
    assert_eq!(
        stream(&s, 1),
        format!(
            "1:02  echo loaded\n{h:02}:{min:02}  echo loaded\n{m}/{dn}/{y} {h:02}:{min:02}  echo loaded\n{y}-{m:02}-{dn:02} {h:02}:{min:02}  echo loaded\n{dn}.{m}.{y} {h:02}:{min:02}  echo loaded\nfresh\necho fresh\nlater\n"
        )
    );
    assert_eq!(
        fs::read(d.path().join("new")).unwrap(),
        b"echo fresh\necho later\n"
    );
    assert_eq!(
        fs::read(d.path().join("full")).unwrap(),
        b"echo loaded\necho fresh\necho later\necho loaded\necho fresh\necho later\n"
    );
}
#[test]
fn lexical_context_prevents_expansion_in_comments_and_heredocs() {
    let d = tempdir().unwrap();
    let mut s = session(d.path());
    submit(&mut s, "setopt interactivecomments");
    submit(&mut s, "print yes # !missing");
    assert!(matches!(
        s.submit(b"<<END\n", false).unwrap(),
        InputResult::Continue
    ));
    assert!(matches!(
        s.submit(b"<<END\n!!\n", false).unwrap(),
        InputResult::Continue
    ));
    submit(&mut s, "<<END\n!!\nEND");
    submit(&mut s, r#"print "$(print '!!')""#);
    submit(&mut s, r"print $'can\'t !!'");
    submit(&mut s, " print -s echo 'two words' three");
    submit(&mut s, "print !!:2");
    assert_eq!(stream(&s, 2), "");
    assert_eq!(stream(&s, 1), "yes\n!!\n!!\ncan't !!\nthree\n");
}
#[test]
fn incremental_append_and_replace_on_exit() {
    let d = tempdir().unwrap();
    let mut s = session(d.path());
    fs::write(d.path().join("history"), b"older\n").unwrap();
    submit(&mut s, " HISTFILE=history SAVEHIST=8");
    submit(&mut s, "echo first");
    assert_eq!(fs::read(d.path().join("history")).unwrap(), b"older\n");
    s.close().unwrap();
    assert_eq!(
        fs::read(d.path().join("history")).unwrap(),
        b"older\necho first\n"
    );
    let mut s = session(d.path());
    submit(&mut s, " HISTFILE=history SAVEHIST=8");
    submit(&mut s, " setopt incappendhistory extendedhistory");
    submit(&mut s, "echo second");
    let data = fs::read_to_string(d.path().join("history")).unwrap();
    assert!(data.starts_with("older\necho first\n: "));
    assert!(data.ends_with(":0;echo second\n"));
    submit(
        &mut s,
        " unsetopt incappendhistory appendhistory extendedhistory",
    );
    s.close().unwrap();
    assert_eq!(
        fs::read(d.path().join("history")).unwrap(),
        b"echo second\n"
    );
}

#[test]
fn stdin_script_joins_backslash_continued_lines() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    s.shell.options.remove_id(opt!("interactive"));
    let mut input = platform::file(&s.fds, 0).unwrap();
    input
        .write_all(b"print foo \\\nbar\nprint a \\\\\nprint b\ntrue \\\n  && print c\n")
        .unwrap();
    input.rewind().unwrap();
    s.read_script_input().unwrap();
    assert_eq!(stream(&s, 1), "foo bar\na \\\nb\nc\n");
    assert!(stream(&s, 2).is_empty());
}

#[test]
fn startup_options_set_any_named_option_in_order() {
    let dir = tempdir().unwrap();
    let mut s = crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    s.shell.options.remove("interactive");
    assert!(!s.shell.options.contains("shfileexpansion"));
    assert!(s.shell.options.contains("equals"));
    let mut options = crate::StartupOptions::default().session(false, false, true);
    options.options = vec![
        ("shfileexpansion".into(), true),
        ("equals".into(), false),
        ("noequals".into(), false),
        ("noequals".into(), true),
    ];
    options.apply(&mut s.shell, &s.fds).unwrap();
    assert!(s.shell.options.contains("shfileexpansion"));
    assert!(!s.shell.options.contains("equals"));
}
