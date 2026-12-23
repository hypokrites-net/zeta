//! Compound commands, `[[ ]]` and `(( ))` without redirections run in the
//! shell itself and skip what other commands need. These snapshots from zsh
//! 5.9.3 (Src/exec.c, Src/loop.c) hold what must stay: statuses,
//! ERR_EXIT, traps, line numbers, descriptors that `exec` changes, and jumps.
//! To verify the snapshots, compile this file with `rustc --edition=2024`
//! and run it with ZETA_ORACLE_ZSH pointing to the pinned release.

type Case = (&'static str, i32, &'static str, &'static str);

#[cfg(test)]
#[test]
fn commands_in_the_shell_itself_follow_zsh() {
    use super::eval_at;

    let dir = tempfile::tempdir().unwrap();
    compare(|script| {
        let (status, out, err) = eval_at(script, dir.path());
        (status.last, out, err)
    });
}

#[cfg(not(test))]
fn main() {
    use std::{env, process::Command};

    let oracle = env::var_os("ZETA_ORACLE_ZSH").expect("set ZETA_ORACLE_ZSH");
    let version = Command::new(&oracle).arg("--version").output().unwrap();
    assert!(version.status.success() && version.stdout.starts_with(b"zsh 5.9.3 "));
    compare(|script| {
        let output = Command::new(&oracle)
            .args(["-fc", script, "zsh"])
            .env_clear()
            .env("LC_ALL", "C.UTF-8")
            .output()
            .unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    });
    println!("{} cases matched", CASES.len());
}

fn compare(mut run: impl FnMut(&str) -> (i32, String, String)) {
    let differences: Vec<_> = CASES
        .iter()
        .filter_map(|&(script, status, stdout, stderr)| {
            let got = run(script);
            (got != (status, stdout.into(), stderr.into())).then(|| {
                format!("{script}\n  expected {status} {stdout:?} {stderr:?}\n       got {got:?}")
            })
        })
        .collect();
    assert!(
        differences.is_empty(),
        "{}/{} differed\n{}",
        differences.len(),
        CASES.len(),
        differences.join("\n"),
    );
}

#[rustfmt::skip]
const CASES: &[Case] = &[
    ("setopt typesettounset; f() { local -A h; print -r -- $+h; h[k]=v; print -r -- $+h $h[k]; typeset -p h; }; f; typeset -A g; g[a.b]+=v; typeset -p g", 0, "0\n1 v\ntypeset -A h=( [k]=v )\ntypeset -A g=( [a.b]=v )\n", ""),
    ("setopt errexit; { false } || print or; if false; then :; fi; [[ -n \"\" ]] || print cond; (( 0 )) || print math; { [[ -n \"\" ]] } && print no; print before; (( 0 )); print after", 1, "or\ncond\nmath\nbefore\n", ""),
    ("setopt errexit; [[ -n \"\" ]]; print after", 1, "", ""),
    ("setopt errexit; { true; false }; print after", 1, "", ""),
    ("setopt errexit; for i in 1 2; do print $i; [[ $i = 3 ]]; done; print after", 1, "1\n", ""),
    ("setopt errexit; if true; then (( 0 )); fi; print after", 1, "", ""),
    ("f() { setopt localoptions errreturn; { (( 0 )) }; print no; }; f; print -r -- $?; g() { setopt localoptions errreturn; repeat 1 [[ a = b ]]; print no; }; g || print -r -- $?; g; print -r -- $?", 0, "1\n1\n1\n", ""),
    ("TRAPZERR() { print -r -- \"err $?\" }; (( 0 )); [[ a = b ]]; { false }; for i in 1; do (( 0 )); done; ! (( 0 )); (( 0 )) || true; if (( 0 )); then :; fi; case a in (a) false;; esac; { (( 0 )) } 2>&1", 1, "err 1\nerr 1\nerr 1\nerr 1\nerr 1\nerr 1\n", ""),
    ("TRAPDEBUG() { print -r -- \"$ZSH_DEBUG_CMD\" }; (( 1 )); [[ a = a ]]; { : }; for i in 1; do :; done", 0, "(( 1 ))\n[[ a = a ]]\n{\n\t:\n}\n:\nfor i in 1\ndo\n\t:\ndone\n:\n", ""),
    ("print -r -- $LINENO\n(( x = LINENO ))\nprint -r -- $x\n{\n(( x = LINENO ))\n}\nprint -r -- $x\nfor i in 1\ndo (( x = LINENO )); print -r -- $x $LINENO\ndone\n[[ $LINENO = 11 ]] && print yes\n(( 1 / 0 ))\n[[ a -eq 1+ ]]\nif (( 1 / 0 ))\nthen :\nfi\ncase $(( 1 / 0 )) in\n(a) ;;\nesac\nprint -r -- end", 0, "1\n2\n5\n9 9\nyes\n", "zsh:12: division by zero\nzsh:13: bad math expression: operand expected at end of string\n"),
    ("functions -M f; f() { print -r -- in $1; (( $1 )) }; { (( f(1) )); x=$(( f(2) )) } > /dev/null; (( f(3) )); [[ $(( f(4) )) ]]; { (( f(5) )) } >&2; for (( i = f(0); i < f(1); i++ )); do print -r -- $i; done", 0, "in 3\nin 4\nin 0\nin 1\n0\nin 1\n", "in 5\n"),
    ("exec 3>&1; { exec 4>&3; print -u4 four }; print -u4 still; { exec 4>&- }; print -u4 gone; for i in 1; do exec 5>&1; done; print -u5 five; if true; then exec 3>&-; fi; print -u3 no; print -r -- $?", 0, "four\nstill\nfive\n1\n", "zsh:print:1: bad file number: 4\nzsh:print:1: bad file number: 3\n"),
    ("{ exec >&2; print -r -- one } 2>&1; print -r -- two; { { print -r -- three >&2 } 2>&1; [[ -n x ]] && print -r -- four } | while read -r l; do print -r -- \"<$l>\"; done", 0, "one\ntwo\n<three>\n<four>\n", ""),
    ("f() { { return 3 }; print no; }; f; print -r -- $?; for i in 1 2 3; do { (( i == 2 )) && continue }; print -r -- $i; { (( i == 3 )) && break }; done; g() { { print -r -- in; return 4 } always { print -r -- always $? } }; g; print -r -- $?", 0, "3\n1\n3\nin\nalways 4\n4\n", ""),
    ("trap 'print -r -- exit $?' EXIT; { (( 0 )) }; f() { trap 'print -r -- fexit' EXIT; { : }; print -r -- body; }; f; { exit 6 }; print no", 6, "body\nfexit\nexit 6\n", ""),
    // A math function runs commands before the outer command is done.
    (
        "f() { { :; }; true; }; g() { print g; }; functions -M f; functions -M g; (( f() + g() )) >&2",
        1,
        "",
        "g\n",
    ),
    (
        "f() { { :; }; true; }; functions -M f; printf '%d\\n' 'f()' >&-; print $?",
        0,
        "0\n",
        "",
    ),
];
