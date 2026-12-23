use super::*;
use crate::tests::tempfile;
use std::io::{Read, Seek};
use tempfile::tempdir;

fn check_stdin(source: &str, status: i32, stdout: &str, stderr: &str) {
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
    assert_eq!(session.close().unwrap(), status);
    for (fd, expected) in [(1, stdout), (2, stderr)] {
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, expected, "fd {fd}");
    }
}

#[test]
fn first_line_error_allows_the_next_command() {
    check_stdin(
        ")\nprint after:$?\n",
        0,
        "after:1\n",
        "zsh: parse error near `)'\n",
    );
}

#[test]
fn middle_line_error_discards_the_whole_line() {
    check_stdin(
        "print before\nprint same; )\nprint after:$?\n",
        0,
        "before\nafter:1\n",
        "zsh: parse error near `)'\n",
    );
}

#[test]
fn last_line_error_turns_success_into_failure() {
    check_stdin(
        "print before\nprint same; )",
        1,
        "before\n",
        "zsh: parse error near `)'\n",
    );
}

#[test]
fn error_keeps_nonzero_status_across_blank_lines_and_comments() {
    check_stdin(
        "() { return 5 }\n)\n\n# skip\nprint after:$?:$LINENO\n",
        0,
        "after:5:5\n",
        "zsh: parse error near `)'\n",
    );
}

#[test]
fn compound_error_discards_the_buffered_body() {
    check_stdin(
        "print before\nif true; then\nprint inner\nelse else\nprint after:$?\n",
        0,
        "before\nafter:1\n",
        "zsh: parse error near `else'\n",
    );
}

#[test]
fn open_quote_at_eof_keeps_completed_lines() {
    check_stdin(
        "print before\nprint 'open\n",
        1,
        "before\n",
        "zsh: unmatched '\n",
    );
}
