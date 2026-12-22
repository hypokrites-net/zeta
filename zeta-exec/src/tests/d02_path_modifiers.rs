use crate::{platform, tests::eval_at, word};
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_dir as symlink;
use std::{fs, path::Path};

fn check(root: &Path, source: &str, expected: &str) {
    let (status, out, err) = eval_at(source, root);
    assert_eq!((status.last, err.as_str()), (0, ""), "{source}");
    let cwd = String::from_utf8(word::directory_bytes(root)).unwrap();
    assert_eq!(out, expected.replace("$cwd", &cwd), "{source}");
}

#[test]
fn logical_paths_clamp_at_root_and_allow_missing_components() {
    let dir = tempfile::tempdir().unwrap();
    let root = platform::physical_directory(dir.path()).unwrap();
    check(
        &root,
        "x=/absent/../../; y=./missing//child/../name; print -r -- ${x:a} ${x:A} ${y:a} ${y:A}",
        "/ / $cwd/missing/name $cwd/missing/name\n",
    );
    check(
        &root,
        r#"x=; print "<${x:a}><${x:A}><${x:P}>""#,
        "<><><$cwd>\n",
    );
}

#[test]
fn physical_paths_keep_the_unresolved_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let root = platform::physical_directory(dir.path()).unwrap();
    check(
        &root,
        "x=./missing//../file/; print -r -- ${x:P} ${${:-/a-b=c}:P}",
        "$cwd/missing//../file/ /a-b=c\n",
    );
}

#[test]
fn oversized_component_survives_physical_resolution() {
    let dir = tempfile::tempdir().unwrap();
    check(
        dir.path(),
        r#"x="/${(l:16000:: :):-}"; print ${#${x:P}}"#,
        "16001\n",
    );
}

fn link(root: &Path, target: impl AsRef<Path>, name: &str) -> bool {
    match symlink(target, root.join(name)) {
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(1314) => false,
        result => {
            result.unwrap();
            true
        }
    }
}

#[test]
fn parent_and_symlink_resolution_order_depends_on_modifier() {
    let dir = tempfile::tempdir().unwrap();
    let root = platform::physical_directory(dir.path()).unwrap();
    fs::create_dir_all(root.join("outer/inner")).unwrap();
    if !link(&root, Path::new("outer").join("inner"), "shortcut") {
        return;
    }
    check(
        &root,
        "print -r -- short*(:a) short*(:A) short*(:P)",
        "$cwd/shortcut $cwd/outer/inner $cwd/outer/inner\n",
    );
    check(
        &root,
        "x=shortcut/..; print -r -- ${x:A} ${x:P}",
        "$cwd $cwd/outer\n",
    );
    check(
        &root,
        "x=shortcut/../missing; y=shortcut/file; print -r -- ${x:P} ${y:A}",
        "$cwd/outer/missing $cwd/outer/inner/file\n",
    );
}

#[test]
fn loops_preserve_the_unresolvable_link_and_any_tail() {
    let dir = tempfile::tempdir().unwrap();
    let root = platform::physical_directory(dir.path()).unwrap();
    if !link(&root, "cycle", "cycle") {
        return;
    }
    link(&root, "cycle", "alias");
    link(&root, "second", "first");
    link(&root, "first", "second");
    for name in ["cycle", "alias", "first"] {
        check(
            &root,
            &format!("x={name}; y={name}/a/b; print -r -- ${{x:P}} ${{y:P}}"),
            &format!("$cwd/{name} $cwd/{name}/a/b\n"),
        );
    }
}

#[test]
fn glob_heads_and_tails_consume_decimal_counts() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("a/b/c")).unwrap();
    fs::write(dir.path().join("a/b/c/item"), []).unwrap();
    check(
        dir.path(),
        "p=a/b/c/item; print $p(:h0) $p(:h2) $p(:h10) $p(:t0) $p(:t2) $p(:t10) a/b/c/*(:h3:t2)",
        "a/b/c a/b a/b/c/item item c/item a/b/c/item b/c\n",
    );
}
