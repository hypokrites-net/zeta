// zmodload follows the feature and dependency model of Src/module.c.
// Copyright (c) 1996-1997 Zoltan Hidvegi. See THIRD-PARTY-NOTICES.md.
use super::*;
use std::{collections::BTreeSet, sync::LazyLock};

// Sorted by module name for binary search and zmodload listings. The last
// field is whether zsh registers the features for autoloading, as its
// `zmodload -ab` and the like list them in a new shell. The features of every
// other module exist only once zmodload has loaded it. Keep feature order for
// zmodload -lF.
pub(super) const CATALOG: &[(&str, &[&str], bool)] = &[
    (
        "zsh/attr",
        &["b:zgetattr", "b:zsetattr", "b:zdelattr", "b:zlistattr"],
        false,
    ),
    #[cfg(any(windows, target_os = "linux"))]
    ("zsh/cap", &["b:cap", "b:getcap", "b:setcap"], false),
    ("zsh/clone", &["b:clone"], false),
    ("zsh/compctl", &["b:compcall", "b:compctl"], true),
    (
        "zsh/complete",
        &[
            "b:compadd",
            "b:compset",
            "c:after",
            "c:between",
            "c:prefix",
            "c:suffix",
        ],
        true,
    ),
    ("zsh/complist", &[], true),
    (
        "zsh/computil",
        &[
            "b:comparguments",
            "b:compdescribe",
            "b:compfiles",
            "b:compgroups",
            "b:compquote",
            "b:comptags",
            "b:comptry",
            "b:compvalues",
        ],
        true,
    ),
    (
        "zsh/curses",
        &[
            "b:zcurses",
            "p:zcurses_colors",
            "p:zcurses_attrs",
            "p:zcurses_keycodes",
            "p:zcurses_windows",
            "p:ZCURSES_COLORS",
            "p:ZCURSES_COLOR_PAIRS",
        ],
        false,
    ),
    (
        "zsh/datetime",
        &[
            "b:strftime",
            "p:EPOCHSECONDS",
            "p:EPOCHREALTIME",
            "p:epochtime",
        ],
        false,
    ),
    (
        "zsh/db/gdbm",
        &["b:ztie", "b:zuntie", "b:zgdbmpath", "p:zgdbm_tied"],
        false,
    ),
    ("zsh/debug", &["b:hashinfo", "b:mem", "b:patdebug"], false),
    ("zsh/deltochar", &[], false),
    (
        "zsh/example",
        &[
            "b:example",
            "C:ex",
            "c:len",
            "f:length",
            "f:sum",
            "p:exarr",
            "p:exint",
            "p:exstr",
        ],
        false,
    ),
    (files::NAME, files::FEATURES, false),
    ("zsh/hlgroup", &["p:.zle.esc", "p:.zle.sgr"], false),
    ("zsh/langinfo", &["p:langinfo"], false),
    ("zsh/main", &[], false),
    ("zsh/mapfile", &["p:mapfile"], false),
    (
        "zsh/mathfunc",
        &[
            "f:abs",
            "f:acos",
            "f:acosh",
            "f:asin",
            "f:asinh",
            "f:atan",
            "f:atanh",
            "f:cbrt",
            "f:ceil",
            "f:copysign",
            "f:cos",
            "f:cosh",
            "f:erf",
            "f:erfc",
            "f:exp",
            "f:expm1",
            "f:fabs",
            "f:float",
            "f:floor",
            "f:fmod",
            "f:gamma",
            "f:hypot",
            "f:ilogb",
            "f:int",
            "f:isinf",
            "f:isnan",
            "f:j0",
            "f:j1",
            "f:jn",
            "f:ldexp",
            "f:lgamma",
            "f:log",
            "f:log10",
            "f:log1p",
            "f:log2",
            "f:logb",
            "f:nextafter",
            "f:rand48",
            "f:rint",
            "f:scalb",
            "f:signgam",
            "f:sin",
            "f:sinh",
            "f:sqrt",
            "f:tan",
            "f:tanh",
            "f:y0",
            "f:y1",
            "f:yn",
        ],
        false,
    ),
    ("zsh/nearcolor", &[], false),
    ("zsh/net/socket", &["b:zsocket"], false),
    ("zsh/net/tcp", &["b:ztcp"], false),
    ("zsh/param/private", &["b:private"], true),
    (
        "zsh/parameter",
        &[
            "p:aliases",
            "p:builtins",
            "p:commands",
            "p:dirstack",
            "p:dis_aliases",
            "p:dis_builtins",
            "p:dis_functions",
            "p:dis_functions_source",
            "p:dis_galiases",
            "p:dis_patchars",
            "p:dis_reswords",
            "p:dis_saliases",
            "p:funcfiletrace",
            "p:funcsourcetrace",
            "p:funcstack",
            "p:functions",
            "p:functions_source",
            "p:functrace",
            "p:galiases",
            "p:history",
            "p:historywords",
            "p:jobdirs",
            "p:jobstates",
            "p:jobtexts",
            "p:modules",
            "p:nameddirs",
            "p:options",
            "p:parameters",
            "p:patchars",
            "p:reswords",
            "p:saliases",
            "p:userdirs",
            "p:usergroups",
        ],
        true,
    ),
    (
        "zsh/pcre",
        &[
            "b:pcre_compile",
            "b:pcre_match",
            "b:pcre_study",
            "C:pcre-match",
        ],
        false,
    ),
    ("zsh/regex", &["C:regex-match"], false),
    #[cfg(any(windows, target_os = "linux"))]
    ("zsh/rlimits", &["b:limit", "b:ulimit", "b:unlimit"], true),
    ("zsh/sched", &["b:sched", "p:zsh_scheduled_events"], true),
    (sleep::NAME, sleep::FEATURES, false),
    (stat::NAME, stat::FEATURES, false),
    (
        "zsh/system",
        &[
            "b:syserror",
            "b:sysread",
            "b:syswrite",
            "b:sysopen",
            "b:sysseek",
            "b:zsystem",
            "f:systell",
            "p:errnos",
            "p:sysparams",
        ],
        false,
    ),
    ("zsh/termcap", &["b:echotc", "p:termcap"], true),
    ("zsh/terminfo", &["b:echoti", "p:terminfo"], true),
    ("zsh/watch", &["b:log", "p:WATCH", "p:watch"], true),
    ("zsh/zftp", &["b:zftp"], false),
    ("zsh/zle", &["b:bindkey", "b:vared", "b:zle"], true),
    ("zsh/zleparameter", &["p:keymaps", "p:widgets"], true),
    ("zsh/zprof", &["b:zprof"], false),
    ("zsh/zpty", &["b:zpty"], false),
    ("zsh/zselect", &["b:zselect"], false),
    (
        "zsh/zutil",
        &["b:zformat", "b:zparseopts", "b:zregexparse", "b:zstyle"],
        true,
    ),
];

const FEATURE_COUNT: usize = {
    let mut count = 0;
    let mut i = 0;
    while i < CATALOG.len() {
        count += CATALOG[i].1.len();
        i += 1;
    }
    count
};

#[derive(Clone, Copy, PartialEq)]
struct FeatureSet([u64; FEATURE_COUNT.div_ceil(64)]);

impl FeatureSet {
    const EMPTY: Self = Self([0; FEATURE_COUNT.div_ceil(64)]);
    fn has(&self, id: usize) -> bool {
        self.0[id / 64] & (1 << (id % 64)) != 0
    }
    const fn set(&mut self, id: usize, on: bool) {
        let bit = 1 << (id % 64);
        if on {
            self.0[id / 64] |= bit;
        } else {
            self.0[id / 64] &= !bit;
        }
    }
}

struct Index {
    // Feature ids follow catalog order. Search a separate sorted index by
    // (kind, name) so lookup never constructs a "kind:name" string.
    by_name: [(&'static str, usize, usize); FEATURE_COUNT],
    offsets: [usize; CATALOG.len() + 1],
    defaults: FeatureSet,
}

const fn before(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

static INDEX: Index = {
    assert!(CATALOG.len() <= 64);
    let mut index = Index {
        by_name: [("", 0, 0); FEATURE_COUNT],
        offsets: [0; CATALOG.len() + 1],
        defaults: FeatureSet::EMPTY,
    };
    let mut module = 0;
    let mut id = 0;
    while module < CATALOG.len() {
        let (name, list, auto) = CATALOG[module];
        assert!(module == 0 || before(CATALOG[module - 1].0, name));
        index.offsets[module] = id;
        let mut i = 0;
        while i < list.len() {
            let spec = list[i];
            assert!(spec.as_bytes()[0].is_ascii() && spec.as_bytes()[1] == b':');
            let mut pos = id;
            while pos > 0 && before(spec, index.by_name[pos - 1].0) {
                index.by_name[pos] = index.by_name[pos - 1];
                pos -= 1;
            }
            assert!(pos == 0 || before(index.by_name[pos - 1].0, spec));
            index.by_name[pos] = (spec, module, id);
            index.defaults.set(id, auto);
            i += 1;
            id += 1;
        }
        module += 1;
    }
    index.offsets[module] = id;
    index
};

pub(super) const fn builtin_feature(spec: &str) -> (usize, usize) {
    let mut module = 0;
    let mut offset = 0;
    while module < CATALOG.len() {
        let list = CATALOG[module].1;
        let mut i = 0;
        while i < list.len() {
            if !before(spec, list[i]) && !before(list[i], spec) {
                return (module, offset + i);
            }
            i += 1;
        }
        offset += list.len();
        module += 1;
    }
    panic!("unknown module builtin")
}

/// A zsh/parameter special: a view of one of the shell's own tables.
#[derive(Clone, Copy)]
pub(super) struct TableParameter {
    /// An array. The others are associations.
    pub array: bool,
    pub readonly: bool,
}

pub(super) fn table_parameter(name: &str) -> Option<TableParameter> {
    let (module, _) = feature('p', name)?;
    if CATALOG[module].0 != "zsh/parameter" {
        return None;
    }
    Some(TableParameter {
        array: matches!(
            name,
            "dirstack"
                | "dis_patchars"
                | "dis_reswords"
                | "funcfiletrace"
                | "funcsourcetrace"
                | "funcstack"
                | "functrace"
                | "historywords"
                | "patchars"
                | "reswords"
        ),
        readonly: !matches!(
            name,
            "aliases"
                | "commands"
                | "dirstack"
                | "dis_aliases"
                | "dis_functions"
                | "dis_galiases"
                | "dis_saliases"
                | "functions"
                | "galiases"
                | "nameddirs"
                | "options"
                | "saliases"
        ),
    })
}

/// The lengths, below 64, of the parameter names of the modules by their first
/// byte. Almost every name of a script is refused by them.
static PARAMETER_LENGTHS: [u64; 256] = {
    let mut lengths = [0; 256];
    let mut i = 0;
    while i < FEATURE_COUNT {
        let spec = INDEX.by_name[i].0.as_bytes();
        if spec[0] == b'p' {
            assert!(spec.len() > 2 && spec.len() - 2 < 64);
            lengths[spec[2] as usize] |= 1 << (spec.len() - 2);
        }
        i += 1;
    }
    lengths
};

fn feature(kind: char, name: &str) -> Option<(usize, usize)> {
    if kind == 'p'
        && name.as_bytes().first().is_none_or(|&first| {
            name.len() >= 64 || PARAMETER_LENGTHS[first as usize] & 1 << name.len() == 0
        })
    {
        return None;
    }
    let pos = INDEX
        .by_name
        .binary_search_by(|&(spec, _, _)| {
            (spec.as_bytes()[0] as char, &spec[2..]).cmp(&(kind, name))
        })
        .ok()?;
    let (_, module, id) = INDEX.by_name[pos];
    Some((module, id))
}

/// Whether a module gives a parameter of this name a meaning.
pub(super) fn has_parameter(name: &str) -> bool {
    feature('p', name).is_some()
}

pub(crate) fn module_id(name: &str) -> Option<usize> {
    CATALOG.binary_search_by_key(&name, |m| m.0).ok()
}

/// Linked modules and their direct dependencies for the suite driver.
#[cfg(feature = "pty-driver")]
pub fn module_catalog() -> impl Iterator<Item = (&'static str, &'static [&'static str], bool)> {
    CATALOG
        .iter()
        .map(|&(name, _, auto)| (name, dependencies(name), auto))
}

/// Read max_colors from a compiled terminal entry using the shell's decoder.
#[cfg(feature = "pty-driver")]
pub fn terminfo_colors(data: &[u8]) -> Option<u32> {
    terminfo::colors(data)
}

fn features(name: &str) -> Option<impl Iterator<Item = &'static str> + Clone> {
    Some(CATALOG[module_id(name)?].1.iter().copied())
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Loaded(u64);

impl Loaded {
    fn has(self, module: usize) -> bool {
        self.0 & (1 << module) != 0
    }
    pub(super) fn contains_key(self, name: &str) -> bool {
        module_id(name).is_some_and(|m| self.has(m))
    }
    fn keys(self) -> impl Iterator<Item = &'static str> {
        CATALOG
            .iter()
            .enumerate()
            .filter_map(move |(m, entry)| self.has(m).then_some(entry.0))
    }
}

const fn dependencies(name: &str) -> &'static [&'static str] {
    match name.as_bytes() {
        b"zsh/zftp" => &["zsh/net/tcp"],
        b"zsh/compctl" | b"zsh/complist" | b"zsh/computil" => &["zsh/complete", "zsh/zle"],
        b"zsh/complete" | b"zsh/zleparameter" | b"zsh/deltochar" => &["zsh/zle"],
        _ => &[],
    }
}

/// The dependencies zsh knows before a module is loaded. `zmodload -d` lists
/// and changes them.
static DEPENDENCIES: LazyLock<Arc<BTreeMap<String, BTreeSet<String>>>> = LazyLock::new(|| {
    let known = CATALOG
        .iter()
        // zsh learns this one from the module file.
        .filter(|entry| entry.0 != "zsh/deltochar" && !dependencies(entry.0).is_empty())
        .map(|entry| {
            let list = dependencies(entry.0).iter().map(|d| d.to_string());
            (entry.0.to_owned(), list.collect())
        });
    Arc::new(known.collect())
});

/// An autoload whose module zeta lacks, or whose module lacks the feature.
/// Loading the module, or failing to, shows which.
#[derive(Clone)]
struct Stub {
    module: String,
    whole: bool,
}

/// What an autoload has to say once a descriptor or a status is at hand.
#[derive(Clone, Default)]
struct Pending {
    notices: Vec<String>,
    failure: Option<Failure>,
}

#[derive(Clone)]
pub(super) enum Failure {
    /// zsh's zerr: the current list stops.
    Abort(String),
    /// The command fails with status 1.
    Status,
}

fn kind_label(kind: char) -> Option<&'static str> {
    Some(match kind {
        'b' => "builtin",
        'c' | 'C' => "condition",
        'f' => "math function",
        'p' => "parameter",
        _ => return None,
    })
}

#[derive(Clone)]
pub(super) struct Modules {
    curses: Arc<curses::Screen>,
    last_errno: i32,
    rand48_seed: Option<u64>,
    pub(super) procsubst_pid: u32,
    // Descriptor -> (owner process, shared mode).
    pub(super) locks: Arc<BTreeMap<i32, (u32, bool)>>,
    sockets: Arc<BTreeMap<i32, net::Entry>>,
    ftp: Arc<ftp::Sessions>,
    pub(super) pcre: Option<Arc<platform::pcre::Code>>,
    pub(super) loaded: Loaded,
    enabled: FeatureSet,
    // Registered for autoloading, whether or not the module is loaded.
    autoload: FeatureSet,
    // Registered, and the next use still loads it. Enabling the feature uses
    // the stub up; unloading the module puts it back.
    stubs: FeatureSet,
    // The first use enables every feature (zmodload -ab, not -aF).
    whole: FeatureSet,
    // zsh/parameter specials that `unset` hid until the next assignment, and
    // those `typeset -r`, `typeset -U`, or `typeset +H` marked.
    unset: FeatureSet,
    frozen: FeatureSet,
    unique: FeatureSet,
    visible_values: FeatureSet,
    dependencies: Arc<BTreeMap<String, BTreeSet<String>>>,
    aliases: Arc<BTreeMap<String, String>>,
    // User registrations with no catalog entry or a different owner.
    extra: Option<Arc<BTreeMap<String, Stub>>>,
    pending: Option<Box<Pending>>,
}

/// What a shell in another process needs to have the same modules: a builtin
/// the parent loaded, or an autoload it dropped, is the same in `(...) &`.
#[derive(Clone, PartialEq)]
pub(super) struct Snapshot {
    loaded: Loaded,
    sets: [FeatureSet; 8],
}

impl Snapshot {
    /// Parent and worker run the same executable, so the ids agree.
    pub(super) fn encode(&self) -> Vec<u8> {
        std::iter::once(self.loaded.0)
            .chain(self.sets.iter().flat_map(|set| set.0))
            .flat_map(u64::to_le_bytes)
            .collect()
    }

    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut words = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| u64::from_le_bytes(*b));
        let loaded = Loaded(words.next()?);
        let mut sets = [FeatureSet::EMPTY; 8];
        for word in sets.iter_mut().flat_map(|set| &mut set.0) {
            *word = words.next()?;
        }
        Some(Self { loaded, sets })
    }
}

impl Default for Modules {
    fn default() -> Self {
        Self {
            pcre: None,
            loaded: Loaded(1 << module_id("zsh/main").unwrap()),
            enabled: FeatureSet::EMPTY,
            unset: FeatureSet::EMPTY,
            frozen: FeatureSet::EMPTY,
            unique: FeatureSet::EMPTY,
            visible_values: FeatureSet::EMPTY,
            dependencies: DEPENDENCIES.clone(),
            autoload: INDEX.defaults,
            stubs: INDEX.defaults,
            whole: FeatureSet::EMPTY,
            aliases: Arc::default(),
            extra: None,
            pending: None,
            curses: Arc::default(),
            last_errno: 0,
            rand48_seed: None,
            procsubst_pid: 0,
            locks: Arc::default(),
            sockets: Arc::default(),
            ftp: Arc::default(),
        }
    }
}
impl Modules {
    /// Whether zcurses has the console give single keys.
    #[cfg(windows)]
    pub(super) fn holds_console(&self) -> bool {
        self.curses.holds_console()
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot {
            loaded: self.loaded,
            sets: [
                self.enabled,
                self.autoload,
                self.stubs,
                self.whole,
                self.unset,
                self.frozen,
                self.unique,
                self.visible_values,
            ],
        }
    }

    pub(super) fn restore(&mut self, snapshot: Snapshot) {
        self.loaded = snapshot.loaded;
        [
            self.enabled,
            self.autoload,
            self.stubs,
            self.whole,
            self.unset,
            self.frozen,
            self.unique,
            self.visible_values,
        ] = snapshot.sets;
    }

    fn load(&mut self, name: &str, all: bool) -> bool {
        let Some(module) = module_id(name) else {
            return false;
        };
        // Resolve the graph before changing any loaded features.
        let mut pending = vec![(name, false)];
        let mut visiting = BTreeSet::new();
        let mut ordered = Vec::new();
        let mut done = BTreeSet::new();
        while let Some((m, exit)) = pending.pop() {
            if exit {
                visiting.remove(m);
                done.insert(m);
                ordered.push(module_id(m).unwrap());
            } else if !done.contains(m) {
                if self::features(m).is_none() || !visiting.insert(m) {
                    return false;
                }
                pending.push((m, true));
                pending.extend(self.needs(m).map(|d| (d, false)));
            }
        }
        for m in ordered {
            if m != module && !self.loaded.has(m) {
                self.activate(m, true);
            }
        }
        self.activate(module, all);
        true
    }

    fn needs<'n>(&'n self, name: &str) -> impl Iterator<Item = &'n str> {
        let own = if name == "zsh/deltochar" {
            dependencies(name)
        } else {
            &[]
        };
        let known = self.dependencies.get(name).into_iter().flatten();
        own.iter().copied().chain(known.map(|d| self.canonical(d)))
    }

    fn activate(&mut self, module: usize, all: bool) {
        let ids = INDEX.offsets[module]..INDEX.offsets[module + 1];
        if !self.loaded.has(module) {
            self.cancel_autoloads(module);
            self.loaded.0 |= 1 << module;
        }
        if all {
            for id in ids {
                self.enable(id);
            }
        }
    }

    fn enable(&mut self, id: usize) {
        self.enabled.set(id, true);
        self.stubs.set(id, false);
    }

    /// Drop the registrations this module cannot meet, now that it is loading.
    fn cancel_autoloads(&mut self, module: usize) -> Vec<String> {
        let Some(extra) = &self.extra else {
            return Vec::new();
        };
        let name = CATALOG[module].0;
        let gone: Vec<_> = extra
            .iter()
            .filter(|(spec, stub)| {
                self.canonical(&stub.module) == name && !CATALOG[module].1.contains(&spec.as_str())
            })
            .map(|(spec, _)| spec.clone())
            .collect();
        for spec in &gone {
            self.remove_extra(spec);
            self.notice(format!(
                "module `{name}' has no such feature: `{spec}': autoload cancelled"
            ));
        }
        gone
    }

    fn remove_extra(&mut self, spec: &str) -> bool {
        let Some(extra) = self.extra.as_mut().filter(|e| e.contains_key(spec)) else {
            return false;
        };
        Arc::make_mut(extra).remove(spec);
        if extra.is_empty() {
            self.extra = None;
        }
        true
    }

    fn notice(&mut self, text: String) {
        self.pending
            .get_or_insert_with(Box::default)
            .notices
            .push(text);
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    fn take_notices(&mut self) -> Vec<String> {
        let Some(pending) = &mut self.pending else {
            return Vec::new();
        };
        let notices = std::mem::take(&mut pending.notices);
        if pending.failure.is_none() {
            self.pending = None;
        }
        notices
    }

    pub(super) fn take_failure(&mut self) -> Option<Failure> {
        let pending = self.pending.as_mut()?;
        let failure = pending.failure.take();
        if pending.notices.is_empty() {
            self.pending = None;
        }
        failure
    }

    /// The module an alias chain ends at. zmodload -A refuses a circle.
    fn canonical<'n>(&'n self, mut name: &'n str) -> &'n str {
        while let Some(next) = self.aliases.get(name) {
            name = next;
        }
        name
    }

    // Whether the feature is enabled, whether a use would load it, and
    // whether that registration is one of the user's extra ones.
    fn lookup(&self, kind: char, name: &str, known: Option<(usize, usize)>) -> (bool, bool, bool) {
        // The user's own table of highlight groups needs no module. zsh/hlgroup
        // reads it.
        if known.is_none() && kind == 'p' && name == ".zle.hlgroups" {
            return (true, false, false);
        }
        let (enabled, stub) = known.map_or((false, false), |(_, id)| {
            (
                self.enabled.has(id) && !self.unset.has(id),
                self.stubs.has(id),
            )
        });
        let extra = !enabled
            && self
                .extra
                .as_ref()
                .is_some_and(|extra| extra.contains_key(&format!("{kind}:{name}")));
        (enabled, stub || extra, extra)
    }

    pub fn available(&self, kind: char, name: &str) -> bool {
        let (enabled, stub, _) = self.lookup(kind, name, feature(kind, name));
        enabled || stub
    }

    pub fn resolve(&mut self, kind: char, name: &str) -> bool {
        self.resolve_feature(kind, name, feature(kind, name))
    }

    /// Load a feature's module for the shell itself, as zsh's ensurefeature
    /// does for `=~`. The other features of the module stay disabled.
    pub(super) fn require(&mut self, kind: char, name: &str) -> bool {
        let Some((module, id)) = feature(kind, name) else {
            return false;
        };
        if !self.enabled.has(id) && self.load(CATALOG[module].0, false) {
            self.enable(id);
        }
        self.enabled.has(id)
    }

    pub(super) fn resolve_feature(
        &mut self,
        kind: char,
        name: &str,
        known: Option<(usize, usize)>,
    ) -> bool {
        let (enabled, stub, extra) = self.lookup(kind, name, known);
        if enabled || !stub {
            return enabled;
        }
        let spec = format!("{kind}:{name}");
        let (module, whole) = if extra {
            let stub = &self.extra.as_ref().unwrap()[&spec];
            (self.canonical(&stub.module).to_owned(), stub.whole)
        } else {
            let (module, id) = known.unwrap();
            (CATALOG[module].0.to_owned(), self.whole.has(id))
        };
        let own = known.filter(|&(m, _)| CATALOG[m].0 == module);
        let found = if let Some(m) = module_id(&module)
            && own.is_none()
            && !whole
        {
            // A module asked for just a feature it lacks does not stay loaded.
            self.cancel_autoloads(m);
            true
        } else {
            self.load(&module, whole)
        };
        if found && let Some((_, id)) = own {
            self.enable(id);
            return true;
        }
        if !found {
            self.notice(format!("failed to load module: {module}"));
        }
        let failure = match kind {
            'c' | 'C' => return false,
            // zsh finds its stub again, and running that is a plain failure.
            'b' if !found => Failure::Status,
            _ => Failure::Abort(format!(
                "autoloading module {module} failed to define {}: {name}",
                kind_label(kind).unwrap()
            )),
        };
        if kind == 'f' {
            self.remove_extra(&spec);
        }
        self.pending.get_or_insert_with(Box::default).failure = Some(failure);
        false
    }

    pub fn builtin_state(&self, name: &str) -> Option<&'static str> {
        let (enabled, stub, _) = self.lookup('b', name, feature('b', name));
        if enabled {
            return Some("defined");
        }
        stub.then_some("undefined")
    }

    pub fn builtin_names(&self) -> impl Iterator<Item = &str> {
        INDEX
            .by_name
            .iter()
            .map(|entry| entry.0)
            .chain(
                self.extra
                    .iter()
                    .flat_map(|map| map.keys().map(String::as_str)),
            )
            .filter_map(|f| f.strip_prefix("b:"))
            .filter(|n| self.builtin_state(n).is_some())
    }

    /// The autoloads a use would still load, by feature, with their modules.
    fn registrations(&self) -> BTreeMap<&str, &str> {
        let mut stubs: BTreeMap<_, _> = INDEX
            .by_name
            .iter()
            .filter(|&&(_, _, id)| self.stubs.has(id))
            .map(|&(spec, module, _)| (spec, CATALOG[module].0))
            .collect();
        if let Some(extra) = &self.extra {
            stubs.extend(
                extra
                    .iter()
                    .map(|(spec, stub)| (spec.as_str(), stub.module.as_str())),
            );
        }
        stubs
    }

    /// Every feature registered for autoloading, by module, loaded or not.
    fn autoloads(&self) -> BTreeMap<&str, BTreeSet<&str>> {
        let mut modules: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for &(spec, module, id) in &INDEX.by_name {
            if self.autoload.has(id) {
                modules.entry(CATALOG[module].0).or_default().insert(spec);
            }
        }
        for (spec, stub) in self.extra.iter().flat_map(|extra| extra.iter()) {
            modules
                .entry(self.canonical(&stub.module))
                .or_default()
                .insert(spec);
        }
        modules
    }

    pub fn unload(&mut self, name: &str) -> bool {
        let Some(m) = module_id(name) else {
            return false;
        };
        // Like zsh, put the stubs back even when nothing was loaded.
        let was_loaded = self.loaded.has(m);
        self.loaded.0 &= !(1 << m);
        for id in INDEX.offsets[m]..INDEX.offsets[m + 1] {
            self.enabled.set(id, false);
            self.stubs.set(id, self.autoload.has(id));
            for marks in [
                &mut self.unset,
                &mut self.frozen,
                &mut self.unique,
                &mut self.visible_values,
            ] {
                marks.set(id, false);
            }
        }
        was_loaded
    }

    /// systell reads a descriptor, so arithmetic then needs the command's fds.
    pub(super) fn systell_enabled(&self) -> bool {
        const SYSTELL: usize = builtin_feature("f:systell").1;
        self.enabled.has(SYSTELL) || self.stubs.has(SYSTELL)
    }

    pub fn has_extra_autoloads(&self) -> bool {
        self.extra.is_some()
    }

    /// Register one autoload. `stub` is false when something else holds the
    /// name, so only unloading the module can put the stub in place.
    fn add_autoload(&mut self, kind: char, module: &str, name: &str, whole: bool, stub: bool) {
        let owner = module_id(self.canonical(module));
        self.remove_autoload(kind, name);
        if let Some((m, id)) = feature(kind, name)
            && owner == Some(m)
        {
            self.autoload.set(id, true);
            self.stubs.set(id, stub && !self.enabled.has(id));
            self.whole.set(id, whole);
        } else if stub {
            let module = module.to_owned();
            Arc::make_mut(self.extra.get_or_insert_with(Arc::default))
                .insert(format!("{kind}:{name}"), Stub { module, whole });
        }
    }

    pub fn remove_autoload(&mut self, kind: char, name: &str) -> bool {
        if let Some((_, id)) = feature(kind, name)
            && self.autoload.has(id)
        {
            self.autoload.set(id, false);
            self.stubs.set(id, false);
            return true;
        }
        self.remove_extra(&format!("{kind}:{name}"))
    }

    /// `unset` of a whole parameter that only an autoload or a zsh/parameter
    /// feature stands for. False when it is neither.
    pub(super) fn unset_parameter(&mut self, name: &str) -> Result<bool> {
        if self.extra.is_some() && self.remove_extra(&format!("p:{name}")) {
            return Ok(true);
        }
        let Some((_, id)) = feature('p', name) else {
            return Ok(false);
        };
        if self.stubs.has(id) {
            self.stubs.set(id, false);
            return Ok(true);
        }
        let Some(table) = table_parameter(name).filter(|_| self.enabled.has(id)) else {
            return Ok(false);
        };
        if table.readonly || self.frozen.has(id) {
            return Err(Fault::read_only(name));
        }
        self.unset.set(id, true);
        self.unique.set(id, false);
        self.visible_values.set(id, false);
        Ok(true)
    }

    /// An assignment brings back a zsh/parameter special that `unset` hid.
    pub(super) fn revive_parameter(&mut self, name: &str) {
        if self.unset.0 != FeatureSet::EMPTY.0
            && let Some((_, id)) = feature('p', name)
        {
            self.unset.set(id, false);
        }
    }

    /// Whether `typeset` marked a zsh/parameter special -r and -U.
    pub(super) fn table_marks(&self, name: &str) -> (bool, bool) {
        feature('p', name).map_or((false, false), |(_, id)| {
            (self.frozen.has(id), self.unique.has(id))
        })
    }

    pub(super) fn mark_table(&mut self, name: &str, frozen: bool, unique: bool) {
        if let Some((_, id)) = feature('p', name) {
            self.frozen.set(id, frozen);
            self.unique.set(id, unique);
        }
    }

    pub(super) fn table_value_hidden(&self, name: &str) -> bool {
        feature('p', name).is_some_and(|(_, id)| !self.visible_values.has(id))
    }

    pub(super) fn set_table_value_hidden(&mut self, name: &str, hidden: bool) {
        if let Some((_, id)) = feature('p', name) {
            self.visible_values.set(id, !hidden);
        }
    }

    /// The zsh/parameter specials a loaded module supplies now.
    pub(super) fn table_names(&self) -> impl Iterator<Item = &str> {
        INDEX.by_name.iter().filter_map(|&(spec, _, id)| {
            let name = spec.strip_prefix("p:")?;
            (self.enabled.has(id) && !self.unset.has(id) && table_parameter(name).is_some())
                .then_some(name)
        })
    }

    fn listed_features(
        &self,
        module: &str,
        catalog: impl Iterator<Item = &'static str>,
        wanted: &[&str],
        signed: bool,
    ) -> Vec<String> {
        catalog
            .filter(|&f| {
                wanted.is_empty() || wanted.iter().any(|w| w.trim_start_matches(['+', '-']) == f)
            })
            .filter_map(|f| {
                let on = self.enabled_in(module, f);
                if signed {
                    Some(format!("{}{f}", if on { '+' } else { '-' }))
                } else {
                    on.then(|| f.to_owned())
                }
            })
            .collect()
    }

    fn enabled_in(&self, module: &str, spec: &str) -> bool {
        spec.split_once(':')
            .and_then(|(kind, name)| feature(kind.chars().next()?, name))
            .is_some_and(|(m, id)| CATALOG[m].0 == module && self.enabled.has(id))
    }

    pub fn set_feature_enabled(&mut self, module: &str, spec: &str, enabled: bool) -> bool {
        let Some(m) = module_id(module).filter(|&m| self.loaded.has(m)) else {
            return false;
        };
        let Some(offset) = CATALOG[m].1.iter().position(|&f| f == spec) else {
            return false;
        };
        let id = INDEX.offsets[m] + offset;
        if enabled {
            self.enable(id);
        } else {
            // A stub that was never used survives, as in zsh.
            self.enabled.set(id, false);
        }
        true
    }
}

mod curses;
mod files;
mod ftp;
mod net;
mod services;
mod sleep;
mod stat;
mod system;
mod terminfo;
pub(super) use services::{fixed_zone, format_time, format_time_signed};

/// Where zmodload lists. With its output closed it lists nothing, and still
/// loads the modules named.
fn listing(fds: &Descriptors) -> Box<dyn std::io::Write + '_> {
    match platform::file(fds, 1) {
        Ok(file) => Box::new(file),
        Err(_) => Box::new(std::io::sink()),
    }
}

fn write_feature_listing(
    out: &mut impl std::io::Write,
    module: &str,
    listed: &[String],
) -> std::io::Result<()> {
    write!(out, "zmodload -F {module}")?;
    for feature in listed {
        write!(out, " {feature}")?;
    }
    writeln!(out)
}

/// As a zsh without dynamic loading says it.
fn load_failure(module: &str) -> Fault {
    Fault::error(format!("failed to load module: {module}"))
}

impl Shell<'_> {
    pub(super) fn zmodload(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let loaded = self.modules.loaded.contains_key("zsh/complist");
        let result = self.zmodload_features(args, fds);
        self.autoload_notices(fds, self.line);
        let now = self.modules.loaded.contains_key("zsh/complist");
        if loaded != now {
            self.keymaps.complist(now);
        }
        result
    }
    fn zmodload_features(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let words = args
            .iter()
            .map(|s| {
                std::str::from_utf8(s).map_err(|_| Fault::error("invalid module or feature name"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut rest = words.as_slice();
        let mut opts = String::new();
        let mut dest = None;
        while let Some((&word, tail)) = rest.split_first() {
            let Some(flags) = word.strip_prefix('-') else {
                break;
            };
            rest = tail;
            if flags.is_empty() || flags == "-" {
                break;
            }
            let mut flags = flags.strip_prefix('-').unwrap_or(flags).chars();
            while let Some(f) = flags.next() {
                opts.push(f);
                if f == 'P' {
                    if !flags.as_str().is_empty() {
                        dest = Some(flags.as_str());
                        break;
                    }
                    let Some((&p, next)) = rest.split_first() else {
                        return Err(Fault::error("argument expected: -P"));
                    };
                    dest = Some(p);
                    rest = next;
                }
            }
        }
        let opt = |c| opts.contains(c);
        let mut out = listing(fds);
        let feature_kind = opts.contains(['b', 'c', 'f', 'p']);
        if feature_kind && !opts.contains(['a', 'u']) {
            return Err(Fault::error(
                "-b, -c, -f, and -p must be combined with -a or -u",
            ));
        }
        if opt('F') && (feature_kind || opt('u')) {
            return Err(Fault::error(
                "-b, -c, -f, -p and -u cannot be combined with -F",
            ));
        }
        if opt('A') || opt('R') {
            if opts.contains(['b', 'c', 'p', 'f', 'a', 'u', 'd']) || opt('R') && opt('e') {
                return Err(Fault::error("illegal flags combined with -A or -R"));
            }
            if !opt('e') {
                return self.module_aliases(rest, opt('R'), opt('L'), fds);
            }
        }
        if opt('d') && opt('a') {
            return Err(Fault::error("-d cannot be combined with -a"));
        }
        if opt('u') && rest.is_empty() {
            return Err(Fault::error("what do you want to unload?"));
        }
        if opt('e') && (opts.contains(['I', 'L', 'd', 'i', 'u']) || opt('a') && !opt('F')) {
            return Err(Fault::error("-e cannot be combined with other options"));
        }
        if let Some(only) = ['l', 'P'].into_iter().find(|&c| opt(c))
            && !opt('F')
        {
            return Err(Fault::error(format!("-{only} is only allowed with -F")));
        }
        if opt('d') {
            let table = Arc::make_mut(&mut self.modules.dependencies);
            if let [module, deps @ ..] = rest
                && (opt('u') || !deps.is_empty())
            {
                if opt('u') {
                    if let Some(set) = table.get_mut(*module) {
                        set.retain(|d| !deps.is_empty() && !deps.contains(&d.as_str()));
                        if set.is_empty() {
                            table.remove(*module);
                        }
                    }
                } else {
                    table
                        .entry((*module).into())
                        .or_default()
                        .extend(deps.iter().map(|d| d.to_string()));
                }
            } else {
                for (m, deps) in table
                    .iter()
                    .filter(|(m, _)| rest.is_empty() || rest.contains(&m.as_str()))
                {
                    writeln!(
                        out,
                        "{}{m}{} {}",
                        if opt('L') { "zmodload -d " } else { "" },
                        if opt('L') { "" } else { ":" },
                        deps.iter().cloned().collect::<Vec<_>>().join(" ")
                    )?;
                }
            }
            return Ok(0);
        }
        if opt('F') && opt('a') {
            return self.feature_autoloads(rest, &opts, dest, fds);
        }
        if opt('a') || opts.contains(['b', 'c', 'p', 'f']) {
            if "bcpf".chars().filter(|&c| opt(c)).count() > 1 {
                return Err(Fault::error("use only one of -b, -c, or -p"));
            }
            let kind = opts.chars().find(|c| "bcpf".contains(*c)).unwrap_or('b');
            if rest.is_empty() {
                for (feature, module) in self.modules.registrations() {
                    let Some((found, name)) = feature.split_once(':') else {
                        continue;
                    };
                    let infix = kind == 'c' && found == "C";
                    if !infix && !found.starts_with(kind) {
                        continue;
                    }
                    if opt('L') {
                        let infix = if infix { "I" } else { "" };
                        write!(out, "zmodload -a{kind}{infix} {module}")?;
                        if kind != 'b' || name != module {
                            write!(out, " ")?;
                            out.write_all(&expansion::display_quoted(
                                name.as_bytes(),
                                true,
                                self.options.contains("rcquotes"),
                            ))?;
                        }
                        writeln!(out)?;
                    } else if kind == 'b' && name == module {
                        writeln!(out, "{name}")?;
                    } else {
                        let place = match kind {
                            'c' if infix => "infix ",
                            'c' => "post ",
                            _ => "",
                        };
                        writeln!(out, "{place}{name} ({module})")?;
                    }
                }
                return Ok(0);
            }
            let kind = if kind == 'c' && opt('I') { 'C' } else { kind };
            let (module, names) = match rest {
                _ if opt('u') => (None, rest),
                [module, names @ ..] if !names.is_empty() => (Some(*module), names),
                _ => (Some(rest[0]), rest),
            };
            let features: Vec<_> = names.iter().map(|name| (true, kind, *name)).collect();
            return Ok(self.change_autoloads(module, &features, true, opt('i'), opt('s'), fds));
        }
        if opt('F') {
            if opt('L') && rest.is_empty() {
                if dest.is_some() {
                    return Err(Fault::error("-P is only allowed with a module name"));
                }
                for (id, &(module, catalog, _)) in CATALOG.iter().enumerate() {
                    // A module with all features disabled still needs a load command.
                    if self.modules.loaded.has(id) && !catalog.is_empty() {
                        let listed = self.modules.listed_features(
                            module,
                            catalog.iter().copied(),
                            &[],
                            opt('l'),
                        );
                        write_feature_listing(&mut out, module, &listed)?;
                    }
                }
                return Ok(0);
            }
            let Some((&module, wanted)) = rest.split_first() else {
                return Err(Fault::error("-F requires a module name"));
            };
            let named = module;
            let module = self.modules.canonical(module).to_owned();
            let module = module.as_str();
            let listing = opt('e') || opt('l') || opt('L');
            if listing && !self.modules.loaded.contains_key(module) {
                if opt('e') {
                    return Ok(1);
                }
                return Err(Fault::error(format!("module `{named}' is not yet loaded")));
            }
            if !listing && dest.is_some() {
                return Err(Fault::error("-P can only be used with -l or -L"));
            }
            let Some(catalog) = features(module) else {
                if opt('s') {
                    return Ok(1);
                }
                self.report_at(load_failure(named), fds, self.line);
                return Ok(1);
            };
            // zsh/main is no module file, so zsh cannot ask it for features.
            if listing && module == "zsh/main" {
                if opt('e') {
                    return Ok(1);
                }
                return Err(Fault::error(format!(
                    "module `{module}' does not support features"
                )));
            }
            let matched;
            let wanted = if opt('m') {
                let mut found = Vec::new();
                for &word in wanted {
                    let pattern = word.trim_start_matches(['+', '-']);
                    let sign = &word[..word.len() - pattern.len()];
                    let pattern = self.compile_pattern(pattern.as_bytes())?;
                    let before = found.len();
                    found.extend(
                        catalog
                            .clone()
                            .filter(|f| pattern.matches(f.as_bytes()))
                            .map(|f| format!("{sign}{f}")),
                    );
                    if found.len() == before {
                        if opt('e') {
                            return Ok(1);
                        }
                        return Err(Fault::error(format!(
                            "module `{named}' has no feature matching: `{word}'"
                        )));
                    }
                }
                matched = found;
                matched.iter().map(String::as_str).collect()
            } else {
                wanted.to_vec()
            };
            let wanted = wanted.as_slice();
            if listing {
                if opt('e') {
                    return Ok(i32::from(!wanted.iter().all(|w| {
                        let feature = w.trim_start_matches(['+', '-']);
                        catalog.clone().any(|f| f == feature)
                            && match w.as_bytes().first() {
                                Some(b'+') => self.modules.enabled_in(module, feature),
                                Some(b'-') => !self.modules.enabled_in(module, feature),
                                _ => true,
                            }
                    })));
                }
                for &w in wanted {
                    let f = w.trim_start_matches(['+', '-']);
                    if !catalog.clone().any(|x| x == f) {
                        return Err(Fault::error(format!(
                            "module `{module}' has no such feature: `{f}'"
                        )));
                    }
                }
                let listed = self
                    .modules
                    .listed_features(module, catalog, wanted, opt('l'));
                if let Some(p) = dest {
                    self.assign(
                        p,
                        Data::Array(listed.into_iter().map(String::into_bytes).collect()),
                        false,
                        fds,
                    )?;
                } else if opt('L') {
                    write_feature_listing(&mut out, module, &listed)?;
                } else {
                    for f in listed {
                        writeln!(out, "{f}")?;
                    }
                }
            } else {
                let was_loaded = self.modules.loaded.contains_key(module);
                if !was_loaded && let Some(m) = module_id(module) {
                    let gone = self.modules.cancel_autoloads(m);
                    if opt('s') {
                        self.modules.take_notices();
                    }
                    // Asking for one of the cancelled features fails the load.
                    if wanted
                        .iter()
                        .any(|w| gone.iter().any(|g| g == w.trim_start_matches(['+', '-'])))
                    {
                        return Ok(1);
                    }
                }
                // One unknown feature refuses the whole request: an unloaded
                // module stays unloaded, and a loaded one keeps its features.
                if let Some(unknown) = wanted
                    .iter()
                    .map(|w| w.trim_start_matches(['+', '-']))
                    .find(|f| !catalog.clone().any(|x| x == *f))
                {
                    if was_loaded || !opt('s') {
                        self.modules.notice(format!(
                            "module `{module}' has no such feature: `{unknown}'"
                        ));
                    }
                    return Ok(1);
                }
                let loaded = self.modules.load(module, false);
                let mut status = 0;
                for w in wanted {
                    let f = w.trim_start_matches(['+', '-']);
                    let enable = !w.starts_with('-');
                    if enable
                        && !self.modules.enabled_in(module, f)
                        && self.module_parameter_conflicts(module, f, fds)
                    {
                        status = 2;
                        continue;
                    }
                    self.modules.set_feature_enabled(module, f, enable);
                }
                if loaded && !was_loaded {
                    self.note_module_loaded(module);
                }
                return Ok(status);
            }
            return Ok(0);
        }
        if rest.is_empty() {
            for name in self.modules.loaded.keys() {
                writeln!(out, "{}{name}", if opt('L') { "zmodload " } else { "" })?;
            }
            return Ok(0);
        }
        let mut status = 0;
        for &named in rest {
            let module = self.modules.canonical(named).to_owned();
            let module = module.as_str();
            if opt('e') {
                status |= i32::from(!self.modules.loaded.contains_key(module));
            } else if opt('u') {
                // The shell itself stays, whatever is asked.
                if module == "zsh/main" {
                    continue;
                }
                if module == "zsh/param/private"
                    && (!self.hidden_privates.is_empty()
                        || self
                            .scopes
                            .iter()
                            .any(|scope| scope.values().any(|saved| saved.private)))
                    || self
                        .modules
                        .loaded
                        .keys()
                        .any(|n| self.modules.needs(n).any(|needed| needed == module))
                {
                    self.zmodload_warning(
                        format!(
                            "module {module} is in use by another module and cannot be unloaded"
                        ),
                        fds,
                    );
                    status = 1;
                    continue;
                }
                let removed = self.modules.unload(module);
                // zsh knows a module it has autoloads or dependencies for.
                let known = self.modules.autoloads().contains_key(module)
                    || self.modules.dependencies.contains_key(module);
                if !removed && !known && !opt('i') {
                    self.zmodload_warning(format!("no such module {named}"), fds);
                    status = 1;
                    continue;
                }
                if removed {
                    if module == "zsh/curses" {
                        self.close_curses(fds)?;
                    }
                    self.note_module_unloaded(module);
                }
                // An occupied parameter name prevents installation of its autoload stub.
                // Keep the registration so a later unload can try again.
                let state = &mut *self.state;
                if let Some(m) = module_id(module) {
                    for (offset, spec) in CATALOG[m].1.iter().enumerate() {
                        if let Some(name) = spec.strip_prefix("p:")
                            && (state.variables.contains_key(name)
                                || state.environment.get(name).is_some())
                        {
                            state.modules.stubs.set(INDEX.offsets[m] + offset, false);
                        }
                    }
                }
                if module == "zsh/zutil" {
                    self.styles.clear();
                }
                if module == "zsh/hlgroup" {
                    self.hlgroups.clear();
                }
            } else {
                let was_loaded = self.modules.loaded.contains_key(module);
                if self.modules.load(module, false)
                    && let Some(m) = module_id(module)
                {
                    if opt('s') {
                        self.modules.take_notices();
                    }
                    // A plain load also retries disabled features of a loaded module.
                    // Already enabled parameters may be hidden by a local binding.
                    for (offset, f) in CATALOG[m].1.iter().enumerate() {
                        let id = INDEX.offsets[m] + offset;
                        if self.modules.enabled.has(id) {
                            continue;
                        }
                        if self.module_parameter_conflicts(module, f, fds) {
                            status = 2;
                            continue;
                        }
                        self.modules.enable(id);
                    }
                    if !was_loaded {
                        self.note_module_loaded(module);
                    }
                } else if !opt('s') {
                    self.report_at(load_failure(module), fds, self.line);
                    status = 1;
                } else {
                    status = 1;
                }
            }
        }
        Ok(status)
    }

    /// zmodload -A and -R.
    fn module_aliases(
        &mut self,
        args: &[&str],
        remove: bool,
        commands: bool,
        fds: &Descriptors,
    ) -> Result<i32> {
        fn check(name: &str) -> Result<()> {
            let valid = name.split('/').all(|part| {
                !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            });
            if valid {
                Ok(())
            } else {
                Err(Fault::error(format!("invalid module name `{name}'")))
            }
        }
        let mut out = listing(fds);
        let mut print = |name: &str, target: &str| {
            if commands {
                writeln!(out, "zmodload -A {name}={target}")
            } else {
                writeln!(out, "{name} -> {target}")
            }
        };
        if args.is_empty() {
            if remove {
                return Err(Fault::error("no module alias to remove"));
            }
            for (name, target) in self.modules.aliases.iter() {
                print(name, target)?;
            }
        }
        for arg in args {
            let (name, target) = match arg.split_once('=') {
                Some((name, target)) => (name, Some(target)),
                None => (*arg, None),
            };
            check(name)?;
            if remove && target.is_some() {
                return Err(Fault::error(format!(
                    "bad syntax for removing module alias: {name}"
                )));
            }
            let known = self.modules.aliases.get(name);
            if known.is_none() && module_id(name).is_some() {
                return Err(Fault::error(format!("module is not an alias: {name}")));
            }
            match (target, known) {
                (Some(target), _) => {
                    check(target)?;
                    let mut next = Some(target);
                    while let Some(at) = next {
                        if at == name {
                            return Err(Fault::error(format!(
                                "module alias would refer to itself: {name}"
                            )));
                        }
                        next = self.modules.aliases.get(at).map(String::as_str);
                    }
                    Arc::make_mut(&mut self.modules.aliases).insert(name.into(), target.into());
                }
                (None, None) => {
                    return Err(Fault::error(format!("no such module alias: {name}")));
                }
                (None, Some(_)) if remove => {
                    Arc::make_mut(&mut self.modules.aliases).remove(name);
                }
                (None, Some(target)) => print(name, target)?,
            }
        }
        Ok(0)
    }

    /// zmodload -aF: list, test or change a module's feature autoloads.
    fn feature_autoloads(
        &mut self,
        args: &[&str],
        opts: &str,
        dest: Option<&str>,
        fds: &Descriptors,
    ) -> Result<i32> {
        let opt = |c| opts.contains(c);
        let mut out = listing(fds);
        let Some((&module, features)) = args.split_first() else {
            if !opt('L') {
                return Err(Fault::error("-F requires a module name"));
            }
            if dest.is_some() {
                return Err(Fault::error("-P is only allowed with a module name"));
            }
            for (module, features) in self.modules.autoloads() {
                let features: Vec<_> = features.into_iter().collect();
                writeln!(out, "zmodload -Fa {module} {}", features.join(" "))?;
            }
            return Ok(0);
        };
        if opt('l') || opt('L') || opt('e') {
            let module = self.modules.canonical(module);
            let Some(registered) = self.modules.autoloads().remove(module) else {
                return Ok(1);
            };
            if opt('e') {
                return Ok(i32::from(!features.iter().all(|f| {
                    let name = f.strip_prefix(['+', '-']).unwrap_or(f);
                    registered.contains(name) != f.starts_with('-')
                })));
            }
            if let Some(dest) = dest {
                let names = registered.iter().map(|f| f.as_bytes().to_vec()).collect();
                self.assign(dest, Data::Array(names), false, fds)?;
            } else if opt('L') {
                let registered: Vec<_> = registered.into_iter().collect();
                writeln!(out, "zmodload -aF {module} {}", registered.join(" "))?;
            } else {
                for f in registered {
                    writeln!(out, "{f}")?;
                }
            }
            return Ok(0);
        }
        if dest.is_some() {
            return Err(Fault::error("-P can only be used with -l or -L"));
        }
        let mut status = 0;
        for f in features {
            let spec = f.strip_prefix(['+', '-']).unwrap_or(f);
            let mut kind = spec.chars();
            status |=
                if let (Some(kind), Some(name)) = (kind.next(), kind.as_str().strip_prefix(':')) {
                    let change = [(!f.starts_with('-'), kind, name)];
                    self.change_autoloads(Some(module), &change, false, true, opt('s'), fds)
                } else {
                    self.zmodload_warning(
                        format!("bad format for autoloadable feature: `{spec}'"),
                        fds,
                    );
                    1
                };
        }
        Ok(status)
    }

    /// Register each (add, kind, name) for autoloading, or drop it. Without a
    /// module every feature is dropped, whichever module it belongs to.
    fn change_autoloads(
        &mut self,
        module: Option<&str>,
        features: &[(bool, char, &str)],
        whole: bool,
        ignore: bool,
        silent: bool,
        fds: &Descriptors,
    ) -> i32 {
        let mut status = 0;
        for &(add, kind, name) in features {
            let enabled = self.modules.lookup(kind, name, feature(kind, name)).0;
            let result = match (kind_label(kind), module.filter(|_| add)) {
                (None, _) => Err(format!("bad autoloadable feature type: `{kind}'")),
                (Some(label), _) if name.contains('/') => {
                    Err(format!("{name}: `/' is illegal in a {label}"))
                }
                (_, Some(module)) => {
                    self.add_feature_autoload(module, kind, name, whole, ignore, fds)
                }
                (Some(label), None) => match self.modules.remove_autoload(kind, name) {
                    _ if ignore => Ok(0),
                    false => Err(format!("{name}: no such {label}")),
                    true if enabled => Err(format!("{name}: {label} is already defined")),
                    true => Ok(0),
                },
            };
            status |= result.unwrap_or_else(|message| {
                if !silent {
                    self.zmodload_warning(message, fds);
                }
                1
            });
        }
        status
    }

    fn add_feature_autoload(
        &mut self,
        module: &str,
        kind: char,
        name: &str,
        whole: bool,
        ignore: bool,
        fds: &Descriptors,
    ) -> std::result::Result<i32, String> {
        let target = self.modules.canonical(module).to_owned();
        let known = feature(kind, name);
        let enabled = self.modules.lookup(kind, name, known).0;
        if let Some(m) = module_id(&target).filter(|&m| self.modules.loaded.has(m)) {
            if known.is_none_or(|(owner, _)| owner != m) {
                return Err(format!(
                    "module `{target}' has no such feature: `{kind}:{name}'"
                ));
            }
            if enabled {
                return Ok(0);
            }
        }
        let occupied = enabled
            || match kind {
                'b' => builtins::is_core_builtin(name),
                'p' => self.variables.contains_key(name) || self.environment.get(name).is_some(),
                _ => false,
            };
        self.modules
            .add_autoload(kind, module, name, whole, !occupied);
        if !occupied || ignore {
            return Ok(0);
        }
        if kind != 'p' {
            let label = kind_label(kind).unwrap_or_default();
            return Err(format!("failed to add {label} `{name}'"));
        }
        let message = format!("Can't add module parameter `{name}': parameter already exists");
        self.report_at(Fault::error(message), fds, self.line);
        Ok(1)
    }

    fn zmodload_warning(&mut self, message: String, fds: &Descriptors) {
        let fault = Fault {
            builtin: Some("zmodload"),
            ..Fault::error(message)
        };
        self.report_at(fault, fds, self.line);
    }

    /// Print what loading a module had to say.
    pub(super) fn autoload_notices(&mut self, fds: &Descriptors, line: usize) {
        if self.modules.is_pending() {
            for notice in self.modules.take_notices() {
                self.report_at(Fault::error(notice), fds, line);
            }
        }
        if !self.identity_errors.is_empty() {
            self.report_identity_errors(fds);
        }
        self.math_notices(fds);
    }

    /// Fail where a parameter or math function could not be autoloaded.
    pub(super) fn autoload_result(&mut self) -> Result<()> {
        match self.modules.take_failure() {
            Some(Failure::Abort(message)) => Err(Fault::error(message)),
            _ => Ok(()),
        }
    }

    /// Check actual bindings without resolving a parameter autoload stub.
    fn module_parameter_conflicts(
        &mut self,
        module: &str,
        feature: &str,
        fds: &Descriptors,
    ) -> bool {
        let Some(name) = feature.strip_prefix("p:") else {
            return false;
        };
        let reason = if self.scopes.iter().any(|scope| scope.contains_key(name)) {
            "local parameter exists"
        } else if self.variables.contains_key(name) || self.environment.get(name).is_some() {
            "parameter already exists"
        } else {
            return false;
        };
        let owner = module_id(module).map(|m| CATALOG[m].0);
        for (builtin, message) in [
            (
                None,
                format!("Can't add module parameter `{name}': {reason}"),
            ),
            (owner, format!("error when adding parameter `{name}'")),
        ] {
            let mut fault = Fault::error(message);
            fault.builtin = builtin;
            self.report_at(fault, fds, self.line);
        }
        true
    }

    fn note_module_loaded(&mut self, module: &str) {
        if module == "zsh/watch" {
            self.install_watch_defaults();
        } else if module == "zsh/zftp" {
            self.install_ftp_defaults();
        }
    }

    fn note_module_unloaded(&mut self, module: &str) {
        match module {
            "zsh/pcre" => self.modules.pcre = None,
            "zsh/watch" => self.clear_watch_state(),
            "zsh/zftp" => {
                self.unload_sockets(module);
                self.modules.ftp = Arc::default()
            }
            "zsh/net/tcp" => self.unload_sockets(module),
            "zsh/sched" => self.sched_events.clear(),
            "zsh/example" => {
                for name in ["exint", "exstr", "exarr"] {
                    self.variables.remove(name);
                }
            }
            // A reloaded module's specials start hidden again.
            "zsh/datetime" => self.unhidden_specials.clear(),
            "zsh/zprof" => {
                self.profile.clear();
                self.profile_stack.clear();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn listing(script: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let (status, stdout, stderr) = crate::tests::eval_at(script, dir.path());
        assert_eq!((status.last, stderr.as_str()), (0, ""), "{script}");
        stdout
    }

    #[test]
    fn zmodload_lists_loaded_modules_and_feature_states() {
        assert_eq!(listing("zmodload -LF"), "");
        assert_eq!(
            listing(
                "zmodload zsh/terminfo
                     zmodload -F zsh/datetime p:epochtime
                     zmodload -L
                     zmodload -LF
                     zmodload -F zsh/terminfo -b:echoti -p:terminfo
                     zmodload -LF
                     zmodload -lLF
                     zmodload -u zsh/datetime
                     zmodload -L"
            ),
            concat!(
                "zmodload zsh/datetime\nzmodload zsh/main\nzmodload zsh/terminfo\n",
                "zmodload -F zsh/datetime p:epochtime\n",
                "zmodload -F zsh/terminfo b:echoti p:terminfo\n",
                "zmodload -F zsh/datetime p:epochtime\n",
                "zmodload -F zsh/terminfo\n",
                "zmodload -F zsh/datetime -b:strftime -p:EPOCHSECONDS -p:EPOCHREALTIME +p:epochtime\n",
                "zmodload -F zsh/terminfo -b:echoti -p:terminfo\n",
                "zmodload zsh/main\nzmodload zsh/terminfo\n",
            )
        );
    }

    #[test]
    fn system_features_follow_zsh_table_order_with_systell() {
        // V01zmodload: bintab, then math functions, then partab.
        assert_eq!(
            listing(
                "zmodload zsh/system; zmodload -F zsh/system -f:systell; zmodload -lF zsh/system"
            ),
            "+b:syserror\n+b:sysread\n+b:syswrite\n+b:sysopen\n+b:sysseek\n+b:zsystem\n-f:systell\n+p:errnos\n+p:sysparams\n"
        );
        assert_eq!(
            listing(
                "print 0123456789abcdef >file; exec 5<file; zmodload zsh/system
                 sysseek -u 5 10; print $(( systell(5) )) $(( systell(5.9) )) $(( systell(9) ))"
            ),
            "10 10 -1\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let (status, _, stderr) =
            crate::tests::eval_at("zmodload zsh/system; print $(( systell(-1) ))", dir.path());
        assert_eq!(status.last, 1);
        assert!(
            stderr.ends_with(": file descriptor out of range\n"),
            "{stderr}"
        );
    }

    #[test]
    fn zmodload_listing_array_requires_a_module() {
        let dir = tempfile::tempdir().unwrap();
        let (status, stdout, stderr) = crate::tests::eval_at("zmodload -LFP features", dir.path());
        assert_eq!(status.last, 1);
        assert!(stdout.is_empty());
        assert!(stderr.contains("-P is only allowed with a module name"));
    }

    #[test]
    fn zmodload_listing_filters_ignore_requested_signs() {
        assert_eq!(
            listing(
                "zmodload -F zsh/datetime b:strftime p:epochtime
                     zmodload -LF zsh/datetime +p:EPOCHSECONDS -b:strftime
                     zmodload -LlF zsh/datetime -p:epochtime +p:EPOCHREALTIME"
            ),
            concat!(
                "zmodload -F zsh/datetime b:strftime\n",
                "zmodload -F zsh/datetime -p:EPOCHREALTIME +p:epochtime\n",
            )
        );
    }

    #[test]
    fn zmodload_lists_pending_builtin_autoloads_as_shell_words() {
        let output = listing(
            "zmodload -a zsh/stat zstat 'two words'
                              zmodload -La
                              zmodload -s zsh/stat
                              zmodload -La
                              zmodload -u zsh/stat
                              zmodload -La
                              zmodload -ub zstat
                              zmodload -La",
        );
        let commands: Vec<_> = output
            .lines()
            .filter(|line| line.contains("zsh/stat"))
            .collect();
        assert_eq!(
            commands,
            [
                "zmodload -ab zsh/stat 'two words'",
                "zmodload -ab zsh/stat zstat",
                "zmodload -ab zsh/stat zstat",
            ]
        );
    }

    // Status, stdout and stderr, the way `zsh -fc` gives them on zsh's development version.
    fn run(script: &str) -> (i32, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let (status, stdout, stderr) = crate::tests::eval_at(script, dir.path());
        (status.last, stdout, stderr)
    }

    #[track_caller]
    fn check(script: &str, status: i32, stdout: &str, errors: &[&str]) {
        let (got, out, err) = run(script);
        assert_eq!((got, out.as_str()), (status, stdout), "{script}: {err}");
        let lines: Vec<_> = err.lines().collect();
        assert_eq!(lines.len(), errors.len(), "{script}: {err}");
        for (line, want) in lines.iter().zip(errors) {
            assert!(line.ends_with(want), "{script}: {line} lacks {want}");
        }
    }

    #[test]
    fn autoload_of_a_missing_feature_is_cancelled_and_stops_the_list() {
        // V01zmodload "Failed builtin/parameter/math function autoload".
        for (kind, use_, label, status) in [
            ('b', "fail", "builtin", 1),
            ('p', "print $fail", "parameter", 1),
            ('p', "print ${+fail}", "parameter", 1),
            ('p', "print ${#fail}", "parameter", 1),
            ('p', "print $((fail))", "parameter", 1),
            ('p', "fail=1", "parameter", 1),
            ('f', "print $((fail()))", "math function", 1),
        ] {
            check(
                &format!("zmodload -aF zsh/parameter {kind}:fail\n{use_}\nprint no"),
                status,
                "",
                &[
                    &format!(
                        ":2: module `zsh/parameter' has no such feature: `{kind}:fail': autoload cancelled"
                    ),
                    &format!(":2: autoloading module zsh/parameter failed to define {label}: fail"),
                ],
            );
        }
    }

    #[test]
    fn unknown_condition_stops_the_list_on_its_own_line() {
        check(
            "(:\nzmodload -aF zsh/parameter c:fail\n[[ -fail foo ]]\nprint no)",
            2,
            "",
            &[
                ":3: module `zsh/parameter' has no such feature: `c:fail': autoload cancelled",
                ":3: unknown condition: -fail",
            ],
        );
        check(
            ":\n[[ a -fail b ]]\nprint no",
            2,
            "",
            &[":2: unknown condition: -fail"],
        );
        // D02glob "Misplaced (#c...) flag": the line of the condition, not of
        // the command before it.
        check(
            "setopt extendedglob\n:\neval '[[ foo = (#c0)foo ]]'\n[[ foo = (#c0)foo ]]",
            2,
            "",
            &[
                "(eval):1: bad pattern: (#c0)foo",
                ":4: bad pattern: (#c0)foo",
            ],
        );
    }

    #[test]
    fn module_asked_for_only_a_missing_feature_stays_unloaded() {
        for (flags, unloaded) in [("-aF zsh/zutil c:fail", 1), ("-ac zsh/zutil fail", 0)] {
            check(
                &format!("zmodload {flags}; eval '[[ -fail x ]]'; zmodload -e zsh/zutil; print $?"),
                0,
                &format!("{unloaded}\n"),
                &[
                    "module `zsh/zutil' has no such feature: `c:fail': autoload cancelled",
                    "unknown condition: -fail",
                ],
            );
        }
    }

    #[test]
    fn loading_a_module_cancels_the_autoloads_it_lacks() {
        check(
            "zmodload -aF zsh/parameter p:fail; print $(( ${#modules} > 1 )) $+fail",
            0,
            "1 0\n",
            &["module `zsh/parameter' has no such feature: `p:fail': autoload cancelled"],
        );
        check(
            "zmodload -aF zsh/parameter b:fail; options[extendedglob]=on; print done",
            0,
            "done\n",
            &["module `zsh/parameter' has no such feature: `b:fail': autoload cancelled"],
        );
        check(
            "zmodload -aF zsh/zutil b:fail; zmodload zsh/zutil; print $?
             zmodload -aF zsh/zutil b:fail; print $?",
            0,
            "0\n1\n",
            &[
                "module `zsh/zutil' has no such feature: `b:fail': autoload cancelled",
                ":zmodload:2: module `zsh/zutil' has no such feature: `b:fail'",
            ],
        );
        check(
            "zmodload -aF zsh/zutil b:fail; zmodload -F zsh/zutil b:zstyle b:fail; print $?
             zmodload -e zsh/zutil; print $?",
            0,
            "1\n1\n",
            &["module `zsh/zutil' has no such feature: `b:fail': autoload cancelled"],
        );
        check(
            "zmodload -aF zsh/zutil b:fail; zmodload -s zsh/zutil; print $?",
            0,
            "0\n",
            &[],
        );
    }

    #[test]
    fn autoloads_of_unknown_modules_are_recorded_and_removed() {
        for (kind, label) in [
            ('b', "builtin"),
            ('c', "condition"),
            ('p', "parameter"),
            ('f', "math function"),
        ] {
            check(
                &format!(
                    "zmodload -a{kind} bogus; print $?; zmodload -LaF bogus
                     zmodload -u{kind} bogus; print $?; zmodload -u{kind} bogus"
                ),
                1,
                &format!("0\nzmodload -aF bogus {kind}:bogus\n0\n"),
                &[&format!("bogus: no such {label}")],
            );
        }
        check(
            "zmodload -ab bogus; bogus; print here $?; whence -w bogus",
            0,
            "here 1\nbogus: builtin\n",
            &["failed to load module: bogus"],
        );
        check(
            "zmodload -ap bogus; unset bogus; print ${+bogus}",
            0,
            "0\n",
            &[],
        );
    }

    #[test]
    fn feature_autoload_enables_that_feature_alone() {
        assert_eq!(
            listing(
                "zmodload -aF zsh/stat b:zstat; zstat . >/dev/null; zmodload -lF zsh/stat
                 zmodload -u zsh/stat; zmodload -ab zsh/stat zstat
                 zstat . >/dev/null; zmodload -lF zsh/stat"
            ),
            "-b:stat\n+b:zstat\n+b:stat\n+b:zstat\n"
        );
    }

    #[test]
    fn excluded_feature_is_not_autoloaded_with_the_rest() {
        // V01zmodload "zmodload -Fa can disable features from being loaded".
        assert_eq!(
            listing(
                "zmodload -Fal zsh/zutil; zmodload -Fa zsh/zutil -b:zregexparse
                 zformat -f R x; whence -w zregexparse zparseopts; zmodload -Fal zsh/zutil
                 zmodload -Fae zsh/zutil -b:zregexparse b:zstyle; print $?
                 zmodload -Fae zsh/zutil b:zregexparse; print $?"
            )
            .lines()
            .collect::<Vec<_>>(),
            [
                "b:zformat",
                "b:zparseopts",
                "b:zregexparse",
                "b:zstyle",
                "zregexparse: none",
                "zparseopts: builtin",
                "b:zformat",
                "b:zparseopts",
                "b:zstyle",
                "0",
                "1",
            ]
        );
    }

    #[test]
    fn feature_autoload_listing_shows_only_what_zsh_or_the_user_registered() {
        let output = listing(
            "zmodload -laF zsh/zftp || print none
             zmodload -aF zsh/zftp b:zftp; zmodload -laF zsh/zftp; zmodload -LaF
             zmodload -laFP names zsh/zutil; print $names",
        );
        assert!(output.starts_with("none\nb:zftp\n"), "{output}");
        assert!(output.contains("\nzmodload -Fa zsh/zftp b:zftp\n"));
        assert!(output.contains("\nzmodload -Fa zsh/rlimits b:limit b:ulimit b:unlimit\n"));
        assert!(!output.contains("zsh/zselect"), "{output}");
        assert!(output.ends_with("\nb:zformat b:zparseopts b:zregexparse b:zstyle\n"));
    }

    #[test]
    fn malformed_and_clashing_autoloads_are_refused() {
        check(
            "zmodload -aF bogus x:y b b:a/b; print $?; zmodload -ab zsh/stat; print $?
             zmodload -ab zsh/zutil echo; print $?; zmodload -aib zsh/zutil echo; print $?
             x=1; zmodload -ap bogus x; print $?; zmodload -aip bogus x; print $? $x
             zmodload zsh/zutil; zmodload -ub zstyle; print $?",
            0,
            "1\n1\n1\n0\n1\n0 1\n1\n",
            &[
                "bad autoloadable feature type: `x'",
                "bad format for autoloadable feature: `b'",
                "a/b: `/' is illegal in a builtin",
                "zsh/stat: `/' is illegal in a builtin",
                "failed to add builtin `echo'",
                ":3: Can't add module parameter `x': parameter already exists",
                "zstyle: builtin is already defined",
            ],
        );
        for (args, message) in [
            ("-aF", "-F requires a module name"),
            (
                "-aFu zsh/zutil",
                "-b, -c, -f, -p and -u cannot be combined with -F",
            ),
            (
                "-aFP x zsh/zutil b:zstyle",
                "-P can only be used with -l or -L",
            ),
            ("-LaFP x", "-P is only allowed with a module name"),
        ] {
            check(&format!("zmodload {args}"), 1, "", &[message]);
        }
    }

    #[test]
    fn module_aliases_name_their_target() {
        check(
            "zmodload -A ex=zsh/zutil two=ex; zmodload -A; zmodload -AL ex
             zmodload -ab two zstyle; zstyle -L; zmodload -e ex zsh/zutil; print $?
             zmodload; zmodload -lF two b:zstyle; zmodload -u ex; print $?
             zmodload -Ae zsh/zutil; print $?; zmodload -R two ex; zmodload -A",
            0,
            "ex -> zsh/zutil\ntwo -> ex\nzmodload -A ex=zsh/zutil\n0\nzsh/main\nzsh/zutil\n+b:zstyle\n0\n1\n",
            &[],
        );
        for (args, message) in [
            ("-A a=a", "module alias would refer to itself: a"),
            ("-A a=b b=a", "module alias would refer to itself: b"),
            ("-A nope", "no such module alias: nope"),
            ("-R nope", "no such module alias: nope"),
            ("-R", "no module alias to remove"),
            ("-R a=b", "bad syntax for removing module alias: a"),
            ("-A zsh/zutil=foo", "module is not an alias: zsh/zutil"),
            ("-A a=", "invalid module name `'"),
            ("-Ad x", "illegal flags combined with -A or -R"),
        ] {
            check(&format!("zmodload {args}"), 1, "", &[message]);
        }
    }

    #[test]
    fn infix_condition_autoloads_with_dash_capital_i() {
        check(
            "zmodload -ac -I zsh/example ex; zmodload -ac
             zmodload -acL; [[ exam -ex ple ]]; print $?; zmodload -e zsh/example; print $?",
            0,
            concat!(
                "infix ex (zsh/example)\n",
                "post after (zsh/complete)\n",
                "post between (zsh/complete)\n",
                "post prefix (zsh/complete)\n",
                "post suffix (zsh/complete)\n",
                "zmodload -acI zsh/example ex\n",
                "zmodload -ac zsh/complete after\n",
                "zmodload -ac zsh/complete between\n",
                "zmodload -ac zsh/complete prefix\n",
                "zmodload -ac zsh/complete suffix\n",
                "0\n0\n",
            ),
            &[],
        );
        check(
            "zmodload -ac -I bogus zz; [[ a -zz b ]]",
            2,
            "",
            &["failed to load module: bogus", "unknown condition: -zz"],
        );
    }

    #[test]
    fn example_math_functions_and_parameters_follow_the_module() {
        check(
            "zmodload -u zsh/watch; zmodload -af zsh/example sum
             print $(( sum(1, 2) )) $(( sum(1, 2.5) )) $(( length(a b) )) $exint $exstr $exarr
             exint=7; zmodload -u zsh/example; zmodload -ap zsh/example exint; print $exint
             zmodload -aF zsh/system f:systell; exec 5</dev/null; print $(( systell(5) ))",
            0,
            "3 3.5 3 42 example example array\n42\n0\n",
            &[],
        );
        check("print $(( sum(1) ))", 1, "", &["unknown function: sum"]);
    }

    #[test]
    fn unset_removes_a_zsh_parameter_special() {
        // V01zmodload "can('t) unset a (non-)readonly autoloadable parameter".
        check(
            "unset options builtins; print ${+options}${+builtins}
             zmodload zsh/parameter; print ${+options}${+builtins}
             unset options; print ${+options}; unset builtins",
            1,
            "00\n11\n0\n",
            &["read-only variable: builtins"],
        );
    }

    #[test]
    fn zsh_parameter_supplies_every_special_with_its_type() {
        // V01zmodload "Listing feature autoloads" for zsh/parameter, and
        // ${(t)...}, $parameters and typeset for each name.
        let expected = [
            ("aliases", "association-hide-hideval-special"),
            ("builtins", "association-readonly-hide-hideval-special"),
            ("commands", "association-hide-hideval-special"),
            ("dirstack", "array-hide-hideval-special"),
            ("dis_aliases", "association-hide-hideval-special"),
            ("dis_builtins", "association-readonly-hide-hideval-special"),
            ("dis_functions", "association-hide-hideval-special"),
            (
                "dis_functions_source",
                "association-readonly-hide-hideval-special",
            ),
            ("dis_galiases", "association-hide-hideval-special"),
            ("dis_patchars", "array-readonly-hide-hideval-special"),
            ("dis_reswords", "array-readonly-hide-hideval-special"),
            ("dis_saliases", "association-hide-hideval-special"),
            ("funcfiletrace", "array-readonly-hide-hideval-special"),
            ("funcsourcetrace", "array-readonly-hide-hideval-special"),
            ("funcstack", "array-readonly-hide-hideval-special"),
            ("functions", "association-hide-hideval-special"),
            (
                "functions_source",
                "association-readonly-hide-hideval-special",
            ),
            ("functrace", "array-readonly-hide-hideval-special"),
            ("galiases", "association-hide-hideval-special"),
            ("history", "association-readonly-hide-hideval-special"),
            ("historywords", "array-readonly-hide-hideval-special"),
            ("jobdirs", "association-readonly-hide-hideval-special"),
            ("jobstates", "association-readonly-hide-hideval-special"),
            ("jobtexts", "association-readonly-hide-hideval-special"),
            ("modules", "association-readonly-hide-hideval-special"),
            ("nameddirs", "association-hide-hideval-special"),
            ("options", "association-hide-hideval-special"),
            ("parameters", "association-readonly-hide-hideval-special"),
            ("patchars", "array-readonly-hide-hideval-special"),
            ("reswords", "array-readonly-hide-hideval-special"),
            ("saliases", "association-hide-hideval-special"),
            ("userdirs", "association-readonly-hide-hideval-special"),
            ("usergroups", "association-readonly-hide-hideval-special"),
        ];
        let names: String = expected
            .iter()
            .map(|(name, _)| format!("+p:{name}\n"))
            .collect();
        assert_eq!(
            listing("PATH=; zmodload zsh/parameter; zmodload -lF zsh/parameter"),
            names
        );
        for (name, kind) in expected {
            let readonly = kind.contains("readonly");
            let shape = kind.split('-').next().unwrap();
            assert_eq!(
                listing(&format!(
                    "PATH=; print ${{(t){name}}} ${{+{name}}}; zmodload zsh/parameter
                     n={name}; print ${{(Pt)n}} $parameters[{name}]
                     typeset -n r={name}; print ${{(t)r}}; typeset +m {name}; typeset -p {name}"
                )),
                format!(
                    "{kind} 1\n{kind} {kind}\n{kind}\n{shape} {}{name}\n{}",
                    if readonly { "readonly " } else { "" },
                    if readonly {
                        String::new()
                    } else {
                        format!(
                            "typeset -{} {name}\n",
                            if shape == "array" { "a" } else { "A" }
                        )
                    }
                )
            );
            // Reading a hidden name is unaffected, and the special returns.
            assert_eq!(
                listing(&format!(
                    "PATH=; f() {{ local {name}=x; print ${name} ${{(t){name}}}; }}; f; print ${{(t){name}}}"
                )),
                format!("x scalar-local\n{kind}\n")
            );
            if readonly {
                let whole = format!("read-only variable: {name}");
                for script in [
                    format!("{name}=(a b); print no"),
                    format!("zmodload zsh/parameter; unset {name}; print no"),
                    format!(
                        "zmodload zsh/parameter; f() {{ unset {name}; print no; }}; f; print no"
                    ),
                ] {
                    check(&format!("PATH=; {script}"), 1, "", &[&whole]);
                }
                let element = if shape == "array" {
                    whole.clone()
                } else {
                    "read-only variable: 1".into()
                };
                check(&format!("PATH=; {name}[1]=x; print no"), 1, "", &[&whole]);
                check(
                    &format!("PATH=; unset '{name}[1]'; print no"),
                    1,
                    "",
                    &[&element],
                );
            }
        }
    }

    #[test]
    fn alias_specials_read_and_write_the_alias_tables() {
        assert_eq!(
            listing(
                "unalias -a; alias n=1; alias -g g='| x'; alias -s s=2
                 print -r -- ${(kv)aliases} / ${(kv)galiases} / ${(kv)saliases} / $+galiases[n] $+aliases[g]
                 disable -a n g; disable -s s
                 print -r -- ${(kv)dis_aliases} / ${(kv)dis_galiases} / ${(kv)dis_saliases} / $#aliases $#galiases $#saliases"
            ),
            "n 1 / g | x / s 2 / 0 0\nn 1 / g | x / s 2 / 0 0 0\n"
        );
        // Regular and global aliases share their names, enabled or not.
        assert_eq!(
            listing(
                "alias a=1; galiases[a]=2; print $+aliases[a] $galiases[a]
                 dis_aliases[a]=3; print $+galiases[a] $dis_aliases[a]
                 dis_galiases[a]=4; print $+dis_aliases[a] $dis_galiases[a]
                 aliases[a]=5; print $+dis_galiases[a] $aliases[a]
                 saliases[a]=6; print $aliases[a] $saliases[a]
                 dis_saliases[a]=7; print $+saliases[a] $dis_saliases[a]; enable -s a; alias -sL"
            ),
            "0 2\n0 3\n0 4\n0 5\n5 6\n0 7\nalias -s a=7\n"
        );
        for (name, flag) in [("aliases", ""), ("galiases", "-g "), ("saliases", "-s ")] {
            assert_eq!(
                listing(&format!(
                    "unalias -a; alias {flag}a=1 b=2; {name}[c]=3; {name}[c]+=4; unset '{name}[a]' '{name}[z]'
                     print ${{(okv){name}}}; {name}=(); print ${{(okv){name}}}
                     {name}+=(d 5); print ${{(okv){name}}}; {name}=([e]=6 [f]=7); print ${{(okv){name}}}
                     {name}=(g 8); alias -L {}",
                    flag.trim()
                )),
                format!("2 34 b c\n2 34 b c\n2 34 5 b c d\n6 7 e f\nalias {flag}g=8\n"),
                "{name}"
            );
            check(
                &format!("{name}=x; print no"),
                1,
                "",
                &[&format!(
                    "{name}: attempt to set slice of associative array"
                )],
            );
            check(
                &format!("{name}=(x); print no"),
                1,
                "",
                &["bad set of key/value pairs for associative array"],
            );
        }
    }

    #[test]
    fn unset_hides_a_table_until_the_next_assignment() {
        assert_eq!(
            listing(
                "zmodload zsh/parameter; alias -g a=1; unset galiases
                 print \"$+galiases [${(t)galiases}] [$parameters[galiases]]\"; alias -gL
                 galiases[b]=2; print ${(t)galiases} ${(ok)galiases}
                 unset galiases; f() { local galiases; galiases=x; }; f; print $+galiases
                 galiases=(c 3); print ${(kv)galiases}
                 dirs /x; unset dirstack; print $+dirstack; dirstack+=(/y); print $dirstack; dirs -c; print $#dirstack"
            ),
            "0 [] []\nalias -g a=1\nassociation-hide-hideval-special a b\n0\nc 3\n0\n/y\n0\n"
        );
    }

    #[test]
    fn an_unset_parameter_has_a_type_only_once_declared() {
        // E03posix "(t) returns correct type".
        assert_eq!(
            listing(
                "setopt typesettounset; f() { local v; print \"[${(t)v}]\"; }; f; typeset -i i
                 print \"[${(t)i}] [${(t)none}]\"; unset i; n=none; print \"[${(t)i}] [${(Pt)n}]\""
            ),
            "[scalar-local]\n[integer] []\n[] []\n"
        );
    }

    #[test]
    fn typeset_marks_a_table_without_copying_it() {
        assert_eq!(
            listing(
                "zmodload zsh/parameter; typeset -A galiases=(a 1); typeset -g galiases=(b 2)
                 typeset -A galiases; alias -g c=3; print ${(okv)galiases}
                 typeset -U dirstack; dirstack=(/a /a); print $dirstack ${(t)dirstack}
                 typeset -r galiases; alias -g d=4; print ${(ok)galiases} ${(t)galiases}
                 zmodload -u zsh/parameter; galiases[e]=5; print ${(t)galiases}"
            ),
            "2 3 b c\n/a /a array-unique-hide-hideval-special\n\
             b c d association-readonly-hide-hideval-special\nassociation-hide-hideval-special\n"
        );
        for write in ["galiases[a]=1", "galiases=(a 1)", "unset galiases"] {
            check(
                &format!("zmodload zsh/parameter; typeset -r galiases; {write}; print no"),
                1,
                "",
                &["read-only variable: galiases"],
            );
        }
        check(
            "zmodload zsh/parameter; typeset -a galiases; print no",
            1,
            "",
            &["galiases: can't change type of a special parameter"],
        );
    }

    #[test]
    fn dis_functions_defines_and_shows_disabled_functions() {
        assert_eq!(
            listing(
                "f() { print hi; if true; then print y; fi }; g() { :; } >o; disable -f f g
                 print -r -- \"[$dis_functions[f]]\" \"[$dis_functions[g]]\" $+functions[f] ${(t)dis_functions}
                 unset 'dis_functions[g]'; print ${(k)dis_functions} $dis_functions_source[f]
                 f() { :; }; dis_functions[f]='print $1 # text'; print $+functions[f]
                 print -r -- \"[$dis_functions[f]]\" \"[$dis_functions_source[f]]\"
                 dis_functions=(h 'print h'); print ${(ok)dis_functions}; enable -f f h; f 7; h
                 functions[k]=':'; print \"[$functions_source[k]]\""
            ),
            "[\tprint hi\n\tif true\n\tthen\n\t\tprint y\n\tfi] [{\n\t:\n} > o] 0 association-hide-hideval-special\n\
             f zsh\n0\n[\tprint $1] []\nf h\n7\nh\n[]\n"
        );
    }

    #[test]
    fn unsetting_one_function_or_command_entry_keeps_the_others() {
        assert_eq!(
            listing(
                "PATH=; f() { :; }; g() { print g; }; unset 'functions[f]' 'functions[no]'
                 print ${(k)functions}; g
                 commands[tool]=/bin/tool; print $commands[tool]; hash; commands=(b /b); print ${(ok)commands}
                 unset 'commands[tool]' 'commands[no]'; print ${(k)commands}
                 setopt nomatch; unset 'options[nomatch]'; print $options[nomatch]"
            ),
            "g\ng\n/bin/tool\ntool=/bin/tool\nb tool\nb\noff\n"
        );
    }

    #[test]
    fn dirstack_is_the_directory_stack() {
        assert_eq!(
            listing(
                "dirs /a /b; print $dirstack; dirstack=(/c /d); dirstack+=(/e); dirstack[1]=/f
                 dirs -p | { read x; while read x; do print $x; done; }
                 f() { local dirstack=(/z); dirs /g; print $dirstack ${(t)dirstack}; }; f; print $dirstack
                 dirstack=/h; print $dirstack ${(t)dirstack}; dirstack=(); pushd -q .; print $#dirstack"
            ),
            "/a /b\n/f\n/d\n/e\n/z array-local\n/g\n/h array-hide-hideval-special\n1\n"
        );
    }

    #[test]
    fn nameddirs_reads_and_writes_named_directories() {
        assert_eq!(
            listing(
                "hash -d a=/x; nameddirs[b]=/y; nameddirs[b]+=/z; print -r -- ~b ${(okv)nameddirs}
                 nameddirs=(); nameddirs+=(c rel); print ${(okv)nameddirs}
                 unset 'nameddirs[a]' 'nameddirs[no]'; print ${(ok)nameddirs}
                 nameddirs=(d /w); hash -d; print ${nameddirs[(r)/w]} $+nameddirs[b]"
            ),
            "/y/z /x /y/z a b\n/x /y/z a b c rel\nb c\nd=/w\n/w 0\n"
        );
    }

    #[test]
    fn word_operator_and_builtin_specials_follow_disable() {
        assert_eq!(
            listing(
                "print $#reswords $#dis_reswords $+reswords[(r)in]; disable -r while time
                 print $#reswords $dis_reswords ${reswords[(I)while]}; enable -r while; print $dis_reswords
                 print -r -- $patchars / $dis_patchars; disable -p '*' '<'; print -r -- $#patchars / $dis_patchars
                 disable cd zstyle; print ${(kv)dis_builtins} $+builtins[cd] $+dis_builtins[print]
                 zmodload zsh/zutil; print $dis_builtins[zstyle]"
            ),
            "31 0 0\n29 time while 0\ntime\n| ~ ( ? * [ < ^ # ?( *( +( !( \\!( @( /\n13 / * <\n\
             cd defined zstyle undefined 0 0\ndefined\n"
        );
    }

    #[test]
    fn historywords_lists_the_words_of_earlier_events() {
        assert_eq!(
            listing(
                "print -s 'one  two' three; print -s last; print -rl -- $historywords; print $#historywords"
            ),
            "three\none  two\n2\n"
        );
    }

    #[test]
    fn an_unknown_feature_refuses_the_whole_request() {
        for request in [
            "b:unknown",
            "b:strftime b:unknown p:EPOCHSECONDS",
            "-b:unknown",
            "b:unknown b:other",
        ] {
            check(
                &format!(
                    "zmodload -F zsh/datetime {request}; print $?; zmodload -e zsh/datetime; print $?"
                ),
                0,
                "1\n1\n",
                &["zsh:1: module `zsh/datetime' has no such feature: `b:unknown'"],
            );
        }
        // A loaded module keeps the features it had.
        check(
            "zmodload -F zsh/datetime b:strftime
             zmodload -F zsh/datetime p:EPOCHSECONDS -b:strftime b:unknown; print $?
             zmodload -LF zsh/datetime; zmodload -lF zsh/datetime b:unknown; print $?",
            0,
            "1\nzmodload -F zsh/datetime b:strftime\n1\n",
            &[
                "module `zsh/datetime' has no such feature: `b:unknown'",
                "zmodload:3: module `zsh/datetime' has no such feature: `b:unknown'",
            ],
        );
    }

    #[test]
    fn unset_of_a_read_only_parameter_stops_the_list() {
        let error = &["read-only variable: x"];
        check("typeset -r x=1; unset x; print no", 1, "", error);
        check("typeset -r x=1; unset x y || print no", 1, "", error);
        check(
            "typeset -r x=1; eval 'unset x; print no'; print $? $x",
            0,
            "1 1\n",
            error,
        );
    }

    #[test]
    fn private_is_autoloaded_and_yields_to_a_function() {
        assert_eq!(
            listing(
                "zmodload -ab | { while read x; do [[ $x = private* ]] && print $x; done; }
                 zmodload -e zsh/param/private; print $? $builtins[private]; whence -w private
                 g() { print \"[$a]\"; }; f() { private a=(1 2); print $a; g; }; f
                 zmodload -LF zsh/param/private
                 private() { print -r -- $*; }; private k=v; f"
            ),
            "private (zsh/param/private)\n1 undefined\nprivate: builtin\n1 2\n[]\n\
             zmodload -F zsh/param/private b:private\nk=v\na=1 2\n\n[]\n"
        );
    }

    #[test]
    fn text_math_functions_see_their_quotes() {
        assert_eq!(
            listing(
                "zmodload zsh/example; y=q; f() { print -r -- \"[$1]\"; }; functions -Ms f 1 1 f
                 print $(( length(\"abc\") )) $(( length('a b') )) $(( length(\"$y\") )) $(( length(a b) )) $(( length(\"é\") ))
                 (( n = length(\"abc\") + \"1\" )); print $n; : $(( f(\"a $y\") )) $(( f(\\\"a) )) $(( f(\"$(print \"x  y\")\") ))"
            ),
            "5 5 3 3 4\n6\n[\"a q\"]\n[\\\"a]\n[\"x  y\"]\n"
        );
    }

    #[test]
    fn assigning_an_autoloaded_watch_ties_the_pair() {
        // V01zmodload "Autoload tied parameters".
        assert_eq!(
            listing("WATCH=foo:bar; typeset -p WATCH watch; zmodload -e zsh/watch; print $?"),
            "typeset -T WATCH watch=( foo bar )\ntypeset -aT WATCH watch=( foo bar )\n0\n"
        );
    }

    fn enabled(modules: &Modules, module: &str) -> BTreeSet<String> {
        features(module)
            .into_iter()
            .flatten()
            .filter(|spec| modules.enabled_in(module, spec))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn catalog_ids_and_builtin_dispatch_cover_all_bitset_words() {
        for &name in builtins::BUILTINS {
            let id = builtins::BuiltinId::lookup(name).unwrap();
            assert_eq!(id.module_feature(), None, "{name}");
            assert!(builtins::is_core_builtin(name));
        }
        for &name in builtins::DECLARATIONS {
            assert!(builtins::BuiltinId::lookup(name).is_none(), "{name}");
        }
        for (module, &(owner, list, implicit)) in CATALOG.iter().enumerate() {
            let mut modules = Modules::default();
            for (offset, &spec) in list.iter().enumerate() {
                let kind = spec.as_bytes()[0] as char;
                let name = &spec[2..];
                let expected = Some((module, INDEX.offsets[module] + offset));
                assert_eq!(feature(kind, name), expected, "{spec}");
                assert_eq!(modules.available(kind, name), implicit, "{spec}");
                if kind == 'b' {
                    let id = builtins::BuiltinId::lookup(name).unwrap();
                    assert_eq!(id.module_feature(), expected, "{spec}");
                    assert!(!builtins::is_core_builtin(name));
                }
            }
            assert!(modules.load(owner, true));
            for &spec in list {
                assert!(modules.enabled_in(owner, spec), "{spec}");
            }
            assert!(modules.unload(owner));
            for &spec in list {
                assert!(!modules.enabled_in(owner, spec), "{spec}");
            }
        }
    }

    #[test]
    fn autoload_override_detaches_and_returns_to_static_lookup() {
        let mut modules = Modules::default();
        modules.add_autoload('b', "zsh/stat", "zstyle", true, true);
        assert!(modules.has_extra_autoloads());
        let mut child = modules.clone();
        assert!(!child.resolve('b', "zstyle"));
        assert!(child.loaded.contains_key("zsh/stat"));
        assert!(!child.loaded.contains_key("zsh/zutil"));
        child.add_autoload('b', "zsh/zutil", "zstyle", true, true);
        assert!(!child.has_extra_autoloads());
        assert!(child.resolve('b', "zstyle"));
        assert!(modules.has_extra_autoloads());
        assert!(!modules.loaded.contains_key("zsh/stat"));
        assert!(modules.remove_autoload('b', "zstyle"));
        assert!(!modules.has_extra_autoloads());
        assert!(!modules.available('b', "zstyle"));
    }

    #[test]
    fn load_all_enables_varied_features() {
        let cases = [
            ("zsh/zle", 'b', "bindkey"),
            ("zsh/zutil", 'b', "zstyle"),
            ("zsh/datetime", 'p', "EPOCHSECONDS"),
            ("zsh/complete", 'c', "prefix"),
            ("zsh/zpty", 'b', "zpty"),
        ];
        for (module, kind, name) in cases {
            let mut modules = Modules::default();
            assert!(modules.load(module, true), "{module}");
            let feature = format!("{kind}:{name}");
            assert!(enabled(&modules, module).contains(&feature), "{feature}");
            assert!(modules.available(kind, name), "{feature}");
            assert!(modules.resolve(kind, name), "{feature}");
        }
    }

    #[test]
    fn load_without_all_enables_none_and_keeps_registered_stubs() {
        // zmodload -F zsh/zutil b:zformat; zstyle a b c: zsh's own autoloads
        // survive a partial load. zsh registers none for zselect.
        let cases = [
            ("zsh/zle", 'b', "bindkey", true),
            ("zsh/zselect", 'b', "zselect", false),
            ("zsh/zutil", 'b', "zformat", true),
        ];
        for (module, kind, name, stays) in cases {
            let mut modules = Modules::default();
            assert!(modules.load(module, false));
            assert!(modules.loaded.contains_key(module));
            assert!(enabled(&modules, module).is_empty(), "{module}");
            assert_eq!(modules.available(kind, name), stays, "{module}:{name}");
            assert_eq!(modules.resolve(kind, name), stays, "{module}:{name}");
            let feature = format!("{kind}:{name}");
            assert!(modules.set_feature_enabled(module, &feature, true));
            assert_eq!(enabled(&modules, module), BTreeSet::from([feature]));
            assert!(modules.available(kind, name));
            assert!(modules.resolve(kind, name));
        }
    }

    /// `zmodload -ab`, `-ac`, `-ap` and `-af` of zsh 5.9.3 in a new shell.
    #[test]
    fn a_new_shell_registers_the_autoloads_of_zsh_5_9_3() {
        let expected = [
            ("zsh/compctl", "b:compcall b:compctl"),
            (
                "zsh/complete",
                "b:compadd b:compset c:after c:between c:prefix c:suffix",
            ),
            (
                "zsh/computil",
                "b:comparguments b:compdescribe b:compfiles b:compgroups b:compquote \
                 b:comptags b:comptry b:compvalues",
            ),
            ("zsh/param/private", "b:private"),
            (
                "zsh/parameter",
                "p:aliases p:builtins p:commands p:dirstack p:dis_aliases p:dis_builtins \
                 p:dis_functions p:dis_functions_source p:dis_galiases p:dis_patchars \
                 p:dis_reswords p:dis_saliases p:funcfiletrace p:funcsourcetrace p:funcstack \
                 p:functions p:functions_source p:functrace p:galiases p:history \
                 p:historywords p:jobdirs p:jobstates p:jobtexts p:modules p:nameddirs \
                 p:options p:parameters p:patchars p:reswords p:saliases p:userdirs \
                 p:usergroups",
            ),
            ("zsh/rlimits", "b:limit b:ulimit b:unlimit"),
            ("zsh/sched", "b:sched p:zsh_scheduled_events"),
            ("zsh/termcap", "b:echotc p:termcap"),
            ("zsh/terminfo", "b:echoti p:terminfo"),
            ("zsh/watch", "b:log p:WATCH p:watch"),
            ("zsh/zle", "b:bindkey b:vared b:zle"),
            ("zsh/zleparameter", "p:keymaps p:widgets"),
            ("zsh/zutil", "b:zformat b:zparseopts b:zregexparse b:zstyle"),
        ];
        let expected: String = expected
            .iter()
            .map(|(module, features)| format!("zmodload -Fa {module} {features}\n"))
            .collect();
        assert_eq!(listing("PATH=; zmodload -LaF"), expected);
    }

    /// A name such as getcap belongs to the system until zmodload runs.
    #[test]
    fn unregistered_module_features_wait_for_zmodload() {
        for (module, name) in [
            #[cfg(any(windows, target_os = "linux"))]
            ("zsh/cap", "getcap"),
            ("zsh/clone", "clone"),
            ("zsh/datetime", "strftime"),
            ("zsh/debug", "mem"),
            ("zsh/net/tcp", "ztcp"),
            ("zsh/sleep", "sleep"),
            ("zsh/zpty", "zpty"),
            ("zsh/zselect", "zselect"),
        ] {
            assert_eq!(
                listing(&format!(
                    "PATH=; whence -w {name}; print ${{+builtins[{name}]}}
                     zmodload -e {module} || zmodload {module}; whence -w {name}
                     zmodload -u {module}; whence -w {name}; :"
                )),
                format!("{name}: none\n0\n{name}: builtin\n{name}: none\n"),
            );
        }
        check(
            "PATH=; zselect -t 0; print $?",
            0,
            "127\n",
            &["command not found: zselect"],
        );
        check(
            "print -r -- \"$EPOCHSECONDS$langinfo\" ${+EPOCHSECONDS} ${+sysparams} ${+errnos}",
            0,
            " 0 0 0\n",
            &[],
        );
        // =~ loads what it needs, that condition alone.
        check(
            "[[ ab =~ b ]]; print $?; zmodload -FL; [[ a -pcre-match a ]]; print no",
            2,
            "0\nzmodload -F zsh/regex C:regex-match\n",
            &["unknown condition: -pcre-match"],
        );
    }

    #[test]
    fn disable_then_unload_restores_autoload() {
        let cases = [
            ("zsh/zutil", 'b', "zstyle"),
            ("zsh/sched", 'b', "sched"),
            ("zsh/zle", 'b', "vared"),
        ];
        for (module, kind, name) in cases {
            let mut modules = Modules::default();
            assert!(modules.load(module, true));
            let feature = format!("{kind}:{name}");
            assert!(modules.set_feature_enabled(module, &feature, false));
            assert!(!enabled(&modules, module).contains(&feature));
            assert!(!modules.available(kind, name), "{feature}");
            assert!(!modules.resolve(kind, name), "{feature}");
            assert!(modules.unload(module));
            assert!(!modules.loaded.contains_key(module));
            assert!(modules.available(kind, name), "{feature} after unload");
            assert!(modules.resolve(kind, name), "{feature} after unload");
            assert!(enabled(&modules, module).contains(&feature));
        }
    }

    #[test]
    fn dependencies_load_all_even_when_main_loads_without_features() {
        let mut modules = Modules::default();
        assert!(modules.load("zsh/zftp", false));
        assert!(enabled(&modules, "zsh/net/tcp").contains("b:ztcp"));
        assert!(modules.available('b', "ztcp"));
        assert!(enabled(&modules, "zsh/zftp").is_empty());
        assert!(!modules.available('b', "zftp"));
        assert!(modules.set_feature_enabled("zsh/zftp", "b:zftp", true));
        assert!(modules.available('b', "zftp"));
        let mut modules = Modules::default();
        assert!(modules.load("zsh/computil", false));
        assert!(enabled(&modules, "zsh/complete").contains("b:compadd"));
        assert!(enabled(&modules, "zsh/complete").contains("c:prefix"));
        assert!(modules.available('b', "compadd"));
        assert!(enabled(&modules, "zsh/computil").is_empty());
        assert!(modules.available('b', "compdescribe"));
        assert!(modules.set_feature_enabled("zsh/computil", "b:compdescribe", true));
        assert!(modules.available('b', "compdescribe"));
    }

    #[test]
    fn unknown_modules_fail_every_transition() {
        let unknowns = ["zsh/nonexistent", "zsh/doesnotexist", "foo/bar", "zsh/zle2"];
        for module in unknowns {
            let mut modules = Modules::default();
            assert!(!modules.load(module, true), "{module}");
            assert!(!modules.load(module, false), "{module}");
            assert!(!modules.loaded.contains_key(module), "{module}");
            assert!(!modules.unload(module), "{module}");
            assert!(
                !modules.set_feature_enabled(module, "b:whatever", true),
                "{module}"
            );
            assert!(
                !modules.set_feature_enabled(module, "b:whatever", false),
                "{module}"
            );
        }
    }

    #[test]
    fn unknown_features_fail_without_changing_enabled_set() {
        let cases = [
            ("zsh/zle", "b:nosuchbuiltin"),
            ("zsh/zutil", "b:nosuchstyle"),
            ("zsh/datetime", "p:NOSUCHPARAM"),
            ("zsh/complete", "c:nosuchcond"),
        ];
        for (module, feature) in cases {
            let mut modules = Modules::default();
            assert!(modules.load(module, false));
            assert!(
                !modules.set_feature_enabled(module, feature, true),
                "{feature}"
            );
            assert!(
                !modules.set_feature_enabled(module, feature, false),
                "{feature}"
            );
            assert!(enabled(&modules, module).is_empty(), "{feature}");
        }
    }

    #[test]
    fn autoload_add_remove_and_excluded_defaults() {
        let mut modules = Modules::default();
        assert!(!modules.available('f', "sqrt"));
        assert!(!modules.resolve('f', "sqrt"));
        modules.add_autoload('f', "zsh/mathfunc", "sqrt", true, true);
        assert!(modules.available('f', "sqrt"));
        assert!(modules.resolve('f', "sqrt"));
        assert!(enabled(&modules, "zsh/mathfunc").contains("f:sqrt"));
        assert!(modules.remove_autoload('f', "sqrt"));
        assert!(modules.available('f', "sqrt"));
        assert!(modules.unload("zsh/mathfunc"));
        assert!(!modules.available('f', "sqrt"));
        assert!(!modules.resolve('f', "sqrt"));
        assert!(!modules.remove_autoload('f', "sqrt"));
        assert!(!modules.remove_autoload('b', "nosuchbuiltinxyz"));
    }

    #[test]
    fn excluded_modules_can_be_autoloaded_explicitly() {
        let cases = [
            ("zsh/stat", 'b', "zstat"),
            (files::NAME, 'b', "mkdir"),
            (files::NAME, 'b', "zf_mkdir"),
        ];
        for (module, kind, name) in cases {
            let mut modules = Modules::default();
            assert!(!modules.available(kind, name), "{name}");
            modules.add_autoload(kind, module, name, true, true);
            assert!(modules.available(kind, name), "{name}");
            assert!(modules.resolve(kind, name), "{name}");
            assert!(enabled(&modules, module).contains(&format!("{kind}:{name}")));
        }
    }

    #[test]
    fn parameter_disable_uses_up_the_autoload_until_reenabled() {
        let mut modules = Modules::default();
        assert!(modules.load("zsh/parameter", false));
        assert!(modules.available('p', "parameters"));
        assert!(modules.resolve('p', "parameters"));
        assert!(enabled(&modules, "zsh/parameter").contains("p:parameters"));
        assert!(modules.set_feature_enabled("zsh/parameter", "p:parameters", false));
        assert!(!modules.available('p', "parameters"));
        assert!(!modules.resolve('p', "parameters"));
        assert!(modules.set_feature_enabled("zsh/parameter", "p:parameters", true));
        assert!(modules.available('p', "parameters"));
        // Disabling what was never enabled leaves the autoload.
        assert!(modules.set_feature_enabled("zsh/parameter", "p:options", false));
        assert!(modules.available('p', "options"));
        assert!(modules.available('p', "parameters"));
    }

    #[test]
    fn removed_parameter_autoload_can_be_added_again() {
        let mut modules = Modules::default();
        assert!(modules.load("zsh/parameter", false));
        assert!(modules.remove_autoload('p', "builtins"));
        assert!(!modules.available('p', "builtins"));
        modules.add_autoload('p', "zsh/parameter", "builtins", true, true);
        assert!(modules.available('p', "builtins"));
        assert!(modules.resolve('p', "builtins"));
    }

    #[test]
    fn builtin_state_follows_load_enable_and_unload() {
        let mut modules = Modules::default();
        assert_eq!(modules.builtin_state("bindkey"), Some("undefined"));
        assert!(modules.load("zsh/zle", true));
        assert_eq!(modules.builtin_state("bindkey"), Some("defined"));
        assert!(modules.unload("zsh/zle"));
        assert_eq!(modules.builtin_state("bindkey"), Some("undefined"));
        assert!(modules.load("zsh/zle", false));
        assert_eq!(modules.builtin_state("bindkey"), Some("undefined"));
        assert!(modules.set_feature_enabled("zsh/zle", "b:bindkey", true));
        assert_eq!(modules.builtin_state("bindkey"), Some("defined"));
        let mut modules = Modules::default();
        assert_eq!(modules.builtin_state("zpty"), None);
        assert!(modules.load("zsh/zpty", true));
        assert_eq!(modules.builtin_state("zpty"), Some("defined"));
        assert!(modules.unload("zsh/zpty"));
        assert_eq!(modules.builtin_state("zpty"), None);
        assert!(!modules.available('b', "zpty"));
    }

    #[test]
    fn unload_reports_whether_module_was_loaded() {
        let mut modules = Modules::default();
        assert!(!modules.unload("zsh/zle"));
        assert!(modules.load("zsh/zle", true));
        assert!(modules.unload("zsh/zle"));
        assert!(!modules.unload("zsh/zle"));
        assert!(!modules.unload("zsh/nosuchmodule"));
    }
}

#[cfg(test)]
#[path = "tests/b07emulate_v04features.rs"]
mod b07emulate_v04features;
