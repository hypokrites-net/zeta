// Follows zsh Src/parse.c (par_if, par_for, par_while, par_repeat, par_case); zsh's licence applies, see THIRD-PARTY-NOTICES.md.
use super::*;
use std::borrow::Cow;

/// What ends a condition besides `then` and `do`. Its short body is empty.
macro_rules! condition {
    ($($word:literal),+) => {
        &[$($word,)+ "&&", "||", "|", "|&", ";;", ";&", ";|"]
    };
}

impl<'a> Parser<'a> {
    pub(super) fn if_command(&mut self) -> Result<Form<'a>> {
        let mut open = "if";
        self.if_parts(&mut open).within(open)
    }
    /// `open` is the part that zsh takes the next token to be in. After `else`
    /// and `fi` that is an `elif`, until the token is read.
    fn if_parts(&mut self, open: &mut &'static str) -> Result<Form<'a>> {
        let mut branches = vec![];
        let mut otherwise = None;
        self.expect(Command, "if")?;
        loop {
            let condition = self.list(condition!("then"))?;
            let plain_brace = self
                .last
                .is_some_and(|t| matches!(self.keyword(t.syntax()), "fi" | "done"));
            let braced = !plain_brace && self.peek(Command)?.raw == "{";
            let then = self.eat(Command, "then")?;
            *open = if *open == "if" { "then" } else { "elif-then" };
            let body = if then {
                self.list(&[
                    "elif", "else", "fi", ";;", ";&", ";|", "&&", "||", "|", "|&",
                ])?
            } else if braced {
                let body = self.braces()?;
                self.behind = Command;
                body
            } else if self.lex.options.short_loops {
                if self.peek(Command)?.kind == Kind::End {
                    return Err(self.command_error()?);
                }
                branches.push((condition, self.short_body(plain_brace)?));
                break;
            } else {
                return Err(self.command_error()?);
            };
            branches.push((condition, body));
            if self.eat(Command, "elif")? {
                *open = "elif";
                continue;
            }
            if self.eat(Command, "else")? {
                *open = "elif";
                self.look_ahead(Command)?;
                *open = "else";
                self.separators()?;
                otherwise = Some(if braced && self.peek(Command)?.raw == "{" {
                    self.braces()?
                } else {
                    let body = self.list(&["fi"])?;
                    self.expect(Command, "fi")?;
                    body
                });
                self.behind = Argument;
            } else if self.eat(Command, "fi")? {
                *open = "elif";
                self.behind = Argument;
            } else {
                let next = self.peek(Command)?;
                // A separator can end a braced branch. Otherwise the
                // grammar looks past the misplaced branch terminator and
                // any separators before reporting the next token.
                let comment = self.lex.source[self.lex.pos..next.start]
                    .trim_start()
                    .starts_with('#');
                if !braced || !(matches!(next.raw, ";" | "\n") || comment) {
                    self.pop(Command)?;
                    *open = "elif";
                    self.separators()?;
                    return Err(self.command_error()?);
                }
            }
            break;
        }
        self.look_ahead(self.behind)?;
        Ok(Form::If {
            branches,
            otherwise,
        })
    }
    fn loop_body(
        &mut self,
        foreach: bool,
        short_repeat: bool,
        plain_brace: bool,
    ) -> Result<List<'a>> {
        self.separators()?;
        if self.eat(Command, "do")? {
            let body = self.list(&["done"])?;
            self.expect(Command, "done")?;
            self.behind = Argument;
            Ok(body)
        } else if !plain_brace && self.peek(Command)?.raw == "{" {
            let body = self.braces()?;
            self.behind = Argument;
            Ok(body)
        } else if foreach || self.lex.options.csh_junkie_loops {
            let body = self.list(&["end"])?;
            self.expect(Command, "end")?;
            self.behind = Argument;
            Ok(body)
        } else if self.lex.options.short_loops || short_repeat {
            self.short_body(plain_brace)
        } else {
            Err(self.command_error()?)
        }
    }
    pub(super) fn while_loop(&mut self) -> Result<Form<'a>> {
        let until = self.pop(Command)?.syntax() == "until";
        let stops: &[&str] = if self.lex.options.csh_junkie_loops {
            condition!("do", "end")
        } else {
            condition!("do")
        };
        let condition = self.list(stops)?;
        let plain_brace = self
            .last
            .is_some_and(|t| matches!(self.keyword(t.syntax()), "fi" | "done"));
        Ok(Form::While {
            until,
            condition,
            body: self.loop_body(false, false, plain_brace)?,
        })
    }
    pub(super) fn repeat(&mut self) -> Result<Form<'a>> {
        self.pop(Command)?;
        let count = self.word(Argument)?;
        Ok(Form::Repeat {
            count,
            body: self.loop_body(false, self.lex.options.short_repeat, false)?,
        })
    }
    pub(super) fn for_loop(&mut self) -> Result<Form<'a>> {
        let keyword = self.pop(Command)?.syntax();
        if keyword == "for"
            && let Some((token, clauses)) = self.lex.arithmetic_for()?
        {
            self.last = Some(token);
            return Ok(Form::For {
                header: Iteration::Arithmetic(clauses),
                body: self.loop_body(false, false, false)?,
            });
        }
        let encoding = self.lex.encoding;
        let valid_name = |s: &str| {
            (encoding == SourceEncoding::Utf8 || s.is_ascii()) && zeta_lex::base_identifier(s)
        };
        let first = self.pop(Argument)?;
        if first.kind != Kind::Word || !valid_name(first.raw) {
            return Err(self.unexpected(first));
        }
        let mut names = vec![first.raw];
        if keyword != "select" {
            loop {
                let t = self.peek(Command)?;
                if t.kind != Kind::Word || t.raw == "in" || zeta_lex::reserved_word(t.syntax()) {
                    break;
                }
                if !valid_name(t.raw) {
                    return Err(self.unexpected(t));
                }
                names.push(self.pop(Command)?.raw);
            }
        }
        let newline = self.peek(Command)?.kind == Kind::Newline;
        while self.eat(Command, "\n")? {}
        let words = if self.eat(Command, "in")? {
            let words = self.words(false)?;
            if !matches!(self.peek(Command)?.raw, "\n" | ";") {
                return Err(self.command_error()?);
            }
            Some(words)
        } else if !newline && self.eat(Command, "(")? {
            let words = self.words(true)?;
            self.expect(Argument, ")")?;
            Some(words)
        } else {
            None
        };
        let body = self.loop_body(keyword == "foreach", false, false)?;
        if keyword == "select" {
            Ok(Form::Select {
                name: first.raw,
                words,
                body,
            })
        } else {
            Ok(Form::For {
                header: Iteration::Words { names, words },
                body,
            })
        }
    }
    pub(super) fn case_command(&mut self) -> Result<Form<'a>> {
        use Context::Case;
        self.pop(Command)?;
        let subject = self.word(Argument)?;
        self.separators()?;
        let close = if self.eat(Command, "{")? {
            "}"
        } else {
            self.expect(Command, "in")?;
            "esac"
        };
        let mut arms = vec![];
        loop {
            while matches!(self.peek(Case)?.raw, "\n" | ";") {
                self.pop(Case)?;
            }
            // At an arm boundary either closing keyword is accepted. Within
            // an unterminated arm the opener still determines its closer.
            if self.eat(Case, "esac")? || self.eat(Case, "}")? {
                break;
            }
            self.eat(Case, "(")?;
            let mut patterns = vec![];
            loop {
                let t = self.peek(Case)?;
                let pattern = if t.kind == Kind::Word {
                    self.pop(Case)?.raw
                } else if t.raw == "|" || (t.raw == ")" && !patterns.is_empty()) {
                    ""
                } else {
                    return Err(self.unexpected(t));
                };
                let next = self.peek(Case)?;
                if matches!(next.raw, "|" | ")") {
                    patterns.push(Cow::Borrowed(pattern));
                    self.pop(Case)?;
                    if next.raw == ")" {
                        break;
                    }
                } else if patterns.is_empty() && pattern.starts_with('(') && pattern.ends_with(')')
                {
                    patterns.push(Cow::Owned(self.wrapped_case_pattern(t)?));
                    break;
                } else {
                    return Err(self.unexpected(next));
                }
            }
            let body = self.list(&[close, ";;", ";&", ";|"])?;
            let t = self.peek(Command)?;
            let action = match t.raw {
                ";;" => CaseAction::Stop,
                ";&" => CaseAction::FallThrough,
                ";|" => CaseAction::Retest,
                s if s == close => CaseAction::Stop,
                _ => return Err(self.unexpected(t)),
            };
            arms.push(CaseArm {
                patterns,
                body,
                action,
            });
            self.pop(Command)?;
            if t.raw == close {
                break;
            }
        }
        self.behind = Command;
        Ok(Form::Case { subject, arms })
    }

    fn wrapped_case_pattern(&self, token: Token<'a>) -> Result<String> {
        // Without SH_GLOB the lexer can read a whole parenthesized arm as one
        // word. Its outer parentheses and adjacent blanks serve as case syntax.
        let mut lex = Lexer {
            pos: token.start + 1,
            ..self.lex
        };
        let end = token.end - 1;
        let mut pattern = String::with_capacity(end - lex.pos);
        let mut depth = 0usize;
        let mut at_start = true;
        let mut trimmed_end = 0;
        while lex.pos < end {
            let start = lex.pos;
            lex.pos = lex.word_part_end()?;
            let part = &lex.source[start..lex.pos];
            match part {
                "|" if depth == 0 => {
                    pattern.truncate(trimmed_end);
                    pattern.push('|');
                    at_start = true;
                    trimmed_end = pattern.len();
                    continue;
                }
                " " | "\t" if at_start => continue,
                " " | "\t" => {
                    pattern.push_str(part);
                    continue;
                }
                "\\\n" => continue,
                "(" => depth += 1,
                ")" if depth == 0 => return Err(self.unexpected(token)),
                ")" => depth -= 1,
                _ => {}
            }
            let start = pattern.len();
            pattern.push_str(part);
            at_start = false;
            // A backslash-blank is retained at the start of an alternative,
            // but at its end zsh removes the blank next to the separator.
            trimmed_end = if matches!(part, "\\ " | "\\\t") {
                start
            } else {
                pattern.len()
            };
        }
        if lex.pos != end || depth != 0 {
            return Err(self.unexpected(token));
        }
        pattern.truncate(trimmed_end);
        Ok(pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_nocorrect_in_then_and_do_bodies_is_rejected() {
        for (source, near) in [
            ("if true; then nocorrect; fi", "fi"),
            ("for i in 1; do nocorrect; done", ";"),
        ] {
            let error = parse_with(source, Options::default()).unwrap_err();
            assert_eq!(error.message, format!("parse error near `{near}'"));
        }
    }

    fn form(source: &str, options: Options) -> Form<'_> {
        let mut script = parse_with(source, options).unwrap();
        std::mem::take(&mut script.list)
            .into_iter()
            .next()
            .unwrap()
            .first
            .commands
            .into_iter()
            .next()
            .unwrap()
            .form
    }

    #[test]
    fn if_branches_and_empty_bodies() {
        let Form::If {
            branches,
            otherwise,
        } = form(
            "if alpha; then beta; elif gamma; then delta; else epsilon; fi",
            Options::default(),
        )
        else {
            panic!()
        };
        assert_eq!(branches.len(), 2);
        assert_eq!(branches[0].0[0].source, "alpha");
        assert_eq!(branches[1].1[0].source, "delta");
        assert_eq!(otherwise.unwrap()[0].source, "epsilon");
        let Form::If {
            branches,
            otherwise,
        } = form("if then fi", Options::default())
        else {
            panic!()
        };
        assert!(branches[0].0.is_empty() && branches[0].1.is_empty());
        assert!(otherwise.is_none());
    }

    #[test]
    fn loops_preserve_conditions_counts_and_bodies() {
        for (source, expected) in [
            ("while probe; do work; done", false),
            ("until ready; do wait; done", true),
        ] {
            let Form::While {
                until,
                condition,
                body,
            } = form(source, Options::default())
            else {
                panic!()
            };
            assert_eq!(until, expected);
            assert_eq!(condition.len(), 1);
            assert_eq!(body.len(), 1);
        }
        for count in ["0", "17", "$n"] {
            let source = format!("repeat {count} do echo item; done");
            let Form::Repeat {
                count: actual,
                body,
            } = form(&source, Options::default())
            else {
                panic!()
            };
            assert_eq!(actual, count);
            assert_eq!(body[0].source, "echo item");
        }
        let Form::While {
            condition, body, ..
        } = form("while do done", Options::default())
        else {
            panic!()
        };
        assert!(condition.is_empty() && body.is_empty());
    }

    #[test]
    fn iteration_headers_and_alternate_bodies() {
        let Form::For { header, body } =
            form("for x y in red blue; do echo $x; done", Options::default())
        else {
            panic!()
        };
        assert_eq!(
            header,
            Iteration::Words {
                names: vec!["x", "y"],
                words: Some(vec!["red", "blue"])
            }
        );
        assert_eq!(body[0].source, "echo $x");
        let Form::For { header, .. } = form("for item; do done", Options::default()) else {
            panic!()
        };
        assert_eq!(
            header,
            Iteration::Words {
                names: vec!["item"],
                words: None
            }
        );
        let Form::For { header, .. } = form("for ((i=0;i<3;i++)); do done", Options::default())
        else {
            panic!()
        };
        assert_eq!(header, Iteration::Arithmetic(["i=0", "i<3", "i++"]));
        let Form::Select { name, words, body } = form(
            "select choice in one two; do echo $choice; done",
            Options::default(),
        ) else {
            panic!()
        };
        assert_eq!((name, words), ("choice", Some(vec!["one", "two"])));
        assert_eq!(body.len(), 1);
        let Form::For { header, body } =
            form("foreach val (one two) echo $val; end", Options::default())
        else {
            panic!()
        };
        assert_eq!(
            header,
            Iteration::Words {
                names: vec!["val"],
                words: Some(vec!["one", "two"])
            }
        );
        assert_eq!(body.len(), 1);
    }

    #[test]
    fn case_patterns_and_actions() {
        let Form::Case { subject, arms } = form(
            "case $v in a|b) one ;& c) two ;| d) three ;; esac",
            Options::default(),
        ) else {
            panic!()
        };
        assert_eq!(subject, "$v");
        assert_eq!(arms.len(), 3);
        assert_eq!(arms[0].patterns, ["a", "b"]);
        assert_eq!(arms[0].action, CaseAction::FallThrough);
        assert_eq!(arms[1].action, CaseAction::Retest);
        assert_eq!(arms[2].action, CaseAction::Stop);
        assert_eq!(arms[2].body[0].source, "three");
        let Form::Case { arms, .. } = form("case x in esac", Options::default()) else {
            panic!()
        };
        assert!(arms.is_empty());
    }

    #[test]
    fn wrapped_case_pattern_round_trips_through_binary_ast() {
        let source = "f() { case x in ( no | ( x |y) | ' z ' ) : ;; no | (x)) : ;; esac }";
        let script = parse(source).unwrap();
        let bytes = binary::encode(source, &script).unwrap();
        assert_eq!(binary::decode(source, &bytes).unwrap(), script);
        assert!(script.dump().contains("\"no|( x |y)|' z '\""));
        assert!(script.dump().contains("\"no\" \"(x)\""));
    }

    #[test]
    fn incomplete_and_invalid_compounds_are_errors() {
        for source in [
            "if",
            "if true; then echo",
            "while true; do echo",
            "repeat",
            "for",
            "for 9x in a; do done",
            "for x in a do done",
            "select",
            "case",
            "case x in a) echo",
        ] {
            assert!(parse(source).is_err(), "accepted {source:?}");
        }
    }
}
