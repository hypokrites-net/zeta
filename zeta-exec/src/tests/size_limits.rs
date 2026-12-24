//! Sizes and depths that scripts reach and zsh takes, and the errors that come
//! before the memory or the stack ends (T2062). zsh 5.9.3 answers the scripts
//! of `expect` the same.

use super::{eval, eval_at, expect};
use crate::{Data, Interactive, Parameter, platform::Descriptors};
use std::sync::Arc;

fn fails(script: &str, message: &str) {
    let (status, out, err) = eval(&format!("{script}; print after"));
    assert_eq!((status.last, out.as_str()), (1, ""), "{script}: {err}");
    assert_eq!(err, format!("zsh:1: {message}\n"), "{script}");
}

#[test]
fn braces_make_more_than_a_hundred_thousand_words() {
    expect(
        "a=({1..150000}); print $#a $a[-1]; a=({1..400}{1..400}); print $#a $a[-1]",
        0,
        "150000 150000\n160000 400400\n",
    );
    fails(": {1..100000000000}", "brace expansion too large");
}

#[test]
fn arrays_multiply_to_more_than_a_hundred_thousand_words() {
    expect(
        "a=({1..400}); b=($^a$^a); print $#b $b[-1]; c=(${b:^b}); print $#c",
        0,
        "160000 400400\n320000\n",
    );
    fails("a=({1..90000}); b=($^a$^a)", "array expansion too large");
}

#[test]
fn a_word_multiplies_many_arrays() {
    let word = "$b".repeat(200);
    let script = format!("setopt rcexpandparam; b=(1); x=({word}); print $#x $#x[1]");
    expect(&script, 0, "1 200\n");
}

#[test]
fn a_file_pattern_finds_more_than_a_hundred_thousand_names() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..320 {
        std::fs::write(dir.path().join(i.to_string()), "").unwrap();
    }
    let script = r#"b=(${(s: :)${(l:640::* :)}}); a=(${~b}); print $#b $#a"#;
    let (status, out, err) = eval_at(script, dir.path());
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "320 102400\n", "")
    );
}

#[test]
fn an_evaluated_text_has_more_than_a_hundred_thousand_words() {
    expect(
        r#"alias zz=ls; a=({1..60000}); eval "b=($a $a)"; print $#b"#,
        0,
        "120000\n",
    );
}

#[test]
fn a_pattern_goes_through_a_long_text() {
    expect(
        r#"x=$(printf 'line %d of the log is ok\n' {1..12000}); print $#x
        [[ $x == *(error|fail)* ]] || print no
        case $x in *(error|fail)*) print yes;; *) print no;; esac
        y=${x#*(foo|line 9)}; print $#y"#,
        0,
        "324893\nno\nno\n324695\n",
    );
}

#[test]
fn text_of_more_than_16_mib_is_joined_and_changed() {
    let word = "0123456789".repeat(10);
    let script = format!(
        r#"x=${{(l:17000000::{word}:)}}; a=("$x" b); y=${{(j:,:)a}}; print $#y
        b=($^a.c); print $#b $#b[1]"#
    );
    expect(&script, 0, "17000002\n2 17000002\n");
}

#[test]
fn a_substitution_and_a_here_string_hold_more_than_64_mib() {
    let word = "0123456789".repeat(100);
    let script =
        format!("x=$(print -rn -- ${{(l:67200000::{word}:)}}); print $#x; : <<<$x; print $?");
    expect(&script, 0, "67200000\n0\n");
}

#[test]
fn an_element_far_behind_the_end_makes_the_array_longer() {
    expect(
        "a=(x); a[1500000]=1; print $#a $a[1] $a[-1]; a[1200000]=y; print $#a $a[1200000]",
        0,
        "1500000 x 1\n1500000 y\n",
    );
    expect("argv[1000002]=x; print $#", 0, "1000002\n");
    expect("1000003=x; print $#", 0, "1000003\n");
    expect("a=([1000004]=x); print $#a", 0, "1000004\n");
    fails(
        "a=(x); a[2000000000]=1",
        "a: assignment to invalid subscript range",
    );
}

#[test]
fn funcnest_can_be_raised() {
    let count = "f() { (( n++ > N )) || f }; n=0; f; print $n";
    expect(&format!("N=498; {count}"), 0, "500\n");
    expect(&format!("FUNCNEST=2000 N=1000; {count}"), 0, "1002\n");
    // As in zsh a negative value is no limit.
    expect(&format!("FUNCNEST=-1 N=1000; {count}"), 0, "1002\n");
    let (status, out, err) = eval("FUNCNEST=99999; f() { f }; f; print after");
    assert_eq!((status.last, out.as_str()), (1, ""));
    // More would not help here.
    assert_eq!(err, "f: maximum nested function level reached\n");
}

#[test]
fn eval_source_and_expansions_nest_deeply() {
    expect(
        r#"f() { (( $1 )) && { eval "f $(($1-1))" } }; f 200; print ok"#,
        0,
        "ok\n",
    );
    for (step, count) in [
        (r"\${x:-$s}", 500),
        (r#"\${x:-\"$s\"}"#, 200),
        (r"\${\${x}:-$s}", 200),
        (r"\$(print $s)", 80),
    ] {
        let script =
            format!(r#"s=x; for i in {{1..{count}}}; do s="{step}"; done; eval "print $s""#);
        expect(&script, 0, "x\n");
    }
}

/// The value of a substitution that was too deep must not be used.
#[test]
fn too_deep_an_expansion_gives_no_value() {
    expect(
        "f() { if (( $1 )); then print $(( $(f $(($1-1))) + 1 )); else print 0; fi }; f 80",
        0,
        "80\n",
    );
    expect(
        r#"f() { if (( $1 )); then print "$(f $(($1-1)))x"; else print 0; fi }; x=$(f 80); print $#x"#,
        0,
        "81\n",
    );
    let message = "substitution nested too deeply";
    fails(r"x='${(e)x}'; print ${(e)x}", message);
    for around in [
        "print $(( $(print ${(e)x}; print 7) + 1 ))",
        "print ${ print ${(e)x} }",
        "( y=$(: ${(e)x}); print $y )",
        "print $(print ${(e)x}) | read y; print $y",
        "emulate sh; : | : $(: ${(e)x})",
        "eval 'y=$(: ${(e)x})'; print $y",
        "f() { local y=$(: ${(e)x}); print $y }; f",
        "for y in $(: ${(e)x}); do print $y; done",
    ] {
        let (status, out, err) = eval(&format!("x='${{(e)x}}'; {around}; print after"));
        assert_eq!((status.last, out.as_str()), (1, ""), "{around}: {err}");
        assert_eq!(err.matches(message).count(), 1, "{around}: {err}");
    }
}

/// An integer takes the base of the last constant, which each thread keeps.
#[test]
fn a_new_stack_knows_the_last_base() {
    use crate::arithmetic::{last_base, set_last_base};
    let dir = tempfile::tempdir().unwrap();
    let mut session = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    set_last_base(Some(16));
    let inner = session.shell.on_new_stack(|_| {
        let base = last_base();
        set_last_base(Some(8));
        base
    });
    assert_eq!((inner.ok().flatten(), last_base()), (Some(16), Some(8)));
}

/// A copy of the table for each entry made emptying it quadratic.
#[test]
fn an_entry_is_unset_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let shell = &mut session.shell;
    shell
        .evaluate(b"typeset -A h=(a 1 b 2 c 3)", "test", &fds)
        .unwrap();
    let place = |shell: &crate::Shell<'_>| match shell.variables.get("h") {
        Some(Parameter {
            data: Data::Association(map),
            ..
        }) => (Arc::as_ptr(map), map.len()),
        _ => panic!("h is no association"),
    };
    let (before, _) = place(shell);
    shell.evaluate(b"unset 'h[b]'", "test", &fds).unwrap();
    assert_eq!(place(shell), (before, 2));
    expect(
        "typeset -A h=(a 1 b 2 'c]' 3); g=(${(kv)h}); unset 'h[b]' 'h[no]'; print ${(kv)h} - $#g",
        0,
        "c] 3 a 1 - 6\n",
    );
}

#[test]
fn a_number_too_large_for_a_descriptor_is_no_file() {
    for redirection in [">&", "1>&", "<&"] {
        for number in ["99999999999", "2147483648", "'99999999999'"] {
            let (status, out, err) = eval(&format!(
                ": {redirection}{number}; print $?; a=(9*(N) 2*(N)); print $#a"
            ));
            assert_eq!((status.last, out.as_str()), (0, "1\n0\n"), "{err}");
            let number = number.trim_matches('\'');
            assert_eq!(err, format!("zsh:1: {number}: bad file descriptor\n"));
        }
    }
    expect(": >&12abc; print 1*", 0, "12abc\n");
}
