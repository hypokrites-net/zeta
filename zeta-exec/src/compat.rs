//! Read-only lookups for the install-time compatibility scan: which
//! `zmodload` modules zeta's catalog holds and how far zeta acts on an option.

use crate::{StartupOptions, session::SessionOptions};
use std::{ffi::OsStr, path::Path};

/// Select the initial emulation and login state from the process name.
pub fn invocation_name(argv0: &OsStr) -> (Option<&'static str>, bool) {
    let name = std::str::from_utf8(base_name(argv0)).unwrap_or_default();
    #[cfg(windows)]
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let emulation = match name {
        "sh" | "bash" => Some("sh"),
        "ksh" => Some("ksh"),
        _ => None,
    };
    (emulation, argv0.as_encoded_bytes().starts_with(b"-"))
}

/// The process name without its folder and the `-` of a login shell.
fn base_name(argv0: &OsStr) -> &[u8] {
    let name = Path::new(argv0).file_name().unwrap_or_default();
    let name = name.as_encoded_bytes();
    name.strip_prefix(b"-").unwrap_or(name)
}

/// Whether the name asks for a restricted shell, as rzsh and rbash do. Zeta
/// has no such mode, and must not start without the limits it stands for.
pub fn restricted_name(argv0: &OsStr) -> bool {
    base_name(argv0).starts_with(b"r")
}

/// Startup switches applied in command-line order.
pub struct InvocationFlags {
    login: bool,
    rcs: bool,
    global_rcs: bool,
    pub interactive: Option<bool>,
    pub stdin: bool,
}

impl InvocationFlags {
    pub fn new(login: bool) -> Self {
        Self {
            login,
            rcs: true,
            global_rcs: true,
            interactive: None,
            stdin: false,
        }
    }

    pub fn set_named(&mut self, name: &str, enabled: bool) -> bool {
        match name {
            "login" => self.login = enabled,
            "rcs" => self.rcs = enabled,
            "globalrcs" => self.global_rcs = enabled,
            "interactive" => self.interactive = Some(enabled),
            "shinstdin" => self.stdin = enabled,
            _ => return false,
        }
        true
    }

    pub fn set_short(&mut self, flag: char, enabled: bool) -> bool {
        match flag {
            'l' => self.login = enabled,
            'f' => self.rcs = !enabled,
            'd' => self.global_rcs = !enabled,
            'i' => self.interactive = Some(enabled),
            's' => self.stdin = enabled,
            _ => return false,
        }
        true
    }

    pub fn session(&self, startup: StartupOptions, argv0: &OsStr) -> SessionOptions {
        let mut session = startup
            .session(self.login, self.rcs, self.global_rcs)
            .with_process_name(argv0);
        session.command_stdin = self.stdin;
        session
    }
}

/// How zeta treats an option name given to `setopt`, `unsetopt` or `set -o`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionSupport {
    /// Setting it changes zeta's behaviour.
    Active,
    /// Kept as state only: scripts can read it, nothing acts on it.
    StateOnly,
    /// Not an option zeta knows.
    Unknown,
}

/// Options zeta keeps as state only.
const STATE_ONLY: &[&str] = &[];

/// Whether `zmodload` of `name` (e.g. `zsh/complist`) is in zeta's catalog.
pub fn module_known(name: &str) -> bool {
    crate::modules::module_id(name).is_some()
}

/// The option that a single letter on the command line turns on, spelled with
/// `no` when the letter turns it off. sh and ksh have their own letters.
pub fn option_for_letter(letter: char, emulation: Option<&str>) -> Option<&'static str> {
    crate::builtins::option_letter(letter, matches!(emulation, Some("sh" | "ksh")))
}

/// What `--help` prints: the usage of zsh (Src/init.c, printhelp), and the
/// options of the command line that only zeta has.
pub fn usage(name: &str, emulation: Option<&str>) -> String {
    use crate::builtins::{OPTION_ALIASES, OPTION_NAMES, option_key, option_letters, option_name};
    // The positive name of an option, with `no-` when `name` turns it off.
    let long = |name: &str| {
        let (key, off) = option_key(name);
        let (name, inverse) = option_name(key);
        format!("--{}{name}", if off != inverse { "no-" } else { "" })
    };
    let mut out = format!(
        "Usage: {name} [<options>] [<argument> ...]\n\n\
         Special options:\n\
         \x20 --help     show this message, then exit\n\
         \x20 --version  show the versions of zsh and zeta, then exit\n\
         \x20 -c         take first argument as a command to execute\n\
         \x20 -o OPTION  set an option by name (see below)\n\n\
         Options of zeta:\n\
         \x20 --no-cache         do not keep or use compiled copies of scripts\n\
         \x20 --clear-cache      remove these copies, then exit\n\
         \x20 --dump-ast         print how the input is parsed and do not run it\n\
         \x20 --install-default  make zeta the default shell, then exit\n\
         \x20 --revert-default   put the default shell from before back, then exit\n\
         \x20 --dry-run          with these two: say what would change, change nothing\n\
         \x20 --import-psreadline  with --install-default: copy PowerShell's history\n\n\
         Normal options are named.  An option may be turned on by\n\
         `-o OPTION', `--OPTION', `+o no_OPTION' or `+-no-OPTION'.  An\n\
         option may be turned off by `-o no_OPTION', `--no-OPTION',\n\
         `+o OPTION' or `+-OPTION'.  Options are listed below only in\n\
         `--OPTION' or `--no-OPTION' form.\n\nNamed options:\n"
    );
    let mut names: Vec<_> = OPTION_NAMES.iter().map(|key| option_name(key).0).collect();
    names.sort_unstable();
    for name in names {
        out.push_str(&format!("  --{name}\n"));
    }
    out.push_str("\nOption aliases:\n");
    for name in OPTION_ALIASES {
        out.push_str(&format!("  --{name:<19}    equivalent to {}\n", long(name)));
    }
    out.push_str("\nOption letters:\n");
    for (letter, name) in option_letters(matches!(emulation, Some("sh" | "ksh"))) {
        if option_support(name) != OptionSupport::Unknown {
            out.push_str(&format!("  -{letter}    equivalent to {}\n", long(name)));
        }
    }
    out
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
    fn state_only_options_are_in_the_option_table() {
        for name in STATE_ONLY {
            assert!(crate::builtins::OPTION_NAMES.contains(name), "{name}");
        }
    }

    #[test]
    fn the_usage_lists_each_option_as_zsh_does() {
        let text = usage("zeta", None);
        assert!(text.starts_with("Usage: zeta [<options>] [<argument> ...]\n\nSpecial options:\n"));
        // Lines of `zsh --help`, 5.9.3. For most aliases and letters zsh names
        // another option than the one it sets: not so here.
        for line in [
            "  --help     show this message, then exit",
            "  -c         take first argument as a command to execute",
            "Named options:",
            "  --aliases",
            "  --rcs",
            "  --unset",
            "  --zle",
            "Option aliases:",
            "  --braceexpand            equivalent to --no-ignorebraces",
            "  --log                    equivalent to --no-histnofunctions",
            "  --stdin                  equivalent to --shinstdin",
            "Option letters:",
            "  -1    equivalent to --printexitvalue",
            "  -3    equivalent to --no-nomatch",
            "  -f    equivalent to --no-rcs",
            "  -u    equivalent to --no-unset",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}");
        }
        let options = |text: &str| text.lines().filter(|l| l.starts_with("  --")).count();
        let zeta_and_special = 8;
        assert_eq!(
            options(&text),
            crate::builtins::OPTION_NAMES.len() + 12 + zeta_and_special
        );
        // zeta takes each name that is listed, and what a letter stands for.
        for line in text.split_once("Named options:").unwrap().1.lines() {
            for name in line.split("--").skip(1) {
                let name = name.split(' ').next().unwrap().replace('-', "");
                assert_ne!(option_support(&name), OptionSupport::Unknown, "{line}");
            }
        }
        assert!(usage("sh", Some("sh")).contains("\n  -f    equivalent to --no-glob\n"));
    }

    #[test]
    fn options_and_modules_classify() {
        assert_eq!(option_support("EXTENDED_GLOB"), OptionSupport::Active);
        assert_eq!(option_support("no_glob_complete"), OptionSupport::Active);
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
            ("mailwarn", OptionSupport::Active),
            ("NO_MAIL_WARN", OptionSupport::Active),
            ("onecmd", OptionSupport::Active),
            ("no_menu_complete", OptionSupport::Active),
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
