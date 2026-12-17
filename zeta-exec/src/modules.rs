// zmodload follows the feature and dependency model of Src/module.c.
// Copyright (c) 1996-1997 Zoltan Hidvegi. See LICENSE.md.
use super::*;
use std::collections::BTreeSet;

const CATALOG: &[(&str, &str)] = &[
    ("zsh/main", ""),
    ("zsh/compctl", "b:compctl b:compcall"),
    ("zsh/termcap", "b:echotc"),
    ("zsh/debug", "b:hashinfo b:mem b:patdebug"),
    ("zsh/net/socket", "b:zsocket"),
    ("zsh/net/tcp", "b:ztcp"),
    (
        "zsh/zftp",
        "b:zftp p:ZFTP_HOST p:ZFTP_PORT p:ZFTP_IP p:ZFTP_SYSTEM p:ZFTP_USER p:ZFTP_ACCOUNT p:ZFTP_PWD p:ZFTP_TYPE p:ZFTP_MODE p:ZFTP_SESSION p:ZFTP_CODE p:ZFTP_REPLY p:ZFTP_TMOUT p:ZFTP_VERBOSE p:ZFTP_PREFS p:ZFTP_FILE p:ZFTP_TRANSFER p:ZFTP_COUNT p:ZFTP_SIZE",
    ),
    #[cfg(any(windows, target_os = "linux"))]
    ("zsh/cap", "b:cap b:getcap b:setcap"),
    #[cfg(any(windows, target_os = "linux"))]
    ("zsh/rlimits", "b:ulimit b:limit b:unlimit"),
    ("zsh/zle", "b:bindkey b:vared b:zle"),
    ("zsh/zleparameter", "p:widgets p:keymaps"),
    (
        "zsh/complete",
        "b:compadd b:compset c:prefix c:suffix c:between c:after",
    ),
    ("zsh/complist", ""),
    ("zsh/zpty", "b:zpty"),
    ("zsh/db/gdbm", "b:ztie b:zuntie b:zgdbmpath p:zgdbm_tied"),
    (
        "zsh/pcre",
        "b:pcre_compile b:pcre_match b:pcre_study C:pcre-match",
    ),
    ("zsh/regex", "C:regex-match"),
    (
        "zsh/computil",
        "b:compdescribe b:comparguments b:compvalues b:compquote b:comptags b:comptry b:compfiles b:compgroups",
    ),
    (
        "zsh/parameter",
        "p:parameters p:commands p:functions p:funcstack p:functrace p:funcsourcetrace p:funcfiletrace p:builtins p:options p:modules p:history p:aliases p:jobstates p:jobtexts",
    ),
    ("zsh/zutil", "b:zformat b:zstyle b:zregexparse b:zparseopts"),
    (
        "zsh/datetime",
        "b:strftime p:EPOCHSECONDS p:EPOCHREALTIME p:epochtime",
    ),
    (
        "zsh/mathfunc",
        "f:abs f:acos f:acosh f:asin f:asinh f:atan f:atanh f:cbrt f:ceil f:copysign f:cos f:cosh f:exp f:expm1 f:fabs f:float f:floor f:fmod f:hypot f:int f:isinf f:isnan f:ldexp f:log f:log10 f:log1p f:log2 f:rint f:sin f:sinh f:sqrt f:tan f:tanh",
    ),
    (
        "zsh/system",
        "b:sysread b:syswrite b:sysopen b:sysseek b:syserror b:zsystem p:sysparams p:errnos",
    ),
    ("zsh/zselect", "b:zselect"),
    (
        "zsh/example",
        "b:example p:exint p:exarr p:exstr c:len C:ex",
    ),
    ("zsh/terminfo", "p:terminfo b:echoti"),
    (
        "zsh/curses",
        "b:zcurses p:ZCURSES_WINDOWS p:ZCURSES_ATTRS p:zcurses_windows p:zcurses_attrs",
    ),
    ("zsh/langinfo", "p:langinfo"),
    ("zsh/mapfile", "p:mapfile"),
    ("zsh/nearcolor", ""),
    ("zsh/hlgroup", "p:.zle.hlgroups p:.zle.esc p:.zle.sgr"),
    ("zsh/deltochar", ""),
    ("zsh/attr", "b:zgetattr b:zsetattr b:zdelattr b:zlistattr"),
    ("zsh/clone", "b:clone"),
    ("zsh/param/private", "b:private"),
    ("zsh/stat", "b:stat b:zstat"),
    (
        "zsh/files",
        "b:chgrp b:chmod b:chown b:ln b:mkdir b:mv b:rm b:rmdir b:sync b:zf_chgrp b:zf_chmod b:zf_chown b:zf_ln b:zf_mkdir b:zf_mv b:zf_rm b:zf_rmdir b:zf_sync",
    ),
    ("zsh/watch", "b:log p:watch p:WATCH p:WATCHFMT p:LOGCHECK"),
    ("zsh/sched", "b:sched"),
    ("zsh/zprof", "b:zprof"),
];
fn features(name: &str) -> Option<impl Iterator<Item = &'static str> + Clone> {
    CATALOG
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, s)| s.split_ascii_whitespace())
}
fn dependency(name: &str) -> Option<&'static str> {
    match name {
        "zsh/zftp" => Some("zsh/net/tcp"),
        "zsh/computil" | "zsh/complist" => Some("zsh/complete"),
        "zsh/complete" | "zsh/zleparameter" | "zsh/deltochar" => Some("zsh/zle"),
        _ => None,
    }
}
// zsh's mkbltnmlst.sh registers autofeatures at startup only for modules
// whose .mdd says load=yes. load=no builtins stay out of $builtins until
// zmodload, while resolve() can still boot them on first use.
fn registered_before_load(module: &str) -> bool {
    matches!(
        module,
        "zsh/compctl"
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
    pub(super) procsubst_pid: u32,
    pub(super) locks: Arc<BTreeSet<i32>>,
    sockets: Arc<BTreeMap<i32, net::Entry>>,
    ftp: Arc<ftp::Sessions>,
    pub(super) pcre: Option<Arc<platform::pcre::Code>>,
    pub(super) loaded: Arc<BTreeMap<String, BTreeSet<String>>>,
    autoload: Arc<BTreeMap<String, String>>,
    shadowed_autoloads: Arc<BTreeSet<String>>,
}
impl Default for Modules {
    fn default() -> Self {
        let mut auto = BTreeMap::new();
        for &(module, list) in CATALOG {
            if !matches!(
                module,
                "zsh/mathfunc" | "zsh/param/private" | "zsh/stat" | "zsh/files"
            ) {
                for f in list.split_ascii_whitespace() {
                    auto.insert(f.into(), module.into());
                }
            }
        }
        Self {
            pcre: None,
            loaded: Arc::new(BTreeMap::from([("zsh/main".into(), BTreeSet::new())])),
            autoload: Arc::new(auto),
            shadowed_autoloads: Arc::default(),
            curses: Arc::default(),
            last_errno: 0,
            procsubst_pid: 0,
            locks: Arc::default(),
            sockets: Arc::default(),
            ftp: Arc::default(),
        }
    }
}
impl Modules {
    fn load(&mut self, name: &str, all: bool) -> bool {
        let Some(features) = features(name) else {
            return false;
        };
        if let Some(dep) = dependency(name)
            && !self.loaded.contains_key(dep)
        {
            self.load(dep, true);
        }
        let enabled = Arc::make_mut(&mut self.loaded)
            .entry(name.into())
            .or_default();
        if all {
            enabled.extend(features.map(str::to_string));
        }
        true
    }
    pub fn available(&self, kind: char, name: &str) -> bool {
        let f = format!("{kind}:{name}");
        self.loaded.values().any(|s| s.contains(&f))
            || self.autoload.get(&f).is_some_and(|m| {
                (!self.loaded.contains_key(m) || m == "zsh/parameter")
                    && !self.shadowed_autoloads.contains(&f)
            })
    }
    pub fn resolve(&mut self, kind: char, name: &str) -> bool {
        let f = format!("{kind}:{name}");
        if let Some(m) = self.autoload.get(&f).cloned()
            && !self.shadowed_autoloads.contains(&f)
        {
            if !self.loaded.contains_key(&m) {
                self.load(&m, true);
            } else if m == "zsh/parameter" && !self.loaded[&m].contains(&f) {
                // parameter.mdd registers autoload stubs at startup. Loading
                // the module without features leaves those stubs available.
                Arc::make_mut(&mut self.loaded)
                    .get_mut(&m)
                    .unwrap()
                    .insert(f.clone());
            }
        }
        self.loaded.values().any(|s| s.contains(&f))
    }
    pub fn builtin_state(&self, name: &str) -> Option<&'static str> {
        let feature = format!("b:{name}");
        if self.loaded.values().any(|set| set.contains(&feature)) {
            return Some("defined");
        }
        let pending = self.autoload.get(&feature).is_some_and(|module| {
            !self.loaded.contains_key(module)
                && registered_before_load(module)
                && !self.shadowed_autoloads.contains(&feature)
        });
        pending.then_some("undefined")
    }
    pub fn builtin_names(&self) -> impl Iterator<Item = &str> {
        self.loaded
            .values()
            .flatten()
            .map(String::as_str)
            .chain(self.autoload.iter().filter_map(|(feature, module)| {
                (!self.loaded.contains_key(module) && registered_before_load(module))
                    .then_some(feature.as_str())
            }))
            .filter_map(|f| f.strip_prefix("b:"))
            .filter(|n| self.builtin_state(n).is_some())
    }
}

mod curses;
mod ftp;
mod net;
mod services;
mod system;
pub(super) use services::{fixed_zone, format_time};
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
                if !"lLuisabcpfFeP".contains(f) {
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
        if opt('a') || opts.contains(['b', 'c', 'p', 'f']) {
            let kind = opts.chars().find(|c| "bcpf".contains(*c)).unwrap_or('b');
            let label = match kind {
                'b' => "builtin",
                'c' => "condition",
                'f' => "math function",
                _ => "parameter",
            };
            if rest.is_empty() {
                for (feature, module) in self.modules.autoload.iter() {
                    if !self.modules.loaded.contains_key(module)
                        && !self.modules.shadowed_autoloads.contains(feature)
                        && let Some(name) = feature.strip_prefix(&format!("{kind}:"))
                    {
                        if opt('L') {
                            writeln!(out, "zmodload -a{kind} {module} {name}")?;
                        } else {
                            writeln!(out, "{name} ({module})")?;
                        }
                    }
                }
                return Ok(0);
            }
            let modules = &mut self.modules;
            let shadowed = Arc::make_mut(&mut modules.shadowed_autoloads);
            let table = Arc::make_mut(&mut modules.autoload);
            if opt('u') {
                for name in rest {
                    if table.remove(&format!("{kind}:{name}")).is_none() && !opt('i') {
                        return Err(Fault::error(format!("{name}: no such {label}")));
                    }
                }
            } else {
                let module = rest[0];
                let names = if rest.len() == 1 { rest } else { &rest[1..] };
                for name in names {
                    let feature = format!("{kind}:{name}");
                    shadowed.remove(&feature);
                    table.insert(feature, module.into());
                }
            }
            return Ok(0);
        }
        if opt('F') {
            let Some((&module, wanted)) = rest.split_first() else {
                return Err(Fault::error("module name required"));
            };
            let Some(catalog) = features(module) else {
                return Ok(1);
            };
            if opt('e') || opt('l') || opt('L') {
                let Some(enabled) = self.modules.loaded.get(module) else {
                    return Ok(1);
                };
                if opt('e') {
                    return Ok(i32::from(!wanted.iter().all(|w| {
                        let feature = w.trim_start_matches(['+', '-']);
                        catalog.clone().any(|f| f == feature)
                            && match w.as_bytes().first() {
                                Some(b'+') => enabled.contains(feature),
                                Some(b'-') => !enabled.contains(feature),
                                _ => true,
                            }
                    })));
                }
                let mut listed = vec![];
                for f in catalog {
                    if !wanted.is_empty() && !wanted.contains(&f) {
                        continue;
                    }
                    let on = enabled.contains(f);
                    if opt('l') {
                        listed.push(format!("{}{f}", if on { '+' } else { '-' }));
                    } else if on {
                        listed.push(f.into());
                    }
                }
                if let Some(p) = dest {
                    self.assign(
                        p,
                        Data::Array(listed.into_iter().map(String::into_bytes).collect()),
                        false,
                        fds,
                    )?;
                } else if opt('L') {
                    writeln!(
                        out,
                        "zmodload -F {module}{}",
                        listed.iter().map(|f| format!(" {f}")).collect::<String>()
                    )?;
                } else {
                    for f in listed {
                        writeln!(out, "{f}")?;
                    }
                }
            } else {
                if self.modules.load(module, false) {
                    self.note_module_loaded(module);
                }
                let mut status = 0;
                for w in wanted {
                    let f = w.trim_start_matches(['+', '-']);
                    if !catalog.clone().any(|x| x == f) {
                        status = 2;
                        continue;
                    }
                    let set = Arc::make_mut(&mut self.state.modules.loaded)
                        .get_mut(module)
                        .unwrap();
                    if w.starts_with('-') {
                        set.remove(f);
                        if module == "zsh/parameter" {
                            Arc::make_mut(&mut self.modules.shadowed_autoloads).insert(f.into());
                        }
                    } else {
                        set.insert(f.into());
                        if module == "zsh/parameter" {
                            Arc::make_mut(&mut self.modules.shadowed_autoloads).remove(f);
                        }
                    }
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
                    || self
                        .modules
                        .loaded
                        .keys()
                        .any(|n| dependency(n) == Some(module))
                {
                    return Err(Fault::error(format!("module in use: {module}")));
                }
                let removed = Arc::make_mut(&mut self.state.modules.loaded).remove(module);
                if removed.is_none() && !opt('i') {
                    return Err(Fault::error(format!("no such module: {module}")));
                }
                if removed.is_some() {
                    self.note_module_unloaded(module);
                }
                // An occupied parameter name prevents installation of its autoload stub.
                // Keep the registration so a later unload can try again.
                let state = &mut *self.state;
                let shadowed = Arc::make_mut(&mut state.modules.shadowed_autoloads);
                for (feature, owner) in state.modules.autoload.iter() {
                    if owner == module
                        && let Some(name) = feature.strip_prefix("p:")
                    {
                        if state.variables.contains_key(name)
                            || state.environment.get(name).is_some()
                        {
                            shadowed.insert(feature.clone());
                        } else {
                            shadowed.remove(feature);
                        }
                    }
                }
                if module == "zsh/zutil" {
                    self.styles.clear();
                }
                if module == "zsh/hlgroup" {
                    self.hlgroups.clear();
                }
            } else if self.modules.load(module, true) {
                self.note_module_loaded(module);
            } else if !opt('s') {
                return Err(Fault::error(format!("failed to load module: {module}")));
            } else {
                status = 1;
            }
        }
        Ok(status)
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
            "zsh/zprof" => {
                self.profile.clear();
                self.profile_stack.clear();
            }
            _ => {}
        }
    }
}
