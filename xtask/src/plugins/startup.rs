//! Z1-PLUG. The shell loads .zshrc and runs precmd and ZLE itself.
use crate::{build_bins, keybench, operator_bench};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Instant,
};

struct Case {
    name: &'static str,
    rc: &'static str,
    keys: &'static [u8],
    expected: &'static str,
}

const CASES: &[Case] = &[
    Case {
        name: "zsh-autosuggestions",
        rc: include_str!("../../tests/plugins/autosuggestions.zshrc"),
        keys: b"echo he",
        expected: "echo he|lp",
    },
    Case {
        name: "zsh-syntax-highlighting",
        rc: include_str!("../../tests/plugins/highlight.zshrc"),
        keys: b"print",
        expected: "print|green",
    },
    Case {
        name: "zsh-completions",
        rc: include_str!("../../tests/plugins/completions.zshrc"),
        keys: b"hello --trad\t",
        expected: "hello --traditional ",
    },
    Case {
        name: "zsh-history-substring-search",
        rc: include_str!("../../tests/plugins/history.zshrc"),
        keys: b"needle\x10",
        expected: "echo needle second",
    },
    Case {
        name: "plugins=(prefix suffix)",
        rc: include_str!("../../tests/plugins/layout.zshrc"),
        keys: b"hello\x18p\x18s",
        expected: "echo hello world",
    },
];

fn stage(home: &Path, case: &Case) -> io::Result<()> {
    fs::write(home.join(".zshenv"), "unsetopt globalrcs\nexec 2>errors\n")?;
    let common = include_str!("../../tests/plugins/common.zshrc");
    fs::write(
        home.join(".zshrc"),
        format!("{common}\n{}", case.rc).replace("\r\n", "\n"),
    )?;
    for (name, body) in [
        (
            "prefix",
            include_str!("../../tests/plugins/prefix.plugin.zsh"),
        ),
        (
            "suffix",
            include_str!("../../tests/plugins/suffix.plugin.zsh"),
        ),
    ] {
        let dir = home.join("oh-my-zsh/plugins").join(name);
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join(format!("{name}.plugin.zsh")),
            body.replace("\r\n", "\n"),
        )?;
    }
    Ok(())
}

fn verify(home: &Path, case: &Case) -> io::Result<()> {
    // Report only the failed condition. Plugin diagnostics and editor
    // contents may contain local paths or private shell state.
    let errors = fs::metadata(home.join("errors"))?.len();
    if errors != 0 {
        return Err(io::Error::other(format!("{errors} stderr bytes")));
    }
    let state = fs::read_to_string(home.join("state"))?.replace("\r\n", "\n");
    if !state.starts_with("registered\n") {
        return Err(io::Error::other("registration check failed"));
    }
    if state != format!("registered\n{}\n", case.expected) {
        return Err(io::Error::other("editor result mismatch"));
    }
    Ok(())
}

fn shell_path(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
}

fn exercise(shell: &Path, case: &Case, forks: &Path, functions: &Path) -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    stage(home, case)?;
    let root = shell_path(home);
    let plugins = shell_path(forks);
    let fpath = shell_path(functions);
    // drive_pty inherits the caller's environment. Clear shell settings and
    // give the plugins an empty executable search directory.
    let inherited: Vec<_> = env::vars_os().map(|(key, _)| key).collect();
    let mut vars: Vec<_> = inherited
        .iter()
        .filter_map(|key| key.to_str())
        .filter(|key| {
            !["SystemRoot", "WINDIR", "COMSPEC", "TMP", "TEMP", "TMPDIR"]
                .iter()
                .any(|k| key.eq_ignore_ascii_case(k))
        })
        .map(|key| (key, None))
        .collect();
    for (name, value) in [
        ("HOME", root.as_str()),
        ("ZDOTDIR", &root),
        ("USERPROFILE", &root),
        ("LOCALAPPDATA", &root),
        ("XDG_CACHE_HOME", &root),
        ("PATH", &root),
        ("FPATH", &fpath),
        ("ZSH_FORKS", &plugins),
        ("TERM", "xterm-256color"),
        ("LC_ALL", "C"),
    ] {
        vars.push((name, Some(OsStr::new(value))));
    }
    let mut drain = None;
    let startup = Instant::now();
    let result = zeta_exec::drive_pty(shell.as_os_str(), home, &vars, |output, input| {
        let (tx, rx) = mpsc::sync_channel(128);
        drain = Some(thread::spawn(move || keybench::forward(output, tx)));
        keybench::settled(&rx, input, startup, true)?;
        let start = Instant::now();
        input.write_all(case.keys)?;
        keybench::settled(&rx, input, start, false)?;
        input.write_all(b"\x18q")
    });
    if let Some(reader) = drain {
        reader
            .join()
            .map_err(|_| io::Error::other("terminal reader failed"))?;
    }
    result?;
    verify(home, case)
}

fn checkout_root() -> io::Result<PathBuf> {
    if let Some(dir) = env::var_os("ZETA_PLUGIN_DIR").or_else(|| env::var_os("ZSH_FORKS")) {
        return fs::canonicalize(dir);
    }
    if let Some(dir) = xtask::test_dir().ancestors().nth(2)
        && dir.join("zsh/Test").is_dir()
    {
        return fs::canonicalize(dir);
    }
    if let Some(home) = env::home_dir()
        && home.join("zsh-forks/zsh").is_dir()
    {
        return fs::canonicalize(home.join("zsh-forks"));
    }
    Err(io::Error::other(
        "set ZETA_PLUGIN_DIR to the local zsh-forks directory",
    ))
}

pub(crate) fn run(compare: bool) -> io::Result<bool> {
    let forks = checkout_root()?;
    let zeta = build_bins(false)?.join(format!("zeta{}", env::consts::EXE_SUFFIX));
    let mut shells = vec![("zeta", zeta)];
    if compare {
        let oracle = env::var_os("ZETA_ORACLE_ZSH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/bin/zsh"));
        let oracle = fs::canonicalize(oracle)?;
        if operator_bench::completion_pin(Some(oracle.as_os_str())) != operator_bench::ZSH_59 {
            return Err(io::Error::other("--oracle requires a native zsh 5.9"));
        }
        shells.push(("zsh 5.9", oracle));
    }
    // Use the same reviewed function library in both shells, including
    // compinit from 5.9. The plugins themselves stay in their checkouts.
    let tmp = tempfile::tempdir()?;
    let functions = operator_bench::write_functions(&forks, tmp.path(), operator_bench::ZSH_59)?;
    let mut ok = true;
    for case in CASES {
        for (label, shell) in &shells {
            match exercise(shell, case, &forks, &functions) {
                Ok(()) => println!("PASS {label} {}", case.name),
                Err(e) => {
                    println!("FAIL {label} {} ({e})", case.name);
                    ok = false;
                }
            }
        }
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Oracle;

    #[test]
    fn startup_modes_keep_the_original_plugin_runner() {
        let mode =
            |args: &[&str]| Oracle::from_args(&args.iter().map(Into::into).collect::<Vec<_>>());
        assert_eq!(mode(&["plugins"]).unwrap(), Oracle::Plugins);
        assert_eq!(
            mode(&["plugins", "--zshrc"]).unwrap(),
            Oracle::PluginStartup { compare: false }
        );
        assert_eq!(
            mode(&["plugins", "--zshrc", "--oracle"]).unwrap(),
            Oracle::PluginStartup { compare: true }
        );
        assert!(mode(&["plugins", "--oracle"]).is_err());
    }

    #[test]
    fn startup_files_use_lf_and_the_selected_directory_layout() {
        let tmp = tempfile::tempdir().unwrap();
        for case in CASES {
            stage(tmp.path(), case).unwrap();
            let rc = fs::read_to_string(tmp.path().join(".zshrc")).unwrap();
            assert!(!rc.contains('\r'));
            if let Some(name) = case.name.strip_prefix("zsh-") {
                assert!(rc.contains(&format!("zsh-{name}/zsh-{name}.plugin.zsh")));
            } else {
                assert!(rc.contains("plugins=(prefix suffix)"));
                for name in ["prefix", "suffix"] {
                    assert!(
                        tmp.path()
                            .join(format!("oh-my-zsh/plugins/{name}/{name}.plugin.zsh"))
                            .is_file()
                    );
                }
            }
        }
    }

    #[test]
    fn require_clean_stderr_registration_and_exact_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let errors = home.join("errors");
        let state = home.join("state");
        for case in CASES {
            let edit = format!("registered\n{}\n", case.expected);
            fs::write(&state, &edit).unwrap();
            fs::write(&errors, "private diagnostic").unwrap();
            let error = verify(home, case).unwrap_err();
            assert!(!error.to_string().contains("private"));
            fs::write(&errors, []).unwrap();
            verify(home, case).unwrap();
            fs::write(&state, case.expected).unwrap();
            assert!(verify(home, case).is_err());
            fs::write(&state, format!("{edit}extra")).unwrap();
            assert!(verify(home, case).is_err());
        }
    }
}
