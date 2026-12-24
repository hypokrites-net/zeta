// zsh/zprof. Call counts and self/total time follow zshmodules(1).
// This file is original. See THIRD-PARTY-NOTICES.md.
use std::io::Write;

use super::*;

#[derive(Clone, Default)]
pub(super) struct Entry {
    calls: u64,
    self_ns: u128,
    total_ns: u128,
}

const HEADER: &str = "num  calls                time                       self            name";
const RULE: &str =
    "-----------------------------------------------------------------------------------";

fn named(message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("zprof"),
        ..Fault::error(message)
    }
}

fn secs(ns: u128) -> String {
    let centis = (ns.saturating_add(5_000_000)) / 10_000_000;
    format!("{}.{:02}", centis / 100, centis % 100)
}

fn percent(part: u128, whole: u128) -> String {
    if whole == 0 {
        return "0.00".to_string();
    }
    let hundredths = part.saturating_mul(10_000).saturating_add(whole / 2) / whole;
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

fn profile_line(
    n: usize,
    calls: u64,
    total: u128,
    own: u128,
    sum_total: u128,
    sum_self: u128,
    name: &str,
) -> String {
    let avg_total = if calls == 0 {
        0
    } else {
        total / u128::from(calls)
    };
    let avg_self = if calls == 0 {
        0
    } else {
        own / u128::from(calls)
    };
    format!(
        "{n:>2}) {calls:>6} {total:>12} {avg_total:>8} {pt:>7}% {own:>12} {avg_self:>8} {ps:>7}%  {name}",
        total = secs(total),
        avg_total = secs(avg_total),
        pt = percent(total, sum_total),
        own = secs(own),
        avg_self = secs(avg_self),
        ps = percent(own, sum_self),
    )
}

impl Shell<'_> {
    pub(super) fn profile_enter(&mut self) -> Option<u128> {
        if !self.modules.loaded.contains_key("zsh/zprof") {
            return None;
        }
        let start = self.mono_ns();
        self.profile_stack.push(0);
        Some(start)
    }

    pub(super) fn profile_leave(&mut self, name: &[u8], start: u128) {
        let child = self.profile_stack.pop().unwrap_or(0);
        let total = self.mono_ns().saturating_sub(start);
        let own = total.saturating_sub(child.min(total));
        let entry = self.profile.entry(name.to_vec()).or_default();
        entry.calls = entry.calls.saturating_add(1);
        entry.self_ns = entry.self_ns.saturating_add(own);
        entry.total_ns = entry.total_ns.saturating_add(total);
        if let Some(parent) = self.profile_stack.last_mut() {
            *parent = parent.saturating_add(total);
        }
    }

    pub(super) fn zprof_builtin(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        if args.iter().any(|arg| arg == b"-c") {
            if args.iter().any(|arg| arg != b"-c") {
                return Err(named("too many arguments"));
            }
            self.profile.clear();
            return Ok(0);
        }
        if let Some(arg) = args.first() {
            if let Some(flag) = arg.strip_prefix(b"-")
                && !flag.is_empty()
                && flag.iter().all(u8::is_ascii)
            {
                let text = String::from_utf8_lossy(flag);
                return Err(named(format!("bad option: {text}")));
            }
            return Err(named("too many arguments"));
        }
        let mut rows: Vec<_> = self.profile.iter().collect();
        rows.sort_by(|a, b| {
            b.1.self_ns
                .cmp(&a.1.self_ns)
                .then(b.1.total_ns.cmp(&a.1.total_ns))
                .then(a.0.cmp(b.0))
        });
        let sum_total = rows
            .iter()
            .fold(0u128, |sum, (_, e)| sum.saturating_add(e.total_ns));
        let sum_self = rows
            .iter()
            .fold(0u128, |sum, (_, e)| sum.saturating_add(e.self_ns));
        let mut out = platform::file(fds, 1)?;
        writeln!(out, "{HEADER}")?;
        writeln!(out, "{RULE}")?;
        for (i, (name, entry)) in rows.iter().enumerate() {
            let label = String::from_utf8_lossy(name);
            writeln!(
                out,
                "{}",
                profile_line(
                    i + 1,
                    entry.calls,
                    entry.total_ns,
                    entry.self_ns,
                    sum_total,
                    sum_self,
                    &label,
                )
            )?;
        }
        Ok(0)
    }
}
