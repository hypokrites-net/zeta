use super::{eval, expect};

fn rejects_type_change(name: &str, flags: &str) {
    let source = format!("typeset {flags} {name}; print continued");
    let (status, out, err) = eval(&source);
    assert_eq!((status.last, out.as_str()), (1, ""), "{source}");
    assert_eq!(
        err,
        format!("zsh:typeset:1: {name}: can't change type of a special parameter\n"),
        "{source}"
    );
}

#[test]
fn integer_specials_cannot_lose_their_type() {
    for name in [
        "SHLVL",
        "HISTSIZE",
        "SAVEHIST",
        "RANDOM",
        "FUNCNEST",
        "ERRNO",
        "OPTIND",
        "UID",
        "SECONDS",
        "EUID",
        "GID",
        "EGID",
        "TTYIDLE",
        "LINENO",
        "HISTCMD",
        "PPID",
        "COLUMNS",
        "LINES",
        "ARGC",
        "status",
        "ZSH_SUBSHELL",
        "TRY_BLOCK_ERROR",
        "TRY_BLOCK_INTERRUPT",
        "ZLE_RPROMPT_INDENT",
    ] {
        rejects_type_change(name, "+i");
    }
}

#[test]
fn scalar_specials_cannot_change_type() {
    for name in [
        "HOME",
        "TERM",
        "PS1",
        "IFS",
        "PATH",
        "WORDCHARS",
        "HISTCHARS",
        "USERNAME",
        "OPTARG",
        "NULLCMD",
    ] {
        for flags in ["-a", "-A", "-F", "-i"] {
            rejects_type_change(name, flags);
        }
    }
}

#[test]
fn ordinary_integer_settings_can_become_scalars() {
    for name in ["KEYTIMEOUT", "LISTMAX", "MAILCHECK"] {
        expect(
            &format!("typeset -i {name}=7; typeset +i {name}; print ${{(t){name}}}"),
            0,
            "scalar\n",
        );
    }
}

#[test]
fn seconds_can_change_numeric_type_but_cannot_become_a_scalar() {
    rejects_type_change("SECONDS", "-Fi");
    expect(
        "typeset -F SECONDS; print ${(t)SECONDS}; typeset -i SECONDS; print ${(t)SECONDS}",
        0,
        "float-special\ninteger-special\n",
    );
    let (status, out, err) = eval("typeset -F SECONDS; typeset +F SECONDS; print continued");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "zsh:typeset:1: SECONDS: can't change type of a special parameter\n"
    );
}

#[test]
fn a_global_special_cannot_be_detached_by_setting_hide() {
    let (status, out, err) = eval("typeset -h SHLVL; typeset +i SHLVL; print continued");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "zsh:typeset:1: SHLVL: can't change parameter attribute\n"
    );
}

#[test]
fn a_local_integer_special_keeps_its_type() {
    let (status, out, err) = eval("f() { local SHLVL; print ${(t)SHLVL}; typeset +i SHLVL; }; f");
    assert_eq!((status.last, out.as_str()), (1, "integer-local-special\n"));
    assert_eq!(
        err,
        "f:typeset: SHLVL: can't change type of a special parameter\n"
    );
}

#[test]
fn expansion_reports_hide_for_both_special_and_ordinary_locals() {
    expect(
        "f() { local -h PATH=inner ordinary=inner; g; }; \
         g() { print -r -- \"${(t)PATH} ${(t)ordinary}\"; }; \
         f; print -r -- \"${(t)PATH} [${(t)ordinary}]\"",
        0,
        "scalar-local-hide scalar-local-hide\nscalar-tied-export-special []\n",
    );
    expect(
        "f() { local -h ordinary=inner; typeset +h ordinary; print ${(t)ordinary}; }; f",
        0,
        "scalar-local\n",
    );
}

#[test]
fn a_hidden_special_can_change_type_like_an_ordinary_local() {
    expect(
        "f() { local -h SHLVL=inner; print ${(t)SHLVL}; \
         typeset -i SHLVL=7; print ${(t)SHLVL}; typeset +i SHLVL; print ${(t)SHLVL}; }; \
         f; print ${(t)SHLVL}",
        0,
        "scalar-local-hide\ninteger-local\nscalar-local\ninteger-export-special\n",
    );
    expect(
        "f() { local -h HISTSIZE=inner; print \"$HISTSIZE ${(t)HISTSIZE}\"; }; \
         f; print ${(t)HISTSIZE}",
        0,
        "inner scalar-local-hide\ninteger-special\n",
    );
}
