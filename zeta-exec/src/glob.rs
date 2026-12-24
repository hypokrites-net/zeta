//! Filename generation follows zsh Src/glob.c. Paul Falstad's notice applies (THIRD-PARTY-NOTICES.md).
use super::{
    Data, Descriptors, Fault, Result, Shell, bounds,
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

fn glob_root(source: &[u8]) -> usize {
    // A UNC server and share form one root. Walking from just the two
    // separators would resolve the server as a child of the current drive.
    #[cfg(windows)]
    if let Some(unc) = source.strip_prefix(b"//") {
        let mut parts = unc.split(|&b| b == b'/');
        if let (Some(server), Some(share)) = (parts.next(), parts.next())
            && !server.is_empty()
            && !share.is_empty()
            && !magic(server, false)
            && !magic(share, false)
            && server != b"."
        {
            let end = 3 + server.len() + share.len();
            return end + source[end..].iter().take_while(|&&b| b == b'/').count();
        }
    }
    let drive = if cfg!(windows)
        && source.len() >= 2
        && source[0].is_ascii_alphabetic()
        && source[1] == b':'
    {
        2
    } else {
        0
    };
    drive + source[drive..].iter().take_while(|&&b| b == b'/').count()
}

#[cfg(windows)]
#[test]
fn glob_root_keeps_the_unc_share_together() {
    // Parsing only. Never contact a share in a unit test.
    let root = ["", "", "server", "share", ""].join("/");
    let pattern = format!("{root}functions/VCS_INFO_*");
    assert_eq!(glob_root(pattern.as_bytes()), root.len());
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
            // Time is the user's to give, as in zsh. Memory is not.
            visits: usize::MAX,
            pending: bounds::MEMORY,
            retained: bounds::MEMORY,
            results: bounds::MEMORY / size_of::<Vec<u8>>(),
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
    filters: Vec<Filter>,
    numeric: Option<bool>,
    mark_types: bool,
    mark_follow: bool,
    null: bool,
    dots: bool,
    order: Vec<(SortKey, bool)>,
    mark_dirs: bool,
    before: Vec<Vec<u8>>,
    after: Vec<Vec<u8>>,
    alternatives: Vec<Qualifiers>,
    subscript: Option<String>,
    modifiers: Vec<Modifier>,
    tests: Vec<(Vec<u8>, bool)>,
    // `Y n`: stop scanning after n matches (zsh's short-circuit). 0 is no limit.
    limit: usize,
}

#[derive(PartialEq)]
enum SortKey {
    Name,
    Unsorted,
    Depth,
    Attribute(u8, bool),
    Command(Vec<u8>),
}

struct Filter {
    follow: bool,
    negate: bool,
    test: Test,
}

enum Test {
    Type(u8),
    Owner(u8, u32),
    Mode(Mode),
    Number {
        kind: u8,
        scale: u64,
        comparison: std::cmp::Ordering,
        count: u64,
    },
}

#[derive(Default)]
struct Mode {
    mask: u32,
    bits: u32,
}

impl Mode {
    fn clause(&mut self, clause: &[u8]) -> Result<()> {
        let classes = clause.iter().take_while(|c| b"ugoa".contains(c)).count();
        let (who, mut permissions) = clause.split_at(classes);
        let op = match permissions.split_first() {
            Some((&op @ (b'+' | b'-' | b'='), rest)) => {
                permissions = rest;
                op
            }
            _ if who.is_empty() => b'=',
            _ => return Err(Fault::error("invalid mode qualifier")),
        };
        let mut bits = 0;
        let mut mask = 0;
        if who.is_empty() {
            for &digit in permissions {
                bits <<= 3;
                mask <<= 3;
                if digit != b'?' {
                    if !matches!(digit, b'0'..=b'7') {
                        return Err(Fault::error("invalid mode qualifier"));
                    }
                    bits |= u32::from(digit - b'0');
                    mask |= 7;
                }
            }
        } else {
            for (class, shift, special) in [(b'u', 6, 0o4000), (b'g', 3, 0o2000), (b'o', 0, 0o1000)]
            {
                if !who.contains(&class) && !who.contains(&b'a') {
                    continue;
                }
                mask |= (7 << shift) | special;
                for &permission in permissions {
                    bits |= match permission {
                        b'r' => 4 << shift,
                        b'w' => 2 << shift,
                        b'x' => 1 << shift,
                        b'0'..=b'7' => u32::from(permission - b'0') << shift,
                        b's' if class != b'o' => special,
                        b't' if class == b'o' => special,
                        b's' | b't' => 0,
                        _ => return Err(Fault::error("invalid permission")),
                    };
                }
            }
        }
        if op != b'=' {
            mask = bits;
        }
        self.mask |= mask;
        self.bits = (self.bits & !mask) | if op == b'-' { 0 } else { bits };
        Ok(())
    }

    fn parse(s: &mut &[u8]) -> Result<Self> {
        let mut mode = Self::default();
        if s.first().is_some_and(|c| b"01234567?+-=".contains(c)) {
            let sign = usize::from(b"+-=".contains(&s[0]));
            let n = sign
                + s[sign..]
                    .iter()
                    .take_while(|c| b"01234567?".contains(c))
                    .count();
            if n == sign {
                return Err(Fault::error("number expected"));
            }
            mode.clause(&s[..n])?;
            *s = &s[n..];
        } else {
            let (spec, n) = qualifier_script(s, &[])?;
            for clause in spec.split(|c| *c == b',') {
                mode.clause(clause)?;
            }
            *s = &s[n..];
        }
        Ok(mode)
    }
}

enum Modifier {
    Path(u8, usize),
    Substitute(super::modifiers::Substitution),
}

fn number(s: &mut &[u8]) -> Result<u64> {
    let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
    let value = std::str::from_utf8(&s[..digits])
        .ok()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| Fault::error("number expected"))?;
    *s = &s[digits..];
    Ok(value)
}

fn numeric_test(kind: u8, s: &mut &[u8]) -> Result<Test> {
    let scale = match (kind, s.first()) {
        (b'L', Some(b'p' | b'P')) => 512,
        (b'L', Some(b'k' | b'K')) => 1 << 10,
        (b'L', Some(b'm' | b'M')) => 1 << 20,
        (b'L', Some(b'g' | b'G')) => 1 << 30,
        (b'L', Some(b't' | b'T')) => 1 << 40,
        (b'L' | b'l' | b'd', _) => 0,
        (_, Some(b's')) => 1,
        (_, Some(b'm')) => 60,
        (_, Some(b'h')) => 3600,
        (_, Some(b'd')) => 86400,
        (_, Some(b'w')) => 604800,
        (_, Some(b'M')) => 2592000,
        _ => 0,
    };
    if scale != 0 {
        *s = &s[1..];
    }
    let comparison = match (kind, s.first()) {
        (b'd', _) => std::cmp::Ordering::Equal,
        (_, Some(b'+')) => {
            *s = &s[1..];
            std::cmp::Ordering::Greater
        }
        (_, Some(b'-')) => {
            *s = &s[1..];
            std::cmp::Ordering::Less
        }
        _ => std::cmp::Ordering::Equal,
    };
    let count = number(s)?;
    let scale = if scale == 0 && matches!(kind, b'm' | b'a' | b'c') {
        86400
    } else {
        scale.max(1)
    };
    Ok(Test::Number {
        kind,
        scale,
        comparison,
        count,
    })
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
                    bare && (!extended || s[j + 1] != b'#')
                        || extended && s[j + 1..].starts_with(b"#q")
                });
            }
            b')' => {
                // Adjacent (#q...) groups form one list of qualifiers.
                chain = if explicit
                    && (s[i + 1..].starts_with(b"(#q") || bare && s[i + 1..].starts_with(b"("))
                {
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
        let mut follow = false;
        let mut mark_types = false;
        let mut mark_follow = false;
        let mut numeric = None;
        while let Some((&b, rest)) = s.split_first() {
            s = rest;
            let mut filter = |test| {
                q.filters.push(Filter {
                    follow,
                    negate,
                    test,
                })
            };
            match b {
                b')' if s.starts_with(b"(#q") => s = &s[3..],
                b')' if s.starts_with(b"(") => s = &s[1..],
                b',' => {
                    alternatives.push(std::mem::take(&mut q));
                    negate = false;
                    follow = false;
                }
                b'.' | b'/' | b'@' | b'*' | b'F' | b'=' | b'p' => filter(Test::Type(b)),
                b'%' => {
                    let kind = if matches!(s.first(), Some(b'b' | b'c')) {
                        let k = s[0];
                        s = &s[1..];
                        k
                    } else {
                        b
                    };
                    filter(Test::Type(kind));
                }
                b'-' => follow = !follow,
                b'M' => {
                    mark_dirs = !negate;
                    mark_follow = follow;
                }
                b'T' => {
                    mark_types = !negate;
                    mark_follow = follow;
                }
                b'n' => numeric = Some(!negate),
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
                    qualifier_command(&mut s, "missing identifier after `+'")?,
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
                b'u' | b'g' => {
                    let id = if s.first().is_some_and(u8::is_ascii_digit) {
                        u32::try_from(number(&mut s)?)
                            .map_err(|_| Fault::error("invalid owner qualifier"))?
                    } else {
                        let (name, n) = qualifier_script(s, &[])?;
                        s = &s[n..];
                        super::platform::identity_name(&name, b == b'g').ok_or_else(|| {
                            if b == b'g' {
                                return Fault::error("unknown group");
                            }

                            Fault::error(format!(
                                "unknown username '{}'",
                                String::from_utf8_lossy(&name)
                            ))
                        })?
                    };
                    filter(Test::Owner(b, id));
                }
                b'f' => filter(Test::Mode(Mode::parse(&mut s)?)),
                b'D' => dots = !negate,
                b'o' | b'O' => {
                    if order.len() == 12 {
                        return Err(Fault::error("too many glob sort specifiers"));
                    }
                    let Some((&kind, rest)) = s.split_first() else {
                        return Err(Fault::error("unknown sort specifier"));
                    };
                    s = rest;
                    let key = match kind {
                        b'n' => SortKey::Name,
                        b'N' => SortKey::Unsorted,
                        b'd' => SortKey::Depth,
                        b'L' | b'l' | b'm' | b'a' | b'c' => SortKey::Attribute(kind, follow),
                        b'e' => {
                            let (code, n) = qualifier_script(s, &quoted[spec.len() - s.len()..])?;
                            s = &s[n..];
                            SortKey::Command(code)
                        }
                        b'+' => SortKey::Command(qualifier_command(
                            &mut s,
                            "missing identifier after `+'",
                        )?),
                        _ => return Err(Fault::error("unknown sort specifier")),
                    };
                    if !matches!(key, SortKey::Command(_)) && order.iter().any(|(k, _)| *k == key) {
                        return Err(Fault::error("doubled sort specifier"));
                    }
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
                    filter(Test::Mode(Mode { mask, bits: mask }));
                }
                b'U' => filter(Test::Owner(b'u', super::platform::identity("EUID"))),
                b'G' => filter(Test::Owner(b'g', super::platform::identity("EGID"))),
                b'L' | b'l' | b'd' | b'm' | b'a' | b'c' => filter(numeric_test(b, &mut s)?),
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
                b':' => {
                    loop {
                        if s.starts_with(b"s") || s.starts_with(b"gs") || s.starts_with(b"fs") {
                            let raw = zeta_parse::decode_source(s);
                            let (sub, tail) = super::modifiers::Substitution::parse(&raw)?;
                            let used = raw[..raw.len() - tail.len()].chars().count();
                            s = match raw.encoding() {
                                zeta_lex::SourceEncoding::SingleByte => &s[used..],
                                zeta_lex::SourceEncoding::Utf8 => &s[raw.len() - tail.len()..],
                            };
                            q.modifiers.push(Modifier::Substitute(sub));
                        } else if s.first().is_some_and(|c| b"threPaAul".contains(c)) {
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
                        } else {
                            break;
                        }
                        let Some(rest) = s.strip_prefix(b":") else {
                            break;
                        };
                        s = rest;
                    }
                    break;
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
        q.mark_types = mark_types;
        q.mark_follow = mark_follow;
        q.numeric = numeric;
        q.order = order;
        q.limit = limit;
        Ok(q)
    }
    fn accepts(
        &self,
        path: &Path,
        meta: &fs::Metadata,
        shell: &Shell<'_>,
        access: &mut [Option<(u32, u32, u32)>; 2],
        now: i64,
    ) -> Result<bool> {
        let mut target = None;
        for filter in &self.filters {
            let follow = filter.follow && meta.is_symlink();
            let meta = if follow {
                target
                    .get_or_insert_with(|| fs::metadata(path).ok())
                    .as_ref()
                    .unwrap_or(meta)
            } else {
                meta
            };
            let matched = match &filter.test {
                Test::Owner(..) | Test::Mode(_) => {
                    let slot = &mut access[usize::from(follow)];
                    if slot.is_none() {
                        *slot = Some(super::platform::file_access(path, meta, follow)?);
                    }
                    let (uid, gid, mode) = slot.unwrap();
                    match &filter.test {
                        Test::Owner(b'u', id) => uid == *id,
                        Test::Owner(_, id) => gid == *id,
                        Test::Mode(m) => mode & m.mask == m.bits,
                        _ => unreachable!(),
                    }
                }
                Test::Number {
                    kind,
                    scale,
                    comparison,
                    count,
                } => {
                    // Sizes round up. Ages truncate signed differences toward zero.
                    let value = match kind {
                        b'L' => Some(i128::from(meta.len().div_ceil(*scale))),
                        b'd' | b'l' => inode_value(meta, *kind).map(i128::from),
                        _ => file_epoch(meta, *kind).map(|stamp| {
                            (i128::from(now) - i128::from(stamp)) / i128::from(*scale)
                        }),
                    };
                    value.is_some_and(|value| value.cmp(&i128::from(*count)) == *comparison)
                }
                Test::Type(kind) => match kind {
                    b'.' => meta.is_file(),
                    b'/' => meta.is_dir(),
                    b'@' => meta.is_symlink(),
                    b'F' => {
                        meta.is_dir()
                            && fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
                    }
                    b'%' => matches!(special_type(meta), b'b' | b'c'),
                    b'*' => executable(path, meta, shell),
                    _ => special_type(meta) == *kind,
                },
            };
            if matched == filter.negate {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn needs_metadata(&self) -> bool {
        !self.filters.is_empty() || !self.tests.is_empty()
    }

    #[cfg(windows)]
    fn needs_access(&self) -> bool {
        let mut tests = self.filters.iter().map(|filter| &filter.test);
        tests.any(|test| matches!(test, Test::Owner(..) | Test::Mode(_)))
    }
}

/// Owner, group and mode of the files that come next, read by several threads
/// at once. `compinit` asks for a thousand of them at every start.
#[cfg(windows)]
#[derive(Default)]
struct RightsAhead {
    wanted: bool,
    known: std::collections::HashMap<PathBuf, (u32, u32, u32)>,
    /// So many files are left before it is worth looking ahead again.
    pause: usize,
}

#[cfg(windows)]
impl RightsAhead {
    const FEWEST: usize = 32;
    const MOST: usize = 4096;

    /// What is known of `path`. `ahead` gives the files after it. A file that
    /// could not be read is left to the one who asks, with its error.
    fn of(&mut self, path: &Path, ahead: impl FnOnce() -> Vec<PathBuf>) -> Option<(u32, u32, u32)> {
        if let Some(rights) = self.known.remove(path) {
            return Some(rights);
        }
        if !self.known.is_empty() || self.pause > 0 {
            self.pause = self.pause.saturating_sub(1);
            return None;
        }
        let mut paths = ahead();
        paths.truncate(Self::MOST);
        if paths.len() >= Self::FEWEST {
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
            std::thread::scope(|scope| {
                let workers: Vec<_> = paths
                    .chunks(paths.len().div_ceil(threads))
                    .filter_map(|part| {
                        let worker = std::thread::Builder::new();
                        let worker = worker.spawn_scoped(scope, move || {
                            let read = |path: &PathBuf| {
                                let rights = super::platform::file_rights(path).ok()?;
                                Some((path.clone(), rights))
                            };
                            part.iter().filter_map(read).collect::<Vec<_>>()
                        });
                        worker.ok()
                    })
                    .collect();
                for worker in workers {
                    self.known.extend(worker.join().unwrap_or_default());
                }
            });
        }
        self.pause = paths.len() - self.known.len();
        None
    }
}

fn inode_value(_meta: &fs::Metadata, _kind: u8) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(if _kind == b'd' {
            _meta.dev()
        } else {
            _meta.nlink()
        })
    }
    #[cfg(windows)]
    {
        None
    }
}

fn executable(_path: &Path, meta: &fs::Metadata, _shell: &Shell<'_>) -> bool {
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        super::platform::executable(_path, &_shell.environment)
    }
}

fn special_type(_meta: &fs::Metadata) -> u8 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let ty = _meta.file_type();
        if ty.is_fifo() {
            return b'p';
        }
        if ty.is_socket() {
            return b'=';
        }
        if ty.is_block_device() {
            return b'b';
        }
        if ty.is_char_device() {
            return b'c';
        }
    }
    0
}

fn type_mark(path: &Path, meta: &fs::Metadata, shell: &Shell<'_>) -> u8 {
    if meta.is_dir() {
        b'/'
    } else if meta.is_symlink() {
        b'@'
    } else if executable(path, meta, shell) {
        b'*'
    } else {
        match special_type(meta) {
            b'p' => b'|',
            b'=' => b'=',
            b'b' => b'#',
            b'c' => b'%',
            _ => b' ',
        }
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
            Modifier::Path(m @ (b'u' | b'l'), _) => {
                let mut result = Vec::new();
                for chunk in name.utf8_chunks() {
                    let text = if *m == b'u' {
                        chunk.valid().to_uppercase()
                    } else {
                        chunk.valid().to_lowercase()
                    };
                    result.extend(text.as_bytes());
                    result.extend(chunk.invalid());
                }
                name = result;
            }
            Modifier::Path(m, count) => path_modifier(&mut name, *m, *count, shell)?,
            Modifier::Substitute(sub) => {
                sub.apply(shell, std::slice::from_mut(&mut name), fds, true, None)?;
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
            // The root has no last component.
            if name.as_slice() == b"/" {
                name.clear();
            } else if let Some(start) = starts.nth_back(components.saturating_sub(1)) {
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
    active_magic(s, extended, false, 0)
}
fn active_magic(s: &[u8], extended: bool, ksh: bool, mask: u16) -> bool {
    let mut iter = s.iter().copied().enumerate();
    while let Some((i, c)) = iter.next() {
        if c == b'\\' {
            iter.next();
        } else if ksh && c == b'(' && i > 0 && b"?*+!@".contains(&s[i - 1]) {
            return true;
        } else if crate::pattern::disabled(mask, c as char) {
            continue;
        } else if b"*?[(|".contains(&c)
            || c == b'<' && zeta_lex::numeric_glob_len(&s[i..]).is_some()
            || extended && b"#^".contains(&c)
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
enum RepeatMatcher {
    Literal(Vec<u8>),
    Wild(Pattern),
}

enum Segment {
    Literal(Vec<u8>),
    Wild(Pattern),
    Recursive(bool),
    RepeatDir { matcher: RepeatMatcher, min: usize },
}

enum RawPart<'a> {
    Normal(&'a [u8]),
    RepeatDir { pattern: &'a [u8], min: usize },
}

// Parse `(PATTERN/)#` or `(PATTERN/)##` at the start of a path remainder.
// PATTERN is one pattern without a slash, followed by `/` and `)`. Its own
// alternatives, as in `(a|b/)#`, all take that slash.
fn parse_repeat_dir(rest: &[u8]) -> Option<(RawPart<'_>, &[u8])> {
    if !rest.starts_with(b"(") {
        return None;
    }
    let mut i = 1;
    let mut depth = 1usize;
    let mut slash_at_end = None;
    while i < rest.len() {
        match rest[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'[' => {
                i += 1;
                if rest.get(i).is_some_and(|&b| matches!(b, b'^' | b'!')) {
                    i += 1;
                }
                if rest.get(i) == Some(&b']') {
                    i += 1;
                }
                while i < rest.len() && rest[i] != b']' {
                    if rest[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if rest[i] == b'['
                        && rest
                            .get(i + 1)
                            .is_some_and(|&b| matches!(b, b':' | b'.' | b'='))
                    {
                        let delim = rest[i + 1];
                        i += 2;
                        while i + 1 < rest.len() && !(rest[i] == delim && rest[i + 1] == b']') {
                            i += 1;
                        }
                        if i + 1 < rest.len() {
                            i += 2;
                            continue;
                        }
                    }
                    i += 1;
                }
                if i >= rest.len() {
                    return None;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    let slash = slash_at_end?;
                    if slash + 1 != i || slash == 1 {
                        return None;
                    }
                    let after_paren = &rest[i + 1..];
                    let (min, after) = if let Some(r) = after_paren.strip_prefix(b"##") {
                        (1, r)
                    } else {
                        (0, after_paren.strip_prefix(b"#")?)
                    };
                    if after.starts_with(b"#") {
                        return None;
                    }
                    let pattern = &rest[1..slash];
                    return Some((RawPart::RepeatDir { pattern, min }, after));
                }
            }
            b'/' => {
                if depth == 1 && rest.get(i + 1) == Some(&b')') {
                    slash_at_end = Some(i);
                } else {
                    return None;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

enum ScanError {
    Pattern,
    Other(Fault),
}

struct GlobMatch {
    name: Vec<u8>,
    attributes: Vec<i128>,
    keys: Vec<Vec<u8>>,
}

// od compares depth relative to the last common directory. Ignore a
// directory mark at the very end of a name.
fn depth_order(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    let a = a.strip_suffix(b"/").unwrap_or(a);
    let b = b.strip_suffix(b"/").unwrap_or(b);
    let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    b[common..]
        .contains(&b'/')
        .cmp(&a[common..].contains(&b'/'))
}

fn sort_attribute(meta: &fs::Metadata, kind: u8) -> i128 {
    match kind {
        b'L' => i128::from(meta.len()),
        b'l' => i128::from(inode_value(meta, kind).unwrap_or_default()),
        _ => {
            // Newest first. Preserve sub-second differences.
            let seconds = file_epoch(meta, kind).unwrap_or_default();
            #[cfg(unix)]
            let nanos = {
                use std::os::unix::fs::MetadataExt;
                match kind {
                    b'm' => meta.mtime_nsec(),
                    b'a' => meta.atime_nsec(),
                    _ => meta.ctime_nsec(),
                }
            };
            #[cfg(windows)]
            let nanos = {
                let time = match kind {
                    b'm' => meta.modified(),
                    b'a' => meta.accessed(),
                    _ => meta.created(),
                };
                time.ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.subsec_nanos())
            };
            -i128::from(seconds) * 1_000_000_000 - i128::from(nanos)
        }
    }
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
    repeated: bool,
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
        let mut path = PathBuf::with_capacity(self.path.as_os_str().len() + name.len() + 1);
        path.push(&self.path);
        path.push(word::native(name)?);
        let mut text = Vec::with_capacity(self.name.len() + name.len() + 1);
        text.extend_from_slice(&self.name);
        let mut child = Self {
            path,
            name: text,
            segment: self.segment,
            ancestors: self.ancestors.clone(),
            resume_descent: self.resume_descent,
            repeated: self.repeated,
            #[cfg(windows)]
            metadata: self.metadata.clone(),
            edited: self.edited,
        };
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
        let inactive = self.inactive_patterns();
        let ksh = self.options.contains_id(opt!("kshglob"));
        if (start.is_none() || crate::pattern::disabled(inactive, '('))
            && !active_magic(&source, ext, ksh, inactive)
        {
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
                if ext {
                    spec.strip_prefix(b"#q").unwrap_or(spec)
                } else {
                    spec
                },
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
            Err(ScanError::Pattern) if !self.options.contains_id(opt!("badpattern")) => {
                out.push(bytes);
                return Ok(());
            }
            Err(ScanError::Pattern) => {
                return Err(Fault::error(format!(
                    "bad pattern: {}",
                    String::from_utf8_lossy(&bytes)
                )));
            }
            Err(ScanError::Other(e)) => return Err(e),
        };
        // Run shell code once per match, even for a single result. Comparisons
        // must neither re-run the command nor change the returned filenames.
        let unsorted = matches!(q.order.first(), Some((SortKey::Unsorted, _)));
        for (key, _) in q.order.iter().take_while(|_| !unsorted) {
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
        let numeric = q
            .numeric
            .unwrap_or_else(|| self.options.contains_id(opt!("numericglobsort")));
        let compare = |a: &[u8], b: &[u8]| {
            if numeric {
                numeric_cmp(a, b, false)
            } else {
                a.cmp(b)
            }
        };
        // Y implies unsorted traversal order unless a sort was requested.
        if (q.limit == 0 || !q.order.is_empty()) && !unsorted {
            // zsh sorts in reverse before prepending the results. Equal
            // keys consequently appear in reverse traversal order.
            if !q.order.is_empty() {
                matches.reverse();
            }
            matches.sort_by(|a, b| {
                let mut index = 0;
                let mut attr = 0;
                for (key, reverse) in &q.order {
                    let order = match key {
                        SortKey::Name => compare(&a.name, &b.name),
                        SortKey::Unsorted => std::cmp::Ordering::Equal,
                        SortKey::Depth => depth_order(&a.name, &b.name),
                        SortKey::Attribute(..) => {
                            let order = a.attributes[attr].cmp(&b.attributes[attr]);
                            attr += 1;
                            order
                        }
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
                if q.order.is_empty() {
                    compare(&a.name, &b.name)
                } else {
                    std::cmp::Ordering::Equal
                }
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
                if unsorted {
                    (matches.len() - end)..(matches.len() - start)
                } else {
                    start..end
                }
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
            ext && !crate::pattern::disabled(self.inactive_patterns(), '~'),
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
                && !crate::pattern::disabled(self.inactive_patterns(), '(')
                && !crate::pattern::disabled(self.inactive_patterns(), '#')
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
                .map_err(|_| ScanError::Pattern)?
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
        let rooted = glob_root(source);
        let prefix = source[..rooted].to_vec();
        let path = self.locate(word::native(&prefix)?);
        let trailing = source.ends_with(b"/");
        let ext_repeat = ext
            && !crate::pattern::disabled(self.inactive_patterns(), '(')
            && !crate::pattern::disabled(self.inactive_patterns(), '#');
        let mut parts = vec![];
        let mut rest = &source[rooted..];
        while !rest.is_empty() {
            while let Some(next) = rest.strip_prefix(b"/") {
                rest = next;
            }
            if rest.is_empty() {
                break;
            }
            if ext_repeat && let Some((part, after)) = parse_repeat_dir(rest) {
                parts.push(part);
                rest = after;
                continue;
            }
            let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
            parts.push(RawPart::Normal(&rest[..end]));
            rest = &rest[end..];
        }
        // A repeated folder brings its own slash, so it can end the pattern.
        let ends_repeating = matches!(parts.last(), Some(RawPart::RepeatDir { .. }));
        let trailing = trailing || ends_repeating;
        let compile_part =
            |part: &[u8], flags: &mut Flags| -> std::result::Result<RepeatMatcher, ScanError> {
                if magic(part, ext) {
                    let pat = compile(part, *flags).map_err(|_| ScanError::Pattern)?;
                    *flags = if !exact_literals {
                        pat.flags
                    } else if let Some(end) = flag_end(part) {
                        Pattern::compile_in(&part[..=end], ext, *flags, Some(self))
                            .map_err(|_| ScanError::Pattern)?
                            .flags
                    } else {
                        *flags
                    };
                    Ok(RepeatMatcher::Wild(pat))
                } else if (flags.scan_literals() || cfg!(windows) && *flags != native_flags)
                    && !matches!(part, b"." | b"..")
                {
                    // Windows path lookup alone cannot enforce explicit exact case.
                    Ok(RepeatMatcher::Wild(
                        Pattern::compile_in(part, ext, *flags, Some(self))
                            .map_err(|_| ScanError::Pattern)?,
                    ))
                } else {
                    Ok(RepeatMatcher::Literal(unquote(part)))
                }
            };
        let mut segments = vec![];
        let stars = !crate::pattern::disabled(self.inactive_patterns(), '*');
        let short = self.options.contains_id(opt!("globstarshort"));
        let count = parts.len();
        for (i, raw) in parts.into_iter().enumerate() {
            match raw {
                RawPart::RepeatDir { pattern, min } => {
                    let matcher = compile_part(pattern, &mut flags)?;
                    segments.push(Segment::RepeatDir { matcher, min });
                }
                RawPart::Normal(mut part) => {
                    if stars && part.starts_with(b"**") {
                        let follow = part.starts_with(b"***");
                        if (i + 1 < count || trailing) && matches!(part, b"**" | b"***") {
                            segments.push(Segment::Recursive(follow));
                            continue;
                        }
                        if short {
                            // Keep the last star as the wildcard in **/*.suffix.
                            segments.push(Segment::Recursive(follow));
                            part = &part[if follow { 2 } else { 1 }..];
                        }
                    }
                    let segment = match compile_part(part, &mut flags)? {
                        RepeatMatcher::Literal(name) => Segment::Literal(name),
                        RepeatMatcher::Wild(pat) => Segment::Wild(pat),
                    };
                    segments.push(segment);
                }
            }
        }
        let except = sections[1..]
            .iter()
            .map(|s| compile(s, flags.exclusion()))
            .collect::<Result<Vec<_>>>()
            .map_err(|_| ScanError::Pattern)?;
        let mut todo = vec![];
        budget.enqueue(
            &mut todo,
            Cursor {
                path,
                name: prefix,
                segment: 0,
                ancestors: vec![],
                resume_descent: false,
                repeated: false,
                #[cfg(windows)]
                metadata: None,
                edited: 0,
            },
            None,
        )?;
        let attributes: Vec<_> = q
            .order
            .iter()
            .filter_map(|(key, _)| match key {
                SortKey::Attribute(kind, follow) => Some((*kind, *follow)),
                _ => None,
            })
            .collect();
        let groups = if q.alternatives.is_empty() {
            std::slice::from_ref(q)
        } else {
            &q.alternatives
        };
        // A directory entry proves that a name matched even if we lack
        // search permission to stat it. Literal components need a lookup.
        let needs_metadata = q.mark_dirs
            || q.mark_types
            || trailing
            || !matches!(segments.last(), Some(Segment::Wild(_)))
            || groups.iter().any(Qualifiers::needs_metadata);
        // On Windows each file has to be opened for its owner and its rights.
        #[cfg(windows)]
        let mut rights = RightsAhead {
            wanted: q.limit == 0
                && groups.iter().any(Qualifiers::needs_access)
                && groups.iter().all(|group| group.tests.is_empty()),
            ..RightsAhead::default()
        };
        let mut matches = vec![];
        let recurses = segments
            .iter()
            .any(|s| matches!(s, Segment::Recursive(_) | Segment::RepeatDir { .. }));
        let mut names = HashSet::new();
        let now = self.wall_secs();
        'scan: while let Some((mut here, resume)) = todo.pop() {
            budget.pending += here.size();
            let Some(segment) = segments.get(here.segment) else {
                if here.name.is_empty() && (!trailing || ends_repeating) {
                    continue;
                }
                #[cfg(windows)]
                let meta = here.metadata.take();
                #[cfg(unix)]
                let meta = None;
                let meta = meta.or_else(|| {
                    if needs_metadata || !attributes.is_empty() {
                        fs::symlink_metadata(&here.path).ok()
                    } else {
                        None
                    }
                });
                if needs_metadata && meta.is_none() {
                    continue;
                }
                let is_dir = trailing && here.path.is_dir();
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
                let target = if meta.as_ref().is_some_and(fs::Metadata::is_symlink)
                    && (q.mark_follow || attributes.iter().any(|(_, follow)| *follow))
                {
                    fs::metadata(&here.path).ok()
                } else {
                    None
                };
                let stat = |follow: bool| {
                    if follow {
                        target.as_ref().or(meta.as_ref())
                    } else {
                        meta.as_ref()
                    }
                };
                if let Some(mark) = stat(q.mark_follow) {
                    if q.mark_types {
                        here.name.push(type_mark(&here.path, mark, self));
                    } else if q.mark_dirs && mark.is_dir() {
                        here.name.push(b'/');
                    }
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
                // Without `**` each entry is met once.
                if recurses {
                    if names.contains(&here.name) {
                        continue;
                    }
                    charge(&mut budget.retained, here.name.len() + size_of::<Vec<u8>>())?;
                    names.insert(here.name.clone());
                }
                let mut access = [None; 2];
                #[cfg(windows)]
                if rights.wanted && meta.as_ref().is_some_and(|meta| !meta.is_symlink()) {
                    access[0] = rights.of(&here.path, || {
                        let ahead = todo.iter().rev().map(|(cursor, _)| cursor);
                        ahead
                            .take_while(|cursor| cursor.segment >= segments.len())
                            .filter(|cursor| {
                                let meta = cursor.metadata.as_ref();
                                meta.is_some_and(|meta| !meta.is_symlink())
                            })
                            .map(|cursor| cursor.path.clone())
                            .collect()
                    });
                }
                for (at, group) in groups.iter().enumerate() {
                    // A comma starts a new part only behind a test, so an
                    // empty part counts at the end alone: there it takes all.
                    let empty = !group.needs_metadata();
                    if empty && at + 1 < groups.len() {
                        continue;
                    }
                    if empty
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
                                name.capacity()
                                    + size_of::<GlobMatch>()
                                    + attributes.len() * size_of::<i128>(),
                            )?;
                            matches.push(GlobMatch {
                                name,
                                attributes: attributes
                                    .iter()
                                    .map(|&(kind, follow)| {
                                        stat(follow).map_or(0, |m| sort_attribute(m, kind))
                                    })
                                    .collect(),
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
                child.repeated = false;
                budget.enqueue(&mut todo, child, None)?;
                continue;
            }
            if let Segment::RepeatDir {
                matcher: RepeatMatcher::Literal(name),
                min,
            } = segment
            {
                let mut deferred = None;
                if (*min == 0 || here.repeated)
                    && resume.is_none()
                    && !std::mem::take(&mut here.resume_descent)
                {
                    let mut next = here.clone();
                    next.segment += 1;
                    next.ancestors.clear();
                    next.repeated = false;
                    if q.limit != 0 {
                        here.resume_descent = true;
                        budget.enqueue(&mut todo, here, None)?;
                        budget.enqueue(&mut todo, next, None)?;
                        continue;
                    }
                    deferred = Some(next);
                }
                let mut child = here.child(name)?;
                // As in zsh a folder given by name may be a link, `.` counts at
                // the start alone, and `..` ends at the root.
                let descend = here.name.is_empty()
                    || match name.as_slice() {
                        b"." => false,
                        b".." => here
                            .path
                            .canonicalize()
                            .ok()
                            .zip(child.path.canonicalize().ok())
                            .is_some_and(|(a, b)| a != b),
                        _ => true,
                    };
                let descend = descend && fs::metadata(&child.path).is_ok_and(|m| m.is_dir());
                if descend {
                    child.repeated = true;
                    budget.enqueue(&mut todo, child, None)?;
                }
                if let Some(next) = deferred {
                    budget.enqueue(&mut todo, next, None)?;
                }
                continue;
            }
            let recursive = matches!(segment, Segment::Recursive(_));
            let repeating = matches!(segment, Segment::Recursive(_) | Segment::RepeatDir { .. });
            let mut deferred = None;
            if repeating && resume.is_none() && !std::mem::take(&mut here.resume_descent) {
                if let Segment::Recursive(true) = segment {
                    let Ok(real) = here.path.canonicalize() else {
                        continue;
                    };
                    if here.ancestors.contains(&real) {
                        continue;
                    }
                    here.ancestors.push(real);
                }
                let can_advance = match segment {
                    Segment::RepeatDir { min, .. } => *min == 0 || here.repeated,
                    _ => true,
                };
                if can_advance {
                    let mut next = here.clone();
                    next.segment += 1;
                    next.ancestors.clear();
                    next.repeated = false;
                    if q.limit != 0 {
                        // Try zero more directories before looking for descendants.
                        // A match here can satisfy Y before scanning for subdirectories.
                        here.resume_descent = true;
                        budget.enqueue(&mut todo, here, None)?;
                        budget.enqueue(&mut todo, next, None)?;
                        continue;
                    }
                    deferred = Some(next);
                }
            }
            let Some(mut entries) = resume.or_else(|| fs::read_dir(&here.path).ok()) else {
                if let Some(next) = deferred {
                    budget.enqueue(&mut todo, next, None)?;
                }
                continue;
            };
            let siblings = todo.len();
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
                    Segment::RepeatDir {
                        matcher: RepeatMatcher::Wild(pat),
                        ..
                    } => {
                        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                            continue;
                        }
                        let Some(cost) =
                            pat.filename_match(name.as_encoded_bytes(), edited, dot)?
                        else {
                            continue;
                        };
                        edited = cost;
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
                if repeating {
                    child.repeated = true;
                } else {
                    child.segment += 1;
                    child.repeated = false;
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
            // The stack pops from the end. Keep directory order for oN,
            // and for qualifiers whose code observes the previous call.
            todo[siblings..].reverse();
            if let Some(next) = deferred {
                budget.enqueue(&mut todo, next, None)?;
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
        // Equal keys retain reverse directory order, as zsh prepends
        // the entries from its reverse sort.
        if pattern == "*" {
            names = fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.reverse();
        }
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
fn glob_age_discards_partial_units_independent_of_sort() {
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
    assert_glob(&mut session, &fds, "*(omonN)", &by_mtime);
    assert_ne!(all.join(" "), by_mtime.join(" "));

    let day0 = [
        "n_1s", "n_3599s", "n_3600s", "n_3601s", "n_59s", "n_60s", "n_61s", "n_86399s", "n_future",
        "n_now", "z_modify",
    ];
    for pattern in ["*(m0N)", "*(m-1N)", "*(md-1N)"] {
        assert_glob(&mut session, &fds, pattern, &day0);
    }
    let hour0 = [
        "n_1s", "n_3599s", "n_59s", "n_60s", "n_61s", "n_future", "n_now",
    ];
    assert_glob(&mut session, &fds, "*(mh-1N)", &hour0);
    assert_glob(
        &mut session,
        &fds,
        "*(mm-1N)",
        &["n_1s", "n_59s", "n_future", "n_now"],
    );
    assert_glob(&mut session, &fds, "*(ms0N)", &["n_now"]);
    assert_glob(&mut session, &fds, "*(ms-1N)", &["n_future", "n_now"]);
    assert_glob(
        &mut session,
        &fds,
        "*(mM-1N)",
        &all.iter()
            .copied()
            .filter(|n| !matches!(*n, "n_2592000s" | "n_2592001s"))
            .collect::<Vec<_>>(),
    );
    let hour = ["n_3600s", "n_3601s", "z_modify"];
    let hour_om = ["n_3600s", "z_modify", "n_3601s"];
    let hour_oldest = ["n_3601s", "n_3600s", "z_modify"];
    let hour_rev_name = ["z_modify", "n_3601s", "n_3600s"];
    assert_glob(&mut session, &fds, "*(mh1N)", &hour);
    assert_glob(&mut session, &fds, "*(mh1omonN)", &hour_om);
    assert_glob(&mut session, &fds, "*(omonmh1N)", &hour_om);
    assert_glob(&mut session, &fds, "*(mh1OmonN)", &hour_oldest);
    assert_glob(&mut session, &fds, "*(mh1OnN)", &hour_rev_name);
    assert_glob(&mut session, &fds, "*(mh1.N)", &hour);
    assert_glob(&mut session, &fds, "*(-mh1N)", &hour);
    let plain = glob_names(&mut session, &fds, "*(mh1N)");
    let timed = glob_names(&mut session, &fds, "*(mh1omonN)");
    let reversed = glob_names(&mut session, &fds, "*(mh1OnN)");
    assert_ne!(plain, timed);
    assert_ne!(plain, reversed);
    assert_ne!(timed, reversed);
    assert!(same_members(&plain, &timed));
    assert!(same_members(&plain, &reversed));
    // 3599 seconds is still zero hours. 3600 and 3601 both count as one.
    assert_glob(&mut session, &fds, "*(mh2N)", &[]);
    assert_glob(
        &mut session,
        &fds,
        "*(mh-2N)",
        &[
            "n_1s", "n_3599s", "n_3600s", "n_3601s", "n_59s", "n_60s", "n_61s", "n_future",
            "n_now", "z_modify",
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
            "n_604799s",
            "n_604800s",
            "n_604801s",
            "n_86399s",
            "n_86400s",
            "n_86401s",
            "z_access",
        ],
    );
    assert_glob(
        &mut session,
        &fds,
        "*(ah1N)",
        &["n_3600s", "n_3601s", "z_access"],
    );
    assert_glob(
        &mut session,
        &fds,
        "*(ah1,mh1N)",
        &["n_3600s", "n_3601s", "z_access", "z_modify"],
    );
    assert_glob(&mut session, &fds, "*(ah1mh1N)", &["n_3600s", "n_3601s"]);
    let day = ["n_86400s", "n_86401s", "z_access"];
    let day_two = ["n_2d", "n_2d1s"];
    let older_than_two = [
        "n_2591999s",
        "n_2592000s",
        "n_2592001s",
        "n_604799s",
        "n_604800s",
        "n_604801s",
    ];
    let older_than_day = [
        "n_2591999s",
        "n_2592000s",
        "n_2592001s",
        "n_2d",
        "n_2d1s",
        "n_604799s",
        "n_604800s",
        "n_604801s",
    ];
    for pattern in ["*(m1N)", "*(md1N)"] {
        assert_glob(&mut session, &fds, pattern, &day);
    }
    for pattern in ["*(m2N)", "*(md2N)"] {
        assert_glob(&mut session, &fds, pattern, &day_two);
    }
    for pattern in ["*(m+1N)", "*(md+1N)"] {
        assert_glob(&mut session, &fds, pattern, &older_than_day);
    }
    assert_glob(&mut session, &fds, "*(md+2N)", &older_than_two);
    assert_glob(&mut session, &fds, "*(m1m2N)", &[]);
    assert_glob(
        &mut session,
        &fds,
        "*(m1,m2N)",
        &["n_2d", "n_2d1s", "n_86400s", "n_86401s", "z_access"],
    );
    assert_eq!(glob_names(&mut session, &fds, "*(m+0N)").len(), 11);
    assert_eq!(glob_names(&mut session, &fds, "*(ms+0N)").len(), 20);
    assert_glob(&mut session, &fds, "*(mm1N)", &["n_60s", "n_61s"]);
    assert_glob(&mut session, &fds, "*(mm2N)", &[]);
    assert_glob(&mut session, &fds, "*(ms1N)", &["n_1s"]);
    for pattern in ["*(ms3600N)", "*(mh1ms3600N)"] {
        assert_glob(&mut session, &fds, pattern, &["n_3600s", "z_modify"]);
    }
    assert_glob(&mut session, &fds, "*(mh1ms1N)", &[]);
    assert_glob(
        &mut session,
        &fds,
        "*(mh-1,ms3601N)",
        &[
            "n_1s", "n_3599s", "n_3601s", "n_59s", "n_60s", "n_61s", "n_future", "n_now",
        ],
    );
    for pattern in ["*(mw2N)", "*(mM2N)", "*(mM+1N)", "*(aM2N)"] {
        assert_glob(&mut session, &fds, pattern, &[]);
    }
    assert_glob(&mut session, &fds, "*(mw1N)", &["n_604800s", "n_604801s"]);
    assert_glob(&mut session, &fds, "*(mw1omN)", &["n_604800s", "n_604801s"]);
    assert_glob(&mut session, &fds, "*(mM1N)", &["n_2592000s", "n_2592001s"]);
    let negated: Vec<_> = all
        .iter()
        .copied()
        .filter(|name| !hour.contains(name))
        .collect();
    assert_glob(&mut session, &fds, "*(^mh1N)", &negated);

    session.shell.options.insert_id(opt!("extendedglob"));
    assert_glob(&mut session, &fds, "*(#qm+1N)", &older_than_day);
    assert_glob(&mut session, &fds, "*(#qmh-1N)", &hour0);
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
    assert_glob(&mut session, &fds, "*(mh1N)", &["edge", "over"]);
    assert_glob(&mut session, &fds, "*(mh2N)", &[]);
    assert_glob(&mut session, &fds, "*(mh-1N)", &["sec", "under", "zero"]);
    assert_glob(&mut session, &fds, "*(mh+1N)", &[]);
    assert_glob(&mut session, &fds, "*(ms1N)", &["sec"]);
    assert_glob(&mut session, &fds, "*(ms0N)", &["zero"]);
    assert_glob(&mut session, &fds, "*(ms-1N)", &["zero"]);

    let (mut later, fds) = aged_shell(root, NOW + 1);
    // Only the file one second short of the hour crosses the boundary.
    assert_glob(&mut later, &fds, "*(mh1N)", &["edge", "over", "under"]);
    assert_glob(&mut later, &fds, "*(mh2N)", &[]);
    assert_glob(&mut later, &fds, "*(mh-1N)", &["sec", "zero"]);
    assert_glob(&mut later, &fds, "*(ms1N)", &["zero"]);
    assert_glob(&mut later, &fds, "*(ms2N)", &["sec"]);
}

#[test]
fn glob_age_rejects_a_partial_qualifier_and_keeps_other_letters() {
    const NOW: i64 = 1_800_000_000;
    let dir = tempfile::tempdir().unwrap();
    let (mut session, fds) = aged_shell(dir.path(), NOW);
    for pattern in [
        "*(m)", "*(a)", "*(c)", "*(d)", "*(m+)", "*(mh)", "*(mh-)", "*(mh+)", "*(md)", "*(mm)",
        "*(aM)", "*(c+)",
    ] {
        let mut group = Group::default();
        let mut out = vec![];
        let raw = pattern.as_bytes().to_vec();
        let message = session
            .shell
            .generate(raw.clone(), raw, &mut group, &mut out, &fds)
            .expect_err(pattern)
            .message;
        assert!(message.contains("number expected"), "{pattern}: {message}");
        assert!(out.is_empty());
    }
    for pattern in ["*(q)", "*(h)"] {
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
    assert!(message.contains("number expected"), "{message}");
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
        (1, "*(ch1N)", false),
        (1, "*(c-1N)", true),
        (1, "*(c1N)", false),
        (59, "*(cm1N)", false),
        (60, "*(cm1N)", true),
        (61, "*(cm1N)", true),
        (61, "*(cm2N)", false),
        (3_599, "*(ch1N)", false),
        (3_599, "*(ch2N)", false),
        (3_600, "*(ch1N)", true),
        (3_600, "*(ch2N)", false),
        (3_601, "*(ch1N)", true),
        (3_601, "*(ch2N)", false),
        (3_601, "*(ch+1N)", false),
        (3_601, "*(ch-2N)", true),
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
        (86_401, "*(cd2N)", false),
        (86_401, "*(cd+1N)", false),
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

#[test]
fn owner_and_mode_are_right_for_each_of_many_files() {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["a", "b"] {
        fs::create_dir(dir.path().join(folder)).unwrap();
        for i in 100..200 {
            fs::write(dir.path().join(format!("{folder}/{i}")), []).unwrap();
        }
    }
    let code = "zmodload zsh/files; chmod 644 */*; chmod 666 a/103 a/199 b/140";
    let (status, _, stderr) = crate::tests::eval_at(code, dir.path());
    assert_eq!((status.last, stderr.as_str()), (0, ""));
    let (mut shell, fds) = aged_shell(dir.path(), 0);
    assert_glob(
        &mut shell,
        &fds,
        "*/*(Nf:o+w:)",
        &["a/103", "a/199", "b/140"],
    );
    assert_glob(&mut shell, &fds, "*/*(N^U)", &[]);
    assert_eq!(glob_names(&mut shell, &fds, "*/*(NUf:o-w:)").len(), 197);
}

#[cfg(windows)]
#[test]
fn the_rights_of_the_next_files_are_read_ahead() {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..40).map(|i| dir.path().join(i.to_string())).collect();
    for path in &paths[..39] {
        fs::write(path, []).unwrap();
    }
    let mut ahead = RightsAhead::default();
    assert_eq!(ahead.of(&paths[0], || paths[1..].to_vec()), None);
    for path in &paths[1..39] {
        let rights = super::platform::file_rights(path).ok();
        assert_eq!(ahead.of(path, || unreachable!()), rights);
    }
    // The one that is not there is left to the one who asks.
    assert_eq!(ahead.of(&paths[39], || unreachable!()), None);
    // Few files are not worth it.
    assert_eq!(ahead.of(&paths[0], || paths[1..5].to_vec()), None);
    assert!(ahead.known.is_empty());
}

#[cfg(test)]
#[path = "tests/d02_unreadable.rs"]
mod d02_unreadable;

#[cfg(test)]
#[path = "tests/glob_differential.rs"]
mod glob_differential;

#[cfg(test)]
#[path = "tests/glob_qualifier_cases.rs"]
mod glob_qualifier_cases;
