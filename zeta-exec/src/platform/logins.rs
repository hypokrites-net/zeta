// Login records for zsh/watch. Linux reads the on-disk utmp table.
// Windows has no utmp and reports that explicitly. This file is original.
// See THIRD-PARTY-NOTICES.md.
#[cfg(test)]
use std::sync::{Arc, Mutex};

/// One logged-in session. `line` is the tty name as stored, including a
/// `tty` prefix. `time` is seconds since the epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoginRecord {
    pub user: Vec<u8>,
    pub line: Vec<u8>,
    pub host: Vec<u8>,
    pub time: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LoginError {
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Unsupported,
    /// Linux utmp failures. Windows still matches this arm.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Failed(String),
}

pub(crate) trait LoginSource: Send + Sync {
    fn records(&self) -> Result<Vec<LoginRecord>, LoginError>;
}

pub(crate) fn host_logins() -> Result<Vec<LoginRecord>, LoginError> {
    #[cfg(target_os = "linux")]
    {
        read_utmp()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(LoginError::Unsupported)
    }
}

#[cfg(target_os = "linux")]
fn read_utmp() -> Result<Vec<LoginRecord>, LoginError> {
    let mut missing = None;
    for path in ["/var/run/utmp", "/run/utmp", "/var/log/utmp"] {
        match std::fs::read(path) {
            Ok(bytes) => return parse_linux_utmp(&bytes).map_err(LoginError::Failed),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => missing = Some(err),
            Err(err) => return Err(LoginError::Failed(err.to_string())),
        }
    }
    Err(LoginError::Failed(missing.map_or_else(
        || "utmp not found".into(),
        |err| err.to_string(),
    )))
}

/// Glibc's on-disk `struct utmp`: 384 bytes, little-endian, 32-bit timeval.
/// `USER_PROCESS` (7) entries are the logged-in sessions.
#[cfg(any(test, target_os = "linux"))]
pub(crate) fn parse_linux_utmp(bytes: &[u8]) -> Result<Vec<LoginRecord>, String> {
    const SIZE: usize = 384;
    const USER_PROCESS: u16 = 7;
    if !bytes.len().is_multiple_of(SIZE) {
        return Err("truncated utmp record".into());
    }
    let mut out = Vec::new();
    for rec in bytes.chunks(SIZE) {
        let kind = u16::from_le_bytes([rec[0], rec[1]]);
        if kind != USER_PROCESS {
            continue;
        }
        let user = c_field(&rec[44..76]);
        if user.is_empty() {
            continue;
        }
        let secs = i32::from_le_bytes(rec[340..344].try_into().unwrap());
        out.push(LoginRecord {
            user,
            line: c_field(&rec[8..40]),
            host: c_field(&rec[76..332]),
            time: i64::from(secs),
        });
    }
    Ok(out)
}

#[cfg(any(test, target_os = "linux"))]
fn c_field(buf: &[u8]) -> Vec<u8> {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    buf[..end].to_vec()
}

#[cfg(test)]
pub(crate) struct FixtureLogins {
    inner: Mutex<Result<Vec<LoginRecord>, LoginError>>,
}

#[cfg(test)]
impl FixtureLogins {
    pub(crate) fn ready(records: Vec<LoginRecord>) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Ok(records)),
        })
    }

    pub(crate) fn unsupported() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Err(LoginError::Unsupported)),
        })
    }

    pub(crate) fn set(&self, records: Vec<LoginRecord>) {
        *self.inner.lock().unwrap() = Ok(records);
    }
}

#[cfg(test)]
impl LoginSource for FixtureLogins {
    fn records(&self) -> Result<Vec<LoginRecord>, LoginError> {
        self.inner.lock().unwrap().clone()
    }
}

#[cfg(test)]
pub(crate) fn linux_utmp_record(
    kind: u16,
    user: &[u8],
    line: &[u8],
    host: &[u8],
    secs: i32,
) -> [u8; 384] {
    let mut rec = [0u8; 384];
    rec[..2].copy_from_slice(&kind.to_le_bytes());
    write_field(&mut rec[8..40], line);
    write_field(&mut rec[44..76], user);
    write_field(&mut rec[76..332], host);
    rec[340..344].copy_from_slice(&secs.to_le_bytes());
    rec
}

#[cfg(test)]
fn write_field(dest: &mut [u8], value: &[u8]) {
    let n = value.len().min(dest.len());
    dest[..n].copy_from_slice(&value[..n]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_utmp_keeps_user_processes_and_rejects_a_partial_record() {
        let alice = linux_utmp_record(7, b"alice", b"pts/1", b"desk.example", 1_700_000_000);
        let dead = linux_utmp_record(8, b"alice", b"pts/1", b"desk.example", 1);
        let bob = linux_utmp_record(7, b"bob", b"tty2", b"10.0.0.8", 42);
        let mut bytes = Vec::new();
        bytes.extend(alice);
        bytes.extend(dead);
        bytes.extend(bob);
        let rows = parse_linux_utmp(&bytes).unwrap();
        assert_eq!(
            rows,
            vec![
                LoginRecord {
                    user: b"alice".to_vec(),
                    line: b"pts/1".to_vec(),
                    host: b"desk.example".to_vec(),
                    time: 1_700_000_000,
                },
                LoginRecord {
                    user: b"bob".to_vec(),
                    line: b"tty2".to_vec(),
                    host: b"10.0.0.8".to_vec(),
                    time: 42,
                },
            ]
        );
        assert!(parse_linux_utmp(&[0, 1, 2]).is_err());
        assert!(parse_linux_utmp(&[]).unwrap().is_empty());
    }

    #[test]
    fn linux_utmp_handles_empty_user_and_exact_width_fields() {
        let empty_user = linux_utmp_record(7, b"", b"tty9", b"remote", -7);
        let user = [b'x'; 32];
        let line = [b'y'; 32];
        let host = [b'z'; 256];
        let full = linux_utmp_record(7, &user, &line, &host, i32::MIN);
        let mut bytes = Vec::new();
        bytes.extend(empty_user);
        bytes.extend(full);
        let rows = parse_linux_utmp(&bytes).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].user, user);
        assert_eq!(rows[0].line, line);
        assert_eq!(rows[0].host, host);
        assert_eq!(rows[0].time, i64::from(i32::MIN));
    }

    #[test]
    fn c_field_stops_at_first_nul_and_preserves_bytes_without_one() {
        assert_eq!(c_field(&[0xff, b'a', 0, b'b']), vec![0xff, b'a']);
        assert_eq!(c_field(b"123"), b"123");
        assert!(c_field(&[]).is_empty());
    }

    #[test]
    fn fixture_logins_clones_records_and_replaces_them() {
        let first = LoginRecord {
            user: b"one".to_vec(),
            line: b"tty1".to_vec(),
            host: b"h1".to_vec(),
            time: 11,
        };
        let second = LoginRecord {
            user: b"two".to_vec(),
            line: b"pts/4".to_vec(),
            host: b"h2".to_vec(),
            time: 22,
        };
        let fixture = FixtureLogins::ready(vec![first.clone()]);
        assert_eq!(fixture.records(), Ok(vec![first]));
        fixture.set(vec![second.clone()]);
        assert_eq!(fixture.records(), Ok(vec![second]));
        assert_eq!(
            FixtureLogins::unsupported().records(),
            Err(LoginError::Unsupported)
        );
    }
}
