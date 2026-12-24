//! THIRD-PARTY-NOTICES.md: `cargo run -p xtask -- notices` writes the part
//! about the crates, from Cargo.lock and the sources of the crates that cargo
//! keeps on this computer. Everything above the mark in the file is written
//! by hand. A test compares the file with Cargo.lock.

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

const FILE: &str = "THIRD-PARTY-NOTICES.md";
const MARK: &str = "<!-- Written by `cargo run -p xtask -- notices` from here on. -->";

/// The licences that ask for no more than their notice, best first.
const PERMISSIVE: &[&str] = &[
    "MIT",
    "MIT-0",
    "0BSD",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "CC0-1.0",
    "Unlicense",
];

/// The systems a release is built for.
const TARGETS: &[(&str, &str)] = &[
    ("Linux", "x86_64-unknown-linux-gnu"),
    ("Windows", "x86_64-pc-windows-msvc"),
];

/// A library in another language inside a crate: the crate, the library, its
/// licence and where the text lies in the crate's sources.
const BUNDLED: &[(&str, &str, &str, &str)] =
    &[("onig_sys", "Oniguruma", "BSD-2-Clause", "oniguruma/COPYING")];

/// The licences to follow, of those an SPDX expression offers: the best
/// alternative that is permissive in every part. `None` if there is none.
fn choose(expression: &str) -> Option<Vec<&'static str>> {
    // `MIT/Apache-2.0` is the older way to write OR.
    let expression = expression.trim().replace('/', " OR ");
    split(&expression, " OR ")
        .into_iter()
        .filter_map(|alternative| {
            let mut all = vec![];
            for part in split(alternative, " AND ") {
                match part.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                    Some(group) => all.extend(choose(group)?),
                    None => all.push(*PERMISSIVE.iter().find(|id| **id == part)?),
                }
            }
            Some(all)
        })
        .min_by_key(|all| {
            let rank = |id| PERMISSIVE.iter().position(|known| *known == id);
            all.iter().map(|id| rank(*id)).max()
        })
}

/// Splits at `joiner` outside parentheses.
fn split<'a>(text: &'a str, joiner: &str) -> Vec<&'a str> {
    let (mut parts, mut depth, mut start) = (vec![], 0, 0);
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 && at >= start && text[at..].starts_with(joiner) => {
                parts.push(text[start..at].trim());
                start = at + joiner.len();
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

type Crate = (String, String);

/// The crates of Cargo.lock that come from elsewhere: name and version.
fn locked(lock: &str) -> Vec<Crate> {
    lock.split("[[package]]")
        .skip(1)
        .filter_map(|package| {
            let field = |name: &str| {
                let line = package.lines().find_map(|line| line.strip_prefix(name))?;
                Some(line.trim_matches([' ', '=', '"']).to_owned())
            };
            field("source")?;
            Some((field("name")?, field("version")?))
        })
        .collect()
}

/// The crates of `cargo tree` with these arguments, and their licence fields.
fn tree(root: &Path, args: &[&str]) -> io::Result<BTreeMap<Crate, String>> {
    let out = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args(["tree", "--locked", "--offline", "--prefix", "none"])
        .args(["--no-dedupe", "--format", "{p}|{l}"])
        .args(args)
        .output()?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).into_owned();
        return Err(io::Error::other(why));
    }
    // `name v1.2.3 (proc-macro)|LICENCE`
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (package, licence) = line.split_once('|')?;
            let mut words = package.split(' ');
            let name = words.next()?.to_owned();
            let version = words.next()?.strip_prefix('v')?.to_owned();
            Some(((name, version), licence.to_owned()))
        })
        .collect())
}

/// Where cargo unpacked the sources of a crate.
fn sources((name, version): &Crate) -> io::Result<PathBuf> {
    let home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(env::home_dir()?.join(".cargo")))
        .ok_or_else(|| io::Error::other("CARGO_HOME is not set"))?;
    for registry in fs::read_dir(home.join("registry/src"))? {
        let dir = registry?.path().join(format!("{name}-{version}"));
        if dir.is_dir() {
            return Ok(dir);
        }
    }
    Err(io::Error::other(format!(
        "no sources of {name} {version}: run `cargo fetch` first"
    )))
}

/// Words that the text of a licence has and those of the others lack.
fn marks(licence: &str) -> &'static str {
    match licence {
        "MIT" | "MIT-0" => "Permission is hereby granted, free of charge",
        "0BSD" | "ISC" => "Permission to use, copy, modify, and",
        "BSD-2-Clause" | "BSD-3-Clause" => "Redistribution and use in source and binary forms",
        "Zlib" => "Altered source versions must be plainly marked",
        "Unicode-3.0" => "UNICODE LICENSE V3",
        "CC0-1.0" => "CC0 1.0 Universal",
        "Unlicense" => "This is free and unencumbered software",
        _ => "Apache License",
    }
}

fn read(path: &Path) -> io::Result<String> {
    let text = fs::read_to_string(path)?;
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    Ok(lines.join("\n").trim_matches('\n').to_owned())
}

/// The text of `licence` in the sources of a crate: the shortest file that
/// has it, since some crates also ship one with all their licences.
fn text(dir: &Path, licence: &str) -> io::Result<String> {
    let mut found: Option<String> = None;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_ascii_lowercase();
        if !(name.starts_with("licen") || name.starts_with("copying")) || !path.is_file() {
            continue;
        }
        let text = read(&path)?;
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.contains(marks(licence))
            && found.as_ref().is_none_or(|best| text.len() < best.len())
        {
            found = Some(text);
        }
    }
    found.ok_or_else(|| io::Error::other(format!("no text of {licence} in {}", dir.display())))
}

fn crates_part(root: &Path) -> io::Result<String> {
    let every = tree(root, &["--workspace", "--edges", "all", "--target", "all"])?;
    let mut linked = BTreeMap::<Crate, Vec<&str>>::new();
    for (system, triple) in TARGETS {
        let args = ["-p", "zeta", "--edges", "normal,no-proc-macro", "--target"];
        for package in tree(root, &[&args[..], &[triple]].concat())?.into_keys() {
            linked.entry(package).or_default().push(system);
        }
    }
    let mut table = String::new();
    let mut texts = Vec::<(Vec<String>, String)>::new();
    for package in locked(&fs::read_to_string(root.join("Cargo.lock"))?) {
        let (name, version) = &package;
        let licence = every
            .get(&package)
            .ok_or_else(|| io::Error::other(format!("cargo tree lacks {name} {version}")))?;
        let chosen = choose(licence).ok_or_else(|| {
            io::Error::other(format!("{name} {version}: {licence} is not permissive"))
        })?;
        let systems = linked.get(&package);
        table.push_str(&format!(
            "| {name} | {version} | {licence} | {} |\n",
            systems.map_or("-".into(), |systems| systems.join(", "))
        ));
        if systems.is_none() {
            continue;
        }
        let dir = sources(&package)?;
        let mut parts = vec![];
        for id in chosen {
            parts.push((format!("{name} {version} ({id})"), text(&dir, id)?));
        }
        for (_, library, id, file) in BUNDLED.iter().filter(|(owner, ..)| owner == name) {
            let title = format!("{library}, inside {name} {version} ({id})");
            parts.push((title, read(&dir.join(file))?));
        }
        for (title, text) in parts {
            match texts.iter_mut().find(|(_, known)| *known == text) {
                Some((titles, _)) => titles.push(title),
                None => texts.push((vec![title], text)),
            }
        }
    }
    let mut out = format!(
        "{MARK}\n\n## Crates\n\n\
         These are the crates of `Cargo.lock` with their licences. The last column names the \
         systems where a crate is part of the program `zeta`; the others only help to build or \
         test it. The licence texts of those in the program follow the table. Of several \
         licences zeta takes the one named there.\n\n\
         | Crate | Version | Licence | In the program |\n|---|---|---|---|\n{table}"
    );
    for (titles, text) in texts {
        out.push_str(&format!(
            "\n### {}\n\n```text\n{text}\n```\n",
            titles.join(", ")
        ));
    }
    Ok(out)
}

/// Write the crates' part anew.
pub fn write(root: &Path) -> io::Result<()> {
    let path = root.join(FILE);
    let old = fs::read_to_string(&path)?.replace("\r\n", "\n");
    let (by_hand, _) = old
        .split_once(MARK)
        .ok_or_else(|| io::Error::other(format!("{FILE} has no line {MARK}")))?;
    fs::write(&path, format!("{by_hand}{}", crates_part(root)?))
}

/// What in `notices` disagrees with `lock`.
pub fn problems(notices: &str, lock: &str) -> Vec<String> {
    let mut problems = vec![];
    let crates = notices.split_once(MARK).map_or("", |(_, crates)| crates);
    let mut rows: Vec<Vec<&str>> = crates
        .lines()
        .filter_map(|line| line.strip_prefix("| ")?.strip_suffix(" |"))
        .map(|line| line.split(" | ").collect())
        .collect();
    rows.retain(|row| row.len() == 4 && row[0] != "Crate");
    let titles: Vec<_> = crates
        .lines()
        .filter_map(|line| line.strip_prefix("### "))
        .flat_map(|line| line.split(", "))
        .collect();
    let locked = locked(lock);
    for (name, version) in &locked {
        let Some(row) = rows.iter().find(|row| row[0] == name && row[1] == version) else {
            problems.push(format!(
                "{name} {version} is in Cargo.lock and not in {FILE}"
            ));
            continue;
        };
        match choose(row[2]) {
            None => problems.push(format!("{name} {version}: {} is not permissive", row[2])),
            Some(chosen) if row[3] != "-" => {
                for id in chosen {
                    if !titles.contains(&&*format!("{name} {version} ({id})")) {
                        problems.push(format!(
                            "{FILE} lacks the text of {id} for {name} {version}"
                        ));
                    }
                }
            }
            Some(_) => {}
        }
    }
    for row in &rows {
        if !locked
            .iter()
            .any(|(name, version)| row[0] == name && row[1] == version)
        {
            problems.push(format!(
                "{} {} is in {FILE} and not in Cargo.lock",
                row[0], row[1]
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTICES: &str = include_str!("../../THIRD-PARTY-NOTICES.md");
    const LOCK: &str = include_str!("../../Cargo.lock");

    #[test]
    fn the_notices_name_every_crate_of_the_lock_file() {
        let problems = problems(NOTICES, LOCK);
        assert!(
            problems.is_empty(),
            "run `cargo run -p xtask -- notices`:\n{}",
            problems.join("\n")
        );
        assert!(locked(LOCK).len() > 50);
    }

    #[test]
    fn a_crate_more_or_less_and_a_missing_text_are_told() {
        let one = |name: &str, version: &str| {
            format!(
                "\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
                 source = \"registry+https://example.org\"\n"
            )
        };
        let more = format!("{LOCK}{}", one("newcomer", "1.2.3"));
        assert_eq!(
            problems(NOTICES, &more),
            ["newcomer 1.2.3 is in Cargo.lock and not in THIRD-PARTY-NOTICES.md"]
        );
        let row = "| tokio | 1.0.0 | MIT | Linux |\n";
        let gpl = "| copyleft | 1.0.0 | GPL-2.0-only | - |\n";
        let notices = format!("{MARK}\n{row}{gpl}");
        let lock = one("tokio", "1.0.0") + &one("copyleft", "1.0.0");
        assert_eq!(
            problems(&notices, &lock),
            [
                "THIRD-PARTY-NOTICES.md lacks the text of MIT for tokio 1.0.0",
                "copyleft 1.0.0: GPL-2.0-only is not permissive"
            ]
        );
        let whole = format!("{MARK}\n{row}\n### other 1.0.0 (MIT), tokio 1.0.0 (MIT)\n");
        assert_eq!(problems(&whole, &one("tokio", "1.0.0")), [""; 0]);
        assert_eq!(
            problems(&whole, ""),
            ["tokio 1.0.0 is in THIRD-PARTY-NOTICES.md and not in Cargo.lock"]
        );
    }

    #[test]
    fn the_best_permissive_alternative_is_chosen() {
        let cases: &[(&str, Option<&[&str]>)] = &[
            ("MIT", Some(&["MIT"])),
            ("Apache-2.0 OR MIT", Some(&["MIT"])),
            ("MIT/Apache-2.0", Some(&["MIT"])),
            ("CC0-1.0 OR MIT-0 OR Apache-2.0", Some(&["MIT-0"])),
            ("Apache-2.0 OR GPL-2.0-only", Some(&["Apache-2.0"])),
            ("MIT OR Apache-2.0 OR LGPL-2.1-or-later", Some(&["MIT"])),
            (
                "(MIT OR Apache-2.0) AND Unicode-3.0",
                Some(&["MIT", "Unicode-3.0"]),
            ),
            ("MIT AND GPL-3.0-only OR Zlib", Some(&["Zlib"])),
            (
                "Apache-2.0 WITH LLVM-exception",
                Some(&["Apache-2.0 WITH LLVM-exception"]),
            ),
            ("(MIT OR Apache-2.0) AND GPL-3.0-only", None),
            ("GPL-2.0-only WITH Classpath-exception-2.0", None),
            ("MPL-2.0", None),
            ("CC-BY-SA-4.0", None),
            ("unknown", None),
            ("", None),
        ];
        for (expression, chosen) in cases {
            assert_eq!(choose(expression).as_deref(), *chosen, "{expression}");
        }
    }

    #[test]
    fn the_program_holds_its_own_pcre2_and_the_notices_say_so() {
        // Set in .cargo/config.toml: without it a PCRE2 of the system is taken.
        assert_eq!(option_env!("PCRE2_SYS_STATIC"), Some("1"));
        for words in [
            "BSD-3-Clause WITH PCRE2-exception",
            "EXEMPTION FOR BINARY LIBRARY-LIKE PACKAGES",
            "Stack-less Just-In-Time compiler",
            "Copyright (c) 2002-2021  K.Kosako",
            "Written by Henry Spencer.",
            "Copyright (c) The Rust Project Contributors",
        ] {
            assert!(NOTICES.contains(words), "{words}");
        }
    }

    #[test]
    fn a_source_file_that_follows_zsh_has_the_notice_of_that_file() {
        let root = crate::workspace_root();
        let mut dirs = vec![root.join("zeta-exec/src"), root.join("zeta-lex/src")];
        dirs.extend([root.join("zeta-parse/src"), root.join("zeta/src")]);
        let (mut files, mut missing) = (0, vec![]);
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let text = fs::read_to_string(&path).unwrap();
                // The comment at the top names them as Src/exec.c, exec.c or
                // Src/Zle/zle_{main,hist}.c.
                let head: Vec<_> = text.lines().take_while(|l| l.starts_with("//")).collect();
                let mut head = head.join(" ");
                while let Some((before, rest)) = head.split_once('{') {
                    let (names, after) = rest.split_once('}').unwrap_or((rest, ""));
                    let start = before.rfind([' ', '/']).map_or(0, |i| i + 1);
                    let (before, stem) = before.split_at(start);
                    let end = after.find(' ').unwrap_or(after.len());
                    let (tail, after) = after.split_at(end);
                    let tail = tail.trim_end_matches(['.', ',', ';', ':']);
                    let names = names.split(',').map(|name| format!("{stem}{name}{tail} "));
                    head = format!("{before}{}{after}", names.collect::<String>());
                }
                for word in head.split(|c: char| " (),;:/`".contains(c)) {
                    let word = word.trim_end_matches('.');
                    if word.ends_with(".c") && word.len() > 2 {
                        files += 1;
                        if !NOTICES.contains(&format!("/{word}`")) {
                            missing.push(format!("{}: {word}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
        assert!(files > 50, "{files}");
    }

    #[test]
    fn the_shell_functions_are_the_reviewed_ones_with_their_licence() {
        let listed: Vec<_> = include_str!("../../tools/zsh-functions.list")
            .lines()
            .map(|path| path.rsplit('/').next().unwrap())
            .chain(["LICENCE", "README.md"])
            .collect();
        assert_eq!(listed.len(), 1201);
        let mut there: Vec<_> = fs::read_dir(crate::workspace_root().join("functions"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let mut listed: Vec<_> = listed.into_iter().map(str::to_owned).collect();
        there.sort();
        listed.sort();
        assert_eq!(there, listed);
        let licence = include_str!("../../functions/LICENCE").replace("\r\n", "\n");
        let start = licence.find("The Z Shell is copyright").unwrap();
        assert!(
            NOTICES
                .replace("\r\n", "\n")
                .contains(licence[start..].trim_end())
        );
    }

    #[test]
    fn the_licence_of_zeta_is_the_plain_text() {
        let licence = include_str!("../../LICENSE").replace("\r\n", "\n");
        assert!(licence.starts_with(
            "BSD 3-Clause License\n\nCopyright (c) 2026, hypokrites-net\n\nRedistribution and use"
        ));
        assert_eq!(licence.lines().count(), 28);
        assert_eq!(env!("CARGO_PKG_LICENSE"), "BSD-3-Clause");
    }
}
