// SPDX-License-Identifier: 0BSD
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

fn single_edit(a: &str, b: &str) -> bool {
    let mut a = a.chars();
    let mut b = b.chars();
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if x == y => continue,
            (Some(x), Some(y)) => {
                // Substitution, deletion, insertion or adjacent swap.
                return a.as_str() == b.as_str()
                    || a.as_str().strip_prefix(y) == Some(b.as_str())
                    || b.as_str().strip_prefix(x) == Some(a.as_str())
                    || (a.next() == Some(y) && b.next() == Some(x) && a.as_str() == b.as_str());
            }
            (Some(_), None) => return a.next().is_none(),
            (None, Some(_)) => return b.next().is_none(),
            (None, None) => return false,
        }
    }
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
                            && let Some(new) = names.iter().find(|name| single_edit(word, name))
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
