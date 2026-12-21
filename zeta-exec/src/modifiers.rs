//! The :s modifier used by parameter expansion and filename generation (zsh Src/hist.c).
use super::*;

pub(super) struct Substitution {
    from: String,
    to: String,
    global: bool,
    repeat: bool,
    // :S forces pattern matching; :& repeats the last substitution.
    force_pattern: bool,
    again: bool,
}

impl Substitution {
    pub fn parse(text: &str) -> Result<(Self, &str)> {
        let (global, repeat, raw) = if let Some(s) = text.strip_prefix('g') {
            (true, false, s)
        } else if let Some(s) = text.strip_prefix('f') {
            (false, true, s)
        } else {
            (false, false, text)
        };
        if let Some(rest) = raw.strip_prefix('&') {
            let sub = Self {
                from: String::new(),
                to: String::new(),
                global,
                repeat,
                force_pattern: false,
                again: true,
            };
            return Ok((sub, rest));
        }
        let force_pattern = raw.starts_with('S');
        let raw = raw
            .strip_prefix(['s', 'S'])
            .ok_or_else(|| Fault::error("unrecognized modifier"))?;
        let delim = raw
            .chars()
            .next()
            .ok_or_else(|| Fault::error("invalid substitution modifier"))?;
        let field = |s: &str| {
            let mut escaped = false;
            s.char_indices().find_map(|(i, c)| {
                let end = !escaped && c == delim;
                escaped = !escaped && c == '\\';
                end.then_some(i)
            })
        };
        let raw = &raw[delim.len_utf8()..];
        let end = field(raw).ok_or_else(|| Fault::error("invalid substitution modifier"))?;
        let from = raw[..end].to_owned();
        let raw = &raw[end + delim.len_utf8()..];
        let (to, rest) =
            field(raw).map_or((raw, ""), |i| (&raw[..i], &raw[i + delim.len_utf8()..]));
        let (global, rest) = match rest.strip_prefix(":G") {
            Some(tail) => (true, tail),
            None => (global, rest),
        };
        Ok((
            Self {
                from,
                to: to.into(),
                global,
                repeat,
                force_pattern,
                again: false,
            },
            rest,
        ))
    }

    pub fn apply(
        &self,
        shell: &mut Shell<'_>,
        fields: &mut [Vec<u8>],
        fds: &Descriptors,
        filename: bool,
    ) -> Result<()> {
        let reuse = self.from.is_empty();
        let (to, force_pattern) = if self.again {
            let (_, rhs) = shell
                .history
                .substitution
                .as_ref()
                .ok_or_else(|| Fault::error("no previous substitution"))?;
            let rhs = String::from_utf8_lossy(rhs).into_owned();
            (rhs, shell.history.substitution_pattern)
        } else {
            (self.to.clone(), self.force_pattern)
        };
        let source = if reuse {
            shell
                .history
                .substitution
                .as_ref()
                .map(|(lhs, _)| lhs.as_slice())
                .ok_or_else(|| Fault::error("no previous substitution"))?
        } else {
            self.from.as_bytes()
        };
        let pattern = force_pattern || shell.options.contains_id(opt!("histsubstpattern"));
        let start = pattern && source.starts_with(b"#");
        let end = pattern && source[usize::from(start)..].starts_with(b"%");
        let prefix = usize::from(start) + usize::from(end);
        let mut lhs = source[..prefix].to_vec();
        let literal = if reuse {
            source[prefix..].to_vec()
        } else if filename {
            word::bytes(&self.from[prefix..], shell.encoding)
        } else {
            shell.scalar(&self.from[prefix..], fds)?
        };
        lhs.extend_from_slice(&literal);
        shell.history.substitution = Some((lhs, word::bytes(&to, shell.encoding)));
        shell.history.substitution_pattern = force_pattern;
        let pat = pattern
            .then(|| shell.compile_pattern(&literal))
            .transpose()?;
        for field in fields {
            self.replace(
                shell,
                field,
                fds,
                filename,
                (&to, &literal),
                pat.as_ref().map(|p| (p, start, end)),
            )?;
        }
        Ok(())
    }

    fn replace(
        &self,
        shell: &mut Shell<'_>,
        input: &mut Vec<u8>,
        fds: &Descriptors,
        filename: bool,
        (to, literal): (&str, &[u8]),
        pattern: Option<(&pattern::Pattern, bool, bool)>,
    ) -> Result<()> {
        let matched = if literal.is_empty() {
            input.as_slice()
        } else {
            literal
        };
        let filename_replacement = if filename && pattern.is_none() {
            let raw = word::bytes(to, shell.encoding);
            let mut bytes = raw.into_iter();
            let mut out = Vec::new();
            while let Some(b) = bytes.next() {
                match b {
                    b'&' => out.extend_from_slice(matched),
                    b'\\' => out.push(bytes.next().unwrap_or(b)),
                    _ => out.push(b),
                }
            }
            Some(out)
        } else {
            None
        };
        loop {
            let mut out = Vec::new();
            if let Some((pat, start, end)) = pattern {
                let subject = pattern::Subject::new(input);
                let mut copied = 0;
                let mut i = 0;
                while i <= subject.len() {
                    let how = if end {
                        pattern::End::Full
                    } else {
                        pattern::End::Longest
                    };
                    if let Some(stop) = shell.match_at(pat, &subject, i, how, fds)? {
                        out.extend(subject.slice(copied..i));
                        out.extend(shell.scalar(to, fds)?);
                        copied = stop;
                        if !self.global || start || stop == subject.len() {
                            break;
                        }
                        i = stop.max(i + 1);
                    } else if start {
                        break;
                    } else {
                        i += 1;
                    }
                }
                out.extend(subject.slice(copied..subject.len()));
            } else {
                let needle = if literal.is_empty() {
                    input.as_slice()
                } else {
                    literal
                };
                let mut rest = input.as_slice();
                while !needle.is_empty()
                    && let Some(i) = rest.windows(needle.len()).position(|v| v == needle)
                {
                    out.extend_from_slice(&rest[..i]);
                    if let Some(replacement) = &filename_replacement {
                        out.extend_from_slice(replacement);
                    } else {
                        out.extend(shell.scalar_in_mode(
                            to,
                            fds,
                            expansion::Mode::ModifierReplacement(needle),
                        )?);
                    }
                    rest = &rest[i + needle.len()..];
                    if !self.global {
                        break;
                    }
                }
                out.extend_from_slice(rest);
            }
            if out == *input {
                break;
            }
            *input = out;
            if !self.repeat {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;

    fn check(code: &str, expected: &str) {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(code, dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, expected, ""),
            "{code}"
        );
    }

    #[test]
    fn parameter_replacement_expands_only_for_actual_matches() {
        check(
            "n=0; a=(aba xxx aa); print ${a:gs/a/$((++n))/} $n",
            "1b2 xxx 34 4\n",
        );
    }

    #[test]
    fn parameter_global_suffix_and_repeated_substitutions() {
        check(
            r#"a=(aba aa); print ${a:s/a/&X/:G}
            print ${a:&}
            print ${a:gs/a/A/:gs/A/z/}"#,
            "aXbaX aXaX\naXba aXa\nzbz zz\n",
        );
    }

    #[test]
    fn glob_global_suffix_and_repeated_substitutions() {
        check(
            r#": >aba; print a*(:s/a/\&X/:G)
            print a*(:gs/a/A/:gs/A/z/)"#,
            "aXbaX\nzbz\n",
        );
    }

    #[test]
    fn parameter_components_and_empty_paths() {
        check(
            r#"p=/one/two/file.tar.gz
            print ${p:h2} ${p:t2} ${p:r:t} ${p:e}
            p=/; print "<${p:h}><${p:t}><${p:r}><${p:e}>"
            p=''; print "<${p:t}><${p:r}><${p:e}>""#,
            "/one two/file.tar.gz file.tar gz\n</></></><>\n<><><>\n",
        );
    }

    #[test]
    fn absolute_paths_and_glob_components() {
        check(
            r#": >file.txt; p=./file.txt
            print ${p:a:t} ${p:A:t} ${p:P:t}
            print *.txt(:P:t) *.txt(:r) *.txt(:e) *.txt(:h)"#,
            "file.txt file.txt file.txt\nfile.txt file txt .\n",
        );
    }

    #[test]
    fn parameter_case_and_quoting() {
        check(
            r#"p='MiX me'; print -r -- ${p:u} ${p:l} ${p:q} ${p:q:Q}"#,
            "MIX ME mix me MiX\\ me MiX me\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let (status, _, _) = eval_at("p=word; print ${p:x}", dir.path());
        assert_ne!(status.last, 0);
    }

    #[test]
    #[ignore = "requires :c dispatch in expansion.rs"]
    fn command_path_lookup() {
        check("p=dir/tool; print ${p:c}", "dir/tool\n");
    }

    #[test]
    #[ignore = "requires component count parsing in glob.rs"]
    fn glob_counted_head() {
        check(": >file.txt; print *.txt(:h2)", "file.txt\n");
    }
}
