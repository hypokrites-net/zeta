//! Linux capability ABI version 3. pid zero selects only the calling thread.
use crate::capabilities::codec::Caps;
use std::{ffi::CString, io, os::unix::ffi::OsStrExt, path::Path};

#[repr(C)]
struct Header {
    version: u32,
    pid: i32,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Data {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

fn transfer(number: libc::c_long, data: &mut [Data; 2]) -> io::Result<()> {
    let mut header = Header {
        version: 0x20080522,
        pid: 0,
    };
    // SAFETY: both capability calls take a header and two v3 data words.
    if unsafe { libc::syscall(number, &mut header, data.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn get() -> io::Result<Caps> {
    let mut data = [Data::default(); 2];
    transfer(libc::SYS_capget, &mut data)?;
    let mut sets = [0; 3];
    for (n, d) in data.into_iter().enumerate() {
        for (dst, value) in sets
            .iter_mut()
            .zip([d.effective, d.inheritable, d.permitted])
        {
            *dst |= u64::from(value) << (32 * n);
        }
    }
    Ok(Caps(sets))
}
pub(crate) fn set(Caps([e, i, p]): Caps) -> io::Result<()> {
    let mut data = std::array::from_fn(|n| Data {
        effective: (e >> (32 * n)) as u32,
        inheritable: (i >> (32 * n)) as u32,
        permitted: (p >> (32 * n)) as u32,
    });
    transfer(libc::SYS_capset, &mut data)
}

pub(crate) fn file(path: &Path, data: Option<&[u8; 20]>) -> io::Result<Option<Caps>> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let key = c"security.capability";
    // SAFETY: both names are terminated, and lengths match the live buffers.
    unsafe {
        if let Some(bytes) = data {
            if libc::setxattr(
                path.as_ptr(),
                key.as_ptr(),
                bytes.as_ptr().cast(),
                bytes.len(),
                0,
            ) < 0
            {
                return Err(io::Error::last_os_error());
            }
            return Ok(None);
        }
        let mut bytes = [0u8; 24];
        let n = libc::getxattr(
            path.as_ptr(),
            key.as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        );
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Caps::decode(&bytes[..n as usize]).map(Some)
    }
}

#[test]
fn reads_current_thread() {
    let caps = get().unwrap();
    assert_eq!(caps.0[0] & !caps.0[2], 0);
}
