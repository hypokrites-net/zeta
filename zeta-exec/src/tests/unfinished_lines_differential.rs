//! What a session asks for more after, and the words of `%_` that it asks
//! with. Every expected answer was printed by zsh 5.9.3, started with
//! `-fi +m` and the lines on its standard input.
use crate::{InputResult, Interactive};
use std::{
    io::{Read, Seek},
    sync::Arc,
};

fn session(dir: &std::path::Path) -> Interactive {
    let fds = (0..3)
        .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
        .collect();
    let mut session = Interactive::with_io(dir.into(), fds, false).unwrap();
    session.disable_editor();
    // The commands of the cases are not there on any system.
    type_line(&mut session, "path=() PS1='ok' PS2='<%_>'");
    session
}

/// Type one row after another, and return the prompt behind each.
fn type_line(session: &mut Interactive, text: &str) -> Vec<String> {
    let mut line = Vec::new();
    let mut prompts = Vec::new();
    for row in text.split_inclusive('\n') {
        line.extend_from_slice(row.as_bytes());
        let more = matches!(session.submit(&line, false).unwrap(), InputResult::Continue);
        prompts.push(session.shell.prompts(more, 80, &session.fds).0);
        if !more {
            line.clear();
        }
    }
    prompts
}

fn output(session: &Interactive, fd: i32) -> String {
    let mut file = crate::platform::file(&session.fds, fd).unwrap();
    file.rewind().unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
}

/// `\n`, `\t` and `\\` stand for a character. Another backslash is one.
fn typed(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let escaped = [('n', '\n'), ('t', '\t'), ('\\', '\\')]
            .into_iter()
            .find(|(name, _)| c == '\\' && chars.peek() == Some(name));
        out.push(escaped.map_or(c, |(_, meant)| {
            chars.next();
            meant
        }));
    }
    out
}

/// Each case is the typed rows, the prompt behind each of them (`ok` for the
/// first prompt) and what is set before.
#[test]
fn every_row_is_answered_with_the_prompt_of_zsh() {
    let data = include_str!("unfinished_lines_5_9_3.txt").replace('\r', "");
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = Vec::new();
    let mut count = 0;
    for case in data.lines() {
        let mut parts = case.split('\t');
        let (rows, expected) = (parts.next().unwrap(), parts.next().unwrap());
        let mut session = session(dir.path());
        if let Some(setup) = parts.next() {
            type_line(&mut session, setup);
        }
        let shown = type_line(&mut session, &typed(rows)).join(" ");
        if shown != expected {
            wrong.push(format!("{case}\n    zeta: {shown}"));
        }
        count += 1;
    }
    assert!(count > 800, "{count}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn counts_choose_among_the_open_constructs() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = session(dir.path());
    let rows = "if a; then\nwhile b\ndo (\necho \"$(\n";
    for (format, expected) in [
        (
            "%_|%1_|%2_|%-1_|%-2_|%0_|%-_|%9_",
            [
                "then|then|then|then|then|then|then|then",
                "then while|while|then while|then|then while|then while|then|then while",
                "then while subsh|subsh|while subsh|then|then while|then while subsh|then|\
                 then while subsh",
                "then while subsh dquote cmdsubst|cmdsubst|dquote cmdsubst|then|then while|\
                 then while subsh dquote cmdsubst|then|then while subsh dquote cmdsubst",
            ],
        ),
        (
            "%^|%1^|%2^|%-1^|%-2^|%0^|%-^|%9^",
            [
                "then|then|then|then|then|then|then|then",
                "while then|while|while then|then|while then|while then|then|while then",
                "subsh while then|subsh|subsh while|then|while then|subsh while then|then|\
                 subsh while then",
                "cmdsubst dquote subsh while then|cmdsubst|cmdsubst dquote|then|while then|\
                 cmdsubst dquote subsh while then|then|cmdsubst dquote subsh while then",
            ],
        ),
        (
            "%(1_.y.n)%(2_.y.n)%(3_.y.n)%(4_.y.n)",
            ["ynnn", "yynn", "yyyn", "yyyy"],
        ),
    ] {
        type_line(&mut session, &format!("PS2='{format}' RPS2='{format}'"));
        assert_eq!(type_line(&mut session, rows), expected);
        assert_eq!(session.shell.prompts(true, 80, &session.fds).1, expected[3]);
        // ^C at that prompt, or a widget that puts the rows aside, and nothing
        // is open any more.
        for left in [rows, ""] {
            type_line(&mut session, rows);
            session.abandon(left.as_bytes(), |_| Ok(())).unwrap();
            let after = session.shell.prompts(true, 80, &session.fds).0;
            assert!(["|||||||", "nnnn"].contains(&after.as_str()), "{after}");
        }
    }
}

/// While commands run, `%_` names the constructs around them.
#[test]
fn running_commands_know_the_constructs_around_them() {
    let dir = tempfile::tempdir().unwrap();
    for (line, expected) in [
        ("for x in 1; do S; done", "for\n"),
        ("for ((i=0; i<1; i++)); do S; done", "for\n"),
        ("foreach x (a); S; end", "for\n"),
        ("while S; false; do :; done", "while\n"),
        ("until S; do :; done", "until\n"),
        ("repeat 1 S", "repeat\n"),
        ("case a in a) S;; esac", "case\n"),
        ("{ S } always { S }", "cursh\nalways\n"),
        ("if S; then S; fi", "if\nthen\n"),
        ("if false; then :; elif S; then S; fi", "elif\nelif-then\n"),
        ("if false; then :; else S; fi", "else\n"),
        ("false || S", "cmdor\n"),
        ("false && : || S", "cmdand\n"),
        ("false || false || true && S", "cmdor cmdor cmdand\n"),
        ("true && S; S", "cmdand\n\n"),
        ("true && { S } || false", "cmdand cursh\n"),
        ("{ S } && S", "cursh\ncmdand\n"),
        ("for x in 1; do S; done && S", "for\ncmdand\n"),
        ("if true; then : | S; fi", "then pipe\n"),
        ("if true; then : | : | S; fi", "then pipe pipe\n"),
        ("if true; then print -r -- $(S); fi", "then cmdsubst\n"),
        ("if true; then eval 'S'; fi", "then\n"),
        ("if true; then (S); fi", "then\n"),
        ("[[ ${(%):-%_} = cond ]]; print $?", "0\n"),
        ("(( x = ${#${(%):-%_}} )); print $x", "4\n"),
        ("for x in 1 2; do continue; done; S", "\n"),
        ("f() { for x in 1 2; do return 3; done }; f || S", "cmdor\n"),
        ("for x in 1; do for y in 2; do break 2; done; done; S", "\n"),
        // A function, a file and a trap start anew.
        ("f() { S }; for x in a; do f; S; done", "\nfor\n"),
        ("if true; then () { if true; then S; fi }; fi", "then\n"),
        ("print -r S >s; if true; then . ./s; S; fi", "\nthen\n"),
        (
            "if true; then () { trap 'S' EXIT; if true; then S; fi }; S; fi",
            "then\n\nthen\n",
        ),
        ("select x in a; do S; break; done <<<1", "select\n"),
    ] {
        let mut session = session(dir.path());
        type_line(&mut session, &line.replace('S', "print -P %_"));
        assert_eq!(output(&session, 1), expected, "{line}");
    }
}

#[test]
fn the_menu_asks_and_the_trace_marks_with_the_open_constructs() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = session(dir.path());
    type_line(
        &mut session,
        "PS3='<%_>' PS4='<%_>'; select x in a; do break; done <<<1",
    );
    assert_eq!(output(&session, 2), "1) a  \n<select>");
    type_line(
        &mut session,
        "set -x; if true; then for ((i=0; i<1; i++)); do : $i; done; fi",
    );
    type_line(&mut session, "true && (( 1 )) && [[ a = a ]]; set +x");
    assert_eq!(
        output(&session, 2).split_once("<select>").unwrap().1,
        "<if>true\n<then>i=0\n<then for>i<1\n<then for>: 0\n<then for>i++\n<then for>i<1\n\
         <>true\n<cmdand>((  1  ))\n<cmdand cmdand>[[ a = a ]]\n<>set +x\n"
    );
}

#[test]
fn an_expanded_line_is_verified_when_it_is_whole() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = session(dir.path());
    type_line(&mut session, "setopt histverify\nprint one\n");
    let rows = "if true\nthen !!\n; fi\n";
    let mut line = Vec::new();
    for row in ["if true\n", "then !!\n"] {
        line.extend_from_slice(row.as_bytes());
        let result = session.submit(&line, false).unwrap();
        assert!(matches!(result, InputResult::Continue), "{row}");
    }
    let InputResult::Recall(shown) = session.submit(rows.as_bytes(), false).unwrap() else {
        panic!("not shown again");
    };
    assert_eq!(shown, b"if true\nthen print one\n; fi");
    assert_eq!(output(&session, 1), "one\n");
}

/// The messages of what cannot go on, each with the status behind it.
#[test]
fn a_wrong_row_ends_the_line_with_the_messages_of_zsh() {
    let dir = tempfile::tempdir().unwrap();
    for (rows, messages) in [
        ("if a; then b\ndone\nx\n", "zsh: parse error near `x'\n"),
        ("a &&\n)\n", "zsh: parse error near `)'\n"),
        ("true && &\n", "zsh: parse error near `&'\n"),
        ("[[ ]]\n]]\n", "zsh: parse error near `]]'\n"),
        ("[[ ]]\n; a\n", "zsh: parse error near `;'\n"),
        ("while\n)\n", "zsh: parse error near `)'\n"),
        ("a >\n", "zsh: parse error near `\\n'\n"),
        // The token behind a construct is read where a command can begin.
        ("a=1 (\n", "zsh: parse error near `('\n"),
        ("(( 1 )) (\n", "zsh: parse error near `('\n"),
        ("{ : } b=(\n", "zsh: parse error near `b'\n"),
        ("[[ a = b c\n]]\n", "zsh: condition expected: a\n"),
        ("[[ x}\n", "zsh: parse error near `}'\n"),
        ("( :\nnocorrect\n", "zsh: parse error near `\\n'\n"),
        ("function f }\n", "zsh: parse error near `}'\n"),
        (
            "print $(\nif)\n",
            "zsh: parse error near `if'\nzsh: parse error in command substitution\n",
        ),
        (
            "for x ($(fi)) a\n",
            "zsh: parse error near `fi'\nzsh: parse error near `$(fi)) a'\n",
        ),
        (
            "print a$(b\nfi)\n",
            "zsh: parse error near `fi'\nzsh: parse error near `a$(b'\n",
        ),
        (
            "print ${a:-$(fi)}\n",
            "zsh: parse error near `fi'\nzsh: closing brace expected\n",
        ),
        (
            "alias f='f -x'\nf() {\n",
            "zsh: defining function based on alias `f'\nzsh: parse error near `()'\n",
        ),
    ] {
        let mut session = session(dir.path());
        type_line(&mut session, rows);
        assert_eq!(output(&session, 2), messages, "{rows}");
        type_line(&mut session, "print $?");
        assert_eq!(output(&session, 1), "1\n", "{rows}");
    }
}
