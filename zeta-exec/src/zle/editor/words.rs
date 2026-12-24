// Word runs follow Src/Zle/zle_word.c. Text objects follow Src/Zle/textobjects.c.
// Paul Falstad's and Oliver Kiddle's notices apply. See THIRD-PARTY-NOTICES.md.
use super::{Editor, Range};

// ZLE's word classification includes printable non-spacing characters.
// Vi motions use a separate punctuation class.
pub(super) fn is_word(c: char, extra: &str) -> bool {
    c.is_alphanumeric() || extra.contains(c) || unicode_width::UnicodeWidthChar::width(c) == Some(0)
}

fn shell_words(text: &[char]) -> Vec<Range<usize>> {
    let s: String = text.iter().collect();
    let mut offsets: Vec<_> = s.char_indices().map(|(byte, _)| byte).collect();
    offsets.push(s.len());
    zeta_parse::history_tokens(&zeta_parse::decode_source(s.as_bytes()), false)
        .words
        .into_iter()
        .filter_map(|r| {
            Some(offsets.binary_search(&r.start).ok()?..offsets.binary_search(&r.end).ok()?)
        })
        .collect()
}
impl Editor {
    pub(super) fn word_object(&self, w: &str, count: usize) -> Option<Range<usize>> {
        let l = &self.line;
        let text = &l.text;
        let grow = self.visual.is_some() && l.cursor != l.mark;
        let back = grow && l.cursor < l.mark;
        let all = w.starts_with("select-a-");
        let blank = |c: char| matches!(c, ' ' | '\t');
        if w.ends_with("shell-word") {
            let words = shell_words(text);
            let i = words
                .iter()
                .position(|r| r.end > l.cursor.saturating_sub(1))?;
            let first = (i + 1).saturating_sub(count.max(1));
            let mut span = words[first].start..words[i].end;
            if all {
                while span.start > 0 && blank(text[span.start - 1]) {
                    span.start -= 1;
                }
            } else if span.len() >= 2 {
                let dollar = text[span.start] == '$';
                let ch = text[span.start + usize::from(dollar)];
                let end = match (dollar, ch) {
                    (true, '{') => '}',
                    (true, '(') => ')',
                    (_, '\'' | '"' | '\x60') => ch,
                    _ => '\0',
                };
                if end != '\0' && text[span.end - 1] == end {
                    span.start += 1 + usize::from(dollar);
                    span.end -= 1;
                }
            }
            return Some(span);
        }
        let mut p = if grow {
            l.cursor.checked_add_signed(if back { -1 } else { 1 })?
        } else {
            l.cursor
        };
        if p >= text.len() {
            return None;
        }
        if grow && !back && text[p] == '\n' && p + 1 < text.len() {
            p += 1;
        }
        let bol = l.bol(p);
        let eol = l.eol(p);
        let class = |c: char| {
            if blank(c) {
                0
            } else if w.ends_with("blank-word") || c.is_alphanumeric() || c == '_' {
                1
            } else {
                2
            }
        };
        let mut start = p;
        let mut end = p;
        if back {
            for _ in 0..count {
                let leading = blank(text[start]) || text[start] == '\n';
                if all && leading {
                    while start > 0 && text[start - 1] != '\n' {
                        start -= 1;
                        if !blank(text[start]) {
                            break;
                        }
                    }
                } else if !all && text[start] == '\n' && start > 0 && text[start - 1] != '\n' {
                    start -= 1;
                }
                let k = class(text[start]);
                while start > 0
                    && text[start] != '\n'
                    && text[start - 1] != '\n'
                    && class(text[start - 1]) == k
                {
                    start -= 1;
                }
                if all && !leading {
                    while start > 1 && blank(text[start - 1]) && text[start - 2] != '\n' {
                        start -= 1;
                    }
                }
                if start == 0 {
                    break;
                }
            }
            return Some(start..p + 1);
        }
        while start > bol && class(text[start - 1]) == class(text[p]) {
            start -= 1;
        }
        let mut took_blanks = false;
        for _ in 0..count {
            if end >= eol {
                break;
            }
            let k = class(text[end]);
            while end < eol && class(text[end]) == k {
                end += 1;
            }
            took_blanks = false;
            if all && end < eol && (k == 0 || class(text[end]) == 0) {
                let next = class(text[end]);
                while end < eol && class(text[end]) == next {
                    end += 1;
                }
                took_blanks = true;
            }
        }
        if all && !took_blanks && !blank(text[p]) {
            let mut left = start;
            while left > bol && blank(text[left - 1]) {
                left -= 1;
            }
            if left > bol {
                start = left;
            }
        }
        Some(start..end)
    }
    pub(super) fn edit_words(&mut self, w: &str, chars: &str) -> bool {
        let p = self.line.cursor;
        let n = self.count();
        let negative = self.numeric.is_some_and(|n| n < 0);
        if w != "transpose-words" {
            if negative || n == 0 {
                return false;
            }
            let range = if w == "copy-prev-shell-word" {
                let tokens = shell_words(&self.line.text);
                // The first character of a token still refers to its predecessor.
                let completed = tokens.partition_point(|r| r.start + 1 < p).max(1);
                let Some(index) = completed.checked_sub(n) else {
                    return false;
                };
                let Some(token) = tokens.get(index) else {
                    return true;
                };
                token.clone()
            } else {
                let mut span = p..p;
                for step in 0..n {
                    if step > 0 && span.start == 0 {
                        return false;
                    }
                    span.end = span.start;
                    while span.start > 0 && !is_word(self.line.text[span.start - 1], chars) {
                        span.start -= 1;
                    }
                    while span.start > 0 && is_word(self.line.text[span.start - 1], chars) {
                        span.start -= 1;
                    }
                }
                span
            };
            let copy = self.line.text[range].to_vec();
            self.line.splice(p..p, &copy);
            return true;
        }
        let line = &mut self.line;
        let word = |c| is_word(c, chars);
        let eol = line.eol(p);
        let Some(at) = (p..eol)
            .find(|&i| word(line.text[i]))
            .or_else(|| (line.bol(p)..p).rev().find(|&i| word(line.text[i])))
        else {
            return false;
        };
        let mut right = at..at + 1;
        while right.start > 0 && word(line.text[right.start - 1]) {
            right.start -= 1;
        }
        while right.end < eol && word(line.text[right.end]) {
            right.end += 1;
        }
        let mut left = right.clone();
        if right.start == 0 {
            return false;
        }
        for _ in 0..n {
            left.end = left.start;
            while left.end > 0 && !word(line.text[left.end - 1]) {
                left.end -= 1;
            }
            if left.end == 0 {
                return false;
            }
            left.start = left.end;
            while left.start > 0 && word(line.text[left.start - 1]) {
                left.start -= 1;
            }
        }
        if n > 0 {
            line.text[left.start..right.end].reverse();
            let middle = left.start + right.len();
            line.text[left.start..middle].reverse();
            let tail = right.end - left.len();
            line.text[middle..tail].reverse();
            line.text[tail..right.end].reverse();
        }
        if !negative {
            line.cursor = right.end;
        }
        true
    }
}
