// Follows zsh Src/lex.c and Src/zsh.h; zsh's licence applies, see THIRD-PARTY-NOTICES.md.
pub mod heredoc;
mod word;
pub use word::substitution_starts;

use std::{cell::RefCell, collections::HashSet};

thread_local! {
    static FAILED_MATH: RefCell<Option<HashSet<usize>>> = const { RefCell::new(None) };
}

/// Remember failed `$((` arithmetic scans while `work` runs. Each failure falls back to
/// a command substitution that lexes the same inner text again, so without this a
/// chain of n unclosed `$((` costs 2^n scans. Outside a scope nothing is remembered.
pub fn memo_scope<T>(work: impl FnOnce() -> T) -> T {
    struct Restore(Option<HashSet<usize>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let saved = self.0.take();
            FAILED_MATH.with(|m| *m.borrow_mut() = saved);
        }
    }
    let _restore = Restore(FAILED_MATH.with(|m| m.replace(Some(HashSet::new()))));
    work()
}

/// Whether the arithmetic scan at this address already failed; `record` remembers one.
fn math_failed(at: usize, record: bool) -> bool {
    FAILED_MATH.with(|m| {
        m.borrow_mut().as_mut().is_some_and(|set| {
            if record {
                !set.insert(at)
            } else {
                set.contains(&at)
            }
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub disabled_words: u64,
    /// More text can follow: what is open at the end of the source asks for it
    /// in place of an error or a guess. Such a source ends with a newline.
    pub asks: bool,
    pub interactive: bool,
    pub interactive_comments: bool,
    pub sh_glob: bool,
    pub ksh_glob: bool,
    pub ignore_braces: bool,
    pub ignore_close_braces: bool,
    pub csh_junkie_quotes: bool,
    pub csh_junkie_loops: bool,
    pub rc_quotes: bool,
    pub posix_identifiers: bool,
    pub short_loops: bool,
    pub short_repeat: bool,
    pub multi_func_def: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            disabled_words: 0,
            asks: false,
            interactive: false,
            interactive_comments: false,
            sh_glob: false,
            ksh_glob: false,
            ignore_braces: false,
            ignore_close_braces: false,
            csh_junkie_quotes: false,
            csh_junkie_loops: false,
            rc_quotes: false,
            posix_identifiers: false,
            short_loops: true,
            short_repeat: false,
            multi_func_def: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Command,
    Argument,
    Assignment,
    Pattern,
    Condition,
    Case,
    Delimiter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word,
    Array,
    Arithmetic,
    Redirection,
    Operator,
    Newline,
    End,
}

#[derive(Clone, Copy, Debug)]
pub struct Token<'a> {
    pub kind: Kind,
    pub raw: &'a str,
    pub start: usize,
    pub end: usize,
}

pub const KEYWORDS: &[&str] = &[
    "!",
    "[[",
    "]]",
    "{",
    "}",
    "case",
    "coproc",
    "declare",
    "do",
    "done",
    "elif",
    "else",
    "end",
    "esac",
    "export",
    "fi",
    "float",
    "for",
    "foreach",
    "function",
    "if",
    "integer",
    "local",
    "nocorrect",
    "readonly",
    "repeat",
    "select",
    "then",
    "time",
    "typeset",
    "until",
    "while",
    "in",
    "always",
];

pub fn keyword_bit(s: &str) -> u64 {
    KEYWORDS.iter().position(|&k| k == s).map_or(0, |i| 1 << i)
}

pub fn reserved_word(s: &str) -> bool {
    KEYWORDS.contains(&s) && !matches!(s, "in" | "always" | "]]")
}

impl<'a> Token<'a> {
    /// Grammar spelling after line-continuation removal. The AST keeps raw
    /// source spelling for words in ordinary argument positions.
    pub fn syntax(self) -> &'a str {
        if self.kind == Kind::Operator && self.raw.starts_with('(') && self.raw.ends_with(')') {
            return "()";
        }
        if self.kind == Kind::Word && self.raw.contains("\\\n") {
            let joined = self.raw.replace("\\\n", "");
            if let Some(&keyword) = KEYWORDS.iter().find(|k| **k == joined) {
                return keyword;
            }
        }
        self.raw
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub offset: usize,
    pub message: String,
    /// A failed inner parse can also invalidate the enclosing word.
    pub context: Option<(usize, String)>,
    /// Where the line count starts anew. zsh counts the lines from `name()`
    /// to the body from 0, and shows no line 0.
    pub lines_from: Option<usize>,
    /// The text was read to its end before the error showed.
    pub expanding: bool,
    /// An unfinished substitution has no independent inner diagnostic.
    pub incomplete: bool,
    /// The offending token is a newline, so more input cannot help.
    pub newline: bool,
    /// No error: the text ends inside these constructs, the innermost first.
    /// Their names are those of `%_` in a prompt (Src/prompt.c, cmdnames).
    pub open: Option<Vec<&'static str>>,
}
impl Error {
    pub fn is_nesting_limit(&self) -> bool {
        self.message == "nesting too deep"
    }

    pub fn new(offset: usize, message: impl Into<String>) -> Self {
        Self {
            offset,
            message: message.into(),
            context: None,
            lines_from: None,
            expanding: false,
            incomplete: false,
            newline: false,
            open: None,
        }
    }

    /// The end of a source that can go on.
    pub fn more(offset: usize) -> Self {
        Self {
            open: Some(Vec::new()),
            ..Self::new(offset, "more input is needed")
        }
    }

    /// Whether the enclosing constructs have to pass this error on as it is.
    fn passes(&self) -> bool {
        self.open.is_some() || self.is_nesting_limit()
    }

    pub fn diagnostic(&self, name: &str, source: &str, numbered: bool) -> String {
        self.report(name, source, numbered.then_some(1), false)
    }

    /// The message with its line, when the text starts at `first_line`. The
    /// text is read whole, or `by_line`.
    pub fn report(
        &self,
        name: &str,
        source: &str,
        first_line: Option<usize>,
        by_line: bool,
    ) -> String {
        let name = nice_text(name);
        let prefix = |end: usize| {
            let (first, start) = match (first_line, self.lines_from) {
                (None, _) => return name.to_string(),
                (_, Some(start)) => (0, start),
                (Some(first), None) => (first, 0),
            };
            match first + source[start..end].matches('\n').count() {
                0 => name.to_string(),
                line => format!("{name}:{line}"),
            }
        };
        let mut out = format!("{}: {}", prefix(self.offset), self.message);
        if let Some((offset, context)) = &self.context {
            // After a failed substitution zsh skips what it has read.
            let end = match source[*offset..].find('\n') {
                _ if self.expanding => *offset,
                Some(n) if by_line => offset + n + 1,
                _ => source.len(),
            };
            out.push_str(&format!("\n{}: {context}", prefix(end)));
        }
        out
    }

    pub fn near(offset: usize, raw: &str, encoding: SourceEncoding) -> Self {
        // zsh names a redirection by its operator, without the descriptor.
        let operator = raw.trim_start_matches(|c: char| c.is_ascii_digit());
        let raw = if operator.starts_with(['<', '>']) {
            operator
        } else {
            raw
        };
        // zsh clips the internal token to 20 bytes before rendering
        // control bytes. NUL and shell metacharacters take two bytes each.
        let mut bytes = Vec::with_capacity(24);
        let mut chars = raw.chars().peekable();
        let mut escaped = false;
        while let Some(c) = chars.next() {
            if c == '\\' && !std::mem::take(&mut escaped) {
                if chars.next_if_eq(&'\n').is_some() {
                    continue;
                }
                escaped = chars.peek() == Some(&'\\');
            }
            if c == '\n' {
                break;
            }
            let single = [c as u8];
            let mut buf = [0; 4];
            let octets = match encoding {
                SourceEncoding::SingleByte => &single[..],
                SourceEncoding::Utf8 => c.encode_utf8(&mut buf).as_bytes(),
            };
            for &b in octets {
                if b == 0 || (0x83..=0xa2).contains(&b) {
                    bytes.extend([0x83, b ^ 0x20]);
                } else {
                    bytes.push(b);
                }
            }
            if bytes.len() >= 20 {
                break;
            }
        }
        let mut near = String::new();
        for chunk in bytes[..bytes.len().min(20)].utf8_chunks() {
            for c in chunk.valid().chars() {
                if c.is_control() {
                    visible_byte(&mut near, c as u8);
                } else {
                    near.push(c);
                }
            }
            for &b in chunk.invalid() {
                visible_byte(&mut near, b);
            }
        }
        if bytes.len() >= 20 {
            near.push_str("...");
        }
        if near.is_empty() {
            Self::new(offset, "parse error")
        } else {
            Self::new(offset, format!("parse error near `{near}'"))
        }
    }
}

/// Control characters as nicezputs of Src/utils.c shows them.
pub fn nice_line(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(line.len());
    for chunk in line.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\n' => out.extend_from_slice(b"\\n"),
                '\t' => out.extend_from_slice(b"\\t"),
                '\0'..'\x20' => out.extend_from_slice(&[b'^', c as u8 + 0x40]),
                '\x7f' => out.extend_from_slice(b"^?"),
                '\u{80}'..='\u{9f}' => {
                    out.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes());
                }
                _ => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        for &b in chunk.invalid() {
            out.extend_from_slice(b"\\M-");
            match b & 0x7f {
                c @ 0..0x20 => out.extend_from_slice(&[b'^', c + 0x40]),
                0x7f => out.extend_from_slice(b"^?"),
                c => out.push(c),
            }
        }
    }
    out
}

/// `nice_line` for text that is about to reach a terminal: a name from outside
/// must not send it any sequence.
pub fn nice_text(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(char::is_control) {
        String::from_utf8_lossy(&nice_line(text.as_bytes()))
            .into_owned()
            .into()
    } else {
        text.into()
    }
}

fn visible_byte(out: &mut String, byte: u8) {
    if byte >= 128 {
        out.push_str("\\M-");
    }
    let low = byte & 127;
    if low.is_ascii_control() {
        out.push('^');
        out.push(char::from(low ^ 64));
    } else {
        out.push(char::from(low));
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Names the construct around a text that turns out to go on.
pub trait Within {
    fn within(self, construct: &'static str) -> Self;
}

impl<T> Within for Result<T> {
    fn within(mut self, construct: &'static str) -> Self {
        if let Err(Error {
            open: Some(open), ..
        }) = &mut self
        {
            open.push(construct);
        }
        self
    }
}
/// Parse through the matching right parenthesis, returning the next byte offset.
pub type Substitution = fn(Lexer<'_>) -> Result<usize>;

#[derive(Clone, Copy)]
pub struct Lexer<'a> {
    pub source: &'a str,
    pub encoding: SourceEncoding,
    pub pos: usize,
    pub options: Options,
    pub depth: usize,
    pub depth_limit: usize,
    pub substitution: Substitution,
}

pub fn base_identifier(s: &str) -> bool {
    if s.starts_with(|c: char| c.is_ascii_digit()) {
        return s.bytes().all(|b| b.is_ascii_digit());
    }
    // A trailing dot is legal only in the form without a leading dot.
    if let Some(prefix) = s.strip_suffix('.') {
        return !prefix.is_empty() && prefix.chars().all(|c| c == '_' || c.is_alphanumeric());
    }
    let s = s.strip_prefix('.').unwrap_or(s);
    let mut parts = s.split('.');
    parts.clone().count() <= 2
        && parts.all(|p| !p.is_empty() && p.chars().all(|c| c == '_' || c.is_alphanumeric()))
}

fn name_end(s: &str) -> Option<usize> {
    let prefix = s.find(['[', '+', '=']).unwrap_or(s.len());
    let mut end = prefix;
    if !base_identifier(&s[..prefix]) {
        return None;
    }
    if s[end..].starts_with('[') {
        let mut nesting = 0;
        let mut quote = None;
        let mut escaped = false;
        let mut closing = None;
        for (i, c) in s[end..].char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' && quote != Some('\'') {
                escaped = true;
                continue;
            }
            if let Some(q) = quote {
                if q == c {
                    quote = None
                }
                continue;
            }
            match c {
                '\'' | '"' | '`' => quote = Some(c),
                '[' => nesting += 1,
                ']' => {
                    nesting -= 1;
                    if nesting == 0 {
                        closing = Some(i + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        end += closing?;
    }
    Some(end)
}

pub fn identifier(s: &str) -> bool {
    name_end(s) == Some(s.len())
}

impl Options {
    pub fn assignment(self, s: &str) -> Option<(&str, bool, &str)> {
        let end = name_end(s)?;
        if self.posix_identifiers && !s[..end].split('[').next()?.is_ascii() {
            return None;
        }
        let append = s[end..].starts_with('+');
        Some((
            &s[..end],
            append,
            s[end + usize::from(append)..].strip_prefix('=')?,
        ))
    }
}

pub fn assignment(s: &str) -> Option<(&str, bool, &str)> {
    Options::default().assignment(s)
}

const REDIRS: &[&str] = &[
    ">>&!", ">>&|", "&>>!", "&>>|", ">>&", ">>!", ">>|", "&>>", "&>!", "&>|", ">&!", ">&|", "<<<",
    "<<-", ">>", ">&", ">!", ">|", "&>", "<<", "<&", "<>", "<", ">",
];

/// Redirection operator at a token boundary, excluding process substitutions
/// and numeric glob ranges. The caller handles an optional descriptor.
pub fn redirection_operator(s: &str) -> Option<&str> {
    if s.starts_with("<(") || s.starts_with(">(") || numeric_glob_len(s.as_bytes()).is_some() {
        return None;
    }
    if s.starts_with("<<(") || s.starts_with(">>(") {
        return Some(&s[..1]);
    }
    REDIRS.iter().copied().find(|op| s.starts_with(op))
}

/// Byte length of the leading numeric filename pattern, including both angle brackets.
pub fn numeric_glob_len(s: &[u8]) -> Option<usize> {
    let digits = |b: &[u8]| b.iter().take_while(|n| n.is_ascii_digit()).count();
    let lower = s.strip_prefix(b"<")?;
    let upper = lower[digits(lower)..].strip_prefix(b"-")?;
    let rest = &upper[digits(upper)..];
    rest.starts_with(b">").then(|| s.len() - rest.len() + 1)
}

impl<'a> Lexer<'a> {
    pub fn check_depth(&self, extra: usize) -> Result<()> {
        if self.depth + extra > self.depth_limit {
            Err(Error::new(self.pos, "nesting too deep"))
        } else {
            Ok(())
        }
    }
    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.rest().chars().next()?;
        self.pos += c.len_utf8();
        Some(c)
    }
    fn token(&self, start: usize, kind: Kind) -> Token<'a> {
        Token {
            kind,
            raw: &self.source[start..self.pos],
            start,
            end: self.pos,
        }
    }
    fn take(&mut self, start: usize, n: usize, kind: Kind) -> Token<'a> {
        self.pos += n;
        self.token(start, kind)
    }
    fn skip_blanks(&mut self) {
        loop {
            let s = self.rest();
            if s.starts_with([' ', '\t']) {
                self.pos += 1;
            } else if s.starts_with("\\\n") {
                self.pos += 2;
            } else if s.starts_with('#')
                && (!self.options.interactive || self.options.interactive_comments)
            {
                self.pos += s.find('\n').unwrap_or(s.len());
            } else {
                break;
            }
        }
    }
    pub fn next(&mut self, context: Context) -> Result<Token<'a>> {
        self.skip_blanks();
        let start = self.pos;
        let s = self.rest();
        if s.is_empty() {
            if self.options.asks {
                return Err(Error::more(start));
            }
            return Ok(self.token(start, Kind::End));
        }
        if s.starts_with('\n') {
            return Ok(self.take(start, 1, Kind::Newline));
        }
        let fd = if s.as_bytes()[0].is_ascii_digit()
            && (s[1..].starts_with(['<', '>']) || s[1..].starts_with("&>"))
        {
            1
        } else {
            0
        };
        let rest = &s[fd..];
        if let Some(op) = redirection_operator(rest) {
            return Ok(self.take(start, fd + op.len(), Kind::Redirection));
        }
        if s.starts_with("((")
            && context == Context::Command
            && self.try_arithmetic(1).within("math")?
        {
            return Ok(self.token(start, Kind::Arithmetic));
        }
        for op in [
            ";|", ";&", ";;", "&&", "||", "|&", "&!", "&|", "()", ";", "&", "|", ")",
        ] {
            if s.starts_with(op) && !(op == "||" && context == Context::Case) {
                return Ok(self.take(start, op.len(), Kind::Operator));
            }
        }
        if s.starts_with('(')
            && (matches!(context, Context::Command | Context::Condition) || self.options.sh_glob)
        {
            return Ok(self.take(start, 1, Kind::Operator));
        }
        if s.starts_with('{') && context == Context::Command && !self.options.ignore_braces {
            return Ok(self.take(start, 1, Kind::Word));
        }
        self.word(context, start)
    }
}

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceEncoding {
    Utf8,
    SingleByte,
}

/// Read shell source using native text line endings on Windows.
pub fn read_script(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    read_script_from(std::fs::File::open(path)?)
}
/// Read from the same handle whose permissions the caller inspected.
pub fn read_script_from(file: std::fs::File) -> std::io::Result<Vec<u8>> {
    Ok(normalize_script(read_bounded(file, MAX_SOURCE_BYTES)?))
}

pub const MAX_SOURCE_BYTES: u64 = 64 << 20;

/// Read one byte past the limit to distinguish EOF from truncated input.
/// A metadata length check alone misses growing files and pipes.
pub fn read_bounded(reader: impl std::io::Read, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{self, Read};
    let mut bytes = vec![];
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "input exceeds byte limit",
        ));
    }
    Ok(bytes)
}

#[test]
fn bounded_reads_stop_at_first_excess_byte() {
    let mut input = &b"abcdef"[..];
    assert_eq!(
        read_bounded(&mut input, 3).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    assert_eq!(input, b"ef");
    assert_eq!(read_bounded(input, 2).unwrap(), b"ef");
}

pub fn normalize_script(bytes: Vec<u8>) -> Vec<u8> {
    #[cfg(windows)]
    if bytes.windows(2).any(|p| p == b"\r\n") {
        return bytes
            .iter()
            .enumerate()
            .filter_map(|(i, &b)| (!(b == b'\r' && bytes.get(i + 1) == Some(&b'\n'))).then_some(b))
            .collect();
    }
    bytes
}

pub struct DecodedSource<'a>(std::borrow::Cow<'a, str>);

impl std::ops::Deref for DecodedSource<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl<'a> DecodedSource<'a> {
    /// Text that has been decoded before.
    pub fn new(text: &'a str, encoding: SourceEncoding) -> Self {
        Self(match encoding {
            SourceEncoding::Utf8 => text.into(),
            SourceEncoding::SingleByte => text.to_owned().into(),
        })
    }

    pub fn encoding(&self) -> SourceEncoding {
        match &self.0 {
            std::borrow::Cow::Borrowed(_) => SourceEncoding::Utf8,
            std::borrow::Cow::Owned(_) => SourceEncoding::SingleByte,
        }
    }
}

/// Shell syntax is ASCII. For legacy single-byte scripts preserve every byte
/// as a distinct character when the file has no valid UTF-8 representation.
pub fn decode_source(bytes: &[u8]) -> DecodedSource<'_> {
    DecodedSource(match std::str::from_utf8(bytes) {
        Ok(s) => s.into(),
        Err(_) => bytes
            .iter()
            .map(|&b| char::from(b))
            .collect::<String>()
            .into(),
    })
}

/// Text and its byte representation for here-document delimiter comparison.
pub trait ParseSource {
    /// Byte offsets of newlines in a repeatedly evaluated source, when indexed.
    fn newline_offsets(&self) -> Option<&[usize]> {
        None
    }
    fn source(&self) -> (&str, SourceEncoding);
}

impl<T: AsRef<str> + ?Sized> ParseSource for T {
    fn source(&self) -> (&str, SourceEncoding) {
        (self.as_ref(), SourceEncoding::Utf8)
    }
}

impl ParseSource for DecodedSource<'_> {
    fn source(&self) -> (&str, SourceEncoding) {
        (self, self.encoding())
    }
}
