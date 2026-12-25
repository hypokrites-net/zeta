// Interactive stdin transcripts from the 5.9.999 fork (-fi +Z, prompts disabled).
// Each case gets a fresh history and working directory.
use crate::{Descriptors, InputResult, Interactive};
use std::{
    fs,
    io::{Read, Seek},
    sync::Arc,
};

fn check(
    script: &str,
    source: Option<&[u8]>,
    status: i32,
    stdout: &str,
    stderr: &str,
    file: Option<&[u8]>,
) {
    let dir = tempfile::tempdir().unwrap();
    if let Some(bytes) = source {
        fs::write(dir.path().join("in"), bytes).unwrap();
    }
    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
        .collect();
    let mut shell = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    shell.disable_editor();
    let mut pending = String::new();
    for line in script.lines() {
        pending.push_str(line);
        pending.push('\n');
        match shell.submit(pending.as_bytes(), false).unwrap() {
            InputResult::Continue => continue,
            InputResult::Complete => (),
            InputResult::Print(_) | InputResult::Recall(_) => (),
            InputResult::End | InputResult::Exit => break,
        }
        pending.clear();
    }
    assert!(pending.is_empty(), "{script}");
    let result = shell.close().unwrap();
    let read = |fd| {
        let mut stream = fds[&fd].as_deref().unwrap();
        stream.rewind().unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    };
    assert_eq!(
        (result, read(1).as_str(), read(2).as_str()),
        (status, stdout, stderr),
        "{script}"
    );
    let path = dir.path().join("out");
    if let Some(expected) = file {
        assert_eq!(fs::read(path).unwrap(), expected, "{script}");
    } else {
        assert!(!path.exists(), "{script}");
    }
}

/// The history keeps a line whose event failed, with what stood around it.
/// Answers of zsh 5.9.3 with the lines as standard input of `zsh -f -i +o zle`.
#[test]
fn lines_with_a_failed_event() {
    for (script, out, err) in [
        (
            "print a b\n(exit 3)\nprint !zz\nprint $?\nprint one !zz two\nfc -l",
            "a b\n3\n    1  print a b\n    2  (exit 3)\n    3  print $?\n    4  print one two\n",
            "zsh: event not found: zz\nzsh: event not found: zz\n",
        ),
        (
            "print a b\ntrue\nprint !zz\nprint $?",
            "a b\n1\n",
            "zsh: event not found: zz\n",
        ),
        (
            "print a b\n(exit 3)\nprint )\nprint $?\nprint )\nprint $?",
            "a b\n3\n1\n",
            "zsh: parse error near `)'\nzsh: parse error near `)'\n",
        ),
        (
            "print a b\nprint one !!:9 two\nprint one !!:9;two\nprint one !!:zq two\n^x^y^ two\nprint one !99 !! two\nfc -l",
            "a b\n    1  print a b\n    2  print one  two\n    3  print one ;two\n    4  print one q two\n    5  print one !! two\n",
            "zsh: no such word in event\nzsh: no such word in event\nzsh: illegal modifier: z\nzsh: substitution failed\nzsh: no such event: 99\n",
        ),
    ] {
        check(script, None, 0, out, err, None);
    }
    // Only words before the event make the line worth keeping.
    check(
        "print a b\n!zz c d\nprint !zz c d\n^x^y^ c d\nfc -l",
        None,
        0,
        "a b\n    1  print a b\n",
        "zsh: event not found: zz\nzsh: event not found: zz\nzsh: substitution failed\n",
        None,
    );
    check(
        "print a b\n!#\n!# z\nfc -l",
        None,
        0,
        "a b\n    1  print a b\n",
        "zsh: no such word in event\nzsh: no such word in event\n",
        None,
    );
    // A blank event has no words.
    check(
        "print -s ''\nprint x!!:*y",
        None,
        1,
        "",
        "zsh: no such word in event\n",
        None,
    );
}

#[test]
fn events_and_words() {
    let seed = ": AA ab ab dir/sub/name.tar.gz\nprint beta gamma";
    for (input, status, out, err) in [
        ("print -r -- !!", 0, "print beta gamma\n", ""),
        ("print -r -- !1", 0, ": AA ab ab dir/sub/name.tar.gz\n", ""),
        ("print -r -- !-2", 0, ": AA ab ab dir/sub/name.tar.gz\n", ""),
        ("print -r -- !:0", 0, "print\n", ""),
        ("print -r -- !^", 0, "beta\n", ""),
        ("print -r -- !$", 0, "gamma\n", ""),
        ("print -r -- !*", 0, "beta gamma\n", ""),
        ("print -r -- !:1*", 0, "beta gamma\n", ""),
        ("print -r -- !:0-", 0, "print beta\n", ""),
        ("print -r -- !:-1", 0, "print beta\n", ""),
        ("print -r -- !:0-$", 0, "print beta gamma\n", ""),
        ("print -r -- !:1-2", 0, "beta gamma\n", ""),
        ("print -r -- !:1-", 0, "beta\n", ""),
        ("print -r -- !:2-", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !:2*", 0, "gamma\n", ""),
        ("print -r -- !:4*", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !:4", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !:2-1", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !:-", 0, "print beta\n", ""),
        ("print -r -- !:$-", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !:1-$", 0, "beta gamma\n", ""),
        ("print -r -- !:1^", 0, "beta^\n", ""),
        ("print -r -- !:0*", 0, "print beta gamma\n", ""),
        ("print -r -- !{1:2}", 0, "ab\n", ""),
        (
            "print -r -- !{1}:2",
            0,
            ": AA ab ab dir/sub/name.tar.gz:2\n",
            "",
        ),
        ("print -r -- !{!:$}", 0, "gamma\n", ""),
        ("print -r -- !print", 0, "print beta gamma\n", ""),
        (
            "print -r -- !?sub?",
            0,
            ": AA ab ab dir/sub/name.tar.gz\n",
            "",
        ),
        ("print -r -- !?ub?:%", 0, "dir/sub/name.tar.gz\n", ""),
        ("print -r -- !?x?", 1, "", "zsh: no such event: x\n"),
        ("print -r -- !??", 0, "print beta gamma\n", ""),
        (
            "print -r -- !%",
            1,
            "",
            "zsh: % with no previous word matched\n",
        ),
        (
            "print -r -- !:%",
            1,
            "",
            "zsh: % with no previous word matched\n",
        ),
        (
            "print -r -- !!:%",
            1,
            "",
            "zsh: Ambiguous history reference\n",
        ),
        (
            "print -r -- !1:%",
            1,
            "",
            "zsh: Ambiguous history reference\n",
        ),
        ("print -r -- !-", 1, "", "zsh: event not found: -\n"),
        ("print -r -- !0", 1, "", "zsh: event not found: 0\n"),
        ("print -r -- !-0", 1, "", "zsh: event not found: -0\n"),
        ("print -r -- !99", 1, "", "zsh: no such event: 99\n"),
        ("print -r -- !-6", 1, "", "zsh: no such event: 0\n"),
        ("print -r -- !bad", 1, "", "zsh: event not found: bad\n"),
        ("print -r -- !{1", 1, "", "zsh: '}' expected\n"),
    ] {
        check(
            &format!("{seed}\n{input}"),
            None,
            status,
            &format!("beta gamma\n{out}"),
            err,
            None,
        );
    }
}

#[test]
fn modifiers() {
    let seed = ": AA ab ab dir/sub/name.tar.gz\nprint beta gamma";
    for (input, status, out, err) in [
        ("print -r -- !1:$:h:h", 0, "dir\n", ""),
        ("print -r -- !1:$:t:r:e", 0, "tar\n", ""),
        ("print -r -- !1:$:t2", 0, "sub/name.tar.gz\n", ""),
        ("print -r -- !1:$:t5", 1, "", "zsh: modifier failed: t\n"),
        ("print -r -- !1:$:h2", 0, "dir/sub\n", ""),
        ("print -r -- !1:$:h7", 0, "dir/sub/name.tar.gz\n", ""),
        ("print -r -- !1:1:t", 1, "", "zsh: modifier failed: t\n"),
        ("print -r -- !1:1:h", 1, "", "zsh: modifier failed: h\n"),
        ("print -r -- !1:1:r", 1, "", "zsh: modifier failed: r\n"),
        ("print -r -- !1:1:e", 1, "", "zsh: modifier failed: e\n"),
        ("print -r -- !1:1:l", 0, "aa\n", ""),
        ("print -r -- !1:1:u", 0, "AA\n", ""),
        ("print -r -- !1:1:c", 1, "", "zsh: modifier failed: c\n"),
        ("print -r -- !1:1:Q", 0, "AA\n", ""),
        ("print -r -- !1:1:q", 0, "AA\n", ""),
        ("print -r -- !1:1:x", 0, "AA\n", ""),
        ("print -r -- !1:1:a:t", 0, "AA\n", ""),
        ("print -r -- !1:1:A:t", 0, "AA\n", ""),
        ("print -r -- !1:1:P:t", 0, "AA\n", ""),
        ("print -r -- !1:1:Z", 1, "", "zsh: illegal modifier: Z\n"),
        (
            "print -r -- !!:gq",
            1,
            "",
            "zsh: 's' or '&' modifier expected after 'g'\n",
        ),
        ("print -r -- !!:s/b/B/", 0, "print Beta gamma\n", ""),
        ("print -r -- !!:s/a/A/:G", 0, "print betA gAmmA\n", ""),
        ("print -r -- !!:s/a/A/G", 0, "print betA gammaG\n", ""),
        ("print -r -- !!:gs/a/A/", 0, "print betA gAmmA\n", ""),
        ("print -r -- !!:s/z/Z/", 1, "", "zsh: substitution failed\n"),
        (
            "print -r -- !!:s//Z/",
            1,
            "",
            "zsh: no previous substitution\n",
        ),
        ("print -r -- !!:&", 1, "", "zsh: no previous substitution\n"),
        ("print -r -- !!:S/b*/B/", 0, "print B\n", ""),
        ("print -r -- !!:s/a/&x/", 0, "print betax gamma\n", ""),
        ("print -r -- !!:s/a/\\&/", 0, "print beta gamma\n", ""),
        ("print -r -- !!:s/a/A/:&", 0, "print betA gAmma\n", ""),
        ("print -r -- !!:s/a/A/:g&", 0, "print betA gAmmA\n", ""),
        ("print -r -- !!:s/a/A/:s//B/", 0, "print betA gBmma\n", ""),
        ("print -r -- !!:s/a/A/:q", 0, "print betA gamma\n", ""),
        ("print -r -- !!:s/a/A/:G:q", 0, "print betA gAmmA\n", ""),
        (
            "print -r -- !!:s/a/A/:G:G",
            1,
            "",
            "zsh: illegal modifier: G\n",
        ),
        ("^a^X^", 0, "betX gamma\n", ""),
        ("^a^X^:G", 0, "betX gXmmX\n", ""),
        ("^a^X^G", 0, "betX gammaG\n", ""),
        ("^a^X^:q", 0, "betX gamma\n", ""),
    ] {
        check(
            &format!("{seed}\n{input}"),
            None,
            status,
            &format!("beta gamma\n{out}"),
            err,
            None,
        );
    }
}

#[test]
fn substitution_and_quoting() {
    let seed = ": AA ab ab dir/sub/name.tar.gz\nprint beta gamma";
    for (input, status, out, err) in [
        ("^a^X^:G:q", 0, "betX gXmmX\n", ""),
        ("^z^v^", 1, "", "zsh: substitution failed\n"),
        (
            "print -r -- !?ab?:s//x/",
            0,
            ": AA x ab dir/sub/name.tar.gz\n",
            "",
        ),
        ("print -r -- !!:p", 0, "", ""),
        ("print -r -- !1:1-3:q", 0, "AA ab ab\n", ""),
        ("print -r -- !1:1-3:x", 0, "AA ab ab\n", ""),
        ("print -r -- !#0", 0, "print\n", ""),
        ("print -r -- prefix !#1", 0, "prefix -r\n", ""),
        (
            "print -r -- prefix !#",
            0,
            "prefix print -r -- prefix\n",
            "",
        ),
        ("print -r -- !1:1 !:$", 0, "AA dir/sub/name.tar.gz\n", ""),
        (
            "print -r -- !?sub? !%",
            0,
            ": AA ab ab dir/sub/name.tar.gz dir/sub/name.tar.gz\n",
            "",
        ),
        (
            "print -r -- !?sub? !:%",
            0,
            ": AA ab ab dir/sub/name.tar.gz dir/sub/name.tar.gz\n",
            "",
        ),
        (
            "print -r -- !?sub? !!:%",
            1,
            "",
            "zsh: ambiguous history reference\n",
        ),
        (
            "print -r -- !{1:$}xx !!",
            0,
            "dir/sub/name.tar.gzxx print beta gamma\n",
            "",
        ),
        ("print -r -- \"!!\"", 0, "print beta gamma\n", ""),
        ("print -r -- '!!'", 0, "!!\n", ""),
        ("print -r -- $'!!'", 0, "!!\n", ""),
        ("print -r -- \\! \\!\\!", 0, "! !!\n", ""),
        ("print -r -- \"\\!\\!\"", 0, "!!\n", ""),
        ("print -r -- !\"!!", 0, "!!\n", ""),
        ("print -r -- !", 0, "!\n", ""),
        ("print -r -- !=", 0, "!=\n", ""),
        ("print -r -- !!:", 1, "", "zsh: illegal modifier: \\n\n"),
        ("print -r -- !!:s", 1, "", "zsh: no previous substitution\n"),
        ("print -r -- !!:s/xx", 1, "", "zsh: substitution failed\n"),
        ("print -r -- !!:s/a/X", 0, "print betX gamma\n", ""),
        ("^a^Z", 0, "betZ gamma\n", ""),
        (
            "print -r -- !!:g",
            1,
            "",
            "zsh: 's' or '&' modifier expected after 'g'\n",
        ),
        ("print -r -- !?ab?%", 0, "ab\n", ""),
        ("print -r -- !?ab?:% !%", 0, "ab ab\n", ""),
        (
            "print -r -- !!:s/a/A/:&:G",
            1,
            "",
            "zsh: illegal modifier: G\n",
        ),
        (
            "print -r -- !!:s/a/A/:s/a/Z/:G",
            0,
            "print betA gZmmZ\n",
            "",
        ),
        (
            "print -r -- !!:s/a/A/\nprint !2:&",
            0,
            "print betA gamma\nprint betA gamma\n",
            "",
        ),
        (
            "print -r -- !!:s/a/A/\nprint !2:g&",
            0,
            "print betA gamma\nprint betA gAmmA\n",
            "",
        ),
        (
            "print -r -- !!:s/a/A/\n^^b^",
            0,
            "print betA gamma\nprint betA gbmma\n",
            "",
        ),
        (
            "print -r -- !!:p\nfc -ln -1",
            0,
            "print -r -- print beta gamma\n",
            "",
        ),
    ] {
        check(
            &format!("{seed}\n{input}"),
            None,
            status,
            &format!("beta gamma\n{out}"),
            err,
            None,
        );
    }
}

#[test]
fn no_arguments() {
    let seed = ":";
    for (input, status, out, err) in [
        ("print -r -- !!:*", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !!:1*", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !!:0*", 0, ":\n", ""),
        ("print -r -- !!:^", 1, "", "zsh: no such word in event\n"),
        ("print -r -- !!:-", 0, ":\n", ""),
        ("print -r -- !!:$", 0, ":\n", ""),
        ("print -r -- !!:0-", 0, ":\n", ""),
        ("print -r -- !!:1-", 1, "", "zsh: no such word in event\n"),
    ] {
        check(&format!("{seed}\n{input}"), None, status, out, err, None);
    }
}

#[test]
fn paths_and_quotes() {
    let seed = ": a.b .hidden a/ a/b/c d.e/f 'a b' \"c d\" e\\ f";
    for (input, status, out, err) in [
        ("print -r -- !!:2:r", 0, "\n", ""),
        ("print -r -- !!:2:e", 0, "hidden\n", ""),
        ("print -r -- !!:3:t", 1, "", "zsh: modifier failed: t\n"),
        ("print -r -- !!:3:h", 1, "", "zsh: modifier failed: h\n"),
        ("print -r -- !!:4:t3", 1, "", "zsh: modifier failed: t\n"),
        ("print -r -- !!:4:t4", 1, "", "zsh: modifier failed: t\n"),
        ("print -r -- !!:4:h3", 0, "a/b/c\n", ""),
        ("print -r -- !!:4:h4", 0, "a/b/c\n", ""),
        ("print -r -- !!:4:t0", 0, "c\n", ""),
        ("print -r -- !!:4:h0", 0, "a/b\n", ""),
        ("print -r -- !!:5:e", 1, "", "zsh: modifier failed: e\n"),
        ("print -r -- !!:6-8:q", 0, "'a b' \"c d\" e\\ f\n", ""),
        ("print -r -- !!:6-8:x", 0, "'a b' \"c d\" e\\ f\n", ""),
        ("print -r -- !!:6-8:Q", 0, "a b c d e f\n", ""),
        (
            "print -r -- !!:6-8:q:x",
            0,
            "''\\''a b'\\''' '\"c' 'd\"' 'e\\ f'\n",
            "",
        ),
        (
            "print -r -- !!:6-8:x:q",
            0,
            "''\\''a' 'b'\\''' '\"c' 'd\"' 'e\\' 'f'\n",
            "",
        ),
    ] {
        check(&format!("{seed}\n{input}"), None, status, out, err, None);
    }
}

#[test]
fn search_and_ranges() {
    let seed = ": aa bb";
    for (input, status, out, err) in [
        ("print -r -- !!:u", 0, ": AA BB\n", ""),
        ("print -r -- !!:l", 0, ": aa bb\n", ""),
        ("print -r -- !!:Q", 0, ": aa bb\n", ""),
        ("print -r -- !!:S/a/z/", 0, ": za bb\n", ""),
        (
            "print -r -- !!:g",
            1,
            "",
            "zsh: 's' or '&' modifier expected after 'g'\n",
        ),
        ("print -r -- !!:G", 1, "", "zsh: illegal modifier: G\n"),
        (
            "print -r -- !!:s//x/",
            1,
            "",
            "zsh: no previous substitution\n",
        ),
        ("print -r -- !!:s/a/Z/:G", 0, ": ZZ bb\n", ""),
        ("print -r -- !!:s/aa/\\&/", 0, ": aa bb\n", ""),
        ("print -r -- !?aa? !%", 0, ": aa bb aa\n", ""),
        ("print -r -- !?aa? !:%", 0, ": aa bb aa\n", ""),
        (
            "print -r -- !?aa? !1:%",
            1,
            "",
            "zsh: ambiguous history reference\n",
        ),
        ("print -r -- !?aa? !:1", 0, ": aa bb aa\n", ""),
        ("print -r -- !?aa? !?:?:%", 0, ": aa bb :\n", ""),
        ("print -r -- !!:s/b/c/:G", 0, ": aa cc\n", ""),
        ("print -r -- !-99", 1, "", "zsh: no such event: 0\n"),
        ("print -r -- !!:s/aa/z/:G:gs/b/c/", 0, ": z cc\n", ""),
        ("print -r -- !?:?:%", 0, ":\n", ""),
        ("print -r -- !?aa?%", 0, "aa\n", ""),
        ("print -r -- !?aa?:%", 0, "aa\n", ""),
        ("print -r -- !??:%", 0, ":\n", ""),
        (
            "print -r -- !1:0-%",
            1,
            "",
            "zsh: Ambiguous history reference\n",
        ),
        ("print -r -- !?bb?:1-%", 0, "aa bb\n", ""),
        ("print -r -- !#:$", 0, "--\n", ""),
        ("print -r -- !#*", 0, "-r --\n", ""),
        ("print -r -- !#1", 0, "-r\n", ""),
        ("print -r -- !#2", 0, "--\n", ""),
        ("print -r -- !#0", 0, "print\n", ""),
        ("print -r -- !!:1-2:q", 0, "aa bb\n", ""),
        ("print -r -- !!:1-2:x", 0, "aa bb\n", ""),
        (
            "print -r -- !!:s/a/X/:h",
            1,
            "",
            "zsh: modifier failed: h\n",
        ),
        ("print -r -- !!:s/a/X/:G:p", 0, "", ""),
        ("print -r -- !!:s/a/X/:p", 0, "", ""),
        ("print -r -- !!:s/a/X/:g&", 0, ": XX bb\n", ""),
    ] {
        check(&format!("{seed}\n{input}"), None, status, out, err, None);
    }
}

#[test]
fn extended_file_records() {
    let export = "fc -p in 20 10; setopt extendedhistory; fc -W out";
    check(export, Some(b": 100:7;echo abc\\\n"), 0, "", "", None);
    for record in [
        &b": 100:7;echo one\\\ntwo\n"[..],
        b": 100:7;echo A\x83\xa3\\\nB\x83 B\n",
        b": 100:99;echo long\n",
        b": 100:0;echo A\x83\xa3B\n",
        b": 101:0;echo A\x83 B\n",
        b": 101:0;echo A\x83\x80B\n",
        b": 100:7;echo a\\  \n",
        b": 102:8;one\n: 103:1;two\n: 104:1;three\n",
        b": 100:7;echo abc\r\n",
        b": 100:7;\n",
        b": 100:7;echo one\n: 100:7;echo one\n",
    ] {
        check(export, Some(record), 0, "", "", Some(record));
    }
    for (input, output) in [
        (
            &b": 100:104;echo ancient\n"[..],
            &b": 100:4;echo ancient\n"[..],
        ),
        (b": 100:100;echo same\n", b": 100:0;echo same\n"),
        (b": 100:7;echo abc", b": 100:7;echo abc\n"),
        (b": 101:0;echo A\xa2B\n", b": 101:0;echo A\x83\x82B\n"),
    ] {
        check(export, Some(input), 0, "", "", Some(output));
    }
}

#[test]
fn current_and_missing_events() {
    for script in ["!!", "!^", "^a^B^", "print !-1"] {
        check(script, None, 1, "", "zsh: no such event: 0\n", None);
    }
    check("print !1", None, 0, "print\n", "", None);
    check(
        "print !1:1",
        None,
        1,
        "",
        "zsh: no such word in event\n",
        None,
    );
    check(": a\nprint !2", None, 0, "print\n", "", None);
}

#[test]
fn patterns_and_chained_modifiers() {
    for (expr, out) in [
        ("!!:gS/?/x/", "xxxxxxxxx"),
        ("!!:S/#p/X/", "Xrint abc"),
        ("!!:S/%c/X/", "print abX"),
    ] {
        check(
            &format!("print abc\nprint {expr}"),
            None,
            0,
            &format!("abc\n{out}\n"),
            "",
            None,
        );
    }
    for expr in ["!!:S/z*/Y/", "!!:S/b*/X/:&"] {
        check(
            &format!("print abc\nprint {expr}"),
            None,
            1,
            "abc\n",
            "zsh: substitution failed\n",
            None,
        );
    }
    check(
        "print a\nprint !!:s/a/b/:G:u",
        None,
        0,
        "a\nPRINT B\n",
        "",
        None,
    );
    check(
        "print a\nprint !!:s/a/b/:G:s/b/c/",
        None,
        0,
        "a\nprint c\n",
        "",
        None,
    );
}

#[test]
fn history_options() {
    check("setopt nobanghist\nprint !!", None, 0, "!!\n", "", None);
    check(
        "setopt interactivecomments\nprint ok # !bad",
        None,
        0,
        "ok\n",
        "",
        None,
    );
    check(
        "setopt histverify\n: hello\nprint !!",
        None,
        0,
        "",
        "",
        None,
    );
    for (option, commands, out, written) in [
        ("hist_ignore_dups", ": a\n: a", "", "\\: a\n"),
        (
            "hist_ignore_all_dups",
            ": a\n: b\n: a",
            "",
            "\\: b\n\\: a\n",
        ),
        ("hist_ignore_space", " : a\n: b", "", "\\: b\n"),
        ("hist_reduce_blanks", ":   a    b", "", "\\: a b\n"),
        ("hist_no_store", ": a\nfc -ln", ": a\n", "\\: a\n"),
        ("hist_no_functions", "f() { :; }\n: b", "", "\\: b\n"),
        ("hist_save_no_dups", ": a\n: b\n: a", "", "\\: b\n\\: a\n"),
        (
            "hist_expire_dups_first",
            ": a\n: b\n: a\n: c",
            "",
            "\\: a\n\\: b\n\\: a\n\\: c\n",
        ),
        ("inc_append_history", ": a\n: b", "", "\\: a\n\\: b\n"),
        ("share_history", ": a\n: b", "", "\\: a\n\\: b\n"),
    ] {
        let script = format!(
            "fc -p; HISTFILE=out SAVEHIST=8 HISTSIZE=10; setopt histignorespace {option}\n{commands}\n fc -P"
        );
        check(&script, None, 0, out, "", Some(written.as_bytes()));
    }
}

#[test]
fn savehist_on_rewrite() {
    for option in [
        "appendhistory",
        "noappendhistory",
        "incappendhistory",
        "sharehistory",
    ] {
        let script = format!(
            "fc -p; HISTFILE=out SAVEHIST=2 HISTSIZE=10; setopt histignorespace {option}\n: a\n: b\n: c\n: d\n fc -P"
        );
        let expected = if option == "noappendhistory" {
            "\\: a\n\\: b\n\\: c\n\\: d\n"
        } else {
            "\\: c\n\\: d\n"
        };
        check(&script, None, 0, "", "", Some(expected.as_bytes()));
    }
    check(
        "fc -p; HISTFILE=out SAVEHIST=2 HISTSIZE=10; setopt incappendhistorytime\n: a\n: b\n: c\n: d",
        None,
        0,
        "",
        "",
        Some(b"\\: c\n\\: d\n"),
    );
}

#[test]
fn previous_search_on_later_lines() {
    check(
        "print abc\nprint !?bc?:%\n^^z^",
        None,
        0,
        "abc\nabc\naz\n",
        "",
        None,
    );
    check(
        "print abc\nprint !!:s/a/z/\nprint !?bc?:%\nprint !1:&",
        None,
        0,
        "abc\nprint zbc\nzbc\nprint az\n",
        "",
        None,
    );
    check(
        "print ab cd\nprint !!:s/b/B/\nprint !?cd?:&",
        None,
        0,
        "ab cd\nprint aB cd\nprint print aB B\n",
        "",
        None,
    );
    check(
        "print abc\nprint !!:S/b*/B/\nprint !1:&",
        None,
        0,
        "abc\nprint aB\nprint aB\n",
        "",
        None,
    );
    check(
        "print abc\nprint !?bc?:%\nprint !1:s//x/\nprint !%",
        None,
        0,
        "abc\nabc\nprint ax\nabc\n",
        "",
        None,
    );
    check("print abc\nprint !!:01", None, 0, "abc\nprint1\n", "", None);
    for (next, status, tail, err) in [
        ("!%", 0, "abc\n", ""),
        ("!:%", 0, "abc\n", ""),
        ("!!:%", 1, "", "zsh: ambiguous history reference\n"),
        ("!1:s//x/", 0, "print ax\n", ""),
    ] {
        check(
            &format!("print abc\nprint !?bc?:%\nprint {next}"),
            None,
            status,
            &format!("abc\nabc\n{tail}"),
            err,
            None,
        );
    }
}

#[test]
fn file_word_boundaries() {
    for (record, expr, out) in [
        ("echo 'a b' end\n", "!!:2:q", "b'\n"),
        ("echo 'a b' end\n", "!?b?:%:q", "b'\n"),
        ("echo 'a b' end\n", "!!:3", "end\n"),
        ("echo a\\ b c\n", "!?b?:%", "b\n"),
        ("echo a\\ b c\n", "!!:3", "c\n"),
        ("echo foo\\\nbar end\n", "!!:2:q", "bar\n"),
        ("echo foo\tbar end\n", "!!:2:q", "bar\n"),
        ("echo foo;bar end\n", "!!:2:q", "end\n"),
        ("echo foo|bar end\n", "!!:2:q", "end\n"),
    ] {
        check(
            &format!("fc -p in 20 10\nprint -r -- {expr}"),
            Some(record.as_bytes()),
            0,
            out,
            "",
            None,
        );
    }
}

#[test]
fn file_export_and_fast_append() {
    for bytes in [&b"\n"[..], b"before\n\nafter\n", b"\\: literal\n"] {
        check(
            "fc -p in 20 10; fc -W out",
            Some(bytes),
            0,
            "",
            "",
            Some(bytes),
        );
    }
    check(
        "fc -p in 20 10; setopt sharehistory; fc -W out",
        Some(b": 100:7;echo abc\n"),
        0,
        "",
        "",
        Some(b"echo abc\n"),
    );
    check(
        "fc -p; HISTFILE=out SAVEHIST=8 HISTSIZE=10; setopt histignorespace share_history\n: a\n read -r row <out; [[ $row == ': '*':0;: a' ]] && print stamped\n fc -P",
        None,
        0,
        "stamped\n",
        "",
        Some(b"\\: a\n"),
    );
    check(
        "fc -p; HISTFILE=out SAVEHIST=8 HISTSIZE=3; setopt histignorespace hist_expire_dups_first\n: a\n: b\n: b\n: c\n fc -P",
        None,
        0,
        "",
        "",
        Some(b"\\: b\n\\: c\n"),
    );
}

#[test]
fn expansion_in_command_substitutions() {
    // Check what would be sent to the parser without executing a child.
    let mut h = super::History::default();
    h.record(b"print beta", 0);
    for (input, expected) in [
        ("print `print !!`", "print `print print beta`"),
        ("print $(print !!)", "print $(print print beta)"),
        ("print \"$(print !!)\"", "print \"$(print print beta)\""),
    ] {
        assert_eq!(
            h.expand(input.as_bytes(), false, std::path::Path::new("."))
                .unwrap()
                .line,
            expected.as_bytes()
        );
    }
}
