// zformat follows Src/Modules/zutil.c. Copyright (c) 1999 Sven Wischnowsky.
// See THIRD-PARTY-NOTICES.md.
use super::*;
use std::iter::{Copied, Peekable};
use std::slice::Iter;

type Input<'a> = Peekable<Copied<Iter<'a, u8>>>;

fn columns(value: &[u8], multibyte: bool) -> usize {
    if !multibyte {
        return value.len();
    }
    value
        .utf8_chunks()
        .map(|chunk| unicode_width::UnicodeWidthStr::width(chunk.valid()) + chunk.invalid().len())
        .sum()
}

fn digits(input: &mut Input<'_>) -> Option<usize> {
    let mut value = None;
    while let Some(c) = input.next_if(u8::is_ascii_digit) {
        value = Some((value.unwrap_or(0usize) * 10 + usize::from(c - b'0')).min(1_000_000));
    }
    value
}
struct Formatter<'a> {
    specs: BTreeMap<u8, (&'a [u8], bool)>,
    length: bool,
    quote_literal: bool,
}
impl Formatter<'_> {
    fn part(
        &self,
        input: &mut Input<'_>,
        stop: Option<u8>,
        sh: &mut Shell<'_>,
        depth: usize,
    ) -> Result<Vec<u8>> {
        if depth > 64 {
            return Err(Fault::error("format nested too deeply"));
        }
        let mut out = Vec::new();
        while let Some(c) = input.next() {
            if Some(c) == stop {
                return Ok(out);
            }
            if c != b'%' {
                out.push(c);
                continue;
            }
            let original = input.clone();
            let right = input.next_if_eq(&b'-').is_some();
            let width = digits(input);
            let precision = if input.next_if_eq(&b'.').is_some() {
                digits(input)
            } else {
                None
            };
            match input.next() {
                Some(b'(') if input.peek().is_none() => out.extend_from_slice(b"%("),
                Some(b'(') => {
                    let negative = input.next_if_eq(&b'-').is_some() || right;
                    let limit = digits(input).or(width).unwrap_or(0) as i64;
                    let key = input
                        .next()
                        .ok_or_else(|| Fault::error("missing conditional key"))?;
                    let sep = input
                        .next()
                        .ok_or_else(|| Fault::error("missing separator"))?;
                    let value = self.specs.get(&key).map_or(&b""[..], |s| s.0);
                    let yes = if self.length {
                        let n = columns(value, sh.options.contains("multibyte")) as i64;
                        if negative { n <= limit } else { n > limit }
                    } else {
                        let number = sh.math(text(value)?).map_err(|error| Fault {
                            code: 0,
                            ends_list: true,
                            ..error
                        })?;
                        number.integer() == if negative { -limit } else { limit }
                    };
                    let left = self.part(input, Some(sep), sh, depth + 1)?;
                    let other = self.part(input, Some(b')'), sh, depth + 1)?;
                    out.extend_from_slice(if yes { &left } else { &other });
                }
                Some(key) if self.specs.contains_key(&key) => {
                    let (value, quoted) = self.specs[&key];
                    // Field limits count bytes, even when precision splits a
                    // character. Escaped percent signs don't consume width.
                    let value = &value[..precision.unwrap_or(value.len()).min(value.len())];
                    let pad = width.unwrap_or(0).saturating_sub(value.len());
                    if right {
                        out.extend(std::iter::repeat_n(b' ', pad));
                    }
                    if quoted {
                        for &byte in value {
                            out.push(byte);
                            if byte == b'%' {
                                out.push(byte);
                            }
                        }
                    } else {
                        out.extend_from_slice(value);
                    }
                    if !right {
                        out.extend(std::iter::repeat_n(b' ', pad));
                    }
                }
                Some(c @ (b'%' | b')')) if width.is_none() && !right => {
                    out.push(c);
                    if c == b'%' && self.quote_literal {
                        out.push(c);
                    }
                }
                _ => {
                    out.push(b'%');
                    *input = original;
                }
            }
        }
        if stop.is_some() {
            return Err(Fault::error("unterminated format conditional"));
        }
        Ok(out)
    }
}
impl Shell<'_> {
    pub(crate) fn zformat(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut flags = String::new();
        while let Some((word, rest)) = args.split_first() {
            let Some(options) = text(word)?.strip_prefix('-') else {
                break;
            };
            args = rest;
            if matches!(options, "" | "-") {
                break;
            }
            if options.chars().any(|c| !"afFqQ".contains(c)) {
                let what = if options.chars().count() == 1 {
                    "option"
                } else {
                    "argument"
                };
                return Err(Fault::error(format!("invalid {what}: -{options}")));
            }
            flags.push_str(options);
        }
        let [p, fmt, specs @ ..] = args else {
            return Err(Fault::error("not enough arguments"));
        };
        let modes: HashSet<_> = flags.chars().filter(|c| "afF".contains(*c)).collect();
        if modes.len() != 1 {
            return Err(Fault::error(if modes.is_empty() {
                "one of -afF expected"
            } else {
                "only one of -afF allowed"
            }));
        }
        let p = text(p)?;
        if flags.contains('a') {
            if flags.contains(['q', 'Q']) {
                return Err(Fault::error("-qQ not allowed with -a"));
            }
            let mut items = vec![];
            let mut width = 0;
            for v in specs {
                let mut key = Vec::new();
                let mut chars = v.iter();
                let mut tail = None;
                while let Some(&c) = chars.next() {
                    if c == b'\\' {
                        key.push(chars.next().copied().unwrap_or(c));
                    } else if c == b':' {
                        let rest = chars.as_slice();
                        tail = (!rest.is_empty()).then_some(rest);
                        break;
                    } else {
                        key.push(c);
                    }
                }
                let len = columns(&key, self.options.contains("multibyte"));
                if tail.is_some() {
                    width = width.max(len);
                }
                items.push((key, len, tail));
            }
            let values = items
                .into_iter()
                .map(|(mut k, len, v)| {
                    if let Some(v) = v {
                        k.extend(std::iter::repeat_n(b' ', width - len));
                        k.extend_from_slice(fmt);
                        k.extend_from_slice(v);
                    }
                    k
                })
                .collect();
            self.assign(p, Data::Array(values), false, fds)?;
        } else {
            if flags.contains('q') && flags.contains('Q') {
                return Err(Fault::error("only one of -qQ allowed"));
            }
            let mut formatter = Formatter {
                specs: BTreeMap::new(),
                length: flags.contains('F'),
                quote_literal: flags.contains('q'),
            };
            for s in specs {
                let n = s.iter().take_while(|&&b| b == b'%').count();
                let invalid = || {
                    let visible: Vec<_> = s
                        .iter()
                        .copied()
                        .flat_map(expansion::visible_byte)
                        .collect();
                    Fault::error(format!(
                        "invalid spec: {}",
                        String::from_utf8_lossy(&visible)
                    ))
                };
                let [key, b':', value @ ..] = &s[n..] else {
                    return Err(invalid());
                };
                if key.is_ascii_digit() || b"%-.)".contains(key) {
                    return Err(invalid());
                }
                formatter.specs.insert(
                    *key,
                    (value, n == 1 || n == 0 && flags.contains(['q', 'Q'])),
                );
            }
            let value = formatter
                .part(&mut fmt.iter().copied().peekable(), None, self, 0)
                .map_err(|error| {
                    if error.ends_list {
                        return error;
                    }
                    Fault::error(format!(
                        "malformed format string: {}",
                        String::from_utf8_lossy(fmt)
                    ))
                })?;
            self.assign(p, Data::Scalar(value), false, fds)?;
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::eval_at;

    #[test]
    fn field_width_and_precision_count_bytes_even_inside_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        for (option, fmt, expected) in [
            (
                "-f",
                "<%3x>|<%-4.2x>|<%.1x>",
                &b"<\xc3\xa9 >|<  \xc3\xa9>|<\xc3>"[..],
            ),
            (
                "-F",
                "<%3x>|<%-4.2x>|<%.1x>|%(1x.y.n)",
                b"<\xc3\xa9 >|<  \xc3\xa9>|<\xc3>|n",
            ),
        ] {
            let args = [option, "v", fmt, "x:é"].map(|s| s.as_bytes().to_vec());
            state.shell.zformat(&args, &state.fds).unwrap();
            assert_eq!(state.shell.get("v").unwrap().scalar(), expected);
        }
    }

    #[test]
    fn alignment_uses_display_columns_and_ignores_empty_descriptions() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"zformat -a a ' | ' 'é:one' '界:two' 'abc:three' 'alone' 'longlong:' ':empty' 'a\:b:tail' 'x:foo\:bar'
               print -rl -- "$a[@]"
               zformat -F out '%(1x.y.n)' x:界; print -r -- $out"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(
            out,
            "é   | one\n界  | two\nabc | three\nalone\nlonglong\n    | empty\na:b | tail\nx   | foo\\:bar\ny\n"
        );
    }

    #[test]
    fn specifier_must_fit_in_one_byte() {
        let dir = tempfile::tempdir().unwrap();
        let (status, _, _) = eval_at("zformat -F out '%é' é:ok", dir.path());
        assert_eq!(status.last, 1);
    }
}
