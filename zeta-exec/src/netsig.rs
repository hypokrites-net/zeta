//! zeta's signals through the Liminal Net signal client (T997b). The client is a
//! POSIX pass-through on Unix (kill/killpg, the process keeps its own sigaction
//! handlers) and delivers over the node network on Windows, where a thread takes
//! each delivered signal and runs it like a POSIX one: the trap (queued for the
//! shell's usual dispatch), nothing when ignored, else the default action.
//! The client is synchronous with its own threads; zeta has no tokio runtime.
use liminal_net::{Exit, Outcome, Signal, SignalTarget, Signals, signals::Backend};
use std::io;
use std::sync::{
    OnceLock,
    atomic::{AtomicU32, AtomicU64, Ordering},
};

static CLIENT: OnceLock<Option<Signals>> = OnceLock::new();
static PGID: AtomicU32 = AtomicU32::new(0);
/// Network delivery only: the signals with a handler, and those ignored.
static WATCHED: AtomicU64 = AtomicU64::new(0);
static IGNORED: AtomicU64 = AtomicU64::new(0);
/// Signals this process has taken from its queue and acted on.
static TAKEN: AtomicU64 = AtomicU64::new(0);
/// Whether this process serves its own queue.
static SERVING: AtomicU32 = AtomicU32::new(0);

/// A Windows subshell has no OS process. Publish a positive, odd virtual
/// pid on first observation, keeping the registration alive with the runtime.
/// The shell drains this queue itself, never through the process exit thread.
#[cfg(windows)]
pub(crate) struct Subshell {
    pid: u32,
    // Earlier pipeline stages run in nested subshells. A signal to any
    // enclosing subshell must also reach their external programs.
    pub(crate) lineage: Vec<u32>,
    handle: OnceLock<Option<liminal_net::signals::Handle>>,
}

#[cfg(windows)]
impl Subshell {
    pub(crate) fn is_virtual(pid: i32) -> bool {
        pid > 0 && pid & 0x4000_0001 == 0x4000_0001
    }

    pub(crate) fn new(parent: Option<&Self>) -> Self {
        static NEXT: OnceLock<AtomicU32> = OnceLock::new();
        // Randomize the starting point across processes, then walk the
        // upper half of the signed pid space without reusing live ids.
        let next = NEXT.get_or_init(|| {
            use std::hash::BuildHasher;
            AtomicU32::new(std::hash::RandomState::new().hash_one(std::process::id()) as u32)
        });
        let pid = (next.fetch_add(2, Ordering::Relaxed) & 0x3fff_ffff) | 0x4000_0001;
        let mut lineage = parent.map(|p| p.lineage.clone()).unwrap_or_default();
        lineage.push(pid);
        Self {
            pid,
            lineage,
            handle: OnceLock::new(),
        }
    }

    pub(crate) fn pid(&self) -> u32 {
        self.handle
            .get_or_init(|| client()?.register(self.pid, pgid()).ok());
        self.pid
    }

    pub(crate) fn registered(&self) -> bool {
        self.handle.get().is_some_and(Option::is_some)
    }

    pub(crate) fn receive(&self) -> Option<Signal> {
        Some(self.handle.get()?.as_ref()?.try_recv()?.signal)
    }

    pub(crate) fn terminated(&self, signal: Signal) {
        drop(crate::platform::end_programs(
            Some(self.pid),
            signal.number(),
        ));
        if let Some(Some(handle)) = self.handle.get() {
            handle.report_exit(Exit::Signaled(signal));
        }
    }
}

/// Built on first use. Under POSIX it starts no threads (a forking shell stays safe).
fn client() -> Option<&'static Signals> {
    CLIENT.get_or_init(|| Signals::from_env().ok()).as_ref()
}

/// This process's group: its own pid unless it joined another.
pub(crate) fn pgid() -> u32 {
    match PGID.load(Ordering::Relaxed) {
        0 => std::process::id(),
        g => g,
    }
}

/// Registers this process (and its group; 0 = a group of its own). Under the
/// POSIX backend registration serves nothing, so nothing is started.
pub fn start(pgid: u32) {
    PGID.store(pgid, Ordering::Relaxed);
    if Backend::native() != Backend::Network {
        return;
    }
    SERVING.store(1, Ordering::Relaxed);
    let _ = std::thread::Builder::new()
        .name("zeta-signals".into())
        .spawn(|| {
            let Some(client) = client() else { return };
            let Ok(handle) = client.register(std::process::id(), self::pgid()) else {
                return;
            };
            while let Some(fire) = handle.recv() {
                act(&handle, fire.signal.number());
                TAKEN.fetch_add(1, Ordering::Release);
            }
        });
}

/// Records the shell's disposition of `sig` for network delivery.
#[cfg_attr(unix, allow(dead_code))]
pub(crate) fn dispose(sig: i32, watched: bool, ignored: bool) {
    if !(1..64).contains(&sig) {
        return;
    }
    let bit = 1u64 << sig;
    let set = |cell: &AtomicU64, on: bool| {
        if on {
            cell.fetch_or(bit, Ordering::Relaxed);
        } else {
            cell.fetch_and(!bit, Ordering::Relaxed);
        }
    };
    set(&WATCHED, watched);
    set(&IGNORED, ignored);
}

/// What a delivered signal does, as POSIX would: KILL ends the process, an
/// ignored signal does nothing, a handled one is queued for its trap, and the
/// rest take the default action (stop signals cannot stop a Windows process).
fn act(handle: &liminal_net::signals::Handle, sig: i32) {
    let bit = 1u64.checked_shl(sig as u32).unwrap_or(0);
    if sig != 9 {
        if IGNORED.load(Ordering::Relaxed) & bit != 0 {
            return;
        }
        if WATCHED.load(Ordering::Relaxed) & bit != 0 {
            crate::signals::queue(sig);
            return;
        }
        if default_ignored(sig) {
            return;
        }
    }
    #[cfg(windows)]
    let _launch_guard = crate::platform::end_programs(None, sig);
    if let Some(signal) = Signal::from_number(sig) {
        handle.report_exit(Exit::Signaled(signal));
    }
    // The parent reads 128 + N, zeta's "killed by signal N" on Windows.
    std::process::exit(128 + sig);
}

pub(crate) fn default_ignored(sig: i32) -> bool {
    // 0 probe, CHLD, CONT, STOP, TSTP, TTIN, TTOU, URG, WINCH
    matches!(sig, 0 | 17..=23 | 28)
}

/// Sends `sig` (this system's number) to `target` through the client.
/// `None`: the target is not a Liminal party; the caller falls back.
pub(crate) fn send(target: SignalTarget, sig: i32) -> Option<io::Result<()>> {
    let signal = if sig == 0 {
        Signal::from_number(0)
    } else {
        // Unix numbers are the system's own; Windows uses Linux's, as the client does.
        #[cfg(unix)]
        let found = Signal::all().find(|s| s.native() == Some(sig));
        #[cfg(not(unix))]
        let found = Signal::from_number(sig);
        found
    };
    let Some(signal) = signal else {
        return Some(Err(io::Error::from(io::ErrorKind::InvalidInput)));
    };
    let client = client()?;
    let me = std::process::id();
    let to_self = SERVING.load(Ordering::Relaxed) != 0
        && sig != 0
        && match target {
            SignalTarget::Pid(p) => p == me,
            SignalTarget::Group(g) => g == pgid(),
            SignalTarget::Object(_) => false,
        };
    let before = TAKEN.load(Ordering::Acquire);
    match client.send(&target, signal) {
        Outcome::Delivered(_) => {
            if to_self {
                // As kill(2) to oneself: the signal is acted on before kill returns.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while TAKEN.load(Ordering::Acquire) == before
                    && std::time::Instant::now() < deadline
                {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            Some(Ok(()))
        }
        Outcome::NoSuchTarget => None,
        Outcome::Refused(why) => Some(Err(refusal(&why))),
    }
}

/// The system's own error when the refusal carries one (POSIX's errno text).
fn refusal(why: &str) -> io::Error {
    why.rsplit_once("(os error ")
        .and_then(|(_, n)| n.strip_suffix(')')?.parse().ok())
        .map_or_else(
            || io::Error::other(why.to_owned()),
            io::Error::from_raw_os_error,
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_signal_numbers_are_rejected_without_delivery() {
        for sig in [i32::MIN, -100, -1, 65, 1000, i32::MAX] {
            let result = send(SignalTarget::Pid(0), sig).expect("invalid signal must be rejected");
            assert_eq!(
                result.unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{sig}"
            );
        }
    }

    #[test]
    fn disposition_rejects_out_of_range_and_toggles_boundary_bits() {
        let mask = (1u64 << 1) | (1u64 << 63);
        dispose(1, true, false);
        dispose(63, true, true);
        assert_eq!(WATCHED.load(Ordering::Relaxed) & mask, mask);
        assert_eq!(IGNORED.load(Ordering::Relaxed) & mask, 1u64 << 63);
        for sig in [i32::MIN, -1, 0, 64, i32::MAX] {
            dispose(sig, false, false);
        }
        assert_eq!(WATCHED.load(Ordering::Relaxed) & mask, mask);
        assert_eq!(IGNORED.load(Ordering::Relaxed) & mask, 1u64 << 63);
        dispose(1, false, false);
        dispose(63, false, false);
        assert_eq!(WATCHED.load(Ordering::Relaxed) & mask, 0);
        assert_eq!(IGNORED.load(Ordering::Relaxed) & mask, 0);
    }

    #[test]
    fn refusal_parses_only_complete_numeric_suffixes() {
        for (input, expected) in [
            ("(os error 2)", 2),
            ("x (os error 13)", 13),
            ("x (os error -1)", -1),
        ] {
            assert_eq!(refusal(input).raw_os_error(), Some(expected));
        }
        for input in [
            "",
            "(os error )",
            "(os error x)",
            "(os error 2",
            "(os error 2) trailing",
        ] {
            let error = refusal(input);
            assert_eq!(error.raw_os_error(), None);
            assert_eq!(error.to_string(), input);
        }
    }

    #[test]
    fn default_disposition_covers_edges() {
        for sig in [0, 17, 23, 28] {
            assert!(default_ignored(sig));
        }
        for sig in [i32::MIN, -1, 1, 16, 24, 27, 29, i32::MAX] {
            assert!(!default_ignored(sig));
        }
    }
    #[test]
    fn refusals_keep_the_system_error() {
        assert_eq!(
            refusal("Operation not permitted (os error 1)").raw_os_error(),
            Some(1)
        );
        assert_eq!(refusal("no").raw_os_error(), None);
    }
    #[test]
    fn stop_and_child_signals_are_ignored_by_default() {
        for sig in [17, 18, 19, 20, 21, 22, 23, 28] {
            assert!(default_ignored(sig), "{sig}");
        }
        for sig in [1, 2, 3, 9, 13, 14, 15, 10, 12] {
            assert!(!default_ignored(sig), "{sig}");
        }
    }
}
