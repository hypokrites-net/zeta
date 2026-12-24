// Non-executing checks at the simple-command boundary follow Src/exec.c and
// Src/subst.c. Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::*;

/// Check statically known expansion errors without invoking a command,
/// applying a declaration or opening a redirection. Compound bodies have
/// different evaluation rules and are left to the grammar pass.
pub fn check_noexec(script: &Script<'_>) -> std::result::Result<(), String> {
    validate(script, |name| env::var_os(name).is_none())
}

pub fn check_noexec_diagnostic(
    script: &Script<'_>,
    source: &str,
    name: &str,
    numbered: bool,
) -> std::result::Result<(), String> {
    validate_items(&script.list, 0, |name| env::var_os(name).is_none())
        .map(|_| ())
        .map_err(|(at, message)| {
            let offset = (at.as_ptr() as usize)
                .checked_sub(source.as_ptr() as usize)
                .filter(|&offset| source.is_char_boundary(offset))
                .unwrap_or(0);
            zeta_parse::Error::new(offset, message).diagnostic(name, source, numbered)
        })
}

fn validate(
    script: &Script<'_>,
    unset: impl FnMut(&str) -> bool,
) -> std::result::Result<(), String> {
    validate_items(&script.list, 0, unset)
        .map(|_| ())
        .map_err(|(_, msg)| msg)
}

pub(super) fn check_item<'a>(
    item: &ListItem<'a>,
    status: i32,
    unset: impl FnMut(&str) -> bool,
) -> std::result::Result<i32, (&'a str, String)> {
    validate_items(std::slice::from_ref(item), status, unset)
}

fn validate_items<'a>(
    items: &[ListItem<'a>],
    mut status: i32,
    mut unset: impl FnMut(&str) -> bool,
) -> std::result::Result<i32, (&'a str, String)> {
    let mut allocated = HashSet::new();
    'items: for item in items {
        if item.end != Terminator::Sync {
            status = 0;
            continue;
        }
        for (op, pipe) in std::iter::once((None, &item.first))
            .chain(item.rest.iter().map(|(op, pipe)| (Some(op), pipe)))
        {
            if op.is_some_and(|op| (status == 0) != (*op == Logic::And)) {
                continue;
            }
            let (next, checked) = validate_pipeline(pipe, status, &mut allocated, &mut unset)?;
            status = next;
            if !checked {
                break 'items;
            }
        }
    }
    Ok(status)
}

pub(super) fn check_pipeline<'a>(
    pipe: &Pipeline<'a>,
    status: i32,
    mut unset: impl FnMut(&str) -> bool,
) -> std::result::Result<i32, (&'a str, String)> {
    validate_pipeline(pipe, status, &mut HashSet::new(), &mut unset).map(|(status, _)| status)
}

fn validate_pipeline<'a>(
    pipe: &Pipeline<'a>,
    status: i32,
    allocated: &mut HashSet<&'a str>,
    unset: &mut impl FnMut(&str) -> bool,
) -> std::result::Result<(i32, bool), (&'a str, String)> {
    let checked = if let [cmd] = pipe.commands.as_slice()
        && let Form::Simple(parts) = &cmd.form
    {
        validate_command(parts, &cmd.redirections, allocated, unset)
            .map_err(|msg| (cmd.source, msg))?
    } else {
        true
    };
    let status = if pipe.prefix == Some(Prefix::Not) {
        i32::from(status == 0)
    } else {
        status
    };
    Ok((status, checked))
}

/// False defers diagnostics beyond a command with a dynamic offset.
fn validate_command<'a>(
    parts: &[Part<'a>],
    redirections: &[Redirect<'a>],
    allocated: &mut HashSet<&'a str>,
    unset: &mut impl FnMut(&str) -> bool,
) -> std::result::Result<bool, String> {
    for r in redirections {
        if let Some(fd) = r.fd.and_then(|s| s.strip_prefix('{')?.strip_suffix('}')) {
            allocated.insert(fd);
        }
        if r.operator == "<&"
            && let Some(var) = r.target.strip_prefix('$')
            && allocated.contains(var)
            && params::identifier(var)
            && unset(var)
        {
            return Err("file number expected".into());
        }
        if r.document.is_none() {
            check_word(r.target, unset)?;
        }
    }
    let assignment_only = parts.iter().all(|p| matches!(p, Part::Assignment { .. }));
    for part in parts {
        match part {
            Part::Assignment {
                value: Value::Array(items),
                ..
            } if assignment_only => {
                for key in items
                    .iter()
                    .filter_map(|s| s.strip_prefix('[')?.split_once("]=").map(|(key, _)| key))
                {
                    // With NO_EXEC, an earlier typeset -A did not install the hash.
                    // A bare unset arithmetic identifier evaluates to subscript zero.
                    if let Some(key) = key.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
                        let after_number = key.trim_start_matches(|c: char| c.is_ascii_digit());
                        if after_number.len() < key.len()
                            && after_number.starts_with(|c: char| c.is_ascii_alphabetic())
                            && !after_number.starts_with(['e', 'E', 'x', 'X', 'b', 'B'])
                        {
                            let near: String = after_number.chars().take(10).collect();
                            let dots = if near.len() < after_number.len() {
                                "..."
                            } else {
                                ""
                            };
                            return Err(format!(
                                "bad math expression: operator expected at `{near}{dots}'"
                            ));
                        }
                    }
                    if key.starts_with("$(")
                        && !key.starts_with("$((")
                        && expansion::balanced(&key[1..], '(', ')').ok() == Some(key.len() - 1)
                    {
                        // Ordinary command substitution has no stdout in NO_EXEC.
                        return Err("bad subscript for direct array assignment: ".into());
                    }
                    if params::identifier(key) && unset(key) {
                        return Err(format!("bad subscript for direct array assignment: {key}"));
                    }
                }
            }
            Part::Word(raw) => {
                let word = raw
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(raw);
                // A process substitution inside a parameter default still
                // needs an unquoted closing parenthesis under NO_EXEC.
                let rhs = word
                    .split_once('=')
                    .filter(|(n, _)| params::identifier(n))
                    .map_or(word, |(_, rhs)| rhs);
                if let Some(body) = rhs.strip_prefix("${:-=").and_then(|s| s.strip_suffix('}'))
                    && body.starts_with('(')
                    && expansion::balanced(body, '(', ')').is_err()
                {
                    return Err("unterminated `=(...)'".into());
                }
                if let Some(expr) = word.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
                    // A dynamic arithmetic offset can itself fail. Do not report
                    // diagnostics from later commands ahead of that expansion.
                    if expr.split_once(':').is_some_and(|(n, offset)| {
                        params::identifier(n) && offset.starts_with("$(")
                    }) {
                        return Ok(false);
                    }
                }
                check_word(raw, unset)?;
            }
            _ => {}
        }
    }
    Ok(true)
}

fn check_word(word: &str, unset: &mut impl FnMut(&str) -> bool) -> std::result::Result<(), String> {
    if !word.contains("${") {
        return Ok(());
    }
    let mut quote = None;
    let mut rest = word;
    while let Some(ch) = rest.chars().next() {
        rest = &rest[ch.len_utf8()..];
        match ch {
            ch if quote == Some(ch) => quote = None,
            _ if quote == Some('\'') => {}
            '\\' => {
                rest = &rest[rest.chars().next().map_or(0, char::len_utf8)..];
            }
            '"' | '\'' if quote.is_none() => quote = Some(ch),
            '`' => rest = after_escaped_quote(rest, '`'),
            '$' if quote.is_none() && rest.starts_with('\'') => {
                rest = after_escaped_quote(&rest[1..], '\'');
            }
            '$' if rest.starts_with('(') => {
                if let Ok(end) = zeta_parse::command_sub_end(&rest[1..], SourceEncoding::Utf8) {
                    rest = &rest[1 + end..];
                }
            }
            '$' if rest.starts_with('{') => {
                if let Ok(end) = expansion::balanced(rest, '{', '}') {
                    check_parameter(&rest[1..end - 1], &rest[end..], unset)?;
                    rest = &rest[end..];
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn after_escaped_quote(text: &str, delimiter: char) -> &str {
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == delimiter {
            break;
        } else if c == '\\' {
            chars.next();
        }
    }
    chars.as_str()
}

fn check_parameter(
    expr: &str,
    suffix: &str,
    unset: &mut impl FnMut(&str) -> bool,
) -> std::result::Result<(), String> {
    if let Some((flags, value)) = expr.strip_prefix('(').and_then(|s| s.split_once(')')) {
        if value.strip_prefix('$').is_some_and(params::identifier) {
            return Err("bad substitution".into());
        }
        if flags == "e"
            && let Some(literal) = value.strip_prefix(":-'").and_then(|s| s.strip_suffix('\''))
            && literal.starts_with("${|")
            && expansion::balanced(&literal[1..], '{', '}').is_err()
        {
            return Err("bad substitution".into());
        }
        if flags.contains('#')
            && flags.contains('X')
            && let Some(literal) = value.strip_prefix(":-")
            && matches!(literal.as_bytes(), [b'@' | b';' | b'\''])
        {
            return Err(format!("bad math expression: invalid character: {literal}"));
        }
        // Z takes a delimiter and a sequence of c, C and n lexer options.
        if let Some(z) = flags.strip_prefix("zZ").or_else(|| flags.strip_prefix('Z'))
            && let Some(delim) = z.chars().next()
            && delim.is_ascii_punctuation()
            && let Some(options) = z[1..].strip_suffix(delim)
            && let Some(bad) = options.find(|c| !matches!(c, 'c' | 'C' | 'n'))
        {
            let position = flags.len() - z.len() + bad + 5;
            return Err(format!(
                "error in flags near position {position} in '${{{expr}}}{suffix}'"
            ));
        }
        // Delimited flag arguments can contain punctuation. Check single
        // flags only up to the first such argument.
        if let Some((offset, _)) = flags
            .char_indices()
            .take_while(|&(_, c)| !"sjgZlrI_".contains(c))
            .find(|&(_, c)| !"!Akv@XPoit%OnMRSBENzVupaecDmwW#qQbCULfF0*~+-".contains(c))
        {
            let position = offset + 4;
            return Err(format!(
                "error in flags near position {position} in '${{{expr}}}{suffix}'"
            ));
        }
    }
    let value = expr
        .strip_prefix('(')
        .and_then(|s| {
            expansion::balanced(expr, '(', ')')
                .ok()
                .map(|end| &s[end - 1..])
        })
        .unwrap_or(expr)
        .trim_start_matches(['^', '=', '~']);
    let name_end = value.find(|c: char| c != '_' && c != '.' && !c.is_alphanumeric());
    if let Some(end) = name_end
        && params::identifier(&value[..end])
        && value[end..].starts_with(['@', '!'])
    {
        return Err("bad substitution".into());
    }
    if let Some(dotted) = expr.strip_prefix('.')
        && dotted
            .bytes()
            .all(|c| c == b'.' || c == b'_' || c.is_ascii_alphanumeric())
    {
        let mut names = dotted.split('.');
        if !(names.next().is_some_and(params::identifier)
            && names.next().is_none_or(params::identifier)
            && names.next().is_none())
        {
            return Err("bad substitution".into());
        }
    }
    if let Some((name, slice)) = expr.split_once(':')
        && params::identifier(name)
    {
        if let Some(zip) = slice.strip_prefix("^^")
            && zip.starts_with('^')
        {
            return Err(format!("not an identifier: {zip}"));
        }
        if let Some((start, len)) = slice.split_once(':')
            && let Ok(start) = start.trim().parse::<i64>()
        {
            if len.is_empty() {
                return Err("unrecognized modifier".into());
            }
            if let Ok(len) = len.trim().parse::<i64>()
                && len < 0
                && start >= 0
                && unset(name)
            {
                return Err(format!("substring expression: {len} < {start}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn noexec_diagnostics_agree_with_the_recorded_oracle() {
    let name = "noexec_diagnostics_agree_with_the_recorded_oracle";
    let Some(corpus) = xtask::or_skip(name, xtask::corpus()) else {
        return;
    };
    let recorded = include_str!("../../xtask/tests/noexec.tsv")
        .lines()
        .filter(|s| !s.starts_with('#'))
        .map(|s| {
            let (case, error) = s.split_once('\t').unwrap();
            (case, error.replace(r"\s", " "))
        })
        .collect::<HashMap<_, _>>();
    let mut errors = vec![];
    let mut matched = 0;
    for chunk in corpus {
        let source = zeta_parse::decode_source(&chunk.code);
        if let Ok(script) = zeta_parse::parse(&source)
            && let Err(error) = validate(&script, |_| true)
        {
            if recorded.get(chunk.id.as_str()) != Some(&error) {
                errors.push((chunk.id, error));
            } else {
                matched += 1;
            }
        }
    }
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(matched, 21);
    println!(
        "{matched}/{} historical noexec diagnostics reproduced",
        recorded.len()
    );
}

#[cfg(test)]
#[test]
fn validation_does_not_execute_declarations_or_commands() {
    for (code, expected) in [
        (
            "typeset -A h; h=([zeta_missing_key]=v)",
            Some("bad subscript for direct array assignment: zeta_missing_key"),
        ),
        ("print '${.a.}'", None),
        ("print ${.a.}", Some("bad substitution")),
        ("f() { print ${.a.} }; echo ok", None),
        (
            "x='some text'; print ${x:5:-6}",
            Some("substring expression: -6 < 5"),
        ),
        ("typeset -A h=([k]=v)", None),
    ] {
        assert_eq!(
            validate(&zeta_parse::parse(code).unwrap(), |_| true)
                .err()
                .as_deref(),
            expected,
            "{code}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_boundaries_and_unset_values() {
        for (expr, missing, expected) in [
            ("", true, None),
            (".alpha.beta", true, None),
            (".alpha.", true, Some("bad substitution")),
            (".alpha.beta.gamma", true, Some("bad substitution")),
            ("value:4:", true, Some("unrecognized modifier")),
            ("value:4:-3", true, Some("substring expression: -3 < 4")),
            ("value:4:-3", false, None),
            ("value:-1:-3", true, None),
            ("value:^^^other", true, Some("not an identifier: ^other")),
            ("(e)$value", true, Some("bad substitution")),
            (
                "(X#):-@",
                true,
                Some("bad math expression: invalid character: @"),
            ),
        ] {
            assert_eq!(
                check_parameter(expr, "", &mut |_| missing).err().as_deref(),
                expected,
                "{expr}"
            );
        }
    }

    #[test]
    fn entry_points_handle_empty_and_simple_scripts() {
        for code in ["", "echo hello", "x=42", "echo ${.valid}"] {
            let script = zeta_parse::parse(code).unwrap();
            assert_eq!(check_noexec(&script), Ok(()), "{code}");
            for item in &script.list {
                assert_eq!(check_item(item, 0, |_| true), Ok(0), "{code}");
            }
        }
        let script = zeta_parse::parse("echo ${.bad.}").unwrap();
        assert_eq!(
            check_item(&script.list[0], 0, |_| true).unwrap_err().1,
            "bad substitution"
        );
        assert_eq!(check_noexec(&script).unwrap_err(), "bad substitution");
    }
}
