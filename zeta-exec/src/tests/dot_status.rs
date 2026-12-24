use crate::tests::eval_at;
use tempfile::tempdir;

#[test]
fn missing_source_returns_127_and_names_the_operand() {
    let dir = tempdir().unwrap();
    for (command, builtin, file) in [
        (".", ".", "./missing"),
        ("source", "source", "missing"),
        ("setopt posixbuiltins; command .", ".", "./missing"),
    ] {
        let (status, out, err) = eval_at(&format!("PATH=.; {command} {file}"), dir.path());
        assert_eq!(status.last, 127, "{command}");
        assert!(out.is_empty());
        assert_eq!(
            err,
            format!("zsh:{builtin}:1: No such file or directory: {file}\n")
        );
    }
}

#[test]
fn source_distinguishes_parse_failure_from_a_command_returning_one() {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join("broken"), "[[\n").unwrap();
    std::fs::write(dir.path().join("valid"), "false\n").unwrap();
    for builtin in [".", "source"] {
        let (status, out, err) = eval_at(
            &format!("{builtin} ./broken; print $?; {builtin} ./valid"),
            dir.path(),
        );
        assert_eq!(out, "126\n", "{builtin}");
        assert_eq!(status.last, 1);
        assert_eq!(err, "./broken:2: parse error near `\\n'\n");
    }
}

#[test]
fn closed_stderr_preserves_the_source_parse_status() {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join("broken"), "if true; then\n").unwrap();
    let (status, out, err) = eval_at(". ./broken 2>&-", dir.path());
    assert_eq!(status.last, 126);
    assert!(out.is_empty() && err.is_empty());
}
