//! Process containment for the sequential xtask suite driver.
use std::{
    io,
    process::{Child, Command},
};

#[cfg(windows)]
mod os {
    use super::*;
    use std::{
        io::Write,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::Stdio,
        ptr,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };

    pub struct SuiteTree(OwnedHandle);

    impl SuiteTree {
        pub fn spawn(command: &mut Command) -> io::Result<(Self, Child)> {
            // The xtask relay blocks on stdin until assignment succeeds. Even
            // a very fast interpreter cannot spawn outside the job.
            let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: CreateJobObjectW returned a fresh owned handle.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
            let mut child = command.stdin(Stdio::piped()).spawn()?;
            // SAFETY: both handles remain live for the call.
            let start = if unsafe { AssignProcessToJobObject(raw, child.as_raw_handle()) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                child.stdin.take().unwrap().write_all(&[1])
            };
            if let Err(error) = start {
                let _ = child.kill();
                let _ = wait_for_exit(&mut child);
                return Err(error);
            }
            Ok((job, child))
        }

        pub fn terminate(&self, child: &mut Child) -> io::Result<()> {
            // SAFETY: this job owns only this relay and its descendants.
            if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            wait_for_exit(child)
        }
    }
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::os::unix::process::CommandExt;

    pub struct SuiteTree(u32);

    impl SuiteTree {
        /// Only for the sequential harness, which owns all children on this thread.
        pub fn spawn(command: &mut Command) -> io::Result<(Self, Child)> {
            #[cfg(target_os = "linux")]
            {
                // PTY jobs can call setsid. Adopt them when their parent dies
                // so they cannot escape cleanup by changing process groups.
                if !children()?.is_empty() {
                    return Err(io::Error::other("suite runner already has children"));
                }
                // SAFETY: scalar prctl arguments, no pointers.
                if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            let child = command.process_group(0).spawn()?;
            Ok((Self(child.id()), child))
        }

        pub fn terminate(&self, child: &mut Child) -> io::Result<()> {
            assert_eq!(self.0, child.id());
            // A live, unreaped leader pins the process group ID.
            if child.try_wait()?.is_none() {
                // SAFETY: the child started its own group.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                child.kill()?;
                wait_for_exit(child)?;
            }
            #[cfg(target_os = "linux")]
            {
                let start = std::time::Instant::now();
                loop {
                    let remaining = children()?;
                    if remaining.is_empty() {
                        break;
                    }
                    if start.elapsed().as_secs() >= 2 {
                        return Err(io::Error::other("suite descendants did not exit"));
                    }
                    for pid in remaining {
                        // SAFETY: direct children cannot have their PIDs
                        // reused until this single waiter reaps them.
                        unsafe {
                            libc::kill(pid, libc::SIGKILL);
                            libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            Ok(())
        }
    }

    #[cfg(target_os = "linux")]
    fn children() -> io::Result<Vec<i32>> {
        std::fs::read_to_string("/proc/thread-self/children")?
            .split_whitespace()
            .map(|id| {
                id.parse::<i32>()
                    .ok()
                    .filter(|&pid| pid > 1)
                    .ok_or_else(|| io::Error::other("invalid child PID"))
            })
            .collect()
    }
}

pub use os::SuiteTree;

fn wait_for_exit(child: &mut Child) -> io::Result<()> {
    let start = std::time::Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed().as_secs() >= 2 {
            return Err(io::Error::other("suite driver did not exit"));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}
