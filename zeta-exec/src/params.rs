// Follows zsh Src/params.c (parameter tables, local levels and getindex).
// Paul Falstad's zsh notice applies. See LICENSE.md.
use super::*;
use std::ffi::OsString;

/// A path-compressed binary trie. Each branch records the first distinct bit
/// of its two subtrees. Snapshot writes detach only branches leading to the key.
#[derive(Default, Clone)]
pub(super) struct Variables(Option<Arc<Node>>);

#[derive(Clone)]
enum Node {
    Leaf(Arc<String>, Arc<Parameter>),
    Branch {
        bit: usize,
        children: [Arc<Node>; 2],
    },
}

// A leading one distinguishes each byte from the zero end-of-key marker.
// Left-to-right traversal consequently preserves BTreeMap's string ordering.
fn direction(name: &str, bit: usize) -> usize {
    let Some(byte) = name.as_bytes().get(bit / 9) else {
        return 0;
    };
    match bit % 9 {
        0 => 1,
        offset => usize::from((byte >> (8 - offset)) & 1),
    }
}

impl Node {
    fn leaf(&self, name: &str) -> (&String, &Arc<Parameter>) {
        let mut node = self;
        loop {
            match node {
                Self::Leaf(key, value) => return (key, value),
                Self::Branch { bit, children } => node = &children[direction(name, *bit)],
            }
        }
    }

    fn value_mut<'a>(node: &'a mut Arc<Self>, name: &str) -> &'a mut Arc<Parameter> {
        match Arc::make_mut(node) {
            Self::Leaf(_, value) => value,
            Self::Branch { bit, children } => {
                Self::value_mut(&mut children[direction(name, *bit)], name)
            }
        }
    }

    fn split(node: &mut Arc<Self>, bit: usize, side: usize, leaf: Arc<Self>) {
        if let Self::Branch { bit: next, .. } = node.as_ref()
            && *next < bit
            && let Self::Branch {
                bit: next,
                children,
            } = Arc::make_mut(node)
        {
            let Self::Leaf(key, _) = leaf.as_ref() else {
                unreachable!()
            };
            let i = direction(key, *next);
            return Self::split(&mut children[i], bit, side, leaf);
        }
        let mut children = [leaf, node.clone()];
        if side == 1 {
            children.swap(0, 1);
        }
        *node = Arc::new(Self::Branch { bit, children });
    }

    fn remove_child(node: &mut Arc<Self>, name: &str) {
        let Self::Branch { bit, children } = Arc::make_mut(node) else {
            unreachable!()
        };
        let i = direction(name, *bit);
        if matches!(children[i].as_ref(), Self::Leaf(..)) {
            *node = children[1 - i].clone();
        } else {
            Self::remove_child(&mut children[i], name);
        }
    }
}

impl Variables {
    pub(super) fn get(&self, name: &str) -> Option<&Parameter> {
        self.shared(name).map(Arc::as_ref)
    }
    fn shared(&self, name: &str) -> Option<&Arc<Parameter>> {
        let (key, value) = self.0.as_ref()?.leaf(name);
        (key == name).then_some(value)
    }
    pub(super) fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
    pub(super) fn keys(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(k, _)| k)
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &Parameter)> {
        let mut stack: Vec<_> = self.0.as_deref().into_iter().collect();
        std::iter::from_fn(move || {
            loop {
                match stack.pop()? {
                    Node::Leaf(k, v) => return Some((k.as_ref(), v.as_ref())),
                    Node::Branch { children, .. } => {
                        stack.push(&children[1]);
                        stack.push(&children[0]);
                    }
                }
            }
        })
    }
    pub(super) fn insert(&mut self, name: String, value: Parameter) {
        self.put(name, Arc::new(value));
    }
    fn put(&mut self, name: String, value: Arc<Parameter>) -> Option<Arc<Parameter>> {
        let Some(root) = &mut self.0 else {
            self.0 = Some(Arc::new(Node::Leaf(Arc::new(name), value)));
            return None;
        };
        let (other, _) = root.leaf(&name);
        if *other == name {
            return Some(std::mem::replace(Node::value_mut(root, &name), value));
        }
        let prefix = other
            .bytes()
            .zip(name.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let mut bit = prefix * 9;
        if let (Some(a), Some(b)) = (other.as_bytes().get(prefix), name.as_bytes().get(prefix)) {
            bit += 1 + (a ^ b).leading_zeros() as usize;
        }
        let side = direction(&name, bit);
        Node::split(root, bit, side, Arc::new(Node::Leaf(Arc::new(name), value)));
        None
    }
    pub(super) fn replace(&mut self, name: String, value: Parameter) -> Option<Parameter> {
        self.put(name, Arc::new(value)).map(Arc::unwrap_or_clone)
    }
    pub(super) fn remove(&mut self, name: &str) {
        if !self.contains_key(name) {
            return;
        }
        let root = self.0.as_mut().unwrap();
        if matches!(root.as_ref(), Node::Leaf(..)) {
            self.0 = None;
        } else {
            Node::remove_child(root, name);
        }
    }
    pub(super) fn get_mut(&mut self, name: &str) -> Option<&mut Parameter> {
        self.get(name)?;
        Some(Arc::make_mut(Node::value_mut(self.0.as_mut()?, name)))
    }

    /// Skip an entire identical subtree when producing a standby delta.
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn changes(
        &self,
        old: &Self,
        mut visit: impl FnMut(&str, &Parameter) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let Some(root) = &self.0 else { return Ok(()) };
        let mut stack = vec![(root, old.0.as_ref())];
        while let Some((node, previous)) = stack.pop() {
            if previous.is_some_and(|p| Arc::ptr_eq(node, p)) {
                continue;
            }
            match node.as_ref() {
                Node::Leaf(k, v) => {
                    if old
                        .get(k)
                        .is_none_or(|p| !std::ptr::eq(p, v.as_ref()) && p != v.as_ref())
                    {
                        visit(k, v)?;
                    }
                }
                Node::Branch { bit, children } => {
                    let matched = previous.and_then(|p| match p.as_ref() {
                        Node::Branch { bit: n, children } if n == bit => Some(children),
                        _ => None,
                    });
                    for i in [1, 0] {
                        stack.push((&children[i], matched.map(|c| &c[i])));
                    }
                }
            }
        }
        Ok(())
    }
}

#[test]
fn variable_snapshot_keeps_untouched_index_branches() {
    let mut vars = Variables::default();
    for key in ["bar", "b", "foo", "foobar", "food", ""] {
        vars.insert(key.into(), Parameter::default());
    }
    let old = vars.clone();
    vars.get_mut("food").unwrap().data = Data::Scalar(vec![1]);
    let left = |v: &Variables| match v.0.as_deref().unwrap() {
        Node::Branch { children, .. } => children[0].clone(),
        _ => panic!(),
    };
    assert!(Arc::ptr_eq(&left(&vars), &left(&old)));
    vars.remove("b");
    vars.remove("");
    assert_eq!(
        vars.keys().map(String::as_str).collect::<Vec<_>>(),
        ["bar", "foo", "foobar", "food"]
    );
    assert!(old.contains_key("b"));
    assert!(old.get("food") != vars.get("food"));
}

#[cfg(test)]
impl std::ops::Index<&str> for Variables {
    type Output = Parameter;
    fn index(&self, name: &str) -> &Self::Output {
        self.get(name).unwrap()
    }
}

#[derive(PartialEq, Clone, Debug)]
pub(crate) enum Data {
    Scalar(Vec<u8>),
    Array(Vec<Vec<u8>>),
    Association(Arc<BTreeMap<Vec<u8>, Vec<u8>>>),
}
impl Default for Data {
    fn default() -> Self {
        Self::Scalar(vec![])
    }
}
impl Data {
    pub(super) fn association(entries: BTreeMap<Vec<u8>, Vec<u8>>) -> Self {
        Self::Association(Arc::new(entries))
    }
    fn retain_unique(values: &mut Vec<Vec<u8>>) {
        let mut seen = HashSet::new();
        values.retain(|v| seen.insert(v.clone()));
    }
    pub fn fields(self) -> Vec<Vec<u8>> {
        match self {
            Self::Scalar(v) => vec![v],
            Self::Array(v) => v,
            Self::Association(v) => Arc::unwrap_or_clone(v).into_values().collect(),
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

/// Startup specials the fork creates for every shell: the running executable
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
    for (name, default) in [("COLUMNS", 0), ("LINES", 0), ("MAILCHECK", 60)] {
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

// The fork's PM_READONLY_SPECIAL parameters, including the punctuation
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

// Use the terminal's last access time when one of the shell's standard
// descriptors is a tty. The fork reports -1 without a terminal.
fn tty_idle() -> Option<u64> {
    #[cfg(unix)]
    {
        use std::{io::IsTerminal, os::fd::AsFd};
        let (input, output, error) = (io::stdin(), io::stdout(), io::stderr());
        let tty = [input.as_fd(), output.as_fd(), error.as_fd()]
            .into_iter()
            .filter_map(|fd| fd.try_clone_to_owned().ok().map(std::fs::File::from))
            .find(IsTerminal::is_terminal)?;
        let accessed = tty.metadata().ok()?.accessed().ok()?;
        Some(accessed.elapsed().ok()?.as_secs())
    }
    #[cfg(not(unix))]
    None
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
    pub hide_value: bool,
    pub named_directory: bool,
    pub reference_depth: Option<usize>,
    pub reference_upscope: bool,
    pub reference_expired: bool,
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
    parameter: Option<Arc<Parameter>>,
    environment: Option<OsString>,
    special: Option<Special>,
    pub(super) private: bool,
}

#[derive(Clone)]
enum Special {
    HiddenPath,
    Seconds(std::time::Instant, f64),
    Random(u32),
    OldPwd(Option<PathBuf>),
    Argv(Arc<Vec<Vec<u8>>>),
}

pub(crate) fn identifier(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit()) && zeta_lex::base_identifier(name)
}

pub(super) fn subscript_range(sub: &str) -> Option<(&str, &str)> {
    if !sub.contains(',') {
        return None;
    }
    let mut quote = None;
    let mut depth = 0usize;
    let mut chars = sub.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' && quote != Some('\'') {
            chars.next();
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            match c {
                '\'' | '"' | '\x60' => quote = Some(c),
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => return Some((&sub[..i], &sub[i + 1..])),
                _ => {}
            }
        }
    }
    None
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
           print -r -- "$v[(s[::])2]" "$v[(s[::])-1]" "$v[(s[::])1,(s[::])2]""#,
        dir.path(),
    );
    assert_eq!(err, "");
    assert_eq!(out, "two words last a:b::two words\n");
}

#[test]
fn word_subscript_escaped_separator() {
    let dir = tempfile::tempdir().unwrap();
    let (_, out, err) = tests::eval_at(
        r#"v=$'one\ttwo words\tthree'
           print -r -- "$v[(ps:\t:)2]""#,
        dir.path(),
    );
    assert_eq!(err, "");
    assert_eq!(out, "two words\n");
}

enum WordSplit {
    Ifs,
    Lines,
    Separator(Vec<u8>),
}

impl WordSplit {
    fn ranges(&self, value: &[u8], ifs: &[u8]) -> Vec<std::ops::Range<usize>> {
        let sep = match self {
            Self::Ifs => return expansion::field_ranges(value, ifs, &[]),
            Self::Lines => return expansion::field_ranges(value, b"\n", &[]),
            Self::Separator(sep) => sep,
        };
        let mut ranges = Vec::new();
        let mut start = 0;
        while start < value.len() {
            let end = value[start..]
                .windows(sep.len())
                .position(|w| w == sep)
                .map_or(value.len(), |i| start + i);
            if start < end {
                ranges.push(start..end);
            }
            start = end + sep.len();
        }
        ranges
    }
}

#[derive(Default)]
struct SearchFlags<'a> {
    words: Option<WordSplit>,
    mode: &'a str,
    exact: bool,
    count: Option<&'a str>,
    begin: Option<&'a str>,
}

impl<'a> SearchFlags<'a> {
    fn prefix(sub: &'a str) -> Result<(Self, &'a str)> {
        if !sub.starts_with('(') {
            return Ok((Self::default(), sub));
        }
        let end = expansion::balanced(sub, '(', ')')?;
        let flags =
            Self::parse(&sub[1..end - 1]).ok_or_else(|| Fault::error("invalid subscript flags"))?;
        Ok((flags, &sub[end..]))
    }

    fn parse(mut flags: &'a str) -> Option<Self> {
        let mut search = Self::default();
        let mut word_mode = false;
        let mut escapes = false;
        while !flags.is_empty() {
            let (letter, rest) = flags.split_at_checked(1)?;
            flags = rest;
            match letter {
                "e" => search.exact = true,
                "r" | "R" | "i" | "I" | "K" | "k" => search.mode = letter,
                "w" => {
                    word_mode = true;
                    search.words.get_or_insert(WordSplit::Ifs);
                }
                "f" => search.words = Some(WordSplit::Lines),
                "p" => escapes = true,
                "n" | "b" | "s" => {
                    let open = flags.chars().next()?;
                    let close = match open {
                        '(' => ')',
                        '[' => ']',
                        '{' => '}',
                        '<' => '>',
                        other => other,
                    };
                    let (expr, tail) = flags[open.len_utf8()..].split_once(close)?;
                    if letter == "s" {
                        let mut sep = Vec::new();
                        if escapes {
                            output::escapes(expr.as_bytes(), &mut sep, false);
                        } else {
                            sep.extend_from_slice(expr.as_bytes());
                        }
                        if sep.is_empty() {
                            return None;
                        }
                        search.words = Some(WordSplit::Separator(sep));
                    } else if letter == "n" {
                        search.count = Some(expr);
                    } else {
                        search.begin = Some(expr);
                    }
                    flags = tail;
                }
                _ => return None,
            }
        }
        if escapes && !matches!(search.words, Some(WordSplit::Separator(_))) {
            return None;
        }
        if search.words.is_some()
            && (matches!(search.mode, "k" | "K")
                || search.mode.is_empty() && (search.count.is_some() || search.begin.is_some()))
        {
            return None;
        }
        // A separator alone splits numeric subscripts, but pattern searches
        // still operate on characters unless (w) selects word mode.
        if !word_mode
            && !search.mode.is_empty()
            && matches!(search.words, Some(WordSplit::Separator(_)))
        {
            search.words = None;
        }
        Some(search)
    }
}

/// A subscript led by a search flag such as (i) or (r).
pub(super) fn search_subscript(sub: &str) -> bool {
    SearchFlags::prefix(sub).is_ok_and(|(f, _)| !f.mode.is_empty())
}

pub(super) fn subscript_flag(flag: &str) -> bool {
    SearchFlags::parse(flag).is_some()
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

/// The other half of a special tied pair, as zsh 5.9 pairs them.
pub(super) fn special_tie_partner(name: &str) -> Option<&'static str> {
    const PAIRS: [(&str, &str); 8] = [
        ("PATH", "path"),
        ("FPATH", "fpath"),
        ("MANPATH", "manpath"),
        ("CDPATH", "cdpath"),
        ("MODULE_PATH", "module_path"),
        ("FIGNORE", "fignore"),
        ("MAILPATH", "mailpath"),
        ("PSVAR", "psvar"),
    ];
    PAIRS.iter().find_map(|&(s, a)| match name {
        _ if name == s => Some(a),
        _ if name == a => Some(s),
        _ => None,
    })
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
        self.restore_one(&name, saved);
        let result = operation(self, &name);
        let updated = self.snapshot(&name);
        self.scopes[i].insert(name.clone(), updated);
        self.restore_one(&name, active);
        result
    }

    pub(crate) fn next_random(&mut self) -> u32 {
        self.random = self.random.wrapping_mul(1103515245).wrapping_add(12345);
        (self.random >> 16) & 32767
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
        if let Some(db) = self.variables.get(name).and_then(|p| p.database.as_ref()) {
            return db.read().ok().map(Value::Computed);
        }
        if !prompt_names(name).is_empty() {
            let p = self.current(name);
            return (!p.unset)
                .then(|| Value::Computed(if format { p.expanded_value() } else { p.data }));
        }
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
            "EUID" | "UID" | "GID" | "EGID" => platform::identity(name).to_string(),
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
            "OPTIND" if !self.variables.contains_key(name) => "1".into(),
            "KEYTIMEOUT" | "WORDCHARS"
                if self.options.contains_id(opt!("interactive"))
                    && !self.variables.contains_key(name)
                    && self.environment.get(name).is_none() =>
            {
                match name {
                    "KEYTIMEOUT" => "40",
                    "WORDCHARS" => "*?_-.[]~=/&;!#$%^(){}<>",
                    _ => "",
                }
                .into()
            }
            "SECONDS" => {
                let elapsed = self.seconds_offset + self.seconds.elapsed().as_secs_f64();
                match self.current(name).number {
                    Numeric::Fixed(p) => format!("{elapsed:.p$}"),
                    Numeric::Scientific(p) => format!("{:.*e}", p.saturating_sub(1), elapsed),
                    _ => self.elapsed_seconds().to_string(),
                }
            }
            "RANDOM" => self.next_random().to_string(),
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
                        self.environment
                            .get(name)
                            .map(|s| Value::Computed(Data::Scalar(s.as_encoded_bytes().into())))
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
            let names: Vec<String> = self.scopes[i]
                .iter()
                .filter(|&(_, v)| v.private)
                .map(|(k, _)| k.clone())
                .collect();
            for name in names {
                let current = self.snapshot(&name);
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
            self.scopes[i].insert(name.clone(), outer);
            self.restore_one(&name, current);
        }
    }

    pub(super) fn export_hidden_privates(&self, environment: &mut platform::Environment) {
        for (i, name, saved) in &self.hidden_privates {
            if let Some(value) = &saved.environment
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
                parameter: Some(p.clone()),
                environment: self.environment.get(name).map(OsString::from),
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
                parameter: saved.parameter.clone(),
                environment: saved.environment.clone(),
                special: None,
                private: false,
            };
        }
        Saved {
            parameter: if prompt_names(name).is_empty() {
                self.variables.shared(storage).cloned()
            } else {
                Some(Arc::new(self.current(name)))
            },
            environment: self.environment.get(storage).map(OsString::from),
            special: match name {
                "SECONDS" => Some(Special::Seconds(self.seconds, self.seconds_offset)),
                "RANDOM" => Some(Special::Random(self.random)),
                "OLDPWD" => Some(Special::OldPwd(self.old_cwd.clone())),
                "argv" => Some(Special::Argv(self.positional.clone())),
                _ => None,
            },
            private: false,
        }
    }
    pub fn restore_one(&mut self, name: &str, entry: Saved) {
        self.restore_entry(std::borrow::Cow::Borrowed(name), entry);
    }
    pub fn restore(&mut self, saved: HashMap<String, Saved>) {
        for (name, entry) in saved {
            self.restore_entry(std::borrow::Cow::Owned(name), entry);
        }
    }
    fn restore_entry(&mut self, name: std::borrow::Cow<'_, str>, entry: Saved) {
        let storage = if let Some(storage) = path_scalar(&name)
            && !matches!(entry.special, Some(Special::HiddenPath))
        {
            self.variables.remove(&name);
            std::borrow::Cow::Borrowed(storage)
        } else {
            name
        };
        match entry.special {
            Some(Special::Seconds(start, offset)) => {
                self.seconds = start;
                self.seconds_offset = offset;
            }
            Some(Special::Random(seed)) => self.random = seed,
            Some(Special::OldPwd(path)) => self.old_cwd = path,
            Some(Special::Argv(args)) => self.positional = args,
            Some(Special::HiddenPath) | None => {}
        }
        if let Some(v) = entry.environment {
            self.environment.set(&storage, &v);
        } else if self.environment.get(&storage).is_some() {
            self.environment.remove(&storage);
        }
        if let Some(v) = entry.parameter {
            self.update_prompt_peers(&storage, &v);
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
                self.hash_commands("hash", b"", &[[key, b"=", value].concat()], fds)?;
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
                    self.hash_commands("unhash", b"", &[key.into()], fds)?;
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
            b"on" => self.option(&key, true),
            b"off" => self.option(&key, false),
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
            && (path_scalar(name).is_some() || matches!(name, "PATH" | "FPATH" | "MANPATH"))
            && !self.variables.get(name).is_some_and(|p| p.hide_special)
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
        if param.live && !param.hide_special && self.modules.resolve('p', name) {
            return self.store_table(name, param, fds);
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
            return Ok(());
        }
        let state = &mut *self.state;
        if !param.hide_special
            && let Some(editor) = &mut state.editor
            && let Some(result) = editor.set(name, &param.data, &state.history)
        {
            return result;
        }
        if !param.hide_special
            && let Some(storage) = path_scalar(name)
        {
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
                        saved.environment = Some(word::native(bytes)?.to_owned());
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
    pub(super) fn store_single(&mut self, name: &str, mut param: Parameter) -> Result<()> {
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
        } else if !(cfg!(windows)
            && param.tied_to.as_ref().is_some_and(|(peer, _)| {
                peer.eq_ignore_ascii_case(name)
                    && self
                        .variables
                        .get(peer)
                        .is_some_and(|p| p.exported && !p.unset)
            }))
        {
            // On Windows an array named "outer" shares an environment slot
            // with the exported scalar "OUTER". Only its scalar owns the slot.
            self.environment.remove(name);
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
        self.update_prompt_peers(name, &param);
        self.variables.insert(name.to_owned(), param);
        if name == "CURSOR_FORM" && self.editor.is_some() {
            self.cursor_context_changed()?;
        }
        Ok(())
    }
    // The prompt names expose the same text but each binding keeps its own flags.
    fn update_prompt_peers(&mut self, name: &str, param: &Parameter) {
        if !param.hide_special {
            for &peer in prompt_names(name) {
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
            "HISTCMD" => self
                .active_event
                .unwrap_or(self.history.number + 1)
                .to_string(),
            "LINENO" => self.line.to_string(),
            "PPID" => self.parent_pid.to_string(),
            "TTYIDLE" => tty_idle().map_or_else(|| "-1".into(), |seconds| seconds.to_string()),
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

    pub fn current(&self, name: &str) -> Parameter {
        let prompts = prompt_names(name);
        if let Some(&storage) = prompts.first() {
            return self.variables.get(name).cloned().unwrap_or_else(|| {
                let default = match storage {
                    "PS1" if self.options.contains_id(opt!("interactive")) => "%m%# ",
                    "PS2" if self.options.contains_id(opt!("interactive")) => "%_> ",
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
                    data: Data::Association(self.hlgroups.0.clone()),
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
        let mut p = self.variables.get(name).cloned().unwrap_or_else(|| {
            let env = self.environment.get(name);
            Parameter {
                data: Data::Scalar(env.map_or_else(Vec::new, |s| s.as_encoded_bytes().to_vec())),
                exported: env.is_some(),
                ..Default::default()
            }
        });
        if p.number == Numeric::None && special_type(name).is_some_and(SpecialType::numeric) {
            p.number = Numeric::Integer(10);
        }
        if self.is_path_tie(name)
            && let Some(peer) = special_tie_partner(name)
        {
            p.tied_to = Some((peer.to_owned(), b':'));
        } else if name == "UID" {
            let uid = platform::identity(name);
            p.data = Data::Scalar(uid.to_string().into_bytes());
            p.number = Numeric::Integer(10);
            p.numeric_value = Some(arithmetic::Number::Int(i64::from(uid)));
        }
        p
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
        self.assign_direct(target, data, append, fds)?;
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
            && self.get(name).is_none()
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
                        .ok_or_else(|| Fault::error("invalid subscript"))?,
                ),
            )
        } else {
            (target, None)
        };
        if index.is_none()
            && let Ok(i) = name.parse::<usize>()
        {
            let slot = if i == 0 {
                if self.options.contains_id(opt!("posixargzero")) {
                    return Err(Fault::error("read-only variable: 0"));
                }
                &mut self.argzero
            } else if i <= 1_000_000 {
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
        if !identifier(name) {
            if readonly_special(name) {
                self.abort_expansion();
            }
            return Err(Fault::error(format!("not an identifier: {target}")));
        }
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
            return Err(Fault::error(format!("read-only variable: {name}")));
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
                    return self.mapfile_write(&key, &data.scalar(), append);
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
                return Err(Fault::error(
                    "bad set of key/value pairs for associative array",
                ));
            }
            if name == "mapfile" {
                for pair in pairs.as_chunks::<2>().0 {
                    self.mapfile_write(&pair[0], &pair[1], false)?;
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
                    return Err(Fault::error(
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
        // A simple subscript cannot run commands or rebind the array. Update
        // an ordinary stored association without copying every unrelated entry.
        if let Some(key) = index.map(|s| s.strip_prefix("(e)").unwrap_or(s))
            && !key.is_empty()
            && key
                .trim_start_matches('$')
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !key.strip_prefix('$').is_some_and(|n| {
                self.variables
                    .get(n)
                    .is_some_and(|p| p.reference_depth.is_some())
            })
            && !matches!(data, Data::Array(_))
            && !self.options.contains_id(opt!("allexport"))
            && let Some(p) = self.variables.get(name)
            && !p.readonly
            && !p.unset
            && !p.live
            && p.database.is_none()
            && !p.exported
            && p.tied_to.is_none()
            && matches!(p.data, Data::Association(_))
            && prompt_names(name).is_empty()
            && path_scalar(name).is_none()
            && name != "argv"
            && !readonly_special(name)
            && self
                .editor
                .as_ref()
                .is_none_or(|editor| editor.parameter(name).is_none())
        {
            let key = self.association_key(key, fds)?;
            let Data::Association(map) = &mut self.variables.get_mut(name).unwrap().data else {
                unreachable!()
            };
            let map = Arc::make_mut(map);
            if append {
                map.entry(key).or_default().extend(data.scalar());
            } else {
                map.insert(key, data.scalar());
            }
            return Ok(());
        }
        let mut param = self.for_update(name)?;
        if matches!(name, "HISTSIZE" | "SAVEHIST" | "ZLE_RPROMPT_INDENT") && !param.hide_special {
            param.number = Numeric::Integer(10);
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
                return Err(Fault::error(format!("read-only variable: {name}")));
            }
            return Err(Fault::error(format!(
                "{name}: can't modify read-only parameter"
            )));
        }
        if param.readonly {
            // Arithmetic commands handle the fault themselves (status 2).
            if readonly_special(name) && self.math_depth == self.math_calls {
                self.abort_expansion();
            }
            return Err(Fault::error(format!("read-only variable: {name}")));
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
            (Data::Scalar(value), Some(sub)) if !matches!(param.number, Numeric::None) => {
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
                self.resolve_indices(sub, value.len(), Some(name), None)?;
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
                    let map = Arc::make_mut(map);
                    if matches!(index, "*" | "@")
                        || matches!(data, Data::Array(_))
                        || index
                            .strip_prefix('(')
                            .and_then(|s| s.split_once(')'))
                            .is_some_and(|(flags, _)| {
                                flags.contains(['i', 'I', 'r', 'R', 'k', 'K'])
                            })
                    {
                        return Err(Fault::error(format!(
                            "{name}: attempt to set slice of associative array"
                        )));
                    }
                    let key =
                        self.association_key(index.strip_prefix("(e)").unwrap_or(index), fds)?;
                    if param.live && !param.hide_special {
                        let mut value = if append {
                            map.remove(&key).unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        value.extend(data.scalar());
                        return self.set_table_entry(name, &key, &value, fds);
                    }
                    let value = map.entry(key).or_default();
                    if !append {
                        value.clear();
                    }
                    value.extend(data.scalar());
                }
                current => {
                    let scalar = matches!(current, Data::Scalar(_)) && self.get(name).is_some();
                    let array_rhs = matches!(data, Data::Array(_));
                    if scalar && array_rhs {
                        return Err(Fault::error(format!(
                            "{name}: attempt to assign array value to non-array"
                        )));
                    }
                    let mut values = if scalar {
                        characters(&current.clone().scalar())
                    } else if matches!(current, Data::Array(_)) {
                        current.clone().fields()
                    } else {
                        vec![]
                    };
                    let (mut start, end) = self.resolve_indices(
                        index,
                        values.len(),
                        Some(name),
                        Some((current, fds)),
                    )?;
                    if start < 0 && end < 0 && index.trim_start().starts_with('-') {
                        values.splice(0..0, data.fields());
                        *current = if scalar {
                            Data::Scalar(values.concat())
                        } else {
                            Data::Array(values)
                        };
                        return self.store_param(name, param, fds);
                    }
                    if append {
                        // += addresses the end of the slice even if its start follows its end.
                        start = end.max(0);
                    }
                    if index.contains(',') && end >= 0 {
                        start = start.max(0);
                    }
                    if !(0..=1_000_000).contains(&start) {
                        return Err(Fault::error(format!(
                            "{name}: assignment to invalid subscript range"
                        )));
                    }
                    let start = start as usize;
                    if start > values.len() {
                        values.resize(start, vec![]);
                    }
                    let stop = end
                        .saturating_add(1)
                        .clamp(start as i64, values.len() as i64)
                        as usize;
                    let mut replacement = data.fields();
                    if append && array_rhs {
                        values.splice(stop..stop, replacement);
                    } else {
                        if append && let Some(first) = replacement.first_mut() {
                            first.splice(0..0, values[start..stop].concat());
                        }
                        values.splice(start..stop, replacement);
                    }
                    *current = if scalar {
                        Data::Scalar(values.concat())
                    } else {
                        Data::Array(values)
                    };
                }
            }
        } else {
            if matches!(data, Data::Array(_)) {
                if matches!(param.data, Data::Scalar(_)) {
                    param.case = None;
                    param.justification = None;
                }
                param.number = Numeric::None;
                param.numeric_value = None;
            }
            if let Data::Association(old) = &param.data {
                let pairs = data.fields();
                if !pairs.len().is_multiple_of(2) {
                    return Err(Fault::error(
                        "bad set of key/value pairs for associative array",
                    ));
                }
                let mut map = if append && !(param.live && set_by_entry(name)) {
                    (**old).clone()
                } else {
                    BTreeMap::new()
                };
                for pair in pairs.as_chunks::<2>().0 {
                    map.insert(pair[0].clone(), pair[1].clone());
                }
                data = Data::association(map);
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
                let value = match param.number {
                    Numeric::Integer(base) => self.integer_text(n.integer(), base, true),
                    Numeric::Fixed(_) | Numeric::Scientific(_) if !n.float().is_finite() => {
                        n.text()
                    }
                    Numeric::Fixed(p) => format!("{:.*}", p, n.float()),
                    Numeric::Scientific(p) => {
                        let s = format!("{:.*e}", p.saturating_sub(1), n.float());
                        let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
                        format!("{mantissa}e{:+03}", exp.parse::<i32>().unwrap_or(0))
                    }
                    Numeric::None => unreachable!(),
                };
                data = Data::Scalar(value.into_bytes());
            }
            match name {
                "HISTSIZE" | "SAVEHIST" if !param.hide_special => {
                    let n = param
                        .numeric_value
                        .unwrap_or(arithmetic::Number::Int(0))
                        .integer()
                        .max(i64::from(name == "HISTSIZE"));
                    param.numeric_value = Some(arithmetic::Number::Int(n));
                    data = Data::Scalar(n.to_string().into_bytes());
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
                    self.random = self
                        .math(&String::from_utf8_lossy(&data.scalar()))?
                        .integer() as u32;
                    return Ok(());
                }
                "UID" if !param.hide_special => {
                    let uid = param
                        .numeric_value
                        .ok_or_else(|| {
                            Fault::error("UID: attempt to assign array value to non-array")
                        })?
                        .integer() as u32;
                    return self.change_user_id(uid);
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

    fn change_user_id(&self, uid: u32) -> Result<()> {
        if uid == platform::identity("UID") {
            return Ok(());
        }
        #[cfg(unix)]
        let message = {
            // An embedded shell must leave its host's credentials alone.
            let code = if uid == libc::uid_t::MAX {
                libc::EINVAL
            } else if self.owns_process && platform::single_threaded() {
                match platform::set_user_id(uid) {
                    Ok(()) => return Ok(()),
                    Err(err) => err.raw_os_error().unwrap_or(libc::EPERM),
                }
            } else {
                libc::EPERM
            };
            String::from_utf8_lossy(&platform::readiness::error_text(code)).into_owned()
        };
        #[cfg(windows)]
        let message = "Operation not permitted";
        Err(Fault {
            keep_command_list: true,
            ..Fault::error(format!("failed to change user ID: {message}"))
        })
    }

    pub(super) fn indices(&mut self, sub: &str, len: usize) -> Result<(i64, i64)> {
        self.resolve_indices(sub, len, None, None)
    }

    pub(super) fn resolve_indices(
        &mut self,
        sub: &str,
        len: usize,
        assignment: Option<&str>,
        search: Option<(&Data, &Descriptors)>,
    ) -> Result<(i64, i64)> {
        let (first, last) = subscript_range(sub).map_or((sub, None), |(a, b)| (a, Some(b)));
        if first.trim().is_empty() || last.is_some_and(|s| s.trim().is_empty()) {
            return Err(Fault::error("invalid subscript"));
        }
        let ksh = self.options.contains_id(opt!("ksharrays"));
        let zero = self.options.contains_id(opt!("kshzerosubscript"));
        // Keep searches one-based until both endpoints are known. Zero is
        // before the first element, even when KSH_ARRAYS numbers it zero.
        let mut position = |expr: &str, endpoint| -> Result<i64> {
            if let Some((data, fds)) = search
                && expr.starts_with('(')
                && SearchFlags::prefix(expr).is_ok_and(|(f, _)| !f.mode.is_empty())
            {
                let value = self
                    .subscript_part(data.clone(), expr, fds, endpoint, true)?
                    .unwrap_or_default()
                    .scalar();
                return String::from_utf8_lossy(&value)
                    .parse()
                    .map_err(|_| Fault::error("invalid subscript"));
            }
            let n = if let Some((_, fds)) = search
                && assignment.is_none()
            {
                let text = self.scalar(expr, fds)?;
                self.math(&String::from_utf8_lossy(&text))?.integer()
            } else {
                self.math(expr)?.integer()
            };
            Ok(if ksh && n >= 0 {
                n.saturating_add(1)
            } else {
                n
            })
        };
        let start = position(first, false)?;
        let end = if let Some(s) = last {
            position(s, true)?
        } else {
            start
        };
        // KSH_ZERO_SUBSCRIPT aliases [0,0] to [1,1], but [1,0] stays
        // empty. A reverse miss at the end must not consume element one.
        if start == 0 && end == 0 {
            if zero {
                return Ok((0, 0));
            }
            if let Some(name) = assignment {
                return Err(Fault::error(format!(
                    "{name}: assignment to invalid subscript range"
                )));
            }
        }
        let index = |n: i64| if n < 0 { len as i64 + n } else { n - 1 };
        Ok((index(start), index(end)))
    }
    pub(super) fn association_key(&mut self, sub: &str, fds: &Descriptors) -> Result<Vec<u8>> {
        // A subscript consumes escapes for paired delimiters and substitutions.
        // Other escaped characters, including wildcards, keep their backslash.
        if !sub.contains(['\\', '"']) || sub.starts_with('$') || sub.starts_with("\"$") {
            return self.scalar(sub, fds);
        }
        let mut spelling = String::new();
        let mut chars = sub.chars();
        while let Some(c) = chars.next() {
            if c == '"' {
                spelling.push('\\');
            }
            spelling.push(c);
            if c == '\\'
                && let Some(next) = chars.next()
            {
                if !"[]{}()\\$\x60\n".contains(next) {
                    spelling.push('\\');
                }
                if next == '"' {
                    spelling.push('\\');
                }
                spelling.push(next);
            }
        }
        self.scalar(&spelling, fds)
    }

    // Plain numeric indices need only the requested span. As in characters(),
    // invalid UTF-8 makes each byte a separate element for subscripting.
    pub(super) fn numeric_subscript(
        &mut self,
        data: &Data,
        sub: &str,
        fds: &Descriptors,
    ) -> Result<Option<Data>> {
        let key = self.scalar(sub, fds)?;
        let len = data.length();
        let (first, last) = self.indices(&String::from_utf8_lossy(&key), len)?;
        let single = subscript_range(sub).is_none();
        Ok(Self::subscript_slice(data, len, first, last, single))
    }

    fn subscript_slice(
        data: &Data,
        len: usize,
        first: i64,
        last: i64,
        single: bool,
    ) -> Option<Data> {
        if single && !(0..len as i64).contains(&first) {
            return None;
        }
        let start = first.clamp(0, len as i64) as usize;
        let end = if single {
            start + 1
        } else {
            last.saturating_add(1).clamp(start as i64, len as i64) as usize
        };
        Some(match data {
            Data::Array(values) if single => Data::Scalar(values[start].clone()),
            Data::Array(values) => Data::Array(values[start..end].to_vec()),
            Data::Scalar(bytes) => {
                let span = if len == bytes.len() {
                    &bytes[start..end]
                } else {
                    let text = std::str::from_utf8(bytes).unwrap();
                    let offset = |i| text.char_indices().nth(i).map_or(bytes.len(), |(at, _)| at);
                    &bytes[offset(start)..offset(end)]
                };
                Data::Scalar(span.to_vec())
            }
            Data::Association(_) => unreachable!(),
        })
    }

    pub fn subscript(&mut self, data: Data, sub: &str, fds: &Descriptors) -> Result<Option<Data>> {
        if matches!(sub, "@" | "*") {
            return Ok(Some(data));
        }
        self.subscript_part(data, sub, fds, false, false)
    }

    fn subscript_part(
        &mut self,
        data: Data,
        sub: &str,
        fds: &Descriptors,
        endpoint: bool,
        index_only: bool,
    ) -> Result<Option<Data>> {
        let whole = sub;
        let (flags, sub) = SearchFlags::prefix(sub)?;
        let flag = flags.mode;
        let range = subscript_range(sub);
        let (end_flags, end) = match range {
            Some((_, right)) if !matches!(data, Data::Association(_)) => {
                SearchFlags::prefix(right)?
            }
            _ => (SearchFlags::default(), ""),
        };
        if (flags.words.is_some() || end_flags.words.is_some())
            && flag.is_empty()
            && end_flags.mode.is_empty()
        {
            let first = range.map_or(sub, |(left, _)| left);
            let end = range.map(|_| end);
            if let Data::Scalar(value) = &data {
                let mut locate = |expr: &str,
                                  split: Option<&WordSplit>|
                 -> Result<Option<std::ops::Range<usize>>> {
                    let ranges = if let Some(split) = split {
                        split.ranges(value, &self.ifs())
                    } else {
                        let mut offset = 0;
                        characters(value)
                            .iter()
                            .map(|c| {
                                let start = offset;
                                offset += c.len();
                                start..offset
                            })
                            .collect()
                    };
                    let text = self.scalar(expr, fds)?;
                    let (index, _) = self.indices(&String::from_utf8_lossy(&text), ranges.len())?;
                    Ok(usize::try_from(index)
                        .ok()
                        .and_then(|i| ranges.get(i))
                        .cloned())
                };
                let Some(start) = locate(first, flags.words.as_ref())? else {
                    return Ok(None);
                };
                let last = if let Some(end) = end {
                    locate(end, end_flags.words.as_ref())?.map_or(value.len(), |r| r.end)
                } else {
                    start.end
                };
                return Ok(Some(Data::Scalar(
                    value.get(start.start..last).unwrap_or_default().to_vec(),
                )));
            }
            let subscript = match end {
                Some(end) => format!("{first},{end}"),
                None => first.to_owned(),
            };
            return self.subscript(data, &subscript, fds);
        }
        if !index_only
            && !matches!(data, Data::Association(_))
            && range.is_some()
            && (!flag.is_empty() || !end_flags.mode.is_empty())
        {
            let len = data.length();
            let (first, last) = self.resolve_indices(whole, len, None, Some((&data, fds)))?;
            return Ok(Self::subscript_slice(&data, len, first, last, false));
        }
        let key = if flags.exact && !flag.is_empty() {
            let mut key = Vec::new();
            for c in self.scalar(sub, fds)? {
                key.push(b'\\');
                key.push(c);
            }
            key
        } else if matches!(flag, "" | "k" | "K") && matches!(data, Data::Association(_)) {
            self.association_key(sub, fds)?
        } else if flag.is_empty() {
            self.scalar(sub, fds)?
        } else {
            self.parameter_pattern(sub, fds, expansion::PatternUse::Subscript)?
                .0
        };
        if let Data::Association(map) = data {
            if flag.is_empty() {
                return Ok(map.get(&key).cloned().map(Data::Scalar));
            }
            if matches!(flag, "k" | "K") {
                let mut selected = BTreeMap::new();
                for (k, v) in map.iter() {
                    let hit = if pattern::plain(k) {
                        k == &key
                    } else {
                        self.compile_pattern(k).is_ok_and(|pat| pat.matches(&key))
                    };
                    if hit {
                        selected.insert(k.clone(), v.clone());
                        if flag == "k" {
                            break;
                        }
                    }
                }
                return Ok(Some(Data::association(selected)));
            }
            let pattern = self.compile_pattern(&key)?;
            if flag.eq_ignore_ascii_case("r") {
                let mut selected = BTreeMap::new();
                for (k, v) in Arc::unwrap_or_clone(map) {
                    if pattern.matches(&v) {
                        selected.insert(k, v);
                        if flag == "r" {
                            break;
                        }
                    }
                }
                // Uppercase searches return a collection even for zero hits.
                // RC_EXPAND_PARAM distinguishes that from a missing scalar.
                return Ok(
                    (flag == "R" || !selected.is_empty()).then_some(Data::association(selected))
                );
            }
            let mut found = vec![];
            for (field, _) in Arc::unwrap_or_clone(map) {
                if pattern.matches(&field) {
                    found.push(field);
                    if matches!(flag, "i" | "r") {
                        break;
                    }
                }
            }
            return Ok((flag == "I" || !found.is_empty()).then_some(Data::Array(found)));
        }
        // Match whole words like array elements, retaining their source
        // offsets for (wi)/(wI) and range endpoints.
        let mut words = None;
        let scalar = matches!(&data, Data::Scalar(_)) && flags.words.is_none();
        let mut fields = match (data, &flags.words) {
            (Data::Scalar(value), Some(split)) => {
                let ranges = split.ranges(&value, &self.ifs());
                let fields = ranges.iter().map(|r| value[r.clone()].to_vec()).collect();
                words = Some((value, ranges));
                fields
            }
            (Data::Scalar(value), None) => characters(&value),
            (other, _) => other.fields(),
        };
        if !flag.is_empty() {
            let mut key = key;
            if scalar && endpoint {
                key.insert(0, b'*');
            } else if scalar {
                key.push(b'*');
            }
            // Invalid search patterns have the same index and range semantics
            // as a valid pattern with no hits.
            let pattern = self.compile_pattern(&key).ok();
            let count = match flags.count {
                Some(expr) => self.math(expr)?.integer(),
                None => 1,
            };
            let reverse = matches!(flag, "I" | "R") ^ (count < 0);
            let skip = count.unsigned_abs().max(1) - 1;
            let len = fields.len() as i64;
            let start = match flags.begin {
                Some(expr) => match self.math(expr)?.integer() {
                    n if n < 0 => len.saturating_add(n),
                    n => (n - 1).max(0),
                },
                None if reverse => len - 1,
                None => 0,
            };
            // Decode the scalar once; each candidate is then a slice rather than a new
            // concatenation. Invalid UTF-8 decodes per slice, so it keeps the copying path.
            let joined = if scalar { fields.concat() } else { Vec::new() };
            let decoded = std::str::from_utf8(&joined).is_ok().then(|| {
                let mut ends = Vec::with_capacity(fields.len());
                fields.iter().fold(0, |at, f| {
                    let at = at + std::str::from_utf8(f).map_or(0, |f| f.chars().count());
                    ends.push(at);
                    at
                });
                (pattern::chars(&joined), ends)
            });
            let test = |&i: &usize| {
                let Some(pattern) = &pattern else {
                    return false;
                };
                if let (true, Some((all, ends))) = (scalar, &decoded) {
                    let start = if i == 0 { 0 } else { ends[i - 1] };
                    pattern.matches_chars(if endpoint {
                        &all[..ends[i]]
                    } else {
                        &all[start..]
                    })
                } else if scalar && endpoint {
                    pattern.matches(&fields[..=i].concat())
                } else if scalar {
                    pattern.matches(&fields[i..].concat())
                } else {
                    pattern.matches(&fields[i])
                }
            };
            let found = if reverse {
                (0..start.saturating_add(1).clamp(0, len) as usize)
                    .rev()
                    .filter(test)
                    .nth(skip as usize)
            } else {
                (start.clamp(0, len) as usize..fields.len())
                    .filter(test)
                    .nth(skip as usize)
            };
            let found = found.or_else(|| {
                (!index_only
                    && flag == "R"
                    && self.options.contains_id(opt!("kshzerosubscript"))
                    && !fields.is_empty())
                .then_some(0)
            });
            return Ok(if index_only || flag.eq_ignore_ascii_case("i") {
                let index = if let Some((value, ranges)) = words {
                    found.map_or(0, |i| {
                        let range = &ranges[i];
                        let end = endpoint && index_only;
                        let offset = if end { range.end } else { range.start };
                        std::str::from_utf8(&value[..offset]).map_or(offset, |s| s.chars().count())
                            + usize::from(!end)
                    })
                } else {
                    found.map_or(if reverse { 0 } else { fields.len() + 1 }, |i| i + 1)
                };
                let index = if !index_only && self.options.contains_id(opt!("ksharrays")) {
                    index.saturating_sub(1)
                } else {
                    index
                };
                Some(Data::Scalar(index.to_string().into_bytes()))
            } else {
                found.map(|i| Data::Scalar(fields[i].clone()))
            });
        }
        let (first, last) = self.indices(&String::from_utf8_lossy(&key), fields.len())?;
        if subscript_range(sub).is_none() {
            return Ok(usize::try_from(first)
                .ok()
                .and_then(|i| fields.get_mut(i))
                .map(std::mem::take)
                .map(Data::Scalar));
        }
        let slice = fields
            .get(
                first.max(0) as usize
                    ..last.saturating_add(1).clamp(0, fields.len() as i64) as usize,
            )
            .unwrap_or_default()
            .to_vec();
        Ok(Some(if scalar {
            Data::Scalar(slice.concat())
        } else {
            Data::Array(slice)
        }))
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
    if !bytes.is_empty()
        && bytes
            .iter()
            .all(|b| !b.is_ascii_control() && !b" \t\n\\'\"`$*?[](){}|;&<>!#~^=".contains(b))
    {
        return bytes.to_vec();
    }
    if bytes == b"'" {
        return b"\\'".into();
    }
    let mut out = vec![b'\''];
    for &b in bytes {
        if b == b'\'' {
            out.extend(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}
impl Parameter {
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
    pub fn type_description(&self, name: &str, local: bool) -> String {
        let mut words = vec![];
        match self.number {
            Numeric::Integer(base) => {
                words.push("integer".to_owned());
                if base != 10 {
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
    pub fn declaration(
        &self,
        name: &str,
        one_per_line: bool,
        command: &str,
        peer: Option<&Parameter>,
    ) -> Vec<u8> {
        let mut flags = String::new();
        match self.data {
            Data::Array(_) => flags.push('a'),
            Data::Association(_) => flags.push('A'),
            _ => {}
        }
        if self.reference_depth.is_some() {
            flags.push('n');
        }
        if self.readonly && command != "readonly" {
            flags.push('r');
        }
        if let Some(case) = self.case {
            flags.push(if case { 'u' } else { 'l' });
        }
        if self.hide_special {
            flags.push('h');
        }
        if self.hide_value {
            flags.push('H');
        }
        if self.tagged {
            flags.push('t');
        }
        if self.unique {
            flags.push('U');
        }
        if self.exported && command != "export" {
            flags.push('x');
        }
        if peer.is_some() {
            flags.push('T');
        }
        match self.number {
            Numeric::Integer(base) => {
                flags.push('i');
                if base != 10 {
                    flags.push_str(&base.to_string());
                }
            }
            // zsh never lists a float's precision, only its form.
            Numeric::Fixed(_) => flags.push('F'),
            Numeric::Scientific(_) => flags.push('E'),
            _ => {}
        }
        let mut out = command.as_bytes().to_vec();
        out.push(b' ');
        if let Some(j) = self.justification {
            out.push(b'-');
            if matches!(self.number, Numeric::Fixed(_) | Numeric::Scientific(_)) {
                // Floats share the dash with the justification: -FL6.
                out.extend(flags.bytes());
                flags.clear();
            }
            if j.left {
                out.push(b'L');
            }
            if j.zero || !j.left {
                out.push(if j.zero { b'Z' } else { b'R' });
            }
            out.extend(format!("{} ", j.width).bytes());
        }
        if !flags.is_empty() {
            out.push(b'-');
            out.extend(flags.bytes());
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
            out.extend(array.assignment_text(array_name, one_per_line, false));
            if *sep != b':' {
                out.push(b' ');
                out.extend(declaration_word(if *sep == 0 {
                    &[]
                } else {
                    std::slice::from_ref(sep)
                }));
            }
        } else {
            out.extend(self.assignment_text(name, one_per_line, false));
        }
        out
    }
    pub fn assignment_text(&self, name: &str, one_per_line: bool, display: bool) -> Vec<u8> {
        let mut out = name.as_bytes().to_vec();
        if self.unset {
            return out;
        }
        out.push(b'=');
        if matches!(self.number, Numeric::Integer(_))
            && let Some(n) = self.numeric_value
        {
            out.extend(n.integer().to_string().bytes());
            return out;
        }
        let word = |v: &[u8]| {
            // A NUL between printable bytes is a $'...' \C-@ escape. Any other
            // control, including a value that is only NUL, stays in the caret
            // form so a later listing can show '^@' and '\t'.
            if !display && v.contains(&0) {
                return expansion::dollar_quote(v, true);
            }
            if display
                && v.contains(&0)
                && v.iter().any(|b| !b.is_ascii_control())
                && v.iter().all(|b| *b == 0 || !b.is_ascii_control())
            {
                return expansion::dollar_quote(v, true);
            }
            let quoted = declaration_word(v);
            if !display {
                return quoted;
            }
            let mut text = vec![];
            for b in quoted {
                match b {
                    b'\t' => text.extend(b"\\t"),
                    b'\n' => text.extend(b"\\n"),
                    127 => text.extend(b"^?"),
                    0..32 => text.extend([b'^', b + 64]),
                    _ => text.push(b),
                }
            }
            text
        };
        let items = match &self.data {
            Data::Scalar(v) => {
                out.extend(word(v));
                return out;
            }
            Data::Array(v) => v.iter().map(|v| word(v)).collect::<Vec<_>>(),
            Data::Association(map) => {
                let mut items: Vec<_> = map.iter().collect();
                if display {
                    items.sort_by_key(|(k, _)| k.first().is_some_and(u8::is_ascii_control));
                }
                items
                    .into_iter()
                    .map(|(k, v)| [&b"["[..], &word(k), b"]=", &word(v)].concat())
                    .collect()
            }
        };
        out.push(b'(');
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
        "4 2\n3 second third third\n4 猫b b missing\nfirst second third\n"
    );
}

#[cfg(test)]
#[path = "tests/e01_warn_posix.rs"]
mod e01_warn_posix;

#[cfg(test)]
#[path = "tests/e03posix.rs"]
mod e03posix;
