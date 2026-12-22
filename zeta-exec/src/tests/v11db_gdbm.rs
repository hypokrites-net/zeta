use crate::tests::eval_at;

#[cfg(windows)]
#[test]
fn database_replaces_snapshot_while_a_reader_holds_it_open() {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let dir = tempfile::tempdir().unwrap();
    let db = Database {
        path: dir.path().join("store"),
        readonly: false,
    };
    let entry =
        |value: &[u8]| Data::association(BTreeMap::from([(b"key".to_vec(), value.to_vec())]));
    let old = entry(b"old");
    let new = entry(b"new");
    db.write(&old).unwrap();
    let expected = std::fs::read(&db.path).unwrap();
    let mut reader = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(&db.path)
        .unwrap();
    db.write(&new).unwrap();
    assert_eq!(db.read().unwrap(), new);
    let mut snapshot = Vec::new();
    reader.read_to_end(&mut snapshot).unwrap();
    assert_eq!(snapshot, expected);
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn database_builtins_follow_named_reference_to_hidden_local() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "zmodload zsh/db/gdbm; typeset -A base; f() { local -A base; typeset -n rbase=base; ztie -d db/gdbm -f store rbase; rbase[key]=value; zgdbmpath rbase; print $REPLY; zuntie rbase; print ${+base}; }; f",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert!(out.trim_end().ends_with("store\n0"), "{out}");
    assert!(err.is_empty(), "{err}");
}
