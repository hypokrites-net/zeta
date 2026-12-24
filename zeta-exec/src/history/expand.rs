// Event, word and modifier parsing follows zsh Src/hist.c. See THIRD-PARTY-NOTICES.md.
use super::{Entry, History, file::Cursor, words};
use std::{
    borrow::Cow,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Execute,
    Print,
    Recall,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Expansion {
    pub line: Vec<u8>,
    pub action: Action,
    pub changed: bool,
}
/// An expansion that failed. A quick substitution can fail without a message.
pub(crate) struct Failure {
    pub message: Option<String>,
    /// The history keeps the line: two words stood before the event.
    pub kept: bool,
}
type Result<T> = std::result::Result<T, String>;
type Substitution = (Vec<u8>, Vec<u8>);

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn peek(&self) -> Option<u8> {
        self.0.first().copied()
    }
    fn next(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }
    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.next();
            true
        } else {
            false
        }
    }
    fn take(&mut self, f: impl Fn(u8) -> bool) -> &'a [u8] {
        let n = self.0.iter().take_while(|&&b| f(b)).count();
        let (value, rest) = self.0.split_at(n);
        self.0 = rest;
        value
    }
    fn number(&mut self) -> Option<usize> {
        let digits = self.take(|b| b.is_ascii_digit());
        if digits.is_empty() {
            None
        } else {
            Some(
                std::str::from_utf8(digits)
                    .unwrap()
                    .parse()
                    .unwrap_or(usize::MAX),
            )
        }
    }
    fn field(&mut self, delimiter: u8) -> Vec<u8> {
        let mut value = vec![];
        while let Some(b) = self.next() {
            if b == delimiter {
                break;
            }
            if b == b'\\'
                && let Some(c) = self.next()
            {
                value.push(c);
            } else {
                value.push(b);
            }
        }
        value
    }
    fn index(
        &mut self,
        last: usize,
        matched: std::result::Result<usize, &str>,
    ) -> Result<Option<usize>> {
        Ok(if self.eat(b'%') {
            Some(matched?)
        } else if self.eat(b'0') {
            Some(0)
        } else if self.eat(b'$') {
            Some(last)
        } else if self.eat(b'^') {
            Some(1)
        } else {
            self.number()
        })
    }
}
fn word_ranges(entry: &Entry) -> Cow<'_, [Range<usize>]> {
    if let Some(spans) = &entry.injected_words {
        return Cow::Borrowed(spans);
    }
    if !entry.imported {
        return Cow::Owned(words(&entry.command));
    }
    // History files contain no lexer offsets. By default zsh reconstructs
    // them at blanks, even inside quoted strings or after a backslash.
    let mut ranges = Vec::new();
    let mut i = 0;
    for word in entry.command.split(u8::is_ascii_whitespace) {
        if !word.is_empty() {
            ranges.push(i..i + word.len());
        }
        i += word.len() + 1;
    }
    Cow::Owned(ranges)
}

fn selection(
    line: &[u8],
    ranges: &[Range<usize>],
    input: &mut Input,
    matched: std::result::Result<usize, &str>,
) -> Result<Vec<u8>> {
    let last = ranges.len().saturating_sub(1);
    if input.0.starts_with(b":")
        && input
            .0
            .get(1)
            .is_some_and(|c| c.is_ascii_digit() || b"^$*-%".contains(c))
    {
        input.next();
    }
    let begin = input.index(last, matched)?;
    let star = input.eat(b'*');
    let end = if star {
        last
    } else if input.eat(b'-') {
        input
            .index(last, matched)?
            .unwrap_or(last.saturating_sub(1))
    } else {
        begin.unwrap_or(last)
    };
    let begin = begin.unwrap_or(usize::from(star));
    let bad = || "no such word in event".to_owned();
    if ranges.is_empty() {
        return Err(bad());
    }
    if begin == 0 && end == last {
        return Ok(line.to_vec());
    }
    if begin > end {
        return Err(bad());
    }
    Ok(line[ranges.get(begin).ok_or_else(bad)?.start..ranges.get(end).ok_or_else(bad)?.end].into())
}
fn substitute(line: &[u8], (old, new): &Substitution, global: bool) -> Result<Vec<u8>> {
    if old.is_empty() {
        return Err("no previous substitution".into());
    }
    let mut rest = line;
    let mut out = vec![];
    let mut matched = false;
    while let Some(i) = rest.windows(old.len()).position(|s| s == old) {
        matched = true;
        out.extend_from_slice(&rest[..i]);
        let mut replacement = new.iter().copied();
        while let Some(b) = replacement.next() {
            match b {
                b'&' => out.extend_from_slice(old),
                b'\\' => out.push(replacement.next().unwrap_or(b'\\')),
                _ => out.push(b),
            }
        }
        rest = &rest[i + old.len()..];
        if !global {
            break;
        }
    }
    if !matched {
        return Err("substitution failed".into());
    }
    out.extend_from_slice(rest);
    Ok(out)
}
fn quote(line: &[u8], split: bool) -> Vec<u8> {
    let mut out = vec![b'\''];
    let mut single = false;
    for (i, &b) in line.iter().enumerate() {
        if b == b'\'' {
            out.extend_from_slice(b"'\\''");
            single = !single;
        } else if b.is_ascii_whitespace() && (split || !single && (i == 0 || line[i - 1] != b'\\'))
        {
            out.extend_from_slice(&[b'\'', b, b'\'']);
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}
fn path_parts(line: Vec<u8>, op: u8, count: usize) -> Result<Vec<u8>> {
    let failure = || format!("modifier failed: {}", char::from(op));
    if matches!(op, b'e' | b'r') {
        if !line
            .rsplit(|&b| b == b'/')
            .next()
            .unwrap_or_default()
            .contains(&b'.')
        {
            return Err(failure());
        }
        let dot = line.iter().rposition(|&b| b == b'.').unwrap();
        return Ok(if op == b'e' {
            line[dot + 1..].into()
        } else {
            line[..dot].into()
        });
    }
    let end = line.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    let s = &line[..end];
    if s.is_empty() {
        return Err(failure());
    }
    let mut separators = s
        .iter()
        .enumerate()
        .filter_map(|(i, &b)| (b == b'/' && (i == 0 || s[i - 1] != b'/')).then_some(i));
    if op == b'h' && count > 0 {
        return Ok(separators
            .nth(count - 1)
            .map_or(s, |i| &s[..i.max(1)])
            .into());
    }
    if op == b'h' {
        return separators
            .next_back()
            .map(|i| s[..i.max(1)].into())
            .ok_or_else(failure);
    }
    let last = separators.rev().nth(count.max(1) - 1);
    match last {
        Some(i) => Ok(s[i + s[i..].iter().take_while(|&&b| b == b'/').count()..].to_vec()),
        None if count > 0 && s.starts_with(b"/") => Ok(s.into()),
        None => Err(failure()),
    }
}
fn pattern_substitute(line: &[u8], old: &[u8], new: &[u8], global: bool) -> Result<Vec<u8>> {
    use crate::pattern::{Flags, Pattern, Subject, chars};
    let start = old.starts_with(b"#");
    let old = old.strip_prefix(b"#").unwrap_or(old);
    let end = old.starts_with(b"%");
    let old = old.strip_prefix(b"%").unwrap_or(old);
    let failed = || "substitution failed".to_string();
    let pattern = Pattern::compile(old, false, Flags::search(true)).map_err(|_| failed())?;
    let units = chars(line);
    let subject = Subject::new(line);
    let mut out = Vec::new();
    let mut copied = 0;
    let mut matched = false;
    let mut i = 0;
    while i <= units.len() {
        if let Some(stop) = pattern.prefix_end(&units, i)
            && (!end || stop == units.len())
        {
            matched = true;
            out.extend(subject.slice(copied..i));
            out.extend(new);
            if out.len() as u64 > zeta_parse::MAX_SOURCE_BYTES {
                return Err(failed());
            }
            copied = stop;
            if !global || start || stop == units.len() {
                break;
            }
            i = stop.max(i + 1);
        } else if start {
            break;
        } else {
            i += 1;
        }
    }
    if !matched {
        return Err(failed());
    }
    out.extend(subject.slice(copied..units.len()));
    Ok(out)
}

#[derive(Default)]
struct Modifiers {
    print: bool,
    sub: Option<Substitution>,
    force_pattern: bool,
    subst_pattern: bool,
}
impl Modifiers {
    fn replace(
        &mut self,
        input: &mut Input,
        value: &[u8],
        delimiter: u8,
        global: bool,
        search: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let mut old = input.field(delimiter);
        let new = input.field(delimiter);
        if old.is_empty() {
            old = search
                .or_else(|| self.sub.as_ref().map(|s| s.0.as_slice()))
                .ok_or("no previous substitution")?
                .to_vec();
        }
        self.sub = Some((old, new));
        let suffix = input.0.starts_with(b":G");
        if suffix {
            input.0 = &input.0[2..];
        }
        self.repeat(value, global || suffix)
    }
    fn repeat(&self, value: &[u8], global: bool) -> Result<Vec<u8>> {
        let sub = self.sub.as_ref().ok_or("no previous substitution")?;
        if self.force_pattern || self.subst_pattern {
            pattern_substitute(value, &sub.0, &sub.1, global)
        } else {
            substitute(value, sub, global)
        }
    }
    fn apply(
        &mut self,
        mut value: Vec<u8>,
        input: &mut Input,
        cwd: &Path,
        search: &mut Search,
    ) -> Result<Vec<u8>> {
        // A substring search replaces the left side of a previous substitution
        // but preserves its replacement text for :&.
        if let Some((old, _)) = &mut self.sub
            && let Some(needle) = search.needle.take()
        {
            *old = needle.to_vec();
        }
        while input.eat(b':') {
            let global = input.eat(b'g');
            if global && !matches!(input.peek(), Some(b's' | b'S' | b'&')) {
                return Err("'s' or '&' modifier expected after 'g'".into());
            }
            let op = input.next().ok_or("illegal modifier: \\n")?;
            match op {
                b'p' => self.print = true,
                b'q' | b'x' => value = quote(&value, op == b'x'),
                b'Q' => value = crate::expansion::unquote(&value, false).map_err(|e| e.message)?,
                b'u' | b'l' => {
                    let mut converted = Vec::with_capacity(value.len());
                    for chunk in value.utf8_chunks() {
                        let text = if op == b'u' {
                            chunk.valid().to_uppercase()
                        } else {
                            chunk.valid().to_lowercase()
                        };
                        converted.extend(text.as_bytes());
                        converted.extend(chunk.invalid());
                    }
                    value = converted;
                }
                b'h' | b't' | b'r' | b'e' => {
                    let count = if matches!(op, b'h' | b't') {
                        input.number().unwrap_or(0)
                    } else {
                        0
                    };
                    value = path_parts(value, op, count)?;
                }
                b'a' | b'A' | b'P' => {
                    value =
                        crate::modifiers::absolute_path(cwd, &value, op).map_err(|e| e.message)?;
                }
                b'c' => {
                    let name = crate::word::native(&value).map_err(|e| e.message)?;
                    let path = crate::platform::find_executable(
                        name,
                        cwd,
                        &crate::platform::Environment::inherited(),
                    )
                    .ok_or("modifier failed: c")?;
                    value = crate::word::directory_bytes(&path);
                }
                b's' | b'S' => {
                    self.force_pattern = op == b'S';
                    let delimiter = input.next().unwrap_or(b'\n');
                    value = self.replace(
                        input,
                        &value,
                        delimiter,
                        global,
                        search.needle.take().as_deref(),
                    )?;
                }
                b'&' => value = self.repeat(&value, global)?,
                _ => return Err(format!("illegal modifier: {}", char::from(op))),
            }
        }
        Ok(value)
    }
}

// The word selected by % outlives the search text used by :s//.../.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Search {
    matched: Option<(usize, usize)>,
    needle: Option<Arc<[u8]>>,
}

struct References {
    default: Option<usize>,
    search: Search,
}

impl History {
    fn event(&self, input: &mut Input, refs: &mut References, prefix: &[u8]) -> Result<Vec<u8>> {
        let current = self.number.saturating_add(1);
        let local = || self.entries.iter().rev().filter(|e| !e.foreign);
        let mut explicit = true;
        let mut searched = None;
        let number = if input.eat(b'#') {
            current
        } else if input.eat(b'!') {
            local().next().map_or(0, |e| e.number)
        } else if input.eat(b'?') {
            explicit = false;
            let needle = input.take(|c| c != b'?' && c != b'\n');
            input.eat(b'?');
            let (entry, pos) = local()
                .find_map(|e| {
                    let pos = if needle.is_empty() {
                        0
                    } else {
                        e.command.windows(needle.len()).position(|s| s == needle)?
                    };
                    Some((e, pos))
                })
                .ok_or_else(|| format!("no such event: {}", String::from_utf8_lossy(needle)))?;
            let ranges = word_ranges(entry);
            refs.search.matched = ranges
                .partition_point(|r| r.start <= pos)
                .checked_sub(1)
                .map(|i| (entry.number, i));
            refs.search.needle = Some(needle.into());
            searched = Some(ranges);
            entry.number
        } else if input.peek().is_some_and(|c| b":^$*%".contains(&c)) {
            explicit = !matches!(input.peek(), Some(b':' | b'%'));
            if input.0.starts_with(b"%") || input.0.starts_with(b":%") {
                refs.search
                    .matched
                    .map(|(number, _)| number)
                    .or(refs.default)
            } else if self.junkie {
                // CSH_JUNKIE_HISTORY: always the previous event.
                local().next().map(|e| e.number)
            } else {
                refs.default
            }
            .unwrap_or(0)
        } else {
            let before = input.0;
            let relative = input.eat(b'-');
            let n = input.number();
            if let Some(n) = n.filter(|&n| n > 0) {
                if relative {
                    local().nth(n - 1).map_or(0, |e| e.number)
                } else {
                    n
                }
            } else {
                if !relative && n.is_none() {
                    input.take(|c| !c.is_ascii_whitespace() && !b":^$*%;}'\"\x60-".contains(&c));
                }
                let name = &before[..before.len() - input.0.len()];
                local()
                    .find(|e| e.command.starts_with(name))
                    .ok_or_else(|| format!("event not found: {}", String::from_utf8_lossy(name)))?
                    .number
            }
        };
        refs.default = Some(number);
        let matched = if explicit {
            if refs.search.matched.is_some() && input.0.starts_with(b":%") {
                return Err("ambiguous history reference".into());
            }
            Err("Ambiguous history reference")
        } else {
            refs.search
                .matched
                .map(|(_, i)| i)
                .ok_or("% with no previous word matched")
        };
        if number == current {
            return selection(prefix, &words(prefix), input, matched);
        }
        let entry = self
            .get(number)
            .ok_or_else(|| format!("no such event: {number}"))?;
        let ranges = searched.unwrap_or_else(|| word_ranges(entry));
        selection(&entry.command, &ranges, input, matched)
    }
    /// Expand a complete interactive input event without adding it to the list.
    pub fn expand(&mut self, line: &[u8], verify: bool, cwd: &Path) -> Result<Expansion> {
        self.expand_input(line, verify, cwd, false, &mut Vec::new())
            .map_err(|failure| {
                let message = failure.message;
                message.unwrap_or_else(|| "no previous substitution".into())
            })
    }
    /// After a failure `out` has the text around the event that failed: it goes
    /// on as written, up to its newline, without the character that ended the
    /// name of a missing event. That can be the newline itself.
    pub(crate) fn expand_input(
        &mut self,
        line: &[u8],
        verify: bool,
        cwd: &Path,
        comments: bool,
        out: &mut Vec<u8>,
    ) -> std::result::Result<Expansion, Failure> {
        let mut input = Input(line);
        let result = self.expand_text(line, &mut input, verify, cwd, comments, out);
        result.map_err(|message| {
            let words = out.split(u8::is_ascii_whitespace);
            let kept = words.filter(|word| !word.is_empty()).count() >= 2;
            let missing = message.as_ref().is_some_and(|message| {
                message.starts_with("event not found: ") || message.starts_with("no such event: ")
            });
            if let Some(rest) = input.0.get(usize::from(missing)..) {
                out.extend_from_slice(rest);
                out.push(b'\n');
            }
            Failure { message, kept }
        })
    }
    fn expand_text<'l>(
        &mut self,
        line: &'l [u8],
        input: &mut Input<'l>,
        verify: bool,
        cwd: &Path,
        comments: bool,
        out: &mut Vec<u8>,
    ) -> std::result::Result<Expansion, Option<String>> {
        let mut literal =
            if line.windows(2).any(|s| s == b"<<") || comments && line.contains(&b'#') {
                zeta_parse::history_tokens(&zeta_parse::decode_source(line), comments).literal
            } else {
                vec![]
            }
            .into_iter()
            .peekable();
        out.extend_from_slice(input.take(|b| b == b' '));
        let mut changed = false;
        // File cursors are keyed by canonical paths. The empty path identifies
        // the in-memory list, so fc -p and cloned histories keep independent
        // search positions even when they share a HISTFILE.
        let previous = match self.tails.get(Path::new("")) {
            Some(Cursor::Search(search)) => search,
            _ => &Search::default(),
        };
        let mut refs = References {
            default: self
                .entries
                .iter()
                .rev()
                .find(|e| !e.foreign)
                .map(|e| e.number),
            search: previous.clone(),
        };
        let mut modifiers = Modifiers {
            sub: self.substitution.clone(),
            force_pattern: self.substitution_pattern,
            subst_pattern: self.settings.subst_pattern,
            print: false,
        };
        if input.eat(b'^') {
            let e = refs
                .default
                .and_then(|n| self.get(n))
                .ok_or_else(|| "no such event: 0".to_owned())?;
            if input.peek().is_none_or(|b| b == b'^')
                && refs.search.needle.is_none()
                && modifiers.sub.is_none()
            {
                return Err(None);
            }
            modifiers.force_pattern = false;
            let value = modifiers.replace(
                input,
                &e.command,
                b'^',
                false,
                refs.search.needle.take().as_deref(),
            )?;
            out.extend(modifiers.apply(value, input, cwd, &mut refs.search)?);
            changed = true;
        }
        let mut quote_mode = 0;
        let mut ansi = false;
        let mut parentheses = Vec::new();
        while !input.0.is_empty() {
            let at = line.len() - input.0.len();
            while literal.peek().is_some_and(|r| r.end <= at) {
                literal.next();
            }
            if let Some(range) = literal.peek()
                && range.contains(&at)
            {
                out.extend_from_slice(&line[at..range.end]);
                input.0 = &line[range.end..];
                continue;
            }
            let b = input.next().unwrap();
            if b == b'$' && quote_mode != b'\'' && input.eat(b'(') {
                parentheses.push(quote_mode);
                quote_mode = 0;
                out.extend_from_slice(b"$(");
                continue;
            }
            if quote_mode == 0 && !parentheses.is_empty() {
                if b == b'(' {
                    parentheses.push(0);
                }
                if b == b')' {
                    quote_mode = parentheses.pop().unwrap();
                    out.push(b);
                    continue;
                }
            }
            if b == b'$' && quote_mode == 0 && input.eat(b'\'') {
                ansi = true;
                quote_mode = b'\'';
                out.extend_from_slice(b"$'");
                continue;
            }
            if b == b'\\' && (quote_mode != b'\'' || ansi) {
                if !(quote_mode == b'"' && input.peek() == Some(b'!')) {
                    out.push(b);
                }
                out.extend(input.next());
                continue;
            }
            if matches!(b, b'\'' | b'"') && (quote_mode == 0 || quote_mode == b) {
                ansi = false;
                quote_mode = if quote_mode == 0 { b } else { 0 };
                out.push(b);
                continue;
            }
            if b == b'!' && quote_mode != b'\'' && input.eat(b'"') {
                // !" disables history expansion for the remainder of this input.
                out.extend_from_slice(input.0);
                break;
            }
            if b != b'!'
                || quote_mode == b'\''
                || input
                    .peek()
                    .is_none_or(|c| c.is_ascii_whitespace() || b"=(;'\"}\x60".contains(&c))
            {
                out.push(b);
                continue;
            }
            let braces = input.eat(b'{');
            let value = self.event(input, &mut refs, out)?;
            let value = modifiers.apply(value, input, cwd, &mut refs.search)?;
            if braces && !input.eat(b'}') {
                return Err(Some("'}' expected".into()));
            }
            out.extend(value);
            changed = true;
        }
        if &refs.search != previous {
            self.tails
                .insert(PathBuf::new(), Cursor::Search(refs.search));
        }
        self.substitution = modifiers.sub;
        self.substitution_pattern = modifiers.force_pattern;
        Ok(Expansion {
            line: std::mem::take(out),
            changed,
            action: if changed && verify {
                Action::Recall
            } else if modifiers.print {
                Action::Print
            } else {
                Action::Execute
            },
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn events_words_and_modifiers() {
        let mut h = History::default();
        h.record(b"echo aa bb.cc '/two words' dir/a.c", 0);
        h.record(b"echo second", 0);
        for (input, want) in [
            (
                &b"!! !1:0 !-2:^ !?bb?:2:r !echo:$"[..],
                &b"echo second echo aa bb second"[..],
            ),
            (b"!1:1-2 !1:$:h !1:$:t:e", b"aa bb.cc dir c"),
            (b"echo hi !#1", b"echo hi hi"),
            (b"!1:1:gs/a/x/ !1:1:&", b"xx xa"),
            (b"^second^third", b"echo third"),
            (b"'!!' \"!!\" \\!", b"'!!' \"echo second\" \\!"),
            (b"!1:1-2:q", b"'aa' 'bb.cc'"),
            (b"!1:3:x", b"''\\''/two' 'words'\\'''"),
        ] {
            assert_eq!(h.expand(input, false, Path::new(".")).unwrap().line, want);
        }
        assert_eq!(
            h.expand(b"!!:p", false, Path::new(".")).unwrap().action,
            Action::Print
        );
        assert_eq!(
            h.expand(b"!!", true, Path::new(".")).unwrap().action,
            Action::Recall
        );
        assert!(h.expand(b"!999", false, Path::new(".")).is_err());
        h.record(b"echo one|print two", 0);
        assert_eq!(
            h.expand(b"!:$ !:2 !:*", false, Path::new("."))
                .unwrap()
                .line,
            b"two | one|print two"
        );
        assert!(h.expand(b"!!:999", false, Path::new(".")).is_err());
    }
}

#[cfg(test)]
#[path = "../tests/history_differential.rs"]
mod history_differential;
