// Follows zsh Src/parse.c; zsh's licence applies, see THIRD-PARTY-NOTICES.md.
pub mod ast;
pub mod binary;
mod compound;
mod condition;
mod dump;
use ast::*;
use zeta_lex::{
    Context,
    Context::{Argument, Assignment, Command, Delimiter},
    Kind, Lexer, Token, Within,
    heredoc::HereDoc,
};
pub use zeta_lex::{
    DecodedSource, Error, MAX_SOURCE_BYTES, Options, ParseSource, Result, SourceEncoding,
    decode_source, read_bounded, read_script,
};

pub fn parse(source: &(impl ParseSource + ?Sized)) -> Result<Script<'_>> {
    parse_with(source, Options::default())
}

/// Parse file or command input in no-execution mode. A foreground pipeline
/// keeps the previous status, but negation and short-circuiting still apply.
pub fn parse_noexec<'a>(source: &'a DecodedSource<'_>) -> Result<(Script<'a>, i32)> {
    let script = parse(source)?;
    let status = noexec_status(&script, source)?;
    Ok((script, status))
}

/// The status of a parsed script in no-execution mode.
pub fn noexec_status(script: &Script<'_>, source: &DecodedSource<'_>) -> Result<i32> {
    let mut failed = false;
    for item in &script.list {
        if item.end != Terminator::Sync {
            continue;
        }
        let check = |pipe: &Pipeline<'_>, failed: &mut bool| -> Result<()> {
            *failed ^= matches!(pipe.prefix, Some(Prefix::Not));
            if let [cmd] = pipe.commands.as_slice()
                && let Form::Simple(parts) = &cmd.form
            {
                for part in parts {
                    if let Part::Word(word) = part {
                        check_substitutions(word, source)?;
                    }
                }
            }
            Ok(())
        };
        check(&item.first, &mut failed)?;
        for (logic, pipe) in &item.rest {
            if failed == matches!(logic, Logic::Or) {
                check(pipe, &mut failed)?;
            }
        }
    }
    Ok(i32::from(failed))
}

// An expanded command substitution is parsed again as standalone input.
// Its closing parenthesis can terminate a short form in the surrounding
// grammar, but isn't present in the standalone script. Nested expansions
// inside that script are not executed by -n.
fn check_substitutions(word: &str, source: &DecodedSource<'_>) -> Result<()> {
    if !word.contains("$(") {
        return Ok(());
    }
    let mut end = 0;
    for start in zeta_lex::substitution_starts(word) {
        if start < end || word[start..].starts_with('(') {
            continue;
        }
        let Ok(len) = command_sub_end(&word[start..], source.encoding()) else {
            continue;
        };
        end = start + len;
        let body = &word[start..end - 1];
        if let Err(mut err) = parse_encoded(body, source.encoding(), Options::default()) {
            let base = body.as_ptr() as usize - source.as_ptr() as usize;
            err.offset += base;
            err.lines_from = err.lines_from.map(|from| from + base);
            err.expanding = true;
            err.context = Some((base, "parse error in command substitution".into()));
            return Err(err);
        }
    }
    Ok(())
}

pub fn parse_with(source: &(impl ParseSource + ?Sized), options: Options) -> Result<Script<'_>> {
    let (source, encoding) = source.source();
    parse_encoded(source, encoding, options)
}

fn parse_encoded(source: &str, encoding: SourceEncoding, options: Options) -> Result<Script<'_>> {
    parse_with_alias_spans(source, encoding, options, &[])
}

/// The extent of an outermost alias expansion in the expanded input.
pub struct AliasSpan {
    pub start: usize,
    pub end: usize,
    pub name: String,
}

pub const ALIAS_FUNCTION_ERROR: &str = "defining function based on alias";

/// Check alias provenance at the grammar's parenthesized function headers, in
/// the whole input or in its first `event`. Other syntax errors are reported by
/// the caller's usual parser entry point.
pub fn alias_function_error(
    source: &str,
    encoding: SourceEncoding,
    options: Options,
    aliases: &[AliasSpan],
    event: bool,
) -> Option<Error> {
    let error = if event {
        parse_event_with_alias_spans(source, encoding, options, aliases).err()
    } else {
        parse_with_alias_spans(source, encoding, options, aliases).err()
    };
    error.filter(|error| error.message.starts_with(ALIAS_FUNCTION_ERROR))
}

fn parse_with_alias_spans<'a>(
    source: &'a str,
    encoding: SourceEncoding,
    options: Options,
    aliases: &'a [AliasSpan],
) -> Result<Script<'a>> {
    parse_input(source, encoding, options, |lex| parse_script(lex, aliases))
}

pub struct Event<'a> {
    pub script: Script<'a>,
    pub end: usize,
    /// Whether a top-level newline ended this event before EOF.
    pub newline: bool,
}

/// Parse through the first top-level newline, including any here-documents
/// attached to it. Offsets refer to the decoded input.
pub fn parse_event(source: &str, encoding: SourceEncoding, options: Options) -> Result<Event<'_>> {
    parse_event_with_alias_spans(source, encoding, options, &[])
}

/// Parse typed lines to their end, which is the end of a line. With the option
/// `asks` an unfinished command is an error that has the open constructs.
pub fn parse_lines(source: &str, encoding: SourceEncoding, options: Options) -> Result<Script<'_>> {
    debug_assert!(!options.asks || source.ends_with('\n'));
    parse_input(source, encoding, options, |lex| {
        let mut parser = Parser::new(lex);
        let list = parser.list_items(&[], ListMode::Lines)?;
        Ok(Script {
            list,
            documents: parser.documents,
        })
    })
}

fn parse_event_with_alias_spans<'a>(
    source: &'a str,
    encoding: SourceEncoding,
    options: Options,
    aliases: &'a [AliasSpan],
) -> Result<Event<'a>> {
    parse_input(source, encoding, options, |lex| {
        let mut parser = Parser::new(lex);
        parser.aliases = aliases;
        let list = parser.list_items(&[], ListMode::Event)?;
        Ok(Event {
            script: Script {
                list,
                documents: parser.documents,
            },
            end: parser.lex.pos,
            newline: parser.event_newline,
        })
    })
}

fn parse_input<'a, T: Send>(
    source: &'a str,
    encoding: SourceEncoding,
    options: Options,
    parse: impl Fn(Lexer<'a>) -> Result<T> + Sync,
) -> Result<T> {
    // Ordinary scripts use the caller's stack. Retry deep input on a stack
    // sized for the full recursive grammar, including unoptimized builds.
    let parse_at_limit = |depth_limit| {
        zeta_lex::memo_scope(|| {
            parse(Lexer {
                source,
                pos: 0,
                options,
                depth: 0,
                depth_limit,
                encoding,
                substitution,
            })
        })
    };
    match parse_at_limit(16) {
        Err(e) if e.is_nesting_limit() => deep_stack(|| parse_at_limit(MAX_NESTING))
            .map_err(|err| Error::new(e.offset, err.to_string()))?,
        result => result,
    }
}
fn deep_stack<T: Send>(work: impl FnOnce() -> T + Send) -> std::io::Result<T> {
    std::thread::scope(|scope| {
        Ok(std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, work)?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

pub const MAX_NESTING: usize = 1024;

fn parse_script<'a>(lex: Lexer<'a>, aliases: &'a [AliasSpan]) -> Result<Script<'a>> {
    let mut p = Parser::new(lex);
    p.aliases = aliases;
    let list = p.list_items(&[], ListMode::Script)?;
    let t = p.peek(Command)?;
    if t.kind != Kind::End {
        return Err(p.unexpected(t));
    }
    Ok(Script {
        list,
        documents: p.documents,
    })
}

/// Original byte ranges for interactive history. Quoted words and nested substitutions
/// retain their spelling. Here-document bodies and comments bypass bang expansion.
#[derive(Default)]
pub struct HistoryTokens {
    pub words: Vec<std::ops::Range<usize>>,
    pub literal: Vec<std::ops::Range<usize>>,
}

pub fn history_tokens(source: &DecodedSource<'_>, comments: bool) -> HistoryTokens {
    let mut lex = Lexer {
        source,
        encoding: source.encoding(),
        pos: 0,
        options: Options {
            interactive: true,
            interactive_comments: comments,
            ..Default::default()
        },
        depth: 0,
        depth_limit: 16,
        substitution,
    };
    let len = |s: &str| match source.encoding() {
        SourceEncoding::Utf8 => s.len(),
        SourceEncoding::SingleByte => s.chars().count(),
    };
    let mut result = HistoryTokens::default();
    let mut context = Command;
    let mut byte = 0;
    let mut delimiter = None;
    let mut pending = Vec::<HereDoc>::new();
    while lex.pos < source.len() {
        let previous = lex.pos;
        let token = match lex.next(context) {
            Ok(token) => token,
            Err(_) => {
                // !# and explicitly injected history can end in a partial word.
                let rest = &source[previous..];
                let raw = rest.trim_start_matches([' ', '\t']);
                if !raw.is_empty() {
                    let end = byte + len(rest);
                    result.words.push(end - len(raw)..end);
                }
                break;
            }
        };
        let gap = &source[previous..token.start];
        let start = byte + len(gap);
        if comments && let Some(i) = gap.find('#') {
            result.literal.push(byte + len(&gap[..i])..start);
        }
        byte = start + len(token.raw);
        if token.kind == Kind::End {
            break;
        }
        if token.kind == Kind::Newline {
            for mut doc in pending.drain(..) {
                let end = doc.read(source, lex.pos);
                let stop = byte + len(&source[lex.pos..end]);
                result.literal.push(byte..stop);
                byte = stop;
                lex.pos = end;
            }
        } else {
            result.words.push(start..byte);
            if let Some(tabs) = delimiter.take() {
                pending.push(HereDoc::with_encoding(token.raw, tabs, false, lex.encoding));
            }
            if token.kind == Kind::Redirection {
                delimiter = match token.raw.trim_start_matches(|c: char| c.is_ascii_digit()) {
                    "<<" => Some(false),
                    "<<-" => Some(true),
                    _ => None,
                };
            }
        }
        context = if matches!(token.kind, Kind::Operator | Kind::Newline) {
            Command
        } else {
            Argument
        };
    }
    result
}

/// Lex parameter (z)/(Z) words, preserving quoting and incomplete input.
pub fn parameter_words<'a>(source: &'a DecodedSource<'_>, flags: &str) -> Vec<&'a str> {
    parameter_words_with_options(source, flags, Options::default())
}

pub fn parameter_words_with_options<'a>(
    source: &'a DecodedSource<'_>,
    flags: &str,
    options: Options,
) -> Vec<&'a str> {
    let mut lexer = Lexer {
        source,
        encoding: source.encoding(),
        pos: 0,
        options: Options {
            interactive: true,
            ..options
        },
        depth: 0,
        depth_limit: 16,
        substitution,
    };
    let mut words = Vec::new();
    let mut context = Command;
    let mut after_operand = None;
    let mut array = false;
    let mut for_header = false;
    loop {
        let tail = &source[lexer.pos..];
        let raw = tail.trim_start_matches([' ', '\t']);
        lexer.pos += tail.len() - raw.len();
        if raw.is_empty() {
            break;
        }
        if raw.starts_with('#') && flags.contains(['c', 'C']) {
            let end = raw.find('\n').unwrap_or(raw.len());
            if !flags.contains('C') {
                words.push(&raw[..end]);
            }
            lexer.pos += end;
            continue;
        }
        let math_for = for_header && raw.starts_with("((");
        let start = lexer.pos;
        let token = match lexer.next(if math_for { Command } else { context }) {
            Ok(token) => token,
            // CSH_JUNKIE_QUOTES ends an unmatched quote at the newline.
            // Keep that fragment and let the normal newline rule handle (Z+n+).
            Err(err)
                if options.csh_junkie_quotes
                    && err.offset > start
                    && source.as_bytes().get(err.offset) == Some(&b'\n') =>
            {
                words.push(&source[start..err.offset]);
                lexer.pos = err.offset;
                continue;
            }
            Err(_) => {
                words.push(raw);
                break;
            }
        };
        if token.kind == Kind::End {
            break;
        }
        if token.kind == Kind::Arithmetic && math_for {
            if let Ok(parts) = lexer.for_clauses(token) {
                words.push("((");
                for (i, part) in parts.into_iter().enumerate() {
                    let start = part.as_ptr() as usize - source.as_ptr() as usize;
                    words.push(source[start..start + part.len() + usize::from(i < 2)].trim_start());
                }
                words.push("))");
            } else {
                words.push(token.raw);
            }
        } else if token.kind == Kind::Newline {
            if !flags.contains('n') {
                words.push(";");
            }
        } else if token.raw == "(" && raw.starts_with("((") && !raw.contains(')') {
            words.push(raw);
            break;
        } else {
            words.push(token.raw);
        }
        for_header = context == Command && token.raw == "for";
        if token.kind == Kind::Redirection
            || for_header
            || context == Command && token.raw == "repeat"
        {
            after_operand = Some(context);
            context = Argument;
        } else if let Some(previous) = after_operand.take() {
            context = previous;
        } else if token.kind == Kind::Array {
            array = true;
            context = Argument;
        } else if token.raw == ")" {
            context = if array { Command } else { Argument };
            array = false;
        } else if matches!(token.kind, Kind::Operator | Kind::Newline)
            || context == Command
                && (matches!(token.raw, "{" | "do" | "then" | "else" | "elif")
                    || lexer.options.assignment(token.raw).is_some())
        {
            context = Command;
        } else {
            context = Argument;
        }
    }
    words
}

/// Return the byte offset immediately after a command substitution's closing parenthesis.
pub fn command_sub_end(source: &str, encoding: SourceEncoding) -> Result<usize> {
    word_boundary(source, encoding, substitution)
}

/// First token of `source`, using the same command-substitution scan as `parse`.
pub fn next_token<'a>(
    source: &'a str,
    context: Context,
    options: Options,
    encoding: SourceEncoding,
) -> Result<Token<'a>> {
    let at_limit = |depth_limit| {
        zeta_lex::memo_scope(|| {
            let mut lex = Lexer {
                source,
                pos: 0,
                options,
                depth: 0,
                depth_limit,
                encoding,
                substitution,
            };
            lex.next(context)
        })
    };
    match at_limit(16) {
        Err(e) if e.is_nesting_limit() => deep_stack(|| at_limit(MAX_NESTING))
            .map_err(|err| Error::new(e.offset, err.to_string()))?,
        result => result,
    }
}

/// End of one lexical part, including any quoted or nested substitutions.
pub fn word_part_end(source: &str, encoding: SourceEncoding) -> Result<usize> {
    word_boundary(source, encoding, |lex| lex.word_part_end())
}

/// End of a `${..}` that stands in double quotes, where single quotes do not
/// protect a closing brace.
pub fn quoted_part_end(source: &str, encoding: SourceEncoding) -> Result<usize> {
    word_boundary(source, encoding, |lex| lex.quoted_part_end())
}

fn word_boundary(
    source: &str,
    encoding: SourceEncoding,
    scan: fn(Lexer<'_>) -> Result<usize>,
) -> Result<usize> {
    let at_limit = |depth_limit| {
        zeta_lex::memo_scope(|| {
            scan(Lexer {
                source,
                pos: 0,
                options: Options::default(),
                depth: 0,
                depth_limit,
                encoding,
                substitution,
            })
        })
    };
    match at_limit(16) {
        Err(e) if e.is_nesting_limit() => deep_stack(|| at_limit(MAX_NESTING))
            .map_err(|err| Error::new(e.offset, err.to_string()))?,
        result => result,
    }
}

fn substitution(lex: Lexer<'_>) -> Result<usize> {
    let mut p = Parser::new(lex);
    p.list_items(&[")"], ListMode::Script)?;
    if p.peek(Command)?.kind == Kind::End {
        let mut err = p.command_error()?;
        err.incomplete = true;
        return Err(err);
    }
    p.expect(Command, ")")?;
    Ok(p.lex.pos)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListMode {
    Nested,
    Script,
    /// Up to the first newline.
    Event,
    /// Up to the newline that ends the source, without a look past it.
    Lines,
}

struct Parser<'a> {
    lex: Lexer<'a>,
    aliases: &'a [AliasSpan],
    last: Option<Token<'a>>,
    cache: Option<(Context, Token<'a>)>,
    in_time: bool,
    plain_brace: bool,
    /// How to read the token behind the command that was read last: some of
    /// them let another command follow at once, as in `if (true) (...)`.
    behind: Context,
    event_newline: bool,
    documents: Vec<HereDoc>,
    pending: Vec<usize>,
}
impl<'a> Parser<'a> {
    fn new(lex: Lexer<'a>) -> Self {
        Self {
            lex,
            aliases: &[],
            cache: None,
            last: None,
            in_time: false,
            plain_brace: false,
            behind: Command,
            event_newline: false,
            documents: vec![],
            pending: vec![],
        }
    }
    fn command_error(&mut self) -> Result<Error> {
        let token = self.peek(Command)?;
        Ok(self.unexpected(token))
    }
    fn unexpected(&self, token: Token<'a>) -> Error {
        // EOF retains the last spelling, even though its offset must point
        // past the input for callers deciding whether to read another line.
        let near = if token.kind == Kind::End {
            self.last
                .filter(|last| {
                    !self.lex.source[last.end..token.start]
                        .trim_start()
                        .starts_with('#')
                })
                .unwrap_or(token)
        } else {
            token
        };
        let raw = match near.kind {
            Kind::Newline | Kind::End => "\\n",
            Kind::Arithmetic => &near.raw[2..near.raw.len() - 2],
            Kind::Array => &near.raw[..near.raw.len() - 2],
            _ => near.raw,
        };
        let offset = if token.kind == Kind::Newline {
            token.end
        } else {
            token.start
        };
        Error {
            newline: token.kind == Kind::Newline,
            ..Error::near(offset, raw, self.lex.encoding)
        }
    }
    fn peek(&mut self, c: Context) -> Result<Token<'a>> {
        if let Some((context, t)) = self.cache
            && context == c
        {
            return Ok(t);
        }
        let t = {
            let mut lex = self.lex;
            lex.next(c)?
        };
        if t.kind == Kind::Newline && self.lex.options.asks {
            self.whole_documents(t.end)?;
        }
        self.cache = Some((c, t));
        Ok(t)
    }
    /// zsh reads the here-documents of a line with the newline that ends it.
    fn whole_documents(&self, mut pos: usize) -> Result<()> {
        for &i in &self.pending {
            let mut doc = self.documents[i].clone();
            pos = doc.read(self.lex.source, pos);
            if !doc.terminated {
                return Err(Error::more(pos)).within(if doc.strip_tabs {
                    "heredocd"
                } else {
                    "heredoc"
                });
            }
        }
        Ok(())
    }
    /// Read the construct `name`, which sets `behind`, and look at the token
    /// behind it. That one can ask for more while zsh still names the construct.
    fn construct<T>(
        &mut self,
        name: &'static str,
        read: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let value = read(self).within(name)?;
        self.look_ahead(self.behind).within(name)?;
        Ok(value)
    }
    fn look_ahead(&mut self, context: Context) -> Result<()> {
        if self.lex.options.asks {
            self.peek(context)?;
        }
        Ok(())
    }
    fn pop(&mut self, c: Context) -> Result<Token<'a>> {
        let t = self.peek(c)?;
        if t.kind != Kind::End {
            self.last = Some(t);
        }
        self.lex.pos = t.end;
        self.cache = None;
        if t.kind == Kind::Newline {
            for i in self.pending.drain(..) {
                let doc = &mut self.documents[i];
                self.lex.pos = doc.read(self.lex.source, self.lex.pos);
                if !doc.quoted {
                    let mut body = Lexer {
                        source: &doc.text,
                        pos: 0,
                        ..self.lex
                    };
                    body.options.asks = false;
                    body.here_expansions().map_err(|mut err| {
                        err.offset = self.lex.pos;
                        if let Some((offset, _)) = &mut err.context {
                            *offset = self.lex.pos;
                        }
                        if !err.is_nesting_limit() && err.context.is_none() {
                            err.message = "parse error".into();
                        }
                        err
                    })?;
                }
            }
        }
        Ok(t)
    }
    fn eat(&mut self, c: Context, raw: &str) -> Result<bool> {
        let t = self.peek(c)?;
        if self.keyword(t.syntax()) == raw {
            self.pop(c)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn expect(&mut self, c: Context, raw: &str) -> Result<()> {
        let t = self.pop(c)?;
        if self.keyword(t.syntax()) == raw {
            Ok(())
        } else {
            Err(self.unexpected(t))
        }
    }
    fn word(&mut self, c: Context) -> Result<&'a str> {
        let t = self.pop(c)?;
        if t.kind == Kind::Word {
            Ok(t.raw)
        } else {
            Err(self.unexpected(t))
        }
    }
    fn separators(&mut self) -> Result<()> {
        while matches!(self.peek(Command)?.raw, "\n" | ";") {
            self.pop(Command)?;
        }
        Ok(())
    }
    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.lex.check_depth(1)?;
        self.lex.depth += 1;
        let result = parse(self);
        self.lex.depth -= 1;
        result
    }
    fn list(&mut self, stops: &[&str]) -> Result<List<'a>> {
        self.list_items(stops, ListMode::Nested)
    }
    /// Whether a newline that was read just now is not the last one to read.
    fn reads_on(&self, mode: ListMode) -> bool {
        mode == ListMode::Lines && self.lex.pos < self.lex.source.len()
    }
    fn list_items(&mut self, stops: &[&str], mode: ListMode) -> Result<List<'a>> {
        let mut list = vec![];
        let by_line = matches!(mode, ListMode::Event | ListMode::Lines);
        loop {
            if !by_line {
                self.separators()?;
            } else {
                while self.eat(Command, ";")? {}
                if self.eat(Command, "\n")? {
                    if self.reads_on(mode) {
                        continue;
                    }
                    self.event_newline = true;
                    break;
                }
            }
            let t = self.peek(Command)?;
            let syntax = self.keyword(t.syntax());
            if t.kind == Kind::End {
                if by_line {
                    self.pop(Command)?;
                }
                break;
            }
            if stops.contains(&syntax)
                || (mode == ListMode::Nested && (reserved_end(syntax) || syntax == ")"))
            {
                break;
            }
            let Some(mut item) = self.sublist()? else {
                let next = self.peek(Command)?;
                if mode != ListMode::Nested {
                    if next.kind == Kind::End
                        && !self.lex.source[self.lex.pos..next.start]
                            .trim_start()
                            .starts_with('#')
                    {
                        if by_line {
                            self.pop(Command)?;
                        }
                        break;
                    }
                    return Err(self.unexpected(next));
                }
                if matches!(next.raw, ";" | "\n") {
                    match stops {
                        ["elif", "else", "fi", ..] => {
                            self.separators()?;
                            return Err(self.command_error()?);
                        }
                        ["then" | "do", ..] => {}
                        _ => return Err(self.unexpected(next)),
                    }
                }
                self.separators()?;
                break;
            };
            let end = self.peek(Command)?.raw;
            item.end = match end {
                "&" => Terminator::Async,
                "&!" | "&|" => Terminator::Disown,
                _ => Terminator::Sync,
            };
            list.push(item);
            if !matches!(end, "&" | "&!" | "&|" | ";" | "\n") {
                if by_line {
                    let next = self.pop(Command)?;
                    if next.kind != Kind::End {
                        return Err(self.unexpected(next));
                    }
                }
                break;
            }
            self.pop(Command)?;
            if by_line && end == "\n" && !self.reads_on(mode) {
                self.event_newline = true;
                break;
            }
        }
        Ok(list)
    }
    fn sublist(&mut self) -> Result<Option<ListItem<'a>>> {
        let start = self.peek(Command)?.start;
        let first_doc = self.documents.len();
        let Some(first) = self.pipeline()? else {
            return Ok(None);
        };
        let mut rest = vec![];
        while matches!(self.peek(Command)?.raw, "&&" | "||") {
            let logic = if self.pop(Command)?.raw == "&&" {
                Logic::And
            } else {
                Logic::Or
            };
            let mut next = self.next_pipeline().within(logic_name(&logic));
            // In zsh an operator is inside the ones before it.
            if next.is_err() {
                for (outer, _) in rest.iter().rev() {
                    next = next.within(logic_name(outer));
                }
            }
            let Some(next) = next? else { break };
            rest.push((logic, next));
        }
        Ok(Some(ListItem {
            source: &self.lex.source[start..self.lex.pos],
            pending_documents: self
                .pending
                .iter()
                .copied()
                .filter(|i| *i >= first_doc)
                .collect(),
            first,
            rest,
            end: Terminator::Sync,
        }))
    }
    /// What follows `&&` or `||`, on another line if need be.
    fn next_pipeline(&mut self) -> Result<Option<Pipeline<'a>>> {
        self.separators()?;
        if self.can_start()? {
            self.pipeline()
        } else if matches!(self.peek(Command)?.raw, "&" | "&!" | "&|") {
            Err(self.command_error()?)
        } else {
            Ok(None)
        }
    }
    fn can_start(&mut self) -> Result<bool> {
        let t = self.peek(Command)?;
        Ok(match t.kind {
            Kind::Word => !reserved_end(self.keyword(t.syntax())),
            Kind::Operator => matches!(t.syntax(), "(" | "()"),
            Kind::End | Kind::Newline => false,
            _ => true,
        })
    }
    fn short_body(&mut self, plain_brace: bool) -> Result<List<'a>> {
        self.plain_brace = plain_brace;
        self.behind = Command;
        let result = if self.can_start()? {
            self.sublist().map(|item| item.into_iter().collect())
        } else {
            Ok(vec![])
        };
        self.plain_brace = false;
        result
    }
    fn pipeline(&mut self) -> Result<Option<Pipeline<'a>>> {
        let start = self.peek(Command)?.start;
        let first = self.peek(Command)?;
        let prefix = match self.keyword(first.syntax()) {
            "!" => Some(Prefix::Not),
            "coproc" => Some(Prefix::Coproc),
            _ => None,
        };
        if prefix.is_some() {
            self.pop(Command)?;
        }
        let mut commands = vec![];
        let mut pipes = vec![];
        if prefix.is_none() || self.can_start()? {
            if let Some(command) = self.command()? {
                commands.push(command);
            }
            while !commands.is_empty() && matches!(self.peek(Command)?.raw, "|" | "|&") {
                pipes.push(if self.pop(Command)?.raw == "|" {
                    Pipe::Stdout
                } else {
                    Pipe::StdoutStderr
                });
                let mut next = self.separators().and_then(|()| self.command());
                if next.is_err() {
                    for pipe in pipes.iter().rev() {
                        next = next.within(match pipe {
                            Pipe::Stdout => "pipe",
                            Pipe::StdoutStderr => "errpipe",
                        });
                    }
                }
                let Some(next) = next? else {
                    return Err(self.command_error()?);
                };
                commands.push(next);
            }
        }
        if commands.is_empty() && prefix.is_none() {
            return Ok(None);
        }
        Ok(Some(Pipeline {
            source: &self.lex.source[start..self.lex.pos],
            prefix,
            commands,
            pipes,
        }))
    }
    fn keyword(&self, s: &'a str) -> &'a str {
        if self.lex.options.disabled_words != 0
            && self.lex.options.disabled_words & zeta_lex::keyword_bit(s) != 0
        {
            ""
        } else {
            s
        }
    }
    fn command(&mut self) -> Result<Option<ast::Command<'a>>> {
        let start = self.peek(Command)?.start;
        let first_document = self.documents.len();
        let mut redirections = vec![];
        while self.peek(Command)?.kind == Kind::Redirection {
            redirections.push(self.redirect(Command)?);
        }
        let plain_brace = std::mem::take(&mut self.plain_brace);
        let t = self.peek(Command)?;
        let mut form = match self.keyword(t.syntax()) {
            word @ ("for" | "foreach" | "select") => {
                let name = match word {
                    "for" => "for",
                    "foreach" => "foreach",
                    _ => "select",
                };
                self.construct(name, |p| p.nested(Self::for_loop))?
            }
            "while" => self.construct("while", |p| p.nested(Self::while_loop))?,
            "until" => self.construct("until", |p| p.nested(Self::while_loop))?,
            "repeat" => self.construct("repeat", |p| p.nested(Self::repeat))?,
            "if" => self.nested(Self::if_command)?,
            "case" => self.construct("case", |p| p.nested(Self::case_command))?,
            "[[" => self.construct("cond", |p| p.nested(Self::test_command))?,
            "(" => self.construct("subsh", |p| {
                p.pop(Command)?;
                let list = p.nested(|p| p.list(&[")"]))?;
                p.expect(Command, ")")?;
                p.behind = Command;
                Ok(Form::Subshell(list))
            })?,
            "{" if !plain_brace => {
                let (body, always) = self.construct("cursh", |p| {
                    let body = p.nested(Self::braces)?;
                    p.behind = Command;
                    let always = p.eat(Command, "always")?;
                    if always {
                        p.separators()?;
                    }
                    Ok((body, always))
                })?;
                if always {
                    Form::Always {
                        body,
                        cleanup: self.construct("always", |p| {
                            let cleanup = p.nested(Self::braces)?;
                            p.behind = Command;
                            Ok(cleanup)
                        })?,
                    }
                } else {
                    Form::Group(body)
                }
            }
            "time" if !self.in_time => {
                self.pop(Command)?;
                self.in_time = true;
                self.behind = Command;
                let timed = if self.can_start()? {
                    self.nested(Self::pipeline)?.map(Box::new)
                } else {
                    None
                };
                self.in_time = false;
                Form::Time(timed)
            }
            "function" => {
                self.pop(Command)?;
                self.function(None)?
            }
            "()" => {
                self.pop(Command)?;
                self.function(Some(vec![]))?
            }
            _ if t.kind == Kind::Arithmetic => {
                self.pop(Command)?;
                self.behind = Command;
                Form::Arithmetic(&t.raw[2..t.raw.len() - 2])
            }
            _ => self.simple(&mut redirections, plain_brace)?,
        };
        let behind = self.behind;
        loop {
            let t = self.peek(behind)?;
            if t.kind == Kind::Redirection {
                redirections.push(self.redirect(behind)?);
            } else if let Form::Function {
                names, arguments, ..
            } = &mut form
                && names.is_empty()
                && t.kind == Kind::Word
                && !self.closing_brace(t)
            {
                arguments.push(self.pop(behind)?.raw);
            } else {
                break;
            }
        }
        // par_simple leaves isnull set when it consumed only NOCORRECT.
        if redirections.is_empty()
            && matches!(&form, Form::Simple(parts)
            if parts.iter().all(|p| matches!(p, Part::Precommand(w)
                if *w == "nocorrect" || w.contains("\\\n") && w.replace("\\\n", "") == "nocorrect")))
        {
            return Ok(None);
        }
        if let Form::Function {
            definition,
            documents,
            ..
        } = &mut form
        {
            *definition = &self.lex.source[start..self.lex.pos];
            *documents = first_document..self.documents.len();
        }
        Ok(Some(ast::Command {
            source: trim_command(&self.lex.source[start..self.lex.pos]),
            form,
            redirections,
        }))
    }
    fn braces(&mut self) -> Result<List<'a>> {
        self.expect(Command, "{")?;
        let body = self.list(&["}"])?;
        self.expect(Command, "}")?;
        Ok(body)
    }
    fn redirect(&mut self, c: Context) -> Result<Redirect<'a>> {
        let t = self.pop(c)?;
        let i = t.raw.find(['<', '>', '&']).unwrap();
        let operator = &t.raw[i..];
        let target = self.pop(if matches!(operator, "<<" | "<<-") {
            Delimiter
        } else {
            Argument
        })?;
        if target.kind != Kind::Word
            || self.closing_brace(target)
            || (operator == "<" && target.raw.starts_with(">("))
            || (matches!(operator, ">" | ">!" | ">|") && target.raw.starts_with("<("))
            || (matches!(operator, "<<" | "<<-") && target.raw.replace("\\\n", "").contains('\n'))
        {
            return Err(self.unexpected(target));
        }
        let document = if matches!(operator, "<<" | "<<-") {
            let i = self.documents.len();
            self.documents.push(HereDoc::from_source(
                self.lex.source,
                target.start..target.end,
                operator == "<<-",
                self.lex.options.rc_quotes,
                self.lex.encoding,
            ));
            self.pending.push(i);
            Some(i)
        } else {
            None
        };
        Ok(Redirect {
            fd: (i != 0).then_some(&t.raw[..i]),
            operator,
            target: target.raw,
            document,
        })
    }
    fn words(&mut self, newlines: bool) -> Result<Vec<&'a str>> {
        let mut words = vec![];
        loop {
            let t = self.peek(Argument)?;
            if newlines && matches!(t.raw, ";" | "\n") {
                self.pop(Argument)?;
            } else if t.kind == Kind::Word && !self.closing_brace(t) {
                words.push(self.pop(Argument)?.raw);
            } else {
                break;
            }
        }
        Ok(words)
    }
    fn function(&mut self, names: Option<Vec<&'a str>>) -> Result<Form<'a>> {
        self.construct("function", |p| p.nested(|p| p.function_body(names)))
    }
    fn function_body(&mut self, names: Option<Vec<&'a str>>) -> Result<Form<'a>> {
        let parens_form = names.is_some();
        let mut traced = false;
        let start = self.last.map_or(self.lex.pos, |last| last.end);
        let names = if let Some(names) = names {
            names
        } else {
            traced = self.eat(Argument, "-T")?;
            self.eat(Argument, "--")?;
            let mut names = vec![];
            loop {
                let t = self.peek(Argument)?;
                if t.kind != Kind::Word || t.raw == "{" || self.closing_brace(t) {
                    break;
                }
                names.push(self.pop(Argument)?.raw);
            }
            self.eat(Argument, "()")?;
            names
        };
        self.separators()?;
        let body = if self.peek(Command)?.raw == "{" {
            let body = self.braces()?;
            self.behind = Command;
            body
        } else if parens_form {
            if !self.can_start()? {
                let mut err = self.command_error()?;
                err.lines_from = Some(start);
                return Err(err);
            }
            let start = self.peek(Command)?.start;
            let Some(command) = self.command()? else {
                return Err(self.command_error()?);
            };
            vec![ListItem {
                source: &self.lex.source[start..self.lex.pos],
                pending_documents: vec![],
                first: Pipeline {
                    source: &self.lex.source[start..self.lex.pos],
                    prefix: None,
                    commands: vec![command],
                    pipes: vec![],
                },
                rest: vec![],
                end: Terminator::Sync,
            }]
        } else if self.lex.options.short_loops {
            self.short_body(false)?
        } else {
            return Err(self.command_error()?);
        };
        if names.is_empty() {
            self.behind = Argument;
        }
        let arguments = vec![];
        Ok(Form::Function {
            definition: "",
            documents: 0..0,
            names,
            traced,
            body,
            arguments,
        })
    }
    fn closing_brace(&self, token: Token<'a>) -> bool {
        token.raw.starts_with('}')
            && self.keyword(token.syntax()) == "}"
            && !self.lex.options.ignore_close_braces
            && !self.lex.options.ignore_braces
    }
    fn alias_at(&self, offset: usize) -> Option<&AliasSpan> {
        let i = self.aliases.partition_point(|span| span.end <= offset);
        self.aliases.get(i).filter(|span| span.start <= offset)
    }
    fn simple(
        &mut self,
        redirections: &mut Vec<Redirect<'a>>,
        plain_brace: bool,
    ) -> Result<Form<'a>> {
        let mut parts = vec![];
        let mut head = true;
        let mut declaration = false;
        loop {
            let c = if head {
                Command
            } else if declaration {
                Assignment
            } else {
                Argument
            };
            let t = self.peek(c)?;
            if t.kind == Kind::Redirection {
                redirections.push(self.redirect(c)?);
                continue;
            }
            if t.syntax() == "()" {
                if !parts
                    .iter()
                    .all(|p| matches!(p, Part::Word(_) | Part::Precommand(_)))
                    || (!self.lex.options.multi_func_def && parts.len() > 1)
                {
                    return Err(self.unexpected(t));
                }
                if !self.aliases.is_empty() {
                    let alias = parts.iter().find_map(|part| match part {
                        Part::Word(word) | Part::Precommand(word) => self
                            .alias_at(word.as_ptr() as usize - self.lex.source.as_ptr() as usize),
                        _ => None,
                    });
                    if let Some(alias) = alias
                        && !self
                            .alias_at(t.start)
                            .is_some_and(|current| current.start == alias.start)
                    {
                        return Err(Error::new(
                            t.start,
                            format!("{ALIAS_FUNCTION_ERROR} `{}'", alias.name),
                        ));
                    }
                }
                self.pop(c)?;
                return self.function(Some(
                    parts
                        .into_iter()
                        .filter_map(|p| match p {
                            Part::Word(w) | Part::Precommand(w) => Some(w),
                            _ => None,
                        })
                        .collect(),
                ));
            }
            if t.kind == Kind::Array {
                self.pop(c)?;
                let (name, append, _) = self
                    .lex
                    .options
                    .assignment(&t.raw[..t.raw.len() - 1])
                    .unwrap();
                let words = self.words(true).within("array")?;
                self.expect(Argument, ")").within("array")?;
                parts.push(Part::Assignment {
                    name,
                    append,
                    value: Value::Array(words),
                });
                continue;
            }
            if t.kind != Kind::Word
                || (head
                    && zeta_lex::reserved_word(self.keyword(t.syntax()))
                    && !matches!(
                        t.syntax(),
                        "nocorrect"
                            | "typeset"
                            | "local"
                            | "integer"
                            | "float"
                            | "export"
                            | "readonly"
                            | "declare"
                    )
                    && !(self.in_time && t.syntax() == "time")
                    && !(plain_brace && t.syntax() == "{"))
                || self.closing_brace(t)
            {
                self.behind = c;
                break;
            }
            let descriptor = t.raw.trim_end_matches("\\\n");
            if !head
                && !self.lex.options.ignore_braces
                && let Some(name) = descriptor
                    .strip_prefix('{')
                    .and_then(|s| s.strip_suffix('}'))
                && !name.is_empty()
                && name.chars().all(|c| c == '_' || c.is_alphanumeric())
            {
                self.pop(c)?;
                let next = self.peek(c)?;
                if next.kind == Kind::Redirection && next.raw.starts_with(['<', '>', '&']) {
                    let mut redirect = self.redirect(c)?;
                    redirect.fd = Some(descriptor);
                    redirections.push(redirect);
                } else {
                    parts.push(Part::Word(t.raw));
                }
                continue;
            }
            if (head || declaration)
                && let Some((name, append, value)) = self.lex.options.assignment(t.raw)
            {
                parts.push(Part::Assignment {
                    name,
                    append,
                    value: Value::Scalar(value),
                });
            } else if head && self.keyword(t.syntax()) == "nocorrect" {
                // This reserved word leaves the lexer in command position.
                parts.push(Part::Precommand(t.raw));
            } else if head && matches!(t.raw, "noglob" | "builtin" | "command" | "exec" | "-") {
                parts.push(Part::Precommand(t.raw));
                head = false;
            } else {
                if head {
                    declaration = matches!(
                        t.raw,
                        "typeset"
                            | "local"
                            | "integer"
                            | "float"
                            | "export"
                            | "readonly"
                            | "declare"
                            | "private"
                    )
                }
                head = false;
                parts.push(Part::Word(t.raw))
            }
            self.pop(c)?;
        }
        if head && matches!(self.peek(Command)?.raw, "&" | "&!" | "&|") {
            return Err(self.command_error()?);
        }
        if parts.is_empty() && redirections.is_empty() {
            return Err(self.command_error()?);
        }
        Ok(Form::Simple(parts))
    }
}
/// The text of a command without the blanks and continued lines behind it. A
/// blank that a backslash quotes belongs to the last word.
fn trim_command(mut text: &str) -> &str {
    loop {
        let cut = text.trim_end();
        let backslashes = cut.bytes().rev().take_while(|&b| b == b'\\').count();
        if backslashes % 2 == 0 {
            return cut;
        }
        match text[cut.len()..].chars().next() {
            Some('\n') => text = &cut[..cut.len() - 1],
            quoted => return &text[..cut.len() + quoted.map_or(0, char::len_utf8)],
        }
    }
}
#[test]
fn a_command_keeps_the_quoted_blank_at_its_end() {
    for (typed, text) in [
        ("print a  ", "print a"),
        ("print a\\ ", "print a\\ "),
        ("print a\\  ", "print a\\ "),
        ("print a\\\\ ", "print a\\\\"),
        ("print a\\\n", "print a"),
        ("{ print a }\\\n", "{ print a }"),
        ("{ print a } \\\n \\\n", "{ print a }"),
    ] {
        let source = format!("{typed}| read x");
        let script = parse(&source).unwrap();
        assert_eq!(script.list[0].first.commands[0].source, text, "{typed:?}");
    }
}
fn logic_name(logic: &Logic) -> &'static str {
    match logic {
        Logic::And => "cmdand",
        Logic::Or => "cmdor",
    }
}
fn reserved_end(s: &str) -> bool {
    matches!(
        s,
        "then" | "elif" | "else" | "fi" | "do" | "done" | "end" | "esac" | "}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d02_only_single_names_bind_output_descriptors() {
        for (pair, fd) in [("{a,b}", "{channel}"), ("{first,last}", "{fd_2}")] {
            let source = format!("print {pair}>out; exec {fd}>file");
            let script = parse(&source).unwrap();
            let print = &script.list[0].first.commands[0];
            assert_eq!(
                print.form,
                Form::Simple(vec![Part::Word("print"), Part::Word(pair)])
            );
            assert_eq!(print.redirections.len(), 1);
            assert_eq!(print.redirections[0].fd, None);
            assert_eq!(print.redirections[0].target, "out");
            let exec = &script.list[1].first.commands[0];
            assert_eq!(exec.redirections.len(), 1);
            assert_eq!(exec.redirections[0].fd, Some(fd));
            assert_eq!(exec.redirections[0].target, "file");
        }
    }

    #[test]
    fn nocorrect_is_an_enabled_reserved_word_only_at_command_head() {
        let source = "no\\\ncorrect command -v print; print nocorrect";
        let script = parse(source).unwrap();
        let bytes = binary::encode(source, &script).unwrap();
        assert_eq!(binary::decode(source, &bytes).unwrap(), script);
        assert!(parse("no\\\ncorrect").unwrap().list.is_empty());
        assert_eq!(
            script.list[0].first.commands[0].form,
            Form::Simple(vec![
                Part::Precommand("no\\\ncorrect"),
                Part::Precommand("command"),
                Part::Word("-v"),
                Part::Word("print"),
            ])
        );
        assert_eq!(
            script.list[1].first.commands[0].form,
            Form::Simple(vec![Part::Word("print"), Part::Word("nocorrect")])
        );
    }

    #[test]
    fn disabled_nocorrect_is_an_ordinary_command() {
        let options = Options {
            disabled_words: zeta_lex::keyword_bit("nocorrect"),
            ..Options::default()
        };
        let script = parse_with("nocorrect exec", options).unwrap();
        assert_eq!(
            script.list[0].first.commands[0].form,
            Form::Simple(vec![Part::Word("nocorrect"), Part::Word("exec")])
        );
    }
}

#[cfg(test)]
#[path = "../../zeta-exec/src/tests/parser_malformed.rs"]
mod parser_malformed;
