//! Checks of documents from the time before the first release: each builtin
//! that was missing then has a class. Neither the build nor another test needs
//! them, and without the documents nothing is checked here.
//!
//! The names come from `docs/1.0-GAPS.md`, the class of each from
//! `docs/1.0-BUILTINS.md`. Removing a name from the classification makes the
//! check fail.

use std::collections::BTreeSet;

const WORKFLOWS: &[&str] = &["core", "optional", "platform-only", "deferred"];

fn classification_problems(gaps: &str, doc: &str, log: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let inventory = inventory(gaps, &mut problems);
    let rows = classified(doc, &mut problems);
    let mut seen = BTreeSet::new();
    let mut counts = [0usize; 4];
    for row in &rows {
        let kind = workflow_index(&row.workflow);
        for name in &row.names {
            if !seen.insert(name.clone()) {
                problems.push(format!("{name}: more than one classification"));
            }
            if inventory.existing.contains(name) {
                problems.push(format!("{name}: already exists and is not a gap"));
            } else if !inventory.gaps.contains(name) {
                problems.push(format!("{name}: not listed as a builtin gap"));
            }
            if let Some(index) = kind {
                counts[index] += 1;
            }
        }
        problems.extend(row_problems(row));
    }
    for name in &inventory.gaps {
        if !seen.contains(name) {
            problems.push(format!("{name}: no workflow classification"));
        }
    }
    let sentence = format!(
        "Counted names: core {}, optional {}, platform-only {}, deferred {}.",
        counts[0], counts[1], counts[2], counts[3]
    );
    if !doc.contains(&sentence) {
        problems.push(format!("docs/1.0-BUILTINS.md must contain `{sentence}`"));
    }
    problems.extend(row6_problems(gaps));
    problems.extend(changelog_problems(log));
    problems
}

struct Inventory {
    gaps: BTreeSet<String>,
    existing: BTreeSet<String>,
}

struct ClassRow {
    workflow: String,
    names: Vec<String>,
    disposition: String,
    reason: String,
}

fn inventory(gaps: &str, problems: &mut Vec<String>) -> Inventory {
    let mut parsed = Inventory {
        gaps: BTreeSet::new(),
        existing: BTreeSet::new(),
    };
    let Some(section) = section(gaps, "Builtin inventory") else {
        problems.push("docs/1.0-GAPS.md has no builtin inventory".to_string());
        return parsed;
    };
    for row in table(section) {
        if row.first().is_some_and(|cell| cell == "State") {
            continue;
        }
        if row.len() != 3 {
            problems.push(format!(
                "builtin inventory row has {} cells, expected 3",
                row.len()
            ));
            continue;
        }
        let names = backtick_names(&row[1]);
        match row[0].as_str() {
            "Exists" => {
                if names.is_empty() {
                    problems.push("builtin inventory Exists row has no names".to_string());
                }
                parsed.existing.extend(names);
            }
            "Partial" | "Missing" => {
                if names.is_empty() {
                    problems.push(format!("builtin inventory {} row has no names", row[0]));
                }
                for name in names {
                    if parsed.existing.contains(&name) || !parsed.gaps.insert(name.clone()) {
                        problems.push(format!("{name}: repeated in the builtin inventory"));
                    }
                }
            }
            other => problems.push(format!("builtin inventory state {other} is unknown")),
        }
    }
    if mentions(section, "nocorrect") {
        parsed.gaps.insert("nocorrect".to_string());
    } else {
        problems.push("builtin inventory does not name nocorrect".to_string());
    }
    if gaps.contains(".zwc") {
        parsed.gaps.insert(".zwc".to_string());
    } else {
        problems.push("docs/1.0-GAPS.md does not name .zwc".to_string());
    }
    match non_command_names(gaps) {
        Ok(names) => {
            for name in names {
                parsed.gaps.insert(name);
            }
        }
        Err(error) => problems.push(error),
    }
    parsed
}

fn non_command_names(gaps: &str) -> Result<Vec<String>, String> {
    let Some(line) = gaps
        .lines()
        .find(|line| line.contains("Non-command gaps include "))
    else {
        return Err("docs/1.0-GAPS.md does not list non-command gaps".to_string());
    };
    let (_, rest) = line
        .split_once("Non-command gaps include ")
        .ok_or("docs/1.0-GAPS.md does not list non-command gaps")?;
    let phrase = rest
        .split_once(" (")
        .map(|(names, _)| names)
        .unwrap_or(rest);
    let phrase = phrase.replace(" and ", ", ");
    let mut names = Vec::new();
    for part in phrase.split(',') {
        let name = part.trim().trim_end_matches('.');
        if name.is_empty() {
            continue;
        }
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("non-command gap {name} is not a single name"));
        }
        names.push(name.to_string());
    }
    if names.is_empty() {
        return Err("non-command gap list is empty".to_string());
    }
    Ok(names)
}

fn classified(doc: &str, problems: &mut Vec<String>) -> Vec<ClassRow> {
    let Some(section) = section(doc, "Classification") else {
        problems.push("docs/1.0-BUILTINS.md has no classification table".to_string());
        return Vec::new();
    };
    let mut rows = Vec::new();
    for row in table(section) {
        if row.first().is_some_and(|cell| cell == "Workflow") {
            continue;
        }
        if row.len() != 4 {
            problems.push(format!(
                "classification row has {} cells, expected 4",
                row.len()
            ));
            continue;
        }
        let names = backtick_names(&row[1]);
        if names.is_empty() {
            problems.push(format!("classification row {} has no names", row[0]));
        }
        rows.push(ClassRow {
            workflow: row[0].clone(),
            names,
            disposition: row[2].clone(),
            reason: row[3].clone(),
        });
    }
    if rows.is_empty() {
        problems.push("docs/1.0-BUILTINS.md classification table is empty".to_string());
    }
    rows
}

fn row_problems(row: &ClassRow) -> Vec<String> {
    let mut problems = Vec::new();
    if !WORKFLOWS.contains(&row.workflow.as_str()) {
        for name in &row.names {
            problems.push(format!(
                "{name}: workflow {} is not core, optional, platform-only or deferred",
                row.workflow
            ));
        }
        return problems;
    }
    if row.disposition.is_empty() || row.reason.is_empty() {
        for name in &row.names {
            problems.push(format!("{name}: missing disposition or reason"));
        }
    }
    // The classes stayed when every proposed deferral was dropped.
    if row.workflow != "core" {
        if !row.disposition.starts_with("**in scope for 1.0**")
            || row.reason.contains("owner to confirm")
        {
            for name in &row.names {
                problems.push(format!("{name}: expected confirmed 1.0 scope"));
            }
        }
    } else if !row.disposition.contains("finish for 1.0") || row.reason.contains("owner to confirm")
    {
        for name in &row.names {
            problems.push(format!("{name}: core disposition must say finish for 1.0"));
        }
    }
    problems
}

fn workflow_index(workflow: &str) -> Option<usize> {
    WORKFLOWS.iter().position(|kind| *kind == workflow)
}

fn row6_problems(gaps: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let rows: Vec<&str> = gaps
        .lines()
        .filter(|line| line.starts_with("| 6 |"))
        .collect();
    if rows.len() != 1 {
        problems.push(format!("docs/1.0-GAPS.md has {} row 6 lines", rows.len()));
        return problems;
    }
    for needle in ["1.0-BUILTINS.md", "State: done (", "Linux check pending"] {
        if !rows[0].contains(needle) {
            problems.push(format!("row 6 must contain {needle}"));
        }
    }
    problems
}

fn changelog_problems(log: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(unreleased) = log.split("## Unreleased").nth(1) else {
        problems.push("docs/1.0-CHANGELOG.md has no Unreleased section".to_string());
        return problems;
    };
    let section = unreleased.split("\n## ").next().unwrap_or(unreleased);
    if !section.contains("1.0-BUILTINS.md") {
        problems.push("docs/1.0-CHANGELOG.md Unreleased must name 1.0-BUILTINS.md".to_string());
    }
    problems
}

fn mentions(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .any(|part| part == word)
}

fn section<'a>(doc: &'a str, heading: &str) -> Option<&'a str> {
    let marker = format!("## {heading}");
    let start = doc.find(&marker)? + marker.len();
    let rest = &doc[start..];
    Some(match rest.find("\n## ") {
        Some(end) => &rest[..end],
        None => rest,
    })
}

fn cells(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    if !line.starts_with('|') {
        return None;
    }
    let mut parts: Vec<String> = line
        .split('|')
        .skip(1)
        .map(|cell| cell.trim().to_string())
        .collect();
    if parts.last().is_some_and(|cell| cell.is_empty()) {
        parts.pop();
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts)
}

fn is_rule(row: &[String]) -> bool {
    row.iter()
        .all(|cell| !cell.is_empty() && cell.chars().all(|c| c == '-' || c == ':'))
}

fn table(section_text: &str) -> Vec<Vec<String>> {
    section_text
        .lines()
        .filter_map(cells)
        .filter(|row| !is_rule(row))
        .collect()
}

fn backtick_names(cell: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = cell;
    while let Some(start) = rest.find('`') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('`') else {
            break;
        };
        names.extend(rest[..end].split_whitespace().map(str::to_string));
        rest = &rest[end + 1..];
    }
    names
}

struct Documents {
    gaps: String,
    doc: String,
    log: String,
}

impl Documents {
    fn problems_for(&self, doc: &str) -> Vec<String> {
        classification_problems(&self.gaps, doc, &self.log)
    }
}

/// The documents, or `None` and a line that says so in a copy without them.
fn documents(test: &str) -> Option<Documents> {
    let read = |name: &str| {
        std::fs::read_to_string(xtask::workspace_root().join(name))
            .map_err(|error| std::io::Error::other(format!("{name}: {error}")))
    };
    let all = || {
        Ok(Documents {
            gaps: read("docs/1.0-GAPS.md")?,
            doc: read("docs/1.0-BUILTINS.md")?,
            log: read("docs/1.0-CHANGELOG.md")?,
        })
    };
    xtask::or_skip(test, all())
}

#[test]
fn published_classification_is_complete() {
    let Some(all) = documents("published_classification_is_complete") else {
        return;
    };
    let problems = all.problems_for(&all.doc);
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn removing_a_classified_name_fails() {
    let Some(all) = documents("removing_a_classified_name_fails") else {
        return;
    };
    let doc = all.doc.replace("autoload unfunction`", "autoload`");
    assert_ne!(doc, all.doc);
    let problems = all.problems_for(&doc);
    assert!(
        problems
            .iter()
            .any(|problem| problem == "unfunction: no workflow classification"),
        "{problems:#?}"
    );
}

#[test]
fn removing_punctuation_names_fails() {
    let Some(all) = documents("removing_punctuation_names_fails") else {
        return;
    };
    // `-` exists now, so its row is made a gap again here.
    let gaps = all.gaps.replace(
        "| Exists | `- builtin command exec noglob`",
        "| Partial | `- builtin command exec noglob`",
    );
    assert_ne!(gaps, all.gaps);
    let missing = "-: no workflow classification".to_string();
    let named = all.doc.replace(
        "| core | `nocorrect` |",
        "| core | `- builtin command exec noglob nocorrect` |",
    );
    assert_ne!(named, all.doc);
    assert!(!classification_problems(&gaps, &named, &all.log).contains(&missing));
    let dash = named.replace("`- builtin command", "`builtin command");
    assert_ne!(dash, named);
    let dash_problems = classification_problems(&gaps, &dash, &all.log);
    assert!(dash_problems.contains(&missing), "{dash_problems:#?}");
    // `[` exists now, so its row is made a gap again as well.
    let gaps = all
        .gaps
        .replace("| Exists | `test [ let`", "| Partial | `test [ let`");
    assert_ne!(gaps, all.gaps);
    let bracket = all
        .doc
        .replace("| core | `nocorrect` |", "| core | `test let nocorrect` |");
    assert_ne!(bracket, all.doc);
    let bracket_problems = classification_problems(&gaps, &bracket, &all.log);
    assert!(
        bracket_problems
            .iter()
            .any(|problem| problem == "[: no workflow classification"),
        "{bracket_problems:#?}"
    );
    let dot = all.doc.replace(
        "`. source functions autoload unfunction`",
        "`source functions autoload unfunction`",
    );
    assert_ne!(dot, all.doc);
    let dot_problems = all.problems_for(&dot);
    assert!(
        dot_problems
            .iter()
            .any(|problem| problem == ".: no workflow classification"),
        "{dot_problems:#?}"
    );
}

#[test]
fn removing_zwc_fails() {
    let Some(all) = documents("removing_zwc_fails") else {
        return;
    };
    let doc = all.doc.replace("`zcompile .zwc`", "`zcompile`");
    assert_ne!(doc, all.doc);
    let problems = all.problems_for(&doc);
    assert!(
        problems
            .iter()
            .any(|problem| problem == ".zwc: no workflow classification"),
        "{problems:#?}"
    );
}

#[test]
fn removing_the_owner_mark_fails() {
    let Some(all) = documents("removing_the_owner_mark_fails") else {
        return;
    };
    let doc = all.doc.replace(
        "| deferred | `zcompile .zwc` | **in scope for 1.0**",
        "| deferred | `zcompile .zwc` |",
    );
    assert_ne!(doc, all.doc);
    let problems = all.problems_for(&doc);
    assert!(
        problems
            .iter()
            .any(|problem| problem == "zcompile: expected confirmed 1.0 scope"),
        "{problems:#?}"
    );
}

#[test]
fn a_core_row_marked_deferred_without_the_mark_fails() {
    let Some(all) = documents("a_core_row_marked_deferred_without_the_mark_fails") else {
        return;
    };
    let doc = all.doc.replace(
        "| core | `bindkey zle` | finish for 1.0 |",
        "| deferred | `bindkey zle` | leave the editor out of 1.0 |",
    );
    assert_ne!(doc, all.doc);
    let problems = all.problems_for(&doc);
    assert!(
        problems
            .iter()
            .any(|problem| problem == "zle: expected confirmed 1.0 scope"),
        "{problems:#?}"
    );
}

#[test]
fn an_existing_builtin_is_rejected() {
    let Some(all) = documents("an_existing_builtin_is_rejected") else {
        return;
    };
    let doc = all.doc.replace(
        "Counted names:",
        "| core | `echo` | finish for 1.0 | not a gap |\n\nCounted names:",
    );
    assert_ne!(doc, all.doc);
    let problems = all.problems_for(&doc);
    assert!(
        problems
            .iter()
            .any(|problem| problem == "echo: already exists and is not a gap"),
        "{problems:#?}"
    );
}

#[test]
fn gaps_row_must_point_at_the_classification() {
    let Some(all) = documents("gaps_row_must_point_at_the_classification") else {
        return;
    };
    let gaps = all.gaps.replace("1.0-BUILTINS.md", "1.0-MISSING.md");
    assert_ne!(gaps, all.gaps);
    let problems = classification_problems(&gaps, &all.doc, &all.log);
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("1.0-BUILTINS.md")),
        "{problems:#?}"
    );
}

#[test]
fn changelog_must_name_the_classification() {
    let Some(all) = documents("changelog_must_name_the_classification") else {
        return;
    };
    let problems = classification_problems(&all.gaps, &all.doc, "## Unreleased\n\n- nothing\n");
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("1.0-BUILTINS.md")),
        "{problems:#?}"
    );
}
