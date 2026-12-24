//! Small byte-keyed snapshots. Each record is two little-endian u32-length
//! prefixed strings. Publish complete snapshots by same-directory rename.
use super::*;
use std::{
    fs::{File, OpenOptions},
    io::Read,
};

const MAGIC: &[u8] = b"ZETA-KV\x01";
const LIMIT: usize = 16 * 1024 * 1024;
const MAX_KEYS: usize = 100_000;

#[derive(PartialEq)]
pub(super) struct Database {
    path: PathBuf,
    readonly: bool,
}

fn invalid() -> Fault {
    Fault::error("invalid or oversized zeta database")
}

fn field(input: &mut &[u8]) -> Result<Vec<u8>> {
    let (len, rest) = input.split_first_chunk::<4>().ok_or_else(invalid)?;
    let (value, rest) = rest
        .split_at_checked(u32::from_le_bytes(*len) as usize)
        .ok_or_else(invalid)?;
    *input = rest;
    Ok(value.to_vec())
}

/// Whether a file starts with one of GDBM's magic numbers (gdbmconst.h), in
/// either byte order.
fn gdbm(bytes: &[u8]) -> bool {
    bytes.first_chunk::<4>().is_some_and(|magic| {
        [u32::from_le_bytes(*magic), u32::from_be_bytes(*magic)]
            .iter()
            .any(|magic| {
                // The older format, 32 and 64 bits, and both with a counter.
                matches!(magic, 0x1357_9acd..=0x1357_9ad1)
            })
    })
}

impl Database {
    pub(super) fn read(&self) -> Result<Data> {
        let mut bytes = Vec::new();
        File::open(&self.path)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        let mut map = BTreeMap::new();
        if !bytes.is_empty() {
            if bytes.len() > LIMIT {
                return Err(invalid());
            }
            let mut input = match bytes.strip_prefix(MAGIC) {
                Some(input) => input,
                None if gdbm(&bytes) => {
                    return Err(Fault::error(format!(
                        "{}: a GDBM file; zeta keeps databases in a format of its own",
                        self.path.display()
                    )));
                }
                None => return Err(invalid()),
            };
            while !input.is_empty() {
                let key = field(&mut input)?;
                let value = field(&mut input)?;
                if map.len() == MAX_KEYS || map.insert(key, value).is_some() {
                    return Err(invalid());
                }
            }
        }
        Ok(Data::association(map))
    }

    pub(super) fn write(&self, data: &Data) -> Result<()> {
        if self.readonly {
            return Err(Fault::error("read-only database"));
        }
        let Data::Association(map) = data else {
            return Err(Fault::error("tied parameter must remain associative"));
        };
        if map.len() > MAX_KEYS {
            return Err(invalid());
        }
        let mut bytes = MAGIC.to_vec();
        for (key, value) in map.iter() {
            for field in [key, value] {
                if bytes.len() + 4 + field.len() > LIMIT {
                    return Err(invalid());
                }
                bytes.extend_from_slice(&(field.len() as u32).to_le_bytes());
                bytes.extend_from_slice(field);
            }
        }
        let parent = self.path.parent().ok_or_else(invalid)?;
        let mut tmp = crate::temp::create(parent, || tempfile::NamedTempFile::new_in(parent))?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        #[cfg(not(windows))]
        tmp.persist(&self.path).map_err(|e| e.error)?;
        #[cfg(windows)]
        if let Err(mut failure) = tmp.persist(&self.path) {
            use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};

            if !matches!(
                failure.error.raw_os_error().map(|code| code as u32),
                Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
            ) {
                return Err(failure.error.into());
            }
            platform::replace_open_file(failure.file.as_file(), &self.path)?;
            failure.file.disable_cleanup(true);
        }
        Ok(())
    }
}

#[test]
fn database_retries_denied_names() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database {
        path: dir.path().join("data"),
        readonly: false,
    };
    crate::temp::tests::check_denials(dir.path(), || {
        db.write(&Data::association(BTreeMap::new()))
            .err()
            .map_or_else(String::new, |e| e.message)
    });
}

impl Shell<'_> {
    // Re-read before a mutation so other bindings' changes survive.
    pub(super) fn for_update(&self, name: &str) -> Result<Parameter> {
        let mut p = self.current(name);
        if let Some(db) = &p.database {
            p.data = db.read()?;
        }
        Ok(p)
    }

    pub(super) fn database_builtin(
        &mut self,
        cmd: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let Some(name) = args.last().and_then(|name| std::str::from_utf8(name).ok()) else {
            return self.database_builtin_resolved(cmd, args, fds);
        };
        self.with_reference(name, |shell, resolved| {
            let mut resolved_args = args.to_vec();
            if let Some(last) = resolved_args.last_mut() {
                *last = resolved.as_bytes().to_vec();
            }
            shell.database_builtin_resolved(cmd, &resolved_args, fds)
        })
    }

    fn database_builtin_resolved(
        &mut self,
        cmd: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let Some((last, options)) = args.split_last() else {
            return Err(Fault::error("missing parameter"));
        };
        let name = std::str::from_utf8(last)
            .ok()
            .filter(|n| params::identifier(n))
            .ok_or_else(|| Fault::error("invalid parameter name"))?;
        let p = self.current(name);
        if cmd == "ztie" {
            let mut opts = options.iter().map(Vec::as_slice);
            let (mut driver, mut file, mut readonly) = (None, None, false);
            while let Some(opt) = opts.next() {
                match opt {
                    b"-r" => readonly = true,
                    b"-d" => driver = opts.next(),
                    b"-f" => file = opts.next(),
                    _ => return Err(Fault::error("invalid ztie option")),
                }
            }
            let (Some(b"db/gdbm"), Some(path)) = (driver, file) else {
                return Err(Fault::error("expected -d db/gdbm -f file"));
            };
            if p.readonly
                || p.database.is_some()
                || p.tied_to.is_some()
                || p.reference_depth.is_some()
                || params::path_scalar(name).is_some()
                || !params::prompt_names(name).is_empty()
                || self.modules.available('p', name)
            {
                return Err(Fault::error(format!("cannot tie {name}")));
            }
            let path = self.cwd.join(word::native(path)?);
            let mut open = OpenOptions::new();
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
            let handle = open
                .read(true)
                .write(!readonly)
                .create(!readonly)
                .open(&path)?;
            if !handle.metadata()?.is_file() {
                return Err(invalid());
            }
            drop(handle);
            let db = Database {
                path: platform::physical_path(&path)?,
                readonly,
            };
            self.store_single(
                name,
                Parameter {
                    data: db.read()?,
                    database: Some(Arc::new(db)),
                    readonly,
                    ..Default::default()
                },
            )?;
        } else {
            let db = p
                .database
                .ok_or_else(|| Fault::error(format!("{name}: not tied")))?;
            match cmd {
                "zgdbmpath" if options.is_empty() => {
                    self.assign(
                        "REPLY",
                        Data::Scalar(word::directory_bytes(&db.path)),
                        false,
                        fds,
                    )?;
                }
                "zuntie" if options.is_empty() || matches!(options, [opt] if opt == b"-u") => {
                    if p.readonly && options.is_empty() {
                        return Err(Fault::read_only(name));
                    }
                    self.variables.remove(name);
                }
                _ => return Err(Fault::error("invalid arguments")),
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
#[path = "tests/v11db_gdbm.rs"]
mod v11db_gdbm;
