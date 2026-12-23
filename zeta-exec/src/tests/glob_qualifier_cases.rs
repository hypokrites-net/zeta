use std::fs;

fn setup_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a.txt"), b"").unwrap();
    fs::write(root.join("b"), b"").unwrap();
    fs::create_dir(root.join("d")).unwrap();
    fs::write(root.join("d/f1"), b"").unwrap();
    fs::create_dir(root.join("d/g")).unwrap();
    fs::create_dir(root.join("e")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("b", root.join("ln")).unwrap();
    #[cfg(windows)]
    fs::write(root.join("ln"), b"").unwrap();
    dir
}

#[test]
fn repeat_after_bare_star_is_bad_pattern() {
    let dir = setup_fixture();
    let root = dir.path();

    for (script, want_err) in [
        ("setopt extendedglob; print *(#c1)", "bad pattern: *(#c1)"),
        (
            "setopt extendedglob; print *(#c0,1)",
            "bad pattern: *(#c0,1)",
        ),
        (
            "setopt extendedglob; v=ab; print -r -- ${v/*(#c1)/x}",
            "bad pattern: *(#c1)",
        ),
    ] {
        let (status, out, err) = crate::tests::eval_at(script, root);
        assert_eq!(status.last, 1, "{script}: out={out:?} err={err:?}");
        assert!(err.contains(want_err), "{script}: err={err:?}");
    }

    for (pat, want_err) in [
        ("*(#c2)", "bad pattern: *(#c2)"),
        ("a*(#c1)", "bad pattern: a*(#c1)"),
        ("*#", "bad pattern: *#"),
        ("*##", "bad pattern: *##"),
    ] {
        let script = format!("setopt extendedglob; [[ ab = {pat} ]]; print $? after");
        let (status, out, err) = crate::tests::eval_at(&script, root);
        // An error in a condition ends the script.
        assert_eq!(status.last, 2, "{script}: out={out:?} err={err:?}");
        assert_eq!(out, "", "{script}: err={err:?}");
        assert!(err.contains(want_err), "{script}: err={err:?}");
    }

    let script = "setopt extendedglob; case ab in *(#c1)) print y;; *) print n;; esac";
    let (status, out, err) = crate::tests::eval_at(script, root);
    assert_eq!(out, "", "{script}: status={} err={err:?}", status.last);
    assert!(err.contains("bad pattern: *(#c1)"), "{script}: err={err:?}");

    // Non-bare-star repeats continue to work.
    for script in [
        "setopt extendedglob; [[ ab = (*)(#c1) ]]",
        "setopt extendedglob; [[ a = ?(#c1) ]]",
        "setopt extendedglob; [[ 1 = <1-2>(#c1) ]]",
    ] {
        let (status, out, err) = crate::tests::eval_at(script, root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "", ""),
            "{script}"
        );
    }
}
