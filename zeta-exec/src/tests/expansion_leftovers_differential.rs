//! Subscripts, `(P)`, quoted empty words and the like, which the comparison
//! tools/compare-expansions.py found (T2001). The answers are those of zsh
//! 5.9.3, recorded with `zsh -fc` on Linux.

use super::eval_at;

type Case = (&'static str, i32, &'static str, &'static str);

const SETUP: &str = r#"p() { print -r -- $# "<${(@)^argv}>" }; s="a b:c  d" a=(b a "c d" "" a B 10 9) n=(3 10 2) none=() nul=("") one=(x) e= b=7 i=3 w='3 apples'; typeset -A h=(k1 v); setopt extendedglob; "#;

fn compare(cases: &[Case]) {
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = vec![];
    for &(script, status, out, err) in cases {
        let got = eval_at(&format!("{SETUP}{script}"), dir.path());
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
fn a_text_in_parentheses_is_tried_as_subscript_flags() {
    compare(TRIED_FLAGS);
}

#[test]
fn an_index_whose_error_is_forgotten_counts_as_zero() {
    compare(FORGOTTEN);
}

#[test]
fn the_first_subscript_after_p_finds_the_name() {
    compare(NAMES);
}

#[test]
fn an_empty_word_that_quotes_keep_has_a_mark() {
    compare(MARKS);
}

#[test]
fn a_part_that_is_not_there() {
    compare(ABSENT);
}

#[test]
fn too_large_a_count_of_matches() {
    compare(COUNTED);
}

#[test]
fn numbers_without_a_character() {
    compare(CHARACTERS);
}

#[test]
fn patterns_of_a_separator_and_of_padding_count() {
    compare(ACTIVE);
}

#[test]
fn a_bracket_without_a_partner_ends_the_text_of_an_error() {
    compare(BRACKETS);
}

#[test]
fn special_integers_have_a_base_of_their_own() {
    compare(BASES);
}

/// Text in parentheses is read as flags letter by letter, and the number of
/// `n` or `b` is worked out before a later letter shows that there are none.
#[rustfmt::skip]
const TRIED_FLAGS: &[Case] = &[
    (r#"p "${a[(b - 5)]}""#, 0, "1 <a>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    (r#"p "${a[(b + 1) - 5]}""#, 0, "1 <c d>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    (r#"p "${a[(b-5)]}" "${a[(i)]}""#, 0, "2 <a> <4>\n", ""),
    (r#"p "${a[(b ||= 5)]}"; p $b"#, 0, "1 <b>\n1 <1>\n", "zsh:1: bad math expression: operand expected at `||='\n"),
    (r#"p "${a[(n)]}""#, 1, "", "zsh:1: bad math expression: operator expected at `10 2'\n"),
    (r#"p "${a[1,(b - 5)]}""#, 0, "1 <b a>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    (r#"p "${a[(b - 5),3]}""#, 0, "1 <a c d>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    (r#"a[(b - 5)]=9; p "${a[@]}""#, 0, "8 <b> <9> <c d> <> <a> <B> <10> <9>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("p $(( n[(b - 5)] ))", 0, "1 <10>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("p $(( n[(b - 5)]++ )) $n", 0, "4 <10> <3> <11> <2>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("for ((k = 0; k < 2; k++)); do p $(( n[(b - 5)] )); done", 0, "1 <10>\n1 <10>\n", "zsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\n"),
    (r#"p "${h[(b - i++ )]}" $i"#, 0, "2 <> <3>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("h[(b - 5)]=9; p ${(k)h}", 0, "2 <(b - 5)> <k1>\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("h[(n:i++:)k2]=9; p ${(ok)h} $i", 0, "3 <k1> <k2> <4>\n", ""),
    ("options[(n:i++:)rcquotes]=on; p $options[rcquotes] $i", 0, "2 <on> <4>\n", ""),
    (r#"p "${s[(b - 6)]}" "${nope[(b - 6)]}""#, 0, "2 <a> <>\n", "zsh:1: bad math expression: operand expected at end of string\nzsh:1: bad math expression: operand expected at end of string\n"),
    (r#"p "${a[(new ^^= 1e)]}""#, 1, "", "zsh:1: bad math expression: operator expected at `apples'\n"),
    (r#"p "${a[(nofunction(w) ? 1 : 2)]}""#, 1, "", "zsh:1: bad math expression: operator expected at `apples'\nzsh:1: unknown function: nofunction\n"),
    (r#"p "${a[(b i++ + 1 b j++ )]}""#, 1, "", "zsh:1: bad math expression: operator expected at `i++ + 1 b ...'\n"),
    (r#"p "${a[(n:i++:b:i++:r)[a-c]*]}" $i"#, 0, "2 <> <5>\n", ""),
    ("p ${a[;12345678901]}", 1, "", "zsh:1: bad math expression: operand expected at `;123456789...'\n"),
    ("p ${a[(n:$i:r)?]}", 0, "1 <b>\n", "zsh:1: bad math expression: operator expected at `i'\n"),
    ("p ${a[(b $(print 3) 5)]}", 1, "", "zsh:1: bad math expression: operator expected at `(print'\nzsh:1: bad math expression: operator expected at `3 5)'\n"),
    ("p ${a[(n:i - 1:r)?]} ${a[(b:i:i)?]}", 0, "2 <a> <5>\n", ""),
    ("p ${a[(n::r)?]}", 0, "1 <b>\n", "zsh:1: bad math expression: empty string\n"),
];

/// zsh forgets an error in an index when it reads an offset next, and with
/// `(X)` a pattern too. The index then counts as zero.
#[rustfmt::skip]
const FORGOTTEN: &[Case] = &[
    (r#"p "${+a[(e)a]:0:1}""#, 0, "1 <>\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    ("p ${+a[(e)a]:0:1}", 0, "0\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${+s[a]:0:1}""#, 0, "1 <0>\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${(l:3::-:)+a[a]:0:1}""#, 0, "1 <--->\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${+a[a]:0:1}" ${+a[a]:0:1}"#, 0, "1 <>\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\nzsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${(X)a[a]#b}x" "${(X)a[a]:#b}x" "${(X)a[a]/b/c}x""#, 0, "3 <x> <x> <x>\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\nzsh:1: bad math expression: operator expected at `a c d  a B...'\nzsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${(X)a[a]//b/c}x""#, 0, "1 <x>\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${(X)a[a]#}x""#, 1, "", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${(X)a[a]//}x""#, 1, "", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    (r#"p "${a[a]#b}x""#, 1, "", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    ("p ${(k)one[2,-1]:0:1}", 0, "1 <2>\n", "zsh:1: invalid subscript\n"),
    ("p ${a[(i)a,3]:0:9} ${s[(i)b,3]:0:9}", 0, "2 <2> <3>\n", "zsh:1: invalid subscript\nzsh:1: invalid subscript\n"),
    (r#"p "${(k)a[-3,2]:0:9}""#, 0, "1 <6>\n", "zsh:1: invalid subscript\n"),
    ("p ${(k)n[(e)a]: -3:2}", 0, "1 <0>\n", "zsh:1: bad math expression: operator expected at `a c d  a B...'\n"),
    ("p ${(k)a[2,-1]}", 1, "", "zsh:1: invalid subscript\n"),
];

/// `(P)` looks at the first subscript alone to find the name, and flags such
/// as `(k)` count for the parameter that has the name.
#[rustfmt::skip]
const NAMES: &[Case] = &[
    (r#"v=n; p ${(P)v[1]} . ${(P)v[1][2]} . "${(P)v[1][2]}""#, 0, "7 <3> <10> <2> <.> <10> <.> <10>\n", ""),
    (r#"v=(q n d); p ${(P)v[2][1]} "${(P)v[2][@]}" ${(P)v[2][(r)1*]}"#, 0, "5 <3> <3> <10> <2> <10>\n", ""),
    ("v=(q s d); p ${(P)v[2][1,3]} ${(Pt)v[2]} ${(Pt)v[2][1,3]}", 0, "3 <a b> <scalar> <sca>\n", ""),
    (r#"v=(q s d); p "${(P)v[2,3]}" "${(P)v[0]}" "${(P)v[(R)z]}" "${(P)v[8,9]}""#, 0, "4 <> <> <> <>\n", ""),
    (r#"v=(s q d); p "${(P)v[2,3]}" "${(P)v[0]}" "${(P)v[(R)z]}" "${(P)v[(r)z]}" "${(P)v[9]}""#, 0, "5 <a b:c  d> <a b:c  d> <a b:c  d> <> <>\n", ""),
    (r#"v="s n"; p "${(P)v[3,-1]}""#, 0, "1 <3 10 2>\n", ""),
    ("v=n; p ${(Pt)${v}[2]}", 0, "1 <r>\n", ""),
    ("v=(x n); : ${(P)v[2][1]::=9}; p $n - $v", 0, "4 <9> <-> <x> <n>\n", ""),
    ("v=(x n); p ${(Pk)v[2]} ${(Pv)v[(i)n]:-w}", 0, "4 <3> <10> <2> <w>\n", ""),
    ("v=(q a); p ${(Pk)v[2][(r)B]} ${(Pk)v[2][2]}", 0, "2 <6> <2>\n", ""),
    ("v=n; p ${(Pk)${v}[(r)2]} ${(Pv)${v}[(i)2]} ${(k)${n}[(r)2]}", 0, "3 <3> <2> <2>\n", ""),
    ("v=(q h); p ${(P)v[2][1]} ${(Pk)v[2][(r)k*]} ${(Pv)${:-h}[(i)v]}", 0, "3 <v> <1> <v>\n", ""),
    ("v='h[k1]'; p ${(Pk)v} ${(Pv)v} ${(Pkv)v}", 0, "3 <k1> <v> <v>\n", ""),
    ("v='h[(I)*]'; p ${(Pk)v} ${(Pv)v} ${(Pkv)v}", 0, "4 <k1> <v> <k1> <v>\n", ""),
    ("v='a[(r)B]'; p ${(Pk)v} ${(Pv)v} ${(Pkv)v}", 0, "3 <6> <B> <B>\n", ""),
    ("p ${(P)nope-w}", 1, "", "zsh:1: bad substitution\n"),
    (r#"p "${(P)nope?w}""#, 1, "", "zsh:1: bad substitution\n"),
    (r#"p "${${(P)nope-w}:h}""#, 1, "", "zsh:1: bad substitution\n"),
    (r#"v=nope; p "${(P)${(P)v}-w}""#, 1, "", "zsh:1: bad substitution\n"),
    (r#"p "${(P)nope-}" ${(P)nope:-w} ${(P)nope[1]-w} "${(P)nope##w}""#, 0, "4 <> <w> <w> <>\n", ""),
    (r#"p "${(P)${(A)e}}" "${(qqP)${none[@]}}" "${(qqP)${e}}""#, 0, "1 <''>\n", ""),
    ("p ${(P)${(@)nul}:gs/a/Q/} ${(UP)${a:h}}", 0, "0\n", ""),
    (r#"v=c:/x; p a${(P)^v}b ${(P)^v%/}/ "a${(P)^v}b""#, 0, "3 <ab> </> <ab>\n", ""),
    ("v=c:/none; p a${(P)^v}b; v=none; p a${(P)^v}b", 0, "1 <ab>\n0\n", ""),
    ("p ${(t)3} ${(Pt)i} ${(t)1} ${(tP)#i}", 0, "4 <array-special> <array-special> <array-special> <13>\n", ""),
];

/// An empty word that quotes keep is a character to a search, comes behind
/// the letters in a sort and needs no more quotes.
#[rustfmt::skip]
const MARKS: &[Case] = &[
    (r#"p ${"${nul[@]}"[(I)?]} ${"${nul[@]}"[(I)]} ${"${nul}"[(I)?]}"#, 0, "3 <1> <0> <0>\n", ""),
    (r#"p ${"${a[@]}"[(i)[^a-z]]} ${"${a[@]}"[(i)]} ${"${a[@]}"[(r)?]}"#, 0, "3 <4> <9> <b>\n", ""),
    (r#"p ${"${a[@]}"[4]} ${"${a[@]}"[2,5]}"#, 0, "5 <> <a> <c d> <> <a>\n", ""),
    (r#"p ${(q)"${a[@]}"[4]} ${(l:3::-:)"${a[@]}"[4]}"#, 0, "2 <> <-->\n", ""),
    (r#"p ${"${nul[@]}"[1]+w} ${"${nul[@]}"[1]:+w} ${"${nul[@]}"[1]:-w}"#, 0, "2 <w> <w>\n", ""),
    (r#"p ${(o)"${a[@]}"}"#, 0, "8 <10> <9> <B> <a> <a> <b> <c d> <>\n", ""),
    (r#"p ${(O)"${a[@]}"}"#, 0, "8 <> <c d> <b> <a> <a> <B> <9> <10>\n", ""),
    (r#"p ${(oi)"${a[@]}"}"#, 0, "8 <10> <9> <a> <a> <b> <B> <c d> <>\n", ""),
    (r#"p ${(n)"${a[@]}"}"#, 0, "8 <9> <10> <B> <a> <a> <b> <c d> <>\n", ""),
    (r#"p ${(ni)"${a[@]}"}"#, 0, "8 <9> <10> <a> <a> <b> <B> <c d> <>\n", ""),
    (r#"p "${(@o)${(@)a}}""#, 0, "8 <10> <9> <B> <a> <a> <b> <c d> <>\n", ""),
    (r#"p "${(@o)a}""#, 0, "8 <> <10> <9> <B> <a> <a> <b> <c d>\n", ""),
    (r#"x=(é '' z); p ${(o)"${x[@]}"}"#, 0, "3 <z> <> <é>\n", ""),
    (r#"p ${(q)nope-""} ${(q)nope-''} a${(q)nope-""}b "${(q)nope-""}""#, 0, "4 <> <> <ab> <>\n", ""),
    (r#"p ${(q)nope-} ${(q):-} a${(q)nope-}b ${(q)nope-"" a}"#, 0, "4 <''> <''> <a''b> <\\ a>\n", ""),
    (r#"p "${(l:4::-:)${none[@]}}" "${(l:4::-:)${(~)none[@]}:t}""#, 0, "2 <----> <---->\n", ""),
];

/// A search of words that finds nothing is not set, and what stands for a part
/// that is not there is no element to compare.
#[rustfmt::skip]
const ABSENT: &[Case] = &[
    ("p ${${n}[(r)a*]+w} ${${n}[(R)a*]+w} ${${n}[(r)3*]+w} ${${n}[(i)a*]+w}", 0, "3 <w> <w> <w>\n", ""),
    (r#"p ${${nul[@]}[(r)a*]-w} "${${n[@]}[(r)a*]-w}" "${${n}[(r)a*]-w}""#, 0, "3 <w> <w> <>\n", ""),
    ("p ${n[2,3][(r)9]-w} ${n[2,3][(R)9]-w} ${${(kv)h}[(k)z]-w} ${${s}[(r)z]-w}", 0, "2 <w> <w>\n", ""),
    ("p ${${none}[(k)k*]-w} ${${none}[(K)k*]-w} ${${e}[(r)k*]-w}", 0, "1 <w>\n", ""),
    ("p ${(l:5::-:)none[k1]:*n} ${#none[0]:*n} ${#none[(R)x]:*n} ${#none[0]:|n}", 0, "4 <-----> <1> <1> <1>\n", ""),
    ("p a${^none[0]:*n}b a${^a[0]:*n}b ${#a[0]:*n}", 0, "2 <ab> <0>\n", ""),
    (r#"p "${(s.:.@)+n:1:2}" "${(s.:.@)+n:1}""#, 0, "4 <10> <2> <10> <2>\n", ""),
];

/// With `(S)` a count beyond the matches takes the last one at the end, and
/// an empty match uses the count up where it is.
#[rustfmt::skip]
const COUNTED: &[Case] = &[
    (r#"t=Foo-bar; p "${(SI:2:)t%%Foo}" "${(SI:3:)t%Foo}" "${(SI:2:)t%%o}" "${(SI:9:)t%%o}""#, 0, "4 <-bar> <-bar> <Fo-bar> <Fo-bar>\n", ""),
    (r#"t=Foo-bar; p "${(SMI:2:)t%%F*}" "${(SI:2:)t#Foo}" "${(SI:2:)t##Foo}" "${(I:2:)t%%Foo*}""#, 0, "4 <Foo-bar> <Foo-bar> <Foo-bar> <>\n", ""),
    (r#"t=Foo; p "${(I:2:)t///X}" "${(I:3:)t///X}" "${(I:2:)t//o#/X}" "${(I:2:)t//x#/X}""#, 0, "4 <XFXoXo> <XFXoXo> <XFX> <XFXoXo>\n", ""),
    (r#"t=Foo; p "${(I:2:)i//(#e)/X}" "${(I:2:)i//2#/X}" "${(I:2:)e///X}" "${(I:2:)i/x#/X}""#, 0, "4 <3> <X3> <> <3X>\n", ""),
    (r#"t=3; p "${(cI:2:)t///*/<>}""#, 0, "1 <*/<>3>\n", ""),
];

/// `(#)` takes the low 32 bits of a number. With `(X)` a number without a
/// character is an error, and a negative one is not.
#[rustfmt::skip]
const CHARACTERS: &[Case] = &[
    ("x=4294967396; p ${(#)x}", 0, "1 <d>\n", ""),
    ("x=55361; p ${(#)x}", 0, "1 <A>\n", ""),
    ("x=-200; p ${(#)x} ${(X#)x}", 0, "2 <8> <8>\n", ""),
    ("x=55296; p ${(X#)x}", 1, "", "zsh:1: character not in range\n"),
    ("x=2147483648; p ${(X#)x}", 1, "", "zsh:1: character not in range\n"),
];

/// `(~)` makes patterns of a separator and of padding in quotes and in
/// conditions too.
#[rustfmt::skip]
const ACTIVE: &[Case] = &[
    (r#"x=(a b); p "${(~j:*:)x}""#, 1, "", "zsh:1: no matches found: a*b\n"),
    (r#"x=(a b); p "p${(~j:*:)x[@]}q""#, 1, "", "zsh:1: no matches found: pa*bq\n"),
    (r#"x=(a b); y="${(~j:*:)x}"; p "$y" "${(~j:*:)x#a}""#, 0, "2 <a*b> <*b>\n", ""),
    (r#"x=(a b); [[ a == "(${(~j:|:)x})" ]]; p $?"#, 0, "1 <1>\n", ""),
    (r#"[[ abcd == "${(~r:4::?:)e}" ]]; p $?"#, 0, "1 <0>\n", ""),
    ("[[ abcd == ${(~r:4::?:)e} ]]; p $?", 0, "1 <0>\n", ""),
    (r#"p "${(~r:3::*:)^e}""#, 1, "", "zsh:1: no matches found: ***\n"),
];

/// The text of a syntax error in `$[...]` ends in front of the bracket.
#[rustfmt::skip]
const BRACKETS: &[Case] = &[
    ("eval 'p $[ ( ]'", 1, "", "(eval):1: parse error near `$[ ( '\n"),
    ("eval 'p $[1 + (2]x'", 1, "", "(eval):1: parse error near `$[1 + (2'\n"),
    ("eval 'x=$[ (( ]'", 1, "", "(eval):1: parse error near `x=$[ (( '\n"),
    ("eval 'p $[ ) ]'", 1, "", "(eval):1: parse error near `$[ '\n"),
    ("eval 'p $[ [ ]'", 1, "", "(eval):1: parse error near `$[ [ ]'\n"),
    ("eval 'p $[ (1)'", 1, "", "(eval):1: parse error near `$[ (1)'\n"),
];

/// `-i 16` shows a special integer in that base, and the base of a value does
/// not become its own.
#[rustfmt::skip]
const BASES: &[Case] = &[
    ("f() { local -i 16 HISTSIZE; p $HISTSIZE $(( HISTSIZE + 1 )); typeset -p HISTSIZE }; f; p $HISTSIZE", 0, "2 <16#1E> <31>\ntypeset -i16 HISTSIZE=30\n1 <30>\n", ""),
    ("f() { local -i 16 HISTSIZE=17; p $HISTSIZE }; f; p $HISTSIZE", 0, "1 <16#11>\n1 <30>\n", ""),
    ("typeset -i 8 SAVEHIST; SAVEHIST=9; p $SAVEHIST; typeset -p SAVEHIST", 0, "1 <8#11>\ntypeset -i8 SAVEHIST=9\n", ""),
    ("typeset -i 16 SECONDS; SECONDS=20; p $SECONDS; typeset -p SECONDS", 0, "1 <16#14>\ntypeset -i16 SECONDS=20\n", ""),
    ("typeset -i 2 HISTSIZE=2; print -s a; print -s b; print -s c; fc -ln 1", 0, "b\nc\n", ""),
    ("typeset -i 16 HISTSIZE; HISTSIZE+=1; p $HISTSIZE; typeset -i 10 HISTSIZE; p $HISTSIZE", 0, "1 <16#1F>\n1 <31>\n", ""),
    ("typeset -i 2 HISTSIZE=5; p $HISTSIZE $(( HISTSIZE ))", 0, "2 <2#101> <5>\n", ""),
    (r#"typeset -i 16 RANDOM; [[ $RANDOM == 16\#* ]]; p $?"#, 0, "1 <0>\n", ""),
    ("HISTSIZE=16#20 OPTIND=16#9 SECONDS=16#90; p $HISTSIZE $OPTIND $SECONDS; typeset -p HISTSIZE", 0, "3 <32> <9> <144>\ntypeset -i10 HISTSIZE=32\n", ""),
    ("integer q=16#9; p $q", 0, "1 <16#9>\n", ""),
    ("setopt ksharrays; f=0; : ${n[(f=NaN)]::=9}; p $n", 1, "", "zsh:1: n: assignment to invalid subscript range\n"),
];
