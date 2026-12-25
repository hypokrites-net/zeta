// Follows zsh Src/exec.c (execlist, execpline, execpline2) and Src/jobs.c
// (storepipestats). Paul Falstad's zsh notice applies; see THIRD-PARTY-NOTICES.md.
#[cfg(feature = "trace-keys")]
mod keytrace;
macro_rules! key_span {
    ($category:ident) => {
        #[cfg(feature = "trace-keys")]
        let _span = crate::keytrace::span(crate::keytrace::Category::$category);
    };
}

macro_rules! opt {
    ($name:literal) => {
        const { crate::builtins::OptionId::from_name($name) }
    };
}
mod alias_scan;
mod arithmetic;
mod attr;
mod builtins;
mod cache;
mod clock;
mod pcre;
mod sched;
mod second_shell;
mod subscript;
mod watch;
mod zprof;
#[cfg(feature = "pty-driver")]
pub use cache::create_private_dir;
pub use cache::{clear_cache, file_parse_count};
mod bounds;
mod commands;
mod expansion;
mod fc;
mod files;
mod fpath;
mod functions;
mod modules;
mod session;
mod zutil;
mod zwc;
pub use session::{InputResult, Interactive};
mod glob;
mod jobs;
mod modifiers;
mod zpty;
pub use zpty::read_cooked_line;
mod ztie;
pub use jobs::execute_worker;
#[cfg(any(windows, target_os = "linux"))]
mod capabilities;
pub mod compat;
pub mod history;
#[cfg(any(windows, target_os = "linux"))]
mod limits;
mod noexec;
mod open_file;
mod output;
mod own;
pub use noexec::{check_noexec, check_noexec_diagnostic};
use open_file::start_directory;
mod netsig;
mod params;
mod pattern;
mod platform;
mod privileges;
#[cfg(feature = "pty-driver")]
pub use modules::{module_catalog, terminfo_colors};
pub use netsig::start as start_signals;
#[cfg(all(unix, feature = "pty-driver"))]
pub use platform::SpareTerminal;
pub use platform::own_descriptors;
#[cfg(feature = "pty-driver")]
pub use platform::suite::SuiteTree;
#[cfg(feature = "pty-driver")]
pub use platform::{drive_pty, drive_pty_with_args};
mod redirect;
mod script_file;
#[cfg(target_os = "linux")]
pub use limits::limited_exec;
#[cfg(target_os = "linux")]
pub use platform::account;
mod signals;
#[cfg(windows)]
mod stand_ins;
mod temp;
mod test_words;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod unix_tools;

#[cfg(test)]
mod control_status_tests {
    use super::tests::{eval, eval_at, expect};

    #[test]
    fn return_without_a_caller_exits_through_the_exit_trap() {
        for body in [
            "return 3",
            "if true; then return 3; fi",
            "eval 'return 3'",
            "{ return 3 } always { print inner }",
        ] {
            expect(
                &format!("{{ {body} }} always {{ print t }}; print end"),
                3,
                "",
            );
        }
        expect(
            "trap 'print T' EXIT; { return 3 } always { print t }",
            3,
            "T\n",
        );
        expect("({ return 3 } always { print t }); print $?", 0, "3\n");
        expect(
            "x=$({ return 3 } always { print t }); print $? $x",
            0,
            "3\n",
        );
    }

    #[test]
    fn return_to_a_caller_runs_cleanup() {
        let body = "{ return 3 } always { print t }; print end";
        expect(&format!("f() {{ {body} }}; f; print $?"), 0, "t\n3\n");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("body"), body).unwrap();
        let (status, out, err) = eval_at(". ./body; print $?", dir.path());
        assert_eq!((status.last, out.as_str(), err.as_str()), (0, "t\n3\n", ""));
    }

    #[test]
    fn return_at_a_prompt_does_not_leave_the_shell() {
        for (options, expected) in [
            (&["interactive", "shinstdin"][..], "t\n"),
            (&["interactive"], ""),
            (&["shinstdin"], ""),
        ] {
            let mut shell = super::new_runtime("zsh", std::env::temp_dir(), &[]);
            for option in options {
                shell.options.insert(option);
            }
            let (status, out, _) = super::tests::eval_in("{ return 3 } always { print t }", shell);
            assert_eq!((status.last, out.as_str()), (3, expected), "{options:?}");
        }
    }

    #[test]
    fn invalid_loop_control_is_a_clearable_error() {
        for command in ["break", "continue"] {
            for (script, code, output) in [
                (
                    "{ CMD } always { print t$TRY_BLOCK_ERROR }; print end",
                    1,
                    "t1\n",
                ),
                (
                    "{ CMD } always { print t$TRY_BLOCK_ERROR; TRY_BLOCK_ERROR=0 }; print end",
                    0,
                    "t1\nend\n",
                ),
                ("trap 'print T' EXIT; CMD; print end", 1, ""),
                ("trap 'print T' EXIT; true | CMD; print end", 1, ""),
            ] {
                let source = script.replace("CMD", command);
                let (status, out, err) = eval(&source);
                assert_eq!((status.last, out.as_str()), (code, output), "{source}");
                assert!(
                    err.contains("not in for, while, until, select, or repeat loop"),
                    "{err}"
                );
            }
        }
    }

    #[test]
    fn a_count_that_is_not_positive_is_a_clearable_error_too() {
        for (script, code, output) in [
            (
                "{ break 0 } always { print t$TRY_BLOCK_ERROR }; print end",
                1,
                "t1\n",
            ),
            (
                "for x in 1 2; do { continue -1 } always { TRY_BLOCK_ERROR=0 }; print in; done; print end",
                0,
                "in\nin\nend\n",
            ),
            ("eval 'break 0; print no'; print end $?", 0, "end 1\n"),
            ("f() { break 0; print no }; f; print end", 1, ""),
        ] {
            let (status, out, err) = eval(script);
            assert_eq!((status.last, out.as_str()), (code, output), "{script}");
            assert!(err.contains("argument is not positive"), "{err}");
        }
    }

    #[test]
    fn return_in_a_trap_of_the_script_ends_it_with_its_status() {
        for script in [
            "trap 'return 5' ZERR; false; print end",
            "trap 'eval \"return 5\"' ZERR; false; print end",
            "trap '{ return 5 } always { print t }' ZERR; false; print end",
        ] {
            let (status, out, _) = eval(script);
            assert_eq!((status.last, out.as_str()), (5, ""), "{script}");
        }
    }

    #[test]
    fn a_job_in_the_background_leaves_pipestatus() {
        for start in ["coproc true", "coproc true | x=1", ": &"] {
            let sep = if start.ends_with('&') { "" } else { ";" };
            // Unit tests have no worker program: only what is printed counts.
            let (_, out, _) = eval(&format!("true | false; {start}{sep} print $? $pipestatus"));
            assert_eq!(out.get(1..), Some(" 0 1\n"), "{start}");
        }
    }

    #[test]
    fn standalone_expressions_and_assignments_preserve_pipestatus() {
        for (cmd, code) in [("x=1", 0), ("[[ a = b ]]", 1), ("(( 0 ))", 1)] {
            expect(
                &format!("{cmd}; print $? $pipestatus"),
                0,
                &format!("{code}\n"),
            );
            expect(
                &format!("true | false; {cmd}; print $? $pipestatus"),
                0,
                &format!("{code} 0 1\n"),
            );
        }
    }

    #[test]
    fn only_assignment_tails_drop_out_of_pipeline_status() {
        for (pipe, result) in [
            ("false | x=1", "1 1\n"),
            ("exit 4 | x=1", "4 4\n"),
            ("true | false | x=1", "1 0 1\n"),
            ("trap 'print T' ZERR; exit 4 | x=1", "T\n4 0\n"),
            ("trap 'false | true' ZERR; exit 4 | x=1", "4 1 0\n"),
            ("(exit 4) | [[ a = a ]]", "0 4 0\n"),
            ("(exit 4) | (( 1 ))", "0 4 0\n"),
        ] {
            expect(&format!("{pipe}; print $? $pipestatus"), 0, result);
        }
        expect("false | x=1; print $x", 0, "1\n");
        // sh runs the last part in a process of its own.
        expect(
            "emulate sh; false | x=1; print $? ${pipestatus[@]}",
            0,
            "0 1 0\n",
        );
    }
}
mod timing;
mod version;
pub use version::{PUBLIC_BUILD, ZSH_PATCHLEVEL, ZSH_VERSION};
mod word;
pub mod zle;
mod zone;

use params::{Data, Parameter, Saved};
use platform::Descriptors;
use redirect::{Connected, Direction, Redirections};
use script_file::ScriptText;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fmt,
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
    thread,
};
use zeta_lex::nice_text;
use zeta_parse::{ParseSource, SourceEncoding, ast::*};
use zone::Zone;

#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    pub last: i32,
    /// Stage statuses in source order, before applying a leading '!'.
    pub pipeline: Vec<i32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Jump {
    Exit,
    DeferredExit(i32),
    ExpansionExit,
    Funcnest,
    EndEval,
    EndInput,
    Return,
    /// A trap function can set both the error and the return flags.
    TrapReturn,
    /// SIGINT and SIGQUIT set the interrupt flag, which eval cannot clear.
    TrapInterrupt,
    /// Eval cleared the trap's error and left the enclosing return in effect.
    EvalTrapReturn,
    ErrReturn {
        trapped: bool,
    },
    Break(usize),
    Continue(usize),
    Unsupported,
    /// Work nested deeper than the shell can follow. Its result is missing, so
    /// what stands around it, up to the script, must not go on without it.
    TooDeep,
}
/// zsh leaves in several ways. `exit` unwinds every function, ERR_EXIT and
/// `${name?}` end the process where they are, and a child or a failed `exec`
/// goes without any trap.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExitTraps {
    All,
    Innermost,
    Skipped,
}
impl Jump {
    /// Whether the shell around a subshell that ended with this ends too.
    fn leaves_subshell(self) -> bool {
        matches!(self, Self::Unsupported | Self::TooDeep)
    }
    fn exits(self) -> bool {
        matches!(self, Self::Exit | Self::ExpansionExit)
    }
    /// Whether a command whose words did this does not run.
    fn ends_command(self) -> bool {
        !matches!(
            self,
            Self::Return | Self::EvalTrapReturn | Self::Break(_) | Self::Continue(_)
        )
    }
    fn is_expansion_error(self) -> bool {
        matches!(
            self,
            Self::ExpansionExit
                | Self::Funcnest
                | Self::EndEval
                | Self::EndInput
                | Self::TrapReturn
                | Self::TrapInterrupt
        )
    }
}
#[derive(Default)]
struct PipelineInfo {
    checked_in_body: bool,
    shell_only: bool,
    foreground_process: bool,
    stage_usage: Vec<Option<timing::ProcessUsage>>,
}

enum Stage {
    Finished(i32),
    Running(platform::Child),
}
#[derive(Clone, Debug)]
struct Fault {
    code: i32,
    message: String,
    path_start: Option<usize>,
    location: Option<SourceLocation>,
    fatal: bool,
    too_deep: bool,
    /// A match succeeded, but its captures could not be stored.
    capture: bool,
    /// The comparison result when an arithmetic operand failed.
    condition_value: Option<bool>,
    keep_command_list: bool,
    /// The command list ends with this error, as after zsh's zerr, although
    /// a builtin or a loop reports it.
    ends_list: bool,
    builtin: Option<&'static str>,
}
type Result<T> = std::result::Result<T, Fault>;
impl Fault {
    fn error(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
            path_start: None,
            location: None,
            fatal: false,
            too_deep: false,
            capture: false,
            condition_value: None,
            keep_command_list: false,
            ends_list: false,
            builtin: None,
        }
    }
    /// An error of zsh's zerr, after which the command list does not go on.
    fn ends_list(message: impl Into<String>) -> Self {
        Self {
            ends_list: true,
            ..Self::error(message)
        }
    }
    /// Every error of an assignment ends the command list, whichever builtin
    /// makes it.
    fn of_assignment(self) -> Self {
        Self {
            ends_list: !self.keep_command_list,
            ..self
        }
    }
    fn read_only(name: impl fmt::Display) -> Self {
        Self::ends_list(format!("read-only variable: {name}"))
    }
    fn in_capture(self) -> Self {
        Self {
            capture: true,
            ..self
        }
    }
    fn unsupported(what: impl fmt::Display) -> Self {
        Self {
            fatal: true,
            ..Self::error(format!("{what}: not yet supported"))
        }
    }
    /// See `Jump::TooDeep`.
    fn too_deep(message: impl Into<String>) -> Self {
        Self {
            fatal: true,
            too_deep: true,
            ..Self::error(message)
        }
    }
    /// How the shell ends with a fatal error.
    fn jump(&self) -> Jump {
        if self.too_deep {
            Jump::TooDeep
        } else {
            Jump::Unsupported
        }
    }
    fn path(path: &str, e: io::Error) -> Self {
        let msg = system_text(&e);
        Self {
            path_start: Some(msg.len() + 2),
            ..Self::error(format!("{msg}: {path}"))
        }
    }
}
/// The text of a system error as strerror has it, without the number Rust
/// adds. The common errors read the same on Windows.
fn system_text(e: &io::Error) -> String {
    use io::ErrorKind as Kind;
    // Unix has the words itself: EPERM and EACCES are one kind here.
    let raw = cfg!(unix) && e.raw_os_error().is_some();
    let known = match e.kind() {
        _ if raw => "",
        Kind::AlreadyExists => "File exists",
        Kind::NotFound => "No such file or directory",
        Kind::PermissionDenied => "Permission denied",
        Kind::NotADirectory => "Not a directory",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    #[cfg(windows)]
    if e.raw_os_error().is_some() {
        let known = match e.kind() {
            Kind::AddrInUse => "Address already in use",
            Kind::AddrNotAvailable => "Cannot assign requested address",
            Kind::BrokenPipe => "Broken pipe",
            Kind::ConnectionRefused => "Connection refused",
            Kind::ConnectionReset => "Connection reset by peer",
            Kind::DirectoryNotEmpty => "Directory not empty",
            Kind::HostUnreachable => "No route to host",
            Kind::InvalidInput => "Invalid argument",
            Kind::IsADirectory => "Is a directory",
            Kind::NetworkUnreachable => "Network is unreachable",
            Kind::StorageFull => "No space left on device",
            Kind::TimedOut => "Connection timed out",
            _ => "",
        };
        if !known.is_empty() {
            return known.into();
        }
    }
    let text = e.to_string();
    match text.split_once(" (os error ") {
        Some((text, _)) => text.into(),
        None => text,
    }
}
/// End the process, but not in the middle of a launch on another thread.
pub fn exit(status: i32) -> ! {
    #[cfg(windows)]
    netsig::leave();
    #[cfg(windows)]
    let _launch_guard = platform::hold_launches();
    std::process::exit(status)
}

/// Windows reports both ERROR_NO_DATA (closing) and ERROR_BROKEN_PIPE
/// (closed) when the other end of a pipe goes away.
pub fn closed_windows_pipe(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(232 | 109))
}

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        let code = if e.kind() == io::ErrorKind::BrokenPipe || closed_windows_pipe(&e) {
            141
        } else {
            1
        };
        Self {
            code,
            ..Self::error(match e.get_ref() {
                // An error of zeta's own already says what it means.
                Some(_) => e.to_string(),
                None => system_text(&e),
            })
        }
    }
}

#[derive(Clone)]
struct Shell<'a> {
    script: &'a Script<'a>,
    source: &'a str,
    line_index: Option<(usize, &'a [usize])>,
    first_line: usize,
    parse_options: zeta_parse::Options,
    encoding: SourceEncoding,
    name: &'a str,
    state: ShellState<'a>,
    widget_refresh: Option<zle::Refresh<'a>>,
}

// Evaluating another script in the same shell borrows its bindings. Only a
// subshell needs an independent snapshot of the runtime.
enum ShellState<'a> {
    Owned(Box<Runtime>),
    Borrowed(&'a mut Runtime),
}
impl std::ops::Deref for ShellState<'_> {
    type Target = Runtime;
    fn deref(&self) -> &Runtime {
        match self {
            Self::Owned(state) => state,
            Self::Borrowed(state) => state,
        }
    }
}
impl std::ops::DerefMut for ShellState<'_> {
    fn deref_mut(&mut self) -> &mut Runtime {
        match self {
            Self::Owned(state) => state,
            Self::Borrowed(state) => state,
        }
    }
}
impl Clone for ShellState<'_> {
    fn clone(&self) -> Self {
        Self::Owned(Box::new((**self).clone()))
    }
}

type SourceLocation = (Arc<str>, usize);
type StageEnd = (i32, Option<Jump>, Option<timing::ProcessUsage>);

#[derive(Clone)]
struct CallFrame {
    name: Vec<u8>,
    /// A function frame, not an `eval` or `source` one (zsh's FS_FUNC).
    function: bool,
    source: SourceLocation,
    caller: SourceLocation,
    caller_function: SourceLocation,
}

#[derive(Clone)]
struct Definition {
    location: SourceLocation,
    no_alias: bool,
    parse_options: zeta_parse::Options,
    definition: Arc<[u8]>,
    tree: functions::FunctionCode,
}

/// Runtime maps shared by subshells and an idle worker's immutable snapshot.
type SharedMap<K, V> = Shared<BTreeMap<K, V>>;

#[derive(Clone, PartialEq)]
struct Shared<T>(Arc<T>);
impl<T: Default> Default for Shared<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}
impl<T> Shared<T> {
    fn new(value: T) -> Self {
        Self(Arc::new(value))
    }
}
impl<T> std::ops::Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T: Clone> std::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

#[derive(Clone)]
struct Runtime {
    compile_dirs: Arc<cache::Directories>,
    no_cache: bool,
    pattern_cache: Arc<std::sync::Mutex<pattern::Cache>>,
    command_cache: commands::CommandTable,
    automatic_fpath: fpath::Automatic,
    source_trace_fd: Option<Arc<std::fs::File>>,
    /// The `[[ ... ]]` trace text while a traced condition evaluates.
    cond_trace: Option<Vec<u8>>,
    prompt_context: Vec<&'static str>,
    named_dirs: SharedMap<Vec<u8>, Vec<u8>>,
    hlgroups: SharedMap<Vec<u8>, Vec<u8>>,
    ptys: Shared<BTreeMap<Vec<u8>, Arc<zpty::Session>>>,
    #[cfg(windows)]
    zpty_worker: bool,
    pipeline_result: Option<Arc<std::fs::File>>,
    coprocess: Option<[Arc<std::fs::File>; 2]>,
    in_pipeline: bool,
    // Compound commands and functions running in this shell process. A job
    // stopped inside one is shown the way zsh shows its superjob.
    current_shell_depth: usize,
    // Functions running in this shell process (a stop shows no job text).
    function_depth: usize,
    #[cfg(unix)]
    continuation: bool,
    fd_handlers: Shared<BTreeMap<i32, (Vec<u8>, bool)>>,
    /// The last size reported by the terminal, with zero for unknown axes.
    window: Option<(usize, usize)>,
    /// A foreground job ended and the size could not be read: the next prompt
    /// reads it, over a value the user assigned.
    window_stale: bool,
    /// Reads the size of the terminal this process runs on. None in a shell
    /// inside another program, whose editor gives the size.
    window_source: Option<session::WindowSource>,
    /// COLUMNS and LINES came from the environment of a noninteractive shell,
    /// so the terminal's size does not replace them.
    window_kept: [bool; 2],
    /// A hex colour loaded zsh/nearcolor, not the user. It then gives way to
    /// a terminal that turns out to have truecolor.
    nearcolor_autoloaded: bool,
    /// An interactive shell has not said yet where to get `ls` and the like.
    /// Its subshells share this.
    #[cfg(windows)]
    tools_untold: Option<Arc<std::sync::atomic::AtomicBool>>,
    host: Option<signals::Host>,
    /// The signal handlers of the process that a subshell runs in.
    #[cfg(unix)]
    process_host: Option<signals::Host>,
    /// The interrupts this subshell has seen, if it runs in a shell's process
    /// without handlers of its own.
    interrupts: Option<u32>,
    /// SIGINT or SIGQUIT ended the job that had the terminal.
    job_interrupted: Option<i32>,
    in_startup_files: bool,
    /// The shell runs its last files and hooks. A hangup does not cut them short.
    ending: bool,
    /// The terminal went away or HUP came: the shell ends without waiting for
    /// the job in the foreground.
    hung_up: bool,
    #[cfg(windows)]
    signal_target: Option<Arc<netsig::Subshell>>,
    traps: signals::Traps,
    #[cfg(unix)]
    local_signals: Arc<std::sync::atomic::AtomicU32>,
    #[cfg(unix)]
    parent_traps: u32,
    active_traps: u64,
    replaced: bool,
    owns_process: bool,
    /// The command that this process ends with, and the subshell it is in.
    last_command: Option<(usize, u32)>,
    /// The IDs this shell may change. None in a shell inside another program.
    credentials: Option<Arc<dyn privileges::Credentials>>,
    isolation: privileges::Isolation,
    username: privileges::Username,
    /// Threads around this subshell that only copy or wait: they collect the
    /// output of a substitution, serve a redirection or are further up in a
    /// deep evaluation.
    helpers: usize,
    /// The same, started since this subshell began: it cannot move to a
    /// process without them.
    crossed: usize,
    /// How many of the threads around this shell evaluate a part of it. They
    /// only wait for it, as they were started for the sake of their stack.
    stacked: usize,
    /// Pipelines whose stages this subshell waits for, which is as binding.
    waiting: usize,
    /// This process is there for the command that runs, and ends with it.
    moved_command: bool,
    identity_errors: Vec<Fault>,
    suppress_error: ErrorSuppression,
    error_handled: bool,
    /// The next list is the command of a background job. Its status is seen to
    /// where the job is waited for.
    job_command: bool,
    /// The address of the command that this process or thread was made for. As
    /// a subshell it is that process, not one more inside it.
    own_command: Option<usize>,
    /// Its redirections stay. Nothing of this process needs what they replace.
    job_redirections: bool,
    /// The table such a command left behind.
    job_descriptors: Option<Descriptors>,
    /// What TRAPEXIT returned, unless it was 0.
    exit_trap_status: Option<i32>,
    /// The last function to end did so by `return`.
    function_returned: bool,
    jobs: jobs::Table,
    substitutions: jobs::Table,
    substitution_files: Vec<Arc<tempfile::TempPath>>,
    #[cfg(windows)]
    output_spools: expansion::OutputSpools,
    #[cfg(unix)]
    output_substitutions: jobs::Table,
    #[cfg(unix)]
    substitution_pipes: Vec<Arc<std::fs::File>>,
    last_pid: u32,
    worker: Option<PathBuf>,
    #[cfg(any(windows, target_os = "linux"))]
    standby: std::collections::VecDeque<Arc<jobs::Standby>>,
    // Threads still spawning a standby worker; a fork waits for them.
    #[cfg(target_os = "linux")]
    standby_launches: jobs::StandbyLaunches,
    #[cfg(windows)]
    launching_substitutions: Vec<Arc<jobs::LaunchingSubstitution>>,
    job_warning_delay: u8,
    // Module specials (EPOCHSECONDS...) whose hide flag `typeset +h` removed:
    // a local of one then keeps the special and its readonly attribute.
    unhidden_specials: std::collections::BTreeSet<String>,
    modules: modules::Modules,
    persistent_relays: Arc<redirect::PersistentRelays>,
    permanent_fds: SharedMap<i32, (u64, Option<Arc<std::fs::File>>)>,
    // Descriptors this simple command redirected. A later write to one of
    // them is this command's own redirection, not an inherited closed output.
    command_redirections: std::collections::BTreeSet<i32>,
    fd_revision: u64,
    /// The revision this shell or subshell began with.
    first_fd_revision: u64,
    styles: Shared<Vec<zutil::Style>>,
    keymaps: zle::Keymaps,
    widgets: Shared<BTreeMap<String, Vec<u8>>>,
    completion_widgets: Shared<BTreeMap<String, (String, Vec<u8>)>>,
    // Names zle -A gave to builtin widgets, and builtin names zle -D or a
    // user's widget took away (None).
    widget_links: Shared<BTreeMap<String, Option<String>>>,
    // The user has a widget that builtin widgets call.
    widget_hooks: bool,
    // $LASTWIDGET for the next line.
    last_widget: String,
    controls: Shared<zle::Controls>,
    // zle -T tc: the function that rewrites each terminal capability.
    tc_transform: Option<Vec<u8>>,
    editor: Option<Shared<zle::Editor>>,
    // Some while vared owns the editor. An interrupt also ends its caller's input.
    vared_interrupted: Option<bool>,
    buffer_stack: Vec<(Vec<u8>, usize)>,
    tty_frozen: bool,
    saved_tty: Option<platform::TerminalModes>,
    /// `clone` went on with a file that is no terminal. The editor cannot read
    /// it, so the rest of the input is read line by line.
    without_terminal: bool,
    cwd: PathBuf,
    // The directory cd last entered, found again if renamed under the shell.
    cwd_anchor: Option<Arc<platform::DirectoryAnchor>>,
    old_cwd: Option<PathBuf>,
    // pushd's saved directories, nearest first, without the current one.
    dir_stack: Shared<Vec<Vec<u8>>>,
    /// The shell was started without HOME, so `cd` alone is an error. After
    /// `unset HOME` it stays where it is.
    started_homeless: bool,
    disabled: builtins::Disabled,
    functions: functions::Functions,
    callstack: Shared<Vec<CallFrame>>,
    aliases: SharedMap<Vec<u8>, Vec<u8>>,
    global_aliases: SharedMap<Vec<u8>, Vec<u8>>,
    suffix_aliases: SharedMap<Vec<u8>, Vec<u8>>,
    no_alias: bool,
    optchar: usize,
    emulation: &'static str,
    startup_path_ties: bool,
    /// Scalar names of colon-tied specials removed by `unset` so a later
    /// read does not install them again until they are assigned.
    colon_ties_absent: HashSet<&'static str>,
    sticky: Option<Arc<functions::Emulation>>,
    local_trace: bool,
    local_warn_nested: bool,
    history: history::History,
    history_stack: Vec<fc::Context>,
    active_event: Option<usize>,
    /// The number of the line that was typed, while it is not that of an event.
    typed_line: Option<usize>,
    variables: params::Variables,
    scopes: Vec<Shared<HashMap<String, Saved>>>,
    // Caller bindings skipped by parameter lookup, still live for child exports.
    hidden_privates: Vec<(usize, String, Saved)>,
    scoped_references: HashMap<usize, HashSet<String>>,
    positional: Arc<Vec<Vec<u8>>>,
    argzero: Vec<u8>,
    invocation_name: Vec<u8>,
    shell_pid: u32,
    parent_pid: usize,
    previous_arg: Vec<u8>,
    line: usize,
    options: builtins::ShellOptions,
    seconds: std::time::Instant,
    seconds_offset: f64,
    math_depth: usize,
    math_calls: usize,
    math_functions: Shared<BTreeMap<String, functions::MathFunction>>,
    math_fds: Descriptors,
    /// What arithmetic has to say although it goes on, with its line.
    math_notices: Vec<(Fault, usize)>,
    last_math: arithmetic::Number,
    /// The output format of the expression under way or one inside it.
    math_format: arithmetic::OutputFormat,
    expand_depth: usize,
    random: params::Random,
    prompt_attributes: zle::Attributes,
    substitution_status: Option<i32>,
    environment: platform::Environment,
    last: i32,
    pipeline: Vec<i32>,
    zerr_pipeline: Option<Vec<i32>>,
    jump: Option<Jump>,
    /// `EndInput` came from `${name?}`: a hook that ends so takes the line along.
    hard_error: bool,
    depth: usize,
    calls: usize,
    // Function depth when this subshell was made (zsh forklevel).
    fork_calls: usize,
    // typeset is setting a value: WARN_NESTED_VAR stays quiet.
    declaring: bool,
    // SOURCE_TRACE: the next file's shell reports it before it runs.
    source_trace_pending: bool,
    // A function entered since the last subshell boundary defers explicit exit.
    defer_exit: bool,
    // zsh exit_trap_posix: the EXIT trap was set under POSIX_TRAPS, so it
    // belongs to the shell, not to the function that set it.
    exit_trap_posix: bool,
    // Which EXIT traps still run on the way out.
    exit_traps: ExitTraps,
    // The exit builtin's chosen status survives execution of an EXIT trap.
    explicit_exit_status: Option<i32>,
    /// `exit` was called and the last hooks run. A subshell of theirs ends
    /// without them (Src/builtin.c, shell_exiting).
    exiting: bool,
    exit_previous_status: Option<i32>,
    // A return or exit suspended while an always block runs.
    cleanup_status: Option<CleanupStatus>,
    in_eval: bool,
    eval_line: Option<usize>,
    /// The file that is being read (scriptfilename in Src/init.c), once a
    /// function or a sourced file runs. Functions defined now are from it.
    script_file: Option<std::sync::Arc<str>>,
    eval_context: Vec<std::borrow::Cow<'static, str>>,
    stdin_event: bool,
    file_input: bool,
    subshell_level: u32,
    loops: usize,
    ancestor_loops: bool,
    clock: Arc<dyn clock::Clock>,
    login_source: Option<Arc<dyn platform::LoginSource>>,
    sched_events: Vec<sched::Event>,
    watch_seen: Vec<platform::LoginRecord>,
    mail_checked: i64,
    watch_checked: Option<i64>,
    watch_booted: bool,
    profile: BTreeMap<Vec<u8>, zprof::Entry>,
    profile_stack: Vec<u128>,
    in_before_prompt: bool,
}

#[derive(Clone, Copy)]
enum CleanupStatus {
    Exit(i32),
    Return(i32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ErrorSuppression {
    None,
    Exit,
    ExitAndReturn,
}

/// A command that runs in the shell, with the descriptors it was given.
fn in_shell(cmd: &Command<'_>) -> bool {
    cmd.redirections.is_empty()
        && (has_lists(cmd) || matches!(cmd.form, Form::Test(_) | Form::Arithmetic(_)))
}

fn assignment_only(cmd: &Command<'_>) -> bool {
    matches!(&cmd.form, Form::Simple(parts) if !parts.is_empty()
        && parts.iter().all(|part| matches!(part, Part::Assignment { .. })))
}

/// A compound command whose lists see to ERR_EXIT and ERR_RETURN.
fn has_lists(cmd: &Command<'_>) -> bool {
    matches!(
        cmd.form,
        Form::Group(_)
            | Form::Always { .. }
            | Form::If { .. }
            | Form::Case { .. }
            | Form::For { .. }
            | Form::Select { .. }
            | Form::While { .. }
            | Form::Repeat { .. }
    )
}

/// The word whose line is the command's.
fn command_token<'a>(cmd: &Command<'a>) -> Option<&'a str> {
    match &cmd.form {
        Form::Simple(parts) => parts
            .iter()
            .find_map(|p| match p {
                Part::Word(w) => Some(*w),
                Part::Assignment { name, .. } => Some(*name),
                _ => None,
            })
            .or_else(|| cmd.redirections.first().map(|r| r.target)),
        Form::Arithmetic(expr) => Some(*expr),
        Form::For {
            header: Iteration::Words { names, .. },
            ..
        } => names.first().copied(),
        Form::For {
            header: Iteration::Arithmetic([init, ..]),
            ..
        } => Some(*init),
        Form::Select { name, .. } => Some(*name),
        Form::Repeat { count, .. } => Some(*count),
        Form::Case { subject, .. } => Some(*subject),
        Form::Test(cond) => condition_word(cond),
        _ => None,
    }
}

fn empty_scope() -> Shared<HashMap<String, Saved>> {
    static EMPTY: std::sync::OnceLock<Shared<HashMap<String, Saved>>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Shared::default).clone()
}

impl Runtime {
    // Explicit -L/-P override the live option for this invocation only.
    fn directory_flags<'args>(
        &self,
        mut args: &'args [Vec<u8>],
        allow_quiet: bool,
    ) -> (bool, bool, bool, &'args [Vec<u8>]) {
        let mut physical = self.options.contains_id(opt!("chaselinks"));
        let mut quiet = false;
        let mut no_symlinks = false;
        while let Some((first, tail)) = args.split_first() {
            match first.as_slice() {
                b"--" => return (physical, quiet, no_symlinks, tail),
                b"-P" => physical = true,
                b"-L" => physical = false,
                b"-q" if allow_quiet => quiet = true,
                b"-s" if allow_quiet => no_symlinks = true,
                _ => break,
            }
            args = tail;
        }
        (physical, quiet, no_symlinks, args)
    }

    fn has_any_traps(&self) -> bool {
        !self.traps.is_empty() || self.functions.has_traps()
    }

    fn trap_functions(&self) -> impl Iterator<Item = (&Vec<u8>, &Arc<functions::Function>)> {
        use std::ops::Bound::{Excluded, Included};
        self.functions
            .range::<[u8], _>((Included(b"TRAP".as_slice()), Excluded(b"TRAQ".as_slice())))
    }

    fn parser_options(&self) -> zeta_parse::Options {
        zeta_parse::Options {
            disabled_words: self.disabled.words,
            short_loops: self.options.contains_id(opt!("shortloops")),
            short_repeat: self.options.contains_id(opt!("shortrepeat")),
            multi_func_def: self.options.contains_id(opt!("multifuncdef")),
            sh_glob: self.options.contains_id(opt!("shglob")),
            ksh_glob: self.options.contains_id(opt!("kshglob")),
            rc_quotes: self.options.contains_id(opt!("rcquotes")),
            posix_identifiers: self.options.contains_id(opt!("posixidentifiers")),
            csh_junkie_loops: self.options.contains_id(opt!("cshjunkieloops")),
            csh_junkie_quotes: self.options.contains_id(opt!("cshjunkiequotes")),
            ignore_braces: self.options.contains_id(opt!("ignorebraces")),
            ignore_close_braces: self.options.contains_id(opt!("ignoreclosebraces")),
            ..Default::default()
        }
    }
}

impl std::ops::Deref for Shell<'_> {
    type Target = Runtime;
    fn deref(&self) -> &Runtime {
        &self.state
    }
}
impl std::ops::DerefMut for Shell<'_> {
    fn deref_mut(&mut self) -> &mut Runtime {
        &mut self.state
    }
}

pub fn execute(
    script: &Script<'_>,
    source: &(impl ParseSource + ?Sized),
    name: &str,
) -> io::Result<Status> {
    execute_with_args(script, source, name, &[])
}

pub fn execute_with_args(
    script: &Script<'_>,
    source: &(impl ParseSource + ?Sized),
    name: &str,
    args: &[std::ffi::OsString],
) -> io::Result<Status> {
    execute_with_worker(script, source, name, args, None)
}

/// Supply the zeta executable when an embedded shell needs to run shell code
/// in a background process, a process substitution, or a pseudoterminal.
pub fn execute_with_worker(
    script: &Script<'_>,
    source: &(impl ParseSource + ?Sized),
    name: &str,
    args: &[std::ffi::OsString],
    worker: Option<&std::path::Path>,
) -> io::Result<Status> {
    let cwd = env::current_dir()?;
    let fds = platform::inherited()?;
    let mut state = new_runtime(name, cwd, args);
    state.worker = worker.map(std::path::Path::to_path_buf);
    Ok(run(script, source, name, &mut state, fds))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CliInput {
    Stdin,
    Script,
    Command,
    CommandWithProcessName,
}

#[derive(Default, Clone, Copy)]
pub struct StartupOptions {
    pub emulation: Option<&'static str>,
    pub xtrace: bool,
    pub monitor: bool,
}

impl StartupOptions {
    fn apply(self, shell: &mut Shell<'_>, fds: &Descriptors) -> io::Result<()> {
        if let Some(mode) = self.emulation {
            shell.startup_path_ties = !matches!(mode, "sh" | "ksh");
            shell
                .emulate(&[b"-R".to_vec(), mode.as_bytes().to_vec()], fds)
                .map_err(|e| io::Error::other(e.message))?;
        }
        if self.xtrace {
            shell.options.insert_id(opt!("xtrace"));
        }
        if self.monitor {
            shell.options.insert_id(opt!("monitor"));
        }
        Ok(())
    }
}

/// Select process replacement only when the caller owns the entire process.
pub struct CliInvocation {
    pub input: CliInput,
    pub startup: StartupOptions,
    pub owns_process: bool,
}

impl From<CliInput> for CliInvocation {
    fn from(input: CliInput) -> Self {
        Self {
            input,
            startup: Default::default(),
            owns_process: false,
        }
    }
}

/// CLI startup shares the same state as the command or script it precedes.
pub fn execute_cli(
    script: &Script<'_>,
    source: &(impl ParseSource + ?Sized),
    name: &str,
    args: &[std::ffi::OsString],
    rcs: bool,
    interactive: bool,
) -> io::Result<Status> {
    execute_cli_input(
        script,
        source,
        name,
        args,
        rcs,
        interactive,
        CliInput::Stdin,
    )
}

pub fn execute_cli_input(
    script: &Script<'_>,
    source: &(impl ParseSource + ?Sized),
    name: &str,
    args: &[std::ffi::OsString],
    rcs: bool,
    interactive: bool,
    invocation: impl Into<CliInvocation>,
) -> io::Result<Status> {
    let CliInvocation {
        startup,
        input,
        owns_process,
    } = invocation.into();
    let mut fds = platform::inherited()?;
    let (src, encoding) = source.source();
    let process_name = (input == CliInput::CommandWithProcessName)
        .then(|| env::args_os().next())
        .flatten();
    let argzero = process_name.as_deref().map(|s| s.to_string_lossy());
    let mut state = new_runtime(argzero.as_deref().unwrap_or(name), start_directory(), args);
    let mut shell = Shell {
        script,
        source: src,
        line_index: None,
        first_line: 1,
        parse_options: Default::default(),
        encoding,
        name,
        state: ShellState::Borrowed(&mut state),
        widget_refresh: None,
    };
    if owns_process {
        shell.own_process_ids();
        shell.stand_here();
    }
    startup.apply(&mut shell, &fds)?;
    if !rcs {
        shell.options.insert_id(opt!("norcs"));
    }
    if interactive {
        shell.options.insert_id(opt!("interactive"));
        shell.options.insert_id(opt!("hashdirs"));
    }
    if input == CliInput::Stdin {
        shell.options.insert_id(opt!("shinstdin"));
    }
    shell.file_input = input == CliInput::Script;
    shell.worker = platform::own_program();
    shell.host = Some(Default::default());
    shell.owns_process = owns_process;
    if interactive {
        shell.initialize_signals()?;
    }
    let input_parameter = match input {
        CliInput::Command | CliInput::CommandWithProcessName => {
            Some(("ZSH_EXECUTION_STRING", word::bytes(src, encoding)))
        }
        CliInput::Script => Some(("ZSH_SCRIPT", name.as_bytes().to_vec())),
        CliInput::Stdin => None,
    };
    if let Some((key, value)) = input_parameter {
        let mut p = shell.current(key);
        p.data = Data::Scalar(value);
        shell
            .store_param(key, p, &fds)
            .map_err(|e| io::Error::other(e.message))?;
    }
    shell.startup(&mut fds)?;
    if matches!(input, CliInput::Command | CliInput::CommandWithProcessName) {
        shell.eval_context = vec!["cmdarg".into()];
    }
    Ok(run(script, source, name, &mut shell.state, fds))
}
pub(crate) fn run(
    script: &Script<'_>,
    source: &(impl ParseSource + ?Sized),
    name: &str,
    state: &mut Runtime,
    fds: Descriptors,
) -> Status {
    run_with(script, source, name, state, fds, true)
}
// A background job's text was read by the parent shell. Skip alias expansion
// both at entry and during execution, even if a trap changes the alias table.
pub(crate) fn run_with(
    script: &Script<'_>,
    source: &(impl ParseSource + ?Sized),
    name: &str,
    state: &mut Runtime,
    mut fds: Descriptors,
    reparse_aliases: bool,
) -> Status {
    let (source, encoding) = source.source();
    let mut shell = Shell {
        script,
        source,
        line_index: None,
        first_line: 1,
        parse_options: state.parser_options(),
        encoding,
        name,
        state: ShellState::Borrowed(state),
        widget_refresh: None,
    };
    if !script.list.is_empty() && !shell.exits() {
        let revision = shell.fd_revision;
        if !reparse_aliases || !shell.has_aliases(source) {
            shell.list_in_place(&script.list, &mut fds);
        } else {
            // Startup files and worker state can define aliases after
            // the caller has parsed the command. Reparse only on substitution.
            match shell.alias_input(&word::bytes(source, encoding)) {
                Ok(std::borrow::Cow::Owned(expanded)) => {
                    let input = zeta_parse::decode_source(&expanded);
                    let opts = shell.parser_options();
                    let result = zeta_parse::parse_with(&input, opts)
                        .map_err(|err| Fault::error(err.message))
                        .and_then(|ast| {
                            shell.evaluate_script_in_place(
                                &ast,
                                &input,
                                name,
                                &mut fds,
                                Some(1),
                                opts,
                            )
                        });
                    if let Err(err) = result {
                        shell.last = shell.report_at(err, &fds, 1);
                    }
                }
                Ok(_) => {
                    shell.list_in_place(&script.list, &mut fds);
                }
                Err(err) => {
                    shell.last = shell.report_at(err, &fds, 1);
                }
            }
        }
        shell.update_descriptors(revision, &mut fds);
    }
    shell.exit_hooks(&fds);
    drop(fds);
    let last = if shell.close_redirections().is_err() {
        1
    } else {
        shell.last
    };
    Status {
        last,
        pipeline: std::mem::take(&mut shell.pipeline),
    }
}

/// The first word of a condition, to find its line.
fn condition_word<'a>(cond: &Condition<'a>) -> Option<&'a str> {
    match cond {
        Condition::Word(word) => Some(word),
        Condition::Prefix { arguments, .. } => arguments.first().copied(),
        Condition::Binary { left, .. } => Some(left),
        Condition::Not(inner) => condition_word(inner),
        Condition::And(all) | Condition::Or(all) => all.first().and_then(condition_word),
    }
}

/// The value of a condition whose operands did not expand. zsh still applies
/// the operator, to an empty text and to the number 0.
fn condition_after_error(cond: &Condition<'_>) -> bool {
    match cond {
        Condition::Not(inner) => !condition_after_error(inner),
        Condition::Prefix { operator, .. } => *operator == "-z",
        Condition::Binary { operator, .. } => {
            matches!(*operator, "-eq" | "-le" | "-ge" | "!=")
        }
        _ => false,
    }
}

/// The command that a list ends with, if nothing else depends on its end.
fn last_command<'a>(mut list: &'a List<'a>) -> Option<&'a Command<'a>> {
    loop {
        let item = list.last()?;
        let pipe = item.rest.last().map_or(&item.first, |(_, p)| p);
        let [last] = pipe.commands.as_slice() else {
            return None;
        };
        if item.end != Terminator::Sync || pipe.prefix.is_some() {
            return None;
        }
        match &last.form {
            Form::Group(body) if last.redirections.is_empty() => list = body,
            _ => return Some(last),
        }
    }
}

// A final external command or subshell in -c can replace the shell, including
// through final groups and subshells. A pipeline or pending command needs a
// parent.
fn ends_command_string(list: &List<'_>, cmd: &Command<'_>) -> bool {
    let Some(item) = list.last() else {
        return false;
    };
    let pipe = item.rest.last().map_or(&item.first, |(_, p)| p);
    let [last] = pipe.commands.as_slice() else {
        return false;
    };
    if item.end != Terminator::Sync || pipe.prefix.is_some() {
        return false;
    }
    std::ptr::eq(cmd, last)
        || match &last.form {
            Form::Subshell(body) | Form::Group(body) => ends_command_string(body, cmd),
            Form::If {
                branches,
                otherwise,
            } => branches
                .iter()
                .map(|(_, body)| body)
                .chain(otherwise)
                .any(|body| ends_command_string(body, cmd)),
            Form::Case { arms, .. } => arms
                .iter()
                .filter(|arm| arm.action == CaseAction::Stop)
                .any(|arm| ends_command_string(&arm.body, cmd)),
            _ => false,
        }
}

pub(crate) fn new_runtime(name: &str, cwd: PathBuf, args: &[std::ffi::OsString]) -> Runtime {
    let environment = platform::Environment::inherited();
    #[cfg(test)]
    let environment = {
        let mut e = environment;
        e.set("ZETA_NO_CACHE", "1".as_ref());
        e
    };
    runtime_from_environment(name, cwd, args, environment)
}

fn runtime_from_environment(
    name: &str,
    cwd: PathBuf,
    args: &[std::ffi::OsString],
    mut environment: platform::Environment,
) -> Runtime {
    #[cfg(windows)]
    if environment.get("HOME").is_none()
        && !env::args_os().next().is_some_and(|arg| {
            std::path::Path::new(&arg)
                .file_stem()
                .is_some_and(|s| s.eq_ignore_ascii_case("sh"))
        })
        && let Some(home) = environment
            .get("USERPROFILE")
            .map(std::ffi::OsStr::to_owned)
    {
        environment.set("HOME", home.as_ref());
    }
    // `print $HOME` and patterns would take a backslash for more than a letter.
    // Programs of Git for Windows start others with such a HOME.
    #[cfg(windows)]
    if let Some(home) = environment.get("HOME").and_then(std::ffi::OsStr::to_str)
        && home.contains('\\')
    {
        let home = home.replace('\\', "/");
        environment.set("HOME", home.as_ref());
    }
    let started_homeless = environment.get("HOME").is_none();
    #[cfg(windows)]
    if let Some(user) = environment.get("USERNAME").map(std::ffi::OsStr::to_owned) {
        for key in ["USER", "LOGNAME"] {
            if environment.get(key).is_none() {
                environment.set(key, &user);
            }
        }
    }
    environment.set("PWD", cwd.as_os_str());
    if environment.get("OLDPWD").is_none() {
        environment.set("OLDPWD", cwd.as_os_str());
    }
    let old_cwd = environment.get("OLDPWD").map(PathBuf::from);
    let mut variables = params::Variables::default();
    // IFS starts at the shell default even when supplied in the environment.
    environment.remove("IFS");
    variables.insert(
        "IFS".into(),
        Parameter {
            data: Data::Scalar(expansion::DEFAULT_IFS.to_vec()),
            ..Default::default()
        },
    );
    let os = match env::consts::OS {
        "macos" => "darwin",
        "linux" if cfg!(target_env = "gnu") => "linux-gnu",
        os => os,
    };
    for (key, value) in [
        ("ZSH_NAME", "zsh"),
        ("ZSH_VERSION", ZSH_VERSION),
        ("ZSH_PATCHLEVEL", ZSH_PATCHLEVEL),
        ("ZSH_ARGZERO", name),
        ("ZETA_VERSION", PUBLIC_BUILD),
        ("MACHTYPE", env::consts::ARCH),
        ("CPUTYPE", env::consts::ARCH),
        ("OSTYPE", os),
    ] {
        let exported = environment.get(key).is_some();
        if exported {
            environment.set(key, value.as_ref());
        }
        variables.insert(
            key.into(),
            Parameter {
                data: Data::Scalar(value.as_bytes().into()),
                exported,
                ..Default::default()
            },
        );
    }
    if environment.get("HOST").is_none() {
        let host = zle::host_name(
            &environment
                .get("COMPUTERNAME")
                .unwrap_or_default()
                .to_string_lossy(),
        );
        variables.insert(
            "HOST".into(),
            Parameter {
                data: Data::Scalar(host.into_bytes()),
                ..Default::default()
            },
        );
    }
    // Integer imports consume a numeric prefix without evaluating shell arithmetic.
    let level = params::imported_integer(
        environment
            .get("SHLVL")
            .unwrap_or_default()
            .as_encoded_bytes(),
    ) as i32;
    let level = level.wrapping_add(1);
    let text = level.to_string();
    environment.set("SHLVL", text.as_ref());
    variables.insert(
        "SHLVL".into(),
        Parameter {
            data: Data::Scalar(text.into_bytes()),
            number: params::Numeric::Integer(10),
            numeric_value: Some(arithmetic::Number::Int(i64::from(level))),
            exported: true,
            ..Default::default()
        },
    );
    let exe = env::current_exe().ok();
    for (key, value) in params::startup_specials(&environment, exe.as_deref()) {
        variables.insert(key.into(), value);
    }
    let mut automatic_fpath = HashSet::new().into();
    if environment.get("FPATH").is_none() {
        if let Some(value) = environment
            .get("fpath")
            .or_else(|| environment.get("ZETA_FPATH"))
        {
            variables.insert(
                "FPATH".into(),
                Parameter {
                    data: Data::Scalar(value.as_encoded_bytes().into()),
                    ..Default::default()
                },
            );
        } else {
            let preset = Arc::new(fpath::Preset::default());
            variables.preset_fpath(preset.clone());
            automatic_fpath = fpath::Automatic::Preset(preset);
        }
    }
    let clock = clock::HostClock::host();
    Runtime {
        compile_dirs: Default::default(),
        no_cache: false,
        pattern_cache: Default::default(),
        command_cache: Default::default(),
        automatic_fpath,
        unhidden_specials: Default::default(),
        named_dirs: Default::default(),
        hlgroups: Default::default(),
        prompt_context: vec![],
        source_trace_fd: None,
        cond_trace: None,
        ptys: Default::default(),
        #[cfg(windows)]
        zpty_worker: false,
        pipeline_result: None,
        coprocess: None,
        in_pipeline: false,
        current_shell_depth: 0,
        function_depth: 0,
        #[cfg(unix)]
        continuation: false,
        fd_handlers: Default::default(),
        window: None,
        window_stale: false,
        window_source: None,
        window_kept: [false; 2],
        nearcolor_autoloaded: false,
        #[cfg(windows)]
        tools_untold: None,
        host: None,
        #[cfg(unix)]
        process_host: None,
        interrupts: None,
        job_interrupted: None,
        in_startup_files: false,
        ending: false,
        hung_up: false,
        #[cfg(windows)]
        signal_target: None,
        traps: Default::default(),
        #[cfg(unix)]
        local_signals: Default::default(),
        #[cfg(unix)]
        parent_traps: 0,
        active_traps: 0,
        replaced: false,
        owns_process: false,
        last_command: None,
        credentials: None,
        isolation: Default::default(),
        username: Default::default(),
        helpers: 0,
        crossed: 0,
        stacked: 0,
        waiting: 0,
        moved_command: false,
        identity_errors: Vec::new(),
        suppress_error: ErrorSuppression::None,
        error_handled: false,
        job_command: false,
        own_command: None,
        job_redirections: false,
        job_descriptors: None,
        exit_trap_status: None,
        function_returned: false,
        jobs: jobs::Table::default(),
        substitutions: jobs::Table::default(),
        substitution_files: Vec::new(),
        #[cfg(windows)]
        output_spools: Default::default(),
        #[cfg(unix)]
        output_substitutions: jobs::Table::default(),
        #[cfg(unix)]
        substitution_pipes: Vec::new(),
        last_pid: 0,
        worker: None,
        #[cfg(any(windows, target_os = "linux"))]
        standby: Default::default(),
        #[cfg(target_os = "linux")]
        standby_launches: Default::default(),
        #[cfg(windows)]
        launching_substitutions: Vec::new(),
        job_warning_delay: 0,
        modules: Default::default(),
        persistent_relays: Default::default(),
        permanent_fds: Default::default(),
        command_redirections: Default::default(),
        fd_revision: 0,
        first_fd_revision: 0,
        styles: Default::default(),
        keymaps: zle::Keymaps::default(),
        widgets: Default::default(),
        completion_widgets: Default::default(),
        widget_links: Default::default(),
        widget_hooks: false,
        last_widget: String::new(),
        controls: Default::default(),
        tc_transform: None,
        editor: None,
        vared_interrupted: None,
        buffer_stack: vec![],
        tty_frozen: false,
        saved_tty: None,
        without_terminal: false,
        history: history::History::default(),
        history_stack: vec![],
        active_event: None,
        typed_line: None,
        cwd,
        cwd_anchor: None,
        old_cwd,
        dir_stack: Default::default(),
        started_homeless,
        disabled: Default::default(),
        functions: Default::default(),
        callstack: Default::default(),
        aliases: Shell::default_aliases(),
        global_aliases: Default::default(),
        suffix_aliases: Default::default(),
        no_alias: false,
        optchar: 0,
        emulation: "zsh",
        startup_path_ties: true,
        colon_ties_absent: HashSet::new(),
        sticky: None,
        local_trace: false,
        local_warn_nested: false,
        variables,
        scopes: vec![],
        hidden_privates: vec![],
        scoped_references: HashMap::new(),
        positional: Arc::new(args.iter().map(|s| s.as_encoded_bytes().to_vec()).collect()),
        argzero: name.as_bytes().to_vec(),
        invocation_name: name.as_bytes().to_vec(),
        shell_pid: std::process::id(),
        parent_pid: platform::readiness::parent_pid(),
        previous_arg: vec![],
        line: 1,
        options: {
            let mut opts = builtins::ShellOptions::default();
            for (i, &key) in builtins::OPTION_NAMES.iter().enumerate() {
                if key != "hashdirs" && builtins::option_default(key, "zsh") {
                    opts.insert_id(builtins::OptionId::from_index(i));
                }
            }
            opts
        },
        seconds: std::time::Instant::now(),
        seconds_offset: 0.0,
        math_depth: 0,
        math_calls: 0,
        math_functions: Default::default(),
        math_fds: Descriptors::new(),
        math_notices: Vec::new(),
        last_math: arithmetic::Number::Int(0),
        math_format: arithmetic::OutputFormat::PLAIN,
        expand_depth: 0,
        prompt_attributes: Default::default(),
        random: params::Random::seeded(
            std::process::id()
                ^ std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_nanos(),
        ),
        substitution_status: None,
        environment,
        last: 0,
        pipeline: Vec::new(),
        zerr_pipeline: None,
        jump: None,
        hard_error: false,
        depth: 0,
        calls: 0,
        fork_calls: 0,
        declaring: false,
        source_trace_pending: false,
        defer_exit: false,
        exit_trap_posix: false,
        exit_traps: ExitTraps::All,
        explicit_exit_status: None,
        exiting: false,
        exit_previous_status: None,
        cleanup_status: None,
        in_eval: false,
        eval_line: None,
        script_file: None,
        subshell_level: 0,
        eval_context: vec!["toplevel".into()],
        stdin_event: false,
        file_input: false,
        loops: 0,
        ancestor_loops: false,
        mail_checked: clock.wall_secs(),
        clock,
        login_source: None,
        sched_events: Vec::new(),
        watch_seen: Vec::new(),
        watch_checked: None,
        watch_booted: false,
        profile: BTreeMap::new(),
        profile_stack: Vec::new(),
        in_before_prompt: false,
    }
}

impl<'a> Shell<'a> {
    fn subshell(&self, keep_traps: bool) -> Self {
        key_span!(Copy);
        let mut child = self.clone();
        child.widget_refresh = None;
        #[cfg(any(windows, target_os = "linux"))]
        {
            child.standby.clear();
        }
        // Another process's (or no) launch threads: never joined from here.
        #[cfg(target_os = "linux")]
        {
            child.standby_launches = Default::default();
        }
        child.subshell_level += 1;
        child.first_fd_revision = self.fd_revision;
        #[cfg(unix)]
        if self.subshell_level == 0 && self.has_any_traps() {
            child.parent_traps = self.signal_traps();
        }
        child.fork_calls = child.calls;
        child.defer_exit = false;
        child.explicit_exit_status = None;
        child.exit_traps = ExitTraps::All;
        child.exit_previous_status = None;
        // entersubsh resets exit_val to zero but inherits exit_pending.
        child.cleanup_status = match self.cleanup_status {
            Some(CleanupStatus::Exit(_)) => Some(CleanupStatus::Exit(0)),
            _ => None,
        };
        #[cfg(unix)]
        {
            child.process_host = child.host.take().or(child.process_host.take());
        }
        child.interrupts = self.interrupts_before();
        child.host = None;
        #[cfg(windows)]
        {
            child.signal_target = Some(Arc::new(netsig::Subshell::new(
                self.signal_target.as_deref(),
            )));
        }
        child.owns_process = false;
        child.isolation = privileges::Isolation::Shared;
        child.helpers += std::mem::take(&mut child.crossed);
        child.waiting = 0;
        child.moved_command = false;
        child.jobs.for_subshell(self.passes_jobs_on());
        child.ancestor_loops |= child.loops != 0;
        child.loops = 0;
        child.pipeline_result = None;
        if keep_traps {
            child.traps.remove("EXIT");
        } else {
            let posix = self.options.contains_id(opt!("posixtraps"));
            child
                .traps
                .retain_by(|sig, body| jobs::substitution_trap(sig, body, posix));
            #[cfg(unix)]
            {
                child.environment.inherited_ignores = 0;
            }
        }
        child.functions.remove(b"TRAPEXIT".as_slice());
        child.options.remove_id(opt!("monitor"));
        child
    }
    fn startup(&mut self, fds: &mut Descriptors) -> io::Result<()> {
        for file in [".zshenv", ".zshrc"] {
            if self.options.contains_id(opt!("norcs"))
                || matches!(self.jump, Some(Jump::Exit | Jump::ExpansionExit))
                || file == ".zshrc" && !self.options.contains_id(opt!("interactive"))
            {
                break;
            }
            let Some(dir) = ["ZDOTDIR", "HOME"]
                .into_iter()
                .filter_map(|name| self.get(name).map(|value| value.scalar()))
                .find(|dir| !dir.is_empty())
            else {
                continue;
            };
            let path = self
                .cwd
                .join(word::native(&dir).map_err(|e| io::Error::other(e.message))?)
                .join(file);
            let source = match std::fs::File::open(&path).and_then(ScriptText::open) {
                Ok(s) => s,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let revision = self.fd_revision;
            let outer = std::mem::take(&mut self.eval_context);
            let result = self.evaluate_file(
                source,
                &path.to_string_lossy(),
                &word::directory_bytes(&path),
                fds,
            );
            self.eval_context = outer;
            if let Err(f) = result {
                self.report(f, fds, None);
            }
            self.update_descriptors(revision, fds);
            if !matches!(self.jump, Some(Jump::Exit | Jump::ExpansionExit)) {
                self.jump = None;
            }
        }
        Ok(())
    }
    // Math functions and zsh/system systell run commands, and WARN_CREATE_GLOBAL/WARN_NESTED_VAR
    // report arithmetic assignments, on the command's own descriptors.
    fn math_needs_fds(&self) -> bool {
        !self.math_functions.is_empty()
            || self.modules.systell_enabled()
            || self.options.contains_id(opt!("warncreateglobal"))
            || self.options.contains_id(opt!("warnnestedvar"))
    }
    fn reports_exit_values(&self) -> bool {
        self.subshell_level == 0
            && self.options.contains_id(opt!("printexitvalue"))
            && self.options.contains_id(opt!("shinstdin"))
    }
    fn print_exit_value(&self, code: i32, fds: &Descriptors) {
        if self.reports_exit_values() {
            report_exit_value(code, platform::file(fds, 2).ok());
        }
    }
    #[cfg(windows)]
    fn external_exit_diagnostic(&self, fds: &Descriptors) -> Option<Arc<std::fs::File>> {
        if !self.in_pipeline && self.reports_exit_values() {
            fds.get(&2).cloned().flatten()
        } else {
            None
        }
    }
    #[cfg(windows)]
    fn report_external_exit(
        &self,
        result: &io::Result<(i32, Option<timing::ProcessUsage>)>,
        stderr: Option<&std::fs::File>,
    ) {
        if !self.replaced
            && let Ok((code, _)) = result
        {
            report_exit_value(*code, stderr);
        }
    }
    fn evaluate_file(
        &mut self,
        mut text: ScriptText,
        path: &str,
        argzero: &[u8],
        fds: &Descriptors,
    ) -> Result<i32> {
        key_span!(Source);
        let (result, failed) = self.with_file_context("file", path, Some(argzero), |shell| {
            let file = shell.compile_file(text.bytes().to_vec(), path, true)?;
            let line = shell.line;
            let end = shell.run_file(&mut text, file.tree.ok().as_deref(), path, &mut fds.clone());
            shell.line = line;
            let end = end?;
            Ok(if end.failed {
                126
            } else if end.executed {
                shell.last
            } else {
                0
            })
        });
        if failed { Ok(126) } else { result }
    }
    /// Run a file from its compiled form.
    fn evaluate_compiled(
        &mut self,
        tree: &functions::FunctionTree,
        path: &str,
        argzero: &[u8],
        fds: &Descriptors,
    ) -> Result<i32> {
        let (result, failed) = self.with_file_context("filecode", path, Some(argzero), |shell| {
            shell.run_tree(tree, shell.parser_options(), path, fds, Some(1))
        });
        if failed { Ok(126) } else { result }
    }
    /// The result of `run`, and whether an error ended the file. That error
    /// goes no further than the file.
    fn with_file_context<T>(
        &mut self,
        context: &'static str,
        path: &str,
        argzero: Option<&[u8]>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> (T, bool) {
        let saved = self.argzero.clone();
        // An error ends the file as it ends eval's text, and a file is in no
        // loop of its caller.
        let in_eval = std::mem::replace(&mut self.in_eval, true);
        let loops = std::mem::take(&mut self.loops);
        let ancestor_loops = std::mem::take(&mut self.ancestor_loops);
        if let Some(argzero) = argzero
            && self.options.contains_id(opt!("functionargzero"))
        {
            self.argzero = argzero.into();
        }
        self.push_frame(path.as_bytes(), (path.into(), 0), false, None);
        let script_file = self.script_file.replace(path.into());
        self.eval_context.push(context.into());
        // zsh source(): the file is not standard input for its duration.
        let stdin = self.options.remove_id(opt!("shinstdin"));
        // The file's own shell reports it, so PS4's %N names the file.
        self.source_trace_pending = self.options.contains_id(opt!("sourcetrace"));
        let result = self.outside_constructs(run);
        self.source_trace_pending = false;
        if stdin {
            self.options.insert_id(opt!("shinstdin"));
        }
        self.eval_context.pop();
        self.callstack.pop();
        self.script_file = script_file;
        self.argzero = saved;
        self.in_eval = in_eval;
        self.loops = loops;
        self.ancestor_loops = ancestor_loops;
        let failed = matches!(self.jump, Some(Jump::Funcnest | Jump::EndEval));
        if failed {
            self.jump = None;
        }
        (result, failed)
    }
    fn evaluate(&mut self, bytes: &[u8], name: &str, fds: &Descriptors) -> Result<i32> {
        let start =
            if self.active_traps != 0 && self.eval_context.last().is_some_and(|s| s == "trap") {
                self.line
            } else {
                1
            };
        self.evaluate_at(bytes, name, fds, start)
    }
    /// Command and process substitutions: zsh keeps lineno while it runs the
    /// substitution's text, so its lines count on from the enclosing command.
    fn evaluate_substitution(&mut self, bytes: &[u8], fds: &Descriptors) -> Result<i32> {
        self.prompt_context.push("cmdsubst");
        let status = self.evaluate_at(bytes, self.name, fds, self.line);
        self.prompt_context.pop();
        status
    }
    fn evaluate_at(
        &mut self,
        bytes: &[u8],
        name: &str,
        fds: &Descriptors,
        start: usize,
    ) -> Result<i32> {
        let bytes = self.alias_input_at(bytes, name, start)?;
        let decoded = zeta_parse::decode_source(&bytes);
        let source = &decoded;
        let options = self.parser_options();
        let parsed = {
            key_span!(Parse);
            zeta_parse::parse_with(source, options)
        };
        let script = match parsed {
            Ok(script) => script,
            Err(error) => {
                if self.eval_context.last().is_some_and(|s| s == "cmdsubst") {
                    return self.command_substitution_error(error, source, name, fds, start);
                }
                let report = error.report(name, source, Some(start), false);
                writeln!(platform::file(fds, 2)?, "{report}")?;
                return Ok(1);
            }
        };
        let line = self.line;
        let result = self.evaluate_script(&script, source, name, fds, Some(start), options);
        self.line = line;
        result
    }
    fn evaluate_script(
        &mut self,
        script: &Script<'_>,
        source: &(impl ParseSource + ?Sized),
        name: &str,
        fds: &Descriptors,
        start_line: Option<usize>,
        parse_options: zeta_parse::Options,
    ) -> Result<i32> {
        let fds = &mut fds.clone();
        self.evaluate_script_in_place(script, source, name, fds, start_line, parse_options)
    }
    /// The same for a caller that goes on with the table the commands leave.
    /// It holds nothing that `exec` has closed or replaced.
    fn evaluate_script_in_place(
        &mut self,
        script: &Script<'_>,
        source: &(impl ParseSource + ?Sized),
        name: &str,
        fds: &mut Descriptors,
        start_line: Option<usize>,
        parse_options: zeta_parse::Options,
    ) -> Result<i32> {
        self.in_script(
            script,
            source,
            name,
            fds,
            start_line,
            parse_options,
            |nested, fds| {
                let list = &nested.script.list;
                if start_line.is_some() {
                    return Ok(nested.list_in_place(list, fds));
                }
                let cmd = &list[0].first.commands[0];
                let Form::Function {
                    definition, body, ..
                } = &cmd.form
                else {
                    return Err(Fault::error("invalid function definition"));
                };
                nested.source = line_source(definition, body);
                let mut io = Redirections::new(fds.clone(), Connected::new());
                if !cmd.redirections.is_empty() {
                    nested.isolate_early();
                }
                let result = io.apply(nested, &cmd.redirections).map(|()| {
                    let owner = nested.owns_process;
                    nested.owns_process &= !io.has_relays();
                    nested.crossed += io.relays();
                    let code = nested.list(body, &io.fds);
                    nested.crossed = nested.crossed.saturating_sub(io.relays());
                    nested.owns_process = owner;
                    code
                });
                io.finish()?;
                result
            },
        )
    }
    /// Give the commands of a script to `run`, in a shell that knows its text.
    #[allow(clippy::too_many_arguments)]
    fn in_script<T>(
        &mut self,
        script: &Script<'_>,
        source: &(impl ParseSource + ?Sized),
        name: &str,
        fds: &mut Descriptors,
        start_line: Option<usize>,
        parse_options: zeta_parse::Options,
        run: impl FnOnce(&mut Shell<'_>, &mut Descriptors) -> Result<T>,
    ) -> Result<T> {
        let newlines = source.newline_offsets();
        let (source, encoding) = source.source();
        // The streaming reader submits each complete event from its
        // persistent session shell, which has no enclosing script.
        let stdin_event = matches!(self.state, ShellState::Owned(_))
            && self.source.is_empty()
            && self.depth == 0
            && start_line.is_some()
            && self.eval_context.last().is_some_and(|s| s == "toplevel")
            && !self.options.contains_id(opt!("interactive"));
        let outer_stdin_event = self.stdin_event;
        self.stdin_event |= stdin_event;
        // Multiline evals (including worker preludes) look up a line for every
        // command. Index the source once, as for compiled functions.
        let offsets;
        let newlines = if newlines.is_none() && source.len() >= 1024 {
            offsets = source
                .match_indices('\n')
                .map(|(i, _)| i)
                .collect::<Vec<_>>();
            Some(offsets.as_slice())
        } else {
            newlines
        };
        let mut nested = Shell {
            script,
            source,
            line_index: newlines.map(|v| (source.as_ptr() as usize, v)),
            first_line: start_line.unwrap_or(0),
            parse_options,
            encoding,
            name,
            state: ShellState::Borrowed(&mut self.state),
            widget_refresh: self.widget_refresh.clone(),
        };
        if std::mem::take(&mut nested.source_trace_pending) {
            let line = std::mem::replace(&mut nested.line, 1);
            let _ = nested.trace_line(b"<sourcetrace>", fds);
            nested.line = line;
        }
        let result = run(&mut nested, fds);
        if stdin_event && (nested.jump == Some(Jump::EndInput) || nested.can_resume_input()) {
            nested.jump = None;
        }
        nested.stdin_event = outer_stdin_event;
        result
    }
    /// Functions that commands call, sourced files and traps start with no
    /// construct around them for `%_`. Hooks and widgets keep the outer ones.
    fn outside_constructs<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let constructs = std::mem::take(&mut self.prompt_context);
        let value = run(self);
        self.prompt_context = constructs;
        value
    }
    fn source_line(&self, word: &str) -> Option<usize> {
        if let Some(line) = self.eval_line {
            return Some(line);
        }
        let offset = (word.as_ptr() as usize).checked_sub(self.source.as_ptr() as usize)?;
        let prefix = self.source.get(..offset)?;
        let lines = if let Some((base, newlines)) = self.line_index {
            let start = (self.source.as_ptr() as usize).checked_sub(base)?;
            newlines.partition_point(|&i| i < start + offset)
                - newlines.partition_point(|&i| i < start)
        } else {
            prefix.bytes().filter(|&c| c == b'\n').count()
        };
        Some(self.first_line + lines)
    }
    fn report(&mut self, e: Fault, fds: &Descriptors, token: Option<&str>) -> i32 {
        let line = token.and_then(|w| self.source_line(w)).unwrap_or(1);
        self.report_at(e, fds, line)
    }
    fn report_at(&mut self, e: Fault, fds: &Descriptors, line: usize) -> i32 {
        if e.ends_list && self.jump.is_none() {
            self.abort_expansion();
        }
        // A declined interactive query already supplied its own output.
        if e.message.is_empty() {
            // A subshell that was too deep has reported it.
            if e.too_deep {
                self.jump = Some(Jump::TooDeep);
            }
            return e.code;
        }
        if e.code == 141 {
            self.jump = Some(Jump::Exit);
            return e.code;
        }
        // An autoload explains itself before the failure it led to.
        self.autoload_notices(fds, line);
        if let Ok(mut err) = platform::file(fds, 2) {
            let message = nice_text(&e.message);
            #[cfg(windows)]
            let message = match self.where_tools_are(&e, err) {
                Some(place) => format!("{message}\n{place}").into(),
                None => message,
            };
            if let Some((name, line)) = &e.location {
                let name = nice_text(name);
                if *line == 0 {
                    let _ = writeln!(err, "{name}: {message}");
                } else {
                    let _ = writeln!(err, "{name}:{line}: {message}");
                }
                return e.code;
            }
            if self.reads_stdin() {
                let _ = writeln!(err, "{}: {message}", e.builtin.unwrap_or("zsh"));
                if e.fatal {
                    self.jump = Some(e.jump());
                }
                return e.code;
            }
            let _ = write!(err, "{}:", nice_text(self.name));
            if let Some(builtin) = e.builtin {
                let _ = write!(err, "{builtin}:");
            }
            if line == 0
                || self.editor.is_some()
                    && e.builtin.is_some()
                    && self.options.contains_id(opt!("interactive"))
            {
                let _ = writeln!(err, " {message}");
            } else {
                let _ = writeln!(err, "{line}: {message}");
            }
        }
        if e.fatal {
            self.jump = Some(e.jump());
        }
        e.code
    }

    fn list(&mut self, list: &'a List<'a>, fds: &Descriptors) -> i32 {
        self.list_in_place(list, &mut fds.clone())
    }

    // A compound command owns one table across its conditions, bodies and
    // subsequent iterations. Each pipeline still gets its own redirections.
    fn list_in_place(&mut self, list: &'a [ListItem<'a>], fds: &mut Descriptors) -> i32 {
        self.depth += 1;
        // The parser accepts deeply nested ASTs. Grow the evaluation stack in
        // segments on demand; ordinary lists stay on the caller's thread.
        // A user math function also keeps its caller's expression parser on
        // the stack. Start the next segment earlier for these larger frames.
        let segment = if self.math_calls == 0
            && !self.eval_context.iter().any(|c| {
                matches!(
                    c.as_ref(),
                    "globqual" | "globsort" | "equalsubst" | "insubst" | "outsubst"
                )
            }) {
            24
        } else {
            4
        };
        let deep = self.depth.is_multiple_of(segment) || bounds::stack_is_low();
        let status = if deep && !self.stack_is_roomy() {
            self.on_new_stack(|shell| shell.list_items(list, fds))
                .unwrap_or_else(|e| self.report(Fault::too_deep(system_text(&e)), fds, None))
        } else {
            self.list_items(list, fds)
        };
        self.depth -= 1;
        self.last = status;
        status
    }

    fn unused_descriptor(&self, fds: &Descriptors) -> Result<i32> {
        (10..i32::MAX)
            .find(|fd| {
                #[cfg(unix)]
                if self.substitution_pipes.iter().any(|pipe| {
                    use std::os::fd::AsRawFd;
                    pipe.as_raw_fd() == *fd
                }) {
                    return false;
                }
                fds.get(fd).is_none_or(Option::is_none)
            })
            .ok_or_else(|| Fault::error("no available descriptor"))
    }

    fn persist_descriptor(&mut self, fd: i32, file: Option<Arc<std::fs::File>>) {
        self.forget_socket(fd);
        if self.modules.locks.contains_key(&fd) {
            Arc::make_mut(&mut self.modules.locks).remove(&fd);
        }
        self.fd_revision += 1;
        let revision = self.fd_revision;
        if self.owns_process {
            platform::mirror(fd, file.as_deref());
        }
        self.permanent_fds.insert(fd, (revision, file));
    }
    /// The body of a loop. An error in it is the status of the loop, also after
    /// a command that returned 0.
    fn loop_body(&mut self, body: &'a List<'a>, fds: &mut Descriptors) -> i32 {
        let code = self.list_in_place(body, fds);
        if self.jump.is_some_and(Jump::is_expansion_error) && self.jump != Some(Jump::TrapInterrupt)
        {
            1
        } else {
            code
        }
    }
    fn leave_loop(&mut self) -> bool {
        self.jump = match self.jump {
            None => return false,
            Some(Jump::Continue(1)) => {
                self.jump = None;
                return false;
            }
            Some(Jump::Break(1)) => None,
            Some(Jump::Break(n)) => Some(Jump::Break(n - 1)),
            Some(Jump::Continue(n)) => Some(Jump::Continue(n - 1)),
            jump => jump,
        };
        true
    }
    fn close_redirections(&mut self) -> io::Result<()> {
        self.permanent_fds.clear();
        self.persistent_relays.reap_closed()
    }
    fn update_descriptors(&mut self, revision: u64, effective: &mut Descriptors) {
        for (&fd, (change, file)) in self.permanent_fds.iter() {
            if *change > revision {
                effective.insert(fd, file.clone());
            }
        }
        if let Err(error) = self.persistent_relays.reap_closed() {
            self.last = self.report(error.into(), effective, None);
        }
    }
    /// `fds` with what `exec` has changed in this shell since `revision`.
    fn redirected_since<'d>(
        &self,
        revision: u64,
        fds: &'d Descriptors,
    ) -> std::borrow::Cow<'d, Descriptors> {
        let mut now = std::borrow::Cow::Borrowed(fds);
        if self.fd_revision != revision {
            for (&fd, (change, file)) in self.permanent_fds.iter() {
                if *change > revision {
                    now.to_mut().insert(fd, file.clone());
                }
            }
        }
        now
    }
    fn list_items(&mut self, list: &'a [ListItem<'a>], effective: &mut Descriptors) -> i32 {
        let mut revision = self.fd_revision;
        if list.is_empty() {
            return 0;
        }
        let job_command = std::mem::take(&mut self.job_command);
        let top_level = self.script.list.as_ptr_range().contains(&list.as_ptr());
        let file_input = top_level
            && self.depth == 1
            && self.file_input
            && self.subshell_level == 0
            && self.eval_context.as_slice() == ["toplevel"];
        for item in list {
            if !self.options.contains_id(opt!("exec")) {
                match noexec::check_item(item, self.last, |name| self.get(name).is_none()) {
                    Ok(status) => self.last = status,
                    Err((at, msg)) => {
                        self.last = self.report(Fault::ends_list(msg), effective, Some(at));
                        break;
                    }
                }
                continue;
            }
            let before = self.options.contains_id(opt!("debugbeforecmd"));
            // The trap has run for a job in the shell that started it.
            if before && !job_command && self.prepare_debug(item.source) {
                let errexit = self.options.remove_id(opt!("errexit"));
                let command = functions::debug_command(item, self.script, self.encoding);
                let previous = self.variables.replace(
                    "ZSH_DEBUG_CMD".into(),
                    Parameter {
                        data: Data::Scalar(command),
                        ..Default::default()
                    },
                );
                self.dispatch_trap("DEBUG", effective);
                if let Some(previous) = previous {
                    self.variables.insert("ZSH_DEBUG_CMD".into(), previous);
                } else {
                    self.variables.remove("ZSH_DEBUG_CMD");
                }
                let skip = self.options.remove_id(opt!("errexit"));
                if errexit {
                    self.options.insert_id(opt!("errexit"));
                }
                if self.jump.is_some() {
                    break;
                }
                if skip {
                    continue;
                }
            }
            let pipes = (item.end == Terminator::Sync).then(|| {
                std::iter::once((None, &item.first))
                    .chain(item.rest.iter().map(|(op, p)| (Some(op), p)))
            });
            if pipes.is_none() {
                self.last = match self.background(item, effective) {
                    Ok(()) => 0,
                    Err(e) => self.report(e, effective, None),
                };
            }
            let constructs = self.prompt_context.len();
            for (i, (op, pipe)) in pipes.into_iter().flatten().enumerate() {
                if self.jump.is_some() {
                    break;
                }
                if op.is_none_or(|op| (self.last == 0) == (*op == Logic::And)) {
                    if !self.options.contains_id(opt!("exec")) {
                        match noexec::check_pipeline(pipe, self.last, |name| {
                            self.get(name).is_none()
                        }) {
                            Ok(status) => self.last = status,
                            Err((at, msg)) => {
                                self.last = self.report(Fault::ends_list(msg), effective, Some(at));
                                break;
                            }
                        }
                        continue;
                    }
                    let suppress = self.suppress_error;
                    if i < item.rest.len() || pipe.prefix == Some(Prefix::Not) {
                        self.suppress_error = ErrorSuppression::ExitAndReturn;
                    }
                    self.error_handled = false;
                    if job_command && let [cmd] = pipe.commands.as_slice() {
                        self.own_command = Some(std::ptr::from_ref(cmd) as usize);
                    }
                    let checked_in_body = self.eval_pipeline(pipe, effective);
                    // The next one that runs is inside the operator behind this.
                    if let Some((logic, _)) = item.rest.get(i) {
                        self.prompt_context.push(match logic {
                            Logic::And => "cmdand",
                            Logic::Or => "cmdor",
                        });
                    }
                    self.pending_signals(effective);
                    let funcnest = self.jump == Some(Jump::Funcnest);
                    if self.last != 0
                        && !checked_in_body
                        && !job_command
                        && self.suppress_error != ErrorSuppression::ExitAndReturn
                        && (self.active_traps & !signals::SIGNAL_TRAPS == 0 || funcnest)
                        && !self.error_handled
                        && (self.jump.is_none()
                            || self.jump.is_some_and(Jump::is_expansion_error)
                            || self.jump == Some(Jump::Return)
                                && (self.options.contains_id(opt!("errexit"))
                                    || self.calls != 0
                                        && (self.traps.get("ZERR").is_some()
                                            || self.has_trap_function("ZERR"))))
                    {
                        let allow_exit = self.suppress_error == ErrorSuppression::None;
                        let trapped = allow_exit && self.dispatch_zerr(effective);
                        // Let the caller check source's status 126 unless ZERR
                        // already handled the failing function call.
                        self.error_handled = !funcnest || trapped;
                        if allow_exit
                            && self.options.contains_id(opt!("errexit"))
                            && matches!(
                                self.jump,
                                None | Some(
                                    Jump::Return
                                        | Jump::Funcnest
                                        | Jump::EndEval
                                        | Jump::TrapInterrupt
                                )
                            )
                        {
                            if funcnest && let Some(status) = self.explicit_exit_status {
                                self.last = status;
                            } else if self.jump != Some(Jump::Return)
                                && let Some(
                                    CleanupStatus::Exit(status) | CleanupStatus::Return(status),
                                ) = self.cleanup_status
                            {
                                self.last = status;
                            }
                            self.exit_in_place();
                        } else if matches!(self.jump, None | Some(Jump::EndEval))
                            && self.options.contains_id(opt!("errreturn"))
                        {
                            // An error that ends eval's text fails like a command.
                            self.jump = Some(if !self.scopes.is_empty() {
                                Jump::ErrReturn { trapped }
                            } else {
                                Jump::Exit
                            });
                        }
                    }
                    self.suppress_error = suppress;
                    if revision != self.fd_revision {
                        self.update_descriptors(revision, effective);
                        revision = self.fd_revision;
                    }
                }
            }
            self.prompt_context.truncate(constructs);
            // DEBUG observes one whole sublist. A group or sourced script
            // may have left the line at its last inner command.
            if !before && !job_command && self.prepare_debug(item.source) {
                self.dispatch_trap("DEBUG", effective);
                if revision != self.fd_revision {
                    self.update_descriptors(revision, effective);
                    revision = self.fd_revision;
                }
            }
            if self.jump.is_some() {
                // A script that an error ends fails, whatever its last
                // command returned.
                let script = file_input || top_level && self.depth == 1 && self.is_stdin_event();
                if script
                    && self.last == 0
                    && (self.jump == Some(Jump::ExpansionExit)
                        || self.jump == Some(Jump::TrapReturn) && !self.can_resume_input())
                {
                    self.last = 1;
                }
                // CONTINUE_ON_ERROR drops the rest of the lines read so far.
                if file_input && self.can_resume_input() {
                    self.jump = None;
                }
                break;
            }
        }
        self.last
    }

    // Trap dispatch restores the interrupted status. ZERR keeps $? but
    // commands in its handler can replace pipestatus.
    fn dispatch_zerr(&mut self, fds: &Descriptors) -> bool {
        if !self.has_any_traps() || self.active_traps != 0 {
            return false;
        }
        self.zerr_pipeline = Some(self.pipeline.clone());
        let trapped = self.dispatch_trap("ZERR", fds);
        if let Some(statuses) = self.zerr_pipeline.take() {
            self.pipeline = statuses;
        }
        trapped
    }

    fn prepare_debug(&mut self, source: &str) -> bool {
        if self.active_traps != 0
            || !self.has_any_traps()
            || !(self.traps.contains_key("DEBUG")
                || self.functions.has_traps()
                    && self.functions.contains_key(b"TRAPDEBUG".as_slice()))
        {
            return false;
        }
        self.line = self.source_line(source).unwrap_or(self.line);
        true
    }

    /// Give the next command a console that reads lines, whatever the last one
    /// did to it. The line editor and zcurses hold it themselves.
    #[cfg(windows)]
    pub(crate) fn mend_console(&self) {
        if self.subshell_level == 0
            && self.editor.is_none()
            && self.options.contains_id(opt!("interactive"))
            && !self.modules.holds_console()
        {
            platform::mend_line_input();
        }
    }

    /// Whether a compound command's lists saw to ERR_EXIT and ERR_RETURN.
    fn eval_pipeline(&mut self, pipe: &'a Pipeline<'a>, fds: &mut Descriptors) -> bool {
        // What runs in the shell itself starts no job to report on.
        if let [cmd] = pipe.commands.as_slice()
            && in_shell(cmd)
            && pipe.prefix != Some(Prefix::Coproc)
            && self.jump.is_none()
        {
            let (code, checked_in_body) = self.command_scope(|shell| shell.compound(cmd, fds));
            self.finish_single(pipe, cmd, code, fds);
            return checked_in_body;
        }
        #[cfg(windows)]
        self.mend_console();
        // Every command passes here: look before resolving a parameter.
        let limited = ["REPORTTIME", "REPORTMEMORY"]
            .iter()
            .any(|n| self.variables.contains_key(n) || self.environment.get(n).is_some());
        let eligible = limited
            && self.widget_refresh.is_none()
            && !matches!(pipe.prefix, Some(Prefix::Coproc))
            && !pipe
                .commands
                .iter()
                .any(|cmd| matches!(cmd.form, Form::Time(_)));
        let report = eligible.then(|| self.start_timing().ok()).flatten();
        let info = self.eval_pipeline_inner(pipe, fds);
        if let Some(start) = report
            && (!info.shell_only || pipe.commands.len() > 1)
            && let Some(limits) = self.report_limits()
        {
            let _ = self.finish_timing(pipe, &info, start, Some(limits), fds);
        }
        info.checked_in_body
    }

    fn eval_pipeline_inner(
        &mut self,
        pipe: &'a Pipeline<'a>,
        fds: &mut Descriptors,
    ) -> PipelineInfo {
        let mut info = PipelineInfo::default();
        if pipe.commands.is_empty() {
            // No job or pipeline ran, so pipestatus still describes the previous one.
            self.last = i32::from(pipe.prefix == Some(Prefix::Not));
            return info;
        }
        let result = match (&pipe.prefix, pipe.commands.as_slice()) {
            (Some(Prefix::Coproc), _) => {
                // Nothing has ended yet: pipestatus keeps the last pipeline's.
                let code = match self.start_coprocess(pipe, fds) {
                    Ok(_) => 0,
                    Err(e) => self.report(e, fds, None),
                };
                self.finish_pipeline(pipe, code, fds);
                return info;
            }
            (_, [cmd]) => {
                let table = if self.job_redirections {
                    std::mem::take(fds)
                } else {
                    fds.clone()
                };
                let (code, command_info) = self.command(cmd, table, Connected::new(), false);
                if let Some(left) = self.job_descriptors.take() {
                    *fds = left;
                }
                self.finish_single(pipe, cmd, code, fds);
                return command_info;
            }
            _ if self.monitor_foreground()
                && self.script.documents.is_empty()
                // Worker snapshots cannot carry live PTY sessions. Keep
                // shell stages in scoped subshells while they can use one.
                && (self.ptys.is_empty() || pipe.commands.iter().all(|cmd| self.native_command(cmd)))
                && pipe.commands.last().is_some_and(|cmd| self.group_tail(cmd)) =>
            {
                self.foreground_pipeline(pipe, fds)
            }
            _ => {
                let nested = std::mem::replace(&mut self.in_pipeline, true);
                let result = self.stages(pipe, fds, &mut info);
                self.in_pipeline = nested;
                self.ungrouped_job_ended();
                result
            }
        };
        self.pipeline = match result {
            Ok(mut statuses) => {
                // The shell performs a trailing assignment, but it adds
                // no process to the job whose status we report.
                if !self.last_stage_in_subshell(pipe)
                    && statuses.len() == pipe.commands.len()
                    && pipe.commands.last().is_some_and(assignment_only)
                {
                    statuses.pop();
                }
                statuses
            }
            Err(e) => vec![self.report(e, fds, None)],
        };
        let last = if self.options.contains_id(opt!("pipefail")) {
            self.pipeline
                .iter()
                .rev()
                .copied()
                .find(|&v| v != 0)
                .unwrap_or(0)
        } else {
            self.pipeline.last().copied().unwrap_or(0)
        };
        self.finish_pipeline(pipe, last, fds);
        info
    }

    /// An error in the words or the assignments of a command ends the list.
    fn preparation_failed(&mut self, error: &Fault) {
        if !error.fatal && !error.keep_command_list && self.jump.is_none() {
            self.abort_expansion();
        }
    }

    fn finish_single(
        &mut self,
        pipe: &Pipeline<'_>,
        cmd: &Command<'_>,
        code: i32,
        fds: &Descriptors,
    ) {
        if !matches!(cmd.form, Form::Test(_) | Form::Arithmetic(_)) && !assignment_only(cmd) {
            self.pipeline.clear();
            self.pipeline.push(code);
        }
        self.finish_pipeline(pipe, code, fds);
    }

    fn finish_pipeline(&mut self, pipe: &Pipeline<'_>, last: i32, fds: &Descriptors) {
        self.autoload_notices(fds, self.line);
        let state = &mut **self;
        if let Some(statuses) = &mut state.zerr_pipeline {
            statuses.clone_from(&state.pipeline);
        }
        self.last = if self.jump.is_some_and(Jump::leaves_subshell) {
            1
        } else if pipe.prefix == Some(Prefix::Not)
            && self.jump.is_none()
            && self.job_interrupted.is_none()
        {
            i32::from(last == 0)
        } else {
            last
        };
        // The forked evaluator owns just the interrupted outer pipeline, and
        // ends it with status 0 as zsh's list_pipe_child does; only `exit`
        // gives fg another status.
        #[cfg(unix)]
        if self.continuation && self.current_shell_depth == 0 {
            let exiting = matches!(self.jump, Some(Jump::Exit | Jump::ExpansionExit));
            platform::exit_continuation(if exiting { self.last } else { 0 });
        }
    }

    #[inline(never)]
    fn stages(
        &mut self,
        pipe: &'a Pipeline<'a>,
        inherited: &Descriptors,
        info: &mut PipelineInfo,
    ) -> Result<Vec<i32>> {
        enum Worker<'scope> {
            Thread(thread::ScopedJoinHandle<'scope, io::Result<StageEnd>>),
            Process(u32),
        }
        let processes = self.stage_processes(pipe);
        let process = std::process::id();
        self.waiting += 1;
        let result = thread::scope(|scope| {
            let mut workers = Vec::new();
            let mut input = None;
            let mut last = 0;
            let constructs = self.prompt_context.len();
            let started = pipe.commands.iter().enumerate().try_for_each(|(i, cmd)| {
                if i > 0 {
                    self.prompt_context.push("pipe");
                }
                let mut fds = inherited.clone();
                let mut connected = Connected::new();
                if let Some(reader) = input.take() {
                    fds.insert(0, Some(reader));
                    connected.insert(0, Direction::Input);
                }
                if let Some(link) = pipe.pipes.get(i) {
                    let (reader, writer) = platform::pipe()?;
                    input = Some(Arc::new(reader));
                    fds.insert(1, Some(Arc::new(writer)));
                    connected.insert(1, Direction::Output);
                    let mut child = self.subshell(true);
                    if self.hides_own_job(cmd, i == 0) {
                        child.jobs.hide_own();
                    }
                    let pipe_err = *link == Pipe::StdoutStderr;
                    workers.push(if let Some(ids) = &processes {
                        Worker::Process(child.start_stage(
                            &**ids,
                            &mut input,
                            fds,
                            |child, fds| {
                                child.last = child.run_stage(cmd, fds, connected, pipe_err)?.0;
                                Ok(())
                            },
                        )?)
                    } else {
                        Worker::Thread(thread::Builder::new().spawn_scoped(scope, move || {
                            child.run_stage(cmd, fds, connected, pipe_err)
                        })?)
                    });
                } else if self.last_stage_in_subshell(pipe) {
                    let (code, jump) = self.subshell_stage(cmd, fds, connected)?;
                    if jump.is_some_and(Jump::leaves_subshell) {
                        self.jump = jump;
                    }
                    last = code;
                } else {
                    (last, *info) = self.command(cmd, fds, connected, false);
                    info.checked_in_body = false;
                }
                Ok::<_, Fault>(())
            });
            self.prompt_context.truncate(constructs);
            // After an error nobody writes to the last stage that started.
            drop(input);
            let mut statuses = Vec::with_capacity(pipe.commands.len());
            let last_usage = info.stage_usage.pop().flatten();
            let mut ended = Ok(());
            for worker in workers {
                // After `clone` in the last stage: the others are not the
                // copy's children, and it has no status of theirs.
                if std::process::id() != process {
                    continue;
                }
                let end = match worker {
                    Worker::Thread(stage) => stage.join().expect("pipeline stage panicked"),
                    Worker::Process(child) => {
                        let ids = processes.as_ref().expect("a stage has a process");
                        ids.wait(child).map(|(code, usage)| (code, None, usage))
                    }
                };
                match end {
                    Ok((code, jump, usage)) => {
                        if jump.is_some_and(Jump::leaves_subshell) {
                            self.jump = jump;
                        }
                        statuses.push(code);
                        info.stage_usage.push(usage);
                    }
                    Err(error) => ended = ended.and(Err(error)),
                }
            }
            started?;
            ended?;
            statuses.push(last);
            info.stage_usage.push(last_usage);
            Ok(statuses)
        });
        self.waiting -= 1;
        result
    }

    /// A stage of a pipeline in this subshell: its status, how it ended and
    /// what its command used.
    fn run_stage(
        &mut self,
        cmd: &'a Command<'a>,
        fds: Descriptors,
        connected: Connected,
        pipe_err: bool,
    ) -> io::Result<StageEnd> {
        let exit_fds = fds.clone();
        self.own_command = Some(std::ptr::from_ref(cmd) as usize);
        let (code, mut info) = self.command(cmd, fds, connected, pipe_err);
        self.last = code;
        self.exit_hooks(&exit_fds);
        self.close_redirections()?;
        Ok((
            platform::process_status(self.last),
            self.jump,
            info.stage_usage.pop().flatten(),
        ))
    }

    fn confirm_rm_star(&self, dir: &[u8], fds: &Descriptors) -> Result<bool> {
        if !platform::file(fds, 0).is_ok_and(io::IsTerminal::is_terminal) {
            return Ok(false);
        }
        let question = rm_star_question(
            &self.cwd,
            std::path::Path::new(word::native(dir)?),
            self.options.contains_id(opt!("globdots")),
        );
        Ok(zle::confirm_removal(
            &mut zle::Console::default(),
            &question,
            self.options.contains_id(opt!("beep")),
            self.options.contains_id(opt!("rmstarwait")),
            || self.interrupt_waits(),
        )?)
    }

    /// Whether nothing is left to do in this process after `cmd`, so that the
    /// command can take its place and get the signals of the keys alone.
    fn ends_process(&self, cmd: &Command<'_>) -> bool {
        self.last_command == Some((std::ptr::from_ref(cmd) as usize, self.subshell_level))
            && self.calls == self.fork_calls
            && !self.has_any_traps()
    }

    /// Whether zsh would run `cmd`, an external command or a subshell, in place
    /// of this shell, the last of a `-c` string (Src/exec.c, "fake exec"). No
    /// hook follows then, and nobody ends the jobs.
    fn replaces_shell(&self, cmd: &Command<'_>) -> bool {
        // Something is left to remove after it.
        #[cfg(unix)]
        if !self.substitution_pipes.is_empty() || self.jobs.has_substitution_files() {
            return false;
        }
        self.subshell_level == 0
            && self.eval_context.as_slice() == ["cmdarg"]
            // An ignored signal is no trap here.
            && self.traps.iter().all(|(_, body)| body.is_empty())
            && !self.functions.has_traps()
            && ends_command_string(&self.script.list, cmd)
            && self.substitution_files.is_empty()
    }

    /// End the shell at once: of the functions left behind only the innermost
    /// one still runs its EXIT trap, and that hides the shell's own.
    fn exit_in_place(&mut self) {
        if self.calls > self.fork_calls {
            self.exit_traps = ExitTraps::Innermost;
        }
        self.jump = Some(Jump::Exit);
    }

    /// Whether `exit`, or a `return` that stands for it, ends this shell.
    fn called_exit(&self) -> bool {
        self.jump == Some(Jump::Exit) && self.explicit_exit_status.is_some()
    }

    /// The same of an `exit` in the EXIT trap. One in a function TRAPEXIT only
    /// chooses the status.
    fn trap_called_exit(&self) -> bool {
        self.called_exit() && !self.functions.contains_key(b"TRAPEXIT".as_slice())
    }

    fn exit_without_traps(&mut self) {
        self.exit_traps = ExitTraps::Skipped;
        self.jump = Some(Jump::Exit);
    }

    /// The end of a script file or of standard input is a normal exit, even
    /// when an error ended it. A `-c` string has no such end.
    fn end_input(&mut self) {
        if self.jump.is_some_and(Jump::is_expansion_error) {
            self.jump = None;
        }
    }

    fn abort_expansion(&mut self) {
        self.hard_error = false;
        // eval clears EndEval after the string it ran. An interactive shell
        // must not turn that contained failure into the end of the whole input.
        self.jump = Some(if self.in_eval {
            Jump::EndEval
        } else if self.options.contains_id(opt!("interactive")) {
            Jump::EndInput
        } else {
            Jump::ExpansionExit
        });
    }

    fn missing_parameter(&mut self, name: &str) -> Fault {
        if self.jump.is_none() {
            self.abort_expansion();
        }
        Fault::error(format!("{name}: parameter not set"))
    }

    /// Whether commands come from standard input, outside any function. An
    /// error then names neither the shell's file nor a line.
    fn reads_stdin(&self) -> bool {
        self.options.contains_id(opt!("shinstdin"))
            && !self.callstack.iter().any(|frame| frame.function)
    }

    fn is_stdin_event(&self) -> bool {
        self.stdin_event && self.eval_context.last().is_some_and(|s| s == "toplevel")
    }

    fn can_resume_input(&self) -> bool {
        matches!(
            self.jump,
            Some(Jump::ExpansionExit | Jump::TrapReturn | Jump::EvalTrapReturn)
        ) && self.options.contains_id(opt!("continueonerror"))
    }

    fn command(
        &mut self,
        cmd: &'a Command<'a>,
        fds: Descriptors,
        connected: Connected,
        pipe_err: bool,
    ) -> (i32, PipelineInfo) {
        self.command_scope(|shell| shell.command_inner(cmd, fds, connected, pipe_err))
    }

    /// What a command substitutes ends with the command.
    #[inline]
    fn command_scope<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let files = self.substitution_files.len();
        #[cfg(windows)]
        let outputs = self.output_spools.0.len();
        #[cfg(unix)]
        let (pipes, outputs) = (
            self.substitution_pipes.len(),
            self.output_substitutions.count(),
        );
        let result = run(self);
        #[cfg(windows)]
        self.finish_output_spools(outputs);
        self.substitution_files.truncate(files);
        #[cfg(unix)]
        {
            // Close every writer before waiting so each consumer can see EOF.
            self.substitution_pipes.truncate(pipes);
            self.output_substitutions.finish_outputs(outputs);
        }
        result
    }

    // Its frame is large. What does not need it should not pay for it.
    #[inline(never)]
    fn command_inner(
        &mut self,
        cmd: &'a Command<'a>,
        fds: Descriptors,
        connected: Connected,
        pipe_err: bool,
    ) -> (i32, PipelineInfo) {
        // Resolve arguments before opening files. An unsupported expansion
        // must not truncate a file as a side effect of the failed command.
        // Named functions save their redirections and open them at call time.
        let mut trap_fds = self.polls_signals().then(|| fds.clone());
        let keep_redirections = std::mem::take(&mut self.job_redirections);
        #[cfg(windows)]
        let exit_diagnostic = self.external_exit_diagnostic(&fds);
        let defining = matches!(&cmd.form, Form::Function { names,.. } if !names.is_empty());
        let mut io = Redirections::new(fds, connected);
        let mut token = command_token(cmd);
        if let Some(line) = token.and_then(|w| self.source_line(w)) {
            self.line = line;
        }
        let mut temporary = HashMap::new();
        let mut temporary_hash = None;
        let mut unnumbered = false;
        let mut external = false;
        let owner = self.owns_process;
        let mut relays = 0;
        let outer_moved = std::mem::take(&mut self.moved_command);
        let math_fds = std::mem::take(&mut self.math_fds);
        if self.math_needs_fds() {
            self.math_fds = io.fds.clone();
        }
        // Restore the caller's set after nested commands replace it.
        let outer_redirections = std::mem::take(&mut self.command_redirections);
        let assignment_redirects = !cmd.redirections.is_empty() && assignment_only(cmd);
        let result = (|| {
            // Setup faults belong to the shell at the start of the command.
            // Once setup succeeds, command diagnostics use the new descriptors.
            let inherited = (pipe_err || !cmd.redirections.is_empty()).then(|| io.fds.clone());
            let mut setup_failed = |io: &mut Redirections| {
                if let Some(fds) = &inherited {
                    io.fds.clone_from(fds);
                }
                token = Some(cmd.source);
            };
            if assignment_redirects {
                self.isolate_early();
                io.apply(self, &cmd.redirections)
                    .inspect_err(|_| setup_failed(&mut io))?;
                self.command_redirections.clone_from(&io.changed);
                if self.math_needs_fds() {
                    self.math_fds = io.fds.clone();
                }
            }
            let has_redirects = !cmd.redirections.is_empty();
            let mut prefix = Vec::new();
            let mut words = match &cmd.form {
                Form::Simple(parts) => Some(
                    self.prepare_words(parts, &io.fds)
                        .and_then(|(mut prepared, assignments)| {
                            if has_redirects && !assignment_redirects {
                                // These wait until the files are open.
                                prefix = assignments;
                            } else {
                                self.assign_prefix(
                                    &mut prepared,
                                    assignments,
                                    has_redirects,
                                    &io.fds,
                                    &mut temporary,
                                    &mut temporary_hash,
                                )?;
                            }
                            Ok(prepared)
                        })
                        .inspect_err(|e| {
                            unnumbered = self.is_stdin_event();
                            self.preparation_failed(e);
                        })?,
                ),
                _ => None,
            };
            self.math_notices(&io.fds);
            // ^C in a substitution is for the command around it too.
            if self.interrupt_waits() {
                self.pending_signals(&io.fds);
            }
            if self.jump.is_some_and(Jump::ends_command) {
                return Ok(Stage::Finished(self.last));
            }
            if let Some(prepared) = &mut words
                && prepared.nullcmd
            {
                // Keep the implicit stream copy in-process. Only an explicitly
                // configured command should launch a program.
                let configured = |shell: &mut Shell<'_>, name: &str| {
                    (shell.variables.contains_key(name) || shell.environment.get(name).is_some())
                        .then(|| shell.get(name))
                        .flatten()
                        .map(Data::scalar)
                };
                let nullcmd = configured(self, "NULLCMD");
                if self.options.contains_id(opt!("cshnullcmd"))
                    || self.variables.get("NULLCMD").is_some_and(|p| p.unset)
                    || nullcmd.as_ref().is_some_and(Vec::is_empty)
                {
                    return Err(Fault::error("redirection with no command"));
                }
                let readcmd = if matches!(cmd.redirections.as_slice(), [r] if r.operator == "<") {
                    configured(self, "READNULLCMD").filter(|v| !v.is_empty())
                } else {
                    None
                };
                // SH_NULLCMD runs `:` in place of NULLCMD and READNULLCMD.
                let shnull = self
                    .options
                    .contains_id(opt!("shnullcmd"))
                    .then(|| b":".to_vec());
                if let Some(command) = shnull.or(readcmd).or(nullcmd) {
                    prepared.words.push(command);
                } else {
                    let reads = matches!(cmd.redirections.as_slice(), [r] if r.operator == "<");
                    let name = if reads { "READNULLCMD" } else { "NULLCMD" };
                    prepared.nullcmd_arg = self.get(name).map(Data::scalar);
                }
            }
            // The trace goes to the standard error that the command replaces.
            let mut trace_fds = None;
            if let Some(prepared) = &words
                && self.options.contains_id(opt!("xtrace"))
            {
                if prefix.is_empty() {
                    self.trace_simple(prepared, &io.fds)?;
                } else {
                    trace_fds = Some(io.fds.clone());
                }
            }
            let source_trace = words.as_ref().is_some_and(|cmd| {
                cmd.words
                    .first()
                    .is_some_and(|name| matches!(name.as_slice(), b"." | b"source"))
            }) && self.options.contains_id(opt!("xtrace"));
            let parent_trace = source_trace
                .then(|| self.source_trace_fd.clone())
                .and_then(|fd| fd.or_else(|| io.fds.get(&2).cloned().flatten()));
            if !defining {
                #[cfg(windows)]
                {
                    io.relay_append = words.as_ref().is_some_and(|cmd| !cmd.words.is_empty());
                }
                // A child opens its redirections itself: an error there fails
                // this command alone.
                let in_child = match (&cmd.form, &words) {
                    (Form::Subshell(..), _) => true,
                    (_, Some(cmd)) => {
                        cmd.nullcmd
                            || cmd.exec.is_none()
                                && !cmd.words.is_empty()
                                && self.runs_child(&cmd.words, cmd.precommand)
                    }
                    _ => false,
                };
                if !assignment_redirects {
                    if !cmd.redirections.is_empty() {
                        self.isolate_early();
                    }
                    let applied = io.apply(self, &cmd.redirections);
                    let applied = applied.map_err(|error| Fault {
                        ends_list: error.ends_list && !in_child,
                        ..error
                    });
                    applied.inspect_err(|_| {
                        setup_failed(&mut io);
                        if self.options.contains_id(opt!("posixbuiltins"))
                            && !self.options.contains_id(opt!("interactive"))
                            && words
                                .as_ref()
                                .is_some_and(|cmd| self.is_special_builtin(cmd))
                        {
                            self.exit_without_traps();
                        }
                    })?;
                    self.command_redirections.clone_from(&io.changed);
                }
            }
            if let Some(prepared) = &mut words
                && !prefix.is_empty()
            {
                if self.math_needs_fds() {
                    self.math_fds = io.fds.clone();
                }
                self.assign_prefix(
                    prepared,
                    prefix,
                    has_redirects,
                    &io.fds,
                    &mut temporary,
                    &mut temporary_hash,
                )
                .inspect_err(|e| {
                    unnumbered = self.is_stdin_event();
                    self.preparation_failed(e);
                })?;
                if self.jump.is_some_and(Jump::ends_command) {
                    return Ok(Stage::Finished(self.last));
                }
                if let Some(fds) = &trace_fds {
                    self.trace_simple(prepared, fds)?;
                }
            }
            if pipe_err {
                io.pipe_stderr().inspect_err(|_| setup_failed(&mut io))?;
            }
            if keep_redirections {
                self.keep_redirections(&io, inherited.as_ref(), &mut trap_fds);
            }
            drop(inherited);
            if let Some(prepared) = &words
                && prepared.exec.is_some()
                && prepared.words.is_empty()
            {
                self.previous_arg.clear();
                for &fd in &io.changed {
                    self.persist_descriptor(fd, io.fds.get(&fd).cloned().flatten());
                }
                io.persist(&self.persistent_relays);
                return Ok(Stage::Finished(0));
            }
            self.owns_process &= !io.has_relays();
            relays = io.relays();
            self.crossed += relays;
            if self.math_needs_fds() {
                self.math_fds = io.fds.clone();
            }
            match words {
                Some(prepared) => {
                    let replacing = prepared.exec.is_some();
                    let previous = self.source_trace_fd.clone();
                    if source_trace {
                        self.source_trace_fd = parent_trace;
                    }
                    let context = (!temporary.contains_key("SHLVL")).then_some(cmd);
                    let named = !prepared.words.is_empty();
                    let last = self.replaces_shell(cmd);
                    let result = self.execute_simple(prepared, &io.fds, &mut external, context);
                    self.source_trace_fd = previous;
                    if named
                        && !external
                        && let Ok(Stage::Finished(code)) = result
                    {
                        self.print_exit_value(code, &io.fds);
                    }
                    self.replaced |= last && external;
                    if replacing
                        && (result.is_ok() || !self.options.contains_id(opt!("interactive")))
                    {
                        self.exit_without_traps();
                        self.replaced = result.is_ok();
                    }
                    result
                }
                None => {
                    let result = self.enter_form(cmd, &mut io.fds);
                    if matches!(&cmd.form, Form::Function { names, .. } if names.is_empty())
                        && let Ok(code) = result
                    {
                        self.print_exit_value(code, &io.fds);
                    }
                    result.map(Stage::Finished)
                }
            }
        })();
        self.command_redirections = outer_redirections;
        self.owns_process = owner;
        self.crossed = self.crossed.saturating_sub(relays);
        self.math_fds = math_fds;
        let temporary_path = temporary_hash.is_some() && temporary.contains_key("PATH");
        self.restore(temporary);
        if let Some(table) = temporary_hash {
            self.command_cache = if external || !temporary_path {
                table
            } else {
                Default::default()
            };
        }
        // A completed compound body has already applied errexit/errreturn to
        // its lists. A setup fault or a failure in a larger pipeline is new.
        let checked_in_body = result.is_ok() && has_lists(cmd);
        self.math_notices(&io.fds);
        let stage = result.unwrap_or_else(|e| {
            Stage::Finished(self.report_command(e, &io.fds, token, unnumbered))
        });
        if keep_redirections && self.job_descriptors.is_none() {
            self.job_descriptors = Some(io.fds.clone());
        }
        // Once the child owns the descriptors, the launcher must release its
        // copies. A neighbour may be waiting for EOF while the child is alive.
        io.fds.clear();
        let foreground_process = matches!(stage, Stage::Running(_));
        let (status, usage) = match stage {
            Stage::Running(child) => {
                if self.monitor_foreground() && io.has_relays() {
                    return (
                        self.foreground_relay_child(
                            child,
                            &functions::job_command_text(cmd, &self.script.documents),
                            trap_fds.as_ref(),
                            io.into_relays(),
                        )
                        .unwrap_or(1),
                        PipelineInfo {
                            foreground_process,
                            ..PipelineInfo::default()
                        },
                    );
                }
                let result = self.foreground_child(
                    child,
                    &functions::job_command_text(cmd, &self.script.documents),
                    trap_fds.as_ref(),
                );
                #[cfg(windows)]
                self.report_external_exit(&result, exit_diagnostic.as_deref());
                result.unwrap_or((1, None))
            }
            Stage::Finished(code) => (code, None),
        };
        let finished = io.finish().is_ok();
        // Use dispatch after expansion. A substitution can supply the command
        // name, and a failed external launch still counts as a timed job.
        let info = PipelineInfo {
            checked_in_body: finished && checked_in_body,
            shell_only: !external && !matches!(cmd.form, Form::Subshell(_)),
            foreground_process,
            stage_usage: usage.into_iter().map(Some).collect(),
        };
        let status = if finished { status } else { 1 };
        self.leave_moved_command(status);
        self.moved_command = outer_moved;
        (status, info)
    }

    /// The redirections of a background job's command hold until its process
    /// ends. `before` is the table without them.
    fn keep_redirections(
        &mut self,
        io: &Redirections,
        before: Option<&Descriptors>,
        trap_fds: &mut Option<Descriptors>,
    ) {
        #[cfg(unix)]
        let consumers = self.output_substitutions.count() != 0;
        #[cfg(windows)]
        let consumers = !self.output_spools.0.is_empty();
        // Those who read what the command writes wait for the last writer, and
        // this process waits for them.
        if io.has_relays() || consumers {
            self.job_descriptors = before.cloned();
            return;
        }
        for &fd in &io.changed {
            if self.owns_process {
                platform::mirror(fd, io.fds.get(&fd).and_then(Option::as_deref));
            }
        }
        // The command has the only table until it ends, so that what it closes
        // is closed.
        if let Some(fds) = trap_fds {
            fds.clear();
        }
    }

    /// `command_inner` for what `in_shell` accepts: nothing to expand before
    /// it starts, no descriptor to open or to close, and no process of its own.
    #[inline(never)]
    fn compound(&mut self, cmd: &'a Command<'a>, fds: &mut Descriptors) -> (i32, bool) {
        let token = command_token(cmd);
        if let Some(line) = token.and_then(|w| self.source_line(w)) {
            self.line = line;
        }
        let outer_moved = std::mem::take(&mut self.moved_command);
        // Most `(( ))` have no descriptors to look after.
        if let Form::Arithmetic(expr) = cmd.form
            && self.math_fds.is_empty()
            && self.command_redirections.is_empty()
            && !self.math_needs_fds()
        {
            self.current_shell_depth += 1;
            let result = self.arithmetic_status(expr, fds);
            self.current_shell_depth -= 1;
            let status = match result {
                Ok(status) => status,
                Err(e) => self.report_command(e, fds, token, false),
            };
            self.leave_moved_command(status);
            self.moved_command = outer_moved;
            return (status, false);
        }
        let math_fds = std::mem::take(&mut self.math_fds);
        if self.math_needs_fds() {
            self.math_fds = fds.clone();
        }
        let outer_redirections = std::mem::take(&mut self.command_redirections);
        // Lists see to what `exec` changes in the descriptors between two
        // commands. The table is the one of the list around it: a copy here
        // would hold what `exec` lets go.
        let result = match &cmd.form {
            Form::Arithmetic(expr) => {
                self.current_shell_depth += 1;
                let result = self.arithmetic_status(expr, fds);
                self.current_shell_depth -= 1;
                result
            }
            _ => self.enter_form(cmd, fds),
        };
        self.command_redirections = outer_redirections;
        self.math_fds = math_fds;
        let checked_in_body = result.is_ok() && has_lists(cmd);
        let status = result.unwrap_or_else(|e| self.report_command(e, fds, token, false));
        self.leave_moved_command(status);
        self.moved_command = outer_moved;
        (status, checked_in_body)
    }

    fn report_command(
        &mut self,
        error: Fault,
        fds: &Descriptors,
        token: Option<&str>,
        unnumbered: bool,
    ) -> i32 {
        if unnumbered || self.is_stdin_event() && (error.ends_list || self.can_resume_input()) {
            self.report_at(error, fds, 0)
        } else {
            self.report(error, fds, token)
        }
    }

    fn enter_form(&mut self, cmd: &'a Command<'a>, fds: &mut Descriptors) -> Result<i32> {
        let is_loop = usize::from(matches!(
            cmd.form,
            Form::For { .. } | Form::Select { .. } | Form::While { .. } | Form::Repeat { .. }
        ));
        self.loops += is_loop;
        self.current_shell_depth += 1;
        // A compound command has no arguments for `$_`.
        if has_lists(cmd) || matches!(cmd.form, Form::Subshell(_)) {
            self.previous_arg.clear();
        }
        let constructs = self.prompt_context.len();
        let mut result = self.form(cmd, fds);
        self.prompt_context.truncate(constructs);
        if let Err(error) = &mut result {
            // An error in the header of a compound command is no failed
            // command that the list could go on from.
            match cmd.form {
                Form::For { .. } | Form::Select { .. } | Form::Repeat { .. } => {
                    error.ends_list = true;
                }
                Form::Case { .. } => {
                    error.ends_list = true;
                    error.code = 0;
                }
                _ => {}
            }
        }
        self.current_shell_depth -= 1;
        self.loops -= is_loop;
        result
    }

    /// The caller takes back what this puts in `prompt_context`.
    fn form(&mut self, cmd: &'a Command<'a>, fds: &mut Descriptors) -> Result<i32> {
        match &cmd.form {
            Form::Group(body) => {
                self.prompt_context.push("cursh");
                Ok(self.list_in_place(body, fds))
            }
            Form::Subshell(body) => {
                let last = self.replaces_shell(cmd);
                #[cfg(target_os = "linux")]
                if let Some(result) = self.foreground_subshell(cmd, body, fds) {
                    self.replaced |= last;
                    return result;
                }
                let mut child = self.subshell(false);
                if self.own_command == Some(std::ptr::from_ref(cmd) as usize) {
                    child.subshell_level = self.subshell_level;
                }
                if self.ends_process(cmd) {
                    // Nothing in this process runs after it.
                    child.owns_process = self.owns_process;
                    child.last_command = last_command(body)
                        .map(|cmd| (std::ptr::from_ref(cmd) as usize, child.subshell_level));
                }
                let before = child.interrupts;
                child.contain(fds, |child| {
                    child.list(body, fds);
                    child.exit_hooks(fds);
                    Ok(child.close_redirections()?)
                })?;
                self.replaced |= last;
                self.settle_interrupt(before, &child);
                let code = child.last;
                if child.jump.is_some_and(Jump::leaves_subshell) {
                    self.jump = child.jump;
                }
                self.ungrouped_job_ended();
                Ok(platform::process_status(code))
            }
            Form::If {
                branches,
                otherwise,
            } => {
                let mut names = ("if", "then");
                for (test, body) in branches {
                    self.prompt_context.push(names.0);
                    let code = self.condition_list(test, fds);
                    self.prompt_context.pop();
                    if self.jump.is_some() {
                        return Ok(code);
                    }
                    if code == 0 {
                        self.prompt_context.push(names.1);
                        return Ok(self.list_in_place(body, fds));
                    }
                    names = ("elif", "elif-then");
                }
                self.prompt_context.push("else");
                Ok(otherwise
                    .as_ref()
                    .map_or(0, |body| self.list_in_place(body, fds)))
            }
            Form::While {
                until,
                condition,
                body,
            } => {
                if condition.is_empty() && body.is_empty() {
                    // No inner command will check for interrupts.
                    while self.jump.is_none() {
                        self.pending_signals(fds);
                        if self.jump.is_none() {
                            thread::sleep(std::time::Duration::from_millis(10));
                        }
                    }
                    return Ok(self.last);
                }
                self.prompt_context
                    .push(if *until { "until" } else { "while" });
                let mut result = 0;
                loop {
                    let code = self.condition_list(condition, fds);
                    if self.jump.is_some() {
                        let error = self.jump.is_some_and(Jump::is_expansion_error)
                            && self.jump != Some(Jump::TrapInterrupt);
                        if self.leave_loop() {
                            return Ok(if error && !*until { result } else { code });
                        }
                        continue;
                    }
                    if (code == 0) == *until {
                        break;
                    }
                    result = self.loop_body(body, fds);
                    if self.leave_loop() {
                        break;
                    }
                }
                Ok(result)
            }
            Form::For {
                header: Iteration::Words { names, words },
                body,
            } => {
                let words = if let Some(words) = words {
                    self.substitution_status = None;
                    let values = self.loop_header(fds, |sh, fds| sh.expand_words(words, fds))?;
                    if let Some(status) = self.substitution_status.take() {
                        self.last = status;
                    }
                    Arc::new(values)
                } else {
                    self.positional.clone()
                };
                self.prompt_context.push("for");
                let mut code = 0;
                let line = self.line;
                for values in words.chunks(names.len()) {
                    for (i, name) in names.iter().enumerate() {
                        let value = values.get(i).cloned().unwrap_or_default();
                        if self.options.contains_id(opt!("xtrace")) {
                            self.line = line;
                            self.trace_line(&[name.as_bytes(), b"=", &value].concat(), fds)?;
                        }
                        self.assign(name, Data::Scalar(value), false, fds)?;
                    }
                    code = self.loop_body(body, fds);
                    if self.leave_loop() {
                        break;
                    }
                }
                Ok(code)
            }
            Form::For {
                header: Iteration::Arithmetic([init, test, step]),
                body,
            } => {
                self.loop_math(init, fds)?;
                self.prompt_context.push("for");
                let mut status = 0;
                while test.trim().is_empty() || self.loop_math(test, fds)?.truth() {
                    status = self.loop_body(body, fds);
                    if self.leave_loop() {
                        break;
                    }
                    self.loop_math(step, fds)?;
                }
                Ok(status)
            }
            Form::Case { subject, arms } => {
                self.substitution_status = None;
                let subject = self.scalar(subject, fds)?;
                if let Some(status) = self.substitution_status.take() {
                    self.last = status;
                }
                self.prompt_context.push("case");
                let mut fall_through = false;
                let mut result = 0;
                let tracing = self.options.contains_id(opt!("xtrace"));
                for arm in arms {
                    let mut matches = fall_through;
                    let mut trace = (tracing && !matches)
                        .then(|| [b"case ".as_slice(), &subject, b" ("].concat());
                    for (i, pattern) in arm.patterns.iter().enumerate() {
                        if matches {
                            break;
                        }
                        self.substitution_status = None;
                        let source = if pattern::plain(pattern.as_bytes()) {
                            std::borrow::Cow::Borrowed(pattern.as_bytes())
                        } else {
                            // Most arms hold no parameter: the pattern of
                            // such a word is kept from an earlier pass.
                            if trace.is_none()
                                && let Some(answer) = self.kept_match(pattern, &subject)
                            {
                                matches = answer;
                                continue;
                            }
                            std::borrow::Cow::Owned(self.pattern_argument(pattern, fds)?)
                        };
                        if let Some(status) = self.substitution_status.take() {
                            self.last = status;
                        }
                        if let Some(line) = &mut trace {
                            if i > 0 {
                                line.extend_from_slice(b" | ");
                            }
                            line.extend_from_slice(&source);
                        }
                        matches = self.match_word(pattern, &source, &subject, fds)?;
                    }
                    if let Some(mut line) = trace {
                        line.push(b')');
                        self.trace_line(&line, fds)?;
                    }
                    if matches {
                        result = self.list_in_place(&arm.body, fds);
                        if self.jump.is_some() || arm.action == CaseAction::Stop {
                            break;
                        }
                        fall_through = arm.action == CaseAction::FallThrough;
                    }
                }
                Ok(result)
            }
            Form::Function {
                names,
                arguments,
                body,
                traced,
                definition,
                documents,
            } => {
                let trace = functions::Trace {
                    local: *traced,
                    ..Default::default()
                };
                let line = self.source_line(definition).unwrap_or(1);
                let mut location = self.file_location(line);
                if let Some(file) = &self.script_file {
                    location.0 = file.clone();
                }
                if names.is_empty() {
                    let args = self.expand_words(arguments, fds)?;
                    self.line = line;
                    if self.options.contains_id(opt!("xtrace")) {
                        // exec.c traces the call like a command named (anon).
                        let mut line = b"'(anon)'".to_vec();
                        for arg in &args {
                            line.push(b' ');
                            line.extend(params::declaration_word(arg));
                        }
                        self.trace_line(&line, fds)?;
                    }
                    self.previous_arg = args.last().cloned().unwrap_or_default();
                    let status = self.function_scope(None, location, &args, fds, trace, |sh| {
                        let source =
                            std::mem::replace(&mut sh.source, line_source(definition, body));
                        let name = std::mem::replace(&mut sh.name, "(anon)");
                        let first_line = std::mem::replace(&mut sh.first_line, 0);
                        let result = sh.outside_constructs(|sh| sh.list(body, fds));
                        sh.source = source;
                        sh.name = name;
                        sh.first_line = first_line;
                        sh.line = line;
                        Ok(result)
                    });
                    return status;
                }
                self.previous_arg.clear();
                let keys = self.expand_words(names, fds).map_err(|error| Fault {
                    ends_list: true,
                    ..error
                })?;
                let saved = Definition {
                    location,
                    no_alias: self.no_alias,
                    parse_options: self.parse_options,
                    definition: word::bytes(definition, self.encoding).into(),
                    tree: functions::FunctionCode::Parsed(
                        functions::FunctionTree::from_command(
                            cmd,
                            definition,
                            self.encoding,
                            self.parse_options,
                            &self.script.documents[documents.clone()],
                        )
                        .map_err(|e| Fault::error(e.message))?,
                    ),
                };
                let shared = Arc::new(functions::Function {
                    kind: functions::FunctionKind::Defined(saved),
                    sticky: self.sticky.clone(),
                    trace,
                });
                for key in keys {
                    // exec.c keeps the trace flags only when the running
                    // function redefines itself.
                    let mut attrs = self
                        .functions
                        .get(&key)
                        .filter(|_| self.callstack.last().is_some_and(|f| f.name == key))
                        .map_or(trace, |f| f.trace);
                    attrs.local |= trace.local;
                    let mut function = shared.clone();
                    if attrs != trace {
                        Arc::make_mut(&mut function).trace = attrs;
                    }
                    self.define_function(key, function)?;
                }
                Ok(0)
            }
            Form::Arithmetic(expr) => self.arithmetic_status(expr, fds),
            Form::Repeat { count, body } => {
                // The count is an ordinary word, unlike the text of `((`.
                let n = self
                    .loop_header(fds, |sh, fds| {
                        let count = sh.scalar(count, fds)?;
                        sh.math(&String::from_utf8_lossy(&count))
                    })?
                    .integer();
                self.prompt_context.push("repeat");
                let mut status = 0;
                for _ in 0..n {
                    status = self.loop_body(body, fds);
                    if self.leave_loop() {
                        break;
                    }
                }
                Ok(status)
            }
            Form::Test(cond) => {
                // cond.c traces the parts it evaluates, inside one `[[ ]]`.
                let tracing = self.options.contains_id(opt!("xtrace"));
                let outer = std::mem::replace(&mut self.cond_trace, tracing.then(Vec::new));
                self.prompt_context.push("cond");
                let result = self.condition(cond, fds);
                self.prompt_context.pop();
                let text = std::mem::replace(&mut self.cond_trace, outer);
                if let Some(text) = text {
                    self.trace_line(&[b"[[".as_slice(), &text, b" ]]"].concat(), fds)?;
                }
                match result {
                    Err(fault) if let Some(value) = fault.condition_value => Err(Fault {
                        code: i32::from(!value),
                        ends_list: true,
                        ..fault
                    }),
                    // cond.c warns where the condition ran and returns status 3.
                    Err(fault) if fault.code == 3 => {
                        self.report_at(fault, fds, self.line);
                        Ok(3)
                    }
                    // An unknown condition or a bad pattern is zsh's zerr.
                    Err(fault) if fault.code == 2 => {
                        if self.jump.is_none() {
                            self.abort_expansion();
                        }
                        Ok(self.report_at(fault, fds, self.line))
                    }
                    Err(fault) if fault.code == 1 => Err(Fault {
                        code: i32::from(if fault.capture {
                            // The match itself succeeded.
                            matches!(cond, Condition::Not(_))
                        } else {
                            !condition_after_error(cond)
                        }),
                        ends_list: true,
                        ..fault
                    }),
                    result => Ok(i32::from(!result?)),
                }
            }
            Form::Always { body, cleanup } => {
                self.prompt_context.push("cursh");
                let mut code = self.list_in_place(body, fds);
                self.prompt_context.pop();
                if self.jump == Some(Jump::Exit) {
                    return Ok(code);
                }
                let mut jump = self.jump.take();
                let interrupted = jump == Some(Jump::TrapInterrupt);
                let error = jump.is_some_and(Jump::is_expansion_error) && !interrupted;
                let saved = [
                    ("TRY_BLOCK_ERROR", error),
                    ("TRY_BLOCK_INTERRUPT", interrupted),
                ]
                .map(|(name, set)| {
                    let saved = self.snapshot(name);
                    self.variables.insert(
                        name.into(),
                        Parameter {
                            data: Data::Scalar(if set { b"1" } else { b"0" }.to_vec()),
                            number: params::Numeric::Integer(10),
                            ..Default::default()
                        },
                    );
                    (name, saved)
                });
                // The block fails with an error even when the command that met
                // it returned 0. The cleanup still sees that status.
                if error && code == 0 {
                    code = 1;
                }
                let outer_pending = self.cleanup_status;
                if let Some(Jump::DeferredExit(status)) = jump {
                    self.cleanup_status = Some(CleanupStatus::Exit(status));
                } else if matches!(jump, Some(Jump::Return | Jump::EvalTrapReturn)) {
                    self.cleanup_status = Some(CleanupStatus::Return(code));
                }
                self.prompt_context.push("always");
                let cleanup_status = self.list_in_place(cleanup, fds);
                self.prompt_context.pop();
                self.cleanup_status = outer_pending;
                let mut cleared = |name| self.get(name).is_none_or(|value| value.scalar() == b"0");
                if error && cleared("TRY_BLOCK_ERROR")
                    || interrupted && cleared("TRY_BLOCK_INTERRUPT")
                {
                    jump = (jump == Some(Jump::TrapReturn)).then_some(Jump::Return);
                }
                for (name, saved) in saved {
                    self.restore_one(name, saved);
                }
                if matches!(self.jump, Some(Jump::Exit | Jump::DeferredExit(_))) {
                    return Ok(cleanup_status);
                }
                // An error that the cleanup did not clear outlives its `return`.
                if (interrupted || error) && jump.is_some() {
                    self.jump = jump;
                    return Ok(code);
                }
                if self.jump.is_none() || matches!(jump, Some(Jump::DeferredExit(_))) {
                    self.jump = jump;
                }
                Ok(code)
            }
            Form::Time(pipe) => self.timed(pipe.as_deref(), fds),
            Form::Select { name, words, body } => {
                platform::user_terminal_modes();
                let choices = match words {
                    Some(words) => {
                        Arc::new(self.loop_header(fds, |sh, fds| sh.expand_words(words, fds))?)
                    }
                    None => self.positional.clone(),
                };
                if choices.is_empty() {
                    return Ok(0);
                }
                self.prompt_context.push("select");
                let mut page = Some(0usize);
                let mut next_page = 0;
                let mut result = 0;
                loop {
                    let mut output = platform::file(fds, 2)?;
                    if let Some(start) = page.take() {
                        let dimension = |key| {
                            self.current(key)
                                .numeric_value
                                .map_or(0, |value| value.integer())
                        };
                        // With no terminal dimensions the menu uses minimum-width
                        // cells and can fit entirely on one line.
                        let columns = usize::try_from(dimension("COLUMNS").saturating_sub(1))
                            .unwrap_or(usize::MAX);
                        let lines = usize::try_from(dimension("LINES").saturating_sub(2))
                            .unwrap_or(usize::MAX);
                        let width = |v: &[u8]| {
                            unicode_width::UnicodeWidthStr::width(
                                String::from_utf8_lossy(v).as_ref(),
                            )
                        };
                        let longest = choices.iter().map(|v| width(v)).max().unwrap_or(1).max(1);
                        let cells = columns / (longest + choices.len().to_string().len() + 4);
                        let cell = columns.checked_div(cells).unwrap_or(0);
                        let rows = choices.len().div_ceil(cells.max(1));
                        let end = rows.min(start.saturating_add(lines));
                        for row in start..end {
                            for i in (row..choices.len()).step_by(rows) {
                                let label = format!("{}) ", i + 1);
                                output.write_all(label.as_bytes())?;
                                output.write_all(&choices[i])?;
                                write!(
                                    output,
                                    "{:width$}",
                                    "",
                                    width = cell.saturating_sub(label.len() + width(&choices[i]))
                                )?;
                            }
                            writeln!(output)?;
                        }
                        next_page = if end == rows { 0 } else { end };
                    }
                    let reply = if let Some((line, _)) = self.line_stack().pop() {
                        line
                    } else {
                        let prompt = self.current("PS3").data.scalar();
                        output.write_all(
                            self.expand_prompt(String::from_utf8_lossy(&prompt).into_owned(), fds)
                                .as_bytes(),
                        )?;
                        output.flush()?;
                        let mut input = platform::file(fds, 0)?;
                        let mut line = vec![];
                        let mut ch = [0u8];
                        loop {
                            let ready = self.input_within(input, 0, std::time::Duration::MAX, fds);
                            if self.jump.is_some() {
                                return Ok(self.last);
                            }
                            ready?;
                            if std::io::Read::read(&mut input, &mut ch)? == 0 {
                                if line.is_empty() {
                                    self.assign("REPLY", Data::default(), false, fds)?;
                                    writeln!(output)?;
                                    return Ok(result);
                                }
                                break;
                            }
                            if ch[0] == b'\n' {
                                break;
                            }
                            line.push(ch[0]);
                        }
                        line
                    };
                    if reply.is_empty() {
                        page = Some(next_page);
                        continue;
                    }
                    let text = String::from_utf8_lossy(&reply);
                    let digits = text
                        .trim_start()
                        .trim_start_matches('+')
                        .split(|c: char| !c.is_ascii_digit())
                        .next()
                        .unwrap_or("");
                    let choice = digits
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| i.checked_sub(1))
                        .and_then(|i| choices.get(i))
                        .cloned()
                        .unwrap_or_default();
                    self.assign("REPLY", Data::Scalar(reply), false, fds)
                        .map_err(|error| Fault { code: 0, ..error })?;
                    let status = self.last;
                    self.assign(name, Data::Scalar(choice), false, fds)
                        .map_err(|error| Fault {
                            code: status,
                            ..error
                        })?;
                    result = self.loop_body(body, fds);
                    if self.leave_loop() {
                        return Ok(result);
                    }
                }
            }
            Form::Simple(_) => unreachable!("simple command already prepared"),
        }
    }

    fn arithmetic_status(&mut self, expr: &str, fds: &Descriptors) -> Result<i32> {
        let constructs = self.prompt_context.len();
        self.prompt_context.push("math");
        let value = if self.options.contains_id(opt!("xtrace")) {
            self.math_source(expr, fds).and_then(|text| {
                self.prompt_context.pop();
                self.trace_line(&[b"(( ", text.as_bytes(), b" ))"].concat(), fds)?;
                self.prompt_context.push("math");
                self.math(&text)
            })
        } else {
            self.math_word(expr, fds)
        };
        self.prompt_context.truncate(constructs);
        value.map(|v| i32::from(!v.truth())).map_err(|e| Fault {
            code: 2,
            ends_list: false,
            ..e
        })
    }

    fn loop_math(&mut self, expr: &str, fds: &mut Descriptors) -> Result<arithmetic::Number> {
        let tracing = self.options.contains_id(opt!("xtrace"));
        self.loop_header(fds, |sh, fds| {
            if !tracing {
                return sh.math_word(expr, fds);
            }
            let text = sh.math_source(expr, fds)?;
            let shown = text.trim_start_matches([' ', '\t']);
            sh.trace_line(shown.as_bytes(), fds)?;
            sh.math(&text)
        })
    }

    // Loop headers run outside list_items. User math functions in arithmetic
    // clauses or word expansions can use and open descriptors between passes.
    fn loop_header<T>(
        &mut self,
        fds: &mut Descriptors,
        eval: impl FnOnce(&mut Self, &Descriptors) -> Result<T>,
    ) -> Result<T> {
        if self.math_needs_fds() {
            self.math_fds.clone_from(fds);
        }
        let revision = self.fd_revision;
        let value = eval(self, fds)?;
        if revision != self.fd_revision {
            self.update_descriptors(revision, fds);
        }
        Ok(value)
    }

    fn condition_list(&mut self, list: &'a List<'a>, fds: &mut Descriptors) -> i32 {
        let saved = std::mem::replace(&mut self.suppress_error, ErrorSuppression::ExitAndReturn);
        let code = self.list_in_place(list, fds);
        self.suppress_error = saved;
        code
    }
    fn file_location(&self, line: usize) -> SourceLocation {
        if let Some(frame) = self.callstack.last()
            && frame.name == self.name.as_bytes()
        {
            return (frame.source.0.clone(), frame.source.1 + line);
        }
        // An explicit $0 after -c names the invocation, not a source file.
        if self.callstack.is_empty() && self.eval_context.first().is_some_and(|s| s == "cmdarg") {
            return ("zsh".into(), line);
        }
        (self.name.into(), line)
    }
    fn push_frame(
        &mut self,
        name: &[u8],
        source: SourceLocation,
        function: bool,
        zero: Option<&[u8]>,
    ) {
        let mut caller = self.file_location(self.line);
        let mut caller_function = (self.name.into(), self.line);
        if self.callstack.is_empty() {
            self.script_file.get_or_insert_with(|| caller.0.clone());
            // A function or an eval outside of all others is called from $0.
            if let Some(zero) = zero.or_else(|| function.then_some(self.argzero.as_slice())) {
                let zero = String::from_utf8_lossy(zero);
                caller.0 = zero.as_ref().into();
                caller_function.0 = caller.0.clone();
            }
        }
        self.callstack.push(CallFrame {
            caller_function,
            name: name.into(),
            function,
            source,
            caller,
        });
    }
    fn function_scope(
        &mut self,
        name: Option<&[u8]>,
        location: SourceLocation,
        args: &[Vec<u8>],
        fds: &Descriptors,
        trace: functions::Trace,
        work: impl FnOnce(&mut Self) -> Result<i32>,
    ) -> Result<i32> {
        // A negative value is no limit in zsh.
        let limit: Option<i64> = if let Some(p) = self.variables.get("FUNCNEST") {
            if !p.unset
                && p.database.is_none()
                && p.reference_depth.is_none()
                && p.case.is_none()
                && p.justification.is_none()
                && matches!(p.number, params::Numeric::None)
                && let Data::Scalar(bytes) = &p.data
            {
                std::str::from_utf8(bytes).ok().and_then(|s| s.parse().ok())
            } else {
                self.get("FUNCNEST")
                    .and_then(|v| std::str::from_utf8(&v.scalar()).ok()?.parse().ok())
            }
        } else {
            self.environment
                .get("FUNCNEST")
                .and_then(|v| v.to_str()?.parse().ok())
        };
        let most = limit.map_or(params::FUNCNEST, |n| {
            usize::try_from(n).map_or(bounds::NESTING, |n| n.min(bounds::NESTING))
        });
        if self.calls >= most {
            let sourced_or_trapped = self
                .eval_context
                .iter()
                .rev()
                .find(|context| matches!(context.as_ref(), "file" | "trap" | "eval"))
                .is_some_and(|context| context.as_ref() != "eval");
            if self.math_calls != 0 {
                self.last_math = arithmetic::Number::Int(0);
            } else if sourced_or_trapped {
                // A sourced file or trap consumes its own execution error.
                self.jump = Some(Jump::Funcnest);
            } else {
                self.abort_expansion();
            }
            let mut fault = Fault::error("maximum nested function level reached");
            if self.math_calls == 0
                && !sourced_or_trapped
                && let Some(name) = name
            {
                if most < bounds::NESTING {
                    fault.message.push_str("; increase FUNCNEST?");
                }
                fault.location =
                    Some((String::from_utf8_lossy(name).into_owned().into(), self.line));
            }
            return Err(fault);
        }
        self.calls += 1;
        let argv = std::mem::replace(&mut self.positional, Arc::new(args.to_vec()));
        let zero = if self.options.contains_id(opt!("functionargzero")) {
            Some(std::mem::replace(
                &mut self.argzero,
                name.unwrap_or(b"(anon)").into(),
            ))
        } else {
            None
        };
        let private_depth = self.hide_privates();
        self.scopes.push(empty_scope());
        let opts = self.options;
        let patterns = self.disabled.patterns;
        // zsh doshfunc: PRINT_EXIT_VALUE is off inside the body; the call
        // itself reports the function's status.
        self.options.remove_id(opt!("printexitvalue"));
        let parent_trace = self.local_trace;
        self.local_trace = trace.local || (name.is_none() && parent_trace);
        if trace.nested || self.local_trace {
            self.options.insert_id(opt!("xtrace"));
        } else if parent_trace {
            self.options.remove_id(opt!("xtrace"));
        }
        // Like -T, functions -W extends into anonymous bodies only.
        let parent_warn = self.local_warn_nested;
        self.local_warn_nested = trace.warn_nested || (name.is_none() && parent_warn);
        if self.local_warn_nested {
            self.options.insert_id(opt!("warnnestedvar"));
        } else if parent_warn {
            self.options.remove_id(opt!("warnnestedvar"));
        }
        let emulation = self.emulation;
        let fd_revision = self.fd_revision;
        self.push_frame(name.unwrap_or(b"(anon)"), location, true, zero.as_deref());
        let optind = (self.variables.contains_key("OPTIND")
            || self.environment.get("OPTIND").is_some())
        .then(|| self.snapshot("OPTIND"));
        let optchar = self.optchar;
        if !self.options.contains_id(opt!("posixbuiltins")) {
            self.optchar = 0;
            if optind.is_some() {
                self.variables.remove("OPTIND");
                self.environment.remove("OPTIND");
            }
        }
        let saved_traps = self.traps.clone();
        let saved_funcs: Vec<_> = if self.functions.has_traps() {
            self.trap_functions()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        } else {
            Vec::new()
        };
        // zsh starttrapscope: a native EXIT trap is hidden for the call. A
        // POSIX one stays in place and is saved only if this frame sets a
        // native EXIT trap over it.
        let entry_posix = self.exit_trap_posix;
        let (exit, exit_func) = if entry_posix {
            (None, None)
        } else {
            (
                self.traps.remove("EXIT"),
                self.functions.remove(b"TRAPEXIT".as_slice()),
            )
        };
        let posix_exit = entry_posix.then(|| {
            (
                self.traps.get("EXIT").cloned(),
                self.functions.get(b"TRAPEXIT".as_slice()).cloned(),
            )
        });
        self.eval_context.push("shfunc".into());
        let suppression = self.suppress_error;
        if suppression == ErrorSuppression::ExitAndReturn {
            self.suppress_error = ErrorSuppression::Exit;
        }
        let outer_defer_exit = std::mem::replace(&mut self.defer_exit, true);
        let underscore = self.previous_arg.clone();
        let mut status = work(self);
        self.previous_arg = underscore;
        self.suppress_error = suppression;
        self.eval_context.pop();
        // zsh endtrapscope: only a native EXIT trap ends with the frame.
        let (local_exit, local_exit_func) = if self.exit_trap_posix {
            (None, None)
        } else {
            (
                self.traps.remove("EXIT"),
                self.functions.remove(b"TRAPEXIT".as_slice()),
            )
        };
        let shell_exit = self.exit_trap_posix.then(|| {
            (
                self.traps.remove("EXIT"),
                self.functions.remove(b"TRAPEXIT".as_slice()),
            )
        });
        if self.options.contains_id(opt!("localtraps")) {
            let traps_changed = !self.traps.same(&saved_traps);
            self.traps = saved_traps;
            let function_traps = self.functions.has_traps() || !saved_funcs.is_empty();
            if function_traps {
                let local: Vec<_> = self
                    .trap_functions()
                    .map(|(name, _)| name.clone())
                    .collect();
                for name in local {
                    self.functions.remove(&name);
                }
                if !saved_funcs.is_empty() {
                    self.functions.extend(saved_funcs);
                }
            }
            if self.host.is_some()
                && (traps_changed
                    || function_traps
                    || [opt!("monitor"), opt!("interactive")]
                        .into_iter()
                        .any(|id| opts.contains_id(id) != self.options.contains_id(id)))
            {
                for &sig in signals::NAMES {
                    if let Err(e) = self.sync_trap(sig) {
                        status = Err(e);
                        break;
                    }
                }
            }
        } else {
            if let Some(body) = exit {
                self.traps.insert("EXIT".into(), body);
            }
            if let Some(func) = exit_func {
                self.functions.insert(b"TRAPEXIT".to_vec(), func);
            }
        }
        // A POSIX EXIT trap outlives the frame (LOCAL_TRAPS does not apply);
        // one saved under a native function trap comes back with its mode.
        if let Some((body, func)) = shell_exit.or(posix_exit) {
            self.traps.remove("EXIT");
            self.functions.remove(b"TRAPEXIT".as_slice());
            if let Some(v) = body {
                self.traps.insert("EXIT".into(), v);
            }
            if let Some(v) = func {
                self.functions.insert(b"TRAPEXIT".to_vec(), v);
            }
            self.exit_trap_posix = true;
        }
        let restore_getopts = !self.options.contains_id(opt!("posixbuiltins"));
        self.callstack.pop();
        self.local_trace = parent_trace;
        self.local_warn_nested = parent_warn;
        if self.options.contains_id(opt!("localpatterns")) {
            self.disabled.patterns = patterns;
        }
        if self.options.contains_id(opt!("localoptions")) {
            let privileged = self.options.contains_id(opt!("privileged"));
            self.options = opts;
            if privileged {
                self.options.insert_id(opt!("privileged"));
            } else {
                self.options.remove_id(opt!("privileged"));
            }
            self.emulation = emulation;
        } else {
            for id in [
                opt!("xtrace"),
                opt!("printexitvalue"),
                opt!("localoptions"),
                opt!("localloops"),
                opt!("warnnestedvar"),
            ] {
                if opts.contains_id(id) {
                    self.options.insert_id(id);
                } else {
                    self.options.remove_id(id);
                }
            }
        }
        // The caller's LOCAL_LOOPS controls jumps across the function boundary.
        // A continue also has a pending break out of the current iteration.
        if self.options.contains_id(opt!("localloops"))
            && matches!(self.jump, Some(Jump::Continue(_) | Jump::Break(_)))
        {
            if matches!(self.jump, Some(Jump::Continue(_))) {
                self.report_at(
                    Fault::error("`continue' active at end of function scope"),
                    fds,
                    self.line,
                );
            }
            self.report_at(
                Fault::error("`break' active at end of function scope"),
                fds,
                self.line,
            );
            self.jump = None;
        }
        self.leave_parameter_scope();
        // A local OPTIND saves the function's initial value. The frame's
        // getopts state belongs to the caller and is restored after that local.
        if restore_getopts {
            if let Some(optind) = optind {
                self.restore_one("OPTIND", optind);
            } else {
                self.variables.remove("OPTIND");
                if self.environment.get("OPTIND").is_some() {
                    self.environment.remove("OPTIND");
                }
            }
            self.optchar = optchar;
        }
        self.name_identity_errors(name);
        self.positional = argv;
        if let Some(zero) = zero {
            self.argzero = zero;
        }
        self.calls -= 1;
        // A return from the body ends this frame. A return executed by
        // its string EXIT trap is evaluated in the caller's frame.
        self.function_returned = matches!(self.jump, Some(Jump::Return | Jump::EvalTrapReturn));
        if self.function_returned {
            self.jump = None;
        }
        if (local_exit.is_some() || local_exit_func.is_some())
            && let Ok(code) = status
        {
            let outer = self.traps.remove("EXIT");
            let outer_func = self.functions.remove(b"TRAPEXIT".as_slice());
            if let Some(v) = local_exit {
                self.traps.insert("EXIT".into(), v);
            }
            if let Some(v) = local_exit_func {
                self.functions.insert(b"TRAPEXIT".to_vec(), v);
            }
            self.last = code;
            self.dispatch_trap("EXIT", &self.redirected_since(fd_revision, fds));
            // `return` with another status from TRAPEXIT is an error to the
            // caller.
            if let Some(code) = self.exit_trap_status.take()
                && matches!(self.jump, None | Some(Jump::Return))
            {
                self.last = code;
                self.jump = Some(Jump::TrapReturn);
            }
            status = Ok(self.last);
            self.traps.remove("EXIT");
            self.functions.remove(b"TRAPEXIT".as_slice());
            if let Some(v) = outer {
                self.traps.insert("EXIT".into(), v);
            }
            if let Some(v) = outer_func {
                self.functions.insert(b"TRAPEXIT".to_vec(), v);
            }
        }
        if self.exit_traps == ExitTraps::Innermost && !self.exit_trap_posix {
            self.exit_traps = ExitTraps::Skipped;
        }
        self.restore_privates(private_depth);
        self.defer_exit = outer_defer_exit;
        match self.jump {
            Some(Jump::DeferredExit(code)) if !outer_defer_exit => {
                self.jump = Some(Jump::Exit);
                status = Ok(code);
            }
            Some(Jump::ErrReturn { trapped }) => {
                // A dispatched ZERR handles this failure for the callers too.
                self.error_handled = trapped;
                self.jump = None;
            }
            _ => {}
        }
        status
    }

    fn simple(
        &mut self,
        words: &[Vec<u8>],
        fds: &Descriptors,
        precommand: Option<&str>,
        exec: Option<&builtins::ExecOptions>,
        external: &mut bool,
        context: Option<&Command<'_>>,
    ) -> Result<Stage> {
        let mut words = words;
        let mut default_path = false;
        if precommand == Some("command") {
            let mut describe = None;
            while let Some((flag, rest)) = words.split_first() {
                if flag == b"--" {
                    words = rest;
                    break;
                }
                let Some(options) = flag.strip_prefix(b"-") else {
                    break;
                };
                if options.is_empty() || !options.iter().all(|c| b"pvV".contains(c)) {
                    break;
                }
                for c in options {
                    match c {
                        b'p' => default_path = true,
                        b'V' => describe = Some("type"),
                        _ => {
                            describe.get_or_insert("whence");
                        }
                    }
                }
                words = rest;
            }
            if let Some(query) = describe {
                return self
                    .describe_commands(query, words, fds, default_path)
                    .map(Stage::Finished);
            }
            if words.is_empty() {
                return Ok(Stage::Finished(0));
            }
        }
        let Some((name, args)) = words.split_first() else {
            // The default non-interactive NULLCMD copies the redirected stream.
            io::copy(&mut platform::file(fds, 0)?, &mut platform::file(fds, 1)?)?;
            return Ok(Stage::Finished(0));
        };
        // AUTO_RESUME: one plain word that starts a job's text continues it.
        if args.is_empty()
            && precommand.is_none()
            && exec.is_none()
            && self.options.contains_id(opt!("autoresume"))
            && !self.in_pipeline
            && context.is_some_and(|command| {
                // A quoted or expanded word starts the command anew.
                command.redirections.is_empty()
                    && !command
                        .source
                        .contains(['\\', '\'', '"', '$', '`', '*', '?', '[', '~'])
            })
            && self.jobs.named(name)
        {
            return self.job_builtin("fg", words, fds).map(Stage::Finished);
        }
        if let Some(options) = exec
            && self.options.contains_id(opt!("posixbuiltins"))
        {
            *external = true;
            return self
                .external(name, args, fds, options, context)
                .map(Stage::Running);
        }
        if matches!(precommand, None | Some("-" | "exec")) && self.functions.contains_key(name) {
            let result = self.outside_constructs(|sh| sh.call_function(name, args, fds))?;
            return Ok(Stage::Finished(result));
        }
        // Outside POSIX mode, command queries still describe builtins, but
        // command execution searches only for external programs.
        let disabled =
            self.disabled.builtins.contains(name) || self.command_external_only(precommand);
        if !disabled && precommand.is_none() && name == b"command" && !args.is_empty() {
            return self.simple(args, fds, Some("command"), None, external, context);
        }
        if precommand.is_none() && name.starts_with(b"%") {
            return self.job_builtin("fg", words, fds).map(Stage::Finished);
        }
        if !disabled && let Some(result) = self.builtin(name, args, fds) {
            return result.map(Stage::Finished).map_err(|mut error| {
                if let (Some(start), [operand, ..], Some(builtin)) = (
                    error.path_start,
                    args,
                    match name.as_slice() {
                        b"." => Some("."),
                        b"source" => Some("source"),
                        _ => None,
                    },
                ) {
                    error.builtin = Some(builtin);
                    // The direct lookup uses the shell's cwd internally.
                    // Report the path as the caller supplied it.
                    if let Ok(native) = word::native(operand)
                        && error.message.get(start..).is_some_and(|path| {
                            path == word::file_path(&self.cwd, native).to_string_lossy()
                        })
                    {
                        error.message.truncate(start);
                        error.message.push_str(&native.to_string_lossy());
                    }
                    if precommand != Some("command")
                        && self.options.contains_id(opt!("posixbuiltins"))
                        && !self.options.contains_id(opt!("interactive"))
                    {
                        self.exit_without_traps();
                    } else {
                        // Only a fatal POSIX lookup failure exits with status 1.
                        error.code = 127;
                    }
                }
                error
            });
        }
        let status = match (!disabled).then_some(name.as_slice()) {
            Some(b":" | b"true") => Ok(0),
            Some(b"false") => Ok(1),
            Some(b"echo") => {
                let bytes = if self.options.contains_id(opt!("bsdecho")) {
                    let mut a = vec![b"-E".to_vec()];
                    a.extend_from_slice(args);
                    output::output(true, &a)?
                } else {
                    output::output(true, args)?
                };
                redirect::write_fd(self, fds, 1, &bytes)?;
                Ok(0)
            }
            Some(b"exit" | b"return") => {
                let name = String::from_utf8_lossy(name);
                self.leave_shell(&name, args, fds)
            }
            Some(b"cd" | b"chdir") => self.change_directory("cd", args, fds).map_err(|e| Fault {
                builtin: Some(if name == b"cd" { "cd" } else { "chdir" }),
                ..e
            }),
            _ if precommand == Some("builtin") => Err(Fault::error(format!(
                "no such builtin: {}",
                String::from_utf8_lossy(name)
            ))),
            _ => {
                #[cfg(windows)]
                if precommand.is_none()
                    && let Some(done) = self.stand_in(name, args, fds)
                {
                    return done.map(Stage::Finished);
                }
                *external = true;
                let result = self.external(
                    name,
                    args,
                    fds,
                    exec.unwrap_or(&builtins::ExecOptions {
                        login: precommand == Some("-"),
                        default_path,
                        replace: context.is_some_and(|cmd| self.ends_process(cmd)),
                        ..Default::default()
                    }),
                    context,
                );
                if matches!(&result, Err(e) if e.code == 127)
                    && !name.contains(&b'/')
                    && self
                        .functions
                        .contains_key(b"command_not_found_handler".as_slice())
                {
                    let mut child = self.subshell(false);
                    child.contain(fds, |child| {
                        child.last =
                            child.call_function(b"command_not_found_handler", words, fds)?;
                        child.exit_hooks(fds);
                        Ok(())
                    })?;
                    return Ok(Stage::Finished(child.last));
                }
                return result.map(Stage::Running);
            }
        }?;
        Ok(Stage::Finished(status))
    }

    fn leave_shell(&mut self, name: &str, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        if name == "logout" && !self.options.contains_id(opt!("login")) {
            return Err(self.abort_builtin(Some("logout"), "not login shell"));
        }
        // Functions and current-shell substitutions have a local scope.
        // Sourced files also accept a return, even through eval,
        // and so does a line typed at a prompt: it must not end the shell.
        let at_prompt = self.options.contains_id(opt!("interactive"))
            && self.options.contains_id(opt!("shinstdin"));
        let is_exit = name != "return"
            || !at_prompt
                && self.scopes.is_empty()
                && !self
                    .eval_context
                    .iter()
                    .any(|context| matches!(context.as_ref(), "file" | "filecode"));
        if is_exit && self.warn_jobs(fds)? {
            // The message is an error like any other. It ends the line.
            self.abort_expansion();
            return Ok(0);
        }
        let code = match args {
            [] => self.last,
            [n] => self.math_operand(n)? as i32,
            _ => {
                return Err(Fault {
                    builtin: builtins::BuiltinId::lookup(name).map(|id| id.name()),
                    ..Fault::error("too many arguments")
                });
            }
        };
        self.jump = Some(if is_exit {
            self.explicit_exit_status = Some(code);
            self.exit_previous_status = Some(self.last);
            if self.defer_exit {
                Jump::DeferredExit(code)
            } else {
                Jump::Exit
            }
        } else {
            Jump::Return
        });
        Ok(code)
    }

    fn abbreviate_home(&mut self, entries: &mut [Vec<u8>]) {
        let Some(home) = self.get("HOME").map(Data::scalar).filter(|h| !h.is_empty()) else {
            return;
        };
        for entry in entries {
            if entry == &home
                || entry
                    .strip_prefix(home.as_slice())
                    .is_some_and(|s| s.starts_with(b"/"))
            {
                entry.splice(..home.len(), *b"~");
            }
        }
    }

    fn abbreviate_directory_stack(&mut self, entries: &mut [Vec<u8>]) {
        let home = self.get("HOME").map(Data::scalar).unwrap_or_default();
        for entry in entries {
            let mut name: &[u8] = b"";
            let mut prefix_len = 0;
            if home.len() > 1 && directory_prefix_matches(entry, &home) {
                prefix_len = home.len();
            }
            for (candidate, path) in self.named_dirs.iter() {
                if matches!(candidate.as_slice(), b"PWD" | b"OLDPWD")
                    || !(path.starts_with(b"/")
                        || word::native(path).is_ok_and(|p| std::path::Path::new(p).is_absolute()))
                {
                    continue;
                }
                let len = path
                    .iter()
                    .rposition(|&byte| !directory_separator(byte))
                    .map_or(0, |i| i + 1);
                // Prefer the abbreviation that saves the most bytes. HOME
                // wins ties because it was considered first.
                if len.saturating_sub(candidate.len()) > prefix_len - name.len()
                    && directory_prefix_matches(entry, &path[..len])
                {
                    name = candidate;
                    prefix_len = len;
                }
            }
            if prefix_len > 0 {
                entry.splice(
                    ..prefix_len,
                    std::iter::once(b'~').chain(name.iter().copied()),
                );
                if cfg!(windows) {
                    for byte in &mut entry[1 + name.len()..] {
                        if *byte == b'\\' {
                            *byte = b'/';
                        }
                    }
                }
            }
        }
    }

    fn dirs(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut flags = Vec::new();
        while let Some((arg, tail)) = args.split_first() {
            let Some(letters) = arg.strip_prefix(b"-") else {
                break;
            };
            args = tail;
            if letters == b"-" {
                break;
            }
            if !letters.iter().all(|b| b"cplv".contains(b)) {
                return Err(Fault::error("dirs: bad option"));
            }
            flags.extend_from_slice(letters);
        }
        let numbered = flags.contains(&b'v');
        let per_line = numbered || flags.contains(&b'p');
        if !per_line && (!args.is_empty() || flags.contains(&b'c')) {
            self.dir_stack = Shared::new(args.to_vec());
            return Ok(0);
        }
        let mut entries = vec![word::directory_bytes(&self.cwd)];
        entries.extend(self.dir_stack.iter().cloned());
        if !flags.contains(&b'l') {
            self.abbreviate_directory_stack(&mut entries);
        }
        if numbered {
            for (i, entry) in entries.iter_mut().enumerate() {
                entry.splice(..0, format!("{i}\t").bytes());
            }
        }
        let mut out = platform::file(fds, 1)?;
        out.write_all(&entries.join(if per_line { &b'\n' } else { &b' ' }))?;
        out.write_all(b"\n")?;
        Ok(0)
    }

    fn resolve_directory(
        &mut self,
        dest: PathBuf,
        physical: bool,
        no_symlinks: bool,
    ) -> Result<(PathBuf, bool)> {
        let mut search = vec![];
        if dest.is_relative() && !dest.starts_with(".") && !dest.starts_with("..") {
            self.ensure_colon_tie("cdpath");
            if let Data::Array(dirs) = self.current("cdpath").data {
                for d in dirs {
                    search.push(PathBuf::from(word::native(&d)?));
                }
            }
        }
        // POSIX looks in the working directory after CDPATH.
        let posix = self.options.contains_id(opt!("posixcd"));
        if posix {
            search.push(PathBuf::new());
        } else if !search
            .iter()
            .any(|p| p.as_os_str().is_empty() || p == std::path::Path::new("."))
        {
            search.insert(0, PathBuf::new());
        }
        let mut failure = None;
        let mut selected = None;
        let resolve = |path: &std::path::Path| {
            if no_symlinks && path.ancestors().any(|p| p.is_symlink()) {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            if physical {
                platform::physical_directory(path)
            } else {
                platform::directory(path)
            }
        };
        for dir in search {
            let candidate = self.cwd.join(&dir).join(&dest);
            // zsh retries a relative operand from the real working
            // directory, which follows the directory if it was renamed.
            let moved = || {
                if !dir.as_os_str().is_empty() || dest.is_absolute() {
                    return None;
                }
                let anchor = self.cwd_anchor.as_ref()?;
                let base = anchor.locate().ok()?;
                platform::physical_directory(&base.join(&dest))
                    .ok()
                    .or_else(|| self.leave_removed_directory(&dest))
            };
            match resolve(&candidate).or_else(|e| moved().ok_or(e)) {
                Ok(path) => {
                    selected = Some((
                        path,
                        !dir.as_os_str().is_empty() && (posix || dir != std::path::Path::new(".")),
                    ));
                    break;
                }
                Err(e) => {
                    if failure.is_none() || e.kind() != io::ErrorKind::NotFound {
                        failure = Some(e);
                    }
                }
            }
        }
        let mut parts = dest.components();
        if selected.is_none()
            && self.options.contains_id(opt!("cdablevars"))
            && let Some(std::path::Component::Normal(name)) = parts.next()
            && let Some(bytes) = self.named_directory(name.as_encoded_bytes())
        {
            let path = self.cwd.join(word::native(&bytes)?).join(parts.as_path());
            if let Ok(path) = resolve(&path) {
                selected = Some((path, true));
            }
        }
        selected.ok_or_else(|| {
            Fault::path(
                &dest.to_string_lossy(),
                failure.unwrap_or_else(|| io::ErrorKind::NotFound.into()),
            )
        })
    }

    /// Where `dest` leads from a working directory that is gone. Its parent is
    /// found by name, and it still is where `.` leads.
    fn leave_removed_directory(&self, dest: &std::path::Path) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        {
            use std::path::Component::{CurDir, ParentDir};
            let open = self.cwd_anchor.as_ref()?.moved_from(&self.cwd)?;
            let up = |part: &std::path::Component<'_>| matches!(part, CurDir | ParentDir);
            let mut parts = dest.components().peekable();
            let mut path = self.cwd.clone();
            let mut left = false;
            while let Some(part) = parts.next_if(up) {
                left |= part == ParentDir && path.pop();
            }
            if !left && parts.peek().is_none() {
                return Some(path);
            }
            let named = platform::directory(&path.join(parts.collect::<PathBuf>()));
            named.ok().or_else(|| {
                let place = platform::DirectoryAnchor::open(&open.join(dest))?.locate();
                platform::directory(&place.ok()?).ok()
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = dest;
            None
        }
    }

    // Model the disappearing shell only in the child's environment, even
    // when the host implements exec by spawning and waiting.
    fn external_environment(
        &self,
        context: Option<&Command<'_>>,
        explicit: bool,
    ) -> platform::Environment {
        let mut environment = self.child_environment();
        self.export_hidden_privates(&mut environment);
        let replacing = context.is_some_and(|cmd| {
            if explicit {
                self.subshell_level == 0
            } else {
                self.eval_context.as_slice() == ["cmdarg"]
                    && !self.options.contains_id(opt!("interactive"))
                    && !self.traps.contains_key("EXIT")
                    && !self.functions.contains_key(b"TRAPEXIT".as_slice())
                    && ends_command_string(&self.script.list, cmd)
            }
        });
        if replacing && let Some(level) = environment.get("SHLVL") {
            let value = params::imported_integer(level.as_encoded_bytes()) as i32;
            environment.set("SHLVL", value.wrapping_sub(1).to_string().as_ref());
        }
        environment
    }

    fn external(
        &self,
        name: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
        options: &builtins::ExecOptions,
        context: Option<&Command<'_>>,
    ) -> Result<platform::Child> {
        self.launch_external(
            name,
            args,
            fds,
            options,
            self.external_environment(context, options.replace),
            if self.monitor_foreground() {
                platform::Launch::Group
            } else {
                platform::Launch::Inherited
            },
        )
    }
    fn launch_external(
        &self,
        name: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
        options: &builtins::ExecOptions,
        mut environment: platform::Environment,
        launch: platform::Launch<'_>,
    ) -> Result<platform::Child> {
        if name.is_empty() {
            return Err(Fault {
                code: 126,
                ..Fault::error("permission denied: ")
            });
        }
        let native = word::native(name).map_err(|_| word::command_not_found(name))?;
        let argv = args
            .iter()
            .map(|arg| word::native(arg))
            .collect::<Result<Vec<_>>>()?;
        environment.clear_for_exec = options.clear_env;
        environment.use_default_path = options.default_path;
        environment.path_dirs = self.options.contains_id(opt!("pathdirs"));
        if !options.default_path && std::path::Path::new(native).file_name() == Some(native) {
            environment.preferred_command = self.find_command(native, false);
        }
        #[cfg(unix)]
        {
            environment.replace_process = options.replace
                && self.owns_process
                && !self.in_pipeline
                && self.substitution_files.is_empty()
                && !self.jobs.has_substitution_files()
                && !self.persistent_relays.active();
        }
        if let Some(zero) = &options.argv0 {
            environment.set("ARGV0", word::native(zero)?);
        } else if options.login && environment.get("ARGV0").is_none() {
            let mut zero = std::ffi::OsString::from("-");
            zero.push(native);
            environment.set("ARGV0", &zero);
        }
        #[cfg(unix)]
        let mut inherited;
        #[cfg(unix)]
        let fds = if self.substitution_pipes.is_empty() {
            fds
        } else {
            inherited = fds.clone();
            self.inherit_substitution_pipes(&mut inherited)?;
            &inherited
        };
        // zeta keeps its own execute mark on Windows (see
        // platform/windows/exec_mark.rs); an external chmod updates it too.
        #[cfg(windows)]
        platform::mirror_external_chmod(native, &argv, &self.cwd);
        #[cfg(unix)]
        {
            environment.directory = self.cwd_anchor.clone();
        }
        let child = platform::spawn(native, &argv, &self.place(), fds, &environment, launch)
            .map_err(|e| {
                let missing = e.kind() == io::ErrorKind::NotFound;
                // The command itself is not at fault.
                if let Some(lost) = e
                    .get_ref()
                    .and_then(|err| err.downcast_ref::<platform::LostDirectory>())
                {
                    return Fault {
                        code: 126,
                        ..Fault::error(lost.to_string())
                    };
                }
                #[cfg(windows)]
                if let Some(interpreter) = e
                    .get_ref()
                    .and_then(|err| err.downcast_ref::<platform::MissingInterpreter>())
                {
                    return Fault {
                        code: 127,
                        ..Fault::error(interpreter.to_string())
                    };
                }
                let path = native.to_string_lossy();
                if missing && !(path.contains('/') || cfg!(windows) && path.contains('\\')) {
                    return word::command_not_found(name);
                }
                Fault {
                    code: if missing { 127 } else { 126 },
                    ..Fault::path(&path, e)
                }
            })?;
        Ok(child)
    }
}

fn directory_separator(byte: u8) -> bool {
    byte == b'/' || cfg!(windows) && byte == b'\\'
}

fn directory_prefix_matches(path: &[u8], prefix: &[u8]) -> bool {
    let Some((start, rest)) = path.split_at_checked(prefix.len()) else {
        return false;
    };
    if !rest.first().is_none_or(|&byte| directory_separator(byte)) {
        return false;
    }
    let drive = cfg!(windows) && prefix.get(1) == Some(&b':') && prefix[0].is_ascii_alphabetic();
    start.iter().zip(prefix).enumerate().all(|(i, (&a, &b))| {
        a == b
            || directory_separator(a) && directory_separator(b)
            || drive && i == 0 && a.eq_ignore_ascii_case(&b)
    })
}

/// The source a function body's lines count from. parse.c gives a body
/// without braces no line numbers, so exec.c leaves LINENO at the caller's
/// line: an empty source puts no body word inside it.
fn line_source<'a>(definition: &'a str, body: &List<'_>) -> &'a str {
    let braced = body.first().is_none_or(|item| {
        (item.source.as_ptr() as usize)
            .checked_sub(definition.as_ptr() as usize)
            .and_then(|offset| definition.get(..offset))
            .is_none_or(|header| {
                header
                    .split_ascii_whitespace()
                    .any(|t| t == "{" || t.ends_with("){"))
            })
    });
    if braced {
        definition
    } else {
        &definition[definition.len()..]
    }
}

#[cfg(test)]
#[path = "tests/e01options_local_options.rs"]
mod e01options_local_options;

#[cfg(test)]
#[path = "tests/c04funcdef.rs"]
mod c04funcdef;

fn rm_star_question(cwd: &std::path::Path, dir: &std::path::Path, dots: bool) -> String {
    let path = if dir.as_os_str().is_empty() {
        cwd.to_owned()
    } else {
        cwd.join(dir)
    };
    let count = std::fs::read_dir(&path)
        .into_iter()
        .flatten()
        .map_while(std::result::Result::ok)
        .filter(|entry| dots || !entry.file_name().as_encoded_bytes().starts_with(b"."))
        .take(101)
        .count();
    let files = match count {
        0 => "all the files".into(),
        1 => "the only file".into(),
        101 => "more than 100 files".into(),
        n => format!("all {n} files"),
    };
    // A rooted argument keeps its spelling even on a drive-based filesystem.
    let bytes = word::directory_bytes(if dir.has_root() { dir } else { &path });
    let name = String::from_utf8_lossy(&bytes);
    format!("zsh: sure you want to delete {files} in {name}")
}

fn report_exit_value(code: i32, stderr: Option<&std::fs::File>) {
    if code != 0
        && let Some(mut stderr) = stderr
    {
        let _ = writeln!(stderr, "zsh: exit {code}");
    }
}

#[cfg(test)]
#[path = "tests/continueonerror_pathscript_printexitvalue.rs"]
mod continueonerror_pathscript_printexitvalue;

#[cfg(test)]
#[path = "tests/e01_prompt_print.rs"]
mod e01_prompt_print;

#[cfg(test)]
#[path = "tests/home_tilde.rs"]
mod home_tilde;
