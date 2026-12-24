use super::*;

#[test]
fn empty_quick_substitution_fails_silently_without_a_previous_search() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "print abc");
    submit(&mut s, "^^b^");
    assert_eq!(s.shell.last, 1);
    assert_eq!(s.history().entries().len(), 1);
    assert_eq!(stream(&s, 1), "abc\n");
    assert_eq!(stream(&s, 2), "");
}

#[test]
fn stdin_print_only_uses_the_expansion_display_and_records_the_line() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "print one");
    let mut displayed = vec![];
    let result = s
        .submit_with(b"!!:p\n", false, |line| {
            displayed.extend_from_slice(line);
            Ok(())
        })
        .unwrap();
    assert!(matches!(result, InputResult::Complete));
    assert_eq!(displayed, b"print one");
    assert_eq!(s.history().entries().len(), 2);
    assert_eq!(stream(&s, 1), "one\n");
    assert_eq!(stream(&s, 2), "");
}

#[test]
fn stdin_verify_neither_displays_nor_executes_or_records_the_recall() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "setopt histverify");
    submit(&mut s, "print one");
    let result = s
        .submit_with(b"!!\n", false, |_| panic!("displayed recall"))
        .unwrap();
    assert!(matches!(result, InputResult::Complete));
    assert_eq!(s.history().entries().len(), 2);
    assert_eq!(stream(&s, 1), "one\n");
    assert_eq!(stream(&s, 2), "");
}

#[test]
fn substitution_uses_the_current_pattern_option() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "setopt hist_subst_pattern");
    submit(&mut s, "print abc");
    submit(&mut s, "print !!:s/b*/X/");
    submit(&mut s, "unsetopt hist_subst_pattern");
    submit(&mut s, "print !2:&");
    assert_eq!(stream(&s, 1), "abc\nprint aX\n");
    assert_eq!(stream(&s, 2), "zsh: substitution failed\n");
}

#[test]
fn lex_words_is_captured_when_pushing_history() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("in"), b"echo 'a b' end\n").unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "setopt hist_lex_words");
    submit(&mut s, "fc -p in 20 10");
    submit(&mut s, "print -r -- !!:2");
    submit(&mut s, "unsetopt hist_lex_words");
    submit(&mut s, "print -r -- !1:2");
    assert_eq!(stream(&s, 1), "end\nend\n");
    assert_eq!(stream(&s, 2), "");
}

#[test]
fn pushed_timed_history_is_visible_to_the_running_command() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(
        &mut s,
        "fc -p out 20 10; setopt hist_ignore_space inc_append_history_time",
    );
    submit(&mut s, "read -r line <out; print -r -- $line");
    submit(&mut s, " : private");
    assert_eq!(stream(&s, 1), "read -r line <out; print -r -- $line\n");
    assert_eq!(stream(&s, 2), "");
    assert_eq!(
        fs::read(dir.path().join("out")).unwrap(),
        b"read -r line <out; print -r -- $line\n"
    );
}

#[test]
fn top_level_timed_append_waits_for_completion() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(
        &mut s,
        " HISTFILE=out SAVEHIST=10; setopt inc_append_history_time",
    );
    submit(&mut s, "if [[ -s out ]]; then print early; fi");
    submit(&mut s, " read -r line <out; print -r -- $line");
    assert_eq!(stream(&s, 1), "if [[ -s out ]]; then print early; fi\n");
    assert_eq!(stream(&s, 2), "");
    s.close().unwrap();
    assert_eq!(
        fs::read(dir.path().join("out")).unwrap(),
        b"if [[ -s out ]]; then print early; fi\n"
    );
}

#[test]
fn timed_append_includes_print_only_but_skips_exit_with_no_rcs() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(
        &mut s,
        " HISTFILE=out SAVEHIST=10; setopt norcs inc_append_history_time",
    );
    submit(&mut s, ": ok");
    assert!(matches!(
        s.submit(b"!!:p", false).unwrap(),
        InputResult::Print(_)
    ));
    let path = dir.path().join("out");
    assert_eq!(fs::read(&path).unwrap(), b"\\: ok\n\\: ok\n");
    assert!(matches!(
        s.submit(b"exit", false).unwrap(),
        InputResult::Exit
    ));
    s.close().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"\\: ok\n\\: ok\n");
}

#[test]
fn a_line_kept_out_of_the_file_leaves_it_alone_after_it_ran() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    fs::create_dir(dir.path().join("out")).unwrap();
    submit(
        &mut s,
        " HISTFILE=out SAVEHIST=10; zshaddhistory() { return 2 }; setopt inc_append_history_time",
    );
    submit(&mut s, ": a");
    assert_eq!(s.history().entries().len(), 1);
    assert_eq!(stream(&s, 2), "");
}

#[test]
fn an_empty_line_leaves_the_history_file_alone() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    // Nothing can be written there, and that is told.
    fs::create_dir(dir.path().join("out")).unwrap();
    submit(
        &mut s,
        " HISTFILE=out SAVEHIST=10; setopt inc_append_history",
    );
    submit(&mut s, "");
    submit(&mut s, "  ");
    assert_eq!(stream(&s, 2), "");
    submit(&mut s, ": a");
    assert!(stream(&s, 2).starts_with("zsh: saving history in "));
}

#[test]
fn history_options_are_recognized_as_active() {
    for name in ["HIST_LEX_WORDS", "INC_APPEND_HISTORY_TIME"] {
        assert_eq!(compat::option_support(name), compat::OptionSupport::Active);
    }
}

#[test]
fn no_rcs_leaves_shared_appends_timestamped_at_eof() {
    let dir = tempdir().unwrap();
    let mut s = session(dir.path());
    submit(&mut s, "fc -p out 20 10; setopt norcs share_history");
    submit(&mut s, ": one");
    submit(&mut s, ": two");
    let expected: String = s
        .history()
        .entries()
        .iter()
        .map(|e| format!(": {}:0;{}\n", e.start, String::from_utf8_lossy(&e.command)))
        .collect();
    assert_eq!(
        fs::read_to_string(dir.path().join("out")).unwrap(),
        expected
    );
    s.close().unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("out")).unwrap(),
        expected
    );
}
