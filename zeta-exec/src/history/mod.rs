//! Shell history, following zsh Src/hist.c. Paul Falstad's notice applies (THIRD-PARTY-NOTICES.md).
mod expand;
mod file;
mod ring;
pub use expand::{Action, Expansion};
pub use file::WriteMode;
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub number: usize,
    pub command: Vec<u8>,
    pub start: u64,
    pub elapsed: u64,
    injected_words: Option<Vec<Range<usize>>>,
    pub(crate) imported: bool,
    pub(crate) foreign: bool,
    written: bool,
    /// It goes when the next line comes.
    temporary: bool,
    /// The hook zshaddhistory keeps it out of the file.
    unsaved: bool,
}

/// How a typed line is kept, as the hook zshaddhistory chooses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// In the list and in the file.
    Saved,
    /// In the list alone.
    Unsaved,
    /// In the list until the next line comes.
    Briefly,
}

/// Where an event comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A line that runs.
    Typed,
    /// A typed line without a command to run: it has an error, is a comment or
    /// was taken back. It stays as it was typed, whatever it seems to be.
    Idle,
    /// `print -s`
    Injected,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub size: usize,
    pub save: usize,
    pub file: Option<PathBuf>,
    pub extended: bool,
    pub append: bool,
    pub incremental: bool,
    pub share: bool,
    pub lex_words: bool,
    pub subst_pattern: bool,
    pub ignore_dups: bool,
    pub ignore_all_dups: bool,
    pub ignore_space: bool,
    pub reduce_blanks: bool,
    pub no_store: bool,
    pub expire_dups_first: bool,
    pub find_no_dups: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            size: 30,
            save: 0,
            file: None,
            extended: false,
            append: true,
            incremental: false,
            share: false,
            lex_words: false,
            subst_pattern: false,
            ignore_dups: false,
            ignore_all_dups: false,
            ignore_space: false,
            reduce_blanks: false,
            no_store: false,
            expire_dups_first: false,
            find_no_dups: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Direction {
    Backward,
    Forward,
}

#[derive(Default, Clone)]
pub struct History {
    pub settings: Settings,
    save_no_dups: bool,
    no_functions: bool,
    rewrite_in_place: bool,
    /// CSH_JUNKIE_HISTORY: `!:1` is always about the previous event.
    junkie: bool,
    /// HIST_BEEP: a motion that finds only copies of the line fails.
    pub(crate) beep: bool,
    /// HIST_IGNORE_ALL_DUPS as of the last line typed. Until the next one the
    /// events read from a file stay, repeated or not (Src/hist.c, hend).
    pub(super) single: bool,
    /// HIST_FCNTL_LOCK
    fcntl_lock: bool,
    entries: std::sync::Arc<Vec<Entry>>,
    pub(crate) number: usize,
    pub(crate) substitution: Option<(Vec<u8>, Vec<u8>)>,
    // Whether the last :s was :S, so :& repeats it as a pattern (zsh hsubpatopt).
    pub(crate) substitution_pattern: bool,
    // The last observed tail identifies our position after a sibling rewrites a shared file.
    tails: HashMap<PathBuf, file::Cursor>,
    /// Files whose events could not be read: no new file takes their place.
    unread: HashSet<PathBuf>,
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl History {
    /// Refresh the history filters and rewrite policy from canonical option names.
    pub fn configure_save_options(&mut self, enabled: impl Fn(&str) -> bool) {
        self.save_no_dups = enabled("histsavenodups");
        self.no_functions = enabled("histnofunctions");
        self.rewrite_in_place = !enabled("histsavebycopy");
        self.junkie = enabled("cshjunkiehistory");
        self.beep = enabled("histbeep");
        self.fcntl_lock = enabled("histfcntllock");
    }

    // A spawned subshell inherits the history list, including event numbers
    // and word boundaries. Replaying print -s would tokenize each event and
    // truncate the list using the worker's initial HISTSIZE.
    pub(crate) fn encode_entries(&self) -> std::io::Result<Vec<u8>> {
        self.encode_selected(self.entries.iter())
    }

    fn encode_selected<'a>(
        &self,
        entries: impl Iterator<Item = &'a Entry>,
    ) -> std::io::Result<Vec<u8>> {
        let mut out = (self.number as u64).to_le_bytes().to_vec();
        for e in entries {
            out.extend((e.number as u64).to_le_bytes());
            out.extend(e.start.to_le_bytes());
            out.extend(e.elapsed.to_le_bytes());
            out.push(
                u8::from(e.imported)
                    | (u8::from(e.foreign) << 1)
                    | (u8::from(e.written) << 2)
                    | (u8::from(e.temporary) << 3)
                    | (u8::from(e.injected_words.is_some()) << 4)
                    | (u8::from(e.unsaved) << 5),
            );
            super::jobs::write_field(&mut out, &e.command)?;
            if let Some(words) = &e.injected_words {
                out.extend((words.len() as u64).to_le_bytes());
                for range in words {
                    out.extend((range.start as u64).to_le_bytes());
                    out.extend((range.end as u64).to_le_bytes());
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn restore_entries(&mut self, mut bytes: &[u8]) -> std::io::Result<()> {
        use std::io::{self, Read};
        fn read_time(bytes: &mut &[u8]) -> io::Result<u64> {
            let mut raw = [0; 8];
            bytes.read_exact(&mut raw)?;
            Ok(u64::from_le_bytes(raw))
        }
        fn index(bytes: &mut &[u8]) -> io::Result<usize> {
            usize::try_from(read_time(bytes)?).map_err(io::Error::other)
        }
        let last = index(&mut bytes)?;
        let mut entries = Vec::new();
        while !bytes.is_empty() {
            let number = index(&mut bytes)?;
            let start = read_time(&mut bytes)?;
            let elapsed = read_time(&mut bytes)?;
            let mut flags = [0];
            bytes.read_exact(&mut flags)?;
            let flags = flags[0];
            let command = super::jobs::read_field(&mut bytes)?.to_vec();
            let injected_words = if flags & 16 != 0 {
                let mut words = Vec::new();
                for _ in 0..index(&mut bytes)? {
                    let range = index(&mut bytes)?..index(&mut bytes)?;
                    if command.get(range.clone()).is_none() {
                        return Err(io::Error::other("invalid worker history word boundary"));
                    }
                    words.push(range);
                }
                Some(words)
            } else {
                None
            };
            entries.push(Entry {
                number,
                command,
                start,
                elapsed,
                injected_words,
                imported: flags & 1 != 0,
                foreign: flags & 2 != 0,
                written: flags & 4 != 0,
                temporary: flags & 8 != 0,
                unsaved: flags & 32 != 0,
            });
        }
        self.entries = entries.into();
        self.number = last;
        Ok(())
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn delta(&self, base: &Self) -> std::io::Result<Vec<u8>> {
        if self.number == base.number && std::sync::Arc::ptr_eq(&self.entries, &base.entries) {
            return Ok(Vec::new());
        }
        let mut removed = Vec::new();
        let mut changed = Vec::new();
        let mut old = base.entries.iter().peekable();
        for entry in self.entries.iter() {
            while let Some(e) = old.next_if(|e| e.number < entry.number) {
                removed.extend((e.number as u64).to_le_bytes());
            }
            if old.next_if(|e| e.number == entry.number) != Some(entry) {
                changed.push(entry);
            }
        }
        for entry in old {
            removed.extend((entry.number as u64).to_le_bytes());
        }
        let mut out = Vec::new();
        super::jobs::write_field(&mut out, &removed)?;
        out.extend(self.encode_selected(changed.into_iter())?);
        Ok(out)
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn apply_delta(&mut self, mut bytes: &[u8]) -> std::io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let removed = super::jobs::read_field(&mut bytes)?;
        let (numbers, tail) = removed.as_chunks::<8>();
        if !tail.is_empty() {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut changed = Self::default();
        changed.restore_entries(bytes)?;
        self.number = changed.number;
        let entries = std::sync::Arc::make_mut(&mut self.entries);
        if !numbers.is_empty() {
            let mut removed = numbers.iter().map(|n| u64::from_le_bytes(*n)).peekable();
            entries.retain(|e| removed.next_if_eq(&(e.number as u64)).is_none());
        }
        for entry in std::sync::Arc::unwrap_or_clone(changed.entries) {
            match entries.binary_search_by_key(&entry.number, |e| e.number) {
                Ok(i) => entries[i] = entry,
                Err(i) => entries.insert(i, entry),
            }
        }
        Ok(())
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    pub fn get(&self, number: usize) -> Option<&Entry> {
        self.entries
            .binary_search_by_key(&number, |e| e.number)
            .ok()
            .map(|i| &self.entries[i])
    }

    /// Find a substring strictly before/after the cursor. None starts at the end/beginning.
    pub fn search<'a>(
        &'a self,
        cursor: Option<usize>,
        needle: &[u8],
        direction: Direction,
    ) -> Option<&'a Entry> {
        let mut seen = HashSet::new();
        let mut adjacent = None;
        let mut visit = |e: &&'a Entry| {
            let text = e.command.as_slice();
            let distinct = if self.settings.find_no_dups {
                seen.insert(text)
            } else {
                adjacent.replace(text) != Some(text)
            };
            distinct
                && cursor.is_none_or(|n| match direction {
                    Direction::Forward => e.number > n,
                    Direction::Backward => e.number < n,
                })
                && (needle.is_empty() || e.command.windows(needle.len()).any(|s| s == needle))
        };
        match direction {
            Direction::Forward => self.entries.iter().find(&mut visit),
            Direction::Backward => self.entries.iter().rev().find(&mut visit),
        }
    }

    /// Accept a complete input event (without its terminating newline).
    pub fn record(&mut self, command: &[u8], start: u64) -> Option<usize> {
        self.record_as(command, start, Origin::Typed, Keep::Saved)
    }
    pub(crate) fn record_as(
        &mut self,
        command: &[u8],
        start: u64,
        origin: Origin,
        keep: Keep,
    ) -> Option<usize> {
        if command.trim_ascii().is_empty() {
            self.pass(command);
            return None;
        }
        self.follow_option();
        let temporary = keep == Keep::Briefly
            || self.settings.ignore_space && command.starts_with(b" ")
            || origin == Origin::Typed
                && (self.no_functions && defines_function(command)
                    || self.settings.no_store && history_builtin(command));
        let keep = if temporary { Keep::Briefly } else { keep };
        self.insert(command, start, origin, keep)
    }
    /// A line came that is not kept. Only one that begins with a space takes
    /// a temporary event away (Src/hist.c, hend).
    pub(crate) fn pass(&mut self, line: &[u8]) {
        self.follow_option();
        if line.starts_with(b" ") {
            self.discard_temporary();
        }
    }
    pub fn inject(&mut self, command: &[u8]) -> Option<usize> {
        self.insert(command, now(), Origin::Injected, Keep::Saved)
    }

    pub(crate) fn inject_words(&mut self, args: &[Vec<u8>]) -> Option<usize> {
        let number = self.inject(&args.join(&b' '))?;
        let mut pos = 0;
        if let Some(e) = std::sync::Arc::make_mut(&mut self.entries).last_mut() {
            e.injected_words = Some(
                args.iter()
                    .map(|s| {
                        let start = pos;
                        pos += s.len() + 1;
                        start..pos - 1
                    })
                    .collect(),
            );
        }
        Some(number)
    }
    /// `$historywords`: the words of every event but the newest, latest word
    /// first. An event read from a file splits at blanks unless `lex` is set.
    pub(crate) fn word_list(&self, lex: bool) -> Vec<Vec<u8>> {
        let mut list = Vec::new();
        for event in self.entries.iter().rev() {
            if event.number == self.number {
                continue;
            }
            let line = &event.command;
            if event.imported && !lex {
                let words = line.split(u8::is_ascii_whitespace);
                list.extend(words.rev().filter(|w| !w.is_empty()).map(<[u8]>::to_vec));
                continue;
            }
            let ranges = match &event.injected_words {
                Some(ranges) => ranges.clone(),
                None => words(line),
            };
            list.extend(ranges.into_iter().rev().map(|r| line[r].to_vec()));
        }
        list
    }
    /// Words in the last matching events, excluding the input being edited.
    pub(crate) fn completion_words(&self, count: usize) -> Vec<Vec<u8>> {
        self.entries
            .iter()
            .rev()
            .filter(|event| !event.foreign && !event.temporary)
            .take(if count == 0 { usize::MAX } else { count })
            .flat_map(|event| {
                event
                    .injected_words
                    .clone()
                    .unwrap_or_else(|| words(&event.command))
                    .into_iter()
                    .rev()
                    .map(|range| event.command[range].to_vec())
            })
            .collect()
    }
    fn discard_temporary(&mut self) {
        if self.entries.last().is_some_and(|e| e.temporary) {
            self.discard_last();
        }
    }
    fn insert(&mut self, command: &[u8], start: u64, origin: Origin, keep: Keep) -> Option<usize> {
        self.discard_temporary();
        let temporary = keep == Keep::Briefly;
        let injected = origin == Origin::Injected;
        let command = if self.settings.reduce_blanks && origin == Origin::Typed {
            let mut reduced = reduce_blanks(command);
            if self.settings.ignore_space {
                let leading = command.iter().take_while(|&&b| b == b' ').count();
                reduced.splice(..0, command[..leading].iter().copied());
            }
            reduced
        } else {
            command.to_vec()
        };
        let text = comparable(&command);
        // `print -s` keeps a repeated line, and so does the hook's status 2.
        let duplicate = keep == Keep::Saved
            && !injected
            && (self.settings.ignore_dups || self.settings.ignore_all_dups)
            && self
                .entries
                .last()
                .is_some_and(|e| comparable(&e.command) == text);
        let written = duplicate && self.entries.last().unwrap().written;
        if duplicate {
            self.discard_last();
        }
        // As in zsh the old event goes before the new one drops its repeats.
        self.shrink(self.settings.size.max(1) - 1);
        if self.settings.ignore_all_dups && !temporary && !injected {
            std::sync::Arc::make_mut(&mut self.entries).retain(|e| comparable(&e.command) != text);
        }
        self.number += 1;
        std::sync::Arc::make_mut(&mut self.entries).push(Entry {
            number: self.number,
            command,
            start,
            elapsed: 0,
            injected_words: None,
            written,
            imported: false,
            foreign: false,
            temporary,
            unsaved: keep == Keep::Unsaved,
        });
        self.resize();
        Some(self.number)
    }
    fn discard_last(&mut self) {
        if let Some(entry) = std::sync::Arc::make_mut(&mut self.entries).pop() {
            self.number = entry.number - 1;
        }
    }
    pub fn finish(&mut self, number: usize, end: u64) {
        if let Some(e) = std::sync::Arc::make_mut(&mut self.entries)
            .iter_mut()
            .rev()
            .find(|e| e.number == number)
        {
            e.elapsed = end.saturating_sub(e.start);
        }
    }
    pub fn resize(&mut self) {
        self.shrink(self.settings.size);
    }
    /// Remove old events until no more than `size` are left.
    fn shrink(&mut self, size: usize) {
        let excess = self.entries.len().saturating_sub(size);
        if excess == 0 {
            return;
        }
        let entries = std::sync::Arc::make_mut(&mut self.entries);
        if self.settings.expire_dups_first {
            let old = std::mem::take(entries);
            let mut ring = ring::Ring::new(old, self.number, &self.settings, false);
            for _ in 0..excess {
                ring.expire();
            }
            *entries = ring.finish();
        } else {
            entries.drain(..excess);
        }
    }
    /// A line was typed: from now on the option counts.
    fn follow_option(&mut self) {
        let single = self.settings.ignore_all_dups;
        if std::mem::replace(&mut self.single, single) != single && single {
            self.deduplicate();
        }
    }
    fn deduplicate(&mut self) {
        let mut seen = HashSet::new();
        std::sync::Arc::make_mut(&mut self.entries).reverse();
        std::sync::Arc::make_mut(&mut self.entries).retain(|e| seen.insert(comparable(&e.command)));
        std::sync::Arc::make_mut(&mut self.entries).reverse();
    }
}

#[cfg(test)]
thread_local! {
    /// How many lines were made comparable: the work of finding repeats.
    static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The text by which two events are the same (Src/hashtable.c, histstrcmp):
/// blanks at the start do not count, and one blank is as good as several.
fn comparable(line: &[u8]) -> Vec<u8> {
    #[cfg(test)]
    COMPARED.with(|count| count.set(count.get() + 1));
    let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\n');
    let start = line.iter().position(|b| !blank(b)).unwrap_or(line.len());
    let mut text = line[start..].to_vec();
    for byte in text.iter_mut().filter(|b| blank(b)) {
        *byte = b' ';
    }
    text.dedup_by(|a, b| *a == b' ' && *b == b' ');
    text
}

fn defines_function(command: &[u8]) -> bool {
    zeta_parse::parse(&zeta_parse::decode_source(command)).is_ok_and(|script| {
        script.list.iter().any(|item| {
            std::iter::once(&item.first)
                .chain(item.rest.iter().map(|(_, pipeline)| pipeline))
                .flat_map(|pipeline| &pipeline.commands)
                .any(|cmd| matches!(&cmd.form, zeta_parse::ast::Form::Function { names, .. } if !names.is_empty()))
        })
    })
}

fn history_builtin(command: &[u8]) -> bool {
    let mut args = command
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty());
    let mut first = args.next();
    if first == Some(b"builtin") {
        first = args.next();
    }
    matches!(first, Some(b"history" | b"r"))
        || first == Some(b"fc")
            && args
                .next()
                .is_some_and(|a| a.starts_with(b"-") && a.contains(&b'l'))
}

/// The line as HIST_ALLOW_CLOBBER keeps it: every `>` and `>>` becomes `>|`
/// and `>>|`, so the event overwrites files under NO_CLOBBER when it is
/// recalled (Src/lex.c, gettok).
pub(crate) fn allow_clobber(line: &[u8]) -> Vec<u8> {
    match std::str::from_utf8(line) {
        Ok(text) => clobber_text(text, 0).into_bytes(),
        Err(_) => line.to_vec(),
    }
}
fn clobber_text(text: &str, depth: usize) -> String {
    let mut out = String::with_capacity(text.len() + 1);
    let mut from = 0;
    let mut condition = false;
    for range in words(text.as_bytes()) {
        out.push_str(&text[from..range.start]);
        let word = &text[range.clone()];
        from = range.end;
        match word {
            "[[" => condition = true,
            "]]" => condition = false,
            _ => {}
        }
        let operator = word.trim_start_matches(|c: char| c.is_ascii_digit());
        if operator == ">>" || operator == ">" && !condition {
            out.push_str(word);
            out.push('|');
        } else {
            clobber_substitutions(word, depth, &mut out);
        }
    }
    out.push_str(&text[from..]);
    out
}
/// Copy a word. Commands inside `$(...)`, `<(...)`, `>(...)` and `=(...)`
/// are read, and kept, like the line itself.
fn clobber_substitutions(word: &str, depth: usize, out: &mut String) {
    let mut starts = Vec::new();
    if ["<(", ">(", "=("].iter().any(|open| word.starts_with(open)) {
        starts.push(2);
    }
    starts.extend(zeta_lex::substitution_starts(word));
    let mut from = 0;
    for start in starts {
        if start < from || depth >= 16 || word[start..].starts_with('(') {
            continue;
        }
        let Ok(length) =
            zeta_parse::command_sub_end(&word[start..], zeta_lex::SourceEncoding::Utf8)
        else {
            break;
        };
        let end = start + length.saturating_sub(1);
        out.push_str(&word[from..start]);
        out.push_str(&clobber_text(&word[start..end], depth + 1));
        from = end;
    }
    out.push_str(&word[from..]);
}
// Word references keep quote and escape spelling, including nested substitutions.
fn words(line: &[u8]) -> Vec<Range<usize>> {
    zeta_parse::history_tokens(&zeta_parse::decode_source(line), false).words
}

fn reduce_blanks(line: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut end = 0;
    let mut tokens = zeta_parse::history_tokens(&zeta_parse::decode_source(line), false);
    tokens.words.extend(tokens.literal);
    tokens.words.sort_by_key(|r| r.start);
    for range in tokens.words {
        let gap = &line[end..range.start];
        if gap.contains(&b'\n') {
            out.extend_from_slice(gap);
        } else if !out.is_empty() && !gap.is_empty() {
            out.push(b' ');
        }
        end = range.end;
        out.extend_from_slice(&line[range]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_keep_event_numbers_and_quoted_blanks() {
        let mut h = History::default();
        h.settings.reduce_blanks = true;
        h.settings.ignore_dups = true;
        h.record(b" echo  'a  b'   c", 1);
        h.record(b"echo 'a  b' c", 2);
        assert_eq!(h.entries.len(), 1);
        assert_eq!((h.entries[0].number, h.entries[0].start), (1, 2));
        assert_eq!(h.entries[0].command, b"echo 'a  b' c");
        h.settings.ignore_space = true;
        h.record(b" private", 3);
        assert!(h.get(2).unwrap().temporary);
        assert_eq!(h.get(2).unwrap().command, b" private");
        h.settings.no_store = true;
        h.record(b"fc -ln", 4);
        assert!(h.get(2).unwrap().temporary);
        h.record(b"other", 5);
        h.settings.ignore_all_dups = true;
        h.record(b"echo 'a  b' c", 6);
        assert!(h.get(1).is_none());
        assert_eq!(h.get(3).unwrap().start, 6);
    }
    #[test]
    fn word_list_skips_the_newest_event_and_splits_imported_lines_at_blanks() {
        let mut history = History::default();
        history.record(b"a 'b  c';d", 1);
        history.inject_words(&[b"one word".to_vec(), b"two".to_vec()]);
        history.record(b"x\n 'y  z'", 2);
        std::sync::Arc::make_mut(&mut history.entries)[2].imported = true;
        history.record(b"newest", 3);
        let list = |lex| {
            history
                .word_list(lex)
                .into_iter()
                .map(|w| String::from_utf8(w).unwrap())
                .collect::<Vec<_>>()
        };
        let older = ["two", "one word", "d", ";", "'b  c'", "a"];
        assert_eq!(list(false), [&["z'", "'y", "x"][..], &older].concat());
        assert_eq!(list(true)[0], "'y  z'");
        assert_eq!(list(true)[list(true).len() - 6..], older);
    }

    #[test]
    fn expiration_and_bidirectional_search() {
        let mut h = History::default();
        h.settings.size = 4;
        // More than SAVEHIST other events before the repeated one save it.
        h.settings.save = 1;
        for cmd in [b"a", b"b", b"c", b"b"] {
            h.record(cmd, 0);
        }
        h.settings.find_no_dups = true;
        assert_eq!(h.search(Some(4), b"b", Direction::Backward), None);
        assert_eq!(h.search(None, b"b", Direction::Forward).unwrap().number, 2);
        h.settings.expire_dups_first = true;
        h.record(b"d", 0);
        assert!(h.get(1).is_some());
        assert!(h.get(2).is_none());
        h.settings.save = 0;
        h.record(b"d", 0);
        assert!(h.get(1).is_none());
    }
}

#[cfg(test)]
#[test]
fn worker_receives_history_gaps_times_and_injected_word_boundaries() {
    let mut parent = History::default();
    parent.settings.size = 400;
    for n in 1..=400 {
        parent.record(format!("echo {n}").as_bytes(), 1000 + n);
    }
    parent.settings.size = 39;
    parent.resize();
    parent.record_as(b"unsaved", 1, Origin::Typed, Keep::Unsaved);
    parent.inject_words(&[b"one word".to_vec(), Vec::new(), b"three".to_vec()]);
    let mut child = History::default();
    child
        .restore_entries(&parent.encode_entries().unwrap())
        .unwrap();
    assert_eq!(child.entries(), parent.entries());
    assert_eq!(child.number, parent.number);
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn standby_delta_handles_eviction_edits_and_number_reuse() {
    let mut base = History::default();
    base.settings.size = 3;
    for cmd in [b"first".as_slice(), b"keep", b"last"] {
        base.record(cmd, 1);
    }
    let mut next = base.clone();
    next.finish(2, 4);
    next.discard_last();
    next.inject_words(&[b"new words".to_vec()]);
    next.record(b"tail", 5);
    let wire = next.delta(&base).unwrap();
    assert!(base.delta(&base).unwrap().is_empty());
    base.apply_delta(&wire).unwrap();
    assert_eq!(base.entries(), next.entries());
    assert_eq!(base.number, next.number);
}
