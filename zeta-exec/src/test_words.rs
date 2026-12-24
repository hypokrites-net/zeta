//! How `test` and `[` read their words: testlex in Src/builtin.c and the
//! functions around par_cond in Src/parse.c. See THIRD-PARTY-NOTICES.md.
use super::{Fault, Result};

/// One test, or tests that `-a`, `-o` and `!` put together.
#[derive(Debug)]
pub(super) enum Test<'a> {
    Any(Vec<Test<'a>>),
    All(Vec<Test<'a>>),
    Not(Box<Test<'a>>),
    /// An operator before its operand, or the other way round for two.
    Atom(Vec<&'a [u8]>),
}

/// Nested parentheses are read by nested calls.
const DEPTH: usize = 256;

struct Reader<'a> {
    words: &'a [Vec<u8>],
    /// The next word. One past the end is the first reading of the end.
    at: usize,
    depth: usize,
    posix: bool,
    builtin: &'static str,
}

pub(super) fn parse<'a>(
    words: &'a [Vec<u8>],
    posix: bool,
    builtin: &'static str,
) -> Result<Test<'a>> {
    let mut reader = Reader {
        words,
        at: 0,
        depth: 0,
        posix,
        builtin,
    };
    let test = reader.any()?;
    if reader.at < words.len() {
        return Err(reader.fail("too many arguments"));
    }
    Ok(test)
}

pub(super) fn is_binary(op: &[u8]) -> bool {
    matches!(op, b"=" | b"==" | b"!=" | b"<" | b">") || is_comparison(op)
}

fn is_comparison(op: &[u8]) -> bool {
    matches!(
        op,
        b"-eq" | b"-ne" | b"-lt" | b"-le" | b"-gt" | b"-ge" | b"-nt" | b"-ot" | b"-ef"
    )
}

fn is_unary(op: &[u8]) -> bool {
    matches!(op, [b'-', letter] if b"abcdefghknoprstuvwxzLONGS".contains(letter))
}

/// A word with a meaning of its own, unless its place makes it a string.
fn is_sign(word: &[u8]) -> bool {
    matches!(word, b"-o" | b"-a" | b"!" | b"(" | b")" | b"<" | b">")
}

impl<'a> Reader<'a> {
    fn fail(&self, message: &str) -> Fault {
        Fault {
            code: 2,
            builtin: Some(self.builtin),
            ..Fault::error(message)
        }
    }
    fn syntax(&self) -> Fault {
        self.fail(if self.word().is_some() {
            "parse error"
        } else {
            "argument expected"
        })
    }
    /// zsh reports these while it parses, without the name of the builtin.
    fn condition_expected(&self, prefix: &str, word: &[u8]) -> Fault {
        Fault {
            code: 2,
            ..Fault::error(format!(
                "{prefix}condition expected: {}",
                String::from_utf8_lossy(word)
            ))
        }
    }
    fn word(&self) -> Option<&'a [u8]> {
        self.words.get(self.at).map(Vec::as_slice)
    }
    fn is_string(&self) -> bool {
        self.word().is_some_and(|word| !is_sign(word))
    }
    fn next(&mut self) -> Option<&'a [u8]> {
        let word = self.word();
        self.at += 1;
        word
    }
    fn eat(&mut self, sign: &[u8]) -> bool {
        let found = self.word() == Some(sign);
        self.at += usize::from(found);
        found
    }

    fn any(&mut self) -> Result<Test<'a>> {
        let mut tests = vec![self.all()?];
        while self.eat(b"-o") {
            tests.push(self.all()?);
        }
        Ok(if tests.len() == 1 {
            tests.remove(0)
        } else {
            Test::Any(tests)
        })
    }
    fn all(&mut self) -> Result<Test<'a>> {
        let mut tests = vec![self.one()?];
        while self.eat(b"-a") {
            tests.push(self.one()?);
        }
        Ok(if tests.len() == 1 {
            tests.remove(0)
        } else {
            Test::All(tests)
        })
    }

    fn one(&mut self) -> Result<Test<'a>> {
        let mut inverted = false;
        let test = loop {
            let left = self.words.len().saturating_sub(self.at);
            let Some(first) = self.word() else {
                if self.at > self.words.len() {
                    return Err(self.syntax());
                }
                // The end where a test should be is an empty string.
                self.at += 1;
                break Test::Atom(vec![b"-n", b""]);
            };
            if left == 1 {
                self.at += 1;
                break Test::Atom(if !self.posix && first == b"-t" {
                    vec![first, b"1"]
                } else {
                    vec![b"-n", first]
                });
            }
            let second = self.words[self.at + 1].as_slice();
            if left > 2 && is_binary(second) {
                let third = self.words[self.at + 2].as_slice();
                self.at += 3;
                break Test::Atom(vec![first, second, third]);
            }
            // "! -a x" and "! -o x" take the "!" as a string.
            if first == b"!" && !(left > 2 && matches!(second, b"-a" | b"-o")) {
                self.at += 1;
                inverted = !inverted;
                continue;
            }
            if first == b"(" {
                self.at += 1;
                self.depth += 1;
                if self.depth > DEPTH {
                    return Err(self.fail("test expression too deep"));
                }
                let inner = self.any()?;
                self.depth -= 1;
                if !self.eat(b")") {
                    return Err(self.syntax());
                }
                break inner;
            }
            break self.string(first, left)?;
        };
        Ok(if inverted {
            Test::Not(Box::new(test))
        } else {
            test
        })
    }

    fn string(&mut self, first: &'a [u8], left: usize) -> Result<Test<'a>> {
        let string = self.is_string();
        self.at += 1;
        if !string {
            return Ok(Test::Atom(vec![b"-n", first]));
        }
        if !(left == 2 && first.starts_with(b"-")) {
            if let Some(b"<" | b">") = self.word() {
                let sign = self.next().unwrap();
                if !self.is_string() {
                    return Err(self.syntax());
                }
                let right = self.next().unwrap();
                return Ok(Test::Atom(vec![first, sign, right]));
            }
            if !self.is_string() {
                return Ok(Test::Atom(vec![b"-n", first]));
            }
        }
        let second = self.next().unwrap();
        if is_unary(first) || !self.is_string() {
            return self.double(first, second);
        }
        let third = self.next().unwrap();
        if !self.is_string() {
            return self.triple(first, second, third);
        }
        let mut words = vec![first, second, third];
        while self.is_string() {
            words.push(self.next().unwrap());
        }
        if first.len() < 2 || !first.starts_with(b"-") {
            return Err(self.condition_expected("", first));
        }
        Ok(Test::Atom(words))
    }
    fn double(&self, first: &'a [u8], second: &'a [u8]) -> Result<Test<'a>> {
        if first.len() < 2 || !first.starts_with(b"-") {
            return Err(self.condition_expected("parse error: ", first));
        }
        Ok(Test::Atom(vec![first, second]))
    }
    fn triple(&self, first: &'a [u8], second: &'a [u8], third: &'a [u8]) -> Result<Test<'a>> {
        if second != b"=~"
            && !second.starts_with(b"-")
            && (first.len() < 2 || !first.starts_with(b"-"))
        {
            return Err(self.condition_expected("", second));
        }
        Ok(Test::Atom(vec![first, second, third]))
    }
}
