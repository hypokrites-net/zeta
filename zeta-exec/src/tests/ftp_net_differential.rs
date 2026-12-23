// Each row follows "zmodload zsh/zftp; " in the 5.9.999 fork.
// Compare the two output streams independently, including diagnostic prefixes.
#[test]
fn builtin_transcripts() {
    #[rustfmt::skip]
    let cases = [
        ("zftp", 1, "", "zsh:zftp:1: not enough arguments\n"),
        ("zftp -x", 1, "", "zsh:zftp:1: no such subcommand: -x\n"),
        ("zftp -", 1, "", "zsh:zftp:1: no such subcommand: -\n"),
        ("zftp --", 1, "", "zsh:zftp:1: not enough arguments\n"),
        ("zftp -- test", 1, "", ""),
        ("zftp -v params", 1, "", "zsh:zftp:1: no such subcommand: -v\n"),
        ("zftp invalid", 1, "", "zsh:zftp:1: no such subcommand: invalid\n"),
        ("zftp TEST", 1, "", "zsh:zftp:1: no such subcommand: TEST\n"),
        ("zftp o", 1, "", "zsh:zftp:1: no such subcommand: o\n"),
        ("zftp open", 1, "", "zsh:zftp open:1: no host specified\n"),
        ("zftp open a b c d e", 1, "", "zsh:zftp:1: wrong no. of arguments for open\n"),
        ("zftp close", 1, "", "zsh:zftp close:1: not connected.\n"),
        ("zftp close a", 1, "", "zsh:zftp:1: wrong no. of arguments for close\n"),
        ("zftp test", 1, "", ""),
        ("zftp test a", 1, "", "zsh:zftp:1: wrong no. of arguments for test\n"),
        ("zftp user", 1, "", "zsh:zftp user:1: not connected.\n"),
        ("zftp user a b c d", 1, "", "zsh:zftp:1: wrong no. of arguments for user\n"),
        ("zftp login x", 1, "", "zsh:zftp login:1: not connected.\n"),
        ("zftp cd", 1, "", "zsh:zftp:1: wrong no. of arguments for cd\n"),
        ("zftp cd foo", 1, "", "zsh:zftp cd:1: not connected.\n"),
        ("zftp cd a b", 1, "", "zsh:zftp:1: wrong no. of arguments for cd\n"),
        ("zftp cdup", 1, "", "zsh:zftp cdup:1: not connected.\n"),
        ("zftp cdup x", 1, "", "zsh:zftp:1: wrong no. of arguments for cdup\n"),
        ("zftp pwd", 1, "", "zsh:zftp:1: no such subcommand: pwd\n"),
        ("zftp type", 1, "", "zsh:zftp type:1: not connected.\n"),
        ("zftp type A", 1, "", "zsh:zftp type:1: not connected.\n"),
        ("zftp type bad", 1, "", "zsh:zftp type:1: not connected.\n"),
        ("zftp type a b", 1, "", "zsh:zftp:1: wrong no. of arguments for type\n"),
        ("zftp mode", 1, "", "zsh:zftp mode:1: not connected.\n"),
        ("zftp mode Q", 1, "", "zsh:zftp mode:1: not connected.\n"),
        ("zftp mode S B", 1, "", "zsh:zftp:1: wrong no. of arguments for mode\n"),
        ("zftp ascii", 1, "", "zsh:zftp ascii:1: not connected.\n"),
        ("zftp ascii a", 1, "", "zsh:zftp:1: wrong no. of arguments for ascii\n"),
        ("zftp binary", 1, "", "zsh:zftp binary:1: not connected.\n"),
        ("zftp binary a", 1, "", "zsh:zftp:1: wrong no. of arguments for binary\n"),
        ("zftp dir", 1, "", "zsh:zftp dir:1: not connected.\n"),
        ("zftp ls a b", 1, "", "zsh:zftp ls:1: not connected.\n"),
        ("zftp get", 1, "", "zsh:zftp:1: wrong no. of arguments for get\n"),
        ("zftp get a", 1, "", "zsh:zftp get:1: not connected.\n"),
        ("zftp getat a", 1, "", "zsh:zftp:1: wrong no. of arguments for getat\n"),
        ("zftp getat a b", 1, "", "zsh:zftp getat:1: not connected.\n"),
        ("zftp getat a b c", 1, "", "zsh:zftp:1: wrong no. of arguments for getat\n"),
        ("zftp put", 1, "", "zsh:zftp:1: wrong no. of arguments for put\n"),
        ("zftp put a", 1, "", "zsh:zftp put:1: not connected.\n"),
        ("zftp putat", 1, "", "zsh:zftp:1: wrong no. of arguments for putat\n"),
        ("zftp append", 1, "", "zsh:zftp:1: wrong no. of arguments for append\n"),
        ("zftp appendat a 0", 1, "", "zsh:zftp appendat:1: not connected.\n"),
        ("zftp delete", 1, "", "zsh:zftp:1: wrong no. of arguments for delete\n"),
        ("zftp delete a b", 1, "", "zsh:zftp delete:1: not connected.\n"),
        ("zftp mkdir", 1, "", "zsh:zftp:1: wrong no. of arguments for mkdir\n"),
        ("zftp mkdir x y", 1, "", "zsh:zftp:1: wrong no. of arguments for mkdir\n"),
        ("zftp rmdir", 1, "", "zsh:zftp:1: wrong no. of arguments for rmdir\n"),
        ("zftp rmdir a b", 1, "", "zsh:zftp:1: wrong no. of arguments for rmdir\n"),
        ("zftp rename", 1, "", "zsh:zftp:1: wrong no. of arguments for rename\n"),
        ("zftp rename a", 1, "", "zsh:zftp:1: wrong no. of arguments for rename\n"),
        ("zftp rename a b", 1, "", "zsh:zftp rename:1: not connected.\n"),
        ("zftp rename a b c", 1, "", "zsh:zftp:1: wrong no. of arguments for rename\n"),
        ("zftp remote", 1, "", "zsh:zftp:1: wrong no. of arguments for remote\n"),
        ("zftp remote a", 1, "", "zsh:zftp remote:1: not connected.\n"),
        ("zftp quote", 1, "", "zsh:zftp:1: wrong no. of arguments for quote\n"),
        ("zftp quote NOOP", 1, "", "zsh:zftp quote:1: not connected.\n"),
        ("zftp site", 1, "", "zsh:zftp:1: wrong no. of arguments for site\n"),
        ("zftp site a b", 1, "", "zsh:zftp site:1: not connected.\n"),
        ("zftp local missing-zeta-file", 1, "", ""),
        ("zftp local none1 none2", 1, "", ""),
        ("zftp params", 1, "", ""),
        ("zftp params -", 0, "", ""),
        ("zftp params a b c d e", 1, "", "zsh:zftp:1: wrong no. of arguments for params\n"),
        ("zftp params a; zftp params", 0, "a\n", ""),
        ("zftp params a b c d; zftp params", 0, "a\nb\n*\nd\n", ""),
        ("zftp params x y '' ''; zftp params", 0, "x\ny\n\n\n", ""),
        ("zftp params - extra; zftp params", 1, "", ""),
        ("zftp params x; zftp params -; zftp params", 1, "", ""),
        ("zftp params a; zftp params b; zftp params", 0, "b\n", ""),
        ("zftp session", 0, "default\n", ""),
        ("zftp session x y", 1, "", "zsh:zftp:1: wrong no. of arguments for session\n"),
        ("zftp session a; zftp session b; zftp session a; zftp session; print $ZFTP_SESSION", 0, "default\na\nb\na\n", ""),
        ("zftp session ''; zftp session", 0, "default\n\n", ""),
        ("zftp session a; zftp params a; zftp session default; zftp params", 1, "", ""),
        ("zftp rmsession", 0, "", ""),
        ("zftp rmsession x", 1, "", ""),
        ("zftp rmsession x y", 1, "", "zsh:zftp:1: wrong no. of arguments for rmsession\n"),
        ("zftp rmsession default; zftp session; print $ZFTP_SESSION", 0, "default\ndefault\n", ""),
        ("zftp session a; zftp session b; zftp rmsession; print $ZFTP_SESSION; zftp session", 0, "default\ndefault\na\n", ""),
        ("zftp session a; zftp rmsession default; print $ZFTP_SESSION; zftp session", 0, "a\na\n", ""),
        ("print $ZFTP_SESSION $ZFTP_VERBOSE $ZFTP_PREFS $ZFTP_TMOUT", 0, "default 450 PS 60\n", ""),
        ("print ${+ZFTP_CODE} ${+ZFTP_REPLY} ${+ZFTP_HOST} ${+ZFTP_SESSION} ${+ZFTP_PORT}", 0, "0 0 0 1 0\n", ""),
        ("print ${(t)ZFTP_SESSION} ${(t)ZFTP_CODE} ${(t)ZFTP_TMOUT} ${(t)ZFTP_VERBOSE}", 0, "scalar-readonly integer scalar\n", ""),
        ("ZFTP_PREFS=X; zftp test", 1, "", "zsh:zftp:1: preference X not recognized\n"),
        ("ZFTP_PREFS=''; zftp session", 0, "default\n", ""),
        ("ZFTP_TMOUT=bad; zftp session", 0, "default\n", ""),
        ("ZFTP_VERBOSE=9; zftp cd x", 1, "", "zsh:zftp cd:1: not connected.\n"),
        ("ZFTP_VERBOSE=''; zftp cd x", 1, "", "zsh:zftp cd:1: not connected.\n"),
        ("REPLY=before; zftp test; print $? $REPLY", 0, "1 before\n", ""),
        ("ztcp", 0, "", ""),
        ("ztcp -", 0, "", ""),
        ("ztcp --", 0, "", ""),
        ("ztcp -v", 0, "", ""),
        ("ztcp -L", 0, "", ""),
        ("ztcp -vL", 0, "", ""),
        ("ztcp -c", 0, "", ""),
        ("ztcp -cv", 0, "", ""),
        ("ztcp -c 10", 1, "", "zsh:ztcp:1: fd 10 not found in tcp table\n"),
        ("ztcp -cf 0", 1, "", "zsh:ztcp:1: 0 is an invalid argument to -c\n"),
        ("ztcp -c x", 1, "", "zsh:ztcp:1: x is an invalid argument to -c\n"),
        ("ztcp -c 3 4", 1, "", "zsh:ztcp:1: fd 3 not found in tcp table\n"),
        ("ztcp -a", 1, "", "zsh:ztcp:1: -a requires an argument\n"),
        ("ztcp -at", 1, "", "zsh:ztcp:1: -a requires an argument\n"),
        ("ztcp -a 42", 1, "", "zsh:ztcp:1: fd 42 is not registered as a tcp connection\n"),
        ("ztcp -a x", 1, "", "zsh:ztcp:1: invalid numerical argument\n"),
        ("ztcp -a 3 4", 1, "", "zsh:ztcp:1: fd 3 is not registered as a tcp connection\n"),
        ("ztcp -l", 1, "", "zsh:ztcp:1: -l requires an argument\n"),
        ("ztcp -l a b", 1, "", "zsh:ztcp:1: bad service name or port number\n"),
        ("ztcp -al", 1, "", "zsh:ztcp:1: -l requires an argument\n"),
        ("ztcp -ac", 0, "", ""),
        ("ztcp -lc", 0, "", ""),
        ("ztcp -alc", 0, "", ""),
        ("ztcp -t", 0, "", ""),
        ("ztcp -tc", 0, "", ""),
        ("ztcp -f", 0, "", ""),
        ("ztcp -z", 1, "", "zsh:ztcp:1: bad option: -z\n"),
        ("ztcp -vz", 1, "", "zsh:ztcp:1: bad option: -z\n"),
        ("ztcp -d", 1, "", "zsh:ztcp:1: argument expected: -d\n"),
        ("ztcp -d3", 0, "", ""),
        ("ztcp -d x", 1, "", "zsh:ztcp:1: x is an invalid argument to -d\n"),
        ("ztcp -d -1", 0, "", ""),
        ("ztcp -d 0", 1, "", "zsh:ztcp:1: 0 is an invalid argument to -d\n"),
        ("ztcp -d 4 -c 4", 1, "", "zsh:ztcp:1: fd 4 not found in tcp table\n"),
        ("ztcp a b c", 1, "", "zsh:ztcp:1: too many arguments\n"),
        ("REPLY=before; ztcp -L; print $? $REPLY", 0, "0 before\n", ""),
        ("zftp quit", 1, "", "zsh:zftp quit:1: not connected.\n"),
        ("zftp quit x", 1, "", "zsh:zftp:1: wrong no. of arguments for quit\n"),
        ("zftp -- session", 0, "default\n", ""),
        ("zftp open host:zznoservice", 1, "", "zsh:zftp open:1: Can't find port for service `zznoservice'\n"),
        ("zftp params '\\?hi' '\\name' abc; zftp params", 0, "?hi\nname\n***\n", ""),
        ("zftp params a b hello; zftp params", 0, "a\nb\n*****\n", ""),
        ("zftp params '-' a", 0, "", ""),
        ("zftp params x y '??' <<<abc; zftp params", 0, "x\ny\n***\n", ""),
        ("zftp params '?' <<<abc; zftp params", 0, "abc\n", ""),
        ("zftp params h u '?Prompt' <<<abc; zftp params", 0, "h\nu\n***\n", ""),
        ("ZFTP_PREFS=sPdxZ; zftp session", 0, "default\n", "zsh:zftp:1: preference x not recognized\nzsh:zftp:1: preference Z not recognized\n"),
        ("ZFTP_PREFS=q; zftp close", 1, "", "zsh:zftp close:1: not connected.\n"),
        ("ZFTP_PREFS=q; zftp local missing", 1, "", "zsh:zftp:1: preference q not recognized\n"),
        ("ZFTP_TMOUT=1+2; print $ZFTP_TMOUT ${(t)ZFTP_TMOUT}", 0, "3 integer\n", ""),
        ("print ${+ZFTP_USER} ${+ZFTP_TYPE} ${+ZFTP_MODE} ${+ZFTP_FILE} ${+ZFTP_SIZE}", 0, "0 0 0 0 0\n", ""),
        ("print ${(t)ZFTP_PREFS} ${(t)ZFTP_HOST} ${(t)ZFTP_PORT}", 0, "scalar\n", ""),
        ("ZFTP_CODE=hi; print $ZFTP_CODE", 0, "hi\n", ""),
        ("ZFTP_HOST=hi; print $ZFTP_HOST", 0, "hi\n", ""),
        ("ZFTP_SESSION=x", 1, "", "zsh:1: read-only variable: ZFTP_SESSION\n"),
        ("unset ZFTP_PREFS; print ${+ZFTP_PREFS}", 0, "0\n", ""),
        ("zftp session a; zftp rmsession; zftp rmsession; zftp session", 0, "default\n", ""),
        ("ztcp -r", 1, "", "zsh:ztcp:1: -r is only valid with -l\n"),
        ("ztcp -b", 1, "", "zsh:ztcp:1: argument expected: -b\n"),
        ("ztcp -i", 1, "", "zsh:ztcp:1: argument expected: -i\n"),
        ("ztcp -b x", 1, "", "zsh:ztcp:1: -b is only valid with -l\n"),
        ("ztcp -i eth0", 1, "", "zsh:ztcp:1: -i is only valid with -l\n"),
        ("ztcp -rieth0", 1, "", "zsh:ztcp:1: -r is only valid with -l\n"),
        ("ztcp -ib -b a", 1, "", "zsh:ztcp:1: -b is only valid with -l\n"),
        ("ztcp -rl", 1, "", "zsh:ztcp:1: -l requires an argument\n"),
        ("ztcp -l zznoservice", 1, "", "zsh:ztcp:1: bad service name or port number\n"),
        ("ztcp -l -b bad 0", 1, "", "zsh:ztcp:1: bad service name or port number\n"),
        ("ztcp -s x", 1, "", "zsh:ztcp:1: x is an invalid argument to -s\n"),
        ("ztcp -s 0", 1, "", "zsh:ztcp:1: 0 is an invalid argument to -s\n"),
        ("ztcp -s 50", 1, "", "zsh:ztcp:1: fd 50 not found in tcp table\n"),
        ("ztcp -sc 3", 1, "", "zsh:ztcp:1: fd 3 not found in tcp table\n"),
        ("ztcp -a 0", 1, "", "zsh:ztcp:1: invalid numerical argument\n"),
        ("ztcp -a 23more", 1, "", "zsh:ztcp:1: fd 23more is not registered as a tcp connection\n"),
        ("ztcp -c 2more", 1, "", "zsh:ztcp:1: fd 2more not found in tcp table\n"),
        ("ztcp -c -- -1", 1, "", "zsh:ztcp:1: fd -1 not found in tcp table\n"),
        ("ztcp -c -1", 1, "", "zsh:ztcp:1: fd -1 not found in tcp table\n"),
        ("ztcp -c foo a b", 1, "", "zsh:ztcp:1: too many arguments\n"),
        ("ztcp -d 3a", 0, "", ""),
        ("ztcp -d bad -d 3", 0, "", ""),
        ("ztcp -d 3 -d bad", 1, "", "zsh:ztcp:1: bad is an invalid argument to -d\n"),
        ("ztcp -da -x", 1, "", "zsh:ztcp:1: bad option: -x\n"),
        ("ztcp -vxz", 1, "", "zsh:ztcp:1: bad option: -x\n"),
        ("ztcp --bad", 1, "", "zsh:ztcp:1: -b is only valid with -l\n"),
        ("ztcp -Lr", 1, "", "zsh:ztcp:1: -r is only valid with -l\n"),
        ("ztcp -c +3", 1, "", "zsh:ztcp:1: fd +3 not found in tcp table\n"),
        ("ztcp -a -- -7", 1, "", "zsh:ztcp:1: fd -7 is not registered as a tcp connection\n"),
        ("ztcp -ac 3 4", 1, "", "zsh:ztcp:1: fd 3 not found in tcp table\n"),
        ("ztcp -L -c ''", 1, "", "zsh:ztcp:1:  is an invalid argument to -c\n"),
        ("zftp params '?' ; zftp params", 0, "\n", ""),
        ("zftp params a b 1234567890; zftp params", 0, "a\nb\n**********\n", ""),
        ("zftp params a; zftp session b; zftp params c; zftp rmsession b; zftp params", 0, "a\n", ""),
        ("zftp params a; zmodload -u zsh/zftp; zmodload zsh/zftp; zftp params", 1, "", ""),
        ("zmodload -u zsh/zftp; print ${+ZFTP_SESSION} ${+ZFTP_VERBOSE} ${+ZFTP_TMOUT} ${+ZFTP_PREFS}", 0, "0 1 1 1\n", ""),
        ("zmodload -F -l zsh/zftp", 0, "+b:zftp\n", ""),
        ("zftp open '[oops:zznoservice'", 1, "", "zsh:zftp open:1: Invalid host format: oops:zznoservice\n"),
        ("zftp open '[foo]x:zznoservice'", 1, "", "zsh:zftp open:1: Invalid host format: foo]x:zznoservice\n"),
        ("zftp -- --", 1, "", "zsh:zftp:1: no such subcommand: --\n"),
        ("zftp -- quit", 1, "", "zsh:zftp quit:1: not connected.\n"),
        ("zftp params h u abc; zftp params '?q' <<<test; zftp params", 0, "test\n", ""),
        ("ztcp -c -", 0, "", ""),
        ("ztcp -c -z", 1, "", "zsh:ztcp:1: bad option: -z\n"),
        ("ztcp --xyz", 1, "", "zsh:ztcp:1: bad option: -x\n"),
        ("ztcp -c -- -", 1, "", "zsh:ztcp:1: - is an invalid argument to -c\n"),
        ("ztcp -c -0", 1, "", "zsh:ztcp:1: -0 is an invalid argument to -c\n"),
        ("ztcp -c -- --", 1, "", "zsh:ztcp:1: -- is an invalid argument to -c\n"),
        ("ztcp -d1 -l -i ''", 1, "", "zsh:ztcp:1: -l requires an argument\n"),
        ("ztcp -a 0x10", 1, "", "zsh:ztcp:1: invalid numerical argument\n"),
        ("ztcp -d1 -rZ", 1, "", "zsh:ztcp:1: bad option: -Z\n"),
        ("ztcp -c 3 4 5", 1, "", "zsh:ztcp:1: too many arguments\n"),
        ("ztcp -s X 2", 1, "", "zsh:ztcp:1: X is an invalid argument to -s\n"),
        ("ztcp -d3x -c 0", 1, "", "zsh:ztcp:1: 0 is an invalid argument to -c\n"),
        ("ztcp -la bogus", 1, "", "zsh:ztcp:1: bad service name or port number\n"),
        ("ztcp -bany -l bogus", 1, "", "zsh:ztcp:1: bad service name or port number\n"),
        ("ztcp -a 3.5", 1, "", "zsh:ztcp:1: fd 3.5 is not registered as a tcp connection\n"),
        ("ztcp -c 033", 1, "", "zsh:ztcp:1: fd 033 not found in tcp table\n"),
        ("ztcp -c -23", 1, "", "zsh:ztcp:1: fd -23 not found in tcp table\n"),
        ("ztcp -c 999999999999999999999", 1, "", "zsh:ztcp:1: fd 999999999999999999999 not found in tcp table\n"),
        ("ztcp -l -b bad 9765", 1, "", "zsh:ztcp:1: bad address: bad\n"),
        ("ztcp -l -i '' 9765", 1, "", "zsh:ztcp:1: argument can't be empty: -i\n"),
        ("ztcp -l -i abcdefghijklmnop 9765", 1, "", "zsh:ztcp:1: interface name too long (max 15 bytes): abcdefghijklmnop\n"),
        ("ztcp -lb bad 9765 unused", 1, "", "zsh:ztcp:1: bad address: bad\n"),
        ("ztcp -al -b x 9765", 1, "", "zsh:ztcp:1: bad address: x\n"),
        ("ztcp -lc -b bad 9765", 1, "", "zsh:ztcp:1: fd 9765 not found in tcp table\n"),
        ("ztcp -rl -b bad 9765", 1, "", "zsh:ztcp:1: bad address: bad\n"),
        ("ztcp -v -c -- 44", 1, "", "zsh:ztcp:1: fd 44 not found in tcp table\n"),
        ("ztcp -f -c -- 044", 1, "", "zsh:ztcp:1: fd 044 not found in tcp table\n"),
        ("ztcp -d 0 -r", 1, "", "zsh:ztcp:1: 0 is an invalid argument to -d\n"),
        ("ztcp -c 0 -f", 1, "", "zsh:ztcp:1: 0 is an invalid argument to -c\n"),
        ("ztcp -d '' -l", 1, "", "zsh:ztcp:1:  is an invalid argument to -d\n"),
        ("zftp params '?p' <<<''; zftp params", 0, "\n", ""),
        ("zftp params a b '\\?x'; zftp params", 0, "a\nb\n**\n", ""),
        ("zftp params a b '?'; zftp params", 0, "a\nb\n\n", ""),
        ("zftp params foo; zftp session a; zftp params bar; zftp session default; zftp params", 0, "foo\n", ""),
        ("ZFTP_PREFS=D; zftp params a; zftp params", 0, "a\n", ""),
        ("zftp params h u; zftp rmsession; zftp params", 1, "", ""),
        ("zftp session xx; print $ZFTP_SESSION ${(t)ZFTP_SESSION}; zftp rmsession yy; print $? $ZFTP_SESSION", 0, "xx scalar-readonly\n1 xx\n", ""),
        ("zftp session foo; zftp rmsession default; zftp rmsession; print $ZFTP_SESSION", 0, "default\n", ""),
        ("zftp test; print ${+ZFTP_CODE} ${+ZFTP_REPLY}", 0, "0 0\n", ""),
        ("zftp -- params test; zftp params", 0, "test\n", ""),
        ("ZFTP_TMOUT=0; zftp test; print $? $ZFTP_TMOUT", 0, "1 0\n", ""),
        ("zftp params host; zftp session other; zftp session default; zftp params", 0, "host\n", ""),
        ("zftp local not-here; print $? ${+ZFTP_CODE}", 0, "1 0\n", ""),
    ];
    let mut failures = Vec::new();
    for (script, status, stdout, stderr) in cases {
        let (actual, out, err) = crate::tests::eval(&format!("zmodload zsh/zftp; {script}"));
        if (actual.last, out.as_str(), err.as_str()) != (status, stdout, stderr) {
            failures.push(format!(
                "{script}: got {:?}, expected {:?}",
                (actual.last, out, err),
                (status, stdout, stderr)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} differences\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[cfg(target_os = "linux")]
mod peer {
    use super::super::*;
    use std::os::fd::OwnedFd;

    // Seed an already connected control channel. Capacity one forces the
    // decoder to handle every byte boundary even if the kernel coalesces writes.
    fn session(script: &str, dialogue: &[(&str, &str)]) -> (i32, String, String) {
        let root = tempfile::tempdir().unwrap();
        let mut state = new_runtime("zsh", root.path().to_owned(), &[]);
        let (client, peer) = platform::socket_pair().unwrap();
        let stream = TcpStream::from(OwnedFd::from(client));
        let server = TcpStream::from(OwnedFd::from(peer));
        server
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        server
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let ftp = Arc::make_mut(&mut state.modules.ftp);
        let active = ftp.sessions.get_mut("default").unwrap();
        active.control = Some(Arc::new(Mutex::new(BufReader::with_capacity(1, stream))));
        active.fd = Some(12);
        active.vars.insert("TYPE".into(), "A".into());
        active.vars.insert("MODE".into(), "S".into());
        active.vars.insert("HOST".into(), "example".into());
        let local = ([192, 0, 2, 1], 1234).into();
        let remote = ([192, 0, 2, 2], 21).into();
        Arc::make_mut(&mut state.modules.sockets).insert(12, net::Entry::Tcp('Z', local, remote));
        // A leading entry without a command is pending before the shell polls.
        let dialogue = if let [("", pending), rest @ ..] = dialogue {
            (&server).write_all(pending.as_bytes()).unwrap();
            rest
        } else {
            dialogue
        };
        std::thread::scope(|scope| {
            let responder = scope.spawn(|| {
                let mut reader = BufReader::new(&server);
                for (command, response) in dialogue {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    assert_eq!(line, format!("{command}\r\n"));
                    for byte in response.as_bytes() {
                        (&server).write_all(&[*byte]).unwrap();
                    }
                    if !response.ends_with('\n') {
                        server.shutdown(std::net::Shutdown::Write).unwrap();
                    }
                }
            });
            let source = format!("zmodload zsh/zftp; ZFTP_TMOUT=3; {script}");
            let (status, out, err) = crate::tests::eval_in(&source, state);
            responder.join().unwrap();
            (status.last, out, err)
        })
    }

    #[test]
    fn fragmented_multiline_and_quit() {
        let result = session(
            "zftp quote HELP; print $? $ZFTP_CODE $ZFTP_REPLY; zftp site demo; print $? $ZFTP_REPLY; zftp quit; print $? $ZFTP_CODE ${+ZFTP_HOST}; ztcp -L",
            &[
                (
                    "HELP",
                    "214-start\r\n    indented\r\n214-more\r\n214 done\r\n",
                ),
                ("SITE demo", "500-no\r\n500 refused\r\n"),
                ("QUIT", "500 goodbye\r\n"),
            ],
        );
        assert_eq!(
            result,
            (
                0,
                "0 214 214 done\n1 500 refused\n0 500 0\n".into(),
                "start\nindented\nmore\n500-no\n500 refused\n500 goodbye\n".into()
            )
        );
    }

    #[test]
    fn test_polls_without_discarding_live_sessions() {
        let result = session(
            "zftp test; print $? $ZFTP_REPLY; zftp quote NOOP",
            &[("", "200 notice\r\n"), ("NOOP", "200 done\r\n")],
        );
        assert_eq!(result, (0, "0 200 notice\n".into(), String::new()));
        let result = session(
            "ZFTP_VERBOSE=''; zftp test; print $? $ZFTP_REPLY; zftp test",
            &[("", "421 bye\r\n")],
        );
        assert_eq!(
            result,
            (
                1,
                "2 421 bye\n".into(),
                "zsh:zftp:1: remote server has closed connection\n".into()
            )
        );
    }

    #[test]
    fn long_line_is_truncated_then_drained() {
        let reply = format!("200 {}\r\n", "x".repeat(10000));
        let result = session(
            "zftp quote STAT; print $? ${#ZFTP_REPLY}; zftp quote NOOP; print $? $ZFTP_REPLY",
            &[("STAT", &reply), ("NOOP", "200 next\r\n")],
        );
        assert_eq!(result, (0, "0 255\n0 200 next\n".into(), String::new()));
    }

    #[test]
    fn early_close_and_unparseable_replies() {
        for (response, params, err) in [
            ("", "0 1", ""),
            ("xx\r\n", "0 1", ""),
            (
                "421 gone\r\n",
                "1 1 421 421 gone",
                "421 gone\nzsh:zftp:1: remote server has closed connection\n",
            ),
            (
                "250 partial",
                "1 1 250 250 partial",
                "zsh:zftp:1: remote server has closed connection\n",
            ),
            (
                "230-start\r\nincomplete",
                "1 1 230 incomplete",
                "start\nincomplete\nzsh:zftp:1: remote server has closed connection\n",
            ),
        ] {
            let result = session(
                "zftp quote NOOP; print $? ${+ZFTP_HOST} ${+ZFTP_CODE} ${+ZFTP_REPLY} $ZFTP_CODE $ZFTP_REPLY; ztcp -L; zftp test",
                &[("NOOP", response)],
            );
            assert_eq!(
                result,
                (1, format!("1 0 {params}\n"), err.into()),
                "{response:?}"
            );
        }
    }

    #[test]
    fn type_mode_status_and_directory() {
        let result = session(
            "zftp type bad; zftp mode bad; zftp type b; zftp mode b; print $ZFTP_TYPE $ZFTP_MODE; zftp cd here; print $ZFTP_PWD; zftp rename a b; zftp quote INFO",
            &[
                ("MODE B", "150 pending\r\n"),
                ("CWD here", "250 moved\r\n"),
                ("PWD", "257 \"a\"\"b\" here\r\n"),
                ("RNFR a", "351 proceed\r\n"),
                ("RNTO b", "250 done\r\n"),
                ("INFO", "150 starting\r\n"),
            ],
        );
        assert_eq!(result, (0, "I B\na\n".into(),
            "zsh:zftp type:1: transfer type bad not recognised\nzsh:zftp mode:1: transfer mode Bad not recognised\n".into()));
    }

    #[test]
    fn directory_and_batch_failures() {
        let result = session(
            "zftp cd ..; print $? $ZFTP_PWD; zftp cdup; print $? ${+ZFTP_PWD}; zftp delete a b; print $? $ZFTP_CODE; zftp remote a b; print $?; zftp remote c",
            &[
                ("CDUP", "250 moved\r\n"),
                ("PWD", "257 sub is current\r\n"),
                ("CDUP", "250 moved\r\n"),
                ("PWD", "550 unavailable\r\n"),
                ("DELE a", "550 missing\r\n"),
                ("DELE b", "250 ok\r\n"),
                ("SIZE a", "550 missing\r\n"),
                ("SIZE b", "213 7\r\n"),
                ("MDTM b", "213 20260101000000.500\r\n"),
                ("SIZE c", "501 unsupported\r\n"),
            ],
        );
        assert_eq!(
            result,
            (
                2,
                "0 sub\n1 0\n1 250\nb 7 20260101000000.500\n1\n".into(),
                "550 unavailable\n550 missing\n550 missing\n501 unsupported\n".into()
            )
        );
    }

    #[test]
    fn delayed_reply_and_preference_order() {
        let result = session(
            "ZFTP_PREFS=sd; zftp cd ../; print $?; zftp quote NOOP; print $? $ZFTP_CODE $ZFTP_REPLY",
            &[
                ("CDUP", "250 moved\r\n"),
                ("NOOP", "120 wait\r\n200 ready\r\n"),
            ],
        );
        assert_eq!(
            result,
            (
                0,
                "1\n0 200 200 ready\n".into(),
                "zsh:zftp:1: delay expected, waiting: wait\n".into()
            )
        );
    }

    #[test]
    fn shutdown_preserves_read_side_and_marks_table() {
        use std::io::Seek;
        let root = tempfile::tempdir().unwrap();
        let mut state = new_runtime("zsh", root.path().to_owned(), &[]);
        let (client, mut server) = platform::socket_pair().unwrap();
        let local = ([192, 0, 2, 1], 1234).into();
        let remote = ([192, 0, 2, 2], 21).into();
        Arc::make_mut(&mut state.modules.sockets).insert(12, net::Entry::Tcp('O', local, remote));
        let mut fds: Descriptors = (0..3)
            .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
            .collect();
        fds.insert(12, Some(Arc::new(client)));
        let source = "zmodload zsh/net/tcp; ztcp -s 12; ztcp -L; ztcp -s 12";
        let script = zeta_parse::parse(source).unwrap();
        let status = run(&script, source, "zsh", &mut state, fds.clone());
        let output = |n| {
            let mut f = platform::file(&fds, n).unwrap();
            f.rewind().unwrap();
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            s
        };
        assert_eq!(status.last, 0);
        assert_eq!(output(1), "12 S 192.0.2.1 1234 192.0.2.2 21\n");
        assert_eq!(output(2), "zsh:1: session is already shutdown\n");
        assert!(platform::socket::ready(&server, Duration::ZERO).unwrap());
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
        server.write_all(b"x").unwrap();
        let mut buf = [0];
        platform::file(&fds, 12)
            .unwrap()
            .read_exact(&mut buf)
            .unwrap();
        assert_eq!(&buf, b"x");
    }

    #[test]
    fn protected_descriptor_and_force_close() {
        let result = session(
            "ztcp -L; ztcp; ztcp -a 12; ztcp -c 12; zftp test; print $?; ztcp -cfv 12; print $? ${+ZFTP_HOST}; ztcp -L; zftp test",
            &[],
        );
        assert_eq!(result, (1, "12 Z 192.0.2.1 1234 192.0.2.2 21\n192.0.2.1:1234 -> 192.0.2.2:21 is on fd 12 ZFTP\n0\n0 0\n".into(),
            "zsh:ztcp:1: tcp connection not a listener\nzsh:ztcp:1: use -f to force closure of a zftp control connection\n".into()));
    }
}
