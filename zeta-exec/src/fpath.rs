// Locate zsh's shell functions: those that come with zeta, those of an
// installed zsh, or the Functions and Completion trees of zsh's source.
use super::{Data, Parameter};
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

/// The `FPATH` of a shell that was given none. The search takes some 200
/// system calls, so it waits until something asks for a function directory.
#[derive(Default)]
pub(super) struct Preset {
    /// Where the shell this worker serves would search: its `PATH` and
    /// `ZETA_ZSH_TEST_DIR`. Without it, those of this process.
    origin: Option<[OsString; 2]>,
    found: OnceLock<Found>,
    /// Whether the person at the prompt was told of a refused folder.
    told: AtomicBool,
}

struct Found {
    name: String,
    parameter: Arc<Parameter>,
    dirs: HashSet<PathBuf>,
    refused: Option<Refused>,
}

/// A folder with functions that the search passed over, for others than the
/// user could change what is in it.
#[derive(Debug, PartialEq, Eq)]
struct Refused {
    folder: PathBuf,
    /// The folder itself, one above it or a file in it, and what is wrong there.
    place: PathBuf,
    why: &'static str,
}

impl Refused {
    /// The reason for a person. Windows can ask a server for the name of an
    /// account, so only a shell that shows the line looks it up.
    fn reason(&self) -> String {
        let place = self.place.display();
        #[cfg(windows)]
        if self.why == CHANGED
            && let Some(name) = super::platform::changed_by(&self.place, self.place != self.folder)
        {
            return format!("{place} can be changed by {name}");
        }
        format!("{place} {}", self.why)
    }
}

impl Preset {
    pub(super) fn of_shell(path: &OsStr, test_dir: &OsStr) -> Self {
        Self {
            origin: Some([path.into(), test_dir.into()]),
            ..Default::default()
        }
    }

    /// What `of_shell` needs in another process.
    pub(super) fn origin(&self) -> [OsString; 2] {
        self.origin.clone().unwrap_or_else(|| {
            ["PATH", "ZETA_ZSH_TEST_DIR"].map(|name| env::var_os(name).unwrap_or_default())
        })
    }

    fn found(&self) -> &Found {
        self.found.get_or_init(|| {
            let (value, refused) = match &self.origin {
                None => discover(),
                Some([path, test_dir]) => {
                    search(program().as_deref(), Some(path), Some(test_dir), None)
                }
            };
            Found {
                name: "FPATH".into(),
                refused,
                dirs: if value.is_empty() {
                    HashSet::new()
                } else {
                    env::split_paths(&value).collect()
                },
                parameter: Arc::new(Parameter {
                    data: Data::Scalar(value.into_encoded_bytes()),
                    ..Default::default()
                }),
            }
        })
    }

    pub(super) fn searched(&self) -> bool {
        self.found.get().is_some()
    }

    /// The refused folder, once and only after a search.
    fn untold(&self) -> Option<&Refused> {
        let refused = self.found.get()?.refused.as_ref()?;
        (!self.told.swap(true, Ordering::Relaxed)).then_some(refused)
    }

    pub(super) fn parameter(&self) -> (&String, &Arc<Parameter>) {
        let found = self.found();
        (&found.name, &found.parameter)
    }
}

/// The directories the shell chose itself: a file there must be trusted.
#[derive(Clone)]
pub(super) enum Automatic {
    Listed(Arc<HashSet<PathBuf>>),
    Preset(Arc<Preset>),
}

impl Automatic {
    pub(super) fn contains(&self, dir: &Path) -> bool {
        match self {
            Self::Listed(dirs) => dirs.contains(dir),
            Self::Preset(preset) => preset.found().dirs.contains(dir),
        }
    }

    /// The directories, unless they were not searched for yet.
    pub(super) fn known(&self) -> Option<&HashSet<PathBuf>> {
        match self {
            Self::Listed(dirs) => Some(dirs),
            Self::Preset(preset) => preset.found.get().map(|found| &found.dirs),
        }
    }

    /// Search now, before the answer could become another one.
    pub(super) fn settle(&self) {
        if let Self::Preset(preset) = self {
            preset.found();
        }
    }
}

impl From<HashSet<PathBuf>> for Automatic {
    fn from(dirs: HashSet<PathBuf>) -> Self {
        Self::Listed(Arc::new(dirs))
    }
}

impl PartialEq for Automatic {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Listed(a), Self::Listed(b)) => a == b,
            (Self::Preset(a), Self::Preset(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

fn trusted_owner(owner: u32) -> bool {
    owner == 0 || owner == super::platform::identity("EUID")
}
fn trusted(owner: u32, mode: u32) -> bool {
    trusted_owner(owner) && mode & 0o022 == 0
}
pub(super) fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(unix)]
    {
        meta.is_symlink()
    }
}
fn trusted_dir(path: &Path) -> bool {
    directory_trust(path, false)
}
fn directory_trust(path: &Path, ancestor: bool) -> bool {
    distrust(path, ancestor).is_none()
}
const CHANGED: &str = "can be changed by other accounts";
/// Why a folder is not trusted. Of a folder above, only what could replace
/// the one below counts.
fn distrust(path: &Path, ancestor: bool) -> Option<&'static str> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Some("cannot be looked at");
    };
    if linked(&meta) {
        return Some("is a link");
    }
    if !meta.is_dir() {
        return Some("is not a folder");
    }
    #[cfg(windows)]
    let access = if ancestor {
        super::platform::ancestor_access(path)
    } else {
        super::platform::file_access(path, &meta, false)
    };
    #[cfg(unix)]
    let access = {
        let _ = ancestor;
        super::platform::file_access(path, &meta, false)
    };
    match access {
        Err(_) => Some("cannot be looked at"),
        Ok((owner, ..)) if !trusted_owner(owner) => Some("belongs to another account"),
        Ok((owner, _, mode)) => (!trusted(owner, mode)).then_some(CHANGED),
    }
}
/// Why the functions in `folder` are not used, though they are there.
fn refusal(folder: &Path) -> Option<Refused> {
    let mut places = folder.ancestors();
    let (place, why) = places
        .next()
        .and_then(|dir| Some((dir.to_owned(), distrust(dir, false)?)))
        .or_else(|| places.find_map(|dir| Some((dir.to_owned(), distrust(dir, true)?))))
        .or_else(|| {
            let file = folder.join(MARK);
            let refused = matches!(checked_file(&file), Err(e) if e.kind() == io::ErrorKind::PermissionDenied);
            refused.then_some((file, "belongs to or can be changed by other accounts"))
        })?;
    Some(Refused {
        folder: folder.into(),
        place,
        why,
    })
}
fn trusted_ancestors(dir: &Path) -> bool {
    dir.is_absolute()
        && !dir
            .components()
            .any(|p| p == std::path::Component::ParentDir)
        && trusted_dir(dir)
        && dir.ancestors().skip(1).all(|p| directory_trust(p, true))
}
fn checked_file(path: &Path) -> io::Result<File> {
    checked_file_options(path, true, false).map(|(file, _)| file)
}
pub(super) fn checked_file_options(
    path: &Path,
    allow_root: bool,
    write: bool,
) -> io::Result<(File, fs::Metadata)> {
    let mut options = File::options();
    options.read(true).write(write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if !allow_root && !write {
            options.access_mode(
                windows_sys::Win32::Foundation::GENERIC_READ
                    | windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES,
            );
        }
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    #[cfg(windows)]
    let (owner, _, mode) = if allow_root {
        super::platform::handle_access(&file)?
    } else if super::platform::private_acl(&file, false)? {
        (super::platform::identity("EUID"), 0, 0o600)
    } else {
        return Err(io::ErrorKind::PermissionDenied.into());
    };
    #[cfg(unix)]
    let (owner, _, mode) = super::platform::file_access(path, &meta, true)?;
    if !meta.is_file()
        || linked(&meta)
        || !trusted(owner, mode)
        || !allow_root && owner != super::platform::identity("EUID")
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((file, meta))
}
pub(super) fn open(path: &Path, automatic: &Automatic) -> io::Result<File> {
    if let Some(dir) = path.parent()
        && automatic.contains(dir)
    {
        if !trusted_ancestors(dir) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        return checked_file(path);
    }
    File::open(path)
}
fn children(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(entries) = root.read_dir() {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir())
                && !entry.file_name().as_encoded_bytes().starts_with(b".")
            {
                dirs.push(entry.path());
            }
        }
    }
    dirs.sort();
    dirs
}

fn tree(root: &Path, paths: &mut Vec<PathBuf>) {
    if trusted_dir(root) {
        paths.push(root.into());
        for child in children(root) {
            tree(&child, paths);
        }
    }
}

/// The function that marks a folder with zsh's functions.
const MARK: &str = "is-at-least";

fn installed(share: &Path) -> Vec<PathBuf> {
    // Some distributions omit the version component or flatten all functions.
    // Packaged trees hold both autoloadable functions and Completion.
    let mut candidates = vec![vec![share.join("functions"), share.join("Completion")]];
    let mut versions = children(share);
    versions.reverse();
    versions.retain(|dir| {
        trusted_dir(dir)
            && dir
                .file_name()
                .is_some_and(|n| n.as_encoded_bytes().first().is_some_and(u8::is_ascii_digit))
    });
    // An upgrade can leave the library of another version beside ours.
    versions.sort_by_key(|dir| !dir.ends_with(crate::ZSH_VERSION));
    for version in versions {
        candidates.push(vec![version.join("functions"), version.join("Completion")]);
    }
    for roots in candidates {
        let mut paths = Vec::new();
        for root in roots {
            tree(&root, &mut paths);
        }
        if paths.iter().any(|p| checked_file(&p.join(MARK)).is_ok()) {
            let mut site = ["site-functions", "vendor-functions", "vendor-completions"]
                .map(|name| share.join(name))
                .into_iter()
                .filter(|dir| trusted_dir(dir))
                .collect::<Vec<_>>();
            site.append(&mut paths);
            return site;
        }
    }
    vec![]
}

pub(super) fn installed_path(share: &Path) -> Option<OsString> {
    let paths = installed(share);
    (!paths.is_empty()).then(|| join(&paths))
}

fn packaged_share(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.parent()?.join("share/zeta"))
}

/// The function folder below a `share` folder, whoever may change it.
fn library(share: &Path) -> Option<PathBuf> {
    std::iter::once(share.into())
        .chain(children(share))
        .flat_map(|root| ["functions", "functions/Misc"].map(|name| root.join(name)))
        .find(|dir| dir.join(MARK).is_file())
}

/// Where the functions that come with zeta lie without a prefix: in a folder
/// beside the program, or in the source tree whose build it is.
fn beside(exe: &Path) -> Vec<PathBuf> {
    let Some(bin) = exe.parent() else {
        return vec![];
    };
    // target/debug, target/debug/deps, or target/TRIPLE/debug/deps.
    let source = bin
        .ancestors()
        .skip(1)
        .take(4)
        .find(|dir| dir.join("zeta-exec/Cargo.toml").is_file());
    std::iter::once(bin)
        .chain(source)
        .map(|dir| dir.join("functions"))
        .filter(|dir| dir.join(MARK).is_file())
        .collect()
}

/// This program. Tests of this crate name one where they need it: where their
/// own lies, and who may write there, must not change what they see.
fn program() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    env::current_exe().ok()
}

fn discover() -> (OsString, Option<Refused>) {
    let exe = program();
    let path = env::var_os("PATH");
    let test_dir = env::var_os("ZETA_ZSH_TEST_DIR");
    let fpath = env::var_os("FPATH");
    search(
        exe.as_deref(),
        path.as_deref(),
        test_dir.as_deref(),
        fpath.as_deref(),
    )
}

/// The function directories, and the first folder with functions that was
/// refused on the way to them.
fn search(
    exe: Option<&Path>,
    path: Option<&OsStr>,
    test_dir: Option<&OsStr>,
    fpath: Option<&OsStr>,
) -> (OsString, Option<Refused>) {
    if fpath.is_some_and(|value| value.is_empty()) {
        return Default::default();
    }
    let mut refused = None;
    if let Some(exe) = exe {
        if let Some(share) = packaged_share(exe) {
            if trusted_ancestors(&share)
                && let Some(discovered) = installed_path(&share)
            {
                return (discovered, refused);
            }
            refused = library(&share).as_deref().and_then(refusal);
        }
        for own in beside(exe) {
            if trusted_ancestors(&own) && checked_file(&own.join(MARK)).is_ok() {
                return (join(&[own]), refused);
            }
            refused = refused.or_else(|| refusal(&own));
        }
    }
    for bin in path.iter().flat_map(env::split_paths) {
        if !trusted_ancestors(&bin) {
            continue;
        }
        let exe = bin.join(format!("zsh{}", env::consts::EXE_SUFFIX));
        if !exe.is_file() {
            continue;
        }
        // Also handle /bin and package-manager links into a versioned prefix.
        for executable in std::iter::once(exe.clone()).chain(super::platform::physical_path(&exe)) {
            if let Some(share) = executable
                .parent()
                .and_then(Path::parent)
                .map(|p| p.join("share/zsh"))
            {
                if trusted_ancestors(&share)
                    && let Some(discovered) = installed_path(&share)
                {
                    return (discovered, refused);
                }
                refused = refused.or_else(|| library(&share).as_deref().and_then(refusal));
            }
        }
    }

    if let Some(test) = test_dir
        && let Some(root) = Path::new(test).parent()
        && let misc = root.join("Functions/Misc")
        && misc.join(MARK).is_file()
    {
        if trusted_ancestors(&misc) && checked_file(&misc.join(MARK)).is_ok() {
            let mut paths = vec![];
            for child in children(&root.join("Functions")) {
                tree(&child, &mut paths);
            }
            tree(&root.join("Completion"), &mut paths);
            return (join(&paths), refused);
        }
        refused = refused.or_else(|| refusal(&misc));
    }
    (OsString::new(), refused)
}

fn join(paths: &[PathBuf]) -> OsString {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        let Ok(abs) = std::path::absolute(p) else {
            continue;
        };
        // A directory that vanished after discovery is skipped, and the first
        // copy of a repeated fpath entry wins.
        if !abs.is_dir() {
            continue;
        }
        let bytes = super::word::directory_bytes(&abs);
        if !seen.insert(bytes.clone()) {
            continue;
        }
        if let Ok(native) = super::word::native(&bytes) {
            out.push(native.to_owned());
        }
    }
    env::join_paths(out).unwrap_or_default()
}

impl super::Shell<'_> {
    /// Before a prompt: say once that a folder with functions is not used.
    /// Without the line, only a missing `compinit` would show it. It is left
    /// out when the user put that folder into `fpath`, for its functions are
    /// used then, or another one that has `compinit`.
    pub(super) fn tell_refused_functions(&self, fds: &super::Descriptors) {
        if let Automatic::Preset(preset) = &self.automatic_fpath
            && let Some(refused) = preset.untold()
            && !self.names_a_library(preset, &refused.folder)
            && let Ok(mut out) = super::platform::file(fds, 2)
        {
            let _ = writeln!(
                out,
                "zeta: the functions in {} are not used: {}",
                refused.folder.display(),
                refused.reason()
            );
        }
    }

    /// Whether `fpath` has the folder `refused`, or one with `compinit` that is
    /// not one of those the search found.
    fn names_a_library(&self, preset: &Preset, refused: &Path) -> bool {
        let Some(Data::Scalar(value)) = self.variables.get("FPATH").map(|p| &p.data) else {
            return false;
        };
        // An empty text would be one empty path, the current folder.
        if value.is_empty() {
            return false;
        }
        let refused = refused.canonicalize().ok();
        super::word::native(value).is_ok_and(|value| {
            env::split_paths(value)
                .filter(|dir| !preset.found().dirs.contains(dir))
                .map(|dir| self.locate(dir))
                .any(|dir| {
                    dir.join("compinit").is_file()
                        || refused.is_some() && dir.canonicalize().ok() == refused
                })
        })
    }

    pub(super) fn autoload_file(
        &mut self,
        name: &[u8],
        path: Option<&Path>,
        fallback: bool,
        fds: &super::Descriptors,
    ) -> super::Result<(PathBuf, super::zwc::Code)> {
        if let Some(path) = path {
            // -w and resolved compiled functions already point at the digest.
            // Otherwise try the same dumps as an fpath lookup before -d fallback.
            use super::zwc;
            use io::ErrorKind::{NotADirectory, NotFound, PermissionDenied};
            let dumps = if zwc::is_digest(path) {
                vec![path.to_owned()]
            } else {
                let mut single = path.as_os_str().to_owned();
                single.push(".zwc");
                let directory = path.parent().and_then(zwc::directory_digest);
                zwc::candidates(PathBuf::from(single), directory)
            };
            for dump in dumps {
                match self.prefer(&dump, &dump.to_string_lossy(), path, name, true, fds) {
                    zwc::Hit::Use(source, ksh) => {
                        return Ok((dump, zwc::Code::Compiled(source, ksh)));
                    }
                    zwc::Hit::Refuse(message) => return Err(super::Fault::error(message)),
                    zwc::Hit::Miss => {}
                }
            }
            if zwc::is_digest(path) {
                return self.function_file(name, fds);
            }
            match open(path, &self.automatic_fpath) {
                Ok(_) if path.is_dir() => {
                    if !fallback {
                        return Err(super::functions::missing_definition(name));
                    }
                }
                Ok(file) => return Ok((path.to_owned(), zwc::Code::Plain(file))),
                // getfpfunc skips inaccessible candidates. Errors reading an
                // opened file are handled separately by resolve_function.
                Err(e) if matches!(e.kind(), NotFound | NotADirectory | PermissionDenied) => {
                    if !fallback {
                        return Err(super::functions::missing_definition(name));
                    }
                }
                Err(e) => return Err(super::Fault::path(&path.to_string_lossy(), e)),
            }
        }
        self.function_file(name, fds)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn discover_with(
        exe: Option<&Path>,
        path: Option<&OsStr>,
        test_dir: Option<&OsStr>,
        fpath: Option<&OsStr>,
    ) -> OsString {
        search(exe, path, test_dir, fpath).0
    }

    fn check_autoload(root: &Path, script: &str, expected: &str) {
        let (status, out, err) = crate::tests::eval_at(script, root);
        assert_eq!(status.last, 0, "{script}: {err}");
        assert_eq!(out, expected, "{script}: {err}");
        assert_eq!(err, "", "{script}");
    }

    #[test]
    fn autoload_u_suppresses_aliases_only_for_the_marked_file() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["normal", "literal"] {
            fs::write(dir.path().join(name), "print body\n").unwrap();
        }
        check_autoload(
            dir.path(),
            "fpath=(.); alias print='print expanded'\nautoload -U literal; autoload normal; literal; normal",
            "body\nexpanded body\n",
        );
    }

    #[test]
    fn autoload_styles_control_the_first_call_of_a_multi_function_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("entry"),
            "helper() { print helper $1; }\nentry() { helper $1; }\nprint init\n",
        )
        .unwrap();
        for (option, flags, immediate) in [
            ("unsetopt", "", false),
            ("setopt", "", true),
            ("unsetopt", "-k", true),
            ("setopt", "-z", false),
        ] {
            check_autoload(
                dir.path(),
                &format!(
                    "fpath=(.); {option} KSH_AUTOLOAD; autoload {flags} entry; entry first; entry second"
                ),
                if immediate {
                    "init\nhelper first\nhelper second\n"
                } else {
                    "init\nhelper second\n"
                },
            );
        }
    }

    #[test]
    fn autoload_x_replaces_the_stub_and_plus_x_only_loads() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("stub"), "print loaded $1\n").unwrap();
        check_autoload(
            dir.path(),
            "fpath=(.); stub() { print stub; autoload -X; }; stub one; fpath=(); stub two",
            "stub\nloaded one\nloaded two\n",
        );
        check_autoload(
            dir.path(),
            "fpath=(.); autoload +X stub && print ready; fpath=(); autoload +X stub || print defined; stub later",
            "ready\ndefined\nloaded later\n",
        );
    }

    #[test]
    fn autoload_absolute_path_finds_single_function_dump() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("solo"), "print single\n").unwrap();
        check_autoload(root, "zcompile solo", "");
        fs::remove_file(root.join("solo")).unwrap();
        check_autoload(root, r#"fpath=(); autoload "$PWD/solo"; solo"#, "single\n");
    }

    #[test]
    fn autoload_absolute_path_checks_dumps_before_d_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("lib")).unwrap();
        fs::write(root.join("lib/first"), "print compiled\n").unwrap();
        fs::write(root.join("lib/second"), "print second\n").unwrap();
        fs::write(root.join("first"), "print shadow\n").unwrap();
        fs::write(root.join("third"), "print fallback\n").unwrap();
        check_autoload(root, "zcompile lib", "");
        fs::remove_file(root.join("lib/first")).unwrap();
        check_autoload(
            root,
            r#"fpath=(); autoload -w "$PWD/lib.zwc" && second && first"#,
            "second\ncompiled\n",
        );
        check_autoload(
            root,
            r#"fpath=(.); autoload -d "$PWD/lib/first" "$PWD/lib/third"; first; third"#,
            "compiled\nfallback\n",
        );
    }

    #[test]
    fn autoload_default_path_and_resolution() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("lib")).unwrap();
        for name in ["fallback", "pinned", "later", "early"] {
            fs::write(dir.path().join("lib").join(name), format!("print {name}")).unwrap();
        }
        let check = |script: &str, expected: &str| check_autoload(dir.path(), script, expected);
        check(
            r#"fpath=(); autoload -d "$PWD/missing/fallback"; fpath=(lib); fallback"#,
            "fallback\n",
        );
        check(
            "fpath=(); autoload -r later && print deferred; fpath=(lib); later",
            "deferred\nlater\n",
        );
        check(
            "fpath=(lib); autoload -r pinned; fpath=(); pinned",
            "pinned\n",
        );
        check(
            "fpath=(lib); autoload +X early && print ready; fpath=(); early",
            "ready\nearly\n",
        );
        check(
            "fpath=(lib); autoload pinned; autoload -R pinned; fpath=(); pinned",
            "pinned\n",
        );
    }

    #[test]
    fn autoload_required_lookup_aborts_only_the_subshell() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at(
            "fpath=(); (autoload -R absent 2>/dev/null || print caught; print continued); print parent $?",
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "parent 1\n");
        assert_eq!(err, "");
    }

    pub(crate) fn trusted_tempdir() -> tempfile::TempDir {
        let candidates: Vec<Option<PathBuf>> = vec![
            env::var_os("HOME").map(PathBuf::from),
            env::var_os("USERPROFILE").map(PathBuf::from),
            env::current_dir().ok(),
            env::var_os("TMPDIR").map(PathBuf::from),
            env::var_os("TEMP").map(PathBuf::from),
        ];
        for base in candidates.into_iter().flatten() {
            if let Ok(tmp) = tempfile::tempdir_in(base)
                && trusted_ancestors(tmp.path())
            {
                return tmp;
            }
        }
        tempfile::tempdir().expect("tempdir")
    }

    #[cfg(windows)]
    fn make_trusted(path: &Path) {
        if let Some(parent) = path.parent()
            && !parent.exists()
        {
            make_trusted(parent);
        }
        if !path.exists() {
            crate::platform::fixture_directory(path, "FR");
        }
    }

    #[cfg(unix)]
    fn make_trusted(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent()
            && !parent.exists()
        {
            make_trusted(parent);
        }
        if !path.exists() {
            fs::create_dir(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[cfg(windows)]
    fn make_untrusted(path: &Path) {
        if let Some(parent) = path.parent()
            && !parent.exists()
        {
            make_trusted(parent);
        }
        // fixture_directory stages a new directory with the given ACL and
        // refuses an existing path (ERROR_ALREADY_EXISTS), so drop the
        // subtree before restaging it as untrusted.
        if path.exists() {
            let _ = fs::remove_dir_all(path);
        }
        crate::platform::fixture_directory(path, "FW");
    }

    #[cfg(unix)]
    fn make_untrusted(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent()
            && !parent.exists()
        {
            make_trusted(parent);
        }
        if !path.exists() {
            fs::create_dir(path).unwrap();
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o777)).unwrap();
    }

    fn make_discoverable_test_tree(root: &Path) -> (PathBuf, PathBuf) {
        let misc = root.join("Functions/Misc");
        make_trusted(&misc);
        fs::write(misc.join("is-at-least"), []).unwrap();
        let completion = root.join("Completion");
        make_trusted(&completion);
        fs::write(completion.join("compinit"), []).unwrap();
        (root.join("Test"), completion)
    }

    fn make_packaged_share(share: &Path) -> (PathBuf, PathBuf) {
        make_trusted(share);
        let version = share.join("5.9");
        make_trusted(&version);
        let functions = version.join("functions");
        let misc = functions.join("Misc");
        make_trusted(&misc);
        fs::write(misc.join("is-at-least"), []).unwrap();
        let completion = version.join("Completion");
        make_trusted(&completion);
        fs::write(completion.join("compinit"), []).unwrap();
        (functions, completion)
    }

    #[cfg(windows)]
    #[test]
    fn ancestor_allows_new_siblings_but_protects_existing_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let drive = tmp.path().join("drive");
        crate::platform::fixture_directory_acl(&drive, "(A;;0x4;;;AU)(A;OICIIO;0x1301bf;;;AU)");
        assert!(directory_trust(&drive, true));
        assert!(!trusted_dir(&drive));
        let inherited = drive.join("inherited");
        fs::create_dir(&inherited).unwrap();
        assert!(!directory_trust(&inherited, true));
        for right in ["0x40", "SD", "WD", "WO"] {
            let dir = tmp.path().join(right);
            crate::platform::fixture_directory_acl(&dir, &format!("(A;;{right};;;AU)"));
            assert!(!directory_trust(&dir, true), "{right}");
        }
    }
    #[cfg(windows)]
    #[test]
    fn what_apps_in_a_container_may_do_gives_no_account_a_right() {
        let tmp = tempfile::tempdir().unwrap();
        let mut made = 0;
        let mut folder = |grants: &str| {
            made += 1;
            let dir = tmp.path().join(made.to_string());
            crate::platform::fixture_directory_acl(&dir, grants);
            fs::write(dir.join(MARK), []).unwrap();
            (
                trusted_dir(&dir),
                directory_trust(&dir, true),
                checked_file(&dir.join(MARK)).is_ok(),
            )
        };
        let apps = [
            // A capability as a Store app leaves it on AppData, and one by name.
            "S-1-15-3-3557520199-3666692283-3112367039-3524159787-2791857073-3163583606-3692855932",
            "S-1-15-3-1024-1-2-3-4-5-6-7-8",
            // A package, all packages and all restricted ones.
            "S-1-15-2-1-2-3-4-5-6-7",
            "S-1-15-2-1",
            "S-1-15-2-2",
        ];
        for app in apps {
            let app = format!("(A;;FA;;;{app})(A;OICIIO;GA;;;{app})");
            assert_eq!(folder(&app), (true, true, true), "{app}");
            // Everyone, users, signed-in users and another account beside it,
            // and other numbers that look much like those of apps.
            for other in [
                "WD",
                "BU",
                "AU",
                "S-1-5-21-1-2-3-1001",
                "S-1-15-4-1",
                "S-1-15-2",
                "S-1-5-2-1",
            ] {
                let other = format!("(A;OICI;FA;;;{other})");
                for grants in [format!("{app}{other}"), format!("{other}{app}")] {
                    assert_eq!(folder(&grants), (false, false, false), "{grants}");
                }
            }
        }
    }
    #[cfg(windows)]
    #[test]
    fn a_refused_folder_is_told_with_the_account_that_can_change_it() {
        let tmp = trusted_tempdir();
        let reason = |name: &str, grants: &str| {
            let dir = tmp.path().join(name);
            crate::platform::fixture_directory_acl(&dir, grants);
            fs::write(dir.join(MARK), []).unwrap();
            let below = dir.join("below");
            fs::create_dir(&below).unwrap();
            fs::write(below.join(MARK), []).unwrap();
            (dir.display().to_string(), refusal(&dir), refusal(&below))
        };
        // An account that is gone has no name any more. The app is no reason.
        let gone = "S-1-5-21-1-2-3-1001";
        let (dir, own, _) = reason(
            "gone",
            &format!("(A;;FA;;;S-1-15-2-1)(A;;FR;;;WD)(A;;FW;;;{gone})(A;;FW;;;WD)"),
        );
        assert_eq!(
            own.unwrap().reason(),
            format!("{dir} can be changed by {gone}")
        );
        // The rights of a folder above count for the one below, but not that
        // to add something beside it.
        let (dir, _, below) = reason("above", &format!("(A;;0x4;;;WD)(A;;0x40;;;{gone})"));
        assert_eq!(
            below.unwrap().reason(),
            format!("{dir} can be changed by {gone}")
        );
        // Windows has the name of this one in its own language.
        let (dir, own, _) = reason("users", "(A;;FW;;;BU)");
        let told = own.unwrap().reason();
        let name = told
            .strip_prefix(&format!("{dir} can be changed by "))
            .unwrap();
        assert!(name.contains('\\') && !name.contains("S-1-"), "{told}");
        assert_eq!(reason("fine", "(A;OICI;FR;;;WD)").1, None);
    }
    #[test]
    fn the_library_of_this_version_comes_before_a_higher_one() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share");
        #[cfg(windows)]
        crate::platform::fixture_directory(&share, "FR");
        #[cfg(unix)]
        fs::create_dir(&share).unwrap();
        for version in ["5.9", "5.9.999.3-test", crate::ZSH_VERSION] {
            let library = share.join(version).join("functions");
            fs::create_dir_all(&library).unwrap();
            fs::write(library.join("is-at-least"), []).unwrap();
            assert_eq!(installed(&share), [library]);
        }
    }
    #[test]
    fn installed_split_or_flat_library_with_site_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share/zeta");
        fs::create_dir(share.parent().unwrap()).unwrap();
        assert_eq!(
            packaged_share(&tmp.path().join("bin/zeta")).as_ref(),
            Some(&share)
        );
        #[cfg(windows)]
        crate::platform::fixture_directory(&share, "FR");
        #[cfg(unix)]
        fs::create_dir(&share).unwrap();
        let site = share.join("site-functions");
        let root = share.join("5.9/functions");
        let misc = root.join("Misc");
        std::fs::create_dir_all(&misc).unwrap();
        std::fs::create_dir(&site).unwrap();
        assert!(installed(&share).is_empty());
        std::fs::write(misc.join("is-at-least"), []).unwrap();
        assert_eq!(
            installed(&share),
            [site.clone(), root.clone(), misc.clone()]
        );
        fs::remove_dir(&site).unwrap();
        #[cfg(windows)]
        crate::platform::fixture_directory(&site, "FW");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::create_dir(&site).unwrap();
            fs::set_permissions(&site, fs::Permissions::from_mode(0o777)).unwrap();
        }
        fs::write(site.join("hello"), "print site").unwrap();
        // A writable subtree inside the versioned library is excluded too.
        let nested = misc.join("extra");
        #[cfg(windows)]
        crate::platform::fixture_directory(&nested, "FW");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::create_dir(&nested).unwrap();
            fs::set_permissions(&nested, fs::Permissions::from_mode(0o777)).unwrap();
        }
        fs::create_dir(nested.join("child")).unwrap();
        fs::write(misc.join("hello"), "print trusted").unwrap();
        let dirs = installed(&share);
        assert_eq!(dirs, [root, misc.clone()]);
        let value = join(&dirs);
        let quoted = crate::expansion::quote_bytes(value.as_encoded_bytes());
        let script = format!(
            "FPATH={}; autoload -Uz hello; hello",
            String::from_utf8(quoted).unwrap()
        );
        let (status, out, err) = crate::tests::eval_at(&script, &share);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "trusted\n", "")
        );
        let below = site.join("nested");
        fs::create_dir(&below).unwrap();
        assert!(!trusted_ancestors(&below));
        // An untrusted parent also excludes nested functions from discovery.
        let old = share.join("5.8");
        fs::rename(&site, &old).unwrap();
        fs::create_dir_all(old.join("functions/Misc")).unwrap();
        fs::write(old.join("functions/Misc/is-at-least"), []).unwrap();
        fs::remove_file(misc.join("is-at-least")).unwrap();
        assert!(installed(&share).is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(old.join("hello"), fs::Permissions::from_mode(0o666)).unwrap();
        }
        assert!(checked_file(&old.join("hello")).is_err());
    }

    #[test]
    fn installed_path_finds_packaged_compinit_and_is_at_least() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share/zeta");
        let (functions, completion) = make_packaged_share(&share);
        let paths = installed(&share);
        assert!(paths.iter().any(|p| p == &functions));
        assert!(paths.iter().any(|p| p == &completion));
        assert!(paths.iter().any(|p| p.join("compinit").is_file()));
        let value = installed_path(&share).expect("packaged FPATH");
        assert!(env::split_paths(&value).any(|p| p.join("compinit").is_file()));
        assert!(env::split_paths(&value).any(|p| p.join("is-at-least").is_file()));
    }

    #[test]
    fn installed_path_finds_flat_packaged_completion() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share/zeta");
        make_trusted(&share);
        let functions = share.join("functions");
        make_trusted(&functions);
        fs::write(functions.join("is-at-least"), []).unwrap();
        let completion = share.join("Completion");
        make_trusted(&completion);
        fs::write(completion.join("compinit"), []).unwrap();
        let paths = installed(&share);
        assert!(paths.iter().any(|p| p == &functions));
        assert!(paths.iter().any(|p| p == &completion));
        assert!(paths.iter().any(|p| p.join("compinit").is_file()));
    }

    #[test]
    fn installed_path_excludes_untrusted_completion() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share/zeta");
        let (_functions, completion) = make_packaged_share(&share);
        make_untrusted(&completion);
        fs::write(completion.join("compinit"), []).unwrap();
        let paths = installed(&share);
        assert!(!paths.iter().any(|p| p.join("compinit").is_file()));
        assert!(paths.iter().any(|p| p.join("is-at-least").is_file()));
    }

    #[test]
    fn installed_path_requires_is_at_least() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share/zeta");
        make_trusted(&share);
        let version = share.join("5.9");
        make_trusted(&version);
        let functions = version.join("functions");
        make_trusted(&functions);
        let completion = version.join("Completion");
        make_trusted(&completion);
        fs::write(completion.join("compinit"), []).unwrap();
        assert!(installed_path(&share).is_none());
    }

    #[test]
    fn installed_path_requires_trusted_version() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("share/zeta");
        make_trusted(&share);
        let version = share.join("5.9");
        make_trusted(&version);
        let functions = version.join("functions");
        make_trusted(&functions);
        fs::write(functions.join("is-at-least"), []).unwrap();
        make_untrusted(&version);
        assert!(installed_path(&share).is_none());
    }

    #[test]
    fn discover_packaged_share_includes_compinit_and_is_at_least() {
        let tmp = trusted_tempdir();
        let exe = tmp.path().join("bin/zeta");
        let share = tmp.path().join("share/zeta");
        make_packaged_share(&share);
        let value = discover_with(Some(&exe), None, None, None);
        let paths: Vec<_> = env::split_paths(&value).collect();
        assert!(!paths.is_empty());
        assert!(paths.iter().any(|p| p.join("compinit").is_file()));
        assert!(paths.iter().any(|p| p.join("is-at-least").is_file()));
    }

    #[test]
    fn functions_beside_the_program_and_in_the_source_tree_are_found() {
        let tmp = trusted_tempdir();
        // Deep enough that no search from below reaches this source tree.
        let root = &tmp.path().join("a/b/c");
        make_trusted(root);
        let own = root.join("functions");
        make_trusted(&own);
        fs::write(own.join(MARK), []).unwrap();
        let found = |exe: &str| {
            let (dirs, refused) = search(Some(&root.join(exe)), None, None, None);
            assert_eq!(refused, None, "{exe}");
            // An empty text would be one empty path.
            let dirs = env::split_paths(&dirs).filter(|dir| !dir.as_os_str().is_empty());
            dirs.collect::<Vec<_>>()
        };
        assert_eq!(found("zeta"), std::slice::from_ref(&own));
        // A folder above the program counts only in a source tree of zeta.
        let builds = ["debug/zeta", "debug/deps/t", "x/debug/deps/t"];
        let builds = builds.map(|exe| format!("target/{exe}"));
        for exe in &builds {
            assert!(found(exe).is_empty(), "{exe}");
        }
        fs::create_dir(root.join("zeta-exec")).unwrap();
        fs::write(root.join("zeta-exec/Cargo.toml"), []).unwrap();
        for exe in &builds {
            assert_eq!(found(exe), std::slice::from_ref(&own), "{exe}");
        }
        // Those of an installation come first.
        let share = root.join("share/zeta");
        make_packaged_share(&share);
        assert!(
            found("target/zeta")
                .iter()
                .all(|dir| dir.starts_with(&share))
        );
    }

    /// The reason to refuse a folder of `make_untrusted`. Windows has the name
    /// of Everyone in its own language.
    fn changed() -> String {
        #[cfg(windows)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("open");
            crate::platform::fixture_directory(&dir, "FW");
            let name = crate::platform::changed_by(&dir, false).unwrap();
            format!("can be changed by {name}")
        }
        #[cfg(unix)]
        CHANGED.into()
    }

    #[test]
    fn a_folder_that_others_may_change_is_named_with_the_reason() {
        let tmp = trusted_tempdir();
        let exe = tmp.path().join("bin/zeta");
        let bin = exe.parent().unwrap();
        make_trusted(bin);
        assert_eq!(search(Some(&exe), None, None, None), Default::default());
        let own = bin.join("functions");
        make_untrusted(&own);
        fs::write(own.join(MARK), []).unwrap();
        let (found, refused) = search(Some(&exe), None, None, None);
        let refused = refused.unwrap();
        assert_eq!((found.len(), &refused.folder), (0, &own));
        assert_eq!(refused.reason(), format!("{} {}", own.display(), changed()));
        // A folder above it counts as well, and the reason names that one.
        let inner = own.join("zeta");
        fs::create_dir_all(inner.join("functions")).unwrap();
        #[cfg(unix)]
        for dir in [&inner, &inner.join("functions")] {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(inner.join("functions").join(MARK), []).unwrap();
        let (_, refused) = search(Some(&inner.join("zeta")), None, None, None);
        let refused = refused.unwrap();
        assert_eq!(refused.folder, inner.join("functions"));
        assert!(refused.reason().ends_with(&changed()));
        #[cfg(unix)]
        assert!(refused.reason().starts_with(&format!("{} ", own.display())));
        // The same for the library of an installation.
        let share = tmp.path().join("share/zeta");
        make_packaged_share(&share);
        make_untrusted(&share.join("5.9"));
        let functions = share.join("5.9/functions");
        fs::create_dir_all(&functions).unwrap();
        fs::write(functions.join(MARK), []).unwrap();
        let (_, refused) = search(Some(&exe), None, None, None);
        assert_eq!(refused.unwrap().folder, functions);
    }

    #[test]
    fn a_refused_folder_is_told_once_before_a_prompt() {
        let tmp = trusted_tempdir();
        let root = tmp.path().join("zsh-src");
        let (test, _) = make_discoverable_test_tree(&root);
        let misc = root.join("Functions/Misc");
        make_untrusted(&misc);
        fs::write(misc.join(MARK), []).unwrap();
        let err = tmp.path().join("err");
        let file = Arc::new(File::create(&err).unwrap());
        let fds: crate::Descriptors = [(2, Some(file))].into_iter().collect();
        let mut session =
            crate::Interactive::with_io(tmp.path().into(), fds.clone(), false).unwrap();
        let preset = Arc::new(Preset::of_shell(OsStr::new(""), test.as_os_str()));
        session.shell.variables.preset_fpath(preset.clone());
        session.shell.automatic_fpath = Automatic::Preset(preset);
        // Nothing asked for the functions yet.
        session.cooked_precmd();
        assert_eq!(fs::read_to_string(&err).unwrap(), "");
        session.shell.evaluate(b"x=$#fpath", "zsh", &fds).unwrap();
        for _ in 0..2 {
            session.cooked_precmd();
            assert_eq!(
                fs::read_to_string(&err).unwrap(),
                format!(
                    "zeta: the functions in {0} are not used: {0} {1}\n",
                    misc.display(),
                    changed()
                )
            );
        }
    }

    /// Loading any function searches, to know which files must be trusted. The
    /// functions of a refused folder that the user put into `fpath` are used.
    #[test]
    fn a_shell_whose_fpath_names_a_library_is_told_of_no_refused_folder() {
        let tmp = trusted_tempdir();
        let root = tmp.path().join("zsh-src");
        let (test, _) = make_discoverable_test_tree(&root);
        let misc = root.join("Functions/Misc");
        make_untrusted(&misc);
        fs::write(misc.join(MARK), []).unwrap();
        fs::write(tmp.path().join("mine"), "x=loaded").unwrap();
        for (folder, name) in [("one", MARK), ("other", "compinit")] {
            let folder = tmp.path().join(folder);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join(name), []).unwrap();
        }
        for (script, told) in [
            // The current folder is not in an empty `fpath`.
            ("cd other; autoload $OLDPWD/mine; autoload() { : }", true),
            ("fpath=(. one $fpath)", true),
            ("fpath=(. $fpath)", true),
            ("fpath+=(.)", true),
            ("fpath=(. zsh-src $fpath)", true),
            ("fpath=(. $PWD/zsh-src/Functions/Misc $fpath)", false),
            ("fpath=(. zsh-src/Completion/../Functions/Misc)", false),
            ("fpath=(. other $fpath)", false),
        ] {
            assert_told(tmp.path(), OsStr::new(""), &test, script, told);
        }
    }

    #[test]
    fn folders_that_the_search_found_do_not_hide_a_refused_one() {
        let tmp = trusted_tempdir();
        let (test, _) = make_discoverable_test_tree(&tmp.path().join("zsh-src"));
        fs::write(tmp.path().join("mine"), "x=loaded").unwrap();
        // A zsh in PATH, whose functions others may change.
        let bin = tmp.path().join("old/bin");
        make_trusted(&bin);
        fs::write(bin.join(format!("zsh{}", env::consts::EXE_SUFFIX)), []).unwrap();
        let share = tmp.path().join("old/share/zsh");
        make_trusted(&share);
        let functions = share.join("functions");
        make_untrusted(&functions);
        fs::write(functions.join(MARK), []).unwrap();
        assert_told(tmp.path(), bin.as_os_str(), &test, "fpath=(. $fpath)", true);
    }

    /// Whether the first prompt after `script` tells of a refused folder.
    fn assert_told(folder: &Path, path: &OsStr, test: &Path, script: &str, told: bool) {
        let err = crate::tests::tempfile().unwrap();
        let fds: crate::Descriptors = [(2, Some(Arc::new(err)))].into_iter().collect();
        let mut session = crate::Interactive::with_io(folder.into(), fds.clone(), false).unwrap();
        let preset = Arc::new(Preset::of_shell(path, test.as_os_str()));
        session.shell.variables.preset_fpath(preset.clone());
        session.shell.automatic_fpath = Automatic::Preset(preset.clone());
        let script = format!("{script}; autoload -Uz mine; mine; [[ $x = loaded ]]");
        let status = session.shell.evaluate(script.as_bytes(), "zsh", &fds);
        assert_eq!(status.unwrap(), 0, "{script}");
        assert!(preset.searched(), "{script}");
        session.cooked_precmd();
        let mut file = crate::platform::file(&fds, 2).unwrap();
        io::Seek::rewind(&mut file).unwrap();
        let shown = io::read_to_string(file).unwrap();
        assert_eq!(shown.contains("are not used"), told, "{script}: {shown}");
    }

    #[test]
    fn discover_packaged_share_excludes_untrusted_share() {
        let tmp = trusted_tempdir();
        let exe = tmp.path().join("bin/zeta");
        let share = tmp.path().join("share/zeta");
        make_packaged_share(&share);
        make_untrusted(&share);
        assert_eq!(discover_with(Some(&exe), None, None, None), OsString::new());
    }

    #[test]
    fn discover_packaged_share_excludes_untrusted_version() {
        let tmp = trusted_tempdir();
        let exe = tmp.path().join("bin/zeta");
        let share = tmp.path().join("share/zeta");
        make_packaged_share(&share);
        make_untrusted(&share.join("5.9"));
        assert_eq!(discover_with(Some(&exe), None, None, None), OsString::new());
    }

    #[test]
    fn discover_test_tree_includes_compinit_and_is_at_least() {
        let tmp = trusted_tempdir();
        let root = tmp.path().join("zsh-src");
        let (test, _completion) = make_discoverable_test_tree(&root);
        let paths: Vec<_> =
            env::split_paths(&discover_with(None, None, Some(test.as_os_str()), None)).collect();
        assert!(!paths.is_empty());
        assert!(paths.iter().any(|p| p.join("compinit").is_file()));
        assert!(paths.iter().any(|p| p.join("is-at-least").is_file()));
    }

    #[test]
    fn discover_test_tree_excludes_untrusted_completion() {
        let tmp = trusted_tempdir();
        let root = tmp.path().join("zsh-src");
        let (test, completion) = make_discoverable_test_tree(&root);
        make_untrusted(&completion);
        fs::write(completion.join("compinit"), []).unwrap();
        let paths: Vec<_> =
            env::split_paths(&discover_with(None, None, Some(test.as_os_str()), None)).collect();
        assert!(!paths.iter().any(|p| p.join("compinit").is_file()));
        assert!(paths.iter().any(|p| p.join("is-at-least").is_file()));
    }

    #[test]
    fn discover_test_tree_requires_trusted_misc() {
        let tmp = trusted_tempdir();
        let root = tmp.path().join("zsh-src");
        let (test, _completion) = make_discoverable_test_tree(&root);
        make_untrusted(&root.join("Functions/Misc"));
        assert_eq!(
            discover_with(None, None, Some(test.as_os_str()), None),
            OsString::new()
        );
    }

    #[test]
    fn explicit_empty_fpath_override_stops_discovery() {
        let tmp = trusted_tempdir();
        let root = tmp.path().join("zsh-src");
        let (test, _completion) = make_discoverable_test_tree(&root);
        let baseline = discover_with(None, None, Some(test.as_os_str()), None);
        assert!(!baseline.is_empty());
        assert_eq!(
            discover_with(None, None, Some(test.as_os_str()), Some(OsStr::new("")),),
            OsString::new()
        );
        assert_eq!(
            discover_with(None, None, Some(test.as_os_str()), Some(OsStr::new("set")),),
            baseline
        );
    }

    #[test]
    fn empty_discovery_paths_join_to_empty() {
        assert_eq!(join(&[]), OsString::new());
    }

    #[test]
    fn open_non_automatic_reads_plain_file() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("function");
        fs::write(&file, b"print ok").unwrap();
        let automatic = HashSet::new().into();
        assert!(open(&file, &automatic).is_ok());
    }

    #[test]
    fn open_automatic_requires_trusted_ancestors() {
        let tmp = trusted_tempdir();
        let dir = tmp.path().join("fpath");
        make_trusted(&dir);
        let file = dir.join("compinit");
        fs::write(&file, b"print ok").unwrap();
        let automatic = HashSet::from([dir.clone()]).into();
        assert!(open(&file, &automatic).is_ok());
        make_untrusted(&dir);
        assert!(open(&file, &automatic).is_err());
    }

    #[test]
    fn join_deduplicates_first_wins_and_skips_missing() {
        let tmp = trusted_tempdir();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        make_trusted(&a);
        make_trusted(&b);
        let missing = tmp.path().join("gone");
        let value = join(&[a.clone(), missing, b.clone(), a.clone()]);
        let paths: Vec<_> = env::split_paths(&value).collect();
        assert_eq!(paths, vec![a, b]);
    }

    #[test]
    fn children_keeps_dotted_names_and_skips_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("sub.dir")).unwrap();
        fs::create_dir(root.join(".hidden")).unwrap();
        fs::write(root.join("plain.file"), b"").unwrap();
        let names: Vec<OsString> = children(root)
            .into_iter()
            .map(|p| p.file_name().unwrap().to_os_string())
            .collect();
        assert_eq!(names, vec![OsString::from("sub.dir")]);
    }

    #[test]
    fn open_reads_function_file_with_dot_in_name() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("my.func");
        fs::write(&file, b"print ok").unwrap();
        let automatic = HashSet::new().into();
        assert!(open(&file, &automatic).is_ok());
    }

    /// A shell whose preset `FPATH` is a library in `root`, and the same shell
    /// with the directories found at its start.
    fn preset_shells(root: &Path) -> (crate::Runtime, crate::Runtime, Arc<Preset>) {
        let (test, _) = make_discoverable_test_tree(&root.join("zsh-src"));
        let mut environment = crate::platform::Environment::inherited();
        for name in ["FPATH", "fpath", "ZETA_FPATH"] {
            environment.remove(name);
        }
        environment.set("ZETA_NO_CACHE", "1".as_ref());
        let mut late = crate::runtime_from_environment("zsh", root.into(), &[], environment);
        let own = late.variables.fpath().expect("a preset FPATH");
        assert!(!own.searched(), "the start searched");
        let preset = Arc::new(Preset::of_shell(OsStr::new(""), test.as_os_str()));
        late.variables.preset_fpath(preset.clone());
        late.automatic_fpath = Automatic::Preset(preset.clone());

        let mut early = late.clone();
        let value = discover_with(None, None, Some(test.as_os_str()), None);
        assert!(!value.is_empty());
        early.automatic_fpath = env::split_paths(&value).collect::<HashSet<_>>().into();
        let data = Data::Scalar(value.into_encoded_bytes());
        early.variables.insert(
            "FPATH".into(),
            Parameter {
                data,
                ..Default::default()
            },
        );
        (late, early, preset)
    }

    #[test]
    fn only_a_question_for_the_function_directories_searches_for_them() {
        let tmp = trusted_tempdir();
        let (late, _, _) = preset_shells(tmp.path());
        for (script, searches) in [
            (
                "x=1; (print $x); y=$(print z); f() { local a=$x; }; f",
                false,
            ),
            (
                "typeset -A t=(a b); for k in ${(k)t}; do export $k=1; done",
                false,
            ),
            (
                // Without -r, `\x86` in the PATH of Windows is a byte.
                r"unset x; PATH='\x86'$PATH; print -r -- ${x-none} $PATH ${+nothing}; path+=(/none)",
                false,
            ),
            (
                "print 'print -n sourced' >part; source ./part; eval :",
                false,
            ),
            ("print ${+fpath}", true),
            ("print $FPATH", true),
            ("typeset -p >/dev/null", true),
            ("autoload -Uz is-at-least; is-at-least 1", true),
        ] {
            let mut shell = late.clone();
            let preset = Arc::new(Preset::of_shell(OsStr::new(""), OsStr::new("")));
            shell.variables.preset_fpath(preset.clone());
            shell.automatic_fpath = Automatic::Preset(preset.clone());
            let _ = crate::tests::eval_in(script, shell);
            assert_eq!(preset.searched(), searches, "{script}");
        }
    }

    #[test]
    fn directories_found_late_give_the_answers_of_those_found_at_the_start() {
        let tmp = trusted_tempdir();
        let (late, early, _) = preset_shells(tmp.path());
        let origin = late.variables.fpath().unwrap().origin();
        for script in [
            "print ${+fpath} ${+FPATH} $#fpath ${(t)fpath} ${(t)FPATH}",
            "print -rl -- $fpath $FPATH ${fpath[1]} ${fpath[-1]:t}",
            "print -rl -- ${(k)parameters[(I)(FPATH|fpath)]} $parameters[FPATH]",
            "typeset -p FPATH fpath",
            "typeset -p | grep -i fpath; set | grep -i fpath; typeset | grep -i fpath",
            "print -r -- ${(F)${(@f)$(typeset -p)}:#*(SECONDS|RANDOM|EPOCH|TTYIDLE|_=|PPID)*}",
            "typeset -m 'F*'; typeset +m 'f*'; export -p | wc -l",
            "export FPATH; export -p FPATH; typeset -p FPATH; print ${(t)fpath}",
            "f() { local fpath=(one two); print $FPATH; }; f; print -r -- $FPATH",
            "f() { local FPATH; print -r -- $FPATH; }; f; print -r -- $fpath",
            "f() { local -h fpath=3; print $fpath; }; f; print -r -- $fpath",
            "fpath=(a b); print $FPATH; typeset -p FPATH; print ${(t)FPATH}",
            "fpath+=(more); print -rl -- $fpath",
            "fpath=(first $fpath); print -r -- $FPATH; typeset -U fpath; fpath+=(first); print $#fpath",
            "FPATH=x:y; print $fpath; unset FPATH; print ${+FPATH} ${+fpath}",
            "unset fpath; print ${+FPATH} ${+fpath} $(typeset -p FPATH 2>&1); fpath=(z); print $FPATH",
            "unset FPATH; set | grep -i fpath; (print ${+fpath}); fpath=z; typeset -p fpath",
            "(fpath=(sub); print $fpath); print -r -- $fpath; print -r -- $(print $#fpath)",
            "FPATH=here print -r -- $FPATH; f() { print $fpath; }; fpath=(t) f; print -r -- $fpath",
            "readonly FPATH; FPATH=x; print -r -- $FPATH",
            "typeset -T FPATH other; print $? $other",
            "typeset -n ref=FPATH; print -r -- $ref; ref=new; print $fpath",
            "autoload -Uz is-at-least; is-at-least 1; print $?; print -r -- ${functions_source[is-at-least]}",
            "autoload +X is-at-least && whence -v is-at-least",
            "print ${${(M)fpath:#*Misc}:h:t}; [[ -v FPATH ]] && print set; (( $+fpath )) && print too",
            "emulate sh -c 'print \"$FPATH\"'; setopt ksharrays; print ${fpath[0]}",
        ] {
            let preset = Arc::new(Preset::of_shell(&origin[0], &origin[1]));
            let mut shell = late.clone();
            shell.variables.preset_fpath(preset.clone());
            shell.automatic_fpath = Automatic::Preset(preset);
            let answer = |shell| {
                let (status, out, err) = crate::tests::eval_in(script, shell);
                (status.last, out, err)
            };
            assert_eq!(answer(shell), answer(early.clone()), "{script}");
        }
    }

    #[test]
    fn a_directory_found_late_must_stay_trusted_too() {
        let tmp = trusted_tempdir();
        let (late, _, preset) = preset_shells(tmp.path());
        let script = "autoload +X is-at-least && print loaded";
        let loads = || crate::tests::eval_in(script, late.clone()).1 == "loaded\n";
        assert!(loads() && preset.searched());
        let misc = tmp.path().join("zsh-src/Functions/Misc");
        make_untrusted(&misc);
        fs::write(misc.join("is-at-least"), []).unwrap();
        assert!(!loads());
    }

    #[test]
    fn a_preset_fpath_changes_like_any_parameter() {
        let tmp = trusted_tempdir();
        let (late, early, _) = preset_shells(tmp.path());
        let names = |shell: &crate::Runtime| {
            shell
                .variables
                .keys()
                .filter(|name| *name == "FPATH")
                .count()
        };
        let known = |shell: &crate::Runtime| {
            shell
                .variables
                .known()
                .filter(|(name, _)| *name == "FPATH")
                .count()
        };
        assert_eq!(
            (known(&late), late.variables.contains_key("FPATH")),
            (0, true)
        );
        assert!(!late.variables.fpath().unwrap().searched());
        let mut gone = late.clone();
        gone.variables.remove("FPATH");
        assert!(gone.variables.get("FPATH").is_none() && names(&gone) == 0);
        let mut changed = late.clone();
        changed.variables.get_mut("FPATH").unwrap().exported = true;
        assert_eq!(names(&changed), 1);
        assert!(!late.variables.get("FPATH").unwrap().exported);
        let mut replaced = late.clone();
        let old = replaced
            .variables
            .replace("FPATH".into(), Parameter::default());
        assert!(old.as_ref() == early.variables.get("FPATH"));
        assert_eq!((names(&replaced), names(&late), known(&late)), (1, 1, 1));
        // The table keeps it when it grows.
        let mut many = late.clone();
        for i in 0..2000 {
            many.variables.insert(format!("n{i}"), Parameter::default());
        }
        assert!(many.variables.get("FPATH") == early.variables.get("FPATH"));
        #[cfg(any(windows, target_os = "linux"))]
        for (new, old, expected) in [
            (&late, &gone, 1),
            (&gone, &late, 0),
            (&changed, &late, 1),
            (&late, &changed, 1),
            (&late, &many, 0),
            (&late, &early, 0),
            (&early, &late, 0),
        ] {
            let mut seen = 0;
            new.variables
                .changes(&old.variables, |name, _| {
                    seen += usize::from(name == "FPATH");
                    Ok(())
                })
                .unwrap();
            assert_eq!(seen, expected);
        }
    }
}
