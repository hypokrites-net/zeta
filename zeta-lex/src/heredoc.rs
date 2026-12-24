// Follows zsh Src/exec.c (gethere) and Src/utils.c (getkeystring); zsh's licence applies, see THIRD-PARTY-NOTICES.md.
use super::SourceEncoding;
use std::ops::Range;

/// Locations in the decoded script, before quote removal and line folding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HereDocSource {
    pub delimiter: Range<usize>,
    pub body: Option<Range<usize>>,
    pub rc_quotes: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HereDoc {
    pub delimiter: String,
    delimiter_bytes: Vec<u8>,
    encoding: SourceEncoding,
    pub quoted: bool,
    pub strip_tabs: bool,
    pub terminated: bool,
    pub text: String,
    origin: Option<HereDocSource>,
}

impl HereDoc {
    pub fn origin(&self) -> Option<&HereDocSource> {
        self.origin.as_ref()
    }

    pub fn from_source(
        source: &str,
        delimiter: Range<usize>,
        strip_tabs: bool,
        rc_quotes: bool,
        encoding: SourceEncoding,
    ) -> Self {
        let mut doc =
            Self::with_encoding(&source[delimiter.clone()], strip_tabs, rc_quotes, encoding);
        doc.origin = Some(HereDocSource {
            delimiter,
            body: None,
            rc_quotes,
        });
        doc
    }

    pub fn raw_delimiter(&self) -> (&[u8], SourceEncoding) {
        (&self.delimiter_bytes, self.encoding)
    }

    pub fn from_compiled(
        raw: &[u8],
        encoding: SourceEncoding,
        quoted: bool,
        strip_tabs: bool,
        terminated: bool,
        text: &str,
    ) -> Self {
        Self {
            delimiter: super::decode_source(raw).to_string(),
            delimiter_bytes: raw.into(),
            encoding,
            quoted,
            strip_tabs,
            terminated,
            text: text.into(),
            origin: None,
        }
    }

    pub fn new(raw: &str, strip_tabs: bool, rc_quotes: bool) -> Self {
        Self::with_encoding(raw, strip_tabs, rc_quotes, SourceEncoding::Utf8)
    }

    pub fn with_encoding(
        raw: &str,
        strip_tabs: bool,
        rc_quotes: bool,
        encoding: SourceEncoding,
    ) -> Self {
        let mut delimiter = Vec::new();
        let mut quote = None;
        let mut quoted = false;
        let mut ansi = false;
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            match (quote, c) {
                (Some('\''), '\'') if !ansi && rc_quotes && chars.next_if_eq(&'\'').is_some() => {
                    delimiter.push(b'\'')
                }
                (Some(q), c) if q == c => {
                    quote = None;
                    ansi = false;
                }
                (None, '$') if chars.next_if_eq(&'\'').is_some() => {
                    ansi = true;
                    quoted = true;
                    quote = Some('\'');
                }
                (Some('\''), '\\') if ansi => ansi_escape(&mut chars, &mut delimiter, encoding),
                (None, '\'' | '"') => {
                    quote = Some(c);
                    quoted = true;
                }
                (None, '\\') => {
                    if let Some(c) = chars.next()
                        && c != '\n'
                    {
                        push_char(&mut delimiter, c, encoding);
                        quoted = true;
                    }
                }
                (Some('"'), '\\') if chars.peek().is_some_and(|c| "$`\"\\\n".contains(*c)) => {
                    let escaped = chars.next().unwrap();
                    if escaped != '\n' {
                        push_char(&mut delimiter, escaped, encoding)
                    }
                }
                _ => push_char(&mut delimiter, c, encoding),
            }
        }
        if strip_tabs {
            let tabs = delimiter.iter().take_while(|b| **b == b'\t').count();
            delimiter.drain(..tabs);
        }
        Self {
            delimiter: super::decode_source(&delimiter).to_string(),
            delimiter_bytes: delimiter,
            encoding,
            quoted,
            strip_tabs,
            terminated: false,
            text: String::new(),
            origin: None,
        }
    }

    pub fn read(&mut self, source: &str, mut pos: usize) -> usize {
        let start = pos;
        let mut line = String::new();
        let mut continued = false;
        while pos < source.len() {
            let rest = &source[pos..];
            let end = rest.find('\n').unwrap_or(rest.len());
            let physical = &rest[..end];
            let physical = if self.strip_tabs && !continued {
                physical.trim_start_matches('\t')
            } else {
                physical
            };
            let newline = end < rest.len();
            pos += end + usize::from(newline);
            line.push_str(physical);
            if !self.quoted
                && newline
                && physical.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1
            {
                continued = true;
                line.pop();
                continue;
            }
            let matches = match self.encoding {
                SourceEncoding::Utf8 => line.as_bytes() == self.delimiter_bytes,
                SourceEncoding::SingleByte => line
                    .chars()
                    .map(|c| c as u8)
                    .eq(self.delimiter_bytes.iter().copied()),
            };
            if matches {
                self.terminated = true;
                line.clear();
                break;
            }
            self.text.push_str(&line);
            if newline {
                self.text.push('\n')
            }
            line.clear();
            continued = false;
        }
        self.text.push_str(&line);
        if let Some(origin) = &mut self.origin {
            origin.body = Some(start..pos);
        }
        pos
    }
}

fn push_char(bytes: &mut Vec<u8>, c: char, encoding: SourceEncoding) {
    match encoding {
        SourceEncoding::Utf8 => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        SourceEncoding::SingleByte => bytes.push(c as u8),
    }
}

/// Decode the contents between the delimiters of a parsed $'...' quote.
pub fn dollar_quoted_bytes(contents: &str, encoding: SourceEncoding) -> Vec<u8> {
    dollar_quoted_in_locale(contents, encoding, false).0
}

/// In the C locale, only ASCII code points can be converted to characters.
/// Raw input bytes and octal/hex byte escapes are independent of the locale.
pub fn dollar_quoted_in_locale(
    contents: &str,
    encoding: SourceEncoding,
    ascii: bool,
) -> (Vec<u8>, bool) {
    let (bytes, replacements) = dollar_quoted_with_replacements(contents, encoding, ascii);
    (bytes, replacements != 0)
}

/// Return the decoded bytes and the number of one-byte locale substitutions.
/// Literal question marks are ordinary input and do not count as substitutions.
pub fn dollar_quoted_with_replacements(
    contents: &str,
    encoding: SourceEncoding,
    ascii: bool,
) -> (Vec<u8>, usize) {
    let mut replacements = 0;
    let mut bytes = Vec::new();
    let mut chars = contents.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let check = ascii && matches!(chars.peek(), Some('u' | 'U'));
            let start = bytes.len();
            ansi_escape(&mut chars, &mut bytes, encoding);
            if check && !bytes[start..].is_ascii() {
                bytes.truncate(start);
                bytes.push(b'?');
                replacements += 1;
            }
        } else {
            push_char(&mut bytes, c, encoding);
        }
    }
    (bytes, replacements)
}

/// Decode one backslash escape for an arithmetic character constant, returning
/// its value and the number of source bytes consumed after the backslash.
pub fn escaped_character(contents: &str, encoding: SourceEncoding) -> Option<(u32, usize)> {
    let mut chars = contents.chars().peekable();
    let mut bytes = Vec::new();
    ansi_escape(&mut chars, &mut bytes, encoding);
    let value = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| s.chars().next())
        .map(u32::from)
        .or_else(|| bytes.first().copied().map(u32::from))?;
    let remaining: usize = chars.map(char::len_utf8).sum();
    Some((value, contents.len() - remaining))
}

fn ansi_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut Vec<u8>,
    encoding: SourceEncoding,
) {
    let Some(mut c) = chars.next() else { return };
    let (mut control, mut meta) = (false, false);
    while matches!(c, 'C' | 'M') {
        if c == 'C' {
            control = true
        } else {
            meta = true
        }
        chars.next_if_eq(&'-');
        let Some(next) = chars.next() else { return };
        if next != '\\' {
            let byte = next as u8;

            out.push(byte);
            apply_modifiers(out, control, meta);
            return;
        }
        let Some(next) = chars.next() else { return };
        c = next;
    }

    let value = match c {
        'a' => '\x07',
        'b' => '\x08',
        'e' | 'E' => '\x1b',
        'f' => '\x0c',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'v' => '\x0b',
        '\\' | '\'' => c,
        '0'..='7' | 'x' | 'u' | 'U' => {
            let (radix, digits, mut code) = match c {
                'x' => (16, 2, 0),
                'u' => (16, 4, 0),
                'U' => (16, 8, 0),
                _ => (8, 2, c.to_digit(8).unwrap()),
            };
            for _ in 0..digits {
                let Some(digit) = chars.peek().and_then(|c| c.to_digit(radix)) else {
                    break;
                };
                chars.next();
                code = code * radix + digit;
            }
            if radix == 8 || c == 'x' {
                out.push(code as u8);
                apply_modifiers(out, control, meta);
                return;
            }
            char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER)
        }
        _ => c,
    };
    // Unicode escapes produce UTF-8 bytes even when the source contains legacy bytes.
    push_char(
        out,
        value,
        if matches!(c, 'u' | 'U') {
            SourceEncoding::Utf8
        } else {
            encoding
        },
    );
    apply_modifiers(out, control, meta)
}

fn apply_modifiers(bytes: &mut [u8], control: bool, meta: bool) {
    if let Some(byte) = bytes.last_mut() {
        if control {
            *byte = if *byte == b'?' { 0x7f } else { *byte & 0x9f };
        }
        if meta {
            *byte |= 0x80;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SourceEncoding;
    #[test]
    fn quoted_and_tab_stripped() {
        let mut h = HereDoc::new("'E'OF", true, false);
        let src = "\t$HOME\\\n\tEOF\nrest";
        assert_eq!(&src[h.read(src, 0)..], "rest");
        assert_eq!(h.text, "$HOME\\\n");
        assert!(h.quoted);
    }

    #[test]
    fn constructors_preserve_flags_and_source_ranges() {
        let h = HereDoc::new("\\E'OF", true, false);
        assert_eq!(h.delimiter, "EOF");
        assert_eq!(h.raw_delimiter(), (b"EOF".as_slice(), SourceEncoding::Utf8));
        assert!(h.quoted);
        assert!(h.strip_tabs);
        assert!(!h.terminated);
        assert_eq!(h.text, "");

        let source = "x 'END' y";
        let h = HereDoc::from_source(source, 2..7, false, true, SourceEncoding::Utf8);
        assert_eq!(h.delimiter, "END");
        assert_eq!(
            h.origin(),
            Some(&HereDocSource {
                delimiter: 2..7,
                body: None,
                rc_quotes: true
            })
        );
    }

    #[test]
    fn read_handles_empty_body_eof_and_terminator() {
        let mut h = HereDoc::new("END", false, false);
        assert_eq!(h.read("END\ntrailing", 0), 4);
        assert!(h.terminated);
        assert_eq!(h.text, "");

        let mut h = HereDoc::new("OTHER", false, false);
        assert_eq!(h.read("one\ntwo", 0), 7);
        assert!(!h.terminated);
        assert_eq!(h.text, "one\ntwo");
        assert_eq!(h.origin(), None);

        let mut h = HereDoc::from_source("END\n", 0..3, false, false, SourceEncoding::Utf8);
        assert_eq!(h.read("body\nEND\n", 0), 9);
        assert_eq!(h.origin().unwrap().body, Some(0..9));
    }

    #[test]
    fn compiled_single_byte_and_dollar_escapes() {
        let h = HereDoc::from_compiled(&[0xe9], SourceEncoding::SingleByte, true, true, true, "ok");
        assert_eq!(h.raw_delimiter(), (&[0xe9][..], SourceEncoding::SingleByte));
        assert_eq!(h.delimiter, "é");
        assert_eq!(h.text, "ok");

        assert_eq!(
            dollar_quoted_bytes("A\\n\\x41\\101", SourceEncoding::Utf8),
            b"A\nAA"
        );
        assert_eq!(
            dollar_quoted_in_locale("\\u00e9?", SourceEncoding::Utf8, true),
            (b"??".to_vec(), true)
        );
        assert_eq!(
            dollar_quoted_with_replacements("?", SourceEncoding::Utf8, true),
            (b"?".to_vec(), 0)
        );
    }

    #[test]
    fn escaped_character_reports_value_and_consumption() {
        assert_eq!(
            escaped_character("nrest", SourceEncoding::Utf8),
            Some((10, 1))
        );
        assert_eq!(
            escaped_character("x41z", SourceEncoding::Utf8),
            Some((65, 3))
        );
        assert_eq!(escaped_character("", SourceEncoding::Utf8), None);
        assert_eq!(escaped_character("u", SourceEncoding::Utf8), Some((0, 1)));
    }
}
