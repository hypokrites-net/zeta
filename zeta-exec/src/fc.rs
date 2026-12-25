// fc, history and r follow zsh Src/builtin.c (bin_fc/fclist). See THIRD-PARTY-NOTICES.md.
use super::*;
use history::{History, Origin, WriteMode};
use std::io::Read;

#[derive(Clone)]
pub(super) struct Context {
    history: History,
    parameters: HashMap<String, Saved>,
    active: Option<usize>,
    /// `fc -ap`: the function depth whose end pops this history.
    depth: Option<usize>,
}

/// The numbers of the line that is being edited or run and of the newest one
/// (`curline.histnum` and `curhist` in Src/hist.c).
#[derive(Clone, Copy)]
struct Now {
    line: i64,
    newest: i64,
}

struct Flags<'a> {
    options: Vec<u8>,
    editor: Option<&'a [u8]>,
    date: Option<&'a [u8]>,
    args: &'a [Vec<u8>],
}
impl<'a> Flags<'a> {
    fn parse(name: &str, mut args: &'a [Vec<u8>]) -> Result<Self> {
        let mut options = match name {
            "history" => vec![b'l'],
            "r" => vec![b's'],
            _ => vec![],
        };
        let mut editor = None;
        let mut date = None;
        while let Some((arg, tail)) = args.split_first() {
            if arg == b"--" {
                args = tail;
                break;
            }
            let Some(flags) = arg.strip_prefix(b"-") else {
                break;
            };
            if flags.is_empty() || flags[0].is_ascii_digit() {
                break;
            }
            args = tail;
            for (i, &b) in flags.iter().enumerate() {
                if matches!(b, b'e' | b't') {
                    let value = if i + 1 < flags.len() {
                        &flags[i + 1..]
                    } else {
                        let (value, rest) = args.split_first().ok_or_else(|| {
                            Fault::error(format!("argument expected: -{}", char::from(b)))
                        })?;
                        args = rest;
                        value
                    };
                    if b == b'e' {
                        editor = Some(value);
                    } else {
                        date = Some(value);
                    }
                    break;
                }
                if !b"lnrdfiEDspPRWAIaLm".contains(&b) {
                    return Err(Fault::error(format!("bad option: -{}", char::from(b))));
                }
                options.push(b);
            }
        }
        Ok(Self {
            options,
            editor,
            date,
            args,
        })
    }
    /// The number `count` lines before `number` (addhistnum in Src/hist.c).
    fn before(entries: &[history::Entry], number: i64, count: usize, foreign: bool) -> i64 {
        let Some(at) = entries.iter().rposition(|e| e.number as i64 <= number) else {
            return 0;
        };
        let count = count - usize::from(entries[at].number as i64 != number);
        if count == 0 {
            return entries[at].number as i64;
        }
        entries[..at]
            .iter()
            .rev()
            .filter(|e| foreign || !e.foreign)
            .nth(count - 1)
            .map_or(entries[0].number as i64 - 1, |e| e.number as i64)
    }

    fn select<'e>(
        &self,
        entries: &'e [history::Entry],
        now: Now,
        args: &[Vec<u8>],
    ) -> Result<Vec<&'e history::Entry>> {
        let list = self.has(b'l');
        let number = |s: &[u8]| -> Result<i64> {
            let text = String::from_utf8_lossy(s);
            let trimmed = text.trim_start();
            let digits = trimmed.strip_prefix(['-', '+']).unwrap_or(trimmed);
            let digits = &digits[..digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len())];
            let value = digits.parse::<i64>().unwrap_or(0);
            if value != 0 || s.starts_with(b"0") {
                return Ok(if trimmed.starts_with('-') {
                    let count = usize::try_from(value).unwrap_or(usize::MAX);
                    Self::before(entries, now.line, count, false).max(0)
                } else {
                    value
                });
            }
            // The newest line of the list is the one that is being run.
            entries
                .iter()
                .rev()
                .filter(|e| (e.number as i64) < now.newest)
                .find(|e| !e.foreign && e.command.starts_with(s))
                .map(|e| e.number as i64)
                .ok_or_else(|| Fault::error(format!("event not found: {text}")))
        };
        let first = args.first().map(|s| number(s)).transpose()?;
        let last = args.get(1).map(|s| number(s)).transpose()?;
        let oldest = entries.first().map_or(1, |e| e.number as i64);
        let mut last = last.unwrap_or(if list && first.is_none_or(|n| n < now.newest) {
            let last = if now.line == now.newest {
                Self::before(entries, now.newest, 1, true)
            } else {
                now.newest
            };
            last.max(oldest)
        } else {
            first.unwrap_or(-1)
        });
        let mut first = first.unwrap_or_else(|| {
            let foreign = !self.has(b'L');
            let first = if list {
                Self::before(entries, now.newest, 16, foreign)
            } else {
                Self::before(entries, now.line, 1, foreign)
            }
            .max(1);
            last = last.max(first);
            first
        });
        if !list && last >= now.newest {
            last = now.newest - 1;
            if first > last {
                return Err(Fault::error(
                    "current history line would recurse endlessly, aborted",
                ));
            }
        }
        if self.has(b'r') {
            std::mem::swap(&mut first, &mut last);
        }
        if !list && first > last {
            return Err(Fault::error(
                "history events can't be executed backwards, aborted",
            ));
        }
        let mut selected = entries
            .iter()
            .filter(|e| (first.min(last)..=first.max(last)).contains(&(e.number as i64)))
            .collect::<Vec<_>>();
        if selected.is_empty() {
            return Err(Fault::error(if first == last {
                format!("no such event: {first}")
            } else {
                "no events in that range".into()
            }));
        }
        if first > last {
            selected.reverse();
        }
        Ok(selected)
    }

    fn has(&self, b: u8) -> bool {
        self.options.contains(&b)
    }
}

fn local_stamp(start: u64, flags: &Flags, zone: &Zone) -> Option<String> {
    let t = zone.calendar(start.try_into().ok()?)?;
    let (year, month, day) = (t.tm_year + 1900, t.tm_mon + 1, t.tm_mday);
    let (hour, min) = (t.tm_hour, t.tm_min);
    let date = if flags.has(b'i') {
        format!("{year:04}-{month:02}-{day:02} ")
    } else if flags.has(b'E') {
        format!("{day}.{month}.{year:04} ")
    } else if flags.has(b'f') {
        format!("{month}/{day}/{year:04} ")
    } else {
        String::new()
    };
    Some(format!("{date}{hour:02}:{min:02}"))
}

impl Shell<'_> {
    fn push_history(
        &mut self,
        args: &[Vec<u8>],
        depth: Option<usize>,
        fds: &Descriptors,
    ) -> Result<i32> {
        if args.len() > 3 {
            return Err(Fault::error("too many arguments"));
        }
        let parse = |i: usize, key: &str, default: usize| -> Result<usize> {
            args.get(i).map_or(Ok(default), |v| {
                let text = String::from_utf8_lossy(v);
                let text = text.trim_start();
                let size = if text.is_empty() {
                    Ok(0)
                } else {
                    text.parse::<i64>()
                };
                size.map(|n| n.max(0) as usize).map_err(|_| Fault {
                    builtin: Some("fc"),
                    ..Fault::error(format!("{key} must be an integer"))
                })
            })
        };
        let size = parse(
            1,
            "HISTSIZE",
            if args.is_empty() {
                30
            } else {
                self.history.settings.size
            },
        )?;
        let save = parse(
            2,
            "SAVEHIST",
            if args.len() >= 2 {
                size
            } else if args.is_empty() {
                0
            } else {
                self.history.settings.save
            },
        )?;
        let mut fresh = History::default();
        fresh.settings = self.history.settings.clone();
        fresh.single = self.history.single;
        fresh.settings.size = size;
        fresh.settings.save = save;
        fresh.settings.file = args
            .first()
            .filter(|s| !s.is_empty())
            .map(|v| word::native(v).map(|s| word::file_path(&self.place(), s)))
            .transpose()?;
        if let Some(path) = fresh.settings.file.clone()
            && let Some(reason) = fresh.read_file(&path, false)?
        {
            self.unlocked_history(&path, reason, fds);
        }
        let parameters = ["HISTFILE", "HISTSIZE", "SAVEHIST"]
            .into_iter()
            .map(|n| (n.to_string(), self.snapshot(n)))
            .collect();
        let active = self.active_event.take();
        let history = std::mem::replace(&mut self.history, fresh);
        self.history_stack.push(Context {
            history,
            parameters,
            active,
            depth,
        });
        for (name, bytes) in [
            ("HISTSIZE", size.to_string().into_bytes()),
            ("SAVEHIST", save.to_string().into_bytes()),
        ] {
            self.store_param(
                name,
                Parameter {
                    data: Data::Scalar(bytes),
                    ..Default::default()
                },
                fds,
            )?;
        }
        if let Some(path) = args.first().filter(|v| !v.is_empty()) {
            self.store_param(
                "HISTFILE",
                Parameter {
                    data: Data::Scalar(path.clone()),
                    ..Default::default()
                },
                fds,
            )?;
        } else {
            self.environment.remove("HISTFILE");
            self.variables.remove("HISTFILE");
        }
        Ok(0)
    }
    /// `print -s` can take away the event of the line that runs, when that one
    /// was not to stay, and give its number to the new event.
    pub(super) fn injected_event(&mut self, event: Option<usize>) {
        if event == self.active_event {
            self.active_event = None;
            self.typed_line = event;
        }
    }
    pub(super) fn finish_history_event(&mut self) {
        self.typed_line = None;
        let end = history::now();
        if let Some(n) = self.active_event.take() {
            self.history.finish(n, end);
        }
        for ctx in &mut self.history_stack {
            if let Some(n) = ctx.active.take() {
                ctx.history.finish(n, end);
            }
        }
    }
    /// Drop the histories that `fc -ap` started in a function that has ended.
    pub(super) fn pop_function_history(&mut self, fds: &Descriptors) {
        while self
            .history_stack
            .last()
            .is_some_and(|c| c.depth.is_some_and(|depth| depth > self.function_depth))
        {
            self.pop_history(fds);
        }
    }
    /// The line that is being run and the newest one. A script has no line of
    /// its own in the list; between two typed lines the next one counts.
    fn history_now(&self) -> Now {
        let newest = self.history.number as i64;
        if let Some(line) = self.typed_line {
            let line = line as i64;
            return Now { line, newest };
        }
        match self.active_event {
            Some(line) => Now {
                line: line as i64,
                newest: newest.max(line as i64),
            },
            None if self.options.contains_id(opt!("interactive"))
                && self.options.contains_id(opt!("shinstdin")) =>
            {
                Now {
                    line: newest + 1,
                    newest: newest + 1,
                }
            }
            None => Now { line: 0, newest },
        }
    }
    /// What `$history` lists: the current event is not in it.
    pub(super) fn earlier_events(&self) -> impl DoubleEndedIterator<Item = &history::Entry> {
        let newest = self.history_number();
        self.history
            .entries()
            .iter()
            .filter(move |event| (event.number as i64) < newest)
    }
    pub(super) fn history_number(&self) -> i64 {
        let newest = self.history_now().newest;
        // The text of `vared -h` counts as one more.
        self.editor
            .as_ref()
            .map_or(newest, |editor| newest.max(editor.event() as i64))
    }
    pub(super) fn pop_history(&mut self, fds: &Descriptors) -> i32 {
        if self.history_stack.is_empty() {
            return 1;
        }
        if self.options.contains_id(opt!("interactive")) {
            self.save_history(fds);
        }
        self.drop_history();
        0
    }
    /// Go back to the history before `fc -p`, without saving this one.
    pub(super) fn drop_history(&mut self) {
        if let Some(ctx) = self.history_stack.pop() {
            self.restore(ctx.parameters);
            self.history = ctx.history;
            self.active_event = ctx.active;
            self.history_settings();
        }
    }
    pub(super) fn fc(&mut self, name: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let flags = Flags::parse(name, args)?;
        self.history_settings();
        if flags.has(b'p') {
            let depth = flags.has(b'a').then_some(self.function_depth);
            return self.push_history(flags.args, depth, fds);
        }
        if flags.has(b'P') {
            if !flags.args.is_empty() {
                return Err(Fault {
                    builtin: Some("fc"),
                    ..Fault::error("too many arguments")
                });
            }
            return Ok(self.pop_history(fds));
        }
        let mut args = flags.args;
        let mut pattern = None;
        if flags.has(b'm')
            && let Some((source, tail)) = args.split_first()
        {
            pattern = Some(
                self.compile_pattern(source)
                    .map_err(|_| Fault::error("invalid match pattern"))?,
            );
            args = tail;
        }
        if flags.options.iter().any(|b| b"RWA".contains(b)) {
            let path = match args.first() {
                Some(s) => Some(self.system_path(word::native(s)?, fds)?),
                None => self.history.settings.file.clone(),
            };
            if let Some(p) = path {
                if flags.has(b'R') {
                    if let Some(reason) = self.history.read_file(&p, flags.has(b'I'))? {
                        self.unlocked_history(&p, reason, fds);
                    }
                    if self
                        .active_event
                        .and_then(|n| self.history.get(n))
                        .is_some_and(|e| e.imported)
                    {
                        self.active_event = None;
                    }
                } else if self.options.contains_id(opt!("interactive")) {
                    self.history.write_file(
                        &p,
                        if flags.has(b'W') {
                            WriteMode::Replace
                        } else {
                            WriteMode::Append
                        },
                        flags.has(b'I'),
                    )?;
                }
            }
            return Ok(0);
        }
        let mut substitutions = vec![];
        while let Some((a, tail)) = args.split_first() {
            let Some(i) = a.iter().position(|&b| b == b'=') else {
                break;
            };
            if i == 0 {
                return Err(Fault::error(format!(
                    "invalid replacement pattern: {}",
                    String::from_utf8_lossy(a)
                )));
            }
            substitutions.push((&a[..i], &a[i + 1..]));
            args = tail;
        }
        if args.len() > 2 {
            return Err(Fault {
                builtin: Some("fc"),
                ..Fault::error("too many arguments")
            });
        }
        let list = flags.has(b'l');
        // Only the shell that edits: `$(fc -l)` in a widget reads the history.
        if self
            .editor
            .as_ref()
            .is_some_and(|e| e.level == self.subshell_level)
        {
            return Err(Fault::error("no interactive history within ZLE"));
        }
        let zone = self.zone();
        let selected = flags
            .select(self.history.entries(), self.history_now(), args)
            .map_err(|fault| Fault {
                builtin: Some("fc"),
                ..fault
            })?;
        let mut commands = vec![];
        let mut shown = false;
        for e in selected {
            if flags.has(b'I') && e.imported
                || flags.has(b'L') && e.foreign
                || pattern.as_ref().is_some_and(|p| !p.matches(&e.command))
            {
                continue;
            }
            shown |= substitutions.is_empty();
            let mut line = e.command.clone();
            for &(old, new) in &substitutions {
                let mut rest = &line[..];
                let mut result = vec![];
                while let Some(i) = rest.windows(old.len()).position(|s| s == old) {
                    result.extend_from_slice(&rest[..i]);
                    result.extend_from_slice(new);
                    shown = true;
                    rest = &rest[i + old.len()..];
                }
                result.extend_from_slice(rest);
                line = result;
            }
            if list {
                let mut out = platform::file(fds, 1)?;
                if !flags.has(b'n') {
                    write!(out, "{:5}{} ", e.number, if e.foreign { '*' } else { ' ' })?;
                }
                if let Some(format) = flags.date {
                    let start = e.start as i64;
                    let date =
                        modules::format_time_signed(format, start, 0, zone.at(start).as_ref())?;
                    write!(out, "{date}  ")?;
                } else if flags.options.iter().any(|b| b"dfiE".contains(b))
                    && let Some(date) = local_stamp(e.start, &flags, &zone)
                {
                    write!(out, "{date}  ")?;
                }
                if flags.has(b'D') {
                    write!(out, "{}:{:02}  ", e.elapsed / 60, e.elapsed % 60)?;
                }
                out.write_all(&zeta_lex::nice_line(&line))?;
                writeln!(out)?;
            } else {
                commands.push(line);
            }
        }
        if !shown {
            let message = if !substitutions.is_empty() {
                "no substitutions performed"
            } else if pattern.is_some() || flags.has(b'L') || flags.has(b'I') {
                "no matching events found"
            } else {
                return Ok(1);
            };
            return Err(Fault {
                builtin: Some("fc"),
                ..Fault::error(message)
            });
        }
        if list {
            return Ok(0);
        }
        self.replay(commands.join(&b'\n'), &flags, fds)
    }

    fn replay(&mut self, mut code: Vec<u8>, flags: &Flags, fds: &Descriptors) -> Result<i32> {
        let editor = flags.editor.map(<[u8]>::to_vec).unwrap_or_else(|| {
            self.get("FCEDIT")
                .or_else(|| self.get("EDITOR"))
                .map_or_else(|| b"vi".into(), Data::scalar)
        });
        if !flags.has(b's') && editor != b"-" {
            let mut temp = temp::named()?;
            temp.write_all(&code)?;
            writeln!(temp)?;
            temp.flush()?;
            let mut command = editor;
            command.push(b' ');
            command.extend(expansion::quote_bytes(
                temp.path().as_os_str().as_encoded_bytes(),
            ));
            let process = std::process::id();
            let status = self.evaluate(&command, self.name, fds);
            if std::process::id() != process {
                // After `clone`: the first shell removes the file.
                temp.disable_cleanup(true);
            }
            let status = status?;
            if status != 0 {
                return Ok(status);
            }
            code.clear();
            std::fs::File::open(temp.path())?.read_to_end(&mut code)?;
            if code.ends_with(b"\n") {
                code.pop();
            }
        }
        let mut echo = code.clone();
        echo.push(b'\n');
        crate::redirect::write_fd(self, fds, 2, &echo)?;
        // The event is a line of its own only where the shell reads lines, not
        // in a sourced file (Src/hist.c, hbegin).
        if self.options.contains_id(opt!("interactive"))
            && self.options.contains_id(opt!("shinstdin"))
        {
            if let Some(line) = self.active_event.take() {
                self.history.finish(line, history::now());
            }
            if !self.keep_line(&code, true, Some(Origin::Typed), fds) {
                return Ok(self.last);
            }
        }
        if self.calls >= 128 {
            return Err(Fault::error("history recursion limit exceeded"));
        }
        self.calls += 1;
        let result = self.evaluate(&code, self.name, fds);
        self.calls -= 1;
        // Src/init.c, loop: the loop that reads the event is a subshell's last.
        if self.subshell_level != 0 && self.jump.is_none() {
            if let Ok(status) = result {
                self.last = status;
            }
            self.exit_without_traps();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<Vec<u8>> {
        values.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    #[test]
    fn parses_options_and_editor_arguments() {
        let input = args(&["-ln", "-eedit", "--", "-3"]);
        let flags = Flags::parse("fc", &input).unwrap();
        assert!(flags.has(b'l') && flags.has(b'n'));
        assert_eq!(flags.editor, Some(&b"edit"[..]));
        assert_eq!(flags.args, args(&["-3"]));
        let input = args(&["-e", "other", "7"]);
        let flags = Flags::parse("r", &input).unwrap();
        assert!(flags.has(b's'));
        assert_eq!(flags.editor, Some(&b"other"[..]));
        assert_eq!(flags.args, args(&["7"]));
        assert!(Flags::parse("fc", &args(&["-e"])).is_err());
        assert!(Flags::parse("fc", &args(&["-z"])).is_err());
        let input = args(&["-", "-l"]);
        assert_eq!(Flags::parse("fc", &input).unwrap().args, input);
    }

    #[test]
    fn selects_ranges_relative_events_and_prefixes() {
        let mut history = History::default();
        for command in [b"alpha".as_slice(), b"beta", b"alpine", b"delta"] {
            history.record(command, 1).unwrap();
        }
        let entries = history.entries();
        let now = |line| Now { line, newest: line };
        let input = args(&[]);
        let list = Flags::parse("history", &input).unwrap();
        let numbers =
            |selected: Vec<&history::Entry>| selected.iter().map(|e| e.number).collect::<Vec<_>>();
        assert_eq!(
            numbers(list.select(entries, now(4), &[]).unwrap()),
            vec![1, 2, 3]
        );
        assert_eq!(
            numbers(list.select(entries, now(4), &args(&["-2", "-1"])).unwrap()),
            vec![2, 3]
        );
        assert_eq!(
            numbers(list.select(entries, now(5), &args(&["al", "2"])).unwrap()),
            vec![3, 2]
        );
        assert!(list.select(entries, now(5), &args(&["missing"])).is_err());
        assert_eq!(
            numbers(list.select(entries, now(5), &args(&["-99"])).unwrap()),
            vec![1, 2, 3, 4]
        );
        // A script has no line of its own: `fc -l -1` counts from before the
        // first line and `fc -l al` leaves the newest one out.
        let script = Now { line: 0, newest: 4 };
        assert_eq!(
            numbers(list.select(entries, script, &args(&["-1"])).unwrap()),
            vec![1, 2, 3, 4]
        );
        assert!(list.select(entries, script, &args(&["delta"])).is_err());
        assert!(list.select(&[], now(1), &[]).is_err());
        let execute = Flags::parse("fc", &input).unwrap();
        assert!(execute.select(entries, now(4), &args(&["4"])).is_err());
        assert!(execute.select(entries, now(5), &args(&["3", "1"])).is_err());
        assert_eq!(
            numbers(execute.select(entries, now(4), &[]).unwrap()),
            vec![3]
        );
    }

    #[test]
    fn shell_history_stack_and_invalid_fc_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let shell = &mut session.shell;
        let fds = &session.fds;
        assert_eq!(shell.pop_history(fds), 1);
        assert!(shell.fc("fc", &args(&["-p", "", "bad"]), fds).is_err());
        assert!(shell.fc("fc", &args(&["-P", "extra"]), fds).is_err());
        assert!(shell.fc("fc", &args(&["=value"]), fds).is_err());
        assert!(shell.fc("fc", &args(&["1", "2", "3"]), fds).is_err());
        assert_eq!(
            shell.fc("fc", &args(&["-p", "", "7", "3"]), fds).unwrap(),
            0
        );
        assert_eq!(shell.history.settings.size, 7);
        assert_eq!(shell.history.settings.save, 3);
        assert_eq!(shell.pop_history(fds), 0);
        shell.finish_history_event();
        assert!(shell.fc("history", &[], fds).is_err());
    }
}
