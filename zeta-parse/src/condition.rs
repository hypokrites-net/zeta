// Follows zsh Src/parse.c (par_cond); zsh's licence applies, see THIRD-PARTY-NOTICES.md.
use super::*;
use zeta_lex::Context::{Condition as Cond, Pattern};

impl<'a> Parser<'a> {
    pub(super) fn test_command(&mut self) -> Result<Form<'a>> {
        self.expect(Command, "[[")?;
        let expression = self.cond_or()?;
        self.expect(Cond, "]]")?;
        self.behind = Command;
        Ok(Form::Test(expression))
    }
    /// `]]` is no operand, nor is `}`, which zsh takes for the reserved word.
    fn operand(&self, token: Token<'a>) -> bool {
        token.kind == Kind::Word && token.raw != "]]" && !self.closing_brace(token)
    }
    fn more_operands(&mut self) -> Result<bool> {
        let next = self.peek(Cond)?;
        Ok(self.operand(next))
    }
    fn cond_lines(&mut self) -> Result<()> {
        while self.eat(Cond, "\n")? {}
        Ok(())
    }
    fn cond_or(&mut self) -> Result<Condition<'a>> {
        let first = self.cond_and()?;
        if !self.eat(Cond, "||")? {
            return Ok(first);
        }
        let mut terms = vec![first];
        loop {
            terms.push(self.cond_and()?);
            if !self.eat(Cond, "||")? {
                break;
            }
        }
        Ok(Condition::Or(terms))
    }
    fn cond_and(&mut self) -> Result<Condition<'a>> {
        let first = self.cond_atom()?;
        self.cond_lines()?;
        if !self.eat(Cond, "&&")? {
            return Ok(first);
        }
        let mut terms = vec![first];
        loop {
            terms.push(self.cond_atom()?);
            self.cond_lines()?;
            if !self.eat(Cond, "&&")? {
                break;
            }
        }
        Ok(Condition::And(terms))
    }
    fn cond_atom(&mut self) -> Result<Condition<'a>> {
        self.cond_lines()?;
        if self.eat(Cond, "!")? {
            return Ok(Condition::Not(Box::new(self.nested(Self::cond_atom)?)));
        }
        if self.eat(Cond, "(")? {
            let expr = self.nested(Self::cond_or)?;
            self.expect(Cond, ")")?;
            return Ok(expr);
        }
        let first = self.pop(Cond)?;
        if first.kind != Kind::Word {
            return Err(self.unexpected(first));
        }
        if first.raw == "]]" {
            // zsh takes it for a word and stumbles over the next one.
            self.cond_lines()?;
            let next = self.peek(Cond)?;
            return Err(self.unexpected(next));
        }
        self.cond_lines()?;
        if self.closing_brace(first) {
            return Ok(Condition::Word(first.raw));
        }
        let op = self.peek(Cond)?;
        if !self.operand(op) && !matches!(op.raw, "<" | ">") {
            if first.raw == "-" {
                return Err(Error::new(first.start, "condition expected: -"));
            }
            return Ok(Condition::Word(first.raw));
        }
        if first.raw.starts_with('-') && first.raw.len() > 1 && self.keyword(op.syntax()) == "!" {
            return Err(self.unexpected(op));
        }
        self.pop(Cond)?;
        while self.eat(Pattern, "\n")? {}
        let right = self.peek(Pattern)?;
        let comparison = matches!(op.raw, "<" | ">");
        let operand = self.operand(right);
        // The lexer of zsh reads no pattern after `<` and `>`.
        if comparison && operand && right.raw.starts_with('(') {
            let raw = &right.raw[..1];
            return Err(self.unexpected(Token { raw, ..right }));
        }
        if comparison && !operand {
            return Err(self.unexpected(right));
        }
        let unary = op.raw.starts_with('-') && op.raw.len() == 2;
        if unary {
            if first.raw.starts_with('-') && first.raw.len() > 1 {
                return Ok(Condition::Prefix {
                    operator: first.raw,
                    arguments: vec![op.raw],
                });
            }
            return Err(Error::new(
                right.start,
                format!("parse error: condition expected: {}", first.raw),
            ));
        }
        if operand {
            self.pop(Pattern)?;
            self.cond_lines()?;
            let next = self.peek(Cond)?;
            if !comparison && self.operand(next) && !first.raw.starts_with('-') {
                // At the prompt zsh reads all words before it says so.
                while self.lex.options.asks && self.more_operands()? {
                    self.pop(Cond)?;
                    self.cond_lines()?;
                }
                return Err(Error::new(
                    next.start,
                    format!("condition expected: {}", first.raw),
                ));
            }
            if matches!(op.raw, "=" | "==" | "!=" | "=~" | "<" | ">") || op.raw.starts_with('-') {
                return Ok(Condition::Binary {
                    left: first.raw,
                    operator: op.raw,
                    right: right.raw,
                });
            }
        }
        if first.raw.starts_with('-') && first.raw.len() > 1 {
            let mut arguments = vec![op.raw];
            if operand {
                arguments.push(right.raw);
                while self.more_operands()? {
                    arguments.push(self.pop(Cond)?.raw);
                }
            }
            return Ok(Condition::Prefix {
                operator: first.raw,
                arguments,
            });
        }
        Err(Error::new(
            right.start,
            if operand {
                format!("condition expected: {}", op.raw)
            } else {
                format!("parse error: condition expected: {}", first.raw)
            },
        ))
    }
}
