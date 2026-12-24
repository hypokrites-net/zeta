//! Snapshots from zsh 5.9.3 and the interface in Doc/Zsh/builtins.yo
//! and Src/builtin.c. Cargo runs the scripts without spawning processes.
//! For an external check:
//!     rustc --edition 2024 zeta-exec/src/tests/builtin_differential.rs -o target/builtin-diff
//! Run target/builtin-diff with ZETA_ORACLE_ZSH pointing to the pinned oracle,
//! or pass the path to the zeta executable as its sole argument.

use std::{fs, path::Path};

const ENV: [(&str, &str); 5] = [
    ("LC_ALL", "C"),
    ("COLUMNS", "80"),
    ("PATH", "lookup"),
    ("FPATH", "."),
    ("ZETA_NO_CACHE", "1"),
];

fn fixture(root: &Path) {
    fs::create_dir_all(root.join("lookup/sub")).unwrap();
    for (file, body) in [
        ("script", "print -r -- \"local:$*\"; return 7\n"),
        ("lookup/script", "print -r -- \"path:$*\"\n"),
        ("lookup/sub/remote", "print -r -- \"remote:$*\"\n"),
        ("loadme", "print -r -- \"loaded:$*\"\n"),
    ] {
        fs::write(root.join(file), body).unwrap();
    }
}

fn compare(release: bool, mut run: impl FnMut(usize, &str) -> (i32, String, String)) -> bool {
    let mut matched = 0;
    let mut fork_matches = 0;
    let rows = CASES
        .iter()
        .map(|&(script, status, stdout, stderr)| (script, (status, stdout, stderr), None))
        .chain(
            FORK_CASES
                .iter()
                .map(|&(script, release, fork)| (script, release, Some(fork))),
        );
    for (index, (script, expected, fork)) in rows.enumerate() {
        let (code, out, err) = run(index, script);
        let actual = (code, out.as_str(), err.as_str());
        if actual == expected {
            matched += 1;
        } else if !release && Some(actual) == fork {
            fork_matches += 1;
            eprintln!("{script}: fork {actual:?}, release {expected:?}");
        } else {
            eprintln!("{script}: got {actual:?}, expected {expected:?}");
        }
    }
    let total = CASES.len() + FORK_CASES.len();
    eprintln!(
        "{matched}/{total} builtin differential cases matched, {fork_matches} fork differences"
    );
    matched + fork_matches == total
}

#[test]
fn builtin_differential() {
    use crate::{platform, runtime_from_environment, tests::eval_in};
    assert!(compare(false, |_, script| {
        let dir = tempfile::tempdir().unwrap();
        fixture(dir.path());
        let mut env = platform::Environment::default();
        for (name, value) in ENV {
            env.set(name, value.as_ref());
        }
        let mut state = runtime_from_environment("zsh", dir.path().into(), &[], env);
        // The standalone driver invokes both shells with -f.
        state.options.insert("norcs");
        let (status, stdout, stderr) = eval_in(script, state);
        (status.last, stdout, stderr)
    }));
}

#[cfg(not(test))]
fn main() {
    use std::{env, process::Command};

    let oracle = env::var_os("ZETA_ORACLE_ZSH");
    let pinned = oracle.is_some();
    let exe = fs::canonicalize(
        oracle
            .or_else(|| env::args_os().nth(1))
            .expect("set ZETA_ORACLE_ZSH or pass the zeta executable"),
    )
    .unwrap();
    if pinned {
        let version = Command::new(&exe).arg("--version").output().unwrap();
        assert!(version.status.success() && version.stdout.starts_with(b"zsh 5.9.3 "));
    }
    let matched = compare(pinned, |index, script| {
        let root = env::temp_dir().join(format!("zeta-builtin-{}-{index}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fixture(&root);
        let output = Command::new(&exe)
            .env_clear()
            .envs(ENV)
            .current_dir(&root)
            .args(["-fc", script, "zsh"])
            .output();
        fs::remove_dir_all(root).unwrap();
        let output = output.unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    });
    if !matched {
        std::process::exit(1);
    }
}

#[rustfmt::skip]
const CASES: &[(&str, i32, &str, &str)] = &[
    // Added in review: a second autoload keeps the style given first.
    ("autoload -k f; autoload -t f; functions f", 0, "f () {\n\t# undefined\n\t# traced\n\tbuiltin autoload -Xtk\n}\n", ""),
    ("autoload -z f; autoload f; functions f", 0, "f () {\n\t# undefined\n\tbuiltin autoload -Xz\n}\n", ""),

    // Output flags and format conversions.
    ("print", 0, "\n", ""),
    ("print -a one two", 0, "one two\n", ""),
    ("print -b '^A'", 0, "\x01\n", ""),
    ("COLUMNS=80; print -c a bb ccc", 0, "a    bb   ccc\n", ""),
    ("print -C 2 a bb ccc dddd", 0, "a   ccc\nbb  dddd\n", ""),
    ("print -D alpha beta", 0, "alpha beta\n", ""),
    ("print -f '<%s>' a b", 0, "<a><b>", ""),
    ("print -i -o b A a B", 0, "A a b B\n", ""),
    ("print -l a b", 0, "a\nb\n", ""),
    ("print -m 'a*' alpha beta", 0, "alpha\n", ""),
    ("print -n text", 0, "text", ""),
    ("print -N a b", 0, "a\0b\0", ""),
    ("print -o b A a", 0, "A a b\n", ""),
    ("print -O b A a", 0, "b a A\n", ""),
    ("print -p data", 1, "", "zsh:print:1: -p: no coprocess\n"),
    ("print -P '100%%'", 0, "100%\n", ""),
    ("print -r '\\t'", 0, "\\t\n", ""),
    ("print -R -n '\\t'", 0, "\\t", ""),
    ("print -R -l '\\t'", 0, "-l \\t\n", ""),
    ("print -s alpha beta", 0, "", ""),
    ("print -S 'alpha beta'", 0, "", ""),
    ("print -u 2 message", 0, "", "message\n"),
    ("print -v result a b; print -r -- \"$result\"", 0, "a b\n", ""),
    ("print -x 4 'a\\tb'", 0, "a\tb\n", ""),
    ("print -X 4 'a\\tb'", 0, "a   b\n", ""),
    ("print -z alpha beta", 0, "", ""),
    ("print -a -C 2 a bb ccc dddd", 0, "a    bb\nccc  dddd\n", ""),
    ("COLUMNS=80; print -c -a a bb ccc dddd", 0, "a     bb    ccc   dddd  \n", ""),
    ("print -r -n '\\t'", 0, "\\t", ""),
    ("print -P -f '%s' '100%%'", 0, "100%", ""),
    ("print -C 2 -f '<%s>' a b", 0, "<a><b>", ""),
    ("print -f '<%s>' -r a b", 0, "<a>", ""),
    ("print -m -f '<%s>' 'a*' ax bx ay", 0, "<ax><ay>", ""),
    ("print -c -s x", 1, "", "zsh:print:1: -c or -C not allowed with -s, -S, or -z\n"),
    ("print -s -z x", 1, "", "zsh:print:1: only one of -s, -S, -v, or -z allowed\n"),
    ("print -p -v result x", 1, "", "zsh:print:1: -p or -u not allowed with -s, -S, -v, or -z\n"),
    ("print -Q nope", 1, "", "zsh:print:1: bad option: -Q\n"),
    ("print -C", 1, "", "zsh:print:1: argument expected: -C\n"),
    ("print -f", 1, "", "zsh:print:1: argument expected: -f\n"),
    ("print -m", 1, "", "zsh:print:1: no pattern specified\n"),
    ("print -u", 1, "", "zsh:print:1: argument expected: -u\n"),
    ("print -v", 1, "", "zsh:print:1: argument expected: -v\n"),
    ("print -S one two", 1, "", "zsh:print:1: option -S takes a single argument\n"),
    ("print -- -n", 0, "-n\n", ""),
    ("print - x", 0, "x\n", ""),
    ("print text 1>&-", 0, "", ""),
    ("print -n '' 1>&-", 0, "", ""),
    ("print -u 9 text 9>&-", 1, "", "zsh:print:1: bad file number: 9\n"),
    ("printf", 1, "", "zsh:printf:1: not enough arguments\n"),
    ("printf -v", 1, "", "zsh:printf:1: argument expected: -v\n"),
    ("printf -v result '<%s>' a b; print -r -- \"$result\"", 0, "<a><b>\n", ""),
    ("typeset -a result; printf -v result '<%s>' a b; print -l -- \"$result[@]\"", 0, "<a>\n<b>\n", ""),
    ("printf -- '-%s' one", 0, "-one", ""),
    ("printf -bad", 0, "-bad", ""),
    ("printf --", 1, "", "zsh:printf:1: not enough arguments\n"),
    ("printf literal surplus", 0, "literal", ""),
    ("printf '<%s:%d>' only", 0, "<only:0>", ""),
    ("printf '%b tail' 'left\\cright' next", 0, "left", ""),
    ("printf '%q|%c|%d|%i|%u|%o|%x|%X' 'a b' word 5 6 7 8 9 10", 0, "a\\ b|w|5|6|7|10|9|A", ""),
    ("printf '%.1e|%.1E|%.1f|%.1g|%.1G|%%' 5 5 5 5 5", 0, "5.0e+00|5.0E+00|5.0|5|5|%", ""),
    ("printf '%2$*1$s' 4 one", 0, " one", ""),
    ("printf 'abc%n:%s' saved ok; print \":$saved\"", 0, "abc:ok:3\n", ""),
    ("printf '%Q' arg", 1, "", "zsh:printf:1: %Q: invalid directive\n"),
    ("printf '%s\\n' hello 1>&-", 0, "", ""),
    ("printf -v result '%s' text 1>&-; print \"$result\"", 0, "text\n", ""),
    ("f() { print -u 2 arg; printf '<%s>' \"$@\" }; f a b", 0, "<a><b>", "arg\n"),
    ("f() { emulate -L sh; print -r -- '\\t'; printf '<%s>' a b }; f", 0, "\\t\n<a><b>", ""),
    ("f() { emulate -L ksh; print -l a b; printf '<%s>' a b }; f", 0, "a\nb\n<a><b>", ""),
    // Source and function table.
    (".", 1, "", "zsh:.:1: not enough arguments\n"),
    ("source", 1, "", "zsh:source:1: not enough arguments\n"),
    (". -- ./script a b", 7, "local:a b\n", ""),
    ("source -- ./script a b", 7, "local:a b\n", ""),
    (". ./script a b", 7, "local:a b\n", ""),
    ("source ./script a b c", 7, "local:a b c\n", ""),
    ("set -- old; . ./script; print \"$?\"", 0, "local:old\n7\n", ""),
    ("set -- old; . ./script a b; print \"$?:$*\"", 0, "local:a b\n7:old\n", ""),
    ("PATH=lookup; . script", 0, "path:\n", ""),
    ("PATH=lookup; source script", 7, "local:\n", ""),
    ("PATH=lookup; setopt pathdirs; . sub/remote a", 0, "remote:a\n", ""),
    ("f() { . ./script \"$@\"; }; f inside", 7, "local:inside\n", ""),
    ("f() { emulate -L sh; . ./script local; }; f", 7, "local:local\n", ""),
    ("f() { emulate -L ksh; source ./script local; }; f", 7, "local:local\n", ""),
    ("functions", 0, "", ""),
    ("functions absent", 1, "", ""),
    ("functions -Q", 1, "", "zsh:functions:1: bad option: -Q\n"),
    ("functions -x", 1, "", "zsh:functions:1: argument expected: -x\n"),
    ("functions -x nope", 1, "", "zsh:functions:1: number expected after -x\n"),
    ("functions -x 0", 0, "", ""),
    ("f() { print one; print two }; functions -x 2 f", 0, "f () {\n  print one\n  print two\n}\n", ""),
    ("f() { : }; functions -x0 f", 0, "f () {\n:\n}\n", ""),
    ("f() { : }; functions -- f", 0, "f () {\n\t:\n}\n", ""),
    ("f() { : }; functions + f", 0, "f\n", ""),
    ("f() { : }; functions +f f", 1, "", "zsh:functions:1: bad option: +f\n"),
    ("f() { : }; functions +t f; functions +t", 0, "", ""),
    ("f() { : }; functions -t f; functions -t", 0, "f () {\n\t# traced\n\t:\n}\n", ""),
    ("f() { : }; functions -T f; functions -T", 0, "f () {\n\t# traced\n\t:\n}\n", ""),
    ("f() { : }; functions -W f; functions -W", 0, "f () {\n\t:\n}\n", ""),
    ("f() { : }; functions -tT f; functions +tT", 0, "f\n", ""),
    ("f() { : }; functions -m 'f*'", 0, "f () {\n\t:\n}\n", ""),
    ("f() { : }; functions +m 'f*'", 0, "f () {\n\t:\n}\n", ""),
    ("f() { : }; functions -mt 'f*'; functions +t", 0, "f\n", ""),
    ("f() { : }; functions -m 'absent*'", 0, "", ""),
    ("functions -c", 1, "", "zsh:functions:1: -c: requires two arguments\n"),
    ("functions -c a", 1, "", "zsh:functions:1: -c: requires two arguments\n"),
    ("functions -c a b c", 1, "", "zsh:functions:1: -c: requires two arguments\n"),
    ("functions -c absent target", 1, "", "zsh:functions:1: no such function: absent\n"),
    ("f() { print payload; }; functions -c f g; g", 0, "payload\n", ""),
    ("f() { : }; g() { : }; functions -c f g", 0, "", ""),
    ("f() { : }; functions f 1>&-", 0, "", ""),
    ("functions -M", 0, "", ""),
    ("functions -M sum 0 2 handler; functions -M", 0, "functions -M sum 0 2 handler\n", ""),
    ("functions -Ms label 1 1 handler; functions -M", 0, "functions -Ms label 1 1 handler\n", ""),
    ("functions -M sum 0 2; functions +M sum; functions -M", 0, "", ""),
    ("functions +M missing", 0, "", ""),
    ("functions -Ms label 2 1", 1, "", "zsh:functions:1: -Ms: must take a single string argument\n"),
    ("functions -M strange 0 1 h extra", 1, "", "zsh:functions:1: -M: too many arguments\n"),
    ("functions -u loadme; functions +u", 1, "", "zsh:functions:1: invalid option(s)\n"),
    ("functions -U loadme; functions -u", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -XU\n}\n", ""),
    ("functions -k -u loadme; functions -u", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -Xk\n}\n", ""),
    ("functions -z -u loadme; functions -u", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -Xz\n}\n", ""),
    ("functions -s loadme", 1, "", ""),
    ("autoload", 0, "", ""),
    ("autoload -Q", 1, "", "zsh:autoload:1: bad option: -Q\n"),
    ("autoload -- loadme; autoload", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -X\n}\n", ""),
    ("autoload -U loadme; autoload", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -XU\n}\n", ""),
    ("autoload -z loadme; autoload", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -Xz\n}\n", ""),
    ("autoload -k loadme; autoload", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -Xk\n}\n", ""),
    ("autoload -t loadme; autoload", 0, "loadme () {\n\t# undefined\n\t# traced\n\tbuiltin autoload -Xt\n}\n", ""),
    ("autoload -T loadme; autoload", 0, "loadme () {\n\t# undefined\n\t# traced\n\tbuiltin autoload -XT\n}\n", ""),
    ("autoload -W loadme; autoload", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -X\n}\n", ""),
    ("autoload -d loadme; autoload", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -Xc\n}\n", ""),
    ("autoload -r absent; autoload", 0, "absent () {\n\t# undefined\n\tbuiltin autoload -X\n}\n", ""),
    ("autoload -R absent; print unreachable", 1, "", "zsh:1: absent: function definition file not found\n"),
    ("autoload -r loadme; loadme arg", 0, "loaded:arg\n", ""),
    ("autoload -R loadme; loadme arg", 0, "loaded:arg\n", ""),
    ("autoload -X", 1, "", "zsh:autoload:1: bad autoload\n"),
    ("autoload +X", 0, "", ""),
    ("autoload +X loadme; loadme arg", 0, "loaded:arg\n", ""),
    ("autoload +X absent; autoload", 0, "absent () {\n\t# undefined\n\tbuiltin autoload -X\n}\n", "zsh:1: absent: function definition file not found\n"),
    ("autoload -w missing.zwc", 1, "", "zsh:autoload:1: can't open zwc file: missing.zwc\n"),
    ("autoload -m 'load*'", 0, "", ""),
    ("autoload loadme; autoload -m 'load*'; loadme arg", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -X\n}\nloaded:arg\n", ""),
    ("autoload -Uz +X loadme; loadme arg", 0, "loaded:arg\n", ""),
    ("autoload -Uz", 0, "", ""),
    ("loadme() { autoload -X; }; loadme arg", 0, "loaded:arg\n", ""),
    ("loadme() { autoload -X lookup/..; }; loadme arg", 0, "loaded:arg\n", ""),
    ("loadme() { autoload -X a b; }; loadme arg", 1, "", "loadme:autoload: -X: too many arguments\n"),
    ("f() { emulate -L sh; autoload -Uz loadme; loadme arg }; f", 0, "loaded:arg\n", ""),
    ("f() { emulate -L ksh; autoload -Uz loadme; loadme arg }; f", 0, "loaded:arg\n", ""),
    ("unfunction", 1, "", "zsh:unfunction:1: not enough arguments\n"),
    ("unfunction -Q", 1, "", "zsh:unfunction:1: bad option: -Q\n"),
    ("unfunction absent", 1, "", "zsh:unfunction:1: no such hash table element: absent\n"),
    ("unfunction --", 1, "", "zsh:unfunction:1: not enough arguments\n"),
    ("f() { : }; unfunction -- f; functions f", 1, "", ""),
    ("f() { : }; unfunction f absent", 1, "", "zsh:unfunction:1: no such hash table element: absent\n"),
    ("f() { : }; g() { : }; unfunction -m '[fg]'; functions", 0, "", ""),
    ("unfunction -m 'absent*'", 1, "", ""),
    ("f() { : }; unfunction f 1>&-", 0, "", ""),
    // Condition and arithmetic operand rules.
    ("test", 1, "", ""),
    ("test -Q", 0, "", ""),
    ("test --", 0, "", ""),
    ("test -- x", 2, "", "zsh:test:1: unknown condition: --\n"),
    ("test -Q x", 2, "", "zsh:test:1: unknown condition: -Q\n"),
    ("test -z ''", 0, "", ""),
    ("test -n ''", 1, "", ""),
    ("test ! ''", 0, "", ""),
    ("test '!'", 0, "", ""),
    ("test x y z", 2, "", "zsh:1: condition expected: y\n"),
    ("test x = x", 0, "", ""),
    ("test x == y", 1, "", "zsh:1: = not found\n"),
    ("test x != y", 0, "", ""),
    ("test 010 -eq 10", 0, "", ""),
    ("test 2 -ne 3", 0, "", ""),
    ("test 2 -lt 3", 0, "", ""),
    ("test 2 -le 2", 0, "", ""),
    ("test 2 -gt 1", 0, "", ""),
    ("test 2 -ge 2", 0, "", ""),
    ("test x -eq 0", 2, "", "zsh:test:1: integer expression expected: x\n"),
    ("test 1 -eq", 2, "", "zsh:1: parse error: condition expected: 1\n"),
    ("test x -a y", 0, "", ""),
    ("test '' -o x", 0, "", ""),
    ("test '(' x ')'", 0, "", ""),
    ("test '(' x", 2, "", "zsh:test:1: argument expected\n"),
    ("test '!' x = x", 1, "", ""),
    ("test -a script", 2, "", "zsh:test:1: too many arguments\n"),
    ("test -b script", 1, "", ""),
    ("test -c script", 1, "", ""),
    ("test -d lookup", 0, "", ""),
    ("test -e script", 0, "", ""),
    ("test -f script", 0, "", ""),
    ("test -g script", 1, "", ""),
    ("test -h script", 1, "", ""),
    ("test -k script", 1, "", ""),
    ("test -L script", 1, "", ""),
    ("test -N absent", 1, "", ""),
    ("test -o nomatch", 2, "", "zsh:test:1: too many arguments\n"),
    ("test -O absent", 1, "", ""),
    ("test -G absent", 1, "", ""),
    ("test -p script", 1, "", ""),
    ("test -r script", 0, "", ""),
    ("test -S script", 1, "", ""),
    ("test -s script", 0, "", ""),
    ("test -t 1", 1, "", ""),
    ("test -t", 1, "", ""),
    ("test -u script", 1, "", ""),
    ("unset probe; test -v probe", 1, "", ""),
    ("probe=; test -v probe", 0, "", ""),
    ("test -w absent", 1, "", ""),
    ("test -x absent", 1, "", ""),
    ("test script -ef ./script", 0, "", ""),
    ("test script -nt absent", 1, "", ""),
    ("test absent -ot script", 1, "", ""),
    ("[ ]", 1, "", ""),
    ("[ x ]", 0, "", ""),
    ("[ x", 2, "", "zsh:[:1: ']' expected\n"),
    ("[ -- ]", 0, "", ""),
    ("[ -Q x ]", 2, "", "zsh:[:1: unknown condition: -Q\n"),
    ("[ a = a ] 1>&-", 0, "", ""),
    ("f() { test x = y; }; f", 1, "", ""),
    ("f() { emulate -L sh; [ 010 -eq 10 ]; }; f", 0, "", ""),
    ("f() { emulate -L ksh; test x -a y; }; f", 0, "", ""),
    ("let", 1, "", "zsh:let:1: not enough arguments\n"),
    ("let --", 1, "", "zsh:let:1: not enough arguments\n"),
    ("let -- 0", 1, "", ""),
    ("let -Q", 1, "", ""),
    ("let -1", 0, "", ""),
    ("let '5-5'", 1, "", ""),
    ("let '4+5' 0", 1, "", ""),
    ("let 'n=1' 'n+=4'; print \"$n\"", 0, "5\n", ""),
    ("let '1+1' 1>&-", 0, "", ""),
    ("f() { emulate -L sh; let '1 + 1'; }; f", 0, "", ""),
    ("f() { emulate -L ksh; let '1 - 1'; }; f", 1, "", ""),
    // Options and emulation.
    ("set -- a b; print -l -- \"$@\"", 0, "a\nb\n", ""),
    ("set a b; print -l -- \"$@\"", 0, "a\nb\n", ""),
    ("set 1>&-", 0, "", ""),
    ("set -- a; set --; print \"$#\"", 0, "0\n", ""),
    ("set -- a; set -; print \"$#\"", 0, "0\n", ""),
    ("set -- a; set + 1>&-; print \"$#\"", 0, "0\n", ""),
    ("set -- a; set -b; print \"$#\"", 1, "", "zsh:set:1: bad option: -b\n"),
    ("set -A arr a b; print -l -- \"$arr[@]\"", 0, "a\nb\n", ""),
    ("set -A 1>&-", 0, "", ""),
    ("set -A arr a b; set +A arr x; print -l -- \"$arr[@]\"", 0, "x\nb\n", ""),
    ("set -s z a b; print -l -- \"$@\"", 0, "a\nb\nz\n", ""),
    ("set -As arr z a b; print -l -- \"$arr[@]\"", 0, "\n", ""),
    ("set -A arr z a b; set +As arr y x; print -l -- \"$arr[@]\"", 0, "z\na\nb\n", ""),
    ("set -o globsubst; [[ -o globsubst ]]", 0, "", ""),
    ("set -oglobsubst; [[ -o globsubst ]]", 0, "", ""),
    ("set +o nomatch; [[ -o nomatch ]]", 1, "", ""),
    ("set -Q; print continued", 0, "continued\n", ""),
    ("set -o nosuchoption; print continued", 1, "", "zsh:set:1: no such option: nosuchoption\n"),
    ("set -o >states; read -r first <states; print -r -- \"$first\"", 0, "noaliases             off\n", ""),
    ("set +o >states; read -r first <states; print -r -- \"$first\"", 0, "set +o noaliases\n", ""),
    ("set -o 1>&-", 0, "", ""),
    ("setopt", 0, "nohashdirs\nnorcs\n", ""),
    ("setopt -Q", 0, "", ""),
    ("setopt -o", 1, "", "zsh:setopt:1: string expected after -o\n"),
    ("setopt -- globsubst; [[ -o globsubst ]]", 0, "", ""),
    ("setopt -o globsubst; [[ -o globsubst ]]", 0, "", ""),
    ("setopt -oglobsubst; [[ -o globsubst ]]", 0, "", ""),
    ("setopt no_nomatch; [[ -o nomatch ]]", 1, "", ""),
    ("setopt -m 'globsubst'; [[ -o globsubst ]]", 0, "", ""),
    ("setopt -m 'nosuch*'", 0, "", ""),
    ("setopt -m", 0, "", ""),
    ("setopt -m '['", 1, "", "zsh:setopt:1: bad pattern: [\n"),
    ("setopt -x; :", 0, "", "+zsh:1> :\n"),
    ("setopt nosuchoption globsubst", 1, "", "zsh:setopt:1: no such option: nosuchoption\n"),
    ("setopt 1>&-", 0, "", ""),
    ("unsetopt >states; read -r first <states; print -r -- \"$first\"", 0, "noaliases\n", ""),
    ("unsetopt -Q", 0, "", ""),
    ("unsetopt -o", 1, "", "zsh:unsetopt:1: string expected after -o\n"),
    ("unsetopt -- nomatch; [[ -o nomatch ]]", 1, "", ""),
    ("unsetopt -o nomatch; [[ -o nomatch ]]", 1, "", ""),
    ("unsetopt +o globsubst; [[ -o globsubst ]]", 0, "", ""),
    ("unsetopt +o nomatch; [[ -o nomatch ]]", 0, "", ""),
    ("unsetopt -m 'nomatch'; [[ -o nomatch ]]", 1, "", ""),
    ("unsetopt -m 'nosuch*'", 0, "", ""),
    ("unsetopt -m", 0, "", ""),
    ("unsetopt nosuchoption nomatch", 1, "", "zsh:unsetopt:1: no such option: nosuchoption\n"),
    ("unsetopt 1>&-", 0, "", ""),
    ("emulate", 0, "zsh\n", ""),
    ("emulate --", 0, "zsh\n", ""),
    ("emulate -Q", 1, "", "zsh:emulate:1: bad option: -Q\n"),
    ("emulate -L", 1, "", "zsh:emulate:1: not enough arguments\n"),
    ("emulate -R", 1, "", "zsh:emulate:1: not enough arguments\n"),
    ("emulate -l", 0, "zsh\n", ""),
    ("emulate sh", 0, "", ""),
    ("emulate ksh", 0, "", ""),
    ("emulate csh", 0, "", ""),
    ("emulate zsh", 0, "", ""),
    ("emulate nonsense", 0, "", ""),
    ("emulate zsh extra", 1, "", "zsh:emulate:1: unknown argument extra\n"),
    ("emulate -L zsh -c :", 1, "", "zsh:emulate:1: option -L incompatible with -c\n"),
    ("emulate zsh -c", 1, "", "zsh:emulate:1: string expected after -c\n"),
    ("emulate zsh -c : extra", 1, "", "zsh:emulate:1: unknown argument extra\n"),
    ("emulate -l sh >states; read -r first <states; print -r -- \"$first\"", 0, "aliases\n", ""),
    ("emulate -lR sh >states; read -r first <states; print -r -- \"$first\"", 0, "aliases\n", ""),
    ("emulate -lL sh >states; read -r first <states; print -r -- \"$first\"", 0, "aliases\n", ""),
    ("emulate -LR sh; emulate", 0, "sh\n", ""),
    ("emulate -- ksh; emulate", 0, "ksh\n", ""),
    ("emulate sh -o globsubst; [[ -o globsubst ]]", 0, "", ""),
    ("emulate zsh -oglobsubst; [[ -o globsubst ]]", 0, "", ""),
    ("emulate sh -c 'emulate; false'", 1, "sh\n", ""),
    ("emulate ksh -c 'emulate'; emulate", 0, "ksh\nzsh\n", ""),
    ("emulate sh -c 'f() { emulate; }'; f", 0, "sh\n", ""),
    ("emulate 1>&-", 0, "", ""),
    ("f() { emulate -L sh; set -o globsubst; [[ -o globsubst ]]; }; f", 0, "", ""),
    ("f() { emulate -L ksh; unsetopt globsubst; [[ -o globsubst ]]; }; f", 1, "", ""),
    ("f() { emulate -L sh; emulate; }; f; emulate", 0, "sh\nzsh\n", ""),
    ("f() { emulate -L ksh; emulate; }; f; emulate", 0, "ksh\nzsh\n", ""),
    // Additional documented combinations and option diagnostics.
    ("print -R -e '\\t'", 0, "\t\n", ""),
    ("print -i -O b A a B", 0, "b B A a\n", ""),
    ("print -u2 -n hello", 0, "", "hello"),
    ("printf -v result -- '-%s' word; print -r -- \"$result\"", 0, "-word\n", ""),
    ("printf '<%a|%A>' 1 2", 1, "<", "zsh:printf:1: %a: invalid directive\n"),
    ("f() { : }; functions -c -x2 f g", 1, "", "zsh:functions:1: invalid option(s)\n"),
    ("f() { : }; functions -m '['", 1, "", "zsh:functions:1: bad pattern : [\n"),
    ("f() { : }; functions +W f; functions +W", 0, "", ""),
    ("functions -Ms string; functions -M", 0, "functions -Ms string 1\n", ""),
    ("functions -M a 0; functions -M -m 'a*'", 0, "functions -M a 0 0\n", ""),
    ("functions -M a 0; functions +M -m 'a*'; functions -M", 0, "", ""),
    ("functions -M 0bad", 1, "", "zsh:functions:1: -M 0bad: bad math function name\n"),
    ("functions -M f notanumber", 1, "", "zsh:functions:1: -M: invalid min number of arguments: notanumber\n"),
    ("functions -M f 2 1", 1, "", "zsh:functions:1: -M: invalid max number of arguments: 1\n"),
    ("autoload -kz loadme", 1, "", "zsh:autoload:1: invalid option(s)\n"),
    ("autoload -w", 0, "", ""),
    ("autoload loadme; autoload +X -m 'load*'; functions loadme", 0, "loadme () {\n\tprint -r -- \"loaded:$*\"\n}\n", ""),
    ("autoload loadme; autoload -m -t 'load*'; autoload", 0, "loadme () {\n\t# undefined\n\t# traced\n\tbuiltin autoload -Xt\n}\n", ""),
    ("loadme() { autoload -Xd lookup; }; loadme arg", 0, "loaded:arg\n", ""),
    ("unfunction -m '['", 1, "", "zsh:unfunction:1: bad pattern : [\n"),
    ("unfunction -m", 1, "", "zsh:unfunction:1: not enough arguments\n"),
    ("set +A 1>&-", 0, "", ""),
    ("set +s z a b; print -l -- \"$@\"", 0, "z\nb\na\n", ""),
    ("set -sA arr z a b; print -l -- \"$arr[@]\"", 0, "a\nb\nz\n", ""),
    ("set -A arr -x -- foo; print -l -- \"$arr[@]\"", 0, "-x\n--\nfoo\n", ""),
    ("f() { emulate -L ksh; set -A arr -m -- foo; printf '<%s>' \"$arr\"; }; f", 0, "<foo>", ""),
    ("setopt -m 'GLOB_SUBST'; [[ -o globsubst ]]", 0, "", ""),
    ("setopt -m 'nonomatch'; [[ -o nomatch ]]", 0, "", ""),
    ("setopt +m 'globsubst'; [[ -o globsubst ]]", 0, "", ""),
    ("unsetopt -m 'NO_NO_MATCH'; [[ -o nomatch ]]", 0, "", ""),
    ("emulate -l sh -x", 1, "", "zsh:emulate:1: too many arguments for -l\n"),
    ("emulate sh -c 'print code' -o globsubst", 1, "", "zsh:emulate:1: unknown argument -o\n"),
    ("emulate -R zsh -c 'emulate'", 0, "zsh\n", ""),
    ("emulate zsh -o emacs", 0, "", "zsh:emulate:1: can't change option: emacs\n"),
    ("emulate zsh -R", 0, "", ""),
    ("emulate zsh -v 2>&-", 0, "", ""),
    ("test x '==' x", 0, "", ""),
    ("test -n x y", 2, "", "zsh:test:1: too many arguments\n"),
    ("test -a script -a x", 2, "", "zsh:test:1: too many arguments\n"),
    ("test -o nomatch -a x", 2, "", "zsh:test:1: too many arguments\n"),
    ("f() { test -Q a; }; f", 2, "", "f:test: unknown condition: -Q\n"),
    ("demo_array=(x y); set -A >states; while read -r line; do [[ $line == demo_array=* ]] && print -r -- \"$line\"; done <states; :", 0, "demo_array=( x y )\n", ""),
    ("demo_array=(x y); set +A >states; while read -r line; do [[ $line == demo_array* ]] && print -r -- \"$line\"; done <states; :", 0, "demo_array\n", ""),
    ("demo_scalar='a b'; set >states; while read -r line; do [[ $line == demo_scalar=* ]] && print -r -- \"$line\"; done <states; :", 0, "demo_scalar='a b'\n", ""),
    ("demo_scalar='a b'; set + >states; while read -r line; do [[ $line == demo_scalar* ]] && print -r -- \"$line\"; done <states; :", 0, "demo_scalar\n", ""),
    ("f() { emulate -L ksh; set -A arr -x -- foo; set +x; printf '<%s>' \"$arr\"; }; PS4='trace '; f", 0, "<foo>", "trace set +x\n"),
    ("functions -M sum; functions -M", 0, "functions -M sum\n", ""),
    ("autoload -Uz -d loadme; autoload", 0, "loadme () {\n\t# undefined\n\tbuiltin autoload -XUzc\n}\n", ""),
    ("autoload -r loadme; fpath=(lookup); loadme arg", 0, "loaded:arg\n", ""),
    ("f() { emulate -LR sh; [[ -o xtrace ]] }; functions -t f; PS4='trace '; f", 0, "", "trace emulate -LR sh\ntrace [[ -o xtrace ]]\n"),
    ("f() { emulate -L sh; setopt -b; }; f", 0, "", ""),
];

// Keep the release records intact. A01grammar expects the capitalization
// of zsh's development version, C02cond accepts ordered string comparisons,
// and that version returns status 2 for let evaluation failures.
type Observation = (i32, &'static str, &'static str);

#[rustfmt::skip]
const FORK_CASES: &[(&str, Observation, Observation)] = &[
    ("[ zzd '>' zzb -a e '<' x ]", (2, "", "zsh:1: condition expected: >\n"), (0, "", "")),
    ("[ -o '>' -a ]", (2, "", "zsh:[:1: too many arguments\n"), (0, "", "")),
    (". -Q ./script", (127, "", "zsh:.:1: no such file or directory: -Q\n"), (127, "", "zsh:.:1: No such file or directory: -Q\n")),
    ("source -Q ./script", (127, "", "zsh:source:1: no such file or directory: -Q\n"), (127, "", "zsh:source:1: No such file or directory: -Q\n")),
    ("PATH=lookup; . sub/remote a", (127, "", "zsh:.:1: no such file or directory: sub/remote\n"), (127, "", "zsh:.:1: No such file or directory: sub/remote\n")),
    (". ./absent", (127, "", "zsh:.:1: no such file or directory: ./absent\n"), (127, "", "zsh:.:1: No such file or directory: ./absent\n")),
    ("source absent", (127, "", "zsh:source:1: no such file or directory: absent\n"), (127, "", "zsh:source:1: No such file or directory: absent\n")),
    (". ./script a 1>&-", (7, "", "./script:1: write error: bad file descriptor\n"), (7, "", "./script:1: write error: Bad file descriptor\n")),
    ("let '1/0'", (1, "", "zsh:1: division by zero\n"), (2, "", "zsh:1: division by zero\n")),
    ("let '1+'", (1, "", "zsh:1: bad math expression: operand expected at end of string\n"), (2, "", "zsh:1: bad math expression: operand expected at end of string\n")),
    ("let - 0", (1, "", "zsh:1: bad math expression: operand expected at end of string\n"), (2, "", "zsh:1: bad math expression: operand expected at end of string\n")),
    ("let '1/0' 'n=3'; print \"$?:$n\"", (0, "1:\n", "zsh:1: division by zero\n"), (0, "2:\n", "zsh:1: division by zero\n")),
];
