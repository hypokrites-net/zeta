use std::fs;

// The link of the fixture is a plain file on Windows.
#[cfg(unix)]
const FILES: &str = "a.txt b\n";
#[cfg(windows)]
const FILES: &str = "a.txt b ln\n";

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

#[test]
fn colon_ends_qualifier_list_and_drops_non_modifiers() {
    let dir = setup_fixture();
    let root = dir.path();
    let all = "a.txt b d e ln\n";
    let stem = "a b d e ln\n";

    for (script, want) in [
        ("print -r -- *(:t[1])", all),
        ("print -r -- *(:t@)", all),
        ("print -r -- *(:q)", all),
        ("print -r -- *(:z)", all),
        ("print -r -- *(:tz)", all),
        ("print -r -- *(:)", all),
        ("print -r -- *(::t)", all),
        ("print -r -- *(:t:)", all),
        ("setopt extendedglob; print -r -- *(:t#q.)", all),
        ("setopt extendedglob; print -r -- *(#q:t[1])", all),
        ("print -r -- *(:r[1,2])", stem),
        ("print -r -- *(:rx)", stem),
        ("print -r -- *(:rom)", stem),
        ("print -r -- *(.:t,/:u)", FILES),
        ("print -r -- *(.:t,/)", FILES),
        ("print -r -- *(:s/a/X/[1])", "X.txt b d e ln\n"),
    ] {
        let (status, out, err) = crate::tests::eval_at(script, root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, want, ""),
            "{script}"
        );
    }
}

#[test]
fn an_empty_part_between_commas_counts_only_at_the_end() {
    let dir = setup_fixture();
    let root = dir.path();
    for (script, want) in [
        ("print -r -- *(,.)", FILES),
        ("print -r -- *(on,.)", FILES),
        ("print -r -- *(/,,/)", "d e\n"),
        // At the end an empty part takes everything.
        ("print -r -- *(.,)", "a.txt b d e ln\n"),
        ("print -r -- *(/,on)", "a.txt b d e ln\n"),
        ("print -r -- *(/,:t)", "a.txt b d e ln\n"),
        ("print -r -- *(/,on,/)", "d e\n"),
    ] {
        let (status, out, err) = crate::tests::eval_at(script, root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, want, ""),
            "{script}"
        );
    }
}

#[test]
fn unsorted_glob_subscripts_and_recursive_order() {
    let dir = setup_fixture();
    let root = dir.path();
    let (status, out, err) = crate::tests::eval_at("print -r -- *(oN)", root);
    assert_eq!((status.last, err.as_str()), (0, ""));
    let order: Vec<&str> = out.trim_end().split(' ').collect();
    assert_eq!(order.len(), 5, "{out}");

    // *(oN[1]) is the last printed entry, *(oN[-1]) is the first.
    let (status, out1, err) = crate::tests::eval_at("print -r -- *(oN[1])", root);
    assert_eq!(
        (status.last, out1.trim_end(), err.as_str()),
        (0, order[4], "")
    );
    let (status, out_last, err) = crate::tests::eval_at("print -r -- *(oN[-1])", root);
    assert_eq!(
        (status.last, out_last.trim_end(), err.as_str()),
        (0, order[0], "")
    );
    // *(oN[2,3]) counts from the end while preserving printed order.
    let want_slice = format!("{} {}\n", order[2], order[3]);
    let (status, out_slice, err) = crate::tests::eval_at("print -r -- *(oN[2,3])", root);
    assert_eq!(
        (status.last, out_slice.as_str(), err.as_str()),
        (0, want_slice.as_str(), "")
    );

    // In **/*(oN), a directory's own names come before its subdirectories' names.
    let (status, out_rec, err) = crate::tests::eval_at("print -r -- **/*(oN)", root);
    assert_eq!((status.last, err.as_str()), (0, ""));
    let rec: Vec<&str> = out_rec.trim_end().split(' ').collect();
    assert_eq!(rec.len(), 7, "{out_rec}");
    assert_eq!(&rec[..5], order.as_slice(), "{out_rec}");
    assert!(rec[5..].contains(&"d/f1"), "{out_rec}");
    assert!(rec[5..].contains(&"d/g"), "{out_rec}");
}

#[test]
fn extendedglob_repeated_directories() {
    let dir = setup_fixture();
    let root = dir.path();

    for (script, want) in [
        (
            "setopt extendedglob; print -r -- (d/)#*",
            "a.txt b d d/f1 d/g e ln\n",
        ),
        ("setopt extendedglob; print -r -- (d/)#f1", "d/f1\n"),
        ("setopt extendedglob; print -r -- (d/)##*", "d/f1 d/g\n"),
        ("setopt extendedglob; print -r -- (*/)#f*", "d/f1\n"),
        ("setopt extendedglob; print -r -- (d/)#", "d/\n"),
        ("setopt extendedglob; print -r -- (d/)##", "d/\n"),
        (
            "setopt extendedglob; print -r -- (./)#a.txt",
            "./a.txt a.txt\n",
        ),
        ("setopt extendedglob; print -r -- (./)##a.txt", "./a.txt\n"),
        ("setopt extendedglob; print -r -- (q/)##f*(N) z", "z\n"),
        ("setopt extendedglob; print -r -- (d*/)##*", "d/f1 d/g\n"),
        (
            "setopt extendedglob; print -r -- (d|e/)#*",
            "a.txt b d d/f1 d/g e ln\n",
        ),
    ] {
        let (status, out, err) = crate::tests::eval_at(script, root);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, want, ""),
            "{script}"
        );
    }

    let (status, out, err) =
        crate::tests::eval_at("setopt extendedglob; print -r -- (../)#a.txt", root);
    assert_eq!((status.last, err.as_str()), (0, ""));
    let first = out.trim_end().split(' ').next().unwrap_or("");
    assert_eq!(first, "a.txt", "{out}");

    for (script, want_err) in [
        (
            "setopt extendedglob; print -r -- (d/|e/)#*",
            "bad pattern: (d/|e/)#*",
        ),
        ("print -r -- (d/)#*", "bad pattern: (d/)#*"),
    ] {
        let (status, out, err) = crate::tests::eval_at(script, root);
        assert_eq!(status.last, 1, "{script}: out={out:?} err={err:?}");
        assert!(err.contains(want_err), "{script}: err={err:?}");
    }
}
