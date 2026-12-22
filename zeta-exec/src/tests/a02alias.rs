use crate::tests::eval;

#[test]
fn invalid_alias_options_report_their_sign_and_continue() {
    let (_, out, err) = eval("alias +x; alias -z; print done");
    assert_eq!(out, "done\n");
    assert!(err.contains("alias:1: bad option: +x"), "{err}");
    assert!(err.contains("alias:1: bad option: -z"), "{err}");
}

#[test]
fn plus_alias_options_print_names() {
    for (option, expected) in [
        ("+g", "global\n"),
        ("+r", "regular\n"),
        ("+s", "suffix\n"),
        ("+m '[gr]*'", "global\nregular\n"),
        ("+", "global\nregular\n"),
        ("+rL regular", "alias regular=print\n"),
    ] {
        let (status, out, err) = eval(&format!(
            "unalias -a; alias regular=print; alias -g global=print; \
             alias -s suffix=print; alias {option}"
        ));
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, expected, ""),
            "{option}"
        );
    }
}

#[test]
fn invalid_alias_names_warn_when_printed_as_definitions() {
    let (status, out, err) = eval("eval 'aliases[x=y]=z\nalias good=print; alias -L'");
    assert_eq!(status.last, 0);
    assert!(out.contains("alias good=print\n"), "{out}");
    assert!(!out.contains("x=y"), "{out}");
    assert_eq!(
        err,
        "(eval):2: invalid alias 'x=y' encountered while printing aliases\n"
    );
}

#[test]
fn a_function_name_from_an_alias_requires_alias_func_def() {
    for alias in ["first", "second"] {
        let (status, out, err) = eval(&format!(
            "alias first=f second=first; eval '{alias}() {{ print body; }}; print after'"
        ));
        assert_eq!(status.last, 1);
        assert_eq!(out, "");
        assert_eq!(
            err,
            format!("(eval):1: defining function based on alias `{alias}'\n")
        );
    }
}

#[test]
fn alias_func_def_allows_an_expanded_name_and_complete_aliases_need_no_option() {
    let (status, out, err) = eval(
        "alias short=f 'complete=g() { print complete; }'; eval complete; g; \
         setopt aliasfuncdef; eval 'short() { print short; }'; f",
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "complete\nshort\n", "")
    );
}
