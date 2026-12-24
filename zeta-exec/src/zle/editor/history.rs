// Modelled on Src/Zle/zle_hist.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::*;

impl Editor {
    pub(super) fn visit(&mut self, h: &History, event: usize) -> bool {
        if event == self.line.event {
            return true;
        }
        let next = self.drafts.get(&event).cloned().or_else(|| {
            h.get(event)
                .map(|e| Line::new(&String::from_utf8_lossy(&e.command), event))
        });
        if let Some(next) = next {
            let old = std::mem::replace(&mut self.line, next);
            self.drafts.insert(old.event, old);
            true
        } else {
            false
        }
    }
    /// One event back or forward, as zle_goto_hist moves: HIST_IGNORE_DUPS
    /// passes over events equal to the line. False when only such events are
    /// left and HIST_BEEP is set; `None` when there is no event at all.
    pub(super) fn step(&mut self, h: &History, forward: bool) -> Option<bool> {
        let dir = if forward {
            Direction::Forward
        } else {
            Direction::Backward
        };
        let line = self.text();
        let mut at = self.line.event;
        let mut skipped = false;
        loop {
            at = match h.search(Some(at), b"", dir) {
                Some(e) if self.memory.local_history && e.foreign => {
                    at = e.number;
                    continue;
                }
                Some(e) => e.number,
                None if forward && at != self.current => self.current,
                None => return skipped.then_some(!h.beep),
            };
            let same = h.settings.ignore_dups
                && match self.drafts.get(&at) {
                    Some(draft) => draft.text.iter().copied().eq(line.chars()),
                    None => h
                        .get(at)
                        .is_some_and(|e| String::from_utf8_lossy(&e.command) == line),
                };
            if !same {
                return Some(self.visit(h, at));
            }
            skipped = true;
        }
    }
    pub(super) fn history(&mut self, h: &History, forward: bool, prefix: Option<&str>) -> bool {
        let dir = if forward {
            Direction::Forward
        } else {
            Direction::Backward
        };
        let mut at = self.line.event;
        while let Some(e) = h.search(Some(at), prefix.unwrap_or("").as_bytes(), dir) {
            at = e.number;
            if self.memory.local_history && e.foreign {
                continue;
            }
            if prefix.is_none_or(|p| e.command.starts_with(p.as_bytes())) {
                return self.visit(h, at);
            }
        }
        forward && at != self.current && self.visit(h, self.current)
    }
    pub(in crate::zle) fn search(&mut self, h: &History, repeat: bool) -> bool {
        let s = self.search.as_ref().unwrap();
        if s.query.is_empty() && !repeat {
            self.line = s.origin.clone();
            self.search.as_mut().unwrap().failed = false;
            return true;
        }
        let (forward, query, origin) = (s.forward, s.query.clone(), s.origin.clone());
        let start = if repeat { self.line.clone() } else { origin };
        let anchored = query.starts_with('^');
        let needle: Vec<_> = query.strip_prefix('^').unwrap_or(&query).chars().collect();
        let same = |a: &char, b: &char| {
            a == b || !s.sensitive && !b.is_uppercase() && a.to_lowercase().eq(b.to_lowercase())
        };
        let pattern = if s.pattern {
            match crate::pattern::Pattern::compile(
                query.strip_prefix('^').unwrap_or(&query).as_bytes(),
                s.extended_glob,
                crate::pattern::Flags::search(s.sensitive),
            ) {
                Ok(p) => Some(p),
                Err(_) => {
                    self.search.as_mut().unwrap().failed = true;
                    return false;
                }
            }
        } else {
            None
        };
        let previous = s.matched.clone();
        let mut candidates: Vec<_> =
            h.entries()
                .iter()
                .filter(|e| !self.memory.local_history || !e.foreign)
                .map(|e| {
                    self.drafts.get(&e.number).cloned().unwrap_or_else(|| {
                        Line::new(&String::from_utf8_lossy(&e.command), e.number)
                    })
                })
                .collect();
        if let Some(draft) = self.drafts.get(&self.current) {
            candidates.push(draft.clone());
        } else {
            candidates.push(self.search.as_ref().unwrap().origin.clone());
        }
        if !forward {
            candidates.reverse();
        }
        let mut last_match = None;
        let mut seen = std::collections::HashSet::new();
        for mut line in candidates {
            let mut offsets = 0..=line.text.len();
            let units = pattern.as_ref().map(|_| {
                line.text
                    .iter()
                    .copied()
                    .map(crate::pattern::Unit::Scalar)
                    .collect::<Vec<_>>()
            });
            let find = |i: usize| {
                if anchored && i != 0 {
                    return None;
                }
                let end = if let (Some(p), Some(units)) = (&pattern, &units) {
                    p.prefix_end(units, i)?
                } else {
                    let tail = line.text.get(i..i + needle.len())?;
                    if !tail.iter().zip(&needle).all(|(a, b)| same(a, b)) {
                        return None;
                    }
                    i + needle.len()
                };
                Some(i..end)
            };
            let any = offsets.clone().any(|i| find(i).is_some());
            if !any {
                continue;
            }
            let duplicate = if h.settings.find_no_dups {
                !seen.insert(line.text.clone())
            } else {
                last_match.replace(line.text.clone()).as_ref() == Some(&line.text)
            };
            if duplicate {
                continue;
            }
            if forward && line.event < start.event || !forward && line.event > start.event {
                continue;
            }
            let matched = |i: usize| {
                let r = find(i)?;
                let valid = line.event != start.event
                    || if repeat && let Some(prev) = &previous {
                        if forward {
                            i > prev.start
                        } else {
                            i < prev.start
                        }
                    } else if forward {
                        i >= start.cursor
                    } else {
                        r.end <= start.cursor
                    };
                valid.then_some(r)
            };
            let found = if forward {
                offsets.find_map(matched)
            } else {
                offsets.rev().find_map(matched)
            };
            if let Some(range) = found {
                line.cursor = if forward { range.end } else { range.start };
                self.drafts
                    .entry(s.origin.event)
                    .or_insert_with(|| s.origin.clone());
                self.line = line;
                self.search.as_mut().unwrap().matched = Some(range);
                self.search.as_mut().unwrap().failed = false;
                return true;
            }
        }
        self.search.as_mut().unwrap().failed = true;
        false
    }
    pub(in crate::zle) fn finish_vi_search(&mut self, h: &History) -> bool {
        let search = self.search.take().unwrap();
        let query = if search.query.is_empty() {
            self.memory
                .vi_search
                .as_ref()
                .map(|(q, _)| q.clone())
                .unwrap_or_default()
        } else {
            search.query
        };
        self.memory.vi_search = Some((query, search.forward));
        self.vi_search(h, false)
    }
    pub(super) fn vi_search(&mut self, h: &History, reverse: bool) -> bool {
        let Some((query, forward)) = &self.memory.vi_search else {
            return false;
        };
        let forward = *forward != reverse;
        let dir = if forward {
            Direction::Forward
        } else {
            Direction::Backward
        };
        let anchored = query.starts_with('^');
        let q = query.strip_prefix('^').unwrap_or(query).as_bytes();
        let mut at = self.line.event;
        let mut n = self.count();
        while let Some(e) = h.search(Some(at), q, dir) {
            at = e.number;
            if self.memory.local_history && e.foreign {
                continue;
            }
            if !anchored || e.command.starts_with(q) {
                n = n.saturating_sub(1);
                if n == 0 {
                    let ok = self.visit(h, at);
                    self.clamp_vi();
                    return ok;
                }
            }
        }
        false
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

    fn begin(e: &mut Editor, query: &str, forward: bool) {
        e.search = Some(Search {
            origin: e.line.clone(),
            query: query.into(),
            forward,
            failed: false,
            vi: false,
            original_direction: forward,
            pattern: false,
            extended_glob: false,
            matched: None,
            sensitive: true,
        });
    }

    #[test]
    fn navigation_preserves_drafts_and_handles_missing_events() {
        let (h, mut e) = setup();
        assert!(e.visit(&h, 4));
        assert!(!e.visit(&h, 99));
        assert!(e.history(&h, false, Some("alpha")));
        assert_eq!(e.text(), "alpha three");
        e.line = Line::new("edited", 3);
        assert!(e.history(&h, false, Some("alpha")));
        assert_eq!(e.text(), "alpha one");
        assert!(!e.history(&h, false, Some("alpha")));
        assert!(e.history(&h, true, Some("alpha")));
        assert_eq!(e.text(), "edited");
        assert!(e.history(&h, true, Some("absent")));
        assert_eq!(e.text(), "draft");
        assert!(!e.history(&History::default(), false, None));
    }

    #[test]
    fn incremental_search_handles_repeat_anchor_and_empty_query() {
        let (h, mut e) = setup();
        begin(&mut e, "alpha", false);
        assert!(e.search(&h, false));
        assert_eq!(e.text(), "alpha three");
        assert!(e.search(&h, true));
        assert_eq!(e.text(), "alpha one");
        assert!(!e.search(&h, true));
        assert!(e.search.as_ref().unwrap().failed);
        begin(&mut e, "^two", false);
        assert!(!e.search(&h, false));
        begin(&mut e, "", false);
        assert!(e.search(&h, false));
        assert!(!e.search.as_ref().unwrap().failed);
    }

    #[test]
    fn vi_search_remembers_query_and_respects_direction() {
        let (h, mut e) = setup();
        assert!(!e.vi_search(&h, false));
        begin(&mut e, "^alpha", false);
        assert!(e.finish_vi_search(&h));
        assert_eq!(e.text(), "alpha three");
        assert!(e.vi_search(&h, false));
        assert_eq!(e.text(), "alpha one");
        assert!(!e.vi_search(&h, false));
        assert!(e.vi_search(&h, true));
        assert_eq!(e.text(), "alpha three");
    }
}
