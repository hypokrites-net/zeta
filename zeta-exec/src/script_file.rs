// Follows zsh Src/init.c (loop and source). Paul Falstad's notice applies.
// See THIRD-PARTY-NOTICES.md.
//! Script files, startup files and sourced files, read command by command as
//! zsh's loop() reads them. An alias, an option or a disabled word that one
//! line sets counts for the next, and a syntax error ends the file after the
//! commands in front of it have run.
use super::*;
use functions::FunctionTree;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};
use zeta_parse::{Event, Options};

/// What zsh reads from a script at a time.
const BLOCK: usize = 8192;

/// The text of a script. The whole file is read ahead, but what lies past the
/// blocks that zsh would hold by now follows later changes to the file.
pub(super) struct ScriptText {
    file: Option<File>,
    /// Where the text starts in the file.
    origin: u64,
    /// Standard input is not read ahead, for commands read it too.
    shared: bool,
    raw: Vec<u8>,
    raw_pos: usize,
    /// How much of `raw` zsh would have read.
    held: usize,
    text: Arc<str>,
    encoding: SourceEncoding,
    /// The text has lost the carriage returns of the file.
    normalized: bool,
    pos: usize,
    /// The line at `counted`, a position up to `pos`.
    line: usize,
    counted: usize,
    pub(super) watch: AliasWatch,
}

impl ScriptText {
    pub(super) fn open(mut file: File) -> io::Result<Self> {
        let raw = zeta_lex::read_bounded(&mut file, zeta_lex::MAX_SOURCE_BYTES)?;
        let regular = platform::is_small_regular_file(&file, u64::MAX);
        Ok(Self {
            file: regular.then_some(file),
            ..Self::new(raw)
        })
    }

    /// Standard input from a regular file, from its position on.
    pub(super) fn standard_input(file: &File) -> io::Result<Self> {
        let mut file = file.try_clone()?;
        let origin = file.stream_position()?;
        Ok(Self {
            origin,
            shared: true,
            ..Self::open(file)?
        })
    }

    /// The position in the file of what comes next.
    pub(super) fn position(&self) -> u64 {
        self.origin + self.raw_pos as u64
    }

    pub(super) fn line(&mut self) -> usize {
        let read = &self.text[self.counted..self.pos];
        self.line += read.matches('\n').count();
        self.counted = self.pos;
        self.line
    }

    pub(super) fn encoding(&self) -> SourceEncoding {
        self.encoding
    }

    /// The text of the next events, or None at the end of the file.
    pub(super) fn upcoming(&mut self) -> Option<Upcoming> {
        if self.rest().is_empty() && !self.follow(0) {
            return None;
        }
        Some(Upcoming(self.text.clone(), self.pos))
    }

    pub(super) fn new(raw: Vec<u8>) -> Self {
        let mut script = Self {
            file: None,
            origin: 0,
            shared: false,
            raw,
            raw_pos: 0,
            held: 0,
            text: Arc::default(),
            encoding: SourceEncoding::Utf8,
            normalized: false,
            pos: 0,
            line: 1,
            counted: 0,
            watch: AliasWatch::default(),
        };
        script.decode();
        script
    }

    /// Decode the bytes from the current position on.
    fn decode(&mut self) {
        self.line();
        let raw = self.raw[self.raw_pos..].to_vec();
        let length = raw.len();
        let bytes = zeta_lex::normalize_script(raw);
        self.normalized = bytes.len() != length;
        let decoded = zeta_parse::decode_source(&bytes);
        self.encoding = decoded.encoding();
        self.text = Arc::from(&*decoded);
        self.pos = 0;
        self.counted = 0;
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.raw
    }

    pub(super) fn decoded(&self) -> zeta_parse::DecodedSource<'_> {
        zeta_parse::DecodedSource::new(&self.text, self.encoding)
    }

    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    /// The bytes in the file of the first `end` bytes of the rest.
    fn raw_len(&self, end: usize) -> usize {
        let raw = &self.raw[self.raw_pos..];
        let part = &self.rest()[..end];
        if self.pos + end == self.text.len() {
            raw.len()
        } else if self.normalized {
            // Only whole lines end before the end of the text.
            raw.split_inclusive(|&b| b == b'\n')
                .take(part.matches('\n').count())
                .map(<[u8]>::len)
                .sum()
        } else {
            match self.encoding {
                SourceEncoding::Utf8 => end,
                SourceEncoding::SingleByte => part.chars().count(),
            }
        }
    }

    pub(super) fn advance(&mut self, end: usize) {
        self.raw_pos += self.raw_len(end);
        self.pos += end;
    }

    /// Read the blocks that hold the first `end` bytes of the rest. Tells
    /// whether the file has changed there, which replaces the rest.
    pub(super) fn follow(&mut self, end: usize) -> bool {
        if self.shared {
            self.held = self.raw_pos;
        }
        let wanted = self.raw_pos + self.raw_len(end);
        // The end of the text is no end of the file before zsh has met it.
        let open = self.pos + end == self.text.len() && !self.rest()[..end].ends_with('\n');
        while self.held < wanted || open {
            let Some(file) = &mut self.file else {
                return false;
            };
            let size = if self.shared && !open {
                wanted - self.held
            } else {
                BLOCK
            };
            let known = &self.raw[self.held..self.raw.len().min(self.held + size)];
            let mut block = Vec::with_capacity(size);
            let read = file
                .seek(SeekFrom::Start(self.origin + self.held as u64))
                .and_then(|_| file.take(size as u64).read_to_end(&mut block));
            if read.is_err() {
                // The text that was read at the start is as good as any.
                self.file = None;
                return false;
            }
            if block != known {
                self.raw.truncate(self.held);
                self.held += block.len();
                self.raw.append(&mut block);
                let limit = zeta_lex::MAX_SOURCE_BYTES;
                if file.take(limit).read_to_end(&mut self.raw).is_err() {
                    self.file = None;
                }
                self.decode();
                return true;
            }
            self.held += block.len();
            if block.is_empty() {
                break;
            }
        }
        false
    }
}

/// A text and where the next event starts in it.
pub(super) struct Upcoming(Arc<str>, usize);

impl std::ops::Deref for Upcoming {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0[self.1..]
    }
}

/// How a file ended.
#[derive(Default)]
pub(super) struct FileEnd {
    /// By a syntax error, which has been reported.
    pub failed: bool,
    /// The file held at least one command.
    pub executed: bool,
}

/// The text of one event, with the aliases in it expanded.
pub(super) struct Reading<'a> {
    options: Options,
    parsed: Option<zeta_parse::Result<Event<'a>>>,
    /// The expanded text and the end of its source.
    expanded: Option<(EventSource<String>, usize)>,
}

impl<'a> Reading<'a> {
    /// The commands, the text they refer to and where their source ends.
    pub(super) fn event<'e>(
        &'e mut self,
        source: &'e str,
    ) -> (zeta_parse::Result<Script<'e>>, &'e str, usize)
    where
        'a: 'e,
    {
        if let Some((text, end)) = &self.expanded {
            return (zeta_parse::parse_with(text, self.options), &text.0, *end);
        }
        match self.parsed.take().expect("an event is parsed once") {
            Ok(event) => (Ok(event.script), &source[..event.end], event.end),
            Err(error) => {
                let end = consumed(source, &error);
                (Err(error), source, end)
            }
        }
    }
}

/// How far zsh has read a text when it reports an error in it.
fn consumed(text: &str, error: &zeta_parse::Error) -> usize {
    if incomplete_syntax(text, error) {
        text.len()
    } else {
        recovery_end(text, error)
    }
}

pub(super) struct EventSource<T>(pub T, pub SourceEncoding);

impl<T: AsRef<str>> ParseSource for EventSource<T> {
    fn source(&self) -> (&str, SourceEncoding) {
        (self.0.as_ref(), self.1)
    }
}

pub(super) fn incomplete_syntax(source: &str, error: &zeta_parse::Error) -> bool {
    !error.newline
        && (error.offset >= source.trim_end().len()
            || error.message.starts_with("unmatched")
            || error.message.starts_with("closing"))
}

/// Where reading goes on after an error: at the next line.
pub(super) fn recovery_end(text: &str, error: &zeta_parse::Error) -> usize {
    if error.newline {
        return error.offset;
    }
    text[error.offset..]
        .find('\n')
        .map_or(text.len(), |n| error.offset + n + 1)
}

/// The aliases that counted for the last event, and the bytes they start with.
/// It shares the tables, so a change to one of them shows as another table.
pub(super) struct AliasWatch {
    aliases: SharedMap<Vec<u8>, Vec<u8>>,
    global: SharedMap<Vec<u8>, Vec<u8>>,
    suffix: SharedMap<Vec<u8>, Vec<u8>>,
    first: [bool; 256],
}

impl Default for AliasWatch {
    fn default() -> Self {
        Self {
            aliases: Default::default(),
            global: Default::default(),
            suffix: Default::default(),
            first: [false; 256],
        }
    }
}

impl AliasWatch {
    fn follow(&mut self, shell: &Runtime) {
        if Arc::ptr_eq(&self.aliases.0, &shell.aliases.0)
            && Arc::ptr_eq(&self.global.0, &shell.global_aliases.0)
            && Arc::ptr_eq(&self.suffix.0, &shell.suffix_aliases.0)
        {
            return;
        }
        self.aliases = shell.aliases.clone();
        self.global = shell.global_aliases.clone();
        self.suffix = shell.suffix_aliases.clone();
        self.first = [false; 256];
        for name in self.aliases.keys().chain(self.global.keys()) {
            if let Some(&byte) = name.first() {
                self.first[usize::from(byte)] = true;
            }
        }
    }

    fn finds(&self, text: &str, encoding: SourceEncoding) -> bool {
        if self.suffix.is_empty() && self.aliases.is_empty() && self.global.is_empty() {
            return false;
        }
        text.split(|c: char| {
            c.is_ascii_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>' | '`')
        })
        .filter(|word| !word.is_empty())
        .any(|word| {
            // Only ASCII is the same byte in every encoding.
            let byte = word.as_bytes()[0];
            let candidate = !byte.is_ascii() || self.first[usize::from(byte)];
            if !candidate && self.suffix.is_empty() {
                return false;
            }
            let key = word::bytes(word, encoding);
            candidate && (self.aliases.contains_key(&key) || self.global.contains_key(&key))
                || key
                    .iter()
                    .rposition(|&b| b == b'.')
                    .is_some_and(|dot| self.suffix.contains_key(&key[dot + 1..]))
        })
    }
}

impl Shell<'_> {
    /// The standalone parse failed after the outer parser accepted the word.
    /// Report the inner error here, then let word expansion fail in its caller.
    pub(super) fn command_substitution_error(
        &self,
        error: zeta_parse::Error,
        source: &zeta_parse::DecodedSource<'_>,
        name: &str,
        fds: &Descriptors,
        line: usize,
    ) -> Result<i32> {
        let report = error.report(name, source, (!self.reads_stdin()).then_some(line), false);
        writeln!(platform::file(fds, 2)?, "{report}")?;
        Err(Fault::ends_list("parse error in command substitution"))
    }

    /// Parse the first event of `source` with the options and aliases that
    /// count now.
    pub(super) fn read_event<'s>(
        &self,
        source: &'s str,
        encoding: SourceEncoding,
        line: usize,
        watch: &mut AliasWatch,
    ) -> Result<Reading<'s>> {
        let options = self.parser_options();
        let parsed =
            session::parse_file_input(|| zeta_parse::parse_event(source, encoding, options));
        let end = match &parsed {
            Ok(event) => event.end,
            Err(error) => consumed(source, error),
        };
        let expanded = if self.mentions_alias(&source[..end], encoding, watch) {
            self.expand_event(source, encoding, options, line)?
        } else {
            None
        };
        Ok(Reading {
            options,
            parsed: expanded.is_none().then_some(parsed),
            expanded: expanded.map(|(text, end)| (EventSource(text, encoding), end)),
        })
    }

    /// Whether a word of `text` could be an alias. Words in quotes count too.
    fn mentions_alias(&self, text: &str, encoding: SourceEncoding, watch: &mut AliasWatch) -> bool {
        if self.no_alias || !self.options.contains_id(opt!("aliases")) {
            return false;
        }
        watch.follow(self);
        if text.contains("\\\n") {
            watch.finds(&text.replace("\\\n", ""), encoding)
        } else {
            watch.finds(text, encoding)
        }
    }

    /// VERBOSE shows the lines that a non-interactive shell reads.
    pub(super) fn show_input(&self, text: &str, encoding: SourceEncoding, fds: &Descriptors) {
        if self.options.contains_id(opt!("verbose"))
            && let Ok(mut err) = platform::file(fds, 2)
        {
            let _ = err.write_all(&word::bytes(text, encoding));
        }
    }

    /// Read and run `text` to its end. `tree` holds the commands of the whole
    /// text without any alias, to spare parsing it again.
    pub(super) fn run_file(
        &mut self,
        text: &mut ScriptText,
        tree: Option<&FunctionTree>,
        label: &str,
        fds: &mut Descriptors,
    ) -> io::Result<FileEnd> {
        let mut end = FileEnd::default();
        if let Some(tree) = tree {
            let options = self.parser_options();
            let source = tree.borrow_owner();
            let revision = self.fd_revision;
            let run = self.in_script(
                tree.borrow_dependent(),
                source,
                label,
                fds,
                Some(1),
                options,
                |shell, fds| Ok(shell.run_parsed(text, options, label, fds, &mut end)),
            );
            self.update_descriptors(revision, fds);
            match run {
                Ok(result) => result?,
                Err(error) => self.last = self.report_at(error, fds, 1),
            }
        }
        let top = self.eval_context.last().is_some_and(|c| c == "toplevel");
        while !end.failed
            && self.jump.is_none()
            && self.run_next_event(text, label, fds, &mut end)?
        {
            if top && end.executed && self.options.contains_id(opt!("singlecommand")) {
                break;
            }
        }
        Ok(end)
    }

    /// Run the commands of a parsed file as long as they are what the shell
    /// would read there now.
    fn run_parsed(
        &mut self,
        text: &mut ScriptText,
        options: Options,
        label: &str,
        fds: &mut Descriptors,
        end: &mut FileEnd,
    ) -> io::Result<()> {
        let script = self.script;
        let list = &script.list;
        let source = self.source;
        let start = |i: usize| list[i].source.as_ptr() as usize - source.as_ptr() as usize;
        let mut first = 0;
        while first < list.len() {
            let mut next = first + 1;
            let mut stop = start(first) + list[first].source.len();
            let mut documents = !list[first].pending_documents.is_empty();
            while next < list.len() && !ends_line(&source[stop..start(next)]) {
                stop = start(next) + list[next].source.len();
                documents |= !list[next].pending_documents.is_empty();
                next += 1;
            }
            let limit = if next < list.len() {
                start(next)
            } else {
                source.len()
            };
            let gap = &source[stop..limit];
            // The bodies of here-documents belong to the event.
            let newline = if documents {
                gap.rfind('\n').filter(|_| next < list.len())
            } else {
                gap.find('\n')
            };
            stop = newline.map_or(limit, |n| stop + n + 1);

            let length = stop - text.pos;
            if self.parser_options() != options || text.follow(length) {
                return Ok(());
            }
            let event = &source[text.pos..stop];
            if self.mentions_alias(event, text.encoding, &mut text.watch) {
                if !self.run_next_event(text, label, fds, end)? {
                    return Ok(());
                }
                while first < list.len() && start(first) < text.pos {
                    first += 1;
                }
                // An alias can make an event longer than its text looks.
                if first > 0 && start(first - 1) + list[first - 1].source.len() > text.pos {
                    return Ok(());
                }
            } else {
                self.show_input(event, text.encoding, fds);
                text.advance(length);
                end.executed = true;
                self.list_in_place(&list[first..next], fds);
                self.job_warning_delay = self.job_warning_delay.saturating_sub(1);
                first = next;
            }
            if self.jump.is_some() || end.failed {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Run the next event. Returns false at the end of the text.
    fn run_next_event(
        &mut self,
        text: &mut ScriptText,
        label: &str,
        fds: &mut Descriptors,
        end: &mut FileEnd,
    ) -> io::Result<bool> {
        loop {
            let Some(upcoming) = text.upcoming() else {
                return Ok(false);
            };
            let source: &str = &upcoming;
            let (encoding, line) = (text.encoding, text.line());
            let mut reading = match self.read_event(source, encoding, line, &mut text.watch) {
                Ok(reading) => reading,
                Err(error) => {
                    self.last = self.report_at(error, fds, line);
                    end.failed = true;
                    return Ok(true);
                }
            };
            let options = reading.options;
            let (parsed, input, length) = reading.event(source);
            if text.follow(length) {
                continue;
            }
            self.show_input(&source[..length], encoding, fds);
            text.advance(length);
            match parsed {
                Err(error) => {
                    let report = error.report(label, input, Some(line), true);
                    if let Ok(mut err) = platform::file(fds, 2) {
                        let _ = writeln!(err, "{report}");
                    }
                    end.failed = true;
                }
                Ok(script) if script.list.is_empty() => {}
                Ok(script) => {
                    end.executed = true;
                    let revision = self.fd_revision;
                    if self.eval_context.as_slice() == ["toplevel"] {
                        self.preexec(b"", &script, encoding, fds);
                        self.update_descriptors(revision, fds);
                        if self.exits() {
                            return Ok(true);
                        }
                    }
                    let input = EventSource(input, encoding);
                    if let Err(error) = self.evaluate_script_in_place(
                        &script,
                        &input,
                        label,
                        fds,
                        Some(line),
                        options,
                    ) {
                        self.last = self.report_at(error, fds, line);
                    }
                    self.job_warning_delay = self.job_warning_delay.saturating_sub(1);
                    self.update_descriptors(revision, fds);
                }
            }
            return Ok(true);
        }
    }
}

/// Whether a line ends between two commands.
fn ends_line(gap: &str) -> bool {
    match gap.find('\n') {
        Some(_) if gap.contains(['\\', '#']) => {
            gap.contains('#') || gap.replace("\\\n", "").contains('\n')
        }
        newline => newline.is_some(),
    }
}
