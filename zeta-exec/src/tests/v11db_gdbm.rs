use crate::tests::eval_at;

#[test]
fn database_builtins_follow_named_reference_to_hidden_local() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "typeset -A base; f() { local -A base; typeset -n rbase=base; ztie -d db/gdbm -f store rbase; rbase[key]=value; zgdbmpath rbase; print $REPLY; zuntie rbase; print ${+base}; }; f",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert!(out.trim_end().ends_with("store\n0"), "{out}");
    assert!(err.is_empty(), "{err}");
}
