// Modelled on Src/Zle/zle_move.c and zle_word.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::*;

impl Editor {
    pub(super) fn motion(&mut self, w: &str, words: &str, count: usize, operator: bool) -> bool {
        let l = &mut self.line;
        let mut p = l.cursor;
        let len = l.text.len();
        let class = |c: char| {
            if matches!(c, ' ' | '\t') {
                0
            } else if c == '\n' {
                3
            } else if w.contains("blank-word") || c.is_alphanumeric() || c == '_' {
                1
            } else {
                2
            }
        };
        let word = |c: char| super::words::is_word(c, words);
        let negative = self.numeric.is_some_and(|n| n < 0);
        if w == "vi-end-of-line" {
            if negative || count == 0 {
                return false;
            }
            for _ in 1..count {
                p = l.eol(p) + 1;
                if p > len {
                    return false;
                }
            }
            l.cursor = l.eol(p);
            return true;
        }
        if w == "vi-goto-column" {
            l.cursor = if negative {
                l.eol(p).saturating_sub(count).max(l.bol(p))
            } else {
                (l.bol(p) + count.saturating_sub(1)).min(l.eol(p))
            };
            return true;
        }
        for _ in 0..count {
            match w {
                "backward-char" => p = l.backward(p, 1, self.combining),
                "forward-char" => p = l.forward(p, 1, self.combining),
                "vi-backward-char" => {
                    if p == l.bol(p) {
                        // Keep the empty-line key silent. A nested widget
                        // still needs the failure status for a blocked motion.
                        return len == 0 && !operator && self.dispatch == Dispatch::Key;
                    }
                    p = l.backward(p, count, self.combining).max(l.bol(p));
                    break;
                }
                "vi-forward-char" => {
                    let limit = l.backward(
                        l.eol(p),
                        usize::from(self.map == "vicmd" && !operator),
                        self.combining,
                    );
                    if p >= limit {
                        return false;
                    }
                    p = l.forward(p, count, self.combining).min(limit);
                    break;
                }
                "beginning-of-line" => {
                    if p > 0 && p == l.bol(p) {
                        p -= 1;
                    }
                    p = l.bol(p);
                }
                "vi-beginning-of-line" | "vi-digit-or-beginning-of-line" => p = l.bol(p),
                "vi-first-non-blank" => p = l.first_nonblank(p),
                "end-of-line" => {
                    if p < len && p == l.eol(p) {
                        p += 1;
                    }
                    p = l.eol(p);
                }
                "forward-word" => {
                    while p < len && word(l.text[p]) {
                        p += 1;
                    }
                    while p < len && !word(l.text[p]) {
                        p += 1;
                    }
                }
                "emacs-forward-word" => {
                    while p < len && !word(l.text[p]) {
                        p += 1;
                    }
                    while p < len && word(l.text[p]) {
                        p += 1;
                    }
                }
                "backward-word" | "emacs-backward-word" => {
                    while p > 0 && !word(l.text[p - 1]) {
                        p -= 1;
                    }
                    while p > 0 && word(l.text[p - 1]) {
                        p -= 1;
                    }
                }
                "vi-forward-word" | "vi-forward-blank-word" => {
                    if p < len {
                        let k = class(l.text[p]);
                        while p < len
                            && class(l.text[p]) == k
                            && (!w.contains("blank-word") || !l.text[p].is_whitespace())
                        {
                            p += 1;
                        }
                        let mut newlines = usize::from(l.text.get(p) == Some(&'\n'));
                        while p < len && newlines < 2 && l.text[p].is_whitespace() {
                            p += 1;
                            newlines += usize::from(l.text.get(p) == Some(&'\n'));
                        }
                    }
                }
                "vi-backward-word" | "vi-backward-blank-word" => {
                    let mut newlines = 0;
                    while p > 0 && l.text[p - 1].is_whitespace() {
                        newlines += usize::from(l.text[p - 1] == '\n');
                        if newlines == 2 {
                            break;
                        }
                        p -= 1;
                    }
                    if p > 0 && !l.text[p - 1].is_whitespace() {
                        let k = class(l.text[p - 1]);
                        while p > 0 && class(l.text[p - 1]) == k {
                            p -= 1;
                        }
                    }
                }
                "vi-forward-word-end" | "vi-forward-blank-word-end" => {
                    p = (p + 1).min(len);
                    while p < len && l.text[p].is_whitespace() {
                        p += 1;
                    }
                    if p < len {
                        let k = class(l.text[p]);
                        while p + 1 < len && class(l.text[p + 1]) == k {
                            p += 1;
                        }
                        if w == "vi-forward-blank-word-end" && p + 1 == len {
                            p = len;
                        }
                    }
                }
                "vi-backward-blank-word-end" => {
                    while p > 0 && !l.text[p - 1].is_whitespace() {
                        p -= 1;
                    }
                    while p > 0 && l.text[p - 1].is_whitespace() {
                        p -= 1;
                    }
                    p = p.saturating_sub(1);
                }
                "vi-backward-word-end" => {
                    let k = l.text.get(p).copied().map(class);
                    while p > 0
                        && Some(class(l.text[p - 1])) == k
                        && !matches!(l.text[p - 1], ' ' | '\t')
                    {
                        p -= 1;
                    }
                    while p > 0 && matches!(l.text[p - 1], ' ' | '\t') {
                        p -= 1;
                    }
                    p = p.saturating_sub(1);
                }
                "vi-match-bracket" => {
                    let Some(at) = (p..l.eol(p)).find(|i| "()[]{}".contains(l.text[*i])) else {
                        return false;
                    };
                    let c = l.text[at];
                    let n = "()[]{}".find(c).unwrap();
                    let mate = b"()[]{}"[n ^ 1] as char;
                    let mut depth = 1;
                    let mut i = at;
                    loop {
                        if n.is_multiple_of(2) {
                            i += 1;
                            if i >= len {
                                return false;
                            }
                        } else if i > 0 {
                            i -= 1;
                        } else {
                            return false;
                        }
                        if l.text[i] == c {
                            depth += 1;
                        } else if l.text[i] == mate {
                            depth -= 1;
                            if depth == 0 {
                                p = i;
                                break;
                            }
                        }
                    }
                }
                _ => return false,
            }
        }
        l.cursor = p;
        true
    }
}
