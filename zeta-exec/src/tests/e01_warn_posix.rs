use crate::tests::eval_at;

#[test]
fn warn_create_global_distinguishes_unset_local_and_global_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let (status, stdout, stderr) = eval_at(
        "setopt warncreateglobal
         check() {
           local label=initial
           unset label
           label=local_value
           item=first
           unset item
           item=second
         }
         check
         print -r -- ${label-unset} $item",
        dir.path(),
    );
    assert_eq!(
        (status.last, stdout.as_str(), stderr.as_str()),
        (
            0,
            "unset second\n",
            concat!(
                "check:4: scalar parameter item created globally in function check\n",
                "check:6: scalar parameter item created globally in function check\n",
            ),
        )
    );
}
