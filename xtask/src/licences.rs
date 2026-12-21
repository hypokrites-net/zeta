//! D21 check for the locked package licences and the staged notices (T208).
//!
//! Permissive licences are allowed. GPL, LGPL, AGPL, MPL, CC-BY-SA and OFL are
//! forbidden. An `OR` expression is allowed when a permissive alternative is
//! the one zeta uses. The check reads files already in the tree. It does not
//! start a process or use the network.

/// T77 reviewed this many paths in `tools/zsh-functions.list`.
const REVIEWED_FUNCTIONS: usize = 272;

const PERMISSIVE: &[&str] = &[
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "CC0-1.0",
    "ISC",
    "MIT",
    "MIT-0",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
];

const NOTICE_FILES: &[&str] = &[
    "LICENSE.md",
    "LICENSE-PCRE2",
    "LICENSE-self_cell",
    "tools/zsh-functions.list",
    "tools/install-zsh-functions.sh",
];

/// SPDX fields supplied with the locked metadata. `Cargo.lock` holds the names
/// and versions; it does not hold the SPDX field.
struct LockedPackage {
    name: &'static str,
    version: &'static str,
    licence: &'static str,
}

const LOCKED: &[LockedPackage] = &[
    LockedPackage {
        name: "arrayvec",
        version: "0.7.9",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "bitflags",
        version: "2.13.2",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "blake3",
        version: "1.8.9",
        licence: "CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception",
    },
    LockedPackage {
        name: "block-buffer",
        version: "0.10.4",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "bytes",
        version: "1.12.2",
        licence: "MIT",
    },
    LockedPackage {
        name: "cc",
        version: "1.12.0",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "cfg-if",
        version: "1.0.5",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "constant_time_eq",
        version: "0.6.2",
        licence: "CC0-1.0 OR MIT-0 OR Apache-2.0",
    },
    LockedPackage {
        name: "cpufeatures",
        version: "0.2.17",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "cpufeatures",
        version: "0.3.1",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "crypto-common",
        version: "0.1.7",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "digest",
        version: "0.10.7",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "equivalent",
        version: "1.0.3",
        licence: "Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "errno",
        version: "0.3.15",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "fastrand",
        version: "2.5.0",
        licence: "Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "find-msvc-tools",
        version: "0.1.16",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "foldhash",
        version: "0.2.0",
        licence: "Zlib",
    },
    LockedPackage {
        name: "generic-array",
        version: "0.14.7",
        licence: "MIT",
    },
    LockedPackage {
        name: "getrandom",
        version: "0.3.4",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "getrandom",
        version: "0.4.4",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "hashbrown",
        version: "0.17.2",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "hmac",
        version: "0.12.1",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "indexmap",
        version: "2.15.0",
        licence: "Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "itoa",
        version: "1.0.19",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "jobserver",
        version: "0.1.36",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "libc",
        version: "0.2.191",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "liminal-net",
        version: "0.2.5",
        licence: "0BSD",
    },
    LockedPackage {
        name: "linux-raw-sys",
        version: "0.12.1",
        licence: "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "memchr",
        version: "2.8.4",
        licence: "Unlicense OR MIT",
    },
    LockedPackage {
        name: "mio",
        version: "1.2.6",
        licence: "MIT",
    },
    LockedPackage {
        name: "once_cell",
        version: "1.21.4",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "onig",
        version: "6.5.3",
        licence: "MIT",
    },
    LockedPackage {
        name: "onig_sys",
        version: "69.9.3",
        licence: "MIT",
    },
    LockedPackage {
        name: "pcre2-sys",
        version: "0.2.10",
        licence: "Unlicense OR MIT",
    },
    LockedPackage {
        name: "pin-project-lite",
        version: "0.2.19",
        licence: "Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "pkg-config",
        version: "0.3.34",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "proc-macro2",
        version: "1.0.107",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "quote",
        version: "1.0.47",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "r-efi",
        version: "5.3.0",
        licence: "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
    },
    LockedPackage {
        name: "r-efi",
        version: "7.2.0",
        licence: "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
    },
    LockedPackage {
        name: "rustix",
        version: "1.1.6",
        licence: "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "rustversion",
        version: "1.0.23",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "self_cell",
        version: "1.3.0",
        licence: "Apache-2.0 OR GPL-2.0-only",
    },
    LockedPackage {
        name: "serde",
        version: "1.0.230",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "serde_core",
        version: "1.0.230",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "serde_derive",
        version: "1.0.230",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "serde_json",
        version: "1.0.157",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "sha1",
        version: "0.10.7",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "sha2",
        version: "0.10.9",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "shlex",
        version: "2.0.1",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "socket2",
        version: "0.6.7",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "subtle",
        version: "2.6.1",
        licence: "BSD-3-Clause",
    },
    LockedPackage {
        name: "syn",
        version: "3.0.10",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "tempfile",
        version: "3.27.0",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "thiserror",
        version: "2.0.21",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "thiserror-impl",
        version: "2.0.21",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "tokio",
        version: "1.54.2",
        licence: "MIT",
    },
    LockedPackage {
        name: "tokio-macros",
        version: "2.7.2",
        licence: "MIT",
    },
    LockedPackage {
        name: "typenum",
        version: "1.20.1",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "unicode-ident",
        version: "1.0.27",
        licence: "(MIT OR Apache-2.0) AND Unicode-3.0",
    },
    LockedPackage {
        name: "unicode-width",
        version: "0.2.3",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "version_check",
        version: "0.9.5",
        licence: "MIT/Apache-2.0",
    },
    LockedPackage {
        name: "wasi",
        version: "0.11.1+wasi-snapshot-preview1",
        licence: "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "wasip2",
        version: "1.0.4+wasi-0.2.12",
        licence: "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "windows-link",
        version: "0.2.1",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "windows-sys",
        version: "0.61.2",
        licence: "MIT OR Apache-2.0",
    },
    LockedPackage {
        name: "wit-bindgen",
        version: "0.57.1",
        licence: "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    },
    LockedPackage {
        name: "xtask",
        version: "0.1.0",
        licence: "unknown",
    },
    LockedPackage {
        name: "zeta",
        version: "0.1.0",
        licence: "unknown",
    },
    LockedPackage {
        name: "zeta-exec",
        version: "0.1.0",
        licence: "unknown",
    },
    LockedPackage {
        name: "zeta-lex",
        version: "0.1.0",
        licence: "unknown",
    },
    LockedPackage {
        name: "zeta-parse",
        version: "0.1.0",
        licence: "unknown",
    },
    LockedPackage {
        name: "zmij",
        version: "1.0.23",
        licence: "MIT",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Ok,
    Unclear,
    Forbidden,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Unclear => "unclear",
            Self::Forbidden => "forbidden",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "ok" => Some(Self::Ok),
            "unclear" => Some(Self::Unclear),
            "forbidden" => Some(Self::Forbidden),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Classification {
    verdict: Verdict,
    /// Permissive alternative zeta can use when the expression also contains
    /// something else. Empty when every alternative is already permissive.
    selected: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Permissive,
    Forbidden,
    Unclear,
}

struct RowExpectation {
    verdict: Verdict,
    cite: Option<String>,
    declined: Vec<String>,
}

struct InventoryInputs<'a> {
    doc: &'a str,
    gaps: &'a str,
    license_md: &'a str,
    self_cell_notice: &'a str,
    pcre2_notice: &'a str,
    function_list: &'a str,
    installer: &'a str,
    workspace_toml: &'a str,
    lockfile: &'a str,
}

struct DepRow {
    name: String,
    version: String,
    licence: String,
    verdict: Verdict,
    reason: String,
}

struct NoteRow {
    path: String,
    verdict: Verdict,
    reason: String,
}

fn classify(licence: &str) -> Classification {
    let licence = licence.trim();
    if licence.is_empty() || licence.eq_ignore_ascii_case("unknown") {
        return Classification {
            verdict: Verdict::Unclear,
            selected: None,
        };
    }
    // The old `A/B` form (version_check) means `A OR B`.
    if licence.contains('/') && !licence.contains(' ') {
        return combine_or(&licence.replace('/', " OR "));
    }
    // `(A OR B) AND C`, as unicode-ident: both sides must be allowed.
    if let Some(rest) = licence.strip_prefix('(')
        && let Some((group, tail)) = rest.split_once(") AND ")
        && !group.contains(['(', ')'])
        && !tail.contains(['(', ')'])
        && !tail.contains(" OR ")
    {
        let (left, right) = (classify(group), classify(tail));
        return Classification {
            verdict: match (left.verdict, right.verdict) {
                (Verdict::Ok, Verdict::Ok) => Verdict::Ok,
                (Verdict::Forbidden, _) | (_, Verdict::Forbidden) => Verdict::Forbidden,
                _ => Verdict::Unclear,
            },
            selected: left.selected,
        };
    }
    if licence.contains(" AND ") && licence.contains(" OR ") {
        return Classification {
            verdict: Verdict::Unclear,
            selected: None,
        };
    }
    if licence.contains(" AND ") {
        return combine_and(licence);
    }
    if licence.contains(" OR ") {
        return combine_or(licence);
    }
    classify_one(licence)
}

fn classify_one(id: &str) -> Classification {
    Classification {
        verdict: match kind_of(id) {
            Kind::Permissive => Verdict::Ok,
            Kind::Forbidden => Verdict::Forbidden,
            Kind::Unclear => Verdict::Unclear,
        },
        selected: None,
    }
}

fn combine_or(licence: &str) -> Classification {
    let parts = alternatives(licence, " OR ");
    if parts.is_empty() {
        return Classification {
            verdict: Verdict::Unclear,
            selected: None,
        };
    }
    let mut selected = None;
    let mut any_permissive = false;
    let mut any_forbidden = false;
    let mut any_unclear = false;
    for part in parts {
        match kind_of(part) {
            Kind::Permissive => {
                any_permissive = true;
                if selected.is_none() {
                    selected = Some(part.to_string());
                }
            }
            Kind::Forbidden => any_forbidden = true,
            Kind::Unclear => any_unclear = true,
        }
    }
    if any_permissive && (any_forbidden || any_unclear) {
        return Classification {
            verdict: Verdict::Ok,
            selected,
        };
    }
    if any_permissive {
        return Classification {
            verdict: Verdict::Ok,
            selected: None,
        };
    }
    if any_forbidden && !any_unclear {
        return Classification {
            verdict: Verdict::Forbidden,
            selected: None,
        };
    }
    Classification {
        verdict: Verdict::Unclear,
        selected: None,
    }
}

fn combine_and(licence: &str) -> Classification {
    let parts = alternatives(licence, " AND ");
    if parts.is_empty() {
        return Classification {
            verdict: Verdict::Unclear,
            selected: None,
        };
    }
    let mut any_forbidden = false;
    let mut any_unclear = false;
    for part in parts {
        match kind_of(part) {
            Kind::Forbidden => any_forbidden = true,
            Kind::Unclear => any_unclear = true,
            Kind::Permissive => {}
        }
    }
    let verdict = if any_forbidden {
        Verdict::Forbidden
    } else if any_unclear {
        Verdict::Unclear
    } else {
        Verdict::Ok
    };
    Classification {
        verdict,
        selected: None,
    }
}

fn alternatives<'a>(licence: &'a str, joiner: &str) -> Vec<&'a str> {
    licence
        .split(joiner)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

fn kind_of(id: &str) -> Kind {
    if is_permissive(id) {
        Kind::Permissive
    } else if is_forbidden(id) {
        Kind::Forbidden
    } else {
        Kind::Unclear
    }
}

fn is_permissive(id: &str) -> bool {
    PERMISSIVE.contains(&id)
}

fn is_forbidden(id: &str) -> bool {
    let base = id.split(" WITH ").next().unwrap_or(id).trim();
    let base = base.to_ascii_uppercase();
    if base.contains("CC-BY-SA") {
        return true;
    }
    base.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| {
            token.contains("GPL")
                || token == "MPL"
                || token.starts_with("MPL")
                || token == "OFL"
                || token.starts_with("OFL")
        })
}

fn forbidden_alternatives(licence: &str) -> Vec<String> {
    if licence.contains(" AND ") {
        return Vec::new();
    }
    alternatives(licence, " OR ")
        .into_iter()
        .filter(|part| is_forbidden(part))
        .map(|part| part.to_string())
        .collect()
}

fn expectation(licence: &str, workspace: bool, own: Verdict) -> RowExpectation {
    if licence == "unknown" && workspace {
        return match own {
            Verdict::Ok => RowExpectation {
                verdict: Verdict::Ok,
                cite: Some("0BSD".to_string()),
                declined: Vec::new(),
            },
            other => RowExpectation {
                verdict: other,
                cite: None,
                declined: Vec::new(),
            },
        };
    }
    let class = classify(licence);
    let declined = if class.verdict == Verdict::Ok {
        forbidden_alternatives(licence)
    } else {
        Vec::new()
    };
    RowExpectation {
        verdict: class.verdict,
        cite: class.selected,
        declined,
    }
}

fn dependency_problems(
    pkg: &LockedPackage,
    verdict: Verdict,
    reason: &str,
    workspace: bool,
    own: Verdict,
) -> Vec<String> {
    let mut problems = Vec::new();
    if reason.trim().is_empty() {
        problems.push(format!("{}: missing reason", pkg.name));
    }
    let expect = expectation(pkg.licence, workspace, own);
    if verdict != expect.verdict {
        problems.push(format!(
            "{}: verdict is {}, check says {}",
            pkg.name,
            verdict.as_str(),
            expect.verdict.as_str()
        ));
    }
    if let Some(cite) = &expect.cite
        && !reason.contains(cite)
    {
        problems.push(format!("{}: reason must name {cite}", pkg.name));
    }
    for id in &expect.declined {
        let declined =
            reason.contains(id) && (reason.contains("not used") || reason.contains("not selected"));
        let claimed = reason.contains(&format!("{id} is selected"));
        if !declined || claimed {
            problems.push(format!("{}: reason must say {id} is not used", pkg.name));
        }
    }
    if pkg.licence == "unknown" {
        let lower = reason.to_ascii_lowercase();
        if workspace && !lower.contains("workspace crate") {
            problems.push(format!(
                "{}: unknown licence must say it is a workspace crate of zeta",
                pkg.name
            ));
        } else if !workspace && !lower.contains("not a workspace") && !lower.contains("third-party")
        {
            problems.push(format!(
                "{}: unknown licence must say it is not a workspace crate of zeta",
                pkg.name
            ));
        }
    }
    problems
}

fn own_code_verdict(text: &str) -> Verdict {
    let gpl = text.contains("GNU GENERAL PUBLIC LICENSE");
    let zero_bsd = text.contains("0BSD");
    if zero_bsd && !gpl {
        Verdict::Ok
    } else if gpl && !zero_bsd {
        Verdict::Forbidden
    } else {
        Verdict::Unclear
    }
}

fn pcre2_notice_verdict(text: &str) -> Verdict {
    if text.contains("BSD-3-Clause WITH PCRE2-exception")
        && text.contains("EXEMPTION FOR BINARY LIBRARY-LIKE PACKAGES")
        && text.contains("Stack-less Just-In-Time compiler")
        && text.contains("The MIT License (MIT)")
        && text.contains("Andrew Gallant")
    {
        Verdict::Ok
    } else {
        Verdict::Unclear
    }
}

fn self_cell_notice_verdict(text: &str) -> Verdict {
    let apache = text.contains("Apache License") && text.contains("Version 2.0");
    let gpl = text.contains("GNU GENERAL PUBLIC LICENSE");
    if apache && !gpl {
        Verdict::Ok
    } else if gpl && !apache {
        Verdict::Forbidden
    } else {
        Verdict::Unclear
    }
}

fn function_list_verdict(list: &str) -> Verdict {
    let count = list.lines().filter(|line| !line.trim().is_empty()).count();
    if count == REVIEWED_FUNCTIONS {
        Verdict::Ok
    } else {
        Verdict::Unclear
    }
}

fn installer_notice_verdict(script: &str) -> Verdict {
    let copies = script.contains("$tmp/LICENCE") && script.contains("LICENCE.zsh");
    if copies && !script.contains("GPL") {
        Verdict::Ok
    } else {
        Verdict::Unclear
    }
}

fn notice_problems(
    path: &str,
    verdict: Verdict,
    reason: &str,
    inputs: &InventoryInputs<'_>,
) -> Vec<String> {
    let mut problems = Vec::new();
    if reason.trim().is_empty() {
        problems.push(format!("{path}: missing reason"));
    }
    let computed = match path {
        "LICENSE.md" => own_code_verdict(inputs.license_md),
        "LICENSE-PCRE2" => pcre2_notice_verdict(inputs.pcre2_notice),
        "LICENSE-self_cell" => self_cell_notice_verdict(inputs.self_cell_notice),
        "tools/zsh-functions.list" => function_list_verdict(inputs.function_list),
        "tools/install-zsh-functions.sh" => installer_notice_verdict(inputs.installer),
        _ => {
            problems.push(format!("{path}: notice file is not part of the check"));
            return problems;
        }
    };
    if verdict != computed {
        problems.push(format!(
            "{path}: verdict is {}, check says {}",
            verdict.as_str(),
            computed.as_str()
        ));
    }
    if path == "tools/zsh-functions.list"
        && computed == Verdict::Ok
        && !reason.contains(&REVIEWED_FUNCTIONS.to_string())
    {
        problems.push(format!(
            "tools/zsh-functions.list: reason must state the reviewed count {REVIEWED_FUNCTIONS}"
        ));
    }
    problems
}

fn workspace_members(toml: &str) -> Result<Vec<String>, String> {
    let needle = "members = [";
    let start = toml
        .find(needle)
        .ok_or("Cargo.toml is missing workspace members")?;
    let rest = &toml[start + needle.len()..];
    let end = rest
        .find(']')
        .ok_or("Cargo.toml workspace members are unclosed")?;
    let mut members = Vec::new();
    for part in rest[..end].split(',') {
        let part = part.trim().trim_matches('"');
        if !part.is_empty() {
            members.push(part.to_string());
        }
    }
    if members.is_empty() {
        return Err("Cargo.toml lists no workspace members".to_string());
    }
    Ok(members)
}

fn lock_packages(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut name = None;
    let mut version = None;
    let mut in_pkg = false;
    for line in text.lines() {
        if line == "[[package]]" {
            push_lock(&mut out, &mut name, &mut version);
            in_pkg = true;
            continue;
        }
        if line.starts_with('[') {
            if in_pkg {
                push_lock(&mut out, &mut name, &mut version);
            }
            in_pkg = false;
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some(rest) = line.strip_prefix("name = \"")
            && let Some(value) = rest.strip_suffix('"')
        {
            name = Some(value.to_string());
        } else if let Some(rest) = line.strip_prefix("version = \"")
            && let Some(value) = rest.strip_suffix('"')
        {
            version = Some(value.to_string());
        }
    }
    push_lock(&mut out, &mut name, &mut version);
    out
}

fn push_lock(
    out: &mut Vec<(String, String)>,
    name: &mut Option<String>,
    version: &mut Option<String>,
) {
    if let (Some(name), Some(version)) = (name.take(), version.take()) {
        out.push((name, version));
    } else {
        name.take();
        version.take();
    }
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

/// Read the published inventory at `root` and list D21 problems.
///
/// `root` is the zeta workspace. The check reads only those files. It does
/// not start a process or use the network.
pub fn licence_problems(root: &std::path::Path) -> Result<Vec<String>, String> {
    let read = |name: &str| -> Result<String, String> {
        std::fs::read_to_string(root.join(name)).map_err(|error| format!("{name}: {error}"))
    };
    let doc = read("docs/1.0-LICENCES.md")?;
    let gaps = read("docs/1.0-GAPS.md")?;
    let license_md = read("LICENSE.md")?;
    let pcre2_notice = read("LICENSE-PCRE2")?;
    let self_cell_notice = read("LICENSE-self_cell")?;
    let function_list = read("tools/zsh-functions.list")?;
    let installer = read("tools/install-zsh-functions.sh")?;
    let workspace_toml = read("Cargo.toml")?;
    let lockfile = read("Cargo.lock")?;
    Ok(inventory_problems(&InventoryInputs {
        doc: &doc,
        gaps: &gaps,
        license_md: &license_md,
        pcre2_notice: &pcre2_notice,
        self_cell_notice: &self_cell_notice,
        function_list: &function_list,
        installer: &installer,
        workspace_toml: &workspace_toml,
        lockfile: &lockfile,
    }))
}

fn inventory_problems(inputs: &InventoryInputs<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    let members = match workspace_members(inputs.workspace_toml) {
        Ok(members) => members,
        Err(error) => {
            problems.push(error);
            Vec::new()
        }
    };
    let own = own_code_verdict(inputs.license_md);
    let lock = lock_packages(inputs.lockfile);
    if lock.len() != LOCKED.len() {
        problems.push(format!(
            "Cargo.lock has {} packages, inventory has {}",
            lock.len(),
            LOCKED.len()
        ));
    }
    for pkg in LOCKED {
        if !lock
            .iter()
            .any(|(name, version)| name == pkg.name && version == pkg.version)
        {
            problems.push(format!(
                "Cargo.lock is missing {} {}",
                pkg.name, pkg.version
            ));
        }
        if pkg.licence == "unknown" && !members.iter().any(|member| member == pkg.name) {
            problems.push(format!(
                "{}: unknown licence but not a workspace crate",
                pkg.name
            ));
        }
    }
    for (name, version) in &lock {
        if !LOCKED
            .iter()
            .any(|pkg| pkg.name == name && pkg.version == version)
        {
            problems.push(format!(
                "Cargo.lock package {name} {version} is not in the inventory"
            ));
        }
    }
    for member in &members {
        match LOCKED.iter().find(|pkg| pkg.name == member) {
            None => problems.push(format!("workspace member {member} is not in the inventory")),
            Some(pkg) if pkg.licence != "unknown" => {
                problems.push(format!(
                    "{member}: workspace crate should have licence unknown"
                ));
            }
            Some(_) => {}
        }
    }

    let Some(dep_section) = section(inputs.doc, "Locked dependencies") else {
        problems.push("docs/1.0-LICENCES.md is missing the locked dependency table".to_string());
        return finish_gaps(problems, inputs.gaps, &[], &[]);
    };
    let mut deps = Vec::new();
    for row in table(dep_section) {
        if row.first().is_some_and(|cell| cell == "Name") {
            continue;
        }
        if row.len() != 5 {
            problems.push(format!(
                "dependency row has {} cells, expected 5",
                row.len()
            ));
            continue;
        }
        let Some(verdict) = Verdict::parse(&row[3]) else {
            problems.push(format!("{}: bad verdict {}", row[0], row[3]));
            continue;
        };
        deps.push(DepRow {
            name: row[0].clone(),
            version: row[1].clone(),
            licence: row[2].clone(),
            verdict,
            reason: row[4].clone(),
        });
    }
    for row in &deps {
        // A crate may be locked at two versions (getrandom 0.3 and 0.4): one row each.
        if deps
            .iter()
            .filter(|other| other.name == row.name && other.version == row.version)
            .count()
            > 1
        {
            problems.push(format!("duplicate dependency row {}", row.name));
        }
        let Some(pkg) = LOCKED
            .iter()
            .find(|pkg| pkg.name == row.name && pkg.version == row.version)
            .or_else(|| LOCKED.iter().find(|pkg| pkg.name == row.name))
        else {
            problems.push(format!("{}: not a locked package", row.name));
            continue;
        };
        if pkg.version != row.version {
            problems.push(format!(
                "{}: version is {}, recorded version is {}",
                row.name, row.version, pkg.version
            ));
        }
        if pkg.licence != row.licence {
            problems.push(format!(
                "{}: licence field is {}, recorded field is {}",
                row.name, row.licence, pkg.licence
            ));
        }
        let workspace = members.iter().any(|member| member == &row.name);
        problems.extend(dependency_problems(
            pkg,
            row.verdict,
            &row.reason,
            workspace,
            own,
        ));
    }
    for pkg in LOCKED {
        if !deps.iter().any(|row| row.name == pkg.name) {
            problems.push(format!("inventory is missing {}", pkg.name));
        }
    }

    let Some(note_section) = section(inputs.doc, "Staged function and notice files") else {
        problems.push("docs/1.0-LICENCES.md is missing the notice table".to_string());
        return finish_gaps(problems, inputs.gaps, &deps, &[]);
    };
    let mut notes = Vec::new();
    for row in table(note_section) {
        if row.first().is_some_and(|cell| cell == "File") {
            continue;
        }
        if row.len() != 3 {
            problems.push(format!("notice row has {} cells, expected 3", row.len()));
            continue;
        }
        let Some(verdict) = Verdict::parse(&row[1]) else {
            problems.push(format!("{}: bad verdict {}", row[0], row[1]));
            continue;
        };
        notes.push(NoteRow {
            path: row[0].clone(),
            verdict,
            reason: row[2].clone(),
        });
    }
    for row in &notes {
        if notes.iter().filter(|other| other.path == row.path).count() > 1 {
            problems.push(format!("duplicate notice row {}", row.path));
        }
        problems.extend(notice_problems(&row.path, row.verdict, &row.reason, inputs));
    }
    for path in NOTICE_FILES {
        if !notes.iter().any(|row| row.path == *path) {
            problems.push(format!("inventory is missing notice {path}"));
        }
    }
    finish_gaps(problems, inputs.gaps, &deps, &notes)
}

fn finish_gaps(
    mut problems: Vec<String>,
    gaps: &str,
    deps: &[DepRow],
    notes: &[NoteRow],
) -> Vec<String> {
    let Some(row) = gaps.lines().find(|line| line.starts_with("| 4 |")) else {
        problems.push("docs/1.0-GAPS.md has no row 4".to_string());
        return problems;
    };
    if !row.contains("1.0-LICENCES.md") {
        problems.push("row 4 must point at 1.0-LICENCES.md".to_string());
    }
    let unclear = published(deps, notes, Verdict::Unclear);
    let forbidden = published(deps, notes, Verdict::Forbidden);
    list_or_none(&mut problems, row, "Unclear", &unclear);
    list_or_none(&mut problems, row, "Forbidden", &forbidden);
    problems
}

fn published(deps: &[DepRow], notes: &[NoteRow], verdict: Verdict) -> Vec<String> {
    let mut names = Vec::new();
    for row in deps {
        if row.verdict == verdict {
            names.push(row.name.clone());
        }
    }
    for row in notes {
        if row.verdict == verdict {
            names.push(row.path.clone());
        }
    }
    names
}

fn list_or_none(problems: &mut Vec<String>, row: &str, label: &str, names: &[String]) {
    let none = format!("{label}: none");
    if names.is_empty() {
        if !row.contains(&none) {
            problems.push(format!("row 4 must say {none}"));
        }
        return;
    }
    if row.contains(&none) {
        problems.push(format!(
            "row 4 says {none} but the inventory has {label} rows"
        ));
    }
    for name in names {
        if !row.contains(name) {
            problems.push(format!("row 4 does not list {name}"));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn grouped_and_slash_licences_are_classified() {
        use super::{Verdict, classify};
        assert_eq!(
            classify("(MIT OR Apache-2.0) AND Unicode-3.0").verdict,
            Verdict::Ok
        );
        assert_eq!(
            classify("(MIT OR Apache-2.0) AND GPL-3.0").verdict,
            Verdict::Forbidden
        );
        assert_eq!(
            classify("(MIT OR Apache-2.0) AND Foo").verdict,
            Verdict::Unclear
        );
        assert_eq!(classify("MIT/Apache-2.0").verdict, Verdict::Ok);
    }
    use super::*;

    fn repo() -> InventoryInputs<'static> {
        InventoryInputs {
            doc: include_str!("../../docs/1.0-LICENCES.md"),
            gaps: include_str!("../../docs/1.0-GAPS.md"),
            license_md: include_str!("../../LICENSE.md"),
            pcre2_notice: include_str!("../../LICENSE-PCRE2"),
            self_cell_notice: include_str!("../../LICENSE-self_cell"),
            function_list: include_str!("../../tools/zsh-functions.list"),
            installer: include_str!("../../tools/install-zsh-functions.sh"),
            workspace_toml: include_str!("../../Cargo.toml"),
            lockfile: include_str!("../../Cargo.lock"),
        }
    }

    #[test]
    fn bundled_pcre2_requires_static_build_and_both_notices() {
        assert_eq!(option_env!("PCRE2_SYS_STATIC"), Some("1"));
        let notice = repo().pcre2_notice;
        let (library, binding) = notice.split_once("pcre2-sys 0.2.10").unwrap();
        assert_eq!(pcre2_notice_verdict(notice), Verdict::Ok);
        assert_eq!(pcre2_notice_verdict(library), Verdict::Unclear);
        assert_eq!(pcre2_notice_verdict(binding), Verdict::Unclear);
    }

    #[test]
    fn classifies_d21() {
        let cases = [
            ("MIT", Verdict::Ok, None),
            ("0BSD", Verdict::Ok, None),
            ("MIT-0", Verdict::Ok, None),
            ("CC0-1.0", Verdict::Ok, None),
            ("Apache-2.0 WITH LLVM-exception", Verdict::Ok, None),
            ("MIT OR Apache-2.0", Verdict::Ok, None),
            ("CC0-1.0 OR MIT-0 OR Apache-2.0", Verdict::Ok, None),
            (
                "Apache-2.0 OR GPL-2.0-only",
                Verdict::Ok,
                Some("Apache-2.0"),
            ),
            ("GPL-2.0-only OR MIT", Verdict::Ok, Some("MIT")),
            (
                "MIT OR Apache-2.0 OR GPL-2.0-only",
                Verdict::Ok,
                Some("MIT"),
            ),
            ("Weird-1.0 OR MIT", Verdict::Ok, Some("MIT")),
            ("GPL-2.0-only", Verdict::Forbidden, None),
            ("GPL-3.0-or-later", Verdict::Forbidden, None),
            ("LGPL-2.1-only", Verdict::Forbidden, None),
            ("AGPL-3.0-only", Verdict::Forbidden, None),
            ("MPL-2.0", Verdict::Forbidden, None),
            ("CC-BY-SA-4.0", Verdict::Forbidden, None),
            ("OFL-1.1", Verdict::Forbidden, None),
            ("MIT AND GPL-2.0-only", Verdict::Forbidden, None),
            ("MIT AND Apache-2.0", Verdict::Ok, None),
            ("unknown", Verdict::Unclear, None),
            (" UNKNOWN ", Verdict::Unclear, None),
            ("", Verdict::Unclear, None),
            ("Weird-1.0", Verdict::Unclear, None),
            ("GPL-2.0-only OR Weird-1.0", Verdict::Unclear, None),
            ("MIT OR GPL-2.0-only AND Apache-2.0", Verdict::Unclear, None),
        ];
        for (licence, verdict, selected) in cases {
            let got = classify(licence);
            assert_eq!(got.verdict, verdict, "{licence}");
            assert_eq!(got.selected.as_deref(), selected, "{licence}");
        }
    }

    #[test]
    fn notice_texts_follow_d21() {
        assert_eq!(own_code_verdict("zeta's own code: 0BSD\n"), Verdict::Ok);
        assert_eq!(
            own_code_verdict("GNU GENERAL PUBLIC LICENSE\nVersion 2\n"),
            Verdict::Forbidden
        );
        assert_eq!(own_code_verdict("see the file"), Verdict::Unclear);
        assert_eq!(
            self_cell_notice_verdict("Apache License\nVersion 2.0, January 2004\n"),
            Verdict::Ok
        );
        assert_eq!(
            self_cell_notice_verdict("GNU GENERAL PUBLIC LICENSE\n"),
            Verdict::Forbidden
        );
        assert_eq!(
            function_list_verdict(&"one\n".repeat(REVIEWED_FUNCTIONS)),
            Verdict::Ok
        );
        assert_eq!(function_list_verdict("only-one\n"), Verdict::Unclear);
        assert_eq!(
            installer_notice_verdict("cp \"$tmp/LICENCE\" \"$share/LICENCE.zsh\"\n"),
            Verdict::Ok
        );
        assert_eq!(
            installer_notice_verdict("cp GPL-only.sh \"$share/functions\"\n"),
            Verdict::Unclear
        );
    }

    #[test]
    fn dual_licence_reason_must_name_the_permissive_choice() {
        let pkg = LockedPackage {
            name: "self_cell",
            version: "1.3.0",
            licence: "Apache-2.0 OR GPL-2.0-only",
        };
        let missing = dependency_problems(&pkg, Verdict::Ok, "dual licence", false, Verdict::Ok);
        assert!(!missing.is_empty(), "{missing:?}");
        let named = dependency_problems(
            &pkg,
            Verdict::Ok,
            "Apache-2.0 is selected. GPL-2.0-only is not used.",
            false,
            Verdict::Ok,
        );
        assert!(named.is_empty(), "{named:?}");
        let claims_gpl = dependency_problems(
            &pkg,
            Verdict::Ok,
            "Apache-2.0 is selected. GPL-2.0-only is selected, not used.",
            false,
            Verdict::Ok,
        );
        assert!(!claims_gpl.is_empty(), "{claims_gpl:?}");
    }

    #[test]
    fn workspace_unknown_is_ok_only_when_the_notice_is_0bsd() {
        let pkg = LockedPackage {
            name: "zeta",
            version: "0.1.0",
            licence: "unknown",
        };
        let bare = dependency_problems(&pkg, Verdict::Ok, "unknown", true, Verdict::Ok);
        assert!(!bare.is_empty(), "{bare:?}");
        let good = dependency_problems(
            &pkg,
            Verdict::Ok,
            "Workspace crate of zeta. LICENSE.md states 0BSD.",
            true,
            Verdict::Ok,
        );
        assert!(good.is_empty(), "{good:?}");
        let no_notice = dependency_problems(
            &pkg,
            Verdict::Ok,
            "Workspace crate of zeta. LICENSE.md states 0BSD.",
            true,
            Verdict::Unclear,
        );
        assert!(!no_notice.is_empty(), "{no_notice:?}");
    }

    #[test]
    fn third_party_unknown_stays_unclear() {
        let pkg = LockedPackage {
            name: "mystery",
            version: "1.0.0",
            licence: "unknown",
        };
        let hidden = dependency_problems(
            &pkg,
            Verdict::Unclear,
            "licence field missing",
            false,
            Verdict::Ok,
        );
        assert!(
            hidden.iter().any(|problem| problem.contains("workspace")),
            "{hidden:?}"
        );
        let marked_ok = dependency_problems(
            &pkg,
            Verdict::Ok,
            "Not a workspace crate of zeta.",
            false,
            Verdict::Ok,
        );
        assert!(!marked_ok.is_empty(), "{marked_ok:?}");
        let stated = dependency_problems(
            &pkg,
            Verdict::Unclear,
            "Not a workspace crate of zeta. The SPDX field is missing.",
            false,
            Verdict::Ok,
        );
        assert!(stated.is_empty(), "{stated:?}");
    }

    #[test]
    fn published_inventory_matches_the_tree() {
        let problems = inventory_problems(&repo());
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn repo_root_has_no_licence_problems() {
        let problems = licence_problems(crate::package::workspace_root()).expect("read inventory");
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn a_published_verdict_that_disagrees_is_reported() {
        let doc = include_str!("../../docs/1.0-LICENCES.md").replace(
            "| self_cell | 1.3.0 | Apache-2.0 OR GPL-2.0-only | ok |",
            "| self_cell | 1.3.0 | Apache-2.0 OR GPL-2.0-only | forbidden |",
        );
        assert_ne!(doc, include_str!("../../docs/1.0-LICENCES.md"));
        let inputs = InventoryInputs {
            doc: &doc,
            ..repo()
        };
        let problems = inventory_problems(&inputs);
        assert!(
            problems.iter().any(|problem| problem.contains("self_cell")),
            "{problems:#?}"
        );
    }

    #[test]
    fn a_changed_spdx_field_is_reported() {
        let doc = include_str!("../../docs/1.0-LICENCES.md").replace(
            "| arrayvec | 0.7.9 | MIT OR Apache-2.0 | ok |",
            "| arrayvec | 0.7.9 | GPL-2.0-only | forbidden |",
        );
        assert_ne!(doc, include_str!("../../docs/1.0-LICENCES.md"));
        let inputs = InventoryInputs {
            doc: &doc,
            ..repo()
        };
        let problems = inventory_problems(&inputs);
        assert!(
            problems.iter().any(|problem| problem.contains("arrayvec")),
            "{problems:#?}"
        );
    }

    #[test]
    fn an_uninventoried_lockfile_package_is_reported() {
        let lockfile = format!(
            "{}\n[[package]]\nname = \"evil-gpl\"\nversion = \"9.9.9\"\n",
            include_str!("../../Cargo.lock")
        );
        let inputs = InventoryInputs {
            lockfile: &lockfile,
            ..repo()
        };
        let problems = inventory_problems(&inputs);
        assert!(
            problems.iter().any(|problem| problem.contains("evil-gpl")),
            "{problems:#?}"
        );
    }

    #[test]
    fn a_gpl_own_notice_rejects_the_workspace_rows() {
        let license_md = "GNU GENERAL PUBLIC LICENSE\nVersion 2, June 1991\n";
        let inputs = InventoryInputs {
            license_md,
            ..repo()
        };
        let problems = inventory_problems(&inputs);
        assert!(
            problems.iter().any(|problem| problem.contains("zeta")),
            "{problems:#?}"
        );
    }

    #[test]
    fn gaps_row_must_point_at_the_inventory() {
        let inputs = InventoryInputs {
            gaps: "| 4 | missing pointer |\n",
            ..repo()
        };
        let problems = inventory_problems(&inputs);
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("1.0-LICENCES") || problem.contains("Unclear")),
            "{problems:#?}"
        );
    }

    #[test]
    fn changelog_points_at_the_inventory() {
        let log = include_str!("../../CHANGELOG.md");
        let unreleased = log.split("## Unreleased").nth(1).expect("Unreleased");
        let section = unreleased.split("\n## ").next().unwrap_or(unreleased);
        assert!(section.contains("1.0-LICENCES.md"), "{section}");
    }
}
