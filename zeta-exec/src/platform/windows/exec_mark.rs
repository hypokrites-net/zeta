// T974b: zeta's own executable mark for files without a PATHEXT suffix.
//
// Windows has no execute bit that `chmod +x` can set on an ordinary file:
// the inherited ACL usually grants execute already, and Windows runs a file
// by its suffix. zeta therefore records `chmod +x` itself, as an empty NTFS
// alternate data stream named `zeta.x` on the file (`file:zeta.x`).
//
// - Windows never consults this stream, so the mark makes nothing runnable
//   outside zeta; zeta only uses it for `[[ -x ]]`, `$commands`, hashing
//   and lookups.
// - The stream lives on the file, not in a repository: git and other tools
//   that read only the main stream never store it.
// - It moves with renames and survives NTFS copies through CopyFile
//   (Explorer, `copy`, `Copy-Item`); copies to FAT/exFAT, network shares
//   without stream support, archives and git checkouts drop it.
// - Setting or clearing it keeps the file's last-write time.
use super::*;

const STREAM: &str = ":zeta.x";

fn stream(path: &Path) -> std::ffi::OsString {
    let mut name = path.as_os_str().to_owned();
    name.push(STREAM);
    name
}

/// Whether `chmod +x` through zeta marked this regular file.
/// A symbolic link carries its target's mark, as a Unix link its target's mode.
pub(crate) fn marked(path: &Path) -> bool {
    let target;
    let path = if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
        match std::fs::canonicalize(path) {
            Ok(resolved) => {
                target = resolved;
                target.as_path()
            }
            Err(_) => return false,
        }
    } else {
        path
    };
    std::fs::symlink_metadata(stream(path)).is_ok_and(|m| m.is_file())
}

/// Record (`on`) or clear the mark on a regular file. Directories are left
/// alone: they are searchable whatever their mark.
pub(crate) fn set_mark(path: &Path, on: bool) -> io::Result<()> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() || marked(path) == on {
        return Ok(());
    }
    let modified = meta.modified().ok();
    if on {
        std::fs::File::create(stream(path))?;
    } else {
        match std::fs::remove_file(stream(path)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    if let Some(time) = modified {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        let _ = std::fs::File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .and_then(|f| f.set_modified(time));
    }
    Ok(())
}

/// What a chmod mode does to the owner's execute bit: Some(true) sets it,
/// Some(false) clears it, None leaves it. Octal modes and symbolic clauses
/// (`+x`, `u-x`, `a=rx`, `go-x`, comma lists) are understood; a clause that
/// names only group/other does not touch the mark.
pub(crate) fn mode_execute(mode: &[u8]) -> Option<bool> {
    if !mode.is_empty() && mode.iter().all(|b| (b'0'..=b'7').contains(b)) {
        let bits = u32::from_str_radix(std::str::from_utf8(mode).ok()?, 8).ok()?;
        return Some(bits & 0o111 != 0);
    }
    let mut result = None;
    for clause in mode.split(|&b| b == b',') {
        let who_len = clause.iter().take_while(|b| b"ugoa".contains(b)).count();
        let (who, mut rest) = clause.split_at(who_len);
        let owner = who.is_empty() || who.iter().any(|b| b"ua".contains(b));
        if rest.is_empty() {
            return None;
        }
        while let Some((&op, tail)) = rest.split_first() {
            if !b"+-=".contains(&op) {
                return None;
            }
            let perms_len = tail.iter().take_while(|b| !b"+-=".contains(b)).count();
            let (perms, next) = tail.split_at(perms_len);
            if !perms.iter().all(|b| b"rwxXstugo".contains(b)) {
                return None;
            }
            if owner {
                let x = perms.contains(&b'x');
                match op {
                    b'+' if x => result = Some(true),
                    b'-' if x => result = Some(false),
                    b'=' => result = Some(x),
                    _ => {}
                }
            }
            rest = next;
        }
    }
    result
}

fn command_is_chmod(name: &OsStr) -> bool {
    Path::new(name).file_name().is_some_and(|base| {
        base.eq_ignore_ascii_case("chmod") || base.eq_ignore_ascii_case("chmod.exe")
    })
}

/// Mirror an external `chmod` launched through zeta onto the marks of the
/// files it names (relative to `cwd`). Unknown long options, such as
/// `--reference`, leave every mark alone.
pub(crate) fn mirror_external_chmod(name: &OsStr, argv: &[&OsStr], cwd: &Path) {
    if !command_is_chmod(name) {
        return;
    }
    let mut mode = None;
    let mut files = vec![];
    let mut options_done = false;
    for arg in argv {
        let bytes = arg.as_encoded_bytes();
        if !options_done && mode.is_none() {
            if bytes == b"--" {
                options_done = true;
                continue;
            }
            if bytes.starts_with(b"--") {
                if [
                    &b"--recursive"[..],
                    b"--verbose",
                    b"--changes",
                    b"--silent",
                    b"--quiet",
                ]
                .contains(&bytes)
                    || bytes.starts_with(b"--preserve-root")
                    || bytes.starts_with(b"--no-preserve-root")
                {
                    continue;
                }
                return;
            }
            if bytes.len() > 1
                && bytes[0] == b'-'
                && bytes[1..].iter().all(|b| b"cfvRHLP".contains(b))
            {
                continue;
            }
        }
        if mode.is_none() {
            mode = Some(bytes);
        } else {
            files.push(*arg);
        }
    }
    let Some(on) = mode.and_then(mode_execute) else {
        return;
    };
    for file in files {
        let _ = set_mark(&cwd.join(file), on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_set_clear_or_keep_the_owner_execute_mark() {
        for (mode, want) in [
            (&b"755"[..], Some(true)),
            (b"0644", Some(false)),
            (b"100", Some(true)),
            (b"+x", Some(true)),
            (b"u+x", Some(true)),
            (b"a-x", Some(false)),
            (b"-x", Some(false)),
            (b"=rw", Some(false)),
            (b"u=rwx,go=rx", Some(true)),
            (b"go-x", None),
            (b"g+x", None),
            (b"+r", None),
            (b"u+x,u-x", Some(false)),
            (b"u+r-x", Some(false)),
            (b"zz", None),
            (b"", None),
        ] {
            assert_eq!(
                mode_execute(mode),
                want,
                "{}",
                String::from_utf8_lossy(mode)
            );
        }
    }

    // T991: B13whence; a link chain to a marked file is executable, as on Unix.
    #[test]
    fn a_symbolic_link_carries_its_targets_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::write(&real, b"").unwrap();
        let link = tmp.path().join("link");
        let chain = tmp.path().join("chain");
        if std::os::windows::fs::symlink_file("real", &link).is_err() {
            eprintln!("skipped: symbolic links need developer mode or elevation");
            return;
        }
        std::os::windows::fs::symlink_file("link", &chain).unwrap();
        assert!(!marked(&chain));
        set_mark(&real, true).unwrap();
        assert!(marked(&link) && marked(&chain));
        set_mark(&real, false).unwrap();
        assert!(!marked(&chain));
        let dangling = tmp.path().join("dangling");
        std::os::windows::fs::symlink_file("missing", &dangling).unwrap();
        assert!(!marked(&dangling));
    }

    #[test]
    fn mark_set_clear_lookup_keep_the_file_and_its_time() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("tool");
        std::fs::write(&file, b"body").unwrap();
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        assert!(!marked(&file));
        set_mark(&file, true).unwrap();
        assert!(marked(&file));
        assert_eq!(std::fs::read(&file).unwrap(), b"body");
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );
        // The mark survives a rename and an NTFS copy.
        let moved = tmp.path().join("moved");
        std::fs::rename(&file, &moved).unwrap();
        assert!(marked(&moved));
        set_mark(&moved, false).unwrap();
        assert!(!marked(&moved));
        set_mark(&moved, false).unwrap();
        // Directories are never marked.
        set_mark(tmp.path(), true).unwrap();
        assert!(!marked(tmp.path()));
        assert!(set_mark(&tmp.path().join("missing"), true).is_err());
    }

    #[test]
    fn external_chmod_arguments_mirror_onto_marks() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::write(&a, []).unwrap();
        std::fs::write(&b, []).unwrap();
        let run = |name: &str, args: &[&str]| {
            let argv: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            mirror_external_chmod(OsStr::new(name), &argv, tmp.path());
        };
        run("chmod", &["+x", "a", "b"]);
        assert!(marked(&a) && marked(&b));
        run("C:/bin/CHMOD.EXE", &["-v", "-x", "a"]);
        assert!(!marked(&a) && marked(&b));
        run("chmod", &["--reference=a", "b"]);
        assert!(marked(&b));
        run("chmodx", &["-x", "b"]);
        assert!(marked(&b));
        run("chmod", &["-R", "--", "644", "b"]);
        assert!(!marked(&b));
    }

    // T2060: the last four bytes of a name can begin inside a character.
    #[test]
    fn a_command_name_of_any_characters_is_compared() {
        for c in ["é", "日", "🦀"] {
            for tail in ["", "a", "ab", "abc", "abcd", ".exe"] {
                for name in [format!("{c}{tail}"), format!("x{c}{c}{tail}")] {
                    assert!(!command_is_chmod(OsStr::new(&name)), "{name}");
                }
            }
        }
        for name in ["chmod", "Chmod.EXE", "C:/bin/chmod.exe"] {
            assert!(command_is_chmod(OsStr::new(name)), "{name}");
        }
        for name in ["chmod.com", "日/chmo", ".exe", ""] {
            assert!(!command_is_chmod(OsStr::new(name)), "{name}");
        }
    }
}
