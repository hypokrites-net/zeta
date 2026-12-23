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

    let (status, out, err) = eval_at(": a b; < /dev/null; print $_", dir.path());
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "b\n", ""));

    let (status, out, err) = eval_at(": a b; 2> /dev/null; print $_", dir.path());
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "b\n", ""));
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
