//! Assignments to elements of arrays change the array where it lies. The
//! answers are those of zsh 5.9.3.
use super::{Data, Descriptors, Runtime, eval, new_runtime};
use crate::params::ARRAY_COPIES;

fn run(state: &mut Runtime, script: &str) {
    crate::session::run_script(script, "test", state, Descriptors::new());
}

/// Where an element keeps its text, and the text.
type Element = (*const u8, String);

fn elements(state: &Runtime) -> Vec<Element> {
    match &state.variables.get("a").unwrap().data {
        Data::Array(values) => values
            .iter()
            .map(|v| (v.as_ptr(), String::from_utf8(v.clone()).unwrap()))
            .collect(),
        _ => unreachable!("an array"),
    }
}

/// Run `script` with `a=(e1 .. e40)`. Gives the number of arrays copied, and
/// the elements before and after.
fn change(before: &str, script: &str) -> (usize, Vec<Element>, Vec<Element>) {
    let mut state = new_runtime("zsh", std::env::temp_dir(), &[]);
    run(&mut state, &format!("a=(e{{1..40}}); {before}"));
    let old = elements(&state);
    ARRAY_COPIES.set(0);
    run(&mut state, script);
    (ARRAY_COPIES.get(), old, elements(&state))
}

fn first_texts(elements: &[Element]) -> String {
    let texts: Vec<_> = elements.iter().take(4).map(|(_, text)| &**text).collect();
    texts.join(" ")
}

#[test]
fn an_element_is_written_without_a_copy_of_the_array() {
    for (before, script, kept, texts) in [
        ("", "a[2]=x", 39, "e1 x e3 e4"),
        ("i=2", "a[i]=x; a[$i+1]=y", 38, "e1 x y e4"),
        ("", "a[2]+=x", 39, "e1 e2x e3 e4"),
        ("", "a[-39]=x", 39, "e1 x e3 e4"),
        ("", "a[$#a+1]=x; a[2]=y", 39, "e1 y e3 e4"),
        ("", "a[45]=x; a[2]=y", 39, "e1 y e3 e4"),
        ("", "a[2,3]=(x y)", 38, "e1 x y e4"),
        ("", "a[2,3]=(x y z)", 38, "e1 x y z"),
        ("", "a[2,3]=()", 38, "e1 e4 e5 e6"),
        ("", "a[(i)e2]=x; a[(r)e3]=y", 38, "e1 x y e4"),
        ("", "a[1+1]=x; a[(e)3]=y", 38, "e1 x y e4"),
        ("", "(( a[2] = 7 )); (( a[42] = 1 ))", 39, "e1 7 e3 e4"),
        ("", "(( a[2] = 2.5 ))", 39, "e1 2.5 e3 e4"),
        ("", "read 'a[2]' <<< x", 39, "e1 x e3 e4"),
        ("", "f() { a[2]=x }; f", 39, "e1 x e3 e4"),
        ("", "for i in 2 3 4; do a[i]=x$i; done", 37, "e1 x2 x3 x4"),
        ("typeset -U a", "a[2]=x; a[3]=e1", 38, "e1 x e4 e5"),
        ("export a", "a[2]=x", 39, "e1 x e3 e4"),
        ("setopt allexport", "a[2]=x; a[3]=y", 38, "e1 x y e4"),
        ("setopt ksharrays", "a[1]=x; a=y", 38, "y x e3 e4"),
        (
            "setopt warnnestedvar",
            "f() { a[2]=x }; f",
            39,
            "e1 x e3 e4",
        ),
        (
            "setopt warncreateglobal",
            "f() { a[2]=x }; f",
            39,
            "e1 x e3 e4",
        ),
    ] {
        let (copies, old, new) = change(before, script);
        // An address alone may have been given out again.
        let same = new.iter().filter(|element| old.contains(element)).count();
        assert_eq!(
            (copies, same, &*first_texts(&new)),
            (0, kept, texts),
            "{before}; {script}"
        );
    }
}

/// An expression that comes again writes its number into the element itself.
#[test]
fn arithmetic_writes_into_the_element_itself() {
    for (script, texts) in [
        ("(( a[2]++ ))", "e1 24 e3 e4"),
        ("(( ++a[-39] ))", "e1 24 e3 e4"),
        ("(( a[2] = 11 ))", "e1 11 e3 e4"),
        ("(( a[i+1] += 1 ))", "e1 24 e3 e4"),
    ] {
        let before = format!("i=1; a[2]=20; repeat 3 {script}");
        let (copies, old, new) = change(&before, script);
        assert_eq!((copies, &*first_texts(&new)), (0, texts), "{script}");
        let places = |elements: &[Element]| elements.iter().map(|e| e.0).collect::<Vec<_>>();
        assert_eq!(places(&new), places(&old), "{script}");
    }
}

/// What a local or a subshell stands for keeps its elements: the first
/// assignment copies them, once.
#[test]
fn an_array_that_another_holds_is_copied_once() {
    let mut state = new_runtime("zsh", std::env::temp_dir(), &[]);
    run(&mut state, "a=(e{1..40})");
    let old = elements(&state);
    let held = state.variables.clone();
    ARRAY_COPIES.set(0);
    run(&mut state, "a[2]=x; a[3]=y; (( a[4] = 5 ))");
    assert_eq!(ARRAY_COPIES.get(), 1);
    let new: Vec<_> = elements(&state).into_iter().map(|(_, text)| text).collect();
    assert_eq!(new[..5], ["e1", "x", "y", "5", "e5"]);
    state.variables = held;
    assert_eq!(elements(&state), old);
}

fn compare(cases: &[(&str, i32, &str, &str)]) {
    let mut found = Vec::new();
    for &(script, status, out, err) in cases {
        let (ended, stdout, stderr) = eval(script);
        let actual = (ended.last, stdout.as_str(), stderr.as_str());
        if actual != (status, out, err) {
            found.push(format!(
                "{script}\n  want {:?}\n  got {actual:?}",
                (status, out, err)
            ));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn elements_are_assigned_as_in_zsh() {
    compare(CASES);
}

#[cfg(unix)]
#[test]
fn elements_of_paths_are_assigned_as_in_zsh() {
    compare(PATHS);
}

#[rustfmt::skip]
const CASES: &[(&str, i32, &str, &str)] = &[
    (r#"a=(1 2 3); typeset -r a; a[2]=x; print "$? $a""#, 1, "", "zsh:1: read-only variable: a\n"),
    (r#"a=(1 2 3); typeset -r a; (( a[2] = 5 )); print "$? $a""#, 0, "2 1 2 3\n", "zsh:1: read-only variable: a\n"),
    (r#"a=(1 2 3); typeset -r a; a[2]+=x; print no"#, 1, "", "zsh:1: read-only variable: a\n"),
    (r#"a=(1 2 3); typeset -r a; a[1,2]=(x y); print no"#, 1, "", "zsh:1: read-only variable: a\n"),
    (r#"a=(1 2 3); readonly a; read "a[2]" <<<x; print "$? $a""#, 1, "", "zsh:1: read-only variable: a\n"),
    (r#"typeset -U a; a=(1 2 3 4); a[2]=4; print -r -- $a $#a"#, 0, "1 4 3 3\n", ""),
    (r#"typeset -U a; a=(1 2 3 4); a[4]=2; print -r -- $a $#a"#, 0, "1 2 3 3\n", ""),
    (r#"typeset -U a; a=(1 2 3 4); a[2]=z; a[-1]=z; print -r -- $a $#a"#, 0, "1 z 3 3\n", ""),
    (r#"typeset -U a; a=(1 2 3 4); (( a[2] = 4 )); print -r -- $a $#a"#, 0, "1 4 3 3\n", ""),
    (r#"typeset -U a; a=(1 2 3 4); (( a[1]++ )); print -r -- $a $#a"#, 0, "2 3 4 3\n", ""),
    (r#"typeset -U a; a=(1 2 3 4); a[2,3]=(4 1); print -r -- $a $#a"#, 0, "1 4 2\n", ""),
    (r#"typeset -U a; a=(1 12 3 4); a[1]+=2; print -r -- $a $#a"#, 0, "12 3 4 3\n", ""),
    (r#"typeset -U a; a=(1 2 3); a[6]=x; print -r -- ${(qq)a} $#a"#, 0, "'1' '2' '3' '' 'x' 5\n", ""),
    (r#"typeset -T S s; s=(a b c); s[2]=x; print -r -- $S $s; S=q:r:t; s[1]=z; print -r -- $S; (( s[2] = 7 )); print $S"#, 0, "a:x:c a x c\nz:r:t\nz:7:t\n", ""),
    (r#"typeset -T S s; s=(a b c); s[-1]+=x; s[1,2]=(m n); print -r -- $S; s[5]=e; print -r -- $S $#s"#, 0, "m:n:cx\nm:n:cx::e 5\n", ""),
    (r#"typeset -UT S s; s=(a b c); s[2]=c; print -r -- $S $#s"#, 0, "a:c 2\n", ""),
    (r#"typeset -T S s ,; s=(a b c); s[2]=x; print -r -- $S"#, 0, "a,x,c\n", ""),
    (r#"setopt ksharrays; a=(1 2 3); a[1]=x; print -r -- ${a[*]}; a[0]=y; print -r -- ${a[*]}; a=z; print -r -- ${a[*]}; a+=w; print -r -- ${a[*]}"#, 0, "1 x 3\ny x 3\nz x 3\nzw x 3\n", ""),
    (r#"setopt ksharrays; a=(1 2 3); (( a[1] = 9 )); (( a[0]++ )); (( a[-1] = 7 )); print -r -- ${a[*]}; (( a = 5 )); print -r -- ${a[*]}"#, 0, "2 9 7\n5 9 7\n", ""),
    (r#"setopt ksharrays; a=(1 2 3); a[3]=x; a[5]=y; print -r -- ${#a[*]} ${(qq)a[@]}; a[1,2]=(m n o); print -r -- ${a[*]}"#, 0, "6 '1' '2' '3' 'x' '' 'y'\n1 m n o x y\n", ""),
    (r#"setopt ksharrays; a=(1 2 3); i=1; a[i]=x; a[$i+1]=y; a[-3]=z; print -r -- ${a[*]}"#, 0, "z x y\n", ""),
    (r#"setopt kshzerosubscript; a=(1 2 3); a[0]=x; print -r -- $a; (( a[0] = 4 )); print -r -- $a"#, 0, "x 2 3\n4 2 3\n", ""),
    (r#"a=(1 2 3); a[7]=x; print -r -- $#a ${(qq)a}"#, 0, "7 '1' '2' '3' '' '' '' 'x'\n", ""),
    (r#"a=(1 2 3); (( a[6] = 4 )); print -r -- $#a ${(qq)a}"#, 0, "6 '1' '2' '3' '' '' '4'\n", ""),
    (r#"a=(1 2 3); a[$#a+1]=x; a[$#a+1]=y; print -r -- $#a $a"#, 0, "5 1 2 3 x y\n", ""),
    (r#"a=(1 2 3); a[4]=x; a[5]+=y; a[7]+=z; print -r -- $#a ${(qq)a}"#, 0, "7 '1' '2' '3' 'x' 'y' '' 'z'\n", ""),
    (r#"a=(1 2 3); a[-1]=x; a[-3]=y; print -r -- $a"#, 0, "y 2 x\n", ""),
    (r#"a=(1 2 3); a[-4]=x; print -r -- $#a $a"#, 0, "4 x 1 2 3\n", ""),
    (r#"a=(1 2 3); a[-5]=x; print -r -- $#a $a"#, 0, "4 x 1 2 3\n", ""),
    (r#"a=(1 2 3); (( a[-1] = 8 )); (( a[-3]-- )); print -r -- $a"#, 0, "0 2 8\n", ""),
    (r#"a=(1 2 3); (( a[-4] = 8 )); print -r -- $a"#, 0, "8 1 2 3\n", ""),
    (r#"a=(1 2 3); (( a[-6] = 8 )); print -r -- $a"#, 0, "8 1 2 3\n", ""),
    (r#"a=(1 2 3); a[0]=x; print no"#, 1, "", "zsh:1: a: assignment to invalid subscript range\n"),
    (r#"a=(1 2 3); (( a[0] = 4 )); print "$? $a""#, 0, "2 1 2 3\n", "zsh:1: a: assignment to invalid subscript range\n"),
    (r#"a=(1 2 3); a[0,1]=x; print -r -- $a"#, 0, "x 2 3\n", ""),
    (r#"a=(x y z x); a[(i)x]=Q; print -r -- $a; a[(I)x]=R; print -r -- $a; a[(i)nope]=N; print -r -- $a $#a"#, 0, "Q y z x\nQ y z R\nQ y z R N 5\n", ""),
    (r#"a=(x y z x); a[(r)y]=Q; a[(R)x]=R; print -r -- $a; a[(r)nope]=N; print -r -- $a"#, 0, "x Q z R\nx Q z R N\n", ""),
    (r#"a=(x y z x); a[(i)y,(I)x]=(1 2); print -r -- $a"#, 1, "", "zsh:1: invalid subscript\n"),
    (r#"a=(x y z x); a[(in:2:)x]=Q; print -r -- $a; a[(ib:2:)Q]=W; print -r -- $a"#, 0, "x y z Q\nx y z W\n", ""),
    (r#"a=(x y z); a[(I)nope]=Q; print -r -- $a"#, 0, "Q x y z\n", ""),
    (r#"a=(x y z); a[(i)y]+=Q; print -r -- $a"#, 0, "x 2Q z\n", ""),
    (r#"a=(x y z); a[(e)2]=Q; print -r -- $a"#, 0, "x Q z\n", ""),
    (r#"a=(1 2 3); a[$((a[1]=2))]=x; print -r -- $a"#, 0, "2 x 3\n", ""),
    (r#"a=(1 2 3); a[a[1]=3]=x; print -r -- $a"#, 0, "3 2 x\n", ""),
    (r#"a=(1 2 3); a[a[1]++]=x; print -r -- $a"#, 0, "x 2 3\n", ""),
    (r#"a=(1 2 3); a[a[4]=2]=x; print -r -- $a"#, 0, "1 x 3 2\n", ""),
    (r#"a=(1 2 3); (( a[a[1]++] = 7 )); print -r -- $a"#, 0, "7 2 3\n", ""),
    (r#"a=(1 2 3); (( a[a[2]=3] += 7 )); print -r -- $a"#, 0, "1 3 10\n", ""),
    (r#"a=(1 2 3); a[(n:a[1]=2:i)3]=x; print -r -- $a"#, 0, "2 2 3 x\n", ""),
    (r#"a=(1 2 3 3); a[(n:a[1]=2:i)3]=x; print -r -- $a"#, 0, "2 2 3 x\n", ""),
    (r#"a=(1 2 3); a[(i)$((a[3]=1))]=x; print -r -- $a"#, 0, "x 2 1\n", ""),
    (r#"a=(1 2 3); a[${a[3]::=2}]=x; print -r -- $a"#, 0, "1 x 2\n", ""),
    (r#"a=(1 2 3); a[1,$((a[1]=2))]=(x y z); print -r -- $a"#, 0, "x y z 3\n", ""),
    (r#"a=(1 2 3); f() { a=(7 8 9 10); (( 2 )) }; functions -M f 0 0; a[$((f()))]=x; print -r -- $a"#, 0, "7 x 9 10\n", ""),
    (r#"a=(1 2 3); a[2]=$((a[1]=9))$a[1]; print -r -- $a"#, 0, "9 99 3\n", ""),
    (r#"a=(1 2 3); b=("${a[@]}"); a[2]=x; b[1]=y; print -r -- $a / $b"#, 0, "1 x 3 / y 2 3\n", ""),
    (r#"a=(1 2 3); b=($a); a[1,2]=(x y); (( a[3]++ )); print -r -- $a / $b"#, 0, "x y 4 / 1 2 3\n", ""),
    (r#"a=(1 2 3); (a[2]=x; print -r -- $a); print -r -- $a"#, 0, "1 x 3\n1 2 3\n", ""),
    (r#"a=(1 2 3); x=$(a[2]=x; print -r -- $a); print -r -- $x $a"#, 0, "1 x 3 1 2 3\n", ""),
    (r#"a=(1 2 3); for x in $a; do a[2]=q$x; print -r -- $x $a; done"#, 0, "1 1 q1 3\n2 1 q2 3\n3 1 q3 3\n", ""),
    (r#"a=(1 2 3); for x in "${a[@]}"; do a[$x]=q; (( a[3] = 7 )); print -r -- $x $a; done"#, 0, "1 q 2 7\n2 q q 7\n3 q q 7\n", ""),
    (r#"a=(1 2 3); f() { local a=(7 8 9); a[2]=x; (( a[3]++ )); print -r -- $a }; f; print -r -- $a"#, 0, "7 x 10\n1 2 3\n", ""),
    (r#"a=(1 2 3); f() { local -a a; a[2]=x; print -r -- ${(qq)a} }; f; print -r -- $a"#, 0, "'' 'x'\n1 2 3\n", ""),
    (r#"a=(1 2 3); f() { a[2]=x; (( a[3]++ )) }; f; print -r -- $a"#, 0, "1 x 4\n", ""),
    (r#"a=(1 2 3); f() { local a=(4 5); g; print -r -- $a }; g() { a[1]=x; a[-1]+=y }; f; print -r -- $a"#, 0, "x 5y\n1 2 3\n", ""),
    (r#"a=(1 2 3); f() { typeset -g a[2]=x; }; f; print -r -- $a"#, 0, "1 x 3\n", ""),
    (r#"a=(1 2 3); f() { typeset a[2]=x; print -r -- $a }; f; print -r -- $a"#, 1, "", "f:typeset: a[2]: can't create local array elements\n"),
    (r#"zmodload zsh/param/private; a=(1 2 3); f() { private -a a; a=(7 8); a[2]=x; g; print -r -- $a }; g() { a[1]=y }; f; print -r -- $a"#, 0, "7 x\ny 2 3\n", ""),
    (r#"setopt allexport; a=(1 2 3); a[2]=x; typeset -p a; (( a[1] = 5 )); print -r -- $a ${(t)a}"#, 0, "typeset -ax a=( 1 x 3 )\n5 x 3 array-export\n", ""),
    (r#"a=(1 2 3); a[1,2]=(x y); a[3,3]=(z); print -r -- $a; a[2,3]=(p q r s); print -r -- $a; a[2,4]=(); print -r -- $a $#a"#, 0, "x y z\nx p q r s\nx s 2\n", ""),
    (r#"a=(1 2 3 4); a[2,-2]=(x y); print -r -- $a; a[2,3]=x; print -r -- $a; a[2,1]=(i j); print -r -- $a; a[-2,-1]=(k l); print -r -- $a"#, 0, "1 x y 4\n1 x 4\n1 i j x 4\n1 i j k l\n", ""),
    (r#"a=(1 2 3); a[2]=(); print -r -- $a $#a; a[1]=(p q); print -r -- $a; a[@]=(7 8); print -r -- $a; a[*]=9; print -r -- $a"#, 0, "1 3 2\np q 3\n7 8\n9\n", ""),
    (r#"a=(1 2 3); a[2]+=(p q); print -r -- $a; a[1,2]+=(m); print -r -- $a; a[1,2]+=z; print -r -- $a; a[-1]+=(e); print -r -- $a"#, 0, "1 2 p q 3\n1 2 m p q 3\n1 2z m p q 3\n1 2z m p q 3 e\n", ""),
    (r#"unset a; a[3]=x; print -r -- ${(t)a} ${(qq)a}; unset b; (( b[2] = 5 )); print -r -- ${(t)b} ${(qq)b}"#, 0, "array '' '' 'x'\narray '' '5'\n", ""),
    (r#"a=; a[2]=x; print -r -- $a; a=abc; a[2]=X; (( a[1] = 7 )); print -r -- $a"#, 0, "x\n7Xc\n", ""),
    (r#"integer a=(1 2); a[2]=5; print -r -- $a"#, 1, "", "zsh:integer:1: a: inconsistent type for assignment\n"),
    (r#"integer i=2; a=(1 2 3); a[i]=x; a[$i]+=y; print -r -- $a; typeset -i 16 h=3; a[h]=z; a[$h]+=w; print -r -- $a"#, 0, "1 xy 3\n1 xy zw\n", ""),
    (r#"typeset -Z3 i=2; a=(1 2 3); a[i]=x; print -r -- $a; typeset -F f=3; a[f]=y; print -r -- $a; i=0x2; a[i]=z; print -r -- $a"#, 0, "1 x 3\n1 x y\n1 z y\n", ""),
    (r#"i=j; j=3; a=(1 2 3); a[i]=x; print -r -- $a; i='1+1'; a[i]=y; a[$i]+=z; print -r -- $a; unset n; a[n+1]=w; print -r -- $a"#, 0, "1 2 x\n1 yz x\nw yz x\n", ""),
    (r#"i=010; a=({1..12}); a[i]=x; print -r -- $a; setopt octalzeroes; a[i]=y; print -r -- $a"#, 0, "1 2 3 4 5 6 7 8 9 x 11 12\n1 2 3 4 5 6 7 y 9 x 11 12\n", ""),
    (r#"i=; a=(1 2 3); a[i]=x; print no"#, 1, "", "zsh:1: a: assignment to invalid subscript range\n"),
    (r#"i=4294967298; a=(1 2 3); a[i]=x; print -r -- $a; a[4294967297]=y; print -r -- $a; (( a[4294967299] = 5 )); print -r -- $a"#, 0, "1 x 3\ny x 3\ny x 5\n", ""),
    (r#"setopt nounset; a=(1 2 3); a[2]=x; a[zz]=y; print -r -- $a"#, 1, "", "zsh:1: zz: parameter not set\n"),
    (r#"a=(1 2 3); (( a[2] = 16#ff )); print -r -- $a; (( a[1] = [#16] 255 )); print -r -- $a; (( a[3] = 2.5 )); print -r -- $a; (( a[3]++ )); print -r -- $a"#, 0, "1 255 3\n16#FF 255 3\n16#FF 255 2.5\n16#FF 255 3.5\n", ""),
    (r#"setopt cbases; a=(1 2 3); (( a[2] = 16#ff )); print -r -- $a; print $(( [#16] a[1] = 20 )) $a"#, 0, "1 255 3\n0x14 0x14 255 3\n", ""),
    (r#"setopt forcefloat; a=(1 2 3); (( a[2] = 4 )); (( a[3]++ )); print -r -- $a"#, 0, "1 4. 4.\n", ""),
    (r#"a=(1 2 3); print $(( a[2] = 7 )) $(( a[2]++ )) $(( ++a[2] )) $(( a[1] += a[2] )) $a"#, 0, "7 7 9 10 10 9 3\n", ""),
    (r#"a=(1 2 3); print $(( a[2] = -9223372036854775807 - 1 )); print -r -- $a; (( a[2]-- )); print -r -- $a"#, 0, "-9223372036854775808\n1 -9223372036854775808 3\n1 -922337203685477581 3\n", "zsh:1: number truncated after 18 digits: 9223372036854775808\n"),
    (r#"a=(1 x+1 3); x=4; (( a[2]++ )); print -r -- $a; (( a[1] *= 5 )); (( a[1] <<= 1 )); (( a[1] &&= 0 )); print -r -- $a"#, 0, "1 6 3\n0 6 3\n", ""),
    (r#"a=(1 2 3); print $(( [#16] a[a[1]=2] = 30 )) $a"#, 0, "16#1E 16#2 16#1E 3\n", ""),
    (r#"a=(1 2 3); (( 5 )); a[2]=x; print $(( )) ; (( 5 )); (( a[1] = 7 )); print $(( ))"#, 0, "0\n0\n", ""),
    (r#"a=(1 2 3); read "a[2]" <<<'x y'; print -r -- $a; read -A "a[2]" <<<'p q'; print -r -- $a"#, 0, "1 x y 3\n1 p q 3\n", ""),
    (r#"a=(1 2 3); read "a[-1]" "a[\$#a+1]" <<<'x y'; print -r -- $a"#, 0, "1 2 x y\n", ""),
    (r#"a=(1 2 3); getopts x "a[2]" -x; print -r -- $a; printf -v "a[3]" %03d 7; print -r -- $a; print -v "a[1]" k; print -r -- $a"#, 0, "1 x 3\n1 x 007\nk x 007\n", ""),
    (r#"a=(1 2 3); : ${a[2]::=x} ${a[5]:=y}; print -r -- ${(qq)a}"#, 0, "'1' 'x' '3' '' 'y'\n", ""),
    (r#"a=(1 2 3); unset 'a[2]'; print -r -- ${(qq)a}; a[2]=x; print -r -- $a"#, 0, "'1' '' '3'\n1 x 3\n", ""),
    (r#"a=(1 2 3); set -x; a[2]=x; a[1,2]=(p q); (( a[3] = 4 )); a[1]+=z"#, 0, "", "+zsh:1> a[2]=x \n+zsh:1> a[1,2]=( p q ) \n+zsh:1> ((  a[3] = 4  ))\n+zsh:1> a[1]+=z \n"),
    (r#"a=(1 2 3); a[1][1]=x; print no"#, 1, "", "zsh:1: no matches found: a[1][1]=x\n"),
    (r#"a=(1 2 3); a[2=x; print no"#, 1, "", "zsh:1: bad pattern: a[2=x\n"),
    (r#"a=(1 2 3); a[1+]=x; print no"#, 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    (r#"a=(1 2 3); a[1,2,3]=x; print -r -- $a"#, 0, "x\n", ""),
    (r#"a=(1 2 3); a[1 2]=x; print no"#, 1, "", "zsh:1: bad pattern: a[1\n"),
    (r#"a=(1 2 3); a[ 2 ]=x; a[ $#a ]=y; print -r -- $a"#, 1, "", "zsh:1: bad pattern: a[\n"),
    (r#"typeset -u a; a=(ab cd); a[2]=ef; print -r -- $a; typeset -L3 b; b=(abcd efgh); b[2]=ijkl; print -r -- $b"#, 0, "ab ef\nabcd ijkl\n", ""),
    (r#"typeset -A A; A=(k 1 l 2); A[k]=x; A[m]=3; (( A[l]++ )); A[k]+=y; B=("${(@kv)A}"); A[l]=z; print -r -- $A[k] $A[l] $A[m] $B"#, 0, "xy z 3 k xy l 3 m 3\n", ""),
    (r#"typeset -A A; A=(k 1); f() { A[k]=2; local -A A; A[k]=3; print $A[k] }; f; print $A[k]; (A[k]=9); print $A[k]"#, 0, "3\n2\n2\n", ""),
    (r#"set -- 1 2 3; argv[2]=x; print -r -- $@; f() { argv[1]=y; argv[4]=z; (( argv[2] = 8 )); print -r -- $# ${(qq)@} }; f 1 2; print -r -- $@"#, 0, "1 x 3\n4 'y' '8' '' 'z'\n1 x 3\n", ""),
    (r#"a=(1 2 3); s=$a[2]; a[2]=$s$s; a[2]=$a[2]$a[2]; a[2]+=$a[2]; print -r -- $a"#, 0, "1 22222222 3\n", ""),
    (r#"watch=(a b c); watch[2]=x; print -r -- $WATCH $watch; psvar=(a b c); psvar[2]=y; print -P '%2v' $PSVAR"#, 0, "a:x:c a x c\ny a:y:c\n", ""),
    (r#"emulate ksh; a=(1 2 3); a[1]=x; (( a[2] = 5 )); a=q; print -r -- "${a[@]}""#, 0, "q x 5\n", ""),
    (r#"emulate sh; a=(1 2 3); a[1]=x; (( a[2] = 5 )); print -r -- "${a[@]}""#, 0, "1 x 5\n", ""),
    (r#"a=(1 2 3); f() { unset a; a=str; (( 2 )) }; functions -M f 0 0; a[(e)$((f()))]=x; print -r -- "$a $#a ${(t)a}""#, 0, "sxr 3 scalar\n", ""),
    (r#"a=(1 2 3); f() { unset a; a=str; (( 2 )) }; functions -M f 0 0; a[$((f()))]=x; print -r -- "$a $#a ${(t)a}""#, 0, "sxr 3 scalar\n", ""),
    (r#"a=(1 2 3); f() { readonly -g a; (( 2 )) }; functions -M f 0 0; a[(e)$((f()))]=x; print -r -- "$a $#a ${(t)a}""#, 1, "", "zsh:1: read-only variable: a\n"),
    (r#"a=(1 2 3); f() { readonly -g a; (( 2 )) }; functions -M f 0 0; a[$((f()))]=x; print -r -- "$a $#a ${(t)a}""#, 1, "", "zsh:1: read-only variable: a\n"),
    (r#"a=(1 2 3); f() { a+=(9 8 7); (( -1 )) }; functions -M f 0 0; a[(e)$((f()))]=x; print -r -- "$a $#a ${(t)a}""#, 0, "1 2 3 9 8 x 6 array\n", ""),
    (r#"a=(1 2 3); f() { a=(9 8 7); (( 2 )) }; functions -M f 0 0; a[(e)$((f())),(e)$((f()))]=(x y); print -r -- "$a $#a ${(t)a}""#, 0, "9 x y 7 4 array\n", ""),
    (r#"a=(1 2 3); f() { typeset -gU a; (( 2 )) }; functions -M f 0 0; a[(e)$((f()))]=3; print -r -- "$a $#a ${(t)a}""#, 0, "1 3 2 array-unique\n", ""),
    (r#"a=(1 2 3); f() { a=(5 6 7 8); (( 2 )) }; functions -M f 0 0; a[(e)$((f()))]+=x; print -r -- "$a $#a ${(t)a}""#, 0, "5 6x 7 8 4 array\n", ""),
    (r#"a=(1 2 3); a[(i)$((a[4]=1))]=x; print -r -- $a"#, 0, "x 2 3 1\n", ""),
    (r#"a=(1 2 3); a[(b:a[1]=2:i)3]=x; print -r -- $a"#, 0, "2 2 x\n", ""),
    (r#"a=(3 2 3); a[(b:a[1]=2:i)3,$#a]=(x y z); print -r -- $a"#, 1, "", "zsh:1: invalid subscript\n"),
    (r#"setopt allexport; a=(1 2 3); a[2]=x; a[1,2]=(p q); print -r -- $a ${(t)a}; typeset -A A; A[k]=x; A[l]=y; print -r -- $A[k] ${(t)A}; f() { local b=(1 2); b[1]=x; b[4]=y; print -r -- $b ${(t)b} }; f"#, 0, "p q 3 array-export\nx association-export\nx 2 y array-local-export\n", ""),
    (r#"a=(1 2 3); a[i=2]=x; print -r -- $a $i; a[i++]=y; print -r -- $a $i; a[--i]+=z; print -r -- $a $i"#, 0, "1 x 3 2\n1 y 3 3\n1 yz 3 2\n", ""),
    (r#"a=(5 5 5); typeset -U b; b=(1 2 3 1); print $b; b[2,3]=(3 3 1 4); print $b; b+=(4 5); print $b"#, 0, "1 2 3\n1 3 4\n1 3 4 5\n", ""),
    (r#"a=(1 2 3); a[010]=x; print $#a $a; a[-01]=y; print $a; a[1.0]=z; print $a"#, 0, "10 1 2 3 x\n1 2 3 y\nz 2 3 y\n", ""),
    (r#"a=(1 2 3); a["2"]=x; print $a; a['1']=y; print $a; a[\3]=z; print $a"#, 1, "1 x 3\n", "zsh:1: bad math expression: operand expected at `'1''\n"),
    (r#"a=(1 2 3); repeat 3 { a[1]=1; print $(( [#16] a[a[1]=2] = 30 )) $a }"#, 0, "16#1E 16#2 16#1E 3\n16#1E 16#2 16#1E 3\n16#1E 16#2 16#1E 3\n", ""),
    (r#"a=(1 2 3); repeat 3 { (( a[a[1]=2] = 30 )); print $a; a[1]=1 }; repeat 3 print $(( [#16] a[1] = 40 )) $a"#, 0, "2 30 3\n2 30 3\n2 30 3\n16#28 16#28 30 3\n16#28 16#28 30 3\n16#28 16#28 30 3\n", ""),
    (r#"setopt ksharrays; a=(1 2 3); repeat 3 { (( a[1]++ )); (( a[0] = 4 )); (( a[-1] += 2 )) }; print -r -- ${a[*]}"#, 0, "4 5 9\n", ""),
    (r#"setopt kshzerosubscript; a=(1 2 3); repeat 3 { (( a[0]++ )); (( a[1] += 4 )) }; print -r -- $a"#, 0, "16 2 3\n", ""),
    (r#"typeset -U a; a=(1 2 3 4); repeat 3 { (( a[1]++ )); print -r -- $a }"#, 0, "2 3 4\n3 4\n4\n", ""),
    (r#"a=(1 2 3); readonly a; repeat 3 { (( a[1]++ )); print $? $a }"#, 0, "2 1 2 3\n2 1 2 3\n2 1 2 3\n", "zsh:1: read-only variable: a\nzsh:1: read-only variable: a\nzsh:1: read-only variable: a\n"),
    (r#"typeset -T S s; s=(1 2 3); repeat 3 { (( s[2]++ )); print -r -- $S; (( s[-1] = 7 )); print -r -- $S }"#, 0, "1:3:3\n1:3:7\n1:4:7\n1:4:7\n1:5:7\n1:5:7\n", ""),
    (r#"a=(1 2 3); repeat 3 { (( a[5]++ )); (( a[7] = 2 )); print -r -- $#a ${(qq)a} }"#, 0, "7 '1' '2' '3' '' '1' '' '2'\n7 '1' '2' '3' '' '2' '' '2'\n7 '1' '2' '3' '' '3' '' '2'\n", ""),
    (r#"a=(1 2 3); repeat 3 { (( a[0]++ )); print -r -- $? $a }"#, 0, "2 1 2 3\n2 1 2 3\n2 1 2 3\n", "zsh:1: a: assignment to invalid subscript range\nzsh:1: a: assignment to invalid subscript range\nzsh:1: a: assignment to invalid subscript range\n"),
    (r#"a=(1 2 3); repeat 3 { (( a[-5] = 9 )); print -r -- $a }"#, 0, "9 1 2 3\n9 9 1 2 3\n9 9 1 2 3\n", ""),
    (r#"a=(1 2 3); repeat 3 { (( a[2] += 0.5 )); (( a[1] = 16#ff )); (( a[3] = 2 ** 3 )); print -r -- $a }"#, 0, "255 2.5 8\n255 3. 8\n255 3.5 8\n", ""),
    (r#"setopt cbases; a=(1 2 3); repeat 3 { (( a[1] = 16#ff )); (( a[2]++ )); print -r -- $a }"#, 0, "255 3 3\n255 4 3\n255 5 3\n", ""),
    (r#"setopt forcefloat; a=(1 2 3); repeat 3 { (( a[1] = 4 )); (( a[2]++ )); print -r -- $a }"#, 0, "4. 3. 3\n4. 4. 3\n4. 5. 3\n", ""),
    (r#"i=4294967297; a=(1 2 3); repeat 3 { (( a[i]++ )); print -r -- $a }"#, 0, "2 2 3\n3 2 3\n4 2 3\n", ""),
    (r#"setopt allexport; a=(1 2 3); repeat 3 { (( a[1]++ )); print -r -- $a ${(t)a} }"#, 0, "2 2 3 array-export\n3 2 3 array-export\n4 2 3 array-export\n", ""),
    (r#"typeset -Z 4 a; a=(1 2 3); repeat 3 { (( a[1]++ )); print -r -- $a }"#, 0, "2 2 3\n3 2 3\n4 2 3\n", ""),
    (r#"typeset -A a; a=(1 2 3 4); repeat 3 { (( a[1]++ )); print -r -- $a[1] $a[3] }"#, 0, "3 4\n4 4\n5 4\n", ""),
    (r#"a=str; repeat 3 { (( a[1] = 5 )); print -r -- $a }; unset a; repeat 3 { (( a[1]++ )); print -r -- $a ${(t)a}; unset a }"#, 0, "5tr\n5tr\n5tr\n1 array\n1 array\n1 array\n", ""),
    (r#"a=(1 2 3); f() { local a=(7 8); repeat 3 (( a[1]++ )); print $a }; repeat 3 { f; (( a[1]++ )); b=($a); print $a }; print $b"#, 0, "10 8\n2 2 3\n10 8\n3 2 3\n10 8\n4 2 3\n4 2 3\n", ""),
    (r#"a=(1 2 3); repeat 3 { print $(( a[2]++ + ++a[2] )) $(( a[1] = a[2] = 5 )) $a }"#, 0, "6 5 5 5 3\n12 5 5 5 3\n12 5 5 5 3\n", ""),
    (r#"a=(1 2 3); repeat 3 { (( a[2] ||= 0 )); (( a[3] ^^= 1 )); (( a[1] <<= 2 )); print $a }"#, 0, "4 1 3\n16 1 3\n64 1 3\n", ""),
    (r#"a=(1 2 3); a[2]=x; unset 'a[3]'; f() { unset a; a[2]=y; print -r -- ${(qq)a} }; f; print -r -- ${(qq)a}"#, 0, "'' 'y'\n'' 'y'\n", ""),
    (r#"a=(1 2 3); f() { local a; unset a; a[2]=y; print -r -- ${(qq)a} ${(t)a} }; f; print -r -- $a"#, 0, "'' 'y' array-local\n1 2 3\n", ""),
    (r#"a=(1 2 3); setopt allexport; (( a[2] = 5 )); print ${(t)a} $a"#, 0, "array 1 5 3\n", ""),
    (r#"a=(1 2 3); setopt allexport; read "a[2]" <<<x; print ${(t)a} $a"#, 0, "array 1 x 3\n", ""),
    (r#"a=(1 2 3); setopt allexport; printf -v "a[2]" x; print ${(t)a} $a"#, 0, "array 1 x 3\n", ""),
    (r#"a=(1 2 3); setopt allexport; a[2]=x; print ${(t)a} $a"#, 0, "array 1 x 3\n", ""),
    (r#"a=(1 2 3); setopt allexport; : ${a[2]::=x}; print ${(t)a} $a"#, 0, "array 1 x 3\n", ""),
    (r#"a=(1 2 3); f() { print ${(t)a} $a }; a[2]=x f; a=(4 5) f"#, 0, "array 1 x 3\narray 4 5\n", ""),
    (r#"a=(1 2 3); f() { print ${(t)a} $a }; setopt posixbuiltins; a[2]=x f; a[2]=y :; print ${(t)a} $a"#, 0, "array 1 x 3\narray 1 y 3\n", ""),
    (r#"a=(1 2 3); integer b; repeat 3 { (( b = a[1] = 16#ff )); print $b $a ${(t)b} }; repeat 3 { (( b = a[1] + (a[2] = 8#17) )); print $b $a }"#, 0, "16#FF 255 2 3 integer\n16#FF 255 2 3 integer\n16#FF 255 2 3 integer\n16#10E 255 15 3\n16#10E 255 15 3\n16#10E 255 15 3\n", ""),
    (r#"a=(1 2 3); a[(n:a[1]++:i)3]=x; print $a; a=(1 2 3); f() { (( i++ + 2 )) }; functions -M f 0 0; a[(e)$((f(), a[3] = 9, 2))]=x; print $a $i"#, 0, "2 2 x\n1 x 9 1\n", ""),
];

#[cfg(unix)]
#[rustfmt::skip]
const PATHS: &[(&str, i32, &str, &str)] = &[
    (r#"path=(/a /b /c); path[2]=/x; print -r -- $PATH $path; path[-1]=/y; print -r -- $PATH"#, 0, "/a:/x:/c /a /x /c\n/a:/x:/y\n", ""),
    (r#"fpath=(/a /b /c); fpath[2]=/x; print -r -- $FPATH; (( fpath[1] = 3 )); print -r -- $FPATH; fpath[$#fpath+1]=/z; print -r -- $FPATH"#, 0, "/a:/x:/c\n3:/x:/c\n3:/x:/c:/z\n", ""),
    (r#"typeset -U path; path=(/a /b /c); path[2]=/a; print -r -- $PATH $path"#, 0, "/a:/c /a /c\n", ""),
    (r#"cdpath=(/a /b); cdpath[1]=/q; print -r -- $CDPATH"#, 0, "/q:/b\n", ""),
];
