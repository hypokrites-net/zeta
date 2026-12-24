// Based on Src/Zle/zle_keymap.c. Paul Falstad's notice applies (THIRD-PARTY-NOTICES.md).
use super::{
    carried::{read_text, write_number},
    defaults::*,
};
use crate::{
    Fault, Result,
    jobs::{read_field, read_number, write_field},
};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    sync::{Arc, LazyLock, OnceLock},
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Binding {
    Widget(String),
    String(Vec<u8>),
}
impl Binding {
    pub fn name(name: &str) -> Self {
        Self::Widget(name.into())
    }
}
pub(super) type Map = BTreeMap<Vec<u8>, Binding>;

/// The keymaps of a shell. A script seldom asks for them, so the hundreds of
/// default bindings are built when something first does.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Keymaps(OnceLock<Tables>);

impl Keymaps {
    /// For a shell in another process. Nothing, if the maps are not made yet.
    pub(super) fn encode(&self, out: &mut Vec<u8>) -> io::Result<()> {
        let Some(tables) = self.0.get() else {
            return Ok(());
        };
        write_number(out, usize::from(tables.terminal_ready))?;
        write_number(out, tables.names.len())?;
        for (name, &id) in tables.names.iter() {
            write_field(out, name.as_bytes())?;
            write_number(out, id)?;
        }
        let built_in = Tables::default().maps;
        write_number(out, tables.maps.len())?;
        for (&id, map) in tables.maps.iter() {
            write_number(out, id)?;
            write_field(out, tables.primary.get(&id).map_or("", |s| s).as_bytes())?;
            // One that nobody changed the other process has already.
            let changed = built_in.get(&id).is_none_or(|own| !Arc::ptr_eq(own, map));
            write_number(out, usize::from(changed))?;
            if !changed {
                continue;
            }
            write_number(out, map.len())?;
            for (key, binding) in map.iter() {
                write_field(out, key)?;
                let (kind, text) = match binding {
                    Binding::Widget(name) => (0, name.as_bytes()),
                    Binding::String(keys) => (1, keys.as_slice()),
                };
                write_number(out, kind)?;
                write_field(out, text)?;
            }
        }
        Ok(())
    }

    pub(super) fn decode(input: &mut &[u8]) -> io::Result<Option<Self>> {
        if input.is_empty() {
            return Ok(None);
        }
        let number = |input: &mut &[u8]| read_number(input).map(|n| n as usize);
        let terminal_ready = number(input)? != 0;
        let mut names = BTreeMap::new();
        for _ in 0..number(input)? {
            names.insert(read_text(input)?, number(input)?);
        }
        let built_in = Tables::default().maps;
        let (mut primary, mut maps) = (BTreeMap::new(), BTreeMap::new());
        for _ in 0..number(input)? {
            let id = number(input)?;
            primary.insert(id, read_text(input)?);
            if number(input)? == 0 {
                let own = built_in.get(&id).ok_or(io::ErrorKind::InvalidData)?;
                maps.insert(id, own.clone());
                continue;
            }
            let mut map = Map::new();
            for _ in 0..number(input)? {
                let key = read_field(input)?.to_vec();
                let binding = match number(input)? {
                    0 => Binding::Widget(read_text(input)?),
                    _ => Binding::String(read_field(input)?.to_vec()),
                };
                map.insert(key, binding);
            }
            maps.insert(id, Arc::new(map));
        }
        Ok(Some(Self(OnceLock::from(Tables {
            terminal_ready,
            names: crate::Shared::new(names),
            primary: crate::Shared::new(primary),
            maps: crate::Shared::new(maps),
        }))))
    }
}

impl std::ops::Deref for Keymaps {
    type Target = Tables;
    fn deref(&self) -> &Tables {
        self.0.get_or_init(Tables::default)
    }
}
impl std::ops::DerefMut for Keymaps {
    fn deref_mut(&mut self) -> &mut Tables {
        let _: &Tables = self;
        self.0.get_mut().expect("built above")
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Tables {
    terminal_ready: bool,
    names: crate::Shared<BTreeMap<String, usize>>,
    primary: crate::Shared<BTreeMap<usize, String>>,
    maps: crate::Shared<BTreeMap<usize, Arc<Map>>>,
}
// Src/Zle/zle_keymap.c add_cursor_key. A single byte (notably
// backspace) must not displace a binding from the character table.
fn bind_arrows(cursors: &[Vec<u8>; 4], map: &str, bind: &mut impl FnMut(&[u8], &str)) {
    let widgets = match map {
        "emacs" => [
            "up-line-or-history",
            "down-line-or-history",
            "forward-char",
            "backward-char",
        ],
        "viopp" | "visual" => ["up-line", "down-line", "", ""],
        _ => [
            "up-line-or-history",
            "down-line-or-history",
            "vi-forward-char",
            "vi-backward-char",
        ],
    };
    for ((seq, letter), widget) in cursors.iter().zip(*b"ABCD").zip(widgets) {
        if widget.is_empty() {
            continue;
        }
        let fallback = [27, b'[', letter];
        let key = if seq.len() < 2 {
            &fallback[..]
        } else {
            seq.as_slice()
        };
        bind(key, widget);
        // Accept both normal and application keypad mode on VT terminals.
        if let [27, intro @ (b'[' | b'O'), last] = *key {
            bind(&[27, if intro == b'[' { b'O' } else { b'[' }, last], widget);
        }
    }
}

impl crate::Shell<'_> {
    pub(crate) fn init_cursor_keys(&mut self) {
        if self.keymaps.terminal_ready {
            return;
        }
        let entry = self.terminal_entry();
        if entry.get(b"cuu1").is_some() {
            let cursors = [b"kcuu1", b"kcud1", b"kcuf1", b"kcub1"]
                .map(|name| entry.output(name).unwrap_or_default());
            // Keep the shared tables on VT-compatible terminals.
            if cursors.iter().zip(*b"ABCD").any(|(s, c)| {
                s.len() >= 2 && s.as_slice() != [27, b'[', c] && s.as_slice() != [27, b'O', c]
            }) {
                let mut custom = Tables::defaults(&cursors);
                custom.select(self.keymaps.map_id("main") == self.keymaps.map_id("viins"));
                custom.complist(self.keymaps.get("menuselect").is_some());
                *self.keymaps = custom;
            }
        }
        self.keymaps.terminal_ready = true;
    }
}

impl Default for Tables {
    fn default() -> Self {
        static DEFAULTS: LazyLock<Tables> = LazyLock::new(|| Tables::defaults(&Default::default()));
        DEFAULTS.clone()
    }
}
impl Tables {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
    }
    fn defaults(cursors: &[Vec<u8>; 4]) -> Self {
        let mut km = Self {
            terminal_ready: false,
            names: Default::default(),
            primary: Default::default(),
            maps: Default::default(),
        };
        for (i, name) in [
            "emacs", "viins", "vicmd", "viopp", "visual", ".safe", "isearch", "command",
        ]
        .into_iter()
        .enumerate()
        {
            km.names.insert(name.into(), i);
            km.primary.insert(i, name.into());
            let mut map = Map::new();
            let mut bind = |key: &[u8], widget: &str| {
                if widget != "undefined-key" {
                    map.insert(key.into(), Binding::name(widget));
                }
            };
            match name {
                "emacs" | "viins" | "vicmd" => {
                    for b in 0..=255u8 {
                        let w = match name {
                            "vicmd" => VICMDBIND
                                .get(b as usize)
                                .copied()
                                .unwrap_or("undefined-key"),
                            _ => {
                                let table = if name == "emacs" {
                                    &EMACSBIND
                                } else {
                                    &VIINSBIND
                                };
                                if b == 127 {
                                    table[8]
                                } else {
                                    table.get(b as usize).copied().unwrap_or("self-insert")
                                }
                            }
                        };
                        bind(&[b], w);
                    }
                    if name == "emacs" {
                        for (i, w) in METABIND.iter().enumerate() {
                            bind(&[27, i as u8], w);
                        }
                        for (b, w) in [
                            (b'*', "expand-word"),
                            (b'g', "list-expand"),
                            (b'G', "list-expand"),
                            (14, "infer-next-history"),
                            (11, "kill-buffer"),
                            (6, "vi-find-next-char"),
                            (15, "overwrite-mode"),
                            (21, "undo"),
                            (22, "vi-cmd-mode"),
                            (10, "vi-join"),
                            (2, "vi-match-bracket"),
                            (b's', "history-incremental-search-forward"),
                            (b'r', "history-incremental-search-backward"),
                            (b'u', "undo"),
                            (24, "exchange-point-and-mark"),
                            (b'=', "what-cursor-position"),
                        ] {
                            bind(&[24, b], w);
                        }
                    }
                    if name == "vicmd" {
                        for (k, w) in [
                            ("ga", "what-cursor-position"),
                            ("ge", "vi-backward-word-end"),
                            ("gE", "vi-backward-blank-word-end"),
                            ("gg", "beginning-of-buffer-or-history"),
                            ("gu", "vi-down-case"),
                            ("gU", "vi-up-case"),
                            ("g~", "vi-oper-swap-case"),
                        ] {
                            bind(k.as_bytes(), w);
                        }
                    }
                    bind_arrows(cursors, name, &mut bind);
                    bind(b"\x1b[200~", "bracketed-paste");
                }
                "command" => {
                    bind(b"\r", "accept-line");
                    bind(b"\n", "accept-line");
                    bind(&[7], "send-break");
                }
                ".safe" => {
                    for b in 0..=255 {
                        bind(
                            &[b],
                            if matches!(b, 10 | 13) {
                                ".accept-line"
                            } else {
                                ".self-insert"
                            },
                        );
                    }
                }
                "viopp" | "visual" => {
                    bind_arrows(cursors, name, &mut bind);
                    if name == "visual" {
                        for (key, w) in [
                            ("o", "exchange-point-and-mark"),
                            ("p", "put-replace-selection"),
                            ("u", "vi-down-case"),
                            ("U", "vi-up-case"),
                            ("x", "vi-delete"),
                            ("~", "vi-oper-swap-case"),
                        ] {
                            bind(key.as_bytes(), w);
                        }
                    }
                    for (k, w) in [
                        ("k", "up-line"),
                        ("j", "down-line"),
                        ("aa", "select-a-shell-word"),
                        ("ia", "select-in-shell-word"),
                        ("aw", "select-a-word"),
                        ("iw", "select-in-word"),
                        ("aW", "select-a-blank-word"),
                        ("iW", "select-in-blank-word"),
                    ] {
                        bind(k.as_bytes(), w);
                    }
                    bind(
                        &[27],
                        if name == "viopp" {
                            "vi-cmd-mode"
                        } else {
                            "deactivate-region"
                        },
                    );
                }
                _ => {}
            }
            if name == "vicmd" {
                for (key, value) in [("g~~", "g~g~"), ("guu", "gugu"), ("gUU", "gUgU")] {
                    map.insert(
                        key.as_bytes().to_vec(),
                        Binding::String(value.as_bytes().to_vec()),
                    );
                }
            }
            km.maps.insert(i, Arc::new(map));
        }
        km.names.insert("main".into(), 0);
        km
    }
    pub(crate) fn complist(&mut self, loaded: bool) {
        for name in ["menuselect", "listscroll"] {
            if !loaded {
                self.names.remove(name);
                continue;
            }
            if self.names.contains_key(name) {
                continue;
            }
            let mut map = Map::new();
            for (key, widget) in [
                (&b"\t"[..], "complete-word"),
                (&b"\n"[..], "accept-line"),
                (&b"\r"[..], "accept-line"),
            ] {
                map.insert(key.into(), Binding::name(widget));
            }
            if name == "listscroll" {
                map.insert(b" ".into(), Binding::name("complete-word"));
            }
            for intro in *b"[O" {
                for (letter, widget) in [
                    (b'A', "up-line-or-history"),
                    (b'B', "down-line-or-history"),
                    (b'C', "forward-char"),
                    (b'D', "backward-char"),
                ] {
                    if name == "menuselect" || letter == b'B' {
                        map.insert(vec![27, intro, letter], Binding::name(widget));
                    }
                }
            }
            let id = self.maps.keys().next_back().copied().unwrap_or(0) + 1;
            self.maps.insert(id, Arc::new(map));
            self.primary.insert(id, name.into());
            self.names.insert(name.into(), id);
        }
        self.maps.retain(|k, _| self.names.values().any(|v| v == k));
        self.primary.retain(|k, _| self.maps.contains_key(k));
    }
    /// Link `main` to the keymap of the VI or the EMACS option.
    pub fn select(&mut self, vi: bool) {
        let map = if vi { "viins" } else { "emacs" };
        if let Some(&id) = self.names.get(map) {
            self.names.insert("main".into(), id);
        }
    }
    pub(super) fn shared(&self, name: &str) -> Option<Arc<Map>> {
        self.maps.get(self.names.get(name)?).cloned()
    }
    pub(super) fn get(&self, name: &str) -> Option<&Map> {
        self.maps.get(self.names.get(name)?).map(Arc::as_ref)
    }
    pub(crate) fn map_id(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }
    pub(crate) fn set_alias(&mut self, alias: &str, id: usize) {
        self.names.insert(alias.into(), id);
    }
    fn id(&self, name: &str) -> Result<usize> {
        self.names
            .get(name)
            .copied()
            .ok_or_else(|| Fault::error(format!("no such keymap `{name}'")))
    }
    fn drop_unnamed(&mut self) {
        self.maps.retain(|k, _| self.names.values().any(|v| v == k));
        self.primary.retain(|k, _| self.maps.contains_key(k));
    }
    fn primary(&self, id: usize) -> &str {
        self.primary
            .get(&id)
            .filter(|name| self.names.get(*name) == Some(&id))
            .or_else(|| self.names.iter().find(|(_, v)| **v == id).map(|(k, _)| k))
            .expect("a map in use has a name")
    }
    /// bindkey. A refusal that stops nothing goes to `warn`, and the command
    /// goes on to its next operand.
    pub fn command(
        &mut self,
        args: &[Vec<u8>],
        mut out: impl Write,
        warn: &mut Vec<String>,
    ) -> Result<i32> {
        let mut args = args.iter().map(Vec::as_slice).peekable();
        let mut flags = Vec::new();
        let mut named = None;
        while let Some(arg) =
            args.next_if(|s| s.starts_with(b"-") && !s.get(1).is_some_and(u8::is_ascii_digit))
        {
            if matches!(arg, b"-" | b"--") {
                break;
            }
            let mut letters = &arg[1..];
            while let Some((&flag, rest)) = letters.split_first() {
                flags.push(flag);
                letters = rest;
                if flag == b'M' {
                    let name = Some(rest).filter(|rest| !rest.is_empty());
                    named = name.or_else(|| args.next());
                    break;
                }
            }
        }
        let args: Vec<_> = args.collect();
        let has = |flag| flags.contains(&flag);
        let mut ops = b"ldDANmrs".iter().copied().filter(|&op| has(op));
        let op = ops.next();
        if ops.next().is_some() {
            return Err(Fault::error("incompatible operation selection options"));
        }
        let selections = b"evaM".iter().filter(|&&flag| has(flag)).count();
        let selects = matches!(op, None | Some(b'm' | b'r' | b's'));
        if let Some(op) = op.filter(|_| !selects && selections > 0) {
            let op = char::from(op);
            return Err(Fault::error(format!(
                "keymap cannot be selected with -{op}"
            )));
        }
        if selections > 1 {
            return Err(Fault::error("incompatible keymap selection options"));
        }
        let map = if has(b'e') {
            "emacs".into()
        } else if has(b'v') {
            "viins".into()
        } else if has(b'a') {
            "vicmd".into()
        } else {
            named.map_or("main".into(), String::from_utf8_lossy)
        };
        if selects {
            let id = self.id(&map)?;
            if has(b'e') || has(b'v') {
                self.names.insert("main".into(), id);
            }
        }
        let Some(op) = op else {
            if args.len() > 1 {
                return self.bind(&map, None, has(b'R'), &args, warn);
            }
            if !has(b'e') && !has(b'v') {
                self.list_bindings(&map, has(b'L'), has(b'p'), args.first().copied(), &mut out)?;
            }
            return Ok(0);
        };
        let (least, most) = match op {
            b'l' => (0, usize::MAX),
            b'd' | b'm' => (0, 0),
            b'A' => (2, 2),
            b'N' => (1, 2),
            b's' => (2, usize::MAX),
            _ => (1, usize::MAX),
        };
        let amount = match args.len() {
            n if n < least => "not enough",
            n if n > most => "too many",
            _ => "",
        };
        if !amount.is_empty() {
            let op = char::from(op);
            return Err(Fault::error(format!("{amount} arguments for -{op}")));
        }
        let names = || args.iter().map(|name| String::from_utf8_lossy(name));
        let protected = |name: &str| Fault::error(format!("keymap name `{name}' is protected"));
        let mut status = 0;
        match op {
            b'l' => {
                let names: Vec<_> = if args.is_empty() {
                    self.names.keys().map(|name| name.as_str().into()).collect()
                } else {
                    names().collect()
                };
                for name in names {
                    let Some(&id) = self.names.get(&*name) else {
                        warn.push(format!("no such keymap: `{name}'"));
                        status = 1;
                        continue;
                    };
                    if !has(b'L') {
                        writeln!(out, "{name}")?;
                    } else if name != ".safe" {
                        // .safe cannot be made with bindkey.
                        let primary = self.primary(id);
                        let link = primary != name;
                        write!(out, "bindkey -{}", if link { "A " } else { "N " })?;
                        if primary.starts_with('-') {
                            write!(out, "-- ")?;
                        }
                        if link {
                            write!(out, "{} ", shell_quote(primary))?;
                        }
                        writeln!(out, "{}", shell_quote(&name))?;
                    }
                }
            }
            b'd' => *self = Self::default(),
            b'D' => {
                for name in names() {
                    if name == ".safe" {
                        warn.push(protected(&name).message);
                        status = 1;
                    } else if self.names.remove(&*name).is_none() {
                        warn.push(format!("no such keymap `{name}'"));
                        status = 1;
                    }
                }
                self.drop_unnamed();
            }
            b'A' => {
                let mut names = names();
                let (old, new) = (names.next().unwrap(), names.next().unwrap());
                let id = self.id(&old)?;
                if new == ".safe" {
                    return Err(protected(&new));
                }
                self.names.insert(new.into_owned(), id);
                self.drop_unnamed();
            }
            b'N' => {
                let mut names = names();
                let new = names.next().unwrap();
                if new == ".safe" {
                    return Err(protected(&new));
                }
                let copy = match names.next() {
                    Some(source) => self.maps[&self.id(&source)?].clone(),
                    None => Arc::default(),
                };
                let id = self.maps.keys().next_back().copied().unwrap_or(0) + 1;
                self.maps.insert(id, copy);
                self.primary.insert(id, new.clone().into_owned());
                self.names.insert(new.into_owned(), id);
                self.drop_unnamed();
            }
            b'm' => {
                let table = self.writable(&map)?;
                // zeta reads the terminal's text as UTF-8 whatever is bound.
                warn.push("warning: `bindkey -m' disables multibyte support".into());
                for (byte, widget) in (128..=255).zip(METABIND) {
                    let key = vec![byte];
                    if widget != "undefined-key"
                        && table
                            .get(&key)
                            .is_none_or(|bound| *bound == Binding::name("self-insert"))
                    {
                        table.insert(key, Binding::name(widget));
                    }
                }
            }
            b'r' if has(b'p') => {
                let table = self.writable(&map)?;
                for prefix in &args {
                    let prefix = parse_key(prefix);
                    table.retain(|key, _| key.len() <= prefix.len() || !key.starts_with(&prefix));
                }
            }
            _ => return self.bind(&map, Some(op), has(b'R'), &args, warn),
        }
        Ok(status)
    }
    /// The bindings of a map that bindkey may change.
    fn writable(&mut self, map: &str) -> Result<&mut Map> {
        let id = self.id(map)?;
        if self.names.get(".safe") == Some(&id) {
            return Err(Fault::error(format!("keymap `{map}' is protected")));
        }
        Ok(Arc::make_mut(self.maps.get_mut(&id).unwrap()))
    }
    /// Bind keys to widgets, to strings (`s`) or to nothing (`r`).
    fn bind(
        &mut self,
        map: &str,
        op: Option<u8>,
        ranges: bool,
        args: &[&[u8]],
        warn: &mut Vec<String>,
    ) -> Result<i32> {
        let step = if op == Some(b'r') { 1 } else { 2 };
        if !args.len().is_multiple_of(step) {
            return Err(Fault::error("even number of arguments required"));
        }
        let table = self.writable(map)?;
        let mut status = 0;
        for group in args.chunks_exact(step) {
            let binding = group.get(1).map(|value| match op {
                Some(_) => Binding::String(parse_key(value)),
                None => Binding::name(&String::from_utf8_lossy(value)),
            });
            // `undefined-key` is what an unbound key runs.
            let binding = binding.filter(|b| *b != Binding::name("undefined-key"));
            let key = parse_key(group[0]);
            let keys: Vec<_> = if ranges {
                match key.as_slice() {
                    [first, last] | [first, b'-', last] if first <= last => {
                        (*first..=*last).map(|byte| vec![byte]).collect()
                    }
                    _ => {
                        let range = String::from_utf8_lossy(group[0]);
                        warn.push(format!("malformed key range `{range}'"));
                        status = 1;
                        continue;
                    }
                }
            } else if key.is_empty() {
                warn.push("cannot bind to an empty key sequence".into());
                status = 1;
                continue;
            } else {
                vec![key]
            };
            for key in keys {
                match &binding {
                    Some(binding) => table.insert(key, binding.clone()),
                    None => table.remove(&key),
                };
            }
        }
        Ok(status)
    }
    fn list_bindings(
        &self,
        map: &str,
        commands: bool,
        prefix: bool,
        key: Option<&[u8]>,
        out: &mut impl Write,
    ) -> Result<()> {
        let table = &self.maps[&self.id(map)?];
        let mut show = |key: &[u8], end: Option<u8>, value: &Binding| -> Result<()> {
            if commands {
                write!(out, "bindkey ")?;
                if end.is_some() {
                    write!(out, "-R ")?;
                }
                if matches!(value, Binding::String(_)) {
                    write!(out, "-s ")?;
                }
                match map {
                    "main" => {}
                    "vicmd" => write!(out, "-a ")?,
                    _ => write!(out, "-M {} ", shell_quote(map))?,
                }
                if matches!(map, "main" | "vicmd") && key.starts_with(b"-") {
                    write!(out, "-- ")?;
                }
            }
            write!(out, "{}", quote(key))?;
            if let Some(end) = end {
                write!(out, "-{}", quote(&[end]))?;
            }
            match value {
                Binding::Widget(name) if commands => writeln!(out, " {}", shell_quote(name))?,
                Binding::Widget(name) => writeln!(out, " {name}")?,
                Binding::String(text) => writeln!(out, " {}", quote(text))?,
            }
            Ok(())
        };
        let within = match key {
            Some(key) if !prefix => {
                let key = parse_key(key);
                let unbound = Binding::name("undefined-key");
                return show(&key, None, table.get(&key).unwrap_or(&unbound));
            }
            Some(key) => parse_key(key),
            None if prefix => return Err(Fault::error("option -p requires a prefix string")),
            None => Vec::new(),
        };
        let mut entries = table
            .iter()
            .filter(|(key, _)| {
                within.is_empty() || key.len() > within.len() && key.starts_with(&within)
            })
            .peekable();
        while let Some((key, value)) = entries.next() {
            let mut end = None;
            if let [first] = key.as_slice() {
                let mut next = first.checked_add(1);
                while let Some((key, _)) = entries.next_if(|(key, other)| {
                    key.len() == 1 && next == Some(key[0]) && *other == value
                }) {
                    end = Some(key[0]);
                    next = key[0].checked_add(1);
                }
            }
            show(key, end, value)?;
        }
        Ok(())
    }
}
fn shell_quote(s: &str) -> std::borrow::Cow<'_, str> {
    let quoted = crate::expansion::display_quoted(s.as_bytes(), true, false);
    String::from_utf8_lossy(&quoted).into_owned().into()
}
pub(super) fn quote(s: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in s {
        if b >= 128 {
            out.push_str("\\M-");
        }
        let mut c = b & 127;
        if c < 32 || c == 127 {
            out.push('^');
            c ^= 64;
        }
        match c {
            // The shell and then bindkey each take one level of `\\`.
            b'\\' => out.push_str("\\\\\\"),
            b'"' | b'^' | b'$' | b'`' => out.push('\\'),
            _ => {}
        }
        out.push(c as char);
    }
    out.push('"');
    out
}
pub(super) fn parse_key(s: &[u8]) -> Vec<u8> {
    parse_escapes(s, None)
}

/// The argument of compadd -r, and whether it holds `\-`, which stands for
/// the keys that insert nothing.
pub(super) fn suffix_keys(s: &str) -> (Vec<char>, bool) {
    let mut minus = false;
    let bytes = parse_escapes(s.as_bytes(), Some(&mut minus));
    (String::from_utf8_lossy(&bytes).chars().collect(), minus)
}

fn parse_escapes(mut s: &[u8], mut minus: Option<&mut bool>) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some((&mut_b, rest)) = s.split_first() {
        let mut b = mut_b;
        s = rest;
        let mut ctrl = false;
        let mut meta = false;
        loop {
            if b == b'^' && !s.is_empty() {
                ctrl = true;
            } else if b == b'\\' && s.starts_with(b"C-") {
                ctrl = true;
                s = &s[2..];
            } else if b == b'\\' && s.starts_with(b"M-") {
                meta = true;
                s = &s[2..];
            } else {
                break;
            }
            let Some((&c, rest)) = s.split_first() else {
                break;
            };
            b = c;
            s = rest;
        }
        if b == b'\\'
            && let Some((&c, rest)) = s.split_first()
        {
            s = rest;
            if c == b'-'
                && let Some(minus) = minus.as_deref_mut()
            {
                *minus = true;
                continue;
            }
            b = match c {
                b'e' | b'E' => 27,
                b'n' => 10,
                b'r' => 13,
                b't' => 9,
                b'b' => 8,
                b'a' => 7,
                b'f' => 12,
                b'v' => 11,
                b'x' | b'0'..=b'7' => {
                    let base = if c == b'x' { 16 } else { 8 };
                    let mut value = if base == 16 { 0 } else { c - b'0' };
                    for _ in 0..2 {
                        if let Some(d) = s.first().and_then(|b| (*b as char).to_digit(base)) {
                            value = value.wrapping_mul(base as u8).wrapping_add(d as u8);
                            s = &s[1..];
                        } else {
                            break;
                        }
                    }
                    value
                }
                _ => c,
            };
        }
        if ctrl {
            b = if b == b'?' { 127 } else { b & 31 };
        }
        out.push(if meta { b | 128 } else { b });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_cursor_strings_and_their_keypad_alternates() {
        let keys = [b"\x1bOx".to_vec(), b"DOWN".to_vec(), vec![6], vec![]];
        let maps = Tables::defaults(&keys);
        for name in ["main", "emacs", "vicmd", "viins", "visual", "viopp"] {
            let map = maps.get(name).unwrap();
            assert!(map.contains_key(b"\x1bOx".as_slice()));
            assert!(map.contains_key(b"\x1b[x".as_slice()));
            assert!(map.contains_key(b"DOWN".as_slice()));
            assert!(!map.contains_key(b"\x1b[A".as_slice()));
            if !matches!(name, "visual" | "viopp") {
                for seq in [b"\x1b[C", b"\x1bOC", b"\x1b[D", b"\x1bOD"] {
                    assert!(map.contains_key(seq.as_slice()));
                }
            }
        }
    }

    #[test]
    fn the_keymaps_are_built_when_something_asks_for_them() {
        let dir = tempfile::tempdir().unwrap();
        for (script, asks) in [
            (
                "x=1; (print $x); f() { local y=$x }; f; setopt extendedglob",
                false,
            ),
            ("zmodload zsh/zle; zmodload zsh/zleparameter", false),
            ("bindkey '^A'", true),
            ("bindkey -v", true),
            ("print $keymaps", true),
        ] {
            let mut state = crate::new_runtime("zsh", dir.path().into(), &[]);
            assert!(state.keymaps.0.get().is_none(), "the start built them");
            let file = Some(Arc::new(crate::tests::tempfile().unwrap()));
            let fds = crate::Descriptors::from([(1, file.clone()), (2, file)]);
            crate::session::run_script(script, "test", &mut state, fds);
            assert_eq!(state.keymaps.0.get().is_some(), asks, "{script}");
            assert!(state.keymaps.get("emacs").is_some());
        }
        let mut changed = Keymaps::default();
        changed.select(true);
        assert!(changed.map_id("main") == Keymaps::default().map_id("viins"));
    }
    #[test]
    fn default_listings_distinguish_escape_sequences_from_high_bytes() {
        let mut maps = Keymaps::default();
        for name in ["emacs", "viins", "vicmd"] {
            let mut out = Vec::new();
            let args = [b"-M".to_vec(), name.as_bytes().to_vec()];
            assert_eq!(maps.command(&args, &mut out, &mut Vec::new()).unwrap(), 0);
            let listing = String::from_utf8(out).unwrap();
            assert!(!listing.is_empty());
            let high: Vec<_> = listing.lines().filter(|s| s.contains(r"\M-")).collect();
            if name == "vicmd" {
                assert!(high.is_empty());
            } else {
                assert_eq!(high, [r#""\M-^@"-"\M-^?" self-insert"#], "{name}");
            }
            let unmeta: Vec<_> = listing
                .lines()
                .filter(|s| s.ends_with(" self-insert-unmeta"))
                .collect();
            if name == "emacs" {
                assert_eq!(
                    unmeta,
                    [
                        r#""^[^I" self-insert-unmeta"#,
                        r#""^[^J" self-insert-unmeta"#,
                        r#""^[^M" self-insert-unmeta"#,
                    ]
                );
            } else {
                assert!(unmeta.is_empty(), "{name}");
            }
        }
    }
}
