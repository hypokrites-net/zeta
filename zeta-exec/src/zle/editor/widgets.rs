// Modelled on Src/Zle/zle_misc.c and zle_vi.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::*;
use crate::history::Direction;

impl Editor {
    pub(super) fn region(&self) -> Range<usize> {
        let l = &self.line;
        let end = l.cursor.max(l.mark) + usize::from(self.map == "vicmd");
        l.cursor.min(l.mark)..end.min(l.text.len())
    }

    /// Run a builtin widget without the user's hooks.
    pub(in crate::zle) fn builtin(
        &mut self,
        w: &str,
        args: &[Vec<u8>],
        history: &History,
        words: &str,
        extended_glob: bool,
    ) -> bool {
        let mut cx = Context {
            history,
            words,
            extended_glob,
            hook: &mut |_, _, _| {},
        };
        self.run_builtin(w, args, &mut cx)
    }

    pub(in crate::zle) fn run_builtin(
        &mut self,
        w: &str,
        args: &[Vec<u8>],
        cx: &mut Context<'_>,
    ) -> bool {
        let (h, words) = (cx.history, cx.words);
        let n = self.count();
        let p = self.line.cursor;
        let len = self.line.text.len();
        let bol = self.line.bol(p);
        let eol = self.line.eol(p);
        if w == "digit-argument"
            || w == "vi-digit-or-beginning-of-line"
                && self.numeric.is_some()
                && self.keys.last().is_some_and(u8::is_ascii_digit)
        {
            let key = self.keys.last().copied().unwrap_or(b'0');
            let Some(digit) = char::from(key).to_digit(self.radix) else {
                return false;
            };
            let digit = digit as i32;
            self.prefix = true;
            let old = if std::mem::take(&mut self.first_digit) {
                0
            } else {
                self.numeric.unwrap_or(0)
            };
            self.numeric = Some(if self.last == "neg-argument" {
                -digit
            } else {
                old.saturating_mul(self.radix as i32)
                    .saturating_add(if old < 0 { -digit } else { digit })
            });
            return true;
        }
        let negative = self.numeric.is_some_and(|n| n < 0);
        let w = if negative {
            match w {
                "forward-char" => "backward-char",
                "backward-char" => "forward-char",
                "vi-forward-char" => "vi-backward-char",
                "vi-backward-char" => "vi-forward-char",
                "forward-word" => "backward-word",
                "backward-word" => "forward-word",
                "emacs-forward-word" => "emacs-backward-word",
                "emacs-backward-word" => "emacs-forward-word",
                "kill-word" => "backward-kill-word",
                "backward-kill-word" => "kill-word",
                "delete-char" => "backward-delete-char",
                "backward-delete-char" => "delete-char",
                "up-line-or-history" => "down-line-or-history",
                "down-line-or-history" => "up-line-or-history",
                "up-history" => "down-history",
                "down-history" => "up-history",
                "vi-forward-word" => "vi-backward-word",
                "vi-backward-word" => "vi-forward-word",
                "vi-forward-blank-word" => "vi-backward-blank-word",
                "vi-backward-blank-word" => "vi-forward-blank-word",
                "vi-forward-word-end" => "vi-backward-word-end",
                "vi-backward-word-end" => "vi-forward-word-end",
                "vi-forward-blank-word-end" => "vi-backward-blank-word-end",
                "vi-backward-blank-word-end" => "vi-forward-blank-word-end",
                "delete-word" => "backward-delete-word",
                "backward-delete-word" => "delete-word",
                "kill-line" => "backward-kill-line",
                "backward-kill-line" => "kill-line",
                "beginning-of-line" => "end-of-line",
                "end-of-line" => "beginning-of-line",
                "up-line" => "down-line",
                "down-line" => "up-line",
                "vi-up-line-or-history" => "vi-down-line-or-history",
                "vi-down-line-or-history" => "vi-up-line-or-history",
                "vi-delete-char" => "vi-backward-delete-char",
                "vi-backward-delete-char" => "vi-delete-char",
                other => other,
            }
        } else {
            w
        };
        if !w.contains("line-or-history")
            && !matches!(
                w,
                "up-line" | "down-line" | "vi-yank" | "vi-delete" | "vi-change"
            )
        {
            self.goal_col = None;
        }
        if let Some((op, m)) = self.operator.take() {
            // The widget that gives the range has run when the operator goes on.
            self.last = if w == op {
                std::mem::take(&mut self.operator_last)
            } else {
                w.into()
            };
            self.ran = Some(op.clone());
            let count = n.saturating_mul(m).min(1_000_000);
            if let Some(change) = &mut self.recording
                && (self.numeric.is_some() || m != 1)
            {
                change.count = Some(count as i32);
            }
            if matches!(w, "visual-mode" | "visual-line-mode") {
                self.force_line = Some(w == "visual-line-mode");
                self.operator = Some((op, m));
                self.ran = None;
                return true;
            }
            if w.starts_with("vi-find-") {
                self.pending = Some(w.into());
                self.find_operator = Some(op);
                self.numeric = Some(count as i32);
                self.ran = None;
                return true;
            }
            let line_motion = w == op
                || matches!(
                    w,
                    "down-line-or-history"
                        | "up-line-or-history"
                        | "down-line"
                        | "up-line"
                        | "vi-up-line-or-history"
                        | "vi-down-line-or-history"
                );
            let whole = self.force_line.take().unwrap_or(line_motion);
            if !whole && matches!(op.as_str(), "vi-indent" | "vi-unindent") {
                return false;
            }
            if w.starts_with("select-") {
                let Some(range) = self.word_object(w, count) else {
                    return false;
                };
                self.operate(&op, range, whole, cx.hook);
                self.clamp_vi();
                return true;
            }
            if line_motion && w != op {
                for _ in 0..count {
                    if !self.vertical(w.contains("down")) {
                        break;
                    }
                }
                self.clamp_vi();
            } else if w == op {
                for _ in 1..count {
                    if !self.vertical(true) {
                        break;
                    }
                }
            } else if !self.motion(w, words, count, true) {
                return false;
            }
            let mut end = self.line.cursor;
            if w.starts_with("vi-") && w.ends_with("line-or-history") {
                end = self.line.first_nonblank(end);
            }
            if op == "vi-change"
                && matches!(w, "vi-forward-word" | "vi-forward-blank-word")
                && p < len
                && !self.line.text[p].is_whitespace()
            {
                while end > p + 1 && self.line.text[end - 1].is_whitespace() {
                    end -= 1;
                }
            }
            let inclusive = w.contains("word-end") || w == "vi-match-bracket";
            let mut range = p.min(end)..(p.max(end) + usize::from(inclusive)).min(len);
            if !whole && !range.is_empty() && self.line.text[range.end - 1] == '\n' {
                range.end -= 1;
            }
            if whole && op == "vi-yank" {
                self.line.cursor = range.start;
            }
            self.operate(&op, range, whole, cx.hook);
            return true;
        }
        if n == 0
            && matches!(
                w,
                "backward-char"
                    | "forward-char"
                    | "vi-backward-char"
                    | "vi-forward-char"
                    | "beginning-of-line"
                    | "end-of-line"
                    | "forward-word"
                    | "backward-word"
                    | "emacs-forward-word"
                    | "emacs-backward-word"
                    | "vi-forward-word"
                    | "vi-backward-word"
                    | "vi-forward-blank-word"
                    | "vi-backward-blank-word"
                    | "vi-forward-word-end"
                    | "vi-backward-word-end"
                    | "vi-forward-blank-word-end"
                    | "vi-backward-blank-word-end"
            )
        {
            return true;
        }
        if (n > 0
            || matches!(
                w,
                "vi-goto-column" | "vi-beginning-of-line" | "vi-first-non-blank"
            ))
            && self.motion(w, words, n.max(1), false)
        {
            return true;
        }
        match w {
            "self-insert" | "self-insert-unmeta" => {
                let k = if w.ends_with("unmeta") {
                    self.keys
                        .last_chunk::<1>()
                        .map(|v| v.as_slice())
                        .unwrap_or_default()
                } else {
                    &self.keys
                };
                let s = String::from_utf8_lossy(k).replace('\r', "\n");
                for _ in 0..n {
                    self.insert(&s);
                }
                if negative {
                    self.line.cursor = p;
                }
            }
            "accept-line" | "accept-line-and-down-history" | "accept-and-hold" => {
                if w == "accept-and-hold" {
                    self.memory
                        .stack
                        .push((self.line.text.iter().collect::<String>().into_bytes(), p));
                }
                if w == "accept-line-and-down-history" {
                    self.memory.next = h
                        .search(Some(self.line.event), b"", Direction::Forward)
                        .map(|e| e.number);
                }
                self.result = Outcome::Accept;
            }
            "send-break" => {
                self.result = Outcome::Interrupt;
                self.bell_requested = self.recursion > 0;
            }
            "beep" => self.bell_requested = true,
            "vi-repeat-change" => {
                let Some(keys) = self.repeat_change() else {
                    return false;
                };
                self.pushed_keys.push(keys);
            }
            "push-line" | "push-line-or-edit" | "push-input" => {
                if negative {
                    return false;
                }
                let continuation = w != "push-line"
                    && (self.dispatch == Dispatch::Vared || !self.prebuffer.is_empty());
                let prefix = if w == "push-line" {
                    ""
                } else {
                    &self.prebuffer
                };
                let at = p + prefix.chars().count();
                let mut text = prefix.as_bytes().to_vec();
                text.extend_from_slice(self.text().as_bytes());
                self.memory.stack.push((text, at));
                let blanks = n.saturating_sub(1) + usize::from(continuation && w == "push-input");
                self.memory
                    .stack
                    .extend((0..blanks).map(|_| (Vec::new(), 0)));
                self.line.splice(0..len, &[]);
                if continuation {
                    self.result = Outcome::Interrupt;
                }
            }
            "get-line" => {
                let Some((s, _)) = self.memory.stack.pop() else {
                    return false;
                };
                self.insert(&String::from_utf8_lossy(&s));
            }
            "quote-line" | "quote-region" => {
                let span = if w == "quote-line" {
                    0..len
                } else {
                    self.region()
                };
                let mut text: String = self.line.text[span.clone()].iter().collect();
                // An inclusive command-mode selection can include the terminator.
                if w == "quote-region" && self.map == "vicmd" && p.max(self.line.mark) == len {
                    text.push('\0');
                }
                let quoted: Vec<_> = format!("'{}'", text.replace('\'', "'\\''"))
                    .chars()
                    .collect();
                let start = span.start;
                self.line.splice(span, &quoted);
                self.line.cursor = start + quoted.len();
            }
            "copy-prev-word" | "copy-prev-shell-word" | "transpose-words" => {
                return self.edit_words(w, words);
            }
            "insert-last-word" => {
                let entry = h.search(Some(self.line.event), b"", Direction::Backward);
                let current;
                let command = if let Some(entry) = entry {
                    &entry.command
                } else {
                    current = self.text().into_bytes();
                    &current
                };
                let ranges =
                    zeta_parse::history_tokens(&zeta_parse::decode_source(command), false).words;
                let index = match self.numeric.unwrap_or(1) {
                    i if i > 0 => ranges.len().checked_sub(n),
                    i if i < 0 => Some(n),
                    _ => Some(0),
                };
                let Some(r) = index.and_then(|i| ranges.get(i)) else {
                    return false;
                };
                self.insert(&String::from_utf8_lossy(&command[r.clone()]));
            }
            "vi-pound-insert" => {
                let at = self.line.first_nonblank(p);
                if self.line.text.get(at) == Some(&'#') {
                    self.line.splice(at..at + 1, &[]);
                } else {
                    self.line.splice(at..at, &['#']);
                }
            }
            "pound-insert" => {
                let remove = self.line.text.get(self.line.first_nonblank(0)) == Some(&'#');
                let mut out = Vec::with_capacity(len + 1);
                for (i, line) in self.line.text.split(|c| *c == '\n').enumerate() {
                    if i > 0 {
                        out.push('\n');
                    }
                    let indent = line.iter().take_while(|c| matches!(c, ' ' | '\t')).count();
                    let (indent, rest) = line.split_at(indent);
                    out.extend_from_slice(indent);
                    if !remove {
                        out.push('#');
                    }
                    out.extend_from_slice(if remove {
                        rest.strip_prefix(&['#']).unwrap_or(rest)
                    } else {
                        rest
                    });
                }
                self.line.splice(0..len, &out);
                self.line.cursor = out.len();
                self.result = Outcome::Accept;
            }
            "clear-screen" => {
                self.clear_screen = true;
                self.redraw = true;
            }
            "redisplay" => self.redraw = true,
            "set-mark-command" => {
                if !negative {
                    self.line.mark = p;
                }
                self.visual = (!negative).then_some(false);
            }
            "what-cursor-position" => {
                let ch = self.line.text.get(p).map_or_else(
                    || "EOF".to_owned(),
                    |&c| {
                        let name = match c {
                            ' ' => "SPC".into(),
                            '\t' => "TAB".into(),
                            '\n' => "LFD".into(),
                            _ => c.to_string(),
                        };
                        let code = u32::from(c);
                        format!("Char: {name} (0{code:o}, {code}, 0x{code:x})")
                    },
                );
                let percent = p.saturating_mul(100).checked_div(len).unwrap_or(0);
                self.message = format!(
                    "{ch}  point {} of {}({percent}%)  column {}",
                    p + 1,
                    len + 1,
                    p - bol
                );
            }
            "exchange-point-and-mark" => {
                if self.numeric != Some(0) {
                    std::mem::swap(&mut self.line.cursor, &mut self.line.mark);
                }
                if !negative {
                    self.visual = Some(false);
                }
            }
            "overwrite-mode" => self.overwrite = !self.overwrite,
            // undo N rolls back to change number N (zle_utils.c undo with
            // an argument); reaching it, even with nothing left, succeeds.
            "undo" if !args.is_empty() => {
                let Some(target) = std::str::from_utf8(&args[0])
                    .ok()
                    .and_then(|v| v.trim().parse::<usize>().ok())
                else {
                    return false;
                };
                if let Some(base) = self.base.take() {
                    self.remember(base);
                    self.base = Some(self.line.clone());
                }
                while self.undo.len() > target {
                    let change = self.undo.last().unwrap();
                    if change.event != self.line.event || !change.apply(&mut self.line, false) {
                        return false;
                    }
                    let change = self.undo.pop().unwrap();
                    self.redo.push(change);
                }
                if let Some(base) = &mut self.base {
                    *base = self.line.clone();
                }
            }
            "undo" | "redo" => {
                let redo = w == "redo";
                let stack = if redo { &mut self.redo } else { &mut self.undo };
                let Some(change) = stack.last() else {
                    return false;
                };
                if change.event != self.line.event {
                    let (event, cursor) = (change.event, change.cursor(!redo));
                    let found = self.visit(h, event, cx.hook);
                    self.line.cursor = cursor.min(self.line.text.len());
                    return found;
                }
                if !change.apply(&mut self.line, redo) {
                    return false;
                }
                let change = stack.pop().unwrap();
                if redo {
                    self.undo.push(change);
                } else {
                    self.redo.push(change);
                }
                if self.base.is_some() {
                    self.base = Some(self.line.clone());
                }
            }
            "split-undo" => {
                if let Some(old) = self.vi_group.replace(self.line.clone()) {
                    self.undo.truncate(self.vi_undo_start);
                    self.remember(old);
                    self.vi_undo_start = self.undo.len();
                }
            }
            "kill-region" | "copy-region-as-kill" => {
                self.cut(self.region(), true, false, w.starts_with("copy"))
            }
            "kill-line" | "backward-kill-line" => {
                let mut end = p;
                for _ in 0..n {
                    if w == "kill-line" {
                        if end == len {
                            break;
                        }
                        end = if self.line.text[end] == '\n' {
                            end + 1
                        } else {
                            self.line.eol(end)
                        };
                    } else {
                        if end == 0 {
                            break;
                        }
                        end = if self.line.text[end - 1] == '\n' {
                            end - 1
                        } else {
                            self.line.bol(end)
                        };
                    }
                }
                self.cut(p.min(end)..p.max(end), true, false, false);
            }
            "vi-kill-eol" | "vi-change-eol" => {
                if w == "vi-kill-eol" && p == eol {
                    return false;
                }
                if self.visual.is_some() && (w == "vi-change-eol" || self.map == "vicmd") {
                    self.operate(
                        if w == "vi-change-eol" {
                            "vi-change"
                        } else {
                            "vi-delete"
                        },
                        p.min(self.line.mark)..p.max(self.line.mark),
                        true,
                        cx.hook,
                    );
                    return true;
                }
                if w == "vi-change-eol" {
                    self.begin_change();
                }
                self.cut(p..eol, true, false, false);
                if w == "vi-change-eol" {
                    self.begin_insert(cx.hook);
                }
            }
            "kill-buffer" => self.cut(0..len, true, false, false),
            "kill-whole-line" => {
                if negative {
                    return false;
                }
                let mut range = p..p;
                for _ in 0..n {
                    if range.end < len {
                        range.start = range.start.min(bol);
                        range.end = (self.line.eol(range.end) + 1).min(len);
                    } else if range.start > 0 {
                        range.start = self.line.bol(range.start - 1);
                    } else {
                        break;
                    }
                }
                self.cut(range, true, true, false);
            }
            "vi-kill-line" => {
                if self.insert_start > p {
                    return false;
                }
                self.cut(self.insert_start..p, true, false, false);
            }
            "backward-delete-char" | "vi-backward-delete-char" => {
                if w == "vi-backward-delete-char"
                    && (p == bol
                        || (self.map != "vicmd" && n > p.saturating_sub(self.insert_start)))
                {
                    return false;
                }
                let start = self.line.backward(p, n, self.combining);
                self.cut(
                    if w.starts_with("vi-") {
                        start.max(bol)
                    } else {
                        start
                    }..p,
                    w == "vi-backward-delete-char" && self.map == "vicmd",
                    false,
                    false,
                );
            }
            "delete-char" | "vi-delete-char" | "delete-char-or-list" | "vi-substitute" => {
                if len == 0 && w == "delete-char-or-list" {
                    if !self.ignore_eof {
                        self.result = Outcome::Eof;
                    }
                } else {
                    if w.starts_with("vi-") {
                        if p == eol || (w == "vi-substitute" && negative) {
                            return false;
                        }
                        if w == "vi-substitute" && self.visual.is_some() {
                            let whole = self.visual == Some(true);
                            self.operate("vi-change", self.region(), whole, cx.hook);
                            return true;
                        }
                        if w == "vi-substitute" {
                            self.begin_change();
                        }
                        self.cut(
                            p..self.line.forward(p, n, self.combining).min(eol),
                            true,
                            false,
                            false,
                        );
                    } else if p == len && w == "delete-char-or-list" {
                        return false;
                    } else if negative && w == "delete-char-or-list" {
                        self.cut(
                            self.line.backward(p, n, self.combining)..p,
                            false,
                            false,
                            false,
                        );
                    } else if n > len - p {
                        self.line.cursor = len;
                        return false;
                    } else {
                        self.cut(
                            p..self.line.forward(p, n, self.combining),
                            false,
                            false,
                            false,
                        );
                    }
                    if w == "vi-substitute" {
                        self.begin_insert(cx.hook);
                    }
                }
            }
            "backward-kill-word"
            | "vi-backward-kill-word"
            | "backward-delete-word"
            | "kill-word"
            | "delete-word" => {
                if negative && w == "vi-backward-kill-word" {
                    return false;
                }
                self.motion(
                    if w.starts_with("vi-") {
                        "vi-backward-word"
                    } else if w.contains("backward") {
                        "backward-word"
                    } else {
                        "emacs-forward-word"
                    },
                    words,
                    n,
                    true,
                );
                let end = self.line.cursor;
                self.line.cursor = p;
                self.cut(p.min(end)..p.max(end), w.contains("kill"), false, false);
            }
            "transpose-chars" | "gosmacs-transpose-chars" => {
                let gosmacs = w == "gosmacs-transpose-chars";
                for _ in 0..if gosmacs { 1 } else { n } {
                    let cursor = self.line.cursor;
                    let back = negative && !gosmacs;
                    let next = if back {
                        cursor.saturating_sub(1).max(bol)
                    } else if gosmacs {
                        cursor.max(bol + 2).min(eol)
                    } else {
                        (cursor + 1).max(bol + 2).min(eol)
                    };
                    self.line.cursor = next;
                    if eol - bol < 2 {
                        return false;
                    }
                    let mid = if back { next.max(bol + 1) } else { next - 1 };
                    self.line.text.swap(mid - 1, mid);
                }
            }
            "up-case-word" | "down-case-word" | "capitalize-word" => {
                self.motion("emacs-forward-word", words, n, true);
                let end = self.line.cursor;
                let mut first = true;
                let s = self.line.text[p..end]
                    .iter()
                    .map(|c| {
                        let upper = w == "up-case-word" || w == "capitalize-word" && first;
                        first = !super::words::is_word(*c, words);
                        if upper {
                            c.to_uppercase().collect::<String>()
                        } else {
                            c.to_lowercase().collect()
                        }
                    })
                    .collect::<String>();
                self.line.splice(p..end, &s.chars().collect::<Vec<_>>());
                if negative {
                    self.line.cursor = p;
                }
            }
            "yank" | "vi-put-after" | "vi-put-before" | "put-replace-selection" => {
                for _ in 0..n {
                    if !self.paste(w.ends_with("after"), w.starts_with("vi-")) {
                        return false;
                    }
                }
            }
            "yank-pop" => {
                if !matches!(
                    self.last.as_str(),
                    "yank" | "yank-pop" | "vi-put-before" | "vi-put-after"
                ) {
                    return false;
                }
                let Some(last) = self.last_yank.clone() else {
                    return false;
                };
                if self.memory.ring.len() < 2 || last.span.end > self.line.text.len() {
                    return false;
                }
                let index = (last.index + 1) % self.memory.ring.len();
                let (text, whole) = self.memory.ring[index].clone();
                self.line.splice(last.span, &[]);
                self.line.cursor = last.cursor.min(self.line.text.len());
                self.paste_item(text, whole, last.after, last.vi, index);
            }
            "up-line"
            | "down-line"
            | "up-line-or-history"
            | "down-line-or-history"
            | "vi-up-line-or-history"
            | "vi-down-line-or-history"
            | "up-history"
            | "down-history" => {
                let down = w.contains("down");
                let vi = w.starts_with("vi-");
                let goal = self.goal_col;
                for step in 0..n {
                    if w.contains("line") && self.vertical(down) {
                        continue;
                    }
                    if !w.ends_with("history") {
                        let remaining = (n - step) as i32;
                        self.remaining_lines = if negative { -remaining } else { remaining };
                        if !down {
                            self.line.cursor = 0;
                        } else if step > 0 {
                            self.line.cursor = self.line.bol(self.line.cursor);
                        }
                        return false;
                    }
                    // vared without -h has no history to go to.
                    if w.contains("line")
                        && self.dispatch == Dispatch::Vared
                        && h.entries().is_empty()
                    {
                        self.line.cursor = p.min(self.line.text.len());
                        if !vi {
                            return false;
                        }
                        break;
                    }
                    if w.contains("line") {
                        self.line.cursor = p.min(self.line.text.len());
                    }
                    if self.step(h, down, n - step, cx.hook) == Some(false) && !vi {
                        return false;
                    }
                    break;
                }
                if vi {
                    self.goal_col = goal;
                    self.line.cursor = self.line.first_nonblank(self.line.cursor);
                }
            }
            // Past the first or the last line these go on in the history.
            "beginning-of-line-hist" | "end-of-line-hist" => {
                let end = w.starts_with("end");
                for step in 0..n {
                    let at = self.line.cursor;
                    let limit = if end { self.line.text.len() } else { 0 };
                    if at == limit {
                        let moved = self.step(h, end, n - step, cx.hook);
                        if !end {
                            self.line.cursor = 0;
                        }
                        return moved != Some(false);
                    } else if end {
                        let from = at + usize::from(at == self.line.eol(at));
                        self.line.cursor = self.line.eol(from);
                    } else {
                        let from = at - usize::from(at == self.line.bol(at));
                        self.line.cursor = self.line.bol(from);
                    }
                }
            }
            "up-line-or-search" | "down-line-or-search" => {
                let down = w.starts_with("down");
                for _ in 0..n {
                    if self.vertical(down) {
                        continue;
                    }
                    self.line.cursor = p.min(self.line.text.len());
                    let search = if down {
                        "history-search-forward"
                    } else {
                        "history-search-backward"
                    };
                    return self.run_builtin(search, args, cx);
                }
            }
            // Take back every undone change, or else undo one.
            "vi-undo-change" if self.redo.is_empty() => {
                return self.run_builtin("undo", args, cx);
            }
            "vi-undo-change" => {
                while !self.redo.is_empty() {
                    if !self.run_builtin("redo", &[], cx) {
                        return false;
                    }
                }
            }
            "beginning-of-buffer-or-history" if bol > 0 => self.line.cursor = 0,
            "infer-next-history" | "accept-and-infer-next-history" => {
                let start = if w.starts_with("accept") {
                    self.current
                } else {
                    self.line.event
                };
                let events = h.entries();
                let before = events.partition_point(|e| e.number < start);
                let text: String = self.line.text.iter().collect();
                let Some(next) = events[..before]
                    .windows(2)
                    .rev()
                    .find(|pair| pair[0].command == text.as_bytes())
                    .map(|pair| pair[1].number)
                else {
                    return false;
                };
                if w.starts_with("accept") {
                    self.memory.next = Some(next);
                    self.result = Outcome::Accept;
                } else {
                    return self.visit(h, next, cx.hook);
                }
            }
            "end-of-buffer-or-history" if eol < len => self.line.cursor = len,
            "beginning-of-history" | "beginning-of-buffer-or-history" => {
                if let Some(e) = h
                    .entries()
                    .iter()
                    .find(|e| !self.memory.local_history || !e.foreign)
                {
                    self.visit(h, e.number, cx.hook);
                }
            }
            "vi-fetch-history" if negative => return false,
            "vi-fetch-history" if self.numeric.is_none() && self.line.event == self.current => {
                self.line.cursor = self.line.bol(len);
            }
            "vi-fetch-history"
                if (self.dispatch == Dispatch::Vared || self.vared_prompts.is_some())
                    && h.entries().is_empty() =>
            {
                return false;
            }
            // A script has no history, not even the line itself.
            "end-of-history" | "end-of-buffer-or-history"
                if self.dispatch == Dispatch::Vared && h.entries().is_empty() => {}
            // No event of the number is no error.
            "end-of-history" | "end-of-buffer-or-history" | "vi-fetch-history" => {
                let event = match self.numeric {
                    Some(v) if w == "vi-fetch-history" => v.max(0) as usize,
                    _ => self.current,
                };
                self.visit(h, event, cx.hook);
            }
            "history-beginning-search-backward" | "history-beginning-search-forward" => {
                let forward = w.ends_with("forward") != negative;
                let prefix: String = self.line.text[..p].iter().collect();
                if !self.history(h, forward, n, &prefix, true, cx.hook) {
                    return false;
                }
                self.line.cursor = p.min(self.line.text.len());
            }
            "history-search-backward" | "history-search-forward" => {
                let forward = w.ends_with("forward") != negative;
                let head = match (args.first(), &self.searched) {
                    (Some(text), _) => String::from_utf8_lossy(text).into_owned(),
                    // Go on with the text of the last search from its match.
                    (None, Some((event, cursor, head)))
                        if *event == self.line.event
                            && *cursor == p
                            && *event != self.current
                            && self.line.mark == 0
                            && self.text().starts_with(head) =>
                    {
                        head.clone()
                    }
                    (None, _) => {
                        let first = self.line.text.iter().position(|c| c.is_whitespace());
                        let head = first.map_or(len, |space| space + 1);
                        self.line.text[..head].iter().collect()
                    }
                };
                if !self.history(h, forward, n, &head, args.is_empty(), cx.hook) {
                    return false;
                }
                self.searched = Some((self.line.event, self.line.cursor, head));
            }
            "history-incremental-search-backward"
            | "history-incremental-search-forward"
            | "history-incremental-pattern-search-backward"
            | "history-incremental-pattern-search-forward"
            | "vi-history-search-backward"
            | "vi-history-search-forward" => {
                if self.dispatch == Dispatch::Vared && h.entries().is_empty() {
                    return false;
                }
                let forward = w.ends_with("forward");
                let vi = w.starts_with("vi-");
                if vi && let Some(text) = args.first() {
                    let text = String::from_utf8_lossy(text).into_owned();
                    let last = self.memory.vi_search.replace((text, forward));
                    let found = self.vi_search(h, false, cx.hook);
                    self.memory.vi_search = last;
                    return found;
                }
                // The text of an argument is typed before what waits.
                let keep = args.first().map(|text| {
                    let waiting = self.pushed_keys.iter().map(Vec::len).sum();
                    self.pushed_keys.push(text.clone());
                    waiting
                });
                let search = Search {
                    origin: self.line.clone(),
                    forward,
                    vi,
                    original_direction: forward,
                    pattern: w.contains("-pattern-"),
                    extended_glob: cx.extended_glob,
                    sensitive: self.numeric.is_some_and(|n| n != 1),
                    at: p,
                    again: (self.line.event, p),
                    widget: w.into(),
                    map: self.map.clone(),
                    keep,
                    ..Default::default()
                };
                self.begin_search(search, cx.hook);
            }
            "vi-repeat-search" | "vi-rev-repeat-search" => {
                return self.vi_search(h, (w == "vi-rev-repeat-search") != negative, cx.hook);
            }
            "vi-cmd-mode" => {
                if self.map == "vicmd" {
                    return false;
                }
                let typed = self.line.clone();
                self.select_keymap("vicmd", cx.hook);
                self.overwrite = false;
                if let Some(old) = self.vi_group.take() {
                    self.undo.truncate(self.vi_undo_start);
                    self.undo.extend(Change::between(&old, &typed));
                }
                // What the hook did to the line is a change of its own.
                self.undo.extend(Change::between(&typed, &self.line));
                let p = self.line.cursor;
                if p > self.line.bol(p) {
                    self.line.cursor = self.line.backward(p, 1, self.combining);
                }
                self.visual = None;
                if let Some(base) = &mut self.base {
                    base.clone_from(&self.line);
                }
            }
            "vi-insert" | "vi-add-next" | "vi-insert-bol" | "vi-add-eol" | "vi-replace" => {
                self.line.cursor = match w {
                    "vi-add-next" => self.line.forward(p, 1, self.combining).min(eol),
                    "vi-insert-bol" => self.line.first_nonblank(p),
                    "vi-add-eol" => eol,
                    _ => p,
                };
                self.overwrite = w == "vi-replace";
                self.begin_insert(cx.hook);
            }
            "vi-open-line-above" | "vi-open-line-below" => {
                self.begin_change();
                let at = if w.ends_with("above") { bol } else { eol };
                self.line.splice(at..at, &['\n']);
                self.line.cursor = at + usize::from(w.ends_with("below"));
                self.begin_insert(cx.hook);
            }
            "vi-join" => {
                if negative || n == 0 || eol == len {
                    return false;
                }
                for _ in 0..n.saturating_sub(1).max(1) {
                    let i = self.line.eol(self.line.cursor);
                    if i == self.line.text.len() {
                        break;
                    }
                    let end = self.line.first_nonblank(i + 1);
                    if i > 0 && matches!(self.line.text[i - 1], ' ' | '\t') {
                        self.line.splice(i..end, &[]);
                        self.line.cursor = i - 1;
                    } else {
                        self.line.splice(i..end, &[' ']);
                        self.line.cursor = i;
                    }
                }
            }
            "vi-change-whole-line" => {
                self.begin_change();
                self.line.cursor = self.line.first_nonblank(p);
                self.cut(self.line.cursor..eol, true, false, false);
                self.begin_insert(cx.hook);
            }
            "vi-yank-eol" => {
                if p == eol {
                    return false;
                }
                self.save_cut(p..eol, false, true);
            }
            "vi-yank-whole-line" => {
                if n == 0 || negative {
                    return false;
                }
                let mut end = eol;
                for _ in 1..n {
                    if end == len {
                        return false;
                    }
                    end = self.line.eol(end + 1);
                }
                self.save_cut(bol..end, true, true);
            }
            "vi-delete" | "vi-change" | "vi-yank" | "vi-indent" | "vi-unindent" | "vi-up-case"
            | "vi-down-case" | "vi-oper-swap-case" => {
                if let Some(linewise) = self.visual {
                    if len == 0 {
                        return false;
                    }
                    let range = if linewise {
                        p.min(self.line.mark)..p.max(self.line.mark)
                    } else {
                        self.region()
                    };
                    self.operate(w, range, linewise, cx.hook);
                } else {
                    self.operator_last.clone_from(&self.last);
                    self.operator = Some((w.into(), n));
                }
            }
            "visual-mode" | "visual-line-mode" => {
                self.visual = if self.visual.is_some() {
                    None
                } else {
                    self.line.mark = p;
                    Some(w == "visual-line-mode")
                };
            }
            "deactivate-region" => self.visual = None,
            _ if w.starts_with("select-") => {
                let shell = w.ends_with("shell-word");
                if shell && (negative || n == 0) {
                    return false;
                }
                let count = if negative { 1 } else { n };
                let Some(range) = self.word_object(w, count) else {
                    if !shell {
                        if p == len && self.map == "vicmd" && w.ends_with("blank-word") {
                            self.clamp_vi();
                        }
                        return true;
                    }
                    return false;
                };
                let last = range.end.saturating_sub(usize::from(self.map == "vicmd"));
                if shell || self.visual.is_none() {
                    self.line.mark = range.start;
                    self.line.cursor = last;
                    self.visual = Some(false);
                } else if p >= self.line.mark {
                    self.line.mark = self.line.mark.min(range.start);
                    self.line.cursor = last;
                } else {
                    self.line.mark = self.line.mark.max(last);
                    self.line.cursor = range.start;
                }
            }
            "vi-swap-case" => {
                if negative || n == 0 || p == eol {
                    return false;
                }
                let end = (p + n).min(eol);
                for c in &mut self.line.text[p..end] {
                    *c = if c.is_uppercase() {
                        c.to_lowercase().next().unwrap()
                    } else {
                        c.to_uppercase().next().unwrap()
                    };
                }
                self.line.cursor = end;
            }
            "vi-repeat-find" | "vi-rev-repeat-find" => {
                let Some((mut find, c)) = self.last_find.clone() else {
                    return false;
                };
                if w == "vi-rev-repeat-find" {
                    find = if find.contains("next") {
                        find.replace("next", "prev")
                    } else {
                        find.replace("prev", "next")
                    };
                }
                return self.literal(&find, c, cx.hook);
            }
            "vi-replace-chars" if negative || n == 0 => return false,
            "vi-replace-chars" if self.visual.is_none() && p + n > eol && !self.replaying => {
                return false;
            }
            "quoted-insert"
            | "vi-quoted-insert"
            | "vi-set-mark"
            | "vi-set-buffer"
            | "vi-goto-mark"
            | "vi-goto-mark-line"
            | "vi-replace-chars"
            | "vi-find-next-char"
            | "vi-find-prev-char"
            | "vi-find-next-char-skip"
            | "vi-find-prev-char-skip"
            | "delete-to-char"
            | "zap-to-char" => {
                // zle -U supplies a literal synchronously to nested widgets.
                if let Some(keys) = self.pushed_keys.last_mut()
                    && let Ok(text) = std::str::from_utf8(keys)
                    && let Some(c) = text.chars().next()
                {
                    keys.drain(..c.len_utf8());
                    if keys.is_empty() {
                        self.pushed_keys.pop();
                    }
                    return self.literal(w, c, cx.hook);
                }
                self.pending = Some(w.into());
            }
            "execute-last-named-cmd" if self.last_named.is_empty() => {}
            // Keys only: from a widget they do nothing.
            "accept-search" => self.bell_requested = true,
            "execute-named-cmd" if self.dispatch != Dispatch::Key => self.bell_requested = true,
            "execute-named-cmd" => {
                self.named_map.clone_from(&self.map);
                self.named = Some(String::new());
                self.select_keymap("main", cx.hook);
            }
            "neg-argument" => {
                self.numeric = Some(-1);
                self.prefix = true;
            }
            "argument-base" => {
                let base = if let Some(arg) = args.first() {
                    let arg = String::from_utf8_lossy(arg);
                    if let Some(hex) = arg.strip_prefix("0x").or_else(|| arg.strip_prefix("0X")) {
                        i32::from_str_radix(hex, 16).ok()
                    } else if arg.starts_with('0') {
                        i32::from_str_radix(&arg, 8).ok()
                    } else {
                        arg.parse().ok()
                    }
                } else {
                    self.numeric
                };
                let Some(base @ 2..=36) = base else {
                    return false;
                };
                self.radix = base as u32;
                self.first_digit = true;
                self.numeric = self.numeric.map(|_| 1);
                self.register = None;
                self.prefix = true;
            }
            "set-local-history" => {
                self.memory.local_history =
                    self.numeric.map_or(!self.memory.local_history, |n| n != 0);
            }
            "undefined-key" => return false,
            // A motion may be valid but blocked at the edge of the line.
            "vi-match-bracket" | "vi-backward-char" | "vi-forward-char" | "vi-end-of-line" => {
                return false;
            }
            _ => {
                self.message = format!("No such widget `{w}'");
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        Editor::new(text, "", 1, Memory::default(), false, false)
    }

    fn run(editor: &mut Editor, widget: &str) -> bool {
        editor.builtin(widget, &[], &History::default(), "", false)
    }

    #[test]
    fn digit_arguments_validate_and_accumulate() {
        let mut e = editor("");
        for (key, expected) in [(b'2', 2), (b'7', 27), (b'0', 270)] {
            e.keys = vec![key];
            assert!(run(&mut e, "digit-argument"));
            assert_eq!(e.numeric, Some(expected));
        }
        for key in [b'/', b':', 0] {
            e.keys = vec![key];
            assert!(!run(&mut e, "digit-argument"));
            assert_eq!(e.numeric, Some(270));
        }
    }

    #[test]
    fn editing_and_empty_boundaries() {
        let mut e = editor("aβc");
        e.numeric = Some(2);
        assert!(run(&mut e, "backward-delete-char"));
        assert_eq!(e.text(), "a");
        assert_eq!(e.cursor(), 1);
        e.numeric = None;
        assert!(run(&mut e, "backward-delete-char"));
        assert_eq!(e.text(), "");
        assert!(!run(&mut e, "transpose-chars"));
        assert!(!run(&mut e, "unknown-widget"));
        assert!(run(&mut e, "delete-char-or-list"));
        assert!(matches!(e.result, Outcome::Eof));
    }

    #[test]
    fn negative_count_reverses_deletion() {
        let mut e = editor("abcd");
        e.line.cursor = 2;
        e.numeric = Some(-2);
        assert!(run(&mut e, "delete-char"));
        assert_eq!(e.text(), "cd");
        assert_eq!(e.cursor(), 0);
    }
}
