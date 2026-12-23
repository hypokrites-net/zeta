//! Modifiers used by parameter expansion and filename generation (zsh Src/hist.c).
use super::*;
use std::path::{Component, Path};

pub(super) fn absolute_path(cwd: &Path, name: &[u8], modifier: u8) -> Result<Vec<u8>> {
    if name.is_empty() && modifier != b'P' {
        return Ok(Vec::new());
    }
    let mut path = cwd.join(word::native(name)?);
    // :a and :A cancel parents lexically, even across missing components.
    // :P needs the original spelling until after symlinks are resolved.
    if modifier != b'P' {
        let mut logical = PathBuf::new();
        for part in path.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    logical.pop();
                }
                _ => logical.push(part),
            }
        }
        path = logical;
    }
    let result = if modifier == b'a' {
        word::directory_bytes(&path)
    } else {
        physical_prefix(&path)?
    };
    // A shell root like / has no drive in its spelling, even though Win32
    // needs one for filesystem lookups. Keep explicit drives and UNC paths.
    #[cfg(windows)]
    if name.starts_with(b"/") && !name.starts_with(b"//") && result.get(1) == Some(&b':') {
        return Ok(result[2..].to_vec());
    }
    Ok(result)
}

// Win32 normally folds parents before opening a path. Use the same
// physical directory traversal as cd -P when a parent must cross a link.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        // Win32 would silently open a different name after trimming it.
        if path
            .file_name()
            .is_some_and(|s| matches!(s.as_encoded_bytes().last(), Some(b' ' | b'.')))
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        if path.components().any(|part| part == Component::ParentDir) {
            return match (path.parent(), path.file_name()) {
                (Some(dir), Some(file)) => {
                    platform::physical_path(&platform::physical_directory(dir)?.join(file))
                }
                _ => platform::physical_directory(path),
            };
        }
    }
    platform::physical_path(path)
}

fn physical_prefix(path: &Path) -> Result<Vec<u8>> {
    let full = word::directory_bytes(path);
    let prefix = match path.components().next() {
        Some(Component::Prefix(p)) => p.as_os_str().len(),
        _ => 0,
    };
    // Try the complete name first. Missing names, loops and overlong paths
    // leave the suffix after the last resolvable prefix byte-for-byte intact.
    let mut end = full.len();
    // Bound repeated filesystem work for inputs with millions of separators.
    // If the budget runs out, retain the absolute spelling as for a lookup failure.
    let mut budget = 16 * 1024 * 1024;
    while end > prefix {
        if end > budget {
            break;
        }
        budget -= end;
        if let Ok(real) = resolve(Path::new(word::native(&full[..end])?)) {
            let mut out = word::directory_bytes(&real);
            out.extend_from_slice(&full[end..]);
            return Ok(out);
        }
        let Some(slash) = full[..end].iter().rposition(|&b| b == b'/') else {
            break;
        };
        end = slash;
    }
    Ok(full)
}

pub(super) struct Substitution {
    from: String,
    to: String,
    global: bool,
    repeat: bool,
    // :S forces pattern matching; :& repeats the last substitution.
    force_pattern: bool,
    again: bool,
    /// The expansion stands in double quotes, where single quotes stay.
    quoted: bool,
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
                quoted: false,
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
                quoted: false,
            },
            rest,
        ))
    }

    pub fn with_context(mut self, global: bool, quoted: bool) -> Self {
        self.global |= global;
        self.quoted = quoted;
        self
    }

    fn mode(&self) -> expansion::Mode {
        if self.quoted {
            expansion::Mode::QuotedModifier
        } else {
            expansion::Mode::Scalar
        }
    }

    /// The text of one side without its quotes. As in zsh it is not expanded
    /// here: in double quotes a dollar is an ordinary character, otherwise it
    /// stands behind `active` and the result of the modifiers is expanded.
    /// `matched` replaces the ampersands.
    fn text(
        &self,
        shell: &Shell<'_>,
        raw: &str,
        matched: Option<&[u8]>,
        active: Option<char>,
    ) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let (mut single, mut double) = (false, false);
        let mut i = 0;
        while let Some(c) = raw[i..].chars().next() {
            let start = i;
            i += c.len_utf8();
            let mut part = &raw[start..i];
            match c {
                '\'' if single => {
                    single = false;
                    continue;
                }
                '&' if let Some(matched) = matched => {
                    out.extend_from_slice(matched);
                    continue;
                }
                '\\' if matched.is_some() && raw[i..].starts_with(['&', '\\']) => {
                    part = &raw[i..i + 1];
                    i += 1;
                }
                _ if single => {}
                '\'' if !self.quoted && !double => {
                    single = true;
                    continue;
                }
                '"' => {
                    double = !double;
                    continue;
                }
                '\\' if double && !raw[i..].starts_with(['$', '`', '"', '\\']) => {}
                '\\' => {
                    let Some(next) = raw[i..].chars().next() else {
                        break;
                    };
                    i += next.len_utf8();
                    part = &raw[i - next.len_utf8()..i];
                }
                '$' if !self.quoted && !double && raw[i..].starts_with('\'') => {
                    i = start + shell.part_end(&raw[start..])?;
                    let text = &raw[start + 2..i - 1];
                    out.extend(zeta_lex::heredoc::dollar_quoted_bytes(text, shell.encoding));
                    continue;
                }
                '$' | '`' => {
                    if let Some(active) = active {
                        word::push(&mut out, active, shell.encoding);
                    }
                    if c == '`' || raw[i..].starts_with(['(', '{', '[']) {
                        i = start + shell.part_end(&raw[start..])?;
                        part = &raw[start..i];
                    }
                }
                _ => {}
            }
            out.extend(word::bytes(part, shell.encoding));
        }
        Ok(out)
    }

    pub fn apply(
        &self,
        shell: &mut Shell<'_>,
        fields: &mut [Vec<u8>],
        fds: &Descriptors,
        filename: bool,
        active: Option<char>,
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
        } else if pattern {
            shell.scalar_in_mode(&self.from[prefix..], fds, self.mode())?
        } else {
            self.text(shell, &self.from[prefix..], None, None)?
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
                (filename, active),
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
        (filename, active): (bool, Option<char>),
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
                        out.extend(shell.scalar_in_mode(to, fds, self.mode())?);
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
                        out.extend(self.text(shell, to, Some(needle), active)?);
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
    fn glob_counted_head() {
        check(": >file.txt; print *.txt(:h2)", "file.txt\n");
    }
}

#[cfg(test)]
#[path = "tests/d02_path_modifiers.rs"]
mod d02_path_modifiers;
