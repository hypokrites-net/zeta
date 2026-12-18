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
        "f:abs f:acos f:acosh f:asin f:asinh f:atan f:atanh f:cbrt f:ceil f:copysign f:cos f:cosh f:exp f:expm1 f:fabs f:float f:floor f:fmod f:gamma f:hypot f:int f:isinf f:isnan f:ldexp f:lgamma f:log f:log10 f:log1p f:log2 f:rand48 f:rint f:sin f:sinh f:sqrt f:tan f:tanh",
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
    (stat::NAME, stat::FEATURES),
    (files::NAME, files::FEATURES),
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
    pub(super) loaded: Arc<BTreeMap<String, BTreeSet<String>>>,
    dependencies: Arc<BTreeMap<String, BTreeSet<String>>>,
    autoload: Arc<BTreeMap<String, String>>,
    shadowed_autoloads: Arc<BTreeSet<String>>,
}
impl Default for Modules {
    fn default() -> Self {
        let mut auto = BTreeMap::new();
        for &(module, list) in CATALOG {
            if !matches!(
                module,
                "zsh/mathfunc" | "zsh/param/private" | stat::NAME | files::NAME | "zsh/mapfile"
            ) {
                for f in list.split_ascii_whitespace() {
                    auto.insert(f.into(), module.into());
                }
            }
        }
        Self {
            pcre: None,
            loaded: Arc::new(BTreeMap::from([("zsh/main".into(), BTreeSet::new())])),
            dependencies: Arc::default(),
            autoload: Arc::new(auto),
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
        let Some(features) = features(name) else {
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
                    ordered.push(m);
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
                if m != name && !self.loaded.contains_key(m) {
                    Arc::make_mut(&mut self.loaded).insert(
                        m.into(),
                        self::features(m).unwrap().map(str::to_string).collect(),
                    );
                }
            }
        } else if let Some(dep) = dependency(name)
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
    fn enabled(&self, feature: &str) -> bool {
        self.loaded.values().any(|set| set.contains(feature))
            || (feature.starts_with("b:zf_") && files::prefixed().any(|f| f == feature))
    }
    pub fn available(&self, kind: char, name: &str) -> bool {
        let f = format!("{kind}:{name}");
        self.enabled(&f)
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
        self.enabled(&f)
    }
    pub fn builtin_state(&self, name: &str) -> Option<&'static str> {
        let feature = format!("b:{name}");
        if self.enabled(&feature) {
            return Some("defined");
        }
        let pending = self.autoload.get(&feature).is_some_and(|module| {
            !self.loaded.contains_key(module)
                && visible_before_load(module)
                && !self.shadowed_autoloads.contains(&feature)
        });
        pending.then_some("undefined")
    }
    pub fn builtin_names(&self) -> impl Iterator<Item = &str> {
        self.loaded
            .values()
            .flatten()
            .map(String::as_str)
            .chain(files::prefixed().filter(|f| !self.loaded.values().any(|set| set.contains(*f))))
            .chain(self.autoload.iter().filter_map(|(feature, module)| {
                (!self.loaded.contains_key(module) && visible_before_load(module))
                    .then_some(feature.as_str())
            }))
            .filter_map(|f| f.strip_prefix("b:"))
            .filter(|n| self.builtin_state(n).is_some())
    }
    pub fn unload(&mut self, name: &str) -> bool {
        Arc::make_mut(&mut self.loaded).remove(name).is_some()
    }
    pub fn add_autoload(&mut self, kind: char, module: &str, name: &str) -> bool {
        if features(module).is_none() {
            return false;
        }
        let feature = format!("{kind}:{name}");
        Arc::make_mut(&mut self.shadowed_autoloads).remove(&feature);
        Arc::make_mut(&mut self.autoload).insert(feature, module.into());
        true
    }
    pub fn remove_autoload(&mut self, kind: char, name: &str) -> bool {
        let feature = format!("{kind}:{name}");
        let removed = Arc::make_mut(&mut self.autoload).remove(&feature).is_some();
        if removed {
            Arc::make_mut(&mut self.shadowed_autoloads).remove(&feature);
        }
        removed
    }
    pub fn set_feature_enabled(&mut self, module: &str, feature: &str, enabled: bool) -> bool {
        let Some(mut catalog) = features(module) else {
            return false;
        };
        if !catalog.any(|f| f == feature) {
            return false;
        }
        {
            let Some(set) = Arc::make_mut(&mut self.loaded).get_mut(module) else {
                return false;
            };
            if enabled {
                set.insert(feature.into());
            } else {
                set.remove(feature);
            }
        }
        if module == "zsh/parameter" {
            if enabled {
                Arc::make_mut(&mut self.shadowed_autoloads).remove(feature);
            } else {
                Arc::make_mut(&mut self.shadowed_autoloads).insert(feature.into());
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
mod stat;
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
                for (feature, module) in self.modules.autoload.iter() {
                    if (!self.modules.loaded.contains_key(module)
                        || (module == "zsh/parameter"
                            && !self.modules.loaded[module].contains(feature)))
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
                    let name = derived_autoload_name(module);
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
                let Some(enabled) = self.modules.loaded.get(module) else {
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
                                Some(b'+') => enabled.contains(feature),
                                Some(b'-') => !enabled.contains(feature),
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
                    self.modules
                        .set_feature_enabled(module, f, !w.starts_with('-'));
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
            } else {
                let was_loaded = self.modules.loaded.contains_key(module);
                if self.modules.load(module, true) {
                    if !was_loaded {
                        self.note_module_loaded(module);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn enabled(modules: &Modules, module: &str) -> BTreeSet<String> {
        modules.loaded.get(module).cloned().unwrap_or_default()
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
