// SPDX-License-Identifier: BSD-3-Clause
// Follows zsh Src/utils.c (spckword and spdist). Paul Falstad's notice applies.
// See THIRD-PARTY-NOTICES.md.
use super::*;
use std::{cell::OnceCell, collections::BTreeSet, io::Read};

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

fn nearest<'n>(names: &'n BTreeSet<String>, typed: &str, dvorak: bool) -> Option<&'n String> {
    let letters: Vec<_> = typed.chars().collect();
    let threshold = typed.len() / 4 + 1;
    names
        .iter()
        .map(|name| {
            let name_letters: Vec<_> = name.chars().collect();
            (distance(&name_letters, &letters, threshold, dvorak), name)
        })
        .filter(|(far, _)| *far <= 100)
        .min_by_key(|(far, _)| *far)
        .map(|(_, name)| name)
}

fn confirm(fds: &Descriptors, old: &str, new: &str) -> io::Result<bool> {
    let mut input = platform::file(fds, 0)?;
    write!(
        platform::file(fds, 2)?,
        "zsh: correct '{old}' to '{new}' [yn]? "
    )?;
    let mut byte = [0];
    if input.read(&mut byte)? == 0 {
        return Ok(false);
    }
    let yes = matches!(byte[0], b'y' | b'Y');
    while byte[0] != b'\n' && input.read(&mut byte)? != 0 {}
    Ok(yes)
}

impl Shell<'_> {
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
            return nearest(&names, parameter, dvorak)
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
                    nearest(&names, part, dvorak)?.clone()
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
        nearest(&names, typed, dvorak)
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

    pub(super) fn correct<'a>(
        &'a self,
        sh: &Shell<'_>,
        list: &mut List<'a>,
        fds: &Descriptors,
    ) -> io::Result<()> {
        let all = sh.options.contains_id(opt!("correctall"));
        if !all && !sh.options.contains_id(opt!("correct")) {
            return Ok(());
        }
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
                            return Ok(());
                        }
                        let Part::Word(word) = part else { continue };
                        let command = std::mem::take(&mut head);
                        if !command && !all {
                            break;
                        }
                        if !literal(word) {
                            continue;
                        }
                        let names = if command {
                            self.commands(sh)
                        } else {
                            self.files(sh)
                        };
                        if !names.contains(*word)
                            && let Some(new) =
                                nearest(names, word, sh.options.contains_id(opt!("dvorak")))
                            && confirm(fds, word, new)?
                        {
                            *word = new;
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
        Ok(())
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
                let got = nearest(&names, typed, layout).map(String::as_str);
                assert_eq!(got, found.then_some("print"), "{typed} {layout}");
            }
        }
    }
}
