use super::*;
use std::ffi::OsStr;

// A rooted name on Windows inherits the drive of the shell's cwd.
fn local_interpreter(cwd: &std::path::Path, name: &str, ext: &str) -> bool {
    let path = cwd.join(name);
    path.exists() || path.with_extension(ext).exists()
}

#[test]
fn posix_interpreters_use_the_same_path_for_queries_and_launch() {
    let tmp = tempdir().unwrap();
    let cwd = tmp.path();
    let bin = cwd.join("tools with spaces");
    fs::create_dir(&bin).unwrap();
    let mut env = platform::Environment::default();
    env.set("PATH", bin.as_os_str());
    env.set("PATHEXT", OsStr::new(".EXE"));
    for (name, program) in [
        ("/bin/sh", "sh"),
        ("/usr/bin/sh", "sh"),
        ("/bin/bash", "bash"),
        ("/usr/bin/bash", "bash"),
        ("/usr/bin/env", "env"),
    ] {
        let exe = bin.join(format!("{program}.EXE"));
        fs::write(&exe, []).unwrap();
        let native = OsStr::new(name);
        if local_interpreter(cwd, name, "exe") {
            continue;
        }
        assert_eq!(
            platform::paths(native, cwd, &env),
            std::slice::from_ref(&exe)
        );
        let source = format!(
            "PATH=\"$PWD/tools with spaces\"; PATHEXT=.EXE; whence -p '{name}'; type {name}; [ -x {name} ]"
        );
        let (status, out, err) = eval_at(&source, cwd);
        let path = exe.to_string_lossy().replace('\\', "/");
        assert_eq!(out, format!("{path}\n{name} is {path}\n"), "{err}");
        assert_eq!(status.last, 0, "{name}: {err}");
    }
    assert!(platform::posix_program(OsStr::new("/bin/env")).is_none());
}

#[test]
fn missing_posix_interpreter_reports_the_requested_path() {
    let tmp = tempdir().unwrap();
    let cwd = tmp.path();
    if local_interpreter(cwd, "/bin/sh", "ZETAMISSING") {
        return;
    }
    let (status, out, err) = eval_at(
        "PATH=''; PATHEXT=.ZETAMISSING; whence -p /bin/sh; [ -x /bin/sh ] && print found; /bin/sh",
        cwd,
    );
    assert_eq!(status.last, 127);
    assert_eq!(out, "");
    assert_eq!(err, "zsh:1: no such file or directory: /bin/sh\n");
}

#[test]
fn posix_interpreter_default_path_ignores_shell_path() {
    let tmp = tempdir().unwrap();
    let cwd = tmp.path();
    let mut env = platform::Environment::default();
    env.set("PATH", cwd.as_os_str());
    env.set("PATHEXT", OsStr::new(".EXE"));
    fs::write(cwd.join("sh.EXE"), []).unwrap();
    if local_interpreter(cwd, "/bin/sh", "exe") {
        return;
    }
    env.use_default_path = true;
    let host = platform::find_executable(OsStr::new("sh"), cwd, &env);
    let fallback = platform::find_executable(OsStr::new("sh.exe"), cwd, &env);
    let name = OsStr::new("/bin/sh");
    assert_eq!(
        platform::find_executable(name, cwd, &env),
        host.or_else(|| fallback.clone())
    );
    env.use_default_path = false;
    env.set("PATH", OsStr::new(""));
    assert_eq!(platform::find_executable(name, cwd, &env), fallback);
}
