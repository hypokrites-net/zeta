// SPDX-License-Identifier: BSD-3-Clause
//! Keys and widgets at the second prompt. The expected answers are those of
//! zsh 5.9.3 in a terminal.
use super::*;

/// Edit with these keys after `setup`. The last command prints the history.
fn typed(setup: &str, keys: &str) -> (Interactive, String) {
    let mut s = session();
    s.shell.history.settings.size = 50;
    eval(&mut s, "PS1='1> ' PS2='%_> ' HISTSIZE=50");
    eval(&mut s, setup);
    let mut t = Scripted::default();
    t.keys(keys.as_bytes());
    s.edit(&mut t).unwrap();
    (s, without_attributes(&t.output))
}

#[test]
fn the_end_of_file_key_ends_no_unfinished_line() {
    // The key lists what could follow, and ^C answers its question.
    let (s, _) = typed("", "if true\r\x04\x03then print alive; fi\r\x04");
    assert_eq!(output(&s, 1), "alive\n");
    assert_eq!(output(&s, 2), "");
    // Its widget does the same with another key.
    let keys = "if true\r\x14\x03then print alive; fi\r\x04";
    let (s, _) = typed("bindkey '^T' delete-char-or-list", keys);
    assert_eq!(output(&s, 1), "alive\n");
}

#[test]
fn a_construct_goes_back_into_the_editor_as_a_whole() {
    let keys = "if true\rthen print a\x14; fi\rprint $?; fc -l 1\r\x04";
    let (s, _) = typed("bindkey '^T' push-line-or-edit", keys);
    assert_eq!(
        output(&s, 1),
        "a\n0\n    1  if true\\nthen print a; fi\n",
        "the lines that were put aside are not in the history"
    );
    let keys = "if true\rthen print a\x14print x\r; fi\rfc -l 1\r\x04";
    let (s, _) = typed("bindkey '^T' push-input", keys);
    assert_eq!(
        output(&s, 1),
        "x\na\n    1  print x\n    2  if true\\nthen print a; fi\n"
    );
}

#[test]
fn nothing_is_open_after_a_construct_went_back() {
    let rc = "PS1='[%_]1> '; precmd() { print -r -- \"<${(%):-%_}>\" }
              bindkey '^T' push-line-or-edit";
    let (s, screen) = typed(rc, "if true\rthen print a\x14; fi\r\x04");
    assert_eq!(output(&s, 1), "<>\n<>\na\n<>\n");
    assert!(!screen.contains("[if]"), "{screen:?}");
}

#[test]
fn a_line_put_aside_comes_back_at_the_next_prompt() {
    let keys = "if true\rthen print a\x14print b\r; fi\rfc -l 1\r\x04";
    let (s, _) = typed("bindkey '^T' push-line", keys);
    assert_eq!(
        output(&s, 1),
        "b\na\n    1  if true\\nprint b\\nthen print a; fi\n"
    );
    let keys = "print -z 'print one'; print -z 'if true'\r\r\x15then print x; fi\r\x15\x04";
    assert_eq!(output(&typed("", keys).0, 1), "x\n");
}

#[test]
fn rows_of_a_backslash_alone_are_not_in_the_history() {
    let (s, _) = typed("", "\\\r\rprint x\\\r\rfc -l 1\r\x04");
    assert_eq!(output(&s, 1), "x\n    1  print x\\\\n\n");
}

#[test]
fn an_interrupted_construct_is_in_the_history() {
    let (s, _) = typed("", "if true\rthen\rprint a\x03print $?\rfc -l 1\r\x04");
    assert_eq!(
        output(&s, 1),
        "130\n    1  if true\\nthen\n    2  print $?\n"
    );
}

#[test]
fn text_from_the_stack_asks_for_the_rest() {
    let keys = "print -z $'print a\\nif true'\r\rthen print b; fi\rfc -l 1\r\x04";
    let (s, screen) = typed("", keys);
    assert_eq!(
        output(&s, 1),
        "a\nb\n    1  print -z $'print a\\nif true'\n    2  print a\\nif true\\nthen print b; fi\n"
    );
    assert!(screen.contains("if> "), "{screen:?}");
}

#[test]
fn widgets_and_prompts_know_what_is_open() {
    let (s, _) = typed(
        "zle-line-init() { print -r -- \"[${(%):-%_}]\" }; zle -N zle-line-init",
        "if a; then\r(\rb \"\r\x03\x04",
    );
    assert_eq!(
        output(&s, 1),
        "[]\n[then]\n[then subsh]\n[then subsh dquote]\n[]\n"
    );
    // The constructs of the widget come on top.
    let (_, screen) = typed(
        "w() { while true; do PS2='%_] '; zle reset-prompt; break; done }
         zle -N w; bindkey '^T' w",
        "{\r\x14\x03\x04",
    );
    assert!(screen.contains("cursh while] "), "{screen:?}");
    let (_, screen) = typed(
        "setopt promptsubst; PS2='$(print -P \"%_\")> '",
        "{\rif a\r\x03\x04",
    );
    assert!(screen.contains("cursh cmdsubst> "), "{screen:?}");
    assert!(screen.contains("cursh if cmdsubst> "), "{screen:?}");
}
