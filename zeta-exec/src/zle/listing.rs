// Match groups and list colors follow Src/Zle/compresult.c and complist.c.
// Copyright (c) 1999 Sven Wischnowsky. See THIRD-PARTY-NOTICES.md.
use super::completion::display_only;
use crate::pattern::{Flags, Pattern};
use std::{collections::HashSet, path::Path};
use unicode_width::UnicodeWidthChar;

#[derive(Clone)]
pub(super) struct Alignment {
    pub parts: Vec<(Option<char>, String)>,
    pub leading_anchors: String,
    pub gaps: Vec<usize>,
}

#[derive(Clone)]
pub(super) struct Candidate {
    pub alignment: Option<Alignment>,
    pub word: String,
    pub quoted: bool,
    pub ignored_suffix: String,
    pub display: String,
    pub quoted_display: Option<String>,
    pub explicit_display: bool,
    pub kind: &'static str,
    pub target_kind: &'static str,
    pub hidden: bool,
    pub line: bool,
    pub add_space: bool,
    pub auto_slash: bool,
    pub ending: super::completion::Ending,
    pub raw: super::completion::Raw,
    pub keep_quote: bool,
}

pub(super) fn quote_filename(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, &c) in value.iter().enumerate() {
        if c.is_ascii_control() {
            // A backslash and a newline together would be no text at all.
            out.extend(crate::expansion::dollar_quote(&[c], false));
            continue;
        }
        if c == b' ' || b"\\'\"`$*?[](){}|;&<>!#".contains(&c) || i == 0 && b"~=".contains(&c) {
            out.push(b'\\');
        }
        out.push(c);
    }
    out
}

pub(super) fn file_kind(path: &Path) -> &'static str {
    let Ok(meta) = path.symlink_metadata() else {
        return "no";
    };
    metadata_kind(&meta)
}

pub(super) fn target_kind(path: &Path) -> &'static str {
    path.metadata().as_ref().map_or("or", metadata_kind)
}

fn metadata_kind(meta: &std::fs::Metadata) -> &'static str {
    if meta.is_symlink() {
        return "ln";
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let ty = meta.file_type();
        let mode = meta.permissions().mode();
        if meta.is_dir() {
            return match mode & 0o1002 {
                0o1002 => "tw",
                0o1000 => "st",
                0o0002 => "ow",
                _ => "di",
            };
        }
        if ty.is_socket() {
            return "so";
        }
        if ty.is_fifo() {
            return "pi";
        }
        if ty.is_block_device() {
            return "bd";
        }
        if ty.is_char_device() {
            return "cd";
        }
        if mode & 0o4000 != 0 {
            return "su";
        }
        if mode & 0o2000 != 0 {
            return "sg";
        }
        if mode & 0o111 != 0 {
            return "ex";
        }
    }
    if meta.is_dir() { "di" } else { "fi" }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Duplicates {
    Remove,
    Consecutive,
    Keep,
}

#[derive(Default, Clone)]
pub(super) struct Group {
    pub name: String,
    pub unsorted: bool,
    pub reverse: bool,
    pub numeric: bool,
    pub sort_match: bool,
    pub legacy_duplicates: Option<Duplicates>,
    /// compadd -1 and -2. Without them a match is kept once.
    pub duplicates: Option<Duplicates>,
    pub explanations: Vec<(String, Option<usize>)>,
    pub packed: bool,
    pub rows_first: bool,
    pub entries: Vec<Candidate>,
}

#[derive(Default, Clone)]
pub(super) struct Matches {
    pub groups: Vec<Group>,
}

#[derive(Default)]
pub(super) struct Listing {
    pub text: String,
    /// Several groups hold the same single match, so there is no choice.
    pub single: bool,
    lines: Vec<(usize, usize)>,
}
impl Listing {
    fn push(&mut self, text: &str, width: usize, columns: usize, matches: usize) {
        if !self.lines.is_empty() {
            self.text.push('\n');
        }
        self.text.push_str(text);
        let lines = width.div_ceil(columns).max(1);
        self.lines.push((lines, matches));
    }

    pub fn count(&self) -> usize {
        self.lines.iter().map(|&(_, matches)| matches).sum()
    }

    pub fn rows(&self) -> usize {
        self.lines.iter().map(|&(rows, _)| rows).sum()
    }
}

struct Entry<'a> {
    candidate: &'a Candidate,
    display: std::borrow::Cow<'a, str>,
    width: usize,
    marker: Option<char>,
}

struct Grid<'a> {
    group: &'a Group,
    entries: Vec<Entry<'a>>,
    rows: usize,
    widths: Vec<usize>,
    uniform_span: usize,
    packed: bool,
}

impl<'a> Grid<'a> {
    fn new(group: &'a Group, columns: usize, follow_links: bool) -> Self {
        let entries: Vec<_> = group
            .visible()
            .into_iter()
            .map(|candidate| {
                let display = super::display::visible(
                    candidate
                        .quoted_display
                        .as_deref()
                        .unwrap_or(&candidate.display),
                );
                let kind = if candidate.kind == "ln" && follow_links {
                    candidate.target_kind
                } else {
                    candidate.kind
                };
                let marker = type_marker(kind);
                let width = cell_width(&display) + usize::from(marker.is_some());
                Entry {
                    candidate,
                    display,
                    width,
                    marker,
                }
            })
            .collect();
        let cell = entries
            .iter()
            .filter(|e| !e.candidate.line)
            .map(|e| e.width)
            .max()
            .unwrap_or(1)
            .max(1)
            + 2;
        let count = entries.iter().filter(|e| !e.candidate.line).count();
        let cols = (columns / cell).min(count);
        let mut grid = Self {
            group,
            entries,
            rows: count.div_ceil(cols.max(1)),
            widths: vec![if cols == 0 { 0 } else { cell }; cols.max(1)],
            uniform_span: (cell * cols).saturating_sub(2),
            packed: false,
        };
        if group.packed && cols != 0 {
            let widths: Vec<_> = grid
                .entries
                .iter()
                .filter(|e| !e.candidate.line)
                .map(|e| e.width)
                .collect();
            grid.pack(columns, &widths);
        }
        grid
    }

    fn pack(&mut self, columns: usize, entries: &[usize]) {
        // Try denser layouts only while they save a row. For column-first
        // lists, a different row count also changes which entries share a column.
        let max_cols =
            (columns / (entries.iter().copied().min().unwrap_or(0) + 4)).min(entries.len());
        for cols in (self.widths.len() + 1..=max_cols).rev() {
            let rows = entries.len().div_ceil(cols);
            if rows >= self.rows {
                break;
            }
            let mut widths = vec![0; cols];
            for (i, &width) in entries.iter().enumerate() {
                let col = if self.group.rows_first {
                    i % cols
                } else {
                    i / rows
                };
                widths[col] = widths[col].max(width + 2 * usize::from(col + 1 < cols));
            }
            if widths.iter().sum::<usize>() < columns {
                if !self.group.rows_first {
                    widths.truncate(entries.len().div_ceil(rows));
                }
                self.rows = rows;
                self.widths = widths;
                self.packed = true;
                break;
            }
        }
    }

    fn widen(&mut self, span: usize) {
        let count = self.widths.len();
        if self.packed || count > 1 {
            let extra = (span + 2).saturating_sub(self.widths.iter().sum()) / count;
            for width in &mut self.widths {
                *width += extra;
            }
        }
    }
}

impl Group {
    fn compare(&self, a: &Candidate, b: &Candidate) -> std::cmp::Ordering {
        // Display strings sort before plain matches, one-per-line ones first.
        let rank = |m: &Candidate| (!m.explicit_display, !m.line);
        if !self.sort_match && rank(a) != rank(b) {
            return rank(a).cmp(&rank(b));
        }
        if self.legacy_duplicates.is_some() && display_only(a) && display_only(b) {
            return std::cmp::Ordering::Equal;
        }
        let (a, b) = if self.sort_match {
            (&a.word, &b.word)
        } else {
            (&a.display, &b.display)
        };
        let order = if self.numeric {
            numeric_order(a.as_bytes(), b.as_bytes())
        } else {
            a.cmp(b)
        };
        if self.reverse { order.reverse() } else { order }
    }

    /// The matches in their order, repeated ones left out as makearray
    /// (Src/Zle/compcore.c) does. compctl's groups drop theirs on their own.
    fn ordered(&self) -> Vec<&Candidate> {
        let mut entries: Vec<_> = self.entries.iter().collect();
        let same =
            |a: &Candidate, b: &Candidate| a.word == b.word && !display_only(a) && !display_only(b);
        let once = self.legacy_duplicates.is_none() && self.duplicates != Some(Duplicates::Keep);
        if !self.unsorted {
            entries.sort_by(|a, b| self.compare(a, b));
        } else if once && self.duplicates.is_none() {
            let mut sorted: Vec<_> = self.entries.iter().enumerate().collect();
            sorted.sort_by(|(_, a), (_, b)| self.compare(a, b));
            let repeated: HashSet<_> = sorted
                .windows(2)
                .filter(|pair| same(pair[0].1, pair[1].1))
                .map(|pair| pair[1].0)
                .collect();
            let mut index = 0..;
            entries.retain(|_| !repeated.contains(&index.next().unwrap()));
        }
        if once {
            entries.dedup_by(|a, b| same(a, b));
        }
        entries
    }

    /// The matches a list shows: those that would look alike appear once.
    fn visible(&self) -> Vec<&Candidate> {
        let mut seen = HashSet::new();
        let mut entries = self.ordered();
        entries.retain(|m| !m.hidden);
        match self.duplicates {
            _ if self.legacy_duplicates.is_some() => {}
            Some(Duplicates::Keep) => {}
            Some(_) => entries.dedup_by(|a, b| {
                !a.explicit_display && !b.explicit_display && a.display == b.display
            }),
            None => {
                entries.retain(|m| seen.insert((&m.display, m.explicit_display.then_some(&m.word))))
            }
        }
        entries
    }
}

impl Matches {
    pub fn add(&mut self, mut group: Group) {
        if let Some(existing) = self.groups.iter_mut().find(|g| {
            g.name == group.name
                && g.unsorted == group.unsorted
                && g.reverse == group.reverse
                && g.numeric == group.numeric
                && g.sort_match == group.sort_match
                && g.legacy_duplicates == group.legacy_duplicates
                && g.duplicates == group.duplicates
        }) {
            if !group.entries.is_empty() {
                if existing.entries.is_empty() {
                    existing.packed = group.packed;
                    existing.rows_first = group.rows_first;
                } else {
                    existing.packed &= group.packed;
                    existing.rows_first &= group.rows_first;
                }
            }
            for (header, count) in group.explanations {
                if let Some((_, previous)) =
                    existing.explanations.iter_mut().find(|(s, _)| *s == header)
                {
                    *previous = previous.zip(count).map(|(a, b)| a + b);
                } else {
                    existing.explanations.push((header, count));
                }
            }
            existing.entries.append(&mut group.entries);
        } else if !group.entries.is_empty() || !group.explanations.is_empty() {
            // The default group is there before the function runs.
            let default = group.name == "default"
                && !(group.unsorted || group.reverse || group.numeric || group.sort_match)
                && group.duplicates.is_none()
                && group.legacy_duplicates.is_none();
            let at = if default { 0 } else { self.groups.len() };
            self.groups.insert(at, group);
        }
    }

    #[cfg(test)]
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().flat_map(|group| {
            group
                .entries
                .iter()
                .filter(|entry| group.legacy_duplicates.is_none() || !display_only(entry))
                .map(|entry| entry.word.as_str())
        })
    }

    /// How many matches there are.
    pub fn count(&self) -> usize {
        let count = |g: &Group| {
            let entries = g.ordered();
            if g.legacy_duplicates.is_none() {
                entries.len()
            } else {
                entries.iter().filter(|e| !display_only(e)).count()
            }
        };
        self.groups.iter().map(count).sum()
    }

    fn sort(&mut self) {
        for g in &mut self.groups {
            if g.unsorted {
                continue;
            }
            let mut entries = std::mem::take(&mut g.entries);
            entries.sort_by(|a, b| g.compare(a, b));
            g.entries = entries;
        }
    }

    pub fn finish(
        &mut self,
        columns: usize,
        types: bool,
        complist: bool,
        colors: Option<&str>,
        prompt: &super::display::Prompt<'_>,
    ) -> (Vec<Candidate>, Listing) {
        self.sort();
        let mut words: Vec<Candidate> = vec![];
        let mut single = true;
        for group in &mut self.groups {
            match group.legacy_duplicates {
                None => {
                    let entries = group.ordered();
                    single &= entries.len() <= 1;
                    words.extend(entries.into_iter().cloned());
                }
                Some(duplicates) => {
                    single = false;
                    match duplicates {
                        Duplicates::Remove => {
                            let mut seen = HashSet::new();
                            group.entries.retain(|entry| {
                                display_only(entry) || seen.insert(entry.word.clone())
                            });
                        }
                        Duplicates::Consecutive => group.entries.dedup_by(|a, b| {
                            !display_only(a) && !display_only(b) && a.word == b.word
                        }),
                        Duplicates::Keep => {}
                    }
                    words.extend(group.entries.iter().filter(|m| !display_only(m)).cloned());
                }
            }
        }
        let mut listing = self.render(columns, types, complist, colors, prompt);
        listing.single = single && words.windows(2).all(|pair| pair[0].word == pair[1].word);
        (words, listing)
    }

    pub fn list_lines(&self, columns: usize, types: bool) -> usize {
        self.render(columns, types, false, None, &Default::default())
            .rows()
    }

    fn render(
        &self,
        columns: usize,
        types: bool,
        complist: bool,
        colors: Option<&str>,
        prompt: &super::display::Prompt<'_>,
    ) -> Listing {
        let columns = columns.max(1);
        let mut colors = Colors::new(colors, complist);
        let mut grids: Vec<_> = self
            .groups
            .iter()
            .map(|g| Grid::new(g, columns, colors.follow_links))
            .collect();
        let uniform_span = grids.iter().map(|g| g.uniform_span).max().unwrap_or(0);
        for grid in grids.iter_mut().filter(|g| !g.packed) {
            grid.widen(uniform_span);
        }
        let span = grids
            .iter()
            .map(|g| {
                if g.packed {
                    g.widths.iter().sum::<usize>().saturating_sub(2)
                } else {
                    g.uniform_span
                }
            })
            .max()
            .unwrap_or(0);
        let mut listing = Listing::default();
        for mut grid in grids {
            grid.widen(span);
            let group = &grid.group.name;
            colors.group = group;
            for (header, count) in &grid.group.explanations {
                let header = header
                    .replace("%%", "\0")
                    .replace("%n", &count.map_or_else(|| "-1".into(), |n| n.to_string()))
                    .replace('\0', "%%");
                for line in prompt.expand(&header).split('\n') {
                    listing.push(line, screen_width(line), columns, 0);
                }
            }
            let (lines, entries): (Vec<_>, Vec<_>) =
                grid.entries.iter().partition(|e| e.candidate.line);
            for entry in lines {
                for (i, line) in entry.candidate.display.split('\n').enumerate() {
                    // Only the plain list expands prompt escapes here.
                    let line = super::display::visible(line);
                    let line = if complist || grid.group.legacy_duplicates.is_some() {
                        line.into_owned()
                    } else {
                        prompt.expand(&line)
                    };
                    let mut styled = String::new();
                    colors.paint(&mut styled, "no", &line);
                    colors.end(&mut styled);
                    listing.push(&styled, screen_width(&line), columns, usize::from(i == 0));
                }
            }
            let mut remaining = entries.len();
            for row in 0..grid.rows {
                let mut text = String::new();
                let mut count = 0;
                let mut row_width = 0;
                for (col, &width) in grid.widths.iter().enumerate() {
                    let i = if grid.group.rows_first {
                        row * grid.widths.len() + col
                    } else {
                        col * grid.rows + row
                    };
                    let last = col + 1 == grid.widths.len();
                    if let Some(entry) = entries.get(i) {
                        colors.entry(&mut text, entry, types);
                        count += 1;
                        remaining -= 1;
                        let has_marker = types
                            && entry.marker.is_some()
                            && (complist || !entry.candidate.explicit_display);
                        let display_width =
                            entry.width - usize::from(entry.marker.is_some() && !has_marker);
                        let pad = width.saturating_sub(display_width);
                        row_width += if last {
                            entry.width
                        } else {
                            width.max(entry.width)
                        };
                        if complist {
                            colors.padding(&mut text, pad.saturating_sub(2));
                            if !last {
                                colors.padding(&mut text, 2);
                            }
                        } else if !last {
                            text.extend(std::iter::repeat_n(' ', pad));
                        }
                    } else {
                        if complist {
                            colors.padding(
                                &mut text,
                                if last { width.saturating_sub(2) } else { width },
                            );
                        }
                        if remaining > 0 {
                            break;
                        }
                    }
                }
                listing.push(&text, row_width, columns, count);
            }
        }
        listing
    }
}

fn type_marker(kind: &str) -> Option<char> {
    match kind {
        "di" | "st" | "ow" | "tw" => Some('/'),
        "ln" | "or" => Some('@'),
        "ex" | "su" | "sg" => Some('*'),
        "pi" => Some('|'),
        "so" => Some('='),
        "bd" => Some('#'),
        "cd" => Some('%'),
        _ => None,
    }
}

fn cell_width(text: &str) -> usize {
    text.chars().filter_map(UnicodeWidthChar::width).sum()
}

fn screen_width(text: &str) -> usize {
    let mut chars = text.chars();
    let mut width = 0;
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.as_str().starts_with('[') {
            chars.next();
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        } else {
            width += c.width().unwrap_or(0);
        }
    }
    width
}

#[derive(Clone)]
pub(super) struct Pager {
    lines: std::collections::VecDeque<(String, (usize, usize))>,
    shown: usize,
    shown_matches: usize,
    total_rows: usize,
    total_matches: usize,
    prompt: String,
    columns: usize,
    page_size: usize,
    local: super::keymap::Map,
    main: super::keymap::Map,
    keys: Vec<u8>,
}

impl Pager {
    pub fn new(
        text: String,
        list: Listing,
        prompt: String,
        columns: usize,
        page_size: usize,
        local: super::keymap::Map,
        main: super::keymap::Map,
    ) -> Self {
        Self {
            total_rows: list.rows(),
            total_matches: list.count(),
            lines: text
                .split('\n')
                .map(str::to_owned)
                .zip(list.lines)
                .collect(),
            shown: 0,
            shown_matches: 0,
            prompt: if prompt.is_empty() {
                "%SAt %p: Hit TAB for more, or the character to insert%s".into()
            } else {
                prompt
            },
            columns,
            page_size,
            local,
            main,
            keys: vec![],
        }
    }

    pub fn advance(&mut self, editor: &mut super::Editor, amount: usize) -> bool {
        let start = self.shown;
        let mut lines = vec![];
        while self.shown - start < amount {
            let Some((line, (height, matches))) = self.lines.pop_front() else {
                break;
            };
            lines.push(line);
            self.shown_matches += matches;
            self.shown += height;
        }
        editor.listing = lines.join("\n");
        if self.lines.is_empty() {
            editor.message.clear();
            return false;
        }
        editor.message = self.prompt(start == 0);
        true
    }

    pub fn input(&mut self, editor: &mut super::Editor, key: Option<u8>) -> bool {
        use super::keymap::Binding;
        let Some(key) = key else {
            editor.message.clear();
            return false;
        };
        self.keys.push(key);
        let local = self
            .local
            .get(&self.keys)
            .filter(|b| **b != Binding::name("undefined-key"));
        let binding = local.or_else(|| self.main.get(&self.keys));
        let widget = match binding {
            Some(Binding::Widget(widget)) => widget.trim_start_matches('.'),
            None if self
                .local
                .keys()
                .chain(self.main.keys())
                .any(|k| k.starts_with(&self.keys)) =>
            {
                return true;
            }
            _ => "",
        };
        let amount = match widget {
            "accept-line"
            | "down-history"
            | "down-line-or-history"
            | "down-line-or-search"
            | "vi-down-line-or-history" => 1,
            "complete-word"
            | "menu-complete"
            | "expand-or-complete"
            | "expand-or-complete-prefix"
            | "menu-expand-or-complete"
            | "menu-select" => self.page_size,
            _ => {
                editor.message.clear();
                if !matches!(widget, "send-break" | "accept-search") && key != 3 {
                    editor.pushed_keys.push(std::mem::take(&mut self.keys));
                }
                return false;
            }
        };
        self.keys.clear();
        self.advance(editor, amount)
    }

    fn prompt(&self, top: bool) -> String {
        let total = self.total_rows;
        let line = format!("{}/{total}", self.shown);
        let matches = format!("{}/{}", self.shown_matches, self.total_matches);
        let position = if top {
            "Top".into()
        } else {
            format!("{}%", self.shown * 100 / total)
        };
        let mut format = String::new();
        let mut chars = self.prompt.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                format.push(c);
                continue;
            }
            match chars.next() {
                Some('l') => format.push_str(&line),
                Some('L') => format.push_str(&format!("{line:9}")),
                Some('m') => format.push_str(&matches),
                Some('M') => format.push_str(&format!("{matches:9}")),
                Some('p') => format.push_str(&position.replace('%', "%%")),
                Some('P') => format.push_str(&format!("{position:6}").replace('%', "%%")),
                Some(c) => format.extend(['%', c]),
                None => break,
            }
        }
        let expanded = super::display::Prompt::default().expand(&format);
        let mut result = String::new();
        let mut chars = expanded.chars();
        let mut width = 0;
        while let Some(c) = chars.next() {
            if c == '\x1b' && chars.as_str().starts_with('[') {
                result.push(c);
                result.push(chars.next().unwrap());
                for c in chars.by_ref() {
                    result.push(c);
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
                continue;
            }
            if c == '\n' {
                break;
            }
            width += c.width().unwrap_or(0);
            if width <= self.columns.saturating_sub(3) {
                result.push(c);
            }
        }
        result
    }
}

struct ColorRule {
    group: Option<Pattern>,
    selector: ColorSelector,
    styles: Vec<String>,
}
enum ColorSelector {
    Kind(String),
    Suffix(String),
    Pattern(Pattern),
}
struct Colors<'a> {
    enabled: bool,
    left: String,
    right: String,
    reset: Option<String>,
    active: Option<String>,
    rules: Vec<ColorRule>,
    group: &'a str,
    follow_links: bool,
    complist: bool,
}

impl<'a> Colors<'a> {
    fn new(source: Option<&str>, complist: bool) -> Self {
        let mut colors = Self {
            enabled: source.is_some(),
            left: "\x1b[".into(),
            right: "m".into(),
            reset: None,
            active: None,
            rules: vec![],
            group: "",
            follow_links: false,
            complist,
        };
        let mut rest = source.unwrap_or("").trim_start_matches(':');
        while !rest.is_empty() {
            let (group, rule) = if let Some(group) = rest.strip_prefix('(') {
                let (name, Some(rule)) = color_split(group, ')', true) else {
                    break;
                };
                (Some(name), rule)
            } else {
                (None, rest)
            };
            let (pat, rule) = rule.strip_prefix('=').map_or((false, rule), |r| (true, r));
            let (name, Some(value)) = color_split(rule, '=', pat) else {
                break;
            };
            let (value, next) = color_split(value, ':', false);
            rest = next.unwrap_or("").trim_start_matches(':');

            let group = if let Some(group) = group {
                let Ok(group) = Pattern::compile(group.as_bytes(), true, Flags::default()) else {
                    continue;
                };
                Some(group)
            } else {
                None
            };
            let selector = if pat {
                let Ok(pattern) = Pattern::compile(name.as_bytes(), true, Flags::default()) else {
                    continue;
                };
                ColorSelector::Pattern(pattern)
            } else if let Some(suffix) = name.strip_prefix('*') {
                ColorSelector::Suffix(decode_color(suffix))
            } else {
                ColorSelector::Kind(name.into())
            };
            let mut styles = vec![];
            let mut next_style = Some(value);
            while let Some(value) = next_style {
                let (style, next) = if pat {
                    color_split(value, '=', false)
                } else {
                    (value, None)
                };
                styles.push(decode_color(style));
                next_style = next;
            }
            if !pat && name == "ln" && styles[0] == "target" {
                colors.follow_links = true;
                continue;
            }
            colors.rules.push(ColorRule {
                group,
                selector,
                styles,
            });
        }
        if let Some(rule) = colors.rule("lc", None) {
            colors.left = rule.styles[0].clone();
        }
        if let Some(rule) = colors.rule("rc", None) {
            colors.right = rule.styles[0].clone();
        }
        colors.reset = colors.rule("ec", None).map(|rule| rule.styles[0].clone());
        colors
    }

    fn rule(&self, kind: &str, group: Option<&str>) -> Option<&ColorRule> {
        self.rules.iter().find(|rule| {
            matches!(&rule.selector, ColorSelector::Kind(k) if k == kind)
                && in_color_group(rule, group)
        })
    }

    fn style(&self, kind: &str, group: Option<&str>) -> String {
        self.rule(kind, group)
            .map(|rule| rule.styles[0].clone())
            .unwrap_or_else(|| {
                match kind {
                    "di" => "1;31",
                    "ex" => "1;32",
                    "or" => return self.style("ln", group),
                    "ln" => "1;36",
                    "pi" => "33",
                    "so" => "1;35",
                    "bd" | "cd" => "1;33",
                    "su" => "37;41",
                    "sg" => "30;43",
                    "tw" => "30;42",
                    "ow" => "34;42",
                    "st" => "37;44",
                    _ => "0",
                }
                .into()
            })
    }

    fn set(&mut self, out: &mut String, style: String) {
        if self.enabled && self.active.as_ref() != Some(&style) {
            out.push_str(&self.left);
            out.push_str(&style);
            out.push_str(&self.right);
            self.active = Some(style);
        }
    }

    fn paint(&mut self, out: &mut String, kind: &str, text: &str) {
        self.set(out, self.style(kind, Some(self.group)));
        out.push_str(text);
    }

    fn end(&mut self, out: &mut String) {
        if let Some(reset) = &self.reset {
            out.push_str(reset);
            self.active = None;
        } else {
            self.set(out, self.style("no", None));
        }
    }

    fn padding(&mut self, out: &mut String, width: usize) {
        if width != 0 {
            self.set(out, self.style("sp", Some(self.group)));
            out.extend(std::iter::repeat_n(' ', width));
            self.end(out);
        }
    }

    fn entry(&mut self, out: &mut String, entry: &Entry<'_>, types: bool) {
        let m = entry.candidate;
        let mut kind = m.kind;
        if kind == "ln" && (self.follow_links || m.target_kind == "or") {
            kind = m.target_kind;
        }
        let subject = m.quoted_display.as_deref().unwrap_or(&m.display);
        let selected = self
            .enabled
            .then(|| {
                self.rules.iter().find_map(|rule| {
                    if !in_color_group(rule, Some(self.group)) {
                        return None;
                    }
                    let ColorSelector::Pattern(pattern) = &rule.selector else {
                        return None;
                    };
                    let captures = pattern.capture_ranges(subject)?;
                    Some((rule.styles.clone(), captures))
                })
            })
            .flatten();

        if let Some((styles, captures)) = selected {
            self.set(out, styles[0].clone());
            if styles.len() == 1 || entry.display != subject {
                out.push_str(&entry.display);
            } else {
                let mut active = vec![0];
                let mut next = vec![0];
                for (i, c) in entry.display.chars().enumerate() {
                    next.truncate(1);
                    next.extend(
                        captures
                            .iter()
                            .take(styles.len() - 1)
                            .enumerate()
                            .filter(|(_, range)| range.as_ref().is_some_and(|r| r.contains(&i)))
                            .map(|(n, _)| n + 1),
                    );
                    let shared = active.iter().zip(&next).take_while(|(a, b)| a == b).count();
                    while active.len() > shared {
                        active.pop();
                        self.set(out, self.style("no", None));
                        self.set(out, styles[*active.last().unwrap()].clone());
                    }
                    for &color in &next[shared..] {
                        self.set(out, self.style("no", None));
                        self.set(out, styles[color].clone());
                        active.push(color);
                    }
                    out.push(c);
                }
            }
        } else if kind == "fi" {
            let suffix = self.rules.iter().find(|rule| {
                matches!(&rule.selector, ColorSelector::Suffix(suffix) if subject.ends_with(suffix))
                    && in_color_group(rule, Some(self.group))
            });
            self.set(
                out,
                suffix.map_or_else(
                    || self.style(kind, Some(self.group)),
                    |rule| rule.styles[0].clone(),
                ),
            );
            out.push_str(&entry.display);
        } else {
            self.paint(out, kind, &entry.display);
        }
        if types
            && let Some(marker) = entry.marker
            && (self.complist || !m.explicit_display)
        {
            self.end(out);
            self.set(out, self.style("tc", Some(self.group)));
            out.push(marker);
        }
        self.end(out);
    }
}

fn in_color_group(rule: &ColorRule, group: Option<&str>) -> bool {
    group
        .zip(rule.group.as_ref())
        .is_none_or(|(name, pattern)| pattern.matches(name.as_bytes()))
}

fn color_split(s: &str, separator: char, nesting: bool) -> (&str, Option<&str>) {
    let mut escaped = false;
    let mut depth: usize = 0;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            _ if c == separator && depth == 0 => return (&s[..i], Some(&s[i + c.len_utf8()..])),
            '(' if nesting => depth += 1,
            ')' if nesting => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    (s, None)
}

fn decode_color(s: &str) -> String {
    let mut chars = s.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('e' | 'E') => out.push('\x1b'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(c) => out.push(c),
            None => out.push('\\'),
        }
    }
    out
}

fn numeric_order(mut a: &[u8], mut b: &[u8]) -> std::cmp::Ordering {
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (an, tail) = a.split_at(a.iter().take_while(|n| n.is_ascii_digit()).count());
            a = tail;
            let (bn, tail) = b.split_at(b.iter().take_while(|n| n.is_ascii_digit()).count());
            b = tail;
            let digits = |n: &&u8| **n == b'0';
            let an = &an[an.iter().take_while(digits).count()..];
            let bn = &bn[bn.iter().take_while(digits).count()..];
            let cmp = an.len().cmp(&bn.len()).then_with(|| an.cmp(bn));
            if !cmp.is_eq() {
                return cmp;
            }
        } else {
            if x != y {
                return x.cmp(&y);
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
#[test]
fn display_strings_sort_before_plain_matches() {
    let entry = |word: &str, explicit_display, line| Candidate {
        alignment: None,
        word: word.into(),
        quoted: false,
        ignored_suffix: String::new(),
        display: word.into(),
        quoted_display: None,
        explicit_display,
        kind: "no",
        target_kind: "no",
        hidden: false,
        line,
        add_space: true,
        auto_slash: false,
        ending: Default::default(),
        raw: Default::default(),
        keep_quote: false,
    };
    let words = |sort_match| -> String {
        let mut matches = Matches::default();
        matches.add(Group {
            sort_match,
            entries: vec![
                entry("a", false, false),
                entry("b", true, false),
                entry("c", true, true),
            ],
            ..Default::default()
        });
        matches.sort();
        matches.words().collect()
    };
    assert_eq!(words(false), "cba");
    assert_eq!(words(true), "abc");
}

#[cfg(test)]
#[path = "../tests/listing_differential.rs"]
mod listing_differential;
