// Follows zsh Src/hashtable.c and Src/exec.c (the command table). Paul Falstad's
// notice applies. See THIRD-PARTY-NOTICES.md.
//! PATH directory indexes and the entries exposed by the shell's command hash.
use super::*;
use std::{
    ffi::OsStr,
    path::Path,
    sync::{Mutex, MutexGuard},
};

type Entries = BTreeMap<Vec<u8>, Vec<u8>>;

/// Find the file named on the shell command line. Script input only needs
/// to be readable and PATH entries are tried with the literal file name.
pub(super) fn script_path(
    cwd: &Path,
    name: &OsStr,
    search_path: impl Iterator<Item = PathBuf>,
) -> Option<PathBuf> {
    let direct = cwd.join(name);
    let exists = |path: &Path| path.metadata().is_ok_and(|meta| !meta.is_dir());
    if exists(&direct) {
        return Some(direct);
    }
    if Path::new(name).file_name() != Some(name) {
        return None;
    }
    search_path
        .map(|dir| cwd.join(dir).join(name))
        .find(|path| exists(path))
}

#[cfg(windows)]
pub(super) fn normalize_path_list(path: &mut [u8]) {
    // Convert zsh's colon separators for Windows path list consumers, also
    // in a list that has both, as after `PATH=~/bin:$PATH`.
    let mut start = 0;
    let mut quoted = false;
    for i in 0..path.len() {
        match path[i] {
            b'"' => quoted = !quoted,
            b';' if !quoted => start = i + 1,
            b':' if !quoted => {
                let entry = &path[start..i];
                let drive = entry
                    .strip_prefix(br"\\?\")
                    .or_else(|| entry.strip_prefix(br"\\.\"))
                    .unwrap_or(entry);
                if !matches!(drive, [letter] if letter.is_ascii_alphabetic()) {
                    path[i] = b';';
                    start = i + 1;
                }
            }
            _ => {}
        }
    }
}

// Per PATH snapshot, including watched names, folded aliases and temporary
// stem records. Never publish a partially enumerated directory.
#[derive(Clone, Copy)]
struct Budget {
    records: usize,
    bytes: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            records: 256 * 1024,
            bytes: 64 * 1024 * 1024,
        }
    }
}
impl Budget {
    fn charge(&mut self, bytes: usize) -> Option<()> {
        self.records = self.records.checked_sub(1)?;
        self.bytes = self.bytes.checked_sub(bytes)?;
        Some(())
    }
}

#[derive(Clone, Default)]
struct Directory {
    path: PathBuf,
    scanned: bool,
    watch: Option<Arc<platform::DirectoryWatch>>,
    // All observed names, including non-executables and dangling links.
    // This snapshot can be refreshed independently of the published hash.
    observed: Arc<HashSet<Vec<u8>>>,
    // Without a watch, the directory's last-write time when it was listed:
    // an unchanged stamp lets a lookup rule a name out without probing.
    #[cfg(any(windows, target_os = "linux"))]
    stamp: Option<u64>,
    // The last stamp comparison and when it was made. Shared by the table's
    // clones; a rescan starts a new one.
    #[cfg(any(windows, target_os = "linux"))]
    verified: Arc<Mutex<Option<(std::time::Instant, bool)>>>,
    // Listed, but nothing tells a later lookup it is unchanged (a remote
    // or non-notifying filesystem).
    remote: bool,
    relative: Option<PathBuf>,
    entries: Arc<Entries>,
    #[cfg(windows)]
    folded: Arc<Entries>,
}
// What a directory scan reads from the shell, so a scan can also run on a
// prefetch thread with a snapshot of it.
#[derive(Clone)]
struct ScanContext {
    environment: platform::Environment,
    executables_only: bool,
    // The kernel takes up to 25 ms to let go of a watch when the process ends.
    // A script pays that for nothing: it seldom looks a name up twice.
    #[cfg(target_os = "linux")]
    watches: bool,
}
impl ScanContext {
    fn new(sh: &Shell<'_>) -> Self {
        Self {
            environment: sh.environment.clone(),
            executables_only: sh.options.contains_id(opt!("hashexecutablesonly")),
            #[cfg(target_os = "linux")]
            watches: sh.options.contains_id(opt!("interactive")),
        }
    }
}
impl Directory {
    fn scan(&mut self, shell: &ScanContext, budget: &mut Budget) -> Option<()> {
        key_span!(Scan);
        let mut entries = Entries::new();
        #[cfg(windows)]
        let mut stems = BTreeMap::new();
        #[cfg(windows)]
        let extensions = || {
            shell
                .environment
                .path_extensions()
                .map(|s| s.trim_start_matches('.'))
        };
        let mut observed = HashSet::new();
        // Taken before the listing, so a change during it shows as a new stamp.
        #[cfg(any(windows, target_os = "linux"))]
        let mut stamp = platform::stamped_volume(&self.path)
            .then(|| platform::directory_stamp(&self.path).ok().flatten())
            .flatten();
        // A directory that changed just now can change again under the same
        // stamp, so only a watch tells.
        #[cfg(target_os = "linux")]
        let watched = shell.watches || stamp.is_none() || !platform::directory_settled(&self.path);
        #[cfg(not(target_os = "linux"))]
        let watched = true;
        let (mut watch, listing) = watched
            .then(|| platform::DirectoryWatch::listing(&self.path))
            .flatten()
            .map_or_else(
                || (None, self.path.read_dir()),
                |(watch, files)| (Some(watch), Ok(files)),
            );
        #[cfg(windows)]
        if extensions().any(|ext| ext.contains(['/', '\\', ':', '.'])) {
            watch = None;
        }
        let listed = listing.is_ok();
        if let Ok(files) = listing {
            for file in files {
                budget.charge(0)?;
                let Ok(file) = file else {
                    watch = None;
                    #[cfg(any(windows, target_os = "linux"))]
                    {
                        stamp = None;
                    }
                    continue;
                };

                let name = file.file_name();
                let path = self.path.join(&name);
                #[cfg(not(any(windows, target_os = "linux")))]
                let tracked = watch.is_some();
                #[cfg(any(windows, target_os = "linux"))]
                let tracked = watch.is_some() || stamp.is_some();
                if tracked {
                    #[cfg(unix)]
                    {
                        budget.charge(name.len())?;
                        observed.insert(name.as_encoded_bytes().into());
                    }
                    #[cfg(windows)]
                    {
                        let key = fold(name.as_encoded_bytes());
                        budget.charge(key.len())?;
                        observed.insert(key);
                        if let Some(stem) = path.file_stem() {
                            let key = fold(stem.as_encoded_bytes());
                            budget.charge(key.len())?;
                            observed.insert(key);
                        }
                    }
                }
                if self.scanned {
                    continue;
                }
                #[cfg(unix)]
                if shell.executables_only
                    && !(path.is_file() && platform::executable(&path, &shell.environment))
                {
                    continue;
                }
                #[cfg(windows)]
                {
                    let rank = path
                        .extension()
                        .and_then(OsStr::to_str)
                        .and_then(|ext| extensions().position(|s| ext.eq_ignore_ascii_case(s)));
                    let runnable = rank.is_some()
                        && file
                            .file_type()
                            .is_ok_and(|t| t.is_file() || t.is_symlink() && path.is_file());
                    if shell.executables_only && !runnable {
                        continue;
                    }
                    if let (true, Some(rank), Some(stem)) = (runnable, rank, path.file_stem()) {
                        let key = fold(stem.as_encoded_bytes());
                        budget.charge(key.len() + stem.len() + path.as_os_str().len())?;
                        let candidate = stems
                            .entry(key)
                            .or_insert_with(|| (rank, stem.to_owned(), path.clone()));
                        if rank < candidate.0 {
                            *candidate = (rank, stem.to_owned(), path.clone());
                        }
                    }
                }
                budget.charge(name.len() + path.as_os_str().len())?;
                entries.insert(name.as_encoded_bytes().into(), word::directory_bytes(&path));
            }
        } else {
            watch = None;
            #[cfg(any(windows, target_os = "linux"))]
            {
                stamp = None;
            }
        }
        if !self.scanned {
            #[cfg(windows)]
            {
                for (_, (_, stem, path)) in stems {
                    budget.charge(stem.len() + path.as_os_str().len())?;
                    entries.insert(stem.as_encoded_bytes().into(), word::directory_bytes(&path));
                }
                let mut folded = Entries::new();
                for (k, v) in &entries {
                    let key = fold(k);
                    budget.charge(key.len() + v.len())?;
                    folded.insert(key, v.clone());
                }
                self.folded = Arc::new(folded);
            }
            self.entries = Arc::new(entries);
            self.scanned = true;
        }
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.stamp = if watch.is_some() { None } else { stamp };
            self.verified = Default::default();
        }
        self.watch = watch;
        self.remote = listed && !self.tracked();
        self.observed = Arc::new(observed);
        Some(())
    }
    // Whether a later lookup can rule names out without probing (a local
    // directory). Anything else is remote or unreadable.
    fn tracked(&self) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        if self.stamp.is_some() {
            return true;
        }
        self.watch.is_some()
    }
    // While the line editor runs (highlighting, autosuggest, completion), a
    // stamp comparison stays good for STAMP_TRUST: every typed prefix would
    // otherwise query each PATH directory again. A command run from the
    // line, and anything outside the editor, always compares live.
    #[cfg(any(windows, target_os = "linux"))]
    fn unchanged(&self, editing: bool) -> bool {
        let mut verified = self.verified.lock().unwrap();
        if editing
            && let Some((when, unchanged)) = *verified
            && when.elapsed() < STAMP_TRUST
        {
            return unchanged;
        }
        let unchanged = match platform::directory_stamp(&self.path) {
            Ok(now) => self.stamp.is_some_and(|stamp| now == Some(stamp)),
            // A PATH entry that does not exist cannot hold the command.
            Err(()) => true,
        };
        *verified = Some((std::time::Instant::now(), unchanged));
        unchanged
    }
    // A listed local directory whose stamp moved: list it again so lookups
    // can rule names out without probing.
    fn stale(&self) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.scanned && !self.remote && self.watch.is_none() && !self.unchanged(false)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            false
        }
    }
    fn can_exclude(&self, key: &[u8], editing: bool) -> bool {
        // Windows accepts short names and normalizes some filename spellings.
        #[cfg(windows)]
        if !key
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b))
            || key.ends_with(b".")
        {
            return false;
        }
        if self.observed.contains(key) {
            return false;
        }
        #[cfg(any(windows, target_os = "linux"))]
        if self.watch.is_none() {
            // Outside the editor, a Linux directory that was not listed (missing
            // or unreadable) is probed live. While editing, a missing one is
            // ruled out like a stamped one, for STAMP_TRUST.
            #[cfg(target_os = "linux")]
            if self.stamp.is_none() && (!editing || self.relative.is_some()) {
                return false;
            }
            return self.unchanged(editing);
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = editing;
        self.watch.as_ref().is_some_and(|w| !w.changed())
    }

    fn lookup(&self, key: &[u8]) -> Option<&Vec<u8>> {
        #[cfg(windows)]
        {
            self.folded.get(key)
        }
        #[cfg(unix)]
        {
            self.entries.get(key)
        }
    }
}
#[cfg(any(windows, target_os = "linux"))]
const STAMP_TRUST: std::time::Duration = std::time::Duration::from_secs(1);

// A Windows drive under WSL answers each stat with a round trip to the host
// (about a millisecond per PATH directory). Once a clean comparison is older
// than STAMP_TRUST, one thread compares again for the whole PATH, while the
// editor keeps the last verdict until it lands. A changed or never compared
// directory is still compared live.
#[cfg(target_os = "linux")]
fn refresh_expired_stamps(directories: &[Directory]) {
    let now = std::time::Instant::now();
    let expired: Vec<_> = directories
        .iter()
        .filter(|d| d.watch.is_none() && d.scanned && d.relative.is_none())
        .filter(|d| {
            let mut verified = d.verified.lock().unwrap();
            match *verified {
                Some((when, true)) if when.elapsed() >= STAMP_TRUST => {
                    // Claimed: a later key keeps the verdict, no second thread.
                    *verified = Some((now, true));
                    true
                }
                _ => false,
            }
        })
        .map(|d| (d.path.clone(), d.stamp, d.verified.clone()))
        .collect();
    if expired.is_empty() {
        return;
    }
    let search = Search::start();
    let spawned = std::thread::Builder::new()
        .name("zeta-path-stamps".into())
        .spawn(move || {
            let _search = search;
            for (path, stamp, verified) in expired {
                let unchanged = match platform::directory_stamp(&path) {
                    Ok(now) => stamp.is_some_and(|stamp| now == Some(stamp)),
                    Err(()) => true,
                };
                *verified.lock().unwrap() = Some((std::time::Instant::now(), unchanged));
            }
        });
    if spawned.is_err() {
        // Without the thread, the next lookup compares live again.
        for d in directories.iter().filter(|d| d.watch.is_none()) {
            let mut verified = d.verified.lock().unwrap();
            if verified.is_some_and(|(when, _)| when == now) {
                *verified = None;
            }
        }
    }
}

// While a prompt waits for its first keys, the prefetch thread compares the
// stamps again before the editor's comparisons expire, for at most this long.
// The first key after a pause then rules names out without a query per PATH
// directory (about 5 ms over 100 entries).
#[cfg(windows)]
const STAMP_REFRESH_FOR: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(any(windows, target_os = "linux"))]
fn verify_stamps(directories: &[Directory]) {
    for dir in directories {
        if dir.scanned && dir.watch.is_none() && dir.relative.is_none() {
            dir.unchanged(false);
        }
    }
}

#[cfg(windows)]
fn fold(name: &[u8]) -> Vec<u8> {
    match std::str::from_utf8(name) {
        Ok(name) => name.to_lowercase().into_bytes(),
        Err(_) => name.to_ascii_lowercase(),
    }
}

#[derive(Clone, Default)]
struct Table {
    path: Option<Arc<OsStr>>,
    extensions: Option<Arc<OsStr>>,
    relative_to: Option<PathBuf>,
    executables_only: bool,
    directories: Shared<Vec<Directory>>,
    budget: Budget,
    exhausted: bool,
    found_budget: Budget,
    // Indexing a directory and publishing it in the hash are separate operations.
    visible: usize,
    // Counts prompt prefetches; only the newest one keeps refreshing stamps.
    #[cfg(windows)]
    prefetches: usize,
    named: Arc<Entries>,
    found: Arc<Entries>,
    removed: Arc<BTreeMap<Vec<u8>, usize>>,
}
#[derive(Clone, Copy)]
enum Index<'a> {
    Refresh,
    // Background fill before the first key: the local PATH prefix, stopping
    // after the first directory with neither a watch nor a stamp (a remote
    // suffix). A stamped Windows drive under WSL is listed too.
    Prefetch,
    Visible,
    All,
    Until(&'a [u8]),
}
// The table, and a lock held while a prefetch thread fills it, so a lookup
// waits for that fill instead of scanning the same directories again.
#[derive(Default)]
pub(super) struct CommandTable(Arc<(Mutex<Option<Table>>, Mutex<()>)>);
impl Clone for CommandTable {
    fn clone(&self) -> Self {
        Self(Arc::new((
            Mutex::new(self.0.0.lock().unwrap().clone()),
            Mutex::new(()),
        )))
    }
}
impl Table {
    fn matches(&self, sh: &Shell<'_>) -> bool {
        self.path.as_deref() == sh.environment.lookup_path()
            && self.extensions.as_deref() == sh.environment.get("PATHEXT")
            && self.executables_only == sh.options.contains_id(opt!("hashexecutablesonly"))
    }
    fn new(sh: &Shell<'_>) -> Self {
        let mut seen = HashSet::new();
        let mut table = Self {
            path: sh.environment.lookup_path().map(Into::into),
            extensions: sh.environment.get("PATHEXT").map(Into::into),
            executables_only: sh.options.contains_id(opt!("hashexecutablesonly")),
            ..Default::default()
        };
        for path in sh.environment.search_path() {
            let relative = path.is_relative().then(|| path.to_owned());
            if relative.is_some() {
                table.relative_to = Some(sh.place().into_owned());
            }
            if seen.insert(path.to_owned()) {
                let path = sh.locate(path);
                if table.directories.len() >= 4096
                    || table.budget.charge(path.as_os_str().len()).is_none()
                {
                    table.exhausted = true;
                    break;
                }
                table.directories.push(Directory {
                    path,
                    relative,
                    ..Default::default()
                });
            }
        }
        table
    }
    fn index(&mut self, sh: &ScanContext, mode: Index<'_>) {
        if self.exhausted {
            return;
        }
        let target = match mode {
            Index::Until(key) => {
                let start = self.removed.get(key).copied().unwrap_or(0);
                #[cfg(windows)]
                let key = fold(key);
                Some((start, key))
            }
            _ => None,
        };
        for i in 0..self.visible {
            let dir = &self.directories[i];
            // Like zsh's hashdir, leave cwd-dependent entries to live searches.
            if dir.relative.is_some() {
                continue;
            }
            let scan = match mode {
                // Do not prefetch a remote suffix just because ZLE started.
                Index::Refresh => dir.watch.as_ref().is_some_and(|w| w.changed()),
                // Stamp comparisons cost a query per directory: off the
                // editor's thread only.
                Index::Prefetch => !dir.scanned || dir.stale(),
                _ => !dir.scanned,
            };
            if scan && self.directories[i].scan(sh, &mut self.budget).is_none() {
                self.exhausted = true;
                break;
            }
            if matches!(mode, Index::Prefetch) && self.directories[i].remote {
                break;
            }
            if let Some((start, key)) = &target
                && i >= *start
                && self.directories[i].lookup(key).is_some()
            {
                break;
            }
        }
    }
    fn record(&mut self, sh: &Shell<'_>, key: &[u8], path: &Path) {
        if let Some(i) = self
            .directories
            .iter()
            .position(|d| Some(d.path.as_path()) == path.parent())
            && self.directories[i].relative.is_none()
        {
            Arc::make_mut(&mut self.removed).remove(key);
            if sh.options.contains_id(opt!("hashdirs")) {
                self.visible = self.visible.max(i + 1);
            }
            if self
                .found_budget
                .charge(key.len() + path.as_os_str().len())
                .is_some()
            {
                Arc::make_mut(&mut self.found).insert(key.into(), word::directory_bytes(path));
            }
        }
    }
    fn executable(&self, sh: &Shell<'_>, name: &OsStr) -> Option<PathBuf> {
        key_span!(PathSearch);
        if Path::new(name).file_name() == Some(name) {
            if self.exhausted {
                return sh.environment.search_path().find_map(|dir| {
                    platform::probe_directory(&sh.locate(dir), name, &sh.environment)
                });
            }
            #[cfg(windows)]
            let folded = fold(name.as_encoded_bytes());
            #[cfg(windows)]
            let key = folded.as_slice();
            #[cfg(not(windows))]
            let key = name.as_encoded_bytes();
            #[cfg(target_os = "linux")]
            if sh.editor.is_some() {
                refresh_expired_stamps(&self.directories);
            }
            return self.directories.iter().find_map(|dir| {
                if dir.can_exclude(key, sh.editor.is_some()) {
                    return None;
                }
                platform::probe_directory(&dir.path, name, &sh.environment)
            });
        }
        platform::find_executable(name, &sh.place(), &sh.environment)
    }
    fn indexed(&self, key: &[u8]) -> Option<Vec<u8>> {
        let start = self.removed.get(key).copied().unwrap_or(0);
        #[cfg(windows)]
        let folded = fold(key);
        #[cfg(windows)]
        let key = folded.as_slice();
        self.directories[..self.visible]
            .iter()
            .skip(start)
            .find_map(|d| d.lookup(key).cloned())
    }
    fn list(&self) -> Entries {
        let mut entries = Entries::new();
        for (i, dir) in self.directories[..self.visible].iter().enumerate().rev() {
            entries.extend(
                dir.entries
                    .iter()
                    .filter(|(k, _)| self.removed.get(*k).is_none_or(|&start| i >= start))
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }
        entries.extend(self.found.iter().map(|(k, v)| (k.clone(), v.clone())));
        entries.extend(self.named.iter().map(|(k, v)| (k.clone(), v.clone())));
        entries
    }
}
/// A thread that looks through PATH for the editor.
#[cfg(target_os = "linux")]
struct Search;
#[cfg(target_os = "linux")]
static SEARCHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(target_os = "linux")]
impl Search {
    fn start() -> Self {
        SEARCHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}
#[cfg(target_os = "linux")]
impl Drop for Search {
    fn drop(&mut self) {
        SEARCHES.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}
/// Give those threads the time to end that a slow PATH, as the Windows
/// folders under WSL, takes: a fork needs the shell to be its only thread.
#[cfg(target_os = "linux")]
pub(super) fn finish_searches() {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while SEARCHES.load(std::sync::atomic::Ordering::SeqCst) != 0
        && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
// Publish only over the same version; leave explicit hashes and live hits alone.
fn publish(cache: &Mutex<Option<Table>>, original: &Shared<Vec<Directory>>, snapshot: Table) {
    if Arc::ptr_eq(&original.0, &snapshot.directories.0) {
        return;
    }
    if let Some(table) = cache.lock().unwrap().as_mut()
        && Arc::ptr_eq(&original.0, &table.directories.0)
    {
        table.directories = snapshot.directories;
        table.budget = snapshot.budget;
        table.exhausted = snapshot.exhausted;
    }
}
impl Shell<'_> {
    fn command_table(&self) -> MutexGuard<'_, Option<Table>> {
        let mut table = self.command_cache.0.0.lock().unwrap();
        if table.as_ref().is_none_or(|t| !t.matches(self)) {
            let mut next = Table::new(self);
            if let Some(previous) = table.take()
                && previous.path == next.path
            {
                next.named = previous.named;
                next.visible = previous.visible.min(next.directories.len());
                next.removed = previous.removed;
            }
            *table = Some(next);
        }
        let t = table.as_mut().unwrap();
        if let Some(cwd) = &t.relative_to
            && let place = self.place()
            && *cwd != *place
        {
            for d in t.directories.iter_mut() {
                if let Some(relative) = d.relative.take() {
                    *d = Directory {
                        path: place.join(&relative),
                        relative: Some(relative),
                        ..Default::default()
                    };
                }
            }
            t.relative_to = Some(place.into_owned());
        }
        table
    }
    fn index_commands(&self, mode: Index<'_>) {
        // Wait for a running prefetch; it publishes the directories it scanned.
        let fill = self.command_cache.0.1.lock().unwrap();
        self.index_commands_holding(mode, fill);
    }
    // While the line editor runs, a prefetch still listing PATH (about 25 ms
    // right after the prompt) must not hold up a key: the lookup probes live
    // instead and the fill lands for later keys. Returns false then.
    fn try_index_commands(&self, mode: Index<'_>) -> bool {
        let fill = if self.editor.is_some() {
            match self.command_cache.0.1.try_lock() {
                Ok(fill) => fill,
                Err(std::sync::TryLockError::WouldBlock) => return false,
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            }
        } else {
            self.command_cache.0.1.lock().unwrap()
        };
        self.index_commands_holding(mode, fill);
        true
    }
    fn index_commands_holding(&self, mode: Index<'_>, _fill: MutexGuard<'_, ()>) {
        let mut snapshot = {
            let mut guard = self.command_table();
            let table = guard.as_mut().unwrap();
            if matches!(mode, Index::All | Index::Until(_)) {
                table.visible = table.directories.len();
            }
            table.clone()
        };
        // Poll watches and enumerate outside the mutex. Publish only over
        // the same version; leave explicit hashes and live hits alone.
        let original = snapshot.directories.clone();
        snapshot.index(&ScanContext::new(self), mode);
        publish(&self.command_cache.0.0, &original, snapshot);
    }
    /// Index the PATH on a background thread while ZLE waits for the first
    /// key, so the first command lookup (syntax highlighting, autosuggest)
    /// does not enumerate every PATH directory synchronously.
    pub(super) fn prefetch_commands(&self) {
        if !self.options.contains_id(opt!("hashlistall")) {
            return;
        }
        let snapshot = {
            let mut guard = self.command_table();
            let table = guard.as_mut().unwrap();
            // Once everything is scanned, the thread still refreshes the
            // stamp comparisons the first keys would otherwise make.
            if table.exhausted
                || cfg!(not(windows))
                    && table.directories.iter().all(|d| {
                        d.scanned && (d.watch.is_some() || !d.tracked()) || d.relative.is_some()
                    })
            {
                return;
            }
            #[cfg(windows)]
            {
                table.prefetches += 1;
            }
            // Publication keeps the real table's visible prefix (hashdirs).
            let mut snapshot = table.clone();
            snapshot.visible = snapshot.directories.len();
            snapshot
        };
        let cache = self.command_cache.0.clone();
        let cx = ScanContext::new(self);
        let (started, ready) = std::sync::mpsc::sync_channel(0);
        #[cfg(target_os = "linux")]
        let search = Search::start();
        let spawned = std::thread::Builder::new()
            .name("zeta-path-prefetch".into())
            .spawn(move || {
                #[cfg(target_os = "linux")]
                let _search = search;
                let Ok(_fill) = cache.1.try_lock() else {
                    let _ = started.send(());
                    return;
                };
                let _ = started.send(());
                let mut snapshot = snapshot;
                let original = snapshot.directories.clone();
                snapshot.index(&cx, Index::Prefetch);
                #[cfg(any(windows, target_os = "linux"))]
                verify_stamps(&snapshot.directories);
                #[cfg(windows)]
                let (directories, generation) = (snapshot.directories.clone(), snapshot.prefetches);
                publish(&cache.0, &original, snapshot);
                drop(_fill);
                #[cfg(windows)]
                {
                    // Keep the comparisons fresh while these directories are
                    // still the shell's table and nobody started a newer fill.
                    let cache = Arc::downgrade(&cache);
                    let until = std::time::Instant::now() + STAMP_REFRESH_FOR;
                    loop {
                        std::thread::sleep(STAMP_TRUST * 3 / 4);
                        let Some(cache) = cache.upgrade() else { break };
                        let current = cache.0.lock().unwrap().as_ref().is_some_and(|t| {
                            t.prefetches == generation
                                && Arc::ptr_eq(&t.directories.0, &directories.0)
                        });
                        let Ok(_fill) = cache.1.try_lock() else { break };
                        if !current || std::time::Instant::now() >= until {
                            break;
                        }
                        verify_stamps(&directories);
                    }
                }
            });
        if spawned.is_ok() {
            // Return once the thread holds the fill lock, so a key read right
            // after this waits for the fill rather than racing it.
            let _ = ready.recv();
        }
    }
    pub(super) fn index_interactive_commands(&self) {
        if self.options.contains_id(opt!("hashlistall")) {
            self.index_commands(Index::Refresh);
        }
    }
    pub(super) fn command_paths(&self) -> Entries {
        self.index_commands(if self.options.contains_id(opt!("hashlistall")) {
            Index::All
        } else {
            Index::Visible
        });
        self.command_table().as_ref().unwrap().list()
    }
    pub(super) fn command_parameter(&self, key: &[u8]) -> Option<Vec<u8>> {
        let mut t = self.command_table().as_ref()?.clone();
        if let Some(p) = t.named.get(key).or_else(|| t.found.get(key)) {
            return Some(p.clone());
        }
        let hashlistall = self.options.contains_id(opt!("hashlistall"));
        let path = if hashlistall && self.try_index_commands(Index::Until(key)) {
            t = self.command_table().as_ref()?.clone();
            let hit = t.indexed(key);
            if hit.is_some() || !t.exhausted || t.removed.contains_key(key) {
                return hit;
            }
            // A bounded fill may miss a later absolute directory. Keep the
            // same restriction on PATH entries when probing for that name.
            let name = word::native(key).ok()?;
            if Path::new(name).file_name() != Some(name) {
                return None;
            }
            platform::hash_executable(name, &self.environment)?
        } else if let Some(hit) = t.indexed(key).filter(|_| !hashlistall) {
            return Some(hit);
        } else if hashlistall && t.removed.contains_key(key) {
            return t.indexed(key);
        } else {
            // Without hashlistall, or while a prefetch fills the table: PATH
            // order, live probes where a directory cannot rule the name out.
            t.executable(self, word::native(key).ok()?)?
        };
        drop(t);
        if self.options.contains_id(opt!("hashcmds")) {
            self.command_table().as_mut()?.record(self, key, &path);
        }
        Some(word::directory_bytes(&path))
    }
    pub(super) fn explicit_hash(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.command_table().as_ref()?.named.get(name).cloned()
    }
    pub(super) fn find_command(&self, name: &OsStr, default_path: bool) -> Option<PathBuf> {
        key_span!(FindCommand);
        if default_path || Path::new(name).file_name() != Some(name) {
            let mut env = self.environment.clone();
            env.use_default_path = default_path;
            env.path_dirs = self.options.contains_id(opt!("pathdirs"));
            return platform::find_executable(name, &self.place(), &env);
        }
        let t = self.command_table().as_ref()?.clone();
        let key = name.as_encoded_bytes();
        if let Some(value) = t.named.get(key) {
            let path = self.locate(word::native(value).ok()?);
            if path.is_file() && platform::executable(&path, &self.environment) {
                return Some(path);
            }
        } else if let Some(value) = t.found.get(key).cloned().or_else(|| t.indexed(key)) {
            let path = self.locate(word::native(&value).ok()?);
            if t.relative_to.is_some() {
                for dir in t
                    .directories
                    .iter()
                    .take_while(|dir| Some(dir.path.as_path()) != path.parent())
                {
                    if dir.relative.is_some()
                        && let Some(hit) =
                            platform::probe_directory(&dir.path, name, &self.environment)
                    {
                        return Some(hit);
                    }
                }
            }
            if path.is_file() && platform::executable(&path, &self.environment) {
                return Some(path);
            }
        }
        let path = t.executable(self, name)?;
        drop(t);
        if self.options.contains("hashcmds") {
            self.command_table().as_mut()?.record(self, key, &path);
        }
        Some(path)
    }
    pub(super) fn hash_commands(
        &mut self,
        flags: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let show = |name: &[u8], value: &[u8]| -> Result<()> {
            let mut out = platform::file(fds, 1)?;
            if flags.contains(&b'L') {
                out.write_all(b"hash ")?;
            }
            out.write_all(&params::declaration_word(name))?;
            out.write_all(b"=")?;
            out.write_all(&params::declaration_word(value))?;
            out.write_all(b"\n")?;
            Ok(())
        };
        self.index_commands(if flags.contains(&b'f') {
            Index::All
        } else {
            Index::Visible
        });
        if args.is_empty() && !flags.contains(&b'f') {
            let entries = self.command_table().as_ref().unwrap().list();
            for (k, v) in entries {
                show(&k, &v)?;
            }
        }
        if flags.contains(&b'm') {
            let (patterns, status) = self.operand_patterns("hash", args, fds);
            let entries = self.command_table().as_ref().unwrap().list();
            for pattern in patterns {
                for (k, v) in entries.iter().filter(|(k, _)| pattern.matches(k)) {
                    show(k, v)?;
                }
            }
            return Ok(status);
        }
        let mut status = 0;
        for arg in args {
            {
                let (key, value) = if let Some(pos) = arg.iter().position(|&b| b == b'=') {
                    let (key, value) = (&arg[..pos], arg[pos + 1..].to_vec());
                    let mut guard = self.command_table();
                    let table = guard.as_mut().unwrap();
                    Arc::make_mut(&mut table.named).insert(key.to_vec(), value.clone());
                    Arc::make_mut(&mut table.removed).remove(key);
                    (key, value)
                } else if let Some(value) = {
                    let guard = self.command_table();
                    let table = guard.as_ref().unwrap();
                    table
                        .named
                        .get(arg)
                        .or_else(|| table.found.get(arg))
                        .cloned()
                        .or_else(|| table.indexed(arg))
                } {
                    (arg.as_slice(), value)
                } else if let Some(path) =
                    platform::hash_executable(word::native(arg)?, &self.environment)
                {
                    self.command_table()
                        .as_mut()
                        .unwrap()
                        .record(self, arg, &path);
                    (arg.as_slice(), word::directory_bytes(&path))
                } else {
                    let arg = String::from_utf8_lossy(arg);
                    self.warn_builtin("hash", format!("no such command: {arg}"), fds);
                    status = 1;
                    continue;
                };
                if flags.contains(&b'v') {
                    show(key, &value)?;
                }
            }
        }
        Ok(status)
    }

    /// unhash of external commands.
    pub(super) fn unhash_commands(
        &mut self,
        patterns: bool,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        self.index_commands(Index::Visible);
        let entries = self.command_table().as_ref().unwrap().list();
        let mut status = 0;
        let mut names = args.to_vec();
        if patterns {
            let (patterns, bad) = self.operand_patterns("unhash", args, fds);
            names = entries
                .keys()
                .filter(|k| patterns.iter().any(|p| p.matches(k)))
                .cloned()
                .collect();
            status = i32::from(bad != 0 || names.is_empty());
        }
        for name in names {
            if !entries.contains_key(&name) {
                let name = String::from_utf8_lossy(&name);
                let message = format!("no such hash table element: {name}");
                self.warn_builtin("unhash", message, fds);
                status = 1;
                continue;
            }
            let mut guard = self.command_table();
            let table = guard.as_mut().unwrap();
            Arc::make_mut(&mut table.named).remove(&name);
            Arc::make_mut(&mut table.found).remove(&name);
            Arc::make_mut(&mut table.removed).insert(name, table.visible);
        }
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn where_reports_all_matches_like_whence_ca() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        tool(&dir.path().join("sample.EXE"));
        tool(&dir.path().join("bin/sample.EXE"));
        let root = dir.path().to_string_lossy().replace('\\', "/");
        for cmd in ["where", "whence -ca"] {
            let (status, out, err) = crate::tests::eval_at(
                &format!(
                    "path=($PWD $PWD/bin); PATHEXT=.EXE; greet() {{ print hello; }}; alias say='print hi'; {cmd} greet say print sample.EXE"
                ),
                dir.path(),
            );
            assert_eq!(status.last, 0, "{cmd}: {err}");
            assert!(err.is_empty(), "{err}");
            assert_eq!(
                out,
                format!(
                    "greet () {{\n\tprint hello\n}}\nsay: aliased to print hi\nprint: shell built-in command\n{root}/sample.EXE\n{root}/bin/sample.EXE\n"
                )
            );
        }
    }

    #[test]
    fn where_missing_command_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at("path=(); where absent", dir.path());
        assert_eq!(status.last, 1);
        assert!(err.is_empty(), "{err}");
        assert_eq!(out, "absent not found\n");
    }

    #[test]
    fn reporting_function_and_literal_option() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "path=(); greet() { print hello; }; whence -c greet; whence -v greet; hash -- -v=literal; whence -- -v",
            dir.path(),
        );
        assert_eq!(status.last, 0);
        assert!(err.is_empty(), "{err}");
        assert_eq!(
            out,
            "greet () {\n\tprint hello\n}\ngreet is a shell function from zsh\nliteral\n"
        );
    }

    #[test]
    fn reporting_styles() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "path=(); alias say='print hi'; type say if; which say print; whence -c print absent; whence -w say if print absent",
            dir.path(),
        );
        assert_eq!(status.last, 1);
        assert!(err.is_empty(), "{err}");
        assert_eq!(
            out,
            "say is an alias for print hi\nif is a reserved word\nsay: aliased to print hi\nprint: shell built-in command\nprint: shell built-in command\nabsent not found\nsay: alias\nif: reserved\nprint: builtin\nabsent: none\n"
        );
    }

    #[test]
    fn reporting_hash_patterns_and_resets() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = crate::tests::eval_at(
            "path=(); hash aa=one ab=two keep=three; unhash -m 'a*' 'z*'; print $?; hash; unhash -m 'z*'; print $?; hash -r; hash; hash tmp=value; rehash; hash",
            dir.path(),
        );
        assert_eq!(out, "0\nkeep=three\n1\n");
        assert!(err.is_empty(), "{err}");
    }

    // An extensionless file marked by chmod +x through zeta (its
    // builtin or an external chmod) is executable for [[ -x ]] and $commands.
    #[cfg(windows)]
    #[test]
    fn chmod_mark_makes_extensionless_files_executable_in_zeta() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ls"), []).unwrap();
        let (_, out, err) = crate::tests::eval_at(
            "PATHEXT=.EXE; path=($PWD); setopt no_hash_list_all; [[ -x ls ]]; print -n $?; \
             zmodload zsh/files; chmod 755 ls; [[ -x ls ]]; print -n $?; \
             a=$commands[ls]; print -n ${a:t}; chmod 644 ls; [[ -x ls ]]; print $?",
            dir.path(),
        );
        assert!(err.is_empty(), "{err}");
        assert_eq!(out, "10ls1\n");
        let marked = dir.path().join("x");
        std::fs::write(&marked, []).unwrap();
        crate::platform::mirror_external_chmod(
            OsStr::new("chmod"),
            &[OsStr::new("+x"), OsStr::new("x")],
            dir.path(),
        );
        let (_, out, err) = crate::tests::eval_at(
            "PATHEXT=.EXE; path=($PWD); for o in hash_cmds no_hash_cmds; do (setopt no_hash_list_all $o; rehash; print -n ${commands[x]:t}:); done",
            dir.path(),
        );
        assert!(err.is_empty(), "{err}");
        assert_eq!(out, "x:x:");
    }

    #[test]
    fn reporting_path_search_bypasses_explicit_hash() {
        let dir = tempfile::tempdir().unwrap();
        tool(&dir.path().join("other.EXE"));
        tool(&dir.path().join("sample.EXE"));
        let (_, out, err) = crate::tests::eval_at(
            "path=($PWD); PATHEXT=.EXE; hash sample.EXE=$PWD/other.EXE; whence -p sample.EXE; whence -v sample.EXE",
            dir.path(),
        );
        let root = dir.path().to_string_lossy().replace('\\', "/");
        assert!(err.is_empty(), "{err}");
        assert_eq!(
            out,
            format!("{root}/sample.EXE\nsample.EXE is hashed to {root}/other.EXE\n")
        );
    }

    #[test]
    fn reporting_hash_options() {
        let dir = tempfile::tempdir().unwrap();
        tool(&dir.path().join("sample.EXE"));
        tool(&dir.path().join("other.EXE"));
        let (_, out, err) = crate::tests::eval_at(
            "path=($PWD); PATHEXT=.EXE; unsetopt hashlistall hashcmds; whence sample.EXE >/dev/null; hash; setopt hashcmds; unsetopt hashdirs; whence sample.EXE >/dev/null; hash -m 'other.EXE'; hash -r; setopt hashdirs; whence sample.EXE >/dev/null; hash -m 'other.EXE'",
            dir.path(),
        );
        assert!(err.is_empty(), "{err}");
        assert_eq!(out.lines().count(), 1, "{out}");
        assert!(out.starts_with("other.EXE="), "{out}");
    }

    #[test]
    fn reporting_hashed_links() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_file as symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = platform::physical_path(dir.path()).unwrap();
        tool(&root.join("end.EXE"));
        for (target, link) in [("end.EXE", "mid.EXE"), ("mid.EXE", "start.EXE")] {
            if let Err(e) = symlink(target, root.join(link)) {
                if cfg!(windows) && e.raw_os_error() == Some(1314) {
                    return; // Windows without symlink privilege.
                }
                panic!("{e}");
            }
        }
        let (_, out, err) = crate::tests::eval_at(
            "path=(); hash link=$PWD/start.EXE; whence -s link; which -S link",
            &root,
        );
        let base = root.to_string_lossy().replace('\\', "/");
        assert!(err.is_empty(), "{err}");
        assert_eq!(
            out,
            format!(
                "{base}/start.EXE -> {base}/end.EXE\n{base}/start.EXE -> {base}/mid.EXE -> {base}/end.EXE\n"
            )
        );
    }

    fn tool(path: &Path) {
        fs::write(path, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    // A key typed while the prompt's prefetch still lists PATH must not
    // wait for it (keybench gap=20 missed autosuggest requests: the first key
    // took about 40 ms, so the next keys were already pending).
    #[test]
    fn editor_lookup_does_not_wait_for_a_running_prefetch() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let name = if cfg!(windows) { "tool.EXE" } else { "tool" };
        tool(&bin.join(name));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD/bin); setopt hashlistall", "test", &fds)
            .unwrap();
        // A fill in progress: another thread holds the fill lock for a while.
        let cache = sh.command_cache.0.clone();
        let (held, wait) = std::sync::mpsc::channel();
        let filler = std::thread::spawn(move || {
            let _fill = cache.1.lock().unwrap();
            held.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(3));
        });
        wait.recv().unwrap();
        sh.editor = Some(crate::zle::test_editor());
        let begin = std::time::Instant::now();
        let found = sh.command_parameter(name.as_bytes());
        let elapsed = begin.elapsed();
        sh.editor = None;
        filler.join().unwrap();
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "the key waited {elapsed:?} for the fill"
        );
        assert_eq!(found, Some(word::directory_bytes(&bin.join(name))));
        // Outside the editor the lookup still waits and indexes as before.
        assert_eq!(
            sh.command_parameter(name.as_bytes()),
            Some(word::directory_bytes(&bin.join(name)))
        );
    }

    #[test]
    fn relative_path_hits_stay_out_of_the_hash_across_cd() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        tool(&dir.path().join("bin/local.EXE"));
        tool(&dir.path().join("other.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"path=($PWD bin); PATHEXT=.EXE; unsetopt hashlistall; setopt hashdirs",
            "test",
            &fds,
        )
        .unwrap();
        assert!(sh.command_parameter(b"local.EXE").is_some());
        assert!(sh.command_paths().is_empty());
        sh.evaluate(b"hash -f", "test", &fds).unwrap();
        let paths = sh.command_paths();
        assert!(paths.contains_key(b"other.EXE".as_slice()));
        assert!(!paths.contains_key(b"local.EXE".as_slice()));
        sh.evaluate(b"cd sub", "test", &fds).unwrap();
        assert_eq!(sh.command_parameter(b"local.EXE"), None);
    }

    #[test]
    fn relative_path_shadows_an_absolute_command_only_in_live_search() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("fixed")).unwrap();
        let local = dir.path().join("sample.EXE");
        let fixed = dir.path().join("fixed/sample.EXE");
        tool(&local);
        tool(&fixed);
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=(. $PWD/fixed); PATHEXT=.EXE; hash -f", "test", &fds)
            .unwrap();
        let expected = Some(word::directory_bytes(&fixed));
        assert_eq!(sh.command_parameter(b"sample.EXE"), expected);
        assert_eq!(
            sh.find_command(OsStr::new("sample.EXE"), false),
            Some(local)
        );
        sh.evaluate(b"unsetopt hashlistall", "test", &fds).unwrap();
        assert_eq!(sh.command_parameter(b"sample.EXE"), expected);
        assert_eq!(sh.evaluate(b"unhash sample.EXE", "test", &fds).unwrap(), 0);
        // Only the relative file remains, so a live hit must not revive the old hash.
        fs::remove_file(fixed).unwrap();
        assert!(sh.command_parameter(b"sample.EXE").is_some());
        assert!(!sh.command_paths().contains_key(b"sample.EXE".as_slice()));
    }

    #[test]
    fn exhausted_hash_still_skips_relative_path_entries() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("fixed")).unwrap();
        let fixed = dir.path().join("fixed/sample.EXE");
        tool(&fixed);
        tool(&dir.path().join("sample.EXE"));
        tool(&dir.path().join("local.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=(. $PWD/fixed); PATHEXT=.EXE", "test", &fds)
            .unwrap();
        sh.command_table().as_mut().unwrap().budget.records = 0;
        assert_eq!(sh.command_parameter(b"local.EXE"), None);
        assert!(sh.command_table().as_ref().unwrap().exhausted);
        assert_eq!(sh.command_parameter(b"./sample.EXE"), None);
        assert_eq!(
            sh.command_parameter(b"sample.EXE"),
            Some(word::directory_bytes(&fixed))
        );
        sh.evaluate(b"unsetopt hashlistall", "test", &fds).unwrap();
        assert!(sh.command_parameter(b"local.EXE").is_some());
    }

    #[test]
    fn oversized_path_index_discards_partial_data_and_uses_live_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        for dir in ["early", "later"] {
            let path = tmp.path().join(dir);
            fs::create_dir(&path).unwrap();
            tool(&path.join("same.EXE"));
            tool(&path.join("other.EXE"));
        }
        let late = tmp.path().join("later/last.EXE");
        tool(&late);
        for budget in [
            Budget {
                records: 1,
                bytes: 4096,
            },
            Budget {
                records: 100,
                bytes: 1,
            },
        ] {
            let fds = Descriptors::new();
            let mut session = Interactive::with_io(tmp.path().into(), fds.clone(), false).unwrap();
            let sh = &mut session.shell;
            sh.evaluate(
                b"path=($PWD/early $PWD/later); setopt hashlistall hashcmds",
                "test",
                &fds,
            )
            .unwrap();
            {
                let mut guard = sh.command_table();
                let table = guard.as_mut().unwrap();
                table.budget = budget;
                table.found_budget = Budget {
                    records: 0,
                    bytes: 0,
                };
            }
            assert!(sh.command_paths().is_empty());
            assert_eq!(
                sh.find_command(OsStr::new("same.EXE"), false),
                Some(tmp.path().join("early/same.EXE"))
            );
            assert_eq!(
                sh.command_parameter(b"last.EXE"),
                Some(word::directory_bytes(&late))
            );
            let guard = sh.command_table();
            let table = guard.as_ref().unwrap();
            assert!(table.exhausted && table.found.is_empty());
            for dir in table.directories.iter() {
                assert!(dir.entries.is_empty() && dir.observed.is_empty() && dir.watch.is_none());
                #[cfg(windows)]
                assert!(dir.folded.is_empty());
            }
        }
    }

    #[test]
    fn early_local_hits_do_not_scan_or_probe_the_path_suffix() {
        let tmp = tempfile::tempdir().unwrap();
        tool(&tmp.path().join("local.EXE"));
        tool(&tmp.path().join("listed.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(tmp.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"path=($PWD $PWD/b $PWD/c $PWD/d $PWD/e $PWD/f $PWD/g $PWD/h); setopt hashlistall",
            "test",
            &fds,
        )
        .unwrap();
        sh.index_interactive_commands();
        platform::PATH_PROBES.set(0);
        assert_eq!(
            sh.find_command(OsStr::new("local.EXE"), false),
            Some(tmp.path().join("local.EXE"))
        );
        assert_eq!(platform::PATH_PROBES.get(), 1);
        assert!(sh.command_parameter(b"listed.EXE").is_some());
        let guard = sh.command_table();
        let dirs = &guard.as_ref().unwrap().directories;
        assert_eq!(dirs.len(), 8);
        assert!(dirs[0].scanned);
        assert!(dirs[1..].iter().all(|d| !d.scanned));
    }

    #[test]
    fn filled_hash_keeps_priority_until_the_selected_file_stops_working() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["early", "late", "relative"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        let path = |d: &str| dir.path().join(d).join("sample.EXE");
        tool(&path("late"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"path=(relative $PWD/early $PWD/late); hash -f",
            "test",
            &fds,
        )
        .unwrap();
        tool(&path("early"));
        let resolve = || sh.find_command(OsStr::new("sample.EXE"), false);
        assert_eq!(resolve(), Some(path("late")));
        tool(&path("relative"));
        assert_eq!(resolve(), Some(path("relative")));
        fs::remove_file(path("relative")).unwrap();
        fs::remove_file(path("late")).unwrap();
        assert_eq!(resolve(), Some(path("early")));
    }

    #[test]
    fn fill_after_unhash_publishes_only_previously_unchecked_directories() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("later")).unwrap();
        tool(&dir.path().join("sample.EXE"));
        tool(&dir.path().join("later/sample.EXE"));
        for (option, expected) in [("setopt", "later/sample.EXE"), ("unsetopt", "sample.EXE")] {
            let fds = Descriptors::new();
            let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
            let sh = &mut session.shell;
            sh.evaluate(
                format!(
                    "path=($PWD $PWD/later); {option} hashdirs; hash sample.EXE; unhash sample.EXE"
                )
                .as_bytes(),
                "test",
                &fds,
            )
            .unwrap();
            let want = word::directory_bytes(&dir.path().join(expected));
            assert_eq!(sh.command_parameter(b"sample.EXE"), Some(want.clone()));
            assert_eq!(
                sh.command_paths().get(b"sample.EXE".as_slice()),
                Some(&want)
            );
        }
    }

    #[test]
    fn hash_name_leaves_existing_nodes_alone() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        assert_eq!(
            sh.evaluate(
                b"path=($PWD); hash sample.EXE=absent; hash sample.EXE",
                "test",
                &fds
            )
            .unwrap(),
            0
        );
        assert_eq!(sh.command_parameter(b"sample.EXE").unwrap(), b"absent");
        tool(&dir.path().join("other.EXE"));
        sh.evaluate(b"hash -f", "test", &fds).unwrap();
        fs::remove_file(dir.path().join("other.EXE")).unwrap();
        assert_eq!(sh.evaluate(b"hash other.EXE", "test", &fds).unwrap(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn validated_misses_skip_probes_until_a_name_appears() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD $PWD/missing); hash -f", "test", &fds)
            .unwrap();
        let check = |expected| {
            let guard = sh.command_table();
            let dirs = &guard.as_ref().unwrap().directories;
            assert_eq!(dirs[0].can_exclude(b"new", false), expected);
            assert!(!dirs[1].can_exclude(b"new", false));
        };
        check(true);
        platform::PATH_PROBES.set(0);
        assert!(sh.find_command(OsStr::new("new"), false).is_none());
        assert_eq!(
            platform::PATH_PROBES.get(),
            1,
            "only the missing directory needs a live probe"
        );
        let name = if cfg!(windows) { "new.EXE" } else { "new" };
        tool(&dir.path().join(name));
        assert_eq!(
            sh.find_command(OsStr::new("new"), false),
            Some(dir.path().join(name))
        );
        check(false);
        sh.index_interactive_commands();
        assert!(
            sh.command_table().as_ref().unwrap().directories[0]
                .lookup(b"new")
                .is_none()
        );
        assert!(
            sh.command_table().as_ref().unwrap().directories[0].can_exclude(b"still-absent", false)
        );
    }

    // Every typed prefix of a command name is looked up while the line
    // is highlighted. Unwatched directories must rule a name out from their
    // listing (and a missing entry from its absence) without a probe each.
    #[cfg(windows)]
    #[test]
    fn stamped_misses_skip_probes_until_the_directory_changes() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD/bin $PWD/missing); hash -f", "test", &fds)
            .unwrap();
        platform::PATH_PROBES.set(0);
        for prefix in ["e", "ec", "ech"] {
            assert!(sh.find_command(OsStr::new(prefix), false).is_none());
        }
        assert_eq!(platform::PATH_PROBES.get(), 0);
        let bin = dir.path().join("bin");
        tool(&bin.join("ech.EXE"));
        assert_eq!(
            sh.find_command(OsStr::new("ech"), false),
            Some(bin.join("ech.EXE"))
        );
        // The prefetch at the next prompt lists it again and trusts it.
        sh.evaluate(b"setopt hashlistall", "test", &fds).unwrap();
        sh.prefetch_commands();
        drop(sh.command_cache.0.1.lock().unwrap());
        platform::PATH_PROBES.set(0);
        assert!(sh.find_command(OsStr::new("ec"), false).is_none());
        assert_eq!(platform::PATH_PROBES.get(), 0);
    }

    // A first key typed after a pause at the prompt must not compare
    // every PATH directory's stamp itself.
    #[cfg(windows)]
    #[test]
    fn prompt_prefetch_keeps_stamp_comparisons_fresh_for_a_late_first_key() {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["a", "b"] {
            fs::create_dir(dir.path().join(sub)).unwrap();
        }
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD/a $PWD/b); setopt hashlistall", "test", &fds)
            .unwrap();
        sh.prefetch_commands();
        drop(sh.command_cache.0.1.lock().unwrap());
        std::thread::sleep(STAMP_TRUST + STAMP_TRUST / 2);
        platform::STAMP_QUERIES.set(0);
        {
            let guard = sh.command_table();
            let table = guard.as_ref().unwrap();
            assert!(table.directories.iter().all(|d| d.scanned));
            for d in table.directories.iter() {
                assert!(d.can_exclude(b"ec", true));
            }
        }
        assert_eq!(platform::STAMP_QUERIES.get(), 0);
        // A changed directory is still seen once the refreshed comparison runs.
        tool(&dir.path().join("a").join("ec.EXE"));
        std::thread::sleep(STAMP_TRUST + STAMP_TRUST / 2);
        let guard = sh.command_table();
        assert!(!guard.as_ref().unwrap().directories[0].can_exclude(b"ec", true));
    }

    // The first key must not list every PATH directory itself.
    #[cfg(windows)]
    #[test]
    fn editor_prefetch_indexes_the_path_before_the_first_key() {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["a", "b", "c"] {
            fs::create_dir(dir.path().join(sub)).unwrap();
        }
        tool(&dir.path().join("c").join("last.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"path=($PWD/a $PWD/b $PWD/c); setopt hashlistall",
            "test",
            &fds,
        )
        .unwrap();
        sh.prefetch_commands();
        // The thread holds the fill lock until it has published.
        drop(sh.command_cache.0.1.lock().unwrap());
        {
            let guard = sh.command_table();
            let table = guard.as_ref().unwrap();
            assert!(table.directories.iter().all(|d| d.scanned));
            // Publication leaves the hashdirs-visible prefix alone.
            assert_eq!(table.visible, 0);
        }
        platform::PATH_PROBES.set(0);
        assert!(sh.find_command(OsStr::new("e"), false).is_none());
        assert_eq!(platform::PATH_PROBES.get(), 0);
        assert!(sh.command_parameter(b"last").is_some());
    }

    // A script asks the kernel for a watch only where the stamp cannot tell:
    // the kernel takes long to let go of one when the process ends.
    #[cfg(target_os = "linux")]
    #[test]
    fn scripts_follow_settled_directories_by_their_stamp() {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["settled", "fresh"] {
            fs::create_dir(dir.path().join(sub)).unwrap();
        }
        let settled = dir.path().join("settled");
        let fresh = dir.path().join("fresh");
        let changed = |dir: &Path, time| {
            let times = fs::FileTimes::new().set_modified(time);
            fs::File::open(dir).unwrap().set_times(times).unwrap();
        };
        let (now, hour) = (
            std::time::SystemTime::now(),
            std::time::Duration::from_secs(3600),
        );
        for interactive in [false, true] {
            changed(&settled, now - hour);
            // However slow this test runs, that is not long ago.
            changed(&fresh, now + hour);
            let fds = Descriptors::new();
            let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
            let sh = &mut session.shell;
            if interactive {
                sh.options.insert("interactive");
            } else {
                sh.options.remove("interactive");
            }
            sh.evaluate(b"path=($PWD/settled $PWD/fresh); hash -f", "test", &fds)
                .unwrap();
            {
                let guard = sh.command_table();
                let watched: Vec<_> = guard
                    .as_ref()
                    .unwrap()
                    .directories
                    .iter()
                    .map(|d| d.watch.is_some())
                    .collect();
                assert_eq!(watched, [interactive, true], "{interactive}");
            }
            // A name that was missing is found once it is there, in either.
            for bin in [&settled, &fresh] {
                let name = format!("later{interactive}");
                assert!(sh.find_command(OsStr::new(&name), false).is_none());
                tool(&bin.join(&name));
                assert_eq!(
                    sh.find_command(OsStr::new(&name), false),
                    Some(bin.join(&name))
                );
                fs::remove_file(bin.join(&name)).unwrap();
                assert!(sh.find_command(OsStr::new(&name), false).is_none());
            }
        }
    }

    // A Windows drive under WSL has no inotify. Its PATH directories are
    // listed by the prefetch before the first key, and every typed prefix of
    // a command name is ruled out by their stamps, without a listing or a
    // probe on the editor's thread.
    #[cfg(target_os = "linux")]
    #[test]
    fn unwatched_directories_are_prefetched_and_ruled_out_by_stamp() {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["a", "b", "c"] {
            fs::create_dir(dir.path().join(sub)).unwrap();
        }
        tool(&dir.path().join("c").join("last"));
        platform::UNWATCHED
            .lock()
            .unwrap()
            .push(dir.path().to_owned());
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"path=($PWD/a $PWD/b $PWD/c $PWD/missing); setopt hashlistall",
            "test",
            &fds,
        )
        .unwrap();
        sh.prefetch_commands();
        drop(sh.command_cache.0.1.lock().unwrap());
        {
            let guard = sh.command_table();
            let table = guard.as_ref().unwrap();
            assert!(
                table
                    .directories
                    .iter()
                    .all(|d| d.scanned && d.watch.is_none())
            );
            // A missing entry is ruled out while editing, probed otherwise.
            let missing = &table.directories[3];
            assert!(missing.can_exclude(b"e", true));
            assert!(!missing.can_exclude(b"e", false));
        }
        platform::PATH_PROBES.set(0);
        for prefix in ["e", "ec", "ech"] {
            assert!(sh.find_command(OsStr::new(prefix), false).is_none());
            assert!(sh.command_parameter(prefix.as_bytes()).is_none());
        }
        assert_eq!(platform::PATH_PROBES.get(), 3, "only the missing directory");
        assert!(sh.command_parameter(b"last").is_some());
        // A new entry moves the stamp, so the name is probed and found.
        let bin = dir.path().join("a");
        tool(&bin.join("ech"));
        assert_eq!(
            sh.find_command(OsStr::new("ech"), false),
            Some(bin.join("ech"))
        );
        platform::UNWATCHED
            .lock()
            .unwrap()
            .retain(|p| p != dir.path());
    }

    // After a pause longer than STAMP_TRUST, the next key must not stat
    // every unwatched PATH directory itself. It keeps the last verdict and one
    // thread compares again; its result is used from then on.
    #[cfg(target_os = "linux")]
    #[test]
    fn expired_stamps_are_compared_off_the_editor_thread() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        platform::UNWATCHED
            .lock()
            .unwrap()
            .push(dir.path().to_owned());
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD/bin); hash -f", "test", &fds)
            .unwrap();
        let verified = {
            let guard = sh.command_table();
            let d = &guard.as_ref().unwrap().directories[0];
            assert!(d.watch.is_none() && d.stamp.is_some());
            assert!(d.can_exclude(b"new", false));
            d.verified.clone()
        };
        let expired = std::time::Instant::now() - STAMP_TRUST * 2;
        *verified.lock().unwrap() = Some((expired, true));
        tool(&bin.join("new"));
        let directories = sh.command_table().as_ref().unwrap().directories.clone();
        refresh_expired_stamps(&directories);
        // The claimed verdict serves the editor until the thread lands.
        let claimed = verified.lock().unwrap().unwrap();
        assert!(claimed.0 > expired);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while verified.lock().unwrap().unwrap() == claimed {
            assert!(std::time::Instant::now() < deadline, "no refresh landed");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!directories[0].can_exclude(b"new", true));
        assert_eq!(
            sh.find_command(OsStr::new("new"), false),
            Some(bin.join("new"))
        );
        platform::UNWATCHED
            .lock()
            .unwrap()
            .retain(|p| p != dir.path());
    }

    // A lookup made while a line is edited hands an expired clean
    // verdict to the refresh thread and keeps it, instead of comparing the
    // stamp itself on the editor's thread.
    #[cfg(target_os = "linux")]
    #[test]
    fn editor_lookup_hands_expired_stamps_to_the_refresh_thread() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        platform::UNWATCHED
            .lock()
            .unwrap()
            .push(dir.path().to_owned());
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD/bin); hash -f", "test", &fds)
            .unwrap();
        let verified = {
            let guard = sh.command_table();
            let d = &guard.as_ref().unwrap().directories[0];
            assert!(d.watch.is_none() && d.stamp.is_some());
            d.verified.clone()
        };
        let expired = std::time::Instant::now() - STAMP_TRUST * 2;
        *verified.lock().unwrap() = Some((expired, true));
        tool(&bin.join("new"));
        sh.editor = Some(crate::zle::test_editor());
        let table = sh.command_table().as_ref().unwrap().clone();
        // Ruled out by the kept verdict: no live comparison on this thread.
        assert_eq!(table.executable(sh, OsStr::new("new")), None);
        assert!(verified.lock().unwrap().unwrap().0 > expired);
        // The refresh thread then sees the new entry.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while verified.lock().unwrap().unwrap().1 {
            assert!(std::time::Instant::now() < deadline, "no refresh landed");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(
            table.executable(sh, OsStr::new("new")),
            Some(bin.join("new"))
        );
        sh.editor = None;
        platform::UNWATCHED
            .lock()
            .unwrap()
            .retain(|p| p != dir.path());
    }

    #[cfg(windows)]
    #[test]
    fn open_shell_allows_path_parent_rename_and_finds_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("pkg");
        let bin = parent.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD/pkg/bin); hash -f", "test", &fds)
            .unwrap();
        sh.index_interactive_commands();
        fs::rename(&parent, dir.path().join("old")).unwrap();
        fs::create_dir_all(&bin).unwrap();
        tool(&bin.join("new.EXE"));
        assert_eq!(
            sh.find_command(OsStr::new("new"), false),
            Some(bin.join("new.EXE"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn trailing_spaces_in_pathext_agree_in_index_and_live_search() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("tool.EXE");
        tool(&bin);
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD); PATHEXT='.EXE  ;.CMD'; hash -f", "test", &fds)
            .unwrap();
        assert_eq!(
            sh.command_parameter(b"tool"),
            Some(word::directory_bytes(&bin))
        );
        assert_eq!(
            platform::probe_directory(dir.path(), OsStr::new("tool"), &sh.environment),
            Some(bin)
        );
    }

    #[test]
    fn only_live_lookups_find_a_file_created_after_filltable() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD); hash -f", "test", &fds).unwrap();
        for name in ["late.EXE", "param.EXE", "equals.EXE"] {
            tool(&dir.path().join(name));
        }
        assert_eq!(
            sh.find_command(OsStr::new("late.EXE"), false),
            Some(dir.path().join("late.EXE"))
        );
        assert_eq!(sh.command_parameter(b"param.EXE"), None);
        sh.evaluate(b"unsetopt hashlistall", "test", &fds).unwrap();
        assert_eq!(
            sh.command_parameter(b"param.EXE"),
            Some(word::directory_bytes(&dir.path().join("param.EXE")))
        );
        assert_eq!(
            sh.evaluate(b"[[ =equals.EXE = */equals.EXE ]]", "test", &fds)
                .unwrap(),
            0
        );
        assert!(sh.command_paths().contains_key(b"late.EXE".as_slice()));
    }

    #[test]
    fn hashdirs_republishes_an_unhashed_executable_on_use() {
        let dir = tempfile::tempdir().unwrap();
        tool(&dir.path().join("sample.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        assert_eq!(
            sh.evaluate(
                b"path=($PWD); setopt hashdirs; hash -f; unhash sample.EXE",
                "test",
                &fds
            )
            .unwrap(),
            0
        );
        assert_eq!(sh.command_parameter(b"sample.EXE"), None);
        sh.find_command(OsStr::new("sample.EXE"), false).unwrap();
        assert!(sh.command_paths().contains_key(b"sample.EXE".as_slice()));
        assert!(sh.command_parameter(b"sample.EXE").is_some());
        sh.evaluate(b"unsetopt hashlistall; unhash sample.EXE", "test", &fds)
            .unwrap();
        assert!(sh.command_parameter(b"sample.EXE").is_some());
        assert!(sh.command_paths().contains_key(b"sample.EXE".as_slice()));
    }

    #[test]
    fn cd_preserves_hashes_and_local_path_restoration_empties_them() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        tool(&dir.path().join("sample.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        for (code, status) in [
            (
                "path=(. $PWD); unsetopt hashlistall; hash -f; hash custom=kept",
                0,
            ),
            ("cd sub", 0),
            ("PATH=missing absent_external", 127),
        ] {
            assert_eq!(sh.evaluate(code.as_bytes(), "test", &fds).unwrap(), status);
            let table = sh.command_paths();
            assert_eq!(table.get(b"custom".as_slice()).unwrap(), b"kept", "{code}");
            assert!(table.contains_key(b"sample.EXE".as_slice()), "{code}");
        }
        for code in [
            "PATH=missing :",
            "path=(missing) :",
            "f() { :; }; PATH=missing f",
        ] {
            sh.evaluate(b"hash custom=kept", "test", &fds).unwrap();
            assert_eq!(sh.evaluate(code.as_bytes(), "test", &fds).unwrap(), 0);
            assert!(
                !sh.command_paths().contains_key(b"custom".as_slice()),
                "{code}"
            );
        }
    }

    #[test]
    fn hash_name_skips_non_executable_files_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("first")).unwrap();
        fs::create_dir(dir.path().join("first/sample.EXE")).unwrap();
        fs::create_dir(dir.path().join("relative")).unwrap();
        tool(&dir.path().join("relative/sample.EXE"));
        fs::write(dir.path().join("first/note.txt"), []).unwrap();
        tool(&dir.path().join("sample.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        assert_eq!(
            sh.evaluate(
                b"path=(relative $PWD/first $PWD); unsetopt hashdirs hashlistall; hash sample.EXE",
                "test",
                &fds
            )
            .unwrap(),
            0
        );
        assert_eq!(
            sh.command_paths().remove(b"sample.EXE".as_slice()),
            Some(word::directory_bytes(&dir.path().join("sample.EXE")))
        );
        assert_eq!(sh.evaluate(b"hash note.txt", "test", &fds).unwrap(), 1);
    }

    #[test]
    fn resolution_falls_back_from_a_stale_explicit_hash() {
        let dir = tempfile::tempdir().unwrap();
        tool(&dir.path().join("sample.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"path=($PWD); hash sample.EXE=missing", "test", &fds)
            .unwrap();
        let out = Arc::new(crate::tests::tempfile().unwrap());
        let io = Descriptors::from([(1, Some(out.clone()))]);
        assert_eq!(
            sh.evaluate(
                b"whence sample.EXE; which sample.EXE; type sample.EXE; type -w sample.EXE",
                "test",
                &io
            )
            .unwrap(),
            0
        );
        use std::io::{Read, Seek};
        let mut bytes = Vec::new();
        (&*out).rewind().unwrap();
        (&*out).read_to_end(&mut bytes).unwrap();
        assert_eq!(
            bytes,
            b"missing\nmissing\nsample.EXE is hashed to missing\nsample.EXE: hashed\n"
        );
        assert_eq!(
            sh.find_command(OsStr::new("sample.EXE"), false),
            Some(dir.path().join("sample.EXE"))
        );
    }

    #[test]
    fn ordinary_resolution_leaves_directory_listings_lazy() {
        let dir = tempfile::tempdir().unwrap();
        tool(&dir.path().join("sample.EXE"));
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"path=($PWD $PWD/later); unsetopt interactive hashdirs",
            "test",
            &fds,
        )
        .unwrap();
        sh.find_command(OsStr::new("sample.EXE"), false).unwrap();
        assert!(
            sh.command_table()
                .as_ref()
                .unwrap()
                .directories
                .iter()
                .all(|d| !d.scanned)
        );
        sh.command_paths();
        assert!(
            sh.command_table()
                .as_ref()
                .unwrap()
                .directories
                .iter()
                .all(|d| d.scanned)
        );
    }
}
