use super::*;

#[test]
fn dirs_selects_the_shortest_name_and_reads_home_on_each_display() {
    let root = tempfile::tempdir().unwrap();
    let mut shell = new_runtime("zsh", root.path().into(), &[]);
    shell.options.insert_id(opt!("interactive"));
    let (status, out, err) = tests::eval_in(
        r#"base=$PWD
        HOME=$base/home
        hash -d same="$HOME" p="$HOME/project-area" longname="$HOME/project-area"
        dirs "$HOME" "$HOME/project-area/sub" "$base/home-other"
        dirs -p
        HOME=$HOME/project-area
        dirs -v
        dirs -l
        dirs -lp"#,
        shell,
    );
    assert_eq!(status.last, 0, "{err}");
    assert!(err.is_empty(), "{err}");
    let base = String::from_utf8(word::directory_bytes(root.path())).unwrap();
    assert_eq!(
        out,
        format!(
            "{base}\n~\n~p/sub\n{base}/home-other\n\
             0\t{base}\n1\t~same\n2\t~/sub\n3\t{base}/home-other\n\
             {base} {base}/home {base}/home/project-area/sub {base}/home-other\n\
             {base}\n{base}/home\n{base}/home/project-area/sub\n{base}/home-other\n"
        )
    );
}

#[cfg(windows)]
#[test]
fn dirs_and_pushd_match_windows_home_spellings() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("sub")).unwrap();
    let mut shell = new_runtime("zsh", root.path().into(), &[]);
    shell.options.insert_id(opt!("interactive"));
    let base = String::from_utf8(word::directory_bytes(root.path())).unwrap();
    let mut other_spelling = base.replace('/', "\\");
    if let Some(drive) = other_spelling
        .get_mut(..1)
        .filter(|_| base.as_bytes().get(1) == Some(&b':'))
    {
        if drive.as_bytes()[0].is_ascii_uppercase() {
            drive.make_ascii_lowercase();
        } else {
            drive.make_ascii_uppercase();
        }
    }
    shell
        .environment
        .set("native_base", other_spelling.as_ref());
    let (status, out, err) = tests::eval_in(
        r#"base=$PWD
        HOME=$native_base
        pushd sub
        dirs -c
        HOME=$base
        dirs "$native_base" "$native_base\sub\leaf" "$native_base-other"
        dirs -v
        dirs -lv
        hash -d s="$native_base\sub"
        dirs -p"#,
        shell,
    );
    assert_eq!(status.last, 0, "{err}");
    assert!(err.is_empty(), "{err}");
    assert_eq!(
        out,
        format!(
            "~/sub ~\n0\t~/sub\n1\t~\n2\t~/sub/leaf\n3\t{other_spelling}-other\n\
             0\t{base}/sub\n1\t{other_spelling}\n2\t{other_spelling}\\sub\\leaf\n3\t{other_spelling}-other\n\
             ~s\n~\n~s/leaf\n{other_spelling}-other\n"
        )
    );
}
