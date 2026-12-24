// Follows zsh Src/parse.c (par_cond); zsh's licence applies, see THIRD-PARTY-NOTICES.md.
use super::*;
use zeta_lex::Context::{Condition as Cond, Pattern};

impl<'a> Parser<'a> {
    pub(super) fn test_command(&mut self) -> Result<Form<'a>> {
        self.expect(Command, "[[")?;
        let expression = self.cond_or()?;
        self.expect(Cond, "]]")?;
        Ok(Form::Test(expression))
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
        let op = self.peek(Cond)?;
        if op.raw == "]]" || (op.kind != Kind::Word && !matches!(op.raw, "<" | ">")) {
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
        let operand = right.kind == Kind::Word && right.raw != "]]";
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
            if !comparison
                && next.kind == Kind::Word
                && next.raw != "]]"
                && !first.raw.starts_with('-')
            {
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
                while self.peek(Cond)?.kind == Kind::Word && self.peek(Cond)?.raw != "]]" {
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
