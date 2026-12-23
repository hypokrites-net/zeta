use crate::tests::eval;

#[test]
fn zsh_readonly_lists_reusable_declarations() {
    let (_, out, err) = eval("readonly example=value unassigned; readonly -p");
    assert_eq!(err, "");
    assert_eq!(out, "typeset -r example=value\ntypeset -r unassigned=''\n");
}

#[test]
fn posix_readonly_keeps_uninitialized_bindings_unset() {
    let (status, out, err) = eval(
        "setopt posixbuiltins; f() { readonly missing; }; f; typeset -gr missing; \
         print ${+missing}; readonly -p; missing=value",
    );
    assert_eq!(status.last, 1);
    assert_eq!(out, "0\nreadonly missing\n");
    assert!(err.ends_with("read-only variable: missing\n"), "{err}");
}

#[test]
fn posix_listing_uses_builtin_syntax_and_explicit_array_selection() {
    let (_, out, err) = eval(
        r#"f() {
            local -rax zeta_array=(two)
            local -rAx zeta_hash=(three three)
            local -rx zeta_scalar=one
            export -p
            readonly -p
            emulate -L sh
            export -p
            readonly -p
            export -ap
            readonly -ap
        }
        f"#,
    );
    assert_eq!(err, "");
    let out = out
        .lines()
        .filter(|line| line.contains(" zeta_"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        out,
        "local -arx zeta_array=( two )\nlocal -Arx zeta_hash=( [three]=three )\nlocal -rx zeta_scalar=one\n\
         local -arx zeta_array=( two )\nlocal -Arx zeta_hash=( [three]=three )\nlocal -rx zeta_scalar=one\n\
         export zeta_scalar=one\nreadonly zeta_scalar=one\n\
         export zeta_array=( two )\nexport zeta_scalar=one\n\
         readonly zeta_array=( two )\nreadonly zeta_scalar=one"
    );
}

#[test]
fn posix_explicit_export_operands_are_applied() {
    let (_, out, err) = eval(
        "MANPATH=manual; emulate sh; readonly MANPATH; \
         export -p MANPATH; typeset -p MANPATH; readonly -p",
    );
    assert_eq!(err, "");
    assert_eq!(
        out,
        "export -rT MANPATH manpath=( manual )\nreadonly MANPATH=manual\n"
    );
}

#[test]
fn special_ties_list_both_views_and_preserve_uniqueness() {
    let (_, out, err) = eval(
        "manpath=(one one two); typeset -UT MANPATH manpath; export MANPATH; \
         typeset -p manpath MANPATH; print ${(t)manpath} ${(t)MANPATH}; \
         print -r -- $MANPATH",
    );
    assert_eq!(err, "");
    assert_eq!(
        out,
        "typeset -aUT MANPATH manpath=( one two )\nexport -UT MANPATH manpath=( one two )\n\
         array-tied-unique-special scalar-tied-export-unique-special\none:two\n"
    );
}

#[test]
fn special_ties_reject_a_different_separator() {
    let (_, out, err) = eval("MANPATH=one:two; typeset -T MANPATH manpath +; print $? $MANPATH");
    assert_eq!(out, "1 one:two\n");
    assert!(
        err.ends_with("cannot change the join character of special tied parameters\n"),
        "{err}"
    );
}

#[test]
fn retying_updates_both_sides_and_can_split_the_scalar_again() {
    let (_, out, err) = eval(
        "typeset -T PAIR pair=(one two one); typeset -UuT PAIR pair +; \
         print -r -- \"$PAIR\" $pair; \
         typeset -T OTHER other=(); OTHER=one+two; typeset -T OTHER other +; \
         print -r -- $other",
    );
    assert_eq!(err, "");
    assert_eq!(out, "ONE+TWO one two\none two\n");
}

#[test]
fn readonly_tie_rejects_an_array_initializer() {
    let (status, out, err) = eval("readonly -T SCALAR items=(one two)");
    assert_eq!(status.last, 1);
    assert_eq!(out, "");
    assert!(err.ends_with("read-only variable: items\n"), "{err}");
}

#[test]
fn uid_failure_prevents_command_dispatch() {
    let (status, out, err) = eval("UID=$UID print same; UID=-1 print lost; print lost too");
    assert_eq!((status.last, out.as_str()), (1, "same\n"));
    assert_eq!(err, "zsh:1: failed to change user ID: invalid argument\n");
}

#[test]
fn indirect_lookup_uses_the_name_without_case_conversion() {
    let (_, out, err) = eval(
        "typeset -u up=lower; typeset -l down=UPPER; lower=one UPPER=two; \
         print -r -- $up $down ${(P)up} ${(P)down}",
    );
    assert_eq!(err, "");
    assert_eq!(out, "LOWER upper one two\n");
}

#[test]
fn typeset_shows_local_attributes_and_hides_marked_values() {
    let (_, out, err) = eval(
        "f() { integer zeta_count=9; float -H zeta_number=1; typeset -t zeta_tag=''; \
         typeset; typeset +; }; f",
    );
    assert_eq!(err, "");
    let lines: Vec<_> = out.lines().filter(|line| line.contains(" zeta_")).collect();
    assert_eq!(
        lines,
        [
            "integer local zeta_count=9",
            "float local zeta_number",
            "local tagged zeta_tag=''",
            "integer local zeta_count",
            "float local zeta_number",
            "local tagged zeta_tag"
        ]
    );
}

#[test]
fn compact_anonymous_function_reports_tie_error_on_its_line() {
    let (_, _, err) = eval("(){\n  typeset -h path\n  typeset -T PATH path=(one)\n}");
    assert_eq!(
        err,
        "(anon):typeset:2: PATH special parameter can only be tied to special parameter path\n"
    );
}

#[test]
fn declaration_rejects_a_literal_brace_operand() {
    let (status, _, err) = eval("typeset good= {bad}");
    assert_eq!(status.last, 1);
    assert!(err.starts_with("zsh:typeset:"), "{err}");
    assert!(err.ends_with("not valid in this context: {bad}\n"), "{err}");
}

#[test]
fn disabling_the_builtin_keeps_the_reserved_declaration() {
    let (_, out, err) = eval(
        "disable typeset; f() { typeset example=value; print $example; }; \
         f; print ${example-unset}",
    );
    assert_eq!(err, "");
    assert_eq!(out, "value\nunset\n");
}

#[test]
fn redeclaring_an_unset_local_starts_with_fresh_attributes() {
    let (_, out, err) = eval(
        "f() { local -h zeta_tag=old; local -ha zeta_array=(old); \
         unset zeta_tag zeta_array; declare -t zeta_tag; declare -Ha zeta_array; \
         typeset; }; f",
    );
    assert_eq!(err, "");
    let lines: Vec<_> = out.lines().filter(|line| line.contains(" zeta_")).collect();
    assert_eq!(
        lines,
        ["array local zeta_array", "local tagged zeta_tag=''"]
    );
}

#[test]
fn pattern_listings_include_the_manpath_array() {
    let (_, out, err) = eval("MANPATH=manual; typeset -m 'manpat?'; typeset +m 'manpat?'");
    assert_eq!(err, "");
    assert_eq!(out, "manpath=( manual )\narray tied MANPATH manpath\n");
}

#[test]
fn export_listing_includes_inherited_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = crate::new_runtime("zsh", dir.path().to_owned(), &[]);
    state
        .environment
        .set("ZETA_INHERITED", "inherited".as_ref());
    let (_, out, err) = crate::tests::eval_in("export -p; setopt posixbuiltins; export -p", state);
    assert_eq!(err, "");
    let lines: Vec<_> = out
        .lines()
        .filter(|line| line.contains(" ZETA_INHERITED="))
        .collect();
    assert_eq!(lines, ["export ZETA_INHERITED=inherited"; 2]);
}
