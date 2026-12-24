// Shell clock for sched, login checks and zprof. Production reads the host.
// Tests install ManualClock. This file is original. See THIRD-PARTY-NOTICES.md.
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use super::*;

pub(crate) trait Clock: Send + Sync {
    fn wall_time(&self) -> (i64, u32);
    fn wall_secs(&self) -> i64 {
        self.wall_time().0
    }
    fn mono_ns(&self) -> u128;
    fn usage(&self) -> std::io::Result<timing::Usage> {
        timing::Usage::read()
    }
}

pub(crate) struct HostClock {
    start: Instant,
}

impl HostClock {
    pub(crate) fn host() -> Arc<dyn Clock> {
        Arc::new(Self {
            start: Instant::now(),
        })
    }
}

impl Clock for HostClock {
    fn wall_time(&self) -> (i64, u32) {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        (
            time.as_secs().try_into().unwrap_or(i64::MAX),
            time.subsec_nanos(),
        )
    }

    fn mono_ns(&self) -> u128 {
        self.start.elapsed().as_nanos()
    }
}

/// A clock whose readings the caller sets. `step_ns` is added after every
/// monotonic read so nested timings stay deterministic.
#[cfg(test)]
pub(crate) struct ManualClock {
    wall: AtomicI64,
    mono: AtomicU64,
    step: AtomicU64,
    usage: std::sync::OnceLock<timing::Usage>,
}

#[cfg(test)]
impl ManualClock {
    pub(crate) fn new(wall: i64) -> Arc<Self> {
        Arc::new(Self {
            wall: AtomicI64::new(wall),
            mono: AtomicU64::new(0),
            step: AtomicU64::new(0),
            usage: std::sync::OnceLock::new(),
        })
    }

    pub(crate) fn add_wall(&self, secs: i64) {
        self.wall.fetch_add(secs, Ordering::Relaxed);
    }

    pub(crate) fn set_step_ns(&self, step: u64) {
        self.step.store(step, Ordering::Relaxed);
    }

    pub(crate) fn set_usage(&self, usage: timing::Usage) {
        self.usage.set(usage).unwrap();
    }
}

#[cfg(test)]
impl Clock for ManualClock {
    fn wall_time(&self) -> (i64, u32) {
        (self.wall.load(Ordering::Relaxed), 0)
    }

    fn mono_ns(&self) -> u128 {
        let step = self.step.load(Ordering::Relaxed);
        u128::from(self.mono.fetch_add(step, Ordering::Relaxed))
    }

    fn usage(&self) -> std::io::Result<timing::Usage> {
        self.usage
            .get()
            .cloned()
            .map_or_else(timing::Usage::read, Ok)
    }
}

impl Shell<'_> {
    pub(super) fn wall_secs(&self) -> i64 {
        self.clock.wall_secs()
    }

    pub(super) fn mono_ns(&self) -> u128 {
        self.clock.mono_ns()
    }

    #[cfg(test)]
    pub(crate) fn install_clock(&mut self, clock: Arc<ManualClock>) {
        let clock: Arc<dyn Clock> = clock;
        self.clock = clock;
    }
}
