//! Parameters that are read and written where they lie, and patterns that are
//! matched along the bytes, with snapshots from zsh 5.9.3 (Src/params.c,
//! Src/subst.c, Src/pattern.c). Each case has something that the direct way
//! must leave to the general one: an option, an attribute, another kind of
//! value, a name of the shell, or what stands around the name.
//! To verify the snapshots, compile this file with `rustc --edition=2024`
//! and run it with ZETA_ORACLE_ZSH pointing to the pinned release.

type Case = (&'static str, i32, &'static str, &'static str);

#[cfg(test)]
#[test]
fn parameters_and_patterns_follow_zsh() {
    use super::eval_at;

    let dir = tempfile::tempdir().unwrap();
    compare(|script| {
        let (status, out, err) = eval_at(script, dir.path());
        (status.last, out, err)
    });
}

/// What an assignment does beside giving a value, and references, which zsh
/// 5.9.3 does not have.
#[cfg(test)]
#[test]
fn direct_assignments_keep_their_side_effects() {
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
    // A later value moves the directory that the first one named.
    for named in [
        "setopt autonamedirs; n=/x; n=/y; hash -d",
        "setopt autonamedirs; n=/x; unsetopt autonamedirs; n=/y; hash -d",
    ] {
        assert_eq!(
            run(named, true),
            ("n=/y\n".into(), String::new()),
            "{named}"
        );
    }
    for (script, expected) in [
        (
            "a=(1 2 3); typeset -n r=a; r=(4 5 6); print $r[1] $#r $r; shift r; print $r $a",
            "4 3 4 5 6\n5 6 5 6\n",
        ),
        (
            "typeset -A h=(k v); typeset -n r=h; r[k]=w; r[n]=x; print $r[k] $h[n] $+r[no]",
            "w x 0\n",
        ),
        (
            "s=1; f() { typeset -n r=$1; r=2; print $r; }; f s; print $s",
            "2\n2\n",
        ),
    ] {
        assert_eq!(
            run(script, false),
            (expected.into(), String::new()),
            "{script}"
        );
    }
    // The key that is expanded first can change what the entry goes to.
    let (out, err) = run(
        "typeset -A h=(k v); h[${| typeset -gr h; REPLY=k }]=w; print $h[k]",
        false,
    );
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("", "zsh:1: read-only variable: h\n")
    );
    #[cfg(unix)]
    for exported in ["export n=1", "setopt allexport"] {
        let script = format!("n=0; {exported}; n=5; printenv n; n=6 m=7; printenv n");
        assert_eq!(run(&script, false).0, "5\n6\n", "{exported}");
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
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -rl -- $s \"$s\" ${s} p$s \"p${s}q\" $e \"$e\" $a \"$a\" ${a} p$a \"${a[@]}\"; print -r -- $a[1] \"$a[2]\" ${a[-1]} $a[i] $a[$i] \"$a[9]\" $h[k] \"${h[$n]}\" ${h[a-b]} \"$h[no]\" $+s $+h[k] $+h[no] $#a ${#h}", 0, "str\nstr\nstr\npstr\npstrq\n\nx\nb c\nd\nx b c  d\nx\nb c\nd\npx\nb c\nd\nx\nb c\n\nd\nx b c d b c b c  v v ab  1 1 0 4 4\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt ksharrays }; print -r -- $a[1] ${a[2]} \"$a\" $a $#a; done", 1, "x b c x b c  d x b c d 4\n", "zsh:1: no matches found: x[1]\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt ksharrays }; print -r -- ${h[k]} \"$h[k]\" $s[1]; done", 1, "v v s\n", "zsh:1: no matches found: str[1]\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt nounset }; print -r -- \"<$h[no]>\"; print next; done", 1, "<>\nnext\n", "zsh:1: h[no]: parameter not set\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt nounset }; print -r -- \"<$a[9]>\"; print next; done", 1, "<>\nnext\n", "zsh:1: a[9]: parameter not set\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt nounset; unset s }; print -r -- \"<$s>\"; print next; done", 1, "<str>\nnext\n", "zsh:1: s: parameter not set\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt shwordsplit; s=\"one two\" }; print -rl -- $s \"$s\" $a[2] $h[k]; done", 0, "str\nstr\nb c\nv\none\ntwo\none two\nb\nc\nv\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt rcexpandparam }; print -rl -- p$a q; print -r -- p${s}q x$h[k]y; done", 0, "px\nb c\nd\nq\npstrq xvy\npx\npb c\np\npd\nq\npstrq xvy\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt globsubst; s=\"s*\" }; print -r -- \"$s\"; [[ str = $s ]] && print one; [[ str = \"$s\" ]] || print two; done", 0, "str\none\ns*\none\ntwo\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt posixidentifiers }; print -r -- $#a ${#a}; print -r -- $+s; done", 0, "4 4\n1\n0a 4\n1\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt allexport; s=new }; typeset -p s; done", 0, "typeset s=str\nexport s=new\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt allexport }; s=more; typeset -p s; done", 0, "typeset s=more\nexport s=more\n", ""),
    ("f() { local -A l; s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt warnnestedvar }; s=in; a=(in 2); h[x]=1; print -r -- $s $a; done; }; s=0; a=(); f; print -r -- $s $a", 0, "in in 2\nin in 2\nin in 2\n", "f: scalar parameter s set in enclosing scope in function f\nf: array parameter a set in enclosing scope in function f\n"),
    ("set -- p1 p2; s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { setopt posixargzero }; print -r -- $1 ${2} \"$1x\"; done", 0, "p1 p2 p1x\np1 p2 p1x\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -r s }; s=new; print -r -- $s; done", 1, "new\n", "zsh:1: read-only variable: s\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -r a }; a=(new); print -r -- $a; done", 1, "new\n", "zsh:1: read-only variable: a\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -r h }; h[k]=new; print -r -- $h[k]; done", 1, "new\n", "zsh:1: read-only variable: h\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -u s }; s=new; print -r -- $s \"$s\" ${s}; typeset -p s; done", 0, "new new new\ntypeset s=new\nNEW NEW NEW\ntypeset -u s=new\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -l s; s=ABC }; print -r -- $s; done", 0, "str\nabc\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -u n; h[K]=upper }; print -r -- $h[$n] ${h[$n]}; done", 0, "v v\nupper upper\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -L 5 s }; s=n; print -r -- \"<$s>\" \"<${s}>\"; typeset -p s; done", 0, "<n> <n>\ntypeset s=n\n<n    > <n    >\ntypeset -L5 s=n\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -R 5 s }; s=new; print -r -- \"<$s>\"; done", 0, "<new>\n<  new>\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -Z 5 i }; i=4; print -r -- \"<$i>\" $a[i]; done", 0, "<4> d\n<00004> d\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -i s }; s=3+4; print -r -- $s; done", 0, "3+4\n7\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -F 2 s }; s=3+4; print -r -- $s; done", 0, "3+4\n7.00\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -i 16 i }; i=3; print -r -- $i $a[i] $a[$i]; done", 0, "3\n16#3\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -x s }; s=new; typeset -p s; done", 0, "typeset s=new\nexport s=new\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -U a }; a=(q q r); print -r -- $a; a+=(q z); print -r -- $a; done", 0, "q q r\nq q r q z\nq r\nq r z\n", ""),
    ("typeset -T S s; s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -T T t; T=1:2 }; t=(7 8); print -r -- $T; T=9:8; print -r -- $t $#t; done", 0, "\n7 8 2\n7:8\n9 8 2\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -T T t; T=1:2:3 }; shift t 2>/dev/null; print -r -- $T; done", 0, "\n2:3\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { typeset -T T t; T=1:2:3 }; t+=(z); print -r -- $T; done", 0, "\n1:2:3:z\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { s=(1 2) }; print -rl -- $s \"$s\" $s[1]; s+=(z); print -r -- $s; s=3; typeset -p s; done", 0, "str\nstr\ns\nstr z\ntypeset s=3\n1\n2\n1 2\n1\n1 2 z\ntypeset s=3\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { a=str }; print -rl -- $a $a[1] $#a; a+=x; print -r -- $a; a=(1); typeset -p a; done", 0, "x\nb c\nd\nx\n4\nx b c d x\ntypeset -a a=( 1 )\nstr\ns\n3\nstrx\ntypeset -a a=( 1 )\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { unset h; typeset -A h; h=(k new) }; print -r -- $h[k] ${(o)h}; h=(k 1 l 2); print -r -- ${(okv)h}; done", 0, "v ab one v w\n1 2 k l\nnew new\n1 2 k l\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { unset h; h=(3 4 5) }; print -r -- $h[2] $h[i]; h[2]=q; print -r -- ${(o)h}; done", 0, "\nab one q v w\n4 4\n3 5 q\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { unset h; h=plain }; print -r -- $h[2]; h[1]=Q; print -r -- ${(o)h}; done", 0, "\nQ ab v w\nl\nQlain\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { unset s }; print -r -- \"<$s>\" $+s; s=back; print -r -- $s; done", 0, "<str> 1\nback\n<> 0\nback\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { unset \"h[k]\" }; print -r -- \"<$h[k]>\" $+h[k] $#h; done", 0, "<v> 1 4\n<> 0 3\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { unset a }; a+=(1); typeset -p a; done", 0, "typeset -a a=( x 'b c' '' d 1 )\ntypeset -a a=( 1 )\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for k in 1 2; do (( k == 2 )) && { a=() }; print -rl -- \"<$a>\" $a \"${a[@]}\" \"p${a[@]}q\" $#a; done", 0, "<x b c  d>\nx\nb c\nd\nx\nb c\n\nd\npx\nb c\n\ndq\n4\n<>\npq\n0\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -r -- $a[1,2] \"$a[1,2]\" $a[(r)b*] $a[(i)d] $h[(i)a*] $h[(r)w] ${h[(I)k*]} $a[i+1] $a[$i-1] $a[0] $a[-9]; print -rl -- \"$a[@]\" ${(o)h[@]} ${#a[1]} \"$a[*]\"", 0, "x b c x b c b c 4 a-b w k k 2 x\nx\nb c\n\nd\nab\none\nv\nw\n1\nx b c  d\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; k2=\"k 2\"; print -r -- $h[$k2] ${h[$k2]} ${h[k 2]} \"$h[$e]\" ${h[a$e-b]} $h[$h[1]] ${h[${n}]} $h[$n$e]; h[*]=star; k2=\"*\"; print -r -- $h[$k2] ${h[(e)*]}", 1, "w w w  ab v v\n", "zsh:1: h: attempt to set slice of associative array\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; i=\"1+1\"; print -r -- $a[i] $a[$i]; i=\"i2\"; i2=1; print -r -- $a[i] $a[$i]; i=-1; print -r -- $a[i] $a[$i]; i=01; print -r -- $a[$i]", 0, "b c b c\nx x\nd d\nx\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -r -- $a[1][1] $a[2][1] ${a[2][1]} $s[2] ${s[2]} $h[k][1]", 1, "", "zsh:1: no matches found: x[1]\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -r -- $s:u $s:x ${s:u} $s:h $s.x $s-y $s/z ${s}é $sé \"$s[1]:u\" ${s:-no} ${e:-dflt} ${s:+alt} ${s#s} ${s%r} ${s/t/T} ${#s} $a[1]:u", 0, "STR str:x STR . str.x str-y str/z stré S str dflt alt tr st sTr 3 X\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -r -- $1 $2 $3 \"$@\" $# $9 \"<$9>\" ${10} ${11} $10 $11z $1:u ${1:u}", 0, "0 <> z\n", ""),
    ("f() { s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -r -- $1 $2 $3 $# ${10} \"<${12}>\" $1x $11; shift 2; print -r -- $1 $#; shift -p; print -r -- $# $@; shift 9; print -r -- $? $#; shift 8; print -r -- $#; }; f a b c d e f g h i j k", 0, "a b c 11 j <> ax k\nc 9\n8 c d e f g h i j\n1 8\n0\n", "f:shift: shift count must be <= $#\n"),
    ("f() { print -r -- \"$1[1]\" \"$2[(e)k]:t\" \"$1[1][2]\" \"$9[1]\" \"$~1[2]\" \"$a[1][1]\" \"$h[k][1]\"; }; a=(xy z); typeset -A h=(k vw); f abc d", 0, "abc[1] d[(e)k]:t abc[1][2] [1] abc[2] xy[1] vw[1]\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[k-2]=dash; h[k.]=dot; print -r -- $h[$n-$i] \"$h[$n.]\" ${h[$n$i]}. ${h[$n-2]} $a[$i-1] $a[$i$e] \"$a[-1]\" $a[-4] \"<$a[-5]>\"", 0, "dash dot . dash x b c d x <>\n", ""),
    ("f() { local -h argv; argv=(q r); shift argv; print -r -- $argv / $1 $#; }; f 1 2 3", 0, "r / 1 3\n", ""),
    ("f() { local -A h; h=(a 1); unset h; h[2]=v; typeset -p h; }; f; typeset -A g; unset g; g[k+1]=v; typeset -p g", 0, "typeset -a h=( '' v )\ntypeset -a g=( v )\n", ""),
    ("f() { local argv; argv=(q r); print -r -- $argv $1; shift argv; print -r -- $argv $# $1; }; f 1 2 3", 0, "q r q\nr 1 r\n", ""),
    ("path=(/x /y); print -r -- $path[1] $#path; path+=(/z); shift path; [[ $PATH = /y?/z ]] && print tied; fpath=(/f); print -r -- $FPATH; cdpath=(/c /d); print -r -- $cdpath", 0, "/x 2\ntied\n/f\n/c /d\n", ""),
    ("f() { local path; path=(a b); [[ $PATH = a?b ]] && print -r -- $path; local -h fpath; fpath=(q); print -r -- $FPATH $fpath; }; PATH=/p FPATH=/f; f; print -r -- $path $fpath", 0, "a b\n/f q\n/p /f\n", ""),
    ("false; print -r -- $? $status; true | false; print -r -- $pipestatus $#pipestatus; print -r -- $_; IFS=x; s=\"1x2\"; print -rl -- ${=s}; IFS=y; s=\"1y2\"; print -rl -- ${=s} \"$*\"", 0, "1 1\n0 1 2\n2\n1\n2\n1\n2\n\n", ""),
    ("zmodload zsh/parameter; f() { :; }; print -r -- $+functions[f] $functions[f] $+functions[g] $options[glob] $+aliases[zz]; functions[g]=\"print hi\"; g; options[glob]=off; print -r -- $options[glob]; alias zz=q; print -r -- $aliases[zz]", 0, "1 \t: 0 on 0\nhi\noff\nq\n", ""),
    ("SECONDS=5; s=$SECONDS; print -r -- $s; RANDOM=1; a=$RANDOM; RANDOM=1; [[ $a = $RANDOM ]] && print same; LINENO=7; OPTIND=3; print -r -- $OPTIND; HISTSIZE=0; print -r -- $HISTSIZE; HOME=/h; print -r -- ~ $HOME", 1, "5\nsame\n", "zsh:1: read-only variable: LINENO\n"),
    ("match=(1 2); [[ abc = (#b)(a)* ]]; setopt extendedglob; [[ abc = (#b)(a)(b)* ]] && print -r -- $match $mbegin $mend; [[ xyz = (#m)y* ]] || [[ xyz = *(#m)yz ]]; print -r -- $MATCH; REPLY=r; reply=(1); print -r -- $REPLY $reply", 0, "a b 1 2 1 2\nxyz\nr 1\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; f() { local s=in a; a=(1); print -r -- $s $a; s=x; a=(2 3); g; print -r -- $s $a; }; g() { s+=g; a+=(g); h[g]=g; }; f; print -r -- $s $a $h[g]", 0, "in 1\nxg 2 3 g\nstr x b c d g\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; ( s=sub; a=(sub); h[k]=sub; shift a; print -r -- $s $#a $h[k] ); print -r -- $s $#a $h[k]; print -r -- $(s=c; h[k]=c; print -r -- $s $h[k]) $s $h[k]", 0, "sub 0 sub\nstr 4 v\nc c str v\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; s=pre a=(1) true; print -r -- $s $a; s=pre eval \"print -r -- \\$s; s=mid; print -r -- \\$s\"; print -r -- $s; f() { print -r -- $s; s=body; }; s=pre f; print -r -- $s", 0, "str x b c d\npre\nmid\nstr\npre\nstr\n", ""),
    ("zmodload zsh/param/private; f() { private s=p a; a=(1 2); s=q; a=(3); print -r -- $s $a; g; print -r -- $s $a; }; g() { print -r -- \"<$s>\"; s=g; a=(g); }; s=0; a=(0); f; print -r -- $s $a", 1, "", "f: a: attempt to assign array value to non-array\n"),
    ("f() { emulate -L ksh; local a; a=(1 2 3); print -r -- $a ${a[1]} ${a[@]}; a=new; print -r -- ${a[@]}; }; f", 0, "1 2 1 2 3\nnew 2 3\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; s+=1; s+=(q); typeset -p s; a+=z; a+=(y); a+=(); typeset -p a; a=($a[2] \"$a[@]\"); typeset -p a; s=x; s=$s$s; typeset -p s; e+=; e+=q; print -r -- $e", 0, "typeset -a s=( str1 q )\ntypeset -a a=( x 'b c' '' d z y )\ntypeset -a a=( 'b c' x 'b c' '' d z y )\ntypeset s=xx\nq\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; a[2]=(m n); a[1]=; a[9]=far; typeset -p a; a[2,3]=(); typeset -p a; a[1]+=x; a[-1]+=(y z); typeset -p a; shift 2 a; typeset -p a; shift -p a; typeset -p a; shift 99 a 2>/dev/null; print -r -- $? $#a; shift -- 1 a h; print -r -- $?", 0, "typeset -a a=( '' m n '' d '' '' '' far )\ntypeset -a a=( '' '' d '' '' '' far )\ntypeset -a a=( x '' d '' '' '' far y z )\ntypeset -a a=( d '' '' '' far y z )\ntypeset -a a=( d '' '' '' far y )\n1 6\n0\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[k]+=2; h[new]+=x; h[$n$n]=kk; h[$n-$i]=ki; h[${s}/$s]=p; h[$((i+1))]=m; h[$(print -n sub)]=c; h[`print -n back`]=b; h[\"$n\"]=quoted; typeset -p h", 0, "typeset -A h=( ['\"k\"']=quoted [1]=one [3]=m [a-b]=ab [back]=b [k]=v2 ['k 2']=w [k-2]=ki [kk]=kk [new]=x [str/str]=p [sub]=c )\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[(e)*]=star; h[(e)$n*]=s2; h[$e]=empty; h[a b]=sp; typeset -p h", 1, "", "zsh:1: bad pattern: h[a\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[*]=1", 1, "", "zsh:1: h: attempt to set slice of associative array\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[(r)v]=1", 1, "", "zsh:1: h: attempt to set slice of associative array\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[(i)k]=1", 1, "", "zsh:1: h: attempt to set slice of associative array\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[(R)v]=1", 1, "", "zsh:1: h: attempt to set slice of associative array\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[k]=(1 2)", 1, "", "zsh:1: h: attempt to set slice of associative array\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[]=1", 1, "", "zsh:1: not an identifier: h[]\n"),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[${n::=z}]=$n; h[${h[made]::=1}]=2; typeset -p h; print -r -- $n", 0, "typeset -A h=( [1]=2 [a-b]=ab [k]=v ['k 2']=w [made]=1 [z]=k )\nz\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; h[${h[made]::=1}]+=2; h[k]=$h[k]$h[k]; h[$h[k]]=$h[k]; typeset -p h", 0, "typeset -A h=( [1]=one2 [a-b]=ab [k]=vv ['k 2']=w [made]=1 [vv]=vv )\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; f() { local -A h; h[$n]=in; h[$n.$n]=in; typeset -p h; g; typeset -p h; }; g() { h[$n-g]=g; }; f; typeset -p h", 0, "typeset -A h=( [k]=in [k.k]=in )\ntypeset -A h=( [k]=in [k-g]=g [k.k]=in )\ntypeset -A h=( [1]=one [a-b]=ab [k]=v ['k 2']=w )\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; typeset -A c; c=(\"${(@kv)h}\"); c[$n$i]=1; h[$i$n]=1; typeset -p c h", 0, "typeset -A c=( [1]=one [a-b]=ab [k]=v ['k 2']=w [k2]=1 )\ntypeset -A h=( [1]=one [2k]=1 [a-b]=ab [k]=v ['k 2']=w )\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; for q in $a \"$a[@]\"; do print -r -- \"<$q>\"; done; for q (1 2) h[$q$q]=$q; typeset -p h; read s <<< \"a line\"; print -r -- $s; read -A a <<< \"a line\"; print -r -- $a[2] $#a; print -v s hello; print -r -- $s; printf -v s %d 3; print -r -- $s", 0, "<x>\n<b c>\n<d>\n<x>\n<b c>\n<>\n<d>\ntypeset -A h=( [1]=one [11]=1 [22]=2 [a-b]=ab [k]=v ['k 2']=w )\na line\nline 2\nhello\n3\n", ""),
    ("a=(\"\" x y \"\"); print -rl -- p$a; print -rl -- $a[1]p$a[2] \"$a[1]\" $a[1]; a=(\"\" \"\"); print -rl -- \"<\"$a\">\" p$a \"p$a[@]q\"", 0, "p\nx\ny\npx\n\n<\n>\np\np\nq\n", ""),
    ("IFS=:-; a=(1 2 \"\" 3); h=1; x=\"$a[@]\"; print -r -- \"$x\"; x=$a; print -r -- \"$x\"; print -r -- \"${x:-$a[@]}\" \"${u:-$a[@]}\" ${u:-$a[@]} \"${u:-\"$a[@]\"}\"; read -r l <<< \"$a[@]\"; print -r -- $l; x[1]=\"$a[@]\"; print -r -- \"$x\"", 0, "1:2::3\n1:2::3\n1:2::3 1 2  3 1 2 3 1 2  3\n1:2::3\n1:2::3:2::3\n", ""),
    ("a=(1 2 3) s=\"x y\" e=; t='$a \"$a\" $s \"$s\" $a[2] $s[1]'; print -rl -- ${(e)t} \"${(e)t}\"; setopt shwordsplit; print -rl -- ${(e)t} \"${(e)t}\"; setopt globsubst; s=\"x*\"; print -rl -- \"${(e)t}\"", 0, "1\n2\n3 \"1\n2\n3\" x y \"x y\" 2 x\n1 2 3 \"1 2 3\" x y \"x y\" 2 x\n1\n2\n3\n\"1\n2\n3\"\nx\ny\n\"x\ny\"\n2\nx\n1 2 3 \"1 2 3\" x y \"x y\" 2 x\n1 2 3 \"1 2 3\" x* \"x*\" 2 x\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; x=$a; typeset -p x; x=\"$a[@]\"; typeset -p x; x=$a[2]; typeset -p x; x=($a[2] $e \"$e\" p$e\"\" $h[no] \"$h[no]\"); typeset -p x; x=(\"$a[@]$s\"); typeset -p x; x=(p\"$a[@]\"q); typeset -p x", 0, "typeset x='x b c  d'\ntypeset x='x b c  d'\ntypeset x='b c'\ntypeset -a x=( 'b c' '' p '' )\ntypeset -a x=( x 'b c' '' dstr )\ntypeset -a x=( px 'b c' '' dq )\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; case $s in (str) print yes;; esac; case str in ($s) print yes;; esac; s=\"s*\"; case str in ($s) print yes;; (*) print no;; esac; case str in ($~s) print yes;; esac; [[ $s = \"s*\" && -n $a[2] && -z $a[3] && -z $e ]] && print ok; [[ x = $a[1] ]] && print ok", 0, "yes\nyes\nno\nyes\nok\nok\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -r -- {$s,$i} ${s}{1,2} \"${s}${e}${i}\" ${a}x x${a}; while read -r l; do print -r -- $l; done <<E\n$s ${a[2]} \"$a\" $a[@] $h[k] \\$s\nE\n", 0, "str 2 str1 str2 str2 x b c dx xx b c d\nstr b c \"x b c  d\" x b c  d v $s\n", ""),
    ("s=str; e=; a=(x \"b c\" \"\" d); typeset -A h=(k v \"k 2\" w 1 one a-b ab); i=2; n=k; print -r -- $(( $i + ${i} * $#a + $a[(i)x] )) $(( $h[1] )) 2>&1; one=5; print -r -- $(( $h[1] ))", 0, "11 0\n5\n", ""),
    ("a=(${(s: :)$(print -r -- {1..40})}); print -r -- $a[40] $a[$#a] ${a[17]} $#a; shift 38 a; print -r -- $a; b=($a); b[1]=q; print -r -- $a $b", 0, "40 40 17 40\n39 40\n39 40 q 40\n", ""),
    ("s=$'\\xff\\x00b'; a=(\"$s\"); typeset -A h; h[$s]=$s; print -rn -- ${(q)s} ${(q)a[1]}; [[ $h[$s] = $s && ${#s} = 3 ]] && print ok", 0, "$'\\377'$'\\0'b $'\\377'$'\\0'bok\n", ""),
    ("setopt extendedglob; for p in '*' '' '*a*' 'a*' '*a' '?' '??' 'a?c' '[a-c]*' '[^a]*' '*[[:digit:]]' 'a*b*c' '*.*' '(#i)ABC' '(#l)ABC' 'a**c' '*é*' 'é' '?é' '[é]*' '.*' '(#a1)abd' '(#s)a*' '*c(#e)' '\\**' '[*]*' 'a(b)c' 'a\\bc'; do for w in '' a abc abbc a.c 'x y' é aé éa .a '*' '*a' 3 a3 ABC c 'a*'; do [[ $w = ${~p} ]] && print -rn -- \"$p:$w \"; done; done; print", 0, "*: *:a *:abc *:abbc *:a.c *:x y *:é *:aé *:éa *:.a *:* *:*a *:3 *:a3 *:ABC *:c *:a* : *a*:a *a*:abc *a*:abbc *a*:a.c *a*:aé *a*:éa *a*:.a *a*:*a *a*:a3 *a*:a* a*:a a*:abc a*:abbc a*:a.c a*:aé a*:a3 a*:a* *a:a *a:éa *a:.a *a:*a ?:a ?:é ?:* ?:3 ?:c ??:aé ??:éa ??:.a ??:*a ??:a3 ??:a* a?c:abc a?c:a.c [a-c]*:a [a-c]*:abc [a-c]*:abbc [a-c]*:a.c [a-c]*:aé [a-c]*:a3 [a-c]*:c [a-c]*:a* [^a]*:x y [^a]*:é [^a]*:éa [^a]*:.a [^a]*:* [^a]*:*a [^a]*:3 [^a]*:ABC [^a]*:c *[[:digit:]]:3 *[[:digit:]]:a3 a*b*c:abc a*b*c:abbc *.*:a.c *.*:.a (#i)ABC:abc (#i)ABC:ABC (#l)ABC:ABC a**c:abc a**c:abbc a**c:a.c *é*:é *é*:aé *é*:éa é:é ?é:aé [é]*:é [é]*:éa .*:.a (#a1)abd:abc (#s)a*:a (#s)a*:abc (#s)a*:abbc (#s)a*:a.c (#s)a*:aé (#s)a*:a3 (#s)a*:a* *c(#e):abc *c(#e):abbc *c(#e):a.c *c(#e):c \\**:* \\**:*a [*]*:* [*]*:*a a(b)c:abc \n", ""),
    ("setopt kshglob; for p in '*' 'a@(b)c' '+(a)' '!(a)' '?(a)b' '?a' '*(b)'; do for w in a aa abc ab b bb ca ''; do [[ $w = ${~p} ]] && print -rn -- \"$p:$w \"; done; done; print", 0, "*:a *:aa *:abc *:ab *:b *:bb *:ca *: a@(b)c:abc +(a):a +(a):aa !(a):aa !(a):abc !(a):ab !(a):b !(a):bb !(a):ca !(a): ?(a)b:ab ?(a)b:b ?a:aa ?a:ca *(b):b *(b):bb *(b): \n", ""),
    ("w=$'\\xff'; for p in '*' '?' '??' 'a*' '[^a]' '[^a]*'; do [[ $w = ${~p} ]] && print -rn -- \"$p \"; [[ a$w = ${~p} ]] && print -rn -- \"a:$p \"; done; print", 0, "* a:* ? a:?? a:a* [^a] [^a]* \n", ""),
    ("disable -p '*'; [[ abc = a* ]] || print no; [[ 'a*' = a* ]] && print yes; enable -p '*'; [[ abc = a* ]] && print yes; disable -p '?'; [[ abc = a?c ]] || print no", 0, "no\nyes\nyes\nno\n", ""),
    ("w='a b'; [[ $w = [[:IFS:]]* ]] || print no; [[ $w = a[[:IFS:]]b ]] && print yes; IFS=b; [[ $w = a[[:IFS:]]b ]] || print no; WORDCHARS=-; [[ - = [[:WORD:]] ]] && print word; WORDCHARS=; [[ - = [[:WORD:]] ]] || print no", 0, "no\nyes\nno\nword\nno\n", ""),
    ("x=/usr/lib/x.tar.gz; print -r -- ${x#*/} ${x##*/} ${x%.*} ${x%%.*} ${x/l*b/L} ${x//?s/S} ${(M)x#*r} ${(S)x#u*r}; a=(ab cb cc); print -r -- ${a:#*b} ${(M)a:#c?} ${a[(I)c*]} ${a[(r)*c]} ${a#?} ${a/b/X}", 0, "usr/lib/x.tar.gz x.tar.gz /usr/lib/x.tar /usr/lib/x /usr/L/x.tar.gz /Sr/lib/x.tar.gz /usr //lib/x.tar.gz\ncc cb cc 3 cc b b c aX cX cc\n", ""),
];
