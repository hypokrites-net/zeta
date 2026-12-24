// Modelled on Src/Zle/zle_vi.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::*;

/// Whether a widget goes to another line, so that an operator takes whole lines.
fn line_motion(w: &str) -> bool {
    matches!(
        w,
        "beginning-of-buffer-or-history"
            | "end-of-buffer-or-history"
            | "up-line"
            | "down-line"
            | "up-line-or-history"
            | "down-line-or-history"
            | "up-line-or-search"
            | "down-line-or-search"
            | "vi-up-line-or-history"
            | "vi-down-line-or-history"
            | "vi-fetch-history"
            | "vi-goto-mark-line"
    )
}

/// Whether the key of a builtin widget gives an operator its range or a part
/// of it.
pub(in crate::zle) fn gives_range(w: &str) -> bool {
    line_motion(w)
        || super::motion::NAMES.contains(&w)
        || w.starts_with("select-")
        || w.starts_with("vi-find-")
        || matches!(
            w,
            "vi-repeat-find"
                | "vi-rev-repeat-find"
                | "vi-goto-mark"
                | "visual-mode"
                | "visual-line-mode"
                | "digit-argument"
                | "neg-argument"
                | "argument-base"
                | "universal-argument"
        )
}

impl Editor {
    pub(super) fn set_mark(&mut self, at: usize) {
        self.line.mark = at;
        if let Some(motion) = &mut self.moving {
            motion.marked = true;
        }
    }

    /// The next widget gives the operator its range, as in zsh's getvirange.
    pub(in crate::zle) fn begin_motion(&mut self) {
        let Some(operator) = self.operator.take() else {
            return;
        };
        let count = self.numeric;
        if let (Some(n), _) | (None, Some(n)) = (count, operator.count) {
            let times = count.and(operator.count).unwrap_or(1);
            let total = n.saturating_mul(times).clamp(-1_000_000, 1_000_000);
            self.numeric = Some(total);
            if let Some(change) = &mut self.recording {
                change.count = Some(total);
            }
        }
        if count.is_none() {
            self.last.clone_from(&operator.last);
        }
        self.moving = Some(Box::new(Motion {
            operator,
            from: self.line.clone(),
            count,
            marked: false,
            lines: false,
            reads: false,
        }));
    }

    /// The widget `w` gave the range, or without one the operator's own key
    /// did, typed again. The operator does its work, unless this failed.
    pub(in crate::zle) fn end_motion(
        &mut self,
        w: Option<&str>,
        ok: bool,
        hook: &mut Hook,
    ) -> bool {
        let Some(motion) = self.moving.take() else {
            return ok;
        };
        let Motion {
            mut operator, from, ..
        } = *motion;
        if let Some(w) = w {
            self.last = w.into();
        }
        if ok && self.prefix {
            operator.last.clone_from(&self.last);
            self.operator = Some(operator);
            return true;
        }
        self.ran = Some(operator.widget.clone());
        if self.line.event != from.event || self.line.text != from.text {
            // It is no motion if it changes the line.
            self.line = from;
            return false;
        }
        let end = self.line.cursor;
        let mark = std::mem::replace(&mut self.line.mark, from.mark);
        let start = if motion.marked { mark } else { from.cursor };
        let moved = end != from.cursor || start != end || w.is_none();
        if !ok || !moved || from.text.is_empty() {
            return false;
        }
        let whole = operator.whole.unwrap_or(motion.lines);
        if !whole && matches!(operator.name.as_str(), "vi-indent" | "vi-unindent") {
            self.line.cursor = from.cursor;
            return false;
        }
        let mut range = start.min(end)..start.max(end);
        if !whole && !range.is_empty() && from.text[range.end - 1] == '\n' {
            range.end -= 1;
        }
        if whole && operator.name == "vi-yank" {
            self.line.cursor = range.start;
        }
        let widget = std::mem::replace(&mut self.widget, operator.widget);
        self.operate(&operator.name, range, whole, hook);
        self.widget = widget;
        true
    }

    /// The key of the operator typed again: that many whole lines.
    pub(in crate::zle) fn operate_lines(&mut self, hook: &mut Hook) -> bool {
        self.begin_motion();
        if let Some(motion) = &mut self.moving {
            motion.lines = true;
        }
        let count = self.numeric.unwrap_or(1);
        let ok = count != 0 && self.count_lines(count.unsigned_abs(), count > 0);
        self.end_motion(None, ok, hook)
    }

    fn count_lines(&mut self, count: u32, down: bool) -> bool {
        let line = &mut self.line;
        let from = line.cursor;
        for step in 0..count {
            let last = if down { line.text.len() } else { 0 };
            if step > 0 && line.cursor == last {
                line.cursor = from;
                return false;
            }
            line.cursor = match (step, down) {
                (0, true) => line.eol(line.cursor),
                (0, false) => line.bol(line.cursor),
                (_, true) => line.eol(line.cursor + 1),
                (_, false) => line.bol(line.cursor - 1),
            };
        }
        true
    }

    /// The builtin widget of a key after an operator.
    pub(super) fn run_motion(&mut self, w: &str, args: &[Vec<u8>], cx: &mut Context<'_>) -> bool {
        if self.operator.as_ref().is_some_and(|op| op.widget == w) {
            return self.operate_lines(cx.hook);
        }
        self.begin_motion();
        let ok = self.run_builtin(w, args, cx);
        if self.pending.is_some()
            && let Some(motion) = &mut self.moving
        {
            motion.reads = true;
            return ok;
        }
        self.end_motion(Some(w), ok, cx.hook)
    }

    /// Run a builtin widget of a motion, which goes behind the last character
    /// of the range. None if it does here what it does everywhere.
    pub(super) fn go_over(&mut self, w: &str, words: &str) -> Option<bool> {
        let count = self.count();
        let negative = self.numeric.is_some_and(|n| n < 0);
        let motion = self.moving.as_mut()?;
        let lines = line_motion(w);
        motion.lines |= lines;
        let from = self.line.cursor;
        Some(match w {
            "visual-mode" | "visual-line-mode" => {
                motion.operator.whole = Some(w == "visual-line-mode");
                self.numeric = motion.count;
                self.prefix = true;
                true
            }
            "beginning-of-buffer-or-history" => {
                let inside = self.line.bol(from) > 0;
                if inside {
                    self.line.cursor = 0;
                }
                inside
            }
            "end-of-buffer-or-history" => {
                let len = self.line.text.len();
                let inside = self.line.eol(from) < len;
                if inside {
                    self.line.cursor = len;
                }
                inside
            }
            "vi-fetch-history" => {
                let last = motion.operator.count.is_none();
                if last {
                    self.line.cursor = self.line.bol(self.line.text.len());
                }
                last
            }
            "vi-goto-mark-line" => return None,
            _ if lines => {
                let down = w.contains("down") != (negative && w.ends_with("search"));
                let reached = (0..count).all(|_| self.vertical(down));
                self.clamp_vi();
                if !reached && w.contains("-or-") {
                    self.line.cursor = from;
                }
                if w.starts_with("vi-") {
                    self.line.cursor = self.line.first_nonblank(self.line.cursor);
                }
                reached || w.starts_with("vi-")
            }
            _ if w.starts_with("select-") => {
                let range = if w.ends_with("shell-word") && (negative || count == 0) {
                    None
                } else {
                    self.word_object(w, if negative { 1 } else { count })
                };
                if let Some(range) = &range {
                    self.set_mark(range.start);
                    self.line.cursor = range.end;
                }
                range.is_some()
            }
            _ if super::motion::NAMES.contains(&w) => {
                let column = matches!(
                    w,
                    "vi-goto-column" | "vi-beginning-of-line" | "vi-first-non-blank"
                );
                self.motion(w, words, if column { count.max(1) } else { count })
            }
            // The range is in this line of the history.
            _ if w.contains("history") && !w.contains("incremental") => false,
            _ => return None,
        })
    }

    pub(in crate::zle) fn clamp_vi(&mut self) {
        let l = &mut self.line;
        if self.map == "vicmd" && l.cursor == l.eol(l.cursor) && l.cursor > l.bol(l.cursor) {
            l.cursor = l.backward(l.cursor, 1, self.combining);
        }
    }
    pub(super) fn operate(
        &mut self,
        op: &str,
        mut range: Range<usize>,
        whole: bool,
        hook: &mut Hook,
    ) {
        let copy = op == "vi-yank";
        self.goal_col = None;
        if op == "vi-indent" || op == "vi-unindent" {
            let start = self.line.bol(range.start);
            let end = self.line.eol(range.end);
            let mut lines = vec![start];
            lines.extend(
                (start..end)
                    .filter(|i| self.line.text[*i] == '\n')
                    .map(|i| i + 1),
            );
            for i in lines.into_iter().rev() {
                if op == "vi-indent" && self.line.text.get(i).is_some_and(|c| *c != '\n') {
                    self.line.splice(i..i, &['\t']);
                }
                if op == "vi-unindent" && self.line.text.get(i) == Some(&'\t') {
                    self.line.splice(i..i + 1, &[]);
                }
            }
            self.line.cursor = self.line.first_nonblank(start);
            self.visual = None;
            return;
        }
        if matches!(op, "vi-up-case" | "vi-down-case" | "vi-oper-swap-case") {
            if whole {
                range = self.line.bol(range.start)..self.line.eol(range.end);
            }
            for c in &mut self.line.text[range.clone()] {
                *c = if op == "vi-up-case" || op == "vi-oper-swap-case" && c.is_lowercase() {
                    c.to_uppercase().next().unwrap()
                } else {
                    c.to_lowercase().next().unwrap()
                };
            }
            self.line.cursor = range.start;
            self.visual = None;
            return;
        }
        if op == "vi-change" {
            self.begin_change();
        }
        if whole {
            range = self.line.bol(range.start)..self.line.eol(range.end);
            self.save_cut(range.clone(), true, copy);
            if !copy {
                if op != "vi-change" {
                    if range.end < self.line.text.len() {
                        range.end += 1;
                    } else {
                        range.start = range.start.saturating_sub(1);
                    }
                }
                self.line.cursor = range.start;
                self.cut(range, false, false, false);
                self.line.cursor = self.line.first_nonblank(self.line.cursor);
            }
        } else {
            self.line.cursor = range.start;
            self.cut(range, true, false, copy);
        }
        self.visual = None;
        if op == "vi-change" {
            self.begin_insert(hook);
        }
    }
    /// Enter takes the place of all characters, another one that of each.
    fn replace_all(&mut self, range: Range<usize>, c: char) {
        let line = &mut self.line;
        if matches!(c, '\r' | '\n') && !range.is_empty() {
            line.cursor = range.start + 1;
            line.text.splice(range, ['\n']);
        } else {
            line.cursor = range.end.saturating_sub(1);
            line.text[range].fill(c);
        }
    }
    pub(in crate::zle) fn literal(&mut self, w: &str, c: char) -> bool {
        let l = &mut self.line;
        let p = l.cursor;
        let n = self.count();
        match w {
            "quoted-insert" | "vi-quoted-insert" => {
                self.insert(&c.to_string().repeat(n));
                if self.numeric.is_some_and(|n| n < 0) {
                    self.line.cursor = p;
                }
            }
            "vi-set-mark" => {
                self.marks.insert(c, p);
            }
            "vi-set-buffer" => self.register = Some(c),
            "vi-goto-mark" | "vi-goto-mark-line" => {
                let Some(&i) = self.marks.get(&c) else {
                    if w.ends_with("-line") {
                        self.line.cursor = self.line.first_nonblank(p);
                        return true;
                    }
                    return false;
                };
                self.marks.insert('`', p);
                let i = i.min(self.line.text.len());
                self.line.cursor = if w.ends_with("-line") {
                    self.line.first_nonblank(i)
                } else {
                    i
                };
            }
            "vi-replace-chars" => {
                let l = &mut self.line;
                if let Some(whole) = self.visual.take() {
                    let start = p.min(l.mark);
                    let end = p.max(l.mark);
                    let range = if whole {
                        l.bol(start)..l.eol(end)
                    } else {
                        start..(end + 1).min(l.text.len())
                    };
                    self.replace_all(range, c);
                    return true;
                }
                if p + n > l.eol(p) {
                    return false;
                }
                self.replace_all(p..p + n, c);
            }
            "delete-to-char" | "zap-to-char" => {
                let zap = w == "zap-to-char";
                let signed = self.numeric.unwrap_or(1);
                if signed == 0 {
                    return true;
                }
                let count = signed.unsigned_abs().min(1_000_000) as usize;
                if signed > 0 {
                    let mut i = p;
                    for step in 0..count {
                        let Some(found) =
                            (i..self.line.text.len()).find(|&j| self.line.text[j] == c)
                        else {
                            return false;
                        };
                        i = if zap && step + 1 == count {
                            found
                        } else {
                            found + 1
                        };
                    }
                    self.cut(p..i, true, false, false);
                } else {
                    let mut i = p;
                    for step in 0..count {
                        let Some(found) = (0..i).rev().find(|&j| self.line.text[j] == c) else {
                            return false;
                        };
                        i = if zap && step + 1 == count {
                            found + 1
                        } else {
                            found
                        };
                    }
                    self.cut(i..p, true, false, false);
                }
                self.clamp_vi();
            }
            _ => {
                if n == 0 {
                    return false;
                }
                let forward = w.contains("next") != self.numeric.is_some_and(|n| n < 0);
                let skip = w.ends_with("skip");
                let l = &mut self.line;
                let mut i = p;
                for _ in 0..n {
                    let found = if forward {
                        (i + 1..l.eol(p)).find(|j| l.text[*j] == c)
                    } else {
                        (l.bol(p)..i).rev().find(|j| l.text[*j] == c)
                    };
                    let Some(j) = found else { return false };
                    i = j;
                }
                l.cursor = if skip && forward {
                    i - 1
                } else if skip {
                    i + 1
                } else {
                    i
                };
                l.cursor += usize::from(forward && self.moving.is_some());
                self.last_find = Some((w.into(), c));
            }
        }
        true
    }
}
