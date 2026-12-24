//! The system's part of `clone`: the shell's process goes on a second time, as
//! the leader of a session on another terminal.
use super::*;
use std::sync::Mutex;

/// The copies of this shell that have not been waited for. They are no jobs.
/// A thread that waits for each would keep the shell from forking again.
static COPIES: Mutex<Vec<libc::pid_t>> = Mutex::new(Vec::new());

/// Open the terminal for the copy. It does not become this process's own.
pub(crate) fn open_terminal(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(path)
}

/// Go on in a child as well, which leads a session of its own. The parent gets
/// the child's ID, and the child None.
///
/// The caller has checked that no other thread evaluates. Those that are left
/// copy a pipe or wait for a process, so the only lock one of them can hold is
/// the allocator's, and the C library sees to that one in fork.
pub(crate) fn fork_session() -> io::Result<Option<u32>> {
    apply_deferred_terminal_modes();
    // The copy is in the shell's process group until it has a session. What the
    // terminal sends to the group before that is not for the copy.
    let every: Vec<i32> = (1..=64).collect();
    let blocked = BlockedSignals::new(&every)?;
    // SAFETY: see above. The child keeps the stack and the heap of this thread.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid > 0 {
        COPIES.lock().unwrap().push(pid);
        return Ok(Some(pid as u32));
    }
    // A new process leads no group, so this cannot fail.
    unsafe { libc::setsid() };
    discard_pending();
    crate::signals::clear_pending();
    COPIES.lock().unwrap().clear();
    drop(blocked);
    Ok(None)
}

/// Take back the blocked signals that have arrived.
fn discard_pending() {
    // SAFETY: the sets are initialized before they are read, and sigwait only
    // takes a signal that is pending.
    unsafe {
        let mut pending = MaybeUninit::uninit();
        if libc::sigpending(pending.as_mut_ptr()) < 0 {
            return;
        }
        let pending = pending.assume_init();
        for sig in (1..=64).filter(|&sig| libc::sigismember(&pending, sig) == 1) {
            let mut one = MaybeUninit::uninit();
            libc::sigemptyset(one.as_mut_ptr());
            let mut one = one.assume_init();
            libc::sigaddset(&mut one, sig);
            let mut got = 0;
            libc::sigwait(&one, &mut got);
        }
    }
}

/// Collect the copies that have ended. True if there was one.
pub(crate) fn reap_copies() -> bool {
    let mut copies = COPIES.lock().unwrap();
    let before = copies.len();
    // SAFETY: waitpid gets no pointer. The IDs are those of own children.
    copies.retain(|&pid| unsafe { libc::waitpid(pid, ptr::null_mut(), libc::WNOHANG) } == 0);
    copies.len() != before
}

/// Whether a child has ended that nobody has waited for.
pub(crate) fn child_ended() -> bool {
    // SAFETY: a zeroed siginfo is valid, and WNOWAIT leaves the child as it is.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        libc::waitid(libc::P_ALL, 0, &mut info, options) == 0 && info.si_signo != 0
    }
}

/// Make `tty` the terminal of this process, which has just got its session:
/// its standard streams and, if the system allows it, its controlling terminal.
///
/// Every other descriptor that leads to the old terminal or the old standard
/// input goes to the new one. Pipes, sockets and the files in `release` are let
/// go, as the first shell waits for their end. `keep` has the exceptions.
/// Owners of such descriptors further up the stack still close them, so their
/// numbers stay in use.
///
/// Returns new handles for the three streams and whether the terminal is this
/// session's.
pub(crate) fn enter_terminal(
    tty: File,
    keep: &[i32],
    release: &[i32],
) -> io::Result<([File; 3], bool)> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    let own = [tty.as_raw_fd(), null.as_raw_fd()];
    let replace = |fd: i32, file: &File| {
        // SAFETY: `fd` is open, and its owner keeps a valid descriptor.
        let result = unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 {
                return Ok(());
            }
            let close = if flags & libc::FD_CLOEXEC == 0 {
                0
            } else {
                libc::O_CLOEXEC
            };
            libc::dup3(file.as_raw_fd(), fd, close)
        };
        check(result.min(0))
    };
    let file = |fd: i32| {
        let mut stat = MaybeUninit::uninit();
        // SAFETY: fstat fills the record if it succeeds.
        let known = unsafe { libc::fstat(fd, stat.as_mut_ptr()) } == 0;
        known.then(|| unsafe { stat.assume_init() })
    };
    let input = file(0).map(|stat| (stat.st_dev, stat.st_ino));
    for fd in open_descriptors()? {
        if fd <= 2 || own.contains(&fd) || keep.contains(&fd) {
            continue;
        }
        let Some(stat) = file(fd) else { continue };
        // SAFETY: isatty only looks at the descriptor.
        let terminal = unsafe { libc::isatty(fd) } == 1;
        if terminal || input == Some((stat.st_dev, stat.st_ino)) {
            replace(fd, &tty)?;
        } else if release.contains(&fd)
            || matches!(stat.st_mode & libc::S_IFMT, libc::S_IFIFO | libc::S_IFSOCK)
        {
            replace(fd, &null)?;
        }
    }
    let mut streams = Vec::new();
    for fd in 0..=2 {
        // SAFETY: both descriptors are open, or `fd` is free.
        if unsafe { libc::dup2(tty.as_raw_fd(), fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
        streams.push(File::from(duplicate(fd, 3)?));
    }
    // SAFETY: TIOCSCTTY takes a number.
    unsafe { libc::ioctl(0, libc::TIOCSCTTY as _, 0) };
    let controlling = File::open("/dev/tty").is_ok();
    let streams = streams.try_into().expect("three streams");
    Ok((streams, controlling))
}
