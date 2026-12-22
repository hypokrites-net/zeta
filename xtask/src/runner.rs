//! Shared process boundary for the explicit comparison and plugin harnesses.
use std::{
    env,
    io::{self, Read, Write},
    path::Path,
    process::{Command, ExitStatus, Output, Stdio},
    sync::{Arc, Mutex},
    thread,
};

pub(super) fn isolate(command: &mut Command, home: &Path) {
    command.current_dir(home).env_clear();
    // Shell tests use external utilities. Forward their search path and the
    // platform runtime variables, never shell settings or trace destinations.
    for name in [
        "PATH",
        "PATHEXT",
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "TMP",
        "TEMP",
        "TMPDIR",
    ] {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    for name in [
        "HOME",
        "ZDOTDIR",
        "XDG_CACHE_HOME",
        "LOCALAPPDATA",
        "USERPROFILE",
        "APPDATA",
    ] {
        command.env(name, home);
    }
}

pub(super) fn summary(status: impl std::fmt::Display, stdout: &[u8], stderr: &[u8]) -> String {
    format!(
        "{status}, stdout {} bytes, stderr {} bytes",
        stdout.len(),
        stderr.len()
    )
}

pub(super) fn read_output(mut reader: impl Read) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    reader.by_ref().take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        // Do not strand the child in write(2) or compare a truncated transcript.
        io::copy(&mut reader, &mut io::sink())?;
        return Err(io::Error::other("harness output exceeded 8 MiB per stream"));
    }
    Ok(bytes)
}

fn collect(
    stdout: impl Read + Send,
    stderr: impl Read + Send,
    input: Option<(impl Write, &[u8])>,
    wait: impl FnOnce() -> io::Result<ExitStatus>,
) -> io::Result<Output> {
    thread::scope(|scope| {
        let out = scope.spawn(move || read_output(stdout));
        let err = scope.spawn(move || read_output(stderr));
        let write = input.map_or(Ok(()), |(mut writer, bytes)| writer.write_all(bytes));
        // The stdin handle has closed. Reap even after a write or read error.
        let status = wait()?;
        if let Err(e) = write
            && e.kind() != io::ErrorKind::BrokenPipe
        {
            return Err(e);
        }
        Ok(Output {
            status,
            stdout: out.join().unwrap()?,
            stderr: err.join().unwrap()?,
        })
    })
}

/// With no input buffer the caller supplies null stdin or a fixture file.
pub(super) fn capture(command: &mut Command, input: Option<&[u8]>) -> io::Result<Output> {
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    collect(
        child.stdout.take().unwrap(),
        child.stderr.take().unwrap(),
        child.stdin.take().zip(input),
        || child.wait(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_and_oracle_commands_discard_inherited_settings_and_output() {
        let mut cmd = Command::new("fixture");
        cmd.env("HISTFILE", "sentinel")
            .env("ZETA_TRACE_KEYS", "sentinel")
            .env("FPATH", "sentinel")
            .env("HOME", "sentinel");
        let scratch = tempfile::tempdir().unwrap();
        isolate(&mut cmd, scratch.path());
        assert_eq!(cmd.get_current_dir(), Some(scratch.path()));
        assert!(cmd.get_envs().all(|(_, v)| v != Some("sentinel".as_ref())));
        assert_eq!(
            summary(1, b"sentinel", b"sentinel"),
            "1, stdout 8 bytes, stderr 8 bytes"
        );
    }

    #[test]
    fn suite_reports_each_case_and_keeps_the_verdict() {
        let progress = b"Running test: first\nTest successful.\nRunning test: second\n";
        let finish = b"Test example.ztst failed: bad status\n";
        let mut report = Vec::new();
        let input = progress.as_slice().chain(finish.as_slice());
        let captured = suite_stream(input, &mut report, SUITE_STDOUT_LIMIT).unwrap();
        assert_eq!(report, [progress.as_slice(), finish].concat());
        assert_eq!(captured, report);

        // A reader that never sees EOF must still expose the last case.
        struct Timeout;
        impl Read for Timeout {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::TimedOut.into())
            }
        }
        report.clear();
        let stalled = progress.as_slice().chain(Timeout);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let tee = Tee(&mut report, Arc::clone(&seen));
        let error = suite_stream(stalled, tee, SUITE_STDOUT_LIMIT).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(report, progress);
        assert_eq!(*seen.lock().unwrap(), progress);
    }

    #[test]
    fn suite_diagnostics_are_capped_once_and_drained() {
        let warning = b"zsh:ulimit: invalid option: -N31\n";
        let input = warning.repeat(1024);
        let mut unread = input.as_slice().chain(io::repeat(0).take(9 * 1024 * 1024));
        let mut report = Vec::new();
        suite_stream(&mut unread, &mut report, SUITE_STDERR_LIMIT).unwrap();
        assert_eq!(unread.get_ref().1.limit(), 0);
        assert_eq!(&report[..SUITE_STDERR_LIMIT], &input[..SUITE_STDERR_LIMIT]);
        assert_eq!(
            &report[SUITE_STDERR_LIMIT..],
            b"\n[xtask: suite output truncated at 16384 bytes]\n"
        );
    }

    #[test]
    fn oversized_stdout_cannot_end_in_a_false_success_record() {
        let ok = b"example.ztst: all tests successful.\n";
        let exact = suite_stream(ok.as_slice(), io::sink(), ok.len()).unwrap();
        assert_eq!(exact, ok);
        let input = ok.as_slice().chain(b"more output".as_slice());
        let captured = suite_stream(input, io::sink(), ok.len()).unwrap();
        assert!(captured.starts_with(ok));
        assert_eq!(
            &captured[ok.len()..],
            format!("\n[xtask: suite output truncated at {} bytes]\n", ok.len()).as_bytes()
        );
    }

    #[test]
    fn oversized_streams_are_drained_before_failure() {
        let mut stream = io::repeat(0).take(9 * 1024 * 1024);
        let error = read_output(&mut stream).expect_err("oversize output accepted");
        assert_eq!(stream.limit(), 0);
        assert_eq!(
            error.to_string(),
            "harness output exceeded 8 MiB per stream"
        );
    }

    #[test]
    fn failed_input_still_closes_and_waits() {
        struct Failed<'a>(&'a std::cell::Cell<bool>);
        impl Write for Failed<'_> {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::WriteZero.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Drop for Failed<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let closed = std::cell::Cell::new(false);
        let mut waited = false;
        let result = collect(
            io::empty(),
            io::empty(),
            Some((Failed(&closed), b"input")),
            || {
                assert!(closed.get());
                waited = true;
                Ok(ExitStatus::default())
            },
        );
        assert!(waited);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WriteZero);
    }
}

/// Poll both the driver and the readers. An orphan can hold a pipe open
/// even after a successful driver exit.
fn monitor<T>(
    child: &mut T,
    limit: std::time::Duration,
    mut elapsed: impl FnMut() -> std::time::Duration,
    mut sleep: impl FnMut(std::time::Duration),
    mut poll: impl FnMut(&mut T) -> io::Result<(bool, bool)>,
    terminate: impl FnOnce(&mut T) -> io::Result<()>,
) -> io::Result<bool> {
    let result = loop {
        let remaining = limit.saturating_sub(elapsed());
        if remaining.is_zero() {
            break Ok(false);
        }
        match poll(child) {
            Ok((true, true)) => break Ok(true),
            Ok(_) => sleep(remaining.min(std::time::Duration::from_millis(20))),
            Err(e) => break Err(e),
        }
    };
    // Also clean up background jobs which closed their inherited pipes.
    terminate(child)?;
    result
}

const SUITE_STDOUT_LIMIT: usize = 256 * 1024;
const SUITE_STDERR_LIMIT: usize = 16 * 1024;

// Forward progress as it arrives, even if a later case times out. Bound
// each pipe independently so a diagnostic flood cannot bury case results.
fn suite_stream(
    mut reader: impl Read,
    mut report: impl Write,
    limit: usize,
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let start = bytes.len();
        let keep = n.min(limit - start);
        bytes.extend_from_slice(&buf[..keep]);
        if keep < n {
            // Include the marker in the capture too: a prefix ending with
            // a success record must never count as a complete transcript.
            writeln!(bytes, "\n[xtask: suite output truncated at {limit} bytes]")?;
        }
        report.write_all(&bytes[start..])?;
        report.flush()?;
        if keep < n {
            io::copy(&mut reader, &mut io::sink())?;
            break;
        }
    }
    Ok(bytes)
}

/// Passes a report on and keeps a copy that outlives a blocked reader.
struct Tee<W>(W, Arc<Mutex<Vec<u8>>>);
impl<W: Write> Write for Tee<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1.lock().unwrap().extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// The suite's output, or after the time limit what it had printed until then.
pub(super) fn suite_output(
    command: &mut Command,
    start: std::time::Instant,
    limit: std::time::Duration,
) -> io::Result<Result<Output, Vec<u8>>> {
    if start.elapsed() >= limit {
        return Ok(Err(Vec::new()));
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (tree, mut child) = zeta_exec::SuiteTree::spawn(command)?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let report = Tee(io::stdout(), Arc::clone(&seen));
    let out = thread::spawn(move || suite_stream(stdout, report, SUITE_STDOUT_LIMIT));
    let err = thread::spawn(move || suite_stream(stderr, io::stderr(), SUITE_STDERR_LIMIT));
    if !monitor(
        &mut child,
        limit,
        || start.elapsed(),
        thread::sleep,
        |child| {
            Ok((
                child.try_wait()?.is_some(),
                out.is_finished() && err.is_finished(),
            ))
        },
        |child| tree.terminate(child),
    )? {
        // Never join a blocked reader on timeout. What it has read so far
        // still tells which cases passed.
        return Ok(Err(seen.lock().unwrap().clone()));
    }
    Ok(Ok(Output {
        status: child.wait()?,
        stdout: out.join().unwrap()?,
        stderr: err.join().unwrap()?,
    }))
}

#[test]
fn deadline_terminates_stalled_tree_and_bounds_polling() {
    use std::{cell::Cell, time::Duration};
    for (driver, pipes, expected) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let now = Cell::new(Duration::ZERO);
        let limit = Duration::from_millis(45);
        let mut polls = 0;
        let mut killed = false;
        let completed = monitor(
            &mut killed,
            limit,
            || now.get(),
            |step| now.set(now.get() + step),
            |_| {
                polls += 1;
                assert!(polls <= 3);
                Ok((driver && polls >= 2, pipes))
            },
            |tree| {
                *tree = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(killed);
        assert_eq!(completed, expected);
        assert_eq!(
            now.get(),
            if expected {
                Duration::from_millis(20)
            } else {
                limit
            }
        );
    }
}
