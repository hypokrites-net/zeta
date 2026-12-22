//! Keep socket handles in the same descriptor map as redirected files.
use std::{fs::File, io, path::Path};

#[cfg(unix)]
pub(crate) use super::ready;
#[cfg(unix)]
pub(crate) fn file(socket: impl Into<std::os::fd::OwnedFd>) -> File {
    File::from(socket.into())
}
#[cfg(unix)]
pub(crate) fn local(path: &Path, listen: bool) -> io::Result<File> {
    use std::os::unix::net::{UnixListener, UnixStream};
    if listen {
        UnixListener::bind(path).map(file)
    } else {
        UnixStream::connect(path).map(file)
    }
}
#[cfg(unix)]
pub(crate) fn accept(listener: &File, poll: bool) -> io::Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    if poll && !super::ready(listener, std::time::Duration::ZERO)? {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    // SAFETY: no peer address requested. A successful accept returns a fresh fd.
    let fd = unsafe {
        libc::accept(
            listener.as_raw_fd(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let stream = unsafe { File::from_raw_fd(fd) };
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(stream)
}
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, FromRawSocket, IntoRawSocket, OwnedSocket};
#[cfg(windows)]
use windows_sys::Win32::Networking::WinSock as ws;

#[cfg(windows)]
pub(crate) fn file(socket: impl IntoRawSocket) -> File {
    // Winsock IFS sockets are kernel handles supporting ReadFile and WriteFile.
    // Transfer ownership exactly once to the descriptor map.
    unsafe { File::from_raw_handle(socket.into_raw_socket() as _) }
}
#[cfg(windows)]
fn error() -> io::Error {
    io::Error::from_raw_os_error(unsafe { ws::WSAGetLastError() })
}

#[cfg(windows)]
pub(crate) fn local(path: &Path, listening: bool) -> io::Result<File> {
    let path = path.to_str().ok_or(io::ErrorKind::InvalidInput)?.as_bytes();
    let mut addr = ws::SOCKADDR_UN {
        sun_family: ws::AF_UNIX,
        sun_path: [0; 108],
    };
    if path.len() >= addr.sun_path.len() || path.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for (dst, &src) in addr.sun_path.iter_mut().zip(path) {
        *dst = src as _;
    }
    open(
        ws::AF_UNIX,
        std::ptr::from_ref(&addr).cast(),
        std::mem::size_of_val(&addr) as i32,
        listening,
    )
    .map(file)
}

#[cfg(unix)]
pub(crate) fn tcp(host: &str, port: u16, listen: bool) -> io::Result<std::net::TcpStream> {
    if listen {
        let l = std::net::TcpListener::bind((host, port))?;
        Ok(std::net::TcpStream::from(std::os::fd::OwnedFd::from(l)))
    } else {
        std::net::TcpStream::connect((host, port))
    }
}
#[cfg(windows)]
pub(crate) fn tcp(host: &str, port: u16, listen: bool) -> io::Result<std::net::TcpStream> {
    use std::net::{SocketAddr, ToSocketAddrs};
    let mut last = io::ErrorKind::AddrNotAvailable.into();
    for addr in (host, port).to_socket_addrs()? {
        let result = match addr {
            SocketAddr::V4(a) => {
                let addr = ws::SOCKADDR_IN {
                    sin_family: ws::AF_INET,
                    sin_port: port.to_be(),
                    sin_addr: ws::IN_ADDR {
                        S_un: ws::IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(a.ip().octets()),
                        },
                    },
                    sin_zero: [0; 8],
                };
                open(
                    ws::AF_INET,
                    std::ptr::from_ref(&addr).cast(),
                    std::mem::size_of_val(&addr) as i32,
                    listen,
                )
            }
            SocketAddr::V6(a) => {
                let addr = ws::SOCKADDR_IN6 {
                    sin6_family: ws::AF_INET6,
                    sin6_port: port.to_be(),
                    sin6_flowinfo: a.flowinfo(),
                    sin6_addr: ws::IN6_ADDR {
                        u: ws::IN6_ADDR_0 {
                            Byte: a.ip().octets(),
                        },
                    },
                    Anonymous: ws::SOCKADDR_IN6_0 {
                        sin6_scope_id: a.scope_id(),
                    },
                };
                open(
                    ws::AF_INET6,
                    std::ptr::from_ref(&addr).cast(),
                    std::mem::size_of_val(&addr) as i32,
                    listen,
                )
            }
        };
        match result {
            Ok(s) => return Ok(s.into()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

// File uses synchronous I/O. Do not request WSA_FLAG_OVERLAPPED.
#[cfg(windows)]
fn open(
    family: u16,
    ptr: *const ws::SOCKADDR,
    len: i32,
    listening: bool,
) -> io::Result<OwnedSocket> {
    // Keep Winsock initialized for the lifetime of the process, including
    // when a local socket precedes the first std::net operation.
    static INIT: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    let status = *INIT.get_or_init(|| unsafe { ws::WSAStartup(0x202, &mut std::mem::zeroed()) });
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status));
    }
    // SAFETY: addr is initialized and lives through both synchronous calls.
    unsafe {
        let raw = ws::WSASocketW(
            family.into(),
            ws::SOCK_STREAM,
            0,
            std::ptr::null(),
            0,
            ws::WSA_FLAG_NO_HANDLE_INHERIT,
        );
        if raw == ws::INVALID_SOCKET {
            return Err(error());
        }
        let socket = OwnedSocket::from_raw_socket(raw as _);

        let rc = if listening {
            if ws::bind(raw, ptr, len) != 0 {
                return Err(error());
            }
            ws::listen(raw, 128)
        } else {
            ws::connect(raw, ptr, len)
        };
        if rc != 0 {
            return Err(error());
        }
        Ok(socket)
    }
}
#[cfg(windows)]
pub(crate) fn ready(file: &File, timeout: std::time::Duration) -> io::Result<bool> {
    let mut p = ws::WSAPOLLFD {
        fd: file.as_raw_handle() as usize,
        events: ws::POLLRDNORM,
        revents: 0,
    };
    // SAFETY: the single poll record and its handle are live throughout the wait.
    match unsafe { ws::WSAPoll(&mut p, 1, timeout.as_millis().min(i32::MAX as u128) as i32) } {
        -1 => Err(error()),
        n => Ok(n > 0),
    }
}
#[cfg(windows)]
pub(crate) fn accept(listener: &File, poll: bool) -> io::Result<File> {
    let raw = listener.as_raw_handle() as usize;
    // SAFETY: listener remains borrowed and accept returns a new owned socket.
    unsafe {
        if poll {
            let mut p = ws::WSAPOLLFD {
                fd: raw,
                events: ws::POLLRDNORM,
                revents: 0,
            };
            match ws::WSAPoll(&mut p, 1, 0) {
                -1 => return Err(error()),
                0 => return Err(io::ErrorKind::WouldBlock.into()),
                _ => {}
            }
        }
        let s = ws::accept(raw, std::ptr::null_mut(), std::ptr::null_mut());
        if s == ws::INVALID_SOCKET {
            return Err(error());
        }
        Ok(file(OwnedSocket::from_raw_socket(s as _)))
    }
}

pub(crate) fn listen_tcp(
    ip: std::net::Ipv4Addr,
    port: u16,
    reuse: bool,
    interface: Option<&str>,
) -> io::Result<std::net::TcpStream> {
    #[cfg(target_os = "linux")]
    if reuse || interface.is_some() {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // These options must be applied before bind. Keep the socket owned
        // through all failure paths, including an unknown interface.
        // SAFETY: socket returns a new descriptor on success.
        let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: raw is a new descriptor with no other owner.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let option = |key, bytes: &[u8]| {
            // SAFETY: the value points to a live slice of the specified length.
            if unsafe {
                libc::setsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    key,
                    bytes.as_ptr().cast(),
                    bytes.len() as _,
                )
            } < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        };
        if reuse {
            option(libc::SO_REUSEADDR, &1i32.to_ne_bytes())?;
        }
        if let Some(name) = interface {
            option(libc::SO_BINDTODEVICE, name.as_bytes()).map_err(|e| {
                io::Error::new(e.kind(), format!("could not bind to interface {name}: {e}"))
            })?;
        }
        let addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as _,
            sin_port: port.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_ne_bytes(ip.octets()),
            },
            sin_zero: [0; 8],
        };
        // SAFETY: addr is initialized for AF_INET and fd stays open.
        if unsafe {
            libc::bind(
                raw,
                std::ptr::from_ref(&addr).cast(),
                std::mem::size_of_val(&addr) as _,
            )
        } < 0
            || unsafe { libc::listen(raw, 128) } < 0
        {
            return Err(io::Error::last_os_error());
        }
        return Ok(fd.into());
    }
    #[cfg(not(target_os = "linux"))]
    if interface.is_some() || reuse {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            if interface.is_some() {
                "SO_BINDTODEVICE not available"
            } else {
                "SO_REUSEADDR not available"
            },
        ));
    }
    tcp(&ip.to_string(), port, true)
}

pub(crate) fn shutdown_write(f: &File) -> io::Result<()> {
    socket_ref(f)?.shutdown(std::net::Shutdown::Write)
}

#[cfg(unix)]
fn socket_ref(f: &File) -> io::Result<std::net::TcpStream> {
    Ok(std::os::fd::OwnedFd::from(f.try_clone()?).into())
}
#[cfg(windows)]
fn socket_ref(f: &File) -> io::Result<std::mem::ManuallyDrop<std::net::TcpStream>> {
    // SAFETY: callers borrow a live socket and must not close its handle.
    Ok(unsafe {
        std::mem::ManuallyDrop::new(std::net::TcpStream::from_raw_socket(f.as_raw_handle() as _))
    })
}

pub(crate) fn addresses(f: &File) -> io::Result<(std::net::SocketAddr, std::net::SocketAddr)> {
    let stream = socket_ref(f)?;
    Ok((stream.local_addr()?, stream.peer_addr()?))
}

// Restore the terminal even when a password read fails.
pub(crate) struct EchoGuard<'a> {
    file: &'a File,
    #[cfg(unix)]
    mode: libc::termios,
    #[cfg(windows)]
    mode: u32,
}
pub(crate) fn hide_echo(file: &File) -> io::Result<Option<EchoGuard<'_>>> {
    use std::io::IsTerminal;
    if !file.is_terminal() {
        return Ok(None);
    }
    // SAFETY: file is a borrowed terminal and the mode buffers are valid.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT, GetConsoleMode, SetConsoleMode,
        };
        let mut mode = 0;
        if GetConsoleMode(file.as_raw_handle(), &mut mode) == 0
            || SetConsoleMode(file.as_raw_handle(), mode & !ENABLE_ECHO_INPUT) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(EchoGuard { file, mode }))
    }
    #[cfg(unix)]
    unsafe {
        use std::os::fd::AsRawFd;
        let mut mode = std::mem::zeroed();
        if libc::tcgetattr(file.as_raw_fd(), &mut mode) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut hidden = mode;
        hidden.c_lflag &= !libc::ECHO;
        if libc::tcsetattr(file.as_raw_fd(), libc::TCSANOW, &hidden) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(EchoGuard { file, mode }))
    }
}
impl Drop for EchoGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: guard retains the original terminal and saved mode.
        unsafe {
            #[cfg(windows)]
            windows_sys::Win32::System::Console::SetConsoleMode(
                self.file.as_raw_handle(),
                self.mode,
            );
            #[cfg(unix)]
            libc::tcsetattr(
                std::os::fd::AsRawFd::as_raw_fd(self.file),
                libc::TCSANOW,
                &self.mode,
            );
        }
    }
}
