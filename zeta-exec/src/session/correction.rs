// SPDX-License-Identifier: BSD-3-Clause
// Follows zsh Src/utils.c (spckword and spdist). Paul Falstad's notice applies.
// See THIRD-PARTY-NOTICES.md.
use super::*;
use std::{
    cell::OnceCell,
    collections::BTreeSet,
    io::{IsTerminal, Read},
};
use zle::{Console, Input, Terminal};

// Keep accepted spellings alive for the parsed command. Only replace literal
// words, so a directory entry cannot introduce shell syntax or expansions.
#[derive(Default)]
pub(super) struct Candidates {
    commands: OnceCell<BTreeSet<String>>,
    files: OnceCell<BTreeSet<String>>,
}

fn literal(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

// Keyboard layouts in rows of fourteen keys, so that a key's neighbours are
// at fixed offsets (Src/utils.c, spdist). NUL stands for a place without a key.
const EDGE: &str = "\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
const QWERTY: [&str; 8] = [
    "\x001234567890-=\0",
    "\0qwertyuiop[]\0",
    "\0asdfghjkl;'\0\0",
    "\0zxcvbnm,./\0\0\0",
    "\0!@#$%^&*()_+\0",
    "\0QWERTYUIOP{}\0",
    "\0ASDFGHJKL:\"\0\0",
    "\0ZXCVBNM<>?\0\0\0",
];
const DVORAK: [&str; 8] = [
    "\x001234567890[]\0",
    "\0',.pyfgcrl/=\0",
    "\0aoeuidhtns-\0\0",
    "\0;qjkxbmwvz\0\0\0",
    "\0!@#$%^&*(){}\0",
    "\0\"<>PYFGCRL?+\0",
    "\0AOEUIDHTNS_\0\0",
    "\0:QJKXBMWVZ\0\0\0",
];
const TOO_FAR: usize = 200;

fn neighbours(key: char, typed: char, dvorak: bool) -> Option<bool> {
    let rows = if dvorak { &DVORAK } else { &QWERTY };
    // The two halves of the layout have a blank row around them.
    let keys: Vec<char> = [&[EDGE][..], &rows[..4], &[EDGE], &rows[4..], &[EDGE]]
        .concat()
        .concat()
        .chars()
        .collect();
    let at = keys.iter().position(|&k| k == key)?;
    Some(
        [-15, -14, -13, -1, 1, 13, 14, 15]
            .iter()
            .any(|step| keys.get(at.wrapping_add_signed(*step)) == Some(&typed)),
    )
}

/// How many mistakes separate a name from what was typed, as zsh's spdist
/// counts them. DVORAK says which keys are next to each other.
fn distance(name: &[char], typed: &[char], threshold: usize, dvorak: bool) -> usize {
    if name == typed {
        return 0;
    }
    let lower = |s: &[char]| s.iter().flat_map(|c| c.to_lowercase()).collect::<Vec<_>>();
    if lower(name) == lower(typed) {
        return 1;
    }
    if threshold == 0 {
        return TOO_FAR;
    }
    let same = name.iter().zip(typed).take_while(|(a, b)| a == b).count();
    let (name, typed) = (&name[same..], &typed[same..]);
    let rest = |name: &[char], typed: &[char]| distance(name, typed, threshold - 1, dvorak);
    let (&[a, ref after @ ..], &[b, ref left @ ..]) = (name, typed) else {
        // One word ends where the other has a letter more.
        return if name.len() + typed.len() == 1 {
            2
        } else {
            TOO_FAR
        };
    };
    if after.first() == Some(&b) && left.first() == Some(&a) {
        return rest(&after[1..], &left[1..]) + 1;
    }
    if after.first() == Some(&b) {
        return rest(after, typed) + 2;
    }
    if left.first() == Some(&a) {
        return rest(name, left) + 2;
    }
    if after.first() == left.first() {
        return match neighbours(a, b, dvorak) {
            None => rest(after, left) + 1,
            Some(true) => rest(after, left) + 2,
            Some(false) => TOO_FAR,
        };
    }
    TOO_FAR
}

fn nearest<'n>(
    names: &'n BTreeSet<String>,
    typed: &str,
    dvorak: bool,
    mut ignored: impl FnMut(&str) -> bool,
) -> Option<&'n String> {
    let letters: Vec<_> = typed.chars().collect();
    let threshold = typed.len() / 4 + 1;
    names
        .iter()
        .map(|name| {
            let name_letters: Vec<_> = name.chars().collect();
            (distance(&name_letters, &letters, threshold, dvorak), name)
        })
        .filter(|(far, name)| *far <= 100 && !ignored(name))
        .min_by_key(|(far, _)| *far)
        .map(|(_, name)| name)
}

/// What becomes of the line after a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Correct,
    Keep,
    /// `a`: the line goes into the history and does not run.
    Abandon,
    /// `e`: the line comes back into the editor.
    Edit,
    /// ^C, or the terminal has gone.
    Interrupt,
}

impl Answer {
    /// None for a key that answers nothing.
    fn from_key(key: u8) -> Option<Self> {
        Some(match key {
            b'y' | b'Y' => Self::Correct,
            b'n' | b'N' | b'\r' | b'\n' => Self::Keep,
            b'a' => Self::Abandon,
            b'e' => Self::Edit,
            _ => return None,
        })
    }
}

/// Ask at the terminal. One key answers. Any other but `nyae` and Enter rings.
/// `interrupted` is asked at ^C, and between the keys because ^C can come as a
/// signal.
fn ask(
    term: &mut dyn Terminal,
    question: &str,
    beep: bool,
    mut interrupted: impl FnMut(bool) -> bool,
) -> io::Result<Answer> {
    // What is typed already is for the next line and answers nothing.
    let (buffered, arrived) = term.pending_input();
    if buffered.saturating_add(arrived()) != 0 {
        return Ok(Answer::Keep);
    }
    let bell = if beep { b"\x07".as_slice() } else { b"" };
    term.bracketed_paste(false);
    term.enter()?;
    term.write(question.as_bytes())?;
    term.write(bell)?;
    let answer = loop {
        let key = term.read(Some(std::time::Duration::from_millis(100)))?;
        if interrupted(key == Input::Byte(3)) || key == Input::Eof {
            break Answer::Interrupt;
        }
        if let Input::Byte(key) = key {
            match Answer::from_key(key) {
                Some(answer) => break answer,
                None => term.write(bell)?,
            }
        }
    };
    term.write(match answer {
        Answer::Correct => b"y\r\n",
        Answer::Keep => b"n\r\n",
        Answer::Abandon => b"a\r\n",
        Answer::Edit => b"e\r\n",
        Answer::Interrupt => b"\r\n",
    })?;
    term.restore()?;
    Ok(answer)
}

/// Where the input is no terminal, a line that starts with the key answers.
fn read_answer(fds: &Descriptors, question: &str) -> io::Result<Answer> {
    let mut input = platform::file(fds, 0)?;
    write!(platform::file(fds, 2)?, "{question}")?;
    let mut byte = [0];
    if input.read(&mut byte)? == 0 {
        return Ok(Answer::Keep);
    }
    let answer = Answer::from_key(byte[0]).unwrap_or(Answer::Keep);
    while byte[0] != b'\n' && input.read(&mut byte)? != 0 {}
    Ok(answer)
}

/// Where the word `old` of a line stands: at `at`, or else at the next place
/// from `from` on.
fn place_of(line: &[u8], at: Option<usize>, from: usize, old: &str) -> Option<usize> {
    let part = |b: &u8| b.is_ascii_alphanumeric() || *b >= 0x80 || b"_-./".contains(b);
    let old = old.as_bytes();
    at.filter(|&at| line[at.min(line.len())..].starts_with(old))
        .or_else(|| {
            // An alias is in the way. The word need not be in the line.
            (from..line.len()).find(|&at| {
                line[at..].starts_with(old)
                    && !line[..at].last().is_some_and(part)
                    && !line.get(at + old.len()).is_some_and(part)
            })
        })
}

impl Shell<'_> {
    /// Ask whether `new` was meant (SPROMPT).
    fn ask_for_word(&mut self, old: &str, new: &str, fds: &Descriptors) -> io::Result<Answer> {
        let mut text = String::new();
        let prompt = self.get("SPROMPT").map(|p| p.scalar().to_vec());
        let prompt = String::from_utf8_lossy(prompt.as_deref().unwrap_or_default());
        let mut chars = prompt.chars();
        while let Some(c) = chars.next() {
            // Neither word has a character that means something in a prompt.
            match (c, (c == '%').then(|| chars.next()).flatten()) {
                (_, Some('R')) => text.push_str(old),
                (_, Some('r')) => text.push_str(new),
                (c, next) => {
                    text.push(c);
                    text.extend(next);
                }
            }
        }
        let question = self.expand_prompt(text, fds);
        if platform::file(fds, 0).is_ok_and(|input| input.is_terminal()) {
            let beep = self.options.contains_id(opt!("beep"));
            return ask(&mut Console::default(), &question, beep, |key| {
                if key {
                    self.interrupt_key(fds);
                } else if self.interrupt_waits() {
                    self.pending_signals(fds);
                }
                self.jump.is_some()
            });
        }
        read_answer(fds, &question)
    }

    /// The names that CORRECT_IGNORE or CORRECT_IGNORE_FILE leaves out.
    fn uncorrected(&mut self, parameter: &str, name: &str, fds: &Descriptors) -> bool {
        self.get(parameter).is_some_and(|pattern| {
            self.match_pattern_source(&pattern.scalar(), name.as_bytes(), fds)
                .unwrap_or(false)
        })
    }

    /// ZLE applies the correction without the interactive shell's confirmation.
    pub(crate) fn spelling_candidate(&self, typed: &str, command: bool) -> Option<String> {
        if typed.len() > 256 {
            return None;
        }
        let dvorak = self.options.contains("dvorak");
        if let Some(parameter) = typed.strip_prefix('$') {
            if !literal(parameter) {
                return None;
            }
            let names = self
                .parameter_names()
                .into_iter()
                .map(str::to_owned)
                .collect();
            return nearest(&names, parameter, dvorak, |_| false)
                .filter(|n| *n != parameter)
                .map(|n| format!("${n}"));
        }
        // Correct each path component against the directory resolved so
        // far. Never insert shell syntax from an unquoted directory entry.
        if typed.contains('/') {
            let mut dir = self.cwd.clone();
            let mut result = Vec::new();
            let mut parts = typed.split('/').peekable();
            while let Some(part) = parts.next() {
                if part.is_empty() {
                    if result.is_empty() {
                        dir = std::path::PathBuf::from(std::path::MAIN_SEPARATOR_STR);
                    }
                    result.push(String::new());
                    continue;
                }
                if !literal(part) {
                    return None;
                }
                let next = if dir.join(part).exists() {
                    part.to_owned()
                } else {
                    let names = dir
                        .read_dir()
                        .ok()?
                        .take(16384)
                        .flatten()
                        .filter(|e| parts.peek().is_none() || e.path().is_dir())
                        .filter_map(|e| e.file_name().into_string().ok())
                        .filter(|s| literal(s) && s != "." && s != "..")
                        .collect();
                    nearest(&names, part, dvorak, |_| false)?.clone()
                };
                dir.push(&next);
                result.push(next);
            }
            let corrected = result.join("/");
            return (corrected != typed).then_some(corrected);
        }
        if !literal(typed) {
            return None;
        }
        let candidates = Candidates::default();
        let mut names = candidates.files(self).clone();
        if command {
            names.extend(candidates.commands(self).iter().cloned());
            names.extend(
                self.aliases
                    .keys()
                    .chain(self.global_aliases.keys())
                    .filter_map(|s| std::str::from_utf8(s).ok())
                    .filter(|s| literal(s))
                    .map(str::to_owned),
            );
        }
        nearest(&names, typed, dvorak, |_| false)
            .filter(|s| *s != typed)
            .cloned()
    }
}

impl Candidates {
    fn commands(&self, sh: &Shell<'_>) -> &BTreeSet<String> {
        self.commands.get_or_init(|| {
            let paths = sh.command_paths();
            builtins::BUILTINS
                .iter()
                .copied()
                .chain(sh.modules.builtin_names())
                .filter(|name| !sh.disabled.builtins.contains(name.as_bytes()))
                .chain(
                    sh.functions
                        .keys()
                        .chain(paths.keys())
                        .filter_map(|key| std::str::from_utf8(key).ok()),
                )
                .filter(|s| literal(s))
                .map(str::to_owned)
                .collect()
        })
    }

    fn files(&self, sh: &Shell<'_>) -> &BTreeSet<String> {
        self.files.get_or_init(|| {
            sh.cwd
                .read_dir()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .filter(|s| literal(s))
                .collect()
        })
    }

    /// Ask about the words of `source` that name nothing. `line` is what was
    /// typed for it, and gets the corrections too. The answer is the last one:
    /// after another than yes or no nothing more is asked.
    pub(super) fn correct<'a>(
        &'a self,
        sh: &mut Shell<'_>,
        list: &mut List<'a>,
        source: &str,
        line: &mut Vec<u8>,
        fds: &Descriptors,
    ) -> io::Result<Answer> {
        let all = sh.options.contains_id(opt!("correctall"));
        if !all && !sh.options.contains_id(opt!("correct")) {
            return Ok(Answer::Keep);
        }
        let as_typed = source.as_bytes().trim_ascii_end() == line.trim_ascii_end();
        // How much longer the line has become, and where to look on in it.
        let (mut longer, mut from) = (0, 0);
        // Visit compound commands in input order, once even for loop bodies.
        let mut pending = Vec::new();
        push_list(&mut pending, list);
        while let Some(cmd) = pending.pop() {
            match &mut cmd.form {
                Form::Simple(parts) => {
                    let mut head = true;
                    for part in parts {
                        if let Part::Precommand(p) = part
                            && p.replace("\\\n", "") == "nocorrect"
                        {
                            // Leave the options visible and unchanged.
                            return Ok(Answer::Keep);
                        }
                        let Part::Word(word) = part else { continue };
                        let command = std::mem::take(&mut head);
                        if !command && !all {
                            break;
                        }
                        // A name of one letter is never taken for another.
                        if !literal(word) || word.len() < 2 || *word == "in" {
                            continue;
                        }
                        let names = if command {
                            self.commands(sh)
                        } else {
                            self.files(sh)
                        };
                        if names.contains(*word) || command && sh.cwd.join(&**word).exists() {
                            continue;
                        }
                        let parameter = match command {
                            true => "CORRECT_IGNORE",
                            false => "CORRECT_IGNORE_FILE",
                        };
                        let dvorak = sh.options.contains_id(opt!("dvorak"));
                        let ignored = |name: &str| sh.uncorrected(parameter, name, fds);
                        let Some(new) = nearest(names, word, dvorak, ignored) else {
                            continue;
                        };
                        let at = (word.as_ptr() as usize)
                            .checked_sub(source.as_ptr() as usize)
                            .and_then(|at| at.checked_add_signed(longer))
                            .filter(|_| as_typed);
                        let place = place_of(line, at, from, word);
                        match sh.ask_for_word(word, new, fds)? {
                            Answer::Correct => {
                                if let Some(place) = place {
                                    line.splice(place..place + word.len(), new.bytes());
                                    from = place + new.len();
                                }
                                longer += new.len() as isize - word.len() as isize;
                                *word = new;
                            }
                            Answer::Keep => {}
                            Answer::Interrupt => {
                                // No more of the line has been read.
                                if let Some(place) = place {
                                    line.truncate(place + word.len());
                                }
                                return Ok(Answer::Interrupt);
                            }
                            answer => return Ok(answer),
                        }
                    }
                }
                Form::If {
                    branches,
                    otherwise,
                } => {
                    if let Some(body) = otherwise {
                        push_list(&mut pending, body);
                    }
                    for (condition, body) in branches.iter_mut().rev() {
                        push_list(&mut pending, body);
                        push_list(&mut pending, condition);
                    }
                }
                Form::While {
                    condition, body, ..
                } => {
                    push_list(&mut pending, body);
                    push_list(&mut pending, condition);
                }
                Form::Repeat { body, .. }
                | Form::For { body, .. }
                | Form::Select { body, .. }
                | Form::Group(body)
                | Form::Subshell(body) => push_list(&mut pending, body),
                Form::Case { arms, .. } => {
                    for arm in arms.iter_mut().rev() {
                        push_list(&mut pending, &mut arm.body);
                    }
                }
                Form::Always { body, cleanup } => {
                    push_list(&mut pending, cleanup);
                    push_list(&mut pending, body);
                }
                Form::Time(Some(pipe)) => pending.extend(pipe.commands.iter_mut().rev()),
                // Function definitions are saved for later evaluation.
                Form::Function { .. } | Form::Time(None) | Form::Arithmetic(_) | Form::Test(_) => {}
            }
        }
        Ok(Answer::Keep)
    }
}

fn push_list<'a, 's>(pending: &mut Vec<&'a mut Command<'s>>, list: &'a mut List<'s>) {
    for item in list.iter_mut().rev() {
        for (_, pipe) in item.rest.iter_mut().rev() {
            pending.extend(pipe.commands.iter_mut().rev());
        }
        pending.extend(item.first.commands.iter_mut().rev());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As zsh 5.9.3 offers with CORRECT for these commands, DVORAK off and on.
    #[test]
    fn the_keyboard_layout_decides_which_letters_are_easily_mistaken() {
        let names = BTreeSet::from(["print".to_owned(), "true".to_owned()]);
        for (typed, qwerty, dvorak) in [
            ("pront", true, false),
            ("prlnt", true, false),
            ("prunt", true, true),
            ("prdnt", false, true),
            ("prgnt", false, false),
            ("prinr", true, true),
            ("prnit", true, true),
        ] {
            for (layout, found) in [(false, qwerty), (true, dvorak)] {
                let got = nearest(&names, typed, layout, |_| false).map(String::as_str);
                assert_eq!(got, found.then_some("print"), "{typed} {layout}");
            }
        }
    }
}
