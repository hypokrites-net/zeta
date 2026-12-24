// Public interfaces of zsh's parameter, system, datetime, mathfunc and
// langinfo modules. The per-file upstream notices are in THIRD-PARTY-NOTICES.md.
use super::*;

#[cfg(test)]
#[path = "../tests/services_differential.rs"]
mod services_differential;
use arithmetic::Number;
use std::io::{Read, Seek, SeekFrom};
#[cfg(not(unix))]
use std::time::{SystemTime, UNIX_EPOCH};

/// A zone without summer time from a value of TZ: seconds east of UTC and the name
/// for %Z. Handles UTC aliases and POSIX `NAME[+-]hh[:mm[:ss]]`. For anything else it
/// returns None.
pub(crate) fn fixed_zone(tz: &[u8]) -> Option<(i64, String)> {
    if tz.is_empty() {
        return Some((0, "UTC".into()));
    }
    let tz = std::str::from_utf8(tz).ok()?;
    let tz = tz.strip_prefix(':').unwrap_or(tz);
    if matches!(
        tz,
        "UTC" | "GMT" | "UCT" | "Zulu" | "Universal" | "Etc/UTC" | "Etc/GMT" | "Etc/UCT"
    ) {
        return Some((0, tz.rsplit('/').next()?.into()));
    }
    let (name, rest) = if let Some(quoted) = tz.strip_prefix('<') {
        quoted.split_once('>')?
    } else {
        let end = tz
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(tz.len());
        tz.split_at(end)
    };
    if name.len() < 3 || rest.is_empty() {
        return None;
    }
    let (west, rest) = match rest.as_bytes()[0] {
        b'-' => (false, &rest[1..]),
        b'+' => (true, &rest[1..]),
        _ => (true, rest),
    };
    let mut seconds = 0i64;
    for (i, part) in rest.split(':').enumerate() {
        if i > 2 || part.is_empty() || part.len() > 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        seconds += part.parse::<i64>().ok()? * [3600, 60, 1][i];
    }
    if seconds > 24 * 3600 {
        return None;
    }
    Some((if west { -seconds } else { seconds }, name.into()))
}

pub(crate) fn format_time(
    format: &[u8],
    sec: u64,
    ns: u64,
    zone: Option<&(i64, String)>,
) -> Result<String> {
    format_time_signed(
        format,
        sec.try_into()
            .map_err(|_| Fault::error("invalid timestamp"))?,
        ns,
        zone,
    )
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

pub(crate) fn format_time_signed(
    format: &[u8],
    sec: i64,
    ns: u64,
    zone: Option<&(i64, String)>,
) -> Result<String> {
    let stamp = sec;
    let shifted = match zone {
        Some((offset, _)) => sec.checked_add(*offset),
        None => Some(sec),
    };
    let t = shifted
        .and_then(|sec| {
            #[cfg(windows)]
            if sec < 0 && zone.is_some() {
                // The Windows CRT rejects negative epochs. Gregorian weekdays
                // and leap years repeat every 400 years.
                const CYCLE: i64 = 146097 * 86400;
                let cycles = -sec.div_euclid(CYCLE);
                let mut tm = platform::calendar_time_signed(sec.rem_euclid(CYCLE), true)?;
                tm.tm_year = tm.tm_year.checked_sub(i32::try_from(cycles * 400).ok()?)?;
                return Some(tm);
            }
            platform::calendar_time_signed(sec, zone.is_some())
        })
        .ok_or_else(|| Fault::error("invalid timestamp"))?;
    let (year, month, day, hour, min, sec) = (
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec,
    );
    let weekday = (t.tm_wday + 6) % 7;
    let thursday = t.tm_yday + 3 - weekday;
    let leap = |y: i32| i32::from(y % 4 == 0 && (y % 100 != 0 || y % 400 == 0));
    let (iso_year, iso_week) = if thursday < 0 {
        (year - 1, (thursday + 365 + leap(year - 1)) / 7 + 1)
    } else if thursday >= 365 + leap(year) {
        (year + 1, 1)
    } else {
        (year, thursday / 7 + 1)
    };
    let day_name = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][t.tm_wday as usize];
    let month_name = MONTHS[t.tm_mon as usize];
    let format = String::from_utf8_lossy(format);
    let mut chars = format.chars().peekable();
    let mut s = String::new();
    while let Some(c) = chars.next() {
        if c != '%' {
            s.push(c);
            continue;
        }
        let strip = chars.next_if_eq(&'-').is_some();
        let Some(c) = chars.next() else {
            s.push('%');
            break;
        };
        let value = match c {
            '%' => "%".into(),
            'Y' => format!("{year:04}"),
            'y' => format!("{:02}", year % 100),
            'm' => format!("{month:02}"),
            'd' => format!("{day:02}"),
            'H' => format!("{hour:02}"),
            'M' => format!("{min:02}"),
            'S' => format!("{sec:02}"),
            'x' => format!("{month:02}/{day:02}/{:02}", year % 100),
            'T' | 'X' => format!("{hour:02}:{min:02}:{sec:02}"),
            'F' => format!("{year:04}-{month:02}-{day:02}"),
            'e' => format!("{day:2}"),
            'k' => format!("{hour:2}"),
            'C' => format!("{:02}", year / 100),
            'D' => format!("{month:02}/{day:02}/{:02}", year % 100),
            'R' => format!("{hour:02}:{min:02}"),
            'r' => format!(
                "{:02}:{min:02}:{sec:02} {}",
                (hour + 11) % 12 + 1,
                if hour < 12 { "AM" } else { "PM" }
            ),
            'u' => (weekday + 1).to_string(),
            'w' => t.tm_wday.to_string(),
            'j' => format!("{:03}", t.tm_yday + 1),
            'U' => format!("{:02}", (t.tm_yday + 7 - t.tm_wday) / 7),
            'W' => format!("{:02}", (t.tm_yday + 7 - weekday) / 7),
            'V' => format!("{iso_week:02}"),
            'G' => format!("{iso_year:04}"),
            'g' => format!("{:02}", iso_year.rem_euclid(100)),
            'n' => "\n".into(),
            't' => "\t".into(),
            's' => stamp.to_string(),
            'z' if let Some((offset, _)) = zone => {
                let east = offset.unsigned_abs() / 60;
                let sign = if *offset < 0 { '-' } else { '+' };
                format!("{sign}{:02}{:02}", east / 60, east % 60)
            }
            'Z' if let Some((_, name)) = zone => name.clone(),
            'a' => day_name.into(),
            'A' => [
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
            ][t.tm_wday as usize]
                .into(),
            'b' | 'h' => month_name[..3].into(),
            'B' => month_name.into(),
            'c' => format!(
                "{day_name} {} {day:2} {hour:02}:{min:02}:{sec:02} {year}",
                &month_name[..3]
            ),
            'P' => if hour < 12 { "am" } else { "pm" }.into(),
            'p' => {
                if hour < 12 {
                    "AM".into()
                } else {
                    "PM".into()
                }
            }
            'l' => format!("{:2}", (hour + 11) % 12 + 1),
            'I' => format!("{:02}", (hour + 11) % 12 + 1),
            '.' | '1'..='9'
                if c == '.' || chars.clone().find(|c| !c.is_ascii_digit()) == Some('.') =>
            {
                let mut width = c.to_digit(10).unwrap_or(3);
                if c != '.' {
                    while let Some(d) = chars.next_if(char::is_ascii_digit) {
                        width = (width * 10 + d.to_digit(10).unwrap()).min(9);
                    }
                    chars.next();
                }
                let unit = 10u64.pow(9 - width);
                let rounded = ((ns + unit / 2) / unit).min(10u64.pow(width) - 1);
                format!("{rounded:0w$}", w = width as usize)
            }
            'f' => day.to_string(),
            'K' => hour.to_string(),
            'L' => ((hour + 11) % 12 + 1).to_string(),
            'N' => format!("{ns:09}"),
            _ => platform::calendar_field(&t, c).unwrap_or_else(|| format!("%{c}")),
        };
        if strip && matches!(c, 'd' | 'e' | 'm' | 'H' | 'k' | 'l' | 'M' | 'S' | 'y') {
            let digits = value.trim_start_matches([' ', '0']);
            s.push_str(if digits.is_empty() { "0" } else { digits });
        } else {
            s.push_str(&value);
        }
    }

    Ok(s)
}

fn check_arity(args: &[Vec<u8>], min: usize, max: usize) -> Result<()> {
    if args.len() < min {
        return Err(Fault::error("not enough arguments"));
    }
    if args.len() > max {
        return Err(Fault::error("too many arguments"));
    }
    Ok(())
}

fn skip_option_end(args: &[Vec<u8>]) -> &[Vec<u8>] {
    if args
        .first()
        .is_some_and(|arg| matches!(arg.as_slice(), b"-" | b"--"))
    {
        &args[1..]
    } else {
        args
    }
}

fn system_parameter(value: &[u8]) -> Result<&str> {
    std::str::from_utf8(value)
        .ok()
        .filter(|name| params::identifier(name))
        .ok_or_else(|| {
            Fault::error(format!(
                "not an identifier: {}",
                String::from_utf8_lossy(value)
            ))
        })
}

fn nonnegative(value: &str) -> Result<i32> {
    value
        .parse::<i32>()
        .ok()
        .filter(|&n| n >= 0)
        .ok_or_else(|| Fault::error(format!("integer expected: {value}")))
}

fn option_value<'a>(tail: &'a [u8], args: &mut &'a [Vec<u8>]) -> Result<&'a [u8]> {
    if !tail.is_empty() {
        return Ok(tail);
    }
    args.split_off_first()
        .map(Vec::as_slice)
        .ok_or_else(|| Fault::error("missing option argument"))
}

fn write_bytes(fds: &Descriptors, fd: i32, bytes: &[u8]) -> (usize, Option<io::Error>) {
    let mut written = 0;
    while written < bytes.len() {
        match platform::file(fds, fd).and_then(|mut file| file.write(&bytes[written..])) {
            Ok(0) => return (written, Some(io::ErrorKind::WriteZero.into())),
            Ok(n) => written += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return (written, Some(e)),
        }
    }
    (written, None)
}

/// Open `path`, or once more the file that is open as `descriptor`.
fn system_open(
    mut opts: platform::FileOpen,
    path: &std::path::Path,
    descriptor: Option<&std::fs::File>,
    env: &platform::Environment,
    flags: SystemOpenFlags,
) -> io::Result<std::fs::File> {
    // Exclusive creation cannot follow a final symlink. Keep the platform's
    // mask and ACL handling for new files, then open existing files separately.
    if descriptor.is_none() && (opts.create || opts.exclusive) {
        let create = platform::FileOpen {
            exclusive: true,
            write: true,
            read: opts.read,
            append: opts.append,
            mode: opts.mode,
            ..Default::default()
        };
        #[cfg(windows)]
        let mut masked;
        #[cfg(windows)]
        let env = if opts.mode.is_some() && env.creation_mask.is_none() {
            masked = env.clone();
            masked.creation_mask = Some(0);
            &masked
        } else {
            env
        };
        match open_with_flags(&create, path, None, env, flags) {
            Ok(file) if opts.write => return Ok(file),
            Ok(_) => {}
            Err(e) if !opts.exclusive && e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        opts.create = false;
        opts.exclusive = false;
    }
    let truncate = opts.truncate && (opts.append || !opts.write);
    if truncate {
        opts.truncate = false;
    }
    let flags = SystemOpenFlags { truncate, ..flags };
    open_with_flags(&opts, path, descriptor, env, flags)
}

#[derive(Clone, Copy, Default)]
struct SystemOpenFlags {
    // Truncation that std refuses: with append, or for reading only.
    truncate: bool,
    nofollow: bool,
    sync: bool,
    noatime: bool,
    nonblock: bool,
}

fn open_with_flags(
    opts: &platform::FileOpen,
    path: &std::path::Path,
    descriptor: Option<&std::fs::File>,
    env: &platform::Environment,
    flags: SystemOpenFlags,
) -> io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        let mut custom = libc::O_NOCTTY;
        if flags.truncate {
            custom |= libc::O_TRUNC;
        }
        if flags.nofollow {
            custom |= libc::O_NOFOLLOW;
        }
        if flags.sync {
            custom |= libc::O_SYNC;
        }
        if flags.nonblock {
            custom |= libc::O_NONBLOCK;
        }
        #[cfg(target_os = "linux")]
        if flags.noatime {
            custom |= libc::O_NOATIME;
        }
        match descriptor {
            Some(file) => platform::reopen(file, opts, env, custom),
            None => opts.open_with_flags(path, env, custom),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH,
        };
        let custom = if flags.nofollow {
            FILE_FLAG_OPEN_REPARSE_POINT
        } else {
            0
        } | if flags.sync {
            FILE_FLAG_WRITE_THROUGH
        } else {
            0
        };
        if let Some(file) = descriptor {
            return platform::reopen(file, opts, env, custom);
        }
        let file = opts.open_with_flags(path, env, custom)?;
        if flags.nofollow
            && file.metadata()?.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
        {
            return Err(io::Error::from_raw_os_error(libc::ELOOP));
        }
        if flags.truncate {
            // Neither handle may set the length: that needs write access.
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)?
                .set_len(0)?;
        }
        Ok(file)
    }
}

// Parse numeric calendar fields as a time of the zone.
// Missing fields default to midnight on January 1, 1900.
fn reverse_time(format: &[u8], mut value: &[u8], zone: &Zone) -> Option<(i64, bool)> {
    fn digits(input: &mut &[u8], width: usize, min: i64, max: i64) -> Option<i64> {
        let len = input
            .iter()
            .take(width)
            .take_while(|c| c.is_ascii_digit())
            .count();
        let v = std::str::from_utf8(input.split_off(..len)?)
            .ok()?
            .parse()
            .ok()?;
        (min..=max).contains(&v).then_some(v)
    }
    fn civil_seconds(year: i64, month: i64, day: i64, hour: i64, min: i64, sec: i64) -> i64 {
        let prior = year - 1;
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = prior * 365 + prior.div_euclid(4) - prior.div_euclid(100)
            + prior.div_euclid(400)
            + [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][month as usize - 1]
            + i64::from(leap && month > 2)
            + day
            - 1
            - 719162;
        days * 86400 + hour * 3600 + min * 60 + sec
    }
    let (mut y, mut m, mut d, mut h, mut min, mut sec) = (1900, 1, 1, 0, 0, 0);
    let mut twelve_hour = false;
    let mut pm = false;
    let mut chars = format.iter().copied();
    while let Some(c) = chars.next() {
        if c.is_ascii_whitespace() {
            value = value.trim_ascii_start();
            continue;
        }
        if c != b'%' {
            value = value.strip_prefix(&[c])?;
            continue;
        }
        match chars.next()? {
            b'%' => value = value.strip_prefix(b"%")?,
            b'Y' => y = digits(&mut value, 4, 0, 9999)?,
            b'y' => {
                let v = digits(&mut value, 2, 0, 99)?;
                y = v + if v < 69 { 2000 } else { 1900 };
            }
            b'm' => m = digits(&mut value, 2, 1, 12)?,
            b'd' | b'e' => {
                value = value.trim_ascii_start();
                d = digits(&mut value, 2, 1, 31)?;
            }
            b'H' => h = digits(&mut value, 2, 0, 23)?,
            b'I' => {
                h = digits(&mut value, 2, 1, 12)? % 12;
                twelve_hour = true;
            }
            b'p' => {
                let period = value.split_off(..2)?;
                if !(period.eq_ignore_ascii_case(b"am") || period.eq_ignore_ascii_case(b"pm")) {
                    return None;
                }
                pm = period.eq_ignore_ascii_case(b"pm");
            }
            b'b' | b'B' | b'h' => {
                let (i, len) = MONTHS.iter().enumerate().find_map(|(i, month)| {
                    [month.len(), 3]
                        .into_iter()
                        .find(|&len| {
                            value.get(..len).is_some_and(|prefix| {
                                prefix.eq_ignore_ascii_case(&month.as_bytes()[..len])
                            })
                        })
                        .map(|len| (i, len))
                })?;
                m = i as i64 + 1;
                value = &value[len..];
            }
            b'M' => min = digits(&mut value, 2, 0, 59)?,
            b'S' => sec = digits(&mut value, 2, 0, 60)?,
            b'F' => {
                y = digits(&mut value, 4, 0, 9999)?;
                value = value.strip_prefix(b"-")?;
                m = digits(&mut value, 2, 1, 12)?;
                value = value.strip_prefix(b"-")?;
                d = digits(&mut value, 2, 1, 31)?;
            }
            b'D' | b'x' => {
                m = digits(&mut value, 2, 1, 12)?;
                value = value.strip_prefix(b"/")?;
                d = digits(&mut value, 2, 1, 31)?;
                value = value.strip_prefix(b"/")?;
                let v = digits(&mut value, 2, 0, 99)?;
                y = v + if v < 69 { 2000 } else { 1900 };
            }
            field @ (b'T' | b'R') => {
                h = digits(&mut value, 2, 0, 23)?;
                value = value.strip_prefix(b":")?;
                min = digits(&mut value, 2, 0, 59)?;
                if field == b'T' {
                    value = value.strip_prefix(b":")?;
                    sec = digits(&mut value, 2, 0, 60)?;
                }
            }
            b's' if format == b"%s" => {
                let timestamp = digits(&mut value, 19, 0, i64::MAX)?;
                return Some((timestamp, value.is_empty()));
            }
            _ => return None,
        }
    }
    if twelve_hour && pm {
        h += 12;
    }
    let civil = civil_seconds(y, m, d, h, min, sec);
    // Resolve the local offset at the requested date, including seasonal changes.
    let mut stamp = civil;
    for _ in 0..3 {
        let start = match zone {
            // The C library of Windows knows no time before 1970.
            Zone::Host => stamp.max(0),
            _ => stamp,
        };
        let local = match zone.at(start) {
            Some((east, _)) => start + east,
            None => {
                let t = platform::calendar_time_signed(start, false)?;
                civil_seconds(
                    i64::from(t.tm_year) + 1900,
                    i64::from(t.tm_mon) + 1,
                    i64::from(t.tm_mday),
                    i64::from(t.tm_hour),
                    i64::from(t.tm_min),
                    i64::from(t.tm_sec),
                )
            }
        };
        let next = civil - (local - start);
        if next == stamp {
            break;
        }
        stamp = next;
    }
    Some((stamp, value.is_empty()))
}

fn scalar(s: impl ToString) -> Data {
    Data::Scalar(s.to_string().into_bytes())
}
fn assoc<'a>(values: impl Iterator<Item = (&'a str, &'a str)>) -> Data {
    Data::association(
        values
            .map(|(k, v)| (k.as_bytes().into(), v.as_bytes().into()))
            .collect(),
    )
}

/// Termcap names of the terminfo strings zeta reads (Src/Modules/termcap.c).
const TERMCAP_NAMES: &[(&str, &str)] = &[
    ("co", "cols"),
    ("li", "lines"),
    ("Co", "colors"),
    ("pa", "pairs"),
    ("it", "it"),
    ("am", "am"),
    ("xn", "xenl"),
    ("km", "km"),
    ("mi", "mir"),
    ("ms", "msgr"),
    ("cm", "cup"),
    ("AF", "setaf"),
    ("AB", "setab"),
    ("bl", "bel"),
    ("cr", "cr"),
    ("cl", "clear"),
    ("ce", "el"),
    ("cd", "ed"),
    ("ho", "home"),
    ("vi", "civis"),
    ("ve", "cnorm"),
    ("vs", "cvvis"),
    ("up", "cuu1"),
    ("do", "cud1"),
    ("le", "cub1"),
    ("bc", "cub1"),
    ("nd", "cuf1"),
    ("ku", "kcuu1"),
    ("kd", "kcud1"),
    ("kl", "kcub1"),
    ("kr", "kcuf1"),
    ("kh", "khome"),
    ("@7", "kend"),
    ("kI", "kich1"),
    ("kD", "kdch1"),
    ("kP", "kpp"),
    ("kN", "knp"),
    ("mb", "blink"),
    ("md", "bold"),
    ("me", "sgr0"),
    ("so", "smso"),
    ("se", "rmso"),
    ("us", "smul"),
    ("ue", "rmul"),
];

/// The termcap names of flags: `yes` or `no`.
const TERMCAP_FLAGS: &[(&str, &str)] = &[
    ("bw", "bw"),
    ("am", "am"),
    ("xb", "xsb"),
    ("xs", "xhp"),
    ("xn", "xenl"),
    ("eo", "eo"),
    ("gn", "gn"),
    ("hc", "hc"),
    ("km", "km"),
    ("hs", "hs"),
    ("in", "in"),
    ("da", "da"),
    ("db", "db"),
    ("mi", "mir"),
    ("ms", "msgr"),
    ("os", "os"),
    ("es", "eslok"),
    ("xt", "xt"),
    ("hz", "hz"),
    ("ul", "ul"),
    ("xo", "xon"),
    ("nx", "nxon"),
    ("5i", "mc5i"),
    ("HC", "chts"),
    ("NR", "nrrmc"),
    ("NP", "npc"),
    ("ND", "ndscr"),
    ("cc", "ccc"),
    ("ut", "bce"),
    ("hl", "hls"),
    ("YA", "xhpa"),
    ("YB", "crxm"),
    ("YC", "daisy"),
    ("YD", "xvpa"),
    ("YE", "sam"),
    ("YF", "cpix"),
    ("YG", "lpix"),
    ("bs", "OTbs"),
    ("ns", "OTns"),
    ("nc", "OTnc"),
    ("MT", "OTMT"),
    ("NL", "OTNL"),
    ("pt", "OTpt"),
    ("xr", "OTxr"),
];
/// The termcap names of numbers.
const TERMCAP_NUMBERS: &[(&str, &str)] = &[
    ("co", "cols"),
    ("it", "it"),
    ("li", "lines"),
    ("lm", "lm"),
    ("sg", "xmc"),
    ("pb", "pb"),
    ("vt", "vt"),
    ("ws", "wsl"),
    ("Nl", "nlab"),
    ("lh", "lh"),
    ("lw", "lw"),
    ("ma", "ma"),
    ("MW", "wnum"),
    ("Co", "colors"),
    ("pa", "pairs"),
    ("NC", "ncv"),
    ("ug", "OTug"),
];
/// More strings echotc sends. `$termcap` does not list them.
const TERMCAP_CALLS: &[(&str, &str)] = &[
    ("cm", "cup"),
    ("cs", "csr"),
    ("ch", "hpa"),
    ("cv", "vpa"),
    ("ic", "ich1"),
    ("al", "il1"),
    ("dc", "dch1"),
    ("dl", "dl1"),
    ("IC", "ich"),
    ("AL", "il"),
    ("DC", "dch"),
    ("DL", "dl"),
    ("DO", "cud"),
    ("RI", "cuf"),
    ("LE", "cub"),
    ("UP", "cuu"),
    ("do", "cud1"),
    ("sf", "ind"),
    ("sr", "ri"),
    ("SF", "indn"),
    ("SR", "rin"),
    ("sc", "sc"),
    ("rc", "rc"),
    ("mr", "rev"),
    ("mh", "dim"),
    ("mk", "invis"),
    ("as", "smacs"),
    ("ae", "rmacs"),
    ("ti", "smcup"),
    ("te", "rmcup"),
    ("ks", "smkx"),
    ("ke", "rmkx"),
    ("im", "smir"),
    ("ei", "rmir"),
    ("i2", "is2"),
    ("r1", "rs1"),
    ("r2", "rs2"),
    ("ct", "tbc"),
    ("st", "hts"),
    ("ta", "ht"),
    ("bt", "cbt"),
    ("cb", "el1"),
    ("ec", "ech"),
    ("AF", "setaf"),
    ("AB", "setab"),
    ("op", "op"),
    ("Sf", "setf"),
    ("Sb", "setb"),
    ("sa", "sgr"),
    ("SA", "smam"),
    ("RA", "rmam"),
    ("kb", "kbs"),
    ("k1", "kf1"),
    ("k2", "kf2"),
    ("k3", "kf3"),
    ("k4", "kf4"),
    ("k5", "kf5"),
    ("k6", "kf6"),
    ("k7", "kf7"),
    ("k8", "kf8"),
    ("k9", "kf9"),
    ("k;", "kf10"),
    ("kB", "kcbt"),
    ("vb", "flash"),
];

const SPECIAL_PARAMETERS: &[&str] = &[
    "PWD",
    "OLDPWD",
    "HISTCMD",
    "ZSH_SUBSHELL",
    "ZSH_EVAL_CONTEXT",
    "zsh_eval_context",
    "HISTSIZE",
    "SAVEHIST",
    "SECONDS",
    "RANDOM",
    "LINENO",
    "COLUMNS",
    "LINES",
    "path",
    "fpath",
    "argv",
    "pipestatus",
];
/// The IDs that the shell reads from the system.
const ID_PARAMETERS: [&str; 4] = ["UID", "EUID", "GID", "EGID"];

impl Modules {
    fn pending_parameter(&self, name: &str) -> bool {
        let (enabled, stub, _) = self.lookup('p', name, feature('p', name));
        stub && !enabled
    }

    fn listed_parameter(&self, name: &str) -> bool {
        let known = feature('p', name);
        let (enabled, stub, _) = self.lookup('p', name, known);
        stub || enabled && known.is_some_and(|(_, id)| !self.unset.has(id))
    }

    fn listed_parameters(&self) -> impl Iterator<Item = &str> {
        self.table_names()
            .chain(INDEX.by_name.iter().filter_map(|&(spec, _, id)| {
                let name = spec.strip_prefix("p:")?;
                (self.stubs.has(id) || self.enabled.has(id) && table_parameter(name).is_none())
                    .then_some(name)
            }))
            .chain(
                self.extra
                    .iter()
                    .flat_map(|map| map.keys().filter_map(|spec| spec.strip_prefix("p:"))),
            )
    }
}

impl Shell<'_> {
    pub(crate) fn parameter_autoload(&self, name: &str) -> bool {
        !self.variables.contains_key(name)
            && self.environment.get(name).is_none()
            && self.modules.pending_parameter(name)
    }

    pub(crate) fn private_needs_hide(&self, name: &str, p: &Parameter) -> bool {
        !p.hide_special
            && (SPECIAL_PARAMETERS.contains(&name)
                || params::readonly_special(name)
                || params::special_tie_partner(name).is_some()
                || !params::prompt_names(name).is_empty())
    }

    fn core_parameter_names(&self) -> impl Iterator<Item = &str> {
        SPECIAL_PARAMETERS
            .iter()
            .copied()
            .chain(ID_PARAMETERS)
            .chain([
                "!", "#", "$", "*", "-", "0", "?", "@", "ARGC", "PPID", "status", "TTYIDLE", "_",
            ])
            .chain(self.default_names())
            .chain([
                "HISTCHARS",
                "histchars",
                "PROMPT",
                "prompt",
                "PROMPT2",
                "PROMPT3",
                "PROMPT4",
                "PS1",
                "PS2",
                "PS3",
                "PS4",
            ])
            .chain(
                params::SPECIAL_TIES
                    .iter()
                    .filter_map(|&(scalar, array)| {
                        (self.startup_path_ties && !self.colon_ties_absent.contains(scalar))
                            .then_some([scalar, array])
                    })
                    .flatten(),
            )
    }

    pub(crate) fn parameter_names(&self) -> BTreeSet<&str> {
        self.variables
            .known()
            .map(|(name, _)| name.as_str())
            .chain(self.variables.fpath().map(|_| "FPATH"))
            .chain(
                self.environment
                    .names()
                    .filter(|name| params::identifier(name)),
            )
            .chain(self.core_parameter_names())
            .chain(self.modules.listed_parameters())
            .filter(|name| self.parameter_is_listed(name))
            .collect()
    }

    fn parameter_is_listed(&self, name: &str) -> bool {
        (name == "FPATH" && self.variables.fpath().is_some())
            || !self
                .variables
                .get(name)
                .is_some_and(|p| p.is_unset_special(name))
    }

    /// The type of one entry of `$parameters`. Naming it loads its module.
    pub(crate) fn parameter_entry_type(&mut self, name: &str) -> Option<Vec<u8>> {
        if self.parameter_autoload(name) {
            self.modules.resolve('p', name);
        }
        self.has_listed_parameter(name)
            .then(|| self.listed_binding_type(name).into_bytes())
    }

    pub(crate) fn has_listed_parameter(&self, name: &str) -> bool {
        self.parameter_is_listed(name)
            && (self.variables.contains_key(name)
                || params::identifier(name) && self.environment.get(name).is_some()
                || self.modules.listed_parameter(name)
                || self.core_parameter_names().any(|entry| entry == name))
    }

    pub(crate) fn listed_binding_type(&self, name: &str) -> String {
        if self.parameter_autoload(name) {
            return "undefined".into();
        }
        let p = self.variables.get(name);
        let local = self.scopes.iter().any(|scope| scope.contains_key(name))
            || p.is_some_and(|p| p.completion);
        let mut kind = self.binding_type(name, p, local);
        if p.is_some_and(|p| p.reference_depth.is_some())
            && let Ok((target, slot)) = self.reference_binding(name)
            && target != name
        {
            let local = self.scopes[..slot.unwrap_or(self.scopes.len())]
                .iter()
                .any(|scope| scope.contains_key(&target));
            let target_kind =
                self.binding_type(&target, self.binding_parameter(&target, slot), local);
            if !target_kind.is_empty() {
                kind.push('-');
                kind.push_str(&target_kind);
            }
        }
        kind
    }

    fn binding_type(&self, name: &str, p: Option<&Parameter>, local: bool) -> String {
        if p.is_some_and(|p| p.unset && !p.declared) {
            return String::new();
        }
        let clock = p.is_none()
            && matches!(name, "EPOCHSECONDS" | "EPOCHREALTIME" | "epochtime")
            && self.modules.available('p', name);
        let table = match p {
            None => self.table_parameter(name),
            Some(_) => None,
        };
        let (frozen, unique) = match table {
            Some(_) => self.modules.table_marks(name),
            None => (false, false),
        };
        let hidden_special = clock || table.is_some() || self.curses_parameter(name);
        let special = !p.is_some_and(|p| p.hide_special);
        let implicit;
        let p = if p.is_none() && !clock && table.is_none() {
            implicit = self.current(name);
            Some(&implicit)
        } else {
            p
        };
        let module = !self.variables.contains_key(name) && self.modules.available('p', name);
        let kind = match p {
            _ if special
                && (name == "pipestatus"
                    || self.is_path_tie(name)
                        && params::colon_tied_pair(name)
                            .is_some_and(|(_, array)| name == array)) =>
            {
                "array"
            }
            _ if module && matches!(name, "termcap" | "terminfo" | "widgets" | "langinfo") => {
                "association"
            }
            _ if module && name == "keymaps" => "array",
            Some(p) if p.reference_depth.is_some() => "nameref",
            Some(p) if p.completion && name == "CURRENT" => "integer",
            Some(p) => match (&p.number, &p.data) {
                (params::Numeric::Integer(_), _) => "integer",
                (params::Numeric::Fixed(_) | params::Numeric::Scientific(_), _) => "float",
                (_, Data::Association(_)) => "association",
                (_, Data::Array(_)) => "array",
                _ => "scalar",
            },
            None if clock => match name {
                "EPOCHSECONDS" => "integer",
                "EPOCHREALTIME" => "float",
                _ => "array",
            },
            None if table.is_some_and(|t| t.array) => "array",
            None if table.is_some() => "association",
            _ => "scalar",
        };
        let mut kind = kind.to_owned();
        if local {
            kind.push_str("-local");
        }
        if let Some(p) = p {
            p.push_layout(&mut kind);
        }
        if clock
            || table.is_some_and(|t| t.readonly)
            || frozen
            || p.is_some_and(|p| {
                p.readonly || p.completion && matches!(name, "QIPREFIX" | "QISUFFIX")
            })
            || special && params::readonly_special(name)
        {
            kind.push_str("-readonly");
        }
        if p.is_some_and(|p| p.tagged) {
            kind.push_str("-tag");
        }
        if p.is_some_and(|p| p.tied_to.is_some()) || special && self.is_path_tie(name) {
            kind.push_str("-tied");
        }
        if p.is_some_and(|p| p.exported) {
            kind.push_str("-export");
        }
        if unique || p.is_some_and(|p| p.unique) {
            kind.push_str("-unique");
        }
        if hidden_special && !self.unhidden_specials.contains(name)
            || p.is_some_and(|p| p.hide_attribute)
        {
            kind.push_str("-hide");
        }
        if clock
            || self.curses_parameter(name)
            || table.is_some() && self.modules.table_value_hidden(name)
            || p.is_some_and(|p| p.hide_value)
        {
            kind.push_str("-hideval");
        }
        if hidden_special
            || p.is_some_and(|p| p.database.is_some() || p.completion)
            || special
                && (params::readonly_special(name)
                    || self.is_path_tie(name)
                    || params::special_type(name).is_some_and(params::SpecialType::numeric)
                    || self.emulation == "zsh"
                        && (params::special_type(name).is_some()
                            || matches!(name, "argv" | "pipestatus")))
        {
            kind.push_str("-special");
        }
        kind
    }

    pub(crate) fn module_parameter(&self, name: &str) -> Option<Data> {
        key_span!(ModuleParameter);
        Some(match name {
            "zgdbm_tied" => Data::Array(
                self.variables
                    .iter()
                    .filter(|(_, p)| p.database.is_some())
                    .map(|(name, _)| name.as_bytes().to_vec())
                    .collect(),
            ),
            n if n.starts_with("ZFTP_") => return self.modules.ftp.parameter(n),
            "EPOCHSECONDS" => scalar(self.wall_secs()),
            "EPOCHREALTIME" => {
                let (seconds, nanos) = self.clock.wall_time();
                scalar(format!("{seconds}.{nanos:09}"))
            }
            "epochtime" => {
                let (seconds, nanos) = self.clock.wall_time();
                Data::Array(vec![
                    seconds.to_string().into_bytes(),
                    nanos.to_string().into_bytes(),
                ])
            }
            "aliases" => Data::shared_association(self.aliases.0.clone()),
            "galiases" => Data::shared_association(self.global_aliases.0.clone()),
            "saliases" => Data::shared_association(self.suffix_aliases.0.clone()),
            "dis_aliases" => Data::shared_association(self.disabled.aliases.0.clone()),
            "dis_galiases" => Data::shared_association(self.disabled.global.0.clone()),
            "dis_saliases" => Data::shared_association(self.disabled.suffix.0.clone()),
            "dirstack" => Data::Array(self.dir_stack.to_vec()),
            "nameddirs" => Data::shared_association(self.named_dirs.0.clone()),
            // zsh collects the accounts for an interactive shell only.
            "userdirs" => Data::association(if self.options.contains_id(opt!("interactive")) {
                platform::user_homes()
            } else {
                BTreeMap::new()
            }),
            "usergroups" => Data::association(platform::user_groups()),
            "reswords" | "dis_reswords" => {
                let disabled = name == "dis_reswords";
                let words = zeta_lex::KEYWORDS.iter().filter(|w| {
                    zeta_lex::reserved_word(w)
                        && (self.disabled.words & zeta_lex::keyword_bit(w) != 0) == disabled
                });
                Data::Array(words.map(|w| w.as_bytes().into()).collect())
            }
            "patchars" | "dis_patchars" => {
                let disabled = name == "dis_patchars";
                let operators = pattern::OPERATORS
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| (self.disabled.patterns & (1 << i) != 0) == disabled);
                Data::Array(operators.map(|(_, op)| op.as_bytes().into()).collect())
            }
            "historywords" => Data::Array(
                self.history
                    .word_list(self.options.contains_id(opt!("histlexwords"))),
            ),
            "functions_source" => self.functions.sources(),
            "dis_functions_source" => self.disabled.functions.sources(),
            "dis_functions" => Data::association(
                self.disabled
                    .functions
                    .iter()
                    .map(|(k, v)| (k.clone(), v.body_text()))
                    .collect(),
            ),
            "dis_builtins" => Data::association(
                self.disabled
                    .builtins
                    .iter()
                    .map(|key| {
                        let state = match std::str::from_utf8(key) {
                            Ok(name) if !builtins::is_core_builtin(name) => {
                                self.modules.builtin_state(name).unwrap_or("undefined")
                            }
                            _ => "defined",
                        };
                        (key.clone(), state.into())
                    })
                    .collect(),
            ),
            "functions" => Data::association(
                self.functions
                    .iter()
                    .map(|(k, v)| (k.clone(), v.listing()))
                    .collect(),
            ),
            "commands" => Data::association(self.command_paths()),
            "parameters" => Data::association(
                self.parameter_names()
                    .into_iter()
                    .map(|n| {
                        (
                            n.as_bytes().into(),
                            self.listed_binding_type(n).into_bytes(),
                        )
                    })
                    .collect(),
            ),
            "options" => {
                let state = |on| if on { "on" } else { "off" };
                let options = builtins::OPTION_NAMES.iter().enumerate().map(|(i, &s)| {
                    let (name, invert) = builtins::option_name(s);
                    let set = self.options.contains_id(builtins::OptionId::from_index(i));
                    (name, state(set != invert))
                });
                // The second names count as well, such as `braceexpand`.
                let aliases = builtins::OPTION_ALIASES.iter().map(|&name| {
                    let (key, invert) = builtins::option_key(name);
                    (name, state(self.options.contains(key) != invert))
                });
                assoc(options.chain(aliases))
            }
            "builtins" => {
                let mut map = BTreeMap::new();
                for name in builtins::BUILTINS {
                    map.insert(name.as_bytes().to_vec(), b"defined".to_vec());
                }
                for name in self.modules.builtin_names() {
                    let state = if builtins::is_core_builtin(name) {
                        "defined"
                    } else {
                        self.modules.builtin_state(name).unwrap_or("defined")
                    };
                    map.insert(name.as_bytes().to_vec(), state.as_bytes().to_vec());
                }
                for key in &self.disabled.builtins {
                    map.remove(key);
                }
                Data::association(map)
            }
            "modules" => assoc(self.modules.loaded.keys().map(|n| (n, "loaded"))),
            "widgets" => {
                let mut map: BTreeMap<_, _> = self
                    .widget_names()
                    .into_iter()
                    .map(|n| (n.into_bytes(), b"builtin".to_vec()))
                    .collect();
                for (n, f) in self.widgets.iter() {
                    map.insert(n.as_bytes().into(), [b"user:".as_slice(), f].concat());
                }
                for (n, (base, f)) in self.completion_widgets.iter() {
                    map.insert(
                        n.as_bytes().into(),
                        [b"completion:".as_slice(), base.as_bytes(), b":", f].concat(),
                    );
                }
                Data::association(map)
            }
            "keymaps" => Data::Array(self.keymaps.names().map(|s| s.as_bytes().into()).collect()),
            "history" => Data::association(
                self.earlier_events()
                    .map(|e| (e.number.to_string().into_bytes(), e.command.clone()))
                    .collect(),
            ),
            "functrace" | "funcsourcetrace" | "funcfiletrace" => Data::Array(
                self.callstack
                    .iter()
                    .rev()
                    .map(|frame| {
                        let (file, line) = if name == "functrace" {
                            &frame.caller_function
                        } else if name == "funcfiletrace" {
                            &frame.caller
                        } else {
                            &frame.source
                        };
                        // An eval keeps the line before its text begins.
                        let shown = usize::from(
                            name == "funcsourcetrace"
                                && !frame.function
                                && *frame.name == *b"(eval)",
                        );
                        format!("{file}:{}", line + shown).into_bytes()
                    })
                    .collect(),
            ),
            "funcstack" => Data::Array(
                self.callstack
                    .iter()
                    .rev()
                    .map(|f| f.name.clone())
                    .collect(),
            ),
            "jobdirs" | "jobstates" | "jobtexts" => self.jobs.parameter(name),
            "exint" => scalar(42),
            "exstr" => scalar("example"),
            "exarr" => Data::Array(vec![b"example".to_vec(), b"array".to_vec()]),
            "errnos" => Data::Array(system::errnos()),
            "sysparams" => Data::association(BTreeMap::from([
                (
                    b"ppid".into(),
                    platform::readiness::parent_pid().to_string().into_bytes(),
                ),
                (
                    b"procsubstpid".into(),
                    self.modules.procsubst_pid.to_string().into_bytes(),
                ),
                (
                    b"pid".into(),
                    self.signal_pid(std::process::id()).to_string().into_bytes(),
                ),
            ])),
            "langinfo" => self.locale_info(),
            "terminfo" => Data::association(self.terminal_entry().values),
            "termcap" => Data::association(self.termcap_caps()),
            "zcurses_windows" => self.modules.curses.names(),
            "zcurses_attrs" => curses::attributes(),
            "zcurses_colors" => curses::colors(),
            "zcurses_keycodes" => curses::keycodes(),
            "ZCURSES_COLORS" => scalar(self.modules.curses.color_counts().0),
            "ZCURSES_COLOR_PAIRS" => scalar(self.modules.curses.color_counts().1),
            "mapfile" => Data::association(self.mapfile_scan(false)),
            ".zle.hlgroups" => Data::shared_association(self.hlgroups.0.clone()),
            ".zle.sgr" => Data::association(
                self.hlgroups
                    .keys()
                    .filter_map(|k| self.hlgroup_sgr(k).map(|v| (k.clone(), v)))
                    .collect(),
            ),
            ".zle.esc" => Data::association(
                self.hlgroups
                    .keys()
                    .filter_map(|k| self.hlgroup_esc(k).map(|v| (k.clone(), v)))
                    .collect(),
            ),
            "LOGCHECK" if self.modules.loaded.contains_key("zsh/watch") => scalar(60),
            "WATCHFMT" if self.modules.loaded.contains_key("zsh/watch") => {
                scalar("%n has %a %l from %m")
            }
            _ => return None,
        })
    }
    pub(crate) fn mapfile_exists(&self, key: &[u8], fds: &Descriptors) -> bool {
        self.mapfile_open(key, fds).is_some()
    }
    fn mapfile_open(&self, key: &[u8], fds: &Descriptors) -> Option<(std::fs::File, u64)> {
        if key.is_empty() {
            return None;
        }
        let native = word::native(key).ok()?;
        let path = word::file_path(&self.place(), native);
        let file = self.open_to_read(native, &path, fds).ok()?;
        let meta = file.metadata().ok()?;
        (!meta.is_dir()).then_some((file, meta.len()))
    }
    pub(crate) fn mapfile_read(&self, key: &[u8], fds: &Descriptors) -> Option<Vec<u8>> {
        let (file, _) = self.mapfile_open(key, fds)?;
        zeta_lex::read_bounded(file, zeta_lex::MAX_SOURCE_BYTES).ok()
    }
    pub(crate) fn mapfile_write(
        &self,
        key: &[u8],
        value: &[u8],
        append: bool,
        fds: &Descriptors,
    ) -> Result<()> {
        if key.is_empty() {
            return Err(Fault::error("mapfile: empty filename"));
        }
        let native = word::native(key)?;
        let path = word::file_path(&self.place(), native);
        let opts = platform::FileOpen {
            write: true,
            create: true,
            append,
            truncate: !append,
            ..Default::default()
        };
        let mut file = self
            .open_file(native, &path, &opts, fds)
            .map_err(|e| Fault::path(&String::from_utf8_lossy(key), e))?;
        file.write_all(value)
            .map_err(|e| Fault::path(&String::from_utf8_lossy(key), e))?;
        Ok(())
    }
    pub(crate) fn mapfile_unset(&self, key: &[u8]) -> Result<()> {
        if key.is_empty() {
            return Ok(());
        }
        let path = word::file_path(&self.place(), word::native(key)?);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Fault::path(&String::from_utf8_lossy(key), e)),
        }
    }
    pub(crate) fn mapfile_scan(&self, keys_only: bool) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let mut map = BTreeMap::new();
        let Ok(entries) = std::fs::read_dir(self.place()) else {
            return map;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().as_encoded_bytes().to_vec();
            // Avoid opening special files such as FIFOs during enumeration.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !(kind.is_file() || kind.is_symlink() && entry.path().is_file()) {
                continue;
            }
            if keys_only {
                map.insert(name, Vec::new());
                continue;
            }
            let Some((file, size)) = self.mapfile_open(&name, &Descriptors::new()) else {
                continue;
            };
            // A readable name remains a key even when its value exceeds the
            // shell's read limit. Keep the bounded read for growing files.
            if size > zeta_lex::MAX_SOURCE_BYTES {
                map.insert(name, Vec::new());
            } else if let Ok(content) = zeta_lex::read_bounded(file, zeta_lex::MAX_SOURCE_BYTES) {
                map.insert(name, content);
            }
        }
        map
    }
    pub(crate) fn nearcolor_mode(&self) -> Option<zle::NearColor> {
        if !self.modules.loaded.contains_key("zsh/nearcolor")
            || self.nearcolor_autoloaded && self.truecolor_terminal()
        {
            return None;
        }
        self.terminal_palette()
    }
    /// A hex colour on a terminal of 256 or 88 colours without the truecolor
    /// extension loads zsh/nearcolor (match_colour in Src/prompt.c).
    pub(crate) fn autoload_nearcolor(&mut self) -> Option<zle::NearColor> {
        if self.modules.loaded.contains_key("zsh/nearcolor") {
            return self.nearcolor_mode();
        }
        if self.truecolor_terminal() || self.current("TERM").data.scalar().is_empty() {
            return None;
        }
        let mode = self.terminal_palette()?;
        let entry = self.terminal_entry();
        if !matches!(entry.get(b"colors")?.as_slice(), b"256" | b"88")
            || !self.modules.load("zsh/nearcolor", false)
        {
            return None;
        }
        self.nearcolor_autoloaded = true;
        Some(mode)
    }
    fn truecolor_terminal(&self) -> bool {
        let extensions = self.current(".term.extensions");
        if extensions.unset {
            return false;
        }
        extensions
            .data
            .fields()
            .iter()
            .find_map(|e| match e.strip_prefix(b"-") {
                Some(name) => (name == b"truecolor").then_some(false),
                None => (e == b"truecolor").then_some(true),
            })
            .unwrap_or(false)
    }
    fn terminal_palette(&self) -> Option<zle::NearColor> {
        let colorterm = self.current("COLORTERM");
        if !colorterm.unset {
            let value = colorterm.data.scalar();
            if value.eq_ignore_ascii_case(b"truecolor") || value.eq_ignore_ascii_case(b"24bit") {
                return None;
            }
        }
        let term = self.current("TERM");
        let term_bytes = if term.unset {
            Vec::new()
        } else {
            term.data.scalar()
        };
        if let Ok(name) = std::str::from_utf8(&term_bytes) {
            if name == "direct" || name.ends_with("-direct") || name.contains("-direct-") {
                return None;
            }
            if name.contains("88color") || name == "rxvt-unicode" {
                return Some(zle::NearColor::Colors88);
            }
        }
        if let Some(colors) = self.terminal_colors(&term_bytes) {
            if colors >= 0x100_0000 {
                return None;
            }
            if colors == 88 {
                return Some(zle::NearColor::Colors88);
            }
        }
        Some(zle::NearColor::Colors256)
    }
    /// What region highlighting needs to write colours: zsh/nearcolor, the
    /// truecolor extension (truecolor_terminal), terminfo's colour count and
    /// the zle_highlight colour codes.
    pub(crate) fn highlight_palette(&self) -> zle::Palette {
        let fields = |name: &str| {
            let value = self.current(name);
            if value.unset {
                Vec::new()
            } else {
                value.data.fields()
            }
        };
        let mut palette = zle::Palette::new(
            self.nearcolor_mode(),
            self.truecolor_terminal(),
            self.terminal_colors(&self.current("TERM").data.scalar()),
        );
        palette.set_codes(&fields("zle_highlight"));
        palette
    }
    /// $termcap: the terminfo strings under their termcap names, and the
    /// colour count as Co, as zsh/termcap reads them from the database.
    fn termcap_caps(&self) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let entry = self.terminal_entry();
        TERMCAP_NAMES
            .iter()
            .filter_map(|(tc, name)| {
                Some((tc.as_bytes().to_vec(), entry.get(name.as_bytes())?.clone()))
            })
            .collect()
    }
    pub(crate) fn hlgroup_sgr(&self, key: &[u8]) -> Option<Vec<u8>> {
        let spec = match self.hlgroups.get(key) {
            Some(value) => std::str::from_utf8(value).ok()?,
            None => std::str::from_utf8(key).ok()?,
        };
        let sgr = zle::parse_highlight_sgr(spec, Some(&self.hlgroups), self.nearcolor_mode())?;
        Some(sgr.into_bytes())
    }
    pub(crate) fn hlgroup_esc(&self, key: &[u8]) -> Option<Vec<u8>> {
        let sgr = self.hlgroup_sgr(key)?;
        let mut esc = Vec::with_capacity(sgr.len() + 3);
        esc.extend_from_slice(b"\x1b[");
        esc.extend_from_slice(&sgr);
        esc.push(b'm');
        Some(esc)
    }
    fn locale_info(&self) -> Data {
        #[cfg(any(target_os = "linux", windows))]
        {
            Data::association(platform::locale_info(&self.environment))
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            assoc([("CODESET", "UTF-8")].into_iter())
        }
    }
    pub(crate) fn rand48(&mut self, name: &str) -> Result<Number> {
        if !self.modules.resolve('f', "rand48") {
            return Err(Fault::error("unknown function: rand48"));
        }
        // zsh stores the three erand48 words low first, each as four hex digits.
        let seed = if name.is_empty() {
            self.modules.rand48_seed
        } else {
            if !params::identifier(name) {
                return Err(Fault::error(format!("not an identifier: {name}")));
            }
            self.get(name).and_then(|value| {
                let bytes = value.scalar();
                let digits = bytes.get(..12)?;
                if !digits.iter().all(u8::is_ascii_hexdigit) {
                    return None;
                }
                digits
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .rev()
                    .try_fold(0u64, |acc, word| {
                        let part = u64::from_str_radix(std::str::from_utf8(word).ok()?, 16).ok()?;
                        Some((acc << 16) | part)
                    })
            })
        };
        let seed = seed.unwrap_or_else(|| {
            (0..3).fold(0, |acc, i| {
                acc | (u64::from(self.next_random()) << (16 * i))
            })
        });
        const MODULUS: u64 = 1 << 48;
        let next = seed.wrapping_mul(0x5deece66d).wrapping_add(11) & (MODULUS - 1);
        if name.is_empty() {
            self.modules.rand48_seed = Some(next);
        } else {
            let value = format!(
                "{:04x}{:04x}{:04x}",
                next as u16,
                (next >> 16) as u16,
                next >> 32
            );
            self.assign(name, scalar(value), false, &self.math_fds.clone())?;
        }
        Ok(Number::Float(next as f64 / MODULUS as f64))
    }

    pub(crate) fn math_function(
        &mut self,
        name: &str,
        args: &[Number],
        expression: &str,
    ) -> Result<Number> {
        if !self.modules.resolve('f', name) {
            self.autoload_result()?;
            return Err(Fault::error(format!("unknown function: {name}")));
        }
        let x = args.first().copied().unwrap_or(Number::Int(0));
        let a = x.float();
        let wrong = || Fault::error(format!("wrong number of arguments: {expression}"));
        if name == "systell" {
            // zsh/system math_systell: lseek(fd, 0, SEEK_CUR), -1 when that fails.
            if args.len() != 1 {
                return Err(wrong());
            }
            let Some(fd) = i32::try_from(x.integer()).ok().filter(|&fd| fd >= 0) else {
                return Err(Fault::error("file descriptor out of range"));
            };
            let position = platform::file(&self.math_fds, fd).and_then(|mut f| f.stream_position());
            return Ok(Number::Int(position.map_or(-1, |p| p as i64)));
        }
        if name == "sum" {
            // zsh/example math_sum: a float once an argument is one, else an integer.
            if args.is_empty() {
                return Err(wrong());
            }
            let float = args.iter().any(|n| matches!(n, Number::Float(_)));
            return Ok(if float {
                Number::Float(args.iter().map(|n| n.float()).sum())
            } else {
                Number::Int(args.iter().fold(0, |sum, n| sum.wrapping_add(n.integer())))
            });
        }
        if name == "signgam" {
            if !args.is_empty() {
                return Err(wrong());
            }
            return Ok(Number::Int(platform::gamma_sign()));
        }
        if args.len() == 2 {
            let b = args[1].float();
            return Ok(Number::Float(match name {
                "atan" => a.atan2(b),
                "copysign" => a.copysign(b),
                "hypot" => a.hypot(b),
                "fmod" => a % b,
                "ldexp" | "scalb" => platform::scale(a, args[1].integer() as i32),
                "nextafter" => platform::next_after(a, b),
                "jn" | "yn" => platform::bessel(name == "yn", args[0].integer() as i32, b),
                _ => return Err(wrong()),
            }));
        }
        if args.len() != 1 {
            return Err(wrong());
        }
        Ok(Number::Float(match name {
            "abs" => match x {
                Number::Int(i) => return Ok(Number::Int(i.wrapping_abs())),
                _ => a.abs(),
            },
            // Like the others it gets a floating point number.
            "int" => return Ok(Number::Int(Number::Float(a).integer())),
            "isinf" => return Ok(Number::Int(a.is_infinite().into())),
            "isnan" => return Ok(Number::Int(a.is_nan().into())),
            "fabs" => a.abs(),
            "float" => a,
            "acos" => a.acos(),
            "acosh" => a.acosh(),
            "asin" => a.asin(),
            "asinh" => a.asinh(),
            "atan" => a.atan(),
            "atanh" => a.atanh(),
            "cbrt" => a.cbrt(),
            "ceil" => a.ceil(),
            "cos" => a.cos(),
            "cosh" => a.cosh(),
            "exp" => a.exp(),
            "expm1" => a.exp_m1(),
            "floor" => a.floor(),
            "gamma" | "lgamma" => platform::gamma(a, name == "lgamma"),
            "log" => a.ln(),
            "log1p" => a.ln_1p(),
            "log2" => a.log2(),
            "erf" | "erfc" => platform::error_function(a, name == "erfc"),
            "j0" | "j1" => platform::bessel(false, i32::from(name == "j1"), a),
            "y0" | "y1" => platform::bessel(true, i32::from(name == "y1"), a),
            "ilogb" => return Ok(Number::Int(platform::exponent(a).1.into())),
            "logb" => platform::exponent(a).0,
            "log10" => a.log10(),
            "rint" => a.round_ties_even(),
            "sin" => a.sin(),
            "sinh" => a.sinh(),
            "sqrt" => a.sqrt(),
            "tan" => a.tan(),
            "tanh" => a.tanh(),
            _ => return Err(wrong()),
        }))
    }
    pub(crate) fn module_builtin(
        &mut self,
        name: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        use builtins::BuiltinId as Id;
        let id = Id::lookup(name).expect("dispatched builtin");
        let named = |result: Result<i32>| {
            result.map_err(|error| Fault {
                builtin: error.builtin.or(Some(name)),
                ..error
            })
        };
        match id {
            Id::Zpty => self.zpty(args, fds),
            Id::Ztie | Id::Zuntie | Id::Zgdbmpath => self.database_builtin(name, args, fds),
            Id::Ztcp | Id::Zsocket => self.socket_builtin(name, args, fds),
            Id::Zftp => self.zftp(args, fds),
            Id::Zcurses => self.zcurses(args, fds),
            Id::Compdescribe
            | Id::Compgroups
            | Id::Comptags
            | Id::Comptry
            | Id::Compvalues
            | Id::Comparguments
            | Id::Compfiles
            | Id::Compquote => self.computil(name, args, fds),
            Id::Compadd | Id::Compset => self.completion_builtin(name, args, fds),
            Id::Compctl => self.compctl(args, fds),
            Id::Compcall => self.compcall(args, fds),
            Id::Echotc => named(self.echotc(args, fds)),
            Id::Hashinfo | Id::Mem | Id::Patdebug => self.diagnostic(name, args, fds),
            Id::Zregexparse => self.zregexparse(args, fds),
            Id::Zformat => self.zformat(args, fds).map_err(|e| Fault {
                builtin: Some("zformat"),
                ..e
            }),
            Id::Zstyle => self.zstyle(args, fds),
            Id::Zparseopts => self.zparseopts(args, fds),
            Id::Strftime => named(self.strftime(args, fds)),
            Id::Sysopen => named(self.sysopen(args, fds)),
            Id::Sysread | Id::Syswrite | Id::Sysseek => named(self.sysio(name, args, fds)),
            Id::Syserror => named(self.syserror(args, fds)),
            Id::Zselect => named(self.zselect(args, fds)),
            Id::Sleep => self.sleep(args, fds),
            Id::Zsystem => named(self.zsystem(args, fds)),
            Id::Example => self.example(args, fds),
            Id::Zgetattr | Id::Zsetattr | Id::Zdelattr | Id::Zlistattr => {
                self.attr_builtin(name, args, fds)
            }
            Id::Clone => self.clone_builtin(args, fds),
            Id::Echoti => {
                let fault = |text: String| Fault {
                    builtin: Some("echoti"),
                    ..Fault::error(text)
                };
                let args = skip_option_end(args);
                let Some((cap, params)) = args.split_first() else {
                    return Err(fault("not enough arguments".into()));
                };
                let entry = self.terminal_entry();
                if entry.values.is_empty() {
                    return Ok(1);
                }
                let Some(value) = entry.output(cap) else {
                    return Err(fault(format!(
                        "no such terminfo capability: {}",
                        String::from_utf8_lossy(cap)
                    )));
                };
                if entry.is_string(cap) && params.len() > 9 {
                    return Err(fault("too many arguments".into()));
                }
                let value = if params.is_empty() || !entry.is_string(cap) {
                    value
                } else {
                    terminfo::parameterize(&value, &terminfo::parameters(cap, params))
                };
                platform::file(fds, 1)?.write_all(&value)?;
                Ok(0)
            }
            Id::Stat | Id::Zstat => self.zstat(name, args, fds),
            Id::Chgrp
            | Id::Chmod
            | Id::Chown
            | Id::Ln
            | Id::Mkdir
            | Id::Mv
            | Id::Rm
            | Id::Rmdir
            | Id::Sync
            | Id::ZfChgrp
            | Id::ZfChmod
            | Id::ZfChown
            | Id::ZfLn
            | Id::ZfMkdir
            | Id::ZfMv
            | Id::ZfRm
            | Id::ZfRmdir
            | Id::ZfSync => self.files_builtin(name, args, fds),
            Id::PcreCompile | Id::PcreMatch | Id::PcreStudy => self.pcre_builtin(name, args, fds),
            Id::Log => self.log_builtin(args, fds),
            Id::Sched => self.sched_builtin(args, fds),
            Id::Zprof => self.zprof_builtin(args, fds),
            _ => Err(Fault::error(format!("{name}: unsupported operation"))),
        }
    }
    fn sysopen(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut opts = platform::FileOpen::default();
        let mut flags = SystemOpenFlags::default();
        let mut write = false;
        let mut read = false;
        let mut dest = None;
        let mut open_options = None;
        let mut mode = None;
        while let Some((flag, tail)) = args.split_first() {
            if !flag.starts_with(b"-") || flag.get(1).is_some_and(u8::is_ascii_digit) {
                break;
            }
            args = tail;
            if matches!(flag.as_slice(), b"-" | b"--") {
                break;
            }
            for (index, &f) in flag.iter().enumerate().skip(1) {
                match f {
                    b'r' => read = true,
                    b'w' => write = true,
                    b'a' => {
                        opts.append = true;
                        write = true;
                    }
                    b'u' | b'o' | b'm' => {
                        let v = option_value(&flag[index + 1..], &mut args)?;
                        let s = std::str::from_utf8(v)
                            .map_err(|_| Fault::error("invalid option argument"))?;
                        match f {
                            b'u' => dest = Some(s),
                            b'm' => mode = Some(s),
                            _ => open_options = Some(s),
                        }
                        break;
                    }
                    _ => return Err(Fault::error("bad sysopen option")),
                }
            }
        }
        check_arity(args, 1, 1)?;
        let target = dest.ok_or_else(|| Fault::error("file descriptor not specified"))?;
        let explicit = match target.as_bytes() {
            [n] if n.is_ascii_digit() => Some(i32::from(n - b'0')),
            digits if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) => None,
            _ => {
                system_parameter(target.as_bytes())?;
                None
            }
        };
        if let Some(options) = open_options {
            for key in options.split(',') {
                let lower = key.to_ascii_lowercase();
                let name = lower.strip_prefix("o_").unwrap_or(&lower);
                match name {
                    // Rust opens non-inheritable host handles by default.
                    "cloexec" => {}
                    "nofollow" => flags.nofollow = true,
                    "sync" => flags.sync = true,
                    "noatime" => flags.noatime = true,
                    "nonblock" => flags.nonblock = true,
                    "creat" | "create" => opts.create = true,
                    "trunc" | "truncate" => opts.truncate = true,
                    "excl" => opts.exclusive = true,
                    _ => {
                        let key = &key[key.len() - name.len()..];
                        return Err(Fault::error(format!("unsupported option: {key}")));
                    }
                }
            }
        }
        if let Some(mode) = mode {
            opts.mode = Some(
                u32::from_str_radix(mode, 8)
                    .ok()
                    .filter(|_| mode.len() >= 3 && mode.bytes().all(|b| matches!(b, b'0'..=b'7')))
                    .ok_or_else(|| Fault::error(format!("invalid mode {mode}")))?,
            );
        }
        if explicit.is_none() && self.current(target).readonly {
            return Err(Fault::read_only(target));
        }
        let fd = match explicit {
            Some(fd) => fd,
            None => self.unused_descriptor(fds)?,
        };
        let operand = &args[0];
        let native = word::native(operand)?;
        let path = self.locate(native);
        opts.read = read || !write;
        opts.write = write;
        self.modules.last_errno = 0;
        let opened = match self.named_descriptor(native, fds) {
            None => system_open(opts, &path, None, &self.environment, flags),
            Some(None) => Err(io::ErrorKind::NotFound.into()),
            Some(Some(_)) if opts.exclusive => Err(io::ErrorKind::AlreadyExists.into()),
            Some(file) => system_open(opts, &path, file, &self.environment, flags),
        };
        let file = opened.map_err(|e| {
            let errno = system::host_errno(&e);
            self.modules.last_errno = errno;
            Fault {
                code: 2,
                ..Fault::error(format!(
                    "can't open file {}: {}",
                    String::from_utf8_lossy(operand),
                    system::errno_diagnostic(errno),
                ))
            }
        })?;
        if explicit.is_none() {
            self.assign(target, scalar(fd), false, fds)?;
        }
        self.persist_descriptor(fd, Some(Arc::new(file)));
        Ok(0)
    }
    fn sysio(
        &mut self,
        name: &'static str,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let mut input = 0;
        let mut output = if name == "syswrite" { Some(1) } else { None };
        let mut size = 8192usize;
        let mut count = None;
        let mut whence = b"start".as_slice();
        let mut timeout = None;
        while let Some([b'-', flag, tail @ ..]) = args.first().map(Vec::as_slice) {
            if flag.is_ascii_digit() {
                break;
            }
            args = &args[1..];
            if *flag == b'-' && tail.is_empty() {
                break;
            }
            let val = option_value(tail, &mut args)?;
            let text = std::str::from_utf8(val).map_err(|_| Fault::error("invalid argument"))?;
            match (name, *flag) {
                ("sysread", b'i') | ("sysseek", b'u') => input = nonnegative(text)?,
                ("sysread" | "syswrite", b'o') => output = Some(nonnegative(text)?),
                ("sysread", b's') => size = nonnegative(text)? as usize,
                ("sysread" | "syswrite", b'c') => count = Some(system_parameter(val)?),
                ("sysread", b't') => {
                    let milliseconds = (self.math(text)?.float() * 1000.0).trunc();
                    timeout = (milliseconds >= 0.0)
                        .then(|| std::time::Duration::from_millis(milliseconds as u64));
                }
                ("sysseek", b'w') => {
                    whence = match val {
                        b"start" | b"0" => b"start",
                        b"current" | b"1" => b"current",
                        b"end" | b"2" => b"end",
                        _ => {
                            let message = format!("unknown argument to -w: {text}");
                            return Err(system::named(name, message));
                        }
                    }
                }
                _ => return Err(Fault::error("invalid option")),
            }
        }
        check_arity(args, usize::from(name != "sysread"), 1)?;
        let mut status = 0;
        let n = match (name, args) {
            ("syswrite", [v]) => {
                let (written, error) = write_bytes(fds, output.unwrap(), v);
                if let Some(e) = error {
                    status = self.io_failure(e);
                }
                written as i64
            }
            ("sysread", [] | [_]) => {
                if size > 64 * 1024 * 1024 {
                    return Err(Fault::error("read size too large"));
                }
                let p = match args.first() {
                    Some(v) => system_parameter(v)?,
                    None => "REPLY",
                };
                let mut data = vec![0; size];
                let read = (|| -> io::Result<Option<usize>> {
                    let mut file = platform::file(fds, input)?;
                    if let Some(t) = timeout
                        && !self.input_within(file, input, t, fds)?
                    {
                        return Ok(None);
                    }
                    file.read(&mut data).map(Some)
                })();
                match read {
                    Ok(None) => return Ok(4),
                    Err(_) if self.jump.is_some() => return Ok(self.last),
                    Err(e) => {
                        status = self.io_failure(e);
                        -1
                    }
                    Ok(Some(n)) => {
                        data.truncate(n);
                        if n == 0 {
                            status = 5;
                        }
                        if let Some(fd) = output
                            && n > 0
                        {
                            let (written, error) = write_bytes(fds, fd, &data);
                            if let Some(e) = error {
                                self.io_failure(e);
                                status = 3;
                                if !args.is_empty() {
                                    self.assign(
                                        p,
                                        Data::Scalar(data.split_off(written)),
                                        false,
                                        fds,
                                    )?;
                                }
                                if let Some(p) = count {
                                    self.assign(p, scalar(n - written), false, fds)?;
                                }
                                return Ok(status);
                            }
                        } else if output.is_none() {
                            self.assign(p, Data::Scalar(data), false, fds)?;
                        }
                        n as i64
                    }
                }
            }
            ("sysseek", [v]) => {
                let n = self.math(&String::from_utf8_lossy(v))?.integer();
                let pos = match whence {
                    b"start" if n < 0 => {
                        self.modules.last_errno = libc::EINVAL;
                        return Ok(2);
                    }
                    b"start" => SeekFrom::Start(n as u64),
                    b"current" => SeekFrom::Current(n),
                    _ => SeekFrom::End(n),
                };
                return Ok(
                    match platform::file(fds, input).and_then(|mut f| f.seek(pos)) {
                        Ok(_) => 0,
                        Err(e) => self.io_failure(e),
                    },
                );
            }
            _ => unreachable!("validated system I/O operands"),
        };
        if let Some(p) = count {
            self.assign(p, scalar(n), false, fds)?;
        }
        Ok(status)
    }

    /// Wait for input. A signal runs its trap meanwhile and the wait goes on,
    /// unless the trap or an interrupt ends the command.
    pub(crate) fn input_within(
        &mut self,
        file: &std::fs::File,
        fd: i32,
        time: std::time::Duration,
        fds: &Descriptors,
    ) -> io::Result<bool> {
        let start = std::time::Instant::now();
        loop {
            if self.interruptible() && self.signal_ready() {
                self.pending_signals(fds);
                if self.jump.is_some() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
            }
            let left = time.saturating_sub(start.elapsed());
            let step = if self.interruptible() {
                left.min(std::time::Duration::from_millis(25))
            } else {
                left
            };
            let ready = if self.modules.sockets.contains_key(&fd) {
                platform::socket::ready(file, step)
            } else {
                platform::ready(file, step)
            };
            match ready {
                Ok(false) if left > step => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                ready => return ready,
            }
        }
    }

    fn io_failure(&mut self, e: io::Error) -> i32 {
        self.modules.last_errno = match e.kind() {
            io::ErrorKind::PermissionDenied => libc::EBADF,
            io::ErrorKind::InvalidInput => libc::EINVAL,
            io::ErrorKind::BrokenPipe => libc::EPIPE,
            _ => e.raw_os_error().unwrap_or(libc::EBADF),
        };
        2
    }
    fn strftime(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let fail = |message: String| system::named("strftime", message);
        let mut dest = None;
        let mut reverse = false;
        let mut quiet = false;
        let mut newline = true;
        while let Some([b'-', flags @ ..]) = args.first().map(Vec::as_slice) {
            if flags.first().is_some_and(u8::is_ascii_digit) {
                break;
            }
            args = &args[1..];
            if flags.is_empty() || flags == b"-" {
                break;
            }
            for (i, flag) in flags.iter().enumerate() {
                match flag {
                    b'n' => newline = false,
                    b'r' => reverse = true,
                    b'q' => quiet = true,
                    b's' => {
                        let p = option_value(&flags[i + 1..], &mut args)?;
                        dest = Some(p);
                        break;
                    }
                    _ => return Err(fail(format!("bad option: -{}", char::from(*flag)))),
                }
            }
        }
        check_arity(args, 1, 3)?;
        let (format, stamps) = args.split_first().unwrap();
        let dest = dest.map(system_parameter).transpose()?;
        let zone = self.zone_of_strftime();
        let s = if reverse {
            let Some(value) = stamps.first() else {
                return Err(Fault::error("timestring expected"));
            };
            let Some((stamp, complete)) = reverse_time(format, value, &zone) else {
                if quiet {
                    return Ok(1);
                }
                return Err(Fault::error("format not matched"));
            };
            if !complete && !quiet {
                self.report_at(
                    Fault {
                        builtin: Some("strftime"),
                        ..Fault::error("warning: input string not completely matched")
                    },
                    fds,
                    self.line,
                );
            }
            newline = true;
            stamp.to_string()
        } else {
            let parse = |v: &[u8]| {
                let value = String::from_utf8_lossy(v);
                value
                    .trim_start_matches(|c: char| c.is_ascii_whitespace())
                    .parse::<i64>()
                    .map_err(|err| {
                        use std::num::IntErrorKind;
                        let message = match err.kind() {
                            IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => {
                                "numerical result out of range"
                            }
                            _ => "invalid decimal number",
                        };
                        Fault::error(format!("{value}: {message}"))
                    })
            };
            let (sec, ns) = if let Some(value) = stamps.first() {
                let sec = parse(value)?;
                let mut ns = 0;
                if let Some(value) = stamps.get(1) {
                    ns = parse(value)?;
                    if !(0..1_000_000_000).contains(&ns) {
                        return Err(Fault::error(format!(
                            "{}: invalid nanosecond value",
                            String::from_utf8_lossy(value)
                        )));
                    }
                }
                (sec, ns as u64)
            } else {
                let (seconds, nanos) = self.clock.wall_time();
                (seconds, u64::from(nanos))
            };
            format_time_signed(format, sec, ns, zone.at(sec).as_ref())?
        };
        if let Some(p) = dest {
            self.assign(p, scalar(s), false, fds)?;
        } else {
            let mut out = platform::file(fds, 1)?;
            out.write_all(s.as_bytes())?;
            if newline {
                writeln!(out)?;
            }
        }
        Ok(0)
    }

    fn assign_stat_array(
        &mut self,
        name: &str,
        values: Vec<Vec<u8>>,
        fds: &Descriptors,
    ) -> Result<()> {
        if !params::identifier(name) {
            return Err(self.abort_builtin(None, format!("not an identifier: {name}")));
        }
        self.with_reference(name, |sh, target| {
            let mut p = sh.current(target);
            if p.readonly {
                return Err(Fault::read_only(target));
            }
            // zsh's setaparam fills an existing association from key/value
            // pairs (D07 workers/50150: `typeset -A h; zstat -nA h`).
            p.data = if matches!(p.data, Data::Association(_)) {
                if !values.len().is_multiple_of(2) {
                    return Err(Fault::error(
                        "bad set of key/value pairs for associative array",
                    ));
                }
                let mut pairs = values.into_iter();
                let mut map = BTreeMap::new();
                while let (Some(k), Some(v)) = (pairs.next(), pairs.next()) {
                    map.insert(k, v);
                }
                Data::association(map)
            } else {
                Data::Array(values)
            };
            p.number = params::Numeric::None;
            p.numeric_value = None;
            sh.store_param(target, p, fds)
        })
    }

    fn assign_stat_hash(
        &mut self,
        name: &str,
        entries: params::Association,
        fds: &Descriptors,
    ) -> Result<()> {
        if !params::identifier(name) {
            return Err(Fault::error(format!("not an identifier: {name}")));
        }
        self.with_reference(name, |sh, target| {
            let mut p = sh.current(target);
            if p.readonly {
                return Err(Fault::read_only(target));
            }
            p.data = Data::user_association(entries);
            p.number = params::Numeric::None;
            p.numeric_value = None;
            sh.store_param(target, p, fds)
        })
    }

    fn zstat(&mut self, cmd: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let builtin = Some(if cmd == "stat" { "stat" } else { "zstat" });
        let fail = |msg: String| Fault {
            builtin,
            ..Fault::error(msg)
        };
        let wrap = |e: Fault| Fault { builtin, ..e };
        let mut array_dest: Option<&str> = None;
        let mut hash_dest: Option<&str> = None;
        let mut fd_arg: Option<i32> = None;
        let mut time_format: Option<&[u8]> = None;
        let mut element: Option<usize> = None;
        let mut follow = true;
        let mut list_elements = false;
        let mut show_name_opt: Option<bool> = None;
        let mut show_type_opt: Option<bool> = None;
        let mut octal = false;
        let mut raw = false;
        let mut string = false;
        let mut gmt = false;

        let mut idx = 0usize;
        while idx < args.len() {
            let arg = &args[idx];
            if arg == b"--" {
                idx += 1;
                break;
            }
            if let Some(elem_bytes) = arg.strip_prefix(b"+") {
                if element.is_some() {
                    return Err(fail("only one element may be specified".into()));
                }
                let elem = std::str::from_utf8(elem_bytes)
                    .map_err(|_| fail("invalid element name".into()))?;
                element = Some(resolve_stat_element(elem).map_err(fail)?);
                idx += 1;
                continue;
            }
            let Some(flags) = arg.strip_prefix(b"-") else {
                break;
            };
            if flags.is_empty() {
                break;
            }
            idx += 1;
            let mut pos = 0usize;
            while pos < flags.len() {
                let f = flags[pos];
                pos += 1;
                match f {
                    b'g' => gmt = true,
                    b'L' => follow = false,
                    b'l' => list_elements = true,
                    b'n' => show_name_opt = Some(true),
                    b'N' => show_name_opt = Some(false),
                    b'o' => octal = true,
                    b'r' => raw = true,
                    b's' => string = true,
                    b't' => show_type_opt = Some(true),
                    b'T' => show_type_opt = Some(false),
                    b'A' | b'H' | b'F' | b'f' => {
                        let val: &[u8] = if pos < flags.len() {
                            let rest = &flags[pos..];
                            pos = flags.len();
                            rest
                        } else if idx < args.len() {
                            let next = args[idx].as_slice();
                            idx += 1;
                            next
                        } else {
                            return Err(fail(
                                match f {
                                    b'F' => "missing time format",
                                    b'f' => "missing file descriptor",
                                    _ => "missing parameter name",
                                }
                                .into(),
                            ));
                        };
                        match f {
                            b'A' => {
                                let name = std::str::from_utf8(val)
                                    .map_err(|_| fail("invalid parameter name".into()))?;
                                array_dest = Some(name);
                            }
                            b'H' => {
                                let name = std::str::from_utf8(val)
                                    .map_err(|_| fail("invalid parameter name".into()))?;
                                hash_dest = Some(name);
                            }
                            b'F' => time_format = Some(val),
                            b'f' => {
                                let s = std::str::from_utf8(val)
                                    .map_err(|_| fail("bad file descriptor".into()))?;
                                let n = s
                                    .parse::<i32>()
                                    .ok()
                                    .filter(|&n| n >= 0)
                                    .ok_or_else(|| fail("bad file descriptor".into()))?;
                                fd_arg = Some(n);
                            }
                            _ => unreachable!(),
                        }
                    }
                    _ => return Err(fail(format!("bad option: -{}", char::from(f)))),
                }
            }
        }

        if list_elements {
            if hash_dest.is_some() {
                return Err(fail("cannot specify -H with -l".into()));
            }
            if let Some(arr) = array_dest {
                let values = STAT_ELEMENTS
                    .iter()
                    .map(|e| e.as_bytes().to_vec())
                    .collect();
                self.assign_stat_array(arr, values, fds).map_err(wrap)?;
            } else {
                let mut out = platform::file(fds, 1)?;
                writeln!(out, "{}", STAT_ELEMENTS.join(" "))?;
            }
            return Ok(0);
        }

        if array_dest.is_some() && hash_dest.is_some() {
            return Err(fail("both array and hash requested".into()));
        }
        let files = &args[idx..];
        if fd_arg.is_some() && !files.is_empty() {
            return Err(fail("cannot specify files with -f".into()));
        }
        if fd_arg.is_none() && files.is_empty() {
            return Err(fail("no files given".into()));
        }
        if hash_dest.is_some() && files.len() > 1 {
            return Err(fail("only one file may be given with -H".into()));
        }

        if element == Some(STAT_LINK_INDEX) {
            follow = false;
        }
        let stdout_mode = array_dest.is_none() && hash_dest.is_none();
        let target_count = if fd_arg.is_some() { 1 } else { files.len() };
        let show_name = show_name_opt.unwrap_or(stdout_mode && target_count > 1);
        let show_type = show_type_opt.unwrap_or(stdout_mode && element.is_none());
        let zone = if gmt {
            Zone::Fixed((0, "GMT".to_owned()))
        } else {
            self.zone()
        };
        let fmt = StatFormat {
            octal,
            raw,
            string,
            time_format,
            zone,
        };
        let indices: Vec<usize> = match element {
            Some(i) => vec![i],
            None => (0..STAT_ELEMENTS.len()).collect(),
        };
        let mut status = 0;
        let mut array_out = Vec::new();
        let mut printed_any = false;

        let targets: Vec<(Vec<u8>, Option<std::path::PathBuf>)> = if let Some(fd) = fd_arg {
            vec![(fd.to_string().into_bytes(), None)]
        } else {
            files
                .iter()
                .map(|f| {
                    let native = word::native(f)?;
                    Ok((f.clone(), Some(word::file_path(&self.place(), native))))
                })
                .collect::<Result<Vec<_>>>()?
        };

        for (label, path) in &targets {
            let info = match path {
                Some(p) => {
                    let meta = if !follow {
                        std::fs::symlink_metadata(p)
                    } else {
                        match self.named_descriptor(word::native(label)?, fds) {
                            None => std::fs::metadata(p),
                            Some(None) => Err(io::ErrorKind::NotFound.into()),
                            Some(Some(file)) => file.metadata(),
                        }
                    };
                    match meta {
                        Ok(meta) => stat_from_metadata(Some(p), &meta, follow),
                        Err(e) => {
                            let err = Fault {
                                builtin,
                                ..Fault::error(format!(
                                    "{}: {}",
                                    String::from_utf8_lossy(label),
                                    system_text(&e)
                                ))
                            };
                            status = self.report_at(err, fds, self.line);
                            continue;
                        }
                    }
                }
                None => {
                    let fd = fd_arg.unwrap();
                    let file = match platform::file(fds, fd) {
                        Ok(f) => f,
                        Err(_) => {
                            let text = format!("{fd}: Bad file descriptor");
                            status = self.report_at(fail(text), fds, self.line);
                            continue;
                        }
                    };
                    match file.metadata() {
                        Ok(meta) => stat_from_metadata(None, &meta, true),
                        Err(e) => {
                            status = self.report_at(
                                fail(format!("{fd}: {}", system_text(&e))),
                                fds,
                                self.line,
                            );
                            continue;
                        }
                    }
                }
            };

            if let Some(hash) = hash_dest {
                let mut map = params::Association::new_hashed();
                if show_name {
                    map.insert(b"name".to_vec(), label.clone());
                }
                for &i in &indices {
                    let val = format_stat_value(&info, i, &fmt).map_err(wrap)?;
                    map.insert(STAT_ELEMENTS[i].as_bytes().to_vec(), val);
                }
                self.assign_stat_hash(hash, map, fds).map_err(wrap)?;
                continue;
            }

            if array_dest.is_some() {
                if show_name {
                    array_out.push(label.clone());
                }
                for &i in &indices {
                    if show_type {
                        array_out.push(STAT_ELEMENTS[i].as_bytes().to_vec());
                    }
                    array_out.push(format_stat_value(&info, i, &fmt).map_err(wrap)?);
                }
                continue;
            }

            let mut out = platform::file(fds, 1)?;
            if element.is_some() {
                let i = indices[0];
                let val = format_stat_value(&info, i, &fmt).map_err(wrap)?;
                if show_name {
                    out.write_all(label)?;
                    out.write_all(b" ")?;
                }
                if show_type {
                    out.write_all(STAT_ELEMENTS[i].as_bytes())?;
                    out.write_all(b" ")?;
                }
                out.write_all(&val)?;
                writeln!(out)?;
            } else {
                if show_name {
                    if printed_any {
                        writeln!(out)?;
                    }
                    out.write_all(label)?;
                    writeln!(out, ":")?;
                }
                for &i in &indices {
                    let val = format_stat_value(&info, i, &fmt).map_err(wrap)?;
                    if show_type {
                        write!(out, "{:<8}", STAT_ELEMENTS[i])?;
                    }
                    out.write_all(&val)?;
                    writeln!(out)?;
                }
                printed_any = true;
            }
        }

        if let Some(arr) = array_dest
            && (status == 0 || !array_out.is_empty())
        {
            self.assign_stat_array(arr, array_out, fds).map_err(wrap)?;
        }
        Ok(status)
    }
}

const STAT_ELEMENTS: [&str; 14] = [
    "device", "inode", "mode", "nlink", "uid", "gid", "rdev", "size", "atime", "mtime", "ctime",
    "blksize", "blocks", "link",
];
const STAT_LINK_INDEX: usize = 13;

struct StatInfo {
    device: u64,
    inode: u64,
    mode: u32,
    nlink: u64,
    uid: u32,
    gid: u32,
    rdev: u64,
    size: u64,
    atime: i64,
    mtime: i64,
    ctime: i64,
    blksize: u64,
    blocks: u64,
    link: Vec<u8>,
}

struct StatFormat<'a> {
    octal: bool,
    raw: bool,
    string: bool,
    time_format: Option<&'a [u8]>,
    zone: Zone,
}

fn resolve_stat_element(name: &str) -> std::result::Result<usize, String> {
    if name.is_empty() {
        return Err(": no such stat element".into());
    }
    if let Some(i) = STAT_ELEMENTS.iter().position(|&e| e == name) {
        return Ok(i);
    }
    let mut matches = STAT_ELEMENTS
        .iter()
        .enumerate()
        .filter(|(_, e)| e.starts_with(name));
    match (matches.next(), matches.next()) {
        (Some((i, _)), None) => Ok(i),
        (Some(_), Some(_)) => Err(format!("{name}: ambiguous stat element")),
        (None, _) => Err(format!("{name}: no such stat element")),
    }
}

#[cfg(unix)]
fn stat_from_metadata(
    path: Option<&std::path::Path>,
    meta: &std::fs::Metadata,
    follow: bool,
) -> StatInfo {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let link = if !follow
        && meta.file_type().is_symlink()
        && let Some(p) = path
        && let Ok(target) = std::fs::read_link(p)
    {
        target.as_os_str().as_bytes().to_vec()
    } else {
        Vec::new()
    };
    StatInfo {
        device: meta.dev(),
        inode: meta.ino(),
        mode: meta.mode(),
        nlink: meta.nlink(),
        uid: meta.uid(),
        gid: meta.gid(),
        rdev: meta.rdev(),
        size: meta.size(),
        atime: meta.atime(),
        mtime: meta.mtime(),
        ctime: meta.ctime(),
        blksize: meta.blksize(),
        blocks: meta.blocks(),
        link,
    }
}

#[cfg(not(unix))]
fn system_time_secs(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

#[cfg(not(unix))]
fn stat_from_metadata(
    path: Option<&std::path::Path>,
    meta: &std::fs::Metadata,
    follow: bool,
) -> StatInfo {
    let ft = meta.file_type();
    let type_bits = if ft.is_symlink() {
        0o120000
    } else if ft.is_dir() {
        0o040000
    } else {
        0o100000
    };
    let perm_bits = if ft.is_symlink() {
        0o777
    } else if ft.is_dir() {
        if meta.permissions().readonly() {
            0o555
        } else {
            0o755
        }
    } else if meta.permissions().readonly() {
        0o444
    } else {
        0o644
    };
    let (uid, gid) = path
        .and_then(|p| platform::file_access(p, meta, follow).ok())
        .map(|(u, g, _)| (u, g))
        .unwrap_or_else(|| (platform::identity("UID"), platform::identity("GID")));
    let mtime = meta.modified().map(system_time_secs).unwrap_or(0);
    let atime = meta.accessed().map(system_time_secs).unwrap_or(0);
    let ctime = meta.created().map(system_time_secs).unwrap_or(mtime);
    let size = meta.len();
    let link = if !follow
        && ft.is_symlink()
        && let Some(p) = path
        && let Ok(target) = std::fs::read_link(p)
    {
        word::directory_bytes(&target)
    } else {
        Vec::new()
    };
    StatInfo {
        device: 0,
        inode: 0,
        mode: type_bits | perm_bits,
        nlink: 1,
        uid,
        gid,
        rdev: 0,
        size,
        atime,
        mtime,
        ctime,
        blksize: 4096,
        blocks: size.div_ceil(512),
        link,
    }
}

fn format_mode(mode: u32) -> String {
    let kind = match mode & 0o170000 {
        0o010000 => 'p',
        0o020000 => 'c',
        0o040000 => 'd',
        0o060000 => 'b',
        0o100000 => '-',
        0o120000 => 'l',
        0o140000 => 's',
        _ => '?',
    };
    let mut s = String::with_capacity(10);
    s.push(kind);
    s.push(if mode & 0o400 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o200 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o100 != 0, mode & 0o4000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s.push(if mode & 0o040 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o020 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o010 != 0, mode & 0o2000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s.push(if mode & 0o004 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o002 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o001 != 0, mode & 0o1000 != 0) {
        (true, true) => 't',
        (false, true) => 'T',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s
}

fn format_stat_time(sec: i64, fmt: &[u8], zone: &Zone) -> Result<String> {
    if let Ok(u) = u64::try_from(sec) {
        format_time(fmt, u, 0, zone.at(sec).as_ref())
    } else {
        Ok(sec.to_string())
    }
}

fn format_stat_value(info: &StatInfo, idx: usize, fmt: &StatFormat<'_>) -> Result<Vec<u8>> {
    let combine = |raw: String, text: String| -> Vec<u8> {
        if fmt.raw {
            format!("{raw} ({text})").into_bytes()
        } else {
            text.into_bytes()
        }
    };
    Ok(match idx {
        0 => info.device.to_string().into_bytes(),
        1 => info.inode.to_string().into_bytes(),
        2 => {
            let raw = if fmt.octal {
                format!("{:07o}", info.mode)
            } else {
                info.mode.to_string()
            };
            if fmt.string {
                combine(raw, format_mode(info.mode))
            } else {
                raw.into_bytes()
            }
        }
        3 => info.nlink.to_string().into_bytes(),
        4 => {
            let raw = info.uid.to_string();
            if fmt.string {
                match platform::id_name(info.uid, false) {
                    Some(name) => combine(raw, name),
                    None => raw.into_bytes(),
                }
            } else {
                raw.into_bytes()
            }
        }
        5 => {
            let raw = info.gid.to_string();
            if fmt.string {
                match platform::id_name(info.gid, true) {
                    Some(name) => combine(raw, name),
                    None => raw.into_bytes(),
                }
            } else {
                raw.into_bytes()
            }
        }
        6 => info.rdev.to_string().into_bytes(),
        7 => info.size.to_string().into_bytes(),
        8..=10 => {
            let sec = match idx {
                8 => info.atime,
                9 => info.mtime,
                _ => info.ctime,
            };
            let raw = sec.to_string();
            if let Some(tfmt) = fmt.time_format {
                let text = format_stat_time(sec, tfmt, &fmt.zone)?;
                combine(raw, text)
            } else if fmt.string {
                let text = format_stat_time(sec, b"%a %b %e %k:%M:%S %Z %Y", &fmt.zone)?;
                combine(raw, text)
            } else {
                raw.into_bytes()
            }
        }
        11 => info.blksize.to_string().into_bytes(),
        12 => info.blocks.to_string().into_bytes(),
        13 => info.link.clone(),
        _ => unreachable!(),
    })
}

impl Shell<'_> {
    fn echotc(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let fail = |message: String| system::named("echotc", message);
        let Some((cap, params)) = skip_option_end(args).split_first() else {
            return Err(fail("not enough arguments".into()));
        };
        if self.current("TERM").data.scalar() == b"dumb" {
            return Ok(1);
        }
        let entry = self.terminal_entry();
        if entry.values.is_empty() {
            return Ok(1);
        }
        // Each table is asked in turn, as tgetflag, tgetnum and tgetstr are.
        let find = |table: &[(&str, &'static str)]| {
            let found = table.iter().find(|(short, _)| short.as_bytes() == cap);
            found.map(|(_, long)| long.as_bytes())
        };
        let mut out = platform::file(fds, 1)?;
        if let Some(name) = find(TERMCAP_FLAGS) {
            let set = entry.get(name).is_some_and(|v| v == b"yes");
            out.write_all(if set { b"yes\n" } else { b"no\n" })?;
            return Ok(0);
        }
        if let Some(value) = find(TERMCAP_NUMBERS).and_then(|name| entry.get(name)) {
            out.write_all(value)?;
            out.write_all(b"\n")?;
            return Ok(0);
        }
        let Some((name, value)) = find(TERMCAP_NAMES)
            .or_else(|| find(TERMCAP_CALLS))
            .and_then(|name| Some((name, entry.output(name)?)))
        else {
            return Err(fail(format!(
                "no such capability: {}",
                String::from_utf8_lossy(cap)
            )));
        };
        // The termcap interface counts numeric conversions, those in the other
        // branches of a terminfo string included.
        let mut bytes = value.iter();
        let mut wanted = 0;
        while let Some(byte) = bytes.next() {
            if *byte == b'%' && matches!(bytes.next(), Some(b'd' | b'2' | b'3' | b'.' | b'+')) {
                wanted += 1;
            }
        }
        if params.len() != wanted {
            return Err(fail(if params.len() < wanted {
                "not enough arguments".into()
            } else {
                "too many arguments".into()
            }));
        }
        out.write_all(&if wanted == 0 {
            value
        } else {
            terminfo::parameterize(&value, &terminfo::parameters(name, params))
        })?;
        Ok(0)
    }
    fn diagnostic(&self, name: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut out = platform::file(fds, 1)?;
        if name == "patdebug" {
            let pretty = args.first().is_some_and(|a| a == b"-p");
            let args = &args[usize::from(pretty)..];
            let args = if args.first().is_some_and(|a| a == b"--") {
                &args[1..]
            } else {
                args
            };
            if args.is_empty() {
                return Err(Fault::error("pattern required"));
            }
            for arg in args {
                let pattern = self.compile_pattern(arg)?;
                let text = String::from_utf8_lossy(arg);
                if pretty {
                    writeln!(out, "{text}: {pattern:#?}")?
                } else {
                    writeln!(out, "{text}: {pattern:?}")?
                }
            }
            return Ok(0);
        }
        if !args.is_empty() && !(name == "mem" && matches!(args,[v] if v==b"-v")) {
            return Err(Fault::error("unexpected argument"));
        }
        fn stats(keys: impl Iterator<Item = usize>) -> (usize, usize) {
            keys.fold((0, 0), |(count, bytes), size| (count + 1, bytes + size))
        }
        let tables = [
            ("aliases", stats(self.aliases.keys().map(Vec::len))),
            ("functions", stats(self.functions.keys().map(Vec::len))),
            (
                "parameters",
                stats(self.parameter_names().into_iter().map(str::len)),
            ),
            ("widgets", stats(self.widgets.keys().map(String::len))),
            ("compctl", stats(self.controls.keys().map(String::len))),
        ];
        if name == "mem" {
            writeln!(
                out,
                "Runtime: {} bytes, table keys: {} bytes",
                std::mem::size_of::<Runtime>(),
                tables.iter().map(|(_, (_, bytes))| bytes).sum::<usize>()
            )?;
        }
        if name == "hashinfo" || !args.is_empty() {
            for (table, (count, bytes)) in tables {
                writeln!(out, "{table}: {count} entries, {bytes} key bytes")?;
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_tz_selects_utc() {
        assert_eq!(fixed_zone(b""), Some((0, "UTC".into())));
    }

    #[test]
    fn strftime_with_empty_tz_formats_epoch_in_utc() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let shell = &mut session.shell;
        assert!(shell.modules.load("zsh/datetime", true));
        let script = b"export TZ=''; strftime -s stamp '%F %T %z %Z' 0";
        assert_eq!(shell.evaluate(script, "test", &fds).unwrap(), 0);
        // A host already on UTC can produce the same text via localtime.
        let tz = shell.get("TZ").unwrap().scalar();
        assert_eq!(fixed_zone(&tz), Some((0, "UTC".into())));
        assert_eq!(
            shell.get("stamp").unwrap().scalar(),
            b"1970-01-01 00:00:00 +0000 UTC"
        );
    }

    #[test]
    fn gamma_and_log_gamma_handle_negative_half() {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let shell = &mut session.shell;
        assert!(shell.modules.load("zsh/mathfunc", true));
        let magnitude = 2.0 * std::f64::consts::PI.sqrt();
        assert!((shell.math("gamma(-0.5)").unwrap().float() + magnitude).abs() < 1e-14);
        assert!((shell.math("lgamma(-0.5)").unwrap().float() - magnitude.ln()).abs() < 1e-14);
    }

    #[test]
    fn default_rand48_seeds_once_and_advances() {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let shell = &mut session.shell;
        assert!(shell.modules.load("zsh/mathfunc", true));
        let initial = crate::params::Random::seeded(42);
        shell.random = initial;
        let first = shell.math("rand48()").unwrap().float();
        let state = shell.random;
        assert_ne!(state, initial);
        assert!((0.0..1.0).contains(&first));
        assert_ne!(first, shell.math("rand48()").unwrap().float());
        assert_eq!(state, shell.random);
    }

    #[test]
    fn named_rand48_uses_low_word_first_and_writes_back() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let shell = &mut session.shell;
        assert!(shell.modules.load("zsh/mathfunc", true));
        shell.evaluate(b"seed=000100000000", "test", &fds).unwrap();
        let next = shell.math("rand48(seed)").unwrap().float();
        assert_eq!(next, 0x5deece678_u64 as f64 / (1u64 << 48) as f64);
        assert_eq!(shell.get("seed").unwrap().scalar(), b"e678deec0005");
    }

    #[test]
    fn langinfo_exposes_all_55_zsh_names_and_is_readonly() {
        let expected = [
            ("D_T_FMT", "%a %b %e %H:%M:%S %Y"),
            ("D_FMT", "%m/%d/%y"),
            ("T_FMT", "%H:%M:%S"),
            ("T_FMT_AMPM", "%I:%M:%S %p"),
            ("AM_STR", "AM"),
            ("PM_STR", "PM"),
            ("RADIXCHAR", "."),
            ("THOUSEP", ""),
            ("YESEXPR", "^[yY]"),
            ("NOEXPR", "^[nN]"),
            ("CRNCYSTR", "-"),
            ("ABDAY_1", "Sun"),
            ("ABDAY_2", "Mon"),
            ("ABDAY_3", "Tue"),
            ("ABDAY_4", "Wed"),
            ("ABDAY_5", "Thu"),
            ("ABDAY_6", "Fri"),
            ("ABDAY_7", "Sat"),
            ("DAY_1", "Sunday"),
            ("DAY_2", "Monday"),
            ("DAY_3", "Tuesday"),
            ("DAY_4", "Wednesday"),
            ("DAY_5", "Thursday"),
            ("DAY_6", "Friday"),
            ("DAY_7", "Saturday"),
            ("ABMON_1", "Jan"),
            ("ABMON_2", "Feb"),
            ("ABMON_3", "Mar"),
            ("ABMON_4", "Apr"),
            ("ABMON_5", "May"),
            ("ABMON_6", "Jun"),
            ("ABMON_7", "Jul"),
            ("ABMON_8", "Aug"),
            ("ABMON_9", "Sep"),
            ("ABMON_10", "Oct"),
            ("ABMON_11", "Nov"),
            ("ABMON_12", "Dec"),
            ("MON_1", "January"),
            ("MON_2", "February"),
            ("MON_3", "March"),
            ("MON_4", "April"),
            ("MON_5", "May"),
            ("MON_6", "June"),
            ("MON_7", "July"),
            ("MON_8", "August"),
            ("MON_9", "September"),
            ("MON_10", "October"),
            ("MON_11", "November"),
            ("MON_12", "December"),
            ("ERA", ""),
            ("ERA_D_FMT", ""),
            ("ERA_D_T_FMT", ""),
            ("ERA_T_FMT", ""),
            ("ALT_DIGITS", ""),
        ];

        let (status, out, err) = crate::tests::eval(
            "export LC_ALL=C; zmodload zsh/langinfo; \
             print -r -- $langinfo[DAY_1] $langinfo[ABDAY_1] $langinfo[MON_12] \
             $langinfo[ABMON_1] $langinfo[AM_STR] $langinfo[YESEXPR]",
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "Sunday Sun December Jan AM ^[yY]\n", "")
        );

        let (status, out, err) = crate::tests::eval(
            "export LC_ALL=C; zmodload zsh/langinfo; \
             print -r -- $#langinfo; print -rl -- ${(k)langinfo}",
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        let mut lines = out.lines();
        assert_eq!(lines.next(), Some("55"));
        let mut keys: Vec<&str> = lines.collect();
        let mut expected_keys: Vec<&str> = expected.iter().map(|&(k, _)| k).collect();
        expected_keys.push("CODESET");
        expected_keys.sort_unstable();
        keys.sort_unstable();
        assert_eq!(keys, expected_keys);

        let mut script = String::from(
            "export LC_ALL=C; zmodload zsh/langinfo; \
             print -r -- \"${+langinfo[CODESET]}:${langinfo[CODESET]}\"\n",
        );
        for &(name, _) in &expected {
            script.push_str(&format!(
                "print -r -- \"{name}=${{+langinfo[{name}]}}:${{langinfo[{name}]}}\"\n"
            ));
        }
        script.push_str("print -r -- \"${+langinfo[NOSUCHNAME]}:${langinfo[NOSUCHNAME]}\"\n");
        let (status, out, err) = crate::tests::eval(&script);
        assert_eq!((status.last, err.as_str()), (0, ""));
        let mut lines = out.lines();
        let codeset_line = lines.next().unwrap();
        assert!(codeset_line.starts_with("1:"), "{codeset_line}");
        #[cfg(windows)]
        assert_eq!(codeset_line, "1:UTF-8");
        #[cfg(target_os = "linux")]
        assert!(codeset_line.len() > 2, "{codeset_line}");
        for &(name, value) in &expected {
            assert_eq!(lines.next(), Some(format!("{name}=1:{value}").as_str()));
        }
        assert_eq!(lines.next(), Some("0:"));
        assert_eq!(lines.next(), None);

        let (status, _out, err) =
            crate::tests::eval("export LC_ALL=C; zmodload zsh/langinfo; langinfo[DAY_1]=Funday");
        assert_ne!(status.last, 0);
        assert!(err.contains("read-only variable: DAY_1"), "{err}");
        let (status, _out, err) =
            crate::tests::eval("zmodload zsh/terminfo; terminfo[cuu1]=x; print no");
        assert_ne!(status.last, 0);
        assert!(err.contains("read-only variable: terminfo"), "{err}");
    }
}
