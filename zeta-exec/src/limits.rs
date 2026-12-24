// Linux resource limits follow Src/Builtins/rlimits.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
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

// The environment is cloned for subshells. Keep the shell's applied limits
// alongside its pending child limits without changing the hosting process.
// Only untagged entries are setrlimit requests for the exec worker.
#[cfg(target_os = "linux")]
const APPLIED: u32 = 1 << 31;

#[cfg(target_os = "linux")]
pub fn limited_exec(args: &[OsString]) -> io::Error {
    let invalid = || io::Error::other("invalid limited exec arguments");
    let [ids, limits, path, name, argv @ ..] = args else {
        return invalid();
    };
    if let Err(e) = crate::privileges::adopt_text(ids.to_str().unwrap_or("")) {
        return e;
    }
    if let Err(e) = apply_child_limits(limits.to_str().unwrap_or(""), platform::set_limit) {
        return e;
    }
    Command::new(path).arg0(name).args(argv).exec()
}

#[cfg(target_os = "linux")]
fn apply_child_limits(
    limits: &str,
    mut set_limit: impl FnMut(u32, [u64; 2]) -> io::Result<()>,
) -> io::Result<()> {
    let invalid = || Err(io::Error::other("invalid limited exec arguments"));
    for limit in limits.split(';') {
        let mut fields = limit.split(',');
        let (Some(id), Some(soft), Some(hard), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return invalid();
        };
        let (Ok(id), Ok(soft), Ok(hard)) = (id.parse(), soft.parse(), hard.parse()) else {
            return invalid();
        };
        if id & APPLIED != 0 && RESOURCES.iter().any(|r| (r.id | APPLIED) == id) {
            continue;
        }
        set_limit(id, [soft, hard])?;
    }
    Ok(())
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
    fn by_id(id: u32) -> Result<&'static Self> {
        RESOURCES
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Fault::error("can't read limit: invalid argument"))
    }
    fn ulimit_number(num: &str, default: u32) -> Result<u32> {
        if num.is_empty() {
            return Ok(0);
        }
        let id = num
            .parse::<i64>()
            .map_err(|_| Fault::error(format!("invalid number: {num}")))?;
        if id < 0 {
            Ok(default)
        } else {
            u32::try_from(id).map_err(|_| Fault::error(format!("invalid number: {num}")))
        }
    }
    fn id_by_name(name: &str) -> Result<u32> {
        let (number, _) = decimal_prefix(name);
        if !number.is_empty() {
            return Ok(number.parse().unwrap_or(u32::MAX));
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
        Ok(r.id)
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
    fn parse(&self, value: &str) -> Result<u64> {
        let invalid = || Fault::error(format!("invalid number: {value}"));
        let (digits, suffix) = decimal_prefix(value);
        let number = |s: &str| {
            if s.is_empty() {
                Ok(0)
            } else {
                s.parse::<u64>().map_err(|_| invalid())
            }
        };
        // Count resources (including rt_time) use only the leading digits.
        if self.unit == 1 && self.flag != 't' {
            if digits.is_empty() {
                return Err(Fault::error("limit must be a number"));
            }
            return number(digits);
        }
        let n = number(digits)?;
        if self.flag == 't'
            && let Some(rest) = suffix.strip_prefix(':')
        {
            let seconds = number(decimal_prefix(rest).0)?;
            return n
                .checked_mul(60)
                .and_then(|t| t.checked_add(seconds))
                .ok_or_else(invalid);
        }
        let scale = match (self.flag, suffix) {
            ('t', "") => 1,
            ('t', "h" | "H") => 3600,
            ('t', "m" | "M") => 60,
            (_, "" | "k" | "K") if self.unit > 1 => {
                if n == INFINITY {
                    return Ok(INFINITY);
                }
                1024
            }
            (_, "m" | "M") if self.unit > 1 => 1024 * 1024,
            (_, "g" | "G") if self.unit > 1 => 1024 * 1024 * 1024,
            _ => return Err(Fault::error(format!("unknown scaling factor: {suffix}"))),
        };
        n.checked_mul(scale).ok_or_else(invalid)
    }
}

fn decimal_prefix(value: &str) -> (&str, &str) {
    value.split_at(value.bytes().take_while(u8::is_ascii_digit).count())
}

#[derive(Default)]
struct LimitOptions {
    hard: bool,
    soft: bool,
    apply: bool,
    ulimit: bool,
}

enum LimitValue {
    Number(u64),
    Hard,
    Remove,
}

impl LimitValue {
    fn ulimit(word: &str, unit: u64) -> Result<Self> {
        match word {
            "unlimited" => Ok(Self::Remove),
            "hard" => Ok(Self::Hard),
            "" => Ok(Self::Number(0)),
            _ => word
                .parse::<u64>()
                .ok()
                .filter(|_| !word.starts_with('+'))
                .and_then(|n| n.checked_mul(unit))
                .map(Self::Number)
                .ok_or_else(|| Fault::error(format!("invalid number: {word}"))),
        }
    }
}

impl LimitOptions {
    fn updated_pair(
        &self,
        [old_soft, old_hard]: [u64; 2],
        ceiling: u64,
        value: LimitValue,
        privileged: bool,
    ) -> Result<[u64; 2]> {
        let removing = matches!(value, LimitValue::Remove);
        let value = match value {
            LimitValue::Number(n) => n,
            LimitValue::Hard => ceiling,
            LimitValue::Remove if self.hard => INFINITY,
            LimitValue::Remove => old_hard,
        };
        if !self.hard && !self.ulimit && value > old_hard {
            return Err(Fault::error("limit exceeds hard limit"));
        }
        if value > ceiling && !privileged {
            return Err(Fault::error(if removing {
                "can't remove hard limits"
            } else if self.hard {
                "can't raise hard limits"
            } else {
                "value exceeds hard limit"
            }));
        }
        // ulimit may lift a pending hard limit up to the applied ceiling.
        let maximum = if self.hard {
            value
        } else {
            old_hard.max(value)
        };
        let hard_only = self.hard && !self.soft;
        let current = if hard_only {
            old_soft.min(maximum)
        } else {
            value
        };
        Ok([current, maximum])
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

    fn applied_hard(&self, r: &Resource) -> Result<u64> {
        #[cfg(target_os = "linux")]
        if let Some(pair) = self.environment.limits.get(&(r.id | APPLIED)) {
            return Ok(pair[1]);
        }
        Ok(platform::get_limit(r.id)?[1])
    }

    fn change_limit(&mut self, r: &Resource, value: LimitValue, opts: &LimitOptions) -> Result<()> {
        let pair = opts.updated_pair(
            self.limit_pair(r)?,
            self.applied_hard(r)?,
            value,
            platform::identity("EUID") == 0,
        )?;
        #[cfg(windows)]
        platform::validate_limit(r.id, pair[usize::from(opts.hard)])?;
        #[cfg(target_os = "linux")]
        {
            self.environment.limit_worker = self.worker.clone();
            // Setting only the hard limit stages it, even with limit -hs.
            if opts.apply && (!opts.hard || opts.soft) {
                self.environment.limits.insert(r.id | APPLIED, pair);
            }
        }
        self.environment.limits.insert(r.id, pair);
        Ok(())
    }

    fn limit_warning(&mut self, name: &'static str, error: Fault, fds: &Descriptors) {
        self.report_at(
            Fault {
                builtin: Some(name),
                ..error
            },
            fds,
            self.line,
        );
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
        if name == "ulimit" {
            return self.ulimit(&args, fds);
        }
        let mut args = args.into_iter().peekable();
        let mut opts = LimitOptions::default();
        while let Some(word) = args.next_if(|w| w.starts_with('-')) {
            if matches!(word, "-" | "--") {
                break;
            }
            for flag in word[1..].chars() {
                match flag {
                    'h' => opts.hard = true,
                    's' => opts.apply = true,
                    _ => return Err(Fault::error(format!("bad option: -{flag}"))),
                }
            }
        }
        let mut failures = 0;
        if args.peek().is_none() {
            for r in RESOURCES.iter().filter(|r| r.supported()) {
                if name == "unlimit" {
                    if let Err(error) = self.change_limit(r, LimitValue::Remove, &opts) {
                        // With no operands zsh warns once but counts every failure.
                        if failures == 0 {
                            self.limit_warning("unlimit", error, fds);
                        }
                        failures += 1;
                    }
                } else if opts.apply {
                    #[cfg(target_os = "linux")]
                    if let Some(pair) = self.environment.limits.get(&r.id).copied() {
                        self.environment.limits.insert(r.id | APPLIED, pair);
                    }
                } else {
                    self.print_limit(r, opts.hard, fds)?;
                }
            }
            return Ok(failures);
        }
        while let Some(arg) = args.next() {
            let r = Resource::by_id(Resource::id_by_name(arg)?);
            let (builtin, result) = if name == "unlimit" {
                (
                    "unlimit",
                    r.and_then(|r| self.change_limit(r, LimitValue::Remove, &opts)),
                )
            } else {
                let Some(word) = args.next() else {
                    self.print_limit(r?, opts.hard, fds)?;
                    return Ok(0);
                };
                let result = match r {
                    Ok(r) => {
                        let n = if word == "unlimited" {
                            INFINITY
                        } else {
                            r.parse(word)?
                        };
                        self.change_limit(r, LimitValue::Number(n), &opts)
                    }
                    Err(error) => {
                        let (_, suffix) = decimal_prefix(word);
                        if !suffix.is_empty() && word != "unlimited" {
                            return Err(Fault::error(format!("unknown scaling factor: {suffix}")));
                        }
                        Err(error)
                    }
                };
                ("limit", result)
            };
            if let Err(error) = result {
                self.limit_warning(builtin, error, fds);
                failures += 1;
            }
        }
        Ok(failures)
    }

    fn print_limit(&self, r: &Resource, hard: bool, fds: &Descriptors) -> Result<()> {
        let value = self.limit_pair(r)?[usize::from(hard)];
        writeln!(
            platform::file(fds, 1)?,
            "{:<16}{}",
            r.name,
            r.display(value, false)
        )?;
        Ok(())
    }

    fn ulimit(&mut self, words: &[&str], fds: &Descriptors) -> Result<i32> {
        let mut args = words.iter().copied().peekable();
        args.next_if_eq(&"--");
        let mut opts = LimitOptions {
            ulimit: true,
            apply: true,
            ..LimitOptions::default()
        };
        let default = Resource::id_by_name("filesize")?;
        let mut all = false;
        let mut failures = 0;
        // zsh uses a 32-bit mask for queries, but counts repeated selectors
        // when deciding if it should print the headings.
        let mut selected = 0u32;
        let mut queries = 0;
        if args.peek().is_none() {
            selected = 1 << default;
        }
        while args.peek().is_some() {
            let mut resource = None;
            if let Some(word) = args.next_if(|w| w.starts_with('-')) {
                let mut flags = word[1..].chars();
                if flags.as_str().is_empty() {
                    return Err(Fault::error("missing option letter"));
                }
                while let Some(f) = flags.next() {
                    match f {
                        'a' if all => return Err(Fault::error("no limits allowed with -a")),
                        'a' => all = true,
                        'H' => opts.hard = true,
                        'S' => opts.soft = true,
                        _ => {
                            let id = if f == 'N' {
                                let rest = flags.as_str();
                                flags = "".chars();
                                let num = if rest.is_empty() {
                                    args.next()
                                        .ok_or_else(|| Fault::error("number required after -N"))?
                                } else {
                                    rest
                                };
                                Resource::ulimit_number(num, default)?
                            } else {
                                RESOURCES
                                    .iter()
                                    .find(|r| r.flag == f)
                                    .ok_or_else(|| Fault::error(format!("bad option: -{f}")))?
                                    .id
                            };
                            if let Some(last) = resource.replace(id) {
                                selected |= 1u32.wrapping_shl(last);
                                queries += 1;
                            }
                        }
                    }
                }
            }
            if all && (resource.is_some() || selected != 0) {
                return Err(Fault::error("no limits allowed with -a"));
            }
            if let Some(word) = args.next_if(|w| !w.starts_with('-')) {
                if all {
                    return Err(Fault::error("no arguments allowed after -a"));
                }
                let r = Resource::by_id(resource.unwrap_or(default));
                let value = LimitValue::ulimit(word, r.as_ref().map_or(1, |r| r.unit))?;
                if let Err(error) = r.and_then(|r| self.change_limit(r, value, &opts)) {
                    self.limit_warning("ulimit", error, fds);
                    failures += 1;
                }
            } else if let Some(id) = resource {
                selected |= 1u32.wrapping_shl(id);
                queries += 1;
            } else if args.peek().is_none() && selected == 0 && !all {
                selected = 1 << default;
            }
        }
        if all {
            for r in RESOURCES.iter().filter(|r| r.supported()) {
                selected |= 1 << r.id;
            }
        }
        let heading = all || queries > 1;
        while selected != 0 {
            let id = selected.trailing_zeros();
            selected &= selected - 1;
            let r = match Resource::by_id(id) {
                Ok(r) => r,
                Err(error) => {
                    self.limit_warning("ulimit", error, fds);
                    failures += 1;
                    continue;
                }
            };
            let value = self.limit_pair(r)?[usize::from(opts.hard)];
            let mut out = platform::file(fds, 1)?;
            if heading && r.flag == 'N' {
                write!(out, "-N {:2}: {:<29}", r.id, r.description)?;
            } else if heading {
                write!(out, "-{}: {:<32}", r.flag, r.description)?;
            }
            writeln!(out, "{}", r.display(value, true))?;
        }
        Ok(failures)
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
                    .ok_or_else(|| Fault::error("bad umask"))?;
                self.environment.creation_mask = Some(mask & 0o777);
            }
            [arg] => self.environment.creation_mask = Some(symbolic_mask(current()?, arg)?),
            _ => return Err(Fault::error("too many arguments")),
        }
        Ok(0)
    }
}

/// chmod-like clauses, each with one operator, as zsh's umask reads them.
fn symbolic_mask(mut mask: u32, arg: &[u8]) -> Result<u32> {
    let named = |what: &str, c: u8| Fault::error(format!("{what}: {}", char::from(c)));
    for clause in arg.split(|&c| c == b',') {
        let class = |c: &u8| match c {
            b'u' => Some(0o700),
            b'g' => Some(0o070),
            b'o' => Some(0o007),
            b'a' => Some(0o777),
            _ => None,
        };
        let classes = clause.iter().map_while(class);
        let (mut who, count) = classes.fold((0, 0), |(who, n), bits| (who | bits, n + 1));
        if who == 0 {
            who = 0o777;
        }
        let Some((&op, permissions)) = clause[count..].split_first() else {
            return Err(Fault::error("bad umask"));
        };
        if !b"+-=".contains(&op) {
            return Err(named("bad symbolic mode operator", op));
        }
        let mut bits = 0;
        for &c in permissions {
            bits |= match c {
                b'r' => 0o444,
                b'w' => 0o222,
                b'x' => 0o111,
                _ => return Err(named("bad symbolic mode permission", c)),
            };
        }
        bits &= who;
        mask = match op {
            b'+' => mask & !bits,
            b'-' => mask | bits,
            _ => (mask | who) & !bits,
        };
    }
    Ok(mask & 0o777)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_command_with_limits_needs_the_shells_ids() {
        // No process has this ID, and no call sets it.
        let ids = [u32::MAX.to_string().as_str(); 4].join(",");
        let limit = format!("{},0,0", RESOURCES[0].id | APPLIED);
        for ids in [ids.as_str(), "", "1,2,3"] {
            let args = [ids, limit.as_str(), "/no/such/command", "command"].map(OsString::from);
            let error = limited_exec(&args);
            assert_ne!(error.kind(), io::ErrorKind::NotFound, "{ids}: {error}");
        }
    }

    fn check_table(source: &str, expected: &str) {
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::new_runtime("zsh", dir.path().into(), &[]);
        for (name, pair) in [
            ("cputime", [3723, 7200]),
            ("addressspace", [1024, INFINITY]),
            ("maxproc", [10, 20]),
        ] {
            let id = Resource::id_by_name(name).unwrap();
            state.environment.limits.insert(id, pair);
            #[cfg(target_os = "linux")]
            state.environment.limits.insert(id | APPLIED, pair);
        }
        let (status, out, err) = crate::tests::eval_in(source, state);
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, expected);
    }

    #[test]
    fn time_input_uses_minutes_and_seconds_but_output_includes_hours() {
        check_table(
            "limit cputime; limit -h cputime; limit cputime 1:02:03; ulimit -t; \
             limit cputime 62:03; ulimit -t; limit cputime 2m; ulimit -t; limit cputime 1h; ulimit -t",
            "cputime         1:02:03\ncputime         2:00:00\n62\n3723\n120\n3600\n",
        );
    }

    #[test]
    fn memory_scales_and_unlimited_columns() {
        check_table(
            "limit addressspace 3k; limit addressspace; limit addressspace 2m; limit addressspace; \
             limit addressspace 1g; ulimit -v; limit addressspace unlimited; limit addressspace; ulimit -tv",
            "addressspace    3kB\naddressspace    2MB\n1048576\naddressspace    unlimited\n\
             -t: cpu time (seconds)              3723\n-v: address space (kbytes)          unlimited\n",
        );
    }

    #[test]
    fn infinity_is_never_multiplied_by_the_default_kilobyte_scale() {
        let memory = Resource::by_id(Resource::id_by_name("addressspace").unwrap()).unwrap();
        for suffix in ["", "k", "K"] {
            assert_eq!(
                memory.parse(&format!("{INFINITY}{suffix}")).unwrap(),
                INFINITY
            );
        }
        assert!(memory.parse(&format!("{}k", INFINITY - 1)).is_err());
    }

    #[test]
    fn hard_changes_clamp_soft_and_removal_restores_the_pending_maximum() {
        check_table(
            "limit -h maxproc 8; ulimit -Su; limit maxproc 4; ulimit -Hu; unlimit maxproc; \
             ulimit -Su; ulimit -Su 3; ulimit -Su unlimited; ulimit -Su",
            "8\n8\n8\n8\n",
        );
    }

    #[test]
    fn non_root_cannot_raise_or_remove_an_applied_hard_limit() {
        let opts = LimitOptions {
            hard: true,
            ..LimitOptions::default()
        };
        let pending = [5, 8];
        let update = |value| opts.updated_pair(pending, 10, value, false);
        assert_eq!(update(LimitValue::Number(10)).unwrap(), [5, 10]);
        assert_eq!(
            update(LimitValue::Number(11)).unwrap_err().message,
            "can't raise hard limits"
        );
        assert_eq!(
            update(LimitValue::Remove).unwrap_err().message,
            "can't remove hard limits"
        );
        assert_eq!(
            opts.updated_pair(pending, 10, LimitValue::Number(11), true)
                .unwrap(),
            [5, 11]
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    // zsh 5.9, Linux, unprivileged. Only the shell's private limits change.
    fn check(source: &str, code: i32, stdout: &str, stderr: &str) {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = crate::tests::eval_at(source, dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (code, stdout, stderr),
            "{source}"
        );
    }

    #[test]
    fn child_gets_pending_limits_only() {
        // A child zsh querying -Sf and -Hf reports 32 and 48 blocks.
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::new_runtime("zsh", dir.path().into(), &[]);
        let source = "ulimit -Hf 64; ulimit -Sf 32; ulimit -Hf 48";
        let script = zeta_parse::parse(source).unwrap();
        let status = crate::run(
            &script,
            source,
            "zsh",
            &mut state,
            crate::Descriptors::new(),
        );
        assert_eq!(status.last, 0);
        let limits = state
            .environment
            .limits
            .iter()
            .map(|(id, [soft, hard])| format!("{id},{soft},{hard}"))
            .collect::<Vec<_>>()
            .join(";");
        let mut requests = Vec::new();
        super::apply_child_limits(&limits, |id, pair| {
            requests.push((id, pair));
            Ok(())
        })
        .unwrap();
        assert_eq!(requests, [(libc::RLIMIT_FSIZE, [32 * 512, 48 * 512])]);
    }

    #[test]
    fn numeric_resource_errors_allow_later_operands() {
        check(
            "limit 16 2 filesize 4; print $?; limit filesize; unlimit 16 17",
            2,
            "1\nfilesize        4kB\n",
            "zsh:limit:1: can't read limit: invalid argument\n\
             zsh:unlimit:1: can't read limit: invalid argument\n\
             zsh:unlimit:1: can't read limit: invalid argument\n",
        );
        check(
            "ulimit -N16 2 -f 32; print $?; ulimit -f; ulimit -N16 -N17",
            2,
            "1\n32\n",
            "zsh:ulimit:1: can't read limit: invalid argument\n\
             zsh:ulimit:1: can't read limit: invalid argument\n\
             zsh:ulimit:1: can't read limit: invalid argument\n",
        );
        check(
            "limit 16 10k",
            1,
            "",
            "zsh:limit:1: unknown scaling factor: k\n",
        );
        check(
            "ulimit -N16 nope",
            1,
            "",
            "zsh:ulimit:1: invalid number: nope\n",
        );
    }

    #[test]
    fn default_resource_and_empty_value() {
        check(
            "ulimit -f 6; ulimit -N -1; ulimit -N -2; ulimit -N+1; ulimit -N-3 8; ulimit -f",
            0,
            "6\n6\n6\n8\n",
            "",
        );
        check(
            "ulimit -f 3; ulimit --; limit -- filesize 10; ulimit -f; ulimit -f ''; ulimit -f",
            0,
            "3\n20\n0\n",
            "",
        );
    }

    #[test]
    fn all_linux_resources_in_kernel_order() {
        check(
            "limit -h cputime 1h filesize 2G datasize 64M stacksize 8M coredumpsize 1M \
             resident 64M maxproc 50 descriptors 128 memorylocked 2M addressspace 128M \
             maxfilelocks 999 sigpending 128 msgqueue 8192 nice 0 rt_priority 0 rt_time 3000; \
             limit cputime 2:03 filesize 3K datasize 1536k stacksize 4m coredumpsize 1 \
             resident 4M maxproc 25 descriptors 64 memorylocked 1m addressspace 64M \
             maxfilelocks 123 sigpending 64 msgqueue 4096 nice 0 rt_priority 0 rt_time 123us; \
             ulimit -Sa; ulimit -aH; limit -s; unlimit -h; print $?; ulimit -Hf",
            0,
            "\
-t: cpu time (seconds)              123
-f: file size (blocks)              6
-d: data seg size (kbytes)          1536
-s: stack size (kbytes)             4096
-c: core file size (blocks)         2
-m: resident set size (kbytes)      4096
-u: processes                       25
-n: file descriptors                64
-l: locked-in-memory size (kbytes)  1024
-v: address space (kbytes)          65536
-x: file locks                      123
-i: pending signals                 64
-q: bytes in POSIX msg queues       4096
-e: max nice                        0
-r: max rt priority                 0
-N 15: rt cpu time (microseconds)   123
-t: cpu time (seconds)              3600
-f: file size (blocks)              4194304
-d: data seg size (kbytes)          65536
-s: stack size (kbytes)             8192
-c: core file size (blocks)         2048
-m: resident set size (kbytes)      65536
-u: processes                       50
-n: file descriptors                128
-l: locked-in-memory size (kbytes)  2048
-v: address space (kbytes)          131072
-x: file locks                      999
-i: pending signals                 128
-q: bytes in POSIX msg queues       8192
-e: max nice                        0
-r: max rt priority                 0
-N 15: rt cpu time (microseconds)   3000
16
4194304
",
            "zsh:unlimit:1: can't remove hard limits\n",
        );
    }

    #[test]
    fn hard_keyword_uses_applied_ceiling_and_unlimited_uses_pending_ceiling() {
        check(
            "ulimit -Hf 64; ulimit -Sf 32; ulimit -Hf 48; ulimit -f hard; ulimit -f; \
             ulimit -Hf; ulimit -Hf 48; ulimit -f unlimited; ulimit -f; ulimit -Hf; ulimit -Hf 64",
            1,
            "64\n64\n48\n48\n",
            "zsh:ulimit:1: can't raise hard limits\n",
        );
    }

    #[test]
    fn limit_applies_pending_changes_globally_or_per_resource() {
        check(
            "limit -s filesize 2; limit -h -s filesize 4; limit -h filesize 8; \
             limit -h filesize; limit filesize; limit -s; limit -h filesize 9",
            1,
            "filesize        8kB\nfilesize        2kB\n",
            "zsh:limit:1: can't raise hard limits\n",
        );
        check(
            "limit -h filesize 32; limit -s; limit -h filesize 16; limit -s filesize 4; \
             limit -h filesize 24; limit -h filesize; limit filesize",
            0,
            "filesize        16kB\nfilesize        4kB\n",
            "zsh:limit:1: can't raise hard limits\n",
        );
    }

    #[test]
    fn exceeding_and_removing_hard_limits_have_distinct_errors() {
        check(
            "limit -h filesize 32; limit -s; ulimit -Hf 128; ulimit -f 128; \
             limit filesize unlimited; limit -h filesize unlimited; unlimit -h filesize; ulimit -Hf unlimited",
            1,
            "",
            "zsh:ulimit:1: can't raise hard limits\n\
             zsh:ulimit:1: value exceeds hard limit\n\
             zsh:limit:1: limit exceeds hard limit\n\
             zsh:limit:1: can't raise hard limits\n\
             zsh:unlimit:1: can't remove hard limits\n\
             zsh:ulimit:1: can't remove hard limits\n",
        );
    }

    #[test]
    fn combined_flags_set_both_and_errors_do_not_skip_later_assignments() {
        check(
            "ulimit -HSf 128; ulimit -Sf 32; ulimit -HSf 64; ulimit -Hf; ulimit -Sf; \
             ulimit -f 65 -t 30; print $?; ulimit -t; limit filesize 90 filesize 100",
            2,
            "64\n64\n1\n30\n",
            "zsh:ulimit:1: value exceeds hard limit\n\
             zsh:limit:1: limit exceeds hard limit\n\
             zsh:limit:1: limit exceeds hard limit\n",
        );
    }

    #[test]
    fn unlimit_processes_operands_in_order() {
        check(
            "limit -h filesize 10; limit filesize 7; unlimit filesize bogus; limit filesize",
            0,
            "filesize        10kB\n",
            "zsh:unlimit:1: no such resource: bogus\n",
        );
        check(
            "limit -h filesize 32; limit filesize 4; unlimit filesize; limit filesize; \
             unlimit -h filesize; limit -h filesize; limit filesize; limit -h filesize 16; \
             limit -s; unlimit -h filesize filesize",
            2,
            "filesize        32kB\nfilesize        unlimited\nfilesize        32kB\n",
            "zsh:unlimit:1: can't remove hard limits\nzsh:unlimit:1: can't remove hard limits\n",
        );
        check(
            "ulimit -Hf 128; ulimit -Sf 32; limit -h filesize 32; limit filesize 4; \
             unlimit -s filesize; ulimit -Sf; ulimit -Hf 128",
            1,
            "64\n",
            "zsh:ulimit:1: can't raise hard limits\n",
        );
    }

    #[test]
    fn resource_units_and_decimal_prefixes() {
        check(
            "limit filesize 1; ulimit -f; ulimit -c 3; limit coredumpsize; limit 7x 128k; \
             limit 7; limit msgqueue 4k; limit msgqueue; limit rt_time 3ms; limit rt_time; ulimit -N15",
            0,
            "2\ncoredumpsize    1kB\ndescriptors     128\nmsgqueue        4\nrt_time         3us\n3\n",
            "",
        );
        check(
            "limit cputime 1:02:03; limit cputime; limit cputime 2:bad; limit cputime; \
             limit cputime :30; limit cputime; limit cputime 2H; limit cputime",
            0,
            "cputime         0:01:02\ncputime         0:02:00\ncputime         0:00:30\ncputime         2:00:00\n",
            "",
        );
    }

    #[test]
    fn numeric_selectors_and_repeated_queries() {
        check(
            "limit -h cputime 1h; limit cputime 2:03; ulimit -HS -t; ulimit -S -t; \
             ulimit -N0; ulimit -N32; ulimit -N15 99; ulimit -N15 -N0",
            0,
            "3600\n123\n123\n123\n-t: cpu time (seconds)              123\n-N 15: rt cpu time (microseconds)   99\n",
            "",
        );
        check(
            "ulimit -f 100; ulimit -f -f; ulimit -ff 200; ulimit -f; ulimit -aa; \
             ulimit -a -n; ulimit -a 2; ulimit -N; ulimit -N1x; ulimit -f +2",
            1,
            "-f: file size (blocks)              100\n200\n200\n",
            "zsh:ulimit:1: no limits allowed with -a\n\
             zsh:ulimit:1: no limits allowed with -a\n\
             zsh:ulimit:1: no arguments allowed after -a\n\
             zsh:ulimit:1: number required after -N\n\
             zsh:ulimit:1: invalid number: 1x\n\
             zsh:ulimit:1: invalid number: +2\n",
        );
    }

    #[test]
    fn invalid_scales_options_and_resource_numbers() {
        check(
            "limit cputime 1h; limit cputime 1s; limit filesize 2MB; limit descriptors hard; \
             limit -hz; unlimit -hx; limit 16; unlimit 16; ulimit -N16",
            1,
            "",
            "zsh:limit:1: unknown scaling factor: s\n\
             zsh:limit:1: unknown scaling factor: MB\n\
             zsh:limit:1: limit must be a number\n\
             zsh:limit:1: bad option: -z\n\
             zsh:unlimit:1: bad option: -x\n\
             zsh:limit:1: can't read limit: invalid argument\n\
             zsh:unlimit:1: can't read limit: invalid argument\n\
             zsh:ulimit:1: can't read limit: invalid argument\n",
        );
    }
}
