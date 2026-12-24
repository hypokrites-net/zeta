//! The handles a process starts with. The shell's table has copies of them,
//! so an original that nobody uses any more has to be let go here as well: it
//! keeps whoever reads the caller's pipe waiting.
use super::*;
use std::{
    io::IsTerminal,
    os::windows::io::IntoRawHandle,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{Foundation::CloseHandle, System::Console::SetStdHandle};

/// This process is the shell's own, and its handles have no other user.
static OWNED: AtomicBool = AtomicBool::new(false);
/// The standard handles follow the shell's table.
static MIRRORED: AtomicBool = AtomicBool::new(false);

const STANDARD: [u32; 3] = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];

/// The program that calls this is the shell and nothing else.
pub fn own_descriptors() {
    OWNED.store(true, Ordering::Relaxed);
}

/// Close the numbered handles that the caller of this process handed on, now
/// that the table has copies.
pub(super) fn release(mut originals: Vec<HANDLE>) {
    if !OWNED.swap(false, Ordering::Relaxed) {
        return;
    }
    MIRRORED.store(true, Ordering::Relaxed);
    // SAFETY: the call takes a constant.
    let standard = STANDARD.map(|id| unsafe { GetStdHandle(id) });
    originals.sort_unstable();
    originals.dedup();
    for handle in originals {
        if !standard.contains(&handle) {
            // SAFETY: the handle was open to be copied, and nobody else in
            // this process knows it.
            unsafe { CloseHandle(handle) };
        }
    }
}

/// The shell of this process replaced or closed `fd` for good. A standard
/// handle follows, for messages of the runtime and to let go of the old file.
/// A terminal stays, because the line editor uses the standard handles.
pub(crate) fn mirror(fd: i32, file: Option<&File>) {
    let Some(&id) = usize::try_from(fd).ok().and_then(|fd| STANDARD.get(fd)) else {
        return;
    };
    if !MIRRORED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: the call takes a constant.
    let old = unsafe { GetStdHandle(id) };
    let open = !old.is_null() && old != INVALID_HANDLE_VALUE;
    // SAFETY: a standard handle stays open until it is replaced here.
    if open && unsafe { BorrowedHandle::borrow_raw(old) }.is_terminal() {
        return;
    }
    let new = match file {
        Some(file) => file.try_clone(),
        None => File::options().read(true).write(true).open("NUL"),
    };
    let Ok(new) = new else { return };
    // SAFETY: the new handle is given away. The old one is closed unless it
    // still serves another stream, as after 2>&1.
    unsafe {
        if SetStdHandle(id, new.into_raw_handle()) != 0
            && open
            && !STANDARD.iter().any(|&other| GetStdHandle(other) == old)
        {
            CloseHandle(old);
        }
    }
}
