// SPDX-License-Identifier: BSD-3-Clause
//! What the options of the editor change. The expected lines and output are
//! those of zsh 5.9.3 on a pseudoterminal, its attributes left out.
use super::*;

/// The session's terminal output for the typed keys, without attributes.
fn screen(s: &mut Interactive, keys: &str) -> String {
    let mut t = Scripted::default();
    for part in keys.split('…') {
        // The line is drawn before the next keys arrive.
        t.events.push_back(Input::Resize);
        t.keys(part.as_bytes());
    }
    s.edit(&mut t).unwrap();
    without_attributes(&t.output)
}

/// A session where Tab completes files (`dir1`) and parameters by itself, or
/// the words in `$W` through a function that logs what it was asked.
fn completing(setup: &str) -> (Interactive, tempfile::TempDir) {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("dir1")).unwrap();
    let mut s = session();
    s.shell.cwd = dir.path().to_owned();
    eval(
        &mut s,
        r#"
        _words() {
            compadd -- ${=W}
            print -r -- "$PREFIX|$SUFFIX|$compstate[exact]|$compstate[to_end]|${(j.,.)words}|$CURRENT"
        }
        zle -C words .expand-or-complete _words
        bindkey '^I' .expand-or-complete '^W' words
        unset W
        "#,
    );
    eval(&mut s, setup);
    (s, dir)
}

/// The line, the cursor and the bells after `keys`.
fn typed(s: &mut Interactive, keys: &str) -> (String, usize, usize) {
    let mut t = Scripted::default();
    t.keys(keys.as_bytes());
    let (line, cursor) = play(s, &mut t, false);
    let bells = t.output.iter().filter(|b| **b == 7).count();
    (line, cursor, bells)
}

#[test]
fn prompt_sp_marks_a_partial_line_and_prompt_cr_returns_the_carriage() {
    let blanks = |n: usize| " ".repeat(n);
    for (setup, expected) in [
        ("", format!("%{}\r \r\r> ", blanks(39))),
        ("PROMPT_EOL_MARK=", format!("{}\r\r\r> ", blanks(40))),
        (
            "PROMPT_EOL_MARK='<%B>'",
            format!("<>{}\r  \r\r> ", blanks(38)),
        ),
        ("unsetopt promptsp", "\r> ".into()),
        ("unsetopt promptcr", "> ".into()),
    ] {
        let mut s = session();
        eval(&mut s, "TERM=xterm; PS1='> '");
        eval(&mut s, setup);
        let got = screen(&mut s, "\x04");
        assert!(got.starts_with(&expected), "{setup}: {got:?}");
    }
    // A terminal that wraps at the last column itself gets a space less.
    let mut s = session();
    eval(&mut s, "TERM=unknown-terminal; PS1='> '");
    let got = screen(&mut s, "\x04");
    assert!(got.contains(&format!("{}\r", blanks(38))), "{got:?}");
    assert!(!got.contains(&blanks(39)), "{got:?}");
}

#[test]
fn prompt_cr_returns_the_carriage_at_a_continuation_too() {
    for (command, expected) in [("setopt", "\r+ "), ("unsetopt", "+ ")] {
        let mut s = session();
        eval(&mut s, &format!("PS2='+ '; {command} promptcr"));
        let got = screen(&mut s, "{\r\x03\x04");
        let (_, rest) = got.split_once("\r\r\n").unwrap();
        assert!(rest.starts_with(expected), "{command}: {got:?}");
    }
}

#[test]
fn ignore_eof_answers_with_a_message_until_the_tenth_time() {
    let hint = "zsh: use 'exit' to exit.";
    let count = |setup: &str, keys: &str| {
        let mut s = session();
        eval(&mut s, setup);
        let mut t = Scripted::default();
        t.keys(keys.as_bytes());
        s.edit(&mut t).unwrap();
        let out = String::from_utf8_lossy(&t.output).into_owned();
        (
            out.matches(hint).count(),
            out.matches('\x07').count(),
            t.events.len(),
        )
    };
    let keys = |n: usize| "\x04".repeat(n);
    assert_eq!(count("unsetopt ignoreeof", &keys(12)), (0, 0, 11));
    assert_eq!(count("setopt ignoreeof", &keys(12)), (10, 10, 2));
    // A command starts the count again.
    let again = format!("{}:\r{}", keys(9), keys(12));
    assert_eq!(count("setopt ignoreeof", &again), (19, 19, 2));
    // A widget of the user's own gets the key.
    let own = "setopt ignoreeof; own() { zle -U x }; zle -N own; bindkey '^D' own";
    assert_eq!(count(own, "\x04").0, 0);
    // Also under the name of the builtin that it calls, and as often as it comes.
    let wrapped = "setopt ignoreeof; own() { zle .list-choices; print -n x }
        zle -N delete-char-or-list own; LISTMAX=100000";
    let mut s = session();
    eval(&mut s, wrapped);
    let mut t = Scripted::default();
    t.keys(keys(12).as_bytes());
    s.edit(&mut t).unwrap();
    assert!(!String::from_utf8_lossy(&t.output).contains(hint));
    assert_eq!(output(&s, 1), "x".repeat(12));
    // Refused in a recursive edit, it leaves the line around that alone: the
    // end of the terminal's input then ends the shell at once.
    let mut s = session();
    let edit = "setopt ignoreeof; own() { zle recursive-edit }; zle -N own; bindkey '^T' own";
    eval(&mut s, edit);
    let mut t = Scripted::default();
    t.keys(b"\x14\x04");
    s.edit(&mut t).unwrap();
    assert!(String::from_utf8_lossy(&t.output).contains(hint));
    assert_eq!(t.entries, 1);
    // `vared` does not heed the option.
    for (allow_eof, keys, value) in [(true, "\x04", None), (false, "\x04a\r", Some(&b"a"[..]))] {
        let mut s = session();
        eval(&mut s, "setopt ignoreeof; bindkey '^D' beginning-of-line");
        let edit = VaredEdit {
            name: b"",
            allow_eof,
            allow_history: false,
            prompt: None,
            rprompt: None,
            init_map: None,
            vicmd_map: None,
            init_widget: None,
            finish_widget: None,
        };
        let mut t = Scripted::default();
        t.keys(keys.as_bytes());
        let got = s.shell.vared_edit(b"", &edit, &s.fds, &mut t).unwrap();
        assert_eq!(got.as_deref(), value);
        assert!(!String::from_utf8_lossy(&t.output).contains(hint));
    }
    let login = "setopt ignoreeof; unsetopt promptsp";
    let mut s = session();
    eval(&mut s, login);
    s.shell.options.insert("login");
    assert!(screen(&mut s, "\x04").contains("zsh: use 'logout' to logout."));
}

#[test]
fn ignore_eof_keeps_the_prompt_on_its_line() {
    let mut s = session();
    eval(
        &mut s,
        "setopt ignoreeof; unsetopt promptsp promptcr; PS1='> '",
    );
    let got = screen(&mut s, "\x04…:\r");
    assert!(
        got.starts_with("> \x07\r\r\nzsh: use 'exit' to exit.\x1b[1A\r\x1b[2C\r> :\r\r\n\x1b[J"),
        "{got:?}"
    );
}

#[test]
fn transient_rprompt_leaves_no_right_prompt_behind() {
    for (command, expected) in [("setopt", ":\x1b[K\r\r\n"), ("unsetopt", ":\r\r\n")] {
        let mut s = session();
        eval(
            &mut s,
            &format!("PS1='> '; RPS1=right; {command} transientrprompt"),
        );
        let got = screen(&mut s, ":\r");
        assert!(got.contains("right"), "{command}: {got:?}");
        assert!(got.contains(expected), "{command}: {got:?}");
    }
}

#[test]
fn emacs_and_vi_select_the_keymap() {
    let mut s = session();
    eval(
        &mut s,
        "show() { print $options[emacs] $options[vi] $(bindkey -lL main) }
        setopt vi; show; setopt emacs; show; set -o vi; show; unsetopt vi; show
        setopt vi; bindkey -e; show
        emulate zsh -c 'setopt vi' 2>/dev/null; print $?; show",
    );
    assert_eq!(
        output(&s, 1),
        "off on bindkey -A viins main\non off bindkey -A emacs main\n\
         off on bindkey -A viins main\noff off bindkey -A viins main\n\
         off on bindkey -A emacs main\n1\noff on bindkey -A emacs main\n"
    );
}

#[test]
fn hist_beep_rings_when_only_copies_of_the_line_are_left() {
    for (setup, bells) in [
        ("setopt histignoredups histbeep", 1),
        ("setopt histignoredups; unsetopt histbeep", 0),
        ("unsetopt histignoredups; setopt histbeep", 0),
    ] {
        for up in ["\x10", "\x1b[A"] {
            let mut s = session();
            eval(&mut s, setup);
            eval(&mut s, "print -s ': a'");
            assert_eq!(typed(&mut s, &format!(": a{up}")), (": a".into(), 3, bells));
        }
    }
    // An event equal to the line is passed over.
    let mut s = session();
    eval(
        &mut s,
        "setopt histignoredups; print -s ': b'; print -s ': a'",
    );
    assert_eq!(typed(&mut s, ": a\x10").0, ": b");
    assert_eq!(typed(&mut s, "\x10\x10\x10\x10"), (": b".into(), 3, 0));
}

#[test]
fn sun_keyboard_hack_drops_a_stray_backquote() {
    let mut s = session();
    eval(&mut s, "setopt sunkeyboardhack");
    screen(&mut s, "print a`\rprint `print b`\r");
    assert_eq!(output(&s, 1), "a\nb\n");
    let mut s = session();
    eval(&mut s, "unsetopt sunkeyboardhack");
    screen(&mut s, "print a`\r\x03print c\r");
    assert_eq!(output(&s, 1), "c\n");
}

#[test]
fn list_beep_rings_while_the_word_is_ambiguous() {
    for (setup, bells) in [
        ("setopt listbeep", [0, 1, 2]),
        ("unsetopt listbeep", [0, 0, 0]),
        // Without LIST_AMBIGUOUS the list comes with the common prefix.
        ("setopt listbeep; unsetopt listambiguous", [1, 1, 2]),
    ] {
        let (mut s, _dir) = completing(setup);
        eval(&mut s, "W='foobar foobaz'");
        let got =
            [("x foo\x17", 7), ("x fooba\x17", 7), ("x fooba\x17\x17", 8)].map(|(keys, cursor)| {
                let (_, at, bells) = typed(&mut s, keys);
                assert_eq!(at, cursor, "{setup} {keys:?}");
                bells
            });
        assert_eq!(got, bells, "{setup}");
    }
}

#[test]
fn menu_complete_takes_the_first_match_at_once() {
    for (command, lines) in [
        ("setopt", ["x foobar", "x foobaz", "x foobar"]),
        ("unsetopt", ["x fooba", "x fooba", "x foobar"]),
    ] {
        let (mut s, _dir) = completing(&format!("{command} menucomplete; W='foobar foobaz'"));
        for (i, line) in lines.iter().enumerate() {
            let keys = format!("x foo{}", "\x17".repeat(i + 1));
            assert_eq!(typed(&mut s, &keys).0, *line, "{command} {i}");
        }
    }
}

#[test]
fn complete_in_word_works_from_the_cursor() {
    let back = "\x02\x02\x17";
    for (command, words, keys, line, cursor, asked) in [
        (
            "setopt",
            "foobar foobaz",
            "x fooar",
            "x foobar ",
            9,
            "foo|ar",
        ),
        (
            "unsetopt",
            "foobar foobaz",
            "x fooar",
            "x fooar",
            5,
            "fooar|",
        ),
        ("setopt", "foobar foobaz", "x fooba", "x fooba", 5, "foo|ba"),
        (
            "unsetopt",
            "foobar foobaz",
            "x fooba",
            "x fooba",
            7,
            "fooba|",
        ),
        ("unsetopt", "foobar", "x foob", "x foobar ", 9, "foob|"),
    ] {
        let (mut s, _dir) = completing(&format!("{command} completeinword; W='{words}'"));
        let (got, at, _) = typed(&mut s, &format!("{keys}{back}"));
        assert_eq!((got.as_str(), at), (line, cursor), "{command} {keys}");
        assert!(output(&s, 1).starts_with(&format!("{asked}|")), "{asked}");
    }
    // The closing quote stays outside the word; a whole word that is no
    // parameter's name has no matches.
    for (keys, line) in [
        ("x \"fo\"\x02\x02\x17", "x \"foobar\" "),
        ("x ${pva}z\x02\x02\t", "x ${pva}z"),
    ] {
        let (mut s, _dir) = completing("W=foobar; pval=1");
        let got = typed(&mut s, keys).0;
        assert_eq!(got.trim_end(), line.trim_end(), "{keys:?}");
    }
}

#[test]
fn always_to_end_lets_a_menu_from_inside_a_word_drop_its_slash() {
    for (setup, end, line) in [
        ("setopt alwaystoend", "match", "x dir1 "),
        ("unsetopt alwaystoend", "single", "x dir1/ "),
    ] {
        let (mut s, _dir) = completing(&format!("setopt menucomplete; {setup}"));
        eval(
            &mut s,
            "_dirs() { compadd -f -- dir1 dir2; print $compstate[to_end] }
            zle -C words .expand-or-complete _dirs",
        );
        fs::create_dir(s.shell.cwd.join("dir2")).unwrap();
        assert_eq!(typed(&mut s, "x di\x02\x17 ").0, line, "{setup}");
        assert_eq!(output(&s, 1), format!("{end}\n"));
        assert_eq!(typed(&mut s, "x di\x17 ").0, "x dir1 ");
    }
}

// _prefix asks for this before it sets `to_end`.
#[test]
fn the_unambiguous_part_of_the_matches_is_known_to_the_function() {
    let (mut s, _dir) = completing("setopt completeinword");
    eval(
        &mut s,
        "_ask() { ISUFFIX=$SUFFIX SUFFIX=; compadd -- ${=W}; print -r -- \"<$compstate[unambiguous]>\" }
        zle -C words .expand-or-complete _ask",
    );
    for (words, keys, common) in [
        ("foobar foobaz", "x foo\x17", "<fooba>"),
        ("foobar", "x foo\x17", "<foobar>"),
        ("foobar foobaz", "x foosuf\x02\x02\x02\x17", "<foobasuf>"),
        ("none", "x foo\x17", "<>"),
    ] {
        eval(&mut s, &format!("W='{words}'"));
        typed(&mut s, keys);
        assert_eq!(output(&s, 1).lines().last(), Some(common), "{keys:?}");
    }
}

#[test]
fn rec_exact_accepts_a_word_that_others_begin_with() {
    for (command, lines) in [
        ("setopt", ["x foo ", "x foo", "x foo"]),
        ("unsetopt", ["x foo", "x foo", "x foo"]),
    ] {
        let (mut s, _dir) = completing(&format!("{command} recexact; W='foo foobar'"));
        // What completion itself inserted is not taken for the user's word.
        for (keys, line) in ["x foo\x17", "x fo\x17", "x fo\x17\x17"].iter().zip(lines) {
            assert_eq!(typed(&mut s, keys).0, line, "{command} {keys:?}");
        }
        let exact = if command == "setopt" { "accept" } else { "" };
        assert!(output(&s, 1).starts_with(&format!("foo||{exact}|match|")));
    }
}

#[test]
fn complete_aliases_keeps_the_alias_in_the_words() {
    for (command, words) in [("setopt", "q,|2"), ("unsetopt", "echo,hi,|3")] {
        let (mut s, _dir) = completing(&format!("{command} completealiases; W=abc"));
        eval(&mut s, "alias q='echo hi'");
        assert_eq!(typed(&mut s, "q \x17").0, "q abc ");
        // The word being completed is itself never expanded.
        typed(&mut s, "q\x17");
        assert_eq!(output(&s, 1), format!("|||match|{words}\nq|||match|q|1\n"));
    }
}

#[test]
fn completed_parameters_and_directories_get_removable_endings() {
    let defaults = [
        ("$mydi\t", "$mydir/"),
        ("$pva\t", "$pval "),
        ("$pva\t:", "$pval:"),
        ("$pva\t[", "$pval["),
        ("$pva\t-", "$pval -"),
        ("$pva\t}", "$pval }"),
        ("$pva\t ", "$pval "),
        ("$pva\t;", "$pval;"),
        ("$pva\t|", "$pval|"),
        ("${pva\t", "${pval} "),
        ("${pva\t:", "${pval:"),
        ("${pva\t#", "${pval#"),
        ("${pva\t,", "${pval} ,"),
        ("${mydi\t", "${mydir}/"),
        ("${mydi\t:", "${mydir:"),
        ("$yar\t", "$yarr "),
        ("$nodi\t", "$nodir "),
        ("$mydi\t:", "$mydir:"),
        ("$mydi\t/", "$mydir/"),
        ("$mydi\t ", "$mydir "),
        ("$mydi\tq", "$mydir/q"),
        ("di\t", "dir1/"),
        ("di\t ", "dir1 "),
        ("di\t/", "dir1/"),
        ("di\t;", "dir1;"),
        ("di\t|", "dir1|"),
        ("di\tq", "dir1/q"),
    ];
    for (option, changed) in [
        ("", &[][..]),
        (
            "autoparamkeys",
            &[
                ("$pva\t:", "$pval :"),
                ("$pva\t[", "$pval ["),
                ("${pva\t:", "${pval} :"),
                ("${pva\t#", "${pval} #"),
                ("${mydi\t:", "${mydir}/:"),
                ("$mydi\t:", "$mydir/:"),
            ],
        ),
        (
            "autoparamslash",
            &[
                ("$mydi\t", "$mydir "),
                ("${mydi\t", "${mydir} "),
                ("$mydi\t/", "$mydir /"),
                ("$mydi\tq", "$mydir q"),
            ],
        ),
        (
            "autoremoveslash",
            &[
                ("$mydi\t/", "$mydir//"),
                ("$mydi\t ", "$mydir/ "),
                ("di\t ", "dir1/ "),
                ("di\t/", "dir1//"),
                ("di\t;", "dir1/;"),
                ("di\t|", "dir1/|"),
            ],
        ),
    ] {
        let (mut s, dir) = completing("pval=abc; yarr=(a b); nodir=/nonexist");
        let path = String::from_utf8(crate::word::directory_bytes(dir.path())).unwrap();
        eval(&mut s, &format!("mydir='{path}'"));
        if !option.is_empty() {
            eval(&mut s, &format!("unsetopt {option}"));
        }
        for (keys, line) in defaults {
            let line = changed.iter().find(|c| c.0 == keys).map_or(line, |c| c.1);
            let got = typed(&mut s, &format!("x {keys}")).0;
            assert_eq!(got, format!("x {line}"), "no {option}: {keys:?}");
        }
    }
}

#[test]
fn an_accepted_directory_loses_the_slash_completion_added() {
    for (command, line) in [("setopt", "dir1"), ("unsetopt", "dir1/")] {
        let (mut s, _dir) = completing(&format!("{command} autoremoveslash"));
        screen(&mut s, "print di\t\r");
        assert_eq!(output(&s, 1), format!("{line}\n"), "{command}");
    }
}

#[test]
fn mail_warning_uses_the_access_time_and_mailpath_takes_precedence() {
    let dir = tempdir().unwrap();
    let start = 1_700_000_000;
    let later = std::time::UNIX_EPOCH + Duration::from_secs(start + 10);
    fs::create_dir(dir.path().join("incoming")).unwrap();
    for (name, accessed, modified) in [
        ("incoming/letter", later, later),
        ("inbox", later, later),
        ("read", later + Duration::from_secs(1), later),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, "mail").unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_accessed(accessed)
                    .set_modified(modified),
            )
            .unwrap();
    }
    for (cmd, warning) in [
        ("setopt", "The mail in read has been read.\n"),
        ("unsetopt", ""),
    ] {
        let mut s = session();
        s.shell.cwd = dir.path().to_owned();
        let clock = crate::clock::ManualClock::new(start as i64);
        s.shell.install_clock(clock.clone());
        s.shell.mail_checked = start as i64;
        eval(
            &mut s,
            &format!("unset MAILPATH; MAIL=inbox; MAILCHECK=0; {cmd} mailwarning"),
        );
        clock.add_wall(5);
        s.cooked_precmd();
        eval(&mut s, "MAILCHECK=5");
        s.cooked_precmd();
        assert_eq!(output(&s, 2), "");
        clock.add_wall(1);
        s.cooked_precmd();
        eval(&mut s, "MAILCHECK=-1; MAILPATH='incoming?new $_'");
        s.cooked_precmd();
        eval(&mut s, "MAILPATH='inbox?new $_:read'");
        clock.add_wall(6);
        s.cooked_precmd();
        // Both timestamps now precede the last check.
        s.cooked_precmd();
        assert_eq!(
            output(&s, 2),
            format!("You have new mail.\nnew incoming/letter\nnew inbox\n{warning}")
        );
    }
}

#[test]
fn glob_complete_cycles_instead_of_expanding_the_pattern() {
    for (setup, keys, expected) in [
        ("unsetopt globcomplete", "x fo*ba?\t", "x foobar foobaz "),
        ("setopt globcomplete", "x fo*ba?\t", "x foobar"),
        ("setopt globcomplete", "x fo*ba?\t\t", "x foobaz"),
        (
            "unsetopt globcomplete; setopt menucomplete",
            "x fo*ba?\t",
            "x foobar foobaz ",
        ),
        (
            "setopt globcomplete; unsetopt automenu",
            "x fo*b\t\t",
            "x foobaz",
        ),
        ("setopt globcomplete menucomplete", "x fo*b\t\t", "x foobaz"),
        (
            "setopt globcomplete completeinword",
            "x fo?ar\x02\x02\t",
            "x foobar ",
        ),
        ("setopt globcomplete", "x fo\t", "x fooba"),
        (
            "setopt globcomplete; W='foobar foobaz'",
            "x fo*b\x17\x17",
            "x foobaz",
        ),
        ("setopt globcomplete", "x fo\\*\t", "x fo\\*"),
    ] {
        let (mut s, dir) = completing(setup);
        for name in ["foobar", "foobaz"] {
            fs::write(dir.path().join(name), "").unwrap();
        }
        assert_eq!(typed(&mut s, keys).0, expected, "{setup} {keys:?}");
    }
}

#[test]
fn combining_chars_draw_and_move_with_the_base() {
    for (cmd, shown, back, erased) in [
        ("setopt", "e\u{301}\u{302}", 2, "x "),
        ("unsetopt", "e<0301><0302>", 4, "x e\u{301}"),
    ] {
        let mut s = session();
        eval(&mut s, &format!("{cmd} combiningchars"));
        let text = "x e\u{301}\u{302}";
        assert_eq!(typed(&mut s, &format!("{text}\x02")).1, back);
        let mut t = Scripted::default();
        eval(&mut s, "bindkey -v");
        t.keys(format!("{text}Z\x1bh").as_bytes());
        assert_eq!(play(&mut s, &mut t, true).1, back);
        eval(&mut s, "bindkey -e");
        assert_eq!(typed(&mut s, &format!("{text}\x7f")).0, erased);
        assert_eq!(typed(&mut s, &format!("{text}\x02\x06")).1, 5);
        assert_eq!(typed(&mut s, &format!("{text}\x02\x04")).0, erased);
        let got = screen(&mut s, &format!("{text}…\x03"));
        assert!(got.contains(shown), "{cmd} {got:?}");
    }
}

#[test]
fn single_line_zle_scrolls_and_returns_to_the_prompt() {
    for cmd in ["setopt", "unsetopt"] {
        let mut s = session();
        eval(
            &mut s,
            &format!("PS1='P '; unsetopt promptsp; {cmd} singlelinezle"),
        );
        let got = screen(
            &mut s,
            ": 123456789012345678901234567890123456789012345…\x01…\x03",
        );
        if cmd == "setopt" {
            assert!(got.contains("<890123456789012345"), "{got:?}");
            assert!(
                got.contains("P : 1234567890123456789012345678901234>"),
                "{got:?}"
            );
        } else {
            assert!(
                got.contains("P : 123456789012345678901234567890123456789012345"),
                "{got:?}"
            );
        }
    }
}
