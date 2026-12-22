use super::*;
use crate::limits::Id;
use windows_sys::Win32::System::JobObjects::*;

type Info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION;

pub(crate) fn validate_limit(id: u32, value: u64) -> io::Result<()> {
    set(&mut Info::default(), id, value)
}

fn set(info: &mut Info, id: u32, value: u64) -> io::Result<()> {
    if value == u64::MAX {
        return Ok(());
    }
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "limit outside Windows range");
    if value == 0 {
        return Err(invalid());
    }
    let basic = &mut info.BasicLimitInformation;
    if id == Id::RLIMIT_CPU as u32 {
        basic.PerProcessUserTimeLimit = value
            .checked_mul(10_000_000)
            .and_then(|n| n.try_into().ok())
            .ok_or_else(invalid)?;
        basic.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_TIME;
    } else if id == Id::RLIMIT_NPROC as u32 {
        basic.ActiveProcessLimit = value.try_into().map_err(|_| invalid())?;
        basic.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    } else if id == Id::RLIMIT_AS as u32 {
        info.ProcessMemoryLimit = value.try_into().map_err(|_| invalid())?;
        basic.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    } else {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

pub(super) fn settings(env: &Environment, pty: bool) -> io::Result<Option<Info>> {
    let mut info = Info::default();
    if pty {
        // If the owner disappears during shutdown, the last job handle still
        // ends the worker and its descendants.
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    }
    for (&id, &[soft, _]) in &env.limits {
        set(&mut info, id, soft)?;
    }
    Ok((info.BasicLimitInformation.LimitFlags != 0).then_some(info))
}
pub(super) fn apply(job: &OwnedHandle, info: &Info) -> io::Result<()> {
    // SAFETY: both the job and the fixed-size input remain live through the call.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(info).cast(),
            size_of::<Info>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[test]
fn job_limits_use_native_units() {
    let mut env = Environment::default();
    env.limits.insert(Id::RLIMIT_CPU as u32, [2, 4]);
    env.limits.insert(Id::RLIMIT_NPROC as u32, [3, 5]);
    env.limits.insert(Id::RLIMIT_AS as u32, [8192, 16384]);
    let info = settings(&env, true).unwrap().unwrap();
    assert_eq!(
        info.BasicLimitInformation.PerProcessUserTimeLimit,
        20_000_000
    );
    assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 3);
    assert_eq!(info.ProcessMemoryLimit, 8192);
    assert_eq!(
        info.BasicLimitInformation.LimitFlags,
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_PROCESS_TIME
            | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    );
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    assert!(!raw.is_null());
    apply(&unsafe { OwnedHandle::from_raw_handle(raw) }, &info).unwrap();
}
