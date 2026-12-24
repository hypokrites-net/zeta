//! The order in which arithmetic works an expression out (zsh's Src/math.c),
//! and rules of expansions that depend on it. The answers are those of zsh
//! 5.9.3, recorded with `zsh -fc` on Linux. Three follow the suites of the
//! development version instead: `invalid` for 5.9.3's `illegal character`,
//! the status 2 of `let` after an error, and `Inf` and `NaN` in listings, where
//! 5.9.3 has the C library's `inf` and `-nan` (suite B02).

use super::eval_at;
use crate::arithmetic::without_trees;

type Case = (&'static str, i32, &'static str, &'static str);

fn compare(cases: &[Case], run: impl Fn(&str) -> (i32, String, String)) {
    let mut wrong = vec![];
    for &(script, status, out, err) in cases {
        let got = run(script);
        if got != (status, out.into(), err.into()) {
            wrong.push(format!(
                "{script}\n  expected {status} {out:?} {err:?}\n       got {got:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Once by the parser alone, and then twice more, when the texts that came
/// before have a kept tree.
#[test]
fn arithmetic_follows_the_order_of_zsh() {
    let dir = tempfile::tempdir().unwrap();
    let run = |script: &str| {
        let (status, out, err) = eval_at(script, dir.path());
        (status.last, out, err)
    };
    compare(ARITHMETIC, |script| without_trees(|| run(script)));
    compare(ARITHMETIC, |script| {
        run(script);
        run(script)
    });
}

#[test]
fn parts_marks_and_forgotten_errors_follow_zsh() {
    let dir = tempfile::tempdir().unwrap();
    let run = |script: &str| {
        let script = format!("p() {{ print -r -- $# \"<${{(@)^argv}}>\" }}; {script}");
        let (status, out, err) = eval_at(&script, dir.path());
        (status.last, out, err)
    };
    compare(EXPANSIONS, run);
    #[cfg(unix)]
    compare(FOLDERS, run);
}

#[rustfmt::skip]
const ARITHMETIC: &[Case] = &[
    // Operands are read when an operator works on them, and assignments change them before.
    ("i=1; print -r -- $(( i + (i = 5) )) $i", 0, "10 5\n", ""),
    ("i=1; print -r -- $(( i + i++ )) $(( i++ + i )) $(( i * (i += 2) )) $i", 0, "3 5 25 5\n", ""),
    ("i=5; print -r -- $(( (i = 2) + (i = 3) )) $(( i - i-- - i )) $i", 0, "5 -3 2\n", ""),
    ("i=3 j=4; print -r -- $(( i + j * (j = 2) )) $(( (i, j) + (j = 7) )) $i $j", 0, "7 9 3 7\n", ""),
    ("i=1; print -r -- $(( i, i = 4, i )) $(( +i + (i = 9) )) $(( -i + (i = 1) )) $i", 0, "4 13 -8 1\n", ""),
    ("i=1; print -r -- $(( i ? (i = 0) : 3 )) $(( (i = 2) ? i : 7 )) $i", 0, "0 2 2\n", ""),
    ("a=(1 2 3); print -r -- $(( a[1] + (a[1] = 5) )) $a; print -r -- $(( a[2] * a[2]++ )) $a", 0, "10 5 2 3\n6 5 3 3\n", ""),
    ("i=2; print -r -- $(( i ** (i = 3) )) $(( i << (i = 1) )) $(( i < (i = 9) )) $i", 0, "27 2 0 9\n", ""),
    ("x=y y=3; print -r -- $(( x + (y = 4) )) $(( x * 2 + (x = 1) )) $x $y", 0, "8 9 1 4\n", ""),
    ("i=2; f() { (( i = 10, $1 )) }; functions -M f; print -r -- $(( i + f(1) )) $i", 0, "11 10\n", ""),
    ("i=1; a=(1 2 3); print -r -- $(( a[i++], i * 10 )) $i; x='1 2'; y='3 4'; (( x, y )); print -r -- $?", 0, "10 2\n2\n", "zsh:1: bad math expression: operator expected at `4'\n"),
    // Logical assignments go from the left and give a value that can be assigned to.
    ("a=1 b=0 c=1; print -r -- $(( a &&= b ||= c )) $a $b $c", 0, "1 1 0 1\n", ""),
    ("a=1 b=0 c=1; print -r -- $(( a ||= b &&= c )) $a $b $c", 0, "1 1 0 1\n", ""),
    ("a=1 b=1 c=0; print -r -- $(( a ^^= b ^^= c )) $a $b $c", 0, "0 1 1 0\n", ""),
    ("a=0; print -r -- $(( a ||= 5 )) $a $(( a &&= 0 )) $a $(( a ^^= 3 )) $a", 0, "1 1 0 0 1 0\n", ""),
    ("a=0 b=3; print -r -- $(( a &&= (b = 4) )) $b $(( a ||= (b = 5) )) $b $a", 0, "0 3 1 5 1\n", ""),
    ("a=2 b=3 c=4; print -r -- $(( a = b += c )) $(( a -= b *= 2 )) $a $b $c", 0, "7 -7 -7 14 4\n", ""),
    // Whether a value is true is decided by an integer, for the logical operators by 32 bits of it.
    ("print -r -- $(( 4294967296 && 1 )) $(( 4294967296 || 0 )) $(( 4294967297 && 1 )) $(( !4294967296 )) $(( 4294967296 ? 1 : 2 ))", 0, "1 1 1 0 1\n", ""),
    ("print -r -- $(( 0.5 && 1 )) $(( 0.5 || 0 )) $(( 1.5 && 1 )) $(( 0.5 ? 1 : 2 )) $(( !0.5 )) $(( 0.5 ^^ 1 )) $(( 1 && 0.5 ))", 0, "0 0 1 1 0 1 0\n", ""),
    ("i=3; print -r -- $(( 4294967296 && (i = 5) )) $i $(( 4294967296 || (i = 6) )) $i", 0, "0 3 1 6\n", ""),
    // What a choice takes.
    ("i=1 j=2; (( i ? i = 5 : 7 )); print -r -- $? $i", 0, "2 1\n", "zsh:1: bad math expression: ':' expected\n"),
    ("i=1 j=2; (( 0 ? 3 : i = 5 )); print -r -- $? $i", 0, "2 1\n", "zsh:1: bad math expression: lvalue required\n"),
    ("i=1; (( 1 ? 2 : (i = 5) )); print -r -- $? $i; (( i ? (i = 5) : 7 )); print -r -- $? $i", 0, "0 1\n0 5\n", ""),
    ("print -r -- $(( 1 ? 2, 3 : 4 )) $(( 0 ? 1 : 0 ? 2 : 3 ))", 1, "", "zsh:1: bad math expression: ':' expected\n"),
    ("print -r -- $(( 1 ? 2 ))", 1, "", "zsh:1: bad math expression: ':' expected\n"),
    ("print -r -- $(( 1 : 2 ))", 1, "", "zsh:1: bad math expression: ':' without '?'\n"),
    // Constants.
    ("print -r -- $(( 99999999999999999999 )) $(( 9223372036854775808 )) $(( 9223372036854775807 ))", 0, "-8446744073709551617 922337203685477580 9223372036854775807\n", "zsh:1: number truncated after 19 digits: 99999999999999999999 \nzsh:1: number truncated after 18 digits: 9223372036854775808 \n"),
    ("print -r -- $(( 0xffffffffffffffff )) $(( 0x1ffffffffffffffff )) $(( 0b11 )) $(( 0x )) $(( 0xg ))", 1, "", "zsh:1: number truncated after 15 digits: ffffffffffffffff \nzsh:1: number truncated after 16 digits: 1ffffffffffffffff \nzsh:1: bad math expression: operator expected at `g '\n"),
    ("print -r -- $(( 0x )) $(( 0x + 1 )) $(( 1_000 )) $(( 0x_f_f ))", 0, "0 1 1000 255\n", ""),
    ("print -r -- $(( 16#ff )) $(( 36#z )) $(( 2#101 )) $(( 16#f_f )) $(( 16# ))", 0, "255 35 5 255 0\n", ""),
    ("print -r -- $(( 37#1 ))", 1, "", "zsh:1: invalid base (must be 2 to 36 inclusive): 37\n"),
    ("print -r -- $(( 1#1 ))", 1, "", "zsh:1: invalid base (must be 2 to 36 inclusive): 1\n"),
    ("print -r -- $(( 0#17 )) $(( 0#0x1f )) $(( 0#017 )) $(( 0#0b11 )); integer n; (( n = 0#17 )); print -r -- $n", 0, "17 31 15 3\n17\n", ""),
    ("print -r -- $(( 0#g ))", 1, "", "zsh:1: bad math expression: operator expected at `g '\n"),
    ("print -r -- $(( 16#-1 ))", 0, "-1\n", ""),
    ("print -r -- $(( 2#3 ))", 1, "", "zsh:1: bad math expression: operator expected at `3 '\n"),
    ("print -r -- $(( 1e )) no", 1, "", "zsh:1: bad math expression: operator expected at `e '\n"),
    ("print -r -- $(( 1e3 )) $(( 1.e2 )) $(( .5 )) $(( 5. )) $(( 1e+2 )) $(( 5e-1 ))", 0, "1000. 100. 0.5 5. 100. 0.5\n", ""),
    ("print -r -- $(( . ))", 1, "", "zsh:1: bad floating point constant\n"),
    ("print -r -- $(( .x ))", 1, "", "zsh:1: bad floating point constant\n"),
    ("print -r -- $(( 1.2.3 ))", 1, "", "zsh:1: bad floating point constant\n"),
    ("setopt octalzeroes; print -r -- $(( 010 )) $(( 0x10 )) $(( 0777777777777777777777777 )); print -r -- $(( 09 ))", 1, "8 16 2305843009213693951\n", "zsh:1: number truncated after 23 digits: 777777777777777777777777 \nzsh:1: bad math expression: operator expected at `9 '\n"),
    ("integer n=99999999999999999999; print -r -- $n; (( n = 123456789012345678901 )); print -r -- $? $n", 0, "-8446744073709551617\n0 1277632457008836920\n", "zsh:1: number truncated after 19 digits: 99999999999999999999\nzsh:1: number truncated after 20 digits: 123456789012345678901 \n"),
    ("x=99999999999999999999; print -r -- $(( x )) $(( $x + 0 )); [[ 99999999999999999999 -gt 1 ]]; print -r -- $?", 0, "-8446744073709551617 -8446744073709551617\n1\n", "zsh:1: number truncated after 19 digits: 99999999999999999999\nzsh:1: number truncated after 19 digits: 99999999999999999999 + 0 \nzsh:1: number truncated after 19 digits: 99999999999999999999\n"),
    (r#"a=(1 2); print -r -- "<${a[99999999999999999999]}>" $(( a[99999999999999999999] ))"#, 0, "<> 0\n", "zsh:1: number truncated after 19 digits: 99999999999999999999\nzsh:1: number truncated after 19 digits: 99999999999999999999\n"),
    (r#"x=$(print $((99999999999999999999)) 2>&1); print -r -- "<$x>"; x=$( (( y = 99999999999999999999 )) 2>&1); print -r -- "<$x>""#, 0, "<-8446744073709551617>\n<zsh:1: number truncated after 19 digits: 99999999999999999999 >\n", "zsh:1: number truncated after 19 digits: 99999999999999999999\n"),
    // Shifts, powers and divisions at the ends of the numbers.
    ("print -r -- $(( 1 << 63 )) $(( 1 << 64 )) $(( 1 << 65 )) $(( 1 << -1 )) $(( -8 >> 1 )) $(( -1 >> 64 )) $(( 1 >> -1 ))", 0, "-9223372036854775808 1 2 -9223372036854775808 -4 -1 0\n", ""),
    ("print -r -- $(( 2 ** -1 )) $(( 0 ** 0 )) $(( (-2) ** 3 )) $(( 2 ** 63 )) $(( 2 ** 64 )) $(( 0 ** 1 )) $(( 4 ** 0.5 ))", 0, "0.5 1 -8 -9223372036854775808 0 0 2.\n", ""),
    ("print -r -- $(( (-8) ** 0.5 ))", 1, "", "zsh:1: bad math expression: imaginary power\n"),
    ("print -r -- $(( 0 ** -1 ))", 0, "Inf\n", ""),
    ("print -r -- $(( (-1) ** 2.0 )) $(( (-2.0) ** 3 ))", 0, "1. -8.\n", ""),
    ("print -r -- $(( 1 / 0 ))", 1, "", "zsh:1: division by zero\n"),
    ("print -r -- $(( 1 % 0 ))", 1, "", "zsh:1: division by zero\n"),
    ("print -r -- $(( 1.0 / 0 )) $(( -1.0 / 0 )) $(( 7.5 % 2 )) $(( 1 / 0.0 ))", 0, "Inf -Inf 1.5 Inf\n", ""),
    ("i=3; (( i /= 0 )); print -r -- $? $i; (( i %= 0 )); print -r -- $? $i", 0, "2 3\n2 3\n", "zsh:1: division by zero\nzsh:1: division by zero\n"),
    ("print -r -- $(( -9223372036854775807 - 1 )) $(( (-9223372036854775807 - 1) / -1 )) $(( (-9223372036854775807 - 1) % -1 ))", 0, "-9223372036854775808 -9223372036854775808 0\n", ""),
    ("print -r -- $(( 1e30 | 0 )) $(( -1e30 & -1 )) $(( ~1e30 )) $(( 1e19 << 0 ))", 0, "-9223372036854775808 -9223372036854775808 9223372036854775807 -9223372036854775808\n", ""),
    // The output format, also from a value inside.
    ("print -r -- $(( [#16] 255 )) $(( [##16] 255 )) $(( [#8] 8 + 8 )) $(( 255, [#2] 5 )) $(( [#16_4] 1048575 )) $(( [#_3] 1234567 ))", 0, "16#FF FF 8#20 2#101 16#F_FFFF 1_234_567\n", ""),
    ("x='[#16] 10'; print -r -- $(( x + 1 )) $(( 5 )) $(( [#8] x + 1 )) $(( x, [#8] 9 ))", 0, "16#B 5 16#B 16#9\n", ""),
    ("a=(7 8); print -r -- $(( a[[#16] 1] )) $(( a[1] + 9 )) $(( [#16] a[2] + 9 ))", 0, "16#7 16 16#11\n", ""),
    ("print -r -- $(( [#1] 5 ))", 1, "", "zsh:1: invalid base (must be 2 to 36 inclusive): 1\n"),
    ("print -r -- $(( [#37] 5 ))", 1, "", "zsh:1: invalid base (must be 2 to 36 inclusive): 37\n"),
    ("print -r -- $(( [#0] 5 ))", 1, "", "zsh:1: invalid base (must be 2 to 36 inclusive): 0\n"),
    ("print -r -- $(( [#x] 5 ))", 1, "", "zsh:1: bad output format specification\n"),
    ("print -r -- $(( [16] 5 ))", 1, "", "zsh:1: bad base syntax\n"),
    ("integer -i 16 n=255; print -r -- $n $(( n )) $(( n + 1 )) $(( [#10] n )); n=16#1f; print -r -- $n", 0, "16#FF 255 256 255\n16#1F\n", ""),
    (r#"setopt cbases; integer -i 16 n=255; print -r -- $n $(( [#16] 255 )) "${n}" ${#n}; unsetopt cbases; print -r -- $n"#, 0, "0xFF 0xFF 0xFF 4\n16#FF\n", ""),
    ("setopt cbases octalzeroes; integer -i 8 n=9; print -r -- $n $(( [#8] 9 )); unsetopt octalzeroes; print -r -- $n; unsetopt cbases; print -r -- $n", 0, "011 011\n8#11\n8#11\n", ""),
    ("f() { x=$(( [#16] 9 )); return 4 }; print -r -- $(( [#8] 9 )) $(( 17 ))", 0, "8#11 17\n", ""),
    // FORCE_FLOAT.
    ("setopt forcefloat; print -r -- $(( 7 / 2 )) $(( 3 )) $(( 1 + 1 )) $(( 5 % 3 )) $(( 6 & 3 )) $(( 0x10 ))", 0, "3.5 3. 2. 2. 2 16.\n", ""),
    ("setopt forcefloat; i=7; integer n=7; print -r -- $(( i / 2 )) $(( n / 2 )) $(( i )) $(( n )) $(( i == 7 )) $(( n++ )) $(( ~n ))", 0, "3.5 3.5 7. 7. 1 7. -9\n", ""),
    ("setopt forcefloat; a=(4 5 6); print -r -- $(( a[2] )) $(( a[1 + 1] )) $(( 3 / 2 * 2 )); (( x = 3 )); typeset -p x; (( x += 1 )); typeset -p x", 0, "5. 5. 3.\ntypeset -F x=3.0000000000\ntypeset -F x=4.0000000000\n", ""),
    ("setopt forcefloat; print -r -- $(( 1 << 2 )) $(( [#16] 20 )) $(( !3 )) $(( 1 && 1 )) $(( 1 ? 2 : 3 ))", 0, "4 16#14 0 1 2.\n", ""),
    // The kind of number that an assignment gives and keeps.
    ("integer n; float -F 1 f; print -r -- $(( n = 2.7 )) $n $(( f = 2 )) $f $(( n += 1.5 )) $n $(( f += 1 )) $f", 0, "2 2 2. 2.0 3.5 3 3. 3.0\n", ""),
    ("integer n; print -r -- $(( (n = 2.7) * 2 )) $(( (n += 0.5) * 2 )) $(( n = m = 1.5 )) $n $m; typeset -p m", 0, "4 5. 1 1 1.5000000000\ntypeset -F m=1.5000000000\n", ""),
    ("unset u v; (( u = 1.5, v = 2 )); typeset -p u v; (( v = 2.5 )); typeset -p v", 0, "typeset -F u=1.5000000000\ntypeset -i v=2\ntypeset -i v=2\n", ""),
    ("unset u; (( u += 2 )); typeset -p u; unset u; (( u++ )); typeset -p u; unset u; print -r -- $(( ++u )) $(( u-- )) $u", 0, "typeset -i u=2\ntypeset -i u=1\n1 1 0\n", ""),
    ("s=abc; (( s = 3 )); typeset -p s; (( s = 1.5 )); typeset -p s; typeset -i i=5; (( i = 1.5 )); typeset -p i", 0, "typeset s=3\ntypeset s=1.5\ntypeset -i i=1\n", ""),
    // Arrays and associations.
    ("a=(1 2 3); print -r -- $(( a )) $(( a[1] )) $(( a[-1] )) $(( a[4] )) $(( a[0] ))", 1, "", "zsh:1: bad math expression: operator expected at `2 3'\n"),
    ("a=(5); print -r -- $(( a )) $(( a + 1 )); a=(); print -r -- $(( a )) $(( a[1] ))", 0, "5 6\n0 0\n", ""),
    ("a=(1 2 3); (( a = 4 )); print -r -- $?; typeset -p a; a=(5); (( a += 1 )); typeset -p a; a=(7); (( a++ )); typeset -p a", 0, "0\ntypeset -i a=4\ntypeset -a a=( 6 )\ntypeset -a a=( 8 )\n", ""),
    ("typeset -A h=(k 3); (( h = 4 )); print -r -- $?; typeset -p h", 0, "0\ntypeset -i h=4\n", ""),
    ("typeset -A h=(k 3 x 5); k=x; print -r -- $(( h[k] )) $(( h[$k] )) $(( h[none] )) $(( h[k]++ )) $(( h[new] = 7 )) $h[k] $h[new]", 0, "3 5 0 3 7 4 7\n", ""),
    ("a=(1 2 3); (( a[5] = 9 )); typeset -p a; (( a[-1] += 1, a[1]++ )); typeset -p a", 0, "typeset -a a=( 1 2 3 '' 9 )\ntypeset -a a=( 2 2 3 '' 10 )\n", ""),
    ("a=(1 2 3); (( a[0] = 9 )); print -r -- $? $a", 0, "2 1 2 3\n", "zsh:1: a: assignment to invalid subscript range\n"),
    ("a=(1 2 3); (( a[-9] = 9 )); print -r -- $? $a", 0, "0 9 1 2 3\n", ""),
    ("a=(1 2 3); print -r -- $(( a[1,2] )) no", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("a=(3 4 5); print -r -- $(( a[(r)4] )) $(( a[(i)5] )) $(( a[(I)9] )) $(( a[(r)9] ))", 0, "4 3 0 0\n", ""),
    ("a=(1 2 3); i=0; (( a[++i] += 5 )); print -r -- $i $a; (( a[i++]++ )); print -r -- $i $a; (( a[++i] = 8 )); print -r -- $i $a", 0, "1 6 2 3\n2 7 2 3\n3 7 2 8\n", ""),
    ("a=(1 2 3); i=1; print -r -- $(( a[i++] )) $i $(( a[i++] ? 1 : 0 )) $i $(( 0 && a[i++] )) $i", 0, "1 2 1 3 0 3\n", ""),
    ("unset n; i=1; print -r -- $(( n[i++] )) $i $(( n[i = 7] + 1 )) $i", 0, "0 1 1 1\n", ""),
    ("a=(1 2 3); print -r -- $(( a[a = 2] )); typeset -p a; a=(1 2 3); print -r -- $(( a[a = 1.5] + 1 ))", 0, "2\ntypeset -i a=2\n2.5\n", ""),
    ("a=(1 2 3); a[a[1]=3]=9; print -r -- $a; a[a[2]++,3]=7; print -r -- $a; a=(1 2 3); a[a[1]=2]+=8; print -r -- $a", 0, "3 2 9\n3 7\n2 28 3\n", ""),
    ("s=4567; print -r -- $(( s[2] )) $(( s[2,3] )) $(( s[-1] + 1 )); (( s[2] = 9 )); print -r -- $s", 0, "5 56 8\n4967\n", ""),
    ("integer n=4567; print -r -- $(( n[2] )); (( n[2] = 9 )); print -r -- $n", 0, "4567\n9\n", ""),
    (r#"s=2468; print -r -- ${s[s=2]} $s "${s[s=1]}" $s; w=3; s=2468; print -r -- ${s[s=1357,w]} $s"#, 0, "2 1 1\n1357\n", ""),
    ("a=(1 5); print -r -- ${a[a[1]++]} $a; print -r -- ${a[--a[1]]} $a; print -r -- $(( a[a[1]++] )) $a", 0, "2 2 5\n1 1 5\n2 2 5\n", ""),
    (r#"a=(1 2 3); print -r -- ${a[4294967297]} $(( a[4294967298] )) "<${a[4294967296]}>""#, 0, "1 2 <>\n", ""),
    ("a=(1 2 3); print -r -- $(( a[1] a[2] )) no", 1, "", "zsh:1: bad math expression: operator expected at `a[2] '\n"),
    // An error in an index is forgotten when more text follows.
    ("a=(5 6); (( a[1 2] )); print -r -- $?", 0, "2\n", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("a=(5 6); (( a[1 2] + 1 )); print -r -- $?; print -r -- $(( a[1 2] + 1 ))", 1, "2\n", "zsh:1: bad math expression: operator expected at `2'\nzsh:1: bad math expression: operator expected at `2'\n"),
    ("a=(5 6); print -r -- $(( a[1/0] + 1 )); print -r -- done", 1, "", "zsh:1: division by zero\n"),
    ("a=(5 6); print -r -- $(( 1 + a[1/0] )); print -r -- no", 1, "", "zsh:1: division by zero\n"),
    ("a=(5 6); (( a[1/0] = 3 )); print -r -- $? $a; (( a[1 2]++ )); print -r -- $? $a", 0, "2 5 6\n2 5 6\n", "zsh:1: division by zero\nzsh:1: bad math expression: operator expected at `2'\n"),
    ("a=(5 6); print -r -- $(( a[1/0] * 2, 7 )) $(( a[2] ))", 1, "", "zsh:1: division by zero\n"),
    (r#"a=(5 6 7); print -r -- "${a[1 2, 2 ]}" "${a[1/0, -1]}"; (( a[1/0, (1)] = 3 )); print -r -- $? $a"#, 0, "5 6 5 6 7\n0 3 6 7\n", "zsh:1: bad math expression: operator expected at `2'\nzsh:1: division by zero\nzsh:1: division by zero\n"),
    ("a=(5 6 7); print -r -- ${a[1/0,2]}; print -r -- no", 1, "", "zsh:1: division by zero\n"),
    ("a=(5 6 7); print -r -- ${a[1/0,(r)6]}; print -r -- no", 1, "", "zsh:1: division by zero\n"),
    ("a=(5 6 7); print -r -- ${a[1 2, 3 4]}; print -r -- no", 1, "", "zsh:1: bad math expression: operator expected at `2'\nzsh:1: bad math expression: operator expected at `4'\n"),
    ("a=(5 6); w='3 x'; print -r -- $(( a[1] + w )); (( a[1] += w )); print -r -- $? $a; print -r -- $(( w + 1 )); print -r -- no", 1, "5\n0 5 6\n", "zsh:1: bad math expression: operator expected at `x'\nzsh:1: bad math expression: operator expected at `x'\nzsh:1: bad math expression: operator expected at `x'\n"),
    // A warning stands in front of what the next command or function says.
    ("f() { print -ru2 -- in f; (( 1 )) }; functions -M f; print -r -- $(( 99999999999999999999 + f() ))", 0, "-8446744073709551616\n", "zsh:1: number truncated after 19 digits: 99999999999999999999 + f() \nin f\n"),
    ("(( y = 99999999999999999999 )); print -ru2 -- after; [[ 99999999999999999999 -gt 1 ]]; print -ru2 -- after", 0, "", "zsh:1: number truncated after 19 digits: 99999999999999999999 \nafter\nzsh:1: number truncated after 19 digits: 99999999999999999999\nafter\n"),
    ("(( y = 99999999999999999999 )); print -r -- a 2>/dev/null; [[ 99999999999999999999 -gt 1 ]]; print -r -- b 2>/dev/null", 0, "a\nb\n", "zsh:1: number truncated after 19 digits: 99999999999999999999 \nzsh:1: number truncated after 19 digits: 99999999999999999999\n"),
    ("for (( i = 99999999999999999999 * 0; i < 1; i++ )) print -r -- c 2>/dev/null", 0, "c\n", "zsh:1: number truncated after 19 digits: 99999999999999999999 * 0\n"),
    ("for (( i = 99999999999999999999 * 0; i < 1; i++ )) print -ru2 -- in $i; repeat 99999999999999999999*0+1 print -ru2 -- in", 0, "", "zsh:1: number truncated after 19 digits: 99999999999999999999 * 0\nin 0\nzsh:1: number truncated after 19 digits: 99999999999999999999*0+1\nin\n"),
    // The least integer, and a place in a number.
    (r#"integer i=-9223372036854775808; a=(1 2); repeat 3 { (( i = -9223372036854775807 - 1 )); print -r -- "<$(( a[i] ))>" $(( a[i] <= 3 )) }"#, 0, "<0> 1\n<0> 1\n<0> 1\n", "zsh:1: number truncated after 18 digits: 9223372036854775808\n"),
    ("integer i=-9223372036854775808; f=1.5; a=(1 2); (( f[1] = i, a[1] = i, i[1] = i )); print -r -- $f $a $i $(( a[i] ))", 0, "-922337203685477580.5 -922337203685477580 2 -922337203685477580 0\n", "zsh:1: number truncated after 18 digits: 9223372036854775808\n"),
    ("integer -i 16 n=3; (( n[1] = 255 )); print -r -- $n; float -F 2 g=1; (( g[1] = 7 )); print -r -- $g; (( n[1] = 2.5 )); print -r -- $n; (( g[1] = -9223372036854775807 - 1 )); print -r -- $(( g < -9e18 ))", 0, "16#FF\n7.00\n16#2\n1\n", ""),
    // Errors in the middle.
    ("i=1; (( i = 5, i / 0, i = 9 )); print -r -- $? $i", 0, "2 5\n", "zsh:1: division by zero\n"),
    ("i=1; print -r -- $(( i = 5 ; 3 )); print -r -- $i", 1, "", "zsh:1: bad math expression: invalid character: ;\n"),
    ("print -r -- $(( 1 + )); print -r -- no", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("print -r -- $(( 1 2 ))", 1, "", "zsh:1: bad math expression: operator expected at `2 '\n"),
    ("print -r -- $(( 3 = 4 ))", 1, "", "zsh:1: bad math expression: lvalue required\n"),
    ("print -r -- $(( 3++ ))", 1, "", "zsh:1: bad math expression: lvalue required\n"),
    ("print -r -- $(( ++3 )) $(( --3 )) $(( - -3 )) $(( +-+3 ))", 1, "", "zsh:1: bad math expression: lvalue required\n"),
    ("print -r -- $(( 1 @ 2 ))", 1, "", "zsh:1: bad math expression: invalid character: @\n"),
    (r#"print -r -- $(( "1" + 1 )) $(( 1\+1 ))"#, 1, "", "zsh:1: bad math expression: invalid character: \\\n"),
    ("i=4; print -r -- $((i++i)) no", 1, "", "zsh:1: bad math expression: operator expected at `i'\n"),
    ("i=4; print -r -- $((i+++i)) $((i---i)) $((i- -i)) $i", 0, "9 1 8 4\n", ""),
    ("i=1; let 'i = 3' 'i + ' 'i = 7'; print -r -- $? $i; let 'i = 0'; print -r -- $?; let 0 1; print -r -- $?", 0, "2 3\n1\n0\n", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("let 'x[1 y]'; print -r -- $?; let 'x[1 y]=2'; print -r -- $?; let '1 y'; print -r -- $?", 0, "1\n1\n2\n", "zsh:1: bad math expression: operator expected at `y'\nzsh:1: bad math expression: operator expected at `y'\n"),
    ("for (( i = 0; i < 3; i++ )) print -r -- $i; for (( ; j < 2; j++ )) print -r -- j$j; print -r -- $i $j", 0, "0\n1\n2\nj\nj1\n3 2\n", ""),
    ("for (( i = 0; i < 1 / 0; i++ )) print -r -- $i; print -r -- $? $i", 1, "", "zsh:1: division by zero\n"),
    ("for (( i = 1 2; 0; )) :; print -r -- $?", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("print -r -- $[ 1 + 2 ] $[3*4] $[ [#16] 31 ]; i=2; print -r -- $[i++] $[ i ] $i; a[$[1+1]]=5; print -r -- $#a", 0, "3 12 16#1F\n2 3 3\n2\n", ""),
    ("print -r -- $[ 1 + ]", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("setopt nounset; print -r -- $(( nope + 1 )); print -r -- no", 1, "", "zsh:1: nope: parameter not set\n"),
    ("setopt nounset; (( nope = 3 )); print -r -- $nope; (( ++nope2 )); print -r -- $?", 0, "3\n2\n", "zsh:1: nope2: parameter not set\n"),
    // The order of the operators.
    ("setopt cprecedences; print -r -- $(( 1 | 2 == 2 )) $(( 1 & 2 == 2 )) $(( 6 ^ 2 < 3 )) $(( 1 | 6 ^ 3 & 2 )) $(( 1 | 2 << 1 )) $(( 7 & 3 + 1 )) $(( 1 & 2 && 1 )) $(( 1 ^^ 0 || 1 ))", 0, "1 1 7 5 5 4 0 1\n", ""),
    ("print -r -- $(( 1 | 2 == 2 )) $(( 1 & 2 == 2 )) $(( 6 ^ 2 < 3 )) $(( 1 | 6 ^ 3 & 2 )) $(( 1 | 2 << 1 )) $(( 7 & 3 + 1 )) $(( 2 ** 3 << 1 )) $(( 1 || 0 ^^ 1 ))", 0, "0 0 0 5 5 4 64 0\n", ""),
    ("setopt cprecedences; print -r -- $(( 2 ** 3 ** 2 )) $(( 2 * 3 ** 2 )) $(( -2 ** 2 )) $(( 1 << 2 * 2 )) $(( 1 < 2 == 1 )) $(( 8 / 4 / 2 )) $(( 1 ? 2 : 3 | 4 ))", 0, "512 18 4 16 1 1 2\n", ""),
    // Functions.
    ("zmodload zsh/mathfunc; print -r -- $(( int(3.7) )) $(( abs(-4) )) $(( abs(-4.5) )) $(( floor(2.5) )) $(( max(1, 3) )) $(( sqrt(16) ))", 1, "", "zsh:1: unknown function: max\n"),
    ("zmodload zsh/mathfunc; print -r -- $(( ilogb(8) )) $(( logb(8) )) $(( scalb(3, 2) )) $(( j0(0) )) $(( j1(0) )) $(( jn(0, 0) )) $(( erf(0) )) $(( erfc(0) ))", 0, "3 3. 12. 1. 0. 1. 0. 1.\n", ""),
    ("zmodload zsh/mathfunc; print -r -- $(( y0(0) )) $(( y1(0) )) $(( yn(1, 0) )) $(( nextafter(1, 1) )) $(( signgam() )) $(( nextafter(1, 2) > 1 )) $(( nextafter(1, 2) < 1.5 ))", 0, "-Inf -Inf -Inf 1. 0 1 1\n", ""),
    ("zmodload zsh/mathfunc; i=1; print -r -- $(( nofn(i = 5) )); print -r -- $i", 1, "", "zsh:1: unknown function: nofn\n"),
    ("zmodload zsh/mathfunc; i=1; (( nofn(i = 5) )); print -r -- $? $i; (( sqrt(i = 9) )); print -r -- $? $i", 0, "2 1\n0 9\n", "zsh:1: unknown function: nofn\n"),
    ("zmodload zsh/mathfunc; print -r -- $(( sqrt() ))", 1, "", "zsh:1: wrong number of arguments: sqrt()\n"),
    ("zmodload zsh/mathfunc; print -r -- $(( sqrt(1, 2) ))", 1, "", "zsh:1: wrong number of arguments: sqrt(1, 2)\n"),
    ("zmodload zsh/mathfunc; print -r -- $(( sqrt(1/0) )) no", 1, "", "zsh:1: division by zero\n"),
    ("two() { (( $1 * 2 )) }; functions -M two 1 1; print -r -- $(( two(4) + two(two(1)) )) $(( two(1, 2) )) no", 1, "", "zsh:1: wrong number of arguments: two(1, 2)\n"),
    ("f() { (( [#16] $1 + 1 )) }; functions -M f; print -r -- $(( f(9) )) $(( 9 )) $(( f(1.5) ))", 0, "16#A 9 16#2\n", ""),
    ("f() { (( 1 / 0 )) }; functions -M f; print -r -- $(( f() )) $(( 3 + f() ))", 0, "0 3\n", "f: division by zero\nf: division by zero\n"),
    ("f() { true }; functions -M f; print -r -- $(( 5, f() )) $(( f() ))", 0, "0 0\n", ""),
    (r#"f() { print -r -- "$#:$1:$2" >&2; (( ${1:-0} )) }; functions -M f; print -r -- $(( f(1 + 1) )) $(( f( 3 , 4 ) )) $(( f() ))"#, 0, "2 3 0\n", "1:2:\n2:3:4\n0::\n"),
    (r#"f() { print -r -- "$#:$1"; }; functions -Ms f; print -r -- $(( f(1 + 1, 2) )) $(( f() ))"#, 0, "1:1 + 1, 2\n1:\n0 0\n", ""),
    ("functions -M nobody; print -r -- $(( nobody(1) ))", 1, "", "zsh:1: no such function: nobody\n"),
    ("f() { (( g(1) )) }; g() { (( $1 + 1 )) }; functions -M f; functions -M g; print -r -- $(( f() * 2 )) $(( g(f()) ))", 0, "4 3\n", ""),
    ("zmodload zsh/mathfunc; w='3 x'; (( nofn(w) )); print -r -- $?; (( sqrt(w) )); print -r -- $?; (( nofn(1) )); print -r -- $?", 0, "2\n2\n2\n", "zsh:1: unknown function: nofn\nzsh:1: bad math expression: operator expected at `x'\nzsh:1: unknown function: nofn\n"),
    ("zmodload zsh/mathfunc; print -r -- $(( int(9223372036854775807) )) $(( int(1234567890123456789) )) $(( abs(1234567890123456789) )) $(( int(-7) ))", 0, "-9223372036854775808 1234567890123456768 1234567890123456789 -7\n", ""),
    // Names that name each other.
    ("x=x; print -r -- $(( x ))", 1, "", "zsh:1: math recursion limit exceeded: x\n"),
    ("x='y + 1' y='z * 2' z=3; print -r -- $(( x )) $(( x * 2 )); y='x'; (( x )); print -r -- $?", 0, "7 14\n2\n", "zsh:1: math recursion limit exceeded: x\n"),
    ("x='3 4'; (( x )); print -r -- $?; (( x + 1 )); print -r -- $?; x='1 +'; (( x )); print -r -- $?", 0, "2\n2\n2\n", "zsh:1: bad math expression: operator expected at `4'\nzsh:1: bad math expression: operator expected at `4'\nzsh:1: bad math expression: operand expected at end of string\n"),
    ("x=; print -r -- $(( x )) $(( x + 1 )); x=' '; print -r -- $(( x )); x='i = 5'; print -r -- $(( x )) $i", 0, "0 1\n0\n5 5\n", ""),
    (r#"print -r -- $(( #a )) $(( ##a )) $(( ##\n )) $(( ##^A )); x=hello; print -r -- $(( #x )) $(( #x + 1 )) $(( #nope ))"#, 0, "0 97 10 1\n104 105 0\n", ""),
    ("setopt cprecedences; print -r -- $(( 1 | 2 == 2 )); unsetopt cprecedences; print -r -- $(( 1 | 2 == 2 )) $(( 1 << 2 + 1 )) $(( 6 & 3 + 1 ))", 0, "1\n0 5 3\n", ""),
    ("integer n=-9223372036854775808; print -r -- $n $(( n )); typeset -i 16 n; print -r -- $n; typeset +i n; print -r -- $n", 0, "-922337203685477580 -922337203685477580\n-16#CCCCCCCCCCCCCCC\n-16#CCCCCCCCCCCCCCC\n", "zsh:1: number truncated after 18 digits: 9223372036854775808\n"),
    ("float -F 2 f; (( f = 1.0 / 0 )); print -r -- $f; typeset -p f; (( f = -f )); typeset -p f", 0, "Inf\ntypeset -F f=Inf\ntypeset -F f=-Inf\n", ""),
    ("typeset -E f=nan g=-inf; print -r -- $f $g; typeset -p f g; float -F h=nan; typeset -p h; typeset -m h", 0, "NaN -Inf\ntypeset -E f=NaN\ntypeset -E g=-Inf\ntypeset -F h=NaN\nh=NaN\n", ""),
];

#[rustfmt::skip]
const EXPANSIONS: &[Case] = &[
    // An error in front of an offset, a subscript or an operator is reported and forgotten.
    (r#"a=(b c); p ${a[1 2]:1}; p ${a[1 2]#b} "${a[1 2]/b/x}"; p ${a[1 2][1]}"#, 1, "0\n", "zsh:1: bad math expression: operator expected at `2'\nzsh:1: bad math expression: operator expected at `2'\n"),
    ("a=(b c); p ${a[1 2]}; print -r -- no", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("a=(b c); p ${a[1 2]:-w}; p ${a[1 2]-w} ${a[1 2]:+w}", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    (r#"s=abc; p ${s[1/0]:u}; p "${s[1/0]:h}"; p ${s[2,1/0]:0:1}"#, 1, "", "zsh:1: division by zero\n"),
    ("s=abc; p ${${s[1 2]}:1}; p ${${s[1 2]}[1]}; p ${${s[1 2]}}; print -r -- no", 1, "0\n0\n", "zsh:1: bad math expression: operator expected at `2'\nzsh:1: bad math expression: operator expected at `2'\nzsh:1: bad math expression: operator expected at `2'\n"),
    ("s=abc; p ${${(l:1 2:)s}:1}; p ${${(l:1 2:)s}#a}", 1, "0\n", "zsh:1: bad math expression: operator expected at `2'\nzsh:1: bad math expression: operator expected at `2'\n"),
    ("a=(b c); p ${${a}[1 2]:1}; typeset -A h=(k v); p ${h[(n:1 2:r)*]:u}", 0, "0\n1 <V>\n", "zsh:1: bad math expression: operator expected at `2'\nzsh:1: bad math expression: operator expected at `2'\n"),
    ("unset nope; p ${nope[1 2]:-w}; p ${nope[1/0]#a}", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    // A nested (P): what the parameter holds is read again with the text around it.
    (r#"Foo=5; x=Foo-bar; p ${${(P)x}} ${${(P)x}:u}; x=Nope-bar; p ${${(P)x}} "${${(P)x}}""#, 0, "2 <5> <5>\n2 <bar> <bar>\n", ""),
    (r#"Foo=abc; x=Foo; p ${${(P)x}} ${${(P)x}[2]} ${${(P)x}#a} ${(U)${(P)x}} "${${(P)x}:1}""#, 0, "5 <abc> <b> <bc> <ABC> <bc>\n", ""),
    ("a=(b c d); x=a; p ${${(P)x}[2]} ${${(P)x}} ${#${(P)x}} ${(j:-:)${(P)x}}; x='a[2]'; p ${${(P)x}} ${${(P)x}[1]}", 0, "6 <c> <b> <c> <d> <3> <b-c-d>\n2 <c> <c>\n", ""),
    ("x='nope:-w v'; p ${${(P)x}}; x='nope#'; p ${${(P)x}}", 0, "1 <w v>\n0\n", ""),
    ("a=(b c); p ${${(P)a}}; print -r -- no", 1, "", "zsh:1: parameter name reference used with array\n"),
    ("x='a b'; p ${${(P)x}}; print -r -- no", 1, "", "zsh:1: bad substitution\n"),
    (r#"v=1; x='nope-a$v'; p ${${(P)x}}; x='nope-a`b'; p ${${(P)x}}; x='nope-a\b'; p ${${(P)x}}; x='nope-"a b"'; p ${${(P)x}}"#, 0, "1 <a$v>\n1 <a`b>\n1 <a\\b>\n1 <\"a b\">\n", ""),
    (r#"x="nope-a'b"; p ${${(P)x}} "${${(P)x}}"; x='nope-a}b'; p ${${(P)x}}"#, 0, "2 <a'b> <a'b>\n1 <a}b>\n", ""),
    // A part that an empty array does not have.
    ("none=(); p ${none[0]/#/Y}; p ${none[0]//*/Q}; p ${none[(R)*]/#/Y}; p x${none[(R)b]/%/Y}y", 0, "0\n0\n0\n1 <xy>\n", ""),
    (r#"none=(); p ${none[(r)*]/#/Y}; p ${none[1]/#/Y}; p ${none[2,3]/#/Y}; p "${none[0]/#/Y}"; p "${(@)none[0]/#/Y}""#, 0, "1 <Y>\n1 <Y>\n1 <Y>\n1 <Y>\n1 <>\n", ""),
    (r#"none=(); p ${none[0][1]/#/Y}; p ${none[0]#}; p "${(@)none[0]:/#/Y}"; p "${(@M)none[0]:#x}"; p "${(@)none[0]:#}""#, 0, "1 <Y>\n0\n1 <>\n1 <>\n1 <>\n", ""),
    ("a=(b); p ${a[0]/#/Y}; p ${a[(R)z]/#/Y}; p ${a[(r)z]/#/Y}; p ${${a:#*}[0]/#/Y}", 0, "0\n0\n1 <Y>\n1 <Y>\n", ""),
    // (k) reaches a parameter and not the words of a nested expansion.
    ("a=(ab cd ef); p ${(k)${a}[(r)c*]}; p ${(k)${a}[2]}; p ${(k)${a}[(R)z*]}; p ${(kv)${a}[(r)c*]}; p ${(k)${a}[(R)z*]:-w}", 0, "1 <cd>\n1 <cd>\n0\n1 <cd>\n1 <w>\n", ""),
    ("a=(ab cd ef); p ${(k)a[(r)c*]}; p ${(k)a[2]}; p ${(k)a[@][(r)c*]}; p ${(k)${a}[(i)c*]}; p ${(k)$(print ab cd)[(r)c*]}", 0, "1 <2>\n1 <2>\n1 <2>\n1 <2>\n1 <cd>\n", ""),
    ("typeset -A h=(k1 v1); p ${(k)h[(R)v1]}; p ${(k)h[(R)v1][1]}; p ${(k)h[(R)v*][(r)k1]}; p ${(k)${h}[(r)v1]}", 0, "1 <k1>\n1 <1>\n1 <1>\n1 <v1>\n", ""),
    // The mark of an empty word that was quoted.
    (r#"a=(b ""); p ${(q)"${a[@]}"}; p ${(q)"${a[@]}":u}; p "${(@q)a}"; p ${(qq)"${a[@]}"}; p ${(q)a}"#, 0, "2 <b> <>\n2 <B> <>\n2 <b> <''>\n2 <'b'> <''>\n2 <b> <''>\n", ""),
    (r#"a=(b ""); p ${(V)"${a[@]}"}; p ${(b)"${a[@]}"}; p ${(%)"${a[@]}"}; p ${(q%)"${a[@]}"}; p ${(Q)"${a[@]}"}; p ${(U)"${a[@]}"}"#, 0, "1 <b>\n1 <b>\n1 <b>\n2 <b> <''>\n1 <b>\n2 <B> <>\n", ""),
    // The word behind a separator at the end.
    (r#"s='x y '; p ${s:wq}; p "${s:wq}"; p ${s:wq:u}; p ${s:wh}; p ${s:wt}; s=' '; p ${s:wq}; s=; p "${s:wq}"; s='  x'; p ${s:wq}"#, 0, "1 <x y ''>\n1 <x y ''>\n1 <X Y ''>\n1 <. . .>\n1 <x y >\n1 < ''>\n1 <>\n1 <  x>\n", ""),
    (r#"s=a,,b,; p ${s:W:,:q}; p ${s:W:,:h}; s=,a; p ${s:W:,:q}; s=$'a\n'; p ${s:wq}"#, 0, "1 <a,,b,''>\n1 <.,,.,.>\n1 <,a>\n1 <a\n''>\n", ""),
    // The character that an unknown modifier is named by.
    ("s=a; p ${s:w}", 1, "", "zsh:1: unrecognized modifier `w'\n"),
    ("s=a; p ${s:gz}", 1, "", "zsh:1: unrecognized modifier `g'\n"),
    ("s=a; p ${s:fwz}", 1, "", "zsh:1: unrecognized modifier `f'\n"),
    ("s=a; p ${s:F:2:z}", 1, "", "zsh:1: unrecognized modifier `F'\n"),
    ("s=a; p ${s:u:z}", 1, "", "zsh:1: unrecognized modifier `z'\n"),
    ("s=a; p ${s:u:}", 1, "", "zsh:1: unrecognized modifier\n"),
    ("s=a; p ${s:gs/}", 1, "", "zsh:1: bad substitution\n"),
    // Quoting of # and ^.
    ("for x in 'a#b' 'a^b' '#a' '^a' 'a~b'; do p ${(q)x} ${(q-)x} ${x:q}; done", 0, "3 <a\\#b> <'a#b'> <a\\#b>\n3 <a\\^b> <'a^b'> <a\\^b>\n3 <\\#a> <'#a'> <\\#a>\n3 <\\^a> <'^a'> <\\^a>\n3 <a~b> <a~b> <a~b>\n", ""),
    // Characters from numbers.
    ("p ${(#):-65} ${(#):-0x41+1}; [[ ${(#):-$} == ${(#)$} ]]; print -r -- $?; p ${#${(#):-99999999999999999999999}}; p ${(X#):-1/0}; print -r -- no", 1, "2 <A> <B>\n0\n1 <1>\n", "zsh:1: division by zero\n"),
    (r#"p "${(#):-1/0}"; p "${(#):-1 2}""#, 0, "1 <>\n1 <>\n", ""),
];

/// Folders are written in another way on Windows.
#[cfg(unix)]
#[rustfmt::skip]
const FOLDERS: &[Case] = &[
    // The mark of an empty word that was quoted.
    (r#"cd /; a=(b "" c); p ${"${a[@]}":a}; p ${"${a[@]}":A}; p ${"${a[@]}":P}; p ${"${a[@]}":wa}; p ${"${a[@]}":a:t}; p ${"${a[@]}":a:h}"#, 0, "3 </b> </> </c>\n3 </b> </> </c>\n3 </b> </> </c>\n3 </b> </> </c>\n3 <b> <> <c>\n3 </> </> </>\n", ""),
    (r#"cd /; a=(b ""); p ${"${a[@]}":Q}; p ${"${a[@]}":wQ}; p ${"${a[@]}":F(2)Q}; p ${"${a[@]}":u}; p ${"${a[@]}":wq}; p ${"${a[@]}":gs/?/z/}; p ${"${a[@]}":wh}"#, 0, "1 <b>\n1 <b>\n1 <b>\n2 <B> <>\n2 <b> <>\n2 <b> <>\n2 <.> <.>\n", ""),
];
