use crate::tests;
use std::fs;
use std::path::Path;
use tempfile::tempdir;

fn eval_at(source: &str, cwd: &Path) -> (i32, String, String) {
    let (status, out, err) = tests::eval_at(source, cwd);
    (status.last, out, err)
}

#[cfg(unix)]
#[test]
fn directory_listing_and_search_are_independent() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = tempdir().unwrap();
    for (name, mode) in [("closed", 0o000), ("listed", 0o400), ("searchable", 0o100)] {
        let path = dir.path().join(name);
        fs::create_dir_all(path.join("nested")).unwrap();
        fs::write(path.join("leaf"), "").unwrap();
        fs::write(path.join("nested/leaf"), "").unwrap();
        symlink(name, dir.path().join(format!("link-{name}"))).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    let directories = eval_at("print -rl -- */; print -rl -- *(-/)", dir.path());
    let unprivileged = fs::read_dir(dir.path().join("closed")).is_err();
    let children = eval_at(
        "print -rl -- */*(N); print '='; print -rl -- */leaf(N); print '='; print -rl -- */nested/*(N)",
        dir.path(),
    );
    let qualified = eval_at("print -rl -- listed/*(N.)", dir.path());
    for name in ["closed", "listed", "searchable"] {
        fs::set_permissions(dir.path().join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }

    assert_eq!(
        directories,
        (
            0,
            concat!(
                "closed/\nlink-closed/\nlink-listed/\nlink-searchable/\nlisted/\nsearchable/\n",
                "closed\nlink-closed\nlink-listed\nlink-searchable\nlisted\nsearchable\n"
            )
            .into(),
            String::new(),
        )
    );
    if unprivileged {
        assert_eq!(
            children,
            (
                0,
                concat!(
                    "link-listed/leaf\nlink-listed/nested\nlisted/leaf\nlisted/nested\n",
                    "=\nlink-searchable/leaf\nsearchable/leaf\n",
                    "=\nlink-searchable/nested/leaf\nsearchable/nested/leaf\n"
                )
                .into(),
                String::new(),
            )
        );
        assert_eq!(qualified, (0, "\n".into(), String::new()));
    }
}

#[test]
fn eval_qualifier_preserves_delimiter_quoting_and_expands_its_command() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("sample"), "").unwrap();
    let result = eval_at(
        r#"setopt extendedglob
        s='*'
        print -r -- sampl?(#qe*"reply=( \* )"*)
        print -r -- sampl?(#qe"*reply=( \$s )*")
        print -r -- sampl?(#qe("reply=( \* )"))
        print -r -- sampl?(#qe[reply=( \\\* )])
        print -r -- sampl?(#qe:REPLY=\*:)"#,
        dir.path(),
    );
    assert_eq!(result, (0, "*\n*\n*\n*\n*\n".into(), String::new()));
}

#[test]
fn eval_qualifier_reports_the_first_matching_delimiter() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("sample"), "").unwrap();
    for (spec, unknown) in [
        (r#""(reply=( \* ))""#, ")"),
        (r"(reply=( \\\* ))", ")"),
        (r#""*reply=( \* )*""#, " "),
    ] {
        let result = eval_at(
            &format!("setopt extendedglob; print -r -- sampl?(#qe{spec})"),
            dir.path(),
        );
        assert_ne!(result.0, 0, "{spec}");
        assert!(
            result
                .2
                .contains(&format!("unknown file attribute: {unknown}")),
            "{result:?}"
        );
    }
}

#[test]
fn parameter_star_enables_extended_matching_for_that_expansion() {
    let dir = tempdir().unwrap();
    let result = eval_at(
        r#"unsetopt extendedglob
        letters=(A B)
        print -r -- ${(*)letters/(#b)(?)/-${(L)match[1]} ${match[1]}}
        print -r -- ${options[extendedglob]}"#,
        dir.path(),
    );
    assert_eq!(result, (0, "-a A -b B\noff\n".into(), String::new()));
}
