//! Arithmetic that is parsed once.
//!
//! A tree says what the parser in the parent module would do with the same
//! text, step by step and in the same order. Only a text that cannot fail to
//! parse gets one, so the parser still words every syntax error, and it still
//! handles what needs more than numbers, parameters and functions (output
//! formats, character codes, `$?`). A tree depends on the text, on
//! C_PRECEDENCES and on whether the text still has its `$`, and the store
//! compares all three. Everything else is looked up again on each evaluation:
//! options, parameters, their types and scopes.
use super::*;
use crate::params::{Numeric, Parameter};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
    Equal,
    NotEqual,
    And,
    Or,
    Xor,
    /// Any other operator, by its spelling.
    Other(&'static str),
}

impl Op {
    fn new(op: &'static str) -> Self {
        match op {
            "+" => Self::Add,
            "-" => Self::Sub,
            "*" => Self::Mul,
            "/" => Self::Div,
            "%" => Self::Rem,
            "<" => Self::Less,
            ">" => Self::Greater,
            "<=" => Self::LessEqual,
            ">=" => Self::GreaterEqual,
            "==" => Self::Equal,
            "!=" => Self::NotEqual,
            "&" => Self::And,
            "|" => Self::Or,
            "^" => Self::Xor,
            op => Self::Other(op),
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::Less => "<",
            Self::Greater => ">",
            Self::LessEqual => "<=",
            Self::GreaterEqual => ">=",
            Self::Equal => "==",
            Self::NotEqual => "!=",
            Self::And => "&",
            Self::Or => "|",
            Self::Xor => "^",
            Self::Other(op) => op,
        }
    }

    /// What two integers make. The parser's own arithmetic does the rest.
    #[inline]
    fn integers(self, a: i64, b: i64) -> Option<i64> {
        Some(match self {
            Self::Add => a.wrapping_add(b),
            Self::Sub => a.wrapping_sub(b),
            Self::Mul => a.wrapping_mul(b),
            Self::Div if b != 0 => a.wrapping_div(b),
            Self::Rem if b != 0 => a.wrapping_rem(b),
            Self::Less => i64::from(a < b),
            Self::Greater => i64::from(a > b),
            Self::LessEqual => i64::from(a <= b),
            Self::GreaterEqual => i64::from(a >= b),
            Self::Equal => i64::from(a == b),
            Self::NotEqual => i64::from(a != b),
            Self::And => a & b,
            Self::Or => a | b,
            Self::Xor => a ^ b,
            _ => return None,
        })
    }

    /// The same when one of them is floating point.
    #[inline]
    fn floats(self, a: f64, b: f64) -> Option<Number> {
        let truth = |t: bool| Int(i64::from(t));
        Some(match self {
            Self::Add => Float(a + b),
            Self::Sub => Float(a - b),
            Self::Mul => Float(a * b),
            Self::Div => Float(a / b),
            Self::Rem => Float(a % b),
            Self::Less => truth(a < b),
            Self::Greater => truth(a > b),
            Self::LessEqual => truth(a <= b),
            Self::GreaterEqual => truth(a >= b),
            Self::Equal => truth(a == b),
            Self::NotEqual => truth(a != b),
            _ => return None,
        })
    }
}

/// A piece of the text. Behind it stands the number of a `$` form, if one
/// follows.
type Piece = (Box<str>, Option<usize>);

/// A parameter, with or without a subscript.
struct Place {
    name: Box<str>,
    /// `params::name_hash` of the name.
    hash: u32,
    /// The name has no meaning of its own to the shell.
    plain: bool,
    index: Option<Box<Index>>,
}

struct Index {
    /// The parameter with its subscript as written, for associations.
    text: Vec<Piece>,
    value: Node,
}

/// A math function with its arguments.
struct Call {
    name: Box<str>,
    /// All of it as written, for messages and functions that take a text.
    text: Vec<Piece>,
    arguments: Vec<Node>,
}

/// What a place is once its subscript is known.
#[derive(Clone, Copy)]
enum Reached {
    Whole,
    Element(i64),
    /// The parameter has no value, so its subscript is not looked at.
    Nothing,
    /// The subscript is a key.
    Key,
}

enum Node {
    Number(Number, Option<u32>),
    /// What `$name` stood for when the evaluation began.
    Substituted(usize),
    Value(Place),
    Call(Box<Call>),
    /// `+x`, which reads `x` at once.
    Plus(Box<Node>),
    Negate(Box<Node>),
    Not(Box<Node>),
    Complement(Box<Node>),
    /// `++x` and `--x`.
    Before(Op, Place),
    /// `x++` and `x--`.
    After(Op, Place),
    Binary(Op, Box<Node>, Box<Node>),
    /// `&&` when true, else `||`.
    Logic(bool, Box<Node>, Box<Node>),
    Choose(Box<Node>, Box<Node>, Box<Node>),
    Sequence(Box<Node>, Box<Node>),
    Set(Place, Box<Node>),
    Update(Op, Place, Box<Node>),
    /// `&&=` when true, else `||=`.
    UpdateLogic(bool, Place, Box<Node>),
}

/// The `$` forms whose text is a plain number more often than not.
#[derive(PartialEq)]
enum Dollar {
    Name(Box<str>),
    Positional(usize),
    Count,
    /// `${#name}`, or `$#name` when false.
    Length(Box<str>, bool),
}

const DOLLARS: usize = 6;

pub(super) struct Tree {
    text: Box<str>,
    c: bool,
    word: bool,
    dollars: Vec<Dollar>,
    root: Node,
}

/// The parser of the parent module without a shell. It gives up on anything
/// that is an error there or that a tree cannot say.
struct Compiler<'a> {
    text: &'a str,
    rest: &'a str,
    c: bool,
    word: bool,
    dollars: Vec<Dollar>,
    /// Where the `$` forms stand in the text.
    places: Vec<(std::ops::Range<usize>, usize)>,
    /// A constant names its base.
    based: bool,
}

enum Term {
    Place(Place),
    Node(Node),
}

impl Term {
    fn node(self) -> Node {
        match self {
            Self::Place(place) => Node::Value(place),
            Self::Node(node) => node,
        }
    }
    fn place(self) -> Option<Place> {
        match self {
            Self::Place(place) => Some(place),
            Self::Node(_) => None,
        }
    }
}

fn step(op: &str) -> Op {
    if op == "++" { Op::Add } else { Op::Sub }
}

fn name_end(text: &str) -> usize {
    text.find(|c: char| !(c == '_' || c.is_ascii_alphanumeric()))
        .unwrap_or(text.len())
}

impl Compiler<'_> {
    fn at(&self) -> usize {
        self.text.len() - self.rest.len()
    }

    fn whole(&mut self) -> Option<Node> {
        let node = self.term(1, 0)?.node();
        self.rest = skip(self.rest);
        self.rest.is_empty().then_some(node)
    }

    fn term(&mut self, min: u8, depth: usize) -> Option<Term> {
        if depth > 50 {
            return None;
        }
        self.rest = skip(self.rest);
        let mut left = if let Some(tail) = self.rest.strip_prefix('(') {
            self.rest = tail;
            let inner = self.term(1, depth + 1)?;
            self.rest = skip(self.rest).strip_prefix(')')?;
            inner
        } else if self.rest.starts_with('$') {
            Term::Node(self.dollar()?)
        } else if let Some(op @ ("++" | "--" | "!" | "~" | "+" | "-")) = operator(self.rest) {
            self.rest = &self.rest[op.len()..];
            let operand = self.term(16, depth + 1)?;
            Term::Node(match op {
                "+" => Node::Plus(Box::new(operand.node())),
                "-" => Node::Negate(Box::new(operand.node())),
                "!" => Node::Not(Box::new(operand.node())),
                "~" => Node::Complement(Box::new(operand.node())),
                _ => Node::Before(step(op), operand.place()?),
            })
        } else {
            self.operand(depth)?
        };
        loop {
            self.rest = skip(self.rest);
            let Some(op) = operator(self.rest) else {
                break;
            };
            let p = precedence(op, self.c);
            if p < min {
                break;
            }
            self.rest = &self.rest[op.len()..];
            if matches!(op, "++" | "--") {
                self.rest = skip(self.rest);
                if self
                    .rest
                    .starts_with(|c: char| c == '_' || c == '(' || c.is_alphanumeric())
                {
                    return None;
                }
                left = Term::Node(Node::After(step(op), left.place()?));
                continue;
            }
            if op == "?" {
                let yes = self.term(p, depth + 1)?.node();
                self.rest = skip(self.rest).strip_prefix(':')?;
                let no = self.term(p, depth + 1)?.node();
                left = Term::Node(Node::Choose(
                    Box::new(left.node()),
                    Box::new(yes),
                    Box::new(no),
                ));
                continue;
            }
            // `&&=` and `||=` are done from the left, unlike other assignments.
            let from_right = matches!(op, "**" | ",") || p == 2 && !matches!(op, "&&=" | "||=");
            let right = self.term(if from_right { p } else { p + 1 }, depth + 1)?;
            let right = Box::new(right.node());
            left = Term::Node(match op {
                "=" => Node::Set(left.place()?, right),
                "&&=" | "||=" => Node::UpdateLogic(op == "&&=", left.place()?, right),
                _ if p == 2 => Node::Update(Op::new(&op[..op.len() - 1]), left.place()?, right),
                "&&" | "||" => Node::Logic(op == "&&", Box::new(left.node()), right),
                "," => Node::Sequence(Box::new(left.node()), right),
                _ => Node::Binary(Op::new(op), Box::new(left.node()), right),
            });
        }
        Some(left)
    }

    fn operand(&mut self, depth: usize) -> Option<Term> {
        let text = self.rest;
        if text.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
            let mut end = name_end(text);
            let name = &text[..end];
            // These are numbers, except when sh is emulated.
            if name.eq_ignore_ascii_case("inf") || name.eq_ignore_ascii_case("nan") {
                return None;
            }
            if text[end..].starts_with('(') {
                return self.call(name, depth);
            }
            let mut index = None;
            if text[end..].starts_with('[') {
                let start = end + 1;
                end +=
                    crate::expansion::subscript_end(&text[end..], zeta_parse::SourceEncoding::Utf8)
                        .ok()?;
                let inside = &text[start..end - 1];
                // The parser looks at the subscript with its bracket.
                let bracketed = &text[start..end];
                if skip(inside).is_empty()
                    || subscript::has_flags(bracketed)
                    || subscript::has_flag_numbers(bracketed)
                    || params::subscript_range(bracketed).is_some()
                    || params::index_expression(bracketed).1.is_some()
                {
                    return None;
                }
                // The index is an expression of its own, up to its bracket.
                let first = self.places.len();
                let begin = self.at();
                self.rest = &text[start..];
                let value = self.term(1, depth + 1)?.node();
                self.rest = skip(self.rest);
                if self.at() != begin + end - 1 {
                    return None;
                }
                index = Some(Box::new(Index {
                    text: self.pieces(first, begin, begin + end),
                    value,
                }));
            }
            self.rest = &text[end..];
            return Some(Term::Place(Place {
                hash: params::name_hash(name),
                name: name.into(),
                plain: own::plain_name(name),
                index,
            }));
        }
        let digits = text.strip_prefix('.').unwrap_or(text);
        if !digits.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let found = literal(text, false).ok()?;
        // What a leading zero means depends on OCTAL_ZEROES. A number that is
        // too long is reported each time.
        let octal = text.starts_with('0')
            && found.used > 1
            && found.base.is_none()
            && matches!(found.number, Int(_));
        if octal || found.warning.is_some() {
            return None;
        }
        self.rest = &text[found.used..];
        // The next token would begin in the middle of a word.
        if self
            .rest
            .starts_with(|c: char| c == '_' || c == '.' || c == '#' || c.is_ascii_alphanumeric())
        {
            return None;
        }
        self.based |= found.base.is_some();
        Some(Term::Node(Node::Number(found.number, found.base)))
    }

    /// The text of a range, whose `$` forms begin with number `first`.
    fn pieces(&self, first: usize, begin: usize, end: usize) -> Vec<Piece> {
        let mut pieces = vec![];
        let mut from = begin;
        for (place, dollar) in &self.places[first..] {
            pieces.push((self.text[from..place.start].into(), Some(*dollar)));
            from = place.end;
        }
        pieces.push((self.text[from..end].into(), None));
        pieces
    }

    fn call(&mut self, name: &str, depth: usize) -> Option<Term> {
        // These take their argument as a text without being told to.
        if matches!(name, "rand48" | "length") {
            return None;
        }
        let first = self.places.len();
        let begin = self.at();
        self.rest = &self.rest[name.len() + 1..];
        let mut arguments = vec![];
        if !skip(self.rest).starts_with(')') {
            loop {
                arguments.push(self.term(2, depth + 1)?.node());
                let Some(tail) = skip(self.rest).strip_prefix(',') else {
                    break;
                };
                self.rest = tail;
            }
        }
        self.rest = skip(self.rest).strip_prefix(')')?;
        Some(Term::Node(Node::Call(Box::new(Call {
            name: name.into(),
            text: self.pieces(first, begin, self.at()),
            arguments,
        }))))
    }

    /// A `$` form that stands alone, so that its text is one operand.
    fn dollar(&mut self) -> Option<Node> {
        if !self.word {
            return None;
        }
        let text = &self.rest[1..];
        let (inside, used) = match text.strip_prefix('{') {
            Some(tail) => {
                let end = tail.find('}')?;
                (&tail[..end], end + 2)
            }
            None => {
                let count = usize::from(text.starts_with('#'));
                let end = count
                    + if text.starts_with(|c: char| c.is_ascii_digit()) {
                        text.find(|c: char| !c.is_ascii_digit())
                            .unwrap_or(text.len())
                    } else {
                        name_end(&text[count..])
                    };
                (&text[..end], end)
            }
        };
        let rest = &text[used..];
        let braced = text.starts_with('{');
        // Anything else could join the number, or belong to the expansion:
        // `$#-` is the length of `$-`.
        let ends = [' ', '\t', '\n', ')', ']'];
        let operators = [
            '+', '-', '*', '/', '%', '<', '>', '=', '!', '&', '|', '^', ',', '?',
        ];
        if !rest.is_empty()
            && !rest.starts_with(ends)
            && (inside == "#" && !braced || !rest.starts_with(operators))
        {
            return None;
        }
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let dollar = if inside == "#" {
            Dollar::Count
        } else if let Some(name) = inside.strip_prefix('#') {
            if !own::plain_name(name) {
                return None;
            }
            Dollar::Length(name.into(), braced)
        } else if digits(inside) {
            Dollar::Positional(inside.parse::<usize>().ok()?.checked_sub(1)?)
        } else if own::plain_name(inside) {
            Dollar::Name(inside.into())
        } else {
            return None;
        };
        let start = self.at();
        self.rest = rest;
        let i = self
            .dollars
            .iter()
            .position(|d| *d == dollar)
            .unwrap_or_else(|| {
                self.dollars.push(dollar);
                self.dollars.len() - 1
            });
        self.places.push((start..self.at(), i));
        (i < DOLLARS).then_some(Node::Substituted(i))
    }
}

fn compile(text: &str, c: bool, word: bool) -> Option<Tree> {
    // Quotes and backslashes go through quote removal, and other scripts have
    // letters of their own.
    if text.len() > 1024
        || text
            .bytes()
            .any(|b| !b.is_ascii() || matches!(b, b'"' | b'\'' | b'\\' | b'`' | 0))
    {
        return None;
    }
    let mut compiler = Compiler {
        text,
        rest: text,
        c,
        word,
        dollars: vec![],
        places: vec![],
        based: false,
    };
    let root = compiler.whole()?;
    // zsh notes the base of a constant as it reads it, also where nothing is
    // worked out. The parser does so; a tree skips that part.
    if compiler.based && ["?", "&&", "||"].iter().any(|op| text.contains(op)) {
        return None;
    }
    Some(Tree {
        text: text.into(),
        c,
        word,
        dollars: compiler.dollars,
        root,
    })
}

enum Slot {
    Empty,
    /// Evaluated once. Most texts never come again.
    Seen(u64),
    Refused(u64),
    Tree(u64, Rc<Tree>),
}

const SLOTS: usize = 256;

thread_local! {
    static TREES: RefCell<Vec<Slot>> = const { RefCell::new(vec![]) };
}

#[cfg(test)]
thread_local! {
    static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run something with the parser alone.
#[cfg(test)]
pub(crate) fn without_trees<T>(run: impl FnOnce() -> T) -> T {
    DISABLED.set(true);
    let result = run();
    DISABLED.set(false);
    result
}

fn hash(text: &str, c: bool, word: bool) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mix = |h: u64, n: u64| (h.rotate_left(5) ^ n).wrapping_mul(K);
    let mut h = mix(text.len() as u64, u64::from(c) | u64::from(word) << 1);
    let (chunks, tail) = text.as_bytes().as_chunks::<8>();
    for chunk in chunks {
        h = mix(h, u64::from_le_bytes(*chunk));
    }
    h = mix(h, tail.iter().fold(0, |n, &b| n << 8 | u64::from(b)));
    h ^ h >> 32
}

/// The tree of a text that is evaluated for at least the second time.
pub(super) fn tree(text: &str, c: bool, word: bool) -> Option<Rc<Tree>> {
    if text.len() > 1024 {
        return None;
    }
    #[cfg(test)]
    if DISABLED.get() {
        return None;
    }
    lookup(hash(text, c, word), text, c, word)
}

fn lookup(h: u64, text: &str, c: bool, word: bool) -> Option<Rc<Tree>> {
    TREES.with_borrow_mut(|slots| {
        if slots.is_empty() {
            slots.resize_with(SLOTS, || Slot::Empty);
        }
        let slot = &mut slots[h as usize % SLOTS];
        match slot {
            Slot::Tree(known, tree)
                if *known == h && *tree.text == *text && tree.c == c && tree.word == word =>
            {
                return Some(tree.clone());
            }
            Slot::Refused(known) if *known == h => return None,
            Slot::Seen(known) if *known == h => {
                #[cfg(test)]
                EXPRESSION_PARSES.set(EXPRESSION_PARSES.get() + 1);
                if let Some(tree) = compile(text, c, word) {
                    let tree = Rc::new(tree);
                    *slot = Slot::Tree(h, tree.clone());
                    return Some(tree);
                }
                *slot = Slot::Refused(h);
            }
            _ => *slot = Slot::Seen(h),
        }
        None
    })
}

/// A number written the way a decimal constant is.
fn digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty()
        || bytes.len() > 18
        || bytes[0] == b'0' && bytes.len() > 1
        || !bytes.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    Some(bytes.iter().fold(0, |n, &b| n * 10 + i64::from(b - b'0')))
}

/// The same with a sign.
pub(crate) fn decimal(bytes: &[u8]) -> Option<i64> {
    match bytes.strip_prefix(b"-") {
        Some(rest) => digits(rest).map(|n| -n),
        None => digits(bytes),
    }
}

fn write_decimal(bytes: &mut Vec<u8>, value: i64) {
    let mut text = [0; 20];
    let mut at = text.len();
    let mut n = value.unsigned_abs();
    loop {
        at -= 1;
        text[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    bytes.clear();
    if value < 0 {
        bytes.push(b'-');
    }
    bytes.extend_from_slice(&text[at..]);
}

impl Parameter {
    fn arithmetic_value(&self) -> Option<Number> {
        if !self.stands_alone() {
            return None;
        }
        if self.numeric_value.is_some() {
            return self.numeric_value;
        }
        match &self.data {
            Data::Scalar(bytes) if self.case.is_none() && self.justification.is_none() => {
                decimal(bytes).map(Int)
            }
            _ => None,
        }
    }
}

/// A number, or the news that the evaluator holds a fault. Two words travel in
/// registers, unlike a `Result`.
#[derive(Clone, Copy)]
struct Outcome {
    kind: u64,
    bits: u64,
}

const INTEGER: u64 = 0;
const FLOAT: u64 = 1;
const FAILED: u64 = 2;
const FAILURE: Outcome = Outcome {
    kind: FAILED,
    bits: 0,
};

impl Outcome {
    #[inline]
    fn integer(n: i64) -> Self {
        Self {
            kind: INTEGER,
            bits: n as u64,
        }
    }
    #[inline]
    fn number(self) -> Number {
        if self.kind == FLOAT {
            Float(f64::from_bits(self.bits))
        } else {
            Int(self.bits as i64)
        }
    }
    #[inline]
    fn truth(self) -> bool {
        if self.kind == INTEGER {
            self.bits != 0
        } else {
            self.number().truth()
        }
    }
}

impl From<Number> for Outcome {
    #[inline]
    fn from(n: Number) -> Self {
        match n {
            Int(n) => Self::integer(n),
            Float(f) => Self {
                kind: FLOAT,
                bits: f.to_bits(),
            },
        }
    }
}

struct Evaluator<'a, 's> {
    shell: &'a mut Shell<'s>,
    dollars: [i64; DOLLARS],
    fault: Option<Fault>,
}

/// `?` for an `Outcome`.
macro_rules! some {
    ($outcome:expr) => {{
        let outcome: Outcome = $outcome;
        if outcome.kind == FAILED {
            return outcome;
        }
        outcome
    }};
}

impl<'s> Evaluator<'_, 's> {
    fn outcome(&mut self, result: Result<Number>) -> Outcome {
        match result {
            Ok(n) => n.into(),
            Err(fault) => {
                self.fault = Some(fault);
                FAILURE
            }
        }
    }

    /// Where a place is. None when its index failed.
    #[inline]
    fn reach(&mut self, place: &Place, read: bool) -> Option<Reached> {
        match &place.index {
            None => Some(Reached::Whole),
            Some(index) => self.reach_element(place, index, read),
        }
    }

    #[inline(never)]
    fn reach_element(&mut self, place: &Place, index: &Index, read: bool) -> Option<Reached> {
        let (exists, association) = match self.shell.variables.get_hashed(place.hash, &place.name) {
            Some(p) if place.plain && p.stands_alone() => {
                (true, matches!(p.data, Data::Association(_)))
            }
            _ => match self.shell.get(&place.name) {
                Some(data) => (true, matches!(data, Data::Association(_))),
                None => (false, false),
            },
        };
        if association {
            return Some(Reached::Key);
        }
        if read && !exists {
            return Some(Reached::Nothing);
        }
        let value = if let Node::Number(n, _) = index.value {
            n
        } else {
            // The index is an expression of its own.
            if self.shell.math_depth - self.shell.math_calls >= MATH_LEVELS {
                self.fault = Some(recursion(&self.text(&index.text)));
                return None;
            }
            self.shell.math_depth += 1;
            let value = own_base(1, || self.eval(&index.value));
            self.shell.math_depth -= 1;
            if value.kind == FAILED {
                return None;
            }
            value.number()
        };
        self.shell.last_math = value;
        // zsh keeps an index in 32 bits.
        Some(Reached::Element(i64::from(value.integer() as i32)))
    }

    /// The place as text.
    fn target<'t>(&self, place: &'t Place, reached: Reached) -> std::borrow::Cow<'t, str> {
        match (reached, &place.index) {
            (Reached::Element(n), _) => format!("{}[{n}]", place.name).into(),
            (_, Some(index)) => self.text(&index.text),
            _ => (*place.name).into(),
        }
    }

    fn text<'t>(&self, pieces: &'t [Piece]) -> std::borrow::Cow<'t, str> {
        if let [(whole, None)] = pieces {
            return (**whole).into();
        }
        let mut text = String::new();
        for (piece, dollar) in pieces {
            text.push_str(piece);
            if let Some(i) = dollar {
                text.push_str(&self.dollars[*i].to_string());
            }
        }
        text.into()
    }

    #[inline(never)]
    fn call(&mut self, call: &Call) -> Outcome {
        let name = &*call.name;
        let text = self.text(&call.text);
        if self
            .shell
            .math_functions
            .get(name)
            .is_some_and(|f| f.string)
        {
            let argument = text[name.len() + 1..text.len() - 1].as_bytes().to_vec();
            let result = self.shell.call_math(name, &[argument], &text);
            return self.outcome(result);
        }
        // zsh looks for the function before it works out the arguments. That
        // shows only when one of them changes something or fails.
        let still = |node: &Node| {
            matches!(node, Node::Number(..) | Node::Substituted(_))
                || matches!(node, Node::Value(place) if place.index.is_none())
        };
        if !call.arguments.iter().all(still)
            && !self.shell.math_functions.contains_key(name)
            && !self.shell.modules.resolve('f', name)
        {
            let result = self.shell.math_function(name, &[], &text);
            return self.outcome(result);
        }
        // Hardly a function takes more.
        let mut few = [Int(0); 2];
        let mut many = vec![];
        let count = call.arguments.len();
        for (i, argument) in call.arguments.iter().enumerate() {
            // An argument is an expression of its own.
            let value = own_base(1, || self.eval(argument));
            if value.kind == FAILED
                && !self.shell.math_functions.contains_key(name)
                && !self.shell.modules.resolve('f', name)
            {
                self.fault = None;
                let result = self.shell.math_function(name, &[], &text);
                return self.outcome(result);
            }
            let n = some!(value).number();
            self.shell.last_math = n;
            if count <= few.len() {
                few[i] = n;
            } else {
                many.push(n);
            }
        }
        let arguments = few.get(..count).unwrap_or(&many);
        let result = if self.shell.math_functions.contains_key(name) {
            let texts: Vec<_> = arguments.iter().map(|n| n.text().into_bytes()).collect();
            self.shell.call_math(name, &texts, &text)
        } else {
            self.shell.math_function(name, arguments, &text)
        };
        self.outcome(result)
    }

    fn read(&mut self, place: &Place, reached: Reached) -> Outcome {
        if place.plain
            && let Some(p) = self.shell.variables.get_hashed(place.hash, &place.name)
        {
            let known = match reached {
                Reached::Whole => p.arithmetic_value(),
                // KSH_ARRAYS counts from zero.
                Reached::Element(n)
                    if p.stands_alone()
                        && p.numeric_value.is_none()
                        && !self.shell.options.contains_id(opt!("ksharrays")) =>
                {
                    match &p.data {
                        Data::Array(values) => usize::try_from(n)
                            .ok()
                            .and_then(|n| values.get(n.checked_sub(1)?))
                            .and_then(|v| decimal(v))
                            .map(Int),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(n) = known {
                return if self.shell.options.contains_id(opt!("forcefloat")) {
                    Float(n.float()).into()
                } else {
                    n.into()
                };
            }
        }
        self.read_other(place, reached)
    }

    #[inline(never)]
    fn read_other(&mut self, place: &Place, reached: Reached) -> Outcome {
        let target = self.target(place, reached);
        let forced = self.shell.options.contains_id(opt!("forcefloat"));
        let result = match self.shell.read_place(&target) {
            Ok(Some((_, n))) => Ok(n),
            Ok(None) if self.shell.options.contains_id(opt!("nounset")) => {
                Err(Fault::error(format!("{target}: parameter not set")))
            }
            Ok(None) => Ok(Int(0)),
            Err(fault) => Err(fault),
        };
        self.outcome(result.map(|n| if forced { Float(n.float()) } else { n }))
    }

    /// What an assignment stores. A place that was not read before gives the
    /// value the type of its parameter.
    fn write(&mut self, place: &Place, reached: Reached, value: Outcome, read: bool) -> Outcome {
        let n = some!(value).number();
        if place.plain
            && matches!(reached, Reached::Whole)
            && last_base().is_none()
            && let Some(stored) = self.shell.set_plain_number(place, n)
        {
            return if read { value } else { stored.into() };
        }
        self.write_other(place, reached, n, read)
    }

    #[inline(never)]
    fn write_other(&mut self, place: &Place, reached: Reached, n: Number, read: bool) -> Outcome {
        if let Reached::Element(at) = reached
            && let Int(n) = n
            && self.shell.set_plain_element(place, at, n)
        {
            return Int(n).into();
        }
        let reached = match reached {
            Reached::Nothing => match self.reach(place, false) {
                Some(reached) => reached,
                None => return FAILURE,
            },
            reached => reached,
        };
        let target = self.target(place, reached);
        let result = if read {
            self.shell.write_place(&target, n, true).map(|()| n)
        } else {
            self.shell.set_place(&target, n)
        };
        self.outcome(result)
    }

    #[inline]
    fn apply(&mut self, op: Op, left: Outcome, right: Outcome) -> Outcome {
        if (left.kind, right.kind) == (INTEGER, INTEGER)
            && let Some(n) = op.integers(left.bits as i64, right.bits as i64)
        {
            return Outcome::integer(n);
        }
        if left.kind == FLOAT || right.kind == FLOAT {
            let (a, b) = (left.number().float(), right.number().float());
            if let Some(n) = op.floats(a, b) {
                return n.into();
            }
        }
        self.apply_other(op, left, right)
    }

    #[inline(never)]
    fn apply_other(&mut self, op: Op, left: Outcome, right: Outcome) -> Outcome {
        let result = left.number().binary(op.text(), right.number());
        self.outcome(result)
    }

    fn eval(&mut self, node: &Node) -> Outcome {
        const ONE: Outcome = Outcome {
            kind: INTEGER,
            bits: 1,
        };
        macro_rules! reach {
            ($place:expr, $read:expr) => {
                match self.reach($place, $read) {
                    Some(reached) => reached,
                    None => return FAILURE,
                }
            };
        }
        match node {
            Node::Number(n, base) => {
                if base.is_some() {
                    set_last_base(*base);
                }
                if self.shell.options.contains_id(opt!("forcefloat")) {
                    Float(n.float()).into()
                } else {
                    (*n).into()
                }
            }
            Node::Substituted(i) => {
                let n = self.dollars[*i];
                if self.shell.options.contains_id(opt!("forcefloat")) {
                    Float(n as f64).into()
                } else {
                    Outcome::integer(n)
                }
            }
            Node::Value(place) => {
                let reached = reach!(place, true);
                self.read(place, reached)
            }
            Node::Call(call) => self.call(call),
            Node::Plus(node) => self.eval(node),
            Node::Negate(node) => negated(some!(self.eval(node)).number()).into(),
            Node::Not(node) => Outcome::integer(i64::from(!some!(self.eval(node)).truth())),
            Node::Complement(node) => Outcome::integer(!some!(self.eval(node)).number().integer()),
            Node::Before(op, place) => {
                let reached = reach!(place, true);
                let n = some!(self.read(place, reached));
                let n = self.apply(*op, n, ONE);
                self.write(place, reached, n, true)
            }
            Node::After(op, place) => {
                let reached = reach!(place, true);
                let n = some!(self.read(place, reached));
                let next = self.apply(*op, n, ONE);
                some!(self.write(place, reached, next, true));
                n
            }
            Node::Binary(op, left, right) => {
                let (left, right) = if let Node::Value(place) = &**left {
                    let right = some!(self.right(right, place));
                    let left = some!(self.eval(left));
                    (left, right)
                } else {
                    let left = some!(self.eval(left));
                    let right = some!(self.eval(right));
                    (left, right)
                };
                self.apply(*op, left, right)
            }
            Node::Logic(and, left, right) => {
                let left = some!(self.eval(left));
                self.logic(*and, left, right)
            }
            Node::Choose(test, yes, no) => {
                let test = some!(self.eval(test)).truth();
                self.eval(if test { yes } else { no })
            }
            Node::Sequence(left, right) => self.sequence(left, right),
            Node::Set(place, value) => {
                let n = some!(self.eval(value));
                let reached = reach!(place, false);
                self.write(place, reached, n, false)
            }
            Node::Update(op, place, value) => {
                let right = some!(self.right(value, place));
                let reached = reach!(place, true);
                let left = some!(self.read(place, reached));
                let n = self.apply(*op, left, right);
                if matches!(op, Op::Other("^^")) {
                    n
                } else {
                    self.write(place, reached, n, true)
                }
            }
            Node::UpdateLogic(and, place, value) => self.update_logic(*and, place, value),
        }
    }

    #[inline(never)]
    fn sequence(&mut self, left: &Node, right: &Node) -> Outcome {
        if let Node::Value(place) = left {
            let right = some!(self.right(right, place));
            some!(self.eval(left));
            return right;
        }
        some!(self.eval(left));
        self.eval(right)
    }

    #[inline(never)]
    fn update_logic(&mut self, and: bool, place: &Place, value: &Node) -> Outcome {
        let Some(reached) = self.reach(place, true) else {
            return FAILURE;
        };
        let left = some!(self.read(place, reached));
        let n = self.logic(and, left, value);
        self.write(place, reached, n, true)
    }

    /// The right side of an operator whose left side is read after it. zsh
    /// forgets that a parameter could not be read when a subscript follows.
    #[inline]
    fn right(&mut self, right: &Node, left: &Place) -> Outcome {
        if left.index.is_none() {
            return self.eval(right);
        }
        self.right_of_index(right, left)
    }

    #[inline(never)]
    fn right_of_index(&mut self, right: &Node, left: &Place) -> Outcome {
        let value = self.eval(right);
        if value.kind == FAILED
            && matches!(right, Node::Value(_))
            && self.shell.get(&left.name).is_some()
        {
            let fault = self.fault.take().expect("a failed evaluation has a fault");
            self.shell.forget(fault);
            return Outcome::integer(0);
        }
        value
    }

    /// `&&` and `||`. zsh looks at 32 bits of the left side to decide whether
    /// the right side counts, and at all of them for the answer. A constant is
    /// what it is even where nothing counts; everything else is 0 there.
    fn logic(&mut self, and: bool, left: Outcome, right: &Node) -> Outcome {
        let left = left.number().integer();
        let constant = matches!(right, Node::Number(..) | Node::Substituted(_));
        let right = if (left as i32 != 0) == and || constant {
            some!(self.eval(right)).number().integer()
        } else {
            0
        };
        Outcome::integer(i64::from(if and {
            left != 0 && right != 0
        } else {
            left != 0 || right != 0
        }))
    }
}

impl Shell<'_> {
    /// Give a number to a parameter that is nothing but its table entry. None
    /// when an attribute, an option or the lack of a value asks for more.
    #[inline(always)]
    fn set_plain_number(&mut self, place: &Place, n: Number) -> Option<Number> {
        for option in [
            opt!("warnnestedvar"),
            opt!("allexport"),
            opt!("autonamedirs"),
        ] {
            if self.options.contains_id(option) {
                return None;
            }
        }
        let p = self
            .variables
            .get_mut_hashed(place.hash, &place.name, |p| {
                p.stands_alone()
                && matches!(p.data, Data::Scalar(_))
                && !p.readonly
                && !p.exported
                && p.tied_to.is_none()
                && !p.named_directory
                // The first value decides the width.
                && p.justification.is_none_or(|j| j.width != 0)
                && match p.number {
                    Numeric::None => matches!(n, Int(_)),
                    Numeric::Integer(base) => base == 10,
                    Numeric::Fixed(_) | Numeric::Scientific(_) => n.float().is_finite(),
                }
            })?;
        if matches!(p.number, Numeric::Fixed(_) | Numeric::Scientific(_)) {
            p.numeric_value = Some(Float(n.float()));
            if let Data::Scalar(bytes) = &mut p.data {
                p.number.write_float(n.float(), bytes);
            }
            return p.numeric_value;
        }
        let value = n.integer();
        if p.number != Numeric::None {
            p.numeric_value = Some(Int(value));
        }
        if let Data::Scalar(bytes) = &mut p.data {
            write_decimal(bytes, value);
        }
        Some(Int(value))
    }

    /// Give a number to an element that an array of the script's own has.
    /// False, with nothing done, when an attribute, an option or a place
    /// outside the array asks for more.
    fn set_plain_element(&mut self, place: &Place, at: i64, n: i64) -> bool {
        if self.options.contains_id(opt!("ksharrays")) || !self.math_format.plain() {
            return false;
        }
        let Some(Data::Array(values)) = self.variables.own(&place.name).map(|p| &p.data) else {
            return false;
        };
        let at = if at < 0 {
            at + values.len() as i64
        } else {
            at - 1
        };
        match usize::try_from(at)
            .ok()
            .and_then(|at| self.own_element(&place.name, at))
        {
            Some(element) => {
                write_decimal(element, n);
                true
            }
            None => false,
        }
    }

    /// The number that a `$` form puts into an expression.
    fn dollar_number(&self, dollar: &Dollar) -> Option<i64> {
        let count = |n: usize| i64::try_from(n).ok();
        match dollar {
            Dollar::Count => count(self.positional.len()),
            Dollar::Positional(i) => digits(self.positional.get(*i)?),
            Dollar::Name(name) => {
                let p = self.variables.get(name)?;
                if !p.stands_alone() || p.case.is_some() || p.justification.is_some() {
                    return None;
                }
                match &p.data {
                    Data::Scalar(bytes) => digits(bytes),
                    _ => None,
                }
            }
            Dollar::Length(name, braced) => {
                if !braced && self.options.contains_id(opt!("posixidentifiers")) {
                    return None;
                }
                let p = self.variables.get(name)?;
                match &p.data {
                    Data::Array(values)
                        if p.stands_alone() && !self.options.contains_id(opt!("ksharrays")) =>
                    {
                        count(values.len())
                    }
                    _ => None,
                }
            }
        }
    }

    /// Evaluate a text by its tree. None without one, and when a `$` form is
    /// no plain number: what it stands for can then be any part of an
    /// expression.
    pub(super) fn kept(&mut self, text: &str, word: bool) -> Option<Result<Number>> {
        let tree = tree(text, self.options.contains_id(opt!("cprecedences")), word)?;
        let mut dollars = [0; DOLLARS];
        for (dollar, n) in tree.dollars.iter().zip(&mut dollars) {
            *n = self.dollar_number(dollar)?;
        }
        if self.math_depth - self.math_calls >= MATH_LEVELS {
            return Some(Err(recursion(text)));
        }
        let depth = self.math_depth;
        if depth == 0 {
            self.math_format = OutputFormat::PLAIN;
        }
        self.math_depth += 1;
        let mut evaluator = Evaluator {
            shell: self,
            dollars,
            fault: None,
        };
        let outcome = own_base(depth, || evaluator.eval(&tree.root));
        let fault = evaluator.fault;
        self.math_depth -= 1;
        if outcome.kind == FAILED {
            self.last_math = Int(0);
            return Some(Err(fault.expect("a failed evaluation has a fault")));
        }
        self.last_math = outcome.number();
        Some(Ok(outcome.number()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::eval_at;

    #[test]
    fn a_tree_belongs_to_its_text_and_reading() {
        // Texts whose hashes collide share a slot.
        let get = |text, c, word| lookup(77, text, c, word);
        assert!(get("1 + 2", false, false).is_none());
        assert_eq!(&*get("1 + 2", false, false).unwrap().text, "1 + 2");
        assert!(get("1 + 3", false, false).is_none());
        for (c, word) in [(true, false), (false, true)] {
            assert!(get("1 + 2", false, false).is_some());
            assert!(get("1 + 2", c, word).is_none(), "{c} {word}");
        }
    }

    #[test]
    fn repeated_texts_have_trees() {
        for text in [
            "i<=10000",
            "s += i",
            " a[i + 1] * 2 ",
            "(i++, j) ? (x = 3) : -y",
            "$#a - ${#b} + $1",
            "a[$i] == ${n}",
            "~x ** 2 && !y || z",
            "0x1f + 16#ff + 1.5e3 + 0",
            "x &&= y",
            "s += sqrt(i)",
            "f() + g(1, (a, b), $x) * h( x = 2 )",
        ] {
            assert!(compile(text, false, true).is_some(), "{text}");
        }
        for text in [
            "f(1",
            "f(1,)",
            "f(1 2)",
            "f(1)++",
            "f (1)",
            "a[1](2)",
            "rand48()",
            "length(x)",
            "inf(1)",
            "f(010)",
            "010",
            "[#16] x",
            "##a",
            "#x",
            "x +",
            "1 = x",
            "$x[1]",
            "$x:h",
            "a[1,2]",
            "a[(i)x]",
            "a[]",
            "inf",
            "NaN",
            "x y",
            "(x",
            "$#-",
            "$x$y",
            "${x}5",
            "${x}.5",
            "$1#7",
            "$x{",
            "1$x",
            "$(x)",
            "x ? y",
            "x ? y = 1 : 2",
            "i &&= j = 3",
            "(i = 3) += 1",
            "99999999999999999999",
            "x++y",
            "\"x\"",
            "é",
            "$SECONDS",
            "$?",
            "?",
        ] {
            assert!(compile(text, false, true).is_none(), "{text}");
        }
        assert!(compile("$x", false, false).is_none());
    }

    #[test]
    fn names_of_the_shell_are_not_plain() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "zmodload -a zsh/none none 2>/dev/null
             for m in parameter datetime terminfo termcap mapfile system sched watch zleparameter langinfo; do
                 zmodload zsh/$m 2>/dev/null
             done
             print -rl -- ${(k)parameters}",
            dir.path(),
        );
        assert!(err.is_empty(), "{err}");
        let environment: Vec<String> = std::env::vars().map(|(name, _)| name).collect();
        // The shell sets these once and never looks at them again.
        let values = [
            "CPUTYPE",
            "HOST",
            "LOGNAME",
            "MACHTYPE",
            "OSTYPE",
            "VENDOR",
            "TTY",
            "ZSH_NAME",
            "ZSH_VERSION",
            "ZSH_PATCHLEVEL",
            "ZSH_ARGZERO",
            "ZETA_NO_CACHE",
            "ZETA_VERSION",
            // Modules read these like any other parameter.
            "LOGCHECK",
            "WATCHFMT",
            "USER",
            // Read where they are used; the default stands until one is stored.
            "LISTMAX",
            "TIMEFMT",
        ];
        let plain: Vec<_> = out
            .lines()
            .filter(|name| {
                *name != "m"
                    && !values.contains(name)
                    && !environment.iter().any(|e| e.eq_ignore_ascii_case(name))
                    && own::plain_name(name)
            })
            .collect();
        assert!(plain.is_empty(), "{plain:?}");
        assert!(out.lines().count() > 80, "{out}");
        for name in ["i", "REPLY", "total_2", "_x"] {
            assert!(own::plain_name(name), "{name}");
        }
    }

    /// Each body runs three times: the first time by the parser and then by
    /// a tree, or always by the parser.
    #[test]
    fn floats_and_functions_answer_as_the_parser_does() {
        let dir = tempfile::tempdir().unwrap();
        let prelude = "zmodload zsh/mathfunc; float s=0.5 t; float -E 3 e=1; integer i=2 n; a=(4 9)
            typeset -A h=(k 16); functions -M twice 1 1 two; two() { (( $1 * 2 )) }
            functions -M any 0 -1 all; all() { print any $#: $*; (( $# )) }
            functions -Ms raw 1 1 text; text() { print raw $1; true }
            functions -M grow 0 0 more; more() { (( i += 10, 1 )) }
            for ((k = 0; k < 3; k++)); do ";
        for body in [
            "((s += sqrt(i))); print $s; typeset -p s",
            "((t = s * 3 - i / 4.0)); print $t $((t)) $((s / 3))",
            "((e *= 12.5)); print $e $((e)) $((e + 1)); typeset -p e",
            "((e = 1e-7 / (k + 1))); print $e; ((e = -12345678.9)); print $e",
            "((s = 1.0 / 0)); print $s; ((s = -s)); print $s; ((s = 0 / 0.0)); print $s",
            "((s++, ++s, s--)); print $s $((s++)) $((--s)) $((-s)) $((!s)) $((~s))",
            "print $((s < i)) $((s > 0.5)) $((s <= .5)) $((s >= i)) $((s == 0.5)) $((s != 0.5))",
            "print $((7.5 % i)) $((2.0 ** 3)) $((i ** 0.5)) $((s && i)) $((s ^^ i)) $((7.9 & 3))",
            "print $((s = i)) $s; print $((s += 1)) $s; print $((n = 2.9)) $n $((s = -0.0)) $s",
            "print $((atan(1, 2))) $((atan(1))) $((int(s * 9))) $((abs(-i))) $((hypot(a[1], a[2])))",
            "print $((sqrt(h[k]))) $((sqrt($i) + sqrt(${#a}))) $((sqrt(sqrt(16) + 0)))",
            "print $((twice(s))) $((twice(i + 1))) $((any())) $((any(1, 2.5, s, k)))",
            "print $((raw(i  +  1))) $((raw($i,2)))",
            "print $((0 && twice(1))) $((1 ? 2 : grow())) $i $((grow() + i)) $i",
            "print $((sqrt(i = 9))) $i $((sqrt(i, i++))) $i",
            "print $((sqrt())); print no",
            "print $((sqrt($i, 2, 3))); print no",
            "print $((nothing($i))); print no",
            "print $((twice(1, $i))); print no",
            "print $((s / 0)) $((sqrt(1 / 0))); print no",
            "setopt forcefloat; print $((sqrt(4) + i)) $((7 / 2)); ((s = 3)); print $s",
            "typeset -F 2 s; ((s += 1.005)); print $s; typeset -F 0 s; ((s += .5)); print $s",
            "typeset -R 6 s; ((s += 1.25)); print \"[$s]\"",
            "readonly t; ((t = 1.5)); print no",
            "export s; ((s += 1.5)); print $s; typeset -p s",
            "f() { local -F s=1; ((s += sqrt(9))); print $s }; f; print $s",
            "f() { ((new = sqrt(k))); print $new }; f; typeset -p new; unset new",
            "print $((16#ff + sqrt(16#10))) $((n = sqrt(16#10))) $n",
            "unset t; ((t = sqrt(2))); print $t; typeset -p t",
        ] {
            let script = format!("{prelude}{body}; done");
            let run = || {
                let (status, out, err) = eval_at(&script, dir.path());
                (status.last, out, err)
            };
            let kept = run();
            assert_eq!(kept, without_trees(run), "{body}");
            assert!(!kept.1.is_empty() || !kept.2.is_empty(), "{body}");
        }
    }

    #[test]
    fn a_loop_over_floats_and_functions_is_parsed_once() {
        let dir = tempfile::tempdir().unwrap();
        let counts = || (EXPRESSION_PARSES.get(), SPELLED_OPERATORS.get());
        let work = |rounds: usize| {
            TREES.with_borrow_mut(Vec::clear);
            let before = counts();
            let script = format!(
                "zmodload zsh/mathfunc; float s=0; for ((i = 1; i <= {rounds}; i++)); do
                     ((s += sqrt(i) * 1.5)); done; print $((s > 1))"
            );
            let (status, out, err) = eval_at(&script, dir.path());
            assert_eq!((status.last, &*out, &*err), (0, "1\n", ""));
            let after = counts();
            (after.0 - before.0, after.1 - before.1)
        };
        assert_eq!(work(400), work(4));
    }

    /// The parameter is changed where it lies: its text keeps its memory.
    #[test]
    fn a_float_is_written_in_place() {
        let mut state = crate::new_runtime("zsh", std::env::temp_dir(), &[]);
        let text = |state: &crate::Runtime| match &state.variables.get("s").unwrap().data {
            Data::Scalar(bytes) => (bytes.as_ptr(), String::from_utf8(bytes.clone()).unwrap()),
            _ => unreachable!(),
        };
        let run = |state: &mut crate::Runtime, script| {
            crate::session::run_script(script, "test", state, crate::Descriptors::new());
        };
        run(
            &mut state,
            "float s=1.5; for i in 1 2 3; do ((s = s + 1)); done",
        );
        let (place, value) = text(&state);
        assert_eq!(value, "4.500000000e+00");
        run(&mut state, "for i in 1 2 3; do ((s = s + 1)); done");
        assert_eq!(text(&state), (place, "7.500000000e+00".to_owned()));
    }

    #[test]
    fn decimals_are_written_as_to_string_writes_them() {
        let mut bytes = vec![];
        for n in [0, 7, -1, 10, 123_456, i64::MAX, i64::MIN] {
            write_decimal(&mut bytes, n);
            assert_eq!(bytes, n.to_string().into_bytes());
        }
    }
}
