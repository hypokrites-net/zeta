//! The list of events while a history file is read into it, as zsh's hist_ring
//! and histtab (Src/hist.c and Src/hashtable.c, see THIRD-PARTY-NOTICES.md). Each event is
//! added in the time of a lookup, however long the list is.
use super::{Entry, Settings, comparable};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What becomes of a line that repeats an event of the list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Repeated {
    /// It is an event like any other: `fc -R` and the start.
    Keep,
    /// Only the old event stays: `fc -RI`.
    Drop,
    /// The same, if the old event is the last one: lines of a sharing shell.
    DropAfterItself,
}

pub(super) struct Ring {
    /// The number of the last event.
    pub number: usize,
    /// The events by their place, the oldest first.
    events: BTreeMap<usize, Entry>,
    next: usize,
    /// The newest event with each text.
    newest: HashMap<Vec<u8>, usize>,
    /// Events whose text a newer one has (HIST_DUP).
    repeated: BTreeSet<usize>,
    size: usize,
    save: usize,
    expire_dups_first: bool,
    /// A new event takes the place of the one it repeats.
    single: bool,
}

impl Ring {
    pub fn new(entries: Vec<Entry>, number: usize, settings: &Settings, single: bool) -> Self {
        let mut ring = Self {
            number,
            events: BTreeMap::new(),
            next: 0,
            newest: HashMap::new(),
            repeated: BTreeSet::new(),
            size: settings.size.max(1),
            save: settings.save,
            expire_dups_first: settings.expire_dups_first,
            single: false,
        };
        for entry in entries {
            let text = comparable(&entry.command);
            ring.push(text, entry);
        }
        ring.single = single;
        ring
    }

    /// Add a line. When the list is full an old event makes room for it first,
    /// even if the line then turns out to repeat another and is dropped.
    pub fn add(&mut self, line: &[u8], repeated: Repeated, entry: impl FnOnce(usize) -> Entry) {
        while self.events.len() >= self.size {
            self.expire();
        }
        let text = comparable(line);
        let old = self.newest.get(&text);
        let dropped = match repeated {
            Repeated::Keep => false,
            Repeated::Drop => old.is_some(),
            Repeated::DropAfterItself => {
                old.is_some() && old == self.events.last_key_value().map(|(place, _)| place)
            }
        };
        if !dropped {
            self.number += 1;
            self.push(text, entry(self.number));
        }
    }

    pub fn finish(self) -> Vec<Entry> {
        self.events.into_values().collect()
    }

    fn push(&mut self, text: Vec<u8>, entry: Entry) {
        let place = self.next;
        self.next += 1;
        self.events.insert(place, entry);
        if let Some(old) = self.newest.insert(text, place) {
            if self.single {
                self.events.remove(&old);
            } else {
                self.repeated.insert(old);
            }
        }
    }

    /// Remove the oldest event. HIST_EXPIRE_DUPS_FIRST prefers the oldest that
    /// a newer one repeats, unless more than SAVEHIST others come before it
    /// (putoldhistentryontop).
    pub fn expire(&mut self) {
        let Some((&oldest, _)) = self.events.first_key_value() else {
            return;
        };
        let repeated = self.repeated.first().copied();
        let place = repeated
            .filter(|&place| {
                self.expire_dups_first
                    && (self.events.len() <= self.save
                        || self.events.range(..place).take(self.save + 1).count() <= self.save)
            })
            .unwrap_or(oldest);
        if let Some(entry) = self.events.remove(&place)
            && !self.repeated.remove(&place)
        {
            let text = comparable(&entry.command);
            self.newest.remove(&text);
        }
    }
}
