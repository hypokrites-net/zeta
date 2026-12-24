// Follows zsh Src/parse.c (bin_zcompile and the dump files). Paul Falstad's
// notice applies. See THIRD-PARTY-NOTICES.md.
// zsh dump files contain two copies of the same programs, one for
// each byte order. Offsets in the directory are in words, lengths in bytes.
use super::*;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 4] = &[7, 6, 5, 4];
const SWAPPED_MAGIC: &[u8; 4] = &[4, 5, 6, 7];
/// The versions whose wordcode is the same: the releases from 5.9 to 5.9.3 and
/// the development version after them. New files carry ZSH_VERSION.
const VERSIONS: [&str; 5] = ["5.9", "5.9.1", "5.9.2", "5.9.3", "5.9.999.3-test"];
const HEADER: usize = 48;
/// The header and the word after it, the length of the directory.
const PREAMBLE: usize = HEADER + 4;
const DESCRIPTION: usize = 24;
const MAPPED: u8 = 1;
const OTHER: u8 = 2;
const MAX_ENTRIES: usize = 100_000;
const MAX_NAME: usize = 4096;
const MAX_HALF: usize = 0xff_ffff;
const MAX_SOURCE: usize = zeta_lex::MAX_SOURCE_BYTES as usize;

#[derive(Clone, Copy, Default, PartialEq)]
enum Style {
    #[default]
    Inherit,
    Ksh,
    Zsh,
}

impl Style {
    fn ksh(self) -> Option<bool> {
        match self {
            Self::Inherit => None,
            Self::Ksh => Some(true),
            Self::Zsh => Some(false),
        }
    }
}

struct Entry {
    label: Vec<u8>,
    style: Style,
    program: Program,
}

impl Entry {
    fn name(&self) -> &[u8] {
        self.label.rsplit(|&b| b == b'/').next().unwrap_or_default()
    }
}

/// The directory of a dump file. Programs are read one at a time, when a
/// function is wanted.
struct Digest {
    mapped: bool,
    version: String,
    /// Where the little-endian copy starts.
    base: u64,
    /// Where the other copy starts.
    other: u64,
    entries: Vec<Description>,
}

impl Digest {
    fn find(&self, name: &[u8]) -> Checked<&Description> {
        let mut entries = self.entries.iter();
        entries.find(|e| e.name() == name).ok_or(Damage::Foreign)
    }
}

struct Description {
    label: Vec<u8>,
    tail: usize,
    style: Style,
    start: u64,
    len: usize,
    patterns: usize,
    code_len: usize,
}

impl Description {
    fn name(&self) -> &[u8] {
        &self.label[self.tail..]
    }
}

/// Why a dump file cannot be used.
enum Damage {
    /// Not a dump file, or cut off. Lookups pass over it without a word.
    Foreign,
    /// A dump file whose directory is damaged. zsh always says so.
    Directory,
    Version(String),
    /// The description of this function cannot be right.
    Description(String),
}

impl Damage {
    fn message(&self, label: &str) -> String {
        match self {
            Self::Foreign | Self::Directory => format!("invalid zwc file: {label}"),
            Self::Version(version) => {
                format!("zwc file has wrong version (zsh-{version}): {label}")
            }
            Self::Description(name) => format!("{label}: invalid description: {name}"),
        }
    }

    /// What a lookup says before it goes on to the next file.
    fn notice(&self, label: &str) -> Option<String> {
        matches!(self, Self::Directory | Self::Description(_)).then(|| self.message(label))
    }
}

type Checked<T> = std::result::Result<T, Damage>;

#[derive(Default)]
struct CompileOpts {
    no_alias: bool,
    style: Style,
    mapped: Option<bool>,
    defined: bool,
    patterns: bool,
    autoload_sources: bool,
    examine: bool,
}

pub(super) fn is_digest(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().ends_with(b".zwc")
}

pub(super) fn normalize_dir(cwd: &Path, dir: &Path) -> PathBuf {
    let joined = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        cwd.join(dir)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        cwd.to_path_buf()
    } else {
        out
    }
}

/// `dir.zwc` sits beside the directory, not inside it.
pub(super) fn directory_digest(dir: &Path) -> Option<PathBuf> {
    if is_digest(dir) && dir.is_file() {
        return Some(dir.to_owned());
    }
    let name = dir.file_name()?;
    if name.is_empty() {
        return None;
    }
    let mut zwc = name.to_os_string();
    zwc.push(".zwc");
    Some(dir.parent().unwrap_or(Path::new("")).join(zwc))
}

/// The text of a function, still to be read or decoded from a dump file.
pub(super) enum Code {
    Plain(File),
    /// The text, and whether to load it in the style of ksh.
    Compiled(Vec<u8>, Option<bool>),
}

impl Code {
    pub(super) fn read(self, path: &Path, ksh: bool) -> Result<(Vec<u8>, bool)> {
        match self {
            Self::Plain(file) => Ok((read_file(file, path)?, ksh)),
            Self::Compiled(source, style) => Ok((source, style.unwrap_or(ksh))),
        }
    }
}

/// A dump file holds each program twice, once for each byte order. Only a
/// damaged one has two different programs. zsh reads its own copy and would
/// run whatever that says.
fn same_copies(file: &mut File, name: &[u8]) -> std::result::Result<(), Damage> {
    let digest = read_directory(file)?;
    let entry = digest.find(name)?;
    let ours = entry.program(file, digest.base, u32::from_le_bytes)?;
    let theirs = entry.program(file, digest.other, u32::from_be_bytes)?;
    if ours.code != theirs.code || ours.strings != theirs.strings {
        let name = String::from_utf8_lossy(name).into_owned();
        return Err(Damage::Description(name));
    }
    Ok(())
}

fn refusal(label: &str, name: &[u8]) -> String {
    format!(
        "{label}: invalid or unsupported wordcode: {}",
        String::from_utf8_lossy(name)
    )
}

pub(super) enum Hit {
    Use(Vec<u8>, Option<bool>),
    /// The wordcode is intact as far as its description goes, but it is
    /// damaged inside or uses syntax without a decoder.
    Refuse(String),
    Miss,
}

/// The dump files for `name` in a directory, in the order zsh tries them:
/// the directory's own digest, unless the function's file is newer.
pub(super) fn candidates(single: PathBuf, digest: Option<PathBuf>) -> Vec<PathBuf> {
    match digest {
        Some(digest) if preferred(&digest, &single) => vec![digest, single],
        _ => vec![single],
    }
}

impl Shell<'_> {
    /// The compiled form of a file to source: `path.zwc` when it is not older
    /// than the file, or `path` itself when that is a dump file with an entry
    /// of its own name.
    pub(super) fn sourced(
        &mut self,
        path: &Path,
        label: &str,
        fds: &Descriptors,
    ) -> Result<Option<Arc<functions::FunctionTree>>> {
        let Some(name) = path.file_name() else {
            return Ok(None);
        };
        let name = name.as_encoded_bytes();
        let (dump, label) = if is_digest(path) {
            (path.to_owned(), label.to_owned())
        } else {
            (with_suffix(path), format!("{label}.zwc"))
        };
        if preferred(&dump, path)
            && let Ok(mut file) = open(&dump, &self.automatic_fpath)
            && let Err(damage) = same_copies(&mut file, name)
        {
            if let Some(notice) = damage.notice(&label) {
                self.report_at(Fault::error(notice), fds, self.line);
            }
            return Ok(None);
        }
        let text = match self.prefer(&dump, &label, path, name, false, fds) {
            Hit::Use(text, _) => text,
            Hit::Refuse(message) => return Err(Fault::error(message)),
            Hit::Miss => return Ok(None),
        };
        // Aliases were expanded when the file was compiled.
        match self.compile_file(text, &label, true)?.tree {
            Ok(tree) => Ok(Some(tree)),
            Err(_) if path.is_file() => Ok(None),
            Err(_) => Err(Fault::error(refusal(&label, name))),
        }
    }

    /// Use `zwc` for `name` when it is a current digest and not older than
    /// `plain`. A damaged one is reported as `label` and passed over, as in
    /// zsh.
    pub(super) fn prefer(
        &mut self,
        zwc: &Path,
        label: &str,
        plain: &Path,
        name: &[u8],
        protect: bool,
        fds: &Descriptors,
    ) -> Hit {
        if !preferred(zwc, plain) {
            return Hit::Miss;
        }
        let mut file = match open(zwc, &self.automatic_fpath) {
            Ok(file) => file,
            // What cannot be read is not there.
            Err(_) => return Hit::Miss,
        };
        let program = read_directory(&mut file).and_then(|digest| {
            let entry = digest.find(name)?;
            let program = entry.program(&mut file, digest.base, u32::from_le_bytes)?;
            Ok((program, entry.style))
        });
        let (program, style) = match program {
            Ok(found) => found,
            Err(damage) => {
                if let Some(notice) = damage.notice(label) {
                    self.report_at(Fault::error(notice), fds, self.line);
                }
                return Hit::Miss;
            }
        };
        match program.decode(protect) {
            Some(source) => Hit::Use(source, style.ksh()),
            None if plain.is_file() => Hit::Miss,
            None => Hit::Refuse(refusal(label, name)),
        }
    }
}

impl Shell<'_> {
    pub(super) fn zcompile(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let (mut opts, args) = parse_args(args)?;
        let Some((output_arg, inputs)) = args.split_first() else {
            return Err(Fault::error("too few arguments"));
        };
        if opts.examine {
            return examine(
                output_arg,
                inputs,
                &self.place(),
                &self.automatic_fpath,
                fds,
            );
        }
        if (opts.defined || opts.autoload_sources) && self.options.contains_id(opt!("kshautoload"))
        {
            let warning = Fault {
                builtin: Some("zcompile"),
                ..Fault::error("functions will use zsh style autoloading")
            };
            self.report_at(warning, fds, self.line);
        }
        let output = digest_argument(&self.place(), output_arg)?;
        let entries = if opts.defined || opts.autoload_sources {
            self.compile_defined(inputs, &opts, fds)?
        } else {
            let mut entries = Vec::new();
            let mut size = 0;
            let inputs = if inputs.is_empty() { args } else { inputs };
            for input in inputs {
                match input.as_slice() {
                    b"-k" => opts.style = Style::Ksh,
                    b"-z" => opts.style = Style::Zsh,
                    _ => {
                        let path = absolute(&self.place(), input)?;
                        if path.is_dir() {
                            for file in directory_files(&path)? {
                                let mut label = input.clone();
                                if !label.ends_with(b"/") {
                                    label.push(b'/');
                                }
                                label.extend(file_name(&file)?);
                                let entry = self.compile_file_entry(&file, label, &opts, fds)?;
                                add_entry(&mut entries, &mut size, entry)?;
                            }
                        } else {
                            if path == output && path.is_file() {
                                return Err(Fault::error("output file is also an input"));
                            }
                            let entry =
                                self.compile_file_entry(&path, input.clone(), &opts, fds)?;
                            add_entry(&mut entries, &mut size, entry)?;
                        }
                    }
                }
            }
            entries
        };
        let bytes = encode(&entries, opts.mapped)?;
        publish(&output, &bytes).map_err(|e| Fault::path(&output.to_string_lossy(), e))?;
        Ok(0)
    }

    pub(super) fn autoload_wordcode(
        &mut self,
        args: &[Vec<u8>],
        flags: &str,
        preload: bool,
        builtin: &'static str,
        fds: &Descriptors,
    ) -> i32 {
        let ksh = flags.contains('k')
            || !flags.contains('z') && self.options.contains_id(opt!("kshautoload"));
        let sticky = self.sticky.clone();
        let mut status = 0;
        // Every file is tried. The status is that of the last one.
        for arg in args {
            let digest = digest_argument(&self.place(), arg)
                .and_then(|path| Ok((read_digest(&path, &self.automatic_fpath, arg)?, path)));
            let (digest, path) = match digest {
                Ok(found) => found,
                Err(mut error) => {
                    error.builtin = Some(builtin);
                    status = self.report_at(error, fds, self.line);
                    continue;
                }
            };
            status = 0;
            for entry in digest.entries {
                let name = entry.name().to_vec();
                self.functions.insert(
                    name.clone(),
                    functions::Function {
                        kind: functions::FunctionKind::Pending {
                            path: Some(path.clone()),
                            ksh,
                            // Alias expansion already took place at compile time.
                            no_alias: true,
                            explicit_style: true,
                            fallback: false,
                        },
                        sticky: sticky.clone(),
                        trace: Default::default(),
                    },
                );
                if preload && let Err(error) = self.load_function(&name, fds) {
                    status = self.report_at(error, fds, self.line);
                    if self.jump.is_some() {
                        return status;
                    }
                }
            }
        }
        status
    }

    fn compile_defined(
        &mut self,
        names: &[Vec<u8>],
        opts: &CompileOpts,
        fds: &Descriptors,
    ) -> Result<Vec<Entry>> {
        let selected = if names.is_empty() {
            self.functions.keys().cloned().collect()
        } else if opts.patterns {
            let mut matched = Vec::new();
            for pattern in names {
                matched.extend(self.matching_functions(pattern)?);
                if matched.len() > MAX_ENTRIES {
                    return Err(too_large());
                }
            }
            matched
        } else {
            names.to_vec()
        };
        if selected.is_empty() {
            return Err(Fault::error("no functions"));
        }
        let mut entries = Vec::new();
        let mut size = 0;
        for name in selected {
            add_entry(
                &mut entries,
                &mut size,
                self.compile_defined_one(&name, opts, fds)?,
            )?;
        }
        Ok(entries)
    }

    fn matching_functions(&self, pattern: &[u8]) -> Result<Vec<Vec<u8>>> {
        let compiled = pattern::Pattern::compile(
            pattern,
            self.options.contains_id(opt!("extendedglob")),
            pattern::Flags::default(),
        )?;
        let mut hits: Vec<_> = self
            .functions
            .keys()
            .filter(|name| compiled.matches(name))
            .cloned()
            .collect();
        hits.sort();
        Ok(hits)
    }

    fn compile_defined_one(
        &mut self,
        name: &[u8],
        opts: &CompileOpts,
        fds: &Descriptors,
    ) -> Result<Entry> {
        let label = String::from_utf8_lossy(name);
        let function = self
            .functions
            .get(name)
            .cloned()
            .ok_or_else(|| Fault::error(format!("unknown function: {label}")))?;
        let (program, style) = match &function.kind {
            functions::FunctionKind::Pending {
                path,
                ksh,
                no_alias,
                explicit_style,
                fallback,
            } => {
                if !opts.autoload_sources {
                    return Err(Fault::error(format!("function is not loaded: {label}")));
                }
                let (src, code) = self
                    .autoload_file(name, path.as_deref(), *fallback, fds)
                    .map_err(|_| Fault::error(format!("can't load function: {label}")))?;
                let ksh = if *explicit_style {
                    *ksh
                } else {
                    self.options.contains_id(opt!("kshautoload"))
                };
                let (raw, ksh) = code.read(&src, ksh)?;
                let style = match opts.style {
                    Style::Inherit if ksh => Style::Ksh,
                    Style::Inherit => Style::Zsh,
                    style => style,
                };
                (
                    self.checked_program(raw, &label, opts.no_alias || *no_alias)?,
                    style,
                )
            }
            _ if !opts.defined => {
                return Err(Fault::error(format!("function is already loaded: {label}")));
            }
            functions::FunctionKind::Defined(def) => {
                (Program::compile(def.tree()?, true)?, Style::Zsh)
            }
            functions::FunctionKind::Body { tree, .. } => {
                (Program::compile(tree, false)?, Style::Zsh)
            }
        };
        Ok(Entry {
            label: name.to_vec(),
            style,
            program,
        })
    }

    fn compile_file_entry(
        &mut self,
        path: &Path,
        mut label: Vec<u8>,
        opts: &CompileOpts,
        fds: &Descriptors,
    ) -> Result<Entry> {
        let file = File::open(path).map_err(|_| {
            Fault::error(format!(
                "can't open file: {}",
                String::from_utf8_lossy(&label)
            ))
        })?;
        if !file.metadata()?.is_file() {
            return Err(Fault::error(format!(
                "can't read file: {}",
                String::from_utf8_lossy(&label)
            )));
        }
        let shown = String::from_utf8_lossy(&label).into_owned();
        let raw = read_file(file, path)?;
        if cfg!(windows) {
            for byte in &mut label {
                if *byte == b'\\' {
                    *byte = b'/';
                }
            }
        }
        let compiled = self.compile_file(raw, &shown, opts.no_alias)?;
        let program = match compiled.tree {
            Ok(tree) => Program::compile(&tree, false)?,
            Err(error) => {
                self.report_at(Fault::error(error.message), fds, error.line);
                return Err(Fault::error(format!("can't read file: {shown}")));
            }
        };
        Ok(Entry {
            label,
            style: opts.style,
            program,
        })
    }

    fn checked_program(&mut self, raw: Vec<u8>, label: &str, no_alias: bool) -> Result<Program> {
        let compiled = self.compile_file(raw, label, no_alias)?;
        match compiled.tree {
            Ok(tree) => Program::compile(&tree, false),
            Err(error) => Err(Fault::error(format!(
                "{label}:{}: {}",
                error.line, error.message
            ))),
        }
    }
}

fn examine(
    arg: &[u8],
    names: &[Vec<u8>],
    cwd: &Path,
    automatic: &fpath::Automatic,
    fds: &Descriptors,
) -> Result<i32> {
    let path = digest_argument(cwd, arg)?;
    let digest = read_digest(&path, automatic, arg)?;
    if !names.is_empty() {
        let present: HashSet<_> = digest.entries.iter().map(Description::name).collect();
        return Ok(i32::from(
            names.iter().any(|n| !present.contains(n.as_slice())),
        ));
    }
    let mode = if digest.mapped { "mapped" } else { "read" };
    let mut list = format!("zwc file ({mode}) for zsh-{}\n", digest.version).into_bytes();
    for entry in &digest.entries {
        list.extend(&entry.label);
        list.push(b'\n');
    }
    platform::file(fds, 1)?.write_all(&list)?;
    Ok(0)
}

fn parse_args(mut args: &[Vec<u8>]) -> Result<(CompileOpts, &[Vec<u8>])> {
    let mut opts = CompileOpts::default();
    let illegal = || Fault::error("illegal combination of options");
    while let Some((arg, rest)) = args.split_first() {
        if arg == b"--" {
            args = rest;
            break;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            break;
        }
        args = rest;
        for &flag in &arg[1..] {
            match flag {
                b'U' => opts.no_alias = true,
                b'z' if opts.style != Style::Ksh => opts.style = Style::Zsh,
                b'k' if opts.style != Style::Zsh => opts.style = Style::Ksh,
                b'R' if opts.mapped != Some(true) => opts.mapped = Some(false),
                b'M' if opts.mapped != Some(false) => opts.mapped = Some(true),
                b'z' | b'k' | b'R' | b'M' => return Err(illegal()),
                b'c' => opts.defined = true,
                b'm' => opts.patterns = true,
                b'a' => opts.autoload_sources = true,
                b't' => opts.examine = true,
                _ => return Err(Fault::error(format!("bad option: -{}", char::from(flag)))),
            }
        }
    }
    if opts.defined && (opts.no_alias || opts.style != Style::Inherit)
        || opts.patterns && !(opts.defined || opts.autoload_sources)
    {
        return Err(illegal());
    }
    Ok((opts, args))
}

fn directory_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let read = fs::read_dir(dir).map_err(|e| Fault::path(&dir.to_string_lossy(), e))?;
    for entry in read {
        let entry = entry.map_err(|e| Fault::path(&dir.to_string_lossy(), e))?;
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        if bytes.starts_with(b".") || bytes.ends_with(b".zwc") {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|e| Fault::path(&dir.to_string_lossy(), e))?;
        if kind.is_file() {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

fn file_name(path: &Path) -> Result<Vec<u8>> {
    let name = path
        .file_name()
        .ok_or_else(|| Fault::error("function name required"))?
        .as_encoded_bytes();
    if name.is_empty() || name.contains(&0) || name.contains(&b'/') || name.contains(&b'\\') {
        return Err(Fault::error("invalid function name"));
    }
    Ok(name.to_vec())
}

fn absolute(cwd: &Path, arg: &[u8]) -> Result<PathBuf> {
    let path = PathBuf::from(word::native(arg)?);
    Ok(if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    })
}

fn with_suffix(path: &Path) -> PathBuf {
    if is_digest(path) {
        path.to_path_buf()
    } else {
        let mut name = path.as_os_str().to_os_string();
        name.push(".zwc");
        PathBuf::from(name)
    }
}

fn digest_argument(cwd: &Path, arg: &[u8]) -> Result<PathBuf> {
    Ok(with_suffix(&absolute(cwd, arg)?))
}

fn read_file(file: File, path: &Path) -> Result<Vec<u8>> {
    zeta_lex::read_bounded(file, zeta_lex::MAX_SOURCE_BYTES)
        .map_err(|e| Fault::path(&path.to_string_lossy(), e))
}

fn read_digest(path: &Path, automatic: &fpath::Automatic, arg: &[u8]) -> Result<Digest> {
    let mut label = String::from_utf8_lossy(arg).into_owned();
    if !label.ends_with(".zwc") {
        label.push_str(".zwc");
    }
    let opened = open(path, automatic);
    // Windows cannot open a directory, zsh fails to read from it.
    if opened.is_err() && !path.is_dir() {
        return Err(Fault::error(format!("can't open zwc file: {label}")));
    }
    opened
        .map_err(|_| Damage::Foreign)
        .and_then(|mut file| read_directory(&mut file))
        .map_err(|damage| Fault::error(damage.message(&label)))
}

/// Never wait for a writer when the name belongs to a pipe.
fn open(path: &Path, automatic: &fpath::Automatic) -> io::Result<File> {
    #[cfg(unix)]
    if !path
        .parent()
        .is_some_and(|parent| automatic.contains(parent))
    {
        use std::os::unix::fs::OpenOptionsExt;
        return File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path);
    }
    fpath::open(path, automatic)
}

/// Read exactly `len` bytes at `at`. The buffer grows with what the file
/// really holds, not with the length it claims.
fn read_at(file: &mut (impl Read + Seek), at: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = Vec::new();
    file.take(len as u64).read_to_end(&mut bytes).ok()?;
    (bytes.len() == len).then_some(bytes)
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    let word = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(word.try_into().ok()?) as usize)
}

/// The version ends at a NUL byte. zsh looks for it beyond the field too.
fn version(preamble: &[u8]) -> &[u8] {
    let field = &preamble[8..];
    let end = field.iter().position(|&byte| byte == 0);
    &field[..end.unwrap_or(field.len())]
}

/// Read the directory of a dump file in this shell's byte order. The first
/// copy may be the other one, then the header says where ours starts.
fn read_directory(file: &mut (impl Read + Seek)) -> Checked<Digest> {
    let mut preamble = read_at(file, 0, PREAMBLE).ok_or(Damage::Foreign)?;
    let swapped = preamble.starts_with(SWAPPED_MAGIC);
    if !swapped && !preamble.starts_with(MAGIC) {
        return Err(Damage::Foreign);
    }
    let known = |found: &[u8]| {
        found == ZSH_VERSION.as_bytes()
            || VERSIONS.iter().any(|version| version.as_bytes() == found)
    };
    if !known(version(&preamble)) {
        let mut found = Vec::new();
        for &byte in version(&preamble) {
            if byte.is_ascii_control() {
                found.extend(expansion::visible_byte(byte));
            } else {
                found.push(byte);
            }
        }
        let found = String::from_utf8_lossy(&found).into_owned();
        return Err(Damage::Version(found));
    }
    // The flags and the 24-bit displacement are bytes in either order.
    let displacement = u32::from_le_bytes([preamble[5], preamble[6], preamble[7], 0]).into();
    let (base, other) = if swapped {
        preamble = read_at(file, displacement, PREAMBLE).ok_or(Damage::Directory)?;
        if !preamble.starts_with(MAGIC) || !known(version(&preamble)) {
            return Err(Damage::Directory);
        }
        (displacement, 0)
    } else {
        (0, displacement)
    };
    let len = number(&preamble, HEADER)
        .and_then(|words| words.checked_mul(4))
        .filter(|len| (PREAMBLE..=MAX_HALF).contains(len))
        .ok_or(Damage::Directory)?;
    let head = read_at(file, base, len).ok_or(Damage::Directory)?;
    Ok(Digest {
        mapped: preamble[4] & MAPPED != 0,
        version: String::from_utf8_lossy(version(&preamble)).into_owned(),
        base,
        other,
        entries: descriptions(&head).ok_or(Damage::Directory)?,
    })
}

fn descriptions(head: &[u8]) -> Option<Vec<Description>> {
    let mut entries = Vec::new();
    let mut pos = HEADER;
    // The first word of the first entry doubles as the directory's length.
    while pos < head.len() {
        if entries.len() == MAX_ENTRIES {
            return None;
        }
        let next = pos.checked_add(number(head, pos + 16)?.checked_mul(4)?)?;
        // The name has to fit before the next entry, so every entry moves the
        // position on and the walk ends.
        let names = head.get(pos + DESCRIPTION..next.min(head.len()))?;
        let label = names[..names.iter().position(|&b| b == 0)?].to_vec();
        let flags = number(head, pos + 20)?;
        let tail = flags >> 2;
        if tail > label.len() {
            return None;
        }
        entries.push(Description {
            label,
            tail,
            style: match flags & 3 {
                0 => Style::Inherit,
                2 => Style::Zsh,
                _ => Style::Ksh,
            },
            start: number(head, pos)? as u64 * 4,
            len: number(head, pos + 4)?,
            patterns: number(head, pos + 8)?,
            code_len: number(head, pos + 12)?,
        });
        pos = next;
    }
    Some(entries)
}

impl Description {
    /// Read the program from the copy that starts at `base`. zsh checks only
    /// the number of patterns, and reads out of bounds when the strings do
    /// not follow the code.
    fn program(
        &self,
        file: &mut (impl Read + Seek),
        base: u64,
        word: fn([u8; 4]) -> u32,
    ) -> Checked<Program> {
        let implausible = || Damage::Description(String::from_utf8_lossy(self.name()).into_owned());
        if self.patterns > self.len / 4 {
            return Err(implausible());
        }
        if self.len > MAX_HALF {
            return Err(Damage::Foreign);
        }
        let mut bytes = read_at(file, base + self.start, self.len).ok_or(Damage::Foreign)?;
        if self.code_len > self.len || !self.code_len.is_multiple_of(4) {
            return Err(implausible());
        }
        let strings = bytes.split_off(self.code_len);
        let (code, _) = bytes.as_chunks::<4>();
        Ok(Program {
            code: code.iter().map(|&bytes| word(bytes)).collect(),
            strings,
        })
    }
}

fn preferred(zwc: &Path, plain: &Path) -> bool {
    let Ok(zwc_meta) = fs::metadata(zwc) else {
        return false;
    };
    if !zwc_meta.is_file() {
        return false;
    }
    let Ok(zwc_mtime) = zwc_meta.modified() else {
        return false;
    };
    match fs::metadata(plain) {
        Ok(meta) if meta.is_file() => meta
            .modified()
            .is_ok_and(|plain_mtime| zwc_mtime >= plain_mtime),
        _ => true,
    }
}

fn too_large() -> Fault {
    Fault::error("compiled file is too large")
}

fn add_entry(entries: &mut Vec<Entry>, size: &mut usize, entry: Entry) -> Result<()> {
    if entry.label.len() > MAX_NAME || entry.label.contains(&0) || entry.name().is_empty() {
        return Err(Fault::error("invalid function name"));
    }
    *size += entry.header_len() + entry.program.len().next_multiple_of(4);
    if *size + HEADER > MAX_HALF || entries.len() >= MAX_ENTRIES {
        return Err(too_large());
    }
    entries.push(entry);
    Ok(())
}

impl Entry {
    fn header_len(&self) -> usize {
        DESCRIPTION + (self.label.len() + 1).next_multiple_of(4)
    }
}

fn encode(entries: &[Entry], mapped: Option<bool>) -> Result<Vec<u8>> {
    if entries.is_empty() {
        return Err(Fault::error("no files to compile"));
    }
    let head = HEADER + entries.iter().map(Entry::header_len).sum::<usize>();
    let len = head
        + entries
            .iter()
            .map(|e| e.program.len().next_multiple_of(4))
            .sum::<usize>();
    if len > MAX_HALF {
        return Err(too_large());
    }
    let mut out = Vec::with_capacity(len * 2);
    for other in [false, true] {
        let put = |out: &mut Vec<u8>, n: usize| {
            let n = n as u32;
            out.extend(if other {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            });
        };
        put(&mut out, u32::from_le_bytes(*MAGIC) as usize);
        // Flags and the 24-bit displacement are byte fields, never swapped.
        out.push(u8::from(mapped.unwrap_or(len >= 4096)) | if other { OTHER } else { 0 });
        out.extend(&len.to_le_bytes()[..3]);
        out.extend(ZSH_VERSION.as_bytes());
        out.resize(out.len() + HEADER - 8 - ZSH_VERSION.len(), 0);
        let mut offset = head;
        for entry in entries {
            let p = &entry.program;
            put(&mut out, offset / 4);
            put(&mut out, p.len());
            put(&mut out, 0); // number of cached patterns
            put(&mut out, p.code.len() * 4);
            put(&mut out, entry.header_len() / 4);
            put(
                &mut out,
                ((entry.label.len() - entry.name().len()) << 2) | entry.style as usize,
            );
            out.extend(&entry.label);
            out.push(0);
            out.resize(out.len().next_multiple_of(4), 0);
            offset += p.len().next_multiple_of(4);
        }
        for entry in entries {
            for &word in &entry.program.code {
                put(&mut out, word as usize);
            }
            out.extend(&entry.program.strings);
            out.resize(out.len().next_multiple_of(4), 0);
        }
    }
    Ok(out)
}

// Each instruction has a five-bit opcode. Command arguments are references
// into a NUL-delimited string table, or up to three bytes packed inline.
// The low bit of a string reference indicates lexer tokens.
const LIST: u32 = 1;
const SUBLIST: u32 = 2;
const PIPE: u32 = 3;
const REDIRECTION: u32 = 4;
const ASSIGN: u32 = 5;
const SIMPLE: u32 = 6;
const TYPESET: u32 = 7;
const SUBSHELL: u32 = 8;
const GROUP: u32 = 9;
const TIMED: u32 = 10;
const FUNCTION: u32 = 11;
const FOR: u32 = 12;
const SELECT: u32 = 13;
const WHILE: u32 = 14;
const REPEAT: u32 = 15;
const CASE: u32 = 16;
const IF: u32 = 17;
const CONDITION: u32 = 18;
const ARITHMETIC: u32 = 19;
const TRY: u32 = 21;
/// `builtin eval TEXT`, as `compile` writes what has no encoder.
const EVAL: [u32; 4] = [0x241, 0x1402, 0x83, 0x66];
/// Follows the strings of such a program. zsh looks at no byte after them.
const WHOLE_TEXT: &[u8] = b"zeta: whole text\0";
const MAX_DEPTH: usize = 64;
/// The most lines without a command that decoded text keeps empty.
const MAX_GAP: i64 = 100_000;
const META: u8 = 0x83;
const SQUOTE: u8 = 0x9d;
const DQUOTE: u8 = 0x9e;
const ESCAPE: u8 = 0x9f;

#[derive(Default)]
struct Program {
    code: Vec<u32>,
    strings: Vec<u8>,
}

impl Program {
    fn len(&self) -> usize {
        self.code.len() * 4 + self.strings.len()
    }

    fn compile(tree: &functions::FunctionTree, defined: bool) -> Result<Self> {
        let (text, encoding) = tree.borrow_owner().source();
        let script = tree.borrow_dependent();
        let list = if defined
            && let Some(Form::Function { body, .. }) = script
                .list
                .first()
                .and_then(|item| item.first.commands.first())
                .map(|c| &c.form)
        {
            body
        } else {
            &script.list
        };
        let mut program = Self::default();
        if !script.documents.is_empty()
            || !program.list(list, &Lines::new(text), encoding, defined.then_some(0))
        {
            // For syntax without a native encoder, compile an ordinary
            // builtin eval command. Its one quoted argument holds the
            // already alias-expanded text, including any here-documents.
            let body = if defined {
                list.iter()
                    .map(|item| item.source)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                text.to_owned()
            };
            let raw = word::bytes(&body, encoding);
            if raw.len() > MAX_HALF {
                return Err(too_large());
            }
            let mut arg = vec![SQUOTE];
            for byte in raw {
                if byte == b'\'' {
                    arg.extend([SQUOTE, ESCAPE, byte, SQUOTE]);
                } else {
                    literal(&mut arg, byte);
                }
            }
            arg.push(SQUOTE);
            program = Self::default();
            program.code.extend(EVAL);
            program.string(b"builtin");
            program.string(b"eval");
            program.string(&arg);
            program.strings.extend(WHOLE_TEXT);
        }
        program.code.push(0);
        Ok(program)
    }

    fn string(&mut self, bytes: &[u8]) {
        let tokens = u32::from(bytes.iter().any(|b| (0x84..=0xa2).contains(b)));
        let reference = match bytes.len() {
            0 => 6,
            1..=3 => {
                let mut buf = [0; 4];
                buf[..bytes.len()].copy_from_slice(bytes);
                (u32::from_le_bytes(buf) << 3) | 2
            }
            _ => {
                let offset = self.strings.len();
                self.strings.extend(bytes);
                self.strings.push(0);
                (offset as u32) << 2
            }
        };
        self.code.push(reference | tokens);
    }

    /// `function` is the line where the function around `list` begins.
    fn list(
        &mut self,
        list: &[ListItem<'_>],
        lines: &Lines<'_>,
        encoding: SourceEncoding,
        function: Option<u32>,
    ) -> bool {
        // Lines count from the function, or from one. The code adds one more.
        let number = |command: &Command<'_>| {
            let line = lines.find(command.source);
            function.map_or(line + 2, |start| line.saturating_sub(start) + 1)
        };
        for (index, item) in list.iter().enumerate() {
            if self.len() > MAX_HALF || item.end != Terminator::Sync {
                return false;
            }
            let last = index + 1 == list.len();
            let header = LIST | 0x40 | if last { 0x200 } else { 0 };
            let [cmd] = item.first.commands.as_slice() else {
                return false;
            };
            if let Form::Function {
                names,
                body,
                traced: false,
                arguments,
                ..
            } = &cmd.form
            {
                let [name] = names.as_slice() else {
                    return false;
                };
                if !item.rest.is_empty()
                    || !cmd.redirections.is_empty()
                    || !arguments.is_empty()
                    || item.first.prefix.is_some()
                    || !simple_name(name.as_bytes())
                {
                    return false;
                }
                let mut inner = Self::default();
                if !inner.list(body, lines, encoding, Some(lines.find(cmd.source))) {
                    return false;
                }
                inner.code.push(0);
                let words = inner.code.len() as u32 + 6;
                if words >= (1 << 21) - 2 {
                    return false;
                }
                self.code.extend([
                    header | 0x400 | ((words + 2) << 11),
                    number(cmd),
                    FUNCTION | (words << 5),
                    1,
                ]);
                self.string(name.as_bytes());
                self.code
                    .extend([self.strings.len() as u32, inner.strings.len() as u32, 0, 0]);
                self.code.extend(inner.code);
                self.strings.extend(inner.strings);
                continue;
            }
            self.code.push(header);
            for (i, pipeline) in std::iter::once(&item.first)
                .chain(item.rest.iter().map(|(_, p)| p))
                .enumerate()
            {
                let [cmd] = pipeline.commands.as_slice() else {
                    return false;
                };
                if pipeline.prefix.is_some() || !cmd.redirections.is_empty() {
                    return false;
                }
                let Form::Simple(parts) = &cmd.form else {
                    return false;
                };
                let declaration = matches!(
                    parts.first(),
                    Some(Part::Word(
                        "typeset"
                            | "local"
                            | "integer"
                            | "float"
                            | "export"
                            | "readonly"
                            | "declare"
                    ))
                );
                let nwords = parts
                    .iter()
                    .take_while(|part| !matches!(part, Part::Assignment { .. }))
                    .count();
                let (words, assignments) = parts.split_at(nwords);
                if !declaration && !assignments.is_empty() {
                    return false;
                }
                let count = nwords + usize::from(declaration) + 3 * assignments.len();
                if count == 0 || count >= (1 << 22) - 2 {
                    return false;
                }
                let join = match item.rest.get(i) {
                    Some((Logic::And, _)) => 0x20,
                    Some((Logic::Or, _)) => 0x40,
                    None => 0,
                };
                self.code.extend([
                    SUBLIST | join | (((count + 2) as u32) << 10),
                    PIPE | number(cmd) << 6,
                    (if declaration { TYPESET } else { SIMPLE }) | ((nwords as u32) << 5),
                ]);
                for part in words {
                    let (Part::Word(raw) | Part::Precommand(raw)) = part else {
                        return false;
                    };
                    let Some(bytes) = tokenize(&word::bytes(raw, encoding)) else {
                        return false;
                    };
                    self.string(&bytes);
                }
                if declaration {
                    self.code.push(assignments.len() as u32);
                    for part in assignments {
                        let Part::Assignment {
                            name,
                            append: false,
                            value: Value::Scalar(value),
                        } = part
                        else {
                            return false;
                        };
                        let Some(bytes) = tokenize(&word::bytes(value, encoding)) else {
                            return false;
                        };
                        if !params::identifier(name) {
                            return false;
                        }
                        self.code.push(ASSIGN);
                        self.string(name.as_bytes());
                        self.string(&bytes);
                    }
                }
            }
        }
        true
    }
}

/// Finds the lines of parts of a text.
struct Lines<'t> {
    text: &'t str,
    newlines: Vec<usize>,
}

impl<'t> Lines<'t> {
    fn new(text: &'t str) -> Self {
        let newlines = text.match_indices('\n').map(|(at, _)| at).collect();
        Self { text, newlines }
    }

    /// The line where `part` begins, counted from zero. A part of another
    /// text has the first one.
    fn find(&self, part: &str) -> u32 {
        let at = (part.as_ptr() as usize).wrapping_sub(self.text.as_ptr() as usize);
        if at > self.text.len() {
            return 0;
        }
        self.newlines.partition_point(|&newline| newline < at) as u32
    }
}

fn simple_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(b))
}

fn literal(out: &mut Vec<u8>, byte: u8) {
    if byte == 0 || (META..=0xa2).contains(&byte) {
        out.extend([META, byte ^ 32]);
    } else {
        out.push(byte);
    }
}

fn tokenize(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut quote = 0;
    let mut iter = raw.iter().copied().peekable();
    while let Some(byte) = iter.next() {
        let token = match byte {
            b'\'' if quote != DQUOTE => {
                quote ^= SQUOTE;
                SQUOTE
            }
            _ if quote == SQUOTE => {
                literal(&mut out, byte);
                continue;
            }
            b'"' => {
                quote ^= DQUOTE;
                DQUOTE
            }
            b'\\' if quote == 0 => {
                out.push(ESCAPE);
                literal(&mut out, iter.next()?);
                continue;
            }
            b'\\' | b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'`' => return None,
            b'$' if matches!(iter.peek(), Some(b'\'' | b'"')) => return None,
            b'$' if quote == DQUOTE => 0x8c,
            b'$' => 0x85,
            _ if quote == DQUOTE => {
                literal(&mut out, byte);
                continue;
            }
            b'#' => 0x84,
            b'^' => 0x86,
            b'*' => 0x87,
            b'=' => 0x8d,
            b'?' => 0x97,
            b'~' => 0x98,
            b'-' => 0x9b,
            _ => {
                literal(&mut out, byte);
                continue;
            }
        };
        out.push(token);
    }
    (quote == 0).then_some(out)
}

impl Program {
    /// The text of the program, each command on its line. `protect` keeps
    /// the names of commands from becoming aliases once more.
    fn decode(&self, protect: bool) -> Option<Vec<u8>> {
        if let Some(text) = self.whole_text() {
            return Some(text);
        }
        let mut reader = Decoder {
            code: &self.code,
            strings: &self.strings,
            base: -2,
            protect,
        };
        let mut out = Text::default();
        reader.list(&mut out, 0)?;
        reader.end(0);
        if !reader.code.is_empty() || out.bytes.len() > MAX_SOURCE {
            return None;
        }
        out.bytes.push(b'\n');
        Some(out.bytes)
    }

    /// The text that `compile` kept whole.
    fn whole_text(&self) -> Option<Vec<u8>> {
        if !self.strings.ends_with(WHOLE_TEXT) || !self.code.starts_with(&EVAL) {
            return None;
        }
        let &[_, _, reference, 0] = self.code.get(EVAL.len()..)? else {
            return None;
        };
        let mut out = Vec::new();
        let mut bytes = string_at(self.strings.get((reference >> 2) as usize..)?)?.iter();
        while let Some(&byte) = bytes.next() {
            match byte {
                META => out.push(bytes.next()? ^ 32),
                SQUOTE | ESCAPE => {}
                byte => out.push(byte),
            }
        }
        Some(out)
    }
}

/// The bytes before the NUL that ends a string.
fn string_at(bytes: &[u8]) -> Option<&[u8]> {
    Some(&bytes[..bytes.iter().position(|&byte| byte == 0)?])
}

/// Decoded text and the line it has reached, counted from zero.
#[derive(Default)]
struct Text {
    bytes: Vec<u8>,
    // Bodies follow the complete command line, in redirection order.
    documents: Vec<u8>,
    line: i64,
}

impl Text {
    fn push(&mut self, byte: u8) {
        self.line += i64::from(byte == b'\n');
        self.bytes.push(byte);
    }

    fn add(&mut self, text: &str) {
        self.bytes.extend(text.bytes());
    }

    fn flush_documents(&mut self) -> Option<()> {
        if !self.documents.is_empty() {
            self.push(b'\n');
            if self.bytes.len() + self.documents.len() > MAX_SOURCE {
                return None;
            }
            self.line += self.documents.iter().filter(|&&c| c == b'\n').count() as i64;
            self.bytes.append(&mut self.documents);
        }
        Some(())
    }

    /// Go on at `line`, unless that is behind or cannot be right.
    fn move_to(&mut self, line: i64) {
        if line - self.line <= MAX_GAP {
            while self.line < line {
                self.push(b'\n');
            }
        }
    }
}

struct Decoder<'a> {
    code: &'a [u32],
    strings: &'a [u8],
    /// Add this to a line number of the code for the line counted from zero.
    base: i64,
    protect: bool,
}

/// What encloses a character of a word.
#[derive(PartialEq)]
enum Quote {
    None,
    Single,
    /// `$'...'`, where a backslash quotes.
    Ansi,
    Double,
    /// Arithmetic and here-documents need no additional quoting.
    Verbatim,
}

impl<'a> Decoder<'a> {
    fn next(&mut self) -> Option<u32> {
        let (&word, rest) = self.code.split_first()?;
        self.code = rest;
        Some(word)
    }

    /// Step over the end marker when only `left` words follow it.
    fn end(&mut self, left: usize) {
        if self.code.len() == left + 1 && self.code[0] == 0 {
            self.code = &self.code[1..];
        }
    }

    /// The code left when `skip` more words are read.
    fn left_after(&self, skip: u32) -> Option<usize> {
        self.code.len().checked_sub(skip as usize)
    }

    fn string(&mut self) -> Option<std::borrow::Cow<'a, [u8]>> {
        let reference = self.next()?;
        if reference & 2 == 0 {
            let bytes = self.strings.get((reference >> 2) as usize..)?;
            return string_at(bytes).map(Into::into);
        }
        // The third bit marks an empty string.
        let inline = if reference & 4 == 0 {
            reference >> 3
        } else {
            0
        };
        let inline = &inline.to_le_bytes()[..3];
        let end = inline.iter().position(|&b| b == 0).unwrap_or(3);
        Some(inline[..end].to_vec().into())
    }

    /// A string for `out`. Many words may name one long string.
    fn string_for(&mut self, out: &Text) -> Option<std::borrow::Cow<'a, [u8]>> {
        if out.bytes.len() > MAX_SOURCE {
            return None;
        }
        self.string()
    }

    fn word(&mut self, out: &mut Text) -> Option<()> {
        let string = self.string_for(out)?;
        word_text(&string, out)
    }

    /// The text between `((` and `))`.
    fn expression(&mut self, out: &mut Text) -> Option<()> {
        let string = self.string_for(out)?;
        quoted_text(&string, Quote::Verbatim, out)
    }

    fn words(&mut self, count: u32, out: &mut Text) -> Option<()> {
        for _ in 0..count {
            out.push(b' ');
            self.word(out)?;
        }
        Some(())
    }

    /// An assignment, or only a name as a declaration takes it.
    fn assignment(&mut self, out: &mut Text, declaration: bool) -> Option<()> {
        let code = self.next()?;
        if code & 31 != ASSIGN {
            return None;
        }
        self.word(out)?;
        if code & 0x40 != 0 {
            if declaration {
                self.string()?;
                return Some(());
            }
            out.push(b'+');
        }
        out.push(b'=');
        if code & 0x20 == 0 {
            return self.word(out);
        }
        out.push(b'(');
        self.words(code >> 7, out)?;
        out.add(" )");
        Some(())
    }

    fn redirection(&mut self, out: &mut Text) -> Option<()> {
        const OPERATORS: [&str; 18] = [
            ">", ">|", ">>", ">>|", "&>", "&>|", "&>>", "&>>|", "<>", "<", "", "", "<<<", "<&",
            ">&", "", "<", ">",
        ];
        let code = self.next()? >> 5;
        let kind = (code & 31) as usize;
        let operator = *OPERATORS.get(kind).filter(|text| !text.is_empty())?;
        let fd = self.next()?;
        let name = self.string()?;
        let document = code & 0x40 != 0;
        let delimiters = if document {
            Some((self.string()?, self.string()?))
        } else {
            None
        };
        out.push(b' ');
        if code & 0x20 != 0 {
            out.push(b'{');
            self.word(out)?;
            out.push(b'}');
        } else if fd != u32::from(!matches!(kind, 8..=13 | 16)) {
            out.add(&fd.to_string());
        }
        let Some((opening, closing)) = delimiters else {
            out.add(operator);
            if !matches!(kind, 13 | 14) {
                out.push(b' ');
            }
            return word_text(&name, out);
        };
        // A compiled here-document has a tokenized opening word, the
        // body (already tab-stripped for <<-) and the literal terminator.
        if kind != 12
            || (!name.is_empty() && !name.ends_with(b"\n"))
            || closing.contains(&b'\n')
            || opening.contains(&b'\n')
        {
            return None;
        }
        out.add("<<");
        word_text(&opening, out)?;
        let mut body = Text::default();
        quoted_text(&name, Quote::Verbatim, &mut body)?;
        quoted_text(&closing, Quote::Verbatim, &mut body)?;
        body.push(b'\n');
        if body.bytes.len() + out.documents.len() > MAX_SOURCE {
            return None;
        }
        out.documents.extend(body.bytes);
        Some(())
    }

    fn command(&mut self, out: &mut Text) -> Option<()> {
        while self.code.first().is_some_and(|code| code & 31 == ASSIGN) {
            self.assignment(out, false)?;
            out.push(b' ');
        }
        let command = self.next()?;
        let op = command & 31;
        if !matches!(op, SIMPLE | TYPESET) {
            return None;
        }
        for i in 0..command >> 5 {
            if i > 0 {
                out.push(b' ');
            }
            let start = out.bytes.len();
            self.word(out)?;
            // fpath callers may expand aliases again while parsing. Protect
            // literal command names without quoting parameter expansions.
            let name = &out.bytes[start..];
            if i == 0
                && self.protect
                && op == SIMPLE
                && simple_name(name)
                && !matches!(name, b"builtin" | b"command" | b"exec" | b"noglob")
            {
                out.bytes.insert(start, b'\\');
            }
        }
        if op == TYPESET {
            for _ in 0..self.next()? {
                out.push(b' ');
                self.assignment(out, true)?;
            }
        }
        Some(())
    }

    /// A list that ends where `end` words are left, and what follows it.
    fn block(&mut self, out: &mut Text, depth: usize, close: &str) -> Option<()> {
        out.push(b' ');
        self.list(out, depth + 1)?;
        out.add(close);
        Some(())
    }

    fn branches(&mut self, out: &mut Text, depth: usize, end: usize) -> Option<()> {
        while self.code.len() > end {
            let branch = self.next()?;
            let after = self.left_after(branch >> 7)?;
            match branch & 0x7f {
                0x31 | 0x51 => {
                    out.add(if branch & 0x40 != 0 { "elif" } else { "if" });
                    self.block(out, depth, "then")?;
                }
                0x71 => out.add("else"),
                _ => return None,
            }
            self.block(out, depth, "")?;
            if self.code.len() != after {
                return None;
            }
        }
        out.add("fi");
        Some(())
    }

    fn arms(&mut self, out: &mut Text, depth: usize, end: usize) -> Option<()> {
        out.add("case ");
        self.word(out)?;
        out.add(" in");
        while self.code.len() > end {
            let arm = self.next()?;
            let after = self.left_after(arm >> 8)?;
            if arm & 31 != CASE {
                return None;
            }
            // Alternatives in parentheses are one pattern.
            let count = self.next()?;
            out.add(if count == 1 { " (" } else { " " });
            for i in 0..count {
                if i > 0 {
                    out.push(b'|');
                }
                let pattern = self.string_for(out)?;
                quoted_text(&pattern, Quote::None, out)?;
                self.next()?; // pattern slot
            }
            out.push(b')');
            self.block(
                out,
                depth,
                match arm >> 5 & 7 {
                    1 => ";;",
                    2 => ";&",
                    3 => ";|",
                    _ => return None,
                },
            )?;
            if self.code.len() != after {
                return None;
            }
        }
        out.add(" esac");
        Some(())
    }

    fn test_expression(&mut self, out: &mut Text, depth: usize) -> Option<()> {
        const OPERATORS: [&str; 15] = [
            "=", "==", "!=", "<", ">", "-nt", "-ot", "-ef", "-eq", "-ne", "-lt", "-gt", "-le",
            "-ge", "=~",
        ];
        if depth > 4 * MAX_DEPTH {
            return None;
        }
        let code = self.next()?;
        if code & 31 != CONDITION {
            return None;
        }
        let count = code >> 12;
        match code >> 5 & 127 {
            0 => {
                out.add("! ( ");
                self.test_expression(out, depth + 1)?;
                out.add(" )");
            }
            op @ (1 | 2) => {
                out.add("( ");
                self.test_expression(out, depth + 1)?;
                out.add(if op == 1 { " ) && ( " } else { " ) || ( " });
                self.test_expression(out, depth + 1)?;
                out.add(" )");
            }
            op @ 3..=17 => {
                self.word(out)?;
                out.push(b' ');
                out.add(OPERATORS[op as usize - 3]);
                out.push(b' ');
                self.word(out)?;
                if op <= 5 {
                    self.next()?; // pattern slot
                }
            }
            18 => {
                self.word(out)?;
                self.words(count, out)?;
            }
            19 => {
                let name = self.string()?;
                self.word(out)?;
                out.push(b' ');
                word_text(&name, out)?;
                out.push(b' ');
                self.word(out)?;
            }
            op => {
                let letter = u8::try_from(op).ok()?;
                if !letter.is_ascii_alphabetic() {
                    return None;
                }
                out.push(b'-');
                out.push(letter);
                out.push(b' ');
                self.word(out)?;
            }
        }
        Some(())
    }

    fn function(&mut self, out: &mut Text, depth: usize, size: u32) -> Option<()> {
        let start = out.line;
        let end = self.left_after(size)?;
        let names = self.next()?;
        let mut text = Text::default();
        self.words(names, &mut text)?;
        let offset = self.next()? as usize;
        let len = self.next()? as usize;
        self.next()?; // number of patterns
        let traced = self.next()? != 0;
        match names {
            1 if !traced => out.bytes.extend(&text.bytes[1..]),
            0 if !traced => {}
            _ => {
                out.add(if traced { "function -T" } else { "function" });
                out.bytes.extend(&text.bytes);
            }
        }
        out.line += text.line;
        out.add(if names < 2 && !traced { "() {" } else { " {" });
        let (code, rest) = self.code.split_at(self.code.len().checked_sub(end)?);
        let mut body = Decoder {
            code,
            strings: self.strings.get(offset..offset.checked_add(len)?)?,
            base: start - 1,
            protect: self.protect,
        };
        body.block(out, depth, "}")?;
        body.end(0);
        if !body.code.is_empty() {
            return None;
        }
        self.code = rest;
        if names == 0 {
            // A function without a name runs at once.
            let end = self.left_after(self.code.first().copied()?)?;
            self.next()?;
            let count = self.next()?;
            self.words(count, out)?;
            if self.code.len() != end {
                return None;
            }
        }
        Some(())
    }

    /// `for`, `select`, `while` and `repeat`.
    fn iteration(&mut self, out: &mut Text, depth: usize, code: u32) -> Option<()> {
        let data = code >> 5;
        let (kind, skip) = match code & 31 {
            FOR => (data & 3, data >> 2),
            REPEAT => (0, data),
            _ => (data & 1, data >> 1),
        };
        let end = self.left_after(skip)?;
        let mut close = "; do";
        match (code & 31, kind) {
            (FOR, 2) => {
                for open in ["for ((", ";", ";"] {
                    out.add(open);
                    self.expression(out)?;
                }
                close = ")); do";
            }
            (FOR, 0 | 1) => {
                out.add("for");
                let names = self.next()?;
                self.words(names, out)?;
            }
            (SELECT, _) => {
                out.add("select");
                self.words(1, out)?;
            }
            (WHILE, _) => {
                out.add(if kind == 0 { "while" } else { "until" });
                self.block(out, depth, "")?;
                close = "do";
            }
            (REPEAT, _) => {
                out.add("repeat");
                self.words(1, out)?;
            }
            _ => return None,
        }
        if kind == 1 && matches!(code & 31, FOR | SELECT) {
            out.add(" in");
            let count = self.next()?;
            self.words(count, out)?;
        }
        out.add(close);
        self.block(out, depth, "done")?;
        (self.code.len() == end).then_some(())
    }

    /// A subshell, a group or a group with `always`.
    fn group(&mut self, out: &mut Text, depth: usize, code: u32) -> Option<()> {
        let end = self.left_after(code >> 5)?;
        let first = self.next()?;
        // Only `always` fills the second word.
        let half = if code & 31 == TRY {
            self.left_after(first >> 5)?
        } else {
            end
        };
        let (open, close) = if code & 31 == SUBSHELL {
            ("(", ")")
        } else {
            ("{", "}")
        };
        out.add(open);
        self.block(out, depth, close)?;
        self.end(half);
        if code & 31 == TRY {
            if self.code.len() != half {
                return None;
            }
            out.add(" always {");
            self.block(out, depth, "}")?;
            self.end(end);
        }
        (self.code.len() == end).then_some(())
    }

    /// One command with its redirections.
    fn element(&mut self, out: &mut Text, depth: usize) -> Option<()> {
        let mut redirections = Text {
            line: out.line,
            ..Text::default()
        };
        while self.code.first()? & 31 == REDIRECTION {
            self.redirection(&mut redirections)?;
            if redirections.bytes.len() > MAX_SOURCE {
                return None;
            }
        }
        let code = *self.code.first()?;
        let op = code & 31;
        if matches!(op, ASSIGN | SIMPLE | TYPESET) {
            self.command(out)?;
        } else {
            if op != CONDITION {
                self.next()?;
            }
            match op {
                SUBSHELL | GROUP | TRY => self.group(out, depth, code)?,
                TIMED => {
                    if let Some(&[_, next, ..]) = self.code.get(..2).filter(|_| code >> 5 == 1) {
                        self.move_to(out, if next & 31 == PIPE { next >> 6 } else { next });
                    }
                    out.add("time");
                    if code >> 5 == 1 {
                        out.push(b' ');
                        self.prefixed(out, depth + 1)?;
                    }
                }
                FUNCTION => self.function(out, depth, code >> 5)?,
                FOR | SELECT | WHILE | REPEAT => self.iteration(out, depth, code)?,
                CASE => {
                    let end = self.left_after(code >> 8)?;
                    self.arms(out, depth, end)?;
                }
                IF => {
                    let end = self.left_after(code >> 7)?;
                    self.branches(out, depth, end)?;
                }
                CONDITION => {
                    out.add("[[ ");
                    self.test_expression(out, 0)?;
                    out.add(" ]]");
                }
                ARITHMETIC => {
                    out.add("((");
                    self.expression(out)?;
                    out.add("))");
                }
                _ => return None,
            }
        }
        // The redirections stand after the command, on its last line.
        out.line += redirections.bytes.iter().filter(|&&b| b == b'\n').count() as i64;
        out.bytes.extend(redirections.bytes);
        if out.documents.len() + redirections.documents.len() > MAX_SOURCE {
            return None;
        }
        out.documents.extend(redirections.documents);
        Some(())
    }

    fn move_to(&self, out: &mut Text, number: u32) {
        // Zero stands for no line.
        if number != 0 {
            out.move_to(self.base + i64::from(number));
        }
    }

    /// A pipeline, or the single command of a simple list.
    fn sublist(&mut self, out: &mut Text, depth: usize, line: u32) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.move_to(out, line);
        if self.code.first()? & 31 != PIPE {
            return self.element(out, depth);
        }
        loop {
            let pipe = self.next()?;
            if pipe & 31 != PIPE {
                return None;
            }
            let next = if pipe & 0x20 != 0 {
                let skip = self.next()?.checked_sub(1)?;
                Some(self.left_after(skip)?)
            } else {
                None
            };
            self.move_to(out, pipe >> 6);
            self.element(out, depth)?;
            let Some(next) = next else {
                return Some(());
            };
            if self.code.len() != next {
                return None;
            }
            out.add(" | ");
        }
    }

    /// A pipeline with `!` or `coproc`. Returns what joins it to the next.
    fn prefixed(&mut self, out: &mut Text, depth: usize) -> Option<u32> {
        let sub = self.next()?;
        if sub & 31 != SUBLIST {
            return None;
        }
        let end = self.left_after(sub >> 10)?;
        let simple = sub & 0x200 != 0 && sub >> 10 != 0;
        let line = if simple { self.next()? } else { 0 };
        // No newline may stand between the prefix and its command.
        match self.code.first() {
            _ if simple => self.move_to(out, line),
            Some(pipe) if pipe & 31 == PIPE => self.move_to(out, pipe >> 6),
            _ => {}
        }
        if sub & 0x80 != 0 {
            out.add("coproc ");
        }
        if sub & 0x100 != 0 {
            out.add("! ");
        }
        if sub >> 10 != 0 {
            self.sublist(out, depth, line)?;
        }
        (self.code.len() == end).then_some(sub & 0x60)
    }

    fn list(&mut self, out: &mut Text, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        if self.code.first() == Some(&0) {
            self.next();
            return Some(());
        }
        loop {
            let list = self.next()?;
            if list & 31 != LIST || out.bytes.len() >= MAX_SOURCE {
                return None;
            }
            // Decode forward, using jump lengths only to check the boundaries
            // reached by consumption. No offset can rewind the decoder.
            if list & 0x400 != 0 {
                let end = self.left_after(list >> 11)?;
                let line = self.next()?;
                self.sublist(out, depth, line)?;
                if self.code.len() != end {
                    return None;
                }
            } else {
                loop {
                    match self.prefixed(out, depth)? {
                        0 => break,
                        0x20 => out.add(" && "),
                        0x40 => out.add(" || "),
                        _ => return None,
                    }
                }
            }
            out.add(match list & 0x180 {
                0 => "; ",
                0x80 => " & ",
                0x180 => " &| ",
                _ => return None,
            });
            out.flush_documents()?;
            if list & 0x200 != 0 {
                return Some(());
            }
        }
    }
}

/// Write a word of the lexer as text. Characters that a token replaces are
/// syntax. The others stand for themselves and are quoted where they would
/// be syntax.
fn word_text(string: &[u8], out: &mut Text) -> Option<()> {
    if matches!(string.first(), Some(&(0x84 | b'#'))) {
        out.push(b'\\');
        out.push(b'#');
        return quoted_text(&string[1..], Quote::None, out);
    }
    quoted_text(string, Quote::None, out)
}

fn quoted_text(string: &[u8], mut quote: Quote, out: &mut Text) -> Option<()> {
    const TOKENS: &[u8] = b"#$^*(())$=|{}[]`<>>?~`,-!";
    let whole = quote == Quote::Double;
    let mut bytes = string.iter().copied();
    // Inside $(...), ${...} and `...` the text is as it was typed.
    let mut nested = 0usize;
    let mut command = false;
    let mut last = 0;
    while let Some(byte) = bytes.next() {
        let previous = std::mem::replace(&mut last, byte);
        match byte {
            SQUOTE => {
                quote = match quote {
                    Quote::None if matches!(previous, 0x85 | 0x8c) => Quote::Ansi,
                    Quote::None => Quote::Single,
                    Quote::Single | Quote::Ansi => Quote::None,
                    Quote::Double | Quote::Verbatim => quote,
                };
                out.push(b'\'');
            }
            DQUOTE => {
                if nested == 0 && !whole && quote != Quote::Verbatim {
                    quote = if quote == Quote::Double {
                        Quote::None
                    } else {
                        Quote::Double
                    };
                }
                out.push(b'"');
            }
            ESCAPE | 0xa0 => {
                out.push(b'\\');
                let byte = bytes.next()?;
                out.push(match byte {
                    META => bytes.next()? ^ 32,
                    0x84..=0x9c => TOKENS[usize::from(byte - 0x84)],
                    0x9d..=0xa2 => return None,
                    byte => byte,
                });
            }
            0x84..=0x9c => {
                let text = TOKENS[usize::from(byte - 0x84)];
                match byte {
                    0x88 | 0x89 | 0x8f | 0x91 => nested += 1,
                    0x8a | 0x8b | 0x90 | 0x92 => nested = nested.saturating_sub(1),
                    0x93 | 0x99 => {
                        command = !command;
                        nested = if command {
                            nested + 1
                        } else {
                            nested.saturating_sub(1)
                        };
                    }
                    _ => {}
                }
                out.push(text);
            }
            0xa1 | 0xa2 => return None,
            byte => {
                let byte = if byte == META {
                    bytes.next()? ^ 32
                } else {
                    byte
                };
                let special: &[u8] = match quote {
                    // `$$`
                    _ if byte == b'$' && matches!(previous, 0x85 | 0x8c) => b"",
                    Quote::None if nested == 0 => b" \t;&|<>()$`\"'\\*?[]{}~^=",
                    Quote::Double if nested == 0 && byte == b'\\' => match bytes.clone().next() {
                        Some(b'$' | b'`' | b'"' | b'\\' | b'\n' | 0x84..=0xa2) | None => b"\\",
                        _ => b"",
                    },
                    Quote::Double if nested == 0 => b"\"$`",
                    _ => b"",
                };
                if quote == Quote::Single && byte == b'\'' {
                    out.add("'\\''");
                } else if quote == Quote::None && nested == 0 && byte == b'\n' {
                    out.push(b'\'');
                    out.push(byte);
                    out.push(b'\'');
                } else {
                    if special.contains(&byte) {
                        out.push(b'\\');
                    }
                    out.push(byte);
                }
            }
        }
    }
    Some(())
}

fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "refusing to replace a symbolic link",
            ));
        }
        if meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "Is a directory",
            ));
        }
    }
    let mut temporary_name = path.as_os_str().to_os_string();
    temporary_name.push(".tmp");
    let temporary = PathBuf::from(temporary_name);
    let write = (|| {
        let mut file = File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    fn set_mtime(path: &std::path::Path, when: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    #[test]
    fn reads_zsh_59_sidecar_and_writes_equivalent_wordcode() {
        // zsh 5.9: zcompile -M native, with print -r -- "loaded:$1".
        // The last byte of each padded name is unspecified.
        let dump = [
            "07060504 01880000 352e3900 00000000",
            "00000000 00000000 00000000 00000000",
            "00000000 00000000 00000000 00000000",
            "14000000 36000000 00000000 24000000",
            "08000000 00000000 6e617469 76650014",
            "41020000 02180000 83000000 86000000",
            "00000000 db940300 dbdc0400 19000000",
            "00000000 7072696e 74009e6c 6f616465",
            "643a8c31 9e000000 04050607 03880000",
            "352e3900 00000000 00000000 00000000",
            "00000000 00000000 00000000 00000000",
            "00000000 00000000 00000014 00000036",
            "00000000 00000024 00000008 00000000",
            "6e617469 76650000 00000241 00001802",
            "00000083 00000086 00000000 000394db",
            "0004dcdb 00000019 00000000 7072696e",
            "74009e6c 6f616465 643a8c31 9e000000",
        ];
        let mut bytes: Vec<_> = dump
            .iter()
            .flat_map(|line| line.split_whitespace())
            .flat_map(|s| u32::from_str_radix(s, 16).unwrap().to_be_bytes())
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("native.zwc");
        std::fs::write(&file, &bytes).unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "fpath=(.); zcompile -t native; autoload native; native arg",
            root,
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "zwc file (mapped) for zsh-5.9\nnative\nloaded:arg\n", "")
        );
        std::fs::write(root.join("native"), "print -r -- \"loaded:$1\"\n").unwrap();
        let (status, _, err) = crate::tests::eval_at("zcompile -M native", root);
        assert_eq!(status.last, 0, "{err}");
        bytes[79] = 0;
        let version = super::ZSH_VERSION.as_bytes();
        for half in [0, 136] {
            bytes[half + 8..][..version.len()].copy_from_slice(version);
        }
        assert_eq!(std::fs::read(file).unwrap(), bytes);
        for end in 0..bytes.len() / 2 {
            let mut cut = std::io::Cursor::new(&bytes[..end]);
            if let Ok(digest) = super::read_directory(&mut cut) {
                let [entry] = digest.entries.as_slice() else {
                    panic!("one function was compiled");
                };
                let program = entry.program(&mut cut, digest.base, u32::from_le_bytes);
                assert!(program.is_err() || end >= 80 + entry.len, "{end}");
            }
        }
    }

    #[test]
    fn compiling_shared_functions_keeps_definitions_and_autoloads_intact() {
        use super::Style;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pending"), "pending() { print eager; }\n").unwrap();
        std::fs::write(dir.path().join("lazy"), "print deferred\n").unwrap();
        let fds = crate::Descriptors::new();
        let mut session =
            crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.evaluate(
            b"function first second { print shared; }; fpath=(.); autoload -Rk pending; autoload -z lazy",
            "test",
            &fds,
        )
        .unwrap();
        let before = sh.functions.clone();
        let opts = super::CompileOpts {
            defined: true,
            autoload_sources: true,
            ..Default::default()
        };
        for (name, style, expected) in [
            ("first", Style::Zsh, "shared"),
            ("second", Style::Zsh, "shared"),
            ("pending", Style::Ksh, "eager"),
            ("lazy", Style::Zsh, "deferred"),
        ] {
            let name = name.as_bytes();
            let entry = sh.compile_defined_one(name, &opts, &fds).unwrap();
            assert_eq!(entry.name(), name);
            assert!(entry.style == style);
            let source = entry.program.decode(true).unwrap();
            assert!(String::from_utf8_lossy(&source).contains(expected));
            assert!(std::sync::Arc::ptr_eq(&before[name], &sh.functions[name]));
        }
        assert!(std::sync::Arc::ptr_eq(
            &sh.functions[b"first".as_slice()],
            &sh.functions[b"second".as_slice()]
        ));
    }

    #[test]
    fn named_functions_and_membership_queries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (status, out, err) = crate::tests::eval_at(
            "alpha() { print alpha; }; beta() { print beta; }; zcompile -c pack alpha beta; zcompile -t pack",
            root,
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "zwc file (read) for zsh-5.9.3\nalpha\nbeta\n", "")
        );
        let (status, out, err) =
            crate::tests::eval_at("fpath=(./pack.zwc); autoload alpha beta; alpha; beta", root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "alpha\nbeta\n", "")
        );
        for (args, expected) in [("alpha beta", 0), ("beta gone", 1), ("gone beta", 1)] {
            let (status, out, err) =
                crate::tests::eval_at(&format!("zcompile -t pack {args}"), root);
            assert_eq!(
                (status.last, out.as_str(), err.as_str()),
                (expected, "", "")
            );
        }
        for opts in ["-MR", "-zk", "-ck", "-cz", "-cU"] {
            let (status, _, err) =
                crate::tests::eval_at(&format!("zcompile {opts} fail alpha"), root);
            assert_eq!(status.last, 1);
            assert!(err.contains("illegal combination of options"), "{err}");
        }
    }

    #[test]
    fn compile_time_aliases_and_styles_survive_fpath_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("aliasfn"), "hi\n").unwrap();
        std::fs::write(
            root.join("khello"),
            "khello() { print defined; }\nprint setup\n",
        )
        .unwrap();
        std::fs::write(
            root.join("zhello"),
            "zhello() { print defined; }\nprint setup\n",
        )
        .unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "alias hi='print expanded'; zcompile aliasfn; unalias hi; zcompile -k khello; zcompile -z zhello;
             fpath=(.); autoload aliasfn khello zhello; aliasfn; khello; khello; zhello; zhello", root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "expanded\nsetup\ndefined\ndefined\nsetup\ndefined\n", "")
        );
        let (status, out, err) = crate::tests::eval_at(
            "alias hi='print expanded'; zcompile -U aliasfn; fpath=(.); autoload aliasfn; aliasfn",
            root,
        );
        assert_eq!((status.last, out.as_str()), (127, ""));
        assert!(err.contains("command not found: hi"), "{err}");
    }

    #[test]
    fn per_input_style_and_mapping_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("self"), "self() { print self; }\n").unwrap();
        std::fs::write(
            root.join("init"),
            "init() { local msg=\"hello $1\"; print -r -- \"$msg\"; }\nprint setup\n",
        )
        .unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "zcompile -k mixed init -z self; zcompile -t mixed; fpath=(./mixed.zwc); autoload init self; init test; init again; self",
            root,
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (
                0,
                "zwc file (read) for zsh-5.9.3\ninit\nself\nsetup\nhello test\nhello again\nself\n",
                ""
            )
        );
        let bytes = std::fs::read(root.join("mixed.zwc")).unwrap();
        assert_eq!((bytes[68], bytes[100]), (1, 2));

        std::fs::write(root.join("fn"), format!("print {}\n", "x".repeat(3982))).unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "zcompile fn; zcompile -t fn; zcompile -R fn; zcompile -t fn",
            root,
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (
                0,
                "zwc file (mapped) for zsh-5.9.3\nfn\nzwc file (read) for zsh-5.9.3\nfn\n",
                ""
            )
        );
    }

    #[test]
    fn native_conditional_and_local_assignment() {
        // The word and string tables from zsh 5.9, independent of our writer.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = |name: &[u8], code, strings: &[u8]| super::Entry {
            label: name.to_vec(),
            style: super::Style::Inherit,
            program: super::Program {
                code,
                strings: strings.to_vec(),
            },
        };
        let cases = [
            entry(
                b"t1",
                vec![
                    0x241, 0x8802, 0x83, 0x1011, 0x631, 0x1e41, 2, 0xdd2, 0x18c2b, 0x241, 0x1802,
                    0x83, 0x86, 0, 0x394db, 0x4dcdb, 0x19, 0x5d1, 0x241, 0xc02, 0x83, 0x26, 0x3c,
                    0x241, 0x1002, 0x83, 0x46, 0, 0x3230b12, 0x371, 0x241, 0x1002, 0x83, 0x46, 0,
                    0x54, 0,
                ],
                b"print\0\x9egot:\x8c1\x9e\0false\0empty\0",
            ),
            entry(
                b"t7",
                vec![
                    0x41, 0x1c02, 0x83, 0x27, 0, 1, 5, 0x33b9b6a, 0x19, 0x241, 0x1802, 0x83, 0x86,
                    0x44, 0x394db, 0x4dcdb, 0x5d, 0,
                ],
                b"local\0\x9ehello \x8c1\x9e\0print\0\x9e\x8cmsg\x9e\0",
            ),
        ];
        for entry in cases {
            let file = root.join(format!("{}.zwc", String::from_utf8_lossy(entry.name())));
            std::fs::write(file, super::encode(&[entry], None).unwrap()).unwrap();
        }
        let (status, out, err) =
            crate::tests::eval_at("fpath=(.); autoload t1 t7; t1 a; t1; t7 test", root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "got:a\nempty\nhello test\n", "")
        );
    }

    #[test]
    fn sidecar_arguments_and_status() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("greet"),
            "print -r -- \"hi:$1\" \"$@\"; return 7\n",
        )
        .unwrap();
        std::fs::write(
            root.join("cond"),
            "if [[ -n $1 ]]; then print -r -- \"got:$1\"; fi\n",
        )
        .unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "zcompile -M greet; zcompile cond; fpath=(.); autoload greet cond; cond value; greet one 'two words'",
            root,
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (7, "got:value\nhi:one one two words\n", "")
        );
    }

    #[test]
    fn damaged_header_warns_at_source_line_and_runs_plain_script() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("lib")).unwrap();
        std::fs::write(root.join("lib/task"), "print ran\n").unwrap();
        let (status, out, err) = crate::tests::eval_at("zcompile lib/task", root);
        assert_eq!((status.last, out.as_str(), err.as_str()), (0, "", ""));
        let path = root.join("lib/task.zwc");
        let mut bytes = std::fs::read(&path).unwrap();
        let count = super::HEADER + 8;
        bytes[count..count + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(path, bytes).unwrap();
        let (status, out, err) = crate::tests::eval_at("eval '( :\n :\n source lib/task )'", root);
        assert_eq!((status.last, out.as_str()), (0, "ran\n"));
        assert_eq!(err, "(eval):3: lib/task.zwc: invalid description: task\n");
    }

    #[test]
    fn zcompile_lists_original_paths_and_rejects_bad_headers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("hello"), "print hello\n").unwrap();
        std::fs::write(root.join("mappedfn"), "print mapped\n").unwrap();
        std::fs::write(root.join("readfn"), "print read\n").unwrap();
        std::fs::write(root.join("gamma"), "print loaded\n").unwrap();
        let pack = root.join("pack");
        std::fs::create_dir(&pack).unwrap();
        std::fs::write(pack.join("one"), "print one\n").unwrap();
        std::fs::write(pack.join("two"), "print two\n").unwrap();
        let (status, out, err) = crate::tests::eval_at(
            r#"
            zcompile hello
            zcompile -t hello.zwc
            zcompile pack pack/one pack/two
            zcompile -t pack.zwc
            zcompile -M mappedfn hello
            zcompile -R readfn hello
            zcompile -t mappedfn.zwc
            zcompile -t readfn.zwc
            alpha() { print alpha; }
            beta() { print beta; }
            zcompile -cm picked.zwc 'a*'
            zcompile -t picked.zwc
            fpath=(.)
            autoload gamma
            zcompile -ca auto.zwc gamma
            zcompile -t auto.zwc
            "#,
            root,
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(
            out,
            concat!(
                "zwc file (read) for zsh-5.9.3\nhello\n",
                "zwc file (read) for zsh-5.9.3\npack/one\npack/two\n",
                "zwc file (mapped) for zsh-5.9.3\nhello\n",
                "zwc file (read) for zsh-5.9.3\nhello\n",
                "zwc file (read) for zsh-5.9.3\nalpha\n",
                "zwc file (read) for zsh-5.9.3\ngamma\n"
            ),
            "{err}"
        );
        assert!(err.is_empty(), "{err}");

        let good = std::fs::read(root.join("hello.zwc")).unwrap();
        let mut magic = good.clone();
        magic[0] = b'X';
        std::fs::write(root.join("magic.zwc"), magic).unwrap();
        let (status, out, err) = crate::tests::eval_at("zcompile -t magic.zwc", root);
        assert_eq!(status.last, 1, "{out}{err}");
        assert!(err.contains("invalid zwc file: magic.zwc"), "{err}");
        assert!(out.is_empty(), "{out}");

        let mut version = good;
        version[10] = b'8';
        std::fs::write(root.join("version.zwc"), version).unwrap();
        let (status, out, err) = crate::tests::eval_at("zcompile -t version.zwc", root);
        assert_eq!(status.last, 1, "{out}{err}");
        assert!(
            err.contains("zwc file has wrong version (zsh-5.8.3): version.zwc"),
            "{err}"
        );
        assert!(out.is_empty(), "{out}");

        set_mtime(
            &root.join("hello"),
            SystemTime::now() + Duration::from_secs(3600),
        );
        let (status, out, err) = crate::tests::eval_at("zcompile -t hello.zwc", root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "zwc file (read) for zsh-5.9.3\nhello\n", "")
        );
    }

    #[test]
    fn autoload_uses_zwc_from_w_and_fpath() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let single = root.join("single");
        let pack = root.join("pack");
        std::fs::create_dir(&single).unwrap();
        std::fs::create_dir(&pack).unwrap();
        std::fs::write(single.join("solo"), "print from-zwc\n").unwrap();
        std::fs::write(pack.join("one"), "print from-digest\n").unwrap();
        std::fs::write(root.join("aliasfn"), "hi\n").unwrap();
        std::fs::write(
            root.join("khello"),
            "khello() { print defined; }\nprint setup\n",
        )
        .unwrap();
        std::fs::write(root.join("gamma"), "print loaded\n").unwrap();
        std::fs::write(root.join("hello"), "print compiled\n").unwrap();
        std::fs::write(root.join("bad.zwc"), b"foreign").unwrap();

        let (status, out, err) = crate::tests::eval_at("zcompile single/solo; zcompile pack", root);
        assert_eq!((status.last, out.as_str()), (0, ""), "{err}");

        let (status, out, err) = crate::tests::eval_at(
            r#"
            alias hi='print expanded'
            zcompile -U aliasfn
            autoload -w aliasfn.zwc
            aliasfn
            "#,
            root,
        );
        assert_eq!(status.last, 127, "{out}{err}");
        assert!(!out.contains("expanded"), "{out}");
        assert!(err.contains("command not found: hi"), "{err}");

        let (status, out, err) = crate::tests::eval_at(
            r#"
            alias hi='print expanded'
            zcompile aliasfn
            autoload -w aliasfn.zwc
            aliasfn
            "#,
            root,
        );
        assert_eq!((status.last, out.as_str()), (0, "expanded\n"), "{err}");

        let (status, out, err) = crate::tests::eval_at(
            r#"
            zcompile -k khello
            autoload -w khello.zwc
            khello
            "#,
            root,
        );
        assert_eq!(
            (status.last, out.as_str()),
            (0, "setup\ndefined\n"),
            "{err}"
        );

        let (status, out, err) = crate::tests::eval_at(
            r#"
            setopt kshautoload
            zcompile -z khello
            autoload -w khello.zwc
            khello
            "#,
            root,
        );
        assert_eq!((status.last, out.as_str()), (0, "setup\n"), "{err}");

        let (status, out, err) = crate::tests::eval_at(
            r#"
            fpath=(.)
            autoload gamma
            zcompile -ca auto.zwc gamma
            autoload -w auto.zwc
            gamma
            "#,
            root,
        );
        assert_eq!((status.last, out.as_str()), (0, "loaded\n"), "{err}");

        let (status, out, err) =
            crate::tests::eval_at("autoload -w bad.zwc || print refused", root);
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "refused\n");
        assert!(err.contains("invalid zwc file: bad.zwc"), "{err}");

        let (status, out, err) = crate::tests::eval_at("zcompile hello", root);
        assert_eq!((status.last, out.as_str()), (0, ""), "{err}");
        set_mtime(
            &root.join("hello"),
            SystemTime::now() + Duration::from_secs(3600),
        );
        let (status, out, err) =
            crate::tests::eval_at("autoload -w hello.zwc || print refused", root);
        assert_eq!(status.last, 0, "{err}");
        assert_eq!((out.as_str(), err.as_str()), ("", ""));

        let past = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let mid = past + Duration::from_secs(50);
        std::fs::write(single.join("solo"), "print from-plain\n").unwrap();
        set_mtime(&single.join("solo"), past);
        set_mtime(&single.join("solo.zwc"), mid);
        let (status, out, err) = crate::tests::eval_at("fpath=(single); autoload solo; solo", root);
        assert_eq!((status.last, out.as_str()), (0, "from-zwc\n"), "{err}");
        set_mtime(
            &single.join("solo"),
            SystemTime::now() + Duration::from_secs(3600),
        );
        let (status, out, err) = crate::tests::eval_at("fpath=(single); autoload solo; solo", root);
        assert_eq!((status.last, out.as_str()), (0, "from-plain\n"), "{err}");

        std::fs::write(pack.join("one"), "print from-plain\n").unwrap();
        set_mtime(&pack.join("one"), past);
        set_mtime(&root.join("pack.zwc"), mid);
        let (status, out, err) = crate::tests::eval_at("fpath=(pack); autoload one; one", root);
        assert_eq!((status.last, out.as_str()), (0, "from-digest\n"), "{err}");
        set_mtime(
            &pack.join("one"),
            SystemTime::now() + Duration::from_secs(3600),
        );
        let (status, out, err) = crate::tests::eval_at("fpath=(pack); autoload one; one", root);
        assert_eq!((status.last, out.as_str()), (0, "from-plain\n"), "{err}");

        std::fs::write(root.join("only.zwc"), b"foreign").unwrap();
        let (status, out, err) = crate::tests::eval_at("fpath=(.); autoload only; only", root);
        assert_ne!(status.last, 0, "{out}");
        assert!(err.contains("function definition file not found"), "{err}");
    }
}

#[cfg(test)]
#[path = "tests/sourced_wordcode.rs"]
mod sourced_wordcode;
#[cfg(test)]
#[path = "tests/zwc_corrupt.rs"]
mod zwc_corrupt;
