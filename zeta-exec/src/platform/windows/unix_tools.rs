//! Git for Windows has `ls`, `grep` and the like in its folder `usr\bin`, but
//! puts only the folder of `git.exe` on the path.
use super::*;
use std::{
    path::Prefix,
    sync::atomic::{AtomicBool, Ordering},
};

/// Whether `path` begins with a drive of this computer. A folder elsewhere can
/// keep the shell waiting for a server that is away. No server is asked here.
fn on_own_drive(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE: u32 = 4;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = [letter, b':', b'\\', 0].map(u16::from);
    // SAFETY: the nul-terminated name outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) != DRIVE_REMOTE }
}

/// The folders on the path that stay where they are. A relative entry leads
/// elsewhere after each `cd`, perhaps to files of a stranger.
fn folders(environment: &Environment) -> impl Iterator<Item = PathBuf> {
    environment
        .search_path()
        .filter(|folder| folder.is_absolute() && on_own_drive(folder))
}

/// The folder `usr\bin` with an `ls.exe` of the Git for Windows whose `git.exe`
/// is in `folder`, its `cmd`, `bin` or `mingw64\bin`. The names come first: the
/// disk is asked about few of the folders on a path then. Links stay in the
/// result, for one named `current` leads to the next version too.
fn tools_of_git_in(folder: &Path) -> Option<PathBuf> {
    let folder = std::path::absolute(folder).ok()?;
    let named = |path: &Path, name| {
        path.file_name()
            .is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    let mut root = folder.parent()?;
    if named(&folder, "bin") {
        if named(root, "mingw64") {
            root = root.parent()?;
        }
    } else if !named(&folder, "cmd") {
        return None;
    }
    // Any account can often make a folder `usr` at the root of a drive.
    root.parent()?;
    let tools = root.join(r"usr\bin");
    (folder.join("git.exe").is_file() && tools.join("ls.exe").is_file()).then_some(tools)
}

/// Those of the first such Git on the path.
pub(crate) fn tools_of_git(environment: &Environment) -> Option<PathBuf> {
    folders(environment).find_map(|folder| tools_of_git_in(&folder))
}

/// How many threads look into the folders on the path. A look into one takes
/// some 0.1 ms and a path can have many. The start of the shell waits for all.
const LOOKERS: usize = 6;

/// The path with the tools of Git as its last entry, if it has no `ls`. Being
/// last they come after all that was there, as the `find` and `sort` of Windows.
pub(crate) fn path_with_tools(environment: &Environment) -> Option<OsString> {
    let folders: Vec<_> = folders(environment).collect();
    let has_ls = AtomicBool::new(false);
    let look = &|folders: &[PathBuf]| {
        let mut tools = None;
        for folder in folders {
            if has_ls.load(Ordering::Relaxed) {
                break;
            }
            if probe_directory(folder, "ls".as_ref(), environment).is_some() {
                has_ls.store(true, Ordering::Relaxed);
            }
            tools = tools.or_else(|| tools_of_git_in(folder));
        }
        tools
    };
    let tools = std::thread::scope(|scope| {
        let mut parts = folders.chunks(folders.len().div_ceil(LOOKERS).max(1));
        let first = parts.next().unwrap_or_default();
        let rest: Vec<_> = parts.map(|part| scope.spawn(move || look(part))).collect();
        rest.into_iter()
            .fold(look(first), |tools, part| tools.or(part.join().ok()?))
    })?;
    if has_ls.into_inner() {
        return None;
    }
    let mut path = environment.lookup_path()?.to_owned();
    // Many lists on Windows end with a separator and mean nothing by it.
    if !path.as_encoded_bytes().ends_with(b";") {
        path.push(";");
    }
    let quote = if tools.as_os_str().as_encoded_bytes().contains(&b';') {
        "\""
    } else {
        ""
    };
    for part in [quote.as_ref(), tools.as_os_str(), quote.as_ref()] {
        path.push(part);
    }
    // After a quote without its end nothing can be added.
    (env::split_paths(&path).last()? == tools).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The parts of a Git for Windows in the folder `root`.
    fn git(root: &Path, files: &[&str]) {
        for file in files {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
    }
    const WHOLE: &[&str] = &[
        r"cmd\git.exe",
        r"bin\git.exe",
        r"mingw64\bin\git.exe",
        r"usr\bin\ls.exe",
    ];

    fn on_path(path: impl AsRef<OsStr>) -> Environment {
        let mut environment = Environment::default();
        environment.set("PATHEXT", ".COM;.EXE;.CMD".as_ref());
        environment.set("PATH", path.as_ref());
        environment
    }
    /// What is added to `path`, after a check that nothing else changed.
    fn added(path: impl AsRef<OsStr>) -> Option<String> {
        let path = path.as_ref().to_str().unwrap();
        let longer = path_with_tools(&on_path(path))?.into_string().unwrap();
        let rest = longer.strip_prefix(path).unwrap();
        Some(rest.strip_prefix(';').unwrap_or(rest).to_owned())
    }

    /// A junction, which unlike a symbolic link needs no privilege.
    fn junction(link: &Path, target: &Path) {
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00a4;
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xa000_0003;
        fs::create_dir(link).unwrap();
        let target = format!("\\??\\{}\0\0", target.display());
        let names: Vec<u16> = target.encode_utf16().collect();
        let length = names.len() as u16 * 2;
        let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
        // The lengths of all that follows, then place and length of the target
        // and of an empty name to show.
        for number in [length + 8, 0, 0, length - 4, length - 2, 0] {
            data.extend(number.to_le_bytes());
        }
        data.extend(names.iter().flat_map(|unit| unit.to_le_bytes()));
        let link = fs::File::options()
            .write(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(link)
            .unwrap();
        // SAFETY: the handle and the buffers outlive the call.
        let done = unsafe {
            DeviceIoControl(
                link.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                data.as_ptr().cast(),
                data.len() as u32,
                ptr::null_mut(),
                0,
                &mut 0,
                ptr::null_mut(),
            )
        };
        assert_ne!(done, 0, "{}", io::Error::last_os_error());
    }

    #[test]
    fn the_tools_of_a_git_on_the_path_become_the_last_entry() {
        let place = tempfile::tempdir().unwrap();
        let (root, other) = (place.path().join("Git"), place.path().join("other"));
        git(&root, WHOLE);
        git(&other, &["find.exe", "lsof.exe"]);
        let tools = root
            .join(r"usr\bin")
            .into_os_string()
            .into_string()
            .unwrap();
        for folder in ["cmd", "bin", r"mingw64\bin", "CMD", r"cmd\", r"usr\..\cmd"] {
            let path = env::join_paths([root.join(folder), other.clone()]).unwrap();
            assert_eq!(added(&path).as_deref(), Some(&*tools), "{folder}");
            assert_eq!(tools_of_git(&on_path(path)), Some(tools.clone().into()));
        }
        // A separator at the end is the one before the new entry.
        let mut path = root.join("cmd").into_os_string();
        path.push(";");
        let longer = path_with_tools(&on_path(&path)).unwrap();
        path.push(&tools);
        assert_eq!(longer, path);
        // After that there is an `ls`.
        assert_eq!(added(&path), None);
        // A quote without its end takes in all that follows.
        let open = format!("{};\"{}", root.join("cmd").display(), other.display());
        assert_eq!(added(open), None);
    }

    #[test]
    fn without_a_git_that_has_the_tools_the_path_stays() {
        let place = tempfile::tempdir().unwrap();
        let folder = |name: &str| place.path().join(name);
        // A small Git, one with another layout, tools without a Git.
        git(&folder("small"), &[r"cmd\git.exe", r"usr\bin\sh.exe"]);
        git(
            &folder("shims"),
            &[r"shims\git.exe", r"usr\bin\ls.exe", r"x\bin\git.exe"],
        );
        git(&folder("bare"), &[r"cmd\gitk.exe", r"usr\bin\ls.exe"]);
        for name in [r"small\cmd", r"shims\shims", r"shims\x\bin", r"bare\cmd"] {
            let environment = on_path(folder(name));
            assert_eq!(tools_of_git(&environment), None, "{name}");
            assert_eq!(path_with_tools(&environment), None, "{name}");
        }
        assert_eq!(path_with_tools(&Environment::default()), None);
        assert_eq!(added(""), None);
        // The next Git on the path counts.
        git(&folder("Git"), WHOLE);
        let path = env::join_paths([folder(r"small\cmd"), folder(r"Git\cmd")]).unwrap();
        assert!(added(path).unwrap().ends_with(r"Git\usr\bin"));
    }

    #[test]
    fn an_ls_on_the_path_is_enough() {
        let place = tempfile::tempdir().unwrap();
        let (root, own) = (place.path().join("Git"), place.path().join("own"));
        git(&root, WHOLE);
        for ls in ["ls.exe", "ls.cmd"] {
            git(&own, &[ls]);
            for folders in [
                [root.join("cmd"), own.clone()],
                [own.clone(), root.join("bin")],
            ] {
                assert_eq!(added(env::join_paths(folders).unwrap()), None, "{ls}");
            }
            fs::remove_file(own.join(ls)).unwrap();
        }
    }

    #[test]
    fn a_long_path_is_searched_in_its_order() {
        let place = tempfile::tempdir().unwrap();
        let folder = |name: &str| place.path().join(name);
        git(&folder("first"), WHOLE);
        git(&folder("second"), WHOLE);
        git(&folder("own"), &["ls.exe"]);
        let mut path: Vec<_> = (0..4 * LOOKERS).map(|i| folder(&i.to_string())).collect();
        for (first, second) in [(0, 1), (2, 4 * LOOKERS - 1), (9, 14)] {
            let mut path = path.clone();
            path[first] = folder(r"first\cmd");
            path[second] = folder(r"second\bin");
            let tools = added(env::join_paths(path).unwrap()).unwrap();
            assert_eq!(Path::new(&tools), folder(r"first\usr\bin"));
        }
        path[0] = folder(r"first\cmd");
        for i in 1..path.len() {
            let mut path = path.clone();
            path[i] = folder("own");
            assert_eq!(added(env::join_paths(path).unwrap()), None, "{i}");
        }
    }

    #[test]
    fn names_with_spaces_and_signs_come_through() {
        let place = tempfile::tempdir().unwrap();
        for name in [
            "Pro grams (x86)",
            "a;b",
            "$HOME `x` 100%&'!^",
            "Gît 你",
            "[a]~#=,",
        ] {
            let root = place.path().join(name);
            git(&root, WHOLE);
            let path = env::join_paths([root.join("cmd")]).unwrap();
            let longer = path_with_tools(&on_path(path)).unwrap();
            let entries: Vec<_> = env::split_paths(&longer).collect();
            assert_eq!(entries, [root.join("cmd"), root.join(r"usr\bin")], "{name}");
        }
    }

    #[test]
    fn git_is_found_through_a_junction() {
        let place = tempfile::tempdir().unwrap();
        // Temporary folders can have a short name themselves.
        let home = physical_path(place.path()).unwrap();
        git(&home.join("Git 2"), WHOLE);
        // The link to the version in use stays in the entry.
        junction(&home.join("current"), &home.join("Git 2"));
        let entry = added(home.join(r"current\cmd")).unwrap();
        assert_eq!(Path::new(&entry), home.join(r"current\usr\bin"));
        // The name of a link to `cmd` itself says nothing about its neighbours.
        junction(&home.join("link"), &home.join(r"Git 2\cmd"));
        assert!(home.join(r"link\git.exe").is_file());
        assert_eq!(added(home.join("link")), None);
    }

    #[test]
    fn entries_that_lead_elsewhere_do_not_count() {
        let place = tempfile::tempdir().unwrap();
        let root = place.path().join("Git");
        git(&root, WHOLE);
        // The way to it from the present folder, the same with the letter of
        // the drive, and the way from the root of the present drive.
        let here = env::current_dir().unwrap();
        let mut relative: PathBuf = here.components().skip(2).map(|_| "..").collect();
        let below: PathBuf = root.components().skip(2).collect();
        relative.push(&below);
        let mut lettered = here.components().next().unwrap().as_os_str().to_owned();
        lettered.push(&relative);
        let rooted = Path::new(r"\").join(&below);
        for entry in [relative, lettered.into(), rooted] {
            assert!(!entry.is_absolute());
            // There is no such way to another drive.
            let same_drive = here.components().next() == root.components().next();
            assert!(!same_drive || entry.join(r"cmd\git.exe").is_file());
            assert_eq!(tools_of_git(&on_path(entry.join("cmd"))), None);
        }
        // The root of a drive belongs to everybody.
        let (_drive, top) = TestDrive::new("git", &root);
        assert!(top.join(r"usr\bin\ls.exe").is_file());
        for folder in ["cmd", "bin", r"mingw64\bin"] {
            assert!(tools_of_git_in(&root.join(folder)).is_some());
            assert_eq!(tools_of_git_in(&top.join(folder)), None);
        }
        // Nobody waits for a server.
        assert!(on_own_drive(&root));
        for server in [
            r"\\localhost\no-share\cmd",
            r"\\?\UNC\localhost\no-share\cmd",
        ] {
            let path = env::join_paths([Path::new(server), &root.join("cmd")]).unwrap();
            let folders: Vec<_> = folders(&on_path(path)).collect();
            assert_eq!(folders, [root.join("cmd")]);
        }
    }
}
