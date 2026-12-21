//! Buffered VT windows. Subwindows address a rectangle in their root's grid.
use super::*;
use crate::zle::{Console, Input, Terminal};
use std::{
    io::{IsTerminal, Read},
    sync::Mutex,
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthChar;

const ATTRS: [&str; 6] = ["blink", "bold", "dim", "reverse", "standout", "underline"];
const COLORS: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];
const LIMIT: usize = 1_048_576;

fn array(items: impl IntoIterator<Item = impl ToString>) -> Data {
    Data::Array(
        items
            .into_iter()
            .map(|s| s.to_string().into_bytes())
            .collect(),
    )
}
pub(super) fn attributes() -> Data {
    array(ATTRS)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Color {
    #[default]
    Default,
    Named(u8),
    Index(u8),
}
impl Color {
    fn parse(s: &str) -> Option<Self> {
        if s == "default" {
            Some(Self::Default)
        } else if let Some(i) = COLORS.iter().position(|&c| c == s) {
            Some(Self::Named(i as u8))
        } else {
            s.parse().ok().filter(|&i| i < 255).map(Self::Index)
        }
    }
    fn name(self) -> String {
        match self {
            Self::Default => "default".into(),
            Self::Named(i) => COLORS[i as usize].into(),
            Self::Index(i) => i.to_string(),
        }
    }
    fn sgr(self, base: u8) -> String {
        match self {
            Self::Default => (base + 9).to_string(),
            Self::Named(i) => (base + i).to_string(),
            Self::Index(i) => format!("{};5;{i}", base + 8),
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    fg: Color,
    bg: Color,
    bits: u8,
}
impl Style {
    fn set(&mut self, s: &str) -> Option<()> {
        if let Some((fg, bg)) = s.split_once('/') {
            self.fg = Color::parse(fg)?;
            self.bg = Color::parse(bg)?;
        } else {
            let name = s.strip_prefix(['+', '-']).unwrap_or(s);
            let bit = 1 << ATTRS.iter().position(|&a| a == name)?;
            if s.starts_with('-') {
                self.bits &= !bit
            } else {
                self.bits |= bit
            }
        }
        Some(())
    }
    fn sgr(self) -> String {
        let mut s = format!("\x1b[0;{};{}", self.fg.sgr(30), self.bg.sgr(40));
        for (i, code) in [";5", ";1", ";2", ";7", ";7", ";4"].iter().enumerate() {
            if self.bits & (1 << i) != 0 {
                s.push_str(code)
            }
        }
        s + "m"
    }
}
#[derive(Clone, Copy)]
struct Cell {
    ch: char,
    style: Style,
}
impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: Style::default(),
        }
    }
}
impl Cell {
    fn query(self) -> Data {
        let s = self.style;
        let mut v = vec![
            self.ch.to_string(),
            format!("{}/{}", s.fg.name(), s.bg.name()),
        ];
        for (i, a) in ATTRS.iter().enumerate() {
            if s.bits & (1 << i) != 0 {
                v.push(a.to_string())
            }
        }
        array(v)
    }
}

#[derive(Clone, Default)]
struct Window {
    name: String,
    parent: Option<String>,
    root: String,
    top: usize,
    left: usize,
    h: usize,
    w: usize,
    y: usize,
    x: usize,
    blank: Cell,
    style: Style,
    scroll: bool,
    timeout: i32,
    dirty: bool,
}
#[derive(Clone)]
struct Grid {
    top: usize,
    left: usize,
    stride: usize,
    cells: Vec<Cell>,
}
impl Grid {
    fn new(win: &Window) -> Self {
        Self {
            top: win.top,
            left: win.left,
            stride: win.w,
            cells: vec![win.blank; win.h * win.w],
        }
    }
    fn start(&self, w: &Window, y: usize) -> usize {
        (w.top - self.top + y) * self.stride + w.left - self.left
    }
    fn row(&mut self, w: &Window, y: usize) -> &mut [Cell] {
        let start = self.start(w, y);
        &mut self.cells[start..start + w.w]
    }
    fn scroll(&mut self, w: &Window, n: i32) {
        let count = (n.unsigned_abs() as usize).min(w.h);
        for i in 0..w.h {
            let y = if n >= 0 { i } else { w.h - 1 - i };
            if i + count >= w.h {
                self.row(w, y).fill(w.blank)
            } else {
                let src = self.start(w, if n >= 0 { y + count } else { y - count });
                let dst = self.start(w, y);
                self.cells.copy_within(src..src + w.w, dst)
            }
        }
    }
    fn put(&mut self, w: &mut Window, ch: char, advance: bool) -> bool {
        let width = ch.width().unwrap_or(0);
        match ch {
            '\n' if advance => {
                self.row(w, w.y)[w.x..].fill(w.blank);
                w.x = w.w
            }
            '\r' if advance => {
                w.x = 0;
                return true;
            }
            '\x08' if advance => {
                w.x = w.x.saturating_sub(1);
                return true;
            }
            '\t' if advance => return (0..8 - w.x % 8).all(|_| self.put(w, ' ', true)),
            _ if width == 0 || w.x + width > w.w => return false,
            _ => {
                let row = self.row(w, w.y);
                if w.x > 0 && row[w.x].ch == '\0' {
                    row[w.x - 1] = w.blank
                }
                if w.x + width < w.w && row[w.x + width].ch == '\0' {
                    row[w.x + width] = w.blank
                }
                row[w.x] = Cell {
                    ch: if ch == ' ' { w.blank.ch } else { ch },
                    style: w.style,
                };
                if width == 2 {
                    row[w.x + 1] = Cell {
                        ch: '\0',
                        style: w.style,
                    }
                }
                if !advance {
                    return true;
                }
                w.x += width;
            }
        }
        if w.x == w.w {
            if w.y + 1 < w.h {
                w.y += 1
            } else if w.scroll {
                self.scroll(w, 1)
            } else {
                w.x -= 1;
                return false;
            }
            w.x = 0;
        }
        true
    }
    fn draw(&mut self, w: &Window, out: &mut String) {
        let mut style = None;
        for y in 0..w.h {
            out.push_str(&format!("\x1b[{};{}H", w.top + y + 1, w.left + 1));
            for (x, c) in self.row(w, y).iter().enumerate() {
                if c.ch == '\0' && x > 0 {
                    continue;
                }
                if style != Some(c.style) {
                    out.push_str(&c.style.sgr());
                    style = Some(c.style)
                }
                out.push(
                    if c.ch == '\0' || (x + 1 == w.w && c.ch.width() == Some(2)) {
                        ' '
                    } else {
                        c.ch
                    },
                );
            }
        }
        out.push_str("\x1b[0m");
    }
}

#[derive(Clone, Default)]
pub(super) struct Screen {
    windows: Vec<Window>,
    grids: BTreeMap<String, Grid>,
    active: bool,
    redraw: bool,
    console: Option<Arc<Mutex<Console>>>,
    motion: bool,
    delay: u32,
    press: Option<(u32, Instant)>,
    clicks: Option<([u32; 3], Instant, usize)>,
    pending: std::collections::VecDeque<u8>,
}
impl Screen {
    pub(super) fn names(&self) -> Data {
        array(self.windows.iter().map(|w| &w.name))
    }
    fn index(&self, name: &str) -> Option<usize> {
        self.windows.iter().position(|w| w.name == name)
    }
    fn add(&mut self, name: &str, dims: [usize; 4], parent: Option<&str>) -> Option<()> {
        let [mut h, mut w, top, left] = dims;
        if name.is_empty()
            || name.len() > 256
            || self.windows.len() >= 1024
            || self.index(name).is_some()
        {
            return None;
        }
        let mut root = name.to_owned();
        if !self.windows.is_empty() {
            let p = &self.windows[self.index(parent.unwrap_or("stdscr"))?];
            if top < p.top || left < p.left {
                return None;
            }
            let rows = (p.top + p.h).checked_sub(top)?;
            let cols = (p.left + p.w).checked_sub(left)?;
            if h == 0 {
                h = rows
            }
            if w == 0 {
                w = cols
            }
            if h > rows || w > cols {
                return None;
            }
            if parent.is_some() {
                root.clone_from(&p.root)
            }
        }
        if h == 0
            || w == 0
            || h.checked_mul(w)? > LIMIT
            || self.windows.iter().map(|win| win.h * win.w).sum::<usize>() + h * w > LIMIT
        {
            return None;
        }
        let win = Window {
            name: name.into(),
            root,
            parent: parent.map(str::to_owned),
            top,
            left,
            h,
            w,
            timeout: -1,
            dirty: true,
            ..Window::default()
        };
        if parent.is_none() {
            self.grids.insert(name.into(), Grid::new(&win));
        }
        self.windows.push(win);
        Some(())
    }
    fn resize(&mut self, h: usize, w: usize) -> Option<()> {
        if h == 0 || w == 0 || h.checked_mul(w)? > LIMIT {
            return None;
        }
        let mut size = 0;
        for (i, win) in self.windows.iter().enumerate() {
            if win.top >= h || win.left >= w {
                return None;
            }
            size += if i == 0 {
                h * w
            } else {
                win.h.min(h - win.top) * win.w.min(w - win.left)
            };
        }
        if size > LIMIT {
            return None;
        }
        for (i, win) in self.windows.iter_mut().enumerate() {
            let old = win.clone();
            win.h = if i == 0 { h } else { win.h.min(h - win.top) };
            win.w = if i == 0 { w } else { win.w.min(w - win.left) };
            win.y = win.y.min(win.h - 1);
            win.x = win.x.min(win.w - 1);
            if win.parent.is_none() {
                let grid = self.grids.get_mut(&win.name)?;
                let mut next = Grid::new(win);
                let cols = win.w.min(old.w);
                for y in 0..win.h.min(old.h) {
                    next.row(win, y)[..cols].copy_from_slice(&grid.row(&old, y)[..cols]);
                }
                *grid = next;
            }
        }
        self.redraw = true;
        Some(())
    }
    fn refresh(&mut self, names: &[&str], out: &mut String) -> Option<()> {
        let ids = names
            .iter()
            .map(|s| self.index(s))
            .collect::<Option<Vec<_>>>()?;
        let all = names.is_empty() || self.redraw;
        if !self.active {
            out.push_str("\x1b[?1049h");
            self.active = true
        }
        if all {
            out.push_str("\x1b[2J");
            self.redraw = false
        }
        let order = if all {
            (0..self.windows.len()).collect()
        } else {
            ids.clone()
        };
        for i in order {
            let w = &mut self.windows[i];
            if all || w.dirty {
                self.grids.get_mut(&w.root)?.draw(w, out);
                w.dirty = false
            }
        }
        let w = &self.windows[ids.last().copied().unwrap_or(0)];
        out.push_str(&format!("\x1b[{};{}H", w.top + w.y + 1, w.left + w.x + 1));
        Some(())
    }

    fn command(
        &mut self,
        args: &[&str],
        out: &mut String,
        assign: &mut Vec<(String, Data)>,
    ) -> Option<()> {
        if self.windows.is_empty() {
            return None;
        }
        match args {
            ["end"] => {
                if self.active {
                    out.push_str("\x1b[?1003l\x1b[?1000l\x1b[?1006l\x1b[0m\x1b[?1049l");
                    self.active = false;
                    self.redraw = true
                }
            }
            ["refresh", names @ ..] => self.refresh(names, out)?,
            ["touch", names @ ..] if !names.is_empty() => {
                for name in names {
                    let i = self.index(name)?;
                    self.windows[i].dirty = true
                }
            }
            ["delwin", name] => {
                let i = self.index(name)?;
                if i == 0
                    || self
                        .windows
                        .iter()
                        .any(|w| w.parent.as_deref() == Some(name))
                {
                    return None;
                }
                self.windows.remove(i);
                self.grids.remove(*name);
            }
            ["addwin", name, h, w, y, x, rest @ ..] if rest.len() <= 1 => self.add(
                name,
                [
                    h.parse().ok()?,
                    w.parse().ok()?,
                    y.parse().ok()?,
                    x.parse().ok()?,
                ],
                rest.first().copied(),
            )?,
            ["resize", h, w, opts @ ..]
                if matches!(opts, [] | ["endwin" | "nosave" | "endwin_nosave"]) =>
            {
                let (h, w) = (h.parse().ok()?, w.parse().ok()?);
                if (h, w) != (0, 0) {
                    self.resize(h, w)?
                }
                if opts.first().is_some_and(|o| o.starts_with("endwin")) {
                    self.command(&["end"], out, assign)?;
                    self.refresh(&[], out)?
                }
            }
            ["mouse", opts @ ..] => {
                let (mut motion, mut delay) = (self.motion, self.delay);
                let mut iter = opts.iter();
                while let Some(opt) = iter.next() {
                    match *opt {
                        "delay" => delay = iter.next()?.parse().ok()?,
                        "motion" | "+motion" => motion = true,
                        "-motion" => motion = false,
                        _ => return None,
                    }
                }
                self.motion = motion;
                self.delay = delay;
            }
            [cmd, name, params @ ..] => {
                let i = self.index(name)?;
                // A write through any view changes the backing cells of all its siblings.
                if matches!(
                    *cmd,
                    "clear" | "char" | "string" | "border" | "bg" | "scroll"
                ) {
                    let root = self.windows[i].root.clone();
                    for view in &mut self.windows {
                        if view.root == root {
                            view.dirty = true
                        }
                    }
                }
                let w = &mut self.windows[i];
                let g = self.grids.get_mut(&w.root)?;
                match (*cmd, params) {
                    ("move", [y, x]) => {
                        let (y, x) = (y.parse().ok()?, x.parse().ok()?);
                        if y >= w.h || x >= w.w {
                            return None;
                        }
                        w.y = y;
                        w.x = x
                    }
                    ("position", [p]) => {
                        assign.push((p.to_string(), array([w.y, w.x, w.top, w.left, w.h, w.w])))
                    }
                    ("querychar", [] | [_]) => assign.push((
                        params.first().unwrap_or(&"reply").to_string(),
                        g.row(w, w.y)[w.x].query(),
                    )),
                    ("timeout", [n]) => w.timeout = n.parse().ok()?,
                    ("scroll", ["on" | "off"]) => w.scroll = params[0] == "on",
                    ("scroll", [n]) => {
                        g.scroll(w, n.parse().ok()?);
                    }
                    ("clear", [] | ["redraw" | "bot" | "eol"]) => {
                        let partial = matches!(params, ["bot" | "eol"]);
                        if !partial {
                            w.y = 0;
                            w.x = 0
                        }
                        let end = if params == ["eol"] { w.y + 1 } else { w.h };
                        for y in w.y..end {
                            let x = if y == w.y { w.x } else { 0 };
                            g.row(w, y)[x..].fill(w.blank)
                        }
                        self.redraw |= params == ["redraw"];
                    }
                    ("char", [s]) => {
                        if !g.put(w, s.chars().next()?, false) {
                            return None;
                        }
                    }
                    ("string", [s]) => {
                        for ch in s.chars() {
                            if !g.put(w, ch, true) {
                                return None;
                            }
                        }
                    }
                    ("border", [] | ["border"]) => {
                        for y in 0..w.h {
                            let row = g.row(w, y);
                            let (l, r) = if y == 0 {
                                ('┌', '┐')
                            } else if y + 1 == w.h {
                                ('└', '┘')
                            } else {
                                ('│', '│')
                            };
                            if y == 0 || y + 1 == w.h {
                                row.fill(Cell {
                                    ch: '─',
                                    style: w.style,
                                })
                            }
                            row[0] = Cell {
                                ch: l,
                                style: w.style,
                            };
                            row[w.w - 1] = Cell {
                                ch: r,
                                style: w.style,
                            };
                        }
                    }
                    ("attr" | "bg", opts) => {
                        let bg = *cmd == "bg";
                        let mut cell = if bg {
                            Cell::default()
                        } else {
                            Cell {
                                style: w.style,
                                ..w.blank
                            }
                        };
                        for &opt in opts {
                            if bg && let Some(c) = opt.strip_prefix('@') {
                                if c.len() != 1 || c.as_bytes()[0].is_ascii_control() {
                                    return None;
                                }
                                cell.ch = c.chars().next()?
                            } else {
                                cell.style.set(opt)?
                            }
                        }
                        w.style = cell.style;
                        if bg {
                            for y in 0..w.h {
                                for c in g.row(w, y) {
                                    if c.ch == w.blank.ch {
                                        c.ch = cell.ch
                                    }
                                    c.style = cell.style
                                }
                            }
                            w.blank = cell;
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
        Some(())
    }
}

fn key(s: &str) -> Option<&'static str> {
    Some(match s {
        "[A" | "OA" => "UP",
        "[B" | "OB" => "DOWN",
        "[C" | "OC" => "RIGHT",
        "[D" | "OD" => "LEFT",
        "[H" | "OH" | "[1~" => "HOME",
        "[F" | "OF" | "[4~" => "END",
        "[2~" => "IC",
        "[3~" => "DC",
        "[5~" => "PPAGE",
        "[6~" => "NPAGE",
        "[Z" => "BTAB",
        "OP" | "[11~" => "F1",
        "OQ" | "[12~" => "F2",
        "OR" | "[13~" => "F3",
        "OS" | "[14~" => "F4",
        "[15~" => "F5",
        "[17~" => "F6",
        "[18~" => "F7",
        "[19~" => "F8",
        "[20~" => "F9",
        "[21~" => "F10",
        "[23~" => "F11",
        "[24~" => "F12",
        _ => return None,
    })
}
impl Screen {
    fn mouse(&mut self, s: &str) -> Option<Data> {
        let body = s.strip_prefix("[<")?.strip_suffix(['m', 'M'])?;
        let mut nums = body.split(';').map(|v| v.parse::<u32>().ok());
        let code = nums.next()??;
        let x = nums.next()??.checked_sub(1)?;
        let y = nums.next()??.checked_sub(1)?;
        if nums.next().is_some() {
            return None;
        }
        let button = (code & 3) + if code & 64 != 0 { 4 } else { 1 };
        let event = if code & 32 != 0 {
            "REPORT_MOUSE_POSITION".into()
        } else if s.ends_with('m') {
            if self.delay > 0
                && self.press.take().is_some_and(|(b, t)| {
                    b == button && t.elapsed() <= Duration::from_millis(self.delay.into())
                })
            {
                let point = [button, x, y];
                let count = self
                    .clicks
                    .filter(|(prev, t, _)| {
                        *prev == point && t.elapsed() <= Duration::from_millis(self.delay.into())
                    })
                    .map_or(0, |(_, _, n)| (n + 1) % 3);
                self.clicks = Some((point, Instant::now(), count));
                format!("{}CLICKED{button}", ["", "DOUBLE_", "TRIPLE_"][count])
            } else {
                format!("RELEASED{button}")
            }
        } else {
            self.press = Some((button, Instant::now()));
            format!("PRESSED{button}")
        };
        let mut values = vec!["0".into(), x.to_string(), y.to_string(), "0".into(), event];
        for (flag, name) in [(4, "SHIFT"), (16, "CTRL"), (8, "ALT")] {
            if code & flag != 0 {
                values.push(name.into())
            }
        }
        Some(array(values))
    }
    fn input(
        &mut self,
        args: &[&str],
        fds: &Descriptors,
        assign: &mut Vec<(String, Data)>,
    ) -> Result<bool> {
        let [name, params @ ..] = args else {
            return Ok(false);
        };
        let Some(i) = self.index(name) else {
            return Ok(false);
        };
        if params.len() > 3 {
            return Ok(false);
        }
        let timeout = self.windows[i].timeout;
        let keypad = params.len() >= 2;
        let mouse = params.len() == 3;
        let mut out = String::new();
        self.refresh(&[name], &mut out);
        if mouse {
            out.push_str(if self.motion {
                "\x1b[?1000l\x1b[?1003h\x1b[?1006h"
            } else {
                "\x1b[?1003l\x1b[?1000h\x1b[?1006h"
            })
        } else {
            out.push_str("\x1b[?1003l\x1b[?1000l\x1b[?1006l")
        }
        let mut stdout = platform::file(fds, 1)?;
        stdout.write_all(out.as_bytes())?;
        let mut stdin = platform::file(fds, 0)?;
        let console = self.console.clone();
        let mut term = console
            .as_ref()
            .filter(|_| stdin.is_terminal())
            .map(|c| c.lock().unwrap());
        let mut read = |wait: Option<Duration>| -> std::io::Result<Input> {
            if let Some(b) = self.pending.pop_front() {
                return Ok(Input::Byte(b));
            }
            if let Some(t) = term.as_mut() {
                return t.read(wait);
            }
            if let Some(t) = wait
                && !platform::ready(stdin, t)?
            {
                return Ok(Input::Timeout);
            }
            let mut b = [0];
            Ok(if stdin.read(&mut b)? == 1 {
                Input::Byte(b[0])
            } else {
                Input::Eof
            })
        };
        let mut bytes = vec![];
        let mut special = "";
        match read((timeout >= 0).then(|| Duration::from_millis(timeout as u64)))? {
            Input::Resize if keypad => special = "RESIZE",
            Input::Byte(127) if keypad => special = "BACKSPACE",
            Input::Byte(27) if keypad => {
                let mut raw = Vec::new();
                while raw.len() < 48 {
                    let Input::Byte(b) = read(Some(Duration::from_millis(30)))? else {
                        break;
                    };
                    raw.push(b);
                    if !matches!(raw[0], b'[' | b'O') || raw.len() > 1 && (0x40..=0x7e).contains(&b)
                    {
                        break;
                    }
                }
                let seq = std::str::from_utf8(&raw).unwrap_or_default();
                if mouse && let Some(data) = self.mouse(seq) {
                    special = "MOUSE";
                    assign.push((params[2].into(), data))
                } else if let Some(k) = key(seq) {
                    special = k
                } else {
                    for b in raw.into_iter().rev() {
                        self.pending.push_front(b)
                    }
                    bytes.push(27)
                }
            }
            Input::Byte(b) => {
                bytes.push(b);
                while bytes.len() < 4
                    && std::str::from_utf8(&bytes).is_err_and(|e| e.error_len().is_none())
                {
                    let Input::Byte(b) = read(Some(Duration::from_millis(30)))? else {
                        break;
                    };
                    bytes.push(b)
                }
            }
            _ => return Ok(false),
        }
        assign.push((
            params.first().unwrap_or(&"REPLY").to_string(),
            Data::Scalar(bytes),
        ));
        if keypad {
            assign.push((params[1].into(), Data::Scalar(special.as_bytes().to_vec())))
        }
        Ok(true)
    }
}
impl Shell<'_> {
    pub(super) fn zcurses(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let Ok(args) = args
            .iter()
            .map(|a| std::str::from_utf8(a))
            .collect::<std::result::Result<Vec<_>, _>>()
        else {
            return Ok(1);
        };
        let mut dim = |name, default| {
            self.get(name)
                .and_then(|v| String::from_utf8(v.scalar()).ok()?.parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(default)
        };
        let size = if args == ["init"] {
            let (cols, rows) = if platform::file(fds, 1)?.is_terminal() {
                Console::default().size().unwrap_or((80, 24))
            } else {
                (dim("COLUMNS", 80), dim("LINES", 24))
            };
            Some([rows, cols, 0, 0])
        } else {
            None
        };
        let screen = Arc::make_mut(&mut self.modules.curses);
        let mut out = String::new();
        let mut assign = vec![];
        // Recheck the physical dimensions after end. Redirected output keeps
        // the explicit dimensions of the virtual screen.
        if !screen.active
            && !screen.windows.is_empty()
            && args.first() == Some(&"refresh")
            && platform::file(fds, 1)?.is_terminal()
            && let Ok((cols, rows)) = Console::default().size()
            && screen.resize(rows, cols).is_none()
        {
            return Ok(1);
        }
        if let Some(size) = size {
            if screen.windows.is_empty() {
                if screen.add("stdscr", size, None).is_none() {
                    return Ok(1);
                }
                screen.delay = 166;
            }
            if !screen.active {
                screen.active = true;
                out.push_str("\x1b[?1049h\x1b[2J")
            }
        } else if args.first() != Some(&"input")
            && screen.command(&args, &mut out, &mut assign).is_none()
        {
            return Ok(1);
        }
        // Re-entering snapshots console modes again. The nosave forms retain
        // the original console guard, including its pre-curses modes.
        if matches!(
            args.as_slice(),
            ["resize", _, _] | ["resize", _, _, "endwin"]
        ) {
            screen.console = None;
        }
        if screen.active
            && screen.console.is_none()
            && platform::file(fds, 1)?.is_terminal()
            && platform::file(fds, 0)?.is_terminal()
        {
            let mut console = Console::default();
            console.enter()?;
            screen.console = Some(Arc::new(Mutex::new(console)));
        }
        if !out.is_empty() {
            let result = platform::file(fds, 1).and_then(|mut f| f.write_all(out.as_bytes()));
            if !screen.active || result.is_err() {
                screen.console = None;
                screen.active = false;
                screen.redraw = true;
            }
            result?;
        }
        if args.first() == Some(&"input") && !screen.input(&args[1..], fds, &mut assign)? {
            return Ok(1);
        }
        for (name, data) in assign {
            if !params::identifier(&name) {
                return Ok(1);
            }
            self.assign(&name, data, false, fds)?
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(data: Data) -> Vec<String> {
        match data {
            Data::Array(items) => items
                .into_iter()
                .map(|s| String::from_utf8(s).unwrap())
                .collect(),
            _ => panic!("expected array"),
        }
    }

    fn command(screen: &mut Screen, args: &[&str]) -> Option<Vec<(String, Data)>> {
        let mut out = String::new();
        let mut assigned = Vec::new();
        screen.command(args, &mut out, &mut assigned)?;
        Some(assigned)
    }

    #[test]
    fn attributes_and_window_names() {
        assert_eq!(
            strings(attributes()),
            ["blink", "bold", "dim", "reverse", "standout", "underline"]
        );
        let mut screen = Screen::default();
        assert!(strings(screen.names()).is_empty());
        assert!(screen.add("stdscr", [4, 6, 0, 0], None).is_some());
        assert!(screen.add("child", [0, 0, 1, 2], Some("stdscr")).is_some());
        assert_eq!(strings(screen.names()), ["stdscr", "child"]);
        assert!(screen.add("child", [1, 1, 0, 0], None).is_none());
        assert!(screen.add("", [1, 1, 0, 0], None).is_none());
        assert!(screen.add("outside", [1, 1, 4, 0], None).is_none());
        assert!(screen.add("huge", [usize::MAX, 2, 0, 0], None).is_none());
    }

    #[test]
    fn commands_share_cells_and_validate_inputs() {
        let mut screen = Screen::default();
        assert!(command(&mut screen, &["refresh"]).is_none());
        screen.add("stdscr", [4, 6, 0, 0], None).unwrap();
        assert!(
            command(
                &mut screen,
                &["addwin", "sub", "2", "3", "1", "2", "stdscr"]
            )
            .is_some()
        );
        assert!(command(&mut screen, &["move", "sub", "1", "1"]).is_some());
        assert!(command(&mut screen, &["attr", "sub", "bold", "red/blue"]).is_some());
        assert!(command(&mut screen, &["char", "sub", "Q"]).is_some());
        assert!(command(&mut screen, &["move", "stdscr", "2", "3"]).is_some());
        let mut result = command(&mut screen, &["querychar", "stdscr", "cell"]).unwrap();
        let (name, data) = result.pop().unwrap();
        assert_eq!(name, "cell");
        assert_eq!(strings(data), ["Q", "red/blue", "bold"]);
        assert!(command(&mut screen, &["move", "sub", "2", "0"]).is_none());
        assert!(command(&mut screen, &["move", "sub", "x", "0"]).is_none());
        assert!(command(&mut screen, &["char", "sub", ""]).is_none());
        assert!(command(&mut screen, &["delwin", "stdscr"]).is_none());
        assert!(command(&mut screen, &["delwin", "sub"]).is_some());
    }

    #[test]
    fn mouse_and_key_sequences() {
        assert_eq!(key("[A"), Some("UP"));
        assert_eq!(key("[24~"), Some("F12"));
        assert_eq!(key(""), None);
        assert_eq!(key("[25~"), None);
        let mut screen = Screen::default();
        assert_eq!(
            strings(screen.mouse("[<28;4;7M").unwrap()),
            ["0", "3", "6", "0", "PRESSED1", "SHIFT", "CTRL", "ALT"]
        );
        assert_eq!(
            strings(screen.mouse("[<64;1;2m").unwrap()),
            ["0", "0", "1", "0", "RELEASED4"]
        );
        for bad in ["", "[<0;0;1M", "[<0;1;0M", "[<0;1;2;3M", "[<x;1;2M"] {
            assert!(screen.mouse(bad).is_none(), "{bad}");
        }
    }
}
