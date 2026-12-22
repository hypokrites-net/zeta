use crate::tests::eval_at;

#[test]
fn function_restores_loop_and_nested_warning_options_independently() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "unsetopt localoptions localloops warnnestedvar; f() { setopt localloops warnnestedvar; }; f; print $options[localloops] $options[warnnestedvar]; setopt localloops warnnestedvar; g() { unsetopt localloops warnnestedvar; }; g; print $options[localloops] $options[warnnestedvar]",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "off off\non on\n");
}

#[test]
fn local_options_restore_after_return_and_can_be_disabled_in_a_nested_call() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "unsetopt ksharrays localoptions; f() { setopt localoptions ksharrays; g; }; g() { unsetopt localoptions; }; f; print $options[ksharrays] $options[localoptions]",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "off off\n");
}

#[test]
fn local_options_restores_local_traps_and_patterns_flags() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "unsetopt localoptions localtraps localpatterns; f() { setopt localoptions localtraps localpatterns; }; f; print $options[localoptions] $options[localtraps] $options[localpatterns]",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "off off off\n");
}
