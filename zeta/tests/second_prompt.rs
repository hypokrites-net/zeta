// SPDX-License-Identifier: BSD-3-Clause
//! Unfinished lines on the standard input of an interactive shell without a
//! terminal. Every expected answer was printed by zsh 5.9.3.
use std::{
    fs,
    process::{Command, Stdio},
};
mod common;

/// The status, the output and the messages with the prompts among them.
fn session(rc: &str, input: &str) -> (i32, String, String) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::write(
        path.join(".zshrc"),
        format!("PS1='1:' PS2='<%_>'\nunsetopt promptsp\n{rc}\n"),
    )
    .unwrap();
    fs::write(path.join("input"), input).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
    common::isolate(&mut command, path);
    let result = command
        .current_dir(path)
        .env("TERM", "dumb")
        .args(["-di", "+m"])
        .stdin(fs::File::open(path.join("input")).unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    (
        result.status.code().unwrap_or(-1),
        text(&result.stdout),
        text(&result.stderr),
    )
}

#[test]
fn prompts_are_on_the_standard_error() {
    for (rc, input, status, out, err) in [
        (
            "",
            "if true\nthen print a\nfi\nprint b\n",
            0,
            "a\nb\n",
            "1:<if><then>1:1:",
        ),
        (
            "",
            "a=(1\n2)\nprint $a\nif )\nprint $?\n",
            0,
            "1 2\n1\n",
            "1:<array>1:1:zsh: parse error near `)'\n1:1:",
        ),
        // The input ends before the command does.
        ("", "print a &&\n", 0, "a\n", "1:<cmdand>1:"),
        ("", "print a\n\\\n", 0, "a\n", "1:1:<>"),
        (
            "",
            "print a\nif true; then\n",
            1,
            "a\n",
            "1:1:<then>zsh: parse error near `\\n'\n1:",
        ),
        // Functions of the user run before the first prompt alone.
        (
            "precmd() { print pre }",
            "if true\nthen print a; fi\n",
            0,
            "pre\na\npre\n",
            "1:<if>1:",
        ),
        ("", "read x\nword\nprint $x\n", 0, "word\n", "1:1:1:"),
        // The suites of zsh want the mark of PROMPT_SP on a terminal only.
        (
            "setopt promptsp",
            "print -n a |\ncat\n",
            0,
            "a",
            "1:<pipe>1:",
        ),
    ] {
        let expected = (status, out.to_owned(), err.to_owned());
        assert_eq!(session(rc, input), expected, "{input}");
    }
}

#[test]
fn ignore_eof_counts_behind_a_backslash_too() {
    let refused = "zsh: use 'exit' to exit.\n1:".repeat(9);
    assert_eq!(
        session("setopt ignoreeof", "print a\n\\\n"),
        (0, "a\n".to_owned(), format!("1:1:<>{refused}"))
    );
}
