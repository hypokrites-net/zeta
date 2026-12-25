//! Run the upstream tests with their own ztst driver, including
//! %prep, ordered stateful chunks, pattern records, expected failures and %clean.
use super::{build_bins, runner};
use std::{
    env,
    ffi::OsStr,
    fs, io,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) fn names(arg: &OsStr) -> io::Result<Vec<String>> {
    if arg == "all" {
        return discover(&xtask::test_dir()?);
    }
    let mut suites = Vec::new();
    for name in arg.to_str().unwrap_or("").split(',') {
        if !(name.len() > 3
            && name.as_bytes()[0].is_ascii_uppercase()
            && name.as_bytes()[1..3].iter().all(u8::is_ascii_digit)
            && name
                .bytes()
                .all(|b| matches!(b, b'_' | b'-') || b.is_ascii_alphanumeric()))
        {
            return Err(io::Error::other(format!("invalid suite name {name:?}")));
        }
        suites.push(name.to_string());
    }
    Ok(suites)
}

fn discover(dir: &Path) -> io::Result<Vec<String>> {
    xtask::suite_files(dir)?
        .into_iter()
        .map(|path| {
            path.file_stem()
                .and_then(OsStr::to_str)
                .map(str::to_owned)
                .ok_or_else(|| io::Error::other("non-UTF-8 suite name"))
        })
        .collect()
}

fn shell_path(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
}

fn driver(source: &str) -> io::Result<String> {
    // Installed native zsh keeps its own module_path. Both shells use the
    // checkout's completions and Test/comptest. Keep run directories private.
    let mut code = source.replace("\r\n", "\n");
    for (old, new) in [
        (
            "ZTST_testfile=$1:a",
            // Resolve fpath and comptest against the checkout before switching
            // to the candidate's private module descriptors for %prep.
            "ZTST_testfile=$1 ZTST_srcroot=${ZETA_TEST_MODULE_ROOT:-$ZTST_srcroot}",
        ),
        ("ZTST_srcroot=$0:a:h:h", "ZTST_srcroot=$ZETA_TEST_ROOT"),
        (
            "ZTST_objroot=$ZSH_EXEPATH:a:h:h",
            "ZTST_objroot=$ZETA_TEST_OBJROOT",
        ),
        (
            "ZTST_zsh=$ZTST_objroot/Src/zsh",
            "ZTST_zsh=$ZETA_TEST_SHELL",
        ),
        (
            "if ! rm -rf $ZTST_rundir || ! mkdir -p $ZTST_rundir || ! chmod go-w $ZTST_rundir; then",
            "if [[ ! -d $ZTST_rundir ]]; then",
        ),
        (
            "module_path=( $ZTST_objroot/Test/Modules )",
            "if [[ -n $ZSH_EXEPATH && -d $ZSH_EXEPATH:a:h:h/Test/Modules ]]; then module_path=( $ZSH_EXEPATH:a:h:h/Test/Modules $module_path ); fi",
        ),
        (
            "ZTST_rundir=$ZTST_objroot/Test/rundirs.tmp/${${ZTST_testfile#$ZTST_srcroot/Test/}%.ztst}",
            "ZTST_rundir=$ZETA_TEST_WORK/run",
        ),
    ] {
        if !code.lines().any(|line| line == old) {
            return Err(io::Error::other(format!(
                "unrecognized ztst driver setting {old}"
            )));
        }
        code = code.replace(old, new);
    }
    // The failure report in pattern mode diffs copies of these same lines.
    // On Windows pass the original files so a missing process substitution
    // cannot hide the line that failed. The comparison above it is unchanged.
    #[cfg(windows)]
    {
        let report = r#"diff_out=$( ZTST_do_diff \
	<( print -rl - "${(@)diff_lines1}" ) \
	<( print -rl - "${(@)diff_lines2}" )
      )"#;
        code = code.replace(report, r#"diff_out=$(ZTST_do_diff "$@")"#);
    }
    Ok(code)
}

// W02 and W03 consume a line transcript with blank lines removed. ConPTY
// often replaces a newline with an absolute cursor move to column one.
fn job_output(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        let mut n = 1;
        if let Some(csi) = rest.strip_prefix(b"\x1b[")
            && let Some(end) = csi.iter().position(|c| (0x40..=0x7e).contains(c))
        {
            let arg = &csi[..end];
            let cmd = csi[end];
            if matches!(cmd, b'H' | b'f') && (arg.is_empty() || arg.ends_with(b";1")) {
                if !out.is_empty() && out.last() != Some(&b'\n') {
                    out.push(b'\n');
                }
                n = 3 + end;
            } else if matches!(
                (arg, cmd),
                (b"?9001" | b"?1004" | b"?25", b'h' | b'l') | (b"2", b'J') | (b"" | b"0", b'm')
            ) {
                n = 3 + end;
            } else {
                out.push(rest[0]);
            }
        } else if rest.starts_with(b"\x1b]0;")
            && let Some(end) = rest.iter().position(|&c| c == 7)
        {
            n = end + 1;
        } else if !rest.starts_with(b"\r\n") {
            out.push(rest[0]);
        }
        i += n;
    }
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    // ztst's own filter deletes blank lines. A line that held only the
    // ConPTY controls removed above (a frame's cursor hide before a line
    // break) is blank as well.
    let mut lines = Vec::with_capacity(out.len());
    for line in out.split_inclusive(|&b| b == b'\n') {
        if line != b"\n" {
            lines.extend_from_slice(line);
        }
    }
    lines
}

pub(super) fn filter() -> io::Result<()> {
    use io::Write;
    let raw = runner::read_output(io::stdin().lock())?;
    io::stdout().write_all(&job_output(&raw))
}

/// The comptest lines that undo ConPTY's row-end repaint controls.
const CONPTY_ROW_ENDS: &str = concat!(
    r"  local __e=$'\e'",
    "\n",
    r"  log=${log//${__e}\[K$'\r\n'/$'\r\n'}",
    "\n",
    r"  log=${log//${__e}\[K(${__e}\[\?25[hl])#${__e}\[<->\;1H(${__e}\[\?25[hl])#/$'\r\n'}",
    "\n",
    r"  log=${log//${__e}\[K(${__e}\[\?25[hl]|${__e}\[<->\;<->H)#/}",
);

fn conpty_comptest(source: &str) -> io::Result<String> {
    // ConPTY repaints rows. Where a row ends it may erase the rest of the
    // row (ESC [ K) before the CRLF, or after the erase move the cursor
    // (ESC [ r ; c H) and show or hide it (ESC [ ? 25 h/l) instead of
    // sending the CRLF: after the LBUFFER record when repainting after
    // clear-screen, and inside a widget's own output such as Y02's
    // COMPADD and INSERT_POSITIONS records. Those controls are the
    // terminal's, not the shell's. A move to column 1 stands for the line
    // break it replaced; other moves after an erase are dropped. Every
    // printable byte and every control not after an erase stays intact.
    let old = "  logs=(${(s:<WIDGET>:)log})";
    if source.matches(old).count() != 1 {
        return Err(io::Error::other("unrecognized comptest buffer records"));
    }
    Ok(source.replace(old, &format!("{CONPTY_ROW_ENDS}\n{old}")))
}

const SCREEN_MARKER: &str = "<XTASK-ZLE-READY>";

pub(super) fn screen_filter(styled: bool) -> io::Result<()> {
    use io::Write;
    let raw = runner::read_output(io::stdin().lock())?;
    let text = zeta_exec::zle::replay_screen(&raw, SCREEN_MARKER, styled)?;
    io::stdout().write_all(text.as_bytes())
}

fn replace_section(
    source: &mut String,
    start: &str,
    end: &str,
    replacement: &str,
) -> io::Result<()> {
    let (offset, rest) = source
        .find(start)
        .map(|pos| (pos, &source[pos..]))
        .ok_or_else(|| io::Error::other(format!("missing suite driver section {start:?}")))?;
    let end = rest
        .find(end)
        .ok_or_else(|| io::Error::other(format!("missing suite driver section end {end:?}")))?;
    source.replace_range(offset..offset + end, replacement);
    Ok(())
}

fn conpty_highlight(source: &str) -> io::Result<String> {
    let mut source = source.replace("\r\n", "\n");
    // The first marker is written after the editor enters raw mode. Accept
    // the refreshed line before taking the screenshot at the next prompt.
    // The private driver gives the same widget input to the unmodified shell.
    let capture = r#"
    zpty_enable_zle() {
      zpty -w zsh 'tcfunc() { REPLY=""; }'
      zpty -w zsh 'zle-line-init() { printf "%s\r\n" "<XTASK-ZLE-READY>"; }; zle -N zle-line-init'
      zpty -w zsh '_xtask_capture() { zle -R; zle .accept-line; }; zle -N _xtask_capture; bindkey "^Zq" _xtask_capture'
      zpty -w zsh "setopt zle; zle -T tc tcfunc"
      zpty -r -m zsh _xtask_open '*<XTASK-ZLE-READY>' || return 1
    }
    zpty_line() {
      local frame
      zpty -n -w zsh $'\C-Zq'
      zpty -r -m zsh frame '*<XTASK-ZLE-READY>' || return 1
      print -rn -- "$_xtask_open$frame" | "$ZETA_TEST_XTASK" conpty-screen "${2:-plain}"
    }
    zpty_stop() {
      zpty -d zsh
    }
"#;
    replace_section(
        &mut source,
        "    zpty_enable_zle() {",
        "  else\n    ZTST_unimplemented=",
        capture.trim_start_matches('\n'),
    )?;
    // Use actual terminal colours on ConPTY. The replay prints the indexed
    // colour probes in the same notation as the upstream zle_highlight codes.
    let probe = r#"      zpty -w zsh 'zle_highlight=( fg_start_code:"CDE|3" fg_end_code:"|" bg_start_code:"BCDE|4" bg_end_code:"|" )'"#;
    if !source.lines().any(|line| line == probe) {
        return Err(io::Error::other("missing zle_highlight colour probes"));
    }
    source = source.replace(&format!("{probe}\n"), "");
    // A NUL typed into the Windows console is discarded. Quote the shell
    // command on the sending side so eval receives the original bytes.
    let input = r#"      zpty ${${(M)2:#nonl}:+-n} -w zsh "$1""#;
    let quoted = r#"      if [[ $1 == *$'\0'* ]]; then
        zpty -w zsh "eval ${(qqqq)1}"
      else
        zpty ${${(M)2:#nonl}:+-n} -w zsh "$1"
      fi"#;
    if !source.lines().any(|line| line == input) {
        return Err(io::Error::other("missing highlight suite input function"));
    }
    source = source.replace(input, quoted);
    // A second reset before the first cell has the same screen effect.
    Ok(source.replace("\n>0m0m", "\n>0m"))
}

fn conpty_incarg(source: &str) -> io::Result<String> {
    let mut source = source.replace("\r\n", "\n");
    // Each finish widget gives the next prompt a fresh identity. A repaint
    // of the preceding prompt cannot release the next burst of input.
    let finish = r#"
  print -r -- "<XTASK-REPORT-END>"
  (( ++_xtask_prompt ))
  PS1="<XTASK-IDLE:${_xtask_prompt}><PROMPT>"
  zle accept-line
}
"#;
    replace_section(
        &mut source,
        "  zle accept-line\n}\nesc-finish () {",
        "esc-finish () {",
        finish.trim_start_matches('\n'),
    )?;

    // The report has its own delimiter, so it can stay on the current screen.
    // Clearing here can repaint an old prompt after the report.
    source = source.replace(
        "  zle clear-screen\n  zle redisplay\n  print -lr \"<WIDGET><finish>\"",
        "  print -lr \"<WIDGET><finish>\"",
    );
    source = source
        .replace(r#"bindkey "^Zz" zle-finish"#, r#"bindkey "^Xz" zle-finish"#)
        .replace(
            r#"bindkey -a "^Zz" zle-finish"#,
            r#"bindkey -a "^Xz" zle-finish"#,
        );
    let run = r#"
zpty_run() {
  local code="$*"
  (( ++_xtask_read_prompt ))
  zpty -w zsh "eval ${(qq)code}; _xtask_prompt=$_xtask_read_prompt; PS1='<XTASK-IDLE:$_xtask_read_prompt><PROMPT>'"
  zpty_read log "*<XTASK-IDLE:${_xtask_read_prompt}><PROMPT>"
}
"#;
    replace_section(&mut source, "zpty_run() {", "comptesteval () {", run)?;
    let zletest = format!(
        r#"
zletest () {{
  local log
  local -i beeps
  # X05 supplies one key burst per edit. Send its finish key on the same
  # write and wait for the next editor entry before sending any more input.
  (( $# == 1 )) || {{ print -u2 'X05 capture requires one key burst'; return 1; }}
  (( ++_xtask_read_prompt ))
  zpty -n -w zsh "$1"$'\C-Xz'
  zpty_read log "*<WIDGET><finish>*<XTASK-REPORT-END>*<XTASK-IDLE:${{_xtask_read_prompt}}><PROMPT>" || return 1
  log=${{log%%<XTASK-REPORT-END>*}}
{CONPTY_ROW_ENDS}
  (( beeps = "${{#${{(@As.<BEEP>.)log}}}}" - 1 )) && print "BEEP: $beeps"
  print -lr "${{(@)${{(@ps:\r\n:)log##*<WIDGET><finish>}}[2,-2]}}"
}}
"#
    );
    replace_section(&mut source, "zletest () {", "\ncsi=", &zletest)?;
    Ok(source)
}

fn timeout(value: Option<&OsStr>) -> io::Result<Duration> {
    let Some(value) = value else {
        return Ok(Duration::from_secs(300));
    };
    value
        .to_str()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .map(Duration::from_secs)
        .ok_or_else(|| io::Error::other("ZETA_SUITE_TIMEOUT_SECS requires positive whole seconds"))
}

fn object_root<'a>(native: &'a Path, source: &'a Path) -> io::Result<&'a Path> {
    let Some(root) = native
        .parent()
        .filter(|p| p.ends_with("Src"))
        .and_then(Path::parent)
        .filter(|p| p.is_absolute())
    else {
        // An installed zsh has its own module path outside the source tree.
        return Ok(source);
    };
    let modules = root.join("Test/Modules");
    if !modules.is_dir() {
        return Err(io::Error::other(format!(
            "missing zsh modules directory {} for ZETA_ORACLE_ZSH. \
             Run `make MODDIR=\"$PWD/Test/Modules\" install.modules` in the zsh build root",
            shell_path(&modules)
        )));
    }
    Ok(root)
}

/// Whether a suite needs more of the shell that runs it than zsh 5.9.3 has.
/// `comptest` declares named references. W02 sends the output of `zpty -r`
/// through a pipe, where the releases have closed the terminal.
fn needs_development_host(suite: &str, text: &str) -> bool {
    suite == "W02jobs" || text.lines().any(|line| line.trim() == ". $ZTST_comptest")
}

/// One message in place of a failure for every case of these suites.
fn host_refusal(host: &OsStr, needy: &[&str], has_references: bool) -> Option<String> {
    (!has_references && !needy.is_empty()).then(|| {
        format!(
            "{} cannot run {}: it has no named references (local -n). \
             Set ZETA_ORACLE_ZSH to a zsh built from the development version \
             (docs/TESTING.md, \"zsh's suites\")",
            shell_path(Path::new(host)),
            needy.join(", ")
        )
    })
}

/// Refuse before the first suite when the native zsh has to run one that it cannot.
fn check_host(host: &OsStr, compare: bool, suites: &[String], dir: &Path) -> io::Result<()> {
    let mut needy = vec![];
    for suite in suites {
        // The job and completion suites run in the host, the others in the
        // shell that they test.
        if (compare || suite.starts_with('Y') || suite == "W02jobs")
            && needs_development_host(
                suite,
                &fs::read_to_string(dir.join(format!("{suite}.ztst")))?,
            )
        {
            needy.push(suite.as_str());
        }
    }
    if needy.is_empty() {
        return Ok(());
    }
    let home = tempfile::tempdir()?;
    let mut probe = Command::new(host);
    runner::isolate(&mut probe, home.path());
    probe
        .args(["-fc", "f() { local -nu r=$1 }; f x"])
        .stdin(Stdio::null());
    let started = runner::capture(&mut probe, None).map_err(|error| {
        io::Error::other(format!(
            "{} did not start ({error}), and {} need a zsh that drives their terminal. \
             Set ZETA_ORACLE_ZSH to a zsh built from the development version \
             (docs/TESTING.md, \"zsh's suites\")",
            shell_path(Path::new(host)),
            needy.join(", ")
        ))
    })?;
    let has_references = started.status.success();
    host_refusal(host, &needy, has_references).map_or(Ok(()), |text| Err(io::Error::other(text)))
}

fn configure_driver(cmd: &mut Command, work: &Path) {
    runner::isolate(cmd, work);
    // Request native symlinks and leave globbing to the shell. A second
    // MSYS expansion can consume backslashes in patterns passed to grep.
    #[cfg(windows)]
    cmd.env("MSYS", "winsymlinks:nativestrict noglob");
    // Let ztst report later cases after a mismatch. Its final status and
    // completion record still decide the suite verdict.
    cmd.env("ZTST_verbose", "1").env("ZTST_continue", "1");
}

const COLOUR_TERM: &str = "xterm-256color";

// Look beside the utilities on PATH, including Git for Windows' MSYS
// installation. ncurses uses either a letter or its hex code as the bucket.
fn colour_database(path: &OsStr) -> Option<std::path::PathBuf> {
    for bin in env::split_paths(path).filter(|dir| dir.is_absolute()) {
        let Some(prefix) = bin.parent() else { continue };
        for relative in ["share/terminfo", "lib/terminfo"] {
            let dir = prefix.join(relative);
            for bucket in ["x", "78"] {
                let file = dir.join(bucket).join(COLOUR_TERM);
                if let Ok(info) = file.metadata()
                    && info.is_file()
                    && info.len() <= 64 * 1024
                    && let Ok(data) = fs::read(file)
                    && zeta_exec::terminfo_colors(&data) == Some(256)
                {
                    return Some(dir);
                }
            }
        }
    }
    None
}

// V01 reads config.modules from the object tree and each moddeps assignment
// from the source tree. Describe the actual statically linked candidate,
// including modules with no matching descriptor in zsh's tree.
fn write_modules(work: &Path) -> io::Result<()> {
    let mut config = String::new();
    // List standalone modules first. The prep loop returns the status of
    // its final dependency registration (false for an empty moddeps).
    let mut modules: Vec<_> = zeta_exec::module_catalog().collect();
    modules.sort_by_key(|&(_, deps, _)| !deps.is_empty());
    for (name, dependencies, autoload) in modules {
        let file = format!("Src/{name}.mdd");
        let path = work.join(&file);
        fs::create_dir_all(path.parent().unwrap())?;
        // The suite picks the line of the dependencies among several, as in the
        // fork's files. A single line would be one text and no list of lines.
        let dependencies = dependencies.join(" ");
        fs::write(path, format!("name={name}\nmoddeps=\"{dependencies}\"\n"))?;
        let load = if autoload { "yes" } else { "no" };
        config.push_str(&format!(
            "name={name} modfile={file} link=static auto=yes load={load}\n"
        ));
    }
    fs::write(work.join("config.modules"), config)
}

// D03 asks config.h whether the build has process substitution. A Windows
// candidate has no config.h, so the suite skipped itself although zeta has
// <(...), >(...) and =(...) on every host.
fn write_config(work: &Path) -> io::Result<()> {
    fs::write(work.join("config.h"), "#define HAVE_FIFOS 1\n")
}

fn suite_environment(
    cmd: &mut Command,
    suite: &str,
    candidate: bool,
    work: &Path,
    source: &Path,
    objroot: &Path,
    path: &OsStr,
) -> io::Result<()> {
    configure_driver(cmd, work);
    if matches!(suite, "X04zlehighlight" | "V15nearcolor") {
        let db = colour_database(path)
            .ok_or_else(|| io::Error::other("missing xterm-256color terminfo database"))?;
        // On Windows TERMINFO conflicts with the module parameter 'terminfo'.
        cmd.env("TERM", COLOUR_TERM)
            .env("TERMINFO_DIRS", shell_path(&db));
    }
    let objroot = if candidate && suite == "V01zmodload" {
        write_modules(work)?;
        cmd.env("ZETA_TEST_MODULE_ROOT", shell_path(work));
        work
    } else if candidate && suite == "D03procsubst" {
        write_config(work)?;
        work
    } else {
        objroot
    };
    cmd.env("ZETA_TEST_ROOT", shell_path(source))
        .env("ZETA_TEST_OBJROOT", shell_path(objroot));
    Ok(())
}

/// What a run needs before its first suite: the time limit of a suite, the
/// folder of the suites, the native zsh and the driver.
fn start(
    compare: bool,
    suites: &[String],
) -> io::Result<(Duration, std::path::PathBuf, std::ffi::OsString, String)> {
    let limit = timeout(env::var_os("ZETA_SUITE_TIMEOUT_SECS").as_deref())?;
    let dir = fs::canonicalize(xtask::test_dir()?)?;
    let native = env::var_os("ZETA_ORACLE_ZSH").unwrap_or_else(|| "zsh".into());
    object_root(Path::new(&native), dir.parent().unwrap())?;
    let source = driver(&fs::read_to_string(dir.join("ztst.zsh"))?)?;
    if compare || !cfg!(windows) {
        check_host(&native, compare, suites, &dir)?;
    }
    Ok((limit, dir, native, source))
}

/// Refuses what a run of these suites would refuse before its first suite,
/// and gives the folder of the suites.
pub(super) fn check(suites: &[String]) -> io::Result<std::path::PathBuf> {
    start(false, suites).map(|(_, dir, ..)| dir)
}

pub(super) fn run(compare: bool, suites: &[String]) -> io::Result<bool> {
    let (limit, dir, native, source) = start(compare, suites)?;
    let objroot = object_root(Path::new(&native), dir.parent().unwrap())?;
    let bins = build_bins(false)?;
    let port = bins.join(format!("zeta{}", env::consts::EXE_SUFFIX));
    // Several upstream cases inspect the basename of argv[0]. Invoke the
    // candidate through the same name that ztst uses in a built zsh tree.
    let shell_dir = tempfile::tempdir()?;
    let shell_parent = shell_dir.path().join("Src");
    fs::create_dir(&shell_parent)?;
    let shell_link = shell_parent.join(format!("zsh{}", env::consts::EXE_SUFFIX));
    // A copy and no link: Linux gives ZSH_EXEPATH with links resolved.
    fs::copy(&port, &shell_link)?;
    let port = shell_link;
    // The host interpreter drives zpty. The executable in that pty is
    // selected separately, so a native-only pass cannot count for zeta.
    let host = if cfg!(windows) && !compare {
        port.as_os_str()
    } else {
        &native
    };
    run_suites(
        suites,
        |suite| {
            let start = Instant::now();
            let mut test = dir.join(format!("{suite}.ztst"));
            let declared = declared_cases(&fs::read(&test)?);
            let mut ok = true;
            let mut candidate_skipped = false;
            let mut candidate_xpassed = false;
            let mut candidate_na = None;
            let targets = if compare {
                vec![("native", native.as_os_str()), ("zeta", port.as_os_str())]
            } else {
                vec![("zeta", port.as_os_str())]
            };
            for (label, target) in targets {
                let work = tempfile::tempdir()?;
                fs::create_dir(work.path().join("run"))?;
                let script = work.path().join("ztst.zsh");
                let jobs = matches!(suite, "W02jobs" | "W03jobparameters");
                if cfg!(windows) && jobs {
                    let comparison = "if [[ $ZTST_flags != *d* ]] && ! $ZTST_diff $diff_out $ZTST_out $ZTST_tout; then";
                    if !source.contains(comparison) {
                        return Err(io::Error::other("missing ztst stdout comparison"));
                    }
                    let source = skip_windows_cases(&source, suite)?;
                    fs::write(&script, source.replace(comparison, concat!(
                    "\"$ZETA_TEST_XTASK\" conpty-job-output < $ZTST_tout > $ZTST_tout.norm || return 1\n",
                    "if [[ $ZTST_flags != *d* ]] && ! $ZTST_diff $diff_out $ZTST_out $ZTST_tout.norm; then"
                )))?;
                } else if cfg!(windows) && label == "zeta" && suite == "X04zlehighlight" {
                    let adapted = work.path().join("X04zlehighlight.ztst");
                    fs::write(&adapted, conpty_highlight(&fs::read_to_string(&test)?)?)?;
                    fs::write(&script, &source)?;
                    test = adapted;
                } else if cfg!(windows)
                    && (suite.starts_with('Y') || label == "zeta" && suite == "X05zleincarg")
                {
                    let setting = "ZTST_comptest=$ZTST_srcroot/Test/comptest";
                    if !source.lines().any(|line| line == setting) {
                        return Err(io::Error::other("unrecognized ztst comptest setting"));
                    }
                    let comptest = fs::read_to_string(dir.join("comptest"))?;
                    let comptest = if suite == "X05zleincarg" {
                        conpty_incarg(&comptest)?
                    } else {
                        conpty_comptest(&comptest)?
                    };
                    fs::write(work.path().join("comptest"), comptest)?;
                    fs::write(
                        &script,
                        source.replace(setting, "ZTST_comptest=$ZETA_TEST_WORK/comptest"),
                    )?;
                } else if cfg!(windows) && label == "zeta" && suite == "E01options" {
                    fs::write(&script, skip_windows_cases(&source, suite)?)?;
                } else if cfg!(windows) && label == "zeta" && suite == "D02glob" {
                    fs::write(&script, windows_glob_driver(&source)?)?;
                } else {
                    fs::write(&script, &source)?;
                }
                println!("{suite} ({label})");
                // In the job and completion suites the subject is the child in
                // the PTY. Other suites evaluate the test bodies in ztst itself.
                let interpreter = if jobs || suite.starts_with('Y') {
                    host
                } else {
                    target
                };
                #[cfg(windows)]
                let mut cmd = {
                    let mut relay = Command::new(env::current_exe()?);
                    relay.arg("suite-relay").arg(interpreter);
                    relay
                };
                #[cfg(unix)]
                let mut cmd = Command::new(interpreter);
                suite_environment(
                    &mut cmd,
                    suite,
                    label == "zeta",
                    work.path(),
                    dir.parent().unwrap(),
                    objroot,
                    &env::var_os("PATH").unwrap_or_default(),
                )?;
                cmd.arg("-f")
                    .arg(&script)
                    .arg(shell_path(&test))
                    .env("ZETA_ZSH_TEST_DIR", &dir)
                    .env("ZETA_TEST_XTASK", shell_path(&env::current_exe()?))
                    .env("ZETA_TEST_WORK", shell_path(work.path()))
                    .env("ZETA_TEST_SHELL", shell_path(Path::new(target)))
                    .stdin(Stdio::null());
                let output = runner::suite_output(&mut cmd, start, limit);
                #[cfg(windows)]
                if label == "zeta" && suite == "D02glob" {
                    let cleanup = super::execution::restore_glob_directories(work.path());
                    let removed = work.close();
                    cleanup.and(removed)?;
                }
                let output = output?;
                let test_name = shell_path(&test);
                let (status, stdout, mut result) = match &output {
                    Ok(output) => (
                        output.status.code(),
                        output.stdout.as_slice(),
                        outcome(output.status.code(), &output.stdout, &test_name),
                    ),
                    Err(partial) => (None, partial.as_slice(), Outcome::TimedOut(start.elapsed())),
                };
                let mut tally = Tally::of(stdout, declared);
                if cfg!(windows) && label == "zeta" {
                    result = windows_outcome(
                        suite,
                        stdout,
                        &test_name,
                        status,
                        result,
                        &mut tally,
                        |line| println!("{line}"),
                    );
                }
                println!("{suite} ({label}) {tally}");
                let Ok(output) = output else {
                    return Ok(result);
                };
                println!("{suite} ({label}) {result:?} ({})", output.status);
                ok &= result != Outcome::Failed;
                candidate_skipped |= label == "zeta" && result == Outcome::Skipped;
                candidate_xpassed |= label == "zeta" && result == Outcome::XPassed;
                if let Outcome::NotApplicable(n) = result {
                    candidate_na = Some(n);
                }
            }
            Ok(if !ok {
                Outcome::Failed
            } else if candidate_skipped {
                Outcome::Skipped
            } else if let Some(n) = candidate_na {
                Outcome::NotApplicable(n)
            } else if candidate_xpassed {
                Outcome::XPassed
            } else {
                Outcome::Passed
            })
        },
        |line| println!("{line}"),
    )
}

fn run_suites(
    suites: &[String],
    mut run: impl FnMut(&str) -> io::Result<Outcome>,
    mut report: impl FnMut(String),
) -> io::Result<bool> {
    let mut passed = 0;
    let mut xpassed = 0;
    let mut skipped = 0;
    let mut na = 0;
    for suite in suites {
        match run(suite)? {
            Outcome::Passed => passed += 1,
            Outcome::XPassed => xpassed += 1,
            Outcome::Skipped => skipped += 1,
            Outcome::NotApplicable(_) => na += 1,
            Outcome::Failed => (),
            Outcome::TimedOut(elapsed) => report(format!(
                "{suite} FAILED (timeout) after {:.3}s",
                elapsed.as_secs_f64()
            )),
        }
    }
    let na_note = if na > 0 {
        format!(", {na} n/a (windows)")
    } else {
        String::new()
    };
    report(format!(
        "{passed}/{} suites passed, {xpassed} xpassed, {skipped} skipped{na_note}, {} failed",
        suites.len(),
        suites.len() - passed - xpassed - skipped - na
    ));
    Ok(passed + xpassed + skipped + na == suites.len())
}

#[derive(PartialEq, Eq, Debug)]
enum Outcome {
    TimedOut(Duration),
    Passed,
    XPassed,
    Skipped,
    /// Every failed case is "not applicable on Windows" (the count of them).
    /// Not a pass: it is reported apart from passed and failed suites.
    NotApplicable(usize),
    Failed,
}

/// Cases that cannot apply on Windows, each with the reason.
const NOT_APPLICABLE_ON_WINDOWS: &[(&str, &str, &str)] = &[
    ("C02cond", "-c cond", "no character devices"),
    ("C02cond", "-g cond", "no setgid bit"),
    ("C02cond", "-k cond", "no sticky bit"),
    ("C02cond", "-u cond", "no setuid bit"),
    (
        "C02cond",
        "-r cond",
        "the case's `chmod 000` (MSYS) only sets the read-only attribute, so the \
         file's ACL still grants read; -r is mapped to the ACL",
    ),
    (
        "W02jobs",
        "fg %- with function superjob does not pick internal job as previous",
        "needs a stopped job; Windows has no stopped jobs",
    ),
    (
        "E01options",
        "RM_STAR_SILENT",
        "ConPTY can emit BEL before the painted question regardless of the original write order",
    ),
    (
        "A01grammar",
        "`exec' with -l option",
        "drive letter and .exe in argv[0]",
    ),
    (
        "A01grammar",
        "command -p in combination",
        "drive letter and .EXE in command path",
    ),
    (
        "A01grammar",
        "command -p in combination, using expansion",
        "drive letter and .EXE in command path",
    ),
    (
        "A05execution",
        "wait for stopped and continued process",
        "no stop and continue signals",
    ),
    (
        "D03procsubst",
        "proc subst fd in forked subshell closed in parent",
        "MSYS FIFO is unavailable to native processes",
    ),
    (
        "D04parameter",
        "ZSH_EXEPATH",
        "absolute path starts with a drive letter",
    ),
    (
        "Y01completion",
        "ignore backslashes when sorting completion matches",
        "backslash and pipe are forbidden in filenames",
    ),
];

/// Cases that block or cannot measure the behavior they assert through ConPTY.
const SKIP_ON_WINDOWS: &[(&str, &str)] = &[
    (
        "W02jobs",
        "fg %- with function superjob does not pick internal job as previous",
    ),
    ("E01options", "RM_STAR_SILENT"),
];
const SKIPPED_NA: &str = "not applicable on Windows";

fn skip_windows_cases(source: &str, suite: &str) -> io::Result<String> {
    let run = "      ZTST_execchunk <$ZTST_in >$ZTST_tout 2>$ZTST_terr\n";
    let mut out = source.to_owned();
    for (_, case) in SKIP_ON_WINDOWS.iter().filter(|(s, _)| *s == suite) {
        if source.matches(run).count() != 1 {
            return Err(io::Error::other("unrecognized ztst case start"));
        }
        out = source.replace(
            run,
            &format!(
                "      if [[ $ZTST_message = \"{case}\" ]]; then\n\
                 \tZTST_skip=\"{SKIPPED_NA}: $ZTST_message\"\n      else\n{run}      fi\n"
            ),
        );
    }
    Ok(out)
}

fn windows_glob_driver(source: &str) -> io::Result<String> {
    let module = "zmodload zsh/parameter\n";
    let compare =
        "      if [[ $ZTST_flags != *d* ]] && ! $ZTST_diff $diff_out $ZTST_out $ZTST_tout; then\n";
    if source.matches(module).count() != 1 || source.matches(compare).count() != 1 {
        return Err(io::Error::other("unrecognized ztst directory glob driver"));
    }
    // SeChangeNotifyPrivilege allows lookup of known paths under 000 and
    // 444. It does not allow enumerating 000 or 111. Change only the two
    // expected stdout records, leaving the suite and actual output intact.
    // The first print fills across rows (-a). The second fills down columns.
    let expected = r#"      case $ZTST_message in
        ('names inside unreadable directories can be globbed if searchable')
          print -rl -- \
            'glob.tmp/secret-d444/dir   glob.tmp/secret-d444/file' \
            'glob.tmp/secret-s444/dir   glob.tmp/secret-s444/file' \
            'glob.tmp/secret-d000/file  glob.tmp/secret-d111/file' \
            'glob.tmp/secret-d444/file  glob.tmp/secret-s000/file' \
            'glob.tmp/secret-s111/file  glob.tmp/secret-s444/file' >$ZTST_out || exit 1
          ;;
        ('glob files in readable directories inside unreadable directories')
          print -rl -- \
            'glob.tmp/secret-d000/dir/file  glob.tmp/secret-s000/dir/file' \
            'glob.tmp/secret-d111/dir/file  glob.tmp/secret-s111/dir/file' \
            'glob.tmp/secret-d444/dir/file  glob.tmp/secret-s444/dir/file' >$ZTST_out || exit 1
          ;;
      esac
"#;
    Ok(source
        .replace(
            module,
            &format!("{module}zmodload -F zsh/files b:mkdir b:chmod || exit 1\n"),
        )
        .replace(compare, &format!("{expected}{compare}")))
}

fn windows_outcome(
    suite: &str,
    stdout: &[u8],
    test: &str,
    status: Option<i32>,
    result: Outcome,
    tally: &mut Tally,
    mut report: impl FnMut(String),
) -> Outcome {
    let output = String::from_utf8_lossy(stdout);
    let mut failed_na = 0;
    let mut skipped_na = 0;
    for (_, title, reason) in NOT_APPLICABLE_ON_WINDOWS
        .iter()
        .filter(|(s, _, _)| *s == suite)
    {
        for block in case_blocks(&output).filter(|block| block.lines().next() == Some(title)) {
            let skip = format!("Test case skipped: {SKIPPED_NA}: {title}");
            if block.lines().any(|line| line == "Test successful.")
                || cases(block, test, "XPassed") == 1
            {
                report(format!("{suite}: listed n/a (windows) but passed: {title}"));
            } else if block.lines().any(|line| line == skip) {
                report(format!("{suite}: n/a (windows): {title}: {reason}"));
                skipped_na += 1;
            } else if suite != "E01options" && cases(block, test, "failed") == 1 {
                report(format!("{suite}: n/a (windows): {title}: {reason}"));
                failed_na += 1;
            }
        }
    }
    let only_na_failures = tally.failed == failed_na
        && cases(&output, test, "failed") == failed_na
        && tally.na == skipped_na;
    tally.failed -= failed_na.min(tally.failed);
    tally.na += failed_na;
    if tally.na > 0 && only_na_failures && tally.complete() {
        if result == Outcome::Passed || (status == Some(1) && tally.xpassed == 0 && failed_na > 0) {
            return Outcome::NotApplicable(tally.na);
        }
        if status == Some(1) && tally.xpassed > 0 {
            return Outcome::XPassed;
        }
    }
    result
}

#[test]
fn windows_glob_driver_uses_builtin_permissions_and_compares_real_output() {
    let compare =
        "      if [[ $ZTST_flags != *d* ]] && ! $ZTST_diff $diff_out $ZTST_out $ZTST_tout; then\n";
    let source = format!("zmodload zsh/parameter\nZTST_execchunk\n{compare}");
    let driver = windows_glob_driver(&source).unwrap();
    assert!(driver.starts_with(
        "zmodload zsh/parameter\nzmodload -F zsh/files b:mkdir b:chmod || exit 1\nZTST_execchunk\n"
    ));
    assert!(driver.ends_with(compare));
    assert_eq!(driver.matches(">$ZTST_out || exit 1").count(), 2);
    assert!(driver.contains("glob.tmp/secret-d000/file  glob.tmp/secret-d111/file"));
    assert!(driver.contains("glob.tmp/secret-d444/dir/file  glob.tmp/secret-s444/dir/file"));
    assert!(windows_glob_driver(compare).is_err());
    assert!(windows_glob_driver("zmodload zsh/parameter\n").is_err());
}

fn case_blocks(output: &str) -> impl Iterator<Item = &str> {
    let mut blocks = output.split("\nRunning test: ");
    let first = blocks
        .next()
        .and_then(|block| block.strip_prefix("Running test: "));
    first.into_iter().chain(blocks)
}

#[test]
fn windows_exceptions_keep_their_own_verdicts() {
    fn assess(
        suite: &str,
        output: &str,
        declared: usize,
        code: i32,
    ) -> (Outcome, Tally, Vec<String>) {
        let stdout = output.as_bytes();
        let status = Some(code);
        let result = outcome(status, stdout, "test.ztst");
        let mut tally = Tally::of(stdout, declared);
        let mut lines = vec![];
        let result = windows_outcome(
            suite,
            stdout,
            "test.ztst",
            status,
            result,
            &mut tally,
            |line| lines.push(line),
        );
        (result, tally, lines)
    }

    let failed = "Running test: ZSH_EXEPATH\ntest.ztst: test failed.\n";
    let passed = "Running test: ZSH_EXEPATH\nTest successful.\ntest.ztst: all tests successful.\n";
    let xpassed = "Running test: cleanup\ntest.ztst: test XPassed.\n";
    let other = "Running test: ZSH_EXEPATH extra\ntest.ztst: test failed.\n";
    let (result, tally, lines) = assess("D04parameter", failed, 1, 1);
    assert_eq!(result, Outcome::NotApplicable(1));
    assert_eq!((tally.matched, tally.failed, tally.na), (0, 0, 1));
    assert!(lines[0].contains("absolute path starts with a drive letter"));
    let (result, tally, lines) = assess("D04parameter", passed, 1, 0);
    assert_eq!(result, Outcome::Passed);
    assert_eq!((tally.matched, tally.na), (1, 0));
    assert_eq!(
        lines,
        ["D04parameter: listed n/a (windows) but passed: ZSH_EXEPATH"]
    );
    assert_eq!(
        assess("D04parameter", &format!("{failed}{xpassed}"), 2, 1).0,
        Outcome::XPassed
    );
    assert_eq!(
        assess("D04parameter", &format!("{failed}{other}"), 2, 1).0,
        Outcome::Failed
    );
    assert_eq!(assess("D04parameter", failed, 2, 1).0, Outcome::Failed);
    // A skip that the list does not know keeps the suite's own verdict.
    let unlisted = format!("Running test: other\nTest case skipped: {SKIPPED_NA}: other\n{failed}");
    assert_eq!(assess("D04parameter", &unlisted, 2, 1).0, Outcome::Failed);
    assert_eq!(assess("D04parameter", failed, 1, 3).0, Outcome::Failed);
    assert_eq!(assess("C02cond", failed, 1, 1).0, Outcome::Failed);
    for (suite, title) in [
        ("A01grammar", "`exec' with -l option"),
        ("A01grammar", "command -p in combination"),
        ("A01grammar", "command -p in combination, using expansion"),
        ("A05execution", "wait for stopped and continued process"),
        (
            "D03procsubst",
            "proc subst fd in forked subshell closed in parent",
        ),
        (
            "Y01completion",
            "ignore backslashes when sorting completion matches",
        ),
    ] {
        let failed = format!("Running test: {title}\ntest.ztst: test failed.\n");
        assert_eq!(assess(suite, &failed, 1, 1).0, Outcome::NotApplicable(1));
    }

    let run = "      ZTST_execchunk <$ZTST_in >$ZTST_tout 2>$ZTST_terr\n";
    for &(suite, case) in SKIP_ON_WINDOWS {
        let driver = skip_windows_cases(run, suite).unwrap();
        assert!(driver.contains(&format!("if [[ $ZTST_message = \"{case}\" ]]; then")));
        assert!(driver.contains(&format!("else\n{run}      fi\n")));
        let skipped = format!(
            "Running test: {case}\nTest case skipped: {SKIPPED_NA}: {case}\ntest.ztst: all tests successful.\n"
        );
        assert_eq!(assess(suite, &skipped, 1, 0).0, Outcome::NotApplicable(1));
        assert_eq!(assess(suite, &skipped, 2, 1).0, Outcome::Failed);
        let failed = format!("Running test: {case}\ntest.ztst: test failed.\n");
        let expected = if suite == "E01options" {
            Outcome::Failed
        } else {
            Outcome::NotApplicable(1)
        };
        assert_eq!(assess(suite, &failed, 1, 1).0, expected);
        assert!(skip_windows_cases("", suite).is_err());
    }
    assert_eq!(skip_windows_cases(run, "W03jobparameters").unwrap(), run);
    let mut lines = vec![];
    let ok = run_suites(
        &["C02cond".into(), "A01x".into()],
        |s| {
            Ok(if s == "C02cond" {
                Outcome::NotApplicable(4)
            } else {
                Outcome::Passed
            })
        },
        |l| lines.push(l),
    )
    .unwrap();
    assert!(ok);
    assert_eq!(
        lines,
        ["1/2 suites passed, 0 xpassed, 0 skipped, 1 n/a (windows), 0 failed"]
    );
}

#[test]
fn build_tree_requires_its_own_test_modules() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let build = dir.path().join("build/zsh");
    let native = build.join("Src/zsh");
    fs::create_dir_all(source.join("Test/Modules")).unwrap();
    let error = object_root(&native, &source).unwrap_err().to_string();
    assert!(error.contains(&shell_path(&build.join("Test/Modules"))));
    assert!(error.contains("install.modules"));
    fs::create_dir_all(build.join("Test/Modules")).unwrap();
    assert_eq!(object_root(&native, &source).unwrap(), build);
}

#[test]
fn installed_shell_does_not_require_a_build_tree() {
    let dir = tempfile::tempdir().unwrap();
    for native in [Path::new("zsh"), &dir.path().join("bin/zsh")] {
        assert_eq!(object_root(native, dir.path()).unwrap(), dir.path());
    }
}

#[test]
#[cfg(windows)]
fn driver_preserves_shell_expanded_arguments_for_msys() {
    let mut cmd = Command::new("driver");
    configure_driver(&mut cmd, Path::new("work"));
    assert!(cmd.get_envs().any(|(key, value)| {
        key == "MSYS" && value == Some(OsStr::new("winsymlinks:nativestrict noglob"))
    }));
}

#[test]
fn colour_suites_start_with_the_same_terminal_on_both_targets() {
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path().join("bin");
    let db = tools.path().join("share/terminfo");
    for (suite, bucket) in [("X04zlehighlight", "78"), ("V15nearcolor", "x")] {
        let entry = db.join(bucket).join("xterm-256color");
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        // A term(5) header, padded name and fourteen numeric capabilities.
        let mut data = [0x11au16, 2, 0, 14, 0, 0, b'x' as u16]
            .map(u16::to_le_bytes)
            .concat();
        data.extend([0xff; 26]);
        for colors in [8u16, 256] {
            let bytes = [data.as_slice(), &colors.to_le_bytes()].concat();
            fs::write(&entry, bytes).unwrap();
            assert_eq!(colour_database(bin.as_os_str()).is_some(), colors == 256);
        }
        for candidate in [true, false] {
            let work = tempfile::tempdir().unwrap();
            let mut cmd = Command::new("driver");
            suite_environment(
                &mut cmd,
                suite,
                candidate,
                work.path(),
                Path::new("source"),
                Path::new("build"),
                bin.as_os_str(),
            )
            .unwrap();
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == "TERM" && v == Some("xterm-256color".as_ref()))
            );
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == "TERMINFO_DIRS" && v == Some(OsStr::new(&shell_path(&db))))
            );
            assert!(!cmd.get_envs().any(|(k, _)| k == "TERMINFO"));
        }
        fs::OpenOptions::new()
            .write(true)
            .open(&entry)
            .unwrap()
            .set_len(65537)
            .unwrap();
        assert!(colour_database(bin.as_os_str()).is_none());
        fs::remove_file(entry).unwrap();
    }
}

#[test]
fn module_suite_uses_private_candidate_metadata_only() {
    for (suite, candidate) in [
        ("V01zmodload", true),
        ("V01zmodload", false),
        ("P01privileged", true),
        ("C02cond", true),
    ] {
        let work = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("driver");
        suite_environment(
            &mut cmd,
            suite,
            candidate,
            work.path(),
            Path::new("source"),
            Path::new("build"),
            OsStr::new(""),
        )
        .unwrap();
        let vars: std::collections::BTreeMap<_, _> = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?, v?.to_str()?)))
            .collect();
        for key in [
            "TERM",
            "TERMINFO",
            "TERMINFO_DIRS",
            "ZSH_TEST_UNPRIVILEGED_UID",
            "ZSH_TEST_UNPRIVILEGED_GID",
        ] {
            assert!(!vars.contains_key(key));
        }
        let config = work.path().join("config.modules");
        assert_eq!(vars["ZETA_TEST_ROOT"], "source");
        if suite != "V01zmodload" || !candidate {
            assert!(!vars.contains_key("ZETA_TEST_MODULE_ROOT"));
            assert_eq!(vars["ZETA_TEST_OBJROOT"], "build");
            assert!(!config.exists());
            continue;
        }
        assert_eq!(vars["ZETA_TEST_OBJROOT"], shell_path(work.path()));
        assert_eq!(vars["ZETA_TEST_MODULE_ROOT"], shell_path(work.path()));
        let config = fs::read_to_string(config).unwrap();
        assert_eq!(config.lines().count(), zeta_exec::module_catalog().count());
        let mut names = std::collections::BTreeSet::new();
        let mut ends_with_dependency = false;
        for line in config.lines() {
            let mut fields = line.split_whitespace();
            let name = fields.next().unwrap().strip_prefix("name=").unwrap();
            assert!(zeta_exec::compat::module_known(name));
            assert!(names.insert(name));
            let file = fields.next().unwrap().strip_prefix("modfile=").unwrap();
            let descriptor =
                fs::read_to_string(Path::new(vars["ZETA_TEST_MODULE_ROOT"]).join(file)).unwrap();
            if name == "zsh/zftp" {
                assert!(descriptor.contains("moddeps=\"zsh/net/tcp\""));
            }
            ends_with_dependency = !descriptor
                .trim()
                .rsplit('\n')
                .next()
                .unwrap()
                .strip_prefix("moddeps=")
                .unwrap()
                .trim_matches('"')
                .is_empty();
            assert_eq!(fields.next(), Some("link=static"));
            assert_eq!(fields.next(), Some("auto=yes"));
            if name == "zsh/files" {
                assert_eq!(fields.next(), Some("load=no"));
            }
        }
        assert!(ends_with_dependency);
    }
}

#[test]
fn driver_reports_cases_and_continues_after_a_mismatch() {
    let mut cmd = Command::new("driver");
    configure_driver(&mut cmd, Path::new("work"));
    for name in ["ZTST_verbose", "ZTST_continue"] {
        assert!(
            cmd.get_envs()
                .any(|(key, value)| key == name && value == Some(OsStr::new("1")))
        );
    }
}

#[test]
fn suite_timeout_configuration() {
    assert_eq!(timeout(None).unwrap().as_secs(), 300);
    assert_eq!(timeout(Some("7".as_ref())).unwrap().as_secs(), 7);
    for bad in ["0", "-1", "", "1.5", "18446744073709551616"] {
        assert!(timeout(Some(bad.as_ref())).is_err());
    }
}

#[test]
fn timeout_fails_run_and_next_suite_still_runs() {
    let mut lines = vec![];
    let mut visited = vec![];
    let success = run_suites(
        &["A01slow".into(), "B02fast".into()],
        |name| {
            visited.push(name.to_owned());
            Ok(if name == "A01slow" {
                Outcome::TimedOut(Duration::from_millis(1250))
            } else {
                Outcome::Passed
            })
        },
        |line| lines.push(line),
    )
    .unwrap();
    assert!(!success);
    assert_eq!(visited, ["A01slow", "B02fast"]);
    assert_eq!(
        lines,
        [
            "A01slow FAILED (timeout) after 1.250s",
            "1/2 suites passed, 0 xpassed, 0 skipped, 1 failed"
        ]
    );
}

/// The cases of a suite file: the status lines in its `%test` section.
pub(super) fn declared_cases(source: &[u8]) -> usize {
    let mut active = false;
    let mut count = 0;
    for line in source.split(|&b| b == b'\n') {
        if line.starts_with(b"%") {
            active = line.trim_ascii_end() == b"%test";
        }
        let digits = line.iter().take_while(|b| b.is_ascii_digit()).count();
        let status = digits.max(usize::from(line.starts_with(b"-")));
        if active && status > 0 {
            let flags = line[status..]
                .iter()
                .take_while(|b| b.is_ascii_alphabetic());
            let after = line.get(status + flags.count());
            count += usize::from(matches!(after, None | Some(b':' | b'\r')));
        }
    }
    count
}

/// How many of the declared cases matched, from what the driver printed. Also
/// for a suite that was cut off: a case without a result counts as failed.
#[derive(Default, Debug)]
struct Tally {
    declared: usize,
    matched: usize,
    failed: usize,
    xpassed: usize,
    skipped: usize,
    /// Failed or skipped cases classified as not applicable.
    na: usize,
}

impl Tally {
    fn of(stdout: &[u8], declared: usize) -> Self {
        let output = String::from_utf8_lossy(stdout);
        let mut tally = Self {
            declared,
            ..Self::default()
        };
        for block in case_blocks(&output) {
            let has = |text: &str| block.lines().any(|line| line.trim_end().ends_with(text));
            *if has("Test successful.") || has("Test failed, as expected.") {
                &mut tally.matched
            } else if has(": test XPassed.") {
                &mut tally.xpassed
            } else if block.contains(&format!("\nTest case skipped: {SKIPPED_NA}: ")) {
                &mut tally.na
            } else if block.contains("\nTest case skipped: ") {
                &mut tally.skipped
            } else {
                &mut tally.failed
            } += 1;
        }
        tally
    }

    fn unstarted(&self) -> usize {
        let started = self.matched + self.failed + self.xpassed + self.skipped + self.na;
        self.declared.saturating_sub(started)
    }

    /// Every declared case has a verdict other than failure.
    fn complete(&self) -> bool {
        self.matched + self.skipped + self.xpassed + self.na == self.declared
    }
}

impl std::fmt::Display for Tally {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}/{} cases matched, {} failed, {} xpassed, {} skipped, {} not started",
            self.matched,
            self.declared,
            self.failed,
            self.xpassed,
            self.skipped,
            self.unstarted()
        )?;
        match self.na {
            0 => Ok(()),
            n => write!(f, ", {n} not applicable"),
        }
    }
}

/// The figures of a line that a [`Tally`] was written as.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) struct TallyCounts {
    pub(super) matched: usize,
    pub(super) cases: usize,
    pub(super) unstarted: usize,
}

pub(super) fn tally_counts(line: &str) -> Option<TallyCounts> {
    let (matched, rest) = line.split_once('/')?;
    let (cases, rest) = rest.split_once(" cases matched, ")?;
    let mut unstarted = None;
    for (n, part) in rest.split(", ").enumerate() {
        let (count, what) = part.split_once(' ')?;
        let count = count.parse::<usize>().ok()?;
        let expected = [
            "failed",
            "xpassed",
            "skipped",
            "not started",
            "not applicable",
        ];
        if expected.get(n) != Some(&what) {
            return None;
        }
        if what == "not started" {
            unstarted = Some(count);
        }
    }
    Some(TallyCounts {
        matched: matched.parse().ok()?,
        cases: cases.parse().ok()?,
        unstarted: unstarted?,
    })
}

#[cfg(test)]
#[test]
fn a_tally_is_read_back_from_its_line() {
    let mut tally = Tally {
        declared: 26,
        matched: 17,
        failed: 2,
        xpassed: 1,
        skipped: 1,
        na: 0,
    };
    let counts = TallyCounts {
        matched: 17,
        cases: 26,
        unstarted: 5,
    };
    assert_eq!(tally_counts(&tally.to_string()), Some(counts));
    tally.na = 3;
    let line = tally.to_string();
    assert!(
        line.ends_with(", 2 not started, 3 not applicable"),
        "{line}"
    );
    assert_eq!(
        tally_counts(&line),
        Some(TallyCounts {
            unstarted: 2,
            ..counts
        })
    );
    for other in [
        "",
        "Passed (exit status: 0)",
        "17/26 cases matched",
        "17/26 cases matched, 2 failed, 1 xpassed, 1 skipped",
        "17/26 cases matched, 2 failed, 1 skipped, 1 xpassed, 5 not started",
        "x/26 cases matched, 2 failed, 1 xpassed, 1 skipped, 5 not started",
        "17/26 cases matched, 2 failed, 1 xpassed, 1 skipped, 5 not started, 1 more",
    ] {
        assert_eq!(tally_counts(other), None, "{other}");
    }
}

/// The cases ztst reports as `<suite>: test <result>.`
fn cases(output: &str, test: &str, result: &str) -> usize {
    let line = format!("{test}: test {result}.");
    output.lines().filter(|l| *l == line).count()
}

fn outcome(status: Option<i32>, stdout: &[u8], test: &str) -> Outcome {
    let output = String::from_utf8_lossy(stdout);
    let last = output
        .lines()
        .last()
        .and_then(|line| line.strip_prefix(test));
    match (status, last) {
        (Some(0), Some(": all tests successful.")) => Outcome::Passed,
        (Some(2), Some(msg)) if msg.starts_with(": skipped (") && msg.ends_with(')') => {
            Outcome::Skipped
        }
        // ztst exits with 1 for a case that was expected to fail and passed
        // (ZTST_testxpassed). One real failure beside it keeps the suite failed.
        (Some(1), _)
            if cases(&output, test, "XPassed") > 0 && cases(&output, test, "failed") == 0 =>
        {
            Outcome::XPassed
        }
        _ => Outcome::Failed,
    }
}

#[cfg(test)]
#[test]
fn every_suite_reports_its_case_count_even_when_cut_off() {
    let source = concat!(
        "%prep\n0:not a case\n%test\n  a\n0:one\n>1\n\n  b\n-Df:two\n\n  c\r\n1:three\r\n\n",
        "  d\n0q\n\n  e\n127:five\n0 no\n#0:no\n>0:no\n%clean\n0:no\n"
    );
    assert_eq!(declared_cases(source.as_bytes()), 5);
    let whole = concat!(
        "s.ztst: starting.\nRunning test: one\nTest successful.\n",
        "Running test: two\nTest failed, as expected.\n",
        "Running test: three\nTest s.ztst failed: bad status\nWas testing: three\ns.ztst: test failed.\n",
        "Running test: four\nTest case skipped: no reason\nRunning test: five\ns.ztst: test XPassed.\n"
    );
    assert_eq!(
        Tally::of(whole.as_bytes(), 5).to_string(),
        "2/5 cases matched, 1 failed, 1 xpassed, 1 skipped, 0 not started"
    );

    let cut = &whole[..whole.find("Test s.ztst failed").unwrap()];

    assert_eq!(
        Tally::of(cut.as_bytes(), 5).to_string(),
        "2/5 cases matched, 1 failed, 0 xpassed, 0 skipped, 2 not started"
    );
}

#[cfg(test)]
#[test]
fn process_substitution_suite_is_not_skipped_for_want_of_a_config() {
    for candidate in [true, false] {
        let work = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("driver");
        suite_environment(
            &mut cmd,
            "D03procsubst",
            candidate,
            work.path(),
            Path::new("source"),
            Path::new("build"),
            OsStr::new(""),
        )
        .unwrap();
        let root = cmd
            .get_envs()
            .find(|(key, _)| *key == "ZETA_TEST_OBJROOT")
            .and_then(|(_, value)| value)
            .unwrap();
        let config = fs::read_to_string(Path::new(root).join("config.h")).unwrap_or_default();
        assert_eq!(config.contains("#define HAVE_FIFOS"), candidate);
    }
}

#[cfg(test)]
#[test]
fn a_host_without_named_references_is_refused_with_one_message() {
    let comptest = "%prep\n  if zmodload zsh/zpty; then\n    . $ZTST_comptest\n    comptestinit\n";
    assert!(needs_development_host("Y01completion", comptest));
    assert!(needs_development_host("X01zleemacs", comptest));
    assert!(needs_development_host("W02jobs", "zpty -r zsh | sed\n"));
    assert!(!needs_development_host("W03jobparameters", "%prep\n"));
    assert!(!needs_development_host("A01grammar", "# comptest\n"));

    let host = OsStr::new("/usr/bin/zsh");
    let text = host_refusal(host, &["W02jobs", "Y01completion"], false).unwrap();
    for part in [
        "/usr/bin/zsh",
        "W02jobs, Y01completion",
        "local -n",
        "ZETA_ORACLE_ZSH",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_eq!(host_refusal(host, &["Y01completion"], true), None);
    assert_eq!(host_refusal(host, &[], false), None);
}

#[cfg(test)]
#[test]
fn conpty_buffer_filter_precedes_upstream_record_matching() {
    let split = "  logs=(${(s:<WIDGET>:)log})";
    let comparison = r"[[ $log = *$'</LBUFFER>\r\n<RBUFFER>'* ]]";
    let source = format!("{split}\n{comparison}");
    let adapted = conpty_comptest(&source).unwrap();
    // Every row end, not only the LBUFFER record: Y02 records such as
    // INSERT_POSITIONS end in the same ConPTY erase, or in an erase and a
    // move to column 1 in place of the CRLF; COMPADD may hold an erase
    // and a move elsewhere. The rules run in this order.
    let lines: Vec<&str> = adapted.lines().collect();
    assert_eq!(
        lines[..4],
        [
            r"  local __e=$'\e'",
            r"  log=${log//${__e}\[K$'\r\n'/$'\r\n'}",
            r"  log=${log//${__e}\[K(${__e}\[\?25[hl])#${__e}\[<->\;1H(${__e}\[\?25[hl])#/$'\r\n'}",
            r"  log=${log//${__e}\[K(${__e}\[\?25[hl]|${__e}\[<->\;<->H)#/}",
        ]
    );
    assert!(adapted.ends_with(&source));
    assert!(conpty_comptest(comparison).is_err());
}

#[cfg(test)]
#[test]
fn conpty_job_lines_preserve_text_and_unknown_controls() {
    assert_eq!(
        job_output(b"\x1b[?9001h\x1b[2;1Hone\x1b[4;1Htwo\r\n\x1b[?25h"),
        b"one\ntwo\n"
    );
    assert_eq!(job_output(b"\x1b]0;title\x07\x1b[?25h"), b"");
    assert_eq!(job_output(b"bad\x1b[99z"), b"bad\x1b[99z\n");
    // A line left blank by the removed controls goes, as ztst drops blanks.
    assert_eq!(
        job_output(b"\x1b[?25l\r\ndisown: no current job\x1b[5;1H\x1b[?25h"),
        b"disown: no current job\n"
    );
    assert_eq!(job_output(b"a\r\n\r\n\x1b[?25l\r\nb\r\n"), b"a\nb\n");
}
#[cfg(test)]
#[test]
fn suite_selection_rejects_paths_and_empty_lists() {
    assert_eq!(
        names(OsStr::new("W02jobs,Y01completion")).unwrap(),
        ["W02jobs", "Y01completion"]
    );
    for bad in ["", "Y01/../foo", "W02jobs,", "../W03jobparameters"] {
        assert!(names(OsStr::new(bad)).is_err());
    }
}

#[cfg(test)]
#[test]
fn all_suites_are_discovered_in_filename_order() {
    let dir = tempfile::tempdir().unwrap();
    assert!(discover(dir.path()).is_err());
    for entry in ["Z01test.ztst", "ztst.zsh", "A01test.ztst"] {
        fs::write(dir.path().join(entry), "").unwrap();
    }
    fs::create_dir(dir.path().join("B01empty.ztst")).unwrap();
    assert_eq!(discover(dir.path()).unwrap(), ["A01test", "Z01test"]);
    assert_eq!(
        names(OsStr::new("A01test,Z01is-at-least")).unwrap(),
        ["A01test", "Z01is-at-least"]
    );
}

#[cfg(test)]
#[test]
fn driver_must_finish_to_claim_a_pass_or_skip() {
    let ok = b"s.ztst: all tests successful.\r\n";
    let skip = b"s.ztst: skipped (missing module)\n";
    assert_eq!(outcome(Some(0), ok, "s.ztst"), Outcome::Passed);
    assert_eq!(outcome(Some(2), skip, "s.ztst"), Outcome::Skipped);
    assert_eq!(
        outcome(Some(2), b"syntax error\n", "s.ztst"),
        Outcome::Failed
    );
    assert_eq!(
        outcome(Some(0), b"Test successful.\n", "s.ztst"),
        Outcome::Failed
    );
    assert_eq!(outcome(Some(0), ok, "other.ztst"), Outcome::Failed);
    assert_eq!(outcome(None, ok, "s.ztst"), Outcome::Failed);
}

#[test]
fn xpassed_suite_is_counted_separately_and_reported() {
    // As ZTST_testxpassed and ZTST_testfailed in zsh's Test/ztst.zsh print them.
    let xpassed = "s.ztst: starting.\nTest s.ztst was expected to fail, but passed.\n\
                   Was testing: a known failure\ns.ztst: test XPassed.\n";
    let failed = "Test s.ztst failed: bad status 1, expected 0 from:\n  false\n\
                  s.ztst: test failed.\n";
    let both = format!("{xpassed}{failed}");
    let result = |status, text: &str| outcome(status, text.as_bytes(), "s.ztst");
    assert_eq!(result(Some(1), xpassed), Outcome::XPassed);
    assert_eq!(result(Some(1), &both), Outcome::Failed);
    assert_eq!(result(Some(1), failed), Outcome::Failed);
    assert_eq!(result(Some(139), xpassed), Outcome::Failed);
    assert_eq!(result(None, xpassed), Outcome::Failed);
    assert_eq!(
        outcome(Some(1), xpassed.as_bytes(), "t.ztst"),
        Outcome::Failed
    );
    let mut lines = vec![];
    let success = run_suites(
        &["s".into()],
        |_| Ok(Outcome::XPassed),
        |line| lines.push(line),
    )
    .unwrap();
    assert!(success);
    assert_eq!(lines, ["0/1 suites passed, 1 xpassed, 0 skipped, 0 failed"]);
}

#[test]
fn screen_comparison_preserves_colour_attribute_and_column() {
    let make = |style: &str, col: u8| {
        let stream = format!(
            "\x1b[2J\x1b[2;1H{SCREEN_MARKER}\r\n\x1b[?25l\x1b[3;1H\x1b[34mold\x1b[3;1H\x1b[2K\x1b[3;{col}H\x1b[{style}mhi\x1b[?25h\x1b[0m\x1b[4;1H{SCREEN_MARKER}"
        );
        zeta_exec::zle::replay_screen(stream.as_bytes(), SCREEN_MARKER, true).unwrap()
    };
    let want = "0m1mCDE|31|hi\n";
    assert_eq!(make("1;31", 1), want);
    assert_ne!(make("1;32", 1), want);
    assert_ne!(make("31", 1), want);
    assert_ne!(make("1;31", 2), want);
}

#[test]
fn screen_replay_scrolls_erases_lines_and_ends_a_style() {
    let show = |body: &str, styled| {
        let stream = format!("\x1b[2J{SCREEN_MARKER}{body}{SCREEN_MARKER}");
        zeta_exec::zle::replay_screen(stream.as_bytes(), SCREEN_MARKER, styled).unwrap()
    };
    let scrolled = "\x1b[24;1Hlast\r\nnext\x1b[23;1H\x1b[2KL\x1b[24;1H\r\n";
    assert_eq!(show(scrolled, false), "L\nnext\n");
    let coloured = "\x1b[2;1H\x1b[31ma\x1b[0mb\r\n";
    assert_eq!(show(coloured, true), "0mCDE|31|a0mb\n");
}
