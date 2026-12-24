// zsh/sched. Times follow zshmodules(1): +HH:MM[:SS], HH:MM[:SS], +seconds
// and epoch seconds. Events run from the precmd hook, before the prompt.
// This file is original. See THIRD-PARTY-NOTICES.md.
use std::io::Write;

use super::*;

#[derive(Clone)]
pub(super) struct Event {
    when: i64,
    command: Vec<u8>,
    /// `-o`: the line editor clears the line before the command and draws it
    /// again afterwards.
    original: bool,
}

fn named(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("sched"),
        ..Fault::error(message)
    }
}

/// Read a decimal prefix, leaving the delimiter or suffix for the caller.
fn decimal(input: &mut &[u8]) -> Option<i64> {
    let text = input.trim_ascii_start();
    let (negative, digits) = match text.split_first() {
        Some((b'-', tail)) => (true, tail),
        Some((b'+', tail)) => (false, tail),
        _ => (false, text),
    };
    let len = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    if len == 0 {
        return Some(0);
    }
    *input = &digits[len..];
    let magnitude = std::str::from_utf8(&digits[..len])
        .ok()?
        .parse::<u64>()
        .ok()?;
    if negative {
        i64::try_from(-i128::from(magnitude)).ok()
    } else {
        i64::try_from(magnitude).ok()
    }
}

impl Shell<'_> {
    pub(super) fn sched_builtin(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut rest = if args.first().is_some_and(|arg| arg == b"--") {
            &args[1..]
        } else {
            args
        };
        let mut original = false;
        while let Some((arg, tail)) = rest.split_first() {
            let Some(option) = arg.strip_prefix(b"-") else {
                break;
            };
            rest = tail;
            match option.first() {
                Some(b'-') => break,
                Some(b'0'..=b'9') => {
                    let mut digits = option;
                    let index = decimal(&mut digits).unwrap_or(i64::MAX);
                    if index == 0 {
                        return Err(named("usage for delete: sched -<item#>."));
                    }
                    return self.remove_sched(usize::try_from(index).unwrap_or(usize::MAX));
                }
                Some(b'o') if option.len() == 1 => original = true,
                Some(_) => {
                    let option = String::from_utf8_lossy(option).chars().next().unwrap();
                    return Err(named(format!("bad option: -{option}")));
                }
                None => return Err(named("option expected")),
            }
        }
        let Some((spec, command)) = rest.split_first() else {
            return self.list_sched(fds);
        };
        if command.is_empty() {
            return Err(named("not enough arguments"));
        }
        let when = self
            .sched_instant(spec)
            .ok_or_else(|| named("bad time specifier"))?;
        let event = Event {
            when,
            command: command.join(&b' '),
            original,
        };
        let pos = if self
            .sched_events
            .first()
            .is_some_and(|head| head.when <= when)
        {
            1 + self.sched_events[1..].partition_point(|event| event.when < when)
        } else {
            0
        };
        self.sched_events.insert(pos, event);
        Ok(0)
    }

    pub(super) fn scheduled_events(&self) -> Data {
        Data::Array(
            self.sched_events
                .iter()
                .map(|event| {
                    let flag = if event.original { "-o" } else { "" };
                    let mut row = format!("{}:{flag}:", event.when).into_bytes();
                    row.extend_from_slice(&event.command);
                    row
                })
                .collect(),
        )
    }

    fn remove_sched(&mut self, index: usize) -> Result<i32> {
        if index == 0 || index > self.sched_events.len() {
            return Err(named("not that many entries"));
        }
        self.sched_events.remove(index - 1);
        Ok(0)
    }

    fn list_sched(&mut self, fds: &Descriptors) -> Result<i32> {
        let zone = self.sched_zone();
        let mut out = platform::file(fds, 1)?;
        for (i, event) in self.sched_events.iter().enumerate() {
            let stamp = self.sched_stamp(event.when, zone.as_ref())?;
            let flag = if event.original { "-o " } else { "" };
            let separator = if event.command.starts_with(b"-") {
                "-- "
            } else {
                ""
            };
            write!(out, "{:3} {stamp} {flag}{separator}", i + 1)?;
            out.write_all(&event.command)?;
            out.write_all(b"\n")?;
        }
        Ok(0)
    }

    fn sched_zone(&mut self) -> Option<(i64, String)> {
        self.get("TZ")
            .and_then(|value| modules::fixed_zone(&value.scalar()))
    }

    fn sched_stamp(&self, when: i64, zone: Option<&(i64, String)>) -> Result<String> {
        let offset = zone.map_or(0, |(offset, _)| *offset);
        let local = when
            .checked_add(offset)
            .and_then(|stamp| platform::calendar_time_signed(stamp, zone.is_some()))
            .ok_or_else(|| named("bad time specifier"))?;
        let weekday = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][local.tm_wday as usize];
        let month = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ][local.tm_mon as usize];
        Ok(format!(
            "{weekday} {month} {:2} {:2}:{:02}:{:02}",
            local.tm_mday, local.tm_hour, local.tm_min, local.tm_sec
        ))
    }

    fn sched_instant(&mut self, spec: &[u8]) -> Option<i64> {
        let relative = spec.starts_with(b"+");
        let mut rest = spec.strip_prefix(b"+").unwrap_or(spec);
        let mut hour = decimal(&mut rest)?;
        let now = self.wall_secs();
        if let Some(minutes) = rest.strip_prefix(b":") {
            rest = minutes;
            let min = decimal(&mut rest)?;
            let sec = if let Some(seconds) = rest.strip_prefix(b":") {
                rest = seconds;
                decimal(&mut rest)?
            } else {
                0
            };
            if relative {
                let span = hour
                    .checked_mul(3600)?
                    .checked_add(min.checked_mul(60)?)?
                    .checked_add(sec)?;
                return rest.is_empty().then(|| now.checked_add(span)).flatten();
            }
            match rest.first() {
                Some(b'p' | b'P') => hour = hour.checked_add(12)?,
                Some(b'a' | b'A') | None => (),
                _ => return None,
            }
            return self.absolute_clock(now, hour, min, sec);
        }
        if !rest.is_empty() {
            None
        } else if relative {
            now.checked_add(hour)
        } else {
            Some(hour)
        }
    }

    /// The next HH:MM[:SS] in the shell's TZ. A time that has already passed
    /// today is scheduled for tomorrow.
    fn absolute_clock(&mut self, now: i64, hour: i64, min: i64, sec: i64) -> Option<i64> {
        let zone = self.sched_zone();
        let offset = zone.as_ref().map(|(seconds, _)| *seconds).unwrap_or(0);
        let shifted = now.checked_add(offset)?;
        let local = platform::calendar_time_signed(shifted, zone.is_some())?;
        let sod = i64::from(local.tm_hour) * 3600
            + i64::from(local.tm_min) * 60
            + i64::from(local.tm_sec);
        let target = hour
            .checked_mul(3600)?
            .checked_add(min.checked_mul(60)?)?
            .checked_add(sec)?;
        let mut when = shifted
            .checked_sub(sod)?
            .checked_add(target)?
            .checked_sub(offset)?;
        if when < now {
            when = when.checked_add(86_400)?;
        }
        Some(when)
    }

    pub(super) fn schedule_due(&self) -> bool {
        self.sched_events
            .first()
            .is_some_and(|event| event.when <= self.wall_secs())
            && self.modules.loaded.contains_key("zsh/sched")
    }

    /// Run the commands whose time has come. They leave `$?` alone, and a
    /// `return` or an error in one ends that one only.
    pub(super) fn run_schedules(&mut self, fds: &Descriptors) {
        let status = self.last;
        let pipeline = self.pipeline.clone();
        while self.jump.is_none() && self.schedule_due() {
            let event = self.sched_events.remove(0);
            if event.original && self.editor.is_some() {
                let _ = self.zle_command(&[b"-I".to_vec()], fds);
            }
            if let Err(error) = self.evaluate(&event.command, "sched", fds) {
                self.report(error, fds, None);
            }
            // ^C ends the line that is edited too.
            let line = self.jump == Some(crate::Jump::TrapInterrupt) && self.editor.is_some();
            if !line && self.jump.is_some_and(|jump| !jump.exits()) {
                self.jump = None;
            }
        }
        if self.jump.is_none() {
            self.last = status;
            self.pipeline = pipeline;
        }
    }

    /// Login check and scheduled commands, from the precmd hook.
    pub(super) fn before_prompt(&mut self, fds: &Descriptors) {
        if self.in_before_prompt {
            return;
        }
        self.in_before_prompt = true;
        let status = self.last;
        let pipeline = self.pipeline.clone();
        self.run_schedules(fds);
        if self.jump.is_none()
            && let Err(error) = self.check_logins(fds, false)
        {
            self.report(error, fds, None);
        }
        if self.jump.is_none() {
            self.last = status;
            self.pipeline = pipeline;
        }
        self.in_before_prompt = false;
    }
}

#[cfg(test)]
#[path = "tests/sched_watch_time.rs"]
mod differential;
