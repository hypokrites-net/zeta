use super::{eval, expect};

#[test]
fn unset_hidden_locals_are_absent_from_pattern_listings() {
    expect(
        "outer=ok; f() { typeset -h +g -m 'out*'; unset -m 'out*'; typeset +m 'out*'; }; f; print $outer",
        0,
        "ok\n",
    );
}

#[test]
fn builtin_declarations_split_unquoted_substitutions_by_option() {
    expect(
        r#"disable -r typeset
eval 'unsetopt kshtypeset; typeset a=$(print first second); print $a $+second; setopt kshtypeset; typeset b=$(print third fourth); print $b $+fourth'"#,
        0,
        "first 1\nthird fourth 0\n",
    );
}

#[test]
fn declaration_registers_undefined_functions() {
    expect(
        "fpath=(.); print 'print loaded' >loadme; typeset -fu loadme; loadme",
        0,
        "loaded\n",
    );
}

#[test]
fn private_declarations_hide_specials() {
    expect(
        "zmodload zsh/param/private; f() { private item=1; typeset +m item; }; f",
        0,
        "local hide item\n",
    );
}

#[test]
fn module_clock_regains_attributes_after_local_shadow() {
    expect(
        "zmodload zsh/datetime; f() { local EPOCHSECONDS=x; print ${(t)EPOCHSECONDS}; }; f; print ${(t)EPOCHSECONDS}",
        0,
        "scalar-local\ninteger-readonly-hide-hideval-special\n",
    );
}

#[test]
fn database_attributes_follow_tie() {
    expect(
        "zmodload zsh/db/gdbm; ztie -d db/gdbm -f store items; print ${(t)items}; zuntie items",
        0,
        "association-special\n",
    );
}

#[test]
fn declarations_escape_embedded_nuls() {
    expect(
        r"printf -v data 'a\0b'; typeset -p data",
        0,
        "typeset data=$'a\\C-@b'\n",
    );
}

#[test]
fn style_listing_escapes_controls() {
    expect(
        r"zmodload zsh/zutil; zstyle 'ctx' $'x\0y' value; zstyle -L",
        0,
        "zstyle ctx $'x\\C-@y' value\n",
    );
}

#[test]
fn pattern_lists_follow_operator_table_order() {
    expect(
        r"disable -p; disable -p '@(' '*' '(' '[' '|' '\!(' '#'; disable -p; enable -p; enable -p '|'; disable -p",
        0,
        "'|' '(' '*' '[' '#' '\\!(' '@('\n'~' '?' '<' '^' '?(' '*(' '+(' '!('\n'(' '*' '[' '#' '\\!(' '@('\n",
    );
}

#[test]
fn quoted_bang_has_an_independent_ksh_pattern_slot() {
    expect(
        r"setopt kshglob
        disable -p '!('
        [[ other = \!(word) ]] && print quoted
        disable -p '\!('
        [[ other != \!(word) ]] && print disabled
        enable -p '!('
        [[ other = !(word) ]] && print plain",
        0,
        "quoted\ndisabled\nplain\n",
    );
}

#[test]
fn time_fractions_round_without_rollover() {
    expect(
        "zmodload zsh/datetime; strftime '%3.:%.' 0 999999; strftime '%1.:%12.' 0 999999999",
        0,
        "001:001\n9:999999999\n",
    );
}

#[test]
fn arity_error_retains_expression() {
    let (_, _, err) = eval("zmodload zsh/mathfunc; print $(( atan(2,3,4) ))");
    assert!(
        err.contains("wrong number of arguments: atan(2,3,4)"),
        "{err}"
    );
}

#[test]
fn explicit_nullcmd_unset_preserves_file_substitution() {
    expect(
        "unset NULLCMD; (>out) 2>/dev/null; print $?; print ok >data; print $(<data)",
        0,
        "1\nok\n",
    );
}

#[test]
fn pipeline_exits_with_its_own_trap() {
    expect(
        "{ trap 'print done' EXIT; } | read msg; print $msg",
        0,
        "done\n",
    );
}

#[test]
fn incomplete_if_reports_keyword() {
    let (_, _, err) = eval("eval if");
    assert!(err.contains("parse error near `if'"), "{err}");
}

#[test]
fn cd_symlink_option_accepts_plain_directories() {
    expect("cd -s .", 0, "");
}

#[cfg(unix)]
#[test]
fn cd_symlink_option_rejects_intermediate_links() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("real/sub")).unwrap();
    std::os::unix::fs::symlink("real", dir.path().join("link")).unwrap();
    let (status, _, err) = super::eval_at("cd -s link/sub", dir.path());
    assert_eq!(status.last, 1);
    assert!(err.contains("not a directory: link/sub"), "{err}");
}

#[test]
fn empty_spec_consumes_option_terminator() {
    expect(
        "zmodload zsh/zutil; () { zparseopts -D -F - -; print -r -- $@; } - foo",
        0,
        "foo\n",
    );
}
