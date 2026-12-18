// Prompt escapes and virtual/physical lines follow Src/prompt.c and Src/Zle/zle_refresh.c.
// Paul Falstad's zsh notice applies (LICENSE.md).
use super::terminal::Terminal;
use std::io;
use std::{fmt::Write, iter::Peekable, str::Chars};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NearColor {
    Colors256,
    Colors88,
}

impl NearColor {
    pub(crate) fn nearest(self, r: u8, g: u8, b: u8) -> u8 {
        match self {
            Self::Colors256 => nearest_256(r, g, b),
            Self::Colors88 => nearest_88(r, g, b),
        }
    }
}

fn srgb_to_lab(r: u8, g: u8, b: u8) -> [f64; 3] {
    fn linear(c: u8) -> f64 {
        let v = f64::from(c) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    fn f(t: f64) -> f64 {
        const EPSILON: f64 = 216.0 / 24389.0;
        const KAPPA: f64 = 24389.0 / 27.0;
        if t > EPSILON {
            t.cbrt()
        } else {
            (KAPPA * t + 16.0) / 116.0
        }
    }
    let rl = linear(r);
    let gl = linear(g);
    let bl = linear(b);
    let fx = f((0.4124564 * rl + 0.3575761 * gl + 0.1804375 * bl) / 0.95047);
    let fy = f(0.2126729 * rl + 0.7151522 * gl + 0.0721750 * bl);
    let fz = f((0.0193339 * rl + 0.1191920 * gl + 0.9503041 * bl) / 1.08883);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn nearest_in_table(table: &[(u8, [f64; 3])], r: u8, g: u8, b: u8) -> u8 {
    let target = srgb_to_lab(r, g, b);
    let mut best_idx = table[0].0;
    let mut best_dist = f64::INFINITY;
    for &(idx, lab) in table {
        let dl = target[0] - lab[0];
        let da = target[1] - lab[1];
        let db = target[2] - lab[2];
        let dist = dl * dl + da * da + db * db;
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    best_idx
}

fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    static TABLE: std::sync::LazyLock<Vec<(u8, [f64; 3])>> = std::sync::LazyLock::new(|| {
        const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let mut entries = Vec::with_capacity(240);
        for (ri, &rv) in CUBE.iter().enumerate() {
            for (gi, &gv) in CUBE.iter().enumerate() {
                for (bi, &bv) in CUBE.iter().enumerate() {
                    let idx = (16 + 36 * ri + 6 * gi + bi) as u8;
                    entries.push((idx, srgb_to_lab(rv, gv, bv)));
                }
            }
        }
        for i in 0..24u8 {
            let v = 8 + 10 * i;
            entries.push((232 + i, srgb_to_lab(v, v, v)));
        }
        entries
    });
    nearest_in_table(&TABLE, r, g, b)
}

fn nearest_88(r: u8, g: u8, b: u8) -> u8 {
    static TABLE: std::sync::LazyLock<Vec<(u8, [f64; 3])>> = std::sync::LazyLock::new(|| {
        const CUBE: [u8; 4] = [0, 139, 205, 255];
        const GRAYS: [u8; 8] = [46, 92, 115, 139, 162, 185, 208, 231];
        let mut entries = Vec::with_capacity(72);
        for (ri, &rv) in CUBE.iter().enumerate() {
            for (gi, &gv) in CUBE.iter().enumerate() {
                for (bi, &bv) in CUBE.iter().enumerate() {
                    let idx = (16 + 16 * ri + 4 * gi + bi) as u8;
                    entries.push((idx, srgb_to_lab(rv, gv, bv)));
                }
            }
        }
        for (i, &v) in GRAYS.iter().enumerate() {
            entries.push(((80 + i) as u8, srgb_to_lab(v, v, v)));
        }
        entries
    });
    nearest_in_table(&TABLE, r, g, b)
}

// Only interpolate printable text into trusted prompt and listing styles.
pub(super) fn visible(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(char::is_control) {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out.into()
}

#[test]
fn path_controls_are_printable_inside_styled_prompts() {
    let p = Prompt {
        cwd: "/work/\x1b[2J\n",
        named: Some((b"test", "/work".len())),
        ..Default::default()
    };
    assert_eq!(
        p.expand("%B%~%b %C"),
        "\x1b[1m~test/\\u{1b}[2J\\n\x1b[22m \\u{1b}[2J\\n"
    );
}

#[derive(Default)]
pub(super) struct Prompt<'a> {
    pub cwd: &'a str,
    pub dynamic: Option<&'a dyn Fn() -> Option<String>>,
    pub named: Option<(&'a [u8], usize)>,
    pub script: &'a str,
    pub source: &'a str,
    pub context: &'a [&'static str],
    pub line: usize,
    pub event: usize,
    pub home: &'a str,
    pub user: &'a str,
    pub host: &'a str,
    pub status: i32,
    pub jobs: usize,
    pub stack_depth: usize,
    pub source_line: usize,
    pub tty: &'a str,
    pub zone: Option<(i64, String)>,
    pub highlights: Option<&'a std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
    pub nearcolor: Option<NearColor>,
    pub ids: Option<(u32, u32)>,
    pub level: usize,
    pub elapsed: i64,
    pub psvar: Vec<Vec<u8>>,
    pub continuation: bool,
    pub columns: usize,
}
impl Prompt<'_> {
    fn directory(&self, active: bool) -> String {
        if active && let Some(path) = self.dynamic.and_then(|lookup| lookup()) {
            return path;
        }
        if let Some((name, len)) = self.named
            && (len >= self.home.len() || !std::path::Path::new(self.cwd).starts_with(self.home))
        {
            return format!("~{}{}", String::from_utf8_lossy(name), &self.cwd[len..]);
        }
        let cwd = std::path::Path::new(self.cwd);
        if !self.home.is_empty()
            && let Ok(tail) = cwd.strip_prefix(self.home)
        {
            if tail.as_os_str().is_empty() {
                return "~".into();
            }
            return format!("~/{}", tail.to_string_lossy().replace('\\', "/"));
        }
        self.cwd.into()
    }
    pub fn expand(&self, fmt: &str) -> String {
        self.part(&mut fmt.chars().peekable(), None, 0, true)
    }
    fn part(
        &self,
        it: &mut Peekable<Chars<'_>>,
        stop: Option<char>,
        depth: usize,
        active: bool,
    ) -> String {
        let mut s = String::new();
        // Start unknown so even an initial disable reaches the terminal.
        let mut attributes = [None; 3];
        let mut truncation: Option<Truncation> = None;
        while let Some(c) = it.next() {
            if Some(c) == stop {
                break;
            }
            if c == '\x1b' {
                attributes.fill(None);
            }
            if c != '%' {
                s.push(c);
                continue;
            }
            let minus = it.next_if_eq(&'-').is_some();
            let mut num = None::<usize>;
            while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                it.next();
                num = Some(
                    num.unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(d as usize),
                );
            }
            match it.next() {
                Some(c @ ('%' | ')')) => s.push(c),
                Some('h' | '!') => {
                    let _ = write!(s, "{}", self.event);
                }
                Some('j') => {
                    let _ = write!(s, "{}", self.jobs);
                }
                Some('L') => {
                    let _ = write!(s, "{}", self.level);
                }
                Some('_') => s.push_str(
                    &self.context[self.context.len().saturating_sub(num.unwrap_or(usize::MAX))..]
                        .join(" "),
                ),
                Some('e') => {
                    let _ = write!(s, "{}", self.stack_depth);
                }
                Some('I') => {
                    let _ = write!(s, "{}", self.source_line);
                }
                Some('^') => {
                    let count = num
                        .filter(|n| *n > 0 && !minus)
                        .unwrap_or(self.context.len());
                    s.push_str(
                        &self
                            .context
                            .iter()
                            .rev()
                            .take(count)
                            .copied()
                            .collect::<Vec<_>>()
                            .join(" "),
                    );
                }
                Some('i') => {
                    let _ = write!(s, "{}", self.line);
                }
                Some('v') => {
                    let n = num.unwrap_or(1).max(1);
                    let index = if minus {
                        self.psvar.len().checked_sub(n)
                    } else {
                        Some(n - 1)
                    };
                    if let Some(value) = index.and_then(|i| self.psvar.get(i)) {
                        s.push_str(&String::from_utf8_lossy(value));
                    }
                }
                Some(kind @ ('~' | '/' | 'd' | 'c' | '.' | 'C' | 'N' | 'x')) => {
                    let num = num.or(matches!(kind, 'c' | '.' | 'C').then_some(1));
                    let path = if kind == 'N' {
                        self.script.into()
                    } else if kind == 'x' {
                        self.source.into()
                    } else if matches!(kind, '~' | '.' | 'c') {
                        self.directory(active)
                    } else {
                        self.cwd.into()
                    };
                    let path = visible(&path);
                    let components: Vec<_> = path.split('/').filter(|s| !s.is_empty()).collect();
                    match num {
                        Some(n) if n > 0 && n < components.len() => {
                            if minus {
                                s.push_str(&components[..n].join("/"));
                            } else {
                                s.push_str(&components[components.len() - n..].join("/"));
                            }
                        }
                        Some(1) if components.len() == 1 && !minus => s.push_str(components[0]),
                        _ => s.push_str(&path),
                    }
                }
                Some('n') => s.push_str(self.user),
                Some('m') => {
                    let parts: Vec<_> = self.host.split('.').collect();
                    let count = num.unwrap_or(1).max(1).min(parts.len());
                    s.push_str(
                        &if minus {
                            &parts[parts.len() - count..]
                        } else {
                            &parts[..count]
                        }
                        .join("."),
                    );
                }
                Some(kind @ ('l' | 'y')) => {
                    let tty = self.tty.strip_prefix("/dev/").unwrap_or(self.tty);
                    s.push_str(if tty.is_empty() {
                        "()"
                    } else if kind == 'l' {
                        tty.strip_prefix("tty").unwrap_or(tty)
                    } else {
                        tty
                    });
                }
                Some(kind @ ('t' | '@' | 'T' | '*' | 'w' | 'W' | 'D')) => {
                    let format = match kind {
                        't' | '@' => "%l:%M%p".into(),
                        'T' => "%K:%M".into(),
                        '*' => "%K:%M:%S".into(),
                        'w' => "%a %f".into(),
                        'W' => "%m/%d/%y".into(),
                        _ if it.next_if_eq(&'{').is_some() => prompt_delimiter(it, '}'),
                        _ => "%y-%m-%d".into(),
                    };
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default();
                    if let Ok(value) = crate::modules::format_time(
                        format.as_bytes(),
                        now.as_secs(),
                        now.subsec_nanos().into(),
                        self.zone.as_ref(),
                    ) {
                        s.push_str(&value);
                    }
                }
                Some('M') => s.push_str(self.host),
                Some('#') => s.push(if self.ids.is_some_and(|(uid, _)| uid == 0) {
                    '#'
                } else {
                    '%'
                }),
                Some('?') => {
                    let _ = write!(s, "{}", self.status);
                }
                Some(kind @ ('B' | 'b' | 'S' | 's' | 'U' | 'u')) => {
                    let (index, on, off) = match kind {
                        'B' | 'b' => (0, 1, 22),
                        'S' | 's' => (1, 7, 27),
                        _ => (2, 4, 24),
                    };
                    let enabled = kind.is_ascii_uppercase();
                    if attributes[index].replace(enabled) != Some(enabled) {
                        let _ = write!(s, "\x1b[{}m", if enabled { on } else { off });
                    }
                }
                Some('f') => s.push_str("\x1b[39m"),
                Some('E') => s.push_str("\x1b[K"),
                Some('k') => s.push_str("\x1b[49m"),
                Some('H') => {
                    if it.next_if_eq(&'{').is_some() {
                        let group = prompt_delimiter(it, '}');
                        if let Some(style) = self
                            .highlights
                            .and_then(|map| map.get(group.as_bytes()))
                            .and_then(|bytes| std::str::from_utf8(bytes).ok())
                            && let Some(sgr) =
                                parse_highlight_sgr(style, self.highlights, self.nearcolor)
                        {
                            attributes.fill(None);
                            let _ = write!(s, "\x1b[{sgr}m");
                        }
                    } else {
                        attributes.fill(None);
                        s.push_str("\x1b[0m");
                    }
                }
                Some(kind @ ('K' | 'F')) => {
                    let palette = if kind == 'F' { 30 } else { 40 };
                    let color = if it.next_if_eq(&'{').is_some() {
                        it.by_ref().take_while(|c| *c != '}').collect::<String>()
                    } else {
                        num.unwrap_or(0).to_string()
                    };
                    if let Some(n) = [
                        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
                    ]
                    .iter()
                    .position(|n| *n == color)
                    {
                        let _ = write!(s, "\x1b[{}m", palette + n);
                    } else if let Ok(n) = color.parse::<u8>() {
                        if n < 8 {
                            let _ = write!(s, "\x1b[{}m", palette + usize::from(n));
                        } else {
                            let _ = write!(s, "\x1b[{};5;{n}m", palette + 8);
                        }
                    } else if let Some(hex) = color.strip_prefix('#')
                        && hex.len() == 6
                        && let Ok(rgb) = u32::from_str_radix(hex, 16)
                    {
                        let (r, g, b) = (
                            (rgb >> 16) as u8,
                            ((rgb >> 8) & 255) as u8,
                            (rgb & 255) as u8,
                        );
                        if let Some(near) = self.nearcolor {
                            let _ = write!(s, "\x1b[{};5;{}m", palette + 8, near.nearest(r, g, b));
                        } else {
                            let _ = write!(s, "\x1b[{};2;{r};{g};{b}m", palette + 8);
                        }
                    } else {
                        let _ = write!(s, "\x1b[{}m", palette + 9);
                    }
                }
                Some(delimiter @ ('<' | '>' | '[')) => {
                    if let Some(previous) = truncation.take() {
                        previous.apply(&mut s);
                    }
                    let mut width = num.unwrap_or(0);
                    let (left, marker) = if delimiter == '[' {
                        while let Some(digit) = it.peek().and_then(|c| c.to_digit(10)) {
                            it.next();
                            width = width.saturating_mul(10).saturating_add(digit as usize);
                        }
                        let left = it.next_if_eq(&'<').is_some();
                        if !left {
                            it.next_if_eq(&'>');
                        }
                        let marker = prompt_delimiter(it, ']');
                        (
                            left,
                            if marker.is_empty() {
                                "<".into()
                            } else {
                                marker
                            },
                        )
                    } else {
                        if minus {
                            let mut layout = Layout::new(self.columns.max(1));
                            layout.prompt(&s);
                            width = self
                                .columns
                                .saturating_sub(layout.col)
                                .saturating_sub(width)
                                .max(1);
                        }
                        (delimiter == '<', prompt_delimiter(it, delimiter))
                    };
                    if width > 0 {
                        truncation = Some(Truncation {
                            start: s.len(),
                            width,
                            left,
                            marker,
                        });
                    }
                }
                Some('(') if depth < 32 => {
                    let mut n = if it.peek().is_some_and(char::is_ascii_digit) {
                        0
                    } else {
                        num.unwrap_or(usize::from(minus))
                    };
                    while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                        it.next();
                        n = n.saturating_mul(10).saturating_add(d as usize);
                    }
                    let condition = it.next();
                    let delim = it.next();
                    let pass = match condition {
                        Some('?') => usize::try_from(self.status) == Ok(n),
                        Some('#') => self.ids.is_some_and(|(uid, _)| uid as usize == n),
                        Some('g') => self.ids.is_some_and(|(_, gid)| gid as usize == n),
                        Some('!') => self.ids.is_some_and(|(uid, _)| uid == 0),
                        Some('L') => self.level >= n,
                        Some('S') => {
                            u64::try_from(self.elapsed).is_ok_and(|seconds| seconds >= n as u64)
                        }
                        Some('v') => self.psvar.len() >= n,
                        Some('V') => self
                            .psvar
                            .get(n.saturating_sub(1))
                            .is_some_and(|s| !s.is_empty()),
                        Some('e') => self.stack_depth >= n,
                        Some('j') => self.jobs >= n,
                        Some('_') => usize::from(self.continuation) >= n,
                        Some('l') => {
                            let mut layout = Layout::new(usize::MAX);
                            layout.prompt(&s);
                            (if minus {
                                self.columns.saturating_sub(layout.col)
                            } else {
                                layout.col
                            }) >= n
                        }
                        Some(test @ ('t' | 'T' | 'd' | 'D' | 'w')) => {
                            local_calendar(test, self.zone.as_ref()) == Some(n)
                        }
                        Some(test @ ('/' | 'C' | 'c' | '.' | '~')) => {
                            let path = if matches!(test, '/' | 'C') {
                                self.cwd.into()
                            } else {
                                self.directory(active)
                            };
                            path.split(['/', '\\']).filter(|s| !s.is_empty()).count() >= n
                        }
                        _ => false,
                    };
                    let yes = self.part(it, delim, depth + 1, active && pass);
                    let no = self.part(it, Some(')'), depth + 1, active && !pass);
                    attributes.fill(None);
                    s.push_str(if pass { &yes } else { &no });
                }
                Some('{' | '}' | 'G' | 'r' | 'R') => {}
                Some(c) => {
                    s.push('%');
                    s.push(c);
                }
                None => s.push('%'),
            }
        }
        if let Some(t) = truncation {
            t.apply(&mut s);
        }
        s
    }
}

struct Truncation {
    start: usize,
    width: usize,
    left: bool,
    marker: String,
}

impl Truncation {
    fn apply(self, prompt: &mut String) {
        let text = &prompt[self.start..];
        let mut cells = vec![];
        let mut columns = 0;
        let mut chars = text.char_indices().peekable();
        while let Some((start, c)) = chars.next() {
            let escape = c == '\x1b' && chars.next_if(|(_, c)| *c == '[').is_some();
            if escape {
                for (_, c) in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            let end = chars.peek().map_or(text.len(), |(i, _)| *i);
            let width = if escape { 0 } else { c.width().unwrap_or(0) };
            cells.push((start..end, columns, width, escape));
            columns += width;
        }
        if columns <= self.width {
            return;
        }
        let keep = self
            .width
            .saturating_sub(unicode_width::UnicodeWidthStr::width(self.marker.as_str()));
        let mut result = String::new();
        if self.left {
            result.push_str(&self.marker);
        }
        for (range, col, width, escape) in cells {
            if escape
                || if self.left {
                    col >= columns - keep
                } else {
                    col + width <= keep
                }
            {
                result.push_str(&text[range]);
            }
        }
        if !self.left {
            result.push_str(&self.marker);
        }
        prompt.truncate(self.start);
        prompt.push_str(&result);
    }
}

fn prompt_delimiter(it: &mut Peekable<Chars<'_>>, end: char) -> String {
    let mut text = String::new();
    while let Some(c) = it.next() {
        if c == end {
            break;
        }
        text.push(if c == '\\' { it.next().unwrap_or(c) } else { c });
    }
    text
}

fn local_calendar(field: char, zone: Option<&(i64, String)>) -> Option<usize> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let now = match zone {
        Some((offset, _)) => now.checked_add_signed(*offset)?,
        None => now,
    };
    let tm = crate::platform::calendar_time(now, zone.is_some())?;
    usize::try_from(match field {
        't' => tm.tm_min,
        'T' => tm.tm_hour,
        'd' => tm.tm_mday,
        'D' => tm.tm_mon,
        _ => tm.tm_wday,
    })
    .ok()
}
#[derive(Default)]
struct Frame {
    // Byte offsets before the padding and the visible right prompt.
    right: Option<(usize, usize)>,
    rows: Vec<String>,
    cursor: (usize, usize),
    width: usize,
}
// Split a rendered row at glyph and complete SGR boundaries. A row with
// cursor-moving control sequences needs a full repaint after the edit.
fn styled_spans(mut row: &str) -> Option<Vec<(&str, usize)>> {
    let mut spans = Vec::new();
    while !row.is_empty() {
        let (length, width) = if let Some(csi) = row.strip_prefix("\x1b[") {
            let n = csi.find(|c: char| ('@'..='~').contains(&c))? + 3;
            if !row[..n].ends_with('m') {
                return None;
            }
            (n, 0)
        } else {
            let ch = row.chars().next()?;
            let width = ch.width()?;
            if width == 0 {
                return None;
            }
            (ch.len_utf8(), width)
        };
        spans.push((&row[..length], width));
        row = &row[length..];
    }
    Some(spans)
}

// A stationary suffix keeps its old cells if the changed spans leave the
// same attributes in force. Replay just its final styling for the next row.
fn styled_suffix(prefix: &str, old: &str, new: &str) -> Option<(usize, usize, String)> {
    fn apply(state: &mut String, spans: &[(&str, usize)]) {
        for &(s, width) in spans {
            if matches!(s, "\x1b[m" | "\x1b[0m") {
                state.clear();
            } else if width == 0 {
                state.push_str(s);
            }
        }
    }

    let old = styled_spans(old)?;
    let new = styled_spans(new)?;
    let count = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    if count == 0 {
        return None;
    }
    let (before, mut suffix) = new.split_at(new.len() - count);
    // Keep inherited terminal attributes distinct from an explicit reset.
    let mut prior = String::from("inherited");
    apply(&mut prior, &styled_spans(prefix)?);
    let mut next = prior.clone();
    apply(&mut prior, &old[..old.len() - count]);
    apply(&mut next, before);
    if prior != next {
        let reset = suffix
            .iter()
            .position(|(s, _)| matches!(*s, "\x1b[m" | "\x1b[0m"))?;
        apply(&mut next, &suffix[..reset]);
        suffix = &suffix[reset..];
    }
    let mut final_state = next.clone();
    apply(&mut final_state, suffix);
    let mut trailing = String::new();
    if final_state != next {
        for &(s, width) in suffix {
            if matches!(s, "\x1b[m" | "\x1b[0m") {
                trailing.clear();
            }
            if width == 0 {
                trailing.push_str(s);
            }
        }
    }
    Some((
        suffix.iter().map(|(s, _)| s.len()).sum(),
        suffix.iter().map(|(_, w)| w).sum(),
        trailing,
    ))
}

struct Layout {
    rows: Vec<String>,
    col: usize,
    width: usize,
}
impl Layout {
    fn new(width: usize) -> Self {
        Self {
            rows: vec![String::new()],
            col: 0,
            width,
        }
    }
    fn newline(&mut self) {
        self.rows.push(String::new());
        self.col = 0;
    }
    fn glyph(&mut self, c: char) {
        if c == '\n' {
            // A line that already filled the screen has wrapped. The newline
            // is still another row, otherwise the break disappears.
            if self.col >= self.width {
                self.newline();
            }
            self.newline();
            return;
        }
        if c == '\t' {
            for _ in 0..(8 - self.col % 8) {
                self.glyph(' ');
            }
            return;
        }
        if c.is_control() {
            self.glyph('^');
            self.glyph(if c == '\x7f' {
                '?'
            } else {
                ((c as u32 & 31) as u8 + 64) as char
            });
            return;
        }
        let width = c.width().unwrap_or(0);
        if width > 0 && self.col > 0 && self.col + width > self.width {
            // Pad to the margin so the following row is a soft wrap. The
            // highlight pass styles these cells with the glyph's region.
            while self.col < self.width {
                self.rows.last_mut().unwrap().push(' ');
                self.col += 1;
            }
            self.newline();
        }
        self.rows.last_mut().unwrap().push(c);
        self.col += width;
    }
    fn prompt(&mut self, s: &str) {
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\x1b' && it.next_if_eq(&'[').is_some() {
                let row = self.rows.last_mut().unwrap();
                row.push_str("\x1b[");
                for k in it.by_ref() {
                    row.push(k);
                    if ('@'..='~').contains(&k) {
                        break;
                    }
                }
            } else {
                self.glyph(c);
            }
        }
    }
    fn pos(&self) -> (usize, usize) {
        if self.col >= self.width {
            (self.rows.len(), 0)
        } else {
            (self.rows.len() - 1, self.col)
        }
    }
}
fn append_highlight_codes(
    spec: &str,
    hlgroups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
    nearcolor: Option<NearColor>,
    depth: usize,
    codes: &mut Vec<String>,
) -> bool {
    if depth >= 16 {
        return false;
    }
    for attr in spec.split(',').filter(|a| !a.is_empty()) {
        let code = match attr {
            "none" => "0".into(),
            "bold" => "1".into(),
            "faint" => "2".into(),
            "italic" => "3".into(),
            "underline" => "4".into(),
            "blink" => "5".into(),
            "standout" | "reverse" => "7".into(),
            _ => {
                if let Some((kind, color)) = attr.split_once('=') {
                    let (base, ext) = match kind {
                        "fg" => (30, 38),
                        "bg" => (40, 48),
                        "memo" => continue,
                        _ => return false,
                    };
                    if matches!(color, "default" | "none") {
                        (base + 9).to_string()
                    } else if let Some(idx) = [
                        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
                    ]
                    .iter()
                    .position(|n| *n == color)
                    {
                        (idx + base).to_string()
                    } else if let Some(hex) = color.strip_prefix('#') {
                        if hex.len() != 6 {
                            return false;
                        }
                        let Ok(rgb) = u32::from_str_radix(hex, 16) else {
                            return false;
                        };
                        let (r, g, b) = (
                            (rgb >> 16) as u8,
                            ((rgb >> 8) & 255) as u8,
                            (rgb & 255) as u8,
                        );
                        if let Some(near) = nearcolor {
                            format!("{ext};5;{}", near.nearest(r, g, b))
                        } else {
                            format!("{ext};2;{r};{g};{b}")
                        }
                    } else if let Ok(n) = color.parse::<u8>() {
                        format!("{ext};5;{n}")
                    } else {
                        return false;
                    }
                } else {
                    // An absent group contributes no attributes to the enclosing spec.
                    let Some(group) = hlgroups.and_then(|map| map.get(attr.as_bytes())) else {
                        continue;
                    };
                    let Ok(group_spec) = std::str::from_utf8(group) else {
                        return false;
                    };
                    if !append_highlight_codes(group_spec, hlgroups, nearcolor, depth + 1, codes) {
                        return false;
                    }
                    continue;
                }
            }
        };
        codes.push(code);
    }
    true
}

pub(crate) fn parse_highlight_sgr(
    spec: &str,
    hlgroups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
    nearcolor: Option<NearColor>,
) -> Option<String> {
    let mut codes = Vec::new();
    (append_highlight_codes(spec, hlgroups, nearcolor, 0, &mut codes) && !codes.is_empty())
        .then(|| codes.join(";"))
}

struct Region {
    range: std::ops::Range<usize>,
    sgr: String,
}
impl Region {
    fn parse(
        raw: &[u8],
        hlgroups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
        nearcolor: Option<NearColor>,
    ) -> Option<Self> {
        let mut words = std::str::from_utf8(raw).ok()?.split_ascii_whitespace();
        let start = words.next()?.parse().ok()?;
        let end = words.next()?.parse().ok()?;
        let sgr = parse_highlight_sgr(words.next()?, hlgroups, nearcolor)?;
        Some(Self {
            range: start..end,
            sgr: format!("\x1b[{sgr}m"),
        })
    }
}
impl Frame {
    fn build(
        left: &str,
        right: &str,
        buf: &[char],
        cursor: usize,
        status: &str,
        (width, height): (usize, usize),
        regions: &[Region],
    ) -> Self {
        let width = width.max(1);
        let mut grid = Layout::new(width);
        grid.prompt(left);
        let mut pos = grid.pos();
        // A colored prompt may leave attributes active. After a highlighted
        // glyph the explicit reset makes a following "none" region redundant.
        let mut default_attributes = !left.contains('\x1b');
        for (i, c) in buf.iter().enumerate() {
            if i == cursor {
                pos = grid.pos();
            }
            let highlighted = regions.iter().rev().find(|r| r.range.contains(&i));
            let row = grid.rows.len() - 1;
            let offset = grid.rows[row].len();
            grid.glyph(*c);
            if let Some(region) = highlighted
                && !(default_attributes && matches!(region.sgr.as_str(), "\x1b[0m" | "\x1b[m"))
            {
                for (j, line) in grid.rows[row..].iter_mut().enumerate() {
                    let begin = if j == 0 { offset } else { 0 };
                    if line.len() > begin {
                        line.insert_str(begin, &region.sgr);
                        line.push_str("\x1b[0m");
                        default_attributes = true;
                    }
                }
            }
        }
        if cursor >= buf.len() {
            pos = grid.pos();
        }
        let mut right_span = None;
        if !right.is_empty() && !right.contains('\t') {
            let mut r = Layout::new(width);
            r.prompt(right);
            let mut first = Layout::new(width);
            first.prompt(&grid.rows[0]);
            if r.rows.len() == 1 && first.col + r.col + 1 < width {
                let body = grid.rows[0].len();
                grid.rows[0].extend(std::iter::repeat_n(' ', width - 1 - first.col - r.col));
                right_span = Some((body, grid.rows[0].len()));
                grid.rows[0].push_str(&r.rows[0]);
            }
        }
        while grid.rows.len() <= pos.0 {
            grid.newline();
        }
        if !status.is_empty() {
            grid.newline();
            grid.prompt(status);
        }
        let top = pos.0.saturating_add(1).saturating_sub(height.max(1));
        Self {
            width,
            right: if top == 0 { right_span } else { None },
            rows: grid
                .rows
                .into_iter()
                .skip(top)
                .take(height.max(1))
                .collect(),
            cursor: (pos.0 - top, pos.1),
        }
    }
}

#[derive(Default)]
pub(super) struct Display {
    pub(super) mark_right: bool,
    last: Frame,
    regions: Vec<Region>,
    pub(super) at: (usize, usize),
    /// Columns of the terminal the cursor was last painted for.
    margin: usize,
    /// Automargin pending wrap (xterm am+xn). The next graphic lands at `at`;
    /// a carriage return would remain on the previous row.
    wrap_pending: bool,
}
impl Display {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_regions(&mut self, regions: &[Vec<u8>]) {
        self.set_regions_with(regions, None, None);
    }
    pub fn set_regions_with(
        &mut self,
        regions: &[Vec<u8>],
        hlgroups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
        nearcolor: Option<NearColor>,
    ) {
        self.regions = regions
            .iter()
            .filter_map(|raw| Region::parse(raw, hlgroups, nearcolor))
            .collect();
    }
    fn go(&mut self, out: &mut String, (row, col): (usize, usize)) {
        if self.wrap_pending && (row, col) != self.at {
            // CR cancels the pending wrap onto column 0 of the full row, and
            // LF then steps onto the logical row. Both automargin models end
            // at `at` without painting a spacer.
            out.push_str("\r\n");
            self.wrap_pending = false;
        }
        if self.wrap_pending {
            return;
        }
        let (r, c) = self.at;
        if r != row {
            let _ = write!(
                out,
                "\x1b[{}{}",
                r.abs_diff(row),
                if r > row { 'A' } else { 'B' }
            );
        }
        if c != col || r != row {
            out.push('\r');
            if col > 0 {
                let _ = write!(out, "\x1b[{col}C");
            }
        }
        self.at = (row, col);
    }
    fn note_end(&mut self, row: usize, end_col: usize, wrote_graphic: bool) {
        if self.wrap_pending && !wrote_graphic {
            return;
        }
        if self.margin > 0 && end_col >= self.margin {
            self.at = (row + 1, 0);
            self.wrap_pending = true;
        } else {
            self.at = (row, end_col);
            self.wrap_pending = false;
        }
    }
    fn settle(&mut self, out: &mut String, cursor: (usize, usize), rows: &[String]) {
        if !self.wrap_pending {
            self.go(out, cursor);
            return;
        }
        let visible = rows.get(self.at.0).is_some_and(|row| {
            let mut layout = Layout::new(self.margin.max(1));
            layout.prompt(row);
            layout.col > 0
        });
        // An empty continuation is the pending-wrap cursor. A row that already
        // has cells must leave the terminal on column 0, or the next graphic
        // would overwrite that cell by wrapping.
        if cursor != self.at || visible {
            out.push_str("\r\n");
            self.wrap_pending = false;
        }
        self.go(out, cursor);
    }
    pub fn draw(
        &mut self,
        term: &mut dyn Terminal,
        left: &str,
        right: &str,
        buf: &[char],
        cursor: usize,
        status: &str,
    ) -> io::Result<()> {
        let next = Frame::build(
            left,
            right,
            buf,
            cursor,
            status,
            term.size()?,
            &self.regions,
        );
        if self.margin != next.width {
            self.wrap_pending = false;
        }
        self.margin = next.width;
        let mut out = String::new();
        for i in 0..self.last.rows.len().max(next.rows.len()) {
            let new = next.rows.get(i);
            if self.last.rows.get(i) == new && self.last.width == next.width {
                continue;
            }
            let line = new.map_or("", String::as_str);
            let entering = self.wrap_pending && self.at.0 == i;
            if i > 0 && i >= self.last.rows.len() && !entering {
                if self.wrap_pending {
                    out.push_str("\r\n");
                    self.wrap_pending = false;
                }
                if self.at != (i, 0) {
                    self.go(&mut out, (i - 1, 0));
                    out.push_str("\r\n");
                    self.at = (i, 0);
                }
            }
            // Reuse unchanged cells on the current physical row.
            let mut prefix = 0;
            let mut col = 0;
            let old_width = self.last.rows.get(i).map_or(0, |row| {
                let mut layout = Layout::new(self.last.width.max(1));
                layout.prompt(row);
                layout.col
            });
            let mut metrics = Layout::new(next.width);
            metrics.prompt(line);
            let mut end = line.len();
            let mut end_col = metrics.col;
            let mut attributes = String::new();
            let mut final_attributes = String::new();
            if self.last.width == next.width
                && let Some(old) = self.last.rows.get(i)
                && (line.contains('\x1b') || old.contains('\x1b'))
            {
                // Advance only over whole, identical SGR sequences. Restart the
                // current attributes at the edit point before writing new text.
                while prefix < line.len() && prefix < old.len() {
                    let text = &line[prefix..];
                    if let Some(csi) = text.strip_prefix("\x1b[") {
                        let Some(n) = csi.find(|c: char| ('@'..='~').contains(&c)).map(|n| n + 3)
                        else {
                            break;
                        };
                        let seq = &text[..n];
                        if !seq.ends_with('m') || !old[prefix..].starts_with(seq) {
                            break;
                        }
                        if matches!(seq, "\x1b[m" | "\x1b[0m") {
                            attributes.clear();
                        } else {
                            attributes.push_str(seq);
                        }
                        prefix += n;
                    } else {
                        let c = text.chars().next().unwrap();
                        if c.is_control() || !old[prefix..].starts_with(c) {
                            break;
                        }
                        col += c.width().unwrap_or(0);
                        prefix += c.len_utf8();
                    }
                }
                attributes.insert_str(0, "\x1b[0m");
                if old_width == end_col
                    && let Some((bytes, cols, trailing)) =
                        styled_suffix(&line[..prefix], &old[prefix..], &line[prefix..])
                {
                    end -= bytes;
                    end_col -= cols;
                    final_attributes = trailing;
                }
            }
            if self.last.width == next.width
                && !line.contains('\x1b')
                && let Some(old) = self.last.rows.get(i)
                && !old.contains('\x1b')
            {
                for (a, b) in old.chars().zip(line.chars()) {
                    if a != b {
                        break;
                    }
                    prefix += a.len_utf8();
                    col += a.width().unwrap_or(0);
                }
                // A suffix at the same cell offset includes a stationary right prompt.
                if old_width == end_col {
                    for (a, b) in old[prefix..]
                        .chars()
                        .rev()
                        .zip(line[prefix..].chars().rev())
                    {
                        if a != b || a.width() == Some(0) {
                            break;
                        }
                        end -= a.len_utf8();
                        end_col -= a.width().unwrap_or(0);
                    }
                }
            }
            let consume_wrap = self.wrap_pending && self.at.0 == i;
            if consume_wrap {
                // The first graphic of this row completes the pending wrap.
                prefix = 0;
                col = 0;
                attributes.clear();
                final_attributes.clear();
                end = line.len();
                end_col = metrics.col;
            } else {
                self.go(&mut out, (i, col));
            }
            out.push_str(&attributes);
            if self.mark_right
                && i == 0
                && self.last.rows.is_empty()
                && let Some((body, start)) = next.right
                && prefix <= body
                && start < end
            {
                // Keep the marker out of the cached cells. Save the input
                // position while drawing a right prompt beside an empty line.
                out.push_str(&line[prefix..body]);
                let save = buf.is_empty() && next.cursor.0 == 0 && status.is_empty();
                if save {
                    out.push_str("\x1b7");
                }
                out.push_str(&line[body..start]);
                out.push_str("\x1b]133;P;k=r\x1b\\");
                out.push_str(&line[start..end]);
                if save {
                    out.push_str("\x1b8");
                    self.at = next.cursor;
                    continue;
                }
            } else {
                out.push_str(&line[prefix..end]);
            }
            out.push_str(&final_attributes);
            self.note_end(i, end_col, end_col > col);
            if old_width > metrics.col && metrics.col < next.width {
                out.push_str("\x1b[K");
            }
        }
        self.settle(&mut out, next.cursor, &next.rows);
        self.last = next;
        if !out.is_empty() {
            key_span!(Write);
            term.write(out.as_bytes())?;
        }
        Ok(())
    }
    /// Drop a status row and leave the cursor on the next line. A widget that
    /// prints after `zle -I` then starts past the message instead of over it.
    /// A full clear here makes a Windows console append erase-to-end to every
    /// following line, which the incarg tests record as part of the buffer.
    pub fn suspend(&mut self, term: &mut dyn Terminal) -> io::Result<()> {
        let mut out = String::new();
        if self.wrap_pending {
            out.push_str("\r\n");
            self.wrap_pending = false;
        }
        let extra = self.last.rows.len();
        for row in 1..extra {
            self.go(&mut out, (row, 0));
            out.push_str("\x1b[K");
        }
        let end = extra.saturating_sub(1);
        self.go(&mut out, (end, 0));
        out.push_str("\r\n");
        self.at = (end + 1, 0);
        if extra > 1 {
            self.last.rows.truncate(1);
        }
        term.write(out.as_bytes())
    }
    pub fn finish(&mut self, term: &mut dyn Terminal) -> io::Result<()> {
        let mut out = String::new();
        if self.wrap_pending {
            out.push_str("\r\n");
            self.wrap_pending = false;
        }
        self.go(&mut out, (self.last.rows.len().saturating_sub(1), 0));
        out.push_str("\r\n");
        term.write(out.as_bytes())
    }
}

#[cfg(test)]
#[test]
fn default_highlight_preserves_cells_and_resets_an_active_prompt() {
    let plain = |left, regions: &[Region]| {
        Frame::build(left, "", &['a', 'b'], 2, "", (20, 2), regions).rows
    };
    let red = || Region::parse(b"0 1 fg=red", None, None).unwrap();
    let none = || Region::parse(b"1 2 none", None, None).unwrap();
    assert_eq!(plain("", &[red(), none()]), plain("", &[red()]));
    assert_ne!(plain("\x1b[31m", &[none()]), plain("\x1b[31m", &[]));
}

#[cfg(test)]
#[test]
fn repainting_one_suggested_letter_leaves_the_styled_tail_in_place() {
    let gray = "\x1b[38;5;8m";
    let reset = "\x1b[0m";
    let tail = format!("{gray}t{reset}{gray}o{reset}");
    let old = format!("{gray}s{reset}{tail}");
    let new = format!("s{tail}");
    assert_eq!(
        styled_suffix(reset, &old, &new),
        Some((tail.len(), 2, String::new()))
    );
    assert_eq!(styled_suffix("\x1b[4m", &old, &new).unwrap().1, 1);
}

#[test]
fn prompt_attributes_track_independent_changes_per_expansion() {
    let p = Prompt::default();
    assert_eq!(p.expand("%s%u%s"), "\x1b[27m\x1b[24m");
    assert_eq!(p.expand("%U%Ux%u%u%U"), "\x1b[4mx\x1b[24m\x1b[4m");
    assert_eq!(p.expand("%B%H%B"), "\x1b[1m\x1b[0m\x1b[1m");
}

// Captured writes are applied to an xterm-style automargin with the eat-newline
// glitch: a graphic in the last column arms a pending wrap, and the next graphic
// continues on the following row. A carriage return cancels that wrap.
#[cfg(test)]
#[derive(Clone, PartialEq, Eq, Debug)]
struct PaintCell {
    ch: char,
    style: String,
}

#[cfg(test)]
impl PaintCell {
    fn blank() -> Self {
        Self {
            ch: '\0',
            style: String::new(),
        }
    }
}

#[cfg(test)]
struct FakeTerm {
    size: (usize, usize),
    output: Vec<u8>,
}

#[cfg(test)]
impl Terminal for FakeTerm {
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        Ok(self.size)
    }
    fn read(&mut self, _: Option<std::time::Duration>) -> io::Result<super::terminal::Input> {
        Ok(super::terminal::Input::Eof)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.output.extend(bytes);
        Ok(())
    }
}

#[cfg(test)]
struct Screen {
    width: usize,
    rows: Vec<Vec<PaintCell>>,
    row: usize,
    col: usize,
    pending: bool,
    style: String,
}

#[cfg(test)]
impl Screen {
    fn new(width: usize) -> Self {
        Self {
            width,
            rows: Vec::new(),
            row: 0,
            col: 0,
            pending: false,
            style: String::new(),
        }
    }
    fn ensure(&mut self, row: usize) {
        while self.rows.len() <= row {
            self.rows.push(vec![PaintCell::blank(); self.width.max(1)]);
        }
    }
    fn feed(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\u{1b}' {
                if chars.next() != Some('[') {
                    continue;
                }
                let mut params = String::new();
                for item in chars.by_ref() {
                    if ('@'..='~').contains(&item) {
                        self.csi(&params, item);
                        break;
                    }
                    params.push(item);
                }
                continue;
            }
            if ch == '\r' {
                self.col = 0;
                self.pending = false;
                continue;
            }
            if ch == '\n' {
                self.pending = false;
                self.row += 1;
                self.ensure(self.row);
                continue;
            }
            let width = ch.width().unwrap_or(0);
            if width == 0 {
                continue;
            }
            if self.pending {
                self.row += 1;
                self.col = 0;
                self.pending = false;
            }
            if self.col > 0 && self.col + width > self.width {
                self.row += 1;
                self.col = 0;
            }
            self.ensure(self.row);
            self.rows[self.row][self.col] = PaintCell {
                ch,
                style: self.style.clone(),
            };
            for extra in 1..width {
                self.rows[self.row][self.col + extra] = PaintCell {
                    ch: '\0',
                    style: self.style.clone(),
                };
            }
            self.col += width;
            if self.col >= self.width {
                self.pending = true;
            }
        }
    }
    fn csi(&mut self, params: &str, cmd: char) {
        match cmd {
            'm' => {
                if params.is_empty() || params == "0" {
                    self.style.clear();
                } else {
                    self.style = params.to_owned();
                }
            }
            'K' => {
                if self.pending {
                    self.pending = false;
                    self.col = self.width.saturating_sub(1);
                }
                self.ensure(self.row);
                for cell in &mut self.rows[self.row][self.col.min(self.width)..] {
                    *cell = PaintCell::blank();
                }
            }
            'A' | 'B' | 'C' | 'D' => {
                if self.pending {
                    self.pending = false;
                    self.col = self.width.saturating_sub(1);
                }
                let n = params.parse::<usize>().unwrap_or(1).max(1);
                match cmd {
                    'A' => self.row = self.row.saturating_sub(n),
                    'B' => self.row += n,
                    'C' => self.col += n,
                    'D' => self.col = self.col.saturating_sub(n),
                    _ => {}
                }
                self.ensure(self.row);
            }
            _ => {}
        }
    }
    fn cursor(&self) -> (usize, usize) {
        if self.pending {
            (self.row + 1, 0)
        } else {
            (self.row, self.col)
        }
    }
}

#[cfg(test)]
struct Grid {
    rows: Vec<Vec<PaintCell>>,
    cursor: (usize, usize),
}

#[cfg(test)]
fn region_style(spec: &str) -> String {
    parse_highlight_sgr(spec, None, None).unwrap_or_default()
}

#[cfg(test)]
fn winning_style(regions: &[&str], index: usize) -> String {
    regions
        .iter()
        .rev()
        .find_map(|spec| {
            let mut words = spec.split_ascii_whitespace();
            let start: usize = words.next()?.parse().ok()?;
            let end: usize = words.next()?.parse().ok()?;
            let style = words.next()?;
            (start..end).contains(&index).then(|| region_style(style))
        })
        .unwrap_or_default()
}

/// Independent layout: soft wrap at the margin, pad a wide glyph that does not
/// fit, and keep an explicit newline after a row that already wrapped.
#[cfg(test)]
fn expected_grid(width: usize, prompt: &str, text: &str, regions: &[&str], cursor: usize) -> Grid {
    struct Pen {
        width: usize,
        rows: Vec<Vec<PaintCell>>,
        col: usize,
    }
    impl Pen {
        fn newline(&mut self) {
            self.rows.push(Vec::new());
            self.col = 0;
        }
        fn put(&mut self, ch: char, style: &str, width: usize) {
            if self.rows.is_empty() {
                self.rows.push(Vec::new());
            }
            if self.col >= self.width {
                self.newline();
            }
            if width > 0 && self.col > 0 && self.col + width > self.width {
                while self.col < self.width {
                    self.rows.last_mut().unwrap().push(PaintCell {
                        ch: ' ',
                        style: style.to_owned(),
                    });
                    self.col += 1;
                }
                self.newline();
            }
            self.rows.last_mut().unwrap().push(PaintCell {
                ch,
                style: style.to_owned(),
            });
            self.col += 1;
            for _ in 1..width {
                self.rows.last_mut().unwrap().push(PaintCell {
                    ch: '\0',
                    style: style.to_owned(),
                });
                self.col += 1;
            }
        }
        fn glyph(&mut self, ch: char, style: &str) {
            if ch == '\n' {
                if self.col >= self.width {
                    self.newline();
                }
                self.newline();
                return;
            }
            if ch == '\t' {
                for _ in 0..(8 - self.col % 8) {
                    self.glyph(' ', style);
                }
                return;
            }
            if ch.is_control() {
                self.glyph('^', style);
                self.glyph(
                    if ch == '\u{7f}' {
                        '?'
                    } else {
                        char::from_u32((ch as u32 & 31) + 64).unwrap()
                    },
                    style,
                );
                return;
            }
            let width = ch.width().unwrap_or(0);
            if width == 0 {
                return;
            }
            self.put(ch, style, width);
        }
        fn pos(&self) -> (usize, usize) {
            if self.col >= self.width {
                (self.rows.len(), 0)
            } else {
                (self.rows.len().saturating_sub(1), self.col)
            }
        }
    }
    let mut pen = Pen {
        width,
        rows: vec![Vec::new()],
        col: 0,
    };
    for ch in prompt.chars() {
        pen.glyph(ch, "");
    }
    let mut at = pen.pos();
    for (index, ch) in text.chars().enumerate() {
        if index == cursor {
            at = pen.pos();
        }
        pen.glyph(ch, &winning_style(regions, index));
    }
    if cursor >= text.chars().count() {
        at = pen.pos();
    }
    let rows = pen
        .rows
        .into_iter()
        .map(|mut row| {
            row.resize(width, PaintCell::blank());
            row
        })
        .collect();
    Grid { rows, cursor: at }
}

#[cfg(test)]
fn paint(
    display: &mut Display,
    width: usize,
    prompt: &str,
    text: &str,
    regions: &[&str],
    cursor: usize,
) -> (Vec<u8>, (usize, usize)) {
    let mut term = FakeTerm {
        size: (width, 8),
        output: Vec::new(),
    };
    display.set_regions(
        &regions
            .iter()
            .map(|spec| spec.as_bytes().to_vec())
            .collect::<Vec<_>>(),
    );
    let chars: Vec<char> = text.chars().collect();
    display
        .draw(&mut term, prompt, "", &chars, cursor, "")
        .unwrap();
    (term.output, display.at)
}

#[test]
fn styled_region_redraw_across_wrapped_rows() {
    // Widths, prompts, styles and cursors all change. A single canned screen
    // cannot satisfy every row.
    let cases = [
        (6, ">", "abcdeZ", &["0 5 bold"][..], 5usize),
        (6, ">", "abcdeZ", &["0 6 bold"][..], 6),
        (5, "", "abcde\nZ", &["0 5 fg=red,memo=keep"][..], 7),
        (4, "", "ab界c", &["2 3 fg=red"][..], 4),
        (4, "", "abc界Z", &["3 4 fg=red"][..], 5),
        (8, "> ", "wxyzPQ", &["0 4 fg=196", "2 5 underline"][..], 3),
        (7, "$", "abcd\x01Q", &["4 5 bg=blue"][..], 0),
        (5, "", "ab界", &["0 3 fg=green,bold"][..], 3),
        (
            9,
            "ok ",
            "stem\nnext",
            &["0 4 italic", "5 9 fg=magenta"][..],
            8,
        ),
    ];
    for (width, prompt, text, regions, cursor) in cases {
        let want = expected_grid(width, prompt, text, regions, cursor);
        let mut display = Display::default();
        let (bytes, at) = paint(&mut display, width, prompt, text, regions, cursor);
        let mut screen = Screen::new(width);
        screen.feed(&bytes);
        assert_eq!(at, want.cursor, "{prompt:?} {text:?} cursor {cursor}");
        assert_eq!(
            screen.cursor(),
            want.cursor,
            "{text:?} terminal cursor from {bytes:?}"
        );
        assert!(
            screen.rows.len() >= want.rows.len(),
            "{text:?} rows from {bytes:?}"
        );
        for (row, expected) in want.rows.iter().enumerate() {
            assert_eq!(
                screen.rows.get(row).map(Vec::as_slice).unwrap_or(&[]),
                expected.as_slice(),
                "{text:?} row {row} from {bytes:?}"
            );
        }
        for extra in screen.rows.iter().skip(want.rows.len()) {
            assert!(
                extra.iter().all(|cell| *cell == PaintCell::blank()),
                "{text:?} trailed into {bytes:?}"
            );
        }
        // A later row reached by soft wrap must not depend on a newline. An
        // explicit newline still has to move. Cursor motion after the last
        // graphic may use a newline only when every content row was painted
        // without one and the cursor comes back — that still leaves no newline
        // before the second row's first graphic.
        let soft = text.chars().all(|ch| ch != '\n')
            && want
                .rows
                .iter()
                .skip(1)
                .any(|row| row.iter().any(|cell| cell.ch != '\0'));
        if soft {
            assert!(
                !bytes.contains(&b'\n'),
                "{text:?} hard-broke a soft wrap: {bytes:?}"
            );
        } else if text.contains('\n') {
            assert!(
                bytes.contains(&b'\n'),
                "{text:?} dropped a newline: {bytes:?}"
            );
        }
        if regions
            .iter()
            .any(|spec| spec.split_ascii_whitespace().nth(2).is_some())
        {
            let styled = text.chars().enumerate().any(|(index, ch)| {
                !ch.is_control() && ch != '\n' && !winning_style(regions, index).is_empty()
            });
            if styled {
                let flat = String::from_utf8_lossy(&bytes);
                assert!(
                    flat.contains("\u{1b}[0m") || flat.contains("\u{1b}[m"),
                    "{text:?} never resets style: {flat:?}"
                );
            }
        }
    }

    // Literals so the expected grid cannot drift with the implementation.
    let (bytes, at) = paint(&mut Display::default(), 6, ">", "abcdeZ", &["0 5 bold"], 5);
    assert!(!bytes.contains(&b'\n'), "{bytes:?}");
    assert_eq!(at, (1, 0));
    let mut screen = Screen::new(6);
    screen.feed(&bytes);
    assert_eq!(screen.rows[0][1].ch, 'a');
    assert_eq!(screen.rows[0][1].style, "1");
    assert_eq!(screen.rows[0][5].ch, 'e');
    assert_eq!(screen.rows[0][5].style, "1");
    assert_eq!(screen.rows[1][0].ch, 'Z');
    assert_eq!(screen.rows[1][0].style, "");
    assert_eq!(screen.cursor(), (1, 0));

    let (bytes, at) = paint(
        &mut Display::default(),
        5,
        "",
        "abcde\nZ",
        &["0 5 fg=red"],
        7,
    );
    assert!(bytes.contains(&b'\n'), "{bytes:?}");
    assert_eq!(at, (2, 1));
    let mut screen = Screen::new(5);
    screen.feed(&bytes);
    assert_eq!(screen.rows[0][0].style, "31");
    assert!(screen.rows[1].iter().all(|cell| cell.ch == '\0'));
    assert_eq!(screen.rows[2][0].ch, 'Z');
    assert_eq!(screen.rows[2][0].style, "");

    // "ab" leaves two columns, so 界 fits and c is the wrapped cell. "abc" leaves
    // one column, so 界 pads that gap in its own style and continues.
    let (bytes, at) = paint(&mut Display::default(), 4, "", "abc界Z", &["3 4 fg=red"], 5);
    assert!(!bytes.contains(&b'\n'), "{bytes:?}");
    assert_eq!(at, (1, 3));
    let mut screen = Screen::new(4);
    screen.feed(&bytes);
    assert_eq!(screen.rows[0][2].ch, 'c');
    assert_eq!(screen.rows[0][2].style, "");
    assert_eq!(screen.rows[0][3].ch, ' ');
    assert_eq!(screen.rows[0][3].style, "31");
    assert_eq!(screen.rows[1][0].ch, '界');
    assert_eq!(screen.rows[1][0].style, "31");
    assert_eq!(screen.rows[1][1].ch, '\0');
    assert_eq!(screen.rows[1][1].style, "31");
    assert_eq!(screen.rows[1][2].ch, 'Z');
    assert_eq!(screen.rows[1][2].style, "");
    assert_eq!(screen.cursor(), (1, 3));

    let mut display = Display::default();
    let mut screen = Screen::new(6);
    let (first, _) = paint(&mut display, 6, ">", "abcdeZ", &["0 5 bold"], 5);
    screen.feed(&first);
    let (second, at) = paint(&mut display, 6, ">", "abXdeZ", &["0 5 fg=green"], 2);
    screen.feed(&second);
    assert_eq!(at, (0, 3));
    assert_eq!(screen.cursor(), (0, 3));
    assert_eq!(screen.rows[0][1].ch, 'a');
    assert_eq!(screen.rows[0][1].style, "32");
    assert_eq!(screen.rows[0][3].ch, 'X');
    assert_eq!(screen.rows[0][3].style, "32");
    assert_eq!(screen.rows[0][5].ch, 'e');
    assert_eq!(screen.rows[0][5].style, "32");
    assert_eq!(screen.rows[1][0].ch, 'Z');
    assert_eq!(screen.rows[1][0].style, "");
    // The continuation was not rewritten, so its cells keep the new style only
    // where this paint wrote them. Z stays unstyled.
    assert!(!String::from_utf8_lossy(&second).contains('Z'));
}
