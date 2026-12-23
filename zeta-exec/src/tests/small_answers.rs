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
