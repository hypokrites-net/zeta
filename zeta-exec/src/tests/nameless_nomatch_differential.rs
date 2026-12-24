//! `${...}` with flags and no name, and file patterns of external commands
//! that match nothing (T2062). The answers are those of zsh 5.9.3, recorded
//! with `zsh -fc` on Linux.

use super::eval_at;

type Case = (&'static str, i32, &'static str, &'static str);

fn compare(cases: &[Case]) {
    let mut wrong = vec![];
    for &(script, status, out, err) in cases {
        let dir = tempfile::tempdir().unwrap();
        let got = eval_at(script, dir.path());
        let got = (got.0.last, got.1, got.2);
        if got != (status, out.into(), err.into()) {
            wrong.push(format!(
                "{script}\n  expected {status} {out:?} {err:?}\n       got {got:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_expansion_without_a_name_is_one_that_is_not_set() {
    compare(NAMELESS);
}

#[test]
fn a_file_pattern_fails_an_external_command_alone() {
    compare(EXTERNAL);
}

#[rustfmt::skip]
const NAMELESS: &[Case] = &[
    ("echo ${(l:5::-:)}; echo after", 0, "-----\nafter\n", ""),
    (r#"COLUMNS=7; echo "${(l:$COLUMNS::-:)}""#, 0, "-------\n", ""),
    (r#"echo "${(r:5::-:)}" ${(r:5::-:)}"#, 0, "----- -----\n", ""),
    (r#"echo "[${(l:5:)}]" ${(l:5:)} x"#, 0, "[     ]       x\n", ""),
    (r#"echo ${(pl:5::\-:)}"#, 0, "-----\n", ""),
    (r#"print -l a ${(U)} b "${(U)}" c"#, 0, "a\nb\n\nc\n", ""),
    ("echo ${(j:,:)}x", 0, "x\n", ""),
    (r#"print -P "%F{red}${(l:5::-:)}%f""#, 0, "\x1b[31m-----\x1b[39m\n", ""),
    ("print -rP '%F{red}${(l:5::-:)}%f'", 0, "\x1b[31m${(l:5::-:)}\x1b[39m\n", ""),
    (r#"echo "[${}]" ${}x; echo after"#, 0, "[] x\nafter\n", ""),
    ("x=${(l:200000::a:)}b; echo $#x", 0, "200001\n", ""),
    (r#"print -l ${(s:,:)} "${(@)}" "${(@s:,:)}" ${(@)} end"#, 0, "\n\nend\n", ""),
    (r#"echo "${(t)}" "${(P)}" "${(q)}" "${(qq)}" "${(k)}" "${(%)}" "${(e)}" "${(V)}" "${(c)}" "${(w)}""#, 0, "  '' ''      \n", ""),
    (r#"echo "${(t)}""#, 0, "\n", ""),
    (r#"echo "${(P)}""#, 0, "\n", ""),
    (r#"echo "${(qq)}" ${(qq)}"#, 0, "'' ''\n", ""),
    (r#"echo "${(q-)}" ${(q+)}"#, 0, "'' ''\n", ""),
    (r#"echo "${(k)}"; echo "${(v)}"; echo "${(kv)}""#, 0, "\n\n\n", ""),
    (r#"echo "${(l:5::-:)+x}""#, 0, "----0\n", ""),
    (r#"echo "${(l:5::-:)-x}""#, 1, "", "zsh:1: bad substitution\n"),
    (r#"echo "${(l:5::-:):+x}""#, 0, "-----\n", ""),
    (r#"echo "${(l:5::-:)#x}""#, 0, "----0\n", ""),
    (r#"echo "${(l:5::-:)%x}""#, 0, "-----\n", ""),
    (r#"echo "${(l:5::-:)/x/y}""#, 0, "-----\n", ""),
    (r#"echo "${(l:5::-:)//x/y}""#, 0, "-----\n", ""),
    (r#"echo "${(l:5::-:):h}""#, 0, "----.\n", ""),
    (r#"echo "${(l:5::-:):1}""#, 0, "-----\n", ""),
    (r#"echo "${(l:5::-:)[1]}""#, 0, "-----\n", ""),
    (r#"echo "${(l:5::-:)=x}""#, 0, "-----\n", ""),
    (r#"echo "${(l:5::-:)?x}""#, 1, "", "zsh:1: bad substitution\n"),
    (r#"echo "${(l:5::-:):=x}""#, 1, "", "zsh:1: not an identifier: \n"),
    (r#"echo "${(l:5::-:)::=x}""#, 1, "", "zsh:1: not an identifier: \n"),
    (r#"echo "${(l:5::-:):#x}""#, 0, "-----\n", ""),
    (r#"echo "${#}""#, 0, "0\n", ""),
    (r#"echo "${(l:5::-:)#}""#, 0, "----0\n", ""),
    (r#"echo "${+}"; echo x"#, 1, "", "zsh:1: bad substitution\n"),
    (r#"echo "${(U)+}"; echo x"#, 1, "", "zsh:1: bad substitution\n"),
    (r#"echo "${^}" ${=} ${~} x; echo "${^^}""#, 0, " x\n\n", ""),
    (r#"echo "${(U)^}" ${(U)=} ${(U)~} x"#, 0, " x\n", ""),
    (r#"echo "${=x}" "${?}" "${!}""#, 0, " 0 0\n", ""),
    (r#"echo "${%x}"; echo a"#, 0, "\na\n", ""),
    (r#"echo "${/x/y}"; echo a"#, 0, "\na\n", ""),
    (r#"echo "${[1]}"; echo a"#, 0, "\na\n", ""),
    ("echo $(( ${} + 1 )); echo $(( ${(U)} + 1 ))", 0, "1\n1\n", ""),
    (r#"x=${}; echo "[$x]"; y=(${} ${(U)}); echo $#y; y=("${}"); echo $#y"#, 0, "[]\n0\n1\n", ""),
    (r#"setopt nounset; echo "${}" "${(U)}" ok"#, 1, "", "zsh:1: : parameter not set\n"),
    ("setopt shwordsplit; print -l a ${(l:3:)} b", 0, "a\n   \nb\n", ""),
    (r#"print -l "${(l:4::ab:r:4::cd:)}" "${(l:4::ab::X:)}""#, 0, "ababcdcd\nbabX\n", ""),
    (r#"echo "${${}}" "${${(l:3::-:)}}" ${${(l:3::-:)}/-/x}"#, 0, " --- x--\n", ""),
    (r#"echo "${${(U)}:-d}" "${${}+s}""#, 0, "d s\n", ""),
    ("cat <<X\n${(l:5::-:)}|${}|\nX", 0, "-----||\n", ""),
    (r#"echo "${(L)}${(C)}${(z)}${(f)}${(F)}${(0)}${(u)}${(o)}${(O)}${(n)}${(i)}${(a)}|""#, 0, "|\n", ""),
    (r#"print -l "${(z)}" ${(z)} "${(f)}" ${(f)} e"#, 0, "\n\ne\n", ""),
    (r#"echo "${(l:5::-:)x}"; x=ab; echo "${(l:5::-:)x}""#, 0, "-----\n---ab\n", ""),
    (r#"echo "${(l:3::-:)^}"; echo "${(l:3::-:)=}"; echo "${(l:3::-:)~}"; echo "${(l:3::-:)==}""#, 0, "---\n---\n---\n---\n", ""),
    (r#"echo "${(l:5::-:)""}"; echo a"#, 0, "-----\na\n", ""),
    (r#"echo ${(l:5::-:)""}; echo a"#, 0, "-----\na\n", ""),
    (r#"echo $#{}; echo "${#:-abc}""#, 0, "0{}\n3\n", ""),
    (r#"setopt ksharrays; echo "${}" "${(l:3::-:)}""#, 0, " ---\n", ""),
    (r#"emulate sh; echo "${}"; echo x"#, 0, "\nx\n", ""),
    (r#"emulate ksh; echo "${}"; echo x"#, 0, "\nx\n", ""),
    (r#"echo "${(S)}${(M)}${(B)}${(E)}${(N)}${(R)}${(*)}${(~)}${(D)}${(g::)}${(X)}|""#, 0, "|\n", ""),
    (r#"echo "${(N)}|${(B)}|${(E)}""#, 0, "||\n", ""),
    (r#"echo "${(A)}"; echo "${(AA)}"; echo $?"#, 0, "\n\n0\n", ""),
    ("case x${}y in xy) echo m;; esac; [[ -z ${(l:0:)} ]] && echo e", 0, "m\ne\n", ""),
    (r#"echo "${(P)+}""#, 1, "", "zsh:1: bad substitution\n"),
    (r#"echo "${(P)+[1]}""#, 1, "", "zsh:1: bad substitution\n"),
];

/// zsh makes the file names of an external command in its child. Everything
/// else about the words, and all of a builtin or a function, is the shell's.
#[rustfmt::skip]
const EXTERNAL: &[Case] = &[
    (r#"/bin/ls *.nosuch; echo "st $?""#, 0, "st 1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("ls *.nosuch || echo none", 0, "none\n", "zsh:1: no matches found: *.nosuch\n"),
    ("if /bin/ls *.nosuch; then echo y; else echo n; fi; echo $?", 0, "n\n0\n", "zsh:1: no matches found: *.nosuch\n"),
    ("f() { ls *.nosuch; echo in $?; }; f; echo out $?", 0, "in 1\nout 0\n", "f: no matches found: *.nosuch\n"),
    (r#"print 'ls *.nosuch\necho next $?' > s; . ./s; echo src $?"#, 0, "next 1\nsrc 0\n", "./s:1: no matches found: *.nosuch\n"),
    (r#"print 'ls *.nosuch\necho next $?' > s; source ./s; echo src $?; eval 'ls *.nosuch; echo ev $?'; echo $?"#, 0, "next 1\nsrc 0\nev 1\n0\n", "./s:1: no matches found: *.nosuch\n(eval):1: no matches found: *.nosuch\n"),
    ("nocmdx *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("command ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("nocorrect ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("builtin echo *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("echo *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("ls() { echo f; }; ls *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("ls() { echo f; }; command ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("*.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("*.nosuch a; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("./*.nosuch a; echo $?", 1, "", "zsh:1: no matches found: ./*.nosuch\n"),
    ("set -e; ls *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("setopt errreturn; f() { ls *.nosuch; echo in; }; f; echo out $?", 1, "", "f: no matches found: *.nosuch\n"),
    ("trap 'echo zerr $?' ZERR; ls *.nosuch; echo $?", 0, "zerr 1\n1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("(ls *.nosuch; echo $?); echo $?", 0, "1\n0\n", "zsh:1: no matches found: *.nosuch\n"),
    ("x=$(ls *.nosuch; echo $?); echo $? $x", 0, "0 1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("! ls *.nosuch; echo $?", 0, "0\n", "zsh:1: no matches found: *.nosuch\n"),
    ("ls [a; echo $?", 0, "1\n", "zsh:1: bad pattern: [a\n"),
    ("ls (; echo $?", 0, "1\n", "zsh:1: bad pattern: (\n"),
    ("setopt extendedglob; ls (#c0)foo; echo $?", 0, "1\n", "zsh:1: bad pattern: (#c0)foo\n"),
    ("ls a(b; echo $?", 0, "1\n", "zsh:1: bad pattern: a(b\n"),
    ("ls *(Q); echo $?", 0, "1\n", "zsh:1: unknown file attribute: Q\n"),
    ("ls *(e:'echo hi; exit 3':); echo $?", 0, "1\n", "zsh:1: no matches found: *(e:echo hi; exit 3:)\n"),
    ("setopt cshnullglob; ls *.nosuch *.no2; echo $?", 0, "1\n", "zsh:1: no match\n"),
    ("setopt cshnullglob; echo *.nosuch *.no2; echo $?", 1, "", "zsh:1: no match\n"),
    ("ls =nosuchcmd; echo $?", 1, "", "zsh:1: nosuchcmd not found\n"),
    ("ls ~nosuchuser; echo $?", 1, "", "zsh:1: no such user or named directory: nosuchuser\n"),
    ("ls ${x?no}; echo $?", 1, "", "zsh:1: x: no\n"),
    ("ls $((1/0)); echo $?", 1, "", "zsh:1: division by zero\n"),
    ("FOO=bar ls *.nosuch; echo $? $FOO", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("setopt globassign; FOO=*.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("FOO=*.nosuch(N) ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("ls *.nosuch 2>/dev/null; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("for i in 1 2; do ls *.nosuch; echo $i $?; done; echo $?", 0, "1 1\n2 1\n0\n", "zsh:1: no matches found: *.nosuch\nzsh:1: no matches found: *.nosuch\n"),
    ("for i in *.nosuch; do echo $i; done; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("while ls *.nosuch; do echo y; done; echo $?", 0, "0\n", "zsh:1: no matches found: *.nosuch\n"),
    ("{ ls *.nosuch } always { echo al $? }; echo $?", 0, "al 1\n1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("a=(*.nosuch); echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("case x in x) ls *.nosuch; echo $?;; esac", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("[[ -n *.nosuch(#q) ]]; echo $?", 0, "0\n", ""),
    ("x=ls; $x *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("x=echo; $x *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    (r#"touch a; ls a *.nosuch; echo $? "$_""#, 0, "1 *.nosuch\n", "zsh:1: no matches found: *.nosuch\n"),
    (r#"true x; ls a *.nosuch 2>/dev/null; echo "$_""#, 0, "*.nosuch\n", "zsh:1: no matches found: *.nosuch\n"),
    ("TRAPEXIT() { echo bye $? }; ls *.nosuch; echo $?", 0, "1\nbye 0\n", "zsh:1: no matches found: *.nosuch\n"),
    ("command -v ls *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("command -p ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("setopt posixbuiltins; ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("emulate sh -o nomatch; ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("x=; $x ls *.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    (r#""" *.nosuch; echo $?"#, 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    (". *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("ls ${:-*.nosuch}; echo $?; ls ${~:-*.nosuch}; echo $?", 0, "1\n1\n", "zsh:1: no matches found: *.nosuch\nzsh:1: no matches found: *.nosuch\n"),
    ("declare=ls; typeset *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
    ("ls {a,b}*.nosuch; echo $?", 0, "1\n", "zsh:1: no matches found: a*.nosuch\n"),
    ("ls <1-2>; echo $?", 0, "1\n", "zsh:1: no matches found: <1-2>\n"),
    ("ls *.nosuch && echo y; echo $?", 0, "1\n", "zsh:1: no matches found: *.nosuch\n"),
    ("ls *.nosuch >out; echo $?; [[ -e out ]] || echo none", 0, "1\nnone\n", "zsh:1: no matches found: *.nosuch\n"),
    ("setopt errexit; ls *.nosuch; echo $?", 1, "", "zsh:1: no matches found: *.nosuch\n"),
];
