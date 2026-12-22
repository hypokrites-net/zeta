//! Z1-DEFAULT migration (T1005): `zeta --install-default` finds the user's zsh
//! startup files and history and reports how zeta will use them. zeta reads
//! them in place, so nothing is copied or rewritten; constructs zeta cannot
//! parse are listed, never changed. `--import-psreadline` (Windows) converts
//! PSReadLine's history into a file of zeta's own, which revert removes. The
//! originals stay byte-identical through install and revert.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

type Outcome = Result<i32, (u8, String)>;

fn io_err(e: io::Error) -> (u8, String) {
    (1, e.to_string())
}

/// Where to look. Every path comes from the caller, so tests use fixtures.
pub struct Places {
    pub home: PathBuf,
    /// `$ZDOTDIR` from the environment.
    pub zdotdir: Option<PathBuf>,
    /// `$HISTFILE` from the environment.
    pub histfile: Option<PathBuf>,
    /// PSReadLine's `ConsoleHost_history.txt`.
    pub psreadline: Option<PathBuf>,
    /// zeta's own file for imported PSReadLine history.
    pub imported: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Issue {
    pub file: PathBuf,
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Found {
    pub zdotdir: Option<PathBuf>,
    pub rc_files: Vec<PathBuf>,
    pub histfile: Option<PathBuf>,
    pub history_entries: Option<usize>,
    pub issues: Vec<Issue>,
}

/// The value of a plain `NAME=value` (optionally after `export`) in `text`,
/// with quotes removed and a leading `~/` or `$HOME/` resolved. Only literal
/// settings are understood; anything computed is left alone.
fn assignment(text: &str, name: &str, home: &Path) -> Option<PathBuf> {
    let mut found = None;
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some(value) = line
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('='))
        else {
            continue;
        };
        let value = value.split(" #").next().unwrap_or("").trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        let path = if let Some(rest) = value
            .strip_prefix("~/")
            .or_else(|| value.strip_prefix("$HOME/"))
            .or_else(|| value.strip_prefix("${HOME}/"))
        {
            home.join(rest)
        } else if value.contains('$') || value.contains('`') || value.is_empty() {
            continue;
        } else {
            PathBuf::from(value)
        };
        found = Some(path);
    }
    found
}

/// Lists what zeta's parser rejects in one file, by line.
fn scan(file: &Path, bytes: &[u8]) -> Vec<Issue> {
    let source = zeta_parse::decode_source(bytes);
    match zeta_parse::parse(&source) {
        Ok(_) => vec![],
        Err(e) => {
            let line = 1 + bytes[..e.offset.min(bytes.len())]
                .iter()
                .filter(|&&b| b == b'\n')
                .count();
            vec![Issue {
                file: file.to_owned(),
                line,
                message: e.message,
            }]
        }
    }
}

/// Splits one line into simple commands of words, quotes removed. A `#` at
/// the start of a word ends the line; `;`, `&` and `|` outside quotes end a
/// command. Each word carries whether it is literal (no `$` or backquote),
/// so computed words are never taken as names.
fn commands(line: &str) -> Vec<Vec<(String, bool)>> {
    let mut all = vec![];
    let mut cmd: Vec<(String, bool)> = vec![];
    let mut word = String::new();
    let mut started = false;
    let mut literal = true;
    let mut chars = line.chars().peekable();
    let mut quote: Option<char> = None;
    macro_rules! end_word {
        () => {
            if started {
                cmd.push((std::mem::take(&mut word), literal));
                started = false;
                literal = true;
            }
        };
    }
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if q == '"' && c == '\\' {
                if let Some(n) = chars.next() {
                    word.push(n);
                }
            } else {
                if q == '"' && (c == '$' || c == '`') {
                    literal = false;
                }
                word.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                started = true;
                quote = Some(c);
            }
            '\\' => {
                started = true;
                if let Some(n) = chars.next() {
                    word.push(n);
                }
            }
            '#' if !started => break,
            ' ' | '\t' => end_word!(),
            ';' | '&' | '|' | '(' | ')' | '{' | '}' if !started || c != '{' && c != '}' => {
                end_word!();
                if !cmd.is_empty() {
                    all.push(std::mem::take(&mut cmd));
                }
            }
            _ => {
                if c == '$' || c == '`' {
                    literal = false;
                }
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        cmd.push((word, literal));
    }
    if !cmd.is_empty() {
        all.push(cmd);
    }
    all
}

/// Lists `zmodload` modules outside zeta's catalog and `setopt`, `unsetopt`
/// or `set -o` names zeta keeps as state only or does not know. Reads the
/// text only; nothing is evaluated.
fn scan_names(file: &Path, text: &str) -> Vec<Issue> {
    use zeta_exec::compat::{OptionSupport, module_known, option_support};
    let mut issues = vec![];
    let mut report = |line: usize, message: String| {
        issues.push(Issue {
            file: file.to_owned(),
            line,
            message,
        });
    };
    for (n, line) in text.lines().enumerate() {
        for cmd in commands(line) {
            let mut words = cmd.iter().skip_while(|(w, l)| {
                *l && matches!(w.as_str(), "builtin" | "command" | "noglob" | "-")
            });
            let Some((name, true)) = words.next() else {
                continue;
            };
            let args: Vec<_> = words.collect();
            let mut option = |word: &str| match option_support(word) {
                OptionSupport::Active => {}
                OptionSupport::StateOnly => report(
                    n + 1,
                    format!("option {word} is kept as state only (no effect)"),
                ),
                OptionSupport::Unknown => report(n + 1, format!("unknown option {word}")),
            };
            match name.as_str() {
                "zmodload" => {
                    let flags: String = args
                        .iter()
                        .take_while(|(w, _)| w.starts_with('-'))
                        .map(|(w, _)| w.as_str())
                        .collect();
                    if flags.contains(['u', 'e', 'l', 'L']) {
                        continue;
                    }
                    let mut modules = args.iter().filter(|(w, _)| !w.starts_with('-'));
                    let take = if flags.contains(['F', 'a', 'A', 'R', 'b', 'c', 'p', 'f']) {
                        1
                    } else {
                        usize::MAX
                    };
                    for (module, literal) in modules.by_ref().take(take) {
                        if *literal && !module_known(module) {
                            report(n + 1, format!("zmodload {module}: module not in zeta"));
                        }
                    }
                }
                "setopt" | "unsetopt" => {
                    if args.iter().any(|(w, _)| w == "-m") {
                        continue;
                    }
                    for (word, literal) in &args {
                        if *literal && !word.starts_with(['-', '+']) {
                            option(word);
                        }
                    }
                }
                "set" => {
                    let mut it = args.iter();
                    while let Some((word, _)) = it.next() {
                        if word == "-o" || word == "+o" {
                            if let Some((opt, true)) = it.next() {
                                option(opt);
                            }
                        } else if !word.starts_with(['-', '+']) {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    issues
}

/// Counts history entries by reading a private copy, so no lock files appear
/// beside the user's history.
fn count_history(path: &Path) -> io::Result<usize> {
    let bytes = fs::read(path)?;
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("zeta-migrate-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let copy = dir.join("history");
    let result = fs::write(&copy, &bytes).and_then(|()| {
        let mut history = zeta_exec::history::History::default();
        history.settings.size = usize::MAX;
        history.read_file(&copy, false)?;
        Ok(history.entries().len())
    });
    let _ = fs::remove_dir_all(&dir);
    result
}

/// Finds the startup files and history zeta will read. Reads only.
pub fn detect(places: &Places) -> Found {
    let home = &places.home;
    let zshenv_home = home.join(".zshenv");
    let home_env = fs::read_to_string(&zshenv_home).unwrap_or_default();
    let zdotdir = places
        .zdotdir
        .clone()
        .or_else(|| assignment(&home_env, "ZDOTDIR", home));
    let dir = zdotdir.clone().unwrap_or_else(|| home.clone());
    let mut found = Found {
        zdotdir,
        ..Found::default()
    };
    let mut candidates = vec![zshenv_home];
    for name in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
        let path = dir.join(name);
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    }
    let mut histfile = places.histfile.clone();
    for path in candidates {
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if histfile.is_none() {
            histfile = assignment(&String::from_utf8_lossy(&bytes), "HISTFILE", home);
        }
        found.issues.extend(scan(&path, &bytes));
        found
            .issues
            .extend(scan_names(&path, &String::from_utf8_lossy(&bytes)));
        found.rc_files.push(path);
    }
    let histfile = histfile.or_else(|| {
        let default = dir.join(".zsh_history");
        default.is_file().then_some(default)
    });
    found.history_entries = histfile.as_deref().and_then(|p| count_history(p).ok());
    found.histfile = histfile;
    found
}

/// Converts PSReadLine history: one entry per line, a trailing backtick
/// continues the entry on the next line.
pub fn psreadline_entries(text: &str) -> Vec<String> {
    let mut entries = vec![];
    let mut pending: Option<String> = None;
    for line in text.lines() {
        let (part, more) = match line.strip_suffix('`') {
            Some(p) => (p, true),
            None => (line, false),
        };
        let entry = match pending.take() {
            Some(mut e) => {
                e.push('\n');
                e.push_str(part);
                e
            }
            None => part.to_owned(),
        };
        if more {
            pending = Some(entry);
        } else if !entry.trim().is_empty() {
            entries.push(entry);
        }
    }
    entries.extend(pending.filter(|e| !e.trim().is_empty()));
    entries
}

/// zsh's extended history format, metafied, as zeta writes it.
fn encode(entries: &[String]) -> Vec<u8> {
    let mut out = vec![];
    for entry in entries {
        out.extend_from_slice(b": 0:0;");
        for &b in entry.as_bytes() {
            match b {
                b'\n' => out.extend_from_slice(b"\\\n"),
                0 | 0x83..=0xa2 => out.extend_from_slice(&[0x83, b ^ 32]),
                _ => out.push(b),
            }
        }
        if entry.trim_end_matches(' ').ends_with('\\') {
            out.push(b' ');
        }
        out.push(b'\n');
    }
    out
}

fn line(out: &mut impl Write, text: impl std::fmt::Display) -> Result<(), (u8, String)> {
    writeln!(out, "{text}").map_err(io_err)
}

/// Reports the files zeta will read in place and, with `psreadline`, imports
/// PSReadLine history into zeta's own file.
pub fn install(places: &Places, psreadline: bool, dry_run: bool, out: &mut impl Write) -> Outcome {
    let found = detect(places);
    if let Some(dir) = &found.zdotdir {
        line(out, format_args!("ZDOTDIR: {}", dir.display()))?;
    }
    if found.rc_files.is_empty() {
        line(out, "no zsh startup files found")?;
    }
    for file in &found.rc_files {
        line(out, format_args!("reads in place: {}", file.display()))?;
    }
    match (&found.histfile, found.history_entries) {
        (Some(p), Some(n)) => line(
            out,
            format_args!("history read in place: {} ({n} entries)", p.display()),
        )?,
        (Some(p), None) => line(out, format_args!("history: {} (unreadable)", p.display()))?,
        (None, _) => line(out, "no zsh history found")?,
    }
    for issue in &found.issues {
        line(
            out,
            format_args!(
                "not supported by zeta (left as is): {}:{}: {}",
                issue.file.display(),
                issue.line,
                issue.message
            ),
        )?;
    }
    if psreadline {
        let (Some(source), Some(dest)) = (&places.psreadline, &places.imported) else {
            return Err((1, "zeta: --import-psreadline: no PSReadLine history".into()));
        };
        let text = fs::read(source).map_err(|e| (1, format!("zeta: {}: {e}", source.display())))?;
        let entries = psreadline_entries(&String::from_utf8_lossy(&text));
        let prefix = if dry_run {
            "dry run: would import"
        } else {
            "imported"
        };
        line(
            out,
            format_args!(
                "{prefix} {} PSReadLine entries into {} (read with fc -R)",
                entries.len(),
                dest.display()
            ),
        )?;
        if !dry_run {
            if let Some(dir) = dest.parent() {
                fs::create_dir_all(dir).map_err(io_err)?;
            }
            let temp = dest.with_extension("tmp");
            fs::write(&temp, encode(&entries)).map_err(io_err)?;
            fs::rename(&temp, dest).map_err(io_err)?;
        }
    }
    Ok(0)
}

/// Removes only zeta's own imported file; the user's files are never touched.
pub fn revert(places: &Places, dry_run: bool, out: &mut impl Write) -> Outcome {
    if let Some(dest) = places.imported.as_ref().filter(|p| p.is_file()) {
        if dry_run {
            line(
                out,
                format_args!("dry run: would remove {}", dest.display()),
            )?;
        } else {
            fs::remove_file(dest).map_err(io_err)?;
            line(out, format_args!("removed {}", dest.display()))?;
        }
    }
    line(out, "zsh startup files and history left untouched")?;
    Ok(0)
}

/// The places for the invoking user, from the environment.
pub fn places() -> Option<Places> {
    use std::env::var_os;
    let abs = |p: PathBuf| p.is_absolute().then_some(p);
    let home = var_os("HOME")
        .or_else(|| var_os("USERPROFILE"))
        .map(PathBuf::from)
        .and_then(abs)?;
    let psreadline = var_os("APPDATA")
        .map(PathBuf::from)
        .and_then(abs)
        .map(|a| a.join(r"Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt"));
    let state = var_os("LOCALAPPDATA")
        .or_else(|| var_os("XDG_STATE_HOME"))
        .map(PathBuf::from)
        .and_then(abs)
        .unwrap_or_else(|| home.join(".local").join("state"));
    Some(Places {
        zdotdir: var_os("ZDOTDIR").map(PathBuf::from).and_then(abs),
        histfile: var_os("HISTFILE").map(PathBuf::from).and_then(abs),
        psreadline,
        imported: Some(state.join("zeta").join("psreadline_history")),
        home,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZSHRC: &[u8] =
        b"# fixture\nHISTFILE=~/hist/zsh_history\nalias ll='ls -l'\nfoo() { echo \xe9 }\n";
    // Metafied: 0x83 escapes the next byte (0xa3 ^ 32 = 0x83 itself); multi-line
    // entries continue with a backslash-newline.
    const HISTORY: &[u8] = b": 1700000000:0;echo one\n: 1700000001:2;for i in 1 2\\\ndo echo $i\\\ndone\n: 1700000002:0;echo \x83\xa3x\n";

    struct Fixture {
        _dir: tempfile::TempDir,
        places: Places,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join("hist")).unwrap();
        fs::write(home.join(".zshrc"), ZSHRC).unwrap();
        fs::write(home.join(".zprofile"), b"path+=(~/bin)\n").unwrap();
        fs::write(home.join("hist/zsh_history"), HISTORY).unwrap();
        let psr = dir.path().join("ConsoleHost_history.txt");
        fs::write(&psr, "Get-ChildItem\nif ($x) {`\n  'y'`\n}\n\necho a\\\n").unwrap();
        let places = Places {
            imported: Some(dir.path().join("state/zeta/psreadline_history")),
            psreadline: Some(psr),
            zdotdir: None,
            histfile: None,
            home,
        };
        Fixture { _dir: dir, places }
    }

    fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = vec![];
        let mut stack = vec![root.to_owned()];
        while let Some(dir) = stack.pop() {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    all.push((p.clone(), fs::read(&p).unwrap()));
                }
            }
        }
        all.sort();
        all
    }

    #[test]
    fn detects_rc_files_and_the_histfile_they_set() {
        let f = fixture();
        let found = detect(&f.places);
        let home = &f.places.home;
        assert_eq!(
            found.rc_files,
            [home.join(".zprofile"), home.join(".zshrc")]
        );
        assert_eq!(found.histfile, Some(home.join("hist/zsh_history")));
        assert_eq!(found.history_entries, Some(3));
        assert!(found.issues.is_empty(), "{:?}", found.issues);
    }

    #[test]
    fn zdotdir_from_zshenv_selects_the_other_files() {
        let f = fixture();
        let home = &f.places.home;
        let z = home.join("zdot");
        fs::create_dir_all(&z).unwrap();
        fs::write(home.join(".zshenv"), "export ZDOTDIR=\"$HOME/zdot\"\n").unwrap();
        fs::write(z.join(".zshrc"), "echo hi\n").unwrap();
        let found = detect(&f.places);
        assert_eq!(found.zdotdir, Some(z.clone()));
        assert_eq!(found.rc_files, [home.join(".zshenv"), z.join(".zshrc")]);
        assert_eq!(found.histfile, None);
    }

    #[test]
    fn history_keeps_metafied_bytes_and_multi_line_entries() {
        let f = fixture();
        let mut history = zeta_exec::history::History::default();
        history.settings.size = usize::MAX;
        let path = f.places.home.join("hist/zsh_history");
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("h");
        fs::copy(&path, &copy).unwrap();
        history.read_file(&copy, false).unwrap();
        let commands: Vec<_> = history
            .entries()
            .iter()
            .map(|e| e.command.clone())
            .collect();
        assert_eq!(
            commands,
            [
                b"echo one".to_vec(),
                b"for i in 1 2\ndo echo $i\ndone".to_vec(),
                b"echo \x83x".to_vec(),
            ]
        );
        assert_eq!(history.entries()[1].start, 1_700_000_001);
        // Counting goes through a private copy: no lock files beside the original.
        let before = snapshot(&f.places.home);
        count_history(&path).unwrap();
        assert_eq!(snapshot(&f.places.home), before);
    }

    #[test]
    fn unsupported_constructs_are_listed_not_rewritten() {
        let f = fixture();
        let rc = f.places.home.join(".zshrc");
        fs::write(&rc, "echo ok\nif true; then\n").unwrap();
        let found = detect(&f.places);
        assert_eq!(found.issues.len(), 1);
        assert_eq!(found.issues[0].file, rc);
        let mut out = vec![];
        install(&f.places, false, false, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("not supported by zeta (left as is)"),
            "{text}"
        );
        assert_eq!(fs::read(&rc).unwrap(), b"echo ok\nif true; then\n");
    }

    #[test]
    fn unsupported_modules_and_options_are_listed_with_file_and_line() {
        let f = fixture();
        let rc = f.places.home.join(".zshrc");
        let text = "zmodload zsh/complist\n\
                    zmodload -i zsh/nosuch # comment setopt frob\n\
                    # setopt menu_complete\n\
                    echo 'setopt menu_complete' \"zmodload zsh/x\"; print '# set -o vi'\n\
                    setopt extended_glob NO_GLOB_COMPLETE frobnicate\n\
                    unsetopt \"$opt\" ; set -o mailwarning && set +o histignoredups\n\
                    zmodload -F zsh/stat b:zstat\n";
        fs::write(&rc, text).unwrap();
        let found = detect(&f.places);
        let got: Vec<_> = found
            .issues
            .iter()
            .filter(|i| i.file == rc)
            .map(|i| (i.line, i.message.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (2, "zmodload zsh/nosuch: module not in zeta"),
                (
                    5,
                    "option NO_GLOB_COMPLETE is kept as state only (no effect)"
                ),
                (5, "unknown option frobnicate"),
                (6, "option mailwarning is kept as state only (no effect)"),
            ]
        );
        let mut out = vec![];
        install(&f.places, false, true, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains(".zshrc:2: zmodload zsh/nosuch"), "{out}");
        assert_eq!(fs::read(&rc).unwrap(), text.as_bytes());
    }

    #[test]
    fn psreadline_continuations_join_into_one_entry() {
        assert_eq!(
            psreadline_entries("a\nb `\nc\n\n  \nd`"),
            ["a", "b \nc", "d"]
        );
        let bytes = encode(&["x\ny".into(), "e\u{e0}".into(), "t\\".into()]);
        assert_eq!(bytes, b": 0:0;x\\\ny\n: 0:0;e\xc3\x83\x80\n: 0:0;t\\ \n");
    }

    #[test]
    fn install_and_revert_leave_the_originals_byte_identical() {
        let f = fixture();
        let psr = f.places.psreadline.clone().unwrap();
        let before = snapshot(&f.places.home);
        let psr_before = fs::read(&psr).unwrap();
        let dest = f.places.imported.clone().unwrap();

        let mut out = vec![];
        install(&f.places, true, true, &mut out).unwrap();
        assert!(!dest.exists(), "dry run wrote");
        install(&f.places, true, false, &mut out).unwrap();
        assert_eq!(snapshot(&f.places.home), before);
        let mut imported = zeta_exec::history::History::default();
        imported.settings.size = usize::MAX;
        imported.read_file(&dest, false).unwrap();
        let commands: Vec<_> = imported
            .entries()
            .iter()
            .map(|e| e.command.clone())
            .collect();
        assert_eq!(
            commands,
            [
                b"Get-ChildItem".to_vec(),
                b"if ($x) {\n  'y'\n}".to_vec(),
                b"echo a\\".to_vec()
            ]
        );

        revert(&f.places, false, &mut out).unwrap();
        assert!(!dest.exists());
        assert_eq!(snapshot(&f.places.home), before);
        assert_eq!(fs::read(&psr).unwrap(), psr_before);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("history read in place"), "{text}");
    }
}
