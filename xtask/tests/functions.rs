//! The folder `functions` holds zsh's shell functions, and none of them may be
//! under a licence that asks for more than its notice.
use std::{collections::BTreeSet, fs};

const LIST: &str = include_str!("../../tools/zsh-functions.list");
const NOTICES: &str = include_str!("../../THIRD-PARTY-NOTICES.md");

/// Lines that speak of such a licence without being under it: the file, a part
/// of the line and what it is. Look at the file before a line comes in here.
const REVIEWED: &[(&str, &str, &str)] = &[
    (
        "_composer",
        "GNU General Public License v",
        "a licence that a package can name",
    ),
    (
        "_composer",
        "GNU Lesser General Public License v",
        "a licence that a package can name",
    ),
    ("_grep", "gpl2", "a name for the older versions of GNU grep"),
    (
        "_luarocks",
        "(e.g. \"MIT/X11\" or \"GNU GPL v3\")",
        "an example for an option",
    ),
];
/// What the files say that are under the licence of zsh.
const OF_ZSH: &str = "distributed under the same bsd-ish license as zsh itself.";

fn of_zsh(line: &str) -> bool {
    line.trim_matches(['#', ' ']).to_lowercase() == OF_ZSH
}

/// The lines of a file that name a refused licence or one that must be read.
fn refused(name: &str, text: &str) -> Vec<String> {
    let suspicious = |line: &str| {
        let line = line.to_lowercase().replace(['-', '_'], " ");
        let word = |word: &str| {
            let short = ["gplv", "lgpl", "agpl", "gfdl"];
            short.iter().any(|name| word.starts_with(name))
                || [
                    "gpl", "gpl2", "gpl3", "mpl", "ofl", "eupl", "cddl", "epl", "sspl", "busl",
                ]
                .contains(&word)
        };
        line.split(|c: char| !c.is_alphanumeric()).any(word)
            || [
                "public licen",
                "free software foundation",
                "copyleft",
                "share alike",
                "sharealike",
                "by sa",
                "by nc",
                "non commercial",
                "noncommercial",
                "open font",
                "same licen",
                "same terms",
                "same conditions",
                "licensed under",
                "licenced under",
                "released under",
                "distributed under",
                "under the terms",
            ]
            .iter()
            .any(|phrase| line.contains(phrase))
    };
    text.lines()
        .enumerate()
        .filter(|(_, line)| suspicious(line) && !of_zsh(line))
        .filter(|(_, line)| {
            !REVIEWED
                .iter()
                .any(|(file, part, _)| *file == name && line.contains(part))
        })
        .map(|(at, line)| format!("{name}:{}: {}", at + 1, line.trim()))
        .collect()
}

/// Whether a comment of the file is a notice of its own.
fn has_notice(text: &str) -> bool {
    text.lines()
        .filter_map(|line| line.trim_start().strip_prefix('#'))
        .map(str::to_lowercase)
        .any(|line| line.contains("copyright (c)") || line.contains("distributed under"))
}

fn functions() -> Vec<(String, String)> {
    let folder = xtask::workspace_root().join("functions");
    let mut files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|file| {
            let path = file.unwrap().path();
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            (name, text)
        })
        .filter(|(name, _)| !["LICENCE", "README.md"].contains(&name.as_str()))
        .collect();
    files.sort();
    files
}

#[test]
fn the_folder_holds_the_files_of_the_list() {
    let listed: Vec<_> = LIST
        .lines()
        .map(|path| path.rsplit('/').next().unwrap())
        .collect();
    let names: BTreeSet<_> = listed.iter().copied().collect();
    assert_eq!(names.len(), listed.len(), "two files have one name");
    let functions = functions();
    let there: BTreeSet<_> = functions.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(there, names);
    assert!(there.len() > 1000);
}

#[test]
fn no_function_is_under_a_refused_licence() {
    let found: Vec<_> = functions()
        .iter()
        .flat_map(|(name, text)| refused(name, text))
        .collect();
    assert!(
        found.is_empty(),
        "leave the file out, or name the line in REVIEWED:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_reviewed_lines_are_still_there() {
    let functions = functions();
    for (file, part, reason) in REVIEWED {
        let text = functions.iter().find(|(name, _)| name == file);
        assert!(
            text.is_some_and(|(_, text)| text.contains(part)),
            "{file}: {part}: {reason}"
        );
    }
}

#[test]
fn a_refused_licence_is_seen() {
    for line in [
        "# This file is released under the GPLv2.",
        "## it under the terms of the GNU General Public License as published by",
        "# License: LGPL-2.1-or-later",
        "# Licence: GPL",
        "# SPDX-License-Identifier: MPL-2.0",
        "# Mozilla Public Licence",
        "# CC-BY-SA 4.0",
        "# Creative Commons Attribution-ShareAlike",
        "# SIL OFL 1.1",
        "# for non-commercial use",
        "# This file has the same licence as foo.",
        "# May be used under the same terms as Perl itself.",
    ] {
        assert_eq!(refused("_foo", line), [format!("_foo:1: {line}")]);
    }
    for line in [
        "## Distributed under the same BSD-ish license as zsh itself.",
        "  '(- 1)--license[display licensing information]'",
        "  -mplslabel -in -out",
        "#compdef mplayer gmplayer",
    ] {
        assert_eq!(refused("_foo", line), [""; 0]);
    }
    // What is reviewed in one file is not in another.
    let line = "  gnu=gnu gpl2='(2.5.1|GNU compatible)' unix --version";
    assert_eq!(refused("_grep", line).len(), 0);
    assert_eq!(refused("_foo", line).len(), 1);
}

#[test]
fn the_notices_name_the_functions_with_a_notice() {
    let notices = NOTICES.replace("\r\n", "\n");
    let (_, rest) = notices
        .split_once("### Shell functions of zsh\n")
        .expect("a section about the functions");
    let section = rest.split("\n## ").next().unwrap();
    let named: BTreeSet<_> = section.split('`').skip(1).step_by(2).collect();
    let mut count = 0;
    for (name, text) in functions() {
        if has_notice(&text) {
            count += 1;
            assert!(named.contains(name.as_str()), "{name} has a notice");
        }
    }
    assert!(count > 30, "{count}");
}
