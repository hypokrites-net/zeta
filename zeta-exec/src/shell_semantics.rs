use super::{eval, expect};

#[test]
fn failed_builtin_is_not_timed_as_an_external_job() {
    for name in ["missing_cmd", "other_missing"] {
        let (status, out, err) = eval(&format!(
            "TIMEFMT=%J; time builtin $(print {name}) $(print argument >&2)"
        ));
        assert_eq!(status.last, 1);
        assert!(out.is_empty());
        assert!(err.starts_with("argument\n"), "{err}");
        assert!(
            err.ends_with(&format!("no such builtin: {name}\nshell\nchildren\n")),
            "{err}"
        );
    }
}

#[test]
fn time_uses_the_command_resolved_after_substitution() {
    for (command, argument, expected) in [
        ("print", "$(print first)", "first\n"),
        ("readback", "<(print second)", "second\n"),
    ] {
        let (status, out, err) = eval(&format!(
            "TIMEFMT=%J; readback() {{ print -r -- $(<$1); }}; time $(print {command}) {argument}"
        ));
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, expected);
        assert_eq!(err, "shell\nchildren\n");
    }
}

#[test]
fn time_external_keeps_process_substitution_alive_through_dispatch() {
    // An empty search path forces external lookup to the in-process handler.
    // Read the expanded argument there while the command still owns the spool.
    for (name, value) in [("consume_a", 17), ("consume_b", 43)] {
        let job = format!("$(print {name}) <(print $(({value} * 3)))");
        let (status, out, err) = eval(&format!(
            "path=(); TIMEFMT=%J; command_not_found_handler() {{ print -r -- $1 $(<$2); }}; time {job}"
        ));
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, format!("{name} {}\n", value * 3));
        assert_eq!(err, format!("{job}\n"));
    }
}

#[test]
fn time_missing_external_reports_argument_substitution_before_failure() {
    for (setup, command, name, marker) in [
        ("", "absent_a", "absent_a", "first"),
        ("shadow() { :; };", "command shadow", "shadow", "second"),
    ] {
        let job = format!("{command} $(print {marker} >&2)");
        let (status, out, err) = eval(&format!("path=(); TIMEFMT=%J; {setup} time {job}"));
        assert_eq!(status.last, 127);
        assert!(out.is_empty());
        assert_eq!(
            err,
            format!("{marker}\nzsh:1: command not found: {name}\n{job}\n")
        );
    }
}

#[test]
fn incomplete_utf8_only_matches_a_truncated_final_sequence() {
    expect(
        r#"for v in $'\xe3' $'\xe3\x83' $'\xe3\x83\x9b' $'\x80' $'\xe3x'; do [[ $v == [[:INCOMPLETE:]]* ]]; print -n $?; [[ $v == [[:INVALID:]]* ]]; print -n $?; [[ $v == [[:INCOMPLETE:]][[:INVALID:]] ]]; print $?; done"#,
        0,
        "011\n010\n111\n101\n101\n",
    );
}

#[test]
fn substituted_pattern_preserves_paired_trailing_backslashes() {
    expect(
        r#"p='\\*\\'; setopt globsubst nonomatch; [[ \\foo\\ = $p ]]; print $?; [[ \\\\ = $p ]]; print $?"#,
        0,
        "0\n0\n",
    );
}

#[test]
fn search_subscripts_select_assignment_endpoints() {
    expect(
        "a=(alpha beta gamma beta); a[(r)b*,(R)b*]=(x y); print $a; a[(R)missing,(r)missing]=(ok yes); print $a; a[(r)y*]=last; print $a",
        0,
        "alpha x y\nok yes\nok last\n",
    );
}

#[test]
fn character_number_uses_the_active_character_locale() {
    expect(
        r#"unset LC_ALL LC_CTYPE
        export LANG=C
        [[ ${(#):-0x80} = $'\x80' ]] && echo OK
        [[ ${(#):-321} = A ]] && echo truncated
        LC_CTYPE=C.UTF-8
        [[ ${(#X):-0xe9} = $'\xc3\xa9' && ${(#):-0xe9} != $'\xe9' ]] && echo unicode
        LC_ALL=POSIX
        [[ ${(#):-0xe9} = $'\xe9' ]] && echo posix
        unsetopt multibyte
        [[ ${(#X):-0xe9} = $'\xe9' ]] && echo single"#,
        0,
        "OK\ntruncated\nunicode\nposix\nsingle\n",
    );
}

#[test]
fn strict_character_number_rejects_unrepresentable_array_elements() {
    let (status, out, err) = eval("LC_ALL=C; a=(65 233); print ${(#X)a}");
    assert_eq!(status.last, 1);
    assert_eq!(out, "");
    assert!(err.contains("character not in range"), "{err}");
}

#[test]
fn malformed_octets_are_distinct_from_unicode_scalars() {
    expect(
        r#"[[ $'\xcc' != $'\u00cc' ]]; print $?; [[ $'\xcc' != [$'\u00cc'] ]]; print $?; [[ $'\xcc' = [$'\xcc'] ]]; print $?; [[ $'\xcc\u00cc' = ?? ]]; print $?"#,
        0,
        "0\n0\n0\n0\n",
    );
}

#[test]
fn autoload_reports_the_source_before_and_after_loading() {
    expect(
        r#"zmodload zsh/parameter; print "print ok" >myfn; autoload $PWD/myfn; print ${functions_source[myfn]:t}; myfn; print ${functions_source[myfn]:t}; foo(){ :; }; print X${functions_source[foo]}X; print ${(t)functions_source}"#,
        0,
        "myfn\nok\nmyfn\nXzshX\nassociation-readonly-hide-hideval-special\n",
    );
}

#[test]
fn unset_hidden_locals_are_absent_from_pattern_listings() {
    expect(
        "outer=ok; f() { typeset -h +g -m 'out*'; unset -m 'out*'; typeset +m 'out*'; }; f; print $outer",
        0,
        "ok\n",
    );
}

#[test]
fn hidden_local_argv_and_path_unset_by_pattern_leave_the_caller_alone() {
    // B02typeset stress00: -h +g -m makes argv and path hidden locals too.
    expect(
        "PATH=/a:/b; f() { typeset -h +g -m 'argv' 'pa*'; typeset +m argv path; print $#; unset -m argv 'pa*'; typeset +m argv path; print $# $+argv $PATH; }; f x y; print $PATH $#path",
        0,
        "local hide argv\nlocal hide path\n2\n2 0 /a:/b\n/a:/b 2\n",
    );
}

#[test]
fn hiding_both_halves_of_path_restores_the_outer_value() {
    expect(
        // Restore order across one scope is unspecified, so repeat the calls.
        "PATH=/a:/b; f() { typeset -h PATH path; unset PATH path; }; repeat 20 f; print $PATH $#path; g() { typeset -h path PATH; unset path PATH; }; repeat 20 g; print $PATH $path",
        0,
        "/a:/b 2\n/a:/b /a /b\n",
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
    assert!(err.contains("Not a directory: link/sub"), "{err}");
}

#[test]
fn empty_spec_consumes_option_terminator() {
    expect(
        "zmodload zsh/zutil; () { zparseopts -D -F - -; print -r -- $@; } - foo",
        0,
        "foo\n",
    );
}

#[test]
fn fractional_seconds_follow_the_declared_precision() {
    expect(
        "typeset -F 6 SECONDS=3.25; print $(( SECONDS > 3.2 && SECONDS < 4 )) ${SECONDS%.*}",
        0,
        "1 3\n",
    );
}

#[test]
fn manual_search_path_reties_after_unset() {
    expect(
        "unset manpath; print $+MANPATH; manpath=(one two); print $MANPATH; unset MANPATH; print $+manpath; MANPATH=a:b; print $manpath",
        0,
        "0\none:two\n0\na b\n",
    );
}

#[test]
fn upscope_assignment_cannot_create_a_hidden_referent() {
    expect(
        "f() { local absent; typeset -nu ptr=absent; ptr=bad && print wrong; print ${ptr:-missing}; }; f; print $+absent",
        0,
        "missing\n0\n",
    );
}

#[test]
fn namespace_reference_keys_in_ksh() {
    expect(
        "f() { .ns.arr=(a b c); typeset -n .ns.ptr=.ns.arr; emulate -L ksh; print ${!.ns.ptr} ${(!).ns.ptr} ${!.ns.ptr[2]} ${(k).ns.ptr[2]}; }; f",
        0,
        "a .ns.arr 2 2\n",
    );
}

#[test]
fn module_dependencies_load_and_can_be_removed() {
    expect(
        "zmodload -d zsh/example zsh/datetime; zmodload -d zsh/datetime zsh/example; zmodload -s zsh/example; print $?; zmodload -e zsh/datetime; print $?",
        0,
        "1\n1\n",
    );
    expect(
        "zmodload -d zsh/example zsh/datetime; zmodload zsh/example; zmodload -e zsh/datetime; print $?; zmodload -ud zsh/example; zmodload -u zsh/datetime; print $?",
        0,
        "0\n0\n",
    );
}

#[test]
fn brace_aliases_in_substitution() {
    expect(
        r#"setopt ignoreclosebraces
alias begin='{' finish='};'
eval 'v=$({ begin print value; finish}) && print $v'"#,
        0,
        "value\n",
    );
}

#[test]
fn nested_escaped_quotes_in_keys() {
    expect(
        r#"typeset -A m
typeset -g "m[one\"two\"three]"=plain
typeset -g 'm[one\"two\"three]'=ok
print -R -- "$m[one\"two\"three]"
print -R -- "$m[$m[(i)one\"two\"three]]"
print -R -- $m[one\"two\"three]
print -R -- $m[(i)one\"two\"three]
print -R -- $m[$m[(i)one\"two\"three]]"#,
        0,
        "-- plain\n-- plain\n-- ok\n-- one\\\"two\\\"three\n-- ok\n",
    );
}

#[test]
fn eval_keeps_the_call_site_for_file_traces() {
    expect(
        "zmodload zsh/parameter; f(){ print $funcfiletrace[1] $functrace[1]; }\neval 'f\nf'",
        0,
        "zsh:2 (eval):1\nzsh:3 (eval):2\n",
    );
}
#[test]
fn equal_file_times_count_as_new() {
    let dir = tempfile::tempdir().unwrap();
    let file = std::fs::File::create(dir.path().join("stamp")).unwrap();
    let now = std::time::SystemTime::now();
    file.set_times(
        std::fs::FileTimes::new()
            .set_accessed(now)
            .set_modified(now),
    )
    .unwrap();
    assert_eq!(super::eval_at("[[ -N stamp ]]", dir.path()).0.last, 0);
}
#[test]
fn c_locale_diagnoses_unrepresentable_escapes() {
    let (status, out, err) =
        eval(r#"LC_ALL=C; print -r -- $'a\u00e9b'; LC_ALL=C.UTF-8; print -r -- $'\u00e9'"#);
    assert_eq!(status.last, 1);
    assert_eq!(out, "");
    assert!(err.contains("character not in range"));
}
#[test]
fn autoload_parse_diagnostic_uses_function_and_eof_line() {
    let (_, _, err) = eval("print 'if true; then' >badfn; fpath=(.); autoload badfn; eval badfn");
    assert!(err.starts_with("badfn:2: parse error"), "{err}");
}
#[test]
fn interactive_reserved_alias_is_expanded_before_parse() {
    use super::super::{InputResult, Interactive};
    let dir = tempfile::tempdir().unwrap();
    let fds = (0..3)
        .map(|i| {
            (
                i,
                Some(std::sync::Arc::new(crate::tests::tempfile().unwrap())),
            )
        })
        .collect();
    let mut s = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    s.submit(b"alias \\{=print\n", false).unwrap();
    assert!(matches!(
        s.submit(b"{ value\n", false).unwrap(),
        InputResult::Complete
    ));
}

#[test]
fn repeated_exclusive_lock_keeps_other_descriptors_locked() {
    expect(
        "zmodload zsh/system; : >data; zsystem flock -f a -t 0 data && zsystem flock -f b -i 0.0000001 -t 0 data || exit 1; zsystem flock -u $a; zsystem flock -r -t 0 data; print $?; zsystem flock -u $b; zsystem flock -r -t 0 data",
        0,
        "2\n",
    );
}

#[test]
fn source_reports_damaged_digest_and_runs_plain_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("demo"), "print working\n").unwrap();
    assert_eq!(super::eval_at("zcompile demo", root).0.last, 0);
    let path = root.join("demo.zwc");
    let mut bytes = std::fs::read(&path).unwrap();
    let i = bytes.windows(7).position(|s| s == b"working").unwrap();
    bytes[i] = b'X';
    std::fs::write(path, bytes).unwrap();
    let (status, out, err) = super::eval_at("source ./demo", root);
    assert_eq!((status.last, out.as_str()), (0, "working\n"));
    assert!(err.contains("demo.zwc: invalid description: demo"), "{err}");
}

#[test]
fn startup_installs_the_mode_and_traces_from_the_first_command() {
    use super::super::{Interactive, StartupOptions};
    use std::io::{Read, Seek};
    let dir = tempfile::tempdir().unwrap();
    let fds = (0..3)
        .map(|i| {
            (
                i,
                Some(std::sync::Arc::new(crate::tests::tempfile().unwrap())),
            )
        })
        .collect();
    let mut s = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    StartupOptions {
        emulation: Some("ksh"),
        xtrace: true,
        monitor: true,
    }
    .apply(&mut s.shell, &s.fds)
    .unwrap();
    assert_eq!(s.shell.emulation, "ksh");
    assert!(s.shell.options.contains("xtrace"));
    assert!(s.shell.options.contains("monitor"));
    // The source-tracing prompt uses zsh's default PROMPT_PERCENT.
    StartupOptions {
        emulation: Some("zsh"),
        xtrace: true,
        ..Default::default()
    }
    .apply(&mut s.shell, &s.fds)
    .unwrap();
    s.shell
        .evaluate(b"PS4='+%x:%I> '\nprint hello", "./trace", &s.fds)
        .unwrap();
    let mut file = s.fds[&2].as_deref().unwrap();
    file.rewind().unwrap();
    let mut trace = String::new();
    file.read_to_string(&mut trace).unwrap();
    assert!(trace.contains("+./trace:2> print hello"), "{trace}");
}

#[test]
fn unhidden_module_special_stays_readonly_when_made_local() {
    let (status, stdout, stderr) = eval(
        "zmodload zsh/datetime; typeset +h EPOCHSECONDS; print ${(t)EPOCHSECONDS}\nf() {\n  local EPOCHSECONDS=x\n  print after\n}\nf",
    );
    assert_eq!(
        (status.last, stdout.as_str()),
        (1, "integer-readonly-hideval-special\n")
    );
    assert!(
        stderr.ends_with("f:1: read-only variable: EPOCHSECONDS\n"),
        "{stderr}"
    );
}

#[test]
fn rehidden_or_reloaded_module_special_can_be_made_local() {
    expect(
        "zmodload zsh/datetime; f() { local EPOCHSECONDS=x; print $EPOCHSECONDS; }
        typeset +h EPOCHSECONDS; typeset -h EPOCHSECONDS; print ${(t)EPOCHSECONDS}; f
        typeset +h EPOCHSECONDS; zmodload -u zsh/datetime; zmodload zsh/datetime; f",
        0,
        "integer-readonly-hide-hideval-special\nx\nx\n",
    );
}
