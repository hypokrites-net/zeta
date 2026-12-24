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

/// Recorded with zsh 5.9.3 under LC_ALL=C.UTF-8. A range of characters gives
/// what is shown for each of them, a list of characters the characters.
#[test]
fn character_ranges_hold_what_is_shown_for_a_control_character() {
    for (code, want) in [
        (
            r"r=({$'\1'..$'\2'}); print $#r ${#r[1]}; typeset -p r",
            "2 2\ntypeset -a r=( '^A' '^B' )\n",
        ),
        (
            r"r=({$'\2'..$'\1'}); typeset -p r",
            "typeset -a r=( '^B' '^A' )\n",
        ),
        (
            r"print -r -- {$'\t'..$'\n'}x {$'\C-?'..$'\C-?'} {a..c}",
            "\\tx \\nx ^? a b c\n",
        ),
        (
            r"r=(a{$'\1'..$'\2'}b{$'\e'..$'\e'}c); typeset -p r",
            "typeset -a r=( 'a^Ab^[c' 'a^Bb^[c' )\n",
        ),
        (
            r"print -r -- {$'\u88'..$'\u8a'} {$'\u9f'..$'\ua1'}; setopt printeightbit; r=({$'\u9f'..$'\u9f'}); [[ $r == $'\u9f' ]]; print $?",
            "\\M-^H \\M-\\t \\M-\\n \\M-^_ \u{a0} \u{a1}\n0\n",
        ),
        (
            r"setopt braceccl; r=({$'\1'-$'\2'}); print ${#r[1]}; typeset -p r",
            "1\ntypeset -a r=( $'\\C-A' $'\\C-B' )\n",
        ),
        (
            r"unsetopt multibyte; print -r -- {$'\1'..$'\2'} {$'\x89'..$'\x89'} {$'\xa1'..$'\xa1'}",
            "^A ^B \\M-\\t \u{a1}\n",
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
