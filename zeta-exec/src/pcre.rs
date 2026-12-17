//! zsh/pcre builtins and conditional expressions.
use super::*;
use platform::pcre as re;

struct Options<'a> {
    flags: u32,
    scalar: &'a str,
    array: &'a str,
    offset: usize,
    positions: bool,
    dfa: bool,
    input: &'a [u8],
}

fn parse(mut args: &[Vec<u8>], compile: bool) -> Result<Options<'_>> {
    let mut opts = Options {
        flags: 0,
        scalar: "MATCH",
        array: "match",
        offset: 0,
        positions: false,
        dfa: false,
        input: &[],
    };
    while let Some((arg, rest)) = args.split_first() {
        if !arg.starts_with(b"-") || arg.len() == 1 {
            break;
        }
        args = rest;
        if arg == b"--" {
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
                (false, b'a' | b'v' | b'n') => {
                    let value = if i + 1 < arg.len() {
                        &arg[i + 1..]
                    } else {
                        let (v, rest) = args
                            .split_first()
                            .ok_or_else(|| Fault::error("missing option argument"))?;
                        args = rest;
                        v
                    };
                    let value = std::str::from_utf8(value)
                        .map_err(|_| Fault::error("bad option argument"))?;
                    match flag {
                        b'n' => {
                            opts.offset = value.parse().map_err(|_| Fault::error("bad offset"))?
                        }
                        _ if !params::identifier(value) => {
                            return Err(Fault::error("invalid parameter name"));
                        }
                        b'a' => opts.array = value,
                        _ => opts.scalar = value,
                    }
                    break;
                }
                _ => return Err(Fault::error(format!("bad option: {}", flag as char))),
            }
        }
    }
    let [input] = args else {
        return Err(Fault::error("expected one argument"));
    };
    opts.input = input;
    Ok(opts)
}

impl Shell<'_> {
    fn pcre_encoding(&mut self) -> u32 {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .filter_map(|name| self.get(name).map(Data::scalar))
            .find(|s| !s.is_empty());
        if self.options.contains("multibyte") && !matches!(locale.as_deref(), Some(b"C" | b"POSIX"))
        {
            re::UTF
        } else {
            0
        }
    }

    pub(super) fn pcre_builtin(
        &mut self,
        name: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        if name == "pcre_compile" {
            let opts = parse(args, true)?;
            self.modules.pcre = None;
            let code = re::Code::compile(opts.input, opts.flags | self.pcre_encoding())
                .map_err(Fault::error)?;
            self.modules.pcre = Some(Arc::new(code));
            return Ok(0);
        }
        let code = self
            .modules
            .pcre
            .clone()
            .ok_or_else(|| Fault::error("no pattern compiled"))?;
        if name == "pcre_study" {
            // PCRE2 performs study automatically during compilation.
            if !args.is_empty() {
                return Err(Fault::error("too many arguments"));
            }
            return Ok(0);
        }
        let opts = parse(args, false)?;
        let text = opts.input;
        if opts.offset > text.len() {
            return Err(Fault::error("bad offset"));
        }
        let spans = code
            .captures(text, opts.offset, opts.dfa)
            .map_err(Fault::error)?;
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
        if opts.dfa {
            let hits = spans
                .into_iter()
                .flatten()
                .map(|(a, b)| text[a..b].to_vec())
                .collect();
            self.assign(opts.array, Data::Array(hits), false, fds)?;
        } else {
            self.publish_captures(
                text,
                &spans,
                Some((opts.scalar, opts.array, opts.positions)),
                fds,
            )?;
            self.pcre_names(&code, text, &spans, fds)?;
        }
        Ok(0)
    }

    fn pcre_names(
        &mut self,
        code: &re::Code,
        text: &[u8],
        spans: &[re::Span],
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
            self.assign(".pcre.match", Data::association(map), false, fds)?;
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
        if !self.options.contains("casematch") {
            flags |= re::CASELESS;
        }
        let code = match re::Code::compile(pattern, flags) {
            Ok(code) => code,
            Err(e) => {
                self.report_at(
                    Fault::error(format!("failed to compile PCRE: {e}")),
                    fds,
                    self.line,
                );
                return Ok(false);
            }
        };
        let spans = code.captures(text, 0, false).map_err(Fault::error)?;
        if spans.is_empty() {
            return Ok(false);
        }
        self.publish_captures(text, &spans, None, fds)?;
        self.pcre_names(&code, text, &spans, fds)?;
        Ok(true)
    }
}
