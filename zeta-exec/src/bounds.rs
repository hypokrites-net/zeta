//! What one expansion may take of the memory, and nested work of the stack.
//! zsh goes on until the system ends it. Here an error comes first.
use super::*;
use std::cell::Cell;

/// The most bytes that one expansion, substitution or assignment may make.
pub(super) const MEMORY: usize = 1 << 30;

/// How deep functions, `eval` with sourced files, and expansions may nest.
pub(super) const NESTING: usize = 5000;

/// What a stack may hold before nested work moves to a new one. The first
/// thread has 8 MiB, every other one 2 MiB.
const STACK: usize = 768 << 10;

/// What a segment of the evaluation stack has: a new thread's stack, and a bit
/// for what runs between two segments.
const STACK_ROOM: usize = (2 << 20) + (512 << 10);

/// Whether `bytes` more are within the limit and to be had.
pub(super) fn room(bytes: usize) -> bool {
    // Small amounts are not worth a question to the allocator.
    bytes < 16 << 20 || bytes <= MEMORY && Vec::<u8>::new().try_reserve_exact(bytes).is_ok()
}

/// Whether an array of `len` elements can be filled up with empty ones to
/// reach the index `at`.
pub(super) fn room_for_elements(len: usize, at: usize) -> bool {
    room(at.saturating_sub(len).saturating_mul(size_of::<Vec<u8>>()))
}

/// Whether this thread has used up what nested work may take of its stack.
pub(super) fn stack_is_low() -> bool {
    thread_local! {
        /// The highest place seen on the stack of this thread.
        static TOP: Cell<usize> = const { Cell::new(0) };
    }
    let mark = 0u8;
    let here = std::hint::black_box(&raw const mark).addr();
    let top = TOP.get().max(here);
    TOP.set(top);
    top - here > STACK
}

impl Shell<'_> {
    /// Whether to stay on this stack, although much of it is used. A copy of
    /// the shell, as `clone` makes it, needs one stack down to the bottom.
    pub(super) fn stack_is_roomy(&self) -> bool {
        self.modules.available('b', "clone") && platform::stack_left() >= STACK_ROOM
    }

    /// Go on in a thread of its own, for its stack.
    pub(super) fn on_new_stack<T: Send>(
        &mut self,
        work: impl FnOnce(&mut Self) -> T + Send,
    ) -> io::Result<T> {
        key_span!(Stack);
        self.isolate_early();
        self.crossed += 1;
        self.stacked += 1;
        let base = arithmetic::last_base();
        let result = thread::scope(|scope| {
            thread::Builder::new()
                .spawn_scoped(scope, || {
                    arithmetic::set_last_base(base);
                    (work(self), arithmetic::last_base())
                })
                .map(|worker| worker.join().expect("shell evaluation panicked"))
        });
        // None is left after a fork below.
        self.crossed = self.crossed.saturating_sub(1);
        self.stacked = self.stacked.saturating_sub(1);
        result.map(|(value, base)| {
            arithmetic::set_last_base(base);
            value
        })
    }

    /// One more level of expansions inside each other.
    pub(super) fn nested_expansion<T: Send>(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<T> + Send,
    ) -> Result<T> {
        if self.expand_depth >= NESTING {
            return Err(Fault::too_deep("substitution nested too deeply"));
        }
        self.expand_depth += 1;
        let result = if stack_is_low() && !self.stack_is_roomy() {
            self.on_new_stack(work)
                .unwrap_or_else(|error| Err(Fault::too_deep(system_text(&error))))
        } else {
            work(self)
        };
        self.expand_depth -= 1;
        result
    }
}
