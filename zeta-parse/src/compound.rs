// Follows zsh Src/parse.c (par_if, par_for, par_while, par_repeat, par_case); zsh's licence applies, see LICENSE.md.
use super::*;

impl<'a> Parser<'a> {
    pub(super) fn if_command(&mut self) -> Result<Form<'a>> {
        let mut branches = vec![];
        let mut otherwise = None;
        let keyword = self.peek(Command)?;
        self.expect(Command, "if")?;
        if self.peek(Command)?.kind == Kind::End {
            // Retain the EOF offset for incremental input.
            return Err(Error::new(
                self.peek(Command)?.start,
                unexpected(keyword).message,
            ));
        }
        loop {
            let condition = self.list(&["then"])?;
            let braced = self.peek(Command)?.raw == "{";
            let body = if self.eat(Command, "then")? {
                self.list(&["elif", "else", "fi"])?
            } else if braced {
                self.braces()?
            } else if self.lex.options.short_loops {
                branches.push((condition, self.sublist()?.into_iter().collect()));
                break;
            } else {
                return Err(unexpected(self.peek(Command)?));
            };
            branches.push((condition, body));
            if self.eat(Command, "elif")? {
                continue;
            }
            if self.eat(Command, "else")? {
                self.separators()?;
                otherwise = Some(if braced && self.peek(Command)?.raw == "{" {
                    self.braces()?
                } else {
                    let body = self.list(&["fi"])?;
                    self.expect(Command, "fi")?;
                    body
                });
            } else if !braced {
                self.expect(Command, "fi")?;
            }
            break;
        }
        Ok(Form::If {
            branches,
            otherwise,
        })
    }
    fn loop_body(&mut self, foreach: bool, short_repeat: bool) -> Result<List<'a>> {
        self.separators()?;
        if self.eat(Command, "do")? {
            let body = self.list(&["done"])?;
            self.expect(Command, "done")?;
            Ok(body)
        } else if self.peek(Command)?.raw == "{" {
            self.braces()
        } else if foreach || self.lex.options.csh_junkie_loops {
            let body = self.list(&["end"])?;
            self.expect(Command, "end")?;
            Ok(body)
        } else if self.lex.options.short_loops || short_repeat {
            self.short_body()
        } else {
            Err(unexpected(self.peek(Command)?))
        }
    }
    pub(super) fn while_loop(&mut self) -> Result<Form<'a>> {
        let until = self.pop(Command)?.syntax() == "until";
        let stops: &[&str] = if self.lex.options.csh_junkie_loops {
            &["do", "end"]
        } else {
            &["do"]
        };
        let condition = self.list(stops)?;
        Ok(Form::While {
            until,
            condition,
            body: self.loop_body(false, false)?,
        })
    }
    pub(super) fn repeat(&mut self) -> Result<Form<'a>> {
        self.pop(Command)?;
        let count = self.word(Argument)?;
        Ok(Form::Repeat {
            count,
            body: self.loop_body(false, self.lex.options.short_repeat)?,
        })
    }
    pub(super) fn for_loop(&mut self) -> Result<Form<'a>> {
        let keyword = self.pop(Command)?.syntax();
        if keyword == "for" && self.peek(Command)?.kind == Kind::Arithmetic {
            let t = self.pop(Command)?;
            let header = Iteration::Arithmetic(self.lex.for_clauses(t)?);
            return Ok(Form::For {
                header,
                body: self.loop_body(false, false)?,
            });
        }
        let first = self.pop(Argument)?;
        if first.kind != Kind::Word || !zeta_lex::base_identifier(first.raw) {
            return Err(unexpected(first));
        }
        let mut names = vec![first.raw];
        if keyword != "select" {
            loop {
                let t = self.peek(Command)?;
                if t.kind != Kind::Word || t.raw == "in" || zeta_lex::reserved_word(t.syntax()) {
                    break;
                }
                if !zeta_lex::base_identifier(t.raw) {
                    return Err(unexpected(t));
                }
                names.push(self.pop(Command)?.raw);
            }
        }
        let newline = self.peek(Command)?.kind == Kind::Newline;
        while self.eat(Command, "\n")? {}
        let words = if self.eat(Command, "in")? {
            let words = self.words(false)?;
            if !matches!(self.peek(Command)?.raw, "\n" | ";") {
                return Err(unexpected(self.peek(Command)?));
            }
            Some(words)
        } else if !newline && self.eat(Command, "(")? {
            let words = self.words(true)?;
            self.expect(Argument, ")")?;
            Some(words)
        } else {
            None
        };
        let body = self.loop_body(keyword == "foreach", false)?;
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
            if self.eat(Case, close)? {
                break;
            }
            self.eat(Case, "(")?;
            let mut patterns = vec![];
            loop {
                let t = self.peek(Case)?;
                if t.raw == ")" && !patterns.is_empty() {
                    self.pop(Case)?;
                    break;
                }
                let pattern = if t.kind == Kind::Word {
                    self.pop(Case)?.raw
                } else if t.raw == "(" {
                    // Parentheses inside a case pattern are pattern syntax. Keep
                    // the complete group as one pattern, including alternatives.
                    let mut depth = 0usize;
                    let start = t.start;
                    let end = loop {
                        let part = self.pop(Case)?;
                        match part.raw {
                            "(" => depth += 1,
                            ")" => {
                                depth -= 1;
                                if depth == 0 {
                                    break part.end;
                                }
                                continue;
                            }
                            _ => {}
                        }
                    };
                    let group = self.lex.source[start..end].trim();
                    if let Some(inner) = group.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
                        && !inner.contains('|')
                    {
                        inner.trim()
                    } else {
                        group
                    }
                } else if t.raw == "|" {
                    ""
                } else {
                    return Err(unexpected(t));
                };
                if patterns.is_empty()
                    && pattern.starts_with('(')
                    && pattern.ends_with(')')
                    && pattern.len() >= 2
                    && !matches!(self.peek(Case)?.raw, "|" | ")")
                {
                    // A parenthesized case pattern is one word, including the
                    // blanks just inside the parentheses: `( * )` is `*`.
                    patterns.push(pattern[1..pattern.len() - 1].trim());
                    break;
                }
                patterns.push(pattern);
                if self.eat(Case, ")")? {
                    break;
                }
                self.expect(Case, "|")?;
            }
            let body = self.list(&[close, ";;", ";&", ";|"])?;
            let t = self.peek(Command)?;
            let action = match t.raw {
                ";;" => CaseAction::Stop,
                ";&" => CaseAction::FallThrough,
                ";|" => CaseAction::Retest,
                s if s == close => CaseAction::Stop,
                _ => return Err(unexpected(t)),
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
        Ok(Form::Case { subject, arms })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
