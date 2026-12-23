//! Temporary files the shell makes for itself.
use std::{env, fs::File, io, path::Path};
use tempfile::NamedTempFile;

/// How many names are tried before a denied creation counts as a failure.
const ATTEMPTS: usize = 16;

/// Windows denies access when a random name belongs to a directory, and the
/// tempfile crate only tries again when a file has the name. A folder that
/// cannot be written looks the same, so the number of names is small.
pub(crate) fn another_name<T>(mut make: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut result = make();
    for _ in 1..ATTEMPTS {
        let denied = |e: &io::Error| e.kind() == io::ErrorKind::PermissionDenied;
        if !cfg!(windows) || !result.as_ref().is_err_and(denied) {
            break;
        }
        result = make();
    }
    result
}

/// Create a temporary file in `dir`. `make` picks a new random name each time.
/// The error names the folder and the system's reason.
pub(crate) fn create<T>(dir: &Path, mut make: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    another_name(|| {
        #[cfg(test)]
        tests::denial()?;
        make()
    })
    .map_err(|e| {
        // The crate adds the random name, which tells nobody anything.
        let text = e.to_string();
        let system = text.split_once(" at path ").map_or(&*text, |(s, _)| s);
        let folder = dir.display();
        let message = format!("cannot create a temporary file in {folder}: {system}");
        io::Error::new(e.kind(), message)
    })
}

/// A named file in the system's temporary folder.
pub(crate) fn named() -> io::Result<NamedTempFile> {
    create(&env::temp_dir(), NamedTempFile::new)
}

/// A file without a name, gone when its last handle closes.
pub(crate) fn unnamed() -> io::Result<File> {
    create(&env::temp_dir(), tempfile::tempfile)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::Cell;

    const DENIED: i32 = if cfg!(windows) { 5 } else { 13 };

    thread_local! { static DENIALS: Cell<usize> = const { Cell::new(0) }; }

    /// Fail the next `count` creations on this thread as the system would.
    fn deny(count: usize) {
        DENIALS.set(count);
    }

    pub(super) fn denial() -> io::Result<()> {
        match DENIALS.get() {
            0 => Ok(()),
            n => {
                DENIALS.set(n - 1);
                Err(io::Error::from_raw_os_error(DENIED))
            }
        }
    }

    /// `run` meets denied names. It gives the error text, if any. Every host
    /// must report the folder when no name works, and Windows must get over a
    /// single denied name.
    pub(crate) fn check_denials(dir: &Path, mut run: impl FnMut() -> String) {
        deny(if cfg!(windows) { ATTEMPTS } else { 1 });
        let err = run();
        assert_eq!(DENIALS.replace(0), 0, "not every name was tried: {err}");
        let expected = format!("cannot create a temporary file in {}: ", dir.display());
        assert!(err.contains(&expected), "{err}");
        assert!(err.contains(&format!("(os error {DENIED})")), "{err}");
        if cfg!(windows) {
            deny(1);
            assert_eq!(run(), "");
            assert_eq!(DENIALS.get(), 0, "the denied name was not used");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_directory_with_the_random_name_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("taken")).unwrap();
        let mut names = ["taken", "free"].into_iter();
        let file = create(dir.path(), || {
            File::create_new(dir.path().join(names.next().unwrap()))
        });
        assert!(file.is_ok(), "{file:?}");
    }

    #[test]
    fn every_random_file_is_made_with_another_name_in_reserve() {
        fn look(dir: &Path, bare: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    look(&path, bare);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let calls = [
                        concat!("tempfile::", "tempfile()"),
                        concat!("use tempfile::", "tempfile;"),
                        concat!("{tempdir, ", "tempfile}"),
                        concat!("NamedTempFile::", "new()"),
                    ];
                    for (n, line) in text.lines().enumerate() {
                        if calls.iter().any(|c| {
                            line.match_indices(c)
                                .any(|(at, _)| !line[..at].ends_with("crate::tests::"))
                        }) {
                            bare.push(format!("{}:{}: {line}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        let mut bare = vec![];
        look(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut bare,
        );
        assert!(bare.is_empty(), "{}", bare.join("\n"));
    }

    #[test]
    fn an_unwritable_folder_fails_after_a_few_names() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("closed");
        #[cfg(windows)]
        crate::platform::fixture_directory_acl(&folder, "(D;;0x2;;;WD)");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir(&folder).unwrap();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        }
        let mut tries = 0;
        let result = create(&folder, || {
            tries += 1;
            NamedTempFile::new_in(&folder)
        });
        let err = result.unwrap_err();
        assert_eq!(tries, if cfg!(windows) { ATTEMPTS } else { 1 });
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let system = io::Error::from_raw_os_error(DENIED);
        let folder = folder.display();
        assert_eq!(
            err.to_string(),
            format!("cannot create a temporary file in {folder}: {system}")
        );
    }

    #[test]
    fn other_errors_are_not_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let mut tries = 0;
        let result = create(&missing, || {
            tries += 1;
            NamedTempFile::new_in(&missing)
        });
        let err = result.unwrap_err();
        assert_eq!((tries, err.kind()), (1, io::ErrorKind::NotFound));
    }

    #[test]
    fn shell_code_gets_over_a_denied_name() {
        let system = env::temp_dir();
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().display().to_string().replace('\\', "/");
        let prefix = format!("{prefix}/");
        let own = format!("TMPPREFIX={prefix}zsh; . =(print x=hi); [[ $x == hi ]]");
        let fc = "print -s 'print one'; print -s two; fc -e : 1 1";
        let mut scripts = vec![
            (own.as_str(), Path::new(&prefix)),
            (". <(print x=hi); [[ $x == hi ]]", &system),
            (fc, &system),
        ];
        if cfg!(windows) {
            scripts.push(("f() { print hi > $1 }; f >(read x)", &system));
        }
        for (script, folder) in scripts {
            check_denials(folder, || {
                let (status, _, err) = crate::tests::eval_at(script, dir.path());
                assert!(status.last == 0 || !err.is_empty(), "{script}");
                // `fc` shows the command that it runs.
                err.strip_prefix("print one\n").unwrap_or(&err).to_owned()
            });
        }
    }
}
