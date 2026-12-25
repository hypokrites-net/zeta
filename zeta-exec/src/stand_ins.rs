//! What zsh's own functions call and Windows does not have. `compdump` ends
//! with `mv`, and `compinstall` edits a startup file with `grep`, `sed`, `cp`,
//! `cat` and `touch` and draws its menus with `clear`. When no program of that
//! name is on the path, a function from the folders that zeta chose itself gets
//! these. A command line, a script and the functions of others do not see them,
//! and what goes beyond the few forms here is `command not found` as before.
use crate::{Descriptors, Fault, Result, Shell, redirect, word};
use onig::{EncodedBytes, Regex, RegexOptions, Syntax};
use std::{fs, path::Path};

/// Those that the module zsh/files has.
const FILES: &[&str] = &["chmod", "ln", "mkdir", "mv", "rm", "rmdir"];

impl Shell<'_> {
    pub(super) fn stand_in(
        &mut self,
        name: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Option<Result<i32>> {
        let name = std::str::from_utf8(name).ok()?;
        let file = FILES.iter().find(|file| **file == name);
        if file.is_none() && !["cat", "clear", "cp", "grep", "sed", "touch"].contains(&name)
            || !self.in_function_of_zsh()
            || self.find_command(name.as_ref(), false).is_some()
        {
            return None;
        }
        if let Some(file) = file {
            return Some(self.files_builtin(file, args, fds));
        }
        let words: Vec<&str> = args
            .iter()
            .map(|word| std::str::from_utf8(word).ok())
            .collect::<Option<_>>()?;
        // `zmv -C` says `cp -- one two`.
        let words = words.strip_prefix(&["--"]).unwrap_or(&words);
        let done = self.text_tool(name, words)?.and_then(|(out, status)| {
            redirect::write_fd(self, fds, 1, &out)?;
            Ok(status)
        });
        Some(done.map_err(|error| Fault {
            message: format!("{name}: {}", error.message),
            ..error
        }))
    }

    /// For the end of `compdump`, while its parameters are still there. It
    /// writes the new dump under a name that ends in the host and the process
    /// and moves that over the old dump as its last step. Windows refuses the
    /// move while another program has the old dump open, whichever `mv` it is.
    /// The old dump stays then. The new file must not: every start would
    /// leave one more.
    #[cfg(windows)]
    pub(super) fn drop_unmoved_dump(&mut self) {
        let mut text = |name| self.get(name).map(crate::Data::scalar).unwrap_or_default();
        let (file, host, process) = (text("_d_file"), text("HOST"), text("$"));
        let ending = [b".", &*host, b".", &*process].concat();
        // An old `compdump` wrote into the dump itself.
        if file.len() > ending.len()
            && file.ends_with(&ending)
            && let Ok(name) = word::native(&file)
        {
            let _ = fs::remove_file(self.locate(Path::new(name)));
        }
    }

    /// Whether the innermost function comes from a folder that zeta found.
    fn in_function_of_zsh(&self) -> bool {
        let frame = self.callstack.iter().rev().find(|frame| frame.function);
        frame
            .and_then(|frame| Path::new(&*frame.source.0).parent())
            .zip(self.automatic_fpath.known())
            .is_some_and(|(folder, known)| known.contains(folder))
    }

    /// The output and the status, or `None` for a form that is not here.
    fn text_tool(&self, name: &str, words: &[&str]) -> Option<Result<(Vec<u8>, i32)>> {
        let read = |file: &str| -> Result<Vec<u8>> {
            let path = word::file_path(&self.cwd, file.as_ref());
            fs::read(path).map_err(|e| Fault::path(file, e))
        };
        let plain = |words: &[&str]| !words.is_empty() && !words.iter().any(|w| w.starts_with('-'));
        Some(match (name, words) {
            ("clear", []) => Ok((b"\x1b[H\x1b[2J\x1b[3J".into(), 0)),
            ("cat", files) if plain(files) => files
                .iter()
                .map(|file| read(file))
                .collect::<Result<Vec<_>>>()
                .map(|texts| (texts.concat(), 0)),
            ("cp", [from, to]) if plain(words) => {
                let target = word::file_path(&self.cwd, to.as_ref());
                if target.is_dir() {
                    return None;
                }
                read(from).and_then(|text| {
                    fs::write(target, text).map_err(|e| Fault::path(to, e))?;
                    Ok((vec![], 0))
                })
            }
            ("touch", [file]) if plain(words) => {
                let path = word::file_path(&self.cwd, file.as_ref());
                let opened = fs::File::options().append(true).create(true).open(path);
                opened
                    .and_then(|file| file.set_modified(std::time::SystemTime::now()))
                    .map(|()| (vec![], 0))
                    .map_err(|e| Fault::path(file, e))
            }
            ("grep", [pattern, file]) if plain(words) => {
                let pattern = basic(pattern)?;
                read(file).map(|text| {
                    let mut found = vec![];
                    for line in lines(&text).filter(|line| matches(&pattern, line)) {
                        end_line(&mut found);
                        found.extend(line);
                    }
                    end_line(&mut found);
                    let status = i32::from(found.is_empty());
                    (found, status)
                })
            }
            ("sed", [flag @ ("-n" | "-e"), script, file]) if plain(&[file]) => {
                let mut script = Script::parse(script)?;
                read(file).and_then(|text| Ok((script.run(&text, *flag == "-e", read)?, 0)))
            }
            _ => return None,
        })
    }
}

/// A basic regular expression, as grep and sed read them.
fn basic(pattern: &str) -> Option<Regex> {
    Regex::with_options_and_encoding(
        EncodedBytes::ascii(pattern.as_bytes()),
        RegexOptions::REGEX_OPTION_NONE,
        Syntax::posix_basic(),
    )
    .ok()
}

fn matches(pattern: &Regex, line: &[u8]) -> bool {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    pattern
        .search_with_encoding(
            EncodedBytes::ascii(line),
            0,
            line.len(),
            onig::SearchOptions::empty(),
            None,
        )
        .is_some()
}

/// The lines with their newlines.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split_inclusive(|&byte| byte == b'\n')
}

fn end_line(text: &mut Vec<u8>) {
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.push(b'\n');
    }
}

/// Lines of the form `/FROM/COMMAND` and `/FROM/,/TO/COMMAND`, where the
/// command is `p`, `d` or `r FILE`.
struct Script<'a>(Vec<Line<'a>>);

struct Line<'a> {
    from: Regex,
    to: Option<Regex>,
    inside: bool,
    command: Edit<'a>,
}

enum Edit<'a> {
    Print,
    Delete,
    Read(&'a str),
}

impl<'a> Script<'a> {
    fn parse(script: &'a str) -> Option<Self> {
        let line = |line: &'a str| {
            // An address with an escaped slash is not for us.
            let address = |text: &'a str| {
                let (pattern, rest) = text.strip_prefix('/')?.split_once('/')?;
                Some((basic(pattern).filter(|_| !pattern.ends_with('\\'))?, rest))
            };
            let (from, mut rest) = address(line)?;
            let mut to = None;
            if let Some(second) = rest.strip_prefix(',') {
                let (pattern, command) = address(second)?;
                (to, rest) = (Some(pattern), command);
            }
            let command = match rest {
                "p" => Edit::Print,
                "d" => Edit::Delete,
                _ => Edit::Read(rest.strip_prefix("r ")?),
            };
            Some(Line {
                from,
                to,
                inside: false,
                command,
            })
        };
        script.lines().map(line).collect::<Option<_>>().map(Self)
    }

    fn run(
        &mut self,
        text: &[u8],
        print: bool,
        read: impl Fn(&str) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let mut out = vec![];
        for line in lines(text) {
            let mut kept = print;
            let mut after = vec![];
            for step in &mut self.0 {
                let begins = !step.inside && matches(&step.from, line);
                if !begins && !step.inside {
                    continue;
                }
                // The end is looked for from the next line on.
                step.inside = match &step.to {
                    Some(to) => begins || !matches(to, line),
                    None => false,
                };
                match step.command {
                    Edit::Print => {
                        end_line(&mut out);
                        out.extend(line);
                    }
                    Edit::Delete => {
                        kept = false;
                        break;
                    }
                    Edit::Read(file) => after.extend(read(file)?),
                }
            }
            if kept {
                end_line(&mut out);
                out.extend(line);
            }
            if !after.is_empty() {
                end_line(&mut out);
                out.extend(after);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fpath::tests::trusted_tempdir,
        new_runtime,
        tests::{eval_at, eval_in},
    };
    use std::collections::HashSet;

    /// Runs `script` with the functions of `lib` as those that zeta found.
    fn with_functions(script: &str, dir: &Path, lib: &Path) -> (i32, String, String) {
        let mut shell = new_runtime("zsh", dir.to_owned(), &[]);
        shell.automatic_fpath = HashSet::from([lib.to_owned()]).into();
        let lib = lib.display().to_string().replace('\\', "/");
        let (status, out, err) = eval_in(&format!("path=(); fpath=({lib})\n{script}"), shell);
        (status.last, out, err)
    }

    #[test]
    fn compinit_writes_its_dump_without_any_program() {
        let dir = trusted_tempdir();
        let lib = dir.path().join("lib");
        fs::create_dir(&lib).unwrap();
        let functions = xtask::workspace_root().join("functions");
        for file in fs::read_dir(functions).unwrap() {
            let file = file.unwrap();
            fs::copy(file.path(), lib.join(file.file_name())).unwrap();
        }
        let script = "ZDOTDIR=.; autoload -Uz compinit; compinit -d dump; print $? $_comps[git]; \
                      ls=(dump*); print -r -- $ls; compdump; print $?";
        assert_eq!(
            with_functions(script, dir.path(), &lib),
            (0, "0 _git\ndump\n0\n".into(), String::new())
        );
        let dump = fs::read_to_string(dir.path().join("dump")).unwrap();
        assert!(dump.contains("'git' '_git'"), "{dump}");
    }

    #[test]
    fn only_functions_that_zeta_found_get_them() {
        let dir = trusted_tempdir();
        let lib = dir.path().join("lib");
        fs::create_dir(&lib).unwrap();
        fs::write(lib.join("theirs"), "mv one two && print moved\n").unwrap();
        fs::write(dir.path().join("one"), "").unwrap();
        for script in ["mv one two", "ours() { mv one two }; ours"] {
            let (status, out, err) = with_functions(script, dir.path(), &lib);
            assert_eq!((status, out.as_str()), (127, ""), "{script}");
            assert!(err.ends_with("command not found: mv\n"), "{err}");
        }
        let theirs = "autoload -Uz theirs; theirs";
        // The user's own copy of the folder is not one of ours.
        let (status, _, err) = eval_at(&format!("path=(); fpath=(lib); {theirs}"), dir.path());
        assert_eq!(status.last, 127, "{err}");
        assert_eq!(
            with_functions(theirs, dir.path(), &lib),
            (0, "moved\n".into(), String::new())
        );
        assert!(dir.path().join("two").exists());
        // A program on the path comes first.
        fs::write(dir.path().join("mv.cmd"), "@echo program\r\n").unwrap();
        let (status, out, _) = with_functions(&format!("path=($PWD); {theirs}"), dir.path(), &lib);
        assert_eq!((status, out.trim_end()), (0, "program\r\nmoved"));
    }

    #[test]
    fn a_startup_file_is_edited_as_compinstall_does_it() {
        let dir = trusted_tempdir();
        let lib = dir.path().join("lib");
        fs::create_dir(&lib).unwrap();
        // The commands of `compinstall`, whose menus need a terminal.
        fs::write(
            lib.join("edit"),
            r##"
            local startline='# Begin' endline='# End' ifile=$1 tmpout=$2
            sed -n "/^[ 	]*$startline/,/^[ 	]*$endline/p" $ifile | while read -r line; do
                print -r -- "had $line"
            done
            if [[ -f $ifile ]]; then
                cp $ifile ${ifile}\~ && print copied
            else
                touch $ifile
            fi
            if { { grep "$endline" $ifile >/dev/null 2>&1 &&
                   sed -e "/^[ 	]*$endline/r $tmpout
/^[ 	]*$startline/,/^[ 	]*$endline/d" $ifile >>${tmpout}x } ||
                 { cp $ifile ${tmpout}x && cat $tmpout >>${tmpout}x } } &&
               cp ${tmpout}x $ifile && rm -f ${tmpout}x; then
                print done
            fi
"##,
        )
        .unwrap();
        let new = "# Begin\nnew\n# End\n";
        fs::write(dir.path().join("new"), new).unwrap();
        for (old, out, edited) in [
            (None, "done\n", new.to_owned()),
            (Some("one\n"), "copied\ndone\n", format!("one\n{new}")),
            (
                Some("one\n# Begin\nold\n  # End\ntwo\n# Begin"),
                "had # Begin\nhad old\nhad # End\ncopied\ndone\n",
                format!("one\n{new}two\n"),
            ),
        ] {
            let file = dir.path().join("rc");
            let _ = fs::remove_file(&file);
            if let Some(old) = old {
                fs::write(&file, old).unwrap();
            }
            let (status, printed, err) =
                with_functions("autoload -Uz edit; edit rc new", dir.path(), &lib);
            let missing = "edit:3: sed: No such file or directory: rc\n";
            assert_eq!(err, if old.is_none() { missing } else { "" });
            assert_eq!((status, printed.as_str()), (0, out), "{old:?}");
            assert_eq!(fs::read_to_string(&file).unwrap(), edited, "{old:?}");
            assert!(!dir.path().join("newx").exists());
        }
        assert!(dir.path().join("rc~").exists());
    }

    #[test]
    fn a_screen_is_cleared_and_dashes_end_the_options() {
        let dir = trusted_tempdir();
        fs::write(dir.path().join("one"), "text\n").unwrap();
        fs::write(dir.path().join("all"), "clear; cp -- one two; cat -- two").unwrap();
        assert_eq!(
            with_functions("autoload -Uz all; all", dir.path(), dir.path()),
            (0, "\x1b[H\x1b[2J\x1b[3Jtext\n".into(), String::new())
        );
    }

    #[test]
    fn other_forms_are_no_commands() {
        let dir = trusted_tempdir();
        fs::write(dir.path().join("text"), "a\nb").unwrap();
        fs::write(
            dir.path().join("tools"),
            r"grep 'b*$' text; print $?; grep c text; print $?
              for words in 'grep -i a text' 'sed s/a/b/ text' 'sed -n /a/q text' 'sed -n 2p text' \
                  'cat -n text' cat 'cp -r a b' 'touch -c a'; do
                  $=words 2>/dev/null; print -n $?' '
              done",
        )
        .unwrap();
        let (_, out, err) = with_functions("autoload -Uz tools; tools", dir.path(), dir.path());
        assert_eq!(out, "a\nb\n0\n1\n127 127 127 127 127 127 127 127 ");
        assert_eq!(err, "");
    }
}
