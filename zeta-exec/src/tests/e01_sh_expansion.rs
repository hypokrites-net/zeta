use crate::tests::eval_at;
use std::fs;
use tempfile::tempdir;

fn expect(source: &str, expected: &str) {
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(source, dir.path());
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, expected, ""));
}

#[test]
fn sh_file_expansion_resolves_source_before_braces_and_parameters() {
    let dir = tempdir().unwrap();
    let tool = dir
        .path()
        .join(format!("tool{}", std::env::consts::EXE_SUFFIX));
    fs::write(&tool, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let (status, out, err) = eval_at(
        r#"
        path=("$PWD")
        literal='=tool'
        resolved==tool
        unsetopt nomatch
        setopt shfileexpansion
        print -r -- =tool ={tool,} ${~literal}
        unsetopt shfileexpansion
        print -r -- =tool ={tool,} ${~literal}
        print -r -- "$resolved"
        "#,
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(err, "");
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_ne!(lines[2], "=tool");
    assert_eq!(lines[0], format!("{} =tool = =tool", lines[2]));
    assert_eq!(lines[1], format!("{0} {0} = {0}", lines[2]));
}

#[test]
fn sh_file_expansion_still_allows_globs_from_split_parameters() {
    expect(
        r#"
        emulate -L sh
        HOME=home
        v='~/one ~/two'
        : > sample
        pattern='sam*'
        print -l -- ~/literal $v $pattern
        "#,
        "home/literal\n~/one\n~/two\nsample\n",
    );
}

#[test]
fn magic_equals_expands_assignment_like_arguments() {
    expect(
        r#"
        HOME=home
        v='a b'
        setopt magicequalsubst shwordsplit
        print -rl -- script=~ 'quoted head'=~ paths=~:~ 'quoted=~' split=$(print 'a  b')
        setopt kshtypeset
        print -rl -- split=$(print 'a  b') param=$v $v
        unsetopt magicequalsubst
        print -rl -- script=~ split=$(print 'a  b')
        "#,
        "script=home\nquoted head=home\npaths=home:home\nquoted=~\nsplit=a\nb\n\
         split=a  b\nparam=a b\na\nb\nscript=~\nsplit=a\nb\n",
    );
}

#[test]
fn sh_glob_changes_substituted_patterns() {
    expect(
        r#"
        group='a(b|c)' range='a<1-10>' wildcard='a?'
        setopt shglob globsubst
        [[ 'a(b|c)' = ${~group} && ab != ${~group} ]] && print group-literal
        [[ 'a<1-10>' = $range && a9 != $range ]] && print range-literal
        [[ ab = $wildcard ]] && print wildcard
        unsetopt shglob
        [[ ab = ${~group} && a9 = $range ]] && print active
        "#,
        "group-literal\nrange-literal\nwildcard\nactive\n",
    );
}

#[test]
fn nounset_rejects_pattern_operators_on_an_unset_parameter() {
    let dir = tempdir().unwrap();
    for expression in ["${missing#x}", "${missing%x}", "${missing/x/y}"] {
        let (status, out, err) = eval_at(
            &format!("unset missing; setopt nounset; print {expression}"),
            dir.path(),
        );
        assert_eq!(status.last, 1, "{expression}");
        assert!(out.is_empty(), "{out}");
        assert!(err.contains("missing: parameter not set"), "{err}");
    }
    expect(
        r#"
        unset missing
        print -r -- "left${missing#x}right"
        setopt nounset
        print -r -- ${missing:-fallback}
        empty=
        print -r -- "left${empty/x/y}right"
        "#,
        "leftright\nfallback\nleftright\n",
    );
}
