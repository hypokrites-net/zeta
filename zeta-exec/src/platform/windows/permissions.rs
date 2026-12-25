//! Windows projection for the owner and write tests in compaudit.
use super::*;
use std::{collections::BTreeMap, os::windows::fs::OpenOptionsExt, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_NO_TOKEN, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT,
        },
        *,
    },
    Storage::FileSystem::*,
};

pub(crate) fn identity(name: &str) -> u32 {
    if matches!(name, "GID" | "EGID") {
        primary_group()
    } else {
        1
    }
}
pub(crate) fn identity_name(name: &[u8], group: bool) -> Option<u32> {
    if group {
        return token_groups()
            .iter()
            .find_map(|(key, &id)| key.as_bytes().eq_ignore_ascii_case(name).then_some(id));
    }
    env::var_os("USERNAME")
        .filter(|s| s.as_encoded_bytes().eq_ignore_ascii_case(name))
        .map(|_| 1)
}
pub(crate) fn id_name(id: u32, group: bool) -> Option<String> {
    if group {
        token_groups()
            .iter()
            .find_map(|(name, &rid)| (rid == id).then(|| name.clone()))
    } else if id == 1 {
        env::var("USERNAME").ok()
    } else {
        None
    }
}

pub(crate) fn user_groups() -> BTreeMap<Vec<u8>, Vec<u8>> {
    token_groups()
        .iter()
        .map(|(name, id)| (name.as_bytes().to_vec(), id.to_string().into_bytes()))
        .collect()
}

fn primary_group() -> u32 {
    static RID: OnceLock<u32> = OnceLock::new();
    *RID.get_or_init(|| {
        read_token(TokenPrimaryGroup)
            .ok()
            // SAFETY: the primary group SID lives in the token buffer.
            .and_then(|buf| unsafe {
                relative_id((*buf.as_ptr().cast::<TOKEN_PRIMARY_GROUP>()).PrimaryGroup)
            })
            .unwrap_or(1)
    })
}

fn token_groups() -> &'static BTreeMap<String, u32> {
    static GROUPS: OnceLock<BTreeMap<String, u32>> = OnceLock::new();
    GROUPS.get_or_init(|| {
        let mut groups = BTreeMap::new();
        if let Ok(buf) = read_token(TokenGroups) {
            let base = buf.as_ptr().cast::<TOKEN_GROUPS>();
            let offset = std::mem::offset_of!(TOKEN_GROUPS, Groups);
            // SAFETY: GetTokenInformation supplies an aligned buffer with the
            // group count followed by that many SID_AND_ATTRIBUTES records.
            let entries = unsafe {
                let count = (*base).GroupCount as usize;
                let ptr = buf.as_ptr().cast::<u8>().add(offset).cast();
                std::slice::from_raw_parts::<SID_AND_ATTRIBUTES>(ptr, count)
            };
            for entry in entries {
                // Exclude the logon-session SID and the token's integrity label.
                const LOGON_ID: u32 = 0xC000_0000;
                const INTEGRITY: u32 = 0x20;
                if entry.Attributes & LOGON_ID == LOGON_ID || entry.Attributes & INTEGRITY != 0 {
                    continue;
                }
                // SAFETY: the token buffer owns the SID for this call.
                if let Some((name, rid)) = unsafe { named_group(entry.Sid) } {
                    groups.insert(name, rid);
                }
            }
        }
        if let Ok(buf) = read_token(TokenPrimaryGroup) {
            // SAFETY: the primary group SID lives in the token buffer.
            if let Some((name, rid)) =
                unsafe { named_group((*buf.as_ptr().cast::<TOKEN_PRIMARY_GROUP>()).PrimaryGroup) }
            {
                groups.insert(name, rid);
            }
        }
        groups
    })
}

// SAFETY: sid points to a valid SID for the duration of the call.
unsafe fn relative_id(sid: PSID) -> Option<u32> {
    unsafe {
        let count = *GetSidSubAuthorityCount(sid);
        Some(*GetSidSubAuthority(sid, u32::from(count.checked_sub(1)?)))
    }
}

// SAFETY: sid points to a valid SID for the duration of the call.
unsafe fn named_group(sid: PSID) -> Option<(String, u32)> {
    let (mut name_len, mut domain_len, mut use_kind) = (0, 0, 0);
    unsafe {
        LookupAccountSidW(
            ptr::null(),
            sid,
            ptr::null_mut(),
            &mut name_len,
            ptr::null_mut(),
            &mut domain_len,
            &mut use_kind,
        );
    }
    if name_len == 0 {
        return None;
    }
    let mut name = vec![0; name_len as usize];
    let mut domain = vec![0; domain_len as usize];
    if unsafe {
        LookupAccountSidW(
            ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut use_kind,
        )
    } == 0
    {
        return None;
    }
    let name = String::from_utf16_lossy(&name[..name_len as usize]);
    let domain = String::from_utf16_lossy(&domain[..domain_len as usize]);
    let name = if domain.is_empty() {
        name
    } else {
        format!("{domain}\\{name}")
    };
    Some((name, unsafe { relative_id(sid)? }))
}
struct Descriptor(PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
// TOKEN_USER points into its own allocation. Keep that allocation stationary.
fn user_token() -> io::Result<&'static [usize]> {
    static TOKEN: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();
    if let Some(buf) = TOKEN.get() {
        return Ok(buf);
    }
    let buf = read_token(TokenUser)?;
    Ok(TOKEN.get_or_init(|| buf))
}
/// The owner this process stamps on what it creates: the user, or for an
/// elevated administrator usually BUILTIN\Administrators.
fn default_owner() -> io::Result<PSID> {
    static TOKEN: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();
    let buf = match TOKEN.get() {
        Some(buf) => buf,
        None => {
            let buf = read_token(TokenOwner)?;
            TOKEN.get_or_init(|| buf)
        }
    };
    // SAFETY: TOKEN_OWNER points into the same stationary allocation.
    Ok(unsafe { (*buf.as_ptr().cast::<TOKEN_OWNER>()).Owner })
}
/// A private file must be ours: owned by this user, or by the default owner
/// the token gives new objects (an elevated administrator's own files).
fn owner_is_ours(owner: PSID, user: PSID, default: PSID) -> bool {
    // SAFETY: every non-null SID here is a valid SID for the call's duration.
    !owner.is_null() && unsafe { EqualSid(owner, user) != 0 || EqualSid(owner, default) != 0 }
}
fn read_token(class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<usize>> {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut size = 0;
        GetTokenInformation(token.as_raw_handle(), class, ptr::null_mut(), 0, &mut size);
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle(),
            class,
            buf.as_mut_ptr().cast(),
            size,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(buf)
    }
}

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide = wide(OsStr::new(sddl))?;
        let mut sd = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                1,
                &mut sd,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(sd))
    }
}

fn current_sid_string() -> io::Result<&'static str> {
    static SID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid);
    }
    let token = user_token()?;
    // SAFETY: the stationary token allocation contains the user SID.
    let sid = unsafe { sid_string((*token.as_ptr().cast::<TOKEN_USER>()).User.Sid)? };
    Ok(SID.get_or_init(|| sid))
}
// SAFETY: sid must remain valid for the conversion.
unsafe fn sid_string(sid: PSID) -> io::Result<String> {
    unsafe {
        let mut raw = ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut raw) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _free = Descriptor(raw.cast());
        // The returned SID is a NUL-terminated string allocated by Windows.
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            raw, len,
        )))
    }
}

const HISTORY_ACCESS: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE | WRITE_DAC;

pub(crate) fn create_private_history(path: &Path) -> io::Result<File> {
    create_private_file(path, FILE_SHARE_READ | FILE_SHARE_DELETE)
}
pub(crate) fn create_cache_file(path: &Path) -> io::Result<File> {
    create_private_file(path, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
}
fn create_private_file(path: &Path, sharing: u32) -> io::Result<File> {
    let sid = current_sid_string()?;
    let sd = Descriptor::from_sddl(&format!("O:{sid}D:P(A;;0x{HISTORY_ACCESS:x};;;{sid})"))?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let path = wide(path.as_os_str())?;
    unsafe {
        let handle = CreateFileW(
            path.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            sharing,
            &sa,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(handle))
    }
}

pub(crate) fn same_history_file(a: &File, b: &File) -> io::Result<bool> {
    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the borrowed handle is live and the output structure is writable.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    Ok(identity(a)? == identity(b)?)
}

// The handle used for an append must itself refer to a protected, private file.
pub(crate) fn private_history(file: &File) -> io::Result<bool> {
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    private_acl(file, true)
}

pub(crate) fn private_cache_directory(path: &Path) -> io::Result<File> {
    let file = File::options()
        .access_mode(READ_CONTROL | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || crate::fpath::linked(&meta) || !private_acl(&file, true)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

pub(crate) fn private_acl(file: &File, require_protected: bool) -> io::Result<bool> {
    let token = user_token()?;
    unsafe {
        let (mut acl, mut owner, mut sd) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let rc = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut sd,
        );
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let _guard = Descriptor(sd);
        let mut control = 0;
        let mut revision = 0;
        if GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0 {
            return Err(io::Error::last_os_error());
        }
        let current = (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if !owner_is_ours(owner, current, default_owner()?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if acl.is_null() || require_protected && control & SE_DACL_PROTECTED == 0 {
            return Ok(false);
        }
        for index in 0..(*acl).AceCount {
            let mut raw = ptr::null_mut();
            if GetAce(acl, index.into(), &mut raw) == 0 {
                return Err(io::Error::last_os_error());
            }
            match (*raw.cast::<ACE_HEADER>()).AceType {
                1 => (),
                0 if EqualSid(
                    ptr::addr_of!((*raw.cast::<ACCESS_ALLOWED_ACE>()).SidStart)
                        .cast_mut()
                        .cast(),
                    current,
                ) != 0 => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
}

pub(crate) fn check_history_replacement(path: &Path) -> io::Result<()> {
    // Require every right the new descriptor grants on the original as well.
    let file = File::options().access_mode(HISTORY_ACCESS).open(path)?;
    private_history(&file)?;
    if file.metadata()?.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn fixture_directory(path: &Path, inherited_access: &str) {
    fixture_directory_acl(path, &format!("(A;OICI;{inherited_access};;;WD)"));
}
#[cfg(test)]
pub(crate) fn fixture_directory_acl(path: &Path, grants: &str) {
    create_directory_acl(path, grants).unwrap();
}

/// Whether the rights of the administrators are in force for this process. An
/// administrator whose programs are not elevated does not have them.
#[cfg(test)]
pub(crate) fn administrator() -> bool {
    let mut group = [0usize; 16];
    let mut size = size_of_val(&group) as u32;
    let mut member = 0;
    // SAFETY: the buffer is writable for `size` bytes and then holds the SID.
    unsafe {
        let sid = group.as_mut_ptr().cast();
        assert_ne!(
            CreateWellKnownSid(WinBuiltinAdministratorsSid, ptr::null_mut(), sid, &mut size),
            0
        );
        assert_ne!(CheckTokenMembership(ptr::null_mut(), sid, &mut member), 0);
    }
    member != 0
}

/// Whether the right to make backups is switched on. Folders are then listed
/// whatever their access lists say. Programs of Git for Windows switch it on
/// for an administrator, and what they start inherits it.
#[cfg(test)]
fn reads_past_access_lists() -> bool {
    let buf = read_token(TokenPrivileges).unwrap();
    let base = buf.as_ptr().cast::<TOKEN_PRIVILEGES>();
    let mut backup = windows_sys::Win32::Foundation::LUID::default();
    // SAFETY: the name is NUL-terminated. The aligned token buffer has the
    // count and that many records behind it.
    let held = unsafe {
        assert_ne!(
            LookupPrivilegeValueW(ptr::null(), SE_BACKUP_NAME, &mut backup),
            0
        );
        let first = ptr::addr_of!((*base).Privileges).cast::<LUID_AND_ATTRIBUTES>();
        std::slice::from_raw_parts(first, (*base).PrivilegeCount as usize)
    };
    held.iter().any(|privilege| {
        (privilege.Luid.LowPart, privilege.Luid.HighPart) == (backup.LowPart, backup.HighPart)
            && privilege.Attributes & SE_PRIVILEGE_ENABLED != 0
    })
}

#[cfg(test)]
mod d02_unreadable {
    use super::*;
    use std::{fs, os::windows::fs::symlink_dir};

    struct Restore(File, Descriptor);

    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the original protected DACL and directory handle are still live.
            if unsafe {
                SetKernelObjectSecurity(self.0.as_raw_handle(), DACL_SECURITY_INFORMATION, self.1.0)
            } == 0
                && !std::thread::panicking()
            {
                panic!("restore directory ACL: {}", io::Error::last_os_error());
            }
        }
    }

    fn restrict(path: &Path, denied: u32) -> Restore {
        let file = File::options()
            .access_mode(READ_CONTROL | WRITE_DAC)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap();
        let sid = current_sid_string().unwrap();
        // Only this directory gets the deny ACE. Children keep their own rights.
        let sd = Descriptor::from_sddl(&format!("D:P(D;;0x{denied:x};;;{sid})(A;OICI;FA;;;{sid})"))
            .unwrap();
        let mut raw = ptr::null_mut();
        // SAFETY: GetSecurityInfo returns a LocalFree-owned descriptor. Keep
        // WRITE_DAC on the same handle throughout the test, including unwind.
        unsafe {
            assert_eq!(
                GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut raw
                ),
                0
            );
            let restore = Restore(file, Descriptor(raw));
            assert_ne!(
                SetKernelObjectSecurity(restore.0.as_raw_handle(), DACL_SECURITY_INFORMATION, sd.0),
                0,
                "{}",
                io::Error::last_os_error()
            );
            restore
        }
    }

    #[test]
    fn directory_listing_and_search_are_independent() {
        if reads_past_access_lists() {
            // Not with eprintln, which a passed test does not show.
            let _ = io::Write::write_all(
                &mut io::stderr(),
                b"directory_listing_and_search_are_independent is skipped: \
                  this account has the right to list every folder\n",
            );
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut guards = vec![];
        let mut links = true;
        for (mode, denied) in [
            ("000", FILE_LIST_DIRECTORY | FILE_TRAVERSE),
            ("111", FILE_LIST_DIRECTORY),
            ("444", FILE_TRAVERSE),
        ] {
            let name = format!("d{mode}");
            let path = root.join(&name);
            fixture_directory_acl(&path, "");
            fs::create_dir(path.join("dir")).unwrap();
            fs::write(path.join("file"), "").unwrap();
            fs::write(path.join("dir/file"), "").unwrap();
            if links {
                match symlink_dir(name, root.join(format!("s{mode}"))) {
                    // Developer Mode or the symlink privilege may be absent.
                    Err(e) if e.raw_os_error() == Some(1314) && guards.is_empty() => links = false,
                    result => result.unwrap(),
                }
            }
            guards.push(restrict(&path, denied));
            if denied & FILE_LIST_DIRECTORY != 0 {
                assert_eq!(
                    fs::read_dir(&path).unwrap_err().kind(),
                    io::ErrorKind::PermissionDenied
                );
            } else {
                fs::read_dir(&path).unwrap();
            }
            let traverse = File::options()
                .access_mode(FILE_TRAVERSE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(&path);
            if denied & FILE_TRAVERSE != 0 {
                assert_eq!(
                    traverse.unwrap_err().kind(),
                    io::ErrorKind::PermissionDenied
                );
            } else {
                traverse.unwrap();
            }
            // SeChangeNotifyPrivilege bypasses traversal, even through d000.
            fs::metadata(path.join("file")).unwrap();
        }
        let check = |pattern: &str, directories: &str, aliases: &str| {
            let expected = if links {
                format!("{directories} {aliases}\n")
            } else {
                format!("{directories}\n")
            };
            let (status, out, err) = crate::tests::eval_at(&format!("print -r -- {pattern}"), root);
            assert_eq!(
                (status.last, out, err.as_str()),
                (0, expected, ""),
                "{pattern}"
            );
        };
        check("*/", "d000/ d111/ d444/", "s000/ s111/ s444/");
        check("*(-/)", "d000 d111 d444", "s000 s111 s444");
        check("*/*", "d444/dir d444/file", "s444/dir s444/file");
        check(
            "*/file",
            "d000/file d111/file d444/file",
            "s000/file s111/file s444/file",
        );
        check(
            "*/dir/*",
            "d000/dir/file d111/dir/file d444/dir/file",
            "s000/dir/file s111/dir/file s444/dir/file",
        );
        drop(guards);
        for name in ["d000", "d111", "d444"] {
            fs::read_dir(root.join(name)).unwrap();
        }
        tmp.close().unwrap();
    }
}

#[test]
fn access_predicates_check_denials_without_opening_file_data() {
    let dir = tempfile::tempdir().unwrap();
    fixture_directory_acl(&dir.path().join("restricted"), "(D;;0x2;;;WD)");
    // No other handle may open the file for data while this handle is live.
    let _exclusive = File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(dir.path().join("exclusive"))
        .unwrap();
    let fds = Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    for (code, expected) in [
        ("test -w restricted", 1),
        ("test -r restricted", 0),
        ("[[ -r exclusive && -w exclusive ]]", 0),
        ("test -r missing", 1),
    ] {
        assert_eq!(
            session
                .shell
                .evaluate(code.as_bytes(), "test", &fds)
                .unwrap(),
            expected,
            "{code}"
        );
    }
}

pub(crate) fn create_cache_dir(path: &Path) -> io::Result<()> {
    create_directory_acl(path, "")
}

fn create_directory_acl(path: &Path, grants: &str) -> io::Result<()> {
    let sid = current_sid_string()?;
    let sd = Descriptor::from_sddl(&format!("O:{sid}D:P{grants}(A;OICI;FA;;;{sid})"))?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let name = wide(path.as_os_str())?;
    if unsafe { CreateDirectoryW(name.as_ptr(), &sa) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub(crate) fn file_access(
    path: &Path,
    _: &std::fs::Metadata,
    follow: bool,
) -> io::Result<(u32, u32, u32)> {
    path_access(path, follow, false)
}

/// `file_access` of a file that is no link.
pub(crate) fn file_rights(path: &Path) -> io::Result<(u32, u32, u32)> {
    path_access(path, false, false)
}

// AccessCheck takes an impersonation token. Only fall back to the process
// when the caller is not impersonating anyone.
fn effective_token() -> io::Result<OwnedHandle> {
    // SAFETY: each successful token call transfers one fresh handle, wrapped
    // before any fallible work. The thread and process pseudo-handles are borrowed.
    unsafe {
        let mut token = ptr::null_mut();
        if OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_NO_TOKEN as i32) {
                return Err(error);
            }
            let mut process = ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &mut process) == 0 {
                return Err(io::Error::last_os_error());
            }
            let process = OwnedHandle::from_raw_handle(process);
            if DuplicateToken(process.as_raw_handle(), SecurityIdentification, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(OwnedHandle::from_raw_handle(token))
    }
}

pub(crate) fn check_access(path: &Path, write: bool) -> io::Result<()> {
    let file = File::options()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    check_handle_access(&file, write)
}

pub(crate) fn check_handle_access(file: &File, write: bool) -> io::Result<()> {
    let meta = file.metadata()?;
    if write && meta.is_file() && meta.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let token = effective_token()?;
    let mapping = GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ,
        GenericWrite: FILE_GENERIC_WRITE,
        GenericExecute: FILE_GENERIC_EXECUTE,
        GenericAll: FILE_ALL_ACCESS,
    };
    // FILE_READ_DATA and FILE_WRITE_DATA are the same bits as listing a
    // directory and creating a child file, respectively.
    let desired = if write {
        FILE_WRITE_DATA
    } else {
        FILE_READ_DATA
    };
    // SAFETY: both handles stay live. GetSecurityInfo allocates the descriptor
    // guarded through AccessCheck. All output buffers are sized for their types.
    unsafe {
        let mut sd = ptr::null_mut();
        let rc = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut sd,
        );
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let sd = Descriptor(sd);
        let mut privileges = PRIVILEGE_SET::default();
        let mut size = size_of::<PRIVILEGE_SET>() as u32;
        let (mut granted, mut allowed) = (0, 0);
        if AccessCheck(
            sd.0,
            token.as_raw_handle(),
            desired,
            &mapping,
            &mut privileges,
            &mut size,
            &mut granted,
            &mut allowed,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if allowed == 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

/// `-O` / `-G` on Windows: the file's owner SID is
/// the current user's SID (or the token's default owner, which an elevated
/// administrator stamps on what it creates); the file's group SID is the
/// token's primary group. Follows links, like zsh's stat().
pub(crate) fn owned(path: &Path, group: bool) -> io::Result<bool> {
    let file = File::options()
        .access_mode(READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    handle_owned(&file, group)
}

pub(crate) fn handle_owned(file: &File, group: bool) -> io::Result<bool> {
    let primary = if group {
        Some(read_token(TokenPrimaryGroup)?)
    } else {
        None
    };
    // SAFETY: the handle is live; GetSecurityInfo allocates the descriptor
    // the returned SID points into, freed by the guard after the comparison.
    // The token buffers stay alive for the comparison.
    unsafe {
        let (mut owner, mut grp, mut sd) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let rc = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION,
            &mut owner,
            &mut grp,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut sd,
        );
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let _sd = Descriptor(sd);
        Ok(match primary {
            Some(token) => {
                let want = (*token.as_ptr().cast::<TOKEN_PRIMARY_GROUP>()).PrimaryGroup;
                !grp.is_null() && EqualSid(grp, want) != 0
            }
            None => {
                let user = (*user_token()?.as_ptr().cast::<TOKEN_USER>()).User.Sid;
                owner_is_ours(owner, user, default_owner()?)
            }
        })
    }
}

pub(crate) fn ancestor_access(path: &Path) -> io::Result<(u32, u32, u32)> {
    path_access(path, false, true)
}

/// The name of the first other account that can change `path`, for a message.
pub(crate) fn changed_by(path: &Path, ancestor: bool) -> Option<String> {
    let mut name = None;
    let file = open_for_rights(path, false).ok()?;
    judge(&file, writes(ancestor), 1, |sid| {
        // SAFETY: the SID is valid during this call.
        let found = || unsafe {
            named_group(sid)
                .map(|(name, _)| name)
                .or_else(|| sid_string(sid).ok())
        };
        name = name.take().or_else(found);
    })
    .ok()?;
    name
}

fn path_access(path: &Path, follow: bool, ancestor: bool) -> io::Result<(u32, u32, u32)> {
    access(&open_for_rights(path, follow)?, ancestor)
}
fn open_for_rights(path: &Path, follow: bool) -> io::Result<File> {
    let flags = FILE_FLAG_BACKUP_SEMANTICS
        | if follow {
            0
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT
        };
    File::options()
        .access_mode(READ_CONTROL)
        .custom_flags(flags)
        .open(path)
}
pub(crate) fn handle_access(file: &File) -> io::Result<(u32, u32, u32)> {
    access(file, false)
}
fn access(file: &File, ancestor: bool) -> io::Result<(u32, u32, u32)> {
    rights(file, writes(ancestor), 1)
}
/// The rights to change a file or a folder, or what a folder `ancestor` holds.
fn writes(ancestor: bool) -> u32 {
    // FILE_ADD_FILE and FILE_ADD_SUBDIRECTORY share their bits with file
    // write and append. Creating siblings cannot replace an existing child.
    let mut writes = FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD
        | DELETE
        | WRITE_DAC
        | WRITE_OWNER
        | windows_sys::Win32::Foundation::GENERIC_WRITE
        | windows_sys::Win32::Foundation::GENERIC_ALL;
    if !ancestor {
        writes |= FILE_WRITE_DATA | FILE_APPEND_DATA;
    }
    writes
}
/// Owner, group and DACL of an open file. GetSecurityInfo takes twice as long,
/// and calls of several threads wait for each other in it.
fn security_descriptor(file: &File) -> io::Result<Vec<u64>> {
    let mut buffer = vec![0u64; 128];
    loop {
        let size = (buffer.len() * size_of::<u64>()) as u32;
        let mut needed = 0;
        // SAFETY: the handle is live and the buffer has `size` bytes.
        let done = unsafe {
            GetKernelObjectSecurity(
                file.as_raw_handle(),
                OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                buffer.as_mut_ptr().cast(),
                size,
                &mut needed,
            )
        };
        if done != 0 {
            return Ok(buffer);
        }
        if needed <= size {
            return Err(io::Error::last_os_error());
        }
        buffer.resize((needed as usize).div_ceil(size_of::<u64>()), 0);
    }
}

/// Whether `sid` names an app package (S-1-15-2-...) or a capability of apps
/// (S-1-15-3-...). Programs that run in an app container have these beside
/// their user, and an entry that allows them something gives no account a
/// right. Outside of a container it counts for nobody. Inside, Windows gives
/// only what the entries for the user and their groups allow as well, and those
/// are judged by themselves. That holds too for all packages (S-1-15-2-1) and
/// for all restricted ones (S-1-15-2-2). An app that this user runs in a
/// container can use such an entry, as other programs of this user can.
///
/// SAFETY: sid points to a valid SID for the duration of the call.
unsafe fn of_app_container(sid: PSID) -> bool {
    const SECURITY_APP_PACKAGE_AUTHORITY: [u8; 6] = [0, 0, 0, 0, 0, 15];
    const SECURITY_APP_PACKAGE_BASE_RID: u32 = 2;
    const SECURITY_CAPABILITY_BASE_RID: u32 = 3;
    unsafe {
        (*GetSidIdentifierAuthority(sid)).Value == SECURITY_APP_PACKAGE_AUTHORITY
            && *GetSidSubAuthorityCount(sid) > 1
            && matches!(
                *GetSidSubAuthority(sid, 0),
                SECURITY_APP_PACKAGE_BASE_RID | SECURITY_CAPABILITY_BASE_RID
            )
    }
}

/// The owner class (0 the system or its administrators, 1 this user, 2 anyone
/// else), the group and the mode. The mode is writable for others when a
/// class above `trusted` has one of the rights in `writes`.
fn rights(file: &File, writes: u32, trusted: u32) -> io::Result<(u32, u32, u32)> {
    judge(file, writes, trusted, |_| {})
}
/// `rights`, which shows `other` each account that makes the mode writable.
fn judge(
    file: &File,
    writes: u32,
    trusted: u32,
    mut other: impl FnMut(PSID),
) -> io::Result<(u32, u32, u32)> {
    let token = user_token()?;
    let mut descriptor = security_descriptor(file)?;
    let descriptor = descriptor.as_mut_ptr().cast();
    // `descriptor` holds all owner, group and ACE pointers below.
    // GetTokenInformation's self-referential buffer stays at its address.
    unsafe {
        let (mut acl, mut owner, mut group) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let (mut given, mut inherited) = (0, 0);
        if GetSecurityDescriptorOwner(descriptor, &mut owner, &mut inherited) == 0
            || GetSecurityDescriptorGroup(descriptor, &mut group, &mut inherited) == 0
            || GetSecurityDescriptorDacl(descriptor, &mut given, &mut acl, &mut inherited) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if given == 0 {
            acl = ptr::null_mut();
        }
        // The Windows Modules Installer owns the system drive on stock Windows.
        let mut installer = ptr::null_mut();
        if ConvertStringSidToSidW(
            windows_sys::w!("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"),
            &mut installer,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let installer = Descriptor(installer);
        let current = (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let id = |sid: PSID| {
            if sid.is_null() {
                2
            } else if IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                || EqualSid(sid, installer.0) != 0
            {
                0
            } else if EqualSid(sid, current) != 0 {
                1
            } else {
                2
            }
        };
        // A missing DACL allows everyone. A grant to any other principal
        // counts as world-writable, even when a separate deny might narrow it.
        let mut mode = 0o700;
        if acl.is_null() {
            mode |= 0o022;
        } else {
            for index in 0..(*acl).AceCount {
                let mut raw = ptr::null_mut();
                if GetAce(acl, u32::from(index), &mut raw) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let header = &*raw.cast::<ACE_HEADER>();
                if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
                    continue;
                }
                match header.AceType {
                    0 => {
                        let ace = &*raw.cast::<ACCESS_ALLOWED_ACE>();
                        let sid = ptr::addr_of!(ace.SidStart).cast_mut().cast();
                        if ace.Mask & writes != 0
                            && id(sid) > trusted
                            && IsWellKnownSid(sid, WinCreatorOwnerSid) == 0
                            && !of_app_container(sid)
                        {
                            mode |= 0o022;
                            other(sid);
                        }
                    }
                    1 => {} // ACCESS_DENIED_ACE grants nothing
                    _ => mode |= 0o022,
                }
            }
        }
        // Group qualifiers and zstat use the same relative IDs as EGID
        // and usergroups. The owner trust classes above aren't group IDs.
        // Keep all write decisions on full SIDs, never on relative IDs.
        let gid = if group.is_null() {
            None
        } else {
            relative_id(group)
        };
        Ok((id(owner), gid.unwrap_or(u32::MAX), mode))
    }
}

/// Whether only administrators and the system can change what `path` holds.
/// Other users may add to a folder `above` the one that counts, as they may in
/// the stock ones, but not take it away. This user is another user here: the
/// same account may be running without its administrator rights.
fn kept_by_administrators(path: &Path, above: bool) -> io::Result<bool> {
    use windows_sys::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE};
    let mut writes = FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL;
    if !above {
        writes |= FILE_WRITE_DATA
            | FILE_APPEND_DATA
            | FILE_WRITE_EA
            | FILE_WRITE_ATTRIBUTES
            | GENERIC_WRITE;
    }
    let file = File::options()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let (owner, _, mode) = rights(&file, writes, 0)?;
    Ok(!crate::fpath::linked(&file.metadata()?) && owner == 0 && mode & 0o022 == 0)
}

/// The folder for the data of all users. The system keeps it in a place that
/// only administrators can change. No variable of the environment counts.
fn program_data() -> io::Result<PathBuf> {
    use windows_sys::Win32::UI::Shell::GetAllUsersProfileDirectoryW;
    let mut name = vec![0u16; 32768];
    let mut size = name.len() as u32;
    // SAFETY: the buffer is writable for `size` units and gets a terminator.
    if unsafe { GetAllUsersProfileDirectoryW(name.as_mut_ptr(), &mut size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let end = name.iter().position(|&unit| unit == 0).unwrap_or(0);
    Ok(OsString::from_wide(&name[..end]).into())
}

/// The folder of the system's startup files, `zeta` in that for program data.
/// Its name is empty when there is none or others than administrators can
/// change it. It is looked at once, so the reason is told once.
pub(crate) fn system_files() -> &'static Path {
    static FOUND: OnceLock<PathBuf> = OnceLock::new();
    FOUND.get_or_init(|| {
        let found = program_data()
            .map_err(|e| e.to_string())
            .and_then(|dir| trusted_folder(dir.join("zeta")));
        found.unwrap_or_else(|reason| {
            eprintln!("zeta: the system's startup files are not read: {reason}");
            PathBuf::new()
        })
    })
}

/// `dir`, or an empty name when it does not exist. The error says which part
/// of it others than administrators can change.
fn trusted_folder(dir: PathBuf) -> std::result::Result<PathBuf, String> {
    match dir.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(PathBuf::new()),
        _ => {}
    }
    let check = |path: &Path, above| match kept_by_administrators(path, above) {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "others than administrators can change {}",
            path.display()
        )),
        Err(e) => Err(format!("{}: {e}", path.display())),
    };
    for path in dir.ancestors().skip(1) {
        check(path, true)?;
    }
    check(&dir, false)?;
    // A file may be older than the folder's rights.
    let list = |e: io::Error| format!("{}: {e}", dir.display());
    for entry in dir.read_dir().map_err(list)? {
        check(&entry.map_err(list)?.path(), false)?;
    }
    Ok(dir)
}

#[test]
fn startup_files_come_only_from_a_folder_that_administrators_keep() {
    // The system's own folders pass, with the stock right to add beside them.
    let system = super::system_directory().unwrap().join(r"drivers\etc");
    assert_eq!(trusted_folder(system.clone()), Ok(system));
    let data = program_data().unwrap();
    assert!(kept_by_administrators(&data, true).unwrap());
    // In the folder itself anyone may make one named zeta.
    let reason = trusted_folder(data.clone()).unwrap_err();
    assert!(
        reason.ends_with(&format!("can change {}", data.display())),
        "{reason}"
    );
    // A folder in order may hold what others change.
    let users = data.parent().unwrap().join("Users");
    if kept_by_administrators(&users, false).is_ok_and(|kept| kept) {
        let reason = trusted_folder(users.clone()).unwrap_err();
        assert!(
            reason.contains(&format!("{}\\", users.display())),
            "{reason}"
        );
    }

    // This user made these, so an administrator must not trust them, whatever
    // the access list says.
    let tmp = tempfile::tempdir().unwrap();
    for (name, grants) in [
        ("own", ""),
        ("read", "(A;OICI;FR;;;WD)"),
        ("write", "(A;OICI;FW;;;WD)"),
    ] {
        let dir = tmp.path().join(name);
        fixture_directory_acl(&dir, grants);
        std::fs::write(dir.join("zshenv"), "print planted\n").unwrap();
        let reason = trusted_folder(dir.clone()).unwrap_err();
        assert!(reason.contains("others than administrators"), "{reason}");
        assert!(!kept_by_administrators(&dir.join("zshenv"), false).unwrap());
    }
    assert_eq!(trusted_folder(tmp.path().join("none")), Ok(PathBuf::new()));

    // Its owner can give back every right that the list denies.
    let dir = tmp.path().join("closed");
    fixture_directory_acl(&dir, "");
    let file = File::options()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&dir)
        .unwrap();
    let sd = Descriptor::from_sddl("D:P(A;;FR;;;WD)").unwrap();
    // SAFETY: the handle and the descriptor live through the call.
    let set =
        unsafe { SetKernelObjectSecurity(file.as_raw_handle(), DACL_SECURITY_INFORMATION, sd.0) };
    assert_ne!(set, 0);
    assert!(!kept_by_administrators(&dir, false).unwrap());
}

#[test]
fn an_elevated_default_owner_is_ours_and_other_owners_are_not() {
    fn well_known(kind: WELL_KNOWN_SID_TYPE) -> Vec<usize> {
        let mut buf = vec![0usize; 16];
        let mut size = (buf.len() * size_of::<usize>()) as u32;
        // SAFETY: the buffer is writable for `size` bytes.
        let ok = unsafe {
            CreateWellKnownSid(kind, ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
        };
        assert_ne!(ok, 0);
        buf
    }
    let mut admins = well_known(WinBuiltinAdministratorsSid);
    let mut system = well_known(WinLocalSystemSid);
    let token = user_token().unwrap();
    // SAFETY: TOKEN_USER's SID points into the stationary token buffer.
    let user = unsafe { (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let (admins, system): (PSID, PSID) = (admins.as_mut_ptr().cast(), system.as_mut_ptr().cast());
    assert!(owner_is_ours(user, user, user));
    // Elevated: new files belong to Administrators, the token's default owner.
    assert!(owner_is_ours(admins, user, admins));
    // Not elevated: an Administrators-owned file is someone else's.
    assert!(!owner_is_ours(admins, user, user));
    assert!(!owner_is_ours(system, user, admins));
    assert!(!owner_is_ours(ptr::null_mut(), user, admins));
    // This process's default owner is its user or, when elevated, Administrators.
    let default = default_owner().unwrap();
    assert!(owner_is_ours(default, user, default));
}

// Keep the descriptor on the create operation. Windows ignores it for existing
// files. Those are cut through the handle, as std does: CREATE_ALWAYS refuses
// hidden files and drops the other streams, among them the mark of chmod +x.
pub(crate) fn masked_open(path: &Path, opts: &FileOpen, mask: u32, flags: u32) -> io::Result<File> {
    let sd = creation_descriptor(opts.mode.unwrap_or(0o666) & !mask, false)?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let mut access = if opts.read { FILE_GENERIC_READ } else { 0 };
    if opts.append {
        access |= FILE_GENERIC_WRITE & !FILE_WRITE_DATA;
    } else if opts.write {
        access |= FILE_GENERIC_WRITE;
    }
    let how = if opts.exclusive {
        CREATE_NEW
    } else {
        OPEN_ALWAYS
    };
    let path = wide(path.as_os_str())?;
    // SAFETY: path and security descriptor stay alive for CreateFileW.
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &sa,
            how,
            FILE_ATTRIBUTE_NORMAL | flags,
            ptr::null_mut(),
        )
    };
    // Before any other call: with OPEN_ALWAYS this also tells whether the file was there.
    let error = io::Error::last_os_error();
    if raw == INVALID_HANDLE_VALUE {
        return Err(error);
    }
    let file = unsafe { File::from_raw_handle(raw) };
    if opts.truncate && error.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) {
        file.set_len(0)?;
    }
    Ok(file)
}

fn creation_descriptor(mode: u32, directory: bool) -> io::Result<Descriptor> {
    let group = if mode & 0o070 != 0 {
        let token = read_token(TokenPrimaryGroup)?;
        // SAFETY: the primary group SID resides in the live token buffer.
        unsafe { sid_string((*token.as_ptr().cast::<TOKEN_PRIMARY_GROUP>()).PrimaryGroup)? }
    } else {
        String::new()
    };
    mode_descriptor(mode, directory, current_sid_string()?, &group)
}

fn mode_descriptor(mode: u32, directory: bool, owner: &str, group: &str) -> io::Result<Descriptor> {
    fn rights(bits: u32) -> u32 {
        let mut mask = 0;
        if bits & 4 != 0 {
            mask |= FILE_GENERIC_READ;
        }
        if bits & 2 != 0 {
            mask |= FILE_GENERIC_WRITE;
        }
        if bits & 1 != 0 {
            mask |= FILE_GENERIC_EXECUTE;
        }
        mask
    }
    // Even mode 000 lets the owner inspect, change and remove the file.
    let owner_rights =
        DELETE | READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES | SYNCHRONIZE | rights(mode >> 6);
    let flags = if directory { "OICI" } else { "" };
    let mut sddl = format!(
        "O:{owner}D:P(A;{flags};0x{owner_rights:x};;;{owner})(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)"
    );
    // When the token's primary group is the owner (common for Microsoft
    // accounts) the group SID is the owner SID. A second ACE for it would be
    // unioned by Windows, so chmod 070 would hand the owner rwx. Skip it then;
    // the owner keeps the owner bits alone.
    if group != owner {
        let mask = rights(mode >> 3);
        if mask != 0 {
            sddl.push_str(&format!("(A;{flags};0x{mask:x};;;{group})"));
        }
    }
    let mask = rights(mode);
    if mask != 0 {
        sddl.push_str(&format!("(A;{flags};0x{mask:x};;;WD)"));
    }
    Descriptor::from_sddl(&sddl)
}

pub(crate) fn mkdir(path: &Path, mode: u32) -> io::Result<()> {
    let sd = creation_descriptor(mode, true)?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let name = wide(path.as_os_str())?;
    // SAFETY: name and descriptor remain live during the call.
    if unsafe { CreateDirectoryW(name.as_ptr(), &sa) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    let mark = super::exec_mark::set_mark(path, mode & 0o111 != 0);
    // Read and update the same object, even if the path is replaced.
    let file = File::options()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let directory = file.metadata()?.is_dir();
    // SAFETY: the file stays open and the descriptor owns both returned SIDs.
    unsafe {
        let (mut owner, mut group, mut raw) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let rc = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION,
            &mut owner,
            &mut group,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut raw,
        );
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let _original = Descriptor(raw);
        if owner.is_null() || group.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let sd = mode_descriptor(mode, directory, &sid_string(owner)?, &sid_string(group)?)?;
        if SetKernelObjectSecurity(
            file.as_raw_handle(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            sd.0,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    drop(file);
    // The execute mark is zeta's own record (exec_mark.rs), written best
    // effort: before the new ACL when that ACL drops write access, after it
    // when it grants write access, so either order may succeed.
    if !directory && mark.is_err() {
        let _ = super::exec_mark::set_mark(path, mode & 0o111 != 0);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod mode_tests {
    use super::*;
    use crate::tests::eval_at;
    use std::fs;
    use tempfile::tempdir;
    pub(crate) fn assert_windows_mode(path: &std::path::Path, mode: u32) {
        let file = fs::File::options()
            .access_mode(READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap();
        let mut entries = Vec::new();
        let group_is_owner;
        // SAFETY: the descriptor owns the ACL and SIDs until drop. Only
        // copy masks and SID comparisons out of the descriptor.
        unsafe {
            let (mut owner, mut group, mut acl, mut sd) = (
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            assert_eq!(
                GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION
                        | GROUP_SECURITY_INFORMATION
                        | DACL_SECURITY_INFORMATION,
                    &mut owner,
                    &mut group,
                    &mut acl,
                    ptr::null_mut(),
                    &mut sd
                ),
                0
            );
            let _descriptor = Descriptor(sd);
            let (mut control, mut revision) = (0, 0);
            assert_ne!(
                GetSecurityDescriptorControl(sd, &mut control, &mut revision),
                0
            );
            assert_ne!(control & SE_DACL_PROTECTED, 0);
            assert!(!acl.is_null());
            group_is_owner = !owner.is_null() && !group.is_null() && EqualSid(owner, group) != 0;
            for i in 0..(*acl).AceCount {
                let mut raw = ptr::null_mut();
                assert_ne!(GetAce(acl, i.into(), &mut raw), 0);
                let header = &*raw.cast::<ACE_HEADER>();
                assert_eq!(header.AceType, 0);
                assert_eq!(
                    u32::from(header.AceFlags) & (INHERITED_ACE | INHERIT_ONLY_ACE),
                    0
                );
                let ace = &*raw.cast::<ACCESS_ALLOWED_ACE>();
                let sid = ptr::addr_of!(ace.SidStart).cast_mut().cast();
                let class =
                    if ace.Mask == FILE_ALL_ACCESS && IsWellKnownSid(sid, WinLocalSystemSid) != 0 {
                        "system"
                    } else if ace.Mask == FILE_ALL_ACCESS
                        && IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                    {
                        "admins"
                    } else if EqualSid(sid, owner) != 0 {
                        "owner"
                    } else if EqualSid(sid, group) != 0 {
                        "group"
                    } else if IsWellKnownSid(sid, WinWorldSid) != 0 {
                        "everyone"
                    } else {
                        panic!("unexpected SID")
                    };
                let bits = u32::from(ace.Mask & FILE_READ_DATA != 0) * 4
                    + u32::from(ace.Mask & FILE_WRITE_DATA != 0) * 2
                    + u32::from(ace.Mask & FILE_EXECUTE != 0);
                entries.push((class, bits));
            }
        }
        let mut expected = vec![("system", 7), ("admins", 7), ("owner", mode >> 6)];
        // A group ACE only exists when the group SID differs from the owner
        // SID; otherwise the owner carries the owner bits alone.
        if mode & 0o070 != 0 && !group_is_owner {
            expected.push(("group", mode >> 3 & 7));
        }
        if mode & 7 != 0 {
            expected.push(("everyone", mode & 7));
        }
        entries.sort_unstable();
        expected.sort_unstable();
        assert_eq!(entries, expected);
    }

    #[test]
    fn windows_chmod_acl() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("item");
        fs::write(&path, b"x").unwrap();
        for (cmd, mode) in [("chmod", 0o600), ("zf_chmod", 0), ("chmod", 0o751)] {
            let (status, _, err) = eval_at(
                &format!("zmodload zsh/files; {cmd} {mode:03o} item"),
                dir.path(),
            );
            assert_eq!((status.last, err.as_str()), (0, ""));
            assert_windows_mode(&path, mode);
        }
    }

    #[test]
    fn windows_umask_classes() {
        let dir = tempdir().unwrap();
        let (status, _, err) = eval_at(
            "zmodload zsh/files; umask 027; mkdir box; print ok > new; umask 000; print ok > wide",
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_windows_mode(&dir.path().join("box"), 0o750);
        assert_windows_mode(&dir.path().join("new"), 0o640);
        assert_windows_mode(&dir.path().join("wide"), 0o666);
    }

    #[test]
    fn windows_umask_creation() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            "umask 077; (umask 022; umask); umask; print ok > new; zmodload zsh/mapfile zsh/system; mapfile[mapped]=data; sysopen -w -u 8 -o creat created; umask 777; print more >> new; print locked > locked",
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "022\n077\n");
        for name in ["new", "created", "mapped"] {
            assert_windows_mode(&dir.path().join(name), 0o600);
        }
        assert_windows_mode(&dir.path().join("locked"), 0);
        assert_eq!(fs::read(dir.path().join("new")).unwrap(), b"ok\nmore\n");
    }

    // `>` after umask cuts the file that is there, as without umask.
    #[test]
    fn a_mask_keeps_hidden_files_and_streams_of_an_existing_file() {
        let dir = tempdir().unwrap();
        for name in ["hidden", "streams"] {
            fs::write(dir.path().join(name), "old and longer\n").unwrap();
        }
        fs::write(dir.path().join("streams:note"), "kept").unwrap();
        crate::platform::windows::exec_mark::set_mark(&dir.path().join("streams"), true).unwrap();
        let name = wide(dir.path().join("hidden").as_os_str()).unwrap();
        // SAFETY: the name is NUL-terminated and lives through both calls.
        assert_ne!(
            unsafe { SetFileAttributesW(name.as_ptr(), FILE_ATTRIBUTE_HIDDEN) },
            0
        );
        let (status, out, err) = eval_at(
            "umask 022; print new > hidden; print new > streams; [[ -x streams ]] && print x; print nul > NUL; print new > fresh",
            dir.path(),
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "x\n", ""),
            "{out}{err}"
        );
        for name in ["hidden", "streams", "fresh"] {
            assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"new\n", "{name}");
        }
        assert_eq!(fs::read(dir.path().join("streams:note")).unwrap(), b"kept");
        assert_ne!(
            unsafe { GetFileAttributesW(name.as_ptr()) } & FILE_ATTRIBUTE_HIDDEN,
            0
        );
    }

    #[test]
    fn mode_descriptor_omits_group_ace_when_group_is_owner() {
        let sid = current_sid_string().unwrap();
        let sd = mode_descriptor(0o070, false, sid, sid).unwrap();
        let owner = {
            let name = wide(OsStr::new(sid)).unwrap();
            let mut raw = ptr::null_mut();
            // SAFETY: the wide string is NUL-terminated and raw receives a SID
            // owned by the returned Descriptor.
            assert_ne!(
                unsafe { ConvertStringSidToSidW(name.as_ptr(), &mut raw) },
                0
            );
            Descriptor(raw)
        };
        // SAFETY: the descriptor stays live; only masks and SID comparisons
        // are read out of it.
        unsafe {
            let (mut present, mut acl, mut defaulted) = (0, ptr::null_mut(), 0);
            assert_ne!(
                GetSecurityDescriptorDacl(sd.0, &mut present, &mut acl, &mut defaulted),
                0
            );
            assert_ne!(present, 0);
            assert!(!acl.is_null());
            let mut owner_aces = 0;
            for i in 0..(*acl).AceCount {
                let mut raw = ptr::null_mut();
                assert_ne!(GetAce(acl, i.into(), &mut raw), 0);
                let ace = &*raw.cast::<ACCESS_ALLOWED_ACE>();
                let ace_sid = ptr::addr_of!(ace.SidStart).cast_mut().cast();
                if EqualSid(ace_sid, owner.0) == 0 {
                    continue;
                }
                owner_aces += 1;
                assert_eq!(
                    ace.Mask & (FILE_READ_DATA | FILE_WRITE_DATA | FILE_EXECUTE),
                    0,
                    "the owner SID must not carry the group bits"
                );
            }
            assert_eq!(owner_aces, 1, "exactly one ACE for the owner SID");
        }
    }
}
