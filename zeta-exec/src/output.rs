// Follows zsh Src/builtin.c (bin_print, BIN_ECHO) and Src/utils.c
// (getkeystring). Paul Falstad's zsh notice applies; see LICENSE.md.
use crate::{Data, Descriptors, Fault, Result, Shell, expansion, platform};
use std::io::Write;

fn column_width(bytes: &[u8]) -> usize {
    let mut width = 0;
    let mut escaped = false;
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if escaped {
                escaped = !c.is_ascii_alphabetic();
            } else if c == '\x1b' {
                escaped = true;
            } else {
                width += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
            }
        }
        for &b in chunk.invalid() {
            // A standalone CSI byte starts a sequence just like ESC [.
            if b == 0x9b {
                escaped = true;
            } else if !escaped {
                width += 1;
            }
        }
    }
    width
}

fn expand_tabs(
    bytes: &[u8],
    width: usize,
    all: bool,
    column: &mut usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    let mut leading = true;
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c == '\t' {
                let spaces = width - *column % width;
                if all || leading {
                    out.try_reserve(spaces)
                        .map_err(|_| Fault::error("print output too large"))?;
                    out.extend(std::iter::repeat_n(b' ', spaces));
                } else {
                    out.push(b'\t');
                }
                *column += spaces;
            } else {
                out.extend(c.encode_utf8(&mut [0; 4]).bytes());
                leading = matches!(c, '\n' | '\r');
                if leading {
                    *column = 0;
                } else {
                    *column += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                }
            }
        }
        if !chunk.invalid().is_empty() {
            out.extend(chunk.invalid());
            *column += chunk.invalid().len();
            leading = false;
        }
    }
    Ok(())
}

pub(crate) fn output(echo: bool, mut args: &[Vec<u8>]) -> Result<Vec<u8>> {
    let (mut no_newline, mut raw, mut lines, mut escape) = (false, false, false, false);
    while let Some((arg, tail)) = args.split_first() {
        if arg == b"-" || !echo && arg == b"--" {
            args = tail;
            break;
        }
        let Some(flags) = arg.strip_prefix(b"-") else {
            break;
        };
        if flags.first().is_some_and(u8::is_ascii_digit) {
            break;
        }
        let valid = if echo { b"neE" } else { b"rnl" };
        if !flags.iter().all(|f| valid.contains(f)) {
            if echo {
                break;
            }
            return Err(Fault::unsupported(format!(
                "print option {}",
                String::from_utf8_lossy(arg)
            )));
        }
        for flag in flags {
            match flag {
                b'n' => no_newline = true,
                b'r' | b'E' => raw = true,
                b'l' => lines = true,
                b'e' => escape = true,
                _ => unreachable!(),
            }
        }
        args = tail;
    }
    let mut bytes = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i != 0 {
            bytes.push(if lines { b'\n' } else { b' ' });
        }
        if raw && !escape {
            bytes.extend_from_slice(arg);
        } else if escapes(arg, &mut bytes, echo) {
            return Ok(bytes);
        }
    }
    if !no_newline {
        bytes.push(b'\n');
    }
    Ok(bytes)
}

pub(super) fn escapes(arg: &[u8], out: &mut Vec<u8>, echo: bool) -> bool {
    decode_escapes(
        arg,
        out,
        if echo {
            EscapeMode::Echo
        } else {
            EscapeMode::Print
        },
    )
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum EscapeMode<'a> {
    Print,
    Echo,
    PrintfFormat,
    PercentB,
    Parameter(&'a [u8]),
}

pub(super) fn decode_escapes(arg: &[u8], out: &mut Vec<u8>, mode: EscapeMode<'_>) -> bool {
    let echo = mode == EscapeMode::Echo;
    let flags = if let EscapeMode::Parameter(flags) = mode {
        Some(flags)
    } else {
        None
    };
    let octal = flags.map_or(!echo && mode != EscapeMode::PercentB, |f| f.contains(&b'o'));
    let emacs = flags.map_or(mode == EscapeMode::Print, |f| f.contains(&b'e'));
    let mut chars = arg.iter().copied().peekable();
    let (mut control, mut meta) = (false, false);
    while let Some(c) = chars.next() {
        if c == b'^'
            && !control
            && flags.is_some_and(|f| f.contains(&b'c'))
            && chars.peek().is_some()
        {
            control = true;
            continue;
        }
        let byte = if c != b'\\' {
            c
        } else {
            let Some(c) = chars.next() else {
                out.push(b'\\');
                break;
            };
            match c {
                b'a' => 7,
                b'b' => 8,
                b'c' if flags.is_none() => return true,
                b'e' => 27,
                b'E' if emacs || flags.is_some() => 27,
                b'f' => 12,
                b'n' => 10,
                b'r' => 13,
                b't' => 9,
                b'v' => 11,
                b'\\' => 92,
                b'C' | b'M' if emacs => {
                    chars.next_if_eq(&b'-');
                    if c == b'C' {
                        control = true;
                    } else {
                        meta = true;
                    }
                    continue;
                }
                b'0'..=b'7' | b'x' | b'u' | b'U' if octal || !matches!(c, b'1'..=b'7') => {
                    let (radix, max, mut n) = match c {
                        b'x' => (16, 2, 0),
                        b'u' => (16, 4, 0),
                        b'U' => (16, 8, 0),
                        _ if !octal => (8, 3, 0),
                        _ => (8, 2, u32::from(c - b'0')),
                    };
                    for _ in 0..max {
                        let Some(d) = chars.peek().and_then(|&c| char::from(c).to_digit(radix))
                        else {
                            break;
                        };
                        n = n * radix + d;
                        chars.next();
                    }
                    if matches!(c, b'u' | b'U') {
                        out.extend_from_slice(
                            char::from_u32(n)
                                .unwrap_or(char::REPLACEMENT_CHARACTER)
                                .encode_utf8(&mut [0; 4])
                                .as_bytes(),
                        );
                        continue;
                    }
                    n as u8
                }
                _ => {
                    if mode != EscapeMode::Print {
                        out.push(b'\\');
                    }
                    c
                }
            }
        };
        let byte = if control {
            if byte == b'?' { 127 } else { byte & 0x9f }
        } else {
            byte
        };
        out.push(if meta { byte | 128 } else { byte });
        control = false;
        meta = false;
    }
    false
}

fn format_position(fmt: &[u8], i: &mut usize, available: usize) -> Result<Option<usize>> {
    let start = *i;
    let digits = fmt[start..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digits == 0 || fmt.get(start + digits) != Some(&b'$') {
        return Ok(None);
    }
    let text = std::str::from_utf8(&fmt[start..start + digits]).unwrap();
    let n = text.parse::<usize>().unwrap_or(usize::MAX);
    if n == 0 || n > available {
        return Err(Fault {
            builtin: Some("printf"),
            ..Fault::error(format!("{text}: argument specifier out of range"))
        });
    }
    *i = start + digits + 1;
    Ok(Some(n - 1))
}
fn general_float(f: f64, precision: usize, alternate: bool, upper: bool) -> String {
    let precision = precision.max(1);
    let scientific = format!("{:.*e}", precision - 1, f);
    let (mantissa, e) = scientific.split_once('e').unwrap();
    let exp = e.parse::<i32>().unwrap();
    let compact = |s: String| {
        if !alternate && s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            s
        }
    };
    if exp < -4 || exp >= precision as i32 {
        format!(
            "{}{}{exp:+03}",
            compact(mantissa.into()),
            if upper { 'E' } else { 'e' }
        )
    } else {
        compact(format!("{:.*}", (precision as i32 - 1 - exp) as usize, f))
    }
}
impl Shell<'_> {
    pub fn print_formatted(
        &mut self,
        name: &str,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let mut fd = 1;
        let mut explicit_fd = false;
        let mut prompt = false;
        let mut coprocess = None;
        let mut mode = vec![];
        let mut fmt = None;
        let mut sort = false;
        let mut reverse = false;
        let mut insensitive = false;
        let mut nul = false;
        let mut columns = None;
        let mut auto_columns = false;
        let mut tab_stops = None;
        let mut across = false;
        let mut abbreviate = false;
        let mut pattern = None;
        let mut destination = None;
        let mut history = false;
        let mut editor_stack = false;
        let mut status = 0;
        if name == "printf" {
            if let [flag, key, rest @ ..] = args
                && flag == b"-v"
            {
                destination = Some(key.as_slice());
                args = rest;
            }
            if args.first().is_some_and(|a| a == b"--") {
                args = &args[1..];
            }
            let (f, a) = args.split_first().ok_or_else(|| Fault {
                builtin: Some("printf"),
                ..Fault::error("not enough arguments")
            })?;
            fmt = Some(f.as_slice());
            args = a;
        } else {
            while let Some((arg, tail)) = args.split_first() {
                if arg.starts_with(b"-") && arg.iter().all(|&c| c == b'-') {
                    args = tail;
                    break;
                }
                let Some(flags) = arg.strip_prefix(b"-") else {
                    break;
                };
                if flags.first().is_some_and(u8::is_ascii_digit) {
                    break;
                }
                args = tail;
                for (i, &flag) in flags.iter().enumerate() {
                    match flag {
                        b'n' | b'l' | b'r' => mode.push(flag),
                        b'R' => mode.push(b'r'),
                        b'p' => coprocess = Some(self.coprocess_fd(true)?),
                        b'N' => nul = true,
                        b'a' => across = true,
                        b'c' => auto_columns = true,
                        b'C' | b'x' | b'X' => {
                            let mut count = &flags[i + 1..];
                            if count.is_empty() {
                                let (v, t) = args.split_first().ok_or_else(|| {
                                    Fault::error(format!("argument expected: -{}", flag as char))
                                })?;
                                count = v;
                                args = t;
                            }
                            if flag == b'C' {
                                columns = Some(count);
                            } else if flag == b'X' || tab_stops.is_none() {
                                tab_stops = Some((count, flag == b'X'));
                            }
                            break;
                        }
                        b's' => history = true,
                        b'z' => editor_stack = true,
                        b'o' => sort = true,
                        b'O' => {
                            sort = true;
                            reverse = true;
                        }
                        b'i' => insensitive = true,
                        b'D' => abbreviate = true,
                        b'P' => prompt = true,
                        b'u' => {
                            coprocess = None;
                            explicit_fd = true;
                            let remaining = &flags[i + 1..];
                            let digits = if !remaining.is_empty() {
                                remaining
                            } else {
                                let (v, t) = args
                                    .split_first()
                                    .ok_or_else(|| Fault::error("descriptor required"))?;
                                args = t;
                                v
                            };
                            fd = std::str::from_utf8(digits)
                                .ok()
                                .and_then(|v| v.parse().ok())
                                .ok_or_else(|| Fault {
                                    builtin: Some("print"),
                                    ..Fault::error(format!(
                                        "number expected after -u: {}",
                                        String::from_utf8_lossy(digits)
                                    ))
                                })?;
                            break;
                        }
                        b'f' | b'm' | b'v' => {
                            // The remainder of a clustered option is the operand.
                            // `print -fC2` formats with "C2"; it does not set columns.
                            let mut operand = &flags[i + 1..];
                            if operand.is_empty() {
                                let (v, t) = args.split_first().ok_or_else(|| Fault {
                                    builtin: Some("print"),
                                    ..Fault::error(format!("argument expected: -{}", flag as char))
                                })?;
                                operand = v;
                                args = t;
                            }
                            match flag {
                                b'f' => fmt = Some(operand),
                                b'v' => destination = Some(operand),
                                _ => pattern = Some(operand),
                            }
                            break;
                        }
                        _ => {
                            return Err(Fault::unsupported(format!(
                                "print option -{}",
                                flag as char
                            )));
                        }
                    }
                }
            }
        }
        let mut values = args.to_vec();
        if let Some(p) = pattern {
            let pattern = self.compile_pattern(p)?;
            values.retain(|s| pattern.matches(s));
            if values.is_empty() {
                return Ok(0);
            }
        }
        let column_mode = auto_columns || columns.is_some();
        if column_mode && (history || editor_stack) {
            return Err(Fault::error("-c or -C not allowed with -s, -S, or -z"));
        }
        if explicit_fd && coprocess.is_none() && platform::file(fds, fd).is_err() {
            return Err(Fault {
                builtin: Some("print"),
                ..Fault::error(format!("bad file number: {fd}"))
            });
        }
        let raw = mode.contains(&b'r');
        if fmt.is_none() && !raw && (sort || prompt || column_mode) {
            for (i, value) in values.iter_mut().enumerate() {
                let mut decoded = vec![];
                let stop = escapes(value, &mut decoded, false);
                *value = decoded;
                if stop {
                    values.truncate(i + 1);
                    mode.push(b'n');
                    break;
                }
            }
            mode.push(b'r');
        }
        if prompt {
            for value in &mut values {
                *value = self
                    .expand_prompt(String::from_utf8_lossy(value).into_owned(), fds)
                    .into_bytes();
            }
        }
        if abbreviate {
            self.abbreviate_home(&mut values);
        }
        if sort {
            if fmt.is_some() && values.is_empty() {
                return Ok(0);
            }
            if insensitive && self.options.contains_id(opt!("multibyte")) {
                values.sort_by_cached_key(|s| {
                    let mut key = Vec::with_capacity(s.len());
                    for chunk in s.utf8_chunks() {
                        key.extend_from_slice(chunk.valid().to_lowercase().as_bytes());
                        key.extend_from_slice(chunk.invalid());
                    }
                    key
                });
            } else if insensitive {
                values.sort_by_cached_key(|s| s.to_ascii_lowercase());
            } else {
                values.sort();
            }
            if reverse {
                values.reverse();
            }
        }
        if history && fmt.is_none() {
            if !mode.contains(&b'r') {
                for v in &mut values {
                    let mut decoded = vec![];
                    escapes(v, &mut decoded, false);
                    *v = decoded;
                }
            }
            self.history_settings()?;
            let event = self.history.inject_words(&values);
            if event == self.active_event {
                self.active_event = None;
            }
            return Ok(0);
        }
        let mode_no_newline = mode.contains(&b'n');
        let mut fields = destination
            .filter(|key| {
                fmt.is_some()
                    && matches!(
                        self.get(&String::from_utf8_lossy(key)),
                        Some(Data::Array(_))
                    )
            })
            .map(|_| Vec::new());
        let bytes = if let Some(fmt) = fmt {
            let mut bytes = vec![];
            let result = self.printf(fmt, &values, fds, &mut bytes, raw, fields.as_mut());
            if let Ok(code) = result {
                status = code;
            } else if let Err(e) = result {
                if destination.is_none() {
                    coprocess
                        .as_deref()
                        .map_or_else(|| platform::file(fds, fd), Ok)?
                        .write_all(&bytes)?;
                }
                return Err(e);
            }
            bytes
        } else if column_mode {
            let multibyte = self.options.contains_id(opt!("multibyte"));
            let widths: Vec<_> = values
                .iter()
                .map(|v| if multibyte { column_width(v) } else { v.len() })
                .collect();
            let (cols, width) = if let Some(count) = columns {
                let count = String::from_utf8_lossy(count);
                let cols = count
                    .parse::<i32>()
                    .map_err(|_| Fault::error(format!("number expected after -C: {count}")))?;
                if cols <= 0 {
                    return Err(Fault::error(format!("invalid number of columns: {count}")));
                }
                let cols = cols as usize;
                let rows = values.len().div_ceil(cols);
                // Only cells before the final column need padding.
                let width = widths
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| {
                        if across {
                            i % cols + 1 < cols
                        } else {
                            i / rows + 1 < cols
                        }
                    })
                    .map(|(_, w)| *w)
                    .max()
                    .unwrap_or(0)
                    + 2;
                (cols, width)
            } else {
                let screen = String::from_utf8_lossy(&self.current("COLUMNS").data.scalar())
                    .parse::<usize>()
                    .unwrap_or(80);
                let cell = widths.iter().max().copied().unwrap_or(0) + 2;
                ((screen.saturating_add(1) / cell).max(1), cell)
            };
            let rows = values.len().div_ceil(cols);
            let mut out = Vec::new();
            for row in 0..rows {
                for col in 0..cols {
                    let i = if across {
                        row * cols + col
                    } else {
                        col * rows + row
                    };
                    let Some(v) = values.get(i) else { break };
                    out.extend(v);
                    if col + 1 < cols && (across || i + rows < values.len()) {
                        out.extend(std::iter::repeat_n(b' ', width - widths[i]));
                    }
                }
                out.push(if nul { 0 } else { b'\n' });
            }
            out
        } else if let Some((width, all)) = tab_stops {
            let width = String::from_utf8_lossy(width);
            let width = width
                .parse::<i32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| {
                    Fault::error(format!("positive integer expected after -x: {width}"))
                })? as usize;
            let mut column = 0;
            let mut out = Vec::new();
            let mut terminated = false;
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    if mode.contains(&b'l') {
                        out.push(b'\n');
                        column = 0;
                    } else if nul {
                        out.push(0);
                    } else {
                        out.push(b' ');
                        column += 1;
                    }
                }
                let mut decoded = Vec::new();
                let bytes = if mode.contains(&b'r') {
                    value
                } else {
                    terminated = escapes(value, &mut decoded, false);
                    &decoded
                };
                expand_tabs(bytes, width, all, &mut column, &mut out)?;
                if terminated {
                    break;
                }
            }
            if !mode_no_newline && !terminated {
                out.push(if nul { 0 } else { b'\n' });
            }
            out
        } else if nul {
            let mut out = vec![];
            for arg in &values {
                if mode.contains(&b'r') {
                    out.extend(arg);
                } else if escapes(arg, &mut out, false) {
                    break;
                }
                out.push(0);
            }
            if mode.contains(&b'n') {
                out.pop();
            }
            out
        } else {
            let mut argv = vec![];
            if !mode.is_empty() {
                mode.insert(0, b'-');
                argv.push(mode);
            }
            argv.push(b"--".into());
            argv.extend(values);
            output(false, &argv)?
        };
        if history {
            self.history_settings()?;
            let event = self.history.inject(&bytes);
            if event == self.active_event {
                self.active_event = None;
            }
        } else if editor_stack || destination.is_some() {
            let mut v = bytes;
            if fmt.is_none() && !column_mode && !mode_no_newline && v.last() == Some(&b'\n') {
                v.pop();
            }
            if editor_stack {
                let cursor = String::from_utf8_lossy(&v).chars().count();
                self.line_stack().push((v, cursor));
            } else if let Some(key) = destination {
                let data = if let Some(mut fields) = fields.filter(|f| !f.is_empty()) {
                    fields.push(v);
                    Data::Array(fields)
                } else {
                    Data::Scalar(v)
                };
                self.assign(&String::from_utf8_lossy(key), data, false, fds)?;
            }
        } else if let Some(mut out) = coprocess.as_deref() {
            out.write_all(&bytes)?;
        } else {
            crate::redirect::write_fd(self, fds, fd, &bytes)?;
        }
        Ok(status)
    }
    fn printf(
        &mut self,
        fmt: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
        out: &mut Vec<u8>,
        once: bool,
        mut fields: Option<&mut Vec<Vec<u8>>>,
    ) -> Result<i32> {
        let mut status = 0;
        let mut offset = 0;
        loop {
            let begin = out.len();
            let mut i = 0;
            let mut next = 0;
            let mut used = 0;
            let remaining = &args[offset..];
            while i < fmt.len() {
                if fmt[i] != b'%' {
                    let n = fmt[i..]
                        .iter()
                        .position(|&b| b == b'%')
                        .unwrap_or(fmt.len() - i);
                    if decode_escapes(&fmt[i..i + n], out, EscapeMode::PrintfFormat) {
                        return Ok(status);
                    }
                    i += n;
                    continue;
                }
                i += 1;
                if fmt.get(i) == Some(&b'%') {
                    out.push(b'%');
                    i += 1;
                    continue;
                }
                let position = format_position(fmt, &mut i, remaining.len())?;
                let mut flags = vec![];
                while fmt.get(i).is_some_and(|b| b"-+0 #'".contains(b)) {
                    flags.push(fmt[i]);
                    i += 1;
                }
                let mut size = |i: &mut usize| -> Result<i64> {
                    if fmt.get(*i) == Some(&b'*') {
                        *i += 1;
                        let field = format_position(fmt, i, remaining.len())?.unwrap_or(next);
                        next = field + 1;
                        used = used.max(field + 1);
                        let value = remaining.get(field).map_or(&[][..], Vec::as_slice);
                        return self
                            .math(&String::from_utf8_lossy(value))
                            .map(|v| v.integer());
                    }
                    let start = *i;
                    while fmt.get(*i).is_some_and(u8::is_ascii_digit) {
                        *i += 1;
                    }
                    Ok(std::str::from_utf8(&fmt[start..*i])
                        .unwrap()
                        .parse()
                        .unwrap_or(0))
                };
                let width = size(&mut i)?;
                let precision = if fmt.get(i) == Some(&b'.') {
                    i += 1;
                    usize::try_from(size(&mut i)?).ok()
                } else {
                    None
                };
                if width.unsigned_abs() > 1_000_000 || precision.is_some_and(|p| p > 1_000_000) {
                    return Err(Fault::error("format width or precision too large"));
                }
                let spec = *fmt.get(i).filter(|&&c| c != 0).ok_or_else(|| Fault {
                    builtin: Some("printf"),
                    ..Fault::error("%: invalid directive")
                })?;
                i += 1;
                let field = position.unwrap_or_else(|| {
                    next += 1;
                    next - 1
                });
                used = used.max(field + 1);
                let arg = remaining.get(field).map_or(&[][..], Vec::as_slice);
                let mut stop = false;
                let mut text = match spec {
                    b's' => arg.to_vec(),
                    b'q' if field < remaining.len() => expansion::quote_bytes(arg),
                    b'q' => Vec::new(),
                    b'b' => {
                        let mut out = vec![];
                        stop = decode_escapes(arg, &mut out, EscapeMode::PercentB);
                        out
                    }
                    b'c' => vec![arg.first().copied().unwrap_or(0)],
                    b'n' => {
                        self.assign(
                            &String::from_utf8_lossy(arg),
                            Data::Scalar((out.len() - begin).to_string().into_bytes()),
                            false,
                            fds,
                        )?;
                        continue;
                    }
                    b'd' | b'i' | b'u' | b'o' | b'X' | b'x' | b'f' | b'F' | b'e' | b'E' | b'g'
                    | b'G' => {
                        let n = if arg.first().is_some_and(|&b| matches!(b, b'\'' | b'"')) {
                            crate::arithmetic::Number::Int(i64::from(*arg.get(1).unwrap_or(&0)))
                        } else if matches!(spec, b'f' | b'F' | b'e' | b'E' | b'g' | b'G')
                            && let Ok(constant) =
                                String::from_utf8_lossy(arg).trim_start().parse::<f64>()
                        {
                            crate::arithmetic::Number::Float(constant)
                        } else {
                            self.math(&String::from_utf8_lossy(arg))
                                .unwrap_or_else(|e| {
                                    status = self.report_at(e, fds, self.line);
                                    crate::arithmetic::Number::Int(0)
                                })
                        };
                        let d = n.integer();
                        let f = n.float();
                        let p = precision.unwrap_or(6);
                        let mut s = match spec {
                            b'd' | b'i' => d.to_string(),
                            b'u' => (d as u64).to_string(),
                            b'o' => format!("{d:o}"),
                            b'x' => format!("{d:x}"),
                            b'X' => format!("{d:X}"),
                            _ if !f.is_finite() => {
                                if spec.is_ascii_uppercase() {
                                    f.to_string().to_ascii_uppercase()
                                } else {
                                    f.to_string().to_ascii_lowercase()
                                }
                            }
                            b'g' | b'G' => general_float(f, p, flags.contains(&b'#'), spec == b'G'),
                            b'f' | b'F' => format!("{f:.p$}"),
                            _ => {
                                let s = format!("{f:.p$e}");
                                if let Some((m, e)) = s.split_once('e') {
                                    format!(
                                        "{m}{}{:+03}",
                                        spec as char,
                                        e.parse::<i32>().unwrap_or(0)
                                    )
                                } else {
                                    s
                                }
                            }
                        };
                        if let Some(p) = precision
                            && b"diuoxX".contains(&spec)
                        {
                            let prefix = usize::from(s.starts_with('-'));
                            let digits = s.len() - prefix;
                            if p == 0 && d == 0 {
                                s.clear();
                            } else {
                                s.insert_str(prefix, &"0".repeat(p.saturating_sub(digits)));
                            }
                        }
                        if flags.contains(&b'#') && d != 0 {
                            match spec {
                                b'x' => s.insert_str(0, "0x"),
                                b'X' => s.insert_str(0, "0X"),
                                b'o' => s.insert(0, '0'),
                                _ => {}
                            }
                        }
                        if !s.starts_with('-') && b"difFeEgG".contains(&spec) {
                            if flags.contains(&b'+') {
                                s.insert(0, '+');
                            } else if flags.contains(&b' ') {
                                s.insert(0, ' ');
                            }
                        }
                        s.into_bytes()
                    }
                    _ => {
                        return Err(Fault {
                            builtin: Some("printf"),
                            ..Fault::error(format!("%{}: invalid directive", spec as char))
                        });
                    }
                };
                let mut length = text.len();
                if spec == b'q' {
                    text.truncate(precision.unwrap_or(usize::MAX));
                    length = text.len();
                } else if matches!(spec, b's' | b'b') {
                    let limit = precision.unwrap_or(usize::MAX);
                    if self.options.contains_id(opt!("multibyte"))
                        && (width != 0 || precision.is_some())
                    {
                        let units = text.utf8_chunks().flat_map(|chunk| {
                            chunk
                                .valid()
                                .chars()
                                .map(char::len_utf8)
                                .chain(std::iter::repeat_n(1, chunk.invalid().len()))
                        });
                        let (chars, bytes) = units
                            .take(limit)
                            .fold((0, 0), |(n, bytes), size| (n + 1, bytes + size));
                        text.truncate(bytes);
                        length = chars;
                    } else {
                        text.truncate(limit);
                        length = text.len();
                    }
                }
                let padding = (width.unsigned_abs() as usize).saturating_sub(length);
                if width < 0 || flags.contains(&b'-') {
                    text.resize(text.len() + padding, b' ');
                } else if precision.is_none()
                    && flags.contains(&b'0')
                    && b"diuoxXfFeEgG".contains(&spec)
                {
                    let sign = usize::from(matches!(text.first(), Some(b'-' | b'+' | b' ')));
                    let radix = usize::from(
                        flags.contains(&b'#')
                            && matches!(spec, b'x' | b'X')
                            && text[sign..].starts_with(b"0")
                            && matches!(text.get(sign + 1), Some(b'x' | b'X')),
                    );
                    let at = sign + 2 * radix;
                    text.splice(at..at, std::iter::repeat_n(b'0', padding));
                } else {
                    out.extend(std::iter::repeat_n(b' ', padding));
                }
                out.extend(text);
                if stop {
                    return Ok(status);
                }
            }
            if once || used == 0 || used >= remaining.len() {
                break;
            }
            // Array destinations get one element per pass only when the format repeats.
            if let Some(fields) = &mut fields {
                fields.push(std::mem::take(out));
            }
            offset += used;
        }
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    fn check(script: &str, expected: &str) {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at(script, dir.path());
        assert_eq!((status.last, out.as_str(), err.as_str()), (0, expected, ""));
    }

    #[test]
    fn columns_fit_wide_and_combining_names_at_the_screen_boundary() {
        check(
            "COLUMNS=6; print -c é 界 e\u{301} x
             COLUMNS=7; print -c é 界 e\u{301} x; print -ac é 界 e\u{301} x
             COLUMNS=1; print -aC 2 界 long é x",
            "é\n界\ne\u{301}\nx\né   e\u{301}\n界  x\né   界\ne\u{301}   x\n界  long\né   x\n",
        );
    }

    #[test]
    fn column_sort_folds_multibyte_names_before_filling_rows() {
        check("unsetopt multibyte; print -ioC1 éa Éb", "Éb\néa\n");
        check(
            "COLUMNS=7; print -ioc Éb éd éa Éc; print -iaOC2 Éb éd éa Éc",
            "éa  Éc\nÉb  éd\néd  Éc\nÉb  éa\n",
        );
    }

    #[test]
    fn printf_reuses_escapes_quotes_and_dynamic_width_in_groups() {
        check(
            r#"printf '<%b|%q|%*d>' '\0101' 'a b' 4 12 'x\t' '' -3 7 end"#,
            "<A|a\\ b|  12><x\t|''|7  ><end||0>",
        );
    }

    #[test]
    fn columns_ignore_color_sequences_and_controls() {
        check(
            r#"print -v rows -aC2 x y '\x9b31mz\x9b0m' w; printf '%.4s' "$rows""#,
            "x  y",
        );
        check(
            r#"print -C2 '\e[31m界\e[0m' 'a\t' x y
               COLUMNS=7; print -ac '\e[32m界\e[0m' x y"#,
            "\x1b[31m界\x1b[0m  x\na\t   y\n\x1b[32m界\x1b[0m  x\ny   \n",
        );
    }

    #[test]
    fn printf_reuses_character_fields_and_quoted_byte_fields() {
        check(
            r#"printf '%b|' '\E' '\C-x' '\0101' '\101'"#,
            r"\E|\C-x|A|\101|",
        );
        check(
            r#"printf '\q<%*.*b:%5q>' 3 1 '\u754cx' 'é x' -4 3 '\z!' '' 2 2 'é\c' ignored"#,
            "\\q<  界:é\\ x>\\q<\\z! :   ''>\\q< é",
        );
    }

    #[test]
    fn columns_use_terminal_and_display_widths() {
        check(
            "COLUMNS=7; print -c a bb c 界 e; print -ac a bb c 界 e; COLUMNS=1; print -c a bb",
            "a   界\nbb  e\nc\na   bb\nc   界\ne   \na\nbb\n",
        );
    }

    #[test]
    fn fixed_columns_preserve_row_endings_and_respect_byte_mode() {
        check(
            r#"unsetopt multibyte
               print -v result -C2 界 x long last
               printf '<%s>' "$result""#,
            "<界  long\nx    last\n>",
        );
    }

    #[test]
    fn order_decoded_arguments_before_column_layout() {
        check(
            r#"print -ioC2 '\x7a' B a c; print -iaOC2 '\x7a' B a c; print -o '\x7a' a B"#,
            "a  c\nB  z\nz  c\nB  a\nB a z\n",
        );
    }

    #[test]
    fn formatted_print_overrides_columns_and_raw_limits_reuse() {
        check(
            r#"print -cC2 -f '<%2$b:%1$q>' 'a b' '\101' '' '\0123'
               print -rf '[%s]' first second"#,
            "<\\101:a\\ b><S:''>[first]",
        );
    }

    #[test]
    fn printf_requires_a_format_after_the_option_terminator() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at("eval 'printf --'", dir.path());
        assert_eq!(status.last, 1);
        assert!(out.is_empty());
        assert_eq!(err, "(eval):printf:1: not enough arguments\n");
    }

    #[test]
    fn quote_precision_and_missing_argument_on_reuse() {
        check(r#"printf '<%.4q:%q>' 'a bcd' '' last"#, "<a\\ b:''><last:>");
    }

    #[test]
    fn array_capture_splits_at_positional_format_reuse() {
        check(
            r#"typeset -a fields
               print -v fields -f '%2$b=%1$q' 'a b' '\0101' x '\0102'
               print -rl -- "${fields[@]}""#,
            "A=a\\ b\nB=x\n",
        );
    }
}
