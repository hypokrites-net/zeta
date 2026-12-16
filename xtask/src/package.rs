//! Release rules for scratch builds and handoff files (T206).
//!
//! `.gitignore` is what keeps `target-gemini/` and other `target-*/` directories
//! untracked. `git archive` reads `.gitattributes` `export-ignore`. Each crate
//! package reads its own `exclude` list. This module interprets those files.
//! It does not start a process.

use std::{fs, path::Path};

#[derive(Debug)]
struct Pattern {
    raw: String,
}

impl Pattern {
    fn parse(raw: &str) -> Self {
        Self {
            raw: raw.to_string(),
        }
    }

    fn matches(&self, rel: &str) -> bool {
        // A trailing slash marks a directory. The name still ignores that
        // directory and every path inside it.
        let body = self.raw.trim_end_matches('/');
        rel.split(['/', '\\'])
            .filter(|part| !part.is_empty())
            .any(|part| glob_one(body, part))
    }
}

fn glob_one(pat: &str, name: &str) -> bool {
    let Some((prefix, suffix)) = pat.split_once('*') else {
        return pat == name;
    };
    if prefix.contains('*') || suffix.contains('*') {
        return false;
    }
    name.len() >= prefix.len() + suffix.len() && name.starts_with(prefix) && name.ends_with(suffix)
}

fn patterns(text: &str) -> Vec<Pattern> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            Some(Pattern::parse(line))
        })
        .collect()
}

fn attribute_patterns(text: &str) -> Vec<Pattern> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let mut parts = line.split_whitespace();
            let pattern = parts.next()?;
            let ignored = parts.any(|attr| attr == "export-ignore");
            ignored.then(|| Pattern::parse(pattern))
        })
        .collect()
}

fn string_array(toml: &str, key: &str) -> Result<Vec<String>, String> {
    let needle = format!("{key} = [");
    let pos = toml
        .find(&needle)
        .ok_or_else(|| format!("missing `{key}`"))?;
    let mut rest = &toml[pos + needle.len()..];
    let mut items = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.starts_with(']') {
            return Ok(items);
        }
        if !rest.starts_with('"') {
            return Err(format!("expected a string in `{key}`"));
        }
        rest = &rest[1..];
        let end = rest
            .find('"')
            .ok_or_else(|| format!("unterminated string in `{key}`"))?;
        items.push(rest[..end].to_string());
        rest = &rest[end + 1..];
        rest = rest.trim_start();
        if rest.starts_with(',') {
            rest = &rest[1..];
        }
    }
}

pub struct ReleaseRules {
    gitignore: Vec<Pattern>,
    export_ignore: Vec<Pattern>,
    members: Vec<(String, Vec<Pattern>)>,
}

impl ReleaseRules {
    pub fn load(root: &Path) -> Result<Self, String> {
        let gitignore =
            patterns(&fs::read_to_string(root.join(".gitignore")).map_err(|e| e.to_string())?);
        let export_ignore = attribute_patterns(
            &fs::read_to_string(root.join(".gitattributes")).map_err(|e| e.to_string())?,
        );
        let workspace = fs::read_to_string(root.join("Cargo.toml")).map_err(|e| e.to_string())?;
        let mut members = Vec::new();
        for member in string_array(&workspace, "members")? {
            let manifest = fs::read_to_string(root.join(&member).join("Cargo.toml"))
                .map_err(|e| format!("{member}: {e}"))?;
            let exclude = string_array(&manifest, "exclude")
                .map_err(|e| format!("{member}: {e}"))?
                .into_iter()
                .map(|raw| Pattern::parse(&raw))
                .collect();
            members.push((member, exclude));
        }
        Ok(Self {
            gitignore,
            export_ignore,
            members,
        })
    }

    pub fn ignored_for_tracking(&self, rel: &str) -> bool {
        self.gitignore.iter().any(|pattern| pattern.matches(rel))
    }

    pub fn archive_includes(&self, rel: &str) -> bool {
        !self
            .export_ignore
            .iter()
            .any(|pattern| pattern.matches(rel))
    }

    pub fn crate_includes(&self, member: &str, rel: &str) -> Result<bool, String> {
        let patterns = self
            .members
            .iter()
            .find(|(name, _)| name == member)
            .map(|(_, patterns)| patterns)
            .ok_or_else(|| format!("unknown member {member}"))?;
        Ok(!patterns.iter().any(|pattern| pattern.matches(rel)))
    }

    #[cfg(test)]
    fn has_ignore(&self, raw: &str) -> bool {
        self.gitignore.iter().any(|pattern| pattern.raw == raw)
    }

    #[cfg(test)]
    fn has_export(&self, raw: &str) -> bool {
        self.export_ignore.iter().any(|pattern| pattern.raw == raw)
    }
}

pub fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or(Path::new(env!("CARGO_MANIFEST_DIR")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> ReleaseRules {
        ReleaseRules::load(workspace_root()).unwrap()
    }

    #[test]
    fn scratch_directories_and_handoffs_are_ignored() {
        let rules = rules();
        for raw in [
            "target/",
            ".target/",
            "target-gemini/",
            "target-*/",
            "*.pdb",
            "REPORT.md",
            "*.patch",
        ] {
            assert!(rules.has_ignore(raw), "missing gitignore pattern {raw}");
        }
        for rel in [
            "target-gemini/debug/zeta",
            "target-grok/out",
            "zeta/target-gemini/a.o",
            "nested/target-codex/x",
            "target/debug/zeta",
            ".target/x",
            "REPORT.md",
            "notes/REPORT.md",
            "fix.patch",
            "handoff/T206.patch",
            "foo.pdb",
        ] {
            assert!(rules.ignored_for_tracking(rel), "{rel} should be ignored");
        }
        for rel in [
            "zeta/src/main.rs",
            "zeta-exec/src/version.rs",
            "docs/1.0-GAPS.md",
            "CHANGELOG.md",
            "tools/install-zsh-functions.sh",
            "Cargo.toml",
        ] {
            assert!(
                !rules.ignored_for_tracking(rel),
                "{rel} should stay tracked"
            );
        }
    }

    #[test]
    fn release_archives_and_crate_packages_omit_handoffs() {
        let rules = rules();
        for raw in ["REPORT.md", "*.patch", "target-gemini/", "target-*/"] {
            assert!(rules.has_export(raw), "missing export-ignore {raw}");
        }
        for rel in [
            "REPORT.md",
            "docs/REPORT.md",
            "fix.patch",
            "target-gemini/debug/zeta",
            "xtask/target-grok/x",
        ] {
            assert!(
                !rules.archive_includes(rel),
                "{rel} should stay out of git archive"
            );
        }
        assert!(rules.archive_includes("zeta/src/main.rs"));
        assert!(rules.archive_includes("README.md"));
        assert!(rules.archive_includes("LICENSE.md"));

        assert!(!rules.members.is_empty());
        for (member, _) in &rules.members {
            assert!(
                rules.crate_includes(member, "Cargo.toml").unwrap(),
                "{member}"
            );
            for rel in ["REPORT.md", "a.patch", "target-gemini/a", "target-codex/a"] {
                assert!(
                    !rules.crate_includes(member, rel).unwrap(),
                    "{member} packages {rel}"
                );
            }
        }
    }

    #[test]
    fn tracked_tree_has_no_scratch_or_handoff_paths_outside_the_rules() {
        let root = workspace_root();
        let rules = rules();
        let mut leaked = Vec::new();
        walk(root, root, &rules, &mut leaked);
        assert!(
            leaked.is_empty(),
            "paths outside the ignore rules: {leaked:?}"
        );
    }

    fn walk(root: &Path, dir: &Path, rules: &ReleaseRules, leaked: &mut Vec<String>) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git" {
                continue;
            }
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if rules.ignored_for_tracking(&rel) {
                continue;
            }
            let scratch = rel
                .split('/')
                .any(|part| part == "target" || part == ".target" || part.starts_with("target-"));
            let handoff =
                rel == "REPORT.md" || rel.ends_with("/REPORT.md") || rel.ends_with(".patch");
            if scratch || handoff {
                leaked.push(rel);
                continue;
            }
            if path.is_dir() {
                walk(root, &path, rules, leaked);
            }
        }
    }

    #[test]
    fn function_install_keeps_the_compatibility_version() {
        let script = include_str!("../../tools/install-zsh-functions.sh");
        assert!(script.contains(zeta_exec::ZSH_VERSION));
        assert!(!script.contains(zeta_exec::PUBLIC_BUILD));
        assert_eq!(zeta_exec::ZSH_VERSION, "5.9.999.3-test");
    }
}
