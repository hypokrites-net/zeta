use crate::tests::eval_at;

#[test]
fn ksh_arrays_selects_only_from_named_arrays_before_outer_flags() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        r#"items=(red blue green)
        display() {
            setopt localoptions ksharrays
            print -r -- ${(j:,:)items} ${(j:,:)${items[@]}}
            print -r -- ${(M)${(@f)"$(print -l red blue green)"}:#(blue|green)}
            print -r -- ${(j:,:)$(print red blue green)}
        }
        display
        print -r -- $items"#,
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(
        out,
        "red red,blue,green\nblue green\nred,blue,green\nred blue green\n"
    );
    assert_eq!(err, "");
}

#[test]
fn local_loops_warns_at_the_anonymous_call_and_keeps_the_caller_loop() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "caller() {
            setopt localloops
            for i in a b; do
                () {
                    unsetopt localloops
                    break
                }
                print $i
            done
        }
        caller",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "a\nb\n");
    assert_eq!(
        err,
        "caller:3: `break' active at end of function scope\n".repeat(2)
    );
}

#[test]
fn local_loops_warns_for_both_pending_continue_and_break() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "setopt localloops
        skip() { continue }
        repeat 1; do
            skip
            print after
        done",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "after\n");
    assert_eq!(
        err,
        "zsh:4: `continue' active at end of function scope\nzsh:4: `break' active at end of function scope\n"
    );
}

#[test]
fn enabling_local_loops_in_the_callee_still_allows_a_break_in_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "unsetopt localloops
        stop() { setopt localloops; break }
        repeat 2; do print before; stop; print after; done",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "before\n");
    assert_eq!(err, "");
}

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
