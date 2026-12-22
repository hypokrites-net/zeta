use crate::tests::eval_at;

#[test]
fn relative_tmpprefix_file_is_visible_in_function_and_removed_on_exit() {
    let dir = tempfile::tempdir().unwrap();
    let spool = dir.path().join("spool");
    std::fs::create_dir(&spool).unwrap();

    let (status, out, err) = eval_at(
        r#"TMPPREFIX=spool/exit
() {
    files=(spool/exit*(N))
    (( ${#files} == 1 )) || exit 10
    [[ -f $1 ]] || exit 11
    IFS= read -r line < "$1" || exit 12
    print -r -- "$line"
    exit 7
} =(print -r -- payload)
print unreachable"#,
        dir.path(),
    );

    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (7, "payload\n", "")
    );
    assert!(std::fs::read_dir(spool).unwrap().next().is_none());
}
