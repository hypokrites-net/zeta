use std::{fs::File, io};

#[cfg(unix)]
pub(crate) fn parent_pid() -> usize {
    // SAFETY: getppid takes no arguments.
    unsafe { libc::getppid() as usize }
}

#[cfg(windows)]
pub(crate) fn parent_pid() -> usize {
    use windows_sys::{
        Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
        Win32::System::Threading::{GetCurrentProcess, PROCESS_BASIC_INFORMATION},
    };
    let mut info = PROCESS_BASIC_INFORMATION::default();
    // SAFETY: output storage matches the requested information class.
    unsafe {
        NtQueryInformationProcess(
            GetCurrentProcess(),
            ProcessBasicInformation,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
            std::ptr::null_mut(),
        );
    }
    info.InheritedFromUniqueProcessId
}

#[cfg(unix)]
pub(crate) fn check(file: &File, mode: u8, _socket: bool) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let events = match mode {
        b'r' => libc::POLLIN,
        b'w' => libc::POLLOUT,
        _ => libc::POLLPRI,
    };
    let mut p = libc::pollfd {
        fd: file.as_raw_fd(),
        events,
        revents: 0,
    };
    // SAFETY: poll has one live record and a borrowed descriptor.
    if unsafe { libc::poll(&mut p, 1, 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let extra = match mode {
        b'r' => libc::POLLHUP | libc::POLLERR,
        b'w' => libc::POLLERR,
        _ => 0,
    };
    Ok(p.revents & (events | extra) != 0)
}

#[cfg(windows)]
pub(crate) fn check(file: &File, mode: u8, socket: bool) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::{
        Wdk::Storage::FileSystem::{
            FILE_PIPE_LOCAL_INFORMATION, FilePipeLocalInformation, NtQueryInformationFile,
        },
        Win32::{
            Networking::WinSock as ws,
            Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
            System::IO::IO_STATUS_BLOCK,
        },
    };
    let handle = file.as_raw_handle();
    if socket {
        // Winsock select supports exceptional (out-of-band) data.
        let mut set = ws::FD_SET {
            fd_count: 1,
            ..Default::default()
        };
        set.fd_array[0] = handle as usize;
        let null = std::ptr::null_mut();
        let mut sets = [null; 3];
        sets[match mode {
            b'r' => 0,
            b'w' => 1,
            _ => 2,
        }] = &mut set;
        // SAFETY: exactly one set points to initialized storage for this call.
        let n = unsafe { ws::select(0, sets[0], sets[1], sets[2], &ws::TIMEVAL::default()) };
        return if n < 0 {
            Err(io::Error::from_raw_os_error(unsafe {
                ws::WSAGetLastError()
            }))
        } else {
            Ok(n > 0)
        };
    }
    if mode == b'e' {
        return Ok(false);
    }
    if mode == b'r' {
        return super::ready(file, std::time::Duration::ZERO);
    }
    // A signalled pipe handle does not indicate free write capacity.
    // SAFETY: file owns the handle and both outputs match their NT types.
    unsafe {
        if GetFileType(handle) != FILE_TYPE_PIPE {
            return Ok(true);
        }
        let mut info = FILE_PIPE_LOCAL_INFORMATION::default();
        let mut status = IO_STATUS_BLOCK::default();
        let result = NtQueryInformationFile(
            handle,
            &mut status,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
            FilePipeLocalInformation,
        );
        if result < 0 {
            return Err(io::Error::other(format!("pipe query failed: {result:#x}")));
        }
        Ok(info.WriteQuotaAvailable > 0)
    }
}
#[cfg(windows)]
pub(crate) fn error_text(code: i32) -> Vec<u8> {
    // SAFETY: the CRT returns a thread-local C string. Copy before the next CRT call.
    unsafe {
        let p = libc::strerror(code);
        if p.is_null() {
            return b"Unknown error".to_vec();
        }
        std::ffi::CStr::from_ptr(p).to_bytes().to_vec()
    }
}
#[cfg(unix)]
pub(crate) fn error_text(code: i32) -> Vec<u8> {
    let s = io::Error::from_raw_os_error(code).to_string();
    s.strip_suffix(&format!(" (os error {code})"))
        .unwrap_or(&s)
        .as_bytes()
        .to_vec()
}
