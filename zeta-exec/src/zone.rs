//! The time zone that the shell shows times in: the exported TZ, or the
//! computer's own. The C library only knows the TZ this process began with,
//! and changing that is not safe while other threads run. So the shell reads
//! the zones itself that are named later.
use crate::{Shell, modules::fixed_zone, platform};
use std::sync::{Arc, Mutex, OnceLock};

/// Seconds east of UTC, and the name for %Z.
type Offset = (i64, String);

#[derive(Clone, Debug)]
pub(crate) enum Zone {
    /// What the C library takes for local time.
    Host,
    /// The zone that is set in Windows, whatever TZ says.
    #[cfg(windows)]
    System,
    Fixed(Offset),
    Table(Arc<Table>),
}

/// The zones of a compiled file of the time zone database.
#[derive(Debug, Default)]
pub(crate) struct Table {
    /// From when on an entry of `types` holds.
    changes: Vec<(i64, usize)>,
    types: Vec<Offset>,
    /// What holds before the first change.
    first: usize,
    /// What holds after the last one.
    rule: Option<Rule>,
}

/// A zone as POSIX writes it: `CET-1CEST,M3.5.0,M10.5.0/3`.
#[derive(Debug)]
struct Rule {
    standard: Offset,
    summer: Option<(Offset, [Change; 2])>,
}

/// A day of the year, and the seconds from its midnight.
#[derive(Debug)]
struct Change(Day, i64);

#[derive(Debug)]
enum Day {
    /// From 1 to 365. The 29th of February is never counted.
    Julian(i64),
    /// From 0 to 365, with the 29th of February.
    Count(i64),
    /// Month, week (5 is the last) and day of the week, 0 for Sunday.
    Month(i64, i64, i64),
}

/// Days from 1970 to the first day of a month. Months go from 1 to 12.
fn days(year: i64, month: i64) -> i64 {
    const BEFORE: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let prior = year - 1;
    prior * 365 + prior.div_euclid(4) - prior.div_euclid(100) + prior.div_euclid(400) - 719_162
        + BEFORE[month as usize - 1]
        + i64::from(month > 2 && leap(year))
}

fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

impl Change {
    /// The seconds from 1970 to it in `year`, by the clock of the place.
    fn in_year(&self, year: i64) -> i64 {
        let start = days(year, 1);
        let day = match self.0 {
            Day::Julian(n) => start + n - 1 + i64::from(n >= 60 && leap(year)),
            Day::Count(n) => start + n,
            Day::Month(month, week, weekday) => {
                let first = days(year, month);
                // The first of January 1970 was a Thursday.
                let mut day = first + (weekday - (first + 4)).rem_euclid(7) + (week - 1) * 7;
                let next = match month {
                    12 => days(year + 1, 1),
                    _ => days(year, month + 1),
                };
                while day >= next {
                    day -= 7;
                }
                day
            }
        };
        day * 86_400 + self.1
    }

    /// `M3.5.0/2`, `J60` or `59`. Without a time it is two in the morning.
    fn parse(text: &str) -> Option<Self> {
        let (day, time) = text.split_once('/').unwrap_or((text, "2"));
        let number = |text: &str, range: std::ops::RangeInclusive<i64>| {
            let plain = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            let value = text.parse().ok().filter(|_| plain)?;
            range.contains(&value).then_some(value)
        };
        let day = if let Some(rest) = day.strip_prefix('M') {
            let mut parts = rest.split('.');
            let month = number(parts.next()?, 1..=12)?;
            let week = number(parts.next()?, 1..=5)?;
            let weekday = number(parts.next()?, 0..=6)?;
            if parts.next().is_some() {
                return None;
            }
            Day::Month(month, week, weekday)
        } else if let Some(rest) = day.strip_prefix('J') {
            Day::Julian(number(rest, 1..=365)?)
        } else {
            Day::Count(number(day, 0..=365)?)
        };
        let (seconds, rest) = clock(time, 167)?;
        rest.is_empty().then_some(Self(day, seconds))
    }
}

/// `[+-]hh[:mm[:ss]]` at the start of a text, in seconds, and what follows.
fn clock(text: &str, most: i64) -> Option<(i64, &str)> {
    let (sign, mut rest) = match text.as_bytes().first()? {
        b'-' => (-1, &text[1..]),
        b'+' => (1, &text[1..]),
        _ => (1, text),
    };
    let mut seconds = 0;
    for (i, unit) in [3600, 60, 1].into_iter().enumerate() {
        let tail = match i {
            0 => rest,
            _ => match rest.strip_prefix(':') {
                Some(tail) => tail,
                None => break,
            },
        };
        let end = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        let value: i64 = tail[..end].parse().ok()?;
        if value > if i == 0 { most } else { 59 } {
            return None;
        }
        seconds += value * unit;
        rest = &tail[end..];
    }
    Some((sign * seconds, rest))
}

/// The name of a zone at the start of a text: letters, or anything in `<>`.
fn name(text: &str) -> Option<(String, &str)> {
    let (name, rest) = match text.strip_prefix('<') {
        Some(quoted) => quoted.split_once('>')?,
        None => text.split_at(
            text.find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(text.len()),
        ),
    };
    (name.len() >= 3).then(|| (name.to_owned(), rest))
}

impl Rule {
    fn parse(text: &str) -> Option<Self> {
        let (standard, rest) = name(text)?;
        let (west, rest) = clock(rest, 24)?;
        let standard = (-west, standard);
        // Of a text with a fault at its end the start still counts.
        let summer = Self::summer(rest, standard.0);
        Some(Self { standard, summer })
    }

    /// What follows the standard time, which is `standard` seconds east.
    fn summer(text: &str, standard: i64) -> Option<(Offset, [Change; 2])> {
        let (name, rest) = name(text)?;
        let (east, rest) = match rest.as_bytes().first() {
            None | Some(b',') => (standard + 3600, rest),
            _ => clock(rest, 24).map(|(west, rest)| (-west, rest))?,
        };
        // Without rules the ones of the United States hold.
        let rules = match rest.strip_prefix(',') {
            Some(rules) => rules,
            None if rest.is_empty() => "M3.2.0,M11.1.0",
            None => return None,
        };
        let (from, to) = rules.split_once(',')?;
        Some(((east, name), [Change::parse(from)?, Change::parse(to)?]))
    }

    fn at(&self, stamp: i64) -> &Offset {
        let Some((summer, [from, to])) = &self.summer else {
            return &self.standard;
        };
        let local = stamp.saturating_add(self.standard.0).div_euclid(86_400);
        // The year of a day, at most one too many or too few.
        let mut year = 1970 + local.div_euclid(146_097) * 400 + local.rem_euclid(146_097) / 366;
        while days(year + 1, 1) <= local {
            year += 1;
        }
        let from = from.in_year(year) - self.standard.0;
        let to = to.in_year(year) - summer.0;
        let is_summer = if from <= to {
            (from..to).contains(&stamp)
        } else {
            !(to..from).contains(&stamp)
        };
        if is_summer { summer } else { &self.standard }
    }
}

impl Table {
    /// A file of the database, as RFC 8536 describes it. Windows has none.
    #[cfg(any(unix, test))]
    fn parse(file: &[u8]) -> Option<Self> {
        let head = |at: usize| {
            let head = file.get(at..at + 44)?.strip_prefix(b"TZif")?;
            let mut counts = head[16..]
                .chunks(4)
                .map(|n| n.iter().fold(0, |sum, &byte| sum << 8 | usize::from(byte)));
            let mut count = || counts.next().filter(|&n| n < 1 << 20);
            // Universal, standard, leap, times, types, letters.
            Some((
                head[0],
                [count()?, count()?, count()?, count()?, count()?, count()?],
            ))
        };
        let (version, mut counts) = head(0)?;
        let size = |[utc, std, leap, times, types, letters]: [usize; 6], width: usize| {
            times * (width + 1) + types * 6 + letters + leap * (width + 4) + std + utc
        };
        let (mut at, mut width) = (44, 4);
        if version >= b'2' {
            // The same again with eight bytes for a time.
            at += size(counts, 4);
            counts = head(at)?.1;
            (at, width) = (at + 44, 8);
        }
        let [_, _, _, times, types, letters] = counts;
        let end = at + size(counts, width);
        let body = file.get(at..end)?;
        let number = |bytes: &[u8]| {
            let negative = bytes[0] >= 0x80;
            bytes
                .iter()
                .fold(if negative { -1 } else { 0 }, |sum: i64, &byte| {
                    sum << 8 | i64::from(byte)
                })
        };
        let (stamps, body) = body.split_at(times * width);
        let (kinds, body) = body.split_at(times);
        let (records, body) = body.split_at(types * 6);
        let names = &body[..letters];
        let mut summer = vec![];
        let mut table = Self::default();
        for record in records.chunks(6) {
            let name = names.get(usize::from(record[5])..)?;
            let name = name.split(|&byte| byte == 0).next()?;
            table.types.push((
                number(&record[..4]),
                String::from_utf8_lossy(name).into_owned(),
            ));
            summer.push(record[4] != 0);
        }
        for (stamp, &kind) in stamps.chunks(width).zip(kinds) {
            table.types.get(usize::from(kind))?;
            table.changes.push((number(stamp), usize::from(kind)));
        }
        table.types.first()?;
        table.first = summer.iter().position(|summer| !summer).unwrap_or(0);
        table.rule = file
            .get(end..)
            .and_then(|rest| rest.strip_prefix(b"\n"))
            .and_then(|rest| rest.split(|&byte| byte == b'\n').next())
            .and_then(|rule| Rule::parse(std::str::from_utf8(rule).ok()?));
        Some(table)
    }

    fn at(&self, stamp: i64) -> &Offset {
        let after = self.changes.partition_point(|(from, _)| *from <= stamp);
        match &self.rule {
            Some(rule) if after == self.changes.len() => rule.at(stamp),
            _ if after == 0 => &self.types[self.first],
            _ => &self.types[self.changes[after - 1].1],
        }
    }

    #[cfg(unix)]
    fn load(path: &std::path::Path) -> Option<Self> {
        Self::parse(&std::fs::read(path).ok()?)
    }
}

impl Zone {
    /// The zone that a value of TZ names, or that of the computer.
    fn of(tz: Option<&str>) -> Self {
        static BEGAN: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
        let began = BEGAN.get_or_init(|| std::env::var_os("TZ"));
        if let Some(zone) = tz.and_then(|tz| fixed_zone(tz.as_bytes())) {
            return Self::Fixed(zone);
        }
        // The C library of Windows takes a name of a zone for UTC.
        if began.as_deref() == tz.map(std::ffi::OsStr::new) && (cfg!(unix) || tz.is_none()) {
            return Self::Host;
        }
        static LAST: Mutex<Option<(Option<String>, Zone)>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((name, zone)) = &*last
            && name.as_deref() == tz
        {
            return zone.clone();
        }
        let zone = Self::find(tz);
        *last = Some((tz.map(str::to_owned), zone.clone()));
        zone
    }

    fn find(tz: Option<&str>) -> Self {
        let name = tz.map(|tz| tz.strip_prefix(':').unwrap_or(tz));
        #[cfg(unix)]
        {
            let folder = std::env::var_os("TZDIR").unwrap_or("/usr/share/zoneinfo".into());
            let path = match name {
                Some(name) => std::path::Path::new(&folder).join(name),
                None => "/etc/localtime".into(),
            };
            if let Some(table) = Table::load(&path) {
                return Self::Table(Arc::new(table));
            }
        }
        if let Some(rule) = name.and_then(Rule::parse) {
            return Self::Table(Arc::new(Table {
                types: vec![rule.standard.clone()],
                rule: Some(rule),
                ..Table::default()
            }));
        }
        // Windows has no files of zones. For a name the time of the computer is
        // a better guess than UTC, which is what the C library of Unix takes.
        #[cfg(windows)]
        return Self::System;
        #[cfg(unix)]
        {
            let name = name.unwrap_or("UTC");
            Self::Fixed((
                0,
                self::name(name).map_or_else(String::new, |(name, _)| name),
            ))
        }
    }

    /// The offset at a time. None is that of the C library.
    pub(crate) fn at(&self, stamp: i64) -> Option<Offset> {
        match self {
            Self::Host => None,
            #[cfg(windows)]
            Self::System => platform::system_offset(stamp),
            Self::Fixed(zone) => Some(zone.clone()),
            Self::Table(table) => Some(table.at(stamp).clone()),
        }
    }

    /// The date and the time of day at `stamp`.
    pub(crate) fn calendar(&self, stamp: i64) -> Option<libc::tm> {
        match self.at(stamp) {
            Some((east, _)) => platform::calendar_time_signed(stamp.checked_add(east)?, true),
            None => platform::calendar_time_signed(stamp, false),
        }
    }
}

impl Shell<'_> {
    /// The zone for times. As in zsh only an exported TZ counts.
    pub(crate) fn zone(&self) -> Zone {
        let tz = self.environment.get("TZ").map(|tz| tz.to_string_lossy());
        Zone::of(tz.as_deref())
    }

    /// `strftime` takes a TZ that is not exported too.
    pub(crate) fn zone_of_strftime(&mut self) -> Zone {
        let own = self.get("TZ").map(|value| value.scalar());
        match own.filter(|tz| !tz.is_empty()) {
            Some(tz) => Zone::of(Some(&String::from_utf8_lossy(&tz))),
            None => self.zone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compare lines `TZ|stamp|date time offset name` with what the zones say.
    fn compare(rows: &str) {
        let wrong: Vec<_> = rows
            .lines()
            .filter_map(|row| {
                let (tz, rest) = row.split_once('|').unwrap();
                let stamp = rest.split_once('|').unwrap().0;
                let offset = Zone::find(Some(tz)).at(stamp.parse().unwrap());
                let text = crate::modules::format_time_signed(
                    b"%F %T %z %Z",
                    stamp.parse().unwrap(),
                    0,
                    offset.as_ref(),
                );
                let found = format!("{tz}|{stamp}|{}", text.unwrap_or_default());
                (found != row).then(|| format!("{row}\n  {found}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    // What `strftime '%F %T %z %Z'` of zsh 5.9.3 prints on Linux.
    #[test]
    fn rules_of_posix_give_the_times_of_zsh() {
        compare(
            "\
EST5EDT|1772953199|2026-03-08 01:59:59 -0500 EST
EST5EDT|1772953200|2026-03-08 03:00:00 -0400 EDT
EST5EDT|1793512799|2026-11-01 01:59:59 -0400 EDT
EST5EDT|1793512800|2026-11-01 01:00:00 -0500 EST
EST5EDT|1798779599|2026-12-31 23:59:59 -0500 EST
EST5EDT|1798779600|2027-01-01 00:00:00 -0500 EST
EST5EDT|1709251200|2024-02-29 19:00:00 -0500 EST
EST5EDT|0|1969-12-31 19:00:00 -0500 EST
EST5EDT|-1|1969-12-31 18:59:59 -0500 EST
CET-1CEST,M3.5.0,M10.5.0/3|1774745999|2026-03-29 01:59:59 +0100 CET
CET-1CEST,M3.5.0,M10.5.0/3|1774746000|2026-03-29 03:00:00 +0200 CEST
CET-1CEST,M3.5.0,M10.5.0/3|1792889999|2026-10-25 02:59:59 +0200 CEST
CET-1CEST,M3.5.0,M10.5.0/3|1792890000|2026-10-25 02:00:00 +0100 CET
CET-1CEST,M3.5.0,M10.5.0/3|1798757999|2026-12-31 23:59:59 +0100 CET
CET-1CEST,M3.5.0,M10.5.0/3|1798758000|2027-01-01 00:00:00 +0100 CET
CET-1CEST,M3.5.0,M10.5.0/3|4102444800|2100-01-01 01:00:00 +0100 CET
AEST-10AEDT,M10.1.0,M4.1.0/3|1775318399|2026-04-05 02:59:59 +1100 AEDT
AEST-10AEDT,M10.1.0,M4.1.0/3|1775318400|2026-04-05 02:00:00 +1000 AEST
AEST-10AEDT,M10.1.0,M4.1.0/3|1791043199|2026-10-04 01:59:59 +1000 AEST
AEST-10AEDT,M10.1.0,M4.1.0/3|1791043200|2026-10-04 03:00:00 +1100 AEDT
AEST-10AEDT,M10.1.0,M4.1.0/3|1798729200|2027-01-01 02:00:00 +1100 AEDT
AAA3BBB,J60/0,J300/0|1709261999|2024-02-29 23:59:59 -0300 AAA
AAA3BBB,J60/0,J300/0|1709262000|2024-03-01 01:00:00 -0200 BBB
AAA3BBB,J60/0,J300/0|1740797999|2025-02-28 23:59:59 -0300 AAA
AAA3BBB,J60/0,J300/0|1740798000|2025-03-01 01:00:00 -0200 BBB
AAA3BBB,J60/0,J300/0|1730001599|2024-10-27 00:59:59 -0300 AAA
AAA3BBB,J60/0,J300/0|1730001600|2024-10-27 01:00:00 -0300 AAA
AAA3BBB,J60/0,J300/0|1793069999|2026-10-26 23:59:59 -0300 AAA
AAA3BBB,J60/0,J300/0|1793070000|2026-10-27 00:00:00 -0300 AAA
AAA3BBB,59/0,299|1709175599|2024-02-28 23:59:59 -0300 AAA
AAA3BBB,59/0,299|1709175600|2024-02-29 01:00:00 -0200 BBB
AAA3BBB,59/0,299|1740797999|2025-02-28 23:59:59 -0300 AAA
AAA3BBB,59/0,299|1740798000|2025-03-01 01:00:00 -0200 BBB
AAA3BBB,59/0,299|1729915199|2024-10-26 01:59:59 -0200 BBB
AAA3BBB,59/0,299|1729915200|2024-10-26 01:00:00 -0300 AAA
AAA3BBB,59/0,299|1793077199|2026-10-27 01:59:59 -0300 AAA
AAA3BBB,59/0,299|1793077200|2026-10-27 02:00:00 -0300 AAA
<-02>2<-01>,M3.5.0/-1,M10.5.0/0|1774745999|2026-03-28 22:59:59 -0200 -02
<-02>2<-01>,M3.5.0/-1,M10.5.0/0|1774746000|2026-03-29 00:00:00 -0100 -01
<-02>2<-01>,M3.5.0/-1,M10.5.0/0|1792889999|2026-10-24 23:59:59 -0100 -01
<-02>2<-01>,M3.5.0/-1,M10.5.0/0|1792890000|2026-10-24 23:00:00 -0200 -02
IST-1GMT0,M10.5.0,M3.5.0/1|1774745999|2026-03-29 00:59:59 +0000 GMT
IST-1GMT0,M10.5.0,M3.5.0/1|1774746000|2026-03-29 02:00:00 +0100 IST
IST-1GMT0,M10.5.0,M3.5.0/1|1792889999|2026-10-25 01:59:59 +0100 IST
IST-1GMT0,M10.5.0,M3.5.0/1|1792890000|2026-10-25 01:00:00 +0000 GMT
IST-1GMT0,M10.5.0,M3.5.0/1|1767268800|2026-01-01 12:00:00 +0000 GMT
AAA+3:30:15BBB+2:15,M1.1.1,M12.5.6/167|1767268800|2026-01-01 08:29:45 -0330 AAA
AAA+3:30:15BBB+2:15,M1.1.1,M12.5.6/167|1767583814|2026-01-04 23:59:59 -0330 AAA
AAA+3:30:15BBB+2:15,M1.1.1,M12.5.6/167|1767583815|2026-01-05 00:00:00 -0330 AAA
AAA+3:30:15BBB+2:15,M1.1.1,M12.5.6/167|1782907200|2026-07-01 09:45:00 -0215 BBB
AAA+3:30:15BBB+2:15,M1.1.1,M12.5.6/167|1798700000|2026-12-31 04:38:20 -0215 BBB
AAA+3:30:15BBB+2:15,M1.1.1,M12.5.6/167|1798900000|2027-01-02 10:56:25 -0330 AAA
CET-1CEST,M13.1.0,M1.1.0|1767268800|2026-01-01 13:00:00 +0100 CET",
        );
    }

    #[cfg(unix)]
    #[test]
    fn named_zones_give_the_times_of_zsh() {
        if !std::path::Path::new("/usr/share/zoneinfo/Asia/Tokyo").exists() {
            eprintln!("skipped named_zones_give_the_times_of_zsh: no /usr/share/zoneinfo");
            return;
        }
        compare(
            "\
Asia/Tokyo|1767268800|2026-01-01 21:00:00 +0900 JST
Asia/Tokyo|0|1970-01-01 09:00:00 +0900 JST
Asia/Tokyo|-900000000|1941-06-25 17:00:00 +0900 JST
Europe/Dublin|1774745999|2026-03-29 00:59:59 +0000 GMT
Europe/Dublin|1774746000|2026-03-29 02:00:00 +0100 IST
Europe/Dublin|1767268800|2026-01-01 12:00:00 +0000 GMT
Europe/Dublin|-2000000000|1906-08-16 20:01:19 -0025 DMT
Europe/Dublin|4102444800|2100-01-01 00:00:00 +0000 GMT
America/New_York|1772953199|2026-03-08 01:59:59 -0500 EST
America/New_York|1772953200|2026-03-08 03:00:00 -0400 EDT
America/New_York|-1000000000|1938-04-24 18:13:20 -0400 EDT
America/New_York|-5000000000|1811-07-23 10:10:38 -0456 LMT
America/New_York|4119000000|2100-07-11 10:40:00 -0400 EDT
Nowhere/City|1767268800|2026-01-01 12:00:00 +0000 Nowhere",
        );
    }

    /// A file of the database: the older part with one zone, and the newer.
    fn compiled(changes: &[(i64, u8)], types: &[(i32, bool, u8)], names: &[u8]) -> Vec<u8> {
        let part = |changes: &[(i64, u8)], types: &[(i32, bool, u8)], names: &[u8], wide: bool| {
            let mut file = b"TZif2".to_vec();
            file.extend([0; 15]);
            for n in [0, 0, 0, changes.len(), types.len(), names.len()] {
                file.extend((n as u32).to_be_bytes());
            }
            for (stamp, _) in changes {
                let bytes = stamp.to_be_bytes();
                file.extend(&bytes[if wide { 0 } else { 4 }..]);
            }
            file.extend(changes.iter().map(|(_, kind)| kind));
            for &(east, summer, name) in types {
                file.extend(east.to_be_bytes());
                file.extend([u8::from(summer), name]);
            }
            file.extend(names);
            file
        };
        let mut file = part(&[(7, 0)], &[(60, false, 0)], b"OLD\0", false);
        file.extend(part(changes, types, names, true));
        file.extend(b"\nNEW-2\n");
        file
    }

    #[test]
    fn a_compiled_zone_is_read_from_its_newer_part() {
        let types = [(7200, true, 0), (-1800, false, 4), (3600, false, 1)];
        let file = compiled(
            &[(-5_000_000_000, 2), (100, 0), (200, 1)],
            &types,
            b"XSUM\0LOW\0",
        );
        let table = Table::parse(&file).unwrap();
        for (stamp, east, name) in [
            // Before the first change it is the first type without summer time.
            (-5_000_000_001, -1800, ""),
            (-5_000_000_000, 3600, "SUM"),
            (99, 3600, "SUM"),
            (100, 7200, "XSUM"),
            (199, 7200, "XSUM"),
            // After the last one the rule at the end holds.
            (200, 7200, "NEW"),
        ] {
            assert_eq!(table.at(stamp), &(east, name.to_owned()), "{stamp}");
        }
        // Whatever part of a file is there, reading it does not fail.
        for end in 0..file.len() {
            let _ = Table::parse(&file[..end]);
        }
        assert!(Table::parse(b"TZif").is_none());
        assert!(Table::parse(&[b'x'; 200]).is_none());
    }
}
