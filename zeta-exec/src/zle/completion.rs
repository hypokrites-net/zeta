// Completion parameters, compadd and insertion follow Src/Zle/complete.c,
// compcore.c and compresult.c. Copyright (c) 1999 Sven Wischnowsky.
// See THIRD-PARTY-NOTICES.md.
use super::display::visible;
use super::editor::Line;
use super::listing::{
    Alignment, Candidate, Duplicates, Group, Listing, Matches, Pager, file_kind, target_kind,
};
use crate::*;
use std::ops::Range;
mod commands;
mod legacy;
pub(crate) use legacy::Controls;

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
        ending: Ending::default(),
        raw: Raw::default(),
        keep_quote: false,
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
            subscripts: true,
            remove_chars: String::new(),
            space_chars: String::new(),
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
/// What compadd or compctl says about the end of its matches.
#[derive(Clone, Default)]
pub(super) struct Ending {
    /// The characters -S put behind the match.
    pub explicit: Option<usize>,
    /// -q, -r or -R: the next key may take them back.
    pub remove: bool,
    /// -r: the characters that do.
    pub keys: Option<std::sync::Arc<str>>,
    /// -R: the function that decides.
    pub function: Option<std::sync::Arc<[u8]>>,
}

/// The parts of a match that are inserted as they are, without quoting, in
/// bytes of its word.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Raw {
    /// Where -i and -P begin, behind IPREFIX, and their length.
    start: usize,
    before: usize,
    /// -S, and -I behind it.
    suffix: usize,
    ignored: usize,
    /// ISUFFIX, the end of the word.
    rest: usize,
}

/// The characters before the cursor that the next key may take back, as
/// makesuffixstr and iremovesuffix (Src/Zle/zle_misc.c) keep them.
#[derive(Clone, Default)]
pub(super) struct Suffix {
    /// The first rule from the end that speaks of a character decides.
    rules: Vec<SuffixRule>,
    pub length: usize,
    /// A key that inserts nothing takes it back.
    without_text: bool,
}
#[derive(Clone)]
struct SuffixRule {
    range: (char, char),
    /// Every other character removes the suffix.
    inverted: bool,
    /// A space takes the place of the suffix.
    space: bool,
    length: usize,
}
impl Suffix {
    fn rule(&mut self, chars: &str, space: bool, length: usize) {
        self.rules.extend(chars.chars().map(|c| SuffixRule {
            range: (c, c),
            inverted: false,
            space,
            length,
        }));
    }

    /// `keys` as -r takes it: a list or ranges, inverted by ^ or !, with \-
    /// for the keys that insert nothing.
    fn from_keys(keys: &str, length: usize) -> Self {
        let (inverted, keys) = match keys.strip_prefix(['^', '!']) {
            Some(rest) => (true, rest),
            None => (false, keys),
        };
        let (keys, minus) = super::keymap::suffix_keys(keys);
        let mut rules = vec![];
        let mut rest = keys.as_slice();
        while let Some((&first, tail)) = rest.split_first() {
            let (last, tail) = match tail {
                ['-', last, tail @ ..] => (*last, tail),
                _ => (first, tail),
            };
            rules.push(SuffixRule {
                range: (first, last),
                inverted,
                space: false,
                length,
            });
            rest = tail;
        }
        Self {
            rules,
            length,
            without_text: minus != inverted,
        }
    }

    /// How much `key` removes, and whether a space replaces it. None stands
    /// for a widget that inserts nothing.
    fn removed_by(&self, key: Option<char>) -> (usize, bool) {
        let Some(key) = key else {
            return (self.length * usize::from(self.without_text), false);
        };
        let mut otherwise = 0;
        for rule in self.rules.iter().rev() {
            if (rule.range.0..=rule.range.1).contains(&key) {
                return if rule.inverted {
                    (0, false)
                } else {
                    (rule.length, rule.space)
                };
            }
            if rule.inverted {
                otherwise = rule.length;
            }
        }
        (otherwise, false)
    }
}

/// How the options shape the end of an inserted match.
#[derive(Clone)]
struct Endings {
    remove_slash: bool,
    parameter_keys: bool,
    subscripts: bool,
    /// ZLE_REMOVE_SUFFIX_CHARS and ZLE_SPACE_SUFFIX_CHARS.
    remove_chars: String,
    space_chars: String,
    /// False while a menu runs from inside a word: its matches keep their
    /// suffix unless ALWAYS_TO_END is set.
    removable: bool,
}
impl Endings {
    fn made_by(&self, ending: &Ending, length: usize) -> Suffix {
        if ending.function.is_some() {
            return Suffix {
                length,
                ..Default::default()
            };
        }
        if let Some(keys) = &ending.keys {
            return Suffix::from_keys(keys, length);
        }
        let mut suffix = Suffix {
            length,
            without_text: true,
            ..Default::default()
        };
        suffix.rule(&self.remove_chars, false, length);
        suffix.rule(&self.space_chars, true, length);
        suffix
    }

    /// What `candidate`, just inserted, leaves for the next key (do_single
    /// in Src/Zle/compresult.c).
    fn suffix(&self, candidate: &Candidate, space: bool) -> Option<Suffix> {
        if !self.removable {
            return None;
        }
        let ending = &candidate.ending;
        if let Some(length) = ending.explicit {
            if !ending.remove {
                return None;
            }
            let mut suffix = self.made_by(ending, length);
            if length == 1 {
                let text = candidate.word.strip_suffix(&candidate.ignored_suffix);
                let last = text.unwrap_or(&candidate.word).chars().next_back()?;
                suffix.rule(last.encode_utf8(&mut [0; 4]), false, 1);
            }
            return Some(suffix);
        }
        let mut suffix = if space {
            self.made_by(ending, 1)
        } else if !candidate.auto_slash {
            return None;
        } else if ending.keys.is_some() || ending.function.is_some() {
            self.made_by(ending, 1)
        } else if self.remove_slash {
            let mut suffix = self.made_by(ending, 1);
            suffix.rule("/", false, 1);
            suffix
        } else {
            Suffix::default()
        };
        if self.parameter_keys && parameter_word(&candidate.word).is_some() {
            if candidate.word.starts_with("${") {
                suffix.rule(":[#%?-+=", false, 2);
            } else if self.subscripts {
                suffix.rule(":[", false, 1);
            }
        }
        Some(suffix)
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
    /// Note what `candidate` leaves behind it for the next key.
    fn leave_suffix(&mut self, endings: &Endings, candidate: &Candidate, space: bool) {
        self.auto_suffix = endings.suffix(candidate, space);
        if self.auto_suffix.is_some()
            && (candidate.ending.explicit.is_some() || space || candidate.auto_slash)
            && let Some(function) = &candidate.ending.function
        {
            self.suffix_function = Some(function.clone());
        }
    }

    fn leave_menu_suffix(&mut self, menu: &Menu) {
        self.leave_suffix(&menu.endings, &menu.values[menu.index], false);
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

    fn can_accept_menu(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| {
            !m.pending
                && !m.values.is_empty()
                && m.line == self.line.text
                && m.cursor == self.line.cursor
        })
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
                self.leave_menu_suffix(&menu);
                self.message = menu.listing();
                self.menu = Some(menu);
                true
            }
            _ => false,
        }
    }
}
#[derive(Clone, Default)]
pub(super) struct Previous {
    line: Vec<char>,
    cursor: usize,
    shown: bool,
    inserted: Option<usize>,
    matches: Matches,
}

#[derive(Default, Clone)]
struct Matchers {
    rules: Vec<Rule>,
    anchors: Vec<Anchor>,
    skip_left: bool,
    stopped: bool,
}

#[derive(Clone)]
struct Anchor {
    boundary: Atom,
    left: Option<Atom>,
    multiple: bool,
}

#[derive(Clone)]
enum Atom {
    Literal(char),
    Any,
    Set(pattern::Pattern),
    Correspondence(Vec<Member>),
}

// Ranges occupy one ordinal per character, named classes one ordinal total.
// Keep the ranges compressed even for non-ASCII endpoints.
#[derive(Clone)]
enum Member {
    Range(char, char),
    Named(String, pattern::Pattern),
}

/// The argument of compadd -o: names of orders, each cut short at will.
fn parse_order(names: &[u8]) -> Option<Group> {
    let mut found = Group::default();
    for name in names.split(|&b| b == b',') {
        let is = |full: &str, least| name.len() >= least && full.as_bytes().starts_with(name);
        if is("reverse", 3) {
            found.reverse = true;
        } else if is("numeric", 3) {
            found.numeric = true;
        } else if is("match", 3) {
            found.sort_match = true;
        } else if is("nosort", 2) {
            found.unsorted = true;
        } else {
            return None;
        }
    }
    Some(found)
}

fn ordinal(members: &[Member], c: char) -> Option<(usize, &str)> {
    let mut index = 0;
    for member in members {
        match member {
            Member::Range(a, b) => {
                if (*a..=*b).contains(&c) {
                    return Some((index + c as usize - *a as usize, ""));
                }
                index += (1 + *b as usize).saturating_sub(*a as usize);
            }
            Member::Named(name, pattern) => {
                if pattern.matches(c.encode_utf8(&mut [0; 4]).as_bytes()) {
                    return Some((index, name));
                }
                index += 1;
            }
        }
    }
    None
}

fn accepts(atom: &Atom, c: char) -> bool {
    match atom {
        Atom::Any => true,
        Atom::Literal(v) => *v == c,
        Atom::Set(p) => p.matches(c.encode_utf8(&mut [0; 4]).as_bytes()),
        Atom::Correspondence(items) => ordinal(items, c).is_some(),
    }
}

fn corresponds(a: &Atom, b: &Atom, x: char, y: char) -> bool {
    if let (Atom::Correspondence(left), Atom::Correspondence(right)) = (a, b) {
        let (Some((i, l)), Some((j, r))) = (ordinal(left, x), ordinal(right, y)) else {
            return false;
        };
        i == j
            && (!matches!((l, r), ("upper" | "lower", "upper" | "lower"))
                || if l == r {
                    x == y
                } else {
                    x.to_lowercase().eq(y.to_lowercase())
                })
    } else {
        accepts(a, x) && accepts(b, y)
    }
}

#[derive(Clone)]
struct Rule {
    kind: char,
    keep: bool,
    left: Vec<Atom>,
    right: Vec<Atom>,
    line: Vec<Atom>,
    word: Vec<Atom>,
    stars: usize,
}

fn fits(atoms: &[Atom], s: &[char]) -> bool {
    atoms.len() <= s.len() && atoms.iter().zip(s).all(|(a, &c)| accepts(a, c))
}

fn sequence(shell: &Shell<'_>, src: &mut &str, delimiters: &str) -> Result<Vec<Atom>> {
    let mut atoms = vec![];
    let unterminated = || Fault::error("unterminated character class");
    while let Some(c) = src.chars().next() {
        if delimiters.contains(c) || c.is_ascii_whitespace() {
            break;
        }
        let start = *src;
        *src = &src[c.len_utf8()..];
        atoms.push(match c {
            '?' => Atom::Any,
            '\\' => {
                let ch = src
                    .chars()
                    .next()
                    .ok_or_else(|| Fault::error("missing quoted character"))?;
                *src = &src[ch.len_utf8()..];
                Atom::Literal(ch)
            }
            '[' | '{' => {
                let close = if c == '[' { ']' } else { '}' };
                let mut members = vec![];
                let mut first = true;
                loop {
                    if (!first || c == '{') && src.starts_with(close) {
                        *src = &src[1..];
                        break;
                    }
                    first = false;
                    if let Some(named) = src.strip_prefix("[:")
                        && let Some((name, tail)) = named.split_once(":]")
                    {
                        if c == '{' {
                            members.push(Member::Named(
                                name.into(),
                                shell.compile_pattern(format!("[[:{name}:]]").as_bytes())?,
                            ));
                        }
                        *src = tail;
                        continue;
                    }
                    let mut a = src.chars().next().ok_or_else(unterminated)?;
                    *src = &src[a.len_utf8()..];
                    if a == '\\' {
                        a = src.chars().next().ok_or_else(unterminated)?;
                        *src = &src[a.len_utf8()..];
                    }
                    if c == '{' {
                        let mut b = a;
                        if let Some(last) = src.strip_prefix('-').and_then(|s| s.chars().next())
                            && last != close
                        {
                            b = last;
                            *src = &src[1 + b.len_utf8()..];
                        }
                        members.push(Member::Range(a, b));
                    }
                }
                if c == '{' {
                    Atom::Correspondence(members)
                } else {
                    Atom::Set(shell.compile_pattern(&start.as_bytes()[..start.len() - src.len()])?)
                }
            }
            _ => Atom::Literal(c),
        });
    }
    Ok(atoms)
}

impl Matchers {
    // Keep matcher boundaries so common text after an ambiguous stretch can
    // still be inserted. Each boundary carries the character typed there.
    fn alignment(&self, prefix: &str, word: &str) -> Option<Alignment> {
        if self.anchors.is_empty()
            && !self
                .rules
                .iter()
                .any(|r| r.kind == 'm' && !r.keep && r.line.len() == 1 && r.word.len() == 1)
        {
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
            // A coanchor can also be the final point of agreement, when
            // no independent separator is available to close the gap.
            let anchor = anchor
                || self.anchors.iter().all(|a| a.left.is_some())
                    && self.anchors.iter().any(|a| accepts(&a.boundary, c));
            conditional_gap |= !anchor
                && i > start
                && self
                    .anchors
                    .iter()
                    .any(|a| a.left.is_some() && accepts(&a.boundary, c));
            parts.last_mut()?.1.push_str(&word[start..i]);
            if anchor
                || self.rules.iter().any(|r| {
                    r.kind == 'm'
                        && !r.keep
                        && r.line.len() == 1
                        && r.word.len() == 1
                        && accepts(&r.line[0], c)
                })
            {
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
        // With one-way substitutions, only the typed character can be
        // preferred. The remaining text must agree across all candidates.
        if let Some(c) = parts.last()?.0
            && self.rules.iter().any(|r| {
                r.kind == 'm'
                    && !r.keep
                    && r.line.len() == 1
                    && r.word.len() == 1
                    && accepts(&r.line[0], c)
                    && !accepts(&r.word[0], c)
            })
        {
            parts.push((None, String::new()));
        }
        // Literal replacements can supply the spelling for untyped
        // characters as well, e.g. p=P when joining Apple and APPLE.
        let literal_start = start;
        for w in word[start..].chars() {
            let Some(preferred) = self.rules.iter().find_map(|r| {
                if r.kind == 'm'
                    && !r.keep
                    && let ([Atom::Literal(x)], [Atom::Literal(y)]) = (&r.line[..], &r.word[..])
                    && (w == *x || w == *y)
                {
                    Some(*x)
                } else {
                    None
                }
            }) else {
                break;
            };
            parts.push((Some(preferred), w.to_string()));
            start += w.len_utf8();
        }
        if start > literal_start {
            // Agreement on the spelling of a substituted character cannot
            // choose between the two different tails following it.
            parts.push((None, String::new()));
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
    fn add(&mut self, shell: &Shell<'_>, mut specs: &str) -> Result<()> {
        while !self.stopped && !specs.trim_start().is_empty() {
            specs = specs.trim_start();
            let code = specs.chars().next().unwrap();
            let kind = code.to_ascii_lowercase();
            if !"mlrbex".contains(kind) || code == 'X' {
                return Err(Fault::error(format!(
                    "unknown match specification character `{code}'"
                )));
            }
            specs = specs[code.len_utf8()..]
                .strip_prefix(':')
                .ok_or_else(|| Fault::error("missing colon"))?;
            if code == 'x' {
                self.stopped = true;
                break;
            }
            if specs.is_empty() || specs.starts_with(char::is_whitespace) {
                return Err(Fault::error("missing patterns"));
            }
            let (left, line, right) = if matches!(kind, 'l' | 'r') {
                let first = sequence(shell, &mut specs, "|=")?;
                specs = specs
                    .strip_prefix('|')
                    .ok_or_else(|| Fault::error("missing anchor"))?;
                let second = sequence(shell, &mut specs, "|=")?;
                if let Some(tail) = specs.strip_prefix('|') {
                    specs = tail;
                    (first, second, sequence(shell, &mut specs, "=")?)
                } else if kind == 'l' {
                    (first, second, vec![])
                } else {
                    (vec![], first, second)
                }
            } else {
                (vec![], sequence(shell, &mut specs, "=")?, vec![])
            };
            specs = specs
                .strip_prefix('=')
                .ok_or_else(|| Fault::error("missing word pattern"))?;
            let stars = if kind != 'm' && specs.starts_with("**") {
                2
            } else {
                usize::from(kind != 'm' && specs.starts_with('*'))
            };
            specs = &specs[stars..];
            let word = sequence(shell, &mut specs, "")?;
            if stars > 0 && !word.is_empty() {
                return Err(Fault::error("invalid wildcard pattern"));
            }
            if stars > 0 && line.is_empty() {
                if kind == 'r' && right.len() == 1 && left.len() <= 1 {
                    self.anchors.push(Anchor {
                        boundary: right[0].clone(),
                        left: left.first().cloned(),
                        multiple: stars == 2,
                    });
                }
                self.skip_left |= matches!(kind, 'l' | 'b') && left.is_empty() && right.is_empty();
            }
            self.rules.push(Rule {
                kind,
                keep: code.is_uppercase(),
                left,
                right,
                line,
                word,
                stars,
            });
        }
        Ok(())
    }

    fn spelling(&self, line: char, word: char) -> Option<char> {
        if line == word {
            return Some(word);
        }
        self.rules.iter().find_map(|r| {
            if r.kind == 'm'
                && let ([a], [b]) = (&r.line[..], &r.word[..])
                && corresponds(a, b, line, word)
            {
                Some(if r.keep { line } else { word })
            } else {
                None
            }
        })
    }

    fn complete(&self, prefix: &str, suffix: &str, word: &str) -> Option<String> {
        if self.rules.is_empty() {
            return (word.strip_prefix(prefix)?.ends_with(suffix)).then(|| word.into());
        }
        let candidate: Vec<_> = word.chars().collect();
        let (mut result, start) =
            self.side(&prefix.chars().collect::<Vec<_>>(), &candidate, false)?;
        let ending = self.side(
            &suffix.chars().collect::<Vec<_>>(),
            &candidate[start..],
            true,
        );
        if let Some((tail, n)) = ending {
            result.extend(&candidate[start..candidate.len() - n]);
            result.push_str(&tail);
            return Some(result);
        }
        if !self.anchors.is_empty() {
            let (mut joined, n) = self.side(
                &prefix.chars().chain(suffix.chars()).collect::<Vec<_>>(),
                &candidate,
                false,
            )?;
            joined.extend(&candidate[n..]);
            return Some(joined);
        }
        None
    }

    // Walk from the outside toward the cursor. A state records the number
    // of characters consumed on each side, not byte offsets. Backtracking
    // across an exact run is necessary for optional prefixes such as "no".
    fn side(&self, line: &[char], word: &[char], reverse: bool) -> Option<(String, usize)> {
        #[derive(Clone, Copy)]
        struct Step {
            i: usize,
            j: usize,
            keep: bool,
            parent: usize,
        }
        let mut pending = vec![Step {
            i: 0,
            j: 0,
            keep: false,
            parent: 0,
        }];
        let mut visited = std::collections::BTreeSet::new();
        let mut path = vec![];
        let mut budget = MATCH_STATES;
        let span = |len: usize, start: usize, end: usize| {
            if reverse {
                len - end..len - start
            } else {
                start..end
            }
        };
        while let Some(step) = pending.pop() {
            let Step { i, j, .. } = step;
            if !visited.insert((i, j)) {
                continue;
            }
            let parent = path.len();
            path.push(step);
            if i == line.len() {
                let mut chars = Vec::new();
                let mut current = step;
                while current.i != 0 || current.j != 0 {
                    let prev = path[current.parent];
                    let part = if current.keep {
                        &line[span(line.len(), prev.i, current.i)]
                    } else {
                        &word[span(word.len(), prev.j, current.j)]
                    };
                    if reverse {
                        chars.extend_from_slice(part)
                    } else {
                        chars.extend(part.iter().rev().copied())
                    }
                    current = prev;
                }
                if !reverse {
                    chars.reverse();
                }
                return Some((chars.into_iter().collect(), j));
            }
            // The stack is LIFO. Prefer exact spelling, then earlier specs,
            // then the shortest gap that permits the rest to match.
            for r in self.rules.iter().rev() {
                let end = i + r.line.len();
                if end > line.len() {
                    continue;
                }
                let range = span(line.len(), i, end);
                let typed = &line[range.clone()];
                if !fits(&r.line, typed)
                    || range.start < r.left.len()
                    || !fits(&r.left, &line[range.start - r.left.len()..])
                    || !fits(&r.right, &line[range.end..])
                {
                    continue;
                }
                let left = matches!(r.kind, 'b' | 'l');
                let anchor = if left { &r.left } else { &r.right };
                if r.kind != 'm' && anchor.is_empty() {
                    if left == reverse {
                        continue;
                    }
                    if matches!(r.kind, 'b' | 'e') {
                        if (if r.keep { j } else { i }) != 0 {
                            continue;
                        }
                    } else if i != 0 || j != 0 {
                        continue;
                    }
                }
                let min = if r.stars == 0 {
                    r.word.len()
                } else {
                    usize::from(typed.is_empty())
                };
                let mut max = if r.stars == 0 { min } else { word.len() - j };
                if r.stars == 1 && !anchor.is_empty() {
                    for n in 0..max {
                        let at = span(word.len(), j + n, j + n + 1).start;
                        if fits(anchor, &word[at..]) {
                            max = n;
                            break;
                        }
                    }
                }
                if min > max || j + max > word.len() {
                    continue;
                }
                for n in (min..=max).rev() {
                    if n == 0 && end == i {
                        continue;
                    }
                    let matched = span(word.len(), j, j + n);
                    let part = &word[matched.clone()];
                    if r.stars == 0 && !anchor.is_empty() {
                        // For fixed-width replacements zsh tests both the anchor and
                        // the coanchor on the candidate side of the substitution.
                        let width = r.left.len() + r.right.len();
                        if left {
                            if matched.start < width
                                || !fits(&r.left, &word[matched.start - r.left.len()..])
                                || !fits(&r.right, &word[matched.start - width..])
                            {
                                continue;
                            }
                        } else if !fits(&r.right, &word[matched.end..])
                            || !r.left.is_empty()
                                && (matched.end < width
                                    || !fits(&r.left, &word[matched.end - width..]))
                        {
                            continue;
                        }
                    }
                    if r.stars == 0
                        && (!fits(&r.word, part)
                            || r.line
                                .iter()
                                .zip(&r.word)
                                .zip(typed.iter().zip(part))
                                .any(|((a, b), (&x, &y))| !corresponds(a, b, x, y)))
                    {
                        continue;
                    }
                    budget = budget.checked_sub(1)?;
                    pending.push(Step {
                        i: end,
                        j: j + n,
                        keep: r.keep,
                        parent,
                    });
                }
            }
            if j < word.len()
                && line[span(line.len(), i, i + 1)] == word[span(word.len(), j, j + 1)]
            {
                pending.push(Step {
                    i: i + 1,
                    j: j + 1,
                    keep: false,
                    parent,
                });
            }
        }
        None
    }
}

pub(super) fn display_only(m: &Candidate) -> bool {
    m.word.is_empty() && m.explicit_display && !m.add_space && m.quoted
}

fn display_candidate(display: String, line: bool) -> Candidate {
    Candidate {
        alignment: None,
        word: String::new(),
        display,
        quoted: true,
        ignored_suffix: String::new(),
        quoted_display: None,
        explicit_display: true,
        kind: "no",
        target_kind: "no",
        hidden: false,
        line,
        add_space: false,
        auto_slash: false,
        ending: Ending::default(),
        raw: Raw::default(),
        keep_quote: false,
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
    suffix: &str,
) -> (String, Vec<usize>, usize) {
    // With COMPLETE_IN_WORD the unchanged right-hand side belongs after
    // the insertion gap, even when the left-hand common prefix is empty.
    if !suffix.is_empty()
        && candidates.clone().nth(1).is_some()
        && candidates
            .clone()
            .all(|m| m.alignment.is_none() && m.word.ends_with(suffix))
    {
        let common = common_prefix(candidates.map(|m| m.word.strip_suffix(suffix).unwrap()));
        let cursor = common.chars().count();
        return (
            format!("{common}{suffix}"),
            vec![cursor, cursor + suffix.chars().count()],
            cursor,
        );
    }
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
    /// BANG_HIST: a `!` in double quotes calls the history.
    bang: bool,
    /// The word is a name in a `${` that is still open and stands before it.
    open_brace: bool,
    /// Text or a quote stands before the `$` of the name.
    glued: bool,
    /// The name is in a `${` within another.
    nested: bool,
}

/// Where the cursor is in a parameter expansion that is still open.
enum Place<'a> {
    /// In the name, which starts at this byte.
    Name(usize),
    /// In the subscript of this parameter, which starts at this byte.
    Subscript(&'a str, usize),
    /// In the flags before the name or in the modifiers after it.
    Other,
}

struct Reference<'a> {
    /// The byte of the `$`.
    dollar: usize,
    brace: bool,
    place: Place<'a>,
}

/// The parameter expansion that a word ends in, as in `check_param` of zsh.
/// `word` is what stands in the line up to the cursor.
fn parameter_reference(word: &str) -> Option<Reference<'_>> {
    let mut dollar = None;
    let (mut single, mut double) = (false, false);
    let mut chars = word.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\'' if single => single = false,
            _ if single => {}
            '\\' => {
                chars.next();
            }
            '\'' if !double => single = true,
            '"' => double = !double,
            '$' if chars.peek().is_none_or(|&(_, next)| next != '\'') => dollar = Some(i),
            _ => {}
        }
    }
    let bytes = word.as_bytes();
    let mut at = dollar?;
    // `$$` is a parameter of its own.
    while at > 0 && bytes[at - 1] == b'$' {
        at -= 1;
    }
    while bytes[at + 1..].starts_with(b"$$") {
        at += 2;
    }
    let dollar = at;
    at += 1;
    let brace = bytes.get(at) == Some(&b'{');
    if brace {
        if crate::expansion::balanced(&word[at..], '{', '}').is_ok() {
            return None;
        }
        at += 1;
        if bytes.get(at) == Some(&b'(') {
            let mut depth = 0;
            let end = bytes[at..].iter().position(|c| {
                depth += i32::from(*c == b'(') - i32::from(*c == b')');
                depth == 0
            });
            let Some(end) = end else {
                return Some(Reference {
                    dollar,
                    brace,
                    place: Place::Other,
                });
            };
            at += end + 1;
        }
    }
    let skip = |at: usize, set: &[u8]| {
        let rest = &bytes[at..];
        at + rest.iter().take_while(|c| set.contains(c)).count()
    };
    at = skip(at, b"^=~");
    at += usize::from(matches!(bytes.get(at), Some(b'#' | b'+')));
    if brace {
        at = skip(at, b"\"");
    }
    let rest = &word[at..];
    let name = |c: char| c == '_' || c == '.' || c.is_alphanumeric();
    let end = match rest.chars().next() {
        Some('?' | '*' | '$' | '-' | '!' | '@') => 1,
        Some(c) if c.is_ascii_digit() => rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len()),
        _ => rest.find(|c| !name(c)).unwrap_or(rest.len()),
    };
    let place = match rest[end..].chars().next() {
        None => Place::Name(at),
        Some('[') if params::identifier(&rest[..end]) && !rest[end..].contains(']') => {
            Place::Subscript(&rest[..end], at + end + 1)
        }
        Some(':') => Place::Other,
        _ => return None,
    };
    Some(Reference {
        dollar,
        brace,
        place,
    })
}

/// The text of a whole `$'...'` whose `$` has just been read.
fn dollar_quoted(
    chars: &mut std::iter::Peekable<impl Iterator<Item = char> + Clone>,
) -> Option<String> {
    let mut rest = chars.clone();
    rest.next_if_eq(&'\'')?;
    let mut text = String::new();
    loop {
        match rest.next()? {
            '\'' => break,
            '\\' => text.extend(['\\', rest.next()?]),
            c => text.push(c),
        }
    }
    *chars = rest;
    let bytes = zeta_lex::heredoc::dollar_quoted_bytes(&text, SourceEncoding::Utf8);
    Some(String::from_utf8_lossy(&bytes).into_owned())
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
        } else if quote.is_none()
            && c == '$'
            && let Some(text) = dollar_quoted(&mut chars)
        {
            result.push_str(&text);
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
            bang: false,
            open_brace: false,
            glued: false,
            nested: false,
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
        let value = if prequoted {
            s.to_owned()
        } else {
            self.escape(s)
        };
        self.enclose(value, finished)
    }

    fn enclose(&self, value: String, finished: bool) -> String {
        match self.quote {
            Some(q) if finished => format!("{q}{value}{q}"),
            Some(q) => format!("{q}{value}"),
            None => value,
        }
    }

    /// The word of a match as it goes into the line.
    fn render_match(&self, m: &Candidate, finished: bool) -> String {
        let raw = m.raw;
        if m.quoted || raw.before + raw.suffix + raw.ignored == 0 {
            return self.render(&m.word, m.quoted, finished);
        }
        let (start, rest) = m.word.split_at(raw.start);
        let (before, rest) = rest.split_at(raw.before);
        let (rest, end) = rest.split_at(rest.len() - raw.rest);
        let (word, after) = rest.split_at(rest.len() - raw.suffix - raw.ignored);
        let value = [
            &self.escape(start),
            before,
            &self.escape(word),
            after,
            &self.escape(end),
        ]
        .concat();
        self.enclose(value, finished)
    }

    fn escape(&self, s: &str) -> String {
        match self.quote {
            Some('\'') => return s.replace('\'', "'\\''"),
            Some(_) => {
                let special = |c| "\\\"$`".contains(c) || self.bang && c == '!';
                let mut quoted = String::new();
                for c in s.chars() {
                    if special(c) {
                        quoted.push('\\');
                    }
                    quoted.push(c);
                }
                return quoted;
            }
            None => {}
        }
        let parameter = self.prefix.starts_with('$');
        let braced =
            self.open_brace || parameter && s.starts_with("${") && parameter_word(s).is_some();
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
            if c.is_control() {
                // A backslash and a newline together would be no text at all.
                let quoted = expansion::dollar_quote(c.encode_utf8(&mut [0; 4]).as_bytes(), false);
                result.push_str(&String::from_utf8_lossy(&quoted));
                continue;
            }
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
        ctx.bang = self.options.contains("banghist");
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
                word::native(&value).is_ok_and(|path| self.locate(path).is_dir())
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
            self.locate(prefix)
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

    pub(super) fn edit_word(&mut self, widget: &str, fds: &Descriptors) -> Result<i32> {
        let editor = self.editor.as_mut().unwrap();
        editor.visual = None;
        let ctx = Context::new(&editor.line);
        let raw = &ctx.words[ctx.current];
        if raw.is_empty() {
            return Ok(1);
        }
        let replacement = if widget == "spell-word" {
            editor.line.cursor = ctx.range.end;
            let Some(word) = self.spelling_candidate(raw, ctx.command_position(None)) else {
                return Ok(1);
            };
            word
        } else {
            let Ok(values) = self.expand_words(&[raw], fds) else {
                return Ok(1);
            };
            if values.is_empty() || values.len() == 1 && values[0] == raw.as_bytes() {
                return Ok(1);
            }
            if widget == "list-expand" {
                self.show_widget_list(&values);
                return Ok(0);
            }
            let mut text = values
                .iter()
                .map(|s| String::from_utf8_lossy(&super::listing::quote_filename(s)).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if values.len() > 1 {
                text.push(' ');
            }
            text
        };
        let line = &mut self.editor.as_mut().unwrap().line;
        line.splice(ctx.range, &replacement.chars().collect::<Vec<_>>());
        Ok(0)
    }

    /// iremovesuffix: take back the end of the last completed word before
    /// `key` is inserted, or before a widget that inserts nothing. The
    /// function of compadd -R does what it likes instead.
    pub(super) fn remove_suffix(&mut self, key: Option<char>, fds: &Descriptors) -> Result<()> {
        let e = self.editor.as_mut().unwrap();
        if let Some(function) = e.suffix_function.take() {
            let length = e.auto_suffix.as_ref().map_or(0, |s| s.length);
            if self.functions.contains_key(&*function) {
                self.call_function(&function, &[length.to_string().into_bytes()], fds)?;
            }
        } else if let Some(suffix) = &e.auto_suffix {
            let (count, space) = suffix.removed_by(key);
            if count > 0 {
                let end = e.line.cursor;
                let blank: &[char] = if space { &[' '] } else { &[] };
                e.line.splice(end - count.min(end)..end, blank);
            }
        }
        self.editor.as_mut().unwrap().auto_suffix = None;
        Ok(())
    }

    pub(super) fn accept_menu(&mut self, fds: &Descriptors) -> Result<bool> {
        let e = self.editor.as_mut().unwrap();
        if !e.can_accept_menu() {
            return Ok(false);
        }
        e.line.cursor = e.menu.as_ref().unwrap().range.end;
        self.remove_suffix(Some(' '), fds)?;
        let e = self.editor.as_deref_mut().unwrap();
        let at = e.line.cursor;
        e.line.splice(at..at, &[' ']);
        // The suffix function ends the menu when it changes the line.
        let Some(mut menu) = e.menu.take() else {
            return Ok(self.complete("menu-complete", None, fds)? == 0);
        };
        menu.range = at + 1..at + 1;
        let count = menu.values.len() as i64;
        let steps = e.numeric.unwrap_or(1);
        menu.index = (menu.index as i64 + i64::from(steps) - 1).rem_euclid(count) as usize;
        menu.advance(&mut e.line, true);
        e.numeric = e.numeric.map(|_| 0);
        e.visual = None;
        e.leave_menu_suffix(&menu);
        if menu.selecting() {
            e.message = menu.listing();
        }
        e.menu = Some(menu);
        Ok(true)
    }

    /// ^C ends a completion alone, the line stays (Src/Zle/zle_tricky.c,
    /// docompletion).
    pub(super) fn complete(
        &mut self,
        base: &str,
        function: Option<&[u8]>,
        fds: &Descriptors,
    ) -> Result<i32> {
        let result = self.complete_line(base, function, fds);
        if !self.was_interrupted(fds) {
            return result;
        }
        self.jump = None;
        let editor = self.editor.as_mut().unwrap();
        editor.menu = None;
        editor.list_pager = None;
        editor.listing.clear();
        editor.message.clear();
        Ok(self.last)
    }

    fn was_interrupted(&mut self, fds: &Descriptors) -> bool {
        if self.interrupt_waits() {
            self.pending_signals(fds);
        }
        self.jump == Some(crate::Jump::TrapInterrupt)
    }

    fn complete_line(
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
        let editor = self.editor.as_deref_mut().unwrap();
        if let Some(old) = editor.computil.previous.as_mut() {
            old.line.clone_from(&editor.line.text);
            old.cursor = editor.line.cursor;
            old.shown = !editor.listing.is_empty();
            if let Some(index) = editor
                .menu
                .as_ref()
                .filter(|m| !m.pending)
                .map(|m| m.index + 1)
            {
                old.inserted = Some(index);
            }
        }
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

    fn endings(&mut self, removable: bool) -> Endings {
        Endings {
            remove_slash: self.options.contains("autoremoveslash"),
            parameter_keys: self.options.contains("autoparamkeys"),
            subscripts: !self.options.contains("ksharrays"),
            remove_chars: self.setting("ZLE_REMOVE_SUFFIX_CHARS", " \t\n;&|"),
            space_chars: self.setting("ZLE_SPACE_SUFFIX_CHARS", ""),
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
            if menu && !name.ends_with('/') && self.locate(&name).is_dir() {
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
                editor.leave_menu_suffix(&menu);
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
        let mut glob_menu = glob_complete && pattern;
        let mut force_list = false;
        let mut always_list = false;
        let mut parameters = std::collections::BTreeSet::new();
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
            let mut parameter = ctx.array.clone();
            let mut current = ctx.current + 1;
            let mut context = if ctx.redirect.is_some() {
                "redirect"
            } else if ctx.array.is_some() {
                current = 1;
                "array_value"
            } else if ctx.words.first().is_some_and(|s| s == "[[") {
                "condition"
            } else {
                "command"
            };
            let line = &self.editor.as_ref().unwrap().line.text;
            let preceding: String = line[..ctx.range.start].iter().collect();
            let backtick = preceding.matches('`').count() % 2 == 1;
            let mut quote = ctx.quote.or(backtick.then_some('`'));
            if ctx.quote.is_none() {
                if let Some((key, part)) = ctx.prefix.split_once('=')
                    && current == 1
                    && params::identifier(key)
                {
                    parameter = Some(key.to_owned());
                    context = "value";
                    ctx.range.start += key.chars().count() + 1;
                    let word = &mut ctx.words[ctx.current];
                    if let Some((_, value)) = word.split_once('=') {
                        *word = value.to_owned();
                    }
                    ctx.prefix = part.to_owned();
                } else if let Some((key, part)) = ctx.prefix.split_once('[')
                    && params::identifier(key)
                    && !part.contains(']')
                {
                    parameter = Some(key.to_owned());
                    context = "subscript";
                    current = 0;
                    ctx.range.start += key.chars().count() + 1;
                    ctx.prefix = part.to_owned();
                } else if ctx.words.first().is_some_and(|s| s.starts_with("(("))
                    && let Some((_, math)) = preceding.rsplit_once("((")
                {
                    current = 0;
                    context = "math";
                    ctx.prefix.insert_str(0, math);
                    ctx.range.start -= math.chars().count();
                } else if current == 1
                    && ctx.suffix.starts_with('=')
                    && params::identifier(&ctx.prefix)
                {
                    context = "assign_parameter";
                }
            }
            // The word as it stands in the line, up to the cursor.
            let line = &self.editor.as_ref().unwrap().line.text;
            let written: String = line
                .get(ctx.range.start..ctx.cursor)
                .unwrap_or_default()
                .iter()
                .collect();
            let opening = usize::from(ctx.quote.is_some_and(|q| written.starts_with(q)));
            let written = &written[opening..];
            let mut iprefix = "";
            let mut prefix = ctx.prefix.clone();
            if ctx.quote != Some('\'')
                && let Some(found) = parameter_reference(written)
            {
                quote = None;
                context = if found.brace {
                    "brace_parameter"
                } else {
                    "parameter"
                };
                parameter = None;
                // The word starts at the `$` of a plain `$name` or `${name`,
                // and at the name if anything stands between them.
                let start = match found.place {
                    Place::Name(name) => {
                        prefix = written[name..].to_owned();
                        let plain = name - found.dollar == 1 + usize::from(found.brace);
                        ctx.open_brace = found.brace && !plain;
                        if plain {
                            iprefix = &written[found.dollar..name];
                            found.dollar
                        } else {
                            name
                        }
                    }
                    Place::Subscript(name, start) => {
                        context = "subscript";
                        parameter = Some(name.to_owned());
                        current = 0;
                        prefix = written[start..].to_owned();
                        start
                    }
                    Place::Other => 0,
                };
                if !matches!(found.place, Place::Other) {
                    let before = &written[..found.dollar];
                    ctx.glued = opening > 0 || !before.is_empty();
                    // In `${${name` the outer one goes on after the name.
                    ctx.nested = found.brace
                        && before.rfind(['{', '}']).is_some_and(|at| {
                            before[..at].ends_with('$') && before[at..].starts_with('{')
                        });
                    ctx.range.start += opening + written[..start].chars().count();
                    ctx.prefix = written[start..].to_owned();
                    ctx.quote = None;
                }
            }
            let prefix = &prefix;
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
            let mut state = BTreeMap::from([
                (
                    b"all_quotes".to_vec(),
                    quote.unwrap_or('\\').to_string().into_bytes(),
                ),
                (b"restore".to_vec(), b"auto".to_vec()),
                (b"unambiguous_cursor".to_vec(), b"1".to_vec()),
                (b"unambiguous_positions".to_vec(), vec![]),
                (b"insert_positions".to_vec(), vec![]),
                (b"ignored".to_vec(), b"0".to_vec()),
                (b"list_lines".to_vec(), b"0".to_vec()),
                (b"pattern_insert".to_vec(), b"menu".to_vec()),
                (
                    b"vared".to_vec(),
                    self.editor.as_ref().unwrap().vared_name.clone(),
                ),
                (b"context".to_vec(), context.as_bytes().to_vec()),
                (
                    b"insert".to_vec(),
                    if matches!(base, "list-choices" | "delete-char-or-list") {
                        vec![]
                    } else if automenu_started {
                        b"automenu".to_vec()
                    } else if cycling {
                        b"menu".to_vec()
                    } else if automenu {
                        b"automenu-unambiguous".to_vec()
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
                    parameter.as_deref().unwrap_or("").as_bytes().into(),
                ),
                (
                    b"quote".to_vec(),
                    quote.into_iter().collect::<String>().into_bytes(),
                ),
            ]);
            let editor = self.editor.as_deref_mut().unwrap();
            let previous = editor
                .computil
                .previous
                .take()
                .filter(|old| old.line == editor.line.text && old.cursor == editor.line.cursor);
            if let Some(prev) = &previous {
                state.insert(
                    b"old_list".to_vec(),
                    if prev.shown {
                        b"shown".to_vec()
                    } else {
                        b"yes".to_vec()
                    },
                );
                if let Some(index) = prev.inserted {
                    state.insert(b"old_insert".to_vec(), index.to_string().into_bytes());
                }
            }
            if self.options.contains("alwayslastprompt") {
                state.insert(b"last_prompt".to_vec(), b"yes".to_vec());
            }
            if let Some(q) = quote {
                state.insert(
                    b"quoting".to_vec(),
                    if q == '\'' {
                        b"single".to_vec()
                    } else if q == '`' {
                        b"backtick".to_vec()
                    } else {
                        b"double".to_vec()
                    },
                );
            }
            for key in [
                "quote",
                "exact",
                "redirect",
                "parameter",
                "pattern_match",
                "insert",
                "list",
            ] {
                if state[key.as_bytes()].is_empty() {
                    state.remove(key.as_bytes());
                }
            }
            for (n, data) in [
                (
                    "words",
                    Data::Array(ctx.words.iter().map(|w| w.as_bytes().into()).collect()),
                ),
                ("CURRENT", Data::Scalar(current.to_string().into_bytes())),
                ("PREFIX", Data::Scalar(prefix.as_bytes().into())),
                ("SUFFIX", Data::Scalar(suffix.as_bytes().into())),
                ("IPREFIX", Data::Scalar(iprefix.as_bytes().into())),
                ("ISUFFIX", Data::Scalar(isuffix.as_bytes().into())),
                ("QIPREFIX", Data::default()),
                ("QISUFFIX", Data::default()),
                ("compstate", Data::association(state)),
            ] {
                saved.insert(n.into(), self.snapshot(n));
                self.store_param(
                    n,
                    Parameter {
                        completion_state: n == "compstate",
                        completion: true,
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
            let mut keep_list = false;
            let mut explanations = false;
            let mut messages = false;
            if let Some(Data::Association(state)) = self.get("compstate") {
                keep_list = state
                    .get(b"old_list".as_slice())
                    .is_some_and(|v| v == b"keep");
                glob_menu = pattern
                    && state
                        .get(b"pattern_match".as_slice())
                        .is_some_and(|v| !v.is_empty())
                    && state
                        .get(b"pattern_insert".as_slice())
                        .is_some_and(|v| v == b"menu");
                insert.clear();
                list = false;
                if let Some(mode) = state.get(b"insert".as_slice()) {
                    insert = String::from_utf8_lossy(mode).into_owned();
                }
                if keep_list
                    && insert.ends_with("unambiguous")
                    && state
                        .get(b"old_insert".as_slice())
                        .is_some_and(|v| v == b"keep")
                    && previous.as_ref().is_some_and(|v| v.inserted.is_some())
                {
                    insert.clear();
                }
                exact_wanted = state
                    .get(b"exact".as_slice())
                    .is_some_and(|mode| mode == b"accept");
                to_end = state
                    .get(b"to_end".as_slice())
                    .map(|mode| String::from_utf8_lossy(mode).into_owned())
                    .unwrap_or_default();
                if let Some(mode) = state.get(b"list".as_slice()) {
                    let flags = String::from_utf8_lossy(mode);
                    force_list = flags.contains("force");
                    always_list = flags.starts_with("list");
                    explanations = flags.contains("explanations");
                    messages = flags.contains("messages");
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
            if keep_list && let Some(prev) = previous {
                matches = prev.matches;
            }
            if explanations || messages {
                for g in &mut matches.groups {
                    g.explanations
                        .retain(|(_, n)| if n.is_some() { explanations } else { messages });
                    for m in &mut g.entries {
                        m.hidden = true;
                    }
                }
            }
            if self.options.contains("numericglobsort") {
                for group in &mut matches.groups {
                    group.numeric = true;
                }
            }
            parameters = std::mem::take(&mut self.editor.as_mut().unwrap().computil.parameters);
            let has_dummies = self.editor.as_ref().unwrap().computil.has_dummies;
            let all_match = self.editor.as_mut().unwrap().computil.all_match.take();
            self.editor.as_mut().unwrap().computil = utils;
            self.permanent_fds = persistent;
            self.fd_revision = revision;
            self.restore(saved);
            result?;
            let colors = complist
                .then(|| self.get("ZLS_COLORS").or_else(|| self.get("ZLS_COLOURS")))
                .flatten()
                .map(|value| String::from_utf8_lossy(&value.scalar()).into_owned());
            let result = self.with_prompt(false, columns, fds, |prompt| {
                let mut result =
                    matches.finish(columns, types, complist, colors.as_deref(), prompt);
                // Empty display slots occupy cells but cannot be selected.
                if has_dummies && insert != "all" {
                    result.0.retain(|m| !display_only(m));
                    for entry in &mut result.0 {
                        entry.add_space = false;
                    }
                }
                if let Some(display) = all_match {
                    let joined = result
                        .0
                        .iter()
                        .map(|m| ctx.render_match(m, true))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let line = display.is_none();
                    let display = display.unwrap_or_else(|| {
                        joined.chars().take(columns.saturating_sub(1)).collect()
                    });
                    let mut candidate = display_candidate(display, line);
                    candidate.word = joined;
                    candidate.hidden = explanations || messages;
                    if let Some(g) = matches.groups.first_mut() {
                        g.entries.insert(0, candidate.clone());
                        result.1 = matches
                            .finish(columns, types, complist, colors.as_deref(), prompt)
                            .1;
                    }
                    result.0.insert(0, candidate);
                }
                result
            });
            if result.0.len() > 1 {
                self.editor.as_mut().unwrap().computil.previous = Some(Previous {
                    matches,
                    ..Default::default()
                });
            }
            result
        } else {
            let groups = if pattern && (glob_complete || base.contains("expand-or-complete")) {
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
                Some(legacy::plain_matches(files))
            } else {
                let (_, groups, unconditional) = self.legacy_matches(&ctx, true, true, fds)?;
                cycling |= automenu && unconditional;
                groups
            };
            let Some(mut groups) = groups else {
                self.editor.as_mut().unwrap().message = "Too many matches to complete".into();
                return Ok(1);
            };
            for group in &mut groups.groups {
                group.packed = packed;
                group.rows_first = rows_first;
            }
            self.with_prompt(false, columns, fds, |prompt| {
                groups.finish(columns, types, false, None, prompt)
            })
        };
        if self.was_interrupted(fds) {
            return Ok(1);
        }
        *stats = rendered;
        let listing = std::mem::take(&mut stats.text);
        let editor = self.editor.as_mut().unwrap();
        if !matches.is_empty()
            && matches.iter().all(|m| m.keep_quote)
            && ctx.range.len() > 1
            && ctx.quote == editor.line.text.get(ctx.range.end - 1).copied()
        {
            ctx.range.end -= 1;
            ctx.cursor = ctx.cursor.min(ctx.range.end);
        }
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
                (m.raw.ignored, m.raw.rest) = (0, 0);
            }
        }
        if insert.contains("tab") {
            let pos = editor.line.cursor;
            editor.line.splice(pos..pos, &['\t']);
            editor.line.cursor = pos + 1;
            return Ok(0);
        }
        if insert == "all" && !matches.is_empty() {
            let mut value = Vec::new();
            for m in &mut matches {
                if m.auto_slash && m.word.ends_with('/') {
                    m.word.pop();
                }
                value.extend(ctx.render_match(m, true).chars());
                value.push(' ');
            }
            if matches.last().is_some_and(|m| m.ending.explicit.is_some()) {
                value.pop();
            }
            editor.line.splice(ctx.range.clone(), &value);
            editor.line.cursor = ctx.range.start + value.len();
            return Ok(0);
        }
        if stats.single {
            matches.truncate(1);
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
        let (mode, number) = insert.split_once(':').unwrap_or((&insert, &insert));
        cycling |= matches!(mode, "menu" | "automenu") || glob_menu;
        if list && (force_list || always_list && matches.len() > 1) {
            editor.listing = listing.clone();
        }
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
        let selected = number.trim_end().parse::<usize>().ok().map(|n| {
            if n == 0 {
                matches.len() - 1
            } else {
                (n - 1) % matches.len()
            }
        });
        if number.starts_with('-') && number.parse::<isize>().is_ok() {
            return Ok(0);
        }
        if let Some(prev) = editor.computil.previous.as_mut() {
            prev.inserted = selected.map(|n| n + 1);
        }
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
                let name = if ctx.open_brace && params::identifier(&m.word) {
                    Some(m.word.as_str())
                } else {
                    parameter_word(&m.word)
                };
                if !m.add_space
                    || name.is_none()
                    || function.is_some() && !parameters.contains(&m.word)
                {
                    continue;
                }
                let open = ctx.open_brace || m.word.starts_with("${");
                let close = open && !m.word.ends_with('}') && !closed;
                let slash = param_slash && !ctx.glued && self.names_directory(&m.word);
                // Both stand behind every part of the match.
                m.raw.rest += usize::from(close) + usize::from(slash);
                if close {
                    m.word.push('}');
                }
                m.add_space &= !ctx.nested;
                if slash {
                    m.word.push('/');
                    m.auto_slash = true;
                    m.add_space = false;
                }
            }
        }
        let mut endings = self.endings(!cycling || matches!(to_end.as_str(), "match" | "always"));
        if function.is_some() && !parameters.contains(&matches[index].word) {
            endings.parameter_keys = false;
        }
        let editor = self.editor.as_mut().unwrap();
        let menu_values = |matches: &mut Vec<Candidate>| {
            for m in matches.iter_mut() {
                m.word = ctx.render_match(m, m.add_space);
            }
            std::mem::take(matches)
        };
        let (common, positions, cursor) = merged_match(matches.iter(), &ctx.suffix);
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
                || !pattern && common.chars().count() < ctx.prefix.chars().count()
                || common == ctx.prefix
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
        let add_space = (if selected.is_some() {
            insert.ends_with(' ')
        } else {
            unique
        }) && matches[index].add_space;
        // What all matches begin with keeps the text of -P as it is, too.
        let mut shown = matches[index].clone();
        if !unique && !cycling && selected.is_none() {
            let head = shown.raw.start + shown.raw.before;
            let common = word.len() >= head
                && matches.iter().all(|m| {
                    m.raw.start == shown.raw.start
                        && m.raw.before == shown.raw.before
                        && m.word.as_bytes()[..head] == word.as_bytes()[..head]
                });
            shown.raw = Raw {
                start: shown.raw.start,
                before: shown.raw.before,
                ..Raw::default()
            };
            if !common {
                shown.raw = Raw::default();
            }
        }
        shown.word = word;
        let mut value = ctx.render_match(&shown, add_space);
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
        editor.auto_suffix = None;
        if whole {
            editor.leave_suffix(&endings, &matches[index], add_space);
        }
        editor.completed = (!whole).then(|| editor.line.text.clone());
        if !whole && !split && !always_list && !force_list {
            editor.computil.previous = None;
        }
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
                endings: endings.clone(),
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
            self.abort_expansion();
            return Err(Fault::error(
                "condition can only be used in completion function",
            ));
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
        let mut parameter_names = false;
        let mut file_prefix = None;
        let mut displays = vec![];
        let mut filters = vec![];
        let mut ignored_patterns = vec![];
        let mut ending = Ending::default();
        let mut taken = std::collections::BTreeSet::new();
        let mut order: Option<Vec<u8>> = None;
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
        let mut raw = Raw {
            start: before.len(),
            rest: ignored_suffix.len(),
            ..Raw::default()
        };
        let mut match_before = String::new();
        let mut after = String::new();
        let mut outputs = vec![];
        let mut generated = vec![];
        let mut dummies = 0usize;
        let mut all = false;
        let mut named = false;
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
                    b'C' => all = true,
                    b'U' => matching = false,
                    b'Q' => prequoted = true,
                    b'f' => filenames = true,
                    b'n' => hidden = true,
                    b'l' => display_line = true,
                    b'e' => parameter_names = true,
                    b'q' => ending.remove = true,
                    b'1' | b'2' => {
                        group.duplicates.get_or_insert(if f == b'1' {
                            Duplicates::Consecutive
                        } else {
                            Duplicates::Keep
                        });
                    }
                    b'o' => {
                        // The argument is optional. Without a valid one, zsh
                        // sorts by match and forgets the flags before it.
                        let pasted: Vec<u8> = flags.clone().collect();
                        let given = if pasted.is_empty() {
                            args.first().map(Vec::as_slice)
                        } else {
                            Some(pasted.as_slice())
                        };
                        let Some(given) = given else { continue };
                        let first = order.is_none();
                        let parsed = parse_order(order.get_or_insert_with(|| given.to_vec()));
                        match &parsed {
                            Some(found) if first => {
                                group.unsorted |= found.unsorted;
                                group.sort_match |= found.sort_match;
                                group.numeric |= found.numeric;
                                group.reverse |= found.reverse;
                            }
                            None if first => {
                                (arrays, keys, prequoted, all, matching) =
                                    (false, false, false, false, false);
                                group.unsorted = false;
                                group.duplicates = None;
                                group.sort_match = true;
                            }
                            _ => {}
                        }
                        if parsed.is_some() {
                            if pasted.is_empty() {
                                args = &args[1..];
                            }
                            break;
                        }
                    }
                    b'M' | b'P' | b'S' | b'p' | b's' | b'i' | b'I' | b'J' | b'V' | b'X' | b'x'
                    | b'd' | b'D' | b'O' | b'A' | b'F' | b'W' | b'r' | b'R' | b'E' => {
                        let value: Vec<u8> = if flags.len() > 0 {
                            flags.by_ref().collect()
                        } else {
                            let (v, rest) = args
                                .split_first()
                                .ok_or_else(|| Fault::error("compadd: missing option argument"))?;
                            args = rest;
                            v.clone()
                        };
                        ending.remove |= matches!(f, b'r' | b'R');
                        group.unsorted |= f == b'V' && !named;
                        // The first of each option counts.
                        let slot = if f == b'V' { b'J' } else { f };
                        if !matches!(f, b'M' | b'D' | b'E') && !taken.insert(slot) {
                            continue;
                        }
                        let s = String::from_utf8_lossy(&value);
                        match f {
                            b'M' => {
                                matchers.add(self, &s).map_err(|e| Fault {
                                    builtin: Some("compadd"),
                                    ..e
                                })?;
                            }
                            b'p' => {
                                match_prefix.push_str(&s);
                            }
                            b's' => {
                                match_suffix.insert_str(0, &s);
                            }
                            b'P' => match_before.push_str(&s),
                            b'i' => before.push_str(&s),
                            b'I' => ignored_suffix.insert_str(0, &s),
                            b'S' => {
                                ending.explicit = Some(s.chars().count());
                                after.push_str(&s);
                            }
                            b'J' | b'V' => {
                                named = true;
                                group.name = s.into_owned();
                            }
                            b'r' => ending.keys = Some(s.as_ref().into()),
                            b'R' => ending.function = Some(value.as_slice().into()),
                            b'd' => displays = self.get(&s).unwrap_or_default().fields(),
                            b'W' => file_prefix = Some(s.into_owned()),
                            b'E' => dummies = s.parse::<usize>().unwrap_or(0).min(CANDIDATE_LIMIT),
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
                            b'A' | b'O' => outputs.push((f, s.into_owned())),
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
        before.push_str(&match_before);
        raw.before = before.len() - raw.start;
        raw.suffix = after.len();
        raw.ignored = ignored_suffix.len() - raw.rest;
        before.push_str(&match_prefix);
        // Matches without a group are in the default one, which is sorted.
        if !named {
            group = Group {
                name: "default".into(),
                ..Group::default()
            };
        } else if dummies > 0 {
            group.unsorted = true;
            group.duplicates = Some(Duplicates::Keep);
        }
        let mut values = vec![];
        for v in args {
            if keys || arrays {
                values.extend(self.array_words(&String::from_utf8_lossy(v), keys, fds)?);
            } else {
                values.push(v.clone());
            }
        }
        let Some(Data::Association(state)) = self.get("compstate") else {
            return Ok(1);
        };
        let mut ignored = state
            .get(b"ignored".as_slice())
            .and_then(|s| std::str::from_utf8(s).ok()?.parse::<usize>().ok())
            .unwrap_or_default();
        let word_quote = state.get(b"quote".as_slice()).cloned().unwrap_or_default();
        let pattern = if matching
            && let Some(mode) = state.get(b"pattern_match".as_slice())
            && !mode.is_empty()
            && glob::magic(
                format!("{prefix}{suffix}").as_bytes(),
                self.options.contains("extendedglob"),
            ) {
            let gap = if mode == b"*" { "*" } else { "" };
            Some(self.compile_pattern(format!("{prefix}{gap}{suffix}").as_bytes())?)
        } else {
            None
        };
        let mut indices = vec![];
        for (i, v) in values.iter().enumerate() {
            if matching && ignored_patterns.iter().any(|p| p.matches(v)) {
                ignored = ignored.saturating_add(1);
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
            if !outputs.is_empty() {
                // `-A` gives the match as it goes into the line.
                generated.push(if prequoted {
                    v.clone()
                } else if word_quote == b"'" {
                    core.replace('\'', "'\\''").into_bytes()
                } else if word_quote == b"\"" {
                    let mut out = String::new();
                    for c in core.chars() {
                        if "\\\"$`".contains(c) {
                            out.push('\\');
                        }
                        out.push(c);
                    }
                    out.into_bytes()
                } else {
                    let mut quoted = super::listing::quote_filename(core.as_bytes());
                    // The home folder before a file name stays one.
                    if filenames && matching && match_prefix.is_empty() && core.starts_with('~') {
                        quoted.remove(0);
                    }
                    quoted
                });
            }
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
            let mut allow_space = true;
            if filenames {
                let path = match &file_prefix {
                    Some(dir) => self.locate(format!("{dir}{core}")),
                    None => self.locate(format!("{match_prefix}{core}")),
                };
                allow_space = path.exists();
                if !core.ends_with('/') {
                    kind = file_kind(&path);
                    if kind == "ln" {
                        target = target_kind(&path);
                    }
                }
                if ending.explicit.is_none() && path.is_dir() && !word.ends_with('/') {
                    word.push('/');
                    auto_slash = true;
                }
            }
            word.push_str(&ignored_suffix);
            let display = displays
                .get(i)
                .map_or_else(|| core.clone(), |s| String::from_utf8_lossy(s).into_owned());
            // The list shows a match as it is inserted.
            let quoted_display = if displays.get(i).is_some() {
                None
            } else if prequoted {
                (insertion != display).then(|| insertion.to_owned())
            } else if quoted_context {
                None
            } else {
                let quoted = super::listing::quote_filename(core.as_bytes());
                let quoted = String::from_utf8_lossy(&quoted).into_owned();
                (quoted != core).then_some(quoted)
            };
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
                add_space: allow_space
                    && ending.explicit.is_none()
                    && !auto_slash
                    && !quoted_context,
                auto_slash,
                ending: ending.clone(),
                raw,
                keep_quote: false,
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
        self.set_completion_result(b"ignored", ignored.to_string().into_bytes());
        if !filters.is_empty() || !outputs.is_empty() {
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
            for (flag, p) in outputs {
                let kept = if flag == b'O' {
                    indices.iter().map(|&i| values[i].clone()).collect()
                } else {
                    generated.clone()
                };
                self.assign(&p, Data::Array(kept), false, fds)?;
            }
            // No match was added.
            return Ok(1);
        }
        let status = i32::from(indices.is_empty());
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
        let editor = self.editor.as_deref_mut().unwrap();
        if parameter_names {
            editor
                .computil
                .parameters
                .extend(group.entries.iter().map(|m| m.word.clone()));
        }
        if all && editor.computil.all_match.is_none() {
            editor.computil.all_match = Some(
                displays
                    .get(values.len())
                    .map(|s| String::from_utf8_lossy(s).into_owned()),
            );
        }
        // Empty slots pad a group of matches. They cannot form one
        // on their own, even when -d supplies display strings.
        if dummies > 0 && !group.entries.is_empty() {
            editor.computil.has_dummies = true;
            for k in 0..dummies {
                let display = displays.get(values.len() + k);
                if !named && display.is_none() && k > 0 {
                    break;
                }
                group.entries.push(display_candidate(
                    display
                        .map(|s| String::from_utf8_lossy(s).into_owned())
                        .unwrap_or_default(),
                    display_line,
                ));
            }
        }
        let m = editor.matches.as_mut().unwrap();
        m.add(group);
        self.update_completion_state(&prefix, &suffix, &after);
        Ok(status)
    }
    /// The words of an array that `compadd -a` or `-k` names, with a subscript
    /// or without. `keys` asks for the keys of an association; the words of an
    /// array are the same either way, and a scalar has none.
    fn array_words(&mut self, name: &str, keys: bool, fds: &Descriptors) -> Result<Vec<Vec<u8>>> {
        let (base, subscript) = match name.split_once('[') {
            Some((base, rest)) if rest.ends_with(']') => (base, Some(rest)),
            _ => (name, None),
        };
        let data = self.get(base);
        Ok(match (data, subscript) {
            (Some(Data::Association(m)), None) if keys => m.keys().cloned().collect(),
            (Some(data @ (Data::Array(_) | Data::Association(_))), None) => data.fields(),
            // One element of an association is a scalar.
            (Some(Data::Association(_)), Some(rest)) if !rest.starts_with(['(', '@', '*']) => {
                vec![]
            }
            (Some(Data::Array(_) | Data::Association(_)), Some(_)) => {
                let flags = if keys { "@k" } else { "@" };
                let mut words = self.expand_words(&[&format!("\"${{({flags}){name}}}\"")], fds)?;
                // A subscript that finds nothing.
                if words == [b""] {
                    words.clear();
                }
                words
            }
            _ => vec![],
        })
    }

    // compadd publishes computed values directly. Assignments from the
    // widget go through the parameter setters, which reject these writes.
    fn set_completion_result(&mut self, key: &[u8], value: Vec<u8>) {
        if let Some(p) = self.variables.get_mut("compstate")
            && p.completion_state
            && let Data::Association(state) = &mut p.data
        {
            Arc::make_mut(state).insert(key.to_vec(), value);
        }
    }

    fn update_completion_state(&mut self, prefix: &str, suffix: &str, after: &str) {
        let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
        let types = self.options.contains("listtypes");
        let editor = self.editor.as_ref().unwrap();
        let m = editor.matches.as_ref().unwrap();
        let n = m.count() + usize::from(editor.computil.all_match.is_some());
        let lines = m.list_lines(columns, types);
        if n > 0 {
            let context = Context::new(&editor.line);
            let start = context.range.start;
            let entries = m
                .groups
                .iter()
                .flat_map(|g| g.entries.iter())
                .filter(|e| !display_only(e));
            let (mut common, mut positions, mut cursor) = merged_match(entries.clone(), suffix);
            let exact = entries
                .clone()
                .find(|e| e.word == format!("{prefix}{suffix}"))
                .map(|e| e.word.clone());
            if n == 1
                && let Some(entry) = entries.clone().next()
            {
                if entry.auto_slash {
                    common.pop();
                }
                if let Some(core) = common.strip_suffix(after) {
                    common.truncate(core.len());
                }
                cursor = common.chars().count();
                positions = vec![cursor];
            }
            // Text the function set aside belongs to every match alike.
            let ignored = entries.clone().map(|m| m.ignored_suffix.as_str());
            let ignored = common_prefix(ignored);
            if !ignored.is_empty() {
                let words = entries.map(|m| m.word.strip_suffix(ignored).unwrap_or(&m.word));
                common = common_prefix(words).to_owned() + ignored;
            }
            if let Some(quote) = context.quote {
                common.insert(0, quote);
                cursor += 1;
                for i in &mut positions {
                    *i += 1;
                }
            }
            if let Some(value) = exact {
                self.set_completion_result(b"exact_string", value.into_bytes());
            }
            let relative = positions
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(":");
            self.set_completion_result(b"unambiguous_positions", relative.into_bytes());
            self.set_completion_result(
                b"unambiguous_cursor",
                (cursor + 1).to_string().into_bytes(),
            );
            let pos = positions
                .iter()
                .map(|i| (start + i).to_string())
                .collect::<Vec<_>>()
                .join(":");
            // The _prefix completer compares this with what was typed.
            self.set_completion_result(b"unambiguous", common.into_bytes());
            self.set_completion_result(b"insert_positions", pos.into_bytes());
        }
        self.set_completion_result(b"list_lines", lines.to_string().into_bytes());
        self.set_completion_result(b"nmatches", n.to_string().into_bytes());
    }
}

#[cfg(test)]
#[path = "../tests/matcher_differential.rs"]
mod matcher_differential;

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
            .map(|i| (i, Some(Arc::new(crate::tests::tempfile().unwrap()))))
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
    fn completion_can_reuse_the_previous_list_when_entering_automenu() {
        let states = run(
            r#"_item() {
                if [[ -n $compstate[old_list] ]]; then
                    compstate[old_list]=keep
                    compadd -- apex
                else
                    compadd -- apple apricot
                fi
            }"#,
            "demo ap",
            &["complete-word", "complete-word"],
        );
        assert_eq!(states[0].0, "demo ap");
        assert_eq!(states[1].0, "demo apple");
    }

    #[test]
    fn previous_numeric_insertion_is_visible_to_the_next_widget() {
        let states = run(
            r#"_item() {
                if [[ $compstate[old_insert] == 2 ]]; then
                    compstate[old_list]=keep
                    compstate[old_insert]=keep
                    compstate[insert]=1
                else
                    compadd -- apple apricot
                    compstate[insert]=2
                fi
            }"#,
            "demo ap",
            &["complete-word", "complete-word"],
        );
        assert_eq!(states[0].0, "demo apricot");
        assert_eq!(states[1].0, "demo apple");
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
    fn an_inserted_name_names_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        for name in [
            "q\nnl",
            "\n",
            "a\tb\r\x07\x1b[1mc\x7f\x01",
            "7\x017\u{85}\u{a0}é",
            "b!x!! $c `d` \"e\" 'f'",
            "$'x' \\n",
        ] {
            for quote in ["", "'", "\""] {
                let mut context = Context::new(&line(&format!("print {quote}")));
                context.bang = true;
                let word = context.render(name, false, true);
                assert!(!word.contains("\\\n"), "{word:?}");
                // History expansion takes the backslash before `!`.
                let typed = if quote == "\"" {
                    word.replace("\\!", "!")
                } else {
                    word.clone()
                };
                let values = sh.expand_words(&[&typed], &fds).unwrap();
                assert_eq!(values, [name.as_bytes()], "{word:?}");
                // Completion goes on from what it has inserted.
                let again = Context::new(&line(&format!("print {word}")));
                assert_eq!(again.prefix, name, "{word:?}");
            }
            let word = super::super::listing::quote_filename(name.as_bytes());
            let word = String::from_utf8(word).unwrap();
            assert!(!word.contains(|c: char| c.is_ascii_control()), "{word:?}");
            let values = sh.expand_words(&[&word], &fds).unwrap();
            assert_eq!(values, [name.as_bytes()], "{word:?}");
        }
        let mut double = Context::new(&line("print \""));
        assert_eq!(double.render("a!", false, true), "\"a!\"");
        double.bang = true;
        assert_eq!(double.render("a!", false, true), "\"a\\!\"");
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
