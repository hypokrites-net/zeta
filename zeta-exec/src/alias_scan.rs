//! Command aliases expand while a line is read, at token boundaries.
//! A raw spelling is the alias key, so a quoted word does not match the
//! unquoted name. POSIX_ALIASES also leaves reserved words as syntax.
//! Each alias stays blocked until its replacement and all nested replacements
//! have been scanned.

use super::{bounds::MEMORY, *};
use std::collections::VecDeque;
use zeta_lex::heredoc::HereDoc;
use zeta_lex::{Context, Kind, substitution_starts};

const MAX_FRAMES: usize = 1024;
/// Words that aliases may add to a text: a chain of aliases that each name the
/// next one twice has no other end.
const MAX_ADDED: usize = 1_000_000;

struct Frame {
    text: String,
    pos: usize,
    /// This frame is alias text, as opposed to an inserted separator.
    alias: Option<Vec<u8>>,
}

enum ForHeader {
    None,
    Names,
    /// A line behind the names, with `in` or the body.
    Line,
    /// What follows `in`, up to the end of the line.
    Words,
    /// What stands in parentheses, on one or more lines.
    List,
}

enum CaseStage {
    Subject,
    Header,
    Pattern,
    /// Behind a pattern that is one word with its own parentheses. The body
    /// begins here unless there is more of the pattern.
    Wrapped,
    Body,
}

enum CaseAction {
    Subject,
    Header,
    Pattern(&'static str),
    Body(&'static str),
}

struct Case {
    stage: CaseStage,
    close: &'static str,
    /// How many braces were open before.
    braces: usize,
}

struct Cursor {
    command: bool,
    /// Between the parentheses of `name=(...)`, whose words and newlines
    /// start no command.
    array: bool,
    function_names: bool,
    /// Inside `[[ ]]`. The word that opens it can be disabled.
    condition: bool,
    conditions: bool,
    /// Whether `}` is a reserved word behind arguments too.
    braces: bool,
    /// The next brace opens a function without a name.
    anonymous: bool,
    /// The open braces: arguments follow those of a function without a name,
    /// another command can follow the others.
    open_braces: Vec<bool>,
    taking_target: bool,
    saved_command: bool,
    heredoc_tabs: Option<bool>,
    pending: VecDeque<HereDoc>,
    for_header: ForHeader,
    repeat_count: bool,
    case_stack: Vec<Case>,
    rc_quotes: bool,
    encoding: SourceEncoding,
}

pub(super) fn expand(
    shell: &Shell<'_>,
    source: &str,
    encoding: SourceEncoding,
    location: (&str, usize),
) -> Result<Option<String>> {
    scan(shell, source, encoding, None, location, &mut None)
}

/// Expand a bounded input prefix and record where its physical newlines land.
pub(super) fn expand_event_prefix(
    shell: &Shell<'_>,
    source: &str,
    encoding: SourceEncoding,
    location: (&str, usize),
    boundaries: &mut Vec<(usize, usize)>,
) -> Result<Option<String>> {
    scan(
        shell,
        source,
        encoding,
        None,
        location,
        &mut Some(boundaries),
    )
}

// A speculative scan inside $(...) only commits aliases that change where
// the caller's tokens end. Ordinary aliases are looked up again at execution.
fn scan(
    shell: &Shell<'_>,
    source: &str,
    encoding: SourceEncoding,
    mut boundary: Option<&mut usize>,
    location: (&str, usize),
    event_boundaries: &mut Option<&mut Vec<(usize, usize)>>,
) -> Result<Option<String>> {
    let options = shell.parser_options();
    let mut cursor = Cursor {
        command: true,
        array: false,
        function_names: false,
        condition: false,
        conditions: options.disabled_words & zeta_lex::keyword_bit("[[") == 0,
        braces: !options.ignore_braces && !options.ignore_close_braces,
        anonymous: false,
        open_braces: Vec::new(),
        taking_target: false,
        saved_command: true,
        heredoc_tabs: None,
        pending: VecDeque::new(),
        for_header: ForHeader::None,
        repeat_count: false,
        case_stack: Vec::new(),
        rc_quotes: options.rc_quotes,
        encoding,
    };
    let mut frames = vec![Frame {
        text: source.to_string(),
        pos: 0,
        alias: None,
    }];
    let mut output = String::new();
    let mut changed = false;
    let mut steps = 0usize;
    let mut split_math = Vec::new();
    let mut parens = 0usize;
    let mut alias_start = (0, 0);
    let check_functions = boundary.is_none()
        && shell.options.contains_id(opt!("exec"))
        && !shell.options.contains_id(opt!("aliasfuncdef"));
    let mut alias_spans = Vec::<zeta_parse::AliasSpan>::new();
    let mut function_header = false;
    let mut probe_bytes = 0usize;
    let mut root_delta = 0isize;
    // Preserve ordinary aliases for execution, even between two replacements
    // that each consume a delimiter from the caller.
    let mut committed = String::new();
    let probe = boundary.is_none()
        && shell
            .aliases
            .values()
            .chain(shell.global_aliases.values())
            .any(|v| v.iter().any(|b| matches!(b, b'(' | b')' | b'`' | b'{')));
    loop {
        pop_finished(&mut frames);
        if frames.is_empty() {
            break;
        }
        steps += 1;
        if steps > source.len() + MAX_ADDED || output.len() > MEMORY {
            return Err(Fault::error("alias expansion too large"));
        }
        let context = cursor.context();
        let mut token = look(&frames, context, options, encoding);
        if probe && !token.as_ref().is_ok_and(|t| !t.raw.contains('$')) {
            let mut resume = 0;
            loop {
                let combined;
                let tail = if frames.len() == 1 {
                    &frames[0].text[frames[0].pos..]
                } else {
                    combined = joined(&frames);
                    &combined
                };
                let limit = token.as_ref().map_or(tail.len(), |t| t.end);
                let Some(start) = substitution_starts(&tail[..limit])
                    .find(|&at| at > resume && !tail[at..].starts_with('('))
                else {
                    break;
                };
                resume = start;
                // Each speculative scan owns a copy of the remaining input.
                // Bound total work even for a word with many substitutions.
                probe_bytes = probe_bytes.saturating_add(tail.len() - start);
                if probe_bytes > MEMORY {
                    return Err(Fault::error("alias expansion too large"));
                }
                let mut consumed = 0;
                let Some(body) = scan(
                    shell,
                    &tail[start..],
                    encoding,
                    Some(&mut consumed),
                    location,
                    &mut None,
                )?
                else {
                    continue;
                };
                if tail.len() - consumed + body.len() > MEMORY {
                    return Err(Fault::error("alias expansion too large"));
                }
                resume = start + body.len();
                let root_len = frames[0].text.len();
                replace_body(&mut frames, start, consumed, &body);
                root_delta += frames[0].text.len() as isize - root_len as isize;
                token = look(&frames, context, options, encoding);
                changed = true;
            }
        }
        let seen = match token {
            Ok(seen) => seen,
            Err(_) if boundary.is_some() => break,
            // The parser normally locates the end of $(...). When aliases
            // supply grammar tokens the body may not parse until expanded.
            Err(_) if frames.len() == 1 && frames[0].alias.is_none() => {
                let tail = &frames[0].text[frames[0].pos..];
                let line = location.1 + output.bytes().filter(|&b| b == b'\n').count();
                if let Some((start, end, body)) =
                    expand_substitution(shell, tail, encoding, (location.0, line))?
                {
                    output.push_str(&tail[..start]);
                    output.push_str(&body);
                    frames[0].pos += end;
                    cursor.command = false;
                    changed = true;
                    continue;
                }
                return Ok(changed.then(|| output + tail));
            }
            Err(_) if !changed => return Ok(None),
            // The parser finds the same fault, and knows where it is and
            // whether more input mends it.
            Err(_) => return Ok(Some(output + &joined(&frames))),
        };
        if seen.kind == Kind::End {
            output.push_str(&seen.gap);
            break;
        }
        if seen.end == seen.start {
            return Err(Fault::error("alias expansion too large"));
        }
        if let Some(end) = boundary.as_deref_mut() {
            let root = &frames[0];
            let inserted = frames[1..]
                .iter()
                .map(|f| f.text.len() - f.pos)
                .sum::<usize>();
            if seen.start < inserted && seen.end > inserted {
                committed.push_str(&source[*end..alias_start.0]);
                committed.push_str(&output[alias_start.1..]);
                committed.push_str(&seen.gap);
                committed.push_str(&seen.raw);
                *end = root.pos + seen.end - inserted;
                consume(&mut frames, seen.end);
                cursor.note(&seen);
                continue;
            }
            if seen.kind == Kind::Operator {
                match seen.raw.as_str() {
                    ")" if cursor.array => {}
                    "(" => parens += 1,
                    ")" if parens > 0 => parens -= 1,
                    ")" if cursor.case_stack.is_empty() => {
                        if seen.start < inserted {
                            // zsh retains the spelling read before the alias
                            // supplied the substitution terminator.
                            if output.len() == alias_start.1 {
                                break;
                            }
                            committed.push_str(&source[*end..root.pos]);
                            *end = root.pos;
                            committed.push_str(&output[alias_start.1..]);
                            committed.push_str(&joined(&frames[1..]));
                            break;
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
        if context == Context::Command && seen.raw == "(" && !seen.next_blank {
            split_math.push(output.len() + seen.gap.len());
        }
        let alias_more = consume(&mut frames, seen.start);
        pop_finished(&mut frames);
        let key = word::bytes(&seen.raw, encoding);
        let replacement = shell
            .global_aliases
            .get(&key)
            .map(|v| (v, false))
            .or_else(|| {
                if !cursor.can_expand(seen.kind, alias_more) || !shell.alias_eligible(&seen.raw) {
                    return None;
                }
                if let Some(v) = shell.aliases.get(&key) {
                    return Some((v, false));
                }
                if !cursor.command || seen.raw.contains(['\\', '\'', '"', '`']) {
                    return None;
                }
                let dot = key.iter().rposition(|&b| b == b'.')?;
                if dot == 0 {
                    return None;
                }
                shell.suffix_aliases.get(&key[dot + 1..]).map(|v| (v, true))
            });
        if let Some((value, suffix)) = replacement
            && !frames.iter().any(|f| f.alias.as_ref() == Some(&key))
        {
            if frames.len() >= MAX_FRAMES {
                return Err(Fault::error("alias expansion too large"));
            }
            output.push_str(&seen.gap);
            if frames.len() == 1 {
                alias_start = (frames[0].pos, output.len());
                if check_functions {
                    alias_spans.push(zeta_parse::AliasSpan {
                        start: output.len(),
                        end: output.len(),
                        name: String::from_utf8_lossy(&key).into_owned(),
                    });
                }
            }
            consume(&mut frames, seen.raw.len());
            if !seen.next_blank {
                frames.push(Frame {
                    text: " ".to_string(),
                    pos: 0,
                    alias: None,
                });
            }
            let mut text = zeta_parse::decode_source(value).to_string();
            if suffix {
                text.push(' ');
                text.push_str(&seen.raw);
            }
            if !text.is_empty() {
                frames.push(Frame {
                    text,
                    pos: 0,
                    alias: Some(key),
                });
            }
            changed = true;
            continue;
        }
        output.push_str(&seen.gap);
        output.push_str(&seen.raw);
        if check_functions {
            function_header |= seen.function_header;
            if frames.iter().any(|frame| frame.alias.is_some())
                && let Some(span) = alias_spans.last_mut()
            {
                span.end = output.len();
            }
        }
        let root_before = frames[0].pos;
        consume(&mut frames, seen.raw.len());
        if seen.kind == Kind::Array {
            cursor.array = true;
            cursor.command = false;
        } else if cursor.array {
            if seen.kind == Kind::Operator && seen.raw == ")" {
                // More assignments or the command itself can follow.
                cursor.array = false;
                cursor.command = true;
            }
        } else if !(context == Context::Command && options.assignment(&seen.raw).is_some()) {
            cursor.note(&seen);
        }
        if seen.kind == Kind::Newline {
            cursor.drain_heredocs(&mut frames, &mut output)?;
            if let Some(boundaries) = event_boundaries
                && frames[0].pos > root_before
            {
                boundaries.push((
                    output.len(),
                    frames[0].pos.saturating_add_signed(-root_delta),
                ));
            }
        }
    }
    if boundary.is_some() {
        return Ok((!committed.is_empty()).then_some(committed));
    }
    if !changed {
        return Ok(None);
    }
    if function_header
        && !alias_spans.is_empty()
        && let Some(error) = zeta_parse::alias_function_error(
            &output,
            encoding,
            options,
            &alias_spans,
            event_boundaries.is_some(),
        )
    {
        let (name, start) = location;
        let line = start
            + output[..error.offset]
                .bytes()
                .filter(|&b| b == b'\n')
                .count();
        return Err(Fault {
            location: Some((name.into(), line)),
            ..Fault::error(error.message)
        });
    }
    // A failed arithmetic scan falls back to two subshells. Expanding
    // their contents must not turn the opening tokens back into arithmetic.
    for at in split_math {
        if let Some(rest) = output.get(at..).filter(|s| s.starts_with("(("))
            && zeta_parse::next_token(rest, Context::Command, options, encoding)
                .is_ok_and(|t| t.kind == Kind::Arithmetic)
        {
            return Err(Fault::error("parse error in arithmetic expression"));
        }
    }
    Ok(Some(output))
}

fn expand_substitution(
    shell: &Shell<'_>,
    text: &str,
    encoding: SourceEncoding,
    location: (&str, usize),
) -> Result<Option<(usize, usize, String)>> {
    if let Some(start) = substitution_starts(text).next()
        && let Some(end) = match expansion::balanced(&text[start - 1..], '(', ')') {
            Ok(n) => Some(start + n - 2),
            // An alias in a typed one can ask for more itself.
            Err(_) => shell
                .options
                .contains_id(opt!("interactive"))
                .then_some(text.len()),
        }
    {
        let body = &text[start..end];
        // Do not recurse on malformed or deeply nested substitutions.
        if substitution_starts(body).next().is_none()
            && let Some(expanded) = expand(
                shell,
                body,
                encoding,
                (
                    location.0,
                    location.1 + text[..start].bytes().filter(|&b| b == b'\n').count(),
                ),
            )?
        {
            return Ok(Some((start, end, expanded)));
        }
    }
    Ok(None)
}

impl Shell<'_> {
    fn alias_eligible(&self, raw: &str) -> bool {
        if self.options.contains("posixaliases")
            && (zeta_lex::reserved_word(raw) || raw.contains(['\\', '\'', '"', '`', '$']))
        {
            return false;
        }
        if self.parser_options().assignment(raw).is_some() {
            return false;
        }
        true
    }
}

struct Seen {
    kind: Kind,
    start: usize,
    end: usize,
    raw: String,
    gap: String,
    next_blank: bool,
    function_header: bool,
}

fn look(
    frames: &[Frame],
    context: Context,
    options: zeta_parse::Options,
    encoding: SourceEncoding,
) -> zeta_parse::Result<Seen> {
    let owned;
    let text = if frames.len() == 1 {
        &frames[0].text[frames[0].pos..]
    } else {
        owned = joined(frames);
        owned.as_str()
    };
    let token = zeta_parse::next_token(text, context, options, encoding)?;
    let next_blank = text[token.end..]
        .chars()
        .next()
        .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
    Ok(Seen {
        kind: token.kind,
        start: token.start,
        end: token.end,
        raw: token.raw.to_string(),
        gap: text[..token.start].to_string(),
        next_blank,
        function_header: token.syntax() == "()",
    })
}

// The opener and the first command may both come from alias text.
// Keep its frame active while reading the replacement, consuming only
// the overlapping bytes from each subsequent frame.
fn replace_body(frames: &mut [Frame], mut start: usize, mut len: usize, mut body: &str) {
    for frame in frames.iter_mut().rev() {
        let available = frame.text.len() - frame.pos;
        if start >= available {
            start -= available;
            continue;
        }
        let at = frame.pos + start;
        let take = len.min(available - start);
        frame.text.replace_range(at..at + take, body);
        len -= take;
        if len == 0 {
            return;
        }
        body = "";
        start = 0;
    }
}

fn joined(frames: &[Frame]) -> String {
    let mut out = String::new();
    for frame in frames.iter().rev() {
        out.push_str(&frame.text[frame.pos..]);
    }
    out
}

fn pop_finished(frames: &mut Vec<Frame>) {
    while frames
        .last()
        .is_some_and(|frame| frame.pos >= frame.text.len())
    {
        frames.pop();
    }
}

/// Advance `n` bytes from the top frame. A finished alias whose text ends
/// with a space makes the following word eligible.
fn consume(frames: &mut Vec<Frame>, mut n: usize) -> bool {
    let mut alias_more = false;
    while n > 0 {
        let Some(frame) = frames.last_mut() else {
            break;
        };
        let avail = frame.text.len() - frame.pos;
        if n >= avail {
            alias_more |= frame.alias.is_some() && frame.text.ends_with(' ');
        }
        // The last word may itself expand. Keep its parent on the stack
        // under the replacement until the next token boundary.
        if n <= avail {
            frame.pos += n;
            break;
        }
        n -= avail;
        frames.pop();
    }
    alias_more
}

impl Cursor {
    fn context(&self) -> Context {
        let command = match self.for_header {
            // `for x (...)` and `for ((...))` have their parentheses here.
            ForHeader::Names => true,
            ForHeader::None | ForHeader::Line => {
                self.command && !self.repeat_count && !self.case_hides_command()
            }
            ForHeader::Words | ForHeader::List => false,
        };
        if self.taking_target && self.heredoc_tabs.is_some() {
            Context::Delimiter
        } else if command && !self.taking_target {
            Context::Command
        } else {
            Context::Argument
        }
    }

    fn case_hides_command(&self) -> bool {
        self.case_stack.last().is_some_and(|case| {
            matches!(
                case.stage,
                CaseStage::Subject | CaseStage::Header | CaseStage::Pattern
            )
        })
    }

    fn can_expand(&self, kind: Kind, alias_more: bool) -> bool {
        kind == Kind::Word
            && !self.taking_target
            && !self.repeat_count
            && matches!(self.for_header, ForHeader::None | ForHeader::Line)
            && !self.case_hides_command()
            && (self.command || alias_more)
    }

    fn note(&mut self, seen: &Seen) {
        // After the function keyword, names are arguments until the body
        // opens. Resume command alias lookup for its first command.
        if self.function_names {
            if seen.kind == Kind::Word && seen.raw != "{" {
                self.anonymous = false;
                return;
            }
            self.function_names = false;
            self.command = true;
        }
        if self.taking_target {
            if let Some(tabs) = self.heredoc_tabs.take() {
                self.pending.push_back(HereDoc::with_encoding(
                    &seen.raw,
                    tabs,
                    self.rc_quotes,
                    self.encoding,
                ));
            }
            self.taking_target = false;
            self.command = self.saved_command;
            return;
        }
        if self.condition && seen.kind != Kind::Redirection {
            self.condition = seen.raw != "]]";
            self.command = !self.condition;
            return;
        }
        if let Some(case) = self.case_stack.last_mut()
            && matches!(case.stage, CaseStage::Wrapped)
        {
            case.stage = if matches!(seen.raw.as_str(), "|" | ")") {
                CaseStage::Pattern
            } else {
                CaseStage::Body
            };
        }
        match seen.kind {
            Kind::Newline => self.note_newline(),
            Kind::Redirection => {
                let operator = seen.raw.trim_start_matches(|c: char| c.is_ascii_digit());
                self.saved_command = self.command;
                self.taking_target = true;
                self.heredoc_tabs = match operator {
                    "<<" => Some(false),
                    "<<-" => Some(true),
                    _ => None,
                };
            }
            Kind::Operator => self.note_operator(&seen.raw),
            Kind::Word | Kind::Array | Kind::Arithmetic => self.note_word(seen.kind, &seen.raw),
            Kind::End => {}
        }
    }

    fn note_newline(&mut self) {
        if matches!(self.for_header, ForHeader::Words) {
            self.for_header = ForHeader::None;
        }
        if matches!(self.for_header, ForHeader::Names) {
            self.for_header = ForHeader::Line;
        }
        let suppressed = matches!(self.for_header, ForHeader::List)
            || self.case_stack.last().is_some_and(|case| {
                matches!(
                    case.stage,
                    CaseStage::Subject | CaseStage::Header | CaseStage::Pattern
                )
            });
        self.command = !suppressed;
    }

    fn note_operator(&mut self, raw: &str) {
        if let Some(case) = self.case_stack.last_mut() {
            match (&case.stage, raw) {
                (CaseStage::Pattern, ")") => {
                    case.stage = CaseStage::Body;
                    self.command = true;
                    return;
                }
                (CaseStage::Pattern, "|") => {
                    self.command = false;
                    return;
                }
                (CaseStage::Body, ";;" | ";&" | ";|") => {
                    case.stage = CaseStage::Pattern;
                    self.command = false;
                    return;
                }
                (CaseStage::Header, "(") => {
                    case.stage = CaseStage::Pattern;
                    self.command = false;
                    return;
                }
                _ => {}
            }
        }
        if matches!(self.for_header, ForHeader::Names) && raw == "(" {
            self.for_header = ForHeader::List;
            self.command = false;
            return;
        }
        if matches!(self.for_header, ForHeader::Line) {
            self.for_header = ForHeader::None;
        }
        if raw == "()" {
            self.anonymous = self.command;
        }
        if matches!(self.for_header, ForHeader::List) && raw != ")" {
            return;
        }
        if matches!(self.for_header, ForHeader::Words | ForHeader::List) && matches!(raw, ";" | ")")
        {
            self.for_header = ForHeader::None;
            self.command = true;
            return;
        }
        self.command = matches!(
            raw,
            ";" | "&" | "|" | "||" | "&&" | "|&" | "&!" | "&|" | "(" | "()" | ")"
        );
    }

    fn note_word(&mut self, kind: Kind, raw: &str) {
        let case_action = self.case_stack.last().map(|case| match case.stage {
            CaseStage::Subject => CaseAction::Subject,
            CaseStage::Header => CaseAction::Header,
            CaseStage::Pattern => CaseAction::Pattern(case.close),
            CaseStage::Wrapped | CaseStage::Body => CaseAction::Body(case.close),
        });
        match case_action {
            Some(CaseAction::Subject) => {
                self.case_stack.last_mut().unwrap().stage = CaseStage::Header;
                self.command = false;
                return;
            }
            Some(CaseAction::Header) => {
                let case = self.case_stack.last_mut().unwrap();
                if raw == "in" {
                    case.stage = CaseStage::Pattern;
                } else if raw == "{" {
                    case.stage = CaseStage::Pattern;
                    case.close = "}";
                }
                self.command = false;
                return;
            }
            Some(CaseAction::Pattern(close)) => {
                if raw == close {
                    self.case_stack.pop();
                    self.command = true;
                } else if raw.starts_with('(') && raw.ends_with(')') {
                    self.case_stack.last_mut().unwrap().stage = CaseStage::Wrapped;
                    self.command = true;
                } else {
                    self.command = false;
                }
                return;
            }
            Some(CaseAction::Body(close))
                if raw == close
                    && if close == "}" && self.braces {
                        self.case_stack.last().unwrap().braces == self.open_braces.len()
                    } else {
                        self.command
                    } =>
            {
                self.case_stack.pop();
                self.command = true;
                return;
            }
            Some(CaseAction::Body(_)) | None => {}
        }
        if self.repeat_count {
            self.repeat_count = false;
            self.command = true;
            return;
        }
        match self.for_header {
            ForHeader::Names if kind == Kind::Arithmetic => {
                self.for_header = ForHeader::None;
                self.command = true;
                return;
            }
            ForHeader::Names => {
                if raw == "in" {
                    self.for_header = ForHeader::Words;
                } else if matches!(raw, "do" | "{" | "end") {
                    self.for_header = ForHeader::None;
                    self.command = true;
                    if raw == "{" {
                        self.open_braces.push(false);
                    }
                    return;
                }
                self.command = false;
                return;
            }
            ForHeader::Words => {
                if matches!(raw, "do" | "{" | "end") {
                    self.for_header = ForHeader::None;
                    self.command = true;
                    if raw == "{" {
                        self.open_braces.push(false);
                    }
                } else {
                    self.command = false;
                }
                return;
            }
            ForHeader::Line => {
                self.for_header = ForHeader::None;
                if raw == "in" {
                    self.for_header = ForHeader::Words;
                    self.command = false;
                    return;
                }
            }
            ForHeader::List => return,
            ForHeader::None => {}
        }
        if raw == "}" && self.braces {
            self.command = !self.open_braces.pop().unwrap_or_default();
            return;
        }
        if !self.command {
            return;
        }
        let anonymous = std::mem::take(&mut self.anonymous);
        if raw == "{" {
            self.open_braces.push(anonymous);
            return;
        }
        if raw == "[[" && self.conditions {
            self.condition = true;
            self.command = false;
            return;
        }
        if raw == "function" {
            self.function_names = true;
            self.anonymous = true;
            self.command = false;
            return;
        }
        if raw == "case" {
            self.case_stack.push(Case {
                stage: CaseStage::Subject,
                close: "esac",
                braces: self.open_braces.len(),
            });
            self.command = false;
            return;
        }
        if matches!(raw, "for" | "foreach" | "select") {
            self.for_header = ForHeader::Names;
            self.command = false;
            return;
        }
        if raw == "repeat" {
            self.repeat_count = true;
            self.command = false;
            return;
        }
        self.command = kind == Kind::Arithmetic || keeps_command(raw);
    }

    fn drain_heredocs(&mut self, frames: &mut Vec<Frame>, output: &mut String) -> Result<()> {
        while let Some(mut doc) = self.pending.pop_front() {
            let rest = joined(frames);
            let end = doc.read(&rest, 0);
            if end == 0 {
                break;
            }
            if output.len() + end > MEMORY {
                return Err(Fault::error("alias expansion too large"));
            }
            output.push_str(&rest[..end]);
            consume(frames, end);
        }
        Ok(())
    }
}

/// Of the precommand modifiers only `nocorrect` is a reserved word: what
/// follows `noglob` or `command` is no longer the place of a command.
fn keeps_command(raw: &str) -> bool {
    matches!(
        raw,
        "!" | "coproc"
            | "time"
            | "nocorrect"
            | "if"
            | "elif"
            | "then"
            | "else"
            | "while"
            | "until"
            | "do"
            | "{"
            | "esac"
            | "end"
            | "}"
            | "always"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_alias_positions_and_controls() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"alias -g G=value P=print", "setup", &fds)
            .unwrap();
        for (source, expected) in [
            ("P G mid G | P G", "print value mid value | print value"),
            ("P >G G 2>>G < G", "print >value value 2>>value < value"),
            (r#"P 'G' "G" \G Gx"#, r#"print 'G' "G" \G Gx"#),
        ] {
            assert_eq!(
                sh.alias_input(source.as_bytes()).unwrap().as_ref(),
                expected.as_bytes()
            );
        }
        sh.evaluate(b"unalias 'G'", "remove", &fds).unwrap();
        assert_eq!(sh.alias_input(b"P G").unwrap().as_ref(), b"print G");
        sh.evaluate(b"setopt NO_ALIASES", "disable", &fds).unwrap();
        assert_eq!(sh.alias_input(b"P P").unwrap().as_ref(), b"P P");
    }

    #[test]
    fn global_alias_recursion_and_trailing_space() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"alias -g A=B B='one A ' S='self S' gap=' '; alias tail=expanded",
            "setup",
            &fds,
        )
        .unwrap();
        let expanded = sh.alias_input(b"print gap gap A tail S S A tail").unwrap();
        assert_eq!(
            String::from_utf8_lossy(&expanded)
                .split_whitespace()
                .collect::<Vec<_>>(),
            [
                "print", "one", "A", "expanded", "self", "S", "self", "S", "one", "A", "expanded"
            ]
        );
    }
}
