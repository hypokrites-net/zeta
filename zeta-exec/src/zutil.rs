// Styles and option descriptions follow Src/Modules/zutil.c.
// Copyright (c) 1999 Sven Wischnowsky. See LICENSE.md.
use super::*;
mod format;
mod regex;

#[derive(Clone)]
pub(super) struct Style {
    context: String,
    name: String,
    weight: (usize, usize),
    values: Vec<Vec<u8>>,
    eval: bool,
}

fn quote(s: &str) -> String {
    if s.bytes().any(|b| b.is_ascii_control()) {
        return String::from_utf8_lossy(&expansion::dollar_quote(s.as_bytes(), true)).into_owned();
    }
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || "_-/:.".contains(c))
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

    fn matches(&self, body: &str, gnu: bool) -> bool {
        body.strip_prefix(&self.name).is_some_and(|tail| {
            tail.is_empty()
                || self.takes_arg() && (!gnu || self.name.len() == 1 || tail.starts_with('='))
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
        let saved = self.snapshot("reply");
        self.variables.remove("reply");
        let result = self.evaluate(&s.values.join(&b' '), "(zstyle)", fds);
        let reply = self.get("reply").map(Data::fields).unwrap_or_default();
        self.restore(HashMap::from([("reply".into(), saved)]));
        result?;
        Ok(Some(reply))
    }
    pub(super) fn zstyle(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let (mode, args) = match args.split_first() {
            Some((m, tail)) if m.starts_with(b"-") => (text(m)?, tail),
            _ => ("", args),
        };
        if mode == "-d" {
            self.styles.retain(|s| {
                args.first().is_some_and(|a| a != s.context.as_bytes())
                    || args.len() > 1 && !args[1..].iter().any(|a| a == s.name.as_bytes())
            });
            return Ok(0);
        }
        if mode == "-g" {
            let Some((p, filter)) = args.split_first() else {
                return Err(Fault::error("parameter required"));
            };
            let mut values = vec![];
            for s in self.styles.iter() {
                match filter {
                    [] => values.push(s.context.as_bytes().to_vec()),
                    [ctx] if ctx == s.context.as_bytes() => values.push(s.name.as_bytes().to_vec()),
                    [ctx, n] if ctx == s.context.as_bytes() && n == s.name.as_bytes() => {
                        values.extend(s.values.clone())
                    }
                    _ => {}
                }
            }
            if filter.len() < 2 {
                values.sort();
                values.dedup();
            }
            self.assign(text(p)?, Data::Array(values), false, fds)?;
            return Ok(0);
        }
        if mode == "-L" || args.is_empty() && mode.is_empty() {
            let mut previous = "";
            let mut out = platform::file(fds, 1)?;
            for s in self.styles.iter() {
                if args.first().is_some_and(|c| c != s.context.as_bytes())
                    || args.get(1).is_some_and(|n| n != s.name.as_bytes())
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
            return Ok(0);
        }
        let [ctx, name, values @ ..] = args else {
            return Err(Fault::error("context and style required"));
        };
        let ctx = text(ctx)?;
        let name = text(name)?;
        if matches!(mode, "" | "-e" | "--") {
            self.compile_pattern(ctx.as_bytes())?;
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
        let found = self.style_values(ctx, name, fds)?;
        let exists = found.is_some();
        let val = found.unwrap_or_default();
        let truth = val.len() == 1 && matches!(val[0].as_slice(), b"yes" | b"true" | b"on" | b"1");
        let matches = if values.is_empty() {
            truth
        } else {
            values.iter().any(|v| val.contains(v))
        };
        match mode {
            "-t" | "-T" => Ok(if !exists {
                if mode == "-T" { 0 } else { 2 }
            } else {
                i32::from(!matches)
            }),
            "-m" if values.len() == 1 => {
                let pat = self.compile_pattern(&values[0])?;
                Ok(i32::from(!val.iter().any(|v| pat.matches(v))))
            }
            "-b" | "-s" | "-a" if !values.is_empty() => {
                let data = match mode {
                    "-b" => Data::Scalar(if truth {
                        b"yes".to_vec()
                    } else {
                        b"no".to_vec()
                    }),
                    "-a" => Data::Array(val),
                    _ => Data::Scalar(val.join(values.get(1).map_or(&b" "[..], Vec::as_slice))),
                };
                self.assign(text(&values[0])?, data, false, fds)?;
                Ok(i32::from(!exists))
            }
            _ => Err(Fault::error("invalid zstyle arguments")),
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
        writeln!(platform::file(fds, 2)?, "{prog}: {message}")?;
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
                Some(Data::Array(v)) => v,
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
            let word = text(&argv[i])?;
            i += 1;
            // A lone "-" is an operand under -G and a terminator otherwise.
            if !word.starts_with('-') || (gnu && word == "-") {
                kept.push(argv[start].clone());
                if !flags.contains('E') {
                    kept.extend_from_slice(&argv[i..]);
                    break;
                }
                continue;
            }
            if word == "--" || word == "-" {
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
                let head = &rest[..rest.chars().next().unwrap().len_utf8()];
                let Some(id) = whole.take().or_else(|| table.get(head).copied()) else {
                    if flags.contains('F') {
                        let bad = if rest == body && head == "-" {
                            body
                        } else {
                            head
                        };
                        return self.named_option_error(fds, prog, &format!("bad option: -{bad}"));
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
                        rest.strip_prefix('=').unwrap_or(rest)
                    } else {
                        rest
                    };
                    rest = "";
                    Some(inline.as_bytes())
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
            if flags.contains('K')
                && let Some(Data::Association(old)) = self.get(p)
            {
                let mut defaults = Arc::unwrap_or_clone(old);
                defaults.extend(map);
                map = defaults;
            }
            self.store_param(
                p,
                Parameter {
                    data: Data::association(map),
                    ..self.current(p)
                },
                fds,
            )?;
        }
        if flags.contains('D') {
            if let Some(p) = source {
                self.assign(p, Data::Array(kept), false, fds)?;
            } else {
                self.positional = kept;
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;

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
