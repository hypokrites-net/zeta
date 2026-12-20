//! Z1-DEFAULT on Windows: `zeta --install-default` adds a zeta profile to every
//! Windows Terminal `settings.json` found (Store, Preview, unpackaged), makes it
//! the `defaultProfile`, keeps a byte copy of each file beside it and records the
//! previous default in the state file. `zeta --revert-default` undoes both in one
//! step. The files are JSON with comments: every change is a splice of the
//! original text, so comments and layout outside the changed member survive.
//!
//! Xiu has no setting for the program its shell tab starts (its Windows starter
//! takes only cmd, Windows PowerShell, pwsh, wsl and ssh), so the Xiu half is the
//! [`Xiu`] seam: the real one reports that and changes nothing.
#![cfg_attr(not(windows), allow(dead_code))]

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

type Outcome = Result<i32, (u8, String)>;

fn fail<T>(message: impl Into<String>) -> Result<T, (u8, String)> {
    Err((1, message.into()))
}

/// The zeta profile's fixed id, so install and revert find it again.
pub const GUID: &str = "{6f1e2a0c-7a5d-4e9b-9c3e-2d7e5a1b0f4d}";
const BACKUP_SUFFIX: &str = "zeta-backup";

/// Xiu's default-shell setting. `set` returns the previous value to save.
pub trait Xiu {
    fn set(&mut self, zeta: &Path) -> Result<Option<String>, String>;
    fn restore(&mut self, previous: &str) -> Result<(), String>;
}

/// Xiu as it is: no default-shell setting exists yet.
pub struct XiuWithoutSetting;

impl Xiu for XiuWithoutSetting {
    fn set(&mut self, _: &Path) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn restore(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

// ---- JSONC scanning: spans into the original text, nothing rewritten ----

type Span = (usize, usize);

struct Member {
    key: String,
    span: Span,
    value: Span,
}

struct Scan<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Scan<'a> {
    fn at(text: &'a str, i: usize) -> Self {
        Self {
            s: text.as_bytes(),
            i,
        }
    }

    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what} at byte {}", self.i))
    }

    fn skip(&mut self) -> Result<(), String> {
        loop {
            match self.s.get(self.i..).unwrap_or_default() {
                [b' ' | b'\t' | b'\r' | b'\n', ..] => self.i += 1,
                [0xEF, 0xBB, 0xBF, ..] if self.i == 0 => self.i += 3,
                [b'/', b'/', ..] => {
                    while self.i < self.s.len() && self.s[self.i] != b'\n' {
                        self.i += 1;
                    }
                }
                [b'/', b'*', ..] => {
                    let rest = &self.s[self.i + 2..];
                    let Some(end) = rest.windows(2).position(|w| w == b"*/") else {
                        return self.err("unclosed comment");
                    };
                    self.i += 2 + end + 2;
                }
                _ => return Ok(()),
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return self.err("expected a string");
        }
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return self.err("unclosed string");
            };
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let Some(e) = self.peek() else {
                        return self.err("unclosed string");
                    };
                    self.i += 1;
                    match e {
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'u' => {
                            let hex = self.s.get(self.i..self.i + 4).unwrap_or_default();
                            let code = std::str::from_utf8(hex)
                                .ok()
                                .and_then(|h| u32::from_str_radix(h, 16).ok());
                            let Some(code) = code else {
                                return self.err("bad \\u escape");
                            };
                            self.i += 4;
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        other => out.push(other as char),
                    }
                }
                _ => {
                    // Copy the whole UTF-8 sequence.
                    let start = self.i - 1;
                    let len = match c {
                        0xF0.. => 4,
                        0xE0.. => 3,
                        0xC0.. => 2,
                        _ => 1,
                    };
                    self.i = start + len;
                    out.push_str(&String::from_utf8_lossy(&self.s[start..self.i]));
                }
            }
        }
    }

    /// Skips one value and returns its span.
    fn value(&mut self) -> Result<Span, String> {
        self.skip()?;
        let start = self.i;
        match self.peek() {
            Some(b'"') => {
                self.string()?;
            }
            Some(b'{') => {
                self.members()?;
            }
            Some(b'[') => {
                self.elements()?;
            }
            Some(_) => {
                while let Some(c) = self.peek() {
                    if c.is_ascii_alphanumeric() || b"+-.".contains(&c) {
                        self.i += 1;
                    } else {
                        break;
                    }
                }
                if self.i == start {
                    return self.err("expected a value");
                }
            }
            None => return self.err("unexpected end"),
        }
        Ok((start, self.i))
    }

    /// At `{`: the members, leaving the scan after `}`.
    fn members(&mut self) -> Result<Vec<Member>, String> {
        self.i += 1;
        let mut out = vec![];
        loop {
            self.skip()?;
            match self.peek() {
                Some(b'}') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b',') => self.i += 1,
                Some(b'"') => {
                    let start = self.i;
                    let key = self.string()?;
                    self.skip()?;
                    if self.peek() != Some(b':') {
                        return self.err("expected ':'");
                    }
                    self.i += 1;
                    let value = self.value()?;
                    out.push(Member {
                        key,
                        span: (start, value.1),
                        value,
                    });
                }
                _ => return self.err("expected a member"),
            }
        }
    }

    /// At `[`: the element spans, leaving the scan after `]`.
    fn elements(&mut self) -> Result<Vec<Span>, String> {
        self.i += 1;
        let mut out = vec![];
        loop {
            self.skip()?;
            match self.peek() {
                Some(b']') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b',') => self.i += 1,
                Some(_) => out.push(self.value()?),
                None => return self.err("unclosed array"),
            }
        }
    }
}

fn members_at(text: &str, at: usize) -> Result<Vec<Member>, String> {
    let mut scan = Scan::at(text, at);
    scan.skip()?;
    if scan.peek() != Some(b'{') {
        return scan.err("expected an object");
    }
    scan.members()
}

fn string_at(text: &str, span: Span) -> Option<String> {
    let mut scan = Scan::at(text, span.0);
    scan.string().ok()
}

fn quote_json(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The indentation of the line holding `at`, plus one level.
fn inner_indent(text: &str, at: usize) -> String {
    let line = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let own: String = text[line..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    format!("{own}    ")
}

/// Inserts `item` as the first entry of the object or array opening at `open`.
fn insert_first(text: &str, open: usize, item: &str, empty: bool) -> String {
    let indent = inner_indent(text, open);
    let comma = if empty { "" } else { "," };
    let mut out = text.to_owned();
    out.insert_str(open + 1, &format!("\n{indent}{item}{comma}"));
    out
}

/// Removes an entry with its comma and the line break before it.
fn remove_item(text: &str, span: Span) -> String {
    let bytes = text.as_bytes();
    let mut end = span.1;
    let mut probe = Scan::at(text, end);
    let had_following = probe.skip().is_ok() && probe.peek() == Some(b',');
    if had_following {
        end = probe.i + 1;
    }
    let mut start = span.0;
    while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
        start -= 1;
    }
    if start > 0 && bytes[start - 1] == b'\n' {
        start -= 1;
        if start > 0 && bytes[start - 1] == b'\r' {
            start -= 1;
        }
    }
    if !had_following {
        // The last entry: take the comma before it instead.
        let before = text[..start].trim_end();
        if before.ends_with(',') {
            start = before.len() - 1;
        }
    }
    format!("{}{}", &text[..start], &text[end..])
}

fn replace(text: &str, span: Span, with: &str) -> String {
    format!("{}{with}{}", &text[..span.0], &text[span.1..])
}

fn find<'m>(members: &'m [Member], key: &str) -> Option<&'m Member> {
    members.iter().find(|m| m.key == key)
}

/// The profile list: `profiles.list`, or `profiles` itself in the old layout.
/// Returns the array's span, or where to add what is missing.
enum List {
    At(Span),
    Missing(usize, bool),
    NoProfiles(usize, bool),
}

fn list(text: &str) -> Result<List, String> {
    let root = members_at(text, 0)?;
    let open = text.find('{').unwrap_or(0);
    let Some(profiles) = find(&root, "profiles") else {
        return Ok(List::NoProfiles(open, root.is_empty()));
    };
    match text.as_bytes()[profiles.value.0] {
        b'[' => Ok(List::At(profiles.value)),
        b'{' => {
            let inner = members_at(text, profiles.value.0)?;
            match find(&inner, "list") {
                Some(m) if text.as_bytes()[m.value.0] == b'[' => Ok(List::At(m.value)),
                Some(_) => Err("profiles.list is not an array".into()),
                None => Ok(List::Missing(profiles.value.0, inner.is_empty())),
            }
        }
        _ => Err("profiles is neither an object nor an array".into()),
    }
}

/// The zeta profile in the list: by its id, else by the name "zeta".
fn zeta_profile(text: &str) -> Result<Option<(Span, String)>, String> {
    let List::At(span) = list(text)? else {
        return Ok(None);
    };
    let mut scan = Scan::at(text, span.0);
    let items = scan.elements()?;
    let mut by_name = None;
    for item in items {
        if text.as_bytes()[item.0] != b'{' {
            continue;
        }
        let fields = members_at(text, item.0)?;
        let get = |k| find(&fields, k).and_then(|m| string_at(text, m.value));
        let guid = get("guid");
        if guid
            .as_deref()
            .is_some_and(|g| g.eq_ignore_ascii_case(GUID))
        {
            return Ok(Some((item, GUID.to_owned())));
        }
        if by_name.is_none()
            && get("name").as_deref() == Some("zeta")
            && let Some(guid) = guid
        {
            by_name = Some((item, guid));
        }
    }
    Ok(by_name)
}

fn profile_json(zeta: &Path) -> String {
    let exe = zeta.to_string_lossy();
    format!(
        "{{ \"guid\": \"{GUID}\", \"name\": \"zeta\", \"commandline\": {}, \"hidden\": false }}",
        quote_json(&format!("\"{exe}\" -l"))
    )
}

/// What install changed in one settings file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The profile id made the default.
    pub guid: String,
    /// What install added, so revert removes only that: 0 nothing, 1 the
    /// profile, 2 the `list` holding it, 3 the `profiles` object holding that.
    pub created: u8,
    /// The earlier `defaultProfile`, `None` when there was none.
    pub previous: Option<String>,
}

/// Adds the zeta profile if missing and makes it the default.
/// `None` when it is already the default (nothing to do).
pub fn install_text(text: &str, zeta: &Path) -> Result<(String, Option<Change>), String> {
    let mut text = text.to_owned();
    let (guid, created) = match zeta_profile(&text)? {
        Some((_, guid)) => (guid, 0),
        None => {
            let item = profile_json(zeta);
            let (next, created) = match list(&text)? {
                List::At(span) => {
                    let empty = Scan::at(&text, span.0).elements()?.is_empty();
                    (insert_first(&text, span.0, &item, empty), 1)
                }
                List::Missing(open, empty) => (
                    insert_first(&text, open, &format!("\"list\": [ {item} ]"), empty),
                    2,
                ),
                List::NoProfiles(open, empty) => (
                    insert_first(
                        &text,
                        open,
                        &format!("\"profiles\": {{ \"list\": [ {item} ] }}"),
                        empty,
                    ),
                    3,
                ),
            };
            text = next;
            (GUID.to_owned(), created)
        }
    };
    let root = members_at(&text, 0)?;
    let current = find(&root, "defaultProfile");
    let previous = current.and_then(|m| string_at(&text, m.value));
    if previous
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case(&guid))
    {
        return Ok((text, None));
    }
    let value = quote_json(&guid);
    text = match current {
        Some(m) => replace(&text, m.value, &value),
        None => {
            let open = text.find('{').unwrap_or(0);
            insert_first(
                &text,
                open,
                &format!("\"defaultProfile\": {value}"),
                root.is_empty(),
            )
        }
    };
    Ok((
        text,
        Some(Change {
            guid,
            created,
            previous,
        }),
    ))
}

/// Puts the previous default back and removes the profile install added.
/// A default the user changed since is left alone (and reported).
pub fn revert_text(text: &str, change: &Change) -> Result<(String, Vec<String>), String> {
    let mut text = text.to_owned();
    let mut notes = vec![];
    let root = members_at(&text, 0)?;
    let current = find(&root, "defaultProfile");
    let is_ours = current
        .and_then(|m| string_at(&text, m.value))
        .is_some_and(|g| g.eq_ignore_ascii_case(&change.guid));
    if is_ours {
        let m = current.unwrap();
        text = match &change.previous {
            Some(previous) => replace(&text, m.value, &quote_json(previous)),
            None => remove_item(&text, m.span),
        };
    } else {
        notes.push("defaultProfile was changed since install; left as it is".to_owned());
    }
    if change.created > 0 {
        match zeta_profile(&text)? {
            Some((span, guid)) if guid.eq_ignore_ascii_case(&change.guid) => {
                text = remove_item(&text, span);
            }
            _ => notes.push("the zeta profile is gone already".to_owned()),
        }
        // Drop the containers install made once they hold nothing else.
        if change.created >= 2
            && let List::At(span) = list(&text)?
            && Scan::at(&text, span.0).elements()?.is_empty()
        {
            let root = members_at(&text, 0)?;
            let profiles = find(&root, "profiles").map(|m| (m.span, m.value));
            if let Some((outer, value)) = profiles {
                let inner = members_at(&text, value.0)?;
                if change.created == 3 && inner.len() == 1 {
                    text = remove_item(&text, outer);
                } else if let Some(m) = find(&inner, "list") {
                    text = remove_item(&text, m.span);
                }
            }
        }
    }
    Ok((text, notes))
}

// ---- files and state ----

/// Every place Windows Terminal keeps settings.json, under `%LOCALAPPDATA%`.
pub fn locations(local_app_data: &Path) -> Vec<PathBuf> {
    let packages = local_app_data.join("Packages");
    vec![
        packages.join(r"Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json"),
        packages.join(r"Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json"),
        local_app_data.join(r"Microsoft\Windows Terminal\settings.json"),
    ]
}

fn backup_path(settings: &Path) -> PathBuf {
    settings.with_extension(format!("json.{BACKUP_SUFFIX}"))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct State {
    terminals: Vec<(PathBuf, Change)>,
    xiu: Option<String>,
}

impl State {
    fn parse(text: &str) -> Option<Self> {
        let mut state = Self::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("terminal", v)) => {
                    let f: Vec<_> = v.split('\t').collect();
                    let [path, guid, added, previous] = f[..] else {
                        return None;
                    };
                    state.terminals.push((
                        path.into(),
                        Change {
                            guid: guid.into(),
                            created: added.parse().ok()?,
                            previous: (!previous.is_empty()).then(|| previous.into()),
                        },
                    ));
                }
                Some(("xiu", v)) => state.xiu = Some(v.into()),
                _ => {}
            }
        }
        (!state.terminals.is_empty() || state.xiu.is_some()).then_some(state)
    }
    fn render(&self) -> String {
        let mut out =
            "# zeta --install-default: Windows Terminal and Xiu defaults before zeta\n".to_owned();
        for (path, c) in &self.terminals {
            out += &format!(
                "terminal={}\t{}\t{}\t{}\n",
                path.display(),
                c.guid,
                c.created,
                c.previous.as_deref().unwrap_or("")
            );
        }
        if let Some(x) = &self.xiu {
            out += &format!("xiu={x}\n");
        }
        out
    }
}

fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("zeta-tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

pub struct Setup {
    /// The settings.json candidates; missing files are skipped.
    pub settings: Vec<PathBuf>,
    pub state: PathBuf,
    pub zeta: PathBuf,
    pub dry_run: bool,
}

fn note(out: &mut impl Write, text: &str) -> Result<(), (u8, String)> {
    writeln!(out, "{text}").map_err(|e| (1, e.to_string()))
}

impl Setup {
    fn say(&self, out: &mut impl Write, action: &str) -> Result<(), (u8, String)> {
        let prefix = if self.dry_run { "dry run: would " } else { "" };
        note(out, &format!("{prefix}{action}"))
    }

    pub fn install(&self, xiu: &mut impl Xiu, out: &mut impl Write) -> Outcome {
        let earlier = match fs::read_to_string(&self.state) {
            Ok(text) => State::parse(&text).unwrap_or_default(),
            Err(_) => State::default(),
        };
        let mut state = State {
            terminals: earlier.terminals.clone(),
            xiu: earlier.xiu.clone(),
        };
        let mut planned = vec![];
        for path in &self.settings {
            let Ok(text) = fs::read_to_string(path) else {
                continue;
            };
            let (next, change) = install_text(&text, &self.zeta)
                .map_err(|e| (1, format!("zeta: {}: {e}; nothing changed", path.display())))?;
            let Some(change) = change else {
                note(
                    out,
                    &format!("{}: zeta is already the default profile", path.display()),
                )?;
                continue;
            };
            planned.push((path.clone(), text, next, change));
        }
        if planned.is_empty() && self.settings.iter().all(|p| !p.exists()) {
            note(out, "no Windows Terminal settings.json found")?;
        }
        for (path, _, _, change) in &planned {
            if change.created > 0 {
                self.say(out, &format!("add the zeta profile to {}", path.display()))?;
            }
            self.say(
                out,
                &format!(
                    "set defaultProfile to {} in {} (was {}), copy kept in {}",
                    change.guid,
                    path.display(),
                    change.previous.as_deref().unwrap_or("unset"),
                    backup_path(path).display()
                ),
            )?;
        }
        self.say(
            out,
            &format!("save the previous defaults in {}", self.state.display()),
        )?;
        if self.dry_run {
            note(out, "Xiu: no default-shell setting yet; nothing to change")?;
            return Ok(0);
        }
        for (path, text, next, change) in planned {
            fs::write(backup_path(&path), &text)
                .map_err(|e| (1, format!("zeta: {}: {e}", backup_path(&path).display())))?;
            write_atomically(&path, next.as_bytes())
                .map_err(|e| (1, format!("zeta: {}: {e}", path.display())))?;
            // A second install keeps the first saved default.
            state.terminals.retain(|(p, _)| *p != path);
            state.terminals.push((path, change));
        }
        match xiu.set(&self.zeta) {
            Ok(Some(previous)) => {
                if state.xiu.is_none() {
                    state.xiu = Some(previous);
                }
            }
            Ok(None) => note(out, "Xiu: no default-shell setting yet; nothing changed")?,
            Err(e) => note(out, &format!("Xiu: {e}"))?,
        }
        if state.terminals.is_empty() && state.xiu.is_none() {
            return Ok(0);
        }
        write_atomically(&self.state, state.render().as_bytes())
            .map_err(|e| (1, format!("zeta: {}: {e}", self.state.display())))?;
        note(out, "zeta --revert-default puts the previous defaults back")?;
        Ok(0)
    }

    pub fn revert(&self, xiu: &mut impl Xiu, out: &mut impl Write) -> Outcome {
        let text = match fs::read_to_string(&self.state) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return fail(format!(
                    "zeta: --revert-default: no saved defaults in {}; nothing to revert",
                    self.state.display()
                ));
            }
            Err(e) => return fail(format!("zeta: {}: {e}", self.state.display())),
        };
        let Some(state) = State::parse(&text) else {
            return fail(format!(
                "zeta: {}: not a saved defaults state; nothing changed",
                self.state.display()
            ));
        };
        let mut writes = vec![];
        for (path, change) in &state.terminals {
            let Ok(current) = fs::read_to_string(path) else {
                note(out, &format!("{}: gone; skipped", path.display()))?;
                continue;
            };
            let (next, notes) = revert_text(&current, change)
                .map_err(|e| (1, format!("zeta: {}: {e}; nothing changed", path.display())))?;
            for n in notes {
                note(out, &format!("{}: {n}", path.display()))?;
            }
            self.say(
                out,
                &format!(
                    "restore defaultProfile {} in {}",
                    change.previous.as_deref().unwrap_or("(unset)"),
                    path.display()
                ),
            )?;
            writes.push((path.clone(), next));
        }
        self.say(out, &format!("remove {}", self.state.display()))?;
        if self.dry_run {
            return Ok(0);
        }
        for (path, next) in writes {
            write_atomically(&path, next.as_bytes())
                .map_err(|e| (1, format!("zeta: {}: {e}", path.display())))?;
        }
        if let Some(previous) = &state.xiu {
            xiu.restore(previous)
                .map_err(|e| (1, format!("zeta: Xiu: {e}")))?;
        }
        fs::remove_file(&self.state)
            .map_err(|e| (1, format!("zeta: {}: {e}", self.state.display())))?;
        note(out, "previous defaults restored")?;
        Ok(0)
    }
}

/// `%LOCALAPPDATA%\zeta\default-shell`, the Windows twin of the Linux state.
pub fn state_path(local_app_data: &Path) -> PathBuf {
    local_app_data.join("zeta").join("default-shell")
}

#[cfg(windows)]
pub fn cli(install: bool, dry_run: bool, out: &mut impl Write) -> Outcome {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| (1, "zeta: LOCALAPPDATA is not set".to_owned()))?;
    let zeta = std::env::current_exe()
        .map_err(|e| (1, format!("zeta: cannot find the zeta binary: {e}")))?;
    let setup = Setup {
        settings: locations(&local),
        state: state_path(&local),
        zeta,
        dry_run,
    };
    if install {
        setup.install(&mut XiuWithoutSetting, out)
    } else {
        setup.revert(&mut XiuWithoutSetting, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZETA: &str = r"C:\Tools\zeta\zeta.exe";

    const WITH_COMMENTS: &str = r#"// This file was initially generated by Windows Terminal
{
    "$schema": "https://aka.ms/terminal-profiles-schema",
    // the default
    "defaultProfile": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}",
    "profiles":
    {
        "defaults": {},
        "list":
        [
            /* PowerShell */
            {
                "guid": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}",
                "name": "Windows PowerShell"
            },
            {
                "guid": "{0caa0dad-35be-5f56-a8ff-afceeeaa6101}",
                "name": "Command Prompt", // cmd
            }
        ]
    }
}
"#;

    fn install(text: &str) -> (String, Change) {
        let (next, change) = install_text(text, Path::new(ZETA)).unwrap();
        (next, change.unwrap())
    }

    fn default_of(text: &str) -> Option<String> {
        let root = members_at(text, 0).unwrap();
        find(&root, "defaultProfile").and_then(|m| string_at(text, m.value))
    }

    #[test]
    fn install_keeps_comments_adds_the_profile_and_sets_the_default() {
        let (next, change) = install(WITH_COMMENTS);
        assert_eq!(
            change,
            Change {
                guid: GUID.into(),
                created: 1,
                previous: Some("{61c54bbd-c2c6-5271-96e7-009a87ff44bf}".into())
            }
        );
        assert_eq!(default_of(&next).as_deref(), Some(GUID));
        for kept in [
            "// This file was initially generated",
            "// the default",
            "/* PowerShell */",
            "// cmd",
        ] {
            assert!(next.contains(kept), "{kept} lost:\n{next}");
        }
        assert!(
            next.contains(r#""commandline": "\"C:\\Tools\\zeta\\zeta.exe\" -l""#),
            "{next}"
        );
        assert_eq!(zeta_profile(&next).unwrap().unwrap().1, GUID);
        // A second install changes nothing.
        let (again, none) = install_text(&next, Path::new(ZETA)).unwrap();
        assert_eq!((again.as_str(), none), (next.as_str(), None));
    }

    #[test]
    fn revert_restores_the_original_bytes() {
        let (next, change) = install(WITH_COMMENTS);
        let (back, notes) = revert_text(&next, &change).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(back, WITH_COMMENTS);
    }

    #[test]
    fn missing_profiles_list_and_default_are_added_and_reverted() {
        for original in [
            "{\n    \"theme\": \"dark\"\n}\n",
            "{\n    \"profiles\": { \"defaults\": {} }\n}\n",
            "{}",
            "{\n    \"profiles\": []\n}\n",
        ] {
            let (next, change) = install(original);
            assert_eq!(change.previous, None, "{original}");
            assert_eq!(default_of(&next).as_deref(), Some(GUID), "{next}");
            assert!(zeta_profile(&next).unwrap().is_some(), "{next}");
            let (back, _) = revert_text(&next, &change).unwrap();
            assert_eq!(back, original);
        }
    }

    #[test]
    fn an_existing_zeta_profile_is_reused_and_kept_on_revert() {
        let original = r#"{
    "defaultProfile": "{0caa0dad-35be-5f56-a8ff-afceeeaa6101}",
    "profiles": { "list": [
        { "guid": "{11111111-2222-3333-4444-555555555555}", "name": "zeta", "commandline": "zeta.exe" }
    ] }
}"#;
        let (next, change) = install(original);
        assert_eq!(change.created, 0);
        assert_eq!(change.guid, "{11111111-2222-3333-4444-555555555555}");
        assert_eq!(next.matches("\"name\": \"zeta\"").count(), 1);
        let (back, _) = revert_text(&next, &change).unwrap();
        assert_eq!(back, original);
    }

    #[test]
    fn a_default_changed_after_install_is_left_alone() {
        let (next, change) = install(WITH_COMMENTS);
        let moved = next.replace(
            &format!("\"defaultProfile\": \"{GUID}\""),
            "\"defaultProfile\": \"{0caa0dad-35be-5f56-a8ff-afceeeaa6101}\"",
        );
        let (back, notes) = revert_text(&moved, &change).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(
            default_of(&back).as_deref(),
            Some("{0caa0dad-35be-5f56-a8ff-afceeeaa6101}")
        );
        assert!(zeta_profile(&back).unwrap().is_none());
    }

    #[test]
    fn broken_json_is_refused() {
        for text in ["", "[]", "{ \"a\": ", "{ /* open"] {
            assert!(install_text(text, Path::new(ZETA)).is_err(), "{text}");
        }
    }

    #[derive(Default)]
    struct FakeXiu {
        set: Vec<PathBuf>,
        restored: Vec<String>,
    }

    impl Xiu for FakeXiu {
        fn set(&mut self, zeta: &Path) -> Result<Option<String>, String> {
            self.set.push(zeta.into());
            Ok(Some("shell://".into()))
        }
        fn restore(&mut self, previous: &str) -> Result<(), String> {
            self.restored.push(previous.into());
            Ok(())
        }
    }

    struct Host {
        dir: tempfile::TempDir,
    }

    impl Host {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let host = Self { dir };
            let store = &locations(host.dir.path())[0];
            fs::create_dir_all(store.parent().unwrap()).unwrap();
            fs::write(store, WITH_COMMENTS).unwrap();
            host
        }
        fn setup(&self, dry_run: bool) -> Setup {
            Setup {
                settings: locations(self.dir.path()),
                state: state_path(self.dir.path()),
                zeta: ZETA.into(),
                dry_run,
            }
        }
        fn store(&self) -> String {
            fs::read_to_string(&locations(self.dir.path())[0]).unwrap()
        }
    }

    fn run(setup: &Setup, install: bool, xiu: &mut FakeXiu) -> (Outcome, String) {
        let mut out = vec![];
        let result = if install {
            setup.install(xiu, &mut out)
        } else {
            setup.revert(xiu, &mut out)
        };
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn install_keeps_a_backup_and_revert_restores_terminal_and_xiu() {
        let host = Host::new();
        let setup = host.setup(false);
        let mut xiu = FakeXiu::default();
        let (result, out) = run(&setup, true, &mut xiu);
        assert_eq!(result, Ok(0), "{out}");
        let store = &locations(host.dir.path())[0];
        assert_eq!(
            fs::read_to_string(backup_path(store)).unwrap(),
            WITH_COMMENTS
        );
        assert_eq!(default_of(&host.store()).as_deref(), Some(GUID));
        assert_eq!(xiu.set, [PathBuf::from(ZETA)]);
        let state = fs::read_to_string(&setup.state).unwrap();
        assert!(
            state.contains("{61c54bbd-c2c6-5271-96e7-009a87ff44bf}"),
            "{state}"
        );
        assert!(state.contains("\nxiu=shell://\n"), "{state}");
        // A second install keeps the first saved default.
        assert_eq!(run(&setup, true, &mut xiu).0, Ok(0));
        assert_eq!(fs::read_to_string(&setup.state).unwrap(), state);

        let (result, out) = run(&setup, false, &mut xiu);
        assert_eq!(result, Ok(0), "{out}");
        assert_eq!(host.store(), WITH_COMMENTS);
        assert_eq!(xiu.restored, ["shell://"]);
        assert!(!setup.state.exists());
        // Nothing left to revert.
        let (result, _) = run(&setup, false, &mut xiu);
        assert!(result.unwrap_err().1.contains("nothing to revert"));
    }

    #[test]
    fn dry_run_changes_nothing() {
        let host = Host::new();
        let setup = host.setup(true);
        let mut xiu = FakeXiu::default();
        let (result, out) = run(&setup, true, &mut xiu);
        assert_eq!(result, Ok(0));
        assert!(out.contains("dry run: would add the zeta profile"), "{out}");
        assert_eq!(host.store(), WITH_COMMENTS);
        assert!(!setup.state.exists());
        assert!(!backup_path(&locations(host.dir.path())[0]).exists());
        assert!(xiu.set.is_empty());
    }

    #[test]
    fn every_known_location_is_covered() {
        let host = Host::new();
        for path in &locations(host.dir.path())[1..] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}").unwrap();
        }
        let setup = host.setup(false);
        assert_eq!(run(&setup, true, &mut FakeXiu::default()).0, Ok(0));
        for path in locations(host.dir.path()) {
            let text = fs::read_to_string(&path).unwrap();
            assert_eq!(
                default_of(&text).as_deref(),
                Some(GUID),
                "{}",
                path.display()
            );
        }
        assert_eq!(run(&setup, false, &mut FakeXiu::default()).0, Ok(0));
        for path in &locations(host.dir.path())[1..] {
            assert_eq!(fs::read_to_string(path).unwrap(), "{}");
        }
    }
}
