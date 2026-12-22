use super::*;
use crate::tests::{eval_at, eval_in};
use std::fs;

#[test]
fn path_dirs_searches_for_relative_commands_after_trying_the_current_directory() {
    let root = tempfile::tempdir().unwrap();
    for dir in ["nested", "search/nested"] {
        fs::create_dir_all(root.path().join(dir)).unwrap();
        let file = root.path().join(dir).join("tool.exe");
        fs::write(&file, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    fs::create_dir(root.path().join("search/deeper")).unwrap();
    let (status, out, err) = eval_at(
        r#"path=($PWD/search/deeper $PWD/search)
        setopt PATH_DIRS
        whence -pa nested/tool.exe"#,
        root.path(),
    );
    let base = String::from_utf8(word::directory_bytes(root.path())).unwrap();
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(
        out,
        format!("{base}/nested/tool.exe\n{base}/search/nested/tool.exe\n")
    );
    assert!(err.is_empty(), "{err}");

    fs::remove_file(root.path().join("nested/tool.exe")).unwrap();
    let (status, out, err) = eval_at(
        r#"path=($PWD/search/deeper $PWD/search)
        setopt PATH_DIRS
        whence -p nested/tool.exe
        whence -p ./nested/tool.exe || print dot
        whence -p ../nested/tool.exe || print dotdot
        whence -p "$PWD/nested/tool.exe" || print absolute
        unsetopt PATH_DIRS
        whence -p nested/tool.exe || print disabled"#,
        root.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(
        out,
        format!("{base}/search/nested/tool.exe\ndot\ndotdot\nabsolute\ndisabled\n")
    );
    assert!(err.is_empty(), "{err}");
}

#[test]
fn path_dirs_sources_relative_paths_without_searching_parent_relative_paths() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("search/nested")).unwrap();
    fs::create_dir(root.path().join("search/deeper")).unwrap();
    fs::write(root.path().join("search/nested/script"), "print found\n").unwrap();
    let (status, out, err) = eval_at(
        r#"path=($PWD/search/deeper $PWD/search)
        setopt PATH_DIRS
        . nested/script
        source ./nested/script
        source ../nested/script 2>/dev/null || print dotdot
        unsetopt PATH_DIRS
        source nested/script 2>/dev/null || print disabled"#,
        root.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "found\nfound\ndotdot\ndisabled\n");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn auto_name_dirs_registers_global_scalar_paths_and_updates_existing_names() {
    let root = tempfile::tempdir().unwrap();
    let mut shell = new_runtime("zsh", root.path().into(), &[]);
    shell.options.insert_id(opt!("interactive"));
    let (status, out, err) = eval_in(
        r#"setopt AUTO_NAME_DIRS
        sample=$PWD/child/
        relative=child
        hash -d
        unsetopt AUTO_NAME_DIRS
        sample=$PWD/other
        hash -d
        sample=relative
        hash -d
        setopt AUTO_NAME_DIRS
        sample=$PWD/another
        unset sample
        hash -d"#,
        shell,
    );
    let base = String::from_utf8(word::directory_bytes(root.path())).unwrap();
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, format!("sample={base}/child\nsample={base}/other\n"));
    assert!(err.is_empty(), "{err}");
}

#[test]
fn auto_name_dirs_ignores_local_bindings_even_when_they_shadow_registered_names() {
    let root = tempfile::tempdir().unwrap();
    let mut shell = new_runtime("zsh", root.path().into(), &[]);
    shell.options.insert_id(opt!("interactive"));
    let (status, out, err) = eval_in(
        r#"setopt AUTO_NAME_DIRS
        () { local local_only=$PWD/local; hash -d; }
        shared=$PWD/global
        () { local shared=$PWD/shadow; hash -d; unset shared; }
        hash -d"#,
        shell,
    );
    let base = String::from_utf8(word::directory_bytes(root.path())).unwrap();
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, format!("shared={base}/global\nshared={base}/global\n"));
    assert!(err.is_empty(), "{err}");
}
