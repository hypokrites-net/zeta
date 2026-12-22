use crate::tests::eval_at;
use std::{
    fs::{self, File, FileTimes},
    time::{Duration, UNIX_EPOCH},
};

fn check(cwd: &std::path::Path, script: &str, expected: &str) {
    let (_, out, err) = eval_at(script, cwd);
    assert!(err.is_empty(), "{script}: {err}");
    assert_eq!(out, expected, "{script}");
}

#[test]
fn unary_file_tests_follow_redirections() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.exe");
    fs::write(&input, "data").unwrap();
    File::options()
        .write(true)
        .open(&input)
        .unwrap()
        .set_times(
            FileTimes::new()
                .set_accessed(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
                .set_modified(UNIX_EPOCH + Duration::from_secs(2_000_000_000)),
        )
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&input, fs::Permissions::from_mode(0o700)).unwrap();
    }
    check(
        dir.path(),
        "[[ -O /dev/fd/0 && -G /dev/stdin && -s /dev/fd/0 && -f /dev/stdin ]] <input.exe; print $?
         [[ -N /dev/stdin ]] <input.exe; print $?
         [[ -x /dev/fd/0 ]] <input.exe; print $?
         test -r /dev/stdin <input.exe; print $?
         [ -w /dev/stderr ] 2>output; print $?
         [[ -a /dev/stdout && -e /dev/fd/1 && ! -s /dev/stdout ]] >output; print $?
         [[ ! -d /dev/stdin && ! -s /dev/stdin ]] <output; print $?",
        "0\n0\n0\n0\n0\n0\n0\n",
    );
}

#[cfg(unix)]
#[test]
fn attached_pipes_keep_their_type_and_descriptor_link() {
    use crate::{Descriptors, Interactive, platform};
    let dir = tempfile::tempdir().unwrap();
    let mut session = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    let (read, _write) = platform::pipe().unwrap();
    let pipe = session
        .shell
        .substitution_pipe_path(&read, &session.fds)
        .unwrap();
    let pipe = std::str::from_utf8(&pipe).unwrap();
    let script = format!("[[ -p {pipe} && -h {pipe} && ! -d {pipe} ]]");
    assert_eq!(
        session
            .shell
            .evaluate(script.as_bytes(), "test", &session.fds)
            .unwrap(),
        0
    );
    let fd = pipe.rsplit_once('/').unwrap().1.parse().unwrap();
    session.fds.insert(fd, None);
    let script = format!("[[ ! -e {pipe} && ! -h {pipe} ]]");
    assert_eq!(
        session
            .shell
            .evaluate(script.as_bytes(), "test", &session.fds)
            .unwrap(),
        0
    );
}

#[test]
fn binary_file_tests_use_both_descriptor_operands() {
    let dir = tempfile::tempdir().unwrap();
    for (name, seconds) in [("older", 1_000_000_000), ("newer", 1_000_000_100)] {
        File::create(dir.path().join(name))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }
    check(
        dir.path(),
        "exec 7<newer
         [[ /dev/fd/7 -nt /dev/stdin && older -ot /dev/fd/7 ]] <older; print $?
         test /dev/stdin -ef /dev/fd/7 <newer; print $?
         [ newer -ef /dev/stdin ] <older; print $?
         [[ /dev/fd/7 -ef newer ]] 7<older; print $?
         [[ /dev/fd/7 -ef newer ]]; print $?",
        "0\n0\n1\n1\n0\n",
    );
}

#[test]
fn closed_descriptors_are_missing_for_file_tests() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("input"), "data").unwrap();
    check(
        dir.path(),
        "[[ -f /dev/stdin ]] <input; print $?
         [[ ! -e /dev/fd/0 && ! -r /dev/stdin && ! -O /dev/fd/0 ]] 0<&-; print $?
         [[ ! -e /dev/stdout ]] 1>&-; print $?
         [[ ! -e /dev/stderr ]] 2>&-; print $?
         exec 7<input
         [[ -s /dev/fd/7 ]]; print $?
         exec 7<&-
         [[ ! -e /dev/fd/7 && ! -s /dev/fd/7 && ! (input -nt /dev/fd/7) &&
            ! (/dev/fd/7 -ot input) && ! (/dev/fd/7 -ef /dev/fd/7) ]]; print $?
         [[ ! -e /dev/fd/2147483648 ]]; print $?",
        "0\n0\n0\n0\n0\n0\n0\n",
    );
}
