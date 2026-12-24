// Prompt escapes and virtual/physical lines follow Src/prompt.c and Src/Zle/zle_refresh.c.
// Paul Falstad's zsh notice applies (THIRD-PARTY-NOTICES.md).
use super::terminal::Terminal;
use std::io;
use std::{fmt::Write, iter::Peekable, str::Chars};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NearColor {
    Colors256,
    Colors88,
}

/// What a terminal can show of a prompt's visual effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Abilities {
    pub styles: bool,
    pub colours: bool,
}
impl Abilities {
    pub(crate) const ALL: Self = Self {
        styles: true,
        colours: true,
    };
}

/// The components of `rrggbb`, or of `rgb` with each digit doubled.
fn hex_colour(digits: &str) -> Option<(u8, u8, u8)> {
    if !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        3 => {
            let n = |v: u32| ((v & 15) * 17) as u8;
            Some((n(value >> 8), n(value >> 4), n(value)))
        }
        6 => Some(((value >> 16) as u8, (value >> 8) as u8, value as u8)),
        _ => None,
    }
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

/// Root prefix and components under it for prompt path escapes.
/// `/tmp` → (`/`, [`tmp`]); `C:/tmp` → (`C:/`, [`tmp`]); `~/a` stays relative.
fn prompt_path_parts(path: &str) -> (&str, Vec<&str>) {
    if path.starts_with('/') {
        return (
            "/",
            path.split('/').filter(|part| !part.is_empty()).collect(),
        );
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let after = &path[2..];
        if after.is_empty() || after.starts_with('/') {
            let rest = after.strip_prefix('/').unwrap_or(after);
            let prefix = if after.starts_with('/') {
                &path[..3]
            } else {
                &path[..2]
            };
            return (
                prefix,
                rest.split('/').filter(|part| !part.is_empty()).collect(),
            );
        }
    }
    (
        "",
        path.split('/').filter(|part| !part.is_empty()).collect(),
    )
}

fn prompt_path_slice(path: &str, num: Option<usize>, minus: bool, zero_as_one: bool) -> String {
    let num = match num {
        Some(0) if zero_as_one => Some(1),
        other => other,
    };
    let (prefix, components) = prompt_path_parts(path);
    match num {
        Some(n) if n > 0 && n < components.len() => {
            if minus {
                format!("{prefix}{}", components[..n].join("/"))
            } else {
                components[components.len() - n..].join("/")
            }
        }
        _ => path.into(),
    }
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
        "\x1b[1m~test/\\u{1b}[2J\\n\x1b[0m \\u{1b}[2J\\n"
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
    pub bang: bool,
    pub literal_percent: bool,
    pub home: &'a str,
    pub user: &'a str,
    pub host: &'a str,
    pub status: i32,
    pub jobs: usize,
    pub stack_depth: usize,
    pub source_line: usize,
    /// How many `%I` an eval has shown: each takes one from its line number.
    pub eval_lines: Option<std::cell::Cell<usize>>,
    pub tty: &'a str,
    pub zone: Option<(i64, String)>,
    pub highlights: Option<&'a std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
    pub nearcolor: Option<NearColor>,
    /// Whether the terminal shows styles and colours, asked at the first one.
    pub terminal: Option<&'a dyn Fn() -> Abilities>,
    /// Loads zsh/nearcolor for a hex colour, where the terminal needs it.
    pub autoload_nearcolor: Option<&'a dyn Fn() -> Option<NearColor>>,
    pub ids: Option<(u32, u32)>,
    pub level: usize,
    pub elapsed: i64,
    pub psvar: Vec<Vec<u8>>,
    pub continuation: bool,
    pub columns: usize,
    pub attributes: std::cell::RefCell<Attributes>,
}

/// What the prompt escapes have switched on. zsh keeps this from one prompt
/// to the next, and sends it again after each reset.
#[derive(Clone, Default)]
pub(crate) struct Attributes {
    bold: bool,
    standout: bool,
    underline: bool,
    foreground: Option<String>,
    background: Option<String>,
}

impl Attributes {
    fn restore(&self, out: &mut String, abilities: Abilities) {
        if abilities.styles {
            for (on, code) in [(self.standout, "\x1b[7m"), (self.underline, "\x1b[4m")] {
                out.push_str(if on { code } else { "" });
            }
        }
        if abilities.colours {
            for colour in [&self.foreground, &self.background].into_iter().flatten() {
                out.push_str(colour);
            }
        }
    }
}

impl Prompt<'_> {
    fn abilities(&self) -> Abilities {
        self.terminal.map_or(Abilities::ALL, |read| read())
    }
    fn near(&self) -> Option<NearColor> {
        self.nearcolor
            .or_else(|| self.autoload_nearcolor.and_then(|load| load()))
    }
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
        let mut truncation: Option<Truncation> = None;
        while let Some(c) = it.next() {
            if Some(c) == stop {
                break;
            }
            if c == '!' && self.bang {
                if it.next_if_eq(&'!').is_some() {
                    s.push('!');
                } else {
                    let _ = write!(s, "{}", self.event);
                }
                continue;
            }
            if c != '%' || self.literal_percent {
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
            let escape = it.next();
            let before = s.len();
            match escape {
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
                    let shown = self
                        .eval_lines
                        .as_ref()
                        .map_or(0, |n| n.replace(n.get() + 1));
                    let _ = write!(s, "{}", self.source_line.saturating_sub(shown));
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
                    let shown = self.eval_lines.as_ref().map_or(0, std::cell::Cell::get);
                    let _ = write!(s, "{}", self.line.saturating_sub(shown));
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
                    s.push_str(&prompt_path_slice(
                        &path,
                        num,
                        minus,
                        matches!(kind, 'c' | '.' | 'C'),
                    ));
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
                    let mut attributes = self.attributes.borrow_mut();
                    let on = kind.is_ascii_uppercase();
                    let code = match kind.to_ascii_uppercase() {
                        'B' => {
                            attributes.bold = on;
                            // Bold ends with a reset of every attribute.
                            if on { "\x1b[1m" } else { "\x1b[0m" }
                        }
                        'S' => {
                            attributes.standout = on;
                            if on { "\x1b[7m" } else { "\x1b[27m" }
                        }
                        _ => {
                            attributes.underline = on;
                            if on { "\x1b[4m" } else { "\x1b[24m" }
                        }
                    };
                    s.push_str(code);
                    if matches!(kind, 'B' | 'b' | 's' | 'u') && self.abilities().styles {
                        if attributes.bold && kind != 'B' {
                            s.push_str("\x1b[1m");
                        }
                        attributes.restore(&mut s, self.abilities());
                    }
                }
                Some('f') => {
                    self.attributes.borrow_mut().foreground = None;
                    s.push_str("\x1b[39m");
                }
                Some('E') => s.push_str("\x1b[K"),
                Some('k') => {
                    self.attributes.borrow_mut().background = None;
                    s.push_str("\x1b[49m");
                }
                Some('H') => {
                    if it.next_if_eq(&'{').is_some() {
                        let group = prompt_delimiter(it, '}');
                        if let Some(style) = self
                            .highlights
                            .and_then(|map| map.get(group.as_bytes()))
                            .and_then(|bytes| std::str::from_utf8(bytes).ok())
                            && let Some(sgr) = parse_highlight_sgr(
                                style,
                                self.highlights,
                                if style.contains('#') {
                                    self.near()
                                } else {
                                    self.nearcolor
                                },
                            )
                        {
                            let _ = write!(s, "\x1b[{sgr}m");
                        }
                    } else {
                        self.attributes.take();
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
                    } else if let Some((r, g, b)) = color.strip_prefix('#').and_then(hex_colour) {
                        if let Some(near) = self.near() {
                            let _ = write!(s, "\x1b[{};5;{}m", palette + 8, near.nearest(r, g, b));
                        } else {
                            let _ = write!(s, "\x1b[{};2;{r};{g};{b}m", palette + 8);
                        }
                    } else {
                        let _ = write!(s, "\x1b[{}m", palette + 9);
                    }
                    let default = format!("\x1b[{}m", palette + 9);
                    let colour = Some(s[before..].to_owned()).filter(|code| *code != default);
                    let mut attributes = self.attributes.borrow_mut();
                    if kind == 'F' {
                        attributes.foreground = colour;
                    } else {
                        attributes.background = colour;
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
                    // The branch that is not shown leaves the attributes alone.
                    let mut branch = |stop, shown: bool| {
                        let saved = (!shown).then(|| self.attributes.borrow().clone());
                        let text = self.part(it, stop, depth + 1, active && shown);
                        if let Some(saved) = saved {
                            self.attributes.replace(saved);
                        }
                        text
                    };
                    let yes = branch(delim, pass);
                    let no = branch(Some(')'), !pass);
                    s.push_str(if pass { &yes } else { &no });
                }
                Some('{' | '}' | 'G' | 'r' | 'R') => {}
                Some(c) => {
                    s.push('%');
                    s.push(c);
                }
                None => s.push('%'),
            }
            let shown = match escape {
                Some('B' | 'b' | 'S' | 's' | 'U' | 'u' | 'E' | 'H') => self.abilities().styles,
                Some('F' | 'f' | 'K' | 'k') => self.abilities().colours,
                _ => true,
            };
            if !shown {
                s.truncate(before);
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

#[test]
fn truncation_matches_zsh_marker_boundaries() {
    let p = Prompt::default();
    for (input, expected) in [
        ("%[0<marker]text", "text"),
        ("%[2>abcde]fgh", "abcde"),
        ("%[2<abcde]fgh", "abcde"),
        ("%[2<abc界]fgh", "abc界"),
        ("A%[2<..]abcdef%[0<x]ZZ", "A..ZZ"),
    ] {
        assert_eq!(p.expand(input), expected, "{input}");
    }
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
    // A reset or an attribute token fixes the attributes on its own.
    fn absolute(s: &str) -> bool {
        matches!(s, "\x1b[m" | "\x1b[0m") || token_value(s).is_some()
    }
    fn apply(state: &mut String, spans: &[(&str, usize)]) {
        for &(s, width) in spans {
            if absolute(s) {
                state.clear();
                state.push_str(s);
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

/// The cells a prompt without line breaks takes.
pub(super) fn width(prompt: &str) -> usize {
    let mut layout = Layout::new(usize::MAX);
    layout.prompt(prompt);
    layout.col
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
                        let Some((r, g, b)) = hex_colour(hex) else {
                            return false;
                        };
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

// Text attributes as zsh keeps them (zattr in Src/zsh.h): flag bits, then a
// palette index or 24-bit colour for each of foreground and background. In a
// mask the colour fields hold 100 - opacity instead.
const BOLD: u64 = 0x01;
const FAINT: u64 = 0x02;
const STANDOUT: u64 = 0x04;
const UNDERLINE: u64 = 0x08;
const ITALIC: u64 = 0x10;
const FG: u64 = 0x20;
const BG: u64 = 0x40;
const ALL: u64 = 0x7f;
const WEIGHT: u64 = BOLD | FAINT;
const FG_24: u64 = 0x4000;
const BG_24: u64 = 0x8000;
const FG_SHIFT: u32 = 16;
const BG_SHIFT: u32 = 40;
const FG_COL: u64 = 0xff_ffff << FG_SHIFT;
const BG_COL: u64 = 0xff_ffff << BG_SHIFT;
const FG_MASK: u64 = FG | FG_COL | FG_24;
const BG_MASK: u64 = BG | BG_COL | BG_24;

/// The start, default and end parts of a colour sequence (zle_highlight
/// fg_start_code, fg_default_code, fg_end_code and the bg_ ones).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ColourCodes {
    start: String,
    default: String,
    end: String,
}
impl ColourCodes {
    fn standard(fg: bool) -> Self {
        Self {
            start: if fg { "\x1b[3" } else { "\x1b[4" }.into(),
            default: "9".into(),
            end: "m".into(),
        }
    }
}

/// How region colours reach this terminal: zsh/nearcolor, the truecolor
/// extension, the terminfo colour count and the zle_highlight colour codes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Palette {
    near: Option<NearColor>,
    truecolor: bool,
    colours: Option<u32>,
    codes: [ColourCodes; 2],
    contexts: std::collections::BTreeMap<String, String>,
}
impl Default for Palette {
    fn default() -> Self {
        Self::new(None, true, None)
    }
}
impl Palette {
    pub(crate) fn new(near: Option<NearColor>, truecolor: bool, colours: Option<u32>) -> Self {
        Self {
            near,
            truecolor,
            colours,
            codes: [ColourCodes::standard(true), ColourCodes::standard(false)],
            contexts: Default::default(),
        }
    }
    /// The six release contexts. A bare "none" disables implicit styles.
    pub(super) fn context(&self, name: &str) -> Option<&str> {
        let spec = self
            .contexts
            .get(name)
            .map(String::as_str)
            .unwrap_or_else(|| match name {
                _ if self.contexts.contains_key("none") => "",
                "region" | "special" | "paste" => "standout",
                "isearch" => "underline",
                "suffix" => "bold",
                _ => "",
            });
        (!matches!(spec, "" | "none")).then_some(spec)
    }

    /// Read the colour codes from zle_highlight entries, each value decoded
    /// as bindkey decodes a key sequence (allocate_colour_buffer).
    pub(crate) fn set_codes(&mut self, entries: &[Vec<u8>]) {
        for entry in entries {
            if entry == b"none" {
                self.contexts.remove("default");
                self.contexts.remove("special");
                self.contexts.insert("none".into(), String::new());
            } else if let Ok(text) = std::str::from_utf8(entry)
                && let Some((name, spec)) = text.split_once(':')
                && matches!(
                    name,
                    "default" | "special" | "region" | "isearch" | "suffix" | "paste"
                )
            {
                self.contexts.insert(name.into(), spec.into());
            }
            for (slot, prefix, part) in [
                (0, &b"fg_start_code:"[..], 0),
                (0, b"fg_default_code:", 1),
                (0, b"fg_end_code:", 2),
                (1, b"bg_start_code:", 0),
                (1, b"bg_default_code:", 1),
                (1, b"bg_end_code:", 2),
            ] {
                if let Some(value) = entry.strip_prefix(prefix) {
                    let value =
                        String::from_utf8_lossy(&super::keymap::parse_key(value)).into_owned();
                    let codes = &mut self.codes[slot];
                    *[&mut codes.start, &mut codes.default, &mut codes.end][part] = value;
                }
            }
        }
    }
    /// The palette entry zsh/nearcolor picks, loaded or autoloaded because
    /// the terminal lacks truecolor (match_colour, mixattrs).
    fn nearest(&self, (r, g, b): (u8, u8, u8), loaded_only: bool) -> Option<u8> {
        let auto = || match self.colours {
            Some(256) => Some(NearColor::Colors256),
            Some(88) => Some(NearColor::Colors88),
            _ => None,
        };
        let mode = if loaded_only {
            self.near.or_else(|| (!self.truecolor).then(auto).flatten())
        } else if self.truecolor {
            None
        } else {
            self.near.or_else(auto)
        };
        mode.map(|m| m.nearest(r, g, b))
    }
    /// Colours the terminal has: terminfo's count, else the 256 of the
    /// terminals zeta writes for without a terminfo database.
    fn count(&self) -> u32 {
        self.colours.unwrap_or(256)
    }
    /// One colour, as set_colour_attribute writes it.
    fn colour(&self, attr: u64, fg: bool) -> String {
        let (shift, set, true24) = if fg {
            (FG_SHIFT, FG, FG_24)
        } else {
            (BG_SHIFT, BG, BG_24)
        };
        let colour = (attr >> shift) & 0xff_ffff;
        let default = attr & set == 0;
        let truecolor = attr & true24 != 0;
        let codes = &self.codes[usize::from(!fg)];
        if !default && !truecolor && *codes == ColourCodes::standard(fg) {
            // The terminfo setaf/setab of the xterm family.
            if colour < u64::from(self.count()) {
                let (low, high) = if fg { (3, 9) } else { (4, 10) };
                return match colour {
                    0..8 => format!("\x1b[{low}{colour}m"),
                    8..16 => format!("\x1b[{high}{}m", colour - 8),
                    _ => format!("\x1b[{low}8;5;{colour}m"),
                };
            }
            if colour > 255 {
                return String::new();
            }
        }
        let standard = ColourCodes::standard(fg);
        let codes = if truecolor { &standard } else { codes };
        let middle = if default {
            codes.default.clone()
        } else if truecolor {
            format!(
                "8;2;{};{};{}",
                colour >> 16,
                (colour >> 8) & 0xff,
                colour & 0xff
            )
        } else {
            colour.to_string()
        };
        format!("{}{middle}{}", codes.start, codes.end)
    }
    /// The sequences that take the terminal from one set of attributes to
    /// another, as applytextattributes chooses them.
    fn transition(&self, current: u64, pending: u64) -> String {
        let mut out = String::new();
        let mut change = current ^ pending;
        if change == 0 {
            return out;
        }
        let keep = (!change & pending & ALL).count_ones() as i32;
        let mut turn = (change & !pending & ALL).count_ones() as i32;
        // Enabling bold can be relied upon to disable faint.
        if current & FAINT != 0 && pending & BOLD != 0 {
            turn -= 1;
            change &= !FAINT;
        }
        if keep < turn || change & !pending & WEIGHT != 0 {
            out.push_str("\x1b[0m");
            change = pending & ALL;
        } else {
            if change & !pending & STANDOUT != 0 {
                out.push_str("\x1b[27m");
                change = (pending & ALL) | (UNDERLINE & change);
            }
            if change & !pending & UNDERLINE != 0 {
                out.push_str("\x1b[24m");
                change = pending & ALL;
            }
            if change & !pending & ITALIC != 0 {
                out.push_str("\x1b[23m");
            }
        }
        for (bit, on) in [
            (BOLD, "\x1b[1m"),
            (FAINT, "\x1b[2m"),
            (STANDOUT, "\x1b[7m"),
            (UNDERLINE, "\x1b[4m"),
            (ITALIC, "\x1b[3m"),
        ] {
            if change & pending & bit != 0 {
                out.push_str(on);
            }
        }
        if change & FG_MASK != 0 {
            out.push_str(&self.colour(pending, true));
        }
        if change & BG_MASK != 0 {
            out.push_str(&self.colour(pending, false));
        }
        out
    }
    /// One colour of a highlight (match_colour): the attributes to set, or
    /// None for a colour out of range.
    fn match_colour(&self, spec: &mut &str, fg: bool) -> Option<u64> {
        let (shift, set, true24) = if fg {
            (FG_SHIFT, FG, FG_24)
        } else {
            (BG_SHIFT, BG, BG_24)
        };
        let s = *spec;
        let colour = if let Some(hex) = s.strip_prefix('#')
            && hex.starts_with(|c: char| c.is_ascii_hexdigit())
        {
            let digits = hex.bytes().take_while(u8::is_ascii_hexdigit).count();
            let rgb = hex_colour(&hex[..digits])?;
            *spec = &hex[digits..];
            match self.nearest(rgb, true) {
                Some(index) => u64::from(index),
                None => {
                    let packed =
                        (u64::from(rgb.0) << 16) | (u64::from(rgb.1) << 8) | u64::from(rgb.2);
                    return Some(set | true24 | (packed << shift));
                }
            }
        } else if s.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let len = s.bytes().take_while(u8::is_ascii_alphabetic).count();
            let word = &s[..len];
            *spec = &s[len..];
            let names = [
                "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white", "default",
            ];
            match names.iter().position(|name| name.starts_with(word))? {
                8 => return Some(0),
                n => n as u64,
            }
        } else {
            let len = s.bytes().take_while(u8::is_ascii_digit).count();
            *spec = &s[len..];
            let n: u64 = if len == 0 { 0 } else { s[..len].parse().ok()? };
            if n >= 256 {
                return None;
            }
            n
        };
        if let Some(count) = self.colours
            && colour > 7
            && colour >= u64::from(count)
        {
            return None;
        }
        Some(set | (colour << shift))
    }
    /// The attributes, explicitly set mask and layer of a highlight
    /// specification (match_highlight). Parsing stops at a blank or at the
    /// first attribute it does not know; what came before still applies.
    fn match_highlight<'a>(
        &self,
        mut spec: &'a str,
        hlgroups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
        mut layer: Option<&mut i64>,
        nested: bool,
    ) -> (u64, u64, &'a str) {
        // Consume the separator after an attribute; false if none follows.
        fn separator(spec: &mut &str) -> bool {
            if let Some(rest) = spec.strip_prefix(',') {
                *spec = rest;
                true
            } else {
                spec.is_empty() || spec.starts_with(' ')
            }
        }
        fn number(spec: &mut &str) -> i64 {
            let digits = spec
                .bytes()
                .enumerate()
                .take_while(|&(i, b)| b.is_ascii_digit() || (i == 0 && b == b'-'))
                .count();
            let n = spec[..digits].parse().unwrap_or(0);
            *spec = &spec[digits..];
            n
        }
        let (mut on, mut mask) = (0u64, 0u64);
        while !spec.is_empty() {
            if let Some(rest) = spec.strip_prefix("hl=") {
                let end = rest.find([',', ' ']).unwrap_or(rest.len());
                let group = hlgroups
                    .filter(|_| !nested)
                    .and_then(|map| map.get(&rest.as_bytes()[..end]))
                    .and_then(|value| std::str::from_utf8(value).ok());
                if let Some(value) = group {
                    // As parsehighlight: the group's attributes and mask
                    // replace those gathered so far.
                    let (atr, set, tail) = self.match_highlight(value, hlgroups, None, true);
                    mask = set;
                    if tail.len() != value.len() {
                        on = atr;
                    }
                }
                spec = &rest[end..];
                spec = spec.strip_prefix(',').unwrap_or(spec);
            } else if let Some(rest) = spec
                .strip_prefix("fg=")
                .or_else(|| spec.strip_prefix("bg="))
            {
                let fg = spec.starts_with('f');
                spec = rest;
                let colour = self.match_colour(&mut spec, fg);
                if !separator(&mut spec) {
                    break;
                }
                if let Some(colour) = colour {
                    on &= !if fg { FG_MASK } else { BG_MASK };
                    on |= colour;
                    mask |= if fg { FG } else { BG };
                }
            } else if let Some(rest) = spec.strip_prefix("layer=")
                && let Some(layer) = layer.as_deref_mut()
            {
                spec = rest;
                *layer = number(&mut spec);
                if !separator(&mut spec) {
                    break;
                }
            } else if let Some(rest) = spec.strip_prefix("opacity=") {
                spec = rest;
                let fg = number(&mut spec);
                if !(0..=100).contains(&fg) {
                    break;
                }
                spec = spec.strip_prefix('%').unwrap_or(spec);
                mask |= ((100 - fg) as u64) << FG_SHIFT;
                let mut bg = fg;
                if let Some(rest) = spec.strip_prefix('/') {
                    spec = rest;
                    bg = number(&mut spec);
                    if !(0..=100).contains(&bg) {
                        break;
                    }
                    spec = spec.strip_prefix('%').unwrap_or(spec);
                }
                mask |= ((100 - bg) as u64) << BG_SHIFT;
                if !separator(&mut spec) {
                    break;
                }
            } else {
                // zsh 5.9 spells reset "none"; "no" otherwise negates.
                const HIGHLIGHTS: [(&str, u64, u64); 7] = [
                    ("reset", 0, ALL),
                    ("none", 0, ALL),
                    ("bold", BOLD, FAINT),
                    ("faint", FAINT, BOLD),
                    ("standout", STANDOUT, 0),
                    ("underline", UNDERLINE, 0),
                    ("italic", ITALIC, 0),
                ];
                let (negate, word) = match HIGHLIGHTS[..2]
                    .iter()
                    .any(|(name, ..)| spec.starts_with(name))
                {
                    true => (false, spec),
                    false => match spec.strip_prefix("no") {
                        Some(rest) => (true, rest),
                        None => (false, spec),
                    },
                };
                let found = HIGHLIGHTS
                    .iter()
                    .skip(if negate { 2 } else { 0 })
                    .find(|(name, ..)| word.starts_with(name));
                let Some(&(name, set, clear)) = found else {
                    break;
                };
                let mut rest = &word[name.len()..];
                if !separator(&mut rest) {
                    break;
                }
                if negate {
                    on &= !set & !clear;
                } else {
                    on |= set;
                    on &= !clear;
                }
                mask |= set | clear;
                spec = rest;
            }
        }
        (on, mask, spec)
    }
    /// Lay `primary` over `secondary`: attributes set in `mask` come from
    /// the primary, colours with an opacity are blended (mixattrs).
    fn mix(&self, primary: u64, mask: u64, secondary: u64) -> u64 {
        // A palette index above 15 as the RGB of the xterm cube or ramp.
        fn to_rgb(attr: &mut u64, shift: u32, true24: u64) {
            if *attr & true24 != 0 {
                return;
            }
            let mut colour = (*attr >> shift) & 0xff;
            if colour < 16 {
                return;
            }
            let (red, green, blue);
            if colour < 232 {
                colour -= 16;
                let step = |c: u64| u64::from(c != 0) * 0x37 + 40 * (c % 6);
                blue = step(colour);
                colour /= 6;
                green = step(colour);
                colour /= 6;
                red = u64::from(colour != 0) * 0x37 + 40 * colour;
            } else {
                red = 8 + 10 * (colour - 232);
                green = red;
                blue = red;
            }
            *attr &= !(0xff_ffff << shift);
            *attr |= true24 | ((((red << 8) + green) << 8) + blue) << shift;
        }
        let mut mixed = 0;
        let mut replace = mask & ALL;
        if mask & WEIGHT != 0 {
            replace |= WEIGHT;
        }
        if mask & FG != 0 {
            replace |= FG_MASK;
        }
        if mask & BG != 0 {
            replace |= BG_MASK;
        }
        let mut keep = !replace;
        // zsh clears the whole foreground but only the background colour.
        for (toset, set, true24, shift) in [
            (FG_MASK, FG, FG_24, FG_SHIFT),
            (BG_COL, BG, BG_24, BG_SHIFT),
        ] {
            let opacity = (mask >> shift) & 127;
            if mask & set == 0 || opacity == 0 {
                continue;
            }
            // The terminal's own colours are not known here.
            let mut a = if primary & set != 0 { primary } else { 0 };
            let mut b = if secondary & set != 0 { secondary } else { 0 };
            keep &= !toset;
            replace &= !toset;
            if self.count() == 256 {
                to_rgb(&mut a, shift, true24);
                to_rgb(&mut b, shift, true24);
            }
            if a & b & true24 != 0 {
                let mut blend = true24 | set;
                for i in [0, 8, 16] {
                    let x = (a >> (shift + i)) & 0xff;
                    let y = (b >> (shift + i)) & 0xff;
                    blend |= ((x * (100 - opacity) + y * opacity) / 100) << (shift + i);
                }
                let rgb = (
                    ((blend >> (shift + 16)) & 0xff) as u8,
                    ((blend >> (shift + 8)) & 0xff) as u8,
                    ((blend >> shift) & 0xff) as u8,
                );
                if let Some(index) = self.nearest(rgb, false) {
                    blend &= !toset;
                    blend |= set | (u64::from(index) << shift);
                }
                mixed |= blend;
            } else if opacity <= 50 {
                replace |= toset;
            } else {
                keep |= toset;
            }
        }
        (primary & replace) | (secondary & keep) | mixed
    }
}

/// Fold an SGR parameter list into a set of attributes, so that a prompt's
/// own styling is known to the attribute model.
fn apply_sgr(mut attr: u64, params: &str) -> u64 {
    let mut codes = params.split(';').map(|p| p.parse::<u64>().unwrap_or(0));
    while let Some(code) = codes.next() {
        let mut colour = |fg: bool, value: u64| {
            let (mask, set, shift) = if fg {
                (FG_MASK, FG, FG_SHIFT)
            } else {
                (BG_MASK, BG, BG_SHIFT)
            };
            attr = (attr & !mask) | set | (value << shift);
        };
        match code {
            0 => attr = 0,
            1 => attr |= BOLD,
            2 => attr |= FAINT,
            3 => attr |= ITALIC,
            4 => attr |= UNDERLINE,
            7 => attr |= STANDOUT,
            22 => attr &= !WEIGHT,
            23 => attr &= !ITALIC,
            24 => attr &= !UNDERLINE,
            27 => attr &= !STANDOUT,
            30..=37 => colour(true, code - 30),
            40..=47 => colour(false, code - 40),
            90..=97 => colour(true, code - 82),
            100..=107 => colour(false, code - 92),
            39 => attr &= !FG_MASK,
            49 => attr &= !BG_MASK,
            38 | 48 => {
                let fg = code == 38;
                match codes.next() {
                    Some(5) => colour(fg, codes.next().unwrap_or(0) & 0xff),
                    Some(2) => {
                        let mut part = || codes.next().unwrap_or(0) & 0xff;
                        let rgb = (part() << 16) | (part() << 8) | part();
                        colour(fg, rgb);
                        attr |= if fg { FG_24 } else { BG_24 };
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    attr
}

// In a rendered row, a region's attributes are held as a zero-width token in
// the form of an SGR sequence that no terminal is sent. Display::emit turns
// it into the change from whatever the terminal has.
fn token(attr: u64) -> String {
    format!("\x1b[<{attr}m")
}
fn token_value(seq: &str) -> Option<u64> {
    seq.strip_prefix("\x1b[<")?.strip_suffix('m')?.parse().ok()
}

/// The attributes in force after `text`, starting from `attr`.
fn attributes_after(mut attr: u64, text: &str) -> u64 {
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        rest = &rest[at..];
        let Some(n) = rest[2..].find(|c: char| ('@'..='~').contains(&c)) else {
            break;
        };
        let seq = &rest[..n + 3];
        if let Some(value) = token_value(seq) {
            attr = value;
        } else if seq.ends_with('m') {
            attr = apply_sgr(attr, &seq[2..seq.len() - 1]);
        }
        rest = &rest[n + 3..];
    }
    attr
}

/// Whether a row has anything but escape sequences in it.
fn has_text(mut row: &str) -> bool {
    while !row.is_empty() {
        let Some(csi) = row.strip_prefix("\x1b[") else {
            return true;
        };
        let Some(n) = csi.find(|c: char| ('@'..='~').contains(&c)) else {
            return true;
        };
        row = &csi[n + 1..];
    }
    false
}

struct Region {
    special: bool,
    range: std::ops::Range<usize>,
    attr: u64,
    mask: u64,
    layer: i64,
}
impl Region {
    fn parse(
        raw: &[u8],
        hlgroups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
        palette: &Palette,
    ) -> Option<Self> {
        let text = std::str::from_utf8(raw).ok()?;
        let text = text.strip_prefix('P').unwrap_or(text);
        let mut words = text.trim_start_matches([' ', '\t']).splitn(3, [' ', '\t']);
        let start = words.next()?.parse().ok()?;
        let end = words.next()?.parse().ok()?;
        let spec = words.next().unwrap_or("").trim_start_matches([' ', '\t']);
        let mut layer = 10;
        let (attr, mask, _) = palette.match_highlight(spec, hlgroups, Some(&mut layer), false);
        Some(Self {
            special: false,
            range: start..end,
            attr,
            mask,
            layer,
        })
    }
}

/// The layers zrefresh visits: from 0 upwards; a negative layer is not drawn.
fn region_layers(regions: &[Region]) -> Vec<i64> {
    let mut layers: Vec<i64> = regions
        .iter()
        .map(|r| r.layer)
        .filter(|&l| l >= 0)
        .collect();
    layers.sort_unstable();
    layers.dedup();
    layers
}
/// The attributes of buffer position `index`: every region covering it laid
/// over the prompt's, layer by layer from the lowest, in array order within
/// a layer (zrefresh).
fn glyph_attributes(
    regions: &[Region],
    layers: &[i64],
    palette: &Palette,
    index: usize,
    special: bool,
    base: u64,
) -> u64 {
    let mut attr = base;
    for &layer in layers {
        for region in regions.iter().filter(|r| r.layer == layer) {
            if (!region.special || special) && region.range.contains(&index) {
                attr = palette.mix(region.attr, region.mask, attr);
            }
        }
    }
    attr
}
pub(super) fn mark(c: char) -> bool {
    c != '\0' && c.width() == Some(0)
}

pub(super) fn base_char(c: char) -> bool {
    !c.is_whitespace() && c.width().is_some_and(|w| w > 0)
}

#[derive(Default)]
struct View {
    combining: bool,
    single_line: bool,
    offset: usize,
}

// Keep a column window between paints. Reserve the auto-margin cell, and
// recenter only when the cursor would cross an edge (singlerefresh).
fn single_row(
    row: &str,
    columns: usize,
    cursor: usize,
    width: usize,
    offset: &mut usize,
) -> String {
    let span = width.saturating_sub(1).max(1);
    if (*offset != 0 && cursor <= *offset) || cursor >= *offset + span {
        *offset = cursor.saturating_sub(span / 2);
    }
    let start = *offset + usize::from(*offset != 0);
    let more = columns > *offset + span;
    let stop = *offset + span - usize::from(more);
    let mut output = String::new();
    if *offset != 0 {
        output.push('<');
    }
    let mut col = 0;
    let mut rest = row;
    let mut visible = false;
    while let Some(ch) = rest.chars().next() {
        if let Some(csi) = rest.strip_prefix("\x1b[")
            && let Some(end) = csi.find(|c: char| ('@'..='~').contains(&c))
        {
            output.push_str(&rest[..end + 3]);
            rest = &rest[end + 3..];
            continue;
        }
        let n = ch.width().unwrap_or(0);
        if n > 0 {
            if col >= stop {
                break;
            }
            visible = col >= start && col + n <= stop;
            if !visible && col + n > start {
                // Do not show half of a wide character.
                output.push(' ');
            }
            col += n;
        }
        if visible {
            output.push(ch);
        }
        rest = &rest[ch.len_utf8()..];
    }
    if more && stop >= start {
        output.push('>');
    }
    output
}

impl Frame {
    fn build(
        left: &str,
        right: &str,
        buf: &[char],
        cursor: usize,
        status: &str,
        (width, height): (usize, usize),
        (regions, palette, view): (&[Region], &Palette, &mut View),
    ) -> Self {
        let width = width.max(1);
        let mut grid = Layout::new(if view.single_line { usize::MAX } else { width });
        grid.prompt(left);
        let mut pos = grid.pos();
        // Unhighlighted text keeps what the prompt left in force; a token
        // marks each change of attributes along the buffer (zrefresh's
        // base_attr and region layers).
        let base = attributes_after(0, left);
        let layers = region_layers(regions);
        let mut pen = base;
        let mut attach = false;
        for (i, c) in buf.iter().enumerate() {
            if i == cursor {
                pos = grid.pos();
            }
            if attach && mark(*c) {
                grid.glyph(*c);
                continue;
            }
            attach = view.combining && base_char(*c);
            let attr = if regions.is_empty() {
                base
            } else {
                let special = if *c == '\n' {
                    view.single_line
                } else {
                    (*c != '\t' && c.is_control()) || mark(*c)
                };
                glyph_attributes(regions, &layers, palette, i, special, base)
            };
            if attr != pen {
                grid.rows.last_mut().unwrap().push_str(&token(attr));
                pen = attr;
            }
            if mark(*c) {
                let digits = if *c as u32 > 0xffff { 8 } else { 4 };
                grid.prompt(&format!("<{:0digits$x}>", *c as u32));
            } else if view.single_line && *c == '\n' {
                grid.prompt("\\n");
            } else {
                grid.glyph(*c);
            }
        }
        if cursor >= buf.len() {
            pos = grid.pos();
        }
        if view.single_line {
            let row = single_row(
                grid.rows.last().unwrap(),
                grid.col,
                pos.1,
                width,
                &mut view.offset,
            );
            return Self {
                width,
                right: None,
                rows: vec![row],
                cursor: (0, pos.1 - view.offset),
            };
        }
        view.offset = 0;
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
                if attributes_after(pen, &r.rows[0]) != pen {
                    grid.rows[0].push_str(&token(pen));
                }
            }
        }
        while grid.rows.len() <= pos.0 {
            grid.newline();
        }
        if !status.is_empty() {
            grid.newline();
            if attributes_after(0, &grid.rows.concat()) != 0 {
                grid.rows.last_mut().unwrap().push_str(&token(0));
            }
            grid.prompt(status);
        }
        // Each row states the attributes it starts with, so that a row can be
        // repainted, or kept, on its own.
        let mut state = 0;
        for row in &mut grid.rows {
            let start = state;
            state = attributes_after(state, row);
            if start != 0 && !row.starts_with("\x1b[<") && has_text(row) {
                row.insert_str(0, &token(start));
            }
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
    /// A message about ^D is still on the screen under the prompt.
    pub message_below: bool,
    view: View,
    last: Frame,
    regions: Vec<Region>,
    pub(super) at: (usize, usize),
    /// Columns of the terminal the cursor was last painted for.
    margin: usize,
    /// Automargin pending wrap (xterm am+xn). The next graphic lands at `at`;
    /// a carriage return would remain on the previous row.
    wrap_pending: bool,
    palette: Palette,
    /// The attributes the terminal has, as zsh's txtcurrentattrs.
    pen: u64,
    /// The line's first paint has reset the attributes (zsh's resetneeded).
    reset: bool,
    /// The line was on the screen before and is painted anew.
    repaint: bool,
}
impl Display {
    /// For a line whose place on the screen was cleared or moved.
    pub(super) fn repainted() -> Self {
        Self {
            repaint: true,
            ..Default::default()
        }
    }
    pub(super) fn set_view(&mut self, combining: bool, single_line: bool) {
        self.view.combining = combining;
        self.view.single_line = single_line;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_regions(&mut self, regions: &[Vec<u8>]) {
        self.set_regions_with(regions, None, &Palette::default());
    }
    pub fn set_regions_with(
        &mut self,
        regions: &[Vec<u8>],
        hlgroups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
        palette: &Palette,
    ) {
        if self.palette != *palette {
            self.palette = palette.clone();
        }
        self.regions = regions
            .iter()
            .filter_map(|raw| Region::parse(raw, hlgroups, palette))
            .collect();
    }
    /// Special characters have their own layer. Keep one predicate
    /// instead of making a separate region for every control character.
    pub(super) fn set_special(
        &mut self,
        groups: Option<&std::collections::BTreeMap<Vec<u8>, Vec<u8>>>,
    ) {
        if let Some(spec) = self.palette.context("special") {
            let mut layer = 30;
            let (attr, mask, _) =
                self.palette
                    .match_highlight(spec, groups, Some(&mut layer), false);
            self.regions.push(Region {
                range: 0..usize::MAX,
                special: true,
                layer,
                attr,
                mask,
            });
        }
    }
    /// Change the terminal's attributes to `attr`, writing only what differs.
    fn apply(&mut self, out: &mut String, attr: u64) {
        out.push_str(&self.palette.transition(self.pen, attr));
        self.pen = attr;
    }
    /// Write rendered row text: tokens become attribute changes, and a
    /// prompt's own sequences are sent as they are and followed.
    fn emit(&mut self, out: &mut String, mut text: &str) {
        while let Some(at) = text.find("\x1b[") {
            out.push_str(&text[..at]);
            text = &text[at..];
            let Some(n) = text[2..].find(|c: char| ('@'..='~').contains(&c)) else {
                break;
            };
            let seq = &text[..n + 3];
            if let Some(attr) = token_value(seq) {
                self.apply(out, attr);
            } else {
                out.push_str(seq);
                if seq.ends_with('m') {
                    self.pen = apply_sgr(self.pen, &seq[2..seq.len() - 1]);
                }
            }
            text = &text[n + 3..];
        }
        out.push_str(text);
    }
    /// Note that the terminal's attributes were just reset by other output.
    pub fn attributes_reset(&mut self) {
        self.pen = 0;
        self.reset = true;
    }
    /// Turn the attributes off before other output (trashzle, tcoutclear).
    pub fn reset_attributes(&mut self, term: &mut dyn Terminal) -> io::Result<()> {
        let mut out = String::new();
        self.apply(&mut out, 0);
        if out.is_empty() {
            return Ok(());
        }
        term.write(out.as_bytes())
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
            (&self.regions, &self.palette, &mut self.view),
        );
        if self.margin != next.width {
            self.wrap_pending = false;
        }
        self.margin = next.width;
        let mut out = String::new();
        if !self.reset {
            // A line's first paint starts from no attributes at all.
            out.push_str("\x1b[0m");
            self.pen = 0;
            self.reset = true;
        }
        if self.message_below && !self.last.rows.is_empty() && next.rows.len() > 1 {
            out.push_str("\r\n\x1b[J");
            self.at = (self.at.0 + 1, 0);
            self.message_below = false;
        }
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
            if self.last.width == next.width
                && let Some(old) = self.last.rows.get(i)
                && (line.contains('\x1b') || old.contains('\x1b'))
            {
                // Advance only over whole, identical SGR sequences; the edit
                // point's attributes are set from the row before writing.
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
                if old_width == end_col
                    && let Some((bytes, cols, _)) =
                        styled_suffix(&line[..prefix], &old[prefix..], &line[prefix..])
                {
                    end -= bytes;
                    end_col -= cols;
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
            // A changed accent must repaint its base even when the base
            // itself was in the common prefix.
            if self.last.rows.get(i).is_some_and(|old| {
                old[prefix..].starts_with(mark) || line[prefix..].starts_with(mark)
            }) {
                for c in line[..prefix].chars().rev() {
                    prefix -= c.len_utf8();
                    if !mark(c) {
                        col = col.saturating_sub(c.width().unwrap_or(0));
                        break;
                    }
                }
            }
            let consume_wrap = self.wrap_pending && self.at.0 == i;
            if consume_wrap {
                // The first graphic of this row completes the pending wrap.
                prefix = 0;
                col = 0;
                end = line.len();
                end_col = metrics.col;
            } else {
                self.go(&mut out, (i, col));
            }
            // Rows state their own starting attributes, so the edit point's
            // follow from the row alone.
            if prefix < end {
                self.apply(&mut out, attributes_after(0, &line[..prefix]));
            }
            if self.mark_right
                && i == 0
                && self.last.rows.is_empty()
                && let Some((body, start)) = next.right
                && prefix <= body
                && start < end
            {
                // Keep the marker out of the cached cells. Save the input
                // position while drawing a right prompt beside an empty line.
                self.emit(&mut out, &line[prefix..body]);
                let save = buf.is_empty() && next.cursor.0 == 0 && status.is_empty();
                if save {
                    out.push_str("\x1b7");
                }
                self.emit(&mut out, &line[body..start]);
                out.push_str("\x1b]133;P;k=r\x1b\\");
                self.emit(&mut out, &line[start..end]);
                if save {
                    out.push_str("\x1b8");
                    self.at = next.cursor;
                    continue;
                }
            } else {
                self.emit(&mut out, &line[prefix..end]);
            }
            self.note_end(i, end_col, end_col > col);
            let fresh = self.repaint && self.last.rows.is_empty();
            if metrics.col < next.width && (fresh || old_width > metrics.col) {
                // Clear with no attributes in force (tcoutclear). zsh clears
                // the rest of a repainted row too. It is blank here, but what
                // a widget prints next must not look like its last character.
                // A line's first paint is of the empty line in zsh, so text
                // that a hook adds before it leaves the attributes on (X04).
                self.apply(&mut out, 0);
                if old_width > metrics.col {
                    out.push_str("\x1b[K");
                }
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
        self.apply(&mut out, 0);
        self.reset = false;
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
    /// Go back to where the prompt started, with the message still below it.
    pub fn rewind(&mut self, term: &mut dyn Terminal) -> io::Result<()> {
        let mut out = String::new();
        self.apply(&mut out, 0);
        self.go(&mut out, (0, 0));
        term.write(out.as_bytes())
    }
    /// Leave the line as trashzle does: attributes off where the cursor is,
    /// then down past the last row with a carriage return before the newline.
    pub fn finish(&mut self, term: &mut dyn Terminal) -> io::Result<()> {
        let mut out = String::new();
        self.apply(&mut out, 0);
        self.reset = false;
        if self.wrap_pending {
            out.push_str("\r\n");
            self.wrap_pending = false;
        }
        let last = self.last.rows.len().saturating_sub(1);
        let row = self.at.0;
        if row != last {
            let _ = write!(
                out,
                "\x1b[{}{}",
                row.abs_diff(last),
                if row > last { 'A' } else { 'B' }
            );
        }
        out.push_str("\r\r\n");
        if self.message_below {
            out.push_str("\x1b[J");
        }
        self.at = (last + 1, 0);
        term.write(out.as_bytes())
    }
}

#[cfg(test)]
#[test]
fn default_highlight_preserves_cells_and_resets_an_active_prompt() {
    let palette = Palette::default();
    let plain = |left, regions: &[Region]| {
        Frame::build(
            left,
            "",
            &['a', 'b'],
            2,
            "",
            (20, 2),
            (regions, &palette, &mut View::default()),
        )
        .rows
    };
    let red = || Region::parse(b"0 1 fg=red", None, &palette).unwrap();
    let none = || Region::parse(b"1 2 none", None, &palette).unwrap();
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
    assert_eq!(p.expand("%s%u%s"), "\x1b[27m\x1b[24m\x1b[27m");
    assert_eq!(p.expand("%U%Ux%u%b"), "\x1b[4m\x1b[4mx\x1b[24m\x1b[0m");
    assert_eq!(p.expand("%B%H%B"), "\x1b[1m\x1b[0m\x1b[1m");
}

#[test]
fn prompt_directory_keeps_slash_under_root_and_counts_path_parts() {
    let root_child = Prompt {
        cwd: "/tmp",
        ..Default::default()
    };
    for escape in ["%C", "%c", "%.", "%1d", "%1~", "%1/"] {
        assert_eq!(root_child.expand(escape), "/tmp", "{escape}");
    }

    let deeper = Prompt {
        cwd: "/usr/lib",
        ..Default::default()
    };
    assert_eq!(deeper.expand("%C"), "lib");
    assert_eq!(deeper.expand("%-1C"), "/usr");
    assert_eq!(deeper.expand("%0C"), "lib");
    assert_eq!(deeper.expand("%2C"), "/usr/lib");
    assert_eq!(deeper.expand("%/"), "/usr/lib");

    let only_root = Prompt {
        cwd: "/",
        ..Default::default()
    };
    assert_eq!(only_root.expand("%C"), "/");

    let under_home = Prompt {
        cwd: "/home/me/tmp",
        home: "/home/me",
        ..Default::default()
    };
    assert_eq!(under_home.expand("%c"), "tmp");
    assert_eq!(under_home.expand("%1~"), "tmp");
    assert_eq!(under_home.expand("%-1~"), "~");

    let named = Prompt {
        cwd: "/work/tree/src",
        named: Some((b"proj", "/work/tree".len())),
        home: "/home",
        ..Default::default()
    };
    assert_eq!(named.expand("%c"), "src");
    assert_eq!(named.expand("%2~"), "~proj/src");

    let drive = Prompt {
        cwd: "C:/tmp",
        ..Default::default()
    };
    assert_eq!(drive.expand("%C"), "C:/tmp");
    assert_eq!(drive.expand("%c"), "C:/tmp");

    let source = Prompt {
        source: "/home/me/bin/zsh",
        script: "/home/me/bin/zsh",
        ..Default::default()
    };
    assert_eq!(source.expand("%2x"), "bin/zsh");
    assert_eq!(source.expand("%-1x"), "/home");
    assert_eq!(source.expand("%2N"), "bin/zsh");
    assert_eq!(source.expand("%-1N"), "/home");
}

// Captured writes are applied to an xterm-style automargin with the eat-newline
// glitch: a graphic in the last column arms a pending wrap, and the next graphic
// continues on the following row. A carriage return cancels that wrap.
#[derive(Clone, PartialEq, Eq, Debug)]
struct PaintCell {
    ch: char,
    style: String,
}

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

struct Screen {
    width: usize,
    rows: Vec<Vec<PaintCell>>,
    row: usize,
    col: usize,
    pending: bool,
    style: String,
    pen: Pen,
    height: Option<usize>,
}

impl Screen {
    fn new(width: usize) -> Self {
        Self {
            width,
            rows: Vec::new(),
            row: 0,
            col: 0,
            pending: false,
            style: String::new(),
            pen: Pen::default(),
            height: None,
        }
    }
    fn ensure(&mut self, row: usize) {
        while self.rows.len() <= row {
            self.rows.push(vec![PaintCell::blank(); self.width.max(1)]);
        }
    }
    fn next_row(&mut self) {
        self.row += 1;
        if self.height == Some(self.row) {
            self.ensure(self.row - 1);
            self.rows.remove(0);
            self.row -= 1;
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\u{1b}' {
                match chars.next() {
                    Some('[') => {}
                    Some(']' | 'P' | 'X' | '^' | '_') => {
                        while let Some(c) = chars.next() {
                            if c == '\x07' || c == '\x1b' && chars.next_if_eq(&'\\').is_some() {
                                break;
                            }
                        }
                        continue;
                    }
                    Some('(' | ')') => {
                        chars.next();
                        continue;
                    }
                    _ => continue,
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
                self.next_row();
                self.ensure(self.row);
                continue;
            }
            if matches!(ch, '\t' | '\x08') {
                self.col = if ch == '\t' {
                    ((self.col / 8 + 1) * 8).min(self.width - 1)
                } else {
                    self.col.saturating_sub(1)
                };
                self.pending = false;
                continue;
            }
            let width = ch.width().unwrap_or(0);
            if width == 0 {
                continue;
            }
            if self.pending {
                self.next_row();
                self.col = 0;
                self.pending = false;
            }
            if self.col > 0 && self.col + width > self.width {
                self.next_row();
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
        let mut args = params.split(';');
        let count =
            |s: Option<&str>| s.and_then(|s| s.parse::<u16>().ok()).unwrap_or(1).max(1) as usize;
        let n = count(args.next());
        let max_row = self.height.unwrap_or(usize::MAX) - 1;
        match cmd {
            'm' => {
                self.pen.sgr(params);
                self.style = self.pen.canonical();
            }
            'J' if params == "2" => self.rows.clear(),
            'K' => {
                self.col = self.col.min(self.width - 1);
                self.pending = false;
                self.ensure(self.row);
                let range = match params {
                    "1" => 0..self.col + 1,
                    "2" => 0..self.width,
                    _ => self.col..self.width,
                };
                self.rows[self.row][range].fill(PaintCell::blank());
            }
            'H' | 'f' => {
                self.row = (n - 1).min(max_row);
                self.col = (count(args.next()) - 1).min(self.width - 1);
                self.pending = false;
            }
            'A' | 'B' | 'C' | 'D' | 'E' | 'F' | 'G' | 'd' => {
                self.col = self.col.min(self.width - 1);
                self.pending = false;
                match cmd {
                    'A' | 'F' => self.row = self.row.saturating_sub(n),
                    'B' | 'E' => self.row = (self.row + n).min(max_row),
                    'C' => self.col = (self.col + n).min(self.width - 1),
                    'D' => self.col = self.col.saturating_sub(n),
                    'G' => self.col = (n - 1).min(self.width - 1),
                    'd' => self.row = (n - 1).min(max_row),
                    _ => unreachable!(),
                }
                if matches!(cmd, 'E' | 'F') {
                    self.col = 0;
                }
                self.ensure(self.row);
            }
            _ => {}
        }
    }

    #[cfg(test)]
    fn cursor(&self) -> (usize, usize) {
        if self.pending {
            (self.row + 1, 0)
        } else {
            (self.row, self.col)
        }
    }
}

/// Replay a console transcript and render the rows between two capture markers.
pub fn replay_screen(transcript: &[u8], marker: &str, styled: bool) -> io::Result<String> {
    let text = std::str::from_utf8(transcript).map_err(io::Error::other)?;
    let (prefix, after) = text
        .split_once(marker)
        .ok_or_else(|| io::Error::other("missing opening screen marker"))?;
    let (body, _) = after
        .split_once(marker)
        .ok_or_else(|| io::Error::other("missing closing screen marker"))?;
    let mut screen = Screen::new(80);
    screen.height = Some(24);
    screen.feed(prefix.as_bytes());
    screen.feed(marker.as_bytes());
    screen.rows.clear();
    screen.feed(body.as_bytes());

    let mut out = String::new();
    for row in screen.rows.iter().take(screen.row) {
        let Some(end) = row
            .iter()
            .rposition(|cell| cell.ch != '\0' && cell.ch != ' ')
        else {
            continue;
        };
        let mut style = "";
        if styled {
            out.push_str("0m");
        }
        let mut wide = 0;
        for cell in &row[..=end] {
            if wide != 0 {
                wide -= 1;
                continue;
            }
            if styled && cell.style != style {
                // Keep independent SGR parameters together with their colour.
                let split = |s: &str| {
                    let mut rest = s;
                    let mut parts = Vec::new();
                    while !rest.is_empty() {
                        let length = match rest.split(';').next().unwrap() {
                            "38" | "48" if rest.as_bytes().get(3) == Some(&b'2') => 5,
                            "38" | "48" => 3,
                            _ => 1,
                        };
                        let end = rest
                            .match_indices(';')
                            .nth(length - 1)
                            .map_or(rest.len(), |(i, _)| i);
                        parts.push(rest[..end].to_owned());
                        rest = rest.get(end + 1..).unwrap_or_default();
                    }
                    parts
                };
                let old = split(style);
                let new = split(&cell.style);
                let reset = old.iter().any(|code| {
                    !new.contains(code)
                        && !new.iter().any(|next| {
                            let channel = |code: &str| match code.as_bytes().first() {
                                Some(b'3' | b'9') if code.len() > 1 => 1,
                                Some(b'4') if code.len() > 1 => 2,
                                _ => 0,
                            };
                            channel(code) != 0 && channel(code) == channel(next)
                        })
                });
                if reset {
                    out.push_str("0m");
                }
                for code in new {
                    if reset || !old.contains(&code) {
                        write_screen_sgr(&mut out, &code);
                    }
                }
                style = &cell.style;
            }
            let ch = if cell.ch == '\0' { ' ' } else { cell.ch };
            out.push(ch);
            wide = ch.width().unwrap_or(1).saturating_sub(1);
        }
        out.push('\n');
    }
    Ok(out)
}

// The suite renders indexed colours with its custom zle_highlight text.
fn write_screen_sgr(out: &mut String, code: &str) {
    let index = match code.as_bytes() {
        [b'3' | b'4', digit] => Some(digit - b'0'),
        _ => code
            .strip_prefix("38;5;")
            .or_else(|| code.strip_prefix("48;5;"))
            .and_then(|index| index.parse().ok()),
    };
    if let Some(index) = index {
        let prefix = if code.starts_with('3') {
            "CDE|3"
        } else {
            "BCDE|4"
        };
        let _ = write!(out, "{prefix}{index}|");
    } else {
        let _ = write!(out, "{code}m");
    }
}

#[cfg(test)]
struct Grid {
    rows: Vec<Vec<PaintCell>>,
    cursor: (usize, usize),
}

/// What a cell shows, however the sequences that set it were split: written
/// in a fixed order, with a palette colour below 8 as 3N/4N.
#[derive(Clone, Default)]
struct Pen {
    flags: [bool; 5],
    fg: Option<String>,
    bg: Option<String>,
}

impl Pen {
    const CODES: [&str; 5] = ["1", "2", "3", "4", "7"];
    fn colour(fg: bool, index: u32) -> String {
        match (index, fg) {
            (0..8, true) => format!("3{index}"),
            (0..8, false) => format!("4{index}"),
            (_, true) => format!("38;5;{index}"),
            (_, false) => format!("48;5;{index}"),
        }
    }
    fn sgr(&mut self, params: &str) {
        let mut codes = params.split(';').map(|p| p.parse::<u32>().unwrap_or(0));
        while let Some(code) = codes.next() {
            match code {
                0 => *self = Self::default(),
                22 => self.flags[..2].fill(false),
                23 => self.flags[2] = false,
                24 => self.flags[3] = false,
                27 => self.flags[4] = false,
                30..=37 => self.fg = Some(Self::colour(true, code - 30)),
                90..=97 => self.fg = Some(Self::colour(true, code - 82)),
                40..=47 => self.bg = Some(Self::colour(false, code - 40)),
                100..=107 => self.bg = Some(Self::colour(false, code - 92)),
                39 => self.fg = None,
                49 => self.bg = None,
                38 | 48 => {
                    let fg = code == 38;
                    let value = match codes.next() {
                        Some(5) => Self::colour(fg, codes.next().unwrap_or(0)),
                        Some(2) => {
                            let rgb: Vec<String> = (0..3)
                                .map(|_| codes.next().unwrap_or(0).to_string())
                                .collect();
                            format!("{code};2;{}", rgb.join(";"))
                        }
                        _ => continue,
                    };
                    *if fg { &mut self.fg } else { &mut self.bg } = Some(value);
                }
                _ => {
                    if let Some(i) = Self::CODES.iter().position(|c| *c == code.to_string()) {
                        self.flags[i] = true;
                    }
                }
            }
        }
    }
    /// Lay a highlight specification over this pen, in order.
    #[cfg(test)]
    fn highlight(&mut self, spec: &str) {
        const NAMES: [&str; 8] = [
            "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
        ];
        for word in spec.split(',') {
            if let Some((kind, value)) = word.split_once('=') {
                let index = NAMES
                    .iter()
                    .position(|n| *n == value)
                    .map(|n| n as u32)
                    .or_else(|| value.parse().ok());
                match (kind, index) {
                    ("fg", Some(n)) => self.fg = Some(Self::colour(true, n)),
                    ("bg", Some(n)) => self.bg = Some(Self::colour(false, n)),
                    ("memo", _) => {}
                    _ => return,
                }
                continue;
            }
            match word {
                "bold" => self.flags[..2].copy_from_slice(&[true, false]),
                "faint" => self.flags[..2].copy_from_slice(&[false, true]),
                "italic" => self.flags[2] = true,
                "underline" => self.flags[3] = true,
                "standout" => self.flags[4] = true,
                _ => return,
            }
        }
    }
    fn canonical(&self) -> String {
        let mut parts: Vec<String> = Self::CODES
            .iter()
            .zip(self.flags)
            .filter(|(_, on)| *on)
            .map(|(c, _)| (*c).to_owned())
            .collect();
        parts.extend(self.fg.clone());
        parts.extend(self.bg.clone());
        parts.join(";")
    }
}

/// Every region covering the index, laid over each other in array order.
#[cfg(test)]
fn winning_style(regions: &[&str], index: usize) -> String {
    let mut pen = Pen::default();
    for spec in regions {
        let mut words = spec.split_ascii_whitespace();
        let (Some(start), Some(end), Some(style)) = (words.next(), words.next(), words.next())
        else {
            continue;
        };
        let (Ok(start), Ok(end)) = (start.parse::<usize>(), end.parse::<usize>()) else {
            continue;
        };
        if (start..end).contains(&index) {
            pen.highlight(style);
        }
    }
    pen.canonical()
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
                // Leaving the line turns the attributes off.
                let mut term = FakeTerm {
                    size: (width, 8),
                    output: Vec::new(),
                };
                display.finish(&mut term).unwrap();
                screen.feed(&term.output);
                assert_eq!(
                    screen.style, "",
                    "{text:?} never resets style: {bytes:?} {:?}",
                    term.output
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

#[test]
fn highlight_writes_only_attribute_changes_as_zsh() {
    let truecolor = Palette::default();
    let mut codes = Palette::new(None, false, Some(256));
    codes.set_codes(&[
        b"fg_start_code:CDE|3".to_vec(),
        b"fg_end_code:|".to_vec(),
        b"bg_start_code:BCDE|4".to_vec(),
        b"bg_end_code:|".to_vec(),
    ]);
    let mut near = codes.clone();
    near.near = Some(NearColor::Colors256);
    let mut custom_rgb = codes.clone();
    custom_rgb.truecolor = true;
    let cases: &[(&Palette, &str, &[&str], &str)] = &[
        (
            &codes,
            "true word2 word3",
            &["2 3 standout"],
            "tr\x1b[7mu\x1b[0me word2 word3",
        ),
        (&codes, "true", &["0 4 fg=green"], "CDE|32|true"),
        (
            &custom_rgb,
            "true",
            &["0 4 fg=#040810"],
            "\x1b[38;2;4;8;16mtrue",
        ),
        (&near, "true", &["0 4 fg=#040810"], "CDE|3232|true"),
        (
            &near,
            "true",
            &["0 4 fg=#000000,bg=#ffffff"],
            "CDE|316|BCDE|4231|true",
        ),
        (
            &codes,
            "true",
            &["0 4 fg=green", "1 2 fg=red"],
            "CDE|32|tCDE|31|rCDE|32|ue",
        ),
        (
            &custom_rgb,
            "true",
            &["0 4 fg=#00cc00", "1 2 fg=#cc0000"],
            "\x1b[38;2;0;204;0mt\x1b[38;2;204;0;0mr\x1b[38;2;0;204;0mue",
        ),
        (
            &near,
            "true",
            &["0 4 fg=#00cc00", "1 2 fg=#cc0000"],
            "CDE|340|tCDE|3160|rCDE|340|ue",
        ),
        (
            &codes,
            ": abcde",
            &["3 4 fg=149,opacity=80", "5 6 fg=182,opacity=49"],
            ": aCDE|3149|b\x1b[0mcde",
        ),
        // The later attribute wins; an unknown one ends the list.
        (
            &truecolor,
            ": abcde",
            &["2 5 faint,bold"],
            ": \x1b[1mabc\x1b[0mde",
        ),
        (
            &truecolor,
            ": abcde",
            &["2 5 faint,unknown,bold"],
            ": \x1b[2mabc\x1b[0mde",
        ),
        (
            &truecolor,
            ": abcd",
            &["2 5 bold", "3 4 nobold"],
            ": \x1b[1ma\x1b[0mb\x1b[1mc\x1b[0md",
        ),
        (
            &truecolor,
            ": abcdefg",
            &["2 5 faint,layer=14", "3 4 bold,layer=12"],
            ": \x1b[2mabc\x1b[0mdefg",
        ),
        // Only the colour changes; no reset between runs.
        (
            &truecolor,
            "true",
            &["0 4 fg=green", "1 2 fg=red"],
            "\x1b[32mt\x1b[31mr\x1b[32mue",
        ),
        (
            &truecolor,
            "ab",
            &["0 2 fg=196,underline"],
            "\x1b[4m\x1b[38;5;196mab",
        ),
        (
            &truecolor,
            "abc",
            &["0 2 underline", "0 1 standout"],
            "\x1b[7m\x1b[4ma\x1b[27m\x1b[4mb\x1b[0mc",
        ),
        (
            &truecolor,
            ": abcde",
            &[
                "2 7 bg=#d5e7c2,fg=#00005f,bold",
                "4 6 bg=#e0ff50,fg=#e00020,opacity=60/40",
            ],
            ": \x1b[1m\x1b[38;2;0;0;95m\x1b[48;2;213;231;194mab\
             \x1b[38;2;134;0;57m\x1b[48;2;217;240;148mcd\
             \x1b[38;2;0;0;95m\x1b[48;2;213;231;194me",
        ),
        // zle_highlight codes; without truecolor a blend takes a palette entry.
        (
            &codes,
            ": abc",
            &["2 4 fg=230", "3 5 fg=132,opacity=50%"],
            ": CDE|3230|aCDE|3181|bCDE|3132|c",
        ),
        (
            &codes,
            ": abcde",
            &[
                "3 4 fg=149,opacity=80",
                "5 6 fg=182,opacity=49",
                "6 7 bg=#000000",
            ],
            ": aCDE|3149|b\x1b[0mcdBCDE|416|e",
        ),
    ];
    for &(palette, text, regions, want) in cases {
        let mut display = Display::default();
        let raw: Vec<Vec<u8>> = regions.iter().map(|r| r.as_bytes().to_vec()).collect();
        display.set_regions_with(&raw, None, palette);
        let mut term = FakeTerm {
            size: (40, 8),
            output: Vec::new(),
        };
        let chars: Vec<char> = text.chars().collect();
        display
            .draw(&mut term, "", "", &chars, chars.len(), "")
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&term.output),
            format!("\x1b[0m{want}"),
            "{regions:?}"
        );
        // Leaving the line: attributes off, then a carriage return and newline.
        let mut term = FakeTerm {
            size: (40, 8),
            output: Vec::new(),
        };
        display.finish(&mut term).unwrap();
        // A last glyph outside every region has left no attributes on.
        let plain_end = regions
            .iter()
            .all(|r| r.split(' ').nth(1).and_then(|e| e.parse::<usize>().ok()) < Some(chars.len()));
        let reset = if plain_end { "" } else { "\x1b[0m" };
        assert_eq!(
            String::from_utf8_lossy(&term.output),
            format!("{reset}\r\r\n"),
            "{regions:?}"
        );
    }
}

#[test]
fn a_repainted_row_leaves_no_attributes_for_what_is_printed_next() {
    let draw = |display: &mut Display, text: &str| {
        display.set_regions(&[b"1 2 bold".to_vec()]);
        let mut term = FakeTerm {
            size: (40, 8),
            output: Vec::new(),
        };
        let chars: Vec<char> = text.chars().collect();
        display
            .draw(&mut term, "", "", &chars, chars.len(), "")
            .unwrap();
        String::from_utf8(term.output).unwrap()
    };
    // zsh 5.9.3 writes the same and a clear to the end of the row.
    let mut display = Display::repainted();
    assert_eq!(draw(&mut display, "d/"), "\x1b[0md\x1b[1m/\x1b[0m");
    // The first paint, and text added to a row that is there, clear nothing.
    let mut display = Display::default();
    assert_eq!(draw(&mut display, "d/"), "\x1b[0md\x1b[1m/");
    let mut display = Display::repainted();
    draw(&mut display, "");
    assert_eq!(draw(&mut display, "d/"), "d\x1b[1m/");
}
