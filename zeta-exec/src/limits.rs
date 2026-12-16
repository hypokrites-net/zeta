// Linux resource limits follow Src/Builtins/rlimits.c.
// Copyright (c) 1992-1997 Paul Falstad. See LICENSE.md.
use super::*;
#[cfg(target_os = "linux")]
use std::{ffi::OsString, os::unix::process::CommandExt, process::Command};

#[cfg(target_os = "linux")]
const INFINITY: u64 = libc::RLIM_INFINITY;
#[cfg(windows)]
const INFINITY: u64 = u64::MAX;
struct Resource {
    id: u32,
    flag: char,
    name: &'static str,
    unit: u64,
    description: &'static str,
}
macro_rules! resources {
    ($(($id:ident, $flag:literal, $name:literal, $unit:literal, $desc:literal)),+ $(,)?) => {
        #[cfg(windows)]
        #[allow(non_camel_case_types)]
        #[repr(u32)]
        pub(crate) enum Id { $($id),+ }
        const RESOURCES: &[Resource] = &[$(Resource {
            #[cfg(windows)]
            id: Id::$id as u32,
            #[cfg(target_os="linux")]
            id: libc::$id,
            flag: $flag, name: $name, unit: $unit, description: $desc
        }),+];
    };
}
resources![
    (RLIMIT_CPU, 't', "cputime", 1, "cpu time (seconds)"),
    (RLIMIT_FSIZE, 'f', "filesize", 512, "file size (blocks)"),
    (RLIMIT_DATA, 'd', "datasize", 1024, "data seg size (kbytes)"),
    (RLIMIT_STACK, 's', "stacksize", 1024, "stack size (kbytes)"),
    (
        RLIMIT_CORE,
        'c',
        "coredumpsize",
        512,
        "core file size (blocks)"
    ),
    (
        RLIMIT_RSS,
        'm',
        "resident",
        1024,
        "resident set size (kbytes)"
    ),
    (RLIMIT_NPROC, 'u', "maxproc", 1, "processes"),
    (RLIMIT_NOFILE, 'n', "descriptors", 1, "file descriptors"),
    (
        RLIMIT_MEMLOCK,
        'l',
        "memorylocked",
        1024,
        "locked-in-memory size (kbytes)"
    ),
    (
        RLIMIT_AS,
        'v',
        "addressspace",
        1024,
        "address space (kbytes)"
    ),
    (RLIMIT_LOCKS, 'x', "maxfilelocks", 1, "file locks"),
    (RLIMIT_SIGPENDING, 'i', "sigpending", 1, "pending signals"),
    (
        RLIMIT_MSGQUEUE,
        'q',
        "msgqueue",
        1,
        "bytes in POSIX msg queues"
    ),
    (RLIMIT_NICE, 'e', "nice", 1, "max nice"),
    (RLIMIT_RTPRIO, 'r', "rt_priority", 1, "max rt priority"),
    (
        RLIMIT_RTTIME,
        'N',
        "rt_time",
        1,
        "rt cpu time (microseconds)"
    ),
];

#[cfg(target_os = "linux")]
pub fn limited_exec(args: &[OsString]) -> io::Error {
    let invalid = || io::Error::other("invalid limited exec arguments");
    let [limits, path, name, argv @ ..] = args else {
        return invalid();
    };
    for limit in limits.to_str().unwrap_or("").split(';') {
        let mut fields = limit.split(',');
        let (Some(id), Some(soft), Some(hard), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return invalid();
        };
        let (Ok(id), Ok(soft), Ok(hard)) = (id.parse(), soft.parse(), hard.parse()) else {
            return invalid();
        };
        if let Err(e) = platform::set_limit(id, [soft, hard]) {
            return e;
        }
    }
    Command::new(path).arg0(name).args(argv).exec()
}

impl Resource {
    fn supported(&self) -> bool {
        cfg!(target_os = "linux") || matches!(self.flag, 't' | 'u' | 'v')
    }
    fn check(&self) -> Result<()> {
        if self.supported() {
            Ok(())
        } else {
            Err(Fault::error(format!(
                "{}: not supported on this platform",
                self.name
            )))
        }
    }
    fn by_name(name: &str) -> Result<&'static Self> {
        if let Ok(id) = name.parse::<u32>() {
            return RESOURCES
                .iter()
                .find(|r| r.id == id)
                .ok_or_else(|| Fault::error(format!("no such resource: {name}")));
        }
        let mut found = RESOURCES.iter().filter(|r| r.name.starts_with(name));
        let r = found
            .next()
            .ok_or_else(|| Fault::error(format!("no such resource: {name}")))?;
        if found.next().is_some() {
            return Err(Fault::error(format!(
                "ambiguous resource specification: {name}"
            )));
        }
        Ok(r)
    }
    fn display(&self, value: u64, ulimit: bool) -> String {
        if value == INFINITY {
            return "unlimited".into();
        }
        if ulimit {
            return (value / self.unit).to_string();
        }
        match self.flag {
            't' => format!("{}:{:02}:{:02}", value / 3600, value / 60 % 60, value % 60),
            'N' => format!("{value}us"),
            _ if self.unit == 1 => value.to_string(),
            _ if value >= 1024 * 1024 => format!("{}MB", value / (1024 * 1024)),
            _ => format!("{}kB", value / 1024),
        }
    }
    fn parse(&self, value: &str, ulimit: bool) -> Result<u64> {
        let (value, scale) = if ulimit {
            (value, self.unit)
        } else {
            if self.flag == 't'
                && let Some((minutes, seconds)) = value.split_once(':')
            {
                return minutes
                    .parse::<u64>()
                    .ok()
                    .and_then(|n| n.checked_mul(60))
                    .and_then(|n| n.checked_add(seconds.parse().ok()?))
                    .ok_or_else(|| Fault::error(format!("invalid number: {value}")));
            }
            let digits = value.bytes().take_while(u8::is_ascii_digit).count();
            let (n, unit) = value.split_at(digits);
            let scale = match (self.flag, unit.to_ascii_lowercase().as_str()) {
                ('t', "h") => 3600,
                ('t', "m") => 60,
                ('t' | 'N', "") => 1,
                (_, "" | "k") if self.unit > 1 => 1024,
                (_, "m") if self.unit > 1 => 1024 * 1024,
                (_, "g") if self.unit > 1 => 1024 * 1024 * 1024,
                (_, "") => 1,
                _ => return Err(Fault::error(format!("unknown scaling factor: {unit}"))),
            };
            (n, scale)
        };
        value
            .parse::<u64>()
            .ok()
            .and_then(|n| n.checked_mul(scale))
            .ok_or_else(|| Fault::error(format!("invalid number: {value}")))
    }
}

impl Shell<'_> {
    fn limit_pair(&self, r: &Resource) -> Result<[u64; 2]> {
        r.check()?;
        if let Some(pair) = self.environment.limits.get(&r.id) {
            return Ok(*pair);
        }
        Ok(platform::get_limit(r.id)?)
    }
    fn change_limit(
        &mut self,
        r: &Resource,
        value: &str,
        hard: bool,
        soft: bool,
        ulimit: bool,
    ) -> Result<()> {
        let [old_soft, old_hard] = self.limit_pair(r)?;
        let value = match value {
            "unlimited" if hard => INFINITY,
            "unlimited" | "hard" => old_hard,
            _ => r.parse(value, ulimit)?,
        };
        let mut maximum = if hard { value } else { old_hard };
        if value > old_hard && (hard || ulimit) {
            if value > platform::get_limit(r.id)?[1] && platform::identity("EUID") != 0 {
                return Err(Fault::error(if hard {
                    "can't raise hard limits"
                } else {
                    "value exceeds hard limit"
                }));
            }
            maximum = value;
        }
        let current = if soft || !hard {
            value
        } else {
            old_soft.min(maximum)
        };
        if current > maximum {
            return Err(Fault::error("limit exceeds hard limit"));
        }
        #[cfg(windows)]
        platform::validate_limit(r.id, value)?;
        #[cfg(target_os = "linux")]
        {
            self.environment.limit_worker = self.worker.clone();
        }
        self.environment.limits.insert(r.id, [current, maximum]);
        Ok(())
    }
    pub(super) fn resource_builtin(
        &mut self,
        name: &str,
        argv: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let args = argv
            .iter()
            .map(|s| std::str::from_utf8(s).map_err(|_| Fault::error("invalid argument")))
            .collect::<Result<Vec<_>>>()?;
        let ulimit = name == "ulimit";
        let mut args = args.into_iter().peekable();
        let (mut hard, mut soft, mut all) = (false, false, false);
        let mut selected = BTreeMap::new();
        if ulimit {
            let default = Resource::by_name("filesize")?;
            while args.peek().is_some() {
                let mut resource = None;
                if let Some(word) = args.next_if(|w| w.starts_with('-')) {
                    let mut flags = word[1..].chars();
                    if flags.as_str().is_empty() {
                        return Err(Fault::error("missing option letter"));
                    }
                    while let Some(f) = flags.next() {
                        match f {
                            'a' => {
                                all = true;
                                continue;
                            }
                            'H' => {
                                hard = true;
                                continue;
                            }
                            'S' => {
                                soft = true;
                                continue;
                            }
                            _ => {}
                        }
                        let r = if f == 'N' {
                            let num = if flags.as_str().is_empty() {
                                args.next()
                                    .ok_or_else(|| Fault::error("number required after -N"))?
                            } else {
                                flags.as_str()
                            };
                            if num.parse::<u32>().is_err() {
                                return Err(Fault::error(format!("invalid number: {num}")));
                            }
                            let r = Resource::by_name(num)?;
                            flags = "".chars();
                            r
                        } else {
                            RESOURCES
                                .iter()
                                .find(|r| r.flag == f)
                                .ok_or_else(|| Fault::error(format!("bad option: -{f}")))?
                        };
                        if let Some(last) = resource.replace(r) {
                            selected.insert(last.id, last);
                        }
                    }
                }
                if all && (resource.is_some() || !selected.is_empty()) {
                    return Err(Fault::error("no limits allowed with -a"));
                }
                if let Some(value) = args.next_if(|w| !w.starts_with('-')) {
                    if all {
                        return Err(Fault::error("no arguments allowed after -a"));
                    }
                    self.change_limit(resource.unwrap_or(default), value, hard, soft, true)?;
                } else if let Some(r) = resource {
                    selected.insert(r.id, r);
                } else if args.peek().is_none() && selected.is_empty() && !all {
                    selected.insert(default.id, default);
                }
            }
            if argv.is_empty() {
                selected.insert(default.id, default);
            }
        } else {
            if let Some(flag) = args.next_if(|w| w.starts_with('-')) {
                if !flag[1..].chars().all(|c| matches!(c, 'h' | 's')) {
                    return Err(Fault::error(format!("bad option: {flag}")));
                }
                hard = flag.contains('h');
                if name == "limit" && flag.contains('s') && args.peek().is_none() {
                    // Our shell's effective limits live in its Runtime. Child
                    // launches already apply them before executing the target.
                    return Ok(0);
                }
            }
            all = args.peek().is_none();
            while let Some(name_arg) = args.next() {
                let r = Resource::by_name(name_arg)?;
                if name == "limit"
                    && let Some(value) = args.next()
                {
                    self.change_limit(r, value, hard, !hard, false)?;
                } else {
                    selected.insert(r.id, r);
                }
            }
        }
        if all {
            selected.extend(
                RESOURCES
                    .iter()
                    .filter(|r| r.supported())
                    .map(|r| (r.id, r)),
            );
        }
        for r in selected.values() {
            r.check()?;
        }
        let heading = selected.len() > 1;
        let mut out = platform::file(fds, 1)?;
        for r in selected.values() {
            if name == "unlimit" {
                self.change_limit(r, "unlimited", hard, !hard, false)?;
                continue;
            }
            if !ulimit {
                write!(out, "{:<16}", r.name)?;
            } else if heading && r.flag == 'N' {
                write!(out, "-N {:2}: {:<29}", r.id, r.description)?;
            } else if heading {
                write!(out, "-{}: {:<32}", r.flag, r.description)?;
            }
            writeln!(
                out,
                "{}",
                r.display(self.limit_pair(r)?[usize::from(hard)], ulimit)
            )?;
        }
        Ok(0)
    }
}

impl Shell<'_> {
    pub(super) fn umask(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let symbolic = args.first().is_some_and(|v| v == b"-S");
        let args = &args[usize::from(symbolic)..];
        let args = match args {
            [dash, rest @ ..] if dash == b"--" => rest,
            _ => args,
        };
        let current = || match self.environment.creation_mask {
            Some(mask) => Ok(mask),
            None => platform::inherited_mask(),
        };
        match args {
            [] => {
                let mask = current()?;
                let mut out = platform::file(fds, 1)?;
                if symbolic {
                    for (class, shift) in [('u', 6), ('g', 3), ('o', 0)] {
                        if shift != 6 {
                            write!(out, ",")?;
                        }
                        write!(out, "{class}=")?;
                        for (bit, c) in [(4, 'r'), (2, 'w'), (1, 'x')] {
                            if mask & (bit << shift) == 0 {
                                write!(out, "{c}")?;
                            }
                        }
                    }
                    writeln!(out)?;
                } else {
                    writeln!(
                        out,
                        "{mask:0width$o}",
                        width = if mask & 0o700 != 0 { 4 } else { 3 }
                    )?;
                }
            }
            [arg] if arg.first().is_some_and(u8::is_ascii_digit) => {
                let mask = std::str::from_utf8(arg)
                    .ok()
                    .and_then(|s| u32::from_str_radix(s, 8).ok())
                    .filter(|&n| n <= 0o777)
                    .ok_or_else(|| Fault::error("umask: expected an octal mask"))?;
                self.environment.creation_mask = Some(mask);
            }
            [arg] => self.environment.creation_mask = Some(symbolic_mask(current()?, arg)?),
            _ => return Err(Fault::error("umask: too many arguments")),
        }
        Ok(0)
    }
}

fn symbolic_mask(mask: u32, arg: &[u8]) -> Result<u32> {
    let invalid = || Fault::error("umask: invalid symbolic mode");
    let mut mode = !mask & 0o777;
    for mut clause in arg.split(|&c| c == b',') {
        let mut who = 0;
        while let Some((&c, rest)) = clause.split_first() {
            who |= match c {
                b'u' => 0o700,
                b'g' => 0o070,
                b'o' => 0o007,
                b'a' => 0o777,
                _ => break,
            };
            clause = rest;
        }
        if who == 0 {
            who = 0o777;
        }
        if clause.is_empty() {
            return Err(invalid());
        }
        while let Some((&op, rest)) = clause.split_first() {
            clause = rest;
            let mut bits = 0;
            while let Some((&c, rest)) = clause.split_first() {
                bits |= match c {
                    b'r' => 0o444,
                    b'w' => 0o222,
                    b'x' => 0o111,
                    b'u' => (mode >> 6) * 0o111,
                    b'g' => ((mode >> 3) & 7) * 0o111,
                    b'o' => (mode & 7) * 0o111,
                    _ => break,
                };
                clause = rest;
            }
            match op {
                b'=' => mode = (mode & !who) | (bits & who),
                b'+' => mode |= bits & who,
                b'-' => mode &= !(bits & who),
                _ => return Err(invalid()),
            }
        }
    }
    Ok(!mode & 0o777)
}
