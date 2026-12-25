// Follows zsh Src/params.c (parameter tables, local levels and getindex).
// Paul Falstad's zsh notice applies. See THIRD-PARTY-NOTICES.md.
use super::{subscript::Want, *};
use std::{
    ffi::OsString,
    sync::atomic::{AtomicU64, Ordering},
};

/// The parameters by name, in buckets that snapshots share. A write copies the
/// list of the buckets, one bucket and one parameter, each only while a
/// snapshot still has it.
#[derive(Default, Clone)]
pub(super) struct Variables(Option<Arc<Table>>);

#[derive(Clone)]
struct Table {
    len: usize,
    /// `FPATH` while nothing has set, changed or removed it.
    fpath: Option<Arc<fpath::Preset>>,
    /// As many as a power of two.
    buckets: Vec<Arc<Vec<Entry>>>,
}

#[derive(Clone)]
struct Entry {
    hash: u32,
    name: Arc<String>,
    /// Only the script gives this name a meaning.
    own: bool,
    value: Arc<Parameter>,
}

const FEWEST_BUCKETS: usize = 64;

pub(super) fn name_hash(name: &str) -> u32 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let (chunks, tail) = name.as_bytes().as_chunks::<8>();
    let mix = |h: u64, n: u64| (h.rotate_left(5) ^ n).wrapping_mul(K);
    let h = chunks
        .iter()
        .fold(name.len() as u64, |h, c| mix(h, u64::from_le_bytes(*c)));
    let last = tail.iter().fold(0, |n, &b| n << 8 | u64::from(b));
    (mix(h, last) >> 32) as u32
}

impl Table {
    fn new(buckets: usize) -> Self {
        Self {
            len: 0,
            fpath: None,
            buckets: vec![Arc::default(); buckets],
        }
    }
    fn bucket(&self, hash: u32) -> usize {
        hash as usize & (self.buckets.len() - 1)
    }
    fn find(&self, name: &str) -> Option<(usize, usize)> {
        self.find_hashed(name_hash(name), name)
    }
    fn find_hashed(&self, hash: u32, name: &str) -> Option<(usize, usize)> {
        let bucket = self.bucket(hash);
        let at = self.buckets[bucket]
            .iter()
            .position(|e| e.hash == hash && *e.name == name)?;
        Some((bucket, at))
    }
    fn add(&mut self, entry: Entry) {
        let bucket = self.bucket(entry.hash);
        Arc::make_mut(&mut self.buckets[bucket]).push(entry);
        self.len += 1;
    }
    fn preset(&self, name: &str) -> Option<&Arc<fpath::Preset>> {
        self.fpath.as_ref().filter(|_| name == "FPATH")
    }
    fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.buckets.iter().flat_map(|bucket| bucket.iter())
    }
}

impl Variables {
    pub(super) fn get(&self, name: &str) -> Option<&Parameter> {
        self.shared(name).map(Arc::as_ref)
    }
    /// The declaration of a parameter for a shell in another process. It has
    /// what a listing leaves out: a hidden value and all digits. None for the
    /// array of `typeset -T`: the scalar's declaration has both.
    pub(super) fn carried(&self, name: &str, p: &Parameter) -> Option<Vec<u8>> {
        let own_tie = path_scalar(name).is_none()
            && !matches!(name, "PATH" | "FPATH" | "MANPATH")
            && colon_tied_pair(name).is_none()
            && !p.unset;
        let peer = p
            .tied_to
            .as_ref()
            .filter(|_| own_tie)
            .and_then(|(peer, _)| self.get(peer))
            .filter(|other| other.tied_to.as_ref().is_some_and(|(back, _)| back == name));
        if peer.is_some() && matches!(p.data, Data::Array(_)) {
            return None;
        }
        let mut text = p.declared(name, false, "typeset", peer, false, true);
        // What the array alone has.
        if let (Some(array), Some((array_name, _))) = (peer, &p.tied_to) {
            for flag in "Utr".chars() {
                if array.has_attribute(flag) && !p.has_attribute(flag) {
                    text.extend(format!("\ntypeset -{flag} {array_name}").bytes());
                }
            }
        }
        Some(text)
    }
    /// The same for a caller that kept `name_hash` of the name.
    pub(super) fn get_hashed(&self, hash: u32, name: &str) -> Option<&Parameter> {
        let table = self.0.as_deref()?;
        match table.find_hashed(hash, name) {
            Some((bucket, at)) => Some(&*table.buckets[bucket][at].value),
            None => self.get(name),
        }
    }
    fn shared(&self, name: &str) -> Option<&Arc<Parameter>> {
        let table = self.0.as_deref()?;
        match table.find(name) {
            Some((bucket, at)) => Some(&table.buckets[bucket][at].value),
            None => table.preset(name).map(|preset| preset.parameter().1),
        }
    }
    /// A set parameter of the script's own, whose value is its entry here.
    pub(super) fn own(&self, name: &str) -> Option<&Parameter> {
        self.own_shared(name).map(Arc::as_ref)
    }
    fn own_shared(&self, name: &str) -> Option<&Arc<Parameter>> {
        let table = self.0.as_deref()?;
        let (bucket, at) = table.find(name)?;
        let entry = &table.buckets[bucket][at];
        (entry.own && entry.value.stands_alone()).then_some(&entry.value)
    }
    pub(super) fn contains_key(&self, name: &str) -> bool {
        self.0
            .as_ref()
            .is_some_and(|table| table.find(name).is_some() || table.preset(name).is_some())
    }
    /// `FPATH` is the preset one until something else is stored.
    pub(super) fn preset_fpath(&mut self, preset: Arc<fpath::Preset>) {
        self.remove("FPATH");
        Arc::make_mut(self.table()).fpath = Some(preset);
    }
    pub(super) fn fpath(&self) -> Option<&Arc<fpath::Preset>> {
        self.0.as_ref()?.fpath.as_ref()
    }
    #[cfg(test)]
    pub(super) fn keys(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(name, _)| name)
    }
    fn table(&mut self) -> &mut Arc<Table> {
        self.0
            .get_or_insert_with(|| Arc::new(Table::new(FEWEST_BUCKETS)))
    }
    /// In the order of the names.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &Parameter)> {
        self.listed(self.fpath())
    }
    /// The same without a preset `FPATH` that was not searched for yet.
    pub(super) fn known(&self) -> impl Iterator<Item = (&String, &Parameter)> {
        self.listed(self.fpath().filter(|preset| preset.searched()))
    }
    fn listed<'v>(
        &'v self,
        preset: Option<&'v Arc<fpath::Preset>>,
    ) -> impl Iterator<Item = (&'v String, &'v Parameter)> {
        let preset = preset.map(|preset| {
            let (name, value) = preset.parameter();
            (name, value.as_ref())
        });
        let mut all: Vec<_> = self
            .0
            .iter()
            .flat_map(|table| table.entries())
            .map(|e| (e.name.as_ref(), e.value.as_ref()))
            .chain(preset)
            .collect();
        all.sort_unstable_by_key(|&(name, _)| name);
        all.into_iter()
    }
    pub(super) fn insert(&mut self, name: String, value: Parameter) {
        self.put(name, Arc::new(value));
    }
    fn put(&mut self, name: String, value: Arc<Parameter>) -> Option<Arc<Parameter>> {
        let table = self.table();
        let known = table.find(&name);
        let table = Arc::make_mut(table);
        if let Some((bucket, at)) = known {
            let entry = &mut Arc::make_mut(&mut table.buckets[bucket])[at];
            return Some(std::mem::replace(&mut entry.value, value));
        }
        if table.len >= 4 * table.buckets.len() {
            let mut larger = Table::new(4 * table.buckets.len());
            larger.fpath = table.fpath.take();
            for entry in table.entries() {
                larger.add(entry.clone());
            }
            *table = larger;
        }
        if name == "FPATH" {
            table.fpath = None;
        }
        let hash = name_hash(&name);
        let name = Arc::new(name);
        table.add(Entry {
            hash,
            own: own::known_plain_name(&name, hash),
            name,
            value,
        });
        None
    }
    pub(super) fn replace(&mut self, name: String, value: Parameter) -> Option<Parameter> {
        self.store_preset(&name);
        self.put(name, Arc::new(value)).map(Arc::unwrap_or_clone)
    }
    /// Give a preset `FPATH` an entry like that of any parameter.
    #[inline]
    fn store_preset(&mut self, name: &str) {
        if name == "FPATH" {
            self.store_fpath(name);
        }
    }
    #[cold]
    fn store_fpath(&mut self, name: &str) {
        if let Some(preset) = self.0.as_ref().and_then(|table| table.preset(name)) {
            let value = preset.parameter().1.clone();
            self.put(name.to_owned(), value);
        }
    }
    pub(super) fn remove(&mut self, name: &str) {
        let Some(table) = &mut self.0 else { return };
        if table.preset(name).is_some() {
            Arc::make_mut(table).fpath = None;
        } else if let Some((bucket, at)) = table.find(name) {
            let table = Arc::make_mut(table);
            Arc::make_mut(&mut table.buckets[bucket]).swap_remove(at);
            table.len -= 1;
        }
    }
    pub(super) fn get_mut(&mut self, name: &str) -> Option<&mut Parameter> {
        self.get_mut_if(name, |_| true)
    }
    /// The parameter, to be changed, if it is there and passes the test.
    pub(super) fn get_mut_if(
        &mut self,
        name: &str,
        test: impl FnOnce(&Parameter) -> bool,
    ) -> Option<&mut Parameter> {
        self.get_mut_hashed(name_hash(name), name, test)
    }
    /// The same for a caller that kept `name_hash` of the name.
    pub(super) fn get_mut_hashed(
        &mut self,
        hash: u32,
        name: &str,
        test: impl FnOnce(&Parameter) -> bool,
    ) -> Option<&mut Parameter> {
        self.entry_mut(hash, name, |entry| test(&entry.value))
    }
    /// The same for a parameter of the script's own.
    pub(super) fn own_mut(
        &mut self,
        name: &str,
        test: impl FnOnce(&Parameter) -> bool,
    ) -> Option<&mut Parameter> {
        self.entry_mut(name_hash(name), name, |entry| {
            entry.own && entry.value.stands_alone() && test(&entry.value)
        })
    }
    fn entry_mut(
        &mut self,
        hash: u32,
        name: &str,
        test: impl FnOnce(&Entry) -> bool,
    ) -> Option<&mut Parameter> {
        self.store_preset(name);
        let table = self.0.as_mut()?;
        let (bucket, at) = table.find_hashed(hash, name)?;
        if !test(&table.buckets[bucket][at]) {
            return None;
        }
        let bucket = &mut Arc::make_mut(table).buckets[bucket];
        Some(Arc::make_mut(&mut Arc::make_mut(bucket)[at].value))
    }

    /// Skip what both still share when producing a standby delta.
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn changes(
        &self,
        old: &Self,
        mut visit: impl FnMut(&str, &Parameter) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let Some(table) = &self.0 else { return Ok(()) };
        let before = old
            .0
            .as_ref()
            .filter(|before| before.buckets.len() == table.buckets.len());
        if before.is_some_and(|before| Arc::ptr_eq(table, before)) {
            return Ok(());
        }
        let mut changed: Vec<_> = table
            .buckets
            .iter()
            .enumerate()
            .filter(|(i, bucket)| {
                before.is_none_or(|before| !Arc::ptr_eq(bucket, &before.buckets[*i]))
            })
            .flat_map(|(_, bucket)| bucket.iter())
            .filter(|e| {
                old.shared(&e.name)
                    .is_none_or(|p| !Arc::ptr_eq(p, &e.value) && p != &e.value)
            })
            .collect();
        changed.sort_unstable_by_key(|e| &e.name);
        if let Some(preset) = self.fpath()
            && old
                .fpath()
                .is_none_or(|before| !Arc::ptr_eq(before, preset))
        {
            let (name, value) = preset.parameter();
            if old.get(name) != Some(value) {
                visit(name, value)?;
            }
        }
        changed
            .into_iter()
            .try_for_each(|e| visit(&e.name, &e.value))
    }
}

#[test]
fn variable_snapshot_keeps_untouched_buckets() {
    let mut vars = Variables::default();
    for key in ["bar", "b", "foo", "foobar", "food", ""] {
        vars.insert(key.into(), Parameter::default());
    }
    let old = vars.clone();
    vars.get_mut("food").unwrap().data = Data::Scalar(vec![1]);
    let kept = |a: &Variables, b: &Variables| {
        let (a, b) = (a.0.as_ref().unwrap(), b.0.as_ref().unwrap());
        let same = a.buckets.iter().zip(&b.buckets);
        same.filter(|(a, b)| !Arc::ptr_eq(a, b)).count()
    };
    assert_eq!(kept(&vars, &old), 1);
    assert!(vars.get_mut_if("foo", |_| false).is_none());
    assert_eq!(kept(&vars, &old), 1);
    vars.remove("b");
    vars.remove("");
    vars.remove("none");
    assert_eq!(
        vars.keys().map(String::as_str).collect::<Vec<_>>(),
        ["bar", "foo", "foobar", "food"]
    );
    assert!(old.contains_key("b"));
    assert!(old.get("food") != vars.get("food"));
    #[cfg(any(windows, target_os = "linux"))]
    {
        let mut seen = vec![];
        let mut note = |name: &str, _: &Parameter| {
            seen.push(name.to_owned());
            Ok(())
        };
        old.changes(&vars, &mut note).unwrap();
        vars.changes(&vars.clone(), &mut note).unwrap();
        assert_eq!(seen, ["", "b", "food"]);
    }
}

#[test]
fn many_variables_are_found_after_the_table_grew() {
    let mut vars = Variables::default();
    let name = |i: usize| format!("name_{i}");
    let value = |i: usize| Parameter {
        data: Data::Scalar(i.to_string().into_bytes()),
        ..Default::default()
    };
    for i in 0..3000 {
        assert!(vars.replace(name(i), value(i)).is_none());
    }
    let old = vars.clone();
    for i in (0..3000).step_by(3) {
        vars.remove(&name(i));
        assert!(vars.replace(name(i + 1), value(i)).is_some());
    }
    for i in 0..3000 {
        assert!(old.get(&name(i)) == Some(&value(i)));
        let expected = [None, Some(value(i.saturating_sub(1))), Some(value(i))];
        assert!(vars.get(&name(i)) == expected[i % 3].as_ref());
    }
    assert_eq!(vars.iter().count(), 2000);
    assert_eq!(vars.0.as_ref().unwrap().len, 2000);
    assert!(vars.keys().is_sorted());

    // Tables of different sizes share no buckets.
    #[cfg(any(windows, target_os = "linux"))]
    for older in [Variables::default(), {
        let mut few = Variables::default();
        few.insert(name(1), value(0));
        few
    }] {
        let mut names = Vec::new();
        vars.changes(&older, |name, _| {
            names.push(name.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(names.len(), 2000 - older.iter().count());
        assert!(names.is_sorted());
    }
}

#[cfg(test)]
impl std::ops::Index<&str> for Variables {
    type Output = Parameter;
    fn index(&self, name: &str) -> &Self::Output {
        self.get(name).unwrap()
    }
}

// zsh hash table order (Src/hashtable.c, Src/params.c): 17 buckets, front insert, rebuild to 4x at 2*size entries.
const ZSH_HASH_INITIAL_BUCKETS: usize = 17;

/// Hash a key the way zsh does on metafied bytes (`0x00` and `0x83..=0xa2` escaped as `0x83, b ^ 0x20`).
fn zsh_hash_key(key: &[u8]) -> u32 {
    let mut hash = 0u32;
    let mut feed = |b: u8| {
        hash = hash.wrapping_add((hash << 5).wrapping_add(u32::from(b)));
    };
    for &b in key {
        if b == 0 || (0x83..=0xa2).contains(&b) {
            feed(0x83);
            feed(b ^ 0x20);
        } else {
            feed(b);
        }
    }
    hash
}

#[derive(Clone, Debug)]
pub(crate) struct HashOrder {
    buckets: usize,
    next_seq: u64,
    // Each key holds (precomputed zsh hash, insertion sequence); larger sequence comes first in a bucket.
    meta: BTreeMap<Vec<u8>, (u32, u64)>,
}

impl Default for HashOrder {
    fn default() -> Self {
        Self::new()
    }
}

impl HashOrder {
    pub(crate) fn new() -> Self {
        Self {
            buckets: ZSH_HASH_INITIAL_BUCKETS,
            next_seq: 0,
            meta: BTreeMap::new(),
        }
    }

    fn insert(&mut self, key: Vec<u8>) {
        if self.meta.contains_key(&key) {
            return;
        }
        let hash = zsh_hash_key(&key);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.meta.insert(key, (hash, seq));
        if self.meta.len() == self.buckets * 2 {
            self.expand();
        }
    }

    fn remove(&mut self, key: &[u8]) {
        self.meta.remove(key);
    }

    fn retain(&mut self, mut keep: impl FnMut(&Vec<u8>) -> bool) {
        self.meta.retain(|k, _| keep(k));
    }

    fn clear(&mut self) {
        self.buckets = ZSH_HASH_INITIAL_BUCKETS;
        self.next_seq = 0;
        self.meta.clear();
    }

    fn expand(&mut self) {
        let old_buckets = self.buckets;
        let mut items: Vec<(Vec<u8>, u32, u64)> = self
            .meta
            .iter()
            .map(|(k, &(h, s))| (k.clone(), h, s))
            .collect();
        items.sort_unstable_by_key(|&(_, h, s)| (h as usize % old_buckets, std::cmp::Reverse(s)));
        self.buckets *= 4;
        self.next_seq = 0;
        for (k, h, _) in items {
            let seq = self.next_seq;
            self.next_seq = self.next_seq.wrapping_add(1);
            self.meta.insert(k, (h, seq));
        }
    }

    fn ordered_keys(&self) -> Vec<&Vec<u8>> {
        let buckets = self.buckets;
        let mut items: Vec<(&Vec<u8>, usize, u64)> = self
            .meta
            .iter()
            .map(|(k, &(h, s))| (k, h as usize % buckets, s))
            .collect();
        items.sort_unstable_by_key(|&(_, b, s)| (b, std::cmp::Reverse(s)));
        items.into_iter().map(|(k, _, _)| k).collect()
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Association {
    // Shared with the shell's own tables (aliases, named directories).
    map: Arc<BTreeMap<Vec<u8>, Vec<u8>>>,
    /// Present for user associative arrays (zsh hash table order); `None` for specials.
    order: Option<HashOrder>,
}

impl PartialEq for Association {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}

impl std::ops::Deref for Association {
    type Target = BTreeMap<Vec<u8>, Vec<u8>>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl Association {
    pub(crate) fn new_hashed() -> Self {
        Self {
            map: Arc::default(),
            order: Some(HashOrder::new()),
        }
    }

    pub(crate) fn new_sorted(map: BTreeMap<Vec<u8>, Vec<u8>>) -> Self {
        Self {
            map: Arc::new(map),
            order: None,
        }
    }

    pub(crate) fn empty_like(&self) -> Self {
        if self.order.is_some() {
            Self::new_hashed()
        } else {
            Self::new_sorted(BTreeMap::new())
        }
    }

    pub(crate) fn is_hashed(&self) -> bool {
        self.order.is_some()
    }

    /// Build a subset keeping this association's exact bucket layout and entry order.
    pub(crate) fn subset(&self, entries: Vec<(Vec<u8>, Vec<u8>)>) -> Self {
        let mut map = BTreeMap::new();
        for (k, v) in entries {
            map.insert(k, v);
        }
        let order = self.order.clone().map(|mut order| {
            order.retain(|k| map.contains_key(k));
            order
        });
        Self {
            map: Arc::new(map),
            order,
        }
    }

    pub(crate) fn iter(&self) -> std::vec::IntoIter<(&Vec<u8>, &Vec<u8>)> {
        let items: Vec<_> = match &self.order {
            Some(order) => order
                .ordered_keys()
                .into_iter()
                .filter_map(|k| self.map.get_key_value(k))
                .collect(),
            None => self.map.iter().collect(),
        };
        items.into_iter()
    }

    pub(crate) fn keys(&self) -> std::vec::IntoIter<&Vec<u8>> {
        let keys: Vec<_> = match &self.order {
            Some(order) => order
                .ordered_keys()
                .into_iter()
                .filter(|k| self.map.contains_key(*k))
                .collect(),
            None => self.map.keys().collect(),
        };
        keys.into_iter()
    }

    pub(crate) fn values(&self) -> std::vec::IntoIter<&Vec<u8>> {
        let values: Vec<_> = match &self.order {
            Some(order) => order
                .ordered_keys()
                .into_iter()
                .filter_map(|k| self.map.get(k))
                .collect(),
            None => self.map.values().collect(),
        };
        values.into_iter()
    }

    pub(crate) fn shared(&self) -> Arc<BTreeMap<Vec<u8>, Vec<u8>>> {
        self.map.clone()
    }

    pub(crate) fn sorted_iter(&self) -> std::collections::btree_map::Iter<'_, Vec<u8>, Vec<u8>> {
        self.map.iter()
    }

    pub(crate) fn into_values_ordered(self) -> Vec<Vec<u8>> {
        match self.order {
            Some(order) => {
                let mut map = Arc::unwrap_or_clone(self.map);
                order
                    .ordered_keys()
                    .into_iter()
                    .filter_map(|k| map.remove(k))
                    .collect()
            }
            None => Arc::unwrap_or_clone(self.map).into_values().collect(),
        }
    }

    pub(crate) fn into_ordered(self) -> Vec<(Vec<u8>, Vec<u8>)> {
        match self.order {
            Some(order) => {
                let mut map = Arc::unwrap_or_clone(self.map);
                order
                    .ordered_keys()
                    .into_iter()
                    .filter_map(|k| map.remove_entry(k))
                    .collect()
            }
            None => Arc::unwrap_or_clone(self.map).into_iter().collect(),
        }
    }

    pub(crate) fn insert(&mut self, key: Vec<u8>, value: Vec<u8>) -> Option<Vec<u8>> {
        if let Some(order) = &mut self.order {
            order.insert(key.clone());
        }
        Arc::make_mut(&mut self.map).insert(key, value)
    }

    pub(crate) fn remove(&mut self, key: &[u8]) -> Option<Vec<u8>> {
        if let Some(order) = &mut self.order {
            order.remove(key);
        }
        Arc::make_mut(&mut self.map).remove(key)
    }

    pub(crate) fn retain(&mut self, mut f: impl FnMut(&Vec<u8>, &mut Vec<u8>) -> bool) {
        Arc::make_mut(&mut self.map).retain(|k, v| f(k, v));
        if let Some(order) = &mut self.order {
            let map = &self.map;
            order.retain(|k| map.contains_key(k));
        }
    }

    pub(crate) fn clear(&mut self) {
        self.map = Arc::default();
        if let Some(order) = &mut self.order {
            order.clear();
        }
    }

    pub(crate) fn get_mut(&mut self, key: &[u8]) -> Option<&mut Vec<u8>> {
        Arc::make_mut(&mut self.map).get_mut(key)
    }

    pub(crate) fn set_or_append(&mut self, key: Vec<u8>, value: &[u8], append: bool) {
        if let Some(order) = &mut self.order {
            order.insert(key.clone());
        }
        let entry = Arc::make_mut(&mut self.map).entry(key).or_default();
        if !append {
            entry.clear();
        }
        entry.extend(value);
    }
}

#[derive(PartialEq, Debug)]
pub(crate) enum Data {
    Scalar(Vec<u8>),
    Array(Vec<Vec<u8>>),
    Association(Arc<Association>),
}
#[cfg(test)]
thread_local! {
    /// How often an array was copied with all its elements.
    pub(crate) static ARRAY_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
impl Clone for Data {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            Self::Scalar(text) => Self::Scalar(text.clone()),
            Self::Array(values) => {
                #[cfg(test)]
                ARRAY_COPIES.set(ARRAY_COPIES.get() + 1);
                Self::Array(values.clone())
            }
            Self::Association(entries) => Self::Association(entries.clone()),
        }
    }
}
impl Default for Data {
    fn default() -> Self {
        Self::Scalar(vec![])
    }
}
impl Data {
    pub(super) fn association(entries: BTreeMap<Vec<u8>, Vec<u8>>) -> Self {
        Self::Association(Arc::new(Association::new_sorted(entries)))
    }
    /// A table that the shell keeps itself, without a copy of its entries.
    pub(super) fn shared_association(entries: Arc<BTreeMap<Vec<u8>, Vec<u8>>>) -> Self {
        Self::Association(Arc::new(Association {
            map: entries,
            order: None,
        }))
    }
    pub(super) fn user_association(entries: Association) -> Self {
        Self::Association(Arc::new(entries))
    }
    fn retain_unique(values: &mut Vec<Vec<u8>>) {
        let mut seen = HashSet::with_capacity(values.len());
        let first: Vec<bool> = values.iter().map(|v| seen.insert(v.as_slice())).collect();
        if seen.len() < values.len() {
            let mut first = first.into_iter();
            values.retain(|_| first.next() == Some(true));
        }
    }
    pub fn fields(self) -> Vec<Vec<u8>> {
        match self {
            Self::Scalar(v) => vec![v],
            Self::Array(v) => v,
            Self::Association(v) => Arc::unwrap_or_clone(v).into_values_ordered(),
        }
    }
    pub fn scalar(self) -> Vec<u8> {
        match self {
            Self::Scalar(bytes) => bytes,
            other => other.fields().join(&b' '),
        }
    }
    pub fn length(&self) -> usize {
        match self {
            Self::Scalar(s) => std::str::from_utf8(s).map_or(s.len(), |text| text.chars().count()),
            Self::Array(a) => a.len(),
            Self::Association(h) => h.len(),
        }
    }
}

/// zsh/parameter associations where a list assignment changes only the
/// entries it names.
pub(super) fn set_by_entry(name: &str) -> bool {
    matches!(name, "options" | "commands" | "functions" | "dis_functions")
}

/// Startup specials zsh creates for every shell: the running executable
/// and the terminal dimensions (integers; 0 without a terminal, the
/// environment's numeric prefix when imported).
pub(super) fn startup_specials(
    environment: &platform::Environment,
    exe: Option<&std::path::Path>,
) -> Vec<(&'static str, Parameter)> {
    let mut specials = vec![];
    if let Some(exe) = exe {
        specials.push((
            "ZSH_EXEPATH",
            Parameter {
                data: Data::Scalar(word::directory_bytes(exe)),
                exported: environment.get("ZSH_EXEPATH").is_some(),
                ..Default::default()
            },
        ));
    }
    for (name, default) in [("COLUMNS", 0), ("LINES", 0)] {
        let imported = environment.get(name);
        let size = imported.map_or(default, |v| imported_integer(v.as_encoded_bytes()));
        specials.push((
            name,
            Parameter {
                data: Data::Scalar(size.to_string().into_bytes()),
                number: Numeric::Integer(10),
                numeric_value: Some(arithmetic::Number::Int(size)),
                exported: imported.is_some(),
                ..Default::default()
            },
        ));
    }
    specials
}

/// The integers that follow the terminal's size.
pub(super) fn terminal_dimension(name: &str) -> bool {
    matches!(name, "COLUMNS" | "LINES")
}

pub(super) fn imported_integer(bytes: &[u8]) -> i64 {
    let start = bytes
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(bytes.len());
    let bytes = &bytes[start..];
    let (negative, digits) = match bytes {
        [sign @ (b'+' | b'-'), rest @ ..] => (*sign == b'-', rest),
        _ => (false, bytes),
    };
    let (base, digits) = match digits {
        [b'0', b'x' | b'X', rest @ ..] => (16, rest),
        [b'0', b'b' | b'B', rest @ ..] => (2, rest),
        [b'0', rest @ ..] => (8, rest),
        _ => (10, digits),
    };
    let mut n = 0u64;
    for &b in digits {
        if b == b'_' {
            continue;
        }
        let Some(digit) = char::from(b).to_digit(base) else {
            break;
        };
        let Some(next) = n
            .checked_mul(u64::from(base))
            .and_then(|n| n.checked_add(u64::from(digit)))
        else {
            break;
        };
        n = next;
    }
    if negative {
        n.wrapping_neg() as i64
    } else {
        n as i64
    }
}

pub(crate) fn characters(s: &[u8]) -> Vec<Vec<u8>> {
    match std::str::from_utf8(s) {
        Ok(text) => text.chars().map(|c| c.to_string().into_bytes()).collect(),
        Err(_) => s.iter().map(|b| vec![*b]).collect(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SpecialType {
    Scalar,
    Integer,
    Seconds,
}

impl SpecialType {
    pub(super) fn numeric(self) -> bool {
        matches!(self, Self::Integer | Self::Seconds)
    }
}

// The core scalar and integer bindings retain their declared type. SECONDS
// starts as an integer and also supports the two floating-point formats.
pub(super) fn special_type(name: &str) -> Option<SpecialType> {
    Some(match name {
        "SECONDS" => SpecialType::Seconds,
        "!"
        | "#"
        | "$"
        | "?"
        | "ARGC"
        | "COLUMNS"
        | "EGID"
        | "ERRNO"
        | "EUID"
        | "FUNCNEST"
        | "GID"
        | "HISTCMD"
        | "HISTSIZE"
        | "LINENO"
        | "LINES"
        | "OPTIND"
        | "PPID"
        | "RANDOM"
        | "SAVEHIST"
        | "SHLVL"
        | "status"
        | "TRY_BLOCK_ERROR"
        | "TRY_BLOCK_INTERRUPT"
        | "TTYIDLE"
        | "UID"
        | "ZLE_RPROMPT_INDENT"
        | "ZSH_SUBSHELL" => SpecialType::Integer,
        "-" | "0" | "_" | "CDPATH" | "FIGNORE" | "FPATH" | "HISTCHARS" | "histchars" | "HOME"
        | "IFS" | "KEYBOARD_HACK" | "LANG" | "LC_ALL" | "LC_COLLATE" | "LC_CTYPE"
        | "LC_MESSAGES" | "LC_NUMERIC" | "LC_TIME" | "MAILPATH" | "MANPATH" | "MODULE_PATH"
        | "NULLCMD" | "OPTARG" | "PATH" | "POSTEDIT" | "PROMPT" | "prompt" | "PROMPT2"
        | "PROMPT3" | "PROMPT4" | "PS1" | "PS2" | "PS3" | "PS4" | "PSVAR" | "READNULLCMD"
        | "RPROMPT" | "RPROMPT2" | "RPS1" | "RPS2" | "SPROMPT" | "TERM" | "TERMINFO"
        | "TERMINFO_DIRS" | "USERNAME" | "WORDCHARS" | "ZSH_EVAL_CONTEXT" => SpecialType::Scalar,
        _ => return None,
    })
}

// Other names that suppress WARN_NESTED_VAR.
const SPECIAL_PARAMETERS: &[&str] = &[
    "argv",
    "pipestatus",
    "PWD",
    "OLDPWD",
    "path",
    "cdpath",
    "fpath",
    "manpath",
    "MAILCHECK",
    "mailpath",
    "module_path",
    "psvar",
    "signals",
    "TMPPREFIX",
    "ZSH_EXEPATH",
    "funcstack",
    "funcfiletrace",
    "funcsourcetrace",
    "functrace",
    "EPOCHSECONDS",
    "EPOCHREALTIME",
];

/// Whether the shell itself reads, computes or watches a parameter of this
/// name. The editor and the modules know the names of their own.
pub(super) fn special_name(name: &str) -> bool {
    special_type(name).is_some()
        || SPECIAL_PARAMETERS.contains(&name)
        || readonly_special(name)
        || !prompt_names(name).is_empty()
        || path_scalar(name).is_some()
        || special_tie_partner(name).is_some()
        || privileges::is_identity(name)
        || name.starts_with("ZFTP_")
        || name.starts_with("ZCURSES_")
        || matches!(
            name,
            "KEYTIMEOUT" | "watch" | "WATCH" | "CURSOR_FORM" | "ZSH_DEBUG_CMD" | "ERRNO" | "TZ"
        )
}

// zsh's PM_READONLY_SPECIAL parameters, including the punctuation
// aliases. A local declared with -h has ordinary parameter semantics.
pub(super) fn readonly_special(name: &str) -> bool {
    matches!(
        name,
        "!" | "#"
            | "$"
            | "*"
            | "-"
            | "?"
            | "@"
            | "ARGC"
            | "HISTCMD"
            | "LINENO"
            | "PPID"
            | "status"
            | "TTYIDLE"
            | "ZSH_SUBSHELL"
            | "ZSH_EVAL_CONTEXT"
            | "zsh_eval_context"
    )
}

// Resolve the terminal only for a read of TTY or TTYIDLE.
#[cfg(unix)]
fn terminal() -> Option<std::fs::File> {
    use std::{io::IsTerminal, os::fd::AsFd};
    let (input, output, error) = (io::stdin(), io::stdout(), io::stderr());
    [input.as_fd(), output.as_fd(), error.as_fd()]
        .into_iter()
        .filter_map(|fd| fd.try_clone_to_owned().ok().map(std::fs::File::from))
        .find(IsTerminal::is_terminal)
}

fn tty_name() -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        let path = platform::DirectoryAnchor::Open(terminal()?).locate().ok()?;
        Some(word::directory_bytes(&path))
    }
    #[cfg(windows)]
    {
        use std::io::IsTerminal;
        (io::stdin().is_terminal() || io::stdout().is_terminal() || io::stderr().is_terminal())
            .then(|| b"CON".to_vec())
    }
}

impl Shell<'_> {
    fn tty_idle(&self) -> Option<u64> {
        #[cfg(unix)]
        {
            let accessed = terminal()?.metadata().ok()?.accessed().ok()?;
            Some(accessed.elapsed().unwrap_or_default().as_secs())
        }
        #[cfg(windows)]
        {
            if !self.startup_path_ties && self.emulation != "zsh" {
                return None;
            }
            tty_name()?;
            // Console handles have no access time. The shell timestamps a
            // submitted line when it receives the key accepting that line.
            let event = self
                .active_event
                .and_then(|number| self.history.get(number));
            Some(event.map_or_else(
                || self.seconds.elapsed().as_secs(),
                |entry| history::now().saturating_sub(entry.start),
            ))
        }
    }
}

pub(super) const FUNCNEST: usize = 500;

pub(super) fn temp_prefix(dir: PathBuf) -> Vec<u8> {
    dir.join("zsh").into_os_string().into_encoded_bytes()
}

enum Initial {
    Integer(i64),
    Text(&'static str),
    Temporary,
    Terminal,
    Account,
    Signals,
}

// Generate the listing and lookup together. A stored binding (including an
// explicit unset) always wins. No shell needs a copy of the table at startup.
macro_rules! defaults {
    ($($name:literal => $value:expr),* $(,)?) => {
        pub(super) const DEFAULT_NAMES: &[&str] = &[$($name),*];
        fn initial(name: &str) -> Option<Initial> {
            use Initial::*;
            Some(match name {
                $($name => $value,)*
                _ => return None,
            })
        }
    };
}

defaults! {
    "FUNCNEST" => Integer(FUNCNEST as i64),
    "KEYTIMEOUT" => Integer(40),
    "LISTMAX" => Integer(100),
    "MAILCHECK" => Integer(60),
    "TRY_BLOCK_ERROR" => Integer(-1),
    "TRY_BLOCK_INTERRUPT" => Integer(-1),
    "OPTIND" => Integer(1),
    "KEYBOARD_HACK" => Text(""),
    "OPTARG" => Text(""),
    "NULLCMD" => Text("cat"),
    "READNULLCMD" => Text("more"),
    "SPROMPT" => Text("zsh: correct '%R' to '%r' [nyae]? "),
    "TIMEFMT" => Text("%J  %U user %S system %P cpu %*E total"),
    "TMPPREFIX" => Temporary,
    "TTY" => Terminal,
    "VENDOR" => Text(if cfg!(target_os = "linux") { "pc" } else { env::consts::ARCH }),
    "WORDCHARS" => Text("*?_-.[]~=/&;!#$%^(){}<>"),
    "HOME" => Account,
    "LOGNAME" => Account,
    "USERNAME" => Account,
    "signals" => Signals,
}

pub(super) fn has_default(name: &str) -> bool {
    initial(name).is_some()
}

pub(super) const DEFAULT_FLOAT_PRECISION: usize = 10;

#[derive(PartialEq, Default, Clone, Copy)]
pub(crate) enum Numeric {
    #[default]
    None,
    Integer(u32),
    Fixed(usize),
    Scientific(usize),
}

impl Numeric {
    /// Whether C_BASES and OCTAL_ZEROES decide how it is written.
    pub(super) fn follows_options(self) -> bool {
        matches!(self, Self::Integer(8 | 16))
    }

    /// The text of a float parameter that holds this finite value.
    pub(super) fn write_float(self, value: f64, text: &mut Vec<u8>) {
        text.clear();
        // Nothing is ever refused by a vector.
        let _ = match self {
            Self::Scientific(digits) => {
                let _ = write!(text, "{value:.*e}", digits.saturating_sub(1));
                let end = text.iter().rposition(|&b| b == b'e').unwrap_or(text.len());
                let exponent = std::str::from_utf8(&text[end..])
                    .ok()
                    .and_then(|e| e.strip_prefix('e')?.parse::<i32>().ok())
                    .unwrap_or(0);
                text.truncate(end);
                write!(text, "e{exponent:+03}")
            }
            Self::Fixed(digits) => write!(text, "{value:.digits$}"),
            Self::None | Self::Integer(_) => unreachable!("not floating point"),
        };
    }
}

#[derive(PartialEq, Clone, Copy)]
pub(crate) struct Justification {
    pub left: bool,
    pub zero: bool,
    pub width: usize,
}

#[derive(PartialEq, Clone, Default)]
pub(crate) struct Parameter {
    pub data: Data,
    pub number: Numeric,
    pub numeric_value: Option<arithmetic::Number>,
    /// An integer's base was given or taken over from a constant: it stays.
    pub fixed_base: bool,
    pub exported: bool,
    pub readonly: bool,
    // Keep the binding in scope while parameter expansion treats it as unset.
    pub unset: bool,
    // Set when typeset made the binding unset (TYPESET_TO_UNSET): zsh's
    // PM_DECLARED, which typeset +m still lists while the value is unset.
    pub declared: bool,
    pub case: Option<bool>,
    // Justification applies during substitution. Keep the stored spelling
    // for typeset -p and subsequent substring assignments.
    pub justification: Option<Justification>,
    pub tied_to: Option<(String, u8)>,
    pub database: Option<Arc<ztie::Database>>,
    pub unique: bool,
    pub tagged: bool,
    pub hide_special: bool,
    // An explicit -h is visible in expansion. Detaching a local from a
    // special or private binding can outlive the attribute itself.
    pub hide_attribute: bool,
    // Set only on the binding supplied by zsh/parameter. A local declaration
    // with the same name starts with the ordinary parameter defaults.
    pub live: bool,
    // Only the widget's own binding has typed compstate elements.
    pub completion_state: bool,
    /// One of the parameters that a completion function gets: zsh calls them
    /// local and special.
    pub completion: bool,
    pub hide_value: bool,
    pub named_directory: bool,
    pub reference_depth: Option<usize>,
    pub reference_upscope: bool,
    pub reference_expired: bool,
}

// Special elements of compstate are local to the completion function.
// Unknown keys follow the ordinary association rules.
pub(super) fn completion_element(key: &[u8]) -> Result<bool> {
    match key {
        b"nmatches"
        | b"quote"
        | b"quoting"
        | b"unambiguous"
        | b"unambiguous_cursor"
        | b"unambiguous_positions"
        | b"insert_positions"
        | b"list_lines"
        | b"all_quotes"
        | b"ignored" => Err(Fault::read_only(String::from_utf8_lossy(key))),
        b"context" | b"parameter" | b"redirect" | b"restore" | b"list" | b"insert" | b"exact"
        | b"exact_string" | b"pattern_match" | b"pattern_insert" | b"list_max" | b"last_prompt"
        | b"to_end" | b"old_list" | b"old_insert" | b"vared" => Ok(true),
        _ => Ok(false),
    }
}

impl Runtime {
    pub(super) fn elapsed_seconds(&self) -> i64 {
        (self.seconds_offset as i64).wrapping_add(self.seconds.elapsed().as_secs() as i64)
    }
}

impl Shell<'_> {
    pub(super) fn integer_text(&self, value: i64, base: u32, prefix: bool) -> String {
        if base == 10 {
            return value.to_string();
        }
        let mut n = value.unsigned_abs();
        let mut digits = Vec::new();
        loop {
            digits.push(
                char::from_digit((n % u64::from(base)) as u32, base)
                    .unwrap()
                    .to_ascii_uppercase(),
            );
            n /= u64::from(base);
            if n == 0 {
                break;
            }
        }
        let sign = if value < 0 { "-" } else { "" };
        let mut text = sign.to_owned();
        if prefix {
            match (self.options.contains_id(opt!("cbases")), base) {
                (true, 8) if self.options.contains_id(opt!("octalzeroes")) => text.push('0'),
                (true, 16) => text.push_str("0x"),
                _ => text.push_str(&format!("{base}#")),
            }
        }
        text.extend(digits.into_iter().rev());
        text
    }
}

#[derive(Clone)]
pub(crate) struct Saved {
    /// Counts up with every binding saved: the last one goes back first.
    order: u64,
    parameter: Option<Arc<Parameter>>,
    /// The variable of the environment, name and value.
    environment: Option<(OsString, OsString)>,
    special: Option<Special>,
    pub(super) private: bool,
}

impl Saved {
    fn next_order() -> u64 {
        static ORDER: AtomicU64 = AtomicU64::new(0);
        ORDER.fetch_add(1, Ordering::Relaxed)
    }
}

#[derive(Clone, Copy)]
pub(super) enum BindingScope {
    Local,
    Hidden,
    Prefix,
}

#[derive(Clone)]
enum Special {
    HiddenPath,
    Seconds(std::time::Instant, f64),
    SecondsValue(f64),
    Random(Box<Random>),
    RandomSeed(u32),
    ArgZero(Vec<u8>),
    OldPwd(Option<PathBuf>),
    Argv(Arc<Vec<Vec<u8>>>),
    HistorySize(usize),
    Identity(u32),
    /// Of the line editor. None if it was not set.
    Editor(Option<Data>),
}

/// The 15 bits returned by RANDOM on the Linux reference host come from
/// a lagged additive generator. Subshells keep their own copy of its state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Random {
    words: [u32; 31],
    cursor: usize,
}

impl Random {
    pub(super) fn seeded(seed: u32) -> Self {
        let mut words = [0; 31];
        words[0] = seed.max(1);
        // Park-Miller initialization takes the seed as a signed word.
        for i in 1..words.len() {
            let prev = i64::from(words[i - 1] as i32);
            words[i] = (prev * 16807).rem_euclid(2147483647) as u32;
        }
        let mut state = Self { words, cursor: 3 };
        for _ in 0..10 * words.len() {
            state.next();
        }
        state
    }

    fn next(&mut self) -> u32 {
        let i = self.cursor;
        let n = self.words.len();
        let value = self.words[i].wrapping_add(self.words[(i + n - 3) % n]);
        self.words[i] = value;
        self.cursor = (i + 1) % n;
        (value >> 1) & 0x7fff
    }
}

pub(crate) fn identifier(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit()) && zeta_lex::base_identifier(name)
}

/// Whether a declaration or an indirect assignment takes this name. zsh 5.9.3
/// knows no dot in a name. A name in a namespace, which starts with one, comes
/// from its development version.
pub(super) fn nameable(target: &str) -> bool {
    let name = target.split('[').next().unwrap();
    !name.contains('.') || name.starts_with('.') && name[1..].contains('.')
}

pub(super) fn subscript_range(sub: &str) -> Option<(&str, &str)> {
    if !sub.contains(',') {
        return None;
    }
    let mut command = false;
    let mut depth = 0usize;
    let mut chars = sub.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == '\x60' {
            command = !command;
        } else if !command {
            match c {
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => return Some((&sub[..i], &sub[i + 1..])),
                _ => {}
            }
        }
    }
    None
}

/// Whether more than a range stands between the brackets, as in `[1,2,3]`.
/// zsh reads two indexes and then finds no end of the subscript.
pub(super) fn overlong_subscript(sub: &str) -> bool {
    subscript_range(sub).is_some_and(|(_, last)| subscript_range(last).is_some())
}

/// A semicolon in the text of an index ends the arithmetic expression.
pub(super) fn index_expression(expr: &str) -> (&str, Option<&str>) {
    let mut depth = 0usize;
    let mut chars = expr.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' if expr[i + 1..].starts_with(';') && depth == 0 => {
                return (&expr[..i], Some(&expr[i..]));
            }
            '\\' => {
                chars.next();
            }
            '[' | '{' | '(' => depth += 1,
            ']' | '}' | ')' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => return (&expr[..i], Some(&expr[i..])),
            _ => {}
        }
    }
    (expr, None)
}

#[test]
fn word_subscript_pattern_search() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = tests::eval_at(
        r#"v='猫  beta beak'
           print -r -- "$v[(wr)b*]" "$v[(wR)b*]" "$v[(wi)b*]" "$v[(wI)b*]" "$v[(wi)x*]"
           v='one::two words::three'
           print -r -- "$v[(s[::]r)t*]" "$v[(s[::]rn:2:)t*]"
           print -r -- "$v[(ws[::]r)t*]" "$v[(ws[::]rn:2:)t*]""#,
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out, "beta beak 4 9 0\nt t\ntwo words three\n");
}

#[test]
fn word_subscript_ranges_preserve_original_spacing() {
    let dir = tempfile::tempdir().unwrap();
    let (_, out, err) = tests::eval_at(
        r#"v='α  beta   gamma delta'
           print -r -- "$v[(w)2,(w)-2]" "$v[1,(w)2]""#,
        dir.path(),
    );
    assert_eq!(err, "");
    assert_eq!(out, "beta   gamma α  beta\n");
}

#[test]
fn word_subscript_custom_separator() {
    let dir = tempfile::tempdir().unwrap();
    let (_, out, err) = tests::eval_at(
        r#"v='a:b::two words::last'
           print -r -- "$v[(ws[::])2]" "$v[(ws[::])-1]" "$v[(ws[::])1,(ws[::])2]" "$v[(s[::])2]""#,
        dir.path(),
    );
    assert_eq!(err, "");
    assert_eq!(out, "two words last a:b::two words :\n");
}

#[test]
fn word_subscript_escaped_separator() {
    let dir = tempfile::tempdir().unwrap();
    let (_, out, err) = tests::eval_at(
        r#"v=$'one\ttwo words\tthree'
           print -r -- "$v[(pws:\t:)2]""#,
        dir.path(),
    );
    assert_eq!(err, "");
    assert_eq!(out, "two words\n");
}

pub(super) fn prompt_names(name: &str) -> &'static [&'static str] {
    match name {
        "PS1" | "PROMPT" | "prompt" => &["PS1", "PROMPT", "prompt"],
        "PS2" | "PROMPT2" => &["PS2", "PROMPT2"],
        "PS3" | "PROMPT3" => &["PS3", "PROMPT3"],
        "PS4" | "PROMPT4" => &["PS4", "PROMPT4"],
        "RPS1" | "RPROMPT" => &["RPS1", "RPROMPT"],
        "RPS2" | "RPROMPT2" => &["RPS2", "RPROMPT2"],
        _ => &[],
    }
}

pub(super) const SPECIAL_TIES: &[(&str, &str)] = &[
    ("PATH", "path"),
    ("FPATH", "fpath"),
    ("MANPATH", "manpath"),
    ("CDPATH", "cdpath"),
    ("MODULE_PATH", "module_path"),
    ("FIGNORE", "fignore"),
    ("MAILPATH", "mailpath"),
    ("PSVAR", "psvar"),
];

/// The other half of a special tied pair, as zsh 5.9 pairs them.
pub(super) fn special_tie_partner(name: &str) -> Option<&'static str> {
    SPECIAL_TIES.iter().find_map(|&(s, a)| match name {
        _ if name == s => Some(a),
        _ if name == a => Some(s),
        _ => None,
    })
}

/// Colon-tied specials that keep the array and join the scalar from it.
/// Unlike PATH/path, both halves are stored so an element may hold a colon.
pub(super) fn colon_tied_pair(name: &str) -> Option<(&'static str, &'static str)> {
    const PAIRS: [(&str, &str); 5] = [
        ("CDPATH", "cdpath"),
        ("MODULE_PATH", "module_path"),
        ("FIGNORE", "fignore"),
        ("MAILPATH", "mailpath"),
        ("PSVAR", "psvar"),
    ];
    PAIRS
        .iter()
        .copied()
        .find(|&(scalar, array)| name == scalar || name == array)
}

pub(super) fn path_scalar(name: &str) -> Option<&'static str> {
    match name {
        "path" => Some("PATH"),
        "fpath" => Some("FPATH"),
        "manpath" => Some("MANPATH"),
        _ => None,
    }
}

// Hold the original binding across subscript evaluation. Arithmetic and
// command substitutions in the index can replace the variable being read.
pub(super) enum Value {
    Stored(Arc<Parameter>),
    Computed(Data),
}

impl Value {
    pub(super) fn data(&self) -> &Data {
        match self {
            Self::Stored(p) => &p.data,
            Self::Computed(data) => data,
        }
    }

    pub(super) fn into_data(self) -> Data {
        match self {
            Self::Stored(p) => p.data.clone(),
            Self::Computed(data) => data,
        }
    }
}

impl Shell<'_> {
    // A local declared after the reference can hide its referent. The saved
    // binding in the first intervening scope is the one visible to the alias.
    pub(super) fn reference_binding(&self, name: &str) -> Result<(String, Option<usize>)> {
        self.resolve_reference(name).map(|(n, slot, _)| (n, slot))
    }

    fn resolve_reference(&self, name: &str) -> Result<(String, Option<usize>, bool)> {
        let mut name = name.to_owned();
        let mut depth = self.scopes.len();
        let mut expired = false;
        let mut seen = HashSet::new();
        loop {
            let slot = (depth..self.scopes.len()).find(|&i| self.scopes[i].contains_key(&name));
            let p = self.binding_parameter(&name, slot);
            if let Some(p) = p
                && let Some(level) = p.reference_depth
                && let target = p.data.clone().scalar()
                && !target.is_empty()
            {
                if !seen.insert((name, slot)) {
                    return Err(Fault::error("invalid self reference"));
                }
                name = String::from_utf8(target)
                    .map_err(|_| Fault::error("invalid named reference"))?;
                expired = p.reference_expired;
                depth = level.min(self.scopes.len());
                continue;
            }
            return Ok((name, slot, expired));
        }
    }
    pub(super) fn binding_parameter(&self, name: &str, slot: Option<usize>) -> Option<&Parameter> {
        match slot {
            Some(i) => self.scopes[i][name].parameter.as_deref(),
            None => self.variables.get(name),
        }
    }
    pub(super) fn with_reference<T>(
        &mut self,
        name: &str,
        operation: impl FnOnce(&mut Self, &str) -> Result<T>,
    ) -> Result<T> {
        let (name, slot) = self.reference_binding(name)?;
        let Some(i) = slot else {
            return operation(self, &name);
        };
        let active = self.snapshot(&name);
        let saved = self.scopes[i][&name].clone();
        let order = saved.order;
        self.restore_one(&name, saved);
        let result = operation(self, &name);
        let mut updated = self.snapshot(&name);
        updated.order = order;
        self.scopes[i].insert(name.clone(), updated);
        self.restore_one(&name, active);
        result
    }

    // Like the prompt aliases, HISTCHARS and histchars share text but keep
    // their own declaration, scope and unset flags.
    pub(super) fn scalar_aliases(&self, name: &str) -> &'static [&'static str] {
        if self.emulation == "zsh" && matches!(name, "HISTCHARS" | "histchars") {
            &["HISTCHARS", "histchars"]
        } else {
            prompt_names(name)
        }
    }

    pub(crate) fn next_random(&mut self) -> u32 {
        self.random.next()
    }

    pub(crate) fn get(&mut self, name: &str) -> Option<Data> {
        self.get_value(name).map(Value::into_data)
    }

    pub(super) fn get_value(&mut self, name: &str) -> Option<Value> {
        self.get_parameter_value(name, true)
    }

    pub(super) fn indirect_parameter_name(&mut self, name: &str) -> Option<Data> {
        self.get_parameter_value(name, false).map(Value::into_data)
    }

    fn get_parameter_value(&mut self, name: &str, format: bool) -> Option<Value> {
        if self
            .variables
            .get(name)
            .is_some_and(|p| p.reference_depth.is_some())
        {
            return self
                .with_reference(name, |s, n| Ok(s.get_direct_value(n, format)))
                .ok()
                .flatten();
        }
        self.get_direct_value(name, format)
    }

    fn get_direct(&mut self, name: &str) -> Option<Value> {
        self.get_direct_value(name, true)
    }

    fn get_direct_value(&mut self, name: &str, format: bool) -> Option<Value> {
        let computed = |data| Some(Value::Computed(data));
        // C_BASES and OCTAL_ZEROES count when an integer is read.
        if format
            && let Some(p) = self.variables.get(name)
            && p.number.follows_options()
            && !p.unset
            && let (Numeric::Integer(base), Some(n)) = (p.number, p.numeric_value)
        {
            let text = self.integer_text(n.integer(), base, true);
            return computed(if p.justification.is_none() {
                Data::Scalar(text.into_bytes())
            } else {
                let mut p = p.clone();
                p.data = Data::Scalar(text.into_bytes());
                p.expanded_value()
            });
        }
        if let Some(db) = self.variables.get(name).and_then(|p| p.database.as_ref()) {
            return db.read().ok().map(Value::Computed);
        }
        if !self.scalar_aliases(name).is_empty() {
            let p = self.current(name);
            return (!p.unset)
                .then(|| Value::Computed(if format { p.expanded_value() } else { p.data }));
        }
        self.ensure_colon_tie(name);
        if self.variables.get(name).is_some_and(|p| p.unset) {
            return None;
        }
        if let Some(p) = self.variables.get(name).filter(|p| p.hide_special) {
            return computed(if format {
                p.expanded_value()
            } else {
                p.data.clone()
            });
        }
        if name == "UNDO_CHANGE_NO"
            && let Some(editor) = &mut self.editor
        {
            editor.settle();
        }
        if let Some(editor) = &self.editor {
            if let Some(p) = editor.parameter(name) {
                return computed(p.data);
            }
            if name == "NUMERIC" {
                return None;
            }
        }
        if name == "manpath" && self.get_direct("MANPATH").is_none() {
            return None;
        }
        if path_scalar(name).is_some() {
            return computed(self.current(name).data);
        }
        if name == "zsh_scheduled_events"
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            return computed(self.scheduled_events());
        }
        if !self.variables.contains_key(name)
            && (name.starts_with("ZFTP_") && self.modules.loaded.contains_key("zsh/zftp")
                || self.modules.resolve('p', name))
            && let Some(value) = self.module_parameter(name)
        {
            return computed(value);
        }
        let scalar = match name {
            n if readonly_special(n) => return computed(self.readonly_value(n)),
            "argv" => return computed(Data::Array(self.positional.as_ref().clone())),
            "0" if self.options.contains_id(opt!("posixargzero")) => {
                return computed(Data::Scalar(self.invocation_name.clone()));
            }
            "0" => return computed(Data::Scalar(self.argzero.clone())),
            "EUID" | "UID" | "GID" | "EGID" => self.identity(name).to_string(),
            "USERNAME"
                if (self.variables.contains_key(name) || self.environment.get(name).is_some())
                    && let Some(user) = self.username() =>
            {
                return computed(Data::Scalar(user));
            }
            "_" => return computed(Data::Scalar(self.previous_arg.clone())),
            "pipestatus" => {
                return computed(Data::Array(
                    self.pipeline
                        .iter()
                        .map(|n| n.to_string().into_bytes())
                        .collect(),
                ));
            }
            "HISTSIZE" | "SAVEHIST"
                if !self.variables.contains_key(name) && self.environment.get(name).is_none() =>
            {
                (if name == "HISTSIZE" { 30 } else { 0 }).to_string()
            }
            "SECONDS" => {
                let elapsed = self.seconds_offset + self.seconds.elapsed().as_secs_f64();
                match self.current(name).number {
                    Numeric::Fixed(p) => format!("{elapsed:.p$}"),
                    Numeric::Scientific(p) => format!("{:.*e}", p.saturating_sub(1), elapsed),
                    Numeric::Integer(base) if format => {
                        self.integer_text(self.elapsed_seconds(), base, true)
                    }
                    _ => self.elapsed_seconds().to_string(),
                }
            }
            "RANDOM" => {
                let n = self.next_random();
                match self.variables.get(name).map(|p| p.number) {
                    Some(Numeric::Integer(base)) if format => {
                        self.integer_text(n.into(), base, true)
                    }
                    _ => n.to_string(),
                }
            }
            "PWD" | "OLDPWD" if name == "PWD" || self.old_cwd.is_some() => {
                let dir = if name == "PWD" {
                    &self.cwd
                } else {
                    self.old_cwd.as_ref()?
                };
                return computed(Data::Scalar(word::directory_bytes(dir)));
            }
            _ if name.bytes().all(|b| b.is_ascii_digit()) && !name.is_empty() => {
                return self
                    .positional
                    .get(name.parse::<usize>().ok()?.checked_sub(1)?)
                    .cloned()
                    .map(Data::Scalar)
                    .map(Value::Computed);
            }
            _ => {
                return self
                    .variables
                    .shared(name)
                    .map(|p| {
                        if format && (p.case.is_some() || p.justification.is_some()) {
                            Value::Computed(p.expanded_value())
                        } else {
                            Value::Stored(p.clone())
                        }
                    })
                    .or_else(|| {
                        if let Some(initial) = self.initial_binding(name) {
                            computed(self.imported_or_default(name, Some(initial)).data)
                        } else {
                            self.environment
                                .get(name)
                                .map(|s| Value::Computed(Data::Scalar(s.as_encoded_bytes().into())))
                        }
                    });
            }
        };
        computed(Data::Scalar(scalar.into_bytes()))
    }

    // The private module skips caller-private bindings during function
    // lookup. Expose the previous binding, preserving writes to it on return.
    pub(super) fn hide_privates(&mut self) -> usize {
        let depth = self.hidden_privates.len();
        for i in (0..self.scopes.len()).rev() {
            let mut names: Vec<(u64, String)> = self.scopes[i]
                .iter()
                .filter(|&(_, v)| v.private)
                .map(|(k, v)| (v.order, k.clone()))
                .collect();
            names.sort_unstable_by(|a, b| b.cmp(a));
            for (order, name) in names {
                let mut current = self.snapshot(&name);
                current.order = order;
                let outer = self.scopes[i].remove(&name).unwrap();
                self.restore_one(&name, outer);
                self.hidden_privates.push((i, name, current));
            }
        }
        depth
    }

    pub(super) fn restore_privates(&mut self, depth: usize) {
        while self.hidden_privates.len() > depth {
            let (i, name, current) = self.hidden_privates.pop().unwrap();
            let mut outer = self.snapshot(&name);
            outer.private = true;
            outer.order = current.order;
            self.scopes[i].insert(name.clone(), outer);
            self.restore_one(&name, current);
        }
    }

    pub(super) fn export_hidden_privates(&self, environment: &mut platform::Environment) {
        for (i, name, saved) in &self.hidden_privates {
            if let Some((_, value)) = &saved.environment
                && saved.parameter.as_ref().is_some_and(|p| p.exported)
                && !self.scopes.iter().skip(i + 1).any(|s| s.contains_key(name))
            {
                environment.set(name, value);
            }
        }
    }

    pub(super) fn check_private_write(&mut self, name: &str) -> Result<()> {
        // A private with no predecessor is invisible in callees, but its
        // name is reserved. A callee may still declare its own local.
        if self.hidden_privates.iter().any(|(_, n, _)| n == name)
            && !self.variables.contains_key(name)
            && !self.scopes.iter().any(|s| s.contains_key(name))
            && self.get(name).is_none()
        {
            self.abort_expansion();
            return Err(Fault::error(format!(
                "{name}: can't modify read-only parameter"
            )));
        }
        Ok(())
    }

    pub fn snapshot(&self, name: &str) -> Saved {
        // A -h binding is independent of the special's scalar partner.
        // Save the actual local when hiding it for a function call.
        if path_scalar(name).is_some()
            && let Some(p) = self.variables.shared(name).filter(|p| p.hide_special)
        {
            return Saved {
                order: Saved::next_order(),
                parameter: Some(p.clone()),
                environment: self.environment.entry(name).cloned(),
                special: Some(Special::HiddenPath),
                private: false,
            };
        }
        let storage = path_scalar(name).unwrap_or(name);
        // A path array and its scalar share one value: once either half is
        // saved in this scope, the other half saves the same outer value.
        let partner = ["path", "fpath", "manpath"]
            .into_iter()
            .find(|&array| array != name && path_scalar(array) == Some(storage))
            .or_else(|| (storage != name).then_some(storage));
        if let Some(saved) = partner
            .and_then(|partner| self.scopes.last()?.get(partner))
            .filter(|saved| saved.special.is_none())
        {
            return Saved {
                order: Saved::next_order(),
                parameter: saved.parameter.clone(),
                environment: saved.environment.clone(),
                special: None,
                private: false,
            };
        }
        Saved {
            order: Saved::next_order(),
            parameter: if self.scalar_aliases(name).is_empty() {
                self.variables.shared(storage).cloned()
            } else {
                Some(Arc::new(self.current(name)))
            },
            environment: self.environment.entry(storage).cloned(),
            special: if self.variables.get(name).is_some_and(|p| p.hide_special) {
                None
            } else {
                match name {
                    "SECONDS" => Some(Special::Seconds(self.seconds, self.seconds_offset)),
                    "RANDOM" => Some(Special::Random(Box::new(self.random))),
                    "0" => Some(Special::ArgZero(self.argzero.clone())),
                    "OLDPWD" => Some(Special::OldPwd(self.old_cwd.clone())),
                    "argv" => Some(Special::Argv(self.positional.clone())),
                    "HISTSIZE" => Some(Special::HistorySize(self.history.settings.size)),
                    _ => match &self.editor {
                        Some(editor) if crate::zle::Editor::has_parameter(name) => {
                            Some(Special::Editor(editor.parameter(name).map(|p| p.data)))
                        }
                        _ => self.saved_identity(name).map(Special::Identity),
                    },
                }
            },
            private: false,
        }
    }
    /// An unhidden local special or a temporary assignment normally saves the
    /// value read by the getter. Restoring RANDOM therefore seeds the generator.
    /// A local SECONDS keeps its original clock, while a prefix saves a reading.
    pub(super) fn snapshot_binding(&mut self, name: &str, scope: BindingScope) -> Saved {
        if matches!(scope, BindingScope::Hidden) && path_scalar(name).is_some() {
            return Saved {
                order: Saved::next_order(),
                parameter: self.variables.shared(name).cloned(),
                environment: self.environment.entry(name).cloned(),
                special: Some(Special::HiddenPath),
                private: false,
            };
        }
        let mut saved = self.snapshot(name);
        let readonly = saved.parameter.as_ref().is_some_and(|p| p.readonly);
        let editor = self.editor.as_ref();
        saved.special = match saved.special {
            other if matches!(scope, BindingScope::Hidden) => other,
            Some(Special::Editor(_))
                if matches!(scope, BindingScope::Local)
                    && editor.is_some_and(|editor| editor.scope == self.scopes.len()) =>
            {
                None
            }
            Some(Special::Random(_)) => {
                if readonly && matches!(scope, BindingScope::Prefix) {
                    None
                } else {
                    let seed = self.next_random();
                    (!readonly).then_some(Special::RandomSeed(seed))
                }
            }
            Some(Special::Seconds(..)) if matches!(scope, BindingScope::Prefix) => {
                let elapsed = match self.current(name).number {
                    Numeric::Fixed(_) | Numeric::Scientific(_) => {
                        self.seconds_offset + self.seconds.elapsed().as_secs_f64()
                    }
                    _ => self.elapsed_seconds() as f64,
                };
                Some(Special::SecondsValue(elapsed))
            }
            other => other,
        };
        saved
    }

    pub fn restore_one(&mut self, name: &str, entry: Saved) {
        let identity = match entry.special {
            Some(Special::Identity(id)) => Some(id),
            _ => None,
        };
        self.restore_entry(std::borrow::Cow::Borrowed(name), entry);
        if let Some(id) = identity {
            self.restore_identities(vec![(name.to_owned(), id)]);
        }
    }
    pub fn restore(&mut self, saved: HashMap<String, Saved>) {
        // Bindings can share a value, as names do on Windows that differ in case
        // only. Each one was saved with what those before it had changed.
        let mut saved: Vec<_> = saved.into_iter().collect();
        saved.sort_unstable_by_key(|(_, entry)| std::cmp::Reverse(entry.order));
        let mut identities = Vec::new();
        for (name, entry) in saved {
            if let Some(Special::Identity(id)) = entry.special {
                identities.push((name.clone(), id));
            }
            self.restore_entry(std::borrow::Cow::Owned(name), entry);
        }
        if !identities.is_empty() {
            self.restore_identities(identities);
        }
    }
    fn restore_entry(&mut self, name: std::borrow::Cow<'_, str>, mut entry: Saved) {
        let storage = if let Some(storage) = path_scalar(&name)
            && !matches!(entry.special, Some(Special::HiddenPath))
        {
            self.variables.remove(&name);
            std::borrow::Cow::Borrowed(storage)
        } else {
            name
        };
        let reseeded = matches!(entry.special, Some(Special::RandomSeed(_)));
        match entry.special {
            Some(Special::Seconds(start, offset)) => {
                self.seconds = start;
                self.seconds_offset = offset;
            }
            Some(Special::SecondsValue(value)) => {
                self.seconds = std::time::Instant::now();
                self.seconds_offset = value;
            }
            Some(Special::Random(state)) => self.random = *state,
            Some(Special::RandomSeed(seed)) => self.random = Random::seeded(seed),
            Some(Special::ArgZero(value)) => self.argzero = value,
            Some(Special::OldPwd(path)) => self.old_cwd = path,
            Some(Special::Argv(args)) => self.positional = args,
            Some(Special::HistorySize(size)) => {
                self.history.settings.size = size;
                self.history.resize();
            }
            Some(Special::Editor(value)) => {
                if let Some(editor) = &mut self.editor {
                    editor.restore(&storage, value.as_ref());
                }
            }
            Some(Special::HiddenPath | Special::Identity(_)) | None => {}
        }
        if reseeded && let Some(p) = entry.parameter.as_mut().filter(|p| p.exported && !p.unset) {
            let value = self.next_random().to_string();
            Arc::make_mut(p).data = Data::Scalar(value.as_bytes().into());
            self.environment.set(&storage, value.as_ref());
        } else if let Some(variable) = entry.environment {
            let present = self.environment.entry(&storage);
            if variable.0 == *storage || !present.is_some_and(|v| self.is_anothers(&storage, v)) {
                self.environment.set_entry(variable);
            }
        } else {
            self.leave_environment(&storage);
        }
        if storage == "PATH"
            && let Some(p) = entry.parameter.as_ref().filter(|p| !p.exported)
        {
            self.environment.own_path = p.search_path();
        }
        if let Some(v) = entry.parameter {
            self.update_scalar_aliases(&storage, &v);
            self.variables.put(storage.into_owned(), v);
        } else {
            self.variables.remove(&storage);
        }
    }

    /// The zsh/parameter special that `name` reaches, unless an ordinary
    /// parameter hides it.
    pub(super) fn table_parameter(&self, name: &str) -> Option<modules::TableParameter> {
        modules::table_parameter(name)
            .filter(|_| !self.variables.contains_key(name) && self.modules.available('p', name))
    }

    /// Write a zsh/parameter special back to the table it shows.
    fn store_table(&mut self, name: &str, param: Parameter, fds: &Descriptors) -> Result<()> {
        let map = match param.data {
            Data::Association(map) => map,
            data => {
                self.dir_stack = Shared::new(data.fields());
                return Ok(());
            }
        };
        // An empty list replaces nothing, as in zsh.
        if map.is_empty() {
            return Ok(());
        }
        if name == "nameddirs" {
            self.named_dirs.clear();
        } else if let Some(table) = self.alias_table(name) {
            table.clear();
        }
        for (key, value) in map.iter() {
            self.set_table_entry(name, key, value, fds)?;
        }
        Ok(())
    }

    fn set_table_entry(
        &mut self,
        name: &str,
        key: &[u8],
        value: &[u8],
        fds: &Descriptors,
    ) -> Result<()> {
        match name {
            "options" => self.set_option_entry(key, value, fds),
            "nameddirs" => {
                self.named_dirs.insert(key.into(), value.into());
            }
            "commands" => {
                self.hash_commands(b"", &[[key, b"=", value].concat()], fds)?;
            }
            "functions" => self.define_from_text(key, value, fds)?,
            "dis_functions" => {
                self.define_from_text(key, value, fds)?;
                if let Some(function) = self.functions.remove(key) {
                    self.disabled.functions.insert(key.into(), function);
                }
            }
            _ => self.define_alias(name, key, value),
        }
        Ok(())
    }

    /// `unset 'special[key]'` for a writable zsh/parameter association.
    pub(super) fn unset_table_entry(
        &mut self,
        name: &str,
        key: &[u8],
        fds: &Descriptors,
    ) -> Result<()> {
        match name {
            "options" => {
                let name = String::from_utf8_lossy(key)
                    .to_ascii_lowercase()
                    .replace('_', "");
                if builtins::OPTION_NAMES.contains(&builtins::option_key(&name).0) {
                    self.set_option_entry(key, b"off", fds);
                }
            }
            "nameddirs" => {
                self.named_dirs.remove(key);
            }
            "commands" => {
                if self.explicit_hash(key).is_some() || self.command_parameter(key).is_some() {
                    self.unhash_commands(false, &[key.into()], fds)?;
                }
            }
            "functions" => {
                self.functions.remove(key);
            }
            "dis_functions" => {
                self.disabled.functions.remove(key);
            }
            _ => {
                if let Some(table) = self.alias_table(name) {
                    table.remove(key);
                }
            }
        }
        Ok(())
    }

    pub(super) fn set_option_entry(&mut self, key: &[u8], value: &[u8], fds: &Descriptors) {
        let key = String::from_utf8_lossy(key);
        let result = match value {
            b"on" => self.option(&key, true, fds),
            b"off" => self.option(&key, false, fds),
            _ => Err(Fault::error(format!(
                "invalid value: {}",
                String::from_utf8_lossy(value)
            ))),
        };
        if let Err(warning) = result {
            self.report_at(warning, fds, self.line);
        }
    }
    // A local can hide one half of a tie. Resolve the other half at the
    // declaring scope for both assignments and declaration listings.
    fn tied_slot(&self, name: &str, peer: &str) -> Option<usize> {
        let depth = self
            .scopes
            .iter()
            .rposition(|s| s.contains_key(name))
            .map_or(0, |i| i + 1);
        self.scopes[depth..]
            .iter()
            .position(|s| s.contains_key(peer))
            .map(|i| depth + i)
    }

    pub(super) fn tied_peer(&self, name: &str, p: &Parameter) -> Option<&Parameter> {
        let (peer, _) = p.tied_to.as_ref()?;
        self.binding_parameter(peer, self.tied_slot(name, peer))
    }

    /// The partner a declaration listing shows: zsh looks the tied name up in
    /// the current scope, so a local hiding the partner lists its own value
    /// (B02typeset, an F:BUG the suite expects). Without a visible binding the
    /// partner at the declaring scope is shown.
    pub(super) fn listed_tied_peer(
        &self,
        name: &str,
        p: &Parameter,
    ) -> Option<std::borrow::Cow<'_, Parameter>> {
        let (peer, _) = p.tied_to.as_ref()?;
        self.variables
            .get(peer)
            .or_else(|| self.tied_peer(name, p))
            .map(std::borrow::Cow::Borrowed)
            .or_else(|| {
                self.is_path_tie(name)
                    .then(|| std::borrow::Cow::Owned(self.current(peer)))
            })
    }

    pub(super) fn is_path_tie(&self, name: &str) -> bool {
        self.startup_path_ties
            && (path_scalar(name).is_some()
                || matches!(name, "PATH" | "FPATH" | "MANPATH")
                || colon_tied_pair(name).is_some())
            && !self.variables.get(name).is_some_and(|p| p.hide_special)
    }

    /// Install a colon-tied special pair on first use, keeping the array.
    pub(super) fn ensure_colon_tie(&mut self, name: &str) {
        let Some((scalar, array)) = colon_tied_pair(name) else {
            return;
        };
        if !self.startup_path_ties || self.colon_ties_absent.contains(scalar) {
            return;
        }
        if self.variables.contains_key(scalar) || self.variables.contains_key(array) {
            return;
        }
        if self.variables.get(name).is_some_and(|p| p.hide_special) {
            return;
        }
        self.install_colon_tie(scalar, array);
    }

    /// Bring a colon-tied pair back for assignment after `unset`.
    pub(super) fn revive_colon_tie(&mut self, name: &str) {
        let Some((scalar, array)) = colon_tied_pair(name) else {
            return;
        };
        if !self.startup_path_ties {
            return;
        }
        self.colon_ties_absent.remove(scalar);
        if self.variables.contains_key(scalar) || self.variables.contains_key(array) {
            return;
        }
        self.install_colon_tie(scalar, array);
    }

    fn install_colon_tie(&mut self, scalar: &'static str, array: &'static str) {
        let from_env = self
            .environment
            .get(scalar)
            .map(|v| v.as_encoded_bytes().to_vec());
        let exported = from_env.is_some();
        // Empty from the start is an empty array. A value from the environment
        // is split on colons; on Windows, CDPATH also accepts the host separator
        // the way main's `cd` search did via env::split_paths.
        let fields = match from_env.as_deref() {
            None | Some([]) => Vec::new(),
            Some(value) if scalar == "CDPATH" => {
                let colon: Vec<_> = value.split(|b| *b == b':').map(Vec::from).collect();
                #[cfg(windows)]
                {
                    if let Ok(native) = word::native(value) {
                        let paths: Vec<_> = env::split_paths(&native)
                            .map(|p| p.as_os_str().as_encoded_bytes().into())
                            .collect();
                        // Prefer the host split when it yields more than one field,
                        // otherwise keep the colon split (zsh's CDPATH separator).
                        if paths.len() > 1 || !value.contains(&b':') {
                            paths
                        } else {
                            colon
                        }
                    } else {
                        colon
                    }
                }
                #[cfg(not(windows))]
                {
                    colon
                }
            }
            Some(value) => value.split(|b| *b == b':').map(Vec::from).collect(),
        };
        let joined = fields.join(&b':');
        self.variables.insert(
            array.to_owned(),
            Parameter {
                data: Data::Array(fields),
                tied_to: Some((scalar.to_owned(), b':')),
                ..Default::default()
            },
        );
        self.variables.insert(
            scalar.to_owned(),
            Parameter {
                data: Data::Scalar(joined),
                exported,
                tied_to: Some((array.to_owned(), b':')),
                ..Default::default()
            },
        );
    }

    pub(super) fn mark_colon_tie_absent(&mut self, name: &str) {
        if let Some((scalar, _)) = colon_tied_pair(name) {
            self.colon_ties_absent.insert(scalar);
        }
    }

    pub(super) fn unset_tied_peer(&mut self, name: &str, p: &Parameter) {
        let Some((peer, _)) = &p.tied_to else {
            return;
        };
        let slot = self.tied_slot(name, peer);
        if self
            .binding_parameter(peer, slot)
            .and_then(|other| other.tied_to.as_ref())
            .is_some_and(|(target, _)| target == name)
        {
            if let Some(i) = slot {
                // Drop the saved binding without exposing it over a newer local.
                let saved = self.scopes[i].get_mut(peer).unwrap();
                saved.parameter = None;
                saved.environment = None;
            } else {
                self.variables.remove(peer);
                self.environment.remove(peer);
            }
        }
    }

    pub fn store_param(
        &mut self,
        name: &str,
        mut param: Parameter,
        fds: &Descriptors,
    ) -> Result<()> {
        param.unset = false;
        if name == "0" && !param.hide_special {
            self.argzero = param.data.clone().scalar();
        }
        if name == "RANDOM" && !param.hide_special && param.exported && !self.current(name).exported
        {
            param.data = Data::Scalar(self.next_random().to_string().into_bytes());
        }
        if param.live && !param.hide_special && self.modules.resolve('p', name) {
            return self.store_table(name, param, fds);
        }
        // A table that a module or the shell gave becomes one of zsh's own order.
        if let Data::Association(map) = &mut param.data
            && !param.live
            && !map.is_hashed()
        {
            let mut hashed = Association::new_hashed();
            for (key, value) in std::mem::take(Arc::make_mut(map)).into_ordered() {
                hashed.insert(key, value);
            }
            *map = Arc::new(hashed);
        }
        if name == "MANPATH"
            && !param.hide_special
            && param.unique
            && let Data::Scalar(value) = &mut param.data
        {
            let mut fields: Vec<_> = value.split(|b| *b == b':').map(Vec::from).collect();
            Data::retain_unique(&mut fields);
            *value = fields.join(&b':');
        }
        if matches!(name, "PATH" | "FPATH")
            && param.unique
            && let Data::Scalar(value) = &mut param.data
        {
            #[cfg(windows)]
            if name == "PATH" && !param.hide_special {
                commands::normalize_path_list(value);
            }
            let paths = env::split_paths(word::native(value)?);
            let mut seen = HashSet::new();
            let unique = paths.filter(|p| seen.insert(p.as_os_str().to_owned()));
            *value = env::join_paths(unique)
                .map_err(|e| Fault::error(e.to_string()))?
                .as_encoded_bytes()
                .into();
        }
        if name == "PATH" {
            self.command_cache = Default::default();
        }
        if name == "argv" && !param.hide_special {
            self.positional = Arc::new(param.data.fields());
            self.variables.remove(name);
            return Ok(());
        }
        let state = &mut *self.state;
        if !param.hide_special
            && let Some(editor) = &mut state.editor
            && let Some(result) = editor.set(name, &param.data)
        {
            return result;
        }
        if name == "HISTNO" && !param.hide_special && state.editor.is_some() {
            self.set_history_line(&param.data, fds);
            return Ok(());
        }
        if !param.hide_special
            && let Some(storage) = path_scalar(name)
        {
            self.variables.remove(name);
            let components = param.data.fields();
            if storage == "MANPATH" {
                let mut upper = self.current(storage);
                upper.unique = param.unique;
                upper.data = Data::Scalar(components.join(&b':'));
                return self.store_param(storage, upper, fds);
            }
            let paths: Result<Vec<_>> = components.iter().map(|s| word::native(s)).collect();
            let joined = env::join_paths(paths?).map_err(|e| Fault::error(e.to_string()))?;
            let mut upper = self.current(storage);
            upper.unique = param.unique;
            upper.data = Data::Scalar(joined.as_encoded_bytes().into());
            return self.store_param(storage, upper, fds);
        }
        if param.unique
            && let Data::Array(vals) = &mut param.data
        {
            Data::retain_unique(vals);
        }
        self.normalize_watch_assignment(name, &mut param);
        if let Some((peer, sep)) = &param.tied_to {
            let hidden = self.tied_slot(name, peer);
            let other = self.binding_parameter(peer, hidden).cloned();
            if let Some(mut other) = other
                && other.tied_to.as_ref().is_some_and(|(n, _)| n == name)
            {
                other.data = match &mut param.data {
                    Data::Scalar(v) => {
                        let mut fields: Vec<_> =
                            v.split(|c| c == sep).map(<[u8]>::to_vec).collect();
                        if param.unique || other.unique {
                            Data::retain_unique(&mut fields);
                            *v = fields.join(sep);
                        }
                        Data::Array(fields)
                    }
                    Data::Array(v) => {
                        if other.unique {
                            Data::retain_unique(v);
                        }
                        Data::Scalar(v.join(sep))
                    }
                    _ => return Err(Fault::error("invalid tied parameter type")),
                };
                other.unset = false;
                if let Some(i) = hidden {
                    let saved = self.scopes[i].get_mut(peer).unwrap();
                    if other.exported
                        && let Data::Scalar(bytes) = &other.data
                    {
                        saved.environment = Some((peer.into(), word::native(bytes)?.to_owned()));
                    }
                    saved.parameter = Some(Arc::new(other));
                } else {
                    self.store_single(peer, other)?;
                }
            }
        }
        if let Some(db) = &param.database {
            db.write(&param.data)?;
        }
        self.store_single(name, param)
    }
    /// Names that differ in case only are one variable of the environment on
    /// Windows. It belongs to the exported parameter spelled as it is there,
    /// not to a parameter `outer` beside `OUTER` or `path` beside `PATH`.
    fn is_anothers(&self, name: &str, (owner, _): &(OsString, OsString)) -> bool {
        cfg!(windows)
            && owner != name
            && owner.to_str().is_some_and(|owner| {
                let exported = |p: &Parameter| p.exported && !p.unset;
                path_scalar(name) == Some(owner) || self.variables.get(owner).is_some_and(exported)
            })
    }
    /// The parameter `name` is not exported, or no more.
    pub(super) fn leave_environment(&mut self, name: &str) {
        if name == "PATH" {
            self.environment.own_path = None;
        }
        if let Some(variable) = self.environment.entry(name)
            && !self.is_anothers(name, variable)
        {
            self.environment.remove(name);
        }
    }

    pub(super) fn store_single(&mut self, name: &str, mut param: Parameter) -> Result<()> {
        // Commands are looked for in the special `PATH`, exported or not, also
        // while another parameter hides it.
        let own_path = match name {
            "PATH" if param.hide_special => self.environment.lookup_path().map(Into::into),
            "PATH" if !param.exported => param.search_path(),
            _ => None,
        };
        if param.exported && !param.unset && matches!(param.data, Data::Scalar(_)) {
            let mut bytes = param.data.clone().scalar();
            match param.case {
                Some(true) => bytes.make_ascii_uppercase(),
                Some(false) => bytes.make_ascii_lowercase(),
                None => {}
            }
            if bytes.contains(&0) {
                return Err(Fault::error("NUL in exported parameter"));
            }
            #[cfg(windows)]
            if name == "PATH" && !param.hide_special {
                commands::normalize_path_list(&mut bytes);
            }
            self.environment.set(name, word::native(&bytes)?);
        } else {
            self.leave_environment(name);
        }
        if own_path.is_some() {
            self.environment.own_path = own_path;
        }
        let auto_name = self.options.contains_id(opt!("autonamedirs"));
        if (auto_name || param.named_directory)
            && self.options.contains_id(opt!("interactive"))
            && !self.scopes.iter().any(|scope| scope.contains_key(name))
        {
            let key = name.as_bytes();
            if auto_name || self.named_dirs.contains_key(key) {
                if let Data::Scalar(bytes) = &param.data
                    && !param.unset
                    && param.number == Numeric::None
                    && param.reference_depth.is_none()
                    && let Some(path) = named_directory_path(bytes)
                {
                    self.named_dirs.insert(key.into(), path.into());
                    param.named_directory = true;
                } else if param.named_directory || matches!(param.data, Data::Scalar(_)) {
                    self.named_dirs.remove(key);
                }
            }
        }
        self.update_scalar_aliases(name, &param);
        self.variables.insert(name.to_owned(), param);
        if name == "CURSOR_FORM" && self.editor.is_some() {
            self.cursor_context_changed()?;
        }
        Ok(())
    }
    fn update_scalar_aliases(&mut self, name: &str, param: &Parameter) {
        if !param.hide_special {
            for &peer in self.scalar_aliases(name) {
                if peer != name {
                    let mut p = self.current(peer);
                    if !p.hide_special {
                        p.data.clone_from(&param.data);
                        self.variables.insert(peer.into(), p);
                    }
                }
            }
        }
    }

    fn readonly_value(&self, name: &str) -> Data {
        let text = match name {
            "?" | "status" => self.last.to_string(),
            "#" | "ARGC" => self.positional.len().to_string(),
            "@" | "*" => return Data::Array(self.positional.as_ref().clone()),
            "$" => self.signal_pid(self.shell_pid).to_string(),
            "!" => self.last_pid.to_string(),
            "-" => {
                let sh = self.options.contains_id(opt!("shoptionletters"));
                ('0'..='y')
                    .filter(|&letter| {
                        builtins::option_letter(letter, sh).is_some_and(|name| {
                            let (key, invert) = builtins::option_key(name);
                            self.options.contains(key) != invert
                        })
                    })
                    .collect()
            }
            "HISTCMD" => self.history_number().to_string(),
            "LINENO" => self.line.to_string(),
            "PPID" => self.parent_pid.to_string(),
            "TTYIDLE" => self
                .tty_idle()
                .map_or_else(|| "-1".into(), |seconds| seconds.to_string()),
            "ZSH_SUBSHELL" => self.subshell_level.to_string(),
            "ZSH_EVAL_CONTEXT" => self.eval_context.join(":"),
            "zsh_eval_context" => {
                return Data::Array(
                    self.eval_context
                        .iter()
                        .map(|s| s.as_bytes().into())
                        .collect(),
                );
            }
            _ => unreachable!(),
        };
        Data::Scalar(text.into_bytes())
    }

    /// A privileged shell does not run what the environment has for PS4, the
    /// one parameter that zsh marks so (PM_DONTIMPORT_SUID, Src/params.c).
    /// Other programs still get it.
    pub(super) fn leave_out_imports(&mut self) {
        if !self.options.contains_id(opt!("privileged")) || self.variables.contains_key("PS4") {
            return;
        }
        let Some(value) = self.environment.get("PS4").map(OsString::from) else {
            return;
        };
        self.environment.remove("PS4");
        for name in ["PS4", "PROMPT4"] {
            let own = self.current(name);
            self.variables.insert(name.into(), own);
        }
        self.environment.set("PS4", &value);
    }

    pub(super) fn default_names(&self) -> impl Iterator<Item = &str> {
        DEFAULT_NAMES
            .iter()
            .copied()
            .filter(|name| self.initial_binding(name).is_some())
    }

    fn initial_binding(&self, name: &str) -> Option<Initial> {
        // Changing options with `emulate` does not replace startup bindings.
        if self.startup_path_ties
            || self.emulation == "zsh"
            || matches!(name, "OPTIND" | "MAILCHECK" | "USERNAME")
            || self.options.contains_id(opt!("interactive"))
                && matches!(name, "KEYTIMEOUT" | "WORDCHARS")
        {
            initial(name)
        } else {
            None
        }
    }

    fn imported_or_default(&self, name: &str, initial: Option<Initial>) -> Parameter {
        let inherited = self.environment.get(name);
        let mut p = Parameter {
            exported: inherited.is_some(),
            ..Default::default()
        };
        if let Some(Initial::Integer(default)) = initial {
            let n = inherited.map_or(default, |s| imported_integer(s.as_encoded_bytes()));
            p.number = Numeric::Integer(10);
            p.numeric_value = Some(arithmetic::Number::Int(n));
            p.data = Data::Scalar(n.to_string().into_bytes());
        } else if let Some(value) = inherited {
            p.data = Data::Scalar(value.as_encoded_bytes().into());
        } else {
            p.data = match initial {
                Some(Initial::Text(text)) => Data::Scalar(text.as_bytes().into()),
                Some(Initial::Temporary) => {
                    #[cfg(windows)]
                    let dir = env::temp_dir();
                    #[cfg(unix)]
                    let dir = PathBuf::from(std::path::MAIN_SEPARATOR_STR).join("tmp");
                    Data::Scalar(temp_prefix(dir))
                }
                Some(Initial::Terminal) => Data::Scalar(tty_name().unwrap_or_default()),
                Some(Initial::Account) if !self.startup_path_ties && self.emulation != "zsh" => {
                    Data::Scalar(
                        self.environment
                            .get("USER")
                            .unwrap_or_default()
                            .as_encoded_bytes()
                            .into(),
                    )
                }
                Some(Initial::Account) => {
                    p.exported = name != "USERNAME";
                    let user = self
                        .username()
                        .or_else(|| {
                            platform::id_name(self.identity("UID"), false).map(String::into_bytes)
                        })
                        .unwrap_or_default();
                    Data::Scalar(if name == "HOME" {
                        platform::user_home(&user).unwrap_or_default()
                    } else {
                        user
                    })
                }
                Some(Initial::Signals) => Data::Array(
                    std::iter::once(b"EXIT".to_vec())
                        .chain(signals::listed_signals().map(|(_, name)| name.into_bytes()))
                        .chain([b"ZERR".to_vec(), b"DEBUG".to_vec()])
                        .collect(),
                ),
                _ => Data::default(),
            };
        }
        p
    }

    pub fn current(&self, name: &str) -> Parameter {
        let prompts = self.scalar_aliases(name);
        if let Some(&storage) = prompts.first() {
            return self.variables.get(name).cloned().unwrap_or_else(|| {
                let default = match storage {
                    "PS1" if self.options.contains_id(opt!("interactive")) => "%m%# ",
                    "PS2" if self.options.contains_id(opt!("interactive")) => "%_> ",
                    "HISTCHARS" => "!^#",
                    "PS3" => "?# ",
                    "PS4" => "+%N:%i> ",
                    _ => "",
                };
                let inherited = self.environment.get(name).is_some();
                let bytes = prompts
                    .iter()
                    .find_map(|key| self.environment.get(key))
                    .map_or(default.as_bytes(), |value| value.as_encoded_bytes());
                Parameter {
                    data: Data::Scalar(bytes.into()),
                    unset: storage.starts_with('R') && !inherited,
                    exported: inherited,
                    ..Default::default()
                }
            });
        }
        if let Some(p) = self.variables.get(name).filter(|p| p.hide_special) {
            return p.clone();
        }
        if let Some(table) = self.table_parameter(name) {
            let (frozen, unique) = self.modules.table_marks(name);
            return Parameter {
                data: self
                    .module_parameter(name)
                    .expect("every zsh/parameter special has a value"),
                readonly: table.readonly || frozen,
                live: !table.readonly,
                hide_value: self.modules.table_value_hidden(name),
                unique,
                ..Default::default()
            };
        }
        let dynamic = match name {
            "sysparams" | "errnos" | "exint" | "exstr" | "exarr"
                if self.modules.available('p', name) && !self.variables.contains_key(name) =>
            {
                return Parameter {
                    data: self.module_parameter(name).unwrap(),
                    readonly: matches!(name, "sysparams" | "errnos"),
                    number: if name == "exint" {
                        Numeric::Integer(10)
                    } else {
                        Numeric::None
                    },
                    ..Default::default()
                };
            }
            "zgdbm_tied" if self.modules.available('p', name) => self.module_parameter(name),
            "mapfile"
                if !self.variables.contains_key(name) && self.modules.available('p', name) =>
            {
                return Parameter {
                    data: Data::association(BTreeMap::new()),
                    ..Default::default()
                };
            }
            ".zle.hlgroups"
                if !self.variables.contains_key(name) && self.modules.available('p', name) =>
            {
                return Parameter {
                    data: Data::shared_association(self.hlgroups.0.clone()),
                    ..Default::default()
                };
            }
            ".zle.sgr"
            | ".zle.esc"
            | "ZCURSES_COLORS"
            | "ZCURSES_COLOR_PAIRS"
            | "zcurses_windows"
            | "zcurses_attrs"
            | "zcurses_colors"
            | "zcurses_keycodes"
                if !self.variables.contains_key(name) && self.modules.available('p', name) =>
            {
                return Parameter {
                    data: self
                        .module_parameter(name)
                        .unwrap_or_else(|| Data::association(BTreeMap::new())),
                    number: if matches!(name, "ZCURSES_COLORS" | "ZCURSES_COLOR_PAIRS") {
                        Numeric::Integer(10)
                    } else {
                        Numeric::None
                    },
                    readonly: true,
                    ..Default::default()
                };
            }
            "zsh_scheduled_events"
                if !self.variables.contains_key(name) && self.modules.available('p', name) =>
            {
                return Parameter {
                    data: self.scheduled_events(),
                    readonly: true,
                    ..Default::default()
                };
            }
            n if n.starts_with("ZFTP_")
                && !matches!(n, "ZFTP_TMOUT" | "ZFTP_VERBOSE" | "ZFTP_PREFS")
                && self.modules.loaded.contains_key("zsh/zftp")
                && !self.variables.contains_key(n)
                && let Some(data) = self.module_parameter(n) =>
            {
                return Parameter {
                    readonly: true,
                    number: if matches!(n, "ZFTP_PORT" | "ZFTP_COUNT" | "ZFTP_SIZE") {
                        Numeric::Integer(10)
                    } else {
                        Numeric::None
                    },
                    data,
                    ..Default::default()
                };
            }
            _ => None,
        };
        if let Some(data) = dynamic {
            return Parameter {
                data,
                readonly: true,
                ..Default::default()
            };
        }
        if readonly_special(name) {
            let mut p = self.variables.get(name).cloned().unwrap_or_default();
            p.data = self.readonly_value(name);
            p.readonly = true;
            if matches!(name, "ZSH_EVAL_CONTEXT" | "zsh_eval_context") {
                let peer = if name == "ZSH_EVAL_CONTEXT" {
                    "zsh_eval_context"
                } else {
                    "ZSH_EVAL_CONTEXT"
                };
                p.tied_to = Some((peer.to_owned(), b':'));
            }
            if special_type(name).is_some_and(SpecialType::numeric) {
                p.number = Numeric::Integer(10);
            }
            return p;
        }
        if name == "argv" {
            return Parameter {
                data: Data::Array(self.positional.as_ref().clone()),
                unset: self.variables.get(name).is_some_and(|p| p.unset),
                ..Default::default()
            };
        }
        if let Some(editor) = &self.editor
            && !self.variables.get(name).is_some_and(|p| p.hide_special)
        {
            if let Some(p) = editor.parameter(name) {
                return p;
            }
            if name == "NUMERIC" {
                return Parameter {
                    number: Numeric::Integer(10),
                    ..Default::default()
                };
            }
        }
        if let Some(storage) = path_scalar(name) {
            let mut p = self.current(storage);
            if self.is_path_tie(name) {
                p.exported = false;
                p.tied_to = Some((storage.to_owned(), b':'));
            }
            let value = p.data.scalar();
            #[cfg(windows)]
            let value = {
                let mut value = value;
                if storage == "PATH" && !p.hide_special {
                    commands::normalize_path_list(&mut value);
                }
                value
            };
            p.data = Data::Array(if storage == "MANPATH" && !value.is_empty() {
                value.split(|b| *b == b':').map(Vec::from).collect()
            } else if value.is_empty() {
                vec![]
            } else {
                word::native(&value)
                    .ok()
                    .into_iter()
                    .flat_map(env::split_paths)
                    .map(|p| p.as_os_str().as_encoded_bytes().into())
                    .collect()
            });
            return p;
        }
        let mut p = self
            .variables
            .get(name)
            .cloned()
            .unwrap_or_else(|| self.imported_or_default(name, self.initial_binding(name)));
        if name == "0" {
            p.data = Data::Scalar(self.argzero.clone());
        }
        if p.number == Numeric::None && special_type(name).is_some_and(SpecialType::numeric) {
            p.number = Numeric::Integer(10);
        }
        if self.is_path_tie(name)
            && let Some(peer) = special_tie_partner(name)
        {
            p.tied_to = Some((peer.to_owned(), b':'));
        } else if p.hide_special || p.unset {
        } else if name == "USERNAME" {
            if let Some(user) = self.username() {
                p.data = Data::Scalar(user);
            }
        } else if privileges::is_identity(name) {
            let id = self.identity(name);
            p.data = Data::Scalar(id.to_string().into_bytes());
            p.numeric_value = Some(arithmetic::Number::Int(i64::from(id)));
        }
        p
    }

    /// The binding a declaration starts from. The history sizes keep their
    /// value outside the table until they are assigned.
    pub(super) fn current_for_declaration(&mut self, name: &str) -> Parameter {
        let mut p = self.current(name);
        if matches!(name, "HISTSIZE" | "SAVEHIST")
            && !p.hide_special
            && !p.unset
            && let Some(data) = self.get(name)
        {
            p.data = data;
            p.numeric_value = None;
        }
        p
    }

    /// Read the backing value of a binding already selected for listing.
    pub(super) fn listed_parameter(&mut self, name: &str, values: bool) -> Parameter {
        if self.parameter_autoload(name) {
            return Parameter::default();
        }
        self.ensure_colon_tie(name);
        let mut p = self.current(name);
        if name == "pipestatus" && !p.hide_special {
            p.data = Data::Array(Vec::new());
        }
        if values {
            self.populate_listing_value(name, &mut p);
        }
        p
    }

    pub(super) fn populate_listing_value(&mut self, name: &str, p: &mut Parameter) {
        if p.hide_special || p.unset {
            return;
        }
        if name == "pipestatus" {
            p.data = Data::Array(
                self.pipeline
                    .iter()
                    .map(|n| n.to_string().into_bytes())
                    .collect(),
            );
        } else if matches!(
            name,
            "0" | "_" | "PWD" | "OLDPWD" | "HISTSIZE" | "SAVEHIST" | "RANDOM" | "SECONDS"
        ) && let Some(data) = self.get(name)
        {
            p.data = data;
            // A listing shows the number itself where the text has a base.
            p.numeric_value = match p.number {
                Numeric::Integer(10) => None,
                Numeric::Integer(_) if name == "SECONDS" => {
                    Some(arithmetic::Number::Int(self.elapsed_seconds()))
                }
                Numeric::Integer(_) => p.numeric_value,
                _ => None,
            };
        } else if !self.variables.contains_key(name)
            && self.table_parameter(name).is_none()
            && self.modules.available('p', name)
            && matches!(
                name,
                "termcap" | "terminfo" | "widgets" | "keymaps" | "langinfo"
            )
            && let Some(data) = self.module_parameter(name)
        {
            p.data = data;
        }
    }

    pub fn assign(
        &mut self,
        target: &str,
        data: Data,
        append: bool,
        fds: &Descriptors,
    ) -> Result<()> {
        let kind = match data {
            Data::Scalar(_) => "scalar",
            _ => "array",
        };
        self.assign_as(target, data, append, fds, Some(kind))
    }

    // None skips scope warnings for temporary prefixes and arithmetic
    // assignments that have already checked the original binding.
    pub(super) fn assign_as(
        &mut self,
        target: &str,
        data: Data,
        append: bool,
        fds: &Descriptors,
        kind: Option<&str>,
    ) -> Result<()> {
        let mut data = data;
        if self.write_own(target, &mut data, append) {
            return Ok(());
        }
        let base = target.split('[').next().unwrap();
        if !self.variables.contains_key(base) {
            self.modules.revive_parameter(base);
        }
        if self.modules.has_extra_autoloads() && !self.variables.contains_key(base) {
            self.modules.resolve('p', base);
            self.autoload_result()?;
        }
        if self
            .variables
            .get(base)
            .is_some_and(|p| p.reference_depth.is_some())
        {
            let (target_name, slot, expired) = self.resolve_reference(base)?;
            if expired
                && slot.is_none()
                && !self.variables.contains_key(&target_name)
                && self.environment.get(&target_name).is_none()
            {
                self.substitution_status = Some(1);
                return Ok(());
            }
            if let Some(i) = slot {
                let saved = &self.scopes[i][&target_name];
                if saved.parameter.is_none()
                    && saved.environment.is_none()
                    && saved.special.is_none()
                {
                    self.substitution_status = Some(1);
                    return Ok(());
                }
            }
            return self.with_reference(base, |s, n| {
                if s.variables
                    .get(n)
                    .is_some_and(|p| p.reference_depth.is_some())
                {
                    return s.set_reference(n, data, s.current(n), fds);
                }
                s.assign_direct(&format!("{n}{}", &target[base.len()..]), data, append, fds)
                    .map_err(Fault::of_assignment)
            });
        }
        let created = kind.is_some() && self.creates_global(base);
        if let Some(kind) = kind
            && !created
            && base == target
            && self.sets_nested(base)
        {
            self.warn_function(
                &format!("{kind} parameter {base} set in enclosing scope"),
                fds,
            );
        }
        self.assign_direct(target, data, append, fds)
            .map_err(Fault::of_assignment)?;
        if created {
            self.warn_create_global(base, fds);
        }
        Ok(())
    }

    // WARN_NESTED_VAR: `name` lives in a scope outside the running function.
    pub(super) fn sets_nested(&mut self, name: &str) -> bool {
        if !self.options.contains_id(opt!("warnnestedvar"))
            || self.declaring
            || self.scopes.is_empty()
            || readonly_special(name)
            || special_type(name).is_some()
            || SPECIAL_PARAMETERS.contains(&name)
            || self.get(name).is_none()
            || self
                .variables
                .get(name)
                .is_some_and(|p| p.reference_depth.is_some() || p.hide_special)
        {
            return false;
        }
        let level = (0..self.scopes.len())
            .rev()
            .find(|&i| self.scopes[i].contains_key(name))
            .map_or(0, |i| i + 1);
        level < self.scopes.len()
    }

    // Reports `message` with the running function's name, as zsh does.
    pub(super) fn warn_function(&mut self, message: &str, fds: &Descriptors) {
        let Some(function) = self
            .callstack
            .iter()
            .rev()
            .find(|frame| frame.function)
            .map(|frame| String::from_utf8_lossy(&frame.name).into_owned())
        else {
            return;
        };
        let line = self.line;
        self.report_at(
            Fault::error(format!("{message} in function {function}")),
            fds,
            line,
        );
    }

    // WARN_CREATE_GLOBAL: setting `name` now would create it inside a function.
    pub(super) fn creates_global(&mut self, name: &str) -> bool {
        // An unset local keeps its scope slot until the function returns.
        self.options.contains_id(opt!("warncreateglobal"))
            && self.calls > self.fork_calls
            && !self.scopes.iter().any(|scope| scope.contains_key(name))
            && self.get_value(name).is_none()
    }

    // zsh check_warn_pm: a parameter a function body creates globally.
    pub(super) fn warn_create_global(&mut self, name: &str, fds: &Descriptors) {
        let Some(function) = self
            .callstack
            .iter()
            .rev()
            .find(|frame| frame.function)
            .map(|frame| String::from_utf8_lossy(&frame.name).into_owned())
        else {
            return;
        };
        let Some(param) = self.variables.get(name) else {
            return;
        };
        if param.reference_depth.is_some() {
            return;
        }
        let kind = match &param.data {
            Data::Array(_) => "array",
            Data::Association(_) => "associative array",
            _ if param.number != Numeric::None => "numeric",
            _ => "scalar",
        };
        let line = self.line;
        self.report_at(
            Fault::error(format!(
                "{kind} parameter {name} created globally in function {function}"
            )),
            fds,
            line,
        );
    }

    // Only references that survive their target's frame need work on return.
    fn track_reference(&mut self, name: &str, depth: usize) {
        if depth > 0
            && self.scopes[depth - 1]
                .get(name)
                .is_none_or(|saved| saved.parameter.is_some())
        {
            self.scoped_references
                .entry(depth)
                .or_default()
                .insert(name.into());
        }
    }

    pub(super) fn leave_parameter_scope(&mut self) {
        let depth = self.scopes.len();
        let scope = self.scopes.pop().unwrap();
        let Some(names) = self.scoped_references.remove(&depth) else {
            if !scope.is_empty() {
                self.restore(Arc::unwrap_or_clone(scope.0));
            }
            return;
        };
        let removed: HashSet<_> = scope.keys().cloned().collect();
        self.restore(Arc::unwrap_or_clone(scope.0));
        for name in names {
            // A chain may have initialized a reference hidden by a local.
            for slot in (0..self.scopes.len()).map(Some).chain([None]) {
                if slot.is_some_and(|i| !self.scopes[i].contains_key(&name)) {
                    continue;
                }
                // A later declaration may have removed or retargeted the reference.
                let Some(p) = self
                    .binding_parameter(&name, slot)
                    .filter(|p| p.reference_depth == Some(depth))
                else {
                    continue;
                };
                let mut p = p.clone();
                let target = p.data.clone().scalar();
                let Ok(target) = std::str::from_utf8(&target) else {
                    continue;
                };
                let outer = self
                    .scopes
                    .iter()
                    .rposition(|s| s.contains_key(target))
                    .map_or(0, |i| i + 1);
                p.reference_depth = Some(outer);
                // A never-defined target can still be created by an assignment.
                // Only a binding actually removed by this return can expire.
                p.reference_expired = removed.contains(target)
                    && !self.variables.contains_key(target)
                    && self.environment.get(target).is_none();
                self.track_reference(&name, outer);
                if let Some(i) = slot {
                    self.scopes[i].get_mut(&name).unwrap().parameter = Some(Arc::new(p));
                } else {
                    self.variables.insert(name.clone(), p);
                }
            }
        }
    }

    pub(super) fn set_reference(
        &mut self,
        name: &str,
        value: Data,
        mut p: Parameter,
        fds: &Descriptors,
    ) -> Result<()> {
        let Data::Scalar(target) = &value else {
            return Err(Fault::error("invalid named reference"));
        };
        if !target.is_empty() && !std::str::from_utf8(target).is_ok_and(identifier) {
            return Err(Fault::error(format!(
                "invalid variable name: {}",
                String::from_utf8_lossy(target)
            )));
        }
        // A delayed initializer sees the caller's current locals. Only -u
        // fixes the lookup boundary at declaration time.
        if !p.reference_upscope
            && let Ok(target_name) = std::str::from_utf8(target)
            && (self.variables.contains_key(target_name)
                || self.environment.get(target_name).is_some()
                || self.modules.resolve('p', target_name))
        {
            let scope = self
                .scopes
                .iter()
                .rposition(|s| s.contains_key(target_name));
            p.reference_depth = Some(scope.map_or(0, |i| {
                if target_name == name && self.scopes[i][name].parameter.is_some() {
                    i
                } else {
                    i + 1
                }
            }));
        }
        p.reference_expired = false;
        if !target.is_empty()
            && let Some(depth) = p.reference_depth
        {
            self.track_reference(name, depth);
        }
        p.data = value;
        let saved = self.snapshot(name);
        self.store_param(name, p, fds)?;
        if let Err(e) = self.with_reference(name, |_, _| Ok(())) {
            self.restore_one(name, saved);
            return Err(e);
        }
        Ok(())
    }

    /// Whether `name` is an association that only holds its entries: writing
    /// one of them concerns nothing else in the shell.
    pub(super) fn plain_association(&self, name: &str) -> bool {
        self.variables.get(name).is_some_and(|p| {
            matches!(p.data, Data::Association(_))
                && !p.readonly
                && !p.unset
                && !p.completion_state
                && p.database.is_none()
        }) && self.scalar_aliases(name).is_empty()
            && path_scalar(name).is_none()
            && name != "argv"
            && !readonly_special(name)
            && (self.editor.is_none() || !crate::zle::Editor::has_parameter(name))
    }

    fn assign_direct(
        &mut self,
        target: &str,
        mut data: Data,
        append: bool,
        fds: &Descriptors,
    ) -> Result<()> {
        let (name, index) = if let Some((name, sub)) = target.split_once('[') {
            (
                name,
                Some(
                    sub.strip_suffix(']')
                        .ok_or_else(|| Fault::ends_list(format!("not an identifier: {target}")))?,
                ),
            )
        } else {
            (target, None)
        };
        // The subscript has to end where the name does.
        if index == Some("")
            || index.is_some()
                && expansion::subscript_end(&target[name.len()..], self.encoding).ok()
                    != Some(target.len() - name.len())
        {
            return Err(Fault::ends_list(format!("not an identifier: {target}")));
        }
        if index.is_none()
            && let Ok(i) = name.parse::<usize>()
            && (i != 0 || !self.variables.get(name).is_some_and(|p| p.hide_special))
        {
            let slot = if i == 0 {
                if self.options.contains_id(opt!("posixargzero")) {
                    return Err(Fault::read_only("0"));
                }
                &mut self.argzero
            } else if bounds::room_for_elements(self.positional.len(), i) {
                let args = Arc::make_mut(&mut self.positional);
                if args.len() < i {
                    args.resize(i, vec![]);
                }
                &mut args[i - 1]
            } else {
                return Err(Fault::error("invalid positional parameter"));
            };
            if append {
                slot.extend(data.scalar());
            } else {
                *slot = data.scalar();
            }
            return Ok(());
        }
        if !identifier(name) && name != "0" {
            if readonly_special(name) {
                self.abort_expansion();
            }
            return Err(Fault::ends_list(format!("not an identifier: {target}")));
        }
        self.revive_colon_tie(name);
        if matches!(
            name,
            ".zle.sgr"
                | ".zle.esc"
                | "ZCURSES_COLORS"
                | "ZCURSES_COLOR_PAIRS"
                | "zcurses_windows"
                | "zcurses_attrs"
                | "zcurses_colors"
                | "zcurses_keycodes"
        ) && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            return Err(Fault::read_only(name));
        }
        if matches!(name, "mapfile" | ".zle.hlgroups")
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            if let Some(index) = index {
                if matches!(index, "*" | "@")
                    || matches!(data, Data::Array(_))
                    || index
                        .strip_prefix('(')
                        .and_then(|s| s.split_once(')'))
                        .is_some_and(|(flags, _)| flags.contains(['i', 'I', 'r', 'R', 'k', 'K']))
                {
                    return Err(Fault::error(format!(
                        "{name}: attempt to set slice of associative array"
                    )));
                }
                let key = self.association_key(index.strip_prefix("(e)").unwrap_or(index), fds)?;
                if name == "mapfile" {
                    return self.mapfile_write(&key, &data.scalar(), append, fds);
                }
                let entry = self.hlgroups.entry(key).or_default();
                if !append {
                    entry.clear();
                }
                entry.extend(data.scalar());
                return Ok(());
            }
            let pairs = data.fields();
            if !pairs.len().is_multiple_of(2) {
                return Err(Fault::ends_list(
                    "bad set of key/value pairs for associative array",
                ));
            }
            if name == "mapfile" {
                for pair in pairs.as_chunks::<2>().0 {
                    self.mapfile_write(&pair[0], &pair[1], false, fds)?;
                }
            } else {
                if !append {
                    self.hlgroups.clear();
                }
                for pair in pairs.as_chunks::<2>().0 {
                    self.hlgroups.insert(pair[0].clone(), pair[1].clone());
                }
            }
            return Ok(());
        }
        // zsh/parameter's $functions defines a function from each value,
        // whole-array assignment first removing every defined function.
        if name == "functions"
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            let pairs = if let Some(index) = index {
                let key = self.association_key(index.strip_prefix("(e)").unwrap_or(index), fds)?;
                vec![key, data.scalar()]
            } else {
                let pairs = data.fields();
                if !pairs.len().is_multiple_of(2) {
                    return Err(Fault::ends_list(
                        "bad set of key/value pairs for associative array",
                    ));
                }
                if !append {
                    let names: Vec<_> = self.functions.keys().cloned().collect();
                    for name in names {
                        self.functions.remove(&name);
                    }
                }
                pairs
            };
            for pair in pairs.as_chunks::<2>().0 {
                self.define_from_text(&pair[0], &pair[1], fds)?;
            }
            return Ok(());
        }
        // One entry of an ordinary association is written in place: a copy
        // of the table for each would make filling it quadratic. The key is
        // expanded first and may itself assign, so the table is looked at again.
        if let Some(sub) = index
            && !matches!(sub, "*" | "@")
            && matches!(data, Data::Scalar(_))
            && self.plain_association(name)
            && !subscript::searches(sub)
        {
            let key = self.flagless_key(sub, fds)?;
            if self.plain_association(name)
                && let Some(Parameter {
                    data: Data::Association(map),
                    ..
                }) = self.variables.get_mut(name)
            {
                let map = Arc::make_mut(map);
                map.set_or_append(key, &data.scalar(), append);
                return Ok(());
            }
        }
        // An element of a module's table that only shows something: langinfo's
        // entries are read-only each, the others as a whole.
        if let Some(sub) = index
            && matches!(name, "langinfo" | "terminfo")
            && !self.variables.contains_key(name)
            && self.modules.available('p', name)
        {
            if name == "terminfo" {
                return Err(Fault::read_only(name));
            }
            let key = self.flagless_key(sub, fds)?;
            return Err(Fault::read_only(String::from_utf8_lossy(&key)));
        }
        let found;
        let settled = match index {
            Some(sub) => self.settled(name, sub, fds)?,
            None => None,
        };
        let mut index = settled.as_deref().or(index);
        // Elements of an ordinary array are written in place too.
        let element = match index {
            None if matches!(data, Data::Scalar(_))
                && self.options.contains_id(opt!("ksharrays")) =>
            {
                Some("0")
            }
            Some("*" | "@") => None,
            index => index,
        };
        if let Some(sub) = element
            && let Some(array) = self.variables.own_shared(name)
            && matches!(array.data, Data::Array(_))
            && !array.readonly
            && array.tied_to.is_none()
        {
            let array = array.clone();
            let part = self.reach(&array.data, sub, Want::Default, fds)?;
            let same = |p: &Arc<Parameter>| Arc::ptr_eq(p, &array);
            if self.variables.shared(name).is_some_and(same) {
                // The array is copied as long as another holds it.
                drop(array);
                return self.write_part(name, &part, data, append);
            }
            // Working out the subscript changed the parameter. The assignment
            // goes to what is there now, as in zsh.
            found = part.text(self.options.contains_id(opt!("ksharrays")));
            index = Some(&found);
        }
        let mut param = self.for_update(name)?;
        if index.is_none()
            && !param.hide_special
            && (matches!(name, "pipestatus" | "argv")
                || self.is_path_tie(name)
                    && (path_scalar(name).is_some()
                        || colon_tied_pair(name).is_some_and(|(_, array)| name == array)))
            && let Data::Scalar(value) = data
        {
            data = Data::Array(if value.is_empty() {
                vec![]
            } else {
                vec![value]
            });
        }
        if matches!(name, "HISTSIZE" | "SAVEHIST" | "ZLE_RPROMPT_INDENT") && !param.hide_special {
            if !matches!(param.number, Numeric::Integer(_)) {
                param.number = Numeric::Integer(10);
            }
            if append && param.numeric_value.is_none() {
                let previous = self.get(name).map(Data::scalar).unwrap_or_default();
                param.numeric_value = Some(arithmetic::Number::Int(
                    String::from_utf8_lossy(&previous).parse().unwrap_or(0),
                ));
            }
        }
        let is_private = self
            .scopes
            .last()
            .is_some_and(|s| s.get(name).is_some_and(|e| e.private));
        self.check_private_write(name)?;
        if is_private
            && !self.declaring
            && matches!(param.data, Data::Scalar(_))
            && matches!(data, Data::Array(_))
        {
            self.abort_expansion();
            return Err(Fault::error(format!(
                "{name}: attempt to assign array value to non-array"
            )));
        }
        param.exported |= self.options.contains_id(opt!("allexport")) && !is_private;
        if param.readonly && param.unset {
            if self.options.contains_id(opt!("posixbuiltins")) {
                return Err(Fault::read_only(name));
            }
            return Err(Fault::error(format!(
                "{name}: can't modify read-only parameter"
            )));
        }
        if param.readonly {
            return Err(Fault::read_only(name));
        }
        // Private bindings retain their declared type on whole-value writes.
        if is_private
            && index.is_none()
            && !append
            && matches!(param.data, Data::Array(_))
            && matches!(data, Data::Scalar(_))
            && !self.options.contains_id(opt!("ksharrays"))
        {
            data = Data::Array(data.fields());
        }
        if index.is_none()
            && matches!(param.data, Data::Association(_))
            && matches!(data, Data::Scalar(_))
            && !self.options.contains_id(opt!("ksharrays"))
        {
            if is_private || param.live && !param.hide_special {
                if is_private {
                    self.abort_expansion();
                }
                return Err(Fault::error(format!(
                    "{name}: attempt to set slice of associative array"
                )));
            }
            param.data = Data::default();
        }
        let index = match (&param.data, index) {
            // Numeric setters evaluate the entire expression. The subscript
            // still has to be evaluated and validated before the write.
            (Data::Scalar(_), Some(sub)) if !matches!(param.number, Numeric::None) => {
                if matches!(data, Data::Array(_)) {
                    return Err(Fault::error(format!(
                        "{name}: attempt to assign array value to non-array"
                    )));
                }
                if append {
                    return Err(Fault::error(
                        "attempt to add to slice of a numeric variable",
                    ));
                }
                self.reach(&param.data, sub, Want::Default, fds)?
                    .check(name)?;
                None
            }
            (Data::Array(_), Some("@" | "*")) => {
                data = Data::Array(data.fields());
                None
            }
            (Data::Array(_), None)
                if matches!(data, Data::Scalar(_))
                    && self.options.contains_id(opt!("ksharrays")) =>
            {
                Some("0")
            }
            _ => index,
        };
        if let Some(index) = index {
            match &mut param.data {
                Data::Association(map) => {
                    if matches!(index, "*" | "@")
                        || matches!(data, Data::Array(_))
                        || subscript::searches(index)
                    {
                        // A search for one entry has nothing to set without it.
                        let found = matches!(index, "*" | "@")
                            || matches!(data, Data::Array(_))
                            || subscript::matches_many(index)
                            || self.finds_entry(map.clone(), index, fds)?;
                        return Err(Fault::error(if found {
                            format!("{name}: attempt to set slice of associative array")
                        } else {
                            format!("{name}: attempt to set associative array to scalar")
                        }));
                    }
                    let map = Arc::make_mut(map);
                    let key = self.flagless_key(index, fds)?;
                    if param.live && !param.hide_special {
                        let mut value = if append {
                            map.remove(&key).unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        value.extend(data.scalar());
                        return self.set_table_entry(name, &key, &value, fds);
                    }
                    if param.completion_state && completion_element(&key)? && key == b"list_max" {
                        let mut n = self
                            .math(&String::from_utf8_lossy(&data.scalar()))?
                            .integer();
                        if append && let Some(old) = map.get(&key) {
                            n = n.wrapping_add(
                                String::from_utf8_lossy(old).parse().unwrap_or_default(),
                            );
                        }
                        map.insert(key, n.to_string().into_bytes());
                        return self.store_param(name, param, fds);
                    }
                    map.set_or_append(key, &data.scalar(), append);
                }
                current => {
                    let scalar = matches!(current, Data::Scalar(_)) && self.get(name).is_some();
                    let array_rhs = matches!(data, Data::Array(_));
                    if scalar && array_rhs {
                        return Err(Fault::error(format!(
                            "{name}: attempt to assign array value to non-array"
                        )));
                    }
                    if !scalar && !matches!(current, Data::Array(_)) {
                        *current = Data::Array(Vec::new());
                    }
                    let ksh = self.options.contains_id(opt!("ksharrays"));
                    self.reach(current, index, Want::Default, fds)?
                        .write(name, current, data, append, ksh)?;
                }
            }
        } else {
            if matches!(data, Data::Array(_)) {
                if matches!(param.data, Data::Scalar(_)) {
                    param.case = None;
                    param.justification = None;
                    param.exported &= self.declaring || self.options.contains_id(opt!("allexport"));
                }
                param.number = Numeric::None;
                param.numeric_value = None;
            }
            if let Data::Association(old) = &param.data {
                if matches!(data, Data::Scalar(_)) && self.options.contains_id(opt!("ksharrays")) {
                    return Err(Fault::ends_list(format!(
                        "{name}: attempt to set associative array to scalar"
                    )));
                }
                let pairs = data.fields();
                if !pairs.len().is_multiple_of(2) {
                    return Err(Fault::ends_list(
                        "bad set of key/value pairs for associative array",
                    ));
                }
                let mut map = if append && !(param.live && set_by_entry(name)) {
                    (**old).clone()
                } else {
                    old.empty_like()
                };
                for pair in pairs.as_chunks::<2>().0 {
                    map.insert(pair[0].clone(), pair[1].clone());
                }
                data = Data::user_association(map);
            } else if matches!(param.number, Numeric::None) && append {
                data = match (&param.data, data) {
                    (Data::Scalar(old), Data::Scalar(new)) => {
                        Data::Scalar([old.as_slice(), &new].concat())
                    }
                    (_, new @ Data::Array(_)) if self.get(name).is_none() => new,
                    (old, new) => Data::Array([old.clone().fields(), new.fields()].concat()),
                };
            }
            if !matches!(param.number, Numeric::None) {
                let bytes = data.scalar();
                let mut n = self.math(&String::from_utf8_lossy(&bytes))?;
                // The base of a value does not become that of a special one.
                let special = || special_type(name).is_some_and(SpecialType::numeric);
                if let Numeric::Integer(current) = param.number
                    && current == 10
                    && !param.fixed_base
                    && (param.hide_special || !special())
                    && let Some(base) = arithmetic::last_base()
                {
                    param.number = Numeric::Integer(base);
                    param.fixed_base = true;
                }
                if append {
                    n = n.binary(
                        "+",
                        param.numeric_value.unwrap_or(arithmetic::Number::Int(0)),
                    )?;
                }
                param.numeric_value = Some(match param.number {
                    Numeric::Integer(_) => arithmetic::Number::Int(n.integer()),
                    _ => arithmetic::Number::Float(n.float()),
                });
                data = Data::Scalar(match param.number {
                    Numeric::Integer(base) => {
                        self.integer_text(n.integer(), base, true).into_bytes()
                    }
                    _ if !n.float().is_finite() => n.text().into_bytes(),
                    number => {
                        let mut text = vec![];
                        number.write_float(n.float(), &mut text);
                        text
                    }
                });
            }
            match name {
                "HISTSIZE" | "SAVEHIST" if !param.hide_special => {
                    let n = param
                        .numeric_value
                        .unwrap_or(arithmetic::Number::Int(0))
                        .integer()
                        .max(i64::from(name == "HISTSIZE"));
                    param.numeric_value = Some(arithmetic::Number::Int(n));
                    data = Data::Scalar(match param.number {
                        Numeric::Integer(base) => self.integer_text(n, base, true).into_bytes(),
                        _ => n.to_string().into_bytes(),
                    });
                    if name == "HISTSIZE" {
                        self.history.settings.size = n as usize;
                        self.history.resize();
                    }
                }
                // Without a size of its own the terminal's applies.
                "COLUMNS" | "LINES"
                    if !param.hide_special
                        && matches!(param.numeric_value, Some(arithmetic::Number::Int(..=0))) =>
                {
                    if let (Numeric::Integer(base), Some((cols, rows))) =
                        (param.number, self.window.map(crate::zle::drawing_size))
                    {
                        let n = (if name == "COLUMNS" { cols } else { rows }) as i64;
                        param.numeric_value = Some(arithmetic::Number::Int(n));
                        data = Data::Scalar(self.integer_text(n, base, true).into_bytes());
                    }
                }
                "SECONDS" if !param.hide_special => {
                    let n = self.math(&String::from_utf8_lossy(&data.clone().scalar()))?;
                    self.seconds_offset = match param.number {
                        Numeric::Fixed(_) | Numeric::Scientific(_) => n.float(),
                        _ => n.integer() as f64,
                    };
                    self.seconds = std::time::Instant::now();
                    param.numeric_value = None;
                }
                "RANDOM" if !param.hide_special => {
                    let seed = self
                        .math(&String::from_utf8_lossy(&data.scalar()))?
                        .integer() as u32;
                    self.random = Random::seeded(seed);
                    param.numeric_value = None;
                    data = Data::Scalar(if param.exported && self.current(name).exported {
                        self.next_random().to_string().into_bytes()
                    } else {
                        Vec::new()
                    });
                }
                // Windows has one user ID and no call to change the others.
                "UID" | "EUID" | "GID" | "EGID"
                    if !param.hide_special
                        && (cfg!(unix) || name == "UID" || self.credentials.is_some()) =>
                {
                    let id = param.numeric_value.ok_or_else(|| {
                        Fault::error(format!(
                            "{name}: attempt to assign array value to non-array"
                        ))
                    })?;
                    // It has a value again after `unset`.
                    if let Some(p) = self.variables.get_mut(name) {
                        p.unset = false;
                    }
                    self.set_identity(name, id.integer())?;
                    if param.exported {
                        let id = self.identity(name).to_string();
                        self.environment.set(name, id.as_ref());
                    }
                    return Ok(());
                }
                "USERNAME" if !param.hide_special && self.credentials.is_some() => {
                    let Data::Scalar(user) = &data else {
                        return Err(Fault::error(format!(
                            "{name}: attempt to assign array value to non-array"
                        )));
                    };
                    self.set_username(user, fds);
                    data = Data::Scalar(self.username().unwrap_or_default());
                }
                "OLDPWD" => {
                    self.old_cwd = Some(PathBuf::from(word::native(&data.clone().scalar())?))
                }
                _ => {}
            }
            param.data = data;
        }
        if let Some(Justification {
            width: width @ 0, ..
        }) = &mut param.justification
            && let Data::Scalar(v) = &param.data
        {
            *width = characters(v).len();
        }
        self.store_param(name, param, fds)
    }

    /// Change a part of an array of the script's own where it lies.
    fn write_part(
        &mut self,
        name: &str,
        part: &subscript::Reach,
        data: Data,
        append: bool,
    ) -> Result<()> {
        let ksh = self.options.contains_id(opt!("ksharrays"));
        let Some(p) = self.variables.get_mut(name) else {
            return Ok(());
        };
        part.write(name, &mut p.data, data, append, ksh)?;
        if p.unique
            && let Data::Array(values) = &mut p.data
        {
            Data::retain_unique(values);
        }
        Ok(())
    }

    /// The bounds of a plain numeric subscript, counted from zero.
    pub(super) fn indices(&mut self, sub: &str, len: usize) -> Result<(i64, i64)> {
        if sub.is_empty() {
            return Err(Fault::error("invalid subscript"));
        }
        let (first, last) = subscript_range(sub).map_or((sub, None), |(a, b)| (a, Some(b)));
        let ksh = self.options.contains_id(opt!("ksharrays"));
        let mut position = |expr: &str| -> Result<i64> {
            let n = self.math_argument(expr)?.integer();
            Ok(if ksh && n >= 0 {
                n.saturating_add(1)
            } else {
                n
            })
        };
        let start = position(first)?;
        let end = last.map_or(Ok(start), position)?;
        if (start, end) == (0, 0) && self.options.contains_id(opt!("kshzerosubscript")) {
            return Ok((0, 0));
        }
        let index = |n: i64| if n < 0 { len as i64 + n } else { n - 1 };
        Ok((index(start), index(end)))
    }
    pub(super) fn association_key(&mut self, sub: &str, fds: &Descriptors) -> Result<Vec<u8>> {
        // Quotes belong to the key. Only a backslash in front of a bracket
        // goes; the rest is expanded like text in double quotes.
        if !sub.contains('\\') {
            return self.scalar_in_mode(sub, fds, expansion::Mode::HereDoc);
        }
        let mut text = String::new();
        let mut nested = 0usize;
        let mut i = 0;
        while let Some(c) = sub[i..].chars().next() {
            let start = i;
            i += c.len_utf8();
            match c {
                '\\' => {
                    let next = sub[i..].chars().next();
                    i += next.map_or(0, char::len_utf8);
                    // Inside further brackets the backslash stays.
                    if nested == 0 && next.is_some_and(|c| "[](){}".contains(c)) {
                        text.push_str(&sub[start + 1..i]);
                        continue;
                    }
                }
                '$' if sub[i..].starts_with('(') => {
                    i = start
                        + zeta_parse::word_part_end(&sub[start..], self.encoding)
                            .map_err(|e| Fault::error(e.message))?;
                }
                '[' => nested += 1,
                ']' => nested = nested.saturating_sub(1),
                _ => {}
            }
            text.push_str(&sub[start..i]);
        }
        self.scalar_in_mode(&text, fds, expansion::Mode::HereDoc)
    }
}

fn named_directory_path(bytes: &[u8]) -> Option<&[u8]> {
    let path = std::path::Path::new(word::native(bytes).ok()?);
    if !(bytes.starts_with(b"/") || path.is_absolute()) || bytes.contains(&0) {
        return None;
    }
    let end = if path.parent().is_some() {
        bytes.iter().rposition(|&b| !directory_separator(b))? + 1
    } else {
        bytes.len()
    };
    Some(&bytes[..end])
}

pub(super) fn declaration_word(bytes: &[u8]) -> Vec<u8> {
    if bytes.is_empty() {
        return b"''".into();
    }
    if let Some(nice) = functions::nice_quote(bytes, false) {
        return nice;
    }
    if !bytes
        .iter()
        .any(|b| b" \\'\"`$*?[](){}|;&<>!#~^=".contains(b))
    {
        return bytes.to_vec();
    }
    // As quotedzputs writes it: without empty quotes beside a quote.
    let mut out = Vec::new();
    for (i, part) in bytes.split(|&b| b == b'\'').enumerate() {
        if i > 0 {
            out.extend(b"\\'");
        }
        if !part.is_empty() {
            out.push(b'\'');
            out.extend(part);
            out.push(b'\'');
        }
    }
    out
}
impl Parameter {
    /// Where commands are looked for, when this is `PATH`.
    fn search_path(&self) -> Option<std::ffi::OsString> {
        let Data::Scalar(value) = &self.data else {
            return None;
        };
        #[cfg(windows)]
        let value = {
            let mut value = value.clone();
            commands::normalize_path_list(&mut value);
            value
        };
        #[cfg(windows)]
        let value = &value;
        (!self.unset && !self.hide_special)
            .then(|| word::native(value).ok().map(Into::into))
            .flatten()
    }
    /// Whether this is a special parameter that `unset` left without a value.
    /// It is not listed, though it is special again once it is assigned.
    pub(super) fn is_unset_special(&self, name: &str) -> bool {
        self.unset
            && !self.declared
            && !self.hide_special
            && (special_type(name).is_some() || has_default(name))
    }
    fn expanded_value(&self) -> Data {
        let Data::Scalar(raw) = &self.data else {
            return self.data.clone();
        };
        let mut value = raw.clone();
        if let Some(Justification { left, zero, width }) = self.justification {
            let chars = characters(raw);
            let width = if width == 0 { chars.len() } else { width };
            if left {
                let skip = chars
                    .iter()
                    .take_while(|c| {
                        if zero {
                            c.as_slice() == b"0"
                        } else {
                            matches!(c.as_slice(), b" " | b"\t")
                        }
                    })
                    .count();
                let keep = width.min(chars.len() - skip);
                value = chars[skip..skip + keep].concat();
                value.extend(std::iter::repeat_n(b' ', width - keep));
            } else if chars.len() > width {
                value = chars[chars.len() - width..].concat();
            } else if chars.len() < width {
                let mut prefix = 0;
                if zero {
                    prefix = raw.iter().take_while(|b| matches!(b, b' ' | b'\t')).count();
                    if !matches!(self.number, Numeric::None) && raw.get(prefix) == Some(&b'-') {
                        prefix += 1;
                    }
                    if matches!(self.number, Numeric::Integer(_)) {
                        if let Some(i) = raw.iter().position(|&b| b == b'#') {
                            prefix = i + 1;
                        } else if raw[prefix..].starts_with(b"0x") {
                            prefix += 2;
                        }
                    }
                }
                let zero = zero
                    && raw.get(prefix).is_some_and(|b| {
                        b.is_ascii_digit() || !matches!(self.number, Numeric::None)
                    });
                value.splice(
                    prefix..prefix,
                    std::iter::repeat_n(if zero { b'0' } else { b' ' }, width - chars.len()),
                );
            }
        }
        if let Some(upper) = self.case {
            let text = String::from_utf8_lossy(&value);
            value = if upper {
                text.to_uppercase()
            } else {
                text.to_lowercase()
            }
            .into_bytes();
        }
        Data::Scalar(value)
    }
    pub(super) fn has_attribute(&self, flag: char) -> bool {
        match flag {
            'a' => matches!(self.data, Data::Array(_)),
            'A' => matches!(self.data, Data::Association(_)),
            'i' => matches!(self.number, Numeric::Integer(_)),
            'E' => matches!(self.number, Numeric::Scientific(_)),
            'F' => matches!(self.number, Numeric::Fixed(_)),
            'L' => self.justification.is_some_and(|j| j.left),
            'R' => self.justification.is_some_and(|j| !j.left && !j.zero),
            'Z' => self.justification.is_some_and(|j| j.zero),
            'l' => self.case == Some(false),
            'u' => self.case == Some(true),
            'r' => self.readonly,
            't' => self.tagged,
            'T' => self.tied_to.is_some(),
            'U' => self.unique,
            'x' => self.exported,
            'h' => self.hide_attribute,
            'H' => self.hide_value,
            'n' => self.reference_depth.is_some(),
            _ => false,
        }
    }
    pub fn type_description(&self, name: &str, local: bool) -> String {
        let mut words = vec![];
        match self.number {
            Numeric::Integer(base) => {
                words.push("integer".to_owned());
                if self.shows_integer_base(name, base) {
                    words.push(base.to_string());
                }
            }
            Numeric::Fixed(_) | Numeric::Scientific(_) => words.push("float".to_owned()),
            Numeric::None => {}
        }
        for (enabled, attr) in [
            (matches!(self.data, Data::Array(_)), "array"),
            (matches!(self.data, Data::Association(_)), "association"),
            (local, "local"),
            (self.hide_special, "hide"),
            (self.case == Some(false), "lowercase"),
            (self.case == Some(true), "uppercase"),
            (self.readonly, "readonly"),
            (
                self.exported && (local || !matches!(self.data, Data::Scalar(_))),
                "exported",
            ),
            (self.unique, "unique"),
            (self.tagged, "tagged"),
            (self.tied_to.is_some(), "tied"),
            (self.reference_depth.is_some(), "nameref"),
        ] {
            if enabled {
                words.push(attr.into());
            }
        }
        if let Some(j) = self.justification {
            if j.left || !j.zero {
                words.push(format!(
                    "{} justified {}",
                    if j.left { "left" } else { "right" },
                    j.width
                ));
            }
            if j.zero {
                words.push(format!("zero filled {}", j.width));
            }
        }
        if let Some((other, _)) = &self.tied_to {
            words.push(other.clone());
        }
        words.push(name.into());
        words.join(" ")
    }
    pub(super) fn listed_declaration(
        &self,
        name: &str,
        one_per_line: bool,
        command: &str,
        peer: Option<&Parameter>,
        show_base: bool,
    ) -> Vec<u8> {
        self.declared(name, one_per_line, command, peer, show_base, false)
    }

    fn declared(
        &self,
        name: &str,
        one_per_line: bool,
        command: &str,
        peer: Option<&Parameter>,
        show_base: bool,
        carried: bool,
    ) -> Vec<u8> {
        let mut out = command.as_bytes().to_vec();
        out.push(b' ');
        // Parameter type order. A numeric argument terminates its option group.
        for flag in "aiEFALRZlurtxUhTnH".chars() {
            let enabled = match flag {
                'h' => self.hide_special,
                'H' => carried && self.hide_value,
                'T' => peer.is_some(),
                'r' if command == "readonly" => false,
                'x' if command == "export" => false,
                _ => self.has_attribute(flag),
            };
            if !enabled {
                continue;
            }
            if out.last() == Some(&b' ') {
                out.push(b'-');
            }
            out.push(flag as u8);
            let amount = match (flag, self.number, self.justification) {
                ('i', Numeric::Integer(base), _) if base != 10 || show_base => Some(base as usize),
                ('L' | 'R' | 'Z', _, Some(j)) => Some(j.width),
                ('E', Numeric::Scientific(digits), _) | ('F', Numeric::Fixed(digits), _)
                    if carried =>
                {
                    Some(digits)
                }
                _ => None,
            };
            if let Some(n) = amount {
                out.extend(format!("{n} ").bytes());
            }
        }
        if out.last() != Some(&b' ') {
            out.push(b' ');
        }
        if let (Some(other), Some((peer_name, sep))) = (peer, &self.tied_to) {
            let (scalar, array_name, array) = if matches!(self.data, Data::Array(_)) {
                (peer_name.as_str(), name, self)
            } else {
                (name, peer_name.as_str(), other)
            };
            out.extend(scalar.bytes());
            out.push(b' ');
            out.extend(array.assignment_text(array_name, one_per_line, carried));
            if *sep != b':' {
                out.push(b' ');
                out.extend(declaration_word(if *sep == 0 {
                    &[]
                } else {
                    std::slice::from_ref(sep)
                }));
            }
        } else if carried
            && !self.unset
            && matches!(self.number, Numeric::Fixed(_) | Numeric::Scientific(_))
            && let Some(value) = self.numeric_value.map(arithmetic::Number::float)
            && value.is_finite()
        {
            out.extend(format!("{name}={value:?}").bytes());
        } else {
            out.extend(self.assignment_text(name, one_per_line, carried));
        }
        out
    }
    fn shows_integer_base(&self, name: &str, base: u32) -> bool {
        base != 10 || !self.hide_special && special_type(name).is_some_and(SpecialType::numeric)
    }
    /// How a value is laid out, as `${(t)x}` and `$parameters` name it.
    pub fn push_layout(&self, text: &mut String) {
        if let Some(j) = &self.justification {
            if j.left {
                text.push_str("-left");
            }
            if j.zero {
                text.push_str("-right_zeros");
            } else if !j.left {
                text.push_str("-right_blanks");
            }
        }
        if let Some(upper) = self.case {
            text.push_str(if upper { "-upper" } else { "-lower" });
        }
    }
    /// `shown`: the parameter was asked for by its name, so a hidden value shows too.
    pub fn assignment_text(&self, name: &str, one_per_line: bool, shown: bool) -> Vec<u8> {
        let mut out = name.as_bytes().to_vec();
        if self.unset || self.hide_value && !shown {
            return out;
        }
        out.push(b'=');
        if matches!(self.number, Numeric::Integer(_))
            && let Some(n) = self.numeric_value
        {
            out.extend(n.integer().to_string().bytes());
            return out;
        }
        let word = declaration_word;
        let items = match &self.data {
            Data::Scalar(v) => {
                out.extend(word(v));
                return out;
            }
            Data::Array(v) => v.iter().map(|v| word(v)).collect::<Vec<_>>(),
            Data::Association(map) => map
                .sorted_iter()
                .map(|(k, v)| [&b"["[..], &word(k), b"]=", &word(v)].concat())
                .collect(),
        };
        out.push(b'(');
        if items.is_empty() && !one_per_line {
            out.extend(match self.data {
                Data::Array(_) => &b"  "[..],
                _ => b" ",
            });
        }
        for item in &items {
            out.extend(if one_per_line { &b"\n  "[..] } else { b" " });
            out.extend(item);
        }
        if !items.is_empty() {
            out.push(if one_per_line { b'\n' } else { b' ' });
        }
        out.push(b')');
        out
    }
}

#[test]
fn saved_parameters_and_indexed_reads_hold_the_original_binding() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.evaluate(b"items=(one two); set -- a b", "test", &fds)
        .unwrap();
    let saved = sh.snapshot("items");
    let original = saved.parameter.as_ref().unwrap().clone();
    let args = sh.positional.clone();
    assert!(Arc::ptr_eq(
        &original,
        sh.variables.shared("items").unwrap()
    ));
    let view = sh.get_value("items").unwrap();
    assert!(std::ptr::eq(view.data(), &original.data));
    sh.evaluate(b"items[1]=changed; 1=other", "test", &fds)
        .unwrap();
    assert_eq!(args[0], b"a");
    assert_eq!(sh.positional[0], b"other");
    assert_ne!(sh.get("items").as_ref(), Some(view.data()));
    sh.restore_one("items", saved);
    assert!(Arc::ptr_eq(
        &original,
        sh.variables.shared("items").unwrap()
    ));
}

#[test]
fn a_restored_random_export_survives_redeclaration() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.evaluate(
        b"RANDOM=417; export RANDOM; f() { local RANDOM; }; f; typeset -g RANDOM",
        "test",
        &fds,
    )
    .unwrap();
    // After this script zsh 5.9.3's printenv RANDOM gives 29421.
    assert_eq!(
        sh.environment.get("RANDOM"),
        Some(std::ffi::OsStr::new("29421"))
    );
}

#[test]
fn numeric_indices_read_before_evaluating_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = tests::eval_at(
        r#"v=2468
           print -r -- ${v[v=2]} $v
           a=(first second third)
           print -r -- ${#a} ${a[2,-1]} ${a[-1]}
           v='a猫bc'
           print -r -- ${#v} ${v[2,3]} ${v[-2]} ${v[0]:-missing}
           setopt ksharrays
           print -r -- ${a[0]} ${a[1,2]}"#,
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "2\n3 second third third\n4 猫b b missing\nfirst second third\n"
    );
}

#[cfg(test)]
#[path = "tests/e01_warn_posix.rs"]
mod e01_warn_posix;

#[cfg(test)]
#[path = "tests/e03posix.rs"]
mod e03posix;
#[cfg(test)]
mod fresh_shell {
    use super::*;

    fn run(script: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let state = runtime_from_environment("zsh", dir.path().into(), &[], Default::default());
        for key in ["HOME", "LOGNAME", "USERNAME", "signals", "FUNCNEST"] {
            assert!(state.environment.get(key).is_none(), "{key}");
        }
        let (status, out, err) = crate::tests::eval_in(script, state);
        assert_eq!((status.last, err.as_str()), (0, ""), "{script}");
        out
    }

    #[test]
    fn repeated_arithmetic_reads_and_stores_a_default() {
        for (script, want) in [
            (
                "for i in 1 2 3; do (( x = LISTMAX + i )); done; print $x",
                "103\n",
            ),
            (
                "for i in 1 2 3; do (( LISTMAX += 1 )); done; print $LISTMAX ${(t)LISTMAX}",
                "103 integer\n",
            ),
            (
                "for i in 1 2 3; do (( LISTMAX = 2.5 )); done; print $LISTMAX",
                "2\n",
            ),
        ] {
            assert_eq!(run(script), want, "{script}");
        }
    }

    #[test]
    fn a_default_is_among_the_names_of_the_shell() {
        let out = run(
            "print ${(k)parameters[(I)(LISTMAX|signals|NULLCMD)]}; unset -m 'LIST*'; print ${+LISTMAX}${parameters[LISTMAX]}",
        );
        let mut names: Vec<_> = out.lines().next().unwrap().split(' ').collect();
        names.sort_unstable();
        assert_eq!(names, ["LISTMAX", "NULLCMD", "signals"]);
        assert_eq!(out.lines().nth(1), Some("0"));
    }

    #[test]
    fn inherited_values_and_lazy_account_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let state = runtime_from_environment("zsh", dir.path().into(), &[], Default::default());
        assert_eq!(
            state.environment.get("OLDPWD"),
            state.environment.get("PWD")
        );
        for key in [
            "HOME",
            "LOGNAME",
            "USERNAME",
            "signals",
            "FUNCNEST",
            "KEYTIMEOUT",
            "TTY",
        ] {
            assert!(!state.variables.contains_key(key), "{key}");
        }
        let (_, out, err) = crate::tests::eval_in(
            "print -r -- $USERNAME; print -r -- $LOGNAME; print -r -- $HOME; print -r -- $TMPPREFIX; print -r -- $VENDOR",
            state,
        );
        assert!(err.is_empty());
        let mut values = out.lines();
        let user = platform::id_name(platform::identity("UID"), false).unwrap_or_default();
        assert_eq!(values.next(), Some(user.as_str()));
        assert_eq!(values.next(), Some(user.as_str()));
        let home = platform::user_home(user.as_bytes()).unwrap_or_default();
        assert_eq!(values.next().unwrap().as_bytes(), home);
        #[cfg(windows)]
        let temp = env::temp_dir();
        #[cfg(unix)]
        let temp = PathBuf::from(std::path::MAIN_SEPARATOR_STR).join("tmp");
        assert_eq!(
            values.next().unwrap().as_bytes(),
            temp.join("zsh").as_os_str().as_encoded_bytes()
        );
        assert_eq!(
            values.next(),
            Some(if cfg!(target_os = "linux") {
                "pc"
            } else {
                env::consts::ARCH
            })
        );

        let mut env = platform::Environment::default();
        for (name, value) in [
            ("HOME", "home"),
            ("USERNAME", "user"),
            ("LOGNAME", "log"),
            ("OLDPWD", "old"),
            ("LISTMAX", "19"),
        ] {
            env.set(name, value.as_ref());
        }
        let state = runtime_from_environment("zsh", dir.path().into(), &[], env);
        let (_, out, err) = crate::tests::eval_in(
            "print $HOME $USERNAME $LOGNAME $OLDPWD $LISTMAX ${(t)LISTMAX}",
            state,
        );
        assert_eq!(
            (out.as_str(), err.as_str()),
            ("home user log old 19 integer-export\n", "")
        );
    }

    #[test]
    fn values_and_types() {
        let mut script = String::new();
        let mut expected = String::new();
        for (kind, entries) in [
            (
                "integer-special",
                &[
                    ("FUNCNEST", "500"),
                    ("TRY_BLOCK_ERROR", "-1"),
                    ("TRY_BLOCK_INTERRUPT", "-1"),
                    ("OPTIND", "1"),
                ][..],
            ),
            (
                "integer",
                &[
                    ("KEYTIMEOUT", "40"),
                    ("LISTMAX", "100"),
                    ("MAILCHECK", "60"),
                ],
            ),
            ("integer-readonly-special", &[("HISTCMD", "0")]),
            (
                "scalar-special",
                &[
                    ("HISTCHARS", "!^#"),
                    ("NULLCMD", "cat"),
                    ("histchars", "!^#"),
                    ("KEYBOARD_HACK", ""),
                    ("OPTARG", ""),
                    ("READNULLCMD", "more"),
                    ("PROMPT3", "?# "),
                    ("PS3", "?# "),
                    ("PROMPT4", "+%N:%i> "),
                    ("PS4", "+%N:%i> "),
                    ("PROMPT", ""),
                    ("PROMPT2", ""),
                    ("PS1", ""),
                    ("PS2", ""),
                    ("prompt", ""),
                    ("SPROMPT", "zsh: correct '%R' to '%r' [nyae]? "),
                    ("WORDCHARS", "*?_-.[]~=/&;!#$%^(){}<>"),
                ],
            ),
            (
                "scalar",
                &[("TIMEFMT", "%J  %U user %S system %P cpu %*E total")],
            ),
        ] {
            for &(name, value) in entries {
                script.push_str(&format!(
                    "print -r -- \"{name} ${{+{name}}} ${{(t){name}}} [${{{name}}}]\"\n"
                ));
                expected.push_str(&format!("{name} 1 {kind} [{value}]\n"));
            }
        }
        assert_eq!(run(&script), expected);
        assert_eq!(
            run("print ${(t)HOME} ${(t)pipestatus} ${(t)argv} ${(t)0} ${(t)IFS} ${(t)OLDPWD}"),
            "scalar-export-special array-special array-special scalar-special scalar-special scalar-export\n"
        );
        assert_eq!(
            run("print ${+TTY} ${+TTYIDLE} ${+VENDOR} ${+TMPPREFIX} ${+USERNAME} ${+LOGNAME}"),
            "1 1 1 1 1 1\n"
        );
    }

    #[test]
    fn parameter_types_agree_with_the_parameters_table() {
        for (name, kind) in [
            ("HISTCMD", "integer-readonly-special"),
            ("HISTSIZE", "integer-special"),
            ("FUNCNEST", "integer-special"),
            ("TRY_BLOCK_ERROR", "integer-special"),
            ("HISTCHARS", "scalar-special"),
            ("NULLCMD", "scalar-special"),
            ("TTY", "scalar"),
            ("signals", "array"),
            ("aliases", "association-hide-hideval-special"),
        ] {
            assert_eq!(
                run(&format!("print $parameters[{name}] ${{(t){name}}}")),
                format!("{kind} {kind}\n"),
                "{name}"
            );
        }
        assert_eq!(
            run("f() { local FUNCNEST; print $FUNCNEST; }; f; print $FUNCNEST"),
            "0\n500\n"
        );
    }

    #[test]
    fn parameter_entry_does_not_read_unrelated_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let state = runtime_from_environment("zsh", dir.path().into(), &[], Default::default());
        let fpath = state.variables.fpath().unwrap().clone();
        let (_, out, err) = crate::tests::eval_in(
            "print $parameters[LISTMAX]; print $parameters[no_such_binding]",
            state,
        );
        assert_eq!((out.as_str(), err.as_str()), ("integer\n\n", ""));
        assert!(!fpath.searched());
    }

    #[test]
    fn defaults_follow_scope_and_unset() {
        assert_eq!(
            run(
                r#"f() { local KEYTIMEOUT=9 FUNCNEST=7 histchars=abc; print $KEYTIMEOUT $FUNCNEST $HISTCHARS }
            f
            print $KEYTIMEOUT $FUNCNEST $HISTCHARS
            KEYTIMEOUT=2+3; print $KEYTIMEOUT
            unset KEYTIMEOUT FUNCNEST TIMEFMT OPTARG
            print ${+KEYTIMEOUT} ${+FUNCNEST} ${+TIMEFMT} ${+OPTARG}
            KEYTIMEOUT=abc; print ${(t)KEYTIMEOUT} $KEYTIMEOUT"#
            ),
            "9 7 abc\n40 500 !^#\n5\n0 0 0 0\nscalar abc\n"
        );
        // A default is listed until it is unset.
        let listed = |script: &str| run(script).lines().any(|line| line == "integer LISTMAX");
        assert!(listed("typeset +"));
        assert!(!listed("unset LISTMAX; typeset +"));
        assert_eq!(
            run(
                "unset LISTMAX; print \"[${(k)parameters[(I)LISTMAX]}] ${(t)USERNAME} ${(t)LOGNAME}\""
            ),
            "[] scalar-special scalar-export\n"
        );
        for mode in ["sh", "ksh"] {
            assert_eq!(
                run(&format!(
                    "emulate {mode}; print $NULLCMD $LISTMAX $FUNCNEST; print ${{+signals}} \"[${{(k)parameters[(I)LISTMAX]}}]\""
                )),
                "cat 100 500\n1 [LISTMAX]\n"
            );
            let dir = tempfile::tempdir().unwrap();
            let mut state =
                runtime_from_environment("zsh", dir.path().into(), &[], Default::default());
            state.startup_path_ties = false;
            state.emulation = mode;
            let (_, out, err) =
                crate::tests::eval_in("print ${+NULLCMD} ${+LISTMAX} ${+FUNCNEST}", state);
            assert_eq!((out.as_str(), err.as_str()), ("0 0 0\n", ""));
        }
    }

    #[test]
    fn terminal_parameters_agree() {
        let out = run(r#"print -r -- "[$TTY]" "$TTYIDLE""#);
        let (name, idle) = out.trim_end().rsplit_once(' ').unwrap();
        let idle = idle.parse::<i64>().unwrap();
        if name == "[]" {
            assert_eq!(idle, -1);
        } else {
            assert!(idle >= 0);
        }
    }

    #[test]
    fn signal_array_and_listing_agree() {
        assert_eq!(
            run(
                "f() { local -a signals=(one two); print $signals }; f; print $signals[1]; signals=(custom); print $signals"
            ),
            "one two\nEXIT\ncustom\n"
        );
        let out = run(
            "print ${+signals} ${(t)signals} $#signals $signals; typeset -a; unset signals; print ${+signals}; typeset +a",
        );
        let (first, rest) = out.split_once('\n').unwrap();
        let names = first.strip_prefix("1 array 65 ").unwrap();
        assert!(names.starts_with("EXIT HUP INT QUIT "));
        assert!(names.contains("SYS RTMIN RTMIN+1 "));
        assert!(names.ends_with("RTMAX-1 RTMAX ZERR DEBUG"));
        let (before, after) = rest.split_once("\n0\n").unwrap();
        assert!(
            before
                .lines()
                .any(|line| line == format!("signals=( {names} )"))
        );
        assert!(!after.lines().any(|line| line == "signals"));
    }
}
