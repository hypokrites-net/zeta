//! Native process boundary. Files, pipes and descriptor duplicates share their
//! kernel offsets. The interpreter never changes the host's cwd or descriptors.
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    fs::File,
    io,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub(crate) mod cap;
#[cfg(feature = "pty-driver")]
#[allow(unsafe_code)]
pub mod suite;
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix;
#[cfg(unix)]
use unix as os;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
#[cfg(windows)]
use windows as os;
mod logins;
// Rust's float_gamma API is still unstable. Use the C math runtime and
// avoid lgamma's shared signgam on Unix.
#[allow(unsafe_code)]
mod math {
    #[cfg_attr(unix, link(name = "m"))]
    unsafe extern "C" {
        fn tgamma(x: f64) -> f64;
        #[cfg(windows)]
        fn lgamma(x: f64) -> f64;
        #[cfg(unix)]
        fn lgamma_r(x: f64, sign: *mut libc::c_int) -> f64;
        fn erf(x: f64) -> f64;
        fn erfc(x: f64) -> f64;
        fn ilogb(x: f64) -> i32;
        fn logb(x: f64) -> f64;
        fn nextafter(x: f64, y: f64) -> f64;
        fn scalbn(x: f64, n: i32) -> f64;
        #[cfg_attr(windows, link_name = "_jn")]
        fn jn(n: i32, x: f64) -> f64;
        #[cfg_attr(windows, link_name = "_yn")]
        fn yn(n: i32, x: f64) -> f64;
    }

    thread_local! {
        /// The sign that the last lgamma left out, C's signgam.
        static SIGN: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    }

    pub(crate) fn gamma(x: f64, logarithmic: bool) -> f64 {
        // SAFETY: all floating-point inputs are accepted and the sign output
        // points to writable storage for the duration of the call.
        unsafe {
            if !logarithmic {
                return tgamma(x);
            }
            let odd = x < 0.0 && x.floor() != x && x.floor() % 2.0 != 0.0;
            SIGN.set(if odd { -1 } else { 1 });
            #[cfg(windows)]
            return lgamma(x);
            #[cfg(unix)]
            return lgamma_r(x, &mut 0);
        }
    }

    pub(crate) fn gamma_sign() -> i64 {
        SIGN.get()
    }

    pub(crate) fn error_function(x: f64, complement: bool) -> f64 {
        // SAFETY: all floating-point inputs are accepted.
        unsafe { if complement { erfc(x) } else { erf(x) } }
    }

    /// The binary exponent as a number and as an integer.
    pub(crate) fn exponent(x: f64) -> (f64, i32) {
        // SAFETY: all floating-point inputs are accepted.
        unsafe { (logb(x), ilogb(x)) }
    }

    pub(crate) fn next_after(x: f64, to: f64) -> f64 {
        // SAFETY: all floating-point inputs are accepted.
        unsafe { nextafter(x, to) }
    }

    /// `x` times two to the power of `n`.
    pub(crate) fn scale(x: f64, n: i32) -> f64 {
        // SAFETY: all inputs are accepted.
        unsafe { scalbn(x, n) }
    }

    /// The Bessel functions of the first kind, or of the second.
    pub(crate) fn bessel(second: bool, order: i32, x: f64) -> f64 {
        // SAFETY: all inputs are accepted.
        unsafe { if second { yn(order, x) } else { jn(order, x) } }
    }
}
pub(crate) use math::{bessel, error_function, exponent, gamma, gamma_sign, next_after, scale};
#[allow(unsafe_code)]
pub(crate) mod pcre;
#[allow(unsafe_code)]
pub(crate) mod readiness;
#[allow(unsafe_code)]
pub(crate) mod socket;

pub(crate) use os::Pty;
pub(crate) use os::{Child, pipe, read_event};
pub(crate) use os::{KeyInput, terminal_input};
pub(crate) use os::{cpu_times, resource_counters};
pub(crate) use os::{xattr_get, xattr_list, xattr_remove, xattr_set};
#[cfg(all(unix, test))]
pub(crate) use unix::SIMULATE_FORK;
#[cfg(unix)]
pub(crate) use unix::stack_left;
#[cfg(unix)]
pub(crate) use unix::{
    apply_deferred_terminal_modes, defer_terminal_modes, take_deferred_terminal_modes,
};
/// Only a copy of the process needs to know.
#[cfg(windows)]
pub(crate) fn stack_left() -> usize {
    0
}
/// Give the tty the user's own modes before a builtin reads it or saves them.
pub(crate) fn user_terminal_modes() {
    #[cfg(unix)]
    unix::apply_deferred_terminal_modes();
}
#[cfg(target_os = "linux")]
pub use unix::account;
#[cfg(unix)]
pub(crate) use unix::limit_hangup;
#[cfg(target_os = "linux")]
pub(crate) use unix::{anonymous_file, lead_group, read_with_fds, send_with_fds, socket_pair};
#[cfg(unix)]
pub(crate) use unix::{
    child_ended, enter_terminal, fork_session, open_terminal, primary_group, reap_copies,
    sync_files,
};
#[cfg(target_os = "linux")]
pub(crate) use unix::{get_limit, set_limit};
#[cfg(windows)]
pub(crate) use windows::{
    MissingInterpreter, chmod, mirror_external_chmod, mkdir, owned, posix_program, process_ended,
    replace_open_file,
};
#[cfg(all(test, windows))]
pub(crate) use windows::{STAMP_QUERIES, TestDrive};
/// The folder of the system's startup files.
#[cfg(unix)]
pub(crate) fn system_files() -> &'static Path {
    Path::new("/etc")
}
#[cfg(windows)]
pub(crate) use windows::{console_closed, system_files};
/// The shell ends on a hangup, but may be waiting for a program that it runs in
/// its own group, as in `$(...)` and `(...)`. When it leads the group, hang up
/// all of it. This runs in the signal handler.
#[cfg(unix)]
pub(crate) fn hang_up_group() {
    unix::hang_up_group();
}
/// The programs of a closed console are told by the system.
#[cfg(windows)]
pub(crate) fn hang_up_group() {}
#[cfg(unix)]
pub(crate) use unix::terminal_gone;
/// `console_closed` tells it here, and before any read ends.
#[cfg(windows)]
pub(crate) fn terminal_gone(_: &File) -> bool {
    false
}
/// Whether the console closed under the shell. A Unix terminal sends HUP.
#[cfg(unix)]
pub(crate) fn console_closed() -> bool {
    false
}
pub(crate) fn ready(file: &File, timeout: std::time::Duration) -> io::Result<bool> {
    Ok(read_event(file, timeout)?.is_some())
}
pub(crate) enum ReadEvent {
    Data,
    Hangup,
    #[cfg(unix)]
    Error,
}
#[cfg(test)]
pub(crate) use logins::FixtureLogins;
pub(crate) use logins::{LoginError, LoginRecord, LoginSource, host_logins};
#[cfg(windows)]
pub(crate) use os::file_rights;
pub(crate) use os::{borrowed_rights, credentials, privileged};
pub(crate) use os::{check_access, file_access, id_name, identity, identity_name, user_groups};
#[cfg(target_os = "linux")]
pub(crate) use unix::lock_whole_file;
#[cfg(unix)]
pub(crate) use unix::{
    ShellTerminal, exit_continuation, fork_continuation, fork_substitution, has_input,
    single_threaded, start_monitor, substitution_fd,
};
#[cfg(windows)]
pub(crate) struct ShellTerminal;
#[cfg(windows)]
pub(crate) fn start_monitor(_interactive: bool) -> io::Result<Option<ShellTerminal>> {
    Ok(current_terminal_modes().map(|_| ShellTerminal))
}
#[cfg(windows)]
pub(crate) use windows::{ancestor_access, check_handle_access, handle_access, handle_owned};
#[cfg(windows)]
pub(crate) use windows::{
    check_history_replacement, create_private_history, private_history, same_history_file,
};
#[cfg(windows)]
pub(crate) use windows::{
    console_key, cooked_input, heed_interrupts, pty_stdio, receive_fd, system_directory,
};
#[cfg(windows)]
pub(crate) use windows::{
    create_cache_dir, create_cache_file, private_acl, private_cache_directory,
};
#[cfg(all(windows, test))]
pub(crate) use windows::{fixture_directory, fixture_directory_acl};
#[derive(Clone, Copy)]
pub(crate) enum Launch<'a> {
    Inherited,
    Group,
    Join(u32),
    Pty(&'a Pty),
}
pub(crate) use os::{
    Foreground, SignalHandlers, TerminalModes, current_terminal_modes, restore_terminal_modes,
    send_signal, set_title, signal_failure,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobState {
    Running,
    #[cfg_attr(windows, allow(dead_code))] // Windows cannot report Unix stops.
    Stopped(i32),
    #[cfg_attr(windows, allow(dead_code))]
    Signaled(i32),
    Done(i32),
}

#[derive(Debug, PartialEq)]
enum ScriptHeader<'a> {
    Shell,
    Interpreter(&'a [u8], Option<&'a [u8]>),
}

fn script_header(bytes: &[u8]) -> Option<ScriptHeader<'_>> {
    if let Some(line) = bytes.strip_prefix(b"#!") {
        let end = line.iter().position(|&b| b == b'\n')?;
        let line = &line[..end];
        let end = line.iter().rposition(|b| !matches!(b, b' ' | b'\t'))? + 1;
        let start = line[..end].iter().position(|&b| b != b' ')?;
        let line = &line[start..end];
        if line.contains(&0) {
            return None;
        }
        let split = line.iter().position(|&b| b == b' ').unwrap_or(line.len());
        return Some(ScriptHeader::Interpreter(
            &line[..split],
            line.get(split + 1..),
        ));
    }
    if let Some(nul) = bytes.iter().position(|&b| b == 0) {
        let end = bytes[..nul].iter().rposition(|&b| b == b'\n')?;
        let complete = &bytes[..end];
        if !complete
            .iter()
            .any(|b| b.is_ascii_lowercase() || matches!(b, b'$' | b'`'))
        {
            return None;
        }
    }
    Some(ScriptHeader::Shell)
}

#[cfg(test)]
#[test]
fn script_fallback_distinguishes_binary_text_and_interpreter_arguments() {
    assert_eq!(
        script_header(b"#!runner -a b\nbody"),
        Some(ScriptHeader::Interpreter(b"runner", Some(b"-a b")))
    );
    assert_eq!(script_header(b"echo done"), Some(ScriptHeader::Shell));
    assert_eq!(
        script_header(b"echo done\n\0data"),
        Some(ScriptHeader::Shell)
    );
    assert_eq!(script_header(b"\x7fELF\0"), None);
    assert_eq!(script_header(b"\x7fELF\n\x01\0"), None);
    assert_eq!(script_header(b"ABC\nlowercase\0"), None);
    assert_eq!(script_header(b"#!truncated"), None);
}

#[cfg(test)]
#[test]
fn shebang_preserves_carriage_returns_tabs_and_argument_spacing() {
    assert_eq!(
        script_header(b"#!/bin/sh\r\n"),
        Some(ScriptHeader::Interpreter(b"/bin/sh\r", None))
    );
    assert_eq!(
        script_header(b"#!  run\tner  -a b \t\n"),
        Some(ScriptHeader::Interpreter(b"run\tner", Some(b" -a b")))
    );
}

impl JobState {
    pub fn exit_status(self) -> Option<i32> {
        match self {
            Self::Done(code) => Some(code),
            Self::Signaled(signal) => Some(128 + signal),
            _ => None,
        }
    }
}

/// Native process ownership and events. Another backend can implement
/// the same interface without changing the shell's job spec or wait logic.
pub(crate) trait JobBackend: Send + Sync {
    fn has_substitution_files(&self) -> bool {
        false
    }
    fn pid(&self) -> u32;
    fn last_pid(&self) -> u32 {
        self.pid()
    }
    fn event(&self, block: bool) -> io::Result<Option<JobState>>;
    fn signal(&self, sig: i32) -> io::Result<()>;
    fn stages(&self) -> Vec<JobStage> {
        vec![]
    }
}
#[derive(Clone)]
pub(crate) struct JobStage {
    pub pid: u32,
    pub text: String,
    pub state: JobState,
}
#[cfg(target_os = "linux")]
pub(crate) use unix::inherited_mask;
#[cfg(windows)]
pub(crate) fn inherited_mask() -> io::Result<u32> {
    Ok(0)
}
#[cfg(windows)]
pub(crate) fn get_limit(_: u32) -> io::Result<[u64; 2]> {
    Ok([u64::MAX; 2])
}
#[cfg(target_os = "linux")]
pub(crate) use unix::locale_info;
#[cfg(windows)]
pub(crate) use windows::{
    end_programs, hold_launches, locale_info, protect_programs, validate_limit,
};

pub(crate) fn local_date(start: u64) -> Option<(i32, i32, i32, i32, i32)> {
    let t = calendar_time(start, false)?;
    Some((
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
    ))
}
pub(crate) fn calendar_time(start: u64, utc: bool) -> Option<libc::tm> {
    calendar_time_signed(start.try_into().ok()?, utc)
}

#[allow(unsafe_code)]
pub(crate) fn calendar_time_signed(start: i64, utc: bool) -> Option<libc::tm> {
    #[allow(clippy::useless_conversion)] // time_t width depends on the target.
    let stamp: libc::time_t = start.try_into().ok()?;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: each reentrant CRT function initializes local on success. The timestamp
    // and destination remain valid for the duration of the call.
    unsafe {
        #[cfg(unix)]
        if (if utc {
            libc::gmtime_r(&stamp, local.as_mut_ptr())
        } else {
            libc::localtime_r(&stamp, local.as_mut_ptr())
        })
        .is_null()
        {
            return None;
        }
        #[cfg(windows)]
        if (if utc {
            libc::gmtime_s(local.as_mut_ptr(), &stamp)
        } else {
            libc::localtime_s(local.as_mut_ptr(), &stamp)
        }) != 0
        {
            return None;
        }
        Some(local.assume_init())
    }
}
/// Format one validated CRT conversion. Unknown conversions can invoke the
/// invalid-parameter handler on Windows, so only pass the supported letters.
#[allow(unsafe_code)]
pub(crate) fn calendar_field(tm: &libc::tm, conversion: char) -> Option<String> {
    if !conversion.is_ascii_alphabetic() {
        return None;
    }
    #[cfg(windows)]
    if !"aAbBcdHIjmMpSUwWxXyYzZ".contains(conversion) {
        return None;
    }
    unsafe extern "C" {
        fn strftime(
            out: *mut libc::c_char,
            size: usize,
            format: *const libc::c_char,
            time: *const libc::tm,
        ) -> usize;
    }
    let format = [b'%', conversion as u8, 0];
    let mut buf = [0u8; 512];
    // SAFETY: tm comes from the CRT, format is NUL-terminated, and the
    // supplied capacity exactly describes the writable buffer.
    let len = unsafe {
        strftime(
            buf.as_mut_ptr().cast(),
            buf.len(),
            format.as_ptr().cast(),
            tm,
        )
    };
    (len > 0).then(|| String::from_utf8_lossy(&buf[..len]).into_owned())
}

type OpenFiles = BTreeMap<i32, Option<Arc<File>>>;

/// The files of a command by descriptor. Every command has a table of its own,
/// and few change it: the copies share one until then.
#[derive(Clone, Default)]
pub(crate) struct Descriptors(Option<Arc<OpenFiles>>);

impl Descriptors {
    pub(crate) fn new() -> Self {
        Self(None)
    }
    /// Let go of the files. The other copies keep theirs.
    pub(crate) fn clear(&mut self) {
        self.0 = None;
    }
}
impl std::ops::Deref for Descriptors {
    type Target = OpenFiles;
    fn deref(&self) -> &OpenFiles {
        static EMPTY: OpenFiles = BTreeMap::new();
        self.0.as_deref().unwrap_or(&EMPTY)
    }
}
impl std::ops::DerefMut for Descriptors {
    fn deref_mut(&mut self) -> &mut OpenFiles {
        Arc::make_mut(self.0.get_or_insert_default())
    }
}
impl FromIterator<(i32, Option<Arc<File>>)> for Descriptors {
    fn from_iter<T: IntoIterator<Item = (i32, Option<Arc<File>>)>>(files: T) -> Self {
        Self(Some(Arc::new(files.into_iter().collect())))
    }
}
impl<const N: usize> From<[(i32, Option<Arc<File>>); N]> for Descriptors {
    fn from(files: [(i32, Option<Arc<File>>); N]) -> Self {
        files.into_iter().collect()
    }
}
impl<'a> IntoIterator for &'a Descriptors {
    type Item = (&'a i32, &'a Option<Arc<File>>);
    type IntoIter = std::collections::btree_map::Iter<'a, i32, Option<Arc<File>>>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl IntoIterator for Descriptors {
    type Item = (i32, Option<Arc<File>>);
    type IntoIter = std::collections::btree_map::IntoIter<i32, Option<Arc<File>>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0
            .map(Arc::unwrap_or_clone)
            .unwrap_or_default()
            .into_iter()
    }
}

/// Reads a regular file byte by byte without a system call for each. Whoever
/// shares the file finds its position after the last byte taken, once this is
/// dropped.
pub(crate) struct ReadAhead<'a> {
    file: &'a File,
    /// Where `bytes` begin in the file.
    start: u64,
    bytes: Vec<u8>,
    used: usize,
}

impl<'a> ReadAhead<'a> {
    /// None for what is no plain file with bytes to come. The files of /proc
    /// have no size, and some give one byte when asked for one.
    pub(crate) fn new(file: &'a File) -> Option<Self> {
        let meta = file.metadata().ok().filter(|meta| meta.is_file())?;
        // There a pipe passes for a file, with a size and a position.
        #[cfg(windows)]
        if !windows::is_disk_file(file) {
            return None;
        }
        let start = io::Seek::stream_position(&mut { file }).ok()?;
        (start < meta.len()).then(|| Self {
            file,
            start,
            bytes: Vec::new(),
            used: 0,
        })
    }

    /// The next byte. None at the end of the file.
    pub(crate) fn byte(&mut self) -> io::Result<Option<u8>> {
        if self.used == self.bytes.len() {
            let size = if self.bytes.is_empty() { 512 } else { 8192 };
            let mut bytes = vec![0; size];
            let start = self.start + self.used as u64;
            #[cfg(unix)]
            let n = std::os::unix::fs::FileExt::read_at(self.file, &mut bytes, start)?;
            #[cfg(windows)]
            let n = std::os::windows::fs::FileExt::seek_read(self.file, &mut bytes, start)?;
            bytes.truncate(n);
            if n == 0 {
                return Ok(None);
            }
            (self.start, self.bytes, self.used) = (start, bytes, 0);
        }
        self.used += 1;
        Ok(Some(self.bytes[self.used - 1]))
    }
}

impl Drop for ReadAhead<'_> {
    fn drop(&mut self) {
        let position = self.start + self.used as u64;
        let _ = io::Seek::seek(&mut self.file, io::SeekFrom::Start(position));
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct FileOpen {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub create: bool,
    pub exclusive: bool,
    pub truncate: bool,
    pub mode: Option<u32>,
}

impl FileOpen {
    pub fn open(&self, path: &Path, environment: &Environment) -> io::Result<File> {
        self.open_with_flags(path, environment, 0)
    }

    pub(crate) fn open_with_flags(
        &self,
        path: &Path,
        environment: &Environment,
        #[cfg(unix)] flags: i32,
        #[cfg(windows)] flags: u32,
    ) -> io::Result<File> {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(self.read)
            .write(self.write)
            .append(self.append)
            .create(self.create)
            .create_new(self.exclusive)
            .truncate(self.truncate);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(flags);
            if let Some(mode) = self.mode {
                opts.mode(mode);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(flags);
        }
        #[cfg(target_os = "linux")]
        if self.create || self.exclusive {
            return environment.with_creation_mask(|fallback| match fallback {
                Some(mask) => unix::masked_open(path, self, &mut opts, mask, flags),
                None => opts.open(path),
            });
        }
        #[cfg(windows)]
        if (self.create || self.exclusive)
            && let Some(mask) = environment.creation_mask
        {
            return windows::masked_open(path, self, mask, flags);
        }
        let _ = environment;
        opts.open(path)
    }
}

#[cfg(test)]
type WorkerProbe = dyn Fn(&[&OsStr], &Path, &Descriptors, &Environment, Launch<'_>) -> io::Result<Child>
    + Send
    + Sync;

// Subshells and upstream pipeline stages inherit a snapshot. Writes are local
// to that shell until it passes the environment block to an external child.
#[derive(Clone, Default)]
pub(crate) struct Environment {
    #[cfg(test)]
    pub(crate) substitution_tty: Option<bool>,
    #[cfg(test)]
    pub(crate) worker_probe: Option<Arc<WorkerProbe>>,
    #[cfg(windows)]
    pub(crate) signal_owners: Vec<u32>,
    #[cfg(windows)]
    pub(crate) launch_slot: Option<Arc<std::sync::OnceLock<Child>>>,
    pub clear_for_exec: bool,
    /// BG_NICE: run the program five steps nicer, below normal on Windows.
    pub lower_priority: bool,
    pub use_default_path: bool,
    pub path_dirs: bool,
    pub preferred_command: Option<PathBuf>,
    #[cfg(unix)]
    pub replace_process: bool,
    /// The directory a program starts in, before the name of it.
    #[cfg(unix)]
    pub directory: Option<Arc<DirectoryAnchor>>,
    values: Arc<BTreeMap<OsString, (OsString, OsString)>>,
    /// The shell's `PATH` when programs do not get it, or another one.
    pub own_path: Option<OsString>,
    /// Bits of the signals that a command starts with as ignored.
    #[cfg(unix)]
    pub ignored_signals: u32,
    /// The same for the shell itself, for the commands of a script.
    #[cfg(unix)]
    pub inherited_ignores: u32,
    /// A job in the background is starting.
    pub background_job: bool,
    #[cfg(unix)]
    pub ignore_interrupt: bool,
    #[cfg(unix)]
    pub ignore_quit: bool,
    #[cfg(unix)]
    pub substitution_dispositions: BTreeMap<i32, bool>,
    #[cfg(any(windows, target_os = "linux"))]
    pub creation_mask: Option<u32>,
    #[cfg(all(test, target_os = "linux"))]
    refuse_mask_isolation: bool,
    #[cfg(all(test, target_os = "linux"))]
    probe_spawn_mask: Option<fn(Option<u32>) -> io::Error>,
    #[cfg(any(windows, target_os = "linux"))]
    pub limits: BTreeMap<u32, [u64; 2]>,
    #[cfg(target_os = "linux")]
    pub limit_worker: Option<PathBuf>,
}
impl Environment {
    #[cfg(windows)]
    pub(crate) fn path_extensions(&self) -> impl Iterator<Item = &str> {
        self.get("PATHEXT")
            .and_then(OsStr::to_str)
            .unwrap_or(".COM;.EXE;.BAT;.CMD")
            .split(';')
            .map(|ext| ext.trim_end_matches(' '))
            .filter(|ext| !ext.is_empty())
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn same_values(&self, other: &Self) -> bool {
        self.limits == other.limits
            && self.own_path == other.own_path
            && (Arc::ptr_eq(&self.values, &other.values) || self.values == other.values)
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.values.values().filter_map(|(name, _)| name.to_str())
    }
    pub fn inherited() -> Self {
        Self {
            #[cfg(test)]
            worker_probe: None,
            #[cfg(test)]
            substitution_tty: None,
            #[cfg(windows)]
            signal_owners: Vec::new(),
            #[cfg(windows)]
            launch_slot: None,
            clear_for_exec: false,
            lower_priority: false,
            use_default_path: false,
            path_dirs: false,
            preferred_command: None,
            #[cfg(unix)]
            replace_process: false,
            #[cfg(unix)]
            directory: None,
            values: Arc::new(Self::imported(env::vars_os())),
            own_path: None,
            #[cfg(unix)]
            ignored_signals: 0,
            #[cfg(unix)]
            inherited_ignores: unix::started_ignoring(),
            background_job: false,
            #[cfg(unix)]
            ignore_interrupt: false,
            #[cfg(unix)]
            ignore_quit: false,
            #[cfg(unix)]
            substitution_dispositions: BTreeMap::new(),
            #[cfg(any(windows, target_os = "linux"))]
            creation_mask: None,
            #[cfg(all(test, target_os = "linux"))]
            refuse_mask_isolation: false,
            #[cfg(all(test, target_os = "linux"))]
            probe_spawn_mask: None,
            #[cfg(any(windows, target_os = "linux"))]
            limits: BTreeMap::new(),
            #[cfg(target_os = "linux")]
            limit_worker: None,
        }
    }
    #[cfg(target_os = "linux")]
    fn with_creation_mask<T: Send>(
        &self,
        operation: impl FnOnce(Option<u32>) -> io::Result<T> + Send,
    ) -> io::Result<T> {
        if let Some(mask) = self.creation_mask {
            return unix::with_creation_mask(
                mask,
                || {
                    #[cfg(test)]
                    if self.refuse_mask_isolation {
                        return Err(io::Error::from_raw_os_error(libc::EPERM));
                    }
                    unix::isolate_fs()
                },
                operation,
            );
        }
        operation(None)
    }
    /// Windows keeps a variable's spelling, and shells started from
    /// PowerShell or Explorer see `Path`. zsh's PATH (tied to `path`) must
    /// still be the parameter `PATH`, so its name is canonical here.
    fn imported(
        vars: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> BTreeMap<OsString, (OsString, OsString)> {
        vars.into_iter()
            .map(|(name, value)| {
                let key = Self::key(&name);
                #[cfg(windows)]
                let name = if key == "PATH" { key.clone() } else { name };
                (key, (name, value))
            })
            .collect()
    }
    fn key(name: &OsStr) -> OsString {
        #[cfg(windows)]
        {
            name.to_ascii_uppercase()
        }
        #[cfg(unix)]
        {
            name.into()
        }
    }
    pub fn get(&self, name: &str) -> Option<&OsStr> {
        self.entry(name).map(|(_, value)| value.as_os_str())
    }
    /// The variable with its name as it is spelled there.
    pub fn entry(&self, name: &str) -> Option<&(OsString, OsString)> {
        #[cfg(windows)]
        let owned = Self::key(OsStr::new(name));
        #[cfg(windows)]
        let key: &OsStr = owned.as_ref();
        #[cfg(unix)]
        let key = OsStr::new(name);
        self.values.get(key)
    }
    /// The `PATH` that commands are looked for in.
    pub(crate) fn lookup_path(&self) -> Option<&OsStr> {
        self.own_path.as_deref().or_else(|| self.get("PATH"))
    }
    pub(crate) fn search_path(&self) -> impl Iterator<Item = PathBuf> {
        self.lookup_path()
            .filter(|value| !value.is_empty())
            .into_iter()
            .flat_map(env::split_paths)
    }
    pub fn set(&mut self, name: &str, value: &OsStr) {
        self.set_entry((name.into(), value.into()));
    }
    pub fn set_entry(&mut self, entry: (OsString, OsString)) {
        let key = Self::key(&entry.0);
        if key == "PATH" {
            self.own_path = None;
        }
        Arc::make_mut(&mut self.values).insert(key, entry);
    }
    pub fn remove(&mut self, name: &str) {
        let key = Self::key(OsStr::new(name));
        if self.values.contains_key(&key) {
            Arc::make_mut(&mut self.values).remove(&key);
        }
    }
    // ARGV0 changes the child's first argument without changing lookup.
    // zsh consumes it before the child sees the exported environment.
    fn child_command<'a>(&'a self, name: &'a OsStr) -> (&'a OsStr, Self) {
        let mut child = self.clone();
        if self.clear_for_exec {
            child.values = Default::default();
        } else {
            child.remove("ARGV0");
        }
        (self.get("ARGV0").unwrap_or(name), child)
    }
    fn entries(&self) -> impl Iterator<Item = OsString> + '_ {
        self.values.values().map(|(k, v)| {
            let mut entry = k.clone();
            entry.push("=");
            entry.push(v);
            entry
        })
    }
}

#[cfg(all(test, windows))]
#[test]
fn windows_environment_uses_one_binding_for_case_variants() {
    let mut parent = Environment::default();
    parent.set("Path", OsStr::new("old"));
    let mut child = parent.clone();
    child.set("PATH", OsStr::new("new"));
    assert_eq!(child.get("path"), Some(OsStr::new("new")));
    assert_eq!(
        child.entries().collect::<Vec<_>>(),
        [OsString::from("PATH=new")]
    );
    child.remove("pAtH");
    assert!(child.get("PATH").is_none());
    assert_eq!(parent.get("PATH"), Some(OsStr::new("old")));
}

#[cfg(test)]
#[test]
fn argv0_is_consumed_only_in_the_child() {
    let mut env = Environment::default();
    let exe = OsStr::new("zeta");
    assert_eq!(env.child_command(exe).0, exe);
    env.set("ARGV0", OsStr::new("sh"));
    let (argzero, child) = env.child_command(exe);
    assert_eq!(argzero, "sh");
    assert_eq!(child.get("ARGV0"), None);
    assert_eq!(env.get("ARGV0"), Some(OsStr::new("sh")));
    env.set("PATH", OsStr::new("lookup-directory"));
    env.clear_for_exec = true;
    let (zero, child) = env.child_command(exe);
    assert_eq!(zero, "sh");
    assert_eq!(child.entries().count(), 0);
    assert_eq!(env.search_path().count(), 1);
}

// Unix wait status exposes eight exit bits. A Windows process returns a DWORD.
pub(crate) fn process_status(code: i32) -> i32 {
    if cfg!(windows) {
        code
    } else {
        i32::from(code as u8)
    }
}

pub(crate) fn inherited() -> io::Result<Descriptors> {
    os::inherited()
}
pub(crate) use os::mirror;
pub use os::own_descriptors;
#[cfg(unix)]
pub(crate) use unix::descriptor_path;

/// Open what an open descriptor leads to, for a name such as /dev/fd/3.
pub(crate) fn reopen(
    file: &File,
    opts: &FileOpen,
    environment: &Environment,
    #[cfg(unix)] flags: i32,
    #[cfg(windows)] _flags: u32,
) -> io::Result<File> {
    #[cfg(unix)]
    {
        unix::reopen(file, opts, environment, flags)
    }
    // Windows has no name to open it by.
    #[cfg(windows)]
    {
        let _ = (opts, environment);
        file.try_clone()
    }
}

/// The directory that a program should start in cannot be entered.
#[derive(Debug)]
#[cfg_attr(windows, allow(dead_code))]
pub(crate) struct LostDirectory(io::Error);
impl std::error::Error for LostDirectory {}
impl std::fmt::Display for LostDirectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cannot enter the current directory: {}",
            crate::system_text(&self.0)
        )
    }
}

/// This program's file, to start workers with. Without /proc the system still
/// knows the name it was started by.
pub(crate) fn own_program() -> Option<PathBuf> {
    let exe = env::current_exe().ok();
    #[cfg(target_os = "linux")]
    let exe = exe.or_else(unix::started_as);
    exe
}

pub(crate) fn directory(path: &Path) -> io::Result<PathBuf> {
    // zsh cd is logical by default. Preserve the spelling of symlinks and
    // remove dot components before passing the absolute cwd to a child.
    // canonicalize() would expose verbatim Windows paths to cmd.exe.
    let mut cwd = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !cwd.metadata()?.is_dir() {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
                cwd.pop();
            }
            _ => cwd.push(part),
        }
    }
    if !cwd.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    #[cfg(unix)]
    unix::check_execute(&cwd)?;
    Ok(cwd)
}

pub(crate) fn file(fds: &Descriptors, fd: i32) -> io::Result<&File> {
    fds.get(&fd)
        .and_then(Option::as_deref)
        .ok_or_else(|| io::Error::other(format!("bad file descriptor: {fd}")))
}

pub(crate) fn is_small_regular_file(file: &File, limit: u64) -> bool {
    #[cfg(windows)]
    if !windows::is_disk_file(file) {
        // A metadata query on a pipe can interfere with a child's reads.
        return false;
    }
    file.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= limit)
}

pub(crate) fn is_open_directory(file: &File) -> bool {
    #[cfg(windows)]
    if !windows::is_disk_file(file) {
        return false;
    }
    file.metadata().is_ok_and(|metadata| metadata.is_dir())
}

/// Launch an interactive executable using the same PTY backend as zpty.
#[cfg(feature = "pty-driver")]
pub fn drive_pty<T>(
    exe: &OsStr,
    cwd: &Path,
    variables: &[(&str, Option<&OsStr>)],
    drive: impl FnOnce(File, &mut File) -> io::Result<T>,
) -> io::Result<T> {
    drive_pty_with_args(exe, &[OsStr::new("-i")], cwd, variables, drive)
}

#[cfg(feature = "pty-driver")]
pub fn drive_pty_with_args<T>(
    exe: &OsStr,
    args: &[&OsStr],
    cwd: &Path,
    variables: &[(&str, Option<&OsStr>)],
    drive: impl FnOnce(File, &mut File) -> io::Result<T>,
) -> io::Result<T> {
    let (console, reader, mut writer) = Pty::open_sized(true, 120, 30)?;
    let mut environment = Environment::inherited();
    for &(key, value) in variables {
        if let Some(v) = value {
            environment.set(key, v);
        } else {
            environment.remove(key);
        }
    }
    let child = spawn(
        exe,
        args,
        cwd,
        &Descriptors::new(),
        &environment,
        Launch::Pty(&console),
    )?;
    let result = drive(reader, &mut writer);
    finish_driver(&child, writer, result, std::time::Duration::from_secs(5))
}

/// A terminal that no process has yet, for the driver of a shell that makes a
/// copy of itself. It hangs up when this is dropped.
#[cfg(all(unix, feature = "pty-driver"))]
pub struct SpareTerminal {
    pub path: PathBuf,
    /// What the terminal shows, and what is typed.
    pub screen: File,
    pub keys: File,
    // The terminal keeps its modes, and reading the screen waits.
    _line: File,
}
#[cfg(all(unix, feature = "pty-driver"))]
impl SpareTerminal {
    pub fn open() -> io::Result<Self> {
        use std::os::unix::ffi::OsStrExt;
        let (line, screen, keys) = Pty::open_sized(true, 120, 30)?;
        let path = PathBuf::from(OsStr::from_bytes(line.0.as_bytes()));
        Ok(Self {
            _line: open_terminal(&path)?,
            path,
            screen,
            keys,
        })
    }
}

#[cfg(feature = "pty-driver")]
fn finish_driver<T>(
    child: &dyn JobBackend,
    mut input: impl io::Write,
    result: io::Result<T>,
    timeout: std::time::Duration,
) -> io::Result<T> {
    if result.is_err() {
        // The benchmark may have failed in the middle of an edit. Cancel the
        // partial line before asking the interactive shell to exit.
        let _ = input.write_all(b"\x03exit 1\r");
    }
    // Keep input open while the shell works through its last request. Closing
    // a ConPTY input pipe hangs up the console, discarding queued input, so a
    // close right after the final line raced it (status 130).
    let mut input = Some(input);
    let deadline = std::time::Instant::now() + timeout;
    let mut late = false;
    loop {
        if let Some(status) = child.event(false)?.and_then(JobState::exit_status) {
            return result.and_then(|value| {
                if late {
                    Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "shell exit was delayed",
                    ))
                } else if status == 0 {
                    Ok(value)
                } else {
                    Err(io::Error::other(format!(
                        "shell exited with status {status}"
                    )))
                }
            });
        }
        if !late && std::time::Instant::now() >= deadline {
            // Retain ownership and let the reader drain until the shell and
            // its children have acknowledged exit, even after the deadline.
            // Now close input, so a shell still reading sees end of input.
            late = true;
            drop(input.take());
            eprintln!("PTY shutdown timed out, waiting for PID {}", child.pid());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(all(test, feature = "pty-driver"))]
#[test]
fn pty_driver_keeps_input_open_until_exit_or_deadline_without_force() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct Delayed {
        closed: AtomicBool,
        requested: AtomicBool,
        events: AtomicUsize,
    }
    struct Input<'a>(&'a Delayed);
    impl io::Write for Input<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert_eq!(bytes, b"\x03exit 1\r");
            self.0.requested.store(true, Ordering::SeqCst);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Drop for Input<'_> {
        fn drop(&mut self) {
            self.0.closed.store(true, Ordering::SeqCst);
        }
    }
    impl JobBackend for Delayed {
        fn pid(&self) -> u32 {
            1
        }
        fn signal(&self, _: i32) -> io::Result<()> {
            panic!("unexpected termination")
        }
        fn event(&self, _: bool) -> io::Result<Option<JobState>> {
            // The first poll comes before the deadline: input must still be
            // open, so the shell can read its queued exit request.
            let polled = self.events.fetch_add(1, Ordering::SeqCst);
            assert_eq!(self.closed.load(Ordering::SeqCst), polled == 1);
            Ok((polled == 1).then_some(JobState::Done(0)))
        }
    }
    for (result, expected) in [
        (Ok(()), io::ErrorKind::TimedOut),
        (
            Err(io::Error::other("driver failure")),
            io::ErrorKind::Other,
        ),
    ] {
        let job = Delayed {
            closed: false.into(),
            requested: false.into(),
            events: 0.into(),
        };
        let failed = result.is_err();
        let error =
            finish_driver(&job, Input(&job), result, std::time::Duration::ZERO).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert_eq!(job.requested.load(Ordering::SeqCst), failed);
        assert_eq!(job.events.load(Ordering::SeqCst), 2);
    }
}

pub(crate) fn spawn(
    name: &OsStr,
    args: &[&OsStr],
    cwd: &Path,
    fds: &Descriptors,
    environment: &Environment,
    launch: Launch<'_>,
) -> io::Result<Child> {
    #[cfg(test)]
    if let Some(probe) = &environment.worker_probe {
        return probe(args, cwd, fds, environment, launch);
    }
    if name.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let (argzero, child_environment) = environment.child_command(name);
    let mut denied = None;
    // Keep argv[0] and the normal permission/error fallback when trying the
    // hashed location. Defer allocating PATH/PATHEXT candidates until needed.
    let preferred = environment.preferred_command.as_ref();
    let fallback = std::iter::once_with(|| paths(name, cwd, environment))
        .flatten()
        .filter(|p| Some(p) != preferred);
    for candidate in preferred.cloned().into_iter().chain(fallback) {
        match candidate.metadata() {
            Ok(meta) if !meta.is_file() => {
                denied = Some(io::ErrorKind::PermissionDenied.into());
                continue;
            }
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    || e.kind() == io::ErrorKind::NotADirectory
                    // A folder in PATH that no name on Windows can be.
                    || cfg!(windows)
                        && e.kind() == io::ErrorKind::InvalidFilename
                        && Path::new(name).file_name() == Some(name) =>
            {
                continue;
            }
            Err(e) => {
                denied = Some(e);
                continue;
            }
            Ok(_) => {}
        }
        #[cfg(unix)]
        if environment.replace_process && !executable(&candidate, environment) {
            denied = Some(io::ErrorKind::PermissionDenied.into());
            continue;
        }
        #[cfg(target_os = "linux")]
        if !environment.limits.is_empty() {
            if !executable(&candidate, environment) {
                denied = Some(io::ErrorKind::PermissionDenied.into());
                continue;
            }
            let worker = environment
                .limit_worker
                .as_ref()
                .ok_or_else(|| io::Error::other("resource limits require a zeta worker"))?;
            let limits = environment
                .limits
                .iter()
                .map(|(id, [soft, hard])| format!("{id},{soft},{hard}"))
                .collect::<Vec<_>>()
                .join(";");
            let ids = crate::privileges::ids_text();
            let mut wrapped = vec![
                OsStr::new("--zeta-limited-exec"),
                OsStr::new(&ids),
                OsStr::new(&limits),
                candidate.as_os_str(),
                argzero,
            ];
            wrapped.extend_from_slice(args);
            return os::spawn(
                worker,
                worker.as_os_str(),
                &wrapped,
                cwd,
                fds,
                &child_environment,
                environment,
                launch,
            );
        }
        match os::spawn(
            &candidate,
            argzero,
            args,
            cwd,
            fds,
            &child_environment,
            environment,
            launch,
        ) {
            Ok(child) => return Ok(child),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => denied = Some(e),
            Err(e) => return Err(e),
        }
    }
    #[cfg(windows)]
    if denied.is_none() && posix_program(name).is_some() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            MissingInterpreter(name.to_string_lossy().into_owned()),
        ));
    }
    Err(denied.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
}

fn command_directories(name: &OsStr, cwd: &Path, environment: &Environment) -> Vec<PathBuf> {
    let path = Path::new(name);
    let explicit = path.components().count() > 1
        || name.as_encoded_bytes().contains(&b'/')
        || cfg!(windows) && name.as_encoded_bytes().contains(&b'\\');
    if explicit
        && !(environment.path_dirs
            && matches!(
                path.components().next(),
                Some(std::path::Component::Normal(_))
            ))
    {
        return vec![cwd.to_owned()];
    }
    let mut dirs: Vec<_> = if environment.use_default_path {
        // The Unix utility path is independent of the shell's PATH. On
        // Windows use the executable search path inherited by the host.
        #[cfg(unix)]
        let default = OsString::from("/bin:/usr/bin");
        #[cfg(windows)]
        let default = env::var_os("PATH").unwrap_or_default();
        env::split_paths(&default)
            .filter(|dir| dir.is_absolute())
            .collect()
    } else {
        environment.search_path().map(|dir| cwd.join(dir)).collect()
    };
    if explicit {
        dirs.retain(|dir| dir != cwd);
        dirs.insert(0, cwd.to_owned());
    }
    dirs
}

pub fn paths(name: &OsStr, cwd: &Path, environment: &Environment) -> Vec<PathBuf> {
    #[cfg(windows)]
    if let Some(program) = windows::posix_program(name) {
        return windows::posix_command(program, cwd, environment)
            .into_iter()
            .collect();
    }
    command_directories(name, cwd, environment)
        .into_iter()
        .flat_map(|dir| os::candidates(dir.join(name), environment))
        .collect()
}

#[cfg(test)]
#[test]
fn bare_commands_require_a_search_path() {
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path();
    let name = OsStr::new("tool");
    let mut env = Environment::default();
    let filename = if cfg!(windows) { "tool.EXE" } else { "tool" };
    assert!(paths(name, cwd, &env).is_empty());
    env.set("PATH", OsStr::new(""));
    assert!(paths(name, cwd, &env).is_empty());
    assert!(paths(OsStr::new("./tool"), cwd, &env).contains(&cwd.join(filename)));
    let bin = cwd.join("bin");
    env.set("PATH", bin.as_os_str());
    assert!(
        paths(name, cwd, &env)
            .iter()
            .all(|p| p.parent() == Some(bin.as_path()))
    );
    assert!(paths(name, cwd, &env).contains(&bin.join(filename)));
    env.set("PATH", OsStr::new("."));
    assert!(paths(name, cwd, &env).contains(&cwd.join(filename)));
}

#[cfg(test)]
thread_local! { pub(crate) static PATH_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub(crate) fn probe_directory(dir: &Path, name: &OsStr, env: &Environment) -> Option<PathBuf> {
    #[cfg(test)]
    PATH_PROBES.set(PATH_PROBES.get() + 1);
    #[cfg(windows)]
    {
        windows::probe_directory(dir, name, env)
    }
    #[cfg(unix)]
    {
        let path = dir.join(name);
        (path.is_file() && executable(&path, env)).then_some(path)
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) use os::DirectoryWatch;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use unix::UNWATCHED;
#[cfg(target_os = "linux")]
pub(crate) use unix::{directory_settled, directory_stamp, stamped_volume};
#[cfg(windows)]
pub(crate) use windows::{directory_stamp, stamped_volume};
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) struct DirectoryWatch;
#[cfg(not(any(windows, target_os = "linux")))]
impl DirectoryWatch {
    pub(crate) fn listing(_: &Path) -> Option<(Arc<Self>, std::fs::ReadDir)> {
        None
    }
    pub(crate) fn changed(&self) -> bool {
        true
    }
}

pub(crate) fn hash_executable(name: &OsStr, env: &Environment) -> Option<PathBuf> {
    env.search_path()
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| os::candidates(dir.join(name), env))
        .find(|path| path.is_file() && executable(path, env))
}

pub(crate) fn find_executable(
    name: &OsStr,
    cwd: &Path,
    environment: &Environment,
) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        windows::find_executable(name, cwd, environment)
    }
    #[cfg(unix)]
    {
        if !environment.use_default_path && Path::new(name).file_name() == Some(name) {
            return environment
                .search_path()
                .map(|dir| cwd.join(dir).join(name))
                .find(|path| path.is_file() && executable(path, environment));
        }
        paths(name, cwd, environment)
            .into_iter()
            .find(|p| p.is_file() && executable(p, environment))
    }
}

pub fn executable(path: &Path, _environment: &Environment) -> bool {
    #[cfg(unix)]
    {
        unix::check_execute(path).is_ok()
    }
    #[cfg(windows)]
    {
        path.is_dir()
            || path.is_file()
                && (path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
                    _environment
                        .path_extensions()
                        .any(|item| ext.eq_ignore_ascii_case(item.trim_start_matches('.')))
                }) || windows::marked(path))
    }
}

pub fn user_home(name: &[u8]) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        unix::user_home(name)
    }
    #[cfg(windows)]
    {
        let user = env::var_os("USERNAME")?;
        user.as_encoded_bytes()
            .eq_ignore_ascii_case(name)
            .then(|| env::var_os("USERPROFILE"))
            .flatten()
            .map(|s| s.as_encoded_bytes().to_vec())
    }
}

/// Users and their home directories. Windows resolves the current user only,
/// as `~name` does.
pub(crate) fn user_homes() -> std::collections::BTreeMap<Vec<u8>, Vec<u8>> {
    #[cfg(unix)]
    {
        unix::user_homes()
    }
    #[cfg(windows)]
    {
        env::var_os("USERNAME")
            .map(|name| name.as_encoded_bytes().to_vec())
            .and_then(|name| Some((user_home(&name)?, name)))
            .map(|(home, name)| (name, home))
            .into_iter()
            .collect()
    }
}

pub fn physical_directory(path: &Path) -> io::Result<PathBuf> {
    // Win32 folds ".." before opening the path. Resolve each preceding
    // directory first so link/.. reaches the parent of the link target.
    #[cfg(windows)]
    if path.components().any(|part| part == Component::ParentDir) {
        let mut resolved = PathBuf::new();
        for part in path.components() {
            if part == Component::ParentDir {
                resolved = physical_path(&resolved)?;
                if !resolved.metadata()?.is_dir() {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
                resolved.pop();
            } else {
                resolved.push(part);
            }
        }
        return directory(&physical_path(&resolved)?);
    }
    directory(&physical_path(path)?)
}
pub(crate) fn physical_path(path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    #[cfg(windows)]
    let path = if let Some(s) = path.to_str() {
        if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else {
            PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(s))
        }
    } else {
        path
    };
    Ok(path)
}

#[cfg(all(test, windows))]
#[test]
fn inherited_path_takes_its_canonical_name_whatever_the_spelling() {
    let values = Environment::imported([
        (OsString::from("Path"), OsString::from(r"C:\bin")),
        (OsString::from("Temp"), OsString::from(r"C:\tmp")),
    ]);
    assert_eq!(
        values[OsStr::new("PATH")],
        (OsString::from("PATH"), OsString::from(r"C:\bin"))
    );
    // Other names keep their spelling; only zsh's tied PATH is canonical.
    assert_eq!(values[OsStr::new("TEMP")].0, OsString::from("Temp"));
}

/// The directory the shell last entered, held open so it can be found again
/// after it was renamed under the shell (zsh's chdir(dest) relative to the
/// process's real working directory, then getcwd()).
#[derive(Debug)]
pub(crate) enum DirectoryAnchor {
    Open(std::fs::File),
    /// Unit tests stand in for a rename without touching the filesystem.
    #[cfg(test)]
    Moved(PathBuf),
}

impl DirectoryAnchor {
    pub(crate) fn open(path: &Path) -> Option<Self> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // A directory can be entered without the right to list it.
            #[cfg(target_os = "linux")]
            options.custom_flags(libc::O_DIRECTORY | libc::O_PATH);
            #[cfg(not(target_os = "linux"))]
            options.custom_flags(libc::O_DIRECTORY);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options
                .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS);
        }
        options.open(path).ok().map(Self::Open)
    }

    /// Where the anchored directory is now.
    pub(crate) fn locate(&self) -> io::Result<PathBuf> {
        match self {
            #[cfg(test)]
            Self::Moved(path) => Ok(path.clone()),
            Self::Open(file) => locate_open_directory(file),
        }
    }

    #[cfg(unix)]
    pub(crate) fn descriptor(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        match self {
            #[cfg(test)]
            Self::Moved(_) => None,
            Self::Open(file) => Some(file.as_raw_fd()),
        }
    }

    /// A path to the directory when `name`, by which it was entered, no longer
    /// leads there: another program renamed or removed it.
    #[cfg(target_os = "linux")]
    pub(crate) fn moved_from(&self, name: &Path) -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        let place = self.locate().ok()?;
        if place == name {
            return None;
        }
        let fd = self.descriptor()?;
        let itself = PathBuf::from(format!("/proc/{}/fd/{fd}", std::process::id()));
        let identity = |path: &Path| path.metadata().ok().map(|m| (m.dev(), m.ino()));
        let directory = identity(&itself)?;
        if identity(name) == Some(directory) {
            return None;
        }
        // A removed directory has no name, but can still be looked at.
        Some(if identity(&place) == Some(directory) {
            place
        } else {
            itself
        })
    }
}

#[cfg(target_os = "linux")]
fn locate_open_directory(file: &std::fs::File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(windows)]
pub(crate) use windows::open_file_path;
#[cfg(windows)]
use windows::open_file_path as locate_open_directory;

#[cfg(all(unix, not(target_os = "linux")))]
fn locate_open_directory(_file: &std::fs::File) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}
