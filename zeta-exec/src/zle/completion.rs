// Completion parameters, compadd and insertion follow Src/Zle/complete.c,
// compcore.c and compresult.c. Copyright (c) 1999 Sven Wischnowsky.
// See LICENSE.md.
use super::display::visible;
use super::editor::Line;
use super::listing::{
    Alignment, Candidate, Group, Listing, Matches, Pager, file_kind, target_kind,
};
use crate::*;
use std::ops::Range;
mod commands;
mod legacy;
pub(crate) use legacy::Control;

// Decline the whole request at the limit. A truncated list can look like a
// unique match and insert a different filename.
const SCAN_LIMIT: usize = 100_000;
const CANDIDATE_LIMIT: usize = 16_384;
const CANDIDATE_BYTES: usize = 4 << 20;
const MATCH_STATES: usize = 65_536;

fn retain_candidate(count: usize, remaining: &mut usize, size: usize) -> Option<()> {
    if count >= CANDIDATE_LIMIT {
        return None;
    }
    *remaining = remaining.checked_sub(size)?;
    Some(())
}

#[test]
fn completion_limits_names_bytes_and_reachable_boundaries() {
    let mut remaining = 8;
    assert!(retain_candidate(CANDIDATE_LIMIT, &mut remaining, 1).is_none());
    assert!(retain_candidate(0, &mut remaining, 8).is_some());
    assert!(retain_candidate(1, &mut remaining, 1).is_none());
    let matcher = Matchers {
        skip_left: true,
        ..Default::default()
    };
    assert!(matcher.match_path_with_limit("a", "aaaa", 3).is_none());
    assert!(matcher.match_path_with_limit("a", "aaaa", 4).is_some());
}

#[test]
fn listings_and_menus_show_controls_without_changing_candidates() {
    let name = "a\x1b[2J\x07\n";
    let candidate = Candidate {
        alignment: None,
        word: name.into(),
        display: name.into(),
        quoted_display: None,
        quoted: false,
        ignored_suffix: String::new(),
        explicit_display: false,
        kind: "fi",
        target_kind: "fi",
        hidden: false,
        line: false,
        add_space: true,
        auto_slash: false,
    };
    let mut matches = Matches::default();
    matches.add(Group {
        entries: vec![candidate],
        ..Default::default()
    });
    let (values, listing) = matches.finish(80, true, true, Some("fi=32"), &Default::default());
    let listing = listing.text;
    assert!(listing.starts_with("\x1b[32ma\\u{1b}[2J"));
    let menu = Menu {
        endings: Endings {
            remove_slash: true,
            parameter_keys: true,
            removable: true,
        },
        values,
        index: 0,
        original: None,
        pending: false,
        replay: None,
        deferred_list: false,
        held: None,
        range: 0..0,
        line: vec![],
        cursor: 0,
    };
    assert_eq!(menu.values[0].word, name);
    for text in [menu.listing(), listing] {
        assert!(!text.contains("\x1b[2J"));
        assert!(!text.contains(['\n', '\x07']));
    }
}

pub(super) fn widget(w: &str) -> bool {
    matches!(
        w,
        "complete-word"
            | "expand-or-complete"
            | "expand-or-complete-prefix"
            | "menu-complete"
            | "menu-expand-or-complete"
            | "reverse-menu-complete"
            | "list-choices"
            | "delete-char-or-list"
            | "menu-select"
    )
}
/// The end of a completed word that the next key may take back, as
/// makesuffix and makeparamsuffix (Src/Zle/zle_misc.c) arrange.
#[derive(Clone)]
pub(super) struct Suffix {
    /// Where the suffix ends.
    end: usize,
    text: char,
    /// AUTO_PARAM_KEYS: the word names a parameter, in braces or not.
    parameter: Option<bool>,
    /// The suffix goes before a space or the end of a command.
    removable: bool,
}
impl Suffix {
    /// How much of the suffix the typed character removes.
    fn removed_by(&self, c: char) -> usize {
        match self.parameter {
            Some(true) if ":[#%?-+=".contains(c) => return 2,
            Some(false) if ":[".contains(c) => return 1,
            _ => {}
        }
        usize::from(self.removable && (" \t\n;&|".contains(c) || self.text == '/' && c == '/'))
    }
}

/// How the options shape the end of an inserted match.
#[derive(Clone, Copy)]
struct Endings {
    remove_slash: bool,
    parameter_keys: bool,
    /// False while a menu runs from inside a word: its matches keep their
    /// suffix unless ALWAYS_TO_END is set.
    removable: bool,
}
impl Endings {
    /// The suffix of `candidate`, whose text ends at `end`.
    fn suffix(self, candidate: &Candidate, space: bool, end: usize) -> Option<Suffix> {
        let text = if space {
            ' '
        } else if candidate.auto_slash {
            '/'
        } else {
            return None;
        };
        let name = candidate.word.as_str();
        let parameter =
            (self.parameter_keys && parameter_word(name).is_some()).then(|| name.starts_with("${"));
        Some(Suffix {
            end,
            text,
            parameter,
            removable: self.removable && (text == ' ' || self.remove_slash),
        })
    }
}

/// The name in `$name`, `${name` or `${name}`, with or without a slash.
fn parameter_word(word: &str) -> Option<&str> {
    let word = word.strip_suffix('/').unwrap_or(word);
    let name = match word.strip_prefix("${") {
        Some(name) => name.strip_suffix('}').unwrap_or(name),
        None => word.strip_prefix('$')?,
    };
    params::identifier(name).then_some(name)
}

#[derive(Clone)]
pub(super) struct Menu {
    endings: Endings,
    deferred_list: bool,
    // A listing held back by LISTMAX until the completion key repeats.
    held: Option<String>,
    replay: Option<Context>,
    original: Option<Line>,
    pending: bool,
    values: Vec<Candidate>,
    index: usize,
    range: Range<usize>,
    line: Vec<char>,
    cursor: usize,
}

impl Menu {
    pub(super) fn selecting(&self) -> bool {
        self.original.is_some()
    }
    fn advance(&mut self, line: &mut Line, forward: bool) {
        let count = self.values.len();
        self.index = (self.index + if forward { 1 } else { count - 1 }) % count;
        let replacement = self.values[self.index].word.chars().collect::<Vec<_>>();
        line.splice(self.range.clone(), &replacement);
        self.range.end = self.range.start + replacement.len();
        self.line = line.text.clone();
        self.cursor = line.cursor;
    }
    fn suffix(&self, end: usize) -> Option<Suffix> {
        self.endings.suffix(&self.values[self.index], false, end)
    }
    fn listing(&self) -> String {
        self.values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                if self.index == i {
                    format!("\x1b[7m{}\x1b[27m", visible(&v.display))
                } else {
                    visible(&v.display).into_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
    }
}
impl super::Editor {
    /// Take back what completion added to the word when widget `w` or the
    /// key it inserts ends the word there.
    pub(super) fn remove_suffix(&mut self, w: &str, user: bool) {
        let ends = matches!(
            w,
            "accept-line"
                | "backward-word"
                | "forward-word"
                | "backward-char"
                | "forward-char"
                | "beginning-of-line"
                | "end-of-line"
                | "backward-kill-word"
                | "kill-word"
        );
        if user && !ends && w != "self-insert" {
            return;
        }
        let Some(suffix) = self.auto_suffix.take() else {
            return;
        };
        let end = suffix.end;
        if end != self.line.cursor || end == 0 || self.line.text.get(end - 1) != Some(&suffix.text)
        {
            return;
        }
        let count = match w {
            "self-insert" => match self.keys.as_slice() {
                [key] => suffix.removed_by(char::from(*key)),
                _ => 0,
            },
            _ => usize::from(ends && suffix.removable),
        };
        self.line.splice(end - count.min(end)..end, &[]);
    }

    // The listing owns the next keystroke while its question or pager is up.
    pub(super) fn listmax_asking(&self) -> bool {
        self.list_pager.is_some() || self.menu.as_ref().is_some_and(|m| m.held.is_some())
    }

    // Answers LISTMAX's question with one key, as zsh does: y, Y or
    // tab shows the held listing; any other key (n, Enter, ^C, ...) drops it.
    // The key is never inserted.
    pub(super) fn answer_listmax(&mut self, key: Option<u8>) {
        if let Some(mut pager) = self.list_pager.take() {
            if pager.input(self, key) {
                self.list_pager = Some(pager);
            }
            return;
        }
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let Some(held) = menu.held.take() else {
            return;
        };
        if menu.values.is_empty() {
            self.menu = None;
        }
        self.message.clear();
        if matches!(key, Some(b'y' | b'Y' | b'\t')) {
            self.listing = held;
        }
    }

    pub(super) fn menu_key(&mut self, widget: &str) -> bool {
        if !self.menu.as_ref().is_some_and(|m| m.original.is_some()) {
            return false;
        }
        let mut menu = self.menu.take().unwrap();
        match widget.trim_start_matches('.') {
            "accept-line" => true,
            "send-break" | "undo" => {
                self.line = menu.original.take().unwrap();
                true
            }
            "forward-char"
            | "down-line-or-history"
            | "down-line"
            | "menu-complete"
            | "complete-word"
            | "expand-or-complete"
            | "menu-select"
            | "backward-char"
            | "up-line-or-history"
            | "up-line"
            | "reverse-menu-complete" => {
                let forward = !matches!(
                    widget.trim_start_matches('.'),
                    "backward-char" | "up-line-or-history" | "up-line" | "reverse-menu-complete"
                );
                menu.advance(&mut self.line, forward);
                self.auto_suffix = menu.suffix(self.line.cursor);
                self.message = menu.listing();
                self.menu = Some(menu);
                true
            }
            _ => false,
        }
    }
}
#[derive(Default)]
struct Matchers {
    // The first matching rule determines which spelling is inserted.
    pairs: Vec<(char, char, bool)>,
    anchors: Vec<Anchor>,
    skip_left: bool,
    skip_right: bool,
    edges: Vec<Edge>,
    empty_matches: Vec<(char, bool)>,
    leading: Vec<(pattern::Pattern, bool)>,
    initial_runs: Vec<(pattern::Pattern, bool)>,
}
struct Edge {
    end: bool,
    keep: bool,
    rule: EdgeRule,
}
enum EdgeRule {
    Patterns(pattern::Pattern, pattern::Pattern),
    Correspondence(Vec<(char, char)>),
}
struct Anchor {
    boundary: pattern::Pattern,
    left: Option<pattern::Pattern>,
    multiple: bool,
}
fn accepts(p: &pattern::Pattern, c: char) -> bool {
    p.matches(c.encode_utf8(&mut [0; 4]).as_bytes())
}

fn letters(raw: &str) -> Option<Vec<char>> {
    let mut chars = raw.chars().peekable();
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        if chars.peek() == Some(&'-') {
            chars.next();
            let last = chars.next()?;
            if last < c || last as u32 - c as u32 > 1024 {
                return None;
            }
            out.extend(c..=last);
        } else {
            out.push(c);
        }
    }
    Some(out)
}

impl Matchers {
    // Keep matcher boundaries so common text after an ambiguous stretch can
    // still be inserted. Each boundary carries the character typed there.
    fn alignment(&self, prefix: &str, word: &str) -> Option<Alignment> {
        if self.anchors.is_empty() && !self.pairs.iter().any(|p| !p.2) {
            return None;
        }
        let path = self.match_path(prefix, word)?;
        let mut parts = vec![(None, String::new())];
        let mut gaps = vec![];
        let mut start = 0;
        let mut conditional_gap = false;
        let mut matched_section = String::new();
        for (c, i) in prefix.chars().zip(path) {
            let anchor = self
                .anchors
                .iter()
                .any(|a| a.left.is_none() && accepts(&a.boundary, c));
            conditional_gap |= i > start
                && self
                    .anchors
                    .iter()
                    .any(|a| a.left.is_some() && accepts(&a.boundary, c));
            parts.last_mut()?.1.push_str(&word[start..i]);
            if anchor || self.pairs.iter().any(|&(l, _, keep)| l == c && !keep) {
                if conditional_gap {
                    // Inside a word segment the coanchor permits a gap, but
                    // the user has supplied both ends of it. Keep that spelling
                    // when merging the segment at the next explicit anchor.
                    parts.last_mut()?.1 = matched_section.clone();
                    gaps.push(parts.len() - 1);
                    conditional_gap = false;
                }
                matched_section.clear();
                parts.push((Some(c), String::new()));
            }
            matched_section.push(c);
            let next = word[i..].chars().next()?;
            parts.last_mut()?.1.push(next);
            start = i + next.len_utf8();
        }
        if conditional_gap {
            return None;
        }
        parts.last_mut()?.1.push_str(&word[start..]);
        let leading_anchors = parts[0]
            .1
            .chars()
            .filter(|&c| {
                self.anchors
                    .iter()
                    .any(|a| a.multiple && accepts(&a.boundary, c))
            })
            .collect();
        Some(Alignment {
            parts,
            leading_anchors,
            gaps,
        })
    }
    fn match_path(&self, prefix: &str, word: &str) -> Option<Vec<usize>> {
        self.match_path_with_limit(prefix, word, MATCH_STATES)
    }
    fn match_path_with_limit(
        &self,
        prefix: &str,
        word: &str,
        remaining: usize,
    ) -> Option<Vec<usize>> {
        self.match_path_with_skip(prefix, word, remaining, self.skip_left)
    }
    fn match_path_with_skip(
        &self,
        prefix: &str,
        word: &str,
        mut remaining: usize,
        skip: bool,
    ) -> Option<Vec<usize>> {
        // Keep one predecessor per reachable boundary. A later occurrence
        // of an anchor can succeed when the following literal did not fit.
        let mut layers = vec![BTreeMap::from([(0, 0)])];
        let mut previous = None;
        for c in prefix.chars() {
            let anchors: Vec<_> = self
                .anchors
                .iter()
                .filter(|a| {
                    accepts(&a.boundary, c)
                        && a.left
                            .as_ref()
                            .is_none_or(|p| previous.is_some_and(|l| accepts(p, l)))
                })
                .collect();
            let mut next = BTreeMap::new();
            // Starts are ordered. Within one layer every scan stops at the
            // same kind of boundary, so overlapping ranges need one visit.
            let mut scanned_until = 0;
            for &start in layers.last()?.keys() {
                if start < scanned_until {
                    continue;
                }
                for (n, w) in word[start..].char_indices() {
                    let i = start + n;
                    scanned_until = i + w.len_utf8();
                    if self.spelling(c, w).is_some() {
                        remaining = remaining.checked_sub(1)?;
                        next.insert(scanned_until, start);
                    }
                    if !(previous.is_none() && skip
                        || anchors
                            .iter()
                            .any(|a| a.multiple || !accepts(&a.boundary, w)))
                    {
                        break;
                    }
                }
            }
            if next.is_empty() {
                return None;
            }
            layers.push(next);
            previous = Some(c);
        }
        let mut end = *layers.last()?.keys().next()?;
        let mut path = vec![];
        for layer in layers[1..].iter().rev() {
            path.push(end - word[..end].chars().next_back()?.len_utf8());
            end = layer[&end];
        }
        path.reverse();
        Some(path)
    }
    fn add(&mut self, shell: &Shell<'_>, spec: &str) -> Result<()> {
        let invalid = || Fault::error(format!("unsupported match specification: {spec}"));
        let Some((kind, patterns)) = spec.split_once(':') else {
            return Err(invalid());
        };
        if !matches!(
            kind,
            "m" | "M" | "r" | "R" | "l" | "L" | "b" | "B" | "e" | "E"
        ) {
            let c = kind.chars().next().unwrap_or(':');
            return Err(Fault::error(format!(
                "unknown match specification character `{c}'"
            )));
        }
        if patterns.is_empty() {
            return Err(Fault::error("missing patterns"));
        }
        if patterns
            .split('=')
            .any(|p| p.starts_with('{') && !p.ends_with('}'))
        {
            return Err(Fault::error("unterminated character class"));
        }
        if !patterns.contains('=') {
            return Err(Fault::error("missing word pattern"));
        }
        if let Some(rule) = spec.strip_prefix("m:").or_else(|| spec.strip_prefix("M:")) {
            let (left, right) = rule.split_once('=').ok_or_else(invalid)?;
            if right.is_empty() && left.chars().count() == 1 {
                self.empty_matches
                    .push((left.chars().next().unwrap(), kind == "M"));
                return Ok(());
            }
            let chars = |s: &str| {
                let inner = s.strip_prefix('{')?.strip_suffix('}')?;
                letters(inner)
            };
            let (a, b) = if left.starts_with('{') || right.starts_with('{') {
                (
                    chars(left).ok_or_else(invalid)?,
                    chars(right).ok_or_else(invalid)?,
                )
            } else {
                if left.chars().count() != 1 || right.chars().count() != 1 {
                    return Err(invalid());
                }
                (left.chars().collect(), right.chars().collect())
            };
            if a.len() != b.len() || a.is_empty() {
                return Err(invalid());
            }
            self.pairs.extend(
                a.into_iter()
                    .zip(b)
                    .map(|(l, r)| (l, r, spec.starts_with('M'))),
            );
        } else if matches!(spec, "b:=*" | "b:=**" | "l:|=**") {
            self.skip_left = true;
        } else if matches!(spec, "e:=*" | "e:=**") {
            self.skip_right = true;
        } else if matches!(kind, "b" | "B") && patterns.ends_with('=') && patterns.len() > 1 {
            self.initial_runs.push((
                shell.compile_pattern(&patterns.as_bytes()[..patterns.len() - 1])?,
                kind == "B",
            ));
        } else if matches!(kind, "b" | "B" | "e" | "E") {
            let (line, word) = patterns.split_once('=').ok_or_else(invalid)?;
            self.edges.push(Edge {
                end: matches!(kind, "e" | "E"),
                keep: matches!(kind, "B" | "E"),
                rule: if let (Some(a), Some(b)) = (
                    line.strip_prefix('{').and_then(|s| s.strip_suffix('}')),
                    word.strip_prefix('{').and_then(|s| s.strip_suffix('}')),
                ) {
                    let a = letters(a).ok_or_else(invalid)?;
                    let b = letters(b).ok_or_else(invalid)?;
                    if a.len() != b.len() {
                        return Err(invalid());
                    }
                    EdgeRule::Correspondence(a.into_iter().zip(b).collect())
                } else {
                    EdgeRule::Patterns(
                        shell.compile_pattern(line.as_bytes())?,
                        shell.compile_pattern(word.as_bytes())?,
                    )
                },
            });
        } else if matches!(kind, "l" | "L") && patterns.starts_with('|') && patterns.ends_with('=')
        {
            self.leading.push((
                shell.compile_pattern(&patterns.as_bytes()[1..patterns.len() - 1])?,
                kind == "L",
            ));
        } else if spec == "l:|=*" {
            self.skip_left = true;
        } else if let Some((sides, stars)) =
            spec.strip_prefix("r:").and_then(|s| s.rsplit_once('='))
        {
            let (left, pat) = if let Some((l, r)) = sides.split_once("||") {
                (Some(shell.compile_pattern(l.as_bytes())?), r)
            } else {
                (None, sides.strip_prefix('|').ok_or_else(invalid)?)
            };
            if !matches!(stars, "*" | "**") {
                return Err(invalid());
            }
            if !pat.is_empty() {
                self.anchors.push(Anchor {
                    boundary: shell.compile_pattern(pat.as_bytes())?,
                    left,
                    multiple: stars == "**",
                });
            }
        } else {
            return Err(invalid());
        }
        Ok(())
    }

    fn spelling(&self, line: char, word: char) -> Option<char> {
        if line == word {
            return Some(word);
        }
        self.pairs
            .iter()
            .find(|&&(l, r, _)| l == line && r == word)
            .map(|&(_, _, keep)| if keep { line } else { word })
    }

    fn complete(&self, prefix: &str, suffix: &str, word: &str) -> Option<String> {
        if !self.anchors.is_empty()
            && self.empty_matches.is_empty()
            && self.leading.is_empty()
            && self.edges.is_empty()
            && self.initial_runs.is_empty()
        {
            // When the text to the right already matches the word ending, the
            // insertion can fill the entire gap between prefix and suffix.
            if !suffix.is_empty()
                && let Some(value) = self.complete_body(prefix, suffix, word)
            {
                return Some(value);
            }
            let line = format!("{prefix}{suffix}");
            let path = self.match_path(&line, word)?;
            let mut result = String::new();
            let mut start = 0;
            for (c, i) in line.chars().zip(path) {
                let w = word[i..].chars().next()?;
                result.push_str(&word[start..i]);
                result.push(self.spelling(c, w)?);
                start = i + w.len_utf8();
            }
            result.push_str(&word[start..]);
            return Some(result);
        }
        if let Some(result) = self.complete_body(prefix, suffix, word) {
            return Some(result);
        }
        for edge in &self.edges {
            let typed = if edge.end { suffix } else { prefix };
            if typed.is_empty() {
                continue;
            }
            let split = |s: &str, pat: &pattern::Pattern| {
                let mut cuts = s.char_indices().map(|(i, _)| i).chain([s.len()]);
                if edge.end {
                    cuts.rfind(|&i| pat.matches(&s.as_bytes()[i..]))
                } else {
                    cuts.find(|&i| pat.matches(&s.as_bytes()[..i]))
                }
            };
            let (Some(i), Some(j)) = (match &edge.rule {
                EdgeRule::Patterns(a, b) => (split(typed, a), split(word, b)),
                EdgeRule::Correspondence(pairs) => {
                    let outer = |s: &str| {
                        if edge.end {
                            s.chars().next_back()
                        } else {
                            s.chars().next()
                        }
                    };
                    let Some(pair) = outer(typed).zip(outer(word)) else {
                        continue;
                    };
                    if !pairs.contains(&pair) {
                        continue;
                    }
                    let cut = |s: &str, c: char| {
                        if edge.end {
                            s.len() - c.len_utf8()
                        } else {
                            c.len_utf8()
                        }
                    };
                    (Some(cut(typed, pair.0)), Some(cut(word, pair.1)))
                }
            }) else {
                continue;
            };
            if edge.end {
                if let Some(value) = self.complete_body(prefix, &suffix[..i], &word[..j]) {
                    return Some(value + if edge.keep { &suffix[i..] } else { &word[j..] });
                }
            } else if let Some(value) = self.complete_body(&prefix[i..], suffix, &word[j..]) {
                let start = if edge.keep { &prefix[..i] } else { &word[..j] };
                return Some(format!("{start}{value}"));
            }
        }
        if !self.initial_runs.is_empty() {
            let mut rest = prefix;
            let mut kept = String::new();
            while let Some(c) = rest.chars().next() {
                if let Some((_, keep)) = self.empty_matches.iter().find(|(ch, _)| *ch == c) {
                    if *keep {
                        kept.push(c);
                    }
                    rest = &rest[c.len_utf8()..];
                } else if let Some((end, keep)) =
                    self.initial_runs.iter().find_map(|(pattern, keep)| {
                        rest.char_indices()
                            .map(|(n, c)| n + c.len_utf8())
                            .find(|&end| pattern.matches(&rest.as_bytes()[..end]))
                            .map(|end| (end, *keep))
                    })
                {
                    if keep {
                        kept.push_str(&rest[..end]);
                    }
                    rest = &rest[end..];
                } else {
                    break;
                }
                if let Some(value) = self.complete_body(rest, suffix, word) {
                    return Some(kept + &value);
                }
            }
        }
        for (pattern, keep) in &self.leading {
            for (i, c) in prefix.char_indices().rev() {
                let (start, rest) = prefix.split_at(i + c.len_utf8());
                if pattern.matches(start.as_bytes())
                    && let Some(value) = self.complete_body(rest, suffix, word)
                {
                    return Some(if *keep {
                        format!("{start}{value}")
                    } else {
                        value
                    });
                }
            }
        }
        None
    }

    fn complete_body(&self, prefix: &str, suffix: &str, word: &str) -> Option<String> {
        if self.skip_left
            && self.anchors.is_empty()
            && self.empty_matches.is_empty()
            && !prefix.is_empty()
        {
            let path = self.match_path(prefix, word)?;
            let i = *path.first()?;
            return Some(word[..i].to_owned() + &self.complete_from(prefix, suffix, &word[i..])?);
        }
        self.complete_from(prefix, suffix, word)
    }

    fn complete_from(&self, prefix: &str, suffix: &str, word: &str) -> Option<String> {
        let mut rest = word;
        let mut result = String::new();
        let mut previous = None;
        for (index, line) in prefix.chars().enumerate() {
            let mut found = None;
            for (i, c) in rest.char_indices() {
                if let Some(spelling) = self.spelling(line, c) {
                    found = Some((i, c, spelling));
                    break;
                }
                if !(index == 0 && self.skip_left
                    || self.anchors.iter().any(|a| {
                        accepts(&a.boundary, line)
                            && a.left
                                .as_ref()
                                .is_none_or(|p| previous.is_some_and(|ch| accepts(p, ch)))
                            && (a.multiple || !accepts(&a.boundary, c))
                    }))
                {
                    break;
                }
            }
            previous = Some(line);
            if found.is_none()
                && let Some((_, keep)) = self.empty_matches.iter().find(|(c, _)| *c == line)
            {
                if *keep {
                    result.push(line);
                }
                continue;
            }
            let (i, c, spelling) = found?;
            result.push_str(&rest[..i]);
            result.push(spelling);
            rest = &rest[i + c.len_utf8()..];
        }
        if self.skip_right && !suffix.is_empty() {
            let reversed: String = rest.chars().rev().collect();
            let typed: String = suffix.chars().rev().collect();
            let path = self.match_path_with_skip(&typed, &reversed, MATCH_STATES, true)?;
            let mut ending = String::new();
            let mut start = 0;
            for (line, i) in typed.chars().zip(path) {
                let c = reversed[i..].chars().next()?;
                ending.push_str(&reversed[start..i]);
                ending.push(self.spelling(line, c)?);
                start = i + c.len_utf8();
            }
            result.push_str(&rest[..rest.len() - start]);
            result.extend(ending.chars().rev());
            return Some(result);
        }
        let mut ending = Vec::new();
        for line in suffix.chars().rev() {
            let c = rest.chars().next_back()?;
            ending.push(self.spelling(line, c)?);
            rest = &rest[..rest.len() - c.len_utf8()];
        }
        result.push_str(rest);
        result.extend(ending.into_iter().rev());
        Some(result)
    }
}

fn common_prefix<'a>(mut words: impl Iterator<Item = &'a str>) -> &'a str {
    let Some(mut common) = words.next() else {
        return "";
    };
    for word in words {
        let len = common
            .chars()
            .zip(word.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        common = &common[..len];
    }
    common
}

fn merged_match<'a>(
    candidates: impl Iterator<Item = &'a Candidate> + Clone,
) -> (String, Vec<usize>, usize) {
    let common = common_prefix(candidates.clone().map(|c| c.word.as_str()));
    let fallback = || {
        (
            common.to_string(),
            vec![common.chars().count()],
            common.chars().count(),
        )
    };
    let Some(alignments) = candidates
        .clone()
        .map(|c| c.alignment.as_ref())
        .collect::<Option<Vec<_>>>()
    else {
        return fallback();
    };
    let Some(first) = alignments.first().map(|a| &a.parts) else {
        return fallback();
    };
    if !alignments.iter().all(|a| a.parts.len() == first.len()) {
        return fallback();
    }
    let mut result = String::new();
    let mut positions = vec![];
    let mut widest = None;
    let mut cursor = 0;
    for (i, (typed, first_text)) in first.iter().enumerate() {
        let pieces = alignments.iter().map(|a| a.parts[i].1.as_str());
        if pieces.clone().all(|s| s == first_text) {
            result.push_str(first_text);
            if alignments.iter().any(|a| a.gaps.contains(&i)) {
                positions.push(result.chars().count());
            }
        } else {
            let preferred = pieces
                .clone()
                .filter(|s| typed.is_some_and(|c| s.starts_with(c)));
            let extension = if preferred.clone().next().is_some() {
                common_prefix(preferred)
            } else {
                common_prefix(pieces.clone())
            };
            result.push_str(extension);
            positions.push(result.chars().count());
            let mut spread = pieces.clone().map(|s| s.chars().count()).max().unwrap()
                - extension.chars().count();
            if i == 0
                && extension.is_empty()
                && alignments.iter().any(|a| !a.leading_anchors.is_empty())
            {
                let shared = common_prefix(alignments.iter().map(|a| a.leading_anchors.as_str()));
                if shared.is_empty() {
                    break;
                }
                // A shared intervening anchor separates two insertion gaps.
                spread = pieces
                    .flat_map(|s| s.split(|c| shared.contains(c)))
                    .map(|gap| gap.chars().count())
                    .max()
                    .unwrap_or(0);
                for c in shared.chars() {
                    result.push(c);
                    positions.push(result.chars().count());
                }
            }
            if widest.is_none_or(|n| {
                spread > n
                    || spread == n
                        && typed.is_some_and(|c| {
                            !c.is_alphanumeric()
                                || alignments.iter().all(|a| a.parts[i].1.starts_with(c))
                        })
            }) {
                widest = Some(spread);
                cursor = result.chars().count();
            }
        }
    }
    positions.push(result.chars().count());
    positions.dedup();
    if widest.is_none() {
        cursor = result.chars().count();
    }
    (result, positions, cursor)
}

#[derive(Clone)]
struct Context {
    words: Vec<String>,
    current: usize,
    range: Range<usize>,
    prefix: String,
    suffix: String,
    quote: Option<char>,
    redirect: Option<String>,
    array: Option<String>,
    /// The end of `prefix` in the line.
    cursor: usize,
}

fn unquote(chars: &[char], native_paths: bool) -> String {
    let mut result = String::new();
    let mut quote = None;
    let mut chars = chars.iter().copied().peekable();
    while let Some(c) = chars.next() {
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if c == '\\'
            && quote != Some('\'')
            && chars.peek().is_some_and(|c| {
                !native_paths || c.is_whitespace() || "'\"\\`$*?[]{}()|;&<>!#~".contains(*c)
            })
        {
            result.push(chars.next().unwrap());
        } else {
            result.push(c);
        }
    }
    result
}
impl Context {
    fn new(line: &Line) -> Self {
        let buf = &line.text;
        let cursor = line.cursor;
        let mut ranges = vec![];
        let mut start = None;
        let mut quote = None;
        let mut escape = false;
        let mut escaped = None;
        let mut cmd_start = 0;
        let mut redirect_target = None;
        let mut array = None;
        let mut stop = buf.len();
        let source: String = buf.iter().collect();
        let mut chars = source.char_indices().enumerate();
        while let Some((i, (byte, c))) = chars.next() {
            if i == stop {
                break;
            }
            if escape {
                escape = false;
                escaped = Some(i);
                continue;
            }
            if c == '\\' && quote != Some('\'') {
                start.get_or_insert(i);
                escape = true;
                continue;
            }
            // A command substitution open at the cursor starts a new
            // command, even inside double quotes.
            if quote != Some('\'') && i < cursor {
                let end = if c == '(' && i > 0 && buf[i - 1] == '$' && escaped != Some(i - 1) {
                    Some(
                        expansion::balanced(&source[byte..], '(', ')').map_or(buf.len(), |len| {
                            i + source[byte..byte + len].chars().count() - 1
                        }),
                    )
                } else if c == '`' {
                    Some(source[byte + 1..].find('`').map_or(buf.len(), |n| {
                        i + 1 + source[byte + 1..byte + 1 + n].chars().count()
                    }))
                } else {
                    None
                };
                if let Some(end) = end.filter(|&end| cursor <= end) {
                    quote = None;
                    start = None;
                    cmd_start = ranges.len();
                    redirect_target = None;
                    stop = stop.min(end);
                    continue;
                }
            }
            if quote == Some(c) {
                quote = None;
                continue;
            }
            if quote.is_none() {
                if matches!(c, '<' | '>' | '&')
                    && let Some(op) = zeta_lex::redirection_operator(&source[byte..])
                {
                    if let Some(s) = start.take()
                        && !(i == s + 1 && buf[s].is_ascii_digit())
                    {
                        ranges.push(s..i);
                    }
                    if i + op.len() <= cursor {
                        redirect_target = Some((ranges.len(), op.to_owned()));
                    }
                    for _ in 1..op.len() {
                        chars.next();
                    }
                    continue;
                }
                if c == '('
                    && i < cursor
                    && let Some(s) = start
                    && let Some(name) = buf[s..i].iter().collect::<String>().strip_suffix('=')
                    && params::identifier(name)
                {
                    let end = expansion::balanced(&source[byte..], '(', ')')
                        .map_or(buf.len(), |len| {
                            i + source[byte..byte + len].chars().count() - 1
                        });
                    if cursor <= end {
                        array = Some(name.to_owned());
                        cmd_start = ranges.len();
                        start = None;
                        stop = end;
                        continue;
                    }
                }
                if c.is_whitespace() || "|;&".contains(c) {
                    if let Some(s) = start.take() {
                        ranges.push(s..i);
                    }
                    if "|;&\n".contains(c) {
                        if i < cursor {
                            cmd_start = ranges.len();
                            redirect_target = None;
                        } else {
                            break;
                        }
                    }
                    continue;
                }
                if matches!(c, '\'' | '"') {
                    quote = Some(c);
                }
            }
            start.get_or_insert(i);
        }
        if let Some(s) = start {
            ranges.push(s..stop);
        }
        let mut ranges = ranges.split_off(cmd_start);
        let current = if let Some(idx) = ranges
            .iter()
            .position(|r| r.start <= cursor && cursor <= r.end)
        {
            idx
        } else {
            let idx = ranges.partition_point(|r| r.end < cursor);
            ranges.insert(idx, cursor..cursor);
            idx
        };
        let range = ranges[current].clone();
        let words = ranges
            .iter()
            .map(|r| buf[r.clone()].iter().collect::<String>())
            .collect::<Vec<_>>();
        let quote = buf
            .get(range.start)
            .copied()
            .filter(|c| matches!(c, '\'' | '"'));
        let prefix = unquote(&buf[range.start..cursor], cfg!(windows));
        let suffix = unquote(&buf[cursor..range.end], cfg!(windows));
        // zsh's function files split paths on '/'. Windows accepts the same
        // separator when the completed argument is submitted to a child.
        #[cfg(windows)]
        let (words, prefix, suffix) = if prefix.contains('\\') && !prefix.starts_with('$') {
            let mut words = words;
            words[current] = words[current].replace('\\', "/");
            (words, prefix.replace('\\', "/"), suffix.replace('\\', "/"))
        } else {
            (words, prefix, suffix)
        };
        Self {
            words,
            current,
            range,
            cursor,
            prefix,
            suffix,
            quote,
            redirect: redirect_target
                .filter(|(i, _)| *i == cmd_start + current)
                .map(|(_, op)| op),
            array,
        }
    }
    /// Where the word ends that completion works on: a dynamic name not past
    /// its `]`, a quoted word not past its closing quote.
    fn word_end(&self, text: &[char]) -> usize {
        if self.prefix.starts_with("~[") && !self.prefix.contains(']') {
            return self.cursor;
        }
        let closing = self.range.end.saturating_sub(1);
        if self.range.len() > 1
            && self.cursor <= closing
            && self.quote.is_some_and(|q| text[closing] == q)
        {
            return closing;
        }
        self.range.end
    }
    fn render(&self, s: &str, prequoted: bool, finished: bool) -> String {
        if let Some(q) = self.quote {
            let value = if prequoted {
                s.to_owned()
            } else if q == '\'' {
                s.replace('\'', "'\\''")
            } else {
                s.replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('$', "\\$")
                    .replace('`', "\\`")
            };
            let mut word = format!("{q}{value}");
            if finished {
                word.push(q);
            }
            return word;
        }
        if prequoted {
            return s.to_owned();
        }
        let parameter = self.prefix.starts_with('$');
        let braced = parameter && s.starts_with("${") && parameter_word(s).is_some();
        let mut result = String::new();
        let dynamic = self.prefix.starts_with("~[") && s.starts_with("~[");
        let body = if dynamic {
            result.push_str("~[");
            &s[2..]
        } else {
            s
        };
        let close = dynamic && body.ends_with(']');
        for c in body[..body.len() - usize::from(close)].chars() {
            if c.is_whitespace()
                || "'\"\\`*?[]{}()|;&<>!#".contains(c) && !(braced && matches!(c, '{' | '}'))
                || c == '$' && !parameter
            {
                result.push('\\');
            }
            result.push(c);
        }
        if close {
            result.push(']');
        }
        result
    }
}

impl Shell<'_> {
    pub(crate) fn with_completion_parameters(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<i32>,
    ) -> Result<i32> {
        if self.editor.as_ref().is_none_or(|e| e.matches.is_none()) {
            return run(self);
        }
        let saved = [
            "words",
            "CURRENT",
            "PREFIX",
            "SUFFIX",
            "IPREFIX",
            "ISUFFIX",
            "QIPREFIX",
            "QISUFFIX",
            "compquote",
            "redirections",
        ]
        .into_iter()
        .map(|name| (name.to_owned(), self.snapshot(name)))
        .collect();
        let key = b"restore".to_vec();
        let prior = self.variables.get_mut("compstate").and_then(|p| {
            if let Data::Association(map) = &mut p.data {
                Arc::make_mut(map).insert(key.clone(), b"auto".to_vec())
            } else {
                None
            }
        });
        let status = run(self);
        if let Some(p) = self.variables.get_mut("compstate")
            && let Data::Association(map) = &mut p.data
        {
            let map = Arc::make_mut(map);
            let restore = map.remove(&key);
            if let Some(prior) = prior {
                map.insert(key, prior);
            }
            if restore.as_deref() == Some(b"auto") {
                self.restore(saved);
            }
        }
        status
    }
    /// The word to complete. Without COMPLETE_IN_WORD the cursor counts as
    /// being at its end; without COMPLETE_ALIASES the words before it have
    /// their aliases expanded.
    fn completion_context(&self, line: &Line, in_word: bool) -> Context {
        let mut ctx = Context::new(line);
        if !in_word && !self.options.contains("completeinword") {
            let end = ctx.word_end(&line.text);
            if end > line.cursor {
                let mut line = line.clone();
                line.cursor = end;
                ctx = Context::new(&line);
            }
        }
        if !self.options.contains("completealiases") && self.options.contains("aliases") {
            self.expand_command_alias(&mut ctx);
        }
        ctx
    }
    fn expand_command_alias(&self, ctx: &mut Context) {
        let mut seen = std::collections::HashSet::new();
        while ctx.current > 0 && seen.insert(ctx.words[0].clone()) {
            let word = ctx.words[0].as_bytes();
            let Some(value) = self
                .aliases
                .get(word)
                .or_else(|| self.global_aliases.get(word))
            else {
                break;
            };
            let source = zeta_parse::decode_source(value);
            let mut words = zeta_parse::parameter_words(&source, "");
            // Only the last command of the alias takes the words that follow.
            if let Some(i) = words
                .iter()
                .rposition(|w| matches!(*w, ";" | "|" | "|&" | "&" | "&&" | "||"))
            {
                words.drain(..=i);
            }
            ctx.current = ctx.current + words.len() - 1;
            ctx.words
                .splice(..1, words.into_iter().map(str::to_owned))
                .for_each(drop);
        }
    }
    /// Whether a completed `$name` holds a directory's path (AUTO_PARAM_SLASH).
    fn names_directory(&mut self, word: &str) -> bool {
        let Some(name) = parameter_word(word) else {
            return false;
        };
        match self.get(name) {
            Some(Data::Scalar(value)) if !value.is_empty() => {
                word::native(&value).is_ok_and(|path| self.cwd.join(path).is_dir())
            }
            _ => false,
        }
    }
    fn default_matches(&self, ctx: &Context, source: Option<char>) -> Option<Vec<String>> {
        let mut remaining = CANDIDATE_BYTES;
        let mut files = vec![];
        let mut keep = |s: String| {
            retain_candidate(files.len(), &mut remaining, s.len())?;
            files.push(s);
            Some(())
        };
        let p = &ctx.prefix;
        if source.is_none()
            && let Some(rest) = p.strip_prefix('$')
        {
            let braced = rest.starts_with('{');
            let prefix = rest.trim_start_matches('{');
            for n in self
                .parameter_names()
                .into_iter()
                .filter(|n| n.starts_with(prefix))
            {
                keep(if braced {
                    format!("${{{n}}}")
                } else {
                    format!("${n}")
                })?;
            }
            return Some(files);
        }
        if ctx.command_position(source) {
            // The caller sorts and deduplicates the retained names.
            for cmd in builtins::BUILTINS
                .iter()
                .copied()
                .chain(self.modules.builtin_names())
                .filter(|s| s.starts_with(p) && s.ends_with(&ctx.suffix))
            {
                keep(cmd.to_owned())?;
            }
            for key in self.functions.keys() {
                let cmd = String::from_utf8_lossy(key);
                if cmd.starts_with(p) && cmd.ends_with(&ctx.suffix) {
                    keep(cmd.into_owned())?;
                }
            }
            self.external_commands(ctx, keep)?;
            return Some(files);
        }
        let split = p
            .rfind(|c| c == '/' || cfg!(windows) && c == '\\')
            .map_or(0, |i| i + 1);
        let (prefix, name) = p.split_at(split);
        let path = if let Some(tail) = prefix.strip_prefix("~/") {
            self.cwd
                .join(word::native(&self.current("HOME").data.scalar()).unwrap_or_default())
                .join(tail)
        } else {
            self.cwd.join(prefix)
        };
        if let Ok(entries) = path.read_dir() {
            for (index, entry) in entries.enumerate() {
                if index >= SCAN_LIMIT {
                    return None;
                }
                let Ok(e) = entry else {
                    continue;
                };
                let file = e.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.') && file.starts_with('.') {
                    continue;
                }
                let starts = if cfg!(windows) {
                    file.to_lowercase().starts_with(&name.to_lowercase())
                } else {
                    file.starts_with(name)
                };
                if starts && file.ends_with(&ctx.suffix) {
                    let slash = if e.path().is_dir() {
                        if prefix.ends_with('\\') { "\\" } else { "/" }
                    } else {
                        ""
                    };
                    keep(format!("{prefix}{file}{slash}"))?;
                }
            }
        }
        Some(files)
    }

    pub(super) fn complete(
        &mut self,
        base: &str,
        function: Option<&[u8]>,
        fds: &Descriptors,
    ) -> Result<i32> {
        let editor = self.editor.as_mut().unwrap();
        let deletes = base == "delete-char-or-list" && editor.line.cursor < editor.line.text.len();
        let current = editor.menu.as_ref().is_some_and(|m| {
            m.held.is_some() && m.line == editor.line.text && m.cursor == editor.line.cursor
        });
        if !deletes
            && current
            && let Some(menu) = editor.menu.as_mut()
            && let Some(held) = menu.held.take()
        {
            // The repeated key answers LISTMAX's question with yes.
            if menu.values.is_empty() {
                editor.menu = None;
            }
            editor.listing = held;
            editor.message.clear();
            return Ok(0);
        }
        let mut limit = self.setting("LISTMAX", "100").parse::<i64>().unwrap_or(100);
        let mut stats = Listing::default();
        let status = self.complete_matches(base, function, fds, &mut stats, &mut limit)?;
        let lines = self
            .setting("LINES", "24")
            .parse::<usize>()
            .unwrap_or(24)
            .max(2);
        let count = stats.count();
        let rows = stats.rows();
        let pager = self.keymaps.get("listscroll").cloned().and_then(|local| {
            let Data::Scalar(prompt) = self.get("LISTPROMPT")? else {
                return None;
            };
            let map = &self.editor.as_ref()?.map;
            let main = self.keymaps.get(map).cloned().unwrap_or_default();
            Some((String::from_utf8_lossy(&prompt).into_owned(), local, main))
        });
        let columns = self
            .setting("COLUMNS", "80")
            .parse::<usize>()
            .unwrap_or(80)
            .max(1);
        let endings = self.endings(true);
        let editor = self.editor.as_mut().unwrap();
        if let Some((prompt, local, main)) = pager {
            if rows >= lines && !editor.listing.is_empty() {
                let text = std::mem::take(&mut editor.listing);
                let mut pager = Pager::new(text, stats, prompt, columns, lines - 1, local, main);
                if pager.advance(editor, lines - 1) {
                    editor.list_pager = Some(pager);
                }
            }
            return Ok(status);
        }
        let ask = match limit.cmp(&0) {
            std::cmp::Ordering::Greater => count as u64 >= limit.unsigned_abs(),
            std::cmp::Ordering::Less => rows as u64 <= limit.unsigned_abs(),
            std::cmp::Ordering::Equal => rows >= lines,
        };
        if ask && !editor.listing.is_empty() {
            let held = std::mem::take(&mut editor.listing);
            let (text, cursor) = (editor.line.text.clone(), editor.line.cursor);
            editor.message = if count == 0 {
                format!("zsh: do you wish to see all {rows} lines? ")
            } else {
                format!("zsh: do you wish to see all {count} possibilities ({rows} lines)? ")
            };
            let menu = editor.menu.get_or_insert_with(|| Menu {
                endings,
                deferred_list: false,
                held: None,
                replay: None,
                original: None,
                pending: true,
                values: vec![],
                index: 0,
                range: 0..0,
                line: vec![],
                cursor: 0,
            });
            menu.held = Some(held);
            menu.line = text;
            menu.cursor = cursor;
        }
        Ok(status)
    }

    fn endings(&self, removable: bool) -> Endings {
        Endings {
            remove_slash: self.options.contains("autoremoveslash"),
            parameter_keys: self.options.contains("autoparamkeys"),
            removable,
        }
    }

    // A pattern on Tab is normally expanded as a single edit. With
    // GLOB_COMPLETE the same paths feed the regular menu and suffix code.
    fn pattern_files(
        &mut self,
        pattern: String,
        menu: bool,
        fds: &Descriptors,
    ) -> Option<Vec<String>> {
        let mut paths = Vec::new();
        // An unmatched literal (NO_NOMATCH) is not a candidate.
        self.generate(
            Vec::new(),
            pattern.into_bytes(),
            &mut glob::Group::default(),
            &mut paths,
            fds,
        )
        .ok()?;
        let mut budget = CANDIDATE_BYTES;
        let mut files = Vec::new();
        for path in paths {
            if path.is_empty() {
                continue;
            }
            let mut name = String::from_utf8(path).ok()?;
            if menu && !name.ends_with('/') && self.cwd.join(&name).is_dir() {
                name.push('/');
            }
            retain_candidate(files.len(), &mut budget, name.len())?;
            files.push(name);
        }
        Some(files)
    }

    fn complete_matches(
        &mut self,
        base: &str,
        function: Option<&[u8]>,
        fds: &Descriptors,
        stats: &mut Listing,
        limit: &mut i64,
    ) -> Result<i32> {
        let automenu = self.options.contains("automenu");
        let autolist = self.options.contains("autolist");
        let bashlist = self.options.contains("bashautolist");
        let packed = self.options.contains("listpacked");
        let rows_first = self.options.contains("listrowsfirst");
        let types = self.options.contains("listtypes");
        let param_slash = self.options.contains("autoparamslash");
        let complist = self.keymaps.get("listscroll").is_some();
        let list_beep = i32::from(self.options.contains("listbeep"));
        let recexact = self.options.contains("recexact");
        let in_word = base == "expand-or-complete-prefix";
        let context = self.completion_context(&self.editor.as_ref().unwrap().line, in_word);
        let at_end = {
            let line = &self.editor.as_ref().unwrap().line;
            self.options.contains("alwaystoend") || line.cursor >= context.word_end(&line.text)
        };
        let menu_complete = self.options.contains("menucomplete")
            && !matches!(base, "list-choices" | "delete-char-or-list");
        let command = context.words.first().map_or("", String::as_str);
        let style = format!(":completion::complete:{command}::");
        let select = self.keymaps.get("menuselect").is_some()
            && self
                .style_values(&style, "menu", fds)?
                .is_some_and(|values| values.iter().any(|v| v == b"select"));
        let state = &mut *self.state;
        let editor = state.editor.as_mut().unwrap();
        if base == "delete-char-or-list" && editor.line.cursor < editor.line.text.len() {
            return Ok(i32::from(!editor.builtin(
                "delete-char",
                &[],
                &state.history,
                "",
                false,
            )));
        }
        let mut cycling = base.contains("menu") || menu_complete;
        let mut automenu_started = false;
        let mut show_deferred = false;
        let mut replay = None;
        if let Some(mut menu) = editor.menu.take()
            && (cycling
                || (automenu || menu.deferred_list || !menu.pending)
                    && matches!(base, "complete-word" | "expand-or-complete"))
            && menu.line == editor.line.text
            && menu.cursor == editor.line.cursor
        {
            if menu.deferred_list && !cycling {
                show_deferred = true;
            } else if menu.replay.is_some() && !cycling {
                replay = menu.replay.take();
            } else if menu.pending && function.is_some() {
                // zsh calls the completion function again when entering automenu.
                cycling = true;
                automenu_started = true;
            } else {
                if select && menu.original.is_none() {
                    menu.original = Some(editor.line.clone());
                }
                menu.advance(&mut editor.line, base != "reverse-menu-complete");
                if menu.selecting() {
                    editor.message = menu.listing();
                }
                editor.auto_suffix = menu.suffix(editor.line.cursor);
                editor.menu = Some(menu);
                return Ok(0);
            }
        }
        let repeated = replay.is_some();
        let mut ctx = match replay {
            Some(replay) => Context {
                cursor: editor.line.cursor,
                ..replay
            },
            None => context,
        };
        let glob_complete = state.options.contains("globcomplete");
        let raw = &ctx.words[ctx.current];
        let pattern = ctx.quote.is_none()
            && !raw.contains(['\'', '"'])
            && glob::magic(raw.as_bytes(), state.options.contains("extendedglob"));
        let glob_menu = glob_complete && pattern;
        // A word that completion itself wrote is not taken as exact while
        // AUTO_MENU is waiting for the next key.
        let mut exact_wanted = recexact;
        let written = automenu && editor.completed.take().as_ref() == Some(&editor.line.text);
        let mut to_end = String::from(if at_end { "match" } else { "single" });
        let mut insert = String::from("unambiguous");
        let mut list = autolist;
        let mut list_ambiguous = autolist && self.options.contains("listambiguous");
        let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
        let (mut matches, rendered) = if let Some(f) = function {
            let mut saved = HashMap::new();
            let var = if ctx.quote != Some('\'') {
                ctx.prefix
                    .strip_prefix("${")
                    .map(|n| ("${", n))
                    .or_else(|| ctx.prefix.strip_prefix('$').map(|n| ("$", n)))
            } else {
                None
            };
            let var = var.filter(|(_, n)| n.chars().all(|c| c == '_' || c.is_alphanumeric()));
            let (iprefix, prefix) = var.unwrap_or(("", &ctx.prefix));
            // A closing bracket already to the right of the cursor belongs
            // to the surrounding reference, not the text being matched.
            let (suffix, isuffix) = if ctx.prefix.starts_with("~[") && !ctx.prefix.contains(']') {
                ctx.suffix
                    .split_at(ctx.suffix.find(']').unwrap_or(ctx.suffix.len()))
            } else {
                (ctx.suffix.as_str(), "")
            };
            let mut list_mode = Vec::new();
            if matches!(base, "list-choices" | "delete-char-or-list") {
                list_mode.push("list");
            } else if autolist {
                list_mode.push(if self.options.contains("listambiguous") {
                    "ambiguous"
                } else {
                    "autolist"
                });
            }
            if packed {
                list_mode.push("packed");
            }
            if rows_first {
                list_mode.push("rows");
            }
            let state = BTreeMap::from([
                (
                    b"context".to_vec(),
                    if var.is_some() {
                        b"parameter".to_vec()
                    } else if ctx.redirect.is_some() {
                        b"redirect".to_vec()
                    } else if ctx.array.is_some() {
                        b"array_value".to_vec()
                    } else {
                        b"command".to_vec()
                    },
                ),
                (
                    b"insert".to_vec(),
                    if matches!(base, "list-choices" | "delete-char-or-list") {
                        vec![]
                    } else if cycling {
                        b"menu".to_vec()
                    } else {
                        b"unambiguous".to_vec()
                    },
                ),
                (b"list".to_vec(), list_mode.join(" ").into_bytes()),
                (
                    b"pattern_match".to_vec(),
                    if glob_complete { b"*".to_vec() } else { vec![] },
                ),
                (b"list_max".to_vec(), limit.to_string().into_bytes()),
                (b"nmatches".to_vec(), b"0".to_vec()),
                (
                    b"exact".to_vec(),
                    if recexact { b"accept".to_vec() } else { vec![] },
                ),
                (b"to_end".to_vec(), to_end.clone().into_bytes()),
                (b"unambiguous".to_vec(), vec![]),
                (
                    b"redirect".to_vec(),
                    ctx.redirect.as_deref().unwrap_or("").as_bytes().into(),
                ),
                (
                    b"parameter".to_vec(),
                    ctx.array.as_deref().unwrap_or("").as_bytes().into(),
                ),
                (
                    b"quote".to_vec(),
                    ctx.quote.into_iter().collect::<String>().into_bytes(),
                ),
            ]);
            for (n, data) in [
                (
                    "words",
                    Data::Array(ctx.words.iter().map(|w| w.as_bytes().into()).collect()),
                ),
                (
                    "CURRENT",
                    Data::Scalar((ctx.current + 1).to_string().into_bytes()),
                ),
                ("PREFIX", Data::Scalar(prefix.as_bytes().into())),
                ("SUFFIX", Data::Scalar(suffix.as_bytes().into())),
                ("IPREFIX", Data::Scalar(iprefix.as_bytes().into())),
                ("ISUFFIX", Data::Scalar(isuffix.as_bytes().into())),
                ("QIPREFIX", Data::default()),
                ("QISUFFIX", Data::default()),
                ("compstate", Data::association(state)),
                ("compquote", Data::default()),
            ] {
                saved.insert(n.into(), self.snapshot(n));
                self.store_param(
                    n,
                    Parameter {
                        data,
                        ..Default::default()
                    },
                    fds,
                )?;
            }
            let outer = self
                .editor
                .as_mut()
                .unwrap()
                .matches
                .replace(Matches::default());
            let utils = std::mem::take(&mut self.editor.as_mut().unwrap().computil);
            let persistent = self.permanent_fds.clone();
            let revision = self.fd_revision;
            let result = self.call_function(f, &[], fds);
            if let Some(Data::Association(state)) = self.get("compstate") {
                if let Some(mode) = state.get(b"insert".as_slice()) {
                    insert = String::from_utf8_lossy(mode).into_owned();
                }
                exact_wanted = state
                    .get(b"exact".as_slice())
                    .is_some_and(|mode| mode == b"accept");
                to_end = state
                    .get(b"to_end".as_slice())
                    .map(|mode| String::from_utf8_lossy(mode).into_owned())
                    .unwrap_or_default();
                if let Some(mode) = state.get(b"list".as_slice()) {
                    list_ambiguous = mode
                        .split(|b| b.is_ascii_whitespace())
                        .any(|part| part == b"ambiguous");
                    list = mode
                        .split(|b| b.is_ascii_whitespace())
                        .any(|part| !part.is_empty() && !matches!(part, b"packed" | b"rows"));
                }
                if let Some(value) = state.get(b"list_max".as_slice())
                    && let Ok(value) = String::from_utf8_lossy(value).parse()
                {
                    *limit = value;
                }
            }
            let mut matches = std::mem::replace(&mut self.editor.as_mut().unwrap().matches, outer)
                .unwrap_or_default();
            self.editor.as_mut().unwrap().computil = utils;
            self.permanent_fds = persistent;
            self.fd_revision = revision;
            self.restore(saved);
            result?;
            let colors = complist
                .then(|| self.get("ZLS_COLORS").or_else(|| self.get("ZLS_COLOURS")))
                .flatten()
                .map(|value| String::from_utf8_lossy(&value.scalar()).into_owned());
            self.with_prompt(false, columns, fds, |prompt| {
                matches.finish(columns, types, complist, colors.as_deref(), prompt)
            })
        } else {
            let files = if pattern && (glob_complete || base.contains("expand-or-complete")) {
                let mut source = raw.clone();
                if glob_complete {
                    let offset = source
                        .char_indices()
                        .nth(ctx.cursor - ctx.range.start)
                        .map_or(source.len(), |(i, _)| i);
                    source.insert(offset, '*');
                }
                let Some(files) = self.pattern_files(source, glob_complete, fds) else {
                    return Ok(1);
                };
                if !glob_complete {
                    if files.is_empty() {
                        return Ok(1);
                    }
                    let mut value = Vec::new();
                    for file in files {
                        value.extend(ctx.render(&file, false, true).chars());
                        value.push(' ');
                    }
                    let line = &mut self.editor.as_mut().unwrap().line;
                    line.splice(ctx.range.clone(), &value);
                    line.cursor = ctx.range.start + value.len();
                    return Ok(0);
                }
                Some(files)
            } else {
                self.legacy_matches(&ctx, true, true, fds)?.1
            };
            let Some(mut matches) = files else {
                self.editor.as_mut().unwrap().message = "Too many matches to complete".into();
                return Ok(1);
            };
            matches.sort();
            matches.dedup();
            let mut groups = Matches::default();
            groups.add(Group {
                packed,
                rows_first,
                entries: matches
                    .into_iter()
                    .map(|word| Candidate {
                        alignment: None,
                        ignored_suffix: String::new(),
                        quoted: false,
                        auto_slash: word.ends_with('/'),
                        add_space: !word.ends_with(['/', '\\']),
                        display: word.clone(),
                        quoted_display: None,
                        explicit_display: false,
                        kind: "no",
                        target_kind: "no",
                        hidden: false,
                        line: false,
                        word,
                    })
                    .collect(),
                ..Group::default()
            });
            groups.finish(columns, types, false, None, &Default::default())
        };
        *stats = rendered;
        let listing = std::mem::take(&mut stats.text);
        let editor = self.editor.as_mut().unwrap();
        // _prefix moves the right buffer to ISUFFIX. Keep those original
        // characters in the editor, including during common-prefix insertion.
        let raw_suffix: String = editor.line.text[ctx.cursor..ctx.range.end].iter().collect();
        if !raw_suffix.is_empty()
            && matches.iter().all(|m| {
                m.ignored_suffix == raw_suffix
                    || (!ctx.suffix.is_empty() && m.ignored_suffix == ctx.suffix)
            })
        {
            ctx.range.end = ctx.cursor;
            for m in &mut matches {
                m.word.truncate(m.word.len() - m.ignored_suffix.len());
            }
        }
        if matches.is_empty() {
            if list {
                editor.listing = listing;
            }
            return Ok(if editor.listing.is_empty() { 1 } else { 0 });
        }
        if matches!(base, "list-choices" | "delete-char-or-list") {
            if list {
                editor.listing = listing;
            }
            return Ok(0);
        }
        cycling |= insert == "menu" || glob_menu;
        // REC_EXACT: the only match that is the word as typed is accepted,
        // whatever else the word begins.
        let typed = format!("{}{}", ctx.prefix, ctx.suffix);
        let mut exact = matches.iter().enumerate().filter(|(_, m)| {
            m.word
                .strip_suffix('/')
                .filter(|_| m.auto_slash)
                .unwrap_or(&m.word)
                == typed
        });
        let exact = match (exact.next(), exact.next()) {
            (Some((i, _)), None) if exact_wanted && !written && matches.len() > 1 => Some(i),
            _ => None,
        };
        let unique = matches.len() == 1 || exact.is_some();
        let selected = insert
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&i| i < matches.len());
        let index = if let Some(i) = exact {
            i
        } else if base == "reverse-menu-complete" {
            matches.len() - 1
        } else {
            selected.unwrap_or(0)
        };
        if unique || cycling || selected.is_some() {
            let closed = editor.line.text.get(ctx.range.end) == Some(&'}');
            for m in &mut matches {
                if !m.add_space || parameter_word(&m.word).is_none() {
                    continue;
                }
                let close = m.word.starts_with("${") && !m.word.ends_with('}') && !closed;
                let slash = param_slash && self.names_directory(&m.word);
                if close {
                    m.word.push('}');
                }
                if slash {
                    m.word.push('/');
                    m.auto_slash = true;
                    m.add_space = false;
                }
            }
        }
        let endings = self.endings(!cycling || matches!(to_end.as_str(), "match" | "always"));
        let editor = self.editor.as_mut().unwrap();
        let menu_values = |matches: &mut Vec<Candidate>| {
            for m in matches.iter_mut() {
                m.word = ctx.render(&m.word, m.quoted, m.add_space);
            }
            std::mem::take(matches)
        };
        let (common, positions, cursor) = merged_match(matches.iter());
        let split = positions.len() > 1 && !unique && !cycling && selected.is_none();
        if insert.is_empty() && unique {
            if list {
                editor.listing = listing;
            }
            return Ok(0);
        }
        let word = if unique || cycling || selected.is_some() {
            matches[index].word.clone()
        } else {
            if insert.is_empty()
                || common.chars().count() < ctx.prefix.chars().count()
                || common.chars().count() == ctx.prefix.chars().count()
                    && (!split || common == ctx.prefix)
                || repeated
            {
                let defer = bashlist && !show_deferred && !repeated;
                if !insert.is_empty() {
                    editor.line.cursor = editor.line.cursor.max(ctx.cursor);
                    editor.completed = Some(editor.line.text.clone());
                }
                if list && !defer {
                    editor.listing = listing;
                }
                if automenu || defer {
                    editor.menu = Some(Menu {
                        endings,
                        deferred_list: defer,
                        held: None,
                        replay: None,
                        original: None,
                        pending: true,
                        index: matches.len() - 1,
                        range: ctx.range.clone(),
                        values: menu_values(&mut matches),
                        line: editor.line.text.clone(),
                        cursor: editor.line.cursor,
                    });
                }
                return Ok(if insert.is_empty() { 0 } else { list_beep });
            }
            common
        };
        let add_space = unique && matches[index].add_space;
        let mut value = ctx.render(&word, matches[index].quoted, add_space);
        if add_space {
            value.push(' ');
        }
        let chars: Vec<_> = value.chars().collect();
        let original =
            ((base == "menu-select" || select && cycling) && !unique).then(|| editor.line.clone());
        let before = editor.line.text.clone();
        editor.line.splice(ctx.range.clone(), &chars);
        let end = ctx.range.start + chars.len();
        let whole = unique || cycling || selected.is_some();
        editor.auto_suffix = whole
            .then(|| endings.suffix(&matches[index], add_space, end))
            .flatten();
        editor.completed = (!whole).then(|| editor.line.text.clone());
        // LIST_BEEP: the word is still ambiguous and a list is due.
        let settled = unique || !cycling && selected.is_some();
        let progress = !cycling && list_ambiguous && before != editor.line.text;
        let status = if settled || progress { 0 } else { list_beep };
        editor.line.cursor = if split && to_end != "always" {
            ctx.range.start + cursor
        } else {
            end
        };
        if split {
            if list && ctx.words[ctx.current] == value {
                editor.listing = listing.clone();
            }
            let mut next_ctx = ctx.clone();
            next_ctx.range.end = end;
            editor.menu = Some(Menu {
                endings,
                original: None,
                pending: true,
                replay: Some(next_ctx),
                deferred_list: false,
                held: None,
                index: matches.len() - 1,
                range: ctx.range.start..end,
                values: menu_values(&mut matches),
                line: editor.line.text.clone(),
                cursor: editor.line.cursor,
            });
        }
        editor.message.clear();
        if cycling && !unique {
            if list && base != "menu-select" && (insert == "menu" || glob_menu) && !automenu_started
            {
                editor.listing = listing;
            }
            let menu = Menu {
                endings,
                deferred_list: false,
                held: None,
                replay: None,
                original,
                pending: false,
                range: ctx.range.start..end,
                values: menu_values(&mut matches),
                index,
                line: editor.line.text.clone(),
                cursor: end,
            };
            if menu.original.is_some() {
                editor.message = menu.listing();
            }
            editor.menu = Some(menu);
        }
        Ok(status)
    }
    pub(crate) fn completion_condition(
        &mut self,
        name: &str,
        args: &[&str],
        fds: &Descriptors,
    ) -> Result<bool> {
        if self.editor.as_ref().is_none_or(|e| e.matches.is_none()) {
            return Ok(false);
        }
        if matches!(name, "after" | "between") {
            let (start, end) = match (name, args) {
                ("after", [a]) => (*a, None),
                ("between", [a, b]) => (*a, Some(*b)),
                _ => return Err(Fault::error("incorrect number of condition arguments")),
            };
            let words = self.get("words").unwrap_or_default().fields();
            let current = self
                .setting("CURRENT", "1")
                .parse::<usize>()
                .unwrap_or(1)
                .saturating_sub(1);
            if current >= words.len() {
                return Ok(false);
            }
            let before = &words[..current];
            let pat = self.pattern_argument(start, fds)?;
            let pattern = self.compile_pattern(&pat)?;
            let Some(marker) = before.iter().rposition(|w| pattern.matches(w)) else {
                return Ok(false);
            };
            if let Some(end) = end {
                let pat = self.pattern_argument(end, fds)?;
                let pattern = self.compile_pattern(&pat)?;
                if words[marker + 1..=current]
                    .iter()
                    .any(|w| pattern.matches(w))
                {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        let (nth, raw) = match args {
            [raw] => (1, *raw),
            [n, raw] => (
                self.math_word(n, fds)?.integer().unsigned_abs() as usize,
                *raw,
            ),
            _ => return Err(Fault::error("incorrect number of condition arguments")),
        };
        let pat = self.pattern_argument(raw, fds)?;
        let pattern = self.compile_pattern(&pat)?;
        let value = self.setting(if name == "prefix" { "PREFIX" } else { "SUFFIX" }, "");
        let matches = if value.is_empty() {
            usize::from(pattern.matches(b""))
        } else {
            value
                .char_indices()
                .filter(|(i, c)| {
                    let bytes = if name == "prefix" {
                        &value.as_bytes()[..i + c.len_utf8()]
                    } else {
                        &value.as_bytes()[*i..]
                    };
                    pattern.matches(bytes)
                })
                .count()
        };
        Ok(nth > 0 && matches >= nth)
    }
    /// Run `f` as zsh runs a hook or substitution function: outside the
    /// completion function, so compadd and the computil builtins refuse
    /// (zsh clears incompfunc in callhookfunc and subst_string_by_func).
    /// The widget's matches are held aside and restored afterwards.
    pub(crate) fn outside_completion<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let held = self.editor.as_mut().and_then(|e| e.matches.take());
        let out = f(self);
        if let Some(matches) = held
            && let Some(editor) = self.editor.as_mut()
        {
            editor.matches = Some(matches);
        }
        out
    }
    pub(crate) fn completion_builtin(
        &mut self,
        name: &'static str,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        if self.editor.as_ref().is_none_or(|e| e.matches.is_none()) {
            return Err(Fault {
                builtin: Some(name),
                ..Fault::error("can only be called from completion function")
            });
        }
        let mut prefix = self.setting("PREFIX", "");
        let mut suffix = self.setting("SUFFIX", "");
        if name == "compset" {
            let Some((flag, params)) = args.split_first() else {
                return Ok(1);
            };
            let number = |v: &[u8]| {
                let text = String::from_utf8_lossy(v);
                let text = text.trim_start();
                let digits = text.trim_start_matches(['+', '-']);
                let len = digits.bytes().take_while(u8::is_ascii_digit).count();
                text[..text.len() - digits.len() + len]
                    .parse::<isize>()
                    .unwrap_or(0)
            };
            if matches!(flag.as_slice(), b"-n" | b"-N" | b"-q") {
                let words = self.get("words").unwrap_or_default().fields();
                let current = self.setting("CURRENT", "1").parse::<usize>().unwrap_or(0);
                if current == 0 || current > words.len() {
                    return Ok(1);
                }
                let (selected, position) = if flag == b"-q" && params.is_empty() {
                    let line = Line {
                        text: prefix.chars().chain(suffix.chars()).collect(),
                        cursor: prefix.chars().count(),
                        ..Default::default()
                    };
                    let ctx = Context::new(&line);
                    let raw = String::from_utf8_lossy(&words[current - 1]);
                    let quote = raw.chars().next().filter(|c| matches!(c, '\'' | '"'));
                    let mut left = self.setting("QIPREFIX", "");
                    let mut right = String::new();
                    left.extend(quote);
                    left.extend(&line.text[..ctx.range.start]);
                    right.extend(&line.text[ctx.range.end..]);
                    if raw.len() > 1 && quote.is_some_and(|q| raw.ends_with(q)) {
                        right.extend(quote);
                    }
                    right.push_str(&self.setting("QISUFFIX", ""));
                    for (name, value) in [
                        ("QIPREFIX", left),
                        ("QISUFFIX", right),
                        ("PREFIX", ctx.prefix),
                        ("SUFFIX", ctx.suffix),
                    ] {
                        self.assign(name, Data::Scalar(value.into_bytes()), false, fds)?;
                    }
                    (
                        ctx.words.into_iter().map(String::into_bytes).collect(),
                        ctx.current + 1,
                    )
                } else {
                    let [first, tail @ ..] = params else {
                        return Ok(1);
                    };
                    if tail.len() > 1 || flag == b"-q" {
                        return Ok(1);
                    }
                    let (start, end) = if flag == b"-n" {
                        let index = |v: &Vec<u8>| {
                            let n = number(v);
                            if n < 0 {
                                (words.len() + 1).saturating_add_signed(n)
                            } else {
                                n as usize
                            }
                        };
                        (
                            index(first).saturating_sub(1),
                            tail.first().map_or(words.len(), index).min(words.len()),
                        )
                    } else {
                        let begin = self.compile_pattern(first)?;
                        let Some(i) = words[..current - 1].iter().rposition(|w| begin.matches(w))
                        else {
                            return Ok(1);
                        };
                        let start = i + 1;
                        let end = if let Some(last) = tail.first() {
                            let stop = self.compile_pattern(last)?;
                            (start..words.len())
                                .find(|&i| stop.matches(&words[i]))
                                .unwrap_or(words.len())
                        } else {
                            words.len()
                        };
                        (start, end)
                    };
                    if start >= current || current > end {
                        return Ok(1);
                    }
                    (words[start..end].to_vec(), current - start)
                };
                self.assign("words", Data::Array(selected), false, fds)?;
                self.assign(
                    "CURRENT",
                    Data::Scalar(position.to_string().into_bytes()),
                    false,
                    fds,
                )?;
                return Ok(0);
            }
            let (value, pname, iname, from_end) = match flag.as_slice() {
                b"-P" | b"-p" => (&mut prefix, "PREFIX", "IPREFIX", false),
                b"-S" | b"-s" => (&mut suffix, "SUFFIX", "ISUFFIX", true),
                _ => {
                    return Err(Fault {
                        builtin: Some(name),
                        ..Fault::error(match flag.as_slice() {
                            [b'-', option, ..] => format!("bad option -{}", *option as char),
                            _ => "missing option".into(),
                        })
                    });
                }
            };
            let chars: Vec<_> = value
                .char_indices()
                .map(|(i, _)| i)
                .chain([value.len()])
                .collect();
            let cut = if flag[1].is_ascii_lowercase() {
                let [count] = params else { return Ok(1) };
                let n = number(count) as usize;
                if n >= chars.len() {
                    return Ok(1);
                }
                chars[if from_end { chars.len() - 1 - n } else { n }]
            } else {
                // Positive counts start with the shortest nonempty match.
                // The default (-1) counts from the longest instead.
                let (occurrence, pat) = match params {
                    [pat] => (-1, pat),
                    [n, pat] => (number(n), pat),
                    _ => return Ok(1),
                };
                if occurrence == 0 {
                    return Ok(1);
                }
                let pattern = self.compile_pattern(pat)?;
                let mut cuts = chars.into_iter().filter(|&i| {
                    let part = if from_end {
                        &value.as_bytes()[i..]
                    } else {
                        &value.as_bytes()[..i]
                    };
                    (!part.is_empty() || value.is_empty()) && pattern.matches(part)
                });
                let n = occurrence.unsigned_abs() - 1;
                let Some(i) = (if from_end == (occurrence > 0) {
                    cuts.nth_back(n)
                } else {
                    cuts.nth(n)
                }) else {
                    return Ok(1);
                };
                i
            };
            let (a, b) = value.split_at(cut);
            let old = self.setting(iname, "");
            let (rest, ignored) = if from_end {
                (a, format!("{b}{old}"))
            } else {
                (b, format!("{old}{a}"))
            };
            self.assign(pname, Data::Scalar(rest.as_bytes().into()), false, fds)?;
            self.assign(iname, Data::Scalar(ignored.into_bytes()), false, fds)?;
            return Ok(0);
        }
        let mut arrays = false;
        let mut keys = false;
        let mut prequoted = false;
        let mut explanation = None;
        let mut group = Group::default();
        let mut hidden = false;
        let mut display_line = false;
        let mut filenames = false;
        let mut file_prefix = None;
        let mut displays = vec![];
        let mut filters = vec![];
        let mut ignored_patterns = vec![];
        let mut explicit_suffix = false;
        let mut matching = true;
        let mut matchers = Matchers::default();
        let mut match_prefix = String::new();
        let mut match_suffix = String::new();
        let mut before = self.setting("IPREFIX", "");
        let mut ignored_suffix = self.setting("ISUFFIX", "");
        // Context::render supplies the opening quote itself.
        let qleft = self.setting("QIPREFIX", "");
        let qright = self.setting("QISUFFIX", "");
        let quoted_context = qleft.starts_with(['\'', '"']);
        before.insert_str(0, if quoted_context { &qleft[1..] } else { &qleft });
        ignored_suffix.push_str(&qright);
        let mut after = String::new();
        let mut output = None;
        while let Some((arg, tail)) = args.split_first() {
            if !arg.starts_with(b"-") {
                break;
            }
            args = tail;
            if arg == b"--" || arg == b"-" {
                break;
            }
            let mut flags = arg[1..].iter().copied();
            while let Some(f) = flags.next() {
                match f {
                    b'a' => arrays = true,
                    b'k' => keys = true,
                    b'U' => matching = false,
                    b'Q' => prequoted = true,
                    b'f' => filenames = true,
                    b'n' => hidden = true,
                    b'l' => display_line = true,
                    b'e' | b'q' | b'1' | b'2' => {}
                    b'o' | b'M' | b'P' | b'S' | b'p' | b's' | b'i' | b'I' | b'J' | b'V' | b'X'
                    | b'x' | b'd' | b'D' | b'O' | b'A' | b'F' | b'W' | b'r' | b'R' => {
                        let value: Vec<u8> = if flags.len() > 0 {
                            flags.by_ref().collect()
                        } else if f == b'o' && args.first().is_none_or(|a| a.starts_with(b"-")) {
                            b"match".to_vec()
                        } else {
                            let (v, rest) = args
                                .split_first()
                                .ok_or_else(|| Fault::error("compadd: missing option argument"))?;
                            args = rest;
                            v.clone()
                        };
                        let s = String::from_utf8_lossy(&value);
                        match f {
                            b'M' => {
                                for spec in s.split_ascii_whitespace() {
                                    matchers.add(self, spec).map_err(|e| Fault {
                                        builtin: Some("compadd"),
                                        ..e
                                    })?;
                                }
                            }
                            b'p' => {
                                match_prefix.push_str(&s);
                                before.push_str(&s);
                            }
                            b's' => {
                                match_suffix.insert_str(0, &s);
                            }
                            b'P' | b'i' => before.push_str(&s),
                            b'I' => ignored_suffix.insert_str(0, &s),
                            b'S' => {
                                explicit_suffix = true;
                                after.insert_str(0, &s);
                            }
                            b'J' | b'V' => {
                                group.name = s.into_owned();
                                group.unsorted |= f == b'V';
                            }
                            b'o' => {
                                group.unsorted |= s == "nosort";
                                group.reverse |= s
                                    .split(',')
                                    .any(|v| !v.is_empty() && "reverse".starts_with(v));
                                group.numeric |= s
                                    .split(',')
                                    .any(|v| !v.is_empty() && "numeric".starts_with(v));
                                group.sort_match |= s
                                    .split(',')
                                    .any(|v| !v.is_empty() && "match".starts_with(v));
                            }
                            b'd' => displays = self.get(&s).unwrap_or_default().fields(),
                            b'W' => file_prefix = Some(self.cwd.join(word::native(&value)?)),
                            b'D' => filters.push(s.into_owned()),
                            b'F' => {
                                let patterns = if let Some(list) =
                                    s.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
                                {
                                    list.split_whitespace()
                                        .map(|p| p.as_bytes().to_vec())
                                        .collect()
                                } else {
                                    self.get(&s).unwrap_or_default().fields()
                                };
                                for pattern in patterns {
                                    ignored_patterns.push(self.compile_pattern(&pattern)?);
                                }
                            }
                            b'A' | b'O' => output = Some((f, s.into_owned())),
                            b'x' | b'X' => explanation = Some((s.into_owned(), f == b'x')),
                            _ => {}
                        }
                    }
                    _ => {
                        return Err(Fault {
                            builtin: Some(name),
                            ..Fault::error(format!("bad option: -{}", f as char))
                        });
                    }
                }
            }
        }
        let mut values = vec![];
        for v in args {
            if keys {
                if let Some(Data::Association(m)) = self.get(&String::from_utf8_lossy(v)) {
                    values.extend(m.keys().cloned());
                }
            } else if arrays {
                if let Some(a) = self.get(&String::from_utf8_lossy(v)) {
                    values.extend(a.fields());
                }
            } else {
                values.push(v.clone());
            }
        }
        let pattern = if matching
            && self.options.contains("globcomplete")
            && glob::magic(
                format!("{prefix}{suffix}").as_bytes(),
                self.options.contains("extendedglob"),
            )
            && matches!(self.get("compstate"), Some(Data::Association(state))
                if state.get(b"pattern_match".as_slice()).is_some_and(|value| !value.is_empty()))
        {
            Some(self.compile_pattern(format!("{prefix}*{suffix}").as_bytes())?)
        } else {
            None
        };
        let mut indices = vec![];
        for (i, v) in values.iter().enumerate() {
            if matching && ignored_patterns.iter().any(|p| p.matches(v)) {
                continue;
            }
            let word = String::from_utf8_lossy(v);
            let word = if prequoted {
                std::borrow::Cow::Owned(unquote(&word.chars().collect::<Vec<_>>(), false))
            } else {
                word
            };
            let core = if !matching {
                word.into_owned()
            } else if let Some(pattern) = &pattern {
                if !pattern.matches(format!("{match_prefix}{word}{match_suffix}").as_bytes()) {
                    continue;
                }
                word.into_owned()
            } else if let Some(rendered) = matchers.complete(
                &prefix,
                &suffix,
                &format!("{match_prefix}{word}{match_suffix}"),
            ) {
                let start = match_prefix.chars().count();
                rendered
                    .chars()
                    .skip(start)
                    .take(
                        rendered
                            .chars()
                            .count()
                            .saturating_sub(start + match_suffix.chars().count()),
                    )
                    .collect()
            } else {
                continue;
            };
            indices.push(i);
            let source = String::from_utf8_lossy(v);
            let insertion = if prequoted
                && (!matching || unquote(&source.chars().collect::<Vec<_>>(), false) == core)
            {
                source.as_ref()
            } else {
                &core
            };
            let mut word = format!("{before}{insertion}{match_suffix}{after}");
            let mut kind = "no";
            let mut target = "no";
            let mut auto_slash = false;
            if filenames {
                let path = match &file_prefix {
                    Some(dir) => dir.join(&core),
                    None => self.cwd.join(format!("{match_prefix}{core}")),
                };
                if !core.ends_with('/') {
                    kind = file_kind(&path);
                    if kind == "ln" {
                        target = target_kind(&path);
                    }
                }
                if !explicit_suffix && path.is_dir() && !word.ends_with('/') {
                    word.push('/');
                    auto_slash = true;
                }
            }
            word.push_str(&ignored_suffix);
            let display = displays
                .get(i)
                .map_or_else(|| core.clone(), |s| String::from_utf8_lossy(s).into_owned());
            let quoted_display = (prequoted && displays.get(i).is_none() && insertion != display)
                .then(|| insertion.to_owned());
            let alignment = (before.is_empty()
                && after.is_empty()
                && ignored_suffix.is_empty()
                && matching
                && !prequoted)
                .then(|| matchers.alignment(&prefix, &word))
                .flatten();
            group.entries.push(Candidate {
                alignment,
                quoted: prequoted,
                ignored_suffix: ignored_suffix.clone(),
                add_space: !explicit_suffix && !auto_slash && !quoted_context,
                auto_slash,
                word,
                display,
                quoted_display,
                explicit_display: displays.get(i).is_some(),
                kind,
                target_kind: target,
                hidden,
                line: display_line && displays.get(i).is_some(),
            });
        }
        let status = i32::from(indices.is_empty());
        if !filters.is_empty() || output.is_some() {
            for p in filters {
                let Some(Data::Array(original)) = self.get(&p) else {
                    continue;
                };
                let kept = indices
                    .iter()
                    .filter_map(|&i| original.get(i).cloned())
                    .collect();
                self.assign(&p, Data::Array(kept), false, fds)?;
            }
            if let Some((flag, p)) = output {
                let kept = if flag == b'O' {
                    indices.iter().map(|&i| values[i].clone()).collect()
                } else {
                    group
                        .entries
                        .into_iter()
                        .map(|m| m.word.into_bytes())
                        .collect()
                };
                self.assign(&p, Data::Array(kept), false, fds)?;
            }
        } else {
            if let Some((s, always)) = explanation
                && (always || status == 0)
            {
                group
                    .explanations
                    .push((s, (!always).then_some(indices.len())));
            }
            let mode = match self.get("compstate") {
                Some(Data::Association(state)) => state
                    .get(b"list".as_slice())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .unwrap_or_default(),
                _ => String::new(),
            };
            group.packed = mode.split_ascii_whitespace().any(|word| word == "packed");
            group.rows_first = mode.split_ascii_whitespace().any(|word| word == "rows");
            let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
            let types = self.options.contains("listtypes");
            let editor = self.editor.as_deref_mut().unwrap();
            let m = editor.matches.as_mut().unwrap();
            m.add(group);
            let n = m.words().count();
            let lines = m.list_lines(columns, types);
            if n > 0 {
                let start = Context::new(&editor.line).range.start;
                let entries = m.groups.iter().flat_map(|g| g.entries.iter());
                let (mut common, positions, _) = merged_match(entries.clone());
                // Text the function set aside belongs to every match alike.
                let ignored = entries.clone().map(|m| m.ignored_suffix.as_str());
                let ignored = common_prefix(ignored);
                if !ignored.is_empty() {
                    let words = entries.map(|m| m.word.strip_suffix(ignored).unwrap_or(&m.word));
                    common = common_prefix(words).to_owned() + ignored;
                }
                let pos = positions
                    .iter()
                    .map(|i| (start + i).to_string())
                    .collect::<Vec<_>>()
                    .join(":");
                // The _prefix completer compares this with what was typed.
                self.assign(
                    "compstate[unambiguous]",
                    Data::Scalar(common.into_bytes()),
                    false,
                    fds,
                )?;
                self.assign(
                    "compstate[insert_positions]",
                    Data::Scalar(pos.into_bytes()),
                    false,
                    fds,
                )?;
            }
            self.assign(
                "compstate[list_lines]",
                Data::Scalar(lines.to_string().into_bytes()),
                false,
                fds,
            )?;
            self.assign(
                "compstate[nmatches]",
                Data::Scalar(n.to_string().into_bytes()),
                false,
                fds,
            )?;
        }
        Ok(status)
    }
}

#[cfg(test)]
mod y01 {
    use super::super::editor::{Editor, Memory};
    use super::*;
    use std::sync::Arc;

    fn line(text: &str) -> Line {
        Line {
            text: text.chars().collect(),
            cursor: text.chars().count(),
            ..Line::default()
        }
    }

    // Returns the line, listing and message after each widget.
    fn run(setup: &str, text: &str, widgets: &[&str]) -> Vec<(String, String, String)> {
        run_at(setup, text, text.chars().count(), widgets)
    }

    fn run_at(
        setup: &str,
        text: &str,
        cursor: usize,
        widgets: &[&str],
    ) -> Vec<(String, String, String)> {
        let dir = tempfile::tempdir().unwrap();
        let fds: Descriptors = (0..3)
            .map(|i| (i, Some(Arc::new(tempfile::tempfile().unwrap()))))
            .collect();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        assert_eq!(sh.evaluate(setup.as_bytes(), "test", &fds).unwrap(), 0);
        sh.editor = Some(crate::Shared::new(Editor::new(
            text,
            "",
            1,
            Memory::default(),
            false,
            false,
        )));
        sh.editor.as_mut().unwrap().line.cursor = cursor;
        let mut out = vec![];
        for w in widgets {
            // "key:X" answers a waiting question with the one key X.
            if let Some(k) = w.strip_prefix("key:") {
                let e = sh.editor.as_mut().unwrap();
                assert!(e.listmax_asking());
                e.answer_listmax(k.bytes().next());
            } else {
                let _ = sh.complete(w, Some(b"_item"), &fds).unwrap();
            }
            let e = sh.editor.as_mut().unwrap();
            out.push((
                e.line.text.iter().collect(),
                std::mem::take(&mut e.listing),
                e.message.clone(),
            ));
        }
        out
    }

    #[test]
    fn completion_option_errors_use_the_invoked_builtin() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        let mut editor = Editor::new("", "", 1, Memory::default(), false, false);
        editor.matches = Some(Default::default());
        sh.editor = Some(crate::Shared::new(editor));
        for (name, message) in [("compadd", "bad option: -@"), ("compset", "bad option -@")] {
            let err = sh
                .completion_builtin(name, &[b"-@".to_vec()], &fds)
                .unwrap_err();
            assert_eq!(
                (err.builtin, err.code, err.message.as_str()),
                (Some(name), 1, message)
            );
        }
    }

    #[test]
    fn command_position_inside_substitutions() {
        for (text, word) in [
            ("print $(zt", "zt"),
            ("print \"$(zt", "zt"),
            ("print `zt", "zt"),
            ("print $(ls; zt", "zt"),
            ("print $(a) zt", "$(a) zt"),
        ] {
            let ctx = Context::new(&line(text));
            let command = word == "zt";
            assert_eq!(ctx.command_position(None), command, "{text}");
            assert_eq!(ctx.prefix, "zt", "{text}");
            assert_eq!(ctx.quote, None, "{text}");
        }
        let ctx = Context::new(&line("print \\$(zt"));
        assert!(!ctx.command_position(None));
        let ctx = Context::new(&line("print '$(zt"));
        assert!(!ctx.command_position(None));
    }

    #[test]
    fn inserted_matches_are_quoted_like_zsh() {
        let unquoted = Context::new(&line("print a"));
        assert_eq!(
            unquoted.render("a b{c}$d;'\"", false, true),
            r#"a\ b\{c\}\$d\;\'\""#
        );
        let single = Context::new(&line("print 'a"));
        assert_eq!(single.render("a b'c$", false, true), "'a b'\\''c$'");
        let double = Context::new(&line("print \"a"));
        assert_eq!(
            double.render("a b\"$`\\", false, true),
            "\"a b\\\"\\$\\`\\\\\""
        );
        // Typed escapes are removed before matching, braces included.
        assert_eq!(Context::new(&line("print a\\{b")).prefix, "a{b");
    }

    #[test]
    fn dynamic_directory_keeps_closing_bracket() {
        let out = run_at(
            "_item() { compset -p 2; compadd -- place1 place2; }",
            ": ~[]",
            4,
            &["complete-word"],
        );
        assert_eq!(out[0].0, ": ~[place]");
    }

    #[test]
    fn directory_name_hook_runs_outside_the_completion_function() {
        // _expand expands ~[...] while completing; zsh runs the hook with
        // incompfunc cleared, so its compadd adds nothing to the widget.
        let out = run(
            "zsh_directory_name() { compadd -- bogus; reply=(/x); }
             _item() { : ~[x]; compadd -- place1 place2; }",
            ": ",
            &["complete-word"],
        );
        assert_eq!(out[0].0, ": place");
        // The widget's own compadd still works after the hook returns.
        let out = run(
            "zsh_directory_name() { reply=(/x); }
             _item() { : ~[x]; compadd -- place1 place2; }",
            ": ",
            &["complete-word"],
        );
        assert_eq!(out[0].0, ": place");
    }

    #[test]
    fn multibyte_prefix_counts_characters() {
        // The typed ß (two bytes) matches s; the common text sa is longer
        // by characters but has the same number of bytes.
        let out = run(
            "_item() { compadd -M 'm:ß=s' -- sa1 sa2; }",
            "print ß",
            &["complete-word"],
        );
        assert_eq!(out[0].0, "print sa");
    }

    #[test]
    fn multibyte_path_prefix_preserves_neighbors() {
        for (before, directory, stem, completion, after) in [
            ("print 左  ", "café noir/", "é", "été.txt", "  右"),
            ("print 'a b' ", "日本 語/", "日本", "日本語.md", "\t終"),
            ("print 🐾 ", "📁 x/", "a🚀", "a🚀 notes", "  'é é'"),
        ] {
            // Move the directory to IPREFIX, then match only the typed basename.
            let setup = format!(
                "_item() {{ compset -p {} && compadd -- '{completion}' other; }}",
                directory.chars().count()
            );
            for quote in ["'", "\"", ""] {
                let path = |name: &str| {
                    let raw = format!("{directory}{name}");
                    if quote.is_empty() {
                        raw.replace(' ', "\\ ")
                    } else {
                        format!("{quote}{raw}{quote}")
                    }
                };
                let typed = path(stem);
                let text = format!("{before}{typed}{after}");
                let cursor = before.chars().count() + typed.chars().count() - quote.len();
                let out = run_at(&setup, &text, cursor, &["complete-word"]);
                // A unique completion adds one space before the original whitespace.
                let expected = format!("{before}{} {after}", path(completion));
                assert_eq!(out[0].0, expected, "{text:?}");
            }
        }
    }

    #[test]
    fn long_listings_ask_before_showing() {
        let setup = "_item() { compadd -- w{1..30}; }";
        let shown = run(
            &format!("{setup}; LISTMAX=40"),
            "print w",
            &["list-choices"],
        );
        assert!(shown[0].1.contains("w30"));
        let out = run(
            &format!("{setup}; LISTMAX=20"),
            "print w",
            &["list-choices", "list-choices"],
        );
        assert!(out[0].1.is_empty());
        assert!(
            out[0]
                .2
                .starts_with("zsh: do you wish to see all 30 possibilities")
        );
        assert!(out[1].1.contains("w30"));
        assert!(out[1].2.is_empty());
        let lines = run(
            &format!("{setup}; LISTMAX=0; LINES=3; COLUMNS=10"),
            "print w",
            &["list-choices"],
        );
        assert!(lines[0].1.is_empty(), "{:?}", lines[0]);
        assert!(lines[0].2.contains("30 possibilities"));
    }

    #[test]
    fn listmax_question_reads_one_key() {
        let setup = "_item() { compadd -- w{1..30}; }; LISTMAX=20";
        for key in ["y", "Y", "\t"] {
            let out = run(setup, "print w", &["list-choices", &format!("key:{key}")]);
            assert!(out[1].1.contains("w30"), "{key:?}");
            assert!(out[1].2.is_empty());
            assert_eq!(out[1].0, "print w");
        }
        for key in ["n", " ", "\r", "\x03", "x"] {
            let out = run(
                setup,
                "print w",
                &["list-choices", &format!("key:{key}"), "list-choices"],
            );
            assert!(out[1].1.is_empty(), "{key:?}");
            assert!(out[1].2.is_empty());
            assert_eq!(out[1].0, "print w");
            // Dismissed: the next completion asks afresh.
            assert!(out[2].2.contains("30 possibilities"));
        }
    }
}
