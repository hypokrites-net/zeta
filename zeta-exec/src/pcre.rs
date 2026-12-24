// Follows zsh Src/Modules/pcre.c. Clint Adams's notice applies.
// See THIRD-PARTY-NOTICES.md.
//! zsh/pcre builtins and conditional expressions.
use super::*;
use platform::pcre as re;

struct Options<'a> {
    flags: u32,
    scalar: Option<&'a str>,
    named: Option<&'a str>,
    array: &'a str,
    offset: &'a str,
    positions: bool,
    dfa: bool,
    input: &'a [u8],
}

fn parse(mut args: &[Vec<u8>], compile: bool) -> Result<Options<'_>> {
    let mut opts = Options {
        flags: 0,
        scalar: None,
        named: None,
        array: "match",
        offset: "",
        positions: false,
        dfa: false,
        input: &[],
    };
    while let Some((arg, rest)) = args.split_first() {
        if !arg.starts_with(b"-") {
            break;
        }
        args = rest;
        if arg == b"--" || arg == b"-" {
            break;
        }
        for (i, &flag) in arg.iter().enumerate().skip(1) {
            match (compile, flag) {
                (true, b'a') => opts.flags |= re::ANCHORED,
                (true, b'i') => opts.flags |= re::CASELESS,
                (true, b'm') => opts.flags |= re::MULTILINE,
                (true, b's') => opts.flags |= re::DOTALL,
                (true, b'x') => opts.flags |= re::EXTENDED,
                (false, b'b') => opts.positions = true,
                (false, b'd') => opts.dfa = true,
                (false, b'a' | b'A' | b'v' | b'n') => {
                    let value = if i + 1 < arg.len() {
                        &arg[i + 1..]
                    } else {
                        let (v, rest) = args.split_first().ok_or_else(|| {
                            Fault::error(format!("argument expected: -{}", flag as char))
                        })?;
                        args = rest;
                        v
                    };
                    let value = std::str::from_utf8(value)
                        .map_err(|_| Fault::error("bad option argument"))?;
                    match flag {
                        b'n' => opts.offset = value,
                        b'a' => opts.array = value,
                        b'A' => opts.named = Some(value),
                        _ => opts.scalar = Some(value),
                    }
                    break;
                }
                _ => return Err(Fault::error(format!("bad option: -{}", flag as char))),
            }
        }
    }
    let [input] = args else {
        return Err(Fault::error(if args.is_empty() {
            "not enough arguments"
        } else {
            "too many arguments"
        }));
    };
    opts.input = input;
    Ok(opts)
}

impl Shell<'_> {
    fn pcre_encoding(&mut self) -> u32 {
        if self.options.contains("multibyte") && !self.ascii_locale() {
            re::UTF
        } else {
            0
        }
    }

    pub(super) fn pcre_builtin(
        &mut self,
        name: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        self.run_pcre(name, args, fds).map_err(|error| Fault {
            builtin: Some(name),
            ..error
        })
    }

    fn run_pcre(&mut self, name: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        if name == "pcre_study" {
            if !args.is_empty() && !matches!(args, [arg] if arg == b"--") {
                return Err(Fault::error("too many arguments"));
            }
            if self.modules.pcre.is_none() {
                return Err(Fault::error("no pattern has been compiled for study"));
            }
            // PCRE2 performs study automatically during compilation.
            return Ok(0);
        }
        let opts = parse(args, name == "pcre_compile")?;
        if name == "pcre_compile" {
            self.modules.pcre = None;
            let code = re::Code::compile(opts.input, opts.flags | self.pcre_encoding())
                .map_err(|e| Fault::error(format!("error in regex: {e}")))?;
            self.modules.pcre = Some(Arc::new(code));
            return Ok(0);
        }
        let code = self
            .modules
            .pcre
            .clone()
            .ok_or_else(|| Fault::error("no pattern has been compiled"))?;
        if opts.dfa && (opts.scalar.is_some() || opts.named.is_some()) {
            let flag = if opts.scalar.is_some() { 'v' } else { 'A' };
            return Err(Fault::error(format!("-d cannot be combined with -{flag}")));
        }
        let text = opts.input;
        let offset = if opts.offset.is_empty() {
            0
        } else {
            opts.offset
                .parse::<i32>()
                .ok()
                .filter(|&n| n >= 0)
                .ok_or_else(|| Fault::error(format!("integer expected: {}", opts.offset)))?
                as usize
        };
        if offset != 0 && offset >= text.len() {
            return Ok(1);
        }
        let spans = code.captures(text, offset, opts.dfa).map_err(|e| {
            Fault::error(format!(
                "error in pcre matching for {}: {}",
                String::from_utf8_lossy(text),
                re::message(e)
            ))
        })?;
        let Some(&Some((start, end))) = spans.first() else {
            return Ok(1);
        };
        if opts.positions {
            self.assign(
                "ZPCRE_OP",
                Data::Scalar(format!("{start} {end}").into()),
                false,
                fds,
            )?;
        }
        // Builtins publish byte positions only in ZPCRE_OP. DFA reports
        // all alternatives, including the first, in the output array.
        if !opts.dfa {
            self.pcre_assign(
                opts.scalar.unwrap_or("MATCH"),
                Data::Scalar(text[start..end].to_vec()),
                fds,
            )?;
        }
        let hits = spans
            .iter()
            .skip(usize::from(!opts.dfa))
            .map(|span| span.map_or_else(Vec::new, |(a, b)| text[a..b].to_vec()))
            .collect();
        self.pcre_assign(opts.array, Data::Array(hits), fds)?;
        if !opts.dfa {
            self.pcre_names(
                &code,
                text,
                &spans,
                opts.named.unwrap_or(".pcre.match"),
                fds,
            )?;
        }
        Ok(0)
    }

    fn pcre_assign(&mut self, name: &str, value: Data, fds: &Descriptors) -> Result<()> {
        if !params::identifier(name) {
            self.report_at(
                Fault::error(format!("not an identifier: {name}")),
                fds,
                self.line,
            );
            return Ok(());
        }
        self.assign(name, value, false, fds)
    }

    fn pcre_names(
        &mut self,
        code: &re::Code,
        text: &[u8],
        spans: &[re::Span],
        name: &str,
        fds: &Descriptors,
    ) -> Result<()> {
        let names = code.names();
        if !names.is_empty() {
            let map = names
                .into_iter()
                .map(|(key, i)| {
                    (
                        key,
                        spans[i].map_or_else(Vec::new, |(a, b)| text[a..b].to_vec()),
                    )
                })
                .collect();
            self.pcre_assign(name, Data::association(map), fds)?;
        }
        Ok(())
    }

    pub(super) fn pcre_condition(
        &mut self,
        text: &[u8],
        pattern: &[u8],
        fds: &Descriptors,
    ) -> Result<bool> {
        let mut flags = self.pcre_encoding();
        if self.options.contains("rematchpcre") && !self.options.contains("casematch") {
            flags |= re::CASELESS;
        }
        let code = match re::Code::compile(pattern, flags) {
            Ok(code) => code,
            Err(e) => {
                self.report_at(
                    Fault::error(format!(
                        "failed to compile regexp /{}/: {e}",
                        String::from_utf8_lossy(pattern)
                    )),
                    fds,
                    self.line,
                );
                return Ok(false);
            }
        };
        let spans = match code.captures(text, 0, false) {
            Ok(spans) => spans,
            Err(e) => {
                self.report_at(
                    Fault::error(format!("pcre_exec() error [{e}]")),
                    fds,
                    self.line,
                );
                return Ok(false);
            }
        };
        if spans.is_empty() {
            return Ok(false);
        }
        self.publish_captures(text, &spans, true, fds)
            .map_err(Fault::in_capture)?;
        self.pcre_names(&code, text, &spans, ".pcre.match", fds)?;
        Ok(true)
    }
}
