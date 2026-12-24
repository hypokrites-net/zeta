// Styles and option descriptions follow Src/Modules/zutil.c.
// Copyright (c) 1999 Sven Wischnowsky. See THIRD-PARTY-NOTICES.md.
use super::*;
mod format;
mod regex;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Style {
    context: String,
    name: String,
    weight: (usize, usize),
    values: Vec<Vec<u8>>,
    eval: bool,
}

/// The styles for a shell in another process, in their order.
pub(super) fn encode_styles(styles: &[Style]) -> io::Result<Vec<u8>> {
    let mut out = vec![];
    for style in styles {
        let (parts, exact) = style.weight;
        for number in [parts, exact, usize::from(style.eval), style.values.len()] {
            let number = u32::try_from(number).map_err(io::Error::other)?;
            out.extend(number.to_le_bytes());
        }
        let texts = [style.context.as_bytes(), style.name.as_bytes()];
        for text in texts
            .into_iter()
            .chain(style.values.iter().map(Vec::as_slice))
        {
            jobs::write_field(&mut out, text)?;
        }
    }
    Ok(out)
}

pub(super) fn decode_styles(mut input: &[u8]) -> io::Result<Vec<Style>> {
    let mut styles = vec![];
    while !input.is_empty() {
        let mut number = || jobs::read_number(&mut input).map(|n| n as usize);
        let weight = (number()?, number()?);
        let (eval, count) = (number()? != 0, number()?);
        let mut text = || {
            let text = jobs::read_field(&mut input)?.to_vec();
            String::from_utf8(text).map_err(io::Error::other)
        };
        let (context, name) = (text()?, text()?);
        let mut values = vec![];
        for _ in 0..count {
            values.push(jobs::read_field(&mut input)?.to_vec());
        }
        styles.push(Style {
            context,
            name,
            weight,
            values,
            eval,
        });
    }
    Ok(styles)
}

fn quote(s: &str) -> String {
    if s.bytes().any(|b| b.is_ascii_control()) {
        return String::from_utf8_lossy(&expansion::dollar_quote(s.as_bytes(), true)).into_owned();
    }
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || "_-/:.+,@!%".contains(c))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
fn text(v: &[u8]) -> Result<&str> {
    std::str::from_utf8(v).map_err(|_| Fault::error("invalid UTF-8 name"))
}

fn spec_error(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("zparseopts"),
        ..Fault::error(message.into())
    }
}

struct OptionSpec<'a> {
    name: String,
    suffix: &'a str,
    dest: Option<&'a str>,
    mapping: Option<&'a str>,
}

impl<'a> OptionSpec<'a> {
    fn parse(raw: &'a str, targets: &ZparseTargets<'a>) -> Result<Self> {
        let mut name = String::new();
        let mut chars = raw.char_indices();
        let mut rest = "";
        while let Some((i, ch)) = chars.next() {
            if !name.is_empty() && matches!(ch, '+' | ':' | '=') {
                rest = &raw[i..];
                break;
            }
            name.push(if ch == '\\' {
                chars.next().map_or(ch, |(_, escaped)| escaped)
            } else {
                ch
            });
        }
        let (suffix, explicit) = rest
            .split_once('=')
            .map_or((rest, None), |(s, p)| (s, Some(p)));
        // Also accept the trailing '+' spelling used by GNU-style callers.
        let form = suffix
            .strip_prefix('+')
            .or_else(|| {
                suffix
                    .strip_suffix('+')
                    .filter(|_| targets.flags.contains('G'))
            })
            .unwrap_or(suffix);
        if name.is_empty() || !matches!(form, "" | ":" | ":-" | "::" | "::-") {
            return Err(spec_error(format!("invalid option description: {raw}")));
        }
        let dest = explicit.or(targets.array);
        if dest.is_none() && targets.assoc.is_none() {
            return Err(spec_error(format!("no default array defined: {raw}")));
        }
        Ok(Self {
            name,
            suffix,
            dest,
            mapping: explicit.filter(|_| targets.flags.contains('M')),
        })
    }

    fn takes_arg(&self) -> bool {
        self.suffix.contains(':')
    }

    fn matches(&self, body: &[u8], gnu: bool) -> bool {
        body.strip_prefix(self.name.as_bytes()).is_some_and(|tail| {
            tail.is_empty()
                || self.takes_arg() && (!gnu || self.name.len() == 1 || tail.starts_with(b"="))
        })
    }
}

struct ZparseTargets<'a> {
    array: Option<&'a str>,
    assoc: Option<&'a str>,
    source: Option<&'a str>,
    flags: &'a str,
    prog: &'a str,
}

impl Shell<'_> {
    pub(super) fn style_values(
        &mut self,
        ctx: &str,
        name: &str,
        fds: &Descriptors,
    ) -> Result<Option<Vec<Vec<u8>>>> {
        let mut found = None;
        for s in self.styles.iter() {
            if s.name == name
                && self
                    .compile_pattern(s.context.as_bytes())?
                    .matches(ctx.as_bytes())
            {
                found = Some(s.clone());
                break;
            }
        }

        let Some(s) = found else {
            return Ok(None);
        };
        if !s.eval {
            return Ok(Some(s.values));
        }
        // An evaluated style consumes reply. No assignment means no match,
        // while an explicitly empty array is a defined, valueless style.
        self.variables.remove("reply");
        self.environment.remove("reply");
        let result = self.evaluate(&s.values.join(&b' '), "(zstyle)", fds);
        let reply = self.get("reply").map(Data::fields);
        self.variables.remove("reply");
        self.environment.remove("reply");
        result?;
        Ok(reply)
    }
    pub(super) fn zstyle(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let (mode, args) = match args.split_first() {
            Some((m, tail)) if m.starts_with(b"-") => (text(m)?, tail),
            _ => ("", args),
        };
        if !matches!(
            mode,
            "" | "-" | "--" | "-e" | "-L" | "-d" | "-s" | "-b" | "-a" | "-t" | "-T" | "-m" | "-g"
        ) {
            let what = if mode.chars().count() > 2 {
                "argument"
            } else {
                "option"
            };
            return Err(Fault {
                builtin: Some("zstyle"),
                ..Fault::error(format!("invalid {what}: {mode}"))
            });
        }
        if mode == "-d" {
            self.styles.retain(|s| {
                args.first().is_some_and(|a| a != s.context.as_bytes())
                    || args.len() > 1 && !args[1..].iter().any(|a| a == s.name.as_bytes())
            });
            return Ok(0);
        }
        let argument_error = |msg| Fault {
            builtin: Some("zstyle"),
            ..Fault::error(msg)
        };
        if (mode == "-L" && args.len() > 2) || (mode == "-g" && args.len() > 3) {
            return Err(argument_error("too many arguments"));
        }
        if mode == "-g" {
            let Some((p, filter)) = args.split_first() else {
                return Err(argument_error("not enough arguments"));
            };
            let mut values = vec![];
            let mut seen = HashSet::new();
            let mut missing = filter.len() == 2;
            for s in self.styles.iter() {
                match filter {
                    [] if seen.insert(&s.context) => values.push(s.context.as_bytes().to_vec()),
                    [ctx] if ctx == s.context.as_bytes() => values.push(s.name.as_bytes().to_vec()),
                    [ctx, n] if ctx == s.context.as_bytes() && n == s.name.as_bytes() => {
                        missing = false;
                        values.clone_from(&s.values);
                        break;
                    }
                    _ => {}
                }
            }
            self.assign(text(p)?, Data::Array(values), false, fds)?;
            return Ok(i32::from(missing));
        }
        if mode == "-L" || args.is_empty() && mode.is_empty() {
            let Ok(filter) = args
                .first()
                .map(|pat| self.compile_pattern(pat))
                .transpose()
            else {
                return Ok(1);
            };
            let mut missing = args.len() == 2;
            let mut previous = "";
            let mut out = platform::file(fds, 1)?;
            for s in self.styles.iter() {
                if args.get(1).is_some_and(|n| n != s.name.as_bytes()) {
                    continue;
                }
                missing = false;
                if filter
                    .as_ref()
                    .is_some_and(|pat| !pat.matches(s.context.as_bytes()))
                {
                    continue;
                }
                if mode == "-L" {
                    write!(
                        out,
                        "zstyle {}{} {}",
                        if s.eval { "-e " } else { "" },
                        quote(&s.context),
                        quote(&s.name)
                    )?;
                } else {
                    if s.name != previous {
                        writeln!(out, "{}", s.name)?;
                        previous = &s.name;
                    }
                    write!(
                        out,
                        "{}{}",
                        if s.eval { "(eval)  " } else { "        " },
                        s.context
                    )?;
                }
                for v in &s.values {
                    write!(out, " {}", quote(&String::from_utf8_lossy(v)))?;
                }
                writeln!(out)?;
            }
            return Ok(i32::from(missing));
        }
        let [ctx, name, values @ ..] = args else {
            return Err(argument_error("not enough arguments"));
        };
        let ctx = text(ctx)?;
        let name = text(name)?;
        if matches!(mode, "" | "-" | "-e" | "--") {
            self.compile_pattern(ctx.as_bytes()).map_err(|_| Fault {
                builtin: Some("zstyle"),
                ..Fault::error(format!("invalid pattern: {ctx}"))
            })?;
            let weight = (
                ctx.split(':').count(),
                ctx.split(':')
                    .map(|part| {
                        if part == "*" {
                            0
                        } else if part.contains(['*', '?', '[', '(', '|', '<']) {
                            1
                        } else {
                            2
                        }
                    })
                    .sum(),
            );
            let style = Style {
                context: ctx.into(),
                name: name.into(),
                weight,
                eval: mode == "-e",
                values: values.to_vec(),
            };
            if let Some(s) = self
                .styles
                .iter_mut()
                .find(|s| s.name == name && s.context == ctx)
            {
                *s = style;
            } else {
                self.styles.push(style);
            }
            self.styles
                .sort_by(|a, b| a.name.cmp(&b.name).then(b.weight.cmp(&a.weight)));
            return Ok(0);
        }
        let (min, max) = match mode {
            "-a" | "-b" | "-m" => (1, 1),
            "-s" => (1, 2),
            _ => (0, usize::MAX),
        };
        if values.len() < min {
            return Err(argument_error("not enough arguments"));
        }
        if values.len() > max {
            return Err(argument_error("too many arguments"));
        }
        let found = self.style_values(ctx, name, fds)?;
        let exists = found.is_some();
        let val = found.unwrap_or_default();
        let truth = matches!(
            val.first().map(Vec::as_slice),
            Some(b"yes" | b"true" | b"on" | b"1")
        );
        let matches = if values.is_empty() {
            truth
        } else {
            values.iter().any(|v| val.contains(v))
        };
        match mode {
            "-T" if val.is_empty() => Ok(0),
            "-t" if !exists => Ok(2),
            "-t" | "-T" => Ok(i32::from(!matches)),
            "-m" if values.len() == 1 => {
                let Ok(pat) = self.compile_pattern(&values[0]) else {
                    return Ok(1);
                };
                Ok(i32::from(!val.iter().any(|v| pat.matches(v))))
            }
            "-b" | "-s" | "-a" if !values.is_empty() => {
                let boolean = val.len() == 1 && truth;
                let success = match mode {
                    "-b" => boolean,
                    "-s" => !val.is_empty(),
                    _ => exists,
                };
                let data = match mode {
                    "-b" => Data::Scalar(if boolean {
                        b"yes".to_vec()
                    } else {
                        b"no".to_vec()
                    }),
                    "-a" => Data::Array(val),
                    _ => Data::Scalar(val.join(values.get(1).map_or(&b" "[..], Vec::as_slice))),
                };
                self.assign(text(&values[0])?, data, false, fds)?;
                Ok(i32::from(!success))
            }
            _ => Err(Fault {
                builtin: Some("zstyle"),
                ..Fault::error("not enough arguments")
            }),
        }
    }

    pub(super) fn zparseopts(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut array = None;
        let mut assoc = None;
        let mut source = None;
        let mut prog = None;
        let mut flags = String::new();
        while let Some((a, tail)) = args.split_first() {
            if !a.starts_with(b"-") {
                break;
            }
            args = tail;
            if matches!(a.as_slice(), b"-" | b"--") {
                break;
            }
            let mut opts = text(&a[1..])?.chars();
            while let Some(opt) = opts.next() {
                match opt {
                    'A' | 'a' | 'v' | 'n' => {
                        let p = if opts.as_str().is_empty() {
                            let (p, rest) = args
                                .split_first()
                                .ok_or_else(|| spec_error(format!("argument expected: -{opt}")))?;
                            args = rest;
                            text(p)?
                        } else {
                            opts.as_str()
                        };
                        if p.is_empty() {
                            let kind = if opt == 'n' { "program" } else { "array" };
                            return Err(spec_error(format!("missing {kind} name for -{opt}")));
                        }
                        match opt {
                            'A' => assoc = Some(p),
                            'a' => array = Some(p),
                            'n' => prog = Some(p),
                            _ => source = Some(p),
                        }
                        break;
                    }
                    'D' | 'E' | 'F' | 'G' | 'K' | 'M' => flags.push(opt),
                    _ => return Err(spec_error(format!("bad option: -{opt}"))),
                }
            }
        }
        let prog = prog.unwrap_or(self.name);
        self.parse_option_specs(
            args.iter().map(Vec::as_slice),
            ZparseTargets {
                array,
                assoc,
                source,
                flags: &flags,
                prog,
            },
            fds,
        )
    }

    fn named_option_error(&self, fds: &Descriptors, prog: &str, message: &str) -> Result<i32> {
        writeln!(platform::file(fds, 2)?, "{prog}: {}", nice_text(message))?;
        Ok(1)
    }

    fn parse_option_specs<'v>(
        &mut self,
        specs: impl Iterator<Item = &'v [u8]>,
        targets: ZparseTargets<'_>,
        fds: &Descriptors,
    ) -> Result<i32> {
        let ZparseTargets {
            array,
            assoc,
            source,
            flags,
            prog,
        } = targets;
        let mut table = BTreeMap::new();
        let mut listed: Vec<OptionSpec> = Vec::new();
        let mut arrays = BTreeMap::new();
        if let Some(p) = array {
            arrays.insert(p, vec![]);
        }
        let mut specs = specs.peekable();
        if specs.peek().is_none() {
            return Err(spec_error("missing option descriptions"));
        }
        while let Some(bytes) = specs.next() {
            let raw = text(bytes)?;
            if listed.is_empty() && specs.peek().is_none() && matches!(raw, "" | "-") {
                break;
            }
            let spec = OptionSpec::parse(raw, &targets)?;
            let id = listed.len();
            if table.insert(spec.name.clone(), id).is_some() {
                return Err(spec_error(format!(
                    "option defined more than once: {}",
                    spec.name
                )));
            }
            listed.push(spec);
            // Only the newly added edge can close a cycle. A self-map names an array.
            let mut at = id;
            while let Some(&next) = listed[at].mapping.and_then(|p| table.get(p)) {
                if next == at {
                    break;
                }
                if next == id {
                    return Err(spec_error(format!("cyclic option mapping: {raw}")));
                }
                at = next;
            }
        }
        let destinations: Vec<_> = (0..listed.len())
            .map(|mut at| {
                while let Some(&next) = listed[at].mapping.and_then(|p| table.get(p)) {
                    if next == at {
                        break;
                    }
                    at = next;
                }
                if let Some(p) = listed[at].dest {
                    arrays.insert(p, vec![]);
                }
                at
            })
            .collect();
        let argv = if let Some(p) = source {
            match self.get(p) {
                Some(Data::Array(v)) => Arc::new(v),
                _ => return Err(spec_error(format!("no such array: {p}"))),
            }
        } else {
            self.positional.clone()
        };
        let mut kept = vec![];
        let mut parsed = vec![];
        let mut slots = vec![None; listed.len()];
        let gnu = flags.contains('G');
        let mut i = 0;
        while i < argv.len() {
            let start = i;
            // Only option names need decoding. Operands and inline arguments
            // can contain arbitrary bytes, just like separate arguments.
            let word = argv[i].as_slice();
            i += 1;
            // A lone "-" is an operand under -G and a terminator otherwise.
            if !word.starts_with(b"-") || (gnu && word == b"-") {
                kept.push(argv[start].clone());
                if !flags.contains('E') {
                    kept.extend_from_slice(&argv[i..]);
                    break;
                }
                continue;
            }
            if word == b"--" || word == b"-" {
                if flags.contains('E') {
                    kept.push(argv[start].clone());
                }
                kept.extend_from_slice(&argv[i..]);
                break;
            }
            let body = &word[1..];
            // Try the entire word in reverse declaration order before splitting
            // a short-option cluster. Only the first match can be a long name.
            let mut whole = listed.iter().rposition(|spec| spec.matches(body, gnu));
            let mut rest = body;
            while !rest.is_empty() {
                let head = &rest[..1];
                let Some(id) = whole
                    .take()
                    .or_else(|| table.get(std::str::from_utf8(head).ok()?).copied())
                else {
                    if flags.contains('F') {
                        let bad = if rest == body && head == b"-" {
                            body
                        } else {
                            head
                        };
                        return self.named_option_error(
                            fds,
                            prog,
                            &format!("bad option: -{}", String::from_utf8_lossy(bad)),
                        );
                    }
                    kept.push(argv[start].clone());
                    if !flags.contains('E') {
                        kept.extend_from_slice(&argv[i..]);
                        i = argv.len();
                    }
                    break;
                };
                let spec = &listed[id];
                rest = &rest[spec.name.len()..];
                let optional = spec.suffix.contains("::");
                let value = if !spec.takes_arg() {
                    None
                } else if !rest.is_empty() {
                    let inline = if gnu && spec.name.len() > 1 {
                        rest.strip_prefix(b"=").unwrap_or(rest)
                    } else {
                        rest
                    };
                    rest = b"";
                    Some(inline)
                } else if optional && (gnu || argv.get(i).is_none_or(|v| v.starts_with(b"-"))) {
                    None
                } else {
                    let Some(next) = argv.get(i) else {
                        return self.named_option_error(
                            fds,
                            prog,
                            &format!("missing argument for option: -{}", spec.name),
                        );
                    };
                    i += 1;
                    Some(next.as_slice())
                };
                // A repeated option replaces its first slot without reordering
                // intervening options. Aliases share the target's slot.
                let target = destinations[id];
                if !listed[target].suffix.contains('+') {
                    if let Some(index) = slots[target] {
                        parsed[index] = (id, target, value);
                        continue;
                    }
                    slots[target] = Some(parsed.len());
                }
                parsed.push((id, target, value));
            }
        }
        let mut map = BTreeMap::<Vec<u8>, Vec<u8>>::new();
        for (id, target, value) in parsed {
            let spec = &listed[target];
            let key = format!("-{}", spec.name).into_bytes();
            if let Some(p) = spec.dest {
                let a = arrays.get_mut(p).unwrap();
                let gnu_long = gnu && spec.name.len() > 1 && spec.takes_arg();
                if (!spec.takes_arg() || spec.suffix.contains('-') || spec.suffix.contains("::"))
                    && (value.is_some() || gnu_long)
                {
                    let mut combined = key.clone();
                    if gnu_long {
                        combined.push(b'=');
                    }
                    combined.extend_from_slice(value.unwrap_or_default());
                    a.push(combined);
                } else {
                    a.push(format!("-{}", listed[id].name).into_bytes());
                    if let Some(v) = value {
                        a.push(v.to_vec());
                    }
                }
            }
            map.entry(key)
                .or_default()
                .extend_from_slice(value.unwrap_or_default());
        }
        for (p, vals) in arrays {
            if !vals.is_empty() || !flags.contains('K') {
                self.assign(p, Data::Array(vals), false, fds)?;
            }
        }
        if let Some(p) = assoc
            && (!flags.contains('K') || !map.is_empty())
        {
            // zsh writes the options from the last one described to the first.
            let mut ordered = params::Association::new_hashed();
            if flags.contains('K')
                && let Some(Data::Association(old)) = self.get(p)
            {
                for (key, value) in Arc::unwrap_or_clone(old).into_ordered() {
                    ordered.insert(key, value);
                }
            }
            for spec in listed.iter().rev() {
                let key = format!("-{}", spec.name).into_bytes();
                if let Some(value) = map.remove(&key) {
                    ordered.insert(key, value);
                }
            }
            self.store_param(
                p,
                Parameter {
                    data: Data::user_association(ordered),
                    ..self.current(p)
                },
                fds,
            )?;
        }
        if flags.contains('D') {
            if let Some(p) = source {
                self.assign(p, Data::Array(kept), false, fds)?;
            } else {
                self.positional = Arc::new(kept);
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;

    #[test]
    fn style_listing_quotes_shell_syntax_and_validates_filters() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"zstyle 'ctx' key 'a+b' 'a,b' 'a@b' 'hey!' 'a%b' 'a=b' 'a#b' "a'b"
               zstyle -L
               zstyle -L 'none' key; print $?
               zstyle -L '['; print $?
               zstyle -L '*' key extra 2>/dev/null; print $?
               zstyle -g out ctx key extra 2>/dev/null; print $?
               zstyle -g 2>/dev/null; print $?
               zstyle -T ctx 2>/dev/null; print $?"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(
            out,
            "zstyle ctx key a+b a,b a@b hey! a%b 'a=b' 'a#b' 'a'\\''b'\n0\n1\n1\n1\n1\n1\n"
        );
    }

    #[test]
    fn style_assignment_status_depends_on_the_requested_type() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"zstyle ctx flag no; zstyle -b ctx flag ans; print $? $ans
               zstyle ctx flag yes no; zstyle -b ctx flag ans; print $? $ans
               zstyle ctx flag; zstyle -s ctx flag ans; print $? / $ans
               zstyle -g out ctx flag; print $? $#out"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out, "1 no\n1 no\n1 /\n0 0\n");
    }

    #[test]
    fn clustered_options_are_single_bytes_but_whole_names_can_be_multibyte() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"set -- -aé -é
               zparseopts -D -E -a a - a é; print -r -- $? $a / $@
               set -- -aé -é
               zparseopts -D -E -F -a a - a é 2>/dev/null; print -r -- $? $a / $@"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out, "0 -a -é / -aé\n1 -a -é / -aé -é\n");
    }

    #[test]
    fn style_listing_matches_patterns_but_get_and_delete_use_literal_contexts() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"zstyle 'foo:*' key fallback
               zstyle 'foo:z' key yes no
               zstyle 'foo:z' next ok
               zstyle -e 'foo:a' key 'reply=(red blue)'
               zstyle -L 'foo:?' key; print L=$?
               zstyle -L 'foo:*' missing; print L=$?
               zstyle -g out; print -r -- $? $out
               zstyle -g out foo:a key; print -r -- $? $#out $out
               zstyle -g out foo:b key; print -r -- $? $#out
               zstyle -d 'foo:*' key
               zstyle -L 'foo:*'
               zstyle -d foo:z key next
               zstyle -g out; print -r -- $? $out
               zstyle -d
               zstyle -g out; print -r -- $? $#out"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(
            out,
            "zstyle foo:z key yes no\nzstyle -e foo:a key 'reply=(red blue)'\n\
            zstyle 'foo:*' key fallback\nL=0\nL=1\n0 foo:z foo:a foo:*\n\
            0 1 reply=(red blue)\n1 0\nzstyle foo:z key yes no\n\
            zstyle -e foo:a key 'reply=(red blue)'\nzstyle foo:z next ok\n0 foo:a\n0 0\n"
        );
    }

    #[test]
    fn style_tests_distinguish_first_value_empty_list_and_missing_reply() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"zstyle x flag yes no; zstyle -T x flag; print $?
               zstyle x flag no yes; zstyle -T x flag; print $?
               zstyle -T x flag yes; print $?
               zstyle x flag; zstyle -T x flag; print $?
               zstyle -T x flag yes; print $?
               zstyle -t x flag; print $?
               zstyle -e x flag 'true'
               reply=(stale); zstyle -t x flag; print -r -- $? / $reply
               zstyle -T x flag; print $?
               zstyle -e x flag 'reply=(yes no); false'
               reply=(stale); zstyle -a x flag out; print -r -- $? $out / $reply
               zstyle -T x flag; print $?"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out, "0\n1\n0\n0\n0\n1\n2 /\n0\n0 yes no /\n0\n");
    }

    #[test]
    fn option_parsing_preserves_non_utf8_operands_and_attached_values() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"set -- -a $'\xff' -b$'\xfe' -c -x -- -a
               local -A opts=( -c old -z kept )
               zparseopts -D -E -K -a out -A opts - a b: c
               print -r -- $? ${(V)out} / ${(V)argv} / ${(V)opts[-b]} $opts[-z]
               set -- -a -b$'\xff' -x
               out=(old)
               zparseopts -D -E -F -K -a out -A opts - a b: c 2>/dev/null
               print -r -- $? $out / ${(V)argv} / ${(V)opts[-b]} $opts[-z]"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(
            out,
            "0 -a -b \\M-~ -c / \\M-^? -x -- -a / \\M-~ kept\n\
                         1 old / -a -b\\M-^? -x / \\M-~ kept\n"
        );
    }

    #[test]
    fn association_keeps_raw_arguments_and_stops_at_unknown_option() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"set -- -ab1 -c -d --tag=value -e -z
               local -A opts
               zparseopts -A opts - a b: c:- -tag: z
               print -r -- ${+opts[-a]} "${opts[-a]}" $opts[-b] $opts[-c] $opts[--tag] ${+opts[-z]}
               print -r -- $@"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out, "1  1 -d =value 0\n-ab1 -c -d --tag=value -e -z\n");
    }

    #[test]
    fn escaped_names_and_overlapping_specs_follow_declaration_order() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"set -- -+:= --name=value --foobar
               zparseopts -DFa out - + : = '-name\=:' -foobar -foo:
               print -r -- $? $out"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out, "0 -+ -: -= --name= value --foo bar\n");
    }

    #[test]
    fn repeated_options_keep_first_slot_and_replace_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"local -A opts=( -b old -z kept )
               local -a unused=(default)
               set -- -b1 operand -a -b2 --file=log -c arg -c -d -x -- -a
               zparseopts -DEKa out -A opts - a b: -file: c+:: d:-=other u=unused
               print -r -- $? $out / $other / $unused / $@
               print -r -- ${+opts[-a]} $opts[-b] $opts[--file] $opts[-c] $opts[-d] $opts[-z]"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(
            out,
            "0 -b 2 -a --file =log -carg -c / -d-x / default / operand -- -a\n1 2 =log arg -x kept\n"
        );
    }

    #[test]
    fn forward_mapping_preserves_last_spelling_in_array() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"set -- --all first -v -a last
               zparseopts -M -a out -A opts - a:=-all -all: v
               print -r -- $? $out / $opts[--all] ${+opts[-a]}"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out, "0 -a last -v / last 0\n");
    }

    #[test]
    fn user_errors_leave_all_outputs_untouched() {
        let dir = tempfile::tempdir().unwrap();
        for (args, msg) in [
            ("--wrong", "bad option: --wrong"),
            ("-bx", "bad option: -x"),
            ("-c", "missing argument for option: -c"),
        ] {
            let (_, out, err) = eval_at(
                &format!(
                    "out=(old); local -A opts=( -b saved ); set -- -b operand {args}; zparseopts -DEF -nprog -a out -A opts b c:; print -r -- $? $out $opts[-b] $@"
                ),
                dir.path(),
            );
            assert_eq!(err, format!("prog: {msg}\n"));
            assert_eq!(out, format!("1 old saved -b operand {args}\n"));
        }
    }

    #[test]
    fn invalid_descriptions_are_builtin_errors() {
        let dir = tempfile::tempdir().unwrap();
        for (args, msg) in [
            ("-A", "argument expected: -A"),
            ("-a ''", "missing array name for -a"),
            ("-A opts a a:", "option defined more than once: a"),
            ("-M a=b b=a", "cyclic option mapping: b=a"),
            ("-a out a:bad", "invalid option description: a:bad"),
            ("-a out -v missing a", "no such array: missing"),
        ] {
            let (status, _, err) = eval_at(&format!("() {{ zparseopts {args} }}"), dir.path());
            assert_eq!(status.last, 1);
            assert_eq!(err, format!("(anon):zparseopts: {msg}\n"));
        }
    }

    #[test]
    fn mapped_options_append_to_the_target_association_key() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            r#"set -- -a -bx -c y -cz tail
               zparseopts -DM -A opts a=seen b+: c:=b
               print -r -- $? $seen ${+opts[-a]} $opts[-b] ${+opts[-c]} $@"#,
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out, "0 -a 1 xyz 0 tail\n");
    }

    #[test]
    fn style_listing_quotes_nul_in_every_field() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            r"zstyle $'a\0b' $'c\0d' $'e\0f' tail; zstyle -L",
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "zstyle $'a\\C-@b' $'c\\C-@d' $'e\\C-@f' tail\n");
    }

    #[test]
    fn empty_specs_accept_terminators_and_preserve_bad_options() {
        let dir = tempfile::tempdir().unwrap();
        for spec in ["''", "- ''", "- -"] {
            let call = format!("() {{ zparseopts -DF {spec}; print -r -- $? $@ }}");
            let (status, out, err) = eval_at(&format!("{call} - tail; {call} -x"), dir.path());
            assert_eq!(status.last, 0);
            assert_eq!(out, "0 tail\n1 -x\n");
            assert_eq!(err, "(anon): bad option: -x\n");
        }
    }

    #[test]
    fn missing_specs_and_destinations_are_builtin_errors() {
        let dir = tempfile::tempdir().unwrap();
        let (status, _, err) = eval_at(
            "() { zparseopts -F -- } -x; () { zparseopts -F a } -x",
            dir.path(),
        );
        assert_eq!(status.last, 1);
        assert_eq!(
            err,
            "(anon):zparseopts: missing option descriptions\n(anon):zparseopts: no default array defined: a\n"
        );
    }
}
