use crate::tests::eval;
use std::fs;
use tempfile::tempdir;

#[test]
fn funcnest_zero_names_the_function_and_suggests_increasing_the_limit() {
    let (status, out, err) = eval("\nFUNCNEST=0\nfn() { true; }\nfn");

    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(
        err,
        "fn:4: maximum nested function level reached; increase FUNCNEST?\n"
    );
}

#[test]
fn whence_verbose_reports_the_source_of_a_loaded_autoload() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("oops"),
        "oops(){}\nninjas-earring(){}\noops \"$@\"\n",
    )
    .unwrap();

    let (_, out, err) =
        crate::tests::eval_at("fpath=(.); autoload oops; oops; whence -v oops", dir.path());

    assert!(err.is_empty(), "{err}");
    assert!(out.starts_with("oops is a shell function from "), "{out}");
    assert!(
        out.ends_with("/oops\n") || out.ends_with("\\oops\n"),
        "{out}"
    );
}
