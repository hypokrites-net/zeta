#![cfg(windows)]
mod common;

use std::{
    fs,
    os::windows::fs::OpenOptionsExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[track_caller]
fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for job");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// Run this test executable as an ordinary pipeline stage, which is not zeta.
// Windows releases the exclusive file handle on process death.
#[test]
fn stage() {
    let Ok(name) = std::env::var("ZETA_STAGE") else {
        return;
    };
    let _lock = fs::File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(name)
        .unwrap();
    let start = Instant::now();
    while !std::path::Path::new("stop").exists() && start.elapsed() < Duration::from_secs(25) {
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn default_signal_ends_pipeline_and_spares_disowned_stages() {
    for (signal, code, nested) in [
        ("TERM", 143, false),
        ("HUP", 129, false),
        ("KILL", 137, false),
        ("TERM", 143, true),
        ("HUP", 129, true),
        ("KILL", 137, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let shell = || {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_zeta"));
            common::isolate(&mut cmd, dir.path());
            cmd.current_dir(dir.path())
                .env("LIMINAL_IPC_DIR", dir.path())
                .stdout(Stdio::null())
                .arg("-fc");
            cmd
        };
        let mut child = shell()
            .arg(
                r#"
            ZETA_STAGE=free "$1" --exact stage &
            disown %1 || exit 20
            ZETA_STAGE=protected "$1" --exact stage &
            setopt NO_HUP
            if [[ $2 = nested ]]; then
                (print $$ > target; ZETA_STAGE=left "$1" --exact stage | ZETA_STAGE=right "$1" --exact stage)
                exit $?
            fi
            ZETA_STAGE=left "$1" --exact stage | ZETA_STAGE=right "$1" --exact stage
        "#,
            )
            .arg("job")
            .arg(std::env::current_exe().unwrap())
            .arg(if nested { "nested" } else { "process" })
            .spawn()
            .unwrap();
        let locked = |name: &str| {
            fs::File::open(dir.path().join(name)).is_err_and(|e| e.raw_os_error() == Some(32))
        };
        until(|| {
            ["free", "protected", "left", "right"]
                .into_iter()
                .all(locked)
        });
        let pid = if nested {
            fs::read_to_string(dir.path().join("target"))
                .unwrap()
                .trim()
                .parse::<u32>()
                .unwrap()
        } else {
            child.id()
        };
        assert!(
            shell()
                .arg(format!("kill -{signal} {pid}"))
                .status()
                .unwrap()
                .success()
        );
        until(|| child.try_wait().unwrap().is_some());
        assert_eq!(child.wait().unwrap().code(), Some(code));
        until(|| !locked("left") && !locked("right"));
        assert!(locked("free") && locked("protected"));
        fs::write(dir.path().join("stop"), []).unwrap();
        until(|| !locked("free") && !locked("protected"));
    }
}
