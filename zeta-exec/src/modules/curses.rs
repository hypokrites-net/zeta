// Follows zsh Src/Modules/curses.c. Clint Adams's notice applies.
// See THIRD-PARTY-NOTICES.md.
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
const KEYCODES: &str = "BREAK SRESET RESET DOWN UP LEFT RIGHT HOME BACKSPACE F0 DL IL DC IC EIC \
    CLEAR EOS EOL SF SR NPAGE PPAGE STAB CTAB CATAB ENTER PRINT LL A1 A3 B2 C1 C3 BTAB BEG CANCEL \
    CLOSE COMMAND COPY CREATE END EXIT FIND HELP MARK MESSAGE MOVE NEXT OPEN OPTIONS PREVIOUS REDO \
    REFERENCE REFRESH REPLACE RESTART RESUME SAVE SBEG SCANCEL SCOMMAND SCOPY SCREATE SDC SDL SELECT \
    SEND SEOL SEXIT SFIND SHELP SHOME SIC SLEFT SMESSAGE SMOVE SNEXT SOPTIONS SPREVIOUS SPRINT SREDO \
    SREPLACE SRIGHT SRSUME SSAVE SSUSPEND SUNDO SUSPEND UNDO MOUSE RESIZE";
const LEAVE: &str = "\x1b[?1003l\x1b[?1000l\x1b[?1006l\x1b[?1l\x1b>\x1b[0m\x1b[?1049l";
const LIMIT: usize = 1_048_576;
const EXIT_SIGNALS: [&str; 3] = ["HUP", "INT", "TERM"];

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

pub(super) fn colors() -> Data {
    array(COLORS.into_iter().chain(["default"]))
}

pub(super) fn keycodes() -> Data {
    array(KEYCODES.split_ascii_whitespace())
}

fn decimal_prefix(s: &str) -> i32 {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let rest = s.strip_prefix(['-', '+']).unwrap_or(s);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        0
    } else {
        s[..s.len() - rest.len() + digits].parse().unwrap_or(-1)
    }
}

fn integer(s: &str) -> Option<i32> {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    if s.is_empty() {
        Some(0)
    } else {
        s.parse().ok()
    }
}

fn window_error(name: &str) -> String {
    if name.is_empty() {
        "window name invalid: ".into()
    } else {
        format!("window undefined: {name}")
    }
}

struct Display(Mutex<Option<std::fs::File>>);
impl Drop for Display {
    fn drop(&mut self) {
        if let Some(output) = self.0.get_mut().unwrap() {
            let _ = output.write_all(LEAVE.as_bytes());
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Color {
    #[default]
    Default,
    Named(u8),
    Index(u32),
}
impl Color {
    fn parse(s: &str) -> Option<Self> {
        if s == "default" {
            Some(Self::Default)
        } else if let Some(i) = COLORS.iter().position(|&c| c == s) {
            Some(Self::Named(i as u8))
        } else if s.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            u32::try_from(decimal_prefix(s)).ok().map(Self::Index)
        } else {
            None
        }
    }
    fn available(self, colors: u32) -> bool {
        match self {
            Self::Default => colors > 0,
            Self::Named(i) => u32::from(i) < colors,
            Self::Index(i) => i < colors,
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
    pair: usize,
}
impl Style {
    fn set_attr(&mut self, s: &str) -> Option<()> {
        let name = s.strip_prefix(['+', '-']).unwrap_or(s);
        let bit = 1 << ATTRS.iter().position(|&a| a == name)?;
        if s.starts_with('-') {
            self.bits &= !bit;
        } else {
            self.bits |= bit;
        }
        Some(())
    }
    fn with_background(mut self, bg: Self) -> Self {
        self.bits |= bg.bits;
        if self.pair == 0 {
            self.fg = bg.fg;
            self.bg = bg.bg;
            self.pair = bg.pair;
        }
        self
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
    acs: bool,
}
impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            acs: false,
            style: Style::default(),
        }
    }
}
impl Cell {
    fn query(self, pair: &str) -> Data {
        let ch = match (self.acs, self.ch) {
            (true, '┌') => 'l',
            (true, '┐') => 'k',
            (true, '└') => 'm',
            (true, '┘') => 'j',
            (true, '─') => 'q',
            (true, '│') => 'x',
            (_, ch) => ch,
        };
        let s = self.style;
        let mut v = vec![ch.to_string(), pair.to_owned()];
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
    fn put(&mut self, w: &mut Window, ch: char) -> bool {
        let width = ch.width().unwrap_or(0);
        let style = w.style.with_background(w.blank.style);
        match ch {
            '\n' => {
                self.row(w, w.y)[w.x..].fill(w.blank);
                w.x = w.w
            }
            '\r' => {
                w.x = 0;
                return true;
            }
            '\x08' => {
                w.x = w.x.saturating_sub(1);
                return true;
            }
            '\t' => return (0..8 - w.x % 8).all(|_| self.put(w, ' ')),
            c if c.is_ascii_control() => {
                return self.put(w, '^') && self.put(w, char::from((c as u8) ^ 0x40));
            }
            _ if width == 0 || width > w.w => return false,
            _ if w.x + width > w.w => {
                self.row(w, w.y)[w.x..].fill(w.blank);
                if w.y + 1 < w.h {
                    w.y += 1;
                } else if w.scroll {
                    self.scroll(w, 1);
                } else {
                    return false;
                }
                w.x = 0;
                return self.put(w, ch);
            }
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
                    style,
                    acs: false,
                };
                if width == 2 {
                    row[w.x + 1] = Cell {
                        ch: '\0',
                        style,
                        acs: false,
                    }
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
    press: Option<MouseEvent>,
    pending: std::collections::VecDeque<u8>,
    colors: u32,
    pair_limit: usize,
    pairs: Vec<String>,
    keypad: BTreeMap<Vec<u8>, String>,
    mouse_supported: bool,
    display: Option<Arc<Display>>,
}
impl Screen {
    #[cfg(windows)]
    pub(super) fn holds_console(&self) -> bool {
        self.console.is_some()
    }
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
        if let Some(parent) = parent {
            let p = &self.windows[self.index(parent)?];
            let rows = (p.top + p.h).checked_sub(top)?;
            let cols = (p.left + p.w).checked_sub(left)?;
            if top < p.top || left < p.left || h > rows || w > cols {
                return None;
            }
            if h == 0 {
                h = rows;
            }
            if w == 0 {
                w = cols;
            }
            root.clone_from(&p.root);
        } else if let Some(stdscr) = self.windows.first() {
            if h == 0 {
                h = stdscr.h.checked_sub(top)?;
            }
            if w == 0 {
                w = stdscr.w.checked_sub(left)?;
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
        let mut dimensions = Vec::<(usize, usize)>::new();
        let mut size = 0;
        for (i, win) in self.windows.iter().enumerate() {
            let (mut rows, mut cols) = if i == 0 {
                (h, w)
            } else {
                (win.h.min(h), win.w.min(w))
            };
            if let Some(parent) = &win.parent {
                let i = self.index(parent)?;
                let p = &self.windows[i];
                let (ph, pw) = dimensions[i];
                rows = rows.min(ph.checked_sub(win.top - p.top)?);
                cols = cols.min(pw.checked_sub(win.left - p.left)?);
                if rows == 0 || cols == 0 {
                    return None;
                }
            }
            size += rows * cols;
            dimensions.push((rows, cols));
        }
        if size > LIMIT {
            return None;
        }
        for (win, (rows, cols)) in self.windows.iter_mut().zip(dimensions) {
            let old = win.clone();
            win.h = rows;
            win.w = cols;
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
        let all = self.redraw;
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
        } else if ids.is_empty() {
            vec![0]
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

    pub(super) fn color_counts(&self) -> (u32, usize) {
        (self.colors, self.pair_limit)
    }

    fn take_display(&mut self) {
        if let Some(display) = self.display.take() {
            display.0.lock().unwrap().take();
        }
    }

    pub(super) fn end(&mut self) -> bool {
        let active = self.active;
        self.console = None;
        self.active = false;
        self.windows.clear();
        self.grids.clear();
        self.pending.clear();
        self.press = None;
        active
    }

    fn attributes(
        &mut self,
        i: usize,
        opts: &[&str],
        background: bool,
        warnings: &mut Vec<String>,
    ) -> Option<()> {
        let mut cell = if background {
            Cell::default()
        } else {
            Cell {
                style: self.windows[i].style,
                ..Cell::default()
            }
        };
        let mut failed = false;
        for &opt in opts {
            if let Some((fg, bg)) = opt.split_once('/') {
                let foreground = Color::parse(fg);
                let background = Color::parse(bg);
                if foreground.is_none() {
                    warnings.push(format!("foreground color `{fg}' not known"));
                }
                if background.is_none() {
                    warnings.push(format!("background color `{bg}' not known"));
                }
                let pair = foreground.zip(background).and_then(|(fg, bg)| {
                    if !fg.available(self.colors) || !bg.available(self.colors) {
                        return None;
                    }
                    let pair = if let Some(i) = self.pairs.iter().position(|s| s == opt) {
                        i
                    } else {
                        let i = self.pairs.len();
                        if i >= self.pair_limit {
                            return None;
                        }
                        self.pairs.push(opt.to_owned());
                        i
                    };
                    Some((fg, bg, pair))
                });
                if let Some((fg, bg, pair)) = pair {
                    (cell.style.fg, cell.style.bg, cell.style.pair) = (fg, bg, pair);
                } else {
                    failed = true;
                }
            } else if background && let Some(ch) = opt.strip_prefix('@') {
                cell.ch = ch
                    .bytes()
                    .next()
                    .filter(|b| *b != 0)
                    .map_or(' ', char::from);
            } else if cell.style.set_attr(opt).is_none() {
                let name = opt.strip_prefix(['+', '-']).unwrap_or(opt);
                warnings.push(format!("attribute `{name}' not known"));
                failed = true;
            }
        }
        let w = &mut self.windows[i];
        if !background {
            w.style = cell.style;
        } else if !failed {
            let g = self.grids.get_mut(&w.root)?;
            for y in 0..w.h {
                for c in g.row(w, y) {
                    if !c.acs && c.ch == w.blank.ch {
                        c.ch = cell.ch;
                    }
                    c.style.bits &= !w.blank.style.bits;
                    if c.style.pair == w.blank.style.pair {
                        c.style.pair = 0;
                    }
                    c.style = c.style.with_background(cell.style);
                }
            }
            w.style.bits &= !w.blank.style.bits;
            if w.style.pair == w.blank.style.pair {
                w.style = Style {
                    bits: w.style.bits,
                    ..Style::default()
                };
            }
            w.blank = cell;
        }
        (!failed).then_some(())
    }

    fn command(
        &mut self,
        args: &[&str],
        out: &mut String,
        assign: &mut Vec<(String, Data)>,
        warnings: &mut Vec<String>,
    ) -> Option<()> {
        let (&cmd, params) = args.split_first()?;
        let (min, max) = match cmd {
            "init" | "end" => (0, 0),
            "mouse" | "refresh" => (0, usize::MAX),
            "touch" => (1, usize::MAX),
            "delwin" | "border" => (1, 1),
            "clear" | "querychar" => (1, 2),
            "input" => (1, 4),
            "position" | "char" | "string" | "scroll" | "timeout" => (2, 2),
            "attr" | "bg" => (2, usize::MAX),
            "resize" => (2, 3),
            "move" => (3, 3),
            "addwin" => (5, 6),
            _ => {
                warnings.push(format!("unknown subcommand: {cmd}"));
                return None;
            }
        };
        if params.len() < min || params.len() > max {
            let count = if params.len() < min { "few" } else { "many" };
            warnings.push(format!("too {count} arguments for subcommand: {cmd}"));
            return None;
        }
        if cmd == "end" {
            if self.end() {
                out.push_str(LEAVE);
            }
            return Some(());
        }
        if self.windows.is_empty() {
            warnings.push(format!(
                "command `{cmd}' can't be used before `zcurses init'"
            ));
            return None;
        }
        let names = match (cmd, params) {
            ("refresh" | "touch", names) => names,
            ("addwin", [name, _, _, _, _, parent @ ..]) => {
                if name.is_empty() || self.index(name).is_some() {
                    warnings.push(if name.is_empty() {
                        window_error(name)
                    } else {
                        format!("window already defined: {name}")
                    });
                    return None;
                }
                parent
            }
            ("mouse" | "resize", _) => &[],
            (_, [name, ..]) => std::slice::from_ref(name),
            _ => &[],
        };
        for name in names {
            if self.index(name).is_none() {
                warnings.push(window_error(name));
                return None;
            }
        }
        match args {
            ["input", ..] => {}
            ["refresh", names @ ..] => self.refresh(names, out)?,
            ["touch", names @ ..] => {
                for name in names {
                    let i = self.index(name)?;
                    self.windows[i].dirty = true;
                }
            }
            ["delwin", name] => {
                let i = self.index(name)?;
                if i == 0 {
                    warnings.push(format!("window `{name}' can't be deleted"));
                    return None;
                }
                if self
                    .windows
                    .iter()
                    .any(|w| w.parent.as_deref() == Some(name))
                {
                    warnings.push(format!(
                        "window `{name}' has subwindows, delete those first"
                    ));
                    return None;
                }
                let deleted = self.windows.remove(i);
                let parent = self.index(deleted.parent.as_deref().unwrap_or("stdscr"))?;
                self.windows[parent].dirty = true;
                self.grids.remove(*name);
            }
            ["addwin", name, h, w, y, x, rest @ ..] => {
                let dims = [h, w, y, x].map(|s| decimal_prefix(s));
                if dims.iter().any(|&n| n < 0)
                    || self
                        .add(name, dims.map(|n| n as usize), rest.first().copied())
                        .is_none()
                {
                    warnings.push(format!("failed to create window `{name}'"));
                    return None;
                }
            }
            ["resize", h, w, opts @ ..] => {
                if !matches!(opts, [] | ["endwin" | "nosave" | "endwin_nosave"]) {
                    warnings.push("`resize' expects `endwin', `nosave' or `endwin_nosave' for third argument, if given".into());
                }
                let (h, w) = (decimal_prefix(h), decimal_prefix(w));
                if (h, w) == (0, 0) && opts.is_empty() {
                    return Some(());
                }
                self.resize(usize::try_from(h).ok()?, usize::try_from(w).ok()?)?;
                if matches!(opts, ["endwin" | "endwin_nosave"]) {
                    out.push_str(LEAVE);
                    self.active = false;
                    self.refresh(&[], out)?;
                }
            }
            ["mouse", opts @ ..] => {
                let mut iter = opts.iter();
                while let Some(opt) = iter.next() {
                    match *opt {
                        "delay" => {
                            let Some(delay) = iter.next().and_then(|s| integer(s)) else {
                                warnings.push("mouse delay requires an integer argument".into());
                                return None;
                            };
                            if delay >= 0 {
                                self.delay = delay as u32;
                            }
                        }
                        "motion" | "+motion" => self.motion = true,
                        "-motion" => self.motion = false,
                        _ => {
                            warnings.push(format!(
                                "unrecognised mouse command: {}",
                                opt.strip_prefix(['+', '-']).unwrap_or(opt)
                            ));
                            return None;
                        }
                    }
                }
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
                if matches!(*cmd, "attr" | "bg") {
                    return self.attributes(i, params, *cmd == "bg", warnings);
                }
                let w = &mut self.windows[i];
                let g = self.grids.get_mut(&w.root)?;
                match (*cmd, params) {
                    ("move", [y, x]) => {
                        let (y, x) = (
                            usize::try_from(decimal_prefix(y)).ok()?,
                            usize::try_from(decimal_prefix(x)).ok()?,
                        );
                        if y >= w.h || x >= w.w {
                            return None;
                        }
                        w.y = y;
                        w.x = x
                    }
                    ("position", [p]) => {
                        assign.push((p.to_string(), array([w.y, w.x, w.top, w.left, w.h, w.w])))
                    }
                    ("querychar", [] | [_]) => {
                        assign.push((params.first().unwrap_or(&"reply").to_string(), {
                            let index = g.start(w, w.y) + w.x;
                            let mut cell = g.cells[index];
                            if cell.ch == '\0' && !index.is_multiple_of(g.stride) {
                                cell.ch = g.cells[index - 1].ch;
                            }
                            // winch reports the high byte of a wide glyph as
                            // the pair when the cell itself has pair zero.
                            let pair = if cell.style.pair == 0 && !cell.acs {
                                (cell.ch as usize >> 8) & 0xff
                            } else {
                                cell.style.pair
                            };
                            let name = self
                                .pairs
                                .get(pair)
                                .cloned()
                                .unwrap_or_else(|| pair.to_string());
                            cell.query(&name)
                        }))
                    }
                    ("timeout", [n]) => {
                        w.timeout = integer(n).or_else(|| {
                            warnings.push(format!("timeout requires an integer: {n}"));
                            None
                        })?;
                    }
                    ("scroll", ["on" | "off"]) => w.scroll = params[0] == "on",
                    ("scroll", [n]) => {
                        let count = integer(n).or_else(|| {
                            warnings.push(format!("scroll requires `on', `off' or integer: {n}"));
                            None
                        })?;
                        g.scroll(w, count);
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
                    ("clear", _) => {
                        warnings.push("`clear' expects `redraw', `eol' or `bot'".into());
                        return None;
                    }
                    ("char", [s]) => {
                        let ch = s.chars().next().filter(|&c| c != '\0')?;
                        if !ch.is_control() && !g.put(w, ch) {
                            return None;
                        }
                    }
                    ("string", [s]) => {
                        for ch in s.split('\0').next()?.chars() {
                            if !g.put(w, ch) {
                                return None;
                            }
                        }
                    }
                    ("border", []) => {
                        let style = w.style.with_background(w.blank.style);
                        for y in 0..w.h {
                            let row = g.row(w, y);
                            let (l, r) = if y + 1 == w.h {
                                ('└', '┘')
                            } else if y == 0 {
                                ('┌', '┐')
                            } else {
                                ('│', '│')
                            };
                            if y == 0 || y + 1 == w.h {
                                row.fill(Cell {
                                    ch: '─',
                                    style,
                                    acs: true,
                                })
                            }
                            row[0] = Cell {
                                ch: l,
                                style,
                                acs: true,
                            };
                            row[w.w - 1] = Cell {
                                ch: r,
                                style,
                                acs: true,
                            };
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

#[derive(Clone, Copy)]
struct MouseEvent {
    code: u32,
    x: u32,
    y: u32,
    release: bool,
}
impl MouseEvent {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let s = std::str::from_utf8(bytes).ok()?;
        let body = s.strip_prefix("\x1b[<")?.strip_suffix(['m', 'M'])?;
        let mut nums = body.split(';').map(|v| v.parse::<u32>().ok());
        let code = nums.next()??;
        let x = nums.next()??.checked_sub(1)?;
        let y = nums.next()??.checked_sub(1)?;
        nums.next().is_none().then_some(Self {
            code,
            x,
            y,
            release: s.ends_with('m'),
        })
    }

    fn matches(self, other: Self) -> bool {
        (self.code, self.x, self.y) == (other.code, other.x, other.y)
    }

    fn data(self, kind: &str) -> Data {
        let button = (self.code & 3) + if self.code & 64 != 0 { 4 } else { 1 };
        let mut values = vec![
            "0".into(),
            self.x.to_string(),
            self.y.to_string(),
            "0".into(),
            format!("{kind}{button}"),
        ];
        for (flag, name) in [(4, "SHIFT"), (16, "CTRL"), (8, "ALT")] {
            if self.code & flag != 0 {
                values.push(name.into());
            }
        }
        array(values)
    }
}

impl Screen {
    fn capabilities(&mut self, entry: &terminfo::Entry) {
        let number = |name: &[u8]| {
            entry
                .get(name)
                .and_then(|value| std::str::from_utf8(value).ok()?.parse().ok())
        };
        self.colors = number(b"colors").unwrap_or_default();
        self.pair_limit = number(b"pairs").unwrap_or_default() as usize;
        self.pairs = vec![
            if self.colors > 0 {
                "default/default"
            } else {
                "0"
            }
            .into(),
        ];
        self.mouse_supported = entry.is_string(b"kmous");
        self.keypad.clear();
        for (cap, name) in [
            ("kcud1", "DOWN"),
            ("kcuu1", "UP"),
            ("kcub1", "LEFT"),
            ("kcuf1", "RIGHT"),
            ("khome", "HOME"),
            ("kend", "END"),
            ("kbs", "BACKSPACE"),
            ("kich1", "IC"),
            ("kdch1", "DC"),
            ("kpp", "PPAGE"),
            ("knp", "NPAGE"),
            ("kcbt", "BTAB"),
            ("kent", "ENTER"),
            ("kclr", "CLEAR"),
            ("kdl1", "DL"),
            ("kil1", "IL"),
            ("kel", "EOL"),
            ("ked", "EOS"),
            ("kll", "LL"),
            ("ka1", "A1"),
            ("ka3", "A3"),
            ("kb2", "B2"),
            ("kc1", "C1"),
            ("kc3", "C3"),
            ("kLFT", "SLEFT"),
            ("kRIT", "SRIGHT"),
        ]
        .into_iter()
        .map(|(cap, name)| (cap.into(), name.into()))
        .chain((0..=63).map(|n| (format!("kf{n}"), format!("F{n}"))))
        {
            if entry.is_string(cap.as_bytes())
                && let Some(seq) = entry.get(cap.as_bytes())
            {
                self.keypad.insert(seq.clone(), name);
            }
        }
    }

    fn input(
        &mut self,
        args: &[&str],
        fds: &Descriptors,
        assign: &mut Vec<(String, Data)>,
        interruptible: bool,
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
        out.push_str(if keypad {
            "\x1b[?1h\x1b="
        } else {
            "\x1b[?1l\x1b>"
        });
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
        let mut read_device = |wait: Option<Duration>| -> std::io::Result<Input> {
            if let Some(t) = term.as_mut() {
                let start = Instant::now();
                loop {
                    if interruptible && crate::signals::pending() {
                        return Ok(Input::Eof);
                    }
                    let poll = Duration::from_millis(30);
                    let remaining = wait.map(|d| d.saturating_sub(start.elapsed()));
                    let result = t.read(Some(remaining.map_or(poll, |d| d.min(poll))))?;
                    if result != Input::Timeout || wait.is_some_and(|d| start.elapsed() >= d) {
                        return Ok(result);
                    }
                }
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
        let pending = &mut self.pending;
        let mut read = |pending: &mut std::collections::VecDeque<u8>, wait| {
            pending
                .pop_front()
                .map_or_else(|| read_device(wait), |b| Ok(Input::Byte(b)))
        };
        let mut bytes = vec![];
        let mut special = String::new();
        let mut event = None;
        match read(
            pending,
            (timeout >= 0).then(|| Duration::from_millis(timeout as u64)),
        )? {
            Input::Resize if keypad => special = "RESIZE".into(),
            Input::Byte(27) if keypad => {
                let mut raw = vec![27];
                while raw.len() < 48 {
                    let Input::Byte(b) = read(pending, Some(Duration::from_millis(30)))? else {
                        break;
                    };
                    raw.push(b);
                    if self.keypad.contains_key(&raw)
                        || !(self.keypad.keys().any(|key| key.starts_with(&raw))
                            || mouse
                                && (b"\x1b[<".starts_with(&raw)
                                    || raw.starts_with(b"\x1b[<") && !matches!(b, b'M' | b'm')))
                    {
                        break;
                    }
                }
                if mouse && let Some(first) = MouseEvent::parse(&raw) {
                    special = "MOUSE".into();
                    if first.release {
                        if self.press.take().is_some_and(|press| press.matches(first)) {
                            event = Some(first.data("RELEASED"));
                        }
                    } else {
                        self.press = Some(first);
                        let mut clicks = 0;
                        if self.delay > 0 && first.code & 96 == 0 {
                            let interval = Duration::from_millis(self.delay.into());
                            let mut expected = true;
                            while clicks < 3 {
                                let mut next = Vec::new();
                                let start = Instant::now();
                                while next.len() < 48 {
                                    let wait = Some(interval.saturating_sub(start.elapsed()));
                                    let Input::Byte(b) = read(pending, wait)? else {
                                        break;
                                    };
                                    next.push(b);
                                    if !(b"\x1b[<".starts_with(&next)
                                        || next.starts_with(b"\x1b[<"))
                                        || matches!(b, b'M' | b'm')
                                    {
                                        break;
                                    }
                                }
                                if MouseEvent::parse(&next)
                                    .is_some_and(|e| e.release == expected && first.matches(e))
                                {
                                    if expected {
                                        clicks += 1;
                                    }
                                    expected = !expected;
                                } else {
                                    for b in next.into_iter().rev() {
                                        pending.push_front(b);
                                    }
                                    break;
                                }
                            }
                        }
                        if clicks > 0 {
                            self.press = None;
                        }
                        event = Some(first.data(
                            ["PRESSED", "CLICKED", "DOUBLE_CLICKED", "TRIPLE_CLICKED"][clicks],
                        ));
                    }
                } else if let Some(k) = self.keypad.get(&raw) {
                    special.clone_from(k);
                } else {
                    for &b in raw[1..].iter().rev() {
                        pending.push_front(b);
                    }
                    bytes.push(27);
                }
            }
            Input::Byte(b) if keypad && self.keypad.contains_key(&[b][..]) => {
                special.clone_from(&self.keypad[&[b][..]]);
            }
            Input::Byte(b) => {
                bytes.push(b);
                while bytes.len() < 4
                    && std::str::from_utf8(&bytes).is_err_and(|e| e.error_len().is_none())
                {
                    let Input::Byte(b) = read(pending, Some(Duration::from_millis(30)))? else {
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
            assign.push((params[1].into(), Data::Scalar(special.into_bytes())));
        }
        if mouse {
            assign.push((
                params[2].into(),
                event.unwrap_or_else(|| array(std::iter::empty::<&str>())),
            ));
        }
        Ok(true)
    }
}
impl Shell<'_> {
    pub(crate) fn curses_parameter(&self, name: &str) -> bool {
        matches!(
            name,
            "zcurses_colors"
                | "zcurses_attrs"
                | "zcurses_keycodes"
                | "zcurses_windows"
                | "ZCURSES_COLORS"
                | "ZCURSES_COLOR_PAIRS"
        ) && !self.variables.contains_key(name)
            && self.modules.available('p', name)
    }

    fn curses_owns_terminal(&self) -> bool {
        self.modules.curses.console.is_some()
    }

    pub(crate) fn curses_handles_signal(&self, signal: &str) -> bool {
        self.curses_owns_terminal() && EXIT_SIGNALS.contains(&signal)
    }

    pub(crate) fn terminate_curses(&mut self, signal: &str) -> bool {
        if !self.curses_handles_signal(signal) {
            return false;
        }
        self.restore_curses_terminal();
        self.last = 1;
        self.jump = Some(Jump::Exit);
        true
    }

    fn restore_curses_terminal(&mut self) {
        let physical = self.curses_owns_terminal();
        let screen = Arc::make_mut(&mut self.modules.curses);
        screen.display = None;
        screen.end();
        if physical {
            let _ = self.sync_curses_signals();
        }
    }

    fn sync_curses_signals(&self) -> Result<()> {
        for signal in EXIT_SIGNALS {
            self.sync_trap(signal)?;
        }
        Ok(())
    }

    pub(super) fn close_curses(&mut self, fds: &Descriptors) -> Result<()> {
        let physical = self.curses_owns_terminal();
        let screen = Arc::make_mut(&mut self.modules.curses);
        if screen.end() {
            let result = platform::file(fds, 1).and_then(|mut f| f.write_all(LEAVE.as_bytes()));
            if result.is_ok() {
                screen.take_display();
            } else {
                screen.display = None;
            }
            if physical {
                self.sync_curses_signals()?;
            }
            result?;
        }
        Ok(())
    }

    pub(super) fn zcurses(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let valid_character = |arg: &[u8]| {
            let len = match std::str::from_utf8(arg) {
                Ok(_) => arg.len(),
                Err(err) => err.valid_up_to(),
            };
            len > 0 && arg[0] != 0
        };
        let char_valid = args.last().is_some_and(|arg| valid_character(arg));
        let args: Vec<_> = args.iter().map(|a| String::from_utf8_lossy(a)).collect();
        let mut args: Vec<_> = args.iter().map(|a| a.as_ref()).collect();
        if matches!(args.first(), Some(&("--" | "-"))) {
            args.remove(0);
        } else if let Some(opt) = args.first().and_then(|s| s.strip_prefix('-'))
            && let Some(c) = opt.chars().next()
        {
            return Err(Fault {
                builtin: Some("zcurses"),
                ..Fault::error(format!("bad option: -{c}"))
            });
        }
        if let ["char", _, ch] = args.as_mut_slice()
            && !char_valid
        {
            *ch = "";
        }
        if args.is_empty() {
            return Err(Fault {
                builtin: Some("zcurses"),
                ..Fault::error("not enough arguments")
            });
        }
        let init = args == ["init"] && self.modules.curses.windows.is_empty();
        let config = if init {
            let mut dim = |name, default| {
                self.get(name)
                    .and_then(|v| std::str::from_utf8(&v.scalar()).ok()?.parse::<usize>().ok())
                    .filter(|&n| n > 0)
                    .unwrap_or(default)
            };
            let output = platform::file(fds, 1)?;
            let (cols, rows) = if output.is_terminal() {
                Console::default().size().unwrap_or((80, 24))
            } else {
                (dim("COLUMNS", 80), dim("LINES", 24))
            };
            let mut entry = self.terminal_entry();
            // Redirected, embedded sessions can still use the virtual screen
            // when the host has no terminal description.
            if entry.values.is_empty() {
                entry = terminfo::builtin("xterm-256color").unwrap_or_default();
            }
            Some(([rows, cols, 0, 0], entry))
        } else {
            None
        };

        let interruptible = self.host.is_some();
        let physical = self.curses_owns_terminal();
        let screen = Arc::make_mut(&mut self.modules.curses);
        let mut out = String::new();
        let mut assign = vec![];
        let mut warnings = vec![];
        let mut ok = if let Some((size, entry)) = config {
            if screen.add("stdscr", size, None).is_none() {
                return Ok(1);
            }
            if screen.pairs.is_empty() {
                screen.capabilities(&entry);
            }
            screen.delay = 166;
            screen.motion = false;
            screen.active = true;
            screen.redraw = false;
            out.push_str("\x1b[?1049h\x1b[2J");
            true
        } else if args == ["init"] {
            true
        } else {
            screen
                .command(&args, &mut out, &mut assign, &mut warnings)
                .is_some()
        };

        if init && platform::file(fds, 1)?.is_terminal() && platform::file(fds, 0)?.is_terminal() {
            let mut console = Console::default();
            console.bracketed_paste(false);
            #[cfg(unix)]
            console.cbreak()?;
            #[cfg(windows)]
            console.enter()?;
            screen.console = Some(Arc::new(Mutex::new(console)));
            screen.display = Some(Arc::new(Display(Mutex::new(Some(
                platform::file(fds, 1)?.try_clone()?,
            )))));
        }
        if !out.is_empty() {
            let result = platform::file(fds, 1).and_then(|mut f| f.write_all(out.as_bytes()));
            if result.is_err() {
                self.restore_curses_terminal();
                return result.map(|()| 0).map_err(Into::into);
            }
            if !screen.active {
                screen.take_display();
            }
        }
        if physical != self.curses_owns_terminal() {
            self.sync_curses_signals()?;
        }

        if ok && args.first() == Some(&"input") {
            let screen = Arc::make_mut(&mut self.modules.curses);
            if args.len() == 5 && !screen.mouse_supported {
                warnings.push("current mouse mode is not supported".into());
                ok = false;
            } else {
                match screen.input(&args[1..], fds, &mut assign, interruptible) {
                    Ok(result) => ok = result,
                    Err(error) => {
                        self.restore_curses_terminal();
                        return Err(error);
                    }
                }
            }
        }
        if !ok && args.first() == Some(&"input") && interruptible && self.signal_ready() {
            self.last = 1;
            self.pending_signals(fds);
            if self.jump.is_some() {
                return Ok(self.last);
            }
        }
        for message in warnings {
            let fault = Fault {
                builtin: Some("zcurses"),
                ..Fault::error(message)
            };
            self.report_at(fault, fds, self.line);
        }
        if !ok {
            return Ok(1);
        }
        for (name, data) in assign {
            if !params::identifier(&name) {
                self.abort_expansion();
                return Err(Fault::error(format!("not an identifier: {name}")));
            }
            let array = matches!(data, Data::Array(_));
            if let Err(error) = self.assign(&name, data, false, fds) {
                self.abort_expansion();
                if array && error.message.starts_with("read-only variable: ") {
                    self.report_at(error, fds, self.line);
                    return Ok(0);
                }
                return Err(error);
            }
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
        screen.command(args, &mut out, &mut assigned, &mut Vec::new())?;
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
        assert!(
            screen
                .add("outside", [1, 1, 4, 0], Some("stdscr"))
                .is_none()
        );
        assert!(screen.add("huge", [usize::MAX, 2, 0, 0], None).is_none());
    }

    #[test]
    fn commands_share_cells_and_validate_inputs() {
        let mut screen = Screen::default();
        assert!(command(&mut screen, &["refresh"]).is_none());
        screen.add("stdscr", [4, 6, 0, 0], None).unwrap();
        screen.capabilities(&terminfo::builtin("xterm").unwrap());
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
        assert!(command(&mut screen, &["move", "sub", "-1", "0"]).is_none());
        assert!(command(&mut screen, &["char", "sub", ""]).is_none());
        assert!(command(&mut screen, &["delwin", "stdscr"]).is_none());
        assert!(command(&mut screen, &["delwin", "sub"]).is_some());
    }

    #[test]
    fn mouse_sequences() {
        assert_eq!(
            strings(MouseEvent::parse(b"\x1b[<28;4;7M").unwrap().data("PRESSED")),
            ["0", "3", "6", "0", "PRESSED1", "SHIFT", "CTRL", "ALT"]
        );
        assert_eq!(
            strings(
                MouseEvent::parse(b"\x1b[<64;1;2m")
                    .unwrap()
                    .data("RELEASED")
            ),
            ["0", "0", "1", "0", "RELEASED4"]
        );
        for bad in [
            "",
            "\x1b[<0;0;1M",
            "\x1b[<0;1;0M",
            "\x1b[<0;1;2;3M",
            "\x1b[<x;1;2M",
        ] {
            assert!(MouseEvent::parse(bad.as_bytes()).is_none(), "{bad}");
        }
    }
}

#[cfg(test)]
#[path = "../tests/curses_differential.rs"]
mod curses_differential;
