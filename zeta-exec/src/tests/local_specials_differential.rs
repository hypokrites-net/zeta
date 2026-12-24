//! Scope traces recorded with zsh 5.9.3 on Linux. Build this file with
//! rustc --edition=2024 and run it with ZETA_ORACLE_ZSH set to that release
//! to regenerate local_specials_5_9_3.txt.

const CORE: &str = "! # $ * - 0 ? @ ARGC CDPATH COLUMNS EGID ERRNO EUID FIGNORE FPATH FUNCNEST \
    GID HISTCHARS HISTCMD HISTSIZE HOME IFS KEYBOARD_HACK LANG LC_ALL LINENO LINES MAILPATH \
    MANPATH MODULE_PATH NULLCMD OPTARG OPTIND PATH POSTEDIT PPID PROMPT PROMPT2 PROMPT3 \
    PROMPT4 PS1 PS2 PS3 PS4 PSVAR RANDOM READNULLCMD RPROMPT RPROMPT2 RPS1 RPS2 SAVEHIST \
    SECONDS SHLVL SPROMPT TERM TERMINFO TERMINFO_DIRS TRY_BLOCK_ERROR TRY_BLOCK_INTERRUPT \
    TTYIDLE UID USERNAME WORDCHARS ZLE_RPROMPT_INDENT ZSH_EVAL_CONTEXT ZSH_SUBSHELL _ argv \
    cdpath fignore fpath histchars mailpath manpath module_path path pipestatus prompt psvar \
    status zsh_eval_context";

const OPERATIONS: &[&str] = &[
    "local",
    "value",
    "hide",
    "global",
    "global-value",
    "assign",
    "unset",
    "nested",
];
const CONTEXTS: &[&str] = &["function", "subshell", "prefix"];

const EXTRA: &[(&str, &str)] = &[
    (
        "random-unread",
        "RANDOM=417; f() { local RANDOM; }; f; print $RANDOM $RANDOM",
    ),
    (
        "random-prefix-unread",
        "RANDOM=417; f() { :; }; RANDOM=23 f; print $RANDOM $RANDOM",
    ),
    (
        "random-hidden",
        "RANDOM=417; f() { local -h RANDOM=9; g() { local RANDOM=8; }; g; print $RANDOM; }; f; print $RANDOM $RANDOM",
    ),
    (
        "random-export",
        "RANDOM=417; export RANDOM; f() { local RANDOM; print $RANDOM; }; f; print $RANDOM",
    ),
    (
        "random-revive",
        "RANDOM=417; f() { local RANDOM; unset RANDOM; RANDOM=23; print $RANDOM; }; f; print $RANDOM",
    ),
    (
        "random-redeclare",
        "setopt typesetsilent; RANDOM=417; f() { local RANDOM; print $RANDOM; local RANDOM; print $RANDOM; }; f; print $RANDOM",
    ),
    (
        "random-readonly",
        "RANDOM=417; typeset -r RANDOM; f() { local RANDOM; print $RANDOM; }; f; print $RANDOM",
    ),
    (
        "seconds-float",
        "SECONDS=17; f() { local -F 2 SECONDS; print -r -- ${(t)SECONDS} $(( SECONDS >= 0 && SECONDS < 1 )); }; f; print -r -- ${(t)SECONDS} $SECONDS",
    ),
    (
        "seconds-local-clock",
        "SECONDS=10; f() { local SECONDS=0; while (( SECONDS < 1 )); do :; done; }; f; print $(( SECONDS >= 11 ))",
    ),
    (
        "seconds-prefix-clock",
        "SECONDS=10; f() { while (( SECONDS < 1 )); do :; done; }; SECONDS=0 f; print $SECONDS",
    ),
    (
        "history-size",
        "HISTSIZE=2; f() { local HISTSIZE=5; print -s a; print -s b; print -s c; }; f; HISTSIZE=7; fc -l -n",
    ),
    (
        "nested-optind",
        "OPTIND=9; f() { local OPTIND=5; g() { local OPTIND=7; print $OPTIND; }; g; print $OPTIND; }; f; print $OPTIND",
    ),
    (
        "posix-optind",
        "setopt posixbuiltins; OPTIND=9; f() { local OPTIND=5; g() { OPTIND=7; }; g; print $OPTIND; }; f; print $OPTIND",
    ),
    (
        "zero-no-function-argzero",
        "unsetopt functionargzero; 0=outer; f() { local 0=inner; g() { 0=changed; }; g; print $0; }; f; print $0",
    ),
    (
        "tied-path-restore",
        "PATH=outer; f() { local PATH=inner; local path; print $PATH $path; }; f; print $PATH $path",
    ),
    (
        "tied-path-hide",
        "PATH=outer; f() { local -h path=shadow; PATH=changed; print $PATH $path; }; f; print $PATH $path",
    ),
];

fn scripts() -> impl Iterator<Item = (String, String)> {
    CORE.split_whitespace()
        .flat_map(|name| {
            OPERATIONS.iter().flat_map(move |op| {
                CONTEXTS.iter().filter_map(move |context| {
                    // Punctuation other than 0 cannot be an assignment prefix.
                    if *context == "prefix"
                        && matches!(name, "!" | "#" | "$" | "*" | "-" | "?" | "@")
                    {
                        return None;
                    }
                    Some((format!("{name} {op} {context}"), script(name, op, context)))
                })
            })
        })
        .chain(
            EXTRA
                .iter()
                .map(|(name, script)| (name.to_string(), script.to_string())),
        )
}

fn script(name: &str, op: &str, context: &str) -> String {
    let identity = matches!(name, "UID" | "EUID" | "GID" | "EGID" | "USERNAME");
    let compare_to_initial = identity || matches!(name, "$" | "PPID");
    let readonly = matches!(
        name,
        "!" | "#"
            | "$"
            | "*"
            | "-"
            | "?"
            | "@"
            | "ARGC"
            | "HISTCMD"
            | "LINENO"
            | "PPID"
            | "status"
            | "TTYIDLE"
            | "ZSH_SUBSHELL"
            | "ZSH_EVAL_CONTEXT"
            | "zsh_eval_context"
    );
    let array = matches!(
        name,
        "argv"
            | "cdpath"
            | "fignore"
            | "fpath"
            | "mailpath"
            | "manpath"
            | "module_path"
            | "path"
            | "pipestatus"
            | "psvar"
    );
    let punctuation = name.len() == 1 && !matches!(name, "0" | "_");
    let (base, value, changed) = match name {
        "TERM" => ("dumb", "vt100", "dumb"),
        "LANG" | "LC_ALL" | "LC_COLLATE" | "LC_CTYPE" | "LC_MESSAGES" | "LC_NUMERIC"
        | "LC_TIME" => ("C", "C.UTF-8", "POSIX"),
        "HISTCHARS" | "histchars" => ("'!^#'", "'!~#'", "'!:#'"),
        "KEYBOARD_HACK" => ("a", "b", "c"),
        "CDPATH" | "FIGNORE" | "FPATH" | "MAILPATH" | "MANPATH" | "MODULE_PATH" | "PATH"
        | "PSVAR" => ("outer:other", "inner:more", "changed:last"),
        "COLUMNS"
        | "ERRNO"
        | "FUNCNEST"
        | "HISTSIZE"
        | "LINES"
        | "OPTIND"
        | "SAVEHIST"
        | "SECONDS"
        | "SHLVL"
        | "TRY_BLOCK_ERROR"
        | "TRY_BLOCK_INTERRUPT"
        | "ZLE_RPROMPT_INDENT" => ("17", "23", "29"),
        "RANDOM" => ("417", "23", "29"),
        _ if identity => ("", "\"$initial\"", "\"$initial\""),
        _ => ("outer", "inner", "changed"),
    };
    let assign = |value| {
        if array {
            format!("{name}=({value} tail)")
        } else if punctuation {
            format!("typeset -g \"{name}={value}\"")
        } else {
            format!("{name}={value}")
        }
    };
    let observe = |stage| {
        if compare_to_initial {
            return format!(
                "if [[ \"${{{name}}}\" == \"$initial\" ]]; then print {stage}-original; else print -r -- \"{stage}:<${{{name}}}>\"; fi"
            );
        }
        // ERRNO outside the function can change during fork and wait on the
        // oracle host. Record its presence and that it is still an integer.
        if name == "ERRNO"
            && context == "subshell"
            && (op == "global" || matches!(stage, "sub" | "out"))
            || name == "TTYIDLE"
        {
            return format!(
                "if [[ \"${{{name}}}\" == (|-)<-> ]]; then print {stage}-number; else print -r -- \"{stage}:<${{{name}}}>\"; fi"
            );
        }
        if name == "-" {
            return format!(
                "if [[ -n \"${{-}}\" ]]; then print {stage}-options; else print -r -- \"{stage}:<${{-}}>\"; fi"
            );
        }
        if punctuation {
            return format!("print -r -- \"{stage}:<${{{name}}}>\"");
        }
        format!("print -r -- \"{stage}:${{+{name}}}:<${{{name}}}>\"")
    };
    let setup = if compare_to_initial {
        format!("initial=\"${{{name}}}\"; ")
    } else if name == "pipestatus" {
        "pipestatus=(7 8); ".into()
    } else if !readonly && !matches!(name, "argv" | "_") {
        format!("{}; ", assign(base))
    } else {
        String::new()
    };
    let declaration = format!("local -- '{name}'");
    let body = match op {
        "local" => declaration,
        "hide" => format!("local -h -- '{name}'"),
        "global" => format!("typeset -g -- '{name}'"),
        "value" | "global-value" => {
            let builtin = if op == "value" { "local" } else { "typeset -g" };
            if punctuation {
                format!("{builtin} -- \"{name}={value}\"")
            } else {
                format!("{builtin} -- {name}={value}")
            }
        }
        "assign" => format!("{declaration}; {}; {}", observe("local"), assign(changed)),
        "unset" => format!("{declaration}; {}; unset -- '{name}'", observe("local")),
        "nested" => format!(
            "{declaration}; {}; inner() {{ {}; }}; inner",
            observe("local"),
            assign(changed)
        ),
        _ => unreachable!(),
    };
    let invocation = match context {
        "function" => "f arg tail".into(),
        "subshell" => format!("( f arg tail; {}; )", observe("sub")),
        "prefix" => format!("{name}={value} f arg tail"),
        _ => unreachable!(),
    };
    format!(
        "setopt typesetsilent; set -- outer tail; {setup}f() {{ {body}; {}; }}; {invocation}; {}",
        observe("in"),
        observe("out")
    )
}

fn record(id: &str, status: i32, out: &str, err: &str) -> String {
    format!("{id}\t{status}\t{out:?}\t{err:?}")
}

#[cfg(test)]
#[test]
fn local_special_parameters_follow_zsh() {
    let dir = tempfile::tempdir().unwrap();
    let answers = include_str!("local_specials_5_9_3.txt");
    let mut answers = answers.lines();
    let mut differences = Vec::new();
    for (id, script) in scripts() {
        let expected = answers.next().expect("missing oracle record");
        assert_eq!(expected.split_once('\t').unwrap().0, id);
        let mut words = id.split_whitespace();
        let name = words.next().unwrap();
        let op = words.next();
        let context = words.next();
        // The CLI owns process credentials; the embedded runtime does not.
        if matches!(name, "UID" | "EUID" | "GID" | "EGID") && op == Some("unset")
            || name == "USERNAME" && matches!(op, Some("local" | "assign" | "unset" | "nested"))
        {
            continue;
        }
        // Windows subshells have a PID of their own, from liminal-net.
        if cfg!(windows) && name == "$" && context == Some("subshell") {
            continue;
        }
        let mut state =
            crate::runtime_from_environment("zsh", dir.path().into(), &[], Default::default());
        state.eval_context = vec!["cmdarg".into()];
        let (status, out, err) = super::eval_in(&script, state);
        let actual = record(&id, status.last, &out, &err);
        if actual != expected {
            differences.push(format!("{expected}\n{actual}"));
        }
    }
    assert!(answers.next().is_none(), "unused oracle records");
    assert!(
        differences.is_empty(),
        "{} differences\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[cfg(not(test))]
fn main() {
    use std::process::{Command, Stdio};

    let oracle = std::env::var_os("ZETA_ORACLE_ZSH").expect("set ZETA_ORACLE_ZSH");
    let version = Command::new(&oracle).arg("--version").output().unwrap();
    assert!(version.status.success() && version.stdout.starts_with(b"zsh 5.9.3 "));
    for (id, script) in scripts() {
        let output = Command::new(&oracle)
            .args(["-fc", &script, "zsh"])
            .env_clear()
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        println!(
            "{}",
            record(
                &id,
                output.status.code().unwrap(),
                std::str::from_utf8(&output.stdout).unwrap(),
                std::str::from_utf8(&output.stderr).unwrap()
            )
        );
    }
}
