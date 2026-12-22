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
