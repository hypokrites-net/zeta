//! zsh 5.9.3 module service snapshots from Doc/Zsh/mod_*.yo and Src/Modules.
//! With ZETA_ORACLE_ZSH set to the pinned release executable, check the snapshots with:
//! `rustc --edition 2024 zeta-exec/src/tests/services_differential.rs -o target/services-diff`
//! `target/services-diff` (run this standalone driver under a timeout).

type Case = (&'static str, i32, &'static str, &'static str);
type Group = (&'static str, &'static [Case]);

fn script(module: &str, body: &str) -> String {
    format!("export LC_ALL=C TZ=UTC TERM=xterm-256color; zmodload zsh/{module}; {body}")
}

fn fixtures(dir: &std::path::Path) {
    for (name, text) in [("input", "abc"), ("-input", "abc"), ("empty", "")] {
        std::fs::write(dir.join(name), text).unwrap();
    }
}

fn check(release: bool, mut run: impl FnMut(&str) -> (i32, String, String)) {
    let mut errors = Vec::new();
    let mut total = 0;
    for &(module, cases) in GROUPS {
        for &(body, status, out, err) in cases {
            let (status, out, err) = if release {
                (status, out, err)
            } else {
                FORK.iter()
                    .find(|row| row.0 == body)
                    .map_or((status, out, err), |row| (row.1, row.2, row.3))
            };
            total += 1;
            let actual = run(&script(module, body));
            if (actual.0, actual.1.as_str(), actual.2.as_str()) != (status, out, err) {
                errors.push(format!(
                    "{module} / {body}\n  expected {status} {out:?} {err:?}\n  received {} {:?} {:?}",
                    actual.0, actual.1, actual.2,
                ));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "{} of {total} differences\n{}",
        errors.len(),
        errors.join("\n")
    );
    println!("{total}/{total} module service cases matched");
}

#[test]
fn services_differential() {
    check(false, |source| {
        let dir = tempfile::tempdir().unwrap();
        fixtures(dir.path());
        let (status, out, err) = crate::tests::eval_at(source, dir.path());
        (status.last, out, err)
    });
}

#[test]
fn datetime_uses_the_shell_clock() {
    let mut shell = crate::tests::prompt(None);
    let source = script(
        "datetime",
        "strftime '%s|%.'; print -r -- \"$EPOCHSECONDS:$EPOCHREALTIME:$epochtime\"",
    );
    assert_eq!(shell.eval(&source), 0);
    assert_eq!(
        shell.take_out(),
        "1700000000|000\n1700000000:1700000000.000000000:1700000000 0\n"
    );
    assert!(shell.take_err().is_empty());
}

#[test]
fn flock_timeout_then_unlock() {
    let dir = tempfile::tempdir().unwrap();
    fixtures(dir.path());
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.path().join("input"))
        .unwrap();
    lock.try_lock().unwrap();
    let (status, out, err) = crate::tests::eval_at(
        &script("system", "zsystem flock -t 0 -i 0.001 input"),
        dir.path(),
    );
    assert_eq!((status.last, out.as_str(), err.as_str()), (2, "", ""));
    lock.unlock().unwrap();
    let (status, out, err) = crate::tests::eval_at(
        &script(
            "system",
            "zsystem flock -t0 -f fd input && zsystem flock -u fd",
        ),
        dir.path(),
    );
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "", ""));
    lock.try_lock().unwrap();
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[allow(unsafe_code)]
fn sysopen_sets_host_status_flags() {
    use std::os::fd::AsRawFd;

    let dir = tempfile::tempdir().unwrap();
    fixtures(dir.path());
    let source = script("system", "sysopen -r -o nonblock,noatime,sync -u 7 input");
    let fds = crate::Descriptors::new();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let shell = &mut session.shell;
    assert_eq!(shell.evaluate(source.as_bytes(), "zsh", &fds).unwrap(), 0);
    let fd = shell.permanent_fds[&7].1.as_ref().unwrap().as_raw_fd();
    // SAFETY: the runtime still owns the descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    let requested = libc::O_NONBLOCK | libc::O_NOATIME | libc::O_SYNC;
    assert!(flags >= 0);
    assert_eq!(flags & requested, requested);
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[allow(unsafe_code)]
fn nonblocking_pipe_keeps_the_unwritten_tail() {
    use std::{
        io::{Read, Seek, Write},
        os::fd::AsRawFd,
        sync::Arc,
    };

    let dir = tempfile::tempdir().unwrap();
    let (mut reader, writer) = crate::platform::pipe().unwrap();
    let raw = writer.as_raw_fd();
    // SAFETY: writer owns the live descriptor throughout these fcntl calls.
    let capacity = unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        assert!(flags >= 0);
        assert_eq!(libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK), 0);
        usize::try_from(libc::fcntl(raw, libc::F_GETPIPE_SZ)).unwrap()
    };
    let mut input = crate::tests::tempfile().unwrap();
    input.write_all(&vec![b'x'; capacity + 1]).unwrap();
    input.rewind().unwrap();
    let mut out = crate::tests::tempfile().unwrap();
    let fds = crate::Descriptors::from([
        (0, Some(Arc::new(input))),
        (1, Some(Arc::new(out.try_clone().unwrap()))),
        (7, Some(Arc::new(writer))),
    ]);
    let source = script(
        "system",
        &format!(
            "sysread -s {} -o7 -c n tail; print -r -- \"$?:$n:$tail\"; syswrite -o7 -c n y; print -r -- \"$?:$n\"",
            capacity + 1
        ),
    );
    let parsed = zeta_parse::parse(&source).unwrap();
    let mut shell = crate::new_runtime("zsh", dir.path().into(), &[]);
    crate::run(&parsed, &source, "zsh", &mut shell, fds);
    out.rewind().unwrap();
    let mut text = String::new();
    out.read_to_string(&mut text).unwrap();
    assert_eq!(text, "3:1:x\n2:0\n");
    let mut written = vec![0; capacity];
    reader.read_exact(&mut written).unwrap();
    assert!(written.iter().all(|&byte| byte == b'x'));
}

#[cfg(not(test))]
fn main() {
    use std::{
        env, fs,
        process::{Command, Stdio},
    };
    let oracle =
        fs::canonicalize(env::var_os("ZETA_ORACLE_ZSH").expect("set ZETA_ORACLE_ZSH")).unwrap();
    let version = Command::new(&oracle).arg("--version").output().unwrap();
    assert!(
        version.stdout.starts_with(b"zsh 5.9.3 "),
        "expected zsh 5.9.3"
    );
    let root = env::temp_dir().join(format!("zeta-services-diff-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut index = 0;
    check(true, |source| {
        index += 1;
        let dir = root.join(index.to_string());
        fs::create_dir(&dir).unwrap();
        fixtures(&dir);
        let result = Command::new(&oracle)
            .args(["-fc", source])
            .current_dir(&dir)
            .env("HOME", &dir)
            .env("ZDOTDIR", &dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        fs::remove_dir_all(&dir).unwrap();
        (
            result.status.code().unwrap_or(-1),
            String::from_utf8(result.stdout).unwrap(),
            String::from_utf8(result.stderr).unwrap(),
        )
    });
    fs::remove_dir(&root).unwrap();
}

#[rustfmt::skip]
const GROUPS: &[Group] = &[
    ("datetime", &[
        ("strftime", 1, "", "zsh:strftime:1: not enough arguments\n"),
        ("strftime -Q", 1, "", "zsh:strftime:1: bad option: -Q\n"),
        ("strftime -s", 1, "", "zsh:strftime:1: argument expected: -s\n"),
        ("strftime -s 1bad %F 0", 1, "", "zsh:strftime:1: not an identifier: 1bad\n"),
        ("strftime -n %F 0", 0, "1970-01-01", ""),
        ("strftime -nsstamp %F 0; print -r -- \"$stamp\"", 0, "1970-01-01\n", ""),
        ("strftime -s stamp '%F %T %z %Z' 0; print -r -- \"$stamp\"", 0, "1970-01-01 00:00:00 +0000 UTC\n", ""),
        ("strftime -- -literal 0", 0, "-literal\n", ""),
        ("strftime -- %s -1", 0, "-1\n", ""),
        ("strftime %F 0 0 extra", 1, "", "zsh:strftime:1: too many arguments\n"),
        ("strftime %F wrong", 1, "", "zsh:strftime:1: wrong: invalid decimal number\n"),
        ("strftime %F 1x", 1, "", "zsh:strftime:1: 1x: invalid decimal number\n"),
        ("strftime %F ''", 1, "", "zsh:strftime:1: : invalid decimal number\n"),
        ("strftime %. 0 wrong", 1, "", "zsh:strftime:1: wrong: invalid decimal number\n"),
        ("strftime %. 0 -1", 1, "", "zsh:strftime:1: -1: invalid nanosecond value\n"),
        ("strftime %. 0 1000000000", 1, "", "zsh:strftime:1: 1000000000: invalid nanosecond value\n"),
        ("strftime '%.|%1.|%2.|%3.|%6.|%9.' 0 123456789", 0, "123|1|12|123|123457|123456789\n", ""),
        ("strftime '%.|%1.|%2.' 0 999999999", 0, "999|9|99\n", ""),
        ("strftime '%f|%K|%L|%e|%k|%l' 0", 0, "1|0|12| 1| 0|12\n", ""),
        ("strftime '%f|%K|%L|%-d|%-m|%-H' 86399", 0, "1|23|11|1|1|23\n", ""),
        ("strftime '%A %a %B %b %h %j %w %u' 0", 0, "Thursday Thu January Jan Jan 001 4 4\n", ""),
        ("strftime '%U %W %V %G %g %C %y' 0", 0, "00 00 01 1970 70 19 70\n", ""),
        ("strftime '%D %x %T %X %r %R %p %P' 0", 0, "01/01/70 01/01/70 00:00:00 00:00:00 12:00:00 AM 00:00 AM am\n", ""),
        ("strftime '%c|%t|%n|%%' 0", 0, "Thu Jan  1 00:00:00 1970|\t|\n|%\n", ""),
        ("strftime 'before %J after %' 0", 0, "before %J after %\n", ""),
        ("strftime '%N' 0 1", 0, "000000001\n", ""),
        ("TZ=EST5; strftime '%F %T %Z %z %s' 0", 0, "1969-12-31 19:00:00 EST -0500 0\n", ""),
        ("TZ='UTC-5:30'; strftime '%F %T %Z %z' 0", 0, "1970-01-01 05:30:00 UTC +0530\n", ""),
        ("strftime -r %F", 1, "", "zsh:strftime:1: timestring expected\n"),
        ("strftime %G-%V-%g 1609459200; strftime %G-%V-%g 1735603200", 0, "2020-53-20\n2025-01-25\n", ""),
        ("strftime -r %D 01/02/70; strftime -r %D 01/02/68", 0, "86400\n3092688000\n", ""),
        ("strftime -r %F invalid", 1, "", "zsh:strftime:1: format not matched\n"),
        ("strftime -qr %F invalid", 1, "", ""),
        ("strftime -q %F bad", 1, "", "zsh:strftime:1: bad: invalid decimal number\n"),
        ("strftime -r %F 1970-01-01 extra", 0, "0\n", ""),
        ("strftime -r %F 1969-12-31", 0, "-86400\n", ""),
        ("strftime -rn '%F %T' '1970-01-01 00:01:00'", 0, "60\n", ""),
        ("strftime -rsstamp %F '2000-02-29'; print -r -- \"$stamp\"", 0, "951782400\n", ""),
        ("strftime -r %F 1970-01-01tail", 0, "0\n", "zsh:strftime:1: warning: input string not completely matched\n"),
        ("strftime -qr %F 1970-01-01tail", 0, "0\n", ""),
        ("strftime -r '%s' 123", 0, "123\n", ""),
        ("strftime -r '%D %R' '01/02/70 03:04'", 0, "97440\n", ""),
        ("strftime -r '%b %d %Y %I:%M %p' 'Jan 02 1970 01:02 PM'", 0, "133320\n", ""),
        ("TZ=EST5; strftime -r '%F %T' '1970-01-01 00:00:00'", 0, "18000\n", ""),
    ]),
    ("system", &[
        ("sysopen", 1, "", "zsh:sysopen:1: not enough arguments\n"),
        ("sysopen -a -o trunc -u fd input; syswrite -o $fd new; exec {fd}>&-; print -r -- $(<input)", 0, "new\n", ""),
        ("sysopen -r -o trunc -u fd input; exec {fd}>&-; print -r -- \"[$(<input)]\"", 0, "[]\n", ""),
        ("sysopen -u", 1, "", "zsh:sysopen:1: argument expected: -u\n"),
        ("sysopen -Q", 1, "", "zsh:sysopen:1: bad option: -Q\n"),
        ("sysopen input", 1, "", "zsh:sysopen:1: file descriptor not specified\n"),
        ("sysopen -u 10 input", 0, "", ""),
        ("sysopen -u 1x input", 1, "", "zsh:sysopen:1: not an identifier: 1x\n"),
        ("sysopen -u 00 input", 0, "", ""),
        ("sysopen -r -u fd input extra", 1, "", "zsh:sysopen:1: too many arguments\n"),
        ("sysopen -u fd absent", 2, "", "zsh:sysopen:1: can't open file absent: no such file or directory\n"),
        ("sysopen -wu fd absent", 2, "", "zsh:sysopen:1: can't open file absent: no such file or directory\n"),
        ("sysopen -u fd -o nonsense input", 1, "", "zsh:sysopen:1: unsupported option: nonsense\n"),
        ("sysopen -u fd -o create, input", 1, "", "zsh:sysopen:1: unsupported option: \n"),
        ("sysopen -u fd -m 89 input", 1, "", "zsh:sysopen:1: invalid mode 89\n"),
        ("sysopen -u fd -m 7 input", 1, "", "zsh:sysopen:1: invalid mode 7\n"),
        ("sysopen -u fd -m 0600 input", 0, "", ""),
        ("sysopen -r -u fd input; sysread -i \"$fd\"", 0, "", ""),
        ("sysopen -ru4 input; sysread -i4 -s1 x; print -r -- \"$x\"", 0, "a\n", ""),
        ("sysopen -u fd -- -input; sysread -i \"$fd\" x; print -r -- \"$x\"", 0, "abc\n", ""),
        ("sysopen -wu fd -o create output; syswrite -o \"$fd\" xyz; print -r -- \"$(<output)\"", 0, "xyz\n", ""),
        ("sysopen -wu fd -m600 -ocreat,cloexec output; syswrite -o \"$fd\" x; print -r -- \"$(<output)\"", 0, "x\n", ""),
        ("sysopen -wu fd -o O_CREAT,O_TRUNC output; syswrite -o \"$fd\" x; print -r -- \"$(<output)\"", 0, "x\n", ""),
        ("sysopen -wu fd -o excl input", 2, "", "zsh:sysopen:1: can't open file input: file exists\n"),
        ("sysopen -wu fd -o excl output", 0, "", ""),
        ("sysopen -wu fd -o truncate input; syswrite -o \"$fd\" x; print -r -- \"$(<input)\"", 0, "x\n", ""),
        ("sysopen -wu fd -o trunc input; syswrite -o \"$fd\" x; print -r -- \"$(<input)\"", 0, "x\n", ""),
        ("sysopen -au fd input; syswrite -o \"$fd\" x; print -r -- \"$(<input)\"", 0, "abcx\n", ""),
        ("sysopen -aru fd input; sysread -i \"$fd\" x; syswrite -o \"$fd\" y; print -r -- \"$x:$(<input)\"", 0, "abc:abcy\n", ""),
        ("sysopen -u fd -o nofollow input", 0, "", ""),
        ("sysopen -u fd -o nonblock input", 0, "", ""),
        ("sysopen -u fd -o noatime input", 0, "", ""),
        ("sysopen -u fd -o sync input", 0, "", ""),
        ("sysread -c", 1, "", "zsh:sysread:1: argument expected: -c\n"),
        ("sysread -i", 1, "", "zsh:sysread:1: argument expected: -i\n"),
        ("sysread -o", 1, "", "zsh:sysread:1: argument expected: -o\n"),
        ("sysread -s", 1, "", "zsh:sysread:1: argument expected: -s\n"),
        ("sysread -t", 1, "", "zsh:sysread:1: argument expected: -t\n"),
        ("sysread a b", 1, "", "zsh:sysread:1: too many arguments\n"),
        ("sysread invalid-name", 1, "", "zsh:sysread:1: not an identifier: invalid-name\n"),
        ("sysread -c invalid-name", 1, "", "zsh:sysread:1: not an identifier: invalid-name\n"),
        ("sysread -i nope", 1, "", "zsh:sysread:1: integer expected: nope\n"),
        ("sysread -i -1", 1, "", "zsh:sysread:1: integer expected: -1\n"),
        ("sysread -o nope", 1, "", "zsh:sysread:1: integer expected: nope\n"),
        ("sysread -s nope", 1, "", "zsh:sysread:1: integer expected: nope\n"),
        ("sysread -s -1", 1, "", "zsh:sysread:1: integer expected: -1\n"),
        ("sysread -i 9", 2, "", ""),
        ("sysread -c n -i 9; print -r -- \"$?:$n\"", 0, "2:-1\n", ""),
        ("REPLY=old; sysread -c n <empty; print -r -- \"$?:$n:$REPLY\"", 0, "5:0:\n", ""),
        ("sysread -s 0 -c n x <input; print -r -- \"$?:$n:$x\"", 0, "5:0:\n", ""),
        ("sysread -s 2 -c n x <input; print -r -- \"$?:$n:$x\"", 0, "0:2:ab\n", ""),
        ("sysread -s20 -cn x <input; print -r -- \"$?:$n:$x\"", 0, "0:3:abc\n", ""),
        ("sysread -t0 -c n x <input; print -r -- \"$?:$n:$x\"", 0, "0:3:abc\n", ""),
        ("sysread -t -1 -c n x <input; print -r -- \"$?:$n:$x\"", 0, "0:3:abc\n", ""),
        ("sysread -o1 <input", 0, "abc", ""),
        ("x=old; sysread -o1 -cn x <input; print -r -- \"$?:$n:$x\"", 0, "abc0:3:old\n", ""),
        ("x=old; sysread -o9 -cn x <input; print -r -- \"$?:$n:$x\"", 0, "3:3:abc\n", ""),
        ("x=old; sysread -o9 -cn x <empty; print -r -- \"$?:$n:$x\"", 0, "5:0:old\n", ""),
        ("syswrite", 1, "", "zsh:syswrite:1: not enough arguments\n"),
        ("syswrite -o", 1, "", "zsh:syswrite:1: argument expected: -o\n"),
        ("syswrite -c", 1, "", "zsh:syswrite:1: argument expected: -c\n"),
        ("syswrite x y", 1, "", "zsh:syswrite:1: too many arguments\n"),
        ("syswrite -o nope x", 1, "", "zsh:syswrite:1: integer expected: nope\n"),
        ("syswrite -o -1 x", 1, "", "zsh:syswrite:1: integer expected: -1\n"),
        ("syswrite -c 2bad x", 1, "", "zsh:syswrite:1: not an identifier: 2bad\n"),
        ("syswrite -o9 hello", 2, "", ""),
        ("syswrite -c n -o9 hello; print -r -- \"$?:$n\"", 0, "2:0\n", ""),
        ("syswrite -cn abc; print -r -- \":$?:$n\"", 0, "abc:0:3\n", ""),
        ("syswrite -c n ''; print -r -- \"$?:$n\"", 0, "0:0\n", ""),
        ("syswrite -- -foo", 0, "-foo", ""),
        ("syswrite -c n $'a\\0b'; print -r -- \":$n\"", 0, "a\0b:3\n", ""),
        ("sysseek", 1, "", "zsh:sysseek:1: not enough arguments\n"),
        ("sysseek 0 1", 1, "", "zsh:sysseek:1: too many arguments\n"),
        ("sysseek -u", 1, "", "zsh:sysseek:1: argument expected: -u\n"),
        ("sysseek -w", 1, "", "zsh:sysseek:1: argument expected: -w\n"),
        ("sysseek -u nope 0", 1, "", "zsh:sysseek:1: integer expected: nope\n"),
        ("sysseek -u9 0", 2, "", ""),
        ("sysseek -w nowhere 0", 1, "", "zsh:sysseek:1: unknown argument to -w: nowhere\n"),
        ("sysseek -1 <input", 2, "", ""),
        ("sysseek -w start '1+1' <input", 0, "", ""),
        ("{ sysseek 1; sysread -s1 x; print -r -- \"$x\"; } <input", 0, "b\n", ""),
        ("{ sysseek -w end -1; sysread -s1 x; print -r -- \"$x\"; } <input", 0, "c\n", ""),
        ("{ sysseek -wcurrent 2; sysread -s1 x; print -r -- \"$x\"; } <input", 0, "c\n", ""),
        ("{ sysseek -wcurrent 2; sysseek -wcurrent -1; sysread -s1 x; print -r -- \"$x\"; } <input", 0, "b\n", ""),
        ("syserror ENOENT", 0, "", "No such file or directory\n"),
        ("syserror 2", 0, "", "No such file or directory\n"),
        ("syserror 0", 0, "", "Success\n"),
        ("syserror NO_SUCH_ERROR", 2, "", ""),
        ("syserror -e", 1, "", "zsh:syserror:1: argument expected: -e\n"),
        ("syserror -p", 1, "", "zsh:syserror:1: argument expected: -p\n"),
        ("syserror -e bad-name 2", 1, "", "zsh:syserror:1: not an identifier: bad-name\n"),
        ("syserror -p 'error: ' ENOENT", 0, "", "error: No such file or directory\n"),
        ("syserror -e msg -p 'error: ' EINVAL; print -r -- \"$msg\"", 0, "error: Invalid argument\n", ""),
        ("syserror -emsg -pprefix: ENOENT; print -r -- \"$msg\"", 0, "prefix:No such file or directory\n", ""),
        ("syserror -- -1", 2, "", ""),
        ("syserror ''", 2, "", ""),
        ("syserror 1 2", 1, "", "zsh:syserror:1: too many arguments\n"),
        ("sysread -i 9; syserror", 0, "", "Bad file descriptor\n"),
        ("print -r -- \"$errnos[1] $errnos[2] $errnos[9]\"", 0, "EPERM ENOENT EBADF\n", ""),
        ("print -r -- \"${(ok)sysparams}\"", 0, "pid ppid procsubstpid\n", ""),
        ("[[ $sysparams[pid] == $$ && $sysparams[ppid] -gt 0 ]]; print -r -- \"$?:${sysparams[procsubstpid]-missing}\"", 0, "0:0\n", ""),
        ("zsystem", 1, "", "zsh:zsystem:1: not enough arguments\n"),
        ("zsystem nope", 1, "", "zsh:zsystem:1: unknown subcommand: nope\n"),
        ("zsystem supports", 255, "", "zsh:zsystem:1: supports: not enough arguments\n"),
        ("zsystem supports flock", 0, "", ""),
        ("zsystem supports supports", 0, "", ""),
        ("zsystem supports arbitrary", 1, "", ""),
        ("zsystem supports flock extra", 255, "", "zsh:zsystem:1: supports: too many arguments\n"),
        ("zsystem flock", 1, "", "zsh:zsystem:1: flock: not enough arguments\n"),
        ("zsystem flock input extra", 1, "", "zsh:zsystem:1: flock: too many arguments\n"),
        ("zsystem flock -f", 1, "", "zsh:zsystem:1: flock: option f requires a variable name\n"),
        ("zsystem flock -t", 1, "", "zsh:zsystem:1: flock: option t requires a numeric timeout\n"),
        ("zsystem flock -i", 1, "", "zsh:zsystem:1: flock: option i requires a numeric retry interval\n"),
        ("zsystem flock -Q input", 1, "", "zsh:zsystem:1: flock: unknown option: Q\n"),
        ("zsystem flock -f bad-name input", 1, "", "zsh:zsystem:1: flock: option f requires a variable name\n"),
        ("zsystem flock -t 1073741824 input", 1, "", "zsh:zsystem:1: flock: invalid timeout value: '1073741824'\n"),
        ("zsystem flock -i 0 input", 1, "", "zsh:zsystem:1: flock: invalid interval value: '0'\n"),
        ("zsystem flock -i -1 input", 1, "", "zsh:zsystem:1: flock: invalid interval value: '-1'\n"),
        ("zsystem flock absent", 1, "", "zsh:zsystem:1: failed to open absent for writing: no such file or directory\n"),
        ("zsystem flock -r absent", 1, "", "zsh:zsystem:1: failed to open absent for reading: no such file or directory\n"),
        ("zsystem flock -u 9", 1, "", "zsh:zsystem:1: flock: file descriptor 9 not in use for locking\n"),
        ("zsystem flock -t0 -ifraction -flockfd input", 1, "", "zsh:zsystem:1: flock: invalid interval value: 'fraction'\n"),
        ("zsystem flock -t 0 -i 0.001 -f fd input && zsystem flock -u \"$fd\"", 0, "", ""),
        ("zsystem flock -rt0 -ffd input && zsystem flock -u \"fd+0\"", 0, "", ""),
        ("zsystem flock -t0 -f fd -- -input && zsystem flock -u \"$fd\"", 0, "", ""),
        ("zsystem flock -t0 -f fd input && zsystem flock -u \"$fd\" && zsystem flock -u 9", 1, "", "zsh:zsystem:1: flock: file descriptor 9 not in use for locking\n"),
    ]),
    ("zselect", &[
        ("zselect -t0", 1, "", ""),
        ("zselect -t 1", 1, "", ""),
        ("zselect -t", 1, "", "zsh:zselect:1: argument expected after -t\n"),
        ("zselect -a", 1, "", "zsh:zselect:1: argument expected after -a\n"),
        ("zselect -A", 1, "", "zsh:zselect:1: argument expected after -A\n"),
        ("zselect -t nope", 1, "", "zsh:zselect:1: number expected after -t\n"),
        ("zselect -t 0junk", 1, "", "zsh:zselect:1: garbage after -t argument: junk\n"),
        ("zselect -t -1", 1, "", "zsh:zselect:1: number expected after -t\n"),
        ("zselect -a bad-name -t0", 1, "", "zsh:zselect:1: invalid array name: bad-name\n"),
        ("zselect -A bad-name -t0", 1, "", "zsh:zselect:1: invalid array name: bad-name\n"),
        ("zselect a -t0", 1, "", "zsh:zselect:1: expecting file descriptor: a\n"),
        ("zselect 1024 -t0", 1, "", "zsh:zselect:1: file descriptor out of range [0-1023]: 1024\n"),
        ("zselect 1junk -t0", 1, "", "zsh:zselect:1: garbage after file descriptor: junk\n"),
        ("zselect -Q -t0", 1, "", "zsh:zselect:1: expecting file descriptor: Q\n"),
        ("zselect -rQ -t0", 1, "", "zsh:zselect:1: expecting file descriptor: Q\n"),
        ("zselect -w 1; print -r -- \"$reply\"", 0, "-w 1\n", ""),
        ("zselect -a ready -w1 -t0; print -r -- \"$ready\"", 0, "-w 1\n", ""),
        ("zselect -aready -w 1 -t0; print -r -- \"$ready\"", 0, "-w 1\n", ""),
        ("zselect -A ready -w 1; print -r -- \"$ready[1]\"", 0, "w\n", ""),
        ("zselect -Aready -w 1 -t0; print -r -- \"$ready[1]\"", 0, "w\n", ""),
        ("zselect -r 0 -w 1 -e 2 -t0 <input; print -r -- \"$reply\"", 0, "-r 0 -w 1\n", ""),
        ("zselect -rw 1 -A ready -t0 >empty; print -r -- \"$?:$ready[1]\"", 0, "0:w\n", ""),
        ("reply=(old); zselect -e 1 -t0; print -r -- \"$?:$reply\"", 0, "1:old\n", ""),
        ("zselect -r 9 -t0", 1, "", "zsh:zselect:1: error on select: bad file descriptor\n"),
        ("zselect -r 0 -t0 <empty; print -r -- \"$reply\"", 0, "-r 0\n", ""),
    ]),
    ("zutil", &[
        ("zstyle", 0, "", ""),
        ("zstyle -L", 0, "", ""),
        ("zstyle -Q", 1, "", "zsh:zstyle:1: invalid option: -Q\n"),
        ("zstyle -a ctx style", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle -b ctx style", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle -s ctx style", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle -g", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle -m ctx style", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle -t ctx", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle -T ctx", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle -d", 0, "", ""),
        ("zstyle -e ctx style", 0, "", ""),
        ("zstyle x", 1, "", "zsh:zstyle:1: not enough arguments\n"),
        ("zstyle '[' s val", 1, "", "zsh:zstyle:1: invalid pattern: [\n"),
        ("zstyle '*' s generic; zstyle ':foo:*' s wildcard; zstyle ':foo:bar' s exact; zstyle -s ':foo:bar' s v; print -r -- \"$v\"", 0, "exact\n", ""),
        ("zstyle ':foo:bar' s exact; zstyle ':foo:*' s wildcard; zstyle '*' s generic; zstyle -s ':foo:bar' s v; print -r -- \"$v\"", 0, "exact\n", ""),
        ("zstyle ':foo:*' s first; zstyle ':*:bar' s second; zstyle -s ':foo:bar' s v; print -r -- \"$v\"", 0, "first\n", ""),
        ("zstyle ':*:bar' s first; zstyle ':foo:*' s second; zstyle -s ':foo:bar' s v; print -r -- \"$v\"", 0, "first\n", ""),
        ("zstyle - ctx style a b; zstyle -s ctx style v; print -r -- \"$v\"", 0, "a b\n", ""),
        ("zstyle -- ctx style a b; zstyle -s ctx style v :; print -r -- \"$v\"", 0, "a:b\n", ""),
        ("zstyle -e 'ctx' style 'reply=(dynamic value)'; zstyle -a ctx style v; print -r -- \"${(j:,:)v}\"", 0, "dynamic,value\n", ""),
        ("zstyle -e 'ctx' style 'reply=()'; zstyle -a ctx style v; print -r -- \"$?:$#v\"", 0, "0:0\n", ""),
        ("zstyle ctx s a b; zstyle -a ctx s v; print -r -- \"${(j:,:)v}\"", 0, "a,b\n", ""),
        ("zstyle ctx s yes; zstyle -b ctx s v; print -r -- \"$?:$v\"", 0, "0:yes\n", ""),
        ("zstyle ctx s no; zstyle -b ctx s v; print -r -- \"$?:$v\"", 0, "1:no\n", ""),
        ("zstyle -b ctx s v; print -r -- \"$?:$v\"", 0, "1:no\n", ""),
        ("zstyle ctx s true; zstyle -t ctx s", 0, "", ""),
        ("zstyle ctx s false; zstyle -t ctx s", 1, "", ""),
        ("zstyle ctx s true yes; zstyle -t ctx s", 0, "", ""),
        ("zstyle ctx s a b; zstyle -t ctx s b c", 0, "", ""),
        ("zstyle ctx s a b; zstyle -T ctx s b c", 0, "", ""),
        ("zstyle -t ctx s", 2, "", ""),
        ("zstyle -T ctx s", 0, "", ""),
        ("zstyle ctx s a b; zstyle -m ctx s 'b*'", 0, "", ""),
        ("zstyle ctx s a b; zstyle -m ctx s 'c*'", 1, "", ""),
        ("zstyle ctx s yes; zstyle -m ctx s '['", 1, "", ""),
        ("zstyle ctx s a; zstyle ctx t b; zstyle -g v ctx; print -r -- \"${(o)v}\"", 0, "s t\n", ""),
        ("zstyle ctx s a b; zstyle -g v ctx s; print -r -- \"${(j:,:)v}\"", 0, "a,b\n", ""),
        ("zstyle ctx s a; zstyle 'ctx:*' s b; zstyle -g v; print -r -- \"$v\"", 0, "ctx:* ctx\n", ""),
        ("zstyle 'ctx:*' s 'a b'; zstyle -L", 0, "zstyle 'ctx:*' s 'a b'\n", ""),
        ("zstyle 'ctx:*' s 'a b'; zstyle -L 'ctx:*' s", 0, "zstyle 'ctx:*' s 'a b'\n", ""),
        ("zstyle -e 'ctx' s 'reply=(a b)'; zstyle -L", 0, "zstyle -e ctx s 'reply=(a b)'\n", ""),
        ("zstyle ctx s a; zstyle ctx t b; zstyle -d ctx s; zstyle -t ctx t b", 0, "", ""),
        ("zstyle ctx s a; zstyle -d ctx s; zstyle -t ctx s a", 2, "", ""),
        ("zstyle ctx s a; zstyle -d ctx; zstyle -t ctx s a", 2, "", ""),
        ("zstyle ctx s a; zstyle -d; zstyle -t ctx s a", 2, "", ""),
        ("zformat", 1, "", "zsh:zformat:1: not enough arguments\n"),
        ("zformat -f", 1, "", "zsh:zformat:1: not enough arguments\n"),
        ("zformat -a", 1, "", "zsh:zformat:1: not enough arguments\n"),
        ("zformat -x v fmt", 1, "", "zsh:zformat:1: invalid option: -x\n"),
        ("zformat v fmt", 1, "", "zsh:zformat:1: not enough arguments\n"),
        ("zformat -af v fmt", 1, "", "zsh:zformat:1: invalid argument: -af\n"),
        ("zformat -qQf v fmt", 1, "", "zsh:zformat:1: invalid argument: -qQf\n"),
        ("zformat -qa v fmt", 1, "", "zsh:zformat:1: invalid argument: -qa\n"),
        ("zformat -f v '%a' invalid", 1, "", "zsh:zformat:1: invalid argument: invalid\n"),
        ("zformat -f v '%(' a:abc", 0, "", ""),
        ("zformat -f v '%a|%b|%%' a:abc; print -r -- \"$v\"", 0, "abc|%b|%\n", ""),
        ("zformat -f v '%6a|%-6a|%.2a' a:abc; print -r -- \"$v\"", 0, "abc   |   abc|ab\n", ""),
        ("zformat -f v '%(a.yes.no)' a:1; print -r -- \"$v\"", 0, "no\n", ""),
        ("zformat -F v '%(3a.yes.no)' a:abc; print -r -- \"$v\"", 0, "no\n", ""),
        ("zformat -a v ' = ' a:one long:two plain; print -rl -- \"$v[@]\"", 0, "a    = one\nlong = two\nplain\n", ""),
        ("zformat -a v ' = ' 'a\\:b:one' z:two; print -rl -- \"$v[@]\"", 0, "a:b = one\nz   = two\n", ""),
        ("zformat -qf v '%a literal' 'a:x y'; print -r -- \"$v\"", 0, "\n", "zsh:zformat:1: invalid argument: -qf\n"),
        ("zformat -Qf v '%a literal' 'a:x y'; print -r -- \"$v\"", 0, "\n", "zsh:zformat:1: invalid argument: -Qf\n"),
        ("zformat -f -q v '%a literal' 'a:x y'; print -r -- \"$v\"", 0, "\n", "zsh:zformat:1: invalid argument: %a literal\n"),
        ("zparseopts", 1, "", "zsh:zparseopts:1: not enough arguments\n"),
        ("zparseopts -D", 1, "", "zsh:zparseopts:1: missing option descriptions\n"),
        ("zparseopts -a", 1, "", "zsh:zparseopts:1: missing array name\n"),
        ("zparseopts -A", 1, "", "zsh:zparseopts:1: missing array name\n"),
        ("zparseopts -a arr =", 0, "", ""),
        ("zparseopts a", 1, "", "zsh:zparseopts:1: no default array defined: a\n"),
        ("zparseopts -a arr a a", 1, "", "zsh:zparseopts:1: option defined more than once: a\n"),
        ("set -- -x; zparseopts -F -a v a", 1, "", "zsh:zparseopts:1: bad option: -x\n"),
        ("set -- -b; zparseopts -a v a", 0, "", ""),
        ("set -- -a x; zparseopts -a v a; print -r -- \"$?:$v:$*\"", 0, "0:-a:-a x\n", ""),
        ("set -- -a x; zparseopts -av a; print -r -- \"$?:$v:$*\"", 0, "0:-a:-a x\n", ""),
        ("set -- -a -b x; zparseopts -Da v a b; print -r -- \"$?:$v:$*\"", 0, "1::-a -b x\n", "zsh:zparseopts:1: no default array defined: -Da\n"),
        ("set -- x -a y; zparseopts -Ea v a; print -r -- \"$?:$v:$*\"", 0, "1::x -a y\n", "zsh:zparseopts:1: no default array defined: -Ea\n"),
        ("set -- x -a y; zparseopts -DEa v a; print -r -- \"$?:$v:$*\"", 0, "1::x -a y\n", "zsh:zparseopts:1: no default array defined: -DEa\n"),
        ("set -- -x -a; zparseopts -Ea v a; print -r -- \"$?:$v:$*\"", 0, "1::-x -a\n", "zsh:zparseopts:1: no default array defined: -Ea\n"),
        ("set -- -x -a; zparseopts -EFDa v a; print -r -- \"$?:$v:$*\"", 0, "1::-x -a\n", "zsh:zparseopts:1: no default array defined: -EFDa\n"),
        ("set -- -a -a; zparseopts -a v a+; print -r -- \"$?:$v\"", 0, "0:-a -a\n", ""),
        ("set -- -a -a; zparseopts -a v a; print -r -- \"$?:$v\"", 0, "0:-a\n", ""),
        ("set -- -a value; zparseopts -a v a:; print -r -- \"$?:$v\"", 0, "0:-a value\n", ""),
        ("set -- -avalue; zparseopts -a v a:; print -r -- \"$?:$v\"", 0, "0:-a value\n", ""),
        ("set -- -avalue; zparseopts -a v a:-; print -r -- \"$?:$v\"", 0, "0:-avalue\n", ""),
        ("set -- -a; zparseopts -a v a:", 1, "", "zsh:zparseopts:1: missing argument for option: -a\n"),
        ("set -- -a tail; zparseopts -a v a::; print -r -- \"$?:$v\"", 0, "0:-atail\n", ""),
        ("set -- -atail; zparseopts -a v a::; print -r -- \"$?:$v\"", 0, "0:-atail\n", ""),
        ("set -- --apple=foo; zparseopts -A db -- -apple:; print -r -- \"$?:$db[--apple]\"", 0, "0:=foo\n", ""),
        ("set -- --apple foo; zparseopts -Adb -- -apple:; print -r -- \"$?:$db[--apple]\"", 0, "0:foo\n", ""),
        ("set -- -a foo -b; zparseopts -A db a: b; print -r -- \"$?:$db[-a]:$db[-b]\"", 0, "0:foo:\n", ""),
        ("set -- -a foo -b; zparseopts -a v -A db a: b; print -r -- \"$?:$v:$db[-a]\"", 0, "0:-a foo -b:foo\n", ""),
        ("v=(old); set -- -b; zparseopts -Ka v a; print -r -- \"$?:$v\"", 0, "1:old\n", "zsh:zparseopts:1: no default array defined: -Ka\n"),
        ("v=(old); set -- -a; zparseopts -Ka v a; print -r -- \"$?:$v\"", 0, "1:old\n", "zsh:zparseopts:1: no default array defined: -Ka\n"),
        ("typeset -A db=(old keep); set -- -a; zparseopts -KA db a; print -r -- \"$?:$db[old]:${+db[-a]}\"", 0, "1:keep:0\n", "zsh:zparseopts:1: no default array defined: -KA\n"),
        ("set -- -b; zparseopts -Ma v a b=a; print -r -- \"$?:$v\"", 0, "1:\n", "zsh:zparseopts:1: no default array defined: -Ma\n"),
        ("set -- -a; zparseopts -Ma v a=b b=a", 1, "", "zsh:zparseopts:1: no default array defined: -Ma\n"),
        ("set -- -a -- -b; zparseopts -DEa v a b; print -r -- \"$?:$v:$*\"", 0, "1::-a -- -b\n", "zsh:zparseopts:1: no default array defined: -DEa\n"),
        ("set -- -ab value tail; zparseopts -Da v a b:; print -r -- \"$?:$v:$*\"", 0, "1::-ab value tail\n", "zsh:zparseopts:1: no default array defined: -Da\n"),
        ("set -- -a; zparseopts a=v; print -r -- \"$?:$v\"", 0, "0:-a\n", ""),
        ("set -- -a -b x; zparseopts -D -a v a b; print -r -- \"$?:$v:$*\"", 0, "0:-a -b:x\n", ""),
        ("set -- x -a y; zparseopts -E -a v a; print -r -- \"$?:$v:$*\"", 0, "0:-a:x -a y\n", ""),
        ("set -- x -a y; zparseopts -D -E -a v a; print -r -- \"$?:$v:$*\"", 0, "0:-a:x y\n", ""),
        ("set -- -x -a; zparseopts -E -F -D -a v a; print -r -- \"$?:$v:$*\"", 0, "1::-x -a\n", "zsh:zparseopts:1: bad option: -x\n"),
        ("v=(old); set -- -b; zparseopts -K -a v a; print -r -- \"$?:$v\"", 0, "0:old\n", ""),
        ("v=(old); set -- -a; zparseopts -K -a v a; print -r -- \"$?:$v\"", 0, "0:-a\n", ""),
        ("typeset -A db=(old keep); set -- -a; zparseopts -K -A db a; print -r -- \"$?:$db[old]:${+db[-a]}\"", 0, "0:keep:1\n", ""),
        ("set -- -b; zparseopts -M -a v a b=a; print -r -- \"$?:$v\"", 0, "0:-b\n", ""),
        ("set -- -a; zparseopts -M -a v a=b b=a", 1, "", "zsh:zparseopts:1: cyclic option mapping: b=a\n"),
        ("set -- -a -- -b; zparseopts -D -E -a v a b; print -r -- \"$?:$v:$*\"", 0, "0:-a:-- -b\n", ""),
        ("set -- -ab value tail; zparseopts -D -a v a b:; print -r -- \"$?:$v:$*\"", 0, "0:-a -b value:tail\n", ""),
    ]),
    ("terminfo", &[
        ("echoti", 1, "", "zsh:echoti:1: not enough arguments\n"),
        ("echoti colors", 0, "256\n", ""),
        ("echoti cols", 0, "80\n", ""),
        ("echoti lines", 0, "24\n", ""),
        ("echoti am", 0, "yes\n", ""),
        ("echoti xenl", 0, "yes\n", ""),
        ("echoti clear", 0, "\x1b[H\x1b[2J", ""),
        ("echoti cup 2 3", 0, "\x1b[3;4H", ""),
        ("echoti cup", 0, "\x1b[%i%p1%d;%p2%dH", ""),
        ("echoti cup 2", 0, "\x1b[3;1H", ""),
        ("echoti cup nope 3", 0, "\x1b[1;4H", ""),
        ("echoti cup 1 2 3 4 5 6 7 8 9 10", 1, "", "zsh:echoti:1: too many arguments\n"),
        ("echoti colors 1 2 3 4 5 6 7 8 9 10", 0, "256\n", ""),
        ("echoti setaf 9", 0, "\x1b[91m", ""),
        ("echoti nonexistent", 1, "", "zsh:echoti:1: no such terminfo capability: nonexistent\n"),
        ("echoti -Q", 1, "", "zsh:echoti:1: no such terminfo capability: -Q\n"),
        ("print -r -- \"$terminfo[colors]:$terminfo[cols]:${+terminfo[nonexistent]}\"", 0, "256:80:0\n", ""),
        ("TERM=vt100; echoti colors", 1, "", "zsh:echoti:1: no such terminfo capability: colors\n"),
        ("TERM=vt100; echoti cols", 0, "80\n", ""),
        ("TERM=vt100; echoti am", 0, "yes\n", ""),
        ("TERM=vt100; echoti xenl", 0, "yes\n", ""),
        ("TERM=vt100; echoti clear", 0, "\x1b[H\x1b[J", ""),
        ("TERM=vt100; echoti cup 2 3", 0, "\x1b[3;4H", ""),
        ("TERM=vt100; echoti setaf 9", 1, "", "zsh:echoti:1: no such terminfo capability: setaf\n"),
        ("TERM=zeta-missing-terminal; echoti colors", 1, "", ""),
        ("TERM=zeta-missing-terminal; echoti cup 2 3", 1, "", ""),
        ("TERM=zeta-missing-terminal; print -r -- \"${+terminfo[cols]}\"", 0, "0\n", ""),
    ]),
    ("termcap", &[
        ("echotc", 1, "", "zsh:echotc:1: not enough arguments\n"),
        ("echotc Co", 0, "256\n", ""),
        ("echotc co", 0, "80\n", ""),
        ("echotc li", 0, "24\n", ""),
        ("echotc am", 0, "yes\n", ""),
        ("echotc xn", 0, "yes\n", ""),
        ("echotc cl", 0, "\x1b[H\x1b[2J", ""),
        ("echotc cm 2 3", 0, "\x1b[3;4H", ""),
        ("echotc cm", 1, "", "zsh:echotc:1: not enough arguments\n"),
        ("echotc cm 2", 1, "", "zsh:echotc:1: not enough arguments\n"),
        ("echotc cm 2 3 4", 1, "", "zsh:echotc:1: too many arguments\n"),
        ("echotc cm nope 3", 0, "\x1b[1;4H", ""),
        ("echotc AF 9", 1, "", "zsh:echotc:1: not enough arguments\n"),
        ("echotc Co extra", 0, "256\n", ""),
        ("echotc zz", 1, "", "zsh:echotc:1: no such capability: zz\n"),
        ("echotc -s co", 1, "", "zsh:echotc:1: no such capability: -s\n"),
        ("echotc -v co", 1, "", "zsh:echotc:1: no such capability: -v\n"),
        ("echotc -- co", 0, "80\n", ""),
        ("TERM=vt100; echotc Co", 1, "", "zsh:echotc:1: no such capability: Co\n"),
        ("TERM=vt100; echotc co", 0, "80\n", ""),
        ("TERM=vt100; echotc am", 0, "yes\n", ""),
        ("TERM=vt100; echotc xn", 0, "yes\n", ""),
        ("TERM=vt100; echotc cl", 0, "\x1b[H\x1b[J", ""),
        ("TERM=vt100; echotc cm 2 3", 0, "\x1b[3;4H", ""),
        ("TERM=vt100; echotc AF 9", 1, "", "zsh:echotc:1: no such capability: AF\n"),
        ("TERM=zeta-missing-terminal; echotc co", 1, "", ""),
        ("TERM=zeta-missing-terminal; echotc cm 2 3", 1, "", ""),
        ("TERM=zeta-missing-terminal; print -r -- \"${+termcap[co]}\"", 0, "0\n", ""),
    ]),
];

// zsh's development version extends or changes these zutil interfaces. Its
// tests and existing callers exercise clustered zparseopts flags and zformat quoting flags.
#[rustfmt::skip]
const FORK: &[Case] = &[
    ("zformat v fmt", 1, "", "zsh:zformat:1: one of -afF expected\n"),
    ("zformat -af v fmt", 1, "", "zsh:zformat:1: only one of -afF allowed\n"),
    ("zformat -qQf v fmt", 1, "", "zsh:zformat:1: only one of -qQ allowed\n"),
    ("zformat -qa v fmt", 1, "", "zsh:zformat:1: -qQ not allowed with -a\n"),
    ("zformat -f v '%a' invalid", 1, "", "zsh:zformat:1: invalid spec: invalid\n"),
    ("zformat -qf v '%a literal' 'a:x y'; print -r -- \"$v\"", 0, "x y literal\n", ""),
    ("zformat -Qf v '%a literal' 'a:x y'; print -r -- \"$v\"", 0, "x y literal\n", ""),
    ("zformat -f -q v '%a literal' 'a:x y'; print -r -- \"$v\"", 0, "x y literal\n", ""),
    ("zparseopts", 1, "", "zsh:zparseopts:1: missing option descriptions\n"),
    ("zparseopts -a", 1, "", "zsh:zparseopts:1: argument expected: -a\n"),
    ("zparseopts -A", 1, "", "zsh:zparseopts:1: argument expected: -A\n"),
    ("set -- -x; zparseopts -F -a v a", 1, "", "zsh: bad option: -x\n"),
    ("set -- -a -b x; zparseopts -Da v a b; print -r -- \"$?:$v:$*\"", 0, "0:-a -b:x\n", ""),
    ("set -- x -a y; zparseopts -Ea v a; print -r -- \"$?:$v:$*\"", 0, "0:-a:x -a y\n", ""),
    ("set -- x -a y; zparseopts -DEa v a; print -r -- \"$?:$v:$*\"", 0, "0:-a:x y\n", ""),
    ("set -- -x -a; zparseopts -Ea v a; print -r -- \"$?:$v:$*\"", 0, "0:-a:-x -a\n", ""),
    ("set -- -x -a; zparseopts -EFDa v a; print -r -- \"$?:$v:$*\"", 0, "1::-x -a\n", "zsh: bad option: -x\n"),
    ("set -- -a; zparseopts -a v a:", 1, "", "zsh: missing argument for option: -a\n"),
    ("v=(old); set -- -b; zparseopts -Ka v a; print -r -- \"$?:$v\"", 0, "0:old\n", ""),
    ("v=(old); set -- -a; zparseopts -Ka v a; print -r -- \"$?:$v\"", 0, "0:-a\n", ""),
    ("typeset -A db=(old keep); set -- -a; zparseopts -KA db a; print -r -- \"$?:$db[old]:${+db[-a]}\"", 0, "0:keep:1\n", ""),
    ("set -- -b; zparseopts -Ma v a b=a; print -r -- \"$?:$v\"", 0, "0:-b\n", ""),
    ("set -- -a; zparseopts -Ma v a=b b=a", 1, "", "zsh:zparseopts:1: cyclic option mapping: b=a\n"),
    ("set -- -a -- -b; zparseopts -DEa v a b; print -r -- \"$?:$v:$*\"", 0, "0:-a:-- -b\n", ""),
    ("set -- -ab value tail; zparseopts -Da v a b:; print -r -- \"$?:$v:$*\"", 0, "0:-a -b value:tail\n", ""),
    ("set -- -x -a; zparseopts -E -F -D -a v a; print -r -- \"$?:$v:$*\"", 0, "1::-x -a\n", "zsh: bad option: -x\n"),
];
