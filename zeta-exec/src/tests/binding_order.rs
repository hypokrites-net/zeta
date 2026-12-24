//! Bindings that share a value are put back in one order, the last one first.
//! The order of a hash map is another one for each map, so every case runs
//! often enough that chance cannot pass it.
use super::{Descriptors, Interactive, eval_at};

/// What the script prints, which is the same in every round.
fn each_round(setup: &str, round: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let script = format!("{setup}\nrepeat 40; do\n{round}\ndone");
    let (_, out, err) = eval_at(&script, dir.path());
    assert_eq!(err, "", "{round}");
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines.len(), 40, "{out}");
    assert!(lines.iter().all(|line| *line == lines[0]), "{out}");
    lines[0].into()
}

#[test]
fn hiding_and_unsetting_every_parameter_keeps_path() {
    // Suite E03posix does this. A lost PATH is lost for all later rounds.
    assert_eq!(
        each_round(
            "emulate sh; PATH=/one; before=$PATH
             fn() { typeset -h +g -m \\*; unset -m \\*; }",
            "fn; [ \"$PATH\" = \"$before\" ]; print $?"
        ),
        "0"
    );
}

#[test]
fn histchars_under_both_names_come_back_after_a_function() {
    assert_eq!(
        each_round(
            "f() { local histchars='@#%' HISTCHARS='abc'; }",
            "histchars='!^#'; f; print -r -- $histchars $HISTCHARS"
        ),
        "!^# !^#"
    );
}

#[test]
fn a_write_through_a_reference_keeps_the_order() {
    assert_eq!(
        each_round(
            "typeset -n ref=HISTCHARS; f() { local HISTCHARS=abc histchars='@#%'; ref=xyz; }",
            "histchars='!^#'; f; print -r -- $histchars $HISTCHARS"
        ),
        "xyz xyz"
    );
}

#[test]
fn a_hidden_local_path_leaves_the_search_path_alone() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.evaluate(b"export PATH=one", "test", &fds).unwrap();
    sh.evaluate(b"f() { typeset -h path=x; unset path; }; f", "test", &fds)
        .unwrap();
    assert_eq!(sh.environment.get("PATH").unwrap(), "one");
}

/// `$name` in a spelling that no parameter has is the variable that programs get.
#[cfg(windows)]
mod names_that_differ_in_case {
    use super::each_round;

    #[test]
    fn locals_and_prefixes_give_the_variable_back() {
        for locals in [
            "f() { local ABC=2 Abc=3 abc=4; }",
            "f() { local -x ABC=2 Abc=3 abc=4; }",
            "g() { }; f() { ABC=2 Abc=3 abc=4 g; }",
        ] {
            assert_eq!(
                each_round(
                    &format!("export Abc=1; {locals}"),
                    "f; print $aBC $Abc ${(k)parameters[(I)[Aa]bc]}"
                ),
                "1 1 Abc",
                "{locals}"
            );
        }
    }

    #[test]
    fn an_exported_parameter_keeps_the_variable() {
        // The usual `local editor=vi; export EDITOR=$editor`.
        assert_eq!(
            each_round(
                "f() { local abc=2; export ABC=$abc; print -n $aBC ''; }",
                "f; print $aBC $ABC; unset ABC"
            ),
            "2 2 2"
        );
        assert_eq!(
            each_round(
                "export ABC=1; f() { local abc=2; print -n $aBC ''; unset abc; print -n $aBC ''; }",
                "f; print $aBC"
            ),
            "1 1 1"
        );
        assert_eq!(
            each_round(
                "f() { local abc=2; ABC=5; }",
                "export ABC=1; f; print $aBC $ABC"
            ),
            "5 5"
        );
        assert_eq!(
            each_round(
                "export PATH=/one; f() { typeset -h path; print -n ${#pATH} ''; }",
                "f; print $(( ${#pATH} == ${#PATH} ))"
            ),
            "4 1"
        );
        // PATH as the shell got it, which nothing has set yet.
        assert_eq!(
            each_round(
                "f() { typeset -h path; print -n $(( ${#pATH} > 0 ));
                       unset path; print $(( ${#pATH} > 0 )); }",
                "f"
            ),
            "11"
        );
    }

    #[test]
    fn a_call_with_private_parameters_leaves_nothing_behind() {
        assert_eq!(
            each_round(
                "zmodload zsh/param/private; g() { print -n \"[$aBC]\"; }
                 f() { private -x ABC=2 Abc=3 aBc=4; g; print -n \"[$aBC]\"; }
                 h() { private -x ABC=2; local Abc=3; g; print -n \"[$aBC]\"; }",
                "f; print -n \"[$aBC]\"; h; print \"[$aBC]\""
            ),
            "[][4][][][2][]"
        );
    }
}
