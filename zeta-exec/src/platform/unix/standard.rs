//! The descriptors a process starts with. Redirections live in the shell's
//! table, so what nobody uses any more has to be let go here as well: a
//! number that still leads to the caller's pipe keeps its reader waiting.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// This process is the shell's own, and its descriptors have no other user.
static OWNED: AtomicBool = AtomicBool::new(false);
/// Which of the numbers 0 to 2 follow the shell's table, one bit for each.
static MIRRORED: AtomicU8 = AtomicU8::new(0);
/// Which of the numbers 0 to 2 were closed when the process began. Rust opens
/// /dev/null there before `main`.
static CLOSED: AtomicU8 = AtomicU8::new(0);

#[cfg(target_os = "linux")]
extern "C" fn note_closed() {
    for fd in 0..3 {
        // SAFETY: the call takes numbers only.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
            CLOSED.fetch_or(1 << fd, Ordering::Relaxed);
        }
    }
}
// SAFETY: the C library calls what is listed here once, before Rust starts,
// and note_closed needs nothing that Rust sets up.
#[cfg(target_os = "linux")]
#[used]
#[unsafe(link_section = ".init_array")]
static NOTE_CLOSED: extern "C" fn() = note_closed;

/// The program that calls this is the shell and nothing else: the table takes
/// the descriptors over instead of copying them.
pub fn own_descriptors() {
    OWNED.store(true, Ordering::Relaxed);
}

/// The table of the descriptors in `open` that were handed to this process.
pub(super) fn table(open: Vec<i32>) -> io::Result<Descriptors> {
    let owned = OWNED.swap(false, Ordering::Relaxed);
    let closed = CLOSED.load(Ordering::Relaxed);
    let mut table = Descriptors::from([(0, None), (1, None), (2, None)]);
    for fd in open {
        // SAFETY: fcntl returns EBADF if a descriptor is no longer live.
        // The interpreter's own ones have the close-on-exec flag.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } != 0 {
            continue;
        }
        let standard = fd < 3;
        if standard && owned {
            MIRRORED.fetch_or(1 << fd, Ordering::Relaxed);
        }
        if standard && closed & 1 << fd != 0 {
            continue;
        }
        // Numbers below 10 are the user's.
        let file = if standard || !owned {
            match duplicate(fd, 10).or_else(|_| duplicate(fd, 3)) {
                // There is room for the user's descriptors only.
                Err(_) if owned => {
                    MIRRORED.fetch_and(!(1 << fd), Ordering::Relaxed);
                    adopt(fd)
                }
                copy => copy?,
            }
        } else {
            adopt(fd)
        };
        table.insert(fd, Some(Arc::new(file.into())));
    }
    Ok(table)
}

fn adopt(fd: i32) -> OwnedFd {
    // SAFETY: fd is open, and nothing else in this process owns it.
    unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        OwnedFd::from_raw_fd(fd)
    }
}

/// The shell of this process replaced or closed `fd` for good. One of the
/// numbers 0 to 2 follows, for messages of the runtime and to let go of the
/// old file, but stays open: a later file must not land there. A terminal
/// stays, because the line editor reads and writes it by number.
pub(crate) fn mirror(fd: i32, file: Option<&File>) {
    if !(0..3).contains(&fd) || MIRRORED.load(Ordering::Relaxed) & 1 << fd == 0 {
        return;
    }
    let null;
    let file = match file {
        Some(file) => file,
        None => match File::options().read(true).write(true).open("/dev/null") {
            Ok(file) => {
                null = file;
                &null
            }
            Err(_) => return,
        },
    };
    // SAFETY: the calls take numbers, and this process owns this one.
    unsafe {
        if libc::isatty(fd) == 0 {
            libc::dup2(file.as_raw_fd(), fd);
        }
    }
}

/// In a forked child whose table has the real numbers.
pub(super) fn unmirror() {
    MIRRORED.store(0, Ordering::Relaxed);
}
