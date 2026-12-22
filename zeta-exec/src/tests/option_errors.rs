//! Check the shell's actual status and diagnostic, including the invoked name.
use super::*;
use std::collections::BTreeMap;

fn catalog() -> BTreeMap<&'static str, Option<&'static str>> {
    let mut names = BTreeMap::new();
    for &name in builtins::BUILTINS.iter().chain(builtins::DECLARATIONS) {
        names.insert(name, None);
    }
    for &(module, features, _) in modules::CATALOG {
        for name in features.iter().filter_map(|f| f.strip_prefix("b:")) {
            names.insert(name, Some(module));
        }
    }
    names
}

#[test]
fn every_builtin_has_an_option_policy() {
    // For these commands a leading dash is data, a precommand operand, or
    // has command-specific syntax. Never dispatch e.g. exec, clone or a job
    // just to check whether the common option scanner leaves them alone.
    let delegated = "
        - builtin command exec noglob : true false echo printf pushln test [ let eval source .
        popd pushd cd chdir exit bye logout return break continue trap wait fg bg kill
        cap getcap setcap clone echotc echoti rmdir zf_rmdir";
    let bad_q = "
        alias autoload bindkey declare dirs disable disown emulate enable export fc float
        functions getln getopts hash history integer jobs local print private pwd r read
        readonly rehash shift suspend ttyctl type typeset umask unalias unfunction
        unhash unset whence where which zcompile zmodload
        chgrp chmod chown compcall compquote example limit ln mem mkdir mv patdebug
        pcre_compile pcre_match rm sched sleep stat strftime syserror sysopen sysread
        sysseek syswrite unlimit vared zcurses zdelattr zf_chgrp zf_chmod zf_chown
        zf_ln zf_mkdir zf_mv zf_rm zgdbmpath zgetattr zle zlistattr zprof
        zpty zregexparse zsetattr zsocket zstat ztcp ztie zuntie";
    let mut remaining = catalog();
    let mut failures = vec![];
    for name in delegated.split_whitespace() {
        remaining.remove(name).unwrap_or_else(|| panic!("{name}"));
        builtins::check_options(name, std::iter::once(b"-Q".as_slice())).unwrap();
    }
    let completion = "compadd comparguments compdescribe compfiles compgroups compset comptags comptry compvalues";
    let cases = bad_q
        .split_whitespace()
        .map(|name| (name, "-Q", "bad option: -Q"))
        .chain(completion.split_whitespace().map(|name| {
            (
                name,
                "-Q x y",
                "can only be called from completion function",
            )
        }))
        .chain(
            "hashinfo log pcre_study sync times zf_sync"
                .split_whitespace()
                .map(|name| (name, "-Q", "too many arguments")),
        )
        .chain([
            ("set", "-q", "bad option: -q"),
            ("setopt", "-q", "bad option: -q"),
            ("unsetopt", "-q", "bad option: -q"),
            ("ulimit", "-z", "bad option: -z"),
            ("compctl", "-@", "bad option: -@"),
            ("zformat", "-x result fmt", "invalid option: -x"),
            ("zftp", "-Q", "no such subcommand: -Q"),
            // V12 requires a guard before a dash-prefixed long option description.
            ("zparseopts", "-Q", "bad option: -Q"),
            ("zstyle", "-Q", "invalid option: -Q"),
            ("zselect", "-Q", "expecting file descriptor: Q"),
            ("zsystem", "-Q", "unknown subcommand: -Q"),
        ]);
    for (name, args, message) in cases {
        let module = remaining.remove(name).unwrap_or_else(|| panic!("{name}"));
        let load = module.map_or_else(String::new, |m| format!("zmodload {m}; "));
        let script = format!("{load}{name} {args}");
        let (status, out, err) = eval(&script);
        let expected = format!("zsh:{name}:1: {message}\n");
        if status.last != 1 || !out.is_empty() || err != expected {
            failures.push(format!("{script}: {} {out:?} {err:?}", status.last));
        }
    }
    assert!(remaining.is_empty(), "{remaining:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn clusters_signs_and_error_precedence() {
    for (script, name, message) in [
        ("typeset +iQ", "typeset", "bad option: +Q"),
        ("alias +x", "alias", "bad option: +x"),
        ("pwd -LQ", "pwd", "bad option: -Q"),
        ("typeset -λ", "typeset", "bad option: -λ"),
        ("hash -rQ", "hash", "bad option: -Q"),
        ("autoload +XQ", "autoload", "bad option: +Q"),
        ("bindkey -M main -Q", "bindkey", "bad option: -Q"),
        ("whence --Q", "whence", "bad option: -Q"),
        ("which -v greet", "which", "bad option: -v"),
        ("unalias -g txt", "unalias", "bad option: -g"),
        ("typeset -i 10 -Q", "typeset", "bad option: -Q"),
        (
            "zmodload zsh/param/private; local -P -Q",
            "local",
            "bad option: -Q",
        ),
        ("read -u", "read", "argument expected: -u"),
        ("zmodload -P", "zmodload", "argument expected: -P"),
        ("zmodload -Pvar -Q", "zmodload", "bad option: -Q"),
        ("unset -f -Q", "unset", "bad option: -Q"),
        (
            "zmodload -Ab",
            "zmodload",
            "-b, -c, -f, and -p must be combined with -a or -u",
        ),
        (
            "zmodload -Fc",
            "zmodload",
            "-b, -c, -f, and -p must be combined with -a or -u",
        ),
        (
            "zmodload -Aab",
            "zmodload",
            "illegal flags combined with -A or -R",
        ),
    ] {
        let (status, out, err) = eval(script);
        assert_eq!(
            (status.last, out, err),
            (1, String::new(), format!("zsh:{name}:1: {message}\n")),
            "{script}"
        );
    }
}

#[test]
fn rejected_options_leave_operands_alone() {
    let (status, out, err) =
        eval("set -- a b; x=keep; shift -Q 1; unset -Q x; typeset -Q x=changed; print $* $x");
    assert_eq!((status.last, out.as_str()), (0, "a b keep\n"));
    assert_eq!(
        err,
        "zsh:shift:1: bad option: -Q\nzsh:unset:1: bad option: -Q\nzsh:typeset:1: bad option: -Q\n"
    );
    let (status, out, err) = eval("setopt -qQ; print $?; [[ -o pathdirs ]]");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "1\n", "zsh:setopt:1: bad option: -q\n")
    );
    let (status, out, err) = eval("set +q; print unreachable");
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (1, "", "zsh:set:1: bad option: -q\n")
    );
}

#[test]
fn options_stop_before_data() {
    let dir = tempdir().unwrap();
    for name in ["rmdir", "zf_rmdir"] {
        fs::create_dir(dir.path().join("-Q")).unwrap();
        let script = format!("zmodload zsh/files; {name} -Q");
        let (status, out, err) = eval_at(&script, dir.path());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "", ""),
            "{script}"
        );
        assert!(!dir.path().join("-Q").exists());
    }
    for (script, stdout) in [
        ("echo -Q", "-Q\n"),
        ("printf -Q", "-Q"),
        ("print -r -- -Q", "-Q\n"),
        ("print -f -Q", "-Q"),
        ("set -- -Q; print -r -- $1", "-Q\n"),
        ("set -Q; [[ -o pathdirs ]]", ""),
        ("setopt -Q; [[ -o pathdirs ]]", ""),
        ("setopt pathdirs; unsetopt -Q; [[ ! -o pathdirs ]]", ""),
        ("setopt -oPATH_DIRS; unsetopt +Q; [[ -o pathdirs ]]", ""),
        ("set -GQ; set +G; [[ ! -o nullglob && -o pathdirs ]]", ""),
        (
            "zmodload -laFPnames zsh/zutil; print $names",
            "b:zformat b:zparseopts b:zregexparse b:zstyle\n",
        ),
        ("typeset -i 10 n=1; print $n", "1\n"),
        (
            "zmodload zsh/param/private; () { local -P -i n=1+2; print $n; }",
            "3\n",
        ),
    ] {
        expect(script, 0, stdout);
    }
}
