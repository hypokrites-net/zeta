// Follows zsh Src/subst.c (prefork, paramsubst and command substitution).
// Paul Falstad's zsh notice applies. See THIRD-PARTY-NOTICES.md.
use super::{
    bounds::{MEMORY, room},
    own,
    subscript::Want,
    *,
};
use std::{
    io::Read,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

// Windows cannot hand an arbitrary command a /dev/fd path. Keep a private
// file open for reading and run the consumer after the command closes its
// writers. A subshell owns only the consumers it creates itself.
#[cfg(windows)]
#[derive(Default)]
pub(super) struct OutputSpools(pub(super) Vec<OutputSpool>);

#[cfg(windows)]
impl Clone for OutputSpools {
    fn clone(&self) -> Self {
        Self::default()
    }
}

#[cfg(windows)]
pub(super) struct OutputSpool {
    state: Box<Runtime>,
    code: Vec<u8>,
    input: Descriptors,
}

#[test]
fn sh_word_splitting_preserves_non_whitespace_separator_fields() {
    let dir = tempfile::tempdir().unwrap();
    for (value, expected) in [
        ("left,,", "3|left||"),
        (" ,right,  ", "3||right|"),
        ("red  blue ", "2|red|blue|"),
        ("   ", "0|||"),
    ] {
        let code = format!(
            r#"emulate sh; IFS=' ,'; value='{value}'; set -- $value; print -r -- "$#|$1|$2|$3""#
        );
        let (status, out, err) = crate::tests::eval_at(&code, dir.path());
        assert_eq!(status.last, 0, "{code}: {err}");
        assert_eq!(out, format!("{expected}\n"), "{code}: {err}");
        assert!(err.is_empty(), "{err}");
    }
}

#[test]
fn pattern_and_word_split_order() {
    // zsh Expansion rules 7, 11 and 17. Nesting finishes the inner
    // split before the outer modifier sees each resulting word.
    let dir = tempfile::tempdir().unwrap();
    for (code, expected) in [
        ("v='xa xb'; print -l -- ${(s: :)v#x}", "a\nxb\n"),
        ("v='xa xb'; print -l -- ${${(s: :)v}#x}", "a\nb\n"),
        ("v=xa,xb; print -l -- ${(s:,:)v/x/y}", "ya\nxb\n"),
        ("v=xa,xb; print -l -- ${${(s:,:)v}/x/y}", "ya\nyb\n"),
        ("v='ax bx'; print -l -- ${=v%%x}", "ax\nb\n"),
        ("v='ax bx'; print -l -- ${${=v}%%x}", "a\nb\n"),
        ("v=$'ax\\nbx'; print -l -- ${(f)v%x}", "ax\nb\n"),
        ("v=$'ax\\nbx'; print -l -- ${${(f)v}%x}", "a\nb\n"),
        ("v='xxa xxb'; print -l -- ${(z)v//x/y}", "yya\nyyb\n"),
        ("v='xa xb'; print -l -- ${${(z)v}#x}", "a\nb\n"),
        (
            "v='xa b,xc d'; print -l -- ${(zs:,:)v//x/y}",
            "ya\nb\nyc\nd\n",
        ),
    ] {
        let (status, out, err) = crate::tests::eval_at(code, dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, expected, ""),
            "{code}"
        );
    }
}

#[cfg(test)]
#[test]
fn replacement_visits_terminal_boundary_only_in_an_unfinished_scan() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = crate::tests::eval_at(
        "setopt extendedglob; s=é猫; print ${s/(#e)/X} ${s//(#e)/Y} ${(I:2:)s//*/Z} ${(I:2:)s/*/Z}",
        dir.path(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "é猫X é猫Y é猫 éZ\n", "")
    );
}

#[cfg(test)]
#[test]
fn process_substitution_unclosed_inside_parameter_is_unterminated() {
    // D03procsubst: the quoted `)` leaves =( without a body end; zsh's
    // parsecmd reports the opener before any process starts.
    let dir = tempfile::tempdir().unwrap();
    for (code, opener) in [
        ("print something=${:-=(echo 'C,D),(F,G)'}", "="),
        ("print ${:-<(echo 'a)'}", "<"),
    ] {
        let (status, out, err) = crate::tests::eval_at(code, dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.trim_end()),
            (
                1,
                "",
                format!("zsh:1: unterminated `{opener}(...)'").as_str()
            ),
            "{code}"
        );
    }
}

#[cfg(test)]
#[test]
fn replacement_requires_both_anchors_when_combined() {
    let dir = tempfile::tempdir().unwrap();
    for (word, expected) in [
        ("東🙂", "X X"),
        ("東🙂a", "東🙂a 東🙂a"),
        ("a東🙂", "a東🙂 a東🙂"),
        ("", " "),
    ] {
        let code = format!(r#"s={word}; print -r -- "${{s/#%東?/X}} ${{(S)s//#%東?/X}}""#);
        let (status, out, err) = crate::tests::eval_at(&code, dir.path());
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, format!("{expected}\n"), "{word}");
    }
}

#[cfg(test)]
#[test]
fn shortest_forward_search_counts_initial_empty_match_before_scanning() {
    let dir = tempfile::tempdir().unwrap();
    for (n, pos, replaced) in [
        (1, 1, "+é猫"),
        (2, 1, "+é猫"),
        (3, 2, "é+猫"),
        (4, 3, "é猫+"),
        (5, 1, "é猫"),
    ] {
        let code = format!("s=é猫; print ${{(SI:{n}:BEN)s#*}} ${{(SI:{n}:)s/*/+}}");
        let (status, out, err) = crate::tests::eval_at(&code, dir.path());
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, format!("{pos} {pos} 0 {replaced}\n"), "{n}");
    }
}

// An exec redirection or a background child may keep a duplicate of stdout.
// Once evaluation ends, drain pending bytes without waiting for that alias.
struct Capture {
    done: Arc<AtomicBool>,
    reader: Option<thread::JoinHandle<io::Result<Vec<u8>>>>,
}
impl Capture {
    fn start(fds: &mut Descriptors, limit: usize) -> io::Result<Self> {
        let (mut input, output) = platform::pipe()?;
        let done = Arc::new(AtomicBool::new(false));
        let finished = done.clone();
        let reader = thread::Builder::new()
            .name("zeta-capture".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let mut buf = [0; 8192];
                loop {
                    let closing = finished.load(Ordering::Acquire);
                    let wait = if closing {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(10)
                    };
                    match platform::ready(&input, wait) {
                        Ok(false) if closing => break,
                        Ok(false) => continue,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        result => {
                            result?;
                        }
                    }
                    let n = match input.read(&mut buf) {
                        Ok(0) => break,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        result => result?,
                    };
                    if bytes.len() + n > limit || bytes.try_reserve(n).is_err() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "substitution output too large",
                        ));
                    }
                    bytes.extend_from_slice(&buf[..n]);
                }
                Ok(bytes)
            })?;
        fds.insert(1, Some(Arc::new(output)));
        Ok(Self {
            done,
            reader: Some(reader),
        })
    }
    fn finish(mut self) -> io::Result<Vec<u8>> {
        self.done.store(true, Ordering::Release);
        self.reader
            .take()
            .unwrap()
            .join()
            .expect("capture reader panicked")
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

#[cfg(test)]
#[test]
fn substitution_capture_drains_a_pipe_with_a_live_duplicate_and_rejects_excess() {
    let mut fds = Descriptors::new();
    let capture = Capture::start(&mut fds, MEMORY).unwrap();
    let payload = vec![b'X'; 128 << 10];
    platform::file(&fds, 1)
        .unwrap()
        .write_all(&payload)
        .unwrap();
    assert_eq!(capture.finish().unwrap(), payload);
    let capture = Capture::start(&mut fds, 4).unwrap();
    platform::file(&fds, 1)
        .unwrap()
        .write_all(b"abcde")
        .unwrap();
    assert_eq!(
        capture.finish().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[cfg(unix)]
fn output_pipe(fds: &Descriptors) -> Result<(std::fs::File, Descriptors)> {
    let (reader, writer) = platform::pipe()?;
    let mut input = fds.clone();
    input.insert(0, Some(Arc::new(reader)));
    Ok((writer, input))
}

/// zsh gettempfile(): the =(...) file is $TMPPREFIX followed by six random
/// characters, so its directory part names the directory and the rest starts
/// the file name. Relative prefixes start in the shell's working directory.
/// An unset TMPPREFIX means zsh's DEFAULT_TMPPREFIX, "zsh" in the temporary
/// directory.
fn temp_prefix_file(cwd: &Path, prefix: Option<&[u8]>) -> Result<tempfile::NamedTempFile> {
    let default;
    let bytes = match prefix {
        Some(p) => p,
        None => {
            default = params::temp_prefix(std::env::temp_dir());
            &default
        }
    };
    let split = bytes
        .iter()
        .rposition(|&b| b == b'/' || cfg!(windows) && b == b'\\');
    let (dir, name) = match split {
        Some(i) => (&bytes[..=i], &bytes[i + 1..]),
        None => (&b"."[..], bytes),
    };
    let name = word::native(name)?;
    let dir = cwd.join(word::native(dir)?);
    Ok(temp::create(&dir, || {
        tempfile::Builder::new()
            .prefix(&name)
            .rand_bytes(6)
            .tempfile_in(&dir)
    })?)
}

#[test]
fn equals_substitution_file_starts_with_tmpprefix() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefix = dir.path().as_os_str().as_encoded_bytes().to_vec();
    prefix.extend_from_slice(b"/exit");
    let file = temp_prefix_file(dir.path(), Some(&prefix)).unwrap();
    let name = file.path().file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("exit"), "{name}");
    assert_eq!(name.len(), "exit".len() + 6, "{name}");
    assert_eq!(
        std::fs::canonicalize(file.path().parent().unwrap()).unwrap(),
        std::fs::canonicalize(dir.path()).unwrap()
    );
    // A prefix that ends in a separator is a directory with no name start.
    prefix.truncate(prefix.len() - "exit".len());
    let file = temp_prefix_file(dir.path(), Some(&prefix)).unwrap();
    assert_eq!(file.path().file_name().unwrap().len(), 6);
    let file = temp_prefix_file(dir.path(), None).unwrap();
    let name = file.path().file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("zsh") && name.len() == 9, "{name}");
}

#[cfg(unix)]
#[test]
fn output_substitution_path_writes_to_child_stdin_and_preserves_stdout() {
    let mut runtime = new_runtime("zsh", std::env::current_dir().unwrap(), &[]);
    let stdout = Arc::new(crate::tests::tempfile().unwrap());
    let fds = Descriptors::from([(0, None), (1, Some(stdout.clone()))]);
    let (writer, input) = output_pipe(&fds).unwrap();
    assert!(Arc::ptr_eq(input[&1].as_ref().unwrap(), &stdout));
    assert!(fds[&0].is_none());
    let path = runtime.substitution_pipe_path(&writer, &fds).unwrap();
    drop(writer);
    std::fs::write(std::str::from_utf8(&path).unwrap(), b"data\0").unwrap();
    runtime.substitution_pipes.clear();
    let mut bytes = Vec::new();
    platform::file(&input, 0)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"data\0");
}

#[cfg(unix)]
impl Runtime {
    pub(super) fn substitution_pipe_path(
        &mut self,
        endpoint: &std::fs::File,
        fds: &Descriptors,
    ) -> Result<Vec<u8>> {
        use std::os::fd::AsRawFd;
        let file = platform::substitution_fd(endpoint, fds)?;
        let path = format!("/dev/fd/{}", file.as_raw_fd()).into_bytes();
        self.substitution_pipes.push(Arc::new(file));
        Ok(path)
    }

    pub(super) fn inherit_substitution_pipes(&self, fds: &mut Descriptors) -> Result<()> {
        use std::os::fd::AsRawFd;
        for file in &self.substitution_pipes {
            let fd = file.as_raw_fd();
            if fds.contains_key(&fd) {
                return Err(Fault::error(format!(
                    "descriptor {fd} is in use by process substitution"
                )));
            }
            fds.insert(fd, Some(file.clone()));
        }
        Ok(())
    }
}

fn flag_arg(it: &mut std::str::CharIndices<'_>, open: char) -> Result<String> {
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        c => c,
    };
    let mut value = String::new();
    for (_, c) in it {
        if c == close {
            return Ok(value);
        }
        value.push(c);
    }
    Err(Fault::error("error in flags"))
}

struct Padding {
    width: usize,
    repeat: Vec<Vec<u8>>,
    once: Vec<Vec<u8>>,
    /// `(~)`: pattern characters in the padding count.
    active: bool,
}

fn numeric_index(
    rest: &str,
    encoding: zeta_parse::SourceEncoding,
) -> Result<Option<(&str, usize)>> {
    let end = subscript_end(rest, encoding)?;
    let sub = &rest[1..end - 1];
    if matches!(sub, "*" | "@")
        || sub.starts_with('(')
        || params::subscript_range(sub).is_some_and(|(_, end)| end.starts_with('('))
    {
        return Ok(None);
    }
    Ok(Some((sub, end)))
}

/// Whether zsh forgets an error that it reported for what stands in front of
/// `rest`: it does when it begins to read a subscript or an offset, or the
/// `named` parameter of an assignment. With `(X)`, which has the errors of a
/// pattern `reported`, it does so before one too.
fn forgets_error(rest: &str, named: bool, reported: bool) -> bool {
    let operator = rest.strip_prefix(':').unwrap_or(rest);
    if reported && operator.starts_with(['#', '%', '/']) {
        let (sign, pattern) = operator.split_at(1);
        return !pattern.strip_prefix(sign).unwrap_or(pattern).is_empty();
    }
    if [":=", "::=", "="].iter().any(|op| rest.starts_with(op)) {
        return named;
    }
    let Some(tail) = rest.strip_prefix(':') else {
        return rest.starts_with('[');
    };
    tail.starts_with(|c: char| !c.is_ascii_alphabetic() && !"&-+?#%/|*^".contains(c))
}

fn scalar_length(bytes: &[u8], multibyte: bool) -> usize {
    if !multibyte {
        return bytes.len();
    }
    let mut len = 0;
    let mut chunks = bytes.utf8_chunks().peekable();
    while let Some(chunk) = chunks.next() {
        len += chunk.valid().chars().count();
        let invalid = chunk.invalid();
        len += if incomplete_tail(invalid, chunks.peek().is_none()) {
            1
        } else {
            invalid.len()
        };
    }
    len
}

fn incomplete_tail(invalid: &[u8], last: bool) -> bool {
    last && !invalid.is_empty()
        && std::str::from_utf8(invalid).is_err_and(|e| e.error_len().is_none())
}

fn padding_chars(bytes: &[u8], multibyte: bool) -> Vec<Vec<u8>> {
    if !multibyte {
        return bytes.iter().map(|&b| vec![b]).collect();
    }
    let mut chars = Vec::new();
    let mut chunks = bytes.utf8_chunks().peekable();
    while let Some(chunk) = chunks.next() {
        chars.extend(chunk.valid().chars().map(|c| c.to_string().into_bytes()));
        let invalid = chunk.invalid();
        // mb_metastrlenend counts a trailing incomplete character once.
        if incomplete_tail(invalid, chunks.peek().is_none()) {
            chars.push(invalid.to_vec());
        } else {
            chars.extend(invalid.iter().map(|&b| vec![b]));
        }
    }
    chars
}

fn character_width(unit: &[u8], m: usize, measuring: bool) -> usize {
    if m == 0 || measuring && unit.is_ascii() {
        return 1;
    }
    let Some(c) = std::str::from_utf8(unit)
        .ok()
        .and_then(|s| s.chars().next())
    else {
        return usize::from(measuring);
    };
    let width = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
    if m == 1 {
        width
    } else {
        usize::from(width > 0)
    }
}

fn measured_width(units: &[Vec<u8>], m: usize) -> usize {
    if m == 0 {
        units.len()
    } else {
        units
            .iter()
            .map(|unit| character_width(unit, m, true))
            .sum()
    }
}

// Padding consumes whole characters, including the one that crosses the
// requested column. Left clipping consumes the discarded prefix first.
fn padding_end(units: &[Vec<u8>], mut columns: usize, m: usize) -> usize {
    if m == 0 {
        return columns.min(units.len());
    }
    units
        .iter()
        .take_while(|unit| {
            if columns == 0 {
                return false;
            }
            columns = columns.saturating_sub(character_width(unit, m, false));
            true
        })
        .count()
}

impl Padding {
    fn append(
        &self,
        out: &mut Vec<u8>,
        text: &[Vec<u8>],
        text_width: usize,
        left: bool,
        m: usize,
    ) -> Result<()> {
        let gap = self.width.saturating_sub(text_width);
        if gap == 0 {
            let start = if left {
                padding_end(text, text_width - self.width, m)
            } else {
                0
            };
            let kept = padding_end(&text[start..], self.width, m);
            out.extend(text[start..start + kept].iter().flatten());
            return Ok(());
        }
        let once_width = measured_width(&self.once, m);
        let repeat = gap.saturating_sub(once_width);
        let once = if gap > once_width {
            &self.once[..]
        } else if left {
            &self.once[padding_end(&self.once, once_width - gap, m)..]
        } else {
            &self.once[..padding_end(&self.once, gap, m)]
        };
        if !left {
            out.extend(text.iter().flatten());
            out.extend(once.iter().flatten());
        }
        let size = measured_width(&self.repeat, m);
        if repeat > 0 && size > 0 {
            let rem = repeat % size;
            let block = if left {
                &self.repeat[..padding_end(&self.repeat, size, m)]
            } else {
                &self.repeat
            };
            let block = block.concat();
            let bytes = (repeat / size)
                .checked_mul(block.len())
                .ok_or_else(|| Fault::error("padding too large"))?;
            out.try_reserve(bytes)
                .map_err(|_| Fault::error("padding too large"))?;
            if left && rem > 0 {
                let start = padding_end(&self.repeat, size - rem, m);
                out.extend(self.repeat[start..].iter().flatten());
            }
            for _ in 0..repeat / size {
                out.extend_from_slice(&block);
            }
            if !left {
                out.extend(
                    self.repeat[..padding_end(&self.repeat, rem, m)]
                        .iter()
                        .flatten(),
                );
            }
        }
        if left {
            out.extend(once.iter().flatten());
            out.extend(text.iter().flatten());
        }
        Ok(())
    }
}

pub fn balanced(s: &str, open: char, close: char) -> Result<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut ansi = false;
    let mut iter = s.char_indices();
    while let Some((i, c)) = iter.next() {
        if c == '\\' && (ansi || quote != Some('\'')) {
            iter.next();
            continue;
        }
        if quote == Some(c) {
            quote = None;
            ansi = false;
            continue;
        }
        if quote.is_some() {
            continue;
        }
        if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            ansi = c == '\'' && s[..i].ends_with('$');
            continue;
        }
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Ok(i + c.len_utf8());
            }
        }
    }
    Err(Fault::error("bad substitution"))
}

/// The end of the subscript that `s` starts with, brackets included. As in
/// zsh's dquote_parse, quotes are ordinary characters here and brackets and
/// parentheses pair up, unless a backslash or a substitution hides them.
pub(super) fn subscript_end(s: &str, encoding: zeta_parse::SourceEncoding) -> Result<usize> {
    let invalid = || Fault::error("invalid subscript");
    // Most subscripts hold nothing that could hide their bracket.
    let end = s.find(']').ok_or_else(invalid)?;
    if !s[1..end].contains(['\\', '`', '$', '[', '(', ')']) {
        return Ok(end + 1);
    }
    let (mut brackets, mut parens) = (0usize, 0usize);
    let mut i = 1;
    while let Some(c) = s[i..].chars().next() {
        match c {
            '\\' => i += s[i + 1..].chars().next().map_or(0, char::len_utf8),
            '`' | '$' if c == '`' || s[i + 1..].starts_with(['(', '{', '[']) => {
                let end = if s[i + 1..].starts_with('{') {
                    zeta_parse::quoted_part_end(&s[i..], encoding)
                } else {
                    zeta_parse::word_part_end(&s[i..], encoding)
                };
                i += end.map_err(|_| invalid())?;
                continue;
            }
            '[' => brackets += 1,
            '(' => parens += 1,
            ')' => parens = parens.checked_sub(1).ok_or_else(invalid)?,
            ']' if (brackets, parens) == (0, 0) => return Ok(i + 1),
            ']' => brackets = brackets.checked_sub(1).ok_or_else(invalid)?,
            _ => {}
        }
        i += c.len_utf8();
    }
    Err(invalid())
}

/// Length after the dollar of a `${..}` in double quotes.
fn quoted_expansion_end(s: &str, encoding: zeta_parse::SourceEncoding) -> Result<usize> {
    // Most expansions hold nothing that could hide their brace.
    let simple = s
        .find('}')
        .filter(|&end| end >= 2 && !s[2..end].contains(['"', '\\', '`', '$', '{', '|', ' ', '\t']));
    let end = match simple {
        Some(end) => end + 1,
        None => zeta_parse::quoted_part_end(s, encoding)
            .map_err(|_| Fault::error("bad substitution"))?,
    };
    Ok(end - 1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Argument,
    Prompt,
    HereDoc,
    EvalArgument,
    Scalar,
    /// The word of a parameter expansion in double quotes: single quotes are
    /// ordinary characters and double quotes only group. In the text of a
    /// here-document (`here`) a backslash does not escape a double quote.
    QuotedOperand {
        here: bool,
    },
    /// A side of `:s` in double quotes, where a backslash escapes everything.
    QuotedModifier,
    /// The same word in text that an unquoted `(e)` evaluates: its expansions
    /// split like unquoted ones.
    EvalOperand,
    ParameterOperand,
    SplitOperand,
    GlobAssignment,
    Arithmetic,
    Pattern,
    ParameterPattern,
}

impl Mode {
    fn operand(self, quoted: bool, evaluated: bool) -> Self {
        if quoted {
            Self::QuotedOperand {
                here: matches!(
                    self,
                    Mode::HereDoc | Mode::Prompt | Mode::QuotedOperand { here: true }
                ),
            }
        } else if evaluated {
            Self::EvalOperand
        } else {
            Self::Scalar
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PatternUse {
    Word,
    Subscript,
    /// The pattern before a slash, and whether single quotes are ordinary
    /// characters there, which do not protect the slash.
    Replacement {
        quoted: bool,
    },
}

#[derive(Default)]
struct ParameterSyntax {
    nested: bool,
    /// What a nested `(P)` makes: the name of a parameter, and maybe more,
    /// which takes the place of the nested expansion.
    reference: Option<Vec<Vec<u8>>>,
    /// The length of the text that such a reference begins. What stands in
    /// front are flags and signs, and it may lack a name.
    renamed: Option<usize>,
    /// Text evaluated by `(e)` is read like text in double quotes, even when
    /// its expansions are split as unquoted ones.
    evaluated: bool,
    operand: Option<Vec<Field>>,
    glob: Option<bool>,
    /// RC_EXPAND_PARAM for this expansion, changed by `^` and `^^`.
    cross: bool,
    /// Whether each word stays when it is empty. Without this the quotes
    /// around the expansion decide.
    keeps: Option<Vec<bool>>,
    join_offsets: Vec<usize>,
    /// The expansion starts the word, where a tilde and an equals sign count.
    leading: bool,
}

impl ParameterSyntax {
    /// `(~)`: the pattern characters in a separator count, unless a later flag
    /// makes another text of the whole. Its escapes stay local to it: a
    /// trailing backslash must not quote the next word.
    fn mark_separators(&mut self, words: &[Vec<u8>], sep: &[u8], flags: &str) -> Result<()> {
        let separators = words.len().saturating_sub(1);
        if separators == 0
            || flags.contains(['e', 'b', '%', 'C', 'U', 'L', 'Q', 'V', 'q', 'z', 'l', 'r'])
        {
            return Ok(());
        }
        let too_large = || Fault::error("array expansion too large");
        let length = words
            .iter()
            .fold(sep.len().saturating_mul(separators), |n, word| {
                n.saturating_add(word.len())
            });
        let active = (0..sep.len()).filter(|&i| pattern::subst_meta(sep, i));
        let count = active.clone().count().saturating_mul(separators);
        if !room(length.saturating_add(count.saturating_mul(size_of::<usize>()))) {
            return Err(too_large());
        }
        self.join_offsets.reserve(count);
        let mut offset = 0;
        for word in &words[..separators] {
            offset += word.len();
            let places = active.clone().map(|i| offset + i);
            self.join_offsets.extend(places);
            offset += sep.len();
        }
        Ok(())
    }
}

/// What the number of `q` in the flags, or `q-`, `q+` and `b`, asks for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Quoting {
    None,
    Backslash,
    Single,
    Double,
    Dollars,
    /// `(q-)`: single quotes only where they are needed.
    Optional,
    /// `(q+)`: as `typeset -p` writes a value.
    Readable,
    /// More `q` after `(q+)`, which come out as `(qq)`.
    Past,
    /// `(b)`: only what is special in a pattern.
    Pattern,
}

/// How far the words of an array have to stay apart, as `isarr` in
/// `paramsubst` of zsh.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spread {
    /// Quotes, or a flag that needs one text, may still join them.
    Joinable,
    /// `[@]` or `(@)` keeps them.
    Apart,
    /// They come from a split, which leaves out its empty words.
    Split,
}

#[derive(Clone, Default)]
pub(super) struct Field {
    pub(super) bytes: Vec<u8>,
    pub(super) syntax: Vec<usize>,
    keep: bool,
}
impl Field {
    /// What a sort compares. The mark of an empty word that quotes keep comes
    /// behind the letters.
    fn order(&self) -> &[u8] {
        if self.keep && self.bytes.is_empty() {
            b"\xa1"
        } else {
            &self.bytes
        }
    }
    /// What a word takes beside its text: itself and one allocation.
    const OVERHEAD: usize = size_of::<Self>() + 32;
    fn size(&self) -> usize {
        self.bytes
            .len()
            .saturating_add(size_of_val(self.syntax.as_slice()))
    }
    /// Whether there is room for so many words of so many bytes.
    fn fit(count: usize, bytes: usize) -> bool {
        room(count.saturating_mul(Self::OVERHEAD).saturating_add(bytes))
    }
    fn total_size(fields: &[Self]) -> usize {
        fields.iter().map(Self::size).fold(0, usize::saturating_add)
    }
    pub(super) fn literal(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            syntax: vec![],
            keep: true,
        }
    }
    fn part(&self, range: std::ops::Range<usize>) -> Self {
        let syntax = self
            .syntax
            .iter()
            .copied()
            .filter(|i| range.contains(i))
            .map(|i| i - range.start)
            .collect();
        Self {
            bytes: self.bytes[range].to_vec(),
            syntax,
            keep: true,
        }
    }
    /// (q) quoting of the literal bytes; active syntax passes through unquoted.
    fn quote_inactive(&self, extended: bool) -> Self {
        let mut out = Self::default();
        let mut start = 0;
        for &at in self.syntax.iter().chain(std::iter::once(&self.bytes.len())) {
            if at > start {
                out.bytes.extend(quote_parameter_run(
                    &self.bytes[start..at],
                    extended,
                    start == 0,
                    "",
                ));
            }
            if at < self.bytes.len() {
                out.syntax.push(out.bytes.len());
                out.bytes.push(self.bytes[at]);
            }
            start = at + 1;
        }
        out.keep = true;
        out
    }
    fn append(&mut self, other: &Field) {
        self.syntax
            .extend(other.syntax.iter().map(|i| self.bytes.len() + i));
        self.bytes.extend(&other.bytes);
    }
    fn alternatives(
        &self,
        ccl: bool,
        multibyte: bool,
        eight_bit: bool,
    ) -> Result<Option<(usize, usize, Vec<Field>)>> {
        // Prefer the outermost choice. A comma in a nested pair belongs to that pair.
        for (index, &open) in self
            .syntax
            .iter()
            .enumerate()
            .filter(|(_, i)| self.bytes[**i] == b'{')
        {
            let mut depth = 0;
            let mut commas = vec![];
            for &at in &self.syntax[index + 1..] {
                match self.bytes[at] {
                    b'{' => depth += 1,
                    b'}' if depth > 0 => depth -= 1,
                    b',' if depth == 0 => commas.push(at),
                    b'}' => {
                        if !commas.is_empty() {
                            let mut start = open + 1;
                            let values = commas
                                .into_iter()
                                .chain([at])
                                .map(|end| {
                                    let v = self.part(start..end);
                                    start = end + 1;
                                    v
                                })
                                .collect();
                            return Ok(Some((open, at, values)));
                        }
                        if let Ok(s) = std::str::from_utf8(&self.bytes[open + 1..at])
                            && let Some((a, b)) = s.split_once("..")
                        {
                            let dot = open + 1 + a.len();
                            if self.syntax.binary_search(&dot).is_err()
                                || self.syntax.binary_search(&(dot + 1)).is_err()
                            {
                                break;
                            }
                            let (end, step) = b.split_once("..").unwrap_or((b, "1"));
                            let step_at = dot + 2 + end.len();
                            if (end.len() == b.len()
                                || [step_at, step_at + 1]
                                    .iter()
                                    .all(|i| self.syntax.binary_search(i).is_ok()))
                                && let Some(values) = numeric_range(a, end, step)?
                            {
                                return Ok(Some((open, at, values)));
                            }
                            // Without MULTIBYTE a longer character is no single one.
                            if (multibyte || s.is_ascii())
                                && let (Ok(lo), Ok(hi)) = (a.parse::<char>(), b.parse::<char>())
                            {
                                let mut values: Vec<_> = (lo.min(hi)..=lo.max(hi))
                                    .map(|c| Field {
                                        // Control characters are the text
                                        // zsh shows for them (MB_NICECHAR).
                                        bytes: match u8::try_from(c) {
                                            Ok(b) if c.is_control() && !(eight_bit && b >= 128) => {
                                                range_byte(b)
                                            }
                                            _ => c.encode_utf8(&mut [0; 4]).as_bytes().into(),
                                        },
                                        keep: true,
                                        syntax: vec![],
                                    })
                                    .collect();
                                if lo > hi {
                                    values.reverse();
                                }
                                return Ok(Some((open, at, values)));
                            }
                        }
                        let bytes = &self.bytes[open + 1..at];
                        if !multibyte
                            && let [a, b'.', b'.', b] = *bytes
                            && [open + 2, open + 3]
                                .iter()
                                .all(|i| self.syntax.binary_search(i).is_ok())
                        {
                            let mut values: Vec<_> = (a.min(b)..=a.max(b))
                                .map(|v| Field::literal(range_byte(v)))
                                .collect();
                            if a > b {
                                values.reverse();
                            }
                            return Ok(Some((open, at, values)));
                        }
                        if ccl && !bytes.is_empty() {
                            let mut chars = std::collections::BTreeSet::new();
                            let mut previous = None;
                            for (i, &b) in bytes.iter().enumerate() {
                                if b == b'-'
                                    && self.syntax.binary_search(&(open + 1 + i)).is_ok()
                                    && let (Some(start), Some(&end)) = (previous, bytes.get(i + 1))
                                    && start <= end
                                {
                                    chars.extend(start..end);
                                    previous = None;
                                } else {
                                    chars.insert(b);
                                    previous = Some(b);
                                }
                            }
                            return Ok(Some((
                                open,
                                at,
                                chars.into_iter().map(|b| Field::literal(vec![b])).collect(),
                            )));
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
        Ok(None)
    }
    fn pattern(&self, filename: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut group_depth = 0usize;
        for (i, &b) in self.bytes.iter().enumerate() {
            let active = self.syntax.binary_search(&i).is_ok();
            if cfg!(windows) && filename {
                // Parenthesized filename patterns match within one component.
                // A literal backslash in a branch cannot delimit a directory.
                match b {
                    b'(' if active => group_depth += 1,
                    b')' if active => group_depth = group_depth.saturating_sub(1),
                    b'\\' if group_depth == 0 && !active => {
                        out.push(b'/');
                        continue;
                    }
                    _ => {}
                }
            }
            if cfg!(windows)
                && filename
                && i == 1
                && b == b':'
                && self.bytes[0].is_ascii_alphabetic()
            {
                out.push(b);
                continue;
            }
            if pattern::META.contains(&b) && !active {
                out.push(b'\\');
            }
            out.push(b);
        }
        out
    }
    pub(super) fn assignment_pattern(&self, extended: bool) -> bool {
        self.bytes != b"[" && glob::magic(&self.pattern(true), extended)
    }
    pub(super) fn rm_star_directory(&self) -> Option<&[u8]> {
        let prefix = self.bytes.strip_suffix(b"*")?;
        if self.syntax.last() != Some(&prefix.len()) {
            return None;
        }
        match prefix {
            b"" | b"/" => Some(prefix),
            b"\\" | [_, b':', b'/' | b'\\'] if cfg!(windows) => Some(prefix),
            [dir @ .., b'/'] => Some(dir),
            [dir @ .., b'\\'] if cfg!(windows) => Some(dir),
            _ => None,
        }
    }
    pub(super) fn filenames(
        self,
        sh: &mut Shell<'_>,
        fds: &Descriptors,
        enabled: bool,
        group: &mut glob::Group,
        out: &mut Vec<Vec<u8>>,
    ) -> Result<()> {
        if enabled
            && self
                .syntax
                .iter()
                .any(|&i| b"*?[(^~#<".contains(&self.bytes[i]))
            && self.bytes != b"["
        {
            let source = self.pattern(true);
            sh.generate(self.bytes, source, group, out, fds)
        } else {
            out.push(self.bytes);
            Ok(())
        }
    }
    fn expand(
        self,
        sh: &mut Shell<'_>,
        out: &mut Vec<Field>,
        used: &mut usize,
        fds: &Descriptors,
        magic_equals: bool,
    ) -> Result<()> {
        if self.syntax.is_empty() {
            if self.keep || !self.bytes.is_empty() {
                out.push(self);
            }
            return Ok(());
        }
        let mut pending = vec![self];
        while let Some(mut field) = pending.pop() {
            if let Some((open, close, values)) = field.alternatives(
                sh.options.contains_id(opt!("braceccl")),
                sh.options.contains_id(opt!("multibyte")),
                sh.options.contains_id(opt!("printeightbit")),
            )? {
                let count = pending.len() + out.len() + values.len();
                let before = field.part(0..open);
                let after = field.part(close + 1..field.bytes.len());
                // Replace this pending field with the complete batch before
                // cloning. Finished fields remain charged across alternatives.
                *used = used
                    .saturating_sub(field.size())
                    .saturating_add(Self::total_size(&values))
                    .saturating_add(
                        before
                            .size()
                            .saturating_add(after.size())
                            .saturating_mul(values.len()),
                    );
                if !Field::fit(count, *used) {
                    return Err(Fault::error("brace expansion too large"));
                }
                for value in values.into_iter().rev() {
                    let mut f = before.clone();
                    f.append(&value);
                    f.append(&after);
                    pending.push(f);
                }
            } else if field.keep || !field.bytes.is_empty() {
                if !sh.options.contains_id(opt!("shfileexpansion")) {
                    field.expand_files(sh, fds, magic_equals, used)?;
                }
                out.push(field);
            }
        }
        Ok(())
    }

    fn expand_files(
        &mut self,
        sh: &mut Shell<'_>,
        fds: &Descriptors,
        magic_equals: bool,
        used: &mut usize,
    ) -> Result<()> {
        let mut start = 0;
        let mut in_assignment = false;
        loop {
            if self.syntax.binary_search(&start).is_ok()
                && let Some(b'~' | b'=') = self.bytes.get(start)
            {
                let tail = &self.bytes[start..];
                let end = file_prefix_end(tail, magic_equals, |offset| {
                    self.syntax.binary_search(&(start + offset)).is_ok()
                });
                if let Some(path) = sh.file_prefix(&tail[..end], fds)? {
                    *used = used.saturating_sub(end).saturating_add(path.len());
                    if !room(*used) {
                        return Err(Fault::error("file expansion too large"));
                    }
                    let syntax_start = self.syntax.partition_point(|&i| i < start);
                    let syntax_end = self.syntax.partition_point(|&i| i < start + end);
                    self.syntax.drain(syntax_start..syntax_end);
                    for offset in &mut self.syntax[syntax_start..] {
                        *offset = *offset - end + path.len();
                    }
                    let path_len = path.len();
                    self.bytes.splice(start..start + end, path);
                    start += path_len;
                }
            }
            let separator = if !magic_equals {
                None
            } else if !in_assignment {
                self.syntax
                    .iter()
                    .copied()
                    .find(|&i| i >= start.max(1) && self.bytes[i] == b'=')
            } else {
                self.bytes[start..]
                    .iter()
                    .position(|&b| b == b':')
                    .map(|i| start + i)
            };
            let Some(separator) = separator else {
                return Ok(());
            };
            in_assignment = true;
            start = separator + 1;
        }
    }
}
// A parenthesis can begin a pattern after the file prefix.
fn file_prefix_end(bytes: &[u8], assignment: bool, active: impl Fn(usize) -> bool) -> usize {
    let tilde = bytes[0] == b'~';
    if tilde
        && let Some(tail) = bytes.strip_prefix(b"~[")
        && let Some(close) = tail.iter().position(|&b| b == b']')
    {
        return close + 3;
    }
    bytes
        .iter()
        .enumerate()
        .skip(1)
        .find(|&(i, &b)| b == b'(' && active(i) || assignment && b == b':' || tilde && b == b'/')
        .map_or(bytes.len(), |(i, _)| i)
}

fn substitution_syntax(value: &[u8], i: usize, sh_glob: bool) -> bool {
    let byte = value[i];
    if sh_glob
        && (b"()|<".contains(&byte)
            || byte == b'\\' && value.get(i + 1).is_some_and(|b| b"()|<".contains(b)))
    {
        return false;
    }
    byte == b'=' || pattern::subst_meta(value, i)
}

#[cfg(test)]
#[test]
fn brace_products_count_repeated_bytes_and_syntax() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    for prefix in ["x".repeat(1 << 20), ".".repeat(1 << 17)] {
        let raw = format!("{prefix}{{1..1100}}");
        assert!(matches!(sh.fields(&raw, &fds, Mode::Argument),
            Err(e) if e.message == "brace expansion too large"));
    }
    assert_eq!(
        sh.expand_words(&["a{1..2}{x,y}"], &fds).unwrap(),
        [b"a1x", b"a1y", b"a2x", b"a2y"]
    );
}

#[cfg(test)]
#[test]
fn array_products_count_repeated_bytes_and_syntax() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.assign("aa", Data::Array(vec![vec![b'x'; 1 << 20]; 2]), false, &fds)
        .unwrap();
    sh.assign("bb", Data::Array(vec![b"y".to_vec(); 512]), false, &fds)
        .unwrap();
    assert!(matches!(sh.fields("${^aa}${^bb}", &fds, Mode::Argument),
        Err(e) if e.message == "array expansion too large"));
    sh.assign("aa", Data::Array(vec![vec![b'*'; 1 << 17]; 2]), false, &fds)
        .unwrap();
    assert!(matches!(sh.fields("${^~aa}${^bb}", &fds, Mode::Argument),
        Err(e) if e.message == "array expansion too large"));
    sh.evaluate(b"aa=(a b); bb=(one two)", "test", &fds)
        .unwrap();
    assert_eq!(
        sh.expand_words(&["${^aa}${^bb}"], &fds).unwrap(),
        [b"aone", b"atwo", b"bone", b"btwo"]
    );
}

fn numeric_range(start: &str, end: &str, step: &str) -> Result<Option<Vec<Field>>> {
    let (Ok(lo), Ok(hi), Ok(stride)) = (
        start.parse::<i64>(),
        end.parse::<i64>(),
        step.parse::<i64>(),
    ) else {
        return Ok(None);
    };
    if stride == 0 {
        return Ok(None);
    }
    let width = [start, end, step]
        .iter()
        .find(|s| s.trim_start_matches('-').starts_with('0'))
        .map_or(0, |s| s.len());
    let steps = lo.abs_diff(hi) / stride.unsigned_abs();
    let count = usize::try_from(steps).unwrap_or(usize::MAX);
    if !Field::fit(count, count.saturating_mul(width.max(1))) {
        return Err(Fault::error("brace expansion too large"));
    }
    let delta = i128::from(stride).abs() * if lo > hi { -1 } else { 1 };
    let values = (0..=steps)
        .map(|i| {
            let index = if stride < 0 { steps - i } else { i };
            let value = i128::from(lo) + i128::from(index) * delta;
            Field::literal(format!("{value:0width$}").into_bytes())
        })
        .collect();
    Ok(Some(values))
}

/// A member of a character range: what nicechar of Src/utils.c gives for it.
fn range_byte(byte: u8) -> Vec<u8> {
    match byte {
        b'\n' => b"\\n".to_vec(),
        b'\t' => b"\\t".to_vec(),
        0x89 | 0x8a => [b"\\M-".to_vec(), range_byte(byte & 127)].concat(),
        _ => visible_byte(byte),
    }
}

#[cfg(test)]
#[test]
fn control_characters_of_a_range_are_visible_text() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    // Recorded with zsh 5.9.3 on Linux, in C.UTF-8.
    for (range, want) in [
        (r"{$'\0'..$'\3'}", "^@ ^A ^B ^C"),
        (r"{$'\3'..$'\1'}", "^C ^B ^A"),
        (r"{$'\10'..$'\15'}", r"^H \t \n ^K ^L ^M"),
        (r"{$'\36'..$'\41'}", "^^ ^_   !"),
        (r"a{$'\1'..$'\2'}b", "a^Ab a^Bb"),
        (r"{$'\u7e'..$'\u80'}", r"~ ^? \M-^@"),
        (r"{$'\u9f'..$'\ua1'}", "\\M-^_ \u{a0} \u{a1}"),
        (r"{$'\ue0'..$'\ue2'}", "à á â"),
        ("{'['..'^'}", r"[ \ ] ^"),
    ] {
        let words = sh.expand_words(&[range], &fds).unwrap();
        assert_eq!(
            String::from_utf8(words.join(&b' ')).unwrap(),
            want,
            "{range}"
        );
    }
}

pub(super) fn visible_byte(byte: u8) -> Vec<u8> {
    let mut out = Vec::new();
    if byte >= 128 {
        out.extend(b"\\M-");
    }
    match byte & 127 {
        0..32 => out.extend([b'^', (byte & 127) + b'@']),
        127 => out.extend(b"^?"),
        c => out.push(c),
    }
    out
}
impl Shell<'_> {
    fn name_len(&self, s: &str) -> usize {
        // SingleByte uses Latin-1 placeholders for arbitrary source bytes.
        let posix = self.options.contains_id(opt!("posixidentifiers"))
            || self.encoding == zeta_lex::SourceEncoding::SingleByte;
        if s.starts_with(['?', '#', '@', '*', '!', '$', '-']) {
            1
        } else if s.starts_with(|c: char| c.is_ascii_digit()) {
            s.bytes().take_while(u8::is_ascii_digit).count()
        } else {
            s.char_indices()
                .take_while(|(_, c)| *c == '_' || c.is_alphanumeric() && (!posix || c.is_ascii()))
                .last()
                .map_or(0, |(i, c)| i + c.len_utf8())
        }
    }
}
pub(super) const DEFAULT_IFS: &[u8] = b" \t\n\0";

pub fn quote_bytes(s: &[u8]) -> Vec<u8> {
    quote_word(s, false)
}

fn needs_backslash(b: u8, initial: bool, extended: bool) -> bool {
    b.is_ascii_whitespace()
        || b"\\\"'`$&|;()<>*?[]{}^#".contains(&b)
        || extended && b == b'~'
        || initial && b"~=".contains(&b)
}

pub(crate) fn minimal_quotes(word: &[u8], extended: bool) -> Vec<u8> {
    if word.is_empty() {
        return b"''".to_vec();
    }
    let mut output = Vec::new();
    for (index, part) in word.split(|b| *b == b'\'').enumerate() {
        if index != 0 {
            output.extend_from_slice(br"\'");
        }
        let quote = part
            .iter()
            .enumerate()
            .any(|(i, &b)| b == 0 || needs_backslash(b, index == 0 && i == 0, extended));
        if quote {
            output.push(b'\'');
        }
        output.extend_from_slice(part);
        if quote {
            output.push(b'\'');
        }
    }
    output
}

// quotedzputs quotes all nonempty runs between apostrophes once the
// word needs quoting. RC_QUOTES instead quotes the word in one piece.
pub(super) fn display_quoted(word: &[u8], extended: bool, rc_quotes: bool) -> Vec<u8> {
    display_quoted_bits(word, extended, rc_quotes, false)
}

/// With PRINT_EIGHT_BIT (`eight_bit`) characters above 127 count as printable.
pub(super) fn display_quoted_bits(
    word: &[u8],
    extended: bool,
    rc_quotes: bool,
    eight_bit: bool,
) -> Vec<u8> {
    if word.is_empty() {
        return b"''".to_vec();
    }
    if word.iter().any(u8::is_ascii_control) || !eight_bit && std::str::from_utf8(word).is_err() {
        return dollar_quote_bits(word, true, eight_bit);
    }
    // hasspecial: SPECCHARS marks = # ^ ~ special anywhere in the word.
    if !word
        .iter()
        .enumerate()
        .any(|(i, &b)| needs_backslash(b, i == 0, extended) || b"=#^~".contains(&b))
    {
        return word.to_vec();
    }
    let mut out = Vec::new();
    if rc_quotes {
        out.push(b'\'');
        for &c in word {
            if c == b'\'' {
                out.push(c);
            }
            out.push(c);
        }
        out.push(b'\'');
    } else {
        for (i, part) in word.split(|&b| b == b'\'').enumerate() {
            if i != 0 {
                out.extend(br"\'");
            }
            if !part.is_empty() {
                out.push(b'\'');
                out.extend(part);
                out.push(b'\'');
            }
        }
    }
    out
}

pub(super) fn quote_parameter(word: &[u8], extended: bool, extra: &str) -> Vec<u8> {
    if word.is_empty() {
        return b"''".to_vec();
    }
    quote_parameter_run(word, extended, true, extra)
}

fn quote_parameter_run(word: &[u8], extended: bool, initial: bool, extra: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in word.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_control() {
                out.extend(dollar_quote(c.encode_utf8(&mut [0; 4]).as_bytes(), false));
            } else {
                if extra.contains(c)
                    || c.is_ascii() && needs_backslash(c as u8, initial && out.is_empty(), extended)
                {
                    out.push(b'\\');
                }
                out.extend(c.encode_utf8(&mut [0; 4]).bytes());
            }
        }
        for b in chunk.invalid() {
            out.extend(format!("$'\\{b:03o}'").bytes());
        }
    }
    out
}

fn quote_word(s: &[u8], extended_glob: bool) -> Vec<u8> {
    if s.is_empty() {
        return b"''".to_vec();
    }
    let mut out = vec![];
    for (i, &b) in s.iter().enumerate() {
        if needs_backslash(b, i == 0, extended_glob) {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

pub(super) fn dollar_quote(s: &[u8], display_control_nul: bool) -> Vec<u8> {
    dollar_quote_bits(s, display_control_nul, false)
}
fn dollar_quote_bits(s: &[u8], display_control_nul: bool, eight_bit: bool) -> Vec<u8> {
    let mut out = b"$'".to_vec();
    for chunk in s.utf8_chunks() {
        let valid = chunk.valid().as_bytes();
        for (i, c) in chunk.valid().char_indices() {
            if !c.is_ascii() {
                let bytes = &valid[i..i + c.len_utf8()];
                if c.is_control() && !eight_bit {
                    // Keep the original encoding so the quoted word round-trips.
                    for b in bytes {
                        out.extend(format!("\\{b:03o}").bytes());
                    }
                } else {
                    out.extend(bytes);
                }
                continue;
            }
            let b = c as u8;
            // q+ uses the quotable control form: BEL is `\C-G`, not `\a`.
            if display_control_nul && b < 32 && b != b'\n' && b != b'\t' {
                out.extend(br"\C-");
                out.push(b + 64);
                continue;
            }
            if display_control_nul && b == 127 {
                out.extend(br"\C-?");
                continue;
            }
            match b {
                7 => out.extend(br"\a"),
                8 => out.extend(br"\b"),
                12 => out.extend(br"\f"),
                11 => out.extend(br"\v"),
                b'\n' => out.extend(b"\\n"),
                b'\t' => out.extend(b"\\t"),
                b'\r' => out.extend(b"\\r"),
                b'\\' | b'\'' => out.extend([b'\\', b]),
                0 if !matches!(valid.get(i + 1), Some(b'0'..=b'7')) => out.extend(br"\0"),
                0..=31 | 127 => out.extend(format!("\\{b:03o}").bytes()),
                _ => out.push(b),
            }
        }
        for &b in chunk.invalid() {
            if eight_bit {
                out.push(b);
            } else {
                out.extend(format!("\\{b:03o}").bytes());
            }
        }
    }
    out.push(b'\'');
    out
}
impl Shell<'_> {
    pub fn expand_words(&mut self, words: &[&str], fds: &Descriptors) -> Result<Vec<Vec<u8>>> {
        let mut fields = vec![];
        for word in words {
            fields.extend(self.fields(word, fds, Mode::Argument)?);
        }
        let mut group = glob::Group::default();
        let mut out = Vec::new();
        for field in fields {
            field.filenames(
                self,
                fds,
                self.options.contains_id(opt!("glob")),
                &mut group,
                &mut out,
            )?;
        }
        group.finish()?;
        Ok(out)
    }
    pub(super) fn condition_operand(&mut self, word: &str, fds: &Descriptors) -> Result<Vec<u8>> {
        // Only an explicit qualifier in the original word requests filename
        // generation. A substitution that produces "(#q)" stays scalar.
        if word.ends_with(')')
            && self.options.contains_id(opt!("extendedglob"))
            && !pattern::disabled(self.disabled.patterns, '#')
            && glob::qualifier_start(
                word.as_bytes(),
                false,
                true,
                self.options.contains_id(opt!("kshglob")),
            )
            .is_some()
        {
            // A failed glob (including NOMATCH) stops expansion even when
            // the condition's exit status would otherwise be ignored.
            let names = self.expand_words(&[word], fds).inspect_err(|error| {
                if !error.fatal && self.jump.is_none() {
                    self.abort_expansion();
                }
            })?;
            return Ok(names.join(self.join_separator().as_slice()));
        }
        self.scalar(word, fds)
    }

    pub fn scalar(&mut self, word: &str, fds: &Descriptors) -> Result<Vec<u8>> {
        self.scalar_in_mode(word, fds, Mode::Scalar)
    }
    pub(super) fn scalar_in_mode(
        &mut self,
        word: &str,
        fds: &Descriptors,
        mode: Mode,
    ) -> Result<Vec<u8>> {
        let mut fields = self.fields(word, fds, mode)?.into_iter();
        let mut value = fields.next().map(|f| f.bytes).unwrap_or_default();
        if !fields.as_slice().is_empty() {
            let sep = if matches!(mode, Mode::Scalar | Mode::QuotedOperand { .. }) {
                self.join_separator()
            } else {
                vec![b' ']
            };
            for field in fields {
                value.extend_from_slice(&sep);
                value.extend(field.bytes);
            }
        }
        Ok(value)
    }
    fn join_separator(&mut self) -> Vec<u8> {
        let mut sep = self.ifs();
        let width = if self.options.contains_id(opt!("multibyte")) {
            sep.utf8_chunks()
                .next()
                .and_then(|chunk| chunk.valid().chars().next())
                .map_or(1, char::len_utf8)
        } else {
            1
        };
        sep.truncate(width);
        sep
    }
    pub fn ifs(&mut self) -> Vec<u8> {
        self.get("IFS")
            .map_or_else(|| DEFAULT_IFS.to_vec(), Data::scalar)
    }
    pub fn split_fields(&mut self, s: &[u8]) -> Vec<Vec<u8>> {
        let multibyte = self.options.contains_id(opt!("multibyte"));
        split_ranges(s, &self.ifs(), &[], false, multibyte)
            .into_iter()
            .map(|r| s[r].to_vec())
            .collect()
    }
    #[cfg(windows)]
    pub(super) fn finish_output_spools(&mut self, start: usize) {
        for spool in self.output_spools.0.split_off(start) {
            let mut child = Shell {
                script: self.script,
                source: self.source,
                line_index: self.line_index,
                first_line: self.first_line,
                parse_options: self.parse_options,
                encoding: self.encoding,
                name: self.name,
                state: ShellState::Owned(spool.state),
                widget_refresh: None,
            };
            child.last = child
                .evaluate_substitution(&spool.code, &spool.input)
                .unwrap_or_else(|e| child.report(e, &spool.input, None));
            child.exit_hooks(&spool.input);
            if let Err(e) = child.close_redirections() {
                child.report(e.into(), &spool.input, None);
            }
        }
    }

    fn substitution_path(&mut self, kind: char, code: &[u8], fds: &Descriptors) -> Result<Vec<u8>> {
        #[cfg(windows)]
        if kind == '>' {
            if self.output_spools.0.len() >= 64 {
                return Err(Fault::error("too many output substitutions"));
            }
            let (reader, path) = temp::named()?.into_parts();
            let mut input = fds.clone();
            input.insert(0, Some(Arc::new(reader)));
            let mut child = self.subshell(false);
            child.eval_context.push("insubst".into());
            let ShellState::Owned(state) = child.state else {
                unreachable!("subshell owns its runtime")
            };
            self.output_spools.0.push(OutputSpool {
                state,
                code: code.to_vec(),
                input,
            });
            let name = word::directory_bytes(&path);
            self.substitution_files.push(Arc::new(path));
            return Ok(name);
        }
        // Windows has no /dev/fd. An embedded shell without a worker
        // cannot launch a pipe producer either. In both cases spool input
        // to a private path with the same command lifetime as =(...).
        let spool_input =
            kind == '<' && (cfg!(windows) || (!self.owns_process && self.worker.is_none()));
        if kind == '=' || spool_input {
            let (file, path) = if kind == '=' {
                let prefix = self.get("TMPPREFIX").map(Data::scalar);
                temp_prefix_file(&self.place(), prefix.as_deref())?
            } else {
                temp::named()?
            }
            .into_parts();
            let mut output = fds.clone();
            output.insert(1, Some(Arc::new(file)));
            let mut child = self.subshell(false);
            child.eval_context.push(if spool_input {
                "outsubst".into()
            } else {
                "equalsubst".into()
            });
            child.contain(&output, |child| {
                child.last = child.evaluate_substitution(code, &output)?;
                child.exit_hooks(&output);
                Ok(child.close_redirections()?)
            })?;
            let name = word::directory_bytes(&path);
            self.substitution_files.push(Arc::new(path));
            return Ok(name);
        }
        #[cfg(unix)]
        if kind == '<' {
            let read = self.substitution_reader(code, fds)?;
            return self.substitution_pipe_path(&read, fds);
        }
        #[cfg(unix)]
        if kind == '>' {
            let (writer, input) = output_pipe(fds)?;
            let group = self.options.contains_id(opt!("monitor"));
            self.eval_context.push("insubst".into());
            let result = self.launch_substitution(code, writer, input, group);
            self.eval_context.pop();
            let (child, writer) = result?;
            self.output_child(child);
            return self.substitution_pipe_path(&writer, fds);
        }
        Err(Fault::unsupported(format!(
            "{kind}(...) process substitution on {}",
            std::env::consts::OS
        )))
    }

    fn capture(&mut self, code: &[u8], fds: &Descriptors) -> Result<Vec<u8>> {
        // The child would report what was forgotten here once more.
        self.math_notices(fds);
        let mut cloned = fds.clone();
        // Nested substitutions can run out of descriptors and threads.
        let output = Capture::start(&mut cloned, MEMORY)
            .map_err(|error| Fault::too_deep(system_text(&error)))?;
        let mut child = self.subshell(false);
        child.eval_context.push("cmdsubst".into());
        let input_only = if code.trim_ascii_start().starts_with(b"<") {
            let source = zeta_parse::decode_source(code);
            zeta_parse::parse_with(&source, self.parser_options()).ok().is_some_and(|script| {
                matches!(script.list.as_slice(), [item] if item.rest.is_empty() && item.end == Terminator::Sync && item.first.prefix.is_none() &&
                    matches!(item.first.commands.as_slice(), [cmd] if matches!(&cmd.form, Form::Simple(parts) if parts.is_empty())
                        && matches!(cmd.redirections.as_slice(), [r] if r.operator == "<" && r.fd.is_none())))
            })
        } else {
            false
        };
        if input_only {
            // The file-read form of command substitution bypasses NULLCMD and READNULLCMD.
            for name in ["NULLCMD", "READNULLCMD"] {
                child.variables.remove(name);
                child.environment.remove(name);
            }
            child.options.remove_id(opt!("cshnullcmd"));
        }
        child.helpers += 1;
        child.contain(&cloned, |child| {
            child.last = child.evaluate_substitution(code, &cloned)?;
            child.exit_hooks(&cloned);
            Ok(child.close_redirections()?)
        })?;
        let status = child.last;
        self.substitution_status = Some(status);
        let too_deep = child.jump == Some(Jump::TooDeep);
        drop(child);
        drop(cloned);
        let mut bytes = output.finish()?;
        if too_deep {
            // It has reported this. Its output is no value to go on with.
            return Err(Fault::too_deep(""));
        }
        while bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        Ok(bytes)
    }
    pub(super) fn fields(
        &mut self,
        raw: &str,
        fds: &Descriptors,
        mode: Mode,
    ) -> Result<Vec<Field>> {
        if matches!(mode, Mode::Argument | Mode::Scalar)
            && !raw.is_empty()
            && pattern::plain(raw.as_bytes())
        {
            return Ok(vec![Field::literal(raw.as_bytes().to_vec())]);
        }
        self.nested_expansion(|shell| shell.expand_inner(raw, fds, mode))
    }
    fn file_prefix(&mut self, prefix: &[u8], fds: &Descriptors) -> Result<Option<Vec<u8>>> {
        let nomatch = self.options.contains_id(opt!("nomatch"));
        let name = &prefix[1..];
        if prefix[0] == b'=' {
            if name.is_empty() || !self.options.contains_id(opt!("equals")) {
                return Ok(None);
            }
            let name = word::native(name)?;
            if let Some(path) = self.find_command(name, false) {
                return Ok(Some(word::directory_bytes(&path)));
            }
            if nomatch {
                return Err(Fault::error(format!(
                    "{} not found",
                    name.to_string_lossy()
                )));
            }
            return Ok(None);
        }
        if name.starts_with(b"=") {
            return Ok(None);
        }
        let dynamic = name.strip_prefix(b"[").and_then(|s| s.strip_suffix(b"]"));
        let home = if let Some(name) = dynamic {
            self.directory_hook(b"n", name, fds)
                .and_then(|reply| reply.into_iter().next())
                .map(Data::Scalar)
        } else {
            match name {
                b"" => self.get("HOME"),
                b"+" => self.get("PWD"),
                b"-" => self.get("OLDPWD"),
                _ => self.named_directory(name).map(Data::Scalar),
            }
        };
        if nomatch && home.is_none() {
            let name = String::from_utf8_lossy(name);
            return Err(Fault::error(if dynamic.is_some() {
                format!("no directory expansion: ~{name}")
            } else {
                format!("no such user or named directory: {name}")
            }));
        }
        Ok(home.map(|data| data.scalar()))
    }

    fn early_file_expansion(
        &mut self,
        raw: &str,
        magic_equals: bool,
        fds: &Descriptors,
    ) -> Result<Option<String>> {
        let mut rewritten = String::new();
        let mut copied = 0;
        let mut start = 0;
        let mut in_assignment = false;
        let bytes = raw.as_bytes();
        while start < raw.len() {
            if matches!(bytes[start], b'~' | b'=')
                && (start == 0 || in_assignment && matches!(bytes[start - 1], b'=' | b':'))
            {
                let tail = &raw[start..];
                let end = file_prefix_end(tail.as_bytes(), magic_equals, |_| true);
                let prefix = &tail[..end];
                // A tilde name must already be complete in the source word.
                let complete = !prefix.starts_with('~')
                    || prefix.starts_with("~[") && prefix.ends_with(']')
                    || prefix[1..]
                        .chars()
                        .all(|c| c.is_alphanumeric() || "_+.-".contains(c));
                if complete
                    && let Some(path) =
                        self.file_prefix(&word::bytes(prefix, self.encoding), fds)?
                {
                    rewritten.push_str(&raw[copied..start]);
                    // Protect the replacement from the word scanner, including
                    // spaces and shell syntax in a HOME or a command path.
                    let quoted = dollar_quote(&path, false);
                    rewritten.push_str(std::str::from_utf8(&quoted).expect("quoted path is UTF-8"));
                    copied = start + end;
                    start = copied;
                    if !room(rewritten.len()) {
                        return Err(Fault::error("file expansion too large"));
                    }
                    continue;
                }
            }
            if !magic_equals {
                break;
            }
            in_assignment |= start > 0 && bytes[start] == b'=';
            let tail = &raw[start..];
            let first = tail.chars().next().unwrap();
            let len = if matches!(first, '\'' | '"' | '`' | '$' | '\\') {
                zeta_parse::word_part_end(tail, self.encoding)
                    .map_err(|e| Fault::error(e.message))?
            } else if matches!(first, '<' | '>' | '=') && tail[1..].starts_with('(') {
                1 + zeta_parse::command_sub_end(&tail[2..], self.encoding)
                    .map_err(|e| Fault::error(e.message))?
            } else {
                first.len_utf8()
            };
            start += len;
        }
        if copied == 0 {
            return Ok(None);
        }
        rewritten.push_str(&raw[copied..]);
        Ok(Some(rewritten))
    }

    fn expand_inner(&mut self, raw: &str, fds: &Descriptors, mode: Mode) -> Result<Vec<Field>> {
        let skip_files = matches!(
            mode,
            Mode::Pattern
                | Mode::ParameterPattern
                | Mode::Prompt
                | Mode::HereDoc
                | Mode::Arithmetic
                | Mode::EvalArgument
                | Mode::EvalOperand
                | Mode::QuotedModifier
                | Mode::QuotedOperand { .. }
        );
        let magic_equals =
            mode == Mode::Argument && self.options.contains_id(opt!("magicequalsubst"));
        let early = if !skip_files
            && self.options.contains_id(opt!("shfileexpansion"))
            && (raw.starts_with(['~', '=']) || magic_equals && raw.contains('='))
        {
            self.early_file_expansion(raw, magic_equals, fds)?
        } else {
            None
        };
        let (fields, _) = self.word_fields(early.as_deref().unwrap_or(raw), fds, mode)?;
        if skip_files {
            return Ok(fields);
        }
        let mut out = vec![];
        let mut used = Field::total_size(&fields);
        for field in fields {
            if mode == Mode::SplitOperand && field.bytes.is_empty() {
                // Keep an edge split until the surrounding word has attached
                // its prefix and suffix. Unattached empty fields then vanish.
                out.push(field);
            } else {
                field.expand(self, &mut out, &mut used, fds, magic_equals)?;
            }
        }
        Ok(out)
    }

    pub(super) fn ascii_locale(&mut self) -> bool {
        matches!(
            ["LC_ALL", "LC_CTYPE", "LANG"]
                .into_iter()
                .filter_map(|name| self.get(name).map(Data::scalar))
                .find(|s| !s.is_empty())
                .as_deref(),
            Some(b"C" | b"POSIX")
        )
    }

    fn word_fields(
        &mut self,
        raw: &str,
        fds: &Descriptors,
        mode: Mode,
    ) -> Result<(Vec<Field>, usize)> {
        let split_ifs = (mode == Mode::SplitOperand).then(|| {
            let ifs = self.ifs();
            zeta_parse::decode_source(&ifs).to_string()
        });
        let single = !matches!(mode, Mode::Argument | Mode::SplitOperand);
        let magic_equals =
            mode == Mode::Argument && self.options.contains_id(opt!("magicequalsubst"));
        let ksh_assignment = magic_equals && self.options.contains_id(opt!("kshtypeset"));
        let sh_glob = self.options.contains_id(opt!("shglob"));
        let mut assignment_value = false;
        let mut pattern_depth = 0usize;
        #[cfg(windows)]
        let native_path = mode == Mode::Argument
            && raw.split_once('\\').is_some_and(|(prefix, tail)| {
                // A drive root or a directory followed by a wildcard identifies a
                // native pathname. A leading backslash can still quote a shell '*'.
                prefix.len() == 2
                    && prefix.ends_with(':')
                    && prefix.as_bytes()[0].is_ascii_alphabetic()
                    || !prefix.is_empty()
                        && !prefix.ends_with('/')
                        && prefix != "."
                        && !prefix.contains(|c: char| c.is_whitespace() || "'\"`$".contains(c))
                        && tail.contains(['*', '?', '['])
                        && (prefix.contains(['*', '?', '[']) || self.locate(prefix).is_dir())
            });
        let mut fields = vec![Field::default()];
        // An ordinary array splits the word. Only fields before that split
        // participate in a Cartesian product with an array to their left.
        let mut first_split = None;
        // The word of a quoted expansion, and whether an escaped double quote
        // is one there.
        let operand = match mode {
            Mode::QuotedOperand { here } => Some(!here),
            Mode::EvalOperand => Some(false),
            Mode::QuotedModifier => Some(true),
            _ => None,
        };
        let mut grouped = false;
        let evaluated = matches!(mode, Mode::EvalArgument | Mode::EvalOperand);
        let literal_quotes = operand.is_some()
            || matches!(
                mode,
                Mode::Prompt | Mode::HereDoc | Mode::Arithmetic | Mode::EvalArgument
            );
        let mut quote = literal_quotes.then_some('"');
        let mut i = 0;
        while i < raw.len() {
            // Only split operands give letters and underscores a syntactic role (via IFS).
            if split_ifs.is_none()
                && (raw.as_bytes()[i].is_ascii_alphanumeric() || raw.as_bytes()[i] == b'_')
            {
                let start = i;
                i += 1;
                while i < raw.len()
                    && (raw.as_bytes()[i].is_ascii_alphanumeric() || raw.as_bytes()[i] == b'_')
                {
                    i += 1;
                }
                fields
                    .last_mut()
                    .unwrap()
                    .bytes
                    .extend_from_slice(&raw.as_bytes()[start..i]);
                continue;
            }
            let c = raw[i..].chars().next().unwrap();
            i += c.len_utf8();
            let tail = &raw[i..];
            let first_field = fields.len() == 1;
            let field = fields.last_mut().unwrap();
            if operand.is_some() && c == '"' {
                grouped = !grouped;
                field.keep |= grouped && tail.starts_with('"');
                continue;
            }
            if !literal_quotes && quote == Some(c) {
                if c == '\'' && tail.starts_with('\'') && self.parse_options.rc_quotes {
                    field.bytes.push(b'\'');
                    i += 1;
                    continue;
                }
                quote = None;
                continue;
            }
            if quote == Some('\'') {
                if self.parse_options.csh_junkie_quotes && c == '\\' && tail.starts_with('\n') {
                    field.bytes.push(b'\n');
                    i += 1;
                    continue;
                }
                word::push(&mut field.bytes, c, self.encoding);
                continue;
            }
            if quote.is_none() && matches!(c, '"' | '\'') {
                quote = Some(c);
                if tail.starts_with(c) {
                    field.keep = true;
                }
                continue;
            }
            #[cfg(windows)]
            if native_path && quote.is_none() && c == '\\' && !tail.starts_with(['\\', '`']) {
                field.bytes.push(b'\\');
                continue;
            }
            if c == '\\'
                && (quote.is_none()
                    || tail.starts_with(['$', '`', '\\', '\n'])
                    || match operand {
                        Some(_) if mode == Mode::QuotedModifier => true,
                        Some(_) if grouped => tail.starts_with('"'),
                        Some(escaped_quote) => {
                            tail.starts_with('}') || escaped_quote && tail.starts_with('"')
                        }
                        None => {
                            !matches!(mode, Mode::HereDoc | Mode::Arithmetic | Mode::EvalArgument)
                                && tail.starts_with('"')
                        }
                    })
            {
                if let Some(n) = tail.chars().next() {
                    i += n.len_utf8();
                    if n != '\n' {
                        word::push(&mut field.bytes, n, self.encoding);
                    }
                } else {
                    field.keep = true;
                }
                continue;
            }
            if c == '#'
                && mode == Mode::Arithmetic
                && let Some(key) = tail.strip_prefix("#\\")
            {
                let (number, used) = zeta_lex::heredoc::escaped_character(key, self.encoding)
                    .ok_or_else(|| Fault::error("bad math expression: bad character after ##"))?;
                field.bytes.extend(number.to_string().bytes());
                i += 2 + used;
                continue;
            }
            if c == '$' && quote.is_none() && tail.starts_with('\'') {
                let mut it = tail[1..].char_indices();
                while let Some((j, n)) = it.next() {
                    if n == '\\' {
                        it.next();
                    } else if n == '\'' {
                        let text = &tail[1..j + 1];
                        let ascii = text.contains(['u', 'U']) && self.ascii_locale();
                        let (mut bytes, substituted) =
                            zeta_lex::heredoc::dollar_quoted_in_locale(text, self.encoding, ascii);
                        if substituted {
                            return Err(Fault::error("character not in range"));
                        }
                        if self.options.contains_id(opt!("posixstrings"))
                            && let Some(end) = bytes.iter().position(|&b| b == 0)
                        {
                            bytes.truncate(end);
                        }
                        field.bytes.extend(bytes);
                        i += j + 2;
                        field.keep = true;
                        break;
                    }
                }
                continue;
            }
            if c == '$' && tail.starts_with('[') {
                // Let the arithmetic lexer skip nested subscripts and substitutions.
                let part = &raw[i - 1..];
                let end = zeta_parse::word_part_end(part, self.encoding)
                    .map_err(|e| Fault::error(e.message))?;
                let text = self.math_text(&part[2..end - 1], fds)?;
                field.bytes.extend(text.bytes());
                i += end - 1;
                continue;
            }
            // The lexer retains the source spelling. A continuation between
            // an unquoted dollar and '(' belongs to the substitution opener.
            let mut tail = tail;
            if c == '$' && quote.is_none() {
                let joined = tail.trim_start_matches("\\\n");
                if joined.starts_with('(') {
                    i += tail.len() - joined.len();
                    tail = joined;
                }
            }
            let quoted = (quote.is_some() || single || assignment_value) && (!evaluated || grouped);
            let keep_empty = quoted;
            // Which words of a parameter stay when they are empty.
            let mut keeps: Option<Vec<bool>> = None;
            let mut cross = false;
            let mut glob_subst = matches!(c, '$' | '`')
                && quote.is_none()
                && self.options.contains_id(opt!("globsubst"));
            if c == '$'
                && !glob_subst
                && (quoted || mode != Mode::SplitOperand)
                && let Some((read, length)) =
                    self.read_own(tail, quoted, mode == Mode::Argument && !assignment_value)
            {
                i += length;
                match read {
                    own::Read::Text(text) => {
                        field.bytes.extend_from_slice(text);
                        field.keep |= quoted;
                    }
                    own::Read::Count(n) => {
                        field.bytes.extend(n.to_string().bytes());
                        field.keep |= quoted;
                    }
                    // An unquoted empty element still ends the word that it
                    // stands in. Alone it is no word, like any empty field
                    // that nothing keeps.
                    own::Read::Words(values) => {
                        let mut words = values.iter();
                        if let Some(first) = words.next() {
                            field.bytes.extend_from_slice(first);
                            field.keep |= quoted;
                        }
                        let next = fields.len();
                        fields.extend(words.map(|word| Field {
                            bytes: word.clone(),
                            syntax: vec![],
                            keep: quoted,
                        }));
                        if fields.len() > next {
                            first_split.get_or_insert(next);
                        }
                    }
                }
                continue;
            }
            // `${name:t}` and the like, and `${(qq)name}`: a part of the
            // value or the value between quotes, made behind the word.
            if c == '$'
                && tail.starts_with('{')
                && !glob_subst
                && (quoted || mode != Mode::SplitOperand)
                && let Some(length) = self.read_changed(tail, quoted, &mut field.bytes)
            {
                i += length;
                field.keep |= quoted;
                continue;
            }
            let mut values = if c == '$' && tail.starts_with('(') || c == '`' {
                let content = if c == '`' {
                    let mut code = String::new();
                    let mut it = tail.char_indices().peekable();
                    while let Some((j, n)) = it.next() {
                        if n == '`' {
                            i += j + 1;
                            break;
                        }
                        if n == '\\' && it.peek().is_some_and(|(_, n)| "\\$`".contains(*n)) {
                            code.push(it.next().unwrap().1);
                        } else {
                            code.push(n);
                        }
                    }
                    self.capture(&word::bytes(&code, self.encoding), fds)?
                } else {
                    let inner = tail[1..].trim_start_matches("\\\n");
                    if inner.starts_with('(')
                        && let Ok(end) = balanced(inner, '(', ')')
                        && inner[end..].starts_with(')')
                    {
                        let n = tail.len() - inner.len() + end + 1;
                        i += n;
                        let text = self.math_text(&inner[1..end - 1], fds)?;
                        field.bytes.extend(text.bytes());
                        continue;
                    }
                    let n = zeta_parse::command_sub_end(&tail[1..], self.encoding)
                        .map_err(|e| Fault::error(e.message))?;
                    i += 1 + n;
                    self.capture(&word::bytes(&tail[1..n], self.encoding), fds)?
                };
                if quoted {
                    vec![content]
                } else {
                    self.split_fields(&content)
                }
            } else if c == '$'
                && (tail.starts_with('{')
                    || tail.starts_with(['~', '^', '='])
                    || self.name_len(tail) > 0
                    || tail.starts_with('+'))
            {
                let braced = tail.starts_with('{');
                let mut leftover = "";
                let (expr, n) = if braced {
                    let n = if quote.is_some() {
                        quoted_expansion_end(&raw[i - 1..], self.encoding)?
                    } else {
                        balanced(tail, '{', '}')?
                    };
                    (&tail[1..n - 1], n)
                } else {
                    let prefix = tail
                        .bytes()
                        .take_while(|c| matches!(c, b'~' | b'^' | b'='))
                        .count()
                        + usize::from(
                            (tail.starts_with('#')
                                && !self.options.contains_id(opt!("posixidentifiers"))
                                || tail.starts_with('+'))
                                && self.name_len(&tail[1..]) > 0,
                        );
                    let mut n = prefix + self.name_len(&tail[prefix..]);
                    if !self.options.contains_id(opt!("ksharrays")) {
                        // A positional parameter has no subscript.
                        if tail[n..].starts_with('[')
                            && !tail[prefix..].starts_with(|c: char| c.is_ascii_digit())
                        {
                            let end = n + subscript_end(&tail[n..], self.encoding)?;
                            if self.leaves_subscript(
                                &tail[prefix..n],
                                &tail[n + 1..end - 1],
                                fds,
                            )? {
                                leftover = &tail[n..end];
                            } else {
                                n = end;
                            }
                        }
                        // Unbraced $name:t is a history modifier. KSHARRAYS keeps
                        // the colon for ${name:offset}, which is in-brace only.
                        if leftover.is_empty() {
                            n += unbraced_modifiers(&tail[n..]);
                        }
                    }
                    (&tail[..n], n)
                };
                i += n + leftover.len();
                let leading = first_field && field.bytes.is_empty() && !field.keep;
                let mut syntax = ParameterSyntax {
                    evaluated: evaluated && !grouped,
                    leading,
                    cross: self.options.contains_id(opt!("rcexpandparam")),
                    ..Default::default()
                };
                let nested_mode = if assignment_value {
                    Mode::Scalar
                } else if mode == Mode::SplitOperand || evaluated {
                    Mode::Argument
                } else if grouped {
                    Mode::QuotedOperand { here: false }
                } else {
                    mode
                };
                let value = self.parameter(
                    expr,
                    quote.is_some() && (!evaluated || grouped),
                    nested_mode,
                    fds,
                    &mut syntax,
                    if braced { &tail[n..] } else { "" },
                )?;
                if let Some(enabled) = syntax.glob {
                    glob_subst = enabled && quote.is_none();
                }
                cross = mode == Mode::Argument
                    && syntax.cross
                    && matches!(value, Data::Array(_) | Data::Association(_));
                if syntax.glob != Some(true)
                    && !cross
                    && let Some(parts) = syntax.operand
                {
                    let mut parts = parts.into_iter();
                    if let Some(first) = parts.next() {
                        field.append(&first);
                        field.keep |= first.keep || quoted;
                        if parts.len() > 0 {
                            first_split.get_or_insert(fields.len());
                            fields.extend(parts);
                        }
                    }
                    continue;
                }
                if !glob_subst && !cross && mode != Mode::SplitOperand {
                    field.syntax.extend(
                        syntax
                            .join_offsets
                            .into_iter()
                            .map(|i| field.bytes.len() + i),
                    );
                }
                let count = if matches!(value, Data::Array(_)) {
                    2
                } else {
                    1
                };
                let mut words = value.fields();
                keeps = Some(syntax.keeps.unwrap_or_else(|| vec![quoted; words.len()]));
                // The quotes hold a word at either end of an array.
                if count == 2
                    && quote.is_some()
                    && words.len() > 1
                    && let Some(keeps) = &mut keeps
                    && let [first, .., last] = keeps.as_mut_slice()
                {
                    (*first, *last) = (true, true);
                }
                if !leftover.is_empty() {
                    let text = word::bytes(leftover, self.encoding);
                    if words.is_empty() {
                        words.push(Vec::new());
                    }
                    let first = if cross { 0 } else { words.len() - 1 };
                    for word in &mut words[first..] {
                        word.extend_from_slice(&text);
                    }
                }
                if mode == Mode::SplitOperand && quote.is_none() {
                    words.iter().flat_map(|s| self.split_fields(s)).collect()
                } else {
                    words
                }
            } else {
                if c == '<'
                    && quote.is_none()
                    && let Some(len) = zeta_lex::numeric_glob_len(&raw.as_bytes()[i - 1..])
                {
                    let range = &raw.as_bytes()[i - 1..i - 1 + len];
                    field.syntax.extend(
                        range
                            .iter()
                            .enumerate()
                            .filter(|(_, b)| pattern::META.contains(b))
                            .map(|(offset, _)| field.bytes.len() + offset),
                    );
                    field.bytes.extend_from_slice(range);
                    i += len - 1;
                    continue;
                }
                if quote.is_none()
                    && (matches!(c, '<' | '>') || c == '=' && i == 1)
                    && !matches!(mode, Mode::Pattern | Mode::ParameterPattern)
                    && tail.starts_with('(')
                {
                    // exec.c parsecmd: a body that never closes, as inside
                    // ${..:-=(..}, is reported as an unterminated opener.
                    let n = zeta_parse::command_sub_end(&tail[1..], self.encoding).map_err(
                        |e| match e.is_nesting_limit() {
                            true => Fault::error(e.message),
                            false => Fault::error(format!("unterminated `{c}(...)'")),
                        },
                    )?;
                    let code = word::bytes(&tail[1..n], self.encoding);
                    field.bytes.extend(self.substitution_path(c, &code, fds)?);
                    i += n + 1;
                    continue;
                }
                if quote.is_none() && split_ifs.as_ref().is_some_and(|s| s.contains(c)) {
                    if !c.is_whitespace()
                        || !field.bytes.is_empty()
                        || field.keep
                        || first_split.is_none()
                    {
                        field.keep |= !c.is_whitespace();
                        first_split.get_or_insert(fields.len());
                        fields.push(Field::default());
                    }
                    continue;
                }
                if quote.is_none() && c == '=' && i > 1 && ksh_assignment {
                    assignment_value = true;
                }
                // In a parameter operator a literal pipe only separates
                // alternatives inside parentheses. Mark this at the source:
                // an active pattern supplied by $~name has its own syntax.
                if mode == Mode::ParameterPattern && quote.is_none() {
                    match c {
                        '(' => pattern_depth += 1,
                        ')' => pattern_depth = pattern_depth.saturating_sub(1),
                        '|' if pattern_depth == 0 => {
                            field.bytes.push(b'|');
                            continue;
                        }
                        _ => {}
                    }
                }
                if quote.is_none()
                    && (c == '~'
                        || c == '='
                            && (magic_equals
                                || field.bytes.is_empty()
                                    && self.options.contains_id(opt!("equals")))
                        || matches!(
                            mode,
                            Mode::Pattern
                                | Mode::ParameterPattern
                                | Mode::Argument
                                | Mode::SplitOperand
                                | Mode::ParameterOperand
                                | Mode::GlobAssignment
                        ) && c.is_ascii()
                            && pattern::META.contains(&(c as u8))
                        || !single
                            && ("{,}.".contains(c)
                                || c == '-' && self.options.contains_id(opt!("braceccl")))
                            && !self.options.contains_id(opt!("ignorebraces")))
                {
                    field.syntax.push(field.bytes.len());
                }
                word::push(&mut field.bytes, c, self.encoding);
                continue;
            };
            if !keep_empty && !cross && keeps.is_none() {
                values.retain(|s| !s.is_empty());
            }
            if cross {
                let prefix = fields.pop().unwrap();
                let quoted_tail;
                let tail = if quote == Some('"') {
                    quoted_tail = format!("\"{}", &raw[i..]);
                    &quoted_tail
                } else {
                    &raw[i..]
                };
                let (mut tails, attached) =
                    self.nested_expansion(|shell| shell.word_fields(tail, fds, mode))?;
                let rest = tails.split_off(attached);
                let count = values.len().saturating_mul(tails.len());
                let total = count
                    .saturating_add(rest.len())
                    .saturating_add(fields.len());
                // Each prefix and value occurs once per attached tail. An
                // active glob byte also allocates an offset in Field::syntax.
                let mut size = Field::total_size(&fields)
                    .saturating_add(Field::total_size(&rest))
                    .saturating_add(prefix.size().saturating_mul(count))
                    .saturating_add(Field::total_size(&tails).saturating_mul(values.len()));
                for value in &values {
                    let offsets = if glob_subst {
                        (0..value.len())
                            .filter(|&i| substitution_syntax(value, i, sh_glob))
                            .count()
                    } else {
                        0
                    };
                    let item = value
                        .len()
                        .saturating_add(offsets.saturating_mul(size_of::<usize>()));
                    size = size.saturating_add(item.saturating_mul(tails.len()));
                }
                if !Field::fit(total, size) {
                    return Err(Fault::error("array expansion too large"));
                }
                if tails.is_empty() {
                    values.clear();
                }
                for value in values {
                    let mut item = prefix.clone();
                    if glob_subst {
                        item.syntax.extend(
                            value
                                .iter()
                                .enumerate()
                                .filter(|&(i, _)| substitution_syntax(&value, i, sh_glob))
                                .map(|(i, _)| item.bytes.len() + i),
                        );
                    }
                    item.bytes.extend(value);
                    for tail in &tails {
                        let mut combined = item.clone();
                        combined.append(tail);
                        combined.keep |= tail.keep;
                        fields.push(combined);
                    }
                }
                let split = first_split.unwrap_or(fields.len()).min(fields.len());
                fields.extend(rest);
                return Ok((fields, split));
            }
            if let Some((first, rest)) = values.split_first() {
                if glob_subst {
                    field.syntax.extend(
                        first
                            .iter()
                            .enumerate()
                            .filter(|&(i, _)| substitution_syntax(first, i, sh_glob))
                            .map(|(i, _)| i + field.bytes.len()),
                    );
                }
                field.bytes.extend(first);
                let keep = |at: usize| {
                    keeps
                        .as_ref()
                        .map_or(keep_empty, |keeps| keeps.get(at) == Some(&true))
                };
                field.keep |= keep(0);
                if !rest.is_empty() {
                    first_split.get_or_insert(fields.len());
                }
                for (at, v) in rest.iter().enumerate() {
                    fields.push(Field {
                        bytes: v.clone(),
                        syntax: if glob_subst {
                            v.iter()
                                .enumerate()
                                .filter(|&(i, _)| substitution_syntax(v, i, sh_glob))
                                .map(|(i, _)| i)
                                .collect()
                        } else {
                            vec![]
                        },
                        keep: keep(at + 1),
                    });
                }
            }
        }
        let split = first_split.unwrap_or(fields.len());
        Ok((fields, split))
    }
}

impl Shell<'_> {
    pub fn pattern_argument(&mut self, raw: &str, fds: &Descriptors) -> Result<Vec<u8>> {
        self.pattern_in_mode(raw, fds, Mode::Pattern)
    }

    fn pattern_in_mode(&mut self, raw: &str, fds: &Descriptors, mode: Mode) -> Result<Vec<u8>> {
        if raw.contains(['\'', '"']) && !self.whole_words(raw) {
            // A quote without its partner, as in "${x#*'}": nothing is
            // expanded and only the pattern characters keep their meaning.
            let mut pattern = Vec::new();
            for c in raw.chars() {
                if matches!(c, '\'' | '"' | '$' | '`') && pattern.last() != Some(&b'\\') {
                    pattern.push(b'\\');
                }
                word::push(&mut pattern, c, self.encoding);
            }
            return Ok(pattern);
        }
        let closed = (mode == Mode::ParameterPattern)
            .then(|| self.literal_closing_parentheses(raw))
            .flatten();
        Ok(self
            .fields(closed.as_deref().unwrap_or(raw), fds, mode)?
            .iter()
            .map(|f| f.pattern(false))
            .collect::<Vec<_>>()
            .join(&b' '))
    }

    /// `)` without its `(` is an ordinary character in the pattern of
    /// `${name#pattern}`, unless it comes from a parameter.
    fn literal_closing_parentheses(&self, raw: &str) -> Option<String> {
        let mut open = 0;
        let lone = raw.bytes().any(|byte| {
            open += i32::from(byte == b'(') - i32::from(byte == b')');
            open < 0 || matches!(byte, b'\\' | b'\'' | b'"')
        });
        if !lone || !raw.contains(')') {
            return None;
        }
        let mut text = String::with_capacity(raw.len() + 1);
        let mut open = 0usize;
        let mut rest = raw;
        while !rest.is_empty() {
            let end = zeta_parse::word_part_end(rest, self.encoding).unwrap_or(rest.len());
            let (part, after) = rest.split_at(end);
            match part {
                "(" => open += 1,
                ")" if open == 0 => text.push('\\'),
                ")" => open -= 1,
                _ => {}
            }
            text.push_str(part);
            rest = after;
        }
        Some(text)
    }

    /// Whether every quote and substitution of the text is closed.
    fn whole_words(&self, mut text: &str) -> bool {
        while !text.is_empty() {
            match zeta_parse::word_part_end(text, self.encoding) {
                Ok(end) => text = &text[end..],
                Err(_) => return false,
            }
        }
        true
    }

    pub(super) fn parameter_pattern<'s>(
        &mut self,
        raw: &'s str,
        fds: &Descriptors,
        mode: PatternUse,
    ) -> Result<(Vec<u8>, &'s str)> {
        let PatternUse::Replacement { quoted } = mode else {
            return Ok((
                if mode == PatternUse::Word {
                    self.pattern_in_mode(raw, fds, Mode::ParameterPattern)?
                } else {
                    self.subscript_pattern(raw, fds)?
                },
                "",
            ));
        };
        let mut end = 0;
        while end < raw.len() {
            let tail = &raw[end..];
            if tail.starts_with('/') {
                break;
            }
            if let Some(after) = tail.strip_prefix('$') {
                let name = self.name_len(after);
                if name > 0 && after[name..].starts_with('[') {
                    end += 1 + name + subscript_end(&after[name..], self.encoding)?;
                    continue;
                }
            }
            if quoted && tail.starts_with('\'') {
                end += 1;
                continue;
            }
            end += zeta_parse::word_part_end(tail, self.encoding)
                .map_err(|e| Fault::error(e.message))?;
        }
        let pattern = self.pattern_in_mode(&raw[..end], fds, Mode::ParameterPattern)?;
        Ok((pattern, raw[end..].strip_prefix('/').unwrap_or("")))
    }

    /// The pattern of a subscript that searches. It is expanded like text in
    /// double quotes and its quotes are ordinary characters. A backslash
    /// protects only what a pattern could give a meaning.
    fn subscript_pattern(&mut self, raw: &str, fds: &Descriptors) -> Result<Vec<u8>> {
        let text = self.scalar_in_mode(raw, fds, Mode::HereDoc)?;
        let mut out = Vec::with_capacity(text.len());
        let mut bytes = text.into_iter().peekable();
        while let Some(byte) = bytes.next() {
            if byte == b'\\' {
                out.push(b'\\');
                match bytes.next_if(|b| br"\<>()|^#~[]*?=-!".contains(b)) {
                    Some(next) => out.push(next),
                    None => out.push(b'\\'),
                }
            } else {
                out.push(byte);
            }
        }
        Ok(out)
    }

    /// The key of a subscript in double quotes without the backslashes in
    /// front of its double quotes.
    fn unescaped_quotes(&self, sub: &str) -> Result<String> {
        let mut out = String::new();
        let mut i = 0;
        while let Some(c) = sub[i..].chars().next() {
            let start = i;
            i += match c {
                '\\' if sub[i + 1..].starts_with('"') => {
                    out.push('"');
                    i += 2;
                    continue;
                }
                '\\' => 1 + sub[i + 1..].chars().next().map_or(0, char::len_utf8),
                '$' if sub[i + 1..].starts_with('(') => {
                    zeta_parse::word_part_end(&sub[i..], self.encoding)
                        .map_err(|e| Fault::error(e.message))?
                }
                c => c.len_utf8(),
            };
            out.push_str(&sub[start..i]);
        }
        Ok(out)
    }

    fn nofork(&mut self, expr: &str, quoted: bool, mode: Mode, fds: &Descriptors) -> Result<Data> {
        let split =
            !quoted && mode == Mode::Argument && self.options.contains_id(opt!("shwordsplit"));
        let trim_all = self.emulation != "zsh";
        let capture = expr.starts_with(char::is_whitespace);
        let (parameter, code) = if expr.starts_with('{') {
            let end = balanced(expr, '{', '}')?;
            let name = &expr[1..end - 1];
            let base = name.split('[').next().unwrap();
            let sub = &name[base.len()..];
            if !params::identifier(base)
                || !expr[end..].starts_with(char::is_whitespace)
                || !sub.is_empty() && subscript_end(sub, self.encoding).ok() != Some(sub.len())
            {
                return Err(Fault::error("bad substitution"));
            }
            (Some(name), &expr[end..])
        } else {
            (None, expr.strip_prefix('|').unwrap_or(expr))
        };
        // zsh parses a stdout capture as a redirected brace group. Its closing
        // delimiter also supplies the location of an incomplete command.
        let group;
        let code = if capture {
            group = format!("{{\n{code}\n;}}");
            &group
        } else {
            code
        };
        let bytes = word::bytes(code, self.encoding);
        let source = zeta_parse::decode_source(&bytes);
        let options = self.parser_options();
        let script = match zeta_parse::parse_with(&source, options) {
            Ok(script) => script,
            Err(e) => {
                let line = 1 + source[..e.offset].bytes().filter(|&b| b == b'\n').count();
                let message =
                    if capture && e.offset == source.len() && e.message == "parse error near `\\n'"
                    {
                        "parse error near `}'"
                    } else {
                        &e.message
                    };
                let name = nice_text(self.name);
                writeln!(platform::file(fds, 2)?, "{name}:{line}: {message}")?;
                self.abort_expansion();
                self.last = 1;
                return Ok(Data::default());
            }
        };
        let mut redirected = fds.clone();
        let output = if capture {
            Some(
                Capture::start(&mut redirected, MEMORY)
                    .map_err(|error| Fault::too_deep(system_text(&error)))?,
            )
        } else {
            None
        };
        let mut scope = HashMap::new();
        if parameter.is_none() {
            let name = if capture { ".zsh.cmdsubst" } else { "REPLY" };
            scope.insert(name.to_owned(), self.snapshot(name));
            self.variables.remove(name);
            self.environment.remove(name);
            if capture {
                self.variables.insert(
                    name.into(),
                    Parameter {
                        readonly: true,
                        unset: true,
                        ..Default::default()
                    },
                );
            }
        }
        self.scopes.push(Shared::new(scope));
        self.eval_context.push("cmdsubst".into());
        let outer_line = self.line;
        let status =
            self.evaluate_script(&script, &source, self.name, &redirected, Some(1), options);
        self.line = outer_line;
        self.eval_context.pop();
        let reply = if !capture && parameter.is_none() {
            self.get("REPLY")
        } else {
            None
        };
        self.leave_parameter_scope();
        self.substitution_status = Some(status?);
        match self.jump {
            Some(Jump::ErrReturn { trapped }) => {
                // End this substitution. The enclosing command decides
                // whether its own status is the returned failure (assignment)
                // or comes from executing its command word.
                self.jump = None;
                self.error_handled = trapped;
            }
            Some(Jump::Return) => self.jump = None,
            _ => {}
        }
        if let Some(name) = parameter {
            return self.parameter(name, quoted, mode, fds, &mut ParameterSyntax::default(), "");
        }
        let bytes = if let Some(out) = output {
            drop(redirected);
            let mut bytes = out.finish()?;
            if trim_all {
                while bytes.last() == Some(&b'\n') {
                    bytes.pop();
                }
            } else if !quoted && bytes.last() == Some(&b'\n') {
                bytes.pop();
            }
            bytes
        } else {
            reply.unwrap_or_default().scalar()
        };
        Ok(if split {
            Data::Array(self.split_fields(&bytes))
        } else {
            Data::Scalar(bytes)
        })
    }
    /// What KSH_ARRAYS takes from a table without a subscript: ksh's `[0]`, or
    /// the first element.
    pub(super) fn implicit_element(&self, table: &params::Association) -> Data {
        Data::Scalar(if self.emulation == "ksh" {
            table.get(b"0".as_slice()).cloned().unwrap_or_default()
        } else {
            table.values().next().cloned().unwrap_or_default()
        })
    }

    fn parameter_table(&mut self, name: &str, keys_only: bool) -> Option<Data> {
        if keys_only
            && name == "parameters"
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            return Some(Data::association(
                self.parameter_names()
                    .into_iter()
                    .map(|name| (name.as_bytes().to_vec(), Vec::new()))
                    .collect(),
            ));
        }
        if keys_only
            && name == "mapfile"
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            return Some(Data::association(self.mapfile_scan(true)));
        }
        self.get(name)
    }

    // zsh/parameter's scanpmhistory visits events newest first. Materializing
    // a normal association would sort event numbers as strings before (R)
    // filtering. Keep key/value pairs together in event order instead.
    fn history_scan(&mut self, sub: &str, flags: &str, fds: &Descriptors) -> Result<Option<Data>> {
        let first = sub.starts_with("(r)");
        if first && params::subscript_range(&sub[3..]).is_some() {
            let values = self
                .history
                .entries()
                .iter()
                .rev()
                .map(|e| e.command.clone())
                .collect();
            return self.subscript(Data::Array(values), sub, fds);
        }
        let by_number = sub.starts_with("(I)");
        let pattern = if sub.is_empty() || matches!(sub, "@" | "*") {
            None
        } else if !sub.starts_with('(') {
            // One event is found by its number, the current one too.
            let key = self.scalar(sub, fds)?;
            let event = std::str::from_utf8(&key)
                .ok()
                .and_then(|number| self.history.get(number.parse().ok()?));
            return Ok(event.map(|event| {
                Data::Scalar(if flags.contains('k') && !flags.contains('v') {
                    key
                } else {
                    event.command.clone()
                })
            }));
        } else {
            let key = self
                .parameter_pattern(&sub[3..], fds, PatternUse::Subscript)?
                .0;
            Some(self.compile_pattern(&key)?)
        };
        let keys = flags.contains('k') || by_number && !flags.contains('v');
        let values = flags.contains('v') || !keys;
        let mut fields = Vec::new();
        for event in self.earlier_events().rev() {
            let number = event.number.to_string().into_bytes();
            let text = if by_number { &number } else { &event.command };
            if pattern.as_ref().is_some_and(|p| !p.matches(text)) {
                continue;
            }
            if keys {
                fields.push(number);
            }
            if values {
                fields.push(event.command.clone());
            }
            if first {
                return Ok(Some(if fields.len() == 1 {
                    Data::Scalar(fields.remove(0))
                } else {
                    Data::Array(fields)
                }));
            }
        }
        Ok((!first).then_some(Data::Array(fields)))
    }

    fn parameter(
        &mut self,
        mut expr: &str,
        quoted: bool,
        mode: Mode,
        fds: &Descriptors,
        syntax: &mut ParameterSyntax,
        after_brace: &str,
    ) -> Result<Data> {
        if expr.starts_with(char::is_whitespace) || expr.starts_with(['|', '{']) {
            return self.nofork(expr, quoted, mode, fds);
        }
        #[cfg(test)]
        own::LONG_WAYS.set(own::LONG_WAYS.get() + 1);
        let whole = expr;
        let explicitly_quoted = quoted;
        let quoted = quoted || mode != Mode::Argument;
        let quotes_stay = explicitly_quoted || syntax.evaluated;
        let operand = mode.operand(explicitly_quoted, syntax.evaluated);
        let mut flags = String::new();
        let mut extended_match = false;
        let mut signed_sort = false;
        let mut join = None;
        let mut pattern_args = false;
        let mut pattern_join = false;
        let mut split = None;
        let mut getkeys = None;
        let mut lex_flags = String::new();
        let mut left_pad = None;
        let mut right_pad = None;
        let mut occurrence = 1;
        // Each `q` counts up and each `Q` down.
        let mut quote_level = 0;
        let mut quoting = Quoting::None;
        // `(@)` keeps the words of an array apart whatever follows.
        let mut forced_apart = false;
        if expr.starts_with('(') {
            let mut it = expr[1..].char_indices();
            loop {
                let flag_error = |offset: usize| {
                    let position = offset + 3;
                    Fault::error(format!(
                        "error in flags near position {position} in '${{{expr}}}{after_brace}'"
                    ))
                };
                let (i, c) = it.next().ok_or_else(|| flag_error(expr.len()))?;
                let offset = i + 1;
                if c == ')' {
                    expr = &expr[i + 2..];
                    break;
                }
                if matches!(c, 's' | 'j' | 'g' | 'Z' | 'l' | 'r' | 'I' | '_') {
                    let (d, delim) = it.next().ok_or_else(|| flag_error(offset + 1))?;
                    let sep = flag_arg(&mut it, delim).map_err(|_| flag_error(d + 1))?;
                    if c == 'I' {
                        let raw = if sep.contains('\\') {
                            word::bytes(&sep, self.encoding)
                        } else {
                            self.scalar(&sep, fds)?
                        };
                        occurrence = self
                            .math(&String::from_utf8_lossy(&raw))
                            .map_err(|mut error| {
                                if let Some(tail) = error
                                    .message
                                    .strip_prefix("bad math expression: invalid character: ")
                                {
                                    error.message =
                                        format!("bad math expression: illegal character: {tail}");
                                }
                                error
                            })?
                            .integer()
                            .unsigned_abs()
                            .max(1);
                        flags.push(c);
                        continue;
                    }
                    if matches!(c, 'l' | 'r') {
                        let expr = self.scalar(&sep, fds)?;
                        let width = self
                            .math(&String::from_utf8_lossy(&expr))?
                            .integer()
                            .unsigned_abs();
                        let width = i32::try_from(width)
                            .map_err(|_| Fault::error("error in flags"))?
                            as usize;
                        let multi = self.options.contains_id(opt!("multibyte"));
                        let default = padding_chars(&self.ifs(), multi)
                            .into_iter()
                            .take(1)
                            .collect::<Vec<_>>();
                        let mut next = || -> Result<Option<Vec<Vec<u8>>>> {
                            if !it.as_str().starts_with(delim) {
                                return Ok(None);
                            }
                            let (index, _) = it.next().unwrap();
                            let raw =
                                flag_arg(&mut it, delim).map_err(|_| flag_error(index + 1))?;
                            let bytes = self.parameter_flag_string(&raw, flags.contains('p'));
                            Ok(Some(if bytes.is_empty() {
                                default.clone()
                            } else {
                                padding_chars(&bytes, multi)
                            }))
                        };
                        let repeat = next()?;
                        let once = next()?;
                        // A second one of a kind keeps what it leaves out.
                        let side = if c == 'l' {
                            &mut left_pad
                        } else {
                            &mut right_pad
                        };
                        let pad = side.get_or_insert(Padding {
                            width: 0,
                            repeat: default,
                            once: Vec::new(),
                            active: false,
                        });
                        pad.width = width;
                        pad.active |= pattern_args;
                        if let Some(repeat) = repeat {
                            pad.repeat = repeat;
                        }
                        if let Some(once) = once {
                            pad.once = once;
                        }
                        flags.push(c);
                        continue;
                    }
                    if matches!(c, 'Z' | 'g' | '_') {
                        let allowed = match c {
                            'Z' => "cCn",
                            'g' => "eoc",
                            _ => "",
                        };
                        if let Some((index, _)) =
                            sep.char_indices().find(|&(_, ch)| !allowed.contains(ch))
                        {
                            return Err(flag_error(d + 1 + delim.len_utf8() + index));
                        }
                        if c == 'Z' {
                            lex_flags = sep;
                            flags.push('z');
                        } else if c == 'g' {
                            getkeys.get_or_insert_with(Vec::new).extend(sep.bytes());
                        }
                        continue;
                    }
                    let sep = self.parameter_flag_string(&sep, flags.contains('p'));
                    if c == 'j' {
                        join = Some(sep);
                        pattern_join = pattern_args;
                    } else {
                        split = Some(sep);
                    }
                } else if c == 'f' {
                    split = Some(vec![b'\n']);
                } else if c == '0' {
                    split = Some(vec![0]);
                } else if c == 'F' {
                    join = Some(vec![b'\n']);
                    pattern_join = false;
                } else if c == '*' {
                    extended_match = true;
                } else if c == '~' {
                    // Inside (...) tilde toggles pattern syntax only for
                    // subsequent flag arguments, never for the array items.
                    pattern_args = !pattern_args;
                } else if matches!(c, 'C' | 'U' | 'L') {
                    flags.retain(|flag| !matches!(flag, 'C' | 'U' | 'L'));
                    flags.push(c);
                } else if c == '-' {
                    signed_sort = true;
                    flags.push('n');
                } else if c == 'q' {
                    let style = it.as_str().chars().next();
                    let style = style.filter(|style| matches!(style, '-' | '+'));
                    if matches!(quoting, Quoting::Dollars | Quoting::Pattern)
                        || style.is_some() && quote_level != 0
                        || style.is_none() && quoting == Quoting::Optional
                    {
                        return Err(flag_error(offset));
                    }
                    flags.push(c);
                    if let Some(style) = style {
                        it.next();
                        flags.push(style);
                        quote_level = 1;
                        quoting = if style == '-' {
                            Quoting::Optional
                        } else {
                            Quoting::Readable
                        };
                    } else {
                        quote_level += 1;
                        quoting = match quoting {
                            Quoting::None => Quoting::Backslash,
                            Quoting::Backslash => Quoting::Single,
                            Quoting::Single => Quoting::Double,
                            Quoting::Double => Quoting::Dollars,
                            Quoting::Readable => Quoting::Past,
                            other => other,
                        };
                    }
                } else if c == 'b' {
                    if quote_level != 0 || quoting != Quoting::None {
                        return Err(flag_error(offset));
                    }
                    flags.push(c);
                    quote_level = 1;
                    quoting = Quoting::Pattern;
                } else if c == 'Q' {
                    flags.push(c);
                    quote_level -= 1;
                } else if "!Akv@XPoit%OnMRSBENzVupaecDmwW#".contains(c) {
                    forced_apart |= c == '@';
                    flags.push(c);
                } else {
                    return Err(flag_error(offset));
                }
            }
        }
        let compile_match = |shell: &mut Self, pattern: &[u8]| {
            let restore = extended_match && shell.options.insert_id(opt!("extendedglob"));
            let compiled = shell.compile_pattern(pattern);
            if restore {
                shell.options.remove_id(opt!("extendedglob"));
            }
            compiled
        };
        // A context that makes one word of the expansion joins whatever is left
        // and never splits. The word of another expansion is no such context.
        let single = !matches!(
            mode,
            Mode::Argument
                | Mode::QuotedOperand { .. }
                | Mode::EvalOperand
                | Mode::ParameterOperand
        );
        let mut split_words = !quoted && self.options.contains_id(opt!("shwordsplit"));
        // `(@)`, or an IFS without a separator, keeps words from being joined
        // before they are split.
        let mut apart = split_words && self.ifs().is_empty();
        let mut suppress_split = false;
        let renamed = syntax.renamed.take();
        while renamed.is_none_or(|length| expr.len() > length) {
            if let Some(name) = expr.strip_prefix("^^") {
                syntax.cross = false;
                expr = name;
            } else if let Some(name) = expr.strip_prefix('^') {
                syntax.cross = true;
                expr = name;
            } else if let Some(name) = expr.strip_prefix("==") {
                split_words = false;
                suppress_split = true;
                apart = false;
                expr = name;
            } else if let Some(name) = expr.strip_prefix('=') {
                split_words = true;
                suppress_split = false;
                apart = self.ifs().is_empty();
                expr = name;
            } else if let Some(name) = expr.strip_prefix("~~") {
                syntax.glob = Some(false);
                expr = name;
            } else if let Some(name) = expr.strip_prefix('~') {
                syntax.glob = Some(true);
                expr = name;
            } else {
                break;
            }
        }
        apart |= forced_apart;
        let rc_expand = syntax.cross;
        // Preserve quotes around a substitution for quoted_nested below.
        if !expr.starts_with("\"$(")
            && !expr.starts_with("\"${")
            && let Some(inner) = expr.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        {
            expr = inner;
        }
        // In ${##} the second hash names the argument count. With a
        // following pattern, the first hash names it and the second trims it.
        // An operator after the hash leaves it to be the name, too.
        let length = expr.strip_prefix('#').is_some_and(|name| {
            !name.is_empty()
                && !(name.starts_with('#') && name.len() > 1)
                && !name.starts_with(['%', '/', '+', '=', '['])
                && (!name.starts_with(':') || name.starts_with(":-"))
        });
        let exists = expr.starts_with('+') && expr.len() > 1;
        let (length, exists) = match renamed {
            Some(name) if expr.len() > name => (expr.starts_with('#'), expr.starts_with('+')),
            Some(_) => (false, false),
            None => (length, exists),
        };
        if length || exists {
            expr = &expr[1..];
        }
        if self.options.contains_id(opt!("ksharrays"))
            && expr.starts_with('!')
            && expr.len() > 1
            && expr[1..].starts_with(|c: char| c == '.' || c == '_' || c.is_alphabetic())
        {
            flags.push('k');
            expr = &expr[1..];
        }
        // Unbraced expansion has already stopped at the first dot. Inside
        // braces a namespace prefix is part of the parameter name.
        let end = expr
            .find(|c: char| c != '.' && c != '_' && !c.is_alphanumeric())
            .unwrap_or(expr.len());
        let n = if expr[..end].contains('.') && params::identifier(&expr[..end]) {
            end
        } else {
            self.name_len(expr)
        };
        let quoted_nested = expr.starts_with("\"${") || expr.starts_with("\"$(");
        if quoted_nested {
            expr = &expr[1..];
        }
        let command = expr.starts_with("$(");
        let nested = expr.starts_with("${");
        // Only a parameter, or the one that (P) names, can be tested.
        let unnamed = n == 0 && renamed.is_none() && !nested && !command && !quoted_nested;
        let untested = exists
            && (unnamed || !flags.contains('P') && (n == 0 || nested || command || quoted_nested));
        if untested
            || (length || exists) && quoted_nested
            || n == 0
                && (!nested
                    && !command
                    // No name at all is a parameter that is not set.
                    && !expr.is_empty()
                    && !expr.starts_with([':', '%', '/', '['])
                    && !(renamed.is_some() && expr.starts_with(|c| "+-=#?".contains(c))))
        {
            return Err(Fault::error("bad substitution"));
        }
        let n = if nested {
            if quotes_stay || quoted_nested {
                1 + quoted_expansion_end(expr, self.encoding)?
            } else {
                1 + balanced(&expr[1..], '{', '}')?
            }
        } else if command {
            2 + zeta_parse::command_sub_end(&expr[2..], self.encoding)
                .map_err(|e| Fault::error(e.message))?
        } else {
            n
        };
        let name = &expr[..n];
        let mut rest = &expr[n..];
        if quoted_nested {
            rest = rest
                .strip_prefix('"')
                .ok_or_else(|| Fault::error("bad substitution"))?;
        }
        // Only an unquoted `[]` can name the empty key.
        if (quotes_stay || matches!(mode, Mode::Arithmetic | Mode::HereDoc))
            && rest.starts_with("[]")
        {
            return Err(Fault::ends_list("invalid subscript"));
        }
        // (t) describes a parameter. What a nested expansion yields is none,
        // unless (P) makes a name of it.
        let describes = flags.contains('t') && (flags.contains('P') || !(nested || command));
        let direct_type = describes && !flags.contains('P');
        // The type comes first, and subscripts select from its text.
        let after_name = rest;
        if direct_type {
            rest = "";
        }
        // Widget probes need one entry, even when compinit has installed
        // hundreds of functions. Flagged and whole-table subscripts use the
        // normal associative array path below.
        // Computed entries (e.g. highlight specifications) need the target's
        // lookup function. A snapshot of the association omits those keys.
        let resolved_table = if rest.starts_with('[')
            && !flags.contains('!')
            && self
                .variables
                .get(name)
                .is_some_and(|p| p.reference_depth.is_some())
            && let (target, None) = self.reference_binding(name)?
        {
            Some(target)
        } else {
            None
        };
        let table = resolved_table.as_deref().unwrap_or(name);
        if self.modules.has_extra_autoloads() && !self.variables.contains_key(table) {
            self.modules.resolve('p', table);
            self.autoload_notices(fds, self.line);
            self.autoload_result()?;
        }
        #[cfg(unix)]
        if table == "sysparams" {
            self.own_process_id();
        }
        let keyed_table = matches!(
            table,
            "commands"
                | "aliases"
                | "functions"
                | "builtins"
                | "widgets"
                | "options"
                | "parameters"
                | "mapfile"
                | "terminfo"
                | ".zle.hlgroups"
                | ".zle.sgr"
                | ".zle.esc"
        ) && rest.starts_with('[')
            && !self.variables.contains_key(table)
            && self.modules.resolve('p', table);
        let keys_only = flags.contains('k') && !flags.contains('v');
        // With (P), the first lookup supplies the target parameter's name.
        let direct_keys = keys_only && !flags.contains('P');
        let mut target = name;
        let history_lookup = name == "history"
            && (["[(r)", "[(R)", "[(I)"].iter().any(|s| rest.starts_with(s))
                || rest.starts_with('[') && !rest.starts_with("[(")
                || (!flags.contains('t') && rest.is_empty()))
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name);
        let mut indexed = false;
        // An empty word that a quoted text or a split at a separator made is
        // a word all the same.
        let mut solid = false;
        let mut absent = Data::default();
        let mut settled = None;
        if rest.starts_with('[')
            && !(nested || command || history_lookup || keyed_table)
            && subscript::changes_something(rest)
        {
            let end = subscript_end(rest, self.encoding)?;
            settled = self.settled(name, &rest[1..end - 1], fds).transpose();
        }
        let mut value = if history_lookup {
            let sub = if rest.starts_with('[') {
                let end = subscript_end(rest, self.encoding)?;
                let sub = &rest[1..end - 1];
                target = &expr[..n + end];
                rest = &rest[end..];
                sub
            } else {
                ""
            };
            self.history_scan(sub, &flags, fds)?
        } else if keyed_table {
            let end = subscript_end(rest, self.encoding)?;
            let sub = &rest[1..end - 1];
            let literal = sub.strip_prefix("(e)").filter(|_| !flags.contains('k'));
            if literal.is_none() && (sub.starts_with('(') || matches!(sub, "*" | "@")) {
                self.parameter_table(name, direct_keys && matches!(sub, "*" | "@"))
            } else {
                let key = self.association_key(literal.unwrap_or(sub), fds)?;
                let entry = match table {
                    "parameters" => std::str::from_utf8(&key)
                        .ok()
                        .and_then(|name| self.parameter_entry_type(name)),
                    "commands" => self.command_parameter(&key),
                    "aliases" => self.aliases.get(&key).cloned(),
                    "functions" => self.functions.get(&key).map(|f| {
                        if exists && rest.len() == end {
                            vec![]
                        } else {
                            f.listing()
                        }
                    }),
                    "options" => std::str::from_utf8(&key)
                        .ok()
                        .map(crate::builtins::option_key)
                        .filter(|(key, _)| crate::builtins::OPTION_NAMES.contains(key))
                        .map(|(key, invert)| {
                            if self.options.contains(key) != invert {
                                b"on".to_vec()
                            } else {
                                b"off".to_vec()
                            }
                        }),
                    "builtins" => std::str::from_utf8(&key).ok().and_then(|name| {
                        if self.disabled.builtins.contains(&key) {
                            None
                        } else if crate::builtins::is_core_builtin(name) {
                            Some(b"defined".to_vec())
                        } else {
                            self.modules
                                .builtin_state(name)
                                .map(|state| state.as_bytes().to_vec())
                        }
                    }),
                    "mapfile" => {
                        if (exists || direct_keys) && rest.len() == end {
                            self.mapfile_exists(&key, fds).then(Vec::new)
                        } else {
                            self.mapfile_read(&key, fds)
                        }
                    }
                    "terminfo" => self.terminal_entry().get(&key).cloned(),
                    ".zle.hlgroups" => self.hlgroups.get(&key).cloned(),
                    ".zle.sgr" => self.hlgroup_sgr(&key),
                    ".zle.esc" => self.hlgroup_esc(&key),
                    _ => std::str::from_utf8(&key).ok().and_then(|name| {
                        if let Some((base, func)) = self.completion_widgets.get(name) {
                            Some([b"completion:".as_slice(), base.as_bytes(), b":", func].concat())
                        } else if let Some(func) = self.widgets.get(name) {
                            Some([b"user:".as_slice(), func].concat())
                        } else {
                            self.builtin_widget(name).map(|_| b"builtin".to_vec())
                        }
                    }),
                };
                target = &expr[..n + end];
                rest = &rest[end..];
                entry.map(|v| {
                    if flags.contains('k') {
                        Data::Scalar(if flags.contains('v') { v } else { key })
                    } else {
                        Data::Scalar(v)
                    }
                })
            }
        } else if nested {
            let inner = &name[2..name.len() - 1];
            let mut inner_syntax = ParameterSyntax {
                nested: true,
                evaluated: quotes_stay,
                cross: self.options.contains_id(opt!("rcexpandparam")),
                ..Default::default()
            };
            let result = self.nested_expansion(|shell| {
                shell.parameter(
                    inner,
                    explicitly_quoted || quoted_nested,
                    Mode::Argument,
                    fds,
                    &mut inner_syntax,
                    "",
                )
            });
            let result = match result {
                Err(error) => self
                    .forgive(error, rest, false, &flags)
                    .map(|()| Data::default())?,
                Ok(result) => result,
            };
            if let Some(words) = inner_syntax.reference {
                if words.len() > 1 {
                    return Err(Fault::error(if flags.contains('P') {
                        "bad substitution"
                    } else {
                        "parameter name reference used with array"
                    }));
                }
                let reference = words.concat();
                let reference = String::from_utf8_lossy(&reference);
                // As in zsh the whole is read again. What the reference has
                // behind the name is text and nothing else.
                let flags = whole.len() - expr.len() - usize::from(quoted_nested);
                let mut again = whole[..flags].to_owned();
                let start = again.len();
                for c in reference.chars() {
                    if "$`\\\"}".contains(c) || !quotes_stay && "'{".contains(c) {
                        again.push('\\');
                    }
                    again.push(c);
                }
                again.push_str(rest);
                syntax.renamed = Some(again.len() - start);
                return self.parameter(&again, explicitly_quoted, mode, fds, syntax, after_brace);
            }
            solid = inner_syntax.keeps.is_some()
                && matches!(&result, Data::Array(words) if !words.is_empty());
            Some(result)
        } else if command {
            let output = self.scalar(name, fds)?;
            // An unquoted substitution supplies words to the enclosing flags,
            // even when the final expansion is assigned to a scalar.
            Some(if explicitly_quoted || quoted_nested {
                Data::Scalar(output)
            } else if name.starts_with("$((") {
                Data::Array(vec![output])
            } else {
                Data::Array(self.split_fields(&output))
            })
        } else {
            if flags.contains('!')
                && let Some(p) = self
                    .variables
                    .get(name)
                    .filter(|p| p.reference_depth.is_some())
            {
                Some(p.data.clone())
            } else if flags.is_empty() && (rest.starts_with('[') || length && rest.is_empty()) {
                let value = self.get_value(name);
                let data = value.as_ref().map(params::Value::data);
                if rest.is_empty()
                    && !self.options.contains_id(opt!("ksharrays"))
                    && let Some(data) = data
                {
                    let len = match data {
                        Data::Scalar(bytes) => {
                            scalar_length(bytes, self.options.contains_id(opt!("multibyte")))
                        }
                        _ => data.length(),
                    };
                    return Ok(Data::Scalar(len.to_string().into_bytes()));
                }
                if let Some(data @ (Data::Scalar(_) | Data::Array(_))) = data
                    && rest.starts_with('[')
                    && let Some((sub, end)) = numeric_index(rest, self.encoding)?
                {
                    indexed = true;
                    target = &expr[..n + end];
                    rest = &rest[end..];
                    let reach = match settled.take() {
                        Some(Err(error)) => Err(error),
                        Some(Ok(sub)) => self.reach(data, &sub, Want::Default, fds),
                        None => self.reach(data, sub, Want::Default, fds),
                    };
                    match reach {
                        Err(error) => {
                            self.forgive(error, rest, true, &flags)?;
                            absent = subscript::nothing_at(data);
                            None
                        }
                        Ok(_) if params::overlong_subscript(sub) => {
                            return Err(Fault::error("bad substitution"));
                        }
                        Ok(reach) => {
                            absent = reach.absent(data);
                            reach.read(data)
                        }
                    }
                } else {
                    value.map(params::Value::into_data)
                }
            } else if flags.contains('P') && !syntax.nested {
                self.indirect_parameter_name(name)
            } else {
                let first = self.options.contains_id(opt!("ksharrays")) && !rest.starts_with('[');
                self.parameter_table(name, direct_keys && !first)
            }
        };
        let mut indirect = flags.contains('P');
        let defer_indirect = indirect && syntax.nested;
        let indirect_name = std::cell::OnceCell::new();
        let mut end_of_name = None;
        let mut spread = if name == "@" {
            Spread::Apart
        } else {
            Spread::Joinable
        };
        // Quotes around a nested expansion without a word leave nothing that
        // could be a name.
        if indirect
            && nested
            && (explicitly_quoted || quoted_nested)
            && matches!(&value, Some(Data::Array(words)) if words.is_empty())
        {
            indirect = false;
            spread = Spread::Apart;
        }
        // Without a value for the name zsh goes on to read one, and a sign
        // that names a special parameter is lost to that.
        if indirect
            && !nested
            && !command
            && value.is_none()
            && let Some(left) = rest.strip_prefix(['-', '#', '?', '*', '$', '!', '@'])
        {
            rest = left;
        }
        // (P) looks at the first subscript alone to find the name. What
        // follows selects from the parameter that has this name.
        let mut unnamed = indirect && !defer_indirect;
        if direct_type {
            value = self.parameter_type(name, value.as_ref()).map(Data::Scalar);
            rest = after_name;
        }
        // KSH_ARRAYS supplies an implicit index for a parameter lookup.
        // Nested expansions and substitutions already produced their words.
        if !nested
            && !command
            && !indexed
            && !direct_type
            && !rest.starts_with('[')
            && self.options.contains_id(opt!("ksharrays"))
            && !matches!(name, "@" | "*")
        {
            match &value {
                Some(Data::Array(v)) => value = v.first().cloned().map(Data::Scalar),
                Some(Data::Association(table)) => value = Some(self.implicit_element(table)),
                _ => {}
            }
        }
        // What a nested expansion, (t) or a first subscript yields is set, even
        // when a further subscript finds nothing in it.
        let mut temporary = nested || command || direct_type || indexed;
        // An offset after such a subscript counts the words it selects from.
        let mut selected_from = None;
        let mut names = false;
        loop {
            if unnamed && (nested || names || !rest.starts_with('[')) {
                let (found, end, data) = self.indirect_value(value, &flags, fds)?;
                value = data;
                target = indirect_name.get_or_init(|| found);
                end_of_name = Some(end);
                (unnamed, temporary, solid) = (false, true, false);
                // A path with a drive names no parameter, and _path_files of
                // the completion goes on with it when it finds no words here.
                #[cfg(windows)]
                if rc_expand
                    && value.is_none()
                    && self.editor.as_ref().is_some_and(|e| e.completes())
                    && target.as_bytes().get(1) == Some(&b':')
                    && target.as_bytes()[0].is_ascii_alphabetic()
                {
                    value = Some(Data::Array(Vec::new()));
                }
                spread = if target == "@" || target.ends_with("[@]") {
                    Spread::Apart
                } else {
                    Spread::Joinable
                };
                if describes {
                    let name = target.split('[').next().unwrap().to_owned();
                    value = self.parameter_type(&name, value.as_ref()).map(Data::Scalar);
                }
                // A subscript goes through the words of an association.
                if rest.starts_with('[')
                    && let Some(Data::Association(map)) = value
                {
                    value = Some(Data::Array(Want::from_flags(&flags).words(&map)));
                }
            }
            if !rest.starts_with('[') {
                break;
            }
            names = unnamed;
            let end = subscript_end(rest, self.encoding)?;
            let sub = &rest[1..end - 1];
            let stays = temporary && matches!(&value, Some(Data::Scalar(_)));
            let named = !temporary && !flags.contains('P');
            let in_array = temporary && matches!(&value, Some(Data::Array(_)));
            if in_array && rest[end..].starts_with([':', '[']) {
                selected_from = match &value {
                    Some(Data::Array(words)) => Some(words.clone()),
                    _ => None,
                };
            }
            temporary = true;
            // The surrounding double quotes consume the escape of a double
            // quote in a key.
            let unescaped;
            let sub = if explicitly_quoted
                && matches!(value, Some(Data::Association(_)))
                && sub.contains("\\\"")
                && !subscript::searches(sub)
            {
                unescaped = self.unescaped_quotes(sub)?;
                unescaped.as_str()
            } else {
                sub
            };
            spread = if sub == "@" {
                Spread::Apart
            } else {
                Spread::Joinable
            };
            rest = &rest[end..];
            if end_of_name.is_none() {
                target = &expr[..expr.len() - rest.len()];
            }
            // The flags reach a parameter, also the one that (P) names, and not
            // the words that a nested expansion left.
            let want = if (nested || command) && !indirect {
                Want::Default
            } else {
                Want::from_flags(&flags)
            };
            // The mark that an empty word has in zsh is a character to the
            // patterns of a subscript.
            let marked = std::mem::take(&mut solid);
            if marked && let Some(Data::Array(words)) = &mut value {
                mark_empty(words);
            }
            value = if sub == "*" || sub == "@" {
                value
            } else if let Some(v) = value {
                let keyed = matches!(v, Data::Association(_));
                let found = match settled.take() {
                    Some(Err(error)) => Err(error),
                    Some(Ok(sub)) => self.subscript_as(v, &sub, want, fds, &mut absent),
                    None if names => self.name_subscript(v, sub, fds),
                    None => self.subscript_as(v, sub, want, fds, &mut absent),
                };
                let found = match found {
                    Err(error) => {
                        self.forgive(error, rest, named, &flags)?;
                        selected_from = None;
                        // The number that a range cannot begin with is left.
                        match &mut absent {
                            Data::Scalar(number) if !number.is_empty() => {
                                Some(Data::Scalar(std::mem::take(number)))
                            }
                            _ => None,
                        }
                    }
                    Ok(found) => found,
                };
                if !keyed && params::overlong_subscript(sub) {
                    return Err(Fault::error("bad substitution"));
                }
                found
            } else {
                // The indexes of an unset parameter are evaluated all the same.
                let reach = self.reach(&Data::default(), sub, want, fds);
                if let Err(error) = reach {
                    self.forgive(error, rest, named, &flags)?;
                }
                if params::overlong_subscript(sub) {
                    return Err(Fault::error("bad substitution"));
                }
                absent = Data::default();
                None
            };
            if marked && let Some(value) = &mut value {
                solid = unmark_empty(value);
            }
            if value.is_none() && (stays || in_array && matches!(absent, Data::Array(_))) {
                value = Some(std::mem::take(&mut absent));
            }
            // A further subscript goes through the words of an association.
            if rest.starts_with('[')
                && let Some(Data::Association(map)) = value
            {
                let want = Want::from_flags(&flags);
                value = Some(Data::Array(want.words(&map)));
            }
        }
        // From here on the steps and their order are those of paramsubst in
        // zsh: the operator, the length, joining and splitting, and then the
        // flags. A count, a type and a test for being set are values too.
        let set = value.is_some();
        let mut data = value.unwrap_or(absent);
        let plain = flags.chars().all(|flag| flag == 'P')
            && rest.is_empty()
            && !(length || exists || split_words)
            && join.is_none()
            && split.is_none()
            && getkeys.is_none();
        if plain && (set || !self.options.contains_id(opt!("nounset"))) && !defer_indirect {
            if matches!(data, Data::Association(_)) && !quoted && !syntax.nested {
                return Ok(data);
            }
            if let Data::Association(map) = data {
                data = Data::Array(Want::Default.words(&map));
            }
            if !matches!(data, Data::Scalar(_))
                && (single || explicitly_quoted && spread == Spread::Joinable)
            {
                data = Data::Scalar(data.fields().join(self.join_separator().as_slice()));
            }
            return Ok(Self::parameter_words(
                data,
                spread,
                explicitly_quoted,
                solid,
                syntax,
            ));
        }
        if let Data::Association(map) = data {
            data = Data::Array(Want::from_flags(&flags).words(&map));
        }
        // Quotes join the words first, unless they are counted.
        if apart && !matches!(data, Data::Scalar(_)) {
            spread = Spread::Apart;
        }
        let offset = rest
            .strip_prefix(':')
            .is_some_and(|text| !text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '&'));
        // An offset still counts the words of an array that is one text by now.
        let mut offset_words = selected_from.filter(|_| offset && matches!(data, Data::Scalar(_)));
        if explicitly_quoted
            && !length
            && spread == Spread::Joinable
            && let Data::Array(words) = data
        {
            let sep = join.clone().unwrap_or_else(|| self.join_separator());
            if pattern_join && rest.is_empty() && split.is_none() && !split_words {
                syntax.mark_separators(&words, &sep, &flags)?;
            }
            data = Data::Scalar(words.join(sep.as_slice()));
            offset_words = offset.then_some(words);
        }
        let mut quoted_offset = false;
        // Patterns and sets work on the bare text, where an empty word is no
        // longer told from no word.
        solid &= match rest.strip_prefix(':') {
            Some(set) if set.starts_with(['|', '*']) => self.get(&set[1..]).is_none(),
            other => !other.unwrap_or(rest).starts_with(['#', '%', '/']),
        };
        // The words that modifiers emptied; those empty before keep their mark.
        let mut emptied = Vec::new();
        // The mark in front of what a replacement of `:s` puts to work.
        let mut inserted = None;
        let context = match mode {
            Mode::Pattern | Mode::ParameterPattern | Mode::Argument if !explicitly_quoted => mode,
            _ => Mode::Scalar,
        };
        let mut expands = false;
        // An array that has no such part keeps the empty word that stands for
        // it: zsh searches the text of the parameter then, not the words.
        let untouched = !set && matches!(data, Data::Array(_));
        let default_op = ["::=", ":-", ":=", ":?", ":+", "-", "=", "?", "+"]
            .into_iter()
            .find(|op| rest.starts_with(op));
        if let Some(op) = default_op {
            let empty = !set
                || op.starts_with(':')
                    && match &data {
                        Data::Scalar(text) => text.is_empty(),
                        data => data.length() == 0,
                    };
            let kind = op.as_bytes()[op.len() - 1];
            if op == "::=" || if kind == b'+' { !empty } else { empty } {
                spread = Spread::Joinable;
                solid = false;
                let nested_mode = if quotes_stay {
                    operand
                } else if split_words {
                    Mode::SplitOperand
                } else if mode == Mode::Argument && !suppress_split {
                    Mode::Argument
                } else {
                    Mode::ParameterOperand
                };
                let data_to_assign = if kind == b'=' && flags.contains('A') {
                    split_words = false;
                    Data::Array(
                        self.fields(
                            &rest[op.len()..],
                            fds,
                            if quotes_stay || nested_mode == Mode::SplitOperand || suppress_split {
                                nested_mode
                            } else {
                                Mode::Argument
                            },
                        )?
                        .into_iter()
                        .filter(|f| f.keep || !f.bytes.is_empty())
                        .map(|f| f.bytes)
                        .collect(),
                    )
                } else if matches!(kind, b'+' | b'-')
                    && !length
                    && (flags.is_empty() || flags.chars().all(|c| matches!(c, 'q' | '+' | '-')))
                    && getkeys.is_none()
                    && join.is_none()
                    && split.is_none()
                    && (!quotes_stay || flags.is_empty())
                {
                    // The selected word keeps its own quoting, even when the outer
                    // expansion enables GLOB_SUBST. An explicit ~ can override it.
                    let parts = self.fields(&rest[op.len()..], fds, nested_mode)?;
                    let mut words: Vec<_> = parts
                        .iter()
                        .filter(|f| f.keep || !f.bytes.is_empty())
                        .map(|f| f.bytes.clone())
                        .collect();
                    // As in zsh, the operand is brace expanded before quoting.
                    // Plain (q) leaves its unquoted syntax active, so a leading
                    // = or a * still expands in the outer word; the other
                    // quoting forms quote each word through the flags below.
                    if quotes_stay && split_words {
                        words = words.iter().flat_map(|v| self.split_fields(v)).collect();
                    } else if flags.is_empty() {
                        syntax.operand = Some(parts);
                    } else if flags == "q" {
                        let extended = self.options.contains_id(opt!("extendedglob"));
                        // An empty word that has quotes already needs no more.
                        syntax.operand = Some(if words.is_empty() {
                            vec![Field::literal(b"''".to_vec())]
                        } else {
                            parts
                                .iter()
                                .filter(|f| f.keep || !f.bytes.is_empty())
                                .map(|f| f.quote_inactive(extended))
                                .collect()
                        });
                    }
                    split_words = false;
                    solid = words.iter().any(Vec::is_empty);
                    if words.len() <= 1 {
                        Data::Scalar(words.pop().unwrap_or_default())
                    } else {
                        Data::Array(words)
                    }
                } else if matches!(kind, b'+' | b'-') {
                    // The words of the default reach the flags as an array.
                    let mode = if quotes_stay { operand } else { nested_mode };
                    let mut words: Vec<_> = self
                        .fields(&rest[op.len()..], fds, mode)?
                        .into_iter()
                        .filter(|f| f.keep || !f.bytes.is_empty())
                        .map(|f| f.bytes)
                        .collect();
                    if quotes_stay && split_words {
                        words = words.iter().flat_map(|v| self.split_fields(v)).collect();
                    }
                    split_words = false;
                    solid = words.iter().any(Vec::is_empty);
                    if words.len() > 1 {
                        Data::Array(words)
                    } else {
                        Data::Scalar(words.pop().unwrap_or_default())
                    }
                } else {
                    Data::Scalar(self.scalar_in_mode(&rest[op.len()..], fds, operand)?)
                };
                if kind == b'?' {
                    let bytes = data_to_assign.scalar();
                    let message = if bytes.is_empty() {
                        "parameter not set".into()
                    } else {
                        String::from_utf8_lossy(&bytes)
                    };
                    if self.jump.is_none() {
                        // eval swallows EndEval. An interactive ${name?} still
                        // ends the rest of the input line that called eval.
                        if self.options.contains_id(opt!("interactive")) {
                            self.jump = Some(Jump::EndInput);
                            self.hard_error = true;
                        } else if self.subshell_level > 0 {
                            self.exit_without_traps();
                        } else {
                            self.exit_in_place();
                        }
                    }
                    return Err(Fault::error(format!("{name}: {message}")));
                }
                data = data_to_assign;
                if kind == b'=' {
                    // Nothing may follow the name that (P) assigns to.
                    if let Some(end) = end_of_name
                        && (end != target.len() || !params::nameable(target))
                    {
                        return Err(Fault::error(format!("not an identifier: {target}")));
                    }
                    if flags.matches('A').count() > 1 {
                        let pairs = data.clone().fields();
                        if !pairs.len().is_multiple_of(2) {
                            return Err(Fault::error(
                                "bad set of key/value pairs for associative array",
                            ));
                        }
                        if !params::identifier(target) {
                            return Err(Fault::error(format!("not an identifier: {target}")));
                        }
                        self.with_reference(target, |shell, target| {
                            let mut parameter = shell.current(target);
                            if parameter.readonly || matches!(parameter.data, Data::Association(_))
                            {
                                return shell.assign(target, data.clone(), false, fds);
                            }
                            shell.check_private_write(target)?;
                            if parameter.live || parameter.tied_to.is_some() {
                                return Err(Fault::error(format!(
                                    "{target}: can't change type of a special parameter"
                                )));
                            }
                            parameter.case = None;
                            parameter.justification = None;
                            parameter.number = params::Numeric::None;
                            parameter.numeric_value = None;
                            parameter.data = {
                                let mut map = params::Association::new_hashed();
                                for pair in pairs.as_chunks::<2>().0 {
                                    map.insert(pair[0].clone(), pair[1].clone());
                                }
                                Data::user_association(map)
                            };
                            shell.store_param(target, parameter, fds)
                        })?;
                    } else {
                        self.assign(target, data.clone(), false, fds)?;
                    }
                    // zsh reads the result back through the parameter after
                    // assignment, including the selected slice of an array.
                    let (base, sub) = target
                        .split_once('[')
                        .map_or((target, None), |(base, sub)| (base, sub.strip_suffix(']')));
                    if let Some(stored) = self.get(base)
                        && (matches!(stored, Data::Scalar(_)) || flags.contains('A'))
                    {
                        data = if let Some(sub) = sub {
                            self.subscript(stored, sub, fds)?.unwrap_or_default()
                        } else {
                            stored
                        };
                    }
                    if let Data::Association(map) = data {
                        data = Data::Array(Want::from_flags(&flags).words(&map));
                    }
                    if flags.contains('A') {
                        flags.retain(|flag| flag != 'A');
                        if apart {
                            spread = Spread::Apart;
                        }
                        if explicitly_quoted
                            && !length
                            && !apart
                            && split.is_none()
                            && !split_words
                            && let Data::Array(words) = data
                        {
                            let sep = join.clone().unwrap_or_else(|| self.join_separator());
                            data = Data::Scalar(words.join(sep.as_slice()));
                        }
                        join = None;
                        split = None;
                        split_words = false;
                    }
                }
            } else if kind == b'+' {
                data = Data::default();
                solid = false;
            }
        } else if let Some(rhs) = rest.strip_prefix(":^") {
            let repeat = rhs.starts_with('^');
            let rhs = rhs.strip_prefix('^').unwrap_or(rhs);
            if !rhs.is_empty() && !params::identifier(rhs) {
                return Err(Fault::error(format!("not an identifier: {rhs}")));
            }
            let right = self.get(rhs);
            if self.options.contains_id(opt!("nounset")) && (!set || right.is_none()) {
                let missing = if !set { name } else { rhs };
                return Err(self.missing_parameter(missing));
            }
            if !set {
                data = Data::default();
            } else {
                let left = data.fields();
                data = Data::Array(match right {
                    Some(right) => zip_fields(left, right.fields(), repeat)?,
                    None => left,
                });
            }
        } else if let Some(n) = rest.strip_prefix(":|").or_else(|| rest.strip_prefix(":*")) {
            if !n.is_empty() && !params::identifier(n) {
                return Err(Fault::error(format!("not an identifier: {n}")));
            }
            if !set && self.options.contains_id(opt!("nounset")) {
                return Err(self.missing_parameter(name));
            }
            let intersect = rest.starts_with(":*");
            // Only an ordinary array has elements to compare with.
            let values: HashSet<_> = match self.get(n) {
                Some(Data::Array(values)) => values.into_iter().collect(),
                _ => HashSet::new(),
            };
            match &mut data {
                // What stands for a part that is not there is no element.
                _ if !set => {}
                Data::Array(words) => words.retain(|word| values.contains(word) == intersect),
                Data::Scalar(word) if values.contains(word) != intersect => word.clear(),
                _ => {}
            }
        } else if let Some(raw) = rest.strip_prefix(":/") {
            if !set && self.options.contains_id(opt!("nounset")) {
                return Err(self.missing_parameter(name));
            }
            let (pattern, repl) = self.parameter_pattern(
                raw,
                fds,
                PatternUse::Replacement {
                    quoted: quotes_stay,
                },
            )?;
            let pattern = compile_match(self, &pattern)?;
            let array = matches!(data, Data::Array(_));
            let mut fields = data.fields();
            for value in fields.iter_mut().filter(|_| !untouched) {
                let subject = pattern::Subject::new(value);
                if self
                    .match_at(&pattern, &subject, 0, pattern::End::Full, fds)?
                    .is_some()
                {
                    *value = self.scalar_in_mode(repl, fds, operand)?;
                }
            }
            data = if array {
                Data::Array(fields)
            } else {
                Data::Scalar(fields.concat())
            };
        } else if let Some(pat) = rest.strip_prefix(":#").or_else(|| rest.strip_prefix(":%")) {
            // `:##` and `:%%` are the same: the whole element has to match.
            let pat = pat.strip_prefix(&rest[1..2]).unwrap_or(pat);
            if !set && self.options.contains_id(opt!("nounset")) {
                return Err(self.missing_parameter(name));
            }
            let p = self.pattern_in_mode(pat, fds, Mode::ParameterPattern)?;
            let p = compile_match(self, &p)?;
            let array = matches!(data, Data::Array(_));
            let mut selected = Vec::new();
            for value in data.fields() {
                if untouched {
                    selected.push(value);
                    continue;
                }
                let matched = self.match_pattern(&p, &value, fds)?;
                if flags.contains(['B', 'E', 'N']) || !array && flags.contains('R') {
                    let subject = pattern::Subject::new(&value);
                    let span = if matched { 0..subject.len() } else { 0..0 };
                    selected.push(match_fields(&subject, span, &flags));
                } else if matched == flags.contains('M') {
                    selected.push(value);
                }
            }
            data = if array {
                Data::Array(selected)
            } else {
                Data::Scalar(selected.concat())
            };
        } else if rest.starts_with(['#', '%', '/']) {
            let op = rest.as_bytes()[0];
            let longest = rest.as_bytes().get(1) == Some(&op);
            let pat = &rest[1 + usize::from(longest)..];
            let at_head = op == b'/' && pat.starts_with('#');
            let pat = &pat[usize::from(at_head)..];
            let at_tail = op == b'/' && pat.starts_with('%');
            let pat = &pat[usize::from(at_tail)..];
            let (pat, repl) = self.parameter_pattern(
                pat,
                fds,
                if op == b'/' {
                    PatternUse::Replacement {
                        quoted: quotes_stay,
                    }
                } else {
                    PatternUse::Word
                },
            )?;
            if !set && self.options.contains_id(opt!("nounset")) {
                return Err(self.missing_parameter(name));
            }
            let pat = compile_match(self, &pat)?;
            // zsh tries an empty match before scanning forward for the
            // shortest substring. The regular scan still starts at zero.
            // Global replacement visits each boundary only once.
            let shortest_forward =
                flags.contains('S') && !longest && !at_head && !at_tail && op != b'%';
            if shortest_forward && occurrence > 1 && pat.matches(b"") {
                occurrence -= 1;
            }
            let scalar = matches!(&data, Data::Scalar(_));
            let mut values = data.fields();
            for value in values.iter_mut().filter(|_| !untouched) {
                let subject = pattern::Subject::new(value);
                let count = subject.len();
                let replacement_end = if flags.contains('S') {
                    pattern::End::Shortest
                } else {
                    pattern::End::Longest
                };
                if at_head || at_tail {
                    let range = if at_head && at_tail {
                        self.match_at(&pat, &subject, 0, pattern::End::Full, fds)?
                            .map(|end| 0..end)
                    } else if at_head {
                        self.match_at(&pat, &subject, 0, replacement_end, fds)?
                            .map(|end| 0..end)
                    } else {
                        let mut found = None;
                        for step in 0..=count {
                            let start = if flags.contains('S') {
                                count - step
                            } else {
                                step
                            };
                            if self
                                .match_at(&pat, &subject, start, pattern::End::Full, fds)?
                                .is_some()
                            {
                                found = Some(start..count);
                                break;
                            }
                        }
                        found
                    };
                    if let Some(range) = range {
                        *value = [
                            subject.slice(0..range.start),
                            &self.scalar_in_mode(repl, fds, operand)?,
                            subject.slice(range.end..count),
                        ]
                        .concat();
                    }
                } else if op == b'/' {
                    let mut out = vec![];
                    let mut i = 0;
                    let mut skip = occurrence - 1;
                    let mut replaced = false;
                    loop {
                        let matched = self.match_at(&pat, &subject, i, replacement_end, fds)?;
                        if let Some(end) = matched {
                            if skip > 0 && longest && end == i && i < count {
                                // An empty match is found again at the same
                                // place until none has to be left out.
                                skip = 0;
                            }
                            if skip > 0 {
                                skip -= 1;
                                // Only global searches skip the entire span.
                                if longest && end > i {
                                    out.extend(subject.slice(i..end));
                                }
                            } else {
                                out.extend(self.scalar_in_mode(repl, fds, operand)?);
                                replaced = true;
                                if !longest {
                                    out.extend(subject.slice(end..count));
                                    break;
                                }
                            }
                        }
                        if i == count {
                            break;
                        }
                        if let Some(end) = matched.filter(|&end| longest && end > i) {
                            i = end;
                        } else {
                            out.extend(subject.slice(i..i + 1));
                            i += 1;
                        }
                        // A scan may find its first match at the end, but
                        // consuming the last character ends a global match.
                        if longest && matched.is_some() && i == count {
                            break;
                        }
                    }
                    // The empty text at the end counts once more, and what
                    // replaces it stands at the start.
                    if !replaced
                        && skip == 0
                        && !longest
                        && !flags.contains('S')
                        && occurrence > 1
                        && pat.matches(b"")
                    {
                        out.splice(0..0, self.scalar_in_mode(repl, fds, operand)?);
                    }
                    *value = out;
                } else {
                    let substring = flags.contains('S');
                    let end = if op == b'%' && !substring {
                        pattern::End::Full
                    } else if longest {
                        pattern::End::Longest
                    } else {
                        pattern::End::Shortest
                    };
                    let last_start = if op == b'#' && !substring { 0 } else { count };
                    let reverse = op == b'%' && (substring || !longest);
                    let mut matched = None;
                    // A later match at the end leaves out the empty one, unless
                    // that is all there is.
                    let mut fallback = None;
                    let mut remaining = if substring { occurrence } else { 1 };
                    for offset in 0..=last_start {
                        let start = if reverse { count - offset } else { offset };
                        if let Some(stop) = self.match_at(&pat, &subject, start, end, fds)? {
                            if reverse && !substring && offset == 0 && occurrence > 1 {
                                fallback = Some(start..stop);
                                continue;
                            }
                            // Of too few in a text the last one is taken.
                            if reverse && substring && offset > 0 && fallback.is_none() {
                                fallback = Some(start..stop);
                            }
                            remaining -= 1;
                            if remaining == 0 {
                                matched = Some(start..stop);
                                break;
                            }
                        }
                    }
                    let matched = matched.or(fallback).unwrap_or(0..0);
                    *value = match_fields(&subject, matched, &flags);
                }
            }
            data = if scalar {
                Data::Scalar(values.concat())
            } else {
                Data::Array(values)
            };
        } else if rest.is_empty() || rest.starts_with(':') {
            if exists {
                if offset && let Data::Array(words) = data {
                    offset_words = Some(words);
                }
                data = Data::Scalar(if set { b"1".into() } else { b"0".into() });
            } else if !set && self.options.contains_id(opt!("nounset")) {
                let target = &target[..end_of_name.unwrap_or(target.len())];
                return Err(self.missing_parameter(target));
            }
            if offset && rest.len() > 1 {
                let text = &rest[1..];
                let end = colon_after(text);
                let off = &text[..end];
                // A letter after the next colon starts the modifiers.
                let (len, tail) = match text[end..].strip_prefix(':') {
                    None => (None, ""),
                    Some(len)
                        if len.is_empty()
                            || len.starts_with(|c: char| c.is_ascii_alphabetic() || c == '&') =>
                    {
                        (None, &text[end..])
                    }
                    Some(len) => {
                        let stop = colon_after(len);
                        (Some(&len[..stop]), &len[stop..])
                    }
                };
                rest = tail;
                // Single quotes stay here without double quotes around them too.
                let operand = if quotes_stay { operand } else { Mode::HereDoc };
                let off = self.scalar_in_mode(off, fds, operand)?;
                let mut offset = self.math(&String::from_utf8_lossy(&off))?.integer();
                // Quoted words are counted as an array and joined below.
                let scalar = offset_words.is_none() && matches!(data, Data::Scalar(_));
                let mut fields = if let Some(words) = offset_words.take() {
                    quoted_offset = true;
                    words
                } else if scalar {
                    params::characters(&std::mem::take(&mut data).scalar())
                } else {
                    std::mem::take(&mut data).fields()
                };
                // Positional slices count from $1, with $0 included only for
                // offset zero. Negative offsets still count from the end.
                if !scalar && matches!(name, "@" | "*" | "argv") {
                    if offset == 0 {
                        fields.insert(0, self.argzero.clone());
                    } else if offset > 0 {
                        offset -= 1;
                    }
                }
                let size = fields.len() as i64;
                let start = if offset < 0 {
                    size.saturating_add(offset)
                } else {
                    offset
                }
                .clamp(0, size);
                let stop = if let Some(l) = len {
                    // zsh reads a length that does not parse as the start of
                    // modifiers, so a malformed one is an unknown modifier.
                    let l = self.scalar_in_mode(l, fds, operand).map_err(|e| {
                        if e.message == "bad substitution" {
                            let c = l.chars().next().unwrap_or_default();
                            Fault::error(format!("unrecognized modifier `{c}'"))
                        } else {
                            e
                        }
                    })?;
                    let n = self.math(&String::from_utf8_lossy(&l))?.integer();
                    if n < 0 {
                        size.saturating_add(n)
                    } else {
                        start.saturating_add(n)
                    }
                } else {
                    size
                };
                if stop < start {
                    return Err(Fault::error(format!(
                        "substring expression: {stop} < {start}"
                    )));
                }
                let slice = fields[start as usize..stop.min(size) as usize].to_vec();
                if quoted_offset {
                    offset_words = Some(slice);
                } else {
                    data = if scalar {
                        solid = false;
                        Data::Scalar(slice.concat())
                    } else {
                        Data::Array(slice)
                    };
                }
            }
            if rest.starts_with(':') {
                let mut array = matches!(data, Data::Array(_));
                let mut values = data.fields();
                let live = rest.contains(|c| c == '&' || modifiers::LIVE.contains(c));
                inserted = live.then(|| {
                    ('\u{e000}'..='\u{f8ff}')
                        .find(|&c| {
                            let text = c.to_string();
                            !rest.contains(c)
                                && !values
                                    .iter()
                                    .any(|v| v.windows(3).any(|v| v == text.as_bytes()))
                        })
                        .unwrap_or('\u{f8ff}')
                });
                // An extension and unquoting are made anew from the bare text.
                // An empty word that was quoted is a mark in zsh, which is text
                // to the modifiers. The word stays as long as it has the mark.
                let mut empty = Vec::new();
                if solid {
                    empty.extend(values.iter().map(Vec::is_empty));
                }
                for (value, _) in values.iter_mut().zip(&empty).filter(|(_, empty)| **empty) {
                    value.extend(EMPTY_WORD.encode_utf8(&mut [0; 4]).bytes());
                }
                self.apply_modifiers(rest, &mut values, operand, inserted, fds)?;
                for (value, empty) in values.iter_mut().zip(&empty) {
                    let marked = *empty && has_marker(value, EMPTY_WORD);
                    if marked {
                        *value = without_marker(value, EMPTY_WORD);
                    }
                    emptied.push(!marked);
                }
                // What a replacement inserts is expanded with the text around it,
                // except in the one word that double quotes make.
                inserted = inserted.filter(|&c| values.iter().any(|v| has_marker(v, c)));
                expands = !explicitly_quoted || syntax.nested || array;
                if let Some(active) = inserted {
                    let quotes = flags.matches('q').count();
                    let divided = split.as_ref().is_some_and(|sep: &Vec<u8>| {
                        values.iter().any(|v| {
                            let v = without_marker(v, active);
                            sep.is_empty() || v.windows(sep.len()).any(|w| w == sep)
                        })
                    });
                    let as_text = length
                        || divided
                        || quotes > 1
                        || flags.contains("q-")
                        || flags.contains("q+")
                        || flags.contains(['#', 'V', 'Q', 'z', '%', 'b', 'e', 'D']);
                    if as_text {
                        values
                            .iter_mut()
                            .for_each(|v| *v = without_marker(v, active));
                        inserted = None;
                    } else if left_pad.is_some() || right_pad.is_some() {
                        let mut words = Vec::new();
                        for value in values {
                            let fields =
                                self.replaced(value, active, context, syntax.leading, fds)?;
                            words.extend(fields.into_iter().map(|field| field.bytes));
                        }
                        values = words;
                        array |= values.len() > 1;
                        inserted = None;
                    }
                }
                data = if array {
                    Data::Array(values)
                } else {
                    Data::Scalar(values.concat())
                };
            }
        } else {
            return Err(Fault::error("bad substitution"));
        }
        for pad in [&mut left_pad, &mut right_pad] {
            pad.take_if(|pad| pad.width == 0);
        }
        let multibyte = self.options.contains_id(opt!("multibyte"));
        if flags.contains('#') {
            let scalar = matches!(data, Data::Scalar(_));
            let mut values = data.fields();
            let ascii = multibyte && self.ascii_locale();
            for v in &mut values {
                let notices = self.math_notices.len();
                let code = self.math(&String::from_utf8_lossy(v)).map(|n| n.integer());
                // Without X nothing that is wrong with the number is reported.
                if !flags.contains('X') {
                    self.math_notices.truncate(notices);
                }
                match code {
                    Ok(n) if multibyte && n > 127 => {
                        let code = n as u32;
                        let found = char::from_u32(code).filter(|_| !ascii);
                        // zsh has more characters than Unicode, up to 31 bits,
                        // but none for the halves of a surrogate pair.
                        let none = ascii || matches!(code, 0xd800..0xe000 | 0x8000_0000..);
                        *v = match found {
                            Some(c) => c.to_string().into_bytes(),
                            None if none && flags.contains('X') => {
                                return Err(Fault::error("character not in range"));
                            }
                            // The low byte stands for what is no character.
                            None => vec![n as u8],
                        };
                    }
                    Ok(n) => *v = vec![n as u8],
                    Err(e) if flags.contains('X') => return Err(e),
                    Err(_) => v.clear(),
                }
            }
            data = if scalar {
                Data::Scalar(values.concat())
            } else {
                Data::Array(values)
            };
        }
        let width_mode = if multibyte {
            flags.matches('m').count()
        } else {
            0
        };
        if length {
            let ifs = self.ifs();
            let characters = |bytes: &[u8]| {
                if width_mode == 0 {
                    scalar_length(bytes, multibyte)
                } else {
                    measured_width(&padding_chars(bytes, true), width_mode)
                }
            };
            let unit = flags.chars().rev().find(|c| matches!(c, 'c' | 'w' | 'W'));
            let length = match (unit, &data) {
                (Some(flag @ ('w' | 'W')), Data::Scalar(text)) => {
                    word_count(text, split.as_deref(), &ifs, flag == 'W')
                }
                (Some(flag @ ('w' | 'W')), Data::Array(words)) => words
                    .iter()
                    .map(|v| word_count(v, split.as_deref(), &ifs, flag == 'W'))
                    .sum(),
                (_, Data::Scalar(text)) => characters(text),
                (Some(_), Data::Array(words)) => {
                    let sep = join
                        .as_deref()
                        .map_or(1, |sep| scalar_length(sep, multibyte));
                    words.iter().map(|word| characters(word)).sum::<usize>()
                        + sep * words.len().saturating_sub(1)
                }
                (_, data) => data.length(),
            };
            data = Data::Scalar(length.to_string().into_bytes());
            solid = false;
        }
        // A nested expansion stays an array for the outer one even when it has
        // one word or none.
        let mut listed = !matches!(data, Data::Scalar(_));
        let mut array = listed;
        let mut fields = data.fields();
        if array && fields.is_empty() && spread == Spread::Joinable && !rc_expand {
            fields.push(Vec::new());
            array = false;
            solid = false;
        } else if fields.len() == 1 {
            array = false;
        }
        let splits = !single && (split_words || split.is_some());
        if quoted_offset
            && (!apart || join.is_some() || splits && (split.is_some() || forced_apart))
        {
            fields = offset_words.unwrap_or_default();
            array = true;
        }
        let sep = if !array {
            None
        } else if join.is_some() || !apart && (single || splits || quoted_offset) {
            Some(join.clone().unwrap_or_else(|| self.join_separator()))
        } else if splits && (split.is_some() || forced_apart) {
            // Joined with what divides them again, the words are split one by one.
            Some(
                split
                    .clone()
                    .filter(|_| forced_apart)
                    .unwrap_or_else(|| self.join_separator()),
            )
        } else {
            None
        };
        if let Some(sep) = sep {
            let separators = fields.len().saturating_sub(1);
            let joined_len = fields
                .iter()
                .fold(sep.len().saturating_mul(separators), |n, item| {
                    n.saturating_add(item.len())
                });
            if !room(joined_len) {
                return Err(Fault::error("array expansion too large"));
            }
            if pattern_join && !splits {
                syntax.mark_separators(&fields, &sep, &flags)?;
            }
            fields = vec![fields.join(sep.as_slice())];
            array = false;
        }
        let mut fields: Vec<Field> = fields
            .into_iter()
            .enumerate()
            .map(|(i, bytes)| Field {
                keep: solid && bytes.is_empty() && emptied.get(i) != Some(&true),
                bytes,
                syntax: Vec::new(),
            })
            .collect();
        if splits && !array {
            let text = fields.pop().unwrap_or_default();
            fields = if let Some(sep) = &split {
                split_at(&text.bytes, sep)
            } else {
                split_at_ifs(&text.bytes, &self.ifs(), multibyte)
            };
            if fields.is_empty() {
                fields.push(text);
            }
            array = fields.len() > 1;
            if array {
                spread = if apart {
                    Spread::Joinable
                } else {
                    Spread::Split
                };
            }
        }
        if single || splits || quoted_offset || join.is_some() {
            listed = array;
        }
        for Field {
            bytes: field, keep, ..
        } in &mut fields
        {
            if flags.contains('C') {
                let mut out = Vec::new();
                let mut start = true;
                for chunk in field.utf8_chunks() {
                    for c in chunk.valid().chars() {
                        if c.is_alphanumeric() {
                            let letter = if start {
                                c.to_uppercase().next()
                            } else {
                                c.to_lowercase().next()
                            };
                            out.extend(letter.unwrap_or(c).encode_utf8(&mut [0; 4]).bytes());
                            start = false;
                        } else {
                            out.extend(c.encode_utf8(&mut [0; 4]).bytes());
                            if c.is_control()
                                || unicode_width::UnicodeWidthChar::width(c) != Some(0)
                            {
                                start = true;
                            }
                        }
                    }
                    if !chunk.invalid().is_empty() {
                        out.extend(chunk.invalid());
                        start = true;
                    }
                }
                *field = out;
            }
            if flags.contains('U') {
                *field = convert_case(field, true);
            }
            if flags.contains('L') {
                *field = convert_case(field, false);
            }
            if let Some(key_flags) = &getkeys {
                let mut decoded = Vec::new();
                output::decode_escapes(
                    field,
                    &mut decoded,
                    output::EscapeMode::Parameter(key_flags),
                );
                *field = decoded;
            }
            if flags.contains('%') {
                let text = String::from_utf8_lossy(field);
                *field = if flags.matches('%').count() > 1 {
                    self.expand_prompt(text.into_owned(), fds)
                } else {
                    self.expand_prompt_percent(&text, fds)
                }
                .into_bytes();
            }
            if quote_level < 0 {
                *field = unquote(field, flags.contains('X'))?;
            }
            // These make a new text of the word, without the mark.
            *keep &= !flags.contains(['%', 'Q']);
            if quote_level > 0 {
                let extended = self.options.contains_id(opt!("extendedglob"));
                *field = match quoting {
                    Quoting::None => std::mem::take(field),
                    // The mark of an empty word needs no quotes.
                    Quoting::Backslash if *keep => Vec::new(),
                    Quoting::Backslash => quote_around(field, inserted, |text, start| {
                        if start {
                            quote_parameter(text, extended, "")
                        } else {
                            quote_parameter_run(text, extended, false, "")
                        }
                    }),
                    Quoting::Single | Quoting::Past => single_quoted(field),
                    Quoting::Double => {
                        let mut quoted = vec![b'"'];
                        for &b in field.iter() {
                            if b"\\\"\x60$".contains(&b)
                                || b == b'!' && self.options.contains_id(opt!("banghist"))
                            {
                                quoted.push(b'\\');
                            }
                            quoted.push(b);
                        }
                        quoted.push(b'"');
                        quoted
                    }
                    Quoting::Dollars => dollar_quote(field, false),
                    Quoting::Optional => minimal_quotes(field, extended),
                    Quoting::Readable => display_quoted_bits(
                        field,
                        extended,
                        self.options.contains_id(opt!("rcquotes")),
                        self.options.contains_id(opt!("printeightbit")),
                    ),
                    Quoting::Pattern => field
                        .iter()
                        .flat_map(|&b| {
                            pattern::QUOTE_META
                                .contains(&b)
                                .then_some(b'\\')
                                .into_iter()
                                .chain([b])
                        })
                        .collect(),
                };
            }
            if flags.contains('D') && !field.is_empty() {
                let original = field.clone();
                self.abbreviate_directory_stack(std::slice::from_mut(field));
                let extended = self.options.contains_id(opt!("extendedglob"));
                if *field == original {
                    *field = quote_parameter(field, extended, "");
                } else {
                    let suffix = field.iter().position(|&b| b == b'/').unwrap_or(field.len());
                    let quoted = quote_parameter_run(&field[suffix..], extended, false, "");
                    field.truncate(suffix);
                    field.extend(quoted);
                }
            }
            *keep &= !flags.contains(['V', 'b']);
            if flags.contains('V') {
                let mut visible = vec![];
                for ch in params::characters(field) {
                    if ch.len() > 1 {
                        visible.extend(ch);
                        continue;
                    }
                    let mut b = ch[0];
                    if b >= 128 {
                        if self.options.contains_id(opt!("printeightbit")) {
                            visible.push(b);
                            continue;
                        }
                        visible.extend(b"\\M-");
                        b -= 128;
                    }
                    if b == b'\n' || b == b'\t' {
                        visible.extend([b'\\', if b == b'\n' { b'n' } else { b't' }]);
                    } else if b < 32 || b == 127 {
                        visible.extend([b'^', if b == 127 { b'?' } else { b + 64 }]);
                    } else {
                        visible.push(b);
                    }
                }
                *field = visible;
            }
        }
        if flags.contains('z') {
            let mut words = vec![];
            for value in &fields {
                let source = zeta_parse::decode_source(&value.bytes);
                for word in zeta_parse::parameter_words_with_options(
                    &source,
                    &lex_flags,
                    self.parser_options(),
                ) {
                    words.push(Field {
                        bytes: word::bytes(word, source.encoding()),
                        ..Field::default()
                    });
                }
            }
            if words.is_empty() {
                words.push(Field::default());
            }
            fields = words;
            array = fields.len() > 1;
            if array {
                listed = true;
                spread = if apart {
                    Spread::Joinable
                } else {
                    Spread::Split
                };
            }
        }
        if single && array {
            let sep = self.join_separator();
            let words: Vec<_> = fields.into_iter().map(|field| field.bytes).collect();
            fields = vec![Field {
                bytes: words.join(sep.as_slice()),
                ..Field::default()
            }];
            array = false;
            listed = false;
        }
        if flags.contains('A') && !array {
            array = true;
            listed = true;
        }
        if array && flags.contains('u') {
            let mut seen = HashSet::new();
            fields.retain(|f| seen.insert(f.bytes.clone()));
        }
        // One word or none of an array skips what follows.
        let done = array && fields.len() < 2 && !rc_expand;
        if array && !done && flags.contains(['o', 'O', 'i', 'n']) {
            if !flags.contains('a') {
                let numeric = flags.contains('n');
                let insensitive = flags.contains('i');
                match (numeric, insensitive) {
                    (true, true) => fields.sort_by(|a, b| {
                        glob::numeric_cmp(
                            &a.order().to_ascii_lowercase(),
                            &b.order().to_ascii_lowercase(),
                            signed_sort,
                        )
                    }),
                    (true, false) => {
                        fields.sort_by(|a, b| glob::numeric_cmp(a.order(), b.order(), signed_sort));
                    }
                    (false, true) => fields.sort_by_cached_key(|s| s.order().to_ascii_lowercase()),
                    (false, false) => fields.sort_by(|a, b| a.order().cmp(b.order())),
                }
            }
            if flags.contains('O') {
                fields.reverse();
            }
        }
        if !done && (left_pad.is_some() || right_pad.is_some()) {
            for Field {
                bytes: field,
                keep,
                syntax: marks,
            } in &mut fields
            {
                let mut text = padding_chars(field, multibyte);
                if *keep && text.is_empty() {
                    // The mark that zsh puts in such a word takes a column.
                    text.push(Vec::new());
                }
                let text_width = measured_width(&text, width_mode);
                let width = left_pad.as_ref().map_or(0, |p| p.width)
                    + right_pad.as_ref().map_or(0, |p| p.width);
                if text_width == width {
                    continue;
                }
                let left_width = if left_pad.is_some() && right_pad.is_some() {
                    text_width / 2
                } else if left_pad.is_some() {
                    text_width
                } else {
                    0
                };
                let middle = match (&left_pad, &right_pad) {
                    (_, None) => text.len(),
                    (Some(pad), _) if pad.width < left_width => {
                        let skip = padding_end(&text, left_width - pad.width, width_mode);
                        skip + padding_end(&text[skip..], pad.width, width_mode)
                    }
                    _ => padding_end(&text, left_width, width_mode),
                };
                field.clear();
                if let Some(pad) = &left_pad {
                    pad.append(field, &text[..middle], left_width, true, width_mode)?;
                    let kept = text[..middle].iter().map(Vec::len).sum();
                    if pad.active {
                        let end = field.len().saturating_sub(kept);
                        marks.extend((0..end).filter(|&i| pattern::subst_meta(field, i)));
                    }
                }
                if let Some(pad) = &right_pad {
                    let kept: usize = text[middle..].iter().map(Vec::len).sum();
                    let start = field.len() + kept;
                    pad.append(
                        field,
                        &text[middle..],
                        text_width - left_width,
                        false,
                        width_mode,
                    )?;
                    if pad.active {
                        let end = field.len();
                        marks.extend((start..end).filter(|&i| pattern::subst_meta(field, i)));
                    }
                }
            }
        }
        if !done && flags.contains('e') {
            let mut expanded = Vec::new();
            for field in fields {
                // (e) substitutes references in text. Quotes in that text
                // are literal, even when the outer expansion can yield an array.
                let nested_mode = if single || explicitly_quoted && !forced_apart {
                    Mode::HereDoc
                } else {
                    Mode::EvalArgument
                };
                let words =
                    self.fields(&String::from_utf8_lossy(&field.bytes), fds, nested_mode)?;
                array |= words.len() != 1;
                expanded.extend(words.into_iter().map(|word| Field {
                    bytes: word.bytes,
                    ..Field::default()
                }));
            }
            fields = expanded;
        }
        if let Some(active) = inserted {
            if expands {
                let mut words = Vec::new();
                for field in fields {
                    words.extend(self.replaced(
                        field.bytes,
                        active,
                        context,
                        syntax.leading,
                        fds,
                    )?);
                }
                array |= words.len() > 1;
                if array && !quoted {
                    words.retain(|word| word.keep || !word.bytes.is_empty());
                }
                if !explicitly_quoted && !syntax.nested {
                    syntax.operand = Some(words.clone());
                }
                fields = words;
            } else {
                fields
                    .iter_mut()
                    .for_each(|v| v.bytes = without_marker(&v.bytes, active));
            }
        }
        let list = array || syntax.nested && listed;
        if explicitly_quoted && spread != Spread::Split && (!array || fields.len() > 1) {
            fields.iter_mut().for_each(|field| field.keep = true);
        }
        if !syntax.nested && fields.iter().any(|field| !field.syntax.is_empty()) {
            syntax.operand = Some(fields.clone());
        }
        let data = if list {
            if syntax.nested {
                fields.retain(|field| field.keep || !field.bytes.is_empty());
            }
            syntax.keeps = Some(fields.iter().map(|field| field.keep).collect());
            Data::Array(fields.into_iter().map(|field| field.bytes).collect())
        } else {
            if fields.iter().any(|field| field.keep) {
                syntax.keeps = Some(vec![true]);
            }
            Data::Scalar(fields.into_iter().flat_map(|field| field.bytes).collect())
        };
        if defer_indirect {
            syntax.reference = Some(data.fields());
            return Ok(Data::default());
        }
        Ok(data)
    }

    /// What `(t)` says of the parameter `name`, whose value is `data`.
    fn parameter_type(&self, name: &str, data: Option<&Data>) -> Option<Vec<u8>> {
        // Only a declaration gives an unset parameter a type.
        if name.starts_with(|c: char| c.is_ascii_digit()) && name != "0" {
            // A position is an element of `argv`, given or not.
            return Some(b"array-special".to_vec());
        }
        if data.is_none() && !self.variables.get(name).is_some_and(|p| p.declared) {
            return None;
        }
        // A reference to a live table has the table's type in (t).
        if self
            .variables
            .get(name)
            .is_some_and(|p| p.reference_depth.is_some())
            && let Ok((target, None)) = self.reference_binding(name)
            && self.table_parameter(&target).is_some()
        {
            return Some(self.listed_binding_type(&target).into_bytes());
        }
        Some(self.listed_binding_type(name).into_bytes())
    }

    /// Go on after an error that zsh forgets because of what follows.
    fn forgive(&mut self, error: Fault, rest: &str, named: bool, flags: &str) -> Result<()> {
        let reported = flags.contains('X');
        if error.fatal || self.jump.is_some() || !forgets_error(rest, named, reported) {
            return Err(error);
        }
        self.forget(error);
        Ok(())
    }

    /// The words of a plain value, and which of them stay when they are empty.
    fn parameter_words(
        mut data: Data,
        spread: Spread,
        quoted: bool,
        solid: bool,
        syntax: &mut ParameterSyntax,
    ) -> Data {
        let keep = quoted && spread != Spread::Split || solid;
        if syntax.nested {
            if let Data::Array(words) = &mut data
                && !keep
            {
                words.retain(|word| !word.is_empty());
            }
            if keep {
                syntax.keeps = Some(Vec::new());
            }
        } else if let Data::Array(words) = &data {
            syntax.keeps = Some(vec![keep; words.len()]);
        } else if solid {
            syntax.keeps = Some(vec![true]);
        }
        data
    }

    /// Whether `$name[sub]` keeps its subscript as text, for it holds more
    /// than a range. The first two indexes are evaluated.
    fn leaves_subscript(&mut self, name: &str, sub: &str, fds: &Descriptors) -> Result<bool> {
        if !params::overlong_subscript(sub) {
            return Ok(false);
        }
        let name = name.trim_start_matches(['#', '+']);
        let data = self.parameter_table(name, false).unwrap_or_default();
        if matches!(data, Data::Association(_)) {
            return Ok(false);
        }
        self.reach(&data, sub, Want::Default, fds)?;
        Ok(true)
    }

    /// The text that names a parameter, where the name in it ends, and the
    /// value of that parameter.
    fn indirect_value(
        &mut self,
        value: Option<Data>,
        flags: &str,
        fds: &Descriptors,
    ) -> Result<(String, usize, Option<Data>)> {
        // A name reference is parsed as a parameter token. Text following
        // that token in a joined nested expansion is outside the reference.
        let sep = self.join_separator();
        let raw = value.unwrap_or_default().fields().join(sep.as_slice());
        let raw = String::from_utf8_lossy(&raw);
        let end = raw
            .find(|c: char| c != '.' && c != '_' && !c.is_alphanumeric())
            .unwrap_or(raw.len());
        let end = if raw[..end].contains('.') && params::identifier(&raw[..end]) {
            end
        } else {
            self.name_len(&raw)
        };
        let want = Want::from_flags(flags);
        let k = &raw[..end];
        let tail = &raw[end..];
        let mut name_end = end;
        let value = if tail.starts_with('[') {
            let length = subscript_end(tail, self.encoding)?;
            name_end += length;
            let index = &tail[1..length - 1];
            if matches!(k, "mapfile" | ".zle.sgr" | ".zle.esc")
                && !index.starts_with('(')
                && !matches!(index, "*" | "@")
                && !self.variables.contains_key(k)
                && self.modules.resolve('p', k)
            {
                let key = self.association_key(index, fds)?;
                match k {
                    "mapfile" => self.mapfile_read(&key, fds),
                    ".zle.sgr" => self.hlgroup_sgr(&key),
                    _ => self.hlgroup_esc(&key),
                }
                .map(Data::Scalar)
            } else {
                self.get(k)
                    .map(|v| self.subscript_as(v, index, want, fds, &mut Data::default()))
                    .transpose()?
                    .flatten()
            }
        } else {
            let keys_only = flags.contains('k') && !flags.contains('v');
            self.parameter_table(k, keys_only)
        };
        Ok((raw.into_owned(), name_end, value))
    }

    fn parameter_flag_string(&mut self, raw: &str, escapes: bool) -> Vec<u8> {
        if escapes && let Some(name) = raw.strip_prefix('$').filter(|n| params::identifier(n)) {
            return self.get(name).unwrap_or_default().scalar();
        }
        let bytes = word::bytes(raw, self.encoding);
        if !escapes {
            return bytes;
        }
        let mut decoded = Vec::new();
        output::escapes(&bytes, &mut decoded, false);
        decoded
    }

    pub(super) fn part_end(&self, text: &str) -> Result<usize> {
        zeta_parse::word_part_end(text, self.encoding).map_err(|e| Fault::error(e.message))
    }

    /// Expand what stands behind `active` in the result of a modifier. A name
    /// goes on into the text that follows the replacement.
    fn replaced(
        &mut self,
        value: Vec<u8>,
        active: char,
        mode: Mode,
        leading: bool,
        fds: &Descriptors,
    ) -> Result<Vec<Field>> {
        let source = zeta_parse::decode_source(&value);
        let marker = active.to_string();
        // Without valid UTF-8 the bytes of the marker are characters.
        let marker = if source.contains(active) {
            marker
        } else {
            marker.bytes().map(char::from).collect()
        };
        if !source.contains(&marker) {
            drop(source);
            return Ok(vec![Field {
                bytes: value,
                ..Field::default()
            }]);
        }
        let mut word = String::new();
        let quote = |word: &mut String, text: &str| {
            for c in text.chars() {
                if !c.is_alphanumeric() && !"_.,-!/".contains(c) {
                    word.push_str(if c == '\n' { "$'\\n" } else { "\\" });
                }
                if c == '\n' {
                    word.push('\'');
                } else {
                    word.push(c);
                }
            }
        };
        let mut parts = source.split(marker.as_str());
        quote(&mut word, parts.next().unwrap_or_default());
        for part in parts {
            let after = part.strip_prefix('$').unwrap_or_default();
            let end = if !part.starts_with(['$', '`']) {
                if word.is_empty() && !leading && part.starts_with(['~', '=']) {
                    word.push('\\');
                }
                part.chars().next().map_or(0, char::len_utf8)
            } else if part.starts_with('`') || after.starts_with(['(', '{', '[']) {
                self.part_end(part)?
            } else {
                let mut end = part.len() - after.len() + self.name_len(after);
                if end > 1 && part[end..].starts_with('[') {
                    end += subscript_end(&part[end..], self.encoding)?;
                }
                if end > 1 {
                    end += unbraced_modifiers(&part[end..]);
                }
                end
            };
            word.push_str(&part[..end]);
            quote(&mut word, &part[end..]);
        }
        Ok(self.word_fields(&word, fds, mode)?.0)
    }

    fn apply_modifiers(
        &mut self,
        mut rest: &str,
        values: &mut [Vec<u8>],
        operand: Mode,
        active: Option<char>,
        fds: &Descriptors,
    ) -> Result<()> {
        let mut budget = values.iter().map(|v| 64 * v.len()).sum::<usize>();
        budget = budget.max(16 << 20);
        let extended = self.options.contains_id(opt!("extendedglob"));
        while let Some(whole) = rest.strip_prefix(':') {
            // zsh goes back to the colon and names what stands behind it.
            let unknown = || {
                Fault::error(match whole.chars().next() {
                    Some(c) => format!("unrecognized modifier `{c}'"),
                    None => "unrecognized modifier".into(),
                })
            };
            let (prefix, raw) = ModifierPrefix::parse(whole)?;
            let repeat = match prefix.repetition {
                Repetition::UntilStable => usize::MAX,
                Repetition::Count(expr) => {
                    let expanded = self.scalar(expr, fds)?;
                    self.math(&String::from_utf8_lossy(&expanded))?
                        .integer()
                        .unsigned_abs() as usize
                }
                Repetition::Once => 1,
            };
            let m = raw.as_bytes().first().copied().ok_or_else(unknown)?;
            let (substitution, components, tail) = if matches!(m, b's' | b'S' | b'&') {
                let (sub, tail) = modifiers::Substitution::parse(raw)?;
                (
                    Some(sub.with_context(prefix.global, operand != Mode::Scalar)),
                    0,
                    tail,
                )
            } else if b"PAachtreluqQ".contains(&m) {
                let count = if matches!(m, b'h' | b't') {
                    raw[1..].bytes().take_while(u8::is_ascii_digit).count()
                } else {
                    0
                };
                let components = if count == 0 {
                    0
                } else {
                    raw[1..1 + count]
                        .parse::<usize>()
                        .map_err(|_| Fault::error("invalid component count"))?
                };
                (None, components, &raw[1 + count..])
            } else {
                return Err(unknown());
            };
            rest = tail;
            if let Some(substitution) = &substitution
                && (values.is_empty() && repeat > 0 || repeat == 1 && prefix.words.is_none())
            {
                // Prepare the substitution once for an array. Even an empty
                // array updates the expression reused by the next :s// or :&.
                substitution.apply(self, values, fds, false, active)?;
                continue;
            }
            let by_words = prefix.words.is_some();
            let mut transform = |v: &mut Vec<u8>| -> Result<()> {
                // The mark names no file, and unquoting takes it away.
                if matches!(m, b'A' | b'P' | b'Q') && v.ends_with(EMPTY_WORD_BYTES) {
                    v.truncate(v.len() - EMPTY_WORD_BYTES.len());
                    if v.is_empty() && m != b'Q' {
                        v.push(b'.');
                    }
                }
                #[cfg(windows)]
                if b"PAahtre".contains(&m) {
                    v.iter_mut()
                        .filter(|b| **b == b'\\')
                        .for_each(|b| *b = b'/');
                }
                for _ in 0..repeat {
                    // Bound work for non-converging modifiers such as :fq.
                    let before = if repeat > 1 {
                        budget = budget
                            .checked_sub(v.len() + 1)
                            .ok_or_else(|| Fault::error("modifier repetition too large"))?;
                        Some(v.clone())
                    } else {
                        None
                    };
                    match m {
                        b's' | b'S' | b'&' => substitution.as_ref().unwrap().apply(
                            self,
                            std::slice::from_mut(v),
                            fds,
                            false,
                            active,
                        )?,
                        b'c' => {
                            if let Some(command) = self.command_parameter(v) {
                                *v = command;
                            }
                        }
                        b'l' => *v = convert_case(v, false),
                        b'u' => *v = convert_case(v, true),
                        // Unlike (q), this leaves an empty value as it is, but
                        // not the empty word that `w` finds at the end.
                        b'q' if v.is_empty() && !by_words => {}
                        b'q' => {
                            *v = quote_around(v, active, |text, start| {
                                if start {
                                    quote_parameter(text, extended, "")
                                } else {
                                    quote_parameter_run(text, extended, false, "")
                                }
                            });
                        }
                        b'Q' => {
                            if let Some(active) = active {
                                *v = without_marker(v, active);
                            }
                            *v = unquote(v, false)?;
                        }
                        _ => glob::path_modifier(v, m, components, self)?,
                    }
                    if before.as_ref() == Some(v) {
                        break;
                    }
                }
                Ok(())
            };
            for v in &mut *values {
                if let Some(separator) = &prefix.words {
                    *v = separator.map_words(v, &mut transform)?;
                } else {
                    transform(v)?;
                }
            }
        }
        if !rest.is_empty() {
            return Err(Fault::error("unrecognized modifier"));
        }
        Ok(())
    }
}

/// A value between single quotes, as `(qq)` writes it.
pub(super) fn single_quoted(value: &[u8]) -> Vec<u8> {
    let mut single = Vec::with_capacity(value.len() + 2);
    single.push(b'\'');
    for &b in value {
        if b == b'\'' {
            single.extend(b"'\\''");
        } else {
            single.push(b);
        }
    }
    single.push(b'\'');
    single
}

/// Where the text in front of a colon ends, brackets and quotes being skipped.
fn colon_after(text: &str) -> usize {
    let mut depth = 0usize;
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => return at,
            _ => {}
        }
    }
    text.len()
}

/// The words between the separators of `(s)`. An empty separator divides
/// every character.
fn split_at(text: &[u8], sep: &[u8]) -> Vec<Field> {
    let word = |bytes: Vec<u8>| Field {
        bytes,
        ..Field::default()
    };
    if sep.is_empty() {
        return params::characters(text).into_iter().map(word).collect();
    }
    let mut start = 0;
    let mut out = Vec::new();
    while let Some(at) = text[start..].windows(sep.len()).position(|w| w == sep) {
        out.push(word(text[start..start + at].to_vec()));
        start += at + sep.len();
    }
    out.push(word(text[start..].to_vec()));
    out
}

/// The words between the separators in `IFS`. White space at an edge leaves an
/// empty word there, which only counts where the text around it joins it. The
/// other separators make empty words that stay.
fn split_at_ifs(text: &[u8], ifs: &[u8], multibyte: bool) -> Vec<Field> {
    let edge = |b: &u8| b" \t\n".contains(b) && ifs.contains(b);
    let ranges = split_ranges(text, ifs, &[], true, multibyte);
    let end = ranges.last().map(|range| range.end);
    let mut words = Vec::with_capacity(ranges.len() + 2);
    if text.first().is_some_and(edge) {
        words.push(Field::default());
    }
    words.extend(ranges.into_iter().map(|range| Field {
        keep: range.is_empty(),
        bytes: text[range].to_vec(),
        syntax: Vec::new(),
    }));
    if text.last().is_some_and(edge) && end != Some(text.len()) {
        words.push(Field::default());
    }
    words
}

/// Give the empty words the mark that they have in zsh.
fn mark_empty(words: &mut [Vec<u8>]) {
    for word in words.iter_mut().filter(|word| word.is_empty()) {
        word.extend(EMPTY_WORD_BYTES);
    }
}

/// Take the marks away again, and tell whether there was one.
fn unmark_empty(value: &mut Data) -> bool {
    let words = match value {
        Data::Array(words) => words.as_mut_slice(),
        Data::Scalar(word) => std::slice::from_mut(word),
        Data::Association(_) => return false,
    };
    let marked = |word: &&mut Vec<u8>| *word == EMPTY_WORD_BYTES;
    words
        .iter_mut()
        .filter(marked)
        .map(|word| word.clear())
        .count()
        > 0
}

fn has_marker(value: &[u8], marker: char) -> bool {
    let mut buffer = [0; 4];
    let marker = marker.encode_utf8(&mut buffer).as_bytes();
    value.windows(marker.len()).any(|bytes| bytes == marker)
}

/// Stands for an empty word that was quoted while modifiers work on it.
const EMPTY_WORD: char = '\u{f8fe}';
const EMPTY_WORD_BYTES: &[u8] = "\u{f8fe}".as_bytes();

/// The pieces of `value` between the marks.
fn marked_parts(value: &[u8], marker: char) -> Vec<&[u8]> {
    let mut buffer = [0; 4];
    let marker = marker.encode_utf8(&mut buffer).as_bytes();
    let mut parts = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < value.len() {
        if value[at..].starts_with(marker) {
            parts.push(&value[start..at]);
            at += marker.len();
            start = at;
        } else {
            at += 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

fn without_marker(value: &[u8], marker: char) -> Vec<u8> {
    marked_parts(value, marker).concat()
}

/// Quote `value` apart from the characters behind a mark.
fn quote_around(
    value: &[u8],
    marker: Option<char>,
    quote: impl Fn(&[u8], bool) -> Vec<u8>,
) -> Vec<u8> {
    let Some(marker) = marker.filter(|&c| has_marker(value, c)) else {
        return quote(value, true);
    };
    let mut parts = marked_parts(value, marker).into_iter();
    let first = parts.next().unwrap_or_default();
    let mut out = Vec::new();
    if !first.is_empty() {
        out = quote(first, true);
    }
    for part in parts {
        out.extend(marker.encode_utf8(&mut [0; 4]).bytes());
        let (live, text) = part.split_at(part.len().min(1));
        out.extend_from_slice(live);
        if !text.is_empty() {
            out.extend(quote(text, false));
        }
    }
    out
}

fn match_fields(
    subject: &pattern::Subject<'_>,
    span: std::ops::Range<usize>,
    flags: &str,
) -> Vec<u8> {
    let count = subject.len();
    let mut parts = Vec::new();
    if flags.contains('M') {
        parts.push(subject.slice(span.clone()).to_vec());
    }
    if flags.contains('R') || !flags.contains(['M', 'B', 'E', 'N']) {
        parts.push([subject.slice(0..span.start), subject.slice(span.end..count)].concat());
    }
    for (flag, index) in [
        ('B', span.start + 1),
        ('E', span.end + 1),
        ('N', span.len()),
    ] {
        if flags.contains(flag) {
            parts.push(index.to_string().into_bytes());
        }
    }
    parts.join(&b' ')
}

fn zip_fields(left: Vec<Vec<u8>>, right: Vec<Vec<u8>>, repeat: bool) -> Result<Vec<Vec<u8>>> {
    if repeat && (left.is_empty() || right.is_empty()) {
        return Ok(if left.is_empty() { right } else { left });
    }
    let pairs = if repeat {
        left.len().max(right.len())
    } else {
        left.len().min(right.len())
    };
    let words = || left.iter().cycle().zip(right.iter().cycle()).take(pairs);
    let size = words().fold(0usize, |n, (a, b)| n.saturating_add(a.len() + b.len()));
    if !Field::fit(pairs.saturating_mul(2), size) {
        return Err(Fault::error("array expansion too large"));
    }
    let mut out = Vec::with_capacity(pairs * 2);
    for (a, b) in words() {
        out.push(a.clone());
        out.push(b.clone());
    }
    Ok(out)
}

enum WordSeparator {
    Whitespace,
    Literal(String),
}

impl WordSeparator {
    fn map_words(
        &self,
        mut tail: &[u8],
        transform: &mut impl FnMut(&mut Vec<u8>) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let mut result = Vec::new();
        // A separator at the end has one more word behind it, an empty one.
        let open_end = match self {
            Self::Whitespace => tail.last().is_some_and(u8::is_ascii_whitespace),
            Self::Literal(s) => !s.is_empty() && tail.ends_with(s.as_bytes()),
        };
        // Preserve the separators. Other empty spans have no word to
        // transform, even when the modifier itself quotes empty strings.
        while !tail.is_empty() {
            let (end, width) = match self {
                Self::Whitespace => tail
                    .iter()
                    .position(u8::is_ascii_whitespace)
                    .map(|i| (i, 1)),
                Self::Literal(s) if !s.is_empty() => tail
                    .windows(s.len())
                    .position(|w| w == s.as_bytes())
                    .map(|i| (i, s.len())),
                Self::Literal(_) => None,
            }
            .unwrap_or((tail.len(), 0));
            let mut word = tail[..end].to_vec();
            if !word.is_empty() {
                transform(&mut word)?;
            }
            if result.len() + word.len() + width > MEMORY
                || result.try_reserve(word.len() + width).is_err()
            {
                return Err(Fault::error("modifier result too large"));
            }
            result.extend(word);
            result.extend_from_slice(&tail[end..end + width]);
            tail = &tail[end + width..];
        }
        if open_end {
            let mut word = Vec::new();
            transform(&mut word)?;
            result.extend(word);
        }
        Ok(result)
    }
}

// Parse the separator before looking for the next modifier colon, since
// the colon can itself delimit the argument of W.
fn word_modifier(raw: &str) -> Result<(Option<WordSeparator>, &str)> {
    if let Some(tail) = raw.strip_prefix('w') {
        return Ok((Some(WordSeparator::Whitespace), tail));
    }
    if let Some(tail) = raw.strip_prefix('W') {
        let mut it = tail.char_indices();
        let (_, open) = it
            .next()
            .ok_or_else(|| Fault::error("missing word separator"))?;
        let sep = flag_arg(&mut it, open)?;
        return Ok((Some(WordSeparator::Literal(sep)), it.as_str()));
    }
    Ok((None, raw))
}

enum Repetition<'a> {
    Once,
    UntilStable,
    Count(&'a str),
}

struct ModifierPrefix<'a> {
    repetition: Repetition<'a>,
    words: Option<WordSeparator>,
    global: bool,
}

impl<'a> ModifierPrefix<'a> {
    fn parse(mut raw: &'a str) -> Result<(Self, &'a str)> {
        let mut prefix = Self {
            repetition: Repetition::Once,
            words: None,
            global: false,
        };
        loop {
            if let Some(tail) = raw.strip_prefix('g') {
                prefix.global = true;
                raw = tail;
            } else if let Some(tail) = raw.strip_prefix('f') {
                prefix.repetition = Repetition::UntilStable;
                raw = tail;
            } else if let Some(tail) = raw.strip_prefix('F') {
                let mut chars = tail.char_indices();
                let (_, open) = chars
                    .next()
                    .ok_or_else(|| Fault::error("missing repetition count"))?;
                flag_arg(&mut chars, open)?;
                let tail = chars.as_str();
                let delimiter = open.len_utf8();
                prefix.repetition =
                    Repetition::Count(&raw[1 + delimiter..raw.len() - tail.len() - delimiter]);
                raw = tail;
            } else if raw.starts_with(['w', 'W']) {
                (prefix.words, raw) = word_modifier(raw)?;
            } else {
                return Ok((prefix, raw));
            }
        }
    }
}

fn unbraced_modifiers(tail: &str) -> usize {
    let mut n = 0;
    while let Some(raw) = tail[n..].strip_prefix(':') {
        let Ok((_, suffix)) = ModifierPrefix::parse(raw) else {
            break;
        };
        let Some(c) = suffix.chars().next() else {
            break;
        };
        if matches!(c, 's' | 'S' | '&') {
            let Ok((_, rest)) = modifiers::Substitution::parse(suffix) else {
                break;
            };
            n = tail.len() - rest.len();
        } else if "aAcehlPqQrtu".contains(c) {
            n += 1 + raw.len() - suffix.len() + c.len_utf8();
        } else {
            break;
        }
    }
    n
}

fn word_count(value: &[u8], separator: Option<&[u8]>, ifs: &[u8], count_empty: bool) -> usize {
    if let Some(sep) = separator {
        if sep.is_empty() {
            return params::characters(value).len().max(1);
        }
        let mut count = 1;
        let mut tail = value;
        while let Some(end) = tail.windows(sep.len()).position(|v| v == sep) {
            count += usize::from(end != 0 || count_empty);
            tail = &tail[end + sep.len()..];
        }
        return count;
    }
    let delimiters = params::characters(ifs);
    let chars = params::characters(value);
    let mut count = 0;
    let mut in_word = false;
    let mut after_nonwhite = false;
    for ch in &chars {
        if delimiters.contains(ch) {
            let whitespace = !count_empty
                && matches!(ch.as_slice(), b" " | b"\t" | b"\n")
                && !delimiters
                    .windows(2)
                    .any(|pair| pair[0] == *ch && pair[1] == *ch);
            if !whitespace {
                count += usize::from(count == 0 || after_nonwhite);
                after_nonwhite = true;
            }
            in_word = false;
        } else {
            count += usize::from(!in_word);
            in_word = true;
            after_nonwhite = false;
        }
    }
    count + usize::from(after_nonwhite)
}

// Change letter case of the valid UTF-8 runs; invalid bytes pass through unchanged.
fn convert_case(s: &[u8], upper: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for chunk in s.utf8_chunks() {
        let text = if upper {
            chunk.valid().to_uppercase()
        } else {
            chunk.valid().to_lowercase()
        };
        out.extend(text.as_bytes());
        out.extend(chunk.invalid());
    }
    out
}

pub(super) fn unquote(s: &[u8], strict: bool) -> Result<Vec<u8>> {
    let mut out = vec![];
    let mut tick = false;
    let mut quote = None;
    let mut i = 0;
    while let Some(&c) = s.get(i) {
        i += 1;
        if c == b'$'
            && quote != Some(b'\'')
            && let Some(open @ (b'(' | b'[')) = s.get(i)
            && let Ok(text) = std::str::from_utf8(&s[i + 1..])
        {
            // The text of a substitution stays. One without an end leaves
            // everything as it is.
            if *open == b'(' {
                match zeta_parse::command_sub_end(text, zeta_parse::SourceEncoding::Utf8) {
                    Ok(end) => {
                        out.extend_from_slice(&s[i - 1..i + 1 + end]);
                        i += 1 + end;
                        continue;
                    }
                    Err(_) if !strict => return Ok(s.to_vec()),
                    Err(_) => {}
                }
            } else if !strict && !text.contains(']') {
                return Ok(s.to_vec());
            }
        }
        if c == b'`' && quote != Some(b'\'') && !strict {
            tick = !tick;
        }
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && c == b'$' && s.get(i) == Some(&b'\'') {
            i += 1;
            let start = i;
            while i < s.len() && s[i] != b'\'' {
                if s[i] == b'\\' && i + 1 < s.len() {
                    i += 1;
                }
                i += 1;
            }
            if i == s.len() {
                return if strict {
                    Err(Fault::error("unmatched '"))
                } else {
                    Ok(s.to_vec())
                };
            }
            let source = zeta_lex::decode_source(&s[start..i]);
            out.extend(zeta_lex::heredoc::dollar_quoted_bytes(
                &source,
                source.encoding(),
            ));
            i += usize::from(i < s.len());
        } else if quote.is_none() && matches!(c, b'\'' | b'"') {
            quote = Some(c);
        } else if c == b'\\'
            && let Some(&next) = s.get(i)
            && (quote.is_none() || quote == Some(b'"') && b"$`\"\\\n".contains(&next))
        {
            if next != b'\n' {
                out.push(next);
            }
            i += 1;
        } else {
            out.push(c);
        }
    }
    if strict && let Some(q) = quote {
        return Err(Fault::error(format!("unmatched {}", char::from(q))));
    }
    // As in zsh, text that does not parse keeps its quotes.
    if quote.is_some() || tick {
        return Ok(s.to_vec());
    }
    Ok(out)
}

fn split_ranges(
    s: &[u8],
    ifs: &[u8],
    escaped: &[bool],
    keep_trailing: bool,
    multibyte: bool,
) -> Vec<std::ops::Range<usize>> {
    // Without MULTIBYTE every IFS byte is a separator of its own.
    let delimiters = if multibyte {
        params::characters(ifs)
    } else {
        ifs.iter().map(|&b| vec![b]).collect()
    };
    let sep = |i: usize| {
        delimiters
            .iter()
            .find(|d| {
                s[i..].starts_with(d) && !(i..i + d.len()).any(|j| escaped.get(j) == Some(&true))
            })
            .map_or(0, Vec::len)
    };
    let white = |i| i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n') && sep(i) == 1;
    let mut fields = vec![];
    let mut i = 0;
    while white(i) {
        i += 1;
    }
    while i < s.len() {
        let start = i;
        while i < s.len() && sep(i) == 0 {
            i += 1;
        }
        fields.push(start..i);
        while white(i) {
            i += 1;
        }
        let width = sep(i);
        if width != 0 {
            i += width;
            while white(i) {
                i += 1;
            }
            if keep_trailing && i == s.len() {
                fields.push(i..i);
            }
        }
    }
    fields
}

#[test]
fn scalar_lengths_follow_padding_for_multibyte_and_partial_input() {
    for bytes in [
        b"".as_slice(),
        "a猫".as_bytes(),
        b"a\xf0\x9f",
        b"a\xf0\x9fb",
        b"\xffb",
    ] {
        for multi in [false, true] {
            assert_eq!(
                scalar_length(bytes, multi),
                padding_chars(bytes, multi).len()
            );
        }
    }
}

#[cfg(test)]
#[path = "tests/d03procsubst.rs"]
mod d03procsubst;

#[cfg(test)]
#[path = "tests/e01_sh_expansion.rs"]
mod e01_sh_expansion;

#[cfg(test)]
#[path = "tests/d02_glob_in_conditions.rs"]
mod d02_glob_in_conditions;

#[cfg(test)]
#[path = "tests/expansion_differential.rs"]
mod expansion_differential;
