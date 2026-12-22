//! ZLE read loop and widgets, following Src/Zle/zle_{main,thingy,params,hist}.c.
//! Copyright (c) 1992-1997 Paul Falstad. See LICENSE.md.
mod completion;
pub(crate) use completion::Control;
mod computil;
mod cursor;
mod defaults;
mod display;
pub use display::replay_screen;
mod editor;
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
};
pub(crate) use display::{Abilities, NearColor, Palette, parse_highlight_sgr};
use display::{Display, Prompt};
pub(crate) use editor::Editor;
use editor::{Memory, Outcome};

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
    time::Duration,
};
pub(crate) use terminal::drawing_size;
pub use terminal::{Console, Input, Terminal};

pub(super) fn confirm_removal(
    term: &mut dyn Terminal,
    question: &str,
    beep: bool,
    wait: bool,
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
            match term.read(None)? {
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
pub(super) enum WidgetRead {
    Key(std::sync::Arc<keymap::Map>),
    Paste,
}
pub(super) enum WidgetGot {
    Key(input::Key),
    Paste(String),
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
/// ISIG turns a ^Z or ^C into a signal and drops the byte (T503).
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
#[derive(Default)]
pub(super) struct Redisplay {
    context: Option<String>,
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
            e.message = std::mem::take(&mut listing);
        }
        let status = if let Some(s) = &e.search {
            format!(
                "{}{}-i-search: {}",
                if s.failed { "failing " } else { "" },
                if s.forward { "fwd" } else { "bck" },
                s.query
            )
        } else if let Some(n) = &e.named {
            format!("execute: {n}")
        } else {
            e.message.clone()
        };
        let mut buffer = e.line.text.clone();
        buffer.extend(e.postdisplay.chars());
        Self {
            context: None,
            redraw: std::mem::take(&mut e.redraw),
            clear_screen: std::mem::take(&mut e.clear_screen),
            trash: std::mem::take(&mut e.trash),
            listing,
            status,
            buffer,
            cursor: e.line.cursor,
            regions: e.regions.clone(),
            hlgroups,
            palette,
            no_right: false,
            combining: options.contains("combiningchars"),
            single_line: options.contains("singlelinezle"),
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
        if self.trash {
            return display.suspend(term);
        }
        if self.redraw {
            display.reset_attributes(term)?;
            term.write(if self.clear_screen {
                b"\x1b[2J\x1b[H"
            } else {
                b"\r"
            })?;
            *display = Display::default();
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
            *display = Display::default();
        }
        {
            key_span!(Regions);
            display.set_regions_with(&self.regions, self.hlgroups.as_deref(), &self.palette);
        }
        display.set_view(self.combining, self.single_line);
        let right = if self.no_right { "" } else { right };
        display.draw(term, left, right, &self.buffer, self.cursor, &self.status)
    }
}

pub(crate) const DELTOCHAR_WIDGETS: [&str; 2] = ["delete-to-char", "zap-to-char"];

pub(super) fn builtin_widgets() -> impl Iterator<Item = &'static str> {
    defaults::EMACSBIND
        .into_iter()
        .chain(defaults::METABIND)
        .chain(defaults::VICMDBIND)
        .chain(defaults::VIINSBIND)
        .chain([
            "complete-word",
            "expand-or-complete-prefix",
            "menu-complete",
            "menu-expand-or-complete",
            "reverse-menu-complete",
            "list-choices",
        ])
}
impl Shell<'_> {
    /// The palette for this frame's regions. A frame without any needs none,
    /// so the terminal database is not read on every key.
    fn region_palette(&self) -> Palette {
        match &self.editor {
            Some(e) if !e.regions.is_empty() => self.highlight_palette(),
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
    pub(crate) fn partial_line_mark(&mut self, fds: &Descriptors) -> Option<String> {
        if !self.options.contains("promptsp") || !self.options.contains("promptcr") {
            return None;
        }
        let mark = self.setting("PROMPT_EOL_MARK", "%B%S%#%s%b");
        let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
        let mark = self.with_prompt(false, columns, fds, |prompt| prompt.expand(&mark));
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
        self.with_prompt(continuation, columns, fds, |prompt| {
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
        self.with_prompt(false, columns, fds, |prompt| prompt.expand(&text))
    }
    pub(super) fn expand_prompt_percent(&mut self, text: &str, fds: &Descriptors) -> String {
        let columns = self.setting("COLUMNS", "80").parse().unwrap_or(80);
        self.with_prompt(false, columns, fds, |prompt| {
            // The single (%) parameter flag forces only percent escapes.
            prompt.bang = false;
            prompt.literal_percent = false;
            prompt.expand(text)
        })
    }
    fn with_prompt<T>(
        &mut self,
        continuation: bool,
        columns: usize,
        fds: &Descriptors,
        run: impl FnOnce(&mut Prompt<'_>) -> T,
    ) -> T {
        let home = self.setting("HOME", "");
        let login = self.setting("USERNAME", "");
        let user = self.setting("USER", &login);
        let computer = self.setting("COMPUTERNAME", "");
        let host = self.setting("HOST", &host_name(&computer));
        let level = self.setting("SHLVL", "1").parse().unwrap_or(1);
        let psvar = match self.get("psvar") {
            Some(crate::Data::Array(a)) => a,
            _ => vec![],
        };
        let tty = self.setting("TTY", "");
        let zone = crate::modules::fixed_zone(self.setting("TZ", "").as_bytes());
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
                crate::Data::Association(map) => Some(map.clone()),
                _ => None,
            })
            .or_else(|| hlgroups.then(|| self.hlgroups.0.clone()));
        let mut prompt = Prompt {
            dynamic: None,
            cwd: &String::from_utf8_lossy(&cwd),
            // The prefix was matched in native bytes. Translate its end to
            // the offset in the same lossy UTF-8 representation as cwd.
            named: named.as_ref().map(|(name, len)| (name.as_slice(), *len)),
            script: self.name,
            source: &self.file_location(self.line).0,
            source_line: self.file_location(self.line).1,
            stack_depth: self.callstack.len(),
            zone,
            tty: &tty,
            highlights: highlights.as_deref(),
            nearcolor,
            autoload_nearcolor: None,
            terminal: None,
            context: &context,
            line: self.line,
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
            continuation,
            columns,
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
        let frame = Redisplay::take(self.editor.as_mut().unwrap(), options, hlgroups, palette);
        Self::send_refresh(output, frame)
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
        let Some((name, args)) = args.split_first() else {
            return Ok(i32::from(self.editor.is_none()));
        };
        let args = if matches!(name.as_slice(), b"-C" | b"-N")
            && args.first().is_some_and(|v| v == b"--")
        {
            &args[1..]
        } else {
            args
        };
        match name.as_slice() {
            b"-F" | b"-Fw" | b"-wF" | b"-FL" | b"-LF" => {
                if args.is_empty() || name.contains(&b'L') {
                    let selected = match args {
                        [] => None,
                        [s] => Some(
                            std::str::from_utf8(s)
                                .ok()
                                .and_then(|v| v.parse::<i32>().ok())
                                .ok_or_else(|| Fault::error("invalid file descriptor"))?,
                        ),
                        _ => return Err(Fault::error("zle -FL expects at most one descriptor")),
                    };
                    for (fd, (handler, widget)) in self.fd_handlers.iter() {
                        if selected.is_some_and(|n| n != *fd) {
                            continue;
                        }
                        writeln!(
                            platform::file(fds, 1)?,
                            "zle -F{} {fd} {}",
                            if *widget { "w" } else { "" },
                            String::from_utf8_lossy(&expansion::quote_bytes(handler))
                        )?;
                    }
                } else {
                    let fd = std::str::from_utf8(&args[0])
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                        .filter(|n| *n >= 0)
                        .ok_or_else(|| Fault::error("invalid file descriptor"))?;
                    match &args[1..] {
                        [] => return Ok(i32::from(self.fd_handlers.remove(&fd).is_none())),
                        [handler] => {
                            platform::file(fds, fd)?;
                            self.fd_handlers
                                .insert(fd, (handler.clone(), name.contains(&b'w')));
                        }
                        _ => {
                            return Err(Fault::error(
                                "zle -F expects a descriptor and optional handler",
                            ));
                        }
                    }
                }
                Ok(0)
            }
            b"-C" => {
                let [widget, base, func] = args else {
                    return Err(Fault::error("zle -C requires a widget, base and function"));
                };
                let base = String::from_utf8_lossy(base);
                let base = base.trim_start_matches('.');
                if !completion::widget(base) || widget.starts_with(b".") {
                    return Err(Fault::error("invalid completion widget"));
                }
                self.modules.resolve('b', "compadd");
                let name = String::from_utf8_lossy(widget).into_owned();
                self.widgets.remove(&name);
                self.completion_widgets
                    .insert(name, (base.into(), func.clone()));
                Ok(0)
            }
            b"-la" | b"-al" => {
                let mut names: std::collections::BTreeSet<String> =
                    builtin_widgets().map(str::to_string).collect();
                if self.modules.loaded.contains_key("zsh/deltochar") {
                    names.extend(DELTOCHAR_WIDGETS.into_iter().map(str::to_string));
                }
                names.extend(self.widgets.keys().cloned());
                names.extend(self.completion_widgets.keys().cloned());
                if args.is_empty() {
                    for n in names {
                        writeln!(platform::file(fds, 1)?, "{n}")?;
                    }
                    return Ok(0);
                }
                Ok(i32::from(!args.iter().all(|n| {
                    names.contains(String::from_utf8_lossy(n).as_ref())
                })))
            }
            b"-N" => {
                let Some((name, rest)) = args.split_first() else {
                    return Err(Fault::error("widget name required"));
                };
                if rest.len() > 1 || name.starts_with(b".") {
                    return Err(Fault::error("invalid widget definition"));
                }
                self.completion_widgets
                    .remove(String::from_utf8_lossy(name).as_ref());
                self.widgets.insert(
                    String::from_utf8_lossy(name).into_owned(),
                    rest.first().unwrap_or(name).clone(),
                );
                Ok(0)
            }
            // zle -A old new: new names the same widget as old (bin_zle_link).
            b"-A" => {
                let [old, new] = args else {
                    return Err(Fault::error("zle -A requires two widget names"));
                };
                let old = String::from_utf8_lossy(old).into_owned();
                let new = String::from_utf8_lossy(new).into_owned();
                if new.starts_with('.') {
                    return Err(Fault::error(format!("can't link to `{new}'")));
                }
                let user = if old.starts_with('.') {
                    None
                } else {
                    self.widgets
                        .get(&old)
                        .cloned()
                        .map(Ok)
                        .or_else(|| self.completion_widgets.get(&old).cloned().map(Err))
                };
                let base = old.trim_start_matches('.');
                match user {
                    Some(Ok(func)) => {
                        self.completion_widgets.remove(&new);
                        self.widgets.insert(new, func);
                    }
                    Some(Err(completion)) => {
                        self.widgets.remove(&new);
                        self.completion_widgets.insert(new, completion);
                    }
                    // A builtin linked back under its own name restores it.
                    None if base == new
                        && (old.starts_with('.') || builtin_widgets().any(|w| w == base)) =>
                    {
                        self.widgets.remove(&new);
                        self.completion_widgets.remove(&new);
                    }
                    None => return Err(Fault::error(format!("no such widget `{old}'"))),
                }
                Ok(0)
            }
            b"-l" | b"-L" | b"-lL" | b"-Ll" => {
                let mut definitions = name.contains(&b'L');
                let mut args = args;
                while let Some((flag, tail)) = args.split_first() {
                    match flag.as_slice() {
                        b"-L" => definitions = true,
                        b"-l" => {}
                        b"--" => {
                            args = tail;
                            break;
                        }
                        _ => break,
                    }
                    args = tail;
                }
                let listed: Vec<_> = if args.is_empty() {
                    self.widgets
                        .keys()
                        .chain(self.completion_widgets.keys())
                        .map(String::as_str)
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .collect()
                } else {
                    args.iter()
                        .map(|n| std::str::from_utf8(n).unwrap_or(""))
                        .collect()
                };
                let mut out = platform::file(fds, 1)?;
                for widget in listed {
                    let function = self.widgets.get(widget);
                    let completion = self.completion_widgets.get(widget);
                    if function.is_none() && completion.is_none() {
                        return Ok(1);
                    }
                    if definitions {
                        write!(
                            out,
                            "zle -{} ",
                            if completion.is_some() { 'C' } else { 'N' }
                        )?;
                        if widget.starts_with('-') {
                            out.write_all(b"-- ")?;
                        }
                        out.write_all(&expansion::quote_bytes(widget.as_bytes()))?;
                        if let Some((base, func)) = completion {
                            write!(out, " .{base} ")?;
                            out.write_all(&expansion::quote_bytes(func))?;
                        } else if let Some(func) =
                            function.filter(|f| f.as_slice() != widget.as_bytes())
                        {
                            out.write_all(b" ")?;
                            out.write_all(&expansion::quote_bytes(func))?;
                        }
                        writeln!(out)?;
                    } else if args.is_empty() {
                        write!(out, "{widget}")?;
                        if let Some((base, func)) = completion {
                            write!(out, " -C .{base} {}", String::from_utf8_lossy(func))?;
                        } else if let Some(func) =
                            function.filter(|f| f.as_slice() != widget.as_bytes())
                        {
                            write!(out, " ({})", String::from_utf8_lossy(func))?;
                        }
                        writeln!(out)?;
                    }
                }
                Ok(0)
            }
            // zle -T tc func installs, zle -Tr tc removes and zle -LT lists
            // the capability transformation (Src/Zle/zle_thingy.c).
            b"-T" | b"-Tr" | b"-LT" | b"-TL" => {
                if name != b"-T" && name != b"-Tr" {
                    if let Some(func) = &self.tc_transform {
                        let mut out = platform::file(fds, 1)?;
                        out.write_all(b"zle -T tc ")?;
                        out.write_all(&expansion::quote_bytes(func))?;
                        writeln!(out)?;
                    }
                    return Ok(0);
                }
                match (name == b"-Tr", args) {
                    (false, [kind, func]) if kind == b"tc" => {
                        self.tc_transform = Some(func.clone());
                        Ok(0)
                    }
                    (true, [kind]) if kind == b"tc" => {
                        self.tc_transform = None;
                        Ok(0)
                    }
                    (_, [kind, ..]) if kind != b"tc" => Err(Fault::error(format!(
                        "invalid transformation type: {}",
                        String::from_utf8_lossy(kind)
                    ))),
                    _ => Err(Fault::error("wrong number of arguments")),
                }
            }
            _ if self.editor.is_none() => Err(Fault::error(
                "widgets can only be called when ZLE is active",
            )),
            b"-U" => {
                // As zsh's option parser, a lone `-` also ends the options.
                let args = match args {
                    [first, rest @ ..] if first == b"--" || first == b"-" => rest,
                    _ => args,
                };
                let [keys] = args else {
                    return Err(Fault::error("zle -U expects one string"));
                };
                self.editor.as_mut().unwrap().pushed_keys.push(keys.clone());
                Ok(0)
            }
            b"-K" => {
                let key = args
                    .first()
                    .ok_or_else(|| Fault::error("keymap name required"))?;
                let key = String::from_utf8_lossy(key);
                if self.keymaps.get(&key).is_none() {
                    return Err(Fault::error("no such keymap"));
                }
                self.editor.as_mut().unwrap().map = key.into_owned();
                Ok(0)
            }
            b"-R" => self.paint_pending_redisplay().map(|()| 0),
            // Invalidate the display before the widget prints. The refresh
            // shows the line as it is now; the following redraw makes the next
            // paint start from a blank model instead of patching over output
            // the widget is about to write.
            b"-I" => {
                let Some(editor) = self.editor.as_mut() else {
                    return Ok(1);
                };
                let redraw = editor.redraw;
                let clear_screen = editor.clear_screen;
                editor.trash = true;
                self.paint_pending_redisplay()?;
                if let Some(editor) = self.editor.as_mut() {
                    editor.redraw = redraw;
                    editor.clear_screen = clear_screen;
                }
                Ok(0)
            }
            b"-f" => {
                let Some(editor) = self.editor.as_mut() else {
                    return Err(Fault::error(
                        "widgets can only be called when ZLE is active",
                    ));
                };
                if args.is_empty() {
                    return Err(Fault::error("zle -f expects a flag"));
                }
                for flag in args {
                    match flag.as_slice() {
                        b"vichange" => editor.vichange = true,
                        b"yank" | b"yankbefore" | b"keepsuffix" => {}
                        _ => return Err(Fault::error("invalid zle flag")),
                    }
                }
                Ok(0)
            }
            b"-M" if args.len() == 1 => {
                self.editor.as_mut().unwrap().message =
                    String::from_utf8_lossy(&args[0]).into_owned();
                Ok(0)
            }
            _ => {
                let mut args = args;
                let mut nolast = false;
                while let Some((flag, tail)) = args.split_first() {
                    match flag.as_slice() {
                        b"--" => {
                            args = tail;
                            break;
                        }
                        b"-fnolast" => {
                            nolast = true;
                            args = tail;
                        }
                        b"-f" => match tail.split_first() {
                            Some((f, rest)) if f == b"nolast" => {
                                nolast = true;
                                args = rest;
                            }
                            _ => return Err(Fault::error("'nolast' expected after -f")),
                        },
                        b"-N" | b"-w" | b"-Nw" => args = tail,
                        _ => break,
                    }
                }
                let name = String::from_utf8_lossy(name).into_owned();
                let result = self.invoke(&name, args, fds);
                // A called widget becomes $LASTWIDGET unless -f nolast
                // (execzlefunc's lbindk).
                if !nolast && let Some(editor) = self.editor.as_mut() {
                    editor.last = name;
                }
                result
            }
        }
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
    fn editor_hook(
        &mut self,
        name: &str,
        fds: &Descriptors,
        term: &mut impl Terminal,
        paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
    ) {
        if self.widgets.contains_key(name)
            && let Err(error) = self.with_refresh(|sh| sh.invoke(name, &[], fds), term, paint)
        {
            self.report(error, fds, None);
        }
    }
    // A shell widget can refresh the screen and then block in read -k.
    // Keep the terminal on its owning thread while the widget evaluates.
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
                script_aliases: None,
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
            script_aliases: None,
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
    fn widget_read(&mut self, read: WidgetRead) -> Result<WidgetGot> {
        let mut decoder = input::Decoder::default();
        for keys in self.editor.as_mut().unwrap().pushed_keys.drain(..) {
            decoder.push(&keys);
        }
        let pushed = decoder.take_queue();
        match self.widget_refresh.clone() {
            Some(Refresh::Direct(_, Some(reader))) => Ok(reader(read, pushed)?),
            Some(Refresh::Relay(output, true)) => {
                let (tx, reply) = std::sync::mpsc::sync_channel(0);
                output
                    .send(WidgetRequest::Read(read, pushed, tx))
                    .map_err(|_| Fault::error("editor input closed"))?;
                Ok(reply
                    .recv()
                    .map_err(|_| Fault::error("editor input closed"))??)
            }
            _ => {
                let got = serve_read(&mut decoder, &mut input::Exhausted, None, read, &pushed)?;
                let rest = decoder.take_queue();
                if !rest.is_empty() {
                    self.editor.as_mut().unwrap().pushed_keys.push(rest);
                }
                Ok(got)
            }
        }
    }
    fn invoke(&mut self, w: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        key_span!(Widget);
        let combining = self.options.contains("combiningchars");
        self.editor.as_mut().unwrap().combining = combining;
        let previous = std::mem::replace(&mut self.editor.as_mut().unwrap().widget, w.into());
        let result = if let Some(f) = self.widgets.get(w).cloned() {
            self.call_function(&f, args, fds)
        } else if let Some((base, func)) = self.completion_widgets.get(w).cloned() {
            self.complete(&base, Some(&func), fds)
        } else if completion::widget(w.trim_start_matches('.')) {
            self.complete(w.trim_start_matches('.'), None, fds)
        } else if w.trim_start_matches('.') == "read-command" {
            // zsh's read-command: read one key sequence, put its widget in
            // REPLY and the keys in KEYS.
            let map = self
                .keymaps
                .shared(&self.editor.as_ref().unwrap().map)
                .or_else(|| self.keymaps.shared(".safe"))
                .unwrap();
            match self.widget_read(WidgetRead::Key(map))? {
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
        } else if w.trim_start_matches('.') == "bracketed-paste" {
            // zsh's bracketed-paste: read the paste, then assign it to a
            // named parameter or insert it, quoted as ${(q-)} under a numeric
            // argument other than 1 (zle_misc.c bracketedpaste).
            let args = args.strip_prefix(&[b"--".to_vec()]).unwrap_or(args);
            let WidgetGot::Paste(text) = self.widget_read(WidgetRead::Paste)? else {
                return Ok(1);
            };
            if let Some(name) = args.first() {
                let name = String::from_utf8_lossy(name).into_owned();
                self.assign(&name, crate::Data::Scalar(text.into_bytes()), false, fds)?;
            } else {
                let editor = self.editor.as_mut().unwrap();
                if editor.numeric.is_some_and(|n| n != 1) {
                    let quoted = expansion::minimal_quotes(text.as_bytes(), false);
                    editor.insert(&String::from_utf8_lossy(&quoted));
                } else {
                    editor.insert(&text);
                }
            }
            Ok(0)
        } else if matches!(w.trim_start_matches('.'), "magic-space" | "expand-history") {
            let magic = w.ends_with("magic-space");
            let comments = self.options.contains("interactivecomments");
            let state = &mut *self.state;
            let editor = state.editor.as_mut().unwrap();
            if magic {
                editor.insert(" ");
            }
            let line: String = editor.line.text.iter().collect();
            match state
                .history
                .expand_input(line.as_bytes(), false, &state.cwd, comments)
            {
                Ok(expansion) if expansion.changed => {
                    let remaining = editor.line.text.len() - editor.line.cursor;
                    editor.line.text = String::from_utf8_lossy(&expansion.line).chars().collect();
                    editor.line.cursor = editor.line.text.len().saturating_sub(remaining);
                    editor.line.mark = editor.line.mark.min(editor.line.text.len());
                    Ok(0)
                }
                _ => Ok(i32::from(!magic)),
            }
        } else if DELTOCHAR_WIDGETS.contains(&w.trim_start_matches('.'))
            && !self.modules.loaded.contains_key("zsh/deltochar")
        {
            Ok(1)
        } else {
            let words = self.setting("WORDCHARS", "*?_-.[]~=/&;!#$%^(){}<>");
            let s = &mut *self.state;
            Ok(i32::from(!s.editor.as_mut().unwrap().builtin(
                w.trim_start_matches('.'),
                args,
                &s.history,
                &words,
                s.options.contains("extendedglob"),
            )))
        };
        self.editor.as_mut().unwrap().widget = previous;
        result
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

fn perform<T: Terminal>(
    shell: &mut Shell<'_>,
    fds: &Descriptors,
    t: &mut T,
    decoder: &mut Decoder,
    wait: Option<Duration>,
    mut paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
) -> io::Result<bool> {
    decoder.signal_aware = shell.host.is_some();
    let signal = crate::signals::pending();
    shell.pending_signals(fds);
    if shell.jump == Some(Jump::Return) {
        shell.jump = None;
        shell.editor.as_mut().unwrap().result = Outcome::Interrupt;
        return Ok(true);
    }
    if shell.jump == Some(Jump::Exit) {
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
        let result = shell.with_refresh(
            |sh| {
                if *widget {
                    sh.invoke(&String::from_utf8_lossy(func), &args, fds)
                } else {
                    sh.call_function(func, &args, fds)
                }
            },
            t,
            &mut paint,
        );
        if let Err(e) = result {
            shell.report(e, fds, None);
            shell.fd_handlers.remove(&fd);
        }
    }
    let beep = shell.options.contains("beep");
    let zbeep = shell.get("ZBEEP").map(|v| v.scalar());
    let bell = |t: &mut T| {
        if let Some(bytes) = &zbeep {
            t.write(&keymap::parse_key(bytes))
        } else if beep {
            t.write(b"\x07")
        } else {
            Ok(())
        }
    };
    for keys in shell.editor.as_mut().unwrap().pushed_keys.drain(..) {
        decoder.push(&keys);
    }
    let e = shell.editor.as_ref().unwrap();
    if let Some(w) = e.pending.clone() {
        if let Input::Byte(b) = decoder.raw(t, None)? {
            let bytes = decoder.character(t, b, wait)?;
            let c = String::from_utf8_lossy(&bytes)
                .chars()
                .next()
                .unwrap_or(char::REPLACEMENT_CHARACTER);
            let e = shell.editor.as_mut().unwrap();
            let old = e.line.clone();
            e.pending = None;
            e.record_literal(&bytes);
            let ok = e.literal(&w, c);
            e.finish_change(ok);
            if !ok {
                bell(t)?;
            }
            e.remember(old);
            e.numeric = None;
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
    } else if e.visual.is_some() {
        Some("visual")
    } else if e.operator.is_some() {
        Some("viopp")
    } else {
        None
    };
    let maps = &shell.keymaps;
    let base = maps
        .get(if e.search.is_some() || e.named.is_some() {
            "main"
        } else {
            &e.map
        })
        .or_else(|| maps.get(".safe"))
        .unwrap();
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
    let mut w = match binding {
        Binding::Widget(w) => w,
        Binding::String(s) => {
            if !decoder.expand(&s) {
                bell(t)?;
            }
            return Ok(true);
        }
    };
    let e = shell.editor.as_deref_mut().unwrap();
    e.terminal_pending = t.pending_input();
    e.queued = decoder.queued();
    e.keys = keys;
    e.message.clear();
    if w != e.last && e.menu.as_ref().is_some_and(|menu| !menu.selecting()) {
        e.menu = None;
    }
    if e.menu_key(&w) {
        return Ok(true);
    }
    if let Some(mut name) = e.named.take() {
        match w.as_str() {
            "accept-line" => {
                w = name.clone();
                e.last_named = name;
            }
            "send-break" => return Ok(true),
            "backward-delete-char" => {
                name.pop();
                e.named = Some(name);
                return Ok(true);
            }
            _ => {
                name.push_str(&String::from_utf8_lossy(&e.keys));
                e.named = Some(name);
                return Ok(true);
            }
        }
    } else if w == "execute-last-named-cmd" {
        w = e.last_named.clone();
    }
    if let Some(search) = &mut e.search {
        let mut repeat = false;
        let failed = search.failed;
        match w.as_str() {
            "self-insert" | "magic-space" => {
                search.query.push_str(&String::from_utf8_lossy(&e.keys))
            }
            "bracketed-paste" => search.query.push_str(&decoder.paste(t, &e.keys)?),
            "quoted-insert" | "vi-quoted-insert" => {
                if let Input::Byte(b) = decoder
                    .raw(t, None)
                    .inspect_err(|_| decoder.push(&e.keys))?
                {
                    search.query.push_str(&String::from_utf8_lossy(
                        &decoder
                            .character(t, b, wait)
                            .inspect_err(|_| decoder.push(&e.keys))?,
                    ));
                }
            }
            "backward-delete-char" | "vi-backward-delete-char" => {
                if search.query.pop().is_none() {
                    bell(t)?;
                }
            }
            "backward-kill-word" | "vi-backward-kill-word" => {
                if search.query.is_empty() {
                    bell(t)?;
                } else {
                    let trimmed = search.query.trim_end();
                    let stop = trimmed.rfind(char::is_whitespace).map_or(0, |i| i + 1);
                    search.query.truncate(stop);
                }
            }
            "accept-line" | "vi-cmd-mode" if search.vi => {
                let state = &mut *shell.state;
                if !state
                    .editor
                    .as_mut()
                    .unwrap()
                    .finish_vi_search(&state.history)
                {
                    bell(t)?;
                }
                return Ok(true);
            }
            "vi-repeat-search" | "vi-rev-repeat-search" => {
                search.forward = search.original_direction != (w == "vi-rev-repeat-search");
                repeat = true;
            }
            "history-incremental-search-forward"
            | "history-incremental-search-backward"
            | "history-incremental-pattern-search-forward"
            | "history-incremental-pattern-search-backward" => {
                let forward = w.ends_with("forward");
                if search.forward != forward
                    && let Some(range) = &search.matched
                {
                    search.forward = forward;
                    e.line.cursor = if forward { range.end } else { range.start };
                    return Ok(true);
                }
                search.forward = forward;
                if search.query.is_empty() {
                    search.query = e.memory.last_search.clone();
                }
                repeat = true;
            }
            "send-break" => {
                bell(t)?;
                e.line = search.origin.clone();
                e.search = None;
                return Ok(true);
            }
            "accept-search" | "vi-cmd-mode" => {
                if !search.query.is_empty() {
                    e.memory.last_search = search.query.clone();
                }
                e.search = None;
                return Ok(true);
            }
            _ => {
                if failed {
                    bell(t)?;
                }
                if !search.query.is_empty() {
                    e.memory.last_search = search.query.clone();
                }
                e.search = None;
            }
        }
        if e.search.is_some() {
            if e.search.as_ref().is_some_and(|s| s.vi) {
                return Ok(true);
            }
            let s = &mut *shell.state;
            if !s.editor.as_mut().unwrap().search(&s.history, repeat) && !failed {
                bell(t)?;
            }
            return Ok(true);
        }
    }
    let repeat_change = w == "vi-repeat-change" && !shell.widgets.contains_key(&w);
    // A widget of the user's own answers the end-of-file key itself.
    let user = shell.widgets.contains_key(&w);
    let eof_hint = (shell.options.contains("ignoreeof") && !user).then(|| shell.exit_hint());
    let e = shell.editor.as_mut().unwrap();
    // Raw input disables the terminal driver's interrupt character.
    if e.keys == [3] && matches!(w.as_str(), "undefined-key" | "self-insert") {
        w = "send-break".into();
    }
    if e.keys == [4]
        && e.line.text.is_empty()
        && e.prebuffer.is_empty()
        && !e.ignore_eof
        && let Some(hint) = eof_hint
    {
        e.message = hint.into();
        e.eof_refused = true;
        e.result = Outcome::Eof;
        bell(t)?;
        return Ok(true);
    }
    if e.keys == [4]
        && e.line.text.is_empty()
        && matches!(w.as_str(), "list-choices" | "delete-char-or-list")
    {
        if !e.ignore_eof {
            e.result = Outcome::Eof;
        }
        return Ok(true);
    }
    let old = e.line.clone();
    e.base = Some(old.clone());
    e.remove_suffix(&w, user);
    if repeat_change {
        if let Some(keys) = e.repeat_change() {
            decoder.push(&keys);
        } else {
            bell(t)?;
        }
        return Ok(true);
    }
    e.record_keys(&w);
    if w == "send-break" && e.keys == [3] {
        shell.dispatch_trap("INT", fds);
    }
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
    if w == "bracketed-paste" && !shell.widgets.contains_key(&w) {
        let keys = shell.editor.as_ref().unwrap().keys.clone();
        let text = decoder.paste(t, &keys)?;
        shell.editor.as_mut().unwrap().insert(&text);
    } else {
        let result = if shell.widgets.contains_key(&w)
            || shell.completion_widgets.contains_key(&w)
            || completion::widget(w.trim_start_matches('.'))
        {
            shell.with_refresh_input(
                |sh| {
                    // A widget may print or block before requesting a redraw.
                    // Show the input batched during typeahead before its output.
                    if sh.editor.as_ref().unwrap().deferred_paint {
                        sh.paint_pending_redisplay()?;
                    }
                    sh.invoke(&w, &[], fds)
                },
                t,
                &mut paint,
                Some((&mut *decoder, wait)),
            )
        } else {
            shell.invoke(&w, &[], fds)
        };
        let code = result.unwrap_or_else(|e| shell.report(e, fds, None));
        if matches!(shell.jump, Some(Jump::Unsupported | Jump::EndInput)) {
            shell.jump = None;
        }
        shell.editor.as_mut().unwrap().finish_change(code == 0);
        if code != 0 {
            bell(t)?;
        }
    }
    shell.last = status;
    shell.pipeline = pipeline;
    let e = shell.editor.as_mut().unwrap();
    for (reg, text) in e.copies.drain(..) {
        terminal::copy_clipboard(t, reg, text.as_bytes())?;
    }
    // undo N or UNDO_CHANGE_NO may have recorded part of the edit already.
    let old = e.base.take().unwrap_or(old);
    if !matches!(w.trim_start_matches('.'), "undo" | "redo" | "vi-cmd-mode") {
        e.remember(old);
    }
    if !matches!(
        w.as_str(),
        "digit-argument" | "neg-argument" | "universal-argument"
    ) && !(w == "vi-digit-or-beginning-of-line" && e.numeric.is_some())
        && e.pending.is_none()
    {
        e.numeric = None;
    }
    e.last = w;
    Ok(true)
}
/// With IGNORE_EOF, the end of file that ends the shell all the same.
pub const EOF_REFUSALS: u32 = 10;

impl Interactive {
    /// Run one interactive shell on the provided terminal; restore cooked modes
    /// before submitting every command so child processes inherit normal input.
    pub fn edit(&mut self, term: &mut impl Terminal) -> io::Result<()> {
        #[cfg(feature = "trace-keys")]
        crate::keytrace::enable();
        let mut pre = String::new();
        let mut initial = String::new();
        let mut memory = Memory::default();
        let mut decoder = Decoder::default();
        let mut query = term.supports_queries();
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
                && pre.is_empty()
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
            if let Some(at) = stacked {
                editor.line.cursor = at.min(editor.line.text.len());
            }
            editor.line.event = number;
            self.shell.editor = Some(crate::Shared::new(editor));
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
                let (mut left, right) = self.shell.prompts(!pre.is_empty(), size.0, &self.fds);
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
                self.shell
                    .editor_hook("zle-line-init", &self.fds, term, &mut paint);
                let mut first_paint = true;
                loop {
                    let editor = self.shell.editor.as_mut().unwrap();
                    editor.terminal_pending = term.pending_input();
                    editor.queued = decoder.queued();
                    let exiting = self.shell.jump == Some(Jump::Exit);
                    let e = self.shell.editor.as_mut().unwrap();
                    e.deferred_paint =
                        !(first_paint && integration.prompt) && typeahead(e, &decoder, exiting);
                    // As zsh's zlecore, the redraw hook follows each executed
                    // key with no keys pushed back, not the line's first
                    // refresh and not after the line is done (X04: a hook
                    // that sets BUFFER must not fill a prompt or block EOF).
                    if !first_paint && decoder.queued() == 0 && e.result == Outcome::Editing {
                        self.shell
                            .editor_hook("zle-line-pre-redraw", &self.fds, term, &mut paint);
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
                    }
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
                self.shell
                    .editor_hook("zle-line-finish", &self.fds, term, &mut paint);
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
            let restore = keys.and(cursor.into_inner().unwrap().finish(&mut self.shell, term));
            // The accepted line may fork; no standby launch thread may remain.
            #[cfg(target_os = "linux")]
            self.shell.finish_standby_launches();
            let e = std::sync::Arc::unwrap_or_clone(self.shell.editor.take().unwrap().0);
            memory = e.memory;
            self.shell.buffer_stack.append(&mut memory.stack);
            run.and(restore)?;
            initial.clear();
            if self.shell.jump == Some(Jump::Exit) {
                break;
            }
            match e.result {
                Outcome::Interrupt => {
                    self.shell.last = 130;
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
                    if let Some(s) = event {
                        term.write(s)?;
                        term.write(b"\r\n")?;
                    } else if integration.output {
                        term.write(b"\x1b]133;C\x1b\\")?;
                        started = true;
                    }
                    Ok(())
                });
            if cwd.as_ref().is_some_and(|path| *path != self.shell.cwd) {
                integration.directory(term, &self.shell.cwd)?;
            }
            if started {
                term.write(b"\x1b]133;D\x1b\\")?;
            }
            match submitted? {
                InputResult::Continue => continue,
                InputResult::Exit => break,
                InputResult::Recall(s) => initial = String::from_utf8_lossy(&s).into_owned(),
                InputResult::Print(s) => {
                    term.write(&s)?;
                    term.write(b"\r\n")?;
                }
                InputResult::Complete => {}
            }
            pre.clear();
            if e.result == Outcome::Eof {
                break;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VaredKind {
    Scalar,
    Array,
    Association,
}

struct VaredEdit<'a> {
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
        self.vared_run(args, fds)
    }

    fn vared_run(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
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
        if !crate::params::identifier(base) {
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
            return Err(Fault::error(format!("read-only variable: {target}")));
        }
        let existing = self.get(base);
        let is_new = existing.is_none();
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
                            let joined = elems
                                .iter()
                                .map(|e| expansion::quote_bytes(e))
                                .collect::<Vec<_>>()
                                .join(&b' ');
                            (VaredKind::Array, joined)
                        }
                        crate::Data::Association(map) => {
                            let mut parts = Vec::with_capacity(map.len() * 2);
                            for (k, v) in map.iter() {
                                parts.push(expansion::quote_bytes(k));
                                parts.push(expansion::quote_bytes(v));
                            }
                            (VaredKind::Association, parts.join(&b' '))
                        }
                    }
                }
            }
        };
        let edit = VaredEdit {
            allow_eof,
            allow_history,
            prompt,
            rprompt,
            init_map,
            vicmd_map,
            init_widget,
            finish_widget,
        };
        let edited = if self.options.contains("interactive")
            && platform::file(fds, 0).is_ok_and(std::io::IsTerminal::is_terminal)
        {
            let mut console = Console::default();
            self.vared_edit(&initial, &edit, fds, &mut console)?
        } else {
            self.vared_read_line(fds)?
        };
        let Some(edited) = edited else {
            return Ok(1);
        };
        match kind {
            VaredKind::Scalar => {
                self.assign(&target, crate::Data::Scalar(edited), false, fds)?;
            }
            VaredKind::Array | VaredKind::Association => {
                let decoded = zeta_parse::decode_source(&edited);
                let mut words = Vec::new();
                for token in zeta_parse::parameter_words(&decoded, "n") {
                    let raw = crate::word::bytes(token, decoded.encoding());
                    words.push(expansion::unquote(&raw, false)?);
                }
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
        let event = self.history.number + 1;
        let mut editor = Editor::new(
            &initial_text,
            "",
            event,
            Memory::default(),
            vi,
            self.options.contains("overstrike"),
        );
        editor.ignore_eof = !edit.allow_eof;
        self.editor = Some(crate::Shared::new(editor));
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
            let mut display = Display::default();
            let mut paint = |term: &mut dyn Terminal, frame: &Redisplay| {
                if let Some(name) = &frame.context {
                    return cursor.lock().unwrap().custom(name, term);
                }
                frame.paint(term, &mut display, &left, &right)
            };
            if let Some(widget) = edit.init_widget.as_deref() {
                if let Err(error) =
                    self.with_refresh(|sh| sh.invoke(widget, &[], fds), term, &mut paint)
                {
                    self.report(error, fds, None);
                }
            } else {
                self.editor_hook("zle-line-init", fds, term, &mut paint);
            }
            let mut first_refresh = true;
            loop {
                let editor = self.editor.as_mut().unwrap();
                editor.terminal_pending = term.pending_input();
                editor.queued = decoder.queued();
                let exiting = self.jump == Some(Jump::Exit);
                let e = self.editor.as_mut().unwrap();
                e.deferred_paint = typeahead(e, &decoder, exiting);
                if !std::mem::take(&mut first_refresh)
                    && decoder.queued() == 0
                    && e.result == Outcome::Editing
                {
                    self.editor_hook("zle-line-pre-redraw", fds, term, &mut paint);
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
            if let Some(widget) = edit.finish_widget.as_deref() {
                if let Err(error) =
                    self.with_refresh(|sh| sh.invoke(widget, &[], fds), term, &mut paint)
                {
                    self.report(error, fds, None);
                }
            } else {
                self.editor_hook("zle-line-finish", fds, term, &mut paint);
            }
            cursor.lock().unwrap().reset(term)?;
            self.transformed(fds, term, |t| display.finish(t))
        })();
        let restore = cursor.into_inner().unwrap().finish(self, term);
        let e = std::sync::Arc::unwrap_or_clone(self.editor.take().unwrap().0);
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
