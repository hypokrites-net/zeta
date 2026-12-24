//! Files as the shell sees them. Redirections live in its own table, so a name
//! such as /dev/fd/3 or /dev/stdin means an entry of that table and must not
//! reach the system, which knows the descriptors of the process only. And
//! relative names start in the directory the shell is in, even after another
//! program renamed or removed it.
use super::*;
use platform::FileOpen;
use std::{ffi::OsStr, fs::File, path::Path};

/// The descriptor that /dev/stdin, /dev/stdout or /dev/stderr stands for.
pub(crate) fn standard_descriptor(path: &[u8]) -> Option<i32> {
    match path {
        b"/dev/stdin" => Some(0),
        b"/dev/stdout" => Some(1),
        b"/dev/stderr" => Some(2),
        _ => None,
    }
}

/// The descriptor that a name stands for by its spelling.
pub(crate) fn descriptor_number(path: &[u8]) -> Option<i32> {
    let folded;
    let path = if path.windows(2).any(|w| w == b"//") || path.windows(3).any(|w| w == b"/./") {
        let mut whole = Vec::new();
        for part in path.split(|&b| b == b'/') {
            if !matches!(part, b"" | b".") {
                whole.push(b'/');
                whole.extend_from_slice(part);
            }
        }
        folded = whole;
        &folded
    } else {
        path
    };
    standard_descriptor(path).or_else(|| {
        let own = path.strip_prefix(b"/proc/").and_then(|rest| {
            let end = rest.iter().position(|&b| b == b'/')?;
            let process = std::str::from_utf8(&rest[..end]).ok()?;
            (process == "self" || process.parse() == Ok(std::process::id()))
                .then(|| rest[end..].strip_prefix(b"/fd/"))
                .flatten()
        });
        let number = path.strip_prefix(b"/dev/fd/").or(own)?;
        // A number that no table can have is still no file.
        let digits = !number.is_empty() && number.iter().all(u8::is_ascii_digit);
        digits.then(|| std::str::from_utf8(number).ok()?.parse().ok())?
    })
}

impl Runtime {
    /// Keep hold of the directory the shell starts in: the one of its process,
    /// which may have no name any more.
    pub(crate) fn stand_here(&mut self) {
        #[cfg(unix)]
        {
            self.cwd_anchor = platform::DirectoryAnchor::open(Path::new(".")).map(Arc::new);
        }
    }

    /// `name` as a path that the system can open, for what takes no file.
    pub(crate) fn system_path(&self, name: &OsStr, fds: &Descriptors) -> io::Result<PathBuf> {
        #[cfg(unix)]
        if let Some(file) = self.named_descriptor(name, fds) {
            let file = file.ok_or(io::ErrorKind::NotFound)?;
            return Ok(platform::descriptor_path(file));
        }
        let _ = fds;
        Ok(self.locate(name))
    }

    /// Where relative names start: the working directory, by another path if
    /// the one it was entered by no longer leads there.
    pub(crate) fn place(&self) -> std::borrow::Cow<'_, Path> {
        #[cfg(target_os = "linux")]
        if let Some(anchor) = &self.cwd_anchor
            && let Some(path) = anchor.moved_from(&self.cwd)
        {
            return path.into();
        }
        self.cwd.as_path().into()
    }

    pub(crate) fn locate(&self, name: impl AsRef<Path>) -> PathBuf {
        let name = name.as_ref();
        if name.is_absolute() {
            return name.to_owned();
        }
        self.place().join(name)
    }

    /// What the table has for a number: a file, or None if it is closed.
    /// Process substitution owns some numbers until the command ends.
    pub(crate) fn descriptor<'a>(&'a self, fd: i32, fds: &'a Descriptors) -> Option<&'a File> {
        match fds.get(&fd) {
            Some(entry) => entry.as_deref(),
            #[cfg(unix)]
            None => {
                use std::os::fd::AsRawFd;
                self.substitution_pipes
                    .iter()
                    .find(|file| file.as_raw_fd() == fd)
                    .map(Arc::as_ref)
            }
            #[cfg(windows)]
            None => None,
        }
    }

    /// The entry of the table that a file name leads to, which is None if the
    /// descriptor is closed. None for the name of anything else.
    pub(crate) fn named_descriptor<'a>(
        &'a self,
        name: &OsStr,
        fds: &'a Descriptors,
    ) -> Option<Option<&'a File>> {
        if let Some(fd) = descriptor_number(name.as_encoded_bytes()) {
            return Some(self.descriptor(fd, fds));
        }
        // A link such as a log file that leads to /dev/stdout.
        #[cfg(unix)]
        {
            const MOST_LINKS: usize = 40;
            let mut path = self.locate(name);
            for _ in 0..MOST_LINKS {
                if let Some(fd) = descriptor_number(path.as_os_str().as_encoded_bytes()) {
                    return Some(self.descriptor(fd, fds));
                }
                let target = path.read_link().ok()?;
                path = path.parent()?.join(target);
            }
        }
        None
    }

    /// Whether `name`, which is at `path` unless it names a descriptor, is a
    /// directory.
    pub(crate) fn is_directory(&self, name: &OsStr, path: &Path, fds: &Descriptors) -> bool {
        match self.named_descriptor(name, fds) {
            None => path.is_dir(),
            Some(file) => file.is_some_and(platform::is_open_directory),
        }
    }

    /// Open the file `name`, which is at `path` unless it names a descriptor.
    pub(crate) fn open_file(
        &self,
        name: &OsStr,
        path: &Path,
        opts: &FileOpen,
        fds: &Descriptors,
    ) -> io::Result<File> {
        match self.named_descriptor(name, fds) {
            None => opts.open(path, &self.environment),
            Some(None) => Err(io::ErrorKind::NotFound.into()),
            Some(Some(file)) => platform::reopen(file, opts, &self.environment, 0),
        }
    }

    pub(crate) fn open_to_read(
        &self,
        name: &OsStr,
        path: &Path,
        fds: &Descriptors,
    ) -> io::Result<File> {
        let opts = FileOpen {
            read: true,
            ..FileOpen::default()
        };
        self.open_file(name, path, &opts, fds)
    }
}

/// The directory this process starts in. One that was removed has no name,
/// and the shell still starts there.
pub(crate) fn start_directory() -> PathBuf {
    env::current_dir().unwrap_or_else(|_| {
        env::var_os("PWD")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| ".".into())
    })
}
