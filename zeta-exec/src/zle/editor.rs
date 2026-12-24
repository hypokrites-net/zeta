// Editing, word motion, kill buffers and vi operators follow Src/Zle/zle_{misc,move,word,vi,utils}.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::undo::Change;
use crate::{Data, Parameter, Result, history::History, params::Numeric};
pub(super) use history::SearchKey;
mod history;
mod motion;
mod vi;
mod widgets;
mod words;
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
    time::Instant,
};
pub(super) use vi::gives_range;

#[derive(Clone, Default)]
pub(super) struct Line {
    pub text: Vec<char>,
    pub cursor: usize,
    pub mark: usize,
    pub event: usize,
}
impl Line {
    fn new(text: &str, event: usize) -> Self {
        let text: Vec<_> = text.chars().collect();
        Self {
            cursor: text.len(),
            text,
            event,
            mark: 0,
        }
    }
    // Indices in BUFFER still count code points. Only editor operations
    // on characters cross a whole base and its following marks.
    fn backward(&self, mut p: usize, count: usize, combining: bool) -> usize {
        if !combining {
            return p.saturating_sub(count);
        }
        for _ in 0..count {
            if p == 0 {
                break;
            }
            p -= 1;
            let mut start = p;
            while start > 0 && super::display::mark(self.text[start]) {
                start -= 1;
            }
            if super::display::base_char(self.text[start]) {
                p = start;
            }
        }
        p
    }
    fn forward(&self, mut p: usize, count: usize, combining: bool) -> usize {
        if !combining {
            return p.saturating_add(count).min(self.text.len());
        }
        for _ in 0..count {
            if p >= self.text.len() {
                break;
            }
            let base = super::display::base_char(self.text[p]);
            p += 1;
            while base && p < self.text.len() && super::display::mark(self.text[p]) {
                p += 1;
            }
        }
        p
    }
    fn bol(&self, p: usize) -> usize {
        self.text[..p]
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |i| i + 1)
    }
    fn eol(&self, p: usize) -> usize {
        self.text[p..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(self.text.len(), |i| i + p)
    }
    fn first_nonblank(&self, p: usize) -> usize {
        let bol = self.bol(p);
        bol + self.text[bol..self.eol(p)]
            .iter()
            .take_while(|c| c.is_whitespace())
            .count()
    }
    pub(super) fn splice(&mut self, r: Range<usize>, s: &[char]) {
        let adjust = |p: usize| {
            if p < r.start {
                p
            } else {
                r.start + s.len() + p.saturating_sub(r.end)
            }
        };
        self.cursor = adjust(self.cursor);
        if self.mark > r.start {
            self.mark = adjust(self.mark);
        }
        self.text.splice(r, s.iter().copied());
    }
}
#[derive(Default, Clone)]
pub(super) struct Memory {
    ring: VecDeque<(Vec<char>, bool)>,
    pub next: Option<usize>,
    pub stack: Vec<(Vec<u8>, usize)>,
    vi_search: Option<(String, bool)>,
    pub last_search: String,
    /// The text of the last incremental search that was given up.
    last_aborted: String,
    /// The last match of one.
    match_span: Range<usize>,
    pub local_history: bool,
    registers: BTreeMap<char, (Vec<char>, bool)>,
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Outcome {
    #[default]
    Editing,
    Accept,
    Interrupt,
    Eof,
}
#[derive(Clone, Default)]
pub(super) struct Search {
    pub origin: Line,
    pub query: String,
    pub forward: bool,
    pub failed: bool,
    pub vi: bool,
    original_direction: bool,
    pattern: bool,
    /// The pattern has been looked for from here.
    compiled: bool,
    extended_glob: bool,
    matched: Option<Range<usize>>,
    sensitive: bool,
    /// Where in the line the last match is.
    at: usize,
    /// The event and the place where the search for another pattern begins.
    again: (usize, usize),
    /// What each key began with.
    spots: Vec<history::Spot>,
    /// The widget that began it, and the keymap before.
    pub widget: String,
    pub map: String,
    /// How many keys waited, if a widget gave the text to look for.
    pub keep: Option<usize>,
    /// It has ended, and the hook for that is still to run.
    pub over: bool,
}
/// What becomes of a key of a search.
#[derive(Default)]
pub(super) enum SearchEnd {
    /// The search took it and goes on.
    #[default]
    None,
    /// It ended the search.
    Taken,
    /// It ended the search and is still to be read.
    Again,
    /// It ended the search and its widget runs as part of it.
    Run,
}
impl Search {
    /// Whether the line is a match (isearch_active).
    fn active(&self) -> bool {
        !self.vi && !self.failed && self.matched.is_some()
    }
}
/// Whether a builtin widget reads a motion for what it does.
pub(super) fn operator(w: &str) -> bool {
    matches!(
        w,
        "vi-delete"
            | "vi-change"
            | "vi-yank"
            | "vi-indent"
            | "vi-unindent"
            | "vi-up-case"
            | "vi-down-case"
            | "vi-oper-swap-case"
    )
}
/// An operator that waits for its range.
#[derive(Clone)]
pub(super) struct Operator {
    name: String,
    /// The widget whose key, typed again, takes whole lines.
    pub widget: String,
    /// The widget before it.
    last: String,
    count: Option<i32>,
    /// `V` or `v` came before the motion: whole lines, or not.
    whole: Option<bool>,
}
/// A widget is running that gives an operator its range.
#[derive(Clone)]
pub(super) struct Motion {
    operator: Operator,
    from: Line,
    /// The argument typed for it alone.
    count: Option<i32>,
    /// It set the mark: the range begins there and not at the cursor.
    marked: bool,
    lines: bool,
    /// A builtin widget of a key, which still reads a character.
    pub reads: bool,
}
/// Calls a hook of the user, if there is one of this name, on the editor as it
/// is in the middle of a widget.
pub(super) type Hook<'a> = dyn FnMut(&mut Editor, &str, Option<&str>) + 'a;
/// What a builtin widget works with.
pub(super) struct Context<'a> {
    pub history: &'a History,
    pub words: &'a str,
    pub extended_glob: bool,
    pub hook: &'a mut Hook<'a>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dispatch {
    Key,
    Widget,
    Vared,
}

#[derive(Clone)]
pub(crate) struct Editor {
    pub(super) line: Line,
    pub(super) map: String,
    pub(super) last: String,
    /// The widget before the first of this line.
    pub(super) before: String,
    /// The operator that the widget of the last key was a motion for.
    pub(super) ran: Option<String>,
    /// The status of the last search, or of the widget that read a key.
    pub(super) read_status: i32,
    pub(super) widget: String,
    pub(super) keys: Vec<u8>,
    /// A key had a widget since the last call of the redraw hook.
    pub(super) key_ran: bool,
    pub(super) terminal_pending: (usize, fn() -> usize),
    pub(super) queued: usize,
    pub(super) pushed_keys: Vec<Vec<u8>>,
    pub(super) prebuffer: String,
    pub(super) numeric: Option<i32>,
    pub(super) radix: u32,
    // argument-base resets the accumulator even inside a wrapper widget.
    pub(super) first_digit: bool,
    pub(super) prefix: bool,
    pub(super) recursion: usize,
    /// The subshell level it edits in: a subshell of a widget has no active editor.
    pub(crate) level: u32,
    /// The scope of the widget's own function, which has the parameters: a
    /// local there is no other one.
    pub(crate) scope: usize,
    /// The first prompt of the line is made: it sees none of the parameters.
    pub(super) prompting: bool,
    pub(super) prompts: Option<(String, String)>,
    pub(super) prompt_status: i32,
    pub(super) vared_prompts: Option<(String, String)>,
    pub(super) shown_list: String,
    pub(super) end_list: bool,
    pub(super) result: Outcome,
    /// What ended the line, unless a key did.
    pub(super) ended_by: Option<crate::Jump>,
    pub(super) combining: bool,
    pub(super) ignore_eof: bool,
    /// IGNORE_EOF answered the end-of-file key with its message.
    pub(super) eof_refused: bool,
    /// When TMOUT runs out, if it is set.
    pub(super) alarm: Option<Instant>,
    /// The last key, or the start of the line.
    pub(super) last_key: Instant,
    /// TMOUT ended the shell.
    pub(super) timed_out: bool,
    pub(super) memory: Memory,
    pub(super) pending: Option<String>,
    pub(super) search: Option<Search>,
    pub(super) named: Option<String>,
    /// The keymap before the prompt for a command.
    pub(super) named_map: String,
    pub(super) last_named: String,
    pub(super) operator: Option<Operator>,
    pub(super) moving: Option<Box<Motion>>,
    /// A widget of the user reads the keys of a builtin widget.
    pub(super) within: bool,
    /// Where history-search-backward came to, and for which text.
    searched: Option<(usize, usize, String)>,
    pub(super) visual: Option<bool>,
    pub(super) redraw: bool,
    pub(super) deferred_paint: bool,
    pub(super) clear_screen: bool,
    pub(super) trash: bool,
    pub(super) vichange: bool,
    pub(super) message: String,
    pub(super) predisplay: String,
    pub(super) postdisplay: String,
    pub(super) regions: Vec<Vec<u8>>,
    pub(super) menu: Option<super::completion::Menu>,
    pub(super) auto_suffix: Option<super::completion::Suffix>,
    /// compadd -R: called at the next key that may remove the suffix. As in
    /// zsh it outlives a suffix that an edit has settled.
    pub(super) suffix_function: Option<std::sync::Arc<[u8]>>,
    /// The parameter vared edits.
    pub(super) vared_name: Vec<u8>,
    /// The line as the last completion left it.
    pub(super) completed: Option<Vec<char>>,
    pub(super) matches: Option<super::listing::Matches>,
    pub(super) listing: String,
    pub(super) list_pager: Option<super::listing::Pager>,
    pub(super) computil: super::computil::State,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// The number of the last change.
    changes: usize,
    /// The running widget has recorded a change.
    chained: bool,
    /// The line as the running widget found it: edits since then are not yet
    /// on the undo list (UNDO_CHANGE_NO and undo N record them).
    pub(super) base: Option<Line>,
    drafts: BTreeMap<usize, Line>,
    current: usize,
    pub(super) overwrite: bool,
    insert_start: usize,
    /// The number of the last change before the text that is being inserted.
    vi_start: Option<usize>,
    recording: Option<ViChange>,
    previous: Option<ViChange>,
    replaying: bool,
    last_yank: Option<Yank>,
    pub(super) pasted: Option<Range<usize>>,
    pub(super) register: Option<char>,
    pub(super) copies: Vec<(char, String)>,
    pub(super) clipboard: Option<Vec<char>>,
    marks: BTreeMap<char, usize>,
    last_find: Option<(String, char)>,
    goal_col: Option<usize>,
    remaining_lines: i32,
    pub(super) dispatch: Dispatch,
    pub(super) bell_requested: bool,
}
#[derive(Clone)]
struct ViChange {
    keys: Vec<u8>,
    count: Option<i32>,
    register: Option<char>,
}
#[derive(Clone)]
struct Yank {
    span: Range<usize>,
    cursor: usize,
    index: usize,
    after: bool,
    vi: bool,
}
impl Editor {
    /// Built-in display regions never appear in $region_highlight.
    pub(super) fn highlights(&self, palette: &super::Palette) -> Vec<Vec<u8>> {
        let mut regions = Vec::new();
        let mut add = |name, layer, range: Range<usize>| {
            if !range.is_empty()
                && let Some(spec) = palette.context(name)
            {
                regions.push(
                    format!("{} {} layer={layer},{spec}", range.start, range.end).into_bytes(),
                );
            }
        };
        let line = &self.line;
        add("default", 0, 0..line.text.len());
        if let Some(whole) = self.visual {
            let mut span = self.region();
            if whole {
                span = line.bol(line.cursor.min(line.mark))..line.eol(line.cursor.max(line.mark));
            }
            add("region", 20, span);
        }
        if let Some(search) = &self.search
            && search.active()
            && let Some(span) = &search.matched
        {
            add("isearch", 20, span.clone());
        }
        if let Some(suffix) = &self.auto_suffix {
            add(
                "suffix",
                10,
                line.cursor.saturating_sub(suffix.length)..line.cursor,
            );
        }
        if let Some(span) = &self.pasted {
            add("paste", 15, span.clone());
        }
        regions.extend_from_slice(&self.regions);
        // $PREDISPLAY stands before the line, and `P` counts from its start.
        let before = self.predisplay.chars().count();
        for region in &mut regions {
            if region.first() == Some(&b'P') {
                region.remove(0);
            } else if before > 0
                && let Ok(text) = std::str::from_utf8(region)
                && let Some((start, rest)) = text.split_once(' ')
                && let Some((end, rest)) = rest.split_once(' ')
                && let (Ok(start), Ok(end)) = (start.parse::<usize>(), end.parse::<usize>())
            {
                let (start, end) = (start.saturating_add(before), end.saturating_add(before));
                *region = format!("{start} {end} {rest}").into_bytes();
            }
        }
        regions
    }

    /// ^C, or a trap that returned an error. What reads keys of its own ends
    /// alone, otherwise the line does. True if the bell is to ring.
    pub(super) fn interrupt(&mut self) -> bool {
        if self.listmax_asking() {
            self.answer_listmax(None);
        } else if self.menu.as_ref().is_some_and(|menu| menu.selecting()) {
            self.menu = None;
            self.message.clear();
        } else if self.named.take().is_some() {
            self.map = std::mem::take(&mut self.named_map);
        } else {
            let search = self.search.take();
            if let Some(search) = &search {
                self.map.clone_from(&search.map);
                self.read_status = -1;
            }
            match search {
                Some(search) if !search.vi => {
                    self.line = search.origin;
                    self.last = search.widget;
                }
                _ => {
                    self.result = Outcome::Interrupt;
                    // A recursive edit goes back to the widget that began it.
                    self.moving = None;
                    return self.pending.take().is_some() | self.operator.take().is_some();
                }
            }
        }
        true
    }

    pub(crate) fn in_completion(&self) -> bool {
        self.matches.is_some()
    }

    pub(crate) fn cursor(&self) -> usize {
        self.line.cursor
    }

    pub(crate) fn text(&self) -> String {
        self.line.text.iter().collect()
    }

    pub(super) fn new(
        initial: &str,
        prebuffer: &str,
        event: usize,
        memory: Memory,
        vi: bool,
        overwrite: bool,
    ) -> Self {
        let line = Line::new(initial, event);
        Self {
            vi_start: vi.then_some(0),
            recording: vi.then(|| ViChange {
                keys: if overwrite {
                    b"R".to_vec()
                } else if initial.is_empty() {
                    b"o".to_vec()
                } else {
                    b"a".to_vec()
                },
                count: None,
                register: None,
            }),
            previous: None,
            replaying: false,
            changes: usize::from(!line.text.is_empty()),
            chained: false,
            undo: Change::between(&Line::new("", event), &line)
                .into_iter()
                .collect(),
            line,
            map: "main".into(),
            last: String::new(),
            before: String::new(),
            ran: None,
            read_status: 0,
            widget: String::new(),
            keys: vec![],
            key_ran: false,
            prebuffer: prebuffer.into(),
            terminal_pending: (0, || 0),
            queued: 0,
            pushed_keys: vec![],
            numeric: None,
            radix: 10,
            first_digit: false,
            prefix: false,
            recursion: 0,
            level: 0,
            scope: 0,
            prompting: false,
            prompts: None,
            prompt_status: 0,
            vared_prompts: None,
            shown_list: String::new(),
            end_list: false,
            result: Outcome::Editing,
            ended_by: None,
            combining: false,
            ignore_eof: false,
            eof_refused: false,
            alarm: None,
            last_key: Instant::now(),
            timed_out: false,
            memory,
            pending: None,
            search: None,
            named: None,
            named_map: String::new(),
            last_named: String::new(),
            operator: None,
            moving: None,
            within: false,
            searched: None,
            visual: None,
            redraw: false,
            deferred_paint: false,
            clear_screen: false,
            trash: false,
            vichange: false,
            message: String::new(),
            predisplay: String::new(),
            postdisplay: String::new(),
            regions: vec![],
            menu: None,
            auto_suffix: None,
            suffix_function: None,
            vared_name: vec![],
            completed: None,
            matches: None,
            listing: String::new(),
            list_pager: None,
            computil: Default::default(),
            base: None,
            redo: vec![],
            drafts: BTreeMap::new(),
            current: event,
            overwrite,
            insert_start: 0,
            last_yank: None,
            pasted: None,
            register: None,
            copies: Vec::new(),
            clipboard: None,
            marks: BTreeMap::new(),
            last_find: None,
            goal_col: None,
            remaining_lines: 0,
            dispatch: Dispatch::Key,
            bell_requested: false,
        }
    }
    pub(crate) fn key_arrived(&mut self) {
        if self.alarm.is_some() {
            self.last_key = Instant::now();
        }
    }
    pub(super) fn remember(&mut self, old: Line) {
        if let Some(mut change) = Change::between(&old, &self.line) {
            self.redo.clear();
            self.changes += 1;
            change.number = self.changes;
            change.joined = std::mem::replace(&mut self.chained, true);
            self.undo.push(change);
        }
    }
    /// The last change of a widget. All that it did is undone together.
    pub(super) fn end_changes(&mut self, old: Line) {
        self.remember(old);
        self.chained = false;
    }
    /// The line as it is now is not the widget's doing.
    fn rebase(&mut self) {
        if let Some(base) = &mut self.base {
            base.clone_from(&self.line);
        }
    }
    /// What the running widget did so far becomes a change of its own.
    pub(crate) fn settle(&mut self) {
        if let Some(base) = self.base.take() {
            self.remember(base);
            self.base = Some(self.line.clone());
        }
    }
    /// The changes of one insertion are undone together.
    fn join_changes(&mut self) {
        if let Some(start) = self.vi_start.take() {
            let changes = self.undo.iter_mut().rev();
            for change in changes.take_while(|change| change.number > start + 1) {
                change.joined = true;
            }
        }
    }
    pub(super) fn record_keys(&mut self, w: &str) {
        if self.operator.is_some()
            && (w == "digit-argument"
                || w == "vi-digit-or-beginning-of-line" && self.numeric.is_some())
        {
            return;
        }
        if self.recording.is_none()
            && self.map == "vicmd"
            && (matches!(
                w,
                "vi-add-next"
                    | "vi-add-eol"
                    | "vi-insert"
                    | "vi-insert-bol"
                    | "vi-change"
                    | "vi-change-eol"
                    | "vi-change-whole-line"
                    | "vi-open-line-above"
                    | "vi-open-line-below"
                    | "vi-delete"
                    | "vi-delete-char"
                    | "vi-backward-delete-char"
                    | "vi-kill-eol"
                    | "vi-indent"
                    | "vi-unindent"
                    | "vi-replace"
                    | "vi-replace-chars"
                    | "vi-substitute"
                    | "vi-put-after"
                    | "vi-put-before"
                    | "vi-join"
                    | "vi-oper-swap-case"
                    | "vi-swap-case"
                    | "vi-up-case"
                    | "vi-down-case"
            ))
        {
            self.recording = Some(ViChange {
                keys: vec![],
                count: self.numeric,
                register: self.register,
            });
        }
        if let Some(change) = &mut self.recording {
            change.keys.extend(&self.keys);
        }
    }
    /// The same for a builtin widget that one of the user calls: `.` then
    /// types the key of that one again.
    pub(super) fn record_called(&mut self, w: &str) {
        if self.recording.is_none() {
            self.record_keys(w);
        }
    }
    pub(super) fn record_literal(&mut self, keys: &[u8]) {
        if let Some(change) = &mut self.recording {
            change.keys.extend(keys);
        }
    }
    pub(super) fn finish_change(&mut self, ok: bool) {
        // A shell widget can observe or use an end-of-line position between
        // nested zle calls. Enforce command-mode bounds on return to the loop.
        if !self.within {
            self.clamp_vi();
        }
        if std::mem::take(&mut self.vichange) {
            // A widget asked to be the change `.` repeats. Keep the key that
            // invoked it, not the insert that was open when the line started.
            self.recording = None;
            self.replaying = false;
            if ok {
                self.previous = Some(ViChange {
                    keys: self.keys.clone(),
                    count: self.numeric,
                    register: self.register,
                });
            }
            return;
        }
        if self.map == "vicmd" && self.operator.is_none() && self.pending.is_none() {
            self.replaying = false;
            if let Some(change) = self.recording.take()
                && ok
            {
                self.previous = Some(change);
            }
        }
    }
    pub(super) fn repeat_change(&mut self) -> Option<Vec<u8>> {
        if self.operator.take().is_some() {
            self.recording = None;
            return None;
        }
        let change = self.previous.as_mut()?;
        if let Some(count) = self.numeric {
            change.count = Some(count);
        }
        if let Some(reg) = self.register {
            change.register = Some(reg);
        } else if let Some(c @ '1'..='8') = change.register {
            change.register = char::from_u32(c as u32 + 1);
        }
        self.numeric = change.count;
        self.register = change.register;
        self.replaying = true;
        Some(change.keys.clone())
    }
    /// Whether `parameter` or `set` knows this name.
    pub(crate) fn has_parameter(name: &str) -> bool {
        matches!(
            name,
            "PREDISPLAY"
                | "POSTDISPLAY"
                | "PENDING"
                | "KEYS_QUEUED_COUNT"
                | "region_highlight"
                | "BUFFER"
                | "LBUFFER"
                | "RBUFFER"
                | "CURSOR"
                | "MARK"
                | "HISTNO"
                | "NUMERIC"
                | "REGION_ACTIVE"
                | "ZLE_RECURSIVE"
                | "SUFFIX_ACTIVE"
                | "SUFFIX_START"
                | "SUFFIX_END"
                | "CUTBUFFER"
                | "UNDO_CHANGE_NO"
                | "PREBUFFER"
                | "WIDGET"
                | "LASTWIDGET"
                | "KEYMAP"
                | "KEYS"
                | "CONTEXT"
                | "ZLE_STATE"
                | "LASTSEARCH"
                | "LASTABORTEDSEARCH"
                | "ISEARCHMATCH_ACTIVE"
                | "ISEARCHMATCH_START"
                | "ISEARCHMATCH_END"
        )
    }
    /// The number of the event that is edited.
    pub(crate) fn event(&self) -> usize {
        self.current
    }
    /// Whether a completion function runs, so that `compadd` can add matches.
    #[cfg(windows)]
    pub(crate) fn completes(&self) -> bool {
        self.matches.is_some()
    }
    pub(crate) fn parameter(&self, name: &str) -> Option<Parameter> {
        if self.prompting {
            return None;
        }
        let l = &self.line;
        let s: String = match name {
            "PREDISPLAY" => self.predisplay.clone(),
            "POSTDISPLAY" => self.postdisplay.clone(),
            "PENDING" => (self.terminal_pending.0 + (self.terminal_pending.1)()).to_string(),
            "KEYS_QUEUED_COUNT" => {
                (self.queued + self.pushed_keys.iter().map(Vec::len).sum::<usize>()).to_string()
            }
            "region_highlight" => {
                return Some(Parameter {
                    data: Data::Array(self.regions.clone()),
                    ..Default::default()
                });
            }
            "BUFFER" => l.text.iter().collect(),
            "LBUFFER" => l.text[..l.cursor].iter().collect(),
            "RBUFFER" => l.text[l.cursor..].iter().collect(),
            "CURSOR" => l.cursor.to_string(),
            "MARK" if self.moving.as_ref().is_some_and(|m| !m.marked) => "-1".into(),
            "MARK" => l.mark.to_string(),
            "HISTNO" => l.event.to_string(),
            "NUMERIC" => self.numeric?.to_string(),
            "REGION_ACTIVE" => self
                .visual
                .map_or(0, |line| if line { 2 } else { 1 })
                .to_string(),
            "ZLE_RECURSIVE" => self.recursion.to_string(),
            "SUFFIX_ACTIVE" => self.suffix_length().to_string(),
            "SUFFIX_START" => l.cursor.saturating_sub(self.suffix_length()).to_string(),
            "SUFFIX_END" => l.cursor.to_string(),
            "CUTBUFFER" => self
                .memory
                .ring
                .front()
                .map(|(text, _)| text.iter().collect())
                .unwrap_or_default(),
            "UNDO_CHANGE_NO" => (self.changes
                + usize::from(self.base.as_ref().is_some_and(|b| b.text != l.text)))
            .to_string(),
            "PREBUFFER" => self.prebuffer.clone(),
            "WIDGET" => self.widget.clone(),
            "LASTWIDGET" if self.last.is_empty() => self.before.clone(),
            "LASTWIDGET" => self.last.clone(),
            "KEYMAP" => self.map.clone(),
            "CONTEXT" if self.vared_prompts.is_some() => "vared".into(),
            "CONTEXT" if self.prebuffer.is_empty() => "start".into(),
            "CONTEXT" => "cont".into(),
            "ZLE_STATE" => {
                let history = match self.memory.local_history {
                    true => "localhistory",
                    false => "globalhistory",
                };
                let mode = if self.overwrite {
                    "overwrite"
                } else {
                    "insert"
                };
                let mut words = [history, mode];
                words.sort();
                words.join(" ")
            }
            "LASTSEARCH" => self.memory.last_search.clone(),
            "LASTABORTEDSEARCH" => self.memory.last_aborted.clone(),
            "ISEARCHMATCH_ACTIVE" => {
                let active = self.search.as_ref().is_some_and(Search::active);
                u8::from(active).to_string()
            }
            "ISEARCHMATCH_START" => self.memory.match_span.start.to_string(),
            "ISEARCHMATCH_END" => self.memory.match_span.end.to_string(),
            "KEYS" => {
                return Some(Parameter {
                    data: Data::Scalar(self.keys.clone()),
                    readonly: true,
                    ..Default::default()
                });
            }
            _ => return None,
        };
        let num = matches!(
            name,
            "CURSOR"
                | "MARK"
                | "HISTNO"
                | "NUMERIC"
                | "REGION_ACTIVE"
                | "ZLE_RECURSIVE"
                | "SUFFIX_ACTIVE"
                | "SUFFIX_START"
                | "SUFFIX_END"
                | "UNDO_CHANGE_NO"
                | "ISEARCHMATCH_ACTIVE"
                | "ISEARCHMATCH_START"
                | "ISEARCHMATCH_END"
        );
        Some(Parameter {
            numeric_value: if num {
                s.parse().ok().map(crate::arithmetic::Number::Int)
            } else {
                None
            },
            data: Data::Scalar(s.into_bytes()),
            readonly: matches!(
                name,
                "WIDGET"
                    | "LASTWIDGET"
                    | "PREBUFFER"
                    | "KEYMAP"
                    | "ZLE_RECURSIVE"
                    | "SUFFIX_ACTIVE"
                    | "SUFFIX_START"
                    | "SUFFIX_END"
                    | "UNDO_CHANGE_NO"
                    | "CONTEXT"
                    | "ZLE_STATE"
                    | "LASTSEARCH"
                    | "LASTABORTEDSEARCH"
                    | "ISEARCHMATCH_ACTIVE"
            ),
            number: if num {
                Numeric::Integer(10)
            } else {
                Numeric::None
            },
            ..Default::default()
        })
    }
    /// Set a parameter, except HISTNO: that one calls a hook.
    pub(crate) fn set(&mut self, name: &str, value: &Data) -> Option<Result<()>> {
        if let "PREDISPLAY" | "POSTDISPLAY" = name {
            let text = String::from_utf8_lossy(&value.clone().scalar()).into_owned();
            if name == "PREDISPLAY" {
                self.predisplay = text;
            } else {
                self.postdisplay = text;
            }
            return Some(Ok(()));
        }
        if name == "region_highlight" {
            self.regions = value
                .clone()
                .fields()
                .iter()
                .map(|r| region_entry(r))
                .collect();
            return Some(Ok(()));
        }
        if !matches!(
            name,
            "BUFFER"
                | "LBUFFER"
                | "RBUFFER"
                | "CURSOR"
                | "MARK"
                | "NUMERIC"
                | "REGION_ACTIVE"
                | "CUTBUFFER"
        ) {
            return None;
        }
        let bytes = value.clone().scalar();
        let s = String::from_utf8_lossy(&bytes);
        let n = s.parse::<i32>().unwrap_or(0);
        let p = n.max(0) as usize;
        if matches!(name, "BUFFER" | "LBUFFER" | "RBUFFER" | "CURSOR") {
            self.auto_suffix = None;
            self.menu = None;
        }
        let l = &mut self.line;
        match name {
            "BUFFER" => {
                l.text = s.chars().collect();
                l.cursor = l.cursor.min(l.text.len());
                l.mark = l.mark.min(l.text.len());
            }
            "LBUFFER" => {
                l.text.splice(0..l.cursor, s.chars());
                l.cursor = s.chars().count();
                l.mark = l.mark.min(l.text.len());
            }
            "RBUFFER" => {
                l.text.splice(l.cursor.., s.chars());
                l.mark = l.mark.min(l.text.len());
            }
            "CURSOR" => l.cursor = p.min(l.text.len()),
            "MARK" => self.set_mark(p.min(self.line.text.len())),
            "NUMERIC" => self.numeric = Some(n),
            "REGION_ACTIVE" => self.visual = (n != 0).then_some(n == 2),
            "CUTBUFFER" => {
                self.memory.ring.pop_front();
                self.memory.ring.push_front((s.chars().collect(), false));
            }
            _ => unreachable!(),
        }
        Some(Ok(()))
    }
    /// Set a parameter to what it was, or empty. False if it is not one that
    /// can be set.
    pub(crate) fn restore(&mut self, name: &str, value: Option<&Data>) -> bool {
        if name == "NUMERIC" && value.is_none() {
            self.numeric = None;
            return true;
        }
        if value.is_none() && matches!(name, "CURSOR" | "MARK" | "REGION_ACTIVE") {
            return true;
        }
        let empty = Data::Array(vec![]);
        self.set(name, value.unwrap_or(&empty)).is_some()
    }
    fn suffix_length(&self) -> usize {
        self.auto_suffix.as_ref().map_or(0, |s| s.length)
    }
    fn count(&self) -> usize {
        self.numeric.unwrap_or(1).unsigned_abs().min(1_000_000) as usize
    }
    fn vertical(&mut self, down: bool) -> bool {
        let l = &mut self.line;
        let bol = l.bol(l.cursor);
        let col = *self.goal_col.get_or_insert(l.cursor - bol);
        let target = if down {
            let e = l.eol(l.cursor);
            if e == l.text.len() {
                return false;
            }
            e + 1
        } else {
            if bol == 0 {
                return false;
            }
            l.bol(bol - 1)
        };
        l.cursor = (target + col).min(l.eol(target));
        true
    }
    fn cut(&mut self, r: Range<usize>, kill: bool, whole: bool, copy: bool) {
        if kill {
            self.save_cut(r.clone(), whole, copy);
        }
        if !copy {
            self.line.splice(r, &[]);
        }
    }
    fn save_cut(&mut self, r: Range<usize>, whole: bool, copy: bool) {
        let text = self.line.text[r.clone()].to_vec();
        let reg = self.register.take();
        if reg != Some('_') {
            if let Some(reg) = reg {
                if matches!(reg, '*' | '+') {
                    self.copies.push((reg, text.iter().collect()));
                }
                let entry = self
                    .memory
                    .registers
                    .entry(reg.to_ascii_lowercase())
                    .or_default();
                if reg.is_uppercase() {
                    if whole && !entry.0.is_empty() {
                        entry.0.push('\n');
                    }
                    entry.0.extend(&text);
                } else {
                    entry.0 = text.clone();
                }
                entry.1 = whole;
            }
            let consecutive = self.last.contains("kill")
                && self.widget.contains("kill")
                && !self.widget.starts_with("vi-");
            if consecutive && let Some((top, _)) = self.memory.ring.front_mut() {
                if r.end <= self.line.cursor {
                    top.splice(0..0, text);
                } else {
                    top.extend(text);
                }
            } else {
                self.memory.ring.push_front((text, whole));
                self.memory.ring.truncate(35);
            }
            if let Some(buf) = self.memory.ring.front() {
                if !copy {
                    for key in ('1'..='8').rev() {
                        if let Some(prev) = self.memory.registers.remove(&key) {
                            self.memory
                                .registers
                                .insert(char::from(key as u8 + 1), prev);
                        }
                    }
                }
                self.memory
                    .registers
                    .insert(if copy { '0' } else { '1' }, buf.clone());
            }
        }
    }
    /// Change the keymap, as selectkeymap does. The user's hook gets the old one.
    pub(super) fn select_keymap(&mut self, name: &str, hook: &mut Hook) {
        if self.map != name {
            let old = std::mem::replace(&mut self.map, name.into());
            hook(self, "zle-keymap-select", Some(&old));
        }
    }
    /// The change of a command that goes on in insert mode begins here.
    fn begin_change(&mut self) {
        self.vi_start.get_or_insert(self.changes);
    }
    fn begin_insert(&mut self, hook: &mut Hook) {
        self.begin_change();
        self.select_keymap("main", hook);
        self.insert_start = self.line.cursor;
    }
    fn paste(&mut self, after: bool, vi: bool) -> bool {
        if self.register == Some('_') {
            self.register = None;
            return true;
        }
        let item = if matches!(self.register, Some('*' | '+')) {
            self.register = None;
            self.clipboard.take().map(|text| (text, false))
        } else if let Some(reg) = self.register.take() {
            self.memory
                .registers
                .get(&reg.to_ascii_lowercase())
                .cloned()
        } else {
            self.memory.ring.front().cloned()
        };
        let Some((text, whole)) = item else {
            return false;
        };
        if let Some(linewise) = self.visual.take() {
            let start = self.line.cursor.min(self.line.mark);
            let end = self.line.cursor.max(self.line.mark);
            let range = if linewise {
                self.line.bol(start)..self.line.eol(end)
            } else {
                start..(end + 1).min(self.line.text.len())
            };
            let mut at = range.start;
            self.save_cut(range.clone(), linewise, false);
            let mut replacement = text;
            if !linewise && whole {
                if range.end < self.line.text.len() {
                    replacement.push('\n');
                }
                if at > 0 {
                    replacement.insert(0, '\n');
                    at += 1;
                }
            }
            let n = replacement.len();
            self.line.splice(range, &replacement);
            self.line.cursor = if whole {
                self.line.first_nonblank(at)
            } else {
                (at + n).saturating_sub(1)
            };
            self.clamp_vi();
            return true;
        }
        self.paste_item(text, whole, after, vi, 0);
        true
    }
    fn paste_item(
        &mut self,
        mut text: Vec<char>,
        whole: bool,
        after: bool,
        vi: bool,
        index: usize,
    ) {
        let cursor = self.line.cursor;
        let l = &mut self.line;
        let start = if vi && whole {
            if after {
                let at = l.eol(l.cursor);
                text.insert(0, '\n');
                at
            } else {
                text.push('\n');
                l.bol(l.cursor)
            }
        } else {
            (l.cursor + usize::from(vi && after && l.cursor < l.eol(l.cursor))).min(l.text.len())
        };
        l.splice(start..start, &text);
        l.cursor = start + text.len();
        if vi {
            l.cursor = if whole {
                l.first_nonblank(start + usize::from(after))
            } else {
                l.cursor.saturating_sub(1)
            };
        }
        self.pasted = Some(start..start + text.len());
        self.last_yank = Some(Yank {
            span: start..start + text.len(),
            cursor,
            index,
            after,
            vi,
        });
    }
    pub(super) fn insert(&mut self, text: &str) {
        if self.widget.trim_start_matches('.') == "bracketed-paste"
            && let Some(linewise) = self.visual.take()
        {
            let mut span = self.region();
            if linewise {
                span = self.line.bol(span.start)..self.line.eol(span.end);
            }
            self.cut(span, true, linewise, false);
        }
        let magic = self.widget.trim_start_matches('.') == "magic-space";
        let chars: Vec<_> = if magic {
            text.repeat(self.count()).chars().collect()
        } else {
            text.chars().collect()
        };
        let at = self.line.cursor;
        let end = if self.overwrite {
            (at + chars.len()).min(self.line.eol(at))
        } else {
            at
        };
        self.line.splice(at..end, &chars);
        if magic && self.numeric.is_some_and(|n| n < 0) {
            self.line.cursor = at;
        }
    }
}

impl crate::Shell<'_> {
    pub(crate) fn run_vared(&mut self, args: &[Vec<u8>], fds: &crate::Descriptors) -> Result<i32> {
        let saved = self.vared_interrupted.replace(false);
        let result = self.vared(args, fds);
        let interrupted = std::mem::replace(&mut self.vared_interrupted, saved);
        if self.jump == Some(crate::Jump::TrapInterrupt) {
            return Ok(self.last);
        }
        if interrupted == Some(true) && result.is_ok() {
            self.jump = Some(crate::Jump::EndInput);
            return Ok(0);
        }
        result
    }

    /// What rings the bell, if it is to ring.
    pub(super) fn bell(&mut self) -> Option<Vec<u8>> {
        self.get("ZBEEP")
            .map(|v| super::keymap::parse_key(&v.scalar()))
            .or_else(|| self.options.contains("beep").then(|| vec![7]))
    }

    /// The key loop needs success or failure, but a called widget can also
    /// return the signed number of lines left to travel.
    pub(crate) fn run_zle_command(
        &mut self,
        args: &[Vec<u8>],
        fds: &crate::Descriptors,
    ) -> Result<i32> {
        let in_vared = self.vared_interrupted.is_some();
        let Some(editor) = self.editor.as_mut() else {
            return self.zle_command(args, fds);
        };
        let saved = editor.dispatch;
        editor.dispatch = if in_vared {
            Dispatch::Vared
        } else {
            Dispatch::Widget
        };
        editor.remaining_lines = 0;
        let result = self.zle_command(args, fds);
        let state = &mut *self.state;
        let Some(e) = state.editor.as_mut() else {
            return result;
        };
        e.dispatch = saved;
        let code = result?;
        if std::mem::take(&mut e.bell_requested) {
            // Key dispatch rings on failure. An explicit zle beep succeeds
            // and sends its bell to the tty, never to redirected output.
            use std::io::{IsTerminal, Write};
            if let Some(bytes) = self.bell() {
                for fd in [2, 1, 0] {
                    if let Ok(mut tty) = crate::platform::file(fds, fd)
                        && tty.is_terminal()
                        && tty.write_all(&bytes).is_ok()
                    {
                        break;
                    }
                }
            }
            return Ok(code);
        }
        if e.result == Outcome::Interrupt {
            if let Some(interrupted) = &mut state.vared_interrupted {
                *interrupted = true;
            }
            self.jump = Some(crate::Jump::EndInput);
            return Ok(code);
        }
        let remaining = std::mem::take(&mut e.remaining_lines);
        Ok(if code != 0 && remaining != 0 {
            remaining
        } else {
            code
        })
    }
}

/// zsh keeps a region_highlight entry as its start, end and attributes plus
/// a memo that ends at a comma, a blank or a NUL; later fields are dropped
/// (Src/Zle/zle_refresh.c set_region_highlight).
fn region_entry(raw: &[u8]) -> Vec<u8> {
    let raw = raw.split(|b| *b == 0).next().unwrap_or_default();
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    let mut fields = raw.split(blank).filter(|f| !f.is_empty());
    let (Some(start), Some(end), Some(spec)) = (fields.next(), fields.next(), fields.next()) else {
        return raw.to_vec();
    };
    // A comma can stand before the memo, with or without a blank.
    let at = spec.windows(6).position(|part| part == b",memo=");
    let (spec, memo) = at.map_or((spec, None), |at| (&spec[..at], Some(&spec[at + 1..])));
    let spec = spec.strip_suffix(b",").unwrap_or(spec);
    let mut entry = [start, end, spec].join(&b' ');
    if let Some(memo) = memo
        .or(fields.next())
        .and_then(|f| f.strip_prefix(b"memo="))
    {
        entry.extend_from_slice(b" memo=");
        entry.extend(memo.iter().take_while(|b| **b != b','));
    }
    entry
}

#[cfg(test)]
#[test]
fn region_entries_keep_one_memo_up_to_its_end() {
    for (raw, kept) in [
        (
            "0 4 fg=green memo=someplugin",
            "0 4 fg=green memo=someplugin",
        ),
        ("0 4 fg=green memo=a,future=b", "0 4 fg=green memo=a"),
        ("0 4 fg=green memo=a fifth", "0 4 fg=green memo=a"),
        ("0 4 fg=green memo=so\0me", "0 4 fg=green memo=so"),
        ("0 4 bold", "0 4 bold"),
        ("0 4 fg=green, memo=a", "0 4 fg=green memo=a"),
        ("0 4 fg=green,memo=a", "0 4 fg=green memo=a"),
    ] {
        assert_eq!(region_entry(raw.as_bytes()), kept.as_bytes(), "{raw}");
    }
}

#[cfg(test)]
#[path = "../tests/widgets_differential.rs"]
mod widgets_differential;
