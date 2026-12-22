use crate::tests::eval;

#[test]
fn invalid_alias_options_report_their_sign_and_continue() {
    let (_, out, err) = eval("alias +x; alias -z; print done");
    assert_eq!(out, "done\n");
    assert!(err.contains("alias:1: bad option: +x"), "{err}");
    assert!(err.contains("alias:1: bad option: -z"), "{err}");
}
