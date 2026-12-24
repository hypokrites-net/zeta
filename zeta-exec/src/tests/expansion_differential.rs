//! Parameter expansion snapshots from zsh 5.9.3 (Doc/Zsh/expn.yo and Src/subst.c).
//! To verify the snapshots, compile this file with `rustc --edition=2024`
//! and run it with ZETA_ORACLE_ZSH pointing to the pinned release.

#[path = "subscript_cases.rs"]
mod subscript_cases;

#[path = "expansion_operator_cases.rs"]
mod operator_cases;

type Case = (&'static str, i32, &'static str, &'static str);

#[cfg(test)]
#[test]
fn parameter_expansion() {
    check_shell(CASES);
}

#[cfg(test)]
#[test]
fn prompt_format() {
    check_shell(PROMPT_FORMAT);
}

#[cfg(test)]
#[test]
fn word_subscripts() {
    check_shell(WORD_SUBSCRIPTS);
}

#[cfg(test)]
#[test]
fn association_entry_values() {
    check_shell(ASSOCIATION_ENTRY_VALUES);
}

#[cfg(test)]
#[test]
fn subscripts_by_hand() {
    check_shell(subscript_cases::BY_HAND);
}

#[cfg(test)]
#[test]
fn subscripted_values() {
    check_shell(subscript_cases::VALUES);
}

#[cfg(test)]
#[test]
fn subscripts_with_expansion_flags() {
    check_shell(subscript_cases::WITH_EXPANSION_FLAGS);
}

#[cfg(test)]
#[test]
fn changes_through_subscripts() {
    check_shell(subscript_cases::CHANGES);
}

#[cfg(test)]
#[test]
fn counts_types_and_tests_are_values() {
    check_shell(operator_cases::COUNTS);
}

#[cfg(test)]
#[test]
fn empty_values_that_flags_fill() {
    check_shell(operator_cases::EMPTY);
}

#[cfg(test)]
#[test]
fn joined_and_split_words() {
    check_shell(operator_cases::JOINED);
}

#[cfg(test)]
#[test]
fn operators_in_the_order_of_zsh() {
    check_shell(operator_cases::OTHER);
}

#[cfg(test)]
#[test]
fn text_behind_a_mathematics_error() {
    check_shell(operator_cases::EXCERPTS);
}

#[cfg(test)]
fn check_shell(cases: &[Case]) {
    use crate::{Descriptors, platform, run, runtime_from_environment};
    use std::{
        io::{Read, Seek},
        sync::Arc,
    };

    let dir = tempfile::tempdir().unwrap();
    compare(cases.iter(), |script| {
        let mut env = platform::Environment::default();
        env.set("ZETA_NO_CACHE", "1".as_ref());
        env.set("TERM", "xterm".as_ref());
        let mut state = runtime_from_environment("zsh", dir.path().to_owned(), &[], env);
        let fds: Descriptors = (0..3)
            .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
            .collect();
        match zeta_parse::parse(script) {
            Ok(ast) => {
                let status = run(&ast, script, "zsh", &mut state, fds.clone());
                let read = |fd| {
                    let mut file = platform::file(&fds, fd).unwrap();
                    file.rewind().unwrap();
                    let mut bytes = Vec::new();
                    file.read_to_end(&mut bytes).unwrap();
                    bytes
                };
                (status.last, read(1), read(2))
            }
            Err(error) => {
                let line = script[..error.offset]
                    .bytes()
                    .filter(|&b| b == b'\n')
                    .count()
                    + 1;
                (
                    1,
                    Vec::new(),
                    format!("zsh:{line}: {}\n", error.message).into_bytes(),
                )
            }
        }
    });
}

#[cfg(not(test))]
fn main() {
    use std::{env, process::Command};

    let oracle = env::var_os("ZETA_ORACLE_ZSH").expect("set ZETA_ORACLE_ZSH");
    let version = Command::new(&oracle).arg("--version").output().unwrap();
    assert!(version.status.success() && version.stdout.starts_with(b"zsh 5.9.3 "));
    let root = env::temp_dir().join(format!("zeta-expansion-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let groups = [
        CASES,
        PROMPT_FORMAT,
        WORD_SUBSCRIPTS,
        ASSOCIATION_ENTRY_VALUES,
        subscript_cases::BY_HAND,
        subscript_cases::VALUES,
        subscript_cases::WITH_EXPANSION_FLAGS,
        subscript_cases::CHANGES,
        operator_cases::COUNTS,
        operator_cases::EMPTY,
        operator_cases::JOINED,
        operator_cases::OTHER,
        FORK_EXTENSIONS,
    ];
    let result = std::panic::catch_unwind(|| {
        compare(groups.into_iter().flatten(), |script| {
            let output = Command::new(&oracle)
                .args(["-fc", script, "zsh"])
                .current_dir(&root)
                .env_clear()
                .env("LC_ALL", "C.UTF-8")
                .env("TERM", "xterm")
                .output()
                .unwrap();
            (output.status.code().unwrap(), output.stdout, output.stderr)
        });
    });
    std::fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
    println!(
        "{} cases matched",
        groups.iter().map(|cases| cases.len()).sum::<usize>()
    );
}

fn compare<'a>(
    cases: impl IntoIterator<Item = &'a Case>,
    mut run: impl FnMut(&str) -> (i32, Vec<u8>, Vec<u8>),
) {
    let mut differences = Vec::new();
    let mut total = 0;
    for &(script, status, stdout, stderr) in cases {
        total += 1;
        let (actual, out, err) = run(script);
        if (actual, out.as_slice(), err.as_slice())
            != (status, stdout.as_bytes(), stderr.as_bytes())
        {
            differences.push(format!(
                "{} {script}\n  expected {status} {stdout:?} {stderr:?}\n       got {actual} {:?} {:?}",
                total,
                String::from_utf8_lossy(&out),
                String::from_utf8_lossy(&err),
            ));
        }
    }
    assert!(
        differences.is_empty(),
        "{}/{} differed\n{}",
        differences.len(),
        total,
        differences.join("\n"),
    );
}

#[rustfmt::skip]
const CASES: &[Case] = &[
    // Added in review: each word of "${(@e)a}" is expanded as an argument of its own.
    ("a=('$c' z); c=(1 2); print -rl -- \"${(@e)a}\"", 0, "1\n2\nz\n", ""),

    // Individual flags
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(a)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(c)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(i)x}", 0, "<-3>\n<10>\n<2>\n<b>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(n)x}", 0, "<-3>\n<2>\n<10>\n<B>\n<b>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(-)x}", 0, "<-3>\n<2>\n<10>\n<B>\n<b>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(o)x}", 0, "<-3>\n<10>\n<2>\n<B>\n<b>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(O)x}", 0, "<two words>\n<b>\n<b>\n<B>\n<2>\n<10>\n<-3>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(u)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(C)x}", 0, "<B>\n<10>\n<2>\n<-3>\n<B>\n<B>\n<Two Words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(L)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<b>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(U)x}", 0, "<B>\n<10>\n<2>\n<-3>\n<B>\n<B>\n<TWO WORDS>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(@)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(j:,:)x}", 0, "<b,10,2,-3,B,b,,two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(F)x}", 0, "<b\n10\n2\n-3\nB\nb\n\ntwo words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(p)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(m)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(~)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(v)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(k)x}", 0, "<b>\n<10>\n<2>\n<-3>\n<B>\n<b>\n<two words>\n", ""),
    ("x=(b 10 2 -3 B b '' 'two words'); printf \"<%s>\\n\" ${(t)x}", 0, "<array>\n", ""),
    ("ref=arr; arr=(red blue); printf \"<%s>\\n\" \"${(P)ref}\"", 0, "<red blue>\n", ""),
    ("ref=65; printf \"<%s>\\n\" \"${(#)ref}\"", 0, "<A>\n", ""),
    ("ref='%? %%'; printf \"<%s>\\n\" \"${(%)ref}\"", 0, "<0 %>\n", ""),
    ("ref=red; printf \"<%s>\\n\" \"${(A)ref}\"", 0, "<red>\n", ""),
    ("ref=red; printf \"<%s>\\n\" \"${(AA)ref}\"", 0, "<red>\n", ""),
    ("ref='a *?[b]'; printf \"<%s>\\n\" \"${(b)ref}\"", 0, "<a \\*\\?\\[b\\]>\n", ""),
    ("HOME=$PWD; ref=$HOME/sub; printf \"<%s>\\n\" \"${(D)ref}\"", 0, "<~/sub>\n", ""),
    ("ref='$((2+3))'; printf \"<%s>\\n\" \"${(e)ref}\"", 0, "<5>\n", ""),
    ("ref=$'a\\nb\\n'; printf \"<%s>\\n\" ${(f)ref}", 0, "<a>\n<b>\n", ""),
    ("ref=$'a\\0b\\0'; printf \"<%s>\\n\" ${(0)ref}", 0, "<a>\n<b>\n", ""),
    ("ref='a\\nb'; printf \"<%s>\\n\" \"${(g:e:)ref}\"", 0, "<a\nb>\n", ""),
    ("ref='a\\142'; printf \"<%s>\\n\" \"${(g:o:)ref}\"", 0, "<ab>\n", ""),
    ("ref='a\\cC'; printf \"<%s>\\n\" \"${(g:c:)ref}\"", 0, "<a\\cC>\n", ""),
    ("ref='a b'; printf \"<%s>\\n\" \"${(q)ref}\"", 0, "<a\\ b>\n", ""),
    ("ref='a b'; printf \"<%s>\\n\" \"${(qq)ref}\"", 0, "<'a b'>\n", ""),
    ("ref='a b'; printf \"<%s>\\n\" \"${(qqq)ref}\"", 0, "<\"a b\">\n", ""),
    ("ref='a b'; printf \"<%s>\\n\" \"${(qqqq)ref}\"", 0, "<$'a b'>\n", ""),
    ("ref='a b'; printf \"<%s>\\n\" \"${(q-)ref}\"", 0, "<'a b'>\n", ""),
    ("ref='a b'; printf \"<%s>\\n\" \"${(q+)ref}\"", 0, "<'a b'>\n", ""),
    ("ref=\"'a b'\" ; printf \"<%s>\\n\" \"${(Q)ref}\"", 0, "<a b>\n", ""),
    ("ref=value; printf \"<%s>\\n\" \"${(X)ref}\"", 0, "<value>\n", ""),
    ("ref=$'a\\tb'; printf \"<%s>\\n\" \"${(V)ref}\"", 0, "<a\\tb>\n", ""),
    ("ref=' a  b '; printf \"<%s>\\n\" \"${(w)#ref}\"", 0, "<2>\n", ""),
    ("ref=' a  b '; printf \"<%s>\\n\" \"${(W)#ref}\"", 0, "<5>\n", ""),
    ("ref=\"a 'b c'\" ; printf \"<%s>\\n\" ${(z)ref}", 0, "<a>\n<'b c'>\n", ""),
    ("ref=$'a # b\\nc'; printf \"<%s>\\n\" ${(Z:c:)ref}", 0, "<a>\n<# b>\n<;>\n<c>\n", ""),
    ("ref=$'a # b\\nc'; printf \"<%s>\\n\" ${(Z:C:)ref}", 0, "<a>\n<;>\n<c>\n", ""),
    ("ref=$'a\\nb'; printf \"<%s>\\n\" ${(Z:n:)ref}", 0, "<a>\n<b>\n", ""),
    ("ref='a,b,,c'; printf \"<%s>\\n\" ${(s:,:)ref}", 0, "<a>\n<b>\n<c>\n", ""),
    ("ref=abc; printf \"<%s>\\n\" \"${(l:5:)ref}\"", 0, "<  abc>\n", ""),
    ("ref=abc; printf \"<%s>\\n\" \"${(r:5:)ref}\"", 0, "<abc  >\n", ""),
    ("ref=aaab; printf \"<%s>\\n\" \"${(*)ref#a#}\"", 0, "<aaab>\n", ""),
    ("printf \"<%s>\\n\" ${(A)x:=a 1 b 2}; print -r -- ${(t)x}", 0, "<a 1 b 2>\narray\n", ""),
    ("printf \"<%s>\\n\" ${(AA)x:=a 1 b 2}; print -r -- ${(t)x}", 1, "", "zsh:1: bad set of key/value pairs for associative array\n"),

    // Rules and option overrides
    ("x=(b10 A10 a2 B2 b1); printf \"<%s>\\n\" ${(in)x} ${(ni)x}", 0, "<a2>\n<A10>\n<b1>\n<B2>\n<b10>\n<a2>\n<A10>\n<b1>\n<B2>\n<b10>\n", ""),
    ("x=(b10 A10 a2 B2 b1); printf \"<%s>\\n\" ${(iO)x} ${(Oi)x}", 0, "<B2>\n<b10>\n<b1>\n<a2>\n<A10>\n<B2>\n<b10>\n<b1>\n<a2>\n<A10>\n", ""),
    ("x=(b10 A10 a2 B2 b1); printf \"<%s>\\n\" ${(Oa)x} ${(aO)x}", 0, "<b1>\n<B2>\n<a2>\n<A10>\n<b10>\n<b1>\n<B2>\n<a2>\n<A10>\n<b10>\n", ""),
    ("x=abc; printf \"<%s>\\n\" ${${(A)x}[1]} \"${${(A)x}[1]}\"", 0, "<abc>\n<abc>\n", ""),
    ("printf \"<%s>\\n\" ${(AA)=m:=key value} ${(t)m} \"${m[key]}\"", 0, "<value>\n<association>\n<value>\n", ""),
    ("HOME=$PWD; x=\"$HOME/a b\"; y=\"a b\"; printf \"<%s>\\n\" \"${(D)x}\" \"${(D)y}\"", 0, "<~/a\\ b>\n<a\\ b>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${x}", 0, "<ab cd>\n<ef>\n<ef>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" pre${x}post", 0, "<preab cd>\n<ef>\n<ef>\n<GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" pre${(@)x}post", 0, "<preab cd>\n<ef>\n<ef>\n<GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(j:,:)x}", 0, "<ab cd,,ef,ef,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(@j:,:)x}", 0, "<ab cd,,ef,ef,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(j:,:)${(@)x}}", 0, "<ab cd,ef,ef,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(s: :)x}", 0, "<ab>\n<cd::ef:ef:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(@s: :)x}", 0, "<ab>\n<cd>\n<ef>\n<ef>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(j:.:s: :)x}", 0, "<ab>\n<cd..ef.ef.GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(s: :j:.:)x}", 0, "<ab>\n<cd..ef.ef.GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(F)x}", 0, "<ab cd\n\nef\nef\nGH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(fF)x}", 0, "<ab cd>\n<ef>\n<ef>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(Ff)x}", 0, "<ab cd>\n<ef>\n<ef>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${${x}[2]}", 0, "<ef>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${${(@)x}[2]}", 0, "<ef>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${${x[1,3]}[2]}", 0, "<ef>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${${(@)x[1,3]}[2]}", 0, "<ef>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${x[1,3][2]}", 0, "<>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(j:,:)${(U)x}}", 0, "<AB CD,EF,EF,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(Uj:,:)x}", 0, "<AB CD,,EF,EF,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(Uu)x}", 0, "<AB CD>\n<EF>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(uU)x}", 0, "<AB CD>\n<EF>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(ou)x}", 0, "<GH>\n<ab cd>\n<ef>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(uo)x}", 0, "<GH>\n<ab cd>\n<ef>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" ${(#)#x}", 0, "<5>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" pre${x}post", 0, "<preab cdpost>\n<prepost>\n<preefpost>\n<preefpost>\n<preGHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" pre${^^x}post", 0, "<preab cd>\n<ef>\n<ef>\n<GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" pre${^x}post", 0, "<preab cdpost>\n<prepost>\n<preefpost>\n<preefpost>\n<preGHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" pre${(@)x}post", 0, "<preab cdpost>\n<prepost>\n<preefpost>\n<preefpost>\n<preGHpost>\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" ${x}", 0, "<ab>\n<>\n<cd>\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" ${=x}", 0, "<ab>\n<>\n<cd>\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" ${==x}", 0, "< ab:: cd >\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" ${${x}[2]}", 0, "<>\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" ${${=x}[2]}", 0, "<>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" ${x}", 0, "<ab>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" ${(@)x}", 0, "<ab>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" ${x[@]}", 0, "<ab>\n<cd>\n<ef>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" ${x[0]}", 0, "<ab>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" ${${x[@]}[1]}", 0, "<cd>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" ${#x}", 0, "<2>\n", ""),
    ("p='a*'; : >aa; : >ab; setopt GLOB_SUBST; printf \"<%s>\\n\" ${p}", 0, "<aa>\n<ab>\n", ""),
    ("p='a*'; : >aa; : >ab; setopt GLOB_SUBST; printf \"<%s>\\n\" ${~p}", 0, "<aa>\n<ab>\n", ""),
    ("p='a*'; : >aa; : >ab; setopt GLOB_SUBST; printf \"<%s>\\n\" ${~~p}", 0, "<a*>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" ${(e)x}", 0, "<a b>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" ${(qe)x}", 0, "<$y>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" ${(eq)x}", 0, "<$y>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" ${(eQ)x}", 0, "<a b>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" ${(eU)x}", 0, "<>\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" ${(e)x}", 0, "<\"a b\">\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" ${(Qe)x}", 0, "<a b>\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" ${(eQ)x}", 0, "<a b>\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" ${(l:8:_:e)x}", 1, "", "zsh:1: error in flags near position 9 in '${(l:8:_:e)x}'\n"),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${x}\"", 0, "<ab cd::ef:ef:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"pre${x}post\"", 0, "<preab cd::ef:ef:GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"pre${(@)x}post\"", 0, "<preab cd>\n<>\n<ef>\n<ef>\n<GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(j:,:)x}\"", 0, "<ab cd,,ef,ef,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(@j:,:)x}\"", 0, "<ab cd,,ef,ef,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(j:,:)${(@)x}}\"", 0, "<ab cd,,ef,ef,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(s: :)x}\"", 0, "<ab>\n<cd::ef:ef:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(@s: :)x}\"", 0, "<ab>\n<cd>\n<>\n<ef>\n<ef>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(j:.:s: :)x}\"", 0, "<ab>\n<cd..ef.ef.GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(s: :j:.:)x}\"", 0, "<ab>\n<cd..ef.ef.GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(F)x}\"", 0, "<ab cd\n\nef\nef\nGH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(fF)x}\"", 0, "<ab cd>\n<ef>\n<ef>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(Ff)x}\"", 0, "<ab cd>\n<ef>\n<ef>\n<GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${${x}[2]}\"", 0, "<b>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${${(@)x}[2]}\"", 0, "<>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${${x[1,3]}[2]}\"", 0, "<b>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${${(@)x[1,3]}[2]}\"", 0, "<>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${x[1,3][2]}\"", 0, "<>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(j:,:)${(U)x}}\"", 0, "<AB CD::EF:EF:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(Uj:,:)x}\"", 0, "<AB CD,,EF,EF,GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(Uu)x}\"", 0, "<AB CD::EF:EF:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(uU)x}\"", 0, "<AB CD::EF:EF:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(ou)x}\"", 0, "<ab cd::ef:ef:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(uo)x}\"", 0, "<ab cd::ef:ef:GH>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; printf \"<%s>\\n\" \"${(#)#x}\"", 0, "<5>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" \"pre${x}post\"", 0, "<preab cd::ef:ef:GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" \"pre${^^x}post\"", 0, "<preab cd::ef:ef:GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" \"pre${^x}post\"", 0, "<preab cd::ef:ef:GHpost>\n", ""),
    ("x=('ab cd' '' ef ef GH); IFS=': '; setopt RC_EXPAND_PARAM; printf \"<%s>\\n\" \"pre${(@)x}post\"", 0, "<preab cdpost>\n<prepost>\n<preefpost>\n<preefpost>\n<preGHpost>\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" \"${x}\"", 0, "< ab:: cd >\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" \"${=x}\"", 0, "<>\n<ab>\n<>\n<cd>\n<>\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" \"${==x}\"", 0, "< ab:: cd >\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" \"${${x}[2]}\"", 0, "<a>\n", ""),
    ("x=' ab:: cd '; IFS=': '; setopt SH_WORD_SPLIT; printf \"<%s>\\n\" \"${${=x}[2]}\"", 0, "<>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" \"${x}\"", 0, "<ab>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" \"${(@)x}\"", 0, "<ab>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" \"${x[@]}\"", 0, "<ab>\n<cd>\n<ef>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" \"${x[0]}\"", 0, "<ab>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" \"${${x[@]}[1]}\"", 0, "<cd>\n", ""),
    ("x=(ab cd ef); setopt KSH_ARRAYS; printf \"<%s>\\n\" \"${#x}\"", 0, "<2>\n", ""),
    ("p='a*'; : >aa; : >ab; setopt GLOB_SUBST; printf \"<%s>\\n\" \"${p}\"", 0, "<a*>\n", ""),
    ("p='a*'; : >aa; : >ab; setopt GLOB_SUBST; printf \"<%s>\\n\" \"${~p}\"", 0, "<a*>\n", ""),
    ("p='a*'; : >aa; : >ab; setopt GLOB_SUBST; printf \"<%s>\\n\" \"${~~p}\"", 0, "<a*>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" \"${(e)x}\"", 0, "<a b>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" \"${(qe)x}\"", 0, "<$y>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" \"${(eq)x}\"", 0, "<$y>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" \"${(eQ)x}\"", 0, "<a b>\n", ""),
    ("x='$y'; y='a b'; printf \"<%s>\\n\" \"${(eU)x}\"", 0, "<>\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" \"${(e)x}\"", 0, "<\"a b\">\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" \"${(Qe)x}\"", 0, "<a b>\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" \"${(eQ)x}\"", 0, "<a b>\n", ""),
    ("x='\"$y\"'; y='a b' ; printf \"<%s>\\n\" \"${(l:8:_:e)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(l:8:_:e)x}\"'\n"),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)key}\"", 0, "<DEF>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)keys[2]}\"", 0, "<abc>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)key[1,3]}\"", 0, "<abc DEF>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)${keys[2]}}\"", 0, "<abc>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${${(P)key}}\"", 0, "<DEF>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)${(L)key}}\"", 0, "<DEF>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)${keys}[2]}\"", 0, "<r>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${${(P)key}[2]}\"", 0, "<E>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)key:u}\"", 0, "<DEF>\n", ""),
    ("arr=(abc DEF); key='arr[2]'; keys=(key 'arr[1]'); printf \"<%s>\\n\" \"${(P)${:-arr}[2]}\"", 0, "<DEF>\n", ""),
    ("typeset -u key=target; TARGET=caps; target=lower; printf \"<%s>\\n\" \"${(P)key}\"", 0, "<lower>\n", ""),
    ("typeset -u key=target; TARGET=caps; target=lower; printf \"<%s>\\n\" \"${${(P)key}}\"", 0, "<caps>\n", ""),
    ("setopt NO_UNSET; printf \"<%s>\\n\" \"${x}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET; printf \"<%s>\\n\" \"${+x}\"", 0, "<0>\n", ""),
    ("setopt NO_UNSET; printf \"<%s>\\n\" \"${#x}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET; printf \"<%s>\\n\" \"${x:-fallback}\"", 0, "<fallback>\n", ""),
    ("setopt NO_UNSET; printf \"<%s>\\n\" \"${x#z}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET; printf \"<%s>\\n\" \"${x/foo/bar}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET; printf \"<%s>\\n\" \"${x[2]}\"", 1, "", "zsh:1: x[2]: parameter not set\n"),
    ("setopt NO_UNSET KSH_ARRAYS; printf \"<%s>\\n\" \"${x}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET KSH_ARRAYS; printf \"<%s>\\n\" \"${+x}\"", 0, "<0>\n", ""),
    ("setopt NO_UNSET KSH_ARRAYS; printf \"<%s>\\n\" \"${#x}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET KSH_ARRAYS; printf \"<%s>\\n\" \"${x:-fallback}\"", 0, "<fallback>\n", ""),
    ("setopt NO_UNSET KSH_ARRAYS; printf \"<%s>\\n\" \"${x#z}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET KSH_ARRAYS; printf \"<%s>\\n\" \"${x/foo/bar}\"", 1, "", "zsh:1: x: parameter not set\n"),
    ("setopt NO_UNSET KSH_ARRAYS; printf \"<%s>\\n\" \"${x[2]}\"", 1, "", "zsh:1: x[2]: parameter not set\n"),

    // Flag arguments and padding
    ("x=ab; sep=.; printf \"<%s>\\n\" \"${(pl[7][$sep][\\t])x}\" \"${(pr[7][$sep][\\t])x}\"", 0, "<....\tab>\n<ab\t....>\n", ""),
    ("x=表; printf \"<%s>\\n\" \"${(ml[3])x}\"", 0, "< 表>\n", ""),
    ("x=(one two); sep=,; printf \"<%s>\\n\" \"${(pj:\\t:)x}\"", 0, "<one\ttwo>\n", ""),
    ("x=(one two); sep=,; printf \"<%s>\\n\" \"${(j:\\t:p)x}\"", 0, "<one\\ttwo>\n", ""),
    ("x=(one two); sep=,; printf \"<%s>\\n\" \"${(pj.$sep.)x}\"", 0, "<one,two>\n", ""),
    ("x=(one two); sep=,; printf \"<%s>\\n\" \"${(pj.${sep}.)x}\"", 0, "<one${sep}two>\n", ""),
    ("x=(one two); sep=,; printf \"<%s>\\n\" \"${(j.$sep.)x}\"", 0, "<one$septwo>\n", ""),
    ("x=(one two); sep=,; printf \"<%s>\\n\" \"${(pj[\\x7c])x}\"", 0, "<one|two>\n", ""),
    ("x=(one two); sep=,; printf \"<%s>\\n\" \"${(pj<\\u00e9>)x}\"", 0, "<oneétwo>\n", ""),
    ("x=$'a\\tb|cédd'; sep='|'; printf \"<%s>\\n\" \"${(@ps:\\t:)x}\"", 0, "<a>\n<b|cédd>\n", ""),
    ("x=$'a\\tb|cédd'; sep='|'; printf \"<%s>\\n\" \"${(@s:\\t:p)x}\"", 0, "<a\tb|cédd>\n", ""),
    ("x=$'a\\tb|cédd'; sep='|'; printf \"<%s>\\n\" \"${(@ps.$sep.)x}\"", 0, "<a\tb>\n<cédd>\n", ""),
    ("x=$'a\\tb|cédd'; sep='|'; printf \"<%s>\\n\" \"${(@ps[\\x7c])x}\"", 0, "<a\tb>\n<cédd>\n", ""),
    ("x=$'a\\tb|cédd'; sep='|'; printf \"<%s>\\n\" \"${(@ps<\\u00e9>)x}\"", 0, "<a\tb|c>\n<dd>\n", ""),
    ("x='ababa'; y=$'a\\nb'; printf \"<%s>\\n\" \"${(pg:e:)y}\"", 0, "<a\nb>\n", ""),
    ("x='ababa'; y=$'a\\nb'; printf \"<%s>\\n\" \"${(pg:\\x65:)y}\"", 1, "", "zsh:1: error in flags near position 7 in '${(pg:\\x65:)y}\"'\n"),
    ("x='ababa'; y=$'a\\nb'; printf \"<%s>\\n\" \"${(pZ:n:)y}\"", 0, "<a>\n<b>\n", ""),
    ("x='ababa'; y=$'a\\nb'; printf \"<%s>\\n\" \"${(pZ:\\x6e:)y}\"", 1, "", "zsh:1: error in flags near position 7 in '${(pZ:\\x6e:)y}\"'\n"),
    ("x='ababa'; y=$'a\\nb'; printf \"<%s>\\n\" \"${(pI:2:S)x#b}\"", 0, "<abaa>\n", ""),
    ("x='ababa'; y=$'a\\nb'; printf \"<%s>\\n\" \"${(pI:\\x32:S)x#b}\"", 1, "", "zsh:1: bad math expression: illegal character: \\\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:0:)x}\"", 0, "<abcdef>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:-4:)x}\"", 0, "<cdef>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:2+2:)x}\"", 0, "<cdef>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:$n:)x}\"", 0, "<cdef>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:4:)x}\"", 0, "<cdef>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:4::)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:4::)x}\"'\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:4:.:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:4:.:)x}\"'\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l:4:.:!:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:4:.:!:)x}\"'\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l[4][.][!])x}\"", 0, "<cdef>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(l<4><.><!>)x}\"", 0, "<cdef>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7:)x}\"", 0, "<     ab>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7::)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:7::)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7:.:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:7:.:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7:.:!:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:7:.:!:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7::!:)x}\"", 0, "<!!!!!ab>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7:.:!?:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:7:.:!?:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l[7][.][!])x}\"", 0, "<....!ab>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l<7><.><!>)x}\"", 0, "<....!ab>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:$n:.:!:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(l:$n:.:!:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7:$sep:$sep:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:7:$sep:$sep:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(l:7:\\t:\\n:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:7:\\t:\\n:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(l:3:)x}\"", 0, "<é界>\n", ""),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(ml:3:)x}\"", 0, "<é界>\n", ""),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(l:4:.:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:4:.:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(ml:4:.:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(ml:4:.:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(l:6:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:6:界:é:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(ml:6:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(ml:6:界:é:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(l:8:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(l:8:界:é:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(ml:8:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(ml:8:界:é:)x}\"'\n"),
    ("x=ab; sep='+-'; printf \"<%s>\\n\" \"${(pl:7:$sep:$sep:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(pl:7:$sep:$sep:)x}\"'\n"),
    ("x=ab; sep='+-'; printf \"<%s>\\n\" \"${(pl:7:\\t:\\n:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(pl:7:\\t:\\n:)x}\"'\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:0:)x}\"", 0, "<abcdef>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:-4:)x}\"", 0, "<abcd>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:2+2:)x}\"", 0, "<abcd>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:$n:)x}\"", 0, "<abcd>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:4:)x}\"", 0, "<abcd>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:4::)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:4::)x}\"'\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:4:.:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:4:.:)x}\"'\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r:4:.:!:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:4:.:!:)x}\"'\n"),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r[4][.][!])x}\"", 0, "<abcd>\n", ""),
    ("x=abcdef; n=4; printf \"<%s>\\n\" \"${(r<4><.><!>)x}\"", 0, "<abcd>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7:)x}\"", 0, "<ab     >\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7::)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:7::)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7:.:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:7:.:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7:.:!:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:7:.:!:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7::!:)x}\"", 0, "<ab!!!!!>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7:.:!?:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:7:.:!?:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r[7][.][!])x}\"", 0, "<ab!....>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r<7><.><!>)x}\"", 0, "<ab!....>\n", ""),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:$n:.:!:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(r:$n:.:!:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7:$sep:$sep:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:7:$sep:$sep:)x}\"'\n"),
    ("x=ab; n=7; sep='+-'; printf \"<%s>\\n\" \"${(r:7:\\t:\\n:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:7:\\t:\\n:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(r:3:)x}\"", 0, "<表é>\n", ""),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(mr:3:)x}\"", 0, "<表e>\n", ""),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(r:4:.:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:4:.:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(mr:4:.:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(mr:4:.:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(r:6:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:6:界:é:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(mr:6:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(mr:6:界:é:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(r:8:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 8 in '${(r:8:界:é:)x}\"'\n"),
    ("x='表é界'; n=4; printf \"<%s>\\n\" \"${(mr:8:界:é:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(mr:8:界:é:)x}\"'\n"),
    ("x=ab; sep='+-'; printf \"<%s>\\n\" \"${(pr:7:$sep:$sep:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(pr:7:$sep:$sep:)x}\"'\n"),
    ("x=ab; sep='+-'; printf \"<%s>\\n\" \"${(pr:7:\\t:\\n:)x}\"", 1, "", "zsh:1: error in flags near position 9 in '${(pr:7:\\t:\\n:)x}\"'\n"),
    ("x='表é界'; printf \"<%s>\\n\" \"${#x}\"", 0, "<4>\n", ""),
    ("x='表é界'; printf \"<%s>\\n\" \"${(m)#x}\"", 0, "<5>\n", ""),
    ("x='表é界'; printf \"<%s>\\n\" \"${(mm)#x}\"", 0, "<3>\n", ""),
    ("x='表é界'; printf \"<%s>\\n\" \"${(mmm)#x}\"", 0, "<3>\n", ""),
    ("x='表é界'; printf \"<%s>\\n\" \"${(l:7:r:8:)x}\"", 0, "<     表é界      >\n", ""),
    ("x='表é界'; printf \"<%s>\\n\" \"${(r:8:l:7:)x}\"", 0, "<     表é界      >\n", ""),
    ("x='\\x25?'; y=\"'a b'\"; z='b A a'; printf \"<%s>\\n\" \"${(g:e:%)x}\"", 0, "<0>\n", ""),
    ("x='\\x25?'; y=\"'a b'\"; z='b A a'; printf \"<%s>\\n\" \"${(%g:e:)x}\"", 0, "<0>\n", ""),
    ("x='\\x25?'; y=\"'a b'\"; z='b A a'; printf \"<%s>\\n\" \"${(qQ)y}\"", 0, "<'a b'>\n", ""),
    ("x='\\x25?'; y=\"'a b'\"; z='b A a'; printf \"<%s>\\n\" \"${(Qq)y}\"", 0, "<'a b'>\n", ""),
    ("x='\\x25?'; y=\"'a b'\"; z='b A a'; printf \"<%s>\\n\" \"${(oUz)z}\"", 0, "<A>\n<A>\n<B>\n", ""),
    ("x='\\x25?'; y=\"'a b'\"; z='b A a'; printf \"<%s>\\n\" \"${(zUo)z}\"", 0, "<A>\n<A>\n<B>\n", ""),

    // Pattern flags by operator
    ("x=ababa; printf \"<%s>\\n\" \"${(MBEN)x:#z*}\" \"${(BEN)x:#z*}\"; y=(a baba z); printf \"<%s>\\n\" \"${(@BEN)y:#a*}\"", 0, "< 1 1 0>\n<1 1 0>\n<1 2 1>\n<1 1 0>\n<1 1 0>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x#a*}\"", 0, "<baba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x#a*}\"", 0, "<baba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x#a*}\"", 0, "<baba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x#a*}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x#a*}\"", 0, "<2>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x#a*}\"", 0, "<a>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x#a*}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x#a*}\"", 0, "<baba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x#a*}\"", 0, "<3>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x#a*}\"", 0, "<a baba 2 1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x#a*}\"", 0, "<3>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x##a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x##a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x##a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x##a*}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x##a*}\"", 0, "<6>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x##a*}\"", 0, "<ababa>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x##a*}\"", 0, "<5>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x##a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x##a*}\"", 0, "<3>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x##a*}\"", 0, "<ababa  6 5>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x##a*}\"", 0, "<3>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x%*a}\"", 0, "<abab>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x%*a}\"", 0, "<abab>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x%*a}\"", 0, "<abab>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x%*a}\"", 0, "<5>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x%*a}\"", 0, "<6>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x%*a}\"", 0, "<a>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x%*a}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x%*a}\"", 0, "<abab>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x%*a}\"", 0, "<4>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x%*a}\"", 0, "<a abab 6 1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x%*a}\"", 0, "<4>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x%%*a}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x%%*a}\"", 0, "<abab>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x%%*a}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x%%*a}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x%%*a}\"", 0, "<6>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x%%*a}\"", 0, "<ababa>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x%%*a}\"", 0, "<5>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x%%*a}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x%%*a}\"", 0, "<4>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x%%*a}\"", 0, "<a abab 6 1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x%%*a}\"", 0, "<4>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x:#a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x:#a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x:#a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x:#a*}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x:#a*}\"", 0, "<6>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x:#a*}\"", 0, "<ababa>\n", ""),
    // A `)` that closes nothing stands for itself.
    ("a=('x)b' xb ')' q 'x))b'); print -r -- ${a:#*)b} / ${(M)a:#(x|a))b} / \"${a[@]:#*)b}\" / ${a#*)} / ${a//(x|))/Y} / ${a:#*)(b|q)} / ${a:#x\\))b} / ${a:#*')'b}", 0, "xb ) q / x)b / xb ) q / b xb q )b / Yb xb Y q YYb / xb ) q / x)b xb ) q / xb ) q\n", ""),
    ("p='*)b'; print -r -- ${${:-x)b}:#$~p}", 1, "", "zsh:1: bad pattern: *)b\n"),
    // `:##` is `:#`: only the first of the two belongs to the pattern's place.
    ("x=(ab cd '#x' '%y'); print -r -- \"${x[@]:##a*}\" / \"${(@M)x:##a*}\" / \"${x[@]:%%c*}\" / ${${:-abc}:##b}", 0, "cd #x %y / ab / ab #x %y / abc\n", ""),
    ("setopt extendedglob; x=(ab '#x' '%y'); print -r -- \"${x[@]:#%*}\" / \"${x[@]:##\\#*}\"; print \"${x[@]:###x}\"", 1, "ab #x / ab %y\n", "zsh:1: bad pattern: #x\n"),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x:#a*}\"", 0, "<5>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x:#a*}\"", 0, "<>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x:#a*}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x:#a*}\"", 0, "<ababa  6 5>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x:#a*}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x/a*/X}\"", 0, "<Xbaba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x/a*/X}\"", 0, "<abX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x/a*/X}\"", 0, "<abXba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x/a*/X}\"", 0, "<Xbaba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x/a*/X}\"", 0, "<abXba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x//a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x//a*/X}\"", 0, "<XbXbX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x//a*/X}\"", 0, "<ababa>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x//a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x//a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x//a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x//a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x//a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x//a*/X}\"", 0, "<abXbX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x//a*/X}\"", 0, "<XbXbX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x//a*/X}\"", 0, "<abXbX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x:/a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x/#a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x/#a*/X}\"", 0, "<Xbaba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x/#a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x/#a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x/#a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x/#a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x/#a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x/#a*/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x/#a*/X}\"", 0, "<Xbaba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x/#a*/X}\"", 0, "<Xbaba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x/#a*/X}\"", 0, "<Xbaba>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x/%*a/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(S)x/%*a/X}\"", 0, "<ababX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(I:2:)x/%*a/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(B)x/%*a/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(E)x/%*a/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(M)x/%*a/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(N)x/%*a/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(R)x/%*a/X}\"", 0, "<X>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SBI:2:)x/%*a/X}\"", 0, "<ababX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(SMNRE)x/%*a/X}\"", 0, "<ababX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(BSI:-2:)x/%*a/X}\"", 0, "<ababX>\n", ""),

    // Operators by parameter type
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x-fallback}", 0, "<fallback>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:-fallback}", 0, "<fallback>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x+alternate}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:+alternate}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x=fallback}", 0, "<fallback>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:=fallback}", 0, "<fallback>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x::=fallback}", 0, "<fallback>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x?}", 1, "", "zsh:1: x: parameter not set\n"),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x?message}", 1, "", "zsh:1: x: message\n"),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:?}", 1, "", "zsh:1: x: parameter not set\n"),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:?message}", 1, "", "zsh:1: x: message\n"),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x#a*}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x##a*}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x%*a}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x%%*a}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:#a*}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:|y}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:*y}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:^y}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:^^y}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:1}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:1:2}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x: -2}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:0:-1}", 1, "", "zsh:1: substring expression: -1 < 0\n"),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x/a/X}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x//a/X}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x:/a*/X}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x/#a/X}", 0, "<>\n", ""),
    ("unset x; y=(aba b); printf \"<%s>\\n\" ${x/%a/X}", 0, "<>\n", ""),
    ("unset x; printf \"<%s>\\n\" \"${+x}\"", 0, "<0>\n", ""),
    ("unset x; printf \"<%s>\\n\" \"${#x}\"", 0, "<0>\n", ""),
    ("unset x; printf \"<%s>\\n\" \"${(t)x}\"", 0, "<>\n", ""),
    ("unset x; printf \"<%s>\\n\" \"${x[1]}\"", 0, "<>\n", ""),
    ("unset x; printf \"<%s>\\n\" \"${x[@]}\"", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x-fallback}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:-fallback}", 0, "<fallback>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x+alternate}", 0, "<alternate>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:+alternate}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x=fallback}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:=fallback}", 0, "<fallback>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x::=fallback}", 0, "<fallback>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x?}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x?message}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:?}", 1, "", "zsh:1: x: parameter not set\n"),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:?message}", 1, "", "zsh:1: x: message\n"),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x#a*}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x##a*}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x%*a}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x%%*a}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:#a*}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:|y}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:*y}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:^y}", 0, "<aba>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:^^y}", 0, "<aba>\n<b>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:1}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:1:2}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x: -2}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:0:-1}", 1, "", "zsh:1: substring expression: -1 < 0\n"),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x/a/X}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x//a/X}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x:/a*/X}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x/#a/X}", 0, "<>\n", ""),
    ("x=''; y=(aba b); printf \"<%s>\\n\" ${x/%a/X}", 0, "<>\n", ""),
    ("x=''; printf \"<%s>\\n\" \"${+x}\"", 0, "<1>\n", ""),
    ("x=''; printf \"<%s>\\n\" \"${#x}\"", 0, "<0>\n", ""),
    ("x=''; printf \"<%s>\\n\" \"${(t)x}\"", 0, "<scalar>\n", ""),
    ("x=''; printf \"<%s>\\n\" \"${x[1]}\"", 0, "<>\n", ""),
    ("x=''; printf \"<%s>\\n\" \"${x[@]}\"", 0, "<>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x-fallback}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:-fallback}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x+alternate}", 0, "<alternate>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:+alternate}", 0, "<alternate>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x=fallback}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:=fallback}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x::=fallback}", 0, "<fallback>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x?}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x?message}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:?}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:?message}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x#a*}", 0, "<baba>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x##a*}", 0, "<>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x%*a}", 0, "<abab>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x%%*a}", 0, "<>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:#a*}", 0, "<>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:|y}", 0, "<ababa>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:*y}", 0, "<>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:^y}", 0, "<ababa>\n<aba>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:^^y}", 0, "<ababa>\n<aba>\n<ababa>\n<b>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:1}", 0, "<baba>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:1:2}", 0, "<ba>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x: -2}", 0, "<ba>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:0:-1}", 0, "<abab>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x/a/X}", 0, "<Xbaba>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x//a/X}", 0, "<XbXbX>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x:/a*/X}", 0, "<X>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x/#a/X}", 0, "<Xbaba>\n", ""),
    ("x=ababa; y=(aba b); printf \"<%s>\\n\" ${x/%a/X}", 0, "<ababX>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${+x}\"", 0, "<1>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${#x}\"", 0, "<5>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${(t)x}\"", 0, "<scalar>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x[1]}\"", 0, "<a>\n", ""),
    ("x=ababa; printf \"<%s>\\n\" \"${x[@]}\"", 0, "<ababa>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x-fallback}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:-fallback}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x+alternate}", 0, "<alternate>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:+alternate}", 0, "<alternate>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x=fallback}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:=fallback}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x::=fallback}", 0, "<fallback>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x?}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x?message}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:?}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:?message}", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x#a*}", 0, "<b>\n<ba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x##a*}", 0, "<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x%*a}", 0, "<ab>\n<ab>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x%%*a}", 0, "<ab>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:#a*}", 0, "<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:|y}", 0, "<ab>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:*y}", 0, "<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:^y}", 0, "<ab>\n<aba>\n<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:^^y}", 0, "<ab>\n<aba>\n<aba>\n<b>\n<b>\n<aba>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:1}", 0, "<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:1:2}", 0, "<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x: -2}", 0, "<aba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:0:-1}", 0, "<ab>\n<aba>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x/a/X}", 0, "<Xb>\n<Xba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x//a/X}", 0, "<Xb>\n<XbX>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x:/a*/X}", 0, "<X>\n<X>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x/#a/X}", 0, "<Xb>\n<Xba>\n<b>\n", ""),
    ("x=(ab aba b); y=(aba b); printf \"<%s>\\n\" ${x/%a/X}", 0, "<ab>\n<abX>\n<b>\n", ""),
    ("x=(ab aba b); printf \"<%s>\\n\" \"${+x}\"", 0, "<1>\n", ""),
    ("x=(ab aba b); printf \"<%s>\\n\" \"${#x}\"", 0, "<3>\n", ""),
    ("x=(ab aba b); printf \"<%s>\\n\" \"${(t)x}\"", 0, "<array>\n", ""),
    ("x=(ab aba b); printf \"<%s>\\n\" \"${x[1]}\"", 0, "<ab>\n", ""),
    ("x=(ab aba b); printf \"<%s>\\n\" \"${x[@]}\"", 0, "<ab>\n<aba>\n<b>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x-fallback}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:-fallback}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x+alternate}", 0, "<alternate>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:+alternate}", 0, "<alternate>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x=fallback}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:=fallback}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x::=fallback}", 0, "<fallback>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x?}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x?message}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:?}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:?message}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x#a*}", 0, "<baba>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x##a*}", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x%*a}", 0, "<abab>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x%%*a}", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:#a*}", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:|y}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:*y}", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:^y}", 0, "<ababa>\n<aba>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:^^y}", 0, "<ababa>\n<aba>\n<ababa>\n<b>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:1}", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:1:2}", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x: -2}", 0, "<ababa>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:0:-1}", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x/a/X}", 0, "<Xbaba>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x//a/X}", 0, "<XbXbX>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x:/a*/X}", 0, "<X>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x/#a/X}", 0, "<Xbaba>\n", ""),
    ("typeset -A x=(only ababa); y=(aba b); printf \"<%s>\\n\" ${x/%a/X}", 0, "<ababX>\n", ""),
    ("typeset -A x=(only ababa); printf \"<%s>\\n\" \"${+x}\"", 0, "<1>\n", ""),
    ("typeset -A x=(only ababa); printf \"<%s>\\n\" \"${#x}\"", 0, "<1>\n", ""),
    ("typeset -A x=(only ababa); printf \"<%s>\\n\" \"${(t)x}\"", 0, "<association>\n", ""),
    ("typeset -A x=(only ababa); printf \"<%s>\\n\" \"${x[1]}\"", 0, "<>\n", ""),
    ("typeset -A x=(only ababa); printf \"<%s>\\n\" \"${x[@]}\"", 0, "<ababa>\n", ""),

    // Subscript flags
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(r)a*]}\"", 0, "<ab>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(R)a*]}\"", 0, "<ay>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(i)a*]}\"", 0, "<1>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(I)a*]}\"", 0, "<4>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(ri)a*]}\"", 0, "<1>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(rn:2:)a*]}\"", 0, "<ax>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(Rn:2:)a*]}\"", 0, "<ax>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(rb:3:)a*]}\"", 0, "<ay>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(Ib:5:)a*]}\"", 0, "<4>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(r)z*]}\"", 0, "<>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(i)z*]}\"", 0, "<7>\n", ""),
    ("x=(ab ax bc ay b ''); printf \"<%s>\\n\" \"${x[(I)z*]}\"", 0, "<0>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(ws[:])2]}\"", 0, "<two>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(ws[:])2,4]}\"", 0, "<>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(r)t*]}\"", 0, "<t>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(R)t*]}\"", 0, "<t>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(i)t*]}\"", 0, "<5>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(I)t*]}\"", 0, "<16>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(wrs[:])t*]}\"", 0, "<two>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(ps[\\x3a]w)2]}\"", 0, "<two>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(r)t*]}\"", 0, "<two>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(R)t*]}\"", 0, "<two>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(i)t*]}\"", 0, "<>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(I)t*]}\"", 0, "<>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(k)b*]}\"", 0, "<>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(K)b*]}\"", 0, "<>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(e)bb]}\"", 0, "<two>\n", ""),
    ("typeset -A x=(aa one bb two); printf \"<%s>\\n\" \"${x[(e)b*]}\"", 0, "<>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(k)x}", 0, "<only>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(k)x[only]}", 0, "<only>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(v)x}", 0, "<ab>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(v)x[only]}", 0, "<ab>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(kv)x}", 0, "<only>\n<ab>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(okv)x}", 0, "<ab>\n<only>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(k@)x}", 0, "<only>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(k@)x[only]}", 0, "<only>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(v@)x}", 0, "<ab>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(v@)x[only]}", 0, "<ab>\n", ""),

    // History-style modifiers
    ("x=abc; print ${x:s/c/Z/}; a=(); : ${a:s/a/z/}; print ${x:s//R/}", 0, "abZ\nRbc\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:h}\"", 0, "<a/b>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:h2}\"", 0, "<a/b>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:t}\"", 0, "<c.tar.gz>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:t2}\"", 0, "<b/c.tar.gz>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:r}\"", 0, "<a/b/c.tar>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:e}\"", 0, "<gz>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:r:t}\"", 0, "<c.tar>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:a:t}\"", 0, "<c.tar.gz>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:A:t}\"", 0, "<c.tar.gz>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:P:t}\"", 0, "<c.tar.gz>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:fh}\"", 0, "<.>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:fr}\"", 0, "<a/b/c>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:F:2:h}\"", 0, "<a>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:F[1+1]r}\"", 0, "<a/b/c>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:F:0:r}\"", 0, "<a/b/c.tar.gz>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"${x:F:-1:r}\"", 0, "<a/b/c.tar>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"$x:h2\"", 0, "<a/b2>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"$x:F:2:h\"", 0, "<a>\n", ""),
    ("x='a/b/c.tar.gz'; printf \"<%s>\\n\" \"$x:F[1+1]r\"", 0, "<a/b/c>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:wh}\"", 0, "<a d  x>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:wt}\"", 0, "<b.c e.f  y.z>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:we}\"", 0, "<c f  z>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:wr}\"", 0, "<a/b d/e  x/y>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:wq}\"", 0, "<a/b.c d/e.f  x/y.z>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:fwh}\"", 0, "<. .  .>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:F:2:wr}\"", 0, "<a/b d/e  x/y>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:wfh}\"", 0, "<. .  .>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"${x:wfr}\"", 0, "<a/b d/e  x/y>\n", ""),
    ("x='a/b.c d/e.f  x/y.z'; printf \"<%s>\\n\" \"$x:wq\"", 0, "<a/b.c d/e.f  x/y.z>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"${x:W[::]h}\"", 0, "<a::d::x>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"${x:W[::]t}\"", 0, "<b.c::e.f::y.z>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"${x:W[::]r}\"", 0, "<a/b::d/e::x/y>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"${x:W[::]q}\"", 0, "<a/b.c::d/e.f::x/y.z>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"${x:fW[::]h}\"", 0, "<.::.::.>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"${x:F[2]W[::]r}\"", 0, "<a/b::d/e::x/y>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"${x:W[::]fr}\"", 0, "<a/b::d/e::x/y>\n", ""),
    ("x='a/b.c::d/e.f::x/y.z'; printf \"<%s>\\n\" \"$x:W[::]h\"", 0, "<a::d::x>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:s/aa/a/}\"", 0, "<aaa aaaa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:gs/aa/a/}\"", 0, "<aa aa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:fs/aa/a/}\"", 0, "<a a>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:F[2]s/aa/a/}\"", 0, "<aa aaaa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:ws/aa/a/}\"", 0, "<aaa aaa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:wgs/aa/a/}\"", 0, "<aa aa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:W[ ]s/aa/a/}\"", 0, "<aaa aaa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:s|aa|X|:u}\"", 0, "<XAA AAAA>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"$x:gs/aa/a/\"", 0, "<aa aa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"$x:ws/aa/a/\"", 0, "<aaa aaa>\n", ""),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"$x:s|aa|X|:u\"", 0, "<XAA AAAA>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:u}\"", 0, "<MIX ME>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:l}\"", 0, "<mix me>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:q}\"", 0, "<MiX\\ me>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:q:Q}\"", 0, "<MiX me>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:Q}\"", 0, "<MiX me>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:x}\"", 1, "", "zsh:1: unrecognized modifier `x'\n"),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:p}\"", 1, "", "zsh:1: unrecognized modifier `p'\n"),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:c}\"", 0, "<MiX me>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:gq}\"", 0, "<MiX\\ me>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:wgq}\"", 0, "<MiX me>\n", ""),
    ("x='MiX me'; printf \"<%s>\\n\" \"${x:q:gQ}\"", 0, "<MiX me>\n", ""),
    ("x=ababa; print -r -- ${x:s/a/A/}; print -r -- ${x:&} ${x:g&} ${x:f&}", 0, "Ababa\nAbaba AbAbA AbAbA\n", ""),

    // Malformed flags and arguments
    ("x=hello; printf \"<%s>\\n\" ${(?)x}", 1, "", "zsh:1: error in flags near position 4 in '${(?)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(Y)x}", 1, "", "zsh:1: error in flags near position 4 in '${(Y)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(j)x}", 1, "", "zsh:1: error in flags near position 5 in '${(j)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(j:abc)x}", 1, "", "zsh:1: error in flags near position 5 in '${(j:abc)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(s[abc)x}", 1, "", "zsh:1: error in flags near position 5 in '${(s[abc)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(l:)x}", 1, "", "zsh:1: error in flags near position 5 in '${(l:)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(r:abc)x}", 1, "", "zsh:1: error in flags near position 5 in '${(r:abc)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(g:x:)x}", 1, "", "zsh:1: error in flags near position 6 in '${(g:x:)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(Z+x+)x}", 1, "", "zsh:1: error in flags near position 6 in '${(Z+x+)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(I:oops:)x}", 0, "<hello>\n", ""),
    ("x=hello; printf \"<%s>\\n\" ${(I:1+?:)x}", 0, "<hello>\n", ""),
    ("x=hello; printf \"<%s>\\n\" ${(l:1+?:)x}", 0, "<o>\n", ""),
    ("x=hello; printf \"<%s>\\n\" ${(s:,:Y)x}", 1, "", "zsh:1: error in flags near position 8 in '${(s:,:Y)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(Uλ)x}", 1, "", "zsh:1: error in flags near position 5 in '${(Uλ)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(q?)x}", 1, "", "zsh:1: error in flags near position 5 in '${(q?)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(l:2:.:!:?:)x}", 1, "", "zsh:1: error in flags near position 8 in '${(l:2:.:!:?:)x}'\n"),
    ("x=hello; printf \"<%s>\\n\" ${(_:invalid:)x}", 1, "", "zsh:1: error in flags near position 6 in '${(_:invalid:)x}'\n"),
    ("x=hello; print -r -- ${(U x}", 1, "", "zsh:1: error in flags near position 5 in '${(U x}'\n"),
    ("x=hello; print -r -- ${(U)x; print -r -- tail", 1, "", "zsh:1: closing brace expected\n"),
];

#[rustfmt::skip]
const PROMPT_FORMAT: &[Case] = &[
    ("ref='%Bbold%b'; printf \"<%s>\\n\" \"${(%%)ref}\"", 0, "<\x1b[1mbold\x1b[0m>\n", ""),
];

#[rustfmt::skip]
const WORD_SUBSCRIPTS: &[Case] = &[
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(w)2]}\"", 0, "<one:two::three:two>\n", ""),
    ("x='one:two::three:two'; printf \"<%s>\\n\" \"${x[(wIs[:])t*]}\"", 0, "<0>\n", ""),
];

// zsh's development version has these flags and modifiers. 5.9.3 rejects them.
#[cfg(not(test))]
#[rustfmt::skip]
const FORK_EXTENSIONS: &[Case] = &[
    ("ref=x; printf \"<%s>\\n\" \"${(!)ref}\"", 1, "", "zsh:1: error in flags near position 4 in '${(!)ref}\"'\n"),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:s/aa/a/:G}\"", 1, "", "zsh:1: unrecognized modifier `G'\n"),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:S/a*/X/}\"", 1, "", "zsh:1: unrecognized modifier `S'\n"),
    ("x='aaaa aaaa'; printf \"<%s>\\n\" \"${x:gS/a[ab]/X/}\"", 1, "", "zsh:1: unrecognized modifier `g'\n"),
];

#[rustfmt::skip]
const ASSOCIATION_ENTRY_VALUES: &[Case] = &[
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(kv)x[only]}", 0, "<ab>\n", ""),
    ("typeset -A x=(only ab); printf \"<%s>\\n\" ${(okv)x[only]}", 0, "<ab>\n", ""),
];
