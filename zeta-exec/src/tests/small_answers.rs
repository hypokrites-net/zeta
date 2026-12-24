use super::*;

#[test]
fn autoload_m_lists_matching_functions() {
    let (status, out, err) = eval("f() { :; }; autoload -m 'f*'; print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "f () {\n\t:\n}\n0\n", "")
    );

    let (status, out, err) = eval("f() { :; }; autoload fa fb; autoload -m 'f*'; print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            0,
            "f () {\n\t:\n}\nfa () {\n\t# undefined\n\tbuiltin autoload -X\n}\nfb () {\n\t# undefined\n\tbuiltin autoload -X\n}\n0\n",
            ""
        )
    );

    // With a flag nothing is listed, and those not yet loaded take it.
    let (status, out, err) =
        eval("f() { :; }; autoload fa; autoload -Um 'f*'; print $?; functions fa");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            0,
            "0\nfa () {\n\t# undefined\n\tbuiltin autoload -XU\n}\n",
            ""
        )
    );

    let (status, out, err) = eval("autoload -m 'a*'; print $?");
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "0\n", ""));
}

#[test]
fn bare_redirection_sets_last_argument() {
    let dir = tempdir().unwrap();

    let (status, out, err) = eval_at(": a b; > out; print $_", dir.path());
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "cat\n", ""));

    let (status, out, err) = eval_at(": a b; NULLCMD=:; > out; print $_", dir.path());
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, ":\n", ""));

    let (status, out, err) = eval_at("f() { :; }; : a b; NULLCMD=f; > out; print $_", dir.path());
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "f\n", ""));

    for (script, want) in [
        (": a b; < /dev/null; print $_", "more\n"),
        (": a b; 2> /dev/null; print $_", "cat\n"),
        (": a b; 3< /dev/null; print $_", "more\n"),
        (": a b; < /dev/null > out; print $_", "cat\n"),
    ] {
        let (status, out, err) = eval_at(script, dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, want, ""),
            "{script}"
        );
    }
}

#[test]
fn eval_trailing_backslash_reports_empty_command() {
    let (status, out, err) = eval(r"eval '\'; print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "126\n", "(eval):1: permission denied: \n")
    );

    let (status, out, err) = eval(r"path=(); eval 'a\'; print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "127\n", "(eval):1: command not found: a\n")
    );
}

/// Recorded with zsh 5.9.3 under LC_ALL=C.UTF-8. The basic cases are with
/// `control_characters_of_a_range_are_visible_text`.
#[test]
fn options_decide_how_a_character_range_is_shown() {
    for (code, want) in [
        (
            r"r=({$'\1'..$'\2'}); print $#r ${#r[1]}; typeset -p r",
            "2 2\ntypeset -a r=( '^A' '^B' )\n",
        ),
        (
            r"print -r -- {$'\u89'..$'\u8b'}",
            "\\M-\\t \\M-\\n \\M-^K\n",
        ),
        (
            r"setopt printeightbit; r=({$'\u9f'..$'\u9f'}); [[ $r == $'\u9f' ]]; print $? {$'\1'..$'\1'}",
            "0 ^A\n",
        ),
        (
            r"setopt braceccl; r=({$'\1'-$'\2'}); print ${#r[1]}; typeset -p r",
            "1\ntypeset -a r=( $'\\C-A' $'\\C-B' )\n",
        ),
        (
            r"unsetopt multibyte; print -r -- {$'\1'..$'\2'} {$'\x89'..$'\x89'} {é..ê}",
            "^A ^B \\M-\\t {é..ê}\n",
        ),
    ] {
        let (status, out, err) = eval(code);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, want, ""),
            "{code}"
        );
    }
}

/// Recorded with zsh 5.9.3, which says `local '#'` where the development
/// version, as `typeset +` here, says `local hide '#'`.
#[test]
fn hiding_by_pattern_makes_local_ones_of_the_punctuation_parameters() {
    for (code, want, error) in [
        (
            "f() { typeset -h +g -m '[#]'; typeset +m '[#]'; print \"[$#]\"; unset -m '[#]'; print st $? \"[$#]\"; typeset -m '[#]'; }; f x; print $#",
            "local hide '#'\n[]\nst 0 []\n0\n",
            "",
        ),
        (
            "f() { typeset -h +g -m '*'; unset -m '*'; integer i=9; typeset; print \"$#,$?,$!,$-,$$\"; }; f a b; g() { print $# $0; }; g a",
            "integer local i=9\n,,,,\n1 g\n",
            "",
        ),
        (
            "f() { typeset +g -m '[#]'; print $? $#; }; f x",
            "0 1\n",
            "",
        ),
        (
            "unset -m '[#]'; print no",
            "",
            "zsh:1: read-only variable: #\n",
        ),
    ] {
        let (_, out, err) = eval(code);
        assert_eq!((out.as_str(), err.as_str()), (want, error), "{code}");
    }
}

/// The K01 suite of the development version: without -n a pattern that
/// matches a reference unsets what it refers to.
#[test]
fn unset_by_pattern_follows_references() {
    for (code, want) in [
        (
            "f() { typeset v=foo; typeset -n r=v q=r; unset $@; typeset -p v r q; }; f -m r 2>/dev/null",
            "typeset -n r=v\ntypeset -n q=r\n",
        ),
        (
            "f() { typeset v=foo; typeset -n r=v q=r; unset $@; typeset -p v r q; }; f -nm r 2>/dev/null",
            "typeset v=foo\ntypeset -n q=r\n",
        ),
        (
            "typeset -n r=nothing; unset -m r; print $?; typeset -p r",
            "0\ntypeset -n r=nothing\n",
        ),
        (
            "g=1; f() { typeset -n r=g; () { local g=2; unset -m r; print $g; }; print ${+g}; }; f",
            "2\n0\n",
        ),
    ] {
        let (_, out, _) = eval(code);
        assert_eq!(out, want, "{code}");
    }
}

/// A name from outside, a file of an archive for example, must not send the
/// terminal any sequence. zsh 5.9.3 shows the same text.
#[test]
fn messages_show_control_characters_of_names() {
    let shown = r"a^[]0;b^G\n\tc";
    let name = r"n=$'a\e]0;b\a\n\tc'; ";
    // The systems have their own words for a file that is not there.
    for (code, end) in [
        ("cd $n", format!(": {shown}\n")),
        ("print <$n", format!(": {shown}\n")),
        ("$n", format!("zsh:1: command not found: {shown}\n")),
        (
            "print -r -- *$n",
            format!("zsh:1: no matches found: *{shown}\n"),
        ),
        (
            "trap : $n",
            format!("zsh:trap:1: undefined signal: {shown}\n"),
        ),
        (
            "$n() { nosuch }; $n",
            format!("{shown}: command not found: nosuch\n"),
        ),
        (
            "$n() { logout }; $n",
            format!("{shown}:logout: not login shell\n"),
        ),
        (
            "f() { zparseopts -F a=x }; f --$n",
            format!("f: bad option: --{shown}\n"),
        ),
        // A program's own output stays as it is.
        ("print -rnu2 -- $n", "a\x1b]0;b\x07\n\tc".into()),
    ] {
        let (_, _, err) = eval(&format!("{name}{code}"));
        assert!(err.ends_with(&end), "{code}: {err:?}");
    }
}

/// The name of a file stands before the messages about its text.
#[cfg(unix)]
#[test]
fn messages_show_control_characters_of_the_script() {
    let (_, _, err) = eval(
        r#"n=$'./a\e]0;b\a'; for text in ')' 'nosuch' 'trap ")" USR1; kill -USR1 $$' 'print ${|)}'; do
  print -r -- $text >$n; . $n
done"#,
    );
    assert_eq!(err.matches("./a^[]0;b^G:1: ").count(), 4, "{err:?}");
    assert!(!err.contains('\x1b'), "{err:?}");
}
