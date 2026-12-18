// Zeta's own compiled-function digests. The bytes are not zsh wordcode.
// Header: 8-byte magic `ZETAZWC\0`, then a little-endian u32 version (byte 8
// is the low byte). Version 1 stores each function's name, flag byte, source
// path and body. Version 2 appends a BLAKE3 checksum over those bytes.
use super::*;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAGIC: &[u8; 8] = b"ZETAZWC\0";
const VERSION: u32 = 2;
const NO_ALIAS: u8 = 1;
const KSH: u8 = 2;
const MAPPED: u8 = 4;
const MAX_ENTRIES: usize = 100_000;
const MAX_NAME: usize = 4096;

struct Entry {
    name: Vec<u8>,
    no_alias: bool,
    ksh: bool,
    mapped: bool,
    source: Vec<u8>,
    body: Vec<u8>,
}

struct Digest {
    entries: Vec<Entry>,
}

struct CompileOpts {
    no_alias: bool,
    /// `Some` when `-z` or `-k` was given. `None` keeps a function's own style.
    style: Option<bool>,
    ksh: bool,
    mapped: bool,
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
    let name = dir.file_name()?;
    if name.is_empty() {
        return None;
    }
    let mut zwc = name.to_os_string();
    zwc.push(".zwc");
    Some(dir.parent().unwrap_or(Path::new("")).join(zwc))
}

pub(super) enum Hit {
    File(PathBuf, File),
    Refuse(String),
    Miss,
}

/// Use `zwc` for `name` when it is a current digest and not older than `plain`.
pub(super) fn prefer(
    zwc: &Path,
    plain: &Path,
    name: &[u8],
    automatic: &std::collections::HashSet<PathBuf>,
) -> Result<Hit> {
    if !preferred(zwc, plain) {
        return Ok(Hit::Miss);
    }
    let opened = match fpath::open(zwc, automatic) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Hit::Miss),
        Err(e) => return Ok(Hit::Refuse(Fault::path(&zwc.to_string_lossy(), e).message)),
    };
    match entry_source(opened, zwc, name) {
        Ok(_) => match fpath::open(zwc, automatic) {
            Ok(file) => Ok(Hit::File(zwc.to_path_buf(), file)),
            Err(e) => Ok(Hit::Refuse(Fault::path(&zwc.to_string_lossy(), e).message)),
        },
        Err(e) if e.message.contains("function not in compiled file") => Ok(Hit::Miss),
        Err(e) if plain.is_file() && e.message.contains("out of date") => Ok(Hit::Miss),
        Err(e) => Ok(Hit::Refuse(e.message)),
    }
}

pub(super) fn entry_source(file: File, path: &Path, name: &[u8]) -> Result<Vec<u8>> {
    let digest = read_open_digest(file, path)?;
    digest
        .entries
        .into_iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.body)
        .ok_or_else(|| Fault::error(format!("{}: function not in compiled file", path.display())))
}

impl Shell<'_> {
    pub(super) fn zcompile(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let (mut opts, args) = parse_args(args)?;
        if opts.style.is_none() {
            opts.ksh = self.options.contains("kshautoload");
        }
        if opts.examine {
            return examine(args, &self.cwd, &self.automatic_fpath, fds);
        }
        if opts.patterns && !opts.defined || opts.autoload_sources && !opts.defined {
            return Err(Fault::error("-a and -m require -c"));
        }
        let Some((output_arg, inputs)) = args.split_first() else {
            return Err(Fault::error("no files to compile"));
        };
        let output = with_suffix(&absolute(&self.cwd, output_arg)?);
        let entries = if opts.defined {
            self.compile_defined(inputs, &opts)?
        } else if inputs.is_empty() {
            let source = absolute(&self.cwd, output_arg)?;
            if is_digest(&source) {
                return Err(Fault::error("no source file"));
            }
            self.compile_paths(&[source], &output, &opts)?
        } else {
            let mut paths = Vec::new();
            for input in inputs {
                paths.push(absolute(&self.cwd, input)?);
            }
            self.compile_paths(&paths, &output, &opts)?
        };
        if entries.is_empty() {
            return Err(Fault::error("no files to compile"));
        }
        let bytes = encode(&entries)?;
        publish(&output, &bytes).map_err(|e| Fault::path(&output.to_string_lossy(), e))?;
        Ok(0)
    }

    pub(super) fn autoload_wordcode(&mut self, args: &[Vec<u8>], flags: &str) -> Result<()> {
        if args.is_empty() {
            return Err(Fault::error("no files to autoload"));
        }
        let style = if flags.contains('k') {
            Some(true)
        } else if flags.contains('z') {
            Some(false)
        } else {
            None
        };
        let force_alias = flags.contains('U');
        let mut found = Vec::new();
        for arg in args {
            let path = digest_argument(&self.cwd, arg)?;
            let digest = read_digest(&path, &self.automatic_fpath)?;
            for entry in digest.entries {
                found.push((path.clone(), entry));
            }
        }
        let sticky = self.sticky.clone();
        for (path, entry) in found {
            self.functions.insert(
                entry.name,
                functions::Function {
                    kind: functions::FunctionKind::Pending {
                        path: Some(path),
                        ksh: style.unwrap_or(entry.ksh),
                        no_alias: force_alias || entry.no_alias,
                    },
                    sticky: sticky.clone(),
                    trace: Default::default(),
                },
            );
        }
        Ok(())
    }

    fn compile_defined(&mut self, names: &[Vec<u8>], opts: &CompileOpts) -> Result<Vec<Entry>> {
        let selected = if opts.patterns {
            let mut matched = Vec::new();
            for pattern in names {
                let mut hits = self.matching_functions(pattern)?;
                if hits.is_empty() {
                    return Err(Fault::error(format!(
                        "no match: {}",
                        String::from_utf8_lossy(pattern)
                    )));
                }
                matched.append(&mut hits);
            }
            matched.sort();
            matched.dedup();
            matched
        } else {
            names.to_vec()
        };
        if selected.is_empty() {
            return Err(Fault::error("no functions to compile"));
        }
        let mut entries = Vec::new();
        for name in selected {
            push_entry(&mut entries, self.compile_defined_one(&name, opts)?);
        }
        Ok(entries)
    }

    fn matching_functions(&self, pattern: &[u8]) -> Result<Vec<Vec<u8>>> {
        let compiled = pattern::Pattern::compile(
            pattern,
            self.options.contains("extendedglob"),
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

    fn compile_defined_one(&mut self, name: &[u8], opts: &CompileOpts) -> Result<Entry> {
        let function = self.functions.get(name).cloned().ok_or_else(|| {
            Fault::error(format!(
                "{}: function not defined",
                String::from_utf8_lossy(name)
            ))
        })?;
        let label = String::from_utf8_lossy(name).into_owned();
        let pending = match &function.kind {
            functions::FunctionKind::Pending {
                path,
                ksh,
                no_alias,
            } => Some((path.clone(), *ksh, *no_alias)),
            _ => None,
        };
        let (body, source, ksh, no_alias) = if let Some((path, ksh, no_alias)) = pending {
            if !opts.autoload_sources {
                return Err(Fault::error(format!("{label}: function not defined")));
            }
            let (src, file) = match path {
                Some(path) => {
                    let file = fpath::open(&path, &self.automatic_fpath)
                        .map_err(|e| Fault::path(&path.to_string_lossy(), e))?;
                    (path, file)
                }
                None => self.function_file(name)?,
            };
            if is_digest(&src) {
                return Err(Fault::error(format!(
                    "{}: already a compiled file",
                    src.display()
                )));
            }
            let raw = read_file(file, &src)?;
            let no_alias = opts.no_alias || no_alias;
            let body = self.checked_source(raw, &src.to_string_lossy(), no_alias)?;
            (body, path_bytes(&src), opts.style.unwrap_or(ksh), no_alias)
        } else {
            let own_alias = match &function.kind {
                functions::FunctionKind::Defined(def) => def.no_alias,
                functions::FunctionKind::Body { no_alias, .. } => *no_alias,
                functions::FunctionKind::Pending { .. } => false,
            };
            let no_alias = opts.no_alias || own_alias;
            let body = self.checked_source(function.listing(), &label, no_alias)?;
            (body, Vec::new(), opts.style.unwrap_or(opts.ksh), no_alias)
        };
        Ok(Entry {
            name: name.to_vec(),
            no_alias,
            ksh,
            mapped: opts.mapped,
            source,
            body,
        })
    }

    fn compile_paths(
        &mut self,
        paths: &[PathBuf],
        output: &Path,
        opts: &CompileOpts,
    ) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for path in paths {
            if path == output {
                return Err(Fault::error("output file is also an input"));
            }
            let meta = fs::metadata(path).map_err(|e| Fault::path(&path.to_string_lossy(), e))?;
            if meta.is_dir() {
                for file in directory_files(path)? {
                    if file == output {
                        continue;
                    }
                    push_entry(&mut entries, self.compile_file_entry(&file, opts)?);
                }
            } else if meta.is_file() {
                push_entry(&mut entries, self.compile_file_entry(path, opts)?);
            } else {
                return Err(Fault::error(format!(
                    "{}: not a file or directory",
                    path.display()
                )));
            }
        }
        Ok(entries)
    }

    fn compile_file_entry(&mut self, path: &Path, opts: &CompileOpts) -> Result<Entry> {
        let name = file_name(path)?;
        let file = File::open(path).map_err(|e| Fault::path(&path.to_string_lossy(), e))?;
        let raw = read_file(file, path)?;
        let body = self.checked_source(raw, &path.to_string_lossy(), opts.no_alias)?;
        Ok(Entry {
            name,
            no_alias: opts.no_alias,
            ksh: opts.ksh,
            mapped: opts.mapped,
            source: path_bytes(path),
            body,
        })
    }

    fn checked_source(&mut self, raw: Vec<u8>, label: &str, no_alias: bool) -> Result<Vec<u8>> {
        let compiled = self.compile_file(raw, label, no_alias)?;
        match compiled.tree {
            Ok(_) => Ok(compiled.bytes),
            Err(error) => Err(Fault::error(format!(
                "{label}:{}: {}",
                error.preceding_lines, error.message
            ))),
        }
    }
}

fn examine(
    args: &[Vec<u8>],
    cwd: &Path,
    automatic: &std::collections::HashSet<PathBuf>,
    fds: &Descriptors,
) -> Result<i32> {
    if args.is_empty() {
        return Err(Fault::error("no files to examine"));
    }
    let mut out = platform::file(fds, 1)?;
    for arg in args {
        let path = absolute(cwd, arg)?;
        let digest = read_digest(&path, automatic)?;
        for entry in &digest.entries {
            out.write_all(&entry.name)?;
            out.write_all(b"\n")?;
        }
    }
    Ok(0)
}

fn parse_args(mut args: &[Vec<u8>]) -> Result<(CompileOpts, &[Vec<u8>])> {
    let mut no_alias = false;
    let mut saw_z = false;
    let mut saw_k = false;
    let mut saw_r = false;
    let mut saw_map = false;
    let mut defined = false;
    let mut patterns = false;
    let mut autoload_sources = false;
    let mut examine = false;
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
                b'U' => no_alias = true,
                b'z' => saw_z = true,
                b'k' => saw_k = true,
                b'R' => saw_r = true,
                b'M' => saw_map = true,
                b'c' => defined = true,
                b'm' => patterns = true,
                b'a' => autoload_sources = true,
                b't' => examine = true,
                _ => {
                    return Err(Fault::error(format!(
                        "bad option: -{}",
                        String::from_utf8_lossy(&[flag])
                    )));
                }
            }
        }
    }
    if saw_z && saw_k {
        return Err(Fault::error("-z and -k are mutually exclusive"));
    }
    if saw_r && saw_map {
        return Err(Fault::error("-R and -M are mutually exclusive"));
    }
    if examine
        && (defined
            || patterns
            || autoload_sources
            || no_alias
            || saw_z
            || saw_k
            || saw_r
            || saw_map)
    {
        return Err(Fault::error("invalid option combination"));
    }
    let style = if saw_k {
        Some(true)
    } else if saw_z {
        Some(false)
    } else {
        None
    };
    Ok((
        CompileOpts {
            no_alias,
            style,
            ksh: style.unwrap_or(false),
            mapped: saw_map,
            defined,
            patterns,
            autoload_sources,
            examine,
        },
        args,
    ))
}

fn push_entry(entries: &mut Vec<Entry>, entry: Entry) {
    if let Some(pos) = entries.iter().position(|old| old.name == entry.name) {
        entries[pos] = entry;
    } else {
        entries.push(entry);
    }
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

fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_encoded_bytes().to_vec()
}

fn read_file(file: File, path: &Path) -> Result<Vec<u8>> {
    zeta_lex::read_bounded(file, zeta_lex::MAX_SOURCE_BYTES)
        .map_err(|e| Fault::path(&path.to_string_lossy(), e))
}

fn read_digest(path: &Path, automatic: &std::collections::HashSet<PathBuf>) -> Result<Digest> {
    let file = fpath::open(path, automatic).map_err(|e| Fault::path(&path.to_string_lossy(), e))?;
    read_open_digest(file, path)
}

fn read_open_digest(file: File, path: &Path) -> Result<Digest> {
    let meta = file
        .metadata()
        .map_err(|e| Fault::path(&path.to_string_lossy(), e))?;
    if !meta.is_file() {
        return Err(Fault::error(foreign_message(path)));
    }
    let mtime = meta
        .modified()
        .map_err(|e| Fault::path(&path.to_string_lossy(), e))?;
    let bytes = read_file(file, path)?;
    let digest = parse(&bytes).map_err(|_| Fault::error(foreign_message(path)))?;
    if is_stale(&digest, mtime) {
        return Err(Fault::error(stale_message(path)));
    }
    Ok(digest)
}

fn foreign_message(path: &Path) -> String {
    format!("{}: not a compiled function file", path.display())
}

fn stale_message(path: &Path) -> String {
    format!("{}: compiled function file is out of date", path.display())
}

/// Inspect only current, regular Zeta sidecars. Sourcing still reads the
/// requested script, so a writable sibling cannot replace its contents.
pub(super) fn damaged_sidecar(plain: &Path) -> bool {
    let mut name = plain.as_os_str().to_owned();
    name.push(".zwc");
    let path = Path::new(&name);
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) || !preferred(path, plain) {
        return false;
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(bytes) = read_file(file, path) else {
        return false;
    };
    bytes.starts_with(MAGIC) && parse(&bytes).is_err()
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

fn is_stale(digest: &Digest, zwc_mtime: SystemTime) -> bool {
    digest
        .entries
        .iter()
        .any(|entry| source_newer(&entry.source, zwc_mtime))
}

fn source_newer(source: &[u8], zwc_mtime: SystemTime) -> bool {
    if source.is_empty() {
        return false;
    }
    let Ok(native) = word::native(source) else {
        return true;
    };
    match fs::metadata(Path::new(native)) {
        Ok(meta) => meta.modified().is_ok_and(|mtime| mtime > zwc_mtime) || !meta.is_file(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

fn encode(entries: &[Entry]) -> Result<Vec<u8>> {
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return Err(Fault::error("no files to compile"));
    }
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(u32::try_from(entries.len()).unwrap_or(u32::MAX)).to_le_bytes());
    let mut total = 0u64;
    for entry in entries {
        total = total.saturating_add(entry.body.len() as u64);
        if total > zeta_lex::MAX_SOURCE_BYTES {
            return Err(Fault::error("compiled file is too large"));
        }
        write_chunk(&mut out, &entry.name)?;
        out.push(flag_byte(entry));
        write_chunk(&mut out, &entry.source)?;
        write_chunk(&mut out, &entry.body)?;
    }
    out.extend_from_slice(blake3::hash(&out).as_bytes());
    Ok(out)
}

fn flag_byte(entry: &Entry) -> u8 {
    u8::from(entry.no_alias) | (u8::from(entry.ksh) << 1) | (u8::from(entry.mapped) << 2)
}

fn write_chunk(out: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    let len = u32::try_from(bytes.len()).map_err(|_| Fault::error("compiled file is too large"))?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn parse(bytes: &[u8]) -> std::result::Result<Digest, ()> {
    let mut cursor = Cursor { bytes, at: 0 };
    let magic = cursor.take(MAGIC.len()).ok_or(())?;
    if magic != MAGIC {
        return Err(());
    }
    let version = cursor.u32().ok_or(())?;
    if version == VERSION {
        let end = bytes.len().checked_sub(blake3::OUT_LEN).ok_or(())?;
        let (payload, sum) = bytes.split_at(end);
        if blake3::hash(payload).as_bytes() != sum {
            return Err(());
        }
        cursor.bytes = payload;
    } else if version != 1 {
        return Err(());
    }
    let count = cursor.u32().ok_or(())? as usize;
    if count > MAX_ENTRIES || count > (cursor.bytes.len() - cursor.at) / 14 {
        return Err(());
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let name = cursor.chunk(MAX_NAME).ok_or(())?;
        if name.is_empty() || name.contains(&0) || name.contains(&b'/') || name.contains(&b'\\') {
            return Err(());
        }
        let flags = cursor.u8().ok_or(())?;
        if flags & !(NO_ALIAS | KSH | MAPPED) != 0 {
            return Err(());
        }
        let source = cursor.chunk(MAX_NAME).ok_or(())?;
        let body = cursor
            .chunk(zeta_lex::MAX_SOURCE_BYTES as usize)
            .ok_or(())?;
        entries.push(Entry {
            name,
            no_alias: flags & NO_ALIAS != 0,
            ksh: flags & KSH != 0,
            mapped: flags & MAPPED != 0,
            source,
            body,
        });
    }
    if cursor.at != cursor.bytes.len() {
        return Err(());
    }
    Ok(Digest { entries })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }
    fn chunk(&mut self, limit: usize) -> Option<Vec<u8>> {
        let len = self.u32()? as usize;
        if len > limit {
            return None;
        }
        self.take(len).map(|bytes| bytes.to_vec())
    }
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
                "is a directory",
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
    fn damaged_header_warns_at_source_line_and_runs_plain_script() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("lib")).unwrap();
        std::fs::write(root.join("lib/task"), "print ran\n").unwrap();
        let (status, out, err) = crate::tests::eval_at("zcompile lib/task", root);
        assert_eq!((status.last, out.as_str(), err.as_str()), (0, "", ""));
        let path = root.join("lib/task.zwc");
        let mut bytes = std::fs::read(&path).unwrap();
        let count = super::MAGIC.len() + 4;
        bytes[count..count + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(path, bytes).unwrap();
        let (status, out, err) = crate::tests::eval_at("eval '( :\n :\n source lib/task )'", root);
        assert_eq!((status.last, out.as_str()), (0, "ran\n"));
        assert_eq!(err, "(eval):3: lib/task.zwc: invalid description: task\n");
    }

    #[test]
    fn zcompile_lists_digests_and_refuses_foreign_or_stale() {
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
            zcompile pack
            zcompile -t pack.zwc
            zcompile -M mappedfn
            zcompile -R readfn
            zcompile -t mappedfn.zwc readfn.zwc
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
            out, "hello\none\ntwo\nmappedfn\nreadfn\nalpha\ngamma\n",
            "{err}"
        );
        assert!(err.is_empty(), "{err}");

        let good = std::fs::read(root.join("hello.zwc")).unwrap();
        let mut magic = good.clone();
        magic[0] = b'X';
        std::fs::write(root.join("magic.zwc"), magic).unwrap();
        let (status, out, err) = crate::tests::eval_at("zcompile -t magic.zwc", root);
        assert_eq!(status.last, 1, "{out}{err}");
        assert!(err.contains("not a compiled function file"), "{err}");
        assert!(out.is_empty(), "{out}");

        let mut version = good;
        version[8] = 0xff;
        std::fs::write(root.join("version.zwc"), version).unwrap();
        let (status, out, err) = crate::tests::eval_at("zcompile -t version.zwc", root);
        assert_eq!(status.last, 1, "{out}{err}");
        assert!(err.contains("not a compiled function file"), "{err}");
        assert!(out.is_empty(), "{out}");

        set_mtime(
            &root.join("hello"),
            SystemTime::now() + Duration::from_secs(3600),
        );
        let (status, out, err) = crate::tests::eval_at("zcompile -t hello.zwc", root);
        assert_eq!(status.last, 1, "{out}{err}");
        assert!(err.contains("out of date"), "{err}");
        assert!(out.is_empty(), "{out}");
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
        assert!(err.contains("not a compiled function file"), "{err}");

        let (status, out, err) = crate::tests::eval_at("zcompile hello", root);
        assert_eq!((status.last, out.as_str()), (0, ""), "{err}");
        set_mtime(
            &root.join("hello"),
            SystemTime::now() + Duration::from_secs(3600),
        );
        let (status, out, err) =
            crate::tests::eval_at("autoload -w hello.zwc || print refused", root);
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "refused\n", "{err}");
        assert!(err.contains("out of date"), "{err}");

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
        assert!(err.contains("not a compiled function file"), "{err}");
    }
}
