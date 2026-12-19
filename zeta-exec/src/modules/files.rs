//! Registration for the filesystem operations implemented in crate::files.
//! Plain and prefixed names are separate features of zsh/files.
pub(super) const NAME: &str = "zsh/files";
pub(super) const FEATURES: &[&str] = &[
    "b:chgrp",
    "b:chmod",
    "b:chown",
    "b:ln",
    "b:mkdir",
    "b:mv",
    "b:rm",
    "b:rmdir",
    "b:sync",
    "b:zf_chgrp",
    "b:zf_chmod",
    "b:zf_chown",
    "b:zf_ln",
    "b:zf_mkdir",
    "b:zf_mv",
    "b:zf_rm",
    "b:zf_rmdir",
    "b:zf_sync",
];

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;

    #[test]
    fn prefixed_commands_require_their_feature() {
        let dir = tempfile::tempdir().unwrap();
        for setup in [
            "",
            "zmodload -F zsh/files b:zf_rmdir",
            "zmodload zsh/files && zmodload -u zsh/files",
        ] {
            let (status, out, err) = eval_at(
                &format!(
                    "zmodload zsh/parameter\n{setup}\nprint ${{+builtins[zf_mkdir]}}\nbuiltin zf_mkdir box"
                ),
                dir.path(),
            );
            assert_eq!(status.last, 1, "{setup}: {err}");
            assert_eq!(out, "0\n", "{setup}");
            assert!(
                err.trim_end().ends_with("no such builtin: zf_mkdir"),
                "{setup}: {err}"
            );
            assert!(!dir.path().join("box").exists());
        }
    }

    #[test]
    fn prefixed_commands_leave_plain_names_unloaded() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            r#"zmodload zsh/parameter
            zmodload -F zsh/files b:zf_mkdir
            print "${builtins[zf_mkdir]}:${+builtins[mkdir]}"
            builtin zf_mkdir -pm700 one/two
            print "${+builtins[mkdir]}"
            zmodload -u zsh/files
            zmodload zsh/files
            print "${builtins[mkdir]}"
            builtin rmdir one/two
            builtin zf_rmdir one"#,
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "defined:0\n0\ndefined\n");
        assert!(!dir.path().join("one").exists());
    }

    #[test]
    fn prefixed_operations_and_prompts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("source"), b"data").unwrap();
        std::fs::write(root.join("answer"), b"n\n").unwrap();
        let (status, _, err) = eval_at(
            "zmodload zsh/files && builtin zf_mkdir box && builtin zf_ln source box/item && builtin zf_mv box/item box/new && builtin zf_rm -i box/new < answer",
            root,
        );
        assert_eq!(status.last, 0, "{err}");
        assert!(err.contains("rm: remove"), "{err}");
        assert_eq!(std::fs::read(root.join("box/new")).unwrap(), b"data");
        let (status, _, err) = eval_at(
            "zmodload zsh/files && builtin zf_rm -rf box missing && builtin zf_sync",
            root,
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert!(!root.join("box").exists());
        assert!(root.join("source").is_file());
    }

    #[test]
    fn argument_errors_identify_the_invoked_builtin() {
        let dir = tempfile::tempdir().unwrap();
        for (cmd, message) in [
            (
                "zf_mkdir -m 888 bad",
                "zsh:zf_mkdir:1: invalid mode `888'\n",
            ),
            ("zf_rm -x file", "zsh:zf_rm:1: bad option: -x\n"),
            ("zf_mv source", "zsh:zf_mv:1: not enough arguments\n"),
            ("zf_sync file", "zsh:zf_sync:1: too many arguments\n"),
        ] {
            let (status, _, err) =
                eval_at(&format!("zmodload zsh/files && builtin {cmd}"), dir.path());
            assert_eq!(status.last, 1, "{cmd}");
            assert_eq!(err, message, "{cmd}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn permissions_and_link_ownership_use_current_ids() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("item");
        std::fs::write(&file, b"data").unwrap();
        let (status, _, err) = eval_at(
            &format!(
                "zmodload zsh/files && builtin zf_chmod 600 item && builtin zf_ln -s item link && builtin zf_chown -h {} link && builtin zf_chgrp -h {} link",
                crate::platform::identity("EUID"),
                crate::platform::identity("EGID")
            ),
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            std::fs::read_link(dir.path().join("link")).unwrap(),
            std::path::Path::new("item")
        );
    }
}
