//! Filename generation, expn.yo, Src/pattern.c and Src/glob.c. Snapshots are
//! (script, status, stdout, stderr) from zsh 5.9.3 in C.UTF-8.
//! To recheck independently, compile this file with rustc --edition=2024
//! and run the resulting program with ZETA_ORACLE_ZSH set to the pinned build.
//! Only that standalone program launches zsh. Unit tests run in process.
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

// Path, bytes, mode, mtime and atime in minutes before setup. Keep
// distances from age boundaries large compared with the test run.
const FILES: [(&str, u64, u32, u64, u64); 17] = [
    ("f1", 0, 0o600, 30, 150),
    ("f2", 1, 0o644, 90, 30),
    ("f10", 513, 0o755, 150, 90),
    ("f20", 1024, 0o640, 210, 210),
    ("f30", 1025, 0o664, 270, 270),
    ("f42", 1, 0o644, 330, 330),
    (".f0", 0, 0o600, 30, 30),
    ("Alpha.txt", 5, 0o644, 30, 30),
    ("beta.txt", 6, 0o644, 30, 30),
    ("d/a.txt", 7, 0o644, 30, 30),
    ("d/b.rs", 8, 0o644, 30, 30),
    ("d/.dot", 0, 0o644, 30, 30),
    ("d/sub/c.txt", 9, 0o644, 30, 30),
    ("modes/a", 1, 0o640, 30, 30),
    ("modes/b", 2, 0o755, 30, 30),
    ("modes/c", 3, 0o6671, 30, 30),
    ("modes/d", 4, 0o1777, 30, 30),
];

// On Windows a virus scanner reads new files and so moves their access times:
// the test sets the times again before each case there.
fn stamp(root: &Path, now: SystemTime) {
    // Set timestamps after closing the content handles. On Windows a
    // pending write can otherwise update the timestamps on close.
    for (name, _, _, modified, accessed) in FILES {
        let file = fs::OpenOptions::new()
            .write(true)
            .open(root.join(name))
            .unwrap();
        file.set_times(
            fs::FileTimes::new()
                .set_modified(now - Duration::from_secs(modified * 60))
                .set_accessed(now - Duration::from_secs(accessed * 60)),
        )
        .unwrap();
    }
}

fn fixture(root: &Path) {
    let now = SystemTime::now();
    for dir in ["d", "d/sub", "empty", "modes"] {
        let path = root.join(dir);
        fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    for (name, size, _mode, _, _) in FILES {
        let file = fs::File::create(root.join(name)).unwrap();
        file.set_len(size).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(_mode))
                .unwrap();
        }
    }
    stamp(root, now);
    // POSIX modes, numeric IDs and device numbers have no exact Windows
    // equivalent. The Unix fixture also exercises hard links and symlinks
    // without requiring Windows developer mode or symlink privileges.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        fs::hard_link(root.join("modes/a"), root.join("hard")).unwrap();
        fs::hard_link(root.join("hard"), root.join("hard2")).unwrap();
        symlink("d", root.join("link")).unwrap();
        symlink("missing", root.join("lost")).unwrap();
        symlink("f2", root.join("leaf")).unwrap();
    }
}

type Case = (&'static str, i32, &'static str, &'static str);

#[test]
fn filename_generation() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let mut errors = Vec::new();
    for &(script, status, out, err) in CASES {
        #[cfg(windows)]
        stamp(dir.path(), SystemTime::now());
        let (actual, stdout, stderr) = crate::tests::eval_at(script, dir.path());
        if (actual.last, stdout.as_str(), stderr.as_str()) != (status, out, err) {
            errors.push(format!(
                "{script} expected {status} {out:?} {err:?} got {} {stdout:?} {stderr:?}",
                actual.last
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "{}/{} differed\n{}",
        errors.len(),
        CASES.len(),
        errors.join("\n")
    );
}

#[cfg(not(test))]
fn main() {
    let zsh = std::env::var_os("ZETA_ORACLE_ZSH").expect("set ZETA_ORACLE_ZSH");
    let root = std::env::temp_dir().join(format!("glob-check-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fixture(&root);
    let mut failures = 0;
    for &(script, status, out, err) in CASES {
        let result = std::process::Command::new(&zsh)
            .args(["-fc", script, "zsh"])
            .current_dir(&root)
            .env("LC_ALL", "C.UTF-8")
            .output()
            .unwrap();
        let actual = result.status.code().unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        let stderr = String::from_utf8(result.stderr).unwrap();
        if (actual, stdout.as_str(), stderr.as_str()) != (status, out, err) {
            eprintln!(
                "{script} expected {status} {out:?} {err:?} got {actual} {stdout:?} {stderr:?}"
            );
            failures += 1;
        }
    }
    fs::remove_dir_all(root).unwrap();
    assert_eq!(failures, 0);
    println!("{} cases matched", CASES.len());
}

#[rustfmt::skip]
const CASES: &[Case] = &[

    // Operators with default options
    ("p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("p='(ab|cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("p='a^c'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='a*b~ac'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='ab#'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='ab##'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='@(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='+(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='?(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='*(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("p='!(cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("p='<1-9>'; [[ 4 == ${~p} ]]", 0, "", ""),

    // Operators with extendedglob
    ("setopt extendedglob; p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='(ab|cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='a^c'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='a*b~ac'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='ab#'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='ab##'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='@(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob; p='+(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob; p='?(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob; p='*(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob; p='!(cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob; p='<1-9>'; [[ 4 == ${~p} ]]", 0, "", ""),

    // Operators with kshglob
    ("setopt kshglob; p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='(ab|cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='a^c'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob; p='a*b~ac'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob; p='ab#'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob; p='ab##'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob; p='@(ab|cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='+(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='?(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='*(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='!(cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob; p='<1-9>'; [[ 4 == ${~p} ]]", 0, "", ""),

    // Operators with shglob
    ("setopt shglob; p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt shglob; p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt shglob; p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt shglob; p='(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='a^c'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='a*b~ac'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='ab#'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='ab##'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='@(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='+(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='?(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='*(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='!(cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt shglob; p='<1-9>'; [[ 4 == ${~p} ]]", 1, "", ""),

    // Operators with extendedglob kshglob
    ("setopt extendedglob kshglob; p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='(ab|cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='a^c'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='a*b~ac'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='ab#'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='ab##'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='@(ab|cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='+(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='?(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='*(ab)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='!(cd)'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob; p='<1-9>'; [[ 4 == ${~p} ]]", 0, "", ""),

    // Operators with extendedglob shglob
    ("setopt extendedglob shglob; p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob shglob; p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob shglob; p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob shglob; p='(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob shglob; p='a^c'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob shglob; p='a*b~ac'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob shglob; p='ab#'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob shglob; p='ab##'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob shglob; p='@(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob shglob; p='+(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob shglob; p='?(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob shglob; p='*(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob shglob; p='!(cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob shglob; p='<1-9>'; [[ 4 == ${~p} ]]", 1, "", ""),

    // Operators with kshglob shglob
    ("setopt kshglob shglob; p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob shglob; p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob shglob; p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt kshglob shglob; p='(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='a^c'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='a*b~ac'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='ab#'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='ab##'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='@(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='+(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='?(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='*(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='!(cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt kshglob shglob; p='<1-9>'; [[ 4 == ${~p} ]]", 1, "", ""),

    // Operators with extendedglob kshglob shglob
    ("setopt extendedglob kshglob shglob; p='a*'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob shglob; p='?b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob shglob; p='[a-z]b'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob shglob; p='(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob kshglob shglob; p='a^c'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob shglob; p='a*b~ac'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob shglob; p='ab#'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob shglob; p='ab##'; [[ ab == ${~p} ]]", 0, "", ""),
    ("setopt extendedglob kshglob shglob; p='@(ab|cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob kshglob shglob; p='+(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob kshglob shglob; p='?(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob kshglob shglob; p='*(ab)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob kshglob shglob; p='!(cd)'; [[ ab == ${~p} ]]", 1, "", ""),
    ("setopt extendedglob kshglob shglob; p='<1-9>'; [[ 4 == ${~p} ]]", 1, "", ""),

    // Character classes
    ("[[ 8 == [[:alnum:]] ]]", 0, "", ""),
    ("[[ z == [[:alpha:]] ]]", 0, "", ""),
    ("[[ ' ' == [[:blank:]] ]]", 0, "", ""),
    ("[[ $'\\t' == [[:cntrl:]] ]]", 0, "", ""),
    ("[[ 0 == [[:digit:]] ]]", 0, "", ""),
    ("[[ @ == [[:graph:]] ]]", 0, "", ""),
    ("[[ g == [[:lower:]] ]]", 0, "", ""),
    ("[[ ' ' == [[:print:]] ]]", 0, "", ""),
    ("[[ % == [[:punct:]] ]]", 0, "", ""),
    ("[[ $'\\n' == [[:space:]] ]]", 0, "", ""),
    ("[[ F == [[:upper:]] ]]", 0, "", ""),
    ("[[ e == [[:xdigit:]] ]]", 0, "", ""),
    ("[[ _ == [[:IDENT:]] ]]", 0, "", ""),
    ("[[ - == [[:WORD:]] ]]", 0, "", ""),
    ("[[ ' ' == [[:IFS:]] ]]", 0, "", ""),
    ("[[ $'\\t' == [[:IFSSPACE:]] ]]", 0, "", ""),
    ("[[ $'\\xc3' == [[:INCOMPLETE:]] ]]", 0, "", ""),
    ("[[ $'\\xff' == [[:INVALID:]] ]]", 0, "", ""),
    ("WORDCHARS=:; [[ : == [[:WORD:]] ]]", 0, "", ""),
    ("WORDCHARS=:; [[ - == [[:WORD:]] ]]", 1, "", ""),
    ("IFS=:; [[ : == [[:IFS:]] ]]", 0, "", ""),
    ("[[ 9 == [[:IDENT:]] ]]", 0, "", ""),
    ("[[ - == [[:IDENT:]] ]]", 1, "", ""),
    ("v=x; [[ $v == [[:INCOMPLETE:]] ]]", 1, "", ""),
    ("[[ x == [!0-9] ]]", 0, "", ""),
    ("[[ z == [^a-z] ]]", 1, "", ""),
    ("[[ ']' == []a] ]]", 0, "", ""),

    // Numbers, exclusions and repetition
    ("setopt extendedglob; [[ 1 == <-> ]]", 0, "", ""),
    ("setopt extendedglob; [[ 004 == <2-4> ]]", 0, "", ""),
    ("setopt extendedglob; [[ 003 == <-2> ]]", 1, "", ""),
    ("setopt extendedglob; [[ 33 == <33-> ]]", 0, "", ""),
    ("setopt extendedglob; [[ 0 == <0-0> ]]", 0, "", ""),
    ("setopt extendedglob; [[ 12 == <1-2>2 ]]", 0, "", ""),
    ("setopt extendedglob; [[ foo == (foo|bar)~f* ]]", 1, "", ""),
    ("setopt extendedglob; [[ foo == (foo~f*|foo) ]]", 0, "", ""),
    ("setopt extendedglob; [[ abc == (^ab|abc) ]]", 0, "", ""),
    ("setopt extendedglob; [[ abc == ^ab*~a* ]]", 1, "", ""),
    ("setopt extendedglob; [[ ab == a^b# ]]", 1, "", ""),
    ("setopt extendedglob; [[ ab == a^c## ]]", 0, "", ""),
    ("setopt extendedglob; [[ aaa == a#~aa ]]", 0, "", ""),
    ("setopt extendedglob; [[ ab == (a|b)##~aa ]]", 0, "", ""),
    ("setopt extendedglob; [[ ab == ^(a|b)## ]]", 1, "", ""),
    ("setopt extendedglob; [[ aa == a(#c2) ]]", 0, "", ""),
    ("setopt extendedglob; [[ aa == a(#c1,2) ]]", 0, "", ""),
    ("setopt extendedglob; [[ a == a(#c2,) ]]", 1, "", ""),
    ("setopt extendedglob; [[ aaa == a(#c,2) ]]", 1, "", ""),
    ("setopt extendedglob; [[ abab == (ab)(#c2) ]]", 0, "", ""),
    ("setopt extendedglob; [[ ab == a(#c0,1)b ]]", 0, "", ""),
    ("setopt extendedglob; [[ ab == (#s)ab(#e) ]]", 0, "", ""),
    ("setopt extendedglob; [[ ab == a(#s)b ]]", 1, "", ""),
    ("setopt extendedglob; [[ ab == a(#e)b ]]", 1, "", ""),
    ("setopt extendedglob; [[ aA == (#i)aa ]]", 0, "", ""),
    ("setopt extendedglob; [[ Aa == (#l)aa ]]", 0, "", ""),
    ("setopt extendedglob; [[ aa == (#l)Aa ]]", 1, "", ""),
    ("setopt extendedglob; [[ aa == (#i)A(#I)A ]]", 1, "", ""),
    ("setopt extendedglob; [[ A == (#i)[a-z] ]]", 1, "", ""),
    ("setopt extendedglob; [[ a == (#i)[A-Z] ]]", 1, "", ""),
    ("setopt extendedglob; [[ A == (#l)[a-z] ]]", 1, "", ""),
    ("setopt extendedglob; [[ A == (#i)[[:lower:]] ]]", 1, "", ""),
    ("setopt extendedglob; [[ ab == ab(#q.) ]]", 0, "", ""),

    // Edits
    ("setopt extendedglob; [[ cat == (#a0)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cat == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cat == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cut == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ cut == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cut == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ at == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ at == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ at == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ ca == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ ca == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ ca == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cart == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ cart == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cart == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cats == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ cats == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cats == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ ct == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ ct == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ ct == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cta == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ cta == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cta == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ act == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ act == (#a1)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ act == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ cotx == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ cotx == (#a1)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ cotx == (#a2)cat ]]", 0, "", ""),
    ("setopt extendedglob; [[ dog == (#a0)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ dog == (#a1)cat ]]", 1, "", ""),
    ("setopt extendedglob; [[ dog == (#a2)cat ]]", 1, "", ""),

    // Match parameters
    ("setopt extendedglob; [[ abc == (#b)(a)(b*) ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "0////a,bc/1,2/1,3\n", ""),
    ("setopt extendedglob; [[ abc == (#b)(a|x)(b)(c) ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "0////a,b,c/1,2,3/1,2,3\n", ""),
    ("setopt extendedglob; [[ abc == (#b)(a)(#B)(bc) ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "0////a/1/1\n", ""),
    ("setopt extendedglob; [[ abc == (#b)(x|)(abc) ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "0////,abc/1,1/0,3\n", ""),
    ("setopt extendedglob; [[ abc == (#m)a* ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "0/abc/1/3///\n", ""),
    ("setopt extendedglob; [[ abc == (#bm)(a)(bc) ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "0/abc/1/3/a,bc/1,2/1,3\n", ""),
    ("setopt extendedglob; [[ abc == (#m)a(#M)bc ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "1//////\n", ""),
    ("setopt extendedglob; [[ abc == (#b)(d)(*) ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND/${(j:,:)match}/${(j:,:)mbegin}/${(j:,:)mend}\"", 0, "1//////\n", ""),

    // Filename generation
    ("print -r -- f*", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f?", 0, "f1 f2\n", ""),
    ("print -r -- f[1-3]*", 0, "f1 f10 f2 f20 f30\n", ""),
    ("print -r -- f[^1]*", 0, "f2 f20 f30 f42\n", ""),
    ("print -r -- f<2-30>", 0, "f10 f2 f20 f30\n", ""),
    ("print -r -- f<10->", 0, "f10 f20 f30 f42\n", ""),
    ("print -r -- f<-10>", 0, "f1 f10 f2\n", ""),
    ("print -r -- f<->", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f(1|2)", 0, "f1 f2\n", ""),
    ("print -r -- f(1|2)*", 0, "f1 f10 f2 f20\n", ""),
    ("print -r -- d/*", 0, "d/a.txt d/b.rs d/sub\n", ""),
    ("print -r -- d/*(D)", 0, "d/.dot d/a.txt d/b.rs d/sub\n", ""),
    ("print -r -- d/*(/)", 0, "d/sub\n", ""),
    ("print -r -- d/*(.)", 0, "d/a.txt d/b.rs\n", ""),
    ("print -r -- d/*(^/)", 0, "d/a.txt d/b.rs\n", ""),
    ("print -r -- d/*(.,/)", 0, "d/a.txt d/b.rs d/sub\n", ""),
    ("print -r -- d/*(F)", 0, "d/sub\n", ""),
    ("print -r -- d/*(^F)", 0, "d/a.txt d/b.rs\n", ""),
    ("print -r -- d/*(M)", 0, "d/a.txt d/b.rs d/sub/\n", ""),
    ("print -r -- d/*(T)", 0, "d/a.txt  d/b.rs  d/sub/\n", ""),
    ("print -r -- d/*(MT)", 0, "d/a.txt  d/b.rs  d/sub/\n", ""),
    ("print -r -- d/*(TM)", 0, "d/a.txt  d/b.rs  d/sub/\n", ""),
    ("print -r -- d/*(T^T)", 0, "d/a.txt d/b.rs d/sub\n", ""),
    ("print -r -- d/*(T[1,2])", 0, "d/a.txt  d/b.rs \n", ""),
    ("print -r -- d/*(/M)", 0, "d/sub/\n", ""),
    ("print -r -- *(/^F)", 0, "empty\n", ""),
    ("print -r -- d/**/*", 0, "d/a.txt d/b.rs d/sub d/sub/c.txt\n", ""),
    ("print -r -- **/*.txt", 0, "Alpha.txt beta.txt d/a.txt d/sub/c.txt\n", ""),
    #[cfg(unix)]
    ("print -r -- ***/*.txt", 0, "Alpha.txt beta.txt d/a.txt d/sub/c.txt link/a.txt link/sub/c.txt\n", ""),
    ("print -r -- **/*.txt(odon)", 0, "d/sub/c.txt d/a.txt Alpha.txt beta.txt\n", ""),
    ("print -r -- **/*.txt(Odon)", 0, "Alpha.txt beta.txt d/a.txt d/sub/c.txt\n", ""),
    ("print -r -- **/*.txt(odOn)", 0, "d/sub/c.txt d/a.txt beta.txt Alpha.txt\n", ""),
    ("print -r -- **/*.txt(OdOn)", 0, "beta.txt Alpha.txt d/a.txt d/sub/c.txt\n", ""),
    ("print -r -- d/**/", 0, "d/ d/sub/\n", ""),
    ("print -r -- d/**/*(D.)", 0, "d/.dot d/a.txt d/b.rs d/sub/c.txt\n", ""),
    ("print -r -- d/*(N=)", 0, "\n", ""),
    ("print -r -- d/*(Np)", 0, "\n", ""),
    ("print -r -- d/*(N%)", 0, "\n", ""),
    ("print -r -- d/*(N%b)", 0, "\n", ""),
    ("print -r -- d/*(N%c)", 0, "\n", ""),
    ("print -r -- d/*(^p)", 0, "d/a.txt d/b.rs d/sub\n", ""),
    ("print -r -- d/*(p,.)", 0, "d/a.txt d/b.rs\n", ""),

    // Extended filename generation
    ("setopt extendedglob; print -r -- f*~f1*", 0, "f2 f20 f30 f42\n", ""),
    ("setopt extendedglob; print -r -- f*~f1~f2", 0, "f10 f20 f30 f42\n", ""),
    ("setopt extendedglob; print -r -- f^1", 0, "f10 f2 f20 f30 f42\n", ""),
    ("setopt extendedglob; print -r -- f[0-9]##", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("setopt extendedglob; print -r -- f[0-9](#c2)", 0, "f10 f20 f30 f42\n", ""),
    ("setopt extendedglob; print -r -- (#i)alpha.txt", 0, "Alpha.txt\n", ""),
    ("setopt extendedglob; print -r -- (#l)alpha.txt", 0, "Alpha.txt\n", ""),
    ("setopt extendedglob; print -r -- (#i)*.TXT", 0, "Alpha.txt beta.txt\n", ""),
    ("setopt extendedglob; print -r -- (#a1)betx.txt", 0, "beta.txt\n", ""),
    ("setopt extendedglob; print -r -- (#a2)bt.txt", 0, "beta.txt\n", ""),
    ("setopt extendedglob; print -r -- **/*.txt~d/*", 0, "Alpha.txt beta.txt\n", ""),
    ("setopt extendedglob; print -r -- d/*(#q.)", 0, "d/a.txt d/b.rs\n", ""),
    ("setopt extendedglob; print -r -- d/*(#q.)(#qL7)", 0, "d/a.txt\n", ""),
    ("setopt extendedglob; print -r -- f*(#qL+0)(#qOn)", 0, "f42 f30 f20 f2 f10\n", ""),
    ("setopt extendedglob; print -r -- f*(#qL+0)(.)", 0, "f10 f2 f20 f30 f42\n", ""),
    ("setopt extendedglob; print -r -- f*(#q[2,4])", 0, "f10 f2 f20\n", ""),

    // Size and time
    ("print -r -- f*(NL0)", 0, "f1\n", ""),
    ("print -r -- f*(NL1)", 0, "f2 f42\n", ""),
    ("print -r -- f*(NL+1)", 0, "f10 f20 f30\n", ""),
    ("print -r -- f*(NL-1)", 0, "f1\n", ""),
    ("print -r -- f*(N^L1)", 0, "f1 f10 f20 f30\n", ""),
    ("print -r -- f*(NL1,L1025)", 0, "f2 f30 f42\n", ""),
    ("print -r -- f*(NL+0L-514)", 0, "f10 f2 f42\n", ""),
    ("print -r -- f*(NLk1)", 0, "f10 f2 f20 f42\n", ""),
    ("print -r -- f*(NLK2)", 0, "f30\n", ""),
    ("print -r -- f*(NLk-1)", 0, "f1\n", ""),
    ("print -r -- f*(NLk+1)", 0, "f30\n", ""),
    ("print -r -- f*(NLm1)", 0, "f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(NLM0)", 0, "f1\n", ""),
    ("print -r -- f*(NLp2)", 0, "f10 f20\n", ""),
    ("print -r -- f*(NLP+1)", 0, "f10 f20 f30\n", ""),
    ("print -r -- f*(NLg1)", 0, "f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(NLG1)", 0, "f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(NLt1)", 0, "f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(NLT1)", 0, "f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nmh0)", 0, "f1\n", ""),
    ("print -r -- f*(Nmh1)", 0, "f2\n", ""),
    ("print -r -- f*(Nmh+1)", 0, "f10 f20 f30 f42\n", ""),
    ("print -r -- f*(Nmh-2)", 0, "f1 f2\n", ""),
    ("print -r -- f*(Nah1)", 0, "f10\n", ""),
    ("print -r -- f*(Nah1,mh1)", 0, "f10 f2\n", ""),
    ("print -r -- f*(N^mh1)", 0, "f1 f10 f20 f30 f42\n", ""),
    ("print -r -- f*(Nmd0)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nm-1)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(NmM0)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nmw0)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nmm+60)", 0, "f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nms-3600)", 0, "f1\n", ""),
    ("print -r -- f*(Nam-60)", 0, "f2\n", ""),
    ("print -r -- f*(Naw0)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(NaM0)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nas+3600)", 0, "f1 f10 f20 f30 f42\n", ""),
    ("print -r -- f*(Nad0)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nch-2)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Nc-2)", 0, "f1 f10 f2 f20 f30 f42\n", ""),

    // Sort, subscript and modifiers
    ("print -r -- f*(on)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(On)", 0, "f42 f30 f20 f2 f10 f1\n", ""),
    ("print -r -- f*(^on)", 0, "f42 f30 f20 f2 f10 f1\n", ""),
    ("print -r -- f*(^On)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(om)", 0, "f1 f2 f10 f20 f30 f42\n", ""),
    ("print -r -- f*(Om)", 0, "f42 f30 f20 f10 f2 f1\n", ""),
    ("print -r -- f*(oa)", 0, "f2 f10 f1 f20 f30 f42\n", ""),
    ("print -r -- f*(Oa)", 0, "f42 f30 f20 f1 f10 f2\n", ""),
    ("print -r -- f*(oLon)", 0, "f1 f2 f42 f10 f20 f30\n", ""),
    ("print -r -- f*(OLon)", 0, "f30 f20 f10 f2 f42 f1\n", ""),
    ("print -r -- f*(oLOn)", 0, "f1 f42 f2 f10 f20 f30\n", ""),
    ("print -r -- f*(OLom)", 0, "f30 f20 f10 f2 f42 f1\n", ""),
    ("print -r -- f*(oLOm)", 0, "f1 f42 f2 f10 f20 f30\n", ""),
    ("print -r -- f*(oLOn[2,4])", 0, "f42 f2 f10\n", ""),
    ("print -r -- f*(n)", 0, "f1 f2 f10 f20 f30 f42\n", ""),
    ("print -r -- f*(nOn)", 0, "f42 f30 f20 f10 f2 f1\n", ""),
    ("print -r -- f*([1])", 0, "f1\n", ""),
    ("print -r -- f*([-1])", 0, "f42\n", ""),
    ("print -r -- f*([2,4])", 0, "f10 f2 f20\n", ""),
    ("print -r -- f*([-3,-1])", 0, "f20 f30 f42\n", ""),
    ("print -r -- f*([3,1])", 0, "\n", ""),
    ("print -r -- f*([9])", 0, "\n", ""),
    ("print -r -- f*(On[1,2])", 0, "f42 f30\n", ""),
    ("print -r -- f*(Y20on)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("print -r -- f*(Y20On)", 0, "f42 f30 f20 f2 f10 f1\n", ""),
    ("print -r -- f*(P:pre:)", 0, "pre f1 pre f10 pre f2 pre f20 pre f30 pre f42\n", ""),
    ("print -r -- f*(^P:post:)", 0, "f1 post f10 post f2 post f20 post f30 post f42 post\n", ""),
    ("print -r -- f*(P{a}^P[b])", 0, "a f1 b a f10 b a f2 b a f20 b a f30 b a f42 b\n", ""),
    ("print -r -- f*(P:one:P:two:)", 0, "one two f1 one two f10 one two f2 one two f20 one two f30 one two f42\n", ""),
    ("print -r -- f*(e:'[[ $REPLY == f1* ]]':)", 0, "f1 f10\n", ""),
    ("print -r -- f*(^e:'[[ $REPLY == f1* ]]':)", 0, "f2 f20 f30 f42\n", ""),
    ("print -r -- f*(e:'REPLY=X$REPLY':)", 0, "Xf1 Xf10 Xf2 Xf20 Xf30 Xf42\n", ""),
    ("print -r -- f*(oe:'REPLY=${#REPLY}':on)", 0, "f1 f2 f10 f20 f30 f42\n", ""),
    ("print -r -- f*(Oe:'REPLY=${#REPLY}':on)", 0, "f10 f20 f30 f42 f1 f2\n", ""),
    ("a=( f*(Y2) ); print $#a", 0, "2\n", ""),
    ("a=( f*(oN) ); print $#a", 0, "6\n", ""),
    ("a=( f*(ON) ); print $#a", 0, "6\n", ""),
    ("pick() { [[ $REPLY == f2 ]] }; print -r -- f*(+pick)", 0, "f2\n", ""),
    ("key() { REPLY=${#REPLY} }; print -r -- f*(O+key,on)", 0, "f10 f20 f30 f42 f1 f2\n", ""),
    ("print -r -- f1(e:'reply=(foo bar)':)", 0, "bar foo\n", ""),
    ("print -r -- d/*(.:t)", 0, "a.txt b.rs\n", ""),
    ("print -r -- d/*(.:h)", 0, "d d\n", ""),
    ("print -r -- d/*(.:e)", 0, "rs txt\n", ""),
    ("print -r -- d/*(.:r)", 0, "d/a d/b\n", ""),
    ("print -r -- d/*(.:t:r)", 0, "a b\n", ""),
    ("print -r -- d/*(.[1,2]:t:u)", 0, "A.TXT B.RS\n", ""),
    ("print -r -- *.txt(:l)", 0, "alpha.txt beta.txt\n", ""),
    ("print -r -- *.txt(:u)", 0, "ALPHA.TXT BETA.TXT\n", ""),
    ("print -r -- d/*(.:s/txt/md/)", 0, "d/a.md d/b.rs\n", ""),
    ("print -r -- **/*.txt([2,3]:t:r)", 0, "a beta\n", ""),
    ("print -r -- d/sub/*(:h1)", 0, "d\n", ""),
    ("print -r -- d/sub/*(:t2)", 0, "sub/c.txt\n", ""),

    // Options and diagnostics
    ("setopt nullglob; print -r -- absent*", 0, "\n", ""),
    ("setopt cshnullglob; print -r -- absent* f1*", 0, "f1 f10\n", ""),
    ("setopt cshnullglob; print -r -- absent* gone*", 1, "", "zsh:1: no match\n"),
    ("setopt cshnullglob; print -r -- absent* f1", 1, "", "zsh:1: no match\n"),
    ("setopt numericglobsort; print -r -- f*", 0, "f1 f2 f10 f20 f30 f42\n", ""),
    ("setopt numericglobsort; print -r -- f*(^n)", 0, "f1 f10 f2 f20 f30 f42\n", ""),
    ("setopt globdots; print -r -- d/*", 0, "d/.dot d/a.txt d/b.rs d/sub\n", ""),
    ("setopt globdots; print -r -- d/*(^D)", 0, "d/a.txt d/b.rs d/sub\n", ""),
    ("setopt markdirs; print -r -- d/*", 0, "d/a.txt d/b.rs d/sub/\n", ""),
    ("setopt markdirs; print -r -- d/*(^M)", 0, "d/a.txt d/b.rs d/sub\n", ""),
    ("setopt listtypes; print -r -- d/*", 0, "d/a.txt d/b.rs d/sub\n", ""),
    ("unsetopt listtypes; print -r -- d/*(T)", 0, "d/a.txt  d/b.rs  d/sub/\n", ""),
    ("unsetopt nomatch; print -r -- absent*", 0, "absent*\n", ""),
    ("unsetopt badpattern; print -r -- f[", 0, "f[\n", ""),
    ("setopt badpattern; print -r -- f[", 1, "", "zsh:1: bad pattern: f[\n"),
    ("setopt nomatch; print -r -- absent*", 1, "", "zsh:1: no matches found: absent*\n"),
    ("print -r -- f*(Z)", 1, "", "zsh:1: unknown file attribute: Z\n"),
    ("print -r -- f*(Y)", 1, "", "zsh:1: number expected\n"),
    ("print -r -- f*(L)", 1, "", "zsh:1: number expected\n"),
    ("print -r -- f*(oZ)", 1, "", "zsh:1: unknown sort specifier\n"),
    ("print -r -- f*(+)", 1, "", "zsh:1: missing identifier after `+'\n"),
    ("print -r -- absent*(N)", 0, "\n", ""),
    ("setopt extendedglob nobareglobqual; print -r -- d/*(#q.)", 0, "d/a.txt d/b.rs\n", ""),
    ("setopt kshglob; print -r -- f@(1|2)", 0, "f1 f2\n", ""),
    ("setopt kshglob; print -r -- f+(1|2)", 0, "f1 f2\n", ""),
    ("setopt kshglob; print -r -- f!(1|2)", 0, "f10 f20 f30 f42\n", ""),

    // POSIX modes, ownership, links
    #[cfg(unix)]
    ("print -r -- modes/*(Nr)", 0, "modes/a modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nw)", 0, "modes/a modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nx)", 0, "modes/b modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NA)", 0, "modes/a modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NI)", 0, "modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NE)", 0, "modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NR)", 0, "modes/b modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NW)", 0, "modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NX)", 0, "modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Ns)", 0, "modes/c\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NS)", 0, "modes/c\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nt)", 0, "modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(N*)", 0, "modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(N^*)", 0, "modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(N^x)", 0, "modes/a modes/c\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nr^x)", 0, "modes/a modes/c\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Ns,t)", 0, "modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf640)", 0, "modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf=755)", 0, "modes/b\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf+100)", 0, "modes/b modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf-100)", 0, "modes/a modes/c\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf7??)", 0, "modes/b modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf:gu+w,o-rx:)", 0, "\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf:u=rw:)", 0, "modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf:a+x:)", 0, "modes/b modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf[g+w])", 0, "modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf{u+6})", 0, "modes/a modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf:o+t:)", 0, "modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf:ug+s:)", 0, "modes/c\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nf:640:)", 0, "modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(N^f+001)", 0, "modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NU)", 0, "modes/a modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NG)", 0, "modes/a modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nu0)", 0, "\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Ng0)", 0, "\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nu:root:)", 0, "\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Ng[root])", 0, "\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nu{root})", 0, "\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nd0)", 0, "\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nl3)", 0, "modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nl+1)", 0, "modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nl-2)", 0, "modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(Nolon)", 0, "modes/b modes/c modes/d modes/a\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NOlon)", 0, "modes/a modes/b modes/c modes/d\n", ""),
    #[cfg(unix)]
    ("print -r -- modes/*(NT)", 0, "modes/a  modes/b* modes/c* modes/d*\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(@)", 0, "leaf link lost\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(-/)", 0, "link\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(-.)", 0, "leaf\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(@-.)", 0, "leaf\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(-@N)", 0, "lost\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(T)", 0, "leaf@ link@ lost@\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(M)", 0, "leaf link lost\n", ""),
    #[cfg(unix)]
    ("print -r -- l*(-T)", 0, "leaf  link/ lost@\n", ""),
    #[cfg(unix)]
    ("print -r -- **/a.txt", 0, "d/a.txt\n", ""),
    #[cfg(unix)]
    ("print -r -- ***/a.txt", 0, "d/a.txt link/a.txt\n", ""),
    #[cfg(unix)]
    ("print -r -- f*(*)", 0, "f10\n", ""),
    #[cfg(unix)]
    ("print -r -- f*(T)", 0, "f1  f10* f2  f20  f30  f42 \n", ""),
    #[cfg(unix)]
    ("print -r -- hard*(ocon)", 0, "hard hard2\n", ""),
    #[cfg(unix)]
    ("print -r -- hard*(Ocon)", 0, "hard hard2\n", ""),

    // Literal runs, malformed arguments and stable ties
    ("setopt extendedglob; [[ a == a(#m)bc ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND\"", 0, "0/a/1/1\n", ""),
    ("setopt extendedglob; [[ abc == a(#m)b? ]]; print -r -- \"$?/$MATCH/$MBEGIN/$MEND\"", 0, "0/abc/1/3\n", ""),
    ("setopt extendedglob; [[ abc == a(#i)BC ]]", 0, "", ""),
    ("setopt extendedglob; [[ abc == (a(#m)bc|def) ]]", 0, "", ""),
    ("print -r -- f*(onon)", 1, "", "zsh:1: doubled sort specifier\n"),
    ("print -r -- f*(mh)", 1, "", "zsh:1: number expected\n"),
    ("print -r -- f*(l)", 1, "", "zsh:1: number expected\n"),
    ("print -r -- f*(d)", 1, "", "zsh:1: number expected\n"),
    ("print -r -- f*(o)", 1, "", "zsh:1: unknown sort specifier\n"),
    ("a=( f*(oN) ); b=( f*(oe:'REPLY=same':) ); [[ $a == $b ]]", 1, "", ""),
    ("a=( f*(oN) ); b=( f*(Y2) ); [[ $b == $a[1,2] ]]", 0, "", ""),
    ("print -r -- f*(#q.)", 1, "", "zsh:1: unknown file attribute: #\n"),

    // Recursive descent without symlinks
    ("print -r -- d/***/*.txt", 0, "d/a.txt d/sub/c.txt\n", ""),
];
