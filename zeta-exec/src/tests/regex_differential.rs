//! Recorded with zsh 5.9.999.3-test and its zsh/pcre module (PCRE2 10.45).
//! Every script runs in a fresh shell. The last three columns are status, stdout and stderr.
use crate::tests::eval;

fn check(suffix: &str, cases: &[(&str, i32, &str, &str)]) {
    let mut failures = Vec::new();
    for &(body, status, stdout, stderr) in cases {
        let script = format!("zmodload zsh/pcre; {body}{suffix}");
        let (actual, out, err) = eval(&script);
        if (actual.last, out.as_str(), err.as_str()) != (status, stdout, stderr) {
            failures.push(format!(
                "{script}\nexpected {status} {stdout:?} {stderr:?}\ngot {} {out:?} {err:?}",
                actual.last
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn condition_captures() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("[[ baa =~ '(a|aa)' ]]", 0, "0/aa/2/3/aa/2/3\n", ""),
        ("[[ b =~ '(a)?(b)(c)?' ]]", 0, "0/b/1/1/,b,/-1,1,-1/-1,1,-1\n", ""),
        ("[[ abc =~ '()b()' ]]", 0, "0/b/2/2/,/2,3/1,2\n", ""),
        ("[[ abc =~ '^' ]]", 0, "0//1/0///\n", ""),
        ("[[ abc =~ '$' ]]", 0, "0//4/3///\n", ""),
        ("[[ '' =~ '()' ]]", 0, "0//1/0//1/0\n", ""),
        ("[[ éλ中z =~ '(λ)(中)' ]]", 0, "0/λ中/2/3/λ,中/2,3/2,3\n", ""),
        ("[[ ab =~ '(a|(ab))' ]]", 0, "0/ab/1/2/ab,ab/1,1/2,2\n", ""),
        ("[[ b =~ '(a*)b(c*)' ]]", 0, "0/b/1/1/,/1,2/0,1\n", ""),
        ("[[ aaa =~ '(a+)(a*)' ]]", 0, "0/aaa/1/3/aaa,/1,4/3,3\n", ""),
        ("[[ abc =~ '(b)(x)?' ]]", 0, "0/b/2/2/b,/2,-1/2,-1\n", ""),
        ("[[ abc =~ 'z+' ]]", 0, "1//////\n", ""),
        ("[[ abc =~ \"(b)\" ]]; [[ xyz =~ z ]]", 0, "0/z/3/3/b/2/2\n", ""),
        ("[[ abc =~ \"(b)\" ]]; [[ xyz =~ q ]]", 0, "1/b/2/2/b/2/2\n", ""),
        ("unsetopt casematch; [[ AbC =~ '(abc)' ]]", 0, "0/AbC/1/3/AbC/1/3\n", ""),
        ("setopt RE_MATCH_PCRE; [[ baa =~ '(a|aa)' ]]", 0, "0/a/2/2/a/2/2\n", ""),
        ("setopt RE_MATCH_PCRE; [[ b =~ '(a)?(b)(c)?' ]]", 0, "0/b/1/1/,b,/1,1,1/0,1,0\n", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '()b()' ]]", 0, "0/b/2/2/,/2,3/1,2\n", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '^' ]]", 0, "0//1/0///\n", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '$' ]]", 0, "0//4/3///\n", ""),
        ("setopt RE_MATCH_PCRE; [[ '' =~ '()' ]]", 0, "0//1/0//1/0\n", ""),
        ("setopt RE_MATCH_PCRE; [[ éλ中z =~ '(λ)(中)' ]]", 0, "0/λ中/2/3/λ,中/2,3/2,3\n", ""),
        ("setopt RE_MATCH_PCRE; [[ ab =~ '(a|(ab))' ]]", 0, "0/a/1/1/a,/1,1/1,0\n", ""),
        ("setopt RE_MATCH_PCRE; [[ b =~ '(a*)b(c*)' ]]", 0, "0/b/1/1/,/1,2/0,1\n", ""),
        ("setopt RE_MATCH_PCRE; [[ aaa =~ '(a+)(a*)' ]]", 0, "0/aaa/1/3/aaa,/1,4/3,3\n", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '(b)(x)?' ]]", 0, "0/b/2/2/b,/2,1/2,0\n", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ 'z+' ]]", 0, "1//////\n", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ \"(b)\" ]]; [[ xyz =~ z ]]", 0, "0/z/3/3/b/2/2\n", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ \"(b)\" ]]; [[ xyz =~ q ]]", 0, "1/b/2/2/b/2/2\n", ""),
        ("setopt RE_MATCH_PCRE; unsetopt casematch; [[ AbC =~ '(abc)' ]]", 0, "0/AbC/1/3/AbC/1/3\n", ""),
        ("[[ abc -pcre-match '(?<=a)(b)(?=c)' ]]", 0, "0/b/2/2/b/2/2\n", ""),
    ];
    check(
        r#"; print -r -- "$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}""#,
        CASES,
    );
}

#[test]
fn ksh_array_offsets() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("setopt ksharrays; [[ éλ中 =~ '(λ)(中)' ]]", 0, "0/λ中/1/2/λ,中/1,2/1,2\n", ""),
        ("setopt ksharrays; [[ éλ中 =~ '(x)?(λ)()' ]]", 0, "0/λ/1/1/,λ,/-1,1,2/-1,1,1\n", ""),
        ("setopt ksharrays; [[ éλ中 =~ '^' ]]", 0, "0//0/-1///\n", ""),
        ("setopt RE_MATCH_PCRE; setopt ksharrays; [[ éλ中 =~ '(λ)(中)' ]]", 0, "0/λ中/1/2/λ,中/1,2/1,2\n", ""),
        ("setopt RE_MATCH_PCRE; setopt ksharrays; [[ éλ中 =~ '(x)?(λ)()' ]]", 0, "0/λ/1/1/,λ,/0,1,2/-1,1,1\n", ""),
        ("setopt RE_MATCH_PCRE; setopt ksharrays; [[ éλ中 =~ '^' ]]", 0, "0//0/-1///\n", ""),
    ];
    check(
        r#"; print -r -- "$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match[@]}/${(j:,:)mbegin[@]}/${(j:,:)mend[@]}""#,
        CASES,
    );
}

#[test]
fn bash_rematch() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("setopt bashrematch; MATCH=old; [[ abc =~ '(a)(x)?(b)()' ]]", 0, "0/ab,a,,b,/old//\n", ""),
        ("setopt bashrematch ksharrays; MATCH=old; [[ abc =~ '(a)(x)?(b)()' ]]", 0, "0/ab,a,,b,/old//\n", ""),
        ("setopt RE_MATCH_PCRE; setopt bashrematch; MATCH=old; [[ abc =~ '(a)(x)?(b)()' ]]", 0, "0/ab,a,,b,/old//\n", ""),
        ("setopt RE_MATCH_PCRE; setopt bashrematch ksharrays; MATCH=old; [[ abc =~ '(a)(x)?(b)()' ]]", 0, "0/ab,a,,b,/old//\n", ""),
    ];
    check(
        r#"; print -r -- "$?/${(j:,:)BASH_REMATCH[@]}/$MATCH/$MBEGIN/$MEND""#,
        CASES,
    );
}

#[test]
fn builtin_captures() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("pcre_compile -a a; pcre_match ba", 0, "1///////\n", ""),
        ("pcre_compile -i '(a)'; pcre_match A", 0, "0/A/A/////\n", ""),
        ("pcre_compile -x ' a ( b ) '; pcre_match ab", 0, "0/b/ab/////\n", ""),
        ("pcre_compile -s 'a.b'; pcre_match $'a\\nb'", 0, "0//a\nb/////\n", ""),
        ("pcre_compile -m '^b'; pcre_match $'a\\nb'", 0, "0//b/////\n", ""),
        ("pcre_compile -- -a; pcre_match -- -a", 0, "0//-a/////\n", ""),
        ("pcre_compile '(λ)(中)'; pcre_match -b éλ中", 0, "0/λ,中/λ中/2 7////\n", ""),
        ("pcre_compile 'a'; match=(old); pcre_match a", 0, "0//a/////\n", ""),
        ("pcre_compile '(a)(x)?'; pcre_match -b a", 0, "0/a,/a/0 1////\n", ""),
        ("pcre_compile '(x)?(a)'; pcre_match a", 0, "0/,a/a/////\n", ""),
        ("pcre_compile '()'; pcre_match -b ''", 0, "0///0 0////\n", ""),
        ("pcre_compile '(a|ab)'; pcre_match -db abc", 0, "0/ab,a//0 2////\n", ""),
        ("pcre_compile 'a'; pcre_match -dv val a", 0, "1///////\n", "zsh:pcre_match:1: -d cannot be combined with -v\n"),
        ("pcre_compile 'a'; pcre_match -dA map a", 0, "1///////\n", "zsh:pcre_match:1: -d cannot be combined with -A\n"),
        ("pcre_compile 'a'; pcre_match -n -1 aa", 0, "1///////\n", "zsh:pcre_match:1: integer expected: -1\n"),
        ("pcre_compile 'a'; pcre_match -na aa", 0, "1///////\n", "zsh:pcre_match:1: integer expected: a\n"),
        ("pcre_compile 'a'; pcre_match -n2 aa", 0, "1///////\n", ""),
        ("pcre_compile 'a'; pcre_match -n3 aa", 0, "1///////\n", ""),
        ("pcre_compile '$'; pcre_match -n2 aa", 0, "1///////\n", ""),
        ("pcre_compile '.'; pcre_match -n1 éa", 0, "1///////\n", "zsh:pcre_match:1: error in pcre matching for éa: bad offset into UTF string\n"),
        ("pcre_compile 'a'; pcre_match -bn2 éa", 0, "0//a/2 3////\n", ""),
        ("pcre_compile 'a'; pcre_match -n +1 aa", 0, "0//a/////\n", ""),
        ("pcre_compile 'a'; pcre_match -n '' aa", 0, "0//a/////\n", ""),
        ("pcre_compile '(a+)'; pcre_match -b aa; pcre_match -b x", 0, "1/aa/aa/0 2////\n", ""),
    ];
    check(
        r#"; print -r -- "$?/${(j:,:)match}/$MATCH/$ZPCRE_OP/$MBEGIN/$MEND/${(j:,:)mbegin}/${(j:,:)mend}""#,
        CASES,
    );
}

#[test]
fn conditions_and_diagnostics() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("[[ abc =~ 'zz' ]]", 1, "", ""),
        ("[[ abc =~ 'b' ]]", 0, "", ""),
        ("[[ abc =~ '[' ]]", 1, "", "zsh:1: failed to compile regex: Invalid regular expression\n"),
        ("[[ abc =~ '[abc' ]]", 1, "", "zsh:1: failed to compile regex: Unmatched [, [^, [:, [., or [=\n"),
        ("[[ abc =~ '(' ]]", 1, "", "zsh:1: failed to compile regex: Unmatched ( or \\(\n"),
        ("[[ abc =~ '[z-a]' ]]", 1, "", "zsh:1: failed to compile regex: Invalid range end\n"),
        ("[[ abc =~ '*a' ]]", 1, "", "zsh:1: failed to compile regex: Invalid preceding regular expression\n"),
        ("[[ abc =~ 'a{3,1}' ]]", 1, "", "zsh:1: failed to compile regex: Invalid content of \\{\\}\n"),
        ("[[ abc =~ '(?=a)' ]]", 1, "", "zsh:1: failed to compile regex: Invalid preceding regular expression\n"),
        ("[[ abc =~ '\\' ]]", 1, "", "zsh:1: failed to compile regex: Trailing backslash\n"),
        ("[[ abc =~ '[[:bad:]]' ]]", 1, "", "zsh:1: failed to compile regex: Invalid character class name\n"),
        ("[[ abc =~ 'a{' ]]", 1, "", "zsh:1: failed to compile regex: Unmatched \\{\n"),
        ("[[ abc =~ 'a**' ]]", 0, "", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ 'zz' ]]", 1, "", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ 'b' ]]", 0, "", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '[' ]]", 1, "", "zsh:1: failed to compile regexp /[/: missing terminating ] for character class\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '[abc' ]]", 1, "", "zsh:1: failed to compile regexp /[abc/: missing terminating ] for character class\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '(' ]]", 1, "", "zsh:1: failed to compile regexp /(/: missing closing parenthesis\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '[z-a]' ]]", 1, "", "zsh:1: failed to compile regexp /[z-a]/: range out of order in character class\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '*a' ]]", 1, "", "zsh:1: failed to compile regexp /*a/: quantifier does not follow a repeatable item\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ 'a{3,1}' ]]", 1, "", "zsh:1: failed to compile regexp /a{3,1}/: numbers out of order in {} quantifier\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '(?=a)' ]]", 0, "", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '\\' ]]", 1, "", "zsh:1: failed to compile regexp /\\/: \\ at end of pattern\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ '[[:bad:]]' ]]", 1, "", "zsh:1: failed to compile regexp /[[:bad:]]/: unknown POSIX class name\n"),
        ("setopt RE_MATCH_PCRE; [[ abc =~ 'a{' ]]", 1, "", ""),
        ("setopt RE_MATCH_PCRE; [[ abc =~ 'a**' ]]", 1, "", "zsh:1: failed to compile regexp /a**/: quantifier does not follow a repeatable item\n"),
        ("unsetopt casematch; [[ AbC -pcre-match 'abc' ]]", 1, "", ""),
        ("setopt rematchpcre nocasematch; [[ AbC -pcre-match 'abc' ]]", 0, "", ""),
        ("[[ abc -pcre-match '(' ]]", 1, "", "zsh:1: failed to compile regexp /(/: missing closing parenthesis\n"),
        ("setopt ksharrays bashrematch; [[ abc -pcre-match '(a)(b)' ]]; print ${BASH_REMATCH[0]} ${BASH_REMATCH[1]} ${BASH_REMATCH[2]}", 0, "ab a b\n", ""),
        ("[[ abc -pcre-match '(?<first>a)(?<last>bc)' ]]; print ${.pcre.match[first]} ${.pcre.match[last]}", 0, "a bc\n", ""),
        ("setopt bashrematch ksharrays; pcre_compile '(a)'; pcre_match -b a; print $MATCH ${match[0]} $ZPCRE_OP ${BASH_REMATCH[0]}", 0, "a a 0 1\n", ""),
        ("[[ abc =~ 'a{2' ]]", 1, "", "zsh:1: failed to compile regex: Unmatched \\{\n"),
        ("[[ abc =~ 'a{x}' ]]", 1, "", "zsh:1: failed to compile regex: Invalid content of \\{\\}\n"),
        ("[[ abc =~ 'a{2,x}' ]]", 1, "", "zsh:1: failed to compile regex: Invalid content of \\{\\}\n"),
        ("[[ abc =~ 'a{40000}' ]]", 1, "", "zsh:1: failed to compile regex: Regular expression too big\n"),
        ("[[ abc =~ 'a{,2}' ]]", 0, "", ""),
        ("[[ abc =~ 'a{2,3}+' ]]", 1, "", ""),
        ("[[ abc =~ '\\1' ]]", 1, "", "zsh:1: failed to compile regex: Invalid back reference\n"),
        ("[[ abc =~ '[^' ]]", 1, "", "zsh:1: failed to compile regex: Invalid regular expression\n"),
        ("[[ abc =~ '[]' ]]", 1, "", "zsh:1: failed to compile regex: Unmatched [, [^, [:, [., or [=\n"),
        ("[[ abc =~ 'a[' ]]", 1, "", "zsh:1: failed to compile regex: Invalid regular expression\n"),
        ("[[ abc =~ '(a)\\2' ]]", 1, "", "zsh:1: failed to compile regex: Invalid back reference\n"),
        ("[[ abc =~ 'a)' ]]", 1, "", ""),
        ("[[ abc =~ '^*' ]]", 1, "", "zsh:1: failed to compile regex: Invalid preceding regular expression\n"),
        ("[[ abc =~ '[[:digit:]' ]]", 1, "", "zsh:1: failed to compile regex: Unmatched [, [^, [:, [., or [=\n"),
        ("[[ abc =~ '[a-b-c]' ]]", 1, "", "zsh:1: failed to compile regex: Invalid range end\n"),
        ("[[ $'a\\0b' =~ b ]]", 1, "", ""),
        ("setopt rematchpcre; [[ $'a\\0b' =~ b ]]", 0, "", ""),
        ("[[ abc =~ $'a\\0x' ]]", 0, "", ""),
        ("setopt rematchpcre; [[ abc =~ $'a\\0x' ]]", 1, "", ""),
        ("[[ abc =~ a ]]; print ${(t)MBEGIN} ${(t)MEND}", 0, "integer integer\n", ""),
        ("setopt rematchpcre; [[ abc =~ a ]]; print ${(t)MBEGIN} ${(t)MEND}", 0, "integer integer\n", ""),
        ("LC_ALL=C; [[ éλb =~ '(b)' ]]; print $MBEGIN $MEND $mbegin $mend", 0, "5 5 5 5\n", ""),
        ("setopt rematchpcre; LC_ALL=C; [[ éλb =~ '(b)' ]]; print $MBEGIN $MEND $mbegin $mend", 0, "5 5 5 5\n", ""),
        ("unsetopt multibyte; [[ éλb =~ '(b)' ]]; print $MBEGIN $MEND $mbegin $mend", 0, "5 5 5 5\n", ""),
        ("setopt rematchpcre; unsetopt multibyte; [[ éλb =~ '(b)' ]]; print $MBEGIN $MEND $mbegin $mend", 0, "5 5 5 5\n", ""),
        ("[[ x -pcre-match '(x)' ]]; pcre_compile -aix ' a ( b ) '; pcre_match -n2 -b -v hit -a parts -- éAb; print $hit $parts $MBEGIN $MEND $mbegin $mend $ZPCRE_OP", 0, "Ab b 1 1 1 1 2 4\n", ""),
    ];
    check("", CASES);
}

#[test]
fn builtin_options() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("pcre_study", 1, "", "zsh:pcre_study:1: no pattern has been compiled for study\n"),
        ("pcre_study foo", 1, "", "zsh:pcre_study:1: too many arguments\n"),
        ("pcre_study -x", 1, "", "zsh:pcre_study:1: too many arguments\n"),
        ("pcre_match abc", 1, "", "zsh:pcre_match:1: no pattern has been compiled\n"),
        ("pcre_compile", 1, "", "zsh:pcre_compile:1: not enough arguments\n"),
        ("pcre_compile a b", 1, "", "zsh:pcre_compile:1: too many arguments\n"),
        ("pcre_compile -z a", 1, "", "zsh:pcre_compile:1: bad option: -z\n"),
        ("pcre_compile '['", 1, "", "zsh:pcre_compile:1: error in regex: missing terminating ] for character class\n"),
        ("pcre_compile '('", 1, "", "zsh:pcre_compile:1: error in regex: missing closing parenthesis\n"),
        ("pcre_compile '*x'", 1, "", "zsh:pcre_compile:1: error in regex: quantifier does not follow a repeatable item\n"),
        ("pcre_compile '(?<a>x)(?<a>y)'", 1, "", "zsh:pcre_compile:1: error in regex: two named subpatterns have the same name (PCRE2_DUPNAMES not set)\n"),
        ("pcre_compile foo; pcre_compile '['; pcre_study", 1, "", "zsh:pcre_compile:1: error in regex: missing terminating ] for character class\nzsh:pcre_study:1: no pattern has been compiled for study\n"),
        ("pcre_compile foo; pcre_study; pcre_study", 0, "", ""),
        ("pcre_compile foo; pcre_study -x", 1, "", "zsh:pcre_study:1: too many arguments\n"),
        ("pcre_compile foo; pcre_study foo", 1, "", "zsh:pcre_study:1: too many arguments\n"),
        ("pcre_compile foo; pcre_match -z a", 1, "", "zsh:pcre_match:1: bad option: -z\n"),
        ("pcre_compile foo; pcre_match -a", 1, "", "zsh:pcre_match:1: argument expected: -a\n"),
        ("pcre_compile foo; pcre_match -v", 1, "", "zsh:pcre_match:1: argument expected: -v\n"),
        ("pcre_compile foo; pcre_match -n", 1, "", "zsh:pcre_match:1: argument expected: -n\n"),
        ("pcre_compile foo; pcre_match", 1, "", "zsh:pcre_match:1: not enough arguments\n"),
        ("pcre_compile foo; pcre_match a b", 1, "", "zsh:pcre_match:1: too many arguments\n"),
        ("pcre_compile '(?<id>[0-9]+)'; pcre_match -A seen -a parts -v val -b x123; print $val $parts $seen[id] $ZPCRE_OP", 0, "123 123 123 1 4\n", ""),
        ("pcre_compile '(a)(b)'; pcre_match -vhit -abits ab; print $hit $bits", 0, "ab a b\n", ""),
        ("pcre_compile -a '(b)'; pcre_match -bn1 ab; print $MATCH $ZPCRE_OP", 0, "b 1 2\n", ""),
        ("pcre_compile -", 1, "", "zsh:pcre_compile:1: not enough arguments\n"),
        ("pcre_compile --", 1, "", "zsh:pcre_compile:1: not enough arguments\n"),
        ("pcre_compile +i a", 1, "", "zsh:pcre_compile:1: too many arguments\n"),
        ("pcre_study --", 1, "", "zsh:pcre_study:1: no pattern has been compiled for study\n"),
        ("pcre_match -z", 1, "", "zsh:pcre_match:1: bad option: -z\n"),
        ("pcre_match -n bad foo", 1, "", "zsh:pcre_match:1: no pattern has been compiled\n"),
        ("pcre_match", 1, "", "zsh:pcre_match:1: not enough arguments\n"),
        ("pcre_compile foo; pcre_match -n 1x foo", 1, "", "zsh:pcre_match:1: integer expected: 1x\n"),
        ("pcre_compile 'a'; pcre_match -n0 a; print $#match ${+match}", 0, "0 1\n", ""),
        ("pcre_compile foo; pcre_match -v 1bad foo", 0, "", "zsh:1: not an identifier: 1bad\n"),
        ("pcre_compile foo; pcre_match -a xx-yy foo", 0, "", "zsh:1: not an identifier: xx-yy\n"),
        ("pcre_compile 'x'; pcre_match -n2147483648 x", 1, "", "zsh:pcre_match:1: integer expected: 2147483648\n"),
        ("pcre_compile 'x'; pcre_match -n-0 x", 0, "", ""),
    ];
    check("", CASES);
}

#[test]
fn option_terminators_and_posix_intervals() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("pcre_compile a; pcre_study -", 1, "", "zsh:pcre_study:1: too many arguments\n"),
        ("pcre_compile a; pcre_study --", 0, "", ""),
        ("pcre_compile -- -; pcre_match -- -", 0, "", ""),
        ("pcre_compile a; pcre_match -n 1 -", 1, "", "zsh:pcre_match:1: not enough arguments\n"),
        ("pcre_compile a; pcre_match -n 1 -- -", 1, "", ""),
        ("pcre_compile -i 'a'; pcre_match -b A; print $MATCH $ZPCRE_OP", 0, "A 0 1\n", ""),
        ("[[ a =~ '[[:alpha:]{3,1}]' ]]", 0, "", ""),
        ("[[ x =~ '[{3,1}]' ]]", 1, "", ""),
        ("[[ '{3,1}' =~ '\\{3,1\\}' ]]", 0, "", ""),
        ("[[ 123 =~ '[[:digit:]]{3,2}' ]]", 1, "", "zsh:1: failed to compile regex: Invalid content of \\{\\}\n"),
        ("[[ abc =~ 'a{2,}' ]]", 1, "", ""),
        ("[[ aaa =~ 'a{2,}' ]]; print $MATCH", 0, "aaa\n", ""),
        ("[[ abc =~ 'a{,}' ]]; print $MATCH", 0, "a\n", ""),
        ("[[ abc =~ 'a{}' ]]", 1, "", "zsh:1: failed to compile regex: Invalid content of \\{\\}\n"),
        ("[[ abc =~ 'a{1,2,3}' ]]", 1, "", "zsh:1: failed to compile regex: Invalid content of \\{\\}\n"),
        ("[[ abc =~ 'a{b' ]]", 1, "", "zsh:1: failed to compile regex: Unmatched \\{\n"),
        ("[[ abc =~ '{2,1}' ]]", 1, "", "zsh:1: failed to compile regex: Invalid preceding regular expression\n"),
        ("[[ abc =~ '{' ]]", 1, "", "zsh:1: failed to compile regex: Invalid preceding regular expression\n"),
        ("[[ abc =~ 'a{3,2}x' ]]", 1, "", "zsh:1: failed to compile regex: Invalid content of \\{\\}\n"),
        ("[[ abc =~ '(.+)' ]]; print $MBEGIN $MEND $match $mbegin $mend", 0, "1 3 abc 1 3\n", ""),
        ("setopt ksharrays; [[ b -pcre-match '()b()' ]]; print $MATCH $MBEGIN $MEND ${mbegin[@]} ${mend[@]}", 0, "b 0 0 0 1 -1 0\n", ""),
        ("unsetopt multibyte; [[ é =~ '^.$' ]]", 0, "", ""),
        ("LC_ALL=C; [[ é =~ '^..$' ]]", 0, "", ""),
        ("setopt RE_MATCH_PCRE; [[ a -regex-match '(x)?a' ]]; print $mbegin $mend", 2, "", "zsh:1: unknown condition: -regex-match\n"),
    ];
    check("", CASES);
}

#[test]
fn bounded_backtracking() {
    #[rustfmt::skip]
    const CASES: &[(&str, i32, &str, &str)] = &[
        ("setopt rematchpcre; [[ aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaX =~ '^(a+)+$' ]]", 1, "", "zsh:1: pcre_exec() error [-47]\n"),
        ("pcre_compile '^(a+)+$'; pcre_match aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaX", 1, "", "zsh:pcre_match:1: error in pcre matching for aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaX: match limit exceeded\n"),
        ("[[ aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaX =~ '^(a+)+$' ]]", 1, "", ""),
    ];
    let start = std::time::Instant::now();
    check("", CASES);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}
