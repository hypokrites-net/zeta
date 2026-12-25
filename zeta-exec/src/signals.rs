// Trap dispatch follows Src/signals.c. Copyright (c) 1992-1997 Paul Falstad.
// See THIRD-PARTY-NOTICES.md. Windows uses the Linux signal vocabulary at the shell boundary.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
static PENDING: AtomicU32 = AtomicU32::new(0);
/// Counts the interrupts, for the subshells that run in this process. Only
/// the shell with the handlers takes them out of PENDING.
static INTERRUPTS: AtomicU32 = AtomicU32::new(0);
const INT: u32 = 1 << 2;
#[cfg(unix)]
pub(crate) fn clear_pending() {
    PENDING.store(0, Ordering::Relaxed);
}
pub(crate) fn pending() -> bool {
    PENDING.load(Ordering::Relaxed) != 0
}

/// A hangup waits to be taken: whatever blocks the shell is to give up.
pub(crate) fn hangup_pending() -> bool {
    PENDING.load(Ordering::Relaxed) & (1 << 1) != 0
}

/// No trap takes HUP: it ends this shell.
static HUP_ENDS: AtomicBool = AtomicBool::new(false);
static HUNG_UP: AtomicBool = AtomicBool::new(false);
/// Wait a moment for the HUP of a terminal that has gone. Another thread may
/// take the signal just after this one has seen the end of the input.
pub(crate) fn await_hangup() {
    let start = std::time::Instant::now();
    while HUP_ENDS.load(Ordering::Relaxed)
        && !hangup_pending()
        && start.elapsed() < std::time::Duration::from_secs(1)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
/// A hangup ends the shell. Its subshells in this process end with it.
pub(crate) fn hung_up() -> bool {
    HUNG_UP.load(Ordering::Relaxed)
}
/// The shell runs its last files and hooks, which a hangup does not end.
pub(super) fn finish() {
    HUP_ENDS.store(false, Ordering::Relaxed);
    if HUNG_UP.swap(false, Ordering::Relaxed) {
        #[cfg(unix)]
        platform::limit_hangup(false);
    }
}

pub(crate) fn queue(sig: i32) {
    if sig == 1 && HUP_ENDS.load(Ordering::Relaxed) && !HUNG_UP.swap(true, Ordering::Relaxed) {
        platform::hang_up_group();
    }
    if (1..32).contains(&sig) {
        if 1 << sig == INT {
            INTERRUPTS.fetch_add(1, Ordering::Relaxed);
        }
        PENDING.fetch_or(1 << sig, Ordering::Relaxed);
    }
}
/// Whether the CHLD that waits comes from a process that `collect_quietly` took.
#[cfg(unix)]
static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Collect the ended children that are no jobs, and whose end runs no trap:
/// copies made by `clone`, and idle workers. True if there was one.
#[cfg(unix)]
pub(crate) fn collect_quietly() -> bool {
    let ended = platform::reap_copies();
    #[cfg(target_os = "linux")]
    let ended = ended | jobs::reap_retired();
    if ended && PENDING.load(Ordering::Relaxed) & (1 << libc::SIGCHLD) != 0 {
        QUIET.store(true, Ordering::Relaxed);
    }
    ended
}

/// Whether the CHLD that is handled now comes from such processes alone.
#[cfg(unix)]
fn only_quiet_ends() -> bool {
    let mut quiet = QUIET.swap(false, Ordering::Relaxed) | collect_quietly();
    // More of them can end meanwhile.
    while platform::child_ended() {
        if !collect_quietly() {
            return false;
        }
        quiet = true;
    }
    quiet
}

pub(super) type Host = Arc<Mutex<platform::SignalHandlers>>;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Traps {
    actions: Arc<BTreeMap<String, Vec<u8>>>,
    aliases: BTreeMap<&'static str, &'static str>,
}

impl std::ops::Index<&str> for Traps {
    type Output = Vec<u8>;
    fn index(&self, name: &str) -> &Self::Output {
        &self.actions[name]
    }
}

impl Traps {
    pub(super) fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
    pub(super) fn contains_key(&self, sig: &str) -> bool {
        !self.actions.is_empty() && self.actions.contains_key(sig)
    }
    pub(super) fn get(&self, sig: &str) -> Option<&Vec<u8>> {
        if self.actions.is_empty() {
            return None;
        }
        self.actions.get(sig)
    }
    pub(super) fn iter(&self) -> std::collections::btree_map::Iter<'_, String, Vec<u8>> {
        self.actions.iter()
    }
    pub(super) fn insert(&mut self, sig: String, body: Vec<u8>) -> Option<Vec<u8>> {
        self.aliases.remove(sig.as_str());
        Arc::make_mut(&mut self.actions).insert(sig, body)
    }
    pub(super) fn remove(&mut self, sig: &str) -> Option<Vec<u8>> {
        if self.actions.is_empty() || !self.actions.contains_key(sig) {
            return None;
        }
        self.aliases.remove(sig);
        Arc::make_mut(&mut self.actions).remove(sig)
    }
    pub(super) fn retain_by(&mut self, mut keep: impl FnMut(&str, &[u8]) -> bool) {
        if self.actions.is_empty() || self.actions.iter().all(|(sig, body)| keep(sig, body)) {
            return;
        }
        Arc::make_mut(&mut self.actions).retain(|sig, body| keep(sig, body));
        self.aliases.retain(|&k, _| self.actions.contains_key(k));
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        self.aliases == other.aliases
            && (Arc::ptr_eq(&self.actions, &other.actions) || self.actions == other.actions)
    }
    #[cfg(test)]
    pub(super) fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.actions, &other.actions)
    }
}

fn trap_fn_name<'a>(sig: &str, buf: &'a mut [u8; 16]) -> std::borrow::Cow<'a, [u8]> {
    let bytes = sig.as_bytes();
    let len = 4 + bytes.len();
    if len > buf.len() {
        return std::borrow::Cow::Owned(format!("TRAP{sig}").into_bytes());
    }
    buf[..4].copy_from_slice(b"TRAP");
    buf[4..len].copy_from_slice(bytes);
    std::borrow::Cow::Borrowed(&buf[..len])
}
pub(super) const NAMES: &[&str] = &[
    "EXIT", "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "BUS", "FPE", "KILL", "USR1", "SEGV",
    "USR2", "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CONT", "STOP", "TSTP", "TTIN", "TTOU",
    "URG", "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "POLL", "PWR", "SYS",
];
pub(super) fn listed_signals() -> impl Iterator<Item = (i32, String)> {
    let (min, max) = realtime_range();
    (1..NAMES.len() as i32)
        .chain(min..=max)
        .map(|n| (n, signal_name(n).unwrap()))
}

pub(super) fn signal_name(n: i32) -> Option<String> {
    if let Some(&name) = NAMES.get(n as usize) {
        return (n != 0).then(|| name.into());
    }
    let (min, max) = realtime_range();
    if !(min..=max).contains(&n) {
        return None;
    }
    Some(match (n - min, max - n) {
        (0, _) => "RTMIN".into(),
        (_, 0) => "RTMAX".into(),
        (lo, hi) if lo <= hi => format!("RTMIN+{lo}"),
        (_, hi) => format!("RTMAX-{hi}"),
    })
}

fn realtime_range() -> (i32, i32) {
    #[cfg(target_os = "linux")]
    {
        (libc::SIGRTMIN(), libc::SIGRTMAX())
    }
    #[cfg(not(target_os = "linux"))]
    {
        (34, 64)
    }
}

const ALIASES: &[(&str, &str)] = &[
    ("IOT", "ABRT"),
    ("CLD", "CHLD"),
    ("IO", "POLL"),
    ("ERR", "ZERR"),
];

// Numeric syntax is handled separately: -s 9, -n 9 and -l 9 are distinct.
pub(super) fn number(name: &str) -> Option<i32> {
    let name = ALIASES.iter().find(|p| p.0 == name).map_or(name, |p| p.1);
    if let Some(n) = NAMES.iter().position(|&s| s == name) {
        return (n != 0).then_some(n as i32);
    }
    let (min, max) = realtime_range();
    let n = match name {
        "RTMIN" => min,
        "RTMAX" => max,
        s if s.starts_with("RTMIN+") => min.checked_add(s[6..].parse().ok()?)?,
        s if s.starts_with("RTMAX-") => max.checked_sub(s[6..].parse().ok()?)?,
        _ => return None,
    };
    (min..=max).contains(&n).then_some(n)
}

fn trap_names() -> impl Iterator<Item = &'static str> {
    NAMES.iter().copied().chain(["ZERR", "DEBUG"])
}

// getsigidx is case sensitive. Preserve an alias for listing, but deliver
// and remove through the canonical signal slot.
fn trap_name(raw: &[u8]) -> Option<(&'static str, Option<&'static str>)> {
    let s = std::str::from_utf8(raw).ok()?;
    if raw.first().is_some_and(u8::is_ascii_digit) {
        return trap_names().nth(s.parse().ok()?).map(|n| (n, None));
    }
    let name = s.strip_prefix("SIG").unwrap_or(s);
    if let Some(&(alias, canonical)) = ALIASES.iter().find(|p| p.0 == name) {
        return Some((canonical, Some(alias)));
    }
    trap_names().find(|&n| n == name).map(|n| (n, None))
}
/// The bits of `active_traps` that stand for signals, which take neither 0
/// (EXIT) nor those of ZERR and DEBUG.
pub(super) const SIGNAL_TRAPS: u64 = u32::MAX as u64 & !1;

impl Shell<'_> {
    #[cfg(unix)]
    pub(super) fn signal_traps(&self) -> u32 {
        NAMES.iter().enumerate().skip(1).fold(0, |bits, (n, sig)| {
            let trapped = self.traps.contains_key(sig) || self.has_trap_function(sig);
            bits | u32::from(trapped) << n
        })
    }

    /// In-process subshells share the original shell's pid on Unix. Queue its
    /// traps for delivery after the child ends, as when the child is a process.
    #[cfg(unix)]
    pub(super) fn queue_parent_signal(&self, pid: u32, sig: i32) -> bool {
        if !(1..32).contains(&sig)
            || matches!(NAMES[sig as usize], "KILL" | "STOP")
            || self.parent_traps & (1 << sig) == 0
            || self.shell_pid != std::process::id()
            || pid != self.shell_pid
        {
            return false;
        }
        self.local_signals.fetch_or(1 << sig, Ordering::Release);
        true
    }

    /// The interrupts that a new subshell has nothing to do with, or None if
    /// no shell of this process has handlers. One that is still pending counts.
    pub(super) fn interrupts_before(&self) -> Option<u32> {
        self.interrupts.or_else(|| {
            self.host.as_ref().map(|_| {
                let pending = PENDING.load(Ordering::Relaxed) & INT != 0;
                INTERRUPTS
                    .load(Ordering::Relaxed)
                    .wrapping_sub(u32::from(pending))
            })
        })
    }

    pub(super) fn interrupt_waits(&self) -> bool {
        self.interrupted() || self.host.is_some() && PENDING.load(Ordering::Relaxed) & INT != 0
    }

    fn interrupted(&self) -> bool {
        self.interrupts
            .is_some_and(|seen| seen != INTERRUPTS.load(Ordering::Relaxed))
    }

    /// ^C is for every process of the job, so for each subshell that zsh would
    /// have forked. One without a trap ends; the shell around it finds the
    /// interrupt still pending.
    fn subshell_interrupt(&mut self, fds: &Descriptors) -> Option<i32> {
        if !self.interrupted() || self.jump.is_some_and(Jump::exits) {
            return None;
        }
        self.interrupts = Some(INTERRUPTS.load(Ordering::Relaxed));
        if self.traps.get("INT").is_some_and(Vec::is_empty) {
            return None;
        }
        // Src/exec.c, entersubsh: in an interactive shell a subshell does not
        // take over TRAPINT. The shell calls it.
        let trapped =
            self.traps.contains_key("INT") || !self.options.contains_id(opt!("interactive"));
        if !(trapped && self.run_trap("INT", fds, true)) {
            self.interrupts = None;
            self.last = 130;
            self.exit_without_traps();
        }
        Some(2)
    }

    /// After a subshell that ran in this process. With job control only the
    /// subshell gets ^C, so if it went on the shell goes on too.
    pub(super) fn settle_interrupt(&self, before: Option<u32>, child: &Runtime) {
        if self.host.is_some()
            && self.options.contains_id(opt!("monitor"))
            && self.options.contains_id(opt!("interactive"))
            && child.interrupts.is_some()
            && child.interrupts != before
        {
            PENDING.fetch_and(!INT, Ordering::Relaxed);
        }
    }

    /// Src/jobs.c, update_job: a job with the terminal is in a process group
    /// of its own, so the signals of the keys never reach the shell. When one
    /// of them ended the job, the shell acts as if it had got it too.
    fn job_interrupt(&mut self, fds: &Descriptors) -> Option<i32> {
        let sig = self.job_interrupted.take()?;
        let name = NAMES[sig as usize];
        if self.jump.is_some() || self.traps.get(name).is_some_and(Vec::is_empty) {
            return None;
        }
        if !self.run_trap(name, fds, true) {
            self.jump = Some(Jump::TrapInterrupt);
        }
        Some(sig)
    }

    /// ^C was typed at a terminal that gives it as a key.
    pub(super) fn interrupt_key(&mut self, fds: &Descriptors) {
        if !self.run_trap("INT", fds, true) {
            self.last = 130;
            self.jump = Some(Jump::TrapInterrupt);
        }
    }

    pub(super) fn signal_pid(&self, fallback: u32) -> u32 {
        #[cfg(windows)]
        if let Some(target) = &self.signal_target {
            return target.pid();
        }
        fallback
    }

    pub(super) fn polls_signals(&self) -> bool {
        #[cfg(windows)]
        if let Some(target) = &self.signal_target {
            return target.registered();
        }
        self.host.is_some()
    }

    /// Whether a builtin that waits has to look for signals meanwhile.
    pub(super) fn interruptible(&self) -> bool {
        self.polls_signals() || self.interrupts.is_some()
    }

    pub(super) fn signal_ready(&self) -> bool {
        // A subshell without handlers of its own hears of ^C and of a hangup.
        if self.interrupted() || self.interrupts.is_some() && hung_up() {
            return true;
        }
        #[cfg(windows)]
        if self.signal_target.is_some() {
            return self.polls_signals();
        }
        self.interrupts.is_none() && pending()
    }

    pub(super) fn child_environment(&self) -> platform::Environment {
        #[cfg(unix)]
        {
            let mut env = self.environment.clone();
            env.ignored_signals = self.ignored_signals();
            env.ignore_interrupt = env.ignored_signals & 1 << libc::SIGINT != 0;
            env.ignore_quit = env.ignored_signals & 1 << libc::SIGQUIT != 0;
            for (&sig, ignore) in &mut env.substitution_dispositions {
                *ignore = self
                    .traps
                    .get(NAMES[sig as usize])
                    .is_some_and(Vec::is_empty);
            }
            env
        }
        #[cfg(windows)]
        {
            let mut env = self.environment.clone();
            env.signal_owners = self
                .signal_target
                .as_ref()
                .map(|target| target.lineage.clone())
                .unwrap_or_default();
            env
        }
    }
    /// The signals that a command starts with as ignored: those with an empty
    /// trap, and what the shell itself was started with. An interactive shell
    /// starts its commands afresh (Src/init.c, init_signals), and a background
    /// job is a subshell without traps.
    #[cfg(unix)]
    fn ignored_signals(&self) -> u32 {
        let interactive = self.options.contains_id(opt!("interactive"));
        let background =
            self.environment.background_job && !self.options.contains_id(opt!("posixtraps"));
        let mut ignored = if interactive || background {
            0
        } else {
            self.environment.inherited_ignores
        };
        for (n, sig) in NAMES.iter().enumerate().skip(1) {
            if let Some(body) = self.traps.get(sig) {
                let kept = body.is_empty()
                    && !background
                    && !matches!(*sig, "CHLD" | "WINCH")
                    // Src/exec.c, entersubsh.
                    && !(interactive && *sig == "TERM");
                ignored = ignored & !(1 << n) | u32::from(kept) << n;
            } else if self.has_trap_function(sig) {
                ignored &= !(1 << n);
            }
        }
        // Job control's own signals always have their default action.
        ignored & !(1 << libc::SIGTSTP | 1 << libc::SIGTTIN | 1 << libc::SIGTTOU)
    }
    pub(super) fn initialize_signals(&self) -> io::Result<()> {
        for sig in [
            "HUP", "QUIT", "INT", "TERM", "TSTP", "TTIN", "TTOU", "CHLD", "WINCH",
        ] {
            self.sync_trap(sig)
                .map_err(|e| io::Error::other(e.message))?;
        }
        Ok(())
    }
    /// After a fork: the handlers are still those of the traps of the shell
    /// that forked (Src/exec.c, entersubsh).
    #[cfg(unix)]
    pub(super) fn own_signals(&mut self) {
        let Some(host) = self.process_host.take() else {
            return;
        };
        self.interrupts = None;
        clear_pending();
        if self.options.contains_id(opt!("interactive")) {
            for sig in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
                self.environment
                    .substitution_dispositions
                    .entry(sig)
                    .or_default();
            }
        }
        {
            let mut host = host.lock().unwrap();
            // The process stays in the shell's job, which nothing may stop.
            let job =
                [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU].map(|sig| (sig, host.ignores(sig)));
            *host = Default::default();
            for (sig, ignored) in job {
                if ignored {
                    let _ = host.ignore(sig);
                }
            }
        }
        self.host = Some(host);
        for sig in &NAMES[1..] {
            if !matches!(*sig, "TSTP" | "TTIN" | "TTOU")
                || self.traps.contains_key(sig)
                || self.has_trap_function(sig)
            {
                // A signal without a handler keeps the system's action.
                let _ = self.sync_trap(sig);
            }
        }
    }
    pub(super) fn has_trap_function(&self, sig: &str) -> bool {
        if !self.functions.has_traps() {
            return false;
        }
        let mut buf = [0u8; 16];
        self.functions
            .contains_key(trap_fn_name(sig, &mut buf).as_ref())
    }
    pub(super) fn sync_trap(&self, sig: &str) -> Result<()> {
        if matches!(sig, "KILL" | "STOP") {
            return Ok(());
        }
        if let Some(host) = &self.host
            && let Some(n) = NAMES.iter().position(|&s| s == sig)
            && n != 0
        {
            let interactive = self.options.contains_id(opt!("interactive"));
            let installed = self.traps.contains_key(sig) || self.has_trap_function(sig);
            if sig == "HUP" {
                HUP_ENDS.store(interactive && !installed, Ordering::Relaxed);
            }
            let mut host = host.lock().unwrap();
            #[cfg(unix)]
            if self
                .environment
                .substitution_dispositions
                .contains_key(&(n as i32))
            {
                if !installed {
                    return Ok(host.reset(n as i32)?);
                }
                if self.traps.get(sig).is_some_and(Vec::is_empty) {
                    return Ok(host.ignore(n as i32)?);
                }
            }
            let curses = self.curses_handles_signal(sig);
            // zsh keeps its own handlers for these two, whatever the trap.
            if (!matches!(sig, "CHLD" | "WINCH") || curses)
                && self.traps.get(sig).is_some_and(Vec::is_empty)
            {
                host.ignore(n as i32)?;
            } else if installed || curses {
                host.watch(n as i32)?;
            } else if sig == "QUIT"
                || interactive && sig == "TERM"
                || self.options.contains_id(opt!("monitor"))
                    && matches!(sig, "TSTP" | "TTIN" | "TTOU")
            {
                host.ignore(n as i32)?;
            } else if interactive && matches!(sig, "HUP" | "INT" | "CHLD" | "WINCH") {
                #[cfg(windows)]
                if sig == "INT" {
                    platform::heed_interrupts()?;
                }
                host.watch(n as i32)?;
            } else {
                host.unwatch(n as i32);
            }
        }
        Ok(())
    }
    pub(super) fn install_trap(&mut self, name: &str, ignored: bool) -> Result<()> {
        if matches!(name, "KILL" | "STOP") {
            // Keep these entries for listing. The kernel cannot deliver them to a handler.
            return Ok(());
        }
        if self.options.contains_id(opt!("monitor")) && matches!(name, "TSTP" | "TTIN" | "TTOU") {
            return Err(Fault::error(format!(
                "can't trap SIG{name} in interactive shells"
            )));
        }
        if name == "EXIT" {
            self.exit_trap_posix = self.options.contains_id(opt!("posixtraps"));
        }
        if let Some(host) = &self.host
            && let Some(sig) = NAMES.iter().position(|&s| s == name)
            && sig != 0
        {
            if name == "HUP" {
                HUP_ENDS.store(false, Ordering::Relaxed);
            }
            let mut host = host.lock().unwrap();
            #[cfg(unix)]
            if ignored
                && self
                    .environment
                    .substitution_dispositions
                    .contains_key(&(sig as i32))
            {
                return Ok(host.ignore(sig as i32)?);
            }
            if ignored && !matches!(name, "CHLD" | "WINCH") {
                host.ignore(sig as i32)?;
            } else {
                host.watch(sig as i32)?;
            }
        }
        Ok(())
    }
    // getpermtext prints the parsed list with one command per line. Reuse
    // the function body printer, removing its single level of indentation.
    fn trap_text(&self, body: &[u8]) -> Vec<u8> {
        if body.is_empty() {
            return vec![];
        }
        let source = zeta_parse::decode_source(body);
        let options = self.parser_options();
        let Ok(tree) = functions::FunctionTree::compile(&source, source.encoding(), options) else {
            return body.to_vec();
        };
        let f = functions::Function {
            kind: functions::FunctionKind::Body {
                location: (self.name.into(), self.line),
                source: body.into(),
                tree,
                options,
                ksh: false,
                no_alias: true,
            },
            sticky: None,
            trace: Default::default(),
        };
        f.body_text()
            .split(|&b| b == b'\n')
            .map(|line| line.strip_prefix(b"\t").unwrap_or(line))
            .collect::<Vec<_>>()
            .join(&b'\n')
    }
    pub(super) fn trap_builtin(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let args = args.strip_prefix(&[b"--".to_vec()]).unwrap_or(args);
        let Some((action, rest)) = args.split_first() else {
            if !self.has_any_traps() {
                return Ok(0);
            }
            for sig in trap_names() {
                if let Some(body) = self.traps.get(sig) {
                    let name = self.traps.aliases.get(sig).copied().unwrap_or(sig);
                    let text = self.trap_text(body);
                    let quoted =
                        expansion::display_quoted(&text, true, self.options.contains("rcquotes"));
                    let mut out = platform::file(fds, 1)?;
                    out.write_all(b"trap -- ")?;
                    out.write_all(&quoted)?;
                    writeln!(out, " {name}")?;
                } else if self.functions.has_traps() {
                    let ascii = self.ascii_locale();
                    let mut buf = [0u8; 16];
                    let name = trap_fn_name(sig, &mut buf);
                    if let Some(f) = self.functions.get(name.as_ref()) {
                        let mut out = platform::file(fds, 1)?;
                        f.print_definition(&name, "\t", ascii, &mut out)?;
                        writeln!(out)?;
                    }
                }
            }
            return Ok(0);
        };
        let reset = action == b"-" || trap_name(action).is_some();
        let selected = if reset && action != b"-" { args } else { rest };
        let undefined = |s: &[u8]| Fault {
            builtin: Some("trap"),
            ..Fault::error(format!("undefined signal: {}", String::from_utf8_lossy(s)))
        };
        if !reset && selected.is_empty() {
            if action.first().is_some_and(u8::is_ascii_digit) || action.starts_with(b"SIG") {
                return Err(undefined(action));
            }
            return Err(Fault {
                builtin: Some("trap"),
                ..Fault::error("signal expected")
            });
        }
        let all;
        let selected = if selected.is_empty() {
            all = trap_names()
                .map(|n| n.as_bytes().to_vec())
                .collect::<Vec<_>>();
            &all[..]
        } else {
            selected
        };
        for raw in selected {
            let (sig, alias) = trap_name(raw).ok_or_else(|| undefined(raw))?;
            if !reset {
                self.install_trap(sig, action.is_empty())?;
            }
            if self.functions.has_traps() {
                let mut buf = [0u8; 16];
                self.functions.remove(&trap_fn_name(sig, &mut buf));
            }
            if reset {
                self.traps.remove(sig);
                self.sync_trap(sig)?;
            } else {
                self.traps.insert(sig.into(), action.clone());
                if let Some(alias) = alias {
                    self.traps.aliases.insert(sig, alias);
                }
            }
        }
        Ok(0)
    }
    fn evaluate_trap(&mut self, body: &[u8], fds: &Descriptors) -> Result<i32> {
        // All commands in a string trap refer to the interrupted line. Scope
        // that mapping to this source so helpers and sourced files still get
        // their own line numbers.
        struct TrapSource<'a>(zeta_parse::DecodedSource<'a>);
        impl ParseSource for TrapSource<'_> {
            fn source(&self) -> (&str, SourceEncoding) {
                self.0.source()
            }
            fn newline_offsets(&self) -> Option<&[usize]> {
                Some(&[])
            }
        }

        let bytes = self.alias_input(body)?;
        let source = TrapSource(zeta_parse::decode_source(&bytes));
        let options = self.parser_options();
        let parsed = {
            key_span!(Parse);
            zeta_parse::parse_with(&source, options)
        };
        let script = match parsed {
            Ok(script) => script,
            Err(error) => {
                let line = 1 + source.0[..error.offset].matches('\n').count();
                writeln!(
                    platform::file(fds, 2)?,
                    "{}:{line}: {}",
                    nice_text(self.name),
                    error.message
                )?;
                return Ok(1);
            }
        };
        let line = self.line;
        let result = self.evaluate_script(&script, &source, self.name, fds, Some(line), options);
        self.line = line;
        result
    }

    pub(super) fn dispatch_trap(&mut self, sig: &str, fds: &Descriptors) -> bool {
        self.run_trap(sig, fds, false)
    }

    pub(super) fn run_trap(&mut self, sig: &str, fds: &Descriptors, queued: bool) -> bool {
        if matches!(sig, "KILL" | "STOP")
            || self.replaced
            // An error that unwinds the shell takes its EXIT traps along.
            || sig == "EXIT"
                && (self.exit_traps == ExitTraps::Skipped
                    || self.jump.is_some_and(Jump::is_expansion_error))
            || self.active_traps == 0 && !self.has_any_traps()
            || self.active_traps != 0 && matches!(sig, "DEBUG" | "ZERR")
        {
            return false;
        }
        let n = NAMES
            .iter()
            .position(|&s| s == sig)
            .unwrap_or(if sig == "ZERR" { 32 } else { 33 });
        let bit = 1u64 << n;
        let outer = self.active_traps;
        let function_trap = self.has_trap_function(sig);
        // Direct self-signals bypass pending_signals. Defer function traps
        // and repeated signals until the host can drain the queue again.
        if outer != 0 && n != 0 && self.host.is_some() && (function_trap || outer & bit != 0) {
            queue(n as i32);
            return true;
        }
        // A shell without a host has no signal queue. EXIT has its own
        // handler at each function boundary, even inside another EXIT trap.
        if outer & bit != 0 && sig != "EXIT" {
            return true;
        }
        let body = self.traps.get(sig).cloned();
        if body.is_none() && !function_trap {
            return false;
        }
        let status = self.last;
        let pipeline = self.pipeline.clone();
        let jump = self.jump.take();
        // During function unwinding, exit itself succeeded. Its argument
        // becomes the shell status only after the local EXIT traps finish.
        if sig == "EXIT" && matches!(jump, Some(Jump::DeferredExit(_))) {
            self.last = 0;
        }
        self.active_traps |= bit;
        let signal = (1..NAMES.len()).contains(&n);
        let mut returned = false;
        self.eval_context.push("trap".into());
        let constructs = std::mem::take(&mut self.prompt_context);
        let result = if let Some(body) = body {
            let result = self.evaluate_trap(&body, fds);
            // A return from a self-signal stops the enclosing function, but
            // the successful kill supplies its status. Asynchronous delivery
            // has no kill command to finish and keeps the handler's status.
            if !queued
                && (1..NAMES.len()).contains(&n)
                && self.calls != 0
                && self.jump == Some(Jump::Return)
            {
                Ok(0)
            } else {
                result
            }
        } else {
            let mut buf = [0u8; 16];
            let func = trap_fn_name(sig, &mut buf);
            let r = self.call_function(&func, &[n.to_string().into_bytes()], fds);
            // Only `return` makes the status of a trap function count. After
            // a signal it is an error like any other.
            returned = self.function_returned && matches!(r, Ok(n) if n != 0);
            if !returned || sig == "EXIT" || self.jump.is_some() {
                r
            } else if signal {
                let interrupt = matches!(sig, "INT" | "QUIT");
                self.jump = Some(if interrupt {
                    Jump::TrapInterrupt
                } else {
                    Jump::TrapReturn
                });
                // An interrupt keeps the status that the function chose, for
                // the others the kill that sent the signal has succeeded.
                if queued || interrupt { r } else { Ok(0) }
            } else {
                self.jump = Some(Jump::Return);
                r
            }
        };
        self.prompt_context = constructs;
        self.eval_context.pop();
        self.active_traps = outer;
        let code = result.unwrap_or_else(|e| self.report(e, fds, None));
        let failed = self.jump.is_some_and(Jump::is_expansion_error);
        // An error while a signal is handled ends the handler alone, ^C the
        // line too. Neither keeps a shell from its exit.
        let interrupted = self.jump == Some(Jump::TrapInterrupt)
            && !returned
            && !matches!(
                jump,
                Some(Jump::Exit | Jump::DeferredExit(_) | Jump::ExpansionExit)
            );
        let contained = signal && failed && !returned && !interrupted;
        if matches!(self.jump, None | Some(Jump::Funcnest))
            || sig == "ZERR" && failed
            || sig == "EXIT" && failed && !interrupted
            || contained
        {
            // A failed EXIT handler supplies the status on normal completion.
            // An exit already in progress keeps its chosen status.
            let explicit_exit = matches!(jump, Some(Jump::Exit | Jump::DeferredExit(_)))
                && self.explicit_exit_status.is_some();
            self.last = if sig == "EXIT" && failed && !explicit_exit && self.emulation != "sh" {
                1
            } else {
                status
            };
            self.pipeline = pipeline;
            self.jump = jump;
        } else {
            self.last = code;
        }
        // The status that TRAPEXIT returns is that of what ends, unless it is
        // a shell that reads a file.
        if sig == "EXIT" {
            self.exit_trap_status = returned.then_some(code);
            let counts = self.subshell_level != 0
                || self
                    .eval_context
                    .first()
                    .is_some_and(|name| name == "cmdarg");
            if returned && counts && matches!(jump, None | Some(Jump::Return)) {
                self.last = code;
            }
        }
        true
    }
    #[cfg(windows)]
    pub(super) fn child_trap(&mut self, fds: &Descriptors) {
        if self.active_traps == 0 && self.jobs.completed_children() {
            self.run_trap("CHLD", fds, true);
        }
    }
    /// Signals that arrive while the shell waits for a foreground job. Their
    /// traps run after the job, or at once with TRAPS_ASYNC (Src/signals.c,
    /// queue_traps).
    pub(super) fn foreground_signals(&mut self, fds: &Descriptors) {
        if self.options.contains_id(opt!("trapsasync")) {
            self.pending_signals(fds);
            return;
        }
        #[cfg(windows)]
        if self.signal_target.is_some() {
            self.pending_signals(fds);
            return;
        }
        let trapped = NAMES.iter().enumerate().skip(1).fold(0, |bits, (n, sig)| {
            let trapped = self.traps.get(sig).is_some_and(|body| !body.is_empty())
                || self.has_trap_function(sig);
            bits | u32::from(trapped) << n
        });
        let held = PENDING.fetch_and(!trapped, Ordering::Relaxed) & trapped;
        self.pending_signals(fds);
        PENDING.fetch_or(held, Ordering::Relaxed);
    }
    pub(super) fn pending_signals(&mut self, fds: &Descriptors) -> Option<i32> {
        if self.host.is_none() && self.subshell_level != 0 && hung_up() {
            self.last = 1;
            self.jump = Some(Jump::Exit);
            return None;
        }
        if let Some(sig) = self
            .job_interrupt(fds)
            .or_else(|| self.subshell_interrupt(fds))
        {
            return Some(sig);
        }
        #[cfg(windows)]
        if let Some(target) = self.signal_target.clone() {
            let mut caught = None;
            while let Some(signal) = target.receive() {
                let n = signal.number();
                if n != 9 {
                    if let Some(&name) = NAMES.get(n as usize)
                        && n != 0
                    {
                        if self.traps.get(name).is_some_and(Vec::is_empty) {
                            continue;
                        }
                        if self.run_trap(name, fds, true) {
                            caught = Some(n);
                            if self.jump.is_some() {
                                break;
                            }
                            continue;
                        }
                    }
                    if netsig::default_ignored(n) || n == 3 {
                        continue;
                    }
                }
                target.terminated(signal);
                self.last = 128 + n;
                self.jump = Some(Jump::Exit);
                break;
            }
            return caught;
        }
        // The others wait until a trap has run. ^C ends it, unless a trap of
        // its own has to wait as well.
        let trapping = self.active_traps != 0;
        if trapping && (self.traps.contains_key("INT") || self.has_trap_function("INT")) {
            return None;
        }
        let taken = if trapping { INT } else { u32::MAX };
        #[cfg(windows)]
        if self.host.is_some() {
            self.child_trap(fds);
        }
        let bits = if self.host.is_some() && PENDING.load(Ordering::Relaxed) & taken != 0 {
            PENDING.fetch_and(!taken, Ordering::Relaxed) & taken
        } else {
            0
        };
        #[cfg(unix)]
        let bits = if self.subshell_level == 0 && self.local_signals.load(Ordering::Acquire) != 0 {
            bits | self.local_signals.swap(0, Ordering::AcqRel)
        } else {
            bits
        };
        if bits == 0 {
            return None;
        }
        let mut caught = None;
        for (n, &sig) in NAMES.iter().enumerate().skip(1) {
            if bits & (1 << n) == 0 {
                continue;
            }
            #[cfg(unix)]
            if sig == "CHLD" && only_quiet_ends() {
                continue;
            }
            // Windows ends the shell with its console, whatever the traps say.
            let closed = sig == "HUP" && platform::console_closed();
            if !closed && self.traps.get(sig).is_some_and(Vec::is_empty) {
                continue;
            }
            if self.run_trap(sig, fds, true) {
                caught = Some(n as i32);
                if closed {
                    self.hang_up();
                }
            } else if sig == "HUP" {
                self.terminate_curses(sig);
                self.hang_up();
            } else if !self.terminate_curses(sig)
                && !matches!(sig, "CHLD" | "WINCH" | "CONT" | "URG" | "QUIT")
                && !(self.options.contains_id(opt!("interactive"))
                    && matches!(sig, "TERM" | "TSTP" | "TTIN" | "TTOU"))
            {
                self.last = 128 + n as i32;
                // Nobody gets a privileged shell's prompt by interrupting its
                // startup files.
                let guarded = self.in_startup_files && self.options.contains_id(opt!("privileged"));
                self.jump = Some(
                    if sig == "INT" && self.options.contains_id(opt!("interactive")) && !guarded {
                        if trapping {
                            self.last = 1;
                        }
                        Jump::TrapInterrupt
                    } else {
                        Jump::Exit
                    },
                );
            }
        }
        caught
    }
    /// End the shell as `exit` does, with the status of zsh, unless it is at
    /// its end already.
    fn hang_up(&mut self) {
        if !self.ending {
            self.hung_up = true;
            self.last = 1;
            self.jump = Some(Jump::Exit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_traps(script: &str, expected: &str) {
        let dir = tempfile::tempdir().unwrap();
        let mut state = new_runtime("zsh", dir.path().into(), &[]);
        // Keep a missing self-TERM handler from signalling the test process.
        state.options.insert("interactive");
        let (status, out, err) = crate::tests::eval_in(script, state);
        assert_eq!((status.last, out.as_str(), err.as_str()), (0, expected, ""));
    }

    #[test]
    fn nested_term_returns_from_inner_function_and_restores_outer_trap() {
        check_traps(
            r#"setopt localtraps
outer() {
  trap 'print TERM1' TERM
  inner() { trap 'print TERM2; return 1' TERM; kill -TERM $$; print bad }
  inner
  print status=$?
  kill -TERM $$
}
outer"#,
            "TERM2\nstatus=0\nTERM1\n",
        );
    }

    #[test]
    fn function_exit_traps_run_before_the_subshell_applies_a_deferred_exit() {
        check_traps(
            r#"trap 'print parent $?' EXIT
inner() { trap 'print inner $?' EXIT; exit 8 }
outer() { trap 'print outer $?' EXIT; inner; print bad }
( trap 'print child $?' EXIT; outer; print bad )
print sub=$?"#,
            "inner 0\nouter 0\nchild 8\nsub=8\nparent 0\n",
        );
        check_traps(
            r#"trap 'print parent $?' EXIT
f() { TRAPEXIT() { print inner $? }; exit 8 }
( trap 'print child $?' EXIT; f; print bad )
print sub=$?"#,
            "inner 0\nchild 8\nsub=8\nparent 0\n",
        );
    }

    #[test]
    fn multiline_debug_actions_keep_the_call_site_and_helper_line_numbers() {
        check_traps(
            r#"f() {
  setopt localtraps
  h() { print -r -- $LINENO $functrace[1] $funcfiletrace[1] }
  trap 'print one $LINENO
h
print two $LINENO' DEBUG
  :
  :
}
f"#,
            "one 6\n0 f:6 zsh:7\ntwo 6\none 7\n0 f:7 zsh:8\ntwo 7\n",
        );
        check_traps(
            "unsetopt debugbeforecmd\ntrap 'print first $LINENO\nprint second $LINENO' DEBUG\n:\n:",
            "first 2\nsecond 2\nfirst 4\nsecond 4\nfirst 5\nsecond 5\n",
        );
    }

    #[test]
    fn local_exit_runs_on_return_inside_a_trap_and_restores_handlers() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            br#"
                trace=
                TRAPTERM() { trace+=outer }
                f() {
                    setopt localoptions localtraps
                    trap 'trace+=inner' TERM
                    trap 'trace+=exit$?' EXIT
                    return 7
                }
                trap 'f; trace+=after$?' EXIT
            "#,
            "test",
            &fds,
        )
        .unwrap();
        let outer = sh.traps["EXIT"].clone();
        assert!(sh.dispatch_trap("EXIT", &fds));
        assert_eq!(sh.traps["EXIT"], outer);
        assert!(!sh.traps.contains_key("TERM"));
        assert!(sh.functions.contains_key(b"TRAPTERM".as_slice()));
        assert_eq!(sh.get("trace").unwrap().scalar(), b"exit7after7");
    }

    #[test]
    fn uncatchable_signals_are_listed_but_never_dispatched() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"trap 'seen=1' KILL STOP", "test", &fds)
            .unwrap();
        for sig in ["KILL", "STOP"] {
            assert!(sh.traps.contains_key(sig));
            assert!(!sh.dispatch_trap(sig, &fds));
        }
    }

    #[test]
    fn term_waits_for_the_running_trap_to_finish() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(b"trace=; TRAPTERM() { trace+=term }", "test", &fds)
            .unwrap();
        sh.host = Some(Default::default());
        // Enter at the self-signal dispatch boundary without sending an OS signal.
        for active in ["USR1", "TERM"] {
            sh.evaluate(b"trace=", "test", &fds).unwrap();
            sh.active_traps = 1 << number(active).unwrap();
            assert!(sh.dispatch_trap("TERM", &fds));
            assert_eq!(sh.pending_signals(&fds), None);
            assert_eq!(sh.get("trace").unwrap().scalar(), b"");
            sh.active_traps = 0;
            assert_eq!(sh.pending_signals(&fds), Some(15));
            assert_eq!(sh.get("trace").unwrap().scalar(), b"term");
            assert_eq!(sh.pending_signals(&fds), None);
        }
        // Install the actions without OS handlers, then let the host drain
        // the process-wide queue at the next command boundary.
        sh.host = None;
        sh.evaluate(
            br#"trace=
n=0
trap 'trace+=start$n; if (( ++n == 1 )); then kill -TERM $$; fi; trace+=end$n' TERM"#,
            "test",
            &fds,
        )
        .unwrap();
        sh.host = Some(Default::default());
        sh.evaluate(b"kill -TERM $$", "test", &fds).unwrap();
        assert_eq!(sh.get("trace").unwrap().scalar(), b"start0end1start1end2");

        // Deliver directly at a function's command boundary. An asynchronous
        // TERM keeps the return status, unlike the self-signal above.
        sh.host = None;
        sh.evaluate(b"trace=; trap 'trace+=inner; return 9' TERM", "test", &fds)
            .unwrap();
        sh.host = Some(Default::default());
        sh.calls = 1;
        queue(number("TERM").unwrap());
        assert_eq!(sh.pending_signals(&fds), Some(15));
        assert!(sh.jump == Some(Jump::Return));
        assert_eq!(sh.last, 9);
        assert_eq!(sh.get("trace").unwrap().scalar(), b"inner");

        // An interrupt gives a prompt, but not before a privileged shell has
        // read the system's startup files.
        sh.options.insert_id(opt!("interactive"));
        for (startup, privileged, jump) in [
            (true, true, Jump::Exit),
            (true, false, Jump::TrapInterrupt),
            (false, true, Jump::TrapInterrupt),
        ] {
            sh.jump = None;
            sh.in_startup_files = startup;
            sh.options.remove_id(opt!("privileged"));
            if privileged {
                sh.options.insert_id(opt!("privileged"));
            }
            queue(number("INT").unwrap());
            sh.pending_signals(&fds);
            assert!(sh.jump == Some(jump), "{startup} {privileged}");
            assert_eq!(sh.last, 130);
        }
    }
}

#[cfg(test)]
mod speed_tests {
    use super::*;

    #[test]
    fn traps_mutations_preserve_sharing_when_noop() {
        let mut traps = Traps::default();
        let empty_shared = traps.clone();
        assert_eq!(traps.remove("EXIT"), None);
        assert!(traps.ptr_eq(&empty_shared));
        traps.retain_by(|_, _| false);
        assert!(traps.ptr_eq(&empty_shared));

        traps.insert("INT".into(), b"echo int".to_vec());
        let shared = traps.clone();
        assert_eq!(traps.remove("EXIT"), None);
        assert!(traps.ptr_eq(&shared));
        traps.retain_by(|sig, _| sig == "INT");
        assert!(traps.ptr_eq(&shared));

        assert_eq!(traps.remove("INT"), Some(b"echo int".to_vec()));
        assert!(!traps.ptr_eq(&shared));
        assert!(traps.is_empty());
    }

    #[test]
    fn trap_flag_and_counter_track_all_mutations_and_preserve_firing_order() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;

        assert!(!sh.has_any_traps());
        assert_eq!(sh.functions.trap_count(), 0);

        sh.evaluate(b"trap 'log+=int:' INT", "test", &fds).unwrap();
        assert!(sh.has_any_traps());
        assert_eq!(sh.functions.trap_count(), 0);

        sh.evaluate(b"trap - INT", "test", &fds).unwrap();
        assert!(!sh.has_any_traps());

        sh.evaluate(
            b"log=''; TRAPDEBUG() { log+=dbg:; }; TRAPZERR() { log+=zerr:; }; f() { setopt localtraps; trap 'log+=exit:' EXIT; false; }; f",
            "test",
            &fds,
        )
        .unwrap();
        assert!(sh.has_any_traps());
        assert_eq!(sh.functions.trap_count(), 2);
        let log = sh.get("log").unwrap().scalar();
        let log = std::str::from_utf8(&log).unwrap();
        let zerr_pos = log.find("zerr:").expect("TRAPZERR should fire");
        let exit_pos = log.find("exit:").expect("function EXIT trap should fire");
        assert!(log.starts_with("dbg:"), "expected DEBUG first, got {log:?}");
        assert!(
            zerr_pos < exit_pos,
            "expected ZERR before EXIT, got {log:?}"
        );

        sh.evaluate(b"unfunction TRAPDEBUG TRAPZERR", "test", &fds)
            .unwrap();
        assert!(!sh.has_any_traps());
        assert_eq!(sh.functions.trap_count(), 0);

        sh.evaluate(b"TRAPEXIT() { :; }", "test", &fds).unwrap();
        assert_eq!(sh.functions.trap_count(), 1);
        let child = sh.subshell(false);
        assert_eq!(sh.functions.trap_count(), 1);
        assert_eq!(child.functions.trap_count(), 0);
        assert!(!child.has_any_traps());
    }
}
