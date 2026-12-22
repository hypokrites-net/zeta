//! Command-specific completion rules shared by ordinary ZLE and compcall.
use super::*;

#[derive(Clone, Default)]
pub(crate) struct Control {
    base: Vec<(char, String)>,
    branches: Vec<(String, Vec<(char, String)>)>,
}

fn quote(s: &str) -> String {
    String::from_utf8_lossy(&expansion::display_quoted(s.as_bytes(), true, false)).into_owned()
}

impl Control {
    fn listing(&self) -> String {
        let mut line = String::new();
        for (i, (condition, actions)) in std::iter::once(("", &self.base))
            .chain(self.branches.iter().map(|(s, a)| (s.as_str(), a)))
            .enumerate()
        {
            if i > 0 {
                line.push_str(if i == 1 { " -x " } else { " - " });
                line.push_str(&quote(condition));
            }
            for (flag, value) in actions {
                line.push_str(" -");
                line.push(*flag);
                if "kgs".contains(*flag) {
                    line.push(' ');
                    line.push_str(&quote(value));
                }
            }
        }
        if !self.branches.is_empty() {
            line.push_str(" --")
        }
        line
    }
}

impl Shell<'_> {
    pub(crate) fn compctl(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let words = args
            .iter()
            .map(|v| std::str::from_utf8(v).map_err(|_| Fault::error("invalid compctl argument")))
            .collect::<Result<Vec<_>>>()?;
        let mut args = words.as_slice();
        let mut rule = Control::default();
        let mut list = false;
        let mut special = vec![];
        let remove = args.first() == Some(&"+");
        if remove {
            args = &args[1..];
        }
        while let Some((&word, rest)) = args.split_first() {
            if !word.starts_with('-') {
                break;
            }
            args = rest;
            if word == "--" {
                break;
            }
            let flags = if word == "-" && !rule.branches.is_empty() {
                "x"
            } else {
                &word[1..]
            };
            if flags.is_empty() {
                return Err(Fault::error("missing flag"));
            }
            for flag in flags.chars() {
                let value = if "kgsx".contains(flag) {
                    let Some((&arg, rest)) = args.split_first() else {
                        return Err(Fault::error("missing option argument"));
                    };
                    args = rest;
                    arg.to_owned()
                } else {
                    String::new()
                };
                match flag {
                    'L' => list = true,
                    'C' | 'D' | 'T' => special.push(format!("-{flag}")),
                    'x' => {
                        parse_condition(&value)?;
                        rule.branches.push((value, vec![]));
                    }
                    'k' | 'g' | 's' | 'f' | 'c' => rule
                        .branches
                        .last_mut()
                        .map_or(&mut rule.base, |(_, a)| a)
                        .push((flag, value)),
                    _ => {
                        return Err(Fault {
                            builtin: Some("compctl"),
                            ..Fault::error(format!("bad option: -{flag}"))
                        });
                    }
                }
            }
        }
        let mut names = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        if !list && !special.is_empty() && (!names.is_empty() || special.len() > 1) {
            return Err(Fault::error("unexpected command"));
        }
        names.extend(special);
        if remove {
            for key in names {
                self.controls.remove(&key);
            }
            return Ok(0);
        }
        if list || names.is_empty() || rule.base.is_empty() && rule.branches.is_empty() {
            if names.is_empty() {
                names.extend(
                    self.controls
                        .iter()
                        .filter(|(_, candidate)| {
                            list || rule
                                .base
                                .iter()
                                .all(|(flag, _)| candidate.base.iter().any(|(f, _)| f == flag))
                        })
                        .map(|(key, _)| key.clone()),
                )
            }
            let mut status = 0;
            let mut out = platform::file(fds, 1)?;
            for key in names {
                let Some(rule) = self.controls.get(&key) else {
                    status = 1;
                    continue;
                };
                let flags = rule.listing();
                let prefix = if list { "compctl " } else { "" };
                if matches!(key.as_str(), "-C" | "-T" | "-D") || !list {
                    writeln!(out, "{prefix}{}{flags}", quote(&key))?
                } else {
                    writeln!(out, "compctl{flags} {}", quote(&key))?
                }
            }
            return Ok(status);
        }

        let rule = Arc::new(rule);
        for key in names {
            self.controls.insert(key, rule.clone());
        }
        Ok(0)
    }

    pub(crate) fn compcall(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let Some(editor) = self.editor.as_ref().filter(|e| e.matches.is_some()) else {
            return Err(Fault::error("compcall requires a completion widget"));
        };
        let mut ctx = self.completion_context(&editor.line, false);
        ctx.prefix = self.setting("PREFIX", "");
        ctx.suffix = self.setting("SUFFIX", "");
        let (mut top, mut default) = (false, false);
        for arg in args {
            for flag in arg
                .strip_prefix(b"-")
                .ok_or_else(|| Fault::error("expected option"))?
            {
                match flag {
                    b'T' => top = true,
                    b'D' => default = true,
                    _ => return Err(Fault::error("bad compcall option")),
                }
            }
        }
        let (found, matches) = self.legacy_matches(&ctx, top, default, fds)?;
        if let Some(words) = matches
            && !words.is_empty()
        {
            let mut add = vec![b"--".to_vec()];
            add.extend(words.into_iter().map(String::into_bytes));
            self.completion_builtin("compadd", &add, fds)?;
        }
        Ok(i32::from(found))
    }

    pub(super) fn legacy_matches(
        &mut self,
        ctx: &Context,
        top: bool,
        default: bool,
        fds: &Descriptors,
    ) -> Result<(bool, Option<Vec<String>>)> {
        let command = ctx.words.first().map_or("", String::as_str);
        let key = if ctx.current == 0 {
            "-C"
        } else {
            command.rsplit('/').next().unwrap_or(command)
        };
        let mut found = false;
        for name in [
            top.then_some("-T"),
            Some(key),
            (default && ctx.current != 0).then_some("-D"),
        ]
        .into_iter()
        .flatten()
        {
            let Some(rule) = self.controls.get(name).cloned() else {
                continue;
            };
            found = true;
            let mut split = 0;
            let mut actions = &rule.base;
            for (test, branch) in &rule.branches {
                if let Some(offset) = condition(self, ctx, test)? {
                    split = offset;
                    actions = branch;
                    break;
                }
            }
            let mut local = ctx.clone();
            let ignored = &ctx.prefix[..split];
            local.prefix.drain(..split);
            let mut results = Vec::new();
            let mut budget = CANDIDATE_BYTES;
            for (flag, value) in actions {
                let candidates = match flag {
                    'c' | 'f' => {
                        let Some(names) = self.default_matches(&local, Some(*flag)) else {
                            return Ok((true, None));
                        };
                        names.into_iter().map(String::into_bytes).collect()
                    }
                    'k' => {
                        if let Some(list) =
                            value.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
                        {
                            let source = zeta_parse::decode_source(list.as_bytes());
                            zeta_parse::parameter_words(&source, "")
                                .into_iter()
                                .map(|v| expansion::unquote(v.as_bytes(), false))
                                .collect::<Result<Vec<_>>>()?
                        } else {
                            self.get(value).unwrap_or_default().fields()
                        }
                    }
                    'g' => {
                        let mut out = vec![];
                        for pat in value.split_whitespace() {
                            self.generate(
                                pat.as_bytes().into(),
                                pat.as_bytes().into(),
                                &mut glob::Group::default(),
                                &mut out,
                                fds,
                            )?;
                        }
                        out
                    }
                    _ => {
                        let source = zeta_parse::decode_source(value.as_bytes());
                        self.expand_words(&zeta_parse::parameter_words(&source, ""), fds)?
                    }
                };
                for candidate in candidates {
                    let word = String::from_utf8_lossy(&candidate);
                    if !matches!(flag, 'c' | 'f')
                        && !(word.starts_with(&local.prefix) && word.ends_with(&local.suffix))
                    {
                        continue;
                    }
                    if retain_candidate(results.len(), &mut budget, ignored.len() + word.len())
                        .is_none()
                    {
                        return Ok((true, None));
                    }
                    results.push(format!("{ignored}{word}"));
                }
            }
            if name != "-T" || !results.is_empty() {
                return Ok((true, Some(results)));
            }
        }
        Ok((
            found,
            if default {
                self.default_matches(ctx, None)
            } else {
                Some(vec![])
            },
        ))
    }
}

struct Test<'a> {
    kind: char,
    alternatives: Vec<&'a str>,
}

fn parse_condition(mut input: &str) -> Result<Vec<Vec<Test<'_>>>> {
    let bad = || Fault::error("invalid compctl condition");
    let mut groups = vec![];
    loop {
        let mut group = vec![];
        input = input.trim_start();
        while !input.is_empty() && !input.starts_with(',') {
            let kind = input.chars().next().ok_or_else(bad)?;
            if !"sSpcCwWnNmrRq".contains(kind) {
                return Err(bad());
            }
            input = &input[1..];
            let mut alternatives = vec![];
            while let Some(body) = input.strip_prefix('[') {
                let mut depth = 0;
                let mut escaped = false;
                let end = body
                    .find(|c| {
                        if escaped {
                            escaped = false;
                            return false;
                        }
                        match c {
                            '\\' => escaped = true,
                            '[' => depth += 1,
                            ']' if depth == 0 => return true,
                            ']' => depth -= 1,
                            _ => {}
                        }
                        false
                    })
                    .ok_or_else(bad)?;
                alternatives.push(&body[..end]);
                input = &body[end + 1..];
            }
            if alternatives.is_empty() {
                return Err(bad());
            }
            group.push(Test { kind, alternatives });
            input = input.trim_start();
        }
        if group.is_empty() {
            return Err(bad());
        }
        groups.push(group);
        if input.is_empty() {
            return Ok(groups);
        }
        input = &input[1..];
    }
}

fn condition(sh: &Shell<'_>, ctx: &Context, input: &str) -> Result<Option<usize>> {
    let number = |s: &str| {
        s.parse::<i32>()
            .map(i64::from)
            .map_err(|_| Fault::error("invalid condition index"))
    };
    let count = ctx.words.len() as i64 - 1;
    let pos = ctx.current as i64;
    let absolute = |i: i64| if i < 0 { count + 1 + i } else { i };
    'or: for group in parse_condition(input)? {
        let mut offset = 0;
        for Test { kind, alternatives } in group {
            let mut matched = false;
            for value in alternatives {
                let (a, b) = value.split_once(',').unwrap_or((value, value));
                let compare = |word: &str, pattern: &str| -> Result<bool> {
                    Ok(if kind.is_uppercase() {
                        sh.compile_pattern(pattern.as_bytes())?
                            .matches(word.as_bytes())
                    } else if kind == 'r' {
                        word.starts_with(pattern)
                    } else {
                        word == pattern
                    })
                };
                matched = match kind {
                    's' | 'S' => {
                        let yes = ctx.prefix.starts_with(value);
                        if yes && kind == 's' {
                            offset = value.len()
                        }
                        yes
                    }
                    'p' | 'm' => {
                        let n = if kind == 'p' { pos } else { count };
                        (absolute(number(a)?)..=absolute(number(b)?)).contains(&n)
                    }
                    'w' | 'W' | 'c' | 'C' => {
                        let i = if matches!(kind, 'w' | 'W') {
                            absolute(number(a)?)
                        } else {
                            pos + number(a)?
                        };
                        if let Some(w) = ctx.words.get(i as usize) {
                            compare(w, b)?
                        } else {
                            false
                        }
                    }
                    'n' | 'N' => {
                        let index = number(a)?;
                        let mut hits = if kind == 'n' {
                            ctx.prefix
                                .match_indices(b)
                                .map(|(i, s)| i + s.len())
                                .collect::<Vec<_>>()
                        } else {
                            ctx.prefix
                                .char_indices()
                                .filter(|(_, c)| b.contains(*c))
                                .map(|(i, c)| i + c.len_utf8())
                                .collect()
                        };
                        if index < 0 {
                            hits.reverse()
                        }
                        if let Some(&end) = hits.get((index.abs() - 1) as usize) {
                            offset = end;
                            true
                        } else {
                            false
                        }
                    }
                    'r' | 'R' => {
                        let mut inside = false;
                        for w in ctx.words.iter().take(ctx.current) {
                            if compare(w, a)? {
                                inside = true
                            } else if value.contains(',') && compare(w, b)? {
                                inside = false
                            }
                        }
                        inside
                    }
                    _ => matches!(
                        (ctx.quote, value.chars().next()),
                        (Some('\''), Some('s'))
                            | (Some('"'), Some('d'))
                            | (Some('\x60'), Some('b'))
                    ),
                };
                if matched {
                    break;
                }
            }
            if !matched {
                continue 'or;
            }
        }
        return Ok(Some(offset));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zle::editor::Line;

    fn args(words: &[&str]) -> Vec<Vec<u8>> {
        words.iter().map(|word| word.as_bytes().to_vec()).collect()
    }

    fn context(text: &str) -> Context {
        Context::new(&Line {
            text: text.chars().collect(),
            cursor: text.chars().count(),
            ..Line::default()
        })
    }

    #[test]
    fn conditions_parse_groups_and_reject_malformed_input() {
        let groups = parse_condition("s[pre][alt] p[1,3], W[-1,a[b]]").unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0][0].kind, 's');
        assert_eq!(groups[0][0].alternatives, ["pre", "alt"]);
        assert_eq!(groups[1][0].alternatives, ["-1,a[b]"]);
        for invalid in ["", ",", "s", "s[", "z[x]", "s[x],", "s[x],,p[1]"] {
            assert!(parse_condition(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn control_operations_and_conditions() {
        let dir = tempfile::tempdir().unwrap();
        let fds: Descriptors = (0..3)
            .map(|i| (i, Some(Arc::new(tempfile::tempfile().unwrap()))))
            .collect();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        assert!(sh.compcall(&[], &fds).is_err());
        for bad in [
            vec!["-"],
            vec!["-k"],
            vec!["-z"],
            vec!["-x", "s["],
            vec!["-C", "cmd"],
        ] {
            assert!(sh.compctl(&args(&bad), &fds).is_err(), "{bad:?}");
        }
        assert!(sh.compctl(&[vec![0xff]], &fds).is_err());
        assert_eq!(
            sh.compctl(&args(&["-k", "(alpha alpine beta)", "demo"]), &fds)
                .unwrap(),
            0
        );
        assert_eq!(sh.compctl(&args(&["-L", "demo"]), &fds).unwrap(), 0);
        assert_eq!(sh.compctl(&args(&["-L", "missing"]), &fds).unwrap(), 1);
        let ctx = context("demo al");
        assert_eq!(
            sh.legacy_matches(&ctx, false, false, &fds).unwrap(),
            (true, Some(vec!["alpha".into(), "alpine".into()]))
        );
        assert_eq!(condition(sh, &ctx, "s[a]p[1]").unwrap(), Some(1));
        assert_eq!(condition(sh, &ctx, "s[z],s[al]").unwrap(), Some(2));
        assert_eq!(condition(sh, &ctx, "w[0,demo]m[1]").unwrap(), Some(0));
        assert_eq!(condition(sh, &ctx, "p[2]").unwrap(), None);
        assert!(condition(sh, &ctx, "p[invalid]").is_err());
        assert_eq!(sh.compctl(&args(&["+", "demo"]), &fds).unwrap(), 0);
        assert_eq!(
            sh.legacy_matches(&ctx, false, false, &fds).unwrap(),
            (false, Some(vec![]))
        );
    }
}
