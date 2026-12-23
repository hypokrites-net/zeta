//! Arithmetic that is evaluated again, with snapshots from zsh 5.9.3
//! (Src/math.c). Zeta keeps the parsed form of an expression, so each case
//! changes something between two evaluations of the same text.
//! To verify the snapshots, compile this file with `rustc --edition=2024`
//! and run it with ZETA_ORACLE_ZSH pointing to the pinned release.

type Case = (&'static str, i32, &'static str, &'static str);

#[cfg(test)]
#[test]
fn repeated_arithmetic_follows_zsh() {
    use super::eval_at;

    let dir = tempfile::tempdir().unwrap();
    compare(|script| {
        let (status, out, err) = eval_at(script, dir.path());
        (status.last, out, err)
    });
}

/// What an assignment does beside giving a value.
#[cfg(test)]
#[test]
fn repeated_assignments_keep_their_side_effects() {
    use super::{eval_in, new_runtime};

    let dir = tempfile::tempdir().unwrap();
    let run = |script: &str, interactive: bool| {
        let mut state = new_runtime("zsh", dir.path().to_owned(), &[]);
        if interactive {
            state.options.insert("interactive");
        }
        let (_, out, err) = eval_in(script, state);
        (out, err)
    };
    // A number is no directory, whatever named the parameter's earlier value.
    for named in [
        "hash -d n=/x; n=1; setopt autonamedirs",
        "setopt autonamedirs; n=/x; unsetopt autonamedirs",
    ] {
        let script = format!(
            "n=0; for k in 1 2 3 4; do (( k == 4 )) && {{ {named} }}; (( n = k )); done; hash -d; print $n"
        );
        assert_eq!(run(&script, true), ("4\n".into(), String::new()), "{named}");
    }
    let (out, err) = run(
        "f() { for k in 1 2 3 4; do (( k == 4 )) && setopt warnnestedvar; (( n = k )); done; }
         n=0; f; print $n",
        false,
    );
    assert_eq!(out, "4\n");
    assert_eq!(
        err.matches("numeric parameter n set in enclosing scope in function f")
            .count(),
        1,
        "{err}"
    );
    // A named reference, which zsh 5.9.3 does not have.
    assert_eq!(
        run(
            "n=1; r=5; for k in 1 2 3 4; do (( k == 3 )) && typeset -n r=n; (( r += k )); done; print $n $r",
            false,
        ),
        ("8 8\n".into(), String::new())
    );
    #[cfg(unix)]
    for exported in ["export n=1", "setopt allexport"] {
        let script = format!(
            "n=0; for k in 1 2 3 4 5; do (( k == 4 )) && {{ {exported} }}; (( n = k )); done; printenv n"
        );
        assert_eq!(run(&script, false).0, "5\n", "{exported}");
    }
}

/// Random expressions, evaluated by the parser alone and with kept trees.
#[cfg(test)]
#[test]
fn kept_trees_agree_with_the_parser() {
    use super::eval_at;
    use crate::arithmetic::without_trees;

    let dir = tempfile::tempdir().unwrap();
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..600 {
        let mut script = String::from(
            "integer i=3 z; s=4; float f=2.5; str=1+2; rec=i+1; typeset -r ro=6
             typeset -i16 b=20; typeset -Z4 pad=7; neg=-5; a=(5 7 2 3+4 -6 1.5)
             typeset -A h; h=(k1 11 1 13 i 14 2 15); set -- 4 5+1 -6
             for k in 1 2 3 4; do\n",
        );
        let change = random.pick(&[
            ":",
            "setopt cprecedences",
            "setopt octalzeroes",
            "setopt forcefloat",
            "setopt ksharrays",
            "setopt nounset",
            "integer s=9",
            "unset i",
            "typeset -Z3 s",
            "a=(9 8 7)",
            "a=5",
            "unset a; typeset -A a; a=(1 5 3 6)",
            "s=1+1",
            "s=-4",
            "i=-2",
            "typeset -r i",
            "set -- 8 9",
            "typeset -F i=1.5",
            "export s=6",
            "s=007",
            "s=99999999999999999999",
            "s=-9223372036854775808",
        ]);
        let when = random.below(3) + 2;
        script.push_str(&format!("(( k == {when} )) && {{ {change} }}\n"));
        for _ in 0..3 {
            let expression = random.expression(3);
            script.push_str(&format!(
                "(( {expression} )); print -r -- $? $i $s $f $b $z $u $a\n"
            ));
        }
        script
            .push_str("(( z = i + s )); print -r -- $(( a[k] - $#a )) $(( $s * $1 + ${#} ))\ndone");
        let ((_, out, err), (_, parsed, errors)) = (
            eval_at(&script, dir.path()),
            without_trees(|| eval_at(&script, dir.path())),
        );
        assert_eq!((out, err), (parsed, errors), "{script}");
    }
    // The depth at which an index in an index ends, and what a function of
    // the script gives when its last expression fails behind an index.
    let nested: String = (44..53)
        .map(|n| {
            let expression = format!("{}1{}", "a[".repeat(n), "]".repeat(n));
            format!("repeat 3 {{ (( {expression} )); print -r -- $?; }}\n")
        })
        .collect();
    for script in [
        &format!("a=(1 2); {nested}"),
        "functions -M f; a=(1 2 3 4); f() { (( a[3] + 1 / 0 )) }
         repeat 3 print -r -- $(( 9 * 1 )) $(( f() ))",
    ] {
        assert_eq!(
            eval_at(script, dir.path()).1,
            without_trees(|| eval_at(script, dir.path())).1,
            "{script}"
        );
    }
}

#[cfg(test)]
struct Random(u64);

#[cfg(test)]
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }
    fn pick(&mut self, from: &[&'static str]) -> &'static str {
        from[self.below(from.len())]
    }
    fn place(&mut self, depth: usize) -> String {
        match self.below(8) {
            0 => format!("a[{}]", self.expression(depth.min(1))),
            1 => format!("h[{}]", self.pick(&["k1", "1", "i", "none"])),
            2 => self.pick(&["a[$i]", "a[$s-2]", "h[$i-1]", "a[-1]"]).into(),
            _ => self
                .pick(&[
                    "i", "s", "f", "u", "str", "rec", "ro", "b", "pad", "neg", "i", "s", "z",
                ])
                .into(),
        }
    }
    fn expression(&mut self, depth: usize) -> String {
        if depth == 0 || self.below(5) == 0 {
            return match self.below(4) {
                0 => self
                    .pick(&[
                        "0",
                        "1",
                        "7",
                        "010",
                        "0x1F",
                        "2#101",
                        "1.5",
                        "1e2",
                        "9223372036854775807",
                    ])
                    .into(),
                1 => self
                    .pick(&[
                        "$i", "${s}", "$1", "$2", "$#a", "$#", "$neg", "$str", "$f", "$pad",
                    ])
                    .into(),
                _ => self.place(depth),
            };
        }
        let left = self.expression(depth - 1);
        let right = self.expression(depth - 1);
        match self.below(10) {
            0 => format!("({left})"),
            1 => format!("{}{left}", self.pick(&["- ", "!", "~", "+ "])),
            2 => format!("{}{}", self.place(1), self.pick(&["++", "--"])),
            3 => format!("{}{}", self.pick(&["++", "--"]), self.place(1)),
            4 => format!("{left} ? {right} : {}", self.place(1)),
            5 | 6 => format!(
                "{} {} {right}",
                self.place(1),
                self.pick(&[
                    "=", "+=", "-=", "*=", "/=", "%=", "&&=", "||=", "^^=", "|=", "<<="
                ])
            ),
            _ => format!(
                "{left} {} {right}",
                self.pick(&[
                    "+", "-", "*", "/", "%", "**", "<<", "&", "|", "^", "&&", "||", "^^", "<",
                    ">=", "==", "!=", ",",
                ])
            ),
        }
    }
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
    ("n=0; for k in 1 2 3 4 5; do (( k == 4 )) && unsetopt cprecedences; (( k == 1 )) && setopt cprecedences; (( n = 2 * 3 ** 2 | 1 + 6 & 4 )); print -r -- $n; done", 0, "22\n22\n22\n58\n58\n", ""),
    ("n=0; for k in 1 2 3 4 5; do (( k == 4 )) && setopt octalzeroes; (( n = 010 + 1 )); print -r -- $n $(( 0x10 + 07 )); done", 0, "11 23\n11 23\n11 23\n9 23\n9 23\n", ""),
    ("o=011; n=0; for k in 1 2 3 4 5; do (( k == 4 )) && setopt octalzeroes; (( n = o + 1 )); print -r -- $n $(( $o + 1 )); done", 0, "12 12\n12 12\n12 12\n10 10\n10 10\n", ""),
    ("a=(4 5 6); i=1; for k in 1 2 3 4 5; do (( k == 4 )) && setopt ksharrays; print -r -- $(( a[i] * 10 )) $(( a[i + 1] )); done", 0, "40 5\n40 5\n40 5\n50 6\n50 6\n", ""),
    ("a=(4 5 6); for k in 1 2 3 4 5; do (( k == 4 )) && setopt ksharrays; print -r -- $(( $#a + 1 )) $(( ${#a} * 2 )); done", 0, "4 6\n4 6\n4 6\n2 2\n2 2\n", ""),
    ("unset u; for k in 1 2 3 4 5; do (( k == 4 )) && setopt nounset; (( u + 1 )); print -r -- $?; done", 0, "0\n0\n0\n2\n2\n", "zsh:1: u: parameter not set\nzsh:1: u: parameter not set\n"),
    ("f() { for k in 1 2 3 4 5; do (( k == 4 )) && { setopt warncreateglobal; unset g }; (( g = k * 2 )); done; }; g=1; f; print -r -- $g", 0, "10\n", "f: numeric parameter g created globally in function f\n"),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && setopt allexport; (( n += 1 )); typeset -p n; print -r -- $n; done", 0, "typeset n=2\n2\ntypeset n=3\n3\ntypeset n=4\n4\nexport n=5\n5\nexport n=6\n6\n", ""),
    ("set -- 7 8; for k in 1 2 3 4 5; do (( k == 4 )) && setopt posixidentifiers; a=(1 2 3); print -r -- $(( $#a + 1 )); done", 1, "4\n4\n4\n", "zsh:1: bad math expression: operator expected at `a + 1 '\n"),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && emulate sh; print -r -- $(( n + 010 )) $(( n / 2 * 2 )); done", 0, "11 0\n11 0\n11 0\n9 0\n9 0\n", ""),
    ("a=(3 4); for k in 1 2 3 4 5; do (( k == 4 )) && emulate ksh; print -r -- $(( a[1] + 1 )); done", 0, "4\n4\n4\n5\n5\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { integer n=5 }; (( n = n * 3 )); typeset -p n; done", 0, "typeset n=3\ntypeset n=9\ntypeset n=27\ntypeset -i n=15\ntypeset -i n=45\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -F 2 n=5 }; (( n += 3 )); typeset -p n; done", 0, "typeset n=4\ntypeset n=7\ntypeset n=10\ntypeset -F n=8.00\ntypeset -F n=11.00\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -E 3 n=5 }; (( n += 3 )); typeset -p n; done", 0, "typeset n=4\ntypeset n=7\ntypeset n=10\ntypeset -E n=8.00e+00\ntypeset -E n=1.10e+01\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -i 16 n=20 }; (( n += 3 )); print -r -- $n; typeset -p n; done", 0, "4\ntypeset n=4\n7\ntypeset n=7\n10\ntypeset n=10\n16#17\ntypeset -i16 n=23\n16#1A\ntypeset -i16 n=26\n", ""),
    ("integer n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset +i n; n=4+4 }; (( n += 3 )); print -r -- $n; typeset -p n; done", 0, "4\ntypeset -i n=4\n7\ntypeset -i n=7\n10\ntypeset -i n=10\n11\ntypeset n=11\n14\ntypeset n=14\n", ""),
    ("integer n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { unset n; n=2 }; (( n = n + 1.75 )); print -r -- $n; typeset -p n; done", 0, "2\ntypeset -i n=2\n3\ntypeset -i n=3\n4\ntypeset -i n=4\n3.75\ntypeset n=3.75\n5.5\ntypeset n=5.5\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -Z 4 n }; (( n = n + 2 )); print -r -- $n; typeset -p n; done", 0, "3\ntypeset n=3\n5\ntypeset n=5\n7\ntypeset n=7\n0009\ntypeset -Z4 n=9\n0011\ntypeset -Z4 n=11\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 3 )) && { unset n; typeset -Z n }; (( n = k * k * k )); print -r -- $n; (( n = 7 )); print -r -- $n; done", 0, "1\n7\n8\n7\n27\n07\n64\n07\n25\n07\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -R 3 n=5 }; (( n = n + 2 )); print -r -- \"<$n>\"; done", 0, "<3>\n<5>\n<7>\n<  7>\n<  9>\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { export n=5 }; (( n = n + 2 )); typeset -p n; done", 0, "typeset n=3\ntypeset n=5\ntypeset n=7\nexport n=7\nexport n=9\n", ""),
    ("export n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset +x n }; (( n = n + 2 )); typeset -p n; done", 0, "export n=3\nexport n=5\nexport n=7\ntypeset n=9\ntypeset n=11\n", ""),
    ("typeset -T NN nn; n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -T n m; n=5 }; (( n = n + 2 )); print -r -- $n $m; done", 0, "3\n5\n7\n7 7\n9 9\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -r n }; (( n = n + 2 )); print -r -- $? $n; done", 0, "0 3\n0 5\n0 7\n2 7\n2 7\n", "zsh:1: read-only variable: n\nzsh:1: read-only variable: n\n"),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { n=(4 5) }; (( n = n + 2 )); typeset -p n; done", 0, "typeset n=3\ntypeset n=5\ntypeset n=7\ntypeset -a n=( 4 5 )\ntypeset -a n=( 4 5 )\n", "zsh:1: bad math expression: operator expected at `5'\nzsh:1: bad math expression: operator expected at `5'\n"),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { typeset -A n; n=(1 5) }; (( n = n + 2 )); print -r -- $n; done", 0, "3\n5\n7\n7\n9\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { unset n }; (( n += 2 )); typeset -p n; done", 0, "typeset n=3\ntypeset n=5\ntypeset n=7\ntypeset -i n=2\ntypeset -i n=4\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { n='1 + 1' }; (( n += 2 )); print -r -- $n; done", 0, "3\n5\n7\n4\n6\n", ""),
    ("n=1; m=3; for k in 1 2 3 4 5; do (( k == 4 )) && { n='m + 1' }; (( n * 2 + 1 )); print -r -- $(( n * 2 + 1 )) $(( $n * 2 + 1 )); done", 0, "3 3\n3 3\n3 3\n9 6\n9 6\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { n=0x1f }; (( n + 1 )); print -r -- $(( n + 1 )) $(( $n + 1 )); done", 0, "2 2\n2 2\n2 2\n32 32\n32 32\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { n=1.5 }; (( n + 1 )); print -r -- $(( n + 1 )) $(( $n + 1 )); done", 0, "2 2\n2 2\n2 2\n2.5 2.5\n2.5 2.5\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { n='' }; (( n + 1 )); print -r -- $(( n + 1 )) $(( $n + 1 )); done", 0, "2 2\n2 2\n2 2\n1 1\n1 1\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && { n=-3 }; (( n + 1 )); print -r -- $(( n - 1 )) $(( 5 - $n )) $(( - $n )); done", 0, "0 4 -1\n0 4 -1\n0 4 -1\n-4 8 3\n-4 8 3\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && n=-3; print -r -- $(( 5-$n )); done", 1, "4\n4\n4\n", "zsh:1: bad math expression: operator expected at `3 '\n"),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && n='2 + 3'; print -r -- $(( $n * 2 )) $(( 2 * $n )); done", 0, "2 2\n2 2\n2 2\n8 7\n8 7\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && n='7, 3'; print -r -- $(( $n + 4 )); done", 0, "5\n5\n5\n7\n7\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && n=9223372036854775807; print -r -- $(( n + 1 )) $(( $n + 1 )); done", 0, "2 2\n2 2\n2 2\n-9223372036854775808 -9223372036854775808\n-9223372036854775808 -9223372036854775808\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( k == 4 )) && n=007; print -r -- $(( n + 1 )) $(( $n + 1 )); done", 0, "2 2\n2 2\n2 2\n8 8\n8 8\n", ""),
    ("f() { local -i n=5; for k in 1 2 3 4 5; do (( k == 3 )) && unset n; print -r -- $(( n + 1 )); (( k == 4 )) && (( n = 8 )); done; print -r -- $n; }; f", 0, "6\n6\n1\n1\n9\n8\n", ""),
    ("f() { local n=5; for k in 1 2 3 4 5; do (( k == 3 )) && unset n; (( n = k )); print -r -- $n; done; }; f; print -r -- ${n-none}", 0, "1\n2\n3\n4\n5\nnone\n", ""),
    ("a=(45 56); for k in 1 2 3 4 5; do (( k == 3 )) && typeset -L 1 a; print -r -- $(( a[1] + 1 )); done", 0, "46\n46\n46\n46\n46\n", ""),
    ("setopt octalzeroes; a=(12 56); for k in 1 2 3 4 5; do (( k == 3 )) && typeset -Z 4 a; print -r -- $(( a[1] + 1 )); done", 0, "13\n13\n13\n13\n13\n", ""),
    ("f() { for k in 1 2 3 4 5; do (( k == 4 )) && set -- -2; print -r -- $(( 3-$1 )) $(( 3 -$1 )); done; }; f 3", 1, "0 0\n0 0\n0 0\n", "f: bad math expression: operator expected at `2 '\n"),
    ("n=5; for k in 1 2 3 4 5; do print -r -- $(( ${n}5 + 1 )) $(( ${n}.5 * 2 )) $(( 1$n )) $(( 0x$n$n )); done", 0, "56 11. 15 85\n56 11. 15 85\n56 11. 15 85\n56 11. 15 85\n56 11. 15 85\n", ""),
    ("n=5; for k in 1 2 3 4 5; do (( k == 3 )) && n='5 + 1'; print -r -- $(( $n * 7 )); done", 0, "35\n35\n12\n12\n12\n", ""),
    ("a=(4 5 6); i=2; for k in 1 2 3 4 5; do (( k == 4 )) && { unset a; typeset -A a; a=(i 7 2 8) }; print -r -- $(( a[i] + 1 )); done", 0, "6\n6\n6\n8\n8\n", ""),
    ("a=(4 5 6); i=2; for k in 1 2 3 4 5; do (( k == 4 )) && { unset a; typeset -A a; a=(i 7 2 8) }; print -r -- $(( a[$i] + 1 )); done", 0, "6\n6\n6\n9\n9\n", ""),
    ("a=(4 5 6); i=2; for k in 1 2 3 4 5; do (( k == 4 )) && { unset a; typeset -A a; a=('2+1' 7 3 8) }; print -r -- $(( a[$i+1] + 1 )); done", 0, "7\n7\n7\n8\n8\n", ""),
    ("a=(4 5 6); for k in 1 2 3 4 5; do print -r -- $(( a[k] )) $(( a[-k] )) $(( a[k - 1] + 1 )); done", 0, "4 6 1\n5 5 5\n6 4 6\n0 0 7\n0 0 1\n", ""),
    ("a=(4 5 6); i=1; for k in 1 2 3 4 5; do (( k == 4 )) && a=314; print -r -- $(( a[i] )); done", 0, "4\n4\n4\n3\n3\n", ""),
    ("a=(4 5 6); i=1; for k in 1 2 3 4 5; do (( k == 4 )) && integer a=314; print -r -- $(( a[i] )); done", 0, "4\n4\n4\n314\n314\n", ""),
    ("a=(4 5 6); i=1; for k in 1 2 3 4 5; do (( k == 4 )) && a=(1+1 i+3 6); print -r -- $(( a[i] * 2 )) $(( a[i + 1] * 2 )); done", 0, "8 10\n8 10\n8 10\n4 8\n4 8\n", ""),
    ("a=(4 5 6); for k in 1 2 3 4 5; do unset i; (( a[i=2] = k )); print -r -- $i $a; done", 0, "2 4 1 6\n2 4 2 6\n2 4 3 6\n2 4 4 6\n2 4 5 6\n", ""),
    ("typeset -Z 3 a; a=(4 5 6); for k in 1 2 3 4 5; do print -r -- $(( a[1] + 1 )); done", 0, "5\n5\n5\n5\n5\n", ""),
    ("b=(1 3); a=(4 5 6); for k in 1 2 3 4 5; do print -r -- $(( a[b[2]] + b[a[1] - 3] )); done", 0, "7\n7\n7\n7\n7\n", ""),
    ("s=4567; for k in 1 2 3 4 5; do print -r -- $(( s[2] + 1 )); done", 0, "6\n6\n6\n6\n6\n", ""),
    ("i=5; for k in 1 2 3 4 5; do print -r -- $(( i++ + ++i )) $i; done", 0, "12 7\n16 9\n20 11\n24 13\n28 15\n", ""),
    ("i=5; for k in 1 2 3 4 5; do print -r -- $(( i-- - --i )) $(( -i++ )) $(( !i )) $(( ~i )); done", 0, "2 -3 0 -5\n2 -2 0 -4\n2 -1 0 -3\n2 0 0 -2\n2 1 1 -1\n", ""),
    ("i=0 j=0; for k in 1 2 3 4 5; do (( i++ && j++ || (j += 10) )); print -r -- $? $i $j; done", 0, "0 1 10\n0 2 11\n0 3 12\n0 4 13\n0 5 14\n", ""),
    ("i=0 j=0; for k in 1 2 3 4 5; do (( k > 3 ? i++ : j++ )); print -r -- $? $i $j; done", 0, "1 0 1\n0 0 2\n0 0 3\n1 1 3\n0 2 3\n", ""),
    ("i=0 j=0; for k in 1 2 3 4 5; do (( k > 3 ? (i += k) : k > 1 ? (j += k) : (j -= 1) )); print -r -- $i $j; done", 0, "0 -1\n0 1\n0 4\n4 4\n9 4\n", ""),
    ("i=3; for k in 1 2 3 4 5; do (( i = i++ + 1 )); print -r -- $i; done", 0, "4\n5\n6\n7\n8\n", ""),
    ("i=1 j=1; for k in 1 2 3 4 5; do (( i = j = i + j )); print -r -- $i $j; done", 0, "2 2\n4 4\n8 8\n16 16\n32 32\n", ""),
    ("i=1; for k in 1 2 3 4 5; do (( i <<= 3, i |= k, i %= 1000, i ^= 5, i &= 0xff )); print -r -- $i; done", 0, "12\n103\n62\n241\n160\n", ""),
    ("i=2; for k in 1 2 3 4 5; do (( i **= 2 )); (( i %= 1009 )); print -r -- $i $(( 2 ** 3 ** 2 )) $(( -2 ** 2 )) $(( 2 ** -1 )); done", 0, "4 512 4 0.5\n16 512 4 0.5\n256 512 4 0.5\n960 512 4 0.5\n383 512 4 0.5\n", ""),
    ("for k in 1 2 3 4 5; do (( k - 3 )); print -r -- $? $(( 6 / (k - 6) )) $(( 6 % (k - 6) )) $(( -7 / 2 )) $(( -7 % 3 )); done", 0, "0 -1 1 -3 -1\n0 -1 2 -3 -1\n1 -2 0 -3 -1\n0 -3 0 -3 -1\n0 -6 0 -3 -1\n", ""),
    ("for k in 1 2 3 4 5; do (( 10 / (3 - k) )); print -r -- $?; done", 0, "0\n0\n2\n0\n0\n", "zsh:1: division by zero\n"),
    ("for k in 1 2 3 4 5; do (( x = 10 % (3 - k) )); print -r -- $? $x; done", 0, "1 0\n1 0\n2 0\n1 0\n1 0\n", "zsh:1: division by zero\n"),
    ("f=1.5; for k in 1 2 3 4 5; do (( f = f * 2 + k )); print -r -- $f; done", 0, "4.\n10.\n23.\n50.\n105.\n", ""),
    ("float f=1.5; for k in 1 2 3 4 5; do (( f = f * 2 + k )); (( f -= 1 )); print -r -- $f $(( f > 10 )) $(( f / 0 > 1 )); done", 0, "3.000000000e+00 0 1\n7.000000000e+00 0 1\n1.600000000e+01 1 1\n3.500000000e+01 1 1\n7.400000000e+01 1 1\n", ""),
    ("i=1; for k in 1 2 3 4 5; do (( i, i + 1, 0 )); print -r -- $? $(( i, k )); done", 0, "1 1\n1 2\n1 3\n1 4\n1 5\n", ""),
    ("for k in 1 2 3 4 5; do print -r -- $(( ( k + 1 ) * ( k - 1 ) )) $(( k == 3 )) $(( k != 3 )) $(( k <= 3 )) $(( k ^ 3 )) $(( k ^^ 1 )); done", 0, "0 0 1 1 2 0\n3 0 1 1 1 0\n8 1 0 1 0 0\n15 0 1 0 7 0\n24 0 1 0 6 0\n", ""),
    ("f() { for k in 1 2 3 4 5; do print -r -- $(( $# * 2 )) $(( $1 + ${2} )) $(( ARGC + 1 )); shift; done; }; f 3 4 5 6 7 8 9", 0, "14 7 8\n12 9 7\n10 11 6\n8 13 5\n6 15 4\n", ""),
    ("f() { for k in 1 2 3 4 5; do (( k == 4 )) && set -- -2 '1 + 1'; print -r -- $(( 3 * $1 )) $(( 3 * $2 )) $(( 3 - $1 )); done; }; f 3 4", 0, "9 12 0\n9 12 0\n9 12 0\n-6 4 5\n-6 4 5\n", ""),
    ("for k in 1 2 3 4 5; do (( k == 3 )); print -r -- $(( ? )) $(( LINENO * 0 + 1 )); done", 0, "1 1\n1 1\n0 1\n1 1\n1 1\n", ""),
    ("SECONDS=5; for k in 1 2 3 4 5; do (( SECONDS = k )); print -r -- $(( SECONDS + 1 )); done", 0, "2\n3\n4\n5\n6\n", ""),
    ("RANDOM=3; for k in 1 2 3; do (( RANDOM = 5 )); a+=( $(( RANDOM + 0 )) ); done; print -r -- $(( a[1] == a[2] )) $(( a[2] == a[3] ))", 0, "1 1\n", ""),
    ("UID0=$UID; for k in 1 2 3 4 5; do (( UID == UID0 )); print -r -- $?; done", 0, "0\n0\n0\n0\n0\n", ""),
    ("n=1; f() { local n=10; g; }; g() { (( n += 1 )); }; for k in 1 2 3 4 5; do f; g; print -r -- $n; done", 0, "2\n3\n4\n5\n6\n", ""),
    ("n=1; f() { local n=10; (( n += 1 )); print -r -- $n; }; for k in 1 2 3 4 5; do (( n += 1 )); f; print -r -- $n; done", 0, "11\n2\n11\n3\n11\n4\n11\n5\n11\n6\n", ""),
    ("n=1; f() { local -F n=10; (( n += 1 )); print -r -- $n; }; for k in 1 2 3 4 5; do (( n += 1 )); f; print -r -- $n; done", 0, "11.0000000000\n2\n11.0000000000\n3\n11.0000000000\n4\n11.0000000000\n5\n11.0000000000\n6\n", ""),
    ("n=1; for k in 1 2 3 4 5; do (( n += 1 )); ( (( n += 1 )); print -r -- $n ); print -r -- $n $( (( n += 1 )); print -r -- $n ); done", 0, "3\n2 3\n4\n3 4\n5\n4 5\n6\n5 6\n7\n6 7\n", ""),
    ("n=1; f() { (( $1 <= 0 )) && return; (( n += $1 )); f $(( $1 - 1 )); (( n *= 2 )); }; f 6; print -r -- $n", 0, "1408\n", ""),
    ("zmodload zsh/mathfunc; sq() { (( $1 * $1 )); }; functions -M sq 1; n=2; for k in 1 2 3 4 5; do (( k == 4 )) && { functions +M sq; sq=5 }; print -r -- $(( sq(n) + n )) $(( int(k * 1.5) )); done", 1, "6 1\n6 3\n6 4\n", "zsh:1: unknown function: sq\n"),
    ("sq=3; n=2; for k in 1 2 3 4 5; do print -r -- $(( sq + (n) )); done", 0, "5\n5\n5\n5\n5\n", ""),
    ("n='f(1)'; f() { (( c += 1 )); (( $1 + c )); }; functions -M f; c=0; for k in 1 2 3 4 5; do print -r -- $(( n + n )) $c; done", 0, "5 2\n9 4\n13 6\n17 8\n21 10\n", ""),
    ("a='b + 1' b='c * 2' c=3; for k in 1 2 3 4 5; do (( k == 4 )) && c='4 + 1'; print -r -- $(( a * 2 )); done", 0, "14\n14\n14\n22\n22\n", ""),
    ("for k in 1 2 3 4 5; do (( k + )); print -r -- $?; done", 0, "2\n2\n2\n2\n2\n", "zsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\n"),
    ("for k in 1 2 3 4 5; do (( k 1 )); print -r -- $?; done", 0, "2\n2\n2\n2\n2\n", "zsh:1: bad math expression: operator expected at `1 '\nzsh:1: bad math expression: operator expected at `1 '\nzsh:1: bad math expression: operator expected at `1 '\nzsh:1: bad math expression: operator expected at `1 '\nzsh:1: bad math expression: operator expected at `1 '\n"),
    ("for k in 1 2 3 4 5; do (( 1 = k )); print -r -- $?; done", 0, "2\n2\n2\n2\n2\n", "zsh:1: bad math expression: lvalue required\nzsh:1: bad math expression: lvalue required\nzsh:1: bad math expression: lvalue required\nzsh:1: bad math expression: lvalue required\nzsh:1: bad math expression: lvalue required\n"),
    ("for k in 1 2 3 4 5; do let 'x=k' 'y=x+1'; print -r -- $? $x $y; done", 0, "0 1 2\n0 2 3\n0 3 4\n0 4 5\n0 5 6\n", ""),
    ("for k in 1 2 3 4 5; do (( 1 +* 2 )); print -r -- $?; done", 0, "2\n2\n2\n2\n2\n", "zsh:1: bad math expression: operand expected at `* 2 '\nzsh:1: bad math expression: operand expected at `* 2 '\nzsh:1: bad math expression: operand expected at `* 2 '\nzsh:1: bad math expression: operand expected at `* 2 '\nzsh:1: bad math expression: operand expected at `* 2 '\n"),
    ("for k in 1 2 3 4 5; do (( )); print -r -- $?; (( k, )); print -r -- $?; done", 0, "1\n2\n1\n2\n1\n2\n1\n2\n1\n2\n", "zsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\n"),
    ("for k in 1 2 3 4 5; do print -r -- $(( [#16] k + 14 )) $(( [##8] k + 14 )) $(( ##a + k )) $(( #k )); done", 0, "16#F 17 98 49\n16#10 20 99 50\n16#11 21 100 51\n16#12 22 101 52\n16#13 23 102 53\n", ""),
    ("f() { local o=$-; for k in 1 2 3 4 5; do print -r -- $(( $#-1 == ${#o}1 )) $(( $# - 1 )) $(( $#-$1 == ${#o}$1 )) $(( ${#}-1 )) $(( $#*2 )); done; }; f 3 4", 0, "1 1 1 1 22\n1 1 1 1 22\n1 1 1 1 22\n1 1 1 1 22\n1 1 1 1 22\n", ""),
    ("n=2; for k in 1 2 3 4 5; do print -r -- $(( ${n}5 + 1 )) $(( 1$n )) $(( $n$n )) $(( $n.5 )); done", 0, "26 12 22 2.5\n26 12 22 2.5\n26 12 22 2.5\n26 12 22 2.5\n26 12 22 2.5\n", ""),
    ("typeset -aZ 4 a; a=(010 7); setopt octalzeroes; for k in 1 2 3 4 5; do print -r -- $(( a[1] )) $(( a[2] )) $a[2]; done", 0, "8 7 7\n8 7 7\n8 7 7\n8 7 7\n8 7 7\n", ""),
    ("typeset -a a; a=(010 7); for k in 1 2 3 4 5; do (( k == 3 )) && typeset -Z 4 a; print -r -- $(( a[1] )) $(( a[2] )) $a[2]; done", 0, "10 7 7\n10 7 7\n10 7 7\n10 7 7\n10 7 7\n", ""),
];
