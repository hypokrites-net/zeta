//! ZLE read loop and widgets, following Src/Zle/zle_{main,thingy,params,hist}.c.
//! Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
mod carried;
pub(crate) use carried::Carried;
mod completion;
pub(crate) use completion::Controls;
mod computil;
mod cursor;
mod defaults;
mod display;
pub use display::replay_screen;
mod editor;
mod hooks;
mod input;
mod keymap;
mod listing;
mod terminal;
#[cfg(windows)]
pub use terminal::performance_nanos;
#[cfg(test)]
mod tests;
mod undo;
use crate::{
    Descriptors, Fault, InputResult, Interactive, Jump, Result, Shell, expansion, platform,
    session::Progress,
};
pub(crate) use display::{Abilities, Attributes, NearColor, Palette, parse_highlight_sgr};
use display::{Display, Prompt};
pub(crate) use editor::Editor;
use editor::{Context, Dispatch, Memory, Outcome, SearchEnd};

// An empty editor, for tests outside zle that run code as if a line were
// being edited.
#[cfg(test)]
pub(crate) fn test_editor() -> crate::Shared<Editor> {
    crate::Shared::new(Editor::new("", "", 1, Memory::default(), false, false))
}
use input::{Decoder, Key};
use keymap::Binding;
pub(crate) use keymap::Keymaps;
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};
pub(crate) use terminal::drawing_size;
pub use terminal::{Console, Input, Terminal};
use zeta_lex::nice_text;

pub(super) fn confirm_removal(
    term: &mut dyn Terminal,
    question: &str,
    beep: bool,
    wait: bool,
    interrupted: impl Fn() -> bool,
) -> io::Result<bool> {
    term.bracketed_paste(false);
    term.enter()?;
    term.write(display::visible(question).as_bytes())?;
    let bell = if beep { b"\x07".as_slice() } else { b"" };
    if wait {
        term.write(b"? (waiting ten seconds)")?;
        term.write(bell)?;
        std::thread::sleep(Duration::from_secs(10));
        term.write(b"\r\n")?;
    }
    term.write(b" [yn]? ")?;
    term.write(bell)?;
    // Typeahead must never authorize a deletion.
    let (buffered, arrived) = term.pending_input();
    let pending = buffered.saturating_add(arrived());
    let yes = if pending != 0 {
        // A Windows console can have key releases and resize records ahead
        // of the queued text. Give the reader time to skip those records.
        let mut remaining = pending;
        while remaining > 0 {
            match term.read(Some(Duration::from_millis(10)))? {
                Input::Byte(_) => remaining -= 1,
                Input::Resize => continue,
                Input::Eof | Input::Timeout => break,
            }
        }
        false
    } else {
        loop {
            // ^C can come as a signal and not as a key.
            match term.read(Some(Duration::from_millis(100)))? {
                _ if interrupted() => break false,
                Input::Byte(b'y' | b'Y') => break true,
                Input::Byte(b'n' | b'N' | b'\r' | b'\n' | 3 | 4) | Input::Eof => break false,
                Input::Byte(_) => term.write(bell)?,
                Input::Resize | Input::Timeout => continue,
            }
        }
    };
    term.write(if yes { b"y\r\n" } else { b"n\r\n" })?;
    term.restore()?;
    Ok(yes)
}

#[cfg(all(test, unix))]
#[test]
fn prompt_abbreviates_a_non_utf8_directory_on_byte_boundaries() {
    use std::os::unix::ffi::OsStrExt;
    let cwd = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/a\xff/sub"));
    let mut session = Interactive::with_io(cwd, Descriptors::new(), false).unwrap();
    session
        .shell
        .named_dirs
        .insert(b"base".to_vec(), b"/a\xff".to_vec());
    assert_eq!(
        session.shell.expand_prompt_percent("%~", &session.fds),
        "~base/sub"
    );
}

type Paint<'a> = dyn Fn(&Redisplay) -> io::Result<()> + Sync + 'a;
/// The editor's input lent to a widget: `zle .read-command` and
/// `zle .bracketed-paste` read the terminal as the editor loop would, after
/// the keys `zle -U` pushed.
type Reader<'a> = dyn Fn(WidgetRead, Vec<u8>) -> io::Result<WidgetGot> + Sync + 'a;
#[derive(Clone)]
pub(super) enum Refresh<'a> {
    Direct(&'a Paint<'a>, Option<&'a Reader<'a>>),
    /// The relay, and whether the editor lent its input.
    Relay(std::sync::mpsc::Sender<WidgetRequest>, bool),
}
impl Refresh<'_> {
    fn read(&self, read: WidgetRead, pushed: Vec<u8>) -> io::Result<WidgetGot> {
        match self {
            Refresh::Direct(_, Some(reader)) => reader(read, pushed),
            Refresh::Relay(output, true) => {
                let (tx, reply) = std::sync::mpsc::sync_channel(0);
                output
                    .send(WidgetRequest::Read(read, pushed, tx))
                    .map_err(|_| io::Error::other("editor input closed"))?;
                reply
                    .recv()
                    .map_err(|_| io::Error::other("editor input closed"))?
            }
            _ => Ok(WidgetGot::Raw(Input::Eof)),
        }
    }
}

// Lend the current terminal to another invocation of the ordinary key loop.
// Reads still drain the outer decoder first, including macro lookahead.
struct Nested<'a>(Option<Refresh<'a>>);
impl Terminal for Nested<'_> {
    fn widget_writer(&mut self) -> Option<&mut (dyn Terminal + Send)> {
        Some(self)
    }
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        if let Some(output) = &self.0
            && let WidgetGot::Size(size) = output.read(WidgetRead::Size, vec![])?
        {
            return Ok(size);
        }
        Ok((80, 24))
    }
    fn read(&mut self, timeout: Option<Duration>) -> io::Result<Input> {
        if let Some(output) = &self.0
            && let WidgetGot::Raw(input) = output.read(WidgetRead::Raw(timeout), vec![])?
        {
            return Ok(input);
        }
        Ok(Input::Eof)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Some(output) = self.0.clone() {
            Shell::send_refresh(
                output,
                Redisplay {
                    raw: Some(bytes.to_vec()),
                    ..Default::default()
                },
            )
            .map_err(|_| io::Error::other("editor output closed"))?;
        }
        Ok(())
    }
}
#[derive(Clone)]
pub(super) enum WidgetRead {
    Key(std::sync::Arc<keymap::Map>),
    Paste,
    Size,
    Raw(Option<Duration>),
    Character,
    /// Reads nothing: the time at which TMOUT runs out has changed.
    Alarm(Option<Instant>),
}
pub(super) enum WidgetGot {
    Key(input::Key),
    Paste(String),
    Size((usize, usize)),
    Raw(Input),
    Character(Vec<u8>),
}
pub(super) enum WidgetRequest {
    Paint(Box<WidgetRefresh>),
    Read(
        WidgetRead,
        Vec<u8>,
        std::sync::mpsc::SyncSender<io::Result<WidgetGot>>,
    ),
}
fn serve_read(
    decoder: &mut input::Decoder,
    t: &mut impl Terminal,
    wait: Option<Duration>,
    read: WidgetRead,
    pushed: &[u8],
) -> io::Result<WidgetGot> {
    decoder.push(pushed);
    Ok(match read {
        WidgetRead::Size => WidgetGot::Size(t.reported_size()?),
        WidgetRead::Raw(timeout) => WidgetGot::Raw(decoder.raw(t, timeout)?),
        WidgetRead::Alarm(at) => {
            decoder.alarm = at;
            WidgetGot::Raw(Input::Timeout)
        }
        WidgetRead::Character => match decoder.raw(t, None)? {
            Input::Byte(b) => WidgetGot::Character(decoder.character(t, b, wait)?),
            other => WidgetGot::Raw(other),
        },
        WidgetRead::Key(map) => WidgetGot::Key(decoder.key(t, &map, None, wait, None)?),
        WidgetRead::Paste => WidgetGot::Paste(decoder.paste(t, b"")?),
    })
}
/// A widget writer lent for reading on the widget's own thread.
struct Lent<'a>(&'a mut (dyn Terminal + Send));
impl Terminal for Lent<'_> {
    fn enter(&mut self) -> io::Result<()> {
        self.0.enter()
    }
    fn restore(&mut self) -> io::Result<()> {
        self.0.restore()
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        self.0.size()
    }
    fn reported_size(&self) -> io::Result<(usize, usize)> {
        self.0.reported_size()
    }
    fn read(&mut self, timeout: Option<Duration>) -> io::Result<Input> {
        self.0.read(timeout)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write(bytes)
    }
}

/// Like zsh's zlecore, skip the refresh while more input is already waiting:
/// the next key repaints anyway. Repainting every byte of a pasted or
/// driven line keeps the editor busy long enough that input written right
/// after the line can reach the tty after it returned to cooked mode, where
/// ISIG turns a ^Z or ^C into a signal and drops the byte.
/// A status message (zle -M) is still painted: the next key clears it.
fn typeahead(e: &Editor, decoder: &input::Decoder, exiting: bool) -> bool {
    let (buffered, arrived) = e.terminal_pending;
    e.result == Outcome::Editing
        && !exiting
        && e.message.is_empty()
        && (decoder.queued() > 0 || buffered > 0 || arrived() > 0)
}

pub(super) struct WidgetRefresh {
    frame: Redisplay,
    painted: std::sync::mpsc::SyncSender<io::Result<()>>,
}

// Consume pending screen changes once, whether the paint was requested by a
// widget or by the editor loop.
#[derive(Default, Clone)]
pub(super) struct Redisplay {
    context: Option<String>,
    prompts: Option<(String, String)>,
    raw: Option<Vec<u8>>,
    end_list: bool,
    redraw: bool,
    clear_screen: bool,
    trash: bool,
    listing: String,
    status: String,
    buffer: Vec<char>,
    cursor: usize,
    regions: Vec<Vec<u8>>,
    hlgroups: Option<std::sync::Arc<std::collections::BTreeMap<Vec<u8>, Vec<u8>>>>,
    palette: Palette,
    /// TRANSIENT_RPROMPT: the line is done, take its right prompt away.
    no_right: bool,
    combining: bool,
    single_line: bool,
    /// Shell code goes on after this: what it prints takes no attributes
    /// from the end of the line.
    plain: bool,
}

impl Redisplay {
    fn take(
        e: &mut Editor,
        options: crate::builtins::ShellOptions,
        hlgroups: Option<std::sync::Arc<std::collections::BTreeMap<Vec<u8>, Vec<u8>>>>,
        palette: Palette,
    ) -> Self {
        e.deferred_paint = false;
        let mut listing = std::mem::take(&mut e.listing);
        if options.contains("alwayslastprompt") && !listing.is_empty() {
            e.shown_list = std::mem::take(&mut listing);
        }
        let mut status = if let Some(s) = e.search.as_ref().filter(|s| !s.over) {
            if s.vi {
                format!("{}{}_", if s.forward { '/' } else { '?' }, s.query)
            } else {
                format!(
                    "{}{}-i-search: {}_",
                    if s.failed { "failing " } else { "" },
                    if s.forward { "fwd" } else { "bck" },
                    s.query
                )
            }
        } else if let Some(n) = &e.named {
            format!("execute: {}_", nice_text(n))
        } else {
            String::new()
        };
        if !status.is_empty() && !e.message.is_empty() {
            status.push('\n');
        }
        status.push_str(&e.message);
        let end_list = std::mem::take(&mut e.end_list);
        if end_list {
            e.shown_list.clear();
        } else if !e.shown_list.is_empty() {
            if !status.is_empty() {
                status.push('\n');
            }
            status.push_str(&e.shown_list);
        }
        let mut buffer: Vec<_> = e.predisplay.chars().collect();
        let cursor = buffer.len() + e.line.cursor;
        buffer.extend(&e.line.text);
        buffer.extend(e.postdisplay.chars());
        Self {
            context: None,
            prompts: e.prompts.clone(),
            raw: None,
            end_list,
            redraw: std::mem::take(&mut e.redraw),
            clear_screen: std::mem::take(&mut e.clear_screen),
            trash: std::mem::take(&mut e.trash),
            listing,
            status,
            buffer,
            cursor,
            regions: e.highlights(&palette),
            hlgroups,
            palette,
            no_right: false,
            combining: options.contains("combiningchars"),
            single_line: options.contains("singlelinezle"),
            plain: false,
        }
    }

    fn paint(
        &self,
        term: &mut dyn Terminal,
        display: &mut Display,
        left: &str,
        right: &str,
    ) -> io::Result<()> {
        key_span!(Paint);
        if let Some(raw) = &self.raw {
            if self.plain {
                display.reset_attributes(term)?;
            }
            return if raw.is_empty() {
                Ok(())
            } else {
                term.write(raw)
            };
        }
        let (left, right) = self
            .prompts
            .as_ref()
            .map_or((left, right), |(l, r)| (l.as_str(), r.as_str()));
        if self.end_list {
            display.finish(term)?;
            *display = Display::repainted();
        }
        if self.trash {
            return display.suspend(term);
        }
        if self.redraw {
            display.reset_attributes(term)?;
            // Re-expansion may have shortened either prompt. Clear from
            // the old origin before discarding the screen model.
            if self.prompts.is_some() && !self.clear_screen {
                display.rewind(term)?;
                term.write(b"\x1b[J")?;
            }
            term.write(if self.clear_screen {
                b"\x1b[2J\x1b[H"
            } else {
                b"\r"
            })?;
            *display = Display::repainted();
        }
        if !self.listing.is_empty() {
            display.finish(term)?;
            term.write(
                self.listing
                    .trim_end_matches('\n')
                    .replace('\n', "\r\n")
                    .as_bytes(),
            )?;
            term.write(b"\r\n")?;
            *display = Display::repainted();
        }
        {
            key_span!(Regions);
            display.set_regions_with(&self.regions, self.hlgroups.as_deref(), &self.palette);
            if self
                .buffer
                .iter()
                .any(|&c| c.is_control() || display::mark(c))
            {
                display.set_special(self.hlgroups.as_deref());
            }
        }
        display.set_view(self.combining, self.single_line);
        let right = if self.no_right { "" } else { right };
        display.draw(term, left, right, &self.buffer, self.cursor, &self.status)?;
        if self.plain {
            display.reset_attributes(term)?;
        }
        Ok(())
    }
}

pub(crate) const DELTOCHAR_WIDGETS: [&str; 2] = ["delete-to-char", "zap-to-char"];

/// The widgets zsh/zle itself defines, sorted. Each also has a protected
/// name with a dot in front.
const WIDGETS: [&str; 193] = [
    "accept-and-hold",
    "accept-and-infer-next-history",
    "accept-and-menu-complete",
    "accept-line",
    "accept-line-and-down-history",
    "accept-search",
    "argument-base",
    "auto-suffix-remove",
    "auto-suffix-retain",
    "backward-char",
    "backward-delete-char",
    "backward-delete-word",
    "backward-kill-line",
    "backward-kill-word",
    "backward-word",
    "beep",
    "beginning-of-buffer-or-history",
    "beginning-of-history",
    "beginning-of-line",
    "beginning-of-line-hist",
    "bracketed-paste",
    "capitalize-word",
    "clear-screen",
    "complete-word",
    "copy-prev-shell-word",
    "copy-prev-word",
    "copy-region-as-kill",
    "deactivate-region",
    "delete-char",
    "delete-char-or-list",
    "delete-word",
    "describe-key-briefly",
    "digit-argument",
    "down-case-word",
    "down-history",
    "down-line",
    "down-line-or-history",
    "down-line-or-search",
    "emacs-backward-word",
    "emacs-forward-word",
    "end-of-buffer-or-history",
    "end-of-history",
    "end-of-line",
    "end-of-line-hist",
    "end-of-list",
    "exchange-point-and-mark",
    "execute-last-named-cmd",
    "execute-named-cmd",
    "expand-cmd-path",
    "expand-history",
    "expand-or-complete",
    "expand-or-complete-prefix",
    "expand-word",
    "forward-char",
    "forward-word",
    "get-line",
    "gosmacs-transpose-chars",
    "history-beginning-search-backward",
    "history-beginning-search-forward",
    "history-incremental-pattern-search-backward",
    "history-incremental-pattern-search-forward",
    "history-incremental-search-backward",
    "history-incremental-search-forward",
    "history-search-backward",
    "history-search-forward",
    "infer-next-history",
    "insert-last-word",
    "kill-buffer",
    "kill-line",
    "kill-region",
    "kill-whole-line",
    "kill-word",
    "list-choices",
    "list-expand",
    "magic-space",
    "menu-complete",
    "menu-expand-or-complete",
    "neg-argument",
    "overwrite-mode",
    "pound-insert",
    "push-input",
    "push-line",
    "push-line-or-edit",
    "put-replace-selection",
    "quote-line",
    "quote-region",
    "quoted-insert",
    "read-command",
    "recursive-edit",
    "redisplay",
    "redo",
    "reset-prompt",
    "reverse-menu-complete",
    "run-help",
    "select-a-blank-word",
    "select-a-shell-word",
    "select-a-word",
    "select-in-blank-word",
    "select-in-shell-word",
    "select-in-word",
    "self-insert",
    "self-insert-unmeta",
    "send-break",
    "set-local-history",
    "set-mark-command",
    "spell-word",
    "split-undo",
    "transpose-chars",
    "transpose-words",
    "undefined-key",
    "undo",
    "universal-argument",
    "up-case-word",
    "up-history",
    "up-line",
    "up-line-or-history",
    "up-line-or-search",
    "vi-add-eol",
    "vi-add-next",
    "vi-backward-blank-word",
    "vi-backward-blank-word-end",
    "vi-backward-char",
    "vi-backward-delete-char",
    "vi-backward-kill-word",
    "vi-backward-word",
    "vi-backward-word-end",
    "vi-beginning-of-line",
    "vi-caps-lock-panic",
    "vi-change",
    "vi-change-eol",
    "vi-change-whole-line",
    "vi-cmd-mode",
    "vi-delete",
    "vi-delete-char",
    "vi-digit-or-beginning-of-line",
    "vi-down-case",
    "vi-down-line-or-history",
    "vi-end-of-line",
    "vi-fetch-history",
    "vi-find-next-char",
    "vi-find-next-char-skip",
    "vi-find-prev-char",
    "vi-find-prev-char-skip",
    "vi-first-non-blank",
    "vi-forward-blank-word",
    "vi-forward-blank-word-end",
    "vi-forward-char",
    "vi-forward-word",
    "vi-forward-word-end",
    "vi-goto-column",
    "vi-goto-mark",
    "vi-goto-mark-line",
    "vi-history-search-backward",
    "vi-history-search-forward",
    "vi-indent",
    "vi-insert",
    "vi-insert-bol",
    "vi-join",
    "vi-kill-eol",
    "vi-kill-line",
    "vi-match-bracket",
    "vi-open-line-above",
    "vi-open-line-below",
    "vi-oper-swap-case",
    "vi-pound-insert",
    "vi-put-after",
    "vi-put-before",
    "vi-quoted-insert",
    "vi-repeat-change",
    "vi-repeat-find",
    "vi-repeat-search",
    "vi-replace",
    "vi-replace-chars",
    "vi-rev-repeat-find",
    "vi-rev-repeat-search",
    "vi-set-buffer",
    "vi-set-mark",
    "vi-substitute",
    "vi-swap-case",
    "vi-undo-change",
    "vi-unindent",
    "vi-up-case",
    "vi-up-line-or-history",
    "vi-yank",
    "vi-yank-eol",
    "vi-yank-whole-line",
    "visual-line-mode",
    "visual-mode",
    "what-cursor-position",
    "where-is",
    "which-command",
    "yank",
    "yank-pop",
];

/// Whether an option word of zle, as the builtin's tables read them. A digit
/// after the dash makes it an operand.
fn option_word(word: &[u8]) -> bool {
    word.starts_with(b"-") && !word.get(1).is_some_and(u8::is_ascii_digit)
}

impl Shell<'_> {
    /// The widget of zsh's own that a name runs, unless the user gave the name
    /// another meaning in `widgets` or `completion_widgets`.
    pub(crate) fn builtin_widget<'n>(&'n self, name: &'n str) -> Option<&'n str> {
        if let Some(link) = self.widget_links.get(name) {
            return link.as_deref();
        }
        let base = name.strip_prefix('.').unwrap_or(name);
        let known = WIDGETS.binary_search(&base).is_ok()
            || DELTOCHAR_WIDGETS.contains(&base)
                && self.modules.loaded.contains_key("zsh/deltochar")
            || base == "menu-select" && self.modules.loaded.contains_key("zsh/complist");
        known.then_some(base)
    }

    /// `.name` of a builtin widget always runs that widget.
    fn protected_widget(&self, name: &str) -> bool {
        name.starts_with('.') && self.builtin_widget(name).is_some()
    }

    pub(crate) fn widget_exists(&self, name: &str) -> bool {
        self.widgets.contains_key(name)
            || self.completion_widgets.contains_key(name)
            || self.builtin_widget(name).is_some()
    }

    /// Every name `zle` can call.
    pub(crate) fn widget_names(&self) -> std::collections::BTreeSet<String> {
        let own = WIDGETS
            .iter()
            .chain(&DELTOCHAR_WIDGETS)
            .chain(&["menu-select"]);
        own.flat_map(|name| [name.to_string(), format!(".{name}")])
            .chain(self.widget_links.keys().cloned())
            .chain(self.widgets.keys().cloned())
            .chain(self.completion_widgets.keys().cloned())
            .filter(|name| self.widget_exists(name))
            .collect()
    }

    /// Take a name away from whatever it runs now.
    fn unbind_widget(&mut self, name: &str) {
        self.widgets.remove(name);
        self.completion_widgets.remove(name);
        self.widget_links.remove(name);
        if self.builtin_widget(name).is_some() {
            self.widget_links.insert(name.into(), None);
        }
    }

    /// The palette for this frame's regions. A frame without any needs none,
    /// so the terminal database is not read on every key.
    fn region_palette(&self) -> Palette {
        match &self.editor {
            Some(e) if !e.regions.is_empty() || self.variables.contains_key("zle_highlight") => {
                self.highlight_palette()
            }
            _ => Palette::default(),
        }
    }
    pub(super) fn line_stack(&mut self) -> &mut Vec<(Vec<u8>, usize)> {
        let state = &mut *self.state;
        match &mut state.editor {
            Some(editor) => &mut editor.memory.stack,
            None => &mut state.buffer_stack,
        }
    }
    /// Give the terminal's size to COLUMNS and LINES (Src/utils.c,
    /// adjustwinsize). They keep their integer type, base and export state.
    /// A value the user assigned stands until the terminal changes size or a
    /// foreground job ends, and an unset parameter stays unset.
    pub(crate) fn editor_dimensions(&mut self, size: (usize, usize)) {
        let changed = self.window.replace(size) != Some(size);
        if !std::mem::take(&mut self.window_stale) && !changed {
            return;
        }
        let kept = self.window_kept;
        // adjustwinsize uses the reported dimensions when the terminal knows
        // its width. Otherwise both parameters keep their current sizes.
        let reported = if size.0 == 0 { (0, 0) } else { size };
        let fallback = drawing_size(reported);
        for (name, size, fallback, kept) in [
            ("COLUMNS", reported.0, fallback.0, kept[0]),
            ("LINES", reported.1, fallback.1, kept[1]),
        ] {
            let mut p = self.current(name);
            if p.unset || p.hide_special || p.reference_depth.is_some() {
                continue;
            }
            if (kept || size == 0)
                && matches!(p.numeric_value, Some(crate::arithmetic::Number::Int(1..)))
            {
                continue;
            }
            let value = if size == 0 { fallback } else { size } as i64;
            let text = match p.number {
                crate::params::Numeric::Integer(base) => {
                    p.numeric_value = Some(crate::arithmetic::Number::Int(value));
                    self.integer_text(value, base, true)
                }
                _ => value.to_string(),
            };
            p.data = crate::Data::Scalar(text.into_bytes());
            // Digits hold no NUL, the only text an export refuses.
            let _ = self.store_single(name, p);
        }
    }
    /// Take the terminal's size at startup (Src/init.c, setupvals). A size in
    /// the environment of a noninteractive shell stays.
    pub(crate) fn start_window(&mut self, size: Option<(usize, usize)>) {
        if !self.options.contains("interactive") {
            self.window_kept = ["COLUMNS", "LINES"].map(|name| {
                self.environment
                    .get(name)
                    .and_then(|v| v.to_str()?.trim_start().parse::<i64>().ok())
                    .is_some_and(|n| n > 0)
            });
        }
        if let Some(size) = size {
            self.editor_dimensions(size);
        }
    }
    /// A foreground job ended: the terminal's size applies at once, also over
    /// a value the user assigned (Src/signals.c and Src/jobs.c call
    /// adjustwinsize(0) when the shell takes the terminal back). A shell in
    /// another program leaves it to the next prompt's own terminal.
    pub(crate) fn refresh_window(&mut self) {
        self.window_stale = true;
        if let Some(size) = self.window_source.and_then(|read| read()) {
            self.editor_dimensions(size);
        }
    }
    /// The same for a job that ran without a process group of its own: every
    /// job on Windows, and those of a noninteractive shell with MONITOR. The
    /// stages of a pipeline are one job. A subshell runs without MONITOR.
    pub(crate) fn ungrouped_job_ended(&mut self) {
        if self.options.contains("monitor") && !self.in_pipeline {
            self.refresh_window();
        }
    }
    fn setting(&mut self, name: &str, default: &str) -> String {
        self.get(name).map_or_else(
            || default.into(),
            |d| String::from_utf8_lossy(&d.scalar()).into_owned(),
        )
    }
    /// What IGNORE_EOF answers to an end of file.
    pub(crate) fn exit_hint(&self) -> &'static str {
        if self.options.contains("login") {
            "zsh: use 'logout' to logout."
        } else {
            "zsh: use 'exit' to exit."
        }
    }
    /// PROMPT_SP (Src/utils.c, preprompt): the mark of a partial line, spaces
    /// up to the margin so that the cursor wraps only after such a line, and
    /// spaces over the mark where it did not.
    /// Whether commands of the user may run before the prompt.
    fn acts_before_prompt(&mut self) -> bool {
        self.functions.contains_key(b"precmd".as_slice())
            || self
                .get("precmd_functions")
                .is_some_and(|hooks| !hooks.fields().is_empty())
            || !self.sched_events.is_empty()
            || !self.traps.is_empty()
    }
    pub(crate) fn partial_line_mark(&mut self, fds: &Descriptors) -> Option<String> {
        if !self.options.contains("promptsp") || !self.options.contains("promptcr") {
            return None;
        }
        let mark = self.setting("PROMPT_EOL_MARK", "%B%S%#%s%b");
        let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
        let mark = self.with_prompt(columns, fds, |prompt| prompt.expand(&mark));
        let width = display::width(&mark);
        // A terminal that wraps at once would leave an empty line.
        let late = self
            .terminal_entry()
            .get(b"xenl")
            .is_some_and(|v| v == b"yes");
        let fill = columns.saturating_sub(width + usize::from(!late));
        Some(format!("{mark}{:fill$}\r{:width$}\r", "", ""))
    }
    pub(super) fn prompts(
        &mut self,
        continuation: bool,
        columns: usize,
        fds: &Descriptors,
    ) -> (String, String) {
        let text = |name| String::from_utf8_lossy(&self.current(name).data.scalar()).into_owned();
        let left = text(if continuation { "PS2" } else { "PS1" });
        let right = text(if continuation { "RPS2" } else { "RPS1" });
        let left = self.substitute_prompt(left, fds);
        let right = self.substitute_prompt(right, fds);
        if !self.options.contains("promptpercent") && !self.options.contains("promptbang") {
            return (left, right);
        }
        self.with_prompt(columns, fds, |prompt| {
            (prompt.expand(&left), prompt.expand(&right))
        })
    }
    fn substitute_prompt(&mut self, text: String, fds: &Descriptors) -> String {
        if !self.options.contains("promptsubst") {
            return text;
        }
        let saved = self.substitution_status;
        let result = self.fields(&text, fds, expansion::Mode::Prompt);
        self.substitution_status = saved;
        result
            .map(|fields| {
                String::from_utf8_lossy(
                    &fields
                        .into_iter()
                        .map(|f| f.bytes)
                        .collect::<Vec<_>>()
                        .join(&b' '),
                )
                .into_owned()
            })
            .unwrap_or(text)
    }

    pub(super) fn expand_prompt(&mut self, text: String, fds: &Descriptors) -> String {
        let text = self.substitute_prompt(text, fds);
        if !self.options.contains("promptpercent") && !self.options.contains("promptbang") {
            return text;
        }
        let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
        self.expand_keeping_attributes(columns, fds, |prompt| prompt.expand(&text))
    }
    pub(super) fn expand_prompt_percent(&mut self, text: &str, fds: &Descriptors) -> String {
        let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
        self.expand_keeping_attributes(columns, fds, |prompt| {
            // The single (%) parameter flag forces only percent escapes.
            prompt.bang = false;
            prompt.literal_percent = false;
            prompt.expand(text)
        })
    }
    /// The attributes that one expansion leaves on belong to the next one too.
    fn expand_keeping_attributes(
        &mut self,
        columns: usize,
        fds: &Descriptors,
        expand: impl FnOnce(&mut Prompt<'_>) -> String,
    ) -> String {
        let attributes = std::mem::take(&mut self.prompt_attributes);
        let (text, attributes, shown) = self.with_prompt(columns, fds, |prompt| {
            prompt.attributes = attributes.into();
            let text = expand(prompt);
            let shown = prompt.eval_lines.as_ref().map_or(0, std::cell::Cell::get);
            (text, prompt.attributes.take(), shown)
        });
        self.prompt_attributes = attributes;
        self.line = self.line.saturating_sub(shown);
        text
    }
    fn with_prompt<T>(
        &mut self,
        columns: usize,
        fds: &Descriptors,
        run: impl FnOnce(&mut Prompt<'_>) -> T,
    ) -> T {
        let home = self.setting("HOME", "");
        // %n names the account, whatever USER says.
        let user = self
            .username()
            .map(|name| String::from_utf8_lossy(&name).into_owned())
            .or_else(|| crate::platform::id_name(self.identity("UID"), false))
            .unwrap_or_else(|| self.setting("USER", ""));
        let computer = self.setting("COMPUTERNAME", "");
        let host = self.setting("HOST", &host_name(&computer));
        let level = self.setting("SHLVL", "1").parse().unwrap_or(1);
        let psvar = match self.get("psvar") {
            Some(crate::Data::Array(a)) => a,
            _ => vec![],
        };
        let tty = self.setting("TTY", "");
        let zone = self
            .zone()
            .at(i64::try_from(crate::history::now()).unwrap_or(0));
        let nearcolor = self.nearcolor_mode();
        let hlgroups = self.modules.available('p', ".zle.hlgroups");
        let cwd = crate::word::directory_bytes(&self.cwd);
        let named = self
            .named_dirs
            .iter()
            .filter(|(_, path)| {
                !path.is_empty()
                    && (path.as_slice() == cwd
                        || cwd
                            .strip_prefix(path.as_slice())
                            .is_some_and(|s| s.starts_with(b"/")))
            })
            .max_by_key(|(_, path)| path.len());
        let best = named
            .map_or(0, |(name, path)| path.len().saturating_sub(name.len()))
            .max(if !home.is_empty() && self.cwd.starts_with(&home) {
                home.len()
            } else {
                0
            });
        let named = named.map(|(name, path)| (name.clone(), String::from_utf8_lossy(path).len()));
        let context = self.prompt_context.clone();
        let highlights = self
            .variables
            .get(".zle.hlgroups")
            .and_then(|p| match &p.data {
                crate::Data::Association(map) => Some(map.shared()),
                _ => None,
            })
            .or_else(|| hlgroups.then(|| self.hlgroups.0.clone()));
        // Inside eval with EVAL_LINENO, %I is one past the file_location line
        // (zsh 5.9.3), and takes one from the line that a later %i shows.
        let (source_file, located_line) = self.file_location(self.line);
        let in_eval = self.name == "(eval)";
        let mut prompt = Prompt {
            dynamic: None,
            cwd: &String::from_utf8_lossy(&cwd),
            // The prefix was matched in native bytes. Translate its end to
            // the offset in the same lossy UTF-8 representation as cwd.
            named: named.as_ref().map(|(name, len)| (name.as_slice(), *len)),
            script: self.name,
            source: &source_file,
            source_line: if in_eval {
                located_line + 1
            } else {
                located_line
            },
            stack_depth: self.callstack.len(),
            zone,
            tty: &tty,
            highlights: highlights.as_deref(),
            nearcolor,
            autoload_nearcolor: None,
            terminal: None,
            context: &context,
            line: self.line,
            eval_lines: in_eval.then(std::cell::Cell::default),
            event: self.history.number,
            bang: self.options.contains("promptbang"),
            literal_percent: !self.options.contains("promptpercent"),
            home: &home,
            user: &user,
            host: &host,
            status: self.last,
            jobs: self.jobs.count(),
            ids: effective_ids(),
            level,
            psvar,
            elapsed: self.elapsed_seconds(),
            columns,
            attributes: Default::default(),
        };
        let multibyte = self.options.contains("multibyte");
        let shell = std::cell::RefCell::new(self);
        let lookup = || {
            let reply = shell.borrow_mut().directory_hook(b"d", &cwd, fds)?;
            let count = std::str::from_utf8(reply.get(1)?)
                .ok()?
                .parse::<usize>()
                .ok()?;
            // The hook reports a shell string length, not a screen column.
            let end = if multibyte {
                std::str::from_utf8(&cwd)
                    .ok()?
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain(std::iter::once(cwd.len()))
                    .nth(count)?
            } else {
                count
            };
            let tail = cwd.get(end..)?;
            if end <= best || !(tail.is_empty() || tail.starts_with(b"/")) {
                return None;
            }
            Some(format!(
                "~[{}]{}",
                String::from_utf8_lossy(&reply[0]),
                String::from_utf8_lossy(tail)
            ))
        };
        prompt.dynamic = Some(&lookup);
        let near = || shell.borrow_mut().autoload_nearcolor();
        prompt.autoload_nearcolor = Some(&near);
        let abilities = std::cell::OnceCell::new();
        let terminal = || *abilities.get_or_init(|| shell.borrow().terminal_abilities());
        prompt.terminal = Some(&terminal);
        run(&mut prompt)
    }
    /// Paint whatever the editor has staged. `zle -R` redraws the line. `zle -I`
    /// only moves past the status row so a later `print` cannot overwrite it.
    fn paint_pending_redisplay(&mut self) -> Result<()> {
        let Some(output) = self.widget_refresh.clone() else {
            return Ok(());
        };
        if self.editor.is_none() {
            return Ok(());
        }
        let options = self.options;
        let palette = self.region_palette();
        let hlgroups = self
            .modules
            .available('p', ".zle.hlgroups")
            .then(|| self.hlgroups.0.clone());
        let mut frame = Redisplay::take(self.editor.as_mut().unwrap(), options, hlgroups, palette);
        frame.plain = true;
        Self::send_refresh(output, frame)
    }

    /// The line may end in a bold suffix or a highlighted region, and the
    /// terminal keeps those attributes. Turn them off before a function runs.
    fn plain_output(&self) -> Result<()> {
        match self.widget_refresh.clone() {
            Some(output) => Self::send_refresh(
                output,
                Redisplay {
                    raw: Some(vec![]),
                    plain: true,
                    ..Default::default()
                },
            ),
            None => Ok(()),
        }
    }

    // A local binding can disappear before the next key or even before a
    // blocking read in the widget. Deliver it synchronously like zle -R.
    pub(crate) fn cursor_context_changed(&mut self) -> Result<()> {
        if let Some(output) = self.widget_refresh.clone()
            && let Some(crate::Data::Scalar(name)) = self.get("CURSOR_FORM")
            && let Ok(context) = String::from_utf8(name)
        {
            Self::send_refresh(
                output,
                Redisplay {
                    context: Some(context),
                    ..Default::default()
                },
            )?;
        }
        Ok(())
    }

    fn send_refresh(output: Refresh<'_>, frame: Redisplay) -> Result<()> {
        match output {
            Refresh::Direct(draw, _) => draw(&frame)?,
            Refresh::Relay(output, _) => {
                let (painted, reply) = std::sync::mpsc::sync_channel(0);
                output
                    .send(WidgetRequest::Paint(Box::new(WidgetRefresh {
                        frame,
                        painted,
                    })))
                    .map_err(|_| Fault::error("editor display closed"))?;
                reply
                    .recv()
                    .map_err(|_| Fault::error("editor display closed"))??;
            }
        }
        Ok(())
    }
    pub(crate) fn zle_command(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut flags = Vec::new();
        let mut rest = args;
        while let Some((word, tail)) = rest.split_first().filter(|(word, _)| option_word(word)) {
            rest = tail;
            if matches!(word.as_slice(), b"-" | b"--") {
                break;
            }
            flags.extend_from_slice(&word[1..]);
        }
        let has = |flag| flags.contains(&flag);
        let mut ops = b"lDANCRMUKIfFT".iter().copied().filter(|&op| has(op));
        let op = ops.next();
        if ops.next().is_some() {
            return Err(Fault::error("incompatible operation selection options"));
        }
        let (least, most) = match op {
            Some(b'D' | b'f') => (1, usize::MAX),
            Some(b'A') => (2, 2),
            Some(b'N') => (1, 2),
            Some(b'C') => (3, 3),
            Some(b'M' | b'U' | b'K') => (1, 1),
            Some(b'I') => (0, 0),
            Some(b'F' | b'T') => (0, 2),
            _ => (0, usize::MAX),
        };
        let amount = match rest.len() {
            n if n < least => "not enough",
            n if n > most => "too many",
            _ => "",
        };
        if !amount.is_empty() {
            let op = char::from(op.unwrap_or_default());
            return Err(Fault::error(format!("{amount} arguments for -{op}")));
        }
        let args = rest;
        let text = |word: &[u8]| String::from_utf8_lossy(word).into_owned();
        let protected = |name: &str| Fault::error(format!("widget name `{name}' is protected"));
        let Some(op) = op else {
            let Some((name, args)) = args.split_first() else {
                return Ok(i32::from(self.editor.is_none()));
            };
            if self.editor.is_none() {
                return Err(Fault::error(
                    "widgets can only be called when ZLE is active",
                ));
            }
            return self.call_widget(&text(name), args, fds);
        };
        match op {
            b'F' => {
                let fd = match args.first() {
                    None => None,
                    Some(word) => {
                        let word = text(word);
                        let number = word.parse::<i32>().ok().filter(|n| *n >= 0);
                        Some(number.ok_or_else(|| {
                            Fault::error(format!("Bad file descriptor number for -F: {word}"))
                        })?)
                    }
                };
                let Some(fd) = fd.filter(|_| !has(b'L')) else {
                    if args.len() > 1 {
                        return Err(Fault::error("too many arguments for -FL"));
                    }
                    let mut found = false;
                    let mut out = platform::file(fds, 1)?;
                    for (n, (handler, widget)) in self.fd_handlers.iter() {
                        if fd.is_none_or(|fd| fd == *n) {
                            found = true;
                            write!(out, "zle -F {}{n} ", if *widget { "-w " } else { "" })?;
                            out.write_all(handler)?;
                            writeln!(out)?;
                        }
                    }
                    return Ok(i32::from(fd.is_some() && !found));
                };
                if let Some(handler) = args.get(1) {
                    self.fd_handlers.insert(fd, (handler.clone(), has(b'w')));
                } else if self.fd_handlers.remove(&fd).is_none() {
                    return Err(Fault::error(format!("No handler installed for fd {fd}")));
                }
                Ok(0)
            }
            b'C' => {
                self.modules.resolve('b', "compadd");
                let [name, base, func] = args else {
                    unreachable!("counted above")
                };
                let (name, base) = (text(name), text(base));
                let dotted = format!(".{}", base.strip_prefix('.').unwrap_or(&base));
                if !self.builtin_widget(&dotted).is_some_and(completion::widget) {
                    return Err(Fault::error(format!("invalid widget `{base}'")));
                }
                if self.protected_widget(&name) {
                    return Err(protected(&name));
                }
                self.unbind_widget(&name);
                self.completion_widgets.insert(name, (base, func.clone()));
                self.count_hooks();
                Ok(0)
            }
            b'N' => {
                let name = text(&args[0]);
                if self.protected_widget(&name) {
                    return Err(protected(&name));
                }
                self.unbind_widget(&name);
                self.widgets
                    .insert(name, args.last().unwrap_or(&args[0]).clone());
                self.count_hooks();
                Ok(0)
            }
            // zle -A old new: new names the same widget as old (bin_zle_link).
            b'A' => {
                let (old, new) = (text(&args[0]), text(&args[1]));
                let func = self.widgets.get(&old).cloned();
                let completion = self.completion_widgets.get(&old).cloned();
                let builtin = self.builtin_widget(&old).map(str::to_owned);
                if func.is_none() && completion.is_none() && builtin.is_none() {
                    return Err(Fault::error(format!("no such widget `{old}'")));
                }
                if self.protected_widget(&new) {
                    return Err(protected(&new));
                }
                self.unbind_widget(&new);
                if let Some(func) = func {
                    self.widgets.insert(new, func);
                } else if let Some(completion) = completion {
                    self.completion_widgets.insert(new, completion);
                } else if builtin.as_ref() == Some(&new) {
                    // Linked back under its own name.
                    self.widget_links.remove(&new);
                } else {
                    self.widget_links.insert(new, builtin);
                }
                self.count_hooks();
                Ok(0)
            }
            b'D' => {
                let mut status = 0;
                for name in args {
                    let name = text(name);
                    let refused = if !self.widget_exists(&name) {
                        format!("no such widget `{name}'")
                    } else if self.protected_widget(&name) {
                        protected(&name).message
                    } else {
                        self.unbind_widget(&name);
                        continue;
                    };
                    self.warn_builtin("zle", refused, fds);
                    status = 1;
                }
                self.count_hooks();
                Ok(status)
            }
            b'l' => {
                let mut out = platform::file(fds, 1)?;
                if args.is_empty() && has(b'a') {
                    for name in self.widget_names() {
                        writeln!(out, "{name}")?;
                    }
                    return Ok(0);
                }
                let listed: Vec<_> = if args.is_empty() {
                    let user = self.widgets.keys().chain(self.completion_widgets.keys());
                    let names: std::collections::BTreeSet<_> = user.cloned().collect();
                    names.into_iter().collect()
                } else {
                    args.iter().map(|name| text(name)).collect()
                };
                for widget in listed {
                    let function = self.widgets.get(&widget);
                    let completion = self.completion_widgets.get(&widget);
                    if function.is_none()
                        && completion.is_none()
                        && !(has(b'a') && self.builtin_widget(&widget).is_some())
                    {
                        return Ok(1);
                    }
                    let own = function.filter(|f| f.as_slice() != widget.as_bytes());
                    if has(b'L') && (function.is_some() || completion.is_some()) {
                        let kind = if completion.is_some() { 'C' } else { 'N' };
                        write!(out, "zle -{kind} ")?;
                        if widget.starts_with('-') {
                            out.write_all(b"-- ")?;
                        }
                        out.write_all(&expansion::display_quoted(widget.as_bytes(), true, false))?;
                        if let Some((base, func)) = completion {
                            write!(out, " {base} ")?;
                            out.write_all(&expansion::display_quoted(func, true, false))?;
                        } else if let Some(func) = own {
                            out.write_all(b" ")?;
                            out.write_all(&expansion::display_quoted(func, true, false))?;
                        }
                        writeln!(out)?;
                    } else if args.is_empty() {
                        write!(out, "{widget}")?;
                        if let Some((base, func)) = completion {
                            write!(out, " -C {base} {}", String::from_utf8_lossy(func))?;
                        } else if let Some(func) = own {
                            write!(out, " ({})", String::from_utf8_lossy(func))?;
                        }
                        writeln!(out)?;
                    }
                }
                Ok(0)
            }
            // zle -T tc func installs, zle -Tr tc removes and zle -LT lists
            // the capability transformation (Src/Zle/zle_thingy.c).
            b'T' => {
                let transformation = |known: usize| match args {
                    _ if args.len() > known => {
                        Err(Fault::error("too many arguments for option -T"))
                    }
                    [kind, ..] if kind != b"tc" => Err(Fault::error(format!(
                        "-T: no such transformation '{}'",
                        String::from_utf8_lossy(kind)
                    ))),
                    _ => Ok(()),
                };
                if has(b'L') {
                    transformation(1)?;
                    if let Some(func) = &self.tc_transform {
                        let mut out = platform::file(fds, 1)?;
                        out.write_all(b"zle -T tc ")?;
                        out.write_all(&expansion::display_quoted(func, true, false))?;
                        writeln!(out)?;
                    }
                    return Ok(0);
                }
                if args.len() < if has(b'r') { 1 } else { 2 } {
                    return Err(Fault::error("too few arguments for option -T"));
                }
                if has(b'r') {
                    // zsh removes the one transformation whatever its name.
                    if args.len() > 1 {
                        transformation(1)?;
                    }
                    self.tc_transform = None;
                } else {
                    transformation(2)?;
                    self.tc_transform = Some(args[1].clone());
                }
                Ok(0)
            }
            b'R' | b'I' if self.editor.is_none() => Ok(1),
            b'f' if self.editor.is_none() => Err(Fault::error("can only set flags from a widget")),
            _ if self.editor.is_none() => {
                Err(Fault::error("can only be called from widget function"))
            }
            b'U' => {
                let keys = args[0].clone();
                self.editor.as_mut().unwrap().pushed_keys.push(keys);
                Ok(0)
            }
            b'K' => Ok(i32::from(!self.keymap_option(&text(&args[0]), fds))),
            b'R' => {
                if args.len() > 1 {
                    self.show_widget_list(&args[1..]);
                }
                let e = self.editor.as_mut().unwrap();
                if has(b'c') && args.len() <= 1 {
                    e.shown_list.clear();
                    e.listing.clear();
                }
                let saved = args
                    .first()
                    .map(|arg| std::mem::replace(&mut e.message, text(arg)));
                let result = self.paint_pending_redisplay();
                if let Some(saved) = saved {
                    self.editor.as_mut().unwrap().message = saved;
                }
                result.map(|()| 0)
            }
            // Invalidate the display before the widget prints. The next paint
            // draws the whole line below that output instead of patching the
            // screen above it.
            b'I' => {
                let editor = self.editor.as_mut().unwrap();
                let clear_screen = editor.clear_screen;
                editor.trash = true;
                self.paint_pending_redisplay()?;
                if let Some(editor) = self.editor.as_mut() {
                    editor.redraw = true;
                    editor.clear_screen = clear_screen;
                }
                Ok(0)
            }
            b'f' => {
                let mut status = 0;
                for flag in args {
                    match flag.as_slice() {
                        b"vichange" => self.editor.as_mut().unwrap().vichange = true,
                        b"yank" | b"yankbefore" | b"kill" => {}
                        _ => {
                            let flag = text(flag);
                            let message = format!("invalid flag `{flag}' given to zle -f");
                            self.warn_builtin("zle", message, fds);
                            status = 1;
                        }
                    }
                }
                Ok(status)
            }
            _ => {
                self.editor.as_mut().unwrap().message = text(&args[0]);
                Ok(0)
            }
        }
    }

    /// Select the keymap that an option names. False if there is none.
    fn keymap_option(&mut self, name: &str, fds: &Descriptors) -> bool {
        let known = self.keymaps.get(name).is_some();
        if known {
            self.select_keymap(name, fds);
        } else {
            // As zsh, below the line and not as an error.
            self.editor.as_mut().unwrap().message = format!("No such keymap `{name}'");
        }
        known
    }

    /// `zle widget [options] [args]`.
    fn call_widget(&mut self, name: &str, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut nolast = false;
        let mut numeric = None;
        let mut keymap = None;
        // A builtin widget is $WIDGET while it runs, but a motion's operator
        // looks for its own name there.
        let own = !self.widgets.contains_key(name) && !self.completion_widgets.contains_key(name);
        let base = self.builtin_widget(name);
        let mut names = own && !base.is_some_and(editor::operator);
        while let Some((flags, tail)) = args.split_first()
            && let Some(mut flags) = flags.strip_prefix(b"-")
        {
            args = tail;
            if matches!(flags, [] | [b'-', ..]) {
                break;
            }
            while let Some((&flag, rest)) = flags.split_first() {
                flags = rest;
                let unknown = |flags: &[u8]| {
                    let flags = String::from_utf8_lossy(flags);
                    Err(Fault::error(format!("unknown option: {flags}")))
                };
                let mut value = || {
                    let (value, tail) = args.split_first()?;
                    args = tail;
                    Some(String::from_utf8_lossy(value).into_owned())
                };
                match flag {
                    b'N' => numeric = Some(None),
                    b'w' => names = true,
                    // zsh takes what stands behind the letter for more letters.
                    b'f' if rest == b"nolast" => return unknown(b"olast"),
                    b'n' | b'K' if !rest.is_empty() => return unknown(rest),
                    b'f' => match value() {
                        Some(value) if rest.is_empty() && value == "nolast" => nolast = true,
                        _ => return Err(Fault::error("'nolast' expected after -f")),
                    },
                    b'n' => match value() {
                        Some(value) => numeric = Some(Some(value.parse().unwrap_or(0))),
                        None => return Err(Fault::error("number expected after -n")),
                    },
                    b'K' => {
                        let Some(value) = value() else {
                            return Err(Fault::error("keymap expected after -K"));
                        };
                        let old = self.editor.as_ref().unwrap().map.clone();
                        if !self.keymap_option(&value, fds) {
                            return Ok(1);
                        }
                        keymap = Some(old);
                    }
                    _ => return unknown(&[&[flag], rest].concat()),
                }
            }
        }
        let motion = self.editor.as_ref().unwrap().operator.is_some();
        let saved =
            numeric.map(|n| std::mem::replace(&mut self.editor.as_mut().unwrap().numeric, n));
        let result = self.invoke_as(name, args, fds, names);
        if let Some(n) = saved {
            self.editor.as_mut().unwrap().numeric = n;
        }
        // A called widget becomes $LASTWIDGET unless -f nolast
        // (execzlefunc's lbindk).
        if !nolast
            && name.trim_start_matches('.') != "reset-prompt"
            && let Some(editor) = self.editor.as_mut()
        {
            editor.last = name.into();
        }
        if !motion {
            self.editor.as_mut().unwrap().ran = None;
        }
        if let Some(keymap) = keymap {
            self.keymap_option(&keymap, fds);
        }
        result
    }
    /// Paint a frame. With zle -T tc, each terminal capability in the
    /// output is replaced by $REPLY from the transformation function, called
    /// with the termcap name and any count, as zsh's tcout_via_func does.
    fn paint_frame(
        &mut self,
        fds: &Descriptors,
        term: &mut impl Terminal,
        frame: &Redisplay,
        paint: &mut impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()>,
    ) -> io::Result<()> {
        self.transformed(fds, term, |t| paint(t, frame))
    }
    fn transformed(
        &mut self,
        fds: &Descriptors,
        term: &mut impl Terminal,
        write: impl FnOnce(&mut dyn Terminal) -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(func) = self.tc_transform.clone() else {
            return write(term);
        };
        let mut capture = Capture {
            size: term.size()?,
            output: Vec::new(),
        };
        write(&mut capture)?;
        let mut out = Vec::new();
        for piece in capabilities(&capture.output) {
            match piece {
                Piece::Text(text) => out.extend_from_slice(text),
                Piece::Cap(name, count) => {
                    let mut args = vec![name.as_bytes().to_vec()];
                    args.extend(count.map(|n| n.to_string().into_bytes()));
                    if self.functions.contains_key(func.as_slice()) {
                        if let Err(error) = self.call_function(&func, &args, fds) {
                            self.report(error, fds, None);
                        }
                        if let Some(reply) = self.get("REPLY") {
                            out.extend_from_slice(&reply.scalar());
                        }
                    }
                }
            }
        }
        term.write(&out)
    }
    fn idle_limit(&mut self) -> Option<Duration> {
        let limit = self.get("TMOUT")?.scalar();
        let seconds = self.math(&String::from_utf8_lossy(&limit)).ok()?.integer();
        let seconds = u64::try_from(seconds).ok().filter(|&n| n > 0)?;
        Some(Duration::from_secs(seconds))
    }
    /// Let the time of TMOUT begin with this line.
    fn start_alarm(&mut self) {
        let limit = self.idle_limit();
        let e = self.editor.as_mut().unwrap();
        e.alarm = limit.and_then(|limit| e.last_key.checked_add(limit));
    }
    /// TMOUT has run out (Src/signals.c, SIGALRM): run the ALRM trap, or end
    /// the shell unless a key came in the meantime.
    pub(crate) fn check_idle(&mut self, fds: &Descriptors) {
        let Some(e) = &self.editor else { return };
        if e.level != self.subshell_level || e.alarm.is_none_or(|at| Instant::now() < at) {
            return;
        }
        let trapped = self.run_trap("ALRM", fds, true);
        let limit = self.idle_limit();
        let e = self.editor.as_mut().unwrap();
        let from = if trapped { Instant::now() } else { e.last_key };
        e.alarm = limit.and_then(|limit| from.checked_add(limit));
        if !trapped && e.alarm.is_some_and(|at| at <= Instant::now()) {
            e.timed_out = true;
            self.last = 14;
            self.jump = Some(Jump::Exit);
        }
    }
    fn accepted(&self) -> bool {
        self.jump.is_none() && self.editor.as_ref().unwrap().result == Outcome::Accept
    }
    fn line_aborted(&mut self, name: &str, line: Vec<u8>, fds: &Descriptors) {
        if let Err(error) = self.assign(name, crate::Data::Scalar(line), false, fds) {
            self.report(error, fds, None);
        }
    }
    /// The editor of a finished line. Once the line is off the screen, TMOUT
    /// tells why the shell ends.
    fn end_editor(&mut self, fds: &Descriptors) -> Editor {
        let editor = self.take_editor();
        if !editor.last.is_empty() {
            self.last_widget.clone_from(&editor.last);
        }
        if editor.timed_out {
            self.report(Fault::error("timeout"), fds, None);
        }
        editor
    }
    // A shell widget can refresh the screen and then block in read -k.
    // Keep the terminal on its owning thread while the widget evaluates.
    #[cfg(test)]
    fn with_refresh(
        &mut self,
        run: impl FnOnce(&mut Shell<'_>) -> Result<i32> + Send,
        term: &mut impl Terminal,
        paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
    ) -> Result<i32> {
        self.with_refresh_input(run, term, paint, None)
    }
    /// with_refresh, lending the editor's decoder (and key timeout) so the
    /// widget can read keys and pastes as zsh's widgets do.
    fn with_refresh_input(
        &mut self,
        run: impl FnOnce(&mut Shell<'_>) -> Result<i32> + Send,
        term: &mut impl Terminal,
        paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
        input: Option<(&mut input::Decoder, Option<Duration>)>,
    ) -> Result<i32> {
        term.user_code(true);
        let status = (self.last, self.pipeline.clone());
        let result = self.lend_terminal(run, term, paint, input);
        if !self.exits() {
            (self.last, self.pipeline) = status;
        }
        term.user_code(false);
        result
    }
    /// with_refresh for the traps of signals, whose status counts.
    fn run_traps(
        &mut self,
        fds: &Descriptors,
        term: &mut impl Terminal,
        paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
        input: (&mut Decoder, Option<Duration>),
        run: impl FnOnce(&mut Shell<'_>) + Send,
    ) {
        term.user_code(true);
        let run = |sh: &mut Shell<'_>| {
            sh.plain_output()?;
            run(sh);
            Ok(0)
        };
        if let Err(error) = self.lend_terminal(run, term, paint, Some(input)) {
            self.report(error, fds, None);
        }
        term.user_code(false);
    }
    fn lend_terminal(
        &mut self,
        run: impl FnOnce(&mut Shell<'_>) -> Result<i32> + Send,
        term: &mut impl Terminal,
        mut paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
        mut input: Option<(&mut input::Decoder, Option<Duration>)>,
    ) -> Result<i32> {
        let lends = input.is_some();
        if let Some(writer) = term.widget_writer() {
            let lent = std::sync::Mutex::new((writer, paint, input));
            let render = |frame: &Redisplay| {
                let mut lent = lent.lock().unwrap();
                let (writer, paint, _) = &mut *lent;
                paint(&mut **writer, frame)
            };
            let reader = |read: WidgetRead, pushed: Vec<u8>| {
                let mut lent = lent.lock().unwrap();
                let (writer, _, input) = &mut *lent;
                let (decoder, wait) = input.as_mut().expect("lent input");
                serve_read(decoder, &mut Lent(&mut **writer), *wait, read, &pushed)
            };
            let mut widget = Shell {
                script: self.script,
                source: self.source,
                line_index: self.line_index,
                first_line: self.first_line,
                parse_options: self.parse_options,
                encoding: self.encoding,
                name: self.name,
                state: crate::ShellState::Borrowed(&mut self.state),
                widget_refresh: Some(Refresh::Direct(
                    &render,
                    lends.then_some(&reader as &Reader<'_>),
                )),
            };
            return run(&mut widget);
        }
        let (tx, requests) = std::sync::mpsc::channel::<WidgetRequest>();
        let mut widget = Shell {
            script: self.script,
            source: self.source,
            line_index: self.line_index,
            first_line: self.first_line,
            parse_options: self.parse_options,
            encoding: self.encoding,
            name: self.name,
            state: crate::ShellState::Borrowed(&mut self.state),
            widget_refresh: Some(Refresh::Relay(tx, lends)),
        };
        std::thread::scope(|scope| {
            let task = std::thread::Builder::new().spawn_scoped(scope, move || run(&mut widget))?;
            for request in requests {
                match request {
                    WidgetRequest::Paint(request) => {
                        let _ = request.painted.send(paint(term, &request.frame));
                    }
                    WidgetRequest::Read(read, pushed, reply) => {
                        let (decoder, wait) = input.as_mut().expect("lent input");
                        let _ = reply.send(serve_read(decoder, term, *wait, read, &pushed));
                    }
                }
            }
            task.join().expect("shell widget panicked")
        })
    }
    /// Read for a widget: the keys `zle -U` pushed first (the latest push
    /// first, as in perform), then the terminal when the editor lent it.
    fn widget_read(&mut self, read: WidgetRead, fds: &Descriptors) -> Result<WidgetGot> {
        let mut decoder = input::Decoder::default();
        for keys in self.editor.as_mut().unwrap().pushed_keys.drain(..) {
            decoder.push(&keys);
        }
        let mut pushed = decoder.take_queue();
        if let Some(output @ (Refresh::Direct(_, Some(_)) | Refresh::Relay(_, true))) =
            self.widget_refresh.clone()
        {
            // A signal that arrives while the widget waits runs its trap, and
            // the read goes on. The decoder kept what it had read.
            loop {
                match output.read(read.clone(), std::mem::take(&mut pushed)) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        self.pending_signals(fds);
                        let before = self.editor.as_ref().unwrap().alarm;
                        self.check_idle(fds);
                        let alarm = self.editor.as_ref().unwrap().alarm;
                        if alarm != before {
                            output.read(WidgetRead::Alarm(alarm), vec![])?;
                        }
                        if self.jump.is_none() && self.active_traps == 0 {
                            continue;
                        }
                        if matches!(read, WidgetRead::Paste) {
                            // What was read of the paste stays one.
                            let e = self.editor.as_mut().unwrap();
                            let keys = e.keys.clone();
                            e.pushed_keys.push(keys);
                        }
                        if self.jump.is_some() {
                            // Neither the way out nor ^C needs a message.
                            return Err(Fault {
                                code: self.last,
                                ..Fault::error("")
                            });
                        }
                        return Err(e.into());
                    }
                    got => {
                        self.editor.as_mut().unwrap().key_arrived();
                        return Ok(got?);
                    }
                }
            }
        }
        let got = serve_read(&mut decoder, &mut input::Exhausted, None, read, &pushed)?;
        let rest = decoder.take_queue();
        if !rest.is_empty() {
            self.editor.as_mut().unwrap().pushed_keys.push(rest);
        }
        Ok(got)
    }
    /// Whether keys are read through the editor.
    pub(crate) fn reads_keys(&self) -> bool {
        let lent = matches!(
            self.widget_refresh,
            Some(Refresh::Direct(_, Some(_)) | Refresh::Relay(_, true))
        );
        lent && self.edits_line()
    }
    /// Whether the line editor is active here. In a subshell it is not.
    pub(crate) fn edits_line(&self) -> bool {
        let editor = self.editor.as_ref();
        editor.is_some_and(|editor| editor.level == self.subshell_level)
    }
    /// Read that many characters for `read -k`: first the keys of `zle -U`,
    /// then what is typed. False if the time ran out for one.
    pub(crate) fn typed_keys(
        &mut self,
        count: usize,
        wait: Option<Duration>,
        fds: &Descriptors,
    ) -> Result<(Vec<u8>, bool)> {
        let multibyte = self.options.contains("multibyte");
        let (mut keys, mut chars, mut start) = (vec![], 0, 0);
        while chars < count {
            match self.widget_read(WidgetRead::Raw(wait), fds)? {
                WidgetGot::Raw(Input::Byte(byte)) => keys.push(byte),
                WidgetGot::Raw(Input::Resize) => {
                    if let WidgetGot::Size(size) = self.widget_read(WidgetRead::Size, fds)? {
                        self.editor_dimensions(size);
                    }
                    continue;
                }
                _ => return Ok((keys, false)),
            }
            let part = std::str::from_utf8(&keys[start..]);
            if !multibyte || !part.is_err_and(|error| error.error_len().is_none()) {
                chars += 1;
                start = keys.len();
            }
        }
        Ok((keys, true))
    }
    /// The descriptors of a widget: it reads nothing from the terminal by
    /// accident (execzlefunc). A closed input stays closed.
    fn widget_descriptors(&self, fds: &Descriptors) -> Result<Descriptors> {
        static NULL: std::sync::OnceLock<crate::Arc<std::fs::File>> = std::sync::OnceLock::new();
        let mut fds = fds.clone();
        if let Some(Some(input)) = fds.get_mut(&0) {
            *input = match NULL.get() {
                Some(null) => null.clone(),
                None => {
                    let name = if cfg!(windows) { "NUL" } else { "/dev/null" };
                    let null = std::fs::File::options().read(true).write(true).open(name)?;
                    NULL.get_or_init(|| crate::Arc::new(null)).clone()
                }
            };
        }
        Ok(fds)
    }
    fn invoke(&mut self, w: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        self.invoke_as(w, args, fds, true)
    }
    /// Run a widget, which becomes $WIDGET if `names`.
    fn invoke_as(
        &mut self,
        w: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
        names: bool,
    ) -> Result<i32> {
        key_span!(Widget);
        let combining = self.options.contains("combiningchars");
        self.editor.as_mut().unwrap().combining = combining;
        let widget = &mut self.editor.as_mut().unwrap().widget;
        let previous = names.then(|| std::mem::replace(widget, w.into()));
        let scope = self.scopes.len() + 1;
        let scope = std::mem::replace(&mut self.editor.as_mut().unwrap().scope, scope);
        let input = self.fd_revision;
        let function = self.widgets.get(w).cloned();
        let missing = function
            .as_ref()
            .filter(|f| !self.functions.contains_key(f.as_slice()))
            .map(|f| nice_text(&String::from_utf8_lossy(f)).into_owned());
        let result = if let Some(name) = missing {
            self.editor.as_mut().unwrap().message = format!("No such shell function `{name}'");
            // The builtin of the same name does its work.
            match self.builtin_widget(&format!(".{w}")).map(str::to_owned) {
                Some(base) => self.invoke_builtin(&base, args, fds),
                None => Ok(1),
            }
        } else if let Some(f) = function {
            let result = self
                .plain_output()
                .and_then(|()| self.widget_descriptors(fds))
                .and_then(|fds| self.call_function(&f, args, &fds));
            self.after_error(result, w, args, fds)
        } else if let Some((base, func)) = self.completion_widgets.get(w).cloned() {
            let base = base.trim_start_matches('.');
            self.plain_output()
                .and_then(|()| self.widget_descriptors(fds))
                .and_then(|fds| self.complete(base, Some(&func), &fds))
        } else if let Some(base) = self.builtin_widget(w).map(str::to_owned) {
            self.invoke_builtin(&base, args, fds)
        } else {
            // zsh says so below the line and rings the bell.
            self.editor.as_mut().unwrap().message = format!("No such widget `{}'", nice_text(w));
            Ok(1)
        };
        let changed = self.permanent_fds.get(&0);
        if changed.is_some_and(|(revision, _)| *revision > input) {
            // `exec` changed the standard input of the widget only.
            self.persist_descriptor(0, fds.get(&0).cloned().flatten());
        }
        let editor = self.editor.as_mut().unwrap();
        editor.scope = scope;
        if let Some(previous) = previous {
            editor.widget = previous;
        }
        result
    }

    /// When the user's function ends with an error, the builtin widget of the
    /// same name does its work. So Enter still runs a line.
    fn after_error(
        &mut self,
        result: Result<i32>,
        w: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let failed = result.as_ref().is_err_and(|error| error.ends_list)
            || self.jump == Some(Jump::EndInput);
        let editing = self.editor.as_ref().unwrap().result == Outcome::Editing;
        let base = self.builtin_widget(&format!(".{w}")).map(str::to_owned);
        let Some(base) = base.filter(|_| failed && editing) else {
            return result;
        };
        if let Err(error) = result {
            self.report(error, fds, None);
        }
        self.forget_error();
        self.invoke_builtin(&base, args, fds)
    }

    fn show_widget_list(&mut self, values: &[Vec<u8>]) {
        let columns = self.setting("COLUMNS", "80").parse::<usize>().unwrap_or(80);
        let words: Vec<_> = values
            .iter()
            .map(|v| display::visible(&String::from_utf8_lossy(v)).into_owned())
            .collect();
        let width = words.iter().map(|s| display::width(s)).max().unwrap_or(0) + 2;
        let rows = words.len().div_ceil((columns / width).max(1));
        let mut out = String::new();
        for row in 0..rows {
            if row > 0 {
                out.push('\n');
            }
            for i in (row..words.len()).step_by(rows) {
                out.push_str(&words[i]);
                if i + rows < words.len() {
                    out.push_str(&" ".repeat(width - display::width(&words[i])));
                }
            }
        }
        self.editor.as_mut().unwrap().shown_list = out;
    }

    /// Read and run keys inside a widget until `done`. `within`: what they do is
    /// a part of the widget. Otherwise edits on either side of the inner loop
    /// must not duplicate its undo entries.
    fn read_keys(
        &mut self,
        within: bool,
        fds: &Descriptors,
        done: impl Fn(&Editor) -> bool,
    ) -> Result<()> {
        let output = self.widget_refresh.clone();
        let mut term = Nested(output.clone());
        let mut decoder = Decoder::default();
        let wait = self
            .setting("KEYTIMEOUT", "40")
            .parse::<u32>()
            .unwrap_or(40);
        let wait = (wait > 0).then(|| Duration::from_millis(u64::from(wait) * 10));
        let e = self.editor.as_mut().unwrap();
        let outside = std::mem::replace(&mut e.within, within);
        let mut base = e.base.take();
        if !within && let Some(old) = base.take() {
            e.end_changes(old);
        }
        let dispatch = std::mem::replace(&mut e.dispatch, Dispatch::Key);
        e.key_ran = true;
        let interrupted = self.vared_interrupted;
        let result = (|| -> Result<()> {
            loop {
                if self.editor.as_mut().unwrap().redraws(false) {
                    self.call_hook_widget(hooks::REDRAW, Some(hooks::REDRAW), fds);
                }
                self.paint_pending_redisplay()?;
                let paint = |_: &mut dyn Terminal, frame: &Redisplay| {
                    if let Some(output) = output.clone() {
                        Self::send_refresh(output, frame.clone())
                            .map_err(|_| io::Error::other("editor output closed"))?;
                    }
                    Ok(())
                };
                match perform(self, fds, &mut term, &mut decoder, wait, paint) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    done => {
                        done?;
                    }
                }
                let e = self.editor.as_ref().unwrap();
                if e.result != Outcome::Editing || self.jump == Some(Jump::Exit) || done(e) {
                    break;
                }
            }
            Ok(())
        })();
        self.vared_interrupted = interrupted;
        let e = self.editor.as_mut().unwrap();
        e.dispatch = dispatch;
        e.within = outside;
        // It ended these keys, not the line around them.
        e.eof_refused = false;
        e.key_ran = true;
        e.base = base.or_else(|| Some(e.line.clone()));
        if decoder.queued() > 0 {
            e.pushed_keys.push(decoder.take_queue());
        }
        result
    }

    /// A widget of the user called one that goes on with the next keys: an
    /// operator reads its motion, and others a character.
    fn keys_in_widget(&mut self, fds: &Descriptors) -> Result<i32> {
        let e = self.editor.as_mut().unwrap();
        let (last, numeric) = (e.last.clone(), e.numeric);
        let operator = e.operator.is_some();
        // The user's widget can itself be a motion.
        let mut outer = None;
        if operator {
            outer = e.moving.take();
            e.numeric = None;
        }
        e.read_status = 1;
        let search = e.search.take();
        let done = |e: &Editor| e.pending.is_none() && e.operator.is_none();
        let result = self.read_keys(true, fds, done);
        let e = self.editor.as_mut().unwrap();
        (e.last, e.numeric, e.search) = (last, numeric, search);
        if operator {
            e.moving = outer;
        }
        // There may have been no more keys.
        (e.pending, e.operator) = (None, None);
        let status = e.read_status;
        match e.result {
            Outcome::Eof => e.result = Outcome::Editing,
            Outcome::Interrupt => {
                e.result = Outcome::Editing;
                self.end_widget();
            }
            _ => {}
        }
        result.map(|()| status)
    }

    /// Run the widget of a key. After an operator it gives the range.
    fn run_key(&mut self, w: &str, fds: &Descriptors) -> Result<i32> {
        let Some(operator) = &self.editor.as_ref().unwrap().operator else {
            return self.invoke(w, &[], fds);
        };
        if operator.widget == w {
            let ok = self.with_hooks(fds, |e, _, hook| e.operate_lines(hook));
            return Ok(i32::from(!ok));
        }
        let builtin = !self.widgets.contains_key(w) && !self.completion_widgets.contains_key(w);
        let range = !builtin || self.builtin_widget(w).is_some_and(editor::gives_range);
        if builtin && range {
            return self.invoke(w, &[], fds);
        }
        self.editor.as_mut().unwrap().begin_motion();
        // Any other builtin widget is no motion, and zsh undoes what it does.
        let status = match range.then(|| self.invoke(w, &[], fds)) {
            Some(Ok(status)) => status,
            Some(Err(error)) => self.report(error, fds, None),
            None => 1,
        };
        let ok = self.with_hooks(fds, |e, _, hook| e.end_motion(Some(w), status == 0, hook));
        Ok(i32::from(!ok))
    }

    fn recursive_edit(&mut self, fds: &Descriptors) -> Result<i32> {
        let e = self.editor.as_mut().unwrap();
        if e.recursion >= 8 {
            return Ok(1);
        }
        e.recursion += 1;
        let search = e.search.take();
        let result = self.read_keys(false, fds, |_| false);
        let e = self.editor.as_mut().unwrap();
        e.search = search;
        e.recursion -= 1;
        let interrupted = e.result == Outcome::Interrupt;
        e.result = Outcome::Editing;
        let status = if self.exits() {
            self.last
        } else {
            i32::from(interrupted)
        };
        result.map(|()| status)
    }

    fn universal_argument(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        if let Some(value) = args.first() {
            self.editor.as_mut().unwrap().numeric =
                Some(String::from_utf8_lossy(value).parse().unwrap_or(0));
            return Ok(0);
        }
        let e = self.editor.as_ref().unwrap();
        let radix = e.radix;
        let default = e.numeric.unwrap_or(1).saturating_mul(4);
        let mut value = 0i32;
        let mut seen = false;
        let mut negative = false;
        while let WidgetGot::Raw(Input::Byte(b)) = self.widget_read(WidgetRead::Raw(None), fds)? {
            if b == b'-' && !seen {
                negative = true;
            } else if let Some(n) = char::from(b).to_digit(radix) {
                value = value.saturating_mul(radix as i32).saturating_add(n as i32);
            } else {
                self.editor.as_mut().unwrap().pushed_keys.push(vec![b]);
                break;
            }
            seen = true;
        }
        let e = self.editor.as_mut().unwrap();
        e.first_digit = false;
        e.numeric = Some(if !seen {
            default
        } else if negative {
            -value.max(1)
        } else {
            value.max(1)
        });
        e.prefix = true;
        Ok(0)
    }

    /// Read the name of a widget for where-is.
    fn read_widget_name(
        &mut self,
        map: &std::sync::Arc<keymap::Map>,
        fds: &Descriptors,
    ) -> Result<Option<String>> {
        let mut name = String::new();
        let mut command = self.keymaps.shared("main").unwrap_or_else(|| map.clone());
        if let Some(local) = self.keymaps.get("command") {
            std::sync::Arc::make_mut(&mut command).extend(local.clone());
        }
        loop {
            self.editor.as_mut().unwrap().message = format!("Where is: {name}_");
            self.paint_pending_redisplay()?;
            self.editor.as_mut().unwrap().message.clear();
            let WidgetGot::Key(Key::Bound(keys, binding)) =
                self.widget_read(WidgetRead::Key(command.clone()), fds)?
            else {
                return Ok(None);
            };
            self.editor.as_mut().unwrap().keys = keys;
            let Binding::Widget(w) = binding else {
                continue;
            };
            if self.name_key(&w, &mut name).0 {
                return Ok((w != "send-break").then_some(name));
            }
        }
    }

    fn describe_key(&mut self, where_is: bool, fds: &Descriptors) -> Result<i32> {
        let e = self.editor.as_ref().unwrap();
        let mut map = self
            .keymaps
            .shared(&e.map)
            .or_else(|| self.keymaps.shared(".safe"))
            .unwrap();
        if !where_is
            && e.map == "vicmd"
            && e.visual.is_some()
            && let Some(local) = self.keymaps.get("visual")
        {
            std::sync::Arc::make_mut(&mut map).extend(local.clone());
        }
        let message = if where_is {
            let old = e.map.clone();
            self.select_keymap("main", fds);
            let name = self.read_widget_name(&map, fds);
            self.select_keymap(&old, fds);
            let Some(name) = name? else {
                return Ok(1);
            };
            let mut bindings = map
                .iter()
                .filter(|(_, v)| matches!(v, Binding::Widget(w) if w == &name))
                .map(|(k, _)| keymap::quote(k));
            let keys = bindings.by_ref().take(4).collect::<Vec<_>>();
            if keys.is_empty() {
                format!("{name} is not bound to any key")
            } else {
                format!(
                    "{name} is on {}{}",
                    keys.join(" "),
                    if bindings.next().is_some() {
                        " et al"
                    } else {
                        ""
                    }
                )
            }
        } else {
            self.editor.as_mut().unwrap().message = "Describe key briefly: _".into();
            self.paint_pending_redisplay()?;
            self.editor.as_mut().unwrap().message.clear();
            let WidgetGot::Key(Key::Bound(keys, binding)) =
                self.widget_read(WidgetRead::Key(map), fds)?
            else {
                return Ok(1);
            };
            let what = match binding {
                Binding::Widget(w) => w,
                Binding::String(s) => keymap::quote(&s),
            };
            format!("{} is {what}", keymap::quote(&keys))
        };
        self.editor.as_mut().unwrap().message = message;
        Ok(0)
    }

    fn command_widget(&mut self, w: &str) -> i32 {
        use zeta_lex::{Context, Kind, SourceEncoding};
        let e = self.editor.as_ref().unwrap();
        let text = e.text();
        let cursor = text
            .char_indices()
            .nth(e.cursor())
            .map_or(text.len(), |(b, _)| b);
        // Stop at the separator following the cursor. Keep the previous
        // command if the next simple command is still empty.
        let mut command = None;
        let mut first = true;
        let mut redirect = false;
        let mut pos = 0;
        while pos < text.len() {
            let context = if first && !redirect {
                Context::Command
            } else {
                Context::Argument
            };
            let Ok(tok) = zeta_parse::next_token(
                &text[pos..],
                context,
                self.parse_options,
                SourceEncoding::Utf8,
            ) else {
                break;
            };
            if tok.end == 0 {
                break;
            }
            match tok.kind {
                Kind::End => break,
                Kind::Operator | Kind::Newline => {
                    if pos + tok.start > cursor {
                        break;
                    }
                    first = true;
                    redirect = false;
                }
                Kind::Redirection => redirect = true,
                Kind::Word if redirect => redirect = false,
                Kind::Word if first && zeta_lex::assignment(tok.raw).is_none() => {
                    command = Some((pos + tok.start, tok.raw));
                    first = false;
                }
                _ => {}
            }
            pos += tok.end;
        }
        let Some((byte, word)) = command else {
            return 1;
        };
        if w == "expand-cmd-path" {
            let Some(path) = self.find_command(word.as_ref(), false) else {
                return 1;
            };
            let e = self.editor.as_mut().unwrap();
            let start = text[..byte].chars().count();
            let end = start + word.chars().count();
            let replacement: Vec<_> = path.to_string_lossy().chars().collect();
            let old = e.cursor();
            e.line.splice(start..end, &replacement);
            // 5.9.3 uses the last character of the command as the cursor
            // threshold and adds both word lengths, clamping at end of line.
            e.line.cursor = if old + 1 < end {
                old
            } else {
                (old + replacement.len() + end - start).min(e.line.text.len())
            };
            e.visual = None;
        } else {
            let quoted = listing::quote_filename(word.as_bytes());
            let e = self.editor.as_mut().unwrap();
            let at = e.cursor();
            e.memory.stack.push((text.into_bytes(), at));
            e.line.text = format!("{} {}", e.widget, String::from_utf8_lossy(&quoted))
                .chars()
                .collect();
            e.line.cursor = e.line.text.len();
            e.line.mark = 0;
            e.visual = None;
            e.result = Outcome::Accept;
        }
        0
    }

    /// Settles or removes what completion left before the cursor, as the
    /// widget `w` wants it.
    fn settle_suffix(&mut self, w: &str, fds: &Descriptors) -> Result<()> {
        let e = self.editor.as_deref_mut().unwrap();
        if e.auto_suffix.is_none() && e.suffix_function.is_none() {
            return Ok(());
        }
        let numeric = e.numeric.is_some();
        match suffix_fate(w) {
            SuffixFate::Removed if w == "vi-digit-or-beginning-of-line" && numeric => {}
            SuffixFate::Removed => return self.remove_suffix(None, fds),
            SuffixFate::Settled => e.auto_suffix = None,
            SuffixFate::Pending => {
                if w == "insert-last-word"
                    || w == "delete-char-or-list" && e.line.cursor < e.line.text.len()
                {
                    e.auto_suffix = None;
                }
                let text = match w {
                    "self-insert" => &e.keys[..],
                    "self-insert-unmeta" => &e.keys[e.keys.len().saturating_sub(1)..],
                    "magic-space" => b" ",
                    "insert-last-word" => b"x",
                    "quoted-insert" | "vi-quoted-insert" => {
                        e.pushed_keys.last().map_or(&[][..], Vec::as_slice)
                    }
                    _ => return Ok(()),
                };
                if let Some(key) = String::from_utf8_lossy(text).chars().next() {
                    return self.remove_suffix(Some(key), fds);
                }
            }
        }
        Ok(())
    }

    /// Text that is typed or pasted. Its first character decides about the
    /// suffix before it.
    fn insert_text(&mut self, text: &str, fds: &Descriptors) -> Result<()> {
        self.remove_suffix(text.chars().next(), fds)?;
        let e = self.editor.as_mut().unwrap();
        e.insert(text);
        e.pasted = Some(e.line.cursor.saturating_sub(text.chars().count())..e.line.cursor);
        Ok(())
    }

    fn invoke_builtin(&mut self, w: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        self.settle_suffix(w, fds)?;
        if finishes_completion(w) {
            self.editor.as_mut().unwrap().menu = None;
            if matches!(w, "auto-suffix-remove" | "auto-suffix-retain") {
                return Ok(0);
            }
        }
        if w == "end-of-list" {
            let e = self.editor.as_mut().unwrap();
            if e.shown_list.is_empty() && e.listing.is_empty() {
                return Ok(1);
            }
            e.end_list = true;
            e.shown_list.clear();
            self.paint_pending_redisplay()?;
            Ok(0)
        } else if w == "recursive-edit" {
            self.recursive_edit(fds)
        } else if w == "universal-argument" {
            self.universal_argument(args, fds)
        } else if matches!(w, "where-is" | "describe-key-briefly") {
            self.describe_key(w == "where-is", fds)
        } else if w == "vi-caps-lock-panic" {
            if let Some(output) = self.widget_refresh.clone() {
                let raw = self
                    .get("ZBEEP")
                    .map(|v| keymap::parse_key(&v.scalar()))
                    .or_else(|| self.options.contains("beep").then(|| vec![7]));
                if raw.is_some() {
                    Self::send_refresh(
                        output,
                        Redisplay {
                            raw,
                            ..Default::default()
                        },
                    )?;
                }
            }
            self.editor.as_mut().unwrap().message = "press a lowercase key to continue".into();
            self.paint_pending_redisplay()?;
            self.editor.as_mut().unwrap().message.clear();
            while let WidgetGot::Character(bytes) = self.widget_read(WidgetRead::Character, fds)? {
                if String::from_utf8_lossy(&bytes).starts_with(char::is_lowercase) {
                    break;
                }
            }
            Ok(0)
        } else if w == "reset-prompt" {
            let e = self.editor.as_ref().unwrap();
            let continuation = !e.prebuffer.is_empty();
            let vared = e.vared_prompts.clone();
            let status = e.prompt_status;
            let saved = std::mem::replace(&mut self.last, status);
            let prompts = if let Some((left, right)) = vared {
                (
                    self.expand_prompt(left, fds),
                    self.expand_prompt(right, fds),
                )
            } else {
                let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
                self.prompts(continuation, columns, fds)
            };
            self.last = saved;
            let e = self.editor.as_mut().unwrap();
            e.prompts = Some(prompts);
            e.redraw = true;
            Ok(0)
        } else if matches!(w, "run-help" | "which-command" | "expand-cmd-path") {
            Ok(self.command_widget(w))
        } else if matches!(w, "spell-word" | "expand-word" | "list-expand") {
            self.edit_word(w, fds)
        } else if w == "accept-and-menu-complete" {
            Ok(i32::from(!self.accept_menu(fds)?))
        } else if completion::widget(w) {
            self.complete(w, None, fds)
        } else if w == "read-command" {
            // zsh's read-command: read one key sequence, put its widget in
            // REPLY and the keys in KEYS.
            let map = self
                .keymaps
                .shared(&self.editor.as_ref().unwrap().map)
                .or_else(|| self.keymaps.shared(".safe"))
                .unwrap();
            match self.widget_read(WidgetRead::Key(map), fds)? {
                WidgetGot::Key(input::Key::Bound(keys, binding)) => {
                    let name = match binding {
                        keymap::Binding::Widget(name) => name,
                        keymap::Binding::String(_) => String::new(),
                    };
                    self.editor.as_mut().unwrap().keys = keys;
                    self.assign("REPLY", crate::Data::Scalar(name.into_bytes()), false, fds)?;
                    Ok(0)
                }
                _ => Ok(1),
            }
        } else if w == "bracketed-paste" {
            // zsh's bracketed-paste: read the paste, then assign it to a
            // named parameter or insert it, quoted as ${(q-)} under a numeric
            // argument other than 1 (zle_misc.c bracketedpaste).
            let args = args.strip_prefix(&[b"--".to_vec()]).unwrap_or(args);
            let WidgetGot::Paste(text) = self.widget_read(WidgetRead::Paste, fds)? else {
                return Ok(1);
            };
            if let Some(name) = args.first() {
                let name = String::from_utf8_lossy(name).into_owned();
                self.assign(&name, crate::Data::Scalar(text.into_bytes()), false, fds)?;
            } else {
                let numeric = self.editor.as_ref().unwrap().numeric;
                if numeric.is_some_and(|n| n != 1) {
                    let quoted = expansion::minimal_quotes(text.as_bytes(), false);
                    self.insert_text(&String::from_utf8_lossy(&quoted), fds)?;
                } else {
                    self.insert_text(&text, fds)?;
                }
            }
            Ok(0)
        } else if matches!(w, "magic-space" | "expand-history") {
            let magic = w.ends_with("magic-space");
            let comments = self.options.contains("interactivecomments");
            let state = &mut *self.state;
            let editor = state.editor.as_mut().unwrap();
            if magic {
                editor.insert(" ");
            }
            let line: String = editor.line.text.iter().collect();
            match state.history.expand_input(
                line.as_bytes(),
                false,
                &state.cwd,
                comments,
                &mut Vec::new(),
            ) {
                Ok(expansion) if expansion.changed => {
                    let remaining = editor.line.text.len() - editor.line.cursor;
                    editor.line.text = String::from_utf8_lossy(&expansion.line).chars().collect();
                    editor.line.cursor = editor.line.text.len().saturating_sub(remaining);
                    editor.line.mark = editor.line.mark.min(editor.line.text.len());
                    Ok(0)
                }
                _ => Ok(i32::from(!magic)),
            }
        } else {
            let words = self.setting("WORDCHARS", "*?_-.[]~=/&;!#$%^(){}<>");
            let extended_glob = self.options.contains("extendedglob");
            let editor = self.editor.as_mut().unwrap();
            let in_widget = editor.dispatch != Dispatch::Key;
            if in_widget {
                editor.record_called(w);
            }
            let ok = self.with_hooks(fds, |editor, history, hook| {
                let mut cx = Context {
                    history,
                    words: &words,
                    extended_glob,
                    hook,
                };
                editor.run_builtin(w, args, &mut cx)
            });
            let editor = self.editor.as_ref().unwrap();
            if in_widget
                && (editor.pending.is_some() || editor.operator.is_some())
                && (!editor.pushed_keys.is_empty() || self.reads_keys())
            {
                return self.keys_in_widget(fds);
            }
            if let Some(search) = &editor.search {
                if !search.vi {
                    self.call_hook_widget("zle-isearch-update", None, fds);
                }
                if in_widget {
                    return self.search_in_widget(fds);
                }
            }
            Ok(i32::from(!ok))
        }
    }
}
pub(super) fn host_name(fallback: &str) -> String {
    #[cfg(unix)]
    if let Ok(host) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        return host.trim().into();
    }
    fallback.into()
}
#[allow(unsafe_code)]
fn effective_ids() -> Option<(u32, u32)> {
    #[cfg(unix)]
    {
        Some(unsafe { (libc::geteuid(), libc::getegid()) })
    }
    #[cfg(windows)]
    {
        None
    }
}

/// What a widget of the editor does with a suffix that completion left.
enum SuffixFate {
    /// It stays removable.
    Pending,
    /// It becomes part of the line.
    Settled,
    Removed,
}

/// ZLE_KEEPSUFFIX and ZLE_MENUCMP in Src/Zle/iwidgets.list.
fn suffix_fate(w: &str) -> SuffixFate {
    match w {
        "accept-and-menu-complete"
        | "argument-base"
        | "bracketed-paste"
        | "clear-screen"
        | "complete-word"
        | "delete-char-or-list"
        | "describe-key-briefly"
        | "digit-argument"
        | "end-of-list"
        | "expand-or-complete"
        | "expand-or-complete-prefix"
        | "insert-last-word"
        | "list-choices"
        | "list-expand"
        | "magic-space"
        | "menu-complete"
        | "menu-expand-or-complete"
        | "menu-select"
        | "neg-argument"
        | "quoted-insert"
        | "recursive-edit"
        | "redisplay"
        | "reset-prompt"
        | "reverse-menu-complete"
        | "run-help"
        | "self-insert"
        | "self-insert-unmeta"
        | "set-mark-command"
        | "split-undo"
        | "universal-argument"
        | "vi-quoted-insert"
        | "vi-set-buffer"
        | "vi-set-mark"
        | "what-cursor-position"
        | "where-is"
        | "which-command" => SuffixFate::Pending,
        "auto-suffix-retain"
        | "backward-delete-char"
        | "backward-delete-word"
        | "backward-kill-line"
        | "backward-kill-word"
        | "copy-prev-shell-word"
        | "copy-prev-word"
        | "copy-region-as-kill"
        | "delete-char"
        | "delete-to-char"
        | "delete-word"
        | "kill-buffer"
        | "kill-line"
        | "kill-region"
        | "kill-whole-line"
        | "kill-word"
        | "put-replace-selection"
        | "redo"
        | "select-a-blank-word"
        | "select-a-shell-word"
        | "select-a-word"
        | "select-in-blank-word"
        | "select-in-shell-word"
        | "select-in-word"
        | "undo"
        | "vi-backward-delete-char"
        | "vi-backward-kill-word"
        | "vi-delete"
        | "vi-delete-char"
        | "vi-kill-eol"
        | "vi-kill-line"
        | "vi-put-after"
        | "vi-put-before"
        | "vi-undo-change"
        | "yank"
        | "yank-pop"
        | "zap-to-char" => SuffixFate::Settled,
        _ => SuffixFate::Removed,
    }
}

// These widgets end menu completion even when invoked inside a shell
// function. Handle their suffix at builtin dispatch, after resolving -N.
fn finishes_completion(w: &str) -> bool {
    matches!(
        w,
        "spell-word"
            | "expand-word"
            | "list-expand"
            | "set-local-history"
            | "expand-cmd-path"
            | "vi-caps-lock-panic"
            | "auto-suffix-remove"
            | "auto-suffix-retain"
    )
}

fn perform<T: Terminal>(
    shell: &mut Shell<'_>,
    fds: &Descriptors,
    t: &mut T,
    decoder: &mut Decoder,
    wait: Option<Duration>,
    mut paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
) -> io::Result<bool> {
    decoder.signal_aware = shell.host.is_some();
    // Only a shell with a host takes them; for another one they stay.
    let mut signal = decoder.signal_aware && crate::signals::pending();
    if signal {
        shell.run_traps(fds, t, &mut paint, (&mut *decoder, wait), |sh| {
            sh.pending_signals(fds);
        });
    } else {
        shell.pending_signals(fds);
    }
    let alarm = shell.editor.as_ref().unwrap().alarm;
    if shell.jump.is_none()
        && (shell.schedule_due() || alarm.is_some_and(|at| Instant::now() >= at))
    {
        signal = true;
        let result = shell.with_refresh_input(
            |sh| {
                sh.plain_output()?;
                sh.run_schedules(fds);
                if sh.jump.is_none() {
                    sh.check_idle(fds);
                }
                Ok(0)
            },
            t,
            &mut paint,
            Some((&mut *decoder, wait)),
        );
        if let Err(e) = result {
            shell.report(e, fds, None);
        }
    }
    decoder.alarm = shell.editor.as_ref().unwrap().alarm;
    if shell.jump == Some(Jump::Exit) {
        return Ok(true);
    }
    if let Some(jump) = shell.jump.take() {
        let e = shell.editor.as_mut().unwrap();
        let rings = e.interrupt();
        if e.result == Outcome::Interrupt {
            e.ended_by = Some(jump);
        }
        if rings && let Some(bytes) = shell.bell() {
            t.write(&bytes)?;
        }
        return Ok(true);
    }
    if shell.options.contains("notify") {
        shell.notify_jobs(fds);
    }
    #[cfg(any(windows, target_os = "linux"))]
    if shell.standby.len() < crate::jobs::STANDBY_POOL {
        #[cfg(windows)]
        if let Some(ready) = t.preparation_probe() {
            // The overlap trial queues the first real key immediately before
            // preparing. Its normal decoder and both paints still run.
            std::fs::File::create_new(ready)?;
            loop {
                match t.read(Some(Duration::from_secs(5)))? {
                    Input::Byte(byte) => {
                        decoder.push(&[byte]);
                        break;
                    }
                    Input::Resize => shell.editor_dimensions(t.reported_size()?),
                    _ => {
                        return Err(io::Error::other("keybench preparation probe timed out"));
                    }
                }
            }
        }
        shell.prepare_substitution(fds);
    }
    shell.editor.as_mut().unwrap().terminal_pending = t.pending_input();
    shell.editor.as_mut().unwrap().queued = decoder.queued();
    let mut dispatched = false;
    for (&fd, (func, widget)) in shell.fd_handlers.clone().iter() {
        if !shell.fd_handlers.contains_key(&fd) {
            continue;
        }
        let mut args = vec![fd.to_string().into_bytes()];
        match platform::file(fds, fd).and_then(|f| platform::read_event(f, Duration::ZERO)) {
            Ok(None) => continue,
            Ok(Some(platform::ReadEvent::Data)) => {}
            Ok(Some(platform::ReadEvent::Hangup)) => args.push(b"hup".to_vec()),
            #[cfg(unix)]
            Ok(Some(platform::ReadEvent::Error)) => args.push(b"err".to_vec()),
            Err(_) => {
                args.push(b"nval".to_vec());
                shell.fd_handlers.remove(&fd);
            }
        }
        dispatched = true;
        let result = shell.with_refresh_input(
            |sh| {
                if *widget {
                    sh.invoke(&String::from_utf8_lossy(func), &args, fds)
                } else {
                    sh.plain_output()?;
                    sh.call_function(func, &args, fds)
                }
            },
            t,
            &mut paint,
            Some((&mut *decoder, wait)),
        );
        if let Err(e) = result {
            shell.report(e, fds, None);
            shell.fd_handlers.remove(&fd);
        }
    }
    let bell_bytes = shell.bell();
    let bell = |t: &mut T| bell_bytes.as_ref().map_or(Ok(()), |bytes| t.write(bytes));
    for keys in shell.editor.as_mut().unwrap().pushed_keys.drain(..) {
        decoder.push(&keys);
    }
    let e = shell.editor.as_ref().unwrap();
    if let Some(w) = e.pending.clone() {
        if let Input::Byte(b) = decoder.raw(t, None)? {
            shell.editor.as_mut().unwrap().key_arrived();
            if b == 3 && !t.interrupts() && !w.ends_with("quoted-insert") {
                let input = (&mut *decoder, wait);
                shell.run_traps(fds, t, &mut paint, input, |sh| sh.interrupt_key(fds));
                return Ok(true);
            }
            let mut bytes = decoder.character(t, b, wait)?;
            // These two read it with the keys of insert mode (vigetkey).
            let mut stops = false;
            if w.starts_with("vi-find-") || w == "vi-replace-chars" {
                let main = shell.keymaps.get("main");
                if let Some(Binding::Widget(key)) = main.and_then(|map| map.get(&bytes)) {
                    stops = matches!(key.as_str(), "send-break" | "vi-cmd-mode");
                    if matches!(key.as_str(), "quoted-insert" | "vi-quoted-insert") {
                        match decoder.raw(t, None)? {
                            Input::Byte(b) => bytes = decoder.character(t, b, wait)?,
                            _ => stops = true,
                        }
                    }
                }
            }
            let c = String::from_utf8_lossy(&bytes)
                .chars()
                .next()
                .unwrap_or(char::REPLACEMENT_CHARACTER);
            let e = shell.editor.as_mut().unwrap();
            let old = e.line.clone();
            e.pending = None;
            if matches!(w.as_str(), "quoted-insert" | "vi-quoted-insert") {
                let widget = std::mem::replace(&mut e.widget, w.clone());
                if let Err(e) = shell.remove_suffix(Some(c), fds) {
                    shell.report(e, fds, None);
                }
                shell.editor.as_mut().unwrap().widget = widget;
            }
            let e = shell.editor.as_mut().unwrap();
            e.record_literal(&bytes);
            let run = |sh: &mut Shell<'_>| {
                sh.with_hooks(fds, |e, _, hook| {
                    let mut ok = !stops && e.literal(&w, c);
                    if e.moving.as_ref().is_some_and(|motion| motion.reads) {
                        ok = e.end_motion(Some(&w), ok, hook);
                    }
                    e.finish_change(ok);
                    ok
                })
            };
            let input = Some((&mut *decoder, wait));
            let ok = shell.with_terminal(run, fds, t, &mut paint, input);
            let e = shell.editor.as_mut().unwrap();
            e.read_status = i32::from(!ok);
            if !e.within {
                if !ok {
                    bell(t)?;
                }
                e.end_changes(old);
            }
            e.numeric = None;
            if let Some(operator) = e.ran.take() {
                e.last = operator;
            }
        } else {
            shell.editor.as_mut().unwrap().result = Outcome::Eof;
        }
        return Ok(true);
    }
    if e.listmax_asking() {
        let key = match decoder.raw(t, None)? {
            Input::Byte(b) => Some(b),
            _ => None,
        };
        shell.editor.as_mut().unwrap().answer_listmax(key);
        return Ok(true);
    }
    let local = if e.menu.as_ref().is_some_and(|menu| menu.selecting()) {
        Some("menuselect")
    } else if e.named.is_some() {
        Some("command")
    } else if e.search.is_some() {
        Some("isearch")
    } else if e.map == "vicmd" && e.visual.is_some() {
        Some("visual")
    } else if e.operator.is_some() {
        Some("viopp")
    } else {
        None
    };
    if shell.keymaps.get(&e.map).is_none() && e.map != ".safe" {
        // `bindkey -D` took the keymap away.
        let message = format!("No such keymap `{}'", e.map);
        let select = |sh: &mut Shell<'_>| sh.select_keymap(".safe", fds);
        shell.with_terminal(select, fds, t, &mut paint, Some((&mut *decoder, wait)));
        shell.editor.as_mut().unwrap().message = message;
        return Ok(true);
    }
    let maps = &shell.keymaps;
    let base = maps.get(&e.map).or_else(|| maps.get(".safe")).unwrap();
    #[cfg(feature = "trace-keys")]
    crate::keytrace::flush();
    let key = {
        key_span!(Read);
        decoder.key(
            t,
            base,
            local.and_then(|s| maps.get(s)),
            wait,
            if dispatched || signal {
                Some(Duration::ZERO)
            } else if !shell.fd_handlers.is_empty() {
                Some(Duration::from_millis(1))
            } else {
                shell.host.as_ref().map(|_| Duration::from_millis(25))
            },
        )?
    };
    let (keys, binding) = match key {
        Key::Poll => {
            return Ok(dispatched || signal);
        }
        Key::Resize => {
            shell.editor_dimensions(t.reported_size()?);
            return Ok(true);
        }
        Key::Eof => {
            shell.editor.as_mut().unwrap().result = Outcome::Eof;
            return Ok(true);
        }
        Key::Bound(k, b) => (k, b),
    };
    // The user's own binding of ^C is a key like any other.
    if keys == [3]
        && !t.interrupts()
        && matches!(&binding, Binding::Widget(w)
            if matches!(w.as_str(), "undefined-key" | "self-insert" | "send-break"))
    {
        shell.editor.as_mut().unwrap().key_arrived();
        let input = (&mut *decoder, wait);
        shell.run_traps(fds, t, &mut paint, input, |sh| sh.interrupt_key(fds));
        return Ok(true);
    }
    shell.editor.as_mut().unwrap().pasted = None;
    let mut w = match binding {
        Binding::Widget(w) => w,
        Binding::String(s) => {
            if !decoder.expand(&s) {
                bell(t)?;
            }
            return Ok(true);
        }
    };
    // zle -A gave the name to a builtin widget, or zle -D took it away. The
    // prompts below know the keys of theirs by name.
    let e = shell.editor.as_ref().unwrap();
    if e.search.is_none()
        && e.named.is_none()
        && !shell.widgets.contains_key(&w)
        && !shell.completion_widgets.contains_key(&w)
        && let Some(link) = shell.widget_links.get(&w)
    {
        w = link.clone().unwrap_or_else(|| "undefined-key".into());
    }
    let user_widget = shell.widgets.contains_key(&w);
    let e = shell.editor.as_deref_mut().unwrap();
    e.terminal_pending = t.pending_input();
    e.queued = decoder.queued();
    e.key_arrived();
    e.key_ran = true;
    e.keys = keys;
    e.message.clear();
    let builtin = w.trim_start_matches('.');
    let keep_menu = user_widget
        || matches!(
            builtin,
            "accept-and-menu-complete"
                | "argument-base"
                | "digit-argument"
                | "universal-argument"
                | "neg-argument"
                | "describe-key-briefly"
                | "end-of-list"
                | "where-is"
                | "recursive-edit"
                | "reset-prompt"
                | "run-help"
                | "which-command"
        );
    if builtin != "end-of-list" && !user_widget {
        e.shown_list.clear();
    }
    if !keep_menu && w != e.last && e.menu.as_ref().is_some_and(|menu| !menu.selecting()) {
        e.menu = None;
    }
    if !keep_menu && e.menu_key(&w) {
        return Ok(true);
    }
    if let Some(mut name) = e.named.take() {
        let done = if w == "bracketed-paste" {
            let text = decoder.paste(t, &e.keys);
            name.push_str(text.as_deref().unwrap_or_default());
            text.map(|_| false)
        } else {
            let (done, rings) = shell.name_key(&w, &mut name);
            if rings { bell(t) } else { Ok(()) }.map(|()| done)
        };
        let e = shell.editor.as_mut().unwrap();
        let Ok(true) = done else {
            e.named = Some(name);
            return done.map(|_| true);
        };
        let map = std::mem::take(&mut e.named_map);
        let select = |sh: &mut Shell<'_>| sh.select_keymap(&map, fds);
        shell.with_terminal(select, fds, t, &mut paint, Some((&mut *decoder, wait)));
        let e = shell.editor.as_mut().unwrap();
        if w == "send-break" {
            bell(t)?;
            e.last = "undefined-key".into();
            return Ok(true);
        }
        e.last_named.clone_from(&name);
        w = name;
    } else if w == "execute-last-named-cmd" {
        w = e.last_named.clone();
    }
    let mut searched = None;
    let e = shell.editor.as_mut().unwrap();
    if e.search.is_some() {
        let text = match w.as_str() {
            "self-insert" | "magic-space" => Some(String::from_utf8_lossy(&e.keys).into_owned()),
            "bracketed-paste" => Some(decoder.paste(t, &e.keys)?),
            "quoted-insert" | "vi-quoted-insert" => {
                let again = |decoder: &mut Decoder| decoder.push(&e.keys);
                match decoder.raw(t, None).inspect_err(|_| again(decoder))? {
                    Input::Byte(b) => {
                        let text = decoder.character(t, b, wait);
                        let text = text.inspect_err(|_| again(decoder))?;
                        Some(String::from_utf8_lossy(&text).into_owned())
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        e.base = Some(e.line.clone());
        let input = Some((&mut *decoder, wait));
        let run = |sh: &mut Shell<'_>| sh.search_key(&w, text, fds);
        let step = shell.with_terminal(run, fds, t, &mut paint, input);
        if step.ring {
            bell(t)?;
        }
        let e = shell.editor.as_mut().unwrap();
        if let Some(old) = e.base.take() {
            e.end_changes(old);
        }
        if let SearchEnd::Again = step.end {
            decoder.push(&e.keys);
        }
        if let (SearchEnd::Again | SearchEnd::Run | SearchEnd::Taken, Some(keep)) =
            (&step.end, step.keep)
        {
            // What a widget gave as text to look for types nothing else.
            let queue = decoder.take_queue();
            decoder.push(&queue[queue.len().saturating_sub(keep)..]);
        }
        if !matches!(step.end, SearchEnd::Run) {
            return Ok(true);
        }
        // It runs as a part of the search, so not a widget of the user's.
        w.insert(0, '.');
        searched = Some(e.last.clone());
    }
    let repeat_change =
        w.trim_start_matches('.') == "vi-repeat-change" && !shell.widgets.contains_key(&w);
    // Under IGNORE_EOF a widget of the user's own answers the end-of-file key.
    let user = shell.widgets.contains_key(&w);
    let hint = shell.exit_hint();
    let option = shell.options.contains("ignoreeof");
    let e = shell.editor.as_mut().unwrap();
    let vared = e.vared_prompts.is_some();
    let ignores = if vared { e.ignore_eof } else { option };
    // At the second prompt and in a search the key is one like any other.
    if e.line.text.is_empty() && e.prebuffer.is_empty() && searched.is_none() {
        if ignores {
            if !vared && !user && e.keys == [4] {
                e.message = hint.into();
                e.eof_refused = true;
                e.result = Outcome::Eof;
                e.last = e.operator.take().map_or(w, |operator| operator.widget);
                bell(t)?;
                return Ok(true);
            }
        } else if e.keys.last() == Some(&4) && e.operator.is_none() {
            // It ends the line whatever it is bound to, also as the last of
            // several keys, but not when an operator reads it.
            e.result = Outcome::Eof;
            return Ok(true);
        }
    }
    let old = e.line.clone();
    e.base = Some(old.clone());
    if repeat_change {
        if let Err(e) = shell.remove_suffix(None, fds) {
            shell.report(e, fds, None);
        }
        if let Some(keys) = shell.editor.as_mut().unwrap().repeat_change() {
            decoder.push(&keys);
        } else {
            bell(t)?;
        }
        return Ok(true);
    }
    e.record_keys(&w);
    if matches!(
        w.trim_start_matches('.'),
        "vi-put-after" | "vi-put-before" | "put-replace-selection"
    ) && let Some(reg @ ('*' | '+')) = shell.editor.as_ref().unwrap().register
        && !shell.widgets.contains_key(&w)
        && !shell.completion_widgets.contains_key(&w)
    {
        let selection = if reg == '*' { 'p' } else { 'c' };
        let text = terminal::clipboard(t, shell, decoder, selection)?;
        shell.editor.as_mut().unwrap().clipboard = text;
    }
    let status = shell.last;
    let pipeline = shell.pipeline.clone();
    let mut paste = None;
    if w == "bracketed-paste" && !shell.widgets.contains_key(&w) {
        let e = shell.editor.as_ref().unwrap();
        let motion = e.operator.is_some();
        let text = decoder.paste(t, &e.keys.clone())?;
        // As the range of an operator it fails.
        paste = (!motion).then_some(text);
    }
    if let Some(text) = paste {
        if let Err(e) = shell.insert_text(&text, fds) {
            shell.report(e, fds, None);
        }
    } else {
        let result = if shell.editor.as_ref().unwrap().suffix_function.is_some()
            || shell.widgets.contains_key(&w)
            || shell.completion_widgets.contains_key(&w)
            || completion::widget(w.trim_start_matches('.'))
            || shell.widget_hooks
                && (shell.editor.as_ref().unwrap().operator.is_some() || !hooks::quiet(&w))
            || matches!(
                w.trim_start_matches('.'),
                "recursive-edit"
                    | "where-is"
                    | "vi-caps-lock-panic"
                    | "describe-key-briefly"
                    | "universal-argument"
                    | "read-command"
            ) {
            shell.with_refresh_input(
                |sh| {
                    // A widget may print or block before requesting a redraw.
                    // Show the input batched during typeahead before its output.
                    if sh.editor.as_ref().unwrap().deferred_paint {
                        sh.paint_pending_redisplay()?;
                    }
                    sh.run_key(&w, fds)
                },
                t,
                &mut paint,
                Some((&mut *decoder, wait)),
            )
        } else {
            shell.run_key(&w, fds)
        };
        let code = result.unwrap_or_else(|e| shell.report(e, fds, None));
        shell.forget_error();
        let e = shell.editor.as_mut().unwrap();
        e.finish_change(code == 0);
        e.read_status = i32::from(code != 0);
        if std::mem::take(&mut e.bell_requested) || code != 0 && !e.within {
            bell(t)?;
        }
    }
    if !shell.exits() {
        shell.last = status;
        shell.pipeline = pipeline;
    }
    let e = shell.editor.as_mut().unwrap();
    for (reg, text) in e.copies.drain(..) {
        terminal::copy_clipboard(t, reg, text.as_bytes())?;
    }
    // undo N or UNDO_CHANGE_NO may have recorded part of the edit already.
    let old = e.base.take().unwrap_or(old);
    // Inside a widget of the user it is a part of what that one does.
    if !e.within {
        e.end_changes(old);
    }
    if !std::mem::take(&mut e.prefix) && e.pending.is_none() {
        e.numeric = None;
        e.radix = 10;
        e.first_digit = false;
    }
    if let Some(operator) = e.ran.take() {
        // The key was only a motion for it.
        e.last = operator;
    } else if e.search.is_none()
        && e.named.is_none()
        && (w.trim_start_matches('.') != "reset-prompt" || user)
    {
        e.last = searched.unwrap_or(w);
    }
    Ok(true)
}
/// With IGNORE_EOF, the end of file that ends the shell all the same.
pub const EOF_REFUSALS: u32 = 10;

impl Interactive {
    /// Run one interactive shell on the provided terminal; restore cooked modes
    /// before submitting every command so child processes inherit normal input.
    pub fn edit(&mut self, term: &mut impl Terminal) -> io::Result<()> {
        let result = self.edit_lines(term);
        result.and(term.release())
    }
    fn edit_lines(&mut self, term: &mut impl Terminal) -> io::Result<()> {
        #[cfg(feature = "trace-keys")]
        crate::keytrace::enable();
        let mut pre = String::new();
        let mut initial = String::new();
        let mut memory = Memory::default();
        let mut decoder = Decoder::default();
        let mut query = term.supports_queries();
        self.shell.init_cursor_keys();
        self.shell.options.insert("zle");
        self.shell.modules.resolve('b', "zle");
        let mut refusals = 0;
        while self.shell.jump != Some(Jump::Exit) {
            if pre.is_empty() {
                self.shell.editor_dimensions(term.reported_size()?);
                // The message about ^D is still below the last prompt.
                if refusals == 0
                    && let Some(mark) = self.shell.partial_line_mark(&self.fds)
                {
                    term.write_cooked(mark.as_bytes())?;
                }
                self.shell.notify_jobs(&self.fds);
                let revision = self.shell.fd_revision;
                if self.shell.acts_before_prompt() {
                    term.release()?;
                }
                self.shell.run_hook("precmd", &[], &self.fds);
                self.shell.update_descriptors(revision, &mut self.fds);
                if self.shell.jump == Some(Jump::Exit) {
                    break;
                }
            }
            self.shell.index_interactive_commands();
            self.shell.prefetch_commands();
            let timeout = self
                .shell
                .setting("KEYTIMEOUT", "40")
                .parse::<u32>()
                .unwrap_or(40);
            let wait = (timeout > 0).then(|| Duration::from_millis(u64::from(timeout) * 10));
            let vi = self
                .shell
                .keymaps
                .get("main")
                .zip(self.shell.keymaps.get("viins"))
                .is_some_and(|(a, b)| std::ptr::eq(a, b));
            let number = memory
                .next
                .take()
                .filter(|n| self.history().get(*n).is_some())
                .unwrap_or(self.history().number + 1);
            if let Some(entry) = self.history().get(number) {
                initial = String::from_utf8_lossy(&entry.command).into_owned();
            }
            memory.stack.append(&mut self.shell.buffer_stack);
            let mut stacked = None;
            if initial.is_empty()
                && let Some((text, at)) = memory.stack.pop()
            {
                initial = String::from_utf8_lossy(&text).into_owned();
                stacked = Some(at);
            }
            let mut editor = Editor::new(
                &initial,
                &pre,
                self.history().number + 1,
                memory,
                vi,
                self.shell.options.contains("overstrike"),
            );
            editor.prompt_status = self.shell.last;
            editor.level = self.shell.subshell_level;
            if let Some(at) = stacked {
                editor.line.cursor = at.min(editor.line.text.len());
            }
            editor.line.event = number;
            editor.before.clone_from(&self.shell.last_widget);
            editor.prompting = true;
            self.shell.editor = Some(crate::Shared::new(editor));
            self.shell.start_alarm();
            let cursor = std::sync::Mutex::new(cursor::Cursor::new(&mut self.shell));
            let mut integration = terminal::Integration::default();
            let mut modkeys = false;
            let run = (|| {
                let extensions = self
                    .shell
                    .get(".term.extensions")
                    .map(|d| d.fields())
                    .unwrap_or_default();
                integration = terminal::Integration::new(term.supports_queries(), &extensions);
                term.bracketed_paste(!extensions.iter().any(|s| s == b"-bracketed-paste"));
                term.flow_control(self.shell.options.contains("flowcontrol"));
                term.enter()?;
                if std::mem::take(&mut query) {
                    terminal::query(term, &mut self.shell, &self.fds, &mut decoder, extensions)?;
                }
                let reported = term.reported_size()?;
                self.shell.editor_dimensions(reported);
                let size = drawing_size(reported);
                term.user_code(true);
                let status = self.shell.last;
                let (mut left, right) = self.shell.prompts(!pre.is_empty(), size.0, &self.fds);
                // ^C ends what the prompt runs. The line is still to come.
                if self.shell.interrupt_waits() {
                    self.shell.pending_signals(&self.fds);
                }
                term.user_code(false);
                self.shell.editor.as_mut().unwrap().prompting = false;
                if self.shell.jump == Some(Jump::TrapInterrupt) {
                    self.shell.jump = None;
                    self.shell.last = status;
                }
                if self.shell.options.contains("promptcr") {
                    term.write(b"\r")?;
                }
                integration.begin_prompt(term, !pre.is_empty())?;
                let blank_prompt = left.is_empty()
                    && right.is_empty()
                    && self.shell.setting("TERM", "unknown").is_empty();
                if blank_prompt {
                    // With no clear-to-EOL, blank the initial cell. ConPTY
                    // coalesces a space and CR with the following edit, so
                    // keep that cell in the prompt grid across redisplays.
                    if cfg!(windows) {
                        left.push(' ');
                    } else {
                        term.write(b" \r")?;
                    }
                }
                let mut display = Display::default();
                display.mark_right = integration.prompt;
                display.message_below = refusals > 0;
                if integration.prompt {
                    // The prompt markers already reset attributes where zsh
                    // does, between the prompt start and its first text.
                    display.attributes_reset();
                }
                let mut paint = |term: &mut dyn Terminal, frame: &Redisplay| {
                    if let Some(name) = &frame.context {
                        return cursor.lock().unwrap().custom(name, term);
                    }
                    frame.paint(term, &mut display, &left, &right)
                };
                let mut first_paint = true;
                // The user's widget for a new line runs when the line is on
                // the screen, and with text in it also the redraw hook.
                let mut begins = self.shell.begins_line();
                loop {
                    let editor = self.shell.editor.as_mut().unwrap();
                    editor.terminal_pending = term.pending_input();
                    editor.queued = decoder.queued();
                    let exiting = self.shell.jump == Some(Jump::Exit);
                    let e = self.shell.editor.as_mut().unwrap();
                    e.deferred_paint = !(begins || first_paint && integration.prompt)
                        && typeahead(e, &decoder, exiting);
                    // As in zsh's zlecore, the redraw hook follows each widget
                    // of a key, not the line's first refresh and not the end
                    // of the input (X04: a hook that sets BUFFER must not fill
                    // a prompt or block EOF).
                    if e.redraws(begins && !first_paint) {
                        let input = Some((&mut decoder, wait));
                        self.shell
                            .editor_hook(hooks::REDRAW, &self.fds, term, &mut paint, input);
                    }
                    let options = self.shell.options;
                    let palette = self.shell.region_palette();
                    let hlgroups = self
                        .shell
                        .modules
                        .available('p', ".zle.hlgroups")
                        .then(|| self.shell.hlgroups.0.clone());
                    let e = self.shell.editor.as_mut().unwrap();
                    if !e.deferred_paint {
                        let done = e.result != Outcome::Editing || exiting;
                        let mut frame = Redisplay::take(e, options, hlgroups, palette);
                        frame.no_right = done && self.shell.options.contains("transientrprompt");
                        self.shell
                            .paint_frame(&self.fds, term, &frame, &mut paint)?;
                    }
                    let e = self.shell.editor.as_mut().unwrap();
                    if e.result != Outcome::Editing || exiting {
                        break;
                    }
                    // Keep the cursor change with its paint. ConPTY can
                    // otherwise forward it ahead of the blank prompt.
                    let defer_cursor = cfg!(windows) && blank_prompt && e.deferred_paint;
                    if std::mem::take(&mut first_paint) {
                        term.start_input()?;
                        if integration.prompt {
                            term.write(b"\x1b]133;B\x1b\\")?;
                        }
                        if integration.modkeys {
                            modkeys = true;
                            term.write(b"\x1b[>4;1m")?;
                        }
                        #[cfg(any(windows, target_os = "linux"))]
                        self.shell.warm_prompt_substitution(&self.fds);
                        if begins {
                            let input = Some((&mut decoder, wait));
                            let init = "zle-line-init";
                            self.shell
                                .editor_hook(init, &self.fds, term, &mut paint, input);
                            continue;
                        }
                    }
                    begins = false;
                    if !defer_cursor {
                        cursor.lock().unwrap().update(&mut self.shell, term)?;
                    }
                    self.shell.update_descriptors(0, &mut self.fds);
                    loop {
                        match perform(
                            &mut self.shell,
                            &self.fds,
                            term,
                            &mut decoder,
                            wait,
                            &mut paint,
                        ) {
                            Ok(false) => continue,
                            Ok(true) => break,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
                            Err(e) => return Err(e),
                        }
                    }
                }
                if self.shell.accepted() {
                    let input = Some((&mut decoder, wait));
                    self.shell
                        .editor_hook("zle-line-finish", &self.fds, term, &mut paint, input);
                    if self.shell.jump == Some(Jump::TrapInterrupt) {
                        self.shell.jump = None;
                        self.shell.editor.as_mut().unwrap().result = Outcome::Interrupt;
                    }
                }
                cursor.lock().unwrap().reset(term)?;
                let fds = &self.fds;
                let refused = self
                    .shell
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.eof_refused && refusals + 1 < EOF_REFUSALS);
                self.shell.transformed(fds, term, |t| {
                    if refused {
                        display.rewind(t)
                    } else {
                        display.finish(t)
                    }
                })
            })();
            let keys = if modkeys {
                term.write(b"\x1b[>4m")
            } else {
                Ok(())
            };
            let restore = keys.and(cursor.into_inner().unwrap().finish(
                &mut self.shell,
                term,
                Terminal::pause,
            ));
            // The accepted line may fork; no standby launch thread may remain.
            #[cfg(target_os = "linux")]
            self.shell.finish_standby_launches();
            let e = self.shell.end_editor(&self.fds);
            memory = e.memory;
            self.shell.buffer_stack.append(&mut memory.stack);
            run.and(restore)?;
            initial.clear();
            if self.shell.jump == Some(Jump::Exit) {
                break;
            }
            match e.result {
                Outcome::Interrupt => {
                    let line = e.line.text.iter().collect::<String>().into_bytes();
                    self.shell.line_aborted("ZLE_LINE_ABORTED", line, &self.fds);
                    // The end of a loop in a widget has left the status alone.
                    if self.shell.last == 0 {
                        self.shell.last = 1;
                    }
                    for keys in &e.pushed_keys {
                        decoder.push(keys);
                    }
                    decoder.line_aborted();
                    // Empty when a widget has put the lines aside.
                    self.abandon(e.prebuffer.as_bytes(), |_| term.release())?;
                    pre.clear();
                    continue;
                }
                Outcome::Eof if e.eof_refused => {
                    refusals += 1;
                    if refusals >= EOF_REFUSALS {
                        break;
                    }
                    continue;
                }
                Outcome::Eof if pre.is_empty() => {
                    if self.confirm_eof()? {
                        break;
                    }
                    continue;
                }
                Outcome::Accept => {
                    let mut line = e.line.text.iter().collect::<String>().into_bytes();
                    self.keyboard_hack(&mut line);
                    pre.push_str(&String::from_utf8_lossy(&line));
                    pre.push('\n');
                }
                _ => {}
            }
            refusals = 0;
            let cwd = integration.pwd.then(|| self.shell.cwd.clone());
            let mut started = false;
            let submitted =
                self.submit_interactive(pre.as_bytes(), e.result == Outcome::Eof, |event| {
                    if let Progress::Line(s) = event {
                        term.write(s)?;
                        return term.write(b"\r\n");
                    }
                    term.release()?;
                    if integration.output && matches!(event, Progress::Run) {
                        term.write(b"\x1b]133;C\x1b\\")?;
                        started = true;
                    }
                    Ok(())
                });
            if cwd.as_ref().is_some_and(|path| *path != self.shell.cwd) {
                integration.directory(term, &self.shell.cwd)?;
            }
            if started && !self.shell.without_terminal {
                term.write(b"\x1b]133;D\x1b\\")?;
            }
            match submitted? {
                InputResult::Continue => continue,
                InputResult::End | InputResult::Exit => break,
                InputResult::Recall(s) => initial = String::from_utf8_lossy(&s).into_owned(),
                InputResult::Print(s) => {
                    term.write(&s)?;
                    term.write(b"\r\n")?;
                }
                InputResult::Complete => {}
            }
            pre.clear();
            if e.result == Outcome::Eof || self.shell.without_terminal {
                break;
            }
        }
        Ok(())
    }
}

/// The elements of an array as vared shows them: a backslash stands before
/// each separator and each backslash, and before nothing else.
fn join_fields<'a>(fields: impl Iterator<Item = &'a Vec<u8>>, separators: &[u8]) -> Vec<u8> {
    let mut text = Vec::new();
    for (i, field) in fields.enumerate() {
        if i > 0 {
            text.extend(separators.first());
        }
        for &c in field {
            if c == b'\\' || separators.contains(&c) {
                text.push(b'\\');
            }
            text.push(c);
        }
    }
    text
}

/// The fields of an edited array. White space separates in runs, any other
/// character of IFS by itself. A backslash is only special before a
/// separator or another backslash, or as the first character of the text.
fn split_fields(text: &[u8], separators: &[u8]) -> Vec<Vec<u8>> {
    let space = |c: &u8| c.is_ascii_whitespace() && separators.contains(c);
    let skip = |at: usize| at + text[at..].iter().take_while(|c| space(c)).count();
    let mut fields = Vec::new();
    let mut at = skip(0);
    if text.get(at).is_some_and(|c| separators.contains(c)) {
        fields.push(Vec::new());
    }
    while let Some(&c) = text.get(at) {
        if separators.contains(&c) || c == b'\\' {
            at = skip(at + 1);
        }
        let mut field = Vec::new();
        while let Some(&c) = text.get(at) {
            if separators.contains(&c) {
                break;
            }
            let next = text.get(at + 1);
            if c == b'\\' && next.is_some_and(|n| *n == b'\\' || separators.contains(n)) {
                at += 1;
            }
            field.push(text[at]);
            at += 1;
        }
        fields.push(field);
        at = skip(at);
    }
    fields
}

#[test]
fn edited_arrays_keep_backslashes_before_ordinary_characters() {
    let split = |text: &str, separators: &str| -> Vec<String> {
        split_fields(text.as_bytes(), separators.as_bytes())
            .into_iter()
            .map(|f| String::from_utf8(f).unwrap())
            .collect()
    };
    assert_eq!(split("a x\\C 'b c'", " \t\n"), ["a", "x\\C", "'b", "c'"]);
    assert_eq!(split("  a\\ b\\\\c  d ", " \t\n"), ["a b\\c", "d"]);
    assert_eq!(split("a::b: c", ": "), ["a", "", "b", "c"]);
    assert_eq!(split(":a", ":"), ["", "a"]);
    let fields = [b"a b".to_vec(), b"$x\\".to_vec(), b"c".to_vec()];
    let joined = join_fields(fields.iter(), b" \t\n");
    assert_eq!(joined, b"a\\ b $x\\\\ c");
    assert_eq!(split_fields(&joined, b" \t\n"), fields);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VaredKind {
    Scalar,
    Array,
    Association,
}

struct VaredEdit<'a> {
    name: &'a [u8],
    allow_eof: bool,
    allow_history: bool,
    prompt: Option<&'a [u8]>,
    rprompt: Option<&'a [u8]>,
    init_map: Option<usize>,
    vicmd_map: Option<usize>,
    init_widget: Option<String>,
    finish_widget: Option<String>,
}

impl Shell<'_> {
    pub(crate) fn vared(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        self.vared_on::<Console>(args, fds, None)
    }

    /// `term` takes the place of the console, whatever standard input is.
    fn vared_on<T: Terminal>(
        &mut self,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
        term: Option<&mut T>,
    ) -> Result<i32> {
        self.init_cursor_keys();
        let mut create = false;
        let mut make_array = false;
        let mut make_assoc = false;
        let mut allow_eof = false;
        let mut allow_history = false;
        let mut prompt = None;
        let mut rprompt = None;
        let mut init_keymap = None;
        let mut vicmd_keymap = None;
        let mut init_widget = None;
        let mut finish_widget = None;
        while let Some((arg, tail)) = args.split_first() {
            let Some(mut flags) = arg.strip_prefix(b"-") else {
                break;
            };
            args = tail;
            if flags.is_empty() || flags == b"-" {
                break;
            }
            while let Some((&f, rest)) = flags.split_first() {
                flags = rest;
                match f {
                    b'a' => make_array = true,
                    b'A' => make_assoc = true,
                    b'c' => create = true,
                    b'e' => allow_eof = true,
                    b'h' => allow_history = true,
                    b'p' | b'r' | b'M' | b'm' | b'i' | b'f' => {
                        let val = if !rest.is_empty() {
                            rest
                        } else {
                            let (v, t) = args.split_first().ok_or_else(|| {
                                Fault::error(format!("argument expected after -{}", f as char))
                            })?;
                            args = t;
                            v.as_slice()
                        };
                        match f {
                            b'p' => prompt = Some(val),
                            b'r' => rprompt = Some(val),
                            b'M' => init_keymap = Some(String::from_utf8_lossy(val).into_owned()),
                            b'm' => vicmd_keymap = Some(String::from_utf8_lossy(val).into_owned()),
                            b'i' => init_widget = Some(String::from_utf8_lossy(val).into_owned()),
                            _ => finish_widget = Some(String::from_utf8_lossy(val).into_owned()),
                        }
                        break;
                    }
                    _ => return Err(Fault::error(format!("bad option: -{}", f as char))),
                }
            }
        }
        if make_array && make_assoc {
            return Err(Fault::error("incompatible options: -a and -A"));
        }
        let [raw_target] = args else {
            return Err(Fault::error(if args.is_empty() {
                "not enough arguments"
            } else {
                "too many arguments"
            }));
        };
        if self.editor.is_some() {
            return Err(Fault::error("ZLE cannot be used recursively"));
        }
        let init_map = match &init_keymap {
            Some(name) => Some(
                self.keymaps
                    .map_id(name)
                    .ok_or_else(|| Fault::error(format!("no such keymap: {name}")))?,
            ),
            None => None,
        };
        let vicmd_map = match &vicmd_keymap {
            Some(name) => Some(
                self.keymaps
                    .map_id(name)
                    .ok_or_else(|| Fault::error(format!("no such keymap: {name}")))?,
            ),
            None => None,
        };
        let target = String::from_utf8_lossy(raw_target).into_owned();
        let (base, subscript) = if let Some((name, sub)) = target.split_once('[') {
            let Some(sub) = sub.strip_suffix(']') else {
                return Err(Fault::error(format!("not an identifier: {target}")));
            };
            (name, Some(sub))
        } else {
            (target.as_str(), None)
        };
        // A positional parameter need not be set.
        let positional =
            subscript.is_none() && !base.is_empty() && base.bytes().all(|b| b.is_ascii_digit());
        if !positional && !crate::params::identifier(base) {
            return Err(Fault::error(format!("not an identifier: {target}")));
        }
        let resolved = self.reference_binding(base)?.0;
        let param = self.current(&resolved);
        if param.readonly
            || matches!(
                resolved.as_str(),
                "LINENO"
                    | "status"
                    | "ARGC"
                    | "ZSH_SUBSHELL"
                    | "ZSH_EVAL_CONTEXT"
                    | "zsh_eval_context"
                    | ".zle.sgr"
                    | ".zle.esc"
            )
        {
            return Err(Fault {
                ends_list: false,
                ..Fault::read_only(target)
            });
        }
        let existing = self
            .get(base)
            .or_else(|| positional.then(|| crate::Data::Scalar(vec![])));
        let is_new = existing.is_none();
        let separators = self.ifs();
        let (kind, initial) = match existing {
            None => {
                if !create {
                    return Err(Fault::error(format!("no such variable: {target}")));
                }
                let kind = if subscript.is_some() {
                    VaredKind::Scalar
                } else if make_assoc {
                    VaredKind::Association
                } else if make_array {
                    VaredKind::Array
                } else {
                    VaredKind::Scalar
                };
                (kind, Vec::new())
            }
            Some(data) => {
                if let Some(sub) = subscript {
                    let elem = self.subscript(data, sub, fds)?;
                    (
                        VaredKind::Scalar,
                        elem.map(crate::Data::scalar).unwrap_or_default(),
                    )
                } else {
                    match data {
                        crate::Data::Scalar(bytes) => (VaredKind::Scalar, bytes),
                        crate::Data::Array(elems) => {
                            (VaredKind::Array, join_fields(elems.iter(), &separators))
                        }
                        crate::Data::Association(map) => {
                            let parts = map.iter().flat_map(|(k, v)| [k, v]);
                            (VaredKind::Association, join_fields(parts, &separators))
                        }
                    }
                }
            }
        };
        let edit = VaredEdit {
            name: raw_target,
            allow_eof,
            allow_history,
            prompt,
            rprompt,
            init_map,
            vicmd_map,
            init_widget,
            finish_widget,
        };
        let edited = if let Some(term) = term {
            self.vared_edit(&initial, &edit, fds, term)?
        } else if platform::file(fds, 0).is_ok_and(std::io::IsTerminal::is_terminal) {
            let mut console = Console::default();
            self.vared_edit(&initial, &edit, fds, &mut console)?
        } else {
            self.vared_read_line(fds)?
        };
        let Some(edited) = edited else {
            return Ok(if self.exits() { self.last } else { 1 });
        };
        match kind {
            VaredKind::Scalar => {
                self.assign(&target, crate::Data::Scalar(edited), false, fds)?;
            }
            VaredKind::Array | VaredKind::Association => {
                let words = split_fields(&edited, &separators);
                if kind == VaredKind::Association {
                    if !words.len().is_multiple_of(2) {
                        return Err(Fault::error(
                            "bad set of key/value pairs for associative array",
                        ));
                    }
                    if is_new {
                        let mut map = std::collections::BTreeMap::new();
                        for pair in words.as_chunks::<2>().0 {
                            map.insert(pair[0].clone(), pair[1].clone());
                        }
                        self.assign(&target, crate::Data::association(map), false, fds)?;
                    } else {
                        // Assignment to an existing association reads key/value fields.
                        self.assign(&target, crate::Data::Array(words), false, fds)?;
                    }
                } else {
                    self.assign(&target, crate::Data::Array(words), false, fds)?;
                }
            }
        }
        Ok(0)
    }

    fn vared_read_line(&self, fds: &Descriptors) -> Result<Option<Vec<u8>>> {
        use std::io::Read;
        let Some(mut input) = fds.get(&0).and_then(Option::as_deref) else {
            return Ok(None);
        };
        let mut line = Vec::new();
        let mut saw_any = false;
        let mut byte = [0u8];
        loop {
            match input.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {
                    saw_any = true;
                    if byte[0] == b'\n' {
                        break;
                    }
                    if (line.len() as u64) >= zeta_parse::MAX_SOURCE_BYTES {
                        return Err(Fault::error("vared input too large"));
                    }
                    line.push(byte[0]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
        if !saw_any {
            return Ok(None);
        }
        #[cfg(windows)]
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Ok(Some(line))
    }

    fn vared_edit<T: Terminal>(
        &mut self,
        initial: &[u8],
        edit: &VaredEdit<'_>,
        fds: &Descriptors,
        term: &mut T,
    ) -> Result<Option<Vec<u8>>> {
        let saved_main = edit.init_map.map(|id| {
            let old = self.keymaps.map_id("main");
            self.keymaps.set_alias("main", id);
            old
        });
        let saved_vicmd = edit.vicmd_map.map(|id| {
            let old = self.keymaps.map_id("vicmd");
            self.keymaps.set_alias("vicmd", id);
            old
        });
        // With the history the text is a line after the command's.
        let event = self.history.number + usize::from(edit.allow_history);
        let saved_history = (!edit.allow_history).then(|| std::mem::take(&mut self.history));
        let timeout = self
            .setting("KEYTIMEOUT", "40")
            .parse::<u32>()
            .unwrap_or(40);
        let wait = (timeout > 0).then(|| Duration::from_millis(u64::from(timeout) * 10));
        let vi = self
            .keymaps
            .get("main")
            .zip(self.keymaps.get("viins"))
            .is_some_and(|(a, b)| std::ptr::eq(a, b));
        let initial_text = String::from_utf8_lossy(initial);
        let mut editor = Editor::new(
            &initial_text,
            "",
            event,
            Memory::default(),
            vi,
            self.options.contains("overstrike"),
        );
        editor.vared_name = edit.name.to_vec();
        editor.ignore_eof = !edit.allow_eof;
        editor.prompt_status = self.last;
        editor.level = self.subshell_level;
        editor.before.clone_from(&self.last_widget);
        editor.prompting = true;
        let raw_prompt =
            |s: Option<&[u8]>| String::from_utf8_lossy(s.unwrap_or_default()).into_owned();
        editor.vared_prompts = Some((raw_prompt(edit.prompt), raw_prompt(edit.rprompt)));
        self.editor = Some(crate::Shared::new(editor));
        self.start_alarm();
        let cursor = std::sync::Mutex::new(cursor::Cursor::new(self));
        let mut decoder = Decoder::default();
        let run = (|| -> io::Result<()> {
            term.flow_control(self.options.contains("flowcontrol"));
            term.enter()?;
            term.start_input()?;
            self.editor_dimensions(term.reported_size()?);
            let left = edit
                .prompt
                .map(|p| self.expand_prompt(String::from_utf8_lossy(p).into_owned(), fds))
                .unwrap_or_default();
            let right = edit
                .rprompt
                .map(|p| self.expand_prompt(String::from_utf8_lossy(p).into_owned(), fds))
                .unwrap_or_default();
            self.editor.as_mut().unwrap().prompting = false;
            let mut display = Display::default();
            let mut paint = |term: &mut dyn Terminal, frame: &Redisplay| {
                if let Some(name) = &frame.context {
                    return cursor.lock().unwrap().custom(name, term);
                }
                frame.paint(term, &mut display, &left, &right)
            };
            let mut first_refresh = true;
            let mut begins = edit.init_widget.is_some() || self.begins_line();
            loop {
                let editor = self.editor.as_mut().unwrap();
                editor.terminal_pending = term.pending_input();
                editor.queued = decoder.queued();
                let exiting = self.jump == Some(Jump::Exit);
                let e = self.editor.as_mut().unwrap();
                e.deferred_paint = !begins && typeahead(e, &decoder, exiting);
                if e.redraws(begins && !first_refresh) {
                    let input = Some((&mut decoder, wait));
                    self.editor_hook(hooks::REDRAW, fds, term, &mut paint, input);
                }
                let options = self.options;
                let palette = self.region_palette();
                let hlgroups = self
                    .modules
                    .available('p', ".zle.hlgroups")
                    .then(|| self.hlgroups.0.clone());
                let e = self.editor.as_mut().unwrap();
                if !e.deferred_paint {
                    let frame = Redisplay::take(e, options, hlgroups, palette);
                    self.paint_frame(fds, term, &frame, &mut paint)?;
                }
                let e = self.editor.as_mut().unwrap();
                if e.result != Outcome::Editing || exiting {
                    break;
                }
                if std::mem::take(&mut first_refresh) && begins {
                    let init = edit.init_widget.as_deref().unwrap_or("zle-line-init");
                    let input = Some((&mut decoder, wait));
                    self.editor_hook(init, fds, term, &mut paint, input);
                    continue;
                }
                begins = false;
                cursor.lock().unwrap().update(self, term)?;
                loop {
                    match perform(self, fds, term, &mut decoder, wait, &mut paint) {
                        Ok(false) => continue,
                        Ok(true) => break,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
                        Err(e) => return Err(e),
                    }
                }
            }
            // An aborted line has no end.
            if self.accepted() {
                let finish = edit.finish_widget.as_deref().unwrap_or("zle-line-finish");
                let input = Some((&mut decoder, wait));
                self.editor_hook(finish, fds, term, &mut paint, input);
            }
            cursor.lock().unwrap().reset(term)?;
            self.transformed(fds, term, |t| display.finish(t))
        })();
        let restore = cursor.into_inner().unwrap().finish(self, term, T::restore);
        let e = self.end_editor(fds);
        if let Some(history) = saved_history {
            self.history = history;
        }
        if let Some(Some(id)) = saved_vicmd {
            self.keymaps.set_alias("vicmd", id);
        }
        if let Some(Some(id)) = saved_main {
            self.keymaps.set_alias("main", id);
        }
        run.and(restore)?;
        if e.result == Outcome::Interrupt {
            self.line_aborted("ZLE_VARED_ABORTED", e.text().into_bytes(), fds);
            if e.ended_by == Some(Jump::TrapInterrupt) {
                self.jump = e.ended_by;
            } else if e.ended_by.is_none()
                && let Some(interrupted) = &mut self.vared_interrupted
            {
                *interrupted = true;
            }
        }
        Ok(match e.result {
            Outcome::Accept => Some(e.line.text.into_iter().collect::<String>().into_bytes()),
            Outcome::Interrupt | Outcome::Eof | Outcome::Editing => None,
        })
    }
}

#[test]
fn dynamic_prefix_uses_shell_characters_and_rejects_bad_lengths() {
    let mut session =
        Interactive::with_io("/caf\u{e9}/sub".into(), Descriptors::new(), false).unwrap();
    let sh = &mut session.shell;
    sh.evaluate(
        b"HOME=/elsewhere; setopt multibyte; zsh_directory_name() { reply=(place $count) }",
        "test",
        &session.fds,
    )
    .unwrap();
    for (count, expected) in [
        ("5", "~[place]/sub"),
        ("9", "~[place]"),
        ("4", "/caf\u{e9}/sub"),
        ("99", "/caf\u{e9}/sub"),
        ("bad", "/caf\u{e9}/sub"),
    ] {
        sh.evaluate(format!("count={count}").as_bytes(), "test", &session.fds)
            .unwrap();
        assert_eq!(sh.expand_prompt_percent("%~", &session.fds), expected);
    }
}

/// Collects one frame's output so capabilities can be transformed.
struct Capture {
    size: (usize, usize),
    output: Vec<u8>,
}
impl Terminal for Capture {
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        Ok(self.size)
    }
    fn read(&mut self, _: Option<std::time::Duration>) -> io::Result<terminal::Input> {
        Ok(terminal::Input::Timeout)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.output.extend_from_slice(bytes);
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
enum Piece<'a> {
    Text(&'a [u8]),
    Cap(&'static str, Option<usize>),
}

/// Split display output into text (attributes included, as zsh sets those
/// without tcout) and the cursor and erase capabilities zsh sends by tcout.
fn capabilities(mut bytes: &[u8]) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut text = 0;
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let Some(csi) = rest.strip_prefix(b"\x1b[") else {
            i += 1;
            continue;
        };
        let params = csi.iter().take_while(|b| b.is_ascii_digit()).count();
        let Some(&end) = csi.get(params) else { break };
        let count = std::str::from_utf8(&csi[..params])
            .ok()
            .and_then(|n| n.parse().ok());
        let step = |one: &'static str, many: &'static str| match count {
            None | Some(1) => Some((one, None)),
            Some(n) => Some((many, Some(n))),
        };
        let cap = match (end, count) {
            (b'K', None) => Some(("ce", None)),
            (b'J', None) => Some(("cd", None)),
            (b'J', Some(2)) => Some(("cl", None)),
            (b'H', None) => Some(("ho", None)),
            (b'A', _) => step("up", "UP"),
            (b'B', _) => step("do", "DO"),
            (b'C', _) => step("nd", "RI"),
            (b'D', _) => step("le", "LE"),
            _ => None,
        };
        let length = 2 + params + 1;
        if let Some((name, count)) = cap {
            if text < i {
                pieces.push(Piece::Text(&bytes[text..i]));
            }
            pieces.push(Piece::Cap(name, count));
            bytes = &bytes[i + length..];
            i = 0;
            text = 0;
        } else {
            i += length;
        }
    }
    if text < bytes.len() {
        pieces.push(Piece::Text(&bytes[text..]));
    }
    pieces
}

#[cfg(test)]
#[test]
fn transformation_sees_capabilities_and_keeps_attributes() {
    assert_eq!(
        capabilities(b"\x1b[0m\x1b[Kab\x1b[3A\r\x1b[1C\x1b[32mc\x1b[2J\x1b[H"),
        [
            Piece::Text(b"\x1b[0m"),
            Piece::Cap("ce", None),
            Piece::Text(b"ab"),
            Piece::Cap("UP", Some(3)),
            Piece::Text(b"\r"),
            Piece::Cap("nd", None),
            Piece::Text(b"\x1b[32mc"),
            Piece::Cap("cl", None),
            Piece::Cap("ho", None),
        ]
    );
}

#[cfg(test)]
#[path = "../tests/x06termquery.rs"]
mod x06termquery;
