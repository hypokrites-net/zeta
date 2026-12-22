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

#[test]
fn hide_follows_redeclarations_of_plain_and_shadowing_locals() {
    for name in ["ordinary", "SHLVL"] {
        for (flags, assignment, listing, kind) in [
            ("", "=8", "NAME=8", "scalar-local-hide"),
            ("+h", "", "NAME=7", "scalar-local"),
            ("-i", "=7", "-i NAME=7", "integer-local"),
            ("-hi", "=7", "-i NAME=7", "integer-local-hide"),
            ("-F", "=7", "-F NAME=7.0000000000", "float-local"),
            ("-E", "=7", "-E NAME=7.000000000e+00", "float-local"),
            ("-a", "=(x)", "-a NAME=( x )", "array-local"),
            ("-A", "=(k v)", "-A NAME=( [k]=v )", "association-local"),
        ] {
            expect(
                &format!(
                    "f() {{ local -h {name}=7; typeset {flags} {name}{assignment}; \
                     typeset -p {name}; print ${{(t){name}}}; }}; f"
                ),
                0,
                &format!("typeset {}\n{kind}\n", listing.replace("NAME", name)),
            );
        }
    }
}

#[test]
fn hide_tracks_numeric_and_collection_types() {
    for (initial, next, kind) in [
        ("-hi x=7", "-i", "integer-hide"),
        ("-hi x=7", "+i", "scalar"),
        ("-hi x=7", "-F", "float"),
        ("-hF x=7", "-F", "float-hide"),
        ("-hF x=7", "+F", "scalar"),
        ("-hF x=7", "-i", "integer"),
        ("-hE x=7", "-E", "float-hide"),
        ("-hE x=7", "+E", "scalar"),
        ("-hE x=7", "-i", "integer"),
        ("-ha x=(one)", "-a", "array-hide"),
        ("-hA x=(k v)", "-A", "association-hide"),
    ] {
        expect(
            &format!("typeset {initial}; typeset {next} x; print ${{(t)x}}"),
            0,
            &format!("{kind}\n"),
        );
    }
}

#[test]
fn seconds_can_replace_but_not_drop_its_numeric_attribute() {
    expect(
        "typeset -F +i SECONDS; print ${(t)SECONDS}; \
         typeset -i +F SECONDS; print ${(t)SECONDS}",
        0,
        "float-special\ninteger-special\n",
    );
    let (status, out, err) = eval("typeset -E SECONDS; typeset +E SECONDS; print continued");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "zsh:typeset:1: SECONDS: can't change type of a special parameter\n"
    );
}

#[test]
fn history_size_inherits_the_outer_value_unless_hidden() {
    expect(
        "HISTSIZE=41; f() { local HISTSIZE; print $HISTSIZE; }; \
         g() { local -h HISTSIZE=7; HISTSIZE=abc; print $HISTSIZE; }; \
         f; g; print $HISTSIZE",
        0,
        "41\nabc\n41\n",
    );
    expect(
        "setopt warnnestedvar; HISTSIZE=41; f() { HISTSIZE=42; }; f; print $HISTSIZE",
        0,
        "42\n",
    );
}

#[test]
fn numeric_specials_reject_ties() {
    for name in ["HISTSIZE", "PPID"] {
        let source = format!("typeset -T {name} fields; print continued");
        let (status, out, err) = eval(&source);
        assert_eq!((status.last, out.as_str()), (1, ""), "{source}");
        assert_eq!(
            err,
            format!("zsh:typeset:1: {name}: can't change type of a special parameter\n"),
            "{source}"
        );
    }
}

#[test]
fn integer_declaration_changes_the_array_assignment_diagnostic() {
    for (flags, suffix) in [("-i", ""), ("-a", " special")] {
        let source = format!("typeset {flags} HOME=(a); print continued");
        let (status, out, err) = eval(&source);
        assert_eq!((status.last, out.as_str()), (1, ""), "{source}");
        assert_eq!(
            err,
            format!("zsh:typeset:1: HOME: can't assign array value to non-array{suffix}\n"),
            "{source}"
        );
    }
}

#[test]
fn changing_seconds_format_preserves_fractional_time() {
    expect(
        "typeset -F SECONDS=42.5; typeset -i SECONDS; typeset -F SECONDS; \
         (( SECONDS > 42.4 )); print $?",
        0,
        "0\n",
    );
}

#[test]
fn a_local_numeric_special_is_set_even_after_unset() {
    expect(
        "unset SHLVL; f() { local SHLVL; print ${+SHLVL} ${(t)SHLVL}; }; f",
        0,
        "1 integer-local-special\n",
    );
}
