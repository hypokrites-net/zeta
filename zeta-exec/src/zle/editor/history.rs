// Modelled on Src/Zle/zle_hist.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::*;

pub(in crate::zle) enum SearchKey {
    Text(String),
    /// Take back what the last key did, or with `word` the last that typed.
    Delete {
        word: bool,
    },
    /// The key of a search in this direction.
    Go {
        forward: bool,
    },
    /// Once more in the direction the search began with, or the other one.
    Repeat {
        reverse: bool,
    },
}

/// The state of an incremental search before a key.
#[derive(Clone)]
pub(super) struct Spot {
    at: usize,
    again: (usize, usize),
    query: String,
    forward: bool,
    failed: bool,
    matched: Option<Range<usize>>,
    line: Line,
}

/// What an incremental search looks for.
struct Needle {
    anchored: bool,
    text: Vec<char>,
    pattern: Option<crate::pattern::Pattern>,
    sensitive: bool,
}

impl Needle {
    fn new(s: &Search) -> Result<Self> {
        let text = s.query.strip_prefix('^');
        let anchored = text.is_some();
        let text = text.unwrap_or(&s.query);
        let flags = crate::pattern::Flags::search(s.sensitive);
        let pattern = s
            .pattern
            .then(|| crate::pattern::Pattern::compile(text.as_bytes(), s.extended_glob, flags));
        Ok(Self {
            anchored,
            text: text.chars().collect(),
            pattern: pattern.transpose()?,
            sensitive: s.sensitive,
        })
    }
    /// The next match in a line, from a place in it or from its near end.
    fn find(
        &self,
        line: &[char],
        from: Option<usize>,
        skip: bool,
        forward: bool,
    ) -> Option<Range<usize>> {
        let skip = skip && from.is_some();
        if self.anchored {
            if skip {
                return None;
            }
            return self.at(line, &self.units(line), 0);
        }
        let units = self.units(line);
        let from = from.unwrap_or(if forward { 0 } else { line.len() });
        if self.pattern.is_some() {
            // Matches do not overlap: the first one takes what it can.
            let mut matches = Vec::new();
            let mut at = 0;
            while at < line.len() {
                if let Some(range) = self.at(line, &units, at) {
                    at = range.end.max(at + 1);
                    matches.push(range);
                } else {
                    at += 1;
                }
            }
            return if forward {
                let from = from + usize::from(skip);
                matches.into_iter().find(|r| r.start >= from)
            } else {
                let from = from.checked_sub(usize::from(skip))?;
                matches.into_iter().rev().find(|r| r.start <= from)
            };
        }
        if forward {
            let from = from + usize::from(skip);
            (from..line.len()).find_map(|i| self.at(line, &units, i))
        } else {
            let from = from.checked_sub(usize::from(skip))?;
            (0..=from).rev().find_map(|i| self.at(line, &units, i))
        }
    }
    fn units(&self, line: &[char]) -> Vec<crate::pattern::Unit> {
        let units = line.iter().copied().map(crate::pattern::Unit::Scalar);
        self.pattern.as_ref().map_or(vec![], |_| units.collect())
    }
    fn at(&self, line: &[char], units: &[crate::pattern::Unit], i: usize) -> Option<Range<usize>> {
        if let Some(pattern) = &self.pattern {
            return pattern.prefix_end(units, i).map(|end| i..end);
        }
        let end = i + self.text.len();
        let part = line.get(i..end)?;
        // A lower-case letter stands for both, if all of the text does.
        let lower = |(a, b): (&char, &char)| a.to_lowercase().eq([*b]);
        (part == self.text || !self.sensitive && part.iter().zip(&self.text).all(lower))
            .then_some(i..end)
    }
}

/// Whether a newer event has the same text (HIST_DUP).
fn repeated(h: &History, event: usize) -> bool {
    let entries = h.entries();
    let next = entries.partition_point(|e| e.number <= event);
    h.get(event)
        .is_some_and(|e| entries[next..].iter().any(|n| n.command == e.command))
}

impl Editor {
    /// Show `next`, a line of the history, as zle_setline does: the cursor
    /// goes to its end, and the user's hook runs before the widget goes on.
    fn set_line(&mut self, mut next: Line, hook: &mut Hook) {
        let base = self.base.take();
        let based = base.is_some();
        if let Some(base) = base {
            self.remember(base);
        }
        next.cursor = next.text.len();
        next.mark = self.line.mark.min(next.text.len());
        let old = std::mem::replace(&mut self.line, next);
        self.drafts.insert(old.event, old);
        self.insert_start = 0;
        self.clamp_vi();
        hook(self, "zle-history-line-set", None);
        // What the hook did to the line is no change that undo knows.
        self.base = based.then(|| self.line.clone());
    }
    /// Set the cursor and the mark, in what the user's hook left of the line.
    fn go_to(&mut self, cursor: usize, mark: usize) {
        let len = self.line.text.len();
        (self.line.cursor, self.line.mark) = (cursor.min(len), mark.min(len));
    }
    /// The line of an event as the user left it.
    fn event_line(&self, h: &History, event: usize) -> Option<Line> {
        if event == self.line.event {
            return Some(self.line.clone());
        }
        self.drafts.get(&event).cloned().or_else(|| {
            h.get(event)
                .map(|e| Line::new(&String::from_utf8_lossy(&e.command), event))
        })
    }
    pub(in crate::zle) fn visit(&mut self, h: &History, event: usize, hook: &mut Hook) -> bool {
        let Some(next) = self.event_line(h, event) else {
            return false;
        };
        self.set_line(next, hook);
        true
    }
    /// The event before or after another one. The line that is being typed is
    /// the last.
    fn neighbour(&self, h: &History, event: usize, forward: bool) -> Option<usize> {
        let entries = h.entries();
        let own = |e: &&crate::history::Entry| !self.memory.local_history || !e.foreign;
        if forward {
            let next = entries.partition_point(|e| e.number <= event);
            let next = entries[next..].iter().find(own).map(|e| e.number);
            next.or_else(|| (event < self.current).then_some(self.current))
        } else {
            let before = entries.partition_point(|e| e.number < event);
            entries[..before].iter().rev().find(own).map(|e| e.number)
        }
    }
    /// `count` events back or forward at once, as zle_goto_hist moves. From
    /// there HIST_IGNORE_DUPS passes over events equal to the line. False when
    /// only such events are left and HIST_BEEP is set; `None` when there are
    /// not as many events.
    pub(super) fn step(
        &mut self,
        h: &History,
        forward: bool,
        count: usize,
        hook: &mut Hook,
    ) -> Option<bool> {
        let mut at = self.line.event;
        for _ in 0..count {
            at = self.neighbour(h, at, forward)?;
        }
        while h.settings.ignore_dups
            && self
                .event_line(h, at)
                .is_some_and(|l| l.text == self.line.text)
        {
            let Some(next) = self.neighbour(h, at, forward) else {
                return Some(!h.beep);
            };
            at = next;
        }
        Some(self.visit(h, at, hook))
    }
    /// The `count`th event in this direction whose text `wanted` accepts, and
    /// which is another text than the line where `differs` asks for that.
    fn find_event(
        &self,
        h: &History,
        forward: bool,
        count: usize,
        differs: bool,
        wanted: impl Fn(&[u8], usize) -> bool,
    ) -> Option<usize> {
        let line = self.text();
        let mut at = self.line.event;
        let mut left = count.max(1);
        loop {
            at = self.neighbour(h, at, forward)?;
            let draft = self.drafts.get(&at);
            let draft = draft.map(|line| line.text.iter().collect::<String>());
            let text = match &draft {
                Some(text) => text.as_bytes(),
                None => &h.get(at)?.command,
            };
            if wanted(text, at)
                && !(differs && text == line.as_bytes())
                && !(h.settings.find_no_dups && repeated(h, at))
            {
                left -= 1;
                if left == 0 {
                    return Some(at);
                }
            }
        }
    }
    /// Go to the `count`th event that begins with `prefix` and is longer.
    pub(super) fn history(
        &mut self,
        h: &History,
        forward: bool,
        count: usize,
        prefix: &str,
        differs: bool,
        hook: &mut Hook,
    ) -> bool {
        let found = self.find_event(h, forward, count, differs, |text, event| {
            text.starts_with(prefix.as_bytes())
                && (text.len() > prefix.len() || event == self.current)
        });
        found.is_some_and(|event| self.visit(h, event, hook))
    }
    /// Begin a search that the next keys go on with. `keep` is the number of
    /// waiting keys behind those that a widget gave as an argument.
    pub(super) fn begin_search(&mut self, search: Search, hook: &mut Hook) {
        self.search = Some(search);
        self.select_keymap("main", hook);
    }
    /// A key of an incremental search. False if the bell is to ring.
    pub(in crate::zle) fn search_key(
        &mut self,
        key: SearchKey,
        h: &History,
        hook: &mut Hook,
    ) -> bool {
        let line = self.line.clone();
        let s = self.search.as_mut().unwrap();
        let spot = Spot {
            at: s.at,
            again: s.again,
            query: s.query.clone(),
            forward: s.forward,
            failed: s.failed,
            matched: s.matched.clone(),
            line,
        };
        let mut skip = false;
        match key {
            SearchKey::Text(text) => {
                s.query.push_str(&text);
                s.compiled = false;
                s.spots.push(spot);
            }
            SearchKey::Delete { word } => {
                let length = s.query.len();
                let deleted = !s.spots.is_empty();
                while let Some(spot) = s.spots.pop() {
                    s.at = spot.at;
                    s.again = spot.again;
                    s.query = spot.query;
                    s.forward = spot.forward;
                    s.failed = spot.failed;
                    s.matched = spot.matched;
                    self.line = spot.line;
                    if !word || s.query.len() != length {
                        break;
                    }
                }
                s.compiled = false;
                if s.query.is_empty() {
                    s.spots.clear();
                    s.failed = false;
                }
                let line = self.line.clone();
                self.set_line(line.clone(), hook);
                self.go_to(line.cursor, line.mark);
                if self.search.as_ref().unwrap().query == "^" {
                    self.line.cursor = 0;
                }
                return deleted;
            }
            SearchKey::Go { forward } => {
                s.again = (self.line.event, s.at);
                s.spots.push(spot);
                skip = s.forward == forward;
                s.forward = forward;
            }
            SearchKey::Repeat { reverse } => {
                s.again = (self.line.event, s.at);
                s.spots.push(spot);
                skip = true;
                s.forward = s.original_direction != reverse;
            }
        }
        if s.query.is_empty() && s.forward == s.original_direction {
            s.query.clone_from(&self.memory.last_search);
        }
        self.search(h, skip, hook)
    }
    /// Go to the next match from the place of the last one, or with `skip`
    /// from behind it. False if the bell is to ring.
    fn search(&mut self, h: &History, mut skip: bool, hook: &mut Hook) -> bool {
        let s = self.search.as_mut().unwrap();
        if s.query.is_empty() || s.query == "^" {
            if s.query.is_empty() {
                s.spots.clear();
            } else {
                self.line.cursor = 0;
            }
            s.failed = false;
            s.matched = None;
            return true;
        }
        let (mut event, mut from) = (self.line.event, Some(s.at));
        let fresh = s.pattern && !s.compiled;
        if fresh {
            // Another pattern can match before the place of the last match.
            event = s.again.0;
            from = Some(s.again.1);
            skip = false;
        }
        let Ok(needle) = Needle::new(s) else {
            return std::mem::replace(&mut s.failed, true);
        };
        s.compiled = true;
        let forward = s.forward;
        let shown = self.line.text.clone();
        let mut next = self.event_line(h, event);
        let mut repeats = false;
        let found = loop {
            let Some(line) = next else { break None };
            if !repeats && let Some(range) = needle.find(&line.text, from, skip, forward) {
                break Some((line, range));
            }
            let Some(at) = self.neighbour(h, event, forward) else {
                break None;
            };
            event = at;
            from = None;
            next = self.event_line(h, at);
            repeats = !fresh
                && if h.settings.find_no_dups {
                    repeated(h, at)
                } else {
                    next.as_ref().is_some_and(|line| line.text == shown)
                };
        };
        let Some((line, range)) = found else {
            let s = self.search.as_mut().unwrap();
            // Failing twice for one text is taken back at once.
            if let Some(last) = s.spots.last()
                && last.failed
                && last.query.len() == s.query.len()
            {
                s.spots.pop();
            }
            return std::mem::replace(&mut s.failed, true);
        };
        self.set_line(line, hook);
        let cursor = if forward { range.end } else { range.start };
        self.go_to(cursor, self.line.mark);
        self.memory.match_span = range.clone();
        let s = self.search.as_mut().unwrap();
        s.at = range.start;
        s.matched = Some(range);
        s.failed = false;
        true
    }
    /// The search is over. Without `accept` the line it began on comes back.
    pub(in crate::zle) fn end_search(&mut self, accept: bool, hook: &mut Hook) {
        let s = self.search.as_mut().unwrap();
        s.over = true;
        if accept {
            if !s.query.is_empty() {
                self.memory.last_search.clone_from(&s.query);
            }
            return;
        }
        self.memory.last_aborted.clone_from(&s.query);
        let origin = s.origin.clone();
        self.set_line(origin.clone(), hook);
        self.go_to(origin.cursor, origin.mark);
    }
    /// Search for what was typed after `/` or `?`, or once more for the last.
    pub(in crate::zle) fn finish_vi_search(
        &mut self,
        h: &History,
        query: String,
        forward: bool,
        hook: &mut Hook,
    ) -> bool {
        let last = self.memory.vi_search.take().unwrap_or_default().0;
        let query = if query.is_empty() { last } else { query };
        self.memory.vi_search = (!query.is_empty()).then_some((query, forward));
        self.vi_search(h, false, hook)
    }
    pub(super) fn vi_search(&mut self, h: &History, reverse: bool, hook: &mut Hook) -> bool {
        let Some((query, forward)) = &self.memory.vi_search else {
            return false;
        };
        let needle = query.strip_prefix('^').unwrap_or(query).as_bytes();
        let found = self.find_event(h, *forward != reverse, self.count(), true, |text, _| {
            if query.starts_with('^') {
                text.starts_with(needle)
            } else {
                needle.is_empty() || text.windows(needle.len()).any(|part| part == needle)
            }
        });
        found.is_some_and(|event| self.visit(h, event, hook))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (History, Editor) {
        let mut h = History::default();
        h.record(b"alpha one", 0);
        h.record(b"beta two", 0);
        h.record(b"alpha three", 0);
        (
            h,
            Editor::new("draft", "", 4, Memory::default(), false, false),
        )
    }

    fn begin(e: &mut Editor, forward: bool) {
        let search = Search {
            origin: e.line.clone(),
            forward,
            original_direction: forward,
            again: (e.line.event, 0),
            ..Default::default()
        };
        e.begin_search(search, &mut |_, _, _| {});
    }

    #[test]
    fn navigation_preserves_drafts_and_handles_missing_events() {
        let (h, mut e) = setup();
        let no = &mut |_: &mut Editor, _: &str, _: Option<&str>| {};
        assert!(e.visit(&h, 4, no));
        assert!(!e.visit(&h, 99, no));
        assert!(e.history(&h, false, 1, "alpha", true, no));
        assert_eq!(e.text(), "alpha three");
        e.line = Line::new("edited", 3);
        assert!(e.history(&h, false, 1, "alpha", true, no));
        assert_eq!(e.text(), "alpha one");
        assert!(!e.history(&h, false, 1, "alpha", true, no));
        assert!(!e.history(&h, true, 1, "alpha", true, no));
        assert!(e.history(&h, true, 1, "edit", true, no));
        assert_eq!(e.text(), "edited");
        assert!(e.visit(&h, 4, no));
        assert_eq!(e.text(), "draft");
        assert!(!e.history(&History::default(), false, 1, "", true, no));
    }

    #[test]
    fn a_count_beyond_the_history_moves_nothing() {
        let (h, mut e) = setup();
        let mut calls = 0;
        let hook = &mut |_: &mut Editor, _: &str, _: Option<&str>| calls += 1;
        assert_eq!(e.step(&h, false, 4, hook), None);
        assert_eq!(e.text(), "draft");
        assert_eq!(e.step(&h, false, 3, hook), Some(true));
        assert_eq!(e.text(), "alpha one");
        assert_eq!(calls, 1);
    }

    #[test]
    fn incremental_search_repeats_and_takes_keys_back() {
        let (h, mut e) = setup();
        let no = &mut |_: &mut Editor, _: &str, _: Option<&str>| {};
        begin(&mut e, false);
        assert!(e.search_key(SearchKey::Text("alpha".into()), &h, no));
        assert_eq!(e.text(), "alpha three");
        let back = || SearchKey::Go { forward: false };
        assert!(e.search_key(back(), &h, no));
        assert_eq!(e.text(), "alpha one");
        assert!(!e.search_key(back(), &h, no));
        assert!(e.search.as_ref().unwrap().failed);
        assert!(e.search_key(SearchKey::Delete { word: false }, &h, no));
        assert!(e.search_key(SearchKey::Delete { word: false }, &h, no));
        assert_eq!(e.text(), "alpha three");
        assert!(!e.search_key(SearchKey::Text("^two".into()), &h, no));
        assert!(e.search_key(SearchKey::Delete { word: false }, &h, no));
        assert!(e.search_key(SearchKey::Delete { word: false }, &h, no));
        assert!(!e.search_key(SearchKey::Delete { word: false }, &h, no));
        assert_eq!(e.text(), "draft");
        assert!(!e.search.as_ref().unwrap().failed);
    }

    #[test]
    fn vi_search_remembers_query_and_respects_direction() {
        let (h, mut e) = setup();
        let no = &mut |_: &mut Editor, _: &str, _: Option<&str>| {};
        assert!(!e.vi_search(&h, false, no));
        assert!(e.finish_vi_search(&h, "^alpha".into(), false, no));
        assert_eq!(e.text(), "alpha three");
        assert!(e.vi_search(&h, false, no));
        assert_eq!(e.text(), "alpha one");
        assert!(!e.vi_search(&h, false, no));
        assert!(e.vi_search(&h, true, no));
        assert_eq!(e.text(), "alpha three");
    }
}
