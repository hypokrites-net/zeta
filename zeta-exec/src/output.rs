// Follows zsh Src/builtin.c (bin_print, BIN_ECHO) and Src/utils.c
// (getkeystring). Paul Falstad's zsh notice applies; see THIRD-PARTY-NOTICES.md.
use crate::arithmetic::Number;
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
    Bindkey,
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
    let bindkey = mode == EscapeMode::Bindkey;
    let emacs = flags.map_or(bindkey || mode == EscapeMode::Print, |f| f.contains(&b'e'));
    let mut chars = arg.iter().copied().peekable();
    let (mut control, mut meta) = (false, false);
    while let Some(c) = chars.next() {
        if c == b'^'
            && !control
            && (bindkey || flags.is_some_and(|f| f.contains(&b'c')))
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
                b'c' if flags.is_none() && !bindkey => return true,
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
                    // In %b, the leading zero introduces the numeric escape.
                    let c = if matches!(mode, EscapeMode::PercentB | EscapeMode::Echo)
                        && c == b'0'
                        && chars.next_if_eq(&b'x').is_some()
                    {
                        b'x'
                    } else {
                        c
                    };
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
                    if !emacs || flags.is_some() && c.is_ascii_digit() {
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

fn print_error(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("print"),
        ..Fault::error(message.into())
    }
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
    // A plain unsigned literal can use all 64 bits. Arithmetic literals
    // instead warn and retain the prefix before the accumulator decreases,
    // or drop the last digit if the completed value has its sign bit set.
    fn printf_integer(&mut self, text: &str, unsigned: bool, fds: &Descriptors) -> Option<i64> {
        let negative = text.starts_with('-');
        let value = text.strip_prefix(['+', '-']).unwrap_or(text);
        if !value.as_bytes().first()?.is_ascii_digit() {
            return None;
        }
        let explicit_base = value.split_once('#');
        let (radix, digits) = if let Some((base, digits)) = explicit_base {
            let radix = base.parse::<u32>().ok()?;
            if !(2..=36).contains(&radix) {
                return None;
            }
            (radix, digits)
        } else if let Some(hex) = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
        {
            (16, hex)
        } else if let Some(bin) = value
            .strip_prefix("0b")
            .or_else(|| value.strip_prefix("0B"))
        {
            (2, bin)
        } else if value.starts_with('0') && self.options.contains_id(opt!("octalzeroes")) {
            (8, value)
        } else {
            (10, value)
        };
        if digits.is_empty() {
            return None;
        }
        let mut n = 0u64;
        let mut truncated = None;
        for (index, ch) in digits.char_indices() {
            if ch == '_' {
                continue;
            }
            let digit = u64::from(ch.to_digit(radix)?);
            if truncated.is_some() {
                continue;
            }
            let next = n.wrapping_mul(radix.into()).wrapping_add(digit);
            if next < n {
                truncated = Some(index);
            } else {
                n = next;
            }
        }
        if truncated.is_none()
            && (negative || !unsigned || explicit_base.is_some())
            && n > i64::MAX as u64
        {
            n /= u64::from(radix);
            truncated = Some(digits.len() - 1);
        }
        if let Some(count) = truncated {
            self.report_at(
                Fault::error(format!("number truncated after {count} digits: {digits}")),
                fds,
                self.line,
            );
        }
        Some(if negative {
            (n as i64).wrapping_neg()
        } else {
            n as i64
        })
    }

    fn printf_number(&mut self, spec: u8, arg: &[u8], fds: &Descriptors) -> Result<Number> {
        if let [b'\'' | b'"', rest @ ..] = arg {
            let mut code = i64::from(rest.first().copied().unwrap_or(0));
            if self.options.contains_id(opt!("multibyte"))
                && let Some(c) = rest
                    .utf8_chunks()
                    .next()
                    .and_then(|s| s.valid().chars().next())
            {
                code = i64::from(u32::from(c));
            }
            return Ok(Number::Int(code));
        }
        let text = String::from_utf8_lossy(arg);
        if b"feEgG".contains(&spec) {
            let literal = text.trim_start();
            if let Ok(f) = literal.parse() {
                return Ok(Number::Float(f));
            }
            if let Some(hex) = literal
                .strip_prefix("0x")
                .or_else(|| literal.strip_prefix("0X"))
                && let Ok(n) = u64::from_str_radix(hex, 16)
            {
                return Ok(Number::Float(n as f64));
            }
        } else if let Some(n) = self.printf_integer(&text, b"uoxX".contains(&spec), fds) {
            return Ok(Number::Int(n));
        }
        self.math(&text)
    }

    fn printf_count(&mut self, arg: &[u8], count: usize, fds: &Descriptors) -> Result<()> {
        let name = String::from_utf8_lossy(arg);
        if crate::params::identifier(&name) && self.get(&name).is_none() {
            let mut param = self.current(&name);
            param.number = crate::params::Numeric::Integer(10);
            self.store_param(&name, param, fds)?;
        }
        self.assign(
            &name,
            Data::Scalar(count.to_string().into_bytes()),
            false,
            fds,
        )
    }

    pub fn print_formatted(
        &mut self,
        name: &str,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let mut descriptor = None;
        let mut prompt = false;
        let mut pipe = false;
        let mut echo_options = false;
        let mut echo_escape = false;
        let mut split_history = false;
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
        let mut filter = false;
        let mut destination = None;
        let mut history = false;
        let mut editor_stack = false;
        let mut status = 0;
        if name == "printf" {
            if let [flag] = args
                && flag == b"-v"
            {
                return Err(Fault {
                    builtin: Some("printf"),
                    ..Fault::error("argument expected: -v")
                });
            }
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
                // After -R only echo options are consumed, unless -f is active.
                if echo_options
                    && !arg
                        .strip_prefix(b"-")
                        .is_some_and(|f| f.iter().all(|c| b"ne".contains(c)))
                {
                    break;
                }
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
                // A second dash is skipped, but not what follows -R.
                let flags = flags.strip_prefix(b"-").unwrap_or(flags);
                args = tail;
                let echo_word = echo_options;
                for (i, &flag) in flags.iter().enumerate() {
                    match flag {
                        b'n' | b'l' | b'r' | b'b' => mode.push(flag),
                        b'R' => echo_options = true,
                        b'e' if echo_word => echo_escape = true,
                        b'p' => pipe = true,
                        b'm' => filter = true,
                        b'S' => split_history = true,
                        b'N' => nul = true,
                        b'a' => across = true,
                        b's' => history = true,
                        b'z' => editor_stack = true,
                        b'o' | b'O' => {
                            sort = true;
                            reverse |= flag == b'O';
                        }
                        b'i' => insensitive = true,
                        b'D' => abbreviate = true,
                        b'P' => prompt = true,
                        b'c' => auto_columns = true,
                        b'C' | b'x' | b'X' | b'u' | b'f' | b'v' => {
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
                                b'C' => columns = Some(operand),
                                b'u' => descriptor = Some(operand),
                                b'X' => tab_stops = Some((operand, true)),
                                _ => {
                                    tab_stops.get_or_insert((operand, false));
                                }
                            }
                            break;
                        }
                        _ => {
                            return Err(print_error(format!("bad option: -{}", flag as char)));
                        }
                    }
                }
                if fmt.is_some() {
                    echo_options = false;
                }
            }
        }
        let column_mode = auto_columns || columns.is_some();
        let captures = [history, split_history, editor_stack, destination.is_some()];
        if captures.iter().filter(|&&on| on).count() > 1 {
            return Err(print_error("only one of -s, -S, -v, or -z allowed"));
        }
        if column_mode && (history || split_history || editor_stack) {
            return Err(print_error("-c or -C not allowed with -s, -S, or -z"));
        }
        if (descriptor.is_some() || pipe) && captures.contains(&true) {
            return Err(print_error("-p or -u not allowed with -s, -S, -v, or -z"));
        }
        let columns = columns
            .map(|count| {
                let count = String::from_utf8_lossy(count);
                let n = count
                    .parse::<i32>()
                    .map_err(|_| print_error(format!("number expected after -C: {count}")))?;
                if n <= 0 {
                    return Err(print_error(format!("invalid number of columns: {count}")));
                }
                Ok(n as usize)
            })
            .transpose()?;
        // -m takes the first non-option word, even when more flags follow -m.
        let mut values = if filter {
            let (p, args) = args
                .split_first()
                .ok_or_else(|| print_error("no pattern specified"))?;
            let mut values = args.to_vec();
            let pattern = self.compile_pattern(p).map_err(|e| Fault {
                builtin: Some("print"),
                ..e
            })?;
            values.retain(|s| pattern.matches(s));
            if fmt.is_some() && values.is_empty() {
                return Ok(0);
            }
            values
        } else {
            args.to_vec()
        };
        let coprocess = if pipe || descriptor == Some(b"p") {
            Some(
                self.coprocess_fd(true)
                    .map_err(|_| print_error("-p: no coprocess"))?,
            )
        } else {
            None
        };
        let mut fd = 1;
        if let Some(digits) = descriptor
            && coprocess.is_none()
        {
            let digits = String::from_utf8_lossy(digits);
            fd = digits
                .parse()
                .map_err(|_| print_error(format!("number expected after -u: {digits}")))?;
            if platform::file(fds, fd).is_err() {
                return Err(print_error(format!("bad file number: {fd}")));
            }
        }
        let raw = mode.contains(&b'r');
        if fmt.is_none() && (echo_escape || !(raw || echo_options)) {
            // A native Windows HOME can contain escape introducers such as
            // backslash-U. Protect that prefix before interpreting the rest.
            #[cfg(windows)]
            if abbreviate {
                self.abbreviate_home(&mut values);
            }
            let escape_mode = if mode.contains(&b'b') {
                EscapeMode::Bindkey
            } else if echo_escape {
                EscapeMode::Echo
            } else {
                EscapeMode::Print
            };
            for (i, value) in values.iter_mut().enumerate() {
                let mut decoded = vec![];
                let stop = decode_escapes(value, &mut decoded, escape_mode);
                *value = decoded;
                if stop {
                    values.truncate(i + 1);
                    mode.push(b'n');
                    break;
                }
            }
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
            // Reverse order still preserves input order among equal sort keys.
            if reverse {
                values.reverse();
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
        if (history || split_history) && fmt.is_none() {
            if split_history && values.len() > 1 {
                return Err(print_error("option -S takes a single argument"));
            }
            self.history_settings()?;
            let event = if split_history {
                self.history
                    .inject(values.first().map_or(&[], Vec::as_slice))
            } else {
                self.history.inject_words(&values)
            };
            if event == self.active_event {
                self.active_event = None;
            }
            return Ok(0);
        }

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
            let result = self.printf(fmt, &values, fds, &mut bytes, &mode, fields.as_mut());
            if let Ok(code) = result {
                status = code;
            } else if let Err(mut e) = result {
                if name == "print" && e.builtin == Some("printf") {
                    e.builtin = Some("print");
                }
                // A bad directive discards captured output. On a stream,
                // diagnose the directive before flushing the prefix.
                status = self.report_at(e, fds, self.line);
                if history || editor_stack || destination.is_some() {
                    return Ok(status);
                }
            }
            bytes
        } else if column_mode {
            let multibyte = self.options.contains_id(opt!("multibyte"));
            let widths: Vec<_> = values
                .iter()
                .map(|v| if multibyte { column_width(v) } else { v.len() })
                .collect();
            let (cols, width) = if let Some(cols) = columns {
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
                // Without a terminal COLUMNS is 0, and each word has a line.
                let screen = String::from_utf8_lossy(&self.current("COLUMNS").data.scalar())
                    .parse::<usize>()
                    .unwrap_or(0);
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
        } else if editor_stack {
            values.join(&b' ')
        } else {
            let tabs = tab_stops
                .map(|(width, all)| {
                    let width = String::from_utf8_lossy(width);
                    width
                        .parse::<i32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .map(|n| (n as usize, all))
                        .ok_or_else(|| {
                            print_error(format!("positive integer expected after -x: {width}"))
                        })
                })
                .transpose()?;
            let end = if nul { 0 } else { b'\n' };
            let lines = mode.contains(&b'l');
            let separator = if lines {
                b'\n'
            } else if nul {
                0
            } else {
                b' '
            };
            let mut column = 0;
            let mut out = Vec::new();
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    out.push(separator);
                    if lines {
                        column = 0;
                    } else if !nul {
                        column += 1;
                    }
                }
                if let Some((width, all)) = tabs {
                    expand_tabs(value, width, all, &mut column, &mut out)?;
                } else {
                    out.extend(value);
                }
            }
            if !mode.contains(&b'n') && (destination.is_none() || lines) {
                out.push(end);
            }
            out
        };
        if history {
            self.history_settings()?;
            let event = self.history.inject(&bytes);
            if event == self.active_event {
                self.active_event = None;
            }
        } else if editor_stack {
            let cursor = String::from_utf8_lossy(&bytes).chars().count();
            self.line_stack().push((bytes, cursor));
        } else if let Some(key) = destination {
            let data = if let Some(mut fields) = fields.filter(|f| !f.is_empty()) {
                fields.push(bytes);
                Data::Array(fields)
            } else {
                Data::Scalar(bytes)
            };
            self.assign(&String::from_utf8_lossy(key), data, false, fds)?;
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
        mode: &[u8],
        mut fields: Option<&mut Vec<Vec<u8>>>,
    ) -> Result<i32> {
        let mut status = 0;
        let bindkey = mode.contains(&b'b');
        let mut decoded = Vec::new();
        let fmt = if bindkey {
            decode_escapes(fmt, &mut decoded, EscapeMode::Bindkey);
            decoded.as_slice()
        } else {
            fmt
        };
        let mut offset = 0;
        let mut bad_count_reported = false;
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
                    if bindkey {
                        out.extend_from_slice(&fmt[i..i + n]);
                    } else if decode_escapes(&fmt[i..i + n], out, EscapeMode::PrintfFormat) {
                        return Ok(status);
                    }
                    i += n;
                    continue;
                }
                let start = i;
                i += 1;
                if fmt.get(i) == Some(&b'%') {
                    out.push(b'%');
                    i += 1;
                    continue;
                }
                let position = if fmt.get(i) == Some(&b'0') {
                    None
                } else {
                    format_position(fmt, &mut i, remaining.len())?
                };
                let mut flags = vec![];
                while fmt.get(i).is_some_and(|b| b"-+0 #'".contains(b)) {
                    flags.push(fmt[i]);
                    i += 1;
                }
                let mut size = |i: &mut usize, star_missing: &mut bool| -> Result<i64> {
                    *star_missing = false;
                    if fmt.get(*i) == Some(&b'*') {
                        *i += 1;
                        let field = format_position(fmt, i, remaining.len())?.unwrap_or(next);
                        next = field + 1;
                        used = used.max(field + 1);
                        if field >= remaining.len() {
                            *star_missing = true;
                            return Ok(0);
                        }
                        let value = remaining[field].as_slice();
                        return Ok(self
                            .math(&String::from_utf8_lossy(value))
                            .map(|n| n.integer() as i32 as i64)
                            .unwrap_or_else(|e| {
                                status = self.report_at(e, fds, self.line);
                                0
                            }));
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
                let mut star_missing = false;
                let width = size(&mut i, &mut star_missing)?;
                let precision = if fmt.get(i) == Some(&b'.') {
                    i += 1;
                    let value = size(&mut i, &mut star_missing)?;
                    // A precision * with no argument means no precision.
                    if star_missing {
                        None
                    } else {
                        usize::try_from(value).ok()
                    }
                } else {
                    None
                };
                if width.unsigned_abs() > 1_000_000 || precision.is_some_and(|p| p > 1_000_000) {
                    return Err(Fault::error("format width or precision too large"));
                }
                if matches!(fmt.get(i), Some(b'l' | b'L' | b'h')) {
                    i += 1;
                }
                let spec = fmt.get(i).copied().unwrap_or(0);
                if spec != 0 {
                    i += 1;
                }
                let field = position.unwrap_or_else(|| {
                    next += 1;
                    next - 1
                });
                used = used.max(field + 1);
                let arg = remaining.get(field).map_or(&[][..], Vec::as_slice);
                let mut stop = false;
                let mut text = match spec {
                    b's' => arg.to_vec(),
                    b'q' if field < remaining.len() => expansion::quote_parameter(
                        arg,
                        self.options.contains_id(opt!("extendedglob")),
                        "#^",
                    ),
                    b'q' => Vec::new(),
                    b'b' => {
                        let mut out = vec![];
                        stop = decode_escapes(
                            arg,
                            &mut out,
                            if bindkey {
                                EscapeMode::Bindkey
                            } else {
                                EscapeMode::PercentB
                            },
                        );
                        out
                    }
                    b'c' => vec![arg.first().copied().unwrap_or(0)],
                    b'n' => {
                        if field < remaining.len()
                            && let Err(e) = self.printf_count(arg, out.len() - begin, fds)
                        {
                            // After one bad %n name, further ones are silent.
                            if !bad_count_reported {
                                bad_count_reported = true;
                                // The assignment error stops the enclosing input.
                                // eval returns the error, while a top-level printf
                                // retains the status of its conversions.
                                let code = self.report_at(e, fds, self.line);
                                if self.in_eval {
                                    status = code;
                                }
                                self.abort_expansion();
                            }
                        }
                        continue;
                    }
                    b'd' | b'i' | b'u' | b'o' | b'X' | b'x' | b'f' | b'e' | b'E' | b'g' | b'G' => {
                        let n = self.printf_number(spec, arg, fds).unwrap_or_else(|e| {
                            status = self.report_at(e, fds, self.line);
                            Number::Int(0)
                        });
                        let d = match n {
                            Number::Float(f) if !f.is_finite() || f >= -(i64::MIN as f64) => {
                                i64::MIN
                            }
                            _ => n.integer(),
                        };
                        let f = n.float();
                        let p = precision.unwrap_or(6);
                        let mut s = match spec {
                            b'd' | b'i' => d.to_string(),
                            b'u' => (d as u64).to_string(),
                            b'o' => format!("{d:o}"),
                            b'x' => format!("{d:x}"),
                            b'X' => format!("{d:X}"),
                            _ if !f.is_finite() => {
                                out.extend_from_slice(if f.is_nan() {
                                    b"nan"
                                } else if f.is_sign_negative() {
                                    b"-inf"
                                } else {
                                    b"inf"
                                });
                                continue;
                            }
                            b'g' | b'G' => general_float(f, p, flags.contains(&b'#'), spec == b'G'),
                            b'f' => format!("{f:.p$}"),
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
                        if flags.contains(&b'#') {
                            match spec {
                                b'x' if d != 0 => s.insert_str(0, "0x"),
                                b'X' if d != 0 => s.insert_str(0, "0X"),
                                b'o' if !s.starts_with('0') => s.insert(0, '0'),
                                b'f' | b'e' | b'E' | b'g' | b'G' if !s.contains('.') => {
                                    s.insert(s.find(['e', 'E']).unwrap_or(s.len()), '.');
                                }
                                _ => {}
                            }
                        }
                        if !s.starts_with('-') && b"difeEgG".contains(&spec) {
                            if flags.contains(&b'+') {
                                s.insert(0, '+');
                            } else if flags.contains(&b' ') {
                                s.insert(0, ' ');
                            }
                        }
                        s.into_bytes()
                    }
                    _ => {
                        // An escape in the place of the letter is decoded.
                        let mut shown = fmt[start..i].to_vec();
                        if spec == b'\\' {
                            let mut text = Vec::new();
                            decode_escapes(&fmt[i - 1..], &mut text, EscapeMode::PrintfFormat);
                            let letter = text.utf8_chunks().next().and_then(|chunk| {
                                let first = chunk.valid().chars().next()?;
                                Some(first.len_utf8())
                            });
                            shown.pop();
                            shown.extend(&text[..letter.unwrap_or(text.len().min(1))]);
                        }
                        let shown = super::fc::nice_line(&shown);
                        return Err(Fault {
                            builtin: Some("printf"),
                            ..Fault::error(format!(
                                "{}: invalid directive",
                                String::from_utf8_lossy(&shown)
                            ))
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
                } else if (precision.is_none() || b"feEgG".contains(&spec))
                    && flags.contains(&b'0')
                    && b"diuoxXfeEgG".contains(&spec)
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
            if mode.contains(&b'r') || used == 0 || used >= remaining.len() {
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
    fn printf_star_precision_without_argument_means_no_precision() {
        check(
            r#"printf '%.*d|%5.*X|%#.*g|%.*E|%012.*o|%.*s|%*.*f|'"#,
            "0|    0|0.00000|0.000000E+00|000000000000||0.000000|",
        );
    }

    #[test]
    fn printf_reports_only_the_first_bad_percent_n_name() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at("printf '%n|' -3 'a b'", dir.path());
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "||");
        assert_eq!(err, "zsh:1: not an identifier: -3\n");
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

#[cfg(test)]
#[path = "tests/print_differential.rs"]
mod print_differential;
