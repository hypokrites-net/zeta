// zmodload follows the feature and dependency model of Src/module.c.
// Copyright (c) 1996-1997 Zoltan Hidvegi. See LICENSE.md.
use super::*;
use std::collections::BTreeSet;

// Sorted by module name for binary search and zmodload listings. The last
// field selects implicit autoloads. Keep feature order for zmodload -lF.
const CATALOG: &[(&str, &[&str], bool)] = &[
    (
        "zsh/attr",
        &["b:zgetattr", "b:zsetattr", "b:zdelattr", "b:zlistattr"],
        true,
    ),
    #[cfg(any(windows, target_os = "linux"))]
    ("zsh/cap", &["b:cap", "b:getcap", "b:setcap"], true),
    ("zsh/clone", &["b:clone"], true),
    ("zsh/compctl", &["b:compctl", "b:compcall"], true),
    (
        "zsh/complete",
        &[
            "b:compadd",
            "b:compset",
            "c:prefix",
            "c:suffix",
            "c:between",
            "c:after",
        ],
        true,
    ),
    ("zsh/complist", &[], true),
    (
        "zsh/computil",
        &[
            "b:compdescribe",
            "b:comparguments",
            "b:compvalues",
            "b:compquote",
            "b:comptags",
            "b:comptry",
            "b:compfiles",
            "b:compgroups",
        ],
        true,
    ),
    (
        "zsh/curses",
        &[
            "b:zcurses",
            "p:ZCURSES_WINDOWS",
            "p:ZCURSES_ATTRS",
            "p:zcurses_windows",
            "p:zcurses_attrs",
        ],
        true,
    ),
    (
        "zsh/datetime",
        &[
            "b:strftime",
            "p:EPOCHSECONDS",
            "p:EPOCHREALTIME",
            "p:epochtime",
        ],
        true,
    ),
    (
        "zsh/db/gdbm",
        &["b:ztie", "b:zuntie", "b:zgdbmpath", "p:zgdbm_tied"],
        true,
    ),
    ("zsh/debug", &["b:hashinfo", "b:mem", "b:patdebug"], true),
    ("zsh/deltochar", &[], true),
    (
        "zsh/example",
        &[
            "b:example",
            "p:exint",
            "p:exarr",
            "p:exstr",
            "c:len",
            "C:ex",
        ],
        true,
    ),
    (files::NAME, files::FEATURES, false),
    (
        "zsh/hlgroup",
        &["p:.zle.hlgroups", "p:.zle.esc", "p:.zle.sgr"],
        true,
    ),
    ("zsh/langinfo", &["p:langinfo"], true),
    ("zsh/main", &[], true),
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
            "f:exp",
            "f:expm1",
            "f:fabs",
            "f:float",
            "f:floor",
            "f:fmod",
            "f:gamma",
            "f:hypot",
            "f:int",
            "f:isinf",
            "f:isnan",
            "f:ldexp",
            "f:lgamma",
            "f:log",
            "f:log10",
            "f:log1p",
            "f:log2",
            "f:rand48",
            "f:rint",
            "f:sin",
            "f:sinh",
            "f:sqrt",
            "f:tan",
            "f:tanh",
        ],
        false,
    ),
    ("zsh/nearcolor", &[], true),
    ("zsh/net/socket", &["b:zsocket"], true),
    ("zsh/net/tcp", &["b:ztcp"], true),
    ("zsh/param/private", &["b:private"], false),
    (
        "zsh/parameter",
        &[
            "p:parameters",
            "p:commands",
            "p:functions",
            "p:functions_source",
            "p:funcstack",
            "p:functrace",
            "p:funcsourcetrace",
            "p:funcfiletrace",
            "p:builtins",
            "p:options",
            "p:modules",
            "p:history",
            "p:aliases",
            "p:jobstates",
            "p:jobtexts",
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
        true,
    ),
    ("zsh/regex", &["C:regex-match"], true),
    #[cfg(any(windows, target_os = "linux"))]
    ("zsh/rlimits", &["b:ulimit", "b:limit", "b:unlimit"], true),
    ("zsh/sched", &["b:sched"], true),
    (sleep::NAME, sleep::FEATURES, true),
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
        true,
    ),
    ("zsh/termcap", &["b:echotc", "p:termcap"], true),
    ("zsh/terminfo", &["p:terminfo", "b:echoti"], true),
    (
        "zsh/watch",
        &["b:log", "p:watch", "p:WATCH", "p:WATCHFMT", "p:LOGCHECK"],
        true,
    ),
    (
        "zsh/zftp",
        &[
            "b:zftp",
            "p:ZFTP_HOST",
            "p:ZFTP_PORT",
            "p:ZFTP_IP",
            "p:ZFTP_SYSTEM",
            "p:ZFTP_USER",
            "p:ZFTP_ACCOUNT",
            "p:ZFTP_PWD",
            "p:ZFTP_TYPE",
            "p:ZFTP_MODE",
            "p:ZFTP_SESSION",
            "p:ZFTP_CODE",
            "p:ZFTP_REPLY",
            "p:ZFTP_TMOUT",
            "p:ZFTP_VERBOSE",
            "p:ZFTP_PREFS",
            "p:ZFTP_FILE",
            "p:ZFTP_TRANSFER",
            "p:ZFTP_COUNT",
            "p:ZFTP_SIZE",
        ],
        true,
    ),
    ("zsh/zle", &["b:bindkey", "b:vared", "b:zle"], true),
    ("zsh/zleparameter", &["p:widgets", "p:keymaps"], true),
    ("zsh/zprof", &["b:zprof"], true),
    ("zsh/zpty", &["b:zpty"], true),
    ("zsh/zselect", &["b:zselect"], true),
    (
        "zsh/zutil",
        &["b:zformat", "b:zstyle", "b:zregexparse", "b:zparseopts"],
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

#[derive(Clone, Copy)]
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

// Features of an implicitly autoloaded module that get no stub of their
// own. The zsh builds this follows list no systell math function under
// `zmodload -af`, so it is there only once zsh/system is loaded.
const NOT_IMPLICIT: &str = "f:systell";

const fn same(a: &str, b: &str) -> bool {
    !before(a, b) && !before(b, a)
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
            index.defaults.set(id, auto && !same(spec, NOT_IMPLICIT));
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

fn feature(kind: char, name: &str) -> Option<(usize, usize)> {
    let pos = INDEX
        .by_name
        .binary_search_by(|&(spec, _, _)| {
            (spec.as_bytes()[0] as char, &spec[2..]).cmp(&(kind, name))
        })
        .ok()?;
    let (_, module, id) = INDEX.by_name[pos];
    Some((module, id))
}

pub(crate) fn module_id(name: &str) -> Option<usize> {
    CATALOG.binary_search_by_key(&name, |m| m.0).ok()
}

fn features(name: &str) -> Option<impl Iterator<Item = &'static str> + Clone> {
    Some(CATALOG[module_id(name)?].1.iter().copied())
}

#[derive(Clone, Copy)]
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

fn dependency(name: &str) -> Option<&'static str> {
    match name {
        "zsh/zftp" => Some("zsh/net/tcp"),
        "zsh/computil" | "zsh/complist" => Some("zsh/complete"),
        "zsh/complete" | "zsh/zleparameter" | "zsh/deltochar" => Some("zsh/zle"),
        _ => None,
    }
}
fn derived_autoload_name(module: &str) -> String {
    module
        .strip_prefix("zsh/")
        .unwrap_or(module)
        .replace('/', "_")
}
// Most implicit load=no stubs stay hidden until first use. stat has no
// implicit stubs, so any pending entry for it came from zmodload -ab.
fn visible_before_load(module: &str) -> bool {
    matches!(
        module,
        stat::NAME
            | "zsh/compctl"
            | "zsh/complete"
            | "zsh/complist"
            | "zsh/computil"
            | "zsh/hlgroup"
            | "zsh/parameter"
            | "zsh/param/private"
            | "zsh/rlimits"
            | "zsh/sched"
            | "zsh/termcap"
            | "zsh/terminfo"
            | "zsh/watch"
            | "zsh/zle"
            | "zsh/zleparameter"
            | "zsh/zutil"
    )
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
    autoload: FeatureSet,
    dependencies: Arc<BTreeMap<String, BTreeSet<String>>>,
    // User registrations with no catalog entry or a different owner.
    extra: Option<Arc<BTreeMap<String, usize>>>,
    // zsh/parameter may also install a non-catalog stub on demand.
    extra_enabled: Arc<BTreeSet<String>>,
    shadowed_autoloads: Arc<BTreeSet<String>>,
}
impl Default for Modules {
    fn default() -> Self {
        Self {
            pcre: None,
            loaded: Loaded(1 << module_id("zsh/main").unwrap()),
            enabled: FeatureSet::EMPTY,
            dependencies: Arc::default(),
            autoload: INDEX.defaults,
            extra: None,
            extra_enabled: Arc::default(),
            shadowed_autoloads: Arc::default(),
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
    fn load(&mut self, name: &str, all: bool) -> bool {
        let Some(module) = module_id(name) else {
            return false;
        };
        // Resolve the graph before changing any loaded features.
        if !self.dependencies.is_empty() {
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
                    pending.extend(
                        dependency(m)
                            .into_iter()
                            .chain(
                                self.dependencies
                                    .get(m)
                                    .into_iter()
                                    .flatten()
                                    .map(String::as_str),
                            )
                            .map(|d| (d, false)),
                    );
                }
            }
            for m in ordered {
                if m != module && !self.loaded.has(m) {
                    self.activate(m, true);
                }
            }
        } else if let Some(dep) = dependency(name)
            && !self.loaded.contains_key(dep)
        {
            self.load(dep, true);
        }
        self.activate(module, all);
        true
    }

    fn activate(&mut self, module: usize, all: bool) {
        self.loaded.0 |= 1 << module;
        if all {
            for id in INDEX.offsets[module]..INDEX.offsets[module + 1] {
                self.enabled.set(id, true);
            }
        }
    }

    fn registered(&self, spec: &str, known: Option<(usize, usize)>) -> Option<usize> {
        if self.shadowed_autoloads.contains(spec) {
            return None;
        }
        if let Some((module, id)) = known
            && self.autoload.has(id)
        {
            return Some(module);
        }
        self.extra.as_ref()?.get(spec).copied()
    }

    fn lookup(
        &self,
        kind: char,
        name: &str,
        known: Option<(usize, usize)>,
    ) -> (bool, Option<usize>) {
        if self.extra.is_none()
            && self.extra_enabled.is_empty()
            && self.shadowed_autoloads.is_empty()
        {
            return known.map_or((false, None), |(module, id)| {
                (
                    self.enabled.has(id),
                    self.autoload.has(id).then_some(module),
                )
            });
        }
        let owned;
        let spec = if let Some((module, id)) = known {
            CATALOG[module].1[id - INDEX.offsets[module]]
        } else if self.extra.is_some() || !self.extra_enabled.is_empty() {
            owned = format!("{kind}:{name}");
            &owned
        } else {
            return (false, None);
        };
        let enabled =
            known.is_some_and(|(_, id)| self.enabled.has(id)) || self.extra_enabled.contains(spec);
        (enabled, self.registered(spec, known))
    }

    pub fn available(&self, kind: char, name: &str) -> bool {
        let (enabled, owner) = self.lookup(kind, name, feature(kind, name));
        enabled || owner.is_some_and(|m| !self.loaded.has(m) || CATALOG[m].0 == "zsh/parameter")
    }

    pub fn resolve(&mut self, kind: char, name: &str) -> bool {
        self.resolve_feature(kind, name, feature(kind, name))
    }

    pub(super) fn resolve_feature(
        &mut self,
        kind: char,
        name: &str,
        known: Option<(usize, usize)>,
    ) -> bool {
        let (enabled, owner) = self.lookup(kind, name, known);
        let Some(module) = owner else { return enabled };
        let module_name = CATALOG[module].0;
        if !self.loaded.has(module) {
            self.load(module_name, true);
            return enabled || known.is_some_and(|(_, id)| self.enabled.has(id));
        }
        if !enabled && module_name == "zsh/parameter" {
            // Loading parameter without features leaves its stubs available.
            if let Some((m, id)) = known
                && m == module
            {
                self.enabled.set(id, true);
            } else {
                Arc::make_mut(&mut self.extra_enabled).insert(format!("{kind}:{name}"));
            }
            return true;
        }
        enabled
    }

    pub fn builtin_state(&self, name: &str) -> Option<&'static str> {
        let (enabled, owner) = self.lookup('b', name, feature('b', name));
        if enabled {
            return Some("defined");
        }
        owner
            .filter(|&m| !self.loaded.has(m) && visible_before_load(CATALOG[m].0))
            .map(|_| "undefined")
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
            .chain(self.extra_enabled.iter().map(String::as_str))
            .filter_map(|f| f.strip_prefix("b:"))
            .filter(|n| self.builtin_state(n).is_some())
    }

    fn registrations(&self) -> BTreeMap<&str, &'static str> {
        let mut stubs: BTreeMap<_, _> = INDEX
            .by_name
            .iter()
            .filter(|&&(_, _, id)| self.autoload.has(id))
            .map(|&(spec, module, _)| (spec, CATALOG[module].0))
            .collect();
        if let Some(extra) = &self.extra {
            stubs.extend(extra.iter().map(|(spec, &m)| (spec.as_str(), CATALOG[m].0)));
        }
        stubs
    }

    pub fn unload(&mut self, name: &str) -> bool {
        let Some(m) = module_id(name).filter(|&m| self.loaded.has(m)) else {
            return false;
        };
        self.loaded.0 &= !(1 << m);
        for id in INDEX.offsets[m]..INDEX.offsets[m + 1] {
            self.enabled.set(id, false);
        }
        if name == "zsh/parameter" && !self.extra_enabled.is_empty() {
            self.extra_enabled = Arc::default();
        }
        true
    }

    /// systell reads a descriptor, so arithmetic then needs the command's fds.
    pub(super) fn systell_enabled(&self) -> bool {
        const SYSTELL: usize = builtin_feature("f:systell").1;
        self.enabled.has(SYSTELL)
    }

    pub fn has_extra_autoloads(&self) -> bool {
        self.extra.is_some()
    }

    pub fn add_autoload(&mut self, kind: char, module: &str, name: &str) -> bool {
        let Some(m) = module_id(module) else {
            return false;
        };
        self.remove_autoload(kind, name);
        if let Some((owner, id)) = feature(kind, name)
            && owner == m
        {
            self.autoload.set(id, true);
        } else {
            Arc::make_mut(self.extra.get_or_insert_with(Arc::default))
                .insert(format!("{kind}:{name}"), m);
        }
        true
    }

    pub fn remove_autoload(&mut self, kind: char, name: &str) -> bool {
        let spec = format!("{kind}:{name}");
        Arc::make_mut(&mut self.shadowed_autoloads).remove(&spec);
        if let Some((_, id)) = feature(kind, name)
            && self.autoload.has(id)
        {
            self.autoload.set(id, false);
            return true;
        }
        let Some(extra) = self.extra.as_mut() else {
            return false;
        };
        let removed = Arc::make_mut(extra).remove(&spec).is_some();
        if extra.is_empty() {
            self.extra = None;
        }
        removed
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
        if module == "zsh/parameter" && self.extra_enabled.contains(spec) {
            return true;
        }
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
        self.enabled.set(INDEX.offsets[m] + offset, enabled);
        if module == "zsh/parameter" {
            if enabled {
                Arc::make_mut(&mut self.shadowed_autoloads).remove(spec);
            } else {
                Arc::make_mut(&mut self.shadowed_autoloads).insert(spec.into());
            }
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
pub(super) use services::{fixed_zone, format_time};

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

impl Shell<'_> {
    pub(super) fn zmodload(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let loaded = self.modules.loaded.contains_key("zsh/complist");
        let result = self.zmodload_features(args, fds);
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
            if flags == "-" {
                break;
            }
            for f in flags.chars() {
                if !"dlLuisabcpfFeP".contains(f) {
                    return Err(Fault::error(format!("bad option: {f}")));
                }
                if f == 'P' {
                    let Some((&p, next)) = rest.split_first() else {
                        return Err(Fault::error("missing parameter name"));
                    };
                    dest = Some(p);
                    rest = next;
                }
                opts.push(f);
            }
        }
        let opt = |c| opts.contains(c);
        let mut out = platform::file(fds, 1)?;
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
        if opt('a') || opts.contains(['b', 'c', 'p', 'f']) {
            let kind = opts.chars().find(|c| "bcpf".contains(*c)).unwrap_or('b');
            let label = match kind {
                'b' => "builtin",
                'c' => "condition",
                'f' => "math function",
                _ => "parameter",
            };
            if rest.is_empty() {
                let prefix = format!("{kind}:");
                for (feature, module) in self.modules.registrations() {
                    if (!self.modules.loaded.contains_key(module)
                        || (module == "zsh/parameter" && !self.modules.enabled_in(module, feature)))
                        && !self.modules.shadowed_autoloads.contains(feature)
                        && let Some(name) = feature.strip_prefix(&prefix)
                    {
                        if opt('L') {
                            write!(out, "zmodload -a{kind} {module}")?;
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
                            writeln!(out, "{name} ({module})")?;
                        }
                    }
                }
                return Ok(0);
            }
            if opt('u') {
                for &name in rest {
                    if !self.modules.remove_autoload(kind, name) {
                        if opt('i') {
                            continue;
                        }
                        if opt('s') {
                            return Ok(1);
                        }
                        return Err(Fault::error(format!("{name}: no such {label}")));
                    }
                }
            } else {
                let module = rest[0];
                if features(module).is_none() {
                    if opt('s') {
                        return Ok(1);
                    }
                    return Err(Fault::error(format!("failed to load module: {module}")));
                }
                if rest.len() == 1 {
                    let name = if kind == 'b' {
                        module.to_owned()
                    } else {
                        derived_autoload_name(module)
                    };
                    self.modules.add_autoload(kind, module, &name);
                } else {
                    for &name in &rest[1..] {
                        self.modules.add_autoload(kind, module, name);
                    }
                }
            }
            return Ok(0);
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
                return Err(Fault::error("module name required"));
            };
            let Some(catalog) = features(module) else {
                if opt('e') || opt('s') {
                    return Ok(1);
                }
                return Err(Fault::error(format!("failed to load module: {module}")));
            };
            if opt('e') || opt('l') || opt('L') {
                if !self.modules.loaded.contains_key(module) {
                    if opt('e') || opt('s') {
                        return Ok(1);
                    }
                    return Err(Fault::error(format!("failed to load module: {module}")));
                };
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
                        if opt('s') {
                            return Ok(2);
                        }
                        let mut fault = Fault::error(format!("no such feature: {f}"));
                        fault.code = 2;
                        return Err(fault);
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
                if self.modules.load(module, false) && !was_loaded {
                    self.note_module_loaded(module);
                }
                let mut status = 0;
                for w in wanted {
                    let f = w.trim_start_matches(['+', '-']);
                    if !catalog.clone().any(|x| x == f) {
                        status = 2;
                        if !opt('s')
                            && let Ok(mut err) = platform::file(fds, 2)
                        {
                            let _ = writeln!(err, "{}: no such feature: {}", self.name, f);
                        }
                        continue;
                    }
                    let enable = !w.starts_with('-');
                    if enable
                        && !self.modules.enabled_in(module, f)
                        && self.local_blocks_module_parameter(module, f, fds)
                    {
                        status = 2;
                        continue;
                    }
                    self.modules.set_feature_enabled(module, f, enable);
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
        for &module in rest {
            if opt('e') {
                status |= i32::from(!self.modules.loaded.contains_key(module));
            } else if opt('u') {
                if module == "zsh/main"
                    || module == "zsh/param/private"
                        && self
                            .scopes
                            .iter()
                            .any(|scope| scope.values().any(|saved| saved.private))
                    || self.modules.loaded.keys().any(|n| {
                        dependency(n) == Some(module)
                            || self
                                .modules
                                .dependencies
                                .get(n)
                                .is_some_and(|deps| deps.contains(module))
                    })
                {
                    return Err(Fault::error(format!("module in use: {module}")));
                }
                let removed = self.modules.unload(module);
                if !removed && !opt('i') {
                    if opt('s') {
                        status = 1;
                        continue;
                    }
                    return Err(Fault::error(format!("no such module: {module}")));
                }
                if removed {
                    self.note_module_unloaded(module);
                }
                // An occupied parameter name prevents installation of its autoload stub.
                // Keep the registration so a later unload can try again.
                let state = &mut *self.state;
                let mut shadowed = state.modules.shadowed_autoloads.clone();
                for (feature, owner) in state.modules.registrations() {
                    if owner == module
                        && let Some(name) = feature.strip_prefix("p:")
                    {
                        if state.variables.contains_key(name)
                            || state.environment.get(name).is_some()
                        {
                            Arc::make_mut(&mut shadowed).insert(feature.to_owned());
                        } else {
                            Arc::make_mut(&mut shadowed).remove(feature);
                        }
                    }
                }
                state.modules.shadowed_autoloads = shadowed;
                if module == "zsh/zutil" {
                    self.styles.clear();
                }
                if module == "zsh/hlgroup" {
                    self.hlgroups.clear();
                }
            } else {
                let was_loaded = self.modules.loaded.contains_key(module);
                if self.modules.load(module, true) {
                    if !was_loaded {
                        self.note_module_loaded(module);
                        for f in features(module).into_iter().flatten() {
                            if self.local_blocks_module_parameter(module, f, fds) {
                                self.modules.set_feature_enabled(module, f, false);
                                status = 2;
                            }
                        }
                    }
                } else if !opt('s') {
                    return Err(Fault::error(format!("failed to load module: {module}")));
                } else {
                    status = 1;
                }
            }
        }
        Ok(status)
    }

    /// zsh's checkaddparam: a module parameter is not added over a local of that name.
    fn local_blocks_module_parameter(
        &mut self,
        module: &str,
        feature: &str,
        fds: &Descriptors,
    ) -> bool {
        let Some(name) = feature.strip_prefix("p:") else {
            return false;
        };
        if !self.scopes.iter().any(|scope| scope.contains_key(name)) {
            return false;
        }
        let owner = module_id(module).map(|m| CATALOG[m].0);
        for (builtin, message) in [
            (
                None,
                format!("Can't add module parameter `{name}': local parameter exists"),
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
            "zsh/curses" => self.modules.curses = Arc::default(),
            "zsh/sched" => self.sched_events.clear(),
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
                "zmodload -F zsh/terminfo p:terminfo b:echoti\n",
                "zmodload -F zsh/datetime p:epochtime\n",
                "zmodload -F zsh/terminfo\n",
                "zmodload -F zsh/datetime -b:strftime -p:EPOCHSECONDS -p:EPOCHREALTIME +p:epochtime\n",
                "zmodload -F zsh/terminfo -p:terminfo -b:echoti\n",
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
                              zmodload -ab zsh/stat
                              zmodload -La
                              zmodload zsh/stat
                              zmodload -La
                              zmodload -u zsh/stat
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
                "zmodload -ab zsh/stat",
                "zmodload -ab zsh/stat zstat",
                "zmodload -ab zsh/stat 'two words'",
                "zmodload -ab zsh/stat",
            ]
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
                let implicit = implicit && spec != NOT_IMPLICIT;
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
        assert!(modules.add_autoload('b', "zsh/stat", "zstyle"));
        assert!(modules.has_extra_autoloads());
        let mut child = modules.clone();
        assert!(!child.resolve('b', "zstyle"));
        assert!(child.loaded.contains_key("zsh/stat"));
        assert!(!child.loaded.contains_key("zsh/zutil"));
        assert!(child.add_autoload('b', "zsh/zutil", "zstyle"));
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
    fn load_without_all_enables_none_until_feature_enabled() {
        let cases = [
            ("zsh/zle", 'b', "bindkey"),
            ("zsh/zselect", 'b', "zselect"),
            ("zsh/zutil", 'b', "zformat"),
        ];
        for (module, kind, name) in cases {
            let mut modules = Modules::default();
            assert!(modules.load(module, false));
            assert!(modules.loaded.contains_key(module));
            assert!(enabled(&modules, module).is_empty(), "{module}");
            assert!(!modules.available(kind, name), "{module}:{name}");
            assert!(!modules.resolve(kind, name), "{module}:{name}");
            let feature = format!("{kind}:{name}");
            assert!(modules.set_feature_enabled(module, &feature, true));
            assert!(enabled(&modules, module).contains(&feature));
            assert!(modules.available(kind, name));
            assert!(modules.resolve(kind, name));
        }
    }

    #[test]
    fn disable_then_unload_restores_autoload() {
        let cases = [
            ("zsh/zpty", 'b', "zpty"),
            ("zsh/zselect", 'b', "zselect"),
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
        assert!(!modules.available('b', "compdescribe"));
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
            assert!(!modules.add_autoload('b', module, "whatever"), "{module}");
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
        assert!(modules.add_autoload('f', "zsh/mathfunc", "sqrt"));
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
            ("zsh/param/private", 'b', "private"),
        ];
        for (module, kind, name) in cases {
            let mut modules = Modules::default();
            assert!(!modules.available(kind, name), "{name}");
            assert!(modules.add_autoload(kind, module, name), "{name}");
            assert!(modules.available(kind, name), "{name}");
            assert!(modules.resolve(kind, name), "{name}");
            assert!(enabled(&modules, module).contains(&format!("{kind}:{name}")));
        }
    }

    #[test]
    fn parameter_disable_shadows_autoload_until_reenabled() {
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
        assert!(modules.set_feature_enabled("zsh/parameter", "p:options", false));
        assert!(!modules.available('p', "options"));
        assert!(modules.available('p', "parameters"));
    }

    #[test]
    fn remove_autoload_clears_shadowed_parameter_stub() {
        let mut modules = Modules::default();
        assert!(modules.load("zsh/parameter", false));
        assert!(modules.set_feature_enabled("zsh/parameter", "p:builtins", false));
        assert!(!modules.available('p', "builtins"));
        assert!(modules.remove_autoload('p', "builtins"));
        assert!(!modules.shadowed_autoloads.contains("p:builtins"));
        assert!(modules.add_autoload('p', "zsh/parameter", "builtins"));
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
        assert_eq!(modules.builtin_state("bindkey"), None);
        assert!(modules.set_feature_enabled("zsh/zle", "b:bindkey", true));
        assert_eq!(modules.builtin_state("bindkey"), Some("defined"));
        let mut modules = Modules::default();
        assert_eq!(modules.builtin_state("zpty"), None);
        assert!(modules.load("zsh/zpty", true));
        assert_eq!(modules.builtin_state("zpty"), Some("defined"));
        assert!(modules.unload("zsh/zpty"));
        assert_eq!(modules.builtin_state("zpty"), None);
        assert!(modules.available('b', "zpty"));
    }

    #[test]
    fn derived_autoload_name_strips_prefix_and_flattens_slashes() {
        let cases = [
            ("zsh/zle", "zle"),
            ("zsh/zleparameter", "zleparameter"),
            ("zsh/net/tcp", "net_tcp"),
            ("zsh/db/gdbm", "db_gdbm"),
            ("example", "example"),
        ];
        for (module, expected) in cases {
            assert_eq!(derived_autoload_name(module), expected, "{module}");
        }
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
