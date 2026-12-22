//! File input to zsh 5.9.999.3-test -fn input. All stdout was empty.
//! Empty stderr means success, except "1" marks silent nonzero status.
//! Each diagnostic includes the name and line exactly as printed (minus final LF).
use super::*;
use std::time::Duration;

const CASES: &[(&[u8], &str)] = &[
    (b"if", "input:1: parse error near `if'"),
    (b"if true", "input:1: parse error near `true'"),
    (b"if true;", "input:1: parse error near `;'"),
    (b"if true; then", "input:1: parse error near `then'"),
    (
        b"if true; then\n  echo ok\n",
        "input:3: parse error near `\\n'",
    ),
    (b"if then fi", ""),
    (b"if true; else fi", "input:1: parse error near `else'"),
    (
        b"if false; then :; elif",
        "input:1: parse error near `elif'",
    ),
    (b"if :; then :; else", "input:1: parse error near `else'"),
    (
        b"if :; then :; else :; elif :; fi",
        "input:1: parse error near `elif'",
    ),
    (b"if :; then :; done", "input:1: parse error near `done'"),
    (b"if (true) echo yes", ""),
    (b"if (true) { echo yes }", "input:1: parse error near `}'"),
    (
        b"if (true) { : } else echo no",
        "input:1: parse error near `no'",
    ),
    (b"if [[ x ]] print yes", ""),
    (b"if ; then ; fi", ""),
    (b"then :", "input:1: parse error near `then'"),
    (b"elif :", "input:1: parse error near `elif'"),
    (b"else", "input:1: parse error near `else'"),
    (b"fi", "input:1: parse error near `fi'"),
    (b"while", ""),
    (b"while true", ""),
    (b"while true;", ""),
    (b"while :; do", "input:1: parse error near `do'"),
    (b"while :; do :; fi", "input:1: parse error near `fi'"),
    (b"while do done", ""),
    (b"while (true) print yes", ""),
    (b"until", ""),
    (b"until false; do :\n", "input:2: parse error near `\\n'"),
    (b"until false; done", "input:1: parse error near `done'"),
    (b"do", "input:1: parse error near `do'"),
    (b"done", "input:1: parse error near `done'"),
    (b"repeat", "input:1: parse error near `repeat'"),
    (b"repeat 3", ""),
    (b"repeat 3; do :", "input:1: parse error near `:'"),
    (b"repeat 2 print ok", ""),
    (b"repeat 2 done", "input:1: parse error near `done'"),
    (b"repeat 2 { :", "input:1: parse error near `:'"),
    (b"for", "input:1: parse error near `for'"),
    (b"for 9x in a; do done", "input:1: parse error near `9x'"),
    (b"for x", ""),
    (b"for x in", "input:1: parse error near `in'"),
    (b"for x in a", "input:1: parse error near `a'"),
    (b"for x in a; ", ""),
    (b"for x in a; do", "input:1: parse error near `do'"),
    (b"for x in a do done", "input:1: parse error near `done'"),
    (b"for x (a b", "input:1: parse error near `b'"),
    (b"for x (a b) print $x", ""),
    (b"for x (); do done", "input: parse error near `do'"),
    (b"for x (a b); done", "input:1: parse error near `done'"),
    (b"for x; do echo; end", "input:1: parse error near `end'"),
    (
        b"for ((i=0;i<3)); do done",
        "input:1: parse error near `i<3'",
    ),
    (b"for ((;;)) print ok", ""),
    (b"for ((;;)); do :", "input:1: parse error near `:'"),
    (b"for ((;;;)); do done", ""),
    (b"foreach", "input:1: parse error near `foreach'"),
    (b"foreach x", "input:1: parse error near `x'"),
    (b"foreach x (a b) echo ok", "input:1: parse error near `ok'"),
    (b"foreach x (a b)\n echo ok\nend", ""),
    (b"foreach x (a); do done", ""),
    (b"foreach x (a); done", "input:1: parse error near `done'"),
    (b"end", "input:1: parse error near `end'"),
    (b"select", "input:1: parse error near `select'"),
    (b"select x", ""),
    (b"select x in a; do", "input:1: parse error near `do'"),
    (b"select x (a) echo ok", ""),
    (b"select x in a; done", "input:1: parse error near `done'"),
    (b"case", "input:1: parse error near `case'"),
    (b"case x", "input:1: parse error near `x'"),
    (b"case x in", "input:1: parse error near `in'"),
    (b"case x in esac", ""),
    (b"case x { }", ""),
    (b"case x; in a) :;; esac", ""),
    (b"case x in a", "input:1: parse error near `a'"),
    (b"case x in a echo;;", "input:1: parse error near `echo'"),
    (b"case x in a) echo", "input:1: parse error near `echo'"),
    (b"case x in a) :;;", "input:1: parse error near `;;'"),
    (b"case x in a) :; esac", ""),
    (
        b"case x in a) :; b) :;; esac",
        "input:1: parse error near `)'",
    ),
    (b"case x in (a|b) :;; esac", ""),
    (b"case x in (a :;; esac", "input:1: parse error near `;;'"),
    (b"case x in a|) :;; esac", ""),
    (b"case x in |a) :;; esac", ""),
    (b"case x in a||b) :;; esac", ""),
    (b"case x in ) :;; esac", "input:1: parse error near `)'"),
    (b"case x in () :;; esac", "input:1: parse error near `()'"),
    (b"case x in a) :;& b) :;| esac", ""),
    (b"case x in ;; esac", "input:1: parse error near `;;'"),
    (b"case x in a) :;; } ", ""),
    (b"case x { a) :;; esac", ""),
    (
        b"case x in a) : ;& ;& esac",
        "input:1: parse error near `;&'",
    ),
    (b"esac", "input:1: parse error near `esac'"),
    (b";;", "input:1: parse error near `;;'"),
    (b";&", "input:1: parse error near `;&'"),
    (b";|", "input:1: parse error near `;|'"),
    (b"{", "input:1: parse error near `{'"),
    (b"{ echo hi", "input:1: parse error near `hi'"),
    (b"{ echo; )", "input:1: parse error near `)'"),
    (b"{ : } always", "input:1: parse error near `always'"),
    (b"{ : } always echo", "input:1: parse error near `echo'"),
    (b"{ : } always { :", "input:1: parse error near `:'"),
    (b"always { : }", "input:1: parse error near `}'"),
    (b"}", "input:1: parse error near `}'"),
    (b"(", "input:1: parse error near `('"),
    (b"( echo", "input:1: parse error near `echo'"),
    (b"( echo; }", "input:1: parse error near `}'"),
    (b")", "input:1: parse error near `)'"),
    (b"()", "input: parse error near `()'"),
    (b"() { :", "input:1: parse error near `:'"),
    (b"function", ""),
    (b"function f", ""),
    (b"function f {", "input:1: parse error near `{'"),
    (b"function f() echo hi", ""),
    (b"function f() { echo", "input:1: parse error near `echo'"),
    (b"f()", "input: parse error near `()'"),
    (b"f() echo hi", ""),
    (b"f() {", "input:1: parse error near `{'"),
    (b"time", ""),
    (b"time if", "input:1: parse error near `if'"),
    (b"coproc", ""),
    (b"coproc )", "input:1: parse error near `)'"),
    (b"!", "1"),
    (b"echo |", "input:1: parse error near `|'"),
    (b"echo |&", "input:1: parse error near `|&'"),
    (b"echo &&", ""),
    (b"echo ||", ""),
    (b"echo && then", "input:1: parse error near `then'"),
    (b"echo >", "input:1: parse error near `>'"),
    (b"cat <<", "input:1: parse error near `<<'"),
    (b"cat <<END", ""),
    (b"cat <<END\nhello", ""),
    (b"cat <<END\nhi\n)\n", ""),
    (
        b"cat <<-EOF\n\tone\n\tEOF\n)",
        "input:4: parse error near `)'",
    ),
    (b"cat <<'EOF'\n$(broken\n", ""),
    (b"cat <<EOF\n$(broken\n", "input:3: parse error"),
    (b"cat <<EOF\n$(broken\nEOF\n", "input:4: parse error"),
    (b"cat <<A <<B\na\nA\nb\n", ""),
    (
        b"if :; then cat <<EOF\nhi\nfi\n",
        "input:4: parse error near `\\n'",
    ),
    (b"echo $(", "input:1: parse error near `$('"),
    (b"echo $(echo", "input:1: parse error near `$(echo'"),
    (
        b"echo $(echo $(true)",
        "input:1: parse error near `$(echo $(true)'",
    ),
    (
        b"echo $(if true; then echo)",
        "input:1: parse error near `)'\ninput:1: parse error near `$(if true; then echo...'",
    ),
    (b"echo \"$(echo $(echo))\"", ""),
    (b"echo \"$(echo", "input:1: unmatched \""),
    (
        b"echo $(echo |",
        "input:1: parse error near `|'\ninput:1: parse error near `$(echo |'",
    ),
    (b"echo $(case x in a) :;; esac)", ""),
    (b"echo `abc", "input:1: unmatched `"),
    (b"echo ${x", "input:1: closing brace expected"),
    (b"echo ${x:-$(echo", "input:1: closing brace expected"),
    (b"echo \"${x\"", "input:1: unmatched \""),
    (b"echo $[1+", "input:1: parse error near `$[1+'"),
    (b"echo $((1+", "input:1: parse error near `$((1+'"),
    (b"echo $((1+2)", "input:1: parse error near `$((1+2)'"),
    (b"echo <(echo", "input:1: parse error near `<(echo'"),
    (b"echo >(echo", "input:1: parse error near `>(echo'"),
    (b"((1 +", "input:1: parse error near `1 +'"),
    (b"((1 + 2)", "input:1: parse error near `)'"),
    (b"a=(one two", "input:1: parse error near `two'"),
    (b"echo 'open\n", "input:2: unmatched '"),
    (b"echo \"open", "input:1: unmatched \""),
    (b"[[", "input:1: parse error near `[['"),
    (b"[[ ]]", "input:1: parse error near `]]'"),
    (b"[[ x", "input:1: parse error near `x'"),
    (b"[[ x =", "input:1: parse error: condition expected: x"),
    (b"[[ x == ]]", "input:1: parse error: condition expected: x"),
    (b"[[ a b ]]", "input:1: parse error: condition expected: a"),
    (b"[[ a b c ]]", "input:1: condition expected: b"),
    (b"[[ -n ]]", ""),
    (b"[[ ! ]]", "input:1: parse error near `]]'"),
    (b"[[ x && ]]", "input:1: parse error near `]]'"),
    (b"[[ x || y", "input:1: parse error near `y'"),
    (b"[[ ( x ]]", "input:1: parse error near `]]'"),
    (b"[[ x ) ]]", "input:1: parse error near `)'"),
    (b"[[ a < ]]", "input:1: parse error near `]]'"),
    (
        b"[[ x -eq ]]",
        "input:1: parse error: condition expected: x",
    ),
    (b"[[ x =~ ]]", "input:1: parse error: condition expected: x"),
    (b"[[ x = (a|b) ]]", ""),
    (b"]]", ""),
    (b"echo \0ok", ""),
    (b"\0", ""),
    (b"if\0; then :; fi", "input:1: parse error near `then'"),
    (b"echo \xff", ""),
    (b"echo \xff\n)", "input:2: parse error near `)'"),
    (b"case \xff in \xff) :;; esac", ""),
    (b"echo '\xff", "input:1: unmatched '"),
    (b"echo \0\nfi", "input:2: parse error near `fi'"),
    (b"if\n", "input:2: parse error near `\\n'"),
    (b"for\n", "input:2: parse error near `\\n'"),
    (b"case x in\n a) :;;\n", "input:3: parse error near `\\n'"),
    (b"repeat\n", "input:2: parse error near `\\n'"),
    (b"echo |\n", "input:2: parse error near `\\n'"),
    (b"echo $(echo\n", "input:2: parse error near `$(echo'"),
    (
        b"if true; then :; fi\nelse",
        "input:2: parse error near `else'",
    ),
    (b"echo >\nfoo", "input:2: parse error near `\\n'"),
    (b"if : #foo", "input:1: parse error near `\\n'"),
    (
        b"if :; then echo abcdefghijklmnopqrst",
        "input:1: parse error near `abcdefghijklmnopqrst...'",
    ),
    (b"if (true) { echo yes } else { echo no }", ""),
    (b"if (true) { : }\n", ""),
    (b"for ((x)); do done", "input:1: parse error near `x'"),
    (b"for (()); do done", "input:1: parse error"),
    (b"for ((x;)); do done", "input:1: parse error"),
    (b"for ((x; y )); do done", "input:1: parse error near `y '"),
    (b"for (( i=0", "input:1: parse error near `i=0'"),
    (b"case x in }", ""),
    (b"case x in a) :; }", "input:1: parse error near `}'"),
    (b"case x { a) :; esac", "input:1: parse error near `esac'"),
    (b"case x in a) ;;& esac", "input:1: parse error near `&'"),
    (
        b"case x in a\n) :;; esac",
        "input:2: parse error near `\\n'",
    ),
    (b"f()\n", "input:1: parse error near `\\n'"),
    (b"f() )", "input: parse error near `)'"),
    (
        b"echo $(if)",
        "input:1: parse error near `if'\ninput:1: parse error in command substitution",
    ),
    (b"echo $(echo $(if))", ""),
    (
        b"echo $(echo $(echo",
        "input:1: parse error near `$(echo $(echo'",
    ),
    (
        b"echo $(echo\n  echo ok",
        "input:2: parse error near `$(echo'",
    ),
    (b"echo xyz$(echo", "input:1: parse error near `xyz$(echo'"),
    (
        b"echo $(echo\necho ;;",
        "input:2: parse error near `;;'\ninput:2: parse error near `$(echo'",
    ),
    (
        b"echo $(echo 'foo",
        "input:1: unmatched '\ninput:1: parse error near `$(echo 'foo'",
    ),
    (
        b"echo \"$(echo |",
        "input:1: parse error near `|'\ninput:1: unmatched \"",
    ),
    (b"echo \"$[x", "input:1: unmatched \""),
    (b"cat <<EOF\n$(hi", "input:2: parse error"),
    (b"cat <<EOF\n$[xx\nEOF\n", "input:4: parse error"),
    (b"cat <<EOF\n`hi\nEOF\n", "input:4: parse error"),
    (b"cat <<EOF\n${x\nEOF\n", ""),
    (b"[[ x =\n]]", "input:2: parse error: condition expected: x"),
    (b"[[ a b\nc ]]", "input:2: condition expected: b"),
    (b"[[ a = b c ]]", "input:1: condition expected: a"),
    (
        b"if :; then echo \xff",
        "input:1: parse error near `\\M-^?'",
    ),
    (
        b"if :; then echo a\0b",
        "input:1: parse error near `a\\M-^C b'",
    ),
    (
        b"for \xff in a; do done",
        "input:1: parse error near `\\M-^?'",
    ),
    (
        b"if :; then print \0",
        "input:1: parse error near `\\M-^C '",
    ),
    (b"if (true)", "input:1: parse error near `)'"),
    (b"true || ! true", ""),
    (b"! true &", ""),
    (
        b"echo $(echo $(echo |))",
        "input:1: parse error near `)'\ninput:1: parse error near `$(echo $(echo |))'",
    ),
    (
        b"echo $(foo\nbar |)",
        "input:2: parse error near `)'\ninput:2: parse error near `$(foo'",
    ),
    (
        b"echo $(echo ${x",
        "input:1: closing brace expected\ninput:1: parse error near `$(echo ${x'",
    ),
    (b"for ((x; y; z", "input:1: parse error near `z'"),
    (b"[[ a b c d ]]", "input:1: condition expected: a"),
    (b"if (true) { : } fi", ""),
    (b"if (true) { : } && :", "input:1: parse error near `:'"),
    (b"if (true) { : } else { : }", ""),
    (
        b"cat <<EOF\n$(echo |)\nEOF\n",
        "input:4: parse error near `)'\ninput:4: parse error",
    ),
    (
        b"echo $(echo |)zzz",
        "input:1: parse error near `)'\ninput:1: parse error near `$(echo |)zzz'",
    ),
    (
        b"echo $(if true)",
        "input:1: parse error near `true'\ninput:1: parse error in command substitution",
    ),
    (b"echo $(while)", ""),
    (b"((", "input:1: parse error"),
    (b"if :; then (( x ))", "input:1: parse error near ` x '"),
    (b"for ((i=0;i<3", "input:1: parse error near `i<3'"),
    (b"for ((i=0;", "input:1: parse error near `i=0'"),
    (b"for ((x;y;z)", "input:1: parse error near `z'"),
    (
        b"if :; then echo \x83",
        "input:1: parse error near `\\M-^C\\M-#'",
    ),
    (b"if :; then echo \xc3", "input:1: parse error near `\\M-C'"),
    (b"if :; then echo \x01", "input:1: parse error near `^A'"),
    (b"(if true)", ""),
    (b"if true; then while x; fi", ""),
    (b"if :; then echo \xc3\xa9", "input:1: parse error near `é'"),
    (b"for \xc3\xa9 in a; do done", ""),
    (b"! true; ! false", ""),
    (b"(repeat 3)", ""),
    (
        b"echo $(echo \xff",
        "input:1: parse error near `$(echo \\M-^?'",
    ),
    (b"if :; then :; done foo", "input:1: parse error near `foo'"),
    (b"if :; then :; ;; \nfoo", "input:2: parse error near `foo'"),
    (
        b"echo \"$(if true; then echo)\"",
        "input:1: unmatched \"\ninput:1: unmatched \"",
    ),
    (
        b"echo $(if\n:)",
        "input:2: parse error near `:'\ninput:1: parse error in command substitution",
    ),
    (
        b"echo \"$((1+2)\"",
        "input:1: unmatched \"\ninput:1: unmatched \"",
    ),
    (
        b"if :; then echo \xff\xc3\xa9",
        "input:1: parse error near `\\M-^?\u{e9}'",
    ),
    (
        b"if :; then echo 1234567890123456789\0a",
        "input:1: parse error near `1234567890123456789\\M-^C...'",
    ),
    (
        b"if :; then echo \xc3\xa0",
        "input:1: parse error near `\u{c3}\\M-^@'",
    ),
    (b"echo \"$((1+2\"", "input:1: unmatched \""),
    (
        b"echo $(echo $((1+2",
        "input:1: parse error near `$((1+2'\ninput:1: parse error near `$(echo $((1+2'",
    ),
    (b"for \\\n((i=1; i; i++)); do done", ""),
];

#[test]
fn fork_syntax_checks() {
    for &(bytes, expected) in CASES {
        let source = decode_source(bytes);
        let actual = match parse_noexec(&source) {
            Ok((_, 1)) => "1".into(),
            Ok(_) => String::new(),
            Err(e) => e.diagnostic("input", &source, true),
        };
        assert_eq!(actual, expected, "{bytes:?} ({:?})", &*source);
    }
}

#[test]
fn excessive_unfinished_nesting_is_an_error() {
    for open in [
        "if :; then ",
        "case a in a) ",
        "echo $( ",
        "echo \"$(",
        "echo ${x:-",
        "repeat 1 ",
        "f() ",
        "( ",
    ] {
        let source = open.repeat(MAX_NESTING * 4);
        assert!(parse(&source).unwrap_err().is_nesting_limit(), "{open}");
    }
    for open in ["((", "echo $((", "echo $[", "for (("] {
        let source = format!("{open}{}", "([ ".repeat(MAX_NESTING));
        assert!(parse(&source).unwrap_err().is_nesting_limit(), "{open}");
    }
    let source = format!("[[ {}", "( ! ".repeat(MAX_NESTING));
    assert!(parse(&source).unwrap_err().is_nesting_limit());
}

#[test]
fn shuffled_tokens_finish_without_panicking() {
    let mut tokens: [&[u8]; _] = [
        b"if", b"then", b"fi", b"for", b"in", b"do", b"done", b"(", b")", b"{", b"}", b"[[", b"]]",
        b"!", b";", b";;", b"|", b"&&", b"\n", b"case", b"esac", b"<<", b"EOF", b"\xff", b"\0",
        b"$((", b"$(", b"${", b"'", b"\"", b"x", b"f()", b"=", b"a=(", b"\\", b"repeat",
    ];
    let mut seed = 1681_u32;
    let (done, finished) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        for _ in 0..2048 {
            for i in (1..tokens.len()).rev() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                tokens.swap(i, seed as usize % (i + 1));
            }
            let bytes = tokens.join(&b' ');
            let _ = parse(&decode_source(&bytes));
        }
        done.send(()).unwrap();
    });
    finished.recv_timeout(Duration::from_secs(10)).unwrap();
    worker.join().unwrap();
}
