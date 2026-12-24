// Follows zsh Src/Modules/cap.c. Andrew Main's notice applies.
// See THIRD-PARTY-NOTICES.md.
use super::*;

impl Shell<'_> {
    #[cfg(windows)]
    pub(super) fn capability_builtin(
        &mut self,
        name: &'static str,
        _: &[Vec<u8>],
        _: &Descriptors,
    ) -> Result<i32> {
        // zsh's own words when it was built without libcap.
        Err(Fault {
            builtin: Some(name),
            ..Fault::error("not available on this system")
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn capability_builtin(
        &mut self,
        name: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        use codec::Caps;
        use platform::cap as native;
        let fail = |message: String| Fault {
            builtin: Some(name),
            ..Fault::error(message)
        };
        let parse = |arg: &[u8]| {
            std::str::from_utf8(arg)
                .ok()
                .and_then(|text| Caps::parse(text).ok())
                .ok_or_else(|| fail("invalid capability string".into()))
        };
        let (paths, data) = match (name, args) {
            ("cap", []) => {
                writeln!(platform::file(fds, 1)?, "{}", native::get()?.text())?;
                return Ok(0);
            }
            ("cap", [arg]) => {
                native::set(parse(arg)?)
                    .map_err(|e| fail(format!("can't change capabilities: {}", system_text(&e))))?;
                return Ok(0);
            }
            ("getcap", [_, ..]) => (args, None),
            ("setcap", [arg, paths @ ..]) if !paths.is_empty() => {
                (paths, Some(parse(arg)?.encode()?))
            }
            _ => return Err(fail("not enough arguments".into())),
        };
        let mut status = 0;
        for path in paths {
            let file = word::file_path(&self.place(), word::native(path)?);
            match native::file(&file, data.as_ref()) {
                Ok(Some(caps)) => {
                    let mut out = platform::file(fds, 1)?;
                    out.write_all(path)?;
                    writeln!(out, " {}", caps.text())?;
                }
                Ok(None) => {}
                Err(e) => {
                    let path = String::from_utf8_lossy(path);
                    let fault = fail(format!("{path}: {}", system_text(&e)));
                    self.report_at(fault, fds, self.line);
                    status = 1;
                }
            }
        }
        Ok(status)
    }
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) mod codec {
    use super::*;
    const NAMES: &[&str] = &[
        "cap_chown",
        "cap_dac_override",
        "cap_dac_read_search",
        "cap_fowner",
        "cap_fsetid",
        "cap_kill",
        "cap_setgid",
        "cap_setuid",
        "cap_setpcap",
        "cap_linux_immutable",
        "cap_net_bind_service",
        "cap_net_broadcast",
        "cap_net_admin",
        "cap_net_raw",
        "cap_ipc_lock",
        "cap_ipc_owner",
        "cap_sys_module",
        "cap_sys_rawio",
        "cap_sys_chroot",
        "cap_sys_ptrace",
        "cap_sys_pacct",
        "cap_sys_admin",
        "cap_sys_boot",
        "cap_sys_nice",
        "cap_sys_resource",
        "cap_sys_time",
        "cap_sys_tty_config",
        "cap_mknod",
        "cap_lease",
        "cap_audit_write",
        "cap_audit_control",
        "cap_setfcap",
        "cap_mac_override",
        "cap_mac_admin",
        "cap_syslog",
        "cap_wake_alarm",
        "cap_block_suspend",
        "cap_audit_read",
        "cap_perfmon",
        "cap_bpf",
        "cap_checkpoint_restore",
    ];

    // Indexed in libcap's canonical text order, effective, inheritable, permitted.
    #[derive(Default, Copy, Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Caps(pub [u64; 3]);
    impl Caps {
        pub(super) fn parse(text: &str) -> Result<Self> {
            let invalid = || Fault::error("invalid capability text");
            let mut caps = Self::default();
            for clause in text.split_ascii_whitespace() {
                let at = clause.find(['=', '+', '-']).ok_or_else(invalid)?;
                let (names, mut rest) = clause.split_at(at);
                let mut mask = 0;
                if names.eq_ignore_ascii_case("all") || names.is_empty() && rest.starts_with('=') {
                    mask = (1u64 << NAMES.len()) - 1;
                } else {
                    for name in names.split(',') {
                        let id = NAMES
                            .iter()
                            .position(|n| n.eq_ignore_ascii_case(name))
                            .or_else(|| name.parse::<usize>().ok().filter(|&n| n < 64))
                            .ok_or_else(invalid)?;
                        mask |= 1u64 << id;
                    }
                }
                while !rest.is_empty() {
                    let op = rest.as_bytes()[0];
                    rest = &rest[1..];
                    if op == b'=' {
                        for set in &mut caps.0 {
                            *set &= !mask;
                        }
                    }
                    let end = rest.find(['+', '-']).unwrap_or(rest.len());
                    if end == 0 && op != b'=' {
                        return Err(invalid());
                    }
                    for flag in rest[..end].bytes() {
                        let index = b"eip".iter().position(|&b| b == flag).ok_or_else(invalid)?;
                        if op == b'-' {
                            caps.0[index] &= !mask;
                        } else {
                            caps.0[index] |= mask;
                        }
                    }
                    rest = &rest[end..];
                }
            }
            Ok(caps)
        }
        pub(super) fn text(self) -> String {
            let mut groups = BTreeMap::<u8, Vec<String>>::new();
            for n in 0..64 {
                let mut flags = 0;
                for (i, set) in self.0.iter().enumerate() {
                    if set & (1 << n) != 0 {
                        flags |= 1 << i;
                    }
                }
                if flags != 0 {
                    groups.entry(flags).or_default().push(
                        NAMES
                            .get(n)
                            .map_or_else(|| n.to_string(), |s| s.to_string()),
                    );
                }
            }
            if groups.is_empty() {
                return "=".into();
            }
            groups
                .into_iter()
                .rev()
                .map(|(flags, names)| {
                    let letters: String = "eip"
                        .chars()
                        .enumerate()
                        .filter_map(|(i, c)| (flags & (1 << i) != 0).then_some(c))
                        .collect();
                    format!("{}={letters}", names.join(","))
                })
                .collect::<Vec<_>>()
                .join(" ")
        }
        pub(super) fn encode(self) -> Result<[u8; 20]> {
            let [e, i, p] = self.0;
            if e != 0 && e != (p | i) {
                return Err(Fault::error(
                    "file effective set must be empty or the union of permitted and inheritable",
                ));
            }
            let mut bytes = [0; 20];
            for (dst, n) in bytes.as_chunks_mut::<4>().0.iter_mut().zip([
                0x02000000 | u32::from(e != 0),
                p as u32,
                i as u32,
                (p >> 32) as u32,
                (i >> 32) as u32,
            ]) {
                dst.copy_from_slice(&n.to_le_bytes());
            }
            Ok(bytes)
        }
        pub(crate) fn decode(bytes: &[u8]) -> io::Result<Self> {
            let invalid =
                || io::Error::new(io::ErrorKind::InvalidData, "invalid security.capability");
            let mut words = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_le_bytes(*b));
            let magic = words.next().ok_or_else(invalid)?;
            let count = match (magic & !1, bytes.len()) {
                (0x01000000, 12) => 1,
                (0x02000000, 20) | (0x03000000, 24) => 2,
                _ => return Err(invalid()),
            };
            let (mut p, mut i) = (0, 0);
            for n in 0..count {
                p |= u64::from(words.next().unwrap()) << (32 * n);
                i |= u64::from(words.next().unwrap()) << (32 * n);
            }
            Ok(Self([if magic & 1 != 0 { p | i } else { 0 }, i, p]))
        }
    }

    #[test]
    fn capability_text_and_xattr() {
        let caps = Caps::parse("cap_chown,cap_bpf=ep cap_chown+i").unwrap();
        assert_eq!(caps.text(), "cap_chown=eip cap_bpf=ep");
        let bytes = caps.encode().unwrap();
        assert_eq!(&bytes[..4], &[1, 0, 0, 2]);
        assert_eq!(bytes[12], 128);
        assert_eq!(Caps::decode(&bytes).unwrap(), caps);
        assert!(Caps::decode(&bytes[..16]).is_err());
        assert!(Caps::parse("cap_missing=p").is_err());
        assert!(Caps::parse("cap_kill=e").unwrap().encode().is_err());
        assert_eq!(Caps::parse("all=p all-p").unwrap().text(), "=");
    }
}

#[cfg(test)]
mod tests {
    use super::codec::Caps;
    use std::io::ErrorKind;

    #[test]
    fn canonical_capability_name_table_entries() {
        let names = [
            "cap_chown",
            "cap_dac_override",
            "cap_dac_read_search",
            "cap_fowner",
            "cap_fsetid",
            "cap_kill",
            "cap_setgid",
            "cap_setuid",
            "cap_setpcap",
            "cap_linux_immutable",
            "cap_net_bind_service",
            "cap_net_broadcast",
            "cap_net_admin",
            "cap_net_raw",
            "cap_ipc_lock",
            "cap_ipc_owner",
            "cap_sys_module",
            "cap_sys_rawio",
            "cap_sys_chroot",
            "cap_sys_ptrace",
            "cap_sys_pacct",
            "cap_sys_admin",
            "cap_sys_boot",
            "cap_sys_nice",
            "cap_sys_resource",
            "cap_sys_time",
            "cap_sys_tty_config",
            "cap_mknod",
            "cap_lease",
            "cap_audit_write",
            "cap_audit_control",
            "cap_setfcap",
            "cap_mac_override",
            "cap_mac_admin",
            "cap_syslog",
            "cap_wake_alarm",
            "cap_block_suspend",
            "cap_audit_read",
            "cap_perfmon",
            "cap_bpf",
            "cap_checkpoint_restore",
        ];
        for (index, name) in names.iter().enumerate() {
            let parsed = Caps::parse(&format!("{name}=p")).unwrap();
            assert_eq!(parsed.0[2], 1u64 << index, "{name}");
            assert_eq!(parsed.text(), format!("{name}=p"));
        }
        assert_eq!(
            Caps::parse("unrecognized=p").unwrap_err().message,
            "invalid capability text"
        );
        assert_eq!(Caps::parse("").unwrap(), Caps([0, 0, 0]));
    }

    #[test]
    fn parse_operations_and_boundaries() {
        assert_eq!(Caps::parse("").unwrap(), Caps([0, 0, 0]));
        assert_eq!(Caps::parse("  =  ").unwrap().text(), "=");
        assert_eq!(
            Caps::parse("CAP_CHOWN,63=ep cap_chown+i 63-e").unwrap(),
            Caps([1, 1, 1 | (1u64 << 63)])
        );
        assert_eq!(
            Caps::parse("all=p cap_kill-p").unwrap().0[2],
            ((1u64 << 41) - 1) & !(1 << 5)
        );
        for input in [
            "cap_chown",
            "cap_chown=q",
            "64=p",
            "-1=p",
            "cap_chown,=p",
            "cap_kill+p-",
            "cap_kill==p",
        ] {
            assert!(Caps::parse(input).is_err(), "accepted {input:?}");
        }
    }

    #[test]
    fn text_round_trips_distinct_sets() {
        for caps in [
            Caps([0, 0, 0]),
            Caps([1, 2, 4]),
            Caps([u64::MAX, 1 << 63, 1 << 40]),
            Caps([3, 3, 3]),
        ] {
            assert_eq!(Caps::parse(&caps.text()).unwrap(), caps);
        }
    }

    #[test]
    fn xattr_versions_and_invalid_inputs() {
        let v1 = [1, 0, 0, 1, 5, 0, 0, 0, 2, 0, 0, 0];
        assert_eq!(Caps::decode(&v1).unwrap(), Caps([7, 2, 5]));
        let caps = Caps([0, 1u64 << 63, 0x1234_5678_9abc_def0]);
        let v2 = caps.encode().unwrap();
        assert_eq!(Caps::decode(&v2).unwrap(), caps);
        let mut v3 = v2.to_vec();
        v3[3] = 3;
        v3.extend_from_slice(&123u32.to_le_bytes());
        assert_eq!(Caps::decode(&v3).unwrap(), caps);
        for bytes in [
            &[][..],
            &v1[..11],
            &v2[..19],
            &[2, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..],
        ] {
            assert_eq!(
                Caps::decode(bytes).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
        assert!(Caps([1, 2, 4]).encode().is_err());
        assert_eq!(
            Caps([6, 2, 4])
                .encode()
                .and_then(|b| Caps::decode(&b).map_err(Into::into))
                .unwrap(),
            Caps([6, 2, 4])
        );
    }
}
