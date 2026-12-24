// Follows zsh Src/Modules/sleep.c. See THIRD-PARTY-NOTICES.md.
use super::*;
use std::time::{Duration, Instant};

pub(super) const NAME: &str = "zsh/sleep";
pub(super) const FEATURES: &[&str] = &["b:sleep"];

fn sleep_error(message: String) -> Fault {
    Fault {
        builtin: Some("sleep"),
        ..Fault::error(message)
    }
}

/// A finite number followed by one character: the unit form `1d`, `2.5h`.
/// `None` sends the argument to arithmetic, as sscanf's two-field test does.
fn unit_value(arg: &str) -> Option<std::result::Result<f64, ()>> {
    let (head, unit) = arg.split_at(arg.len().checked_sub(arg.chars().last()?.len_utf8())?);
    let unit = unit.chars().next()?;
    let value = head.trim_start().parse::<f64>().ok()?;
    // A trailing exponent marker or digit keeps the number open in strtod.
    if !value.is_finite() || matches!(unit, 'e' | 'E' | '.' | '0'..='9' | '+' | '-') {
        return None;
    }
    Some(match unit {
        'd' => Ok(value * 86400.0),
        'h' => Ok(value * 3600.0),
        'm' => Ok(value * 60.0),
        's' => Ok(value),
        _ => Err(()),
    })
}

impl Shell<'_> {
    pub(super) fn sleep(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        match args.first().map(Vec::as_slice) {
            Some(b"-" | b"--") => args = &args[1..],
            Some([b'-', c, ..]) if c.is_ascii_alphabetic() => {
                return Err(sleep_error(format!("bad option: -{}", *c as char)));
            }
            _ => {}
        }
        if args.is_empty() {
            return Err(sleep_error("not enough arguments".into()));
        }
        let mut sec = 0.0f64;
        for arg in args {
            let text = String::from_utf8_lossy(arg);
            let value = match unit_value(&text) {
                Some(Ok(v)) => Some(v),
                Some(Err(())) => None,
                None => match self.math(&text) {
                    Ok(arithmetic::Number::Int(n)) => Some(n as f64),
                    Ok(arithmetic::Number::Float(f)) if !f.is_nan() => Some(f),
                    Ok(_) => None,
                    Err(e) => {
                        self.report_at(e, fds, self.line);
                        None
                    }
                },
            };
            let Some(value) = value else {
                return Err(sleep_error(format!("invalid time interval: {text}")));
            };
            sec += value;
        }
        if sec.is_nan() || sec < 0.0 {
            return Err(sleep_error(
                "sum of time intervals must be a non-negative number".into(),
            ));
        }
        let time = Duration::try_from_secs_f64(sec).unwrap_or(Duration::MAX);
        if !self.interruptible() {
            std::thread::sleep(time);
            return Ok(0);
        }
        // A trap ends the wait as it ends nanosleep.
        let start = Instant::now();
        loop {
            if self.signal_ready() {
                let caught = self.pending_signals(fds).is_some();
                if self.jump.is_some() {
                    return Ok(self.last);
                }
                if caught {
                    return Ok(1);
                }
            }
            let left = time.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(0);
            }
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;

    fn run(script: &str) -> (i32, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(&format!("zmodload zsh/sleep\n{script}"), dir.path());
        (status.last, out, err)
    }

    #[test]
    fn option_end_marker_alone_is_not_enough_arguments() {
        let (status, _, err) = run("sleep -");
        assert_eq!(status, 1);
        assert!(err.contains("sleep:2: not enough arguments"), "{err}");
        let (status, _, err) = run("sleep -x 1");
        assert_eq!(status, 1);
        assert!(err.contains("bad option: -x"), "{err}");
    }

    #[test]
    fn units_and_arithmetic_sum_before_the_sign_check() {
        let (status, out, err) = run("typeset -F SECONDS; s=$SECONDS
            sleep - 1d -86399.95 && sleep - 0x0 '2#0' n+0 1-1 0e0s -0d &&
            (( SECONDS - s >= 0.05 && SECONDS - s < 1 )) && print ok");
        assert_eq!((status, out.as_str(), err.as_str()), (0, "ok\n", ""));
    }

    #[test]
    fn invalid_intervals_follow_sleep_c() {
        let (status, _, err) =
            run("for 1 in 0x 0xx 1a NaN -Inf; do sleep - $1; done; infm=; sleep - infm");
        assert_eq!(status, 0);
        let lines: Vec<_> = err.lines().map(|l| l.split_once(": ").unwrap().1).collect();
        assert_eq!(
            lines,
            [
                "invalid time interval: 0x",
                "bad math expression: operator expected at `x'",
                "invalid time interval: 0xx",
                "invalid time interval: 1a",
                "invalid time interval: NaN",
                "sum of time intervals must be a non-negative number",
            ]
        );
    }
}
