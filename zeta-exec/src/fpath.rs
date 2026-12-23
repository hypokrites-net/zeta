// Locate the installed zsh library, or the uninstalled Functions and Completion trees.
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub(super) fn discovered() -> &'static OsString {
    static DISCOVERED: OnceLock<OsString> = OnceLock::new();
    DISCOVERED.get_or_init(discover)
}

fn trusted(owner: u32, mode: u32) -> bool {
    (owner == 0 || owner == super::platform::identity("EUID")) && mode & 0o022 == 0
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
    fs::symlink_metadata(path).is_ok_and(|meta| {
        if !meta.is_dir() || linked(&meta) {
            return false;
        }
        #[cfg(windows)]
        if ancestor {
            return super::platform::ancestor_access(path)
                .is_ok_and(|(owner, _, mode)| trusted(owner, mode));
        }
        #[cfg(unix)]
        let _ = ancestor;
        super::platform::file_access(path, &meta, false)
            .is_ok_and(|(owner, _, mode)| trusted(owner, mode))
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
pub(super) fn open(
    path: &Path,
    automatic: &std::collections::HashSet<PathBuf>,
) -> io::Result<File> {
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
        if paths
            .iter()
            .any(|p| checked_file(&p.join("is-at-least")).is_ok())
        {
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

fn discover() -> OsString {
    let exe = env::current_exe().ok();
    let path = env::var_os("PATH");
    let test_dir = env::var_os("ZETA_ZSH_TEST_DIR");
    let fpath = env::var_os("FPATH");
    discover_with(
        exe.as_deref(),
        path.as_deref(),
        test_dir.as_deref(),
        fpath.as_deref(),
    )
}

fn discover_with(
    exe: Option<&Path>,
    path: Option<&OsStr>,
    test_dir: Option<&OsStr>,
    fpath: Option<&OsStr>,
) -> OsString {
    if fpath.is_some_and(|value| value.is_empty()) {
        return OsString::new();
    }
    if let Some(exe) = exe
        && let Some(share) = packaged_share(exe)
        && trusted_ancestors(&share)
        && let Some(discovered) = installed_path(&share)
    {
        return discovered;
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
                && trusted_ancestors(&share)
                && let Some(discovered) = installed_path(&share)
            {
                return discovered;
            }
        }
    }

    if let Some(test) = test_dir
        && let Some(root) = Path::new(test).parent()
        && trusted_ancestors(&root.join("Functions/Misc"))
        && checked_file(&root.join("Functions/Misc/is-at-least")).is_ok()
    {
        let mut paths = vec![];
        for child in children(&root.join("Functions")) {
            tree(&child, &mut paths);
        }
        tree(&root.join("Completion"), &mut paths);
        return join(&paths);
    }
    OsString::new()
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
mod tests {
    use super::*;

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

    fn trusted_tempdir() -> tempfile::TempDir {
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
        let automatic = std::collections::HashSet::new();
        assert!(open(&file, &automatic).is_ok());
    }

    #[test]
    fn open_automatic_requires_trusted_ancestors() {
        let tmp = trusted_tempdir();
        let dir = tmp.path().join("fpath");
        make_trusted(&dir);
        let file = dir.join("compinit");
        fs::write(&file, b"print ok").unwrap();
        let automatic = [dir.clone()]
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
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
        let automatic = std::collections::HashSet::new();
        assert!(open(&file, &automatic).is_ok());
    }
}
