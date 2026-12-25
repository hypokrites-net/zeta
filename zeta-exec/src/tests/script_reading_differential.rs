//! Snapshots from zsh 5.9.3 of how a script is read: a file, a sourced file and
//! standard input command by command, a command string as a whole. Also
//! of names that builtins refuse, subscripts that are none,
//! what `:s` inserts, and the status of trap functions.
//! To verify the snapshots, compile this file with `rustc --edition=2024`
//! and run it with ZETA_ORACLE_ZSH pointing to the pinned release.

type Case = (&'static str, i32, &'static str, &'static str);

include!("short_bodies_cases.rs");
include!("trap_noexec_cases.rs");

/// Where the shell reads the script.
#[derive(Clone, Copy, PartialEq)]
enum Input {
    String,
    File,
    Source,
    Stdin,
}

const SOURCE: &str = ". ./s; echo rc $?";

/// Cases of a table that differ, each run by `run`, which returns the status
/// and both outputs.
fn differences(cases: &[Case], mut run: impl FnMut(&str) -> (i32, String, String)) -> Vec<String> {
    let mut found = Vec::new();
    for &(script, status, stdout, stderr) in cases {
        let actual = run(script);
        if (actual.0, actual.1.as_str(), actual.2.as_str()) != (status, stdout, stderr) {
            found.push(format!(
                "{script}\n  expected {:?}\n       got {actual:?}",
                (status, stdout, stderr)
            ));
        }
    }
    found
}

#[cfg(not(test))]
fn main() {
    use std::{env, fs, process::Command, process::Stdio};

    let oracle = env::var_os("ZETA_ORACLE_ZSH").expect("set ZETA_ORACLE_ZSH");
    let version = Command::new(&oracle).arg("--version").output().unwrap();
    assert!(version.status.success() && version.stdout.starts_with(b"zsh 5.9.3 "));
    let root = env::temp_dir().join(format!("zeta-snapshots-{}", std::process::id()));
    let mut found = Vec::new();
    let mut total = 0;
    let groups = [
        (FILES, Input::File, ""),
        (SHORT_BODIES, Input::File, ""),
        (SOURCED, Input::Source, ""),
        (STDIN, Input::Stdin, ""),
        (STRINGS, Input::String, ""),
        (VERBOSE_FILES, Input::File, "verbose"),
        (VERBOSE_STDIN, Input::Stdin, "verbose"),
        (VERBOSE_STRINGS, Input::String, "verbose"),
        (OPTIONS, Input::String, ""),
        (HOOKS, Input::File, ""),
        (NAMES, Input::String, ""),
        (SUBSCRIPTS, Input::String, ""),
        (MODIFIERS, Input::String, ""),
        (TRAPS, Input::File, ""),
        (TRAPS_STDIN, Input::Stdin, ""),
    ];
    let only_new = env::args().any(|arg| arg == "--traps-and-noexec");
    let groups = groups
        .into_iter()
        .filter(|_| !only_new)
        .chain(
            TRAPS_AND_NOEXEC
                .iter()
                .chain(TRAPS_AND_NOEXEC_UNIX)
                .map(|&(cases, input)| (cases, input, "")),
        )
        .chain(std::iter::once((NESTED_EXIT, Input::String, "")));
    for (cases, input, option) in groups {
        total += cases.len();
        found.extend(differences(cases, |script| {
            fs::create_dir(&root).unwrap();
            fs::write(root.join("s"), script).unwrap();
            let mut command = Command::new(&oracle);
            command.arg("-f").stdin(Stdio::null());
            if option == "verbose" {
                command.arg("-v");
            }
            match input {
                Input::String => command.args(["-c", script, "zsh"]),
                Input::Source => command.args(["-c", SOURCE, "zsh"]),
                Input::File => command.arg("s"),
                Input::Stdin => command.stdin(fs::File::open(root.join("s")).unwrap()),
            };
            let output = command
                .current_dir(&root)
                .env_clear()
                .env("LC_ALL", "C.UTF-8")
                .env("TERM", "xterm")
                .output()
                .unwrap();
            fs::remove_dir_all(&root).unwrap();
            let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
            (
                output.status.code().unwrap_or(-1),
                text(&output.stdout),
                text(&output.stderr),
            )
        }));
    }
    println!(
        "{}/{total} match\n{}",
        total - found.len(),
        found.join("\n")
    );
    assert!(found.is_empty());
}

/// A script file named `s`, which runs up to its first syntax error.
#[rustfmt::skip]
const FILES: &[Case] = &[
    ("echo a\nif true; then", 1, "a\n", "s:2: parse error near `then'\n"),
    ("echo a\nfi\necho b", 1, "a\n", "s:2: parse error near `fi'\n"),
    ("echo a\necho \"x\necho b", 1, "a\n", "s:3: unmatched \"\n"),
    ("echo a\necho b; }\necho c", 1, "a\n", "s:2: parse error near `}'\n"),
    ("echo a\nexit 3\nfi", 3, "a\n", ""),
    ("echo a\nreturn 3\nfi", 3, "a\n", ""),
    ("echo a\n(exit 4)\nfi", 4, "a\n", "s:3: parse error near `fi'\n"),
    ("alias foo='echo hi'; foo\nfoo", 0, "hi\n", "s:1: command not found: foo\n"),
    ("alias foo=if\nfoo true; then echo yes; fi", 0, "yes\n", ""),
    ("alias e='echo z'\nf() { e; }\nf\nunalias e\nf2() { e; }\nf2", 127, "z\n", "f2: command not found: e\n"),
    ("f() { e; }\nalias e='echo z'\nf\nf() { e; }\nf", 0, "z\n", "f: command not found: e\n"),
    ("alias -s txt=echo\nfoo.txt", 0, "foo.txt\n", ""),
    ("unalias run-help\nrun-help", 127, "", "s:2: command not found: run-help\n"),
    ("setopt ignorebraces\necho {a}\n{ echo x }", 1, "{a}\n", "s:3: parse error near `}'\n"),
    ("setopt rcquotes\necho 'a''b'", 0, "a'b\n", ""),
    ("setopt shglob\necho a(b)\necho c", 1, "", "s:2: parse error near `('\n"),
    ("unsetopt shortloops\nfor x in a; echo $x\necho d", 1, "", "s:2: parse error near `echo'\n"),
    ("setopt cshjunkieloops\nfor x in a b\necho $x\nend\necho d", 0, "a\nb\nd\n", ""),
    ("setopt cshjunkiequotes\necho 'a\necho b", 1, "", "s:2: unmatched '\n"),
    ("disable -r if\nif\necho x", 0, "x\n", "s:2: command not found: if\n"),
    ("disable -r '{'\n{ echo x\necho y", 0, "y\n", "s:2: command not found: {\n"),
    ("alias x=echo\nsetopt noaliases\nx a\nsetopt aliases\nx b", 0, "b\n", "s:3: command not found: x\n"),
    ("if true; then\nalias q=echo\nq in\nfi\nq out", 0, "out\n", "s:3: command not found: q\n"),
    ("nosuch1\n\nnosuch2\nfi", 127, "", "s:1: command not found: nosuch1\ns:3: command not found: nosuch2\ns:4: parse error near `fi'\n"),
    ("echo a\necho ${(X)y@}\necho b", 1, "a\n", "s:2: bad substitution\n"),
    ("setopt continueonerror\necho a\necho ${(X)y@}\necho b\nfi\necho c", 1, "a\nb\n", "s:3: bad substitution\ns:5: parse error near `fi'\n"),
    ("setopt errexit\necho a\nfalse\nfi", 1, "a\n", ""),
    ("trap 'echo bye $?' EXIT\necho a\nfi", 1, "a\nbye 1\n", "s:3: parse error near `fi'\n"),
    ("trap 'echo bye $?' EXIT\necho a\nfi\necho b", 1, "a\nbye 1\n", "s:3: parse error near `fi'\n"),
    ("trap 'echo zerr' ZERR\necho a\nfi\necho b", 1, "a\n", "s:3: parse error near `fi'\n"),
    ("# comment\nfi", 1, "", "s:2: parse error near `fi'\n"),
    ("false\n# c\n", 1, "", ""),
    ("echo a &&\necho b\necho c ||\nfi", 1, "a\nb\n", "s:4: parse error near `fi'\n"),
    ("echo a &&\n\n\necho b\nfi", 1, "a\nb\n", "s:5: parse error near `fi'\n"),
    ("f() {\necho in\n}\nf\nf() {\nfi", 1, "in\n", "s:6: parse error near `fi'\n"),
    ("x=(a\nb\nc)\necho $x\nx=(a\n", 1, "a b c\n", "s:6: parse error near `\\n'\n"),
    ("[[ a == a\n]] && echo y\n[[ a b c ]]\necho z", 1, "y\n", "s:3: condition expected: b\n"),
    ("echo a\n[[ a b ]]\necho z", 1, "a\n", "s:2: parse error: condition expected: a\n"),
    ("echo a\n(( 1 + \necho z", 1, "a\n", "s:3: parse error near ` 1 + '\n"),
    ("echo a\necho $((1+\necho z", 1, "a\n", "s:3: parse error near `$((1+'\n"),
    ("echo a\necho $(echo b\necho z", 1, "a\n", "s:3: parse error near `$(echo b'\n"),
    ("echo a\necho `echo b\necho z", 1, "a\n", "s:3: unmatched `\n"),
    ("echo a\necho ${x\necho z", 1, "a\n", "s:3: closing brace expected\n"),
    ("echo a\necho $(fi)\necho z", 1, "a\n", "s:2: parse error near `fi'\ns:3: parse error near `$(fi)'\n"),
    ("echo a\ncase x in\nx) echo x;;\nesac\ncase x in (\necho z", 1, "a\nx\n", "s:6: parse error near `('\n"),
    ("setopt noexec\necho a\necho b", 0, "", ""),
    ("setopt verbose\necho a\necho b\nif true\nthen echo c\nfi\nfi", 1, "a\nb\nc\n", "echo a\necho b\nif true\nthen echo c\nfi\nfis:7: parse error near `fi'\n"),
    ("setopt xtrace\necho a\necho b\nfi", 1, "a\nb\n", "+s:2> echo a\n+s:3> echo b\ns:4: parse error near `fi'\n"),
    ("f() echo a\nf\nf() fi", 1, "a\n", "s: parse error near `fi'\n"),
    ("echo a > x\necho b >\necho c", 1, "", "s:3: parse error near `\\n'\n"),
    ("echo a\n;;\necho b", 1, "a\n", "s:2: parse error near `;;'\n"),
    ("echo a\n&\necho b", 1, "a\n", "s:2: parse error near `&'\n"),
    ("echo a &&\n", 0, "a\n", ""),
    ("{ echo a } always {\necho b\n}\n{ echo a } always\necho z", 1, "a\nb\n", "s:5: parse error near `echo'\n"),
    ("alias a='echo \"'\na x\"\necho b", 0, " x\nb\n", ""),
    ("alias a='echo x;'\na a echo y", 0, "x\nx\ny\n", ""),
    ("alias a='fi'\nif true; then echo t; a\necho b", 0, "t\nb\n", ""),
    ("alias a='(('\na 1 )) && echo y", 0, "y\n", ""),
    ("echo 'echo more' >> s\necho a", 0, "aecho more\n", ""),
    ("echo 'echo more' >> s; echo a", 0, "a\nmore\n", ""),
    ("echo 'echo more' >> s; echo a\n", 0, "a\nmore\n", ""),
    ("echo 'echo more $LINENO' >> s\necho a\n", 0, "a\nmore 3\n", ""),
    ("echo a\n: > s\necho b", 0, "a\nb\n", ""),
    ("print 'fi' >> s\necho a\n", 1, "a\n", "s:3: parse error near `fi'\n"),
    ("if [[ -z $done ]]; then\ndone=1\nprint 'echo $done again' >> s\nfi\n", 0, "1 again\n", ""),
    ("preexec() { print -r pre \"$1:$2:$3\" }\necho a\necho b; echo c", 0, "pre :echo a:echo a\na\npre :echo b; echo c:echo b\necho c\nb\nc\n", ""),
    ("echo $(fi)\n", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi)'\n"),
    ("echo $(fi)\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi)'\n"),
    ("echo $(fi) x\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi) x'\n"),
    ("echo $(fi); echo y\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi); echo y'\n"),
    ("echo $(fi)\n\n\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi)'\n"),
    ("echo $(fi) \\\\\nx\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi) \\\\'\n"),
    ("echo \"$(fi)\"\necho z", 1, "", "s:1: parse error near `fi'\ns:2: unmatched \"\n"),
    ("echo \"$(fi) x\"\necho z", 1, "", "s:1: parse error near `fi'\ns:2: unmatched \"\n"),
    ("echo \"$(\nfi)\"\necho z", 1, "", "s:2: parse error near `fi'\ns:3: unmatched \"\n"),
    ("echo $(echo a\nfi\n)\necho z", 1, "", "s:2: parse error near `fi'\ns:3: parse error near `$(echo a'\n"),
    ("echo a$(fi)b\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `a$(fi)b'\n"),
    ("x=$(fi)\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `x=$(fi)'\n"),
    ("x=($(fi))\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi))'\n"),
    ("if true; then echo $(fi)\nfi\necho z", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi)'\n"),
    ("echo $(fi)#\n", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi)#'\n"),
    ("echo $(fi) # c\n", 1, "", "s:1: parse error near `fi'\ns:2: parse error near `$(fi) # c'\n"),
    ("f() fi\necho a", 1, "", "s: parse error near `fi'\n"),
    ("\nf() fi", 1, "", "s: parse error near `fi'\n"),
    ("f() done\necho", 1, "", "s: parse error near `done'\n"),
    ("echo a\nx=$(f()\nfi)\n", 1, "a\n", "s:1: parse error near `fi'\ns:2: parse error near `x=$(f()'\n"),
    ("echo a\nf()\nfi", 1, "a\n", "s:1: parse error near `fi'\n"),
    ("echo a\nf()\n\n", 1, "a\n", "s:2: parse error near `\\n'\n"),
    ("echo a\nf() # c\n\nfi", 1, "a\n", "s:2: parse error near `fi'\n"),
    ("echo a\nf()\nif x; fi", 1, "a\n", "s:3: parse error near `fi'\n"),
    ("while done\necho", 1, "", "s:1: parse error near `done'\n"),
];

/// `. ./s`, whose status is 126 after a syntax error.
#[rustfmt::skip]
const SOURCED: &[Case] = &[
    ("echo a\nif true; then", 0, "a\nrc 126\n", "./s:2: parse error near `then'\n"),
    ("echo a\nfi\necho b", 0, "a\nrc 126\n", "./s:2: parse error near `fi'\n"),
    ("echo a\necho \"x\necho b", 0, "a\nrc 126\n", "./s:3: unmatched \"\n"),
    ("echo a\necho b; }\necho c", 0, "a\nrc 126\n", "./s:2: parse error near `}'\n"),
    ("echo a\nexit 3\nfi", 3, "a\n", ""),
    ("echo a\nreturn 3\nfi", 0, "a\nrc 3\n", ""),
    ("echo a\n(exit 4)\nfi", 0, "a\nrc 126\n", "./s:3: parse error near `fi'\n"),
    ("alias foo='echo hi'; foo\nfoo", 0, "hi\nrc 0\n", "./s:1: command not found: foo\n"),
    ("alias foo=if\nfoo true; then echo yes; fi", 0, "yes\nrc 0\n", ""),
    ("alias e='echo z'\nf() { e; }\nf\nunalias e\nf2() { e; }\nf2", 0, "z\nrc 127\n", "f2: command not found: e\n"),
    ("f() { e; }\nalias e='echo z'\nf\nf() { e; }\nf", 0, "z\nrc 0\n", "f: command not found: e\n"),
    ("alias -s txt=echo\nfoo.txt", 0, "foo.txt\nrc 0\n", ""),
    ("unalias run-help\nrun-help", 0, "rc 127\n", "./s:2: command not found: run-help\n"),
    ("setopt ignorebraces\necho {a}\n{ echo x }", 0, "{a}\nrc 126\n", "./s:3: parse error near `}'\n"),
    ("setopt rcquotes\necho 'a''b'", 0, "a'b\nrc 0\n", ""),
    ("setopt shglob\necho a(b)\necho c", 0, "rc 126\n", "./s:2: parse error near `('\n"),
    ("unsetopt shortloops\nfor x in a; echo $x\necho d", 0, "rc 126\n", "./s:2: parse error near `echo'\n"),
    ("setopt cshjunkieloops\nfor x in a b\necho $x\nend\necho d", 0, "a\nb\nd\nrc 0\n", ""),
    ("setopt cshjunkiequotes\necho 'a\necho b", 0, "rc 126\n", "./s:2: unmatched '\n"),
    ("disable -r if\nif\necho x", 0, "x\nrc 0\n", "./s:2: command not found: if\n"),
    ("disable -r '{'\n{ echo x\necho y", 0, "y\nrc 0\n", "./s:2: command not found: {\n"),
    ("alias x=echo\nsetopt noaliases\nx a\nsetopt aliases\nx b", 0, "b\nrc 0\n", "./s:3: command not found: x\n"),
    ("if true; then\nalias q=echo\nq in\nfi\nq out", 0, "out\nrc 0\n", "./s:3: command not found: q\n"),
    ("nosuch1\n\nnosuch2\nfi", 0, "rc 126\n", "./s:1: command not found: nosuch1\n./s:3: command not found: nosuch2\n./s:4: parse error near `fi'\n"),
    ("echo a\necho ${(X)y@}\necho b", 0, "a\nrc 126\n", "./s:2: bad substitution\n"),
    ("setopt continueonerror\necho a\necho ${(X)y@}\necho b\nfi\necho c", 0, "a\nrc 126\n", "./s:3: bad substitution\n"),
    ("setopt errexit\necho a\nfalse\nfi", 1, "a\n", ""),
    ("trap 'echo bye $?' EXIT\necho a\nfi", 0, "a\nrc 126\nbye 0\n", "./s:3: parse error near `fi'\n"),
    ("trap 'echo bye $?' EXIT\necho a\nfi\necho b", 0, "a\nrc 126\nbye 0\n", "./s:3: parse error near `fi'\n"),
    ("trap 'echo zerr' ZERR\necho a\nfi\necho b", 0, "a\nzerr\nrc 126\n", "./s:3: parse error near `fi'\n"),
    ("# comment\nfi", 0, "rc 126\n", "./s:2: parse error near `fi'\n"),
    ("false\n# c\n", 0, "rc 1\n", ""),
    ("echo a &&\necho b\necho c ||\nfi", 0, "a\nb\nrc 126\n", "./s:4: parse error near `fi'\n"),
    ("echo a &&\n\n\necho b\nfi", 0, "a\nb\nrc 126\n", "./s:5: parse error near `fi'\n"),
    ("f() {\necho in\n}\nf\nf() {\nfi", 0, "in\nrc 126\n", "./s:6: parse error near `fi'\n"),
    ("x=(a\nb\nc)\necho $x\nx=(a\n", 0, "a b c\nrc 126\n", "./s:6: parse error near `\\n'\n"),
    ("[[ a == a\n]] && echo y\n[[ a b c ]]\necho z", 0, "y\nrc 126\n", "./s:3: condition expected: b\n"),
    ("echo a\n[[ a b ]]\necho z", 0, "a\nrc 126\n", "./s:2: parse error: condition expected: a\n"),
    ("echo a\n(( 1 + \necho z", 0, "a\nrc 126\n", "./s:3: parse error near ` 1 + '\n"),
    ("echo a\necho $((1+\necho z", 0, "a\nrc 126\n", "./s:3: parse error near `$((1+'\n"),
    ("echo a\necho $(echo b\necho z", 0, "a\nrc 126\n", "./s:3: parse error near `$(echo b'\n"),
    ("echo a\necho `echo b\necho z", 0, "a\nrc 126\n", "./s:3: unmatched `\n"),
    ("echo a\necho ${x\necho z", 0, "a\nrc 126\n", "./s:3: closing brace expected\n"),
    ("echo a\necho $(fi)\necho z", 0, "a\nrc 126\n", "./s:2: parse error near `fi'\n./s:3: parse error near `$(fi)'\n"),
    ("echo a\ncase x in\nx) echo x;;\nesac\ncase x in (\necho z", 0, "a\nx\nrc 126\n", "./s:6: parse error near `('\n"),
    ("setopt noexec\necho a\necho b", 0, "", ""),
    ("setopt verbose\necho a\necho b\nif true\nthen echo c\nfi\nfi", 0, "a\nb\nc\nrc 126\n", "echo a\necho b\nif true\nthen echo c\nfi\nfi./s:7: parse error near `fi'\n"),
    ("setopt xtrace\necho a\necho b\nfi", 0, "a\nb\nrc 126\n", "+./s:2> echo a\n+./s:3> echo b\n./s:4: parse error near `fi'\n+zsh:1> echo rc 126\n"),
    ("f() echo a\nf\nf() fi", 0, "a\nrc 126\n", "./s: parse error near `fi'\n"),
    ("echo a |\necho b |\nfi", 0, "rc 126\n", "./s:3: parse error near `fi'\n"),
    ("echo a\n;;\necho b", 0, "a\nrc 126\n", "./s:2: parse error near `;;'\n"),
    ("echo a\n&\necho b", 0, "a\nrc 126\n", "./s:2: parse error near `&'\n"),
    ("{ echo a } always {\necho b\n}\n{ echo a } always\necho z", 0, "a\nb\nrc 126\n", "./s:5: parse error near `echo'\n"),
    ("echo a\\r\necho b", 0, "ar\nb\nrc 0\n", ""),
    ("alias a='echo \"'\na x\"\necho b", 0, " x\nb\nrc 0\n", ""),
    ("alias a='echo x;'\na a echo y", 0, "x\nx\ny\nrc 0\n", ""),
    ("alias a='fi'\nif true; then echo t; a\necho b", 0, "t\nb\nrc 0\n", ""),
    ("alias a='(('\na 1 )) && echo y", 0, "y\nrc 0\n", ""),
    ("echo 'echo more' >> s\necho a", 0, "aecho more\nrc 0\n", ""),
    ("echo 'echo more' >> s; echo a", 0, "a\nmore\nrc 0\n", ""),
    ("echo 'echo more' >> s; echo a\n", 0, "a\nmore\nrc 0\n", ""),
    ("echo 'echo more $LINENO' >> s\necho a\n", 0, "a\nmore 3\nrc 0\n", ""),
    ("print 'fi' >> s\necho a\n", 0, "a\nrc 126\n", "./s:3: parse error near `fi'\n"),
    ("if [[ -z $done ]]; then\ndone=1\nprint 'echo $done again' >> s\nfi\n", 0, "1 again\nrc 0\n", ""),
    ("echo $(<s)\necho a", 0, "echo $(<s) echo a\na\nrc 0\n", ""),
];

/// Standard input, which goes on after an error.
#[rustfmt::skip]
const STDIN: &[Case] = &[
    ("echo a; fi\necho b", 0, "b\n", "zsh: parse error near `fi'\n"),
    ("echo a\nreturn 3\nfi", 3, "a\n", ""),
    ("echo a\n(exit 4)\nfi", 4, "a\n", "zsh: parse error near `fi'\n"),
    ("alias e='echo z'\nf() { e; }\nf\nunalias e\nf2() { e; }\nf2", 127, "z\n", "f2: command not found: e\n"),
    ("setopt ignorebraces\necho {a}\n{ echo x }", 1, "{a}\n", "zsh: parse error near `}'\n"),
    ("setopt interactivecomments\necho a # b", 0, "a\n", ""),
    ("disable -r if\nif\necho x", 0, "x\n", "zsh: command not found: if\n"),
    ("if true; then\nalias q=echo\nq in\nfi\nq out", 0, "out\n", "zsh: command not found: q\n"),
    ("echo a \\\\\nb\nnosuch", 127, "a \\\n", "zsh: command not found: b\nzsh: command not found: nosuch\n"),
    ("setopt errexit\necho a\nfalse\nfi", 1, "a\n", ""),
    ("fi", 1, "", "zsh: parse error near `fi'\n"),
    ("\n\nfi", 1, "", "zsh: parse error near `fi'\n"),
    ("echo a &&\necho b\necho c ||\nfi", 1, "a\nb\n", "zsh: parse error near `fi'\n"),
    ("[[ a == a\n]] && echo y\n[[ a b c ]]\necho z", 0, "y\nz\n", "zsh: condition expected: b\n"),
    ("echo a\necho $((1+\necho z", 1, "a\n", "zsh: parse error near `$((1+'\n"),
    ("echo a\necho $(fi)\necho z", 0, "a\nz\n", "zsh: parse error near `fi'\nzsh: parse error near `$(fi)'\n"),
    ("echo a\ncase x in\nx) echo x;;\nesac\ncase x in (\necho z", 1, "a\nx\n", "zsh: parse error near `('\n"),
    ("setopt verbose\necho a\necho b\nif true\nthen echo c\nfi\nfi", 1, "a\nb\nc\n", "echo a\necho b\nif true\nthen echo c\nfi\nfizsh: parse error near `fi'\n"),
    ("echo a;echo b\nsetopt verbose; echo c\necho d;echo e", 0, "a\nb\nc\nd\ne\n", "echo d;echo e"),
    ("echo a |\necho b |\nfi", 1, "", "zsh: parse error near `fi'\n"),
    ("echo a\n&\necho b", 0, "a\nb\n", "zsh: parse error near `&'\n"),
    ("alias a='echo \"'\na x\"\necho b", 0, " x\nb\n", ""),
    ("echo 'echo more' >> s\necho a", 0, "aecho more\n", ""),
    ("echo 'echo more' >> s; echo a", 0, "a\nmore\n", ""),
    ("echo 'echo more' >> s; echo a\n", 0, "a\nmore\n", ""),
    ("echo 'echo more $LINENO' >> s\necho a\n", 0, "a\nmore 3\n", ""),
    ("echo a; print 'echo new1\\\necho new2' > s\necho b\necho c", 0, "a\n", ""),
    ("echo a; print 'echo a\\\necho new2\\\necho new3\\\necho new4' > s\necho b\n", 0, "a\n", ""),
    ("echo a\n: > s\necho b", 0, "a\n", ""),
    ("print 'fi' >> s\necho a\n", 1, "a\n", "zsh: parse error near `fi'\n"),
    ("if [[ -z $done ]]; then\ndone=1\nprint 'echo $done again' >> s\nfi\n", 0, "1 again\n", ""),
    ("echo $(<s)\necho a", 0, "echo $(<s) echo a\na\n", ""),
    ("preexec() { print -r pre \"$1:$2:$3\" }\necho a\necho b; echo c", 0, "pre :echo a:echo a\na\npre :echo b; echo c:echo b\necho c\nb\nc\n", ""),
    ("# comment\n\necho a # b\n\n", 0, "a\n", ""),
    ("echo a\nunsetopt verbose\necho b", 0, "a\nb\n", ""),
    ("echo a\nunsetopt verbose; echo x\nsetopt verbose\necho b", 0, "a\nx\nb\n", "echo b"),
    ("f() {\n echo in\n}\nf", 0, "in\n", ""),
    ("echo ${(X)y@}\necho b", 1, "", "zsh: bad substitution\n"),
    ("[[ a -foo b ]]\necho x", 2, "", "zsh: unknown condition: -foo\n"),
    ("echo $(fi)", 1, "", "zsh: parse error near `fi'\nzsh: parse error near `$(fi)'\n"),
    ("echo a\\r\necho b\\r\n", 0, "ar\nbr\n", ""),
];

/// A command string is parsed as a whole. Compiled files run as compiled.
#[rustfmt::skip]
const STRINGS: &[Case] = &[
    ("echo a; fi\necho b", 1, "", "zsh:1: parse error near `fi'\n"),
    ("false\nfi", 1, "", "zsh:2: parse error near `fi'\n"),
    ("alias foo=if\nfoo true; then echo yes; fi", 1, "", "zsh:2: parse error near `then'\n"),
    ("setopt rcquotes\necho 'a''b'", 0, "ab\n", ""),
    ("echo 'a''b'\nsetopt rcquotes\necho 'a''b'\nunsetopt rcquotes\necho 'a''b'", 0, "ab\nab\nab\n", ""),
    ("setopt shglob\necho a(b)\necho c", 0, "a(b)\nc\n", ""),
    ("setopt cshjunkieloops\nfor x in a b\necho $x\nend\necho d", 1, "", "zsh:4: parse error near `end'\n"),
    ("setopt noaliases\nalias x=echo\nx a", 127, "", "zsh:3: command not found: x\n"),
    ("nosuch1\n\nnosuch2\nfi", 1, "", "zsh:4: parse error near `fi'\n"),
    ("echo a\nset -A 1a\necho b", 0, "a\n", "zsh:2: not an identifier: 1a\n"),
    ("trap 'echo bye $?' EXIT\necho a\nfi\necho b", 1, "", "zsh:3: parse error near `fi'\n"),
    ("# comment\nfi", 1, "", "zsh:2: parse error near `fi'\n"),
    ("false\n# c\n", 1, "", ""),
    ("f() {\necho in\n}\nf\nf() {\nfi", 1, "", "zsh:6: parse error near `fi'\n"),
    ("echo a\n((1+))\necho z", 0, "a\nz\n", "zsh:2: bad math expression: operand expected at end of string\n"),
    ("echo a\necho `echo b\necho z", 1, "", "zsh:3: unmatched `\n"),
    ("echo a\necho $(fi)\necho z", 1, "", "zsh:2: parse error near `fi'\nzsh:3: parse error near `$(fi)'\n"),
    ("setopt noexec\necho a\necho b", 0, "", ""),
    ("echo a;echo b\nsetopt verbose; echo c\necho d;echo e", 0, "a\nb\nc\nd\ne\n", ""),
    ("f() echo a\nf\nf() fi", 1, "", "zsh: parse error near `fi'\n"),
    ("echo a |\n", 1, "", "zsh:2: parse error near `\\n'\n"),
    ("echo a &&\n", 0, "a\n", ""),
    ("alias a='echo x;'\na a echo y", 127, "", "zsh:2: command not found: a\n"),
    ("echo $(fi)\n", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `$(fi)'\n"),
    ("echo $(fi)\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `$(fi)'\n"),
    ("echo $(fi) x\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `$(fi) x'\n"),
    ("echo $(fi); echo y\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `$(fi); echo y'\n"),
    ("echo $(fi)\n\n\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:4: parse error near `$(fi)'\n"),
    ("echo $(fi) \\\\\nx\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:3: parse error near `$(fi) \\\\'\n"),
    ("echo \"$(fi)\"\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: unmatched \"\n"),
    ("echo \"$(fi) x\"\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: unmatched \"\n"),
    ("echo \"$(\nfi)\"\necho z", 1, "", "zsh:2: parse error near `fi'\nzsh:3: unmatched \"\n"),
    ("echo $(echo a\nfi\n)\necho z", 1, "", "zsh:2: parse error near `fi'\nzsh:4: parse error near `$(echo a'\n"),
    ("echo a$(fi)b\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `a$(fi)b'\n"),
    ("x=$(fi)\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `x=$(fi)'\n"),
    ("x=($(fi))\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `$(fi))'\n"),
    ("if true; then echo $(fi)\nfi\necho z", 1, "", "zsh:1: parse error near `fi'\nzsh:3: parse error near `$(fi)'\n"),
    ("echo $(fi)#\n", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `$(fi)#'\n"),
    ("echo $(fi) # c\n", 1, "", "zsh:1: parse error near `fi'\nzsh:2: parse error near `$(fi) # c'\n"),
    ("f() fi\necho a", 1, "", "zsh: parse error near `fi'\n"),
    ("\nf() fi", 1, "", "zsh: parse error near `fi'\n"),
    ("f() done\necho", 1, "", "zsh: parse error near `done'\n"),
    ("while done\necho", 1, "", "zsh:1: parse error near `done'\n"),
    ("print 'echo a $LINENO\necho b $LINENO' > f; zcompile f; . ./f; echo $?", 0, "a 1\nb 2\n0\n", ""),
    ("print 'echo a\nfi\necho b' > f; zcompile f; echo $?; . ./f; echo $?", 0, "1\na\n126\n", "zsh:2: parse error near `fi'\nzsh:zcompile:3: can't read file: f\n./f:2: parse error near `fi'\n"),
    ("alias x='echo q'; print 'x\nx 1' > f; zcompile -U f; . ./f; echo $?", 0, "127\n", "./f:1: command not found: x\n./f:2: command not found: x\n"),
    ("print 'echo $LINENO\n\nnosuch' > f; zcompile f; . ./f; echo $?", 0, "1\n127\n", "./f:3: command not found: nosuch\n"),
    ("print 'echo $ZSH_EVAL_CONTEXT' > f; zcompile f; . ./f; echo $?", 0, "cmdarg:filecode\n0\n", ""),
    ("print 'echo a' > f; false; . ./f; echo $?", 0, "a\n0\n", ""),
    ("print 'echo a; fi' > f; zcompile f; echo $?", 0, "1\n", "zsh:1: parse error near `fi'\nzsh:zcompile:1: can't read file: f\n"),
    ("print 'echo a\nif true; then' > f; zcompile f; echo $?", 0, "1\n", "zsh:3: parse error near `\\n'\nzsh:zcompile:2: can't read file: f\n"),
];

/// VERBOSE shows the lines of a script when they are read.
#[rustfmt::skip]
const VERBOSE_FILES: &[Case] = &[
    ("# comment\n\necho a # b\n\n", 0, "a\n", "# comment\n\necho a # b\n\n"),
    ("echo a\nfi\necho b", 1, "a\n", "echo a\nfi\ns:2: parse error near `fi'\n"),
    ("echo a\necho \"b\nc", 1, "a\n", "echo a\necho \"b\ncs:3: unmatched \"\n"),
    ("echo a \\\\\n b\necho c", 0, "a \\\nc\n", "echo a \\\\\n b\ns:2: command not found: b\necho c"),
    ("echo a\nexit 3\necho b", 3, "a\n", "echo a\nexit 3\n"),
    ("print 'echo 1\\\necho 2' > t; . ./t\necho 3", 0, "1\n2\n3\n", "print 'echo 1\\\necho 2' > t; . ./t\necho 1\necho 2\necho 3"),
    ("echo a\nsetopt exec\necho b", 0, "a\nb\n", "echo a\nsetopt exec\necho b"),
    ("[[ a b ]]\necho x", 1, "", "[[ a b ]]\ns:1: parse error: condition expected: a\n"),
    ("echo $(fi)", 1, "", "echo $(fi)s:1: parse error near `fi'\ns:1: parse error near `$(fi)'\n"),
    ("case x in x) echo a; esac\n}", 1, "a\n", "case x in x) echo a; esac\n}s:2: parse error near `}'\n"),
    ("echo a\\r\necho b\\r\n", 0, "ar\nbr\n", "echo a\\r\necho b\\r\n"),
    ("echo a >\n", 1, "", "echo a >\ns:2: parse error near `\\n'\n"),
];

/// VERBOSE and standard input.
#[rustfmt::skip]
const VERBOSE_STDIN: &[Case] = &[
    ("echo 'echo more' >> s\necho a", 0, "aecho more\n", "echo 'echo more' >> s\necho aecho more\n"),
    ("echo 'echo more' >> s; echo a", 0, "a\nmore\n", "echo 'echo more' >> s; echo aecho more\n"),
    ("echo 'echo more' >> s; echo a\n", 0, "a\nmore\n", "echo 'echo more' >> s; echo a\necho more\n"),
    ("echo 'echo more $LINENO' >> s\necho a\n", 0, "a\nmore 3\n", "echo 'echo more $LINENO' >> s\necho a\necho more $LINENO\n"),
    ("echo a; print 'echo new1\\\necho new2' > s\necho b\necho c", 0, "a\n", "echo a; print 'echo new1\\\necho new2' > s\n"),
    ("echo a; print 'echo a\\\necho new2\\\necho new3\\\necho new4' > s\necho b\n", 0, "a\n", "echo a; print 'echo a\\\necho new2\\\necho new3\\\necho new4' > s\n"),
    ("echo a\n: > s\necho b", 0, "a\n", "echo a\n: > s\n"),
    ("print 'fi' >> s\necho a\n", 1, "a\n", "print 'fi' >> s\necho a\nfi\nzsh: parse error near `fi'\n"),
    ("if [[ -z $done ]]; then\ndone=1\nprint 'echo $done again' >> s\nfi\n", 0, "1 again\n", "if [[ -z $done ]]; then\ndone=1\nprint 'echo $done again' >> s\nfi\necho $done again\n"),
    ("echo $(<s)\necho a", 0, "echo $(<s) echo a\na\n", "echo $(<s)\necho a"),
    ("preexec() { print -r pre \"$1:$2:$3\" }\necho a\necho b; echo c", 0, "pre :echo a:echo a\na\npre :echo b; echo c:echo b\necho c\nb\nc\n", "preexec() { print -r pre \"$1:$2:$3\" }\necho a\necho b; echo c"),
    ("precmd() { echo cmd }\necho a", 0, "a\n", "precmd() { echo cmd }\necho a"),
    ("echo a", 0, "a\n", "echo a"),
    ("echo a\necho b\n", 0, "a\nb\n", "echo a\necho b\n"),
    ("# comment\n\necho a # b\n\n", 0, "a\n", "# comment\n\necho a # b\n\n"),
    ("echo a\nif true\nthen echo b\nfi\necho c", 0, "a\nb\nc\n", "echo a\nif true\nthen echo b\nfi\necho c"),
    ("echo a\nfi\necho b", 0, "a\nb\n", "echo a\nfi\nzsh: parse error near `fi'\necho b"),
    ("echo a\necho \"b\nc", 1, "a\n", "echo a\necho \"b\nczsh: unmatched \"\n"),
    ("echo a \\\\\n b\necho c", 0, "a \\\nc\n", "echo a \\\\\n b\nzsh: command not found: b\necho c"),
    ("echo a\nunsetopt verbose\necho b", 0, "a\nb\n", "echo a\nunsetopt verbose\n"),
    ("echo a\nunsetopt verbose; echo x\nsetopt verbose\necho b", 0, "a\nx\nb\n", "echo a\nunsetopt verbose; echo x\necho b"),
    ("alias x='echo q'\nx\nx", 0, "q\nq\n", "alias x='echo q'\nx\nx"),
    ("echo a\nexit 3\necho b", 3, "a\n", "echo a\nexit 3\n"),
    ("echo a\nreturn 3\necho b", 3, "a\n", "echo a\nreturn 3\n"),
    ("f() {\n echo in\n}\nf", 0, "in\n", "f() {\n echo in\n}\nf"),
    ("eval 'echo a\necho b'", 0, "a\nb\n", "eval 'echo a\necho b'"),
    ("print 'echo 1\\\necho 2' > t; . ./t\necho 3", 0, "1\n2\n3\n", "print 'echo 1\\\necho 2' > t; . ./t\necho 1\necho 2\necho 3"),
    ("nosuch\necho b", 0, "b\n", "nosuch\nzsh: command not found: nosuch\necho b"),
    ("echo ${(X)y@}\necho b", 1, "", "echo ${(X)y@}\nzsh: bad substitution\n"),
    ("1x=3\necho b", 0, "b\n", "1x=3\nzsh: command not found: 1x=3\necho b"),
    ("echo a\nsetopt exec\necho b", 0, "a\nb\n", "echo a\nsetopt exec\necho b"),
    ("[[ a b ]]\necho x", 0, "x\n", "[[ a b ]]\nzsh: parse error: condition expected: a\necho x"),
    ("[[ a -foo b ]]\necho x", 2, "", "[[ a -foo b ]]\nzsh: unknown condition: -foo\n"),
    ("echo $(fi)", 1, "", "echo $(fi)zsh: parse error near `fi'\nzsh: parse error near `$(fi)'\n"),
    ("echo $((1+))", 1, "", "echo $((1+))zsh: bad math expression: operand expected at end of string\n"),
    ("for 1 in a; do echo; done", 0, "\n", "for 1 in a; do echo; done"),
    ("case x in x) echo a; esac\n}", 1, "a\n", "case x in x) echo a; esac\n}zsh: parse error near `}'\n"),
    ("echo a\\r\necho b\\r\n", 0, "ar\nbr\n", "echo a\\r\necho b\\r\n"),
    ("echo a >\n", 1, "", "echo a >\nzsh: parse error near `\\n'\n"),
];

/// VERBOSE shows a command string once.
#[rustfmt::skip]
const VERBOSE_STRINGS: &[Case] = &[
    ("echo a", 0, "a\n", "echo a\n"),
    ("echo a\necho b\n", 0, "a\nb\n", "echo a\necho b\n\n"),
    ("# comment\n\necho a # b\n\n", 0, "a\n", "# comment\n\necho a # b\n\n\n"),
    ("echo a\nif true\nthen echo b\nfi\necho c", 0, "a\nb\nc\n", "echo a\nif true\nthen echo b\nfi\necho c\n"),
    ("echo a\nfi\necho b", 1, "", "echo a\nfi\necho b\nzsh:2: parse error near `fi'\n"),
    ("echo a\necho \"b\nc", 1, "", "echo a\necho \"b\nc\nzsh:3: unmatched \"\n"),
    ("echo a \\\\\n b\necho c", 0, "a \\\nc\n", "echo a \\\\\n b\necho c\nzsh:2: command not found: b\n"),
    ("echo a\nunsetopt verbose\necho b", 0, "a\nb\n", "echo a\nunsetopt verbose\necho b\n"),
    ("echo a\nunsetopt verbose; echo x\nsetopt verbose\necho b", 0, "a\nx\nb\n", "echo a\nunsetopt verbose; echo x\nsetopt verbose\necho b\n"),
    ("alias x='echo q'\nx\nx", 127, "", "alias x='echo q'\nx\nx\nzsh:2: command not found: x\nzsh:3: command not found: x\n"),
    ("echo a\nexit 3\necho b", 3, "a\n", "echo a\nexit 3\necho b\n"),
    ("echo a\nreturn 3\necho b", 3, "a\n", "echo a\nreturn 3\necho b\n"),
    ("f() {\n echo in\n}\nf", 0, "in\n", "f() {\n echo in\n}\nf\n"),
    ("eval 'echo a\necho b'", 0, "a\nb\n", "eval 'echo a\necho b'\n"),
    ("print 'echo 1\\\necho 2' > t; . ./t\necho 3", 0, "1\n2\n3\n", "print 'echo 1\\\necho 2' > t; . ./t\necho 3\necho 1\necho 2\n"),
    ("nosuch\necho b", 0, "b\n", "nosuch\necho b\nzsh:1: command not found: nosuch\n"),
    ("echo ${(X)y@}\necho b", 1, "", "echo ${(X)y@}\necho b\nzsh:1: bad substitution\n"),
    ("1x=3\necho b", 0, "b\n", "1x=3\necho b\nzsh:1: command not found: 1x=3\n"),
    ("echo a\nsetopt exec\necho b", 0, "a\nb\n", "echo a\nsetopt exec\necho b\n"),
    ("[[ a b ]]\necho x", 1, "", "[[ a b ]]\necho x\nzsh:1: parse error: condition expected: a\n"),
    ("[[ a -foo b ]]\necho x", 2, "", "[[ a -foo b ]]\necho x\nzsh:1: unknown condition: -foo\n"),
    ("echo $(fi)", 1, "", "echo $(fi)\nzsh:1: parse error near `fi'\nzsh:1: parse error near `$(fi)'\n"),
    ("echo $((1+))", 1, "", "echo $((1+))\nzsh:1: bad math expression: operand expected at end of string\n"),
    ("for 1 in a; do echo; done", 0, "\n", "for 1 in a; do echo; done\n"),
    ("case x in x) echo a; esac\n}", 1, "", "case x in x) echo a; esac\n}\nzsh:2: parse error near `}'\n"),
    ("echo a\\r\necho b\\r\n", 0, "ar\nbr\n", "echo a\\r\necho b\\r\n\n"),
    ("echo a >\n", 1, "", "echo a >\n\nzsh:2: parse error near `\\n'\n"),
];

/// SH_GLOB in a text that was parsed without it.
#[rustfmt::skip]
const OPTIONS: &[Case] = &[
    ("f() { setopt noexec; false }; false; f; echo rc", 0, "", ""),
    ("(exit 4); setopt noexec; { echo }", 0, "", ""),
    ("setopt shglob\necho a(b)", 0, "a(b)\n", ""),
    ("setopt shglob\necho *(.)", 0, "s\n", ""),
    ("setopt shglob\n[[ ab == a(b) ]] && echo y", 1, "", ""),
    ("setopt shglob extendedglob; [[ ABC == (#i)abc ]]; echo $?", 0, "1\n", ""),
    ("setopt kshglob shglob; [[ aab == +(a)b ]]; echo $?", 0, "0\n", ""),
];

/// preexec runs in a script too, without a line from the history.
#[rustfmt::skip]
const HOOKS: &[Case] = &[
    ("setopt shglob\necho a(b)", 1, "", "s:2: parse error near `('\n"),
    ("setopt shglob\necho *(b)", 1, "", "s:2: parse error near `('\n"),
    ("setopt shglob\necho *(.)", 1, "", "s:2: parse error near `('\n"),
    ("setopt shglob\n[[ ab == a(b) ]] && echo y", 1, "", "s:2: parse error near `('\n"),
    ("preexec_functions=(a b); a() { print -r a \"$2\" $?; false }; b() { print -r b \"$2\" }\nfalse\necho $?\necho b", 0, "a false 0\nb false\na echo $? 1\nb echo $?\n1\na echo b 0\nb echo b\nb\n", ""),
    ("preexec() { print -r pre $LINENO \"$2\"; nosuch; return 3 }\n\necho $? $LINENO", 0, "pre 0 echo $? $LINENO\n0 3\n", "preexec: command not found: nosuch\n"),
    ("preexec() { exit 3 }\n\necho $? $LINENO", 3, "", ""),
    ("preexec() { unsetopt verbose; alias q='echo q' }; setopt verbose\nq\nq", 0, "q\n", "q\ns:2: command not found: q\n"),
    ("x='a(b)'; setopt globsubst shglob; echo $x", 0, "a(b)\n", ""),
    ("setopt shglob extendedglob; [[ ABC == (#i)abc ]]; echo $?", 0, "1\n", ""),
    ("case x in\n(x) echo a;;\nesac\nif false; then\necho b\nelif true; then echo c; fi", 0, "a\nc\n", ""),
];

/// Names that unset, typeset and `${(P)x::=2}` refuse; `let` as it matches.
#[rustfmt::skip]
const NAMES: &[Case] = &[
    ("unset 1a; echo $?", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("unset a.b; echo $?", 1, "", "zsh:unset:1: a.b: invalid parameter name\n"),
    ("unset 1a b; echo $?", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("b=1; unset b 1a; echo $? $b", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("unset ''; echo $?", 1, "", "zsh:unset:1: : invalid parameter name\n"),
    ("unset -m '1a*'; echo $?", 0, "1\n", ""),
    ("unset -v 1a; echo $?", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("unset -f 1a; echo $?", 0, "1\n", "zsh:unset:1: no such hash table element: 1a\n"),
    ("unset 'a[1'; echo $?", 1, "", "zsh:unset:1: a[1: invalid parameter name\n"),
    ("unset 'a b'; echo $?", 1, "", "zsh:unset:1: a b: invalid parameter name\n"),
    ("unset a-b; echo $?", 1, "", "zsh:unset:1: a-b: invalid parameter name\n"),
    ("unset -- -a; echo $?", 1, "", "zsh:unset:1: -a: invalid parameter name\n"),
    ("f() { unset 1a; echo in $?; }; f; echo out $?", 1, "", "f:unset: 1a: invalid parameter name\n"),
    ("(unset 1a; echo in); echo out $?", 0, "out 1\n", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("eval 'unset 1a; echo in'; echo out $?", 0, "out 1\n", "(eval):unset:1: 1a: invalid parameter name\n"),
    ("unset 1a 2>/dev/null; echo $?", 1, "", ""),
    ("{ unset 1a; echo a } always { echo b; TRY_BLOCK_ERROR=0 }; echo $?", 0, "b\n1\n", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("unset .x; echo $?", 1, "", "zsh:unset:1: .x: invalid parameter name\n"),
    ("unset x.y.z; echo $?", 1, "", "zsh:unset:1: x.y.z: invalid parameter name\n"),
    ("unset ab=c; echo $?", 1, "", "zsh:unset:1: ab=c: invalid parameter name\n"),
    ("unset é; echo $?", 0, "0\n", ""),
    ("builtin unset 1a; echo $?", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("setopt posixbuiltins; unset 1a; echo $?", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("emulate ksh; unset 1a; echo $?", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("emulate sh; unset 1a; echo $?", 1, "", "zsh:unset:1: 1a: invalid parameter name\n"),
    ("typeset a.b=1; echo $?", 1, "", "zsh:typeset:1: not valid in this context: a.b\n"),
    ("typeset 1a=1; echo $?", 1, "", "zsh:typeset:1: not an identifier: 1a\n"),
    ("typeset a.b; echo $?", 1, "", "zsh:typeset:1: not valid in this context: a.b\n"),
    ("typeset x=1 a.b=2 y=3; echo $? $x $y", 1, "", "zsh:typeset:1: not valid in this context: a.b\n"),
    ("local a.b=1; echo $?", 1, "", "zsh:local:1: not valid in this context: a.b\n"),
    ("export a.b=1; echo $?", 1, "", "zsh:export:1: not valid in this context: a.b\n"),
    ("readonly a.b=1; echo $?", 1, "", "zsh:readonly:1: not valid in this context: a.b\n"),
    ("integer a.b=1; echo $?", 1, "", "zsh:integer:1: not valid in this context: a.b\n"),
    ("typeset .a=1; echo $?", 1, "", "zsh:typeset:1: not valid in this context: .a\n"),
    ("typeset a.b.c=1; echo $?", 1, "", "zsh:typeset:1: not valid in this context: a.b.c\n"),
    ("typeset -T a.b c; echo $?", 1, "", "zsh:typeset:1: not valid in this context: a.b\n"),
    ("typeset -T A a.b; echo $?", 1, "", "zsh:typeset:1: not valid in this context: a.b\n"),
    ("f() { typeset a.b=1; echo in $?; }; f; echo out $?", 1, "", "f:typeset: not valid in this context: a.b\n"),
    ("typeset -g a.b=1; echo $?", 1, "", "zsh:typeset:1: not valid in this context: a.b\n"),
    ("typeset -f a.b; echo $?", 0, "1\n", ""),
    ("typeset -m a.b; echo $?", 0, "0\n", ""),
    ("typeset =1; echo $?", 1, "", "zsh:1: 1 not found\n"),
    ("x=1a; echo ${(P)x::=2}; echo $?", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("x=a.b; echo ${(P)x::=2}; echo $?", 1, "", "zsh:1: not an identifier: a.b\n"),
    ("x='a b'; echo ${(P)x::=2}; echo $?", 1, "", "zsh:1: not an identifier: a b\n"),
    ("x='y[2]'; echo ${(P)x::=2} $y; echo $?", 0, "2 2\n0\n", ""),
    ("x=1a; echo ${(P)x:=2}; echo $?", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("x=1a; echo ${(P)x=2}; echo $?", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("x=1a; echo ${(PA)x::=2 3}; echo $?", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("x=1a; echo ${(PAA)x::=2 3}; echo $?", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("x=1a; echo ${(P)${x}::=2}; echo $?", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("x='*'; echo ${(P)x::=2}; echo $?", 1, "", "zsh:1: not an identifier: *\n"),
    ("let 0; echo $?", 0, "1\n", ""),
    ("readonly r=1; let r=2; echo $?", 0, "1\n", "zsh:1: read-only variable: r\n"),
    ("while let 1+; do echo a; done; echo $?", 0, "0\n", "zsh:1: bad math expression: operand expected at end of string\n"),
];

/// `$x[1,2,3]`, a semicolon in an index, indexes of an unset parameter.
#[rustfmt::skip]
const SUBSCRIPTS: &[Case] = &[
    ("typeset -f nosuch; echo $?", 0, "1\n", ""),
    ("functions nosuch; echo $?", 0, "1\n", ""),
    ("typeset -f nosuch-x; echo $?", 0, "1\n", ""),
    ("f() { :; }; typeset -f f nosuch; echo $?", 0, "f () {\n\t:\n}\n1\n", ""),
    ("typeset +f nosuch; echo $?", 0, "1\n", ""),
    ("x=(a b c); echo $x[1,2,3]", 0, "a b c[1,2,3]\n", ""),
    ("x=(a b c); echo ${x[1,2,3]}", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b c); x[1,2,3]=q; echo $x", 0, "q\n", ""),
    ("x=(a b c); echo ${x[1;2]}", 0, "a\n", ""),
    ("x=(a b c); echo \"$x[1,2,3]\"", 0, "a b c[1,2,3]\n", ""),
    ("x=(a b c); echo \"${x[1,2,3]}\"", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b c); echo ${x[1,2,]}", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b c); echo ${x[,2]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=abc; echo $x[1,2,3] ${x}", 0, "abc[1,2,3] abc\n", ""),
    ("x=abc; echo ${x[1,2,3]}", 1, "", "zsh:1: bad substitution\n"),
    ("x=abc; x[1,2,3]=q; echo $x", 0, "q\n", ""),
    ("x=abc; x[1,2,3]+=q; echo $x", 0, "abcq\n", ""),
    ("x=(a b c); x[1,2,3]=(q r); echo $x", 0, "q r\n", ""),
    ("x=(a b c); unset 'x[1,2,3]'; echo $? $x", 0, "0\n", ""),
    ("x=(a b c); echo $(( x[1,2,3] ))", 1, "", "zsh:1: bad math expression: operator expected at `b c'\n"),
    ("x=(1 2 3); (( x[1,2,3] = 4 )); echo $x", 0, "4\n", ""),
    ("x=(a b c); echo ${x[1;2]} ${x[1;]} ${x[;1]}", 1, "", "zsh:1: bad math expression: operand expected at `;1'\n"),
    ("x=(a b c); echo $x[1;]", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c); echo \"$x[1;2]\" \"${x[1;2]}\"", 0, "a a\n", ""),
    ("x=(a b c); echo $(( x[1;2] ))", 0, "0\n", ""),
    ("x=(a b c); echo ${x[1&2]}", 0, "\n", ""),
    ("x=(a b c); echo ${x[a;b]}", 0, "\n", ""),
    ("typeset -A h=('a;b' 1 'a,b,c' 2); echo $h[a,b,c] \"$h[a,b,c]\"", 0, "2 2\n", ""),
    ("x=(a b c); echo ${x[(r)b,3,4]}", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b c); echo ${#x[1,2,3]}", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b c); echo ${x[1,2,3]:-d}", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b c); echo ${+x[1,2,3]}", 1, "", "zsh:1: bad substitution\n"),
    ("echo ${u[1,2,3]}", 1, "", "zsh:1: bad substitution\n"),
    ("echo $u[1,2,3]", 0, "[1,2,3]\n", ""),
    ("echo ${u[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo $u[]", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${u[1,]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${u[,1]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${u[,]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${u[ ]}", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("echo ${u[]:-d}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${+u[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${#u[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${u[1+]}", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("echo ${u[nosuch+]}", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("echo ${u[1/0]}", 1, "", "zsh:1: division by zero\n"),
    ("echo ${u[@]} x", 0, "x\n", ""),
    ("u=; echo ${u[1,]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("u=(); echo ${u[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("u=(a b); echo $u[]", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("typeset -A u=('' e); echo ${u[]} x", 0, "e x\n", ""),
    ("setopt nounset; echo ${u[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("setopt nounset; echo ${u[1,]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("setopt ksharrays; echo ${u[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${${u[]}}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${1[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("echo ${@[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("u[1,]=1; echo $u", 1, "", "zsh:1: bad math expression: empty string\n"),
    (": > 1; : > a1; echo $u[1,2,3]; u=a; echo $u[1,2,3]", 0, "[1,2,3]\na[1,2,3]\n", ""),
    (": > a1; u=a; echo $u[1,2,3]*; echo *$u[1,2,3]", 1, "", "zsh:1: no matches found: a[1,2,3]*\n"),
    (": > a1; u=a; y=9; echo $u[1,$y,3]z", 0, "a[1,$y,3]z\n", ""),
    ("u=a; y=9; echo $u[1,2,$y]z $u[1,$(echo 5),3]", 0, "a[1,2,$y]z a[1,$(echo 5),3]\n", ""),
    ("u=a; echo $u[1,2,3][1]", 1, "", "zsh:1: no matches found: a[1,2,3][1]\n"),
    ("u=a; echo $u[1,2,3]:u", 0, "a[1,2,3]:u\n", ""),
    ("u=ab; echo $u[1,2,3]{a,b}", 0, "ab[1,2,3]a ab[1,2,3]b\n", ""),
    ("u=(a b); echo x$u[1,2,3]y", 0, "xa b[1,2,3]y\n", ""),
    ("u=(a b); setopt rcexpandparam; echo x$u[1,2,3]y", 0, "xa[1,2,3]y xb[1,2,3]y\n", ""),
    ("u=(a b); echo $u[1,\"2\",3]", 0, "a b[1,\"2\",3]\n", ""),
    ("u=(a b); echo $u[1,2,3", 1, "", "zsh:1: invalid subscript\n"),
    ("u=(a b); echo \"$u[1,2,3]x$u[1,2]\"", 0, "a b[1,2,3]xa b\n", ""),
    ("u=(a b); echo $#u[1,2,3]", 0, "2[1,2,3]\n", ""),
    ("u=(a b); echo $+u[1,2,3]", 0, "1[1,2,3]\n", ""),
    ("u=(a b); y=$u[1,2,3]; echo $y", 0, "a b[1,2,3]\n", ""),
    ("u=(a b); [[ $u[1,2,3] == *3\\] ]]; echo $?", 0, "0\n", ""),
    ("u=(a b); case $u[1,2,3] in *\\]) echo y; esac", 0, "y\n", ""),
    ("u=(a b c); echo $u[(r)b,3,4]", 0, "a b c[(r)b,3,4]\n", ""),
    ("u=(a b c); echo $u[1,(r)b,4]", 0, "a b c[1,(r)b,4]\n", ""),
    ("u=(a b c); echo $u[1,2+,3]", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("u=(a b c); echo $u[1,2,3+]", 0, "a b c[1,2,3+]\n", ""),
    ("i=0; u=(a b c); echo $u[i++,i++,i++] $i", 0, "a b c[i++,i++,i++] 2\n", ""),
    ("i=0; echo $u[i++] ${u[i++]} $i", 0, "2\n", ""),
    ("i=0; echo $u[(r)$((i++))] $i", 0, "1\n", ""),
    ("i=0; echo ${u[1,i++]} $i", 0, "1\n", ""),
    ("x=(a b c); x[1,2,3]+=(q); echo $x", 0, "a b c q\n", ""),
    ("x=(a b c); x[1,2,3]=(); echo $#x", 0, "0\n", ""),
    ("x[1,2,3]+=q; echo $x", 0, "q\n", ""),
    ("integer x=5; echo ${x[1,2,3]} $x[1,2,3]", 1, "", "zsh:1: bad substitution\n"),
    ("echo $(( u[1,2,3] + 1 ))", 0, "1\n", ""),
    ("x=(a b); [[ -v x[1,2,3] ]]; echo $?", 0, "1\n", ""),
    ("x=(a b); echo ${x[1,2,3]=q}", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b); echo ${x[1,2,3]::=q} $x", 1, "", "zsh:1: bad substitution\n"),
    ("x=(a b); echo ${(P)${:-x[1,2,3]}}", 0, "a b\n", ""),
    ("x=(a b c); echo ${x[2;1,3]} $? ", 0, "b c 0\n", ""),
    ("x=(a b c); echo ${x[2;1,3;7]}", 0, "b c\n", ""),
    ("x=(a b c); x[2\\;1]=q; echo $x", 0, "a q c\n", ""),
    ("x=(a b c); echo ${x[2;]}", 0, "b\n", ""),
    ("x=(a b c); echo ${x[2;;3]}", 0, "b\n", ""),
    ("x=(a b c); echo ${x[(2;3)]}", 1, "", "zsh:1: bad math expression: ')' expected\n"),
    ("x=(a b c); echo ${x[2 ; 3]}", 0, "b\n", ""),
    ("x=(a b c); echo ${x[1+1;3]} ${x[1+;3]}", 1, "", "zsh:1: bad math expression: operand expected at `;3'\n"),
    ("x=(a b c); echo ${x[1,2;3]} ${x[1,;3]}", 1, "", "zsh:1: bad math expression: operand expected at `;3'\n"),
    ("x=abc; echo ${x[2;]}", 0, "b\n", ""),
    ("x=(a b c); echo ${x[2;$(echo hi >&2)3]}", 0, "b\n", "hi\n"),
];

/// Dollars, wildcards, tildes and braces that `:s` inserts.
#[rustfmt::skip]
const MODIFIERS: &[Case] = &[
    ("x=abc; echo ${x:s/b/$'z'/}", 0, "a\n", ""),
    ("x=abc; echo ${x:s/$'b'/z/}", 0, "abc\n", ""),
    ("x=abc; echo \"${x:s/b/'z'/}\"", 0, "a'z'c\n", ""),
    ("x=abc; echo ${x:gs/b/$'z'/}", 0, "a\n", ""),
    ("x=abc; echo ${x:s/b/$'z'c/}", 0, "a\n", ""),
    ("x=abc; echo ${x:s/b/q$'z'/}", 0, "aq\n", ""),
    ("x=abc; echo ${x:s/b/$'/'/}", 1, "", "zsh:1: unrecognized modifier\n"),
    ("x=abcbd; echo ${x:s/b/$'z'/:s/c/y/}", 0, "a\n", ""),
    ("x=abc; echo $x:s/b/$'z'/", 0, "a\n", ""),
    ("x=abc; echo $x:s/b/*/", 1, "", "zsh:1: no matches found: a*c\n"),
    ("x=abc; echo ${x:s/b/*/}", 1, "", "zsh:1: no matches found: a*c\n"),
    ("x=abc; echo \"${x:s/b/*/}\"", 0, "a*c\n", ""),
    (": > azc; x=abc; echo ${x:s/b/*/}", 0, "azc\n", ""),
    (": > azc; x=abc; y='*'; echo ${~x:s/b/$y/}", 0, "a\n", ""),
    (": > azc; x=abc; echo ${x:s/b/?/} ${x:s/b/[z]/}", 0, "azc azc\n", ""),
    (": > azc; x=abc; echo ${x:s/b/'*'/}", 0, "a*c\n", ""),
    (": > azc; x=abc; [[ azc == ${x:s/b/*/} ]]; echo $?", 0, "0\n", ""),
    (": > azc; x=(abc abd); echo ${x:s/b/*/}", 1, "", "zsh:1: no matches found: a*d\n"),
    ("x=abc; echo ${x:s/a/~/}", 1, "", "zsh:1: no such user or named directory: bc\n"),
    ("HOME=/h; x=abc; echo ${x:s/abc/~/}", 0, "/h\n", ""),
    ("HOME=/h; x=a/b; echo ${x:s/a/~/}", 0, "/h/b\n", ""),
    ("HOME=/h; x=a/b; z=${x:s/a/~/}; echo $z", 0, "/h/b\n", ""),
    ("HOME=/h; x=a/b; echo q${x:s/a/~/}", 0, "q~/b\n", ""),
    ("x=abc; y='b c'; echo ${x:s/b/$y/:q}", 0, "a\n", ""),
    ("x=abc; y='*'; echo ${x:s/b/$y/:q}", 0, "a\n", ""),
    ("x=abc; y='*'; echo \"${x:s/b/$y/:q}\"", 0, "a$yc\n", ""),
    ("x=abc; echo ${x:s/b/*/:q}", 1, "", "zsh:1: no matches found: a*c\n"),
    ("x=abc; y='$'; echo ${x:s/b/$y/:q}", 0, "a\n", ""),
    ("x=abc; y='*'; echo ${(U)x:s/b/$y/}", 0, "A\n", ""),
    ("x=abc; y='q'; echo ${(C)x:s/a/$y/}", 0, "\n", ""),
    ("x=abc; y='*'; echo ${(qq)x:s/b/$y/}", 0, "'a$yc'\n", ""),
    ("x=abc; y=qr; echo ${#x:s/b/$y/}", 0, "4\n", ""),
    ("x=abc; y='*'; echo ${#x:s/b/$y/} ${#${x:s/b/$y/}}", 0, "4 1\n", ""),
    ("x=abc; y=ä; echo ${#x:s/b/$y/}", 0, "4\n", ""),
    ("x=abc; y=ä; echo ${x:s/b/$y/:s/ä/o/}", 0, "a\n", ""),
    ("x=abc; y='q,r'; echo ${(s:,:)x:s/b/$y/}", 0, "a\n", ""),
    ("x=abc; y='~'; echo ${x:s/b/$y/} ${x:s/a/$y/}", 0, "a\n", ""),
    ("x=abc; echo ${x:s/b/$((1+2))/}", 0, "a3c\n", ""),
    ("x=abc; y='&'; echo ${x:s/b/$y/} ${x:s/b/[&]/} ${x:s/b/\\&/}", 1, "", "zsh:1: no matches found: a[b]c\n"),
    ("x=abc; y='a b'; echo ${(e):-'${x:s/b/$y/}'}", 0, "a\n", ""),
    ("x=abc; echo ${x:s/b/$nosuch/}", 0, "a\n", ""),
    ("x=abc; echo ${x:s/b/<1-2>/}", 1, "", "zsh:1: no matches found: a<1-2>c\n"),
    ("x=abc; echo ${x:s/b/(z)/}", 1, "", "zsh:1: no matches found: a(z)c\n"),
    ("x=abc; echo ${x:s/b/{1,2}/}", 0, "a1c a2c\n", ""),
    ("zc=V; x=abc; echo ${x:s/b/$'z'/}", 0, "aV\n", ""),
    ("c=V; z=W; x=abc; echo ${x:s/b/$'z'/}", 0, "a\n", ""),
    ("x='a$bc'; echo ${x:s/$'b'/z/}", 0, "azc\n", ""),
    ("x=\"a\\$'b'c\"; echo ${x:s/$'b'/z/}", 0, "a$'b'c\n", ""),
    ("x='abd'; echo ${x:s/b/$'z'*/}", 1, "", "zsh:1: no matches found: a*d\n"),
    ("x='ab d'; echo ${x:s/b/$'z'/}; print -rl -- ${x:s/b/$'z'/} e", 0, "a d\na d\ne\n", ""),
    ("x=abc; y=v; YC=V; echo ${(U)x:s/b/$y/}", 0, "AV\n", ""),
    ("x=abc; YC=V; echo ${x:s/b/$y/:u}", 0, "AV\n", ""),
    ("x=ABC; yc=V; echo ${(L)x:s/B/$Y/}", 0, "aV\n", ""),
    ("x=abc; yc='V W'; echo ${(q)x:s/b/$y/}", 0, "aV W\n", ""),
    ("x=abc; yc='V W'; echo ${(qq)x:s/b/$y/} ${(qqq)x:s/b/$y/}", 0, "'a$yc' \"a\\$yc\"\n", ""),
    ("x=abc; yc='V W'; echo ${(qqqq)x:s/b/$y/} ${(q-)x:s/b/$y/} ${(q+)x:s/b/$y/}", 0, "$'a$yc' 'a$yc' 'a$yc'\n", ""),
    ("x='a c b'; y=V; echo ${x:s/b/$y/:q} ${(q)x:s/b/$y/}", 0, "a\\ c\\ V a\\ c\\ V\n", ""),
    ("x='a c b'; y=V; echo ${(qq)x:s/b/$y/}", 0, "'a c $y'\n", ""),
    ("x=(abc abd); yc=V; yd=W; echo ${x:s/b/$y/} ${(U)x:s/b/$y/}", 0, "aV aW A A\n", ""),
    ("x=(abc abd); yc=V; yd=W; echo ${(o)x:s/b/$y/} ${(O)x:s/b/$y/}", 0, "aV aW aW aV\n", ""),
    ("x=(abc abd); echo ${#x:s/b/$y/} ${(c)#x:s/b/$y/}", 0, "2 9\n", ""),
    ("x=abc; yc='q r'; echo ${(z)x:s/b/$y/}", 0, "a$yc\n", ""),
    ("x=abc; yc=V; echo ${(V)x:s/b/$y/}", 0, "a$yc\n", ""),
    ("x=abc; yc=V; echo ${(Q)x:s/b/$y/}", 0, "a$yc\n", ""),
    ("x=abc; yc=V; echo ${(%)x:s/b/$y/}", 0, "a$yc\n", ""),
    ("x=abc; yc=V; echo ${(s:y:)x:s/b/$y/}", 0, "a$ c\n", ""),
    ("x=abc; yc=V; echo \"${(q)x:s/b/$y/}\" \"${(U)x:s/b/$y/}\" \"${#x:s/b/$y/}\"", 0, "a$yc A$YC 4\n", ""),
    ("x=abc; echo \"${x:s/b/*/:q}\" \"${x:s/b/$/:q}\" \"${x:s/b/~/:q}\" \"${x:s/b/ /:q}\"", 0, "a\\*c a$c a~c a\\ c\n", ""),
    ("x=abc; echo \"${(q)x:s/b/*/}\" \"${(q)x:s/b/$/}\"", 0, "a\\*c a$c\n", ""),
    (": > azc; x=abc; echo ${(q)x:s/b/*/}", 0, "azc\n", ""),
    (": > azc; x=abc; echo ${(qq)x:s/b/*/}", 0, "'a*c'\n", ""),
    (": > azc; x=(abc); echo ${(j:-:)x:s/b/*/}", 0, "azc\n", ""),
    (": > azc; x=abc; echo ${${x:s/b/*/}#a}", 0, "*c\n", ""),
    (": > azc; x=abc; echo ${x:s/b/*/:s/c/d/}", 1, "", "zsh:1: no matches found: a*d\n"),
    (": > azc; x=abc; echo ${x:s/b/*/:s/a*/z/}", 0, "azc\n", ""),
    (": > azc; x=abc; echo ${x:s/b/*/:h} ${x:s/b/*/:t}", 0, ". azc\n", ""),
    (": > azc; x=abc; echo ${x:s/b/\\*/:q}", 0, "a\\*c\n", ""),
    (": > azc; x=abc; echo p${x:s/b/*/} ${x:s/b/*/}p", 1, "", "zsh:1: no matches found: pa*c\n"),
    (": > azc; x=abc; echo ${x:s/b/*/}$x:s/b/z/", 1, "", "zsh:1: no matches found: a*cazc\n"),
    (": > azc; x=abc; echo $x:s/b/*/", 0, "azc\n", ""),
    (": > azc; x='a*c'; echo ${x:s/c/*/} ${x:s/a/*/}", 1, "", "zsh:1: no matches found: a**\n"),
    (": > azc; x=abc; for i in ${x:s/b/*/}; do echo $i; done", 0, "azc\n", ""),
    (": > azc; x=abc; case azc in ${x:s/b/*/}) echo y;; esac", 0, "y\n", ""),
    (": > azc; x=abc; y=(${x:s/b/*/}); echo $y", 0, "azc\n", ""),
    ("x=abc; echo ${x:s/b/{1,2}/}; echo ${x:s/b/{1..3}/}", 0, "a1c a2c\na1c a2c a3c\n", ""),
    ("x=abc; echo ${x:s/b/{1,2}x{3,4}/}", 0, "a1x3c a1x4c a2x3c a2x4c\n", ""),
    ("x=abc; setopt extendedglob; echo ${x:s/b/^/}", 1, "", "zsh:1: no matches found: a^c\n"),
    ("x=abc; setopt extendedglob; echo ${x:s/b/#/}", 1, "", "zsh:1: no matches found: a#c\n"),
    ("HOME=/h; x=abc; echo ${x:s/abc/~/}/q \"${x:s/abc/~/}\"", 0, "/h/q ~\n", ""),
    ("HOME=/h; x=abc; echo ${(U)x:s/abc/~/}", 0, "/h\n", ""),
    ("HOME=/h; x=abc; echo ${x:s/abc/~/:q} ${(q)x:s/abc/~/}", 0, "/h /h\n", ""),
    ("HOME=/h; x=abc; echo ${#x:s/abc/~/}", 0, "1\n", ""),
    ("HOME=/h; x=abc; export y=${x:s/abc/~/}; echo $y", 0, "/h\n", ""),
    ("x=abc; echo ${x:s/abc/=nosuch/}", 1, "", "zsh:1: nosuch not found\n"),
    ("x=abc; echo ${x:s/b/(/}", 1, "", "zsh:1: bad pattern: a(c\n"),
    ("x=abc; echo ${x:s/b/[/}", 1, "", "zsh:1: bad pattern: a[c\n"),
    ("x=abc; echo ${x:s/b/]/}", 0, "a]c\n", ""),
    ("x=abc; y=V; echo ${(e):-'${x:s/b/$y/}'} \"${(e):-'${x:s/b/$y/}'}\"", 0, "a 'a'\n", ""),
    (": > azc; x=abc; setopt nullglob; echo q${x:s/b/*/} r", 0, "r\n", ""),
    (": > azc; x=abc; setopt shwordsplit; echo ${x:s/b/*/}", 0, "azc\n", ""),
    ("setopt extendedglob; echo a~Z", 0, "a~Z\n", ""),
    ("setopt extendedglob; : > a; echo a~Z a~a", 0, "a~Z a~a\n", ""),
    ("setopt extendedglob; echo a~Z*", 1, "", "zsh:1: no matches found: a~Z*\n"),
    ("setopt extendedglob; echo a~b/c x~", 0, "a~b/c x~\n", ""),
];

/// The status of a trap function counts after `return` alone.
#[rustfmt::skip]
const TRAPS: &[Case] = &[
    ("TRAPUSR1() { nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch; }\nkill -USR1 $$; echo x $?\necho b", 0, "x 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { false }\nkill -USR1 $$\necho a $?", 0, "a 0\n", ""),
    ("TRAPUSR1() { return 3 }\nkill -USR1 $$\necho a $?\necho b", 1, "", ""),
    ("TRAPUSR1() { nosuch; true }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { echo t; nosuch }\nf() { kill -USR1 $$; echo inf $? }\nf\necho a $?", 0, "t\ninf 0\na 0\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { echo ${(X)y@} }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: bad substitution\n"),
    ("TRAPUSR1() { (exit 5) }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", ""),
    ("TRAPUSR1() { fals }\ntrue; kill -USR1 $$; echo $?; echo c\necho b", 0, "0\nc\nb\n", "TRAPUSR1: command not found: fals\n"),
    ("trap 'echo z' ZERR\nTRAPUSR1() { nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch }\nfor i in 1 2; do kill -USR1 $$; echo $i $?; done\necho b", 0, "1 0\n2 0\nb\n", "TRAPUSR1: command not found: nosuch\nTRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch }\nTRAPEXIT() { echo bye $? }\nkill -USR1 $$\necho b", 0, "b\nbye 0\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPEXIT() { nosuch }\necho b", 0, "b\n", "TRAPEXIT: command not found: nosuch\n"),
    ("TRAPZERR() { nosuch }\nfalse\necho b $?", 0, "b 1\n", "TRAPZERR: command not found: nosuch\n"),
    ("TRAPDEBUG() { nosuch }\ntrue\necho b $?", 0, "b 0\n", "TRAPDEBUG: command not found: nosuch\nTRAPDEBUG: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch 2>/dev/null }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", ""),
    ("TRAPUSR1() { x=1 nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { command nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("command_not_found_handler() { echo h $1; return 4 }\nTRAPUSR1() { nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "h nosuch\na 0\nb\n", ""),
    ("TRAPUSR1() { return 3 }\nf() { kill -USR1 $$; echo inf $? }\nf\necho a $?", 1, "", ""),
    ("TRAPUSR1() { return 3 }\n{ kill -USR1 $$; echo in } always { echo al $? }; echo $?", 1, "al 0\n", ""),
    ("TRAPUSR1() { return 3 }\nfor i in 1 2; do kill -USR1 $$; echo $i; done; echo $?", 1, "", ""),
    ("TRAPUSR1() { g() { return 4 }; g }\nkill -USR1 $$; echo $?", 0, "0\n", ""),
    ("TRAPUSR1() { g() { return 4 }; g; return }\nkill -USR1 $$; echo $?", 1, "", ""),
    ("TRAPUSR1() { setopt localoptions errreturn; false; echo n }\nkill -USR1 $$; echo $?", 0, "0\n", ""),
    ("TRAPUSR1() { eval 'return 3' }\nkill -USR1 $$; echo $?", 1, "", ""),
    ("TRAPUSR1() { return 3 }\nTRAPEXIT() { echo bye $? }\nkill -USR1 $$; echo $?", 1, "bye 1\n", ""),
    ("TRAPUSR1() { return 3 }\ntrap 'echo zerr $?' ZERR\nkill -USR1 $$; echo $?", 1, "", ""),
    ("TRAPZERR() { return 3 }\nfalse; echo $?", 3, "", ""),
    ("TRAPEXIT() { return 3 }\necho x", 0, "x\n", ""),
    ("trap 'return 3' USR1\nf() { kill -USR1 $$; echo inf $? }; f; echo $?", 0, "0\n", ""),
    ("TRAPINT() { return 0 }\nkill -INT $$; echo $?\necho next", 0, "0\nnext\n", ""),
    ("TRAPINT() { false }\nkill -INT $$; echo $?\necho next", 0, "0\nnext\n", ""),
    ("setopt errexit\nTRAPUSR1() { nosuch; true }\nkill -USR1 $$; echo $?", 127, "", "TRAPUSR1: command not found: nosuch\n"),
    ("setopt errexit\ntrap 'false' USR1\nkill -USR1 $$; echo $?", 1, "", ""),
    ("setopt errexit\ntrap 'false; true' USR1\nkill -USR1 $$; echo $?", 1, "", ""),
    ("trap 'echo ${(X)y@}; echo t' USR1\nkill -USR1 $$; echo $?\necho n", 0, "0\nn\n", "s:2: bad substitution\n"),
    ("TRAPUSR1() { echo ${(X)y@}; echo t }\nkill -USR1 $$; echo $?\necho n", 0, "0\nn\n", "TRAPUSR1: bad substitution\n"),
    ("TRAPUSR1() { echo ${(X)y@}; echo t }\nf() { kill -USR1 $$; echo $? }; f\necho n", 0, "0\nn\n", "TRAPUSR1: bad substitution\n"),
    ("TRAPUSR1() { readonly r=1; r=2; echo t }\nkill -USR1 $$; echo $?\necho n", 0, "0\nn\n", "TRAPUSR1: read-only variable: r\n"),
    ("TRAPUSR1() { exit 3 }\nkill -USR1 $$; echo $?\necho n", 3, "", ""),
];

/// The same for commands on standard input.
#[rustfmt::skip]
const TRAPS_STDIN: &[Case] = &[
    ("TRAPUSR1() { nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch; }\nkill -USR1 $$; echo x $?\necho b", 0, "x 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { false }\nkill -USR1 $$\necho a $?", 0, "a 0\n", ""),
    ("TRAPUSR1() { return 3 }\nkill -USR1 $$\necho a $?\necho b", 1, "", ""),
    ("TRAPUSR1() { nosuch; true }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { echo t; nosuch }\nf() { kill -USR1 $$; echo inf $? }\nf\necho a $?", 0, "t\ninf 0\na 0\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { echo ${(X)y@} }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: bad substitution\n"),
    ("TRAPUSR1() { (exit 5) }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", ""),
    ("TRAPUSR1() { fals }\ntrue; kill -USR1 $$; echo $?; echo c\necho b", 0, "0\nc\nb\n", "TRAPUSR1: command not found: fals\n"),
    ("trap 'echo z' ZERR\nTRAPUSR1() { nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch }\nfor i in 1 2; do kill -USR1 $$; echo $i $?; done\necho b", 0, "1 0\n2 0\nb\n", "TRAPUSR1: command not found: nosuch\nTRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch }\nTRAPEXIT() { echo bye $? }\nkill -USR1 $$\necho b", 0, "b\nbye 0\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPEXIT() { nosuch }\necho b", 0, "b\n", "TRAPEXIT: command not found: nosuch\n"),
    ("TRAPZERR() { nosuch }\nfalse\necho b $?", 0, "b 1\n", "TRAPZERR: command not found: nosuch\n"),
    ("TRAPDEBUG() { nosuch }\ntrue\necho b $?", 0, "b 0\n", "TRAPDEBUG: command not found: nosuch\nTRAPDEBUG: command not found: nosuch\n"),
    ("TRAPUSR1() { nosuch 2>/dev/null }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", ""),
    ("TRAPUSR1() { x=1 nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("TRAPUSR1() { command nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "a 0\nb\n", "TRAPUSR1: command not found: nosuch\n"),
    ("command_not_found_handler() { echo h $1; return 4 }\nTRAPUSR1() { nosuch }\nkill -USR1 $$\necho a $?\necho b", 0, "h nosuch\na 0\nb\n", ""),
    ("setopt errexit\nTRAPUSR1() { nosuch; true }\nkill -USR1 $$; echo $?", 127, "", "TRAPUSR1: command not found: nosuch\n"),
    ("setopt errexit\ntrap 'false' USR1\nkill -USR1 $$; echo $?", 1, "", ""),
    ("setopt errexit\ntrap 'false; true' USR1\nkill -USR1 $$; echo $?", 1, "", ""),
    ("trap 'echo ${(X)y@}; echo t' USR1\nkill -USR1 $$; echo $?\necho n", 0, "0\nn\n", "zsh: bad substitution\n"),
    ("TRAPUSR1() { echo ${(X)y@}; echo t }\nkill -USR1 $$; echo $?\necho n", 0, "0\nn\n", "TRAPUSR1: bad substitution\n"),
    ("TRAPUSR1() { echo ${(X)y@}; echo t }\nf() { kill -USR1 $$; echo $? }; f\necho n", 0, "0\nn\n", "TRAPUSR1: bad substitution\n"),
    ("TRAPUSR1() { readonly r=1; r=2; echo t }\nkill -USR1 $$; echo $?\necho n", 0, "0\nn\n", "TRAPUSR1: read-only variable: r\n"),
    ("TRAPUSR1() { exit 3 }\nkill -USR1 $$; echo $?\necho n", 3, "", ""),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Descriptors, Interactive, platform, runtime_from_environment, session};
    use std::{
        fs::File,
        io::{Read, Seek},
        sync::Arc,
    };

    fn evaluate(script: &str, input: Input, option: &str) -> (i32, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s");
        std::fs::write(&path, script).unwrap();
        let mut fds: Descriptors = (0..3)
            .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
            .collect();
        let mut env = platform::Environment::default();
        env.set("ZETA_NO_CACHE", "1".as_ref());
        env.set("TERM", "xterm".as_ref());
        let name = if input == Input::File { "s" } else { "zsh" };
        let mut state = runtime_from_environment(name, dir.path().to_owned(), &[], env);
        if !option.is_empty() {
            state.options.insert(option);
        }
        let run = fds.clone();
        let status = match input {
            Input::String => session::run_command(script, name, &mut state, run),
            Input::Source => session::run_command(SOURCE, name, &mut state, run),
            Input::File => {
                session::run_script_file(File::open(&path).unwrap(), name, &mut state, run)
            }
            Input::Stdin => {
                fds.insert(0, Some(Arc::new(File::open(&path).unwrap())));
                let cwd = dir.path().to_owned();
                let mut session = Interactive::with_io(cwd, fds.clone(), false).unwrap();
                for unset in [opt!("interactive"), opt!("hashdirs")] {
                    session.shell.options.remove_id(unset);
                }
                if !option.is_empty() {
                    session.shell.options.insert(option);
                }
                session.read_script_input().unwrap();
                session.close().unwrap()
            }
        };
        let read = |fd| {
            let mut file = platform::file(&fds, fd).unwrap();
            file.rewind().unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        (status, read(1), read(2))
    }

    fn check(cases: &[Case], input: Input, option: &str) {
        let found = differences(cases, |script| evaluate(script, input, option));
        assert!(
            found.is_empty(),
            "{}/{} differed\n{}",
            found.len(),
            cases.len(),
            found.join("\n")
        );
    }

    #[test]
    fn script_files() {
        check(FILES, Input::File, "");
        check(SHORT_BODIES, Input::File, "");
    }

    #[test]
    fn sourced_files() {
        check(SOURCED, Input::Source, "");
    }

    #[test]
    fn standard_input() {
        check(STDIN, Input::Stdin, "");
    }

    #[test]
    fn command_strings() {
        check(STRINGS, Input::String, "");
    }

    #[test]
    fn verbose_script_files() {
        check(VERBOSE_FILES, Input::File, "verbose");
    }

    #[test]
    fn verbose_standard_input() {
        check(VERBOSE_STDIN, Input::Stdin, "verbose");
    }

    #[test]
    fn verbose_command_strings() {
        check(VERBOSE_STRINGS, Input::String, "verbose");
    }

    #[test]
    fn sh_glob_after_parsing() {
        check(OPTIONS, Input::String, "");
    }

    #[test]
    fn preexec_in_scripts() {
        check(HOOKS, Input::File, "");
    }

    #[test]
    fn invalid_names() {
        check(NAMES, Input::String, "");
    }

    #[test]
    fn odd_subscripts() {
        check(SUBSCRIPTS, Input::String, "");
    }

    #[test]
    fn replacements_that_act_on_the_word() {
        check(MODIFIERS, Input::String, "");
    }

    #[test]
    fn trap_functions() {
        check(TRAPS, Input::File, "");
    }

    #[test]
    fn trap_functions_on_standard_input() {
        check(TRAPS_STDIN, Input::Stdin, "");
    }

    fn check_groups(groups: &[(&[Case], Input)]) {
        let found = groups
            .iter()
            .flat_map(|&(cases, input)| differences(cases, |script| evaluate(script, input, "")))
            .collect::<Vec<_>>();
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    #[test]
    fn trap_returns_substitution_errors_and_noexec() {
        check_groups(TRAPS_AND_NOEXEC);
    }

    #[cfg(unix)]
    #[test]
    fn traps_from_a_subshell_on_unix() {
        check_groups(TRAPS_AND_NOEXEC_UNIX);
    }
}
