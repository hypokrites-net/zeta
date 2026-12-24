// TIMEFMT follows Src/jobs.c. Copyright (c) 1992-1997 Paul Falstad.
// See THIRD-PARTY-NOTICES.md.
use super::*;
use std::fmt::Write as _;
fn format_time(
    format: &str,
    label: &str,
    elapsed: f64,
    user: f64,
    system: f64,
    counters: &BTreeMap<char, i64>,
) -> String {
    let mut out = String::new();
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(mut key) = chars.next() else {
            break;
        };
        let modifier = if "*mun".contains(key) && chars.peek().is_some_and(|&c| "UES".contains(c)) {
            let m = key;
            key = chars.next().unwrap();
            Some(m)
        } else {
            None
        };
        match key {
            '%' => out.push('%'),
            'J' => out.push_str(label),
            'P' => {
                let percent = (user + system) * 100. / elapsed;
                let percent = if (0.0..f64::from(i32::MAX) + 1.0).contains(&percent) {
                    percent as i32
                } else {
                    i32::MIN
                };
                let _ = write!(out, "{percent}%");
            }
            'U' | 'E' | 'S' => {
                let v = match key {
                    'U' => user,
                    'S' => system,
                    _ => elapsed,
                };
                match modifier {
                    Some('m') => {
                        let _ = write!(out, "{:.0}ms", v * 1e3);
                    }
                    Some('u') => {
                        let _ = write!(out, "{:.0}us", v * 1e6);
                    }
                    Some('n') => {
                        let _ = write!(out, "{:.0}ns", v * 1e9);
                    }
                    Some('*') => {
                        let sec = v as u64;
                        if sec >= 3600 {
                            let _ =
                                write!(out, "{}:{:02}:{:05.2}", sec / 3600, sec / 60 % 60, v % 60.);
                        } else if sec >= 60 {
                            let _ = write!(out, "{}:{:05.2}", sec / 60, v % 60.);
                        } else {
                            let _ = write!(out, "{v:.3}");
                        }
                    }
                    _ => {
                        let _ = write!(out, "{v:.2}s");
                    }
                }
            }
            c if counters.contains_key(&c) => {
                let count = counters[&c];
                let cpu = user + system;
                let n = if matches!(c, 'X' | 'D' | 'K') {
                    if cpu > 0.0 {
                        (count as f64 / cpu) as i64
                    } else {
                        0
                    }
                } else {
                    count
                };
                let _ = write!(out, "{n}");
            }
            c => {
                out.push('%');
                out.push(c);
            }
        }
    }
    out
}
#[derive(Clone, Debug, Default)]
pub(crate) struct ProcessUsage {
    pub(crate) cpu: [f64; 2],
    pub(crate) counters: BTreeMap<char, i64>,
}

impl ProcessUsage {
    fn from_shell(usage: &Usage, row: usize) -> Self {
        Self {
            cpu: [usage.cpu[row * 2], usage.cpu[row * 2 + 1]],
            counters: usage.counters[row].clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Usage {
    pub(crate) cpu: [f64; 4],
    pub(crate) counters: [BTreeMap<char, i64>; 2],
}

impl Usage {
    pub(crate) fn read() -> io::Result<Self> {
        Ok(Self {
            cpu: platform::cpu_times()?,
            counters: platform::resource_counters()?,
        })
    }

    fn since(mut self, before: Self) -> Self {
        for (value, base) in self.cpu.iter_mut().zip(before.cpu) {
            *value = (*value - base).max(0.0);
        }
        for (row, base) in self.counters.iter_mut().zip(before.counters) {
            for (key, value) in row {
                if *key != 'M' {
                    *value -= base.get(key).copied().unwrap_or_default();
                }
            }
        }
        self
    }
}

#[derive(Clone, Copy)]
pub(super) struct ReportLimits {
    seconds: i64,
    kib: i64,
}

impl ReportLimits {
    fn matches(self, usage: &ProcessUsage) -> bool {
        let cpu = usage.cpu[0] + usage.cpu[1];
        let peak = usage.counters.get(&'M').copied().unwrap_or(0);
        (self.seconds >= 0 && cpu >= self.seconds as f64) || (self.kib >= 0 && peak > self.kib)
    }
}

pub(super) struct Timing {
    start: u128,
    usage: Usage,
}

impl<'a> Shell<'a> {
    pub(super) fn report_limits(&mut self) -> Option<ReportLimits> {
        let mut threshold = |name| {
            if self.get(name).is_some() {
                self.math(name).map_or(-1, |value| value.integer())
            } else {
                -1
            }
        };
        let seconds = threshold("REPORTTIME");
        let kib = threshold("REPORTMEMORY");
        (seconds >= 0 || kib >= 0).then_some(ReportLimits { seconds, kib })
    }

    pub(super) fn start_timing(&self) -> io::Result<Timing> {
        Ok(Timing {
            start: self.mono_ns(),
            usage: self.clock.usage()?,
        })
    }

    pub(super) fn finish_timing(
        &mut self,
        pipeline: &'a Pipeline<'a>,
        info: &PipelineInfo,
        started: Timing,
        limits: Option<ReportLimits>,
        fds: &Descriptors,
    ) -> Result<()> {
        let elapsed = self.mono_ns().saturating_sub(started.start) as f64 / 1e9;
        let usage = self.clock.usage()?.since(started.usage);
        let multiple = pipeline.commands.len() > 1;
        let subshell =
            matches!(pipeline.commands.as_slice(), [cmd] if matches!(cmd.form, Form::Subshell(_)));
        let jobs = pipeline
            .commands
            .len()
            .saturating_sub(usize::from(info.shell_only));
        // Earlier pipeline stages can run inside this process; a native
        // foreground command is accounted for in the child resource row.
        let fallback = ProcessUsage::from_shell(&usage, usize::from(!multiple && !subshell));
        let process = |index| {
            info.stage_usage
                .get(index)
                .and_then(Option::as_ref)
                .unwrap_or(&fallback)
        };
        if let Some(limits) = limits {
            let replaced = !self.options.contains_id(opt!("interactive"))
                && self.callstack.is_empty()
                && self.script.list.last().is_some_and(|item| {
                    let last = item.rest.last().map_or(&item.first, |(_, last)| last);
                    std::ptr::eq(last, pipeline)
                });
            if jobs == 0
                || (!multiple && !info.foreground_process && (!subshell || replaced))
                || !limits.matches(process(0))
            {
                return Ok(());
            }
        } else if info.shell_only {
            self.print_shell_time(elapsed, &usage, fds)?;
        }

        let in_function = self.callstack.iter().any(|frame| frame.function);
        for (index, cmd) in pipeline.commands.iter().take(jobs).enumerate() {
            // Src/exec.c: the last command of a job in a function gets no text.
            let unnamed = in_function && index + 1 == pipeline.commands.len();
            let label = if unnamed || limits.is_some() && subshell {
                String::new()
            } else if !multiple && !info.foreground_process && matches!(cmd.form, Form::Simple(_)) {
                pipeline.source.to_owned()
            } else {
                functions::job_command_text(cmd, &self.script.documents)
            };
            self.print_time(&label, elapsed, process(index), fds)?;
        }
        Ok(())
    }

    fn print_time(
        &mut self,
        name: &str,
        elapsed: f64,
        usage: &ProcessUsage,
        fds: &Descriptors,
    ) -> Result<()> {
        let fmt = self
            .get("TIMEFMT")
            .map(Data::scalar)
            .unwrap_or_else(|| b"%J  %U user %S system %P cpu %*E total".to_vec());
        writeln!(
            platform::file(fds, 2)?,
            "{}",
            format_time(
                &String::from_utf8_lossy(&fmt),
                name,
                elapsed,
                usage.cpu[0],
                usage.cpu[1],
                &usage.counters
            )
        )?;
        Ok(())
    }

    fn print_shell_time(&mut self, elapsed: f64, usage: &Usage, fds: &Descriptors) -> Result<()> {
        self.print_time("shell", elapsed, &ProcessUsage::from_shell(usage, 0), fds)?;
        self.print_time(
            "children",
            elapsed,
            &ProcessUsage::from_shell(usage, 1),
            fds,
        )
    }

    pub(super) fn timed(
        &mut self,
        pipeline: Option<&'a Pipeline<'a>>,
        fds: &Descriptors,
    ) -> Result<i32> {
        if let Some(pipeline) = pipeline {
            let started = self.start_timing()?;
            let info = self.eval_pipeline_inner(pipeline, &mut fds.clone());
            let status = self.last;
            self.finish_timing(pipeline, &info, started, None, fds)?;
            Ok(status)
        } else {
            let elapsed = self.mono_ns() as f64 / 1e9;
            self.print_shell_time(elapsed, &self.clock.usage()?, fds)?;
            Ok(0)
        }
    }
}

#[cfg(test)]
#[test]
fn timefmt_resource_counts_use_the_timed_cpu_interval() {
    let counters = BTreeMap::from([('M', 64), ('X', 24), ('D', 12), ('W', 3)]);
    assert_eq!(
        format_time("%M %X %D %W %Q", "job", 4., 1., 1., &counters),
        "64 12 6 3 %Q"
    );
    assert_eq!(format_time("%X", "job", 1., 0., 0., &counters), "0");
}

#[cfg(test)]
#[test]
fn timefmt_units_share_one_measurement() {
    assert_eq!(
        format_time(
            "%J %U %*S %mE %uE %nE %P %% %m%mm",
            "job",
            2.,
            0.5,
            0.25,
            &BTreeMap::new()
        ),
        "job 0.50s 0.250 2000ms 2000000us 2000000000ns 37% % %m%mm"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_unknown_and_incomplete_directives_are_preserved() {
        let counters = BTreeMap::new();
        for (input, expected) in [
            ("", ""),
            ("plain", "plain"),
            ("%", ""),
            ("%q %m %*", "%q %m %*"),
            ("%%%J", "%task"),
        ] {
            assert_eq!(
                format_time(input, "task", 1.0, 0.0, 0.0, &counters),
                expected
            );
        }
    }

    #[test]
    fn formats_time_boundaries_and_cpu_percentage() {
        let counters = BTreeMap::new();
        assert_eq!(
            format_time("%*E %P", "", 59.5, 1.0, 0.5, &counters),
            "59.500 2%"
        );
        assert_eq!(
            format_time("%*E %P", "", 60.25, 12.0, 3.0, &counters),
            "1:00.25 24%"
        );
        assert_eq!(
            format_time("%*E %P", "", 3661.5, 600.0, 300.0, &counters),
            "1:01:01.50 24%"
        );
        assert_eq!(
            format_time("%P", "", 0.0, 2.0, 1.0, &counters),
            "-2147483648%"
        );
    }

    #[test]
    fn resource_rates_and_direct_counts_vary() {
        let counters = BTreeMap::from([('X', 30), ('D', 15), ('K', 9), ('W', -3)]);
        assert_eq!(
            format_time("%X %D %K %W", "", 2.0, 2.0, 1.0, &counters),
            "10 5 3 -3"
        );
        assert_eq!(
            format_time("%X %D %K", "", 2.0, 0.0, 0.0, &counters),
            "0 0 0"
        );
    }
}
