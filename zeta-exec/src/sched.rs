// zsh/sched. Times follow zshmodules(1): +HH:MM[:SS], HH:MM[:SS], +seconds
// and epoch seconds. Events run from the precmd hook, before the prompt.
// This file is original. See LICENSE.md.
use std::io::Write;

use super::*;

#[derive(Clone)]
pub(super) struct Event {
    when: i64,
    command: Vec<u8>,
    /// `-o` is recorded and printed ahead of the command text.
    original: bool,
}

fn named(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("sched"),
        ..Fault::error(message)
    }
}

fn removal_index(arg: &[u8]) -> Option<usize> {
    let rest = arg.strip_prefix(b"-")?;
    if rest.is_empty() || !rest.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let text = std::str::from_utf8(rest).ok()?;
    let n = text.parse::<usize>().ok()?;
    (n > 0).then_some(n)
}

fn parse_piece(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn hms(text: &str) -> Option<(i64, i64, i64)> {
    let mut parts = text.split(':');
    let hour = parse_piece(parts.next()?)?;
    let min = parse_piece(parts.next()?)?;
    let sec = match parts.next() {
        Some(piece) => parse_piece(piece)?,
        None => 0,
    };
    if parts.next().is_some() || !(0..60).contains(&min) || !(0..60).contains(&sec) {
        return None;
    }
    Some((hour, min, sec))
}

fn join_command(args: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        out.extend(expansion::quote_bytes(arg));
    }
    out
}

impl Shell<'_> {
    pub(super) fn sched_builtin(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        if args.is_empty() {
            return self.list_sched(fds);
        }
        if args.len() == 1
            && let Some(index) = removal_index(&args[0])
        {
            return self.remove_sched(index);
        }
        let mut rest = args;
        let mut original = false;
        while let Some((arg, tail)) = rest.split_first() {
            if arg == b"--" {
                rest = tail;
                break;
            }
            if arg == b"-o" {
                original = true;
                rest = tail;
                continue;
            }
            break;
        }
        let Some((spec, command)) = rest.split_first() else {
            return Err(named("time required"));
        };
        if command.is_empty() {
            return Err(named("command required"));
        }
        let when = self
            .sched_instant(spec)
            .ok_or_else(|| named("invalid time"))?;
        let event = Event {
            when,
            command: join_command(command),
            original,
        };
        let pos = self
            .sched_events
            .iter()
            .position(|event| event.when > when)
            .unwrap_or(self.sched_events.len());
        self.sched_events.insert(pos, event);
        Ok(0)
    }

    fn remove_sched(&mut self, index: usize) -> Result<i32> {
        if index == 0 || index > self.sched_events.len() {
            return Err(named("no such event"));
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
            writeln!(
                out,
                "{} {stamp} {flag}{}",
                i + 1,
                String::from_utf8_lossy(&event.command)
            )?;
        }
        Ok(0)
    }

    fn sched_zone(&mut self) -> Option<(i64, String)> {
        self.get("TZ")
            .and_then(|value| modules::fixed_zone(&value.scalar()))
    }

    fn sched_stamp(&self, when: i64, zone: Option<&(i64, String)>) -> Result<String> {
        let secs = u64::try_from(when).map_err(|_| named("invalid time"))?;
        modules::format_time(b"%a %b %d %H:%M:%S %Y", secs, 0, zone)
    }

    fn sched_instant(&mut self, spec: &[u8]) -> Option<i64> {
        let text = std::str::from_utf8(spec).ok()?;
        let relative = text.starts_with('+');
        let body = text.strip_prefix('+').unwrap_or(text);
        if body.is_empty() {
            return None;
        }
        let now = self.wall_secs();
        if body.contains(':') {
            let (hour, min, sec) = hms(body)?;
            let span = hour
                .checked_mul(3600)?
                .checked_add(min.checked_mul(60)?)?
                .checked_add(sec)?;
            if relative {
                return now.checked_add(span);
            }
            if hour > 23 {
                return None;
            }
            return self.absolute_clock(now, hour, min, sec);
        }
        let secs = parse_piece(body)?;
        if relative {
            now.checked_add(secs)
        } else {
            Some(secs)
        }
    }

    /// The next HH:MM[:SS] in the shell's TZ. A time that has already passed
    /// today is scheduled for tomorrow.
    fn absolute_clock(&mut self, now: i64, hour: i64, min: i64, sec: i64) -> Option<i64> {
        let zone = self.sched_zone();
        let offset = zone.as_ref().map(|(seconds, _)| *seconds).unwrap_or(0);
        let shifted = now.checked_add(offset)?;
        let stamp = u64::try_from(shifted).ok()?;
        let local = platform::calendar_time(stamp, zone.is_some())?;
        let sod = i64::from(local.tm_hour) * 3600
            + i64::from(local.tm_min) * 60
            + i64::from(local.tm_sec);
        let target = hour * 3600 + min * 60 + sec;
        let mut when = shifted
            .checked_sub(sod)?
            .checked_add(target)?
            .checked_sub(offset)?;
        if when < now {
            when = when.checked_add(86_400)?;
        }
        Some(when)
    }

    pub(super) fn run_schedules(&mut self, fds: &Descriptors) {
        if !self.modules.loaded.contains_key("zsh/sched") {
            return;
        }
        let now = self.wall_secs();
        let pending = std::mem::take(&mut self.sched_events);
        let mut later = Vec::new();
        let mut due = Vec::new();
        for event in pending {
            if event.when <= now {
                due.push(event);
            } else {
                later.push(event);
            }
        }
        self.sched_events = later;
        for event in due {
            if self.jump.is_some() {
                break;
            }
            if let Err(error) = self.evaluate(&event.command, "sched", fds) {
                self.report(error, fds, None);
            }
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
