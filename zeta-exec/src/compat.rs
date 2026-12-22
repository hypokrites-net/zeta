//! Read-only lookups for the install-time compatibility scan (T1312): which
//! `zmodload` modules zeta's catalog holds and how far zeta acts on an option.

/// How zeta treats an option name given to `setopt`, `unsetopt` or `set -o`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionSupport {
    /// Setting it changes zeta's behaviour.
    Active,
    /// Kept as state only: scripts can read it, nothing acts on it
    /// (docs/option-consumers.md).
    StateOnly,
    /// Not an option zeta knows.
    Unknown,
}

/// Options zeta keeps as state only; mirrors docs/option-consumers.md.
const STATE_ONLY: &[&str] = &[
    "alwaystoend",
    "appendcreate",
    "autonamedirs",
    "autoparamkeys",
    "autoparamslash",
    "autoremoveslash",
    "autoresume",
    "bgnice",
    "casepaths",
    "combiningchars",
    "completealiases",
    "completeinword",
    "cshjunkiehistory",
    "dvorak",
    "emacs",
    "flowcontrol",
    "globcomplete",
    "histallowclobber",
    "histbeep",
    "histfcntllock",
    "ignoreeof",
    "listambiguous",
    "listbeep",
    "listpacked",
    "listrowsfirst",
    "listtypes",
    "magicequalsubst",
    "mailwarning",
    "menucomplete",
    "pathdirs",
    "printeightbit",
    "privileged",
    "promptbang",
    "promptcr",
    "promptsp",
    "recexact",
    "rmstarsilent",
    "rmstarwait",
    "shfileexpansion",
    "shoptionletters",
    "singlecommand",
    "singlelinezle",
    "sunkeyboardhack",
    "transientrprompt",
    "trapsasync",
    "vi",
];

/// Whether `zmodload` of `name` (e.g. `zsh/complist`) is in zeta's catalog.
pub fn module_known(name: &str) -> bool {
    crate::modules::module_id(name).is_some()
}

/// The option that a single letter on the command line turns on, spelled with
/// `no` when the letter turns it off. sh and ksh have their own letters.
pub fn option_for_letter(letter: char, emulation: Option<&str>) -> Option<&'static str> {
    crate::builtins::option_letter(letter, matches!(emulation, Some("sh" | "ksh")))
}

/// Classifies an option name the way zsh spells it: case and underscores
/// ignored, a `no` prefix negates, aliases map to their canonical name.
pub fn option_support(name: &str) -> OptionSupport {
    let plain: String = name
        .chars()
        .filter(|&c| c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let (key, _) = crate::builtins::option_key(&plain);
    if !crate::builtins::OPTION_NAMES.contains(&key) {
        OptionSupport::Unknown
    } else if STATE_ONLY.contains(&key) {
        OptionSupport::StateOnly
    } else {
        OptionSupport::Active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_only_list_matches_the_doc_and_the_option_table() {
        let doc = include_str!("../../docs/option-consumers.md");
        let block = doc
            .split("```text")
            .nth(1)
            .and_then(|b| b.split("```").next())
            .unwrap();
        let mut listed: Vec<_> = block.split_whitespace().collect();
        listed.sort_unstable();
        let mut ours = STATE_ONLY.to_vec();
        ours.sort_unstable();
        assert_eq!(listed, ours);
        for name in STATE_ONLY {
            assert!(crate::builtins::OPTION_NAMES.contains(name), "{name}");
        }
    }

    #[test]
    fn options_and_modules_classify() {
        assert_eq!(option_support("EXTENDED_GLOB"), OptionSupport::Active);
        assert_eq!(option_support("no_menu_complete"), OptionSupport::StateOnly);
        assert_eq!(option_support("frobnicate"), OptionSupport::Unknown);
        assert!(module_known("zsh/complist"));
        assert!(!module_known("zsh/nosuch"));
    }

    #[test]
    fn option_spellings_and_invalid_inputs() {
        for (name, expected) in [
            ("globdots", OptionSupport::Active),
            ("DOT_GLOB", OptionSupport::Active),
            ("no_dot_glob", OptionSupport::Active),
            ("nomatch", OptionSupport::Active),
            ("notify", OptionSupport::Active),
            ("mailwarn", OptionSupport::StateOnly),
            ("NO_MAIL_WARN", OptionSupport::StateOnly),
            ("onecmd", OptionSupport::StateOnly),
            ("", OptionSupport::Unknown),
            ("___", OptionSupport::Unknown),
            ("no", OptionSupport::Unknown),
            (" globdots", OptionSupport::Unknown),
            ("globdots!", OptionSupport::Unknown),
            ("glöbdots", OptionSupport::Unknown),
        ] {
            assert_eq!(option_support(name), expected, "{name:?}");
        }
    }

    #[test]
    fn module_names_are_exact() {
        for name in ["zsh/complist", "zsh/zle"] {
            assert!(module_known(name), "{name:?}");
        }
        for name in [
            "",
            "zsh/",
            "complist",
            "ZSH/complist",
            "zsh/complist/",
            "zsh/complist\0",
            "zsh/zzzz",
        ] {
            assert!(!module_known(name), "{name:?}");
        }
    }
}
