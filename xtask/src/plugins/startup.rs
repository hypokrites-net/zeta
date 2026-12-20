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

fn exercise(
    shell: &Path,
    case: &Case,
    forks: &Path,
    functions: &Path,
    cache: &Path,
    disabled: bool,
) -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    stage(home, case)?;
    let root = shell_path(home);
    let cache = shell_path(cache);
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
        ("LOCALAPPDATA", &cache),
        ("XDG_CACHE_HOME", &cache),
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
    let mut args = vec![OsStr::new("-i")];
    if disabled {
        args.push(OsStr::new("--no-cache"));
    }
    let result =
        zeta_exec::drive_pty_with_args(shell.as_os_str(), &args, home, &vars, |output, input| {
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

const BENCH_RC: &str = r#"
source "$ZSH_FORKS/zsh-autosuggestions/zsh-autosuggestions.plugin.zsh" || exit 1
unset ZSH_AUTOSUGGEST_USE_ASYNC
source "$ZSH_FORKS/zsh-completions/zsh-completions.plugin.zsh" || exit 1
source "$ZSH_FORKS/zsh-history-substring-search/zsh-history-substring-search.plugin.zsh" || exit 1
source "$ZSH_FORKS/zsh-syntax-highlighting/zsh-syntax-highlighting.plugin.zsh" || exit 1
(( $+functions[_zsh_autosuggest_start] && $+functions[history-substring-search-up] &&
   $+functions[_zsh_highlight_preexec_hook] )) || exit 1
[[ -f ${fpath[-1]}/_hello ]] || exit 1
print registered
"#;

fn parse_stat(stderr: &[u8], warm: bool) -> io::Result<u64> {
    let count = std::str::from_utf8(stderr)
        .ok()
        .and_then(|s| s.trim_end().strip_prefix("zeta: file_parses="))
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| io::Error::other("missing parse count or unexpected diagnostics"))?;
    if (warm && count != 0) || (!warm && count < 5) {
        return Err(io::Error::other(format!(
            "unexpected file_parses={count} (warm={warm})"
        )));
    }
    Ok(count)
}

#[test]
fn benchmark_requires_cold_parses_and_zero_warm_parses() {
    assert_eq!(parse_stat(b"zeta: file_parses=5\n", false).unwrap(), 5);
    assert_eq!(parse_stat(b"zeta: file_parses=0\r\n", true).unwrap(), 0);
    assert!(parse_stat(b"zeta: file_parses=1\n", true).is_err());
    assert!(parse_stat(b"zeta: file_parses=0\n", false).is_err());
    assert!(parse_stat(b"", true).is_err());
}

pub(crate) fn bench() -> io::Result<bool> {
    use operator_bench::{MEASURED, WARMUPS, median, percentile};
    let forks = checkout_root()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let zeta = operator_bench::build_release(root)?;
    let tmp = tempfile::tempdir()?;
    let functions = operator_bench::write_functions(&forks, tmp.path(), operator_bench::ZSH_59)?;
    let mut samples = [Vec::new(), Vec::new()];
    let mut counts = [None; 2];
    for pair in 0..WARMUPS + MEASURED {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        fs::write(home.join(".zshrc"), BENCH_RC.replace("\r\n", "\n"))?;
        let mut cmd = std::process::Command::new(&zeta);
        crate::runner::isolate(&mut cmd, home);
        cmd.env("PATH", home)
            .env("ZSH_FORKS", shell_path(&forks))
            .env("FPATH", shell_path(&functions))
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C")
            .env("ZETA_PARSE_STATS", "1")
            .args(["-dic", ":"])
            .stdin(std::process::Stdio::null());
        for (index, times) in samples.iter_mut().enumerate() {
            let start = Instant::now();
            let out = crate::runner::capture(&mut cmd, None)?;
            let elapsed = start.elapsed().as_micros();
            if !out.status.success() || out.stdout != b"registered\n" {
                return Err(io::Error::other(crate::runner::summary(
                    out.status,
                    &out.stdout,
                    &out.stderr,
                )));
            }
            let count = parse_stat(&out.stderr, index == 1)?;
            if *counts[index].get_or_insert(count) != count {
                return Err(io::Error::other("parse count changed"));
            }
            if pair >= WARMUPS {
                times.push(elapsed);
            }
        }
    }
    for ((label, values), count) in ["cold", "warm"].into_iter().zip(samples).zip(counts) {
        let count = count.unwrap();
        println!(
            "plugins {label} n={MEASURED} median_us={} p95_us={} file_parses={count}",
            median(&values).unwrap(),
            percentile(&values, 95).unwrap()
        );
    }
    Ok(true)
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

// Re-publishing an identical tree leaves its mtime alone. Only a decoded
// hit promotes an existing entry, even on a coarse-resolution filesystem.
fn age_entries(cache: &Path) -> io::Result<Vec<PathBuf>> {
    let root = cache.join(if cfg!(windows) { "zeta/cache" } else { "zeta" });
    let mut entries = Vec::new();
    for shard in fs::read_dir(root)? {
        let shard = shard?;
        if !shard.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(shard.path())? {
            let path = entry?.path();
            if path.extension() == Some(OsStr::new("ztc")) {
                fs::File::options()
                    .write(true)
                    .open(&path)?
                    .set_modified(std::time::UNIX_EPOCH)?;
                entries.push(path);
            }
        }
    }
    Ok(entries)
}

pub(crate) fn run(compare: bool) -> io::Result<bool> {
    let forks = checkout_root()?;
    let zeta = build_bins(false)?.join(format!("zeta{}", env::consts::EXE_SUFFIX));
    let oracle = if compare {
        let oracle = env::var_os("ZETA_ORACLE_ZSH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/bin/zsh"));
        let oracle = fs::canonicalize(oracle)?;
        if operator_bench::completion_pin(Some(oracle.as_os_str())) != operator_bench::ZSH_59 {
            return Err(io::Error::other("--oracle requires a native zsh 5.9"));
        }
        Some(oracle)
    } else {
        None
    };
    // Use the same reviewed function library in both shells, including
    // compinit from 5.9. The plugins themselves stay in their checkouts.
    let tmp = tempfile::tempdir()?;
    let functions = operator_bench::write_functions(&forks, tmp.path(), operator_bench::ZSH_59)?;
    let mut ok = true;
    for case in CASES {
        let cache = tempfile::tempdir()?;
        let off = tempfile::tempdir()?;
        let mut check = |label: &str, shell: &Path, dir: &Path, disabled: bool| match exercise(
            shell, case, &forks, &functions, dir, disabled,
        ) {
            Ok(()) => println!("PASS {label} {}", case.name),
            Err(e) => {
                println!("FAIL {label} {} ({e})", case.name);
                ok = false;
            }
        };
        check("zeta cold", &zeta, cache.path(), false);
        let entries = age_entries(cache.path())?;
        check("zeta warm", &zeta, cache.path(), false);
        if !entries.iter().any(|p| {
            fs::metadata(p)
                .and_then(|m| m.modified())
                .is_ok_and(|t| t > std::time::UNIX_EPOCH)
        }) {
            return Err(io::Error::other("no warm plugin cache hit"));
        }
        check("zeta --no-cache", &zeta, off.path(), true);
        if off.path().join("zeta").exists() {
            return Err(io::Error::other("--no-cache published entries"));
        }
        if let Some(shell) = &oracle {
            check("zsh 5.9", shell, off.path(), false);
        }
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Oracle;

    #[test]
    fn age_entries_only_marks_compiled_files() {
        let tmp = tempfile::tempdir().unwrap();
        let shard = tmp.path().join(if cfg!(windows) {
            "zeta/cache/ab"
        } else {
            "zeta/ab"
        });
        fs::create_dir_all(&shard).unwrap();
        let path = shard.join("test.ztc");
        fs::write(&path, []).unwrap();
        fs::write(shard.join("another"), []).unwrap();
        assert_eq!(
            age_entries(tmp.path()).unwrap(),
            std::slice::from_ref(&path)
        );
        assert_eq!(
            fs::metadata(path).unwrap().modified().unwrap(),
            std::time::UNIX_EPOCH
        );
    }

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
