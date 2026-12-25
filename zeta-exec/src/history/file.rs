// Follows readhistline/readhistfile/savehistfile in zsh Src/hist.c (see THIRD-PARTY-NOTICES.md).
use super::{
    Entry, History, Keep, Origin, comparable, now,
    ring::{Repeated, Ring},
};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteMode {
    Replace,
    Append,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WritePolicy {
    Export,      // Plain fc -W / -A
    Incremental, // fc -WI / -AI
    Event,       // INC_APPEND_HISTORY, INC_APPEND_HISTORY_TIME or SHARE_HISTORY
    Session,     // Shell exit or history stack pop
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Record {
    start: u64,
    elapsed: u64,
    command: Vec<u8>,
}
#[derive(Clone)]
pub(super) enum Cursor {
    File { count: usize, last: Option<Record> },
    Search(super::expand::Search),
}

// Bound both long commands and the per-record overhead of many tiny ones.
const MAX_HISTORY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_HISTORY_RECORDS: usize = 1_000_000;

/// The records of a history file.
#[derive(Default)]
struct Loaded {
    records: Vec<Record>,
    /// The file is over a limit: these are its newest records.
    cut: bool,
}

/// Where the first record begins that is whole in the tail of a file.
fn first_record(tail: &[u8]) -> usize {
    let ends = |i: &usize| tail[*i] == b'\n' && *i > 0 && tail[*i - 1] != b'\\';
    (0..tail.len()).find(ends).map_or(tail.len(), |i| i + 1)
}

fn decode(mut source: impl Read + Seek, max_bytes: u64, max_records: usize) -> io::Result<Loaded> {
    let size = source.seek(SeekFrom::End(0))?;
    let mut cut = size > max_bytes;
    source.seek(SeekFrom::Start(size.saturating_sub(max_bytes)))?;
    let mut data = Vec::new();
    source.take(max_bytes).read_to_end(&mut data)?;
    if cut {
        data.drain(..first_record(&data));
    }
    let mut records = std::collections::VecDeque::new();
    let mut pending = vec![];
    for physical in data.split_inclusive(|&b| b == b'\n') {
        let line = physical.strip_suffix(b"\n").unwrap_or(physical);
        if physical.ends_with(b"\n")
            && let Some(prefix) = line.strip_suffix(b"\\")
        {
            pending.extend_from_slice(prefix);
            pending.push(b'\n');
            continue;
        }
        pending.extend_from_slice(line);
        if physical.ends_with(b"\n")
            && pending.ends_with(b" ")
            && pending.iter().rev().find(|&&b| b != b' ') == Some(&b'\\')
        {
            pending.pop();
        }
        let header = pending.strip_prefix(b":").and_then(|s| {
            let semi = s.iter().position(|&b| b == b';')?;
            let (start, elapsed) = std::str::from_utf8(&s[..semi])
                .ok()?
                .trim()
                .split_once(':')?;
            let start = start.parse::<u64>().ok()?;
            let time = elapsed.parse::<u64>().ok()?;
            // Older extended files stored the finish timestamp in this field.
            let elapsed = time.checked_sub(start).unwrap_or(time);
            Some((start, elapsed, &s[semi + 1..]))
        });
        let (start, elapsed, text) = header.unwrap_or_else(|| {
            (
                0,
                0,
                if pending.starts_with(b"\\:") {
                    &pending[1..]
                } else {
                    &pending
                },
            )
        });
        if records.len() >= max_records {
            records.pop_front();
            cut = true;
        }
        let mut command = Vec::with_capacity(text.len());
        let mut bytes = text.iter().copied();
        while let Some(b) = bytes.next() {
            command.push(if b == 0x83 {
                bytes.next().map_or(b, |c| c ^ 32)
            } else {
                b
            });
        }
        records.push_back(Record {
            start,
            elapsed,
            command,
        });
        pending.clear();
    }
    Ok(Loaded {
        records: records.into(),
        cut,
    })
}

fn encode(out: &mut impl Write, r: &Record, extended: bool) -> io::Result<()> {
    if extended {
        write!(out, ": {}:{};", r.start, r.elapsed)?;
    } else if r.command.starts_with(b":") {
        out.write_all(b"\\")?;
    }
    for &b in &r.command {
        match b {
            b'\n' => out.write_all(b"\\\n")?,
            0 | 0x83..=0xa2 => out.write_all(&[0x83, b ^ 32])?,
            _ => out.write_all(&[b])?,
        }
    }
    if r.command.iter().rev().find(|&&b| b != b' ') == Some(&b'\\') {
        out.write_all(b" ")?;
    }
    out.write_all(b"\n")
}

// The sidecar survives replacement. Lock an existing history file too, so
// hard links with different sidecar names cannot append concurrently.
struct HistoryLock {
    path: PathBuf,
    file: Option<File>,
    marker: PathBuf,
    marker_file: Option<File>,
    /// HIST_FCNTL_LOCK: the descriptor that holds the system's lock.
    _system: Option<File>,
    _guard: Option<File>,
}

/// What a history file is locked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    /// Put a new file in its place.
    Replace,
    /// Write into the file itself.
    Update,
}

#[cfg(unix)]
fn same_history_file(a: &File, b: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (a.metadata()?, b.metadata()?);
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}

fn open_regular(path: &Path, write: bool, create: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(write)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|e| {
        // Linux refuses a writable open of a directory with EISDIR before
        // the metadata check below can run; report it the same way.
        if e.kind() == io::ErrorKind::IsADirectory {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "history requires a regular file",
            )
        } else {
            e
        }
    })?;
    let meta = file.metadata()?;
    if !meta.is_file() || crate::fpath::linked(&meta) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "history requires a regular file",
        ));
    }
    Ok(file)
}

impl HistoryLock {
    fn owns_marker(&self) -> bool {
        self.marker_file.as_ref().is_some_and(|held| {
            open_regular(&self.marker, false, false)
                .and_then(|f| same_history_file(held, &f))
                .unwrap_or(false)
        })
    }
    fn validate(&self) -> io::Result<()> {
        if self.marker_file.is_none() || self.owns_marker() {
            match (self.file.as_ref(), open_regular(&self.path, false, false)) {
                (Some(old), Ok(new)) if same_history_file(old, &new)? => return Ok(()),
                (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                _ => {}
            }
        }
        Err(io::Error::other("history destination or lock changed"))
    }

    fn publish(&mut self, file: tempfile::NamedTempFile) -> io::Result<()> {
        self.validate()?;
        if self.file.is_some() {
            // MoveFileEx cannot replace an open destination. Retain the
            // sidecar lock and marker until the rename has completed.
            #[cfg(windows)]
            drop(self.file.take());
            file.persist(&self.path)?;
        } else {
            file.persist_noclobber(&self.path)?;
        }
        Ok(())
    }
}

impl Drop for HistoryLock {
    fn drop(&mut self) {
        if self.owns_marker() {
            let _ = fs::remove_file(&self.marker);
        }
    }
}

fn pause(deadline: Instant) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    std::thread::sleep(remaining.min(Duration::from_millis(10)));
    Ok(())
}

fn acquire(file: &File, deadline: Instant) -> io::Result<()> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) => pause(deadline)?,
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

fn destination(path: &Path) -> io::Result<PathBuf> {
    match fs::canonicalize(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(fs::canonicalize(parent)?.join(path.file_name().ok_or(e)?))
        }
        other => other,
    }
}

const STALE_LOCK: Duration = Duration::from_secs(10);

/// Whether a marker is stale. Waiting does not help against one from the
/// future, as a changed clock leaves it (Src/hist.c, checklocktime).
fn stale_marker(marker: &Path) -> io::Result<bool> {
    let Ok(time) = fs::symlink_metadata(marker).and_then(|m| m.modified()) else {
        return Ok(false);
    };
    match std::time::SystemTime::now().duration_since(time) {
        Ok(age) => Ok(age > STALE_LOCK),
        Err(ahead) if ahead.duration() > STALE_LOCK => Err(io::ErrorKind::AlreadyExists.into()),
        Err(_) => Ok(false),
    }
}

#[cfg(test)]
fn lock(path: &Path, append: bool) -> io::Result<HistoryLock> {
    lock_until(path, append, Instant::now() + Duration::from_secs(12))
}
#[cfg(test)]
fn lock_until(path: &Path, append: bool, deadline: Instant) -> io::Result<HistoryLock> {
    let access = if append {
        Access::Update
    } else {
        Access::Replace
    };
    lock_as(path, access, deadline, false)
}

/// The file beside the history that zeta's own shells lock. Reading does not
/// make one. A file that cannot be opened, as one that a root shell left,
/// gives no lock: the marker and the system's lock are there still.
fn open_guard(name: &Path, access: Access) -> io::Result<Option<File>> {
    use io::ErrorKind::{NotFound, PermissionDenied};
    if access != Access::Read {
        match open_regular(name, true, true) {
            Err(e) if e.kind() == PermissionDenied => {}
            file => return file.map(Some),
        }
    }
    match open_regular(name, false, false) {
        Err(e) if matches!(e.kind(), NotFound | PermissionDenied) => Ok(None),
        file => file.map(Some),
    }
}

/// Another user's history is never written, so its lock files are not made.
#[cfg(unix)]
fn check_owner(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    match fs::metadata(path) {
        Ok(m) if m.is_file() && m.uid() != crate::platform::identity("EUID") => {
            Err(io::ErrorKind::PermissionDenied.into())
        }
        _ => Ok(()),
    }
}

/// Take the system's lock on the history file itself (Src/hist.c,
/// flockhistfile). A missing file counts as locked.
#[cfg(target_os = "linux")]
fn system_lock(path: &Path, deadline: Instant) -> io::Result<Option<File>> {
    let file = match open_regular(path, true, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    while !crate::platform::lock_whole_file(&file)? {
        pause(deadline)?;
    }
    Ok(Some(file))
}
/// Hosts without fcntl locks keep the lock file.
#[cfg(not(target_os = "linux"))]
fn system_lock(_: &Path, _: Instant) -> io::Result<Option<File>> {
    Ok(None)
}

fn lock_as(path: &Path, access: Access, deadline: Instant, fcntl: bool) -> io::Result<HistoryLock> {
    let fcntl = fcntl && cfg!(target_os = "linux");
    let path = destination(path)?;
    #[cfg(unix)]
    if access != Access::Read {
        check_owner(&path)?;
    }
    let mut guard_name = path.as_os_str().to_owned();
    guard_name.push(".zeta-lock");
    let guard = open_guard(Path::new(&guard_name), access)?;
    if let Some(guard) = &guard {
        acquire(guard, deadline)?;
    }
    let mut marker = path.as_os_str().to_owned();
    marker.push(".LOCK");
    let marker = PathBuf::from(marker);
    let system = if fcntl {
        system_lock(&path, deadline)?
    } else {
        None
    };
    let marker_file = loop {
        if fcntl {
            break None;
        }
        match File::create_new(&marker) {
            Ok(file) => break Some(file),
            // Like zsh's lockhistfile, a marker untouched for more than ten
            // seconds is stale and is removed; a fresher one is waited on.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if stale_marker(&marker)? {
                    match fs::remove_file(&marker) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                        _ => continue,
                    }
                }
                pause(deadline)?
            }
            Err(e) => return Err(e),
        }
    };
    let mut held = HistoryLock {
        path,
        file: None,
        marker,
        marker_file,
        _system: system,
        _guard: guard,
    };
    if let Some(marker) = &mut held.marker_file {
        // Nothing reads the number, and a full disk has no room for it.
        let _ = writeln!(marker, "{}", std::process::id());
    }
    match open_regular(&held.path, access == Access::Update, false) {
        Ok(file) => {
            acquire(&file, deadline)?;
            held.file = Some(file);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    held.validate()?;
    Ok(held)
}
#[cfg(unix)]
fn private_history(file: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != crate::platform::identity("EUID") {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(meta.mode() & 0o077 == 0)
}
#[cfg(windows)]
use crate::platform::{private_history, same_history_file};

fn private_temp(
    parent: &Path,
    mode_from: Option<&fs::Metadata>,
) -> io::Result<tempfile::NamedTempFile> {
    #[cfg(unix)]
    let temp = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        if mode_from.is_some_and(|m| m.uid() != crate::platform::identity("EUID")) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mode = mode_from.map_or(0o600, |m| m.mode() & 0o600);
        crate::temp::create(parent, || {
            tempfile::Builder::new().make_in(parent, |path| {
                File::options()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(path)
            })
        })?
    };
    #[cfg(windows)]
    let temp = {
        let _ = mode_from;
        crate::temp::create(parent, || {
            tempfile::Builder::new().make_in(parent, crate::platform::create_private_history)
        })?
    };
    check_private(temp.as_file())?;
    Ok(temp)
}

/// Check a file that was just made private. A Unix file system without modes
/// (a Windows drive under WSL, exFAT, SMB) shows the same mode for every
/// file: there the owner is all there is to check.
fn check_private(file: &File) -> io::Result<()> {
    if private_history(file)? || cfg!(unix) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn load(file: Option<&File>) -> io::Result<Loaded> {
    match file {
        Some(file) => decode(file, MAX_HISTORY_BYTES, MAX_HISTORY_RECORDS),
        None => Ok(Loaded::default()),
    }
}

// On Windows an append-only handle cannot truncate. The exclusive lock lets
// us seek and write through the same validated read/write handle throughout.
fn append_data(
    mut file: &File,
    data: &[u8],
    sync: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    let original = file.seek(SeekFrom::End(0))?;
    if let Err(e) = file.write_all(data).and_then(|()| sync(file)) {
        file.set_len(original)?;
        return Err(e);
    }
    Ok(())
}

/// Whether the path names neither a file nor a folder.
fn device(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(meta) => !meta.is_file() && !meta.is_dir(),
        // Windows opens NUL and the like but has no such answer about them.
        Err(e) => cfg!(windows) && e.raw_os_error() == Some(1),
    }
}

impl History {
    fn import(&mut self, path: &Path, records: &[Record], incremental: bool, foreign: bool) {
        // A sharing shell's lines go on where the last reading ended. `fc -RI`
        // reads the whole file for events that are not in the list.
        let first = if foreign {
            self.tails
                .get(path)
                .and_then(|cursor| {
                    let Cursor::File {
                        count,
                        last: Some(last),
                    } = cursor
                    else {
                        return None;
                    };
                    if count.checked_sub(1).and_then(|i| records.get(i)) == Some(last) {
                        Some(*count)
                    } else {
                        records.iter().rposition(|r| r == last).map(|i| i + 1)
                    }
                })
                .unwrap_or(0)
        } else {
            0
        };
        let new = &records[first..];
        if !new.is_empty() {
            self.discard_temporary();
            let repeated = match (foreign, incremental) {
                (true, _) => Repeated::DropAfterItself,
                (false, true) => Repeated::Drop,
                (false, false) => Repeated::Keep,
            };
            let time = now();
            let old = std::mem::take(std::sync::Arc::make_mut(&mut self.entries));
            let mut ring = Ring::new(old, self.number, &self.settings, self.single);
            for r in new {
                ring.add(&r.command, repeated, |number| Entry {
                    number,
                    start: if r.start == 0 { time } else { r.start },
                    elapsed: r.elapsed,
                    injected_words: None,
                    command: r.command.clone(),
                    imported: true,
                    foreign,
                    written: true,
                    temporary: false,
                    unsaved: false,
                });
            }
            let before = self.number;
            self.number = ring.number;
            self.entries = ring.finish().into();
            // Fast imports from a sharing peer always split at blanks.
            if self.settings.lex_words && !foreign {
                for e in std::sync::Arc::make_mut(&mut self.entries) {
                    if e.number > before {
                        e.injected_words = Some(super::words(&e.command));
                    }
                }
            }
            self.resize();
        }
        self.remember(path, records);
    }
    fn remember(&mut self, path: &Path, records: &[Record]) {
        self.tails.insert(
            path.into(),
            Cursor::File {
                count: records.len(),
                last: records.last().cloned(),
            },
        );
    }
    /// Read a history file, without a lock when it cannot be locked: then the
    /// value is the reason (Src/hist.c, readhistfile). Of an oversized file
    /// the newest records are read.
    pub fn read_file(&mut self, path: &Path, incremental: bool) -> io::Result<Option<io::Error>> {
        let result = self.read_records(path, incremental);
        if result.is_err() {
            self.unread.insert(path.into());
        } else {
            self.unread.remove(path);
        }
        result
    }
    fn read_records(&mut self, path: &Path, incremental: bool) -> io::Result<Option<io::Error>> {
        if device(path) {
            return Ok(None);
        }
        match fs::metadata(path) {
            Ok(meta) if !meta.is_file() || meta.len() == 0 => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            _ => {}
        }
        match self.lock(path, Access::Read) {
            Ok(held) => {
                let loaded = load(held.file.as_ref())?;
                self.import(&held.path, &loaded.records, incremental, false);
                Ok(None)
            }
            Err(reason) => {
                let path = destination(path)?;
                let loaded = load(Some(&open_regular(&path, false, false)?))?;
                self.import(&path, &loaded.records, incremental, false);
                Ok(Some(reason))
            }
        }
    }
    pub fn write_file(
        &mut self,
        path: &Path,
        mode: WriteMode,
        incremental: bool,
    ) -> io::Result<()> {
        let policy = if incremental {
            WritePolicy::Incremental
        } else {
            WritePolicy::Export
        };
        self.write_history(path, mode, policy)
    }
    fn write_history(
        &mut self,
        path: &Path,
        mode: WriteMode,
        policy: WritePolicy,
    ) -> io::Result<()> {
        if self.settings.save == 0 || self.entries.is_empty() {
            return Ok(());
        }
        let append = mode == WriteMode::Append;
        if !append && self.unread.contains(path) {
            return Err(io::Error::other(
                "not replaced, as it could not be read before",
            ));
        }
        let access = if append || self.rewrite_in_place {
            Access::Update
        } else {
            Access::Replace
        };
        let held = self.lock(path, access)?;
        let mut loaded = if append {
            load(held.file.as_ref())?
        } else {
            Loaded::default()
        };
        self.write_locked(held, &mut loaded, policy, append)
    }
    fn write_locked(
        &mut self,
        mut held: HistoryLock,
        Loaded { records, cut }: &mut Loaded,
        policy: WritePolicy,
        append: bool,
    ) -> io::Result<()> {
        // zsh rewrites through a SAVEHIST-sized list after a skip-old write.
        // Per-command appends defer that rewrite until the file is over the margin.
        let save = self.settings.save;
        let (incremental, compact) = match policy {
            WritePolicy::Export => (false, false),
            WritePolicy::Incremental => (true, true),
            WritePolicy::Event => (true, records.len() > save.saturating_add(save / 5)),
            WritePolicy::Session => (append, append),
        };
        let mut prior = records.len();
        // SAVEHIST allows more events than were read of an oversized file. A
        // new file would lose the others: only add to the old one.
        let partial = *cut && prior < save;
        let compact = compact && !partial;
        // Sharing forces timestamps on fast appends only. A compacting
        // rewrite exports the retained list using EXTENDED_HISTORY.
        let extended = self.settings.extended
            || (self.settings.share && !compact && policy == WritePolicy::Event);
        let by_options = matches!(policy, WritePolicy::Event | WritePolicy::Session);
        let repeated = if incremental && by_options {
            self.repeated_unsaved()
        } else {
            HashSet::new()
        };
        for e in self.entries.iter() {
            // A new file gets the whole list, also what the hook zshaddhistory
            // keeps out of the file (Src/hist.c, savehistfile).
            let skip = incremental && (e.written || e.unsaved || repeated.contains(&e.number));
            if !e.temporary && !skip {
                records.push(Record {
                    start: e.start,
                    elapsed: e.elapsed,
                    command: e.command.clone(),
                });
            }
        }
        if policy == WritePolicy::Event && prior == records.len() {
            return Ok(());
        }
        // A session replacement filters duplicates even without a second pass.
        let original_prior = prior;
        if self.save_no_dups && !partial && (compact || policy == WritePolicy::Session) {
            let mut seen = std::collections::HashSet::new();
            let mut index = records.len();
            records.reverse();
            records.retain(|r| {
                index -= 1;
                let unique = seen.insert(r.command.clone());
                if !unique && index < original_prior {
                    prior -= 1;
                }
                unique
            });
            records.reverse();
        }
        let keep = if compact {
            records.len().saturating_sub(save)
        } else {
            0
        };
        // Exit can compact an already appended file with no unwritten events.
        let reformat = compact && records[..prior].iter().any(|r| (r.start != 0) != extended);
        let append_only = append && !reformat && prior == original_prior && keep == 0;
        if append_only && records.len() == prior {
            return Ok(());
        }
        let target = &held.path;
        let rewrite = |file: &File| -> io::Result<()> {
            let mut out = io::BufWriter::new(file);
            for (i, r) in records.iter().enumerate().skip(keep) {
                encode(
                    &mut out,
                    r,
                    if !compact && i < prior {
                        r.start != 0
                    } else {
                        extended
                    },
                )?;
            }
            out.flush()?;
            file.sync_all()
        };
        if append_only
            && let Some(mut file) = held.file.as_ref()
            && private_history(file)?
        {
            let mut data = Vec::new();
            if file.metadata()?.len() > 0 {
                file.seek(SeekFrom::End(-1))?;
                let mut last = [0];
                file.read_exact(&mut last)?;
                if last[0] != b'\n' {
                    if records[..prior].last().is_some_and(|r| {
                        r.command.iter().rev().find(|&&b| b != b' ') == Some(&b'\\')
                    }) {
                        data.push(b' ');
                    }
                    data.push(b'\n');
                }
            }
            for r in &records[prior..] {
                encode(&mut data, r, extended)?;
            }
            held.validate()?;
            append_data(file, &data, File::sync_data)?;
        } else if partial {
            return Err(io::ErrorKind::FileTooLarge.into());
        } else if self.rewrite_in_place
            && let Some(mut file) = held.file.as_ref()
            && private_history(file)?
        {
            held.validate()?;
            file.rewind()?;
            file.set_len(0)?;
            rewrite(file)?;
        } else {
            let metadata = held.file.as_ref().map(File::metadata).transpose()?;
            let parent = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            #[cfg(windows)]
            if metadata.is_some() {
                crate::platform::check_history_replacement(target)?;
            }
            let file = private_temp(parent, metadata.as_ref())?;
            rewrite(file.as_file())?;
            held.publish(file)?;
        }
        for e in std::sync::Arc::make_mut(&mut self.entries) {
            // The same line can come again, and be one to save.
            if incremental && !e.temporary && !e.unsaved {
                e.written = true;
            }
        }
        // Plain records have no timestamp on disk.
        if !extended {
            let first = if compact { keep } else { prior };
            for r in &mut records[first..] {
                r.start = 0;
                r.elapsed = 0;
            }
        }
        self.remember(&held.path, &records[keep..]);
        Ok(())
    }
    /// With HIST_SAVE_NO_DUPS an event that a newer one repeats is not written,
    /// even if the newer one stays out of the file itself.
    fn repeated_unsaved(&self) -> HashSet<usize> {
        let mut numbers = HashSet::new();
        if self.save_no_dups && self.entries.iter().any(|e| e.unsaved) {
            let mut newer = HashSet::new();
            for e in self.entries.iter().rev() {
                let text = comparable(&e.command);
                if e.unsaved {
                    newer.insert(text);
                } else if newer.contains(&text) {
                    numbers.insert(e.number);
                }
            }
        }
        numbers
    }
    /// Import shared events and append a new interactive event under one file lock.
    pub fn accept(&mut self, command: &[u8], start: u64) -> io::Result<Option<usize>> {
        self.accept_as(command, start, Origin::Typed, Keep::Saved)
    }
    pub(crate) fn accept_as(
        &mut self,
        command: &[u8],
        start: u64,
        origin: Origin,
        keep: Keep,
    ) -> io::Result<Option<usize>> {
        let Some(path) = self
            .kept_file()
            .filter(|_| self.settings.share || self.settings.incremental)
        else {
            return Ok(self.record_as(command, start, origin, keep));
        };
        let access = if self.settings.save > 0 {
            Access::Update
        } else {
            Access::Read
        };
        let held = self.lock(&path, access)?;
        let mut loaded = load(held.file.as_ref())?;
        let mut staged = self.clone();
        staged.follow_option();
        if staged.settings.share {
            staged.import(&held.path, &loaded.records, true, true);
        }
        let number = staged.record_as(command, start, origin, keep);
        if staged.settings.save > 0 {
            staged.write_locked(held, &mut loaded, WritePolicy::Event, true)?;
        }
        *self = staged;
        Ok(number)
    }
    /// HISTFILE, unless it is a device such as /dev/null, which keeps nothing.
    fn kept_file(&self) -> Option<PathBuf> {
        self.settings.file.clone().filter(|path| !device(path))
    }
    fn lock(&self, path: &Path, access: Access) -> io::Result<HistoryLock> {
        let deadline = Instant::now() + Duration::from_secs(12);
        lock_as(path, access, deadline, self.fcntl_lock)
    }
    pub(crate) fn append_finished(&mut self) -> io::Result<()> {
        if let Some(path) = self.kept_file()
            && self
                .entries
                .iter()
                .any(|e| !e.written && !e.temporary && !e.unsaved)
        {
            self.write_history(&path, WriteMode::Append, WritePolicy::Event)?;
        }
        Ok(())
    }
    pub fn save(&mut self) -> io::Result<()> {
        if let Some(path) = self.kept_file() {
            let append = self.settings.append || self.settings.incremental || self.settings.share;
            self.write_history(
                &path,
                if append {
                    WriteMode::Append
                } else {
                    WriteMode::Replace
                },
                WritePolicy::Session,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_history_retries_denied_names() {
        let dir = tempfile::tempdir().unwrap();
        crate::temp::tests::check_denials(dir.path(), || {
            private_temp(dir.path(), None)
                .err()
                .map_or_else(String::new, |e| e.to_string())
        });
    }

    #[test]
    fn releasing_history_lock_preserves_another_marker() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("hist.LOCK");
        let held = lock(&dir.path().join("hist"), false).unwrap();
        fs::rename(&marker, dir.path().join("old")).unwrap();
        fs::write(&marker, b"peer").unwrap();
        drop(held);
        assert_eq!(fs::read(marker).unwrap(), b"peer");
    }

    #[test]
    fn history_lock_deadline_preserves_fresh_native_markers_and_busy_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let marker = dir.path().join("hist.LOCK");
        let sidecar = File::create_new(dir.path().join("hist.zeta-lock")).unwrap();
        sidecar.lock().unwrap();
        let blocked = || {
            assert!(matches!(lock_until(&path, false, Instant::now()),
                Err(e) if e.kind() == io::ErrorKind::TimedOut));
        };
        blocked();
        assert!(!marker.exists());
        drop(sidecar);
        fs::write(&marker, b"peer").unwrap();
        blocked();
        assert_eq!(fs::read(&marker).unwrap(), b"peer");
    }

    // W01history: fc -R removes a stale history lock file (zsh 55194).
    #[test]
    fn history_read_removes_stale_native_marker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let marker = dir.path().join("hist.LOCK");
        fs::write(&path, b"echo old\n").unwrap();
        File::create_new(&marker)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(946_684_800))
            .unwrap();
        let held = lock_until(&path, false, Instant::now() + Duration::from_secs(2)).unwrap();
        drop(held);
        assert!(!marker.exists() && !marker.is_symlink());
    }

    #[test]
    fn history_append_rollback_uses_original_handle_after_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let moved = dir.path().join("moved");
        fs::write(&path, b"old\n").unwrap();
        let held = lock(&path, true).unwrap();
        let err = append_data(held.file.as_ref().unwrap(), b"new\n", |_| {
            fs::rename(&path, &moved).unwrap();
            fs::write(&path, b"replacement\n").unwrap();
            Err(io::Error::other("sync failed"))
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "sync failed");
        drop(held);
        assert_eq!(fs::read(moved).unwrap(), b"old\n");
        assert_eq!(fs::read(path).unwrap(), b"replacement\n");
    }

    #[test]
    fn history_file_locks_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let alias = dir.path().join("alias");
        fs::write(&path, b"old\n").unwrap();
        fs::hard_link(&path, &alias).unwrap();
        let held = lock(&path, true).unwrap();
        assert!(matches!(lock_until(&alias, true, Instant::now()),
            Err(e) if e.kind() == io::ErrorKind::TimedOut));
        drop(held);
        lock_until(&alias, true, Instant::now()).unwrap();
    }

    #[test]
    fn history_refuses_changed_destination() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        fs::write(&path, b"old\n").unwrap();
        let held = lock(&path, false).unwrap();
        fs::rename(&path, dir.path().join("original")).unwrap();
        fs::write(&path, b"replacement\n").unwrap();
        let mut history = History::default();
        history.settings.save = 2;
        history.record(b"new", 1);
        assert!(
            history
                .write_locked(held, &mut Loaded::default(), WritePolicy::Export, false)
                .is_err()
        );
        assert_eq!(fs::read(path).unwrap(), b"replacement\n");
    }

    #[cfg(unix)]
    #[test]
    fn history_symlink_uses_target_lock_and_marker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let alias = dir.path().join("alias");
        fs::write(&path, b"old\n").unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        let _held = lock(&alias, true).unwrap();
        assert!(dir.path().join("hist.LOCK").exists());
        assert!(dir.path().join("hist.zeta-lock").exists());
        assert!(!dir.path().join("alias.LOCK").exists());
    }

    #[test]
    fn an_oversized_history_gives_its_newest_whole_records() {
        let commands = |text: &[u8], bytes, records| {
            let loaded = decode(io::Cursor::new(text), bytes, records).unwrap();
            let list: Vec<_> = loaded.records.into_iter().map(|r| r.command).collect();
            (list, loaded.cut)
        };
        let text = b"one\ntwo\nand\\\nthree\nfour\n";
        let all: Vec<&[u8]> = vec![b"one", b"two", b"and\nthree", b"four"];
        let of = |from: usize| all[from..].iter().map(|c| c.to_vec()).collect::<Vec<_>>();
        assert_eq!(commands(text, 24, 4), (of(0), false));
        assert_eq!(commands(text, 23, 4), (of(1), true));
        // The limit falls inside the event of two lines, which is left out.
        assert_eq!(commands(text, 12, 4), (of(3), true));
        assert_eq!(commands(text, 3, 4), (of(4), true));
        assert_eq!(commands(text, 24, 2), (of(2), true));
    }

    /// A history over the limit of records, and a session that read it.
    fn oversized(dir: &Path, save: usize) -> (PathBuf, u64, History) {
        let path = dir.join("hist");
        let mut text = b"oldest\n".to_vec();
        for n in 0..MAX_HISTORY_RECORDS {
            writeln!(text, "{n}").unwrap();
        }
        fs::write(&path, &text).unwrap();
        let mut history = session(&path, save, 5, false, false);
        assert!(history.read_file(&path, false).unwrap().is_none());
        let newest = (MAX_HISTORY_RECORDS - 1).to_string();
        assert_eq!(history.entries().len(), 5);
        assert_eq!(
            history.entries().last().unwrap().command,
            newest.into_bytes()
        );
        history.record(b"new", 1);
        (path, text.len() as u64, history)
    }

    #[test]
    fn an_oversized_history_is_read_and_cut_to_savehist() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _, mut history) = oversized(dir.path(), 3);
        history.save().unwrap();
        let kept = fs::read_to_string(&path).unwrap();
        assert_eq!(kept, "999998\n999999\nnew\n");
    }

    #[test]
    fn an_oversized_history_keeps_what_was_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let (path, size, mut history) = oversized(dir.path(), usize::MAX);
        // A file that takes no additions in place is left alone.
        if !private_history(&File::open(&path).unwrap()).unwrap() {
            assert!(history.save().is_err());
            assert_eq!(fs::metadata(&path).unwrap().len(), size);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
                history.save().unwrap();
                assert_eq!(fs::metadata(&path).unwrap().len(), size + 4);
            }
        }
        assert!(fs::read(&path).unwrap().starts_with(b"oldest\n0\n"));
    }

    #[test]
    fn reading_makes_no_lock_file_and_waits_for_none_from_the_future() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        fs::write(&path, b"old\n").unwrap();
        let mut history = session(&path, 5, 5, false, false);
        assert!(history.read_file(&path, false).unwrap().is_none());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        let marker = dir.path().join("hist.LOCK");
        File::create_new(&marker)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(86_400))
            .unwrap();
        let start = Instant::now();
        let mut history = session(&path, 5, 5, false, false);
        let reason = history.read_file(&path, false).unwrap().unwrap();
        assert_eq!(reason.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(history.entries()[0].command, b"old");
        history.record(b"new", 1);
        assert!(history.save().is_err());
        assert!(start.elapsed() < Duration::from_secs(8));
        assert_eq!(fs::read(&path).unwrap(), b"old\n");
        assert!(marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_history_in_a_closed_folder_is_read_without_a_lock() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        fs::write(&path, b"old\n").unwrap();
        let mode = |bits| {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(bits)).unwrap();
        };
        mode(0o500);
        let mut history = session(&path, 5, 5, false, false);
        let reason = history.read_file(&path, false);
        mode(0o700);
        let reason = reason.unwrap().unwrap();
        assert_eq!(reason.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(history.entries()[0].command, b"old");
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_file_that_cannot_be_opened_does_not_stop_reading_or_saving() {
        use std::os::unix::fs::PermissionsExt;
        for bits in [0o400, 0o000] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("hist");
            fs::write(&path, b"old\n").unwrap();
            let guard = dir.path().join("hist.zeta-lock");
            fs::write(&guard, b"").unwrap();
            fs::set_permissions(&guard, fs::Permissions::from_mode(bits)).unwrap();
            let mut history = session(&path, 5, 5, false, false);
            assert!(history.read_file(&path, false).unwrap().is_none());
            history.record(b"new", 1);
            history.save().unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"old\nnew\n");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_new_history_is_kept_where_the_file_system_has_no_modes() {
        use std::os::unix::fs::PermissionsExt;
        // Such a file system shows every file with the mode of the mount.
        let file = crate::tests::tempfile().unwrap();
        file.set_permissions(fs::Permissions::from_mode(0o777))
            .unwrap();
        assert!(!private_history(&file).unwrap());
        check_private(&file).unwrap();
        // The owner still counts.
        assert!(check_private(&File::open("/dev/null").unwrap()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_device_keeps_no_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("null");
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        for incremental in [false, true] {
            let mut history = session(&path, 5, 5, false, incremental);
            history.accept(b"one", 1).unwrap();
            history.save().unwrap();
            assert_eq!(history.entries().len(), 1);
        }
    }

    #[test]
    fn a_history_that_could_not_be_read_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        fs::write(&path, b"old\n").unwrap();
        let mut history = session(&path, 5, 5, false, false);
        history.settings.append = false;
        {
            #[cfg(windows)]
            let _held = {
                use std::os::windows::fs::OpenOptionsExt;
                File::options().read(true).share_mode(0).open(&path)
            }
            .unwrap();
            #[cfg(unix)]
            let mode = |bits| {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(bits)).unwrap();
            };
            #[cfg(unix)]
            mode(0o000);
            assert!(history.read_file(&path, false).is_err());
            #[cfg(unix)]
            mode(0o600);
        }
        history.record(b"new", 1);
        assert!(history.save().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old\n");
        history.read_file(&path, false).unwrap();
        history.save().unwrap();
        assert_ne!(fs::read(&path).unwrap(), b"old\n");
    }
    #[cfg(windows)]
    #[test]
    fn replacement_stays_private_under_an_inheritable_read_grant() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("shared");
        crate::platform::fixture_directory(&parent, "FR");
        let ordinary = File::create(parent.join("inherited")).unwrap();
        assert!(!private_history(&ordinary).unwrap());
        let temp = private_temp(&parent, None).unwrap();
        assert!(private_history(temp.as_file()).unwrap());
        let path = parent.join("history");
        temp.persist(&path).unwrap();
        let mut h = History::default();
        h.settings.save = 10;
        h.record(b"private marker", 1);
        for mode in [WriteMode::Replace, WriteMode::Append] {
            h.write_file(&path, mode, false).unwrap();
            assert!(private_history(&File::open(&path).unwrap()).unwrap());
        }
        assert_eq!(fs::read(path).unwrap(), b"private marker\nprivate marker\n");
    }

    #[cfg(windows)]
    #[test]
    fn append_rewrites_an_inherited_history_before_adding_records() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("shared");
        crate::platform::fixture_directory(&parent, "FR");
        let path = parent.join("history");
        fs::write(&path, b"old\n").unwrap();
        let original = parent.join("original");
        fs::hard_link(&path, &original).unwrap();
        assert!(!private_history(&File::open(&path).unwrap()).unwrap());
        let mut history = History::default();
        history.settings.save = 10;
        history.record(b"new", 1);
        history.write_file(&path, WriteMode::Append, false).unwrap();
        assert_eq!(fs::read(original).unwrap(), b"old\n");
        assert_eq!(fs::read(&path).unwrap(), b"old\nnew\n");
        assert!(private_history(&File::open(path).unwrap()).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn replacement_refuses_to_grant_write_access_to_a_restricted_history() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ;
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("restricted");
        // The parent permits replacement, but the inherited ACE denies file data writes.
        crate::platform::fixture_directory_acl(&parent, "(D;OIIO;0x2;;;WD)");
        let restricted = parent.join("inherited");
        drop(
            File::options()
                .write(true)
                .create_new(true)
                .access_mode(FILE_GENERIC_READ)
                .open(&restricted)
                .unwrap(),
        );
        // Lock files need an ordinary writable directory. Both links share the DACL.
        let path = root.path().join("history");
        fs::hard_link(&restricted, &path).unwrap();
        let mut history = History::default();
        history.settings.save = 10;
        history.record(b"new", 1);
        let err = history
            .write_file(&path, WriteMode::Replace, false)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(fs::read(&path).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn saves_under_a_broad_mode_restrict_the_new_history() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("history");
        let mut h = History::default();
        h.settings.save = 10;
        h.record(b"new", 1);
        for mode in [WriteMode::Append, WriteMode::Replace] {
            fs::write(&path, b"old\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            h.write_file(&path, mode, false).unwrap();
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let expected: &[u8] = if mode == WriteMode::Append {
                b"old\nnew\n"
            } else {
                b"new\n"
            };
            assert_eq!(fs::read(&path).unwrap(), expected);
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        h.write_file(&path, WriteMode::Replace, false).unwrap();
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o400
        );
    }
    #[test]
    fn wire_format_round_trips_trailing_slashes_newlines_and_meta_bytes() {
        let r = Record {
            start: 123,
            elapsed: 6,
            command: b": a\\\n\x83\\  ".into(),
        };
        let mut bytes = vec![];
        encode(&mut bytes, &r, true).unwrap();
        assert_eq!(bytes, b": 123:6;: a\\\\\n\x83\xa3\\   \n");
        assert_eq!(
            decode(io::Cursor::new(&bytes), 100, 1).unwrap().records,
            std::slice::from_ref(&r)
        );
        bytes.clear();
        encode(&mut bytes, &r, false).unwrap();
        assert!(bytes.starts_with(b"\\:"));
        assert_eq!(
            decode(io::Cursor::new(&bytes), 100, 1).unwrap().records[0].command,
            r.command
        );
    }
    #[test]
    fn simultaneous_appenders_do_not_lose_or_repeat_events() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history");
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for i in 0..4 {
                let path = &path;
                let barrier = &barrier;
                scope.spawn(move || {
                    let mut h = History::default();
                    h.settings.save = 50;
                    h.settings.file = Some(path.clone());
                    h.settings.incremental = true;
                    barrier.wait();
                    for j in 0..8 {
                        h.accept(format!("{i} {j}").as_bytes(), 42).unwrap();
                    }
                    h.save().unwrap();
                });
            }
        });
        let rows = load(Some(&File::open(&path).unwrap())).unwrap().records;
        assert_eq!(rows.len(), 32);
        assert_eq!(
            rows.into_iter()
                .map(|r| r.command)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            32
        );
    }
    #[test]
    fn unterminated_records_stay_separate_and_our_marker_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        fs::write(&path, b"old\\").unwrap();
        let marker = dir.path().join("hist.LOCK");
        let mut h = History::default();
        h.settings.save = 2;
        h.record(b"new", 1);
        h.write_file(&path, WriteMode::Append, true).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"old\\ \nnew\n");
        assert!(!marker.exists());
    }
    #[test]
    fn failed_incremental_save_can_be_retried() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path().join("missing/history");
        let mut h = History::default();
        h.settings.file = Some(p.clone());
        h.settings.save = 1;
        h.settings.incremental = true;
        assert!(h.accept(b"one", 1).is_err());
        assert!(h.entries().is_empty());
        fs::create_dir(p.parent().unwrap()).unwrap();
        h.accept(b"one", 1).unwrap();
        assert_eq!(fs::read(p).unwrap(), b"one\n");
    }
    #[test]
    fn shared_writers_preserve_siblings_and_do_not_reread_own_events() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("hist");
        let mut a = History::default();
        a.settings.file = Some(path.clone());
        a.settings.share = true;
        a.settings.save = 3;
        let mut b = a.clone();
        a.accept(b"one", 1).unwrap();
        b.accept(b"two", 2).unwrap();
        a.accept(b"three", 3).unwrap();
        assert!(a.entries[1].foreign);
        b.accept(b"four", 4).unwrap();
        // SAVEHIST 3 has a zero 20% step, so the fourth line is still appended.
        assert_eq!(
            load(Some(&File::open(&path).unwrap()))
                .unwrap()
                .records
                .iter()
                .map(|r| &*r.command)
                .collect::<Vec<_>>(),
            [&b"one"[..], b"two", b"three", b"four"]
        );
        assert_eq!(b.entries.len(), 4);
        b.accept(b"five", 5).unwrap();
        let trimmed = file_commands(&path);
        assert_eq!(
            trimmed.iter().map(Vec::as_slice).collect::<Vec<_>>(),
            [&b"three"[..], b"four", b"five"]
        );
        assert_eq!(b.entries.len(), 5);
        assert!(!b.entries.iter().any(|e| e.foreign && e.command == b"two"));
        b.save().unwrap();
        assert_eq!(file_commands(&path), trimmed);
    }

    fn session(path: &Path, save: usize, size: usize, share: bool, incremental: bool) -> History {
        let mut history = History::default();
        history.settings.file = Some(path.to_path_buf());
        history.settings.save = save;
        history.settings.size = size;
        history.settings.share = share;
        history.settings.incremental = incremental;
        history.settings.extended = false;
        history
    }

    #[test]
    fn shared_writer_retries_after_peer_publishes_under_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let mut first = session(&path, 5, 10, true, false);
        let mut second = first.clone();
        second.accept(b"seed", 1).unwrap();

        let held = lock(&path, true).unwrap();
        let mut rows = load(held.file.as_ref()).unwrap();
        first.import(&held.path, &rows.records, true, true);
        first.record(b"first", 3);
        assert!(matches!(lock_until(&path, true, Instant::now()),
            Err(e) if e.kind() == io::ErrorKind::TimedOut));
        first
            .write_locked(held, &mut rows, WritePolicy::Event, true)
            .unwrap();
        second.accept(b"second", 2).unwrap();
        first.accept(b"last", 4).unwrap();
        assert_eq!(
            fs::read(path).unwrap(),
            b": 1:0;seed\n: 3:0;first\n: 2:0;second\n: 4:0;last\n"
        );
        assert_eq!(second.entries().len(), 3);
        assert!(second.entries()[1].foreign);
        assert_eq!(second.entries()[1].command, b"first");
        assert_eq!(first.entries().len(), 4);
        assert!(first.entries()[2].foreign);
        assert_eq!(first.entries()[2].command, b"second");
    }

    #[test]
    fn read_only_history_refuses_session_save_and_preserves_pending_event() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let mut h = session(&path, 5, 10, false, false);
        h.record(b"old", 1);
        h.save().unwrap();
        h.record(b"pending", 2);
        let original = fs::metadata(&path).unwrap().permissions();
        let mut restricted = original.clone();
        restricted.set_readonly(true);
        fs::set_permissions(&path, restricted).unwrap();
        let result = h.save();
        fs::set_permissions(&path, original).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&path).unwrap(), b"old\n");
        assert!(!h.entries()[1].written);
        h.save().unwrap();
        assert_eq!(fs::read(path).unwrap(), b"old\npending\n");
    }

    #[test]
    fn extended_history_round_trips_start_and_elapsed_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let mut h = session(&path, 2, 4, false, false);
        h.settings.extended = true;
        let n = h.record(b"long", 1_700_000_000).unwrap();
        h.finish(n, 1_700_003_601);
        h.record(b"instant", 4_300_000_000);
        h.save().unwrap();
        let expected = b": 1700000000:3601;long\n: 4300000000:0;instant\n";
        assert_eq!(fs::read(&path).unwrap(), expected);
        let mut next = session(&path, 2, 4, false, false);
        next.settings.extended = true;
        next.read_file(&path, false).unwrap();
        let copy = dir.path().join("copy");
        next.write_file(&copy, WriteMode::Replace, false).unwrap();
        assert_eq!(fs::read(copy).unwrap(), expected);
    }

    #[test]
    fn save_no_dups_filters_before_trimming_to_savehist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let mut h = option_history(&path, "histsavenodups", true);
        h.settings.save = 3;
        h.settings.extended = true;
        h.record(b"old", 1);
        h.record(b"keep", 2);
        h.record(b"repeat", 3);
        h.save().unwrap();
        h.record(b"middle", 4);
        h.record(b"repeat", 5);
        h.save().unwrap();
        assert_eq!(
            fs::read(path).unwrap(),
            b": 2:0;keep\n: 4:0;middle\n: 5:0;repeat\n"
        );
        assert_eq!(h.entries().len(), 5);
    }

    #[test]
    fn expire_dups_first_on_import_only_removes_excess_events() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let input = b"unique\na\nb\na\nb\nlast\n";
        fs::write(&path, input).unwrap();
        let mut h = session(&path, 3, 5, false, false);
        h.settings.expire_dups_first = true;
        h.read_file(&path, false).unwrap();
        assert_eq!(
            h.entries().iter().map(|e| e.number).collect::<Vec<_>>(),
            [1, 3, 4, 5, 6]
        );
        assert_eq!(fs::read(path).unwrap(), input);
    }

    /// Reading a history looks at each line a few times, whatever the options
    /// and however many lines repeat others.
    #[test]
    fn reading_a_history_takes_no_more_work_per_line_when_it_grows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let work = |lines: usize, option: &str| {
            let text: String = (0..lines)
                .map(|i| format!("print {}\n", i * 7919 % (lines * 2 / 3)))
                .collect();
            fs::write(&path, text).unwrap();
            let mut h = session(&path, lines / 2, lines, false, false);
            match option {
                "histignorealldups" => h.settings.ignore_all_dups = true,
                "histexpiredupsfirst" => h.settings.expire_dups_first = true,
                _ => h.settings.size = lines * 2,
            }
            super::super::COMPARED.set(0);
            // As at the start, as a second `fc -R` or `fc -RI`, and as the
            // first line typed after it.
            h.read_file(&path, false).unwrap();
            h.read_file(&path, option == "fc -RI").unwrap();
            h.record(b"true", 1);
            assert!(h.entries().len() >= lines / 2);
            super::super::COMPARED.get()
        };
        for option in ["histignorealldups", "histexpiredupsfirst", "fc -RI"] {
            let count = work(2000, option);
            assert!((2000..=2000 * 8).contains(&count), "{option}: {count}");
        }
    }

    fn option_history(path: &Path, option: &str, enabled: bool) -> History {
        let mut h = session(path, 10, 20, false, false);
        h.configure_save_options(|name| {
            if name == option {
                enabled
            } else {
                name == "histsavebycopy"
            }
        });
        h
    }

    // HIST_FCNTL_LOCK: another program that locks the file as zsh does keeps
    // the history waiting; without the option it only honours the lock file.
    #[cfg(target_os = "linux")]
    #[test]
    fn fcntl_lock_takes_turns_with_other_programs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        fs::write(&path, b"").unwrap();
        let other = open_regular(&path, true, false).unwrap();
        assert!(crate::platform::lock_whole_file(&other).unwrap());
        let soon = || Instant::now() + Duration::from_millis(60);
        assert!(lock_as(&path, Access::Update, soon(), true).is_err());
        let held = lock_as(&path, Access::Update, soon(), false).unwrap();
        assert!(dir.path().join("hist.LOCK").exists());
        drop(held);
        drop(other);
        let mut h = option_history(&path, "histfcntllock", true);
        let held = h.lock(&path, Access::Update).unwrap();
        assert!(!dir.path().join("hist.LOCK").exists());
        let other = open_regular(&path, true, false).unwrap();
        assert!(!crate::platform::lock_whole_file(&other).unwrap());
        drop(held);
        assert!(crate::platform::lock_whole_file(&other).unwrap());
        drop(other);
        h.settings.incremental = true;
        h.accept(b"print a", 1).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"print a\n");
        let held = option_history(&path, "histfcntllock", false)
            .lock(&path, Access::Update)
            .unwrap();
        assert!(dir.path().join("hist.LOCK").exists());
        drop(held);
    }

    #[test]
    fn save_no_dups_keeps_newest_across_incremental_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let mut h = option_history(&path, "histsavenodups", true);
        h.settings.extended = true;
        h.settings.incremental = true;
        h.accept(b"first", 1).unwrap();
        h.accept(b"echo a", 2).unwrap();
        h.accept(b"middle", 3).unwrap();
        h.accept(b"echo a", 4).unwrap();
        // Until the session is saved, each append preserves the earlier events.
        let export = dir.path().join("export");
        h.write_file(&export, WriteMode::Replace, false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), fs::read(&export).unwrap());
        h.save().unwrap();
        assert_eq!(h.entries().len(), 4);
        assert_eq!(
            fs::read(&path).unwrap(),
            b": 1:0;first\n: 3:0;middle\n: 4:0;echo a\n"
        );
        h.settings.save = 3;
        h.accept(b"first", 5).unwrap();
        assert_eq!(file_commands(&path).len(), 4);
        h.save().unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b": 3:0;middle\n: 4:0;echo a\n: 5:0;first\n"
        );
        h.accept(b"last", 6).unwrap();
        assert_eq!(file_commands(&path).len(), 4);
        h.save().unwrap();
        assert_eq!(
            fs::read(path).unwrap(),
            b": 4:0;echo a\n: 5:0;first\n: 6:0;last\n"
        );
    }

    #[test]
    fn save_no_dups_preserves_distinct_spacing_on_append() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let mut h = option_history(&path, "histsavenodups", true);
        h.settings.incremental = true;
        h.accept(b"echo  a", 1).unwrap();
        h.accept(b"echo a", 2).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"echo  a\necho a\n");
    }

    #[test]
    fn plain_fc_exports_all_events_even_with_save_no_dups() {
        let dir = tempfile::tempdir().unwrap();
        let mut shell =
            crate::Interactive::with_io(dir.path().into(), Default::default(), true).unwrap();
        for line in [
            " SAVEHIST=2",
            " setopt hist_save_no_dups",
            " print -s 'echo a'",
            " print -s middle",
            " print -s 'echo a'",
            " print -s middle",
            " fc -W full",
            " fc -A full",
            " SAVEHIST=10",
            " fc -WI new",
            " HISTFILE=full",
        ] {
            assert!(matches!(
                shell.submit(line.as_bytes(), false).unwrap(),
                crate::InputResult::Complete
            ));
        }
        let all = b"echo a\nmiddle\necho a\nmiddle\n";
        let full = dir.path().join("full");
        assert_eq!(fs::read(&full).unwrap(), all.repeat(2));
        assert_eq!(
            fs::read(dir.path().join("new")).unwrap(),
            b"echo a\nmiddle\n"
        );
        // Even though -WI marked every event written, exit still compacts HISTFILE.
        shell.close().unwrap();
        assert_eq!(fs::read(full).unwrap(), b"echo a\nmiddle\n");
    }

    #[test]
    fn no_functions_keeps_definitions_only_until_the_next_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hist");
        let mut h = option_history(&path, "histnofunctions", true);
        h.settings.incremental = true;
        assert_eq!(h.accept(b" f () { echo ok; }", 1).unwrap(), Some(1));
        assert_eq!(h.accept(b"function g {\n :\n}", 2).unwrap(), Some(1));
        assert_eq!(h.entries().len(), 1);
        assert!(!path.exists() || fs::read(&path).unwrap().is_empty());
        assert_eq!(h.accept(b"echo 'f() { :; }'", 3).unwrap(), Some(1));
        assert_eq!(fs::read(&path).unwrap(), b"echo 'f() { :; }'\n");
        let mut normal = option_history(&path, "histnofunctions", false);
        assert_eq!(normal.record(b"f() { :; }", 4), Some(1));
    }

    #[test]
    fn save_by_copy_controls_whether_replacement_breaks_hard_links() {
        let dir = tempfile::tempdir().unwrap();
        for copy in [true, false] {
            let path = dir.path().join(format!("hist-{copy}"));
            let link = path.with_extension("link");
            let mut h = option_history(&path, "histsavebycopy", copy);
            h.record(b"long original", 1);
            h.write_file(&path, WriteMode::Replace, true).unwrap();
            fs::hard_link(&path, &link).unwrap();
            h.record(b"new", 2);
            h.write_file(&path, WriteMode::Replace, true).unwrap();
            assert_eq!(fs::read(path).unwrap(), b"new\n");
            let expected: &[u8] = if copy { b"long original\n" } else { b"new\n" };
            assert_eq!(fs::read(link).unwrap(), expected);
        }
    }

    fn file_commands(path: &Path) -> Vec<Vec<u8>> {
        load(Some(&File::open(path).unwrap()))
            .unwrap()
            .records
            .into_iter()
            .map(|record| record.command)
            .collect()
    }

    #[test]
    fn share_merges_two_sessions_and_inc_append_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared");
        let mut first = session(&shared, 40, 20, true, false);
        let mut second = first.clone();
        // Timestamps are out of order so a sort would not match lock order.
        first.accept(b"echo second", 50).unwrap();
        second.accept(b"echo first", 10).unwrap();
        assert!(second.entries()[0].foreign);
        assert!(!second.entries()[1].foreign);
        assert_eq!(second.entries()[0].start, 50);
        assert_eq!(second.entries()[1].start, 10);
        assert_eq!(second.entries()[0].command, b"echo second");
        first.accept(b"echo third", 60).unwrap();
        assert!(first.entries()[1].foreign);
        assert!(!first.entries()[2].foreign);
        assert_eq!(
            first
                .entries()
                .iter()
                .map(|e| e.command.as_slice())
                .collect::<Vec<_>>(),
            [&b"echo second"[..], b"echo first", b"echo third"]
        );
        let on_disk = String::from_utf8(fs::read(&shared).unwrap()).unwrap();
        assert!(on_disk.starts_with(": 50:0;echo second\n"));
        assert!(on_disk.contains(": 10:0;echo first\n"));
        assert_eq!(
            file_commands(&shared),
            [
                b"echo second".to_vec(),
                b"echo first".to_vec(),
                b"echo third".to_vec()
            ]
        );

        // The other session appends the same text as our previous event.
        second.accept(b"echo third", 70).unwrap();
        first.accept(b"echo fourth", 80).unwrap();
        assert_eq!(
            first
                .entries()
                .iter()
                .map(|e| e.command.as_slice())
                .collect::<Vec<_>>(),
            [
                &b"echo second"[..],
                b"echo first",
                b"echo third",
                b"echo fourth"
            ]
        );
        second.accept(b"echo  fourth", 90).unwrap();
        first.accept(b"echo fifth", 100).unwrap();
        assert_eq!(first.entries().last().unwrap().command, b"echo fifth");
        assert!(!first.entries().iter().any(|e| e.command == b"echo  fourth"));
        second.accept(b"echo sixth", 110).unwrap();
        first.accept(b"echo seventh", 120).unwrap();
        assert!(
            first
                .entries()
                .iter()
                .any(|e| e.foreign && e.command == b"echo first")
        );
        assert!(
            first
                .entries()
                .iter()
                .any(|e| e.foreign && e.command == b"echo sixth")
        );
        assert_eq!(first.entries().last().unwrap().command, b"echo seventh");
        assert!(!first.entries().last().unwrap().foreign);

        let appended = dir.path().join("appended");
        let mut left = session(&appended, 40, 20, false, true);
        let mut right = left.clone();
        left.accept(b"left", 3).unwrap();
        right.accept(b"right", 4).unwrap();
        left.accept(b"left-again", 5).unwrap();
        assert_eq!(
            left.entries()
                .iter()
                .map(|e| e.command.as_slice())
                .collect::<Vec<_>>(),
            [&b"left"[..], b"left-again"]
        );
        assert_eq!(right.entries()[0].command, b"right");
        assert_eq!(right.entries().len(), 1);
        assert!(!right.entries()[0].foreign);
        assert_eq!(fs::read(&appended).unwrap(), b"left\nright\nleft-again\n");
    }

    #[test]
    fn histsize_trims_memory_and_savehist_waits_for_the_margin() {
        let dir = tempfile::tempdir().unwrap();
        // (SAVEHIST, lines still holding the oldest event, lines that force a
        // rewrite, lines left in the file). The margin is SAVEHIST + SAVEHIST/5;
        // the write that first sees a longer file rewrites down to SAVEHIST.
        let samples = [
            (5usize, 7usize, 8usize, 5usize),
            (6, 8, 9, 6),
            (8, 10, 11, 8),
            (11, 14, 15, 11),
        ];
        for (save, held, crossing, trimmed) in samples {
            let path = dir.path().join(format!("hist-{save}"));
            let mut history = session(&path, save, 3, false, true);
            for i in 0..held {
                history
                    .accept(format!("h{save}-{i}").as_bytes(), 1_000 + i as u64)
                    .unwrap();
            }
            let commands = file_commands(&path);
            assert_eq!(commands.len(), held, "save {save}");
            assert_eq!(
                commands[0],
                format!("h{save}-0").into_bytes(),
                "save {save}"
            );
            assert_eq!(history.entries().len(), 3, "save {save}");
            assert_eq!(
                history.entries()[0].command,
                format!("h{save}-{}", held - 3).into_bytes(),
                "save {save}"
            );
            for i in held..crossing {
                history
                    .accept(format!("h{save}-{i}").as_bytes(), 1_000 + i as u64)
                    .unwrap();
            }
            let commands = file_commands(&path);
            assert_eq!(commands.len(), trimmed, "save {save}");
            assert_eq!(
                commands[0],
                format!("h{save}-{}", crossing - trimmed).into_bytes(),
                "save {save}"
            );
            assert_eq!(
                commands.last().unwrap(),
                &format!("h{save}-{}", crossing - 1).into_bytes(),
                "save {save}"
            );
            assert_eq!(history.entries().len(), 3, "save {save}");
            assert_eq!(
                history
                    .entries()
                    .iter()
                    .map(|e| e.command.clone())
                    .collect::<Vec<_>>(),
                (crossing - 3..crossing)
                    .map(|i| format!("h{save}-{i}").into_bytes())
                    .collect::<Vec<_>>(),
                "save {save}"
            );
        }

        let path = dir.path().join("replaced");
        let mut history = session(&path, 4, 20, false, false);
        for i in 0..9 {
            history.record(format!("replace-{i}").as_bytes(), 30 + i);
        }
        // Without APPEND_HISTORY the session writes the in-memory list directly.
        history.settings.append = false;
        history.save().unwrap();
        assert_eq!(file_commands(&path).len(), history.entries().len());
        history.write_file(&path, WriteMode::Replace, true).unwrap();
        assert_eq!(history.entries().len(), 9);
        assert_eq!(
            file_commands(&path),
            (5..9)
                .map(|i| format!("replace-{i}").into_bytes())
                .collect::<Vec<_>>()
        );
        assert!(history.entries().iter().all(|e| e.written));
    }

    #[test]
    fn rejected_writes_leave_the_previous_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("kept");
        fs::write(&kept, b"kept\n").unwrap();
        let as_dir = dir.path().join("not-a-file");
        fs::create_dir(&as_dir).unwrap();
        let mut history = session(&as_dir, 6, 10, true, false);
        let err = history.accept(b"nope", 8).unwrap_err();
        // Unix reports a directory as an invalid history file. Windows denies the open.
        assert!(matches!(
            err.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
        ));
        assert!(history.entries().is_empty());
        assert_eq!(fs::read(&kept).unwrap(), b"kept\n");
        assert!(fs::read_dir(&as_dir).unwrap().next().is_none());

        let quiet = dir.path().join("quiet");
        let mut first = session(&quiet, 0, 8, true, false);
        let mut second = first.clone();
        assert_eq!(first.accept(b"local-only", 12).unwrap(), Some(1));
        assert_eq!(first.entries()[0].command, b"local-only");
        assert!(!quiet.exists());
        second.accept(b"other-session", 13).unwrap();
        assert_eq!(second.entries().len(), 1);
        assert_eq!(second.entries()[0].command, b"other-session");
        assert!(!second.entries()[0].foreign);
        assert!(!quiet.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let blocked = dir.path().join("blocked");
            let mut history = session(&blocked, 5, 20, false, true);
            for i in 0..7 {
                history
                    .accept(format!("keep-{i}").as_bytes(), 20 + i)
                    .unwrap();
            }
            let before = fs::read(&blocked).unwrap();
            assert_eq!(before.iter().filter(|&&b| b == b'\n').count(), 7);
            let mode = fs::metadata(dir.path()).unwrap().permissions();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
            let failed = history.accept(b"lost", 40);
            fs::set_permissions(dir.path(), mode).unwrap();
            assert!(failed.is_err());
            assert_eq!(fs::read(&blocked).unwrap(), before);
            assert!(history.entries().iter().all(|e| e.command != b"lost"));
        }
    }
}
