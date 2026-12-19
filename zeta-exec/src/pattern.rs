//! Rust pattern implementation modelled on zsh Src/pattern.c. See LICENSE.md.
use crate::{Data, Descriptors, Fault, Result, Runtime, Shell};
use std::{collections::HashSet, ops::Range};

pub(crate) const META: &[u8] = b"*?[]\\()|^~#!-:@+<";

/// Whether byte `i` of a substituted value is active under GLOB_SUBST
/// (`${~name}`). On Windows a backslash that does not quote a pattern byte is
/// a path separator, as in `$fpath` built from `FPATH`, not an escape.
/// Treating it as one dropped every separator, so compaudit's file count was
/// 0 and compinit rebuilt its dump on every start (T502). A backslash before a
/// pattern byte (`draft\(v2\)` from completion quoting) still escapes it.
/// A backslash that ends the value has nothing of its own to quote and is
/// literal, as in zsh: it must not escape the `|` or `)` that follows the
/// substitution in the word (`(<F>|$~osc|?)` with `osc` ending in ESC `\`,
/// where the escaped `|` dropped the `?` branch and comptest's esctest loop
/// never consumed a CR, hanging X07termcontrol on Linux).
pub(crate) fn subst_meta(value: &[u8], i: usize) -> bool {
    let b = value[i];
    if b == b'\\' && i + 1 == value.len() {
        // Paired backslashes quote each other. Only an unpaired final
        // backslash must be protected from the rest of the word.
        return value[..i].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1;
    }
    META.contains(&b)
        && !(cfg!(windows)
            && b == b'\\'
            && !value.get(i + 1).is_some_and(|next| META.contains(next)))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Case {
    #[default]
    Exact,
    Fold,
    Lower,
    Filesystem,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct Flags {
    case: Case,
    capture: bool,
    whole_match: bool,
    approximate: usize,
    pub(super) ksh: bool,
    pub(super) posix_identifiers: bool,
}
impl Flags {
    pub fn search(sensitive: bool) -> Self {
        Self {
            case: if sensitive { Case::Exact } else { Case::Lower },
            ..Default::default()
        }
    }
    pub fn filename() -> Self {
        Self {
            case: if cfg!(windows) {
                Case::Filesystem
            } else {
                Case::Exact
            },
            ..Self::default()
        }
    }
    pub fn exclusion(self) -> Self {
        Self {
            approximate: 0,
            capture: false,
            ..self
        }
    }
    pub fn scan_literals(self) -> bool {
        matches!(self.case, Case::Fold | Case::Lower) || self.approximate != 0
    }
}

#[derive(Debug)]
enum Member {
    Range(Unit, Unit),
    Class(String),
    ShellCharacters(Vec<Unit>),
}
#[derive(Debug)]
enum Atom {
    Literal(Unit),
    Any,
    Class(bool, Vec<Member>),
}
#[derive(Debug)]
enum Node {
    Atom(Atom, Flags),
    Anchor(bool),
    DecimalRange(u64, Option<u64>),
    Star,
    Sequence(Vec<Node>),
    Alternatives(Vec<Node>),
    LiteralChoices {
        words: std::collections::HashMap<Vec<Unit>, usize>,
        longest: usize,
    },
    Exclude(Box<Node>, Vec<Node>),
    Not(Box<Node>),
    Repeat(Box<Node>, bool),
    Counted(Box<Node>, u64, Option<u64>),
    Group(Box<Node>, Option<usize>),
}

#[derive(Clone, Debug)]
pub(crate) struct Pattern {
    root: std::sync::Arc<Node>,
    captures: usize,
    pub(super) flags: Flags,
}
// enable/disable -p walks zsh's pattern table in slot order (Src/pattern.c,
// pat_enables). Keep the single-character slots ahead of the ksh groups.
pub(super) const OPERATORS: [&str; 15] = [
    "|", "~", "(", "?", "*", "[", "<", "^", "#", "?(", "*(", "+(", "!(", r"\!(", "@(",
];
pub(super) fn disabled(mask: u16, c: char) -> bool {
    mask != 0
        && OPERATORS[..9]
            .iter()
            .position(|s| s.starts_with(c))
            .is_some_and(|i| mask & (1 << i) != 0)
}
struct Parser<'a> {
    disabled: u16,
    shell: Option<&'a Runtime>,
    chars: Vec<Unit>,
    at: usize,
    extended: bool,
    captures: usize,
    end_flags: Flags,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars
            .get(self.at)
            .map(|c| c.scalar().unwrap_or(char::REPLACEMENT_CHARACTER))
    }
    fn take(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn expression(&mut self, flags: Flags, depth: usize) -> Option<Node> {
        if depth > 64 {
            return None;
        }
        let mut branches = vec![];
        loop {
            let mut flags = flags;
            let base = self.sequence(&mut flags, depth)?;
            if depth == 0 {
                self.end_flags = flags;
            }
            let mut except = vec![];
            while self.exclusion() {
                self.at += 1;
                let mut exclude_flags = flags.exclusion();
                except.push(self.sequence(&mut exclude_flags, depth)?);
            }
            branches.push(if except.is_empty() {
                base
            } else {
                Node::Exclude(Box::new(base), except)
            });
            if disabled(self.disabled, '|') || !self.eat('|') {
                break;
            }
        }
        Some(if branches.len() == 1 {
            branches.pop()?
        } else {
            Node::alternatives(branches)
        })
    }
    fn exclusion(&self) -> bool {
        self.extended
            && !disabled(self.disabled, '~')
            && self.peek() == Some('~')
            && !matches!(self.chars.get(self.at + 1), None | Some(Scalar(')' | '|')))
    }
    fn sequence(&mut self, flags: &mut Flags, depth: usize) -> Option<Node> {
        if depth > 64 {
            return None;
        }
        let mut seq = vec![];
        while let Some(next) = self.peek() {
            if (next == '|' && !disabled(self.disabled, '|'))
                || (next == ')' && (depth > 0 || !disabled(self.disabled, '(')))
                || self.exclusion()
            {
                break;
            }
            let c = self.take()?;
            let ksh = flags.ksh
                && (self.disabled == 0
                    || !OPERATORS[9..]
                        .iter()
                        .enumerate()
                        .any(|(i, s)| s.starts_with(c) && self.disabled & (1 << (9 + i)) != 0));
            // zsh gives a quoted bang its own disable slot. Check that
            // slot before consuming the escape and parsing the same group.
            let c = if ksh
                && c == '\\'
                && self.chars[self.at..].starts_with(&[Scalar('!'), Scalar('(')])
            {
                self.take()?
            } else {
                c
            };
            let mut node = match c {
                c if disabled(self.disabled, c) => Node::Atom(Atom::Literal(Scalar(c)), *flags),
                '@' if ksh
                    && self.extended
                    && self.chars[self.at..].starts_with(&[Scalar('('), Scalar('#')]) =>
                {
                    continue;
                }
                '@' | '!' | '+' | '*' | '?' if ksh && self.eat('(') => {
                    let group = flags.capture.then(|| {
                        self.captures += 1;
                        self.captures - 1
                    });
                    let inner = self.expression(*flags, depth + 1)?;
                    if !self.eat(')') {
                        return None;
                    }
                    let body = Box::new(Node::Group(Box::new(inner), group.filter(|n| *n < 9)));
                    match c {
                        '!' => Node::Not(body),
                        '+' | '*' => Node::Repeat(body, c == '+'),
                        '?' => Node::Counted(body, 0, Some(1)),
                        _ => *body,
                    }
                }
                '(' if self.extended && !disabled(self.disabled, '#') && self.eat('#') => {
                    while !self.eat(')') {
                        match self.take()? {
                            'i' => flags.case = Case::Fold,
                            'l' => flags.case = Case::Lower,
                            'I' => flags.case = Case::Exact,
                            'b' => flags.capture = true,
                            'B' => flags.capture = false,
                            's' => seq.push(Node::Anchor(false)),
                            'e' => seq.push(Node::Anchor(true)),
                            'm' => flags.whole_match = true,
                            'M' => flags.whole_match = false,
                            'a' => flags.approximate = usize::try_from(self.decimal()?).ok()?,
                            _ => return None,
                        }
                    }
                    continue;
                }
                '(' => {
                    let group = flags.capture.then(|| {
                        self.captures += 1;
                        self.captures - 1
                    });
                    let inner = self.expression(*flags, depth + 1)?;
                    if !self.eat(')') {
                        return None;
                    }
                    Node::Group(Box::new(inner), group.filter(|n| *n < 9))
                }
                '^' if self.extended => Node::Not(Box::new(self.sequence(flags, depth + 1)?)),
                '*' => {
                    while self.eat('*') {}
                    Node::Star
                }
                '?' => Node::Atom(Atom::Any, *flags),
                '<' if self.peek().is_some_and(|c| c == '-' || c.is_ascii_digit()) => {
                    let low = self.decimal();
                    if !self.eat('-') {
                        return None;
                    }
                    let high = self.decimal();
                    if !self.eat('>') {
                        return None;
                    }
                    Node::DecimalRange(low.unwrap_or(0), high)
                }
                '[' => Node::Atom(self.class()?, *flags),
                '#' if self.extended => return None,
                '\\' => {
                    self.take();
                    Node::Atom(Atom::Literal(self.chars[self.at - 1]), *flags)
                }
                _ => Node::Atom(Atom::Literal(self.chars[self.at - 1]), *flags),
            };
            if self.extended && !disabled(self.disabled, '#') && self.eat('#') {
                node = Node::Repeat(Box::new(node), self.eat('#'));
            } else if self.extended
                && !disabled(self.disabled, '#')
                && self.chars[self.at..].starts_with(&[Scalar('('), Scalar('#'), Scalar('c')])
            {
                self.at += 3;
                let min = self.decimal();
                let max = if self.eat(',') {
                    self.decimal()
                } else {
                    Some(min?)
                };
                if min.is_none() && max.is_none()
                    || max.is_some_and(|n| n < min.unwrap_or(0))
                    || !self.eat(')')
                {
                    return None;
                }
                node = Node::Counted(Box::new(node), min.unwrap_or(0), max);
            }
            seq.push(node);
        }
        Some(Node::Sequence(seq))
    }
    fn class_char(&mut self) -> Option<Unit> {
        self.eat('\\');
        self.take()?;
        Some(self.chars[self.at - 1])
    }
    fn decimal(&mut self) -> Option<u64> {
        let mut value: Option<u64> = None;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            value = Some(
                value
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(u64::from(digit)),
            );
            self.at += 1;
        }
        value
    }
    fn shell_characters(&self, class: &str) -> Vec<Unit> {
        let (name, default): (_, &[u8]) = if class == "WORD" {
            ("WORDCHARS", b"*?_-.[]~=/&;!#$%^(){}<>")
        } else {
            ("IFS", b" \t\n\0")
        };
        let bytes = self
            .shell
            .and_then(|state| {
                if let Some(param) = state.variables.get(name) {
                    return match &param.data {
                        Data::Scalar(bytes) if !param.unset => Some(bytes.as_slice()),
                        _ => None,
                    };
                }
                state
                    .environment
                    .get(name)
                    .map(|value| value.as_encoded_bytes())
            })
            .unwrap_or(default);
        let values = chars(bytes);
        if class != "IFSSPACE" {
            return values;
        }
        let mut whitespace = Vec::new();
        let mut it = values.into_iter().peekable();
        while let Some(c) = it.next() {
            if matches!(c, Scalar(' ' | '\n' | '\t')) && it.next_if_eq(&c).is_none() {
                whitespace.push(c);
            }
        }
        whitespace
    }

    fn class(&mut self) -> Option<Atom> {
        let negated = self.eat('^') || self.eat('!');
        let mut members = vec![];
        loop {
            if self.peek() == Some(']')
                && (!members.is_empty() || !self.chars[self.at + 1..].contains(&Scalar(']')))
                && self.eat(']')
            {
                break;
            }
            if self.chars[self.at..].starts_with(&[Scalar('['), Scalar(':')])
                && let Some(len) = self.chars[self.at + 2..]
                    .windows(2)
                    .position(|s| s == [Scalar(':'), Scalar(']')])
            {
                let name: String = self.chars[self.at + 2..self.at + 2 + len]
                    .iter()
                    .map(|u| u.scalar())
                    .collect::<Option<_>>()?;
                if matches!(name.as_str(), "IFS" | "IFSSPACE" | "WORD") {
                    members.push(Member::ShellCharacters(self.shell_characters(&name)));
                }
                if !matches!(name.as_str(), "IFS" | "IFSSPACE") {
                    members.push(Member::Class(name));
                }
                self.at += len + 4;
            } else {
                let start = self.class_char()?;
                let end = if self.peek() == Some('-')
                    && self.chars.get(self.at + 1) != Some(&Scalar(']'))
                {
                    self.at += 1;
                    self.class_char()?
                } else {
                    start
                };
                members.push(Member::Range(start, end));
            }
        }
        Some(Atom::Class(negated, members))
    }
}

fn class_contains(name: &str, c: char) -> bool {
    match name {
        "alnum" => c.is_alphanumeric(),
        "alpha" => c.is_alphabetic(),
        "blank" => matches!(c, ' ' | '\t'),
        "cntrl" => c.is_control(),
        "digit" => c.is_ascii_digit(),
        "graph" => !c.is_control() && !c.is_whitespace(),
        "lower" => c.is_lowercase(),
        "print" => !c.is_control(),
        "punct" => c.is_ascii_punctuation(),
        "space" => c.is_whitespace(),
        "upper" => c.is_uppercase(),
        "xdigit" => c.is_ascii_hexdigit(),
        "word" => c == '_' || c.is_alphanumeric(),
        "ascii" => c.is_ascii(),
        _ => false,
    }
}
impl Atom {
    fn accepts(&self, input: &[Unit], flags: Flags) -> bool {
        let Some(&c) = input.first() else {
            return false;
        };
        let case = flags.case;
        let lower = |c: char| c.to_lowercase().next().unwrap();
        let in_range = |a: Unit, b: Unit| {
            if (a..=b).contains(&c) {
                return true;
            }
            let (Scalar(a), Scalar(b), Scalar(c)) = (a, b, c) else {
                return false;
            };
            (matches!(case, Case::Fold | Case::Filesystem)
                || matches!(case, Case::Lower) && a.is_lowercase() && b.is_lowercase())
                && (lower(a)..=lower(b)).contains(&lower(c))
        };
        match self {
            Self::Any => true,
            Self::Literal(p) => in_range(*p, *p),
            Self::Class(negated, set) => {
                *negated
                    != set.iter().any(|m| match m {
                        Member::Range(a, b) => {
                            (*a..=*b).contains(&c)
                                || matches!(case, Case::Filesystem) && in_range(*a, *b)
                        }
                        Member::ShellCharacters(chars) => chars.contains(&c),
                        Member::Class(name) if name == "INCOMPLETE" => incomplete(input),
                        Member::Class(name) if name == "INVALID" => {
                            matches!(c, Unit::Invalid(_)) && !incomplete(input)
                        }
                        Member::Class(name) => c.scalar().is_some_and(|c| match name.as_str() {
                            "WORD" => {
                                c.is_alphanumeric()
                                    || !c.is_ascii()
                                        && unicode_width::UnicodeWidthChar::width(c) == Some(0)
                                        && !c.is_control()
                            }
                            "IDENT" => {
                                c == '_'
                                    || c.is_alphanumeric()
                                        && (!flags.posix_identifiers || c.is_ascii())
                            }
                            _ => class_contains(name, c),
                        }),
                    })
            }
        }
    }
}

#[derive(Clone)]
struct State {
    pos: usize,
    protect_dot: bool,
    edits: usize,
    // A transposition consumed the second character first. The next atom
    // must consume the first before normal matching can resume.
    pending: bool,
    groups: Vec<Option<Range<usize>>>,
}
impl State {
    fn key(&self) -> (usize, usize, bool) {
        (self.pos, self.edits, self.pending)
    }
    fn at(&self, pos: usize) -> Self {
        Self {
            pos,
            ..self.clone()
        }
    }
}
fn unique(states: &mut Vec<State>) {
    let mut seen = HashSet::new();
    states.retain(|s| seen.insert(s.key()));
}

struct MatchBudget(usize);
impl MatchBudget {
    fn new(captures: usize) -> Self {
        let state_bytes = size_of::<State>() + captures * size_of::<Option<Range<usize>>>();
        Self(1_000_000.min(64 * 1024 * 1024 / state_bytes))
    }
    fn charge(&mut self, count: usize) -> Result<()> {
        self.0 = self
            .0
            .checked_sub(count)
            .ok_or_else(|| Fault::error("pattern match too large"))?;
        Ok(())
    }
}
#[cfg(test)]
#[test]
fn approximate_transitions_emit_each_state_once() {
    let atom = Node::Atom(
        Atom::Literal(Scalar('a')),
        Flags {
            approximate: 64,
            ..Default::default()
        },
    );
    let initial = State {
        pos: 0,
        protect_dot: false,
        edits: 0,
        pending: false,
        groups: vec![],
    };
    let states = atom
        .advance(&[Scalar('a'); 64], initial.clone(), &mut MatchBudget(512))
        .unwrap();
    let keys: HashSet<_> = states.iter().map(State::key).collect();
    assert_eq!(states.len(), keys.len());
    assert!(keys.contains(&(64, 63, false)));
    assert!(keys.contains(&(1, 1, true)));
    let result = atom.advance(&[Scalar('a'); 64], initial, &mut MatchBudget(32));
    assert!(matches!(result, Err(e) if e.message == "pattern match too large"));
}

#[cfg(test)]
#[test]
fn compdump_indexes_distinct_literal_branches() {
    let p = Pattern::compile(b"_a|_ab|_abc|_b|_c|_d|_e|_f", true, Flags::default()).unwrap();
    assert!(matches!(*p.root, Node::LiteralChoices { ref words, .. } if words.len() == 8));
    assert!(p.matches(b"_ab") && !p.matches(b"_abcd"));
}

impl Node {
    fn alternatives(branches: Vec<Node>) -> Self {
        // compdump joins hundreds of function names into a single pattern.
        // Index exact literal branches once while retaining their match order.
        if branches.len() >= 8 {
            let mut words = std::collections::HashMap::new();
            let mut longest = 0;
            for (i, branch) in branches.iter().enumerate() {
                let Self::Sequence(nodes) = branch else {
                    return Self::Alternatives(branches);
                };
                let mut word = Vec::new();
                for node in nodes {
                    match node {
                        Self::Atom(Atom::Literal(c), flags)
                            if flags.case == Case::Exact && flags.approximate == 0 =>
                        {
                            word.push(*c)
                        }
                        _ => return Self::Alternatives(branches),
                    }
                }
                longest = longest.max(word.len());
                words.entry(word).or_insert(i);
            }
            Self::LiteralChoices { words, longest }
        } else {
            Self::Alternatives(branches)
        }
    }
    fn advance(&self, input: &[Unit], s: State, work: &mut MatchBudget) -> Result<Vec<State>> {
        work.charge(1)?;
        let initial_dot = s.protect_dot && s.pos == 0;
        Ok(match self {
            Self::Star | Self::Not(_) if initial_dot => vec![],
            Self::DecimalRange(low, high) => {
                let mut value = 0u64;
                let mut out = vec![];
                if !s.pending {
                    for (offset, c) in input[s.pos..].iter().enumerate() {
                        let Some(digit) = c.scalar().and_then(|c| c.to_digit(10)) else {
                            break;
                        };
                        value = value.saturating_mul(10).saturating_add(u64::from(digit));
                        if high.is_some_and(|hi| value > hi) {
                            break;
                        }
                        if value >= *low {
                            work.charge(1)?;
                            out.push(s.at(s.pos + offset + 1));
                        }
                    }
                }
                out.reverse();
                out
            }
            Self::Atom(atom, _) if initial_dot && !matches!(atom, Atom::Literal(Scalar('.'))) => {
                vec![]
            }
            Self::Atom(atom, flags) => {
                let pos = s.pos;
                let accepts = |i: usize| {
                    input
                        .get(i..)
                        .is_some_and(|tail| atom.accepts(tail, *flags))
                };
                if s.pending {
                    return Ok(if matches!(atom, Atom::Literal(_)) && accepts(pos - 1) {
                        vec![State {
                            pending: false,
                            ..s.at(pos + 1)
                        }]
                    } else {
                        vec![]
                    });
                }
                let mut out = vec![];
                if accepts(pos) {
                    out.push(s.at(pos + 1));
                }
                let budget = flags.approximate.saturating_sub(s.edits);
                if budget > 0 && !initial_dot {
                    // Skip extra input before this atom, then try the remaining
                    // literal edits. Character classes only accept members.
                    let last = budget.min(input.len() - pos);
                    work.charge(last + 1)?;
                    let mut emitted_tails = false;
                    for skipped in 0..=last {
                        let at = pos + skipped;
                        let state = State {
                            edits: s.edits + skipped,
                            ..s.at(at)
                        };
                        // End position and edit count depend only on skipped
                        // + extra. The first accepting position covers the
                        // entire suffix reachable from all later accepts.
                        if !emitted_tails && accepts(at) {
                            emitted_tails = true;
                            let tail = (budget - skipped).min(input.len() - at - 1);
                            work.charge(tail + 1)?;
                            for extra in usize::from(skipped == 0)..=tail {
                                out.push(State {
                                    edits: state.edits + extra,
                                    ..state.at(at + 1 + extra)
                                });
                            }
                        }
                        if skipped < budget && matches!(atom, Atom::Literal(_)) {
                            work.charge(3)?;
                            let edit = State {
                                edits: state.edits + 1,
                                ..state
                            };
                            out.push(edit.clone());
                            if at < input.len() {
                                out.push(edit.at(at + 1));
                            }
                            if accepts(at + 1) {
                                out.push(State {
                                    pending: true,
                                    ..edit.at(at + 1)
                                });
                            }
                        }
                    }
                }
                out
            }
            Self::Anchor(end) => (s.pos == if *end { input.len() } else { 0 })
                .then_some(s)
                .into_iter()
                .collect(),
            Self::Star => {
                work.charge(input.len() - s.pos + 1)?;
                (s.pos..=input.len()).rev().map(|pos| s.at(pos)).collect()
            }
            Self::Sequence(seq) => {
                let mut states = vec![s];
                for item in seq {
                    if matches!(item, Self::Star) {
                        // Every star reaches a suffix of the same endpoints. Visit
                        // each endpoint once and retain the first (greedy) captures.
                        let mut limits = std::collections::HashMap::new();
                        let mut next = vec![];
                        for s in states {
                            if s.pending || s.protect_dot && s.pos == 0 {
                                continue;
                            }
                            let limit = limits.entry(s.edits).or_insert(input.len() + 1);
                            work.charge(limit.saturating_sub(s.pos))?;
                            next.extend((s.pos..*limit).rev().map(|pos| s.at(pos)));
                            *limit = (*limit).min(s.pos);
                        }
                        states = next;
                    } else {
                        states = item.advance_all(input, states, work)?;
                    }
                    if states.is_empty() {
                        break;
                    }
                }
                states
            }
            Self::LiteralChoices { words, longest } => {
                let mut ends = vec![];
                if s.pending {
                    // The first literal completes a transposition begun by the
                    // previous atom. Empty branches leave it pending.
                    work.charge(words.len())?;
                    for (word, &order) in words {
                        if let Some((first, tail)) = word.split_first() {
                            if input.get(s.pos - 1) == Some(first)
                                && input[s.pos + 1..].starts_with(tail)
                            {
                                ends.push((
                                    order,
                                    State {
                                        pending: false,
                                        ..s.at(s.pos + word.len())
                                    },
                                ));
                            }
                        } else {
                            ends.push((order, s.clone()));
                        }
                    }
                } else {
                    work.charge((*longest).min(input.len() - s.pos) + 1)?;
                    for len in 0..=(*longest).min(input.len() - s.pos) {
                        if let Some(order) = words.get(&input[s.pos..s.pos + len]) {
                            ends.push((*order, s.at(s.pos + len)));
                        }
                    }
                }
                ends.sort_unstable_by_key(|&(order, _)| order);
                ends.into_iter().map(|(_, state)| state).collect()
            }
            Self::Alternatives(branches) => {
                let mut out = vec![];
                let mut seen = HashSet::new();
                for branch in branches {
                    out.extend(
                        branch
                            .advance(input, s.clone(), work)?
                            .into_iter()
                            .filter(|s| seen.insert(s.key())),
                    );
                }
                out
            }
            Self::Group(inner, group) => {
                let start = s.pos;
                let mut states = inner.advance(input, s, work)?;
                if let Some(group) = group {
                    for end in &mut states {
                        end.groups[*group] = Some(start..end.pos);
                    }
                }
                states
            }
            Self::Repeat(inner, required) => {
                let mut out = if *required {
                    inner.advance(input, s, work)?
                } else {
                    vec![s]
                };
                unique(&mut out);
                let mut seen: HashSet<_> = out.iter().map(State::key).collect();
                let mut i = 0;
                while i < out.len() {
                    for next in inner.advance(input, out[i].clone(), work)? {
                        if seen.insert(next.key()) {
                            out.push(next);
                        }
                    }
                    i += 1;
                }
                out.sort_by_key(|s| std::cmp::Reverse(s.pos));
                out
            }
            Self::Counted(inner, min, max) => {
                let mut frontier = vec![s];
                let mut out = vec![];
                let mut accepted = HashSet::new();
                let mut count = 0;
                loop {
                    if count >= *min {
                        work.charge(frontier.len())?;
                        out.extend(
                            frontier
                                .iter()
                                .filter(|s| accepted.insert(s.key()))
                                .cloned(),
                        );
                    }
                    if Some(count) == *max || frontier.is_empty() {
                        break;
                    }
                    let next = inner.advance_all(input, frontier.iter().cloned(), work)?;
                    // A nullable pattern can repeat without consuming input.
                    // Once its endpoints stabilize, larger counts add no matches.
                    if next
                        .iter()
                        .map(State::key)
                        .eq(frontier.iter().map(State::key))
                    {
                        if count < *min {
                            out.extend(next);
                        }
                        break;
                    }
                    frontier = next;
                    count += 1;
                }
                out.sort_by_key(|s| std::cmp::Reverse(s.pos));
                out
            }
            Self::Exclude(base, except) => {
                let mut ends = HashSet::new();
                for n in except {
                    ends.extend(
                        n.advance(input, s.clone(), work)?
                            .into_iter()
                            .map(|s| s.pos),
                    );
                }
                base.advance(input, s, work)?
                    .into_iter()
                    .filter(|s| !ends.contains(&s.pos))
                    .collect()
            }
            Self::Not(inner) => {
                let ends: HashSet<_> = inner
                    .advance(input, s.clone(), work)?
                    .into_iter()
                    .map(|s| s.pos)
                    .collect();
                work.charge(input.len() - s.pos + 1)?;
                (s.pos..=input.len())
                    .rev()
                    .filter(|p| !ends.contains(p))
                    .map(|p| s.at(p))
                    .collect()
            }
        })
    }

    fn advance_all(
        &self,
        input: &[Unit],
        states: impl IntoIterator<Item = State>,
        work: &mut MatchBudget,
    ) -> Result<Vec<State>> {
        let mut seen = HashSet::new();
        let mut next = vec![];
        for state in states {
            next.extend(
                self.advance(input, state, work)?
                    .into_iter()
                    .filter(|s| seen.insert(s.key())),
            );
        }
        Ok(next)
    }
}

// Keep malformed bytes distinct from every Unicode scalar, including U+FFFD.
// A valid sequence after a malformed byte still counts as one character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Unit {
    Scalar(char),
    Invalid(u8),
}
use Unit::Scalar;

impl Unit {
    fn scalar(self) -> Option<char> {
        match self {
            Scalar(c) => Some(c),
            Self::Invalid(_) => None,
        }
    }
}

// Only a truncated sequence at the end of the subject is incomplete.
// The same leading byte followed by a non-continuation is invalid.
fn incomplete(input: &[Unit]) -> bool {
    let mut bytes = [0; 3];
    if input.len() > bytes.len() {
        return false;
    }
    for (dest, unit) in bytes.iter_mut().zip(input) {
        let Unit::Invalid(b) = unit else { return false };
        *dest = *b;
    }
    std::str::from_utf8(&bytes[..input.len()]).is_err_and(|err| err.error_len().is_none())
}

pub(crate) fn chars(bytes: &[u8]) -> Vec<Unit> {
    let mut units = Vec::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        units.extend(chunk.valid().chars().map(Scalar));
        units.extend(chunk.invalid().iter().copied().map(Unit::Invalid));
    }
    units
}
pub(super) struct Subject<'a> {
    bytes: &'a [u8],
    chars: Vec<Unit>,
    offsets: Vec<usize>,
}
impl<'a> Subject<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        let chars = chars(bytes);
        let mut offsets = Vec::with_capacity(chars.len() + 1);
        let mut offset = 0;
        for unit in &chars {
            offsets.push(offset);
            offset += unit.scalar().map_or(1, char::len_utf8);
        }
        offsets.push(offset);
        Self {
            bytes,
            chars,
            offsets,
        }
    }
    pub fn len(&self) -> usize {
        self.chars.len()
    }
    pub fn slice(&self, range: Range<usize>) -> &[u8] {
        &self.bytes[self.offsets[range.start]..self.offsets[range.end]]
    }
}
#[derive(Clone, Copy)]
pub(super) enum End {
    Full,
    Longest,
    Shortest,
}

#[derive(Default)]
pub(super) struct Cache {
    groups: std::collections::HashMap<(bool, Flags), std::collections::HashMap<Vec<u8>, Pattern>>,
    count: usize,
}

/// These bytes have their literal meaning in every shell pattern mode.
pub(super) fn plain(source: &[u8]) -> bool {
    source
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(b))
}

impl Pattern {
    pub fn compile(source: &[u8], extended: bool, flags: Flags) -> Result<Self> {
        Self::compile_in(source, extended, flags, None)
    }
    pub(super) fn compile_in(
        source: &[u8],
        extended: bool,
        flags: Flags,
        shell: Option<&Runtime>,
    ) -> Result<Self> {
        // Dynamic character classes embed the current IFS or WORDCHARS. Avoid
        // caching bracket classes containing a named class when a shell is present.
        let Some(shell) = shell.filter(|sh| {
            sh.disabled.patterns == 0
                && source.len() <= 1024
                && !source.windows(2).any(|s| s == b"[:")
        }) else {
            return Self::parse(source, extended, flags, shell);
        };
        let mut cache = shell.pattern_cache.lock().unwrap();
        let group = (extended, flags);
        if let Some(pat) = cache.groups.get(&group).and_then(|m| m.get(source)) {
            return Ok(pat.clone());
        }
        let pat = Self::parse(source, extended, flags, Some(shell))?;
        if cache.count >= 256 {
            cache.groups.clear();
            cache.count = 0;
        }
        cache
            .groups
            .entry(group)
            .or_default()
            .insert(source.into(), pat.clone());
        cache.count += 1;
        Ok(pat)
    }
    fn parse(source: &[u8], extended: bool, flags: Flags, shell: Option<&Runtime>) -> Result<Self> {
        key_span!(PatternCompile);
        let mut parser = Parser {
            disabled: shell.map_or(0, |sh| sh.disabled.patterns),
            shell,
            chars: chars(source),
            at: 0,
            extended,
            captures: 0,
            end_flags: flags,
        };
        let root = parser
            .expression(flags, 0)
            .filter(|_| parser.peek().is_none())
            .ok_or_else(|| {
                Fault::error(format!("bad pattern: {}", String::from_utf8_lossy(source)))
            })?;
        Ok(Self {
            root: root.into(),
            captures: parser.captures.min(9),
            flags: parser.end_flags,
        })
    }
    fn matched(
        &self,
        input: &[Unit],
        start: usize,
        end: End,
        edits: usize,
        protect_dot: bool,
    ) -> Result<Option<State>> {
        let initial = State {
            pos: start,
            protect_dot,
            edits,
            pending: false,
            groups: vec![None; self.captures],
        };
        Ok(self
            .root
            .advance(input, initial, &mut MatchBudget::new(self.captures))?
            .into_iter()
            .filter(|s| !s.pending && (!matches!(end, End::Full) || s.pos == input.len()))
            .min_by_key(|s| {
                (
                    s.edits,
                    match end {
                        End::Full => 0,
                        End::Shortest => s.pos,
                        End::Longest => input.len() - s.pos,
                    },
                )
            }))
    }
    pub fn filename_match(
        &self,
        input: &[u8],
        edits: usize,
        protect_dot: bool,
    ) -> Result<Option<usize>> {
        Ok(self
            .matched(&chars(input), 0, End::Full, edits, protect_dot)?
            .map(|s| s.edits))
    }
    pub fn matches(&self, input: &[u8]) -> bool {
        matches!(self.filename_match(input, 0, false), Ok(Some(_)))
    }
    /// `matches` on input already decoded the way `chars` decodes it.
    pub(crate) fn matches_chars(&self, input: &[Unit]) -> bool {
        matches!(self.matched(input, 0, End::Full, 0, false), Ok(Some(_)))
    }
    pub fn prefix_end(&self, input: &[Unit], start: usize) -> Option<usize> {
        self.matched(input, start, End::Longest, 0, false)
            .ok()?
            .map(|state| state.pos)
    }
}

impl Shell<'_> {
    pub fn compile_pattern(&self, pat: &[u8]) -> Result<Pattern> {
        key_span!(Pattern);
        Pattern::compile_in(
            pat,
            self.options.contains("extendedglob"),
            Flags {
                ksh: self.options.contains("kshglob"),
                posix_identifiers: self.options.contains("posixidentifiers"),
                ..Default::default()
            },
            Some(self),
        )
    }
    pub(super) fn match_word_pattern(
        &mut self,
        raw: &str,
        subject: &[u8],
        fds: &Descriptors,
    ) -> Result<bool> {
        if plain(raw.as_bytes()) {
            return Ok(raw.as_bytes() == subject);
        }
        let source = self.pattern_argument(raw, fds)?;
        if plain(&source) {
            return Ok(source == subject);
        }
        let pattern = self.compile_pattern(&source)?;
        self.match_pattern(&pattern, subject, fds)
    }
    pub fn match_pattern(
        &mut self,
        pat: &Pattern,
        input: &[u8],
        fds: &Descriptors,
    ) -> Result<bool> {
        Ok(self
            .match_at(pat, &Subject::new(input), 0, End::Full, fds)?
            .is_some())
    }
    pub fn match_at(
        &mut self,
        pat: &Pattern,
        input: &Subject<'_>,
        start: usize,
        end: End,
        fds: &Descriptors,
    ) -> Result<Option<usize>> {
        let Some(state) = pat.matched(&input.chars, start, end, 0, false)? else {
            return Ok(None);
        };
        if pat.flags.whole_match {
            let base = usize::from(!self.options.contains("ksharrays"));
            for (name, value) in [
                ("MATCH", input.slice(start..state.pos).to_vec()),
                ("MBEGIN", (start + base).to_string().into_bytes()),
                (
                    "MEND",
                    ((state.pos + base) as isize - 1).to_string().into_bytes(),
                ),
            ] {
                self.assign(name, Data::Scalar(value), false, fds)?;
            }
        }
        if !state.groups.is_empty() {
            let mut matches = vec![];
            let mut begins = vec![];
            let mut ends = vec![];
            let base = usize::from(!self.options.contains("ksharrays"));
            for group in state.groups {
                if let Some(range) = group {
                    begins.push((range.start + base).to_string().into_bytes());
                    ends.push(((range.end + base) as isize - 1).to_string().into_bytes());
                    matches.push(input.slice(range).to_vec());
                } else {
                    begins.push(b"-1".to_vec());
                    ends.push(b"-1".to_vec());
                    matches.push(vec![]);
                }
            }
            for (name, values) in [("match", matches), ("mbegin", begins), ("mend", ends)] {
                self.assign(name, Data::Array(values), false, fds)?;
            }
        }
        Ok(Some(state.pos))
    }
}

#[cfg(test)]
#[test]
fn cached_patterns_follow_lexical_options_and_live_character_classes() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    let a = sh.compile_pattern(b"^abc").unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &a.root,
        &sh.compile_pattern(b"^abc").unwrap().root
    ));
    assert!(!a.matches(b"xyz"));
    sh.options.insert("extendedglob");
    assert!(sh.compile_pattern(b"^abc").unwrap().matches(b"xyz"));
    sh.evaluate(b"IFS=:", "test", &fds).unwrap();
    assert!(sh.compile_pattern(b"[[:IFS:]]").unwrap().matches(b":"));
    sh.evaluate(b"IFS=,", "test", &fds).unwrap();
    assert!(!sh.compile_pattern(b"[[:IFS:]]").unwrap().matches(b":"));
}

#[test]
fn toggles_change_cached_extended_and_ksh_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.options.insert("extendedglob");
    sh.options.insert("kshglob");
    for (op, source, value) in [
        ("^", "^red", "blue"),
        ("~", "*~red", "blue"),
        ("|", "(red|blue)", "blue"),
        ("(", "(red)", "red"),
        ("@(", "@(red)", "red"),
        ("+(", "+(ab)", "abab"),
        ("!(", "!(red)", "blue"),
        ("*(", "*(ab)", ""),
        ("?(", "?(ab)", ""),
    ] {
        for (cmd, expected) in [("enable", true), ("disable", false), ("enable", true)] {
            sh.evaluate(format!("{cmd} -p '{op}'").as_bytes(), "test", &fds)
                .unwrap();
            assert_eq!(
                sh.compile_pattern(source.as_bytes())
                    .unwrap()
                    .matches(value.as_bytes()),
                expected,
                "{cmd} {op}"
            );
        }
    }
}
