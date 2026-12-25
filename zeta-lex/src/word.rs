// Follows zsh Src/lex.c; zsh's licence applies, see THIRD-PARTY-NOTICES.md.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DollarContext {
    Word(usize),
    Parameter,
    DoubleQuote,
    Arithmetic,
    HereDoc,
}

const ARITHMETIC_ERROR: &str = "parse error in arithmetic expression";

impl Lexer<'_> {
    /// Advance over one word character, escape, quoted string or substitution.
    pub fn word_part_end(mut self) -> Result<usize> {
        let start = self.pos;
        match self.bump() {
            Some(c @ ('\'' | '"' | '`')) => self.quote(c, false, 0)?,
            Some('$') => self.dollar(0, DollarContext::Word(start))?,
            Some('\\') => {
                self.bump();
            }
            _ => {}
        }
        Ok(self.pos)
    }
    /// Advance over a parameter expansion as the lexer reads it inside double
    /// quotes: a single quote is an ordinary character there.
    pub fn quoted_part_end(mut self) -> Result<usize> {
        self.bump();
        self.dollar(0, DollarContext::DoubleQuote)?;
        Ok(self.pos)
    }
    fn quote(&mut self, quote: char, ansi: bool, depth: usize) -> Result<()> {
        self.quoted(quote, ansi, depth).within(match quote {
            '"' => "dquote",
            '`' => "bquote",
            _ => "quote",
        })
    }
    fn quoted(&mut self, quote: char, ansi: bool, depth: usize) -> Result<()> {
        self.check_depth(depth)?;
        while let Some(c) = self.bump() {
            if c == quote {
                if quote == '\'' && !ansi && self.options.rc_quotes && self.rest().starts_with('\'')
                {
                    self.pos += 1;
                    continue;
                }
                return Ok(());
            }
            if c == '\\' && (quote != '\'' || ansi) {
                self.bump();
            } else if c == '\n' && self.options.csh_junkie_quotes {
                if quote == '\'' && self.source[..self.pos - 1].ends_with('\\') {
                    continue;
                }
                return Err(Error {
                    newline: true,
                    ..Error::new(self.pos - 1, format!("unmatched {quote}"))
                });
            } else if quote == '"' && c == '$' {
                self.dollar(depth, DollarContext::DoubleQuote)?;
            } else if quote == '"' && c == '`' {
                self.quote('`', false, depth)?;
            }
        }
        Err(self.ended(|| format!("unmatched {quote}")))
    }
    /// gethere scans an unquoted body like double-quoted input, except that
    /// both quote characters themselves are literal at the outermost level.
    pub fn here_expansions(&mut self) -> Result<()> {
        while let Some(c) = self.bump() {
            match c {
                '$' => self.dollar(0, DollarContext::HereDoc)?,
                '`' => self.quote('`', false, 0)?,
                '\\' => {
                    self.bump();
                }
                _ => {}
            }
        }
        Ok(())
    }
    /// What the end of the source is in the middle of a word.
    fn ended<M: Into<String>>(&self, message: impl FnOnce() -> M) -> Error {
        if self.options.asks {
            Error::more(self.pos)
        } else {
            Error::new(self.pos, message())
        }
    }
    fn expansion_error(&self, mut err: Error, context: DollarContext) -> Error {
        if err.passes() {
            return err;
        }
        let outer = match context {
            DollarContext::Word(start) => {
                Error::near(err.offset, &self.source[start..], self.encoding).message
            }
            DollarContext::Parameter => "closing brace expected".into(),
            DollarContext::DoubleQuote => "unmatched \"".into(),
            DollarContext::HereDoc => "parse error".into(),
            DollarContext::Arithmetic => return err,
        };
        if err.incomplete {
            err.message = outer;
            err.incomplete = matches!(context, DollarContext::Word(_));
        } else {
            err.context = Some((err.offset, outer));
        }
        err
    }
    fn command_sub(&mut self, depth: usize, context: DollarContext) -> Result<()> {
        self.check_depth(depth + 1)?;
        self.pos = (self.substitution)(Lexer {
            depth: self.depth + depth + 1,
            ..*self
        })
        .within("cmdsubst")
        .map_err(|e| self.expansion_error(e, context))?;
        Ok(())
    }
    fn dollar(&mut self, depth: usize, context: DollarContext) -> Result<()> {
        self.check_depth(depth)?;
        let unquoted = matches!(context, DollarContext::Word(_) | DollarContext::Parameter);
        if unquoted {
            let joined = self.rest().trim_start_matches("\\\n");
            if joined.starts_with('(') {
                self.pos += self.rest().len() - joined.len();
            }
        }
        if self.rest().starts_with("((") {
            match self.try_arithmetic(depth + 1).within("mathsubst") {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(mut err) => {
                    err.incomplete = true;
                    let mut err = self.expansion_error(err, context);
                    err.incomplete = false;
                    return Err(err);
                }
            }
        }
        match self.rest().chars().next() {
            Some('(') => {
                self.pos += 1;
                self.command_sub(depth, context)?;
            }
            Some('{') => {
                self.pos += 1;
                if !unquoted {
                    self.quoted_parameter(depth + 1, context)
                } else {
                    let nest_braces = !self.options.ignore_braces
                        || self.rest().starts_with([' ', '\t', '|', '{']);
                    self.balanced('}', depth + 1, nest_braces)
                }
                .within("braceparam")?;
            }
            Some('[') => {
                self.pos += 1;
                if let Err(mut err) = self.math(']', depth + 1, None).within("mathsubst") {
                    if err.passes() {
                        return Err(err);
                    }
                    if let DollarContext::Word(start) = context {
                        let raw = &self.source[start..err.offset];
                        return Err(Error::near(err.offset, raw, self.encoding));
                    }
                    err.incomplete = true;
                    return Err(self.expansion_error(err, context));
                }
            }
            Some('\'') if unquoted => {
                self.pos += 1;
                self.quote('\'', true, depth + 1)?;
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn try_arithmetic(&mut self, depth: usize) -> Result<bool> {
        // Keyed by address: here-document bodies are lexed from their own buffers.
        let at = self.source.as_ptr() as usize + self.pos;
        if super::math_failed(at, false) {
            return Ok(false);
        }
        let mut math = *self;
        math.pos += 2;
        match math.math(')', depth, None) {
            Ok(()) if math.rest().starts_with(')') => {
                self.pos = math.pos + 1;
                Ok(true)
            }
            Err(e) if e.passes() => Err(e),
            // Without the first closing parenthesis there is no complete
            // subshell to try instead. Keep the arithmetic spelling intact.
            Err(e) if math.rest().is_empty() && e.message == ARITHMETIC_ERROR => Err(Error::near(
                math.pos,
                &self.source[self.pos + 2..],
                self.encoding,
            )),
            _ => {
                super::math_failed(at, true);
                Ok(false)
            }
        }
    }
    /// dquote_parse in arithmetic mode tracks parentheses and brackets.
    /// A bare quote is an arithmetic character here; quotes in a nested
    /// parameter or command substitution follow that substitution's rules.
    pub(super) fn math(
        &mut self,
        end: char,
        depth: usize,
        mut semis: Option<&mut Vec<usize>>,
    ) -> Result<()> {
        self.check_depth(depth)?;
        let (mut parens, mut brackets) = (0usize, 0usize);
        while let Some(c) = self.bump() {
            if c == end && parens == 0 && brackets == 0 {
                return Ok(());
            }
            match c {
                '\\' => {
                    self.bump();
                }
                '$' => self.dollar(depth + parens + brackets, DollarContext::Arithmetic)?,
                '`' => self.quote(c, false, depth)?,
                '(' | '[' => {
                    self.check_depth(depth + parens + brackets + 1)?;
                    if c == '(' {
                        parens += 1;
                    } else {
                        brackets += 1;
                    }
                }
                ')' if parens > 0 => parens -= 1,
                ']' if brackets > 0 => brackets -= 1,
                // What has no partner is not part of the text any more.
                ')' | ']' => {
                    return Err(Error::new(self.pos - 1, ARITHMETIC_ERROR));
                }
                ';' if parens == 0 && brackets == 0 => {
                    if let Some(offsets) = semis.as_mut()
                        && offsets.len() < 2
                    {
                        offsets.push(self.pos - 1)
                    }
                }
                _ => {}
            }
        }
        Err(self.ended(|| ARITHMETIC_ERROR))
    }
    fn quoted_parameter(&mut self, depth: usize, context: DollarContext) -> Result<()> {
        self.check_depth(depth)?;
        let nofork = self.rest().starts_with([' ', '\t', '|', '{']);
        let mut braces = 0usize;
        while let Some(c) = self.bump() {
            match c {
                '}' if braces == 0 => return Ok(()),
                '}' => braces -= 1,
                '{' if nofork => braces += 1,
                '\n' if context == DollarContext::DoubleQuote && self.options.csh_junkie_quotes => {
                    return Err(Error {
                        newline: true,
                        ..Error::new(self.pos - 1, "unmatched \"")
                    });
                }
                '\\' => {
                    self.bump();
                }
                '"' | '`' => self.quote(c, false, depth)?,
                '$' => self.dollar(depth, context)?,
                _ => {}
            }
        }
        if context == DollarContext::HereDoc {
            Ok(())
        } else {
            Err(self.ended(|| "unmatched \""))
        }
    }
    pub(super) fn balanced(&mut self, close: char, depth: usize, nest_braces: bool) -> Result<()> {
        self.check_depth(depth)?;
        while let Some(c) = self.bump() {
            if c == close {
                return Ok(());
            }
            match c {
                '\\' => {
                    self.bump();
                }
                '\'' | '"' | '`' => self.quote(c, false, depth)?,
                '$' => self.dollar(depth, DollarContext::Parameter)?,
                '(' if close == ')' => self.balanced(')', depth + 1, nest_braces)?,
                '{' if close == '}' && nest_braces => {
                    let nested = self.balanced('}', depth + 1, nest_braces);
                    if self.options.ignore_braces {
                        nested?
                    } else {
                        nested.within("brace")?
                    }
                }
                '[' if close == ']' => self.balanced(']', depth + 1, nest_braces)?,
                _ => {}
            }
        }
        Err(self.ended(|| match close {
            '}' => "closing brace expected",
            _ => "parse error near `\\n'",
        }))
    }
}

impl<'a> Lexer<'a> {
    pub fn for_clauses(&self, token: Token<'a>) -> Result<[&'a str; 3]> {
        let mut lexer = *self;
        lexer.pos = token.start;
        lexer.for_header()
    }

    pub fn arithmetic_for(&mut self) -> Result<Option<(Token<'a>, [&'a str; 3])>> {
        self.skip_blanks();
        if !self.rest().starts_with("((") {
            return Ok(None);
        }
        let start = self.pos;
        let clauses = self.for_header()?;
        Ok(Some((self.token(start, Kind::Arithmetic), clauses)))
    }

    /// Arithmetic for headers cannot fall back to a subshell. Only the first
    /// two outer semicolons separate clauses; later ones belong to the step.
    fn for_header(&mut self) -> Result<[&'a str; 3]> {
        let start = self.pos + 2;
        self.pos = start;
        let mut semis = Vec::with_capacity(2);
        let scan = self.math(')', 1, Some(&mut semis));
        let closed = scan.is_ok();
        if let Err(e) = scan
            && e.passes()
        {
            return Err(e).within("math");
        }
        let end = self.pos - usize::from(closed);
        if !closed || !self.rest().starts_with(')') || semis.len() < 2 {
            let mut last = semis.last().map_or(start, |i| i + 1);
            let mut clause = self.source[last..end].trim_start();
            if !closed && clause.is_empty() && last > start {
                last -= 1;
                let prev = semis.iter().rev().nth(1).map_or(start, |i| i + 1);
                clause = self.source[prev..last].trim_start();
            }
            return Err(Error::near(self.pos, clause, self.encoding));
        }
        self.pos += 1;
        let (first, second) = (semis[0], semis[1]);
        Ok([
            &self.source[start..first],
            &self.source[first + 1..second],
            &self.source[second + 1..end],
        ])
    }
    pub(super) fn word(&mut self, context: Context, start: usize) -> Result<Token<'a>> {
        let mut braces = 0usize;
        let mut parens = 0usize;
        let mut unmatched_brace_end = None;
        while let Some(c) = self.rest().chars().next() {
            let s = self.rest();
            if s.starts_with("=(")
                && matches!(context, Context::Command | Context::Assignment)
                && self
                    .options
                    .assignment(&self.source[start..self.pos + 1])
                    .is_some_and(|(_, _, rhs)| rhs.is_empty())
            {
                self.pos += 2;
                return Ok(self.token(start, Kind::Array));
            }
            if s.starts_with("<(")
                || s.starts_with(">(")
                || (s.starts_with("=(")
                    && (self.pos == start || self.source[start..self.pos].ends_with('=')))
            {
                self.pos += 2;
                self.command_sub(0, DollarContext::Word(start))?;
                continue;
            }
            if let Some(len) = numeric_glob_len(s.as_bytes()) {
                self.pos += len;
                continue;
            }
            if matches!(c, ';' | '&' | '<' | '>')
                || (parens == 0 && matches!(c, ' ' | '\t' | '\n' | '|' | ')'))
            {
                break;
            }
            if c == '('
                && self.pos != start
                && (s.starts_with("()") || (self.options.sh_glob && !self.options.ksh_glob))
            {
                break;
            }
            self.bump();
            match c {
                '\\' => {
                    self.bump();
                }
                '\'' | '"' | '`' => self.quote(c, false, 0)?,
                '$' => self.dollar(0, DollarContext::Word(start))?,
                '(' => parens += 1,
                ')' => parens -= 1,
                '{' => braces += 1,
                '}' if braces == 0 => unmatched_brace_end = Some(self.pos),
                '}' => braces -= 1,
                _ => {}
            }
        }
        if self.options.asks && self.rest().is_empty() {
            return Err(Error::more(self.pos));
        }
        // lex.c's {foo} rule applies to the last character of a completed STRING.
        if unmatched_brace_end == Some(self.pos)
            && self.pos > start + 1
            && !self.options.ignore_braces
            && !(matches!(context, Context::Command | Context::Assignment)
                && self
                    .options
                    .assignment(&self.source[start..self.pos])
                    .is_some())
        {
            self.pos -= 1;
        }
        Ok(self.token(start, Kind::Word))
    }
}

/// Candidate command bodies for alias lookahead, even when the word cannot
/// yet be parsed. Backquotes are read as a separate command at execution.
pub fn substitution_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    let mut quote = None;
    let mut ansi = false;
    let mut escaped = false;
    let mut backquote = false;
    text.char_indices().filter_map(move |(i, c)| {
        if std::mem::take(&mut escaped) {
            return None;
        }
        match c {
            '\\' if quote != Some('\'') || ansi => escaped = true,
            '`' if quote != Some('\'') => backquote = !backquote,
            _ if backquote => {}
            c if quote == Some(c) => {
                quote = None;
                ansi = false;
            }
            '\'' | '"' if quote.is_none() => {
                quote = Some(c);
                ansi = c == '\'' && text[..i].ends_with('$');
            }
            '$' if quote != Some('\'') => {
                let mut rest = &text[i + 1..];
                if quote.is_none() {
                    rest = rest.trim_start_matches("\\\n");
                }
                if rest.starts_with('(') {
                    return Some(text.len() - rest.len() + 1);
                }
            }
            _ => {}
        }
        None
    })
}
