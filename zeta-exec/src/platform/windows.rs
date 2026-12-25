use super::*;
mod exec_mark;
mod permissions;
pub(crate) use exec_mark::{marked, mirror_external_chmod};
pub(crate) use permissions::{chmod, masked_open, mkdir, system_files};
mod limits;
pub(crate) use limits::validate_limit;
mod unix_tools;
#[cfg(test)]
pub(crate) use permissions::{
    administrator, fixture_directory, fixture_directory_acl, mode_tests::assert_windows_mode,
};
pub(crate) use permissions::{
    ancestor_access, changed_by, check_access, check_handle_access, file_access, file_rights,
    handle_access, handle_owned, id_name, identity, identity_name, owned, user_groups,
};
pub(crate) use permissions::{
    check_history_replacement, create_private_history, private_history, same_history_file,
};
pub(crate) use permissions::{
    create_cache_dir, create_cache_file, private_acl, private_cache_directory,
};
use std::{
    io::{Read, Write},
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    },
    ptr,
};
pub(crate) use unix_tools::{path_with_tools, tools_of_git};
use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_HANDLE_EOF, ERROR_INSUFFICIENT_BUFFER,
        ERROR_INVALID_HANDLE, ERROR_MORE_DATA, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_CHAR,
        FILE_TYPE_PIPE, FileDispositionInfo, FileStreamInfo, GetFileInformationByHandleEx,
        GetFileType, SetFileInformationByHandle,
    },
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject},
        SystemInformation::GetSystemDirectoryW,
        Threading::*,
    },
};

fn wide(s: &OsStr) -> io::Result<Vec<u16>> {
    let mut buf: Vec<_> = s.encode_wide().collect();
    if buf.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    buf.push(0);
    Ok(buf)
}

// The CRT stores argc-independent descriptor metadata in STARTUPINFO.lpReserved2:
// int count, count flag bytes, then count (potentially unaligned) intptr_t handles.
const OPEN: u8 = 1;
const PIPE: u8 = 8;
const DEVICE: u8 = 64;

mod standard;
pub(crate) use standard::mirror;
pub use standard::own_descriptors;

pub(super) fn inherited() -> io::Result<Descriptors> {
    let mut table = Descriptors::new();
    let mut originals = Vec::new();
    let mut info = STARTUPINFOW::default();
    // SAFETY: GetStartupInfoW supplies a startup block with process lifetime.
    unsafe {
        GetStartupInfoW(&mut info);
    }
    if !info.lpReserved2.is_null() && info.cbReserved2 >= 4 {
        let block =
            unsafe { std::slice::from_raw_parts(info.lpReserved2, info.cbReserved2 as usize) };
        let n = u32::from_ne_bytes(block[..4].try_into().unwrap()) as usize;
        if n <= (block.len() - 4) / (1 + size_of::<HANDLE>()) {
            for fd in 3..n {
                if block[4 + fd] & OPEN == 0 {
                    continue;
                }
                let start = 4 + n + fd * size_of::<HANDLE>();
                let handle = usize::from_ne_bytes(
                    block[start..start + size_of::<HANDLE>()]
                        .try_into()
                        .unwrap(),
                ) as HANDLE;
                if let Some(file) = copy_inherited(handle)? {
                    table.insert(fd as i32, Some(file));
                    originals.push(handle);
                }
            }
        }
    }
    for (fd, id) in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .enumerate()
    {
        table.insert(fd as i32, copy_inherited(unsafe { GetStdHandle(id) })?);
    }
    standard::release(originals);
    Ok(table)
}
fn copy_inherited(handle: HANDLE) -> io::Result<Option<Arc<File>>> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Ok(None);
    }
    // SAFETY: the startup handle belongs to this process. Only the duplicate is owned.
    match unsafe { BorrowedHandle::borrow_raw(handle) }.try_clone_to_owned() {
        Ok(handle) => Ok(Some(Arc::new(handle.into()))),
        // A launcher can name a handle that it closed or did not let the
        // shell inherit. That descriptor is closed, as after `<&-`.
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_HANDLE as i32) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn pipe() -> io::Result<(File, File)> {
    let (r, w) = io::pipe()?;
    Ok((
        File::from(OwnedHandle::from(r)),
        File::from(OwnedHandle::from(w)),
    ))
}

pub(super) fn is_disk_file(file: &File) -> bool {
    use windows_sys::Win32::Storage::FileSystem::FILE_TYPE_DISK;
    // SAFETY: the borrowed File keeps the handle valid during the query.
    unsafe { GetFileType(file.as_raw_handle()) == FILE_TYPE_DISK }
}

pub(crate) fn receive_fd(raw: usize) -> io::Result<File> {
    use windows_sys::Win32::Foundation::DUPLICATE_CLOSE_SOURCE;
    let mut dest = ptr::null_mut();
    let process = unsafe { GetCurrentProcess() };
    if unsafe {
        DuplicateHandle(
            process,
            raw as HANDLE,
            process,
            &mut dest,
            0,
            0,
            DUPLICATE_CLOSE_SOURCE | DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(dest) }))
}

struct ChangeHandle(usize);
impl Drop for ChangeHandle {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Storage::FileSystem::FindCloseChangeNotification(self.0 as HANDLE);
        }
    }
}
pub(crate) struct DirectoryWatch {
    entries: ChangeHandle,
    path: PathBuf,
    volume: PathBuf,
}

fn local_notification_volume(drive_type: u32, filesystem: &[u16]) -> bool {
    drive_type == 3
        && ["NTFS", "ReFS"]
            .iter()
            .any(|name| filesystem.iter().copied().eq(name.encode_utf16()))
}
impl ChangeHandle {
    fn new(path: &Path, filter: u32) -> Option<Self> {
        use windows_sys::Win32::Storage::FileSystem::FindFirstChangeNotificationW;
        let name = wide(path.as_os_str()).ok()?;
        let handle = unsafe { FindFirstChangeNotificationW(name.as_ptr(), 0, filter) };
        (handle != INVALID_HANDLE_VALUE).then(|| Self(handle as usize))
    }
    fn changed(&self) -> bool {
        unsafe {
            WaitForSingleObject(self.0 as HANDLE, 0) != windows_sys::Win32::Foundation::WAIT_TIMEOUT
        }
    }
}
impl DirectoryWatch {
    fn root_volume(path: &Path) -> Option<PathBuf> {
        use windows_sys::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
        // Even a delete-shared notification on bin prevents renaming its parent.
        // Resolve SUBST drives as well. Watch the actual volume by GUID so a
        // remapped drive letter cannot pin a directory or certify the wrong root.
        if path.parent().is_some()
            || !path.is_absolute()
            || !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        {
            return None;
        }
        let resolved = path.canonicalize().ok()?;
        if resolved.parent().is_some() {
            return None;
        }
        let root = wide(resolved.as_os_str()).ok()?;
        let mut volume = [0u16; 64];
        if unsafe {
            GetVolumeNameForVolumeMountPointW(
                root.as_ptr(),
                volume.as_mut_ptr(),
                volume.len() as u32,
            )
        } == 0
        {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(
            &volume[..volume.iter().position(|&v| v == 0)?],
        )))
    }
    pub(crate) fn listing(path: &Path) -> Option<(Arc<Self>, std::fs::ReadDir)> {
        use windows_sys::Win32::Storage::FileSystem::*;
        let volume = Self::root_volume(path)?;
        let root = wide(volume.as_os_str()).ok()?;
        let mut name = [0u16; 64];
        if unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        } == 0
            || !local_notification_volume(
                unsafe { GetDriveTypeW(root.as_ptr()) },
                &name[..name.iter().position(|&v| v == 0)?],
            )
        {
            return None;
        }
        let entries = ChangeHandle::new(
            &volume,
            FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_ATTRIBUTES,
        )?;
        let listing = volume.read_dir().ok()?;
        Some((
            Arc::new(Self {
                entries,
                path: path.into(),
                volume,
            }),
            listing,
        ))
    }
    pub(crate) fn changed(&self) -> bool {
        self.entries.changed() || Self::root_volume(&self.path).as_ref() != Some(&self.volume)
    }
}

#[cfg(test)]
thread_local! { pub(crate) static STAMP_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
/// The last-write time of a PATH directory on a local NTFS or ReFS volume,
/// where creating, deleting or renaming an entry updates it. One attribute
/// query, without opening the directory or holding a notification on it.
/// `Err` when the path or a parent directory does not exist; `Ok(None)` when
/// it exists but has no usable stamp.
pub(crate) fn directory_stamp(path: &Path) -> Result<Option<u64>, ()> {
    key_span!(Stamp);
    #[cfg(test)]
    STAMP_QUERIES.set(STAMP_QUERIES.get() + 1);
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesExW,
        GetFileExInfoStandard, WIN32_FILE_ATTRIBUTE_DATA,
    };
    let Ok(name) = wide(path.as_os_str()) else {
        return Ok(None);
    };
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: the nul-terminated name and the result outlive this call.
    if unsafe {
        GetFileAttributesExW(
            name.as_ptr(),
            GetFileExInfoStandard,
            std::ptr::from_mut(&mut data).cast(),
        )
    } == 0
    {
        return match io::Error::last_os_error().raw_os_error().map(|n| n as u32) {
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Err(()),
            _ => Ok(None),
        };
    }
    if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Ok(None);
    }
    let time = data.ftLastWriteTime;
    Ok(Some(
        u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime),
    ))
}

/// Whether `path` is on a local NTFS or ReFS volume (see `directory_stamp`).
pub(crate) fn stamped_volume(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
    };
    let Ok(name) = wide(path.as_os_str()) else {
        return false;
    };
    let mut root = [0u16; 261];
    let mut filesystem = [0u16; 64];
    // SAFETY: every buffer outlives the calls and its length is passed.
    unsafe {
        GetVolumePathNameW(name.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
            && GetVolumeInformationW(
                root.as_ptr(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                filesystem.as_mut_ptr(),
                filesystem.len() as u32,
            ) != 0
            && filesystem.iter().position(|&v| v == 0).is_some_and(|end| {
                local_notification_volume(GetDriveTypeW(root.as_ptr()), &filesystem[..end])
            })
    }
}

pub(super) fn probe_directory(dir: &Path, name: &OsStr, env: &Environment) -> Option<PathBuf> {
    find_in_directory(dir, name, env, bare_command(name, env))
}

// How many name.* matches a bare-command probe reads before it falls back
// to probing each PATHEXT suffix.
const SUFFIX_LISTING: usize = 4096;

// For a listed match of name.*: Some(Some(ext)) for name.ext, Some(None) for
// the bare name, None when the long name does not start with name (a match
// through the short name).
fn suffix_of<'a>(name: &OsStr, found: &'a OsStr) -> Option<Option<&'a str>> {
    let (name, found) = (name.to_str()?, found.to_str()?);
    if found.len() < name.len() || !found.is_char_boundary(name.len()) {
        return None;
    }
    let (head, rest) = found.split_at(name.len());
    if !head.eq_ignore_ascii_case(name) {
        return None;
    }
    if rest.is_empty() {
        return Some(None);
    }
    rest.strip_prefix('.').map(Some)
}

pub(super) fn candidates(path: PathBuf, environment: &Environment) -> Vec<PathBuf> {
    let mut paths = vec![path.clone()];
    if path.extension().is_none() {
        for ext in environment.path_extensions() {
            let mut name = path.clone().into_os_string();
            if !ext.starts_with('.') {
                name.push(".");
            }
            name.push(ext);
            paths.push(name.into());
        }
    }
    paths
}

pub(crate) fn posix_program(name: &OsStr) -> Option<&'static str> {
    match name.as_encoded_bytes() {
        b"/bin/sh" | b"/usr/bin/sh" => Some("sh"),
        b"/bin/bash" | b"/usr/bin/bash" => Some("bash"),
        b"/usr/bin/env" => Some("env"),
        _ => None,
    }
}

// Carry the interpreter name through a script launch, whose command name
// may itself be a bare word. It is the interpreter that was not found.
#[derive(Debug)]
pub(crate) struct MissingInterpreter(pub String);

impl std::fmt::Display for MissingInterpreter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no such file or directory: {}", self.0)
    }
}

impl std::error::Error for MissingInterpreter {}

// As for a script without a shebang, try the shell's PATH first, then
// the native executable on the host's PATH even after PATH was changed.
// /bin/sh and the like are found here too, and nowhere else: a folder `bin`
// at the root of the current drive or share belongs to whoever made it.
pub(super) fn posix_command(program: &str, cwd: &Path, env: &Environment) -> Option<PathBuf> {
    find_executable(OsStr::new(program), cwd, env).or_else(|| {
        let mut host = env.clone();
        host.use_default_path = true;
        find_executable(OsStr::new(&format!("{program}.exe")), cwd, &host)
    })
}

// For a bare command, a single directory query can rule out every PATHEXT
// suffix. A possible match still goes through the ordinary ranked lookup.
pub(crate) fn find_executable(name: &OsStr, cwd: &Path, env: &Environment) -> Option<PathBuf> {
    if let Some(program) = posix_program(name) {
        return posix_command(program, cwd, env)
            .filter(|path| path.is_file() && executable(path, env));
    }
    let bare = bare_command(name, env);
    command_directories(name, cwd, env)
        .iter()
        .find_map(|dir| find_in_directory(dir, name, env, bare))
}
fn bare_command(name: &OsStr, env: &Environment) -> bool {
    Path::new(name).extension().is_none()
        && !name.is_empty()
        && name
            .as_encoded_bytes()
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(b))
        && env
            .get("PATHEXT")
            .is_none_or(|v| !v.as_encoded_bytes().iter().any(|b| b"/\\:".contains(b)))
}
fn find_in_directory(dir: &Path, name: &OsStr, env: &Environment, bare: bool) -> Option<PathBuf> {
    key_span!(ProbeDirectory);
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND},
        Storage::FileSystem::{
            FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
            WIN32_FIND_DATAW,
        },
    };
    let path = dir.join(name);
    if bare {
        let mut query = path.as_os_str().to_owned();
        query.push(".*");
        if let Ok(query) = wide(&query) {
            let mut entry = WIN32_FIND_DATAW::default();
            // SAFETY: the nul-terminated query and result outlive this call.
            let handle = unsafe {
                FindFirstFileExW(
                    query.as_ptr(),
                    FindExInfoBasic,
                    std::ptr::from_mut(&mut entry).cast(),
                    FindExSearchNameMatch,
                    std::ptr::null(),
                    0,
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                // The listing names every match, so a directory crowded with
                // name.* files that carry no PATHEXT suffix needs no per-suffix
                // probe. Anything unclear (a short-name match, a long listing)
                // still goes through the probes below.
                let mut runnable = false;
                let mut clear = true;
                let mut listed = false;
                for _ in 0..SUFFIX_LISTING {
                    let found = OsString::from_wide(
                        &entry.cFileName[..entry
                            .cFileName
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.cFileName.len())],
                    );
                    match suffix_of(name, &found) {
                        Some(Some(ext)) => {
                            if env
                                .path_extensions()
                                .any(|e| ext.eq_ignore_ascii_case(e.trim_start_matches('.')))
                            {
                                runnable = true;
                                break;
                            }
                        }
                        Some(None) => {
                            if exec_mark::marked(&path) {
                                runnable = true;
                                break;
                            }
                        }
                        None => {
                            clear = false;
                            break;
                        }
                    }
                    // SAFETY: the handle is open and the result outlives this call.
                    if unsafe { FindNextFileW(handle, &mut entry) } == 0 {
                        listed = io::Error::last_os_error().raw_os_error()
                            == Some(windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES as i32);
                        break;
                    }
                }
                let exhausted = !runnable && clear && listed;
                // SAFETY: the handle came from FindFirstFileExW above.
                unsafe { FindClose(handle) };
                if exhausted {
                    return None;
                }
            } else if matches!(
                io::Error::last_os_error().raw_os_error().map(|n| n as u32),
                Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
            ) {
                return None;
            }
        }
    }
    // In particular, a directory may deny enumeration and still permit
    // access by filename. Probe the allowed suffixes individually in order.
    candidates(path, env).into_iter().find(|candidate| {
        let Some(extension) = candidate.extension().and_then(OsStr::to_str) else {
            return candidate.is_file() && exec_mark::marked(candidate);
        };
        if !env
            .path_extensions()
            .any(|ext| extension.eq_ignore_ascii_case(ext.trim_start_matches('.')))
        {
            return false;
        }
        #[cfg(test)]
        SUFFIX_PROBES.set(SUFFIX_PROBES.get() + 1);
        candidate.is_file()
    })
}
#[cfg(test)]
thread_local! { static SUFFIX_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[test]
fn crowded_bare_name_matches_without_pathext_skip_suffix_probes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = Environment::default();
    env.set("PATHEXT", OsStr::new(".COM;.EXE;.BAT;.CMD"));
    for n in 0..64 {
        std::fs::write(tmp.path().join(format!("tool.fixture-{n}")), []).unwrap();
    }
    std::fs::write(tmp.path().join("tool"), []).unwrap();
    std::fs::write(tmp.path().join("tool.exe.txt"), []).unwrap();
    let probe = || probe_directory(tmp.path(), OsStr::new("tool"), &env);
    SUFFIX_PROBES.set(0);
    assert_eq!(probe(), None);
    assert_eq!(SUFFIX_PROBES.get(), 0);
    let cmd = tmp.path().join("tool.CMD");
    std::fs::write(&cmd, []).unwrap();
    assert_eq!(probe(), Some(cmd.clone()));
    let exe = tmp.path().join("tool.EXE");
    std::fs::write(&exe, []).unwrap();
    assert_eq!(probe(), Some(exe));
    assert_eq!(
        suffix_of(OsStr::new("tool"), OsStr::new("TOOL.cmd")),
        Some(Some("cmd"))
    );
    assert_eq!(suffix_of(OsStr::new("tool"), OsStr::new("toolx.cmd")), None);
    assert_eq!(
        suffix_of(OsStr::new("tool"), OsStr::new("Tool")),
        Some(None)
    );
}

#[test]
fn indexed_lookup_probes_live_files_in_path_then_suffix_order() {
    let tmp = tempfile::tempdir().unwrap();
    let mut dirs = vec![];
    for i in 0..9 {
        let dir = tmp.path().join(i.to_string());
        std::fs::create_dir(&dir).unwrap();
        dirs.push(dir);
    }
    let mut env = Environment::default();
    env.set("PATHEXT", OsStr::new(".CMD;.EXE"));
    env.set("PATH", &std::env::join_paths(&dirs).unwrap());
    let name = OsStr::new("lookup");
    assert!(find_executable(name, tmp.path(), &env).is_none());
    for (rank, suffix) in [(8, "CMD"), (1, "EXE"), (1, "CMD")] {
        let path = dirs[rank].join(format!("lookup.{suffix}"));
        std::fs::write(&path, []).unwrap();
        assert_eq!(find_executable(name, tmp.path(), &env), Some(path));
    }
}
#[cfg(test)]
#[test]
fn command_lookup_sees_new_files_and_preserves_search_order() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = Environment::default();
    env.set("PATH", tmp.path().as_os_str());
    env.set("PATHEXT", OsStr::new(".CMD;.EXE"));
    let lookup = || find_executable(OsStr::new("tool"), tmp.path(), &env);
    assert_eq!(lookup(), None);
    for suffix in ["EXE", "CMD"] {
        let path = tmp.path().join(format!("tool.{suffix}"));
        std::fs::write(&path, []).unwrap();
        assert_eq!(lookup(), Some(path));
    }
}

// Quote one argv[1..] element, unless it is a plain word that every parser
// reads alike: programs that read their command line themselves may expect
// a bare switch. MSYS also treats unquoted control whitespace as separators
// and unquoted glob characters as patterns. Backslashes double before a
// quote, including the closing delimiter.
fn quote(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./:=,+%".contains(&b);
    if !s.is_empty() && s.bytes().all(plain) {
        return s.to_owned();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in s.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        if c == '"' {
            out.extend(std::iter::repeat_n('\\', slashes + 1));
        }
        out.extend(std::iter::repeat_n('\\', slashes));
        out.push(c);
        slashes = 0;
    }
    out.extend(std::iter::repeat_n('\\', 2 * slashes));
    out.push('"');
    out
}

struct Attributes(Vec<usize>);
impl Attributes {
    fn new(handles: &[HANDLE], pty: Option<&Pty>) -> io::Result<Self> {
        let mut bytes = 0;
        let count = u32::from(!handles.is_empty()) + u32::from(pty.is_some());
        // SAFETY: the first call queries the buffer size. Vec<usize> gives the
        // requested alignment and keeps the backing memory stable through spawn.
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &mut bytes);
            if bytes == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            if InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), count, 0, &mut bytes)
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            let mut attrs = Self(storage);
            if !handles.is_empty()
                && UpdateProcThreadAttribute(
                    attrs.ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr().cast(),
                    size_of_val(handles),
                    ptr::null_mut(),
                    ptr::null(),
                ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            if let Some(pty) = pty
                && UpdateProcThreadAttribute(
                    attrs.ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    pty.console as *const _,
                    size_of::<isize>(),
                    ptr::null_mut(),
                    ptr::null(),
                ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(attrs)
        }
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.ptr());
        }
    }
}

// Batch files have cmd.exe's argument grammar. Follow Rust std's
// sys/args/windows.rs batch escaping (MIT notice in THIRD-PARTY-NOTICES.md).
fn batch_arg(s: &str, force_quotes: bool) -> io::Result<String> {
    if s.contains(['\r', '\n', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid batch argument",
        ));
    }
    let quotes = force_quotes
        || s.is_empty()
        || s.ends_with('\\')
        || s.chars().any(|c| {
            c.is_control()
                || c.is_ascii() && !c.is_ascii_alphanumeric() && !r"#$*+-./:?@\_".contains(c)
        });
    let mut out = String::new();
    if quotes {
        out.push('"');
    }
    let mut slashes = 0;
    for c in s.chars() {
        if c == '"' {
            out.extend(std::iter::repeat_n('\\', slashes));
            out.push('"');
        } else if c == '%' {
            // Insert a zero-length substring of cmd's CD pseudo-variable.
            out.push_str("%%cd:~,");
        }
        out.push(c);
        slashes = if c == '\\' { slashes + 1 } else { 0 };
    }
    if quotes {
        out.extend(std::iter::repeat_n('\\', slashes));
        out.push('"');
    }
    Ok(out)
}

pub(crate) fn system_directory() -> io::Result<PathBuf> {
    let mut system = vec![0u16; 32768];
    // SAFETY: GetSystemDirectoryW writes at most system.len() UTF-16 units.
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if len == 0 || len >= system.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&system[..len])))
}

#[test]
fn argv_zero_is_a_single_valid_windows_field() {
    use std::os::windows::ffi::OsStringExt;
    let path = Path::new("actual.exe");
    let args = [OsStr::new("second word")];
    for bad in [
        OsString::from("a\" b"),
        OsString::from("a\0b"),
        OsString::from_wide(&[0xd800]),
    ] {
        assert_eq!(
            command_line(path, &bad, &args).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    let (exe, line) = command_line(path, OsStr::new("display name"), &args).unwrap();
    assert_eq!(exe, path);
    assert_eq!(line, r#""display name" "second word""#);
}

#[test]
fn native_arguments_are_quoted() {
    crate::zpty::v08zpty::check_native_arguments(|path, args| {
        command_line(Path::new(path), OsStr::new("tool"), args)
            .unwrap()
            .1
    });
}

fn command_line(path: &Path, name: &OsStr, args: &[&OsStr]) -> io::Result<(PathBuf, String)> {
    // Windows drops spaces and dots at the end of a name: "run.bat " starts
    // run.bat too. Decide by the file that CreateProcess finds, or arguments
    // of a batch file would go to cmd.exe without its quoting.
    let resolved = std::path::absolute(path)?;
    let batch = resolved
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"));
    if batch {
        let cmd = system_directory()?.join("cmd.exe");
        let path = resolved.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let path = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
        };
        let mut line = String::from("cmd.exe /d /e:on /v:off /c \"");
        line.push_str(&batch_arg(&path, true)?);
        for arg in args {
            line.push(' ');
            line.push_str(&batch_arg(
                arg.to_str().ok_or(io::ErrorKind::InvalidInput)?,
                false,
            )?);
        }
        line.push('"');
        Ok((cmd, line))
    } else {
        // The first field has its own grammar, with no escape for a quote.
        let name = name
            .to_str()
            .filter(|s| !s.contains(['"', '\0']))
            .ok_or(io::ErrorKind::InvalidInput)?;
        // cmd.exe parses the tail of /c and /k as command text. Quoting a
        // bare command or switch changes its meaning in that grammar.
        let cmd = resolved
            .file_name()
            .is_some_and(|file| file.eq_ignore_ascii_case("cmd.exe"));
        let mut line = if cmd {
            // It looks for switches in its own name too: /cmd.exe is a /c.
            format!("\"{}\"", name.replace('/', "\\"))
        } else {
            format!("\"{name}\"")
        };
        for arg in args {
            line.push(' ');
            let arg = arg.to_string_lossy();
            if cmd && !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
                line.push_str(&arg);
            } else {
                line.push_str(&quote(&arg));
            }
        }
        Ok((path.to_owned(), line))
    }
}

#[test]
fn names_that_windows_shortens_are_still_batch_files_and_cmd() {
    let args = [OsStr::new("a&b")];
    let line = |path: &str| command_line(Path::new(path), OsStr::new("C:/x/tool"), &args).unwrap();
    let (exe, batch) = line(r"C:\x\t.bat");
    assert_eq!(batch, r#"cmd.exe /d /e:on /v:off /c ""C:\x\t.bat" "a&b"""#);
    for path in [
        r"C:\x\t.bat ",
        r"C:\x\t.bat.",
        r"C:\x\t.bat. .",
        "C:/x/t.bat/.",
    ] {
        assert_eq!(line(path), (exe.clone(), batch.clone()), "{path:?}");
    }
    for path in ["C:/x/cmd.exe", r"C:\x\CMD.EXE", r"C:\x\cmd.exe. "] {
        assert_eq!(line(path).1, r#""C:\x\tool" a&b"#, "{path:?}");
    }
    assert_eq!(line("C:/x/other.exe").1, r#""C:/x/tool" "a&b""#);
}

// A launcher can leave handles in the startup block that are not valid.
#[test]
fn an_invalid_inherited_handle_is_a_closed_descriptor() {
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_TIMEOUT},
        System::Threading::CREATE_NO_WINDOW,
    };
    const PROBE: &str = "inherited-probe";
    let file = crate::tests::tempfile().unwrap();
    assert!(copy_inherited(file.as_raw_handle()).unwrap().is_some());
    if std::env::args().any(|arg| arg == PROBE) {
        // This is the child that is started below.
        let closed = inherited().is_ok_and(|fds| {
            (0..3).all(|fd| matches!(fds.get(&fd), Some(None)))
                && !fds.contains_key(&3)
                && matches!(fds.get(&4), Some(Some(_)))
        });
        std::process::exit(if closed { 77 } else { 78 });
    }
    // Descriptors for the C runtime: 3 is open but not valid, 4 is the file.
    let raw = file.as_raw_handle();
    let mut block = 5u32.to_ne_bytes().to_vec();
    block.extend([0, 0, 0, OPEN, OPEN]);
    for handle in [0, 0, 0, 0x7774, raw as usize] {
        block.extend(handle.to_ne_bytes());
    }
    // Let the child inherit the file, and nothing of the tests that run beside.
    let handles = [raw];
    let mut attrs = Attributes::new(&handles, None).unwrap();
    let mut startup = STARTUPINFOEXW {
        lpAttributeList: attrs.ptr(),
        ..Default::default()
    };
    startup.StartupInfo = STARTUPINFOW {
        cb: size_of::<STARTUPINFOEXW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: 0x7770 as HANDLE,
        hStdOutput: 0x7778 as HANDLE,
        hStdError: 0x777c as HANDLE,
        cbReserved2: block.len() as u16,
        lpReserved2: block.as_mut_ptr(),
        ..Default::default()
    };
    let exe = wide(std::env::current_exe().unwrap().as_os_str()).unwrap();
    let (_, name) = concat!(
        module_path!(),
        "::an_invalid_inherited_handle_is_a_closed_descriptor"
    )
    .split_once("::")
    .unwrap();
    // An argument that the test harness accepts marks the child.
    let mut line = wide(OsStr::new(&format!("tests --exact {name} --skip {PROBE}"))).unwrap();
    let mut process = PROCESS_INFORMATION::default();
    let mut code = 0;
    // SAFETY: all buffers are live and NUL-terminated; the returned handles are owned here.
    let ended = unsafe {
        assert_ne!(
            SetHandleInformation(raw, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT),
            0
        );
        assert_ne!(
            CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                ptr::null(),
                ptr::null(),
                &startup.StartupInfo,
                &mut process,
            ),
            0
        );
        let _thread = OwnedHandle::from_raw_handle(process.hThread);
        let handle = OwnedHandle::from_raw_handle(process.hProcess);
        let ended = WaitForSingleObject(handle.as_raw_handle(), 30_000);
        if ended == WAIT_TIMEOUT {
            TerminateProcess(handle.as_raw_handle(), 1);
        }
        GetExitCodeProcess(handle.as_raw_handle(), &mut code);
        ended
    };
    assert_eq!((ended, code), (WAIT_OBJECT_0, 77));
}

// The signal thread cannot borrow the interpreter's job table. Weak
// handles let completed stages release their jobs without a second reaper.
struct Program {
    pid: u32,
    owners: Vec<u32>,
    job: std::sync::Weak<OwnedHandle>,
    protected: bool,
}

static PROGRAMS: std::sync::Mutex<Vec<Program>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn protect_programs(stages: &[JobStage], protected: bool) {
    for p in PROGRAMS.lock().unwrap().iter_mut() {
        if stages.iter().any(|s| s.pid == p.pid) {
            p.protected = protected;
        }
    }
}

/// Windows has no setuid programs, so the shell never holds borrowed rights.
pub(crate) fn privileged() -> bool {
    false
}
pub(crate) fn borrowed_rights() -> bool {
    false
}
pub(crate) fn credentials() -> Option<Arc<dyn crate::privileges::Credentials>> {
    None
}
/// Wait for a launch in progress and start no other while the guard lives.
/// A process is created suspended: an exit before it is resumed would leave it
/// so for ever, and with it the console it is attached to.
pub(crate) fn hold_launches() -> impl Drop {
    PROGRAMS.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn an_exit_waits_for_a_launch_in_progress() {
    let launching = PROGRAMS.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let exit = std::thread::spawn(move || {
        let _guard = hold_launches();
        tx.send(()).unwrap();
    });
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(100))
            .is_err()
    );
    drop(launching);
    rx.recv().unwrap();
    exit.join().unwrap();
}

// Hold the launch lock through process exit so another stage cannot start
// between the last termination and ExitProcess.
pub(crate) fn end_programs(owner: Option<u32>, sig: i32) -> impl Drop {
    let programs = PROGRAMS.lock().unwrap();
    for p in programs.iter() {
        if !p.protected
            && owner.is_none_or(|id| p.owners.contains(&id))
            && let Some(job) = p.job.upgrade()
        {
            // SAFETY: the upgraded handle owns the job for this call.
            unsafe {
                TerminateJobObject(job.as_raw_handle(), (128 + sig) as u32);
            }
        }
    }
    programs
}

// A Windows interpreter path can itself contain spaces. Prefer a complete
// absolute filename before splitting off the optional shebang argument.
fn script_command(
    path: &Path,
    cwd: &Path,
    env: &Environment,
) -> Option<io::Result<(PathBuf, Option<String>)>> {
    if !marked(path) {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(4096)
        .read_to_end(&mut bytes)
        .ok()?;
    let (name, arg) = match script_header(&bytes)? {
        // zsh runs a script without a shebang with /bin/sh whatever PATH says.
        ScriptHeader::Shell => return Some(Ok((posix_command("sh", cwd, env)?, None))),
        ScriptHeader::Interpreter(name, arg) => {
            let line = std::str::from_utf8(bytes[2..].split(|b| *b == b'\n').next()?)
                .ok()?
                .trim();
            let full = Path::new(line);
            if full.is_absolute() && full.is_file() {
                return Some(Ok((full.to_owned(), None)));
            }
            (
                std::str::from_utf8(name).ok()?.trim_end_matches('\r'),
                arg.map(std::str::from_utf8)
                    .transpose()
                    .ok()?
                    .map(|a| a.trim_end_matches('\r').to_owned()),
            )
        }
    };
    let native = OsStr::new(name);
    match find_executable(native, cwd, env) {
        Some(exe) => Some(Ok((exe, arg))),
        None if posix_program(native).is_some() => Some(Err(io::Error::new(
            io::ErrorKind::NotFound,
            MissingInterpreter(name.into()),
        ))),
        None => None,
    }
}

#[test]
fn script_retry_resolves_interpreters_and_preserves_one_argument() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = Environment::default();
    env.set("PATH", tmp.path().as_os_str());
    env.set("PATHEXT", OsStr::new(".EXE"));
    let script = tmp.path().join("run");
    for (exe, arg) in [
        ("my tool.EXE", None),
        ("other.EXE", Some("-a b")),
        ("sh.EXE", None),
    ] {
        let interpreter = tmp.path().join(exe);
        std::fs::write(&interpreter, []).unwrap();
        let source = match arg {
            Some(a) => format!("#!other {a}\r\n"),
            None if exe.contains(' ') => format!("#!{}\n", interpreter.display()),
            None => "echo hello\n".to_owned(),
        };
        std::fs::write(&script, source).unwrap();
        exec_mark::set_mark(&script, false).unwrap();
        assert!(script_command(&script, tmp.path(), &env).is_none());
        exec_mark::set_mark(&script, true).unwrap();
        assert_eq!(
            script_command(&script, tmp.path(), &env)
                .transpose()
                .unwrap(),
            Some((interpreter, arg.map(String::from)))
        );
    }
    std::fs::write(&script, b"MZ\0binary").unwrap();
    assert!(script_command(&script, tmp.path(), &env).is_none());
}

#[test]
fn posix_interpreter_shebang_uses_shell_path_and_preserves_argument() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = Environment::default();
    env.set("PATH", tmp.path().as_os_str());
    env.set("PATHEXT", OsStr::new(".EXE"));
    let script = tmp.path().join("run");
    let interpreter = tmp.path().join("env.EXE");
    std::fs::write(&interpreter, []).unwrap();
    std::fs::write(&script, "#!/usr/bin/env -S bash -e\r\n").unwrap();
    exec_mark::set_mark(&script, true).unwrap();
    assert_eq!(
        script_command(&script, tmp.path(), &env)
            .transpose()
            .unwrap(),
        Some((interpreter, Some("-S bash -e".into())))
    );
    env.set("PATHEXT", OsStr::new(".ZETAMISSING"));
    let err = script_command(&script, tmp.path(), &env)
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert_eq!(err.to_string(), "no such file or directory: /usr/bin/env");
}

/// A name for a folder that stands where a drive does, as `subst` makes one.
#[cfg(test)]
pub(crate) struct TestDrive(Vec<u16>);
#[cfg(test)]
impl TestDrive {
    /// Name `folder` so, and give the root of the new drive.
    pub(crate) fn new(name: &str, folder: &Path) -> (Self, PathBuf) {
        let label = format!("zeta-{name}-{}", std::process::id());
        let drive = Self(wide(OsStr::new(&label)).unwrap());
        let target = wide(folder.as_os_str()).unwrap();
        // SAFETY: both names have their terminators.
        let made = unsafe {
            windows_sys::Win32::Storage::FileSystem::DefineDosDeviceW(
                0,
                drive.0.as_ptr(),
                target.as_ptr(),
            )
        };
        assert_ne!(made, 0);
        (drive, PathBuf::from(format!(r"\\?\{label}\")))
    }
}
#[cfg(test)]
impl Drop for TestDrive {
    fn drop(&mut self) {
        use windows_sys::Win32::Storage::FileSystem::{DDD_REMOVE_DEFINITION, DefineDosDeviceW};
        // SAFETY: the name has its terminator.
        unsafe { DefineDosDeviceW(DDD_REMOVE_DEFINITION, self.0.as_ptr(), ptr::null()) };
    }
}

#[test]
fn posix_interpreters_never_come_from_the_root_of_the_current_drive() {
    let tmp = tempfile::tempdir().unwrap();
    // A share that anyone can write: `/bin/sh` below it is not the shell's.
    let share = tmp.path().join("share");
    let tools = tmp.path().join("tools");
    for dir in [share.join("bin"), share.join("usr/bin"), tools.clone()] {
        std::fs::create_dir_all(&dir).unwrap();
        for exe in ["sh.EXE", "bash.EXE", "env.EXE"] {
            std::fs::write(dir.join(exe), []).unwrap();
        }
    }
    let (_drive, root) = TestDrive::new("tools", &share);
    assert!(root.join(Path::new("/bin").join("sh.EXE")).is_file());
    let mut env = Environment::default();
    env.set("PATH", tools.as_os_str());
    env.set("PATHEXT", OsStr::new(".EXE"));
    for (name, exe) in [
        ("/bin/sh", "sh.EXE"),
        ("/bin/bash", "bash.EXE"),
        ("/usr/bin/env", "env.EXE"),
    ] {
        let found = tools.join(exe);
        for cwd in [&root, &share] {
            let name = OsStr::new(name);
            assert_eq!(find_executable(name, cwd, &env), Some(found.clone()));
            assert_eq!(super::paths(name, cwd, &env), std::slice::from_ref(&found));
        }
    }
}

#[test]
fn script_without_a_shebang_runs_with_sh_whatever_path_says() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = Environment::default();
    env.set("PATHEXT", OsStr::new(".EXE"));
    env.use_default_path = true;
    let host = find_executable(OsStr::new("sh.exe"), tmp.path(), &env);
    env.use_default_path = false;
    env.set("PATH", tmp.path().as_os_str());
    let script = tmp.path().join("run");
    std::fs::write(&script, "echo hello\n").unwrap();
    exec_mark::set_mark(&script, true).unwrap();
    let found = script_command(&script, tmp.path(), &env)
        .transpose()
        .unwrap();
    assert_eq!(found, host.map(|sh| (sh, None)));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn(
    path: &Path,
    name: &OsStr,
    args: &[&OsStr],
    cwd: &Path,
    fds: &Descriptors,
    environment: &Environment,
    search: &Environment,
    launch: Launch<'_>,
) -> io::Result<Child> {
    use windows_sys::Win32::Foundation::ERROR_BAD_EXE_FORMAT;
    match spawn_native(path, name, args, cwd, fds, environment, launch) {
        Err(error) if error.raw_os_error() == Some(ERROR_BAD_EXE_FORMAT as i32) => {
            // exec -c clears the child's environment, not interpreter lookup.
            let (exe, arg) = script_command(path, cwd, search)
                .transpose()?
                .ok_or(error)?;
            let script = path.to_string_lossy().replace('\\', "/");
            let mut argv = Vec::with_capacity(args.len() + 2);
            if let Some(arg) = &arg {
                argv.push(OsStr::new(arg));
            }
            argv.push(OsStr::new(&script));
            argv.extend_from_slice(args);
            spawn_native(&exe, exe.as_os_str(), &argv, cwd, fds, environment, launch)
        }
        result => result,
    }
}

fn spawn_native(
    path: &Path,
    name: &OsStr,
    args: &[&OsStr],
    cwd: &Path,
    fds: &Descriptors,
    environment: &Environment,
    launch: Launch<'_>,
) -> io::Result<Child> {
    // Each direct stage needs its own console group. The pipeline backend
    // broadcasts to those groups since CreateProcess cannot join an existing one.
    let grouped = match launch {
        Launch::Inherited => false,
        Launch::Join(leader) => leader != 0,
        _ => true,
    };
    let pty = if let Launch::Pty(pty) = launch {
        Some(pty)
    } else {
        None
    };
    let (path, line) = command_line(path, name, args)?;
    let path = wide(path.as_os_str())?;
    let cwd = wide(cwd.as_os_str())?;
    let mut line = wide(OsStr::new(&line))?;
    let mut entries: Vec<_> = environment.entries().collect();
    entries.sort_by_cached_key(|s| s.to_string_lossy().to_uppercase());
    let mut env_block = Vec::new();
    for entry in entries {
        env_block.extend(wide(&entry)?);
    }
    if env_block.is_empty() {
        env_block.push(0);
    }
    env_block.push(0);
    let count = fds
        .iter()
        .filter(|(_, f)| f.is_some())
        .map(|(&fd, _)| fd as usize)
        .max()
        .unwrap_or(2)
        .max(2)
        + 1;
    let bytes = 4 + count * (1 + size_of::<HANDLE>());
    let len = u16::try_from(bytes)
        .map_err(|_| io::Error::other("file descriptor exceeds CRT startup block"))?;
    let mut block = vec![0; bytes];
    block[..4].copy_from_slice(&(count as i32).to_ne_bytes());
    let mut owned = Vec::new();
    let mut handles = Vec::new();
    let mut standard = [ptr::null_mut(); 3];
    for (&fd, file) in fds {
        let Some(file) = file else { continue };
        let mut raw = ptr::null_mut();
        // SAFETY: duplicate a live handle into the same process; the owned
        // guard closes it after CreateProcess copies the whitelist.
        unsafe {
            let this = GetCurrentProcess();
            if DuplicateHandle(
                this,
                file.as_handle().as_raw_handle(),
                this,
                &mut raw,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            owned.push(OwnedHandle::from_raw_handle(raw));
        }
        handles.push(raw);
        let fd = fd as usize;
        if fd < 3 {
            standard[fd] = raw;
        }
        block[4 + fd] = OPEN
            | match unsafe { GetFileType(raw) } {
                FILE_TYPE_PIPE => PIPE,
                FILE_TYPE_CHAR => DEVICE,
                _ => 0,
            };
        let at = 4 + count + fd * size_of::<HANDLE>();
        block[at..at + size_of::<HANDLE>()].copy_from_slice(&(raw as usize).to_ne_bytes());
    }
    let mut attrs = if handles.is_empty() && pty.is_none() {
        None
    } else {
        Some(Attributes::new(&handles, pty)?)
    };
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = if pty.is_none() || fds.is_empty() {
        STARTF_USESTDHANDLES
    } else {
        0
    };
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = standard;
    if pty.is_none() || !fds.is_empty() {
        startup.StartupInfo.cbReserved2 = len;
        startup.StartupInfo.lpReserved2 = block.as_mut_ptr();
    }
    startup.lpAttributeList = attrs.as_mut().map_or(ptr::null_mut(), Attributes::ptr);
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: all pointers refer to live NUL-terminated buffers or the
    // initialized startup structures above. Returned handles are newly owned.
    unsafe {
        let limits = limits::settings(environment, pty.is_some())?;
        let job = {
            let raw = CreateJobObjectW(ptr::null(), ptr::null());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            Arc::new(OwnedHandle::from_raw_handle(raw))
        };
        if let Some(info) = limits {
            limits::apply(&job, &info)?;
        }
        // Serialize creation through registration with default signal exit.
        let mut programs = PROGRAMS.lock().unwrap();
        if CreateProcessW(
            path.as_ptr(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            i32::from(!handles.is_empty()),
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | if grouped { CREATE_NEW_PROCESS_GROUP } else { 0 }
                | if environment.lower_priority {
                    BELOW_NORMAL_PRIORITY_CLASS
                } else {
                    0
                }
                | CREATE_SUSPENDED,
            env_block.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let thread = OwnedHandle::from_raw_handle(process.hThread);
        let handle = OwnedHandle::from_raw_handle(process.hProcess);
        let child = Child {
            handle: Arc::new(handle),
            job: Some(job.clone()),
            pid: process.dwProcessId,
            wait_for_pty_job: pty.is_some(),
            ended_by: Default::default(),
        };
        if let Err(error) = check_group_launch(&job, &child, &thread, environment) {
            TerminateProcess(child.handle.as_raw_handle(), 1);
            return Err(error);
        }
        programs.retain(|p| p.job.strong_count() != 0);
        programs.push(Program {
            pid: child.pid,
            owners: environment.signal_owners.clone(),
            job: Arc::downgrade(&job),
            protected: false,
        });
        Ok(child)
    }
}

fn check_group_launch(
    group: &OwnedHandle,
    child: &Child,
    thread: &OwnedHandle,
    env: &Environment,
) -> io::Result<()> {
    if unsafe { AssignProcessToJobObject(group.as_raw_handle(), child.handle.as_raw_handle()) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // Publish the signal target before the producer can print its PID.
    if let Some(slot) = &env.launch_slot {
        let _ = slot.set(child.clone());
    }
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Child {
    handle: Arc<OwnedHandle>,
    job: Option<Arc<OwnedHandle>>,
    pid: u32,
    wait_for_pty_job: bool,
    /// The last ending signal sent: an exit of 128 + it reads as killed by it.
    ended_by: Arc<std::sync::atomic::AtomicI32>,
}
impl Child {
    #[cfg(test)]
    pub(crate) fn test_process() -> Self {
        let handle = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) }
            .try_clone_to_owned()
            .unwrap();
        Self {
            handle: Arc::new(handle),
            job: None,
            pid: std::process::id(),
            wait_for_pty_job: false,
            ended_by: Default::default(),
        }
    }
    pub(crate) fn copy_fd(&self, file: &File) -> io::Result<usize> {
        let mut dest = ptr::null_mut();
        if unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                file.as_raw_handle(),
                self.handle.as_raw_handle(),
                &mut dest,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(dest as usize)
    }
    pub(crate) fn wait_usage(
        &self,
        block: bool,
    ) -> io::Result<Option<(i32, Option<crate::timing::ProcessUsage>)>> {
        let Some(code) = self.event(block)?.and_then(JobState::exit_status) else {
            return Ok(None);
        };
        let handle = self.handle.as_raw_handle();
        let usage = process_times(handle)
            .ok()
            .map(|times| crate::timing::ProcessUsage {
                cpu: times.map(|value| value as f64 / 1e7),
                counters: peak_working_set(handle)
                    .ok()
                    .map(|kib| ('M', kib as i64))
                    .into_iter()
                    .collect(),
            });
        Ok(Some((code, usage)))
    }
}
impl JobBackend for Child {
    fn pid(&self) -> u32 {
        self.pid
    }
    fn signal(&self, sig: i32) -> io::Result<()> {
        // A process registered with liminal-net, such as zeta, runs its trap or default action; others
        // keep the Windows mapping. CONT has no effect on Windows and is not sent.
        let result = if !matches!(sig, 0 | 18)
            && !(sig == 9 && self.wait_for_pty_job)
            && let Some(result) = crate::netsig::send(liminal_net::SignalTarget::Pid(self.pid), sig)
        {
            result
        } else {
            deliver(self, sig)
        };
        if result.is_ok() && sig > 0 && sig != 18 {
            self.ended_by
                .store(sig, std::sync::atomic::Ordering::Relaxed);
        }
        result
    }
    fn event(&self, block: bool) -> io::Result<Option<JobState>> {
        let handle = &self.handle;
        let mut code = 0;
        // SAFETY: the process handle remains owned until the wait completes.
        unsafe {
            let result =
                WaitForSingleObject(handle.as_raw_handle(), if block { INFINITE } else { 0 });
            if result == windows_sys::Win32::Foundation::WAIT_TIMEOUT {
                return Ok(None);
            }
            if result != WAIT_OBJECT_0 || GetExitCodeProcess(handle.as_raw_handle(), &mut code) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        if self.wait_for_pty_job {
            use windows_sys::Win32::System::JobObjects::{
                JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
                QueryInformationJobObject,
            };
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            let job = self.job.as_ref().expect("PTY has its own job");
            if unsafe {
                QueryInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    ptr::from_mut(&mut info).cast(),
                    size_of_val(&info) as u32,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            if info.ActiveProcesses != 0 {
                return Ok(None);
            }
        }
        if let Ok([user, kernel]) = process_times(handle.as_raw_handle()) {
            CHILD_USER.fetch_add(user, std::sync::atomic::Ordering::Relaxed);
            CHILD_KERNEL.fetch_add(kernel, std::sync::atomic::Ordering::Relaxed);
        }
        if let Ok(peak) = peak_working_set(handle.as_raw_handle()) {
            CHILD_PEAK_KIB.fetch_max(peak, std::sync::atomic::Ordering::Relaxed);
        }
        // STATUS_CONTROL_C_EXIT is the Windows console interrupt termination.
        let code = if code == 0xc000013a { 130 } else { code as i32 };
        Ok(Some(ended_by(
            code,
            self.ended_by.load(std::sync::atomic::Ordering::Relaxed),
        )))
    }
}
/// An exit of 128 + N after signal N was sent: killed by N, as the target's
/// default action (or TerminateProcess) reports it.
fn ended_by(code: i32, sent: i32) -> JobState {
    if sent > 0 && code == 128 + sent {
        JobState::Signaled(sent)
    } else {
        JobState::Done(code)
    }
}
#[test]
fn an_exit_of_128_plus_the_sent_signal_reads_as_killed_by_it() {
    assert_eq!(ended_by(143, 15), JobState::Signaled(15));
    assert_eq!(ended_by(143, 0), JobState::Done(143));
    assert_eq!(ended_by(130, 15), JobState::Done(130));
    assert_eq!(ended_by(130, 2), JobState::Signaled(2));
}
pub(crate) fn send_signal(pid: i32, sig: i32) -> io::Result<()> {
    // Virtual pids have no OS fallback, even for KILL or a stale registration.
    let target = match pid {
        p if p > 0 => liminal_net::SignalTarget::Pid(p as u32),
        0 => liminal_net::SignalTarget::Group(crate::netsig::pgid()),
        p => liminal_net::SignalTarget::Group(p.unsigned_abs()),
    };
    if let Some(result) = crate::netsig::send(target, sig) {
        return result;
    }
    if crate::netsig::Subshell::is_virtual(pid) {
        return Err(io::ErrorKind::NotFound.into());
    }
    if pid <= 0 {
        // Windows has no process groups addressed by a negative pid.
        return Err(unsupported_signal());
    }
    deliver(&ProcessId(pid as u32), sig)
}

/// What a signal number can do to a Windows job or process.
///
/// Windows has no signals. The shell keeps the Linux numbering and maps the
/// few signals that have a Windows counterpart; the rest fail the way zsh
/// reports `ENOTSUP`. Nothing on Windows can be stopped, so a job never needs
/// to be continued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignalCapability {
    /// 0: check that the target still exists.
    Probe,
    /// HUP, KILL and TERM: end the job object, or the process when it has
    /// none, with exit status 128 + signal. A program that is neither zeta
    /// registered with liminal-net cannot take HUP, so it ends as on TERM.
    Terminate,
    /// INT and QUIT: CTRL_BREAK_EVENT to the console process group the shell
    /// launched. CTRL_C_EVENT cannot target a group.
    Break,
    /// CONT: a no-op on a live target, since a Windows job never stops.
    Continue,
    /// STOP, TSTP, TTIN, TTOU and everything else.
    Unsupported,
}

pub(crate) fn signal_capability(sig: i32) -> SignalCapability {
    match sig {
        0 => SignalCapability::Probe,
        1 | 9 | 15 => SignalCapability::Terminate,
        2 | 3 => SignalCapability::Break,
        18 => SignalCapability::Continue,
        _ => SignalCapability::Unsupported,
    }
}

/// The operations a Windows signal target offers. Jobs use their process and
/// job object handles; a bare pid opens the process; tests use fakes.
pub(crate) trait SignalTarget {
    /// Confirm the target exists.
    fn probe(&self) -> io::Result<()>;
    /// End the target (and its job object, if any) with this exit code.
    fn terminate(&self, code: u32) -> io::Result<()>;
    /// Send CTRL_BREAK_EVENT to the target's console process group, or
    /// `None` when the target is not a group this shell launched.
    fn console_break(&self) -> Option<io::Result<()>>;
}

pub(crate) fn unsupported_signal() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "operation not supported")
}

pub(crate) fn deliver(target: &impl SignalTarget, sig: i32) -> io::Result<()> {
    match signal_capability(sig) {
        SignalCapability::Probe | SignalCapability::Continue => target.probe(),
        SignalCapability::Terminate => target.terminate(128 + sig as u32),
        SignalCapability::Break => target
            .console_break()
            .unwrap_or_else(|| Err(unsupported_signal())),
        SignalCapability::Unsupported => Err(unsupported_signal()),
    }
}

/// zsh's `kill TARGET failed: %e` for a signal Windows cannot deliver. Other
/// failures keep their own text.
pub(crate) fn signal_failure(target: &str, error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::Unsupported {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("kill {target} failed: {error}"),
        )
    } else {
        error
    }
}

fn ok_or_last_error(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn probe_process(pid: u32) -> io::Result<()> {
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    drop(unsafe { OwnedHandle::from_raw_handle(raw) });
    Ok(())
}

/// Whether no process has this pid any more. One that may not be opened runs.
pub(crate) fn process_ended(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::ERROR_INVALID_PARAMETER, System::Threading::PROCESS_SYNCHRONIZE,
    };
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        return io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32);
    }
    // SAFETY: the handle was just opened. It outlives the wait.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

/// A process named only by its pid, as `kill PID` gives it.
struct ProcessId(u32);
impl SignalTarget for ProcessId {
    fn probe(&self) -> io::Result<()> {
        probe_process(self.0)
    }
    fn terminate(&self, code: u32) -> io::Result<()> {
        let raw = unsafe { OpenProcess(PROCESS_TERMINATE, 0, self.0) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        ok_or_last_error(unsafe { TerminateProcess(handle.as_raw_handle(), code) })
    }
    fn console_break(&self) -> Option<io::Result<()>> {
        // An arbitrary pid is not known to lead a console process group.
        None
    }
}

impl SignalTarget for Child {
    fn probe(&self) -> io::Result<()> {
        probe_process(self.pid)
    }
    fn terminate(&self, code: u32) -> io::Result<()> {
        if let Some(group) = &self.job {
            ok_or_last_error(unsafe { TerminateJobObject(group.as_raw_handle(), code) })
        } else {
            ok_or_last_error(unsafe { TerminateProcess(self.handle.as_raw_handle(), code) })
        }
    }
    fn console_break(&self) -> Option<io::Result<()>> {
        use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
        Some(ok_or_last_error(unsafe {
            GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.pid)
        }))
    }
}

#[cfg(test)]
mod signal_tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Probe,
        Terminate(u32),
        Break,
    }

    /// A job handle that records requests and signals nothing.
    struct FakeJob {
        calls: RefCell<Vec<Call>>,
        alive: bool,
        console_group: bool,
        refuse_terminate: bool,
    }
    impl FakeJob {
        fn new(alive: bool, console_group: bool) -> Self {
            Self {
                calls: RefCell::new(vec![]),
                alive,
                console_group,
                refuse_terminate: false,
            }
        }
        fn calls(&self) -> Vec<Call> {
            self.calls.take()
        }
    }
    fn gone() -> io::Error {
        io::Error::new(io::ErrorKind::NotFound, "no such process")
    }
    impl SignalTarget for FakeJob {
        fn probe(&self) -> io::Result<()> {
            self.calls.borrow_mut().push(Call::Probe);
            if self.alive { Ok(()) } else { Err(gone()) }
        }
        fn terminate(&self, code: u32) -> io::Result<()> {
            self.calls.borrow_mut().push(Call::Terminate(code));
            if self.refuse_terminate {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "access is denied",
                ))
            } else if self.alive {
                Ok(())
            } else {
                Err(gone())
            }
        }
        fn console_break(&self) -> Option<io::Result<()>> {
            if !self.console_group {
                return None;
            }
            self.calls.borrow_mut().push(Call::Break);
            Some(if self.alive { Ok(()) } else { Err(gone()) })
        }
    }

    #[test]
    fn capability_table_names_each_supported_signal() {
        let supported: Vec<_> = (-2..70)
            .filter(|&sig| signal_capability(sig) != SignalCapability::Unsupported)
            .map(|sig| (sig, signal_capability(sig)))
            .collect();
        assert_eq!(
            supported,
            [
                (0, SignalCapability::Probe),
                (1, SignalCapability::Terminate),
                (2, SignalCapability::Break),
                (3, SignalCapability::Break),
                (9, SignalCapability::Terminate),
                (15, SignalCapability::Terminate),
                (18, SignalCapability::Continue),
            ]
        );
    }

    #[test]
    fn stops_fail_like_zsh_without_touching_the_job() {
        for (name, target) in [
            ("TSTP", "%1"),
            ("STOP", "%2"),
            ("TTIN", "4242"),
            ("TTOU", "%+"),
        ] {
            let sig = crate::signals::NAMES
                .iter()
                .position(|n| *n == name)
                .unwrap() as i32;
            for (alive, group) in [(true, true), (false, false)] {
                let job = FakeJob::new(alive, group);
                let error = deliver(&job, sig).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::Unsupported, "SIG{name}");
                assert_eq!(
                    signal_failure(target, error).to_string(),
                    format!("kill {target} failed: operation not supported")
                );
                assert_eq!(job.calls(), [], "SIG{name} reached the job");
            }
        }
        for sig in [10, 12, 17, 28, 31, 64] {
            let job = FakeJob::new(true, true);
            assert_eq!(
                deliver(&job, sig).unwrap_err().kind(),
                io::ErrorKind::Unsupported,
                "signal {sig}"
            );
            assert_eq!(job.calls(), []);
        }
    }

    #[test]
    fn term_and_kill_end_the_job_with_shell_exit_status() {
        for (sig, code) in [(15, 143), (9, 137), (1, 129)] {
            let job = FakeJob::new(true, false);
            deliver(&job, sig).unwrap();
            assert_eq!(job.calls(), [Call::Terminate(code)]);

            let finished = FakeJob::new(false, true);
            assert_eq!(
                deliver(&finished, sig).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
            assert_eq!(finished.calls(), [Call::Terminate(code)]);
        }
        let guarded = FakeJob {
            refuse_terminate: true,
            ..FakeJob::new(true, true)
        };
        let error = deliver(&guarded, 15).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        // Only an unsupported signal takes zsh's `kill ... failed` wording.
        assert_eq!(signal_failure("%3", error).to_string(), "access is denied");
    }

    #[test]
    fn interrupt_needs_a_console_group_and_continue_only_probes() {
        for sig in [2, 3] {
            let group = FakeJob::new(true, true);
            deliver(&group, sig).unwrap();
            assert_eq!(group.calls(), [Call::Break]);

            let lone = FakeJob::new(true, false);
            assert_eq!(
                deliver(&lone, sig).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
            assert_eq!(lone.calls(), []);
        }
        for sig in [0, 18] {
            let live = FakeJob::new(true, true);
            deliver(&live, sig).unwrap();
            assert_eq!(live.calls(), [Call::Probe]);
            let finished = FakeJob::new(false, true);
            assert_eq!(
                deliver(&finished, sig).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
            assert_eq!(finished.calls(), [Call::Probe]);
        }
    }

    #[test]
    fn negative_pids_are_refused_before_any_process_is_opened() {
        for pid in [0, -1, -4242] {
            for sig in [0, 9, 15, 18] {
                let error = send_signal(pid, sig).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::Unsupported);
                assert_eq!(error.to_string(), "operation not supported");
            }
        }
    }
}

/// The zone that is set in Windows at a time: seconds east of UTC and its name.
pub(crate) fn system_offset(stamp: i64) -> Option<(i64, String)> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{
            FileTimeToSystemTime, GetTimeZoneInformation, SystemTimeToFileTime,
            SystemTimeToTzSpecificLocalTimeEx, TIME_ZONE_INFORMATION,
        },
    };
    // Tenths of a microsecond since 1601.
    let ticks = u64::try_from(stamp.checked_add(11_644_473_600)?.checked_mul(10_000_000)?).ok()?;
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let mut shown = FILETIME::default();
    let mut zone = TIME_ZONE_INFORMATION::default();
    // SAFETY: all pointers are to local values. A null zone is the present one.
    unsafe {
        if FileTimeToSystemTime(&time, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
            || SystemTimeToFileTime(&local, &mut shown) == 0
        {
            return None;
        }
        GetTimeZoneInformation(&mut zone);
    }
    let shown = u64::from(shown.dwHighDateTime) << 32 | u64::from(shown.dwLowDateTime);
    let east = (i64::try_from(shown).ok()? - i64::try_from(ticks).ok()?) / 10_000_000;
    let standard = east == -60 * i64::from(zone.Bias + zone.StandardBias);
    let name = if standard {
        &zone.StandardName
    } else {
        &zone.DaylightName
    };
    let end = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    Some((east, String::from_utf16_lossy(&name[..end])))
}

pub(crate) struct Foreground;
#[derive(Clone, Copy)]
pub(crate) struct TerminalModes(u32, u32);
use std::sync::atomic::AtomicU64;
static CHILD_USER: AtomicU64 = AtomicU64::new(0);
static CHILD_KERNEL: AtomicU64 = AtomicU64::new(0);
static CHILD_PEAK_KIB: AtomicU64 = AtomicU64::new(0);
fn peak_working_set(handle: HANDLE) -> io::Result<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: handle belongs to our process or a child we own. counters is writable for size bytes.
    if unsafe { K32GetProcessMemoryInfo(handle, &mut counters, size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((counters.PeakWorkingSetSize / 1024) as u64)
}
pub(crate) fn resource_counters() -> io::Result<[BTreeMap<char, i64>; 2]> {
    let own = peak_working_set(unsafe { GetCurrentProcess() })?;
    Ok([
        own,
        CHILD_PEAK_KIB.load(std::sync::atomic::Ordering::Relaxed),
    ]
    .map(|peak| BTreeMap::from([('M', peak as i64)])))
}

fn process_times(handle: HANDLE) -> io::Result<[u64; 2]> {
    use windows_sys::Win32::Foundation::FILETIME;
    let [mut create, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    if unsafe { GetProcessTimes(handle, &mut create, &mut end, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok([user, kernel].map(|v| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime)))
}
pub(crate) fn cpu_times() -> io::Result<[f64; 4]> {
    let [user, kernel] = process_times(unsafe { GetCurrentProcess() })?;
    Ok([
        user,
        kernel,
        CHILD_USER.load(std::sync::atomic::Ordering::Relaxed),
        CHILD_KERNEL.load(std::sync::atomic::Ordering::Relaxed),
    ]
    .map(|v| v as f64 / 1e7))
}
pub(crate) struct Pty {
    console: isize,
    echo: bool,
    pub stop_reader: Arc<File>,
    pub stop_writer: Option<File>,
}
pub(crate) fn cooked_input(file: &File) -> Option<u32> {
    use windows_sys::Win32::System::Console::{ENABLE_LINE_INPUT, GetConsoleMode};
    let mut mode = 0;
    // SAFETY: the file owns the handle and mode is writable.
    unsafe { GetConsoleMode(file.as_raw_handle(), &mut mode) != 0 && mode & ENABLE_LINE_INPUT != 0 }
        .then_some(mode)
}

/// The input mode of the console when it last gave whole lines.
static LINE_MODE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Programs can leave the console giving single keys. Those of Git for Windows
/// do, when several of them end at once. Whoever reads a line then waits for an
/// end that never comes. So bring the last mode back that gave lines.
pub(crate) fn mend_line_input() {
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::System::Console::{ENABLE_LINE_INPUT, GetConsoleMode, SetConsoleMode};
    let mut mode = 0;
    // SAFETY: the calls fail cleanly when the handle is no console.
    unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE);
        if GetConsoleMode(input, &mut mode) == 0 {
            return;
        }
        if mode & ENABLE_LINE_INPUT != 0 {
            LINE_MODE.store(mode, Relaxed);
        } else if LINE_MODE.load(Relaxed) != 0 {
            SetConsoleMode(input, LINE_MODE.load(Relaxed));
        }
    }
}

/// The console of this process, whatever its descriptors are. A console
/// without a window, as a service or a build has, belongs to no user.
pub(crate) fn terminal_input() -> Option<File> {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    // SAFETY: the call takes no arguments.
    if unsafe { GetConsoleWindow() }.is_null() {
        return None;
    }
    let console = File::options().read(true).write(true).open("CONIN$");
    console.ok()
}

/// Writes a question on the screen of the console that `input` reads from.
/// False where `input` is no console: a terminal made of pipes shows only
/// what the descriptors get.
pub(crate) fn ask_on_terminal(input: &File, question: &[u8]) -> bool {
    use windows_sys::Win32::System::Console::GetConsoleMode;
    let mut mode = 0;
    // SAFETY: the file owns the handle and mode is writable.
    if unsafe { GetConsoleMode(input.as_raw_handle(), &mut mode) } == 0 {
        return false;
    }
    let screen = File::options().write(true).open("CONOUT$");
    screen.is_ok_and(|mut screen| screen.write_all(question).is_ok())
}

/// A console that gives keys at once or does not show them, until dropped.
pub(crate) struct KeyInput(File, u32);

impl KeyInput {
    /// None where `file` is no console.
    pub(crate) fn start(file: &File, silent: bool, keys: bool) -> Option<Self> {
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, GetConsoleMode, SetConsoleMode,
        };
        let mut mode = 0;
        // SAFETY: the file owns the handle and mode is writable.
        if unsafe { GetConsoleMode(file.as_raw_handle(), &mut mode) } == 0 {
            return None;
        }
        let input = Self(file.try_clone().ok()?, mode);
        // The console echoes only whole lines.
        if keys {
            mode &= !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT);
        } else if silent {
            mode &= !ENABLE_ECHO_INPUT;
        }
        // SAFETY: the file owns the handle.
        unsafe { SetConsoleMode(file.as_raw_handle(), mode) };
        Some(input)
    }
}

impl Drop for KeyInput {
    fn drop(&mut self) {
        // SAFETY: the file owns the handle and the mode was read from it.
        unsafe {
            windows_sys::Win32::System::Console::SetConsoleMode(self.0.as_raw_handle(), self.1)
        };
    }
}

pub(crate) fn console_key(file: &File) -> io::Result<Option<(u16, u16, u16, u32)>> {
    use windows_sys::Win32::{
        Foundation::WAIT_TIMEOUT,
        System::Console::{INPUT_RECORD, KEY_EVENT, ReadConsoleInputW},
    };
    let handle = file.as_raw_handle();
    // Wait in short intervals so the caller can handle the worker's stop signal.
    // SAFETY: file owns a console input handle.
    match unsafe { WaitForSingleObject(handle, 25) } {
        WAIT_TIMEOUT => return Ok(None),
        WAIT_OBJECT_0 => {}
        _ => return Err(io::Error::last_os_error()),
    }
    let mut record = INPUT_RECORD::default();
    let mut count = 0;
    // SAFETY: both output pointers refer to writable storage.
    if unsafe { ReadConsoleInputW(handle, &mut record, 1, &mut count) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if count == 0 || u32::from(record.EventType) != KEY_EVENT {
        return Ok(None);
    }
    // SAFETY: only key records have been accepted.
    let key = unsafe { record.Event.KeyEvent };
    let unit = unsafe { key.uChar.UnicodeChar };
    // Alt+numpad text arrives on the Alt release.
    Ok(
        (key.bKeyDown != 0 || key.wVirtualKeyCode == 0x12 && unit != 0).then_some((
            key.wVirtualKeyCode,
            unit,
            key.wRepeatCount.max(1),
            key.dwControlKeyState,
        )),
    )
}

pub(crate) fn pty_stdio(fds: &mut Descriptors, echo: bool) -> io::Result<()> {
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, GetConsoleMode, SetConsoleMode,
    };
    let input = File::options().read(true).write(true).open("CONIN$")?;
    let output = Arc::new(File::options().read(true).write(true).open("CONOUT$")?);
    use windows_sys::Win32::System::Console::{COORD, SetConsoleCursorPosition};
    // Start the initial screen paint before a silent read. Otherwise
    // ConPTY can merge the first redraw into its clear-screen frame.
    // SAFETY: output owns the freshly opened console screen buffer.
    if unsafe { SetConsoleCursorPosition(output.as_raw_handle(), COORD::default()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut mode = 0;
    unsafe {
        if GetConsoleMode(input.as_raw_handle(), &mut mode) == 0
            || SetConsoleMode(
                input.as_raw_handle(),
                if echo {
                    mode | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT
                } else {
                    mode & !ENABLE_ECHO_INPUT
                },
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    fds.insert(0, Some(Arc::new(input)));
    fds.insert(1, Some(output.clone()));
    fds.insert(2, Some(output));
    // The line editor, for `vared`, uses the handles of the process.
    for fd in 0..3 {
        mirror(fd, fds[&fd].as_deref());
    }
    Ok(())
}
impl Pty {
    pub(crate) const COLUMNS: usize = 80;
    pub(crate) const ROWS: usize = 24;

    pub(crate) fn echo(&self) -> bool {
        self.echo
    }
    pub(crate) fn open(echo: bool) -> io::Result<(Self, File, File)> {
        Self::open_sized(echo, Self::COLUMNS as u16, Self::ROWS as u16)
    }
    pub(super) fn open_sized(echo: bool, cols: u16, rows: u16) -> io::Result<(Self, File, File)> {
        use windows_sys::Win32::System::Console::{COORD, CreatePseudoConsole};
        let (input, write) = pipe()?;
        let (read, output) = pipe()?;
        let (stop_reader, stop_writer) = pipe()?;
        let mut console = 0;
        let result = unsafe {
            CreatePseudoConsole(
                COORD {
                    X: cols as i16,
                    Y: rows as i16,
                },
                input.as_raw_handle(),
                output.as_raw_handle(),
                0,
                &mut console,
            )
        };
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result & 0xffff));
        }
        Ok((
            Self {
                console,
                echo,
                stop_reader: Arc::new(stop_reader),
                stop_writer: Some(stop_writer),
            },
            read,
            write,
        ))
    }
}
impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Console::ClosePseudoConsole(self.console);
        }
    }
}
/// A process can inherit that it ignores ^C, say from a program that started
/// it as a process group. An interactive shell and its commands never do.
pub(crate) fn heed_interrupts() -> io::Result<()> {
    // SAFETY: without a handler the call only clears that flag.
    if unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[derive(Default)]
pub(crate) struct SignalHandlers(u32);
static CONSOLE_SIGNALS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The thread that runs the shell, once it watches HUP.
static SHELL_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CONSOLE_CLOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether the console was closed, or the user signs out or shuts down.
pub(crate) fn console_closed() -> bool {
    CONSOLE_CLOSED.load(std::sync::atomic::Ordering::Relaxed)
}
/// The system ends the process when this thread returns, or after some
/// seconds. Until then the shell ends itself, as at `exit`, and this thread
/// with it. A read that blocks the shell sees no signal, so it is cancelled.
fn close_console() -> ! {
    use std::{sync::atomic::Ordering::Relaxed, thread::sleep, time::Duration};
    use windows_sys::Win32::System::{IO::CancelSynchronousIo, Threading::THREAD_TERMINATE};
    CONSOLE_CLOSED.store(true, Relaxed);
    crate::signals::queue(1);
    // SAFETY: the call takes no pointers; a null result is not used below.
    let shell = unsafe { OpenThread(THREAD_TERMINATE, 0, SHELL_THREAD.load(Relaxed)) };
    loop {
        // The prompt and the loops that wait for a job look every few
        // milliseconds. Once HUP is taken, a read or write is the shell's own.
        sleep(Duration::from_millis(200));
        if !shell.is_null() && crate::signals::hangup_pending() {
            // SAFETY: the handle stays open until the process ends.
            unsafe { CancelSynchronousIo(shell) };
        }
    }
}
unsafe extern "system" fn record(event: u32) -> i32 {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    };
    let sig = match event {
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => 1,
        CTRL_C_EVENT => 2,
        CTRL_BREAK_EVENT => 3,
        _ => return 0,
    };
    let handlers = CONSOLE_SIGNALS.load(std::sync::atomic::Ordering::Relaxed);
    if handlers & (1 << sig) == 0 {
        return 0;
    }
    if sig == 1 {
        close_console();
    }
    if handlers & (1 << (16 + sig)) == 0 {
        crate::signals::queue(sig);
    }
    1
}
impl SignalHandlers {
    pub(crate) fn ignore(&mut self, sig: i32) -> io::Result<()> {
        self.set(sig, true)
    }
    pub(crate) fn unwatch(&mut self, sig: i32) {
        crate::netsig::dispose(sig, false, false);
        if !matches!(sig, 1..=3) || self.0 & (1 << sig) == 0 {
            return;
        }
        self.0 &= !((1 << sig) | (1 << (16 + sig)));
        CONSOLE_SIGNALS.store(self.0, std::sync::atomic::Ordering::Relaxed);
        if self.0 == 0 {
            Self::release();
        }
    }
    fn release() {
        // The system holds a lock while the handler runs, so with a closed
        // console the call would wait until the system ends the process.
        if !console_closed() {
            // SAFETY: the handler is a function of this program.
            unsafe {
                windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(record), 0);
            }
        }
    }
    pub(crate) fn watch(&mut self, sig: i32) -> io::Result<()> {
        self.set(sig, false)
    }
    fn set(&mut self, sig: i32, ignore: bool) -> io::Result<()> {
        crate::netsig::dispose(sig, true, ignore);
        if !matches!(sig, 1..=3) {
            return Ok(());
        }
        if sig == 1 {
            // SAFETY: the call takes no arguments.
            let thread = unsafe { GetCurrentThreadId() };
            SHELL_THREAD.store(thread, std::sync::atomic::Ordering::Relaxed);
        }
        if self.0 == 0
            && unsafe {
                windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(record), 1)
            } == 0
        {
            return Err(io::Error::last_os_error());
        }
        self.0 |= 1 << sig;
        if ignore {
            self.0 |= 1 << (16 + sig);
        } else {
            self.0 &= !(1 << (16 + sig));
        }
        CONSOLE_SIGNALS.store(self.0, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
}
#[cfg(test)]
#[test]
fn resetting_other_signals_preserves_ignored_console_events() {
    let mask = (1 << 2) | (1 << 3) | (1 << 18) | (1 << 19);
    // This local mask has no registered process-wide handler.
    let mut handlers = std::mem::ManuallyDrop::new(SignalHandlers(mask));
    for sig in 1..32 {
        if !matches!(sig, 2 | 3) {
            handlers.unwatch(sig);
            assert_eq!(handlers.0, mask);
        }
    }
}
impl Drop for SignalHandlers {
    fn drop(&mut self) {
        if self.0 != 0 {
            Self::release();
            CONSOLE_SIGNALS.store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }
}
pub(crate) fn set_title(title: &str) -> io::Result<()> {
    let value = wide(OsStr::new(title))?;
    if unsafe { windows_sys::Win32::System::Console::SetConsoleTitleW(value.as_ptr()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
impl Foreground {
    pub(crate) fn modes(&self) -> io::Result<TerminalModes> {
        Ok(current_terminal_modes().unwrap_or(TerminalModes(0, 0)))
    }
    pub(crate) fn restore(&self, _: &TerminalModes) -> io::Result<()> {
        Ok(())
    }
    pub(crate) fn take(_: u32) -> io::Result<Option<Self>> {
        Ok(None)
    }
    pub(crate) fn adopt(&mut self) {}
}

pub(crate) fn current_terminal_modes() -> Option<TerminalModes> {
    use windows_sys::Win32::System::Console::GetConsoleMode;
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if input.is_null()
        || input == INVALID_HANDLE_VALUE
        || output.is_null()
        || output == INVALID_HANDLE_VALUE
    {
        return None;
    }
    let (mut in_mode, mut out_mode) = (0u32, 0u32);
    // SAFETY: GetConsoleMode only queries the handles and fails cleanly when not a console.
    if unsafe { GetConsoleMode(input, &mut in_mode) } == 0
        || unsafe { GetConsoleMode(output, &mut out_mode) } == 0
    {
        return None;
    }
    Some(TerminalModes(in_mode, out_mode))
}

pub(crate) fn restore_terminal_modes(modes: &TerminalModes) -> io::Result<()> {
    use windows_sys::Win32::System::Console::SetConsoleMode;
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if input.is_null()
        || input == INVALID_HANDLE_VALUE
        || output.is_null()
        || output == INVALID_HANDLE_VALUE
    {
        return Ok(());
    }
    // SAFETY: restoring previously captured console mode bitmasks.
    let in_ok = unsafe { SetConsoleMode(input, modes.0) } != 0;
    let out_ok = unsafe { SetConsoleMode(output, modes.1) } != 0;
    if in_ok && out_ok {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// For console input, whether text arrives within `timeout`: `None` when the
/// handle is not a console. A console handle is signalled for any input
/// record, and the key-up of the Enter that ended the last line stays queued
/// after a cooked read, so only a key press with a character counts as data;
/// records before it that carry no text are consumed.
fn console_text_event(
    handle: HANDLE,
    timeout: std::time::Duration,
) -> io::Result<Option<Option<ReadEvent>>> {
    use windows_sys::Win32::{
        Foundation::WAIT_FAILED,
        System::Console::{
            GetConsoleMode, INPUT_RECORD, KEY_EVENT, PeekConsoleInputW, ReadConsoleInputW,
        },
    };
    let mut mode = 0;
    // SAFETY: GetConsoleMode only queries the handle and fails when it is not a console.
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        return Ok(None);
    }
    let start = std::time::Instant::now();
    let mut records: Vec<INPUT_RECORD> = Vec::with_capacity(64);
    loop {
        let mut count = 0;
        // SAFETY: the buffer has room for `capacity` records; count reports how many were written.
        if unsafe {
            PeekConsoleInputW(
                handle,
                records.as_mut_ptr(),
                records.capacity() as u32,
                &mut count,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: PeekConsoleInputW initialised `count` records.
        unsafe { records.set_len(count as usize) };
        let text = records.iter().any(|r| {
            r.EventType as u32 == KEY_EVENT && {
                // SAFETY: a KEY_EVENT record holds a KeyEvent.
                let key = unsafe { r.Event.KeyEvent };
                key.bKeyDown != 0 && unsafe { key.uChar.UnicodeChar } != 0
            }
        });
        if text {
            return Ok(Some(Some(ReadEvent::Data)));
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(Some(None));
        }
        if count > 0 {
            // Key releases, focus and mouse records carry no text for a
            // cooked read; a resize matters only to the editor, which reads
            // records itself. Wait again after them.
            let mut read = 0;
            // SAFETY: reads at most the `count` records just peeked.
            if unsafe { ReadConsoleInputW(handle, records.as_mut_ptr(), count, &mut read) } == 0 {
                return Err(io::Error::last_os_error());
            }
            continue;
        }
        let ms = remaining.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: waiting on a console input handle the caller owns.
        if unsafe { WaitForSingleObject(handle, ms) } == WAIT_FAILED {
            return Err(io::Error::last_os_error());
        }
    }
}

pub(crate) fn read_event(
    file: &File,
    timeout: std::time::Duration,
) -> io::Result<Option<ReadEvent>> {
    use windows_sys::Win32::{
        Foundation::WAIT_TIMEOUT, Storage::FileSystem::FILE_TYPE_DISK, System::Pipes::PeekNamedPipe,
    };
    let handle = file.as_raw_handle();
    if let Some(event) = console_text_event(handle, timeout)? {
        return Ok(event);
    }
    // SAFETY: file owns the handle. Only the byte count is requested from the pipe.
    match unsafe { GetFileType(handle) } {
        FILE_TYPE_PIPE => {}
        // A file or a device such as NUL answers a read at once, with its
        // end if there is nothing. Not every device signals its handle.
        FILE_TYPE_DISK | FILE_TYPE_CHAR => return Ok(Some(ReadEvent::Data)),
        _ => {
            return match unsafe {
                WaitForSingleObject(handle, timeout.as_millis().min(u32::MAX as u128 - 1) as u32)
            } {
                WAIT_OBJECT_0 => Ok(Some(ReadEvent::Data)),
                WAIT_TIMEOUT => Ok(None),
                _ => Err(io::Error::last_os_error()),
            };
        }
    }
    let start = std::time::Instant::now();
    loop {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                handle,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            if crate::closed_windows_pipe(&err) {
                return Ok(Some(ReadEvent::Hangup));
            }
            return Err(err);
        }
        if available > 0 {
            return Ok(Some(ReadEvent::Data));
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        // Short producer/consumer handoffs (including the worker PID) often
        // complete within one scheduler turn. Back off for long-lived reads.
        if start.elapsed() < std::time::Duration::from_micros(500) {
            std::thread::yield_now();
        } else {
            std::thread::sleep(remaining.min(std::time::Duration::from_millis(1)));
        }
    }
}

#[test]
fn only_fixed_ntfs_and_refs_volumes_support_cached_misses() {
    for (drive, fs, expected) in [
        (3, "NTFS", true),
        (3, "ReFS", true),
        (3, "FAT32", false),
        (3, "FUSE", false),
        (4, "NTFS", false),
    ] {
        assert_eq!(
            local_notification_volume(drive, &fs.encode_utf16().collect::<Vec<_>>()),
            expected
        );
    }
}

const XATTR_MAX: usize = 1024 * 1024;

fn stream_flags(follow: bool) -> u32 {
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if !follow {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    flags
}

fn stream_path(path: &Path, name: &str) -> PathBuf {
    let mut full = path.as_os_str().to_os_string();
    full.push(":");
    full.push(name);
    PathBuf::from(full)
}

fn valid_stream_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 255
        || name.chars().any(|c| matches!(c, ':' | '\\' | '/' | '\0'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid attribute name",
        ));
    }
    Ok(())
}

fn missing_attribute(path: &Path, follow: bool, err: io::Error) -> io::Error {
    if err.kind() != io::ErrorKind::NotFound {
        return err;
    }
    let exists = if follow {
        path.metadata().is_ok()
    } else {
        path.symlink_metadata().is_ok()
    };
    if exists {
        io::Error::new(io::ErrorKind::NotFound, "no such attribute")
    } else {
        err
    }
}

fn open_stream(path: &Path, name: &str, write: bool, follow: bool) -> io::Result<File> {
    valid_stream_name(name)?;
    let mut opts = File::options();
    if write {
        opts.write(true).create(true).truncate(true);
    } else {
        opts.read(true);
    }
    opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(stream_flags(follow))
        .open(stream_path(path, name))
        .map_err(|err| missing_attribute(path, follow, err))
}

fn read_limited(mut file: &File) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            return Ok(buf);
        }
        if buf.len().saturating_add(n) > XATTR_MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "attribute value too large",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn stream_label(raw: &str) -> Option<String> {
    let (name, kind) = raw.strip_prefix(':')?.rsplit_once(':')?;
    if name.is_empty() || !kind.eq_ignore_ascii_case("$DATA") {
        None
    } else {
        Some(name.to_string())
    }
}

fn parse_streams(buf: &[u8]) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    let mut offset = 0usize;
    for _ in 0..4096 {
        if offset.saturating_add(24) > buf.len() {
            break;
        }
        let next = u32::from_le_bytes(buf[offset..offset + 4].try_into().unwrap()) as usize;
        let name_len = u32::from_le_bytes(buf[offset + 4..offset + 8].try_into().unwrap()) as usize;
        if !name_len.is_multiple_of(2) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad stream name",
            ));
        }
        let name_at = offset + 24;
        let name_end = name_at
            .checked_add(name_len)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad stream name"))?;
        if name_end > buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad stream name",
            ));
        }
        let mut wide = Vec::with_capacity(name_len / 2);
        for pair in buf[name_at..name_end].as_chunks::<2>().0 {
            wide.push(u16::from_le_bytes(*pair));
        }
        if wide.last() == Some(&0) {
            wide.pop();
        }
        if let Some(name) = stream_label(&String::from_utf16_lossy(&wide)) {
            names.push(name);
        }
        if next == 0 {
            break;
        }
        if next < 24 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad stream list",
            ));
        }
        offset = offset
            .checked_add(next)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad stream list"))?;
    }
    Ok(names)
}

fn list_streams(file: &File) -> io::Result<Vec<String>> {
    let mut words = 64usize;
    loop {
        let byte_len = words.saturating_mul(size_of::<u64>());
        if byte_len > XATTR_MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "attribute list too large",
            ));
        }
        let mut buf = vec![0u64; words];
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStreamInfo,
                buf.as_mut_ptr().cast(),
                byte_len as u32,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            let code = err.raw_os_error();
            if code == Some(ERROR_MORE_DATA as i32)
                || code == Some(ERROR_INSUFFICIENT_BUFFER as i32)
            {
                words = words.saturating_mul(2);
                continue;
            }
            if code == Some(ERROR_HANDLE_EOF as i32) {
                return Ok(Vec::new());
            }
            return Err(err);
        }
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), byte_len) };
        return parse_streams(bytes);
    }
}

pub(crate) fn xattr_get(path: &Path, name: &str, follow: bool) -> io::Result<Vec<u8>> {
    read_limited(&open_stream(path, name, false, follow)?)
}

pub(crate) fn xattr_set(path: &Path, name: &str, value: &[u8], follow: bool) -> io::Result<()> {
    if value.len() > XATTR_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "attribute value too large",
        ));
    }
    open_stream(path, name, true, follow)?.write_all(value)
}

pub(crate) fn xattr_remove(path: &Path, name: &str, follow: bool) -> io::Result<()> {
    valid_stream_name(name)?;
    let file = File::options()
        .access_mode(DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(stream_flags(follow))
        .open(stream_path(path, name))
        .map_err(|err| missing_attribute(path, follow, err))?;
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    drop(file);
    Ok(())
}

pub(crate) fn xattr_list(path: &Path, follow: bool) -> io::Result<Vec<String>> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(stream_flags(follow))
        .open(path)?;
    list_streams(&file)
}

pub(crate) fn open_file_path(file: &std::fs::File) -> std::io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buffer = vec![0u16; 1024];
    loop {
        // SAFETY: the handle is open for the call; the buffer length is passed.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle() as _,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if n == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if n < buffer.len() {
            buffer.truncate(n);
            break;
        }
        buffer.resize(n + 1, 0);
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer));
    Ok(match path.to_str() {
        Some(s) if s.starts_with(r"\\?\UNC\") => PathBuf::from(format!(r"\\{}", &s[8..])),
        Some(s) => PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(s)),
        None => path,
    })
}

/// Atomically publish a new snapshot while readers with delete sharing keep
/// their handles to the old one.
pub(crate) fn replace_open_file(source: &File, destination: &Path) -> io::Result<()> {
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO, FILE_RENAME_INFO, FILE_RENAME_INFO_0,
        FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileRenameInfoEx, ReOpenFile,
    };

    let name = wide(destination.as_os_str())?;
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let len = (offset + size_of_val(name.as_slice())).max(size_of::<FILE_RENAME_INFO>());
    let mut info = vec![0usize; len.div_ceil(size_of::<usize>())];
    let header = info.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the aligned buffer contains the header and its trailing name.
    unsafe {
        (*header).Anonymous = FILE_RENAME_INFO_0 {
            Flags: FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS,
        };
        (*header).FileNameLength = ((name.len() - 1) * size_of::<u16>()) as u32;
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            ptr::addr_of_mut!((*header).FileName).cast(),
            name.len(),
        );
    }
    // SAFETY: source is open, and the newly opened handle is owned by this call.
    let handle = unsafe {
        ReOpenFile(
            source.as_raw_handle(),
            DELETE | FILE_WRITE_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    // The failed tempfile persist restored the temporary attribute.
    let attrs = FILE_BASIC_INFO {
        FileAttributes: FILE_ATTRIBUTE_NORMAL,
        ..Default::default()
    };
    if unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileBasicInfo,
            ptr::from_ref(&attrs).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileRenameInfoEx,
            header.cast(),
            len as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn locale_info(_env: &Environment) -> BTreeMap<Vec<u8>, Vec<u8>> {
    [
        ("CODESET", "UTF-8"),
        ("D_T_FMT", "%a %b %e %H:%M:%S %Y"),
        ("D_FMT", "%m/%d/%y"),
        ("T_FMT", "%H:%M:%S"),
        ("T_FMT_AMPM", "%I:%M:%S %p"),
        ("AM_STR", "AM"),
        ("PM_STR", "PM"),
        ("RADIXCHAR", "."),
        ("THOUSEP", ""),
        ("YESEXPR", "^[yY]"),
        ("NOEXPR", "^[nN]"),
        ("CRNCYSTR", "-"),
        ("ABDAY_1", "Sun"),
        ("ABDAY_2", "Mon"),
        ("ABDAY_3", "Tue"),
        ("ABDAY_4", "Wed"),
        ("ABDAY_5", "Thu"),
        ("ABDAY_6", "Fri"),
        ("ABDAY_7", "Sat"),
        ("DAY_1", "Sunday"),
        ("DAY_2", "Monday"),
        ("DAY_3", "Tuesday"),
        ("DAY_4", "Wednesday"),
        ("DAY_5", "Thursday"),
        ("DAY_6", "Friday"),
        ("DAY_7", "Saturday"),
        ("ABMON_1", "Jan"),
        ("ABMON_2", "Feb"),
        ("ABMON_3", "Mar"),
        ("ABMON_4", "Apr"),
        ("ABMON_5", "May"),
        ("ABMON_6", "Jun"),
        ("ABMON_7", "Jul"),
        ("ABMON_8", "Aug"),
        ("ABMON_9", "Sep"),
        ("ABMON_10", "Oct"),
        ("ABMON_11", "Nov"),
        ("ABMON_12", "Dec"),
        ("MON_1", "January"),
        ("MON_2", "February"),
        ("MON_3", "March"),
        ("MON_4", "April"),
        ("MON_5", "May"),
        ("MON_6", "June"),
        ("MON_7", "July"),
        ("MON_8", "August"),
        ("MON_9", "September"),
        ("MON_10", "October"),
        ("MON_11", "November"),
        ("MON_12", "December"),
        ("ERA", ""),
        ("ERA_D_FMT", ""),
        ("ERA_D_T_FMT", ""),
        ("ERA_T_FMT", ""),
        ("ALT_DIGITS", ""),
    ]
    .into_iter()
    .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
    .collect()
}
