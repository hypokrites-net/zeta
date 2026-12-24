// Expression types and the default precedence follow zsh Src/math.c.
// Paul Falstad's zsh notice applies. See THIRD-PARTY-NOTICES.md.
use super::*;

mod compiled;
pub(super) use compiled::decimal;
#[cfg(test)]
pub(crate) use compiled::without_trees;

#[derive(PartialEq, Clone, Copy)]
pub(crate) enum Number {
    Int(i64),
    Float(f64),
}
use Number::{Float, Int};

#[cfg(test)]
thread_local! {
    static EXPRESSION_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Operators that were looked up by their spelling.
    static SPELLED_OPERATORS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    static LAST_BASE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// The base of the last constant that named one, in the expression under way
/// or, outside of one, in the last expression.
pub(super) fn last_base() -> Option<u32> {
    LAST_BASE.get()
}
/// Work out an expression of its own. As with zsh's mlevel, one inside another
/// (an index, the text of a parameter) leaves the base of the outer one alone.
fn own_base<T>(depth: usize, eval: impl FnOnce() -> T) -> T {
    let outer = LAST_BASE.replace(None);
    let value = eval();
    if depth > 0 {
        LAST_BASE.set(outer);
    }
    value
}

pub(super) fn set_last_base(base: Option<u32>) {
    LAST_BASE.set(base);
}

/// One more than the greatest integer.
const LIMIT: f64 = (1u64 << 63) as f64;

impl Number {
    pub fn integer(self) -> i64 {
        match self {
            Int(i) => i,
            // As the processor converts it: what does not fit is the least.
            Float(f) if (-LIMIT..LIMIT).contains(&f) => f as i64,
            Float(_) => i64::MIN,
        }
    }
    pub fn float(self) -> f64 {
        match self {
            Int(i) => i as f64,
            Float(f) => f,
        }
    }
    pub fn truth(self) -> bool {
        match self {
            Int(i) => i != 0,
            Float(f) => f != 0.0,
        }
    }
    pub fn text(self) -> String {
        match self {
            Int(i) => i.to_string(),
            Float(f) => format_float(f),
        }
    }
    /// The text of an expression with this value.
    pub fn exact_text(self) -> String {
        if self == Int(i64::MIN) {
            // As a constant it would have a digit too many.
            return format!("{}-1", i64::MIN + 1);
        }
        self.text()
    }
    pub fn binary(self, op: &str, rhs: Self) -> Result<Self> {
        #[cfg(test)]
        SPELLED_OPERATORS.set(SPELLED_OPERATORS.get() + 1);
        let (a, b) = (self.integer(), rhs.integer());
        let (x, y) = (self.float(), rhs.float());
        let ints = matches!((self, rhs), (Int(_), Int(_)));
        let order = if ints {
            a.partial_cmp(&b)
        } else {
            x.partial_cmp(&y)
        };
        use std::cmp::Ordering::*;
        Ok(match op {
            "+" if ints => Int(a.wrapping_add(b)),
            "-" if ints => Int(a.wrapping_sub(b)),
            "*" if ints => Int(a.wrapping_mul(b)),
            "/" | "%" if ints && !rhs.truth() => return Err(Fault::error("division by zero")),
            "/" if ints => Int(a.wrapping_div(b)),
            "%" if ints => Int(a.wrapping_rem(b)),
            "**" if ints && b >= 0 => {
                let (mut n, mut base, mut power) = (1i64, a, b);
                while power > 0 {
                    if power & 1 != 0 {
                        n = n.wrapping_mul(base);
                    }
                    base = base.wrapping_mul(base);
                    power >>= 1;
                }
                Int(n)
            }
            "+" => Float(x + y),
            "-" => Float(x - y),
            "*" => Float(x * y),
            "/" => Float(x / y),
            "%" => Float(x % y),
            "**" if x < 0.0 && Int(rhs.integer()).float() != y => {
                return Err(bad("imaginary power"));
            }
            "**" => Float(x.powf(y)),
            "<<" => Int(a.wrapping_shl(b as u32)),
            ">>" => Int(a.wrapping_shr(b as u32)),
            "&" => Int(a & b),
            "|" => Int(a | b),
            "^" => Int(a ^ b),
            "==" => Int((order == Some(Equal)) as i64),
            "!=" => Int((order != Some(Equal)) as i64),
            "<" => Int((order == Some(Less)) as i64),
            ">" => Int((order == Some(Greater)) as i64),
            "<=" => Int(matches!(order, Some(Equal | Less)) as i64),
            ">=" => Int(matches!(order, Some(Equal | Greater)) as i64),
            "&&" => Int((a != 0 && b != 0) as i64),
            "||" => Int((a != 0 || b != 0) as i64),
            "^^" => Int(((a != 0) ^ (b != 0)) as i64),
            "," | "=" => rhs,
            _ => return Err(bad("unknown operator")),
        })
    }
}
/// Format a floating-point arithmetic result as zsh's `convfloat` (digits 0):
/// C's `%.17g`, plus a trailing `.` when the text has neither `.` nor `e`,
/// and `Inf`, `-Inf`, `NaN` for non-finite values.
fn format_float(f: f64) -> String {
    use fmt::Write as _;

    if f.is_nan() {
        return "NaN".into();
    }
    if f == f64::INFINITY {
        return "Inf".into();
    }
    if f == f64::NEG_INFINITY {
        return "-Inf".into();
    }

    struct StackBuf {
        bytes: [u8; 32],
        len: usize,
    }
    impl fmt::Write for StackBuf {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let end = self.len + s.len();
            self.bytes[self.len..end].copy_from_slice(s.as_bytes());
            self.len = end;
            Ok(())
        }
    }

    let mut raw = StackBuf {
        bytes: [0; 32],
        len: 0,
    };
    let _ = write!(raw, "{f:.16e}");
    let buf = &raw.bytes[..raw.len];

    let (neg, rest) = match buf.strip_prefix(b"-") {
        Some(tail) => (true, tail),
        None => (false, buf),
    };

    // `rest` is `d.dddddddddddddddde<exp>`: 1 digit, '.', 16 digits, 'e', exponent.
    let mut digits = [0u8; 17];
    digits[0] = rest[0];
    digits[1..17].copy_from_slice(&rest[2..18]);
    let exp_str = std::str::from_utf8(&rest[19..]).expect("ASCII exponent");
    let exp: i32 = exp_str.parse().expect("valid exponent");

    let mut sig = 17;
    while sig > 1 && digits[sig - 1] == b'0' {
        sig -= 1;
    }
    let sig_str = std::str::from_utf8(&digits[..sig]).expect("ASCII digits");

    let mut out = String::with_capacity(24);
    if neg {
        out.push('-');
    }
    if !(-4..17).contains(&exp) {
        out.push_str(&sig_str[..1]);
        if sig > 1 {
            out.push('.');
            out.push_str(&sig_str[1..]);
        }
        let _ = write!(out, "e{exp:+03}");
    } else if exp < 0 {
        out.push_str("0.");
        for _ in 0..(-exp - 1) {
            out.push('0');
        }
        out.push_str(sig_str);
    } else {
        let int_digits = exp as usize + 1;
        if int_digits < sig {
            out.push_str(&sig_str[..int_digits]);
            out.push('.');
            out.push_str(&sig_str[int_digits..]);
        } else {
            out.push_str(sig_str);
            for _ in sig..int_digits {
                out.push('0');
            }
            out.push('.');
        }
    }
    out
}

fn character_tail(text: &str) -> Option<&str> {
    text.strip_prefix("##").or_else(|| text.strip_prefix("#\\"))
}

/// zsh's math lexer passes over double quotes as it does over blanks.
fn blank(c: char) -> bool {
    c == '"' || c.is_whitespace()
}
fn skip(text: &str) -> &str {
    text.trim_start_matches(blank)
}

fn bad(detail: &str) -> Fault {
    Fault::error(format!("bad math expression: {detail}"))
}
/// What was expected where `text` stands. Ten characters of it are shown.
pub(super) fn expected(what: &str, text: &str, multibyte: bool) -> Fault {
    let text = text.trim_start();
    let end = if multibyte {
        text.char_indices().nth(10).map(|(at, _)| at)
    } else {
        (10..text.len()).find(|&at| text.is_char_boundary(at))
    };
    bad(&match end {
        _ if text.is_empty() => format!("{what} expected at end of string"),
        Some(end) => format!("{what} expected at `{}...'", &text[..end]),
        None => format!("{what} expected at `{text}'"),
    })
}
/// A constant at the start of a text.
struct Literal {
    number: Number,
    base: Option<u32>,
    used: usize,
    /// What zsh says about a number with too many digits.
    warning: Option<String>,
}

/// zsh's zstrtol: a sign and digits, with `_` between them if that is
/// allowed. Too long a number keeps what fits.
fn digits_in(text: &str, base: u32, spaced: bool) -> Result<Literal> {
    let start = text.len() - text.trim_start_matches([' ', '\t', '\n']).len();
    let negative = text[start..].starts_with('-');
    let mut start = start + usize::from(text[start..].starts_with(['-', '+']));
    // Without a base the number itself names one.
    let base = match &text.as_bytes()[start..] {
        _ if base != 0 => base,
        [b'0', b'x' | b'X', ..] => {
            start += 2;
            16
        }
        [b'0', b'b' | b'B', ..] => {
            start += 2;
            2
        }
        [b'0', ..] => 8,
        _ => 10,
    };
    let found = magnitude(&text[start..], base, spaced, negative)?;
    Ok(Literal {
        used: start + found.used,
        ..found
    })
}

/// The digits alone.
fn magnitude(text: &str, base: u32, spaced: bool, negative: bool) -> Result<Literal> {
    if !(2..=36).contains(&base) {
        return Err(Fault::error(format!(
            "invalid base (must be 2 to 36 inclusive): {}",
            base as i32
        )));
    }
    let (mut value, mut cut, mut used) = (0u64, None, 0);
    for (at, c) in text.char_indices() {
        let digit = c.to_digit(base);
        if digit.is_none() && !(spaced && c == '_') {
            break;
        }
        used = at + 1;
        let (Some(digit), None) = (digit, cut) else {
            continue;
        };
        let next = value.wrapping_mul(base.into()).wrapping_add(digit.into());
        if next < value {
            cut = Some(at);
        } else {
            value = next;
        }
    }
    if cut.is_none() && (value as i64) < 0 && !(negative && value == 1 << 63) {
        cut = Some(used - 1);
        value /= u64::from(base);
    }
    let value = value as i64;
    Ok(Literal {
        number: Int(if negative {
            value.wrapping_neg()
        } else {
            value
        }),
        base: None,
        used,
        warning: cut.map(|count| format!("number truncated after {count} digits: {text}")),
    })
}

/// zsh's lexconstant. `text` starts with a digit or a point.
fn literal(text: &str, octal: bool) -> Result<Literal> {
    let based = |start: usize, base: u32| {
        let found = magnitude(&text[start..], base, true, false)?;
        Ok(Literal {
            base: Some(base),
            used: start + found.used,
            ..found
        })
    };
    match text.as_bytes() {
        [b'0', b'x' | b'X', ..] => return based(2, 16),
        [b'0', b'b' | b'B', ..] => return based(2, 2),
        _ => {}
    }
    let digits = |from: usize| {
        let rest = text[from..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
        text.len() - rest.len()
    };
    let mut end = digits(0);
    if octal && end > 1 && text.starts_with('0') && !text[end..].starts_with(['.', 'e', 'E', '#']) {
        return based(1, 8);
    }
    if text[end..].starts_with(['.', 'e', 'E']) {
        if text[end..].starts_with('.') {
            end = digits(end + 1);
        }
        if text[end..].starts_with(['e', 'E']) {
            end += 1;
            end = digits(end + usize::from(text[end..].starts_with(['+', '-'])));
        }
        // The longest part that is a number. `_` does not count.
        let mut clean = String::new();
        let mut places = vec![];
        for (at, c) in text[..end].char_indices().filter(|(_, c)| *c != '_') {
            clean.push(c);
            places.push(at + 1);
        }
        let value = (1..=clean.len())
            .rev()
            .find_map(|n| Some((n, clean[..n].parse::<f64>().ok()?)));
        let Some((length, value)) = value else {
            return Err(Fault::error("bad floating point constant"));
        };
        let used = if length == clean.len() {
            end
        } else {
            places[length - 1]
        };
        if text[used..].starts_with('.') {
            return Err(Fault::error("bad floating point constant"));
        }
        return Ok(Literal {
            number: Float(value),
            base: None,
            used,
            warning: None,
        });
    }
    let found = digits_in(text, 10, true)?;
    if !text[found.used..].starts_with('#') {
        return Ok(found);
    }
    let base = found.number.integer() as u32;
    let start = found.used + 1;
    let digits = digits_in(&text[start..], base, true)?;
    Ok(Literal {
        base: Some(base).filter(|&base| base != 0),
        used: start + digits.used,
        warning: found.warning.or(digits.warning),
        ..digits
    })
}
fn operator(s: &str) -> Option<&'static str> {
    [
        "**=", "<<=", ">>=", "&&=", "||=", "^^=", "++", "--", "**", "<<", ">>", "==", "!=", "<=",
        ">=", "&&", "||", "^^", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "+", "-", "*", "/",
        "%", "&", "|", "^", "<", ">", "!", "~", "=", ",", "?",
    ]
    .into_iter()
    .find(|op| s.starts_with(op))
}
/// How tightly an operator binds, by zsh's order or with C_PRECEDENCES.
fn precedence(op: &str, c: bool) -> u8 {
    let (zsh, as_c) = match op {
        "," => (1, 1),
        "?" => (3, 3),
        "||" => (4, 4),
        "^^" => (4, 5),
        "&&" => (6, 6),
        "|" => (12, 7),
        "^" => (13, 8),
        "&" => (14, 9),
        "==" | "!=" => (7, 10),
        "<" | ">" | "<=" | ">=" => (8, 11),
        "<<" | ">>" => (15, 12),
        "+" | "-" => (9, 13),
        "*" | "/" | "%" => (10, 14),
        "**" => (11, 15),
        "++" | "--" => (17, 17),
        _ if op.ends_with('=') => (2, 2),
        _ => (0, 0),
    };
    if c { as_c } else { zsh }
}
/// What `[#16]` asks for.
#[derive(Clone, Copy)]
pub(super) struct OutputFormat {
    base: Option<u8>,
    prefix: bool,
    group: u32,
}
impl OutputFormat {
    pub(super) const PLAIN: Self = Self {
        base: None,
        prefix: true,
        group: 0,
    };

    /// Whether an integer is written as nothing but its decimal digits.
    fn plain(&self) -> bool {
        self.base.is_none() && self.group == 0
    }

    fn text(&self, shell: &Shell<'_>, n: Number) -> String {
        let base = self.base.map_or(10, u32::from);
        let n = if self.base.is_some() {
            Int(n.integer())
        } else {
            n
        };
        let (text, start, point, end) = match n {
            Int(i) => {
                let text = shell.integer_text(i, base, self.prefix);
                if self.group == 0 {
                    return text;
                }
                let plain = shell.integer_text(i, base, false);
                let end = text.len();
                let start = end - plain.trim_start_matches('-').len();
                (text, start, end, end)
            }
            Float(_) => {
                let text = n.text();
                if self.group == 0 || !n.float().is_finite() {
                    return text;
                }
                let start = usize::from(text.starts_with('-'));
                let end = text.find(['e', 'E']).unwrap_or(text.len());
                let point = text.find('.').unwrap_or(end);
                (text, start, point, end)
            }
        };
        let mut output = String::new();
        for (i, c) in text.char_indices() {
            if (start < i && i < point && (point - i).is_multiple_of(self.group as usize))
                || (point + 1 < i && i < end && (i - point - 1).is_multiple_of(self.group as usize))
            {
                output.push('_');
            }
            output.push(c);
        }
        output
    }
}
/// A parameter whose subscript has been worked out.
struct Slot {
    /// Its name with the subscript as a number or a key.
    target: String,
}

/// An entry of the stack, zsh's `struct mathvalue`.
struct Item<'a> {
    /// The parameter that can be assigned to, as written.
    place: Option<&'a str>,
    /// Known once the parameter has been read.
    slot: Option<Slot>,
    /// None until an operator reads the parameter.
    value: Option<Number>,
}

impl Item<'_> {
    fn number(value: Number) -> Self {
        Self {
            place: None,
            slot: None,
            value: Some(value),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Token<'a> {
    Number(Number),
    /// A parameter with its subscript.
    Name(&'a str),
    /// `#name`
    Code(&'a str),
    Function(&'a str),
    Open,
    Close,
    /// `-`, `+`, `!`, `~`, `++` and `--` in front of an operand.
    Before(&'static str),
    /// `++` and `--` behind one.
    After(&'static str),
    Binary(&'static str),
    Colon,
    End,
}

impl Token<'_> {
    /// How tightly it binds. Twice the precedence leaves room for `:`.
    fn strength(self, c: bool) -> u8 {
        match self {
            Self::Number(_) | Self::Name(_) | Self::Code(_) | Self::Function(_) | Self::Open => 40,
            Self::Before(_) | Self::After(_) => UNARY,
            Self::Binary(op) => 2 * precedence(op, c),
            Self::Colon => 5,
            Self::Close | Self::End => 0,
        }
    }
    /// Whether it stands behind an operand.
    fn follows(self) -> bool {
        matches!(
            self,
            Self::Close | Self::After(_) | Self::Binary(_) | Self::Colon | Self::End
        )
    }
    /// Whether an operand can stand behind it.
    fn leads(self) -> bool {
        matches!(
            self,
            Self::Open | Self::Before(_) | Self::Binary(_) | Self::Colon | Self::End
        )
    }
}

const UNARY: u8 = 34;
/// All of an expression, and an argument, which ends before a comma.
const WHOLE: u8 = 1;
const ARGUMENT: u8 = 3;

fn blank_start(text: &str) -> &str {
    text.trim_start_matches([' ', '\t'])
}

/// The length of a parameter's name at the start of a text. In a namespace
/// it is `.space.name`.
fn math_name(text: &str, spaces: bool, wide: bool) -> usize {
    let part = |from: usize| {
        let inside = |c: char| c == '_' || c.is_ascii_alphanumeric() || wide && c.is_alphanumeric();
        text[from..]
            .find(|c| !inside(c))
            .unwrap_or(text.len() - from)
    };
    if !spaces || !text.starts_with('.') {
        return part(0);
    }
    let end = 1 + part(1);
    let digit = |at: usize| text[at..].starts_with(|c: char| c.is_ascii_digit());
    if end == 1 || !text[end..].starts_with('.') || digit(end + 1) || part(end + 1) == 0 {
        return 0;
    }
    end + 1 + part(end + 1)
}

/// Works an expression out while it reads it, in the order of zsh's
/// mathparse: a parameter goes on the stack unread, and the operator that
/// takes it from there reads it, the right side before the left.
struct Machine<'a, 'b, 's> {
    rest: &'a str,
    shell: &'b mut Shell<'s>,
    c: bool,
    /// An operand is next.
    unary: bool,
    /// Above zero only the grammar counts.
    quiet: usize,
    token: Token<'a>,
    stack: Vec<Item<'a>>,
    depth: usize,
}

impl<'a> Machine<'a, '_, '_> {
    fn option(&self, option: crate::builtins::OptionId) -> bool {
        self.shell.options.contains_id(option)
    }

    /// A constant, which FORCE_FLOAT makes floating point.
    fn constant(&mut self) -> Result<Token<'a>> {
        let found = literal(self.rest, self.option(opt!("octalzeroes")))?;
        if let Some(warning) = found.warning {
            self.shell.forget(Fault::error(warning));
        }
        if found.base.is_some() {
            set_last_base(found.base);
        }
        self.rest = &self.rest[found.used..];
        Ok(Token::Number(self.forced(found.number)))
    }

    fn forced(&self, n: Number) -> Number {
        if self.option(opt!("forcefloat")) {
            Float(n.float())
        } else {
            n
        }
    }

    /// `[16]ff`, or None for an output format.
    fn bracket(&mut self) -> Result<Option<Token<'a>>> {
        let count = |text: &'a str| -> Result<(i64, &'a str)> {
            let found = digits_in(text, 10, false)?;
            Ok((found.number.integer(), &text[found.used..]))
        };
        let digit = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
        if digit(self.rest) {
            let (base, rest) = count(self.rest)?;
            let rest = rest
                .strip_prefix(']')
                .filter(|rest| digit(rest))
                .ok_or_else(|| Fault::error("bad base syntax"))?;
            set_last_base(Some(base as u32));
            let found = digits_in(rest, base as u32, false)?;
            self.rest = &rest[found.used..];
            return Ok(Some(Token::Number(found.number)));
        }
        let invalid = || Fault::error("bad output format specification");
        let mut format = self.shell.math_format;
        let mut rest = self.rest.strip_prefix('#').ok_or_else(invalid)?;
        let bare = rest.starts_with('#');
        rest = &rest[usize::from(bare)..];
        let mut wrong = None;
        if digit(rest) {
            let (base, tail) = count(rest)?;
            rest = tail;
            format.base = Some(base as u8);
            format.prefix = !bare;
            if !(2..=36).contains(&base) {
                wrong = Some(if bare { -base } else { base });
            }
        } else if !rest.starts_with('_') {
            return Err(invalid());
        }
        if let Some(tail) = rest.strip_prefix('_') {
            rest = tail;
            format.group = 3;
            if digit(rest) {
                let (group, tail) = count(rest)?;
                rest = tail;
                format.group = u32::try_from(group).unwrap_or(0);
            }
        }
        self.rest = rest.strip_prefix(']').ok_or_else(invalid)?;
        if let Some(base) = wrong {
            return Err(Fault::error(format!(
                "invalid base (must be 2 to 36 inclusive): {base}"
            )));
        }
        self.shell.math_format = format;
        Ok(None)
    }

    /// The code of the character after `##` or `#\`.
    fn character(&mut self, tail: &'a str) -> Result<Token<'a>> {
        let control = tail.starts_with('^') && tail.len() > 1;
        let tail = if control { &tail[1..] } else { tail };
        let (code, used) = if let Some(key) = tail.strip_prefix('\\') {
            let (code, used) = zeta_lex::heredoc::escaped_character(key, self.shell.encoding)
                .ok_or_else(|| bad("bad character after ##"))?;
            (code, used + 1)
        } else {
            let c = tail
                .chars()
                .next()
                .ok_or_else(|| bad("character missing after ##"))?;
            (u32::from(c), c.len_utf8())
        };
        self.rest = &tail[used..];
        let code = match (control, code) {
            (true, 0x3f) => 0x7f, // ^? is DEL
            (true, _) => code & 0x9f,
            _ => code,
        };
        Ok(Token::Number(Int(i64::from(code))))
    }

    /// zsh's zzlex.
    fn lex(&mut self) -> Result<Token<'a>> {
        loop {
            self.rest = self.rest.trim_start_matches([' ', '\t', '\n', '"']);
            let text = self.rest;
            let Some(first) = text.chars().next() else {
                return Ok(Token::End);
            };
            if first == '[' {
                self.rest = &text[1..];
                match self.bracket()? {
                    Some(number) => return Ok(number),
                    None => continue,
                }
            }
            if let Some(tail) = character_tail(text) {
                return self.character(tail);
            }
            let digit = |text: &str| {
                let text = text.strip_prefix('.').unwrap_or(text);
                text.starts_with(|c: char| c.is_ascii_digit())
            };
            if digit(text) {
                return self.constant();
            }
            if self.unary && first == '-' && digit(&text[1..]) {
                self.rest = &text[1..];
                let Token::Number(n) = self.constant()? else {
                    unreachable!("a constant is a number")
                };
                return Ok(Token::Number(negated(n)));
            }
            let sign = match first {
                '(' => Some(Token::Open),
                ')' => Some(Token::Close),
                ':' => Some(Token::Colon),
                '$' => {
                    let pid = self.shell.signal_pid(self.shell.shell_pid);
                    Some(Token::Number(Int(i64::from(pid))))
                }
                '?' if self.unary => Some(Token::Number(Int(i64::from(self.shell.last)))),
                _ => None,
            };
            if let Some(sign) = sign {
                self.rest = &text[1..];
                return Ok(sign);
            }
            if let Some(op) = operator(text) {
                self.rest = &text[op.len()..];
                return Ok(match op {
                    "!" | "~" => Token::Before(op),
                    "++" | "--" if !self.unary => Token::After(op),
                    "+" | "-" | "++" | "--" if self.unary => Token::Before(op),
                    _ => Token::Binary(op),
                });
            }
            return self.word(text);
        }
    }

    /// A parameter, a function or `#name`.
    fn word(&mut self, text: &'a str) -> Result<Token<'a>> {
        let code = text.starts_with('#');
        let text = &text[usize::from(code)..];
        let posix = self.option(opt!("posixidentifiers"));
        let mut end = math_name(
            text,
            !posix || self.shell.emulation == "ksh",
            !posix && self.option(opt!("multibyte")),
        );
        if end == 0 {
            if code {
                self.rest = text;
                let count = i64::try_from(self.shell.positional.len()).unwrap_or(i64::MAX);
                return Ok(Token::Number(Int(count)));
            }
            if text.starts_with('.') {
                return Err(Fault::error("bad floating point constant"));
            }
            // zsh has no token for it. What reads the expression reports it.
            return Ok(Token::End);
        }
        // Like zsh, reserve these names by emulation, independently of POSIX_IDENTIFIERS.
        if self.shell.emulation != "sh" {
            for (name, value) in [("nan", -f64::NAN), ("inf", f64::INFINITY)] {
                if text[..end].eq_ignore_ascii_case(name) {
                    self.rest = &text[end..];
                    return Ok(Token::Number(Float(value)));
                }
            }
        }
        let function = !code && text[end..].starts_with('(');
        if function || text[end..].starts_with('[') {
            end += enclosed(&text[end..]).0;
        }
        self.rest = &text[end..];
        let text = &text[..end];
        Ok(if function {
            Token::Function(text)
        } else if code {
            Token::Code(text)
        } else {
            Token::Name(text)
        })
    }

    /// The next token, which has to be an operand or an operator as the place
    /// demands.
    fn next(&mut self) -> Result<()> {
        let before = self.rest;
        self.token = self.lex()?;
        self.check(before)
    }

    fn check(&mut self, before: &str) -> Result<()> {
        if self.token.follows() == self.unary {
            let what = if self.unary { "operand" } else { "operator" };
            let multibyte = self.option(opt!("multibyte"));
            return Err(expected(what, before, multibyte));
        }
        self.unary = self.token.leads();
        Ok(())
    }

    /// zsh's mathparse: everything that binds at least as tightly as `min`.
    fn run(&mut self, min: u8) -> Result<()> {
        if self.depth > 100 {
            return Err(bad("expression nested too deeply"));
        }
        self.depth += 1;
        let result = self.run_level(min);
        self.depth -= 1;
        result
    }

    fn run_level(&mut self, min: u8) -> Result<()> {
        let before = self.rest;
        self.token = self.lex()?;
        if min == WHOLE && self.token == Token::End {
            return Ok(());
        }
        self.check(before)?;
        while self.token.strength(self.c) >= min {
            match self.token {
                Token::Number(n) => self.push(Item::number(n))?,
                Token::Name(name) => {
                    let value = (self.quiet > 0).then_some(Int(0));
                    self.push(Item {
                        place: Some(name),
                        slot: None,
                        value,
                    })?;
                }
                Token::Code(name) => {
                    let value = if self.quiet > 0 {
                        0
                    } else {
                        self.shell.character_code(name)?
                    };
                    self.push(Item {
                        place: Some(name),
                        ..Item::number(Int(value))
                    })?;
                }
                Token::Function(call) => {
                    let value = if self.quiet > 0 {
                        Int(0)
                    } else {
                        self.shell.call_from_text(call)?
                    };
                    self.push(Item {
                        place: Some(call),
                        ..Item::number(value)
                    })?;
                }
                Token::Open => {
                    self.run(WHOLE)?;
                    if self.token != Token::Close {
                        return Err(bad("')' expected"));
                    }
                }
                Token::Binary("?") => {
                    self.choose()?;
                    continue;
                }
                Token::Before(op) | Token::After(op) => {
                    // The token behind `i++` is read before `i` is changed.
                    let before = matches!(self.token, Token::Before(_));
                    self.run(UNARY)?;
                    self.single(op, before)?;
                    continue;
                }
                Token::Binary(op) => {
                    self.binary(op)?;
                    continue;
                }
                Token::Colon => {
                    self.run(Token::Colon.strength(self.c))?;
                    self.top()?;
                    return Err(bad("':' without '?'"));
                }
                Token::Close | Token::End => unreachable!("they bind nothing"),
            }
            self.next()?;
        }
        Ok(())
    }

    fn choose(&mut self) -> Result<()> {
        let test = self.top()?.truth();
        self.quiet += usize::from(!test);
        self.run(Token::Colon.strength(self.c) + 1)?;
        self.quiet -= usize::from(!test);
        if self.token != Token::Colon {
            return Err(bad("':' expected"));
        }
        self.quiet += usize::from(test);
        self.run(Token::Binary("?").strength(self.c))?;
        self.quiet -= usize::from(test);
        let no = self.pop()?.1;
        let yes = self.pop()?.1;
        self.pop()?;
        self.push(Item::number(if test { yes } else { no }))
    }

    fn binary(&mut self, op: &'static str) -> Result<()> {
        let quiet = self.quiet;
        if op.starts_with("&&") || op.starts_with("||") {
            // zsh looks at 32 bits here.
            let truth = self.top()?.integer() as i32 != 0;
            self.quiet += usize::from(truth == op.starts_with("||"));
        }
        let assigns = precedence(op, self.c) == 2;
        let strength = Token::Binary(op).strength(self.c);
        // `&&=` and `||=` are done from the left, unlike other assignments.
        let from_right = op == "**" || op == "," || assigns && !matches!(op, "&&=" | "||=");
        self.run(strength + u8::from(!from_right))?;
        self.quiet = quiet;
        let right = match self.pop() {
            Ok((_, right)) => right,
            Err(error) if op != "=" && self.left_has_subscript() => {
                self.shell.forget(error);
                self.stack.pop();
                Int(0)
            }
            Err(error) => return Err(error),
        };
        let (mut item, left) = if op == "=" {
            (self.stack.pop().expect("an operand"), Int(0))
        } else {
            self.pop()?
        };
        let result = if self.quiet > 0 {
            Int(0)
        } else {
            let op = if assigns && op != "=" {
                &op[..op.len() - 1]
            } else {
                op
            };
            left.binary(op, right)?
        };
        if !assigns || op == "^^=" {
            return self.push(Item::number(result));
        }
        let result = self.store(&item, result)?;
        item.slot = None;
        item.value = Some(result);
        self.push(item)
    }

    /// Whether a subscript is read next, behind the last entry.
    fn left_has_subscript(&mut self) -> bool {
        let at = self.stack.len() - 2;
        let item = &self.stack[at];
        match item.place {
            Some(place) if item.value.is_none() => self.shell.has_subscript(place),
            _ => false,
        }
    }

    /// An operator with one operand.
    fn single(&mut self, op: &str, before: bool) -> Result<()> {
        let n = self.top()?;
        let item = self.stack.pop().expect("an operand");
        let result = match op {
            "+" => n,
            "-" => negated(n),
            "!" => Int(i64::from(!n.truth())),
            "~" => Int(!n.integer()),
            _ => {
                let next = n.binary(&op[..1], Int(1))?;
                self.store(&item, next)?;
                if before { next } else { n }
            }
        };
        self.push(Item::number(result))
    }

    fn push(&mut self, item: Item<'a>) -> Result<()> {
        // zsh's STACKSZ
        if self.stack.len() == 100 {
            return Err(Fault::error("stack overflow"));
        }
        self.stack.push(item);
        Ok(())
    }

    /// The value of the last entry, read now if it was not before.
    fn top(&mut self) -> Result<Number> {
        let item = self.stack.last_mut().expect("an operand");
        if let Some(n) = item.value {
            return Ok(n);
        }
        let place = item.place.expect("an entry without a value has a place");
        let read = self.shell.read_place(place)?;
        let (slot, n) = match read {
            Some((slot, n)) => (Some(slot), n),
            None if self.option(opt!("nounset")) => {
                return Err(Fault::error(format!("{place}: parameter not set")));
            }
            None => (None, Int(0)),
        };
        let n = self.forced(n);
        let item = self.stack.last_mut().expect("an operand");
        item.slot = slot;
        item.value = Some(n);
        Ok(n)
    }

    fn pop(&mut self) -> Result<(Item<'a>, Number)> {
        let n = self.top()?;
        Ok((self.stack.pop().expect("an operand"), n))
    }

    /// zsh's setmathvar. Gives the value of the assignment.
    fn store(&mut self, item: &Item<'a>, n: Number) -> Result<Number> {
        let Some(place) = item.place else {
            return Err(bad("lvalue required"));
        };
        if self.quiet > 0 {
            return Ok(n);
        }
        match &item.slot {
            // The parameter was read, so it is the same place again.
            Some(slot) => {
                self.shell.write_place(&slot.target, n, true)?;
                Ok(n)
            }
            None => self.shell.set_place(place, n),
        }
    }
}

fn negated(n: Number) -> Number {
    match n {
        Float(f) => Float(-f),
        Int(i) => Int(i.wrapping_neg()),
    }
}

/// How far the bracket at the start of a text reaches, and whether it is
/// closed there.
fn enclosed(text: &str) -> (usize, bool) {
    let bytes = text.as_bytes();
    let close = if bytes[0] == b'[' { b']' } else { b')' };
    let (mut at, mut level) = (1, 1);
    while at < bytes.len() && level > 0 {
        if bytes[at] == bytes[0] {
            level += 1;
        } else if bytes[at] == close {
            level -= 1;
        } else if bytes[at] == b'\\' && at + 1 < bytes.len() {
            at += 1;
        }
        at += 1;
    }
    while !text.is_char_boundary(at) {
        at += 1;
    }
    (at, level == 0)
}

/// A name and its subscript, which is an error without its bracket.
fn place_parts(place: &str) -> (&str, Option<Result<&str>>) {
    let Some(at) = place.find('[') else {
        return (place, None);
    };
    let (end, closed) = enclosed(&place[at..]);
    let index = if closed && end > 2 && at + end == place.len() {
        Ok(&place[at + 1..place.len() - 1])
    } else {
        Err(Fault::error("invalid subscript"))
    };
    (&place[..at], Some(index))
}

impl Shell<'_> {
    fn math_text_value(&mut self, bytes: &[u8]) -> Result<Number> {
        match compiled::decimal(bytes) {
            Some(n) => Ok(Int(n)),
            None => self.math(&String::from_utf8_lossy(bytes)),
        }
    }

    /// Report an error and go on. zsh forgets an error when it begins to read
    /// the next subscript.
    pub(super) fn forget(&mut self, error: Fault) {
        let notice = Fault {
            ends_list: false,
            ..error
        };
        let line = self.line;
        self.math_notices.push((notice, line));
    }

    /// Print what `forget` was given. The command knows where to.
    #[inline]
    pub(super) fn math_notices(&mut self, fds: &Descriptors) {
        if !self.math_notices.is_empty() {
            self.print_math_notices(fds);
        }
    }

    #[cold]
    fn print_math_notices(&mut self, fds: &Descriptors) {
        for (notice, line) in std::mem::take(&mut self.math_notices) {
            self.report_at(notice, fds, line);
        }
    }

    /// Whether `place` has a subscript that zsh would read.
    fn has_subscript(&mut self, place: &str) -> bool {
        let (name, index) = place_parts(place);
        index.is_some() && self.get(name).is_some()
    }

    /// Look at a parameter without a copy of it, when it is an ordinary one.
    fn math_parameter<T>(&self, name: &str, look: impl Fn(&params::Parameter) -> T) -> T {
        match self.variables.get(name) {
            Some(p) if p.stands_alone() && own::plain_name(name) => look(p),
            _ => look(&self.current(name)),
        }
    }

    /// Read a parameter, zsh's getmathparam. None when it has no value; its
    /// subscript is then not worked out.
    fn read_place(&mut self, place: &str) -> Result<Option<(Slot, Number)>> {
        let (name, index) = place_parts(place);
        #[cfg(unix)]
        if name == "sysparams" {
            self.own_process_id();
        }
        let slot = |target: String| Slot { target };
        if index.is_none()
            && let Some(n) = self.math_parameter(name, |p| p.numeric_value)
        {
            return Ok(Some((slot(name.into()), n)));
        }
        let ksh = self.options.contains_id(opt!("ksharrays"));
        let fds = Descriptors::new();
        let simple = |index: &str| {
            !matches!(index, "@" | "*")
                && !subscript::has_flags(index)
                && params::subscript_range(index).is_none()
        };
        if let Some(Ok(index)) = index
            && simple(index)
            && own::plain_name(name)
            && self.variables.get(name).is_some_and(|p| {
                p.stands_alone() && matches!(p.data, Data::Array(_)) && p.numeric_value.is_none()
            })
        {
            let n = i64::from(self.flagless_integer(index, &fds)? as i32);
            let element = match self.variables.get(name).map(|p| &p.data) {
                Some(Data::Array(values)) => {
                    let zero = self.options.contains_id(opt!("kshzerosubscript"));
                    let at = match n {
                        0.. if ksh => n,
                        0 if !zero => i64::MAX,
                        0 => 0,
                        1.. => n - 1,
                        _ => n.saturating_add(values.len() as i64),
                    };
                    let value = usize::try_from(at).ok().and_then(|at| values.get(at));
                    value.cloned().unwrap_or_default()
                }
                // The index made a number of the array.
                _ => {
                    let number = self.math_parameter(name, |p| p.numeric_value);
                    let value = number.unwrap_or(Int(0));
                    return Ok(Some((slot(format!("{name}[{n}]")), value)));
                }
            };
            let value = self.math_text_value(&element)?;
            return Ok(Some((slot(format!("{name}[{n}]")), value)));
        }
        let data = self.get(name);
        self.autoload_result()?;
        let Some(data) = data else {
            return Ok(None);
        };
        let Some(index) = index else {
            let bytes = match data {
                Data::Array(values) if ksh => values.into_iter().next().unwrap_or_default(),
                Data::Association(table) if ksh => self.implicit_element(&table).scalar(),
                data => data.scalar(),
            };
            let n = self.math_text_value(&bytes)?;
            return Ok(Some((slot(name.into()), n)));
        };
        let index = index?;
        let mut target = place.to_owned();
        let value = if matches!(index, "@" | "*") {
            data
        } else if let Data::Association(map) = &data {
            if subscript::has_flags(index) {
                self.subscript(data, index, &fds)?.unwrap_or_default()
            } else {
                let key = self.flagless_key(index, &fds)?;
                // A key that would be read in another way is worked out again.
                let plain = |b: &u8| b.is_ascii_alphanumeric() || b"_.-+:/, ".contains(b);
                if !key.is_empty() && key.iter().all(plain) {
                    target = format!("{name}[{}]", String::from_utf8_lossy(&key));
                }
                Data::Scalar(map.get(&key).cloned().unwrap_or_default())
            }
        } else if simple(index) {
            let n = (self.flagless_integer(index, &fds)? as i32).to_string();
            target = format!("{name}[{n}]");
            // Working out the subscript may have changed the parameter.
            let data = self.get(name).unwrap_or_default();
            self.subscript(data, &n, &fds)?.unwrap_or_default()
        } else {
            let reach = self.reach(&data, index, subscript::Want::Default, &fds)?;
            target = format!("{name}[{}]", reach.text(ksh));
            let value = reach.read(&data).unwrap_or_default();
            if reach.is_number() {
                let found = self.math_text_value(&value.scalar())?;
                return Ok(Some((slot(target), found)));
            }
            value
        };
        let n = match self.math_parameter(name, |p| p.numeric_value) {
            Some(n) => n,
            None => self.math_text_value(&value.scalar())?,
        };
        Ok(Some((slot(target), n)))
    }

    /// Assign to a parameter that was not read before, zsh's setnparam. The
    /// result has the type of the parameter.
    fn set_place(&mut self, place: &str, n: Number) -> Result<Number> {
        self.write_place(place, n, false)?;
        let name = place.split('[').next().unwrap_or(place);
        Ok(match self.math_parameter(name, |p| p.number) {
            params::Numeric::None => n,
            params::Numeric::Integer(_) => Int(n.integer()),
            params::Numeric::Fixed(_) | params::Numeric::Scientific(_) => Float(n.float()),
        })
    }

    /// Put a number into a parameter. One that was `read` before keeps its
    /// type; an array that was not becomes a number.
    fn write_place(&mut self, place: &str, n: Number, read: bool) -> Result<()> {
        let whole = !place.contains('[');
        // zsh setnparam: an arithmetic assignment that creates the
        // parameter warns once it holds its value.
        let created = whole && self.creates_global(place);
        if whole && self.sets_nested(place) {
            let fds = self.math_fds.clone();
            self.warn_function(
                &format!("numeric parameter {place} set in enclosing scope"),
                &fds,
            );
        }
        let ksh = self.options.contains_id(opt!("ksharrays"));
        let kind = if whole { self.get(place) } else { None };
        let mut data = None;
        let renew = match kind {
            _ if !whole => false,
            None => !self.options.contains_id(opt!("posixidentifiers")),
            Some(Data::Association(_)) if read => {
                // zsh has no way to write a number to one.
                return if self.current(place).readonly {
                    Err(Fault::read_only(place))
                } else {
                    Ok(())
                };
            }
            Some(Data::Array(_)) if read && !ksh => {
                data = Some(vec![]);
                false
            }
            Some(Data::Array(_)) => !ksh && self.current(place).tied_to.is_none(),
            Some(Data::Association(_)) => {
                let p = self.current(place);
                !ksh && !p.live && p.database.is_none()
            }
            Some(Data::Scalar(_)) => false,
        };
        if renew {
            let mut p = self.current(place);
            if p.readonly {
                return Err(Fault::read_only(place));
            }
            p.data = Data::default();
            p.number = match n {
                Int(_) => params::Numeric::Integer(self.math_format.base.map_or(10, u32::from)),
                Float(_) => params::Numeric::Fixed(params::DEFAULT_FLOAT_PRECISION),
            };
            self.store_param(place, p, &Descriptors::new())?;
        }
        let base = place.split('[').next().unwrap_or(place);
        let typed = self.math_parameter(base, |p| p.number != params::Numeric::None);
        let text = if !typed {
            self.math_format.text(self, n)
        } else {
            n.exact_text()
        };
        let data = match data {
            Some(mut words) => {
                words.push(text.into_bytes());
                Data::Array(words)
            }
            None => Data::Scalar(text.into_bytes()),
        };
        self.assign_as(place, data, false, &Descriptors::new(), None)?;
        if created && self.get(place).is_some() {
            let fds = self.math_fds.clone();
            self.warn_create_global(place, &fds);
        }
        Ok(())
    }

    /// The code of the first character of a parameter, for `#name`.
    fn character_code(&mut self, place: &str) -> Result<i64> {
        let (name, index) = place_parts(place);
        let mut value = self.get(name).unwrap_or_default();
        if let Some(index) = index {
            value = self
                .subscript(value, index?, &Descriptors::new())?
                .unwrap_or_default();
        }
        let bytes = value.scalar();
        let first = bytes.first().copied().unwrap_or(0);
        let code = if self.options.contains_id(opt!("multibyte")) {
            bytes
                .utf8_chunks()
                .next()
                .and_then(|chunk| chunk.valid().chars().next())
                .map_or(u32::from(first), u32::from)
        } else {
            u32::from(first)
        };
        Ok(i64::from(code))
    }

    /// `name(arguments)` as written, zsh's callmathfunc.
    fn call_from_text(&mut self, call: &str) -> Result<Number> {
        let (name, inside) = call.split_once('(').expect("a call has a parenthesis");
        let mut rest = match inside.char_indices().next_back() {
            Some((last, _)) => &inside[..last],
            None => inside,
        };
        let own = self.math_functions.contains_key(name);
        if !own {
            let known = self.modules.resolve('f', name);
            self.autoload_result()?;
            if !known {
                return Err(Fault::error(format!("unknown function: {name}")));
            }
        }
        if self.takes_text(name) {
            let argument = crate::word::bytes(rest, self.encoding);
            return if own {
                self.call_math(name, &[argument], call)
            } else if name == "length" {
                // zsh/example math_length: the bytes of the argument's text.
                Ok(Int(argument.len() as i64))
            } else {
                self.rand48(rest.trim())
            };
        }
        rest = blank_start(rest);
        let mut arguments = vec![];
        while !rest.is_empty() {
            let (n, left, more) = self.math_level(rest, ARGUMENT)?;
            arguments.push(n);
            rest = left;
            if !more {
                break;
            }
        }
        leftover(rest)?;
        if !own {
            return self.math_function(name, &arguments, call);
        }
        let texts: Vec<_> = arguments.iter().map(|n| n.text().into_bytes()).collect();
        self.call_math(name, &texts, call)
    }

    /// One evaluation, zsh's mathevall: the value, what is left of the text
    /// and whether a comma ended it.
    fn math_level<'t>(&mut self, text: &'t str, min: u8) -> Result<(Number, &'t str, bool)> {
        // Each active user function suspends one evaluation. Its recursion is
        // bounded by FUNCNEST independently of recursive parameter values.
        if self.math_depth - self.math_calls >= MATH_LEVELS {
            return Err(recursion(text));
        }
        #[cfg(test)]
        EXPRESSION_PARSES.set(EXPRESSION_PARSES.get() + 1);
        let depth = self.math_depth;
        self.math_depth += 1;
        let c = self.options.contains_id(opt!("cprecedences"));
        let result = own_base(depth, || {
            let mut machine = Machine {
                rest: text,
                shell: self,
                c,
                unary: true,
                quiet: 0,
                token: Token::End,
                stack: vec![],
                depth: 0,
            };
            machine.run(min)?;
            if machine.token == Token::Close {
                return Err(bad("unexpected ')'"));
            }
            let n = if machine.stack.is_empty() {
                Int(0)
            } else {
                machine.top()?
            };
            Ok((n, machine.rest, machine.token == Token::Binary(",")))
        });
        self.math_depth -= 1;
        self.last_math = result.as_ref().map_or(Int(0), |found| found.0);
        result
    }
}

/// How deep values of parameters can name other parameters.
const MATH_LEVELS: usize = 48;

fn recursion(text: &str) -> Fault {
    Fault::error(format!("math recursion limit exceeded: {text}"))
}

/// What zsh's matheval says about text that no token could be made of.
fn leftover(rest: &str) -> Result<()> {
    match rest.chars().next() {
        Some(c) => Err(bad(&format!("invalid character: {c}"))),
        None => Ok(()),
    }
}
impl Shell<'_> {
    pub fn math_word(&mut self, expr: &str, fds: &Descriptors) -> Result<Number> {
        if let Some(result) = self.kept(expr, true) {
            return result;
        }
        self.expand_math(expr, fds)
    }

    pub(super) fn math_text(&mut self, expr: &str, fds: &Descriptors) -> Result<String> {
        let value = match self.kept(expr, true) {
            Some(result) => result?,
            None => self.expand_math(expr, fds)?,
        };
        Ok(self.math_format.text(self, value))
    }

    fn expand_math(&mut self, expr: &str, fds: &Descriptors) -> Result<Number> {
        match self.math_source(expr, fds)? {
            std::borrow::Cow::Borrowed(text) => self.parse_math(text),
            std::borrow::Cow::Owned(text) => self.math(&text),
        }
    }

    /// The text of an expression with its substitutions done.
    pub(super) fn math_source<'t>(
        &mut self,
        expr: &'t str,
        fds: &Descriptors,
    ) -> Result<std::borrow::Cow<'t, str>> {
        if !expr
            .bytes()
            .any(|b| matches!(b, b'$' | b'`' | b'"' | b'\'' | b'\\'))
        {
            return Ok(expr.into());
        }
        // Leading space keeps unary '~' in arithmetic context during substitution.
        let mut word = String::from(" ");
        // Preserve the alternate character prefix through quote removal.
        // A backslash after ## already belongs to the character itself.
        if expr.contains("#\\") {
            let mut rest = expr;
            while let Some(i) = rest.find(['#', '$', '`', '\\']) {
                word.push_str(&rest[..i]);
                rest = &rest[i..];
                if let Some(tail) = rest.strip_prefix(r"#\\") {
                    // Quote removal leaves a single backslash for the #\ prefix.
                    word.push_str(r"#\\");
                    rest = tail;
                } else if let Some(tail) = character_tail(rest) {
                    word.push_str("##");
                    rest = tail;
                } else {
                    let n = zeta_parse::word_part_end(rest, self.encoding)
                        .map_err(|e| Fault::error(e.message))?;
                    word.push_str(&rest[..n]);
                    rest = &rest[n..];
                }
            }
            word.push_str(rest);
        } else {
            word.push_str(expr);
        }
        let bytes = self
            .fields(&word, fds, crate::expansion::Mode::Arithmetic)?
            .into_iter()
            .map(|field| field.bytes)
            .collect::<Vec<_>>()
            .join(&b' ');
        let text = String::from_utf8_lossy(&bytes);
        Ok(text.strip_prefix(' ').unwrap_or(&text).to_owned().into())
    }
    /// Whether a math function takes its argument as text.
    fn takes_text(&self, name: &str) -> bool {
        self.math_functions.get(name).map_or_else(
            || match name {
                "rand48" => true,
                "length" => self.modules.available('f', "length"),
                _ => false,
            },
            |f| f.string,
        )
    }

    fn call_math(&mut self, name: &str, args: &[Vec<u8>], call: &str) -> Result<Number> {
        let func = &self.math_functions[name];
        if args.len() < func.min || func.max.is_some_and(|max| args.len() > max) {
            return Err(Fault::error(format!("wrong number of arguments: {call}")));
        }
        let handler = func.handler.clone();
        let fds = self.math_fds.clone();
        self.math_notices(&fds);
        self.math_calls += 1;
        self.eval_context.push("math".into());
        let result = self.call_function_as(&handler, name.as_bytes(), args, &fds);
        self.eval_context.pop();
        self.math_calls -= 1;
        result?;
        Ok(self.last_math)
    }
    pub fn math(&mut self, text: &str) -> Result<Number> {
        if let Some(value) = compiled::decimal(text.as_bytes()) {
            if self.math_depth == 0 {
                set_last_base(None);
                self.math_format = OutputFormat::PLAIN;
            }
            let number = if self.options.contains_id(opt!("forcefloat")) {
                Float(value as f64)
            } else {
                Int(value)
            };
            self.last_math = number;
            return Ok(number);
        }
        if let Some(result) = self.kept(text, false) {
            return result;
        }
        self.parse_math(text)
    }

    pub(super) fn compare_math(&mut self, left: &str, op: &str, right: &str) -> Result<bool> {
        // A failed evaluation leaves a zero result and stops further arithmetic.
        let (left, right, fault) = match self.math(left) {
            Ok(left) => match self.math(right) {
                Ok(right) => (left, right, None),
                Err(fault) => (left, Int(0), Some(fault)),
            },
            Err(fault) => (Int(0), Int(0), Some(fault)),
        };
        let value = left.binary(op, right)?.truth();
        match fault {
            Some(fault) => Err(Fault {
                condition_value: Some(value),
                ..fault
            }),
            None => Ok(value),
        }
    }

    /// The number in a subscript, which cannot be left out. zsh does not look
    /// at what stands behind it.
    pub(super) fn math_argument(&mut self, text: &str) -> Result<Number> {
        if text.is_empty() {
            return Err(bad("empty string"));
        }
        if compiled::decimal(text.as_bytes()).is_some() {
            return self.math(text);
        }
        if !text.contains(',')
            && let Some(result) = self.kept(text, false)
        {
            return result;
        }
        Ok(self.math_level(text, ARGUMENT)?.0)
    }

    fn parse_math(&mut self, text: &str) -> Result<Number> {
        if self.math_depth == 0 {
            self.math_format = OutputFormat::PLAIN;
        }
        let (number, rest, _) = self.math_level(text, WHOLE)?;
        leftover(rest)?;
        Ok(number)
    }
}

#[cfg(test)]
mod tests {
    use super::EXPRESSION_PARSES;
    use crate::tests::eval_at;

    #[test]
    fn integer_loop_skips_expression_parsing_for_decimal_values() {
        let dir = tempfile::tempdir().unwrap();
        let before = EXPRESSION_PARSES.get();
        let (status, out, err) = eval_at(
            "integer i=0 s=0; for ((i=1;i<=10;i++)); do ((s+=i)); done; print -r -- $s",
            dir.path(),
        );
        assert_eq!((status.last, out.as_str(), err.as_str()), (0, "55\n", ""));
        // The initializer, and the condition, the increment and the body twice:
        // once for the value and once for the tree that then serves them.
        assert_eq!(EXPRESSION_PARSES.get() - before, 7);
    }

    #[test]
    fn numeric_radix_literals() {
        let dir = tempfile::tempdir().unwrap();
        for base in 2..=36 {
            let digit = char::from_digit(base - 1, base).unwrap();
            let source = format!("print $(({base}#1{digit}))");
            let (_, out, err) = eval_at(&source, dir.path());
            assert_eq!(out, format!("{}\n", 2 * base - 1), "{source}: {err}");
            assert!(err.is_empty(), "{err}");
        }
    }

    #[test]
    fn numeric_invalid_bases() {
        let dir = tempfile::tempdir().unwrap();
        for expr in ["1#0", "37#1", "[#37] 1", "[##37] 1"] {
            let (_, out, err) = eval_at(&format!("print $(( {expr} ))"), dir.path());
            assert!(err.contains("invalid base"), "{expr}: {err}");
            assert!(out.is_empty(), "{expr}: {out}");
        }
    }

    #[test]
    fn numeric_output_bases_and_leading_zeroes() {
        let dir = tempfile::tempdir().unwrap();
        let line = "print $(( [#16] 255 )) $(( [##16] 255 )) $(( [#8] 63 )) $((077)) $((10#077))";
        let source = format!(
            "{line}; setopt cbases; {line}; setopt octalzeroes; {line}; unsetopt cbases; {line}"
        );
        let (_, out, err) = eval_at(&source, dir.path());
        assert_eq!(
            out,
            "16#FF FF 8#77 77 77\n0xFF FF 8#77 77 77\n0xFF FF 077 63 77\n16#FF FF 8#77 63 77\n",
            "{err}"
        );
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn numeric_float_precision_only_rounds_display() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "typeset -F 2 fixed=12.375; typeset -E 3 sci=0.012375; print $fixed $sci $((fixed*8)) $((sci*1000))",
            dir.path(),
        );
        assert_eq!(out, "12.38 1.24e-02 99. 12.375\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn numeric_integer_operations_wrap() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "print $((9223372036854775807+1)) $((2**63-1)) $((2**62*4)) $((2**64))",
            dir.path(),
        );
        assert_eq!(
            out, "-9223372036854775808 9223372036854775807 0 0\n",
            "{err}"
        );
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn numeric_negative_exponents() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "print $((2**-3)) $(((-2)**(-3))) $((4.0**-0.5))",
            dir.path(),
        );
        assert_eq!(out, "0.125 -0.125 0.5\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn sh_arithmetic_reads_and_updates_special_float_names() {
        let dir = tempfile::tempdir().unwrap();
        for (name, value) in [("inf", 17), ("NaN", -6), ("iNF", 31), ("nan", 0)] {
            let source = format!(
                "emulate sh; {name}={value}; echo $(({name})); echo $(({name} += 3)) ${name}"
            );
            let (_, out, err) = eval_at(&source, dir.path());
            let updated = value + 3;
            assert_eq!(
                out,
                format!("{value}\n{updated} {updated}\n"),
                "{source}: {err}"
            );
            assert!(err.is_empty(), "{err}");
        }
    }

    #[test]
    fn special_float_names_follow_emulation_independently_of_posix_identifiers() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "INF=23; nAn=9
             setopt posixidentifiers
             print $((INF)) $((nAn))
             emulate sh
             unsetopt posixidentifiers
             print $((INF)) $((nAn))",
            dir.path(),
        );
        assert_eq!(out, "Inf NaN\n23 9\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn bracket_arithmetic_elapsed_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "typeset -F SECONDS
             start=$SECONDS
             elapsed=$[ $SECONDS - $start ]
             [[ $elapsed -ge 0 && $elapsed -le $(( $SECONDS - $start )) ]] && print ok",
            dir.path(),
        );
        assert_eq!(out, "ok\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn bracket_arithmetic_subtracts_expanded_operands() {
        let dir = tempfile::tempdir().unwrap();
        for (end, start, expected) in [("4.125", "1.75", "2.375"), ("-2", "3", "-5")] {
            let source =
                format!("end={end}; start={start}; delta=$[ $end - $start ]; print $delta");
            let (_, out, err) = eval_at(&source, dir.path());
            assert_eq!(out, format!("{expected}\n"), "{err}");
            assert!(err.is_empty(), "{err}");
        }
    }

    #[test]
    fn bracket_arithmetic_respects_nesting_format_and_quotes() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"a=(3 7); i=1
               print -r -- "x$[ a[$[ ++i ]] + 2 ]y" $i $[ [#16] 31 ] '$[1+2]'"#,
            dir.path(),
        );
        assert_eq!(out, "x9y 2 16#1F $[1+2]\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn let_requires_an_expression() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at("let; print $?", dir.path());
        assert_eq!(out, "1\n");
        assert!(err.contains("not enough arguments"), "{err}");
    }

    #[test]
    fn arithmetic_let_radix_and_final_status() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "let 0; print $?; let 0 1; print $?; let 1 0; print $?; let 'x=16#fe+2' 'y=0xE-1'; print $? $((x)) $((y)); print $((010)); setopt octalzeroes; let 'x=010'; print $? $((x)) $((10#010))",
            dir.path(),
        );
        assert_eq!(out, "1\n0\n1\n0 256 13\n10\n0 8 10\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn arithmetic_character_codes() {
        let dir = tempfile::tempdir().unwrap();
        for (expr, expected) in [
            ("##a", 97),
            ("## ", 32),
            (r" ##A + ##\C-a + #foo + $#foo ", 117),
            (r"#\x", 120),
            (r"#\\x", 120),
            ("#foo", 48),
            ("##^A", 1),
            ("##^Z", 26),
            (r"##\M-Z+1", 219),
            (r"##\M-\C-b", 130),
            (r"##\x42+1", 67),
            (r"##\101+2", 67),
            ("##c", 99),
            (r"#\c", 99),
            (r"#\n", 110),
            (r"#\c + ${digits#\*}", 101),
            (r"#\\n", 110),
            (r"##\n", 10),
            ("##^A+2", 3),
            ("##^?", 127),
            (r"##\M-a", 225),
            (r"##\C-a", 1),
            ("##界+1", 30029),
            (r"#\界+1", 30029),
            ("#name+1", 128579),
            ("#empty", 0),
        ] {
            let source = format!(
                "LC_ALL=C.UTF-8; foo=000; name=🙂abc; empty=''; digits='*2'; print $(({expr}))"
            );
            let (_, out, err) = eval_at(&source, dir.path());
            assert_eq!(out, format!("{expected}\n"), "{expr}: {err}");
            assert!(err.is_empty(), "{expr}: {err}");
        }
    }

    #[test]
    fn parameter_code_reads_only_the_first_character() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r"LC_ALL=C.UTF-8; name=é$'\xff'; print $((#name)); unsetopt multibyte; print $((#name))",
            dir.path(),
        );
        assert_eq!(out, "233\n195\n", "{err}");
    }

    #[test]
    fn missing_arithmetic_character() {
        let dir = tempfile::tempdir().unwrap();
        for prefix in ["##", r"#\"] {
            let source = format!("expr='{prefix}'; print $((expr))");
            let (_, _, err) = eval_at(&source, dir.path());
            assert!(
                err.contains("bad math expression: character missing after ##"),
                "{prefix}: {err}"
            );
        }
    }

    #[test]
    fn small_math_answers_match_zsh() {
        use super::without_trees;

        let dir = tempfile::tempdir().unwrap();
        let both = |script: &str| {
            let a = eval_at(script, dir.path());
            let b = without_trees(|| eval_at(script, dir.path()));
            assert_eq!(
                (a.1.as_str(), a.2.as_str()),
                (b.1.as_str(), b.2.as_str()),
                "{script}"
            );
            a
        };

        // 1. Right side is evaluated before subscript side effect (both parser and compiled tree).
        let (_, out, err) =
            both("for k in 1 2 3; do a=(1 2 3); i=1; (( a[i++] += i )); print -r -- $a $i; done");
        assert_eq!(out, "2 2 3 2\n2 2 3 2\n2 2 3 2\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // Unchanged subscript update cases.
        let (_, out, err) =
            both("for k in 1 2 3; do a=(1 2 3); i=1; (( a[i++] += 10 )); print -r -- $a $i; done");
        assert_eq!(out, "11 2 3 2\n11 2 3 2\n11 2 3 2\n", "{err}");
        assert!(err.is_empty(), "{err}");

        let (_, out, err) =
            both("for k in 1 2 3; do a=(10 2 3); i=1; a[i++]+=5; print -r -- $a $i; done");
        assert_eq!(out, "105 2 3 2\n105 2 3 2\n105 2 3 2\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // 2. FORCE_FLOAT makes plain numbers floats too (both parser and compiled tree).
        let (_, out, err) = both(
            "setopt forcefloat; for k in 1 2 3; do print -r -- $(( 7/2 )) $(( 3 )) $(( 1e3 )); done",
        );
        assert_eq!(out, "3.5 3. 1000.\n3.5 3. 1000.\n3.5 3. 1000.\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // 3. FORCE_FLOAT in scalar assignment from arithmetic expansion.
        let (_, out, err) =
            both("setopt forcefloat; for k in 1 2 3; do x=$(( 4 )); print -r -- $x; done");
        assert_eq!(out, "4.\n4.\n4.\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // Unchanged: integer target truncates float result under FORCE_FLOAT.
        let (_, out, err) = both(
            "setopt forcefloat; for k in 1 2 3; do integer n=$(( 5/2 )); print -r -- $n; done",
        );
        assert_eq!(out, "2\n2\n2\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // A plain assignment and a substituted number go the same way.
        let (_, out, err) =
            both("for k in 1 2 3; do a=(7 8 9); i=1; (( a[i++] = i )); print -r -- $a $i; done");
        assert_eq!(out, "1 8 9 2\n1 8 9 2\n1 8 9 2\n", "{err}");
        let (_, out, err) =
            both("setopt forcefloat; j=4; for k in 1 2 3; do print -r -- $(( 0 , $j )); done");
        assert_eq!(out, "4.\n4.\n4.\n", "{err}");
        let (_, out, err) = both("a=(7 8 9); i=1; (( a[i++] )); print -r -- $i $(( a[i++] )) $i");
        assert_eq!(out, "2 8 3\n", "{err}");

        // The development suites C01arith and B08shift keep these two answers.
        for script in ["let '1/0'; print $?", "let '2+'; print $?"] {
            assert_eq!(eval_at(script, dir.path()).1, "2\n", "{script}");
        }
        let (_, _, err) = eval_at("a=(1 2); shift 5 a", dir.path());
        assert!(err.contains("shift count must be <= ${#a}"), "{err}");
    }

    #[test]
    fn more_math_answers_match_zsh() {
        use super::without_trees;

        let dir = tempfile::tempdir().unwrap();
        let both = |script: &str| {
            let a = eval_at(script, dir.path());
            let b = without_trees(|| eval_at(script, dir.path()));
            assert_eq!(
                (a.1.as_str(), a.2.as_str()),
                (b.1.as_str(), b.2.as_str()),
                "{script}"
            );
            a
        };

        // 1. Integer parameter keeps the base of the last constant assigned that had one.
        let (_, out, err) = eval_at("integer n; n=0x1f; print $n; n=5; print $n", dir.path());
        assert_eq!(out, "16#1F\n16#5\n", "{err}");
        assert!(err.is_empty(), "{err}");

        let (_, out, err) = both(
            "integer n; n=\"1+0x1f\"; print $n; print $(( 0x1f )); (( n = 0x1f )); print $n; typeset -p n",
        );
        assert_eq!(out, "16#20\n31\n16#1F\ntypeset -i16 n=31\n", "{err}");
        assert!(err.is_empty(), "{err}");

        let (_, out, err) = eval_at("setopt octalzeroes; integer n; n=010; print $n", dir.path());
        assert_eq!(out, "8#10\n", "{err}");
        assert!(err.is_empty(), "{err}");

        let (_, out, err) = eval_at("setopt cbases; integer n; n=0x1f; print $n", dir.path());
        assert_eq!(out, "0x1F\n", "{err}");
        assert!(err.is_empty(), "{err}");

        let (_, out, err) = eval_at(
            "integer x=2#101 y=16#ff; integer z=5; z=2#11; print $x $y $z; typeset -p x",
            dir.path(),
        );
        assert_eq!(out, "2#101 16#FF 2#11\ntypeset -i2 x=5\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // Explicit base with integer -i stays unchanged.
        let (_, out, err) = eval_at(
            "integer -i 16 h=10; h=2#11; print $h; typeset -p h",
            dir.path(),
        );
        assert_eq!(out, "16#3\ntypeset -i16 h=3\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // Compiled loop retains inferred base.
        let (_, out, err) = both(
            "integer n=0; for k in 1 2 3; do (( n = 0x1f )); done; print $n; (( n = 5 )); print $n",
        );
        assert_eq!(out, "16#1F\n16#5\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // 2. ^^= leaves the parameter unchanged; only its value counts.
        let (_, out, err) = both(
            "for k in 1 2 3; do i=2; (( i ^^= 1 )); print -r -- $i; (( i ^^= 0 )); print -r -- $i $(( i ^^= 3 )) $i; done",
        );
        assert_eq!(out, "2\n2 0 2\n2\n2 0 2\n2\n2 0 2\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // &&= and ||= stay unchanged.
        let (_, out, err) = both(
            "for k in 1 2 3; do i=2; (( i &&= 0 )); print -r -- $i; i=2; (( i ||= 0 )); print -r -- $i; i=0; (( i ||= 7 )); print -r -- $i; done",
        );
        assert_eq!(out, "0\n1\n1\n0\n1\n1\n0\n1\n1\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // 3. Unexpanded $ in math is an error; standalone $ is the shell PID; expanded $j still works.
        let (_, out, err) = eval_at("j=1; let '$j'; print $?", dir.path());
        // The status is that of the development suite C01arith.
        assert_eq!(out, "2\n", "{err}");
        assert!(
            err.contains("bad math expression: operator expected at `j'"),
            "{err}"
        );

        let (_, out, err) = eval_at("integer n; n='$j'; print $n", dir.path());
        assert!(
            err.contains("bad math expression: operator expected at `j'"),
            "{err}"
        );
        assert!(out.is_empty(), "{out}");

        let (_, out, err) = eval_at("j=1; print $(( $j ))", dir.path());
        assert_eq!(out, "1\n", "{err}");
        assert!(err.is_empty(), "{err}");

        let (_, out, err) = eval_at("j=1; (( $j )); print $?", dir.path());
        assert_eq!(out, "0\n", "{err}");
        assert!(err.is_empty(), "{err}");

        let (_, out, err) = eval_at("let 'p=$'; print $(( p == $$ ))", dir.path());
        assert_eq!(out, "1\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // 4. With forcefloat an unset name is a float too.
        let (_, out, err) = both(
            "setopt forcefloat; i=2; for k in 1 2 3; do print -r -- $(( nosuch )) $(( i , nosuch[k] )); done",
        );
        assert_eq!(out, "0. 0.\n0. 0.\n0. 0.\n", "{err}");
        assert!(err.is_empty(), "{err}");

        // 5. Operands are read when their operator is worked out (right before left).
        let (_, out, err) = both(
            "for k in 1 2 3; do a=(1 2 3 4); i=2; (( a[i++] = a[i++] - a[i] )); print -r -- $a $i; done",
        );
        assert_eq!(out, "1 2 0 4 4\n1 2 0 4 4\n1 2 0 4 4\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }
    #[test]
    fn an_integer_keeps_the_first_base_of_its_own_expression() {
        // Recorded from zsh 5.9.3, `zsh -f`.
        let script = r#"integer n; (( n = 0x1f )); print 1 $n; (( n = 5 )); print $n
integer m=3; (( m++ + 0x10 )); print 2 $m; (( m += 0x10 )); print $m; (( m++ )); print $m
integer k=3; (( k = 5, 0x10 )); print 3 $k; (( 0x10, k = 5 )); print $k
integer p=3; (( p += 1 + 0x10 )); print 4 $p; integer q=3; (( q *= 0x10 )); print $q; integer r=0x10; (( r++ )); print $r; (( r = 2#11 )); print $r; r=2#11; print $r; r=7; print $r
integer t=3; a=(1 2); a[1]=0x10; t=a[1]; print 5 $t; t=$(( 0x1f )); print $t; s=0x10; t=s; print $t; (( t = s )); print $t
integer u; read u <<<0x20; print 6 $u; for u in 0x5; do print $u; done; integer v; v+=0x10; print $v; typeset -i w=0x10; print $w; typeset -i w; print $w; integer w=8#7; print $w
integer x=3; f(){ local -i x=0x1f; print 7 $x }; f; print $x; integer y=1; : $(( y = 0x1f )); print $y; : ${y::=8#17}; print $y; typeset -i 10 z=0x1f; print $z; z=0x2f; print $z
integer aa=16#1f bb; bb=aa; print 8 $aa $bb; bb=$aa; print $bb; (( bb = aa )); print $bb; let bb=8#7; print $bb; integer cc=2; (( cc = 1 ? 0x10 : 8#7 )); print $cc; (( cc = 8#7 + 0x10 )); print $cc
integer dd; dd=0x10; dd=2#11; print 9 $dd; integer -i 8 ee=0x10; print $ee; ee=2#11; print $ee; integer ff; (( ff |= 0x3 )); print $ff; (( ff ^= 1 )); print $ff; (( ++ff )); print $ff; typeset -p ff
float gg=0x10; print 10 $gg; integer hh; hh=1.5; print $hh; hh='[#16] 31'; print $hh; (( hh = [#8] 31 )); print $hh; integer ii; ii="0x10 + (i2=3)"; print $ii $i2; ii='(jj=0x10)'; print $ii $jj; typeset -p jj"#;
        let expected = r#"1 16#1F
16#5
2 4
16#14
16#15
3 5
16#5
4 16#14
16#30
16#11
16#3
16#3
16#7
5 16
31
16
16
6 16#20
16#5
16#10
16#10
16#10
16#7
7 16#1F
3
16#1F
16#F
31
47
8 16#1F 31
16#1F
16#1F
16#7
8#20
8#27
9 16#3
8#20
8#3
16#3
16#2
16#3
typeset -i16 ff=3
10 1.600000000e+01
1
31
31
16#13 16#3
16#10 16#10
typeset -i16 jj=16
"#;
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(script, dir.path());
        assert_eq!(out, expected, "{err}");
        let (_, out, err) = super::without_trees(|| eval_at(script, dir.path()));
        assert_eq!(out, expected, "{err}");
    }
    #[test]
    fn a_kept_tree_takes_the_same_base_as_the_parser() {
        // Recorded from zsh 5.9.3, `zsh -f`.
        let script = r#"a=(1 2 3 4); for k in 1 2 3; do unset i n; integer i=1 n; (( 0x10 + a[++i] )); (( n = 1 ? 0x10 : 8#7 )); print -r -- $i $n; done"#;
        let expected = "2 8#20\n2 8#20\n2 8#20\n";
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(script, dir.path());
        assert_eq!(out, expected, "{err}");
        let (_, out, err) = super::without_trees(|| eval_at(script, dir.path()));
        assert_eq!(out, expected, "{err}");
    }

    #[test]
    fn float_text_matches_zsh() {
        use super::without_trees;

        // Direct unit cases for format_float, recorded from zsh 5.9.3.
        for (value, expected) in [
            (0.1, "0.10000000000000001"),
            (1.0 / 3.0, "0.33333333333333331"),
            (2.80, "2.7999999999999998"),
            (1.23456789, "1.2345678899999999"),
            (1e-10, "1e-10"),
            (1e-5, "1.0000000000000001e-05"),
            (1.5e-5, "1.5e-05"),
            (1e15, "1000000000000000."),
            (1e16, "10000000000000000."),
            (1e17, "1e+17"),
            (2.0 / 3.0 * 1e20, "6.6666666666666664e+19"),
            (1e300, "1.0000000000000001e+300"),
            (5e-324, "4.9406564584124654e-324"),
            (-0.0, "-0."),
            (0.0, "0."),
            (3.0, "3."),
            (0.5, "0.5"),
            (0.1 + 0.2, "0.30000000000000004"),
            (f64::INFINITY, "Inf"),
            (f64::NEG_INFINITY, "-Inf"),
            (f64::NAN, "NaN"),
            (-f64::NAN, "NaN"),
        ] {
            assert_eq!(super::format_float(value), expected, "{value:?}");
        }

        let dir = tempfile::tempdir().unwrap();
        let both = |script: &str, expected: &str| {
            let (_, out, err) = eval_at(script, dir.path());
            assert_eq!(out, expected, "{script}: {err}");
            assert!(err.is_empty(), "{script}: {err}");
            let (_, out, err) = without_trees(|| eval_at(script, dir.path()));
            assert_eq!(out, expected, "without_trees: {script}: {err}");
            assert!(err.is_empty(), "without_trees: {script}: {err}");
        };

        // Loop exercises both the parser (first iteration) and the kept tree (later iterations).
        for (expr, expected) in [
            ("$((0.1))", "0.10000000000000001"),
            ("$((1.0/3))", "0.33333333333333331"),
            ("$((2.80))", "2.7999999999999998"),
            ("$((1.23456789))", "1.2345678899999999"),
            ("$((1e-10))", "1e-10"),
            ("$((1e-5))", "1.0000000000000001e-05"),
            ("$((1.5e-5))", "1.5e-05"),
            ("$((1e15))", "1000000000000000."),
            ("$((1e16))", "10000000000000000."),
            ("$((1e17))", "1e+17"),
            ("$((2.0/3*1e20))", "6.6666666666666664e+19"),
            ("$((1e300))", "1.0000000000000001e+300"),
            ("$((5e-324))", "4.9406564584124654e-324"),
            ("$((-0.0))", "-0."),
            ("$((3.0))", "3."),
            ("$((0.5))", "0.5"),
            ("$((0.1+0.2))", "0.30000000000000004"),
            (r#""${$((0.7*3)):0:5}""#, "2.099"),
            ("$((1.0/0))", "Inf"),
            ("$((-1.0/0))", "-Inf"),
            ("$((0.0/0.0))", "NaN"),
            ("$(( [#16] 1.5 ))", "16#1"),
            ("$(( [#_] 1234567.5 ))", "1_234_567.5"),
        ] {
            let script = format!("for k in 1 2 3; do print -r -- {expr}; done");
            let expected = format!("{expected}\n{expected}\n{expected}\n");
            both(&script, &expected);
        }

        // Unchanged parameter formats and math-function arguments.
        both(
            "(( y=1e-10 )); print -r -- $y
             float f=0.1; typeset -E 3 e=0.1; typeset -F 2 g=0.1
             print -r -- $f $e $g
             show() { print -r -- $1; (( 1 )) }; functions -M show 1 1
             for k in 1 2 3; do (( show(0.1) )); done",
            "0.0000000001\n1.000000000e-01 1.00e-01 0.10\n0.10000000000000001\n0.10000000000000001\n0.10000000000000001\n",
        );
    }
}
