// SPDX-License-Identifier: 0BSD
use super::{Context, Shell, word};
use std::path::Path;

#[derive(Clone, Copy)]
enum Command<'a> {
    #[cfg(any(unix, test))]
    Unix { name: &'a str, mode: u32 },
    #[cfg(any(windows, test))]
    Windows {
        name: &'a str,
        extension: &'a str,
        pathext: &'a [&'a str],
    },
}

impl Context {
    pub(super) fn command_position(&self, source: Option<char>) -> bool {
        (source == Some('c') || source.is_none() && self.current == 0)
            && self.redirect.is_none()
            && self.array.is_none()
            && !self.prefix.contains(['/', '\\'])
    }

    fn external_matches<'a>(
        &self,
        inventory: impl IntoIterator<Item = Command<'a>>,
        executables_only: bool,
        mut keep: impl FnMut(String) -> Option<()>,
    ) -> Option<()> {
        for command in inventory {
            match command {
                #[cfg(any(unix, test))]
                Command::Unix { name, mode } => {
                    if (!executables_only || mode & 0o111 != 0)
                        && name.starts_with(&self.prefix)
                        && name.ends_with(&self.suffix)
                    {
                        keep(name.to_owned())?;
                    }
                }
                #[cfg(any(windows, test))]
                Command::Windows {
                    name,
                    extension,
                    pathext,
                } => {
                    let runnable = pathext
                        .iter()
                        .any(|e| extension.eq_ignore_ascii_case(e.trim_start_matches('.')));
                    if executables_only && !runnable {
                        continue;
                    }
                    let matches = |s: &str| {
                        s.get(..self.prefix.len())
                            .is_some_and(|head| head.eq_ignore_ascii_case(&self.prefix))
                            && s.get(s.len().saturating_sub(self.suffix.len())..)
                                .is_some_and(|tail| tail.eq_ignore_ascii_case(&self.suffix))
                    };
                    // The index may contain both the stem and the filename.
                    // Offer one spelling until the user types the extension.
                    if let Some((stem, ext)) = name.rsplit_once('.')
                        && runnable
                        && ext.eq_ignore_ascii_case(extension)
                        && matches(stem)
                    {
                        keep(stem.to_owned())?;
                    } else if matches(name) {
                        keep(name.to_owned())?;
                    }
                }
            }
        }
        Some(())
    }
}

impl Shell<'_> {
    pub(super) fn external_commands(
        &self,
        ctx: &Context,
        keep: impl FnMut(String) -> Option<()>,
    ) -> Option<()> {
        // Like zsh, list every hashed name unless HASH_EXECUTABLES_ONLY asks
        // for runnable files only (execute bits, or PATHEXT on Windows).
        let executables_only = self.options.contains("hashexecutablesonly");
        #[cfg(windows)]
        let pathext: Vec<_> = self.environment.path_extensions().collect();
        let paths = self.command_paths();
        let inventory = paths.iter().filter_map(|(key, path)| {
            let name = std::str::from_utf8(key).ok()?;
            // Avoid stat calls for unrelated names in the command index.
            if !name
                .get(..ctx.prefix.len())?
                .eq_ignore_ascii_case(&ctx.prefix)
            {
                return None;
            }
            let path = Path::new(word::native(path).ok()?);
            if executables_only && !path.metadata().ok()?.is_file() {
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let mode = if executables_only {
                    path.metadata().ok()?.mode()
                } else {
                    0
                };
                Some(Command::Unix { name, mode })
            }
            #[cfg(windows)]
            Some(Command::Windows {
                name,
                extension: path.extension().and_then(|e| e.to_str()).unwrap_or(""),
                pathext: &pathext,
            })
        });
        ctx.external_matches(inventory, executables_only, keep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zle::editor::Line;

    fn complete(input: &str, inventory: &[Command<'_>]) -> Vec<String> {
        complete_with(input, inventory, true)
    }

    fn complete_with(input: &str, inventory: &[Command<'_>], only: bool) -> Vec<String> {
        let line = Line {
            text: input.chars().collect(),
            cursor: input.chars().count(),
            ..Line::default()
        };
        let ctx = Context::new(&line);
        let mut results = vec![];
        if ctx.command_position(None) {
            ctx.external_matches(inventory.iter().copied(), only, |name| {
                let mut text = line.text.clone();
                text.splice(ctx.range.clone(), ctx.render(&name, false, true).chars());
                results.push(text.into_iter().collect());
                Some(())
            })
            .unwrap();
        }
        results
    }

    #[test]
    fn y01_command_after_separators() {
        let commands = [Command::Unix {
            name: "ztst.zsh",
            mode: 0o755,
        }];
        for sep in [";", "&&", "||", "|", "\n"] {
            for space in ["", " "] {
                let before = format!("print arg{sep}{space}");
                assert_eq!(
                    complete(&format!("{before}zt"), &commands),
                    [format!("{before}ztst.zsh")]
                );
            }
        }
    }

    #[test]
    fn y01_quoted_commands_and_separators() {
        let commands = [Command::Unix {
            name: "zt tool",
            mode: 0o100,
        }];
        for quote in ['\'', '"'] {
            assert_eq!(
                complete(&format!("true;{quote}zt{quote}"), &commands),
                [format!("true;{quote}zt tool{quote}")]
            );
            assert!(complete(&format!("print {quote}; && || |\n{quote} zt"), &commands).is_empty());
        }
        assert!(complete("print x\\; zt", &commands).is_empty());
    }

    #[test]
    fn y01_unix_execute_bits() {
        let commands = [
            Command::Unix {
                name: "zt.exe",
                mode: 0o100644,
            },
            Command::Unix {
                name: "zt-one",
                mode: 0o001,
            },
            Command::Unix {
                name: "zt-group",
                mode: 0o010,
            },
            Command::Unix {
                name: "ZT",
                mode: 0o755,
            },
        ];
        assert_eq!(
            complete("true|zt", &commands),
            ["true|zt-one", "true|zt-group"]
        );
    }

    #[test]
    fn y01_windows_pathext() {
        let commands = ["zt.ExE", "zt.txt", "zt.zsh"].map(|name| Command::Windows {
            name,
            extension: name.rsplit_once('.').unwrap().1,
            pathext: &[".CMD", ".EXE"],
        });
        assert_eq!(complete("true&&z", &commands), ["true&&zt"]);
        assert_eq!(complete("true&&zt.e", &commands), ["true&&zt.ExE"]);
        assert_eq!(complete("true&&zt.EXE", &commands), ["true&&zt.ExE"]);
        assert!(complete("true&&zt.t", &commands).is_empty());
    }

    #[test]
    fn y01_all_hashed_names_without_executables_only() {
        let unix = [Command::Unix {
            name: "ztst.zsh",
            mode: 0o644,
        }];
        assert_eq!(complete_with("a; zt", &unix, false), ["a; ztst.zsh"]);
        assert!(complete_with("a; zt", &unix, true).is_empty());
        let windows = [Command::Windows {
            name: "ztst.zsh",
            extension: "zsh",
            pathext: &[".EXE"],
        }];
        assert_eq!(complete_with("a|zt", &windows, false), ["a|ztst.zsh"]);
        assert!(complete_with("a|zt", &windows, true).is_empty());
    }
}
