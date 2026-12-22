use crate::tests::eval_at;
use std::fs;
use tempfile::tempdir;

#[test]
fn missing_explicit_definition_reports_the_call_site_without_searching_fpath() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("ready"), "print unexpected").unwrap();
    let (status, out, err) = eval_at(
        "eval 'fpath=(.)\nautoload -Uz $PWD/other/ready\nready'",
        dir.path(),
    );
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(err, "(eval):3: ready: function definition file not found\n");
}

#[test]
fn autoload_x_missing_from_fpath_names_the_function_once() {
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        "eval 'fpath=(.)\nlookup() { autoload -XUz; }\nlookup'",
        dir.path(),
    );
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(
        err,
        "(eval):1: lookup: function definition file not found\n"
    );
}

#[test]
fn autoload_x_wrong_directory_reports_the_implicit_eval() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("other")).unwrap();
    fs::write(dir.path().join("lookup"), "print unexpected").unwrap();
    let (status, out, err) = eval_at(
        "fpath=(.)\nlookup() {\n  :\n  autoload -XUz $PWD/other\n}\nlookup",
        dir.path(),
    );
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(
        err,
        "(eval):1: lookup: function definition file not found\n"
    );
}

#[cfg(unix)]
#[test]
fn unreadable_candidate_is_skipped_before_reading_the_definition() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().unwrap();
    let file = dir.path().join("locked");
    fs::write(&file, "print unexpected").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&file).is_ok() {
        return;
    }
    let (status, out, err) = eval_at("autoload $PWD/locked; locked", dir.path());
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(err, "zsh:1: locked: function definition file not found\n");
}
