//! Registration for the stat and zstat builtins. The metadata reader in
//! services.rs uses Unix stat fields directly. Windows exposes no POSIX
//! permission bits or uid/gid, so it approximates mode from type and the
//! read-only bit and maps identities through the platform layer. Creation
//! time stands in for ctime. Stable portable metadata lacks device, inode,
//! rdev and link count (0, 0, 0 and 1), and allocation is estimated in
//! 512-byte units with a nominal 4096-byte I/O block.

pub(super) const NAME: &str = "zsh/stat";
pub(super) const FEATURES: &[&str] = &["b:stat", "b:zstat"];

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;
    use std::fs;

    #[test]
    fn explicit_autoload_exposes_only_the_requested_builtin() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("sample"), b"abc").unwrap();
        let (status, out, err) = eval_at(
            r#"zmodload zsh/parameter
            zmodload -ab zsh/stat zstat
            print "${builtins[zstat]}:${+builtins[stat]}"
            zstat +si sample
            print "${builtins[zstat]}""#,
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "undefined:0\n3\ndefined\n");
    }

    #[test]
    fn formatted_mtime_uses_the_file_timestamp() {
        use std::time::{Duration, UNIX_EPOCH};

        let dir = tempfile::tempdir().unwrap();
        let file = fs::File::create(dir.path().join("sample")).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
        drop(file);
        let (status, out, err) = eval_at(
            "zmodload zsh/stat; stat -rgF '%F %T' +mtime sample",
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "1700000000 (2023-11-14 22:13:20)\n");
    }

    #[cfg(unix)]
    #[test]
    fn lstat_reports_the_link_instead_of_its_target() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("sample"), b"abc").unwrap();
        std::os::unix::fs::symlink("sample", dir.path().join("alias")).unwrap();
        let (status, out, err) = eval_at(
            "zmodload zsh/stat; stat +size alias; zstat -L +link alias",
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "3\nsample\n");
    }

    #[test]
    fn aliases_share_file_and_descriptor_output() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("sample"), b"abc").unwrap();
        fs::write(dir.path().join("empty"), b"").unwrap();
        let (status, out, err) = eval_at(
            r#"zmodload zsh/stat
            zmodload zsh/system
            sysopen -r -u fd sample
            stat -f $fd +size
            zstat -nLH fields +size sample
            print "${fields[name]}:${fields[size]}"
            stat -NA sizes +size sample empty
            print "${(j:,:)sizes}"
            zstat -ors +mode sample
            stat -t +size empty"#,
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert!(out.starts_with("3\nsample:3\n3,0\n0100"), "{out}");
        assert!(out.contains(" (-rw"), "{out}");
        assert!(out.ends_with(")\nsize\t0\n"), "{out}");
    }
}
