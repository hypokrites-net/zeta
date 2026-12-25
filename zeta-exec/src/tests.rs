use super::*;
use std::{
    fs,
    io::{Read, Seek},
};
use tempfile::tempdir;

#[cfg(windows)]
mod a01_precommands;
mod arithmetic_differential;
mod arithmetic_order_differential;
mod array_elements;
mod assignment_subscript_differential;
mod association_order;
mod binding_order;
#[path = "tests/builtin_differential.rs"]
mod builtin_differential;
mod builtins_differential;
mod empty_command_words;
mod expansion_leftovers_differential;
mod inshell_differential;
mod kept_words;
mod local_specials_differential;
mod nameless_nomatch_differential;
mod option_errors;
mod parameter_differential;
mod quotes_alias_readonly_differential;
mod script_reading_differential;
mod size_limits;
mod small_answers;
mod special_types;
mod unfinished_lines_differential;

#[test]
fn empty_zdotdir_skips_user_startup_files() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".zshenv"), "marker=work").unwrap();
    let mut s = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    s.shell
        .evaluate(b"HOME=.; ZDOTDIR=''; marker=initial", "test", &s.fds)
        .unwrap();
    s.shell.startup_files(&mut s.fds, dir.path()).unwrap();
    assert_eq!(s.shell.get("marker").unwrap().scalar(), b"initial");
}

#[test]
fn login_startup_order() {
    let dir = tempdir().unwrap();
    for file in ["zshenv", "zprofile", "zshrc", "zlogin", "zlogout"] {
        fs::write(
            dir.path().join(format!(".{file}")),
            format!("marker+={file}"),
        )
        .unwrap();
    }
    let etc = dir.path().join("etc");
    fs::create_dir(&etc).unwrap();
    for file in ["zshenv", "zprofile", "zshrc", "zlogin", "zlogout"] {
        fs::write(etc.join(file), format!("marker+=/{file}/")).unwrap();
    }
    let check = |login, interactive: bool, rcs, global, expected: &str| {
        let mut s = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        if !interactive {
            s.shell.options.remove_id(opt!("interactive"));
        }
        StartupOptions::default()
            .session(login, rcs, global)
            .apply(&mut s.shell, &s.fds)
            .unwrap();
        s.shell
            .evaluate(b"ZDOTDIR=.; marker=", "test", &s.fds)
            .unwrap();
        s.shell.startup_files(&mut s.fds, &etc).unwrap();
        s.shell
            .evaluate(b"marker+=body; exit 7", "test", &s.fds)
            .unwrap();
        s.shell.exit_files(&mut s.fds, &etc).unwrap();
        assert_eq!(s.shell.last, 7);
        assert_eq!(
            String::from_utf8(s.shell.get("marker").unwrap().scalar()).unwrap(),
            expected
        );
    };
    check(
        true,
        true,
        true,
        true,
        "/zshenv/zshenv/zprofile/zprofile/zshrc/zshrc/zlogin/zloginbodyzlogout/zlogout/",
    );
    check(
        true,
        false,
        true,
        true,
        "/zshenv/zshenv/zprofile/zprofile/zlogin/zloginbody",
    );
    check(false, true, true, true, "/zshenv/zshenv/zshrc/zshrcbody");
    check(true, true, false, true, "/zshenv/body");
    check(
        true,
        true,
        true,
        false,
        "/zshenv/zshenvzprofilezshrczloginbodyzlogout",
    );
    fs::write(
        dir.path().join(".zshenv"),
        "marker+=zshenv; unsetopt globalrcs",
    )
    .unwrap();
    fs::write(
        dir.path().join(".zprofile"),
        "marker+=zprofile; setopt globalrcs; ZDOTDIR=next",
    )
    .unwrap();
    fs::create_dir(dir.path().join("next")).unwrap();
    fs::write(dir.path().join("next/.zshrc"), "marker+=next; unsetopt rcs").unwrap();
    check(
        true,
        true,
        true,
        true,
        "/zshenv/zshenvzprofile/zshrc/nextbody",
    );
}

#[test]
fn login_logout_files_run_before_the_exit_trap() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".zlogout"), "marker+=zlogout").unwrap();
    let etc = dir.path().join("etc");
    fs::create_dir(&etc).unwrap();
    fs::write(etc.join("zlogout"), "marker+=/zlogout/").unwrap();
    let mut s = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    StartupOptions::default()
        .session(true, true, true)
        .apply(&mut s.shell, &s.fds)
        .unwrap();
    s.shell
        .evaluate(
            b"ZDOTDIR=.; marker=; trap 'marker+=trap:$?' EXIT; exit 3",
            "test",
            &s.fds,
        )
        .unwrap();
    s.shell.exit_files(&mut s.fds, &etc).unwrap();
    assert_eq!(s.shell.last, 3);
    assert_eq!(
        String::from_utf8(s.shell.get("marker").unwrap().scalar()).unwrap(),
        "zlogout/zlogout/trap:3"
    );
}

#[test]
fn function_copies_keep_their_tree_until_the_last_name_is_removed() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    let tree = |sh: &Shell<'_>, name: &[u8]| match &sh.functions[name].kind {
        functions::FunctionKind::Defined(d) => Arc::downgrade(d.tree().unwrap()),
        _ => panic!("expected a definition"),
    };
    sh.evaluate(b"f() { return 3; }; functions -c f g", "test", &fds)
        .unwrap();
    let original = tree(sh, b"f");
    assert!(original.ptr_eq(&tree(sh, b"g")));
    assert_eq!(sh.evaluate(b"f; f", "test", &fds).unwrap(), 3);
    assert!(original.ptr_eq(&tree(sh, b"f")));
    sh.evaluate(b"f() { return 4; }; unfunction g", "test", &fds)
        .unwrap();
    assert!(original.upgrade().is_none());
    assert_eq!(sh.evaluate(b"f", "test", &fds).unwrap(), 4);
}

#[test]
fn autoload_compiles_once_until_the_name_is_removed() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    let file = dir.path().join("sample");
    fs::write(&file, "return 3").unwrap();
    assert_eq!(
        sh.evaluate(b"fpath=(.); autoload -Uz sample; sample", "test", &fds)
            .unwrap(),
        3
    );
    fs::write(&file, "return 7").unwrap();
    assert_eq!(sh.evaluate(b"sample", "test", &fds).unwrap(), 3);
    assert_eq!(
        sh.evaluate(
            b"unfunction sample; autoload -Uz sample; sample",
            "test",
            &fds
        )
        .unwrap(),
        7
    );
}

#[test]
fn nested_scripts_reuse_the_callers_unmodified_bindings() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let shell = &mut session.shell;
    shell
        .evaluate(b"untouched=payload; f() { changed=yes; }", "setup", &fds)
        .unwrap();
    let storage = |sh: &Shell<'_>| match &sh.variables["untouched"].data {
        Data::Scalar(v) => v.as_ptr(),
        _ => unreachable!(),
    };
    let before = storage(shell);
    shell.evaluate(b"f", "test", &fds).unwrap();
    assert_eq!(before, storage(shell));
    assert_eq!(shell.get("changed").unwrap().scalar(), b"yes");
}

#[test]
fn history_scans_follow_event_order_across_decimal_boundaries() {
    // D06subscript.ztst "Associative array lookup (reverse subscripting)"
    // applied to V01zmodload's history table. Unlike ordinary associations,
    // mod_parameter.yo guarantees newest first (Src/Modules/parameter.c).
    expect(
        r#"zmodload zsh/parameter
        print -s 'pick old'
        for i in {2..8}; do print -s noise$i; done
        print -s 'pick middle'
        print -s 'pick new'
        print -s unrelated
        print -r -- ${(k)history}
        print -r -- ${history[@]}
        print -r -- ${(k)history[(R)pick *]}
        print -r -- ${(kv)history[(R)pick *]}
        print -r -- ${history[(R)pick *]}
        print -r -- ${(k)history[(r)pick *]} ${history[9]}
        print -r -- ${#history[(R)absent*]}"#,
        0,
        "10 9 8 7 6 5 4 3 2 1\n\
         pick new pick middle noise8 noise7 noise6 noise5 noise4 noise3 noise2 pick old\n\
         10 9 1\n10 pick new 9 pick middle 1 pick old\n\
         pick new pick middle pick old\n10 pick middle\n0\n",
    );
}

#[test]
fn history_pattern_selects_the_newest_matching_entry() {
    expect(
        r#"zmodload zsh/parameter; print -rs -- 'echo one'; print -rs -- 'echo two'; print -s now
        print -r -- "${history[(r)echo *]}" "${history[(r)missing]:-absent}""#,
        0,
        "echo two absent\n",
    );
}

#[test]
fn rc_path_uniqueness_and_alias_printing() {
    expect(
        "typeset -U path fpath; path=(a a b); fpath=(c c d); print $path / $fpath; alias ll='ls -lh'; alias ll",
        0,
        "a b / c d\nll='ls -lh'\n",
    );
    assert!(
        eval("print -r -- a=[]")
            .2
            .contains("no matches found: a=[]")
    );
}
#[test]
fn prompt_flag_formats_truncation_colors_dates_and_depth() {
    expect(
        "zmodload zsh/datetime; TZ=UTC; strftime '%B %-d %Z' 0; psvar=(one two); print -P '%-1v/%0v'",
        0,
        "January 1 UTC\ntwo/one\n",
    );
    expect(
        r#"a='%10<...<truncated at 10%<< %4>..>abcdef'; print -r -- ${(%)a}
        f() { a='%e %j %Uu%u %K{green}g%k'; print -r -- ${(%)a}; }; f
        a='%D{%Y-%m-%d}'; [[ ${(%)a} == [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] ]]"#,
        0,
        "...d at 10 ab..\n1 0 \x1b[4mu\x1b[24m \x1b[42mg\x1b[49m\n",
    );
}

#[cfg(windows)]
#[test]
fn windows_profile_and_login_names_supply_shell_defaults() {
    let mut env = platform::Environment::inherited();
    for key in ["HOME", "USER", "LOGNAME"] {
        env.remove(key);
    }
    env.set("USERPROFILE", r"D:\profiles\test".as_ref());
    env.set("USERNAME", "test".as_ref());
    let shell = runtime_from_environment("zsh", std::env::current_dir().unwrap(), &[], env);
    let (_, out, err) = eval_in("print -r -- $HOME $USER $LOGNAME", shell);
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("D:/profiles/test test test\n", "")
    );
}

#[cfg(windows)]
#[test]
fn a_home_with_backslashes_can_be_printed() {
    let mut env = platform::Environment::inherited();
    env.set("HOME", r"D:\profiles\cc".as_ref());
    let shell = runtime_from_environment("zsh", std::env::current_dir().unwrap(), &[], env);
    let (_, out, err) = eval_in(
        "print $HOME ~; [[ $HOME/x == $HOME/* ]] && print same",
        shell,
    );
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("D:/profiles/cc D:/profiles/cc\nsame\n", "")
    );
}

#[test]
fn zsh_exepath_names_the_running_executable() {
    let shell = runtime_from_environment(
        "zsh",
        std::env::current_dir().unwrap(),
        &[],
        platform::Environment::inherited(),
    );
    let (_, out, err) = eval_in(
        "print -r -- $ZSH_EXEPATH; ZSH_EXEPATH=x; print -r -- $ZSH_EXEPATH",
        shell,
    );
    let exe = std::env::current_exe().unwrap();
    assert!(exe.is_absolute());
    let expected = format!(
        "{}\nx\n",
        String::from_utf8(word::directory_bytes(&exe)).unwrap()
    );
    assert_eq!((out.as_str(), err.as_str()), (expected.as_str(), ""));
}

#[test]
fn terminal_dimensions_are_integers_imported_or_zero() {
    let mut env = platform::Environment::inherited();
    env.set("COLUMNS", "47".as_ref());
    env.remove("LINES");
    let shell = runtime_from_environment("zsh", std::env::current_dir().unwrap(), &[], env);
    let (_, out, err) = eval_in(
        "print $COLUMNS $LINES; LINES=3+4; COLUMNS=74; print $COLUMNS $LINES; unset LINES; print x$LINES",
        shell,
    );
    assert_eq!((out.as_str(), err.as_str()), ("47 0\n74 7\nx\n", ""));
}

#[test]
fn inherited_function_path_uses_the_native_separator() {
    let mut env = platform::Environment::inherited();
    env.remove("FPATH");
    let dirs = std::env::join_paths(["site", "functions"]).unwrap();
    env.set("fpath", &dirs);
    let shell = runtime_from_environment("zsh", std::env::current_dir().unwrap(), &[], env);
    let (_, out, err) = eval_in("print -l -- \"${fpath[@]}\"", shell);
    assert_eq!((out.as_str(), err.as_str()), ("site\nfunctions\n", ""));
}

#[test]
fn emulate_local_keeps_debug_traps_inside_the_call() {
    expect(
        "f() { emulate -L zsh; [[ -o localtraps && -o localpatterns ]] && print local; trap 'print leak' ZERR; }; f; false; :",
        0,
        "local\n",
    );
}

#[test]
fn ztie_write_through_and_reopen() {
    expect(
        r#"zmodload zsh/db/gdbm
ztie -d db/gdbm -f records first
ztie -r -d db/gdbm -f records second
first[key]='two words'
print $second[key]
first[key]+=!
first[other]=gone
unset 'first[other]'
print ${(o)zgdbm_tied}
zgdbmpath first && print ${REPLY:t}
zuntie first
zuntie -u second
print ${#zgdbm_tied} ${+first}
ztie -d db/gdbm -f records fresh
print $fresh[key] ${#fresh}"#,
        0,
        "two words\nfirst second\nrecords\n0 0\ntwo words! 1\n",
    );
}

#[test]
fn ztie_readonly_refuses_writes() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("records");
    let (status, _, err) = eval_at(
        "zmodload zsh/db/gdbm; ztie -d db/gdbm -f records db; db=(key original)",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    let before = fs::read(&path).unwrap();
    let (status, _, err) = eval_at(
        "zmodload zsh/db/gdbm; ztie -d db/gdbm -f records -r db; db[key]=changed",
        dir.path(),
    );
    assert_ne!(status.last, 0);
    assert!(err.contains("read-only"), "{err}");
    assert_eq!(fs::read(path).unwrap(), before);
    let (_, out, err) = eval_at(
        "zmodload zsh/db/gdbm; ztie -r -d db/gdbm -f records db; print $db[key]",
        dir.path(),
    );
    assert_eq!(out, "original\n", "{err}");
}

#[test]
fn pcre_builtins_preserve_pattern_and_report_offsets() {
    expect(
        r#"LC_ALL=C.UTF-8
    zmodload zsh/pcre || exit 1
    pcre_compile -aix ' a ( b ) ' && pcre_study
    pcre_match xAb || print anchored
    [[ foo -pcre-match '^f' ]]
    pcre_match -n2 -b -v hit -a parts -- éAb
    print $hit $parts $MBEGIN $MEND $mbegin $mend $ZPCRE_OP
    pcre_match bad || print $hit
    pcre_compile -ms '^a.(b)'
    pcre_match $'x\na\nb' && print $match"#,
        0,
        "anchored\nAb b 1 1 2 4\nAb\nb\n",
    );
}

#[test]
fn pcre_conditions_select_engine_and_keep_empty_groups() {
    expect(
        r#"LC_ALL=C.UTF-8
    setopt RE_MATCH_PCRE
    [[ aa =~ (a|aa)(z)? ]] && print $MATCH $#match
    [[ 'x→z' -pcre-match '(?<=x)(.)(?=z)' ]] && print $MATCH $match $MBEGIN $mend
    [[ $'a\0b' =~ $'^(.\0)' ]] && print $#MATCH
    unsetopt RE_MATCH_PCRE
    [[ aa =~ '(a|aa)' ]] && print $MATCH
    setopt bashrematch
    [[ abc -pcre-match ^a(b)c$ ]] && print $BASH_REMATCH"#,
        0,
        "a 2\n→ → 2 2\n2\naa\nabc b\n",
    );
}

#[test]
fn pcre_byte_offset_iteration() {
    expect(
        r#"LC_ALL=C.UTF-8
    zmodload zsh/pcre
    pcre_compile '\d+'
    s='é12 345'
    pcre_match -b -- $s && print $MATCH $ZPCRE_OP
    pcre_match -b -n $ZPCRE_OP[(w)2] -- $s && print $MATCH $ZPCRE_OP"#,
        0,
        "12 2 4\n345 5 8\n",
    );
}

#[test]
fn pcre_locale_and_word_subscripts() {
    expect(
        r#"setopt rematchpcre
    unset LC_ALL LC_CTYPE
    LANG=C
    [[ é =~ '^..$' ]] && print bytes
    LANG=en_US.UTF-8
    [[ é =~ '^.$' ]] && print character
    value='first  second third'
    print $value[(w)2] $value[(w)-1]"#,
        0,
        "bytes\ncharacter\nsecond third\n",
    );
}

#[test]
fn pcre_named_and_dfa() {
    expect(
        r#"zmodload zsh/pcre
    show_names() { typeset -p1 .pcre.match; }
    [[ item34 -pcre-match '(?<id>\d+)' ]] && show_names
    pcre_compile 'a(b(c)?)?'
    pcre_match -d xabc && print $match"#,
        0,
        "typeset -g -A .pcre.match=(\n  [id]=34\n)\nabc ab a\n",
    );
}

#[test]
fn pcre_unload_and_failed_compile_discard_state() {
    expect(
        r#"zmodload zsh/pcre
    pcre_compile foo
    zmodload -u zsh/pcre && zmodload zsh/pcre
    pcre_study 2>/dev/null || print unloaded
    pcre_compile foo
    pcre_compile '[' 2>/dev/null || print invalid
    pcre_match foo 2>/dev/null || print cleared"#,
        0,
        "unloaded\ninvalid\ncleared\n",
    );
}

#[test]
fn regex_uses_the_longest_match_at_the_leftmost_start() {
    let (s, out, err) = eval(
        "bad='['; [[ x =~ $bad ]] || print missed; zmodload zsh/regex && [[ a -regex-match a ]] && print match",
    );
    assert_eq!((s.last, out.as_str()), (0, "missed\nmatch\n"));
    assert!(err.contains("failed to compile regex"));
    expect(
        "x='aa zzz'; [[ $x =~ (a|aa|zzz) ]] && print $MATCH $match[1]; setopt bashrematch; [[ z =~ (x)?(z) ]] && print -l \"${BASH_REMATCH[@]}\"",
        0,
        "aa aa\nz\n\nz\n",
    );
}

#[test]
fn quoted_forced_splitting_preserves_the_empty_argument() {
    expect(
        r#"args() { print -r -- "$#/$1/$2"; }
        unset U; args "$=U" x; args "${=U}" x; args $=U x
        E=''; args "$=E" x; args $=E x
        E=(); args "$=E" x; args $=E x
        E='p q'; args "$=E" x"#,
        0,
        "2//x\n2//x\n1/x/\n2//x\n1/x/\n2//x\n1/x/\n3/p/q\n",
    );
}

#[test]
fn plugin_expansions_preserve_fields_positions_and_empty_arguments() {
    expect(
        r#"f() { print "$#/$*"; }; E=; f $=E x; unset E; f $=E x; E='p q'; f $=E x
        x=$'a\0b\0c'; print ${${(@0)x}[2]} ${(%):-%j}
        a='ab$c$'; b=(x y z); print ${a[(ib.4.)\$]} ${b[(ie)y]}
        [[ 123! =~ ^([A-Za-z_][A-Za-z0-9_]*|[0-9]+) ]] && print "$MATCH/$match[1]/$MBEGIN/$MEND"
        [[ '!' =~ ^([a-z]|[0-9]) ]] || print miss"#,
        0,
        "1/x\n1/x\n3/p q x\nb 0\n5 2\n123/123/1/3\nmiss\n",
    );
}

#[test]
fn command_table_refills_on_rehash_and_resets_explicit_hashes() {
    let dir = tempdir().unwrap();
    for name in ["first", "second"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    // A rename preserves executable permissions on both systems.
    let old = dir.path().join("second/tool.EXE");
    fs::write(&old, []).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut session =
        crate::Interactive::with_io(dir.path().to_owned(), Descriptors::new(), false).unwrap();
    let shell = &mut session.shell;
    let fds = Descriptors::new();
    let evaluate =
        |s: &mut Shell<'_>, code: &str| s.evaluate(code.as_bytes(), "test", &fds).unwrap();
    assert_eq!(
        evaluate(shell, "path=($PWD/first); [[ -z ${commands[tool.EXE]} ]]"),
        0
    );
    fs::rename(old, dir.path().join("first/tool.EXE")).unwrap();
    assert_eq!(evaluate(shell, "[[ -z ${commands[tool.EXE]} ]]"), 0);
    assert_eq!(
        evaluate(
            shell,
            "hash standalone=elsewhere && [[ ${commands[standalone]} = elsewhere ]] && hash -r && [[ -z ${commands[standalone]} ]]"
        ),
        0
    );
    assert_eq!(
        evaluate(
            shell,
            "hash standalone=elsewhere && rehash && [[ -z ${commands[standalone]} ]]"
        ),
        0
    );
    assert_eq!(
        evaluate(
            shell,
            "hash -r && [[ -n ${commands[tool.EXE]} ]] && rehash && :"
        ),
        0
    );
    assert_eq!(
        evaluate(shell, "path=($PWD/second); [[ -z ${commands[tool.EXE]} ]]"),
        0
    );
}

#[test]
fn command_hash_obeys_visibility_and_executable_filter() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("extra.txt"), []).unwrap();
    let exe = dir.path().join("sample.exe");
    fs::write(&exe, []).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut fds = Descriptors::new();
    fds.insert(1, Some(Arc::new(tempfile().unwrap())));
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    for script in [
        "path=($PWD); unsetopt hashlistall hashdirs hashexecutablesonly; hash sample.exe",
        "[[ $(hash) != *extra.txt* ]]",
        "rehash; setopt hashdirs; hash sample.exe; [[ $(hash) = *extra.txt* ]]",
        "setopt hashlistall hashexecutablesonly; rehash; [[ -z $commands[extra.txt] ]]",
        "unsetopt hashexecutablesonly; rehash; [[ -n $commands[extra.txt] ]]",
        "unsetopt hashcmds hashlistall; rehash; whence sample.exe && [[ -z $(hash) ]]",
    ] {
        assert_eq!(
            sh.evaluate(script.as_bytes(), "test", &fds).unwrap(),
            0,
            "{script}"
        );
    }
}

#[test]
#[cfg(windows)]
fn command_hash_respects_suffix_precedence_and_path_assignments() {
    let dir = tempdir().unwrap();
    for name in ["probe.exe", "probe.cmd"] {
        fs::write(dir.path().join(name), []).unwrap();
    }
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    for script in [
        "path=($PWD); PATHEXT='.EXE;.CMD'; [[ $commands[PROBE] = *.exe ]]",
        "PATHEXT='.CMD;.EXE'; [[ $commands[probe] = *.cmd ]]",
        "PATH=missing; [[ -z $commands[probe] ]]",
    ] {
        assert_eq!(
            session
                .shell
                .evaluate(script.as_bytes(), "test", &fds)
                .unwrap(),
            0,
            "{script}"
        );
    }
}

#[test]
fn rc_prompt_names_share_storage_in_both_directions() {
    expect(
        "PROMPT=P; RPROMPT=R; PROMPT2=B; PROMPT3=C; PROMPT4=D; RPROMPT2=E; print $PS1 $RPS1 $PS2 $PS3 $PS4 $RPS2; f() { local PROMPT=inner; print $PS1; }; f; print $PS1; PS1=next; print $PROMPT; unset RPROMPT; print ${+RPS1}",
        0,
        "P B C D\ninner\nP\nnext\n0\n",
    );
}

#[test]
fn right_prompt_names_keep_their_own_unset_flags() {
    expect(
        r#"print ${+RPS1} ${+RPROMPT} ${+RPS2} ${+RPROMPT2}
        RPROMPT=R; RPS2=S; print -r -- "[$RPS1][$RPROMPT2]"
        unset RPS1 RPROMPT2; print "$RPROMPT/$RPS2"
        RPS1=A; RPROMPT2=B; print "$RPROMPT/$RPS2"
        unset RPROMPT RPS2; print "${+RPS1}[$RPS1] ${+RPROMPT2}[$RPROMPT2]"
        RPS1=C; RPROMPT2=D; print -r -- "[$RPROMPT][$RPS2]""#,
        0,
        "0 0 0 0\n[][]\nR/S\nA/B\n1[] 1[]\n[][]\n",
    );
}

#[test]
fn left_prompt_names_start_set_and_unset_independently() {
    expect(
        r#"print ${+PS1} ${+PROMPT} ${+prompt} ${+PS2} ${+PROMPT2} ${+PS3} ${+PROMPT3} ${+PS4} ${+PROMPT4}
        unset PROMPT PS2 PROMPT3 PS4
        print "${+PS1}[$PS1] ${+prompt}[$prompt] ${+PROMPT2}[$PROMPT2] ${+PS3}[$PS3] ${+PROMPT4}[$PROMPT4]"
        prompt=a; PROMPT2=b; PS3=c; PROMPT4=d; print -r -- "[$PROMPT][$PS2][$PROMPT3][$PS4]"
        PROMPT=e; PS2=f; PROMPT3=g; PS4=h; print "$PS1/$prompt/$PROMPT2/$PS3/$PROMPT4""#,
        0,
        "1 1 1 1 1 1 1 1 1\n1[] 1[] 1[] 1[] 1[]\n[][][][]\ne/e/f/g/h\n",
    );
}

#[test]
fn complist_installs_keymaps_once_and_removes_them_on_unload() {
    expect(
        "zmodload zsh/complist; bindkey -M menuselect x pick; zmodload -F zsh/complist; bindkey -M menuselect x; bindkey -M listscroll ' '; zmodload -u zsh/complist; bindkey -M menuselect x 2>/dev/null",
        1,
        "\"x\" pick\n\" \" complete-word\n",
    );
}

#[test]
fn rc_options_and_aliases_follow_zsh_defaults() {
    expect(
        "print $options[flowcontrol] $options[autocd] $options[pushdignoredups]; setopt auto_cd pushd_ignore_dups; unsetopt flow_control; setopt no_hashall; print $options[flowcontrol] $options[autocd] $options[pushdignoredups] $options[hashcmds]",
        0,
        "on off off\noff on on off\n",
    );
}

#[test]
fn named_widget_queries_stop_at_the_first_missing_widget() {
    expect(
        "zle -N a; zle -N b fun; zle -l a; zle -l -L b a missing b; print $?; zle -l -L absent",
        1,
        "zle -N b fun\nzle -N a\n1\n",
    );
}

#[test]
fn parameter_module_with_no_feature_operands_exposes_live_tables() {
    expect(
        "zmodload -F zsh/datetime; zmodload -Fe zsh/datetime -p:EPOCHSECONDS; print $?; zmodload -F zsh/parameter +p:commands; print ${+commands}",
        0,
        "0\n1\n",
    );
    expect(
        "alias ll=list; f() { :; }; zmodload -F zsh/parameter; print ${+commands} ${+functions[f]} ${+aliases[ll]} ${+options[beep]} ${+parameters[PATH]}",
        0,
        "1 1 1 1 1\n",
    );
}

#[test]
fn function_listing_formats_always_and_anonymous_calls_with_arguments() {
    expect(
        r#"f() { { :; } always { function { print "$1"; } 'two words' ""; }; }; functions f"#,
        0,
        "f () {\n\t{\n\t\t:\n\t} always {\n\t\t() {\n\t\t\tprint \"$1\"\n\t\t} 'two words' \"\"\n\t}\n}\n",
    );
}

#[test]
fn nested_quoted_arrays_join_before_subscripting_and_pattern_removal() {
    expect(
        r#"a=(first second); IFS=:
        print "${${a}[5,7]}" "${${(@)a}[2]}"
        print "${${(@)a}[1,2]#?}" "${(@)${(@)a}[1,2]#?}"
        print -l ${(s.s.)a}"#,
        0,
        "t:s second\nirst:second irst econd\nfir\nt:\necond\n",
    );
}

#[test]
fn association_key_patterns_skip_invalid_keys_and_match_literal_subscript() {
    expect(
        r#"typeset -A a; a=('[' invalid ']' plain '\]' escaped '*' any)
        print -l ${(o)a[(K)\]]}
        print -l ${(o)a[(K)\\\]]}"#,
        0,
        "any\nescaped\nplain\nany\n",
    );
}

#[test]
fn justified_declarations_preserve_raw_values_and_measure_characters() {
    expect(
        r#"f() { typeset -L 3 a='  éxyz'; print "[$a]"
        typeset -L4 -Z b=002; print "[$b]"
        typeset -L 6 -F 2 c=3.456; print "[$c]"; typeset -p c; typeset +m c
        typeset -R3 d=abcde; typeset +m d; typeset +L a; print "[$a]"; }; f"#,
        0,
        "[éxy]\n[2   ]\n[3.46  ]\ntypeset -FL6 c=3.46\nfloat local left justified 6 c\nlocal right justified 3 d\n[  éxyz]\n",
    );
}

#[test]
fn unset_replaces_array_ranges_with_one_empty_element_and_erases_scalar_ranges() {
    expect(
        r#"a=(one two three four); typeset -n r=a; unset 'r[2,3]' 'r[20]'; typeset -p a
        v=mañana; typeset -n p=v; unset 'p[-4,-3]'; print $v
        unset 'missing[1]'; print ${+missing}"#,
        0,
        "typeset -a a=( one '' four )\nmana\n0\n",
    );
}

#[test]
fn filename_and_parameter_substitutions_share_anchors_captures_and_repetition() {
    expect(
        r#": >a.txt; : >b.txt
        print *.txt(:gs/t/T/)
        setopt extendedglob histsubstpattern
        print *.txt(#q:s/#(#b)(?).txt/'x${match[1]}'/)
        a=(a.txt b.txt); print ${a:s/#%(#b)(?).txt/${match[1]}!/}
        s=abab; print ${s:fs/ab//}done"#,
        0,
        "a.TxT b.TxT\nxa xb\na! b!\ndone\n",
    );
}

#[test]
fn substitution_ampersands_are_resolved_before_parameter_expansion() {
    expect(
        r#"x=abc; print ${x:s/b/\&/}; print "${x:s/b/\&\&/}"
        print -r -- ${x:s/b/\\&\&/}
        : >abc; print -r -- a*(:s/b/'\&&'/)"#,
        0,
        "a&c\na&&c\na\\b&c\na&bc\n",
    );
}

#[test]
fn empty_substitution_lhs_reuses_the_last_parameter_or_filename_lhs() {
    expect(
        r#"x=abc; : >abc
        print ${x:s/b/X/}; print a*(:s//Y/)
        print a*(:s/c/Z/); print "${x:s//Q/}"
        a=(); : ${a:s/a/z/}; print ${x:s//R/}
        x=a/b; print ${x:s/\//-/}; : >sub/abc; print sub/a*(:s//_/)"#,
        0,
        "aXc\naYc\nabZ\nabQ\nRbc\na-b\nsub_abc\n",
    );
}

#[test]
fn empty_substitution_lhs_requires_a_previous_modifier() {
    for script in [
        "x=abc; print ${x:s//Y/}; print after",
        ": >abc; print a*(:s//Y/); print after",
    ] {
        let (status, out, err) = eval(script);
        assert_eq!(status.last, 1);
        assert!(out.is_empty());
        assert_eq!(err, "zsh:1: no previous substitution\n");
    }
}

#[test]
fn condition_patterns_ignore_glob_qualifiers_and_keep_captures() {
    expect(
        r#"setopt extendedglob
        [[ amber.txt == (#b)(a*).txt(#q/) ]] && print $match[1]
        [[ green != b*(#q.) ]] && print different"#,
        0,
        "amber\ndifferent\n",
    );
}

#[test]
fn explicit_glob_qualifiers_in_conditions() {
    expect(
        r#": >'blue sky.log'; : >blueberry.log; : >red.txt
        [[ -n missing*(#qN) ]] && print disabled
        setopt extendedglob
        [[ -z missing*(#qN) ]] && print empty
        [[ blue*(#q.N) = 'blue sky.log blueberry.log' ]] && print joined
        [[ -f r*(#q.) ]] && print file
        [[ missing*(#qN) ]] || print absent
        [[ -n missing*(N) && -n 'missing*(#qN)' ]] && print literal
        setopt nonomatch
        [[ missing*(#q) = 'missing*(#q)' ]] && print unchanged"#,
        0,
        "disabled\nempty\njoined\nfile\nabsent\nliteral\nunchanged\n",
    );
}

#[test]
fn negated_full_directory_and_byte_size_qualifiers() {
    expect(
        r#": >empty; print -rn x >one
        print *(^F); print *(/^F); print *(L0.); print *(L-2.)
        print *(^.); print *(N^.); print *(^L1.); print *(^/^.)
        print *(^/F); print *(^.,.L0)
        : >sub/item; print *(F); print *(^F)"#,
        0,
        "empty one sub\nsub\nempty\nempty one\nsub\nsub\nsub\nempty one\nempty one\nempty sub\nsub\nempty one\n",
    );

    // Directory byte lengths come from stat and can be zero on Windows.
    let dir = tempdir().unwrap();
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let (status, out, err) = eval_at(
        "setopt nullglob; : >empty; print -rn x >one; print *(^L0.)",
        dir.path(),
    );
    let expected = if sub.metadata().unwrap().len() == 0 {
        "\n"
    } else {
        "sub\n"
    };
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, expected, ""));
}

#[test]
fn negation_toggles_qualifier_flags_until_a_comma_or_second_caret() {
    expect(
        r#": >a; : >b; : >.hidden; setopt globdots nullglob
        print *(^D.); print *(^D^.); print *(^Don)
        print *(^D^M/); print *(^M.,.L0)
        print start *(^D^L+0L-2N.) end"#,
        0,
        "sub\na b\nsub b a\nsub/\n.hidden a b sub\nstart end\n",
    );
    let (status, _, err) = eval("setopt nullglob; print missing*(^N)");
    assert_eq!(status.last, 1);
    assert!(err.contains("no matches found"), "{err}");
}

#[test]
fn sticky_emulations_share_only_identical_function_settings() {
    expect(
        r#"emulate -R sh -c 'shfn() { print ${options[shwordsplit]} ${options[banghist]}; }'
        emulate zsh -o extendedglob -c 'inner() { unsetopt extendedglob; }'
        emulate zsh -o cbases -o extendedglob -c 'different() { inner; print $options[extendedglob]; }'
        emulate zsh -o extendedglob -c 'outer() { different; inner; print $options[extendedglob]; shfn; }'
        outer; print $options[shwordsplit] $options[extendedglob]"#,
        0,
        "on\noff\non off\noff off\n",
    );
}

#[test]
fn missing_command_displays_invalid_bytes_between_unicode_characters() {
    let fault = word::command_not_found(b"\xc3\xa9\xe9#\xff\xe3\x83\x9b");
    assert_eq!(fault.code, 127);
    assert_eq!(fault.message, r"command not found: é\M-i#\M-^?ホ");
}

#[test]
fn malformed_source_byte_does_not_start_a_parameter_name() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("input"), b"v=$\xe9#\nprint -r -- ${(q)v}\n").unwrap();
    let (status, out, err) = eval_at(". ./input", dir.path());
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "\\$$'\\351'\\#\n");
}

#[test]
fn unrepresentable_unicode_reports_one_error_per_invocation() {
    expect(
        r#"LC_ALL=C.UTF-8
        f() { (LC_ALL=C; print -r -- $'\u00e9') }
        repeat 2 f 2>&1 | while read line; do
            [[ $line = *"character not in range"* ]] && print diagnosed || print unexpected
        done"#,
        0,
        "diagnosed\ndiagnosed\n",
    );
}

#[test]
fn c_locale_accepts_question_marks_and_byte_escapes() {
    expect(r"LC_ALL=C; print -r -- $'?\u0041\xc3\xa9'", 0, "?Aé\n");
}

#[test]
fn c_locale_preserves_literal_non_ascii_in_dollar_quotes() {
    expect("LC_ALL=C; print $'é'", 0, "é\n");
    expect("LC_ALL=C; print $'?é'", 0, "?é\n");
    expect("LC_ALL=C; print $'aéb' x; print next", 0, "aéb x\nnext\n");
    expect("LC_ALL=C; x=$'aé'; echo st=$? x=$x", 0, "st=0 x=aé\n");
}

#[test]
fn unicode_conversion_failure_sets_command_status() {
    for script in [
        r"LC_ALL=C; print $'\u00e9'",
        r"LC_ALL=POSIX; print $'\U0001f642\u00e9'",
        r"LC_ALL=C; print $'?\u00e9'",
        r"LC_ALL=C; print $'a\u00e9b' x; print next",
        r"LC_ALL=C; x=$'a\u00e9'; echo st=$? x=$x",
    ] {
        let (status, out, err) = eval(script);
        assert_eq!(status.last, 1, "{script}");
        assert_eq!(out, "", "{script}");
        assert_eq!(
            err.matches("character not in range").count(),
            1,
            "{script}: {err}"
        );
    }
}

#[test]
fn multibyte_quoting_preserves_printable_runs_and_escapes_control_bytes() {
    expect(
        r#"LC_ALL=C.UTF-8
        v=$'\u00e9\u0085\xff\U0001f642\x01\e\xe2\x82'
        print -r -- ${(q)v}
        print -r -- ${(qqqq)v}
        print -r -- $'\ud800\U00110000' '\u00e9'"#,
        0,
        concat!(
            r"é$'\302\205'$'\377'🙂$'\001'$'\033'$'\342'$'\202'",
            "\n",
            r"$'é\302\205\377🙂\001\033\342\202'",
            "\n",
            "�� \\u00e9\n",
        ),
    );
}

#[test]
fn character_number_flag_evaluates_each_expression_before_taking_length() {
    expect(
        r#"a=('60+5' 233 128578); print -l ${(#)a}; v=233; print ${(#)#v}
        unsetopt multibyte; v=321; print ${(#)v}"#,
        0,
        "A\né\n🙂\n1\nA\n",
    );
}

#[test]
fn numeric_glob_sort_and_added_words_apply_after_match_selection() {
    expect(
        r#": >x22; : >x3; : >x100000000000000000000
        setopt numericglobsort
        print x*
        print -l x*([1,2]P:pre:P:more:^P:post:)"#,
        0,
        "x3 x22 x100000000000000000000\npre\nmore\nx3\npost\npre\nmore\nx22\npost\n",
    );
}

#[test]
fn short_circuit_glob_qualifier_stops_after_n_matches() {
    expect(
        r#"mkdir g g/dir1 g/dir2 g/dir3 g/dir4 g/dir1/subdir g/dir2/subdir; : >g/a
        (){ print $#@ } g/dir*(Y1)
        (){ print $#@ } g/file*(NY1)
        (){ [[ "$*" == */dir?\ */dir? ]] && print two } g/dir*(Y2)
        (){ print ${(o)@:t} } g/dir*(Y5)
        (){ print $@:t } g/dir*(Y1^Y)
        (){ print $@:t } g/dir*(Y4On)
        (){ print $# } g/dir?/subdir(NY1)
        (){ print $1 } g/**/a(Y1)
        (){ print $# } g/dir*(NY1.)
        (){ print $# } g/dir*(Y0)
        (print -- *(Y)) 2>/dev/null || print required"#,
        0,
        "1\n0\ntwo\ndir1 dir2 dir3 dir4\ndir1 dir2 dir3 dir4\ndir4 dir3 dir2 dir1\n1\ng/a\n0\n4\nrequired\n",
    );
    let (status, _, stderr) = eval("print *(Y)");
    assert_eq!(status.last, 1);
    assert!(stderr.contains("number expected"), "{stderr}");
}

#[test]
fn short_circuit_recursive_glob_checks_the_current_directory_first() {
    expect(
        r#"zmodload -F zsh/files b:zf_mkdir
        zf_mkdir -p tree/branch/leaf tree/skip.txt
        : >tree/hit.txt; : >tree/branch/hit.txt
        : >tree/branch/skip.txt; : >tree/branch/leaf/skip.txt
        print -r -- tree/**/hit.txt(Y1)
        print -r -- tree/***/skip.*(Y1.)"#,
        0,
        "tree/hit.txt\ntree/branch/skip.txt\n",
    );
}

#[test]
fn numeric_order_flag_compares_embedded_digit_runs() {
    expect(
        "order=(12a 2b); print -l ${(On)order}; order=(10 2); print -l ${(on)order}",
        0,
        "12a\n2b\n2\n10\n",
    );
}

#[test]
fn function_named_builtin_runs_instead_of_the_precommand() {
    expect(
        r#"builtin() { print -r -- "fn $1 $2"; }; builtin whence -va btrfs
        unfunction builtin; builtin print -r -- real"#,
        0,
        "fn whence -va\nreal\n",
    );
}

#[test]
fn parenthesized_case_patterns_ignore_interior_blanks() {
    expect(
        r#"case "whence -va" in
          ( 'whence -va' ) print -r -- quoted;;
          ( * ) print -r -- star;;
        esac
        v=$'\a'; print -r -- ${(q+)v}"#,
        0,
        "quoted\n$'\\C-G'\n",
    );
}

#[test]
fn unbraced_parameter_tail_modifiers_apply() {
    expect(
        r#"set -- /tmp/btrfs; print -r -- run-help-$1:t; print -r -- $@:t
        setopt ksharrays; print -r -- $1:t"#,
        0,
        "run-help-btrfs\nbtrfs\n/tmp/btrfs:t\n",
    );
}

#[test]
fn eval_frame_is_visible_on_the_function_stack() {
    expect(
        "f() { print -r -- $funcstack[1] $funcstack[2]; }; eval f",
        0,
        "f (eval)\n",
    );
}

#[test]
fn alternative_parameter_operands_preserve_word_boundaries_quoting_and_empty_arguments() {
    expect(
        r#"set -- 'two words' '' '*'; setopt globsubst; : >match.txt
        print -l -- pre${1+"$@"}post
        unset v; print -l -- ${v:-*.txt} ${v:-'*.txt'}"#,
        0,
        "pretwo words\n\n*post\nmatch.txt\n*.txt\n",
    );
}

#[test]
fn temporary_scalar_shadows_a_ksh_array_after_expanding_its_rhs() {
    expect(
        r#"setopt ksharrays; a=('one two' three)
        f() { print "${(t)a}" "$a"; print -l "${a[@]}"; }; a="${a[*]}" f
        print -l "${a[@]}"; a=changed; print -l "${a[@]}""#,
        0,
        "scalar-export one two three\none two three\none two\nthree\nchanged\nthree\n",
    );
}

#[test]
fn same_named_local_references_follow_the_saved_outer_binding() {
    expect(
        r#"v=before; typeset -n r=v
        () { typeset -n r=r; () { typeset -n r=r; r=after; print $r; }; typeset -p r; }
        print $v"#,
        0,
        "after\ntypeset -n r=r\nafter\n",
    );
    let (status, _, err) = eval("typeset -n ref='v[1]junk'");
    assert_eq!(status.last, 1);
    assert_eq!(err, "zsh:1: invalid variable name: v[1]junk\n");
}

#[test]
fn forced_splitting_in_parameter_operands_respects_inner_quotes() {
    expect(
        r#"a='one two'; set -- 'left right' '' tail
        print -l ${=1+"$@"}
        print -l ${(A)=v=prefix $a "$a" suffix}; typeset -p v
        IFS=.-; unset missing; print -l ${=missing:-a.b-"c.d"}"#,
        0,
        "left right\n\ntail\nprefix\none\ntwo\none two\nsuffix\ntypeset -a v=( prefix one two 'one two' suffix )\na\nb\nc.d\n",
    );
}

#[test]
fn arithmetic_radix_keeps_a_sign_with_the_digits() {
    expect(
        "print -r -- $(( 10#-001 + 1 )) $(( [#10] 10#-001 + 2 )) $(( 16#-10 )) $(( 10#10-3 ))",
        0,
        "0 1 -16 7\n",
    );
}

#[test]
fn explicit_arithmetic_radix_coerces_floats_but_digit_grouping_alone_keeps_them() {
    expect(
        "print $(( [#10_3] -1234.5 )) $(( [##16] 31.75 )) $(( [#_3] 1234.5 ))",
        0,
        "-1_234 1F 1_234.5\n",
    );
}

#[test]
fn parameter_display_escapes_control_characters() {
    expect(
        r#"typeset -a bar=($'\0' $'\C-A' $'\t' $'\n' $'\x7f')
        typeset -m bar
        typeset -a all=($'\0' $'\C-A' A)
        typeset joined="$all"
        typeset -m joined
        typeset bytes=$'x\0y'
        typeset -m bytes"#,
        0,
        "bar=( $'\\C-@' $'\\C-A' $'\\t' $'\\n' $'\\C-?' )\njoined=$'\\C-@ \\C-A A'\nbytes=$'x\\C-@y'\n",
    );
}

#[test]
fn parameter_display_quoting_handles_apostrophes_controls_and_invalid_bytes() {
    expect(
        r#"v="a b'c"; print -r -- ${(q+)v}; setopt rcquotes; print -r -- ${(q+)v}
        v=$'a\xff\a\x7f'; print -r -- ${(q)v}
        v=$'a\0b'; print -r -- ${(q+)v}"#,
        0,
        "'a b'\\''c'\n'a b''c'\na$'\\377'$'\\a'$'\\177'\n$'a\\C-@b'\n",
    );
}

#[test]
fn function_trace_attributes_scope_output_and_follow_copies() {
    let (status, out, err) = eval(
        r#"PS4='+%N> '; g(){ print inside; }; f(){ g; }
        typeset -ft f; f; functions +t f; f
        functions -T f; functions -c f h; h; g; functions h"#,
    );
    assert_eq!(status.last, 0);
    assert_eq!(
        out,
        "inside\ninside\ninside\ninside\nh () {\n\t# traced\n\tg\n}\n"
    );
    assert_eq!(err, "+f> g\n+g> print inside\n+h> g\n");
    let (status, out, err) =
        eval("PS4='+%N> '; function -T f { print named }; f; function -T { print anon }");
    assert_eq!(status.last, 0);
    assert_eq!(out, "named\nanon\n");
    assert_eq!(err, "+f> print named\n+(anon)> print anon\n");
}

#[test]
fn sticky_autoload_parses_and_runs_under_registration_options() {
    expect(
        r#"fpath=(.); print -r -- '{ print loaded; }; [[ -o extendedglob ]]' >f
        emulate zsh -o extendedglob -c 'autoload -Uz f'
        setopt ignorebraces; f; print $? ${options[ignorebraces]} ${options[extendedglob]}"#,
        0,
        "loaded\n0 on off\n",
    );
}

#[test]
fn worker_inherits_callable_copies_and_pending_functions() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut parent = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    parent
        .shell
        .evaluate(
            b"f() { return 7 }; functions -c f g; autoload -Uz future",
            "setup",
            &fds,
        )
        .unwrap();
    let mut packet = Vec::new();
    parent.shell.worker_source(&mut packet).unwrap();
    let mut child = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    jobs::restore_worker_functions(&mut child.shell, &packet).unwrap();
    assert_eq!(child.shell.evaluate(b"g; f", "worker", &fds).unwrap(), 7);
    assert!(matches!(
        child.shell.functions[b"future".as_slice()].kind,
        functions::FunctionKind::Pending { no_alias: true, .. }
    ));
}
#[test]
fn worker_preamble_preserves_sticky_and_trace_attributes() {
    let dir = tempdir().unwrap();
    let fds: Descriptors = (0..3)
        .map(|n| (n, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    session.shell.evaluate(b"emulate zsh -o extendedglob -c 'f() { [[ -o extendedglob ]] && print sticky; }'; functions -t f", "parent", &fds).unwrap();
    let mut preamble = session.shell.worker_source(&mut Vec::new()).unwrap();
    preamble.extend(b"PS4='+%N> '; f");
    let (status, out, err) = eval_at(std::str::from_utf8(&preamble).unwrap(), dir.path());
    assert_eq!(status.last, 0);
    assert_eq!(out, "sticky\n");
    assert!(err.contains("+f> print sticky"), "{err}");
}

#[test]
fn source_and_eval_share_a_nesting_limit_and_recover() {
    let dir = tempdir().unwrap();
    // A finite backstop also makes it safe to exercise this on an unguarded build.
    fs::write(dir.path().join("a"), "(( ++n < 2600 )) && source ./b").unwrap();
    fs::write(dir.path().join("b"), "eval 'source ./a'").unwrap();
    for code in [
        "source ./a",
        r#"again='(( ++n < 5200 )) && eval "$again"'; eval "$again""#,
    ] {
        let (status, out, err) = eval_at(&format!("n=0; {code}; print recovered"), dir.path());
        assert_eq!(
            err.matches("maximum nested evaluation level reached")
                .count(),
            1,
            "{err}"
        );
        assert_eq!((status.last, out.as_str()), (0, "recovered\n"));
    }
}

#[test]
fn test_builtin_respects_groups_precedence_and_input_limits() {
    expect(
        r#"test '(' '' ')' -o '(' x ')' && print yes; [ ! '(' a = a -o '' ')' -o x -a '' ]; print $?"#,
        0,
        "yes\n1\n",
    );
    let chain = "x -a ".repeat(8192);
    expect(&format!("test {chain}x && print wide"), 0, "wide\n");
    for code in [
        format!("test {}x {}", "'(' ".repeat(257), "')' ".repeat(257)),
        "test '(' x ')' ')'".to_owned(),
    ] {
        let (status, _, err) = eval(&code);
        assert_eq!(status.last, 2, "{err}");
        assert!(!err.is_empty());
    }
}

#[test]
fn test_builtin_reports_unconsumed_arguments_and_missing_bracket() {
    for (cmd, name, message) in [
        ("[ -n foo extra ]", "[", "too many arguments"),
        ("test -n foo -a -z '' extra", "test", "too many arguments"),
        ("test -o braceccl extra", "test", "too many arguments"),
        ("[ -n yes", "[", "']' expected"),
    ] {
        let (status, out, err) = eval(&format!("eval \"{cmd}\"; print status=$?"));
        assert_eq!(status.last, 0);
        assert_eq!(out, "status=2\n");
        assert_eq!(err, format!("(eval):{name}:1: {message}\n"));
    }
}

#[test]
fn double_equal_suppresses_inner_word_splitting_in_selected_operands() {
    expect(
        r#"setopt shwordsplit; a='one two'; b='three four'
        print -l ${==missing:-$a $b}
        print -l ${missing:-"$a" $b}
        print -l ${(A)==arr=$a $b}; typeset -p arr"#,
        0,
        "one two three four\none two\nthree\nfour\none two three four\ntypeset -a arr=( 'one two three four' )\n",
    );
}

#[test]
fn option_listings_print_changes_or_the_ksh_emulation_table() {
    let (status, out, err) = eval("setopt globassign; unsetopt multibyte; setopt");
    assert_eq!(status.last, 0);
    assert!(err.is_empty());
    assert!(out.lines().any(|l| l == "globassign"));
    assert!(out.lines().any(|l| l == "nomultibyte"));
    assert!(!out.lines().any(|l| l == "aliases"));
    for (setup, option) in [
        ("setopt kshoptionprint", "kshoptionprint        on"),
        ("emulate ksh", "nokshoptionprint      off"),
    ] {
        let (status, out, err) = eval(&format!(
            "{setup}; setopt globassign; unsetopt multibyte; unsetopt"
        ));
        assert_eq!(status.last, 0);
        assert!(err.is_empty());
        assert!(out.lines().any(|l| l == option));
        assert!(out.lines().any(|l| l == "globassign            on"));
        assert!(out.lines().any(|l| l == "nomultibyte           on"));
    }
}

#[test]
fn measured_length_and_padding_use_character_display_widths() {
    expect(
        r#"v=$'界e\u0301'; a=("$v" z); print ${#v} ${(m)#v} ${(mm)#v} ${(m)#a} ${(mc)#a}
        v=界; print "[${(ml.4..x.)v}][${(mmr.3..x.)v}]"
        v=界abc; print "[${(ml.4.)v}][${(mr.1.)v}]"
        v=x; print "[${(mr.6..a界.)v}]"
        v=$'界\xff\xe2\x82'; print ${(m)#v}; unsetopt multibyte; print ${(m)#v}"#,
        0,
        "3 3 2 2 5\n[xx界][界xx]\n[abc][界]\n[xa界a界]\n4\n6\n",
    );
}

#[test]
fn shell_pattern_classes_use_scoped_wordchars_and_ifs() {
    expect(
        r#"f() { [[ $1 == [[:IFS:]] ]] && print separator
            [[ $1 == [[:IFSSPACE:]] ]] && print space
            [[ $1 == [[:WORD:]] ]] && print word; }
        IFS=$'  \t:' WORDCHARS='' f ' '; IFS=$'  \t:' WORDCHARS='' f $'\t'
        WORDCHARS='|' f '|'; WORDCHARS='' f _; WORDCHARS='' f é
        : >'x+'; : >xq; IFS=+; print x[[:IFS:]]"#,
        0,
        "separator\nseparator\nspace\nword\nword\nx+\n",
    );
}

#[test]
fn numeric_filename_ranges_end_before_a_qualifier_and_keep_quoted_angles_literal() {
    expect(
        r#": >N1; : >N21; : >Nx
        print N<->(N.); print N<2->; print 'N<->'; print 'N<->'*(N) end
        setopt globsubst; range='N<1-2>'; print $range; print "$range"
        [[ N21 == N<1-22> && N21 != N'<1-22>' ]]"#,
        0,
        "N1 N21\nN21\nN<->\nend\nN1\nN<1-2>\n",
    );
}

#[test]
fn seconds_prompt_condition_uses_the_assigned_shell_timer() {
    expect(
        r#"SECONDS=400; print -P '%(400S.yes.no) %(500S.yes.no)'
        SECONDS=-300; print -P '%(0S.yes.no)'
        () { local SECONDS=50; print -P '%(50S.yes.no)'; }; print -P '%(0S.yes.no)'"#,
        0,
        "yes no\nno\nyes\nno\n",
    );
}

#[test]
fn unloading_a_module_respects_shadowed_autoload_parameters() {
    expect(
        "zmodload zsh/datetime; f() { local EPOCHSECONDS=local; zmodload -u zsh/datetime; print $EPOCHSECONDS; }; f; print ${+EPOCHSECONDS}; zmodload zsh/datetime; zmodload -u zsh/datetime; print ${+EPOCHSECONDS}",
        0,
        "local\n0\n0\n",
    );
}

#[test]
fn c04_anonymous_function_reads_substitution_arguments_in_order() {
    expect(
        r#"value=outer
() {
    saved=$1
    print -r -- $#
    read -r line < $1
    print -r -- "$line"
    read -r line < $2
    print -r -- "$line"
} <(value=process; print $value expanded ${ZSH_EVAL_CONTEXT##*:}) =(print expanded to file)
[[ ! -e $saved ]] && print -r -- "$value""#,
        0,
        "2\nprocess expanded outsubst\nexpanded to file\nouter\n",
    );
}

#[test]
fn file_substitution_preserves_bytes_scope_and_command_lifetime() {
    expect(
        r#"value=outer
        () { saved=$1; <$1; <$1; } =(value=inner; print $value; print; exit 9)
        [[ ! -e $saved ]] && print "$value""#,
        0,
        "inner\n\ninner\n\nouter\n",
    );
}

#[test]
fn recursive_qualifiers_and_file_substitutions_reach_their_depth_checks() {
    for (call, expected) in [
        (": *(Ne:f:)", "glob qualifier nested too deeply"),
        (": *(No+f)", "glob qualifier nested too deeply"),
        (": =(f)", ""),
        (": =(: ${(e)x})", "substitution nested too deeply"),
    ] {
        let (_, _, err) = eval(&format!(
            "x='${{(e)x}}'; integer level=0; f() {{ (( ++level < 75 )) && {call}; }}; f"
        ));
        assert!(err.contains(expected), "{call}: {err}");
        assert_eq!(err.is_empty(), expected.is_empty(), "{call}: {err}");
    }
}

#[cfg(unix)]
#[test]
fn substitution_pipe_paths_and_child_descriptors_refer_to_the_same_pipe() {
    use std::os::fd::AsRawFd;
    let mut state = new_runtime("zsh", tempdir().unwrap().path().to_owned(), &[]);
    let mut fds = Descriptors::from([(17, None)]);
    let (read, mut write) = platform::pipe().unwrap();
    write.write_all(b"upstream").unwrap();
    drop(write);
    let path = state.substitution_pipe_path(&read, &fds).unwrap();
    let path = std::str::from_utf8(&path).unwrap();
    let number = path
        .strip_prefix("/dev/fd/")
        .unwrap()
        .parse::<i32>()
        .unwrap();
    assert!(number > 17);
    state.inherit_substitution_pipes(&mut fds).unwrap();
    let reader = fds.get(&number).unwrap().as_ref().unwrap();
    assert_eq!(reader.as_raw_fd(), number);
    assert_eq!(fs::read(path).unwrap(), b"upstream");
    for collision in [None, Some(Arc::new(tempfile().unwrap()))] {
        fds.insert(number, collision);
        assert!(state.inherit_substitution_pipes(&mut fds).is_err());
    }
}

#[test]
fn always_can_clear_an_expansion_error_without_changing_its_status() {
    for (cleanup, result, output) in [
        (":", 1, "1\n"),
        ("(( TRY_BLOCK_ERROR = 0 ))", 0, "1\ncontinued:1\n"),
    ] {
        let (status, out, err) = eval(&format!(
            "{{ print ${{*bad substitution*}}; print lost; }} always {{ print $TRY_BLOCK_ERROR; {cleanup}; }}; print continued:$?"
        ));
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (result, output, "zsh:1: bad substitution\n")
        );
    }
    expect(
        "TRY_BLOCK_ERROR=7; { false; } always { print $TRY_BLOCK_ERROR; }; print $TRY_BLOCK_ERROR",
        0,
        "0\n7\n",
    );
}

#[test]
fn an_expansion_error_in_zerr_preserves_the_original_control_flow() {
    for trap in [
        "trap 'print handled; : $missing; print lost' ZERR",
        "TRAPZERR() { print handled; : $missing; print lost; }",
    ] {
        for (command, code, output, errors) in [
            ("false", 0, "handled\nsurvived\n", 1),
            (": $missing", 1, "handled\n", 2),
        ] {
            let (status, out, err) = eval(&format!("set -u; {trap}; {command}; print survived"));
            assert_eq!((status.last, out.as_str()), (code, output), "{err}");
            assert_eq!(err.matches("missing: parameter not set").count(), errors);
        }
    }
}

#[test]
fn explicit_parameter_error_exits_even_from_eval() {
    let (status, out, err) = eval("eval ': ${missing:?required}'; print lost");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (1, "", "(eval):1: missing: required\n")
    );
}

#[test]
fn funcnest_ends_noninteractive_input_after_the_diagnostic() {
    let (status, out, err) =
        eval("FUNCNEST=3; again() { print call; again; print lost; }; again; print lost");
    assert_eq!((status.last, out.as_str()), (1, "call\ncall\ncall\n"));
    assert_eq!(
        err.matches("maximum nested function level reached").count(),
        1
    );
}

#[test]
fn funcnest_abandons_the_sourced_file_and_returns_126() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("plugin"),
        "f() { f; print lost; }; f; print lost",
    )
    .unwrap();
    for (caller, expected) in [
        ("FUNCNEST=3; source plugin; print after:$?", "after:126\n"),
        ("source plugin; print deep:$?", "deep:126\n"),
        (
            "FUNCNEST=3; source plugin || print failed:$?; print after",
            "failed:126\nafter\n",
        ),
        (
            "FUNCNEST=3; load() { source plugin; print caller:$?; }; load; print after",
            "caller:126\nafter\n",
        ),
    ] {
        let (status, out, err) = eval_at(caller, dir.path());
        assert_eq!(
            (status.last, out.as_str()),
            (0, expected),
            "{caller}: {err}"
        );
        assert_eq!(
            err.matches("maximum nested function level reached").count(),
            1
        );
    }
}

#[test]
fn funcnest_abandons_the_trap_and_resumes_the_interrupted_command() {
    for handler in ["trap 'f; print lost' USR1", "TRAPUSR1() { f; print lost; }"] {
        let (status, out, err) = eval(&format!(
            "FUNCNEST=3; f() {{ f; print lost; }}; {handler}; kill -USR1 $$; print after:$?"
        ));
        assert_eq!(
            (status.last, out.as_str()),
            (0, "after:0\n"),
            "{handler}: {err}"
        );
        assert_eq!(
            err.matches("maximum nested function level reached").count(),
            1
        );
    }
}

#[test]
fn funcnest_in_source_honors_errexit_and_errreturn() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("s.zsh"),
        "FUNCNEST=3; f() { f }; f; echo in-file",
    )
    .unwrap();
    for (script, expected, output) in [
        ("setopt errexit; source s.zsh; echo after", 1, ""),
        ("set -e; source s.zsh; echo after", 1, ""),
        (
            "g() { setopt localoptions errexit; source s.zsh; echo in-g }; g; echo after",
            1,
            "",
        ),
        (
            "setopt errreturn; g() { source s.zsh; echo in-g }; g; echo after",
            126,
            "",
        ),
        (
            "set -e; source s.zsh || echo handled:$?; echo after",
            0,
            "handled:126\nafter\n",
        ),
    ] {
        let (status, out, err) = eval_at(script, dir.path());
        assert_eq!(
            (status.last, out.as_str()),
            (expected, output),
            "{script}: {err}"
        );
        assert_eq!(
            err.matches("maximum nested function level reached").count(),
            1,
            "{script}: {err}"
        );
    }
}

#[test]
fn funcnest_in_a_signal_trap_honors_errexit() {
    let (status, out, err) =
        eval("FUNCNEST=3; f() { f }; setopt errexit; trap 'f' USR1; kill -USR1 $$; echo after");
    assert_eq!((status.last, out.as_str()), (1, ""), "{err}");
    assert_eq!(
        err.matches("maximum nested function level reached").count(),
        1
    );
}

#[test]
fn funcnest_in_an_exit_trap_sets_the_status() {
    for (script, expected, output) in [
        ("trap 'f' EXIT; echo body", 1, "body\n"),
        ("trap 'f; echo lost' EXIT; true", 1, ""),
        ("TRAPEXIT() { f }; echo body", 1, "body\n"),
        (
            "g() { trap 'f' EXIT; echo in-g }; g; echo after st=$?",
            0,
            "in-g\nafter st=1\n",
        ),
        ("trap 'f' EXIT; exit 5", 5, ""),
        ("trap 'f' EXIT; { true } always { exit 5 }", 5, ""),
        ("set -e; trap 'f' EXIT; exit 5", 5, ""),
        ("set -e; trap 'f' EXIT; (exit 5)", 1, ""),
        ("emulate sh; trap 'f' EXIT; true", 0, ""),
    ] {
        let (status, out, err) = eval(&format!("FUNCNEST=3; f() {{ f }}; {script}"));
        assert_eq!(
            (status.last, out.as_str()),
            (expected, output),
            "{script}: {err}"
        );
        assert_eq!(
            err.matches("maximum nested function level reached").count(),
            1,
            "{script}: {err}"
        );
    }
}

#[test]
fn glob_assign_recreates_only_parameters_assigned_a_pattern() {
    let dir = tempdir().unwrap();
    for name in ["item1", "item2"] {
        fs::write(dir.path().join(name), "").unwrap();
    }
    let (status, out, err) = eval_at(
        "setopt globassign; integer n one both; n=2+5; one=*1; both=item*; typeset -p n one both; typeset literal=item*; quoted='item*'; unsetopt globassign; plain=item*; print -r -- $literal $quoted $plain",
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "typeset -i n=7\ntypeset one=item1\ntypeset -a both=( item1 item2 )\nitem* item* item*\n"
    );
}

#[test]
fn glob_assign_numeric_parameters_distinguish_expressions_from_filenames() {
    let dir = tempdir().unwrap();
    for name in ["2+4", "2+5", "4.5", "4.6", "1+"] {
        fs::write(dir.path().join(name), "").unwrap();
    }
    // zsh 5.9 evaluates the plain RHS but never parses a matched name as math.
    let (status, out, err) = eval_at(
        "setopt globassign; integer i j k; float f g h; i=2+4; j=*4; k=2+*; \
         f=2+2; g=1+*; h=4.*; typeset -p i j k f g h",
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "typeset -i i=6\ntypeset j=2+4\ntypeset -a k=( 2+4 2+5 )\n\
         typeset -E f=4.000000000e+00\ntypeset g=1+\ntypeset -a h=( 4.5 4.6 )\n"
    );
    for (rhs, message) in [
        ("missing*", "no matches found: missing*"),
        (
            "1+",
            "bad math expression: operand expected at end of string",
        ),
    ] {
        let (status, out, err) = eval_at(
            &format!("setopt globassign; float f; f={rhs}; print $f"),
            dir.path(),
        );
        assert_eq!((status.last, out.as_str()), (1, ""));
        assert_eq!(err, format!("zsh:1: {message}\n"));
    }
}

#[test]
fn b02_float_precision_is_kept_but_not_listed() {
    expect(
        "fn() { float f=3.14159; typeset +m f; float -E3 f; print $f; float -F f; print $f; \
         typeset -p f; typeset -m f; typeset +m f; }; fn; typeset -R5 -F2 c=3; typeset -p c",
        0,
        "float local f\n3.14e+00\n3.142\ntypeset -F f=3.142\nf=3.142\nfloat local f\n\
         typeset -FR5 c=3.00\n",
    );
}

#[test]
fn float_declarations_omit_only_the_default_precision() {
    expect(
        "float a=2; typeset -E10 b=2; typeset -F c=2; typeset -F10 d=2; \
         typeset -E3 e=2; typeset -F2 f=2; typeset -p a b c d e f",
        0,
        "typeset -E a=2.000000000e+00\ntypeset -E b=2.000000000e+00\n\
         typeset -F c=2.0000000000\ntypeset -F d=2.0000000000\n\
         typeset -E e=2.00e+00\ntypeset -F f=2.00\n",
    );
    expect(
        "typeset -E0 a=2; typeset -F0 b=2; typeset -p a b",
        0,
        "typeset -E a=2.000000000e+00\ntypeset -F b=2.0000000000\n",
    );
}

#[test]
fn posix_identifiers_affect_eval_assignments_expansions_and_pattern_classes() {
    expect(
        "command_not_found_handler() { print -r -- \"$1\"; }; café=before; caf=prefix; setopt posix_identifiers; eval 'café=after'; print $café; [[ é = [[:IDENT:]] ]] || print ascii; eval 'a[1]=é'; print $a; unsetopt posix_identifiers; eval 'café=after'; [[ é = [[:IDENT:]] ]] && print $café",
        0,
        "café=after\nprefixé\nascii\né\nafter\n",
    );
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("é"), "").unwrap();
    let (_, out, err) = eval_at(
        "print [[:IDENT:]]; setopt posix_identifiers nullglob; print [[:IDENT:]]",
        dir.path(),
    );
    assert_eq!((out.as_str(), err.as_str()), ("é\n\n", ""));
}

#[test]
fn arithmetic_reports_trailing_parentheses_after_expanding_a_parameter() {
    let (_, out, err) = eval("n='3)'; (print $(( n ))); (print $(( $n ))); print done");
    assert_eq!(out, "done\n");
    assert_eq!(
        err.matches("bad math expression: unexpected ')'").count(),
        2
    );
}

#[test]
fn d06_pattern_indices_and_search_occurrences_agree() {
    expect(
        r#"s=水a水b水c水
        print ${s[(in:2:)水]} ${s[(In:2:)水]} ${s[(rn:2:)水,(Rn:2:)水]}
        print ${(SI:2:MBEN)s#水?} ${(SI:2:MBEN)s%水?}
        print ${(SI:2:BEN)s##水*} ${(SI:2:BEN)s%%水*}
        a=(水 x 水 y z 水 水)
        print ${a[(n:2:i)水]} ${a[(n:2:I)水]}
        a=()
        print ${a[(i)水]} ${a[(I)水]}"#,
        0,
        "3 5 水b水\n水b 3 5 2 水b 3 5 2\n3 8 5 5 8 3\n3 6\n1 0\n",
    );
}

#[test]
fn d07_pattern_endpoints_and_remainders_count_unicode_scalars() {
    expect(
        r#"s=é猫🙂猫ß
        print ${(MRBEN)s#*猫}
        print ${(MRBEN)s##*猫}
        print ${(MRBEN)s%猫*}
        print ${(MRBEN)s%%猫*}
        print ${(SMBEN)s#猫?} ${(SMBEN)s%猫?}
        print ${(SI:3:BEN)s%猫} ${(SI:3:BEN)s#猫}
        s=$'a\u0301猫🙂'
        print ${(SBEN)s#猫?}"#,
        0,
        "é猫 🙂猫ß 1 3 2\né猫🙂猫 ß 1 5 4\n猫ß é猫🙂 4 6 2\n猫🙂猫ß é 2 6 4\n猫🙂 2 4 2 猫ß 4 6 2\n4 5 1 1 1 0\n3 5 2\n",
    );
}

#[test]
fn d07_replacement_occurrences_anchors_and_empty_input() {
    expect(
        r#"s=🙂🙂🙂🙂🙂
        print ${(I:2:)s/🙂🙂/X} ${(I:2:)s//🙂🙂/X}
        s=é猫🙂猫ß
        print ${s/#*猫/X} ${(S)s/#*猫/X} ${s/%猫*/Y} ${(S)s/%猫*/Y}
        print ${s/#%é*ß/Z} ${s/#%é*猫/Z}
        print ${(S)s//*/+} ${(SI:2:)s//*/+}
        s=''
        print "[${s#*}][${s##?}][${s%?}][${s%%*}][${(SM)s%*}]"
        print ${(BEN)s#*} ${(SBEN)s%%*} ${(SI:2:BEN)s#?}
        print "[${s/*/a}][${s//*/b}][${s/#%*/c}][${s/?/d}][${(I:2:)s/*/e}]""#,
        0,
        "🙂X🙂🙂 🙂🙂X🙂\nXß X🙂猫ß éY é猫🙂Y\nZ é猫🙂猫ß\n+é+猫+🙂+猫+ß +é+猫+🙂+猫+ß\n[][][][][]\n1 1 0 1 1 0 1 1 0\n[a][b][c][][e]\n",
    );
}

#[test]
fn indexed_pattern_flags_select_overlapping_or_global_matches() {
    expect(
        "s=aaaa; print ${(SI:1+1:BEN)s#aa}; print ${(I:2:)s/aa/X}; print ${(I:2:)s//aa/X}; print ${(SI:8:N)s#aa}",
        0,
        "2 4 2\naXa\naaX\n0\n",
    );
}

#[test]
fn let_returns_two_for_math_errors_and_continues_the_script() {
    let (status, out, err) =
        eval("setopt nounset; let noexist==0; print status:$?; let 0; print zero:$?; let 1");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            0,
            "status:2\nzero:1\n",
            "zsh:1: noexist: parameter not set\n"
        )
    );
}

#[test]
fn posix_identifiers_creates_scalars_for_untyped_arithmetic_assignments() {
    expect(
        "((a=2)); setopt posix_identifiers; ((b=3)); integer c; ((c=4)); print ${(t)a} ${(t)b} ${(t)c}",
        0,
        "integer scalar integer\n",
    );
}

#[test]
fn printf_counts_characters_after_decoding_percent_b() {
    expect(
        r#"printf '<%4.2s><%-4.2b>\n' é界x '\u754céx'; unsetopt multibyte; printf '<%3.2s>' é界x"#,
        0,
        "<  é界><界é  >\n< é>",
    );
}

#[test]
fn parameter_padding_truncates_repeats_and_pads_each_array_member() {
    expect(
        r#"vals=(χθές ab abcdefgh); print -r -- ${(l.4..¥..«.r.3..£..».)vals}; print -r -- ${(l<3><1->):-}; n=4; print -r -- ${(pr.$n..\x2d.)${:-xy}}"#,
        0,
        "¥«χθές» ¥¥«ab»£ abcdefg\n-1-\nxy--\n",
    );
}

#[test]
fn pattern_results_use_character_offsets_and_report_in_zsh_order() {
    expect(
        "x='1ë34ë6'; print ${(NEB)x##*ë}; print ${(SMRBEN)x%ë3}; print ${(BEN)x#no}",
        0,
        "1 6 5\në3 14ë6 2 4 2\n1 1 0\n",
    );
}

#[test]
fn arithmetic_digit_groups_exclude_sign_radix_and_decimal_point() {
    expect(
        "setopt cbases; print $(( [#_] -1000000 )) $(( [#16_4] 65536*32768 )) $(( [#_2] -123.45678 )) $(( [##16_2] 65535 )) $(( [#_0] 1234 )) $(( 1000 ))",
        0,
        "-1_000_000 0x8000_0000 -1_23.45_67_79_99_99_99_99 FF_FF 1234 1000\n",
    );
}

#[test]
fn parameter_word_splitting_tracks_redirections_arrays_and_loop_headers() {
    expect(
        "s='<a> {b} (c)'; print -l -- ${(z)s}; s='x=(1) y=()'; print -l -- ${(z)s}; s='for (( a=1; a<4; a++ )); repeat 2 (x)'; print -l -- ${(z)s}",
        0,
        "<\na\n>\n{b}\n(\nc\n)\nx=(\n1\n)\ny=(\n)\nfor\n((\na=1;\na<4;\na++ \n))\n;\nrepeat\n2\n(\nx\n)\n",
    );
}

#[test]
fn parameter_word_splitting_can_keep_or_strip_comments_and_newlines() {
    expect(
        "s=$'one # literal\\ntwo'; print -l -- ${(Z:c:)s}; print -l -- ${(Z:Cn:)s}; s=':;(( 2 + '; print -r -l -- ${(z)s}",
        0,
        "one\n# literal\n;\ntwo\none\ntwo\n:\n;\n(( 2 + \n",
    );
}

#[test]
fn reference_keeps_an_existing_binding_across_a_later_local_declaration() {
    expect(
        "outer=global; f() { local -n ptr=outer; local outer=shadow; ptr=changed; print $ptr $outer; }; f; print $outer",
        0,
        "changed shadow\nchanged\n",
    );
}

#[test]
fn hidden_parameters_table_autoloads_through_an_existing_reference() {
    expect(
        "setopt typesettounset; zmodload zsh/parameter; f() { zmodload -u zsh/parameter; local -n ptr=parameters; local -h parameters; print $ptr[ptr]; typeset -p parameters; }; f",
        0,
        "nameref-local-association-readonly-hide-hideval-special\ntypeset -h parameters\n",
    );
}

#[test]
fn glob_qualifier_executes_with_each_filename_and_expands_reply() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("aa"), "").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::create_dir(dir.path().join("empty")).unwrap();
    fs::write(dir.path().join("sub/aa"), "").unwrap();
    let (status, out, err) = eval_at(
        "print *(.e^'reply=( sub/${REPLY:t} sub/*(.))'^:t); print *(F); print *(/^F); print *(e:'[[ $REPLY == sub ]]':); print *(e:'print -u2 seen; false':N)",
        dir.path(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "aa aa\nsub\nempty\nsub\n\n", "seen\nseen\nseen\n")
    );
}

#[test]
fn rooted_glob_exclusion_matches_an_absolute_path() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("item"), "").unwrap();
    let (_, out, err) = eval_at(
        "setopt extendedglob nullglob; print $PWD/*~/*; print *~/*",
        dir.path(),
    );
    assert_eq!((out.as_str(), err.as_str()), ("\nitem\n", ""));
}

#[test]
fn global_export_respects_local_and_explicit_scope() {
    expect(
        "x=outer; y=outer; f() { typeset -x x=inside; typeset +g -x y=local; }; unsetopt globalexport; f; print $x $y; emulate zsh; f; print $x $y",
        0,
        "outer outer\ninside outer\n",
    );
    let (status, _, err) = eval("f() { local -n ptr[2]=var; }; f");
    assert_eq!(
        (status.last, err.as_str()),
        (1, "f: ptr[2]: reference variable cannot be an array\n")
    );
}

#[test]
fn declaring_a_missing_referent_creates_it_in_the_current_frame() {
    let (status, out, err) = eval(
        "f() { local -n p=dest; p=first; typeset -p dest; unset p; typeset p=(second third); typeset -p dest; unset p; typeset -p dest; print $?; }; f; typeset -p dest",
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            1,
            "typeset -g dest=first\ntypeset -a dest=( second third )\n0\n",
            "zsh:typeset:1: no such variable: dest\n"
        )
    );
}

#[test]
fn multibyte_read_consumes_exact_delimiters_and_character_counts() {
    expect(
        "unsetopt multibyte; emulate -R zsh; { read -d £ one; read -d £ two; read -u0 -k2 three; read rest; } <<< \"¤alpha£β£«»tail\"; print -l -- $one $two $three $rest; IFS=« read -A words <<< \"a«é«c\"; print -l -- $words",
        0,
        "¤alpha\nβ\n«»\ntail\na\né\nc\n",
    );
}

/// `read` takes a file in pieces, but whoever shares the file finds it where
/// the last byte that was used ends.
#[test]
fn read_leaves_the_file_after_the_bytes_it_used() {
    let dir = tempdir().unwrap();
    let run = |script: &str| {
        let (status, out, err) = eval_at(script, dir.path());
        assert_eq!((status.last, err.as_str()), (0, ""), "{script}");
        out
    };
    // 2,000 lines of 10 bytes, more than one piece.
    let lines: String = (0..2000).map(|n| format!("line {n:04}\n")).collect();
    fs::write(dir.path().join("lines"), &lines).unwrap();
    fs::write(dir.path().join("open"), "one\ntwo").unwrap();
    fs::write(dir.path().join("empty"), "").unwrap();
    assert_eq!(
        run(
            "integer n; while read -r l; do [[ $l = \"line ${(l:4::0:)n}\" ]] || print $l
             (( n++ )); done < lines; print $n"
        ),
        "2000\n"
    );
    assert_eq!(
        run(
            "{ read a; read -u0 -k 5 b; read -d 0 c; read -u0 -r -k1 d; read e; } < lines
             print -l $a $b \"$c\" $d $e"
        ),
        "line 0000\nline \n\n0\n01\n"
    );
    // Two descriptors of one opened file, and two of one file opened twice.
    assert_eq!(
        run(
            "exec 3<lines 4<&3 5<lines; read -u3 a; read -u4 b; read -u3 c; read -u5 d
             exec 3<&- 4<&- 5<&-; print -l $a $b $c $d"
        ),
        "line 0000\nline 0001\nline 0002\nline 0000\n"
    );
    assert_eq!(
        run(
            "{ read a; b=$(read x; print $x); (read y; print $y); read c; } < lines
             print -l $a $b $c"
        ),
        "line 0002\nline 0000\nline 0001\nline 0003\n"
    );
    assert_eq!(
        run(
            "{ read a; print $?; read b; print $? $b; read c; print $?; } < open
             read d < empty; print $?"
        ),
        "0\n1 two\n1\n1\n"
    );
    // What is written next goes behind what was read, and what is written
    // behind the end is read next.
    fs::write(dir.path().join("both"), "one\ntwo\nthree\n").unwrap();
    assert_eq!(
        run(
            "exec 3<>both; read -u3 a; print -u3 -n TWO; read -u3 b; read -u3 c
             read -u3 d; print -u3 four; print -r -- more >> both; read -u3 e
             exec 3<&-; print -l $a \"<$b>\" $c $e; print -r -- \"$(<both)\""
        ),
        "one\n<>\nthree\nmore\none\nTWO\nthree\nfour\nmore\n"
    );
    #[cfg(unix)]
    {
        assert_eq!(
            run("{ read a; head -c 10; read b; } < lines; print -l $a $b | tail -n 1"),
            "line 0001\nline 0002\n"
        );
        // A file without a size: some of those give their text only byte by
        // byte, or once.
        #[cfg(target_os = "linux")]
        assert_eq!(
            run("{ read a b; read c d; } < /proc/self/status; print -l $a $c"),
            "Name:\nUmask:\n"
        );
    }
}

#[test]
fn both_output_streams_follow_forced_and_append_redirections() {
    let dir = tempdir().unwrap();
    for op in [
        ">&|", ">&!", "&>|", "&>!", ">>&", "&>>", ">>&|", ">>&!", "&>>|", "&>>!",
    ] {
        fs::write(dir.path().join("log"), "old\n").unwrap();
        let (status, out, err) =
            eval_at(&format!("(print one; print -u2 two) {op}log"), dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "", ""),
            "{op}"
        );
        let expected = if op.contains(">>") {
            "old\none\ntwo\n"
        } else {
            "one\ntwo\n"
        };
        assert_eq!(
            fs::read_to_string(dir.path().join("log")).unwrap(),
            expected,
            "{op}"
        );
    }
}

#[test]
fn shlvl_import_increments_a_numeric_prefix_without_evaluating_it() {
    let mut env = platform::Environment::inherited();
    for (input, expected) in [
        ("1+RANDOM", 2),
        ("0x10", 17),
        (" -0b1_0", -1),
        ("010", 9),
        ("RANDOM", 1),
    ] {
        env.set("SHLVL", input.as_ref());
        let state =
            runtime_from_environment("zsh", std::env::current_dir().unwrap(), &[], env.clone());
        assert_eq!(
            state.environment.get("SHLVL").unwrap(),
            std::ffi::OsStr::new(&expected.to_string())
        );
        let (_, out, err) = eval_in("typeset -p SHLVL", state);
        assert_eq!(
            (out, err),
            (format!("export -i SHLVL={expected}\n"), String::new())
        );
    }
}

#[test]
fn arithmetic_reserves_inf_but_allows_a_variable_named_infinity() {
    expect("Infinity=5; print $(( Infinity )) $(( iNF ))", 0, "5 Inf\n");
    let (status, _, err) = eval("print $(( Inf[0] ))");
    assert_eq!((status.last, err.as_str()), (1, "zsh:1: bad base syntax\n"));
}

#[test]
fn parameter_prompt_flags_select_substitution_and_percent_expansion() {
    expect(
        "psvar=(pet); who=cat; s='%1v $who'; setopt promptsubst; print -r -- ${(%)s} ${(%%)s}; unsetopt promptpercent; print -r -- ${(%)s} ${(%%)s}; f() { local v='%N %x'; print ${(%)v}; }; f",
        0,
        "pet $who pet cat\npet $who %1v cat\nf zsh\n",
    );
}

#[test]
fn strict_unquoting_reports_missing_quotes_and_c_counts_joined_characters() {
    expect("a=(é 'two words'); print ${(c)#a}", 0, "11\n");
    for (value, quote) in [(r#"word\""#, '"'), (r"word\'", '\''), (r"word\$\'", '\'')] {
        let (status, out, err) = eval(&format!("a={value}; print ${{(QX)a}}; print lost"));
        assert_eq!(
            (status.last, out, err),
            (1, String::new(), format!("zsh:1: unmatched {quote}\n"))
        );
    }
}

#[test]
fn eval_lineno_uses_call_site_for_every_line_when_unset() {
    expect(
        "eval 'print $LINENO'\nunsetopt eval_lineno\neval 'print $LINENO\nprint $LINENO'\nemulate zsh\neval 'print $LINENO'",
        0,
        "1\n3\n3\n1\n",
    );
    expect("emulate sh\neval 'print $LINENO'", 0, "2\n");
}

#[test]
fn substitution_lines_count_on_from_the_enclosing_command() {
    // zsh keeps lineno while it runs a substitution's text (D03procsubst).
    expect(
        "\n\nprint $(print $LINENO) $(\nprint $LINENO)\nf() { print -r -- $(<$1) }\nf =(print $LINENO)\neval '\n\nprint $(print $LINENO)'",
        0,
        "3 4\n6\n3\n",
    );
}

#[test]
fn equals_substitution_files_start_with_tmpprefix() {
    // zsh gettempfile(): D03procsubst looks for $TMPPREFIX* while it runs.
    expect(
        "TMPPREFIX=$PWD/sub/pre; f() { print -r -- ${1:h:t} ${${1:t}[1,3]} ${#1:t} }; f =(:)",
        0,
        "sub pre 9\n",
    );
}

#[test]
fn closed_standard_output_warns_and_preserves_print_status() {
    expect("print silence >&-; print $?", 0, "0\n");
    let (status, out, err) = eval("(exec >&-\nprint message); print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "0\n", "zsh:2: write error: Bad file descriptor\n")
    );
}

#[test]
fn anonymous_function_supplies_argzero_to_nested_calls() {
    expect(
        "f() { print $0 }; () { unsetopt functionargzero; f; setopt functionargzero; f; }; print $0",
        0,
        "(anon)\nf\nzsh\n",
    );
}

#[test]
fn tied_declaration_arity_and_local_subscript_errors_name_the_builtin() {
    let (_, out, err) = eval(
        "typeset -T x y : extra\ntypeset -T only\nf() { local -a items; typeset items[2]=b; print $items[2]; local more[2]=a; print bad; }; f",
    );
    assert_eq!(out, "b\n");
    assert_eq!(
        err,
        "zsh:typeset:1: too many arguments for -T\nzsh:typeset:2: -T requires names of scalar and array\nf:local: more[2]: can't create local array elements\n"
    );
}

#[test]
fn hidden_local_path_array_leaves_path_alone() {
    // Expected values from zsh 5.9.
    expect(
        "PATH=/usr/bin\nf() { typeset -h path; print -r \"[$path] $PATH\"; path=(a b); print -r \"$path|$PATH\"; }; f; print -r \"$PATH|$path\"",
        0,
        "[] /usr/bin\na b|/usr/bin\n/usr/bin|/usr/bin\n",
    );
}

#[test]
fn cdpath_is_tied_both_ways_like_path() {
    // Recorded from zsh 5.9.3: `zsh -fc`.
    expect(
        "CDPATH=/usr:/var; print -r -- $cdpath; print $#cdpath",
        0,
        "/usr /var\n2\n",
    );
    expect(
        "cdpath=(/a /b); print $CDPATH; CDPATH=; print $#cdpath",
        0,
        "/a:/b\n1\n",
    );
    expect(
        "CDPATH=/outer; f() { local CDPATH=/inner; print -r -- $cdpath; }; f; print -r -- $cdpath",
        0,
        "/inner\n/outer\n",
    );
    expect(
        "cdpath=(/a /b); unset CDPATH; print $+cdpath $+CDPATH; CDPATH=/x:/y; print -r -- $cdpath; unset cdpath; print $+CDPATH",
        0,
        "0 0\n/x /y\n0\n",
    );
    expect(
        "cdpath=(/a /a /b); typeset -U cdpath; print $CDPATH; print -r -- $cdpath",
        0,
        "/a:/b\n/a /b\n",
    );
    expect("CDPATH=a:; print $#cdpath", 0, "2\n");
    expect(
        "cdpath=(); print $+CDPATH $#cdpath; cdpath+=(/b); print $CDPATH; CDPATH+=:/c; print -r -- $cdpath",
        0,
        "1 0\n/b\n/b /c\n",
    );
}

#[test]
fn colon_tied_arrays_keep_elements_with_colons() {
    // Recorded from zsh 5.9.3: the array is kept; the scalar is joined from it.
    expect(
        r#"psvar=(12:30 b); print $#psvar $PSVAR; print -P "%1v|%2v""#,
        0,
        "2 12:30:b\n12:30|b\n",
    );
    expect(
        "psvar[1]=a:b; psvar[2]=c; print -l $psvar; print $PSVAR",
        0,
        "a:b\nc\na:b:c\n",
    );
    expect("cdpath=(/a:b /c); print $#cdpath $CDPATH", 0, "2 /a:b:/c\n");
    expect("fignore=(a:b); print $#fignore", 0, "1\n");
}

#[test]
fn colon_tied_specials_are_set_empty_and_typed() {
    expect(
        "print ${+cdpath} ${+CDPATH} ${+psvar} ${+PSVAR} ${+fignore} ${+FIGNORE} ${+mailpath} ${+MAILPATH} ${+module_path} ${+MODULE_PATH}",
        0,
        "1 1 1 1 1 1 1 1 1 1\n",
    );
    expect(
        "print ${(t)cdpath} ${(t)CDPATH} ${(t)psvar} ${(t)PSVAR} ${(t)fignore} ${(t)mailpath} ${(t)module_path}",
        0,
        "array-tied-special scalar-tied-special array-tied-special scalar-tied-special array-tied-special array-tied-special array-tied-special\n",
    );
    expect(
        "typeset -p cdpath; typeset -p psvar; typeset -p PSVAR",
        0,
        "typeset -aT CDPATH cdpath=(  )\ntypeset -aT PSVAR psvar=(  )\ntypeset -T PSVAR psvar=(  )\n",
    );
}

#[test]
fn colon_tied_specials_share_scalar_and_array() {
    expect(
        "fignore=(.o .obj); print $FIGNORE; FIGNORE=.a:.b; print -r -- $fignore",
        0,
        ".o:.obj\n.a .b\n",
    );
    expect(
        "mailpath=(one two); print $MAILPATH; MAILPATH=a:b; print -r -- $mailpath",
        0,
        "one:two\na b\n",
    );
    expect(
        "psvar=(one two); print $PSVAR; PSVAR=a:b; print -r -- $psvar",
        0,
        "one:two\na b\n",
    );
    expect(
        "module_path=(/m /n); print $MODULE_PATH; MODULE_PATH=/p:/q; print -r -- $module_path",
        0,
        "/m:/n\n/p /q\n",
    );
}

#[test]
fn cdpath_from_the_environment_fills_cdpath() {
    let dir = tempdir().unwrap();
    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    state.environment.set("CDPATH", "/usr:/var".as_ref());
    let (status, out, err) = eval_in("print -r -- $cdpath; print $#cdpath", state);
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "/usr /var\n2\n", "")
    );
}

#[test]
fn cd_searches_the_tied_cdpath_array() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("zz1/x")).unwrap();
    let (status, out, err) = eval_at(
        "HOME=$PWD; cdpath=($PWD/zz1); cd x; print -r -- ${PWD#$HOME/}",
        dir.path(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "zz1/x\n", "")
    );
}

#[test]
fn an_unset_cdpath_comes_back_with_a_temporary_assignment() {
    // Recorded from zsh 5.9.3.
    expect(
        "unset CDPATH; h() { print -r - $cdpath }; CDPATH=/m:/n h; unset CDPATH; CDPATH=/z true; print ${+cdpath}",
        0,
        "/m /n\n1\n",
    );
}

#[test]
fn cd_searches_a_cdpath_that_only_the_environment_set() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("zz1/x")).unwrap();
    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    state.environment.set("CDPATH", "zz1".as_ref());
    let (status, _, err) = eval_in("cd x", state);
    assert_eq!((status.last, err.as_str()), (0, ""));
}

#[test]
fn assignment_redirections_cover_math_function_output() {
    expect(
        r#"g(){ print -r -- hi; (( 7 )) }; functions -M g 0 0 g; x=$(( g() )) > file; print -r -- "x=$x"; print -r -- "file:$(<file)""#,
        0,
        "x=7\nfile:hi\n",
    );
}

#[test]
fn special_ties_refuse_a_hidden_or_foreign_partner() {
    // Expected values from zsh 5.9.
    let (_, out, err) = eval(
        "PATH=/usr/bin:/bin\nf() { typeset -h path; typeset -T PATH path=(x); print st=$?; }; f; print P=$PATH\ng() { typeset -h fpath; local -T fpath FPATH; print st=$?; typeset -h MANPATH; typeset -T MANPATH manpath; print st=$?; }; g\ntypeset -T PATH foo; print st=$?\nh() { typeset -h path; typeset -T FOO path=(x); print st=$? $FOO; }; h; print P=$PATH\nk() { typeset -h cdpath; typeset -T CDPATH cdpath=(x); print st=$?; typeset -h module_path; typeset -T MODULE_PATH module_path=(x); print st=$?; }; k",
    );
    assert_eq!(
        out,
        "st=1\nP=/usr/bin:/bin\nst=1\nst=1\nst=1\nst=0 x\nP=/usr/bin:/bin\nst=1\nst=1\n"
    );
    assert_eq!(
        err,
        "f:typeset: PATH special parameter can only be tied to special parameter path\n\
         g:local: FPATH special parameter can only be tied to special parameter fpath\n\
         g:typeset: manpath special parameter can only be tied to special parameter MANPATH\n\
         zsh:typeset:4: PATH special parameter can only be tied to special parameter path\n\
         k:typeset: CDPATH special parameter can only be tied to special parameter cdpath\n\
         k:typeset: MODULE_PATH special parameter can only be tied to special parameter module_path\n"
    );
}

#[test]
fn subscript_ranges_leave_commas_inside_math_calls_and_expansions() {
    expect(
        "delta() { (( $1 - $2 )); }; functions -M delta 2 2; a=(nee bee sea); keys=(a bee); print ${a[1,delta(5,3)]} ${a[(i)${keys[2,2]}]}",
        0,
        "nee bee 2\n",
    );
}

#[test]
fn debug_trap_can_inspect_a_logical_list_and_return_from_its_function() {
    let (status, out, err) = eval(
        "f() {\nsetopt localtraps debugbeforecmd\ntrap '[[ $ZSH_DEBUG_CMD == *halt* ]] && return 9' DEBUG\nprint first && true\nprint halt\n}; f",
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (9, "first\n", "")
    );
}

#[test]
fn quoted_association_keys() {
    expect(
        r#"typeset -A a; a['one two']=first; a["three four"]=second
           key='five ] six'; a[$key]=third; a["$key"]=fourth
           print -r -- $a['one two'] ${a["three four"]} $a[$key] $a["$key"]"#,
        0,
        "first second third fourth\n",
    );
}

// V12zparseopts' order_assoc; a nested ${(P)name} names the
// parameter, so the outer subscript selects from it inside double quotes too.
#[test]
fn quoted_nested_indirect_reference_takes_the_outer_subscript() {
    expect(
        r#"typeset -A o; o=(b 1 x 2); n=o; a=(p q r); m=a
           print -r -- "<${${(P)n}[x]}>" "<${(q-)${(P)n}[b]}>" "<${${(P)m}[2]}>" "<${${a}[2]}>" "<${${(P)n}}>""#,
        0,
        "<2> <1> <q> < > <2 1>\n",
    );
}

// (q+) quotes as quotedzputs: = # ^ ~ are special anywhere.
#[test]
fn quote_plus_quotes_words_with_special_characters_inside() {
    expect(
        r#"x=--foo=; y=a#b; z=a^b; w=a~b; v=a%b; print -r -- ${(q+)x} ${(q+)y} ${(q+)z} ${(q+)w} ${(q+)v} ${(q-)x}"#,
        0,
        "'--foo=' 'a#b' 'a^b' 'a~b' a%b --foo=\n",
    );
}

#[test]
fn nested_association_keys_preserve_escaped_quotes() {
    expect(
        r#"typeset -A a; typeset -g "a[x\"y]"=plain; typeset -g 'a[x\"y]'=escaped
           print -r -- "$a[x\"y]" $a[x\"y] $a[$a[(i)x\"y]] "$a[$a[(i)x\"y]]""#,
        0,
        "plain escaped escaped plain\n",
    );
}

#[test]
fn literal_association_keys_keep_escaped_wildcards() {
    expect(
        r#"typeset -A map; map[(e)*]=wild; map[\*]=escaped; map[\]]=bracket; print -r -- $map[(e)*] $map[\*] $map[\]]"#,
        0,
        "wild escaped bracket\n",
    );
}

#[test]
fn math_callback_adds_one_frame_and_restores_the_caller() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    let outer = sh.eval_context.clone();
    sh.evaluate(
        b"capture_frames() { frames=( $zsh_eval_context ); }; functions -M capture_frames; capture_frames",
        "test",
        &fds,
    ).unwrap();
    let direct = sh.get("frames").unwrap().fields();
    sh.math("capture_frames()").unwrap();
    let mut callback = sh.get("frames").unwrap().fields();
    assert_eq!(sh.eval_context, outer);
    assert_eq!(callback.len(), direct.len() + 1);
    callback.remove(outer.len());
    assert_eq!(callback, direct);
}

#[test]
fn math_functions_receive_numeric_arguments_or_one_raw_string() {
    expect(
        "add() { (( $1 + $2 )); }; width() { (( $#1 )); }; functions -M total 2 2 add; functions -Ms chars 1 1 width; print $(( total(3,2*4) )) $(( chars(a, b) )); functions +M total",
        0,
        "11 4\n",
    );
}

#[test]
fn recursive_math_functions_return_values_and_stop_at_funcnest() {
    // Exercise the embedding API with the Windows executable's 1 MiB stack.
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(check_math_recursion)
        .unwrap()
        .join()
        .unwrap();
}

fn check_math_recursion() {
    expect(
        "fact() { (( $1 <= 1 ? 1 : $1 * fact($1 - 1) )); }; functions -M fact 1 1; print $(( fact(15) ))",
        0,
        "1307674368000\n",
    );
    let (status, out, err) = eval(
        "FUNCNEST=50; again() { print -r -- $1; (( again($1 + 1) )); }; functions -M again 1 1; (( 7 )); print $(( again(1) )); print after $?",
    );
    assert_eq!(status.last, 0, "{err}");
    let calls: String = (1..=50).map(|n| format!("{n}\n")).collect();
    assert_eq!(out, format!("{calls}0\nafter 0\n"));
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(
        err.contains("maximum nested function level reached"),
        "{err}"
    );
}

#[test]
fn posix_local_tagging_preserves_the_parent_and_the_nameref_placeholder() {
    let (status, out, err) = eval(
        r#"setopt posixbuiltins typesettounset; outer=value; f() { typeset -h +g -m '*'; unset -m '*'; typeset -t tag; typeset +; }; f; print $outer; typeset -n ptr; typeset -t ptr; typeset -p ptr"#,
    );
    assert_eq!(
        (status.last, out.as_str()),
        (0, "local tagged tag\nvalue\ntypeset -n ptr\n")
    );
    assert_eq!(err, "zsh:1: ptr: can't change type of a named reference\n");
}

#[test]
fn missing_command_handler_gets_arguments_in_a_subshell() {
    expect(
        "path=(); state=outer; command_not_found_handler() { state=inner; print -l -- \"$@\"; return 42; }; missing 'two words'; print $? $state",
        0,
        "missing\ntwo words\n42 outer\n",
    );
}

#[cfg(unix)]
fn executable_fixture(dir: &std::path::Path, name: &str, bytes: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
#[test]
fn executable_text_falls_back_to_sh_plainly_and_via_exec() {
    let dir = tempdir().unwrap();
    executable_fixture(dir.path(), "plain", b"echo text-script \"$#\" \"$1\"\n");
    for prefix in ["", "exec "] {
        let (status, out, err) = eval_at(&format!("{prefix}./plain 'two words' c"), dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "text-script 2 two words\n", "")
        );
    }
}

#[cfg(unix)]
#[test]
fn binary_headers_are_refused_at_launch() {
    let dir = tempdir().unwrap();
    for bytes in [b"ABC\x01\0echo BAD\n".as_slice(), b"\x7fELF\n\x01\0"] {
        executable_fixture(dir.path(), "binary", bytes);
        for invocation in ["./binary", "exec ./binary"] {
            let (status, out, err) = eval_at(invocation, dir.path());
            assert_eq!(status.last, 126, "{out} {err}");
            assert!(out.is_empty(), "{out}");
            assert!(!err.contains("BAD"), "{err}");
        }
    }
}

#[cfg(unix)]
#[test]
fn slashless_shebang_retries_with_the_interpreter_from_path() {
    let dir = tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    executable_fixture(
        &bin,
        "fixture-runner",
        b"#!/bin/sh\necho \"$#\" \"$1\" \"${2##*/}\" \"$3\"\n",
    );
    executable_fixture(dir.path(), "script", b"#!fixture-runner -a b\n");
    let (status, out, err) = eval_at("path=($PWD/bin); ./script arg", dir.path());
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "3 -a b script arg\n", "")
    );
}

#[cfg(windows)]
#[test]
fn colon_separated_path_prefix_finds_commands_in_both_directories() {
    let dir = tempdir().unwrap();
    for (parent, executable) in [("bin", "runner.exe"), ("tools", "script.exe")] {
        fs::create_dir(dir.path().join(parent)).unwrap();
        fs::write(dir.path().join(parent).join(executable), []).unwrap();
    }
    let (status, out, err) = eval_at(
        r#"path=(.); PATH=$PWD/bin:$PWD/tools whence -p runner script; print -r -- $path"#,
        dir.path(),
    );
    let lines: Vec<_> = out.lines().map(|line| line.replace('\\', "/")).collect();
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(err, "");
    assert_eq!(lines.len(), 3, "{out}");
    assert!(
        lines[0].to_ascii_lowercase().ends_with("/bin/runner.exe"),
        "{out}"
    );
    assert!(
        lines[1].to_ascii_lowercase().ends_with("/tools/script.exe"),
        "{out}"
    );
    assert_eq!(lines[2], ".");
}

#[test]
fn autoloaded_function_lists_and_applies_output_redirections() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("report"),
        b"report() { print saved; } 1>result\n",
    )
    .unwrap();
    let (status, out, err) = eval_at(
        r#"fpath=(.); autoload -Uk report; report; functions report"#,
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(err, "");
    assert_eq!(fs::read(dir.path().join("result")).unwrap(), b"saved\n");
    assert_eq!(out, "report () {\n\tprint saved\n} > result\n");
}

#[test]
fn failed_redirections_print_the_system_error_text() {
    let dir = tempdir().unwrap();
    std::fs::create_dir(dir.path().join("d")).unwrap();
    std::fs::write(dir.path().join("f"), "x").unwrap();
    let long = "a".repeat(300);
    for (source, text) in [
        (
            "exec >./missing/path",
            "No such file or directory: ./missing/path",
        ),
        ("print x >missing/a", "No such file or directory: missing/a"),
        (": <missing", "No such file or directory: missing"),
        (
            "exec {fd}>missing/b",
            "No such file or directory: missing/b",
        ),
        ("print x >''", "No such file or directory: "),
        ("print x >d", "Is a directory: d"),
        ("print x >>d", "Is a directory: d"),
        ("print x >f/a", "Not a directory: f/a"),
        (": <f/a", "Not a directory: f/a"),
        ("setopt noclobber; print x >d", "File exists: d"),
        ("setopt noclobber; print x >f", "File exists: f"),
        ("print x >&9", "9: Bad file descriptor"),
        (
            &format!("print x >{long}"),
            &format!("File name too long: {long}"),
        ),
    ] {
        let (status, out, err) = eval_at(source, dir.path());
        assert_eq!((status.last, out.as_str()), (1, ""), "{source}");
        assert_eq!(err, format!("zsh:1: {text}\n"), "{source}");
    }
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_loop_is_named_without_the_error_number() {
    let dir = tempdir().unwrap();
    std::os::unix::fs::symlink("loop", dir.path().join("loop")).unwrap();
    let (_, _, err) = eval_at("print x >loop", dir.path());
    assert_eq!(err, "zsh:1: Too many levels of symbolic links: loop\n");
}

#[cfg(unix)]
#[test]
fn launch_enoent_for_an_existing_executable_is_command_not_found() {
    use std::os::unix::fs::PermissionsExt;
    // A missing ELF loader makes launch fail with ENOENT after the program
    // has passed lookup.
    let dir = tempdir().unwrap();
    let mut program = fs::read("/bin/sh").unwrap();
    let loader = program.windows(4).position(|w| w == b"/ld-").unwrap();
    program[loader + 1] = b'?';
    let tool = dir.path().join("tool");
    fs::write(&tool, program).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    for (source, message) in [
        ("./tool", "No such file or directory: ./tool"),
        ("PATH=$PWD; tool", "command not found: tool"),
    ] {
        let (status, out, err) = eval_at(source, dir.path());
        assert_eq!(status.last, 127, "{source}: {err}");
        assert!(out.is_empty(), "{out}");
        assert!(err.contains(message), "{err}");
    }
    let (status, out, err) = eval_at(
        "PATH=$PWD; command_not_found_handler() { print HANDLER $1; return 9; }; tool",
        dir.path(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (9, "HANDLER tool\n", "")
    );
}

#[cfg(unix)]
#[test]
fn missing_shebang_interpreter_reports_126_without_running_the_handler() {
    let dir = tempdir().unwrap();
    for (header, name) in [
        ("#!/bin/sh\r", "/bin/sh^M"),
        ("#!nosuchinterp", "nosuchinterp"),
    ] {
        executable_fixture(
            dir.path(),
            "badinterp",
            format!("{header}\necho ran\n").as_bytes(),
        );
        for invocation in ["badinterp", "exec badinterp"] {
            let (status, out, err) = eval_at(
                &format!(
                    "path=($PWD); command_not_found_handler() {{ print HANDLER; return 9; }}; {invocation}"
                ),
                dir.path(),
            );
            assert_eq!(status.last, 126, "{invocation}: {out} {err}");
            assert!(out.is_empty(), "{out}");
            assert!(
                err.contains(&format!(
                    "bad interpreter: {name}: No such file or directory"
                )),
                "{err}"
            );
        }
    }
}

#[test]
fn debug_before_command_can_skip_assignment_and_restore_errexit() {
    expect(
        "f() {\nsetopt localtraps debugbeforecmd\ntrap '(( LINENO == 4 )) && setopt errexit' DEBUG\nx=keep\nx=discard\nprint $x $options[errexit]\n}; f",
        0,
        "keep off\n",
    );
}

#[test]
fn runtime_noexec_skips_expansion_redirections_and_background_jobs() {
    expect(
        "(setopt noexec; print ${absent?bad} >output; false &); print $?; [[ ! -e output ]]",
        0,
        "0\n",
    );
}

#[cfg(unix)]
#[test]
fn whence_lists_requested_symlink_hops_and_ignores_cycles() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("end"), b"").unwrap();
    fs::set_permissions(root.join("end"), fs::Permissions::from_mode(0o700)).unwrap();
    for (target, link) in [("end", "middle"), ("middle", "start"), ("cycle", "cycle")] {
        symlink(target, root.join(link)).unwrap();
    }
    let (status, out, err) = eval_at(
        "path=($PWD); whence -S start; whence -s start; whence -s cycle",
        &root,
    );
    assert_eq!(status.last, 1);
    assert!(err.is_empty(), "{err}");
    let base = root.display();
    assert_eq!(
        out,
        format!("{base}/start -> {base}/middle -> {base}/end\n{base}/start -> {base}/end\n")
    );
}

#[test]
fn ksh_filename_group_is_distinct_from_a_trailing_qualifier() {
    expect(
        "setopt kshglob; : >word; print @(word) @(word)(.)",
        0,
        "word word\n",
    );
}

#[test]
fn pattern_subscripts_search_for_each_endpoint_and_occurrence() {
    expect(
        "word=ténébreux; a=(aye nay aye aye); print ${word[(r)én,(R)éb]} ${word[(rb:3:)é,-1]} ${word[(rn:2:)é,-1]}; print $a[(n:2:I)aye] $a[(ib:2:)aye]",
        0,
        "énéb ébreux ébreux\n3 3\n",
    );
}

#[test]
fn missing_search_endpoints_span_the_array() {
    expect(
        r#"a=(a b c)
        print -r -- "[$a[(R)x,(r)y]]" "[$a[(R)x,(r)a]]" "[$a[(R)c,(r)y]]"
        a[(R)x,(r)y]=(new pair)
        print -r -- $a
        a=()
        print -r -- "[$a[(R)x,(r)y]]"
        a[(R)x,(r)y]=(a b c)
        print -r -- $a"#,
        0,
        "[a b c] [a] [c]\nnew pair\n[]\na b c\n",
    );
}

#[test]
fn missing_search_endpoints_with_ksh_zero_subscript() {
    expect(
        r#"a=(a b c)
        setopt kshzerosubscript
        print -r -- "[$a[(R)x,(r)y]]" "[$a[1,(R)y]]" "[$a[(R)x,(R)y]]" "[$a[(R)a,(R)y]]"
        a[1,(R)y]=new
        print -r -- $a"#,
        0,
        "[a b c] [] [a] []\nnew a b c\n",
    );
}

#[test]
fn missing_search_endpoints_with_ksh_arrays() {
    expect(
        r#"setopt ksharrays
        a=(a b c)
        print -r -- "[${a[(R)x,(r)y]}]" "[${a[0,(R)y]}]" "[${a[(R)x,(R)y]}]" "[${a[(R)b,(r)y]}]" "[${a[(R)x,(r)b]}]"
        print -r -- ${a[(i)b]} ${a[(I)x]} ${a[(i)y]} ${a[(I)b]}
        a[(R)x,(r)b]=(front)
        print -r -- ${a[@]}
        a[(R)c,(r)y]=(back)
        print -r -- ${a[@]}
        a[(r)x,(r)y]=(new)
        print -r -- ${a[@]}"#,
        0,
        "[a b c] [] [] [b c] [a b]\n1 0 3 1\nfront c\nfront back\nfront back new\n",
    );
}

#[test]
fn approximate_patterns_count_edits_and_ksh_groups_are_scoped() {
    expect(
        "setopt extendedglob kshglob; [[ abcd == (#a2)abXX && dcba != (#a2)abcd && dcba == (#a3)abcd ]] || exit 3; [[ ababa == *(ab)?(a) && xy != +(x) && p == !(x) ]]",
        0,
        "",
    );
}

#[test]
fn parameter_quoting_escapes_double_quotes_and_minimizes_single_quotes() {
    expect(
        r#"v="isn't \$5"; print -r -- ${(qqq)v} ${(q-)v}"#,
        0,
        "\"isn't \\$5\" isn\\''t $5'\n",
    );
}

#[test]
fn exporting_a_tie_exports_only_the_scalar() {
    expect(
        "f() { local -xT LIST items; items=(a b); typeset -p LIST items; }; f",
        0,
        "local -xT LIST items=( a b )\ntypeset -aT LIST items=( a b )\n",
    );
}

#[test]
fn d01_primary_hook_can_select_fallback_for_each_direction() {
    expect(
        r#"
        hash -d project=$PWD
        zsh_directory_name() {
            zsh_directory_name_functions=(lookup_$1)
            return 1
        }
        lookup_n() { [[ $2 = project ]] && reply=(/dynamic) }
        lookup_d() { [[ $2 = $PWD ]] && reply=(project ${#2}) }
        print -P %~
        print ~[project]/src
    "#,
        0,
        "~[project]\n/dynamic/src\n",
    );
}

#[test]
fn d01_dynamic_names_expand_both_ways_and_decline_unknown_names() {
    let (status, out, err) = eval(
        r#"
        hash -d start=$PWD
        zsh_directory_name() {
            emulate -L zsh
            setopt extendedglob
            local -a match mbegin mend
            if [[ $1 = n && $2 = proj ]]; then
                reply=(/work/tree)
            elif [[ $1 = n && $2 = team/lib ]]; then
                reply=(/other)
            elif [[ $1 = d && $2 = (#b)(*)/sub ]]; then
                reply=(proj ${#match[1]})
            else
                return 1
            fi
        }
        print ~[proj]/src ~[team/lib]/test
        cd sub
        print -P '%~ %c %2~'
        cd ..
        print -P %~
        setopt nonomatch
        print ~[missing]/src
        unsetopt nonomatch
        print ~[missing]/src
    "#,
    );
    assert_eq!(
        out,
        "/work/tree/src /other/test\n~[proj]/sub sub ~[proj]/sub\n~start\n~[missing]/src\n"
    );
    assert_eq!(status.last, 1);
    assert!(
        err.ends_with("no directory expansion: ~[missing]\n"),
        "{err}"
    );
}

#[test]
fn d01_prompt_measures_the_rendered_name_in_cells() {
    expect(
        r#"
        setopt multibyte
        zsh_directory_name() { reply=("$label" ${#2}) }
        label=界
        print -P '%~%(5l.y.n)%(7l.y.n)'
        print -P '%4>!>%~'
        label=é
        print -P '%~%(5l.y.n)'
        label=ab
        print -P '%~%(5l.y.n)'
    "#,
        0,
        "~[界]yn\n~[!\n~[é]n\n~[ab]y\n",
    );
}

#[test]
fn d01_nested_prompt_uses_static_fallback_and_only_runs_selected_hooks() {
    expect(
        r#"
        hash -d base=$PWD
        zsh_directory_name() { return 1 }
        zsh_directory_name_functions=(lookup)
        lookup() {
            nested=${(%):-%~}
            (( ++calls ))
            reply=("$nested" ${#2})
        }
        false
        print -P '%%~ %(?.%~.no) %~ %?'
        print $calls
        print ${(%):-%~}
    "#,
        0,
        "%~ no ~[~base] 1\n1\n~[~base]\n",
    );
}

#[test]
fn prompt_print_uses_command_location_status_and_named_directory() {
    expect(
        "SHLVL=1; hash -d here=$PWD\nfalse\nprint -P '%~ %1L %? %N:%i %% %)'",
        0,
        "~here 1 1 zsh:3 % )\n",
    );
}

#[test]
fn print_rejects_closed_numbered_descriptor() {
    let (status, out, err) = eval("print -u3 nowhere");
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(err, "zsh:print:1: bad file number: 3\n");
}

#[test]
fn select_sets_reply_and_handles_eof_after_reading_a_choice() {
    let (status, out, err) =
        eval("COLUMNS=20; PS3='pick '; select v in aa bb; do print -- $v/$REPLY; done <<<'2'");
    assert_eq!((status.last, out.as_str()), (0, "bb/2\n"));
    assert_eq!(err, "1) aa    2) bb    \npick pick \n");
}

#[test]
fn xtrace_uses_outer_stderr_for_simple_commands_and_local_stderr_for_groups() {
    let (status, out, err) =
        eval("PS4='%N:%i '; set -x\nprint 'a b' 2>trace\n{ print c; } 2>>trace\nset +x\n<trace");
    assert_eq!((status.last, out.as_str()), (0, "a b\nc\nzsh:3 print c\n"));
    assert_eq!(err, "zsh:2 print 'a b'\nzsh:4 set +x\n");
}

#[test]
fn emulation_command_restores_options_and_keeps_assignments() {
    expect(
        "setopt banghist; emulate -R sh -c 'v=${options[banghist]}; [[ -o shwordsplit ]]' || exit 4; print $v $options[banghist] $options[shwordsplit]",
        0,
        "off on off\n",
    );
}

#[test]
fn read_file_substitution_bypasses_readnullcmd() {
    expect(
        "print file >data; READNULLCMD=custom; custom() { print sentinel; }; print -- \"$(<data)\"; <data",
        0,
        "file\nsentinel\n",
    );
}

#[test]
fn global_alias_reparses_pipeline_but_preserves_quoted_operands() {
    expect(
        r#"alias -g 'send=| read result'; eval 'print marker send'; print $result; eval "print 'send'"; unalias send; eval 'print send'"#,
        0,
        "marker\nsend\nsend\n",
    );
}

#[test]
fn c04_function_calls_in_the_same_eval_precede_new_aliases() {
    let (status, out, err) = eval(
        r#"path=(); eval 'alias alpha="bogus one" beta="missing two"
function alpha beta { print -r -- $0; }
alpha
beta
bogus
missing'"#,
    );
    assert_eq!(status.last, 127);
    assert_eq!(out, "alpha\nbeta\n");
    assert_eq!(
        err,
        "(eval):5: command not found: bogus\n(eval):6: command not found: missing\n"
    );
}

#[test]
fn c04_command_string_sees_new_alias_only_in_later_input() {
    let dir = tempdir().unwrap();
    let mut state = new_runtime("zsh", dir.path().to_owned(), &[]);
    state.eval_context = vec!["cmdarg".into()];
    let (status, out, err) = eval_in(
        r#"path=(); alias alpha="print alias"; function alpha { print -r -- $0; }; alpha; eval alpha"#,
        state,
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "alpha\nalias\n", "")
    );
}

#[test]
fn c04_function_keyword_keeps_names_literal_and_expands_body_aliases() {
    expect(
        r#"path=(); alias label="print alias" other="print ignored" body="print -r --"
eval 'function label other { body $0; }; unalias body; \label; \other; label'"#,
        0,
        "label\nother\nalias\n",
    );
}

#[test]
fn alias_after_substitution_assignment_is_read_with_function() {
    expect(
        r#"alias a='print yes'
eval 'f() { x=$(print hi) a arg; x=`print hi` a arg; x=${zz:-hi} a arg; x=$((1+2)) a arg; $(print print) a; }; unalias a; f'"#,
        0,
        "yes arg\nyes arg\nyes arg\nyes arg\na\n",
    );
}

// A worker inherits DEBUG traps. Changing the alias before the command runs
// must leave the command text already read by the parent alone.
fn run_read_alias_job(sh: &mut Prompt, source: &str, trap: &str) -> (i32, String, String) {
    assert_eq!(sh.eval(trap), 0);
    let script = zeta_parse::parse(source).unwrap();
    let status = run_with(
        &script,
        source,
        "zsh",
        &mut sh.session.shell.state,
        sh.fds.clone(),
        false,
    );
    (status.last, sh.take_out(), sh.take_err())
}

#[test]
fn self_referential_alias_direct_job_expands_once() {
    let mut sh = prompt(None);
    assert_eq!(sh.eval("alias print='print X'"), 0);
    let source = sh.session.shell.alias_input(b"print a").unwrap();
    let (status, out, err) = run_read_alias_job(
        &mut sh,
        str::from_utf8(&source).unwrap(),
        r#"trap "alias print='print X '" DEBUG"#,
    );
    assert_eq!((status, out.as_str(), err.as_str()), (0, "X a\n", ""));
}

fn check_interactive_alias_job(lines: &[&str]) {
    let mut sh = prompt(None);
    for line in [
        "alias print='print X'",
        "trap 'if [[ $ZSH_DEBUG_CMD == print* ]]; then job_command=$ZSH_DEBUG_CMD; fi' DEBUG",
    ]
    .into_iter()
    .chain(lines.iter().copied())
    {
        assert!(matches!(
            sh.session.submit(line.as_bytes(), false).unwrap(),
            session::InputResult::Complete
        ));
        assert_eq!(sh.session.shell.last, 0, "{line}");
    }
    assert_eq!(sh.take_out(), "X a\n");
    assert_eq!(sh.take_err(), "");
    let source = sh.session.shell.get("job_command").unwrap().scalar();
    let (status, out, err) = run_read_alias_job(
        &mut sh,
        str::from_utf8(&source).unwrap(),
        r#"trap "alias print='print X '" DEBUG"#,
    );
    assert_eq!((status, out.as_str(), err.as_str()), (0, "X a\n", ""));
}

#[test]
fn self_referential_alias_interactive_job_expands_once() {
    check_interactive_alias_job(&["print a"]);
}

#[test]
fn self_referential_alias_function_job_expands_once() {
    check_interactive_alias_job(&["f() { print a; }", "f"]);
}

#[test]
fn self_referential_alias_job_preserves_redirection_order() {
    let mut sh = prompt(None);
    assert_eq!(
        sh.eval("setopt noclobber nomultios; alias print='print X >alias.out'"),
        0
    );
    let source = sh
        .session
        .shell
        .alias_input(b"print a >caller.out")
        .unwrap();
    let (status, out, err) = run_read_alias_job(
        &mut sh,
        str::from_utf8(&source).unwrap(),
        r#"trap "alias print='print X >alias.out '" DEBUG"#,
    );
    assert_eq!((status, out.as_str(), err.as_str()), (0, "", ""));
    assert_eq!(fs::read(sh._dir.path().join("alias.out")).unwrap(), b"");
    assert_eq!(
        fs::read(sh._dir.path().join("caller.out")).unwrap(),
        b"X a\n"
    );
}

#[test]
fn aliases_in_substitutions_use_execution_time_definitions() {
    for source in [
        "alias echo='print new'; print $(echo old) `echo old`",
        "f() { alias echo='print new'; print $(echo old) `echo old`; }; f",
    ] {
        expect(source, 0, "new old new old\n");
    }
    expect(
        "alias echo='print new'\neval 'f() { print $(echo old) `echo old`; }; unalias echo; f'",
        0,
        "old old\n",
    );
}

#[test]
fn nested_alias_delimiters_close_in_caller() {
    for (source, expected) in [
        (
            "alias a='print $('\neval 'print \"$(a print left))$(a print right))\"'",
            "leftright\n",
        ),
        ("alias a='print `'\neval 'a print yes`'", "yes\n"),
        ("alias a='print ${zz:-'\neval 'a yes}'", " yes\n"),
        ("alias a='(( x ='\neval 'a 4 )); print $x'", "4\n"),
        (
            "alias a='print $('\neval 'print $(a print inner) more)'",
            "inner more\n",
        ),
        (
            "alias a='print $('\neval 'print \"$(a print inner))\"'",
            "inner\n",
        ),
        (
            "alias a='print `'\neval 'print $(a print inner`)'",
            "inner\n",
        ),
        ("alias a='(( x ='\neval 'print $(a 4 )); print $x)'", "4\n"),
    ] {
        expect(source, 0, expected);
    }
}

#[test]
fn alias_closing_delimiters() {
    expect(
        "alias -g E='hi) tail'\neval 'print $(print ok E; print end'",
        0,
        "ok Ehi tail\nend\n",
    );
    expect(
        r#"alias a='print ok)'; aprint() { print got "$@"; }
eval 'print $(print prev; a; print end'"#,
        0,
        "prev got ok\nend\n",
    );
    expect(
        "alias -g E='hi)'\neval 'print $(print ok E; print end'",
        0,
        "ok Ehi\nend\n",
    );
    for source in [
        "alias a='print ok`'\neval 'print `a'",
        "alias -g E='}'\neval 'print ${zz:-hi E'",
        "alias -g E=')'\neval 'print $(print hi E; print end'",
        "alias -g E='))'\neval '(( x=4 E; print $x'",
    ] {
        let (status, out, err) = eval(source);
        assert_eq!((status.last, out.as_str()), (1, ""), "{source}: {err}");
        assert!(!err.is_empty());
    }
}

#[test]
fn alias_token_boundary_substitution_closed_by_caller() {
    let (status, out, err) = eval("alias foo='echo $('\neval 'foo echo this just works, OK\\?)'");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "this just works, OK?\n", "")
    );
}

#[test]
fn alias_token_boundary_posixaliases_bang() {
    let (status, out, err) = eval(
        "( alias '!=echo This command has the argument'\n\
         eval 'print Without\n! true'\n\
         setopt posixaliases\n\
         eval 'print With\n! true' )",
    );
    assert_eq!(status.last, 1, "{out}{err}");
    assert_eq!(out, "Without\nThis command has the argument true\nWith\n");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn alias_token_boundary_quoted_control() {
    let (status, out, err) = eval("alias foo=print\neval 'foo yes; \\foo no'");
    assert_eq!((status.last, out.as_str()), (127, "yes\n"));
    assert!(err.contains("command not found: foo"), "{err}");

    let (status, out, err) = eval("alias '!=print expanded'\neval 'print start\n!\nprint end \\!'");
    assert_eq!(status.last, 0, "{out}{err}");
    assert_eq!(out, "start\nexpanded\nend !\n");
    assert!(err.is_empty(), "{err}");

    let (status, out, err) = eval("alias foo=print\neval 'print foo'");
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "foo\n", ""));

    let (status, out, err) = eval("alias foo='print '\nalias bar=ready\neval 'foo bar'");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "ready\n", "")
    );
}

#[test]
fn debug_positions_across_source_and_function() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("lib"), "\nf() {\n  true && true\n}\nf\n").unwrap();
    for (mode, expected) in [
        (
            "setopt",
            "4 source ./lib\n2 zsh:4 ./lib:0 f () {\n\ttrue && true\n}\n5 zsh:4 ./lib:0 f\n1 ./lib:5 ./lib:2 true && true\n",
        ),
        (
            "unsetopt",
            "2\n2 zsh:4 ./lib:0\n1 ./lib:5 ./lib:2\n5 zsh:4 ./lib:0\n4\n",
        ),
    ] {
        let script = format!(
            "{mode} debugbeforecmd\ntrap 'print -r -- $LINENO $funcfiletrace[1] $funcsourcetrace[1] $ZSH_DEBUG_CMD' DEBUG\n\nsource ./lib"
        );
        let (status, out, err) = eval_at(&script, dir.path());
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, expected, "{mode}");
    }
}

#[test]
fn debug_positions_after_short_circuit_and_group() {
    expect(
        "unsetopt debugbeforecmd\ntrap 'print $LINENO $ZSH_DEBUG_CMD' DEBUG\ntrue && true || false\n{\n  true\n}",
        0,
        "2\n3\n5\n4\n",
    );
}

#[test]
fn debug_positions_nested_term() {
    let dir = tempdir().unwrap();
    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    // Interactive shells ignore an unhandled self-TERM even if dispatch regresses.
    state.options.insert_id(opt!("interactive"));
    let (status, out, err) = eval_in(
        "trap 'print term $LINENO $ZSH_DEBUG_CMD; kill -TERM $$' TERM\ntrap 'kill -TERM $$; print debug $LINENO $ZSH_DEBUG_CMD' DEBUG\ntrue",
        state,
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "term 3 true\ndebug 3 true\n", "")
    );
}

#[test]
fn debug_handler_reports_the_calling_function_and_relative_line() {
    expect(
        "f() {\nsetopt localtraps; unsetopt debugbeforecmd\nh() { print $functrace[1] }\ntrap h DEBUG\n:\n}; f",
        0,
        "f:3\nf:4\n",
    );
}

#[test]
fn return_with_errexit_dispatches_local_error_trap() {
    expect(
        "(f() { setopt localtraps errexit; trap 'print failed' ZERR; return 5; }; f; print unreachable); print $?",
        0,
        "failed\n5\n",
    );
}

#[test]
fn equals_uses_the_shell_path_only_for_unquoted_words() {
    let dir = tempdir().unwrap();
    let name = if cfg!(windows) { "probe.exe" } else { "probe" };
    let exe = dir.path().join(name);
    fs::write(&exe, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let (status, out, err) = eval_at(
        "path=($PWD); print -r -- =probe '=probe'; unsetopt equals; print =probe",
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert!(err.is_empty(), "{err}");
    assert_eq!(
        out.to_lowercase(),
        format!(
            "{} =probe\n=probe\n",
            String::from_utf8_lossy(&word::directory_bytes(&exe))
        )
        .to_lowercase()
    );
}

#[test]
fn autocd_changes_directory_for_a_bare_command() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let mut state = new_runtime("zsh", dir.path().to_owned(), &[]);
    // Only a shell that reads its standard input can have the option.
    state.options.insert_id(opt!("shinstdin"));
    let (status, out, err) = eval_in(
        r#"start=$PWD; path=(); cdpath=()
        sub 2>/dev/null; print $?
        setopt AUTO_CD AUTO_PUSHD
        sub() { print function; }
        sub; unfunction sub
        sub arg 2>/dev/null; print $?
        command_not_found_handler() { print "missing:$1"; return 23; }
        absent; print $?
        chpwd() { print changed; }
        sub && [[ $PWD = $start/sub && $OLDPWD = $start && $dirstack[1] = $start ]]"#,
        state,
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "127\nfunction\n127\nmissing:absent\n23\nchanged\n");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn autocd_changes_directory_in_a_stdin_session() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let mut input = tempfile().unwrap();
    input
        .write_all(b"setopt AUTO_CD; path=(); cdpath=(); sub\n")
        .unwrap();
    input.rewind().unwrap();
    let fds = Descriptors::from([
        (0, Some(Arc::new(input))),
        (2, Some(Arc::new(tempfile().unwrap()))),
    ]);
    let mut session = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    session.shell.host = Some(Default::default());
    session.shell.options.remove_id(opt!("interactive"));
    session.read_script_input().unwrap();
    assert_eq!(session.shell.last, 0);
    assert_eq!(session.shell.cwd, dir.path().join("sub"));
}

#[test]
fn pushdtohome_uses_home_instead_of_the_top_entry() {
    expect(
        r#"HOME=$PWD; cd sub && dirs "$PWD" && setopt PUSHD_TO_HOME && pushd && dirs"#,
        0,
        "~ ~/sub ~/sub\n",
    );
}

#[test]
fn pushdminus_exchanges_both_index_directions() {
    let dir = tempdir().unwrap();
    for entry in ["first", "middle", "last"] {
        fs::create_dir(dir.path().join(entry)).unwrap();
    }
    for (index, target) in [("+1", "middle"), ("-1", "first")] {
        let (status, _, err) = eval_at(
            &format!(
                "start=$PWD; dirs first middle last; setopt PUSHD_MINUS; \
                 pushd {index} && [[ $PWD = $start/{target} ]]"
            ),
            dir.path(),
        );
        assert_eq!(status.last, 0, "{index}: {err}");
    }
}

#[test]
fn pushdsilent_suppresses_automatic_stack_output() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    state.options.insert_id(opt!("interactive"));
    let (status, out, err) = eval_in(
        r#"HOME=$PWD; setopt PUSHD_SILENT
        pushd sub && popd && dirs && unsetopt PUSHD_SILENT && pushd sub"#,
        state,
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "~\n~/sub ~\n");
}

#[test]
fn pushdignoredups_keeps_one_copy_when_revisiting_directories() {
    expect(
        r#"HOME=$PWD; setopt PUSHD_IGNORE_DUPS
        pushd sub && pushd .. && pushd sub && dirs"#,
        0,
        "~/sub ~\n",
    );
}

#[test]
fn posixcd_treats_signed_numbers_as_directory_names() {
    let dir = tempdir().unwrap();
    for entry in ["+1", "-1", "stack"] {
        fs::create_dir(dir.path().join(entry)).unwrap();
    }
    for command in ["cd", "pushd"] {
        for operand in ["+1", "-1"] {
            let (status, _, err) = eval_at(
                &format!(
                    "start=$PWD; dirs stack; setopt POSIX_CD; \
                     {command} {operand} && [[ $PWD = $start/{operand} ]]"
                ),
                dir.path(),
            );
            assert_eq!(status.last, 0, "{command} {operand}: {err}");
        }
    }
}

#[test]
fn cd_and_chdir_replace_a_part_of_the_directory() {
    // Checked against zsh 5.9.3.
    let dir = tempdir().unwrap();
    for entry in ["zz1/x", "zz2/x", "zz2/zz1"] {
        fs::create_dir_all(dir.path().join(entry)).unwrap();
    }
    let (status, out, err) = eval_at(
        r#"HOME=$PWD
        cd zz1/x; cd zz1 zz2; dirs; chdir zz2 zz1; dirs; pushd zz1/ zz2/; dirs
        chdir nosuch other; print $?; chdir a b c; print $?; popd a b; print $?
        whence -w chdir; disable chdir; whence -w chdir"#,
        dir.path(),
    );
    assert_eq!(
        out,
        "~/zz2/x\n~/zz1/x\n~/zz2/x ~/zz1/x\n1\n1\n1\nchdir: builtin\nchdir: none\n"
    );
    assert_eq!(
        err,
        "zsh:chdir:3: string not in pwd: nosuch\nzsh:chdir:3: too many arguments\n\
         zsh:popd:3: too many arguments\n"
    );
    assert_eq!(status.last, 1);
}

#[test]
fn cd_prints_the_directory_for_a_person_or_posix_cd_only() {
    // Checked against zsh 5.9.3. A script reads nothing from `cd -`.
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("zz1/x")).unwrap();
    let (status, out, err) = eval_at(
        r#"HOME=$PWD; CDPATH=$PWD/zz1
        cd zz1; cd -; cd x; cd 1/x 1; print quiet
        setopt posixcd; cd -; cd -q -; cd x; cd /x /; setopt cdsilent; cd -; print end
        popd word; print $?"#,
        dir.path(),
    );
    assert_eq!(out, "quiet\n~/zz1/x\n~/zz1\n~/zz1/x\n~/zz1\nend\n0\n");
    assert_eq!((status.last, err.as_str()), (0, ""));
}

#[test]
fn directory_stack_rotation_and_indexed_cd() {
    // zsh 5.9 counts PWD as +0. Only pushd rotates the skipped entries.
    expect(
        r#"HOME=$PWD; dirs left "$PWD/sub" right
        pushd +2; dirs
        cd -1; dirs
        dirs right "$PWD/sub" left; setopt PUSHD_MINUS; pushd +1; dirs
        setopt AUTO_PUSHD; cd -2; dirs"#,
        0,
        "~/sub right ~ left\n~ right left\n~/sub left ~ right\n~ ~/sub left right\n",
    );
}

#[test]
fn directory_stack_reverse_rotation_and_quiet_hooks() {
    expect(
        r#"HOME=$PWD; dirs a "$PWD/sub" b
        chpwd() { dirs; }
        pushd -1; cd +2
        pushd -q sub; popd -q; dirs"#,
        0,
        "~/sub b ~ a\n~ b a\n~ b a\n",
    );
}

#[test]
fn directory_stack_default_push_and_failed_pop() {
    expect(
        r#"HOME=$PWD; cd sub; pushd; dirs
        dirs missing "$HOME/sub" ; popd 2>/dev/null; print $?; dirs
        popd +0; dirs"#,
        0,
        "~ ~/sub\n1\n~ ~/sub\n~/sub\n",
    );
}

#[test]
fn directory_stack_pop_selects_from_either_end() {
    expect(
        r#"HOME=$PWD; dirs a b c "$PWD/sub"
        popd +2; dirs; popd -1; dirs
        setopt PUSHD_MINUS; popd -1; dirs; popd -q -0; dirs
        [[ $OLDPWD = $HOME ]]"#,
        0,
        "~ a c ~/sub\n~ a ~/sub\n~ ~/sub\n~/sub\n",
    );
}

#[test]
fn directory_stack_limits_and_duplicate_removal() {
    expect(
        r#"HOME=$PWD; setopt AUTO_PUSHD PUSHD_IGNORE_DUPS
        cd sub; cd ..; dirs
        DIRSTACKSIZE=3; dirs a b c; pushd sub; dirs
        DIRSTACKSIZE=1; cd ..; dirs
        DIRSTACKSIZE=0; unsetopt PUSHD_IGNORE_DUPS; pushd sub; pushd ..; dirs"#,
        0,
        "~ ~/sub\n~/sub ~ a\n~ ~/sub\n~ ~/sub ~ ~/sub\n",
    );
}

#[test]
fn directory_stack_rejects_invalid_indices_without_rotation() {
    expect(
        r#"HOME=$PWD; dirs missing "$PWD/sub"
        pushd +1 2>/dev/null; print $?
        popd -3 2>/dev/null; print $?
        cd +999999999999999999999999 2>/dev/null; print $?
        dirs -pv ignored; dirs -c; dirs"#,
        0,
        "1\n1\n1\n0\t~\n1\tmissing\n2\t~/sub\n~\n",
    );
}

#[test]
fn directory_stack_interactive_output() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let fds = Descriptors::from([(1, Some(Arc::new(tempfile().unwrap())))]);
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let shell = &mut session.shell;
    shell.options.insert_id(opt!("interactive"));
    let code = br#"HOME=$PWD; pushd sub; popd -q
        setopt PUSHD_SILENT; pushd sub; unsetopt PUSHD_SILENT; popd
        dirs "$HOME/sub"; dirs -lp; cd +1; cd -q .."#;
    assert_eq!(shell.evaluate(code, "test", &fds).unwrap(), 0);
    let mut file = platform::file(&fds, 1).unwrap();
    file.rewind().unwrap();
    let mut output = String::new();
    file.read_to_string(&mut output).unwrap();
    let home = String::from_utf8(word::directory_bytes(&shell.cwd)).unwrap();
    assert_eq!(output, format!("~/sub ~\n~\n{home}\n{home}/sub\n~/sub\n"));
}

#[test]
fn pushd_swaps_the_top_entry_and_preserves_stack_on_failure() {
    expect(
        "start=$PWD; pushd sub; pushd missing 2>/dev/null; pushd; [[ $PWD == $start ]] || exit 3; popd; [[ $PWD == $start/sub ]]",
        0,
        "",
    );
}

#[test]
fn string_predicates_accept_non_unicode_bytes() {
    expect(r#"[[ -n $'\xff' && ! -z $'\xff' ]]"#, 0, "");
}

pub(crate) fn eval(source: &str) -> (Status, String, String) {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    eval_at(source, dir.path())
}

#[test]
fn tied_pair_recreation_drops_both_bindings_before_reuse() {
    expect(
        r#"f() {
            local LABELS=one:two
            typeset -T LABELS labels
            unset LABELS
            print ${+labels}
            set -A labels three four
            print ${+LABELS} $labels
            LABELS=five:six
            typeset -T LABELS labels
            print $LABELS $labels
            unset labels
            print ${+LABELS}
            LABELS=seven:eight
            print $LABELS ${+labels}
        }; f"#,
        0,
        "0\n0 three four\nfive:six five six\n0\nseven:eight 0\n",
    );
}

#[test]
fn tied_pair_recreation_leaves_shadowing_local_alone() {
    expect(
        "typeset -T LIST=a:b items; f() { local items=inner; unset LIST; print $items; }; f; print ${+items}",
        0,
        "inner\n0\n",
    );
}

#[test]
fn tied_pair_recreation_rejects_reversed_roles() {
    let (status, out, err) = eval(
        "typeset -T LIST=a:b items\ntypeset -T LIST items\ntypeset -T items LIST\nprint $? $LIST $items",
    );
    assert_eq!(status.last, 0);
    assert_eq!(out, "1 a:b a b\n");
    assert_eq!(err, "zsh:typeset:3: already tied as non-scalar: items\n");
}

#[test]
fn tied_scalar_updates_the_array_hidden_by_a_local() {
    expect(
        "typeset -T LIST items=(one two one); f() { local -i items=7; typeset -gU LIST; print $items; }; f; print $LIST; print -l $items; items+=(three two); print $LIST",
        0,
        "7\none:two\none\ntwo\none:two:three\n",
    );
}

#[test]
fn listing_a_tie_shows_the_partner_visible_in_the_current_scope() {
    // B02typeset "uniquifying a hidden tied array": zsh lists the partner
    // by its name in the current scope, so a local hiding it shows its value.
    expect(
        "typeset -T VAR var=(a b c b a); () { typeset -i var=1; typeset -g -U VAR; typeset -p VAR var }; typeset -p VAR var",
        0,
        "typeset -g -UT VAR var=1\ntypeset -i var=1\ntypeset -UT VAR var=( a b c )\ntypeset -aT VAR var=( a b c )\n",
    );
    expect(
        "typeset -T ZS zs=(x y); f() { local zs=7; typeset -p ZS }; f; typeset -p ZS",
        0,
        "typeset -g -T ZS zs=7\ntypeset -T ZS zs=( x y )\n",
    );
    expect(
        "typeset -T L3=a,b it3 ','; h() { local -a it3=(q r); typeset -p L3; }; h",
        0,
        "typeset -g -T L3 it3=( q r ) ,\n",
    );
}

#[test]
fn repeat_keeps_exec_descriptors() {
    expect(
        r#"repeat 3 { exec {x}>/dev/null; print -n "$x " }; print"#,
        0,
        "10 11 12 \n",
    );
}

#[test]
fn while_keeps_exec_descriptors() {
    expect(
        r#"i=0; while (( i++ < 3 )); do exec {x}>/dev/null; print -n "$x "; done; print"#,
        0,
        "10 11 12 \n",
    );
}

#[test]
fn until_keeps_exec_descriptors() {
    expect(
        r#"i=0; until (( i++ == 3 )); do exec {x}>/dev/null; print -n "$x "; done; print"#,
        0,
        "10 11 12 \n",
    );
}

#[test]
fn word_for_keeps_exec_descriptors() {
    expect(
        r#"for i in a b c; do exec {x}>/dev/null; print -n "$x "; done; print"#,
        0,
        "10 11 12 \n",
    );
}

#[test]
fn arithmetic_for_keeps_exec_descriptors() {
    expect(
        r#"for (( i=0; i<3; i++ )); do exec {x}>/dev/null; print -n "$x "; done; print"#,
        0,
        "10 11 12 \n",
    );
}

#[test]
fn select_keeps_exec_descriptors() {
    expect(
        r#"select i in a; do exec {x}>/dev/null; print -n "$x "; done <<<$'1\n1\n1' 2>/dev/null; print"#,
        0,
        "10 11 12 \n",
    );
}

#[test]
fn later_pass_reads_and_closes_an_exec_descriptor() {
    expect(
        r#"for action in open read reuse; do
            case $action in
                open) exec {input}<<<payload ;;
                read) read -r value <&$input; print "$value"; exec {input}<&- ;;
                reuse) exec {next}>/dev/null; print $input $next ;;
            esac
        done"#,
        0,
        "payload\n10 10\n",
    );
}

#[test]
fn loop_condition_and_body_share_exec_descriptors() {
    expect(
        r#"i=0
        while (( i++ < 2 )) && exec {x}>&1; do
            print -u $x $x
            exec {y}>&1
        done"#,
        0,
        "10\n12\n",
    );
}

#[test]
fn loop_math_functions_share_exec_descriptors_with_the_body() {
    expect(
        r#"step() { exec {x}>&1; print -u $x step:$x; (( $1 + 1 )); }
        functions -M step 1 1
        for (( i=0; i<2; i=step(i) )); do
            exec {y}>&1
            print -u $y body:$y
        done
        repeat "step(0)" { print -u $x repeat:$x }
        for i in $((step(0))); do print -u $x word:$x; done
        select i in $((step(0))); do print -u $x select:$x; done <<<1 2>/dev/null"#,
        0,
        "body:10\nstep:11\nbody:12\nstep:13\nstep:14\nrepeat:14\nstep:15\nword:15\nstep:16\nselect:16\n",
    );
}

#[test]
fn function_exec_descriptors_outlive_temporary_loop_redirections() {
    expect(
        r#"exec 3>&1
        f() { exec {x}>&3; }
        repeat 2 { f; print -u $x $x; : 3>/dev/null } 3>saved
        print -u3 outer
        print -u $x after
        <saved"#,
        0,
        "outer\n10\n11\nafter\n",
    );
}

#[test]
fn compound_lists_share_exec_descriptors() {
    expect(
        r#"if exec {x}>&1; then print -u $x branch; fi
        case a in a) exec {x}>&1 ;& b) print -u $x fallthrough ;; esac
        { exec {x}>&1 } always { print -u $x cleanup }"#,
        0,
        "branch\nfallthrough\ncleanup\n",
    );
}

#[test]
fn exec_redirection_only_drains_multios_on_close_or_exit() {
    expect(
        "exec 3>{one,two}; print message >&3; exec 3>&-; <{one,two}",
        0,
        "message\nmessage\n",
    );
    expect(
        "(exec >{one,two}; print final); <{one,two}",
        0,
        "final\nfinal\n",
    );
}

#[test]
fn exec_flags_are_consumed_before_filename_generation() {
    expect(
        r#"opts=(-la "missing*" ); (exec $opts print -r -- one; print unreachable); ('exec' -c false; print unreachable); print $?; builtin exec 3>file; print two >&3; exec 3>&-; <file"#,
        0,
        "one\n1\ntwo\n",
    );
    let (status, out, err) = eval("exec missing-command-for-exec; print unreachable");
    assert_eq!((status.last, out.as_str()), (127, ""));
    assert!(err.contains("command not found"));
    let (status, _, err) = eval("exec -a zero");
    assert_eq!(status.last, 1);
    assert!(err.contains("exec flag -a requires a parameter"));
}

#[test]
fn numeric_grouping_flag_in_c_locale_and_case_insensitive_sort() {
    expect(
        "printf \"%'d\\n\" 12; a=(Z a); print ${(oi)a}",
        0,
        "12\na Z\n",
    );
}

#[test]
fn bare_redirections_use_nullcmd_and_readnullcmd() {
    expect(
        "f() { print custom }; NULLCMD=f; >out; READNULLCMD=f; <out; setopt cshnullcmd; (>never) 2>/dev/null; [[ ! -e never ]]",
        0,
        "custom\n",
    );
}

#[test]
fn print_dash_terminator_and_column_formatting() {
    expect(
        r#"print ---; print --- -n; print -f '<%s>\n' -C2 a b; print -C 2 a bb c d"#,
        0,
        "\n-n\n<a>\n<b>\na   c\nbb  d\n",
    );
}

#[test]
fn print_format_precedes_columns_with_mixed_flags_and_repeated_arguments() {
    expect(
        r#"print -f '<%b>' -C2 '\x41' '\x42' '\x43'
print -C 2 -f '<%s>\n' a bb c d
print -fC2 later a b
print -aC2 -f '%s|' w x y z
print -f%s -C2 one two
print -Of '%s\n' -C2 c a b
print -m '[0-9]' one 2 three 4
print -vfoo bar
print $foo
printf '%2$d%1$d\n' 1 2 3 4
printf '%1$0+.3d\n' 3
printf '%s' -C2 a"#,
        0,
        "<A><B><C><a>\n<bb>\n<c>\n<d>\nC2w|x|y|z|onetwoc\nb\na\n2 4\nbar\n21\n43\n+003\n-C2a",
    );
}

#[test]
fn csh_junkie_quotes_require_escaped_newlines() {
    let (status, out, err) = eval(
        r#"setopt cshjunkiequotes; eval "print 'a
b'"; eval "print 'c\\
d'""#,
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "c\nd\n", "(eval):1: unmatched '\n")
    );
}

#[test]
fn saved_functions_keep_csh_loop_syntax() {
    expect(
        "setopt cshjunkieloops; eval 'f() { for i in a b; print $i; end }'; unsetopt cshjunkieloops; f",
        0,
        "a\nb\n",
    );
}

#[test]
fn emulation_reset_restores_rcs_after_fast_start() {
    expect(
        "setopt norcs; emulate -R zsh; [[ -o rcs && ! -o norcs && -o noerrexit && ! -o errexit ]]",
        0,
        "",
    );
}

#[test]
fn parameter_g_flags_decode_selected_key_escapes() {
    expect(
        r#"v='\u65\123'; print -r ${(g:o:)v}; v='\u65\0123^X\C-x'; print -r ${(g::)v}; x='^X'; y='\C-\130'; [[ ${(g:c:)x} == ${(g:oe:)y} ]]"#,
        0,
        "eS\neS^X\\C-x\n",
    );
}

#[test]
fn selected_parameter_default_keeps_quotes() {
    expect(
        r#": >sample; setopt globsubst; p='sam*'; print ${p+"$p"} ${p+$p} ${~p+"$p"}; print ${absent:-"sam"*}"#,
        0,
        "sam* sample sample\nsample\n",
    );
}

#[test]
fn printf_continues_after_a_bad_numeric_argument() {
    let (status, out, err) = eval("printf '%d\\n' 3a 4");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            1,
            "0\n4\n",
            "zsh:1: bad math expression: operator expected at `a'\n"
        )
    );
}

#[test]
fn arithmetic_assignment_converts_an_empty_array() {
    expect("a=(); (( a=3 )); print ${(t)a} $a", 0, "integer 3\n");
}

#[test]
fn arithmetic_key_escapes_consume_one_character() {
    expect(
        r#"x=000; print $((##A + ##\C-a + #x + $#x)); print $((##\x41+2)); let 'v=##\M-a'; print $v"#,
        0,
        "117\n67\n225\n",
    );
}

#[test]
fn array_slice_append_splices_at_the_end_of_the_range() {
    expect(
        "a=(a b c d); a[2,-1]+=oom; a[-1,-3]+=(x); print $a",
        0,
        "a b x c doom\n",
    );
}

#[test]
fn typeset_print_reports_missing_variables_and_continues() {
    let (status, out, err) = eval("v=ok; typeset -p missing v");
    assert_eq!((status.last, out.as_str()), (1, "typeset v=ok\n"));
    assert!(err.contains("no such variable: missing"));
}

#[test]
fn array_append_converts_an_integer() {
    expect(
        "integer i=1; i+=(2 3); print ${(t)i} $i",
        0,
        "array 1 2 3\n",
    );
}

#[test]
fn a06_association_append_merges_pairs_and_concatenates_elements() {
    expect(
        "typeset -A h; h+=(north red east blue); h+=(east green west gold); h+=()
         key=east; h[$key]+=ish; h[south]+=new; h[north]+=der
         print ${(t)h} $h[north] $h[east] $h[west] $h[south]",
        0,
        "association redder greenish gold new\n",
    );
    expect(
        "typeset -A h; h=(a one b two); h+=([b]+=! [c]=three); print $h[a] $h[b] $h[c]",
        0,
        "one two! three\n",
    );
}

#[test]
fn a06_append_rejects_invalid_operands() {
    expect(
        "setopt ksharrays; a=(one two); a[0]+=s; print ${a[0]} ${a[1]}",
        0,
        "ones two\n",
    );
    let pairs = "bad set of key/value pairs for associative array";
    let slice = "h: attempt to set slice of associative array";
    let invalid = "a: assignment to invalid subscript range";
    for (code, diagnostic) in [
        ("typeset -A h; h=(k v); h+=(other)", pairs),
        ("typeset -A h; h+=(a b c)", pairs),
        ("typeset -A h; h[k]+=(x y)", slice),
        ("typeset -A h; h[(I)*o*]+=suffix", slice),
        ("a=(red blue); a[missing]+=x", invalid),
        ("a=abc; a[0]+=z", invalid),
        ("a=(red blue); a[0]+=(x y)", invalid),
        (
            "a=abc; a[2]+=(x y)",
            "a: attempt to assign array value to non-array",
        ),
    ] {
        let (status, out, err) = eval(code);
        assert_eq!((status.last, out.as_str()), (1, ""), "{code}: {err}");
        assert!(err.trim_end().ends_with(diagnostic), "{code}: {err}");
    }
    expect(
        "a=(red blue); k=2; a[k]+=s; setopt kshzerosubscript; a[0]+=s; print $a",
        0,
        "reds blues\n",
    );
}

#[test]
fn scalar_append_discards_an_association() {
    expect(
        "typeset -A h; h=(one 1); h+=two; print ${(t)h} $h; h+=more; print $h",
        0,
        "scalar two\ntwomore\n",
    );
}

#[test]
fn listing_an_explicit_empty_reference_preserves_its_assignment() {
    expect(
        "typeset -n ptr=; typeset -n; typeset -p ptr",
        0,
        "ptr=''\ntypeset -n ptr=''\n",
    );
}

#[test]
fn array_append_distinguishes_unset_from_empty() {
    expect(
        "unset a; a+=(x); print ${#a}; a=''; a+=(x); print ${#a}",
        0,
        "1\n2\n",
    );
}

#[test]
fn tied_parameters_reject_untying() {
    let (status, _, err) = eval("typeset -T V v; typeset +T V");
    assert_eq!(status.last, 1);
    assert!(err.contains("use unset to remove tied variables"));
}

#[test]
fn listing_an_unbound_reference_omits_the_assignment() {
    expect(
        "typeset -n ptr; typeset -n; ptr=target; typeset -n",
        0,
        "ptr\nptr=target\n",
    );
}
#[test]
fn print_expands_tabs_at_character_columns_and_line_boundaries() {
    expect(
        r#"v=$'\tα\tb\n\t'; print -rx4 -- $v; print -rX 4 -- $v"#,
        0,
        "    α\tb\n    \n    α   b\n    \n",
    );
}

#[test]
fn capitalize_each_alphanumeric_word() {
    expect(
        "s='one-TWO 3AB école'; print ${(C)s}",
        0,
        "One-Two 3ab École\n",
    );
}

#[test]
fn command_default_path_and_lookup_options_compose_after_expansion() {
    expect(
        r#"setopt shwordsplit; opts='command -pV'; echo() { print shadowed }; 'command' -p echo ok; unfunction echo; $opts -- echo; command -pv true"#,
        0,
        "ok\necho is a shell builtin\ntrue\n",
    );
    #[cfg(unix)]
    expect(
        "PATH=; command -pv sh | read name; [[ -x $name && -z $PATH ]]",
        0,
        "",
    );
}

/// Every test takes its files without a name from here. In a temporary
/// folder with many directories the crate's own function fails now and then.
pub(crate) fn tempfile() -> std::io::Result<std::fs::File> {
    crate::temp::another_name(tempfile::tempfile)
}

/// A path as listings and traces show it. zsh quotes a word with `~` in it, and
/// a temporary folder on Windows can have a short name such as `RUNNER~1`.
pub(super) fn shown(path: &std::path::Path) -> String {
    let path = word::directory_bytes(path);
    String::from_utf8(expansion::display_quoted(&path, false, false)).unwrap()
}

/// A temporary folder under its long name. A short one, `RUNNER~1`, is another
/// name than `cd -P` arrives at, and its `~` excludes in an extended pattern.
fn long_tempdir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    let path = platform::physical_directory(dir.path()).unwrap();
    (dir, path)
}

pub(super) fn eval_at(source: &str, cwd: &std::path::Path) -> (Status, String, String) {
    eval_in(source, new_runtime("zsh", cwd.to_owned(), &[]))
}

pub(super) fn eval_in(source: &str, mut state: Runtime) -> (Status, String, String) {
    let fds: Descriptors = (0..3)
        .map(|fd| {
            let file = tempfile().unwrap_or_else(|e| {
                let os = e.raw_os_error();
                let dir = std::env::temp_dir();
                panic!("temporary file in {}: {e} ({os:?})", dir.display())
            });
            (fd, Some(Arc::new(file)))
        })
        .collect();
    let status = if state.file_input {
        Status {
            last: crate::session::run_script(source, "zsh", &mut state, fds.clone()),
            pipeline: std::mem::take(&mut state.pipeline),
        }
    } else {
        let script = zeta_parse::parse(source).unwrap();
        run(&script, source, "zsh", &mut state, fds.clone())
    };
    let read = |fd| {
        let mut text = String::new();
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        file.read_to_string(&mut text).unwrap();
        text
    };
    (status, read(1), read(2))
}
#[test]
fn option_builtins_apply_later_names_after_a_diagnostic() {
    let (status, out, err) = eval(
        "setopt bad_name globsubst; print $? $options[globsubst]; unsetopt bad_name globsubst; print $? $options[globsubst]",
    );
    assert_eq!((status.last, out.as_str()), (0, "1 on\n1 off\n"));
    assert_eq!(
        err,
        "zsh:setopt:1: no such option: bad_name\nzsh:unsetopt:1: no such option: bad_name\n"
    );
}

#[test]
fn option_parameter_round_trips_enabled_and_disabled_settings() {
    expect(
        "zmodload zsh/parameter; saved=(${(kv)options}); options[nomatch]=off; options[globsubst]=on; [[ ! -o nomatch && -o globsubst ]] || exit 9; print $options[nomatch] $options[globsubst]; options=($saved); [[ -o nomatch && ! -o globsubst ]]",
        0,
        "off on\n",
    );
}

#[test]
fn invalid_option_entries_warn_and_leave_valid_updates_in_effect() {
    let (status, out, err) = eval(
        "options[bogus]=on; print $?
         options[nomatch]=maybe; print $?
         options[interactive]=on; print $?
         options=(bad on globsubst on nomatch off); print $?
         [[ -o globsubst && ! -o nomatch ]] || exit 8
         unset 'options[missing]' 'options[globsubst]' 'options[interactive]'; print $?
         [[ ! -o globsubst && ! -o interactive ]]",
    );
    assert_eq!((status.last, out.as_str()), (0, "0\n0\n0\n0\n0\n"));
    let warnings: Vec<_> = err
        .lines()
        .map(|line| line.split_once(": ").unwrap().1)
        .collect();
    assert_eq!(
        warnings,
        [
            "no such option: bogus",
            "invalid value: maybe",
            "can't change option: interactive",
            "no such option: bad"
        ]
    );
}

#[test]
fn option_updates_apply_aliases_and_warn_on_interactive_unset() {
    let dir = tempdir().unwrap();
    let mut shell = new_runtime("zsh", dir.path().into(), &[]);
    shell.options.insert_id(opt!("interactive"));
    let (status, out, err) = eval_in(
        "options+=(GLOB_SUBST on); [[ -o globsubst ]] || exit 8
         options+=([GLOB_SUBST]=off); [[ ! -o globsubst ]] || exit 9
         setopt globsubst; options[GLOB_SUBST]=off; [[ ! -o globsubst ]] || exit 10
         unset 'options[interactive]' 'options[nomatch]'; print $?
         [[ -o interactive && ! -o nomatch ]]",
        shell,
    );
    assert_eq!((status.last, out.as_str()), (0, "0\n"));
    assert_eq!(err, "zsh:4: can't change option: interactive\n");
}

#[test]
fn local_options_associations_shadow_the_live_table_until_return() {
    for declare in ["local -A options", "typeset -A options"] {
        expect(
            &format!(
                "f() {{ {declare}; print ${{#options}}; options[globsubst]=on; options[private]=saved; print $options[private]; [[ ! -o globsubst ]]; }}; f || exit 7; print ${{+options[private]}} $options[globsubst]; [[ ! -o globsubst ]]"
            ),
            0,
            "0\nsaved\n0 off\n",
        );
    }
    expect(
        "f() { zparseopts -A options - a:; options[globsubst]=on; }; f; [[ -o globsubst ]]",
        0,
        "",
    );
    let (status, _, err) = eval("f() { zparseopts -A options - a:; }; f -a yes");
    assert_eq!(status.last, 0);
    assert!(err.contains("invalid value: yes"));
    expect(
        "f() { local -A options; zparseopts -A options - a:; print $options[-a]; }; f -a yes; print ${+options[-a]}",
        0,
        "yes\n0\n",
    );
    expect(
        "set -- a b c; zparseopts -n prog -G -D -E -F - ''; print -r -- $? $argv",
        0,
        "0 a b c\n",
    );
    expect(
        "f() { local -A options; unset options; print ${+options}; typeset -A options; options[globsubst]=on; }; f; [[ ! -o globsubst ]]",
        0,
        "0\n",
    );
}

#[test]
fn upstream_d06_and_d07_pattern_searches() {
    let name = "upstream_d06_and_d07_pattern_searches";
    let Some(tests) = xtask::or_skip(name, xtask::test_dir()) else {
        return;
    };
    let source = fs::read_to_string(tests.join("D06subscript.ztst")).unwrap();
    let prep = source
        .split_once("%prep")
        .unwrap()
        .1
        .split_once("%test")
        .unwrap()
        .0;
    check_literal_cases(
        &source,
        &prep.replace("\r\n", "\n"),
        &[
            "Scalar pattern subscripts without wildcards",
            "Scalar pattern subscripts with wildcards",
            "Scalar pattern subscripts that do not match",
            "Array pattern subscripts",
        ],
    );
    let source = fs::read_to_string(tests.join("D07multibyte.ztst")).unwrap();
    check_literal_cases(
        &source,
        "setopt multibyte extendedglob; a=ténébreux",
        &[
            "Reverse indexing with multibyte characters",
            "Subscript searching with multibyte characters",
            "Subscript searching with initial offset",
            "Subscript searching with count",
            "Backward subscript searching with multibyte characters",
            "Parameter #, ##, %, %% with multibyte characters",
            "Flags B, E, N and S in ${...#...} and ${...%...}",
        ],
    );
}

// Run zsh's cases in a function, as in
// ztst, so declarations have local scope. Only literal stdout records
// are handled here. Error cases use the diagnostic assertions above.
#[test]
fn upstream_a06_and_d04_assignments() {
    let name = "upstream_a06_and_d04_assignments";
    let Some(tests) = xtask::or_skip(name, xtask::test_dir()) else {
        return;
    };
    for (suite, titles) in [
        (
            "A06assign.ztst",
            &[
                "add to empty association",
                "add to association",
                "add empty array to association",
                "append to association element",
                "append to non-existent association element",
            ][..],
        ),
        ("D04parameter.ztst", &["::= respects expansion flags"][..]),
    ] {
        let source = fs::read_to_string(tests.join(suite)).unwrap();
        check_literal_cases(&source, "", titles);
    }
}

// Literal records shared by zsh 5.9 and its development version. Run these without the
// external suite driver so a failure in an earlier case can't hide them.
fn d04_cases(titles: &[&str]) {
    let name = std::thread::current();
    let name = name.name().unwrap_or("a test of D04parameter");
    let Some(tests) = xtask::or_skip(name, xtask::test_dir()) else {
        return;
    };
    let source = fs::read_to_string(tests.join("D04parameter.ztst")).unwrap();
    check_literal_cases(&source, "", titles);
}

#[test]
fn upstream_d04_globsubst() {
    d04_cases(&[
        "globsubst with backslashes",
        "GLOBSUBST only on parameter substitution arguments",
    ]);
}

// Captured with zsh 5.9 -f in an empty directory.
#[test]
fn d04_globsubst_literal_backslashes() {
    expect(
        r#"setopt globsubst nonomatch
        p='\foo*'
        [[ '\foo' = $p ]]; print $?
        [[ foo = $p ]]; print $?
        [[ '\foo' = "$p" ]]; print $?
        [[ '\foo' = $~p ]]; print $?
        p='\\foo*'
        [[ '\foo' = $p ]]; print $?
        p='\\\foo*'
        [[ '\\foo' = $p ]]; print $?
        p='\*'
        [[ '*' = $p ]]; print $?
        p='a\:b'
        [[ 'a\:b' = $p ]]; print $?
        p='a\+b'
        [[ 'a\+b' = $p ]]; print $?
        p='a\@b'
        [[ 'a\@b' = $p ]]; print $?"#,
        0,
        "0\n1\n1\n0\n0\n0\n0\n0\n0\n0\n",
    );
}

#[cfg(unix)]
#[test]
fn d04_globsubst_backslash_filenames() {
    expect(
        r#"setopt globsubst nonomatch
        : >'\foo\'
        : >'foo'
        : >'\\'
        p='\foo*'
        print -r -- "$p"
        print -r -- $p
        p='\\*\\'
        print -r -- "$p"
        print -r -- $p"#,
        0,
        "\\foo*\n\\foo\\\n\\\\*\\\\\n\\\\ \\foo\\\n",
    );
}

#[test]
fn d04_external_shell_level() {
    // Inspect the child environment without launching the command. Values
    // from SHLVL=1 zsh -fc with printenv SHLVL at the indicated positions.
    let dir = tempdir().unwrap();
    for (source, explicit, expected) in [
        ("env", false, "1"),
        ("(env)", false, "1"),
        ("( (env))", false, "1"),
        ("(env); exit", false, "2"),
        ("(exec env); exit", true, "2"),
        ("( (env); exit)", false, "2"),
        ("exec env; :", true, "1"),
        ("env | cat", false, "2"),
    ] {
        let script = zeta_parse::parse(source).unwrap();
        let mut state = new_runtime("zsh", dir.path().into(), &[]);
        state.environment.set("SHLVL", "2".as_ref());
        state.eval_context = vec!["cmdarg".into()];
        let mut command = &script.list[0].first.commands[0];
        while let Form::Subshell(body) = &command.form {
            command = &body[0].first.commands[0];
            state.subshell_level += 1;
        }
        let shell = Shell {
            script: &script,
            source,
            line_index: None,
            first_line: 1,
            parse_options: Default::default(),
            encoding: source.source().1,
            name: "zsh",
            state: ShellState::Borrowed(&mut state),
            widget_refresh: None,
        };
        let env = shell.external_environment(Some(command), explicit);
        assert_eq!(env.get("SHLVL").unwrap(), expected, "{source}");
        assert_eq!(shell.environment.get("SHLVL").unwrap(), "2");
    }
}

#[test]
fn d04_recreated_shlvl() {
    expect(
        r#"SHLVL=7
        unset SHLVL
        print ${+SHLVL}
        (( SHLVL++ ))
        typeset -p SHLVL
        unset SHLVL
        SHLVL=5+2
        typeset -p SHLVL"#,
        0,
        "0\nexport -i SHLVL=1\nexport -i SHLVL=7\n",
    );
}

#[test]
fn d04_csh_quoted_words() {
    expect(
        r#"b=$'# \' single\n# \" double\n# ` backtick\nword'
        setopt cshjunkiequotes
        printf ': %s\n' "${(@Z+n+)b}"
        v=$'one "bad\ntwo\nthree'
        printf ': %s\n' "${(@z)v}""#,
        0,
        ": #\n: ' single\n: #\n: \" double\n: #\n: ` backtick\n: word\n: one\n: \"bad\n: ;\n: two\n: ;\n: three\n",
    );
}

#[test]
fn d04_rprompt_indent() {
    expect(
        r#"print ${ZLE_RPROMPT_INDENT-unset}
        ZLE_RPROMPT_INDENT=
        print ${ZLE_RPROMPT_INDENT-unset}
        ZLE_RPROMPT_INDENT=1+2
        print $ZLE_RPROMPT_INDENT
        ZLE_RPROMPT_INDENT=-1
        print $ZLE_RPROMPT_INDENT
        unset ZLE_RPROMPT_INDENT
        print ${ZLE_RPROMPT_INDENT-unset}"#,
        0,
        "unset\n0\n3\n-1\nunset\n",
    );
}

#[test]
fn d04_continued_substitution_openers() {
    for source in ["$(", "$\\\n("] {
        let err = zeta_parse::parse(source).unwrap_err();
        assert_eq!(err.offset, source.len());
        assert_eq!(err.message, "parse error near `$('");
    }
    expect(
        r#"print $\
(printf '%d\n' $(( 4 + 2 )) )
print $\
(( 14 / 2 ))
print $(\
( 15 / 3 ))
print "$\
(printf word)"
print '$\
(literal)'"#,
        0,
        "6\n7\n5\n$(printf word)\n$\n(literal)\n",
    );
}

#[test]
fn d04_mixed_associative_syntax() {
    for code in [
        "typeset -A h; h=(a b [c]=d e f)",
        "typeset -A h; h=([a]=b c d)",
        "typeset -A h; h+=(a b [c]=d)",
    ] {
        let (status, out, err) = eval(code);
        assert_eq!((status.last, out.as_str()), (1, ""));
        assert!(
            err.ends_with("bad [key]=value syntax for associative array\n"),
            "{err}"
        );
    }
}

#[test]
fn d04_pattern_quote_round_trip() {
    expect(
        r#"v='*?[]\()|^~#!-:@+<>'
        print -r -- ${(b)v}
        [[ $v = ${~${(b)v}} ]]; print $?"#,
        0,
        "\\*\\?\\[\\]\\\\\\(\\)\\|\\^\\~\\#!-:@+\\<\\>\n0\n",
    );
}

#[test]
fn d04_multibyte_join_separator() {
    expect(
        r#"set -- a b
        IFS=$'\xc3\xa9'
        x="$@"; print -r -- "$x" "$*""#,
        0,
        "aéb aéb\n",
    );
}

#[test]
fn d04_scalar_ifs_join() {
    expect(
        r#"print -r -- ${(q+)IFS}
        set -- one 'two three' four
        for IFS in : ''; do
          a=$@; b="$@"
          print -r -- "[$a][$b]"
        done
        unset IFS
        print ${+IFS}
        a="$@"; print -r -- "[$a]""#,
        0,
        "$' \\t\\n\\C-@'\n[one:two three:four][one:two three:four]\n[onetwo threefour][onetwo threefour]\n0\n[one two three four]\n",
    );
}

#[test]
fn upstream_d04_backslash_round_trip() {
    // D04's (b) round-trip invariant applies inside a word as well as at
    // the end. Compare the two spellings directly, including both slashes.
    let (status, out, err) = eval(
        r#"setopt globsubst nonomatch
        p='\\*\\'
        print -r -- "$p"
        print -r -- $p
        text='\foo\'
        [[ $text = ${(b)text} ]]"#,
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    let (quoted, unquoted) = out.trim_end().split_once('\n').unwrap();
    assert_eq!((quoted, unquoted), (r"\\*\\", r"\\*\\"));
    // Both bytes of a pair must stay active, including before plain text.
    // Otherwise the Windows filename pass rewrites the second one as '/'.
    let pattern = unquoted.as_bytes();
    let with_suffix = [pattern, b"tail"].concat();
    for i in 0..pattern.len() {
        assert_eq!(
            pattern::subst_meta(&with_suffix, i),
            pattern::subst_meta(pattern, i)
        );
    }
}

#[test]
fn upstream_d04_positional_offsets() {
    d04_cases(&[
        "Bash-style offsets, Bourne-style indexing",
        "Bash-style offsets, quoted array",
    ]);
}

#[test]
fn upstream_d04_empty_set_operands() {
    d04_cases(&["Intersection and disjunction with empty parameters"]);
}

#[test]
fn upstream_d04_zip() {
    d04_cases(&[
        "Zipping arrays, correct output",
        "Zipping arrays, one or both inputs empty",
        "Zipping arrays, scalar input",
    ]);
}

#[test]
fn upstream_d04_array_limits() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.assign("items", Data::Array(vec![vec![b'x']; 1024]), false, &fds)
        .unwrap();
    sh.assign("large", Data::Scalar(vec![b'y'; 1 << 20]), false, &fds)
        .unwrap();
    for raw in [
        format!("${{(j.{}.)items}}", "a".repeat(1100 << 10)),
        format!("${{(~j.{}.)items}}", "*".repeat(1 << 17)),
        "${items:^^large}".to_owned(),
    ] {
        assert!(matches!(sh.fields(&raw, &fds, expansion::Mode::Argument),
            Err(e) if e.message == "array expansion too large"));
    }
}

#[test]
fn upstream_d04_zip_errors() {
    for (expr, message) in [
        ("foo:^^^bar", "not an identifier: ^bar"),
        ("foo:^noexist", "noexist: parameter not set"),
        ("noexist:^foo", "noexist: parameter not set"),
    ] {
        let (status, out, err) = eval(&format!("setopt nounset; foo=(a b c); print ${{{expr}}}"));
        assert_eq!((status.last, out.as_str()), (1, ""));
        assert!(err.trim_end().ends_with(message), "{err}");
    }
}

#[test]
fn upstream_d04_braceless_posix() {
    d04_cases(&["Avoid confusion after overloaded characters in braceless substitution in sh"]);
}

#[test]
fn upstream_d04_split_operand() {
    d04_cases(&["We Love SH_WORD_SPLIT Day celebrated with space at start of internal subst"]);
}

#[test]
fn upstream_d04_indirect_array() {
    let (status, out, err) = eval(
        r#"s1=foo s2=bar
        val=(s1)
        print ${${(P)val}[1,3]}
        val+=(s2)
        print ${${(P)val}[1,3]}"#,
    );
    assert_eq!((status.last, out.as_str()), (1, "foo\n"));
    assert!(
        err.trim_end()
            .ends_with("parameter name reference used with array"),
        "{err}"
    );
}

#[test]
fn upstream_d04_invalid_flag_argument() {
    let (status, out, err) = eval(": ${(zZ+x+):-}");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert!(
        err.trim_end()
            .ends_with("error in flags near position 7 in '${(zZ+x+):-}'"),
        "{err}"
    );
}

#[test]
fn upstream_d04_modifier_repetition() {
    d04_cases(&["Modifiers with repetition"]);
}

#[test]
fn word_modifiers_apply_the_scalar_operation_to_each_word() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    for (prefix, sep, op) in [("w", " ", "q"), ("W_B_", "B", "l"), ("W:--:", "--", "u")] {
        let parts = ["", "a*", "", "MiXeD", ""];
        let input = parts.join(sep);
        let mut mapped = vec![];
        for part in parts {
            sh.assign("piece", Data::Scalar(part.into()), false, &fds)
                .unwrap();
            mapped.push(if part.is_empty() {
                vec![]
            } else {
                sh.scalar(&format!("$piece:{op}"), &fds).unwrap()
            });
        }
        // The empty text behind the last separator is a word, as in zsh.
        if op == "q" {
            *mapped.last_mut().unwrap() = b"''".to_vec();
        }
        sh.assign("v", Data::Scalar(input.into_bytes()), false, &fds)
            .unwrap();
        for raw in [format!("$v:{prefix}{op}"), format!("${{v:{prefix}{op}}}")] {
            assert_eq!(
                sh.scalar(&raw, &fds).unwrap(),
                mapped.join(sep.as_bytes()),
                "{raw}"
            );
        }
    }
    sh.assign("v", Data::Scalar(vec![]), false, &fds).unwrap();
    for raw in ["${v:wq}", "${:wq}"] {
        assert_eq!(
            sh.scalar(raw, &fds).unwrap(),
            sh.scalar("$v", &fds).unwrap()
        );
    }
}

#[test]
fn upstream_d04_search_patterns() {
    d04_cases(&["Bad patterns should never match array elements"]);
}

#[test]
fn upstream_d04_numeric_sort() {
    d04_cases(&["Numeric sorting"]);
}

#[test]
fn upstream_d04_signed_sort() {
    d04_cases(&["Numeric sorting of signed integers"]);
}

#[test]
fn upstream_d04_rc_expand() {
    d04_cases(&["Lookup failures on elements of arrays with RC_EXPAND_PARAM"]);
}

#[test]
fn upstream_d04_unbraced_substitution() {
    d04_cases(&["History modifier works the same for scalar and array substitution"]);
}

#[test]
fn upstream_d04_path_components() {
    d04_cases(&[
        "t with trailing digits",
        "h with trailing digits",
        "Combinations of :h and :t with and without trailing digits",
        "Multiple slashes are treated as one in :h and :t but are not removed",
        "Modifiers :h and :t remove trailing slashes before examining path",
    ]);
}

fn check_literal_cases(source: &str, prep: &str, titles: &[&str]) {
    let lines: Vec<_> = source.lines().collect();
    for title in titles {
        let end = lines
            .iter()
            .position(|line| line.strip_prefix("0:") == Some(title))
            .unwrap_or_else(|| panic!("missing case {title}"));
        let start = lines[..end]
            .iter()
            .rposition(|line| !line.starts_with([' ', '\t']))
            .map_or(0, |i| i + 1);
        let code = lines[start..end].join("\n");
        let expected: String = lines[end + 1..]
            .iter()
            .take_while(|line| line.starts_with(['>', '#']))
            .filter_map(|line| line.strip_prefix('>'))
            .map(|line| format!("{line}\n"))
            .collect();
        assert!(!code.is_empty() && !expected.is_empty(), "{title}");
        expect(&format!("{prep}\n() {{\n{code}\n}}"), 0, &expected);
    }
}

#[test]
fn d04_numeric_slice_assignment_updates_arithmetic_and_formatted_values() {
    expect(
        "integer n=1234; n[2,3]=72*6; print ${(t)n} $n $((n+1))
         print ${n[2,3]::=300+56} $n; n+=4; print $n
         float -F2 f=12.25; f[1]=7/2.0; print ${(t)f} $f
         print ${f[2,4]::=25/4.0} $f; f+=1; print $f
         typeset -E3 sci=1; print ${sci[1,4]::=42} $sci ${(t)sci}",
        0,
        "integer 432 433\n56 356\n360\nfloat 3.50\n.25 6.25\n7.25\n4.20 4.20e+01 float\n",
    );
}

#[test]
fn d04_array_slices_read_back_after_splicing_and_deduplication() {
    expect(
        "typeset -aU a=(a b c d e); a[2,3]=(x x y); print ${(t)a} $a
         words=(m m n o); print ${(A)a[2,3]::=$words}; print $a
         typeset -a b=(red blue green gold); print ${(A)b[2,3]::=teal}; print ${(t)b} $b",
        0,
        "array-unique a x y d e\nm n\na m n o d e\nteal gold\narray red teal gold\n",
    );
}

#[test]
fn d04_scalar_attributes_apply_before_slice_readback() {
    expect(
        "typeset -Z4 z; z=; print ${z[2,3]::=52} $z ${(t)z}
         typeset -u word=paper; print ${word[2,3]::=in} $word ${(t)word}
         print ${(A)word::=tiny} $word ${(t)word}
         typeset -l lower=FOG; lower[1,2]=BI; print $lower ${(t)lower}
         typeset -L4 left; typeset -R5 right; print ${(t)left} ${(t)right}",
        0,
        "05 0052 scalar-right_zeros\nIN PINER scalar-upper\ntiny tiny array\nbig scalar-lower\nscalar-left scalar-right_blanks\n",
    );
}

#[test]
fn d04_numeric_slices_reject_arrays_and_append() {
    for decl in ["integer n=123", "float -F2 n=3.25"] {
        for (op, diagnostic) in [
            (
                "n[2,3]=(a b)",
                "n: attempt to assign array value to non-array",
            ),
            (
                "print ${(A)n[1,2]::=x}",
                "n: attempt to assign array value to non-array",
            ),
            ("n[0]=5", "n: assignment to invalid subscript range"),
            ("n[2]+=5", "attempt to add to slice of a numeric variable"),
        ] {
            let code = format!("{decl}; {op}");
            let (status, out, err) = eval(&code);
            assert_eq!((status.last, out.as_str()), (1, ""), "{code}: {err}");
            assert!(err.trim_end().ends_with(diagnostic), "{code}: {err}");
        }
    }
}

#[test]
fn typed_assignment_expands_the_stored_value_and_selected_range() {
    expect(
        r#"typeset -Z4 padded; print ${padded::=34}
           padded=; print ${padded[2,3]::=8} $padded
           typeset -u word=hello; print ${word[2,3]::=ab} $word
           typeset -E3 sci; n=7; print ${sci::=n}
           typeset -aU a; d=(a a b c); print ${(A)a::=$d}
           print ${(A)a[1,2]::=x}"#,
        0,
        "0034\n00 0008\nAB HABLO\n7.00e+00\na b c\nx c\n",
    );
}

#[test]
fn removing_nameref_keeps_the_target_name_even_if_the_target_is_unset() {
    for options in ["unsetopt typesettounset", "setopt typesettounset"] {
        expect(
            &format!(
                "{options}; typeset -n ptr=missing; typeset +n ptr; typeset -p ptr; print ${{+missing}}"
            ),
            0,
            "typeset ptr=missing\n0\n",
        );
    }
}

#[test]
fn cumulative_declarations_preserve_raw_and_unset_values() {
    expect(
        r#"f() { setopt localoptions typesettounset; typeset -R4 x; typeset -ux x; typeset -p x; print ${+x}
                 x=ab; typeset -p x; print -r -- "[$x]"; x=; print -r -- "[$x]" ${+x}; }; f"#,
        0,
        "local -R4 -ux x\n0\nlocal -R4 -ux x=ab\n[  AB]\n[    ] 1\n",
    );
}

#[test]
#[cfg(target_os = "linux")]
fn umask_controls_new_files_and_stays_in_its_subshell() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        "umask 077; (umask 027; print inner > inner); print outer > outer; umask; umask 088 || umask",
        dir.path(),
    );
    assert_eq!((status.last, out.as_str()), (0, "077\n077\n"));
    assert!(err.contains("umask:1: bad umask"));
    for (file, mode) in [("inner", 0o640), ("outer", 0o600)] {
        assert_eq!(
            dir.path().join(file).metadata().unwrap().mode() & 0o777,
            mode
        );
    }
}

#[test]
fn file_time_predicates_require_both_files_and_compare_timestamps() {
    let dir = tempdir().unwrap();
    for (name, sec) in [("earlier", 10), ("later", 20)] {
        let timestamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(sec);
        fs::File::create(dir.path().join(name))
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_accessed(timestamp + std::time::Duration::from_secs(1))
                    .set_modified(timestamp),
            )
            .unwrap();
    }
    let (status, _, err) = eval_at(
        "[[ earlier -ot later && later -nt earlier && ! (missing -ot later) && ! -N later ]]",
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
}

#[cfg(unix)]
#[test]
fn file_conditions_follow_links_and_inspect_the_inode() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempdir().unwrap();
    let file = dir.path().join("ordinary");
    fs::write(&file, []).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o5700)).unwrap();
    symlink(&file, dir.path().join("link")).unwrap();
    let (status, _, err) = eval_at(
        "[[ link -ef ordinary && ! (link -ef missing) && -O link && -u link && -k link && ! -g link && ! -b link && ! -S link && ! -p link && -c /dev/null ]]",
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
}

#[test]
fn substring_patterns_select_start_direction_and_match_length() {
    expect(
        "x=aXbXc; print ${(S)x#X*} ${(S)x##X*} ${(S)x%X*} ${(S)x%%X*}; print ${(S)x//X*/+} ${x//X*/+}",
        0,
        "abXc a aXbc aXb\na+b+c a+\n",
    );
}

#[test]
fn numeric_redeclarations_keep_precision_and_list_the_integer_in_decimal() {
    expect(
        "float -E3 f=1.2349; print $f; float -F f; print $f; integer -i2 i=f; typeset -p i; typeset -m i; print $i",
        0,
        "1.23e+00\n1.235\ntypeset -i2 i=1\ni=1\n2#1\n",
    );
}

#[test]
fn quoted_array_intersection_joins_unless_at_requests_elements() {
    expect(
        r#"a=(a b); b=('a b'); print "[${a:*b}]" "[${a:|b}]" "[${(@)a:*b}]"; print ${a:|b}"#,
        0,
        "[a b] [] []\na b\n",
    );
    expect("a=(one two); b=(one two); (( ${#a:|b} == 0 ))", 0, "");
}

#[test]
fn automatic_directory_stack_changes_only_on_successful_cd() {
    let (status, out, err) = eval(
        r#"count() { print ${#${"${ dirs -p}"//[^$'\n']}}; }
        count; setopt autopushd; start=$PWD; cd sub; cd missing 2>/dev/null; count
        popd; [[ $PWD == $start ]] || exit 9; count"#,
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "1\n2\n1\n", "")
    );
    expect(
        "HOME=$PWD; dirs a b; dirs -v; dirs -c; dirs",
        0,
        "0\t~\n1\ta\n2\tb\n~\n",
    );
}

#[test]
fn argument_count_can_be_measured_or_trimmed() {
    expect(
        "set a b c; print ${##} ${##2}; print \"[${##3}]\"",
        0,
        "1 3\n[]\n",
    );
}

#[test]
fn badpattern_controls_malformed_filename_patterns() {
    let (status, out, err) = eval("unsetopt badpattern; print dir/[a; setopt badpattern; print [b");
    assert_eq!((status.last, out.as_str()), (1, "dir/[a\n"));
    assert_eq!(err, "zsh:1: bad pattern: [b\n");
    expect(
        "emulate sh; [[ ! -o badpattern ]] || exit 3; emulate zsh; [[ -o badpattern ]]",
        0,
        "",
    );
}

#[test]
fn cdablevars_uses_an_absolute_named_prefix_after_directory_lookup() {
    expect(
        "setopt cdablevars; named=$PWD; f() { local named=$PWD/sub; cd named 2>/dev/null || print local; }; f; cd named && print global",
        0,
        "local\nglobal\n",
    );
    expect(
        r#"top=$PWD; here=$PWD; rel=sub; setopt cdablevars; cd rel 2>/dev/null && exit 8
              cd here/sub; [[ $PWD == $top/sub ]] || exit 9; cd ..; unsetopt cdablevars
              cd here/sub 2>/dev/null || print disabled"#,
        0,
        "disabled\n",
    );
}

#[test]
fn line_subscripts_select_complete_lines_in_scalar_conditions() {
    expect(
        r#"devices=$'a path\n\nb path'; [[ $devices[(f)1] = 'a path' ]] || exit 3
           print -r -- "$devices[(f)-1]"; print -r -- "$devices[(f)1,(f)2]""#,
        0,
        "b path\na path\n\nb path\n",
    );
}

#[test]
fn nested_command_substitution_splits_before_join_unless_quoted() {
    expect(
        r#"joined=${(j:,:)$(print -l beta alpha)}
           print -r -- "$joined"
           print -r -- ${(j:,:)"$(print -l beta alpha)"}
           print -r -- "${(j:,:)$(print -l beta alpha)}"
           IFS=:
           print -r -- ${(j:,:)$(print -r -- 'one two:three')}"#,
        0,
        "beta,alpha\nbeta\nalpha\nbeta\nalpha\none two,three\n",
    );
}

#[test]
fn evaluation_flag_keeps_apostrophes_before_parameter_references() {
    expect(
        r#"fd=42; s="can't use \$fd"; print -r -- "${(e)s}"; print -r -- ${(e)s}"#,
        0,
        "can't use 42\ncan't use 42\n",
    );
}

#[test]
fn quoted_evaluation_preserves_multiline_command_substitution() {
    expect(
        r#"f() { print hi; }; spec='$(functions)'; definitions=$(typeset -f)
           [[ "${(e)spec}" = "$definitions" ]] && print same"#,
        0,
        "same\n",
    );
}

#[test]
fn typeset_prints_the_unique_attribute_on_a_global_array() {
    expect(
        "items=(x x y); f() { typeset -gU items; typeset -p items; }; f",
        0,
        "typeset -g -aU items=( x y )\n",
    );
}

#[test]
fn single_word_expansion_preserves_explicit_split_delimiters() {
    expect(
        r#"a='x::y:z'
              x=${(s/:/)a}; print -r -- "$x"
              b=$'one\n\ntwo'; x=${(f)b}; print -r -- "$x"
              [[ ${(s/:/)a} == 'x y z' ]] && exit 7
              case ${(s/:/)a} in ('x y z') exit 8;; (x::y:z) print case;; esac
              print -l -- ${(s/:/)a}"#,
        0,
        "x::y:z\none\n\ntwo\ncase\nx\ny\nz\n",
    );
}

#[test]
fn copying_a_function_keeps_its_definition_and_uses_the_new_call_name() {
    expect(
        r#"original() { print "$0 $1"; }
              copy() { print old; }
              functions -c original copy
              original() { print changed; }
              copy test; original
              functions -c copy TRAPUSR1
              kill -USR1 $$"#,
        0,
        "copy test\nchanged\nTRAPUSR1 10\n",
    );
    let (status, _, err) = eval("functions -c missing target");
    assert_eq!(status.last, 1);
    assert!(err.contains("no such function: missing"));
}

#[test]
fn parameter_word_length_uses_ifs_or_the_explicit_separator() {
    expect(
        r#"a=x:y:z; print ${(w)#a}
              a=('a b' ' c  d '); print ${(w)#a}
              b=x::y::z; print ${(ws/:/)#b} ${(Ws/:/)#b}
              IFS=:; print ${(w)#b}"#,
        0,
        "1\n4\n3 5\n5\n",
    );
}

#[test]
fn kill_preserves_trap_exit_and_counts_each_invalid_operand() {
    expect(
        "(trap 'exit 37' TERM; kill $$); print $?; kill -l HUP 137 9009",
        0,
        "37\n1\nKILL\n9009\n",
    );
    let (status, out, err) = eval("kill '' bogus");
    assert_eq!(status.last, 2);
    assert!(out.is_empty());
    assert_eq!(
        err,
        "zsh:kill:1: invalid pid: \nzsh:kill:1: invalid pid: bogus\n"
    );
}

#[test]
fn kill_clamps_error_counts_before_the_signal_status_range() {
    for (count, expected) in [(125, 125), (126, 1), (256, 1)] {
        let (status, _, err) = eval(&format!("kill{}", " invalid".repeat(count)));
        assert_eq!((status.last, err.lines().count()), (expected, count));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn kill_table_includes_the_host_realtime_signal_range() {
    let (status, out, err) = eval("COLUMNS=15; kill -L");
    assert_eq!((status.last, err.as_str()), (0, ""));
    let rows: Vec<_> = out.lines().map(str::trim).collect();
    let min = libc::SIGRTMIN();
    let max = libc::SIGRTMAX();
    assert_eq!(rows[31], format!("{min} RTMIN"));
    assert_eq!(rows[32], format!("{} RTMIN+1", min + 1));
    assert_eq!(rows[rows.len() - 2], format!("{} RTMAX-1", max - 1));
    assert_eq!(rows.last().unwrap(), &format!("{max} RTMAX"));
    assert_eq!(rows.len(), (32 + max - min) as usize);
}

#[test]
fn named_current_shell_substitutions_accept_namespaced_parameters() {
    expect(
        r#"print -r -- ${{.ns.val} .ns.val=outside }
              setopt ignorebraces
              print -r -- "${{.ns.val} .ns.val='two words' }"
              eval 'print -r -- ${{.ns.val} .ns.val=last }'"#,
        0,
        "outside\ntwo words\nlast\n",
    );
}

#[test]
fn declarations_identify_bindings_outside_the_current_scope() {
    expect(
        "v=world; f() { local -a a=(two words); typeset -p v a; typeset +m v a; }; f",
        0,
        "typeset -g v=world\ntypeset -a a=( two words )\nv\narray local a\n",
    );
    expect(
        "f() { local -ax e=(1 2); typeset -p e; }; f",
        0,
        "local -ax e=( 1 2 )\n",
    );
}

#[test]
fn counted_patterns_match_atoms_and_groups_in_conditions() {
    expect(
        r#"setopt extendedglob
           p='[0-9]##.[0-9](#c2)s'; [[ 12.03s = ${~p} && 12.3s != ${~p} ]] || exit 2
           [[ ababab = (ab)(#c2,3) && ab != (ab)(#c2,3) && abababab != (ab)(#c2,3) ]] || exit 3
           [[ '' = x(#c,2) && xxx = x(#c2,) && '' = (|a)(#c999999) ]]"#,
        0,
        "",
    );
}

#[test]
fn invalid_test_patterns_and_set_options_end_the_current_script() {
    for (command, code, diagnostic) in [
        (
            "unsetopt badpattern; [[ a = [a ]] || print unreachable",
            2,
            "bad pattern: [a",
        ),
        ("set -o bogus", 1, "set:1: no such option: bogus"),
    ] {
        let (status, out, err) = eval(&format!("{command}; print after"));
        assert_eq!((status.last, out.as_str()), (code, ""));
        assert!(err.contains(diagnostic), "{err}");
    }
}

#[test]
fn subshells_reset_string_traps() {
    expect(
        "trap '' INT; trap 'print caught' TERM; (trap); print x$(trap); trap",
        0,
        "x\ntrap -- '' INT\ntrap -- 'print caught' TERM\n",
    );
    expect(
        "trap 'print zerr' ZERR; (false); print after",
        0,
        "zerr\nzerr\nafter\n",
    );
    expect(
        "trap 'print zerr' ZERR; print x$(false; print in)",
        0,
        "xzerr in\n",
    );
    expect(
        "trap 'print zerr' ZERR; (false) | read -r line; print stage=$line",
        0,
        "stage=zerr\n",
    );
    expect("trap 'print dbg' DEBUG; (print in)", 0, "dbg\ndbg\nin\n");
    expect(
        "trap 'print dbg' DEBUG; print x$(print in)",
        0,
        "dbg\nxdbg in\n",
    );
}

#[test]
fn top_level_errreturn_exits_before_always_cleanup() {
    expect(
        "f() { { exit 3 } always { exit 7 }; }; f; print after",
        7,
        "",
    );
    expect(
        "setopt errexit; f() { { exit 3 } always { exit 7 }; }; f; print after",
        7,
        "",
    );
    expect(
        "f() { { exit 3 } always { return 7 }; }; f; print after",
        3,
        "",
    );
    expect(
        "setopt errexit; f() { { exit 3 } always { false }; }; f",
        3,
        "",
    );
    expect(
        "setopt errexit; f() { { exit 0 } always { false }; }; f; print after",
        0,
        "",
    );
    expect(
        "setopt errexit; f() { { false } always { print unreachable }; }; f",
        1,
        "",
    );
    let (status, out, err) =
        eval("f() { { print ${absent?missing} } always { print unreachable }; }; f");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert!(err.contains("missing"), "{err}");
    expect(
        "f() { { exit 3 } always { print cleanup; }; }; f; print after",
        3,
        "cleanup\n",
    );
    expect(
        "g() { f() { exit 4 }; { f } always { print cleanup; }; }; g; print after",
        4,
        "cleanup\n",
    );
    expect(
        "f() { exit 5 }; { f } always { print unreachable }; print after",
        5,
        "",
    );
    expect(
        "f() { ( { exit 6 } always { print unreachable } ); print subshell $? }; f",
        0,
        "subshell 6\n",
    );
    expect(
        "setopt errreturn; f() { false; }; { f } always { print unreachable; }; print after",
        1,
        "",
    );
    expect(
        "f() { { return 3 } always { print cleanup; }; }; f; print $?",
        0,
        "cleanup\n3\n",
    );
}

#[test]
fn compound_commands_do_not_recheck_a_short_circuited_list() {
    expect("setopt errexit; (false && true); print unreachable", 1, "");
    let (status, out, err) =
        eval("setopt errexit; { false && true } < /nonexistent; print unreachable");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert!(err.contains("/nonexistent"), "{err}");
    for option in ["errexit", "errreturn"] {
        expect(
            &format!("setopt {option}; case x in x) false && true;; esac; print after"),
            0,
            "after\n",
        );
        for body in [
            "{ false && true }",
            "if true; then false && true; fi",
            "case x in x) false && true;; esac",
            "for v in x; do false && true; done",
            "i=0; while (( i++ == 0 )); do false && true; done",
            "repeat 1 do false && true; done",
        ] {
            expect(
                &format!(
                    "setopt {option}; trap 'print zerr' ZERR; f() {{ {body}; print after $? }}; f"
                ),
                0,
                "after 1\n",
            );
        }
        expect(
            &format!("setopt {option}; {{ false || false }}; print unreachable"),
            1,
            "",
        );
        expect(
            &format!("setopt {option}; f() {{ {{ false && true }} }}; f; print unreachable"),
            1,
            "",
        );
        expect(
            &format!("setopt {option} pipefail; false | {{ true }}; print unreachable"),
            1,
            "",
        );
    }
}

#[test]
fn errreturn_stops_a_function_called_from_a_test() {
    for (caller, output) in [
        ("if f; then print yes; else print no; fi", "no\nafter\n"),
        ("while f; do print loop; break; done", "after\n"),
        ("f && print and", "after\n"),
        ("f || print or", "or\nafter\n"),
        ("! f; print $?", "0\nafter\n"),
        (
            "g() { if f; then print yes; fi; print in-g; }; g",
            "in-g\nafter\n",
        ),
    ] {
        expect(
            &format!(
                "setopt errreturn errexit; trap 'print zerr' ZERR; f() {{ false; print in-f; }}; {caller}; print after"
            ),
            0,
            output,
        );
    }
    expect(
        "setopt errexit; f() { false; print in-f; }; if f; then print yes; fi",
        0,
        "in-f\nyes\n",
    );
}

#[test]
fn uniqueness_on_a_tied_scalar_updates_both_values_and_keeps_distinct_attributes() {
    expect(
        r"typeset -T bytes=$'x\0y\0x' parts ''; typeset -U bytes; typeset -p parts; typeset -m bytes",
        0,
        "typeset -aT bytes parts=( x y ) ''\nbytes=$'x\\C-@y'\n",
    );
    expect(
        r"typeset -T bytes=$'a\x83b\x83a' parts $'\x83'; typeset -U bytes; print -l $parts; [[ $bytes = $'a\x83b' ]]",
        0,
        "a\nb\n",
    );
    expect(
        "f() { typeset -T LABELS=a,b,a labels ','; typeset -U LABELS; print \"$LABELS\" \"$labels\"; typeset -p LABELS labels; print ${(t)LABELS} ${(t)labels}; LABELS=b,a,b; print \"$LABELS\"; typeset +U LABELS; LABELS=a,a; print \"$labels\" }; f",
        0,
        "a,b a b\ntypeset -UT LABELS labels=( a b ) ,\ntypeset -aT LABELS labels=( a b ) ,\nscalar-local-tied-unique array-local-tied\nb,a\na a\n",
    );
}

#[test]
fn errreturn_rechecks_failed_functions_in_each_caller() {
    expect(
        "setopt errreturn; trap 'print zerr' ZERR; g() { y=${ false; print r }; print in-g $y; }; g; print after",
        0,
        "in-g zerr\nafter\n",
    );
    for (caller, output) in [("f", "zerr\nafter\n"), ("g", "zerr\nin-g\nafter\n")] {
        expect(
            &format!(
                "setopt errreturn; trap 'print zerr' ZERR; f() {{ false; print in-f; }}; g() {{ f; print in-g; }}; {caller}; print after"
            ),
            0,
            output,
        );
    }
    for caller in [
        "f",
        "g() { f; print in-g; }; g",
        "y=${ f; print reached }",
        "y=${| f; REPLY=reached }",
        "y=${ f }",
        "y=$(f; print reached)",
        "h() { y=${ f; print reached }; print in-h; }; h",
    ] {
        expect(
            &format!("setopt errreturn; f() {{ false; print in-f; }}; {caller}; print after"),
            1,
            "",
        );
    }
    expect(
        "f() { setopt localoptions errreturn; false; print in-f; }; f; print after $?",
        0,
        "after 1\n",
    );
    expect(
        "setopt errreturn; f() { false; }; f || print caught",
        0,
        "caught\n",
    );
}

#[test]
fn errreturn_leaves_current_shell_substitutions_and_their_callers() {
    for subst in ["${ false; print inner }", "${| false; REPLY=inner }"] {
        expect(&format!("setopt errreturn; y={subst}; print after"), 1, "");
        expect(
            &format!("f() {{ setopt errreturn; y={subst}; print inner; }}; f; print after"),
            1,
            "",
        );
    }
    expect(
        "setopt errreturn; print ${| REPLY=before; false; REPLY=after } $?; print after",
        0,
        "before 1\nafter\n",
    );
}

#[test]
fn current_shell_substitutions_restore_local_bindings_and_share_the_callers_argv() {
    expect(
        r#"set -- first second
           REPLY=outside
           print -r -- ${| local private=hidden; REPLY=$1; shift; return 17 } $REPLY $? $1 "${+private}"
           print -rl -- ${{words} words=('a b' c) } "${#words}"
           saved=${| return 23 }
           print $?"#,
        0,
        "first outside 17 second 0\na b\nc\n2\n23\n",
    );
    expect("print never ${ exit 31 }; print unreachable", 31, "");
}

#[test]
fn current_shell_stdout_preserves_newlines_according_to_quote_and_emulation() {
    expect(
        r#"print -r -- "A${ printf 'x\n\n' }B"
           captured=${ printf 'x\n\n' }
           print -r -- "C${captured}D"
           (emulate ksh; print -r -- "E${ printf 'x\n\n' }F")"#,
        0,
        "Ax\n\nB\nCx\nD\nExF\n",
    );
}

#[test]
fn here_document_keeps_literal_quotes_and_nested_command_quoting() {
    expect(
        r#"read -rd '' value <<END
literal \" and "${| REPLY=$'a\nb' }"
END
print -rn -- "$value""#,
        0,
        "literal \\\" and \"a\nb\"",
    );
}

#[test]
fn named_directory_table_lists_matches_and_expands_tildes() {
    expect(
        "hash -d second=/two-words first=/one; hash -dm 's*'; print ~first/sub; unhash -d first; hash -dL; hash -rd; hash -d",
        0,
        "second=/two-words\n/one/sub\nhash -d second=/two-words\n",
    );
}

#[test]
fn cartesian_arrays_stop_at_an_ordinary_split_and_ranges_align_to_the_start() {
    expect(
        "a=(a b); b=(x y); print ${^a}{1,2}$b; setopt rcexpandparam; print ${a}-${^^b}; print {08..1..-3}; setopt braceccl; print {db-da}",
        0,
        "a1x a2x b1x b2x y\na-x b-x y\n02 05 08\na b c d\n",
    );
}

#[test]
fn dot_searches_path_and_source_prefers_the_working_directory() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("lib")).unwrap();
    fs::write(dir.path().join("marker"), "project=yes").unwrap();
    fs::write(dir.path().join("lib/marker"), "library=yes").unwrap();
    for (command, expected) in [
        (". marker", "/yes"),
        ("source marker", "yes/"),
        (". ./marker", "yes/"),
    ] {
        let (_, out, err) = eval_at(
            &format!("path=(lib); {command}; print $project/$library"),
            dir.path(),
        );
        assert_eq!(err, "");
        assert_eq!(out.trim_end(), expected);
    }
    for setup in ["path=(missing)", "unset PATH", "PATH=''", "path=()"] {
        let (_, out, err) = eval_at(&format!("{setup}; . marker; print x$project"), dir.path());
        assert!(err.contains("No such file or directory"), "{setup}: {err}");
        assert_eq!(out, "x\n", "{setup}");
    }
    let (_, out, err) = eval_at("path=(.); . marker; print $project", dir.path());
    assert_eq!((out.as_str(), err.as_str()), ("yes\n", ""));
}

#[test]
fn bare_command_lookup_and_commands_parameter_follow_the_shell_path() {
    let dir = tempdir().unwrap();
    let tool = dir.path().join("lookup-marker.EXE");
    fs::write(&tool, []).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // A live search can use the current directory, but hash filling skips it.
    for (setup, status, present) in [
        ("unset PATH", 1, 0),
        ("PATH=''", 1, 0),
        ("path=()", 1, 0),
        ("path=(.)", 0, 0),
        ("path=(.); unsetopt hashlistall", 0, 1),
        ("path=($PWD)", 0, 1),
    ] {
        let (_, out, err) = eval_at(
            &format!(
                "PATHEXT=.EXE; {setup}; zmodload zsh/parameter; command -v lookup-marker.EXE >/dev/null; print $? ${{+commands[lookup-marker.EXE]}}"
            ),
            dir.path(),
        );
        assert_eq!(err, "", "{setup}");
        assert_eq!(out, format!("{status} {present}\n"), "{setup}");
    }
}

#[test]
fn plugin_identity_and_evaluation_frames_follow_the_execution_scope() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("plugin.zsh"),
        r#"f() {
        print -r -- "$0 $ZSH_ARGZERO $ZSH_EVAL_CONTEXT $ZSH_SUBSHELL"
        eval 'print -r -- $zsh_eval_context[-1]'
        (print -r -- "$(print -r -- $ZSH_EVAL_CONTEXT $ZSH_SUBSHELL)")
    }
    f
    print -r -- "$0 $ZSH_EVAL_CONTEXT""#,
    )
    .unwrap();
    let (status, out, err) = eval_at(
        r#"
        [[ $ZSH_NAME == zsh && -n $ZSH_PATCHLEVEL && -n $ZETA_VERSION && $ZSH_VERSION == 5.* ]] || exit 1
        source plugin.zsh
        print -r -- "$0 $ZSH_ARGZERO $ZSH_EVAL_CONTEXT $ZSH_SUBSHELL"
        unset ZSH_VERSION
        [[ -z ${ZSH_VERSION+x} ]]
    "#,
        dir.path(),
    );
    assert_eq!(err, "");
    assert_eq!(status.last, 0);
    assert_eq!(
        out,
        "f zsh toplevel:file:shfunc 0\neval\ntoplevel:file:shfunc:cmdsubst 2\nplugin.zsh toplevel:file\nzsh zsh toplevel 0\n"
    );
    for name in ["ZSH_EVAL_CONTEXT", "zsh_eval_context", "ZSH_SUBSHELL"] {
        assert!(eval(&format!("unset {name}")).2.contains("read-only"));
    }
}

#[test]
fn conflicting_options_are_reported_as_in_zsh_5_9_3() {
    for (script, message) in [
        ("alias -gs x", "alias:1: illegal combination of options"),
        ("alias -r -g x", "alias:1: illegal combination of options"),
        (
            "zcompile -MR x",
            "zcompile:1: illegal combination of options",
        ),
        (
            "zmodload zsh/zpty; zpty -rw x",
            "zpty:1: illegal option combination",
        ),
    ] {
        let (status, out, err) = eval(script);
        assert_eq!((status.last, out.as_str()), (1, ""), "{script}");
        assert_eq!(err, format!("zsh:{message}\n"));
    }
}

#[test]
fn zeta_version_is_the_one_public_build() {
    let (status, out, err) =
        eval("print -r -- $ZSH_NAME $ZETA_VERSION $ZSH_VERSION $ZSH_PATCHLEVEL");
    assert_eq!(err, "");
    assert_eq!(status.last, 0);
    assert_eq!(
        out,
        format!("zsh {PUBLIC_BUILD} {ZSH_VERSION} {ZSH_PATCHLEVEL}\n")
    );
    assert_eq!(PUBLIC_BUILD, "1.0.0a");
    let functions = xtask::workspace_root().join("functions");
    let (_, out, err) = eval(&format!(
        "fpath=('{}'); autoload -Uz is-at-least
        for v in 1.0.0a 1.0 0.1.1.0 1.0.0b 1.1; do is-at-least $v $ZETA_VERSION; print -n $?; done",
        functions.display()
    ));
    assert_eq!((out.as_str(), err.as_str()), ("00011", ""));
    assert_eq!(ZSH_VERSION, "5.9.3");
    assert_eq!(ZSH_PATCHLEVEL, "zsh-5.9.3-0-gb028730");
}

#[test]
fn autoload_rechecks_an_automatic_fpath_entry() {
    let dir = tempdir().unwrap();
    let lib = dir.path().join("functions");
    #[cfg(windows)]
    platform::fixture_directory(&lib, "FW");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir(&lib).unwrap();
        fs::set_permissions(&lib, fs::Permissions::from_mode(0o777)).unwrap();
    }
    fs::write(lib.join("hello"), "print loaded").unwrap();
    let script = "fpath=(functions); autoload -Uz hello; hello";
    let mut state = new_runtime("zsh", dir.path().to_owned(), &[]);
    assert_eq!(eval_in(script, state.clone()).1, "loaded\n");
    state.automatic_fpath = HashSet::from([lib]).into();
    let (status, out, err) = eval_in(script, state);
    assert_ne!(status.last, 0);
    assert!(out.is_empty());
    assert!(err.contains("function definition file not found"), "{err}");
}

#[test]
fn default_library_loads_standard_functions_and_obeys_replacement() {
    // Cargo does not install the external function data. Build a private
    // versioned library and use the same directory scan as packaged zeta.
    let dir = tempdir().unwrap();
    let share = dir.path().join("zeta");
    #[cfg(windows)]
    platform::fixture_directory(&share, "FR");
    let lib = share.join(ZSH_VERSION).join("functions");
    let misc = lib.join("Misc");
    fs::create_dir_all(&misc).unwrap();
    fs::write(
        misc.join("is-at-least"),
        "[[ $ZSH_VERSION == $1 || $ZSH_VERSION > $1 ]]",
    )
    .unwrap();
    fs::write(lib.join("compinit"), ":").unwrap();
    fs::write(
        misc.join("add-zsh-hook"),
        r#"[[ $1 == precmd ]] && precmd_functions+=("$2")"#,
    )
    .unwrap();
    fs::write(
        lib.join("vcs_info"),
        "zstyle -s ':vcs_info:test' enable mode && [[ $mode == none ]] && autoload -Uz VCS_INFO_detect_git",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Discovery rejects group-writable entries even under a private tempdir.
        for path in [
            share.join(ZSH_VERSION),
            lib.clone(),
            misc.clone(),
            misc.join("is-at-least"),
        ] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    let mut env = platform::Environment::default();
    env.set("ZETA_NO_CACHE", "1".as_ref());
    env.set("ZETA_FPATH", &fpath::installed_path(&share).unwrap());
    let state = runtime_from_environment("zsh", dir.path().into(), &[], env);
    let (status, _, err) = eval_in(r#"[[ $FPATH == "$ZETA_FPATH" ]]"#, state.clone());
    assert_eq!((status.last, err.as_str()), (0, ""));
    let (status, out, err) = eval_in(
        "autoload -Uz is-at-least compinit add-zsh-hook vcs_info; autoload +X is-at-least compinit add-zsh-hook vcs_info && is-at-least 5.9 && ! is-at-least 6 && zstyle ':vcs_info:*' enable none && vcs_info && (( $+functions[VCS_INFO_detect_git] )) && add-zsh-hook precmd example && print $precmd_functions",
        state.clone(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "example\n", "")
    );
    let (status, out, err) = eval_in(
        "fpath=(); autoload -Uz is-at-least; autoload +X is-at-least 2>/dev/null",
        state,
    );
    assert_eq!((status.last, out.as_str(), err.as_str()), (1, "", ""));
}

#[test]
fn command_lookup_reports_functions_and_silently_misses_optional_programs() {
    expect(
        "f() { : }; command -v f; command -v definitely_absent_t76",
        1,
        "f\n",
    );
}

#[test]
fn typeset_silent_controls_repeated_local_declarations() {
    expect(
        "f() { local answer=42; local answer; setopt typeset_silent; local answer; typeset -p answer }; f",
        0,
        "answer=42\ntypeset answer=42\n",
    );
}

#[test]
fn posix_argzero_reads_original_invocation_even_after_parameter_assignment() {
    expect(
        "ZSH_ARGZERO=custom; f() { emulate -L zsh; print $0; setopt posixargzero; print $0 $ZSH_ARGZERO; unsetopt posixargzero; print $0 }; f",
        0,
        "f\nzsh custom\nf\n",
    );
    assert!(
        eval("setopt posixargzero; 0=custom")
            .2
            .contains("read-only variable: 0")
    );
}

#[test]
fn nested_functions_remember_their_definition_file_after_source_returns() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("library"),
        "\nouter() {\n  inner() { print -r -- $funcsourcetrace[1] $funcfiletrace[1] }; inner\n}\n",
    )
    .unwrap();
    let (status, out, err) = eval_at("source library; outer; inner", dir.path());
    assert_eq!(status.last, 0);
    assert_eq!(err, "");
    // As in zsh, the file is the one read when `inner` was defined, by the name
    // that `source` was given.
    assert_eq!(out, "zsh:3 library:3\nzsh:3 zsh:1\n");
}

#[cfg(windows)]
#[test]
fn command_table_includes_extensionless_names_in_pathext_order() {
    let dir = tempdir().unwrap();
    for name in ["sample.exe", "sample.cmd"] {
        fs::write(dir.path().join(name), []).unwrap();
    }
    let (status, out, err) = eval_at(
        "path=($PWD); PATHEXT='.CMD;.EXE'; print ${commands[sample]:t} ${commands[sample.exe]:t}",
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert_eq!(err, "");
    assert_eq!(out, "sample.cmd sample.exe\n");
}

#[test]
fn exact_reverse_subscript_index_matches_literal_metacharacters() {
    expect(
        "a=('a?' ab 'a?'); print ${a[(Ie)a?]} ${a[(ie)a?]} ${a[(Ie)a*]}",
        0,
        "3 1 0\n",
    );
}

#[test]
fn function_listings_indent_syntax_and_keep_quoted_whitespace() {
    expect(
        "foo() { : && !; ( print 'x  y' ) | { :; } }; functions -x 2 foo",
        0,
        "foo () {\n  : && !\n  (\n    print 'x  y'\n  ) | {\n    :\n  }\n}\n",
    );
    expect(
        "parent() { f g() { :; } }; which -x0 parent",
        0,
        "parent () {\nfunction f g {\n:\n}\n}\n",
    );
}

#[test]
fn eval_parse_error_uses_the_evaluated_source_location() {
    let (status, _, err) = eval("f() { eval ':\n! | :'; }; f");
    assert_eq!(status.last, 1);
    assert_eq!(err, "(eval):2: parse error near `|'\n");
}

#[test]
fn arithmetic_output_base_is_local_to_the_expression() {
    expect(
        "typeset -i10 dec; print $(( [#16] x=31, dec=17, x )) $x $dec $((31)); setopt cbases; print $(( [#16] -31 )) $(( [##16] -31 ))",
        0,
        "16#1F 16#1F 17 31\n-0x1F -1F\n",
    );
}

#[test]
fn quote_options_apply_within_each_quoted_segment() {
    expect_script(
        r#"setopt rcquotes posixstrings
           show() { print -r -- 'that''s it' left$'x\0y'right }
           show
           unsetopt rcquotes posixstrings
           print -r -- 'a''b' $'x\0y'
           show"#,
        0,
        "that's it leftxright\nab x\0y\nthat's it leftx\0yright\n",
    );
}

#[test]
fn whole_array_and_implicit_ksh_element_assignments() {
    expect(
        "a=(left right); setopt ksharrays; a+=x; a[@]+=more; print -l -- \"${a[@]}\"; a=one; print -l -- \"${a[*]}\"",
        0,
        "leftx\nright\nmore\none right more\n",
    );
}

#[test]
fn function_listing_completes_pending_here_documents() {
    expect(
        "sample() { print 'a  b'<<END }; functions -x2 sample\nEND",
        0,
        "sample () {\n  print 'a  b' <<END\nEND\n}\n",
    );
    expect(
        "sample() { { read answer <<END; }; print -r -- \"$answer\"; }\nvalue\nEND\neval \"$(functions sample)\"; sample",
        0,
        "value\n",
    );
}

#[test]
fn read_pops_one_editor_buffer_preserving_bytes_and_field_splitting() {
    expect(
        r#"print -z -- old; print -rz -- $'a b\nc'; read -rz first rest; print -r -- "$first|$rest"; read -z; print "$REPLY"; read -z; print "$?:$REPLY""#,
        0,
        "a|b\nc\nold\n1:\n",
    );
    expect(
        r#"print -rz -- $'\xff'; read -rz; print $(( [#16] #REPLY ))"#,
        0,
        "16#FF\n",
    );
}

#[test]
fn printf_formats_nonfinite_constants_and_signed_zero() {
    expect(
        "Infinity=4; printf '%.1f %f %g %E %.1f' Infinity nan NaN -inf -0.0",
        0,
        "inf nan nan -inf -0.0",
    );
}

#[test]
fn loop_control_obeys_the_enclosing_shell_and_argument_count() {
    let (status, out, err) = eval("f() {\n break\n}; f");
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(
        err,
        "f:break:1: not in for, while, until, select, or repeat loop\n"
    );
    expect(
        "f() { break 9 }; for x in a b; do print $x; f; done; print done",
        0,
        "a\ndone\n",
    );
    let (status, out, err) = eval("for x in a b; do (continue; print no); done");
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(
        err.matches("not in same subshell as first enclosing loop")
            .count(),
        2
    );
    expect(
        "false; for x in $(print value; false); do print $?:$x; done",
        0,
        "1:value\n",
    );
}

#[test]
fn namespaced_array_shift_keeps_explicit_targets_in_diagnostics() {
    let (status, out, err) = eval(
        "() { local -a .ns.items=(one two); shift .ns.items; print \"${.ns.items}\"; shift 3 .ns.items argv } a",
    );
    assert_eq!(status.last, 1);
    assert_eq!(out, "two\n");
    assert_eq!(
        err,
        "(anon):shift: shift count must be <= ${#.ns.items}\n(anon):shift: shift count must be <= ${#argv}\n"
    );
}

#[test]
fn glob_subscripts_slice_the_sorted_matches() {
    expect(
        ": >c; : >a; : >b; i=2; print -r -- ?([i,-1]); print start ?([-99,2]) ?([3,1]) end; print ?(.,/[2])",
        0,
        "b c\nstart a b end\nb\n",
    );
}

#[test]
fn getopts_tracks_clusters_and_preserves_plus_for_option_arguments() {
    expect(
        "set -- +ax -bval; while getopts :ab: opt; do print \"$opt/$OPTARG/$OPTIND\"; done; print $OPTIND",
        0,
        "+a//1\n?/+x/1\nb/val/3\n3\n",
    );
    expect(
        "set -- -x +a; getopts -p :a opt; print \"$opt/$OPTARG/$OPTIND\"; getopts -p :a opt; print $?",
        0,
        "?/x/2\n1\n",
    );
}

#[test]
fn sourcing_null_resets_status_like_an_empty_script() {
    expect("false; . /dev/null", 0, "");
}

#[test]
fn chase_links_defaults_and_overrides_are_per_invocation() {
    let (_dir, path) = long_tempdir();
    let mut shell = new_runtime("zsh", path.clone(), &[]);
    for enabled in [false, true, false] {
        if enabled {
            shell.options.insert_id(opt!("chaselinks"));
        } else {
            shell.options.remove_id(opt!("chaselinks"));
        }
        for allow_quiet in [true, false] {
            assert_eq!(shell.directory_flags(&[], allow_quiet).0, enabled);
            for (flags, expected) in [
                ("-L", false),
                ("-P", true),
                ("-P -L", false),
                ("-L -P", true),
                ("-- -P", enabled),
            ] {
                let args: Vec<_> = flags
                    .split_whitespace()
                    .map(|s| s.as_bytes().to_vec())
                    .collect();
                assert_eq!(
                    shell.directory_flags(&args, allow_quiet).0,
                    expected,
                    "{flags}"
                );
            }
        }
    }
    fs::create_dir(path.join("-L")).unwrap();
    let (status, out, err) = eval_at(
        "start=$PWD; setopt CHASE_LINKS; pushd -q -- -L && popd && [[ $PWD = $start ]] && print ok",
        &path,
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "ok\n");
}

#[cfg(any(unix, windows))]
fn directory_symlink_fixture() -> Option<(tempfile::TempDir, PathBuf)> {
    let dir = tempdir().unwrap();
    let root = platform::physical_directory(dir.path()).unwrap();
    let target = root.join("nested").join("destination");
    fs::create_dir_all(&target).unwrap();
    let link = root.join("shortcut");
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_dir(&target, &link);
    if let Err(e) = result {
        if matches!(
            e.kind(),
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported
        ) || cfg!(windows) && e.raw_os_error() == Some(1314)
        {
            eprintln!("skipping directory symlink case: {e}");
            return None;
        }
        panic!("could not create directory symlink: {e}");
    }
    Some((dir, root))
}

#[cfg(any(unix, windows))]
#[test]
fn chasedots_resolves_a_symlink_before_its_parent() {
    let Some((_dir, root)) = directory_symlink_fixture() else {
        return;
    };
    for (mode, expected) in [("unsetopt", "$start"), ("setopt", "$start/nested")] {
        for command in [
            "cd ./shortcut/..",
            "pushd ./shortcut/..",
            "cd ./shortcut && [[ $PWD = $start/shortcut ]] && cd ..",
        ] {
            let source = format!(
                "start=$PWD; unsetopt CHASE_LINKS; {mode} CHASE_DOTS; {command} && [[ $PWD = {expected} ]]"
            );
            let (status, _, err) = eval_at(&source, &root);
            assert_eq!(status.last, 0, "{source}: {err}");
        }
    }
}

#[cfg(any(unix, windows))]
#[test]
fn chase_links_resolves_cd_pushd_and_pwd() {
    let Some((_dir, root)) = directory_symlink_fixture() else {
        return;
    };
    let root_text = String::from_utf8(word::directory_bytes(&root)).unwrap();
    let logical = format!("{root_text}/shortcut");
    let physical = format!("{root_text}/nested/destination");
    for (mode, parent) in [
        ("unsetopt", root_text.clone()),
        ("setopt", format!("{root_text}/nested")),
    ] {
        let source = format!("{mode} CHASE_LINKS; pushd ./shortcut/.. && pwd && popd && pwd");
        let (status, out, err) = eval_at(&source, &root);
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, format!("{parent}\n{root_text}\n"), "{source}");
    }
    for command in ["cd", "pushd"] {
        for (setup, flags, expected) in [
            ("unsetopt CHASE_LINKS", "", &logical),
            ("setopt CHASE_LINKS", "", &physical),
            ("setopt physical", "-L", &logical),
            ("unsetopt CHASE_LINKS", "-P", &physical),
        ] {
            let source = format!(
                "{setup}; {command} {flags} ./shortcut && print -r -- \"$PWD\" \"$OLDPWD\" && pwd -L"
            );
            let (status, out, err) = eval_at(&source, &root);
            assert_eq!(status.last, 0, "{source}: {err}");
            assert_eq!(
                out,
                format!("{expected} {root_text}\n{expected}\n"),
                "{source}"
            );
        }
    }
    let (status, out, err) = eval_at(
        "cd -L ./shortcut; pwd; setopt CHASE_LINKS; pwd; pwd -L; print -r -- \"$PWD\"; unsetopt CHASE_LINKS; pwd -P; pwd",
        &root,
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(
        out,
        format!("{logical}\n{physical}\n{logical}\n{logical}\n{physical}\n{logical}\n")
    );
}

#[test]
fn pwd_and_logical_directory_use_the_same_path_spelling() {
    expect("cd sub; [[ $(pwd) = $PWD ]]", 0, "");
}

#[test]
fn closed_input_is_eof_and_reclosing_a_named_descriptor_fails() {
    expect("value=old; read value <&-; print \"$?:$value\"", 0, "1:\n");
    let (status, _, err) = eval("exec {hold}<&0; exec {hold}<&-; read {hold}<&-");
    assert_eq!(status.last, 1);
    assert!(err.contains("failed to close file descriptor 10"), "{err}");
}

#[test]
fn reversed_slice_assignment_inserts_and_preserves_the_tail() {
    expect(
        "a=(a b c); a[3,1]=(x y); print -r -- \"$a\"; a[7,3]=z; print -l -- \"${a[@]}\"",
        0,
        "a b x y c\na\nb\nx\ny\nc\n\nz\n",
    );
}

#[test]
fn positional_append_keeps_existing_values_and_extends_argv() {
    expect(
        "0=base; 0+=0; set -- one two; 2+=suffix; 4+=end; print -r -- \"$0/$#/$1/$2/$3/$4\"",
        0,
        "base0/4/one/twosuffix//end\n",
    );
}
#[test]
fn unset_patterns_remove_matching_parameters_and_exports() {
    expect(
        r#"export TEST_LC_A=1; TEST_LC_B=2; TEST_LANG=keep; unset -m 'TEST_LC_*'; print ":${TEST_LC_A}:${TEST_LC_B}:$TEST_LANG"; unset -m 'TEST_LC_*'"#,
        1,
        ":::keep\n",
    );
}

#[test]
fn eval_round_trips_multiline_and_nul_quoted_arguments() {
    expect(
        r#"a=$'a\nb\0c'; eval "set -- ${(q+)a} ${(qqqq)a}"; [[ $1 == "$a" && $2 == "$a" ]] && print ok"#,
        0,
        "ok\n",
    );
}

#[test]
fn argv_edits_preserve_the_function_arguments() {
    expect(
        "f() { shift; argv+=(tail); argv[2]=updated; print -l -- \"$@\" }; f skip first second",
        0,
        "first\nupdated\ntail\n",
    );
}

#[test]
fn print_reports_the_invalid_descriptor_operand_in_eval() {
    let (status, out, err) = eval("eval 'print -u $missing Another word'");
    assert_eq!(status.last, 1);
    assert!(out.is_empty());
    assert_eq!(err, "(eval):print:1: number expected after -u: Another\n");
}

#[test]
fn completion_expansions_keep_ranges_pattern_quotes_and_variable_separators() {
    expect(
        r#"
        setopt extendedglob
        xs=({c..a} {α..γ})
        print -r -- "$xs" "${(M)xs[1]##z*}"
        sep=, items='left,right,'
        a=( "${(@ps.$sep.)items}" )
        print -r -- "$#a|${a[1]}|${a[2]}|${a[3]}"
        text='A(B)'; [[ $text = ${(b)~text} ]] && print literal
        set -- x - yes -
        print $(( argv[(ib:2:)-] ))
    "#,
        0,
        "c b a α β γ \n3|left|right|\nliteral\n2\n",
    );
}

#[test]
fn matched_parameter_listing_preserves_types_and_shows_hidden_values() {
    expect(
        r#"
        zmodload zsh/parameter
        vals=(red blue)
        typeset -H hidden_label=blue
        list() {
            local tmp
            print -r -- "$parameters[vals] $parameters[hidden_label] $parameters[tmp] $parameters[path]"
            typeset -m vals hidden_label
        }
        list
    "#,
        0,
        "array scalar-hideval scalar-local array-tied-special\nvals=( red blue )\nhidden_label=blue\n",
    );
}

#[test]
fn namespaced_nameref_dynamic_keys() {
    expect(
        "zmodload zsh/hlgroup; typeset -n colors=.zle.sgr groups=.zle.hlgroups
         groups[accent]=bold; print ${colors[accent]} ${colors[fg=green,bold]}
         unset 'groups[accent]'; print ${+.zle.hlgroups[accent]}",
        0,
        "1 32;1\n0\n",
    );
}

#[test]
fn namespaced_nameref_trailing_dot() {
    expect(
        "k.=empty; k.2=test; typeset -n ptr=k.; print $ptr ${k.2}
         ptr=changed; print ${k.}; unset ptr; print ${+k.}",
        0,
        "empty test\nchanged\n0\n",
    );
}

#[test]
fn namespaced_nameref_scalar_operations() {
    expect(
        ".ns.var=initial; typeset -n ref=.ns.var; print $ref
         ref=updated; print ${.ns.var}; unset ref; print ${+.ns.var}
         typeset -n .zle.ptr=.term.value; .zle.ptr=created; print ${.term.value}",
        0,
        "initial\nupdated\n0\ncreated\n",
    );
}

#[test]
fn namespaced_nameref_ksh_subscripts() {
    expect(
        ".abc.items=(one two three)
         () { typeset -n .abc.ptr=.abc.items; emulate -L ksh
              print ${!.abc.ptr} ${(k).abc.ptr} ${(!).abc.ptr} ${.abc.ptr}
              print ${!.abc.ptr[2]} ${(k).abc.ptr[2]} ${(!).abc.ptr[2]} ${.abc.ptr[2]} }",
        0,
        "one one .abc.items one\n2 2 b three\n",
    );
}

#[test]
fn hidden_nameref_expires_before_its_shadow_is_removed() {
    expect(
        "typeset -n ptr link=ptr
         bindref() { local v=inner; link=v; print $link }
         shadow() { local ptr=other; bindref; print $ptr }
         sibling() { local v=second; ptr=wrong; print $? $v }
         shadow; sibling",
        0,
        "inner\nother\n1 second\n",
    );
}

#[test]
fn delayed_nameref_binds_where_initialized_unless_upscope() {
    expect(
        "v=outer
         start() { local -n ptr; local -nu up; bindref; print $ptr $up }
         bindref() { local v=inner; ptr=v; up=v; print $ptr $up }
         start",
        0,
        "inner outer\nouter outer\n",
    );
    expect(
        "typeset -n ptr; bindref() { local v=inner; ptr=v }; bindref; ptr=wrong; print $? ${+v}",
        0,
        "1 0\n",
    );
}

#[test]
fn nameref_does_not_follow_a_reused_function_scope() {
    expect(
        "bindref() { local v=first; typeset -gn ptr=v; print $ptr }
         sibling() { local v=second; ptr=wrong; print $? $v }
         bindref; sibling; ptr=wrong; print $? ${+v}",
        0,
        "first\n1 second\n1 0\n",
    );
    expect(
        "v=outer; bindref() { local v=first; typeset -gn ptr=v }
         sibling() { local v=second; ptr=updated; print $? $v }
         bindref; sibling; print $v",
        0,
        "0 second\nupdated\n",
    );
    expect(
        "bindref() { typeset -gn ptr=missing }; bindref; ptr=created; print $? $missing",
        0,
        "0 created\n",
    );
}

#[test]
fn named_references_follow_the_declaring_scope() {
    expect(
        "v=outer; f() { local v=inner; local -nu ref=v; ref+=x; print $ref $v }; f; typeset -n a=v; typeset -n b=a; b+=y; print $v",
        0,
        "outerx inner\nouterxy\n",
    );
    expect(
        "typeset -n item=words; item=(one two); item[2]=end; print $words",
        0,
        "one end\n",
    );
    let (_, _, err) = eval("typeset -n a=b; typeset -n b=a");
    assert!(err.contains("self reference"));
}

#[test]
fn match_lengths_and_clobber_overrides() {
    expect(
        "s=abcde; print ${(N)s#ab*} ${(N)s##ab*} ${(N)s%*de} ${(N)s%zz}",
        0,
        "2 5 2 0\n",
    );
    let (s, out, err) = eval(
        "setopt NO_CLOBBER; print one >f; print bad >f; read v <f; print $v; print two >|f; read v <f; print $v; print three >!f; read v <f; print $v",
    );
    assert_eq!(s.last, 0);
    assert_eq!(out, "one\ntwo\nthree\n");
    assert!(err.contains("File exists: f"), "{err}");
}

#[test]
fn unset_and_keyed_assignment_through_named_references() {
    expect(
        "typeset -A h; typeset -n r=h; r=([tag]=blue); print $h[tag]; unset 'r[tag]'; print ${#h}; r=([tag]=green); unset -n r; print $h[tag]",
        0,
        "blue\n0\ngreen\n",
    );
    expect(
        "v=outer; f() { local v=inner; local -nu r=v; unset r; print $v }; f; print ${v:-gone}",
        0,
        "inner\ngone\n",
    );
}

#[test]
fn read_timeout_trap_and_coprocess_channels() {
    let dir = tempdir().unwrap();
    let (input, mut sender) = platform::pipe().unwrap();
    let (mut receiver, output) = platform::pipe().unwrap();
    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut s = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    let fds = s.fds.clone();
    s.shell.coprocess = Some([Arc::new(input), Arc::new(output)]);
    assert_eq!(
        s.shell
            .builtin(b"read", &[b"-pt0".to_vec()], &fds)
            .unwrap()
            .unwrap(),
        1
    );
    s.shell.host = Some(Default::default());
    s.shell.traps.insert("TERM".into(), b"handled=yes".to_vec());
    sender.write_all(b"answer\n").unwrap();
    signals::queue(15);
    let code = s
        .shell
        .builtin(b"read", &[b"-p".to_vec(), b"reply".to_vec()], &fds)
        .unwrap()
        .unwrap();
    assert_eq!(code, 0);
    assert_eq!(s.shell.get("handled").unwrap().scalar(), b"yes");
    assert_eq!(s.shell.get("reply").unwrap().scalar(), b"answer");
    s.shell
        .builtin(b"print", &[b"-p".to_vec(), b"done".to_vec()], &fds)
        .unwrap()
        .unwrap();
    let mut check = [0; 5];
    receiver.read_exact(&mut check).unwrap();
    assert_eq!(&check, b"done\n");
}

#[test]
fn compound_foreground_tails_only_copy_back_supported_state() {
    let dir = tempdir().unwrap();
    let mut s = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    s.shell.worker = Some("zeta".into());
    s.shell
        .evaluate(
            b"consume() { read value; echo \"$value\"; }; recurse() { recurse; };",
            "test",
            &s.fds,
        )
        .unwrap();
    for (code, supported) in [
        ("cat | { read v; print -- \"$v\"; }", true),
        ("cat | while read -r line; do echo \"$line\"; done", true),
        ("cat | { read v; answer=$v; grep x; }", true),
        ("cat | { read v; cd elsewhere; }", false),
        ("cat | { print -v changed word; }", false),
        ("cat | ( cd elsewhere )", true),
        ("cat | consume", true),
        ("cat | recurse", false),
    ] {
        let script = zeta_parse::parse(code).unwrap();
        assert_eq!(
            s.shell
                .group_tail(script.list[0].first.commands.last().unwrap()),
            supported,
            "{code}"
        );
    }
}

#[test]
fn pipeline_assignments_survive_the_worker_boundary() {
    let dir = tempdir().unwrap();
    let fds = (0..3)
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut parent = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    let mut worker = parent.shell.clone();
    let mut packet = tempfile().unwrap();
    packet.write_all(&[1]).unwrap();
    let packet = Arc::new(packet);
    worker.pipeline_result = Some(packet.clone());
    worker
        .evaluate(
            b"value=one; read -A list <<< 'x y'; ( value=private ); final=$value",
            "test",
            &parent.fds,
        )
        .unwrap();
    packet.as_ref().write_all(&80u32.to_le_bytes()).unwrap();
    packet.as_ref().write_all(b"partial").unwrap();
    parent
        .shell
        .restore_pipeline_result(&packet, &parent.fds)
        .unwrap();
    assert_eq!(parent.shell.get("value").unwrap().scalar(), b"one");
    assert_eq!(parent.shell.get("list").unwrap().fields(), [b"x", b"y"]);
    assert_eq!(parent.shell.get("final").unwrap().scalar(), b"one");
}

#[test]
fn times_reports_both_pairs_of_cpu_times() {
    let (status, out, err) = eval("times");
    assert_eq!((status.last, err.as_str()), (0, ""));
    let rows = out
        .lines()
        .map(|s| s.split_whitespace().collect::<Vec<_>>())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row.len(), 2);
        for time in row {
            let (mins, seconds) = time.strip_suffix('s').unwrap().split_once('m').unwrap();
            assert!(mins.parse::<u64>().is_ok() && seconds.parse::<f64>().is_ok());
        }
    }
}

#[test]
fn timefmt_reports_peak_resident_memory_for_the_shell() {
    let (status, _, err) = eval("TIMEFMT='%J %M'; time");
    assert_eq!(status.last, 0);
    let peak = err.lines().next().unwrap().strip_prefix("shell ").unwrap();
    assert!(peak.parse::<u64>().unwrap() > 0);
}

#[cfg(target_os = "linux")]
#[test]
fn descriptor_limits_remain_local_to_the_shell_scope() {
    let hard = platform::get_limit(libc::RLIMIT_NOFILE).unwrap()[1];
    let (status, out, err) = eval(
        "ulimit -n 8; (ulimit -Sn 4; ulimit -Sn); ulimit -Sn; ulimit -Hn; limit descriptors; limit -s; unlimit descriptors; ulimit -Sn",
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    let hard = if hard == libc::RLIM_INFINITY {
        "unlimited".into()
    } else {
        hard.to_string()
    };
    assert_eq!(out, format!("4\n8\n{hard}\ndescriptors     8\n{hard}\n"));
}

#[test]
fn d02_brace_arguments_and_named_descriptors() {
    for (left, right, name) in [("a", "b", "channel"), ("first", "last", "fd_2")] {
        let dir = tempdir().unwrap();
        let source = format!(
            "print {{{left},{right}}}>out; exec {{{name}}}>file; print ${name}; print {right} >&${name}; exec {{{name}}}>&-"
        );
        let (status, out, err) = eval_at(&source, dir.path());
        assert_eq!((status.last, err), (0, String::new()));
        assert!(out.trim().parse::<i32>().unwrap() >= 10);
        assert_eq!(
            fs::read_to_string(dir.path().join("out")).unwrap(),
            format!("{left} {right}\n")
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("file")).unwrap(),
            format!("{right}\n")
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
#[test]
fn named_fds_and_dump_substitutions() {
    expect(
        r#"a=(suggest accept); b=(.\* _\* ${a/#/autosuggest-}); w=(autosuggest-suggest self-insert _helper .builtin); print -l -- ${w:#${(j:|:)~b}}; print ${a/%/!}"#,
        0,
        "self-insert\nsuggest! accept!\n",
    );
    expect(
        "exec {fd}>dump; print hello >&$fd; exec {fd}>&-; read value < dump; print $value; f=(/t/_a /t/_b /t/skip); a=(_a _b); print ${${(M)f:#*/(${(~j.|.)a})}:t}; print ${(Oa)a}",
        0,
        "hello\n_a _b\n_b _a\n",
    );
}
#[test]
fn glob_owner_and_permission_tests_use_file_metadata() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("file");
    fs::write(&path, b"").unwrap();
    let (uid, _, mode) = platform::file_access(&path, &path.metadata().unwrap(), true).unwrap();
    let (status, out, err) = eval_at(
        &format!(
            "setopt extendedglob; a=(file(N-u{uid})); b=(file(N-^u{uid})); c=(file(N-f:o+w:)); print ${{#a}} ${{#b}} ${{#c}}"
        ),
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert_eq!(err, "");
    assert_eq!(out, format!("1 0 {}\n", usize::from(mode & 0o002 != 0)));
}
#[test]
fn trap_scopes_preserve_status_and_suppress_test_failures() {
    expect(
        "setopt errexit; f() { { exit 3 } always { (false); print continued }; }; f",
        3,
        "continued\n",
    );
    expect(
        "inner() { trap 'return 3' EXIT; return 2 }; outer() { inner; return 1 }; outer; print $?",
        0,
        "3\n",
    );
    expect(
        "setopt errexit; f() { { return 3 } always { false }; }; f",
        3,
        "",
    );
    expect(
        "trap 'print end:$?' EXIT; f() { trap 'print local:$?' EXIT; return 7 }; f; print status:$?; false",
        1,
        "local:7\nstatus:7\nend:1\n",
    );
    expect(
        "trap 'print err:$?' ZERR; if false; then print bad; fi; false && print bad; ! true; false; print done",
        0,
        "err:1\ndone\n",
    );
    expect(
        "TRAPINT() { print sig:$1 }; kill -s INT $$; kill -l 143; trap - INT",
        0,
        "sig:2\nTERM\n",
    );
    expect(
        "f() { setopt errreturn; false; print bad }; f; print status:$?",
        1,
        "",
    );
}

#[test]
fn autoloaded_functions_share_normal_scopes_and_cache_their_source() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("greet"),
        b"local greeting=hello; print $greeting $1",
    )
    .unwrap();
    fs::write(
        dir.path().join("wrapped"),
        b"wrapped() { print wrapper $1 }",
    )
    .unwrap();
    let (s, out, err) = eval_at(
        "FPATH=.; autoload -Uz greet; autoload -k wrapped; autoload +X greet; print bad > greet; greet world; wrapped yes; print ${+greeting}; unfunction greet; whence -w greet",
        dir.path(),
    );
    assert_eq!(err, "");
    assert_eq!(s.last, 1);
    assert!(out.starts_with("hello world\nwrapper yes\n0\n"), "{out}");
}
#[test]
fn modules_load_dependencies_and_respect_selective_features() {
    expect(
        "zmodload -F zsh/datetime p:EPOCHSECONDS; zmodload -lF zsh/datetime; zmodload -Fe zsh/datetime -b:strftime; print $?; zmodload zsh/computil; zmodload -e zsh/zle zsh/complete; print $?; zmodload -u zsh/complete 2>/dev/null; print $?; zmodload -u zsh/computil zsh/complete; zmodload -e zsh/complete",
        1,
        "-b:strftime\n+p:EPOCHSECONDS\n-p:EPOCHREALTIME\n-p:epochtime\n0\n0\n1\n",
    );
}
#[test]
fn zparseopts_gnu_splits_equals_and_names_user_errors() {
    expect(
        r#"parse() {
            local -a out
            zparseopts -n prog -D -E -F -G -a out - a b: c:: -bbb: -ccc::+
            print -l -- $out
            print -r -- --
            print -l -- $argv
        }
        parse a -bc --bbb=c --ccc d -cd --ccc="#,
        0,
        "-b\nc\n--bbb\nc\n--ccc=\n-cd\n--ccc=\n--\na\nd\n",
    );
    let (status, out, err) =
        eval("set -- -x; local -a out; zparseopts -n prog -F -G -a out - a; print -r -- $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "1\n", "prog: bad option: -x\n")
    );
    let (status, out, err) =
        eval("set -- --a; local -a out; zparseopts -n prog -F -G -a out - a; print -r -- $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "1\n", "prog: bad option: --a\n")
    );
    let (status, out, err) =
        eval("set -- -a; local -a out; zparseopts -n prog -G -a out - a:; print -r -- $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "1\n", "prog: missing argument for option: -a\n")
    );
}

#[test]
fn utilities_and_math_are_callable_through_feature_dispatch() {
    expect(
        "zstyle ':test:*' tag base; zstyle :test:exact tag specific; zstyle -s :test:exact tag value; print $value; zmodload zsh/mathfunc zsh/datetime; print $((int(sqrt(81)))) ; TZ=UTC strftime '%F %T' 0; f() { local -A opts; zparseopts -D -A opts - a b:; print $opts[-b] $argv; }; f -ab2 remaining",
        0,
        "specific\n9\n1970-01-01 00:00:00\n2 remaining\n",
    );
}
#[test]
fn emulation_restores_function_options() {
    expect(
        "f() { emulate -L ksh; emulate; }; f; emulate",
        0,
        "ksh\nzsh\n",
    );
}
#[test]
fn scripts_keep_bangs_literal_with_bang_hist_enabled() {
    expect(
        "setopt BANG_HIST\nprint !!\nprint -s 'echo first'\nfc -ln\nprint $HISTSIZE $SAVEHIST",
        0,
        "!!\necho first\n30 0\n",
    );
}

#[test]
fn extended_patterns_share_captures_and_character_boundaries() {
    expect(
        r#"setopt extendedglob
        [[ AbBA7 = (#ib)([a-bA-B]##)([[:digit:]]) ]] && print $match $mbegin $mend
        [[ ABab = (#l)abAB ]] || print upper-is-literal
        [[ readme = (#a1)raedme && readme = (#a1)reedme && readme = (#a1)readmee && readme = (#a1)readm ]]
        print $?
        case café in (^x*~*z)) print ok;; esac
        x=café; print "${x%?}" "${x#(ca|xx)}" "${x/(#i)AF/_}"
        [[ 'a*b' = 'a*'? && a = (a|b)# && q != [!q] ]] && print mixed"#,
        0,
        "AbBA 7 1 5 4 5\nupper-is-literal\n0\nok\ncaf fé c_é\nmixed\n",
    );
}
#[test]
fn substituted_pattern_ending_in_backslash_keeps_the_following_alternative() {
    // comptest's esctest strips `(<FINISH>|$~csi|$~osc|$~dcs|?)`; osc and dcs
    // end in ESC backslash. That backslash must not escape the next `|`.
    expect(
        r#"setopt extendedglob
        v='q\'; a=$'\r\nX'
        print -r -- ${#${a##(<F>|$~v|?)}} ${#${a##($~v|?)}}
        [[ '|' = (q$~v) ]] && print bar || print no
        [[ 'q\' = $~v ]] && print literal"#,
        0,
        "2 2\nno\nliteral\n",
    );
}

#[cfg(windows)]
#[test]
fn conpty_input_keeps_a_csi_prefix_across_writes() {
    let mut wire = Vec::new();
    zpty::write_input(&mut wire, b"a\x1b[23$").unwrap();
    zpty::write_input(&mut wire, b"\x18q").unwrap();
    assert_eq!(wire, b"a\x1b[0;0;27;1;0;1_[23$\x18q");
}

#[cfg(windows)]
#[test]
fn conpty_input_preserves_interrupted_and_complete_csi_in_one_write() {
    let mut wire = Vec::new();
    zpty::write_input(&mut wire, b"\x1b[5\x02\x1b[A\x1b[").unwrap();
    assert_eq!(wire, b"\x1b[0;0;27;1;0;1_[5\x02\x1b[A\x1b[0;0;27;1;0;1_[");
}

#[test]
fn filenames_expand_after_substitutions_and_before_redirects() {
    expect(
        r#"print *.log $(print old >sub.log); print new >s*.log; <sub.log
        x='*.log'; print -r -- $x "$x" $~x '*.log' \*.log
        a=(sub/*.txt(N) *.log); print $a; a=(*.new $( : > file.new )); print $a
        noglob print *.log; print {s*,missing*}(N)
        print literal <<< *.log"#,
        0,
        "sub.log\nnew\n*.log *.log sub.log *.log *.log\nsub.log\nfile.new\n*.log\nsub sub.log\nliteral\n",
    );
    let dir = tempdir().unwrap();
    for f in ["a", "b"] {
        fs::write(dir.path().join(f), b"keep").unwrap();
    }
    let (status, _, err) = eval_at("unsetopt multios; print literal > [ab]", dir.path());
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(fs::read(dir.path().join("[ab]")).unwrap(), b"literal\n");
    for f in ["a", "b"] {
        assert_eq!(fs::read(dir.path().join(f)).unwrap(), b"keep");
    }
    let (status, out, err) = eval_at("print both >[ab]; print more >>{a,b}; <{a,b}", dir.path());
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "both\nmore\nboth\nmore\n", "")
    );
    let (_, _, err) = eval_at("print lost > missing*(N)", dir.path());
    assert!(err.contains("redirection failed (no match)"));
}

#[test]
fn brace_expanded_redirect_targets_fan_out_into_temp_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for name in ["dir1", "dir2", "dir3", "dir4"] {
        fs::create_dir_all(root.join("glob.tmp").join(name)).unwrap();
    }
    fs::create_dir_all(root.join("glob.tmp").join("dir3").join("subdir")).unwrap();
    let (status, out, err) = eval_at(": >glob.tmp/{,{dir1,dir2}/}{a,b,c}; print x >{a,b,c}", root);
    assert_eq!(status.last, 0, "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(err.is_empty(), "{err}");
    for name in ["a", "b", "c"] {
        let created = root.join("glob.tmp").join(name);
        assert!(created.is_file(), "{}", created.display());
        assert_eq!(fs::read(&created).unwrap(), b"");
        assert_eq!(fs::read(root.join(name)).unwrap(), b"x\n");
    }
    for directory in ["dir1", "dir2"] {
        for name in ["a", "b", "c"] {
            let created = root.join("glob.tmp").join(directory).join(name);
            assert!(created.is_file(), "{}", created.display());
            assert_eq!(fs::read(&created).unwrap(), b"");
        }
    }
    assert!(!root.join("glob.tmp").join("dir3").join("a").exists());
    assert!(!root.join("glob.tmp").join("dir4").join("a").exists());
    assert!(!root.join("{a,b,c}").exists());
    let (status, out, err) = eval_at("unsetopt multios; print y >{p,q}", root);
    assert_eq!(status.last, 0, "{err}");
    assert!(out.is_empty() && err.is_empty(), "{out}{err}");
    assert_eq!(fs::read(root.join("{p,q}")).unwrap(), b"y\n");
    assert!(!root.join("p").exists());
    assert!(!root.join("q").exists());
    assert_eq!(fs::read(root.join("c")).unwrap(), b"x\n");
}

#[test]
fn glob_options_apply_per_command_and_per_pattern() {
    expect(
        r#"setopt csh_null_glob
        print missing* sub* missing2*
        (print missing* literal) 2>/dev/null || print all-missing
        print sub* missing*(N)
        setopt null_glob; print a missing* b
        unsetopt null_glob csh_null_glob nomatch; print missing*
        setopt no_glob; [[ -o NO_GLOB ]] && print s*; unsetopt no_glob; print s*"#,
        0,
        "sub\nall-missing\nsub\na b\nmissing*\ns*\nsub\n",
    );
    let (s, out, err) = eval("print missing*; print lost");
    assert_eq!((s.last, out.as_str()), (1, ""));
    assert!(err.contains("no matches found: missing*"));
}

#[test]
fn glob_qualifiers_filter_sort_select_and_modify_names() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("sub")).unwrap();
    for (f, size, time) in [
        ("b.txt", 5, 3),
        ("a.log", 3, 1),
        ("c.txt", 1, 2),
        (".dot", 0, 0),
    ] {
        let file = fs::File::create(root.join(f)).unwrap();
        file.set_len(size).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + time))
            .unwrap();
    }
    fs::write(root.join("sub/name.txt"), b"").unwrap();
    let (status, out, err) = eval_at(
        r#"print *(.on); print *(/); print *(.om); print *(.L+3)
        print *(.[2]) *(.[-1]); print sub/*(:t) sub/*(:h) sub/*(:r) sub/*(:e)
        print *(.D); setopt glob_dots; print *(.); unsetopt glob_dots; print *(.)
        setopt extendedglob; print **/*.txt~sub/*
        print **/*.txt; print ***/*.txt; print (#i)SuB/NAME.TXT; print (.dot|absent)"#,
        root,
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        concat!(
            "a.log b.txt c.txt\nsub\nb.txt c.txt a.log\nb.txt\n",
            "b.txt c.txt\nname.txt sub sub/name txt\n.dot a.log b.txt c.txt\n.dot a.log b.txt c.txt\n",
            "a.log b.txt c.txt\nb.txt c.txt\nb.txt c.txt sub/name.txt\nb.txt c.txt sub/name.txt\nsub/name.txt\n.dot\n"
        )
    );
}

#[cfg(unix)]
#[test]
fn recursive_globs_follow_links_only_for_three_stars() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("real")).unwrap();
    fs::write(root.join("real/bin"), b"").unwrap();
    fs::set_permissions(root.join("real/bin"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("real", root.join("link")).unwrap();
    symlink("absent", root.join("dangling")).unwrap();
    symlink("..", root.join("real/back")).unwrap();
    let (s, out, err) = eval_at("print *(@); print **/bin(*); print ***/bin(*)", root);
    assert_eq!((s.last, err.as_str()), (0, ""));
    assert_eq!(out, "dangling link\nreal/bin\nlink/bin real/bin\n");
}

#[cfg(windows)]
#[test]
fn drive_globs_preserve_spelling_and_respect_hidden_attributes() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("Sub")).unwrap();
    fs::write(root.join("Sub/Tool.EXE"), b"").unwrap();
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .attributes(2)
        .open(root.join("Sub/secret.txt"))
        .unwrap();
    let source = format!(
        r#"print sub\*.exe(*) ; print 'Sub\'*(D:t); print '{}'/*.exe(:t); print Sub/*(:t); print {}\*.EXE(:t)"#,
        root.join("Sub").display(),
        root.join("Sub").display().to_string().replace(' ', "' '")
    );
    let (s, out, err) = eval_at(&source, root);
    assert_eq!((s.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "sub/Tool.EXE\nTool.EXE secret.txt\nTool.EXE\nTool.EXE\nTool.EXE\n"
    );
}

#[test]
fn capture_offsets_and_empty_matches_survive_parameter_replacement() {
    expect(
        r#"setopt extendedglob
        x=abcb; print ${x//(#b)(b)/$mbegin[1]} $match $mend
        x=ab; print ${x//z#/Q} ${x/z#/Q}
        [[ xxx = (#a1)?? ]] && [[ x != (#a1)?? ]] && [[ A != (#i)[a-z] ]]
        print $?
        case abc in (#b)(a)(b)c) print $match $mbegin $mend;; esac"#,
        0,
        "a2c4 b 4\nQaQb Qab\n0\na b 1 2 1 2\n",
    );
}

#[test]
fn posix_classes_can_be_combined_and_negated() {
    for (class, yes, no) in [
        ("alpha", "Z", "1"),
        ("alnum", "1", "*"),
        ("blank", " ", "x"),
        ("cntrl", "\t", "z"),
        ("digit", "3", "z"),
        ("graph", "!", " "),
        ("lower", "q", "Q"),
        ("print", " ", "\t"),
        ("punct", "?", "3"),
        ("space", "\t", "."),
        ("upper", "A", "a"),
        ("xdigit", "F", "g"),
    ] {
        let p = pattern::Pattern::compile(
            format!("[[:{class}:]_]").as_bytes(),
            false,
            Default::default(),
        )
        .unwrap();
        assert!(
            p.matches(yes.as_bytes()) && p.matches(b"_") && !p.matches(no.as_bytes()),
            "{class}"
        );
    }
}

/// Run `source` line by line, as a script file is read.
fn eval_script(source: &str, cwd: &std::path::Path) -> (Status, String, String) {
    let mut state = new_runtime("zsh", cwd.to_owned(), &[]);
    state.file_input = true;
    eval_in(source, state)
}

fn expect_script(code: &str, want: i32, text: &str) {
    let dir = tempdir().unwrap();
    let (status, stdout, stderr) = eval_script(code, dir.path());
    assert_eq!(
        (status.last, stdout.as_str(), stderr.as_str()),
        (want, text, ""),
        "{code}"
    );
}

pub(crate) fn expect(code: &str, want: i32, text: &str) {
    let (status, stdout, stderr) = eval(code);
    assert_eq!(
        (status.last, stdout.as_str(), stderr.as_str()),
        (want, text, ""),
        "{code}"
    );
}

#[test]
fn list_status_and_short_circuit() {
    expect(
        "false && echo $x || echo $?; ! false && true || false; exit 42; echo skipped",
        42,
        "1\n",
    );
    let (status, _, _) = eval("! false | (exit 31) | true");
    assert_eq!(
        status,
        Status {
            last: 1,
            pipeline: vec![1, 31, 0]
        }
    );
}
#[test]
fn groups_subshells_and_last_pipeline_stage_own_the_right_state() {
    expect(
        "(cd sub; print inside >f); { cd sub; <f; }; ( exit 7 ); echo $?; : | cd ..; <sub/f",
        0,
        "inside\n7\ninside\n",
    );
    expect("false | { f() { echo final; }; }; f", 0, "final\n");
}
#[test]
fn sh_emulation_runs_the_last_pipeline_stage_in_a_subshell() {
    // B07emulate "emulate sh uses subshell for last pipe entry".
    expect(
        "emulate sh -c 'abc=def; echo | abc=ghi; echo $abc'",
        0,
        "def\n",
    );
    expect(
        "emulate sh -c 'func() { echo | local def=abc; echo $def; }; func'",
        0,
        "\n",
    );
    expect(
        "emulate sh -c 'cd sub; cd ..; : | cd sub; : | g() { :; }; echo ok >p; whence g || echo none'; <p",
        0,
        "none\nok\n",
    );
    expect("emulate sh; v=1; echo | v=2; echo $v", 0, "1\n");
    // Sticky emulation and emulate -L in a function.
    expect(
        "emulate sh -c 'f() { v=1; echo | v=2; echo $v; }'; f; v=1; echo | v=3; echo $v",
        0,
        "1\n3\n",
    );
    expect(
        "f() { emulate -L sh; v=1; echo | v=2; echo $v; }; f; echo | v=4; echo $v",
        0,
        "1\n4\n",
    );
    // ksh and zsh keep the last stage in the current shell (EMULATE_SH only).
    expect("emulate ksh -c 'v=1; echo | v=2; echo $v'", 0, "2\n");
    expect("v=1; echo | v=2; echo $v", 0, "2\n");
    // A stage's exit status still reaches the pipeline.
    expect("emulate sh -c ': | exit 3'; echo $?", 0, "3\n");
}
#[test]
fn functions_and_nonlocal_control() {
    expect(
        "f() { return 17; echo lost; }; g() { if f; then false; else echo $?; fi; }; g; f; ! return; : ",
        17,
        "17\n",
    );
    expect("f() { (exit 8); exit; }; f; echo lost", 8, "");
    expect("() { while return 13; do :; done }; echo $?", 0, "13\n");
}
#[test]
fn loops_lists_and_cases() {
    expect(
        "for HOME in sub; do cd; print yes >f; done; cd ..; <sub/f",
        0,
        "yes\n",
    );
    expect(
        "for v in 'two words' a b; do echo x; done; for v in; do false; done; echo $?",
        0,
        "x\nx\nx\n0\n",
    );
    expect(
        "while false; do echo wrong; done; until true; do echo wrong; done; echo $?",
        0,
        "0\n",
    );
    expect(
        "f() { while true; do return 23; done }; f; echo $?; g() { until false; do return 24; done }; g; echo $?",
        0,
        "23\n24\n",
    );
    expect(
        "case b in a|b) print yes ;& c) print also ;| d) false ;; esac; case no in match) false ;; esac",
        0,
        "yes\nalso\n",
    );
}
#[test]
fn literal_words_and_unsupported_expansions() {
    expect(
        r#"false; print -rl -- a" b"'c' '' '$x' "\$x" \* "s:$?" \~"#,
        0,
        "a bc\n\n$x\n$x\n*\ns:1\n~\n",
    );
    expect(
        "setopt no_glob; print -rl -- * a[bc] {a,b} $((2))",
        0,
        "*\na[bc]\na\nb\n2\n",
    );
}

#[cfg(windows)]
#[test]
fn output_substitution_spools_are_scoped_to_the_writing_command() {
    let (status, out, err) = eval(
        r#"
        value=before
        () {
            saved=$1
            value=after
            print -r -- "$value" > "$1"
            print -r -- "$value" > >(read -r nested; print -r -- "$nested")
        } >(read -r line; print -r -- "$value $line")
        print -r -- "$value"
        print -r -- "before $value"
        [[ ! -e $saved ]]
    "#,
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    let lines = out.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[..2], lines[2..]);
}
#[test]
fn echo_and_print_modes() {
    expect(
        r#"print -rl -- $'a\'b' $'\x21' {a','b}; echo -eE 'a\tb'; echo '\0101\123'; print '\101\q'"#,
        0,
        "a'b\n!\n{a,b}\na\tb\nA\\123\nAq\n",
    );
    expect(
        r#"echo -n A; echo -e 'B\tC\cignored' no; print -rl 'a\b' '' c; echo -E '\n'; echo -- -x; echo - -n"#,
        0,
        "AB\tCa\\b\n\nc\n\\n\n-- -x\n-n\n",
    );
}
#[test]
fn descriptors_are_ordered_scoped_and_shared() {
    expect(
        "{ echo one; echo two >&2; } 2>err |& { <&0; }; <err",
        0,
        "one\ntwo\ntwo\n",
    );
    expect(
        "f() { print first; print second >&2; } >&3; f 3>f 2>&1; print third >>f; <f; print again >|f; <f",
        0,
        "second\nfirst\nthird\nagain\n",
    );
    expect(
        "{ print X >&5; print Y >&4; } 4<>f 5>&4; <f; : 4<&-; print out",
        0,
        "X\nY\nout\n",
    );
    expect("print one >a >b; <a <b", 0, "one\none\n");
    let (s, out, err) = eval("print no 4>&- >&4; print $?");
    assert_eq!((s.last, out.as_str()), (0, "1\n"));
    assert!(err.contains("4: Bad file descriptor"));
}
#[test]
fn heredocs_bind_by_index_and_definition_time() {
    expect(
        "f() { <<-'E'\n\t$x 'raw'\n\tE\n}; f; <<E\n\\$v\nE\n",
        0,
        "$x 'raw'\n$v\n",
    );
    expect("x=value; <<E\n$x\nE\n", 0, "value\n");
}
#[test]
fn large_pipeline_finishes_on_eof_or_early_close() {
    let line = "x".repeat(128 * 1024);
    let (s, out, err) = eval(&format!("echo '{line}' | {{ <&0; }} | {{ <&0; }}"));
    // The explicit dup also participates in zsh input multios; both copies
    // reference the same pipe and the second sees EOF.
    assert_eq!((s.last, out.len(), err.len()), (0, line.len() + 1, 0));
    let (s, _, _) = eval(&format!("{{ echo '{line}'; exit 19; }} | true"));
    assert_eq!(s.pipeline, vec![141, 0]);
}

#[test]
fn declarations_follow_dynamic_scope_and_preserve_types() {
    expect(
        "export outer=before; f(){ local -i outer=3+2; g; print $outer; }; g(){ (( outer *= 2 )); global=$outer; }; f; print $outer $global",
        0,
        "10\nbefore 10\n",
    );
    expect(
        "typeset -A h=(two blue one red); h[two]+=berry; print ${(ok)h} ${h[two]}; unset 'h[one]'; print ${#h}",
        0,
        "one two blueberry\n1\n",
    );
    expect(
        "a=(a '' c); a[-1]=d; a[1,2]=(x y); print ${a[(i)y]} ${a[(R)d]} ${a[-2,-1]}",
        0,
        "2 d y d\n",
    );
    let (s, out, e) = eval("readonly x=one; x=two; print lost");
    assert_eq!(s.last, 1);
    assert!(out.is_empty());
    assert!(e.contains("read-only variable: x"));
}
#[test]
fn parameters_keep_fields_through_quotes_slices_and_operators() {
    expect(
        r#"a=("two words" '' three); printf '<%s>\n' "${(@)a}"; print ${(j:,:)a}; print ${(s:,:)a[1]}; x=abcabc; print ${x#a*} ${x%*c} ${x/ab/Q} ${x:2:3}"#,
        0,
        "<two words>\n<>\n<three>\ntwo words,,three\ntwo words\nbcabc abcab Qcabc cab\n",
    );
    expect(
        "unset v62; print ${v62:=hi} ${v62:+yes} ${v62:-no}; f(){ print $#; }; x='hi there'; f $x; setopt SH_WORD_SPLIT; f $x; unsetopt shwordsplit; f $x",
        0,
        "hi yes hi\n1\n2\n1\n",
    );
    expect(
        "HOME=sub; print ~/foo {1..3} *; x='a b'; print -r -- ${(q)x}; indirect=x; print ${(UP)indirect}",
        0,
        "sub/foo 1 2 3 sub\na\\ b\nA B\n",
    );
}
#[test]
fn special_parameters_and_function_positions() {
    expect(
        r#"f(){ printf '[%s]' "$0" "$#" "$@"; print; shift; print "$*" "$1"; }; set -- one two; f 'x y' '' z; print "$@" "$#"; false | true; print "$?" "$pipestatus""#,
        0,
        "[f][3][x y][][z]\n z \none two 2\n0 1 0\n",
    );
    expect(
        "true foo; print $_; print $LINENO\nprint $LINENO; test $$ -gt 0 && test $RANDOM -lt 32768 && test $SECONDS -ge 0",
        0,
        "foo\n1\n2\n",
    );
}
#[test]
fn arithmetic_promotes_floats_and_short_circuits() {
    expect(
        "integer n=7; float f=3.5; print $((n/2)) $((n/f)); ((0 && ++n)); ((1 || 1/0)); let 'n=n**2'; print $n $((0 ? 1/0 : n-7))",
        0,
        "3 2.\n49 42\n",
    );
    expect(
        "a=(9); n=0; (( a[++n]++ )); print $n $a; x=1; print $((x++ + 4)); print $x",
        0,
        "1 10\n5\n2\n",
    );
    for bad in ["1/0", "2+", "3=4", "2#9"] {
        let (s, _, err) = eval(&format!("print $(({bad}))"));
        assert_eq!(s.last, 1);
        assert!(!err.is_empty());
    }
}
#[test]
fn eval_and_source_share_the_callers_parameters_and_functions() {
    expect(
        r#"print -r 'f(){ print "$x:$1"; }; x=new; return 9' >defs; x=old; source ./defs hello; print $?; eval 'x+=er'; f value; . ./defs; print $?"#,
        0,
        "9\nnewer:value\n9\n",
    );
    expect(
        "x=outer; print \"$(x=inner; print $x; print)\" $x; f(){ print $1; }; print \"$(f 'two words')\"",
        0,
        "inner outer\ntwo words\n",
    );
}
#[test]
fn test_shift_and_command_lookup() {
    expect(
        "set -- 'one two' ''; [ $# -eq 2 ] && test -z \"$2\"; print $?; shift; print $#; f(){ :; }; whence -w f print missing; print $?; type print",
        0,
        "0\n1\nf: function\nprint: builtin\nmissing: none\n1\nprint is a shell builtin\n",
    );
}

#[test]
fn zregexparse_plus_keeps_unvisited_sibling_completion_actions() {
    expect(
        r#"zmodload zsh/zutil
        zregexparse -c p1 p2 -- '(' /--/+ /on=/ '|' '/[]/' ':print option' ')' /end/
        print "$?:$p1:$p2""#,
        0,
        "option\n1:0:2\n",
    );
}

#[test]
fn reexpanding_an_array_keeps_its_elements_for_completion() {
    expect(
        r#"items=('one two' three); ref='$items'; expanded=(${(e)ref}); print -lr -- "$#expanded" "$expanded[@]""#,
        0,
        "2\none two\nthree\n",
    );
    expect(
        "setopt nonomatch; print -r -- ~zeta_test_unassigned_name",
        0,
        "~zeta_test_unassigned_name\n",
    );
}

#[test]
fn completion_expansions_preserve_literal_tildes_keys_and_quoted_array_fields() {
    expect(
        r#"setopt nonomatch extendedglob nullglob
        print -r -- ~zeta_test_unassigned_name
        typeset -A paths=(project 'two directories')
        print -r -- ${(k)paths[project]} ${(kv)paths[project]}
        names=('east wing' west)
        print -l -- "dir/${(@)^names}/end""#,
        0,
        "~zeta_test_unassigned_name\nproject two directories\ndir/east wing/end\ndir/west/end\n",
    );
}

#[test]
fn indirect_expansion_of_a_path_in_an_array_product() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("A(B)/C")).unwrap();
    let (status, out, err) = eval_at(
        r#"
        setopt localoptions nullglob rcexpandparam extendedglob
        unsetopt globassign
        cd 'A(B)/C'
        parent=$(cd .. && print -r -- $PWD)
        tmp1=$parent
        prepaths=( ${(P)^tmp1%/}/ )
        print -r -- count:$#prepaths
        (( ! $#prepaths )) && prepaths=( ${tmp1%/}/ )
        print -r -- "kept:${prepaths[1]}"
        [[ -d "${prepaths[1]}C" ]] && print child
        "#,
        dir.path(),
    );
    // As in zsh 5.9.3 the rest of the word stays, with a drive in front too.
    assert_eq!((status.last, err.as_str()), (1, ""), "{out}");
    assert_eq!(out, "count:1\nkept:/\n");
}

#[test]
fn interactive_eval_contains_a_bad_glob_qualifier() {
    let dir = tempdir().unwrap();
    let mut shell = new_runtime("zsh", dir.path().into(), &[]);
    shell.options.insert_id(opt!("interactive"));
    let (status, out, err) = eval_in(
        r#"f() {
            eval 'local _a_1;_a_1=(( a b:descb "c\:c:descc" ))'
            print -r -- status:$?
            print -r -- after
        }
        f
        print -r -- done"#,
        shell,
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "status:1\nafter\ndone\n");
    assert!(err.contains("unknown file attribute"), "{err}");

    let mut shell = new_runtime("zsh", dir.path().into(), &[]);
    shell.options.insert_id(opt!("interactive"));
    let (status, out, err) = eval_in("_a=(( a ))\nprint -r -- continued\n", shell);
    assert!(out.is_empty(), "{status:?} {out} {err}");
    assert!(err.contains("unknown file attribute"), "{err}");
}

#[test]
fn eval_expansion_failure_returns_to_caller_but_exit_propagates() {
    let (status, out, err) = eval(
        "f() { local marker=before; eval 'items=( (( bad )) ); marker=after'; print $?:$marker }; f",
    );
    assert_eq!(status.last, 0);
    assert_eq!(out, "1:before\n");
    assert!(!err.is_empty());
    expect("eval 'exit 7'; print unreachable", 7, "");
}

#[test]
fn shift_arrays_and_unset_a_function_in_the_calling_shell() {
    expect(
        "set -- one two three; a=(a b c); b=(A B C); shift a b; shift -p 1 a; shift -p; print $a $b; print $@; f(){ :; }; unset -f f; whence -w f",
        1,
        "b B C\none two\nf: none\n",
    );
}

#[test]
fn cdpath_updates_oldpwd_and_reports_the_selected_directory() {
    expect(
        "cd sub; origin=$PWD; CDPATH=..; cd sub >message; test -s message && test $PWD = $origin && test -x .; cd ..; cd - >message; test $PWD = $origin",
        0,
        "",
    );
}

#[test]
fn local_command_path_controls_discovery_and_restores_the_outer_path() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("fixture.exe");
    fs::write(&file, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (status, out, err) = eval_at(
        r#"
        export PATH=elsewhere PATHEXT=.EXE
        zmodload zsh/parameter
        scan() {
            local -a path=(.)
            [[ $PATH = . && -z ${commands[fixture.exe]} ]] &&
                command -v fixture.exe >/dev/null &&
                unsetopt hashlistall && [[ -n ${commands[fixture.exe]} ]]
        }
        scan && [[ $PATH = elsewhere && $path[1] = elsewhere && -z ${commands[fixture.exe]} ]] &&
            ! command -v fixture.exe >/dev/null
    "#,
        dir.path(),
    );
    assert_eq!(status.last, 0, "{out}{err}");
}

#[test]
fn module_file_descriptors_share_offsets_and_persist_until_closed() {
    expect(
        "zmodload zsh/system; sysopen -w -o create -u fd data; syswrite -o $fd abc; sysopen -r -u 7 data; sysread -s 2 -i 7 first; sysread -i 7 last; exec 7<&-; print $first:$last",
        0,
        "ab:c\n",
    );
}
#[test]
fn pattern_delimiters_and_quoted_values_survive_nested_expansions() {
    expect(
        r#"x='a/b*c'; print -r -- ${x/\//-} ${x/'*'/!} ${x/$(print -r -- '/')/Q}; case '*' in '*') print matched;; esac; print {a,{b,c}}"#,
        0,
        "a-b*c a/b!c aQb*c\nmatched\na b c\n",
    );
    expect(r#"x="\$'a\\tb'"; print -r -- ${(Q)x}"#, 0, "a\tb\n");
}

#[test]
fn seeded_random_matches_zsh_on_linux() {
    expect(
        "for s in 0 1 -1 417 2147483648 999999; do RANDOM=$s; print $s $RANDOM $RANDOM $RANDOM; done; RANDOM=42; repeat 100 x=$RANDOM; print $x",
        0,
        "0 17767 9158 6249\n1 17767 9158 6249\n-1 23355 14028 10760\n417 25154 15971 18747\n2147483648 3421 23264 10016\n999999 27127 24238 18208\n24500\n",
    );
    // A local restores its saved draw as a seed. A subshell keeps its own stream.
    expect(
        "RANDOM=42; f() { local RANDOM=7; }; f; print $RANDOM $RANDOM; RANDOM=42; (RANDOM=7); print $RANDOM $RANDOM",
        0,
        "10362 8340\n15942 17508\n",
    );
}

#[test]
fn numeric_declarations_preserve_base_precision_and_scoped_special_state() {
    expect(
        "typeset -i 16 hex=42; typeset -F 2 fixed=2.5; print $hex $fixed; (( hex = -hex )); print $hex $((hex+2)); SECONDS=9000; RANDOM=5; f(){ local SECONDS=0 RANDOM=31; : $RANDOM; }; f; print $(( SECONDS >= 9000 )) $RANDOM",
        0,
        "16#2A 2.50\n-16#2A -40\n1 29551\n",
    );
}

#[test]
fn worker_definitions_retain_nondefault_parser_options_without_eager_compilation() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.evaluate(b"setopt rcquotes", "test", &fds).unwrap();
    sh.evaluate(b"f() { [[ 'a''b' = \"a'b\" ]]; }", "test", &fds)
        .unwrap();
    let mut defs = Vec::new();
    sh.worker_source(&mut defs).unwrap();
    let mut child = sh.subshell(false);
    child.functions.remove(b"f");
    jobs::restore_worker_functions(&mut child, &defs).unwrap();
    let functions::FunctionKind::Defined(d) = &child.functions[b"f".as_slice()].kind else {
        unreachable!()
    };
    assert!(d.parse_options.rc_quotes);
    assert!(matches!(&d.tree, functions::FunctionCode::Inherited(slot) if slot.get().is_none()));
    assert_eq!(child.evaluate(b"f", "test", &fds).unwrap(), 0);
}

#[test]
fn multiline_eval_keeps_command_and_nested_function_line_numbers() {
    let mut source = "# padding\n".repeat(120);
    source.push_str("print $LINENO\nf() {\n  print $LINENO\n}\nf\nprint $LINENO");
    expect(&source, 0, "121\n1\n126\n");
}

#[test]
fn subshell_shares_widget_bindings_and_detaches_on_redefinition() {
    let mut session =
        Interactive::with_io(std::env::current_dir().unwrap(), Descriptors::new(), false).unwrap();
    let parent = &mut session.shell;
    parent
        .widgets
        .insert("example".into(), b"original".to_vec());
    let mut child = parent.subshell(false);
    assert!(std::ptr::eq(
        &parent.widgets["example"],
        &child.widgets["example"]
    ));
    child.widgets.insert("example".into(), b"child".to_vec());
    assert_eq!(parent.widgets["example"], b"original");
}

#[test]
fn chained_powers_associate_to_the_right() {
    expect(
        "print $(( 2 ** 3 ** 2 )) $(( 2 ** 2 ** 3 ))",
        0,
        "512 256\n",
    );
}

#[test]
fn printf_zero_padding_follows_the_radix_prefix_and_space_flag() {
    expect(
        "printf '%#08x|%#08X|% 05d|%+05d|%05d|%#06o\\n' 31 31 5 5 -5 8",
        0,
        "0x00001f|0X00001F| 0005|+0005|-0005|000010\n",
    );
}

#[test]
fn letter_after_the_colon_is_a_history_modifier() {
    expect(
        "x=ABc; f=/a/B.TXT; print ${x:l} ${x:u} ${f:t:l} ${f:h:u}; l=2; print ${x:l}; print -r ${${:-a b}:q} ${${:-'a b'}:Q}",
        0,
        "abc ABC b.txt /A\nabc\na\\ b a b\n",
    );
    let (status, out, err) = eval("x=abc; print ${x:w}");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert!(err.contains("unrecognized modifier"), "{err}");
}

#[test]
fn path_modifiers_follow_zsh_for_dotfiles_and_dot_components() {
    expect(
        "x=.bashrc; print -r \"<${x:e}><${x:r}>\"; x=..; print ${x:t}; x=foo/.; print ${x:h}; x=a.b/c; print \"<${x:e}>\"",
        0,
        "<bashrc><>\n..\nfoo\n<>\n",
    );
    expect(
        "cd /; x=a/../b/./c; [[ ${x:a} == ${PWD%/}/b/c ]] && print ok",
        0,
        "ok\n",
    );
}

#[test]
fn case_flags_keep_invalid_bytes() {
    expect(
        "f=$'caf\\xe9.TXT'; [[ ${(L)f} == $'caf\\xe9.txt' && ${(U)f} == $'CAF\\xe9.TXT' && ${f:l} == $'caf\\xe9.txt' ]] && print ok",
        0,
        "ok\n",
    );
}

#[test]
fn strftime_applies_a_fixed_offset_tz() {
    expect(
        "zmodload zsh/datetime; TZ=JST-9 strftime '%H:%M %z %Z' 0; TZ=UTC-0 strftime '%H %z' 0; TZ='<+0530>-5:30' strftime '%H:%M %z' 0; TZ=Etc/UTC strftime '%H %Z' 3600",
        0,
        "09:00 +0900 JST\n00 +0000\n05:30 +0530\n01 UTC\n",
    );
}

#[test]
fn scalar_search_subscripts_do_not_copy_every_suffix() {
    let start = std::time::Instant::now();
    expect(
        "s=; s=${(l:200000::a:)s}; print ${s[(i)b]} ${s[(I)b]} ${s[(i)a]}",
        0,
        "200001 0 1\n",
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn reverse_order_and_owner_qualifiers_are_accepted() {
    let dir = tempdir().unwrap();
    for name in ["a", "b", "c"] {
        std::fs::write(dir.path().join(name), b"").unwrap();
    }
    let cd = dir.path().display().to_string().replace('\\', "/");
    expect(
        &format!("cd '{cd}'; print *(On); print *(U); x=(*(N^U)); print \"<$x>\""),
        0,
        "c b a\na b c\n<>\n",
    );
}

#[test]
fn mapfile_without_module_is_an_ordinary_array() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("1"), b"disk").unwrap();
    let (status, out, err) = eval_at(
        r#"mapfile[1]=memory
        print -r -- "${mapfile[1]}"
        unset 'mapfile[1]'
        zmodload -e zsh/mapfile || print unloaded"#,
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out, "memory\nunloaded\n");
    assert_eq!(fs::read(dir.path().join("1")).unwrap(), b"disk");
}

#[test]
fn mapfile_preserves_binary_and_crlf_and_expands_missing_as_empty() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("input"), b"\xff\0\r\n").unwrap();
    let (status, out, err) = eval_at(
        r#"zmodload zsh/mapfile
        print -r -- "<${mapfile[missing]}>"
        mapfile[copy]="${mapfile[input]}"
        mapfile[copy]+="${mapfile[input]}"
        unset 'mapfile[input]'"#,
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out, "<>\n");
    assert_eq!(
        fs::read(dir.path().join("copy")).unwrap(),
        b"\xff\0\r\n\xff\0\r\n"
    );
    assert!(!dir.path().join("input").exists());
    assert!(!dir.path().join("missing").exists());
}

#[test]
#[cfg(windows)]
fn mapfile_keys_do_not_open_files_for_reading() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = tempdir().unwrap();
    let path = dir.path().join("locked");
    fs::write(&path, b"content").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let (status, out, err) = eval_at(
        r#"zmodload zsh/mapfile
        print -r -- ${(k)mapfile}
        print -r -- ${(ok)mapfile[@]}
        ref=mapfile
        print -r -- ${(Pk)ref}
        print -r -- "<${mapfile[locked]}>""#,
        dir.path(),
    );
    drop(lock);
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out, "locked\nlocked\nlocked\n<>\n");
}

#[test]
fn mapfile_keys_include_files_beyond_the_value_read_limit() {
    let dir = tempdir().unwrap();
    fs::File::create(dir.path().join("large"))
        .unwrap()
        .set_len(zeta_lex::MAX_SOURCE_BYTES + 1)
        .unwrap();
    let (status, out, err) = eval_at(
        r#"zmodload zsh/mapfile
        print -r -- ${(ok)mapfile}
        print -r -- ${(k)mapfile[large]}
        mapfile[new]=value
        print -r -- ${(ok)mapfile}
        print -r -- ${(kv)mapfile[new]}
        print -r -- ${(v)mapfile}"#,
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out, "large\nlarge\nlarge new\nvalue\nvalue\n");
}

#[test]
fn mapfile_reads_writes_appends_lists_and_unsets_tempdir_files() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("seed.txt"), b"line1\nline2\n").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/nested.txt"), b"deep").unwrap();
    let (status, out, err) = eval_at(
        r#"zmodload zsh/mapfile
        zmodload -e zsh/mapfile && zmodload -Fe zsh/mapfile +p:mapfile && print loaded
        print "${+mapfile[seed.txt]} ${+mapfile[missing.txt]} ${+mapfile[sub]}"
        printf '<%s>|<%s>\n' "$mapfile[seed.txt]" "$mapfile[sub/nested.txt]"
        mapfile[created.txt]='hello'
        mapfile[created.txt]+=' world'
        print -r -- "$mapfile[created.txt]"
        mapfile[created.txt]='replaced'
        mapfile=([a.txt]=alpha [b.txt]=beta)
        print -r -- ${(ok)mapfile}
        unset 'mapfile[created.txt]' 'mapfile[missing.txt]'
        print -r -- "${+mapfile[created.txt]}" "${(ok)mapfile}"
        unset mapfile
        zmodload -u zsh/mapfile
        zmodload -e zsh/mapfile || print unloaded"#,
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        concat!(
            "loaded\n",
            "1 0 0\n",
            "<line1\nline2\n>|<deep>\n",
            "hello world\n",
            "a.txt b.txt created.txt seed.txt\n",
            "0 a.txt b.txt seed.txt\n",
            "unloaded\n",
        )
    );
    assert!(!dir.path().join("created.txt").exists());
    assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"alpha");
    assert_eq!(fs::read(dir.path().join("b.txt")).unwrap(), b"beta");
    let seed = fs::read(dir.path().join("seed.txt")).unwrap();
    assert_eq!(seed, b"line1\nline2\n");

    let (status, _, err) = eval_at("zmodload zsh/mapfile; mapfile[*]=nope", dir.path());
    assert_eq!(status.last, 1);
    assert!(err.contains("slice of associative array"), "{err}");

    let (status, _, err) = eval_at("zmodload zsh/mapfile; mapfile[no_dir/x]=nope", dir.path());
    assert_eq!(status.last, 1);
    assert!(!err.is_empty());
}

#[test]
fn highlight_palette_tracks_terminal_and_truecolor() {
    expect(
        r#"unset COLORTERM
        zmodload zsh/nearcolor
        zmodload zsh/hlgroup
        .zle.hlgroups[shade]='fg=#008bcc,bg=#2e2e2e'
        TERM=xterm-88color
        print -r -- "${.zle.sgr[shade]}"
        TERM=xterm-256color
        print -r -- "${.zle.sgr[shade]}"
        COLORTERM=24bit
        print -r -- ${(%):-'%H{shade}x%H'}"#,
        0,
        concat!(
            "38;5;22;48;5;80\n",
            "38;5;32;48;5;236\n",
            "\x1b[38;2;0;139;204;48;2;46;46;46mx\x1b[0m\n",
        ),
    );
}

#[test]
fn highlight_unknown_groups_leave_other_attributes_intact() {
    expect(
        r#"zmodload zsh/hlgroup
        .zle.hlgroups[accent]='fg=cyan'
        .zle.hlgroups[optional]='missing'
        .zle.hlgroups[label]='bold,missing,accent,underline'
        print -r -- ${(%):-'%B%H{missing}%Bx%b'}
        print -r -- "${.zle.sgr[accent,optional]}|${+.zle.sgr[optional]}"
        print -r -- "${.zle.sgr[missing,accent]}|${+.zle.sgr[missing]}"
        print -r -- ${(%):-'%H{missing}a%H{label}b%H'}"#,
        0,
        "\x1b[1m\x1b[1mx\x1b[0m\n36|0\n36|0\na\x1b[1;36;4mb\x1b[0m\n",
    );
}

/// A terminfo database whose entries give a colour count and nothing else.
fn terminfo_database(terminals: &[(&str, u16)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, colors) in terminals {
        let mut names = name.as_bytes().to_vec();
        names.push(0);
        let mut entry = Vec::new();
        for v in [0x11a, names.len() as u16, 0, 14, 0, 0] {
            entry.extend(v.to_le_bytes());
        }
        entry.extend(names);
        if entry.len() % 2 == 1 {
            entry.push(0);
        }
        for i in 0..14 {
            entry.extend(if i == 13 { *colors } else { 0xffff }.to_le_bytes());
        }
        let sub = dir.path().join(&name[..1]);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(name), entry).unwrap();
    }
    dir
}

#[test]
fn nearcolor_maps_hex_colors_to_nearest_palette_entry_without_truecolor() {
    let dir = terminfo_database(&[
        ("xterm-256color", 256),
        ("xterm-88color", 88),
        ("xterm-direct", 32767),
    ]);
    let root = dir.path().to_string_lossy().replace('\\', "/");
    let script = r#"unset COLORTERM
        TERM=xterm-256color
        typeset -a .term.extensions=(truecolor)
        print -r -- ${(%):-'%F{#ff0000}r%f %K{#01ab03}g%k'}
        zmodload zsh/nearcolor
        print -r -- ${(%):-'%F{#ff0000}r%f %K{#01ab03}g%k'}
        print -r -- ${(%):-'%F{#808080}m%F{#000000}k%F{#ffffff}w%f'}
        TERM=xterm-88color
        print -r -- ${(%):-'%F{#ff0000}r%F{#ffffff}w%f'}
        TERM=xterm-256color
        COLORTERM=truecolor
        print -r -- ${(%):-'%F{#ff0000}r%f'}
        unset COLORTERM
        TERM=xterm-direct
        print -r -- ${(%):-'%F{#ff0000}r%f'}
        TERM=xterm-256color
        zmodload -u zsh/nearcolor
        print -r -- ${(%):-'%F{#ff0000}r%f'}"#;
    expect(
        &format!("export TERMINFO='{root}'; {script}"),
        0,
        concat!(
            "\x1b[38;2;255;0;0mr\x1b[39m \x1b[48;2;1;171;3mg\x1b[49m\n",
            "\x1b[38;5;196mr\x1b[39m \x1b[48;5;34mg\x1b[49m\n",
            "\x1b[38;5;244mm\x1b[38;5;16mk\x1b[38;5;231mw\x1b[39m\n",
            "\x1b[38;5;64mr\x1b[38;5;79mw\x1b[39m\n",
            "\x1b[38;2;255;0;0mr\x1b[39m\n",
            "\x1b[38;2;255;0;0mr\x1b[39m\n",
            "\x1b[38;2;255;0;0mr\x1b[39m\n",
        ),
    );
}

#[test]
fn hlgroup_exposes_hlgroups_sgr_esc_and_prompt_expansion() {
    expect(
        r#"unset COLORTERM
        TERM=xterm-256color
        zmodload zsh/hlgroup
        zmodload -e zsh/hlgroup && zmodload -Fe zsh/hlgroup +p:.zle.esc +p:.zle.sgr && print ok
        .zle.hlgroups[err]='fg=red,bold'
        .zle.hlgroups[accent]='fg=#ff0000,underline'
        .zle.hlgroups[loud]='err,italic'
        .zle.hlgroups[loop]='loop'
        print -r -- "${.zle.hlgroups[err]}|${.zle.sgr[err]}|${.zle.esc[err]}"
        print -r -- "${.zle.sgr[loud]}|${.zle.esc[loud]}"
        print -r -- "${.zle.sgr[fg=green,bold]}|${.zle.esc[none]}"
        print -r -- "${+.zle.sgr[unknown_group]} ${+.zle.esc[unknown_group]} ${+.zle.sgr[loop]}"
        print -r -- ${(%):-'%H{err}fail%H'}
        zmodload zsh/nearcolor
        print -r -- "${.zle.sgr[accent]}|${.zle.esc[accent]}" ${(%):-'%H{accent}hi%H'}
        unset '.zle.hlgroups[loud]' '.zle.hlgroups[loop]'
        print -r -- "${+.zle.hlgroups[loud]}|${(ok).zle.hlgroups}|${(ok).zle.sgr}|${(ok).zle.esc}"
        zmodload -u zsh/hlgroup
        zmodload -e zsh/hlgroup || print unloaded"#,
        0,
        concat!(
            "ok\n",
            "fg=red,bold|31;1|\x1b[31;1m\n",
            "31;1;3|\x1b[31;1;3m\n",
            "32;1|\x1b[0m\n",
            "0 0 0\n",
            "\x1b[31;1mfail\x1b[0m\n",
            "38;5;196;4|\x1b[38;5;196;4m \x1b[38;5;196;4mhi\x1b[0m\n",
            "0|accent err|accent err|accent err\n",
            "unloaded\n",
        ),
    );
    for script in [
        "zmodload zsh/hlgroup; .zle.sgr[x]=1",
        "zmodload zsh/hlgroup; .zle.esc[x]=1",
        "zmodload zsh/hlgroup; unset '.zle.sgr[x]'",
    ] {
        let (status, _, err) = eval(script);
        assert_eq!(status.last, 1, "{script}");
        assert!(err.contains("read-only variable"), "{script}: {err}");
    }
}

#[cfg(windows)]
#[test]
fn windows_resource_limits() {
    let (status, out, err) = eval(
        "limit cputime 2m; limit addressspace 2m; ulimit -u 7; (ulimit -t 1; ulimit -t); limit cputime; limit addressspace; ulimit -u; unlimit; ulimit -t",
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "1\ncputime         0:02:00\naddressspace    2MB\n7\nunlimited\n"
    );
    for cmd in ["ulimit -n", "limit filesize 1", "unlimit descriptors"] {
        let (status, out, err) = eval(cmd);
        assert_eq!(status.last, 1, "{cmd} {err}");
        assert!(
            out.is_empty() && err.contains("not supported on this platform"),
            "{cmd} {err}"
        );
    }
    for cmd in ["cap", "getcap x", "setcap = x"] {
        let (status, out, err) = eval(&format!("zmodload zsh/cap; {cmd}"));
        let name = cmd.split(' ').next().unwrap();
        let want = format!("zsh:{name}:1: not available on this system\n");
        assert_eq!((status.last, out.as_str(), err), (1, "", want), "{cmd}");
    }
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn symbolic_umask() {
    expect(
        "umask 0; umask u=rwx,g=rx,o=; umask -S; umask; umask g+w; umask",
        0,
        "u=rwx,g=rx,o=\n027\n007\n",
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_capability_commands() {
    let (status, out, err) = eval("zmodload zsh/cap; cap");
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert!(out.contains('='));
    let dir = tempfile::tempdir().unwrap();
    let (status, _, err) = eval_at("zmodload zsh/cap; getcap missing another", dir.path());
    assert_eq!(status.last, 1);
    assert_eq!(
        err,
        "zsh:getcap:1: missing: No such file or directory\n\
         zsh:getcap:1: another: No such file or directory\n"
    );
    assert_eq!(eval("zmodload zsh/cap; setcap invalid missing").0.last, 1);
}

#[cfg(target_os = "linux")]
#[test]
fn cap_drop_is_local_to_the_calling_thread() {
    // Never drop capabilities on the test harness thread.
    let before = platform::cap::get().unwrap();
    std::thread::spawn(|| {
        expect("zmodload zsh/cap; cap '=' && cap", 0, "=\n");
    })
    .join()
    .unwrap();
    assert_eq!(platform::cap::get().unwrap(), before);
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    text.split_once(start)
        .and_then(|(_, rest)| rest.split_once(end))
        .map(|(body, _)| body.trim())
        .unwrap_or("")
}

fn names(section: &str) -> std::collections::BTreeSet<&str> {
    section.lines().filter(|line| !line.is_empty()).collect()
}

#[test]
fn cd_alone_needs_a_home_only_if_the_shell_started_without_one() {
    let dir = tempdir().unwrap();
    for (homeless, want) in [(true, "1\n"), (false, "0\n")] {
        let mut state = new_runtime("zsh", dir.path().into(), &[]);
        state.started_homeless = homeless;
        let (_, out, err) = eval_in("unset HOME; cd; print $?", state);
        assert_eq!(out, want);
        assert_eq!(err.contains("zsh:cd:1: HOME not set"), homeless, "{err}");
    }
}

#[test]
fn attr_round_trip_uses_the_names_as_given_on_tempdir_files() {
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        r#"zmodload zsh/attr
        zmodload -e zsh/attr && zmodload -Fe zsh/attr +b:zgetattr +b:zsetattr +b:zdelattr +b:zlistattr && print loaded
        print -r -- payload > seed
        zsetattr seed user.zeta hello
        print -n get:
        zgetattr seed user.zeta
        zgetattr seed user.zeta got
        print -r -- "param:<$got>"
        zsetattr seed user.zeta $'a\nb'
        print -n multi:
        zgetattr seed user.zeta
        zsetattr seed user.zeta qualified
        print -n qualified:
        zgetattr seed user.zeta
        zsetattr -h seed user.mark hval
        print -n h:
        zgetattr -h seed user.mark
        print LIST
        zlistattr seed
        print ENDLIST
        zlistattr seed listed
        print PARAM
        print -l -- $listed
        print ENDPARAM
        zdelattr -h seed user.mark
        print AFTER
        zlistattr seed
        print ENDAFTER
        zdelattr seed user.zeta
        zgetattr seed user.zeta || print missing-zeta
        zgetattr seed user.mark || print missing-mark"#,
        dir.path(),
    );
    assert_eq!(status.last, 0, "{out}\n{err}");
    assert!(out.contains("loaded\n"), "{out}");
    assert!(out.contains("get:hello\n"), "{out}");
    assert!(out.contains("param:<hello>\n"), "{out}");
    assert!(out.contains("multi:a\nb\n"), "{out}");
    assert!(out.contains("qualified:qualified\n"), "{out}");
    assert!(out.contains("h:hval\n"), "{out}");
    assert!(out.contains("missing-zeta\n"), "{out}");
    assert!(out.contains("missing-mark\n"), "{out}");
    let listed = names(between(&out, "LIST\n", "\nENDLIST"));
    let stored = names(between(&out, "PARAM\n", "\nENDPARAM"));
    assert!(listed.contains("user.zeta"), "{out}");
    assert!(listed.contains("user.mark"), "{out}");
    assert_eq!(listed, stored, "{out}");
    let after = names(between(&out, "AFTER\n", "\nENDAFTER"));
    assert!(after.contains("user.zeta"), "{out}");
    assert!(!after.contains("user.mark"), "{out}");
    assert!(err.contains("No data available"), "{err}");
    assert_eq!(fs::read(dir.path().join("seed")).unwrap(), b"payload\n");
    let mut entries: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, ["seed"]);

    #[cfg(windows)]
    {
        use std::os::windows::fs::symlink_file;
        // Creating a symlink needs the privilege or Developer Mode. A missing
        // privilege is a host limit; any other failure is a test bug.
        match symlink_file("seed", dir.path().join("link")) {
            Ok(()) => {
                let (status, out, err) = eval_at(
                    r#"zmodload zsh/attr
                    zsetattr link user.zeta on-target
                    zsetattr -h link user.zeta on-link
                    print -n follow:
                    zgetattr link user.zeta
                    print -n link:
                    zgetattr -h link user.zeta
                    print -n target:
                    zgetattr seed user.zeta"#,
                    dir.path(),
                );
                assert_eq!(status.last, 0, "{out}\n{err}");
                assert!(out.contains("follow:on-target\n"), "{out}\n{err}");
                assert!(out.contains("link:on-link\n"), "{out}\n{err}");
                assert!(out.contains("target:on-target\n"), "{out}\n{err}");
            }
            Err(err) => {
                assert_eq!(
                    err.raw_os_error(),
                    Some(1314),
                    "symlink creation failed: {err}"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn attr_h_reads_the_symlink_and_follow_reads_the_target() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("target"), b"t\n").unwrap();
    std::os::unix::fs::symlink("target", dir.path().join("link")).unwrap();
    // Linux refuses user.* extended attributes on a symlink. -h uses the
    // l*xattr calls, prints the system error, and does not change the target.
    // Hosts that allow the attribute still store it on the link itself.
    if cfg!(target_os = "linux") {
        let (status, out, err) = eval_at(
            r#"zmodload zsh/attr
            zsetattr link user.zeta on-target
            zsetattr -h link user.zeta on-link
            print -r -- "hset:$?"
            zdelattr -h link user.zeta
            print -r -- "hdel:$?"
            print -n follow:
            zgetattr link user.zeta
            print -n link:
            zgetattr -h link user.zeta
            print -r -- "hget:$?"
            print -n target:
            zgetattr target user.zeta"#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{out}\n{err}");
        assert_eq!(
            out, "hset:1\nhdel:1\nfollow:on-target\nlink:hget:1\ntarget:on-target\n",
            "{out}\n{err}"
        );
        assert!(
            err.contains("zsetattr:") && err.contains("link: Operation not permitted"),
            "{err}"
        );
        assert!(
            err.contains("zdelattr:") && err.contains("link: Operation not permitted"),
            "{err}"
        );
        assert!(
            err.contains("zgetattr:") && err.contains("link: No data available"),
            "{err}"
        );
        assert!(!out.contains("on-link"), "{out}");
        assert_eq!(fs::read(dir.path().join("target")).unwrap(), b"t\n");
    } else {
        let (status, out, err) = eval_at(
            r#"zmodload zsh/attr
            zsetattr link user.zeta on-target
            zsetattr -h link user.zeta on-link
            print -n follow:
            zgetattr link user.zeta
            print -n link:
            zgetattr -h link user.zeta
            print -n target:
            zgetattr target user.zeta"#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{out}\n{err}");
        assert!(out.contains("follow:on-target\n"), "{out}\n{err}");
        assert!(out.contains("link:on-link\n"), "{out}\n{err}");
        assert!(out.contains("target:on-target\n"), "{out}\n{err}");
    }
}

#[test]
fn attr_rejects_bad_arguments_without_changing_the_file() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("seed"), b"payload\n").unwrap();
    for (script, needle) in [
        ("zgetattr", "zgetattr:1: not enough arguments"),
        ("zsetattr seed only", "zsetattr:1: not enough arguments"),
        (
            "zgetattr seed user.zeta got extra",
            "zgetattr:1: too many arguments",
        ),
        ("zdelattr", "zdelattr:1: not enough arguments"),
        (
            "zlistattr seed extra extra",
            "zlistattr:1: too many arguments",
        ),
        ("zsetattr -q seed zeta nope", "bad option"),
        ("zgetattr missing-file user.zeta", "No such file"),
        ("zgetattr seed ''", "invalid attribute name"),
    ] {
        let (status, out, err) = eval_at(&format!("zmodload zsh/attr; {script}"), dir.path());
        assert_ne!(status.last, 0, "{script}: {out} {err}");
        assert!(out.is_empty(), "{script}: {out}");
        assert!(err.contains(needle), "{script}: {err}");
    }
    assert_eq!(fs::read(dir.path().join("seed")).unwrap(), b"payload\n");
    let (status, _, err) = eval_at("zmodload zsh/attr; zgetattr seed user.zeta", dir.path());
    assert_ne!(status.last, 0);
    assert!(err.contains("No data available"), "{err}");
}

#[test]
fn clone_reports_argument_errors_without_starting_a_process() {
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        r#"zmodload zsh/clone
        zmodload -e zsh/clone && zmodload -Fe zsh/clone +b:clone && print loaded
        clone
        print -r -- "status:$?"
        clone one two
        print -r -- "two:$?"
        "#,
        dir.path(),
    );
    assert_eq!(status.last, 0, "{out}\n{err}");
    assert_eq!(out, "loaded\nstatus:1\ntwo:1\n");
    assert_eq!(
        err,
        "zsh:clone:3: not enough arguments\nzsh:clone:5: too many arguments\n"
    );

    let (status, out, err) = eval_at(
        "zmodload zsh/clone; clone /no/such/zeta-clone-tty",
        dir.path(),
    );
    assert_ne!(status.last, 0, "{out} {err}");
    assert!(out.is_empty(), "{out}");
    if cfg!(target_os = "linux") {
        assert_eq!(
            err,
            "zsh:clone:1: /no/such/zeta-clone-tty: no such file or directory\n"
        );
    } else {
        assert!(err.contains("not supported"), "{err}");
    }
}

#[test]
fn typeset_plus_m_lists_declared_unset_but_not_unset_parameters() {
    expect(
        r#"zmodload zsh/param/private
        setopt typesettounset
        typeset scalar_test=toplevel g
        typeset +m g
        typeset -m g
        () {
            print $scalar_test
            private scalar_test
            typeset +m scalar_test
            inner() { print in:$+scalar_test:$scalar_test; }
            inner
            unset scalar_test
            print $+scalar_test
            typeset +m scalar_test
            local -a a; typeset +m a
            local z=1; unset z; typeset +m z
        }
        print $scalar_test"#,
        0,
        "g\ntoplevel\nlocal hide scalar_test\nin:1:toplevel\n0\narray local a\ntoplevel\n",
    );
}

#[test]
fn local_dash_p_declares_private_once_the_module_is_loaded() {
    // V10private "nested scope with different type, correctly restored".
    expect(
        r#"zmodload zsh/param/private
        typeset -a array_test=(top level)
        () {
            local -Pa array_test=(in function)
            () {
                private array_test
                typeset +m array_test
            }
            print $array_test
        }
        print $array_test"#,
        0,
        "local hide array_test\nin function\ntop level\n",
    );
    expect("f() { local -P x=1; }; f 2>/dev/null; print $?", 0, "1\n");
}

#[test]
fn private_hides_function_local_parameters_from_called_functions() {
    expect(
        r#"zmodload -e zsh/param/private || print absent
        zmodload zsh/param/private
        zmodload -e zsh/param/private && zmodload -Fe zsh/param/private +b:private && print loaded
        whence -w private

        x=outer
        callee() {
            print "callee:$x:${+only_priv}:${(t)x}"
            x=from_callee
            local only_priv=local_from_callee
            print "shadow:$only_priv"
        }
        caller() {
            private x=inner only_priv=secret
            print "before:$x:$only_priv:${(t)x}"
            callee
            print "after:$x:$only_priv"
            eval 'print "eval:$x"'
            print "sub:$(print $x)"
            print "nofork:${| REPLY=$x }"
            () { print "anon:$x:${+only_priv}"; }
        }
        caller
        print "top:$x:$only_priv"

        rec() {
            local n=$1
            print "enter:$n:${+rp}"
            private rp="level_$n"
            (( n > 1 )) && rec $(( n - 1 ))
            print "leave:$n:$rp"
        }
        rec 3
        print "rec_top:${+rp}"

        u=outer_u
        unset_holder() {
            private u=inner_u
            unset u
            print "unset_in:${+u}"
            () { print "unset_callee:$u"; }
            print "unset_after:${+u}"
        }
        unset_holder
        print "unset_top:$u"

        zmodload -u zsh/param/private
        zmodload -e zsh/param/private || print unloaded"#,
        0,
        concat!(
            "absent\n",
            "loaded\n",
            "private: builtin\n",
            "before:inner:secret:scalar-local\n",
            "callee:outer:0:scalar\n",
            "shadow:local_from_callee\n",
            "after:inner:secret\n",
            "eval:inner\n",
            "sub:inner\n",
            "nofork:inner\n",
            "anon:from_callee:0\n",
            "top:from_callee:\n",
            "enter:3:0\n",
            "enter:2:0\n",
            "enter:1:0\n",
            "leave:1:level_1\n",
            "leave:2:level_2\n",
            "leave:3:level_3\n",
            "rec_top:0\n",
            "unset_in:0\n",
            "unset_callee:outer_u\n",
            "unset_after:0\n",
            "unset_top:outer_u\n",
            "unloaded\n",
        ),
    );

    // Unloading zsh/param/private while a private parameter is in scope fails.
    let (status, out, err) = eval(
        r#"zmodload zsh/param/private
        f() { private hold=1; zmodload -u zsh/param/private; print "rc:$?"; }
        f"#,
    );
    assert_eq!(status.last, 0);
    assert_eq!(out, "rc:1\n");
    assert!(
        err.contains("module zsh/param/private is in use by another module"),
        "{err}"
    );
    let (status, _, err) = eval(
        "zmodload zsh/param/private; () { private active=yes; () { zmodload -u zsh/param/private } }",
    );
    assert_eq!(status.last, 1);
    assert!(
        err.contains("module zsh/param/private is in use by another module"),
        "{err}"
    );

    // Without zsh/param/private loaded, a user function named `private` receives `k=v` words.
    expect(
        "private() { print -r -- \"$*\"; }; private k=v plain",
        0,
        "k=v plain\n",
    );
}

#[test]
fn private_rejects_scope_changes_and_incompatible_values() {
    for (body, diagnostic) in [
        (
            "private label; label=(red blue)",
            "label: attempt to assign array value to non-array",
        ),
        (
            "private -i count=4; count+=(5 6)",
            "count: attempt to assign array value to non-array",
        ),
        (
            "private item=red; item=([2]=blue)",
            "invalid use of [key]=value assignment syntax",
        ),
        (
            "private -A colors; colors=blue",
            "colors: attempt to set slice of associative array",
        ),
        (
            "local word=initial; private word",
            "private: can't change scope of existing param: word",
        ),
        (
            "local entry=text; private -A entry",
            "private: can't change scope of existing param: entry",
        ),
        (
            "private -a items; local items=text",
            "local: items: inconsistent type for assignment",
        ),
        (
            "private path",
            "private: can't change scope of existing param: path",
        ),
        (
            "local -P FPATH",
            "private: can't change scope of existing param: FPATH",
        ),
        (
            "private SECONDS",
            "private: can't change scope of existing param: SECONDS",
        ),
        (
            "private RANDOM",
            "private: can't change scope of existing param: RANDOM",
        ),
    ] {
        let (status, out, err) = eval(&format!(
            "zmodload zsh/param/private; setopt typesettounset; () {{ {body}; print unreachable }}"
        ));
        assert_eq!((status.last, out.as_str()), (1, ""), "{body}: {err}");
        assert!(err.trim_end().ends_with(diagnostic), "{body}: {err}");
    }
    expect(
        "zmodload zsh/param/private; () {
            private -h SECONDS=paused RANDOM=fixed path=away
            () { print ${+path} }
            print $SECONDS $RANDOM $path
            private -a list; list=alpha; list+=(beta); print $list
        }",
        0,
        "1\npaused fixed away\nalpha beta\n",
    );
}

#[test]
fn hidden_private_only_allows_writes_to_an_existing_outer_binding() {
    for (decl, write) in [
        ("private token=one", "token=two"),
        ("local -Pa token=(abc)", "token+=(xyz)"),
        ("private -a token", "token=([3]=new)"),
    ] {
        let (status, out, err) = eval(&format!(
            "zmodload zsh/param/private; inner() {{ {{ {write} }} always {{ print ${{token-missing}} }} }}; () {{ {decl}; inner; print unreachable }}"
        ));
        assert_eq!(
            (status.last, out.as_str()),
            (1, "missing\n"),
            "{write}: {err}"
        );
        assert!(
            err.contains("token: can't modify read-only parameter"),
            "{err}"
        );
    }
    expect(
        "zmodload zsh/param/private; setopt typesettounset; typeset -a events; () { private -a events=(inside); () { events+=(outside) }; print $events }; print $events",
        0,
        "inside\noutside\n",
    );
}

#[test]
fn private_export_keeps_the_binding_local() {
    for declaration in ["private -x value=pear", "local -P value=pear; export value"] {
        expect(
            &format!(
                "zmodload zsh/param/private; value=plum; () {{ {declaration}; print $value; () {{ print $value }}; print $value }}; print $value"
            ),
            0,
            "pear\nplum\npear\nplum\n",
        );
    }
    expect(
        "zmodload zsh/param/private; () { local -Pax names=(one two); print $names; () { print ${+names} } }",
        0,
        "one two\n0\n",
    );
}

#[test]
fn private_exports_survive_function_lookup_but_end_with_their_owner() {
    let dir = tempdir().unwrap();
    for (declaration, expected) in [
        ("private -x sample=jade", Some("jade")),
        ("private sample=blue; export sample", Some("blue")),
        ("local -Pax sample=(red white)", None),
    ] {
        let fds = (1..=2)
            .map(|n| (n, Some(Arc::new(tempfile().unwrap()))))
            .collect::<Descriptors>();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.environment.remove("sample");
        sh.scopes.push(empty_scope());
        let code = format!("zmodload zsh/param/private; {declaration}");
        assert_eq!(
            sh.evaluate(code.as_bytes(), "test", &fds).unwrap(),
            0,
            "{declaration}"
        );
        let child_value = |sh: &Shell<'_>| {
            sh.external_environment(None, false)
                .get("sample")
                .map(|v| v.to_owned())
        };
        assert_eq!(child_value(sh), expected.map(Into::into));
        let depth = sh.hide_privates();
        assert!(sh.get("sample").is_none());
        assert_eq!(child_value(sh), expected.map(Into::into));
        sh.restore_privates(depth);
        assert!(sh.get("sample").is_some());
        sh.leave_parameter_scope();
        assert_eq!(child_value(sh), None);
    }
}

#[test]
fn private_accepts_typeset_options_and_rejects_global_and_function() {
    expect(
        r#"zmodload zsh/param/private
        check() {
            local outside=visible
            private -i 16 hex=42
            private -F 2 fl=1.5
            private -a arr=(one two three)
            private -A map=(b 2 a 1)
            private -u up=hello
            private -l lo=WORLD
            private -L 4 lj='  abcdef'
            private -R 4 rj=ab
            private -Z 4 zj=7
            private -U -a uniq=(x y x z)
            private -r ro=fixed
            private -H hidden=secret
            private -T SCAL tied :
            SCAL=p:q
            () {
                print "callee:$outside:${+hex}:${+arr}:${+map}:${+SCAL}:${+tied}"
            }
            print "vals:$hex|$fl|${arr[2]}|${(ok)map}|${map[b]}|$up|$lo|[$lj]|[$rj]|[$zj]|${uniq[*]}|$ro|${tied[1]}/${tied[2]}"
            print "list:$(private -p ro)"
            private -m 'up'
            private +m 'ro'
            setopt allexport
            private noexp=local_only
            noexp=updated
            print "noexp:$noexp:${(t)noexp}"
        }
        check"#,
        0,
        "callee:visible:0:0:0:0:0\n\
             vals:16#2A|1.50|two|a b|2|HELLO|world|[abcd]|[  ab]|[0007]|x y z|fixed|p/q\n\
             list:typeset -rh ro=fixed\nup=hello\nlocal hide readonly ro\nnoexp:updated:scalar-local\n",
    );

    for bad in [
        "zmodload zsh/param/private; () { private -g x=1; }",
        "zmodload zsh/param/private; () { private +g x; }",
        "zmodload zsh/param/private; () { private -f f; }",
        "zmodload zsh/param/private; () { private -r ro=1; ro=2; }",
    ] {
        let (status, _, err) = eval(bad);
        assert_eq!(status.last, 1, "{bad}");
        assert!(!err.is_empty(), "{bad}");
    }
}

#[test]
fn zstat_reads_metadata_and_supports_output_modes_and_element_formatting() {
    let dir = tempdir().unwrap();
    let regular = dir.path().join("hello.txt");
    let empty = dir.path().join("empty.txt");
    let readonly_file = dir.path().join("ro.txt");
    let subdir = dir.path().join("sub");
    fs::write(&regular, b"hello\n").unwrap();
    fs::write(&empty, b"").unwrap();
    fs::write(&readonly_file, b"ro").unwrap();
    fs::create_dir(&subdir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&regular, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&readonly_file, fs::Permissions::from_mode(0o444)).unwrap();
        fs::set_permissions(&subdir, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let mut perms = fs::metadata(&readonly_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&readonly_file, perms).unwrap();
    }

    let (status, out, err) = eval_at(
        r#"zmodload -e zsh/stat || print unloaded_init
        zmodload -F zsh/stat b:zstat
        zmodload -e zsh/stat && zmodload -Fe zsh/stat +b:zstat -b:stat && print zstat_only
        whence -w zstat

        zstat -l
        zstat -l -A names
        print "names:${#names}:${names[1]}:${names[8]}:${names[14]}"

        print "size:$(zstat +size hello.txt)"
        print "prefix:$(zstat +si hello.txt)"
        print "named:$(zstat -n +size hello.txt)"
        print "multi_default:"
        zstat +size hello.txt empty.txt
        print "multi_no_name:"
        zstat -N +size hello.txt empty.txt
        print "typed:$(zstat -t +size hello.txt)"

        zstat -A arr hello.txt
        print "arr_len:${#arr}:size=${arr[8]}:link=<${arr[14]}>"
        zstat -A arr_multi +size hello.txt empty.txt
        print "arr_multi:${arr_multi[*]}"
        zstat -A arr_named -n +size hello.txt empty.txt
        print "arr_named:${arr_named[*]}"
        zstat -A arr_typed -t +size hello.txt
        print "arr_typed:${arr_typed[*]}"

        zstat -H st hello.txt
        print "hash_len:${#st}:size=${st[size]}:has_name=${+st[name]}"
        zstat -n -H stn +size hello.txt
        print "hash_named:${#stn}:${stn[name]}:${stn[size]}"

        oct=$(zstat -o +mode hello.txt)
        sym=$(zstat -s +mode hello.txt)
        dec=$(zstat +mode hello.txt)
        rs=$(zstat -rs +mode hello.txt)
        ors=$(zstat -ors +mode hello.txt)
        dir_sym=$(zstat -s +mode sub)
        ro_sym=$(zstat -s +mode ro.txt)
        print "modes:$oct|$sym|$dir_sym|$ro_sym"
        [[ $rs == "$dec ($sym)" && $ors == "$oct ($sym)" ]] && print raw_sym_ok

        raw_mt=$(zstat +mtime hello.txt)
        fmt_s=$(zstat -g -F '%s' +mtime hello.txt)
        fmt_ymd=$(zstat -g -F '%Y-%m-%d' +mtime hello.txt)
        fmt_rs=$(zstat -rg -F '%Y' +mtime hello.txt)
        fmt_mode=$(zstat -g -F '%Y' +mode hello.txt)
        [[ $raw_mt == $fmt_s ]] && print fmt_epoch_ok
        [[ $fmt_ymd == [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] ]] && print fmt_ymd_ok
        [[ $fmt_rs == "$raw_mt ("[0-9][0-9][0-9][0-9]")" ]] && print fmt_raw_ok
        [[ $fmt_mode == $dec ]] && print fmt_keeps_mode_numeric

        zstat -L -H st_l hello.txt
        print "lstat_regular:${st_l[size]}:<${st_l[link]}>"

        zmodload zsh/system
        sysopen -r -u fd hello.txt
        print "fd_size:$(zstat -f $fd +size)"

        zmodload -F zsh/stat +b:stat
        print "stat_alias:$(stat +size hello.txt)"

        zmodload -u zsh/stat
        zmodload -e zsh/stat || print unloaded_end"#,
        dir.path(),
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        concat!(
            "unloaded_init\n",
            "zstat_only\n",
            "zstat: builtin\n",
            "device inode mode nlink uid gid rdev size atime mtime ctime blksize blocks link\n",
            "names:14:device:size:link\n",
            "size:6\n",
            "prefix:6\n",
            "named:hello.txt 6\n",
            "multi_default:\n",
            "hello.txt 6\n",
            "empty.txt 0\n",
            "multi_no_name:\n",
            "6\n",
            "0\n",
            "typed:size 6\n",
            "arr_len:14:size=6:link=<>\n",
            "arr_multi:6 0\n",
            "arr_named:hello.txt 6 empty.txt 0\n",
            "arr_typed:size 6\n",
            "hash_len:14:size=6:has_name=0\n",
            "hash_named:2:hello.txt:6\n",
            "modes:0100644|-rw-r--r--|drwxr-xr-x|-r--r--r--\n",
            "raw_sym_ok\n",
            "fmt_epoch_ok\n",
            "fmt_ymd_ok\n",
            "fmt_raw_ok\n",
            "fmt_keeps_mode_numeric\n",
            "lstat_regular:6:<>\n",
            "fd_size:6\n",
            "stat_alias:6\n",
            "unloaded_end\n",
        )
    );

    // Symlink handling with and without -L (always on Unix; on Windows when symlink creation is permitted).
    let link_path = dir.path().join("sym.txt");
    #[cfg(unix)]
    let link_created = std::os::unix::fs::symlink("hello.txt", &link_path).is_ok();
    #[cfg(windows)]
    let link_created = std::os::windows::fs::symlink_file("hello.txt", &link_path).is_ok();
    if link_created {
        let (status, out, err) = eval_at(
            r#"zmodload -F zsh/stat b:zstat
            zstat -H followed sym.txt
            zstat -L -H rawlink sym.txt
            sym_mode=$(zstat -L -s +mode sym.txt)
            print "${followed[size]}|<${followed[link]}>|${rawlink[link]}|${sym_mode[1]}""#,
            dir.path(),
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "6|<>|hello.txt|l\n");
    }

    // Error handling: missing file, ambiguous/unknown/duplicate element, multiple files with -H, bad option.
    for bad in [
        "zmodload -F zsh/stat b:zstat; zstat nonexistent.txt",
        "zmodload -F zsh/stat b:zstat; zstat +m hello.txt",
        "zmodload -F zsh/stat b:zstat; zstat +bl hello.txt",
        "zmodload -F zsh/stat b:zstat; zstat +bogus hello.txt",
        "zmodload -F zsh/stat b:zstat; zstat +size +mode hello.txt",
        "zmodload -F zsh/stat b:zstat; zstat -H h hello.txt empty.txt",
        "zmodload -F zsh/stat b:zstat; zstat -A a -H h hello.txt",
        "zmodload -F zsh/stat b:zstat; zstat -Q hello.txt",
        "zmodload -F zsh/stat b:zstat; zstat",
    ] {
        let (status, _, err) = eval_at(bad, dir.path());
        assert_eq!(status.last, 1, "{bad}");
        assert!(!err.is_empty(), "{bad}");
    }

    #[cfg(windows)]
    {
        let mut perms = fs::metadata(&readonly_file).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)] // Windows-only tempdir cleanup
        perms.set_readonly(false);
        fs::set_permissions(&readonly_file, perms).unwrap();
    }
}

#[test]
fn zstat_array_into_association_takes_key_value_pairs() {
    // D07 workers/50150: zsh's setaparam fills an existing association from
    // the name/value pairs `zstat -n -A` produces.
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a"), b"").unwrap();
    fs::write(dir.path().join("bb"), b"xy").unwrap();
    let (status, out, err) = eval_at(
        "zmodload zsh/stat\n\
         typeset -A sizes\n\
         zstat +size -A sizes -n -- a bb\n\
         print -r -- ${(t)sizes} ${#sizes} $sizes[a] $sizes[bb]\n\
         zstat +size -A plain -- a bb\n\
         print -r -- ${(t)plain} $plain\n\
         typeset -A odd\n\
         zstat +size -A odd -- a",
        dir.path(),
    );
    assert_eq!(out, "association 2 0 2\narray 0 2\n", "{err}");
    assert_eq!(status.last, 1, "{err}");
}

#[test]
fn files_module_features_and_parents() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        r#"zmodload -e zsh/files || print unloaded
zmodload -F zsh/files b:zf_mkdir
zmodload -Fe zsh/files +b:zf_mkdir -b:mkdir && print selected
zf_mkdir -pm700 one/two || print failed
zf_mkdir -p one/two
zmodload -u zsh/files
zmodload -e zsh/files || print unloaded"#,
        dir.path(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "unloaded\nselected\nunloaded\n", "")
    );
    assert!(dir.path().join("one/two").is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            dir.path()
                .join("one/two")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
}

#[test]
fn files_module_links_and_moves() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("seed"), "before").unwrap();
    let (s, _, err) = eval_at(
        "zmodload zsh/files; mkdir box; ln seed a; zf_ln seed b; zf_mv a b box; mv box/b moved; zf_sync",
        p,
    );
    assert_eq!((s.last, err.as_str()), (0, ""));
    fs::write(p.join("seed"), "after").unwrap();
    for name in ["box/a", "moved"] {
        assert_eq!(fs::read(p.join(name)).unwrap(), b"after")
    }
    assert!(!p.join("box/b").exists());
    assert!(!p.join("a").exists());
    // zsh prints the system text unchanged since 55277.
    let (s, _, err) = eval_at("zmodload zsh/files; ln box linked", p);
    assert_eq!(s.last, 1, "{err}");
    assert!(err.ends_with("box: Is a directory\n"), "{err}");
}

#[test]
fn files_module_recursive_removal() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir_all(p.join("tree/child")).unwrap();
    fs::write(p.join("tree/child/file"), b"x").unwrap();
    let (s, _, err) = eval_at("zmodload zsh/files; rm -dR tree", p);
    assert_eq!(s.last, 1, "{err}");
    assert!(p.join("tree/child/file").exists());
    let (s, _, err) = eval_at(
        "zmodload zsh/files; zf_rm -Rs tree; rm -f missing; mkdir a b; rmdir a; zf_rmdir b",
        p,
    );
    assert_eq!((s.last, err.as_str()), (0, ""));
    assert_eq!(fs::read_dir(p).unwrap().count(), 0);
}

#[test]
fn files_module_interactive() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    for name in ["a", "b", "c", "d"] {
        fs::write(p.join(name), name).unwrap()
    }
    fs::write(p.join("answers"), "n\ny\n").unwrap();
    let (s, _, err) = eval_at("zmodload zsh/files; rm -i a b < answers; mv -if c d", p);
    assert_eq!(s.last, 0, "{err}");
    assert_eq!(err.matches("remove").count(), 2);
    assert!(p.join("a").exists());
    assert!(!p.join("b").exists());
    assert_eq!(fs::read(p.join("d")).unwrap(), b"c");
}

#[test]
fn files_module_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir(p.join("box")).unwrap();
    let file = p.join("box/item");
    fs::write(&file, b"x").unwrap();
    for (cmd, writable) in [("chmod -R 500 box", false), ("zf_chmod -R 700 box", true)] {
        let (s, _, err) = eval_at(&format!("zmodload zsh/files; {cmd}"), p);
        assert_eq!((s.last, err.as_str()), (0, ""));
        // chmod leaves administrators their rights, as root has them on Linux.
        #[cfg(windows)]
        {
            platform::assert_windows_mode(&file, if writable { 0o700 } else { 0o500 });
            assert_eq!(
                platform::check_access(&file, true).is_ok(),
                writable || platform::administrator()
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                file.metadata().unwrap().permissions().mode() & 0o200 != 0,
                writable
            );
        }
    }
    for cmd in [
        "chmod 888 box",
        "mkdir -m nope test",
        "mv -s box test",
        "sync extra",
        "ln -R box test",
    ] {
        let (s, _, err) = eval_at(&format!("zmodload zsh/files; {cmd}"), p);
        assert_eq!(s.last, 1, "{cmd}: {err}");
    }
    #[cfg(windows)]
    for cmd in ["chown", "zf_chown", "chgrp", "zf_chgrp"] {
        let (s, _, err) = eval_at(&format!("zmodload zsh/files; {cmd} -hR 0 box"), p);
        assert_eq!(s.last, 1);
        assert!(err.contains("not supported on this platform"), "{err}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().unwrap();
        let (s, _, err) = eval_at(
            &format!(
                "zmodload zsh/files; chown -hR {}:{} box; zf_chgrp {} box/item",
                m.uid(),
                m.gid(),
                m.gid()
            ),
            p,
        );
        assert_eq!((s.last, err.as_str()), (0, ""));
    }
}

#[test]
fn files_module_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir(p.join("real")).unwrap();
    fs::write(p.join("real/file"), b"x").unwrap();
    #[cfg(windows)]
    match std::os::windows::fs::symlink_dir("real", p.join("probe")) {
        Err(e) if e.raw_os_error() == Some(1314) => return,
        result => result.unwrap(),
    }
    let (s, _, err) = eval_at("zmodload zsh/files; ln -s real link; rm -s link/file", p);
    assert_eq!(s.last, 1, "{err}");
    assert_eq!(
        fs::read_link(p.join("link")).unwrap(),
        std::path::Path::new("real")
    );
    let (s, _, err) = eval_at("zmodload zsh/files; rm -R link", p);
    assert_eq!((s.last, err.as_str()), (0, ""));
    assert!(p.join("real/file").exists());
    assert!(!p.join("link").is_symlink());
}

#[test]
fn files_module_refuses_dot_and_preserves_existing_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("keep"), b"data").unwrap();
    let (s, _, err) = eval_at("zmodload zsh/files; rm -R ./", p);
    assert_eq!(s.last, 1, "{err}");
    assert!(p.join("keep").exists());
    let (s, _, err) = eval_at(
        "zmodload zsh/files; mkdir -m700 private; mkdir -p -m000 private; mkdir private/sub; mkdir -- -dash",
        p,
    );
    assert_eq!((s.last, err.as_str()), (0, ""));
    assert!(p.join("private/sub").is_dir());
    assert!(p.join("-dash").is_dir());
}

fn login(user: &str, line: &str, host: &str) -> platform::LoginRecord {
    platform::LoginRecord {
        user: user.as_bytes().to_vec(),
        line: line.as_bytes().to_vec(),
        host: host.as_bytes().to_vec(),
        time: 1_700_000_000,
    }
}

pub(crate) struct Prompt {
    _dir: tempfile::TempDir,
    fds: Descriptors,
    session: Interactive,
    pub(crate) clock: Arc<clock::ManualClock>,
    logins: Option<Arc<platform::FixtureLogins>>,
}

pub(crate) fn prompt(logins: Option<Arc<platform::FixtureLogins>>) -> Prompt {
    let dir = tempdir().unwrap();
    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let clock = clock::ManualClock::new(1_700_000_000);
    session.shell.install_clock(Arc::clone(&clock));
    if let Some(logins) = &logins {
        let logins = Arc::clone(logins);
        let source: Arc<dyn platform::LoginSource> = logins;
        session.shell.install_logins(source);
    }
    Prompt {
        _dir: dir,
        fds,
        session,
        clock,
        logins,
    }
}

pub(crate) fn service_transcript(
    source: &str,
    logins: Vec<platform::LoginRecord>,
    usage: timing::Usage,
) -> (i32, String, String) {
    let mut shell = prompt(Some(platform::FixtureLogins::ready(logins)));
    shell.session.shell.options.remove_id(opt!("interactive"));
    // The transcripts are those of -c strings.
    shell.session.shell.options.remove_id(opt!("shinstdin"));
    shell.session.shell.eval_context = vec!["cmdarg".into()];
    shell.clock.set_usage(usage);
    let status = shell.eval(&format!("export TZ=UTC0; TERM=dumb; {source}"));
    (status, shell.take_out(), shell.take_err())
}

impl Prompt {
    pub(crate) fn eval(&mut self, source: &str) -> i32 {
        self.session
            .shell
            .evaluate(source.as_bytes(), "zsh", &self.fds)
            .unwrap()
    }

    pub(crate) fn precmd(&mut self) {
        self.session.cooked_precmd();
    }

    fn take(&mut self, fd: i32) -> String {
        let mut file = platform::file(&self.fds, fd).unwrap();
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        file.set_len(0).unwrap();
        file.rewind().unwrap();
        text
    }

    pub(crate) fn take_out(&mut self) -> String {
        self.take(1)
    }

    pub(crate) fn take_err(&mut self) -> String {
        self.take(2)
    }

    pub(crate) fn set_logins(&self, rows: Vec<platform::LoginRecord>) {
        self.logins.as_ref().unwrap().set(rows);
    }
}

const ZPROF_HEAD: &str = "\
num  calls                time                       self            name
-----------------------------------------------------------------------------------
";

#[test]
fn zcurses_resize_repaints_and_retains_cells() {
    let (status, out, err) = eval(
        r#"
        zmodload zsh/curses
        zcurses init >/dev/null
        zcurses resize 2 3 nosave
        zcurses char stdscr X
        zcurses resize 1 2 endwin_nosave
        zcurses refresh
        zcurses end >/dev/null
    "#,
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out.matches("\x1b[?1049l").count(), 1);
    assert_eq!(
        out.matches("\x1b[?1049h\x1b[2J\x1b[1;1H\x1b[0;39;49mX \x1b[0m")
            .count(),
        1
    );
}

#[test]
fn zcurses_checks_bounds_and_preserves_input() {
    expect(
        r#"
        TERM=xterm
        zmodload zsh/curses
        zcurses init >/dev/null
        zcurses resize 2 4
        zcurses addwin outside 2 4 1 1 stdscr 2>&- || print outside
        zcurses resize 2147483647 2147483647 2>&- || print huge
        zcurses attr stdscr bold bogus 2>&- || print invalid
        zcurses scroll stdscr on
        zcurses string stdscr 12345678
        zcurses move stdscr 0 0
        zcurses querychar stdscr
        print $reply
        zcurses input stdscr c k <<<$'\ez' >/dev/null
        zcurses input stdscr >/dev/null
        print $REPLY
        zcurses end >/dev/null
        zmodload -u zsh/curses
        zmodload zsh/curses
        print $#zcurses_windows
    "#,
        0,
        "outside\nhuge\ninvalid\n5 default/default bold\nz\n0\n",
    );
    let (status, _, err) = eval("zmodload zsh/curses; zcurses_attrs=bad");
    assert_ne!(status.last, 0);
    assert!(err.contains("read-only variable: zcurses_attrs"), "{err}");
}

#[test]
fn zcurses_shared_windows_and_lifetime() {
    expect(
        r#"
        TERM=xterm
        zmodload zsh/curses
        print $zcurses_attrs
        zcurses refresh 2>&- || print inactive
        zcurses init >/dev/null
        zcurses addwin panel 4 8 1 2
        zcurses addwin sub 2 3 2 4 panel
        zcurses delwin panel 2>&- || print busy
        zcurses move sub 1 1
        zcurses attr sub bold underline red/blue
        zcurses char sub Ω
        zcurses position sub pos
        zcurses move panel 2 3
        zcurses querychar panel
        print $zcurses_windows
        print $pos
        print $reply
        zcurses delwin sub && zcurses delwin panel
        zcurses delwin stdscr 2>&- || print $zcurses_windows
        zcurses end >/dev/null
    "#,
        0,
        "blink bold dim reverse standout underline\ninactive\nbusy\nstdscr panel sub\n1 2 2 4 2 3\nΩ red/blue bold underline\nstdscr\n",
    );
}

#[test]
fn zcurses_buffered_refresh() {
    expect(
        r#"
        zmodload zsh/curses
        zcurses init
        zcurses addwin box 1 3 1 2
        zcurses string box ab
        print -n ready
        zcurses refresh box
        zcurses refresh box
        zcurses touch box
        zcurses refresh box
        zcurses end
    "#,
        0,
        concat!(
            "\x1b[?1049h\x1b[2Jready",
            "\x1b[2;3H\x1b[0;39;49mab \x1b[0m\x1b[2;5H",
            "\x1b[2;5H",
            "\x1b[2;3H\x1b[0;39;49mab \x1b[0m\x1b[2;5H",
            "\x1b[?1003l\x1b[?1000l\x1b[?1006l\x1b[?1l\x1b>\x1b[0m\x1b[?1049l"
        ),
    );
}

#[test]
fn zcurses_scroll_resize_and_background() {
    expect(
        r#"
 TERM=xterm-256color
 zmodload zsh/curses
 zcurses init >/dev/null
 zcurses resize 0 0 || print failed
 zcurses addwin a 3 5 1 1
 zcurses border a
 zcurses querychar a corner
 zcurses bg a @. dim 128/200
 zcurses move a 1 1
 zcurses string a abc
 zcurses scroll a 1
 zcurses move a 0 1
 zcurses querychar a saved
 zcurses clear a eol
 zcurses querychar a
 zcurses resize 3 4
 zcurses position a pos
 zcurses move a 3 0 || print clipped
 zcurses end >/dev/null
 print $corner
 print $saved
 print $reply
 print $pos
 "#,
        0,
        "clipped\nl default/default\na 128/200 dim\n. 128/200 dim\n0 1 1 1 3 4\n",
    )
}

#[test]
fn zcurses_timed_keys_and_mouse() {
    expect(
        r#"
 TERM=xterm
 zmodload zsh/curses
 zcurses init >/dev/null
 zcurses timeout stdscr 0
 zcurses input stdscr >/dev/null || print empty
 zcurses input stdscr <<<Ω >/dev/null
 zcurses input stdscr c k <<<$'\eOA' >/dev/null
 print "$REPLY:$c:$k"
 zcurses mouse delay 0 +motion
 zcurses input stdscr c k m <<<$'\e[<20;8;3M' >/dev/null
 print $k $m
 zcurses end >/dev/null
 "#,
        0,
        "empty\nΩ::UP\nMOUSE 0 7 2 0 PRESSED1 SHIFT CTRL\n",
    )
}

#[test]
fn watch_parameters_default_and_tie() {
    expect(
        "zmodload zsh/watch; unset watch WATCH; print -r -- $LOGCHECK; print -r -- \"$WATCHFMT\"; print -r -- ${+watch} ${+LOGCHECK}; WATCH=alice:bob; print -r -- $watch; watch=(c d); print -r -- $WATCH",
        0,
        "60\n%n has %a %l from %m.\n0 1\nalice bob\nc:d\n",
    );
}

#[test]
fn watch_without_the_module_does_not_tie() {
    expect(
        "unset watch WATCH; watch=(a b); print -r -- ${+WATCH}; print -r -- $watch",
        0,
        "0\na b\n",
    );
}

#[test]
fn log_formats_login_records_and_patterns() {
    let mut p = prompt(Some(platform::FixtureLogins::ready(vec![
        login("alice", "ttyS0", "desk.example"),
        login("bob", "pts/2", "10.1.2.3"),
        login("cara", "pts/3", ":0"),
    ])));
    assert_eq!(
        p.eval("zmodload zsh/watch; WATCHFMT='%n|%a|%l|%m|%M|%%|%q'; watch=(all)"),
        0
    );
    assert_eq!(p.eval("log"), 0);
    assert_eq!(
        p.take_out(),
        "\
bob|logged on|pts/2|10.1.2.3|10.1.2.3|%|%q
cara|logged on|pts/3|:0|:0|%|%q
alice|logged on|S0|desk|desk.example|%|%q
"
    );
    assert_eq!(p.eval("watch=(bob); log"), 0);
    assert_eq!(p.take_out(), "bob|logged on|pts/2|10.1.2.3|10.1.2.3|%|%q\n");
    assert_eq!(p.eval("watch=(@10.1.2.3); log"), 0);
    assert_eq!(p.take_out(), "bob|logged on|pts/2|10.1.2.3|10.1.2.3|%|%q\n");
    assert_eq!(p.eval("watch=(%ttyS0); log"), 0);
    assert_eq!(p.take_out(), "alice|logged on|S0|desk|desk.example|%|%q\n");
    assert_eq!(p.eval("watch=('*@desk.example'); log"), 0);
    assert_eq!(p.take_out(), "alice|logged on|S0|desk|desk.example|%|%q\n");
    assert_eq!(p.eval("USERNAME=alice; watch=(notme); log"), 0);
    assert_eq!(
        p.take_out(),
        "\
bob|logged on|pts/2|10.1.2.3|10.1.2.3|%|%q
cara|logged on|pts/3|:0|:0|%|%q
"
    );
    assert_eq!(p.eval("watch=(notme all); log"), 0);
    assert_eq!(
        p.take_out(),
        "\
bob|logged on|pts/2|10.1.2.3|10.1.2.3|%|%q
cara|logged on|pts/3|:0|:0|%|%q
"
    );
    assert_eq!(p.eval("watch=(); log"), 0);
    assert_eq!(p.take_out(), "");
    assert_eq!(p.eval("log extra"), 1);
    assert!(p.take_err().contains("too many arguments"));
}

#[test]
fn log_reports_changes_on_the_logcheck_interval() {
    let mut p = prompt(Some(platform::FixtureLogins::ready(vec![
        login("ada", "tty1", "host"),
        login("bea", "tty2", "host"),
    ])));
    assert_eq!(
        p.eval("zmodload zsh/watch; WATCHFMT='%n %(a.on.off) %D{%H:%M:%S}'; watch=(all); LOGCHECK=10; export TZ=UTC0"),
        0
    );
    p.precmd();
    assert_eq!(p.take_out(), "");
    p.clock.add_wall(5);
    p.precmd();
    assert_eq!(p.take_out(), "");
    p.set_logins(vec![
        login("bea", "tty2", "host"),
        login("cy", "tty3", "host"),
    ]);
    p.clock.add_wall(5);
    p.precmd();
    assert_eq!(p.take_out(), "");
    p.clock.add_wall(1);
    p.precmd();
    assert_eq!(p.take_out(), "ada off 22:13:31\ncy on 22:13:20\n");
    assert_eq!(p.eval("LOGCHECK=0; log"), 0);
    assert_eq!(p.take_out(), "bea on 22:13:20\ncy on 22:13:20\n");
    p.precmd();
    assert_eq!(p.take_out(), "");
}

#[test]
fn log_unsupported_source_is_an_error_and_a_quiet_precmd() {
    let mut forced = prompt(Some(platform::FixtureLogins::unsupported()));
    assert_eq!(
        forced.eval("zmodload zsh/watch; watch=(all); WATCHFMT='%n %a'"),
        0
    );
    assert_eq!(forced.eval("log"), 1);
    assert!(
        forced
            .take_err()
            .contains("login records are not supported")
    );
    forced.set_logins(vec![login("ada", "tty1", "host")]);
    forced.precmd();
    assert_eq!(forced.take_out(), "");

    let mut p = prompt(Some(platform::FixtureLogins::unsupported()));
    assert_eq!(
        p.eval("zmodload zsh/watch; watch=(all); LOGCHECK=10; WATCHFMT='%n %a'"),
        0
    );
    p.precmd();
    assert_eq!(p.take_err(), "");
    p.set_logins(vec![login("ada", "tty1", "host")]);
    p.precmd();
    assert_eq!(p.take_err(), "");
    p.clock.add_wall(11);
    p.precmd();
    assert_eq!(p.take_out(), "ada logged on\n");
}

#[cfg(windows)]
#[test]
fn log_on_windows_is_unsupported() {
    let mut p = prompt(None);
    assert_eq!(p.eval("zmodload zsh/watch; watch=(all)"), 0);
    assert_eq!(p.eval("log"), 1);
    assert!(p.take_err().contains("login records are not supported"));
    p.precmd();
    assert_eq!(p.take_err(), "");
}

#[test]
fn sched_runs_a_relative_delay_once_before_the_prompt() {
    let mut p = prompt(None);
    assert_eq!(p.eval("sched +10 print -r -- due"), 0);
    p.precmd();
    assert_eq!(p.take_out(), "");
    p.clock.add_wall(9);
    p.precmd();
    assert_eq!(p.take_out(), "");
    p.clock.add_wall(1);
    p.precmd();
    assert_eq!(p.take_out(), "due\n");
    p.precmd();
    assert_eq!(p.take_out(), "");
}

#[test]
fn sched_lists_relative_and_absolute_times() {
    let mut p = prompt(None);
    assert_eq!(p.eval("export TZ=UTC; sched +1:30 echo later"), 0);
    assert_eq!(p.eval("sched"), 0);
    assert_eq!(p.take_out(), "  1 Tue Nov 14 23:43:20 echo later\n");
    assert_eq!(
        p.eval("sched -1; sched 21:00:00 echo early; sched 23:00:00 echo late"),
        0
    );
    assert_eq!(p.eval("sched"), 0);
    assert_eq!(
        p.take_out(),
        "  1 Tue Nov 14 23:00:00 echo late\n  2 Wed Nov 15 21:00:00 echo early\n"
    );
}

#[test]
fn sched_removes_events_and_reports_bad_times() {
    let mut p = prompt(None);
    assert_eq!(
        p.eval("sched +100 echo a; sched +300 echo b; sched -o +50 echo flagged; sched -2"),
        0
    );
    assert_eq!(p.eval("sched"), 0);
    let listed = p.take_out();
    assert!(listed.contains("echo b"), "{listed}");
    assert!(listed.contains("-o echo flagged"), "{listed}");
    assert!(!listed.contains("echo a"), "{listed}");
    assert!(listed.starts_with("  1"), "{listed}");
    assert_eq!(p.eval("sched nope echo x"), 1);
    assert!(p.take_err().contains("bad time specifier"));
    assert_eq!(p.eval("sched 24:00x echo x"), 1);
    assert!(p.take_err().contains("bad time specifier"));
    assert_eq!(p.eval("sched +10"), 1);
    assert!(p.take_err().contains("not enough arguments"));
    assert_eq!(p.eval("sched -9"), 1);
    assert!(p.take_err().contains("not that many entries"));
}

#[test]
fn sched_preserves_status_across_precmd() {
    let mut p = prompt(None);
    assert_eq!(p.eval("sched +0 print -r -- ran; false"), 1);
    p.precmd();
    assert_eq!(p.take_out(), "ran\n");
    assert_eq!(p.eval("print -r -- $?"), 0);
    assert_eq!(p.take_out(), "1\n");
    p.precmd();
    assert_eq!(p.take_out(), "");
}

#[test]
fn sched_autoloads_from_the_builtin() {
    let mut p = prompt(None);
    assert_eq!(p.eval("sched"), 0);
    assert_eq!(p.take_out(), "");
    assert_eq!(p.eval("zmodload -e zsh/sched"), 0);
    assert_eq!(p.eval("zmodload -lF zsh/sched"), 0);
    assert_eq!(p.take_out(), "+b:sched\n-p:zsh_scheduled_events\n");
}

#[test]
fn zprof_counts_calls_and_clears() {
    let mut p = prompt(None);
    assert_eq!(
        p.eval("zmodload zsh/zprof; f() { g; g }; g() { : }; f; zprof"),
        0
    );
    assert_eq!(
        p.take_out(),
        "\
num  calls                time                       self            name
-----------------------------------------------------------------------------------
 1)      1         0.00     0.00    0.00%         0.00     0.00    0.00%  f
 2)      2         0.00     0.00    0.00%         0.00     0.00    0.00%  g
"
    );
    assert_eq!(p.eval("zprof -c"), 0);
    assert_eq!(p.take_out(), "");
    assert_eq!(p.eval("zprof"), 0);
    assert_eq!(p.take_out(), ZPROF_HEAD);
    assert_eq!(p.eval("zprof -x"), 1);
    assert!(p.take_err().contains("bad option"));
}

#[test]
fn zprof_splits_self_time_from_nested_calls() {
    let mut p = prompt(None);
    assert_eq!(p.eval("zmodload zsh/zprof; f() { g }; g() { : }"), 0);
    p.clock.set_step_ns(1_000_000_000);
    assert_eq!(p.eval("f; zprof"), 0);
    assert_eq!(
        p.take_out(),
        "\
num  calls                time                       self            name
-----------------------------------------------------------------------------------
 1)      1         3.00     3.00   75.00%         2.00     2.00   66.67%  f
 2)      1         1.00     1.00   25.00%         1.00     1.00   33.33%  g
"
    );
}

#[test]
fn zprof_ignores_calls_made_before_load() {
    let mut p = prompt(None);
    assert_eq!(p.eval("h() { : }; h; zmodload zsh/zprof; zprof"), 0);
    assert_eq!(p.take_out(), ZPROF_HEAD);
}

#[test]
fn bye_and_logout_leave_the_shell_like_exit() {
    expect("bye 4; print after", 4, "");
    expect("false; bye; print after", 1, "");
    expect("f() { bye 3; print in; }; f; print out", 3, "");
    expect("builtin bye 5; print after", 5, "");
    expect("setopt login; false; logout; print after", 1, "");
    expect("setopt login; logout 6; print after", 6, "");
    let (status, out, err) = eval("logout; print -r -- after:$?");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert!(err.contains("logout"));
    assert!(err.contains("not login shell"));
    let (status, out, err) = eval("builtin logout; print -r -- stayed:$?");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert!(err.contains("not login shell"));
    let (status, out, err) = eval("bye 1 2; print -r -- stayed:$?");
    assert_eq!((status.last, out.as_str()), (0, "stayed:1\n"));
    assert!(err.contains("too many arguments"));
}

#[test]
fn pushln_and_getln_use_the_line_stack() {
    expect(
        r#"pushln one two
        getln line
        print -r -- $line
        pushln one two
        getln -A arr
        print -l -- $#arr $arr
        pushln second
        pushln first
        getln a
        getln b
        print -r -- $a/$b
        line=kept
        getln line || print -r -- "empty:$?:[$line]"
        ghost=kept
        pushln hello
        getln -e ghost
        print -r -- "[$ghost]"
        pushln -n hello
        getln dashed
        print -r -- $dashed"#,
        0,
        "one two\n2\none\ntwo\nfirst/second\nempty:1:[]\nhello\n[kept]\n-n hello\n",
    );
    let (status, out, err) = eval(
        "pushln kept; getln -c; print -r -- c:$?; getln -l; print -r -- l:$?; getln -n; print -r -- n:$?; getln line; print -r -- $line",
    );
    assert_eq!((status.last, out.as_str()), (0, "c:1\nl:1\nn:1\nkept\n"));
    assert_eq!(
        err.matches("option valid only in functions called from completion")
            .count(),
        3
    );
}

#[test]
fn vared_changes_positional_parameters() {
    let (status, out, err) = eval(
        "set -- a b; vared 1 <<<new; vared 02 <<<two; vared 4 <<<last; vared 0 <<<name
        print -r -- $0 $# ${(j:,:)@}
        f() { vared 1 <<<inner; print -r -- $1 }; f x; print -r -- $1
        vared '1[1]' <<<no || print -r -- $?; vared 1x <<<no || print -r -- $?",
    );
    assert_eq!(out, "name 4 new,two,,last\ninner\nnew\n1\n1\n");
    assert_eq!(status.last, 0, "{err}");
}

#[test]
fn vared_reads_one_line_when_stdin_is_not_a_terminal() {
    expect(
        r#"s=old
        vared s <<<'new'
        print -r -- $s
        vared -ac arr <<<'one two three'
        print -l -- $#arr $arr
        typeset -a present
        present=(old)
        vared -a present <<<'a b'
        print -l -- $present
        vared -Ac map <<<'zeta one alpha two'
        print -r -- ${map[zeta]} ${map[alpha]}
        typeset -A have
        have=(zeta old)
        vared -A have <<<'zeta new beta two'
        print -r -- ${have[zeta]} ${have[beta]}
        vared -c made <<<'created'
        print -r -- $made
        vared -eh -p left -r right -M main -m vicmd -i start -f end -c flagged <<<'value'
        print -r -- $flagged"#,
        0,
        "new\n3\none\ntwo\nthree\na\nb\none two\nnew two\ncreated\nvalue\n",
    );
    let (status, out, err) = eval("vared missing <<<x; print -r -- reached:$?");
    assert_eq!((status.last, out.as_str()), (0, "reached:1\n"));
    assert!(err.contains("no such variable: missing"));
    let (status, out, err) =
        eval("typeset -A map; map=(zeta old); vared -A map <<<only; print -r -- ${map[zeta]}");
    assert_eq!((status.last, out.as_str()), (0, "old\n"));
    assert!(err.contains("bad set of key/value pairs"));
    expect(
        "s=kept; : >empty; vared s <empty; print -r -- $? $s",
        0,
        "1 kept\n",
    );
}

#[test]
fn ttyctl_reports_and_changes_the_freeze_state() {
    expect(
        "ttyctl; ttyctl -f; ttyctl; ttyctl -u; ttyctl",
        0,
        "tty is not frozen\ntty is frozen\ntty is not frozen\n",
    );
}

#[test]
fn network_local_socket() {
    expect(
        r#"
 zmodload zsh/net/socket zsh/system
 zsocket -l -d 5 sock || exit 1
 zsocket -at 5 || print waiting
 zsocket -d 6 sock || exit 2
 zsocket -at -d 7 5 || exit 3
 print $REPLY
 syswrite -o 6 local || exit 4
 sysread -t 2 -i 7 -s 5 line
 print $line
 print -u 7 response
 read -u 6 line
 print $line
 exec 5<&- 6<&- 7<&-
 "#,
        0,
        "waiting\n7\nlocal\nresponse\n",
    );
}

fn network_port_range() -> std::ops::RangeInclusive<u16> {
    if cfg!(windows) {
        8765..=8795
    } else {
        9765..=9795
    }
}
#[test]
#[cfg_attr(
    windows,
    ignore = "ztcp -l listens on 0.0.0.0 like zsh; Windows Firewall asks for every new test binary"
)]
fn network_tcp_table() {
    let port = network_port_range()
        .rev()
        .find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .unwrap();
    let (status, out, err) = eval(&format!(
        r#"
 zmodload zsh/net/tcp zsh/system
 ztcp -l -d 5 {port} || exit 1
 ztcp -at 5 || print waiting
 ztcp -d 6 127.0.0.1 {port} || exit 2
 ztcp -at -d 7 5 || exit 3
 print $REPLY
 syswrite -o 6 ping || exit 4
 sysread -t 2 -i 7 -s 4 line
 print $line
 ztcp -L
 ztcp -c 6
 ztcp -c
 ztcp -L
 "#
    ));
    assert_eq!((status.last, err.as_str()), (0, ""), "{out}");
    let lines = out.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 6, "{out}");
    assert_eq!(lines[..3], ["waiting", "7", "ping"]);
    assert_eq!(lines[3], format!("5 L 0.0.0.0 {port} 0.0.0.0 0"));
    assert!(lines[4].starts_with("6 O 127.0.0.1 "));
    assert!(lines[5].starts_with(&format!("7 I 127.0.0.1 {port} ")));
}

#[test]
fn network_ftp_responder() {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        time::Duration,
    };
    fn listen() -> TcpListener {
        network_port_range()
            .find_map(|p| TcpListener::bind(("127.0.0.1", p)).ok())
            .unwrap()
    }
    let server = listen();
    let port = server.local_addr().unwrap().port();
    let responder = std::thread::spawn(move || {
        let (mut control, _) = server.accept().unwrap();
        control
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        control.write_all(b"220-ready\r\n220 greeting\r\n").unwrap();
        let mut data = None;
        let mut cwd = "/";
        let mut received = Vec::new();
        let mut commands = Vec::new();
        for line in BufReader::new(control.try_clone().unwrap()).lines() {
            let line = line.unwrap();
            commands.push(line.clone());
            let reply = match line.as_str() {
                "SYST" => "215 UNIX Type: L8",
                "SIZE a" => "213 6",
                "MDTM a" => "213 20260405121314",
                "REST 0" => "350 ready",
                "SITE HELP" => "200 fine",
                "USER guest" => "331 pass",
                "PASS " => "230 logged in",
                "PWD" => {
                    write!(control, "257 \"{cwd}\" here\r\n").unwrap();
                    continue;
                }
                "CWD sub" => {
                    cwd = "/sub";
                    "250 done"
                }
                "MODE S" | "TYPE I" | "TYPE A" => "200 ok",
                "PASV" => {
                    let l = listen();
                    let p = l.local_addr().unwrap().port();
                    data = Some(l);
                    write!(
                        control,
                        "227 passive (127,0,0,1,{},{})\r\n",
                        p / 256,
                        p % 256
                    )
                    .unwrap();
                    continue;
                }
                "LIST" | "NLST" | "RETR a" | "STOR a" | "APPE a" => {
                    let (mut stream, _) = data.take().unwrap().accept().unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    control.write_all(b"150 transfer\r\n").unwrap();
                    match line.as_str() {
                        "LIST" => stream.write_all(b"long a\r\n").unwrap(),
                        "NLST" => stream.write_all(b"a\r\n").unwrap(),
                        "RETR a" => stream.write_all(b"data\r\n").unwrap(),
                        _ => {
                            stream.read_to_end(&mut received).unwrap();
                        }
                    }
                    "226 done"
                }
                "RNFR a" => "350 continue",
                "RNTO b" | "DELE b" | "MKD tmp" | "RMD tmp" => "250 ok",
                "QUIT" => {
                    control.write_all(b"221 bye\r\n").unwrap();
                    break;
                }
                _ => "500 unexpected",
            };
            write!(control, "{reply}\r\n").unwrap();
        }
        (received, commands)
    });
    let (status, out, err) = eval(&format!(
        r#"
 zmodload zsh/zftp
 ZFTP_VERBOSE=''
 ZFTP_TMOUT=4
 zftp_chpwd() {{ print "cwd=$ZFTP_PWD" }}
 zftp_progress() {{ if [[ $ZFTP_TRANSFER = GF ]]; then print $ZFTP_FILE $ZFTP_COUNT; fi }}
 zftp params 127.0.0.1:{port} guest ''
 zftp params
 zftp open || exit 1
 print $ZFTP_HOST $ZFTP_PORT $ZFTP_USER $ZFTP_TYPE $ZFTP_PWD
 ztcp -c
 zftp test || exit 2
 zftp cd sub
 print $ZFTP_PWD
 zftp session other
 zftp test || print $ZFTP_SESSION
 zftp session default
 zftp type B
 zftp type
 zftp mode
 zftp mode S
 zftp dir
 zftp ls
 zftp site HELP || exit 4
 zftp remote a
 zftp getat a 0
 zftp get a
 zftp put a <<<one
 zftp append a <<<two
 zftp rename a b && zftp delete b && zftp mkdir tmp && zftp rmdir tmp || exit 3
 zftp close
 print $ZFTP_CODE $ZFTP_REPLY $ZFTP_HOST
 zftp test || print closed
 ztcp -L
 "#
    ));
    assert_eq!((status.last, err.as_str()), (0, ""), "{out}");
    let (received, commands) = responder.join().unwrap();
    assert_eq!(
        out,
        format!(
            "127.0.0.1:{port}\nguest\n\ncwd=/\n127.0.0.1 {port} guest I /\ncwd=/sub\n/sub\nother\nI\nS\nlong a\na\n6 20260405121314\ndata\r\na 6\ndata\r\na 6\ncwd=\n221 221 bye\nclosed\n"
        ),
        "{commands:?}"
    );
    assert_eq!(received, b"one\ntwo\n");
    assert!(commands.iter().any(|cmd| cmd == "APPE a"));
    assert!(commands.iter().any(|cmd| cmd == "REST 0"));
    assert!(commands.windows(2).any(|p| p == ["RNFR a", "RNTO b"]));
}

#[test]
fn network_session_parameters() {
    expect(
        r#"
 zmodload zsh/zftp
 print $ZFTP_SESSION $ZFTP_PREFS $ZFTP_VERBOSE $ZFTP_TMOUT
 zftp params host
 zftp session second
 zftp params || print empty
 zftp session
 zftp rmsession
 zftp params
 zftp params -
 zftp params || print cleared
 zftp test || print disconnected
 "#,
        0,
        "default PS 450 60\nempty\ndefault\nsecond\nhost\ncleared\ndisconnected\n",
    );
    let (status, _, err) = eval("zmodload zsh/zftp; ZFTP_SESSION=bad");
    assert_eq!(status.last, 1);
    assert!(err.contains("read-only"), "{err}");
}

#[test]
fn network_auto_descriptor_and_local_metadata() {
    expect(
        r#"
    zmodload zsh/net/socket zsh/system zsh/zftp
    zsocket -l local || exit 1
    listener=$REPLY
    zsocket local || exit 2
    client=$REPLY
    zsocket -a $listener || exit 3
    syswrite -o $client bytes || exit 4
    sysread -t 2 -i $REPLY -s 5 value
    print $value
    print -n $value >sample
    zftp local sample >attrs
    read size stamp <attrs
    print $size ${#stamp}
    "#,
        0,
        "bytes\n5 14\n",
    );
}

#[test]
fn compctl_replays_quoted_rules() {
    expect(
        r#"compctl -k '(red blue)' -x 'c[-1,--mode]' -s 'fast slow' -- paint
    compctl -D -f
    compctl -C -c
    compctl -T -k colors
    saved=$(compctl -L)
    compctl + paint
    compctl -L paint 2>/dev/null; print $?
    eval "$saved"
    [[ $(compctl -L) = "$saved" ]] && print restored
    compctl -L paint"#,
        0,
        "1\nrestored\ncompctl -k '(red blue)' -x 'c[-1,--mode]' -s 'fast slow' -- paint\n",
    );
}

#[test]
fn echotc_maps_terminal_names() {
    let (status, out, err) = eval("TERM=xterm; echotc ce; echotc cm 3 5; echotc ZZ; print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            0,
            "\x1b[K\x1b[4;6H1\n",
            "zsh:echotc:1: no such capability: ZZ\n"
        ),
    );
}

#[test]
fn termcap_parameter_reads_strings_and_colours_from_terminfo() {
    // A compiled entry: legacy magic, 14 numbers (max_colors is index 13)
    // and 40 strings (exit_attribute_mode, termcap me, is index 39).
    let mut entry = Vec::new();
    for v in [0x11au16, 3, 0, 14, 40, 4] {
        entry.extend(v.to_le_bytes());
    }
    entry.extend(b"xt\0\0");
    for i in 0..14u16 {
        entry.extend(if i == 13 { 256u16 } else { 0xffff }.to_le_bytes());
    }
    for i in 0..40u16 {
        entry.extend(if i == 39 { 0u16 } else { 0xffff }.to_le_bytes());
    }
    entry.extend(b"\x1b[m\0");
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("x")).unwrap();
    std::fs::write(dir.path().join("x").join("xt"), entry).unwrap();
    let root = dir.path().to_string_lossy().replace('\\', "/");
    expect(
        &format!(
            "export TERMINFO='{root}' TERM=xt; print ${{+termcap}} $termcap[Co]; \
             print -r ${{(V)termcap[me]}}; echotc me"
        ),
        0,
        "1 256\n^[[m\n\x1b[m",
    );
}

#[test]
fn prompt_styles_need_a_terminal_that_shows_them() {
    // zz9 stands in no database and belongs to no family.
    expect(
        "for TERM in dumb zz9; do print -rP '%B%S%U%F{red}%K{4}x%f%k%u%s%b%E%F{#ff0000}y%f'; done; \
         TERM=xterm; print -rP '%B%F{red}x%f%b'",
        0,
        "xy\nxy\n\x1b[1m\x1b[31mx\x1b[39m\x1b[0m\n",
    );
}

#[test]
fn echoti_fills_in_parameters() {
    let (_, out, err) = eval(
        "zmodload zsh/terminfo; TERM=xterm; echoti cup 3 4; echoti setaf 2; echoti colors 3; \
         [[ $(echoti setaf 2) == ${(%):-%2F} ]]; print $?; echoti; print $?; \
         echoti cup 1 2 3 4 5 6 7 8 9 10; print $?",
    );
    assert_eq!(out, "\x1b[4;5H\x1b[32m8\n0\n1\n1\n");
    assert_eq!(
        err,
        "zsh:echoti:1: not enough arguments\nzsh:echoti:1: too many arguments\n"
    );
}

#[test]
fn a_hex_colour_loads_nearcolor_unless_the_terminal_has_truecolor() {
    // A compiled entry, so that every host knows the terminal.
    let dir = terminfo_database(&[("qq", 256)]);
    let root = dir.path().to_string_lossy().replace('\\', "/");
    expect(
        &format!(
            r#"unset COLORTERM; export TERMINFO='{root}' TERM=qq
            loaded() {{ print ${{+modules[zsh/nearcolor]}} }}
            typeset -a .term.extensions=(truecolor)
            print -r -- ${{(%):-'%F{{#f00}}'}}; loaded
            .term.extensions=(-truecolor)
            print -r -- ${{(%):-'%F{{red}}'}}; loaded
            print -r -- ${{(%):-'%F{{#f00}}%K{{#0f0}}'}}; loaded
            .term.extensions=(truecolor)
            print -r -- ${{(%):-'%F{{#f00}}'}}"#
        ),
        0,
        concat!(
            "\x1b[38;2;255;0;0m\n0\n",
            "\x1b[31m\n0\n",
            "\x1b[38;5;196m\x1b[48;5;46m\n1\n",
            "\x1b[38;2;255;0;0m\n",
        ),
    );
}

#[test]
fn terminfo_parameter_gives_flags_and_numbers() {
    // Legacy magic, one flag short of am's neighbours, 14 numbers, no strings.
    let mut entry = Vec::new();
    for v in [0x11au16, 3, 2, 14, 0, 0] {
        entry.extend(v.to_le_bytes());
    }
    entry.extend(b"qq\0\0\x01\0");
    for i in 0..14u16 {
        entry.extend(if i == 13 { 88u16 } else { 0xffff }.to_le_bytes());
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("q")).unwrap();
    std::fs::write(dir.path().join("q").join("qq"), entry).unwrap();
    let root = dir.path().to_string_lossy().replace('\\', "/");
    let (_, out, err) = eval(&format!(
        "zmodload zsh/terminfo; export TERMINFO='{root}' TERM=qq; \
         print $terminfo[colors] $((terminfo[colors]+1)) $terminfo[am] $terminfo[bw] \
         $terminfo[lines] ${{+terminfo[it]}} ${{+terminfo[clear]}} ${{terminfo[(I)colo*]}}; \
         echoti colors; echoti am; echoti it; print $?; \
         TERM=qr; print ${{+terminfo[colors]}}; echoti colors; print $?"
    ));
    assert_eq!(out, "88 89 yes no 24 0 0 colors\n88\nyes\n1\n0\n1\n");
    assert_eq!(err, "zsh:echoti:1: no such terminfo capability: it\n");
}

#[cfg(windows)]
#[test]
fn terminfo_describes_the_console_without_a_database() {
    let (_, out, err) = eval(
        "unset TERMINFO TERMINFO_DIRS TERM; zmodload zsh/terminfo; \
         print $terminfo[colors] $terminfo[am] ${(V)terminfo[kRIT5]}; \
         TERM=xterm; print $terminfo[colors]; TERM=dumb; print $#terminfo; \
         TERM=; print $#terminfo",
    );
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("256 yes ^[[1;5C\n8\n0\n0\n", "")
    );
}

#[test]
fn diagnostic_tables_and_patterns() {
    let (_, out, err) =
        eval("zmodload zsh/debug; alias probe=yes; hashinfo; mem -v; patdebug 'a*' '[a-z]?'");
    assert!(err.is_empty(), "{err}");
    for label in [
        "aliases:",
        "Runtime:",
        "functions:",
        "a*:",
        "Star",
        "Class",
        "Any",
    ] {
        assert!(out.contains(label), "{out}");
    }
}

#[test]
fn compctl_selects_multiple_special_rules() {
    expect(
        "compctl -T -k colors; compctl -D -f; compctl -C -c; compctl -LCDT; compctl -f",
        0,
        "compctl -C -c\ncompctl -D -f\ncompctl -T -k colors\nDEFAULT -f\n",
    );
}

#[test]
fn zselect_pipe_poll_timeout_and_results() {
    let mut p = prompt(None);
    let (read, write) = platform::pipe().unwrap();
    p.fds.insert(6, Some(Arc::new(read)));
    p.fds.insert(7, Some(Arc::new(write)));
    let start = std::time::Instant::now();
    assert_eq!(
        p.eval("zmodload zsh/zselect zsh/system; reply=(old); zselect -t 2 6"),
        1
    );
    assert!(start.elapsed() >= std::time::Duration::from_millis(20));
    assert_eq!(
        p.eval("zselect -w 7 -r 6 -a hits -t 0 && print -- $reply $hits"),
        0
    );
    assert_eq!(p.take_out(), "old -w 7\n");
    platform::file(&p.fds, 7).unwrap().write_all(b"x").unwrap();
    assert_eq!(
        p.eval("zselect -A ready -t 0 -r 6 -e 6 -w 7 && print $ready[6] $ready[7]"),
        0
    );
    assert_eq!(p.take_out(), "r w\n");
    assert_eq!(
        p.eval("zselect -t 0 6 && sysread -s 1 -i 6 byte && print -- $reply $byte"),
        0
    );
    assert_eq!(p.take_out(), "-r 6 x\n");
}
#[test]
fn zsystem_lock_exclusion_and_release() {
    let start = std::time::Instant::now();
    expect(
        r#"
 zmodload zsh/system
 : > lock
 zsystem supports flock && zsystem flock -t 0 -f fd lock || exit 3
 zsystem flock -r -t 0.02 lock
 print $?
 zsystem flock -u $fd || exit 4
 zsystem flock -r -t 0 -f a lock && zsystem flock -r -t 0 -f b lock || exit 5
 zsystem flock -t 0 lock
 print $?
 exec {a}<&-
 zsystem flock -u $b && zsystem flock -t 0 lock || exit 6
 zsystem supports missing
 "#,
        1,
        "2\n2\n",
    );
    assert!(start.elapsed() >= std::time::Duration::from_millis(20));
}
#[test]
fn zsystem_errors_and_parameters() {
    expect(
        "zmodload zsh/system; sysopen -r -u fd missing 2>/dev/null; syserror -e saved; syserror -e a ENOENT; syserror -p pre -e b 2; [[ -n $a && $saved = $a && $b = pre$a && $sysparams[pid] -gt 0 && $sysparams[ppid] -gt 0 ]] && print $errnos[2]; syserror EUNKNOWN",
        2,
        "ENOENT\n",
    );
}
#[test]
fn example_parameters_and_conditions() {
    expect(
        "zmodload zsh/example; exint=7; exstr=old; exarr=(a b); example -sf one two; [[ ex -ex ample && -len abc 3 ]] && print $exint $exstr $exarr",
        0,
        "Options: fs\nArguments: one two\nName: example\n\nInteger Parameter: 7\nString Parameter: old\nArray Parameter: a b\n2 one one two\n",
    );
}

#[test]
fn b07_reset_modes_and_nested_return() {
    for (mode, defaults) in [
        ("sh", "off on off off on"),
        ("ksh", "off on on off off"),
        ("csh", "on off off on off"),
        ("zsh", "on off off off off"),
    ] {
        expect(
            &format!(
                r#"
 setopt extendedglob
 unsetopt beep
 inner() {{ emulate -LR {mode}; emulate
 print "${{options[banghist]}} ${{options[shwordsplit]}} ${{options[kshglob]}} ${{options[cshnullglob]}} ${{options[bsdecho]}}"
 [[ -o beep && ! -o extendedglob && -o localoptions && -o localpatterns && -o localtraps ]] && print local
 return 7 }}
 outer() {{ emulate -L sh; setopt nullglob; inner; print $?; emulate
 [[ -o nullglob && ! -o beep ]] && print outer }}
 outer
 emulate
 [[ -o extendedglob && ! -o beep && ! -o nullglob ]] && print restored
 "#
            ),
            0,
            &format!("{mode}\n{defaults}\nlocal\n7\nsh\nouter\nzsh\nrestored\n"),
        );
    }
}

#[test]
fn b07_pattern_scope_and_reset() {
    for mode in ["sh", "zsh", "csh", "ksh"] {
        expect(
            &format!(
                r#"
 disable -p '?'
 f() {{ emulate -LR {mode}; [[ az = a? ]] && print reset; disable -p '*' }}
 f
 [[ az != a? && abc = a* ]] && print restored
 emulate -R {mode}
 [[ ax = a? ]] && print global
 "#
            ),
            0,
            "reset\nrestored\nglobal\n",
        );
    }
}

#[test]
fn toggle_matching_categories() {
    expect(
        r#"
 disable -m 'ec?o' 'absent*'
 print $?
 disable -m
 enable -m 'ec*'
 echo restored
 alias aa=print ab=echo
 alias -g ac=word
 disable -a -m 'a[ac]'
 disable -am
 enable -ma 'a*'
 eval 'aa ac'
 demo() { print function; }
 disable -fm 'dem*'
 whence -w demo
 enable -mf 'd?mo'
 demo
 disable -rm 'rep*'
 disable -rm
 enable -mr 'rep*'
 whence -w repeat
 disable -pm '?'
 disable -pm
 enable -mp '?'
 disable -p
 "#,
        0,
        "0\necho\nrestored\naa=print\nac=word\nword\ndemo: none\nfunction\nrepeat\nrepeat: reserved\n'?'\n",
    );
}

#[test]
fn toggle_matching_status() {
    for command in ["enable", "disable"] {
        for flags in ["-m", "-am", "-fm", "-rm", "-sm"] {
            expect(&format!("{command} {flags} 'absent*'"), 1, "");
        }
    }
    expect("alias one=print; disable -am 'o*'; disable -am 'o*'", 0, "");
    expect("enable -m 'ec*'", 0, "");
    let (status, out, err) = eval("disable -m '[a' 'ec?o'; print $?; disable -m");
    assert_eq!(status.last, 0);
    assert_eq!(out, "1\necho\n");
    assert_eq!(err, "zsh:disable:1: bad pattern : [a\n");
    let (status, _, err) = eval("enable -s missing");
    assert_eq!(status.last, 1);
    assert_eq!(err, "zsh:enable:1: no such hash table element: missing\n");
}

#[test]
fn toggle_suffix_lookup_and_listing() {
    expect(
        r#"
 note.txt() { print fallback; }
 alias txt=regular
 alias -s txt='print open' md=echo
 eval 'note.txt'
 disable -s txt
 eval 'note.txt'
 alias -s txt
 print $?
 alias txt
 disable -sm
 enable -sm
 enable -ms 't?t'
 eval 'note.txt'
 disable -sm '*'
 disable -s
 enable -s txt
 eval 'note.txt'
 alias -s md=print
 disable -s
 alias -s md
 "#,
        0,
        "open note.txt\nfallback\n1\ntxt=regular\ntxt='print open'\nmd=echo\nopen note.txt\nmd=echo\ntxt='print open'\nopen note.txt\nmd=print\n",
    );
}

#[test]
fn toggle_lookup_and_dispatch() {
    expect_script(
        r#"
 path=()
 whence -w print
 disable print
 whence -w print
 enable print
 whence -w print
 print back
 alias zebra='print striped'
 whence -w zebra
 zebra
 disable -a zebra
 whence -w zebra
 enable -a zebra
 zebra
 echo() { print wrapped; }
 echo hi
 disable -f echo
 whence -w echo
 echo hi
 enable -f echo
 echo again
 whence -w repeat
 disable -r repeat
 whence -w repeat
 eval 'repeat() { print ordinary; }; repeat'
 enable -r repeat
 eval 'repeat 2 print keyword'
 "#,
        0,
        "print: builtin\nprint: none\nprint: builtin\nback\nzebra: alias\nstriped\nzebra: none\nstriped\nwrapped\necho: builtin\nhi\nwrapped\nrepeat: reserved\nrepeat: none\nordinary\nkeyword\nkeyword\n",
    );
}

#[test]
fn toggle_pattern_operators() {
    for (op, subject, pat) in [
        ("*", "axxx", "a*"),
        ("?", "ab", "a?"),
        ("[", "ac", "a[bc]"),
        ("#", "aaa", "a#"),
        ("<", "12", "<1-20>"),
    ] {
        expect(
            &format!(
                r#"setopt extendedglob
 [[ {subject} = {pat} ]] && print before
 disable -p '{op}'
 [[ {subject} != {pat} && '{pat}' = {pat} ]] && print literal
 print {pat}
 enable -p '{op}'
 [[ {subject} = {pat} ]] && print after"#
            ),
            0,
            &format!("before\nliteral\n{pat}\nafter\n"),
        );
    }
}

#[test]
fn b07_parser_defaults_follow_local_mode() {
    let (status, out, err) = eval(
        r#"
 f() { emulate -LR sh; eval 'repeat 2 print inside' || print rejected; }
 f
 eval 'repeat 2 print outside'
 "#,
    );
    assert_eq!(status.last, 0);
    assert_eq!(out, "rejected\noutside\noutside\n", "{err}");
}

#[test]
fn b07_positive_option_names_and_scoped_patterns() {
    expect(
        r#"
 setopt norcs
 disable -p '*'
 emulate -R csh -c 'print ${options[rcs]} ${options[unset]}; [[ abc = a* ]] && print reset'
 print ${options[rcs]} ${options[unset]}
 [[ abc != a* ]] && print restored
 "#,
        0,
        "on off\nreset\noff on\nrestored\n",
    );
}
#[test]
fn toggle_builtin_dispatch_and_parameter() {
    for name in ["echo", "print"] {
        let (status, out, err) = eval(&format!(
            r#"
 builtin {name} before
 disable {name}
 print_state=${{+builtins[{name}]}}
 builtin {name} hidden
 enable {name}
 builtin {name} after $print_state ${{+builtins[{name}]}}
 "#
        ));
        assert_eq!(status.last, 0);
        assert_eq!(out, "before\nafter 0 1\n");
        assert!(err.contains("no such builtin"), "{err}");
    }
}

#[test]
fn toggle_redefinition_replaces_disabled_entries() {
    expect_script(
        r#"
 alias old='print stale'
 work() { print stale; }
 disable -a old
 disable -f work
 disable -a
 disable -f
 alias old='print new'
 work() { print changed; }
 disable -a
 disable -f
 old
 work
 "#,
        0,
        "old='print stale'\nwork () {\n\tprint stale\n}\nnew\nchanged\n",
    );
}

#[test]
fn b07_sticky_patterns_and_incompatible_scope() {
    expect(
        r#"
 emulate zsh -c 'probe() { [[ leaf = l* ]] && print sticky; disable -p "?"; }'
 disable -p '*'
 probe
 [[ leaf != l* && leaf = lea? ]] && print caller
 "#,
        0,
        "sticky\ncaller\n",
    );
    let (status, out, _) = eval("emulate -L sh -c 'print invalid'");
    assert_ne!(status.last, 0);
    assert!(out.is_empty());
}

#[test]
fn nested_exit_traps_keep_status_and_restore_the_outer_handler() {
    for (script, expected, output) in [
        (
            "f() { trap 'echo f-exit' EXIT; g; echo f-end st=$? }; g() { trap 'echo g-exit' EXIT; return 3 }; f; echo st=$?",
            0,
            "g-exit\nf-end st=3\nf-exit\nst=0\n",
        ),
        (
            "g() { trap 'echo g-exit' EXIT; return 7 }; g; echo st=$?",
            0,
            "g-exit\nst=7\n",
        ),
        (
            "trap 'echo top' EXIT; f() { trap 'echo inner' EXIT; echo body }; f; echo after",
            0,
            "body\ninner\nafter\ntop\n",
        ),
        (
            "trap 'echo top' EXIT; f() { g; echo f-end }; g() { trap 'echo g-exit' EXIT }; f; f",
            0,
            "g-exit\nf-end\ng-exit\nf-end\ntop\n",
        ),
        (
            "f() { trap 'echo f-exit' EXIT; trap 'echo usr1' USR1; kill -USR1 $$; echo body }; f; trap",
            0,
            "usr1\nbody\nf-exit\ntrap -- 'echo usr1' USR1\n",
        ),
        (
            "trap 'echo outer-usr1' USR1; f() { setopt localtraps; trap 'echo f-exit' EXIT; trap 'echo inner-usr1' USR1; kill -USR1 $$ }; f; kill -USR1 $$",
            0,
            "inner-usr1\nf-exit\nouter-usr1\n",
        ),
        (
            "f() { trap 'echo f-exit st=$?' EXIT; false }; f; echo st=$?",
            0,
            "f-exit st=1\nst=1\n",
        ),
    ] {
        let (status, out, err) = eval(script);
        assert_eq!(
            (status.last, out.as_str()),
            (expected, output),
            "{script}: {err}"
        );
    }
}

#[test]
fn d01_trace_records_hook_comparisons_and_array_assignment() {
    let dir = tempdir().unwrap();
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let (status, out, err) = eval_at(
        r#"zsh_directory_name() {
    [[ $1 = d ]] || return 1
    [[ $2 = */sub ]] || return 1
    reply=(leaf ${#2})
}
cd sub
PS4='%N:%i> '
setopt xtrace
print -P %~"#,
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert_eq!(out, "~[leaf]\n");
    assert!(err.contains("zsh_directory_name:1> [[ d = d ]]\n"), "{err}");
    let second = format!("zsh_directory_name:2> [[ {} = */sub ]]\n", shown(&sub));
    assert!(err.contains(&second), "{err}");
    assert!(err.contains("zsh_directory_name:3> reply=( leaf "), "{err}");
}

#[test]
fn assignment_trace_shows_the_rhs_without_unrelated_elements() {
    let (status, _, err) = eval("a=(old untouched)\nPS4='> '; setopt xtrace\na[1]=new\na+=(extra)");
    assert_eq!(status.last, 0);
    assert_eq!(err, "> a[1]=new \n> a+=( extra ) \n");
}

#[test]
fn condition_trace_shows_the_evaluated_expression_in_one_line() {
    // Expected from zsh 5.9 (E02xtrace "Trace for conditions" and probes):
    // only evaluated parts appear, quoted pattern text is backslashed.
    let (_, _, err) = eval(
        "PS4='> '; set -x\n[[ 'f o' == 'f x'* || 'b r' != 'z o' && 'sq s' < 'sw s' ]]\n[[ -e nx || ( -z '' && -t 3 ) ]]\n[[ a == b && c == c ]]\n[[ ! -n x ]]\n[[ x = \"a*\"$1 ]]\n[[ \"\" ]]\n[[ a < b && x =~ y ]]\nset +x",
    );
    assert_eq!(
        err,
        "> [[ 'f o' == f\\ x* || 'b r' != z\\ o && 'sq s' < 'sw s' ]]\n> [[ -e nx || -z '' && -t 3 ]]\n> [[ a == b ]]\n> [[ ! -n x ]]\n> [[ x = a\\* ]]\n> [[ -n '' ]]\n> [[ a < b && x -regex-match y ]]\n> set +x\n"
    );
}

#[test]
fn anonymous_function_call_is_traced_with_its_arguments() {
    // Expected from zsh 5.9.
    let (_, _, err) = eval("PS4='%N:%i> '; set -x\n() { : } a 'b c'\nset +x");
    assert_eq!(err, "zsh:2> '(anon)' a 'b c'\n(anon):0> :\nzsh:3> set +x\n");
}

#[test]
fn condition_trace_reports_the_line_of_a_unary_or_bare_word_test() {
    // Expected from zsh 5.9.
    let (_, _, err) = eval("PS4='%i> '; set -x\n:\n[[ -e nx ]]\n[[ x ]]");
    assert_eq!(err, "2> :\n3> [[ -e nx ]]\n4> [[ -n x ]]\n");
}

#[test]
fn redefining_a_function_keeps_tracing_only_from_inside_itself() {
    // Expected from zsh 5.9 (exec.c execfuncdef).
    let (_, out, err) = eval(
        "PS4='+%N> '; f(){:}; functions -T f; f(){ echo a }; f; functions -t f; f() { echo b }; f; g() { g() { echo in }; }; functions -T g; g; g",
    );
    assert_eq!(out, "a\nb\nin\n");
    assert_eq!(err, "+g> echo in\n");
}

#[test]
fn function_body_without_braces_keeps_the_callers_line() {
    // Expected from zsh 5.9: parse.c stores no line numbers for a body
    // without braces, so %i and LINENO stay at the caller's line.
    let (_, out, err) = eval(
        "PS4='+%N:%i> '\nf() g\ng() :\nfunctions -t f\nf\ng() { () : }\nf\nh() {\n  :\n  f\n  print $LINENO\n}\nh\nk() print $LINENO\nk",
    );
    assert_eq!(out, "3\n15\n");
    assert_eq!(
        err,
        "+f:5> g\n+g:5> :\n+f:7> g\n+g:0> '(anon)'\n+(anon):0> :\n+f:2> g\n+g:0> '(anon)'\n+(anon):0> :\n"
    );
}

#[test]
fn function_listing_quotes_unprintable_names_for_the_locale() {
    // Expected from zsh 5.9 (utils.c quotedzputs and nicechar).
    expect(
        "\u{30cc}() :\nLC_ALL=C which \u{30cc}\nLC_ALL=C.UTF-8 which \u{30cc}\neval \"\\$'q\\\\'t\\\\0'() :\"\nLC_ALL=C.UTF-8 functions $'q\\'t\\0'",
        0,
        "$'\\M-c\\M-\\C-C\\M-\\C-L' () {\n\t:\n}\n\u{30cc} () {\n\t:\n}\n$'q\\'t\\C-@' () {\n\t:\n}\n",
    );
}

#[test]
fn assignment_trace_shares_one_line_and_precedes_the_command() {
    // Expected from zsh 5.9: exec.c's addvars ends each assignment with a
    // space and a command after prefix assignments repeats the prompt.
    let (status, _, err) = eval("PS4='> '; setopt xtrace\nx=1 y=(p q)\nz=3 print -n");
    assert_eq!(status.last, 0);
    assert_eq!(err, "> x=1 y=( p q ) \n> z=3 > print -n\n");
}

#[test]
fn glob_subst_keeps_native_fpath_separators_for_the_compinit_file_count() {
    // compaudit counts `${^~fpath:/.}/^([^_]*|*~|*.zwc)(N)` and compinit
    // reuses its dump only when that count matches the dump's `#files:`.
    // A native Windows path lost its backslashes under GLOB_SUBST, the count
    // was 0 and every warm compinit rebuilt the dump.
    let (_dir, path) = long_tempdir();
    for name in ["_one", "_two", "plain", "_three.zwc"] {
        fs::write(path.join(name), ":").unwrap();
    }
    let mut env = platform::Environment::default();
    env.set("ZETA_NO_CACHE", "1".as_ref());
    env.set("FIXTURE_DIR", path.as_os_str());
    let state = runtime_from_environment("zsh", path, &[], env);
    let (status, out, err) = eval_in(
        "setopt extendedglob; fpath=($FIXTURE_DIR); a=( ${^~fpath:/.}/^([^_]*|*~|*.zwc)(N) ); print $#a",
        state,
    );
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "2\n", ""));
}
#[path = "shell_semantics.rs"]
mod shell_semantics;

#[test]
fn math_function_argument_counts_follow_the_declaration() {
    // A lone minimum also sets the maximum, zero included.
    let (_, out, err) =
        eval("z() { (( 7 )); }; functions -M z 0; print $(( z() )); print $(( z(1) ))");
    assert_eq!(out, "7\n", "{err}");
    assert!(err.contains("wrong number of arguments: z(1)"), "{err}");
    let (_, out, err) = eval(
        "two() { (( $1 * $2 )); }; functions -M two 1 2; print $(( two(3) )) $(( two(3,4) )); print $(( two() ))",
    );
    assert_eq!(out, "0 12\n", "{err}");
    assert!(err.contains("wrong number of arguments: two()"), "{err}");
    let (_, out, err) = eval(
        "any() { (( $# )); }; functions -M any 0 -1; print $(( any() )) $(( any(1,2,3,4,5) ))",
    );
    assert_eq!(out, "0 5\n", "{err}");
}

#[test]
fn user_math_functions_shadow_mathfunc_and_string_form_takes_raw_text() {
    expect(
        "sq() { (( 42 )); }; functions -M sqrt 1 1 sq; zmodload zsh/mathfunc; print $(( sqrt(4) )) $(( int(cbrt(27)) )); functions +M sqrt; print $(( sqrt(16) ))",
        0,
        "42 3\n4.\n",
    );
    expect(
        "len() { (( ${#1} )); }; functions -Ms len; print $(( len(a b, c) + 1 )) $(( len() ))",
        0,
        "7 0\n",
    );
}

#[test]
fn typeset_attrs_shadow_and_restore() {
    expect(
        r#"declare -i16 n=15; export n
        f() { local -F2 n=1.25; n+=2; typeset -p n
              float -E3 n; typeset -p n; }
        f; n+=1; typeset -p n; print $n"#,
        0,
        "typeset -F n=3.25\ntypeset -E n=3.25e+00\nexport -i16 n=16\n16#10\n",
    );
}

#[test]
fn alias_kinds_expand_global_words_introduced_by_regular_aliases() {
    expect(
        r#"alias -g G='; print second'; alias show='print first G'; eval 'show G end'; eval 'print "G" \G'"#,
        0,
        "first\nsecond\nsecond end\nG G\n",
    );
}

#[test]
fn typeset_attrs_remove_type_and_case() {
    expect(
        "float -F2 f=1; float -E3 e=2; typeset +F f; typeset +E e; typeset -l a=Hi; typeset +l a; f=one; e=two; print $f $e $a",
        0,
        "one two Hi\n",
    );
    expect(
        r#"integer n=3; typeset +i n; n=2+3
        typeset -lL4 a=Ab; typeset -uR4 b=Ab; typeset -Z4 c=12
        typeset -p n a b c; print "[$a][$b][$c]"
        typeset +u b; print "[$b]""#,
        0,
        "typeset n=2+3\ntypeset -L4 -l a=Ab\ntypeset -R4 -u b=Ab\ntypeset -Z4 c=12\n[ab  ][  AB][0012]\n[  Ab]\n",
    );
}

#[test]
fn alias_kinds_suffix_inserts_handler_only_before_command_words() {
    expect(
        r#"note.txt() { print fallback; }; .txt() { print hidden; }; alias -s txt='print -- open'; eval 'note.txt more; print note.txt; "note.txt"; .txt'"#,
        0,
        "open note.txt more\nnote.txt\nfallback\nhidden\n",
    );
}

#[test]
fn typeset_attrs_tie_uses_its_own_scope() {
    let (status, out, err) = eval("typeset -T LIST=a,b items ','; typeset -p");
    assert_eq!(status.last, 0, "{err}");
    assert!(
        out.lines()
            .any(|line| line == "typeset -T LIST items=( a b ) ,")
    );
    expect(
        "typeset -T LIST=a,b items ','; f() { local items=other; typeset -p LIST; }; f; typeset -p items",
        0,
        // The zsh 5.9.999 fork lists the local partner's value here.
        "typeset -g -T LIST items=other ,\ntypeset -aT LIST items=( a b ) ,\n",
    );
}

#[test]
fn alias_lookup_suffix_and_bulk_removal() {
    for (ext, handler) in [("log", "print -r"), ("data", "echo")] {
        expect(
            &format!(
                "alias -s {ext}='{handler}' other=cat; alias keep=print; \
                 type a.b.{ext}; type -w x.{ext}; which x.{ext}; whence x.{ext}; \
                 unalias -as; alias -s; type -w keep"
            ),
            0,
            &format!(
                "{ext} is a suffix alias for {handler}\n{ext}: suffix alias\n\
                 {ext}: suffix aliased to {handler}\n{handler}\nkeep: alias\n"
            ),
        );
    }
}

#[test]
fn alias_lookup_global_and_suffix_precedence() {
    expect(
        "alias -g wide=expanded; alias -s abc=print; alias file.abc=echo; \
         type -w wide file.abc; type -aw file.abc; type -w .abc",
        1,
        "wide: global alias\nfile.abc: alias\nfile.abc: alias\nabc: suffix alias\n.abc: none\n",
    );
}

#[test]
fn alias_kinds_remove_and_list_independent_tables() {
    expect(
        r#"alias -s txt=print; alias -g txt=expanded; alias -sL; unalias txt; alias -s txt; alias txt=regular; alias -g txt; print $?; unalias -s txt; alias txt; alias -s txt; print $?"#,
        0,
        "alias -s txt=print\ntxt=print\n0\ntxt=regular\n1\n",
    );
}

#[test]
fn typeset_attrs_readonly_status() {
    expect(
        "integer n=7; readonly n; export n; typeset -p n",
        0,
        "export -ir n=7\n",
    );
    for command in [
        "n=8",
        "unset n",
        "typeset +r n",
        "declare -a n",
        "typeset -F2 n",
    ] {
        let (status, _, err) = eval(&format!("readonly n=7; {command}"));
        assert_eq!(status.last, 1, "{command}");
        assert!(err.contains("read-only variable: n"), "{command}: {err}");
    }
}

#[test]
fn alias_kinds_global_self_reference_is_local_to_its_expansion() {
    expect(
        "alias -g G='one G'; alias show='print G'; eval 'show G'",
        0,
        "one G one G\n",
    );
}

#[test]
fn alias_kinds_worker_restores_suffix_and_global_with_same_name() {
    let dir = tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    session
        .shell
        .evaluate(b"alias -s txt=print; alias -g txt=word", "parent", &fds)
        .unwrap();
    let mut preamble = session.shell.worker_source(&mut Vec::new()).unwrap();
    preamble.extend(b"alias -s txt; unalias -s txt; eval 'print txt'; alias -s txt; print $?");
    let (status, out, err) = eval_at(std::str::from_utf8(&preamble).unwrap(), dir.path());
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "txt=print\nword\n1\n", "")
    );
}

#[test]
fn system_io_open_copy_seek_and_eof() {
    expect(
        r#"
zmodload zsh/system
sysopen -w -m 0600 -o cloexec,excl,creat,truncate,nofollow -u fd data
print $?
syswrite -c n -o $fd abcdef; print $? $n
sysopen -a -u 7 data; syswrite -o 7 gh; print $?
sysopen -r -u 6 data
sysseek -u 6 -w start 1; print $?
sysread -c n -t 0 -s 2 -i 6 v; print $? $n $v
sysseek -u 6 -w current 1; print $?
sysread -i 6 -o 7 -s 2 -c n v; print $? $n $v
sysseek -u 6 -w end -2; print $?
sysread -i 6 v; print $? $v
sysread -i 6 -c n v; print $? $n x${v}x
"#,
        0,
        "0\n0 6\n0\n0\n0 2 bc\n0\n0 2 bc\n0\n0 ef\n5 0 xx\n",
    );
}

#[test]
fn system_io_errors_preserve_unwritten_data() {
    expect(
        r#"
zmodload zsh/system
sysread -i 8 x y 2>/dev/null; print $?
v=old; n=99; sysread -i 8 -c n v; print $? $n $v
print -rn hello > data
sysopen -r -u 6 data
sysread -i 6 -o 6 -c n v; print $? $n $v
syswrite -o 6 -c n hi; print $? $n
sysopen -w -o excl,creat -u 7 data 2>/dev/null; print $?
syserror -p pre -e a EEXIST; syserror -e b 17; [[ $a = pre$b ]] && print $errnos[17]
syserror -e a EUNKNOWN; print $?
sysopen -w -o truncate -u 7 data
sysread -t 0 -i 6 -c n v; print $? $n x${v}x
"#,
        0,
        "1\n2 -1 old\n3 5 hello\n2 0\n2\nEEXIST\n2\n5 0 xx\n",
    );
}

#[test]
fn system_io_timeout_leaves_variables_alone() {
    let mut p = prompt(None);
    let (read, _writer) = platform::pipe().unwrap();
    p.fds.insert(9, Some(Arc::new(read)));
    assert_eq!(
        p.eval("zmodload zsh/system; v=old; n=99; sysread -i 9 -c n -t 0 v; print $? $n $v"),
        0
    );
    assert_eq!(p.take_out(), "4 99 old\n");
}

#[test]
fn system_io_datetime_reverse_and_nanoseconds() {
    expect(
        r#"
zmodload zsh/datetime
export TZ=UTC
strftime -s a '%N' 1 12345; print $? $a
strftime -r -s a '%F %T' '2000-02-29 01:02:03'; print $? $a
strftime -r '%Y-%m-%d' 1970-01-02
strftime -r '%F' 1969-12-31
strftime -r '%F' invalid 2>/dev/null; print $?
"#,
        0,
        "0 000012345\n0 951786123\n86400\n-86400\n1\n",
    );
}

#[test]
fn system_io_attached_options_and_errno() {
    expect(
        r#"
zmodload zsh/system zsh/datetime
sysopen -w -o creat -m 600 -u 7 data; syswrite -o7 -cn abc; print $? $n
sysopen -r -u6 data; sysread -i6 -s1 -cn v; print $? $n $v
sysseek -u6 -wend -- -1; sysread -i6 v; print $? $v
sysread -i6 -o7 -cn v; print $? $n $v
sysseek -u6 -w start -1; print $?
sysread -i8 v; syserror -e a; syserror -e b EBADF; [[ $a = $b ]] && print $errnos[9]
syserror -e a EWOULDBLOCK; print $?
syserror -ep -pmsg ENOENT; syserror -e b 2; [[ $p = msg$b ]] && print $errnos[2]
export TZ=UTC
strftime -rs a '%F' 1970-01-02; print $? $a
"#,
        0,
        "0 3\n0 1 a\n0 c\n5 0 c\n2\nEBADF\n2\nENOENT\n0 86400\n",
    );
}

#[cfg(unix)]
#[test]
fn system_io_nofollow_protects_target() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempdir().unwrap();
    symlink("data", dir.path().join("link")).unwrap();
    let (status, out, err) = eval_at(
        "zmodload zsh/system; sysopen -w -o creat -m 600 -u 7 data; syswrite -o7 abc; sysopen -w -o nofollow,truncate -u 9 link 2>/dev/null; print $?",
        dir.path(),
    );
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "2\n", ""));
    let path = dir.path().join("data");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read(path).unwrap(), b"abc");
}

#[test]
fn system_io_creation_access_and_default_reply() {
    expect(
        r#"
zmodload zsh/system
sysopen -w -u 5 missing 2>/dev/null; print $?
sysopen -r -o creat -u 5 other; print $?; syswrite -o5 hey; print $?
sysread -i5 -c n v; print $? $n
sysopen -w -o excl -u 4 missing; print $?
sysread -i4 -c n v; print $? $n
sysopen -w -o creat -u 7 data; syswrite -o7 abc; sysopen -r -u 6 data
REPLY=old; sysread -i 6 -o 8 -c n; print $? $n $REPLY
sysseek -u6 0; sysread -i6; print $? $REPLY
"#,
        0,
        "2\n0\n2\n5 0\n0\n2 -1\n3 3 old\n0 abc\n",
    );
}

#[test]
fn option_ids_resolve_at_compile_time_and_match_string_lookups() {
    const FIRST: builtins::OptionId = opt!("aliases");
    const EXTENDED: builtins::OptionId = opt!("extendedglob");
    const INTERACTIVE: builtins::OptionId = opt!("interactive");
    const LAST: builtins::OptionId = opt!("zle");

    assert_eq!(builtins::OPTION_NAMES[FIRST.index()], "aliases");
    assert_eq!(builtins::OPTION_NAMES[EXTENDED.index()], "extendedglob");
    assert_eq!(builtins::OPTION_NAMES[INTERACTIVE.index()], "interactive");
    assert_eq!(LAST.index(), builtins::OPTION_NAMES.len() - 1);
    assert_eq!(builtins::OPTION_NAMES[LAST.index()], "zle");

    let mut opts = builtins::ShellOptions::default();
    for (i, &name) in builtins::OPTION_NAMES.iter().enumerate() {
        let id = builtins::OptionId::from_name(name);
        assert_eq!(id.index(), i, "{name}");
        assert_eq!(id, builtins::OptionId::from_index(i), "{name}");
        assert!(!opts.contains_id(id), "{name}");
        assert!(!opts.contains(name), "{name}");

        assert!(opts.insert_id(id), "{name}");
        assert!(!opts.insert_id(id), "{name}");
        assert!(opts.contains_id(id), "{name}");
        assert!(opts.contains(name), "{name}");

        assert!(opts.remove_id(id), "{name}");
        assert!(!opts.remove_id(id), "{name}");
        assert!(!opts.contains_id(id), "{name}");
        assert!(!opts.contains(name), "{name}");

        assert!(opts.insert(name), "{name}");
        assert!(opts.contains_id(id), "{name}");
        assert!(opts.remove(name), "{name}");
        assert!(!opts.contains_id(id), "{name}");
    }

    assert!(!opts.contains("notanoption"));
    assert!(!opts.insert("notanoption"));
    assert!(!opts.remove("notanoption"));
    expect(
        "setopt EXTENDED_GLOB; [[ -o extended_glob && ! -o NO_EXTENDED_GLOB ]] && print $options[extendedglob]; unsetopt extendedglob; [[ -o noextendedglob ]] && print $options[extendedglob]",
        0,
        "on\noff\n",
    );
}

#[test]
#[should_panic(expected = "unknown shell option")]
fn unknown_option_id_panics_for_compile_time_rejection() {
    let _ = builtins::OptionId::from_name(std::hint::black_box("not_a_real_option"));
}

#[test]
fn release_profile_enables_fat_lto_and_keeps_unwinding() {
    let manifest = include_str!("../../Cargo.toml");
    let (_, tail) = manifest
        .split_once("[profile.release]")
        .expect("workspace Cargo.toml must define [profile.release]");
    let section = tail
        .lines()
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .collect::<Vec<_>>();
    assert!(section.iter().any(|line| line.trim() == r#"lto = "fat""#));
    assert!(
        section
            .iter()
            .any(|line| line.trim() == "codegen-units = 1")
    );
    assert!(
        !section
            .iter()
            .any(|line| line.trim() == r#"panic = "abort""#)
    );
}

#[test]
fn zmodload_listings_autoloads_selective_features_and_errors_stay_exact() {
    expect(
        "zmodload zsh/zutil zsh/datetime; zmodload; zmodload -L",
        0,
        concat!(
            "zsh/datetime\n",
            "zsh/main\n",
            "zsh/zutil\n",
            "zmodload zsh/datetime\n",
            "zmodload zsh/main\n",
            "zmodload zsh/zutil\n",
        ),
    );
    expect(
        r#"zmodload -F zsh/datetime +p:EPOCHSECONDS +b:strftime
        zmodload -lF zsh/datetime
        zmodload -LF zsh/datetime
        zmodload -lF -P feats zsh/datetime
        print -l -- $feats
        zmodload zsh/terminfo
        zmodload -lF zsh/terminfo
        zmodload -LF zsh/terminfo"#,
        0,
        concat!(
            "+b:strftime\n",
            "+p:EPOCHSECONDS\n",
            "-p:EPOCHREALTIME\n",
            "-p:epochtime\n",
            "zmodload -F zsh/datetime b:strftime p:EPOCHSECONDS\n",
            "+b:strftime\n",
            "+p:EPOCHSECONDS\n",
            "-p:EPOCHREALTIME\n",
            "-p:epochtime\n",
            "+b:echoti\n",
            "+p:terminfo\n",
            "zmodload -F zsh/terminfo b:echoti p:terminfo\n",
        ),
    );
    expect(
        r#"zmodload -ac
        zmodload -acL
        zmodload -af
        zmodload -af zsh/mathfunc sin
        zmodload -af
        zmodload -afL
        print $(( sin(0) ))
        zmodload -af"#,
        0,
        concat!(
            "post after (zsh/complete)\n",
            "post between (zsh/complete)\n",
            "post prefix (zsh/complete)\n",
            "post suffix (zsh/complete)\n",
            "zmodload -ac zsh/complete after\n",
            "zmodload -ac zsh/complete between\n",
            "zmodload -ac zsh/complete prefix\n",
            "zmodload -ac zsh/complete suffix\n",
            "sin (zsh/mathfunc)\n",
            "zmodload -af zsh/mathfunc sin\n",
            "0.\n",
        ),
    );
    expect(
        r#"zmodload -F zsh/parameter p:options
        zmodload -F zsh/parameter -p:options
        print ${+options}
        zmodload -F zsh/parameter +p:options
        print ${+options}
        zmodload zsh/datetime
        EPOCHSECONDS=kept
        zmodload -u zsh/datetime
        print $EPOCHSECONDS
        unset EPOCHSECONDS
        print ${+EPOCHSECONDS}
        zmodload -ui zsh/datetime
        print ${+EPOCHSECONDS}"#,
        0,
        "0\n1\nkept\n0\n0\n",
    );
    expect(
        r#"zmodload -ab zsh/stat zstat
        whence -w zstat
        print ${builtins[zstat]} ${builtins[print]} ${modules[zsh/main]}
        zmodload -au zstat
        whence -w zstat
        zmodload -aui zstat
        print $?"#,
        0,
        "zstat: builtin\nundefined defined loaded\nzstat: none\n0\n",
    );
    expect("builtin echo ok", 0, "ok\n");
    for (script, want_code, want_err) in [
        ("builtin missing_cmd", 1, "no such builtin: missing_cmd"),
        (
            "zmodload -F zsh/datetime -b:strftime; builtin strftime",
            1,
            "no such builtin: strftime",
        ),
        ("enable bad", 1, "no such hash table element: bad"),
        (
            "zmodload -ab custom/mod fake_cmd; fake_cmd",
            1,
            "failed to load module: custom/mod",
        ),
        (
            "zmodload no/such/mod",
            1,
            "failed to load module: no/such/mod",
        ),
        ("zmodload -u no/such/mod", 1, "no such module no/such/mod"),
        (
            "zmodload -au missing_autoload",
            1,
            "missing_autoload: no such builtin",
        ),
        ("zmodload -Z", 1, "bad option: -Z"),
        ("zmodload -F", 1, "-F requires a module name"),
    ] {
        let (status, out, err) = eval(script);
        assert_eq!((status.last, out.as_str()), (want_code, ""), "{script}");
        assert!(err.contains(want_err), "{script}: {err}");
    }
    expect("zmodload -s no/such/mod", 1, "");
    expect("zmodload -sF zsh/datetime b:unknown", 1, "");
}

#[test]
fn userdirs_and_usergroups_show_the_system_accounts() {
    // zsh fills $userdirs in an interactive shell only.
    expect("print $#userdirs", 0, "0\n");
    let mut p = prompt(None);
    p.session.shell.options.insert_id(opt!("interactive"));
    let Some(Data::Association(homes)) = p.session.shell.get("userdirs") else {
        panic!("userdirs is an association");
    };
    assert_eq!(*homes.shared(), platform::user_homes());
    #[cfg(unix)]
    if let Some(user) = platform::id_name(platform::identity("UID"), false) {
        assert!(homes.contains_key(user.as_bytes()), "{user}");
    }
    for (name, home) in homes.iter() {
        assert_eq!(platform::user_home(name).as_ref(), Some(home));
    }
    #[cfg(not(windows))]
    {
        let Some(Data::Association(groups)) = p.session.shell.get("usergroups") else {
            panic!("usergroups is an association");
        };
        for (name, id) in groups.iter() {
            let id = String::from_utf8_lossy(id).into_owned();
            let known = platform::identity_name(name, true).map(|id| id.to_string());
            assert_eq!(known, Some(id));
        }
        let own = platform::id_name(platform::identity("EGID"), true);
        assert!(own.is_none_or(|own| groups.contains_key(own.as_bytes())));
    }
    #[cfg(windows)]
    {
        assert_eq!(
            homes.len(),
            usize::from(std::env::var_os("USERNAME").is_some())
        );
    }
}

#[cfg(windows)]
#[path = "tests/windows_modules.rs"]
mod windows_modules;

#[test]
fn restoring_one_binding_uses_scalar_storage_and_special_state() {
    let dir = tempfile::tempdir().unwrap();
    let fds = Descriptors::new();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let sh = &mut session.shell;
    sh.evaluate(b"export PATH=original; set -- one two", "test", &fds)
        .unwrap();
    let path = sh.snapshot("path");
    let argv = sh.snapshot("argv");
    sh.evaluate(b"PATH=other; set -- three", "test", &fds)
        .unwrap();
    sh.restore_one("path", path);
    sh.restore_one("argv", argv);
    assert_eq!(
        sh.environment.get("PATH"),
        Some(std::ffi::OsStr::new("original"))
    );
    assert_eq!(sh.get("path").unwrap().fields(), [b"original".to_vec()]);
    assert_eq!(sh.positional.as_slice(), [b"one".to_vec(), b"two".to_vec()]);
}

#[test]
fn posix_builtins_readonly_declares_globally_inside_functions() {
    expect(
        "setopt posixbuiltins typesettounset; () { readonly var; typeset -p var; }; typeset -p var",
        0,
        "typeset -g -r var\ntypeset -r var\n",
    );
    expect(
        "setopt posixbuiltins; f() { readonly v=1; }; f; print -r -- $v",
        0,
        "1\n",
    );
    expect(
        "f() { readonly v=1; typeset -p v; }; f; print -r -- ${v-unset}",
        0,
        "typeset -r v=1\nunset\n",
    );
}

#[test]
fn functions_parameter_assignment_defines_functions() {
    expect(
        "functions+=(a 'echo foo'); a; functions+=(b 'echo bar'); b; a",
        0,
        "foo\nbar\nfoo\n",
    );
    expect("functions[c]='print -r c $1'; c x", 0, "c x\n");
    expect(
        "f() { :; }; functions=(g 'print g'); g; print ${+functions[f]}",
        0,
        "g\n0\n",
    );
}

#[test]
fn condition_option_test_on_an_unknown_name_returns_three_and_warns() {
    // Expected from zsh 5.9 (C02cond "-o invalidoption").
    let (_, out, err) = eval(concat!(
        "(setopt posixbuiltins; [[ -o invalidoption ]]; echo set: $?)\n",
        "(unsetopt posixbuiltins; [[ -o invalidoption ]]; echo unset: $?)\n",
        "[[ -o invalidoption || -n nonempty ]]; echo \"in disjunction, true: $?\"\n",
        "[[ -o invalidoption || -z nonempty ]]; echo \"in disjunction, false: $?\"\n",
        "[[ ! -o invalidoption ]]; echo \"negated: $?\"\n",
        "[[ -o invalidoption && -n nonempty ]] || echo \"in conjunction: $?\"",
    ));
    assert_eq!(
        out,
        "set: 1\nunset: 3\nin disjunction, true: 0\nin disjunction, false: 1\nnegated: 3\nin conjunction: 3\n"
    );
    let lines: Vec<_> = err.lines().collect();
    assert_eq!(lines.len(), 5, "{err}");
    for (line, n) in lines.iter().zip(2..) {
        assert!(
            line.ends_with(&format!(":{n}: no such option: invalidoption")),
            "{err}"
        );
    }
}

#[test]
fn unknown_prefix_and_infix_conditions_return_two() {
    // Expected from zsh 5.9 (C02cond "Error message for unknown ... condition").
    // The error ends the list, so each runs in an eval of its own.
    let (_, out, err) = eval(
        "eval '[[ -fail badly ]]; echo no'; echo $?\neval '[[ really -fail badly ]]; echo no'; echo $?",
    );
    assert_eq!(out, "2\n2\n");
    assert_eq!(err.matches("unknown condition: -fail").count(), 2, "{err}");
}

#[test]
fn set_condition_checks_array_and_association_subscripts() {
    // Expected from zsh 5.9 (C02cond "-v cond with array/association").
    let (_, out, err) = eval(concat!(
        "arr=( 1 2 3 4 ) empty=()\n",
        "for s in arr 'arr[1,4]' 'arr[1]' 'arr[4]' 'arr[-4]' 'arr[(i)3]' 'arr[(i)x]' 'arr[0]' 'arr[5]' 'arr[-5]' 'arr[2][1]' 'arr[3]extra' empty 'empty[1]'; do\n",
        "  [[ -v $s ]]; print -n $?\ndone\necho\n",
        "typeset -A assoc=( key val num 4 )\n",
        "for s in assoc 'assoc[key]' 'assoc[(i)*]' 'assoc[(I)*]' 'assoc[x]' 'assoc[key][1]'; do\n",
        "  [[ -v $s ]]; print -n $?\ndone\necho",
    ));
    assert_eq!(err, "");
    assert_eq!(out, "00000011111101\n000011\n");
}

#[test]
fn test_builtin_reads_bang_before_and_or_as_a_string() {
    // Expected from zsh 5.9 (C02cond "test compatibility weirdness").
    let (_, out, _) = eval(concat!(
        "for w in '! -a !' '! -o !' '! -a' '! -o' '! -a ! -a !' '! = !' '! !' '= -a o' '! = -a o'; do\n",
        "  eval test $w; print -n $?\ndone",
    ));
    assert_eq!(out, "001100101");
}

#[test]
fn module_conditions_appear_in_the_condition_trace() {
    // Expected from zsh 5.9 (C02cond "module condition name untokenised in xtrace output").
    let (_, _, err) = eval(concat!(
        "zmodload zsh/example\n",
        "function -T { [[ -len foo 3 ]] }\n",
        "function -T { [[ ex -ex ample ]] }",
    ));
    assert_eq!(
        err,
        "+(anon):0> [[ -len foo 3 ]]\n+(anon):0> [[ ex -ex ample ]]\n"
    );
}

// Expected listings are zsh 5.9's own `which` output (text.c layout).
#[test]
fn function_listing_deparses_if_and_assignments() {
    expect(
        "crashme() {\n    if [[ $1 =~ ^http:* ]]\n    then\n      url=${1#*=}\n    fi\n  }\nwhich crashme",
        0,
        "crashme () {\n\tif [[ $1 =~ ^http:* ]]\n\tthen\n\t\turl=${1#*=} \n\tfi\n}\n",
    );
    expect(
        "g() { if a; b; then c; elif d; then e; f; else g; fi; if a; then; fi }; which g",
        0,
        "g () {\n\tif a\n\t\tb\n\tthen\n\t\tc\n\telif d\n\tthen\n\t\te\n\t\tf\n\telse\n\t\tg\n\tfi\n\tif a\n\tthen\n\t\t\n\tfi\n}\n",
    );
}

#[test]
fn function_listing_deparses_loops() {
    expect(
        "g() { while a; b; do c; done; until x; do y; done; for x; do :; done; for a b in 1 2; do :; done; for x (a b) :; for (( i=0 ; i<3 ; i++ )) { :; }; repeat 3 echo; select v in a; do a; b; done }; which g",
        0,
        "g () {\n\twhile a\n\t\tb\n\tdo\n\t\tc\n\tdone\n\tuntil x\n\tdo\n\t\ty\n\tdone\n\tfor x\n\tdo\n\t\t:\n\tdone\n\tfor a b in 1 2\n\tdo\n\t\t:\n\tdone\n\tfor x in a b\n\tdo\n\t\t:\n\tdone\n\tfor ((i=0 ; i<3 ; i++ )) do\n\t\t:\n\tdone\n\trepeat 3\n\tdo\n\t\techo\n\tdone\n\tselect v in a\n\tdo\n\ta\n\t\tb\n\tdone\n}\n",
    );
}

#[test]
fn function_listing_deparses_case() {
    expect(
        "g() { case $x in a|b) ;; (*) x; y;; c) z;| (d) case y in (b) c;; esac;& esac }; which g",
        0,
        "g () {\n\tcase $x in\n\t\t(a | b)  ;;\n\t\t(*) x\n\t\t\ty ;;\n\t\t(c) z ;|\n\t\t(d) case y in\n\t\t\t\t(b) c ;;\n\t\t\tesac ;&\n\tesac\n}\n",
    );
}

#[test]
fn function_listing_deparses_conditions_and_arithmetic() {
    expect(
        "g() { [[ ! -f x && ( a == b || c != d ) ]]; [[ a && b || c ]]; [[ a || ( b && c ) ]]; [[ ! ( a && b ) ]]; [[ ( a ) ]]; ((  y = 2  )) }; which g",
        0,
        "g () {\n\t[[ ! -f x && ( a == b || c != d ) ]]\n\t[[ ( -n a && -n b ) || -n c ]]\n\t[[ -n a || ( -n b && -n c ) ]]\n\t[[ ! ( -n a && -n b ) ]]\n\t[[ -n a ]]\n\t((  y = 2  ))\n}\n",
    );
}

#[test]
fn function_listing_deparses_redirections_and_here_documents() {
    expect(
        "g() { >f echo hi; a >| b >> c < d <> e 2>&- >&2 &> g &>> h <<< \"str\" 3<&0 2>&1; a 1>x; a 0<y; a >>& b; a >& b; { a; } 2>/dev/null; if a; then b; fi > out }; which g",
        0,
        "g () {\n\techo hi > f\n\ta >| b >> c < d <> e 2>&- >&2 &> g &>> h <<< \"str\" 3<&0 2>&1\n\ta > x\n\ta < y\n\ta &>> b\n\ta >&b\n\t{\n\t\ta\n\t} 2> /dev/null\n\tif a\n\tthen\n\t\tb\n\tfi > out\n}\n",
    );
    expect(
        "g() { cat <<-X; cat <<A <<\"B\"\n\ttab\n\tX\na\nA\nb\nB\nif cat <<Y; then\ny\nY\nfi\n}; which g",
        0,
        "g () {\n\tcat <<X\ntab\nX\n\tcat <<A <<\"B\"\na\nA\nb\nB\n\tif cat <<Y\ny\nY\n\tthen\n\t\t\n\tfi\n}\n",
    );
}

#[test]
fn function_listing_deparses_simple_commands_and_pipelines() {
    expect(
        "g() { local a=1 b; typeset c; x=1 y=(1\n2); x=1 cmd; a=1 local b=2; nocorrect ls; a |& b; a & b &! ; time { a; b }; ! { a }; (a; b) }; which g",
        0,
        "g () {\n\tlocal a=1 b \n\ttypeset c\n\tx=1 y=(1 2) \n\tx=1 cmd\n\ta=1 local b=2 \n\tls\n\ta 2>&1 | b\n\ta &\n\tb &|\n\ttime {\n\t\t\ta\n\t\t\tb\n\t\t}\n\t! {\n\t\ta\n\t}\n\t(\n\t\ta\n\t\tb\n\t)\n}\n",
    );
}

// Windows mapping of the Unix file-mode conditions. Every file is created in a private temp dir.
#[cfg(windows)]
#[test]
fn windows_owner_and_group_conditions_use_the_file_sids() {
    let dir = tempfile::tempdir().unwrap();
    let system = std::env::var("SYSTEMROOT").unwrap().replace('\\', "/");
    let (_, out, err) = eval_at(
        &format!(
            "zmodload zsh/files; : >mine; mkdir d\n\
             [[ -O mine ]]; echo -O mine $?; [[ -O d ]]; echo -O d $?; [[ -O missing ]]; echo -O missing $?\n\
             [[ -G mine ]]; echo -G mine $?; [[ -G d ]]; echo -G d $?; [[ -G missing ]]; echo -G missing $?\n\
             [[ -O {system}/System32/ntdll.dll ]]; echo -O system $?"
        ),
        dir.path(),
    );
    assert_eq!(
        out, "-O mine 0\n-O d 0\n-O missing 1\n-G mine 0\n-G d 0\n-G missing 1\n-O system 1\n",
        "{err}"
    );
}

#[cfg(windows)]
#[test]
fn windows_read_and_write_conditions_use_the_acl_and_read_only_attribute() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::write(p.join("ro"), "").unwrap();
    let mut perms = std::fs::metadata(p.join("ro")).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(p.join("ro"), perms).unwrap();
    // zsh/files chmod writes the mode as this file's own ACL.
    let (_, out, err) = eval_at(
        "zmodload zsh/files; : >rw; : >none; chmod 000 none\n\
         for f in rw ro none; do [[ -r $f ]]; r=$?; [[ -w $f ]]; echo $f $r $?; done",
        p,
    );
    platform::assert_windows_mode(&p.join("none"), 0);
    let _ = eval_at("zmodload zsh/files; chmod 600 none", p);
    let mut perms = std::fs::metadata(p.join("ro")).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(p.join("ro"), perms).unwrap();
    // An administrator may read and write it all the same, as root on Linux.
    let none = if platform::administrator() {
        "0 0"
    } else {
        "1 1"
    };
    assert_eq!(out, format!("rw 0 0\nro 0 1\nnone {none}\n"), "{err}");
}

#[cfg(windows)]
#[test]
fn windows_link_and_same_file_conditions() {
    let dir = tempfile::tempdir().unwrap();
    let (_, out, err) = eval_at(
        "zmodload zsh/files; : >a; : >b; mkdir d; ln a hard; ln -s a sym; ln -s d dsym\n\
         [[ -h sym && -h dsym && ! -h a && ! -h d && ! -h hard ]]; echo -h $?\n\
         [[ -L sym && -L dsym && ! -L a && ! -L d && ! -L hard ]]; echo -L $?\n\
         [[ sym -ef a && ! (sym -ef b) ]]; echo sym $?\n\
         [[ hard -ef a && ./hard -ef $PWD/a && ! (hard -ef b) && ! (a -ef missing) ]]; echo hard $?",
        dir.path(),
    );
    assert_eq!(out, "-h 0\n-L 0\nsym 0\nhard 0\n", "{err}");
}

// zsh exit_trap_posix. A POSIX_TRAPS EXIT trap belongs to the shell:
// a function neither hides nor runs it, LOCAL_TRAPS does not restore it, and
// a native function-local EXIT trap set over it gives it back afterwards.
#[test]
fn posix_exit_traps_outlive_the_function_that_sets_them() {
    expect(
        "setopt posixtraps localtraps; TRAPEXIT() { print first }; f1() { trap }; f2() { TRAPEXIT() { print second } }; f1; f2; f1",
        0,
        "TRAPEXIT () {\n\tprint first\n}\nTRAPEXIT () {\n\tprint second\n}\nsecond\n",
    );
    expect(
        "print begin; emulate sh -c 'spt() { trap \"print posix\" EXIT; }'; f() { trap 'print native' EXIT; print in f }; spt; f; print end",
        0,
        "begin\nin f\nnative\nend\nposix\n",
    );
    expect(
        "f() { trap 'print local' EXIT }; f; print after",
        0,
        "local\nafter\n",
    );
}

// zsh bin_set prints printoptionstates for a lone -o or +o.
#[test]
fn set_o_alone_lists_every_option_state() {
    let (status, out, err) = eval("emulate sh -c 'set -o'; set +o");
    assert_eq!(status.last, 0);
    assert!(err.is_empty(), "{err}");
    assert!(out.lines().any(|l| l == "noposixtraps          off"));
    assert!(out.lines().any(|l| l == "errexit               off"));
    assert!(out.lines().any(|l| l == "set +o noaliases"));
    assert!(out.lines().any(|l| l == "set +o allexport"));
}

// zsh exectry: the status an always construct ends with is not a new
// failure for ERR_EXIT or the ZERR trap; its lists already applied them.
#[test]
fn always_construct_status_does_not_trigger_errexit_again() {
    expect(
        "(setopt errexit; { false && true } always { print ALWAYS }; print OK); print $?",
        0,
        "ALWAYS\nOK\n0\n",
    );
    expect(
        "(trap 'print Trapped!' ERR; true && {false} always {true}); print $?",
        0,
        "Trapped!\n1\n",
    );
}

#[test]
fn d08_alias_scope_and_globals() {
    for (left, right) in [("$(", ")"), ("`", "`")] {
        for value in ["amber", "violet"] {
            expect(
                &format!(
                    "alias say='print outer'\nalias -g COLOR={value}\nprint \"{left}say COLOR{right}\"\nprint \"{left}alias say='print inner'; eval 'say COLOR'{right}\"\neval 'say COLOR'"
                ),
                0,
                &format!("outer {value}\ninner {value}\nouter {value}\n"),
            );
        }
    }
}

#[test]
fn d08_alias_boundaries() {
    for (source, want) in [
        (
            "alias guard='while {false}'\neval 'print pre$(guard :)post'",
            "prepost\n",
        ),
        (
            "alias wrap='print $('\neval 'print $(wrap print one); wrap print two))'",
            "one two\n",
        ),
        (
            "alias wrap='print $('\neval 'wrap wrap print nested))'",
            "nested\n",
        ),
        (
            "alias wrap='print $(' pair='print $(wrap'\neval 'pair print deep))'",
            "deep\n",
        ),
        (
            "alias -g WRAP='$('\neval 'print $(print WRAP print blue))'",
            "blue\n",
        ),
        (
            "alias -g STOP='red) tail'\neval 'print $(print start STOP; print done'",
            "start STOPred tail\ndone\n",
        ),
        (
            "alias wrap='print $('\neval 'print \"`wrap print shade)`\"'",
            "shade\n",
        ),
    ] {
        let (status, out, err) = eval(source);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, want, ""),
            "{source}"
        );
    }
}

#[test]
fn v04_module_parameter_refused_while_a_local_parameter_exists() {
    let (status, stdout, stderr) = eval(
        "fn() {\n  local EPOCHSECONDS=scrimf\n  zmodload zsh/datetime\n}\nfn; print $?; print ${+EPOCHSECONDS}\nzmodload -lF zsh/datetime\nzmodload -F zsh/datetime p:EPOCHSECONDS; zmodload -Fe zsh/datetime +p:EPOCHSECONDS; print $?\ng() {\n  local EPOCHREALTIME=x; zmodload -F zsh/datetime -p:EPOCHREALTIME\n  zmodload -F zsh/datetime +p:EPOCHREALTIME; print $? $EPOCHREALTIME\n}\ng",
    );
    assert_eq!(status.last, 0);
    assert_eq!(
        stdout,
        "2\n0\n+b:strftime\n-p:EPOCHSECONDS\n+p:EPOCHREALTIME\n+p:epochtime\n0\n2 x\n"
    );
    assert_eq!(
        stderr,
        "fn:2: Can't add module parameter `EPOCHSECONDS': local parameter exists\n\
         fn:zsh/datetime:2: error when adding parameter `EPOCHSECONDS'\n\
         g:2: Can't add module parameter `EPOCHREALTIME': local parameter exists\n\
         g:zsh/datetime:2: error when adding parameter `EPOCHREALTIME'\n"
    );
}

#[test]
fn quoting_flags_brace_expand_the_operand_and_q_leaves_its_syntax_active() {
    // zsh 5.9.999 D04parameter "regression: workers/54909".
    let dir = tempdir().unwrap();
    let (status, out, err) = eval_at(
        "path=(); print -r - ${(q):-=} ${(qq):-=} ${(qqq):-=} ${(qqqq):-=} ${(q+):-=} ${(q-):-=}
print -r - ${(q):-a = b}, ${(qq):-a = b}, ${(q-):-a = b}
print -r - ${(qq):-a= {b,c}*}, ${(qqq):-a= {b,c}*}, ${(qqqq):-a= {b,c}*}, ${(q+):-a= {b,c}*}, ${(q-):-a= {b,c}*}
print -r - ${(q):-a {b,c}} \"${(q):-=}\"
( print -r - ${(q):-=}a )
( print -r - ${(q+):-= } )
( print -r - ${(q+):-=a} )
( print -r - ${(q):-a= {b,c}*} )",
        dir.path(),
    );
    assert_eq!(status.last, 1);
    assert_eq!(
        out,
        "= '=' \"=\" $'=' '=' '='\n\
         a\\ =\\ b, 'a = b', 'a = b'\n\
         'a= b*' 'a= c*', \"a= b*\" \"a= c*\", $'a= b*' $'a= c*', 'a= b*' 'a= c*', 'a= b*' 'a= c*'\n\
         a\\ b a\\ c \\=\n"
    );
    let lines: Vec<_> = err.lines().collect();
    assert_eq!(lines.len(), 4, "{err}");
    assert!(lines[0].ends_with("a not found"), "{err}");
    assert!(lines[1].ends_with(":   not found"), "{err}");
    assert!(lines[2].ends_with("a not found"), "{err}");
    assert!(lines[3].ends_with("no matches found: a=\\ b*"), "{err}");
}

#[test]
fn quoting_flags_preserve_only_plain_q_globs_after_brace_expansion() {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join("b-one"), "").unwrap();
    std::fs::write(dir.path().join("c-one"), "").unwrap();

    let (status, out, err) = eval_at(
        "print -r -- ${(q):-{b,c}-*}\nprint -r -- ${(qq):-{b,c}-*}",
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(out, "b-one c-one\n'b-*' 'c-*'\n");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn eight_bit_ifs_bytes_split_separately_without_multibyte() {
    expect(
        "unsetopt multibyte; IFS=$'\\xc3\\xa9'; s=$'foo\\xc3bar\\xa9boo'; echo ${${=s}[2]}",
        0,
        "bar\n",
    );
    expect(
        "IFS=$'\\xc3\\xa9'; s=$'foo\\xc3\\xa9bar'; echo ${${=s}[2]}",
        0,
        "bar\n",
    );
}

#[test]
fn malformed_slice_length_reads_as_an_unknown_modifier() {
    let (status, out, err) = eval(": \"${foo:0:${\\\"}}\"");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert!(err.contains("unrecognized modifier `$'"), "{err}");
    expect("foo=abcd; print ${foo:1:2}", 0, "bc\n");
}

#[test]
fn capital_s_modifier_matches_patterns_and_ampersand_repeats_it() {
    expect(
        r#"s="string with spaces"
        print ${s:gs/[[:space:]]/ /}; print ${s:g&}
        print ${s:gS/[[:space:]]//}; print ${s:g&}
        t=aXbXc; print ${t:S/X/-/}; print ${t:&}; print ${t:gs/X/+/}:${t:g&}"#,
        0,
        "string with spaces\nstring with spaces\nstringwithspaces\nstringwithspaces\na-bXc\na-bXc\na+b+c:a+b+c\n",
    );
}

#[test]
fn hash_flag_math_errors_report_only_with_x() {
    let (status, out, err) = eval(": ${(#X):-@}");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (1, "", "zsh:1: bad math expression: invalid character: @\n")
    );
    expect(
        "echo a${(#):-@}z; printf 'a%sz\\n' ${(#):-@}",
        0,
        "az\naz\n",
    );
    let (status, _, err) = eval("a=( '1 +' '@' ); : ${(#X)a}");
    assert_eq!(
        (status.last, err.as_str()),
        (
            1,
            "zsh:1: bad math expression: operand expected at end of string\n"
        )
    );
    expect("a=( '1 +' '@' ); printf 'a%sz\\n' ${(#)a}", 0, "az\n");
}

// zsh 5.9.999 W02: `alias print='print X'` typed interactively, then
// `print a &` prints `X a` once. The job's text is the parent's expansion.
#[test]
fn background_job_text_is_not_alias_expanded_again() {
    for (mode, expands) in crate::jobs::WORKER_MODES {
        assert_eq!(
            crate::jobs::worker_expands_aliases(mode),
            expands,
            "mode {mode}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    for (reparse, want) in [(false, "X a\n"), (true, "X X a\n")] {
        let source = "print X a >>out";
        let script = zeta_parse::parse(source).unwrap();
        let mut state = new_runtime("zsh", dir.path().into(), &[]);
        state.aliases.insert(b"print".to_vec(), b"print X".to_vec());
        let status = crate::run_with(
            &script,
            source,
            "zsh",
            &mut state,
            Descriptors::new(),
            reparse,
        );
        assert_eq!(status.last, 0);
        let path = dir.path().join("out");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), want);
        std::fs::remove_file(path).unwrap();
    }
}

fn eval_stdin(source: &str) -> (Status, String, String) {
    let dir = tempdir().unwrap();
    let mut state = new_runtime("zsh", dir.path().to_owned(), &[]);
    state.options.insert_id(opt!("shinstdin"));
    eval_in(source, state)
}

#[test]
fn printexitvalue_reports_builtin_and_function_failures_on_stdin() {
    let (status, out, err) = eval_stdin(
        "setopt printexitvalue\nfalse 2>/dev/null\nprint A\nf() { false; true }\nf\ng() { return 4 }\ng\nif false; then :; fi\n! false\nx=$(false)\n(false)\n() { return 5 }\nfalse && true\nprint $?",
    );
    assert_eq!((status.last, out.as_str()), (0, "A\n1\n"));
    assert_eq!(
        err,
        "zsh: exit 4\nzsh: exit 1\nzsh: exit 1\nzsh: exit 5\nzsh: exit 1\n"
    );
    // Without SHINSTDIN (a script or -c string) nothing is reported.
    let (_, _, err) = eval("setopt printexitvalue; false; g() { return 2 }; g");
    assert_eq!(err, "");
    // The option is off inside a function body and back on after it.
    let (_, _, err) =
        eval_stdin("setopt printexitvalue; f() { [[ -o printexitvalue ]] }; f; print -u2 x; false");
    assert_eq!(err, "zsh: exit 1\nx\nzsh: exit 1\n");
}

#[test]
fn verbose_echoes_input_lines_as_they_are_read() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("srcd"), "print in\n").unwrap();
    let (status, out, err) = eval_script(
        "setopt verbose; print a\nprint b; print c\nif true\nthen print d\nfi\neval 'print e'\nf() { print g }\nf\n. ./srcd\n",
        dir.path(),
    );
    assert_eq!((status.last, out.as_str()), (0, "a\nb\nc\nd\ne\ng\nin\n"));
    assert_eq!(
        err,
        "print b; print c\nif true\nthen print d\nfi\neval 'print e'\nf() { print g }\nf\n. ./srcd\nprint in\n"
    );
    let (_, _, err) = eval_script("print x; print y\nunsetopt verbose", dir.path());
    assert_eq!(err, "");
}

#[test]
fn sourcetrace_reports_each_sourced_file() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("srcd"), "print in\n").unwrap();
    let (status, out, err) = eval_at(
        ". ./srcd; setopt sourcetrace; source ./srcd; f() { . ./srcd }; f; [[ ! -o xtrace ]]",
        dir.path(),
    );
    assert_eq!((status.last, out.as_str()), (0, "in\nin\nin\n"));
    assert_eq!(err, "+./srcd:1> <sourcetrace>\n+./srcd:1> <sourcetrace>\n");
}

#[test]
fn shnullcmd_runs_colon_for_a_bare_redirection() {
    let (status, out, err) = eval(
        "setopt shnullcmd; NULLCMD=cat; READNULLCMD=cat; print x >o2; <o2; print $?; >o1; print -r -- \"[$(<o1)]\"; unset NULLCMD; (>o3) 2>/dev/null; print $?",
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "0\n[]\n1\n", "")
    );
}

#[test]
fn warncreateglobal_warns_for_parameters_created_globally_in_functions() {
    let (status, out, err) = eval(
        "setopt warncreateglobal; f() { (y=1); a=1; local b=2; typeset -g c=3; d=(x); integer e=1; x=1; x=2; print $x }; f; g=1; () { an=1 }",
    );
    assert_eq!((status.last, out.as_str()), (0, "2\n"));
    assert_eq!(
        err,
        "f: scalar parameter a created globally in function f\nf: array parameter d created globally in function f\nf: scalar parameter x created globally in function f\n(anon): scalar parameter an created globally in function (anon)\n"
    );
}

#[test]
fn warncreateglobal_warns_for_read_for_and_arithmetic_creations() {
    let (status, out, err) = eval(
        "setopt warncreateglobal; f() { read r <<< x; read -A ra <<< \"x y\"; for i in 1; do :; done; for k v in 1 2; do :; done; (( n = 1 )); let m=2 q=3.5; (( n = 4 )); local l; read l <<< y; for l in 2; do :; done; (( l = 3 )) }; f; typeset -p n m",
    );
    assert_eq!(
        (status.last, out.as_str()),
        (0, "typeset -i n=4\ntypeset -i m=2\n")
    );
    assert_eq!(
        err,
        "f: scalar parameter r created globally in function f\nf: array parameter ra created globally in function f\nf: scalar parameter i created globally in function f\nf: scalar parameter k created globally in function f\nf: scalar parameter v created globally in function f\nf: numeric parameter n created globally in function f\nf: numeric parameter m created globally in function f\nf: numeric parameter q created globally in function f\n"
    );
}

#[test]
fn warnnestedvar_warns_for_parameters_set_in_enclosing_scopes() {
    let (status, _, err) = eval(
        "setopt warnnestedvar; f() { PATH=$PATH; IFS=x; REPLY=1; (g=1); g=1; local -a L; g() { L[1]=2; L+=(3) }; g }; g=0; f; () { g=4 }",
    );
    assert_eq!(status.last, 0);
    assert_eq!(
        err,
        "f: scalar parameter g set in enclosing scope in function f\nf: scalar parameter g set in enclosing scope in function f\ng: array parameter L set in enclosing scope in function g\n(anon): scalar parameter g set in enclosing scope in function (anon)\n"
    );
    let (status, _, err) = eval(
        "setopt warnnestedvar; g=1; a=(1); f() { g=2; local x=1; h; a[2]=3 }; h() { x=2; unset x; y=1; local g; g=5 }; f; typeset -A B; i() { B[x]=1; B=(a b); g+=1; integer n=1 }; i; j() { local w; k }; k() { w=1; (( w = 3 )); w=(x); read w <<<z; for w in 1; do :; done; typeset w=4 }; j",
    );
    assert_eq!(status.last, 0);
    assert_eq!(
        err,
        "f: scalar parameter g set in enclosing scope in function f\nh: scalar parameter x set in enclosing scope in function h\ni: array parameter B set in enclosing scope in function i\ni: scalar parameter g set in enclosing scope in function i\nk: scalar parameter w set in enclosing scope in function k\nk: numeric parameter w set in enclosing scope in function k\nk: array parameter w set in enclosing scope in function k\nk: scalar parameter w set in enclosing scope in function k\nk: scalar parameter w set in enclosing scope in function k\n"
    );
    let (status, out, err) = eval(
        "setopt warnnestedvar; g=1; n=3; a=(1); f() { typeset -g g=2; typeset -gi n; typeset -ga a=(2); export g=5; readonly g=6 }; f; echo done",
    );
    assert_eq!((status.last, out.as_str(), err.as_str()), (0, "done\n", ""));
}

#[test]
fn arithmetic_creates_fixed_point_floats() {
    let (status, out, _) = eval(
        "f() { let q=3.5; (( r = 2.25 )); typeset -p q r }; f; let s=1.0/3; typeset -p s; print $s; (( t = 1e20 )); typeset -p t; print $t",
    );
    assert_eq!(
        (status.last, out.as_str()),
        (
            0,
            "typeset -g -F q=3.5000000000\ntypeset -g -F r=2.2500000000\ntypeset -F s=0.3333333333\n0.3333333333\ntypeset -F t=100000000000000000000.0000000000\n100000000000000000000.0000000000\n"
        )
    );
}

#[test]
fn negated_prefix_condition_and_bang_cases_match_zsh() {
    let (status, out, err) = eval("[[ ! -prefix a ]]; print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            0,
            "",
            "zsh:1: condition can only be used in completion function\n"
        )
    );
    let (status, out, err) = eval("[[ -prefix a ]]; print $?");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            1,
            "",
            "zsh:1: condition can only be used in completion function\n"
        )
    );
    for (source, expected) in [
        ("[[ -z '!' ]]", 1),
        (r"[[ -z \! ]]", 1),
        ("[[ a = ! ]]", 1),
        ("[[ ! -z a ]]", 0),
        ("[ -z ! ]", 1),
        ("test -n !", 0),
    ] {
        let (status, out, err) = eval(source);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (expected, "", ""),
            "{source}"
        );
    }
    for source in [
        "if [[ a = a ]] { print a } else { print b }",
        "if (true) { print a }\n",
        "if { true } { print a }\n",
    ] {
        let (status, out, err) = eval(source);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "a\n", ""),
            "{source}"
        );
    }
}
