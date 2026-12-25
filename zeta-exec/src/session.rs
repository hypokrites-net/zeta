// Follows zsh Src/init.c and Src/input.c. Paul Falstad's notice applies.
// See THIRD-PARTY-NOTICES.md.
//! Interactive input events. The caller owns the terminal and edit buffer.
mod correction;
#[cfg(test)]
mod tests;
use super::*;
use history::{Action, Expansion, History, Keep, Origin, Settings};
use script_file::{EventSource, incomplete_syntax, recovery_end};
use std::{ffi::OsStr, path::Path};
use zeta_parse::DecodedSource;

pub enum InputResult {
    Complete,
    Continue,
    Recall(Vec<u8>),
    Print(Vec<u8>),
    /// The input ended before a command. IGNORE_EOF and jobs can refuse it.
    End,
    Exit,
}
pub struct Interactive {
    pub(super) shell: Shell<'static>,
    pub(super) fds: Descriptors,
    terminal: Option<platform::ShellTerminal>,
}
static EMPTY: Script<'static> = Script {
    list: Vec::new(),
    documents: Vec::new(),
};

/// Whether a backslash alone joins the rows, without a word on them.
fn without_words(source: &str) -> bool {
    source.replace("\\\n", "").trim_ascii().is_empty()
}

/// The history keeps a line without a command if one whole word of it was read
/// and the start of another, which can be the newline. `end` is where the
/// reading stopped.
fn idle_line(typed: &[u8], end: usize) -> Option<Origin> {
    let source = zeta_parse::decode_source(typed);
    if without_words(&source) {
        return None;
    }
    let words = zeta_parse::history_tokens(&source, false).words;
    let first = words.first()?.end;
    (first <= end && first < typed.len()).then_some(Origin::Idle)
}

fn incomplete_event(
    bytes: &[u8],
    source: &DecodedSource<'_>,
    options: zeta_parse::Options,
    parsed: &zeta_parse::Result<Script<'_>>,
) -> bool {
    continued_line(bytes)
        || match parsed {
            Ok(ast) => {
                ast.documents.iter().any(|doc| !doc.terminated)
                    || source.ends_with('\n') && ends_inside_event(source, options)
            }
            Err(err) => incomplete_syntax(source, err),
        }
}

/// Whether the last command of a text that parses could still go on, as after
/// `||` or `function name`.
fn ends_inside_event(source: &DecodedSource<'_>, options: zeta_parse::Options) -> bool {
    let mut rest: &str = source;
    while let Ok(event) = zeta_parse::parse_event(rest, source.encoding(), options) {
        rest = &rest[event.end..];
        if rest.is_empty() {
            return !event.newline;
        }
    }
    false
}

fn continued_line(bytes: &[u8]) -> bool {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    line.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1
}

pub(super) fn parse_file_input<T>(parse: impl FnOnce() -> T) -> T {
    cache::FILE_PARSES.set(cache::file_parse_count() + 1);
    parse()
}

impl Shell<'_> {
    fn source_rc(&mut self, fds: &mut Descriptors, path: PathBuf) -> io::Result<()> {
        if self.jump.is_some() {
            return Ok(());
        }
        let native = self.cwd.join(&path);
        let path = word::directory_bytes(&path);
        let label = String::from_utf8_lossy(&path);
        let compiled = match self.sourced(&native, &label, fds) {
            Ok(compiled) => compiled,
            Err(error) => {
                self.report(error, fds, None);
                return Ok(());
            }
        };
        let mut text = ScriptText::new(Vec::new());
        if compiled.is_none() {
            let Ok(file) = std::fs::File::open(native) else {
                return Ok(());
            };
            text = ScriptText::open(file)?;
        }
        let outer = std::mem::take(&mut self.eval_context);
        let line = self.line;
        let context = if compiled.is_some() {
            "filecode"
        } else {
            "file"
        };
        let (result, _) = self.with_file_context(context, &label, None, |shell| {
            let Some(tree) = compiled else {
                let end = shell.run_file(&mut text, None, &label, fds)?;
                if !end.executed && !end.failed {
                    shell.last = 0;
                }
                return Ok(());
            };
            let revision = shell.fd_revision;
            let options = shell.parser_options();
            match shell.run_tree(&tree, options, &label, fds, Some(1)) {
                Ok(status) => shell.last = status,
                Err(error) => shell.last = shell.report(error, fds, None),
            }
            shell.update_descriptors(revision, fds);
            Ok(())
        });
        self.line = line;
        self.eval_context = outer;
        if !matches!(
            self.jump,
            Some(Jump::Exit | Jump::ExpansionExit | Jump::EndInput)
        ) {
            self.jump = None;
        }
        result
    }

    pub(super) fn expand_event(
        &self,
        source: &str,
        encoding: SourceEncoding,
        options: zeta_parse::Options,
        line: usize,
    ) -> Result<Option<(String, usize)>> {
        // Expansion can supply grammar tokens. Give the scanner a bounded
        // prefix and grow it geometrically if those tokens span more lines.
        let mut end = 0;
        let mut next = 0;
        loop {
            let target = (end + next).min(source.len());
            end = source.as_bytes()[target..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(source.len(), |newline| target + newline + 1);
            let prefix = &source[..end];
            let mut boundaries = Vec::new();
            let expanded = alias_scan::expand_event_prefix(
                self,
                prefix,
                encoding,
                ("zsh", line),
                &mut boundaries,
            )?;
            let text = expanded.as_deref().unwrap_or(prefix);
            let parsed = parse_file_input(|| zeta_parse::parse_event(text, encoding, options));
            let pos = match parsed {
                Ok(event)
                    if end == source.len()
                        || (event.newline
                            && event.script.documents.iter().all(|doc| doc.terminated)) =>
                {
                    Some(event.end)
                }
                Err(ref err) if end == source.len() || !incomplete_syntax(text, err) => {
                    Some(recovery_end(text, err))
                }
                _ => None,
            };
            if let Some(pos) = pos {
                let (expanded_end, raw_end) = if expanded.is_none() {
                    (pos, pos)
                } else {
                    boundaries
                        .into_iter()
                        .find(|&(expanded, _)| expanded >= pos)
                        .unwrap_or((text.len(), end))
                };
                return Ok(Some((text[..expanded_end].to_owned(), raw_end)));
            }
            next = end.max(1);
        }
    }

    fn posix_startup(&self) -> bool {
        matches!(self.emulation, "sh" | "ksh")
    }

    fn home_rc_file(&mut self, fds: &mut Descriptors, file: &str) -> io::Result<()> {
        let home = if self.posix_startup() {
            self.get("HOME")
        } else {
            self.get("ZDOTDIR").or_else(|| self.get("HOME"))
        };
        if let Some(dir) = home {
            let bytes = dir.scalar();
            if !bytes.is_empty() {
                let dir = word::native(&bytes).map_err(|e| io::Error::other(e.message))?;
                self.source_rc(fds, Path::new(dir).join(file))?;
            }
        }
        Ok(())
    }

    fn rc_file(
        &mut self,
        fds: &mut Descriptors,
        etc: &Path,
        file: &str,
        global: bool,
    ) -> io::Result<()> {
        if self.options.contains_id(opt!("norcs")) {
            return Ok(());
        }
        if global {
            if self.options.contains_id(opt!("globalrcs")) {
                self.system_rc(fds, etc, file)?;
            }
        } else {
            self.home_rc_file(fds, &format!(".{file}"))?;
        }
        Ok(())
    }

    /// A file of the system folder `etc`. Its name is empty when there is no
    /// folder to trust, and one without a drive would be a folder of the
    /// current drive or share, which others may have made.
    fn system_rc(&mut self, fds: &mut Descriptors, etc: &Path, file: &str) -> io::Result<()> {
        if !etc.is_absolute() {
            return Ok(());
        }
        self.source_rc(fds, etc.join(file))
    }

    pub(super) fn startup_files(&mut self, fds: &mut Descriptors, etc: &Path) -> io::Result<()> {
        let suppression =
            std::mem::replace(&mut self.suppress_error, ErrorSuppression::ExitAndReturn);
        self.in_startup_files = true;
        let result = self.source_startup_files(fds, etc);
        self.in_startup_files = false;
        self.suppress_error = suppression;
        result
    }

    fn source_startup_files(&mut self, fds: &mut Descriptors, etc: &Path) -> io::Result<()> {
        if self.posix_startup() {
            if self.options.contains_id(opt!("login")) {
                self.system_rc(fds, etc, "profile")?;
            }
            // The user's files must not steer a privileged shell.
            if self.options.contains_id(opt!("privileged")) {
                return self.system_rc(fds, etc, "suid_profile");
            }
            if self.options.contains_id(opt!("login")) {
                self.home_rc_file(fds, ".profile")?;
            }
            if self.jump.is_none()
                && self.options.contains_id(opt!("interactive"))
                && let Some(value) = self.get("ENV")
                && let Ok(path) = self.scalar(&String::from_utf8_lossy(&value.scalar()), fds)
                && !path.is_empty()
                && let Ok(path) = word::native(&path)
            {
                self.source_rc(fds, path.into())?;
            }
            return Ok(());
        }
        #[cfg(windows)]
        self.functions.install_group_lookup();
        // The system zshenv is unconditional, even under -f or -d.
        self.system_rc(fds, etc, "zshenv")?;
        if !self.options.contains_id(opt!("privileged")) {
            self.rc_file(fds, etc, "zshenv", false)?;
        }
        for (option, file) in [
            ("login", "zprofile"),
            ("interactive", "zshrc"),
            ("login", "zlogin"),
        ] {
            if self.options.contains(option) {
                self.rc_file(fds, etc, file, true)?;
                if !self.options.contains_id(opt!("privileged")) {
                    self.rc_file(fds, etc, file, false)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn exit_files(&mut self, fds: &mut Descriptors, etc: &Path) -> io::Result<()> {
        self.ending = true;
        signals::finish();
        // zsh's zexit sources the logout files before the EXIT trap.
        if self.options.contains_id(opt!("interactive")) && self.options.contains_id(opt!("login"))
        {
            let mut status = self.last;
            self.last = self.exit_previous_status.take().unwrap_or(status);
            self.jump = None;
            self.explicit_exit_status = None;
            if !self.options.contains_id(opt!("norcs")) {
                self.home_rc_file(fds, ".zlogout")?;
            }
            status = self.explicit_exit_status.take().unwrap_or(status);
            self.jump = None;
            self.rc_file(fds, etc, "zlogout", true)?;
            status = self.explicit_exit_status.take().unwrap_or(status);
            self.last = status;
            self.exit_previous_status = None;
        }
        self.exit_hooks(fds);
        Ok(())
    }

    /// The last that a shell runs: the EXIT trap and the zshexit functions,
    /// these in a subshell only if it called `exit`. They see the status it ends
    /// with, and an exit in them chooses another (Src/builtin.c, zexit).
    pub(super) fn exit_hooks(&mut self, fds: &Descriptors) {
        let called = self.called_exit().then_some(self.last);
        let nested = self.exiting;
        // At the end of a `-c` string the trap comes first, and then zexit.
        let string = self
            .eval_context
            .first()
            .is_some_and(|name| name == "cmdarg");
        let ends_jobs = self.subshell_level == 0 && !self.replaced;
        self.exiting |= called.is_some() || self.subshell_level == 0 && !string;
        let fds = &self.redirected_since(self.first_fd_revision, fds);
        if ends_jobs && self.exiting {
            self.hangup_jobs(fds);
        }
        self.dispatch_trap("EXIT", fds);
        if ends_jobs {
            self.hangup_jobs(fds);
        }
        if self.subshell_level != 0
            && (nested
                || self.exit_trap_status.is_some()
                || called.is_none() && !self.trap_called_exit())
            || self.replaced
            || !self.functions.contains_key(b"zshexit".as_slice())
                && !self.variables.contains_key("zshexit_functions")
        {
            return;
        }
        let status = self.last;
        self.last = called.unwrap_or(status);
        self.exiting = true;
        self.jump = None;
        self.explicit_exit_status = None;
        self.run_hook("zshexit", &[], fds);
        self.last = self.explicit_exit_status.take().unwrap_or(status);
    }

    /// Use the first successful array reply. Skip active hooks because
    /// their own prompt expansions (including PS4) can re-enter here.
    pub(super) fn directory_hook(
        &mut self,
        mode: &[u8],
        value: &[u8],
        fds: &Descriptors,
    ) -> Option<Vec<Vec<u8>>> {
        use std::ops::ControlFlow::{Break, Continue};
        let try_hook = |sh: &mut Self, hook: &[u8]| {
            if !sh.functions.contains_key(hook)
                || sh.callstack.iter().any(|frame| frame.name == hook)
            {
                return Continue(());
            }
            let status = sh.last;
            let pipeline = sh.pipeline.clone();
            // zsh runs this hook outside any completion function, so a
            // compadd in it (as _expand's ~[...] expansion reaches) fails.
            let result = sh.outside_completion(|sh| {
                sh.call_function(hook, &[mode.to_vec(), value.to_vec()], fds)
            });
            if sh.jump.is_some() {
                return Break(None);
            }
            sh.last = status;
            sh.pipeline = pipeline;
            match result {
                Ok(0) => {
                    if let Some(Data::Array(reply)) = sh.get("reply") {
                        return Break(Some(reply));
                    }
                }
                Err(error) => {
                    sh.report(error, fds, None);
                    return Break(None);
                }
                _ => {}
            }
            Continue(())
        };
        if let Break(reply) = try_hook(self, b"zsh_directory_name") {
            return reply;
        }
        // The primary function can install fallbacks for this lookup.
        // Snapshot them once so later hooks cannot change the iteration.
        if let Some(Data::Array(names)) = self.get("zsh_directory_name_functions") {
            for hook in names {
                if let Break(reply) = try_hook(self, &hook) {
                    return reply;
                }
            }
        }
        None
    }

    fn check_mail(&mut self, fds: &Descriptors) {
        let interval = self
            .get("MAILCHECK")
            .map_or(0, |v| params::imported_integer(&v.scalar()));
        let now = self.wall_secs();
        if interval == 0 || now.saturating_sub(self.mail_checked) <= interval {
            return;
        }
        let since = std::mem::replace(&mut self.mail_checked, now);
        let mut boxes = match self.get("mailpath") {
            Some(Data::Array(paths)) => paths,
            _ => self.get("MAILPATH").map_or_else(Vec::new, |v| {
                v.scalar().split(|b| *b == b':').map(Vec::from).collect()
            }),
        };
        if boxes.first().is_none_or(Vec::is_empty) {
            boxes = self.get("MAIL").map(Data::scalar).into_iter().collect();
        }
        // Bound directory scans at a prompt, including cycles through links.
        let mut remaining = 16_384;
        for entry in boxes {
            let mut parts = entry.splitn(2, |b| *b == b'?');
            let name = parts.next().unwrap();
            if !name.is_empty() {
                self.mail_notice(name, parts.next(), since, fds, &mut remaining, 0);
            }
        }
    }

    fn mail_notice(
        &mut self,
        name: &[u8],
        message: Option<&[u8]>,
        since: i64,
        fds: &Descriptors,
        remaining: &mut usize,
        depth: usize,
    ) {
        let Ok(path) = word::native(name) else { return };
        let path = self.cwd.join(path);
        let Ok(meta) = path.metadata() else {
            return;
        };
        if meta.is_dir()
            && depth < 32
            && let Ok(entries) = path.read_dir()
        {
            for entry in entries {
                if *remaining == 0 {
                    break;
                }
                *remaining -= 1;
                let Ok(entry) = entry else { continue };
                let child = [name, b"/", entry.file_name().as_encoded_bytes()].concat();
                self.mail_notice(&child, message, since, fds, remaining, depth + 1);
            }
        }
        if !meta.is_file() || meta.len() == 0 {
            return;
        }
        let (Some(read), Some(written)) =
            (glob::file_epoch(&meta, b'a'), glob::file_epoch(&meta, b'm'))
        else {
            return;
        };
        let notice = if read <= written && written >= since {
            if let Some(message) = message {
                // During MAILPATH substitution $_ names this mailbox.
                let previous = std::mem::replace(&mut self.previous_arg, name.to_vec());
                let saved = self.substitution_status;
                let result = self.fields(
                    &String::from_utf8_lossy(message),
                    fds,
                    expansion::Mode::Prompt,
                );
                self.substitution_status = saved;
                self.previous_arg = previous;
                let Ok(fields) = result else { return };
                fields
                    .into_iter()
                    .map(|f| f.bytes)
                    .collect::<Vec<_>>()
                    .join(&b' ')
            } else {
                b"You have new mail.".to_vec()
            }
        } else if read > written && read > since && self.options.contains("mailwarning") {
            [b"The mail in ".as_slice(), name, b" has been read."].concat()
        } else {
            return;
        };
        if let Ok(mut out) = platform::file(fds, 2) {
            let _ = out.write_all(&notice).and_then(|_| out.write_all(b"\n"));
        }
    }

    /// Whether functions of the user choose how a typed line is kept.
    fn has_history_hook(&self) -> bool {
        self.functions.contains_key(b"zshaddhistory".as_slice())
            || self.variables.contains_key("zshaddhistory_functions")
    }

    /// Put a typed line into the history (Src/hist.c, hend). The functions
    /// `zshaddhistory` see it first, with the newline that ended it, and their
    /// status chooses how it is kept. The history file is not locked yet, so
    /// they may use the history. Without an `origin` the line is not kept in
    /// any case. False when the line shall not run.
    pub(super) fn keep_line(
        &mut self,
        line: &[u8],
        newline: bool,
        origin: Option<Origin>,
        fds: &Descriptors,
    ) -> bool {
        let mut keep = Keep::Saved;
        let hooked = (newline || !line.is_empty()) && self.has_history_hook();
        let next = self.history.number + 1;
        let depth = self.history_stack.len();
        if hooked {
            let status = self.last;
            let pipeline = self.pipeline.clone();
            let mut typed = line.to_vec();
            if newline {
                typed.push(b'\n');
            }
            self.typed_line = Some(next);
            keep = match self.call_hooks("zshaddhistory", &[typed], fds) {
                0 => Keep::Saved,
                2 => Keep::Unsaved,
                _ => Keep::Briefly,
            };
            if self.jump.is_some_and(Jump::exits) {
                return false;
            }
            self.last = status;
            self.pipeline = pipeline;
            self.history_settings();
        }
        let before = self.history.number;
        self.active_event = None;
        if let Some(origin) = origin {
            let start = history::now();
            self.active_event = match self.history.accept_as(line, start, origin, keep) {
                Ok(event) => event,
                Err(e) => {
                    self.unsaved_event(e, fds);
                    self.history.record_as(line, start, origin, keep)
                }
            };
        } else {
            self.history.pass(line);
        }
        if hooked {
            // The line has the number that came next before the hook, unless
            // it takes the place of the last one or of what others wrote.
            let number = self.history.number;
            let settings = &self.history.settings;
            let line = if number == before || settings.share && settings.file.is_some() {
                number
            } else {
                next
            };
            if self.history_stack.len() > depth {
                // `fc -p` in the hook is for this line alone.
                while self.history_stack.len() > depth {
                    self.drop_history();
                }
                let number = self.history.number;
                self.active_event = (number >= next).then_some(number);
            }
            self.typed_line = (origin.is_some() && line != self.history.number).then_some(line);
        }
        let runs = !self.takes_line_along();
        if runs {
            self.end_line();
        }
        runs
    }
    /// The text of a typed line that the hooks and the history get.
    fn stored_text<'l>(&self, line: &'l [u8]) -> std::borrow::Cow<'l, [u8]> {
        if self.options.contains_id(opt!("histallowclobber")) {
            history::allow_clobber(line).into()
        } else {
            line.into()
        }
    }
    /// `keep_line` for the input of a session.
    fn keep_input(
        &mut self,
        line: &[u8],
        newline: bool,
        origin: Option<Origin>,
        fds: &mut Descriptors,
        display: &mut impl FnMut(Progress<'_>) -> io::Result<()>,
    ) -> io::Result<bool> {
        if self.has_history_hook() {
            display(Progress::Hook)?;
        }
        let revision = self.fd_revision;
        let runs = self.keep_line(line, newline, origin, fds);
        self.update_descriptors(revision, fds);
        Ok(runs)
    }
    /// The end of a line that does not run.
    fn pass_line(&mut self, fds: &Descriptors) -> InputResult {
        self.finish_history_event();
        self.end_line();
        if self.jump.is_some() {
            return InputResult::Exit;
        }
        self.append_timed_history(fds);
        InputResult::Complete
    }
    /// `pass_line` for a line with an error.
    fn fail_line(&mut self, fds: &Descriptors) -> InputResult {
        if !self.jump.is_some_and(Jump::exits) {
            self.last = self.last.max(1);
        }
        self.pass_line(fds)
    }
    /// Whether what ended a hook ends the line too: ^C and `${name?}` do.
    fn takes_line_along(&self) -> bool {
        self.jump == Some(Jump::TrapInterrupt)
            || self.jump == Some(Jump::EndInput) && self.hard_error
    }

    /// Tell the preexec functions about the commands that run next: the line
    /// from the history, a short text and the full text.
    pub(super) fn preexec(
        &mut self,
        line: &[u8],
        script: &Script<'_>,
        encoding: SourceEncoding,
        fds: &Descriptors,
    ) {
        if !self.functions.contains_key(b"preexec".as_slice())
            && !self.variables.contains_key("preexec_functions")
        {
            return;
        }
        let (short, full) = functions::event_text(script);
        // The line as the history has it. What the hook zshaddhistory did can
        // leave the shell without it.
        let line = if self.typed_line.is_some() {
            Vec::new()
        } else {
            let event = self.active_event.and_then(|n| self.history.get(n));
            event.map_or_else(|| line.to_vec(), |event| event.command.clone())
        };
        let status = self.last;
        let pipeline = self.pipeline.clone();
        self.run_hook(
            "preexec",
            &[
                line,
                word::bytes(&short, encoding),
                word::bytes(&full, encoding),
            ],
            fds,
        );
        if self.jump.is_some_and(Jump::exits) {
            return;
        }
        self.last = status;
        self.pipeline = pipeline;
        if !self.takes_line_along() {
            self.end_line();
        }
    }

    /// What ended the last thing done for a line does not end the next one,
    /// unless it ends the shell.
    pub(super) fn end_line(&mut self) {
        if self.jump.is_some_and(|jump| !jump.exits()) {
            self.jump = None;
        }
    }

    pub(super) fn run_hook(&mut self, name: &str, args: &[Vec<u8>], fds: &Descriptors) {
        // sched and watch run from this hook, ahead of the user's precmd functions.
        if name == "precmd" {
            self.before_prompt(fds);
            if self.jump.is_some() {
                self.end_line();
                return;
            }
        }
        let status = self.last;
        let pipeline = self.pipeline.clone();
        self.call_hooks(name, args, fds);
        if name == "precmd" {
            if self.jump.is_none() {
                self.check_mail(fds);
                self.tell_refused_functions(fds);
            }
            self.end_line();
        }
        if self.jump.is_none() {
            self.last = status;
            self.pipeline = pipeline;
        }
    }

    /// Call the function `name` and those that the array of its name lists.
    /// The value is the first status that is not 0 (Src/utils.c, callhookfunc).
    fn call_hooks(&mut self, name: &str, args: &[Vec<u8>], fds: &Descriptors) -> i32 {
        let mut status = 0;
        self.hard_error = false;
        // The first function can still change the array.
        if self.call_hook(name, name.as_bytes(), args, &mut status, fds)
            && let Some(Data::Array(more)) = self.get(&format!("{name}_functions"))
        {
            for hook in more {
                if !self.call_hook(name, &hook, args, &mut status, fds) {
                    break;
                }
            }
        }
        status
    }
    /// Call one function of the hook `name`. False when it ended the hook.
    fn call_hook(
        &mut self,
        name: &str,
        hook: &[u8],
        args: &[Vec<u8>],
        status: &mut i32,
        fds: &Descriptors,
    ) -> bool {
        if !self.functions.contains_key(hook) {
            return true;
        }
        let before = self.last;
        let (code, failed) = match self.call_function(hook, args, fds) {
            Ok(code) => (code, false),
            Err(error) => (self.report(error, fds, None), true),
        };
        // The shell is ending already: `exit` only sets the status.
        if name == "zshexit" && !failed {
            self.jump = None;
        }
        // Each function finds the status from before the first.
        if self.jump.is_none() {
            self.last = before;
        }
        let ended = failed || self.jump.is_some();
        if *status == 0 {
            *status = code;
        }
        !ended
    }
    pub(crate) fn history_settings(&mut self) {
        let mut size = |name: &str| {
            let base = |p: &params::Parameter| p.number != params::Numeric::Integer(10);
            // In another base the text of the number is not a plain one.
            if let Some(p) = self.variables.get(name).filter(|p| !p.unset && base(p))
                && let Some(n) = p.numeric_value
            {
                return usize::try_from(n.integer()).unwrap_or(0);
            }
            let text = self.get(name).map(Data::scalar).unwrap_or_default();
            let text = std::str::from_utf8(&text).ok();
            text.and_then(|text| text.parse().ok()).unwrap_or(0)
        };
        let size_limit = size("HISTSIZE");
        let save = size("SAVEHIST");
        let file = self
            .get("HISTFILE")
            .map(Data::scalar)
            .filter(|v| !v.is_empty())
            // Bytes that name no file here are as good as no HISTFILE.
            .and_then(|p| word::native(&p).ok().map(|n| word::file_path(&self.cwd, n)));
        let options = self.options;
        let opt = |s: &str| options.contains(s);
        let timed = options.contains_id(opt!("incappendhistorytime"));
        let settings = Settings {
            size: size_limit,
            save,
            file,
            extended: self.options.contains_id(opt!("extendedhistory")),
            append: options.contains_id(opt!("appendhistory")) || timed,
            // A pushed history may be popped during execution. Save its
            // event at acceptance, even for INC_APPEND_HISTORY_TIME.
            incremental: options.contains_id(opt!("incappendhistory"))
                || (timed && !self.history_stack.is_empty()),
            share: self.options.contains_id(opt!("sharehistory")),
            lex_words: options.contains_id(opt!("histlexwords")),
            subst_pattern: options.contains_id(opt!("histsubstpattern")),
            ignore_dups: self.options.contains_id(opt!("histignoredups")),
            ignore_all_dups: self.options.contains_id(opt!("histignorealldups")),
            ignore_space: self.options.contains_id(opt!("histignorespace")),
            reduce_blanks: self.options.contains_id(opt!("histreduceblanks")),
            no_store: self.options.contains_id(opt!("histnostore")),
            expire_dups_first: self.options.contains_id(opt!("histexpiredupsfirst")),
            find_no_dups: self.options.contains_id(opt!("histfindnodups")),
        };
        self.history.settings = settings;
        self.history.configure_save_options(opt);
        self.history.resize();
    }

    /// Say what is wrong with a history file. The shell goes on without it.
    fn history_fault(&mut self, what: &str, path: &Path, reason: &str, fds: &Descriptors) {
        let path = word::directory_bytes(path);
        let path = String::from_utf8_lossy(&path);
        let fault = Fault::error(format!("{what} {path}: {reason}"));
        self.report(fault, fds, None);
    }
    /// An error in the words of %e in zsh's messages.
    fn reason(error: io::Error) -> String {
        let mut text = Fault::from(error).message;
        if text.as_bytes().get(1).is_some_and(u8::is_ascii_lowercase) {
            text[..1].make_ascii_lowercase();
        }
        text
    }
    /// A history that could not be locked was read all the same.
    pub(super) fn unlocked_history(&mut self, path: &Path, reason: io::Error, fds: &Descriptors) {
        let reason = Self::reason(reason) + ": reading anyway";
        self.history_fault("locking failed for", path, &reason, fds);
    }
    /// Read HISTFILE at the start. Whatever is wrong with it, the shell starts.
    fn start_history(&mut self, fds: &Descriptors) {
        self.history_settings();
        let Some(path) = self.history.settings.file.clone() else {
            return;
        };
        match self.history.read_file(&path, false) {
            Ok(None) => {}
            Ok(Some(reason)) => self.unlocked_history(&path, reason, fds),
            Err(e) => {
                self.history_fault("failed to read history file", &path, &Self::reason(e), fds);
            }
        }
    }
    /// Save the history as a session or `fc -P` ends. A failure is told, and
    /// neither stops what goes on nor changes a status.
    pub(super) fn save_history(&mut self, fds: &Descriptors) {
        if let Err(e) = self.history.save()
            && let Some(path) = self.history.settings.file.clone()
        {
            self.history_fault("failed to write history file", &path, &Self::reason(e), fds);
        }
    }
    /// An event could not be written while the session goes on.
    fn unsaved_event(&mut self, e: io::Error, fds: &Descriptors) {
        if let Some(path) = self.history.settings.file.clone() {
            self.history_fault("saving history in", &path, &Self::reason(e), fds);
        }
    }

    // INC_APPEND_HISTORY_TIME normally writes when returning to the prompt.
    // Incremental or shared histories have already written at acceptance.
    fn append_timed_history(&mut self, fds: &Descriptors) {
        if self.options.contains_id(opt!("incappendhistorytime"))
            && !self.history.settings.incremental
            && !self.history.settings.share
            && let Err(e) = self.history.append_finished()
        {
            self.unsaved_event(e, fds);
        }
    }
}
impl Interactive {
    /// Allow an external exec to replace the standalone shell on Unix.
    /// Its terminal is then the one this process runs on.
    pub fn allow_process_replacement(&mut self) {
        self.shell.owns_process = true;
        self.shell.window_source = Some(zle::Console::window);
    }
    pub fn new(ignore_space: bool) -> io::Result<Self> {
        Self::start(ignore_space, true)
    }
    /// Start a noninteractive session that shares stdin with its commands.
    pub fn start_script(rcs: bool) -> io::Result<Self> {
        Self::start_script_with(rcs, Default::default())
    }
    pub fn start_script_with(rcs: bool, startup: StartupOptions) -> io::Result<Self> {
        Self::start_script_with_options(startup.session(false, rcs, true))
    }
    pub fn start_script_with_options(startup: SessionOptions) -> io::Result<Self> {
        startup.start_input(false, false, &[])
    }
    pub fn read_script_input(&mut self) -> io::Result<()> {
        let file = self.stdin()?;
        if platform::is_small_regular_file(&file, zeta_lex::MAX_SOURCE_BYTES) {
            return self.read_regular_script_input(file);
        }
        self.read_streaming_script_input(file, 1)
    }

    fn read_regular_script_input(&mut self, mut file: std::fs::File) -> io::Result<()> {
        use std::io::{Seek, SeekFrom};
        if self.exited() {
            return Ok(());
        }
        let mut text = ScriptText::standard_input(&file)?;
        while !self.exited()
            && let Some(upcoming) = text.upcoming()
        {
            let encoding = text.encoding();
            let source: &str = &upcoming;
            let options = self.shell.parser_options();
            let line = text.line();
            let mut reading = match self
                .shell
                .read_event(source, encoding, line, &mut text.watch)
            {
                Ok(reading) => reading,
                Err(err) => {
                    self.shell.last = self.shell.report_at(err, &self.fds, line);
                    return Ok(());
                }
            };
            let (parsed, input, length) = reading.event(source);
            if text.follow(length) {
                continue;
            }
            self.shell
                .show_input(&source[..length], encoding, &self.fds);
            text.advance(length);
            let position = text.position();
            file.seek(SeekFrom::Start(position))?;
            match parsed {
                Ok(script) => {
                    let input = EventSource(input, encoding);
                    let process = std::process::id();
                    let result = self.run_script_event(&script, &input, line, options)?;
                    if matches!(result, InputResult::Exit) {
                        return Ok(());
                    }
                    if std::process::id() != process {
                        // `clone` gave this copy another standard input.
                        return self.read_streaming_script_input(self.stdin()?, text.line());
                    }
                }
                Err(err) => self.report_stdin_syntax(&err, input)?,
            }
            if file.stream_position()? != position {
                // A command consumed its own input from the same descriptor.
                return self.read_streaming_script_input(file, text.line());
            }
        }
        Ok(())
    }

    fn read_streaming_script_input(
        &mut self,
        file: std::fs::File,
        mut first_line: usize,
    ) -> io::Result<()> {
        use std::io::BufRead;
        let mut reader = io::BufReader::with_capacity(1, file);
        let mut buffer = Vec::new();
        while !self.exited() {
            let read = buffer.len();
            let count = reader.read_until(b'\n', &mut buffer)?;
            if count == 0 && buffer.is_empty() {
                break;
            }
            self.shell.show_input(
                &String::from_utf8_lossy(&buffer[read..]),
                SourceEncoding::Utf8,
                &self.fds,
            );
            // As normalize_script does for a file.
            if cfg!(windows) && buffer.ends_with(b"\r\n") {
                buffer.truncate(buffer.len() - 2);
                buffer.push(b'\n');
            }
            match self.submit_script_at(&buffer, count == 0, first_line)? {
                InputResult::Continue => continue,
                InputResult::Exit => break,
                _ => {
                    first_line += buffer.iter().filter(|&&b| b == b'\n').count();
                    buffer.clear();
                }
            }
        }
        Ok(())
    }
    pub fn submit_script(&mut self, bytes: &[u8], eof: bool) -> io::Result<InputResult> {
        self.submit_script_at(bytes, eof, 1)
    }
    fn submit_script_at(
        &mut self,
        bytes: &[u8],
        eof: bool,
        first_line: usize,
    ) -> io::Result<InputResult> {
        let input = match self.shell.alias_input(bytes) {
            Ok(input) => input,
            Err(err) => {
                self.shell.last = self.shell.report_at(err, &self.fds, first_line);
                return Ok(InputResult::Exit);
            }
        };
        let source = zeta_parse::decode_source(&input);
        let options = self.shell.parser_options();
        let parsed = zeta_parse::parse_with(&source, options);
        if !eof && incomplete_event(bytes, &source, options, &parsed) {
            return Ok(InputResult::Continue);
        }
        let script = match parsed {
            Ok(ast) => ast,
            Err(e) => {
                self.report_stdin_syntax(&e, &source)?;
                return Ok(if eof {
                    InputResult::Exit
                } else {
                    InputResult::Complete
                });
            }
        };
        self.run_script_event(&script, &source, first_line, options)
    }

    fn report_stdin_syntax(&mut self, error: &zeta_parse::Error, text: &str) -> io::Result<()> {
        let report = error.report("zsh", text, None, true);
        writeln!(platform::file(&self.fds, 2)?, "{report}")?;
        if self.shell.last == 0 {
            self.shell.last = 1;
        }
        Ok(())
    }

    fn run_script_event(
        &mut self,
        script: &Script<'_>,
        source: &impl ParseSource,
        first_line: usize,
        options: zeta_parse::Options,
    ) -> io::Result<InputResult> {
        // Blank lines and comments leave the previous status intact.
        if script.list.is_empty() {
            return Ok(InputResult::Complete);
        }
        let revision = self.shell.fd_revision;
        self.shell
            .preexec(b"", script, source.source().1, &self.fds);
        self.shell.update_descriptors(revision, &mut self.fds);
        if self.exited() {
            return Ok(InputResult::Exit);
        }
        if let Err(e) = self.shell.evaluate_script_in_place(
            script,
            source,
            "zsh",
            &mut self.fds,
            Some(first_line),
            options,
        ) {
            self.shell.last = self.shell.report(e, &self.fds, None);
            return Ok(InputResult::Exit);
        }
        self.shell.update_descriptors(revision, &mut self.fds);
        Ok(
            if self.exited()
                || matches!(
                    self.shell.jump,
                    Some(
                        Jump::Return
                            | Jump::TrapReturn
                            | Jump::TrapInterrupt
                            | Jump::EvalTrapReturn
                    )
                )
                || self.shell.options.contains_id(opt!("singlecommand"))
            {
                InputResult::Exit
            } else {
                InputResult::Complete
            },
        )
    }
    pub fn start(ignore_space: bool, rcs: bool) -> io::Result<Self> {
        Self::start_with(ignore_space, rcs, Default::default())
    }
    pub fn start_with(ignore_space: bool, rcs: bool, startup: StartupOptions) -> io::Result<Self> {
        Self::start_with_options(ignore_space, startup.session(false, rcs, true))
    }
    pub fn start_with_options(ignore_space: bool, startup: SessionOptions) -> io::Result<Self> {
        startup.start_input(ignore_space, true, &[])
    }

    fn prepare_input(
        &mut self,
        startup: SessionOptions,
        interactive: bool,
        args: &[std::ffi::OsString],
    ) -> io::Result<()> {
        if let Some(name) = &startup.process_name {
            self.shell.argzero = name.as_encoded_bytes().to_vec();
        }
        self.shell.positional =
            Arc::new(args.iter().map(|s| s.as_encoded_bytes().to_vec()).collect());
        startup.apply_input(&mut self.shell, &self.fds, interactive, true, interactive)
    }

    fn source_input_startup(&mut self, etc: &Path, interactive: bool) -> io::Result<()> {
        self.shell.startup_files(&mut self.fds, etc)?;
        if self.shell.jump == Some(Jump::EndInput) {
            self.shell.jump = (!interactive).then_some(Jump::ExpansionExit);
        }
        Ok(())
    }

    fn start_input(
        ignore_space: bool,
        startup: SessionOptions,
        interactive: bool,
        args: &[std::ffi::OsString],
    ) -> io::Result<Self> {
        #[cfg(feature = "trace-keys")]
        crate::keytrace::enable();
        #[cfg(windows)]
        let tools = interactive.then(crate::unix_tools::Search::start).flatten();
        let mut s = Self::with_io(start_directory(), platform::inherited()?, ignore_space)?;
        s.shell.stand_here();
        let window = startup.window;
        s.shell.worker = platform::own_program();
        s.shell.own_process_ids();
        s.shell.host = Some(Default::default());
        s.prepare_input(startup, interactive, args)?;
        s.terminal = s
            .shell
            .acquire_job_terminal(|| platform::start_monitor(interactive))?;
        if !interactive {
            s.shell.start_window(window());
            s.source_input_startup(platform::system_files(), false)?;
            return Ok(s);
        }
        let mode = s
            .shell
            .get("VISUAL")
            .or_else(|| s.shell.get("EDITOR"))
            .map(Data::scalar)
            .unwrap_or_default();
        // The EMACS and VI options on the command line come before EDITOR.
        if !s.shell.options.contains_id(opt!("emacs"))
            && !s.shell.options.contains_id(opt!("vi"))
            && mode.windows(2).any(|v| v == b"vi")
        {
            s.shell.keymaps.select(true);
        }
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            s.shell.options.insert_id(opt!("zle"));
            s.shell.modules.resolve('b', "zle");
            // Startup files may lay out a prompt from the terminal's width.
            s.shell.start_window(window());
        }
        s.shell.initialize_signals()?;
        let system_files = platform::system_files();
        #[cfg(windows)]
        if let Some(tools) = tools {
            s.shell.use_unix_tools(tools);
        }
        s.source_input_startup(system_files, true)?;
        s.shell.start_history(&s.fds);
        Ok(s)
    }
    pub(super) fn with_io(cwd: PathBuf, fds: Descriptors, ignore_space: bool) -> io::Result<Self> {
        let mut shell = Shell {
            script: &EMPTY,
            source: "",
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding: SourceEncoding::Utf8,
            name: "zsh",
            state: ShellState::Owned(Box::new(new_runtime("zsh", cwd, &[]))),
            widget_refresh: None,
        };
        shell.options.insert_id(opt!("interactive"));
        shell.options.insert_id(opt!("hashdirs"));
        shell.options.insert_id(opt!("shinstdin"));
        if ignore_space {
            shell.options.insert_id(opt!("histignorespace"));
        }
        shell.history_settings();
        Ok(Self {
            shell,
            fds,
            terminal: None,
        })
    }
    /// Independent handle at the same input offset used by read and child commands.
    pub fn stdin(&self) -> io::Result<std::fs::File> {
        platform::file(&self.fds, 0)?.try_clone()
    }
    pub fn history(&self) -> &History {
        &self.shell.history
    }
    pub fn exited(&self) -> bool {
        matches!(self.shell.jump, Some(Jump::Exit | Jump::ExpansionExit))
    }
    pub fn disable_editor(&mut self) {
        self.shell.options.remove_id(opt!("zle"));
    }
    /// Whether `clone` went on with a file in place of a terminal: the editor
    /// has stopped, and the rest of the input is lines of that file.
    pub fn left_terminal(&self) -> bool {
        self.shell.without_terminal
    }
    pub fn editor_enabled(&self) -> bool {
        self.shell.options.contains_id(opt!("zle"))
    }
    /// SUN_KEYBOARD_HACK: drop a backquote just before the end of a typed
    /// line when the line has an odd number of them (Src/input.c, inputline).
    pub fn keyboard_hack(&self, line: &mut Vec<u8>) {
        if !self.shell.options.contains_id(opt!("sunkeyboardhack")) {
            return;
        }
        let newline = line.ends_with(b"\n");
        let end = line.len() - usize::from(newline);
        if line[..end].ends_with(b"`") && line.iter().filter(|&&b| b == b'`').count() % 2 == 1 {
            line.remove(end - 1);
        }
    }
    /// PROMPT_SP for a prompt that no editor draws.
    pub fn cooked_partial_line(&mut self) -> io::Result<()> {
        if let Some(mark) = self.shell.partial_line_mark(&self.fds) {
            platform::file(&self.fds, 2)?.write_all(mark.as_bytes())?;
        }
        Ok(())
    }
    /// IGNORE_EOF: answer an end of file with a message, up to the tenth in
    /// a row. False when the shell shall end.
    pub fn refuse_eof(&mut self, refusals: &mut u32) -> io::Result<bool> {
        if !self.shell.options.contains_id(opt!("ignoreeof"))
            || !self.shell.options.contains_id(opt!("interactive"))
        {
            return Ok(false);
        }
        *refusals += 1;
        if *refusals >= crate::zle::EOF_REFUSALS {
            return Ok(false);
        }
        writeln!(platform::file(&self.fds, 2)?, "{}", self.shell.exit_hint())?;
        Ok(true)
    }
    pub fn cooked_precmd(&mut self) {
        self.shell.run_hook("precmd", &[], &self.fds);
    }
    pub fn cooked_prompt(&mut self, continuation: bool) -> io::Result<()> {
        self.shell.notify_jobs(&self.fds);
        let prompt = self.shell.prompts(continuation, 80, &self.fds).0;
        let mut err = platform::file(&self.fds, 2)?;
        err.write_all(prompt.as_bytes())?;
        err.flush()
    }
    pub fn wait_for_cooked_input(&mut self) -> io::Result<()> {
        while self.shell.options.contains_id(opt!("monitor"))
            && self.shell.options.contains_id(opt!("notify"))
            && self.shell.jobs.awaiting_notifications()
        {
            match platform::read_event(
                platform::file(&self.fds, 0)?,
                std::time::Duration::from_millis(50),
            ) {
                Ok(Some(_)) => break,
                Ok(None) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
            self.shell.notify_jobs(&self.fds);
            self.shell.pending_signals(&self.fds);
            if self.exited() {
                break;
            }
        }
        Ok(())
    }
    /// Wait until there is something to read. A read that is blocked goes on
    /// after a signal, so a hangup is noticed here.
    pub fn wait_for_line(&mut self) -> io::Result<()> {
        let file = self.stdin()?;
        // A console read is cancelled as the console closes, and has to be
        // there for the line to be edited.
        #[cfg(windows)]
        if platform::cooked_input(&file).is_some() {
            return Ok(());
        }
        loop {
            if signals::hangup_pending() {
                self.shell.pending_signals(&self.fds);
            }
            if self.exited() {
                return Ok(());
            }
            match platform::read_event(&file, std::time::Duration::from_millis(100)) {
                Ok(None) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Ok(Some(_)) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }
    pub fn confirm_eof(&mut self) -> io::Result<bool> {
        self.shell
            .warn_jobs(&self.fds)
            .map(|warned| !warned)
            .map_err(|e| io::Error::other(e.message))
    }
    /// Submit the accumulated input, including physical newlines. On Continue,
    /// append the next physical line and resubmit. Recall returns editable bytes.
    pub fn submit(&mut self, input: &[u8], eof: bool) -> io::Result<InputResult> {
        self.submit_interactive(input, eof, |_| Ok(()))
    }
    /// Submit cooked input. Print-only expansions use the same terminal
    /// display as executed expansions. There is no editor to receive recalls.
    pub fn submit_with(
        &mut self,
        input: &[u8],
        eof: bool,
        mut display: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<InputResult> {
        let result = self.submit_interactive(input, eof, |event| match event {
            Progress::Line(line) => display(line),
            _ => Ok(()),
        })?;
        match result {
            InputResult::Print(line) => display(&line)?,
            InputResult::Recall(_) => {}
            other => return Ok(other),
        }
        Ok(InputResult::Complete)
    }

    // A hook can see the line and a history expansion can be displayed before
    // the command starts. Only signal execution once parsing, continuation and
    // recall are resolved.
    pub(crate) fn submit_interactive(
        &mut self,
        input: &[u8],
        eof: bool,
        mut display: impl FnMut(Progress<'_>) -> io::Result<()>,
    ) -> io::Result<InputResult> {
        let sh = &mut self.shell;
        // ^C while the line was typed takes the line back.
        sh.pending_signals(&self.fds);
        let interrupted = sh.jump == Some(Jump::TrapInterrupt);
        sh.prompt_context.clear();
        sh.end_line();
        if sh.jump.is_some() {
            return Ok(InputResult::Exit);
        }
        if interrupted {
            return Ok(InputResult::Complete);
        }
        let newline = input.ends_with(b"\n");
        let line = input.strip_suffix(b"\n").unwrap_or(input);
        if line.trim_ascii().is_empty() {
            sh.keep_input(line, newline, None, &mut self.fds, &mut display)?;
            return Ok(sh.pass_line(&self.fds));
        }
        let saved_sub = sh.history.substitution.clone();
        let Expansion {
            line,
            action,
            changed,
        } = if sh.options.contains_id(opt!("banghist")) {
            let verify = sh.options.contains_id(opt!("histverify"));
            let cwd = sh.cwd.clone();
            let comments = sh.options.contains_id(opt!("interactivecomments"));
            let mut read = Vec::new();
            match sh
                .history
                .expand_input(line, verify, &cwd, comments, &mut read)
            {
                Ok(v) => v,
                Err(failure) => {
                    if let Some(message) = failure.message {
                        sh.report(Fault::error(message), &self.fds, None);
                    }
                    let newline = read.ends_with(b"\n");
                    let line = sh.stored_text(read.strip_suffix(b"\n").unwrap_or(&read));
                    let origin = failure.kept.then_some(Origin::Idle);
                    sh.keep_input(&line, newline, origin, &mut self.fds, &mut display)?;
                    return Ok(sh.fail_line(&self.fds));
                }
            }
        } else {
            Expansion {
                line: line.into(),
                action: Action::Execute,
                changed: false,
            }
        };
        // Only the end of the whole input can be without a newline.
        let end: &[u8] = if newline || !eof { b"\n" } else { b"" };
        let read = [&line, end].concat();
        let recall = action == Action::Recall;
        let input = match sh.alias_input(&read) {
            Ok(input) => input,
            Err(_) if recall => read.as_slice().into(),
            Err(mut err) => {
                err.location = None;
                let function = err.message.starts_with(zeta_parse::ALIAS_FUNCTION_ERROR);
                sh.report(err, &self.fds, None);
                if function {
                    let error = Fault::error("parse error near `()'");
                    sh.report(error, &self.fds, None);
                }
                let line = sh.stored_text(&line);
                let origin = idle_line(&read, read.len());
                sh.keep_input(&line, newline, origin, &mut self.fds, &mut display)?;
                return Ok(sh.fail_line(&self.fds));
            }
        };
        let source = zeta_parse::decode_source(&input);
        let options = zeta_parse::Options {
            interactive: true,
            interactive_comments: sh.options.contains_id(opt!("interactivecomments")),
            ..sh.parser_options()
        };
        let candidates = correction::Candidates::default();
        let reading = zeta_parse::Options {
            asks: !eof,
            ..options
        };
        let mut parsed = zeta_parse::parse_lines(&source, source.encoding(), reading);
        if let Err(zeta_parse::Error {
            open: Some(open), ..
        }) = &mut parsed
        {
            // The second prompt has the names from the outside in.
            open.reverse();
            sh.prompt_context = std::mem::take(open);
            sh.history.substitution = saved_sub;
            return Ok(InputResult::Continue);
        }
        if recall {
            sh.keep_input(&line, newline, None, &mut self.fds, &mut display)?;
            return Ok(match sh.pass_line(&self.fds) {
                InputResult::Complete => InputResult::Recall(line),
                exit => exit,
            });
        }
        let mut script = match parsed {
            Ok(v) => v,
            Err(e) => {
                let line = sh.stored_text(&line);
                // A line whose first word is wrong is not kept.
                let origin = idle_line(&input, e.offset);
                sh.report(Fault::error(e.message), &self.fds, None);
                if let Some((_, context)) = e.context {
                    sh.report(Fault::error(context), &self.fds, None);
                }
                sh.keep_input(&line, newline, origin, &mut self.fds, &mut display)?;
                return Ok(sh.fail_line(&self.fds));
            }
        };
        // zsh asks about a word while it reads the line. The history and the
        // hooks get the line as it is after that.
        let mut line = line.clone();
        let mut answer = correction::Answer::Keep;
        if source.encoding() == SourceEncoding::Utf8 && sh.options.contains_id(opt!("interactive"))
        {
            answer = candidates.correct(sh, &mut script.list, &source, &mut line, &self.fds)?;
        }
        match answer {
            correction::Answer::Interrupt => {
                if matches!(sh.jump.take(), Some(Jump::Exit | Jump::ExpansionExit)) {
                    return Ok(InputResult::Exit);
                }
                let line = sh.stored_text(&line);
                let origin = idle_line(&line, line.len());
                sh.keep_input(&line, false, origin, &mut self.fds, &mut display)?;
                return Ok(sh.pass_line(&self.fds));
            }
            correction::Answer::Edit => {
                sh.keep_input(&line, newline, None, &mut self.fds, &mut display)?;
                return Ok(match sh.pass_line(&self.fds) {
                    InputResult::Complete => InputResult::Recall(line),
                    exit => exit,
                });
            }
            _ => {}
        }
        let line = sh.stored_text(&line);
        let origin = if !script.list.is_empty() {
            Some(Origin::Typed)
        } else if without_words(&zeta_parse::decode_source(&read)) {
            None
        } else {
            Some(Origin::Idle)
        };
        let runs = sh.keep_input(&line, newline, origin, &mut self.fds, &mut display)?;
        if sh.jump.is_some_and(Jump::exits) {
            return Ok(InputResult::Exit);
        }
        if action == Action::Print {
            sh.pass_line(&self.fds);
            return Ok(InputResult::Print(line.into_owned()));
        }
        if changed {
            display(Progress::Line(&line))?;
        }
        if !runs || script.list.is_empty() {
            let result = sh.pass_line(&self.fds);
            let ended = eof && script.list.is_empty();
            return Ok(match result {
                InputResult::Complete if ended => InputResult::End,
                result => result,
            });
        }
        if answer == correction::Answer::Abandon {
            return Ok(sh.pass_line(&self.fds));
        }
        display(Progress::Run)?;
        let revision = sh.fd_revision;
        sh.preexec(&line, &script, source.encoding(), &self.fds);
        sh.update_descriptors(revision, &mut self.fds);
        if matches!(sh.jump, Some(Jump::Exit | Jump::ExpansionExit)) {
            return Ok(InputResult::Exit);
        }
        let mut nested = Shell {
            script: &script,
            source: &source,
            line_index: None,
            first_line: 1,
            parse_options: options,
            encoding: source.encoding(),
            name: sh.name,
            state: ShellState::Borrowed(&mut sh.state),
            widget_refresh: None,
        };
        nested.list_in_place(&script.list, &mut self.fds);
        nested.job_warning_delay = nested.job_warning_delay.saturating_sub(1);
        nested.finish_history_event();
        sh.update_descriptors(revision, &mut self.fds);
        sh.history_settings();
        if matches!(sh.jump, Some(Jump::Exit | Jump::ExpansionExit)) {
            return Ok(InputResult::Exit);
        }
        sh.append_timed_history(&self.fds);
        sh.jump = None;
        // SINGLE_COMMAND: the shell ends after the first command it reads.
        Ok(if sh.options.contains_id(opt!("singlecommand")) {
            InputResult::Exit
        } else {
            InputResult::Complete
        })
    }
    /// ^C took back a line of which `read` was accepted at earlier prompts. The
    /// history keeps that much, unless its first word is unfinished.
    pub(crate) fn abandon(
        &mut self,
        read: &[u8],
        mut display: impl FnMut(Progress<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        let sh = &mut self.shell;
        sh.prompt_context.clear();
        if read.trim_ascii().is_empty() {
            return Ok(());
        }
        let line = read.strip_suffix(b"\n").unwrap_or(read);
        let cwd = sh.cwd.clone();
        let expansion = if sh.options.contains_id(opt!("banghist")) {
            let comments = sh.options.contains_id(opt!("interactivecomments"));
            let failed = &mut Vec::new();
            let result = sh.history.expand_input(line, false, &cwd, comments, failed);
            result.ok()
        } else {
            None
        };
        let line = expansion.map_or_else(|| line.to_vec(), |expansion| expansion.line);
        let line = sh.stored_text(&line);
        let typed = [&line, b"\n".as_slice()].concat();
        let origin = idle_line(&typed, typed.len());
        sh.keep_input(&line, true, origin, &mut self.fds, &mut display)?;
        sh.pass_line(&self.fds);
        Ok(())
    }
    pub fn close(self) -> io::Result<i32> {
        self.close_at(platform::system_files())
    }

    /// Close a session whose input ended with `result`. When a terminal can no
    /// longer be read the last hooks see the status 1.
    pub fn close_after(mut self, result: io::Result<()>) -> io::Result<i32> {
        if result.is_err() && !self.exited() {
            self.shell.last = 1;
        }
        let status = self.close();
        result.and(status)
    }

    fn close_at(mut self, etc: &Path) -> io::Result<i32> {
        // The order of zsh's zexit: a slow or failing logout file or hook
        // cannot cost the history.
        self.shell.end_input();
        // The end of the input and HUP come together when a terminal closes.
        if !self.shell.hung_up
            && self
                .stdin()
                .is_ok_and(|file| platform::terminal_gone(&file))
        {
            signals::await_hangup();
        }
        if signals::hangup_pending() {
            self.shell.pending_signals(&self.fds);
        }
        self.shell.hangup_jobs(&self.fds);
        // With -f zsh keeps incremental writes as-is at EOF. An
        // explicit fc -P still saves and compacts its history normally.
        if self.shell.options.contains_id(opt!("interactive"))
            && !self.shell.options.contains_id(opt!("norcs"))
        {
            while !self.shell.history_stack.is_empty() {
                self.shell.pop_history(&self.fds);
            }
            self.shell.save_history(&self.fds);
        }
        self.shell.exit_files(&mut self.fds, etc)?;
        self.fds.clear();
        self.shell.close_redirections()?;
        Ok(self.shell.last)
    }
}

/// Reads a terminal's columns and rows. None without a terminal.
pub(super) type WindowSource = fn() -> Option<(usize, usize)>;

/// What a submitted line does next, for the terminal.
pub(crate) enum Progress<'a> {
    /// Functions of the user see the line before it runs.
    Hook,
    /// History expansion made this of the line.
    Line(&'a [u8]),
    /// The line runs.
    Run,
}

pub struct SessionOptions {
    startup: StartupOptions,
    pub no_cache: bool,
    pub posix_builtins: Option<bool>,
    pub sh_word_split: Option<bool>,
    /// Other `-o NAME` (true) and `+o NAME` (false) options, in order.
    pub options: Vec<(String, bool)>,
    login: bool,
    rcs: bool,
    global_rcs: bool,
    process_name: Option<std::ffi::OsString>,
    pub command_stdin: bool,
    /// Where the shell reads its terminal's size.
    pub(super) window: WindowSource,
}

impl StartupOptions {
    pub fn session(self, login: bool, rcs: bool, global_rcs: bool) -> SessionOptions {
        SessionOptions {
            startup: self,
            no_cache: false,
            posix_builtins: None,
            sh_word_split: None,
            options: Vec::new(),
            login,
            rcs,
            global_rcs,
            process_name: None,
            command_stdin: false,
            window: zle::Console::window,
        }
    }
}

impl SessionOptions {
    pub fn with_process_name(mut self, name: &OsStr) -> Self {
        self.process_name = Some(name.to_owned());
        self
    }

    pub fn start_input(
        self,
        ignore_space: bool,
        interactive: bool,
        args: &[std::ffi::OsString],
    ) -> io::Result<Interactive> {
        Interactive::start_input(ignore_space, self, interactive, args)
    }

    fn apply_input(
        self,
        shell: &mut Shell<'_>,
        fds: &Descriptors,
        interactive: bool,
        stdin: bool,
        monitor_default: bool,
    ) -> io::Result<()> {
        self.apply_with_monitor_default(shell, fds, monitor_default)?;
        for (option, enabled) in [
            (opt!("interactive"), interactive),
            (opt!("hashdirs"), interactive),
            (opt!("shinstdin"), stdin),
        ] {
            if enabled {
                shell.options.insert_id(option);
            } else {
                shell.options.remove_id(option);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn apply(self, shell: &mut Shell<'_>, fds: &Descriptors) -> io::Result<()> {
        self.apply_with_monitor_default(shell, fds, false)
    }

    fn apply_with_monitor_default(
        self,
        shell: &mut Shell<'_>,
        fds: &Descriptors,
        monitor_default: bool,
    ) -> io::Result<()> {
        shell.no_cache = self.no_cache;
        if platform::privileged() {
            shell.options.insert_id(opt!("privileged"));
        }
        self.startup.apply(shell, fds)?;
        if monitor_default {
            shell.options.insert_id(opt!("monitor"));
        }
        for (name, value) in [
            ("posixbuiltins", self.posix_builtins),
            ("shwordsplit", self.sh_word_split),
        ] {
            let Some(enabled) = value else { continue };
            shell
                .option(name, enabled, fds)
                .map_err(|e| io::Error::other(e.message))?;
        }
        for (name, enabled) in &self.options {
            let (key, invert) = builtins::option_key(name);
            if key == "privileged" && *enabled == invert && !shell.drop_privileges(fds, 0) {
                // The shell has said why, and starts with the option on.
                continue;
            }
            // Only the command line may turn this one on.
            if builtins::option_key(name) == ("singlecommand", false) {
                if *enabled {
                    shell.options.insert_id(opt!("singlecommand"));
                }
                continue;
            }
            // MONITOR is a request until CLI startup checks for a controlling tty.
            shell
                .option_with_tty(name, *enabled, fds, || true)
                .map_err(|e| io::Error::other(e.message))?;
        }
        shell.leave_out_imports();
        if self.login {
            shell.options.insert_id(opt!("login"));
        }
        if !self.rcs {
            shell.options.insert_id(opt!("norcs"));
        }
        if !self.global_rcs {
            shell.options.remove_id(opt!("globalrcs"));
        }
        Ok(())
    }

    /// Run the command string of the standalone CLI process.
    pub fn execute(
        self,
        source: &zeta_parse::DecodedSource<'_>,
        name: &str,
        args: &[std::ffi::OsString],
        interactive: bool,
        input: CliInput,
    ) -> io::Result<i32> {
        let process_name = (self.command_stdin
            || matches!(input, CliInput::Stdin | CliInput::CommandWithProcessName))
        .then(|| self.process_name.clone().or_else(|| env::args_os().next()))
        .flatten();
        let argzero = process_name.as_deref().map(|s| s.to_string_lossy());
        let state = new_runtime(argzero.as_deref().unwrap_or(name), start_directory(), args);
        let input_parameter = match input {
            CliInput::Command | CliInput::CommandWithProcessName => Some((
                "ZSH_EXECUTION_STRING",
                word::bytes(source, source.encoding()),
            )),
            CliInput::Script => Some(("ZSH_SCRIPT", name.as_bytes().to_vec())),
            CliInput::Stdin => None,
        };
        let (mut state, fds, _terminal) =
            self.start_cli(state, name, interactive, input_parameter, true, || {
                platform::start_monitor(interactive)
            })?;
        state.file_input = input == CliInput::Script;
        if matches!(input, CliInput::Command | CliInput::CommandWithProcessName) {
            state.eval_context = vec!["cmdarg".into()];
        }
        Self::finish_command(
            source,
            name,
            interactive,
            &mut state,
            fds,
            platform::system_files(),
        )
    }

    /// Load a script operand after startup files have set PATH and options.
    /// The inspector can finish early for syntax checking or AST output.
    pub fn execute_file(
        self,
        argv0: &OsStr,
        file: &OsStr,
        args: &[std::ffi::OsString],
        interactive: bool,
        inspect: Option<
            impl FnOnce(
                &Script<'_>,
                &zeta_parse::DecodedSource<'_>,
                &str,
            ) -> std::result::Result<i32, (u8, String)>,
        >,
    ) -> std::result::Result<i32, (u8, String)> {
        let io_error = |e: io::Error| (1, e.to_string());
        let name = file.to_string_lossy();
        let state = new_runtime(&name, start_directory(), args);
        let (mut state, fds, _terminal) = self
            .start_cli(
                state,
                &name,
                interactive,
                Some(("ZSH_SCRIPT", file.as_encoded_bytes().to_vec())),
                inspect.is_none(),
                || platform::start_monitor(interactive),
            )
            .map_err(io_error)?;
        if matches!(state.jump, Some(Jump::Exit | Jump::ExpansionExit)) {
            return Self::finish_cli(
                &EMPTY,
                "",
                &name,
                interactive,
                &mut state,
                fds,
                platform::system_files(),
            )
            .map_err(io_error);
        }
        let missing = || {
            let executable = word::directory_bytes(Path::new(argv0));
            let executable = String::from_utf8_lossy(&executable);
            let message = format!("{executable}: can't open input file: {name}");
            (127, zeta_lex::nice_text(&message).into_owned())
        };
        let path = if state.options.contains_id(opt!("pathscript")) {
            state.variables.get("PATH").map_or_else(
                || {
                    state
                        .environment
                        .get("PATH")
                        .map_or_else(Vec::new, |p| p.as_encoded_bytes().to_vec())
                },
                |p| p.data.clone().scalar(),
            )
        } else {
            Vec::new()
        };
        #[cfg(windows)]
        let path = {
            let mut path = path;
            commands::normalize_path_list(&mut path);
            path
        };
        let search_path = word::native(&path)
            .ok()
            .filter(|p| !p.is_empty())
            .into_iter()
            .flat_map(env::split_paths);
        let path = if state.named_descriptor(file, &fds).is_some() {
            file.into()
        } else {
            commands::script_path(&state.place(), file, search_path).ok_or_else(missing)?
        };
        let file = state
            .open_to_read(file, &path, &fds)
            .map_err(|_| missing())?;
        let mut text = ScriptText::open(file).map_err(|_| missing())?;
        if let Some(inspect) = inspect {
            let source = text.decoded();
            let options = state.parser_options();
            let script = zeta_parse::parse_with(&source, options)
                .map_err(|e| (1, e.diagnostic(&name, &source, true)))?;
            return inspect(&script, &source, &name);
        }
        Self::finish_file(&mut text, &name, &mut state, fds, platform::system_files())
            .map_err(io_error)
    }

    pub(super) fn start_cli<T>(
        self,
        mut state: Runtime,
        name: &str,
        interactive: bool,
        input_parameter: Option<(&str, Vec<u8>)>,
        run_startup: bool,
        start_monitor: impl FnOnce() -> io::Result<Option<T>>,
    ) -> io::Result<(Runtime, Descriptors, Option<T>)> {
        let mut fds = platform::inherited()?;
        let mut shell = Shell {
            script: &EMPTY,
            source: "",
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding: SourceEncoding::Utf8,
            name,
            state: ShellState::Borrowed(&mut state),
            widget_refresh: None,
        };
        shell.own_process_ids();
        shell.stand_here();
        let window = self.window;
        let stdin = self.command_stdin || input_parameter.is_none();
        self.apply_input(
            &mut shell,
            &fds,
            interactive,
            stdin,
            interactive && run_startup,
        )?;
        shell.worker = platform::own_program();
        shell.host = Some(Default::default());
        shell.owns_process = true;
        let terminal = if run_startup {
            let terminal = shell.acquire_job_terminal(start_monitor)?;
            shell.start_window(window());
            shell.window_source = Some(window);
            terminal
        } else {
            None
        };
        if interactive && run_startup {
            shell.initialize_signals()?;
        }
        Self::set_input_parameter(&mut shell, &fds, input_parameter)?;
        if run_startup {
            shell.startup_files(&mut fds, platform::system_files())?;
            if shell.jump == Some(Jump::EndInput) {
                shell.jump = Some(Jump::ExpansionExit);
            }
        }
        Ok((state, fds, terminal))
    }

    fn set_input_parameter(
        shell: &mut Shell<'_>,
        fds: &Descriptors,
        input_parameter: Option<(&str, Vec<u8>)>,
    ) -> io::Result<()> {
        if let Some((key, value)) = input_parameter {
            let mut p = shell.current(key);
            p.data = Data::Scalar(value);
            shell
                .store_param(key, p, fds)
                .map_err(|e| io::Error::other(e.message))?;
        }
        Ok(())
    }

    /// Run a script file and end the shell.
    pub(super) fn finish_file(
        text: &mut ScriptText,
        name: &str,
        state: &mut Runtime,
        mut fds: Descriptors,
        etc: &Path,
    ) -> io::Result<i32> {
        state.file_input = true;
        let mut shell = Shell {
            script: &EMPTY,
            source: "",
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding: SourceEncoding::Utf8,
            name,
            state: ShellState::Borrowed(state),
            widget_refresh: None,
        };
        if !shell.exits() {
            let end = shell.run_file(text, None, name, &mut fds)?;
            if end.failed && shell.last == 0 {
                shell.last = 1;
            }
        }
        // The end of the file is an `exit` on the line after it.
        if !shell.called_exit() {
            let line = std::mem::replace(&mut shell.line, text.line());
            shell.end_jobs(&fds);
            shell.line = line;
        }
        shell.end_input();
        shell.end_cli(fds, etc)
    }

    /// Run a command string and end the shell. The startup files have settled
    /// the options and aliases that count for the whole text.
    pub(super) fn finish_command(
        source: &zeta_parse::DecodedSource<'_>,
        name: &str,
        interactive: bool,
        state: &mut Runtime,
        fds: Descriptors,
        etc: &Path,
    ) -> io::Result<i32> {
        if matches!(state.jump, Some(Jump::Exit | Jump::ExpansionExit)) {
            return Self::finish_cli(&EMPTY, "", name, interactive, state, fds, etc);
        }
        let encoding = source.encoding();
        let shell = Shell {
            script: &EMPTY,
            source: "",
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding,
            name,
            state: ShellState::Borrowed(state),
            widget_refresh: None,
        };
        if shell.options.contains_id(opt!("verbose")) {
            shell.show_input(&format!("{}\n", &**source), encoding, &fds);
        }
        let expanded = if shell.has_aliases(source) {
            alias_scan::expand(&shell, source, encoding, (name, 1))
        } else {
            Ok(None)
        };
        let options = shell.parser_options();
        let failure = match expanded {
            Ok(expanded) => {
                let input = EventSource(expanded.as_deref().unwrap_or(source), encoding);
                match zeta_parse::parse_with(&input, options) {
                    Ok(script) => {
                        return Self::finish_cli(
                            &script,
                            &input,
                            name,
                            interactive,
                            state,
                            fds,
                            etc,
                        );
                    }
                    Err(error) => error.diagnostic(name, input.0, true),
                }
            }
            Err(error) => format!("{name}:1: {}", error.message),
        };
        if let Ok(mut err) = platform::file(&fds, 2) {
            let _ = writeln!(err, "{failure}");
        }
        state.last = 1;
        Self::finish_cli(&EMPTY, "", name, interactive, state, fds, etc)
    }

    fn finish_cli(
        script: &Script<'_>,
        source: &(impl ParseSource + ?Sized),
        name: &str,
        interactive: bool,
        state: &mut Runtime,
        mut fds: Descriptors,
        etc: &Path,
    ) -> io::Result<i32> {
        // Noninteractive shells never source logout files.
        if !interactive {
            return Ok(run_with(script, source, name, state, fds, false).last);
        }
        let (src, encoding) = source.source();
        let mut shell = Shell {
            script,
            source: src,
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding,
            name,
            state: ShellState::Borrowed(state),
            widget_refresh: None,
        };
        if !script.list.is_empty() && !shell.exits() {
            let revision = shell.fd_revision;
            let options = shell.parser_options();
            let result =
                shell.evaluate_script_in_place(script, source, name, &mut fds, Some(1), options);
            shell.last = match result {
                Ok(status) => status,
                Err(err) => shell.report_at(err, &fds, 1),
            };
            shell.update_descriptors(revision, &mut fds);
        }
        shell.end_cli(fds, etc)
    }
}

impl Shell<'_> {
    pub(super) fn exits(&self) -> bool {
        self.jump.is_some_and(Jump::exits)
    }

    fn end_cli(&mut self, mut fds: Descriptors, etc: &Path) -> io::Result<i32> {
        self.exit_files(&mut fds, etc)?;
        drop(fds);
        Ok(if self.close_redirections().is_err() {
            1
        } else {
            self.last
        })
    }
}

/// Run `source` as the script file `name`.
#[cfg(test)]
pub(crate) fn run_script(source: &str, name: &str, state: &mut Runtime, fds: Descriptors) -> i32 {
    let mut text = ScriptText::new(source.as_bytes().to_vec());
    SessionOptions::finish_file(&mut text, name, state, fds, Path::new("no-etc")).unwrap()
}

#[cfg(test)]
pub(crate) fn run_script_file(
    file: std::fs::File,
    name: &str,
    state: &mut Runtime,
    fds: Descriptors,
) -> i32 {
    let mut text = ScriptText::open(file).unwrap();
    SessionOptions::finish_file(&mut text, name, state, fds, Path::new("no-etc")).unwrap()
}

/// Run `source` as `zsh -c` does.
#[cfg(test)]
pub(crate) fn run_command(source: &str, name: &str, state: &mut Runtime, fds: Descriptors) -> i32 {
    state.eval_context = vec!["cmdarg".into()];
    let source = zeta_parse::decode_source(source.as_bytes());
    let etc = Path::new("no-etc");
    SessionOptions::finish_command(&source, name, false, state, fds, etc).unwrap()
}

#[cfg(test)]
#[path = "tests/monitor_ic.rs"]
mod monitor_ic_tests;

#[cfg(test)]
#[path = "tests/stdin_parse_error.rs"]
mod stdin_parse_error_tests;

#[cfg(test)]
#[path = "tests/startup_differential.rs"]
mod startup_differential;
