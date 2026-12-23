use crate::tests::eval;

const MODES: &[&str] = &[
    "emulate zsh",
    "emulate sh",
    "emulate ksh",
    "setopt posixbuiltins",
];

#[test]
fn ppid_identifies_the_parent_and_is_omitted_from_declarations() {
    for mode in MODES {
        let script = format!("{mode}; typeset -p PPID; print -r -- $? ${{(t)PPID}} $PPID");
        let (status, out, err) = eval(&script);
        assert_eq!((status.last, err.as_str()), (0, ""), "{mode}");
        let parent = crate::platform::readiness::parent_pid();
        assert_eq!(
            out,
            format!("0 integer-readonly-special {parent}\n"),
            "{mode}"
        );
    }
}

#[test]
fn ppid_writes_abort_except_in_arithmetic_commands() {
    for mode in MODES {
        for command in [
            "PPID=foo",
            "PPID=(foo)",
            "PPID=9 true",
            "typeset PPID=1",
            "unset PPID",
            "read PPID <<<value",
            "for PPID in a; do print body; done",
            "print $((PPID=3))",
            "(( PPID++ ))",
            "let PPID=4",
        ] {
            let script = format!("{mode}; {command}; print continued:$?");
            let (status, out, err) = eval(&script);
            let expected = if command.starts_with("((") {
                (0, "continued:2\n")
            } else if command.starts_with("let ") {
                (0, "continued:1\n")
            } else {
                (1, "")
            };
            assert_eq!((status.last, out.as_str()), expected, "{script}: {err}");
            assert_eq!(err, "zsh:1: read-only variable: PPID\n", "{script}");
        }
    }
}

#[test]
fn a_hidden_local_can_shadow_a_readonly_special() {
    let (status, out, err) =
        eval("f() { local -h PPID=foo; print $PPID ${(t)PPID}; }; f; print ${(t)PPID}");
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out, "foo scalar-local-hide\ninteger-readonly-special\n");
    for mode in MODES {
        let (status, out, err) = eval(&format!("{mode}; f() {{ local PPID=2; }}; f; print bad"));
        assert_eq!(status.last, i32::from(*mode != "emulate zsh"), "{mode}");
        assert_eq!(out, "");
        assert_eq!(err, "f: read-only variable: PPID\n");
    }
}

#[test]
fn punctuation_aliases_have_types_but_are_invalid_unset_operands() {
    for (name, kind) in [
        ("?", "integer"),
        ("!", "integer"),
        ("#", "integer"),
        ("$", "integer"),
        ("-", "scalar"),
        ("@", "array"),
        ("*", "array"),
    ] {
        let script = format!("print ${{(t){name}}}; unset -- '{name}'; print bad");
        let (status, out, err) = eval(&script);
        assert_eq!(status.last, 1, "{script}");
        assert_eq!(out, format!("{kind}-readonly-special\n"), "{script}");
        assert_eq!(
            err,
            format!("zsh:unset:1: {name}: invalid parameter name\n")
        );
    }
}

#[test]
fn readonly_specials_keep_their_types_and_reject_mutation() {
    for (name, kind) in [
        ("ARGC", "integer"),
        ("HISTCMD", "scalar"),
        ("LINENO", "integer"),
        ("status", "integer"),
        ("TTYIDLE", "integer"),
        ("ZSH_SUBSHELL", "integer"),
        ("ZSH_EVAL_CONTEXT", "scalar"),
        ("zsh_eval_context", "array"),
    ] {
        let tied = if kind == "integer" { "" } else { "-tied" };
        let (status, out, err) = eval(&format!("typeset -p {name}; print ${{(t){name}}}"));
        assert_eq!((status.last, err.as_str()), (0, ""), "{name}");
        let expected = if name == "HISTCMD" {
            "scalar-special\n".into()
        } else {
            format!("{kind}-readonly{tied}-special\n")
        };
        assert_eq!(out, expected, "{name}");
        for command in [
            format!("{name}=x"),
            format!("unset {name}"),
            format!("read {name} <<<x"),
            format!("for {name} in x; do print bad; done"),
            format!("(( {name}=9 ))"),
        ] {
            let (status, out, err) = eval(&command);
            let code = if command.starts_with("((") { 2 } else { 1 };
            assert_eq!((status.last, out.as_str()), (code, ""), "{command}");
            assert_eq!(err, format!("zsh:1: read-only variable: {name}\n"));
        }
    }
}

#[test]
fn typeset_checks_special_type_and_posix_redeclaration() {
    for mode in MODES {
        let (status, out, err) = eval(&format!("{mode}; typeset PPID=(x); print bad"));
        assert_eq!((status.last, out.as_str()), (1, ""));
        assert_eq!(
            err,
            "zsh:typeset:1: PPID: can't assign array value to non-array special\n"
        );
        let (status, out, err) = eval(&format!("{mode}; typeset zsh_eval_context=x; print bad"));
        assert_eq!((status.last, out.as_str()), (1, ""));
        assert_eq!(
            err,
            if *mode == "emulate zsh" {
                "zsh:typeset:1: zsh_eval_context: inconsistent type for assignment\n"
            } else {
                "zsh:1: read-only variable: zsh_eval_context\n"
            }
        );
        for flag in ["+r", "-a"] {
            let (status, out, err) = eval(&format!("{mode}; typeset {flag} PPID; print bad"));
            assert_eq!((status.last, out.as_str()), (1, ""), "{mode} {flag}");
            assert_eq!(
                err,
                "zsh:typeset:1: PPID: can't change type of a special parameter\n"
            );
        }
        let (status, _, err) = eval(&format!("{mode}; typeset -i PPID"));
        if *mode == "emulate zsh" {
            assert_eq!((status.last, err.as_str()), (0, ""));
        } else {
            assert_eq!(
                (status.last, err.as_str()),
                (1, "zsh:1: read-only variable: PPID\n")
            );
        }
    }
}
