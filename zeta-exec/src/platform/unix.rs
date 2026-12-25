use super::*;
use crate::privileges::{Credentials, Ids, User};
#[cfg(target_os = "linux")]
mod mask;
#[cfg(target_os = "linux")]
pub(crate) use mask::inherited_mask;
#[cfg(target_os = "linux")]
pub(super) use mask::masked_open;
/// How far this thread's stack can still grow, 0 if nobody knows.
pub(crate) fn stack_left() -> usize {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: the attributes are initialized by the first call and freed
        // once. The system only fills in the address and the size.
        unsafe {
            let mut attr = MaybeUninit::uninit();
            if libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()) != 0 {
                return 0;
            }
            let (mut lowest, mut size) = (ptr::null_mut(), 0);
            let known = libc::pthread_attr_getstack(attr.as_ptr(), &mut lowest, &mut size);
            libc::pthread_attr_destroy(attr.as_mut_ptr());
            let here = ptr::from_ref(&size).addr();
            if known == 0 {
                here.saturating_sub(lowest.addr())
            } else {
                0
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    0
}
mod second_terminal;
pub(crate) use second_terminal::{
    child_ended, enter_terminal, fork_session, open_terminal, reap_copies,
};

#[cfg(target_os = "linux")]
pub(super) fn isolate_fs() -> io::Result<()> {
    if unsafe { libc::unshare(libc::CLONE_FS) } < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(super) fn with_creation_mask<T: Send>(
    mask: u32,
    isolate: impl FnOnce() -> io::Result<()> + Send,
    operation: impl FnOnce(Option<u32>) -> io::Result<T> + Send,
) -> io::Result<T> {
    // umask belongs to the filesystem context shared by ordinary threads.
    // Isolate just this open or spawn so parallel shells keep their own mask.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                // SAFETY: neither call takes pointers. Once unshare succeeds,
                // changing this thread's mask cannot affect the embedding process.
                if let Err(err) = isolate() {
                    return match err.raw_os_error() {
                        Some(libc::EPERM | libc::EACCES | libc::ENOSYS) => operation(Some(mask)),
                        _ => Err(err),
                    };
                }
                unsafe {
                    libc::umask(mask);
                }
                operation(None)
            })?
            .join()
            .expect("filesystem operation panicked")
    })
}
use std::{
    ffi::{CStr, CString},
    mem::MaybeUninit,
    os::unix::{
        ffi::OsStrExt,
        io::{AsRawFd, FromRawFd, OwnedFd},
    },
    ptr,
};

#[cfg(target_os = "linux")]
pub(crate) fn locale_info(env: &Environment) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut result = BTreeMap::new();
    for (category, mask, items) in [
        (
            "LC_CTYPE",
            libc::LC_CTYPE_MASK,
            &[("CODESET", libc::CODESET)][..],
        ),
        (
            "LC_TIME",
            libc::LC_TIME_MASK,
            &[
                ("D_T_FMT", libc::D_T_FMT),
                ("D_FMT", libc::D_FMT),
                ("T_FMT", libc::T_FMT),
                ("T_FMT_AMPM", libc::T_FMT_AMPM),
                ("AM_STR", libc::AM_STR),
                ("PM_STR", libc::PM_STR),
                ("ABDAY_1", libc::ABDAY_1),
                ("ABDAY_2", libc::ABDAY_2),
                ("ABDAY_3", libc::ABDAY_3),
                ("ABDAY_4", libc::ABDAY_4),
                ("ABDAY_5", libc::ABDAY_5),
                ("ABDAY_6", libc::ABDAY_6),
                ("ABDAY_7", libc::ABDAY_7),
                ("DAY_1", libc::DAY_1),
                ("DAY_2", libc::DAY_2),
                ("DAY_3", libc::DAY_3),
                ("DAY_4", libc::DAY_4),
                ("DAY_5", libc::DAY_5),
                ("DAY_6", libc::DAY_6),
                ("DAY_7", libc::DAY_7),
                ("ABMON_1", libc::ABMON_1),
                ("ABMON_2", libc::ABMON_2),
                ("ABMON_3", libc::ABMON_3),
                ("ABMON_4", libc::ABMON_4),
                ("ABMON_5", libc::ABMON_5),
                ("ABMON_6", libc::ABMON_6),
                ("ABMON_7", libc::ABMON_7),
                ("ABMON_8", libc::ABMON_8),
                ("ABMON_9", libc::ABMON_9),
                ("ABMON_10", libc::ABMON_10),
                ("ABMON_11", libc::ABMON_11),
                ("ABMON_12", libc::ABMON_12),
                ("MON_1", libc::MON_1),
                ("MON_2", libc::MON_2),
                ("MON_3", libc::MON_3),
                ("MON_4", libc::MON_4),
                ("MON_5", libc::MON_5),
                ("MON_6", libc::MON_6),
                ("MON_7", libc::MON_7),
                ("MON_8", libc::MON_8),
                ("MON_9", libc::MON_9),
                ("MON_10", libc::MON_10),
                ("MON_11", libc::MON_11),
                ("MON_12", libc::MON_12),
                ("ERA", libc::ERA),
                ("ERA_D_FMT", libc::ERA_D_FMT),
                ("ERA_D_T_FMT", libc::ERA_D_T_FMT),
                ("ERA_T_FMT", libc::ERA_T_FMT),
                ("ALT_DIGITS", libc::ALT_DIGITS),
            ][..],
        ),
        (
            "LC_NUMERIC",
            libc::LC_NUMERIC_MASK,
            &[("RADIXCHAR", libc::RADIXCHAR), ("THOUSEP", libc::THOUSEP)][..],
        ),
        (
            "LC_MESSAGES",
            libc::LC_MESSAGES_MASK,
            &[("YESEXPR", libc::YESEXPR), ("NOEXPR", libc::NOEXPR)][..],
        ),
        (
            "LC_MONETARY",
            libc::LC_MONETARY_MASK,
            &[("CRNCYSTR", libc::CRNCYSTR)][..],
        ),
    ] {
        let name = ["LC_ALL", category, "LANG"]
            .into_iter()
            .find_map(|key| env.get(key).filter(|n| !n.is_empty()))
            .unwrap_or_else(|| OsStr::new("C"));
        // SAFETY: this locale belongs to this call. Copy every returned C string
        // before freeing it. No process-wide locale is changed.
        unsafe {
            let locale = CString::new(name.as_bytes())
                .ok()
                .map(|c| libc::newlocale(mask, c.as_ptr(), ptr::null_mut()))
                .filter(|l| !l.is_null())
                .unwrap_or_else(|| libc::newlocale(mask, c"C".as_ptr(), ptr::null_mut()));
            if locale.is_null() {
                continue;
            }
            for &(name, item) in items {
                let value = libc::nl_langinfo_l(item, locale);
                if !value.is_null() {
                    result.insert(
                        name.as_bytes().to_vec(),
                        CStr::from_ptr(value).to_bytes().to_vec(),
                    );
                }
            }
            libc::freelocale(locale);
        }
    }
    result
}

mod standard;
pub(crate) use standard::mirror;
pub use standard::own_descriptors;

const DESCRIPTOR_DIRECTORY: &str = "/proc/self/fd";

fn open_descriptors() -> io::Result<Vec<i32>> {
    Ok(descriptors_in(Path::new(DESCRIPTOR_DIRECTORY)))
}

/// The open descriptors of this process, which `directory` lists. A system
/// where /proc is not mounted is asked for each number.
fn descriptors_in(directory: &Path) -> Vec<i32> {
    let listed = std::fs::read_dir(directory).and_then(|entries| {
        entries
            .map(|entry| Ok(entry?.file_name().to_str().and_then(|s| s.parse().ok())))
            .filter_map(io::Result::transpose)
            .collect()
    });
    listed.unwrap_or_else(|_| {
        const MOST: libc::c_long = 4096;
        // SAFETY: neither call takes a pointer. F_GETFD fails for a number
        // that is not open.
        let limit = match unsafe { libc::sysconf(libc::_SC_OPEN_MAX) } {
            ..=0 => MOST,
            limit => limit.min(MOST),
        };
        (0..limit as i32)
            .filter(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0)
            .collect()
    })
}

pub(super) fn inherited() -> io::Result<Descriptors> {
    standard::table(open_descriptors()?)
}

/// The name this program was started by, from the start of the process on.
#[cfg(target_os = "linux")]
pub(super) fn started_as() -> Option<PathBuf> {
    // SAFETY: AT_EXECFN is a C string that lives as long as the process.
    let name = unsafe {
        let name = libc::getauxval(libc::AT_EXECFN) as *const libc::c_char;
        if name.is_null() {
            return None;
        }
        CStr::from_ptr(name)
    };
    let path = Path::new(OsStr::from_bytes(name.to_bytes()));
    let path = std::path::absolute(path).ok()?;
    path.is_file().then_some(path)
}

fn duplicate(fd: i32, min: i32) -> io::Result<OwnedFd> {
    // SAFETY: the kernel returns a fresh fd, owned exactly once on success.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, min) };
    if copy < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(copy) })
    }
}

pub(crate) fn substitution_fd(file: &File, descriptors: &Descriptors) -> io::Result<File> {
    let highest = descriptors.keys().next_back().copied().unwrap_or(2);
    let min = highest
        .checked_add(1)
        .ok_or_else(|| io::Error::from_raw_os_error(libc::EMFILE))?;
    duplicate(file.as_raw_fd(), min.max(10)).map(File::from)
}

/// A path to the file that is open as `file`, in this process.
pub(crate) fn descriptor_path(file: &File) -> PathBuf {
    let directory = if cfg!(target_os = "linux") {
        DESCRIPTOR_DIRECTORY
    } else {
        "/dev/fd"
    };
    format!("{directory}/{}", file.as_raw_fd()).into()
}

/// Open the file of `file` again: with its own position, and truncated if
/// `opts` say so, as opening /dev/fd/N does.
pub(super) fn reopen(
    file: &File,
    opts: &FileOpen,
    environment: &Environment,
    flags: i32,
) -> io::Result<File> {
    // It exists: neither a mode nor the mask counts.
    let opts = FileOpen {
        create: false,
        exclusive: false,
        mode: None,
        ..*opts
    };
    opts.open_with_flags(&descriptor_path(file), environment, flags)
}

pub(crate) fn pipe() -> io::Result<(File, File)> {
    let (r, w) = io::pipe()?;
    Ok((File::from(OwnedFd::from(r)), File::from(OwnedFd::from(w))))
}

/// A connected stream socket pair: a control channel that can also carry
/// descriptors (the reader end first, as with `pipe`).
#[cfg(target_os = "linux")]
pub(crate) fn socket_pair() -> io::Result<(File, File)> {
    let (r, w) = std::os::unix::net::UnixStream::pair()?;
    Ok((File::from(OwnedFd::from(r)), File::from(OwnedFd::from(w))))
}

/// An unnamed file in memory, closed on exec unless a spawn maps it.
#[cfg(target_os = "linux")]
pub(crate) fn anonymous_file() -> io::Result<File> {
    // SAFETY: the name is NUL-terminated; a returned fd is owned once.
    let fd = unsafe { libc::memfd_create(c"zeta-standby".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

// The most descriptors one control message carries.
#[cfg(target_os = "linux")]
pub(crate) const MAX_PASSED_FDS: usize = 64;

/// Write all of `bytes` to a socket, attaching `fds` to the first chunk.
#[cfg(target_os = "linux")]
pub(crate) fn send_with_fds(socket: &File, bytes: &[u8], fds: &[i32]) -> io::Result<()> {
    if fds.is_empty() {
        return io::Write::write_all(&mut &*socket, bytes);
    }
    if fds.len() > MAX_PASSED_FDS || bytes.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let size = std::mem::size_of_val(fds) as u32;
    let space = unsafe { libc::CMSG_SPACE(size) } as usize;
    let mut control = vec![0u8; space];
    let mut iov = libc::iovec {
        iov_base: bytes.as_ptr() as *mut _,
        iov_len: bytes.len(),
    };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = space as _;
    // SAFETY: the control buffer has room for one header and `fds`.
    let sent = unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(size) as _;
        ptr::copy_nonoverlapping(fds.as_ptr(), libc::CMSG_DATA(cmsg).cast(), fds.len());
        loop {
            let n = libc::sendmsg(socket.as_raw_fd(), &msg, libc::MSG_NOSIGNAL);
            if n >= 0 {
                break n as usize;
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    };
    io::Write::write_all(&mut &*socket, &bytes[sent..])
}

/// Read a control stream to its end, with every descriptor sent along with
/// it, in order. A file or pipe carries bytes only.
#[cfg(target_os = "linux")]
pub(crate) fn read_with_fds(source: &File, limit: u64) -> io::Result<(Vec<u8>, Vec<File>)> {
    let mut bytes = Vec::new();
    let mut fds = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let space = unsafe { libc::CMSG_SPACE((MAX_PASSED_FDS * 4) as u32) } as usize;
    let mut control = vec![0u8; space];
    loop {
        let mut iov = libc::iovec {
            iov_base: chunk.as_mut_ptr().cast(),
            iov_len: chunk.len(),
        };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let n = unsafe { libc::recvmsg(source.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if n < 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::ENOTSOCK) if bytes.is_empty() && fds.is_empty() => {
                    return Ok((zeta_lex::read_bounded(source, limit)?, fds));
                }
                _ => return Err(e),
            }
        }
        // SAFETY: the kernel filled msg_control; each SCM_RIGHTS entry holds
        // descriptors now owned by this process.
        unsafe {
            let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
            while !cmsg.is_null() {
                if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(cmsg).cast::<i32>();
                    let count = ((*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4;
                    for i in 0..count {
                        fds.push(File::from_raw_fd(ptr::read_unaligned(data.add(i))));
                    }
                }
                cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
            }
        }
        if msg.msg_flags & libc::MSG_CTRUNC != 0 {
            return Err(io::Error::other(
                "too many descriptors in a control message",
            ));
        }
        if n == 0 {
            return Ok((bytes, fds));
        }
        bytes.extend_from_slice(&chunk[..n as usize]);
        if bytes.len() as u64 > limit {
            return Err(io::Error::other("control stream too large"));
        }
    }
}

pub(super) fn candidates(path: PathBuf, _: &Environment) -> Vec<PathBuf> {
    vec![path]
}
fn cstr(s: &OsStr) -> io::Result<CString> {
    Ok(CString::new(s.as_bytes())?)
}
pub(super) fn check_execute(path: &Path) -> io::Result<()> {
    check_mode(path, libc::X_OK)
}
pub(crate) fn check_access(path: &Path, write: bool) -> io::Result<()> {
    check_mode(path, if write { libc::W_OK } else { libc::R_OK })
}
fn check_mode(path: &Path, mode: i32) -> io::Result<()> {
    let path = cstr(path.as_os_str())?;
    // SAFETY: path is NUL-terminated for the duration of faccessat.
    if unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), mode, libc::AT_EACCESS) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[test]
fn access_predicates_check_special_files_without_opening_them() {
    use std::os::unix::{fs::PermissionsExt, net::UnixDatagram};

    let dir = tempfile::tempdir().unwrap();
    // Like a FIFO, this node has independent access bits. Unlike a FIFO an
    // accidental data open fails immediately, so a regression cannot hang CI.
    let path = dir.path().join("socket");
    let _socket = UnixDatagram::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    assert_eq!(sh.evaluate(b"test -r socket", "test", &fds).unwrap(), 0);
    assert_eq!(sh.evaluate(b"[[ -w socket ]]", "test", &fds).unwrap(), 0);
    // A write bit for others does not grant the owner access.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o002)).unwrap();
    if identity("EUID") != 0 {
        assert_eq!(sh.evaluate(b"test -w socket", "test", &fds).unwrap(), 1);
    }
}
fn check(rc: i32) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(rc))
    }
}

struct Actions(libc::posix_spawn_file_actions_t);
impl Drop for Actions {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawn_file_actions_destroy(&mut self.0);
        }
    }
}
struct Attributes(libc::posix_spawnattr_t);
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawnattr_destroy(&mut self.0);
        }
    }
}

struct ScriptCommand {
    path: CString,
    searched_path: Option<CString>,
    argv: Vec<CString>,
    shebang: bool,
}

impl ScriptCommand {
    fn prepare(script: &Path, args: &[&OsStr], cwd: &Path, search: &Environment) -> Option<Self> {
        use std::{io::Read, os::unix::fs::OpenOptionsExt};
        let mut file = File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(script)
            .ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = [0u8; 128];
        let count = file.read(&mut bytes).ok()?;
        let header = script_header(&bytes[..count])?;
        let (path, zero, arg, searched_path) = match header {
            ScriptHeader::Shell => (OsStr::new("/bin/sh"), OsStr::new("sh"), None, None),
            ScriptHeader::Interpreter(name, arg) => {
                let name = OsStr::from_bytes(name);
                let searched_path = if name.as_bytes().contains(&b'/') {
                    None
                } else {
                    paths(name, cwd, search)
                        .into_iter()
                        .find(|p| p.is_file() && check_execute(p).is_ok())
                        .and_then(|p| cstr(p.as_os_str()).ok())
                };
                (name, name, arg.map(OsStr::from_bytes), searched_path)
            }
        };
        let argv = std::iter::once(zero)
            .chain(arg)
            .chain([script.as_os_str()])
            .chain(args.iter().copied())
            .map(cstr)
            .collect::<io::Result<Vec<_>>>()
            .ok()?;
        Some(Self {
            path: cstr(path).ok()?,
            searched_path,
            argv,
            shebang: matches!(header, ScriptHeader::Interpreter(..)),
        })
    }

    fn retry_path(&self, errno: i32) -> Option<&CStr> {
        match errno {
            libc::ENOEXEC => Some(&self.path),
            libc::ENOENT => self.searched_path.as_deref(),
            _ => None,
        }
    }

    fn launch_error(&self, error: io::Error) -> io::Error {
        if self.shebang && error.raw_os_error() == Some(libc::ENOENT) {
            io::Error::other(format!(
                "bad interpreter: {}: No such file or directory",
                self.path.to_string_lossy()
            ))
        } else {
            error
        }
    }
}

#[cfg(test)]
#[test]
fn fallback_keeps_the_script_path_and_argument_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("-script");
    std::fs::write(&path, b"echo done\n").unwrap();
    let args = [OsStr::new("two words"), OsStr::new("")];
    let cmd = ScriptCommand::prepare(&path, &args, dir.path(), &Environment::default()).unwrap();
    assert_eq!(cmd.retry_path(libc::ENOEXEC), Some(c"/bin/sh"));
    assert_eq!(cmd.retry_path(libc::EACCES), None);
    assert_eq!(cmd.retry_path(libc::ENOENT), None);
    assert_eq!(cmd.path.as_bytes(), b"/bin/sh");
    let av: Vec<_> = cmd.argv.iter().map(|s| s.as_bytes()).collect();
    assert_eq!(
        av,
        [
            b"sh".as_slice(),
            path.as_os_str().as_bytes(),
            b"two words",
            b""
        ]
    );

    let mut search = Environment::default();
    search.set("PATH", OsStr::new("/bin"));
    for name in ["sh", "/bin/sh", "./sh"] {
        std::fs::write(&path, format!("#!{name}\n")).unwrap();
        let cmd = ScriptCommand::prepare(&path, &[], Path::new("/bin"), &search).unwrap();
        assert_eq!(
            cmd.retry_path(libc::ENOENT),
            (name == "sh").then_some(c"/bin/sh")
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn(
    path: &Path,
    name: &OsStr,
    args: &[&OsStr],
    cwd: &Path,
    fds: &Descriptors,
    environment: &Environment,
    search: &Environment,
    launch: Launch<'_>,
) -> io::Result<Child> {
    apply_deferred_terminal_modes();
    let interpreter = ScriptCommand::prepare(path, args, cwd, search);
    let run = |mask| {
        spawn_child(
            path,
            name,
            args,
            cwd,
            fds,
            environment,
            launch,
            mask,
            interpreter.as_ref(),
        )
        .map_err(|e| match &interpreter {
            Some(cmd) => cmd.launch_error(e),
            None => e,
        })
    };
    #[cfg(target_os = "linux")]
    {
        if environment.replace_process {
            return run(environment.creation_mask);
        }
        environment.with_creation_mask(run)
    }
    #[cfg(not(target_os = "linux"))]
    run(None)
}

/// The directory a child starts in: the one the shell has open, whatever its
/// name is by now, and only without one the name.
struct Directory {
    anchor: Option<Arc<DirectoryAnchor>>,
    path: CString,
}

impl Directory {
    fn descriptor(&self) -> Option<i32> {
        self.anchor.as_ref()?.descriptor()
    }

    /// Enter it. Safe after fork.
    fn enter(&self) -> i32 {
        // SAFETY: the anchor keeps the descriptor open, and path ends in NUL.
        unsafe {
            match self.descriptor() {
                Some(fd) => libc::fchdir(fd),
                None => libc::chdir(self.path.as_ptr()),
            }
        }
    }

    /// What keeps a child from entering it.
    fn lost(&self) -> Option<io::Error> {
        let (at, path) = match self.descriptor() {
            Some(fd) => (fd, c"."),
            None => (libc::AT_FDCWD, self.path.as_c_str()),
        };
        // SAFETY: path ends in NUL and lives through the call.
        if unsafe { libc::faccessat(at, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) } == 0 {
            return None;
        }
        Some(io::Error::other(LostDirectory(io::Error::last_os_error())))
    }
}

/// How the descriptors of a table get their numbers in a child, in an order
/// in which no number is overwritten while another one still needs it.
struct Remaps {
    /// Target and source. A target without a source is closed.
    steps: Vec<(i32, Option<i32>)>,
    /// Descriptors that trade places need one copy for each ring.
    _copies: Vec<OwnedFd>,
}

impl Remaps {
    fn plan(fds: &Descriptors) -> io::Result<Self> {
        let raw = |file: &Option<Arc<File>>| file.as_ref().map(|file| file.as_raw_fd());
        let mut steps = Vec::with_capacity(fds.len());
        let mut waiting = BTreeMap::new();
        // How many targets still need the file that is at a number now.
        let mut needed = BTreeMap::<i32, usize>::new();
        for (&to, file) in fds {
            let from = raw(file);
            if from == Some(to) {
                steps.push((to, from));
                continue;
            }
            waiting.insert(to, from);
            // A number that keeps its file can be read at any time.
            if let Some(from) = from
                && fds.get(&from).is_some_and(|file| raw(file) != Some(from))
            {
                *needed.entry(from).or_default() += 1;
            }
        }
        let mut copies = Vec::new();
        let mut free: Vec<_> = waiting
            .keys()
            .copied()
            .filter(|to| !needed.contains_key(to))
            .collect();
        loop {
            while let Some(to) = free.pop() {
                let from = waiting.remove(&to).flatten();
                steps.push((to, from));
                if let Some(from) = from
                    && let Some(count) = needed.get_mut(&from)
                {
                    *count -= 1;
                    if *count == 0 {
                        needed.remove(&from);
                        free.push(from);
                    }
                }
            }
            // What is left goes round. Move one of them out of the way.
            let Some((&to, _)) = waiting.first_key_value() else {
                break;
            };
            let copy = duplicate_beside(to, fds)?;
            for from in waiting.values_mut().filter(|from| **from == Some(to)) {
                *from = Some(copy.as_raw_fd());
            }
            copies.push(copy);
            needed.remove(&to);
            free.push(to);
        }
        Ok(Self {
            steps,
            _copies: copies,
        })
    }

    /// Whether posix_spawn refuses the numbers: one that was handed on from a
    /// time with a higher limit can still be kept and closed.
    #[cfg(target_os = "linux")]
    fn beyond_limit(&self) -> bool {
        // SAFETY: the call takes a constant.
        let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        limit > 0
            && self.steps.iter().any(|&(to, from)| {
                libc::c_long::from(to) >= limit && from.is_none_or(|from| from == to)
            })
    }

    /// Give this process the numbers. Safe after fork.
    fn apply(&self) -> i32 {
        for &(to, from) in &self.steps {
            // SAFETY: the calls take numbers only.
            unsafe {
                match from {
                    None => {
                        libc::close(to);
                    }
                    // dup2 would leave its close-on-exec flag.
                    Some(from) if from == to => {
                        if libc::fcntl(to, libc::F_SETFD, 0) < 0 {
                            return -1;
                        }
                    }
                    Some(from) => {
                        if libc::dup2(from, to) < 0 {
                            return -1;
                        }
                    }
                }
            }
        }
        0
    }
}

/// A copy of `fd` at a number that `fds` does not name.
fn duplicate_beside(fd: i32, fds: &Descriptors) -> io::Result<OwnedFd> {
    let mut min = 3;
    loop {
        let copy = duplicate(fd, min)?;
        if !fds.contains_key(&copy.as_raw_fd()) {
            return Ok(copy);
        }
        min = copy.as_raw_fd() + 1;
    }
}

/// The signals that were ignored when this process started.
#[cfg(target_os = "linux")]
static STARTED_IGNORING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
// Rust's runtime ignores SIGPIPE before main, so look before that.
#[cfg(target_os = "linux")]
#[used]
#[unsafe(link_section = ".init_array")]
static LOOK_AT_SIGNALS: extern "C" fn() = {
    extern "C" fn look() {
        let ignored = (1..32)
            .filter(|&sig| signal_is_ignored(sig).unwrap_or(false))
            .fold(0, |bits, sig| bits | 1 << sig);
        STARTED_IGNORING.store(ignored, std::sync::atomic::Ordering::Relaxed);
    }
    look
};
pub(super) fn started_ignoring() -> u32 {
    #[cfg(target_os = "linux")]
    {
        // The reference keeps the entry in every program that this is linked into.
        std::hint::black_box(&LOOK_AT_SIGNALS);
        STARTED_IGNORING.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(target_os = "linux"))]
    0
}

const CHILD_DEFAULT_SIGNALS: [i32; 7] = [
    libc::SIGPIPE,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
];

#[allow(clippy::too_many_arguments)]
fn spawn_child(
    path: &Path,
    name: &OsStr,
    args: &[&OsStr],
    cwd: &Path,
    fds: &Descriptors,
    environment: &Environment,
    launch: Launch<'_>,
    _fallback_mask: Option<u32>,
    interpreter: Option<&ScriptCommand>,
) -> io::Result<Child> {
    #[cfg(all(test, target_os = "linux"))]
    let probe = environment.probe_spawn_mask;
    let disposition = |sig: i32| match sig {
        libc::SIGKILL | libc::SIGSTOP => None,
        libc::SIGINT => Some(environment.ignore_interrupt),
        libc::SIGQUIT => Some(environment.ignore_quit),
        _ => environment
            .substitution_dispositions
            .get(&sig)
            .copied()
            // What this process ignores may be the trap of an outer shell.
            .or(Some(environment.ignored_signals & 1 << sig != 0)),
    };
    let replace_process = environment.replace_process;
    let lower_priority = environment.lower_priority;
    let directory = Directory {
        anchor: environment.directory.clone(),
        path: cstr(cwd.as_os_str())?,
    };
    let path = cstr(path.as_os_str())?;
    let environment: Vec<_> = environment
        .entries()
        .map(|entry| cstr(&entry))
        .collect::<io::Result<_>>()?;
    let argv = std::iter::once(name)
        .chain(args.iter().copied())
        .map(cstr)
        .collect::<Result<Vec<_>, _>>()?;
    let pointers = |strings: &[CString]| {
        strings
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain(std::iter::once(ptr::null_mut()))
            .collect::<Vec<_>>()
    };
    let argvp = pointers(&argv);
    let envp = pointers(&environment);
    let fallback = interpreter.map(|cmd| (cmd, pointers(&cmd.argv)));
    // Both vectors are owned in the parent before fork or descriptor remapping.
    let exec = || unsafe {
        libc::execve(path.as_ptr(), argvp.as_ptr().cast(), envp.as_ptr().cast());
        let errno = io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if let Some((cmd, av)) = &fallback
            && let Some(path) = cmd.retry_path(errno)
        {
            libc::execve(path.as_ptr(), av.as_ptr().cast(), envp.as_ptr().cast());
        }
    };
    // Both launchers use the same argv, environment and order of the remaps.
    let remaps = Remaps::plan(fds)?;
    if replace_process {
        // After the first remap the interpreter's File objects may alias a
        // target number. Only execve or _exit may follow that point.
        unsafe {
            if directory.enter() < 0 {
                return Err(directory.lost().unwrap_or_else(io::Error::last_os_error));
            }
            if let Some(mask) = _fallback_mask {
                libc::umask(mask as libc::mode_t);
            }
            for sig in 1..32 {
                if let Some(ignore) = disposition(sig) {
                    libc::signal(sig, if ignore { libc::SIG_IGN } else { libc::SIG_DFL });
                }
            }
            if remaps.apply() < 0 {
                libc::_exit(126);
            }
            exec();
            let mut error = io::Error::last_os_error();
            if let Some(cmd) = interpreter {
                error = cmd.launch_error(error);
            }
            let message = format!(
                "{}: {error}\n",
                zeta_lex::nice_text(&path.to_string_lossy())
            );
            libc::write(2, message.as_ptr().cast(), message.len());
            libc::_exit(if error.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            });
        }
    }
    #[cfg(target_os = "linux")]
    if _fallback_mask.is_some()
        || lower_priority
        || remaps.beyond_limit()
        || (1..32)
            .any(|sig| disposition(sig) == Some(true) && !signal_is_ignored(sig).unwrap_or(false))
    {
        #[cfg(test)]
        if let Some(probe) = probe {
            return Err(probe(_fallback_mask));
        }
        return mask::spawn_in_child(
            &directory,
            &remaps,
            fds,
            launch,
            _fallback_mask,
            disposition,
            || {
                // Like zsh, start the job at its old priority if this fails.
                if lower_priority {
                    unsafe { libc::nice(5) };
                }
                exec();
            },
        );
    }
    // SAFETY: each opaque object is initialized before use and destroyed by its
    // guard. The C strings and duplicate fds live until posix_spawn returns.
    unsafe {
        let mut raw = MaybeUninit::uninit();
        check(libc::posix_spawn_file_actions_init(raw.as_mut_ptr()))?;
        let mut actions = Actions(raw.assume_init());
        check(match directory.descriptor() {
            Some(fd) => libc::posix_spawn_file_actions_addfchdir_np(&mut actions.0, fd),
            None => {
                libc::posix_spawn_file_actions_addchdir_np(&mut actions.0, directory.path.as_ptr())
            }
        })?;
        for &(to, from) in &remaps.steps {
            check(match from {
                Some(from) => libc::posix_spawn_file_actions_adddup2(&mut actions.0, from, to),
                None => libc::posix_spawn_file_actions_addclose(&mut actions.0, to),
            })?;
        }
        if let Launch::Pty(pty) = launch {
            check(libc::posix_spawn_file_actions_addopen(
                &mut actions.0,
                0,
                pty.0.as_ptr(),
                libc::O_RDWR,
                0,
            ))?;
            for fd in [1, 2] {
                check(libc::posix_spawn_file_actions_adddup2(
                    &mut actions.0,
                    0,
                    fd,
                ))?;
            }
        }
        let mut raw = MaybeUninit::uninit();
        check(libc::posix_spawnattr_init(raw.as_mut_ptr()))?;
        let mut attrs = Attributes(raw.assume_init());
        if let Launch::Join(pid) = launch {
            check(libc::posix_spawnattr_setpgroup(&mut attrs.0, pid as _))?;
        }
        let mut signals = MaybeUninit::uninit();
        libc::sigemptyset(signals.as_mut_ptr());
        let mut signals = signals.assume_init();
        for sig in 1..32 {
            if disposition(sig) == Some(false) {
                libc::sigaddset(&mut signals, sig);
            }
        }
        check(libc::posix_spawnattr_setsigdefault(&mut attrs.0, &signals))?;
        check(libc::posix_spawnattr_setflags(
            &mut attrs.0,
            (libc::POSIX_SPAWN_SETSIGDEF
                | match launch {
                    Launch::Inherited => 0,
                    Launch::Group | Launch::Join(_) => libc::POSIX_SPAWN_SETPGROUP,
                    Launch::Pty(_) => i32::from(libc::POSIX_SPAWN_SETSID),
                }) as _,
        ))?;
        let mut pid = 0;
        #[cfg(all(test, target_os = "linux"))]
        if let Some(probe) = probe {
            return Err(probe(None));
        }
        let mut launch = |path: &CStr, argv: &[*mut libc::c_char]| {
            libc::posix_spawn(
                &mut pid,
                path.as_ptr(),
                &actions.0,
                &attrs.0,
                argv.as_ptr(),
                envp.as_ptr(),
            )
        };
        let mut errno = launch(&path, &argvp);
        if let Some((cmd, av)) = &fallback
            && let Some(path) = cmd.retry_path(errno)
        {
            errno = launch(path, av);
        }
        if errno != 0
            && let Some(lost) = directory.lost()
        {
            return Err(lost);
        }
        check(errno)?;
        Ok(Child(pid))
    }
}

// posix_spawn can inherit SIG_IGN but cannot install it. A trap local to an
// embedded shell or subshell may require installing it in the forked child.
#[cfg(target_os = "linux")]
fn signal_is_ignored(sig: i32) -> io::Result<bool> {
    let mut action = MaybeUninit::uninit();
    unsafe {
        if libc::sigaction(sig, ptr::null(), action.as_mut_ptr()) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(action.assume_init().sa_sigaction == libc::SIG_IGN)
    }
}

#[cfg(test)]
thread_local!(pub(crate) static SIMULATE_FORK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

// Only the standalone interpreter can establish that it is the sole thread.
// Embedded sessions and concurrent pipeline/relay evaluation use spawn+exec.
pub(crate) fn single_threaded() -> bool {
    #[cfg(test)]
    if SIMULATE_FORK.get() {
        return true;
    }
    std::fs::read_dir("/proc/self/task")
        .is_ok_and(|mut tasks| matches!(tasks.next(), Some(Ok(_))) && tasks.next().is_none())
}

// Only in the single-threaded fork child. The interrupted interpreter and its
// File owners stay on the parent stack until _exit. Start the evaluator with
// fresh owners at the logical redirection numbers (which can overlap sources).
unsafe fn substitution_fds(
    fds: &Descriptors,
    pipes: &[Arc<File>],
    inventory: impl FnOnce() -> io::Result<Vec<i32>>,
) -> io::Result<Descriptors> {
    let mut copies = Vec::new();
    let mut reserved = Vec::new();
    for (&fd, file) in fds {
        if let Some(file) = file {
            loop {
                let copy = duplicate(file.as_raw_fd(), 3)?;
                if !matches!(fds.get(&copy.as_raw_fd()), Some(Some(_))) {
                    copies.push((fd, copy));
                    break;
                }
                // Reserve a vacant target until all source copies are safe.
                // A valid user fd can already be at the process's upper limit.
                reserved.push(copy);
            }
        }
    }
    drop(reserved);
    for (fd, source) in &copies {
        if unsafe { libc::dup2(source.as_raw_fd(), *fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if *fd > 2 && unsafe { libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    drop(copies);
    for fd in inventory()? {
        // Outer /dev/fd paths keep their original number and File owner.
        if !matches!(fds.get(&fd), Some(Some(_))) && !pipes.iter().any(|p| p.as_raw_fd() == fd) {
            unsafe { libc::close(fd) };
        }
    }
    Ok(fds
        .iter()
        .map(|(&fd, file)| {
            (
                fd,
                file.as_ref()
                    .map(|_| Arc::new(unsafe { File::from_raw_fd(fd) })),
            )
        })
        .collect())
}

pub(crate) fn fork_substitution(
    reader: File,
    output: &Descriptors,
    pipes: &[Arc<File>],
    group: bool,
    directory: Option<&DirectoryAnchor>,
    run: impl FnOnce(BlockedSignals, &Descriptors) -> i32,
) -> io::Result<(Child, File)> {
    // A logical redirection must never overwrite a live /dev/fd path.
    for pipe in pipes {
        let fd = pipe.as_raw_fd();
        if output.contains_key(&fd) {
            return Err(io::Error::other(format!(
                "descriptor {fd} is in use by process substitution"
            )));
        }
    }
    // Caller owns the process and has checked that no other thread exists.
    apply_deferred_terminal_modes();
    let blocked = BlockedSignals::new(&[libc::SIGINT, libc::SIGQUIT])?;
    #[cfg(test)]
    if SIMULATE_FORK.replace(false) {
        // Exercise the real child continuation in an isolated Shell with no
        // host signal handlers. Stop at the native process boundary.
        assert_eq!(run(blocked, output), 0);
        return Err(io::Error::other("simulated substitution fork"));
    }
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        drop(reader);
        if group && unsafe { libc::setpgid(0, 0) } < 0 {
            unsafe { libc::_exit(1) };
        }
        if !group {
            unsafe {
                libc::signal(libc::SIGINT, libc::SIG_IGN);
                libc::signal(libc::SIGQUIT, libc::SIG_IGN);
            }
        }
        let status = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            standard::unmirror();
            // The sweep takes the shell's own descriptor of the directory. This
            // process can stand in it, and `run` opens it again from there.
            if let Some(fd) = directory.and_then(DirectoryAnchor::descriptor) {
                unsafe { libc::fchdir(fd) };
            }
            let isolate = || unsafe { substitution_fds(output, pipes, open_descriptors) };
            #[cfg(feature = "trace-keys")]
            let isolate = || crate::keytrace::isolate_fork(isolate);
            match isolate() {
                Ok(fds) => run(blocked, &fds),
                Err(_) => 1,
            }
        }))
        .unwrap_or(1);
        unsafe { libc::_exit(status) };
    }
    if group {
        // Either side may run first. The child sets its group before evaluation.
        unsafe { libc::setpgid(pid, pid) };
    }
    Ok((Child(pid), reader))
}

#[cfg(test)]
#[test]
fn substitution_releases_coproc_writer_but_preserves_redirected_output() {
    use std::{
        io::{Read, Write},
        os::fd::IntoRawFd,
    };
    let (mut coproc, writer) = pipe().unwrap();
    let (mut output, producer) = pipe().unwrap();
    let unused = writer.into_raw_fd();
    // Reserve real target numbers owned only by this test. Scope the inventory
    // to them so the same remap and sweep can run inside the Rust test process.
    // Start on the wrong pipe so skipping dup2 cannot pass the output check.
    let target = duplicate(unused, 10).unwrap().into_raw_fd();
    let closed = duplicate(producer.as_raw_fd(), 10).unwrap().into_raw_fd();
    let fds = Descriptors::from([
        (target, Some(Arc::new(producer))),
        (closed, None),
        (i32::MAX, None),
    ]);
    let (outer, mut outer_writer) = pipe().unwrap();
    let outer_fd = outer.as_raw_fd();
    let pipes = [Arc::new(outer)];
    let child =
        unsafe { substitution_fds(&fds, &pipes, || Ok(vec![unused, target, closed, outer_fd])) }
            .unwrap();
    outer_writer.write_all(b"o").unwrap();
    let mut byte = [0];
    pipes[0].as_ref().read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"o");
    // A concurrent fork in another test inherits even CLOEXEC writers until
    // it closes them or execs. Wait for the last copy on both pipes. A writer
    // leaked by our sweep stays open in this process and still fails the test.
    let eof_timeout = std::time::Duration::from_secs(5);
    assert!(
        ready(&coproc, eof_timeout).unwrap(),
        "coproc still has a writer"
    );
    assert_eq!(coproc.read(&mut [0]).unwrap(), 0);
    assert!(child[&closed].is_none());
    child[&target].as_deref().unwrap().write_all(b"x").unwrap();
    assert!(ready(&output, std::time::Duration::ZERO).unwrap());
    output.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"x");
    drop(child);
    drop(fds);
    assert!(
        ready(&output, eof_timeout).unwrap(),
        "closed redirection survived"
    );
    assert_eq!(output.read(&mut byte).unwrap(), 0);
}

// Only the standalone interpreter, with no concurrent threads, may
// continue evaluation after fork. Both sides join the stopped group
// before the next command at the prompt can send it SIGCONT.
pub(crate) fn fork_continuation(group: u32) -> io::Result<Option<Child>> {
    if !single_threaded() {
        return Err(io::Error::other("concurrent interpreter"));
    }
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        if unsafe { libc::setpgid(0, group as libc::pid_t) } < 0 {
            exit_continuation(1);
        }
        for sig in CHILD_DEFAULT_SIGNALS {
            unsafe { libc::signal(sig, libc::SIG_DFL) };
        }
        return Ok(None);
    }
    unsafe { libc::setpgid(pid, group as libc::pid_t) };
    Ok(Some(Child(pid)))
}

/// Whether a read would give bytes and not the end.
pub(crate) fn has_input(file: &File) -> bool {
    let mut count: libc::c_int = 0;
    // SAFETY: the descriptor is open and FIONREAD writes one int.
    unsafe { libc::ioctl(file.as_raw_fd(), libc::FIONREAD, &mut count) == 0 && count > 0 }
}

pub(crate) fn exit_continuation(status: i32) -> ! {
    unsafe { libc::_exit(status) }
}

pub(crate) struct Child(libc::pid_t);
impl Child {
    /// A fork of the shell that calls `lead_group`. Either side may run first.
    pub(crate) fn leading_group(pid: u32) -> Self {
        let pid = pid as libc::pid_t;
        unsafe { libc::setpgid(pid, pid) };
        Self(pid)
    }
}
pub(crate) fn lead_group() -> io::Result<()> {
    if unsafe { libc::setpgid(0, 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
// A stand-in for a live worker in tests that start no process.
#[cfg(test)]
const TEST_PID: libc::pid_t = libc::pid_t::MAX;
#[cfg(test)]
impl Child {
    pub(crate) fn test_process() -> Self {
        Self(TEST_PID)
    }
}
pub(crate) fn identity(name: &str) -> u32 {
    unsafe {
        match name {
            "UID" => libc::getuid(),
            "EUID" => libc::geteuid(),
            "GID" => libc::getgid(),
            _ => libc::getegid(),
        }
    }
}
/// Try to take fcntl's write lock on a whole file, false while another
/// process holds one. The lock belongs to the open file, so closing another
/// descriptor of the same file does not drop it.
#[cfg(target_os = "linux")]
pub(crate) fn lock_whole_file(file: &File) -> io::Result<bool> {
    // SAFETY: a zeroed flock is valid and the descriptor is open.
    unsafe {
        let mut lock: libc::flock = std::mem::zeroed();
        lock.l_type = libc::F_WRLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        if libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &lock) == 0 {
            return Ok(true);
        }
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EAGAIN | libc::EACCES) => Ok(false),
        _ => Err(error),
    }
}
/// Whether the shell runs with another user's or group's rights (setuid).
pub(crate) fn privileged() -> bool {
    identity("UID") != identity("EUID") || identity("GID") != identity("EGID")
}
/// As above, or the process could take such rights back.
pub(crate) fn borrowed_rights() -> bool {
    OwnCredentials.users().borrowed() || OwnCredentials.groups().borrowed()
}
/// The IDs of this process, for the shell that owns it.
pub(crate) fn credentials() -> Option<Arc<dyn Credentials>> {
    Some(Arc::new(OwnCredentials))
}
struct OwnCredentials;
fn done(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
/// Look a user up with getpwuid_r or getpwnam_r, which `find` calls with its
/// key and the arguments it is given.
fn find_user(
    find: impl Fn(
        *mut libc::passwd,
        *mut libc::c_char,
        libc::size_t,
        *mut *mut libc::passwd,
    ) -> libc::c_int,
) -> io::Result<Option<User>> {
    find_record(find, |user: &libc::passwd| User {
        // SAFETY: the record is found, so the name is a C string.
        name: unsafe { CStr::from_ptr(user.pw_name) }.to_bytes().to_vec(),
        uid: user.pw_uid,
        gid: user.pw_gid,
    })
}
// SAFETY of the calls below: they read and change this process's credentials
// only, and libc carries a change to every thread. The pointers are to locals.
impl Credentials for OwnCredentials {
    #[cfg(target_os = "linux")]
    fn users(&self) -> Ids {
        let mut ids = Ids::all(0);
        let rc = unsafe { libc::getresuid(&mut ids.real, &mut ids.effective, &mut ids.saved) };
        assert_eq!(rc, 0, "getresuid");
        ids
    }
    #[cfg(target_os = "linux")]
    fn groups(&self) -> Ids {
        let mut ids = Ids::all(0);
        let rc = unsafe { libc::getresgid(&mut ids.real, &mut ids.effective, &mut ids.saved) };
        assert_eq!(rc, 0, "getresgid");
        ids
    }
    #[cfg(target_os = "linux")]
    fn set_users(&self, ids: Ids) -> io::Result<()> {
        done(unsafe { libc::setresuid(ids.real, ids.effective, ids.saved) })
    }
    #[cfg(target_os = "linux")]
    fn set_groups(&self, ids: Ids) -> io::Result<()> {
        done(unsafe { libc::setresgid(ids.real, ids.effective, ids.saved) })
    }
    // zsh drops nothing where these calls are missing, and says so.
    #[cfg(not(target_os = "linux"))]
    fn users(&self) -> Ids {
        let (real, effective) = (identity("UID"), identity("EUID"));
        Ids {
            real,
            effective,
            saved: effective,
        }
    }
    #[cfg(not(target_os = "linux"))]
    fn groups(&self) -> Ids {
        let (real, effective) = (identity("GID"), identity("EGID"));
        Ids {
            real,
            effective,
            saved: effective,
        }
    }
    #[cfg(not(target_os = "linux"))]
    fn set_users(&self, _: Ids) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(not(target_os = "linux"))]
    fn set_groups(&self, _: Ids) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn setuid(&self, uid: u32) -> io::Result<()> {
        done(unsafe { libc::setuid(uid) })
    }
    fn seteuid(&self, uid: u32) -> io::Result<()> {
        done(unsafe { libc::seteuid(uid) })
    }
    fn setgid(&self, gid: u32) -> io::Result<()> {
        done(unsafe { libc::setgid(gid) })
    }
    fn setegid(&self, gid: u32) -> io::Result<()> {
        done(unsafe { libc::setegid(gid) })
    }
    fn initgroups(&self, user: &[u8], gid: u32) -> io::Result<()> {
        let user = CString::new(user)?;
        done(unsafe { libc::initgroups(user.as_ptr(), gid as _) })
    }
    fn user(&self, uid: u32) -> io::Result<Option<User>> {
        find_user(|entry, buf, len, found| unsafe { libc::getpwuid_r(uid, entry, buf, len, found) })
    }
    fn user_named(&self, name: &[u8]) -> io::Result<Option<User>> {
        let name = CString::new(name)?;
        find_user(|entry, buf, len, found| unsafe {
            libc::getpwnam_r(name.as_ptr(), entry, buf, len, found)
        })
    }
    fn alone(&self, helpers: usize) -> bool {
        // A thread that was joined can still be listed for a moment.
        (0..20).any(|tries| {
            if tries != 0 {
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
            std::fs::read_dir("/proc/self/task").is_ok_and(|tasks| tasks.count() <= 1 + helpers)
        })
    }
    #[cfg(target_os = "linux")]
    fn capable(&self) -> bool {
        // CAP_SETGID and CAP_SETUID, which the builtin cap can switch on again
        // while they are permitted.
        super::cap::get().map_or(true, |caps| caps.0[2] & (1 << 6 | 1 << 7) != 0)
    }
    #[cfg(not(target_os = "linux"))]
    fn capable(&self) -> bool {
        false
    }
    fn fork(&self) -> io::Result<Option<u32>> {
        apply_deferred_terminal_modes();
        // The caller checked that no other thread evaluates. The readers it
        // allows for only copy a pipe into memory.
        let pid = unsafe { libc::fork() };
        match pid {
            0 => Ok(None),
            ..0 => Err(io::Error::last_os_error()),
            _ => Ok(Some(pid as u32)),
        }
    }
    fn wait(&self, child: u32) -> io::Result<(i32, Option<crate::timing::ProcessUsage>)> {
        Child(child as libc::pid_t)
            .wait_usage(true)?
            .ok_or_else(|| io::ErrorKind::WouldBlock.into())
    }
}
pub(crate) fn file_access(
    _: &Path,
    meta: &std::fs::Metadata,
    _: bool,
) -> io::Result<(u32, u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    Ok((meta.uid(), meta.gid(), meta.mode()))
}
pub(crate) fn sync_files() {
    // SAFETY: sync takes no arguments and retains no state from the caller.
    unsafe { libc::sync() }
}

/// Look a user or a group up with one of the reentrant calls, which `find`
/// makes with its key and the arguments it is given. The buffer grows until
/// the record fits: a group lists all of its members.
fn find_record<T, R>(
    find: impl Fn(*mut T, *mut libc::c_char, libc::size_t, *mut *mut T) -> libc::c_int,
    read: impl FnOnce(&T) -> R,
) -> io::Result<Option<R>> {
    const MOST: usize = 16 * 1024 * 1024;
    let mut buf = vec![0; 1024];
    loop {
        let mut entry = MaybeUninit::<T>::uninit();
        let mut found = ptr::null_mut();
        let rc = find(entry.as_mut_ptr(), buf.as_mut_ptr(), buf.len(), &mut found);
        if rc == libc::EINTR {
            continue;
        }
        if rc == libc::ERANGE && buf.len() < MOST {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if found.is_null() {
            // Some systems have an error for a user that does not exist.
            return match rc {
                0 | libc::ENOENT | libc::ESRCH => Ok(None),
                rc => Err(io::Error::from_raw_os_error(rc)),
            };
        }
        // SAFETY: on success found points to entry, whose strings lie in buf.
        // Both live while `read` copies what it needs.
        return Ok(Some(read(unsafe { &*found })));
    }
}

pub(crate) fn primary_group(uid: u32) -> Option<u32> {
    // SAFETY: find_record gives the call valid pointers.
    find_record(
        |entry, buf, len, found| unsafe { libc::getpwuid_r(uid, entry, buf, len, found) },
        |user: &libc::passwd| user.pw_gid,
    )
    .ok()?
}

pub(crate) fn identity_name(name: &[u8], group: bool) -> Option<u32> {
    let name = CString::new(name).ok()?;
    let name = name.as_ptr();
    // SAFETY: the name ends in NUL, and find_record gives valid pointers.
    if group {
        find_record(
            |entry, buf, len, found| unsafe { libc::getgrnam_r(name, entry, buf, len, found) },
            |group: &libc::group| group.gr_gid,
        )
    } else {
        find_record(
            |entry, buf, len, found| unsafe { libc::getpwnam_r(name, entry, buf, len, found) },
            |user: &libc::passwd| user.pw_uid,
        )
    }
    .ok()?
}
/// The real and the effective user ID, and the name of the real one.
#[cfg(target_os = "linux")]
pub fn account() -> (u32, u32, Option<String>) {
    let uid = identity("UID");
    (uid, identity("EUID"), id_name(uid, false))
}

pub(crate) fn id_name(id: u32, group: bool) -> Option<String> {
    let text = |name: *const libc::c_char| {
        // SAFETY: the name of a found record is a C string or null.
        (!name.is_null()).then(|| {
            unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned()
        })
    };
    // SAFETY: find_record gives the calls valid pointers.
    if group {
        find_record(
            |entry, buf, len, found| unsafe { libc::getgrgid_r(id, entry, buf, len, found) },
            |group: &libc::group| text(group.gr_name),
        )
    } else {
        find_record(
            |entry, buf, len, found| unsafe { libc::getpwuid_r(id, entry, buf, len, found) },
            |user: &libc::passwd| text(user.pw_name),
        )
    }
    .ok()??
}

pub(crate) fn get_limit(id: u32) -> io::Result<[u64; 2]> {
    let mut limit = MaybeUninit::uninit();
    // SAFETY: getrlimit fills the structure on success.
    if unsafe { libc::getrlimit(id, limit.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let limit = unsafe { limit.assume_init() };
    Ok([limit.rlim_cur, limit.rlim_max])
}

#[cfg(target_os = "linux")]
pub(crate) fn set_limit(id: u32, [soft, hard]: [u64; 2]) -> io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: soft,
        rlim_max: hard,
    };
    // SAFETY: only the dedicated child applies limits, before replacing its image.
    if unsafe { libc::setrlimit(id, &limit) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn resource_counters() -> io::Result<[BTreeMap<char, i64>; 2]> {
    let mut counters = [BTreeMap::new(), BTreeMap::new()];
    for (values, who) in counters
        .iter_mut()
        .zip([libc::RUSAGE_SELF, libc::RUSAGE_CHILDREN])
    {
        let mut usage = MaybeUninit::uninit();
        // SAFETY: getrusage initializes usage on success.
        if unsafe { libc::getrusage(who, usage.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let r = unsafe { usage.assume_init() };
        *values = usage_counters(&r);
    }
    Ok(counters)
}

fn usage_counters(r: &libc::rusage) -> BTreeMap<char, i64> {
    BTreeMap::from([
        ('M', r.ru_maxrss),
        ('F', r.ru_majflt),
        ('R', r.ru_minflt),
        ('W', r.ru_nswap),
        ('I', r.ru_inblock),
        ('O', r.ru_oublock),
        ('r', r.ru_msgrcv),
        ('s', r.ru_msgsnd),
        ('k', r.ru_nsignals),
        ('w', r.ru_nvcsw),
        ('c', r.ru_nivcsw),
        ('X', r.ru_ixrss),
        ('D', r.ru_idrss + r.ru_isrss),
        ('K', r.ru_ixrss + r.ru_idrss + r.ru_isrss),
    ])
}

pub(crate) fn cpu_times() -> io::Result<[f64; 4]> {
    let mut values = [0.; 4];
    for (i, who) in [libc::RUSAGE_SELF, libc::RUSAGE_CHILDREN]
        .into_iter()
        .enumerate()
    {
        let mut r = MaybeUninit::uninit();
        if unsafe { libc::getrusage(who, r.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let r = unsafe { r.assume_init() };
        for (v, t) in values[2 * i..].iter_mut().zip([r.ru_utime, r.ru_stime]) {
            *v = t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        }
    }
    Ok(values)
}
pub(crate) struct Pty(pub(super) CString, bool);
impl Pty {
    pub(crate) fn echo(&self) -> bool {
        self.1
    }
    pub(crate) fn open(echo: bool) -> io::Result<(Self, File, File)> {
        Self::open_sized(echo, 80, 24)
    }
    pub(super) fn open_sized(echo: bool, cols: u16, rows: u16) -> io::Result<(Self, File, File)> {
        // Open the slave in the new session via spawn file actions. Opening it
        // in the parent would not make it the child's controlling terminal.
        unsafe {
            let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let master = File::from_raw_fd(fd);
            if libc::grantpt(fd) < 0 || libc::unlockpt(fd) < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut path = [0; 256];
            check(libc::ptsname_r(fd, path.as_mut_ptr(), path.len()))?;
            let mut attr = MaybeUninit::uninit();
            if libc::tcgetattr(fd, attr.as_mut_ptr()) < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut attr = attr.assume_init();
            if !echo {
                attr.c_lflag &= !libc::ECHO;
            }
            if libc::tcsetattr(fd, libc::TCSANOW, &attr) < 0 {
                return Err(io::Error::last_os_error());
            }
            let size = libc::winsize {
                ws_col: cols,
                ws_row: rows,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            if libc::ioctl(fd, libc::TIOCSWINSZ, &size) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((
                Self(std::ffi::CStr::from_ptr(path.as_ptr()).to_owned(), echo),
                master.try_clone()?,
                master,
            ))
        }
    }
}
/// Unix reports kill's own errno text unchanged.
pub(crate) fn signal_failure(_target: &str, error: io::Error) -> io::Error {
    error
}
pub(crate) fn send_signal(pid: i32, sig: i32) -> io::Result<()> {
    // Through the client of liminal-net, a POSIX pass-through here. It never takes
    // 0 or -1 (kill(2)'s "my group" and "everyone"); kill(2) itself does.
    let target = match pid {
        p if p > 0 => Some(liminal_net::SignalTarget::Pid(p as u32)),
        p if p < -1 => Some(liminal_net::SignalTarget::Group(p.unsigned_abs())),
        _ => None,
    };
    if let Some(result) = target.and_then(|t| crate::netsig::send(t, sig)) {
        return result;
    }
    if unsafe { libc::kill(pid, sig) } == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
impl JobBackend for Child {
    fn pid(&self) -> u32 {
        self.0 as u32
    }
    fn signal(&self, sig: i32) -> io::Result<()> {
        #[cfg(test)]
        if self.0 == TEST_PID {
            return Ok(());
        }
        send_signal(-self.0, sig)
    }
    fn event(&self, block: bool) -> io::Result<Option<JobState>> {
        #[cfg(test)]
        if self.0 == TEST_PID {
            return Ok(None);
        }
        let mut status = 0;
        let flags = libc::WUNTRACED | libc::WCONTINUED | if block { 0 } else { libc::WNOHANG };
        loop {
            let rc = unsafe { libc::waitpid(self.0, &mut status, flags) };
            if rc == 0 {
                return Ok(None);
            }
            if rc > 0 {
                break;
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        Ok(Some(if libc::WIFSTOPPED(status) {
            JobState::Stopped(libc::WSTOPSIG(status))
        } else if libc::WIFCONTINUED(status) {
            JobState::Running
        } else if libc::WIFSIGNALED(status) {
            JobState::Signaled(libc::WTERMSIG(status))
        } else {
            JobState::Done(libc::WEXITSTATUS(status))
        }))
    }
}

// The tty, the shell's process group, its modes, and whether to put those
// modes back (not after a job that ended: zsh keeps the modes it left).
pub(crate) struct Foreground(File, libc::pid_t, libc::termios, bool);
pub(crate) type TerminalModes = libc::termios;
pub(crate) struct BlockedSignals(libc::sigset_t);
impl BlockedSignals {
    fn new(signals: &[i32]) -> io::Result<Self> {
        unsafe {
            let mut mask = MaybeUninit::uninit();
            libc::sigemptyset(mask.as_mut_ptr());
            let mut mask = mask.assume_init();
            for &sig in signals {
                libc::sigaddset(&mut mask, sig);
            }
            let mut saved = MaybeUninit::uninit();
            check(libc::pthread_sigmask(
                libc::SIG_BLOCK,
                &mask,
                saved.as_mut_ptr(),
            ))?;
            Ok(Self(saved.assume_init()))
        }
    }
}
impl Drop for BlockedSignals {
    fn drop(&mut self) {
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, &self.0, ptr::null_mut());
        }
    }
}
/// Keeps the process group that owned the terminal when the shell took it.
pub(crate) struct ShellTerminal {
    tty: File,
    previous: libc::pid_t,
    owner: libc::pid_t,
}

/// Make the shell the foreground process group, as acquire_pgrp does. A job of
/// another shell waits here (SIGTTOU, SIGTTIN) until that shell foregrounds it.
/// A shell that merely runs in a background group, say below `timeout`, takes
/// the terminal without being stopped.
pub(crate) fn start_monitor(interactive: bool) -> io::Result<Option<ShellTerminal>> {
    let Ok(tty) = File::open("/dev/tty") else {
        return Ok(None);
    };
    let fd = tty.as_raw_fd();
    let (previous, owner) = unsafe {
        let owner = libc::getpid();
        let mut group = libc::getpgrp();
        let mut last = group;
        // The terminal can take a moment to follow the launching shell.
        for _ in 0..100 {
            let foreground = libc::tcgetpgrp(fd);
            if foreground < 0 || foreground == group {
                break;
            }
            group = libc::getpgrp();
            if group == owner {
                if !interactive {
                    break;
                }
                libc::tcsetpgrp(fd, group);
            }
            if group == libc::tcgetpgrp(fd) {
                break;
            }
            // An empty read stops a background job that reads the terminal.
            libc::read(0, ptr::null_mut(), 0);
            group = libc::getpgrp();
            if group == last && !interactive {
                break;
            }
            last = group;
        }
        let _mask = BlockedSignals::new(&[libc::SIGTTIN, libc::SIGTTOU, libc::SIGTSTP])?;
        if group != owner {
            if libc::setpgid(0, 0) < 0 {
                return Ok(None);
            }
            libc::tcsetpgrp(fd, owner);
        }
        (group, owner)
    };
    Ok(Some(ShellTerminal {
        tty,
        previous,
        owner,
    }))
}

impl Drop for ShellTerminal {
    fn drop(&mut self) {
        let fd = self.tty.as_raw_fd();
        if self.previous == self.owner || unsafe { libc::getpid() } != self.owner {
            return;
        }
        let Ok(_mask) = BlockedSignals::new(&[libc::SIGTTOU]) else {
            return;
        };
        unsafe {
            if libc::tcgetpgrp(fd) == self.owner {
                libc::tcsetpgrp(fd, self.previous);
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct SignalHandlers(BTreeMap<i32, (libc::sigaction, usize)>);
extern "C" fn record(sig: i32) {
    crate::signals::queue(sig);
}
/// Whether the file is a terminal whose other side was closed.
pub(crate) fn terminal_gone(file: &File) -> bool {
    let mut modes = std::mem::MaybeUninit::uninit();
    // SAFETY: the buffer is writable for the modes, which are not read.
    let result = unsafe { libc::tcgetattr(file.as_raw_fd(), modes.as_mut_ptr()) };
    result == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::EIO)
}
#[test]
fn a_terminal_is_gone_when_its_other_side_was_closed() {
    use std::os::fd::FromRawFd;
    let (mut master, mut slave) = (0, 0);
    let none = std::ptr::null_mut();
    // SAFETY: both numbers are written, and each file owns its descriptor.
    let (master, slave) = unsafe {
        let made = libc::openpty(&mut master, &mut slave, none, none.cast(), none.cast());
        assert_eq!(made, 0);
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    assert!(!terminal_gone(&slave));
    drop(master);
    assert!(terminal_gone(&slave));
    assert!(!terminal_gone(&File::open("/dev/null").unwrap()));
}
pub(crate) fn hang_up_group() {
    // SAFETY: these calls take no pointers and are safe in a signal handler.
    unsafe {
        if libc::getpgrp() == libc::getpid() {
            limit_hangup(true);
            libc::kill(0, libc::SIGHUP);
        }
    }
}
/// A call that no signal wakes, such as the opening of a FIFO, keeps a shell
/// from ending itself. The system then does it after some seconds, as on
/// Windows. Saving the history waits less for a lock. Returns the seconds of
/// the last limit that were left.
pub(crate) fn limit_hangup(on: bool) -> u32 {
    // SAFETY: the call takes no pointers and is safe in a signal handler.
    unsafe { libc::alarm(if on { 15 } else { 0 }) }
}
#[test]
fn a_hangup_has_a_time_limit_until_the_shell_ends_itself() {
    assert_eq!(limit_hangup(true), 0);
    assert!((13..=15).contains(&limit_hangup(false)));
    assert_eq!(limit_hangup(false), 0);
}
impl SignalHandlers {
    pub(crate) fn has_watches(&self) -> bool {
        let recorder = record as *const () as usize;
        self.0.values().any(|&(_, current)| current == recorder)
    }

    pub(crate) fn unwatch(&mut self, sig: i32) {
        if let Some((old, _)) = self.0.remove(&sig) {
            unsafe {
                libc::sigaction(sig, &old, ptr::null_mut());
            }
        }
    }
    pub(crate) fn watch(&mut self, sig: i32) -> io::Result<()> {
        if matches!(
            sig,
            libc::SIGSEGV | libc::SIGBUS | libc::SIGILL | libc::SIGFPE
        ) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "synchronous fault signal",
            ));
        }
        self.set(sig, record as *const () as usize)
    }
    pub(crate) fn ignore(&mut self, sig: i32) -> io::Result<()> {
        self.set(sig, libc::SIG_IGN)
    }
    pub(crate) fn ignores(&self, sig: i32) -> bool {
        self.0
            .get(&sig)
            .is_some_and(|&(_, current)| current == libc::SIG_IGN)
    }
    pub(crate) fn reset(&mut self, sig: i32) -> io::Result<()> {
        self.set(sig, libc::SIG_DFL)
    }
    fn set(&mut self, sig: i32, disposition: usize) -> io::Result<()> {
        if self
            .0
            .get(&sig)
            .is_some_and(|(_, current)| *current == disposition)
        {
            return Ok(());
        }
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_sigaction = disposition;
            action.sa_flags = libc::SA_RESTART;
            let mut old = MaybeUninit::uninit();
            if libc::sigaction(sig, &action, old.as_mut_ptr()) < 0 {
                return Err(io::Error::last_os_error());
            }
            self.0
                .entry(sig)
                .or_insert((old.assume_init(), disposition))
                .1 = disposition;
        }
        Ok(())
    }
}
impl Drop for SignalHandlers {
    fn drop(&mut self) {
        for (&sig, (action, _)) in &self.0 {
            unsafe {
                libc::sigaction(sig, action, ptr::null_mut());
            }
        }
    }
}
pub(crate) fn set_title(title: &str) -> io::Result<()> {
    let title = CString::new(title)?;
    if unsafe { libc::prctl(libc::PR_SET_NAME, title.as_ptr(), 0, 0, 0) } < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
impl Foreground {
    pub(crate) fn modes(&self) -> io::Result<TerminalModes> {
        let mut m = MaybeUninit::uninit();
        if unsafe { libc::tcgetattr(self.0.as_raw_fd(), m.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { m.assume_init() })
    }
    pub(crate) fn restore(&self, m: &TerminalModes) -> io::Result<()> {
        let _mask = BlockedSignals::new(&[libc::SIGTTOU])?;
        if unsafe { libc::tcsetattr(self.0.as_raw_fd(), libc::TCSADRAIN, m) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    /// Src/jobs.c update_job: when the foreground job has ended, the modes it
    /// left become the shell's (gettyinfo(&shttyinfo)); only a stop restores.
    pub(crate) fn adopt(&mut self) {
        self.3 = false;
    }
    pub(crate) fn take(pid: u32) -> io::Result<Option<Self>> {
        let tty = File::options().read(true).write(true).open("/dev/tty")?;
        let fd = tty.as_raw_fd();
        let mut modes = MaybeUninit::uninit();
        let _mask = BlockedSignals::new(&[libc::SIGTTOU])?;
        unsafe {
            let shell = libc::tcgetpgrp(fd);
            if shell < 0
                || libc::tcgetattr(fd, modes.as_mut_ptr()) < 0
                || libc::tcsetpgrp(fd, pid as _) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Some(Self(tty, shell, modes.assume_init(), true)))
        }
    }
}
impl Drop for Foreground {
    fn drop(&mut self) {
        let Ok(_mask) = BlockedSignals::new(&[libc::SIGTTOU]) else {
            return;
        };
        unsafe {
            libc::tcsetpgrp(self.0.as_raw_fd(), self.1);
            if self.3 {
                libc::tcsetattr(self.0.as_raw_fd(), libc::TCSADRAIN, &self.2);
            }
        }
    }
}

/// The user's terminal modes while the editor has handed the tty back for a
/// command but no process has started yet. In that gap the tty has
/// the user's output modes and ^C still interrupts a builtin, but input typed
/// ahead of the next prompt is left for the editor: no SIGTSTP for ^Z or
/// SIGQUIT for ^\, no flow control for ^S/^Q, no line editing (^R, ^W, ^U,
/// ^V, ^O) and no echo. A slow line acceptance (stamps of PATH directories under WSL)
/// otherwise let the kernel take those keys. The full modes return before the
/// shell's own thread starts a child or a builtin reads the tty, and when the
/// editor exits. Helper threads (standby workers) start processes that
/// never read the tty, and must not hand the modes back early.
static DEFERRED_MODES: std::sync::Mutex<
    Option<(libc::c_int, TerminalModes, std::thread::ThreadId)>,
> = std::sync::Mutex::new(None);

/// Give the tty `fd` the gap modes derived from `modes`, and
/// remember them for [`apply_deferred_terminal_modes`].
pub(crate) fn defer_terminal_modes(fd: libc::c_int, modes: &TerminalModes) -> io::Result<()> {
    let mut gap = *modes;
    gap.c_cc[libc::VSUSP] = libc::_POSIX_VDISABLE;
    gap.c_cc[libc::VQUIT] = libc::_POSIX_VDISABLE;
    gap.c_iflag &= !(libc::IXON | libc::IXOFF);
    gap.c_lflag &= !(libc::ICANON | libc::ECHO | libc::IEXTEN);
    gap.c_cc[libc::VMIN] = 1;
    gap.c_cc[libc::VTIME] = 0;
    // SAFETY: gap is an initialized termios copied from the saved modes.
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &gap) } < 0 {
        return Err(io::Error::last_os_error());
    }
    *DEFERRED_MODES.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((fd, *modes, std::thread::current().id()));
    Ok(())
}

/// The user's modes still owed to the tty, taken so the caller restores them.
/// Only the thread that deferred them may take them.
pub(crate) fn take_deferred_terminal_modes() -> Option<(libc::c_int, TerminalModes)> {
    let mut deferred = DEFERRED_MODES.lock().unwrap_or_else(|e| e.into_inner());
    if deferred.as_ref()?.2 != std::thread::current().id() {
        return None;
    }
    deferred.take().map(|(fd, modes, _)| (fd, modes))
}

/// Give the tty the user's full modes if this thread's editor deferred them.
pub(crate) fn apply_deferred_terminal_modes() {
    if let Some((fd, modes)) = take_deferred_terminal_modes() {
        let Ok(_mask) = BlockedSignals::new(&[libc::SIGTTOU]) else {
            return;
        };
        // SAFETY: modes is a previously captured initialized termios value.
        unsafe {
            libc::tcsetattr(fd, libc::TCSANOW, &modes);
        }
    }
}

/// The terminal of this process, whatever its descriptors are.
pub(crate) fn terminal_input() -> Option<File> {
    let tty = File::options().read(true).write(true).open("/dev/tty");
    tty.ok()
}

/// Writes a question to the terminal that `input` reads from. A terminal is
/// open both ways as a rule, and zsh writes to its own like this; one that is
/// open for reading only is the terminal of the session.
pub(crate) fn ask_on_terminal(mut input: &File, question: &[u8]) -> bool {
    use std::io::Write;
    let session = || File::options().write(true).open("/dev/tty");
    input.write_all(question).is_ok()
        || session().is_ok_and(|mut terminal| terminal.write_all(question).is_ok())
}

/// A terminal that gives keys at once or does not show them, until dropped.
pub(crate) struct KeyInput(File, TerminalModes);

impl KeyInput {
    /// None where `file` is no terminal.
    pub(crate) fn start(file: &File, silent: bool, keys: bool) -> Option<Self> {
        let mut modes = MaybeUninit::uninit();
        // SAFETY: tcgetattr initializes modes on success.
        if unsafe { libc::tcgetattr(file.as_raw_fd(), modes.as_mut_ptr()) } < 0 {
            return None;
        }
        // SAFETY: tcgetattr succeeded.
        let saved: TerminalModes = unsafe { modes.assume_init() };
        let input = Self(file.try_clone().ok()?, saved);
        let mut modes = saved;
        if silent {
            modes.c_lflag &= !libc::ECHO;
        }
        if keys {
            modes.c_lflag &= !libc::ICANON;
            modes.c_cc[libc::VMIN] = 1;
            modes.c_cc[libc::VTIME] = 0;
        }
        input.set(&modes);
        Some(input)
    }
    fn set(&self, modes: &TerminalModes) {
        if let Ok(_mask) = BlockedSignals::new(&[libc::SIGTTOU]) {
            // SAFETY: modes is a previously captured initialized termios value.
            unsafe { libc::tcsetattr(self.0.as_raw_fd(), libc::TCSADRAIN, modes) };
        }
    }
}

impl Drop for KeyInput {
    fn drop(&mut self) {
        self.set(&self.1);
    }
}

pub(crate) fn current_terminal_modes() -> Option<TerminalModes> {
    let tty = File::options()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    let mut modes = MaybeUninit::uninit();
    // SAFETY: tcgetattr initializes modes on success.
    if unsafe { libc::tcgetattr(tty.as_raw_fd(), modes.as_mut_ptr()) } < 0 {
        return None;
    }
    Some(unsafe { modes.assume_init() })
}

pub(crate) fn restore_terminal_modes(modes: &TerminalModes) -> io::Result<()> {
    let tty = File::options().read(true).write(true).open("/dev/tty")?;
    let _mask = BlockedSignals::new(&[libc::SIGTTOU])?;
    // SAFETY: modes is a previously captured initialized termios value.
    if unsafe { libc::tcsetattr(tty.as_raw_fd(), libc::TCSADRAIN, modes) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
impl Child {
    /// Wait for the end without taking the status. ^Z stops a program that
    /// nobody could continue later, so it goes on at once.
    pub(crate) fn outlast_stops(&self) {
        loop {
            let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
            let wait = |info: &mut MaybeUninit<libc::siginfo_t>, flags| unsafe {
                libc::waitid(libc::P_PID, self.0 as _, info.as_mut_ptr(), flags)
            };
            if wait(&mut info, libc::WEXITED | libc::WSTOPPED | libc::WNOWAIT) < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            // SAFETY: waitid filled in the record of a child.
            let (code, sig) = unsafe {
                let info = info.assume_init();
                (info.si_code, info.si_status())
            };
            if code != libc::CLD_STOPPED {
                return;
            }
            wait(&mut info, libc::WSTOPPED);
            // Its own children stopped with it. Any other stop is not a key's.
            if sig == libc::SIGTSTP {
                unsafe { libc::kill(0, libc::SIGCONT) };
            }
        }
    }

    pub(crate) fn wait_usage(
        &self,
        block: bool,
    ) -> io::Result<Option<(i32, Option<crate::timing::ProcessUsage>)>> {
        let mut usage = MaybeUninit::<libc::rusage>::uninit();
        let mut status = 0;
        let flags = if block { 0 } else { libc::WNOHANG };
        loop {
            // SAFETY: this pid is our child and both output pointers are writable.
            let result = unsafe { libc::wait4(self.0, &mut status, flags, usage.as_mut_ptr()) };
            if result == 0 {
                return Ok(None);
            }
            if result > 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        let code = if libc::WIFSIGNALED(status) {
            128 + libc::WTERMSIG(status)
        } else {
            libc::WEXITSTATUS(status)
        };
        // SAFETY: wait4 returned a child and initialized its resource usage.
        let usage = unsafe { usage.assume_init() };
        let cpu =
            [usage.ru_utime, usage.ru_stime].map(|t| t.tv_sec as f64 + t.tv_usec as f64 / 1e6);
        Ok(Some((
            code,
            Some(crate::timing::ProcessUsage {
                cpu,
                counters: usage_counters(&usage),
            }),
        )))
    }

    pub(crate) fn wait(self) -> io::Result<i32> {
        let mut status = 0;
        loop {
            // SAFETY: this pid is our successfully spawned child; status is writable.
            if unsafe { libc::waitpid(self.0, &mut status, 0) } >= 0 {
                break;
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        Ok(if libc::WIFSIGNALED(status) {
            128 + libc::WTERMSIG(status)
        } else {
            libc::WEXITSTATUS(status)
        })
    }
}

/// Every account in the password database with its home directory.
pub(super) fn user_homes() -> std::collections::BTreeMap<Vec<u8>, Vec<u8>> {
    // getpwent keeps one position for the whole process.
    static DATABASE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let mut homes = std::collections::BTreeMap::new();
    // SAFETY: the lock keeps this walk to one thread. Each record is copied
    // before the next call may overwrite it.
    unsafe {
        libc::setpwent();
        while let Some(entry) = libc::getpwent().as_ref() {
            if entry.pw_name.is_null() || entry.pw_dir.is_null() {
                continue;
            }
            homes
                .entry(CStr::from_ptr(entry.pw_name).to_bytes().to_vec())
                .or_insert_with(|| CStr::from_ptr(entry.pw_dir).to_bytes().to_vec());
        }
        libc::endpwent();
    }
    homes
}

/// The names and ids of the groups this process belongs to.
pub(crate) fn user_groups() -> std::collections::BTreeMap<Vec<u8>, Vec<u8>> {
    let mut ids = vec![0; 64];
    loop {
        // SAFETY: the buffer holds as many ids as the length says.
        let n = unsafe { libc::getgroups(ids.len() as libc::c_int, ids.as_mut_ptr()) };
        match usize::try_from(n) {
            Ok(n) => {
                ids.truncate(n);
                break;
            }
            Err(_) if ids.len() < 1 << 17 => ids.resize(ids.len() * 2, 0),
            Err(_) => {
                ids.clear();
                break;
            }
        }
    }
    group_names(ids, unsafe { libc::getegid() })
}

/// getgroups may leave out the effective group, `own`.
fn group_names(
    ids: Vec<libc::gid_t>,
    own: libc::gid_t,
) -> std::collections::BTreeMap<Vec<u8>, Vec<u8>> {
    ids.into_iter()
        .chain([own])
        .filter_map(|id| Some((id_name(id, true)?.into_bytes(), id.to_string().into_bytes())))
        .collect()
}

#[cfg(test)]
#[test]
fn group_names_include_the_effective_group() {
    let own = identity("EGID");
    let expected = id_name(own, true).map(|name| (name.into_bytes(), own.to_string().into_bytes()));
    assert_eq!(group_names(Vec::new(), own), expected.into_iter().collect());
}

pub(super) fn user_home(name: &[u8]) -> Option<Vec<u8>> {
    let name = CString::new(name).ok()?;
    let name = name.as_ptr();
    // SAFETY: the name ends in NUL, and the record is found when it is read.
    find_record(
        |entry, buf, len, found| unsafe { libc::getpwnam_r(name, entry, buf, len, found) },
        |user: &libc::passwd| unsafe { CStr::from_ptr(user.pw_dir) }.to_bytes().into(),
    )
    .ok()?
}

pub(crate) fn read_event(
    file: &File,
    timeout: std::time::Duration,
) -> io::Result<Option<ReadEvent>> {
    let mut fd = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd refers to the borrowed file and the poll array contains one entry.
    let result =
        unsafe { libc::poll(&mut fd, 1, timeout.as_millis().min(i32::MAX as u128) as i32) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else if fd.revents & libc::POLLNVAL != 0 {
        Err(io::Error::from_raw_os_error(libc::EBADF))
    } else if fd.revents & libc::POLLIN != 0 {
        Ok(Some(ReadEvent::Data))
    } else if fd.revents & libc::POLLHUP != 0 {
        Ok(Some(ReadEvent::Hangup))
    } else if fd.revents & libc::POLLERR != 0 {
        Ok(Some(ReadEvent::Error))
    } else {
        Ok(None)
    }
}

#[cfg(target_os = "linux")]
mod directory_watch;
#[cfg(target_os = "linux")]
pub(crate) use directory_watch::DirectoryWatch;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use directory_watch::UNWATCHED;

/// A PATH directory's identity and modification time. Creating, deleting or
/// renaming an entry updates the time, and following a retargeted link
/// changes the identity. One stat, for directories no watch covers (a
/// Windows drive under WSL, or a filesystem without inotify).
/// `Err` when the path does not exist; `Ok(None)` when it is not a directory.
#[cfg(target_os = "linux")]
pub(crate) fn directory_stamp(path: &Path) -> Result<Option<u64>, ()> {
    use std::hash::{Hash, Hasher};
    use std::os::unix::fs::MetadataExt;
    let meta = match path.metadata() {
        Ok(meta) => meta,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(());
        }
        Err(_) => return Ok(None),
    };
    if !meta.is_dir() {
        return Ok(None);
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec()).hash(&mut hasher);
    Ok(Some(hasher.finish()))
}

/// Whether the directory last changed long enough ago that its next change
/// gets another time. The kernel's file times move in steps of up to 10 ms.
#[cfg(target_os = "linux")]
pub(crate) fn directory_settled(path: &Path) -> bool {
    path.metadata()
        .and_then(|meta| meta.modified())
        .is_ok_and(|time| {
            time.elapsed()
                .is_ok_and(|age| age > std::time::Duration::from_millis(100))
        })
}

/// Every Linux directory has a usable stamp (see `directory_stamp`).
#[cfg(target_os = "linux")]
pub(crate) fn stamped_volume(_: &Path) -> bool {
    true
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn local_index_watches_rename_and_chmod_but_excludes_wsl_drives() {
    use std::os::unix::fs::PermissionsExt;
    assert!(DirectoryWatch::windows_mount(Path::new("/mnt/c/Windows")));
    assert!(DirectoryWatch::windows_mount(Path::new("/mnt/D")));
    assert!(!DirectoryWatch::windows_mount(Path::new("/mnt/cache")));
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let dir = root.path().join("bin");
    std::fs::create_dir(&dir).unwrap();
    let outside = root.path().join("new");
    std::fs::write(&outside, []).unwrap();
    let moved = DirectoryWatch::new(&dir).unwrap();
    assert!(!moved.changed());
    let inside = dir.join("new");
    std::fs::rename(outside, &inside).unwrap();
    assert!(moved.changed());
    let mode = DirectoryWatch::new(&dir).unwrap();
    std::fs::set_permissions(&inside, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(mode.changed());
}

const XATTR_MAX: usize = 1024 * 1024;

#[cfg(not(target_os = "linux"))]
fn unsupported_xattr() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "extended attributes are not supported on this system",
    )
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn xattr_get(_path: &Path, _name: &str, _follow: bool) -> io::Result<Vec<u8>> {
    Err(unsupported_xattr())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn xattr_set(_path: &Path, _name: &str, _value: &[u8], _follow: bool) -> io::Result<()> {
    Err(unsupported_xattr())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn xattr_remove(_path: &Path, _name: &str, _follow: bool) -> io::Result<()> {
    Err(unsupported_xattr())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn xattr_list(_path: &Path, _follow: bool) -> io::Result<Vec<String>> {
    Err(unsupported_xattr())
}

#[cfg(target_os = "linux")]
fn no_attribute(path: &Path, follow: bool, err: io::Error) -> io::Error {
    let symlink =
        !follow && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    if err.raw_os_error() == Some(libc::ENODATA) && !symlink {
        io::Error::new(io::ErrorKind::NotFound, "no such attribute")
    } else {
        err
    }
}

#[cfg(target_os = "linux")]
fn xattr_pair(path: &Path, name: &str) -> io::Result<(CString, CString)> {
    if name.is_empty() || name.len() > 255 || name.as_bytes().contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid attribute name",
        ));
    }
    let name = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid attribute name"))?;
    Ok((cstr(path.as_os_str())?, name))
}

/// Query with an empty buffer, then read into a buffer of the reported size.
#[cfg(target_os = "linux")]
fn read_xattr(
    path: &Path,
    follow: bool,
    call: impl Fn(*mut libc::c_void, usize) -> isize,
) -> io::Result<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    for _ in 0..8 {
        let rc = call(
            if buf.is_empty() {
                ptr::null_mut()
            } else {
                buf.as_mut_ptr().cast()
            },
            buf.len(),
        );
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ERANGE) {
                buf.clear();
                continue;
            }
            return Err(no_attribute(path, follow, err));
        }
        let n = rc as usize;
        if n > XATTR_MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "attribute value too large",
            ));
        }
        if buf.len() == n {
            return Ok(buf);
        }
        buf.resize(n, 0);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "attribute size changed",
    ))
}

#[cfg(target_os = "linux")]
pub(crate) fn xattr_get(path: &Path, name: &str, follow: bool) -> io::Result<Vec<u8>> {
    let (c_path, c_name) = xattr_pair(path, name)?;
    read_xattr(path, follow, |ptr, len| unsafe {
        if follow {
            libc::getxattr(c_path.as_ptr(), c_name.as_ptr(), ptr, len)
        } else {
            libc::lgetxattr(c_path.as_ptr(), c_name.as_ptr(), ptr, len)
        }
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn xattr_set(path: &Path, name: &str, value: &[u8], follow: bool) -> io::Result<()> {
    if value.len() > XATTR_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "attribute value too large",
        ));
    }
    let (c_path, c_name) = xattr_pair(path, name)?;
    let ptr = if value.is_empty() {
        ptr::null()
    } else {
        value.as_ptr().cast::<libc::c_void>()
    };
    let rc = unsafe {
        if follow {
            libc::setxattr(c_path.as_ptr(), c_name.as_ptr(), ptr, value.len(), 0)
        } else {
            libc::lsetxattr(c_path.as_ptr(), c_name.as_ptr(), ptr, value.len(), 0)
        }
    };
    if rc < 0 {
        Err(no_attribute(path, follow, io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn xattr_remove(path: &Path, name: &str, follow: bool) -> io::Result<()> {
    let (c_path, c_name) = xattr_pair(path, name)?;
    let rc = unsafe {
        if follow {
            libc::removexattr(c_path.as_ptr(), c_name.as_ptr())
        } else {
            libc::lremovexattr(c_path.as_ptr(), c_name.as_ptr())
        }
    };
    if rc < 0 {
        Err(no_attribute(path, follow, io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn xattr_list(path: &Path, follow: bool) -> io::Result<Vec<String>> {
    let c_path = cstr(path.as_os_str())?;
    let bytes = read_xattr(path, follow, |ptr, len| unsafe {
        if follow {
            libc::listxattr(c_path.as_ptr(), ptr.cast::<libc::c_char>(), len)
        } else {
            libc::llistxattr(c_path.as_ptr(), ptr.cast::<libc::c_char>(), len)
        }
    })?;
    Ok(bytes
        .split(|b| *b == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect())
}

#[cfg(test)]
#[path = "../tests/unix_descriptors.rs"]
mod descriptor_tests;
