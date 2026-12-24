// Follows zsh Test/ztst.zsh (ZTST_getline and ZTST_getchunk); zsh's licence applies, see THIRD-PARTY-NOTICES.md.
pub mod notices;
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

/// The folder that holds the workspace.
pub fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lies in the workspace")
}

pub struct Chunk {
    pub id: String,
    pub code: Vec<u8>,
}
/// ztst ignores column-one comments even inside chunks. It retains leading
/// indentation and joins physical lines with one newline and no final newline.
pub fn chunks(name: &str, input: &[u8]) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut current: Option<Chunk> = None;
    let mut active = false;
    for (i, line) in input.split(|b| *b == b'\n').enumerate() {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.starts_with(b"#") {
            continue;
        }
        if active
            && line.first().is_some_and(|b| matches!(b, b' ' | b'\t'))
            && line.iter().any(|b| !matches!(b, b' ' | b'\t'))
        {
            let chunk = current.get_or_insert_with(|| Chunk {
                id: format!("{name}:{}", i + 1),
                code: vec![],
            });
            if !chunk.code.is_empty() {
                chunk.code.push(b'\n')
            }
            chunk.code.extend_from_slice(line);
        } else {
            if let Some(chunk) = current.take() {
                chunks.push(chunk)
            }
            if line.starts_with(b"%") {
                active = matches!(
                    line.split(|b| b.is_ascii_whitespace()).next(),
                    Some(b"%prep" | b"%test" | b"%clean")
                );
            }
        }
    }
    if let Some(chunk) = current {
        chunks.push(chunk)
    }
    chunks
}

/// A whole line of five equals signs separates independent shell inputs.
pub fn case_chunks(name: &str, input: &[u8]) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut start = 1;
    let mut code = Vec::new();
    for (i, physical) in input.split_inclusive(|b| *b == b'\n').enumerate() {
        let content = physical.strip_suffix(b"\n").unwrap_or(physical);
        let content = content.strip_suffix(b"\r").unwrap_or(content);
        if content == b"=====" {
            if !code.is_empty() {
                chunks.push(Chunk {
                    id: format!("{name}:{start}"),
                    code: std::mem::take(&mut code),
                });
            }
            start = i + 2;
        } else {
            code.extend_from_slice(content);
            if physical.ends_with(b"\n") {
                code.push(b'\n');
            }
        }
    }
    if !code.is_empty() {
        chunks.push(Chunk {
            id: format!("{name}:{start}"),
            code,
        });
    }
    chunks
}

/// The folder an environment variable names, which docs/TESTING.md explains.
fn outside(variable: &str, holds: &str) -> io::Result<PathBuf> {
    match env::var_os(variable).filter(|dir| !dir.is_empty()) {
        Some(dir) if Path::new(&dir).is_dir() => Ok(dir.into()),
        Some(dir) => Err(io::Error::other(format!(
            "{variable}: no folder {}",
            Path::new(&dir).display()
        ))),
        None => Err(io::Error::other(format!(
            "{variable} is not set: it names {holds} (docs/TESTING.md)"
        ))),
    }
}

/// zsh's own tests, the folder `Test` of its source tree.
pub fn test_dir() -> io::Result<PathBuf> {
    outside("ZETA_ZSH_TEST_DIR", "the folder Test of a zsh source tree")
}

/// The folder that holds the checkouts of zsh plugins.
pub fn plugin_dir() -> io::Result<PathBuf> {
    outside(
        "ZETA_PLUGIN_DIR",
        "the folder with the checkouts of zsh plugins",
    )
}

/// For a test that needs an outside folder: the folder, or `None` and one
/// line that says why the test did not run. The line goes past the capture
/// of the test runner, which hides what passing tests print.
pub fn or_skip<T>(test: &str, needed: io::Result<T>) -> Option<T> {
    // A test may ask more than once.
    static TOLD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let why = match needed {
        Ok(found) => return Some(found),
        Err(why) => why,
    };
    if TOLD.lock().is_ok_and(|mut told| told.insert(test.into())) {
        let _ = writeln!(io::stderr(), "{}", skip_line(test, &why));
    }
    None
}

fn skip_line(test: &str, why: &io::Error) -> String {
    format!("skipped {test}: {why}")
}

/// The Test directory as zeta reads it from ZETA_ZSH_TEST_DIR. zeta refuses
/// an fpath root with `..` components, and on Unix `path::absolute` keeps
/// them, so the path is resolved there.
pub fn shell_test_dir() -> io::Result<PathBuf> {
    shell_dir(&test_dir()?)
}
fn shell_dir(dir: &Path) -> io::Result<PathBuf> {
    #[cfg(unix)]
    return fs::canonicalize(dir);
    #[cfg(not(unix))]
    std::path::absolute(dir)
}
pub fn suite_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = vec![];
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "ztst") && path.is_file() {
            files.push(path)
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(io::Error::other("no .ztst suites found"));
    }
    Ok(files)
}

pub fn corpus() -> io::Result<Vec<Chunk>> {
    let mut all = vec![];
    for file in suite_files(&test_dir()?)? {
        let name = file.file_name().unwrap().to_string_lossy();
        all.extend(chunks(&name, &fs::read(&file)?))
    }
    if all.is_empty() {
        return Err(io::Error::other("no ztst chunks found"));
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_whole_marker_lines_and_preserves_shell_inputs() {
        let cases = case_chunks("review", b"=====\r\n# comment\r\n\r\n <<E\r\n \xff\r\nE\r\n=====\r\n=====x\n =====\n======\n=====\n'open");
        assert_eq!(cases.len(), 3);
        assert_eq!(
            (&cases[0].id[..], cases[0].code.as_slice()),
            ("review:2", &b"# comment\n\n <<E\n \xff\nE\n"[..])
        );
        assert_eq!(cases[1].id, "review:8");
        assert_eq!(cases[1].code, b"=====x\n =====\n======\n");
        assert_eq!(cases[2].id, "review:12");
        assert_eq!(cases[2].code, b"'open");
        assert!(case_chunks("empty", b"=====\n=====").is_empty());
    }

    #[test]
    fn all_review_inputs_are_present() {
        for (name, data, count) in [
            (
                "cases",
                &include_bytes!("../tests/cases/cases.txt")[..],
                193,
            ),
            (
                "cases2",
                &include_bytes!("../tests/cases/cases2.txt")[..],
                172,
            ),
            (
                "cases3",
                &include_bytes!("../tests/cases/cases3.txt")[..],
                188,
            ),
        ] {
            assert_eq!(case_chunks(name, data).len(), count, "{name}");
        }
    }

    #[test]
    fn function_install_keeps_the_compatibility_version() {
        let script = include_str!("../../tools/install-zsh-functions.sh");
        assert!(script.contains(zeta_exec::ZSH_VERSION));
        assert!(!script.contains(zeta_exec::PUBLIC_BUILD));
    }

    #[test]
    fn a_folder_that_is_not_there_skips_a_test_with_one_line() {
        let name = "ZETA_NO_SUCH_VARIABLE";
        let missing = outside(name, "a folder").unwrap_err();
        assert_eq!(
            skip_line("a_test", &missing),
            "skipped a_test: ZETA_NO_SUCH_VARIABLE is not set: it names a folder (docs/TESTING.md)"
        );
        assert!(or_skip("an example", outside(name, "a folder")).is_none());
        assert_eq!(or_skip("an example", Ok(1)), Some(1));
        // The folder of the package stands for one that is there.
        assert!(outside("CARGO_MANIFEST_DIR", "a folder").is_ok());
    }

    #[test]
    fn shell_test_dir_has_no_parent_components() {
        let tmp = tempfile::tempdir().unwrap();
        let test = tmp.path().join("zsh/Test");
        fs::create_dir_all(&test).unwrap();
        fs::create_dir(tmp.path().join("other")).unwrap();
        let dir = shell_dir(&tmp.path().join("other/../zsh/Test")).unwrap();
        assert!(dir.is_absolute());
        assert!(
            !dir.components()
                .any(|c| c == std::path::Component::ParentDir),
            "{}",
            dir.display()
        );
        assert!(dir.ends_with("zsh/Test"));
        assert_eq!(
            fs::canonicalize(&dir).unwrap(),
            fs::canonicalize(&test).unwrap()
        );
    }

    #[test]
    fn extracts_scripts_including_nonzero_status_and_setup() {
        let chunks=chunks("suite",b"%prep\r\n  mkdir tmp\r\n%test\n  false\n# skipped\n    :\n1d:status\n> output\n? error\n\n%clean\n  cleanup");
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[1].id, "suite:4");
        assert_eq!(chunks[1].code, b"  false\n    :");
    }
}
