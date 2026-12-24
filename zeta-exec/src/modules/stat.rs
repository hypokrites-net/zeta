// Follows zsh Src/Modules/stat.c. Peter Stephenson's notice applies.
// See THIRD-PARTY-NOTICES.md.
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
        assert!(out.ends_with(")\nsize 0\n"), "{out}");
    }

    #[test]
    fn zstat_pads_full_listing_and_uses_single_space_for_named_element() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("f"), b"").unwrap();
        let (status, out, err) = eval_at(
            r#"zmodload zsh/stat
            mode=$(zstat +mode f)
            print -r -- "size:$(zstat -t +size f)"
            print -r -- "mode:$(zstat -t +mode f)"
            print -r -- "mode:mode $mode"
            print -r -- "named:$(zstat -nt +size f)"
            zstat -H h f
            zstat -A a -t +size f
            print -r -- "hash:${#h}:${h[size]}:arr:${#a}:${a[1]}:${a[2]}""#,
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 5, "{out}");
        assert_eq!(lines[0], "size:size 0");
        assert_eq!(lines[1], lines[2], "{out}");
        assert_eq!(lines[3], "named:f size 0");
        assert_eq!(lines[4], "hash:14:0:arr:2:size:0");

        let (status, out, err) = eval_at("zmodload zsh/stat; zstat f", dir.path());
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert!(!out.contains('\t'), "{out}");
        let lines: Vec<&str> = out.lines().collect();
        let names = [
            "device", "inode", "mode", "nlink", "uid", "gid", "rdev", "size", "atime", "mtime",
            "ctime", "blksize", "blocks", "link",
        ];
        assert_eq!(lines.len(), names.len(), "{out}");
        for (line, name) in lines.iter().zip(names) {
            let prefix = format!("{name:<8}");
            assert!(line.starts_with(&prefix), "expected {prefix:?} in {line:?}");
        }
        assert_eq!(lines[7], "size    0");
        assert_eq!(lines[13], "link    ");
    }

    #[test]
    fn zstat_plus_link_inspects_symlink_without_dash_l() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("d")).unwrap();

        let (status, out, err) = eval_at("zmodload zsh/stat; zstat +link d", dir.path());
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "\n");

        let link_path = dir.path().join("l");
        #[cfg(unix)]
        let link_created = std::os::unix::fs::symlink("d", &link_path).is_ok();
        #[cfg(windows)]
        let link_created = std::os::windows::fs::symlink_dir("d", &link_path).is_ok();
        if link_created {
            let (status, out, err) = eval_at(
                r#"zmodload zsh/stat
                print -r -- "link:$(zstat +link l)"
                print -r -- "llink:$(zstat -L +link l)"
                zstat -H followed l
                zstat -A followed_arr l
                zstat -L -H raw l
                zstat -H only_link +link l
                zstat -A only_link_arr +link l
                print -r -- "hash:<${followed[link]}>:<${raw[link]}>:${only_link[link]}"
                print -r -- "arr:<${followed_arr[14]}>:${only_link_arr[1]}""#,
                dir.path(),
            );
            assert_eq!((status.last, err.as_str()), (0, ""));
            assert_eq!(out, "link:d\nllink:d\nhash:<>:<d>:d\narr:<>:d\n");

            let (status, out, err) = eval_at("zmodload zsh/stat; zstat -L l", dir.path());
            assert_eq!((status.last, err.as_str()), (0, ""));
            assert!(out.ends_with("\nlink    d\n"), "{out}");
        }
    }
}
