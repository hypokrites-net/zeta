//! What a loop keeps from one pass to the next, against zsh 5.9.3: the
//! pattern of a word that holds no parameter, in `case` and in
//! `[[ x = word ]]`, and the short way to `${name:t}` and `${(qq)name}`.
//!
//! `kept_words_5_9_3.txt` holds what that release answered to each line, run
//! as `TERM=xterm zsh -fc LINE` in an empty directory, in the form of
//! `builtins_5_9_3.txt`. A line `# name` starts a group of cases. To record a
//! case again, run the line in zsh 5.9.3; never take zeta's own answer.
//!
//! The tests count what was read and what was kept. None measures time.
//! A function of zsh keeps the patterns of its `case` and `[[ ]]` even when
//! an option changes, so every case here stands outside of a function.

use super::builtins_differential::{Case, cases, check, command_string};
use crate::{own, pattern};

const TABLE: &str = include_str!("kept_words_5_9_3.txt");

fn group(name: &str) -> Vec<Case> {
    let mut inside = false;
    let mut text = String::new();
    for line in TABLE.lines() {
        match line.strip_prefix("# ") {
            Some(heading) => inside = heading == name,
            None if inside => {
                text.push_str(line);
                text.push('\n');
            }
            None => {}
        }
    }
    let cases = cases(&text);
    assert!(!cases.is_empty(), "{name}");
    cases
}

/// What one case counted.
#[derive(Debug, PartialEq)]
struct Counts {
    /// Patterns read from their text.
    parsed: usize,
    /// Words made into the text of a pattern.
    read: usize,
    /// Words that a kept pattern answered for.
    kept: usize,
    /// Parameters expanded the long way.
    long: usize,
}

/// Runs each case of a group with nothing kept before it, checks its answer
/// against that of zsh and tells what it counted.
fn run(name: &str) -> Vec<Counts> {
    let now = || {
        [
            pattern::PARSES.get(),
            pattern::WORDS_READ.get(),
            pattern::WORDS_KEPT.get(),
            own::LONG_WAYS.get(),
        ]
    };
    group(name)
        .iter()
        .map(|case| {
            pattern::forget_words();
            let before = now();
            check(std::slice::from_ref(case), command_string);
            let after = now();
            Counts {
                parsed: after[0] - before[0],
                read: after[1] - before[1],
                kept: after[2] - before[2],
                long: after[3] - before[3],
            }
        })
        .collect()
}

/// A kept pattern answered in each case, and the answer is that of zsh.
fn kept_and_right(name: &str) {
    for (case, counts) in run(name).iter().enumerate() {
        assert!(counts.kept > 0, "{name} {case}: {counts:?}");
    }
}

#[test]
fn a_kept_pattern_does_not_answer_for_another_option() {
    kept_and_right("option");
}

#[test]
fn a_kept_pattern_does_not_answer_for_another_emulation() {
    kept_and_right("emulation");
}

#[test]
fn a_kept_pattern_does_not_answer_for_another_locale() {
    kept_and_right("locale");
}

#[test]
fn a_kept_pattern_does_not_answer_for_another_value() {
    kept_and_right("value");
}

/// A word with a parameter, a word that is the text of its own value, a
/// class that the shell fills from IFS or WORDCHARS, and the words that
/// name a directory or a command in zsh: with a tilde, or with a `=` where
/// the word or one of its alternatives begins.
#[test]
fn a_word_that_depends_on_a_parameter_is_read_on_every_pass() {
    let counts = run("parameter");
    assert_eq!(counts.len(), 5);
    for counts in &counts {
        assert_eq!(counts.kept, 0, "{counts:?}");
    }
    // Five values of the parameter, three passes each, three words. The
    // other arm is a value without a sign of a pattern, which is compared.
    assert_eq!(counts[0].read, 45);
}

#[test]
fn a_kept_word_is_still_traced() {
    kept_and_right("trace");
}

#[test]
fn more_passes_read_no_more_words() {
    let counts = run("passes");
    let [ten, fifty] = counts.as_slice() else {
        panic!("{counts:?}");
    };
    // Five words a pass: the two patterns of one arm are one word. Each is
    // read twice, when it is seen and when it is kept, and parsed once.
    assert_eq!((ten.parsed, ten.read, ten.kept), (5, 10, 40));
    assert_eq!((fifty.parsed, fifty.read, fifty.kept), (5, 10, 240));
}

#[test]
fn what_is_kept_has_a_limit() {
    pattern::forget_words();
    let before = pattern::WORDS_KEPT.get();
    let limit = group("limit");
    // Twelve hundred words, three times each: every place is taken, and the
    // two words of one pass do not drive each other out.
    check(&limit[..1], command_string);
    let (words, bytes, longest) = pattern::kept_words();
    // The limit: 256 words of 128 bytes.
    assert!(words > 192 && words <= 256, "{words}");
    assert!(bytes <= 256 * 128, "{bytes}");
    assert!(longest <= 128, "{longest}");
    assert_eq!(pattern::WORDS_KEPT.get() - before, 1200);
    // A word of more than the limit is read each time.
    let counts = run("limit");
    assert_eq!((counts[1].read, counts[1].kept), (6, 2), "{counts:?}");
    let (words, _, longest) = pattern::kept_words();
    assert_eq!((words, longest), (1, 3));
}

#[test]
fn a_part_of_a_path_and_a_quoted_value_are_those_of_zsh() {
    run("parts");
}

/// On Windows a backslash parts a path too. zsh does not run there, so the
/// short way is held against the long one, which a nested expansion takes.
#[cfg(windows)]
#[test]
fn the_short_way_parts_a_windows_path_as_the_long_one() {
    let dir = tempfile::tempdir().unwrap();
    let script = r"x='C:\a\b.c'; print -r -- ${x:t} ${x:h} ${x:r} ${x:e}";
    let run = |script: &str| {
        let before = own::LONG_WAYS.get();
        let answer = command_string(script, dir.path());
        (answer, own::LONG_WAYS.get() - before)
    };
    let (short, short_ways) = run(script);
    let (long, long_ways) = run(&script.replace("${x:", "${${x}:"));
    assert_eq!(short, long);
    assert_eq!(short.0, 0);
    assert!(!short.1.contains('\\'), "{short:?}");
    assert!(short_ways < long_ways, "{short_ways} {long_ways}");
}

#[test]
fn more_passes_expand_no_parameter_the_long_way() {
    let counts = run("parts passes");
    let [ten, fifty, ksh_ten, ksh_fifty] = counts.as_slice() else {
        panic!("{counts:?}");
    };
    assert_eq!(ten.long, fifty.long, "{ten:?} {fifty:?}");
    // KSH_ARRAYS gives a name another meaning: five expansions a pass.
    assert_eq!(
        ksh_fifty.long - ksh_ten.long,
        200,
        "{ksh_ten:?} {ksh_fifty:?}"
    );
}
