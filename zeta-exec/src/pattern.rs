//! Rust pattern implementation modelled on zsh Src/pattern.c. See THIRD-PARTY-NOTICES.md.
use crate::{Data, Descriptors, Fault, Result, Runtime, Shell, bounds};
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher},
    ops::Range,
};

#[derive(Default)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    fn write(&mut self, mut bytes: &[u8]) {
        const K: u64 = 0x517cc1b727220a95;
        let mut h = self.0;
        while let Some((chunk, rest)) = bytes.split_first_chunk::<8>() {
            h = (h.rotate_left(5) ^ u64::from_ne_bytes(*chunk)).wrapping_mul(K);
            bytes = rest;
        }
        if let Some((chunk, rest)) = bytes.split_first_chunk::<4>() {
            h = (h.rotate_left(5) ^ u64::from(u32::from_ne_bytes(*chunk))).wrapping_mul(K);
            bytes = rest;
        }
        if let Some((chunk, rest)) = bytes.split_first_chunk::<2>() {
            h = (h.rotate_left(5) ^ u64::from(u16::from_ne_bytes(*chunk))).wrapping_mul(K);
            bytes = rest;
        }
        if let Some(&b) = bytes.first() {
            h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
        }
        self.0 = h;
    }
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517cc1b727220a95);
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517cc1b727220a95);
    }
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517cc1b727220a95);
    }
    fn write_u8(&mut self, i: u8) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517cc1b727220a95);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type FastBuildHasher = BuildHasherDefault<FastHasher>;
type FastHashMap<K, V> = HashMap<K, V, FastBuildHasher>;
type FastHashSet<K> = HashSet<K, FastBuildHasher>;

pub(crate) const META: &[u8] = b"*?[]\\()|^~#!-:@+<";
/// The (b) flag quotes the pattern tokens recognized during substitution.
pub(crate) const QUOTE_META: &[u8] = b"*?[]\\()|^~#<>";

/// Whether byte `i` of a substituted value is active under GLOB_SUBST
/// (`${~name}`). A backslash before ordinary text is literal. On Windows
/// that can be a path separator, as in `$fpath` built from `FPATH`.
/// Treating it as an escape dropped every separator, so compaudit's file count was
/// 0 and compinit rebuilt its dump on every start. A backslash before a
/// pattern byte (`draft\(v2\)` from completion quoting) still escapes it.
/// A backslash that ends the value has nothing of its own to quote and is
/// literal, as in zsh: it must not escape the `|` or `)` that follows the
/// substitution in the word (`(<F>|$~osc|?)` with `osc` ending in ESC `\`,
/// where the escaped `|` dropped the `?` branch and comptest's esctest loop
/// never consumed a CR, hanging X07termcontrol on Linux).
pub(crate) fn subst_meta(value: &[u8], i: usize) -> bool {
    let b = value[i];
    // Some bytes in META only have meaning in context (e.g. a qualifier
    // or a ksh glob). They don't consume a preceding substitution escape.
    if b == b'\\'
        && !value
            .get(i + 1)
            .is_some_and(|c| QUOTE_META.contains(c) || matches!(c, b'!' | b'-'))
    {
        // Count only at the end of a run. Keep complete pairs active.
        return value[..i].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1;
    }
    META.contains(&b)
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
        words: FastHashMap<Vec<Unit>, usize>,
        longest: usize,
    },
    Exclude(Box<Node>, Vec<Node>),
    Not(Box<Node>),
    Repeat(Box<Node>, bool),
    Counted(Box<Node>, u64, Option<u64>),
    Group(Box<Node>, Option<usize>),
}

#[derive(Debug)]
struct Root {
    node: Node,
    /// The same pattern in a form that is walked along the bytes, if it has
    /// one; found when first matched.
    quick: std::sync::OnceLock<Quick>,
}

/// What can answer for a whole input without the sets of states of the tree.
#[derive(Debug)]
enum Quick {
    Line(Line),
    Walk(Walk),
    Tree,
}

impl Quick {
    fn new(node: &Node) -> Self {
        match Line::new(node) {
            Some(line) => Self::Line(line),
            None => Walk::new(node).map_or(Self::Tree, Self::Walk),
        }
    }
}

impl std::ops::Deref for Root {
    type Target = Node;
    fn deref(&self) -> &Node {
        &self.node
    }
}

/// One step of a pattern without groups, alternatives or allowed errors.
#[derive(Debug, PartialEq)]
enum Step {
    Byte(u8),
    /// The ASCII characters that are accepted, as bits.
    Set(u128),
    Star,
}

/// A pattern that is nothing but characters, classes and stars in a row.
/// It is matched on the bytes, with one way back: to the last star.
#[derive(Debug)]
struct Line {
    steps: Vec<Step>,
    /// It starts with a dot of its own, as a hidden file name demands.
    dotted: bool,
    /// A step counts characters, so the input has to be ASCII.
    ascii: bool,
}

impl Line {
    fn new(node: &Node) -> Option<Self> {
        let nodes = match node {
            Node::Sequence(nodes) => nodes.as_slice(),
            node => std::slice::from_ref(node),
        };
        let mut line = Self {
            steps: Vec::with_capacity(nodes.len()),
            dotted: matches!(nodes, [Node::Atom(Atom::Literal(Scalar('.')), _), ..]),
            ascii: false,
        };
        for node in nodes {
            line.steps.push(match node {
                Node::Star => Step::Star,
                Node::Atom(_, flags) if flags.approximate != 0 => return None,
                Node::Atom(Atom::Literal(unit), flags) if flags.case == Case::Exact => match unit {
                    Scalar(c) if c.is_ascii() => Step::Byte(*c as u8),
                    _ => return None,
                },
                Node::Atom(atom, flags) => {
                    line.ascii = true;
                    let accepted = |b: &u8| atom.accepts(&[Scalar(char::from(*b))], *flags);
                    Step::Set((0..128).filter(accepted).fold(0, |set, b| set | 1 << b))
                }
                _ => return None,
            });
        }
        Some(line)
    }

    fn matches(&self, input: &[u8]) -> bool {
        let (mut at, mut i) = (0, 0);
        let mut star = None;
        loop {
            let forward = match self.steps.get(at) {
                Some(Step::Star) => {
                    star = Some((at + 1, i));
                    at += 1;
                    if at == self.steps.len() {
                        return true;
                    }
                    continue;
                }
                Some(Step::Byte(b)) => input.get(i) == Some(b),
                Some(Step::Set(set)) => input.get(i).is_some_and(|b| set >> b & 1 != 0),
                None if i == input.len() => return true,
                None => false,
            };
            if forward {
                at += 1;
                i += 1;
                continue;
            }
            let Some((after, from)) = &mut star else {
                return false;
            };
            if *from == input.len() {
                return false;
            }
            *from += 1;
            (at, i) = (*after, *from);
        }
    }
}

/// One part of a pattern with groups.
#[derive(Debug)]
enum Part {
    Byte(u8),
    /// The ASCII characters that are accepted, as bits.
    Set(u128),
    Star,
    /// A group: one of these rows.
    Choice(Vec<Vec<Part>>),
}

/// A pattern of characters, classes, stars and groups of alternatives. Each
/// way through it is tried along the bytes, where the tree would carry the
/// set of all places at once. Most such patterns have few ways: `*.(c|h)`,
/// `(-*|+*)`. One with many gives up after a number of steps, and the tree
/// answers.
#[derive(Debug)]
struct Walk {
    parts: Vec<Part>,
    /// A part counts characters, so the input has to be ASCII.
    ascii: bool,
}

/// What follows a group, while one of its rows is tried.
struct Rest<'a> {
    parts: &'a [Part],
    then: Option<&'a Rest<'a>>,
}

impl Walk {
    /// More parts than this are left to the tree: a row inside a row takes
    /// room on the stack.
    const PARTS: usize = 256;

    fn new(node: &Node) -> Option<Self> {
        let mut walk = Self {
            parts: Vec::new(),
            ascii: false,
        };
        let mut left = Self::PARTS;
        walk.parts = walk.row(node, &mut left)?;
        Some(walk)
    }

    fn row(&mut self, node: &Node, left: &mut usize) -> Option<Vec<Part>> {
        let nodes = match node {
            Node::Sequence(nodes) => nodes.as_slice(),
            node => std::slice::from_ref(node),
        };
        let mut parts = Vec::with_capacity(nodes.len());
        for node in nodes {
            *left = left.checked_sub(1)?;
            parts.push(match node {
                Node::Star => Part::Star,
                Node::Atom(_, flags) if flags.approximate != 0 => return None,
                // A dot is itself in every case, and the one character that
                // may open a hidden name.
                Node::Atom(Atom::Literal(Scalar('.')), _) => Part::Byte(b'.'),
                Node::Atom(Atom::Literal(unit), flags) if flags.case == Case::Exact => match unit {
                    Scalar(c) if c.is_ascii() => Part::Byte(*c as u8),
                    _ => return None,
                },
                Node::Atom(atom, flags) => {
                    self.ascii = true;
                    let accepted = |b: &u8| atom.accepts(&[Scalar(char::from(*b))], *flags);
                    Part::Set((0..128).filter(accepted).fold(0, |set, b| set | 1 << b))
                }
                Node::Group(inner, None) => Part::Choice(self.rows(inner, left)?),
                Node::Alternatives(_) => Part::Choice(self.rows(node, left)?),
                _ => return None,
            });
        }
        Some(parts)
    }

    fn rows(&mut self, node: &Node, left: &mut usize) -> Option<Vec<Vec<Part>>> {
        match node {
            Node::Alternatives(branches) => branches
                .iter()
                .map(|branch| self.row(branch, left))
                .collect(),
            node => Some(vec![self.row(node, left)?]),
        }
    }

    /// Whether the whole input matches; None when the tree has to say.
    fn matches(&self, input: &[u8], protect_dot: bool) -> Option<bool> {
        if self.ascii && !input.is_ascii() {
            return None;
        }
        // Enough for every place of the input under some stars and groups.
        let mut steps = 16 * input.len() + 512;
        self.walk(&self.parts, input, 0, None, protect_dot, &mut steps)
    }

    fn walk(
        &self,
        parts: &[Part],
        input: &[u8],
        mut at: usize,
        then: Option<&Rest<'_>>,
        protect_dot: bool,
        steps: &mut usize,
    ) -> Option<bool> {
        *steps = steps.checked_sub(1)?;
        for (k, part) in parts.iter().enumerate() {
            // The dot that opens a hidden name is matched by a dot alone.
            let guarded = protect_dot && at == 0;
            match part {
                Part::Byte(b) => {
                    if input.get(at) != Some(b) || guarded && *b != b'.' {
                        return Some(false);
                    }
                    at += 1;
                }
                Part::Set(set) => {
                    let accepted = |b: &u8| *b < 128 && set >> b & 1 != 0;
                    if guarded || !input.get(at).is_some_and(accepted) {
                        return Some(false);
                    }
                    at += 1;
                }
                Part::Star => {
                    if guarded {
                        return Some(false);
                    }
                    let after = &parts[k + 1..];
                    if after.is_empty() && then.is_none() {
                        return Some(true);
                    }
                    let mut from = at;
                    loop {
                        // Only where the next character stands can it go on.
                        if let Some(Part::Byte(b)) = after.first() {
                            let ahead = &input[from..];
                            let skipped = ahead.iter().position(|c| c == b);
                            // The bytes it passes are steps too: a star
                            // behind a star or a group passes them from
                            // each place anew.
                            *steps = steps.checked_sub(skipped.unwrap_or(ahead.len()))?;
                            match skipped {
                                Some(skipped) => from += skipped,
                                None => return Some(false),
                            }
                        }
                        if self.walk(after, input, from, then, protect_dot, steps)? {
                            return Some(true);
                        }
                        if from == input.len() {
                            return Some(false);
                        }
                        from += 1;
                    }
                }
                Part::Choice(rows) => {
                    let rest = Rest {
                        parts: &parts[k + 1..],
                        then,
                    };
                    for row in rows {
                        if self.walk(row, input, at, Some(&rest), protect_dot, steps)? {
                            return Some(true);
                        }
                    }
                    return Some(false);
                }
            }
        }
        match then {
            Some(rest) => self.walk(rest.parts, input, at, rest.then, protect_dot, steps),
            None => Some(at == input.len()),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Pattern {
    root: std::sync::Arc<Root>,
    /// The length of its text.
    size: usize,
    captures: usize,
    pub(super) flags: Flags,
}
// enable/disable -p walks zsh's pattern table in slot order (Src/pattern.c,
// pat_enables). Keep the single-character slots ahead of the ksh groups.
pub(super) const OPERATORS: [&str; 15] = [
    "|", "~", "(", "?", "*", "[", "<", "^", "#", "?(", "*(", "+(", "!(", r"\!(", "@(",
];

impl Runtime {
    /// The pattern operators that `disable -p` or an option turns off.
    /// SH_GLOB leaves a bare parenthesis literal.
    pub(super) fn inactive_patterns(&self) -> u16 {
        let bare_group = self.options.contains_id(opt!("shglob"));
        self.disabled.patterns | u16::from(bare_group) << 2
    }
}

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
        let mut literal_end = None;
        let top_level = depth == 0 && self.at == 0;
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
                    if top_level && !seq.is_empty() {
                        literal_end.get_or_insert(seq.len());
                    }
                    while !self.eat(')') {
                        match self.take()? {
                            // Filename qualifiers have no effect in a string pattern.
                            'q' => {
                                while !self.eat(')') {
                                    self.take()?;
                                }
                                break;
                            }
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
                if matches!(node, Node::Star) {
                    return None;
                }
                node = Node::Repeat(Box::new(node), self.eat('#'));
            } else if self.extended
                && !disabled(self.disabled, '#')
                && self.chars[self.at..].starts_with(&[Scalar('('), Scalar('#'), Scalar('c')])
            {
                if matches!(node, Node::Star) {
                    return None;
                }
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
        // zsh 5.9.3 packs only the first literal run into a pure-string
        // program. A flag group splits runs even when it changes only
        // capture bookkeeping. Wildcards, alternatives, folding and edits
        // require the full matcher and therefore retain both runs.
        if let Some(end) = literal_end
            && self.peek().is_none()
            && !flags.scan_literals()
            && seq
                .iter()
                .all(|node| matches!(node,Node::Atom(Atom::Literal(_), f) if !f.scan_literals()))
        {
            seq.truncate(end);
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
    let mut seen = FastHashSet::default();
    states.retain(|s| seen.insert(s.key()));
}

struct MatchBudget {
    steps: usize,
    /// How many states may be kept at a time.
    states: usize,
}
impl MatchBudget {
    /// A pattern that looks at each character some times for each of its signs
    /// is within the budget. One that tries the text against itself is not,
    /// unless the text is short.
    fn new(captures: usize, input: usize, pattern: usize) -> Self {
        const LEAST: usize = 1_000_000;
        const MOST: usize = 1 << 28;
        let state = size_of::<State>() + captures * size_of::<Option<Range<usize>>>();
        // The set of the places seen takes 32 bytes for each. Mostly there are
        // two such lists at the same time.
        let states = bounds::MEMORY / (2 * (state + 32));
        let steps = input.saturating_mul(16 * pattern).clamp(LEAST, MOST);
        Self { steps, states }
    }
    fn charge(&mut self, count: usize) -> Result<()> {
        self.steps = self.steps.checked_sub(count).ok_or_else(Self::too_large)?;
        Ok(())
    }
    /// Before a list of so many states is made.
    fn keep(&self, count: usize) -> Result<()> {
        if count > self.states {
            return Err(Self::too_large());
        }
        Ok(())
    }
    fn too_large() -> Fault {
        Fault::error("pattern match too large")
    }
}
// As the completion tests search a terminal's output, with its runs of blanks.
#[cfg(test)]
#[test]
fn a_star_in_a_group_visits_each_endpoint_once() {
    let blanks = " ".repeat(5000);
    let pattern = b"*(#b)((<->:|) *.c:<->: *[\r\n])*";
    let pattern = Pattern::compile(pattern, true, Flags::default()).unwrap();
    assert_eq!(pattern.capture_ranges(&blanks), None);
    let input = format!("{blanks}\n12: zle.c:7: text\n");
    let found = pattern.capture_ranges(&input).unwrap();
    // The first star takes all it can, so the number is left outside.
    assert_eq!(found, [Some(5004..5019), Some(5004..5004)]);
    let state = pattern.matched(&chars(input.as_bytes()), 0, End::Full, 0, false);
    assert!(state.is_ok_and(|state| state.is_some()));
    let state = pattern.matched(&chars(blanks.as_bytes()), 0, End::Full, 0, false);
    assert!(state.is_ok_and(|state| state.is_none()));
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
    let budget = |steps| MatchBudget {
        steps,
        states: usize::MAX,
    };
    let states = atom
        .advance(&[Scalar('a'); 64], initial.clone(), &mut budget(512))
        .unwrap();
    let keys: FastHashSet<_> = states.iter().map(State::key).collect();
    assert_eq!(states.len(), keys.len());
    assert!(keys.contains(&(64, 63, false)));
    assert!(keys.contains(&(1, 1, true)));
    let result = atom.advance(&[Scalar('a'); 64], initial, &mut budget(32));
    assert!(matches!(result, Err(e) if e.message == "pattern match too large"));
}

#[cfg(test)]
#[test]
fn a_match_keeps_a_bounded_number_of_states() {
    let input = [Scalar('a'); 64];
    for source in ["*(b|c)", "(*)b", "(a##b)#", "a##", "^b"] {
        let pattern = Pattern::compile(source.as_bytes(), true, Flags::default()).unwrap();
        let state = State {
            pos: 0,
            protect_dot: false,
            edits: 0,
            pending: false,
            groups: vec![],
        };
        for (states, fits) in [(65, true), (32, false)] {
            let mut budget = MatchBudget {
                steps: 1_000_000,
                states,
            };
            let result = pattern.root.advance(&input, state.clone(), &mut budget);
            assert_eq!(result.is_ok(), fits, "{source} {states}");
        }
    }
}

#[cfg(test)]
#[test]
fn compdump_indexes_distinct_literal_branches() {
    let p = Pattern::compile(b"_a|_ab|_abc|_b|_c|_d|_e|_f", true, Flags::default()).unwrap();
    assert!(matches!(p.root.node, Node::LiteralChoices { ref words, .. } if words.len() == 8));
    assert!(p.matches(b"_ab") && !p.matches(b"_abcd"));
}

impl Node {
    fn alternatives(branches: Vec<Node>) -> Self {
        // compdump joins hundreds of function names into a single pattern.
        // Index exact literal branches once while retaining their match order.
        if branches.len() >= 8 {
            let mut words = FastHashMap::default();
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
                work.keep(input.len() - s.pos)?;
                (s.pos..=input.len()).rev().map(|pos| s.at(pos)).collect()
            }
            Self::Sequence(_) => self.advance_all(input, [s], work)?,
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
                let mut seen = FastHashSet::default();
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
            Self::Group(..) => self.advance_all(input, [s], work)?,
            Self::Repeat(inner, required) => {
                let mut out = if *required {
                    inner.advance(input, s, work)?
                } else {
                    vec![s]
                };
                unique(&mut out);
                let mut seen: FastHashSet<_> = out.iter().map(State::key).collect();
                let mut i = 0;
                while i < out.len() {
                    for next in inner.advance(input, out[i].clone(), work)? {
                        if seen.insert(next.key()) {
                            out.push(next);
                        }
                    }
                    work.keep(out.len())?;
                    i += 1;
                }
                out.sort_by_key(|s| std::cmp::Reverse(s.pos));
                out
            }
            Self::Counted(inner, min, max) => {
                let mut frontier = vec![s];
                let mut out = vec![];
                let mut accepted = FastHashSet::default();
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
                let mut ends = FastHashSet::default();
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
                let ends: FastHashSet<_> = inner
                    .advance(input, s.clone(), work)?
                    .into_iter()
                    .map(|s| s.pos)
                    .collect();
                work.charge(input.len() - s.pos + 1)?;
                work.keep(input.len() - s.pos)?;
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
        // Sequences and groups take all states at once, so that a star in a
        // group visits an endpoint once and not once for each start.
        match self {
            Self::Sequence(seq) => {
                let mut states: Vec<_> = states.into_iter().collect();
                for item in seq {
                    if matches!(item, Self::Star) {
                        // Every star reaches a suffix of the same endpoints. Visit
                        // each endpoint once and retain the first (greedy) captures.
                        let mut limits = FastHashMap::default();
                        let mut next = vec![];
                        for s in states {
                            if s.pending || s.protect_dot && s.pos == 0 {
                                continue;
                            }
                            let limit = limits.entry(s.edits).or_insert(input.len() + 1);
                            work.charge(limit.saturating_sub(s.pos))?;
                            work.keep(next.len() + limit.saturating_sub(s.pos))?;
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
                return Ok(states);
            }
            // A transposition must stay within one contiguous literal run.
            // Groups share the edit count, but cannot inherit or return half a swap.
            Self::Group(inner, group) => {
                let mut states: Vec<_> = states.into_iter().filter(|s| !s.pending).collect();
                if let Some(group) = group {
                    for start in &mut states {
                        start.groups[*group] = Some(start.pos..start.pos);
                    }
                }
                let mut states = inner.advance_all(input, states, work)?;
                states.retain(|end| !end.pending);
                if let Some(group) = group {
                    for end in &mut states {
                        if let Some(range) = &mut end.groups[*group] {
                            range.end = end.pos;
                        }
                    }
                }
                return Ok(states);
            }
            _ => {}
        }
        let mut seen = FastHashSet::default();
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

const CACHE_GEN_LIMIT: usize = 1024;

type CacheBucket = ((bool, Flags), FastHashMap<Box<[u8]>, Pattern>);

#[derive(Default)]
struct CacheGen {
    groups: Vec<CacheBucket>,
    count: usize,
}

impl CacheGen {
    fn get(&self, group: (bool, Flags), source: &[u8]) -> Option<&Pattern> {
        self.groups
            .iter()
            .find(|(g, _)| *g == group)
            .and_then(|(_, m)| m.get(source))
    }
    fn remove_entry(
        &mut self,
        group: (bool, Flags),
        source: &[u8],
    ) -> Option<(Box<[u8]>, Pattern)> {
        let (_, map) = self.groups.iter_mut().find(|(g, _)| *g == group)?;
        let entry = map.remove_entry(source)?;
        self.count -= 1;
        Some(entry)
    }
    fn insert(&mut self, group: (bool, Flags), key: Box<[u8]>, pattern: Pattern) {
        let index = match self.groups.iter().position(|(g, _)| *g == group) {
            Some(i) => i,
            None => {
                self.groups.push((group, FastHashMap::default()));
                self.groups.len() - 1
            }
        };
        if self.groups[index].1.insert(key, pattern).is_none() {
            self.count += 1;
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    current: CacheGen,
    previous: CacheGen,
}

impl Cache {
    fn get_or_promote(&mut self, group: (bool, Flags), source: &[u8]) -> Option<Pattern> {
        if let Some(pat) = self.current.get(group, source) {
            return Some(pat.clone());
        }
        let (key, pat) = self.previous.remove_entry(group, source)?;
        if self.current.count >= CACHE_GEN_LIMIT {
            self.rotate();
        }
        self.current.insert(group, key, pat.clone());
        Some(pat)
    }
    fn insert(&mut self, group: (bool, Flags), source: &[u8], pattern: Pattern) {
        if self.current.count >= CACHE_GEN_LIMIT {
            self.rotate();
        }
        self.current.insert(group, source.into(), pattern);
    }
    fn rotate(&mut self) {
        self.previous = std::mem::take(&mut self.current);
    }
    #[cfg(test)]
    fn len(&self) -> usize {
        self.current.count + self.previous.count
    }
}

/// Only these named classes read live shell parameters (`IFS`, `WORDCHARS`).
fn has_dynamic_class(source: &[u8]) -> bool {
    let mut rest = source;
    while let Some(pos) = rest.windows(2).position(|s| s == b"[:") {
        rest = &rest[pos + 2..];
        if rest.starts_with(b"IFS:]")
            || rest.starts_with(b"IFSSPACE:]")
            || rest.starts_with(b"WORD:]")
        {
            return true;
        }
    }
    false
}

/// These bytes have their literal meaning in every shell pattern mode.
pub(super) fn plain(source: &[u8]) -> bool {
    source
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(b))
}

/// A word that is its own pattern: nothing in it is expanded or quoted, and
/// no option gives one of its characters another spelling. A tilde, and a
/// `=` where a word or an alternative begins, name a directory or a command
/// in zsh, which change while the word stays: such a word is read each time.
fn fixed_word(raw: &str) -> bool {
    let raw = raw.as_bytes();
    !raw.is_empty()
        && raw.iter().enumerate().all(|(at, b)| match b {
            b'=' => at > 0 && !b"(|".contains(&raw[at - 1]),
            b => b.is_ascii_alphanumeric() || b"_./-*?[]()|^#<>:@+!,%".contains(b),
        })
}

/// How many words keep their patterns from one pass to the next. Two of them
/// share a place, so that two words of one loop do not drive each other out.
pub(crate) const WORD_SLOTS: usize = 256;
/// The longest word that is kept.
pub(crate) const WORD_BYTES: usize = 128;

/// The first of the two places of a word.
fn word_place(hash: u64) -> usize {
    hash as usize % (WORD_SLOTS / 2) * 2
}

/// What the pattern of a text depends on beside the text.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Reading {
    extended: bool,
    flags: Flags,
    inactive: u16,
}

enum Word {
    Empty,
    /// Matched once. Most words never come again.
    Seen(u64),
    Kept {
        hash: u64,
        text: Box<str>,
        reading: Reading,
        pattern: Pattern,
    },
}

struct WordSlot {
    /// When it was last of use. Of two, the older gives way to a new word.
    used: std::cell::Cell<u64>,
    word: Word,
}

/// The words of `case` arms and of `[[ x = word ]]` that came twice.
struct Words {
    slots: Vec<WordSlot>,
    /// Counts the times that a word was kept or of use.
    now: std::cell::Cell<u64>,
}

thread_local! {
    static WORDS: std::cell::RefCell<Words> = const {
        std::cell::RefCell::new(Words {
            slots: Vec::new(),
            now: std::cell::Cell::new(0),
        })
    };
}

#[cfg(test)]
thread_local! {
    /// Patterns that were read from their text.
    pub(crate) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Words that were made into the text of a pattern.
    pub(crate) static WORDS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Words that a kept pattern answered for.
    pub(crate) static WORDS_KEPT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many words are kept, the bytes of their texts, and the longest.
#[cfg(test)]
pub(crate) fn kept_words() -> (usize, usize, usize) {
    WORDS.with_borrow(|words| {
        let texts = words.slots.iter().filter_map(|slot| match &slot.word {
            Word::Kept { text, .. } => Some(text.len()),
            _ => None,
        });
        (
            texts.clone().count(),
            texts.clone().sum(),
            texts.max().unwrap_or(0),
        )
    })
}

/// Nothing is kept any more: a test starts from here.
#[cfg(test)]
pub(crate) fn forget_words() {
    WORDS.with_borrow_mut(|words| words.slots.clear());
}

fn word_hash(raw: &str) -> u64 {
    let mut hasher = FastHasher::default();
    hasher.write(raw.as_bytes());
    hasher.write_usize(raw.len());
    let hash = hasher.finish();
    hash ^ hash >> 32
}

impl Shell<'_> {
    fn reading(&self) -> Reading {
        Reading {
            extended: self.options.contains_id(opt!("extendedglob")),
            flags: Flags {
                ksh: self.options.contains_id(opt!("kshglob")),
                posix_identifiers: self.options.contains_id(opt!("posixidentifiers")),
                ..Default::default()
            },
            inactive: self.inactive_patterns(),
        }
    }

    /// Whether the input matches the word of a `case` arm or of
    /// `[[ x = word ]]`, if an earlier pass has kept the pattern of the word
    /// and a walk along the bytes can tell. The options that give a pattern
    /// its meaning belong to what is kept; the input does not.
    pub(super) fn kept_match(&self, raw: &str, input: &[u8]) -> Option<bool> {
        if raw.len() > WORD_BYTES {
            return None;
        }
        let hash = word_hash(raw);
        let answer = WORDS.with_borrow(|words| {
            let place = word_place(hash);
            let two = words.slots.get(place..place + 2)?;
            let (slot, answer) = two.iter().find_map(|slot| match &slot.word {
                Word::Kept {
                    hash: known,
                    text,
                    reading,
                    pattern,
                } if *known == hash && **text == *raw && *reading == self.reading() => {
                    Some((slot, pattern.matches_line(input, false)?))
                }
                _ => None,
            })?;
            words.now.set(words.now.get() + 1);
            slot.used.set(words.now.get());
            Some(answer)
        });
        #[cfg(test)]
        if answer.is_some() {
            WORDS_KEPT.set(WORDS_KEPT.get() + 1);
        }
        answer
    }

    /// Keep the pattern that was read from a word, for the next pass. Only a
    /// word that is its own pattern is kept, and only a pattern that needs
    /// nothing of the shell to match.
    pub(super) fn keep_word(&self, raw: &str, source: &[u8], pattern: &Pattern) {
        #[cfg(test)]
        WORDS_READ.set(WORDS_READ.get() + 1);
        if raw.len() > WORD_BYTES
            || raw.as_bytes() != source
            || !fixed_word(raw)
            || has_dynamic_class(source)
            || pattern.flags.whole_match
            || matches!(pattern.quick(), Quick::Tree)
        {
            return;
        }
        let hash = word_hash(raw);
        WORDS.with_borrow_mut(|words| {
            if words.slots.is_empty() {
                words.slots.resize_with(WORD_SLOTS, || WordSlot {
                    used: std::cell::Cell::new(0),
                    word: Word::Empty,
                });
            }
            let now = words.now.get() + 1;
            words.now.set(now);
            let place = word_place(hash);
            let two = &mut words.slots[place..place + 2];
            let known = two.iter().position(|slot| match &slot.word {
                Word::Empty => false,
                Word::Seen(known) => *known == hash,
                Word::Kept {
                    hash: known, text, ..
                } => *known == hash && **text == *raw,
            });
            let reading = self.reading();
            if let Some(at) = known
                && matches!(&two[at].word, Word::Kept { reading: kept, .. } if *kept == reading)
            {
                // Kept already: the walk could not tell for this input.
                two[at].used.set(now);
                return;
            }
            let word = match known {
                // It has come before, under these options or under others.
                Some(_) => Word::Kept {
                    hash,
                    text: raw.into(),
                    reading,
                    pattern: pattern.clone(),
                },
                None => Word::Seen(hash),
            };
            // A new word takes the place that has been of no use for longer,
            // a free one first. Three words of one loop that share a place
            // drive each other out and are read on each pass, as all were.
            let older = usize::from(two[1].used.get() < two[0].used.get());
            two[known.unwrap_or(older)] = WordSlot {
                used: std::cell::Cell::new(now),
                word,
            };
        });
    }

    /// Whether the input matches the pattern `source` that was read from the
    /// word `raw`.
    pub(super) fn match_word(
        &mut self,
        raw: &str,
        source: &[u8],
        input: &[u8],
        fds: &Descriptors,
    ) -> Result<bool> {
        if plain(source) {
            return Ok(source == input);
        }
        let pattern = self.compile_pattern(source)?;
        self.keep_word(raw, source, &pattern);
        self.match_pattern(&pattern, input, fds)
    }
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
        // Dynamic character classes embed the current IFS or WORDCHARS. Other
        // named classes are static and can reuse their compiled patterns.
        let Some(shell) = shell.filter(|sh| {
            sh.inactive_patterns() == 0 && source.len() <= 1024 && !has_dynamic_class(source)
        }) else {
            return Self::parse(source, extended, flags, shell);
        };
        let mut cache = shell.pattern_cache.lock().unwrap();
        let group = (extended, flags);
        if let Some(pat) = cache.get_or_promote(group, source) {
            return Ok(pat);
        }
        let pat = Self::parse(source, extended, flags, Some(shell))?;
        cache.insert(group, source, pat.clone());
        Ok(pat)
    }
    fn parse(source: &[u8], extended: bool, flags: Flags, shell: Option<&Runtime>) -> Result<Self> {
        key_span!(PatternCompile);
        #[cfg(test)]
        PARSES.set(PARSES.get() + 1);
        let mut parser = Parser {
            disabled: shell.map_or(0, Runtime::inactive_patterns),
            shell,
            chars: chars(source),
            at: 0,
            extended,
            captures: 0,
            end_flags: flags,
        };
        let size = parser.chars.len();
        let root = parser
            .expression(flags, 0)
            .filter(|_| parser.peek().is_none())
            .ok_or_else(|| {
                Fault::error(format!("bad pattern: {}", String::from_utf8_lossy(source)))
            })?;
        Ok(Self {
            root: std::sync::Arc::new(Root {
                node: root,
                quick: std::sync::OnceLock::new(),
            }),
            size,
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
        let length = input.len() - start;
        let mut budget = MatchBudget::new(self.captures, length, self.size);
        Ok(self
            .root
            .advance(input, initial, &mut budget)?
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
        if let Some(matches) = self.matches_line(input, protect_dot) {
            return Ok(matches.then_some(edits));
        }
        Ok(self
            .matched(&chars(input), 0, End::Full, edits, protect_dot)?
            .map(|s| s.edits))
    }
    /// Whether the whole input matches, if a walk along the bytes can tell.
    fn matches_line(&self, input: &[u8], protect_dot: bool) -> Option<bool> {
        // A captured group is no part of a line, but (#m) leaves no trace in it.
        if self.flags.whole_match {
            return None;
        }
        match self.quick() {
            Quick::Line(line) => {
                if line.ascii && !input.is_ascii() {
                    return None;
                }
                Some((!protect_dot || line.dotted) && line.matches(input))
            }
            Quick::Walk(walk) => walk.matches(input, protect_dot),
            Quick::Tree => None,
        }
    }
    fn quick(&self) -> &Quick {
        self.root.quick.get_or_init(|| Quick::new(&self.root.node))
    }
    pub fn matches(&self, input: &[u8]) -> bool {
        matches!(self.filename_match(input, 0, false), Ok(Some(_)))
    }
    pub(crate) fn capture_ranges(&self, input: &str) -> Option<Vec<Option<Range<usize>>>> {
        self.matched(&chars(input.as_bytes()), 0, End::Full, 0, false)
            .ok()
            .flatten()
            .map(|state| state.groups)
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
            self.options.contains_id(opt!("extendedglob")),
            Flags {
                ksh: self.options.contains_id(opt!("kshglob")),
                posix_identifiers: self.options.contains_id(opt!("posixidentifiers")),
                ..Default::default()
            },
            Some(self),
        )
    }
    pub(super) fn match_pattern_source(
        &mut self,
        source: &[u8],
        subject: &[u8],
        fds: &Descriptors,
    ) -> Result<bool> {
        if plain(source) {
            return Ok(source == subject);
        }
        let pattern = self.compile_pattern(source)?;
        self.match_pattern(&pattern, subject, fds)
    }
    pub fn match_pattern(
        &mut self,
        pat: &Pattern,
        input: &[u8],
        fds: &Descriptors,
    ) -> Result<bool> {
        if let Some(matches) = pat.matches_line(input, false) {
            return Ok(matches);
        }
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
            let base = usize::from(!self.options.contains_id(opt!("ksharrays")));
            for (name, value) in [
                ("MATCH", input.slice(start..state.pos).to_vec()),
                ("MBEGIN", (start + base).to_string().into_bytes()),
                (
                    "MEND",
                    ((state.pos + base) as isize - 1).to_string().into_bytes(),
                ),
            ] {
                self.assign(name, Data::Scalar(value), false, fds)
                    .map_err(Fault::in_capture)?;
            }
        }
        if !state.groups.is_empty() {
            let mut matches = vec![];
            let mut begins = vec![];
            let mut ends = vec![];
            let base = usize::from(!self.options.contains_id(opt!("ksharrays")));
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
                self.assign(name, Data::Array(values), false, fds)
                    .map_err(Fault::in_capture)?;
            }
        }
        Ok(Some(state.pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(source: &str) -> Pattern {
        Pattern::compile(source.as_bytes(), true, Flags::default()).unwrap()
    }

    /// Every text of up to so many of the signs.
    fn texts(signs: &[&str], most: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut last = all.clone();
        for _ in 0..most {
            last = last
                .iter()
                .flat_map(|text| signs.iter().map(move |sign| format!("{text}{sign}")))
                .collect();
            all.extend_from_slice(&last);
        }
        all
    }

    /// Every pattern with groups of up to five and six signs, on every input
    /// of up to four.
    #[test]
    fn a_walk_agrees_with_the_tree() {
        let inputs = texts(&["a", "b", ".", "é"], 4);
        let mut walks = 0;
        for source in texts(&["a", "*", ".", "(", "|", ")"], 6)
            .into_iter()
            .chain(texts(&["b", "?", "[^a]", "(#i)", "(", "|", ")"], 5))
        {
            if !source.contains(['(', '|']) {
                continue;
            }
            for flags in [
                Flags::default(),
                Flags {
                    case: Case::Filesystem,
                    ..Default::default()
                },
            ] {
                let Ok(pattern) = Pattern::compile(source.as_bytes(), true, flags) else {
                    continue;
                };
                if !matches!(pattern.quick(), Quick::Walk(_)) {
                    continue;
                }
                for input in &inputs {
                    for dot in [false, true] {
                        if dot && !input.starts_with('.') {
                            continue;
                        }
                        let Some(walk) = pattern.matches_line(input.as_bytes(), dot) else {
                            continue;
                        };
                        walks += 1;
                        let tree = pattern
                            .matched(&chars(input.as_bytes()), 0, End::Full, 0, dot)
                            .unwrap();
                        assert_eq!(walk, tree.is_some(), "{source:?} {input:?} {flags:?} {dot}");
                    }
                }
            }
        }
        assert!(walks > 100_000, "{walks}");
    }

    #[test]
    fn a_walk_takes_only_what_it_can_say() {
        let walk = |source: &str| matches!(pattern(source).quick(), Quick::Walk(_));
        for source in [
            "a|b",
            "(a)*",
            "*.(c|gz)",
            "(-*|+*)",
            "(*.c|*.h)",
            "((a|b)|c)d",
            "[ab](|c)",
        ] {
            assert!(walk(source), "{source}");
        }
        for source in [
            "(#b)(a|b)",
            "(a|b)#",
            "(a|b)~b",
            "^(a|b)",
            "(<1-3>|a)",
            "(é|a)",
            "(#a1)(a|b)",
            "a*b",
        ] {
            assert!(!walk(source), "{source}");
        }
        // Eight literal words are looked up, not walked.
        assert!(!walk("a|b|c|d|e|f|g|h"));
        // A class counts characters, a star and a letter do not.
        let line = |source: &str, input: &[u8]| pattern(source).matches_line(input, false);
        assert_eq!(line("*.(c|gz)", "é.gz".as_bytes()), Some(true));
        assert_eq!(line("?.(c|gz)", "é.gz".as_bytes()), None);
        assert_eq!(line("?.(c|gz)", b"\xff.gz"), None);
        assert!(pattern("?.(c|gz)").matches("é.gz".as_bytes()));
    }

    /// A pattern with many ways through it is left to the tree, which counts
    /// each place once.
    #[test]
    fn a_walk_gives_up_after_its_steps() {
        let ways = pattern("(*a|*a)(*a|*a)(*a|*a)(*a|*a)(*a|*a)(*a|*a)b");
        assert!(matches!(ways.quick(), Quick::Walk(_)));
        let long = [b'a'; 400];
        assert_eq!(ways.matches_line(&long, false), None);
        assert!(!ways.matches(&long));
        assert_eq!(ways.matches_line(b"aaaaaab", false), Some(true));
        // One way is within the steps however long the input is.
        let long = [b"/".repeat(4000), b".gz".to_vec()].concat();
        assert_eq!(pattern("*.(c|gz)").matches_line(&long, false), Some(true));
        assert_eq!(pattern("(-*|+*)").matches_line(&long, false), Some(false));
        // A star behind a group looks for its letter from every place anew,
        // and the bytes it passes count as steps.
        let again = pattern("*(a|b)*z");
        assert!(matches!(again.quick(), Quick::Walk(_)));
        let long = [b'a'; 4000];
        assert_eq!(again.matches_line(&long, false), None);
        assert!(!again.matches(&long));
        let found = [&long[..], b"z"].concat();
        assert_eq!(again.matches_line(&found, false), Some(true));
        // A pattern of more parts than a walk holds is the tree's.
        let wide = format!("({})", "a".repeat(Walk::PARTS));
        assert!(matches!(pattern(&wide).quick(), Quick::Tree));
    }

    /// Every pattern and input of up to four and five signs.
    #[test]
    fn a_line_agrees_with_the_tree() {
        let inputs = texts(&["a", "B", ".", "é"], 4);
        let mut lines = 0;
        for source in texts(&["a", "b", "*", "?", "[^a]", ".", "é", "(#i)"], 3)
            .into_iter()
            .chain(texts(&["a", "*", ".", "[a-c]"], 5))
        {
            for flags in [
                Flags::default(),
                Flags::search(false),
                Flags {
                    case: Case::Filesystem,
                    ..Default::default()
                },
            ] {
                let pattern = Pattern::compile(source.as_bytes(), true, flags).unwrap();
                for input in &inputs {
                    for dot in [false, true] {
                        if dot && !input.starts_with('.') {
                            continue;
                        }
                        let Some(line) = pattern.matches_line(input.as_bytes(), dot) else {
                            continue;
                        };
                        lines += 1;
                        let tree = pattern
                            .matched(&chars(input.as_bytes()), 0, End::Full, 0, dot)
                            .unwrap();
                        assert_eq!(line, tree.is_some(), "{source:?} {input:?} {flags:?} {dot}");
                    }
                }
            }
        }
        assert!(lines > 100_000, "{lines}");
    }

    #[test]
    fn a_line_takes_only_what_it_can_say() {
        let line = |source: &str, input: &[u8]| pattern(source).matches_line(input, false);
        for source in ["(#b)(a)", "(#m)a*", "(#a1)abc", "a#", "<1-3>", "é*"] {
            assert_eq!(line(source, b"a"), None, "{source}");
        }
        // A group is no part of a line, but a walk goes through it.
        for source in ["a|b", "(a)*"] {
            assert!(
                matches!(pattern(source).quick(), Quick::Walk(_)),
                "{source}"
            );
            assert_eq!(line(source, b"a"), Some(true), "{source}");
        }
        // A byte that is no character counts as one, two bytes of one do not.
        assert_eq!(line("a*", "aé".as_bytes()), Some(true));
        assert_eq!(line("a?", "aé".as_bytes()), None);
        assert_eq!(line("a?", b"a\xff"), None);
        // One way back is enough, however many stars there are.
        let long = [b'a'; 4000];
        assert_eq!(line("*a*a*a*a*a*a*b", &long), Some(false));
        assert_eq!(line("*a*a*a*a*a*a*", &long), Some(true));
    }

    #[test]
    fn case_flags_restore_the_enclosing_mode() {
        let pat = pattern("((#i)a((#l)bC)((#I)d)e)f");
        assert!(pat.matches(b"ABCdEf"));
        for word in [b"ABcdEf", b"ABCDEf", b"ABCdEF"] {
            assert!(!pat.matches(word));
        }
    }

    #[test]
    fn approximate_counts_share_a_budget_across_groups() {
        let pat = pattern("(#a2)(ab|cd)ef");
        assert!(pat.matches(b"bafe"));
        assert!(pat.matches(b"aebf"));
        assert!(!pat.matches(b"aebX"));
        assert!(!pattern("(#a1)(ab|cd)ef").matches(b"aebf"));
    }

    #[test]
    fn approximate_swap_cannot_enter_a_group() {
        assert!(!pattern("(#a1)ab(ef|gh)").matches(b"aebf"));
        assert!(pattern("(#a2)ab(ef|gh)").matches(b"aebf"));
    }

    #[test]
    fn anchors_bound_a_path_component() {
        let pat = pattern("*((#s)|/)test((#e)|/)*");
        for word in ["test", "test/a", "a/test", "a/test/b"] {
            assert!(pat.matches(word.as_bytes()));
        }
        for word in ["atest", "testb", "a/atest/b"] {
            assert!(!pat.matches(word.as_bytes()));
        }
    }

    #[test]
    fn ksh_groups_match_once_then_zero_or_more() {
        let pat = Pattern::compile(
            b"@(a|b)*(cd|e)",
            false,
            Flags {
                ksh: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(pat.matches(b"a"));
        assert!(pat.matches(b"bcdecd"));
        assert!(!pat.matches(b"cd"));
        assert!(!pat.matches(b"ab"));
    }

    #[test]
    fn backreferences_record_character_offsets_and_last_iteration() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session =
            crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        let pat = pattern("(#bm)?([ab])#(x)#");
        assert!(sh.match_pattern(&pat, "éab".as_bytes(), &fds).unwrap());
        assert!(!sh.match_pattern(&pat, b"", &fds).unwrap());
        for (name, first, second) in [
            ("match", "b", ""),
            ("mbegin", "3", "-1"),
            ("mend", "3", "-1"),
        ] {
            let Data::Array(values) = sh.get(name).unwrap() else {
                panic!("{name}")
            };
            assert_eq!(values.as_slice(), [first.as_bytes(), second.as_bytes()]);
        }
        for (name, value) in [("MATCH", "éab"), ("MBEGIN", "1"), ("MEND", "3")] {
            assert_eq!(sh.get(name).unwrap().scalar(), value.as_bytes());
        }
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
    sh.options.insert_id(opt!("extendedglob"));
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
    sh.options.insert_id(opt!("extendedglob"));
    sh.options.insert_id(opt!("kshglob"));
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

#[cfg(test)]
#[test]
fn pattern_cache_caches_static_classes_separates_options_and_bypasses_dynamic_classes() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;

    // Static POSIX classes hit the cache and return the same compiled Arc.
    for pat in [
        b"[[:alpha:]]*".as_slice(),
        b"[[:alnum:]_-]#",
        b"[[:space:]]##",
        b"[[:IDENT:]]",
    ] {
        let first = sh.compile_pattern(pat).unwrap();
        let second = sh.compile_pattern(pat).unwrap();
        assert!(
            std::sync::Arc::ptr_eq(&first.root, &second.root),
            "expected cache hit for {}",
            String::from_utf8_lossy(pat)
        );
    }

    // Option changes produce distinct cache entries and behaviour.
    let ident_unicode = sh.compile_pattern(b"[[:IDENT:]]").unwrap();
    assert!(ident_unicode.matches("é".as_bytes()));
    sh.options.insert_id(opt!("posixidentifiers"));
    let ident_posix = sh.compile_pattern(b"[[:IDENT:]]").unwrap();
    assert!(!std::sync::Arc::ptr_eq(
        &ident_unicode.root,
        &ident_posix.root
    ));
    assert!(!ident_posix.matches("é".as_bytes()));
    sh.options.remove_id(opt!("posixidentifiers"));
    assert!(std::sync::Arc::ptr_eq(
        &ident_unicode.root,
        &sh.compile_pattern(b"[[:IDENT:]]").unwrap().root
    ));

    let ksh_off = sh.compile_pattern(b"@(foo|bar)").unwrap();
    assert!(!ksh_off.matches(b"foo"));
    sh.options.insert_id(opt!("kshglob"));
    let ksh_on = sh.compile_pattern(b"@(foo|bar)").unwrap();
    assert!(!std::sync::Arc::ptr_eq(&ksh_off.root, &ksh_on.root));
    assert!(ksh_on.matches(b"foo"));

    // Case-folding flags also separate cache entries.
    let exact = Pattern::compile_in(b"abc*", false, Flags::search(true), Some(sh)).unwrap();
    let folded = Pattern::compile_in(b"abc*", false, Flags::search(false), Some(sh)).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&exact.root, &folded.root));
    assert!(!exact.matches(b"ABCx"));
    assert!(folded.matches(b"ABCx"));

    // Dynamic classes bypass the cache and follow live IFS / WORDCHARS.
    sh.evaluate(b"WORDCHARS='-'", "test", &fds).unwrap();
    let word1 = sh.compile_pattern(b"[[:WORD:]]").unwrap();
    let word2 = sh.compile_pattern(b"[[:WORD:]]").unwrap();
    assert!(!std::sync::Arc::ptr_eq(&word1.root, &word2.root));
    assert!(word1.matches(b"-"));
    sh.evaluate(b"WORDCHARS=''", "test", &fds).unwrap();
    assert!(!sh.compile_pattern(b"[[:WORD:]]").unwrap().matches(b"-"));

    sh.evaluate(b"IFS=$' \\t'", "test", &fds).unwrap();
    assert!(
        sh.compile_pattern(b"[[:IFSSPACE:]]")
            .unwrap()
            .matches(b"\t")
    );
    sh.evaluate(b"IFS=' '", "test", &fds).unwrap();
    assert!(
        !sh.compile_pattern(b"[[:IFSSPACE:]]")
            .unwrap()
            .matches(b"\t")
    );
}

#[cfg(test)]
#[test]
fn pattern_cache_promotes_hot_entries_across_generations_and_stays_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let session = crate::Interactive::with_io(dir.path().into(), fds, false).unwrap();
    let sh = &session.shell;

    let hot = sh.compile_pattern(b"hot_[[:alpha:]]*").unwrap();
    let cold = sh.compile_pattern(b"cold_[[:digit:]]*").unwrap();

    // Fill the first generation and trigger a rotation to `previous`.
    for i in 0..CACHE_GEN_LIMIT {
        let pat = format!("gen1_{i}_*");
        sh.compile_pattern(pat.as_bytes()).unwrap();
    }
    // Touching `hot` promotes it from `previous` into `current`.
    let promoted = sh.compile_pattern(b"hot_[[:alpha:]]*").unwrap();
    assert!(std::sync::Arc::ptr_eq(&hot.root, &promoted.root));

    // Fill `current` enough to rotate again, evicting the untouched `cold` entry.
    for i in 0..CACHE_GEN_LIMIT {
        let pat = format!("gen2_{i}_*");
        sh.compile_pattern(pat.as_bytes()).unwrap();
    }
    assert!(sh.pattern_cache.lock().unwrap().len() <= CACHE_GEN_LIMIT * 2);

    let hot_again = sh.compile_pattern(b"hot_[[:alpha:]]*").unwrap();
    assert!(std::sync::Arc::ptr_eq(&hot.root, &hot_again.root));

    let cold_recompiled = sh.compile_pattern(b"cold_[[:digit:]]*").unwrap();
    assert!(!std::sync::Arc::ptr_eq(&cold.root, &cold_recompiled.root));
}
