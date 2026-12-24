//! Descriptors, directories and account records below the shell: what cannot
//! be seen from outside, or only on a system that is set up for it.
use super::*;
use std::io::{Seek, Write};

fn named(text: &str) -> Arc<File> {
    let mut file = crate::tests::tempfile().unwrap();
    file.write_all(text.as_bytes()).unwrap();
    Arc::new(file)
}

fn text(fd: i32) -> String {
    let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    file.rewind().unwrap();
    let mut text = String::new();
    io::Read::read_to_string(&mut *file, &mut text).unwrap();
    text
}

#[test]
fn a_plan_moves_descriptors_without_a_copy_unless_they_trade_places() {
    let files = ["a", "b", "c", "d", "e"].map(named);
    let [a, b, c, d, e] = files.each_ref().map(|file| file.as_raw_fd());
    let entry = |i: usize| Some(files[i].clone());
    // Nothing is in the way.
    let order = |fds: &Descriptors| {
        let plan = Remaps::plan(fds).unwrap();
        // Follow the steps on a list of what is at each number.
        let mut at: BTreeMap<_, _> = [a, b, c, d, e].map(|fd| (fd, fd)).into();
        for copy in &plan._copies {
            assert!(!fds.contains_key(&copy.as_raw_fd()));
            let (from, _) = [a, b, c, d, e]
                .map(|fd| (fd, text(fd)))
                .into_iter()
                .find(|(_, content)| *content == text(copy.as_raw_fd()))
                .unwrap();
            at.insert(copy.as_raw_fd(), from);
        }
        for &(to, from) in &plan.steps {
            match from {
                Some(from) => at.insert(to, at[&from]),
                None => at.remove(&to),
            };
        }
        for (to, file) in fds {
            let expected = file.as_ref().map(|file| file.as_raw_fd());
            assert_eq!(at.get(to).copied(), expected, "{to}: {:?}", plan.steps);
        }
        assert_eq!(plan.steps.len(), fds.len());
        plan._copies.len()
    };
    let high = i32::MAX;
    assert_eq!(
        order(&Descriptors::from([(high, entry(0)), (0, entry(1))])),
        0
    );
    // Each one needs the number of the next, and the last number is closed.
    let chain = [(a, entry(1)), (b, entry(2)), (c, entry(3)), (d, None)];
    assert_eq!(order(&chain.into()), 0);
    // A number that keeps its file serves others at any time.
    let kept = [
        (a, entry(0)),
        (b, entry(0)),
        (c, entry(1)),
        (high, entry(0)),
    ];
    assert_eq!(order(&kept.into()), 0);
    // Two rings, one of them read by others.
    let rings = [
        (a, entry(1)),
        (b, entry(0)),
        (c, entry(3)),
        (d, entry(4)),
        (e, entry(2)),
        (high, entry(2)),
        (high - 1, entry(2)),
    ];
    assert_eq!(order(&rings.into()), 2);
}

#[test]
fn a_copy_stays_off_the_numbers_of_the_table() {
    let file = named("");
    let first = duplicate(file.as_raw_fd(), 3).unwrap().into_raw();
    // Free again, but named by the table now.
    unsafe { libc::close(first) };
    let fds: Descriptors = (first..first + 20).map(|fd| (fd, None)).collect();
    let copy = duplicate_beside(file.as_raw_fd(), &fds).unwrap();
    assert!(!fds.contains_key(&copy.as_raw_fd()));
}

trait IntoRaw {
    fn into_raw(self) -> i32;
}
impl IntoRaw for OwnedFd {
    fn into_raw(self) -> i32 {
        std::os::fd::IntoRawFd::into_raw_fd(self)
    }
}

#[test]
fn open_descriptors_are_found_without_proc() {
    let file = named("");
    let dir = tempfile::tempdir().unwrap();
    let asked = descriptors_in(&dir.path().join("missing"));
    assert!(asked.contains(&file.as_raw_fd()), "{asked:?}");
    assert!(asked.iter().all(|&fd| fd >= 0));
    let listed = descriptors_in(Path::new(DESCRIPTOR_DIRECTORY));
    assert!(listed.contains(&file.as_raw_fd()), "{listed:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn the_program_is_known_without_proc() {
    let known = started_as().unwrap();
    assert!(known.is_absolute());
    assert_eq!(
        known.canonicalize().unwrap(),
        std::env::current_exe().unwrap().canonicalize().unwrap()
    );
}

#[test]
fn a_record_larger_than_the_buffer_is_read_in_the_end() {
    use std::cell::Cell;
    // A group with a long list of members, on a system that is interrupted.
    let calls = Cell::new(0);
    let large = |needed: usize| {
        let calls = &calls;
        move |entry: *mut libc::group, _: *mut _, len: usize, found: *mut *mut libc::group| {
            calls.set(calls.get() + 1);
            unsafe {
                *found = ptr::null_mut();
                if calls.get() == 1 {
                    return libc::EINTR;
                }
                if len < needed {
                    return libc::ERANGE;
                }
                (*entry).gr_gid = 4711;
                *found = entry;
            }
            0
        }
    };
    let read = |group: &libc::group| group.gr_gid;
    assert_eq!(find_record(large(300_000), read).unwrap(), Some(4711));
    // One that never fits is an error and no missing group.
    calls.set(0);
    let error = find_record(large(usize::MAX), read).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ERANGE));
    let missing = |_: *mut libc::group, _: *mut _, _: usize, found: *mut *mut libc::group| {
        unsafe { *found = ptr::null_mut() };
        0
    };
    assert_eq!(find_record(missing, read).unwrap(), None);
    // The lookups by name and by number still agree.
    let user = unsafe { libc::getuid() };
    if let Some(name) = id_name(user, false) {
        assert_eq!(identity_name(name.as_bytes(), false), Some(user));
        let group = primary_group(user).unwrap();
        if let Some(name) = id_name(group, true) {
            assert_eq!(identity_name(name.as_bytes(), true), Some(group));
        }
    }
    assert_eq!(identity_name(b"no such group", true), None);
}
