//! Filename generation follows zsh Src/glob.c. Paul Falstad's notice applies (LICENSE.md).
use super::{
    Data, Descriptors, Fault, Result, Shell,
    pattern::{Flags, Pattern},
    word,
};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub(super) struct Group {
    matched: bool,
    missed: bool,
    budget: ScanBudget,
}

struct ScanBudget {
    visits: usize,
    pending: usize,
    retained: usize,
    results: usize,
}

impl Default for ScanBudget {
    fn default() -> Self {
        Self {
            visits: 1_000_000,
            pending: 64 * 1024 * 1024,
            retained: 64 * 1024 * 1024,
            results: 100_000,
        }
    }
}

fn charge(remaining: &mut usize, amount: usize) -> Result<()> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or_else(|| Fault::error("glob expansion too large"))?;
    Ok(())
}

impl ScanBudget {
    fn enqueue(
        &mut self,
        todo: &mut Vec<(Cursor, Option<fs::ReadDir>)>,
        cursor: Cursor,
        entries: Option<fs::ReadDir>,
    ) -> Result<()> {
        charge(&mut self.visits, 1)?;
        charge(&mut self.pending, cursor.size())?;
        todo.push((cursor, entries));
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn recursive_globs_limit_work_before_result_selection() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("b.txt"), b"").unwrap();
    fs::write(sub.join("a.txt"), b"").unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let mut out = vec![];
    let pattern = b"**/*.txt([1])";
    for budget in [
        ScanBudget {
            visits: 1,
            ..Default::default()
        },
        ScanBudget {
            pending: 1,
            ..Default::default()
        },
        ScanBudget {
            retained: 1,
            ..Default::default()
        },
        ScanBudget {
            results: 1,
            ..Default::default()
        },
    ] {
        let mut group = Group {
            budget,
            ..Default::default()
        };
        let error = session
            .shell
            .generate(
                pattern.to_vec(),
                pattern.to_vec(),
                &mut group,
                &mut out,
                &fds,
            )
            .unwrap_err();
        assert_eq!(error.message, "glob expansion too large");
        assert!(out.is_empty());
    }
    let mut group = Group::default();
    group.budget.results = 2;
    let pattern = b"**/*.txt";
    session
        .shell
        .generate(
            pattern.to_vec(),
            pattern.to_vec(),
            &mut group,
            &mut out,
            &fds,
        )
        .unwrap();
    assert_eq!(out, [b"sub/a.txt", b"sub/b.txt"]);
}
impl Group {
    pub fn finish(self) -> Result<()> {
        if self.missed && !self.matched {
            Err(Fault::error("no match"))
        } else {
            Ok(())
        }
    }
}

#[derive(Default)]
struct Qualifiers {
    access: Vec<(u8, u32, bool)>,
    types: Vec<(u8, bool)>,
    null: bool,
    dots: bool,
    order: Vec<(SortKey, bool)>,
    mark_dirs: bool,
    before: Vec<Vec<u8>>,
    after: Vec<Vec<u8>>,
    follow_links: bool,
    alternatives: Vec<Qualifiers>,
    sizes: Vec<(std::cmp::Ordering, u64, bool)>,
    ages: Vec<Age>,
    subscript: Option<String>,
    modifiers: Vec<Modifier>,
    tests: Vec<(Vec<u8>, bool)>,
    // `Y n`: stop scanning after n matches (zsh's short-circuit). 0 is no limit.
    limit: usize,
}

enum SortKey {
    Name,
    Modified,
    Command(Vec<u8>),
}

enum Modifier {
    Path(u8, usize),
    Substitute(super::modifiers::Substitution),
}

// One m/a/c qualifier. `scale` is the unit length in seconds (a month is 30 days).
struct Age {
    kind: u8,
    scale: i64,
    comparison: std::cmp::Ordering,
    count: u64,
    negate: bool,
}

// `*(mh-1)` is modification time, in hours, age < 1. The unit sits between the
// sense letter and the comparison. A bare `m`/`a`/`c` that is not an age stays
// an unknown attribute so older diagnostics keep their wording.
fn parse_age(kind: u8, negate: bool, s: &mut &[u8]) -> Result<Option<Age>> {
    let mut rest = *s;
    let mut saw_unit = false;
    let mut unit = b'd';
    if let Some(candidate) = rest.first().copied()
        && matches!(candidate, b's' | b'm' | b'h' | b'd' | b'w' | b'M')
    {
        let after = &rest[1..];
        let commits = match after.first() {
            None | Some(b'+' | b'-') => true,
            Some(c) => c.is_ascii_digit(),
        };
        if commits {
            saw_unit = true;
            unit = candidate;
            rest = after;
        }
    }
    let comparison = match rest.first().copied() {
        Some(b'+') => {
            rest = &rest[1..];
            std::cmp::Ordering::Greater
        }
        Some(b'-') => {
            rest = &rest[1..];
            std::cmp::Ordering::Less
        }
        _ => std::cmp::Ordering::Equal,
    };
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        if saw_unit || comparison != std::cmp::Ordering::Equal {
            return Err(Fault::error("invalid age qualifier"));
        }
        return Ok(None);
    }
    let count = std::str::from_utf8(&rest[..digits])
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| Fault::error("invalid age qualifier"))?;
    *s = &rest[digits..];
    let scale = match unit {
        b's' => 1,
        b'm' => 60,
        b'h' => 3_600,
        b'd' => 86_400,
        b'w' => 604_800,
        b'M' => 2_592_000,
        _ => unreachable!("age unit"),
    };
    Ok(Some(Age {
        kind,
        scale,
        comparison,
        count,
        negate,
    }))
}

// Whole units, rounded up. Exactly n units stays n. A stamp at or after `now`
// has age 0, so one second is already one hour and one day.
fn rounded_units(now: i64, stamp: i64, scale: i64) -> u64 {
    let elapsed = now.saturating_sub(stamp);
    if elapsed <= 0 {
        return 0;
    }
    (elapsed as u64).div_ceil(scale as u64)
}

fn age_matches(age: &Age, meta: &fs::Metadata, now: i64) -> bool {
    let Some(stamp) = file_epoch(meta, age.kind) else {
        return false;
    };
    if age.scale <= 0 {
        return false;
    }
    let units = rounded_units(now, stamp, age.scale);
    (units.cmp(&age.count) == age.comparison) != age.negate
}

pub(super) fn file_epoch(meta: &fs::Metadata, kind: u8) -> Option<i64> {
    match kind {
        b'a' => system_epoch(meta.accessed().ok()?),
        b'm' => system_epoch(meta.modified().ok()?),
        b'c' => change_epoch(meta),
        _ => None,
    }
}

fn system_epoch(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok(),
        Err(error) => i64::try_from(error.duration().as_secs())
            .ok()
            .map(|secs| -secs),
    }
}

#[cfg(unix)]
fn change_epoch(meta: &fs::Metadata) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    Some(meta.ctime())
}

// Windows stat puts creation time in st_ctime. That is the time `c` compares.
#[cfg(not(unix))]
fn change_epoch(meta: &fs::Metadata) -> Option<i64> {
    meta.created().ok().and_then(system_epoch)
}

fn pattern_bytes(s: &[u8]) -> impl Iterator<Item = (u8, bool)> + '_ {
    let mut iter = s.iter().copied();
    std::iter::from_fn(move || {
        let c = iter.next()?;
        let escaped = if c == b'\\' { iter.next() } else { None };
        Some((escaped.unwrap_or(c), escaped.is_some()))
    })
}

fn unquote(s: &[u8]) -> Vec<u8> {
    pattern_bytes(s).map(|(byte, _)| byte).collect()
}

// Only a final, unescaped parenthesis pair without alternation or nested
// groups is a bare qualifier. Slash inside the pair is a file-type test.
pub(super) fn qualifier_start(s: &[u8], bare: bool, extended: bool, ksh: bool) -> Option<usize> {
    let mut open = None;
    let mut chain = None;
    let mut nested = 0;
    let mut explicit = false;
    let mut ksh_operator = false;
    let mut escaped = false;
    for (i, &b) in s.iter().enumerate() {
        if escaped {
            escaped = false;
            ksh_operator = false;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'(' if explicit => nested += 1,
            b'(' => {
                // An explicit qualifier takes precedence over a ksh group.
                explicit = extended && s[i + 1..].starts_with(b"#q");
                open = (explicit || !ksh_operator).then_some(i);
            }
            b')' if nested > 0 => nested -= 1,
            b'|' if explicit => {}
            b'|' => open = None,
            b')' if i + 1 == s.len() => {
                return chain.or(open).filter(|&j| {
                    bare && s[j + 1] != b'#' || extended && s[j + 1..].starts_with(b"#q")
                });
            }
            b')' => {
                // Adjacent (#q...) groups form one list of qualifiers.
                chain = if explicit && s[i + 1..].starts_with(b"(#q") {
                    chain.or(open)
                } else {
                    None
                };
                open = None;
                explicit = false;
            }
            _ => {}
        }
        ksh_operator = ksh && b"@+!?*".contains(&b);
    }
    None
}
fn qualifier_command(s: &mut &[u8], missing: &'static str) -> Result<Vec<u8>> {
    let len = s
        .iter()
        .take_while(|&&c| c.is_ascii_alphanumeric() || c == b'_')
        .count();
    if len == 0 {
        return Err(Fault::error(missing));
    }
    let (command, rest) = s.split_at(len);
    *s = rest;
    Ok(command.to_vec())
}

fn qualifier_script(s: &[u8], quoted: &[bool]) -> Result<(Vec<u8>, usize)> {
    let Some(&open) = s.first() else {
        return Err(Fault::error("missing end of string"));
    };
    let width = s
        .utf8_chunks()
        .next()
        .and_then(|chunk| chunk.valid().chars().next())
        .map_or(1, char::len_utf8);
    let close: &[u8] = match open {
        b'(' => b")",
        b'[' => b"]",
        b'{' => b"}",
        b'<' => b">",
        _ => &s[..width],
    };
    // A glob token and the same quoted byte are distinct delimiters.
    // Ordinary characters such as ':' keep their identity inside quotes.
    let token = quoted
        .first()
        .copied()
        .filter(|_| b"*?[]()|^~#".contains(&open));
    let end = s[width..]
        .windows(close.len())
        .enumerate()
        .find_map(|(i, candidate)| {
            (candidate == close && token.is_none_or(|q| quoted[width + i] == q))
                .then_some(width + i)
        })
        .ok_or_else(|| Fault::error("missing end of string"))?;
    Ok((s[width..end].to_vec(), end + close.len()))
}

impl Qualifiers {
    fn parse(source: &[u8], mut dots: bool, mut null: bool, mut mark_dirs: bool) -> Result<Self> {
        let (spec, quoted): (Vec<_>, Vec<_>) = pattern_bytes(source).unzip();
        let mut s = spec.as_slice();
        let mut q = Self::default();
        let mut negate = false;
        let mut alternatives = vec![];
        let mut order = Vec::new();
        let mut limit = 0;
        while let Some((&b, rest)) = s.split_first() {
            s = rest;
            match b {
                b')' if s.starts_with(b"(#q") => s = &s[3..],
                b',' => {
                    alternatives.push(std::mem::take(&mut q));
                    negate = false;
                }
                b'.' | b'/' | b'@' | b'*' | b'F' => q.types.push((b, negate)),
                b'-' => q.follow_links = !q.follow_links,
                b'M' => mark_dirs = !negate,
                b'N' => null = !negate,
                b'Y' if negate => limit = 0,
                b'Y' => {
                    let len = s.iter().take_while(|c| c.is_ascii_digit()).count();
                    if len == 0 {
                        return Err(Fault::error("number expected"));
                    }
                    let digits = &s[..len];
                    limit = std::str::from_utf8(digits)
                        .ok()
                        .and_then(|v| v.parse::<i32>().ok())
                        .ok_or_else(|| {
                            Fault::error(format!("value too big: Y{}", String::from_utf8_lossy(s)))
                        })? as usize;
                    s = &s[len..];
                }
                b'+' => q.tests.push((
                    qualifier_command(&mut s, "missing glob qualifier command")?,
                    negate,
                )),
                b'e' | b'P' => {
                    let (word, used) = if b == b'e' {
                        qualifier_script(s, &quoted[spec.len() - s.len()..])?
                    } else {
                        qualifier_script(s, &[])?
                    };
                    if b == b'e' {
                        q.tests.push((word, negate));
                    } else if negate {
                        q.after.push(word);
                    } else {
                        q.before.push(word);
                    }
                    s = &s[used..];
                }
                b'^' => negate = !negate,
                b'o' if s.starts_with(b"N") => s = &s[1..],
                b'u' | b'g' => {
                    let id = if s.starts_with(b":") {
                        let end = s[1..]
                            .iter()
                            .position(|&c| c == b':')
                            .ok_or_else(|| Fault::error("unterminated owner qualifier"))?
                            + 1;
                        let id = super::platform::identity_name(&s[1..end], b == b'g');
                        s = &s[end + 1..];
                        id.unwrap_or(u32::MAX)
                    } else {
                        let len = s.iter().take_while(|c| c.is_ascii_digit()).count();
                        let id = std::str::from_utf8(&s[..len])
                            .ok()
                            .and_then(|v| v.parse().ok())
                            .ok_or_else(|| Fault::error("invalid owner qualifier"))?;
                        s = &s[len..];
                        id
                    };
                    q.access.push((b, id, negate));
                }
                b'f' if s.starts_with(b":") => {
                    let end = s[1..]
                        .iter()
                        .position(|&c| c == b':')
                        .ok_or_else(|| Fault::error("unterminated mode qualifier"))?
                        + 1;
                    let mode = &s[1..end];
                    let sep = mode
                        .iter()
                        .position(|&c| c == b'+')
                        .ok_or_else(|| Fault::error("invalid mode qualifier"))?;
                    let (class, bits) = (&mode[..sep], &mode[sep + 1..]);
                    let mut mask = 0;
                    for c in class {
                        let shift = match c {
                            b'u' => 6,
                            b'g' => 3,
                            b'o' => 0,
                            _ => return Err(Fault::error("invalid permission class")),
                        };
                        for p in bits {
                            mask |= match p {
                                b'r' => 4 << shift,
                                b'w' => 2 << shift,
                                b'x' => 1 << shift,
                                b's' if *c == b'g' => 0o2000,
                                b's' if *c == b'u' => 0o4000,
                                _ => return Err(Fault::error("invalid permission")),
                            };
                        }
                    }
                    q.access.push((b, mask, negate));
                    s = &s[end + 1..];
                }
                b'D' => dots = !negate,
                b'o' | b'O' if matches!(s.first(), Some(b'n' | b'm' | b'+')) => {
                    if order.len() == 12 {
                        return Err(Fault::error("too many glob sort specifiers"));
                    }
                    let kind = s[0];
                    s = &s[1..];
                    let key = match kind {
                        b'n' => SortKey::Name,
                        b'm' => SortKey::Modified,
                        _ => SortKey::Command(qualifier_command(
                            &mut s,
                            "missing glob sort command",
                        )?),
                    };
                    order.push((key, negate ^ (b == b'O')));
                }
                // zsh's single permission bits: owner r w x, group A I E, others R W X.
                b'r' | b'w' | b'x' | b'A' | b'I' | b'E' | b'R' | b'W' | b'X' | b's' | b'S'
                | b't' => {
                    let mask = match b {
                        b'r' => 0o400,
                        b'w' => 0o200,
                        b'x' => 0o100,
                        b'A' => 0o40,
                        b'I' => 0o20,
                        b'E' => 0o10,
                        b'R' => 0o4,
                        b'W' => 0o2,
                        b'X' => 0o1,
                        b's' => 0o4000,
                        b'S' => 0o2000,
                        _ => 0o1000,
                    };
                    q.access.push((b'f', mask, negate));
                }
                b'U' => q
                    .access
                    .push((b'u', super::platform::identity("EUID"), negate)),
                b'G' => q
                    .access
                    .push((b'g', super::platform::identity("EGID"), negate)),
                b'L' => {
                    let comparison = match s.first() {
                        Some(b'+') => std::cmp::Ordering::Greater,
                        Some(b'-') => std::cmp::Ordering::Less,
                        _ => std::cmp::Ordering::Equal,
                    };
                    if comparison != std::cmp::Ordering::Equal {
                        s = &s[1..];
                    }
                    let len = s.iter().take_while(|c| c.is_ascii_digit()).count();
                    q.sizes.push((
                        comparison,
                        std::str::from_utf8(&s[..len])
                            .ok()
                            .and_then(|s| s.parse().ok())
                            .ok_or_else(|| Fault::error("invalid size qualifier"))?,
                        negate,
                    ));
                    s = &s[len..];
                }
                b'a' | b'm' | b'c' => match parse_age(b, negate, &mut s)? {
                    Some(age) => q.ages.push(age),
                    None => {
                        return Err(Fault::error(format!(
                            "unknown file attribute: {}",
                            char::from(b)
                        )));
                    }
                },
                b'[' => {
                    let end = s
                        .iter()
                        .position(|&c| c == b']')
                        .ok_or_else(|| Fault::error("invalid glob subscript"))?;
                    q.subscript = Some(
                        std::str::from_utf8(&s[..end])
                            .map_err(|_| Fault::error("invalid glob subscript"))?
                            .to_owned(),
                    );
                    s = &s[end + 1..];
                }
                b':' if s.starts_with(b"s") || s.starts_with(b"gs") || s.starts_with(b"fs") => {
                    let raw = zeta_parse::decode_source(s);
                    let (sub, tail) = super::modifiers::Substitution::parse(&raw)?;
                    let used = raw[..raw.len() - tail.len()].chars().count();
                    s = match raw.encoding() {
                        zeta_lex::SourceEncoding::SingleByte => &s[used..],
                        zeta_lex::SourceEncoding::Utf8 => &s[raw.len() - tail.len()..],
                    };
                    q.modifiers.push(Modifier::Substitute(sub));
                }
                b':' if s.first().is_some_and(|c| b"threPaA".contains(c)) => {
                    let m = s[0];
                    s = &s[1..];
                    let mut count = 0usize;
                    if matches!(m, b'h' | b't') {
                        while let Some(digit @ b'0'..=b'9') = s.first() {
                            count = count
                                .checked_mul(10)
                                .and_then(|n| n.checked_add(usize::from(digit - b'0')))
                                .ok_or_else(|| Fault::error("invalid component count"))?;
                            s = &s[1..];
                        }
                    }
                    q.modifiers.push(Modifier::Path(m, count));
                }
                _ => {
                    return Err(Fault::error(format!(
                        "unknown file attribute: {}",
                        char::from(b)
                    )));
                }
            }
        }
        if !alternatives.is_empty() {
            alternatives.push(std::mem::take(&mut q));
            for group in &mut alternatives {
                if group.subscript.is_some() {
                    q.subscript = group.subscript.take();
                }
                q.modifiers.append(&mut group.modifiers);
                q.before.append(&mut group.before);
                q.after.append(&mut group.after);
            }
            q.alternatives = alternatives;
        }
        q.dots = dots;
        q.null = null;
        q.mark_dirs = mark_dirs;
        q.order = order;
        q.limit = limit;
        Ok(q)
    }
    fn accepts(
        &self,
        path: &Path,
        meta: &fs::Metadata,
        _shell: &Shell<'_>,
        access: &mut [Option<(u32, u32, u32)>; 2],
        now: i64,
    ) -> Result<bool> {
        let followed;
        let meta = if self.follow_links && meta.is_symlink() {
            let Ok(target) = fs::metadata(path) else {
                return Ok(false);
            };
            followed = target;
            &followed
        } else {
            meta
        };
        if !self.access.is_empty() {
            let slot = &mut access[usize::from(self.follow_links)];
            let (uid, gid, mode) = match *slot {
                Some(value) => value,
                None => {
                    let value = super::platform::file_access(path, meta, self.follow_links)?;
                    *slot = Some(value);
                    value
                }
            };
            for &(kind, value, negate) in &self.access {
                if (match kind {
                    b'u' => uid == value,
                    b'g' => gid == value,
                    _ => mode & value == value,
                }) == negate
                {
                    return Ok(false);
                }
            }
        }
        if self.ages.iter().any(|age| !age_matches(age, meta, now)) {
            return Ok(false);
        }
        Ok(self
            .sizes
            .iter()
            .all(|&(cmp, n, negate)| (meta.len().cmp(&n) == cmp) != negate)
            && self.types.iter().all(|&(b, negate)| {
                (match b {
                    b'.' => meta.is_file(),
                    b'/' => meta.is_dir(),
                    b'@' => meta.is_symlink(),
                    b'F' => {
                        meta.is_dir()
                            && fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
                    }
                    b'*' => {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            meta.is_file() && meta.permissions().mode() & 0o111 != 0
                        }
                        #[cfg(windows)]
                        {
                            meta.is_file() && super::platform::executable(path, &_shell.environment)
                        }
                    }
                    _ => false,
                }) != negate
            }))
    }

    fn needs_metadata(&self) -> bool {
        !self.types.is_empty()
            || !self.access.is_empty()
            || !self.ages.is_empty()
            || !self.sizes.is_empty()
            || !self.tests.is_empty()
    }
}
fn modify(
    mut name: Vec<u8>,
    mods: &[Modifier],
    shell: &mut Shell<'_>,
    fds: &Descriptors,
) -> Result<Vec<u8>> {
    for modifier in mods {
        match modifier {
            Modifier::Path(m, count) => path_modifier(&mut name, *m, *count, shell)?,
            Modifier::Substitute(sub) => {
                sub.apply(shell, std::slice::from_mut(&mut name), fds, true)?;
            }
        }
    }
    Ok(name)
}

// zsh's byte-wise :h :t :r :e :a :A :P rules, shared by glob qualifiers and ${name:mod}.
pub(crate) fn path_modifier(
    name: &mut Vec<u8>,
    m: u8,
    components: usize,
    shell: &Shell<'_>,
) -> Result<()> {
    if matches!(m, b'a' | b'A' | b'P') {
        *name = super::modifiers::absolute_path(&shell.cwd, name, m)?;
        return Ok(());
    }
    while name.len() > 1 && name.ends_with(b"/") {
        name.pop();
    }
    if matches!(m, b'h' | b't') {
        // Slice at component boundaries so runs of slashes inside the
        // retained part survive. The root counts as one leading component.
        let mut starts = (1..name.len()).filter(|&i| name[i - 1] == b'/' && name[i] != b'/');
        if m == b't' {
            if let Some(start) = starts.nth_back(components.saturating_sub(1)) {
                name.drain(..start);
            }
        } else if components == 0 {
            if let Some(start) = starts.next_back() {
                name.truncate(start);
            } else if !name.starts_with(b"/") {
                *name = b".".to_vec();
            }
        } else if let Some(start) = starts.nth(components - 1) {
            name.truncate(start);
        }
        while name.len() > 1 && name.ends_with(b"/") {
            name.pop();
        }
        return Ok(());
    }
    let tail = name.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
    let dot = name[tail..]
        .iter()
        .rposition(|&b| b == b'.')
        .map(|i| i + tail);
    match m {
        b'r' => {
            if let Some(i) = dot {
                name.truncate(i);
            }
        }
        b'e' => {
            *name = dot.map_or_else(Vec::new, |i| name[i + 1..].to_vec());
        }
        _ => unreachable!(),
    }
    Ok(())
}

// Compare digit runs as integers without overflowing on long filenames.
pub(super) fn numeric_cmp(a: &[u8], b: &[u8], signed: bool) -> std::cmp::Ordering {
    let lexical = a.cmp(b);
    let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let start = a[..common]
        .iter()
        .rposition(|c| !c.is_ascii_digit())
        .map_or(0, |i| i + 1);
    let digits = |s: &[u8]| {
        let end = s[start..].iter().take_while(|c| c.is_ascii_digit()).count() + start;
        let significant = s[start..end]
            .iter()
            .position(|c| *c != b'0')
            .map_or(end, |i| start + i);
        significant..end
    };
    if !a.get(start).is_some_and(u8::is_ascii_digit)
        || !b.get(start).is_some_and(u8::is_ascii_digit)
    {
        return lexical;
    }
    let x = digits(a);
    let y = digits(b);
    let magnitude = x.len().cmp(&y.len()).then_with(|| a[x].cmp(&b[y]));
    // A minus on just one side already sorts before a digit. When the
    // sign is shared, compare the magnitudes in the opposite direction.
    if signed && start > 0 && a[start - 1] == b'-' {
        magnitude.reverse().then(lexical)
    } else {
        magnitude.then(lexical)
    }
}

pub(super) fn magic(s: &[u8], extended: bool) -> bool {
    active_magic(s, extended, 0)
}
fn active_magic(s: &[u8], extended: bool, mask: u16) -> bool {
    let mut iter = s.iter().copied().enumerate();
    while let Some((i, c)) = iter.next() {
        if c == b'\\' {
            iter.next();
        } else if crate::pattern::disabled(mask, c as char) {
            continue;
        } else if b"*?[(".contains(&c)
            || c == b'<' && zeta_lex::numeric_glob_len(&s[i..]).is_some()
            || extended && (b"#^".contains(&c) || c == b'~' && i > 0 && i + 1 < s.len())
        {
            return true;
        }
    }
    false
}
// An exclusion after the path matches its complete spelling, including slashes.
fn exclusions(source: &[u8], extended: bool) -> Vec<&[u8]> {
    if !extended {
        return vec![source];
    }
    let mut parts = vec![];
    let (mut start, mut depth, mut class) = (0, 0usize, false);
    let mut bytes = source.iter().copied().enumerate();
    while let Some((i, b)) = bytes.next() {
        match b {
            b'\\' => {
                bytes.next();
            }
            b']' if class => class = false,
            _ if class => {}
            b'[' => class = true,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'~' if depth == 0 && i > start && i + 1 < source.len() => {
                parts.push(&source[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&source[start..]);
    parts
}
enum Segment {
    Literal(Vec<u8>),
    Wild(Pattern),
    Recursive(bool),
}

enum ScanError {
    Pattern(Fault),
    Other(Fault),
}

struct GlobMatch {
    name: Vec<u8>,
    modified: Option<SystemTime>,
    keys: Vec<Vec<u8>>,
}

impl From<Fault> for ScanError {
    fn from(error: Fault) -> Self {
        Self::Other(error)
    }
}

#[derive(Clone)]
struct Cursor {
    path: PathBuf,
    name: Vec<u8>,
    segment: usize,
    ancestors: Vec<PathBuf>,
    resume_descent: bool,
    #[cfg(windows)]
    metadata: Option<fs::Metadata>,
    edited: usize,
}
impl Cursor {
    fn size(&self) -> usize {
        size_of::<(Self, Option<fs::ReadDir>)>()
            + self.path.capacity()
            + self.name.capacity()
            + self.ancestors.capacity() * size_of::<PathBuf>()
            + self.ancestors.iter().map(PathBuf::capacity).sum::<usize>()
    }

    fn child(&self, name: &[u8]) -> Result<Self> {
        let mut child = self.clone();
        child.path.push(word::native(name)?);
        if !child.name.is_empty()
            && !child.name.ends_with(b"/")
            && !(cfg!(windows) && child.name.len() == 2 && child.name[1] == b':')
        {
            child.name.push(b'/');
        }
        child.name.extend(name);
        Ok(child)
    }
}
fn hidden(entry: &fs::DirEntry) -> bool {
    let dot = entry.file_name().as_encoded_bytes().starts_with(b".");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        dot || entry.metadata().is_ok_and(|m| m.file_attributes() & 2 != 0)
    }
    #[cfg(unix)]
    dot
}

impl Shell<'_> {
    /// Receives the expanded bytes and their escaped pattern spelling. Only a
    /// syntactically active pattern contributes to CSH_NULL_GLOB's group.
    pub(super) fn generate(
        &mut self,
        bytes: Vec<u8>,
        source: Vec<u8>,
        group: &mut Group,
        out: &mut Vec<Vec<u8>>,
        fds: &Descriptors,
    ) -> Result<()> {
        let ext = self.options.contains_id(opt!("extendedglob"));
        let start = qualifier_start(
            &source,
            self.options.contains_id(opt!("bareglobqual")),
            ext,
            self.options.contains_id(opt!("kshglob")),
        );
        if start.is_none() && !active_magic(&source, ext, self.disabled.patterns) {
            out.push(bytes);
            return Ok(());
        }
        let mut source = source.as_slice();
        let dots = self.options.contains_id(opt!("globdots"));
        let null = self.options.contains_id(opt!("nullglob"));
        let mark_dirs = self.options.contains_id(opt!("markdirs"));
        let q = if let Some(start) = start {
            let spec = &source[start + 1..source.len() - 1];
            let q = Qualifiers::parse(
                spec.strip_prefix(b"#q").unwrap_or(spec),
                dots,
                null,
                mark_dirs,
            )?;
            source = &source[..start];
            q
        } else {
            Qualifiers {
                dots,
                null,
                mark_dirs,
                ..Qualifiers::default()
            }
        };
        let mut matches = match self.scan(source, &q, ext, fds, &mut group.budget) {
            Ok(matches) => matches,
            Err(ScanError::Pattern(_)) if !self.options.contains_id(opt!("badpattern")) => {
                out.push(bytes);
                return Ok(());
            }
            Err(ScanError::Pattern(e) | ScanError::Other(e)) => return Err(e),
        };
        // Run shell code once per match, even for a single result. Comparisons
        // must neither re-run the command nor change the returned filenames.
        for (key, _) in &q.order {
            if let SortKey::Command(command) = key {
                for entry in &mut matches {
                    self.glob_code("globsort", command, &entry.name, fds)?;
                    let value = self.get("REPLY").map(Data::scalar).unwrap_or_default();
                    charge(
                        &mut group.budget.retained,
                        size_of::<Vec<u8>>() + value.capacity(),
                    )?;
                    entry.keys.push(value);
                }
            }
        }
        let numeric = self.options.contains_id(opt!("numericglobsort"));
        let compare = |a: &[u8], b: &[u8]| {
            if numeric {
                numeric_cmp(a, b, false)
            } else {
                a.cmp(b)
            }
        };
        // Y implies unsorted traversal order unless a sort was requested.
        if q.limit == 0 || !q.order.is_empty() {
            matches.sort_by(|a, b| {
                let mut index = 0;
                for (key, reverse) in &q.order {
                    let order = match key {
                        SortKey::Name => compare(&a.name, &b.name),
                        SortKey::Modified => b.modified.cmp(&a.modified),
                        SortKey::Command(_) => {
                            let order = compare(&a.keys[index], &b.keys[index]);
                            index += 1;
                            order
                        }
                    };
                    if !order.is_eq() {
                        return if *reverse { order.reverse() } else { order };
                    }
                }
                compare(&a.name, &b.name)
            });
        }
        if matches.is_empty() {
            if q.null {
                return Ok(());
            }
            if self.options.contains_id(opt!("cshnullglob")) {
                group.missed = true;
                return Ok(());
            }
            if self.options.contains_id(opt!("nomatch")) {
                return Err(Fault::error(format!(
                    "no matches found: {}",
                    String::from_utf8_lossy(&bytes)
                )));
            }
            out.push(bytes);
        } else {
            group.matched = true;
            let range = if let Some(sub) = &q.subscript {
                let (first, last) = self.indices(sub, matches.len())?;
                let limit = matches.len() as i64;
                let start = first.clamp(0, limit) as usize;
                let end = last.saturating_add(1).clamp(start as i64, limit) as usize;
                start..end
            } else {
                0..matches.len()
            };
            // Qualifier words are multiplied by the selected range. Check the
            // entire batch before appending even its first argument.
            let extra = q.before.iter().chain(&q.after).map(Vec::len).sum::<usize>();
            charge(
                &mut group.budget.results,
                (q.before.len() + q.after.len()).saturating_mul(range.len()),
            )?;
            charge(
                &mut group.budget.retained,
                extra.saturating_mul(range.len()),
            )?;
            for entry in matches.drain(range) {
                out.extend(q.before.iter().cloned());
                out.push(entry.name);
                out.extend(q.after.iter().cloned());
            }
        }
        Ok(())
    }

    fn glob_code(
        &mut self,
        context: &'static str,
        code: &[u8],
        name: &[u8],
        fds: &Descriptors,
    ) -> Result<i32> {
        if self
            .eval_context
            .iter()
            .filter(|s| matches!(s.as_ref(), "globqual" | "globsort"))
            .count()
            >= 16
        {
            return Err(Fault::error("glob qualifier nested too deeply"));
        }
        if context == "globqual" {
            self.variables.remove("reply");
            self.environment.remove("reply");
        }
        self.variables.remove("REPLY");
        self.assign("REPLY", Data::Scalar(name.into()), false, fds)?;
        let last = self.last;
        let jump = self.jump.take();
        self.eval_context.push(context.into());
        let result = self.evaluate(code, self.name, fds);
        self.eval_context.pop();
        self.last = last;
        if self.jump.is_none() || self.jump.is_some_and(super::Jump::is_expansion_error) {
            self.jump = jump;
        }
        result
    }

    fn qualified_names(
        &mut self,
        group: &Qualifiers,
        name: &[u8],
        fds: &Descriptors,
    ) -> Result<Vec<Vec<u8>>> {
        let mut values = vec![name.to_vec()];
        for (code, negate) in &group.tests {
            if (self.glob_code("globqual", code, name, fds)? == 0) == *negate {
                return Ok(vec![]);
            }
            values = self
                .get("reply")
                .or_else(|| self.get("REPLY"))
                .map_or_else(|| vec![name.into()], Data::fields);
        }
        Ok(values)
    }

    fn scan(
        &mut self,
        source: &[u8],
        q: &Qualifiers,
        ext: bool,
        fds: &Descriptors,
        budget: &mut ScanBudget,
    ) -> std::result::Result<Vec<GlobMatch>, ScanError> {
        let sections = exclusions(
            source,
            ext && !crate::pattern::disabled(self.disabled.patterns, '~'),
        );
        let mut source = sections[0];
        let mut native_flags = Flags::filename();
        native_flags.ksh = self.options.contains_id(opt!("kshglob"));
        native_flags.posix_identifiers = self.options.contains_id(opt!("posixidentifiers"));
        let nocase = !self.options.contains_id(opt!("caseglob"));
        // CASE_PATHS: only components with glob characters ignore case.
        let exact_literals = nocase && self.options.contains_id(opt!("casepaths"));
        let glob_flags = if nocase {
            Pattern::compile(b"(#i)", true, native_flags)?.flags
        } else {
            native_flags
        };
        let flag_end = |part: &[u8]| {
            if ext
                && !crate::pattern::disabled(self.disabled.patterns, '(')
                && !crate::pattern::disabled(self.disabled.patterns, '#')
                && (part.starts_with(b"(#") || native_flags.ksh && part.starts_with(b"@(#"))
            {
                part.iter().position(|&b| b == b')')
            } else {
                None
            }
        };
        // zsh consumes one flag group before splitting the path. A leading
        // (#I) therefore still governs literal components under NO_CASE_GLOB.
        let mut flags = if exact_literals {
            native_flags
        } else {
            glob_flags
        };
        if let Some(end) = flag_end(source)
            && end + 1 < source.len()
        {
            flags = Pattern::compile_in(&source[..=end], ext, flags, Some(self))
                .map_err(ScanError::Pattern)?
                .flags;
            source = &source[end + 1..];
        }
        let compile = |part: &[u8], flags: Flags| {
            // Pattern components apply NO_CASE_GLOB after their own flags.
            // Keep other flags and any mid-pattern case changes intact.
            let folded;
            let part = if nocase && let Some(end) = flag_end(part) {
                folded = [&part[..end], b"i", &part[end..]].concat();
                &folded
            } else {
                part
            };
            let flags = if nocase && flags != glob_flags {
                Pattern::compile(b"(#i)", true, flags)?.flags
            } else {
                flags
            };
            Pattern::compile_in(part, ext, flags, Some(self))
        };
        let mut prefix = vec![];
        if cfg!(windows)
            && source.len() >= 2
            && source[0].is_ascii_alphabetic()
            && source[1] == b':'
        {
            prefix.extend(&source[..2]);
            source = &source[2..];
        }
        let rooted = source.iter().take_while(|&&b| b == b'/').count();
        prefix.extend_from_slice(&source[..rooted]);
        let path = self.cwd.join(word::native(&prefix)?);
        let trailing = source.ends_with(b"/");
        let parts: Vec<_> = source[rooted..]
            .split(|&b| b == b'/')
            .filter(|s| !s.is_empty())
            .collect();
        let mut segments = vec![];
        let stars = !crate::pattern::disabled(self.disabled.patterns, '*');
        let short = self.options.contains_id(opt!("globstarshort"));
        for (i, mut part) in parts.iter().copied().enumerate() {
            if stars && part.starts_with(b"**") {
                let follow = part.starts_with(b"***");
                if (i + 1 < parts.len() || trailing) && matches!(part, b"**" | b"***") {
                    segments.push(Segment::Recursive(follow));
                    continue;
                }
                if short {
                    // Keep the last star as the wildcard in **/*.suffix.
                    segments.push(Segment::Recursive(follow));
                    part = &part[if follow { 2 } else { 1 }..];
                }
            }
            let segment = if magic(part, ext) {
                let pat = compile(part, flags).map_err(ScanError::Pattern)?;
                flags = if !exact_literals {
                    pat.flags
                } else if let Some(end) = flag_end(part) {
                    Pattern::compile_in(&part[..=end], ext, flags, Some(self))
                        .map_err(ScanError::Pattern)?
                        .flags
                } else {
                    flags
                };
                Segment::Wild(pat)
            } else if (flags.scan_literals() || cfg!(windows) && flags != native_flags)
                && !matches!(part, b"." | b"..")
            {
                // Windows path lookup alone cannot enforce explicit exact case.
                Segment::Wild(
                    Pattern::compile_in(part, ext, flags, Some(self))
                        .map_err(ScanError::Pattern)?,
                )
            } else {
                Segment::Literal(unquote(part))
            };
            segments.push(segment);
        }
        let except = sections[1..]
            .iter()
            .map(|s| compile(s, flags.exclusion()))
            .collect::<Result<Vec<_>>>()
            .map_err(ScanError::Pattern)?;
        let mut todo = vec![];
        budget.enqueue(
            &mut todo,
            Cursor {
                path,
                name: prefix,
                segment: 0,
                ancestors: vec![],
                resume_descent: false,
                #[cfg(windows)]
                metadata: None,
                edited: 0,
            },
            None,
        )?;
        let by_time = q
            .order
            .iter()
            .any(|(key, _)| matches!(key, SortKey::Modified));
        let groups = if q.alternatives.is_empty() {
            std::slice::from_ref(q)
        } else {
            &q.alternatives
        };
        // A directory entry proves that a name matched even if we lack
        // search permission to stat it. Literal components need a lookup.
        let needs_metadata = q.mark_dirs
            || trailing
            || !matches!(segments.last(), Some(Segment::Wild(_)))
            || groups.iter().any(Qualifiers::needs_metadata);
        let mut matches = vec![];
        let mut names = HashSet::new();
        let now = self.wall_secs();
        'scan: while let Some((mut here, resume)) = todo.pop() {
            budget.pending += here.size();
            let Some(segment) = segments.get(here.segment) else {
                #[cfg(windows)]
                let meta = here.metadata.take();
                #[cfg(unix)]
                let meta = None;
                let meta = meta.or_else(|| {
                    if needs_metadata || by_time {
                        fs::symlink_metadata(&here.path).ok()
                    } else {
                        None
                    }
                });
                if needs_metadata && meta.is_none() {
                    continue;
                }
                let is_dir = (trailing || q.mark_dirs) && here.path.is_dir();
                if trailing && !is_dir {
                    continue;
                }
                if trailing && !here.name.ends_with(b"/") {
                    if here.name.is_empty() {
                        here.name.push(b'.');
                    }
                    here.name.push(b'/');
                }
                // MARK_DIRS adds its own slash even after a pattern's trailing slash.
                if q.mark_dirs && is_dir {
                    here.name.push(b'/');
                }
                for (p, pat) in except.iter().zip(&sections[1..]) {
                    let candidate = if cfg!(windows)
                        && pat.starts_with(b"/")
                        && here.name.get(1) == Some(&b':')
                    {
                        &here.name[2..]
                    } else {
                        &here.name
                    };
                    if p.filename_match(candidate, 0, false)?.is_some() {
                        continue 'scan;
                    }
                }
                if names.contains(&here.name) {
                    continue;
                }
                charge(&mut budget.retained, here.name.len() + size_of::<Vec<u8>>())?;
                names.insert(here.name.clone());
                let mut access = [None; 2];
                for group in groups {
                    if !group.needs_metadata()
                        || group.accepts(
                            &here.path,
                            meta.as_ref().expect("glob qualifiers require metadata"),
                            self,
                            &mut access,
                            now,
                        )?
                    {
                        let values = self.qualified_names(group, &here.name, fds)?;
                        if values.is_empty() {
                            // A user qualifier may have changed the candidate's permissions.
                            access = [None; 2];
                            continue;
                        }
                        for value in values {
                            charge(&mut budget.results, 1)?;
                            let name = modify(value, &q.modifiers, self, fds)?;
                            charge(
                                &mut budget.retained,
                                name.capacity() + size_of::<GlobMatch>(),
                            )?;
                            matches.push(GlobMatch {
                                name,
                                modified: if by_time {
                                    meta.as_ref().and_then(|m| m.modified().ok())
                                } else {
                                    None
                                },
                                keys: Vec::new(),
                            });
                            if q.limit != 0 && matches.len() >= q.limit {
                                budget.pending +=
                                    todo.iter().map(|(cursor, _)| cursor.size()).sum::<usize>();
                                break 'scan;
                            }
                        }
                        break;
                    }
                }
                continue;
            };
            if let Segment::Literal(name) = segment {
                let mut child = here.child(name)?;
                child.segment += 1;
                child.ancestors.clear();
                budget.enqueue(&mut todo, child, None)?;
                continue;
            }
            let recursive = matches!(segment, Segment::Recursive(_));
            if let Segment::Recursive(follow) = segment
                && resume.is_none()
                && !std::mem::take(&mut here.resume_descent)
            {
                if *follow {
                    let Ok(real) = here.path.canonicalize() else {
                        continue;
                    };
                    if here.ancestors.contains(&real) {
                        continue;
                    }
                    here.ancestors.push(real);
                }
                let mut next = here.clone();
                next.segment += 1;
                next.ancestors.clear();
                if q.limit != 0 {
                    // Try zero more directories before looking for descendants.
                    // A match here can satisfy Y before scanning for subdirectories.
                    here.resume_descent = true;
                    budget.enqueue(&mut todo, here, None)?;
                    budget.enqueue(&mut todo, next, None)?;
                    continue;
                }
                budget.enqueue(&mut todo, next, None)?;
            }
            let Some(mut entries) = resume.or_else(|| fs::read_dir(&here.path).ok()) else {
                continue;
            };
            for entry in entries.by_ref() {
                charge(&mut budget.visits, 1)?;
                let Ok(entry) = entry else { continue };
                let name = entry.file_name();
                let dot = !q.dots && name.as_encoded_bytes().starts_with(b".");
                if !q.dots && hidden(&entry) && (recursive || !dot) {
                    continue;
                }
                let mut edited = here.edited;
                match segment {
                    Segment::Recursive(follow) => {
                        let directory = if *follow {
                            entry.path().is_dir()
                        } else {
                            entry.file_type().is_ok_and(|t| t.is_dir())
                        };
                        if !directory {
                            continue;
                        }
                    }
                    Segment::Wild(pat) => {
                        let Some(cost) =
                            pat.filename_match(name.as_encoded_bytes(), edited, dot)?
                        else {
                            continue;
                        };
                        edited = cost;
                    }
                    _ => {}
                }
                let mut child = here.child(name.as_encoded_bytes())?;
                child.edited = edited;
                if !recursive {
                    child.segment += 1;
                    #[cfg(windows)]
                    if child.segment == segments.len() {
                        child.metadata = entry.metadata().ok();
                    }
                }
                if q.limit != 0 {
                    // Test this child before reading another sibling.
                    budget.enqueue(&mut todo, here, Some(entries))?;
                    budget.enqueue(&mut todo, child, None)?;
                    continue 'scan;
                }
                budget.enqueue(&mut todo, child, None)?;
            }
        }
        Ok(matches)
    }
}

#[cfg(test)]
fn epoch_time(secs: i64) -> SystemTime {
    UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(secs).unwrap())
}

#[cfg(test)]
fn stored_epoch(time: SystemTime) -> i64 {
    i64::try_from(time.duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap()
}

#[cfg(test)]
fn place(dir: &Path, name: &str, mtime: i64, atime: i64) {
    let path = dir.join(name);
    let file = fs::File::create(&path).unwrap();
    file.set_times(
        fs::FileTimes::new()
            .set_accessed(epoch_time(atime))
            .set_modified(epoch_time(mtime)),
    )
    .unwrap_or_else(|error| panic!("{name}: {error}"));
    drop(file);
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(
        stored_epoch(meta.modified().unwrap()),
        mtime,
        "{name} mtime"
    );
    assert_eq!(
        stored_epoch(meta.accessed().unwrap()),
        atime,
        "{name} atime"
    );
}

#[cfg(test)]
fn aged_shell(dir: &Path, now: i64) -> (crate::Interactive, Descriptors) {
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.to_path_buf(), fds.clone(), false).unwrap();
    session
        .shell
        .install_clock(crate::clock::ManualClock::new(now));
    (session, fds)
}

#[cfg(test)]
fn glob_names(session: &mut crate::Interactive, fds: &Descriptors, pattern: &str) -> Vec<String> {
    let mut group = Group::default();
    let mut out = vec![];
    let raw = pattern.as_bytes().to_vec();
    session
        .shell
        .generate(raw.clone(), raw, &mut group, &mut out, fds)
        .unwrap_or_else(|error| panic!("{pattern}: {}", error.message));
    out.into_iter()
        .map(|name| String::from_utf8(name).unwrap_or_else(|_| panic!("{pattern}: non-utf8")))
        .collect()
}

#[cfg(test)]
#[test]
fn glob_sort_calls_once_per_match_and_preserves_names() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["ac", "ba", "cb", "da"] {
        fs::write(dir.path().join(name), b"").unwrap();
    }
    let (mut session, fds) = aged_shell(dir.path(), 0);
    let outer = session.shell.eval_context.clone();
    session
        .shell
        .evaluate(
            br#"sort_key() { seen+=("$REPLY"); frame=$zsh_eval_context[-2]; REPLY=${REPLY#?} }"#,
            "test",
            &fds,
        )
        .unwrap();
    for (pattern, descending) in [("*", false), ("*", true), ("ac", false)] {
        session.shell.evaluate(b"seen=()", "test", &fds).unwrap();
        let mut names = glob_names(&mut session, &fds, pattern);
        let op = if descending { 'O' } else { 'o' };
        let sorted = glob_names(&mut session, &fds, &format!("{pattern}({op}+sort_key)"));
        let mut seen = session.shell.get("seen").unwrap().fields();
        seen.sort();
        assert_eq!(seen, names.iter().map(String::as_bytes).collect::<Vec<_>>());
        assert_eq!(session.shell.eval_context, outer);
        assert_eq!(session.shell.get("frame").unwrap().scalar(), b"globsort");
        names.sort_by(|a, b| {
            let order = a[1..].cmp(&b[1..]);
            if descending { order.reverse() } else { order }
        });
        assert_eq!(sorted, names);
    }
}

#[cfg(test)]
fn assert_glob(session: &mut crate::Interactive, fds: &Descriptors, pattern: &str, want: &[&str]) {
    let got = glob_names(session, fds, pattern);
    assert_eq!(got.join(" "), want.join(" "), "{pattern}");
}

#[cfg(test)]
mod glob_options {
    use super::*;

    #[test]
    fn qualifier_selection() {
        let (dir, mut session, fds) = fixture();
        fs::write(dir.path().join(".note"), b"").unwrap();
        session
            .shell
            .evaluate(
                br#"keep_1() { [[ $REPLY == .note ]] }
                inline=(*(DNe:'[[ $REPLY == .note ]]':))"#,
                "test",
                &fds,
            )
            .unwrap();
        assert_eq!(session.shell.get("inline").unwrap().fields(), [b".note"]);
        assert_glob(&mut session, &fds, "*(DN+keep_1)", &[".note"]);
        assert_glob(&mut session, &fds, "*(N+keep_1)", &[]);
        assert_glob(&mut session, &fds, "*(DN^+keep_1)", &["Sub", "top.txt"]);
    }

    #[test]
    fn qualifier_sort_slice_and_prefix() {
        let (dir, mut session, fds) = fixture();
        fs::write(dir.path().join(".note"), b"").unwrap();
        session
            .shell
            .evaluate(br#"key() { REPLY=${REPLY#?} }"#, "test", &fds)
            .unwrap();
        // Keys are note, op.txt, ub. Slice the sorted names before adding words.
        assert_eq!(
            glob_names(&mut session, &fds, "*(DNo+key[-2,-1]P:one two:P:--:)"),
            ["one two", "--", "top.txt", "one two", "--", "Sub"]
        );
        assert_glob(&mut session, &fds, "*(DN[1,-2])", &[".note", "Sub"]);
        assert_glob(&mut session, &fds, "missing*(DNP:--:)", &[]);
    }

    #[test]
    fn qualifier_limit_stops_directory_reads() {
        let (_dir, mut session, fds) = fixture();
        let mut group = Group::default();
        // Allow the root, one directory entry and its match, and a continuation.
        group.budget.visits = 4;
        let mut out = vec![];
        let raw = b"*(DY1)".to_vec();
        session
            .shell
            .generate(raw.clone(), raw, &mut group, &mut out, &fds)
            .unwrap();
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn qualifier_short_circuit() {
        let (dir, mut session, fds) = fixture();
        fs::write(dir.path().join(".note"), b"").unwrap();
        let first: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .take(2)
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        session
            .shell
            .evaluate(
                br#"seen=()
                record() { seen+=("$REPLY"); REPLY=$((4 - ${#seen})) }"#,
                "test",
                &fds,
            )
            .unwrap();
        let names = glob_names(&mut session, &fds, "*(DNY2e:record:)");
        assert_eq!(
            session.shell.get("seen").unwrap().fields(),
            first.iter().map(String::as_bytes).collect::<Vec<_>>()
        );
        assert_eq!(names, ["3", "2"]);
        session.shell.evaluate(b"seen=()", "test", &fds).unwrap();
        assert_glob(&mut session, &fds, "*(DNY2one:record:)", &["2", "3"]);
    }

    fn fixture() -> (tempfile::TempDir, crate::Interactive, Descriptors) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Sub")).unwrap();
        fs::write(dir.path().join("Sub/Note.txt"), b"").unwrap();
        fs::write(dir.path().join("top.txt"), b"").unwrap();
        let (session, fds) = aged_shell(dir.path(), 0);
        (dir, session, fds)
    }

    #[test]
    fn case_glob_preserves_matched_spelling() {
        let (_dir, mut s, fds) = fixture();
        s.shell.options.insert_id(opt!("nullglob"));
        #[cfg(unix)]
        assert_glob(&mut s, &fds, "Sub/N*.TXT", &[]);
        s.shell.options.remove_id(opt!("caseglob"));
        assert_glob(&mut s, &fds, "sub/n*.TXT", &["Sub/Note.txt"]);
        assert_glob(&mut s, &fds, "./SUB/N*.TXT", &["./Sub/Note.txt"]);
        s.shell.options.insert_id(opt!("extendedglob"));
        assert_glob(&mut s, &fds, "Sub/(#I)n*.TXT", &["Sub/Note.txt"]);
        assert_glob(&mut s, &fds, "(#I)sub/N*.TXT", &[]);
        assert_glob(&mut s, &fds, "(#I)Sub/N*.TXT", &["Sub/Note.txt"]);
        s.shell.options.insert_id(opt!("caseglob"));
        assert_glob(&mut s, &fds, "Sub/(#I)n*.TXT", &[]);
    }

    #[test]
    fn mark_dirs_respects_qualifiers() {
        let (_dir, mut s, fds) = fixture();
        assert_glob(&mut s, &fds, "*", &["Sub", "top.txt"]);
        assert_glob(&mut s, &fds, "*/", &["Sub/"]);
        s.shell.options.insert_id(opt!("markdirs"));
        assert_glob(&mut s, &fds, "*", &["Sub/", "top.txt"]);
        assert_glob(&mut s, &fds, "*(/)", &["Sub/"]);
        assert_glob(&mut s, &fds, "*(^M)", &["Sub", "top.txt"]);
        assert_glob(&mut s, &fds, "*/", &["Sub//"]);
    }

    #[test]
    fn glob_star_short_recurses_with_and_without_suffix() {
        let (_dir, mut s, fds) = fixture();
        assert_glob(&mut s, &fds, "**", &["Sub", "top.txt"]);
        s.shell.options.insert_id(opt!("globstarshort"));
        for pattern in ["**", "***", "**/*"] {
            assert_glob(&mut s, &fds, pattern, &["Sub", "Sub/Note.txt", "top.txt"]);
        }
        assert_glob(&mut s, &fds, "**.txt", &["Sub/Note.txt", "top.txt"]);
    }
}

#[cfg(test)]
fn same_members(left: &[String], right: &[String]) -> bool {
    let mut left = left.to_vec();
    let mut right = right.to_vec();
    left.sort();
    right.sort();
    left == right
}

#[test]
fn glob_age_rounds_whole_units_up_independent_of_sort() {
    // now is absolute. File stamps are offsets from it, never the host clock.
    const NOW: i64 = 1_800_000_000;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, ago) in [
        ("n_future", -30),
        ("n_now", 0),
        ("n_1s", 1),
        ("n_59s", 59),
        ("n_60s", 60),
        ("n_61s", 61),
        ("n_3599s", 3_599),
        ("n_3600s", 3_600),
        ("n_3601s", 3_601),
        ("n_86399s", 86_399),
        ("n_86400s", 86_400),
        ("n_86401s", 86_401),
        ("n_2d", 172_800),
        ("n_2d1s", 172_801),
        ("n_604799s", 604_799),
        ("n_604800s", 604_800),
        ("n_604801s", 604_801),
        ("n_2591999s", 2_591_999),
        ("n_2592000s", 2_592_000),
        ("n_2592001s", 2_592_001),
    ] {
        place(root, name, NOW - ago, NOW - ago);
    }
    // Access and modification differ, so `a` and `m` cannot pass on the same stamp.
    place(root, "z_access", NOW - 86_401, NOW - 3_600);
    place(root, "z_modify", NOW - 3_600, NOW - 86_401);

    let (mut session, fds) = aged_shell(root, NOW);
    let all = [
        "n_1s",
        "n_2591999s",
        "n_2592000s",
        "n_2592001s",
        "n_2d",
        "n_2d1s",
        "n_3599s",
        "n_3600s",
        "n_3601s",
        "n_59s",
        "n_604799s",
        "n_604800s",
        "n_604801s",
        "n_60s",
        "n_61s",
        "n_86399s",
        "n_86400s",
        "n_86401s",
        "n_future",
        "n_now",
        "z_access",
        "z_modify",
    ];
    let by_mtime = [
        "n_future",
        "n_now",
        "n_1s",
        "n_59s",
        "n_60s",
        "n_61s",
        "n_3599s",
        "n_3600s",
        "z_modify",
        "n_3601s",
        "n_86399s",
        "n_86400s",
        "n_86401s",
        "z_access",
        "n_2d",
        "n_2d1s",
        "n_604799s",
        "n_604800s",
        "n_604801s",
        "n_2591999s",
        "n_2592000s",
        "n_2592001s",
    ];
    assert_glob(&mut session, &fds, "*(N)", &all);
    assert_glob(&mut session, &fds, "*(omN)", &by_mtime);
    assert_ne!(all.join(" "), by_mtime.join(" "));

    let age0 = ["n_future", "n_now"];
    // One second rounds up to 1 of every larger unit, so `-1` is only age 0.
    for pattern in [
        "*(m0N)", "*(m-1N)", "*(md-1N)", "*(mh-1N)", "*(mm-1N)", "*(ms0N)", "*(ms-1N)", "*(mM-1N)",
    ] {
        assert_glob(&mut session, &fds, pattern, &age0);
    }
    let hour = [
        "n_1s", "n_3599s", "n_3600s", "n_59s", "n_60s", "n_61s", "z_modify",
    ];
    let hour_om = [
        "n_1s", "n_59s", "n_60s", "n_61s", "n_3599s", "n_3600s", "z_modify",
    ];
    let hour_oldest = [
        "n_3600s", "z_modify", "n_3599s", "n_61s", "n_60s", "n_59s", "n_1s",
    ];
    let hour_rev_name = [
        "z_modify", "n_61s", "n_60s", "n_59s", "n_3600s", "n_3599s", "n_1s",
    ];
    assert_glob(&mut session, &fds, "*(mh1N)", &hour);
    assert_glob(&mut session, &fds, "*(mh1omN)", &hour_om);
    assert_glob(&mut session, &fds, "*(ommh1N)", &hour_om);
    assert_glob(&mut session, &fds, "*(mh1OmN)", &hour_oldest);
    assert_glob(&mut session, &fds, "*(mh1OnN)", &hour_rev_name);
    assert_glob(&mut session, &fds, "*(mh1.N)", &hour);
    assert_glob(&mut session, &fds, "*(-mh1N)", &hour);
    let plain = glob_names(&mut session, &fds, "*(mh1N)");
    let timed = glob_names(&mut session, &fds, "*(mh1omN)");
    let reversed = glob_names(&mut session, &fds, "*(mh1OnN)");
    assert_ne!(plain, timed);
    assert_ne!(plain, reversed);
    assert_ne!(timed, reversed);
    assert!(same_members(&plain, &timed));
    assert!(same_members(&plain, &reversed));
    // 3600 stays 1 hour; 3601 is 2. 3599 is still 1.
    assert_glob(&mut session, &fds, "*(mh2N)", &["n_3601s"]);
    assert_glob(
        &mut session,
        &fds,
        "*(mh-2N)",
        &[
            "n_1s", "n_3599s", "n_3600s", "n_59s", "n_60s", "n_61s", "n_future", "n_now",
            "z_modify",
        ],
    );
    assert_glob(
        &mut session,
        &fds,
        "*(mh+1N)",
        &[
            "n_2591999s",
            "n_2592000s",
            "n_2592001s",
            "n_2d",
            "n_2d1s",
            "n_3601s",
            "n_604799s",
            "n_604800s",
            "n_604801s",
            "n_86399s",
            "n_86400s",
            "n_86401s",
            "z_access",
        ],
    );
    let access_hour = [
        "n_1s", "n_3599s", "n_3600s", "n_59s", "n_60s", "n_61s", "z_access",
    ];
    assert_glob(&mut session, &fds, "*(ah1N)", &access_hour);
    assert_ne!(hour.join(" "), access_hour.join(" "));
    assert_glob(
        &mut session,
        &fds,
        "*(ah1,mh1N)",
        &[
            "n_1s", "n_3599s", "n_3600s", "n_59s", "n_60s", "n_61s", "z_access", "z_modify",
        ],
    );
    assert_glob(
        &mut session,
        &fds,
        "*(ah1mh1N)",
        &["n_1s", "n_3599s", "n_3600s", "n_59s", "n_60s", "n_61s"],
    );

    let day = [
        "n_1s", "n_3599s", "n_3600s", "n_3601s", "n_59s", "n_60s", "n_61s", "n_86399s", "n_86400s",
        "z_modify",
    ];
    let day_two = ["n_2d", "n_86401s", "z_access"];
    let older_than_day = [
        "n_2591999s",
        "n_2592000s",
        "n_2592001s",
        "n_2d",
        "n_2d1s",
        "n_604799s",
        "n_604800s",
        "n_604801s",
        "n_86401s",
        "z_access",
    ];
    let older_than_two = [
        "n_2591999s",
        "n_2592000s",
        "n_2592001s",
        "n_2d1s",
        "n_604799s",
        "n_604800s",
        "n_604801s",
    ];
    assert_glob(&mut session, &fds, "*(m1N)", &day);
    assert_glob(&mut session, &fds, "*(md1N)", &day);
    assert_glob(&mut session, &fds, "*(m2N)", &day_two);
    assert_glob(&mut session, &fds, "*(md2N)", &day_two);
    assert_glob(&mut session, &fds, "*(m+1N)", &older_than_day);
    assert_glob(&mut session, &fds, "*(md+1N)", &older_than_day);
    assert_glob(&mut session, &fds, "*(md+2N)", &older_than_two);
    assert_glob(&mut session, &fds, "*(m1m2N)", &[]);
    assert_glob(
        &mut session,
        &fds,
        "*(m1,m2N)",
        &[
            "n_1s", "n_2d", "n_3599s", "n_3600s", "n_3601s", "n_59s", "n_60s", "n_61s", "n_86399s",
            "n_86400s", "n_86401s", "z_access", "z_modify",
        ],
    );
    let positive = glob_names(&mut session, &fds, "*(m+0N)");
    let positive_secs = glob_names(&mut session, &fds, "*(ms+0N)");
    assert_eq!(positive, positive_secs, "one second rounds up to one day");
    assert_eq!(positive.len(), 20, "{}", positive.join(" "));
    assert!(positive.iter().any(|name| name == "n_1s"));
    assert!(
        !positive
            .iter()
            .any(|name| name == "n_now" || name == "n_future")
    );

    assert_glob(&mut session, &fds, "*(mm1N)", &["n_1s", "n_59s", "n_60s"]);
    assert_glob(&mut session, &fds, "*(mm2N)", &["n_61s"]);
    assert_glob(&mut session, &fds, "*(ms1N)", &["n_1s"]);
    assert_glob(&mut session, &fds, "*(ms3600N)", &["n_3600s", "z_modify"]);
    assert_glob(&mut session, &fds, "*(mh1ms1N)", &["n_1s"]);
    assert_glob(
        &mut session,
        &fds,
        "*(mh1ms3600N)",
        &["n_3600s", "z_modify"],
    );
    assert_glob(
        &mut session,
        &fds,
        "*(mh-1,ms3601N)",
        &["n_3601s", "n_future", "n_now"],
    );
    assert_glob(&mut session, &fds, "*(mw2N)", &["n_604801s"]);
    assert_glob(&mut session, &fds, "*(mM2N)", &["n_2592001s"]);
    assert_glob(&mut session, &fds, "*(mM+1N)", &["n_2592001s"]);
    assert_glob(&mut session, &fds, "*(aM2N)", &["n_2592001s"]);
    let week = glob_names(&mut session, &fds, "*(mw1N)");
    let week_sorted = glob_names(&mut session, &fds, "*(mw1omN)");
    assert_ne!(week, week_sorted);
    assert!(same_members(&week, &week_sorted));
    assert_eq!(week.len(), 16, "{}", week.join(" "));
    assert!(week.iter().any(|name| name == "n_604800s"));
    assert!(week.iter().any(|name| name == "n_1s"));
    assert!(
        !week
            .iter()
            .any(|name| name == "n_604801s" || name == "n_2591999s" || name == "n_now")
    );
    let month = glob_names(&mut session, &fds, "*(mM1N)");
    assert_eq!(month.len(), 19, "{}", month.join(" "));
    assert!(month.iter().any(|name| name == "n_2592000s"));
    assert!(month.iter().any(|name| name == "n_1s"));
    assert!(
        !month
            .iter()
            .any(|name| name == "n_2592001s" || name == "n_future")
    );

    let negated = glob_names(&mut session, &fds, "*(^mh1N)");
    assert_eq!(negated.len(), 15, "{}", negated.join(" "));
    assert!(negated.iter().any(|name| name == "n_3601s"));
    assert!(negated.iter().any(|name| name == "n_future"));
    assert!(
        !negated
            .iter()
            .any(|name| name == "n_1s" || name == "z_modify")
    );

    session.shell.options.insert_id(opt!("extendedglob"));
    assert_glob(&mut session, &fds, "*(#qm+1N)", &older_than_day);
    assert_glob(&mut session, &fds, "*(#qmh-1N)", &age0);
}

#[test]
fn glob_age_boundary_moves_with_the_injected_clock() {
    const NOW: i64 = 1_800_000_000;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, ago) in [
        ("under", 3_599),
        ("edge", 3_600),
        ("over", 3_601),
        ("sec", 1),
        ("zero", 0),
    ] {
        place(root, name, NOW - ago, NOW - ago);
    }
    let (mut session, fds) = aged_shell(root, NOW);
    // `sec` is one second old, which already counts as one hour.
    assert_glob(&mut session, &fds, "*(mh1N)", &["edge", "sec", "under"]);
    assert_glob(&mut session, &fds, "*(mh2N)", &["over"]);
    assert_glob(&mut session, &fds, "*(mh-1N)", &["zero"]);
    assert_glob(&mut session, &fds, "*(mh+1N)", &["over"]);
    assert_glob(&mut session, &fds, "*(ms1N)", &["sec"]);
    assert_glob(&mut session, &fds, "*(ms0N)", &["zero"]);
    assert_glob(&mut session, &fds, "*(ms-1N)", &["zero"]);

    let (mut later, fds) = aged_shell(root, NOW + 1);
    // The exact hour steps up to two. The file that was "now" becomes one second, hence one hour.
    assert_glob(&mut later, &fds, "*(mh1N)", &["sec", "under", "zero"]);
    assert_glob(&mut later, &fds, "*(mh2N)", &["edge", "over"]);
    assert_glob(&mut later, &fds, "*(mh-1N)", &[]);
    assert_glob(&mut later, &fds, "*(ms1N)", &["zero"]);
    assert_glob(&mut later, &fds, "*(ms2N)", &["sec"]);
}

#[test]
fn glob_age_rejects_a_partial_qualifier_and_keeps_other_letters() {
    const NOW: i64 = 1_800_000_000;
    let dir = tempfile::tempdir().unwrap();
    let (mut session, fds) = aged_shell(dir.path(), NOW);
    for pattern in [
        "*(m+)", "*(mh)", "*(mh-)", "*(mh+)", "*(md)", "*(mm)", "*(aM)", "*(c+)",
    ] {
        let mut group = Group::default();
        let mut out = vec![];
        let raw = pattern.as_bytes().to_vec();
        let message = session
            .shell
            .generate(raw.clone(), raw, &mut group, &mut out, &fds)
            .expect_err(pattern)
            .message;
        assert!(
            message.contains("invalid age qualifier"),
            "{pattern}: {message}"
        );
        assert!(out.is_empty());
    }
    for pattern in ["*(m)", "*(a)", "*(c)", "*(q)", "*(d)", "*(h)"] {
        let mut group = Group::default();
        let mut out = vec![];
        let raw = pattern.as_bytes().to_vec();
        let message = session
            .shell
            .generate(raw.clone(), raw, &mut group, &mut out, &fds)
            .expect_err(pattern)
            .message;
        assert!(
            message.contains("unknown file attribute"),
            "{pattern}: {message}"
        );
    }
    let mut group = Group::default();
    let mut out = vec![];
    let raw = b"*(sN)".to_vec();
    session
        .shell
        .generate(raw.clone(), raw, &mut group, &mut out, &fds)
        .expect("bare s stays a permission test");
    let raw = b"*(m999999999999999999999N)".to_vec();
    let message = session
        .shell
        .generate(raw.clone(), raw, &mut group, &mut out, &fds)
        .expect_err("overflow")
        .message;
    assert!(message.contains("invalid age qualifier"), "{message}");
}

#[test]
fn glob_change_time_uses_the_injected_clock_not_mtime() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inode");
    let file = fs::File::create(&path).unwrap();
    let times = fs::FileTimes::new()
        .set_accessed(epoch_time(5_000))
        .set_modified(epoch_time(8_000));
    #[cfg(windows)]
    let times = {
        use std::os::windows::fs::FileTimesExt;
        times.set_created(epoch_time(1_700_000_000))
    };
    file.set_times(times).unwrap();
    drop(file);
    let meta = fs::symlink_metadata(&path).unwrap();
    let stamp = change_epoch(&meta).unwrap();
    assert_ne!(stamp, 8_000, "change time must not be mtime");
    assert_ne!(stamp, 5_000, "change time must not be atime");
    #[cfg(windows)]
    assert_eq!(stamp, 1_700_000_000);
    // mtime stays at 8000, so an hour-scale `m` test cannot succeed near `stamp`.
    let checks = [
        (0_i64, "*(cs0N)", true),
        (0, "*(cs1N)", false),
        (0, "*(ch0N)", true),
        (0, "*(ch1N)", false),
        (0, "*(c-1N)", true),
        (0, "*(ms0N)", false),
        (1, "*(cs1N)", true),
        (1, "*(cs-1N)", false),
        (1, "*(ch1N)", true),
        (1, "*(c-1N)", false),
        (1, "*(c1N)", true),
        (59, "*(cm1N)", true),
        (60, "*(cm1N)", true),
        (61, "*(cm1N)", false),
        (61, "*(cm2N)", true),
        (3_599, "*(ch1N)", true),
        (3_599, "*(ch2N)", false),
        (3_600, "*(ch1N)", true),
        (3_600, "*(ch2N)", false),
        (3_601, "*(ch1N)", false),
        (3_601, "*(ch2N)", true),
        (3_601, "*(ch+1N)", true),
        (3_601, "*(ch-2N)", false),
        (3_601, "*(mh1N)", false),
        (3_601, "*(ah1N)", false),
        (7_200, "*(ch2N)", true),
        (7_200, "*(ch3N)", false),
        (7_200, "*(ch+1N)", true),
        (7_200, "*(ch-2N)", false),
        (86_400, "*(c1N)", true),
        (86_400, "*(cd1N)", true),
        (86_400, "*(c2N)", false),
        (86_400, "*(c+1N)", false),
        (86_401, "*(cd2N)", true),
        (86_401, "*(cd+1N)", true),
        (86_401, "*(c-1N)", false),
    ];
    for (offset, pattern, want) in checks {
        let (mut session, fds) = aged_shell(dir.path(), stamp + offset);
        let got = glob_names(&mut session, &fds, pattern);
        let expect: &[&str] = if want { &["inode"] } else { &[] };
        assert_eq!(got.join(" "), expect.join(" "), "offset {offset} {pattern}");
    }
}

#[cfg(unix)]
#[test]
fn glob_age_follow_reads_the_target_modification_time() {
    use std::os::unix::fs::symlink;
    const NOW: i64 = 2_000_000_000;
    let dir = tempfile::tempdir().unwrap();
    place(dir.path(), "target", NOW - 3_600, NOW - 3_600);
    symlink("target", dir.path().join("link")).unwrap();
    let (mut session, fds) = aged_shell(dir.path(), NOW);
    assert_glob(&mut session, &fds, "*(mh1N)", &["target"]);
    assert_glob(&mut session, &fds, "*(-mh1N)", &["link", "target"]);
}

#[cfg(test)]
#[path = "tests/d02_unreadable.rs"]
mod d02_unreadable;
