use super::*;

// Recorded from zsh 5.9.3 using completion widgets on a fresh editor.
#[test]
fn legacy_completions_insert_like_zsh_5_9_3() {
    for (setup, keys, want) in [
        (
            "items=('a*b'); compctl -k items demo",
            "demo a\t",
            "demo a\\*b ",
        ),
        (
            "items=('a*b'); compctl -Q -k items demo",
            "demo a\t",
            "demo a*b ",
        ),
        (
            "items=('a b'); compctl -Q -k items demo",
            "demo a\t",
            "demo a b ",
        ),
        (
            "compctl -q -S , -k '(alpha)' demo",
            "demo a\t,",
            "demo alpha,",
        ),
        (
            "compctl -q -S , -k '(alpha)' demo",
            "demo a\t ",
            "demo alpha ",
        ),
        (
            "compctl -q -S :: -k '(alpha)' demo",
            "demo a\t ",
            "demo alpha ",
        ),
        (
            "compctl -q -S , -k '(alpha)' demo",
            "demo a\tx",
            "demo alpha,x",
        ),
        (
            "compctl -S , -k '(alpha)' demo",
            "demo a\t ",
            "demo alpha, ",
        ),
        (
            "compctl -q -S , -k '(alpha)' demo",
            "demo a\t",
            "demo alpha,",
        ),
        ("compctl -U -k '(alpha)' demo", "demo z\t", "demo alpha "),
        (
            "compctl -U -k '(alpha beta)' demo",
            "demo z\t",
            "demo alpha",
        ),
        ("compctl -k '(alpha beta)' demo", "demo z\t", "demo z"),
        (
            "compctl -X 'Found %n' -k '(z a)' demo",
            "demo z\t",
            "demo z ",
        ),
        (
            "compctl -y '(one two three)' -k '(z a)' demo",
            "demo z\t",
            "demo z ",
        ),
        (
            "compctl -M '' 'm:{a-z}={A-Z}'; compctl -k '(FOO fox)' demo",
            "demo fo\t",
            "demo fox ",
        ),
        (
            "compctl -M 'm:{a-z}={A-Z}'; compctl -k '(FOO)' demo",
            "demo fo\t",
            "demo FOO ",
        ),
        (
            "compctl -M 'm:{a-z}={A-Z}' -k '(FOO)' demo",
            "demo fo\t",
            "demo FOO ",
        ),
        (
            "compctl -M 'M:{a-z}={A-Z}' -k '(FOO)' demo",
            "demo fo\t",
            "demo foO ",
        ),
        (
            "compctl -k '(alpha)' target; compctl -l target demo",
            "demo a\t",
            "demo alpha ",
        ),
        (
            "compctl -k '(alpha)' target; compctl -l '' demo",
            "demo target a\t",
            "demo target alpha ",
        ),
        (
            "compctl -k '(alpha)' target; compctl -x 'r[-exec,;]' -l '' -- demo",
            "demo -exec target a\t",
            "demo -exec target alpha ",
        ),
        (
            "compctl -k '(alpha)' target; compctl -x 'p[2,3]' -l '' -- demo",
            "demo ignored target a\t",
            "demo ignored target alpha ",
        ),
        (
            "compctl -k '(alpha)' target; compctl -h target demo",
            "demo 'one a\t",
            "demo 'one alpha",
        ),
        (
            "compctl -k '(alpha)' target; compctl -h '' demo",
            "demo 'target a\t",
            "demo 'target alpha",
        ),
        (
            "compctl -U -K pick demo; pick() { read -cA pos; reply=(choice-${pos[2]}); }",
            "demo word\t",
            "demo choice-word ",
        ),
        (
            "compctl -C -k '(target)'; compctl -l '' demo",
            "demo ta\t",
            "demo target ",
        ),
        (
            "compctl -k '(alpha)' target; compctl -h '' demo",
            "demo 'target a'\t",
            "demo 'target alpha'",
        ),
        (
            "compctl -q -S , -k '(alpha)' demo",
            "demo a\t;",
            "demo alpha;",
        ),
        (
            "compctl -q -S :: -k '(alpha)' demo",
            "demo a\t:",
            "demo alpha:::",
        ),
        (
            "bindkey '^N' menu-complete; compctl -V g -k '(z b a b c)' demo",
            "demo \x0e\x0e",
            "demo b",
        ),
        (
            "bindkey '^N' menu-complete; compctl -V g -1 -k '(z z b a b c)' demo",
            "demo \x0e\x0e\x0e\x0e",
            "demo b",
        ),
        (
            "bindkey '^N' menu-complete; compctl -J g -2 -k '(z z b a b c)' demo",
            "demo \x0e\x0e\x0e",
            "demo b",
        ),
    ] {
        let mut session = session();
        eval(&mut session, setup);
        let mut terminal = Scripted::default();
        terminal.keys(keys.as_bytes());
        assert_eq!(
            play(&mut session, &mut terminal, false).0,
            want,
            "{setup}, {keys:?}"
        );
    }
}

// Listing rows retain their order. Terminal column padding is immaterial.
#[test]
fn legacy_completions_list_like_zsh_5_9_3() {
    for (setup, input, want) in [
        ("compctl -J grp -k '(z b a b c)' demo", "demo ", "a b c z"),
        ("compctl -V grp -k '(z b a b c)' demo", "demo ", "z b a c"),
        (
            "compctl -V grp -1 -k '(z z b a b c)' demo",
            "demo ",
            "z b a b c",
        ),
        (
            "compctl -V grp -2 -k '(z z b a b c)' demo",
            "demo ",
            "z z b a b c",
        ),
        (
            "compctl -J grp -2 -k '(z z b a b c)' demo",
            "demo ",
            "a b b c z z",
        ),
        (
            "compctl -J g -k '(z a)' -t+ + -J h -k '(q b)' demo",
            "demo ",
            "a z\nb q",
        ),
        (
            "compctl -J g -k '(z a)' -t+ + -V g -k '(z a)' demo",
            "demo ",
            "a z\nz a",
        ),
        (
            "compctl -J g -X 'Found %n' -k '(z a)' -t+ + -J g -X 'Found %n' -k '(q b)' demo",
            "demo ",
            "Found 4\na b q z",
        ),
        (
            "compctl -X 'Found %n' -k '(z a)' demo",
            "demo z",
            "Found 1\nz",
        ),
        ("compctl -X 'Found %n' -k '(z a)' demo", "demo m", ""),
        (
            "label=Found; compctl -Y '$label %n' -k '(a b)' demo",
            "demo ",
            "Found 2\na b",
        ),
        (
            "compctl -y '(one two three)' -k '(z a)' demo",
            "demo ",
            "one two three",
        ),
        (
            "labels=(red blue); compctl -y '$labels' -k '(z a)' demo",
            "demo ",
            "red blue",
        ),
        (
            r#"label() { reply=("Seen-$@"); }; compctl -y label -k '(z a)' demo"#,
            "demo ",
            "Seen-z a",
        ),
        (
            "candidates() { reply=(red blue); }; label() { desc=Labels; reply=(two one); }; compctl -K candidates -y label -Y '$desc %n' demo",
            "demo ",
            "Labels 2\ntwo one",
        ),
        (
            r#"labels=($'first
%N' last); compctl -y '$labels' -k '(z a)' demo"#,
            "demo ",
            "first\n%N\nlast",
        ),
    ] {
        let mut session = session();
        eval(&mut session, &format!("COLUMNS=80; {setup}"));
        session.shell.editor = Some(crate::Shared::new(Editor::new(
            input,
            "",
            1,
            Memory::default(),
            false,
            false,
        )));
        session
            .shell
            .complete("list-choices", None, &session.fds)
            .unwrap();
        let editor = session.shell.editor.as_ref().unwrap();
        let listing = editor
            .listing
            .lines()
            .map(|line| line.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(editor.text(), input, "{setup}");
        assert_eq!(listing, want, "{setup}, {input:?}");
    }
}

// zsh -fc and -fic in a shell with no prior history. Function commands
// start on the definition line, and are consequently unnumbered.
#[test]
fn builtin_errors_follow_zsh_5_9_3() {
    let dir = tempdir().unwrap();
    let cases = [
        ("integer 1a", ":integer", "not an identifier: 1a", true),
        ("read 1a <<< data", "", "not an identifier: 1a", true),
        ("zstat -A 1a .", "", "not an identifier: 1a", true),
        (
            "enable -p nosuch",
            ":enable",
            "invalid pattern: nosuch",
            true,
        ),
        ("logout", ":logout", "not login shell", true),
        ("fc -P x", ":fc", "too many arguments", false),
        (
            r#"fc -p "" word"#,
            ":fc",
            "HISTSIZE must be an integer",
            false,
        ),
        (
            r#"fc -p "" 25 word"#,
            ":fc",
            "SAVEHIST must be an integer",
            false,
        ),
        (
            "fc",
            ":fc",
            "current history line would recurse endlessly, aborted",
            false,
        ),
    ];
    let mut differences = Vec::new();
    for (command, builtin, message, aborts) in cases {
        for (program, interactive, name, line, stopped, continued) in [
            (
                "{}; print tail:$?",
                false,
                "zsh",
                ":1",
                (1, ""),
                (0, "tail:1\n"),
            ),
            (
                "f() { {}; print inner:$?; }; f; print tail:$?",
                false,
                "f",
                "",
                (1, ""),
                (0, "inner:1\ntail:0\n"),
            ),
            (
                "( {}; print inner:$? ); print tail:$?",
                false,
                "zsh",
                ":1",
                (0, "tail:1\n"),
                (0, "inner:1\ntail:0\n"),
            ),
            (
                "eval '{}; print inner:$?'; print tail:$?",
                false,
                "(eval)",
                ":1",
                (0, "tail:1\n"),
                (0, "inner:1\ntail:0\n"),
            ),
            (
                "{ {}; print inner:$? } always { print always:$?:$TRY_BLOCK_ERROR }; print tail:$?",
                false,
                "zsh",
                ":1",
                (1, "always:1:1\n"),
                (0, "inner:1\nalways:0:0\ntail:0\n"),
            ),
            (
                "{}; print tail:$?",
                true,
                "zsh",
                ":1",
                (1, ""),
                (0, "tail:1\n"),
            ),
            (
                "{} || print caught:$?; print tail:$?",
                false,
                "zsh",
                ":1",
                (1, ""),
                (0, "caught:1\ntail:0\n"),
            ),
            (
                "f() { {}; print inner:$?; }; f; print tail:$?",
                true,
                "f",
                "",
                (1, ""),
                (0, "inner:1\ntail:0\n"),
            ),
        ] {
            let source = format!("zmodload zsh/stat; {}", program.replace("{}", command));
            let mut state = crate::new_runtime("zsh", dir.path().to_owned(), &[]);
            if interactive {
                state.options.insert_id(opt!("interactive"));
            }
            let (status, out, err) = crate::tests::eval_in(&source, state);
            let (want_status, want_out) = if aborts { stopped } else { continued };
            let want_err = format!("{name}{builtin}{line}: {message}\n");
            if (status.last, out.as_str(), err.as_str())
                != (want_status, want_out, want_err.as_str())
            {
                differences.push(format!("{source} (interactive={interactive})\nzsh  {want_status} {want_out:?} {want_err:?}\nzeta {} {out:?} {err:?}", status.last));
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

// History entries and the completion word are supplied in memory. The
// expected window and pattern follow the -H rules in Doc/Zsh/compctl.yo.
#[test]
fn legacy_history_limits_events_before_filtering_words() {
    for (events, pattern, input, want) in [
        (1, "*Match", "demo newerM", "demo newerMatch "),
        (1, "*Match", "demo olderM", "demo olderM"),
        (2, "*Match", "demo olderM", "demo olderMatch "),
        (0, "*Match", "demo olderM", "demo olderMatch "),
        (-1, "*Match", "demo olderM", "demo olderMatch "),
        (0, "new*", "demo olderM", "demo olderM"),
        (0, "", "demo olderM", "demo olderMatch "),
        (0, "", "demo quotedM", "demo quotedM"),
    ] {
        let mut session = session();
        eval(
            &mut session,
            &format!("compctl -H {events} '{pattern}' demo"),
        );
        session.shell.history.record(b": olderMatch", 1);
        session
            .shell
            .history
            .record(b": newerMatch 'quotedMatch' $paramMatch", 2);
        let mut terminal = Scripted::default();
        terminal.keys(format!("{input}\t").as_bytes());
        assert_eq!(
            play(&mut session, &mut terminal, false).0,
            want,
            "{events} {pattern:?}"
        );
    }
}

// Interactive input discards the rest of the current event and goes on to
// the next one. These are the diagnostics from zsh 5.9.3 with -fis.
#[test]
fn builtin_errors_leave_interactive_input_available() {
    for (command, diagnostic) in [
        ("integer 1a", "integer: not an identifier: 1a\n"),
        ("read 1a <<< data", "zsh: not an identifier: 1a\n"),
        ("enable -p nosuch", "enable: invalid pattern: nosuch\n"),
        ("logout", "logout: not login shell\n"),
    ] {
        let mut session = session();
        session.shell.options.insert_id(opt!("interactive"));
        session.shell.options.insert_id(opt!("shinstdin"));
        session
            .submit_with(
                format!("{command}; print inner:$?").as_bytes(),
                true,
                |_| Ok(()),
            )
            .unwrap();
        assert!(!session.exited());
        session
            .submit_with(b"print outer:$?", true, |_| Ok(()))
            .unwrap();
        assert_eq!(output(&session, 1), "outer:1\n");
        assert_eq!(output(&session, 2), diagnostic);
    }
}

#[test]
fn pattern_toggle_applies_later_operands_before_the_error_unwinds() {
    let dir = tempdir().unwrap();
    let (status, out, err) = crate::tests::eval_at(
        r#"disable -p '*'; eval "enable -p nosuch '*'; print inner"; print tail:$?; [[ abc = a* ]] && print enabled"#,
        dir.path(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            0,
            "tail:1\nenabled\n",
            "(eval):enable:1: invalid pattern: nosuch\n",
        )
    );
}

// 5.9.3 leaves the editor in a subshell, so a widget lists the history there.
#[test]
fn fc_in_a_widget_reads_the_history_only_in_a_subshell() {
    let mut session = session();
    session.shell.history.record(b"print one", 1);
    eval(
        &mut session,
        "w() { fc -ln 1; direct=$?; (fc -ln 1) && BUFFER=\"direct:$direct\" }; zle -N w; bindkey '^T' w",
    );
    let mut terminal = Scripted::default();
    terminal.keys(b"\x14");
    assert_eq!(play(&mut session, &mut terminal, false).0, "direct:1");
    assert_eq!(output(&session, 1), "print one\n");
    assert!(output(&session, 2).contains("no interactive history within ZLE"));
}
