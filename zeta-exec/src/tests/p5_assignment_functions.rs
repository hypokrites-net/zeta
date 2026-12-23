use crate::tests::tempfile;
use crate::{Descriptors, Interactive, platform, tests::eval_at};
use std::{
    io::{Read, Seek, Write},
    sync::Arc,
};
use tempfile::tempdir;

fn run_stdin(source: &str) -> (i32, String, String) {
    let dir = tempdir().unwrap();
    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut input = platform::file(&fds, 0).unwrap();
    input.write_all(source.as_bytes()).unwrap();
    input.rewind().unwrap();

    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    session.shell.options.remove_id(opt!("interactive"));
    session.read_script_input().unwrap();

    let read = |fd| {
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    };
    (session.shell.last, read(1), read(2))
}

#[test]
fn failed_prefix_assignment_resumes_at_the_next_stdin_event() {
    for command in ["set skipped", "print skipped"] {
        let (status, out, err) = run_stdin(&format!(
            "setopt continue_on_error\nset -- original\nreadonly fixed=value\n\
             scratch=temporary fixed=changed {command}; print skipped\n\
             print -r -- $? $1 $fixed \"${{scratch-unset}}\"\n"
        ));
        assert_eq!((status, out.as_str()), (0, "1 original value unset\n"));
        assert_eq!(err, "zsh: read-only variable: fixed\n");
    }
}

#[test]
fn failed_prefix_assignment_ends_stdin_by_default() {
    let (status, out, err) =
        run_stdin("readonly fixed=value\nfixed=changed set skipped\nprint skipped\n");
    assert_eq!((status, out.as_str()), (1, ""));
    assert_eq!(err, "zsh: read-only variable: fixed\n");

    let (status, out, err) = run_stdin(
        "setopt posix_builtins continue_on_error\nreadonly fixed=value\n\
         fixed=changed set skipped\nprint skipped\n",
    );
    assert_eq!((status, out.as_str()), (1, ""));
    assert_eq!(err, "zsh: read-only variable: fixed\n");

    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        "setopt continue_on_error\nreadonly fixed=value\nfixed=changed print skipped\nprint skipped",
        dir.path(),
    );
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert_eq!(err, "zsh:3: read-only variable: fixed\n");
}

#[test]
fn failed_dot_ends_a_posix_script_and_reports_the_source_operand() {
    let dir = tempdir().unwrap();
    for (option, command, expected) in [
        ("setopt posix_builtins", ".", (1, "")),
        ("unsetopt posix_builtins", ".", (0, "recovered\nafter\n")),
        (
            "setopt posix_builtins",
            "command .",
            (0, "recovered\nafter\n"),
        ),
    ] {
        let (status, out, err) = eval_at(
            &format!("{option}\n{command} ./missing/tree || print recovered\nprint after"),
            dir.path(),
        );
        assert_eq!((status.last, out.as_str()), expected);
        assert_eq!(err, "zsh:.:2: No such file or directory: ./missing/tree\n");
    }

    std::fs::write(dir.path().join("script"), "return 7\n").unwrap();
    let (status, out, err) = eval_at(
        "setopt posix_builtins\n. ./script\nprint -r -- $?",
        dir.path(),
    );
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "7\n", ""));
}

#[test]
fn functions_parameter_formats_the_body_and_definition_redirections() {
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        "zmodload zsh/parameter\nplain() { print plain; }\n\
         redirected() { read value; print -r -- $value >&2; } <input >output 2>&1\n\
         print -r -- \"$functions[plain]\" \"$functions[redirected]\"",
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert_eq!(err, "");
    assert_eq!(
        out,
        "\tprint plain {\n\tread value\n\tprint -r -- $value >&2\n} < input > output 2>&1\n"
    );
}

#[test]
fn functions_parameter_lists_here_documents_in_redirection_order() {
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        "zmodload zsh/parameter\n\
         f() {\n  read first <<-ONE <<-'TWO'\n\tfirst\n\tONE\n\t$value\n\tTWO\n}\n\
         print -r -- \"$functions[f]\"",
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert_eq!(err, "");
    assert_eq!(out, "\tread first <<ONE <<'TWO'\nfirst\nONE\n$value\nTWO\n");
}
