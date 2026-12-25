use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal, Read, Write},
};
use zeta_parse::{decode_source, parse};

mod default_shell;
mod migrate;
mod terminal_default;

fn startup_options(argv0: &std::ffi::OsStr) -> zeta_exec::StartupOptions {
    zeta_exec::StartupOptions {
        emulation: zeta_exec::compat::invocation_name(argv0).0,
        ..Default::default()
    }
}

/// The terminal the shell belongs to, also when its streams lead elsewhere.
fn controlling_terminal() -> Option<std::fs::File> {
    let path = if cfg!(windows) { "CONOUT$" } else { "/dev/tty" };
    std::fs::File::options().write(true).open(path).ok()
}

/// A line that history expansion changed is shown to the person at the
/// terminal. Standard error gets it only when there is no terminal.
fn show_expansion(
    line: &[u8],
    terminal: Option<impl Write>,
    mut error: impl Write,
) -> io::Result<()> {
    let text = [line, b"\n"].concat();
    match terminal {
        Some(mut terminal) => terminal.write_all(&text),
        None => error.write_all(&text),
    }
}

type DefaultFlags = Result<(bool, bool, bool), (u8, String)>;

/// `--install-default`/`--revert-default` with `--dry-run` and, for install,
/// `--import-psreadline`. Only leading flags count: later words may be a
/// script's own arguments.
fn default_flags(args: &[OsString]) -> Option<DefaultFlags> {
    const EXTRA: [&str; 2] = ["--dry-run", "--import-psreadline"];
    let words: Vec<_> = args.iter().map(|a| a.to_str()).collect();
    let at = words
        .iter()
        .take(3)
        .position(|w| matches!(w, Some("--install-default" | "--revert-default")))?;
    if !words[..at]
        .iter()
        .all(|w| w.is_some_and(|w| EXTRA.contains(&w)))
    {
        return None;
    }
    let install = words[at] == Some("--install-default");
    let rest: Vec<_> = words
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != at)
        .map(|(_, w)| *w)
        .collect();
    let valid = rest.iter().all(|w| w.is_some_and(|w| EXTRA.contains(&w)))
        && (0..rest.len()).all(|i| !rest[..i].contains(&rest[i]));
    let psreadline = rest.contains(&Some("--import-psreadline"));
    if !valid || (psreadline && !install) {
        return Some(Err((
            2,
            "usage: zeta --install-default [--dry-run] [--import-psreadline] | zeta --revert-default [--dry-run]"
                .into(),
        )));
    }
    Some(Ok((install, rest.contains(&Some("--dry-run")), psreadline)))
}

/// Read and run lines until the input or the shell ends.
fn read_lines(session: &mut zeta_exec::Interactive) -> io::Result<()> {
    // Reading ahead here would steal data from a following shell read or child.
    let mut reader = io::BufReader::with_capacity(1, session.stdin()?);
    let mut buffer = vec![];
    let mut refusals = 0;
    while !session.exited() {
        let terminal = io::stdin().is_terminal();
        if buffer.is_empty() {
            if terminal && session.editor_enabled() {
                let result = session.edit(&mut zeta_exec::zle::Console::default());
                if result.is_ok() && session.left_terminal() {
                    continue;
                }
                return result;
            }
            if terminal {
                session.cooked_partial_line()?;
            }
            session.cooked_precmd();
            if session.exited() {
                break;
            }
        }
        // zsh shows its prompts on the standard error if there is no terminal.
        session.cooked_prompt(!buffer.is_empty())?;
        if terminal {
            // NOTIFY: report background jobs while waiting for a line.
            session.wait_for_cooked_input()?;
            if session.exited() {
                break;
            }
        }
        session.wait_for_line()?;
        if session.exited() {
            break;
        }
        let start = buffer.len();
        let count = zeta_exec::read_cooked_line(&mut reader, &mut buffer)?;
        if terminal {
            let mut line = buffer.split_off(start);
            session.keyboard_hack(&mut line);
            buffer.append(&mut line);
        }
        let mut ended = count == 0 && buffer.is_empty();
        if !ended {
            if buffer.ends_with(b"\r\n") {
                buffer.truncate(buffer.len() - 2);
                buffer.push(b'\n');
            }
            match session.submit_with(&buffer, count == 0, |line| {
                let err = io::stderr().lock();
                let terminal = if err.is_terminal() {
                    None
                } else {
                    controlling_terminal()
                };
                show_expansion(line, terminal, err)
            })? {
                zeta_exec::InputResult::Continue => continue,
                zeta_exec::InputResult::Exit => break,
                zeta_exec::InputResult::End => ended = true,
                _ => refusals = 0,
            }
            buffer.clear();
        }
        if ended {
            if session.refuse_eof(&mut refusals)? {
                continue;
            }
            if io::stdin().is_terminal() && !session.confirm_eof()? {
                continue;
            }
            break;
        }
    }
    Ok(())
}

fn run(
    argv0: &std::ffi::OsStr,
    mut args: &[OsString],
    stdin: impl Read,
    mut stdout: impl Write,
) -> Result<i32, (u8, String)> {
    if zeta_exec::compat::restricted_name(argv0) {
        let name = argv0.to_string_lossy();
        return Err((1, format!("{name}: no support for restricted mode")));
    }
    if let Some(flags) = default_flags(args) {
        let (install, dry_run, psreadline) = flags?;
        #[cfg(windows)]
        let code = terminal_default::cli(install, dry_run, &mut stdout)?;
        #[cfg(not(windows))]
        let code = default_shell::cli(install, dry_run, &mut stdout)?;
        let places = migrate::places().ok_or_else(|| (1, "zeta: HOME is not set".to_owned()))?;
        return if install {
            migrate::install(&places, psreadline, dry_run, &mut stdout)
        } else {
            migrate::revert(&places, dry_run, &mut stdout)
        }
        .map(|c| c.max(code));
    }
    let mut startup = startup_options(argv0);
    let mut no_cache = false;
    let mut check = false;
    let mut command = false;
    let mut dump = false;
    let mut invocation =
        zeta_exec::compat::InvocationFlags::new(zeta_exec::compat::invocation_name(argv0).1);
    let mut posix_builtins = None;
    let mut sh_word_split = None;
    let mut options = Vec::new();
    let mut saw_option = false;
    let mut edit = true;
    let mut ignore_space = false;
    while let Some((arg, tail)) = args.split_first() {
        match arg.to_str() {
            Some("-" | "+" | "--") => {
                args = tail;
                break;
            }
            Some("--emulate") => {
                let Some((mode, rest)) = tail.split_first() else {
                    return Err((1, "zeta: --emulate: argument required".into()));
                };
                if saw_option {
                    return Err((1, "zeta: --emulate: must precede other options".into()));
                }
                startup.emulation = Some(match mode.to_str() {
                    Some("bash" | "sh") => "sh",
                    Some("ksh") => "ksh",
                    Some("zsh") => "zsh",
                    Some("csh") => "csh",
                    _ => return Err((1, "zeta: invalid emulation".into())),
                });
                args = rest;
                continue;
            }
            Some("--no-cache") => no_cache = true,
            Some("--clear-cache") => {
                let path =
                    zeta_exec::clear_cache().map_err(|e| (1, format!("zeta: clear cache: {e}")))?;
                writeln!(stdout, "{}", path.display()).map_err(|e| (1, e.to_string()))?;
                return Ok(0);
            }
            Some("--help") => {
                let name = argv0.to_string_lossy();
                let usage = zeta_exec::compat::usage(&name, startup.emulation);
                stdout
                    .write_all(usage.as_bytes())
                    .map_err(|e| (1, e.to_string()))?;
                return Ok(0);
            }
            // Like zsh, a release shows no patch level here.
            Some("--version") => {
                writeln!(
                    stdout,
                    "zsh {} (zeta {} {}-{})",
                    zeta_exec::ZSH_VERSION,
                    zeta_exec::PUBLIC_BUILD,
                    env::consts::ARCH,
                    env::consts::OS
                )
                .map_err(|e| (1, e.to_string()))?;
                return Ok(0);
            }
            Some(flag)
                if matches!(flag, "-o" | "+o")
                    || flag.strip_prefix("--").is_some_and(|name| {
                        zeta_exec::compat::option_support(name)
                            != zeta_exec::compat::OptionSupport::Unknown
                    }) =>
            {
                let (option, rest) = if let Some(name) = flag.strip_prefix("--") {
                    (std::borrow::Cow::Borrowed(name), tail)
                } else {
                    let Some((option, rest)) = tail.split_first() else {
                        return Err((1, "zeta: missing option name".into()));
                    };
                    (option.to_string_lossy(), rest)
                };
                let normalized = option.to_ascii_lowercase().replace('_', "");
                let positive = normalized.strip_prefix("no");
                let enabled = (flag != "+o") != positive.is_some();
                let option_name = positive.unwrap_or(&normalized);
                match option_name {
                    _ if invocation.set_named(option_name, enabled) => {}
                    "posixbuiltins" => posix_builtins = Some(enabled),
                    "shwordsplit" => sh_word_split = Some(enabled),
                    // zsh parseopts: any other option name is set in order.
                    _ if zeta_exec::compat::option_support(&normalized)
                        == zeta_exec::compat::OptionSupport::Unknown =>
                    {
                        return Err((1, format!("zeta: no such option: {option}")));
                    }
                    _ => options.push((normalized, flag != "+o")),
                }
                args = rest;
                saw_option = true;
                continue;
            }
            Some("--login") => {
                invocation.set_named("login", true);
            }
            Some("--no-rcs" | "--norcs") => {
                invocation.set_named("rcs", false);
            }
            Some("--no-global-rcs" | "--noglobalrcs") => {
                invocation.set_named("globalrcs", false);
            }
            Some("-n") => check = true,
            Some("--dump-ast") => dump = true,
            Some("+Z") => edit = false,
            Some(s)
                if s.starts_with(['-', '+'])
                    && s.len() > 1
                    && s[1..].chars().all(|c| {
                        "cdfgilmnsx".contains(c)
                            || zeta_exec::compat::option_for_letter(c, startup.emulation).is_some()
                    }) =>
            {
                let enabled = s.starts_with('-');
                let posix = matches!(startup.emulation, Some("sh" | "ksh"));
                for flag in s[1..].chars() {
                    match flag {
                        'c' => command = true,
                        'd' if posix => {
                            return Err((
                                1,
                                format!("{}: bad option: -d", argv0.to_string_lossy()),
                            ));
                        }
                        'f' if posix => options.push(("glob".into(), !enabled)),
                        _ if invocation.set_short(flag, enabled) => {}
                        'g' => ignore_space = enabled,
                        'm' => options.push(("monitor".into(), enabled)),
                        'n' => check = enabled,
                        'x' => startup.xtrace = enabled,
                        _ => options.extend(
                            zeta_exec::compat::option_for_letter(flag, startup.emulation)
                                .map(|name| (name.to_owned(), enabled)),
                        ),
                    }
                }
            }
            _ => break,
        }
        saw_option = true;
        args = tail;
    }
    let mut startup = invocation.session(startup, argv0);
    let stdin_input = invocation.stdin;
    let read_stdin = !command && (stdin_input || args.is_empty());
    let interactive = invocation
        .interactive
        .unwrap_or_else(|| read_stdin && io::stdin().is_terminal());
    startup.no_cache = no_cache;
    startup.posix_builtins = posix_builtins;
    startup.sh_word_split = sh_word_split;
    startup.options = options;
    let io_error = |e: io::Error| {
        if zeta_exec::closed_windows_pipe(&e) {
            (141, String::new())
        } else {
            (1, e.to_string())
        }
    };
    let mut inspect =
        |ast: &zeta_parse::ast::Script<'_>, source: &zeta_parse::DecodedSource<'_>, name: &str| {
            let mut status = 0;
            if check {
                status = zeta_parse::noexec_status(ast, source)
                    .map_err(|err| (1, err.diagnostic(name, source, !args.is_empty())))?;
                zeta_exec::check_noexec_diagnostic(ast, source, name, !read_stdin)
                    .map_err(|e| (1, e))?;
            }
            if dump {
                writeln!(stdout, "{}", ast.dump()).map_err(io_error)?;
            }
            Ok(status)
        };
    if !command
        && !read_stdin
        && let [file, rest @ ..] = args
    {
        return startup.execute_file(
            argv0,
            file,
            rest,
            interactive,
            (check || dump).then_some(inspect),
        );
    }
    if read_stdin && !(check || dump) {
        let mut session = startup
            .start_input(ignore_space, interactive, args)
            .map_err(io_error)?;
        session.allow_process_replacement();
        if !interactive {
            session.read_script_input().map_err(io_error)?;
            return session.close().map_err(io_error);
        }
        if !edit {
            session.disable_editor();
        }
        // Whatever ends the reading, the shell closes: the history is saved
        // and the last hooks run.
        let result = read_lines(&mut session);
        return session.close_after(result).map_err(io_error);
    }
    let (name, bytes, positional) = match (command, args) {
        (true, [source, rest @ ..]) if stdin_input => (
            argv0.to_string_lossy(),
            source.as_encoded_bytes().to_vec(),
            rest,
        ),
        (true, [source, rest @ ..]) => (
            rest.first()
                .map_or_else(|| "zsh".into(), |s| s.to_string_lossy()),
            source.as_encoded_bytes().to_vec(),
            rest.get(1..).unwrap_or_default(),
        ),
        (false, args) if read_stdin => {
            let bytes =
                zeta_parse::read_bounded(stdin, zeta_parse::MAX_SOURCE_BYTES).map_err(io_error)?;
            ("zsh".into(), bytes, args)
        }
        (true, []) => return Err((1, "zsh: string expected after -c".into())),
        (false, _) => unreachable!("script operands were handled above"),
    };
    let source = decode_source(&bytes);
    if check || dump {
        let ast =
            parse(&source).map_err(|err| (1, err.diagnostic(&name, &source, !args.is_empty())))?;
        inspect(&ast, &source, &name)
    } else {
        let input = if stdin_input || args.len() == 1 {
            zeta_exec::CliInput::CommandWithProcessName
        } else {
            zeta_exec::CliInput::Command
        };
        startup
            .execute(&source, &name, positional, interactive, input)
            .map_err(io_error)
    }
}

fn main() {
    zeta_exec::own_descriptors();
    let mut args = env::args_os();
    let argv0 = args.next().unwrap_or_default();
    let args: Vec<_> = args.collect();
    #[cfg(target_os = "linux")]
    if args
        .first()
        .is_some_and(|flag| flag == "--zeta-limited-exec")
    {
        eprintln!("zeta: {}", zeta_exec::limited_exec(&args[1..]));
        std::process::exit(126);
    }
    if let [flag, fd, group @ ..] = args.as_slice()
        && flag == "--zeta-worker"
        && group.len() <= 1
    {
        zeta_exec::start_signals(
            group
                .first()
                .and_then(|g| g.to_str()?.parse().ok())
                .unwrap_or(0),
        );
        let status = fd
            .to_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::other("invalid worker descriptor"))
            .and_then(zeta_exec::execute_worker);
        match status {
            Ok(code) => zeta_exec::exit(code),
            Err(e) if zeta_exec::closed_windows_pipe(&e) => zeta_exec::exit(141),
            Err(e) => {
                eprintln!("zeta: {e}");
                zeta_exec::exit(1);
            }
        }
    }
    zeta_exec::start_signals(0);
    let stats = env::var_os("ZETA_PARSE_STATS").is_some_and(|v| v == "1");
    let result = run(&argv0, &args, io::stdin(), io::stdout());
    if stats {
        eprintln!("zeta: file_parses={}", zeta_exec::file_parse_count());
    }
    match result {
        Ok(status) => zeta_exec::exit(status),
        Err((code, msg)) => {
            if !msg.is_empty() {
                // The terminal may be gone.
                let _ = writeln!(io::stderr(), "{msg}");
            }
            zeta_exec::exit(i32::from(code))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(args: &[&str], input: &[u8]) -> Result<String, (u8, String)> {
        let mut output = vec![];
        let args: Vec<_> = args.iter().map(OsString::from).collect();
        run("zeta".as_ref(), &args, input, &mut output)?;
        Ok(String::from_utf8(output).unwrap())
    }
    #[test]
    fn an_expanded_line_goes_to_the_terminal_and_else_to_the_error_stream() {
        let (mut terminal, mut error) = (vec![], vec![]);
        show_expansion(b"print a b", Some(&mut terminal), &mut error).unwrap();
        assert_eq!((terminal.as_slice(), error.len()), (&b"print a b\n"[..], 0));
        show_expansion(b"print a b", None::<Vec<u8>>, &mut error).unwrap();
        assert_eq!(error, b"print a b\n");
    }
    #[test]
    fn command_option_requires_a_string_after_the_option_terminator() {
        for flag in ["-fc", "-fnc"] {
            assert_eq!(
                check(&[flag, "-"], b""),
                Err((1, "zsh: string expected after -c".into()))
            );
        }
        assert_eq!(check(&["-fnc", "--", "true"], b""), Ok(String::new()));
        assert_eq!(check(&["-fnc", ""], b""), Ok(String::new()));
        assert_eq!(
            check(&["-fc", "-n"], b""),
            Err((1, "zsh: string expected after -c".into()))
        );
        assert_eq!(
            check(&["-fc", "-n", "missing_command"], b""),
            Ok(String::new())
        );
        assert_eq!(
            check(&["-c", "-fn", "missing_command"], b""),
            Ok(String::new())
        );
    }
    #[test]
    fn bracket_condition_rejects_a_lone_unquoted_dash() {
        assert_eq!(
            check(&["-fnc", "[[ - ]]"], b""),
            Err((1, "zsh:1: condition expected: -".into()))
        );
        assert_eq!(check(&["-fnc", "[[ '-' ]]"], b""), Ok(String::new()));
    }

    #[test]
    fn noexec_reports_bad_parameter_syntax_in_command_strings_and_stdin() {
        // Recorded with zsh 5.9.3.
        let script = "echo before\necho ${(X)y@}\necho after\n";
        assert_eq!(
            check(&["-fnc", script], b""),
            Err((1, "zsh:2: bad substitution".into()))
        );
        assert_eq!(
            check(&["-fn"], script.as_bytes()),
            Err((1, "zsh: bad substitution".into()))
        );
        assert_eq!(
            check(&["-fnc", ". ./noexec_missing"], b""),
            Ok(String::new())
        );
        for literal in [r": $'literal\'${(X)y@}'", "cat <<${(X)y@}\n${(X)y@}\n"] {
            assert_eq!(
                check(&["-fnc", literal], b""),
                Ok(String::new()),
                "{literal}"
            );
        }
    }

    #[test]
    fn version_banner_uses_the_public_build_and_keeps_compatibility_names() {
        let banner = check(&["-f", "--version"], b")").unwrap();
        assert_eq!(
            banner,
            format!(
                "zsh 5.9.3 (zeta {} {}-{})\n",
                zeta_exec::PUBLIC_BUILD,
                env::consts::ARCH,
                env::consts::OS
            )
        );
    }
    #[test]
    fn help_prints_the_usage_and_runs_nothing() {
        let usage = check(&["-f", "--help", "-c", "exit 3"], b"").unwrap();
        assert!(usage.starts_with("Usage: zeta [<options>]"), "{usage}");
        assert_eq!(usage, zeta_exec::compat::usage("zeta", None));
        let sh = check(&["--emulate", "sh", "--help"], b"").unwrap();
        assert_eq!(sh, zeta_exec::compat::usage("zeta", Some("sh")));
        // Behind the command string it is an argument of the script.
        assert_eq!(check(&["-fnc", "true", "--help"], b""), Ok(String::new()));
    }
    #[test]
    fn login_flag_combines_with_fast_start_and_command() {
        assert!(zeta_exec::compat::invocation_name("-zsh".as_ref()).1);
        assert!(!zeta_exec::compat::invocation_name("zsh".as_ref()).1);
        assert!(
            check(
                &[
                    "-o",
                    "NO_RCS",
                    "-o",
                    "NO_GLOBAL_RCS",
                    "-o",
                    "LOGIN",
                    "-nc",
                    "true"
                ],
                b""
            )
            .is_ok()
        );
        assert_eq!(check(&["-flnc", "true"], b""), Ok(String::new()));
    }
    #[test]
    fn invocation_name_selects_sh_emulation() {
        for name in ["sh", "bin/sh", "bash"] {
            assert_eq!(
                startup_options(name.as_ref()).emulation,
                Some("sh"),
                "{name}"
            );
        }
        for name in ["zeta", "bin/zsh", "shell", "sh/script"] {
            assert_eq!(startup_options(name.as_ref()).emulation, None, "{name}");
        }
        #[cfg(windows)]
        assert_eq!(startup_options("bin/sh.exe".as_ref()).emulation, Some("sh"));
    }

    #[test]
    fn emulate_requires_a_mode_before_ordinary_options() {
        for prefix in [&["-f"][..], &["--no-rcs"], &["-o", "rcs"]] {
            let args = [prefix, &["--emulate", "ksh", "-nc", "true"]].concat();
            assert_eq!(
                check(&args, b"").unwrap_err(),
                (1, "zeta: --emulate: must precede other options".into())
            );
        }
        for args in [&["--emulate"][..], &["-f", "--emulate"]] {
            assert_eq!(
                check(args, b"").unwrap_err(),
                (1, "zeta: --emulate: argument required".into())
            );
        }
        check(&["--emulate", "sh", "--emulate", "ksh", "-nc", "true"], b"").unwrap();
        check(&["-nc", "true", "--emulate", "sh"], b"").unwrap();
    }
    #[test]
    fn emulate_accepts_word_splitting_overrides() {
        for option in ["SH_WORD_SPLIT", "noshwordsplit"] {
            check(&["--emulate", "sh", "-o", option, "-nc", "true"], b"").unwrap();
        }
    }
    #[test]
    fn emulation_and_trace_are_startup_options() {
        for mode in ["bash", "sh", "zsh", "ksh", "csh"] {
            check(&["--emulate", mode, "-fxn", "-c", "emulate"], b"").unwrap();
        }
        assert!(check(&["--emulate", "bad", "-n"], b"").is_err());
    }
    #[test]
    fn plus_m_is_accepted_before_an_interactive_command() {
        assert_eq!(check(&["-fn", "+m", "-ic", ":"], b""), Ok(String::new()));
    }
    #[test]
    fn no_cache_is_accepted_before_the_command() {
        assert_eq!(
            check(&["--no-cache", "-fnc", "true"], b""),
            Ok(String::new())
        );
    }
    #[test]
    fn posix_builtins_is_a_startup_option() {
        assert_eq!(
            check(&["-f", "-o", "POSIX_BUILTINS", "-nc", "true"], b""),
            Ok(String::new())
        );
    }
    #[test]
    fn other_options_are_set_by_name_and_unknown_names_fail() {
        assert_eq!(
            check(
                &[
                    "-f",
                    "-o",
                    "SH_FILE_EXPANSION",
                    "+o",
                    "equals",
                    "-nc",
                    "true"
                ],
                b""
            ),
            Ok(String::new())
        );
        assert_eq!(
            check(&["-f", "-o", "nosuchoption", "-nc", "true"], b"").unwrap_err(),
            (1, "zeta: no such option: nosuchoption".into())
        );
    }
    #[test]
    fn check_without_execution() {
        assert_eq!(
            check(&["-n", "-c", "missing_command"], b""),
            Ok(String::new())
        );
        assert_eq!(
            check(&["-n", "-c", "echo\n)"], b"").unwrap_err(),
            (1, "zsh:2: parse error near `)'".into())
        );
        assert_eq!(
            check(&["-n"], b"'").unwrap_err(),
            (1, "zsh: unmatched '".into())
        );
        assert_eq!(
            check(&["-n", "-c"], b"").unwrap_err(),
            (1, "zsh: string expected after -c".into())
        );
        assert_eq!(check(&["-finc", "echo )"], b"").unwrap_err().0, 1);
    }
    #[test]
    fn compares_cooked_delimiters_to_the_original_body_bytes() {
        // An unmatched delimiter consumes the apparent syntax error as body text.
        let input = b"cat <<$'\\xe9'\n\xc3\xa9\n)\n";
        assert!(check(&["-n"], input).is_ok());
        let ast = check(&["--dump-ast"], input).unwrap();
        assert!(ast.contains(r#"(heredoc << quoted "é" "é\n)\n")"#));

        for input in [
            &b"#\xff\ncat <<$'\xc3\xa9'\n\xc3\xa9\n)\n"[..],
            b"#\xff\ncat <<$'\\u00e9'\n\xc3\xa9\n)\n",
            b"cat <<$'\\xe9'\n\xe9\n)\n",
            b"#\xff\necho $(cat <<$'\\u00e9'\n\xc3\xa9\n|)\n",
        ] {
            assert_eq!(check(&["-n"], input).unwrap_err().0, 1);
        }
        assert!(check(&["-n"], b"#\xff\ncat <<$'\\u00e9'\n\xe9\n)\n").is_ok());
    }
    #[test]
    fn default_flags_parse_dry_run_and_psreadline() {
        let parse = |a: &[&str]| default_flags(&a.iter().map(OsString::from).collect::<Vec<_>>());
        assert_eq!(
            parse(&["--install-default"]),
            Some(Ok((true, false, false)))
        );
        assert_eq!(
            parse(&["--dry-run", "--import-psreadline", "--install-default"]),
            Some(Ok((true, true, true)))
        );
        assert_eq!(
            parse(&["--revert-default", "--dry-run"]),
            Some(Ok((false, true, false)))
        );
        for bad in [
            &["--revert-default", "--import-psreadline"][..],
            &[
                "--install-default",
                "--import-psreadline",
                "--import-psreadline",
            ],
        ] {
            assert_eq!(parse(bad).unwrap().unwrap_err().0, 2, "{bad:?}");
        }
        assert_eq!(parse(&["-c", "true", "--install-default"]), None);
    }
    #[test]
    fn default_shell_flags_take_only_dry_run() {
        for args in [
            &["--install-default", "--revert-default"][..],
            &["--install-default", "-c", "true"],
            &["--dry-run", "--install-default", "--dry-run"],
        ] {
            assert_eq!(check(args, b"").unwrap_err().0, 2, "{args:?}");
        }
        // After other options the words belong to the script, as before.
        assert_eq!(
            check(&["-fnc", "true", "--install-default"], b""),
            Ok(String::new())
        );
    }
    // Windows runs the real Windows Terminal change: never from a test.
    #[cfg(not(any(target_os = "linux", windows)))]
    #[test]
    fn default_shell_is_linux_only_for_now() {
        for args in [
            &["--install-default"][..],
            &["--dry-run", "--revert-default"],
        ] {
            let (code, message) = check(args, b"").unwrap_err();
            assert_eq!(code, 1);
            assert!(
                message.contains("only Linux and Windows are supported"),
                "{message}"
            );
        }
    }
    #[test]
    fn stable_output() {
        assert_eq!(
            check(&["--dump-ast", "-c", "echo raw"], b"").unwrap(),
            "(script (list (sync (pipeline (simple \"echo\" \"raw\")))))\n"
        );
        assert_eq!(
            check(&["--dump-ast"], b"echo raw").unwrap(),
            check(&["-n", "--dump-ast", "-c", "echo raw"], b"").unwrap()
        );
    }
}
