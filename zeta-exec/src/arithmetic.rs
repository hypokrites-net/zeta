// Expression types and the default precedence follow zsh Src/math.c.
// Paul Falstad's zsh notice applies. See LICENSE.md.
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

fn set_last_base(base: Option<u32>) {
    LAST_BASE.set(base);
}

impl Number {
    pub fn integer(self) -> i64 {
        match self {
            Int(i) => i,
            Float(f) => f as i64,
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
            Float(f) if f == f64::INFINITY => "Inf".into(),
            Float(f) if f == f64::NEG_INFINITY => "-Inf".into(),
            Float(f) if f.is_finite() && f.fract() == 0.0 => format!("{f}."),
            Float(f) => f.to_string(),
        }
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
            "&&" => Int((self.truth() && rhs.truth()) as i64),
            "||" => Int((self.truth() || rhs.truth()) as i64),
            "^^" => Int((self.truth() ^ rhs.truth()) as i64),
            "," | "=" => rhs,
            _ => return Err(bad("unknown operator")),
        })
    }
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
fn expected(what: &str, text: &str, multibyte: bool) -> Fault {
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
/// The length of the floating point number that `text` starts with.
fn float_length(text: &str) -> usize {
    let digits = |from: usize| text[from..].bytes().take_while(u8::is_ascii_digit).count();
    let mut end = digits(0);
    if text[end..].starts_with('.') {
        end += 1 + digits(end + 1);
    }
    if text[end..].starts_with(['e', 'E']) {
        let sign = usize::from(text[end + 1..].starts_with(['+', '-']));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    end
}
// A character the zsh math lexer has no token for ends the expression
// there; matheval reports the leftover as an invalid character.
fn invalid_character(text: &str) -> Option<Fault> {
    let mut chars = text.chars();
    let c = chars.next()?;
    let lexed = c.is_alphanumeric()
        || c.is_whitespace()
        || "_+-*/%<>=!&|^~?:,()[]#$\"".contains(c)
        || c == '.' && chars.next().is_some_and(|d| d.is_ascii_digit());
    (!lexed).then(|| bad(&format!("invalid character: {c}")))
}
fn constant(text: &str, rest: &str, octal: bool, multibyte: bool) -> Result<(Number, Option<u32>)> {
    let text = text.replace('_', "");
    let mut negative = false;
    let (base, digits, explicit_base) = if let Some((radix, digits)) = text.split_once('#') {
        // 10#-001 is one negative value. The sign is part of the radix form,
        // not a subtraction from an empty digit string.
        let digits = if let Some(digits) = digits.strip_prefix('-') {
            negative = true;
            digits
        } else {
            digits.strip_prefix('+').unwrap_or(digits)
        };
        let radix = radix.parse::<u32>().map_err(|_| bad("invalid base"))?;
        (radix, digits, Some(radix))
    } else if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        (16, digits, Some(16))
    } else if let Some(digits) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B")) {
        (2, digits, Some(2))
    } else if text.contains(['.', 'e', 'E']) {
        let end = float_length(&text);
        if end > 0 && end < text.len() {
            let left = format!("{}{rest}", &text[end..]);
            return Err(expected("operator", &left, multibyte));
        }
        return text
            .parse()
            .map(|f| (Float(f), None))
            .map_err(|_| bad("invalid floating point constant"));
    } else if octal && text.len() > 1 && text.starts_with('0') {
        (8, text.as_str(), Some(8))
    } else {
        (10, text.as_str(), None)
    };
    if !(2..=36).contains(&base) {
        return Err(Fault::error(format!(
            "invalid base (must be 2 to 36 inclusive): {base}"
        )));
    }
    if let Some((i, _)) = digits.char_indices().find(|(_, c)| !c.is_digit(base)) {
        let left = format!("{}{rest}", &digits[i..]);
        return Err(expected("operator", &left, multibyte));
    }
    u64::from_str_radix(digits, base)
        .map(|n| {
            let n = n as i64;
            (
                Int(if negative { n.wrapping_neg() } else { n }),
                explicit_base,
            )
        })
        .map_err(|_| bad("invalid integer constant"))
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
fn precedence(op: &str, c: bool) -> u8 {
    match op {
        "," => 1,
        "?" => 3,
        "||" => 4,
        "^^" => {
            if c {
                5
            } else {
                4
            }
        }
        "&&" => 6,
        "==" | "!=" => 7,
        "<" | ">" | "<=" | ">=" => 8,
        "+" | "-" => {
            if c {
                13
            } else {
                9
            }
        }
        "*" | "/" | "%" => {
            if c {
                14
            } else {
                10
            }
        }
        "**" => {
            if c {
                15
            } else {
                11
            }
        }
        "|" => {
            if c {
                9
            } else {
                12
            }
        }
        "^" => {
            if c {
                10
            } else {
                13
            }
        }
        "&" => {
            if c {
                11
            } else {
                14
            }
        }
        "<<" | ">>" => {
            if c {
                12
            } else {
                15
            }
        }
        "++" | "--" => 17,
        _ if op.ends_with('=') => 2,
        _ => 0,
    }
}
enum Operand<'a> {
    Variable(std::borrow::Cow<'a, str>),
    Number(Number),
}
#[derive(Clone, Copy)]
struct OutputFormat {
    base: Option<u32>,
    prefix: bool,
    group: usize,
}
impl Default for OutputFormat {
    fn default() -> Self {
        Self {
            base: None,
            prefix: true,
            group: 0,
        }
    }
}
impl OutputFormat {
    fn update(&mut self, spec: &str) -> Result<()> {
        let digits = spec.strip_prefix('#').unwrap_or(spec);
        let (base, spacing) = digits
            .split_once('_')
            .map_or((digits, None), |(a, b)| (a, Some(b)));
        let invalid = || bad("bad output format specification");
        if !base.is_empty() {
            let radix = base.parse().map_err(|_| invalid())?;
            self.base = Some(radix);
            self.prefix = !spec.starts_with('#');
            if !(2..=36).contains(&radix) {
                return Err(Fault::error(format!(
                    "invalid base (must be 2 to 36 inclusive): {}",
                    radix
                )));
            }
        } else if spacing.is_none() {
            return Err(invalid());
        }
        if let Some(spacing) = spacing {
            self.group = if spacing.is_empty() {
                3
            } else {
                spacing.parse().map_err(|_| invalid())?
            };
        }
        Ok(())
    }

    fn text(&self, shell: &Shell<'_>, n: Number) -> String {
        let base = self.base.unwrap_or(10);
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
            if (start < i && i < point && (point - i).is_multiple_of(self.group))
                || (point + 1 < i && i < end && (i - point - 1).is_multiple_of(self.group))
            {
                output.push('_');
            }
            output.push(c);
        }
        output
    }
}
struct Parser<'a, 'b, 's> {
    rest: &'a str,
    shell: &'b mut Shell<'s>,
    c: bool,
    format: OutputFormat,
}
impl<'a> Parser<'a, '_, '_> {
    /// The error for a `:` that no `?` opened. Its right side is read first.
    fn stray_colon(&mut self, depth: usize) -> Fault {
        while let Some(right) = self.rest.strip_prefix(':') {
            self.rest = right;
            if let Err(error) = self.expr(1, false, depth + 1) {
                return error;
            }
            self.rest = skip(self.rest);
        }
        bad("':' without '?'")
    }
    /// Resolve an unflagged array subscript expression now.
    fn resolve(&mut self, v: Operand<'a>, active: bool) -> Result<Operand<'a>> {
        let Operand::Variable(ref name) = v else {
            return Ok(v);
        };
        if active
            && let Some((base, index)) = name.split_once('[')
            && !subscript::has_flags(index)
            && params::subscript_range(index).is_none()
            && params::index_expression(index).1.is_none()
            && !matches!(self.shell.get(base), Some(Data::Association(_)))
        {
            let index = &index[..index.len() - 1];
            let index = self.shell.math_argument(index)?.integer();
            return Ok(Operand::Variable(format!("{base}[{index}]").into()));
        }
        Ok(v)
    }
    fn value(&mut self, v: &Operand<'a>, active: bool) -> Result<Number> {
        if !active {
            return Ok(Int(0));
        }
        match v {
            Operand::Number(n) => Ok(*n),
            Operand::Variable(name) => {
                let (name, index) = name
                    .split_once('[')
                    .map_or((name.as_ref(), None), |(n, i)| (n, i.strip_suffix(']')));
                // A number has no parts here. Only a search looks into it.
                if let Some(n) = self.shell.current(name).numeric_value
                    && !index.is_some_and(subscript::yields_number)
                {
                    return Ok(n);
                }
                let parameter = self.shell.get(name);
                self.shell.autoload_result()?;
                if parameter.is_none() && self.shell.options.contains_id(opt!("nounset")) {
                    return Err(Fault::error(format!("{name}: parameter not set")));
                }
                let mut value = parameter.unwrap_or_default();
                if let Some(sub) = index {
                    value = self
                        .shell
                        .subscript(value, sub, &Descriptors::new())?
                        .unwrap_or_default();
                } else if self.shell.options.contains_id(opt!("ksharrays")) {
                    value = match value {
                        Data::Array(items) => {
                            Data::Scalar(items.into_iter().next().unwrap_or_default())
                        }
                        Data::Association(table) => self.shell.implicit_element(&table),
                        scalar => scalar,
                    };
                }
                let bytes = value.scalar();
                self.shell.math(&String::from_utf8_lossy(&bytes))
            }
        }
    }
    fn set(&mut self, v: &Operand<'a>, n: Number, active: bool) -> Result<Number> {
        let Operand::Variable(name) = v else {
            return Err(bad("lvalue required"));
        };
        if active {
            // zsh setnparam: an arithmetic assignment that creates the
            // parameter warns once it holds its value.
            let created = !name.contains('[') && self.shell.creates_global(name);
            if !name.contains('[') && self.shell.sets_nested(name) {
                let fds = self.shell.math_fds.clone();
                self.shell.warn_function(
                    &format!("numeric parameter {name} set in enclosing scope"),
                    &fds,
                );
            }
            if !name.contains('[')
                && match self.shell.get(name) {
                    None => !self.shell.options.contains_id(opt!("posixidentifiers")),
                    Some(Data::Array(_)) => {
                        !self.shell.options.contains_id(opt!("ksharrays"))
                            && self.shell.current(name).tied_to.is_none()
                    }
                    _ => false,
                }
            {
                let mut p = self.shell.current(name);
                if p.readonly {
                    return Err(Fault::read_only(name));
                }
                p.data = Data::default();
                p.number = match n {
                    Int(_) => params::Numeric::Integer(self.format.base.unwrap_or(10)),
                    Float(_) => params::Numeric::Fixed(params::DEFAULT_FLOAT_PRECISION),
                };
                self.shell.store_param(name, p, &Descriptors::new())?;
            }
            let text = match n {
                Int(i) if matches!(self.shell.current(name).number, params::Numeric::None) => {
                    self.format.text(self.shell, Int(i))
                }
                _ => n.text(),
            };
            self.shell.assign_as(
                name,
                Data::Scalar(text.into_bytes()),
                false,
                &Descriptors::new(),
                None,
            )?;
            if created && self.shell.get(name).is_some() {
                let fds = self.shell.math_fds.clone();
                self.shell.warn_create_global(name, &fds);
            }
            if matches!(self.shell.current(name).number, params::Numeric::Integer(_)) {
                return Ok(Int(n.integer()));
            }
        }
        Ok(n)
    }
    fn multibyte(&self) -> bool {
        self.shell.options.contains_id(opt!("multibyte"))
    }

    fn expr(&mut self, min: u8, active: bool, depth: usize) -> Result<Operand<'a>> {
        if depth > 100 {
            return Err(bad("expression nested too deeply"));
        }
        self.rest = skip(self.rest);
        while let Some(tail) = self.rest.strip_prefix("[#") {
            let (spec, rest) = tail
                .split_once(']')
                .ok_or_else(|| bad("bad output format specification"))?;
            self.format.update(spec)?;
            self.rest = skip(rest);
        }
        let mut lhs = if let Some(tail) = character_tail(self.rest) {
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
            Operand::Number(Int(i64::from(code)))
        } else if let Some(tail) = self.rest.strip_prefix('#') {
            let n = tail
                .find(|c: char| !(c == '_' || c.is_alphanumeric()))
                .unwrap_or(tail.len());
            if n == 0 {
                return Err(bad("parameter name expected"));
            }
            self.rest = &tail[n..];
            let bytes = if active {
                self.shell.get(&tail[..n]).unwrap_or_default().scalar()
            } else {
                vec![]
            };
            let first = bytes.first().copied().unwrap_or(0);
            let code = if self.shell.options.contains_id(opt!("multibyte")) {
                bytes
                    .utf8_chunks()
                    .next()
                    .and_then(|chunk| chunk.valid().chars().next())
                    .map_or(u32::from(first), u32::from)
            } else {
                u32::from(first)
            };
            Operand::Number(Int(i64::from(code)))
        } else if let Some(tail) = self.rest.strip_prefix('(') {
            if skip(tail).is_empty() {
                return Err(bad("')' expected"));
            }
            self.rest = tail;
            let n = self.expr(1, active, depth + 1)?;
            self.rest = skip(self.rest);
            if self.rest.starts_with(':') {
                return Err(self.stray_colon(depth));
            }
            if self
                .rest
                .starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '(' | '.' | '#'))
            {
                let multibyte = self.shell.options.contains_id(opt!("multibyte"));
                return Err(expected("operator", self.rest, multibyte));
            }
            self.rest = self
                .rest
                .strip_prefix(')')
                .ok_or_else(|| bad("')' expected"))?;
            n
        } else if let Some(tail) = self.rest.strip_prefix('?') {
            // In operand position, zsh reads ? as the previous shell status.
            self.rest = tail;
            Operand::Number(Int(i64::from(self.shell.last)))
        } else if let Some(op @ ("++" | "--" | "!" | "~" | "+" | "-")) = operator(self.rest) {
            self.rest = &self.rest[op.len()..];
            let v = self.expr(16, active, depth + 1)?;
            let v = self.resolve(v, active)?;
            let n = self.value(&v, active)?;
            Operand::Number(match op {
                "+" => n,
                "-" => match n {
                    Float(f) => Float(-f),
                    Int(i) => Int(i.wrapping_neg()),
                },
                "!" => Int(!n.truth() as i64),
                "~" => Int(!n.integer()),
                _ => self.set(
                    &v,
                    n.binary(if op == "++" { "+" } else { "-" }, Int(1))?,
                    active,
                )?,
            })
        } else if let Some(tail) = self.rest.strip_prefix('$') {
            self.rest = tail;
            let pid = self.shell.signal_pid(self.shell.shell_pid);
            Operand::Number(Int(i64::from(pid)))
        } else {
            let text = self.rest;
            let variable = text.starts_with(|c: char| c == '_' || c.is_alphabetic());
            // In hexadecimal and base# literals E is a digit, not an exponent.
            let mut decimal = !text.starts_with("0x") && !text.starts_with("0X");
            let mut end = 0;
            for (i, c) in text.char_indices() {
                if c == '#' {
                    decimal = false;
                }
                if !(c.is_alphanumeric()
                    || c == '_'
                    || !variable
                        && (matches!(c, '.' | '#')
                            || matches!(c, '+' | '-')
                                && (text[..i].ends_with('#')
                                    || decimal && text[..i].ends_with(['e', 'E']))))
                {
                    break;
                }
                end = i + c.len_utf8();
            }
            if end == 0 {
                return Err(expected("operand", text, self.multibyte()));
            }
            // Like zsh, reserve these names by emulation, independently of POSIX_IDENTIFIERS.
            let special_floats = self.shell.emulation != "sh";
            let infinity = special_floats && text[..end].eq_ignore_ascii_case("inf");
            if infinity && text[end..].starts_with('[') {
                return Err(Fault::error("bad base syntax"));
            }
            if variable && text[end..].starts_with('[') {
                end += crate::expansion::subscript_end(&text[end..], self.shell.encoding)?;
            }
            self.rest = &text[end..];
            if infinity {
                Operand::Number(Float(f64::INFINITY))
            } else if special_floats && text[..end].eq_ignore_ascii_case("nan") {
                Operand::Number(Float(f64::NAN))
            } else if variable && self.rest.starts_with('(') && self.shell.takes_text(&text[..end])
            {
                let len = crate::expansion::balanced(self.rest, '(', ')')?;
                let arg = crate::word::bytes(&self.rest[1..len - 1], self.shell.encoding);
                self.rest = &self.rest[len..];
                Operand::Number(if !active {
                    Int(0)
                } else if self.shell.math_functions.contains_key(&text[..end]) {
                    self.shell
                        .call_math(&text[..end], &[arg], &text[..end + len])?
                } else if &text[..end] == "length" {
                    // zsh/example math_length: the bytes of the argument's text.
                    self.shell.modules.resolve('f', "length");
                    Int(arg.len() as i64)
                } else {
                    self.shell.rand48(text[end + 1..end + len - 1].trim())?
                })
            } else if variable && self.rest.starts_with('(') {
                self.rest = &self.rest[1..];
                let mut args = vec![];
                if !skip(self.rest).starts_with(')') {
                    loop {
                        let arg = self.expr(2, active, depth + 1)?;
                        let arg = self.resolve(arg, active)?;
                        args.push(self.value(&arg, active)?);
                        let Some(tail) = skip(self.rest).strip_prefix(',') else {
                            break;
                        };
                        self.rest = tail;
                    }
                }
                self.rest = skip(self.rest)
                    .strip_prefix(')')
                    .ok_or_else(|| bad("')' expected"))?;
                Operand::Number(if active {
                    if self.shell.math_functions.contains_key(&text[..end]) {
                        let values = args
                            .into_iter()
                            .map(|n| n.text().into_bytes())
                            .collect::<Vec<_>>();
                        self.shell.call_math(
                            &text[..end],
                            &values,
                            &text[..text.len() - self.rest.len()],
                        )?
                    } else {
                        self.shell.math_function(
                            &text[..end],
                            &args,
                            &text[..text.len() - self.rest.len()],
                        )?
                    }
                } else {
                    Int(0)
                })
            } else if variable {
                let name = &text[..end];
                if active && name.ends_with("[]") {
                    return Err(Fault::error("invalid subscript"));
                }
                Operand::Variable(name.into())
            } else {
                let (number, base) = constant(
                    &text[..end],
                    self.rest,
                    self.shell.options.contains_id(opt!("octalzeroes")),
                    self.multibyte(),
                )?;
                if base.is_some() {
                    set_last_base(base);
                }
                Operand::Number(if self.shell.options.contains_id(opt!("forcefloat")) {
                    Float(number.float())
                } else {
                    number
                })
            }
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
            let defer = !matches!(op, "++" | "--" | "?" | "&&" | "||" | "&&=" | "||=" | ",");
            let left = if defer {
                Int(0)
            } else {
                lhs = self.resolve(lhs, active)?;
                self.value(&lhs, active)?
            };
            if matches!(op, "++" | "--") {
                // zsh looks at the next token before it stores the value.
                self.rest = skip(self.rest);
                if self
                    .rest
                    .starts_with(|c: char| c == '_' || c == '(' || c.is_alphanumeric())
                {
                    return Err(expected("operator", self.rest, self.multibyte()));
                }
                self.set(
                    &lhs,
                    left.binary(if op == "++" { "+" } else { "-" }, Int(1))?,
                    active,
                )?;
                lhs = Operand::Number(left);
                continue;
            }
            if op == "?" {
                let yes = self.expr(1, active && left.truth(), depth + 1)?;
                let rest = skip(self.rest);
                self.rest = rest.strip_prefix(':').ok_or_else(|| {
                    // An operand cannot follow the one before it.
                    if rest.starts_with(|c: char| c == '_' || c == '(' || c.is_alphanumeric()) {
                        expected("operator", rest, self.multibyte())
                    } else {
                        bad("':' expected")
                    }
                })?;
                let no = self.expr(p, active && !left.truth(), depth + 1)?;
                let chosen = if left.truth() { yes } else { no };
                let chosen = self.resolve(chosen, active)?;
                lhs = Operand::Number(self.value(&chosen, active)?);
                continue;
            }
            let evaluate = active
                && !(op.starts_with("&&") && !left.truth() || op.starts_with("||") && left.truth());
            let right = self.expr(
                if p == 2 || op == "**" { p } else { p + 1 },
                evaluate,
                depth + 1,
            )?;
            let right = self.resolve(right, evaluate)?;
            let rhs = self.value(&right, evaluate)?;
            let left = if defer && op != "=" {
                lhs = self.resolve(lhs, active)?;
                self.value(&lhs, active)?
            } else {
                if defer {
                    lhs = self.resolve(lhs, active)?;
                }
                left
            };
            let (left, rhs) = if self.shell.options.contains_id(opt!("forcefloat"))
                && matches!(op, "+" | "-" | "*" | "/" | "%" | "**")
            {
                (Float(left.float()), Float(rhs.float()))
            } else {
                (left, rhs)
            };
            let result = if !active {
                Int(0)
            } else if op == "^^=" {
                if !matches!(lhs, Operand::Variable(_)) {
                    return Err(bad("lvalue required"));
                }
                left.binary("^^", rhs)?
            } else if p == 2 {
                let n = if op == "=" {
                    rhs
                } else {
                    left.binary(&op[..op.len() - 1], rhs)?
                };
                self.set(&lhs, n, true)?
            } else {
                left.binary(op, rhs)?
            };
            lhs = Operand::Number(result);
        }
        Ok(lhs)
    }
}
impl Shell<'_> {
    pub fn math_word(&mut self, expr: &str, fds: &Descriptors) -> Result<Number> {
        if let Some(result) = self.kept(expr, true) {
            return result;
        }
        self.expand_math(expr, fds).map(|(value, _)| value)
    }

    pub(super) fn math_text(&mut self, expr: &str, fds: &Descriptors) -> Result<String> {
        let (value, format) = match self.kept(expr, true) {
            Some(result) => (result?, OutputFormat::default()),
            None => self.expand_math(expr, fds)?,
        };
        Ok(format.text(self, value))
    }

    fn expand_math(&mut self, expr: &str, fds: &Descriptors) -> Result<(Number, OutputFormat)> {
        let text = self.math_source(expr, fds)?;
        self.math_output(&text)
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
        self.math_calls += 1;
        self.eval_context.push("math".into());
        let result = self.call_function_as(&handler, name.as_bytes(), args, &fds);
        self.eval_context.pop();
        self.math_calls -= 1;
        result?;
        Ok(self.last_math)
    }
    pub fn math(&mut self, text: &str) -> Result<Number> {
        self.math_output(text).map(|(value, _)| value)
    }

    /// The number in a subscript, which cannot be left out.
    pub(super) fn math_argument(&mut self, text: &str) -> Result<Number> {
        let operand = skip(text);
        let multibyte = self.options.contains_id(opt!("multibyte"));
        if text.is_empty() {
            return Err(bad("empty string"));
        }
        if operand.starts_with(['\'', '\\', '`']) {
            return Err(expected("operand", operand, multibyte));
        }
        if operand.is_empty() {
            let quotes = text.trim_start_matches(char::is_whitespace);
            return Err(if quotes.is_empty() {
                bad("operand expected at end of string")
            } else {
                expected("operand", quotes, multibyte)
            });
        }
        self.math(text)
    }

    fn math_output(&mut self, text: &str) -> Result<(Number, OutputFormat)> {
        if let Some(value) = compiled::decimal(text.as_bytes()) {
            if self.math_depth == 0 {
                set_last_base(None);
            }
            let number = if self.options.contains_id(opt!("forcefloat")) {
                Float(value as f64)
            } else {
                Int(value)
            };
            self.last_math = number;
            return Ok((number, OutputFormat::default()));
        }
        if let Some(result) = self.kept(text, false) {
            return result.map(|number| (number, OutputFormat::default()));
        }
        self.parse_math(text)
    }

    fn parse_math(&mut self, text: &str) -> Result<(Number, OutputFormat)> {
        own_base(self.math_depth, || self.parse_own_math(text))
    }

    fn parse_own_math(&mut self, text: &str) -> Result<(Number, OutputFormat)> {
        let trimmed = text.trim_matches(blank);
        if trimmed.is_empty() {
            let zero = if self.options.contains_id(opt!("forcefloat")) {
                Float(0.0)
            } else {
                Int(0)
            };
            return Ok((zero, OutputFormat::default()));
        }
        // Each active user function suspends one parser. Its recursion is
        // bounded by FUNCNEST independently of recursive parameter values.
        if self.math_depth - self.math_calls >= 48 {
            return Err(bad("recursive parameter value"));
        }
        // Numeric assignments often feed decimal text back into arithmetic.
        // The parser still handles octal, overflow and every compound expression.
        let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
        if digits.starts_with(|c: char| c.is_ascii_digit())
            && !(digits.starts_with('0') && self.options.contains_id(opt!("octalzeroes")))
            && let Ok(value) = trimmed.parse::<i64>()
        {
            let number = if self.options.contains_id(opt!("forcefloat")) {
                Float(value as f64)
            } else {
                Int(value)
            };
            self.last_math = number;
            return Ok((number, OutputFormat::default()));
        }
        self.math_depth += 1;
        let result = (|| {
            let c = self.options.contains_id(opt!("cprecedences"));
            #[cfg(test)]
            EXPRESSION_PARSES.set(EXPRESSION_PARSES.get() + 1);
            if let Some(e) = invalid_character(trimmed) {
                return Err(e);
            }
            let mut p = Parser {
                rest: text,
                shell: self,
                c,
                format: OutputFormat::default(),
            };
            let v = p.expr(1, true, 0)?;
            p.rest = skip(p.rest);
            if let Some(e) = invalid_character(p.rest) {
                // The value in front of it is read first, and may be wrong too.
                let v = p.resolve(v, true)?;
                p.value(&v, true)?;
                return Err(e);
            }
            if !p.rest.is_empty() {
                let rest = p.rest;
                return Err(if rest.starts_with(':') {
                    p.stray_colon(0)
                } else if rest.starts_with(')') {
                    bad("unexpected ')'")
                } else {
                    expected("operator", rest, p.multibyte())
                });
            }
            let v = p.resolve(v, true)?;
            Ok((p.value(&v, true)?, p.format))
        })();
        self.math_depth -= 1;
        if let Ok((number, _)) = result {
            self.last_math = number;
        }
        result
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
    fn t1909_small_math_answers_match_zsh() {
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
    fn t1914_second_round_math_answers_match_zsh() {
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
    fn t1914_an_integer_keeps_the_first_base_of_its_own_expression() {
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
    fn t1914_a_kept_tree_takes_the_same_base_as_the_parser() {
        // Recorded from zsh 5.9.3, `zsh -f`.
        let script = r#"a=(1 2 3 4); for k in 1 2 3; do unset i n; integer i=1 n; (( 0x10 + a[++i] )); (( n = 1 ? 0x10 : 8#7 )); print -r -- $i $n; done"#;
        let expected = "2 8#20\n2 8#20\n2 8#20\n";
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(script, dir.path());
        assert_eq!(out, expected, "{err}");
        let (_, out, err) = super::without_trees(|| eval_at(script, dir.path()));
        assert_eq!(out, expected, "{err}");
    }
}
