//! Differential cases from the 5.9.999.3-test fork, in a UTF-8 locale.
//! The probe was bound to Q in vared. Its init widget positioned CURSOR
//! before dispatch. After zle -K and optional visual-mode, MARK=2 and
//! optional NUMERIC, it saved UNDO_CHANGE_NO, called the named widget,
//! printed status, CURSOR and BUFFER, then repeated after undo to that number.
use super::*;

const TEXT: &str = "界a\u{301} Bc";
const MAPS: [&str; 4] = ["emacs", "viins", "vicmd", "visual"];

fn probe(
    session: &mut crate::Interactive,
    w: &str,
    map: &str,
    text: &str,
    cursor: usize,
    n: Option<i32>,
) -> String {
    let mut e = Editor::new(text, "", 1, Memory::default(), false, false);
    let h = History::default();
    e.keys = vec![b'Q'];
    e.line.cursor = cursor;
    e.base = Some(e.line.clone());
    e.map = map.into();
    if map == "visual" {
        assert!(e.builtin("visual-mode", &[], &h, "", false));
    }
    e.line.mark = 2.min(e.line.text.len());
    e.widget = "probe".into();
    e.numeric = n;
    if matches!(
        w,
        "quoted-insert"
            | "vi-quoted-insert"
            | "vi-replace-chars"
            | "vi-set-buffer"
            | "vi-set-mark"
            | "vi-goto-mark"
            | "vi-goto-mark-line"
    ) || w.starts_with("vi-find-")
    {
        e.pushed_keys.push(b"a".to_vec());
    }
    if map != "visual"
        && matches!(
            w,
            "vi-change"
                | "vi-delete"
                | "vi-down-case"
                | "vi-indent"
                | "vi-oper-swap-case"
                | "vi-unindent"
                | "vi-up-case"
                | "vi-yank"
        )
    {
        e.pushed_keys.push(b"l".to_vec());
    }
    match w {
        "bracketed-paste" => e.pushed_keys.push(b"x\x1b[201~".to_vec()),
        "read-command" => e.pushed_keys.push(b"x\r".to_vec()),
        "universal-argument" => e.pushed_keys.push(b"a".to_vec()),
        "execute-named-cmd" => e.pushed_keys.push(b"\r".to_vec()),
        _ if w.contains("search-") => e.pushed_keys.push(b"\r".to_vec()),
        _ => {}
    }
    let target = e.undo.len().to_string();
    let sh = &mut session.shell;
    sh.vared_interrupted = Some(false);
    sh.editor = Some(crate::Shared::new(e));
    let status = sh
        .run_zle_command(&[w.as_bytes().to_vec()], &session.fds)
        .unwrap();
    let e = sh.editor.as_ref().unwrap();
    if w == "pound-insert" {
        assert!(e.result == Outcome::Accept);
    }
    let output = format!("{status}|{}|{}", e.cursor(), e.text());
    let undo = sh
        .run_zle_command(&[b"undo".to_vec(), target.into_bytes()], &session.fds)
        .unwrap();
    let e = sh.editor.as_ref().unwrap();
    assert_eq!(undo, 0, "{w} {map} {cursor} {n:?}");
    assert_eq!(
        e.text(),
        if w == "undo" { "" } else { text },
        "{w} {map} {cursor} {n:?}"
    );
    format!("{output}|{}", e.cursor())
}

fn session() -> crate::Interactive {
    crate::Interactive::with_io(
        std::env::current_dir().unwrap(),
        crate::Descriptors::new(),
        false,
    )
    .unwrap()
}

#[test]
fn widgets_at_both_ends() {
    // Each row gives status | cursor | buffer | cursor after undo.
    // "=" stands for the original text. Each triple uses no argument, 2, -2.
    #[rustfmt::skip]
    let cases = [
        ("beep", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("accept-and-hold", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("accept-and-infer-next-history", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("accept-line", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("accept-line-and-down-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("backward-char", ["0|0|=|0", "0|0|=|0", "0|2|=|2", "0|5|=|5", "0|4|=|4", "0|6|=|6"]),
        ("backward-delete-char", ["0|0|=|0", "0|0|=|0", "0|0|\u{301} Bc|0", "0|5|界a\u{301} B|6", "0|4|界a\u{301} |6", "1|6|=|6"]),
        ("backward-delete-word", ["0|0|=|0", "0|0|=|0", "0|0||0", "0|4|界a\u{301} |6", "0|0||6", "0|6|=|6"]),
        ("backward-kill-line", ["0|0|=|0", "0|0|=|0", "0|0||0", "0|0||6", "0|0||6", "0|6|=|6"]),
        ("backward-kill-word", ["0|0|=|0", "0|0|=|0", "0|0||0", "0|4|界a\u{301} |6", "0|0||6", "0|6|=|6"]),
        ("backward-word", ["0|0|=|0", "0|0|=|0", "0|6|=|6", "0|4|=|4", "0|0|=|0", "0|6|=|6"]),
        ("beginning-of-buffer-or-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("beginning-of-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("beginning-of-line", ["0|0|=|0", "0|0|=|0", "0|6|=|6", "0|0|=|0", "0|0|=|0", "0|6|=|6"]),
        ("capitalize-word", ["0|3|=|3", "0|6|=|6", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("copy-prev-word", ["0|0|=|0", "1|0|=|0", "1|0|=|0", "0|8|=Bc|6", "0|10|=界a\u{301} |6", "1|6|=|6"]),
        ("copy-prev-shell-word", ["0|3|界a\u{301}=|0", "1|0|=|0", "1|0|=|0", "0|8|=Bc|6", "0|9|=界a\u{301}|6", "1|6|=|6"]),
        ("copy-region-as-kill", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("deactivate-region", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("delete-char", ["0|0|a\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|界a\u{301} |6"]),
        ("delete-char-or-list", ["0|0|a\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("delete-word", ["0|0| Bc|0", "0|0||0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0||6"]),
        ("digit-argument", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("down-case-word", ["0|3|=|3", "0|6|界a\u{301} bc|0", "0|0|界a\u{301} bc|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("down-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("down-line", ["1|0|=|0", "2|0|=|0", "-2|0|=|0", "1|6|=|6", "2|6|=|6", "-2|0|=|0"]),
        ("down-line-or-history", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("emacs-backward-word", ["0|0|=|0", "0|0|=|0", "0|6|=|6", "0|4|=|4", "0|0|=|0", "0|6|=|6"]),
        ("emacs-forward-word", ["0|3|=|3", "0|6|=|6", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0|=|0"]),
        ("end-of-buffer-or-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("end-of-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("end-of-line", ["0|6|=|6", "0|6|=|6", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0|=|0"]),
        ("exchange-point-and-mark", ["0|2|=|2", "0|2|=|2", "0|2|=|2", "0|2|=|2", "0|2|=|2", "0|2|=|2"]),
        ("forward-char", ["0|1|=|1", "0|2|=|2", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|4|=|4"]),
        ("forward-word", ["0|4|=|4", "0|6|=|6", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0|=|0"]),
        ("get-line", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("gosmacs-transpose-chars", ["0|2|a界\u{301} Bc|0", "0|2|a界\u{301} Bc|0", "0|2|a界\u{301} Bc|0", "0|6|界a\u{301} cB|6", "0|6|界a\u{301} cB|6", "0|6|界a\u{301} cB|6"]),
        ("history-beginning-search-backward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("history-beginning-search-forward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("history-search-backward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("history-search-forward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("infer-next-history", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("insert-last-word", ["0|2|Bc=|0", "0|3|界a\u{301}=|0", "1|0|=|0", "0|8|=Bc|6", "0|9|=界a\u{301}|6", "1|6|=|6"]),
        ("kill-buffer", ["0|0||0", "0|0||0", "0|0||0", "0|0||6", "0|0||6", "0|0||6"]),
        ("kill-line", ["0|0||0", "0|0||0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0||6"]),
        ("kill-region", ["0|0|\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|2|界a|6", "0|2|界a|6", "0|2|界a|6"]),
        ("kill-whole-line", ["0|0||0", "0|0||0", "1|0|=|0", "0|0||6", "0|0||6", "1|6|=|6"]),
        ("kill-word", ["0|0| Bc|0", "0|0||0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0||6"]),
        ("neg-argument", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("overwrite-mode", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("pound-insert", ["0|7|#=|0", "0|7|#=|0", "0|7|#=|0", "0|7|#=|6", "0|7|#=|6", "0|7|#=|6"]),
        ("push-line", ["0|0||0", "0|0||0", "1|0|=|0", "0|0||6", "0|0||6", "1|6|=|6"]),
        ("put-replace-selection", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("quote-line", ["0|8|'='|0", "0|8|'='|0", "0|8|'='|0", "0|8|'='|6", "0|8|'='|6", "0|8|'='|6"]),
        ("quote-region", ["0|4|'界a'\u{301} Bc|0", "0|4|'界a'\u{301} Bc|0", "0|4|'界a'\u{301} Bc|0", "0|8|界a'\u{301} Bc'|6", "0|8|界a'\u{301} Bc'|6", "0|8|界a'\u{301} Bc'|6"]),
        ("redo", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("select-a-word", ["0|2|=|2", "0|4|=|4", "0|2|=|2", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("select-in-word", ["0|2|=|2", "0|3|=|3", "0|2|=|2", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("select-a-blank-word", ["0|4|=|4", "0|6|=|6", "0|4|=|4", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("select-in-blank-word", ["0|3|=|3", "0|4|=|4", "0|3|=|3", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("select-a-shell-word", ["0|3|=|3", "0|3|=|3", "1|0|=|0", "0|6|=|6", "0|6|=|6", "1|6|=|6"]),
        ("select-in-shell-word", ["0|3|=|3", "0|3|=|3", "1|0|=|0", "0|6|=|6", "0|6|=|6", "1|6|=|6"]),
        ("self-insert", ["0|1|Q=|0", "0|2|QQ=|0", "0|0|QQ=|0", "0|7|=Q|6", "0|8|=QQ|6", "0|6|=QQ|6"]),
        ("self-insert-unmeta", ["0|1|Q=|0", "0|2|QQ=|0", "0|0|QQ=|0", "0|7|=Q|6", "0|8|=QQ|6", "0|6|=QQ|6"]),
        ("set-mark-command", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("split-undo", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("transpose-chars", ["0|2|a界\u{301} Bc|0", "0|3|a\u{301}界 Bc|0", "0|0|=|0", "0|6|界a\u{301} cB|6", "0|6|=|6", "0|4|界a\u{301}c B|6"]),
        ("transpose-words", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "0|6|Bc 界a\u{301}|6", "1|6|=|6", "1|6|=|6"]),
        ("up-case-word", ["0|3|界A\u{301} Bc|0", "0|6|界A\u{301} BC|0", "0|0|界A\u{301} BC|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("up-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("up-line", ["1|0|=|0", "2|0|=|0", "-2|0|=|0", "1|0|=|0", "2|0|=|0", "-2|6|=|6"]),
        ("up-line-or-history", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-add-eol", ["0|6|=|6", "0|6|=|6", "0|6|=|6", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("vi-add-next", ["0|1|=|1", "0|1|=|1", "0|1|=|1", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("vi-backward-blank-word", ["0|0|=|0", "0|0|=|0", "0|6|=|6", "0|4|=|4", "0|0|=|0", "0|6|=|6"]),
        ("vi-backward-char", ["1|0|=|0", "1|0|=|0", "0|2|=|2", "0|5|=|5", "0|4|=|4", "1|6|=|6"]),
        ("vi-backward-delete-char", ["1|0|=|0", "1|0|=|0", "0|0|\u{301} Bc|0", "0|5|界a\u{301} B|6", "0|4|界a\u{301} |6", "1|6|=|6"]),
        ("vi-backward-kill-word", ["0|0|=|0", "0|0|=|0", "1|0|=|0", "0|4|界a\u{301} |6", "0|2|界a|6", "1|6|=|6"]),
        ("vi-backward-word", ["0|0|=|0", "0|0|=|0", "0|4|=|4", "0|4|=|4", "0|2|=|2", "0|6|=|6"]),
        ("vi-backward-word-end", ["0|0|=|0", "0|0|=|0", "0|2|=|2", "0|5|=|5", "0|2|=|2", "0|6|=|6"]),
        ("vi-backward-blank-word-end", ["0|0|=|0", "0|0|=|0", "0|6|=|6", "0|2|=|2", "0|0|=|0", "0|6|=|6"]),
        ("vi-beginning-of-line", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"]),
        ("vi-change-eol", ["0|0||0", "0|0||0", "0|0||0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("vi-change-whole-line", ["0|0||0", "0|0||0", "0|0||0", "0|0||6", "0|0||6", "0|0||6"]),
        ("vi-cmd-mode", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|5|=|5", "0|5|=|5", "0|5|=|5"]),
        ("vi-delete-char", ["0|0|a\u{301} Bc|0", "0|0|\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|界a\u{301} |6"]),
        ("vi-digit-or-beginning-of-line", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"]),
        ("vi-down-line-or-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"]),
        ("vi-end-of-line", ["0|6|=|6", "1|0|=|0", "1|0|=|0", "0|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-fetch-history", ["0|0|=|0", "1|0|=|0", "1|0|=|0", "0|0|=|0", "1|6|=|6", "1|6|=|6"]),
        ("vi-first-non-blank", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"]),
        ("vi-forward-blank-word", ["0|4|=|4", "0|6|=|6", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0|=|0"]),
        ("vi-forward-blank-word-end", ["0|2|=|2", "0|6|=|6", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|0|=|0"]),
        ("vi-forward-char", ["0|1|=|1", "0|2|=|2", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|=|4"]),
        ("vi-forward-word", ["0|2|=|2", "0|4|=|4", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|2|=|2"]),
        ("vi-forward-word-end", ["0|1|=|1", "0|2|=|2", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|2|=|2"]),
        ("vi-goto-column", ["0|0|=|0", "0|1|=|1", "0|4|=|4", "0|0|=|0", "0|1|=|1", "0|4|=|4"]),
        ("vi-insert", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("vi-insert-bol", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"]),
        ("vi-join", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-kill-eol", ["0|0||0", "0|0||0", "0|0||0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-kill-line", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0||6", "0|0||6", "0|0||6"]),
        ("vi-match-bracket", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-open-line-above", ["0|0|\n=|0", "0|0|\n=|0", "0|0|\n=|0", "0|0|\n=|6", "0|0|\n=|6", "0|0|\n=|6"]),
        ("vi-open-line-below", ["0|7|=\n|0", "0|7|=\n|0", "0|7|=\n|0", "0|7|=\n|6", "0|7|=\n|6", "0|7|=\n|6"]),
        ("vi-pound-insert", ["0|1|#=|0", "0|1|#=|0", "0|1|#=|0", "0|7|#=|6", "0|7|#=|6", "0|7|#=|6"]),
        ("vi-put-after", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-put-before", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-repeat-find", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-repeat-search", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-replace", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("vi-rev-repeat-find", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-rev-repeat-search", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-substitute", ["0|0|a\u{301} Bc|0", "0|0|\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-swap-case", ["0|1|=|1", "0|2|界A\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-up-line-or-history", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"]),
        ("vi-yank-whole-line", ["0|0|=|0", "1|0|=|0", "1|0|=|0", "0|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("visual-line-mode", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("visual-mode", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("yank", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("yank-pop", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("quoted-insert", ["0|1|a=|0", "0|2|aa=|0", "0|0|aa=|0", "0|7|=a|6", "0|8|=aa|6", "0|6|=aa|6"]),
        ("vi-find-next-char", ["0|1|=|1", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-find-next-char-skip", ["0|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-find-prev-char", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "0|1|=|1", "1|6|=|6", "1|6|=|6"]),
        ("vi-find-prev-char-skip", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "0|2|=|2", "1|6|=|6", "1|6|=|6"]),
        ("vi-goto-mark", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-goto-mark-line", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"]),
        ("vi-quoted-insert", ["0|1|a=|0", "0|2|aa=|0", "0|0|aa=|0", "0|7|=a|6", "0|8|=aa|6", "0|6|=aa|6"]),
        ("vi-replace-chars", ["0|0|aa\u{301} Bc|0", "0|1|aa\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-set-buffer", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("vi-set-mark", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("vi-change", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-delete", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-down-case", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-indent", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-oper-swap-case", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-unindent", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-up-case", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-yank", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("expand-history", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("magic-space", ["0|1| =|0", "0|2|  =|0", "0|0|  =|0", "0|7|= |6", "0|8|=  |6", "0|6|=  |6"]),
        ("universal-argument", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("accept-search", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("bracketed-paste", ["0|1|x=|0", "0|1|x=|0", "0|1|x=|0", "0|7|=x|6", "0|7|=x|6", "0|7|=x|6"]),
        ("execute-last-named-cmd", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("execute-named-cmd", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("history-incremental-search-backward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("history-incremental-search-forward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("history-incremental-pattern-search-backward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("history-incremental-pattern-search-forward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("undefined-key", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-history-search-backward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-history-search-forward", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("vi-repeat-change", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("what-cursor-position", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("clear-screen", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("redisplay", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("read-command", ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"]),
        ("complete-word", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("expand-or-complete", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("expand-or-complete-prefix", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("menu-complete", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("menu-expand-or-complete", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("reverse-menu-complete", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("list-choices", ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"]),
        ("undo", ["0|0||0"; 6]),
    ];
    let mut session = session();
    let mut failures = Vec::new();
    for (widget, defaults) in cases {
        for map in MAPS {
            #[rustfmt::skip]
            let expected = match (map, widget) {
                ("vicmd", "kill-region") => ["0|0| Bc|0", "0|0| Bc|0", "0|0| Bc|0", "0|2|界a|6", "0|2|界a|6", "0|2|界a|6"],
                ("vicmd", "quote-region") => ["0|5|'界a\u{301}' Bc|0", "0|5|'界a\u{301}' Bc|0", "0|5|'界a\u{301}' Bc|0", "0|9|界a'\u{301} Bc\0'|6", "0|9|界a'\u{301} Bc\0'|6", "0|9|界a'\u{301} Bc\0'|6"],
                ("vicmd", "select-a-word") => ["0|1|=|1", "0|3|=|3", "0|1|=|1", "0|6|=|6", "0|6|=|6", "0|6|=|6"],
                ("visual", "select-a-word") => ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"],
                ("vicmd", "select-in-word") => ["0|1|=|1", "0|2|=|2", "0|1|=|1", "0|6|=|6", "0|6|=|6", "0|6|=|6"],
                ("visual", "select-in-word") => ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"],
                ("vicmd", "select-a-blank-word") => ["0|3|=|3", "0|5|=|5", "0|3|=|3", "0|5|=|5", "0|5|=|5", "0|5|=|5"],
                ("visual", "select-a-blank-word") => ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"],
                ("vicmd", "select-in-blank-word") => ["0|2|=|2", "0|3|=|3", "0|2|=|2", "0|5|=|5", "0|5|=|5", "0|5|=|5"],
                ("visual", "select-in-blank-word") => ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|6|=|6", "0|6|=|6", "0|6|=|6"],
                ("vicmd", "select-a-shell-word") => ["0|2|=|2", "0|2|=|2", "1|0|=|0", "0|5|=|5", "0|5|=|5", "1|6|=|6"],
                ("vicmd", "select-in-shell-word") => ["0|2|=|2", "0|2|=|2", "1|0|=|0", "0|5|=|5", "0|5|=|5", "1|6|=|6"],
                ("visual", "vi-change-eol") => ["0|0||0", "0|0||0", "0|0||0", "0|0||6", "0|0||6", "0|0||6"],
                ("vicmd", "vi-cmd-mode") => ["1|0|=|0", "1|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"],
                ("visual", "vi-substitute") => ["0|0|\u{301} Bc|0", "0|0|\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "1|6|=|6"],
                ("visual", "vi-replace-chars") => ["0|2|aaa Bc|0", "0|2|aaa Bc|0", "1|0|=|0", "0|5|界aaaaa|6", "0|5|界aaaaa|6", "1|6|=|6"],
                ("vicmd", "vi-change") => ["0|0|a\u{301} Bc|0", "0|0|\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|界a\u{301} |6"],
                ("visual", "vi-change") => ["0|0|\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|2|界a|6", "0|2|界a|6", "0|2|界a|6"],
                ("vicmd", "vi-delete") => ["0|0|a\u{301} Bc|0", "0|0|\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|界a\u{301} |6"],
                ("visual", "vi-delete") => ["0|0|\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|0|\u{301} Bc|0", "0|2|界a|6", "0|2|界a|6", "0|2|界a|6"],
                ("vicmd", "vi-down-case") => ["0|0|=|0", "0|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|界a\u{301} bc|6"],
                ("visual", "vi-down-case") => ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|2|界a\u{301} bc|6", "0|2|界a\u{301} bc|6", "0|2|界a\u{301} bc|6"],
                ("visual", "vi-indent") => ["0|1|\t=|0", "0|1|\t=|0", "0|1|\t=|0", "0|1|\t=|6", "0|1|\t=|6", "0|1|\t=|6"],
                ("vicmd", "vi-oper-swap-case") => ["0|0|=|0", "0|0|界A\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|界a\u{301} bC|6"],
                ("visual", "vi-oper-swap-case") => ["0|0|界A\u{301} Bc|0", "0|0|界A\u{301} Bc|0", "0|0|界A\u{301} Bc|0", "0|2|界a\u{301} bC|6", "0|2|界a\u{301} bC|6", "0|2|界a\u{301} bC|6"],
                ("visual", "vi-unindent") => ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0", "0|0|=|0"],
                ("vicmd", "vi-up-case") => ["0|0|=|0", "0|0|界A\u{301} Bc|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|界a\u{301} BC|6"],
                ("visual", "vi-up-case") => ["0|0|界A\u{301} Bc|0", "0|0|界A\u{301} Bc|0", "0|0|界A\u{301} Bc|0", "0|2|界a\u{301} BC|6", "0|2|界a\u{301} BC|6", "0|2|界a\u{301} BC|6"],
                ("vicmd", "vi-yank") => ["0|0|=|0", "0|0|=|0", "1|0|=|0", "1|6|=|6", "1|6|=|6", "0|4|=|4"],
                ("visual", "vi-yank") => ["0|0|=|0", "0|0|=|0", "0|0|=|0", "0|2|=|2", "0|2|=|2", "0|2|=|2"],
                ("visual", "bracketed-paste") => ["0|1|x\u{301} Bc|0", "0|1|x\u{301} Bc|0", "0|1|x\u{301} Bc|0", "0|3|界ax|6", "0|3|界ax|6", "0|3|界ax|6"],
                _ => defaults,
            };
            for (i, want) in expected.into_iter().enumerate() {
                let p = if i < 3 { 0 } else { TEXT.chars().count() };
                let n = [None, Some(2), Some(-2)][i % 3];
                let got = probe(&mut session, widget, map, TEXT, p, n);
                if got != want.replace('=', TEXT) {
                    failures.push(format!(
                        "{widget} {map} {p} {n:?} got {got:?} expected {want:?}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn multiline_and_zero_counts() {
    let text = "ab cd\nef gh\nij";
    let mut session = session();
    #[rustfmt::skip]
    let cases = [
        ("backward-char", 2, 0, "0|2|=|2"),
        ("backward-char", 2, 2, "0|0|=|0"),
        ("backward-char", 2, -2, "0|4|=|4"),
        ("backward-char", 7, 2, "0|5|=|5"),
        ("backward-char", 7, -2, "0|9|=|9"),
        ("forward-char", 2, 0, "0|2|=|2"),
        ("forward-char", 2, 2, "0|4|=|4"),
        ("forward-char", 2, -2, "0|0|=|0"),
        ("forward-char", 7, 2, "0|9|=|9"),
        ("forward-char", 7, -2, "0|5|=|5"),
        ("vi-forward-char", 2, 0, "0|2|=|2"),
        ("vi-forward-char", 2, 2, "0|4|=|4"),
        ("vi-forward-char", 2, -2, "0|0|=|0"),
        ("vi-forward-char", 7, 2, "0|9|=|9"),
        ("vi-forward-char", 7, -2, "0|6|=|6"),
        ("vi-backward-char", 2, 0, "0|2|=|2"),
        ("vi-backward-char", 2, 2, "0|0|=|0"),
        ("vi-backward-char", 2, -2, "0|4|=|4"),
        ("vi-backward-char", 7, 2, "0|6|=|6"),
        ("vi-backward-char", 7, -2, "0|9|=|9"),
        ("vi-forward-word", 2, 0, "0|2|=|2"),
        ("vi-forward-word", 2, 2, "0|6|=|6"),
        ("vi-forward-word", 2, -2, "0|0|=|0"),
        ("vi-forward-word", 7, 2, "0|12|=|12"),
        ("vi-forward-word", 7, -2, "0|3|=|3"),
        ("vi-backward-word", 2, 0, "0|2|=|2"),
        ("vi-backward-word", 2, 2, "0|0|=|0"),
        ("vi-backward-word", 2, -2, "0|6|=|6"),
        ("vi-backward-word", 7, 2, "0|3|=|3"),
        ("vi-backward-word", 7, -2, "0|12|=|12"),
        ("vi-forward-word-end", 2, 0, "0|2|=|2"),
        ("vi-forward-word-end", 2, 2, "0|7|=|7"),
        ("vi-forward-word-end", 2, -2, "0|0|=|0"),
        ("vi-forward-word-end", 7, 2, "0|13|=|13"),
        ("vi-forward-word-end", 7, -2, "0|4|=|4"),
        ("vi-backward-word-end", 2, 0, "0|2|=|2"),
        ("vi-backward-word-end", 2, 2, "0|0|=|0"),
        ("vi-backward-word-end", 2, -2, "0|7|=|7"),
        ("vi-backward-word-end", 7, 2, "0|4|=|4"),
        ("vi-backward-word-end", 7, -2, "0|13|=|13"),
        ("vi-goto-column", 2, 0, "0|0|=|0"),
        ("vi-goto-column", 2, 2, "0|1|=|1"),
        ("vi-goto-column", 2, -2, "0|3|=|3"),
        ("vi-goto-column", 7, 2, "0|7|=|7"),
        ("vi-goto-column", 7, -2, "0|9|=|9"),
        ("vi-end-of-line", 2, 0, "1|2|=|2"),
        ("vi-end-of-line", 2, 2, "0|11|=|11"),
        ("vi-end-of-line", 2, -2, "1|2|=|2"),
        ("vi-end-of-line", 7, 2, "0|14|=|14"),
        ("vi-end-of-line", 7, -2, "1|7|=|7"),
        ("beginning-of-line", 2, 0, "0|2|=|2"),
        ("beginning-of-line", 2, 2, "0|0|=|0"),
        ("beginning-of-line", 2, -2, "0|11|=|11"),
        ("beginning-of-line", 7, 2, "0|0|=|0"),
        ("beginning-of-line", 7, -2, "0|14|=|14"),
        ("end-of-line", 2, 0, "0|2|=|2"),
        ("end-of-line", 2, 2, "0|11|=|11"),
        ("end-of-line", 2, -2, "0|0|=|0"),
        ("end-of-line", 7, 2, "0|14|=|14"),
        ("end-of-line", 7, -2, "0|0|=|0"),
        ("vi-beginning-of-line", 2, 0, "0|0|=|0"),
        ("vi-beginning-of-line", 2, 2, "0|0|=|0"),
        ("vi-beginning-of-line", 2, -2, "0|0|=|0"),
        ("vi-beginning-of-line", 7, 2, "0|6|=|6"),
        ("vi-beginning-of-line", 7, -2, "0|6|=|6"),
        ("kill-line", 2, 0, "0|2|=|2"),
        ("kill-line", 2, 2, "0|2|abef gh\nij|2"),
        ("kill-line", 2, -2, "0|0| cd\nef gh\nij|2"),
        ("kill-line", 7, 2, "0|7|ab cd\neij|7"),
        ("kill-line", 7, -2, "0|5|ab cdf gh\nij|7"),
        ("backward-kill-line", 2, 0, "0|2|=|2"),
        ("backward-kill-line", 2, 2, "0|0| cd\nef gh\nij|2"),
        ("backward-kill-line", 2, -2, "0|2|abef gh\nij|2"),
        ("backward-kill-line", 7, 2, "0|5|ab cdf gh\nij|7"),
        ("backward-kill-line", 7, -2, "0|7|ab cd\neij|7"),
        ("kill-whole-line", 2, 0, "0|2|=|2"),
        ("kill-whole-line", 2, 2, "0|0|ij|2"),
        ("kill-whole-line", 2, -2, "1|2|=|2"),
        ("kill-whole-line", 7, 2, "0|6|ab cd\n|7"),
        ("kill-whole-line", 7, -2, "1|7|=|7"),
        ("vi-kill-eol", 2, 0, "0|2|ab\nef gh\nij|2"),
        ("vi-kill-eol", 2, 2, "0|2|ab\nef gh\nij|2"),
        ("vi-kill-eol", 2, -2, "0|2|ab\nef gh\nij|2"),
        ("vi-kill-eol", 7, 2, "0|7|ab cd\ne\nij|7"),
        ("vi-kill-eol", 7, -2, "0|7|ab cd\ne\nij|7"),
        ("vi-kill-line", 2, 0, "0|0| cd\nef gh\nij|2"),
        ("vi-kill-line", 2, 2, "0|0| cd\nef gh\nij|2"),
        ("vi-kill-line", 2, -2, "0|0| cd\nef gh\nij|2"),
        ("vi-kill-line", 7, 2, "0|0|f gh\nij|7"),
        ("vi-kill-line", 7, -2, "0|0|f gh\nij|7"),
        ("vi-join", 2, 0, "1|2|=|2"),
        ("vi-join", 2, 2, "0|5|ab cd ef gh\nij|2"),
        ("vi-join", 2, -2, "1|2|=|2"),
        ("vi-join", 7, 2, "0|11|ab cd\nef gh ij|7"),
        ("vi-join", 7, -2, "1|7|=|7"),
        ("vi-change-whole-line", 2, 0, "0|0|\nef gh\nij|2"),
        ("vi-change-whole-line", 2, 2, "0|0|\nef gh\nij|2"),
        ("vi-change-whole-line", 2, -2, "0|0|\nef gh\nij|2"),
        ("vi-change-whole-line", 7, 2, "0|6|ab cd\n\nij|7"),
        ("vi-change-whole-line", 7, -2, "0|6|ab cd\n\nij|7"),
        ("vi-yank-whole-line", 2, 0, "1|2|=|2"),
        ("vi-yank-whole-line", 2, 2, "0|2|=|2"),
        ("vi-yank-whole-line", 2, -2, "1|2|=|2"),
        ("vi-yank-whole-line", 7, 2, "0|7|=|7"),
        ("vi-yank-whole-line", 7, -2, "1|7|=|7"),
        ("vi-swap-case", 2, 0, "1|2|=|2"),
        ("vi-swap-case", 2, 2, "0|4|ab Cd\nef gh\nij|2"),
        ("vi-swap-case", 2, -2, "1|2|=|2"),
        ("vi-swap-case", 7, 2, "0|9|ab cd\neF gh\nij|7"),
        ("vi-swap-case", 7, -2, "1|7|=|7"),
        ("up-case-word", 2, 0, "0|2|=|2"),
        ("up-case-word", 2, 2, "0|8|ab CD\nEF gh\nij|2"),
        ("up-case-word", 2, -2, "0|2|ab CD\nEF gh\nij|2"),
        ("up-case-word", 7, 2, "0|11|ab cd\neF GH\nij|7"),
        ("up-case-word", 7, -2, "0|7|ab cd\neF GH\nij|7"),
        ("capitalize-word", 2, 0, "0|2|=|2"),
        ("capitalize-word", 2, 2, "0|8|ab Cd\nEf gh\nij|2"),
        ("capitalize-word", 2, -2, "0|2|ab Cd\nEf gh\nij|2"),
        ("capitalize-word", 7, 2, "0|11|ab cd\neF Gh\nij|7"),
        ("capitalize-word", 7, -2, "0|7|ab cd\neF Gh\nij|7"),
        ("copy-prev-word", 2, 0, "1|2|=|2"),
        ("copy-prev-word", 2, 2, "1|2|=|2"),
        ("copy-prev-word", 2, -2, "1|2|=|2"),
        ("copy-prev-word", 7, 2, "0|10|ab cd\necd\nf gh\nij|7"),
        ("copy-prev-word", 7, -2, "1|7|=|7"),
        ("copy-prev-shell-word", 2, 0, "1|2|=|2"),
        ("copy-prev-shell-word", 2, 2, "1|2|=|2"),
        ("copy-prev-shell-word", 2, -2, "1|2|=|2"),
        ("copy-prev-shell-word", 7, 2, "0|9|ab cd\neabf gh\nij|7"),
        ("copy-prev-shell-word", 7, -2, "1|7|=|7"),
        ("transpose-words", 2, 0, "0|5|=|5"),
        ("transpose-words", 2, 2, "1|2|=|2"),
        ("transpose-words", 2, -2, "1|2|=|2"),
        ("transpose-words", 7, 2, "0|8|ef cd\nab gh\nij|7"),
        ("transpose-words", 7, -2, "0|7|ef cd\nab gh\nij|7"),
        ("transpose-chars", 2, 0, "0|2|=|2"),
        ("transpose-chars", 2, 2, "0|4|a cbd\nef gh\nij|2"),
        ("transpose-chars", 2, -2, "0|0|=|0"),
        ("transpose-chars", 7, 2, "0|9|ab cd\nf egh\nij|7"),
        ("transpose-chars", 7, -2, "0|6|=|6"),
        ("gosmacs-transpose-chars", 2, 0, "0|2|ba cd\nef gh\nij|2"),
        ("gosmacs-transpose-chars", 2, 2, "0|2|ba cd\nef gh\nij|2"),
        ("gosmacs-transpose-chars", 2, -2, "0|2|ba cd\nef gh\nij|2"),
        ("gosmacs-transpose-chars", 7, 2, "0|8|ab cd\nfe gh\nij|7"),
        ("gosmacs-transpose-chars", 7, -2, "0|8|ab cd\nfe gh\nij|7"),
        ("delete-char", 2, 0, "0|2|=|2"),
        ("delete-char", 2, 2, "0|2|abd\nef gh\nij|2"),
        ("delete-char", 2, -2, "0|0| cd\nef gh\nij|2"),
        ("delete-char", 7, 2, "0|7|ab cd\negh\nij|7"),
        ("delete-char", 7, -2, "0|5|ab cdf gh\nij|7"),
    ];
    for (w, p, n, want) in cases {
        assert_eq!(
            probe(&mut session, w, "emacs", text, p, Some(n)),
            want.replace('=', text),
            "{w} {p} {n}"
        );
    }
}

#[test]
fn interrupts_stop_the_calling_widget() {
    let mut session = session();
    let sh = &mut session.shell;
    for w in ["push-input", "push-line-or-edit", "send-break"] {
        for map in MAPS {
            for cursor in [0, TEXT.chars().count()] {
                for numeric in [None, Some(2), Some(-2)] {
                    let mut e = Editor::new(TEXT, "", 1, Memory::default(), false, false);
                    e.map = map.into();
                    e.line.cursor = cursor;
                    e.numeric = numeric;
                    e.widget = "probe".into();
                    sh.vared_interrupted = Some(false);
                    sh.editor = Some(crate::Shared::new(e));
                    let status = sh
                        .evaluate(
                            format!("zle {w}; CURSOR=3").as_bytes(),
                            "probe",
                            &session.fds,
                        )
                        .unwrap();
                    let e = sh.editor.as_ref().unwrap();
                    if w != "send-break" && numeric == Some(-2) {
                        assert_eq!(e.cursor(), 3);
                        assert_eq!(e.text(), TEXT);
                        assert!(sh.jump.is_none());
                    } else {
                        assert_eq!(status, 0);
                        assert!(sh.jump == Some(crate::Jump::EndInput));
                        assert!(sh.vared_interrupted == Some(true));
                        assert!(e.result == Outcome::Interrupt);
                    }
                    sh.jump = None;
                }
            }
        }
    }
}

#[test]
fn zle_preserves_signed_line_status() {
    let mut session = session();
    let sh = &mut session.shell;
    sh.editor = Some(crate::zle::test_editor());
    let result = sh
        .evaluate(b"NUMERIC=-2; zle up-line", "probe", &session.fds)
        .unwrap();
    assert_eq!(result, -2);
}

#[test]
fn partial_lines_and_word_boundaries() {
    let mut session = session();
    #[rustfmt::skip]
    let cases = [
        ("vi-join", "abc \n  def", 1, None, "0|3|abc def|1"),
        ("vi-join", "a\n b\n c", 0, Some(3), "0|3|a b c|0"),
        ("vi-change-whole-line", "  abc\n  def", 4, None, "0|2|  \n  def|4"),
        ("vi-substitute", "abc", 1, Some(0), "0|1|abc|1"),
        ("delete-char", "abc", 2, Some(2), "1|3|abc|3"),
        ("vi-backward-delete-char", "abc", 1, Some(2), "1|1|abc|1"),
        ("vi-kill-line", "a\nbc", 4, None, "0|0||4"),
        ("vi-goto-column", "界abc", 2, Some(-1), "0|3|界abc|3"),
        ("vi-swap-case", "abc", 0, Some(0), "1|0|abc|0"),
        ("up-line", "abc\ndefg", 8, Some(2), "1|0|abc\ndefg|0"),
        ("down-line", "abc\ndefg", 2, Some(2), "1|4|abc\ndefg|4"),
        ("backward-delete-char", "a", 0, Some(-2), "1|1|a|1"),
        ("copy-prev-shell-word", "a b  ", 3, Some(1), "0|4|a ba  |3"),
        ("copy-prev-shell-word", "abc defgh x", 6, None, "0|11|abc dedefghfgh x|6"),
        ("vi-backward-char", "", 0, None, "1|0||0"),
        ("transpose-words", "abc def", 0, Some(0), "1|0|abc def|0"),
        ("vi-pound-insert", "  abc", 0, None, "0|0|  #abc|0"),
        ("pound-insert", "abc\ndef", 1, None, "0|9|#abc\n#def|1"),
        ("pound-insert", "#abc\n#def", 0, None, "0|7|abc\ndef|0"),
        ("vi-change-eol", "ab cd\nef gh", 1, Some(2), "0|1|a\nef gh|1"),
    ];
    for (w, text, p, n, want) in cases {
        assert_eq!(probe(&mut session, w, "emacs", text, p, n), want, "{w}");
    }
}

// zsh 5.9.3, bindkey -e, Q bound to a function that calls the widget
// and saves "$?|$CURSOR|$BUFFER". Feed the following keys through the
// normal decoder, including any reads made *inside* the function.
mod listed {
    use super::*;
    use crate::zle::{Decoder, Display, Input, Redisplay, Terminal, perform};
    use std::{io, sync::Arc, time::Duration};

    struct Keys<'a> {
        bytes: std::slice::Iter<'a, u8>,
        out: Vec<u8>,
    }

    impl Terminal for Keys<'_> {
        fn widget_writer(&mut self) -> Option<&mut (dyn Terminal + Send)> {
            Some(self)
        }
        fn enter(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn restore(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<(usize, usize)> {
            Ok((80, 24))
        }
        fn read(&mut self, _: Option<Duration>) -> io::Result<Input> {
            Ok(self.bytes.next().copied().map_or(Input::Eof, Input::Byte))
        }
        fn write(&mut self, b: &[u8]) -> io::Result<()> {
            self.out.extend_from_slice(b);
            Ok(())
        }
    }

    fn drive(init: &str, line: &str, cursor: usize, bytes: &[u8]) -> (Editor, String, String) {
        drive_in(session(), init, line, cursor, bytes)
    }

    fn drive_in(
        mut s: crate::Interactive,
        init: &str,
        line: &str,
        cursor: usize,
        bytes: &[u8],
    ) -> (Editor, String, String) {
        s.shell.editor_dimensions((80, 24));
        for fd in 0..3 {
            s.fds
                .insert(fd, Some(Arc::new(crate::tests::tempfile().unwrap())));
        }
        let sh = &mut s.shell;
        let setup = format!("bindkey -e; bindkey '^G' send-break; {init}");
        assert_eq!(
            sh.evaluate(setup.as_bytes(), "test", &s.fds).unwrap(),
            0,
            "{init}"
        );
        let mut e = Editor::new(
            line,
            "",
            sh.history.number + 1,
            Memory::default(),
            false,
            false,
        );
        e.line.cursor = cursor;
        sh.editor = Some(crate::Shared::new(e));
        let mut t = Keys {
            bytes: bytes.iter(),
            out: vec![],
        };
        let mut decoder = Decoder::default();
        let mut display = Display::default();
        for _ in 0..200 {
            let options = sh.options;
            let palette = sh.region_palette();
            let e = sh.editor.as_mut().unwrap();
            Redisplay::take(e, options, None, palette)
                .paint(&mut t, &mut display, "", "")
                .unwrap();
            if e.result != Outcome::Editing {
                let saved = sh.get("saved").map(|v| v.scalar()).unwrap_or_default();
                return (
                    (*sh.editor.take().unwrap()).clone(),
                    String::from_utf8_lossy(&t.out).into_owned(),
                    String::from_utf8(saved).unwrap(),
                );
            }
            perform(sh, &s.fds, &mut t, &mut decoder, None, |t, f| {
                f.paint(t, &mut display, "", "")
            })
            .unwrap();
        }
        panic!("editor did not finish: {init}")
    }

    #[test]
    fn every_listed_name_reaches_dispatch() {
        let mut s = session();
        let sh = &mut s.shell;
        sh.editor = Some(crate::Shared::new(Editor::new(
            "",
            "",
            1,
            Memory::default(),
            false,
            false,
        )));
        sh.invoke_builtin("unknown-widget", &[], &s.fds).unwrap();
        assert!(
            sh.editor
                .as_ref()
                .unwrap()
                .message
                .starts_with("No such widget")
        );
        let names = sh.widget_names();
        assert_eq!(names.len(), 386);
        let mut missing = Vec::new();
        for name in names {
            let mut e = Editor::new("(word) next", "", 1, Memory::default(), false, false);
            e.keys = b"Q".to_vec();
            e.line.cursor = 0;
            e.pushed_keys.push(b"a\r".to_vec());
            sh.editor = Some(crate::Shared::new(e));
            // Being at a boundary or lacking history can legitimately fail.
            // Only reaching the unknown-widget path indicates a missing handler.
            let _ = sh.invoke(&name, &[], &s.fds).unwrap();
            if sh
                .editor
                .as_ref()
                .unwrap()
                .message
                .starts_with("No such widget")
            {
                missing.push(name);
            }
        }
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn nested_accept_and_break() {
        for (keys, expected) in [(&b"Qfoo\r"[..], "0|6|abcfoo"), (b"Qfoo\x07", "1|6|abcfoo")] {
            let (_, _, saved) = drive(
                r#"probe() { zle recursive-edit; saved="$?|$CURSOR|$BUFFER"; }; zle -N probe; bindkey Q probe"#,
                "abc",
                3,
                keys,
            );
            assert_eq!(saved, expected);
        }
    }

    fn call(body: &str, line: &str, cursor: usize, keys: &[u8]) -> (Editor, String, String) {
        drive(
            &format!(
                r#"probe() {{ {body}; saved="$?|$CURSOR|$BUFFER"; }}; zle -N probe; bindkey Q probe"#
            ),
            line,
            cursor,
            keys,
        )
    }

    #[test]
    fn process_command_and_restore_input() {
        for (text, at, cmd) in [
            ("", 0, ""),
            ("x=22", 1, ""),
            ("echo abc", 0, "echo"),
            ("echo abc", 3, "echo"),
            ("echo abc", 8, "echo"),
            ("echo a; ls", 3, "echo"),
            ("echo a; ls", 9, "ls"),
            ("x=1 ls a", 8, "ls"),
            ("echp", 2, "echp"),
            ("echo a | ", 9, "echo"),
            ("echo a | ls", 6, "echo"),
            ("echo a | ls", 7, "ls"),
            ("echo a | ls", 8, "ls"),
            ("  echo hi", 1, "echo"),
            ("ls&&echo hi", 1, "ls"),
            ("noglob ls", 1, "noglob"),
            ("'echo' x", 1, r"\'echo\'"),
            (r"foo\ bar arg", 1, r"foo\\\ bar"),
        ] {
            for widget in ["run-help", "which-command"] {
                let (e, _, saved) = call(
                    &format!("NUMERIC=-2; REGION_ACTIVE=1; CUTBUFFER=prev; zle {widget}"),
                    text,
                    at,
                    b"Q",
                );
                if cmd.is_empty() {
                    assert_eq!(saved, format!("1|{at}|{text}"));
                    assert!(e.memory.stack.is_empty());
                } else {
                    let expanded = format!("{widget} {cmd}");
                    assert_eq!(
                        saved,
                        format!("0|{}|{expanded}", expanded.len()),
                        "{text} {at}"
                    );
                    assert_eq!(e.memory.stack, [(text.as_bytes().to_vec(), at)]);
                    assert!(e.result == Outcome::Accept);
                    assert!(e.visual.is_none());
                    assert_eq!(e.memory.ring[0].0.iter().collect::<String>(), "prev");
                }
            }
        }
    }

    #[test]
    fn spelling_expansion_and_undo() {
        for (widget, line, at, expected) in [
            ("spell-word", "", 0, "1|0|"),
            ("spell-word", "ecoh", 2, "0|4|echo"),
            ("spell-word", "echp abc", 2, "0|4|echo abc"),
            ("spell-word", "pritn", 5, "0|5|print"),
            ("spell-word", "echo abc", 0, "1|4|echo abc"),
            ("spell-word", "zzzzzzzz", 8, "1|8|zzzzzzzz"),
            ("expand-cmd-path", "", 0, "1|0|"),
            ("expand-cmd-path", "zzzzzzzz", 4, "1|4|zzzzzzzz"),
            ("expand-word", "$foo", 2, "0|5|hello"),
            ("expand-word", "echo $foo", 9, "0|10|echo hello"),
            ("expand-word", "echo {a,b}", 10, "0|9|echo a b "),
            ("expand-word", "abc", 2, "1|2|abc"),
            ("list-expand", "$foo", 2, "0|2|$foo"),
            ("list-expand", "abc", 2, "1|2|abc"),
        ] {
            let (_, out, saved) = call(&format!("foo=hello; zle {widget}"), line, at, b"Q");
            assert_eq!(saved, expected, "{widget} {line}");
            if widget == "list-expand" && line == "$foo" {
                assert!(out.contains("hello"), "{out:?}");
            }
        }
        let (e, _, saved) = call("zle spell-word", "ecoh", 2, b"Q\x1f");
        assert_eq!(saved, "0|4|echo");
        assert_eq!((e.text(), e.cursor()), ("ecoh".into(), 2));
    }

    #[test]
    fn spelling_uses_aliases_parameters_and_path_components() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tools")).unwrap();
        std::fs::write(dir.path().join("tools/hello"), []).unwrap();
        std::fs::write(dir.path().join("world"), []).unwrap();
        for (text, expected) in [
            ("cat tools/hellp", "0|15|cat tools/hello"),
            ("cat toolz/hello", "0|15|cat tools/hello"),
            ("cat tools/hello", "1|15|cat tools/hello"),
            ("cat wolrd", "0|9|cat world"),
            ("wolrd", "0|5|world"),
            ("foobaz", "0|6|foobas"),
            ("echo $ZETA_PORBE", "0|16|echo $ZETA_PROBE"),
            ("echo $ZETA_PROBE", "1|16|echo $ZETA_PROBE"),
        ] {
            let s = crate::Interactive::with_io(
                dir.path().to_owned(),
                crate::Descriptors::new(),
                false,
            )
            .unwrap();
            let setup = r#"alias foobas=echo; ZETA_PROBE=test; probe() { zle spell-word; saved="$?|$CURSOR|$BUFFER"; }; zle -N probe; bindkey Q probe"#;
            let (_, _, saved) = drive_in(s, setup, text, text.len(), b"Q");
            assert_eq!(saved, expected, "{text}");
        }
    }

    #[test]
    fn descriptions_and_caps_lock() {
        for (w, keys, shown) in [
            ("describe-key-briefly", &b"Qa"[..], r#""a" is self-insert"#),
            (
                "describe-key-briefly",
                b"Q\x01",
                r#""^A" is beginning-of-line"#,
            ),
            (
                "describe-key-briefly",
                b"Q\x1bx",
                r#""^[x" is execute-named-cmd"#,
            ),
            (
                "where-is",
                b"Qaccept-line\r",
                r#"accept-line is on "^J" "^M""#,
            ),
            (
                "where-is",
                b"Qargument-base\r",
                "argument-base is not bound to any key",
            ),
            (
                "where-is",
                b"Qself-insert\r",
                r##"self-insert is on " " "!" "\"" "#" et al"##,
            ),
            ("where-is", b"Q\x07", "Where is: _"),
            (
                "vi-caps-lock-panic",
                b"QABCz",
                "press a lowercase key to continue",
            ),
            (
                "vi-caps-lock-panic",
                b"Q123a",
                "press a lowercase key to continue",
            ),
        ] {
            let (e, out, saved) = call(&format!("zle {w}"), "abc", 3, keys);
            assert_eq!(
                saved,
                if keys == b"Q\x07" {
                    "1|3|abc"
                } else {
                    "0|3|abc"
                },
                "{w}"
            );
            assert_eq!(e.text(), "abc");
            assert!(out.contains(shown), "{w}: {out:?}");
        }
    }

    #[test]
    fn list_lifetime_and_refresh() {
        for (body, expected, shown) in [
            ("zle -R hello", "0|3|abc", "hello"),
            ("zle -R hello one two", "0|3|abc", "one  two"),
            ("zle -R '' one two", "0|3|abc", "one  two"),
            ("zle end-of-list", "1|3|abc", "abc"),
            ("zle -R hello; zle end-of-list", "1|3|abc", "hello"),
            ("zle -R hello one two; zle end-of-list", "0|3|abc", "hello"),
            (
                "zle -R '' one two; zle end-of-list; zle end-of-list",
                "1|3|abc",
                "one  two",
            ),
            (
                "zle -R '' one two; zle -Rc; zle end-of-list",
                "1|3|abc",
                "one  two",
            ),
        ] {
            let (_, out, saved) = call(body, "abc", 3, b"Q");
            assert_eq!(saved, expected, "{body}");
            assert!(out.contains(shown), "{body}: {out:?}");
        }
        let (_, out, saved) = call(
            "setopt promptsubst; p=changed; PS1='$p>'; RPROMPT=right; zle reset-prompt; zle -R",
            "abc",
            3,
            b"Q",
        );
        assert_eq!(saved, "0|3|abc");
        assert!(
            out.contains("changed>abc") && out.contains("right"),
            "{out:?}"
        );
        let (_, out, _) = call(
            // Keep PS1 short so RPROMPT fits on the first row under an inherited
            // multi-line prompt from the environment.
            "PS1=; RPROMPT=first; zle reset-prompt; zle -R; RPROMPT=; zle reset-prompt",
            "abc",
            3,
            b"Q",
        );
        assert!(
            out.split_once("first").unwrap().1.contains("\x1b[J"),
            "{out:?}"
        );
    }

    #[test]
    fn local_and_imported_history() {
        for (cmd, expected) in [
            ("zle set-local-history", "one"),
            ("zle set-local-history -n 0", "two"),
            ("zle set-local-history -n 3", "one"),
            ("zle set-local-history -n -1", "one"),
            ("zle set-local-history; zle set-local-history", "two"),
        ] {
            let mut s = session();
            let d = tempfile::tempdir().unwrap();
            let h = &mut s.shell.history;
            h.settings.file = Some(d.path().join("history"));
            h.settings.share = true;
            h.settings.save = 10;
            let mut peer = h.clone();
            h.accept(b"one", 1).unwrap();
            peer.accept(b"two", 2).unwrap();
            h.accept(b"three", 3).unwrap();
            assert!(h.entries()[1].foreign);
            let setup = format!(
                r#"probe() {{ {cmd}; zle up-history -n 2; saved="$?|$CURSOR|$BUFFER"; }}; zle -N probe; bindkey Q probe"#
            );
            let (_, _, saved) = drive_in(s, &setup, "", 0, b"Q");
            assert_eq!(saved, format!("0|3|{expected}"), "{cmd}");
        }
    }

    #[test]
    fn expand_external_command_at_different_positions() {
        // The executable is only looked up. Normalize the host-specific path
        // prefix in the 5.9.3 output and leave the original argument untouched.
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("tool.exe");
        std::fs::write(&path, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        for cursor in [0, 1, 6, 7, 8, 12] {
            let s =
                crate::Interactive::with_io(d.path().to_owned(), crate::Descriptors::new(), false)
                    .unwrap();
            let setup = r#"hash tool.exe=tool.exe; probe() { zle expand-cmd-path; saved="$?|$CURSOR|$BUFFER"; }; zle -N probe; bindkey Q probe"#;
            let (_, _, saved) = drive_in(s, setup, "tool.exe arg", cursor, b"Q");
            let expanded = format!("{} arg", path.display());
            let at = if cursor < 7 {
                cursor
            } else {
                expanded.chars().count()
            };
            assert_eq!(saved, format!("0|{at}|{expanded}"), "{cursor}");
        }
    }

    #[test]
    fn prefix_bases_and_modifiers() {
        for (cmd, code) in [
            ("argument-base", 1),
            ("argument-base 1", 1),
            ("argument-base 2", 0),
            ("argument-base 36", 0),
            ("argument-base 37", 1),
            ("argument-base -n 8", 0),
            ("argument-base -n -2", 1),
            ("argument-base 0x10", 0),
        ] {
            let (_, _, saved) = call(&format!("zle {cmd}"), "abc", 3, b"Q");
            assert_eq!(saved, format!("{code}|3|abc"), "{cmd}");
        }
        for (keys, n) in [
            (&b"\x1b2Q\x1b1\x1b0x"[..], 2),
            (b"\x1b8Q\x1b1\x1b0x", 8),
            (b"\x1b1\x1b6QAx", 10),
            (b"\x1b1\x1b6QUfx", 15),
            (b"\x1b2QU101x", 5),
        ] {
            let (e, _, _) = drive(
                "bindkey Q argument-base; bindkey A digit-argument; bindkey U universal-argument",
                "",
                0,
                keys,
            );
            assert_eq!(e.text(), "x".repeat(n), "{keys:?}");
        }
    }

    #[test]
    fn called_widgets_preserve_modifiers_and_kill_ring() {
        for (body, expected) in [
            ("zle argument-base", "0|1|1|old"),
            ("zle argument-base 37", "1|8|1|old"),
            ("zle set-local-history -n 0", "0|8|1|old"),
            ("zle reset-prompt", "0|8|1|old"),
            ("zle auto-suffix-remove", "0|8|1|old"),
            ("zle auto-suffix-retain", "0|8|1|old"),
            ("zle spell-word", "0|8|0|old"),
            ("zle end-of-list", "1|8|1|old"),
            ("zle accept-and-menu-complete", "1|8|1|old"),
            ("zle run-help", "0|8|0|old"),
            ("zle which-command", "0|8|0|old"),
        ] {
            let setup = format!(
                r#"probe() {{ NUMERIC=8; REGION_ACTIVE=1; CUTBUFFER=old; {body}; saved="$?|$NUMERIC|$REGION_ACTIVE|$CUTBUFFER"; }}; zle -N probe; bindkey Q probe"#
            );
            let (_, _, saved) = drive(&setup, "ecoh", 4, b"Q");
            assert_eq!(saved, expected, "{body}");
        }
    }

    #[test]
    fn key_dispatch_keeps_menu_and_suffix_for_wrappers() {
        for (name, expected) in [
            ("auto-suffix-remove", "echo aa"),
            ("auto-suffix-retain", "echo aa "),
        ] {
            let setup = format!(
                "compctl -k '(aa)' echo; bindkey T complete-word; wrap() {{ zle {name}; }}; zle -N wrap; bindkey Q wrap"
            );
            let (e, _, _) = drive(&setup, "echo a", 6, b"TQ");
            assert_eq!(e.text(), expected);
            assert!(e.auto_suffix.is_none());
        }
        let setup = "compctl -k '(aa ab ac)' echo; bindkey T menu-complete; bindkey Q accept-and-menu-complete";
        let (e, _, _) = drive(setup, "echo a", 6, b"TQQQ");
        assert_eq!(e.text(), "echo aa ab ac aa");
        let (e, _, _) = drive(setup, "echo a", 6, b"TQ");
        assert_eq!(e.text(), "echo aa ab");
        let (e, _, _) = drive(setup, "echo a", 6, b"TQ\x1f");
        assert_eq!(e.text(), "echo aa");
        let (e, _, _) = drive(
            "wrap() { NUMERIC=8; zle argument-base; }; zle -N wrap; bindkey Q wrap",
            "",
            0,
            b"Q\x1b1\x1b0x",
        );
        assert_eq!(e.text(), "xxxxxxxx");
    }

    #[test]
    fn recursive_edit_handles_macros_and_resumes_the_function() {
        for (keys, expected) in [(&b"Qabc\rZ"[..], "0|abc"), (b"Qabc\x07Z", "1|abc")] {
            let (e, _, saved) = drive(
                r#"wrap() { zle recursive-edit; saved="$?|$BUFFER"; LBUFFER+=x; }; zle -N wrap; bindkey Q wrap"#,
                "",
                0,
                keys,
            );
            assert_eq!(saved, expected);
            assert_eq!(e.text(), "abcxZ");
        }
        let (e, _, saved) = call(r#"zle -U $'abc\r'; zle recursive-edit"#, "", 0, b"Qz");
        assert_eq!(saved, "0|3|abc");
        assert_eq!(e.text(), "abcz");
    }

    #[test]
    fn completion_suffix_and_menu() {
        for (cmd, expected) in [
            ("zle auto-suffix-remove", "0|6|echo a"),
            ("zle auto-suffix-retain", "0|6|echo a"),
            (
                "compctl -k '(aa)' echo; zle complete-word; zle auto-suffix-remove",
                "0|7|echo aa",
            ),
            (
                "compctl -k '(aa)' echo; zle complete-word; zle auto-suffix-retain",
                "0|8|echo aa ",
            ),
            ("zle accept-and-menu-complete", "1|6|echo a"),
            (
                "zle menu-complete; zle accept-and-menu-complete",
                "0|10|echo aa ab",
            ),
            (
                "zle menu-complete; zle accept-and-menu-complete -n 2",
                "0|10|echo aa ac",
            ),
            (
                "zle menu-complete; zle accept-and-menu-complete -n -1",
                "0|10|echo aa ac",
            ),
            (
                "zle menu-complete; zle accept-and-menu-complete -n 0",
                "0|10|echo aa aa",
            ),
        ] {
            let (_, _, saved) = call(
                &format!("compctl -k '(aa ab ac)' echo; {cmd}"),
                "echo a",
                6,
                b"Q",
            );
            assert_eq!(saved, expected, "{cmd}");
        }
    }

    #[test]
    fn replace_builtin_and_call_protected_name() {
        for (name, keys) in [
            ("argument-base", &b"Q"[..]),
            ("run-help", b"Q"),
            ("which-command", b"Q"),
            ("reset-prompt", b"Q"),
            ("describe-key-briefly", b"Qa"),
            ("where-is", b"Qaccept-line\r"),
            ("vi-caps-lock-panic", b"QAz"),
            ("recursive-edit", b"Qx\r"),
            ("spell-word", b"Q"),
            ("expand-cmd-path", b"Q"),
            ("end-of-list", b"Q"),
            ("set-local-history", b"Q"),
            ("auto-suffix-remove", b"Q"),
            ("auto-suffix-retain", b"Q"),
            ("accept-and-menu-complete", b"Q"),
        ] {
            let setup = format!(
                r#"wrap() {{ zle .{name}; saved="$WIDGET|$?|$BUFFER"; }}; zle -N {name} wrap; bindkey Q {name}"#
            );
            let (_, _, saved) = drive(&setup, "ecoh", 4, keys);
            let expected = match name {
                "run-help" | "which-command" => format!("0|.{name} ecoh"),
                "spell-word" => "0|echo".into(),
                "recursive-edit" => "0|ecohx".into(),
                "argument-base"
                | "expand-cmd-path"
                | "end-of-list"
                | "accept-and-menu-complete" => "1|ecoh".into(),
                _ => "0|ecoh".into(),
            };
            assert_eq!(saved, format!("{name}|{expected}"));
        }
    }
}
