// Follows zsh Src/Modules/files.c. Andrew Main's notice applies.
// See THIRD-PARTY-NOTICES.md.
//! zsh/files. All operands resolve against the shell's working directory.
use crate::{Descriptors, Fault, Result, Shell, fpath, platform, system_text, word};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
fn octal(bytes: &[u8]) -> io::Result<u32> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| u32::from_str_radix(s, 8).ok())
        .filter(|m| *m <= 0o7777)
        .ok_or_else(|| {
            let mode = String::from_utf8_lossy(bytes);
            invalid(format!("invalid mode `{mode}'"))
        })
}

#[cfg(unix)]
fn account(name: &[u8], group: bool) -> io::Result<u32> {
    platform::identity_name(name, group)
        .or_else(|| std::str::from_utf8(name).ok()?.parse().ok())
        .filter(|id| *id != u32::MAX)
        .ok_or_else(|| {
            let kind = if group { "group" } else { "user" };
            let name = String::from_utf8_lossy(name);
            invalid(format!("{name}: no such {kind}"))
        })
}

#[cfg(unix)]
fn ownership(spec: &[u8], group_only: bool) -> io::Result<(Option<u32>, Option<u32>)> {
    if group_only {
        return Ok((None, Some(account(spec, true)?)));
    }
    let sep = if spec.contains(&b':') { b':' } else { b'.' };
    let mut parts = spec.splitn(2, |b| *b == sep);
    let user = parts.next().unwrap();
    let uid = (!user.is_empty())
        .then(|| account(user, false))
        .transpose()?;
    let gid = match parts.next() {
        None => None,
        Some([]) => Some(
            uid.and_then(platform::primary_group)
                .ok_or_else(|| invalid("unknown primary group"))?,
        ),
        Some([b]) if *b == sep => None,
        Some(g) => Some(account(g, true)?),
    };
    if uid.is_none() && gid.is_none() {
        return Err(invalid("missing owner"));
    }
    Ok((uid, gid))
}

struct Command<'a> {
    cmd: &'a str,
    flags: String,
    mode: Option<u32>,
    fds: &'a Descriptors,
    #[cfg(unix)]
    owner: (Option<u32>, Option<u32>),
}

fn take<'a>(args: &mut &'a [Vec<u8>]) -> io::Result<&'a [u8]> {
    let (arg, rest) = args
        .split_first()
        .ok_or_else(|| invalid("not enough arguments"))?;
    *args = rest;
    Ok(arg)
}

impl Shell<'_> {
    pub(super) fn files_builtin(
        &mut self,
        name: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        self.run_files(name, args, fds).map_err(|e| Fault {
            builtin: Some(name),
            ..Fault::error(system_text(&e))
        })
    }

    fn run_files(
        &mut self,
        name: &'static str,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> io::Result<i32> {
        let cmd = name.strip_prefix("zf_").unwrap_or(name);
        let allowed = match cmd {
            "chmod" => "Rs",
            "chown" | "chgrp" => "hRs",
            "ln" => "dfhins",
            "mkdir" => "pm",
            "mv" => "fi",
            "rm" => "dfiRrs",
            _ => "",
        };
        let mut op = Command {
            cmd,
            flags: String::new(),
            mode: None,
            fds,
            #[cfg(unix)]
            owner: (None, None),
        };
        // rmdir and sync take operands only. Strip a leading terminator
        // but leave dash-prefixed filenames for the command.
        while args.first().is_some_and(|w| {
            w == b"--" || !allowed.is_empty() && w.starts_with(b"-") && w.len() > 1
        }) {
            let arg = take(&mut args)?;
            if arg == b"--" {
                break;
            }
            for (i, &b) in arg.iter().enumerate().skip(1) {
                if !allowed.contains(b as char) {
                    return Err(invalid(format!("bad option: -{}", b as char)));
                }
                if b == b'm' {
                    op.mode = Some(octal(if i + 1 == arg.len() {
                        take(&mut args)?
                    } else {
                        &arg[i + 1..]
                    })?);
                    break;
                }
                op.flags.push(b as char);
            }
        }
        match cmd {
            "sync" => {
                if !args.is_empty() {
                    return Err(invalid("too many arguments"));
                }
                #[cfg(unix)]
                platform::sync_files();
                // Windows has no unprivileged system-wide sync. Flush the
                // shell's disk handles, skipping handles opened read-only.
                #[cfg(windows)]
                for file in fds.values().flatten() {
                    if file.metadata().is_ok_and(|m| m.is_file())
                        && let Err(e) = file.sync_all()
                        && e.kind() != io::ErrorKind::PermissionDenied
                    {
                        return Err(e);
                    }
                }
                return Ok(0);
            }
            "chmod" => op.mode = Some(octal(take(&mut args)?)?),
            "chgrp" | "chown" => {
                #[cfg(windows)]
                return Err(io::Error::other("not supported on this platform"));
                #[cfg(unix)]
                {
                    op.owner = ownership(take(&mut args)?, cmd == "chgrp")?;
                }
            }
            _ => {}
        }
        let force_rm = cmd == "rm" && op.has('f');
        if args.is_empty() && !force_rm {
            return Err(invalid("not enough arguments"));
        }
        let native = |arg: &[u8]| -> io::Result<PathBuf> {
            if arg.is_empty() || arg.contains(&0) {
                return Err(invalid("invalid filename"));
            }
            Ok(PathBuf::from(
                word::native(arg).map_err(|e| invalid(e.message))?,
            ))
        };
        let dest = if matches!(cmd, "mv" | "ln") {
            let (last, rest) = args.split_last().unwrap();
            if rest.is_empty() {
                return Err(invalid("not enough arguments"));
            }
            args = rest;
            let path = self.locate(native(last)?);
            let dir = if op.has('h') || op.has('n') {
                path.symlink_metadata()
                    .is_ok_and(|m| m.is_dir() && !fpath::linked(&m))
            } else {
                path.is_dir()
            };
            if !dir && rest.len() > 1 {
                return Err(invalid("last of many arguments must be a directory"));
            }
            Some((path, dir))
        } else {
            None
        };
        let mut failed = false;
        for arg in args {
            let raw = native(arg)?;
            let path = self.locate(&raw);
            let result = if let Some((target, dir)) = &dest {
                let to = if *dir {
                    target.join(raw.file_name().ok_or_else(|| invalid("invalid source"))?)
                } else {
                    target.clone()
                };
                op.transfer(&raw, &path, &to)
            } else {
                match cmd {
                    "mkdir" => op.mkdir(&path, self.environment.creation_mask),
                    "rmdir" => fs::remove_dir(&path),
                    _ => op.walk(&path),
                }
            };
            if let Err(e) = result
                && !force_rm
            {
                let text = system_text(&e);
                let raw = raw.display();
                let message = match cmd {
                    "mkdir" => format!("cannot make directory `{raw}': {text}"),
                    "rmdir" => format!("cannot remove directory `{raw}': {text}"),
                    // ln looks at the source before it names the pair.
                    "ln" if path.symlink_metadata().map_or(true, |m| m.is_dir()) => {
                        format!("{raw}: {text}")
                    }
                    "mv" | "ln" => format!("`{raw}': {text}"),
                    _ => format!("{raw}: {text}"),
                };
                let fault = Fault {
                    builtin: Some(name),
                    ..Fault::error(message)
                };
                self.report_at(fault, fds, self.line);
                failed = true;
            }
        }
        Ok(i32::from(failed))
    }
}

impl Command<'_> {
    fn has(&self, c: char) -> bool {
        self.flags.contains(c)
    }
    fn confirm(&self, path: &Path, action: &str) -> io::Result<bool> {
        if self.has('f') {
            return Ok(true);
        }
        if !self.has('i') {
            if self.cmd == "ln" {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if path.is_symlink() || platform::check_access(path, true).is_ok() {
                return Ok(true);
            }
        }
        write!(
            platform::file(self.fds, 2)?,
            "{}: {action} {}? ",
            self.cmd,
            path.display()
        )?;
        let mut input = platform::file(self.fds, 0)?;
        let mut byte = [0];
        if input.read(&mut byte)? == 0 {
            return Ok(false);
        }
        let yes = matches!(byte[0], b'y' | b'Y');
        while byte[0] != b'\n' && input.read(&mut byte)? != 0 {}
        Ok(yes)
    }

    fn transfer(&self, raw: &Path, src: &Path, to: &Path) -> io::Result<()> {
        let symbolic = self.has('s');
        if !symbolic && src.symlink_metadata()?.is_dir() && self.cmd == "ln" && !self.has('d') {
            return Err(invalid("Is a directory"));
        }
        if to.symlink_metadata().is_ok() {
            if !self.confirm(to, "replace")? {
                return Ok(());
            }
            if self.cmd == "ln" {
                if src == to
                    || (!to.is_symlink()
                        && src
                            .canonicalize()
                            .is_ok_and(|p| Some(p) == to.canonicalize().ok()))
                {
                    return Err(invalid("same file"));
                }
                unlink(to)?;
            }
        }
        if self.cmd == "mv" {
            return rename(src, to);
        }
        if !symbolic {
            return fs::hard_link(src, to);
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(raw, to)
        }
        #[cfg(windows)]
        {
            if to.parent().unwrap().join(raw).is_dir() {
                std::os::windows::fs::symlink_dir(raw, to)
            } else {
                std::os::windows::fs::symlink_file(raw, to)
            }
        }
    }

    fn mkdir(&self, path: &Path, mask: Option<u32>) -> io::Result<()> {
        let mode = match self.mode {
            Some(m) => m,
            None => {
                0o777
                    & !match mask {
                        Some(m) => m,
                        None => platform::inherited_mask()?,
                    }
            }
        };
        let mut missing = vec![path];
        if self.has('p') {
            if path.is_dir() {
                return Ok(());
            }
            for parent in path.ancestors().skip(1) {
                if parent.is_dir() {
                    break;
                }
                missing.push(parent);
            }
        }
        for dir in missing.into_iter().rev() {
            let bits = if dir == path { mode } else { mode | 0o300 };
            #[cfg(windows)]
            let result = if mask.is_none() && self.mode.is_none() {
                fs::create_dir(dir)
            } else {
                platform::mkdir(dir, bits)
            };
            #[cfg(unix)]
            let result = {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new()
                    .mode(bits)
                    .create(dir)
                    .and_then(|()| chmod(dir, bits))
            };
            if let Err(e) = result
                && !(self.has('p') && e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir())
            {
                return Err(e);
            }
        }
        Ok(())
    }

    fn walk(&self, path: &Path) -> io::Result<()> {
        let remove = self.cmd == "rm";
        let last = path
            .as_os_str()
            .as_encoded_bytes()
            .rsplit(|b| *b == b'/' || cfg!(windows) && *b == b'\\')
            .find(|part| !part.is_empty());
        if remove && (path.file_name().is_none() || matches!(last, Some(b"." | b".."))) {
            return Err(invalid("refusing to remove root, . or .."));
        }
        // Strip redundant separators so lstat never follows a trailing link.
        let path: PathBuf = path.components().collect();
        let mut parents = Vec::<(PathBuf, fs::File)>::new();
        let recursive = (self.has('r') || self.has('R')) && !self.has('d');
        let mut stack = vec![(path, false)];
        let mut failure = None;
        while let Some((item, leaving)) = stack.pop() {
            let mut visit = || -> io::Result<()> {
                if self.has('s') {
                    if leaving {
                        let (original, handle) = parents.pop().unwrap();
                        verify_directory(&original, &handle)?;
                    }
                    if let Some((parent, handle)) = parents.last() {
                        verify_directory(parent, handle)?
                    }
                    for parent in item.ancestors().skip(1) {
                        if fpath::linked(&parent.symlink_metadata()?) {
                            return Err(invalid("symbolic link in path"));
                        }
                    }
                }
                let meta = item.symlink_metadata()?;
                let link = fpath::linked(&meta);
                if leaving {
                    if link || !meta.is_dir() {
                        return Err(invalid("directory changed"));
                    }
                    return if remove {
                        fs::remove_dir(&item)
                    } else {
                        Ok(())
                    };
                }
                let descend = recursive && meta.is_dir() && !link;
                if remove {
                    if !self.confirm(&item, "remove")? {
                        return Ok(());
                    }
                    if !descend {
                        return unlink(&item);
                    }
                } else {
                    if link && self.has('s') && !self.has('h') {
                        return Err(invalid("refusing to follow symbolic link"));
                    }
                    if let Some(mode) = self.mode {
                        chmod(&item, mode)?
                    }
                    #[cfg(unix)]
                    if self.mode.is_none() {
                        let (uid, gid) = self.owner;
                        if self.has('h') {
                            std::os::unix::fs::lchown(&item, uid, gid)?
                        } else {
                            std::os::unix::fs::chown(&item, uid, gid)?
                        }
                    }
                }
                if descend {
                    if self.has('s') {
                        parents.push((item.clone(), open_directory(&item)?));
                    }
                    if remove || self.has('s') {
                        stack.push((item.clone(), true));
                    }
                    for entry in fs::read_dir(&item)? {
                        stack.push((entry?.path(), false))
                    }
                }
                Ok(())
            };
            if let Err(e) = visit() {
                failure = Some(e)
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(unix)]
use fs::rename;

/// rename(2) puts a file in the place of one that may not be written to: the
/// rights of the folder decide. Windows refuses that for a read-only file.
#[cfg(windows)]
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let refused = match fs::rename(from, to) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => error,
        done => return done,
    };
    let old = to.symlink_metadata().ok().filter(fs::Metadata::is_file);
    let Some(mut rights) = old
        .map(|old| old.permissions())
        .filter(fs::Permissions::readonly)
    else {
        return Err(refused);
    };
    #[expect(clippy::permissions_set_readonly_false, reason = "Windows only")]
    rights.set_readonly(false);
    if fs::set_permissions(to, rights.clone()).is_err() {
        return Err(refused);
    }
    fs::rename(from, to).inspect_err(|_| {
        // Something else stands in the way: the old file is as it was.
        rights.set_readonly(true);
        let _ = fs::set_permissions(to, rights);
    })
}

fn unlink(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if path.symlink_metadata()?.file_type().is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    fs::remove_file(path)
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}
#[cfg(windows)]
use platform::chmod;

fn open_directory(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::*;
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || fpath::linked(&meta) {
        return Err(invalid("directory changed"));
    }
    Ok(file)
}

fn verify_directory(path: &Path, original: &fs::File) -> io::Result<()> {
    let current = open_directory(path)?;
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (original.metadata()?, current.metadata()?);
        a.dev() == b.dev() && a.ino() == b.ino()
    };
    #[cfg(windows)]
    let same = platform::same_history_file(original, &current)?;
    if !same {
        return Err(invalid("directory changed"));
    }
    Ok(())
}

#[test]
fn files_module_detects_replaced_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("child");
    fs::create_dir(&path).unwrap();
    let original = open_directory(&path).unwrap();
    verify_directory(&path, &original).unwrap();
    fs::rename(&path, dir.path().join("moved")).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(verify_directory(&path, &original).is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<Vec<u8>> {
        words.iter().map(|word| word.as_bytes().to_vec()).collect()
    }

    #[test]
    fn modes_accept_octal_and_reject_invalid_values() {
        for (input, expected) in [("0", 0), ("17", 0o17), ("0754", 0o754), ("7777", 0o7777)] {
            assert_eq!(octal(input.as_bytes()).unwrap(), expected);
        }
        for input in ["", "8", "128", "10000", "-1", " 7", "777777777777777777777"] {
            assert_eq!(
                octal(input.as_bytes()).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert!(octal(&[0xff]).is_err());
    }

    #[test]
    fn builtin_validates_arguments_and_handles_empty_force_remove() {
        let dir = tempfile::tempdir().unwrap();
        let mut state =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let fds = Descriptors::new();
        for (name, words) in [
            ("zf_mkdir", vec![]),
            ("zf_mkdir", vec!["-x", "a"]),
            ("zf_mkdir", vec!["-m"]),
            ("zf_mkdir", vec!["-m8", "a"]),
            ("zf_mkdir", vec![""]),
            ("zf_mkdir", vec!["bad\0name"]),
            ("zf_mv", vec!["one"]),
            ("zf_ln", vec!["one"]),
            ("zf_sync", vec!["extra"]),
        ] {
            assert!(
                state
                    .shell
                    .files_builtin(name, &args(&words), &fds)
                    .is_err(),
                "{name} {words:?}"
            );
        }
        assert_eq!(
            state
                .shell
                .files_builtin("zf_rm", &args(&["-f"]), &fds)
                .unwrap(),
            0
        );
    }

    #[test]
    fn builtin_creates_moves_links_and_removes_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut state =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let fds = Descriptors::new();
        let mut run =
            |name, words: &[&str]| state.shell.files_builtin(name, &args(words), &fds).unwrap();
        assert_eq!(run("zf_mkdir", &["-p", "nested/child"]), 0);
        assert_eq!(run("zf_mkdir", &["-p", "nested/child"]), 0);
        fs::write(dir.path().join("first"), b"contents").unwrap();
        assert_eq!(run("zf_ln", &["first", "second"]), 0);
        assert_eq!(fs::read(dir.path().join("second")).unwrap(), b"contents");
        assert_eq!(run("zf_mv", &["second", "nested/child"]), 0);
        assert_eq!(
            fs::read(dir.path().join("nested/child/second")).unwrap(),
            b"contents"
        );
        assert_eq!(run("zf_rm", &["-r", "nested"]), 0);
        assert!(!dir.path().join("nested").exists());
        assert_eq!(run("zf_rm", &["-f", "missing"]), 0);
        assert_eq!(run("zf_rm", &["first"]), 0);
    }

    /// As rename(2) on Linux, where the folder decides. `compdump` ends so.
    #[cfg(windows)]
    #[test]
    fn mv_replaces_a_read_only_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut state =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let fds = Descriptors::new();
        let mut run =
            |name, words: &[&str]| state.shell.files_builtin(name, &args(words), &fds).unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        let read_only = |path: &Path| {
            let mut rights = fs::metadata(path).unwrap().permissions();
            rights.set_readonly(true);
            fs::set_permissions(path, rights).unwrap();
        };
        fs::write(&old, "old").unwrap();
        fs::write(&new, "new").unwrap();
        read_only(&old);
        assert_eq!(run("zf_mv", &["-f", "--", "new", "old"]), 0);
        assert_eq!(fs::read(&old).unwrap(), b"new");
        assert!(!new.exists());
        // A file that another program does not share stays as it was.
        fs::write(&new, "newer").unwrap();
        read_only(&old);
        let held = fs::File::options().read(true).share_mode(1).open(&old);
        assert_eq!(run("zf_mv", &["-f", "new", "old"]), 1);
        drop(held);
        assert_eq!(fs::read(&old).unwrap(), b"new");
        assert!(fs::metadata(&old).unwrap().permissions().readonly());
        assert_eq!(fs::read(&new).unwrap(), b"newer");
    }
}
