// Job selection, events and printing follow Src/jobs.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::*;
use platform::{Foreground, JobBackend, JobState};
use std::{
    ffi::OsStr,
    io::{Read, Seek},
    path::Path,
    sync::Mutex,
    time::Duration,
};
#[cfg(test)]
#[path = "tests/jobs_differential.rs"]
mod jobs_differential;
mod pipeline;
#[cfg(any(windows, target_os = "linux"))]
mod standby;
#[cfg(windows)]
pub(super) use standby::LaunchingSubstitution;
#[cfg(any(windows, target_os = "linux"))]
pub(super) use standby::{STANDBY_POOL, Standby};
#[cfg(target_os = "linux")]
pub(super) use standby::{StandbyLaunches, forget_retired, reap_retired};

const ASYNC_SUBSTITUTION: u8 = 5;
#[cfg(any(windows, target_os = "linux"))]
const STANDBY: u8 = 4;
const ASYNC_STANDBY: u8 = 6;
const MONITORED_SUBSTITUTION: u8 = 7;
const MAX_PACKET: u64 = 128 << 20;

// sigqueue carries a value only for an individual process. Use the
// existing signal client for both ways of delivery: the system's
// and that of liminal-net.
fn queued_signal(pid: i32, sig: i32, value: i64) -> io::Result<()> {
    use liminal_net::{Outcome, Signal, SignalTarget, Signals, signals::SendOptions};
    if pid <= 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let signal = Signal::from_number(sig).ok_or(io::ErrorKind::InvalidInput)?;
    let client = Signals::from_env()?;
    let options = SendOptions {
        id: None,
        value: Some(value),
    };
    match client.send_with(&SignalTarget::Pid(pid as u32), signal, &options) {
        Outcome::Delivered(_) => Ok(()),
        Outcome::NoSuchTarget => Err(io::ErrorKind::NotFound.into()),
        Outcome::Refused(why) => Err(io::Error::other(why)),
    }
}

fn send_packet(mut stream: impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() as u64 > MAX_PACKET {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    stream.write_all(&(data.len() as u32).to_le_bytes())?;
    stream.write_all(data)
}

fn receive_packet(mut stream: impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as u64;
    if length > MAX_PACKET {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // A failed writer must never cause a partial command to be evaluated.
    let bytes = zeta_lex::read_bounded(stream, length)?;
    if bytes.len() as u64 != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

struct WorkerState {
    ignored: Vec<String>,
    /// The bodies of the ZERR and DEBUG traps, which a subshell keeps.
    kept_traps: Vec<(String, Vec<u8>)>,
    /// The table that the worker goes on with as a subshell.
    jobs: Table,
    shell_pid: u32,
    last_pid: u32,
    last: i32,
    subshell_level: u32,
    no_cache: bool,
    /// See the field of the shell.
    exiting: bool,
    options: builtins::ShellOptions,
    /// UID, EUID, GID and EGID
    ids: [u32; 4],
    automatic_fpath: fpath::Automatic,
    history: history::History,
    eval_context: Vec<std::borrow::Cow<'static, str>>,
    invocation_name: Vec<u8>,
    argzero: Vec<u8>,
    positional: Arc<Vec<Vec<u8>>>,
    variables: params::Variables,
    functions: functions::Functions,
    aliases: SharedMap<Vec<u8>, Vec<u8>>,
    global_aliases: SharedMap<Vec<u8>, Vec<u8>>,
    suffix_aliases: SharedMap<Vec<u8>, Vec<u8>>,
    named_dirs: SharedMap<Vec<u8>, Vec<u8>>,
    dir_stack: Shared<Vec<Vec<u8>>>,
    styles: Shared<Vec<zutil::Style>>,
    /// What goes along where the line editor can be used: to a shell of `zpty`,
    /// and to a substitution, which can start one.
    editor: zle::Carried,
    for_editor: bool,
    modules: modules::Snapshot,
}
struct WorkerLaunch {
    state: WorkerState,
    cwd: PathBuf,
    exe: PathBuf,
    env: platform::Environment,
    mode: u8,
}

impl WorkerLaunch {
    fn capture(sh: &Shell<'_>, substitution: bool) -> Result<Self> {
        let async_substitution = substitution && !sh.options.contains_id(opt!("monitor"));
        let state = WorkerState::capture(sh, substitution);
        #[allow(unused_mut)]
        let mut env = sh.child_environment();
        #[cfg(unix)]
        {
            env.directory = sh.cwd_anchor.clone();
        }
        #[cfg(unix)]
        if substitution {
            env.substitution_dispositions = substitution_dispositions(sh);
            env.ignore_interrupt =
                async_substitution || state.ignored.iter().any(|sig| sig == "INT");
            env.ignore_quit = async_substitution || state.ignored.iter().any(|sig| sig == "QUIT");
        }
        Ok(Self {
            state,
            cwd: sh.cwd.clone(),
            exe: sh
                .worker
                .clone()
                .ok_or_else(|| Fault::error("no zeta worker executable configured"))?,
            env,
            mode: if async_substitution {
                ASYNC_SUBSTITUTION
            } else if substitution {
                MONITORED_SUBSTITUTION
            } else {
                0
            },
        })
    }

    fn spawn(
        mut self,
        source: &[u8],
        mut child_fds: Descriptors,
        launch: platform::Launch<'_>,
        pipeline_result: Option<&Arc<std::fs::File>>,
    ) -> Result<platform::Child> {
        let async_substitution = self.mode == ASYNC_SUBSTITUTION;
        let mut file = Vec::new();
        #[cfg(windows)]
        let mut pty_ready = None;
        if let Some(result) = pipeline_result {
            let fd = (10..).find(|i| !child_fds.contains_key(i)).unwrap();
            child_fds.insert(fd, Some(result.clone()));
            file.write_all(&[3])?;
            file.write_all(&fd.to_le_bytes())?;
        } else {
            file.write_all(&[match launch {
                platform::Launch::Pty(pty) => 1 + u8::from(pty.echo()),
                _ => self.mode,
            }])?;
            if matches!(self.mode, ASYNC_SUBSTITUTION | MONITORED_SUBSTITUTION) {
                for fd in 0..3 {
                    child_fds.entry(fd).or_insert(None);
                }
                let open: Vec<_> = child_fds
                    .iter()
                    .filter_map(|(&fd, file)| file.as_ref().map(|_| fd))
                    .collect();
                file.write_all(
                    &u32::try_from(open.len())
                        .map_err(io::Error::other)?
                        .to_le_bytes(),
                )?;
                for fd in open {
                    file.write_all(&fd.to_le_bytes())?;
                }
            }
            self.state.for_editor |= matches!(launch, platform::Launch::Pty(_));
            #[cfg(windows)]
            if let platform::Launch::Pty(pty) = launch {
                let fd = (10..).find(|i| !child_fds.contains_key(i)).unwrap();
                child_fds.insert(fd, Some(pty.stop_reader.clone()));
                file.write_all(&fd.to_le_bytes())?;
                let (input, output) = platform::pipe()?;
                let fd = (10..).find(|i| !child_fds.contains_key(i)).unwrap();
                child_fds.insert(fd, Some(Arc::new(output)));
                file.write_all(&fd.to_le_bytes())?;
                pty_ready = Some(input);
            }
        }
        self.state.write(&mut file, async_substitution)?;
        file.write_all(source)?;
        if file.len() as u64 > MAX_PACKET {
            return Err(Fault::error("worker state too large"));
        }
        let child = spawn_with_packet(file, move |input| {
            let fd = (10..).find(|i| !child_fds.contains_key(i)).unwrap();
            child_fds.insert(fd, Some(Arc::new(input)));
            let num = fd.to_string();
            // The worker's process group for signals: 0 is a group of its own.
            let pgid = match launch {
                platform::Launch::Inherited => crate::netsig::pgid(),
                platform::Launch::Join(leader) => leader,
                platform::Launch::Group | platform::Launch::Pty(_) => 0,
            }
            .to_string();
            key_span!(Worker);
            Ok(platform::spawn(
                self.exe.as_os_str(),
                &[
                    OsStr::new("--zeta-worker"),
                    OsStr::new(&num),
                    OsStr::new(&pgid),
                ],
                &self.cwd,
                &child_fds,
                &self.env,
                launch,
            )?)
            // child_fds drops here: the parent's read end closes, so a child
            // that exits unread ends the sender with a broken pipe.
        })?;
        #[cfg(windows)]
        if let Some(ready) = pty_ready {
            // zpty returns once its child has set up the terminal. Synchronize
            // out of band because ConPTY renders console output as screen data.
            // EOF is also possible if the worker exited during initialization.
            platform::ready(&ready, std::time::Duration::from_secs(2))?;
        }
        Ok(child)
    }
}

/// Starts a reader of `packet` and returns only once the whole packet is in
/// the pipe. The reader can run synchronously during launch, so a thread
/// writes while `spawn` runs (a packet may exceed the pipe's capacity); it is
/// joined before returning, because a launching shell that exits right after
/// `&` would otherwise end the thread mid-packet and the worker would read a
/// truncated state ("failed to fill whole buffer").
fn spawn_with_packet<T>(
    packet: Vec<u8>,
    spawn: impl FnOnce(std::fs::File) -> Result<T>,
) -> Result<T> {
    let (input, output) = platform::pipe()?;
    let sender = thread::Builder::new()
        .name("zeta-worker-input".into())
        .spawn(move || send_packet(output, &packet))?;
    let spawned = spawn(input);
    let sent = sender
        .join()
        .map_err(|_| Fault::error("worker input thread panicked"))?;
    let child = spawned?;
    match sent {
        // The child exited before reading; its status reports that.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(child),
        sent => {
            sent?;
            Ok(child)
        }
    }
}

// zsh entersubsh resets list traps through SIGCOUNT. POSIXTRAPS preserves
// explicit ignores, and the shell-only ZERR and DEBUG lie above SIGCOUNT.
pub(super) fn substitution_trap(name: &str, body: &[u8], posix: bool) -> bool {
    matches!(name, "ZERR" | "DEBUG") || posix && body.is_empty()
}

#[cfg(unix)]
fn substitution_dispositions(sh: &Shell<'_>) -> BTreeMap<i32, bool> {
    let mut dispositions: BTreeMap<_, _> = sh
        .environment
        .substitution_dispositions
        .keys()
        .map(|&sig| (sig, false))
        .collect();
    // Make an untrapped monitored producer interruptible even if the parent
    // shell setup ignored QUIT. Async terminal ignores are applied separately.
    dispositions.insert(libc::SIGINT, false);
    dispositions.insert(libc::SIGQUIT, false);
    for (name, body) in sh.traps.iter() {
        // zsh keeps its own CHLD and WINCH handlers even for an empty action.
        if !matches!(name.as_str(), "EXIT" | "CHLD" | "WINCH")
            && let Some(sig) = signals::NAMES.iter().position(|&s| s == name.as_str())
        {
            dispositions.insert(
                sig as i32,
                body.is_empty() && sh.options.contains_id(opt!("posixtraps")),
            );
        }
    }
    dispositions
}

fn worker_ignores<'s>(sh: &'s Shell<'_>, substitution: bool) -> impl Iterator<Item = &'s String> {
    let posix = sh.options.contains_id(opt!("posixtraps"));
    sh.traps
        .iter()
        .filter(move |(name, body)| {
            body.is_empty()
                && if substitution {
                    substitution_trap(name, body, posix)
                } else {
                    matches!(name.as_str(), "INT" | "QUIT")
                }
        })
        .map(|(name, _)| name)
}

fn kept_traps<'s>(sh: &'s Shell<'_>) -> impl Iterator<Item = (&'s String, &'s Vec<u8>)> {
    sh.traps
        .iter()
        .filter(|(name, body)| matches!(name.as_str(), "ZERR" | "DEBUG") && !body.is_empty())
}

impl WorkerState {
    fn capture(sh: &Shell<'_>, substitution: bool) -> Self {
        Self {
            ignored: worker_ignores(sh, substitution).cloned().collect(),
            kept_traps: kept_traps(sh)
                .map(|(name, body)| (name.clone(), body.clone()))
                .collect(),
            jobs: sh.subshell_jobs(),
            shell_pid: sh.shell_pid,
            last_pid: sh.last_pid,
            last: sh.last,
            subshell_level: sh.subshell_level,
            no_cache: sh.no_cache,
            exiting: sh.exiting,
            options: sh.options,
            ids: privileges::current_ids(),
            automatic_fpath: sh.automatic_fpath.clone(),
            history: sh.history.clone(),
            eval_context: sh.eval_context.clone(),
            invocation_name: sh.invocation_name.clone(),
            argzero: sh.argzero.clone(),
            positional: sh.positional.clone(),
            variables: sh.variables.clone(),
            functions: sh.functions.clone(),
            aliases: sh.aliases.clone(),
            global_aliases: sh.global_aliases.clone(),
            suffix_aliases: sh.suffix_aliases.clone(),
            named_dirs: sh.named_dirs.clone(),
            dir_stack: sh.dir_stack.clone(),
            styles: sh.styles.clone(),
            editor: zle::Carried::capture(sh),
            for_editor: substitution,
            modules: sh.modules.snapshot(),
        }
    }
    fn source(
        &self,
        async_signals: bool,
        definitions: &mut Vec<u8>,
        associations: &mut Vec<u8>,
    ) -> Result<Vec<u8>> {
        key_span!(Worker);
        let mut src = vec![];
        for name in &self.ignored {
            src.extend(b"trap '' ");
            src.extend(name.as_bytes());
            src.push(b'\n');
        }
        for (name, dir) in self.named_dirs.iter() {
            src.extend(b"hash -d -- ");
            literal(&mut src, &[name.as_slice(), b"=", dir.as_slice()].concat());
            src.push(b'\n');
        }
        if !self.dir_stack.is_empty() {
            src.extend(b"dirs --");
            for dir in self.dir_stack.iter() {
                src.push(b' ');
                literal(&mut src, dir);
            }
            src.push(b'\n');
        }
        for (name, p) in self.variables.known() {
            if !params::identifier(name) {
                continue;
            }
            if let Data::Association(entries) = &p.data
                && p == &(Parameter {
                    data: p.data.clone(),
                    hide_value: p.hide_value,
                    ..Default::default()
                })
            {
                // Plain association values are already expanded bytes. In particular
                // compinit can register thousands of pairs that need no shell parser.
                write_field(associations, name.as_bytes())?;
                associations.push(u8::from(p.hide_value));
                let count = u32::try_from(entries.len())
                    .map_err(|_| Fault::error("worker association too large"))?;
                associations.extend(count.to_le_bytes());
                for (key, value) in entries.iter() {
                    write_field(associations, key)?;
                    write_field(associations, value)?;
                }
                continue;
            }
            if p.is_unset_special(name) && !p.readonly {
                src.extend(b"unset ");
                src.extend(name.bytes());
            } else if let Some(text) = self.variables.carried(name, p) {
                src.extend(text);
            }
            src.push(b'\n');
        }
        for (name, func) in self.functions.iter() {
            if name == b"TRAPEXIT"
                || async_signals && matches!(name.as_slice(), b"TRAPINT" | b"TRAPQUIT")
                || write_worker_function(definitions, name, func)?
            {
                continue;
            }
            let start = src.len();
            match &func.kind {
                functions::FunctionKind::Defined(def) => {
                    // Parse this definition with the options in effect when it was read.
                    let mut options = Vec::new();
                    for (name, enabled) in [
                        ("rcquotes", def.parse_options.rc_quotes),
                        ("cshjunkieloops", def.parse_options.csh_junkie_loops),
                        ("cshjunkiequotes", def.parse_options.csh_junkie_quotes),
                        ("ignorebraces", def.parse_options.ignore_braces),
                        ("ignoreclosebraces", def.parse_options.ignore_close_braces),
                    ] {
                        if enabled {
                            options.push(name);
                        }
                    }
                    let flags = options.join(" ");
                    if !flags.is_empty() {
                        src.extend(format!("setopt {flags}\n").bytes());
                    }
                    src.extend(b"eval ");
                    literal(&mut src, &def.definition);
                    if !flags.is_empty() {
                        src.extend(format!("\nunsetopt {flags}").bytes());
                    }
                }
                functions::FunctionKind::Body { source, .. } => {
                    literal(&mut src, name);
                    src.extend(b"() {\n");
                    src.extend_from_slice(source);
                    src.extend(b"\n}");
                }
                functions::FunctionKind::Pending { .. } => unreachable!("encoded above"),
            }
            if let Some(spec) = &func.sticky {
                let definition = src.split_off(start);
                src.extend(b"emulate ");
                if spec.reset {
                    src.extend(b"-R ");
                }
                src.extend(spec.mode.bytes());
                for (key, on) in &spec.overrides {
                    src.extend(if *on { b" -o " } else { b" +o " });
                    src.extend(key.bytes());
                }
                src.extend(b" -c ");
                literal(&mut src, &definition);
            }
            src.push(b'\n');
            if func.trace != functions::Trace::default() {
                src.extend(b"functions -");
                if func.trace.local {
                    src.push(b'T');
                }
                if func.trace.nested {
                    src.push(b't');
                }
                if func.trace.warn_nested {
                    src.push(b'W');
                }
                src.extend(b" -- ");
                literal(&mut src, name);
                src.push(b'\n');
            }
        }
        src.extend(b"set --");
        for value in self.positional.iter() {
            src.push(b' ');
            literal(&mut src, value);
        }
        src.push(b'\n');
        if builtins::DEFAULT_ALIASES
            .iter()
            .any(|(name, _)| !self.aliases.contains_key(name.as_bytes()))
        {
            src.extend(b"unalias -a\n");
        }
        for (prefix, table) in [
            ("alias ", &self.aliases),
            ("alias -g ", &self.global_aliases),
            ("alias -s ", &self.suffix_aliases),
        ] {
            for (key, val) in table.iter() {
                src.extend_from_slice(prefix.as_bytes());
                literal(&mut src, &[key.as_slice(), b"=", val].concat());
                src.push(b'\n');
            }
        }
        for (name, body) in &self.kept_traps {
            src.extend(b"trap -- ");
            literal(&mut src, body);
            src.push(b' ');
            src.extend(name.bytes());
            src.push(b'\n');
        }
        Ok(src)
    }
    /// Where the worker is to search for the function directories when it
    /// needs them. The search is not made for its sake.
    fn fpath_preset(&self) -> io::Result<Vec<u8>> {
        let automatic = match &self.automatic_fpath {
            fpath::Automatic::Preset(preset) if !preset.searched() => Some(preset),
            _ => None,
        };
        let variable = self.variables.fpath().filter(|preset| !preset.searched());
        let mut field = vec![];
        if let Some(preset) = automatic.or(variable) {
            field.extend([automatic.is_some(), variable.is_some()].map(u8::from));
            for text in preset.origin() {
                write_field(&mut field, text.as_encoded_bytes())?;
            }
        }
        Ok(field)
    }
    fn write(&self, file: &mut impl Write, async_signals: bool) -> Result<()> {
        for n in [
            self.shell_pid,
            self.last_pid,
            self.last as u32,
            self.subshell_level + 1,
            u32::from(self.no_cache) | u32::from(self.exiting) << 1,
        ]
        .into_iter()
        .chain(self.ids)
        {
            file.write_all(&n.to_le_bytes())?;
        }
        let options = self
            .options
            .iter()
            .map(str::as_bytes)
            .filter(|s| !matches!(*s, b"interactive" | b"monitor" | b"zle"))
            .collect::<Vec<_>>()
            .join(&0);
        let automatic_fpath = env::join_paths(self.automatic_fpath.known().into_iter().flatten())
            .map_err(|e| Fault::error(e.to_string()))?;
        let fpath_preset = self.fpath_preset()?;
        let history = self.history.encode_entries()?;
        let mut definitions = Vec::new();
        let mut associations = Vec::new();
        let prelude = self.source(async_signals, &mut definitions, &mut associations)?;
        for field in [
            &self.eval_context.join(":").into_bytes(),
            &self.invocation_name,
            &self.argzero,
            &options,
            automatic_fpath.as_encoded_bytes(),
            &fpath_preset,
            &history,
            &zutil::encode_styles(&self.styles)?,
            &match self.for_editor {
                true => self.editor.encode()?,
                false => vec![],
            },
            &definitions,
            &associations,
            &self.modules.encode(),
            &self.jobs.encode()?,
            &prelude,
        ] {
            let length =
                u32::try_from(field.len()).map_err(|_| Fault::error("worker state too large"))?;
            file.write_all(&length.to_le_bytes())?;
            file.write_all(field)?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod worker_associations {
    use super::*;

    #[test]
    fn worker_launch_returns_only_after_its_packet_is_in_the_pipe() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let packet = vec![7u8; 1 << 20];
        let started = Arc::new(AtomicBool::new(false));
        let flag = started.clone();
        let reader = spawn_with_packet(packet.clone(), move |input| {
            Ok(thread::spawn(move || {
                thread::sleep(std::time::Duration::from_millis(50));
                flag.store(true, Ordering::SeqCst);
                receive_packet(&input)
            }))
        })
        .unwrap();
        // A detached sender would let the launch return before the reader
        // drained anything; a 1 MiB packet cannot fit in the pipe unread.
        assert!(started.load(Ordering::SeqCst));
        assert_eq!(reader.join().unwrap().unwrap(), packet);
    }

    #[test]
    fn worker_state_uses_a_pipe_and_rejects_incomplete_commands() {
        let mut packet = vec![];
        send_packet(&mut packet, b"example").unwrap();
        packet.pop();
        assert_eq!(
            receive_packet(packet.as_slice()).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let dir = tempfile::tempdir().unwrap();
        let mut parent =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut parent.shell;
        sh.worker = Some("simulated".into());
        sh.environment.worker_probe = Some(Arc::new(|args, _, fds, _, _| {
            let fd = args[1].to_str().unwrap().parse().unwrap();
            let input = platform::file(fds, fd).unwrap();
            let bytes = receive_packet(input).unwrap();
            #[cfg(windows)]
            assert!(matches!(
                platform::read_event(input, Duration::ZERO).unwrap(),
                Some(platform::ReadEvent::Hangup)
            ));
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileTypeExt;
                assert!(input.metadata().unwrap().file_type().is_fifo());
            }
            assert!(bytes.ends_with(&vec![b'x'; 128 << 10]));
            Err(io::Error::other("simulated launch"))
        }));
        let error = sh
            .spawn_worker(
                &vec![b'x'; 128 << 10],
                Descriptors::new(),
                platform::Launch::Group,
            )
            .err()
            .unwrap();
        assert!(error.message.contains("simulated launch"));
    }

    /// A worker is told where to search. Neither its start nor a job for a
    /// standby worker makes the shell itself search.
    #[test]
    fn a_worker_finds_the_function_directories_of_its_shell() {
        let home = tempfile::tempdir().unwrap();
        let mut parent =
            Interactive::with_io(home.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut parent.shell;
        let run = |state: WorkerState, script: &[u8]| {
            let mut packet = vec![0];
            state.write(&mut packet, false).unwrap();
            packet.extend_from_slice(script);
            let mut file = crate::tests::tempfile().unwrap();
            send_packet(&mut file, &packet).unwrap();
            file.rewind().unwrap();
            let fds = Descriptors::from([(9, Some(Arc::new(file)))]);
            execute_worker_with(9, fds, false).unwrap()
        };
        let give = |sh: &mut Shell<'_>| {
            let preset = Arc::new(fpath::Preset::of_shell(OsStr::new("a"), OsStr::new("b")));
            sh.variables.preset_fpath(preset.clone());
            sh.automatic_fpath = fpath::Automatic::Preset(preset.clone());
            preset
        };
        let preset = give(sh);
        let field = WorkerState::capture(sh, false).fpath_preset().unwrap();
        assert_eq!(field, b"\x01\x01\x01\0\0\0a\x01\0\0\0b");
        // Nothing is found from "a" and "b", whatever this process would find.
        let script = b"[[ ${+FPATH} = 1 && -z $FPATH ]] && return 21";
        assert_eq!(run(WorkerState::capture(sh, false), script), 21);
        assert!(!preset.searched());

        let preset = give(sh);
        sh.variables.insert(
            "FPATH".into(),
            Parameter {
                data: Data::Scalar(b"given".to_vec()),
                ..Default::default()
            },
        );
        let state = WorkerState::capture(sh, false);
        assert_eq!(state.fpath_preset().unwrap()[..2], [1, 0]);
        assert_eq!(run(state, b"[[ $FPATH = given ]] && return 22"), 22);
        assert!(!preset.searched());

        // What is known goes along as it is.
        let preset = give(sh);
        assert_eq!(preset.parameter().1.data, Data::Scalar(vec![]));
        let state = WorkerState::capture(sh, false);
        assert!(state.fpath_preset().unwrap().is_empty());
        assert_eq!(run(state, script), 21);
    }

    #[test]
    fn worker_inherits_no_cache_even_after_emulation_changes() {
        let home = tempfile::tempdir().unwrap();
        let mut parent =
            Interactive::with_io(home.path().into(), Descriptors::new(), false).unwrap();
        std::fs::write(home.path().join("plugin"), "return 17").unwrap();
        for disabled in [true, false] {
            parent.shell.no_cache = disabled;
            let mut packet = vec![0];
            WorkerState::capture(&parent.shell, false)
                .write(&mut packet, false)
                .unwrap();
            packet.extend_from_slice(b"emulate -R zsh; ZETA_NO_CACHE=0; LOCALAPPDATA=");
            literal(&mut packet, &word::directory_bytes(home.path()));
            packet.extend_from_slice(
                b"; XDG_CACHE_HOME=$LOCALAPPDATA; source \"$LOCALAPPDATA/plugin\"",
            );
            let mut file = crate::tests::tempfile().unwrap();
            send_packet(&mut file, &packet).unwrap();
            file.rewind().unwrap();
            let fds = Descriptors::from([(9, Some(Arc::new(file)))]);
            assert_eq!(execute_worker_with(9, fds, false).unwrap(), 17);
            assert_eq!(home.path().join("zeta").exists(), !disabled);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_that_cannot_have_the_shells_ids_runs_nothing() {
        let home = tempfile::tempdir().unwrap();
        let parent = Interactive::with_io(home.path().into(), Descriptors::new(), false).unwrap();
        let mut state = WorkerState::capture(&parent.shell, false);
        // No process has this ID, and no call sets it.
        state.ids = [u32::MAX; 4];
        let mut packet = vec![0];
        state.write(&mut packet, false).unwrap();
        packet.extend_from_slice(b"exit 17");
        let mut file = crate::tests::tempfile().unwrap();
        send_packet(&mut file, &packet).unwrap();
        file.rewind().unwrap();
        let fds = Descriptors::from([(9, Some(Arc::new(file)))]);
        assert!(execute_worker_with(9, fds, false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_takes_no_id_from_a_declaration() {
        let home = tempfile::tempdir().unwrap();
        let mut parent =
            Interactive::with_io(home.path().into(), Descriptors::new(), false).unwrap();
        // The value from the time of the declaration. To assign this one fails.
        let id = Parameter {
            data: Data::Scalar(u32::MAX.to_string().into_bytes()),
            number: params::Numeric::Integer(10),
            readonly: true,
            ..Default::default()
        };
        parent.shell.variables.insert("EUID".into(), id);
        let mut packet = vec![0];
        WorkerState::capture(&parent.shell, false)
            .write(&mut packet, false)
            .unwrap();
        packet.extend_from_slice(
            b"[[ ${(t)EUID} == *readonly* && $EUID -ne 4294967295 ]] && exit 17",
        );
        let mut file = crate::tests::tempfile().unwrap();
        send_packet(&mut file, &packet).unwrap();
        file.rewind().unwrap();
        let fds = Descriptors::from([(9, Some(Arc::new(file)))]);
        assert_eq!(execute_worker_with(9, fds, false).unwrap(), 17);
    }

    #[test]
    fn worker_of_a_shell_that_ended_stops_without_a_message() {
        let mut packet = Vec::new();
        send_packet(&mut packet, b"\0a command").unwrap();
        for sent in [0, 2, 4, packet.len() - 1] {
            let mut file = crate::tests::tempfile().unwrap();
            file.write_all(&packet[..sent]).unwrap();
            file.rewind().unwrap();
            let fds = Descriptors::from([(9, Some(Arc::new(file)))]);
            assert_eq!(execute_worker_with(9, fds, false).unwrap(), 141, "{sent}");
        }
    }

    #[test]
    fn worker_has_the_modules_and_aliases_of_its_parent() {
        let home = tempfile::tempdir().unwrap();
        let mut parent =
            Interactive::with_io(home.path().into(), Descriptors::new(), false).unwrap();
        for (setup, job, status) in [
            ("", "zselect -t 0", 127),
            ("zmodload zsh/zselect", "zselect -t 0", 1),
            ("zmodload -u zsh/zselect", "zselect -t 0", 127),
            (
                "zmodload -F zsh/datetime p:EPOCHSECONDS",
                "(( EPOCHSECONDS ))",
                0,
            ),
            ("", "strftime %Y", 127),
            ("", "alias run-help >out", 0),
            ("unalias run-help", "alias run-help >out", 1),
            // The ZERR trap runs in the job, but not for the job as a whole.
            ("trap 'exit 7' ZERR", "{ false; true }", 7),
            ("trap 'exit 7' ZERR", "false", 1),
            ("trap - ZERR", "{ false; true }", 0),
        ] {
            let sh = &mut parent.shell;
            let output = Arc::new(crate::tests::tempfile().unwrap());
            let fds = Descriptors::from([(1, Some(output.clone())), (2, Some(output))]);
            assert_eq!(sh.evaluate(setup.as_bytes(), "setup", &fds).unwrap(), 0);
            let mut packet = vec![0];
            WorkerState::capture(sh, false)
                .write(&mut packet, false)
                .unwrap();
            packet.extend_from_slice(b"PATH=; cd ");
            literal(&mut packet, &word::directory_bytes(home.path()));
            packet.extend_from_slice(b"; ");
            packet.extend_from_slice(job.as_bytes());
            let mut file = crate::tests::tempfile().unwrap();
            send_packet(&mut file, &packet).unwrap();
            file.rewind().unwrap();
            let fds = Descriptors::from([(9, Some(Arc::new(file)))]);
            assert_eq!(
                execute_worker_with(9, fds, false).unwrap(),
                status,
                "{setup}; {job}"
            );
        }
    }

    #[test]
    fn worker_keeps_pinned_autoload_selection_and_flags() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, status) in [("first", 7), ("second", 8)] {
            let path = dir.path().join(folder);
            std::fs::create_dir(&path).unwrap();
            for name in ["explicit", "resolved", "missing", "sticky", "fallback"] {
                std::fs::write(path.join(name), format!("return {status}")).unwrap();
            }
        }
        let fds = Descriptors::new();
        let mut parent = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        parent.shell.evaluate(
            b"fpath=(first); autoload -z $PWD/first/explicit; autoload -URz resolved; autoload -rk missing; autoload -dz $PWD/first/fallback; emulate zsh -o extendedglob -c 'autoload -U $PWD/first/sticky'; functions -tW sticky; fpath=(second first)",
            "setup", &fds
        ).unwrap();
        let mut packet = vec![];
        parent.shell.worker_source(&mut packet).unwrap();
        let mut worker = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut worker.shell;
        sh.evaluate(b"fpath=(second first)", "child", &fds).unwrap();
        restore_worker_functions(sh, &packet).unwrap();
        for (name, ksh, no_alias, explicit, fallback) in [
            ("explicit", false, false, true, false),
            ("resolved", false, true, true, false),
            ("missing", true, false, true, false),
            ("sticky", false, true, false, false),
            ("fallback", false, false, true, true),
        ] {
            let f = &sh.functions[name.as_bytes()];
            assert!(matches!(&f.kind, functions::FunctionKind::Pending {
                path: Some(path), ksh: k, no_alias: u, explicit_style: e, fallback: d,
            } if path == &dir.path().join("first").join(name)
                && (*k, *u, *e, *d) == (ksh, no_alias, explicit, fallback)));
            if name == "sticky" {
                assert!(f.trace.nested && f.sticky.as_ref().unwrap().overrides["extendedglob"]);
                assert!(f.trace.warn_nested);
            }
        }
        for name in ["explicit", "resolved"] {
            assert_eq!(sh.evaluate(name.as_bytes(), "child", &fds).unwrap(), 7);
        }
        std::fs::remove_file(dir.path().join("first/missing")).unwrap();
        assert_eq!(
            sh.evaluate(b"autoload +X missing", "child", &fds).unwrap(),
            1
        );
        std::fs::remove_file(dir.path().join("first/fallback")).unwrap();
        assert_eq!(sh.evaluate(b"fallback", "child", &fds).unwrap(), 8);
    }

    #[test]
    fn ordinary_bytes_round_trip_and_attributed_associations_use_the_prelude() {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        let mut p = Parameter {
            data: Data::association(BTreeMap::from([(vec![255, 0], b"$(echo bad)".to_vec())])),
            ..Default::default()
        };
        sh.variables.insert("plain_assoc".into(), p.clone());
        p.readonly = true;
        sh.variables.insert("attributed_assoc".into(), p);
        let mut associations = Vec::new();
        let prelude = WorkerState::capture(sh, false)
            .source(false, &mut Vec::new(), &mut associations)
            .unwrap();
        assert!(!prelude.windows(11).any(|s| s == b"plain_assoc"));
        assert!(prelude.windows(16).any(|s| s == b"attributed_assoc"));
        let expected = sh.variables.get("plain_assoc").unwrap().clone();
        sh.variables.remove("plain_assoc");
        restore_worker_associations(sh, &associations).unwrap();
        assert!(sh.variables["plain_assoc"] == expected);
    }
}

// A terminal belongs to the foreground shell. A redirected input stays available
// to a producer (including an explicitly closed descriptor).
fn substitution_terminal(fds: &Descriptors, _env: &platform::Environment) -> bool {
    #[cfg(test)]
    if let Some(terminal) = _env.substitution_tty {
        return terminal;
    }
    platform::file(fds, 0).is_ok_and(std::io::IsTerminal::is_terminal)
}

fn substitution_stdin(fds: &mut Descriptors, monitored: bool, terminal: bool) -> io::Result<()> {
    if !monitored && terminal {
        let null = std::fs::File::open(if cfg!(windows) { "NUL" } else { "/dev/null" })?;
        fds.insert(0, Some(Arc::new(null)));
    }
    Ok(())
}

/// A job of the process that this subshell was forked from. Only that process
/// learns what becomes of it.
#[cfg(unix)]
struct ParentsJob(Box<dyn JobBackend>);
#[cfg(unix)]
impl JobBackend for ParentsJob {
    fn has_substitution_files(&self) -> bool {
        self.0.has_substitution_files()
    }
    fn pid(&self) -> u32 {
        self.0.pid()
    }
    fn last_pid(&self) -> u32 {
        self.0.last_pid()
    }
    fn event(&self, _: bool) -> io::Result<Option<JobState>> {
        Ok(None)
    }
    fn signal(&self, sig: i32) -> io::Result<()> {
        self.0.signal(sig)
    }
    fn stages(&self) -> Vec<platform::JobStage> {
        self.0.stages()
    }
}

struct Process {
    #[cfg(unix)]
    parents: bool,
    child: Option<Box<dyn JobBackend>>,
    finished_stages: Vec<platform::JobStage>,
    state: JobState,
}
impl Process {
    /// What a subshell remembers of a job of the shell around it.
    fn snapshot(stages: Vec<platform::JobStage>, state: JobState) -> Self {
        Self {
            #[cfg(unix)]
            parents: true,
            child: None,
            finished_stages: stages,
            state,
        }
    }
    fn refresh(&mut self, block: bool) -> io::Result<JobState> {
        if let Some(child) = &self.child
            && let Some(event) = child.event(block)?
        {
            self.state = event;
            if event.exit_status().is_some() {
                self.finished_stages = child.stages();
                self.child = None;
            }
        }
        Ok(self.state)
    }
}
/// The threads that only wait for a job nobody asks about any more.
static REAPERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub(super) fn reapers() -> usize {
    REAPERS.load(std::sync::atomic::Ordering::Relaxed)
}
/// After a fork: they stayed in the other process.
pub(super) fn forget_reapers() {
    REAPERS.store(0, std::sync::atomic::Ordering::Relaxed);
}
pub(super) struct Reaper;
impl Reaper {
    pub(super) fn new() -> Self {
        REAPERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self
    }
}
impl Drop for Reaper {
    fn drop(&mut self) {
        REAPERS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        // A disowned job can still need its files. Unix also needs waitpid.
        #[cfg(windows)]
        if !self
            .child
            .as_ref()
            .is_some_and(|child| child.has_substitution_files())
        {
            return;
        }
        if let Some(child) = self.child.take() {
            let reaper = Reaper::new();
            let _ = thread::Builder::new()
                .name("zeta-reap".into())
                .spawn(move || {
                    let _reaper = reaper;
                    while let Ok(Some(state @ (JobState::Running | JobState::Stopped(_)))) =
                        child.event(true)
                    {
                        if matches!(state, JobState::Stopped(_)) {
                            thread::sleep(Duration::from_millis(25));
                        }
                    }
                });
        }
    }
}
// A foreground lease returns the terminal to the shell on drop.
trait TerminalLease {
    fn save(&self, job: &mut Job) -> io::Result<()>;
    fn resume(&self, job: &Job) -> io::Result<()>;
    // The job ended: keep the terminal modes it left.
    fn adopt(&mut self);
}
impl TerminalLease for Foreground {
    fn adopt(&mut self) {
        Foreground::adopt(self);
    }
    fn save(&self, job: &mut Job) -> io::Result<()> {
        job.modes = Some(self.modes()?);
        Ok(())
    }
    fn resume(&self, job: &Job) -> io::Result<()> {
        if let Some(modes) = &job.modes {
            self.restore(modes)?;
        }
        Ok(())
    }
}
#[derive(Clone)]
struct Job {
    cwd: PathBuf,
    pid: u32,
    last_pid: u32,
    text: String,
    subjob: Option<usize>,
    no_hup: bool,
    reported: JobState,
    // The state the job table last saw, to notice a stop once.
    seen: JobState,
    #[cfg(windows)]
    child_event_reported: bool,
    modes: Option<platform::TerminalModes>,
    process: Arc<Mutex<Process>>,
}
impl Job {
    fn stages(&self) -> Vec<platform::JobStage> {
        let p = self.process.lock().unwrap();
        let stages = p
            .child
            .as_ref()
            .map_or_else(|| p.finished_stages.clone(), |c| c.stages());
        if stages.is_empty() {
            vec![platform::JobStage {
                pid: self.pid,
                text: self.text.clone(),
                state: p.state,
            }]
        } else {
            stages
        }
    }
    fn state(&self, block: bool) -> io::Result<JobState> {
        self.process.lock().unwrap().refresh(block)
    }
    fn signal(&self, sig: i32) -> io::Result<()> {
        let mut p = self.process.lock().unwrap();
        p.child
            .as_ref()
            .ok_or_else(|| io::Error::other("job has terminated"))?
            .signal(sig)?;
        if sig == 18 {
            p.state = JobState::Running;
        }
        Ok(())
    }
}
const SAVED_STATUSES: usize = 256;
#[derive(Clone, Copy)]
struct FinishedJob {
    id: usize,
    pid: u32,
    last_pid: u32,
    status: i32,
    /// The shell around this subshell started it: only its PID finds it here.
    outer: bool,
}
/// The number that a subshell has in its own job table (Src/jobs.c,
/// clearjobtab). No process belongs to it.
const OWN: usize = 1;
#[derive(Clone, Default)]
pub(super) struct Table {
    entries: BTreeMap<usize, Job>,
    order: Vec<usize>,
    // zsh's curjob and prevjob: %+ and %-, marked + and - by `jobs`.
    current: Option<usize>,
    previous: Option<usize>,
    recent: std::collections::VecDeque<FinishedJob>,
    #[cfg(windows)]
    pending_child_event: bool,
    /// The shell has ended the jobs that ran when it exited.
    hung_up: bool,
    /// The number `OWN` stands for this subshell, until something waits for
    /// that job or disowns it.
    own: bool,
    /// The jobs are those of the shell around this subshell, as they were when
    /// it began. They can be listed, but nothing can be done to them.
    pub(super) inherited: bool,
}
impl Table {
    /// Go on in a subshell. One of a shell with job control (`inherit`) lists
    /// the jobs around it, and each knows the status of those that have ended.
    pub(super) fn for_subshell(&mut self, inherit: bool) {
        for job in &mut self.recent {
            job.id = 0;
            job.outer = true;
        }
        if !self.entries.is_empty() {
            self.leave_entries(inherit);
        }
        #[cfg(windows)]
        {
            self.pending_child_event = false;
        }
        self.own = true;
        self.inherited = inherit;
    }

    fn leave_entries(&mut self, inherit: bool) {
        let ended: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(&id, job)| Some((id, job.state(false).ok()?.exit_status()?)))
            .collect();
        for (id, status) in ended {
            self.retire_with_status(id, status, 0);
            self.recent.back_mut().unwrap().outer = true;
        }
        if inherit {
            for job in self.entries.values_mut() {
                let state = job.state(false).unwrap_or(JobState::Running);
                job.process = Arc::new(Mutex::new(Process::snapshot(job.stages(), state)));
            }
        } else {
            self.entries.clear();
            self.order.clear();
            self.current = self.current.map(|_| OWN);
            self.previous = None;
        }
    }

    /// See `Shell::hides_own_job`.
    pub(super) fn hide_own(&mut self) {
        self.own = false;
    }

    fn is_own(&self, id: usize) -> bool {
        id == OWN && self.own && !self.inherited
    }

    /// After a fork: the jobs stay with the other process alone. Dropping one
    /// would wait for it or close what it reads.
    #[cfg(unix)]
    pub(super) fn forget(&mut self) {
        let own = self.own;
        std::mem::forget(std::mem::replace(
            self,
            Self {
                own,
                ..Self::default()
            },
        ));
    }

    /// After a fork: the jobs keep the state they had.
    #[cfg(unix)]
    pub(super) fn leave_to_parent(&self) {
        for job in self.entries.values() {
            let mut process = job.process.lock().unwrap();
            if !std::mem::replace(&mut process.parents, true)
                && let Some(child) = process.child.take()
            {
                process.child = Some(Box::new(ParentsJob(child)));
            }
        }
    }
    #[cfg(unix)]
    fn is_parents(&self, id: usize) -> bool {
        self.entries
            .get(&id)
            .is_some_and(|job| job.process.lock().unwrap().parents)
    }
    #[cfg(unix)]
    pub(super) fn finish_outputs(&mut self, keep: usize) {
        while self.order.len() > keep {
            let id = self.order.pop().unwrap();
            let job = self.entries.remove(&id).unwrap();
            // A continued child can report Running before its exit. Process::drop
            // defers reaping if the consumer stops instead.
            while matches!(job.state(true), Ok(JobState::Running)) {}
        }
    }

    fn retire(&mut self, id: usize, status: i32) {
        self.retire_with_status(id, status, id);
    }

    fn retire_with_status(&mut self, id: usize, status: i32, saved_id: usize) {
        let job = &self.entries[&id];
        #[cfg(windows)]
        {
            self.pending_child_event |= !job.child_event_reported;
        }
        if self.recent.len() == SAVED_STATUSES {
            self.recent.pop_front();
        }
        self.recent.push_back(FinishedJob {
            id: saved_id,
            pid: job.pid,
            last_pid: job.last_pid,
            status,
            outer: false,
        });
        self.remove(id);
    }

    fn recent_job(&self, spec: &str) -> Option<FinishedJob> {
        if let Some(number) = spec.strip_prefix('%') {
            let id = number.parse::<usize>().ok()?;
            if id == 0 {
                return None;
            }
            self.recent.iter().rev().find(|job| job.id == id).copied()
        } else {
            let pid = spec.parse::<u32>().ok()?;
            self.recent
                .iter()
                .find(|job| job.pid == pid || job.last_pid == pid)
                .copied()
        }
    }

    pub(super) fn count(&self) -> usize {
        self.entries.len()
    }

    #[cfg(unix)]
    pub(super) fn has_substitution_files(&self) -> bool {
        self.entries.values().any(|job| {
            job.process
                .lock()
                .unwrap()
                .child
                .as_ref()
                .is_some_and(|child| child.has_substitution_files())
        })
    }

    pub(super) fn awaiting_notifications(&self) -> bool {
        self.entries
            .values()
            .any(|j| j.reported.exit_status().is_none())
    }
    // Windows process handles become signalled on exit. Report that transition
    // once, even if a preceding jobs or editor notification already polled it.
    #[cfg(windows)]
    pub(super) fn completed_children(&mut self) -> bool {
        let mut changed = std::mem::take(&mut self.pending_child_event);
        for job in self.entries.values_mut() {
            if !job.child_event_reported && matches!(job.state(false), Ok(JobState::Done(_))) {
                job.child_event_reported = true;
                changed = true;
            }
        }
        changed
    }
    pub(super) fn parameter(&self, name: &str) -> Data {
        // zsh has already taken a stop into account when SIGCHLD arrived.
        let mut marks = self.clone();
        marks.observe();
        let mut entries = BTreeMap::new();
        for (&id, job) in &self.entries {
            if name == "jobdirs" {
                entries.insert(
                    id.to_string().into_bytes(),
                    word::directory_bytes(&job.cwd).to_vec(),
                );
                continue;
            }
            let value = if name == "jobtexts" {
                job.text.clone()
            } else {
                let mark = match marks.mark(id) {
                    ' ' => String::new(),
                    mark => mark.to_string(),
                };
                let state = match job.state(false) {
                    Ok(JobState::Running) => "running",
                    Ok(JobState::Stopped(_)) => "suspended",
                    _ => "done",
                };
                let mut text = format!("{state}:{mark}");
                for stage in job.stages() {
                    text.push_str(&format!(":{}={}", stage.pid, state_name(stage.state)));
                }
                text
            };
            entries.insert(id.to_string().into_bytes(), value.into_bytes());
        }
        Data::association(entries)
    }
    // Internal jobs occupy numbers but never participate in jobspec lookup.
    fn free_slot(&self) -> usize {
        let first = if self.own { OWN + 1 } else { 1 };
        (first..)
            .find(|i| {
                !self.entries.contains_key(i)
                    && !self.entries.values().any(|j| j.subjob == Some(*i))
            })
            .unwrap()
    }

    fn insert(
        &mut self,
        cwd: &Path,
        text: String,
        child: Box<dyn JobBackend>,
        state: JobState,
    ) -> usize {
        let id = self.free_slot();
        // A reused PID or job number now refers to the new job. Keep older
        // results available by PID when only the job number was reused.
        self.recent.retain_mut(|old| {
            if old.id == id {
                old.id = 0;
            }
            ![child.pid(), child.last_pid()]
                .iter()
                .any(|p| *p == old.pid || *p == old.last_pid)
        });
        self.entries.insert(
            id,
            Job {
                cwd: cwd.to_owned(),
                pid: child.pid(),
                last_pid: child.last_pid(),
                text,
                subjob: None,
                no_hup: false,
                reported: JobState::Running,
                seen: state,
                #[cfg(windows)]
                child_event_reported: false,
                modes: None,
                process: Arc::new(Mutex::new(Process {
                    #[cfg(unix)]
                    parents: false,
                    child: Some(child),
                    finished_stages: vec![],
                    state,
                })),
            },
        );
        self.order.push(id);
        id
    }
    fn insert_superjob(
        &mut self,
        cwd: &Path,
        text: &str,
        child: Box<dyn JobBackend>,
        state: JobState,
    ) -> usize {
        let id = self.insert(cwd, text.into(), child, state);
        let hidden = self.free_slot();
        self.entries.get_mut(&id).unwrap().subjob = Some(hidden);
        id
    }

    fn remove(&mut self, id: usize) {
        self.entries.remove(&id);
        self.order.retain(|i| *i != id);
        // Src/jobs.c printjob after deletejob.
        if self.current == Some(id) {
            self.current = self.previous;
            self.previous = Some(id);
        }
        if self.previous == Some(id) {
            self.set_previous(None);
        }
    }
    // Src/jobs.c setprevjob: the newest stopped job, else the newest job,
    // other than the current one and `this`.
    fn set_previous(&mut self, this: Option<usize>) {
        self.previous = self.pick_previous(this, None);
    }
    // `running` is a job being continued: bin_fg's makerunning has already
    // cleared its STAT_STOPPED when setprevjob runs.
    fn pick_previous(&self, this: Option<usize>, running: Option<usize>) -> Option<usize> {
        let candidates = || {
            self.entries
                .iter()
                .rev()
                .filter(|(id, _)| Some(**id) != self.current && Some(**id) != this)
        };
        candidates()
            .find(|(id, j)| {
                Some(**id) != running && matches!(j.state(false), Ok(JobState::Stopped(_)))
            })
            .or_else(|| candidates().next())
            .map(|(&id, _)| id)
    }
    // Src/jobs.c bin_fg (zsh 5.9.999) for fg, bg and wait on job `id`: fg and
    // wait exclude the job itself from setprevjob while a current job is
    // left, so `fg %-` moves the `-` mark to another job.
    fn resumed(&mut self, id: usize, bg: bool) {
        if !bg && self.current == Some(id) {
            self.current = self.previous;
            self.previous = Some(id);
        }
        if self.previous == Some(id) {
            let exclude = (!bg && self.current.is_some()).then_some(id);
            self.previous = self.pick_previous(exclude, Some(id));
        } else if self.previous.is_none() {
            self.previous = self.pick_previous(None, Some(id));
        }
        if self.current.is_none() {
            self.current = self.previous;
            self.previous = self.pick_previous(None, Some(id));
        }
    }
    fn is_stopped(&self, id: Option<usize>) -> bool {
        id.and_then(|id| self.entries.get(&id))
            .is_some_and(|j| matches!(j.state(false), Ok(JobState::Stopped(_))))
    }
    // Src/jobs.c spawnjob: a new background job becomes current unless the
    // current job is stopped.
    fn spawned(&mut self, id: usize) {
        if !self.is_stopped(self.current) {
            self.current = Some(id);
            self.set_previous(Some(id));
        } else if !self.is_stopped(self.previous) {
            self.previous = Some(id);
        }
    }
    // Src/jobs.c update_job: a job that stops becomes current.
    fn stopped(&mut self, id: usize) {
        self.previous = self.current;
        self.current = Some(id);
    }
    // Notice stops that happened since the table was last looked at.
    fn observe(&mut self) {
        let stops: Vec<usize> = self
            .entries
            .iter_mut()
            .filter_map(|(&id, j)| {
                let state = j.state(false).ok()?;
                let was = std::mem::replace(&mut j.seen, state);
                (matches!(state, JobState::Stopped(_)) && !matches!(was, JobState::Stopped(_)))
                    .then_some(id)
            })
            .collect();
        for id in stops {
            self.stopped(id);
        }
    }
    // Src/jobs.c setcurjob: drop a current job that no longer exists.
    fn set_current(&mut self) {
        if self.inherited {
            // It looks in the subshell's own table.
            self.current = self.current.and(self.own.then_some(OWN));
            self.previous = None;
        }
        for _ in 0..2 {
            if self
                .current
                .is_some_and(|id| !self.is_own(id) && !self.entries.contains_key(&id))
            {
                self.current = self.previous;
                self.set_previous(None);
            }
        }
    }
    // Src/jobs.c spawnjob: the job number and every process id.
    fn spawn_line(&self, id: usize) -> String {
        let mut line = format!("[{id}]");
        for stage in self.entries[&id].stages() {
            line.push_str(&format!(" {}", stage.pid));
        }
        line
    }
    fn mark(&self, id: usize) -> char {
        if self.current == Some(id) {
            '+'
        } else if self.previous == Some(id) {
            '-'
        } else {
            ' '
        }
    }
    // Src/jobs.c getjob.
    fn resolve(&self, spec: &str) -> Result<usize> {
        let no_such = || Fault::error(format!("{spec}: no such job"));
        let Some(name) = spec.strip_prefix('%') else {
            return spec
                .parse::<u32>()
                .ok()
                .and_then(|pid| {
                    self.entries
                        .iter()
                        .find(|(_, j)| j.pid == pid || j.last_pid == pid)
                        .map(|(&i, _)| i)
                })
                .or_else(|| self.find_name(spec))
                .ok_or_else(|| Fault::error(format!("job not found: {spec}")));
        };
        match name {
            "" | "%" | "+" => self.current.ok_or_else(|| Fault::error("no current job")),
            "-" => self.previous.ok_or_else(|| Fault::error("no previous job")),
            _ if name.starts_with(|c: char| c.is_ascii_digit()) => name
                .bytes()
                .take_while(u8::is_ascii_digit)
                .try_fold(0usize, |n, d| {
                    n.checked_mul(10)?.checked_add(usize::from(d - b'0'))
                })
                .filter(|&id| self.is_own(id) || self.entries.contains_key(&id))
                .ok_or_else(no_such),
            _ => if let Some(part) = name.strip_prefix('?') {
                self.entries
                    .iter()
                    .rev()
                    .find(|(_, j)| j.stages().iter().any(|s| s.text.contains(part)))
                    .map(|(&id, _)| id)
            } else {
                self.find_name(name)
            }
            .ok_or_else(|| Fault::error(format!("job not found: {name}"))),
        }
    }
    pub(super) fn named(&self, name: &[u8]) -> bool {
        !name.is_empty() && std::str::from_utf8(name).is_ok_and(|n| self.find_name(n).is_some())
    }
    // Src/jobs.c findjobnam: the newest job whose first process starts so.
    fn find_name(&self, name: &str) -> Option<usize> {
        // It looks in the subshell's own table alone.
        if self.inherited {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .find(|(_, j)| {
                j.stages()
                    .first()
                    .is_some_and(|s| !s.text.is_empty() && s.text.starts_with(name))
            })
            .map(|(&id, _)| id)
    }
    // Src/jobs.c printjob: one job's lines without the final newline.
    fn render(&self, id: usize, view: &View) -> String {
        let job = &self.entries[&id];
        format_job(id, self.mark(id), job.pid, job.stages(), view)
    }
}
fn format_job(
    id: usize,
    mark: char,
    leader: u32,
    mut stages: Vec<platform::JobStage>,
    view: &View,
) -> String {
    if let ([stage], Some(state)) = (stages.as_mut_slice(), view.state) {
        stage.state = state;
    }
    if view.continued {
        // makerunning: every stopped process of a resumed job is running.
        for stage in &mut stages {
            if matches!(stage.state, JobState::Stopped(_)) {
                stage.state = JobState::Running;
            }
        }
    }
    if view.plain {
        return stages
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
    }
    // The state column fits the longest signal message, at least "continued".
    let len = stages
        .iter()
        .filter_map(|s| match s.state {
            JobState::Stopped(sig) | JobState::Signaled(sig) => Some(signal_message(sig).len()),
            _ => None,
        })
        .fold(9, usize::max);
    let mut out = String::new();
    let mut first = true;
    let mut group = view.group;
    let mut skip = 0;
    let mut i = 0;
    while i < stages.len() {
        // Without -l, processes in the same state share a line while it fits.
        let mut end = i + 1;
        if !view.long {
            let mut width = if view.this { 5 } else { 10 } + len;
            while end < stages.len()
                && stages[end].state == stages[i].state
                && stages[end].text.len() + width + if end + 1 < stages.len() { 3 } else { 0 }
                    <= view.columns
            {
                width += stages[end].text.len() + 2;
                end += 1;
            }
        }
        if !view.this || view.long || view.group {
            if first {
                out.push_str(&format!("[{id}]  {mark} "));
            } else {
                out.push_str(if id > 9 { "        " } else { "       " });
            }
        } else {
            out.push_str("zsh: ");
        }
        if view.long {
            out.push_str(&format!("{} ", stages[i].pid));
        } else if group {
            let leader = leader.to_string();
            skip = leader.len() + 1;
            out.push_str(&leader);
            out.push(' ');
            group = false;
        } else {
            out.push_str(&" ".repeat(skip));
        }
        let state = match stages[i].state {
            JobState::Running if view.continued => "continued".to_string(),
            state => state_name(state),
        };
        out.push_str(&format!("{state:w$}", w = len + 2));
        for (n, stage) in stages[i..end].iter().enumerate() {
            out.push_str(&stage.text);
            if i + n + 1 < stages.len() {
                out.push_str(" | ");
            }
        }
        i = end;
        first = false;
        if i < stages.len() {
            out.push('\n');
        }
    }
    out
}
// How printjob shows a job: `jobs` (and its -l, -p), a notice, or the
// foreground job's own `zsh: ` line.
#[derive(Default)]
struct View {
    long: bool,
    group: bool,
    this: bool,
    continued: bool,
    plain: bool,
    state: Option<JobState>,
    columns: usize,
}
// The state of one process as zsh's printjob and $jobstates name it.
fn state_name(state: JobState) -> String {
    match state {
        JobState::Running => "running".into(),
        JobState::Done(0) => "done".into(),
        JobState::Done(code) => format!("exit {code:<4}").trim_end().to_string(),
        JobState::Stopped(sig) | JobState::Signaled(sig) => signal_message(sig),
    }
}
// Src/signames2.awk sig_msg and Src/jobs.c sigmsg.
fn signal_message(sig: i32) -> String {
    #[cfg(target_os = "linux")]
    if (libc::SIGRTMIN()..=libc::SIGRTMAX()).contains(&sig) {
        return format!("real-time event {}", sig - libc::SIGRTMIN() + 1);
    }
    let Some(name) = usize::try_from(sig)
        .ok()
        .and_then(|n| signals::NAMES.get(n))
    else {
        return "unknown signal".into();
    };
    match *name {
        "EXIT" => "done",
        "ABRT" => "abort",
        "ALRM" => "alarm",
        "BUS" => "bus error",
        "CHLD" => "death of child",
        "CONT" => "continued",
        "FPE" => "floating point exception",
        "HUP" => "hangup",
        "ILL" => "illegal hardware instruction",
        "INT" => "interrupt",
        "POLL" => "i/o ready",
        "KILL" => "killed",
        "PIPE" => "broken pipe",
        "PROF" => "profile signal",
        "PWR" => "power fail",
        "QUIT" => "quit",
        "SEGV" => "segmentation fault",
        "SYS" => "invalid system call",
        "TERM" => "terminated",
        "TRAP" => "trace trap",
        "URG" => "urgent condition",
        "USR1" => "user-defined signal 1",
        "USR2" => "user-defined signal 2",
        "VTALRM" => "virtual time alarm",
        "WINCH" => "window size changed",
        "XCPU" => "cpu limit exceeded",
        "XFSZ" => "file size limit exceeded",
        "STOP" => "suspended (signal)",
        "TSTP" => "suspended",
        "TTIN" => "suspended (tty input)",
        "TTOU" => "suspended (tty output)",
        other => return format!("SIG{other}"),
    }
    .into()
}

// A worker reads its script from an anonymous inherited pipe so the command
// line length and the child's standard input are independent of shell state.
pub fn execute_worker(fd: i32) -> io::Result<i32> {
    #[cfg(feature = "trace-keys")]
    crate::keytrace::enable();
    let fds = platform::inherited()?;
    execute_worker_with(fd, fds, true)
}

fn execute_worker_with(fd: i32, mut fds: Descriptors, install_handlers: bool) -> io::Result<i32> {
    let file = fds
        .remove(&fd)
        .flatten()
        .ok_or(io::ErrorKind::InvalidInput)?;
    let bytes = match receive_packet(file.as_ref()) {
        // The shell ended while it sent the packet: nobody waits for this
        // worker, and its terminal may already show another program.
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(141),
        packet => packet?,
    };
    drop(file);
    let (&mode, bytes) = bytes.split_first().ok_or(io::ErrorKind::UnexpectedEof)?;
    let mut bytes = bytes;
    if matches!(mode, ASYNC_SUBSTITUTION | MONITORED_SUBSTITUTION) {
        // A concurrent embedder can open inheritable fds right up to exec.
        // The table owns them all; drop any unrequested ones before restoring
        // shell state or evaluating a command.
        let mut requested = Descriptors::new();
        for _ in 0..read_number(&mut bytes)? {
            let fd = read_number(&mut bytes)? as i32;
            requested.insert(fd, fds.remove(&fd).flatten());
        }
        fds = requested;
    }
    #[cfg(windows)]
    let pty_ready = if matches!(mode, 1 | 2) {
        let stop = fds
            .remove(&(read_number(&mut bytes)? as i32))
            .flatten()
            .ok_or(io::ErrorKind::InvalidInput)?;
        // Only the parent holds the write end. EOF requests HUP at a shell
        // safe point and leaves the worker free to flush or handle the trap.
        thread::spawn(move || {
            let _ = stop.as_ref().read(&mut [0]);
            signals::queue(1);
        });
        platform::pty_stdio(&mut fds, mode == 2)?;
        Some(
            fds.remove(&(read_number(&mut bytes)? as i32))
                .flatten()
                .ok_or(io::ErrorKind::InvalidInput)?,
        )
    } else {
        None
    };
    #[cfg(any(windows, target_os = "linux"))]
    let control = if matches!(mode, STANDBY | ASYNC_STANDBY) {
        let mut take_fd = || -> io::Result<_> {
            fds.remove(&(read_number(&mut bytes)? as i32))
                .flatten()
                .ok_or(io::ErrorKind::InvalidInput.into())
        };
        Some((
            take_fd()?,
            take_fd()?,
            PathBuf::from(
                word::native(read_field(&mut bytes)?).map_err(|e| io::Error::other(e.message))?,
            ),
        ))
    } else {
        None
    };
    let pipeline_result = if mode == 3 {
        Some(
            fds.remove(&(read_number(&mut bytes)? as i32))
                .flatten()
                .ok_or(io::ErrorKind::InvalidInput)?,
        )
    } else {
        None
    };
    let shell_pid = read_number(&mut bytes)?;
    let last_pid = read_number(&mut bytes)?;
    let status = read_number(&mut bytes)? as i32;
    let level = read_number(&mut bytes)?;
    let flags = read_number(&mut bytes)?;
    let (no_cache, exiting) = (flags & 1 != 0, flags & 2 != 0);
    let mut ids = [0; 4];
    for id in &mut ids {
        *id = read_number(&mut bytes)?;
    }
    // Before anything of the shell's state is evaluated.
    privileges::adopt_ids(ids)?;
    let contexts = read_field(&mut bytes)?;
    let invocation = read_field(&mut bytes)?;
    let argzero = read_field(&mut bytes)?;
    let options = read_field(&mut bytes)?;
    let automatic_fpath = read_field(&mut bytes)?;
    let mut fpath_preset = read_field(&mut bytes)?;
    let history = read_field(&mut bytes)?;
    let styles = zutil::decode_styles(read_field(&mut bytes)?)?;
    let editor = read_field(&mut bytes)?;
    let definitions = read_field(&mut bytes)?;
    let associations = read_field(&mut bytes)?;
    let modules =
        modules::Snapshot::decode(read_field(&mut bytes)?).ok_or(io::ErrorKind::InvalidData)?;
    let jobs = Table::decode(read_field(&mut bytes)?)?;
    let prelude = read_field(&mut bytes)?;
    let source = zeta_parse::decode_source(bytes);
    let script = zeta_parse::parse(&source).map_err(|e| io::Error::other(e.message))?;
    let cwd = start_directory();
    #[cfg(any(windows, target_os = "linux"))]
    let cwd = control.as_ref().map_or(cwd, |(_, _, cwd)| cwd.clone());
    let mut state = new_runtime("zsh", cwd, &[]);
    state.stand_here();
    // A standby worker was told its directory, which has that name.
    #[cfg(target_os = "linux")]
    if control.is_some() {
        state.cwd_anchor = platform::DirectoryAnchor::open(&state.cwd).map(Arc::new);
    }
    #[cfg(windows)]
    {
        state.zpty_worker = matches!(mode, 1 | 2);
    }
    state.no_cache = no_cache;
    if !automatic_fpath.is_empty() {
        let paths = word::native(automatic_fpath).map_err(|e| io::Error::other(e.message))?;
        state.automatic_fpath = env::split_paths(paths).collect::<HashSet<_>>().into();
    }
    if let Some((&[automatic, variable], origin)) = fpath_preset.split_first_chunk() {
        fpath_preset = origin;
        let mut text = || -> io::Result<_> {
            word::native(read_field(&mut fpath_preset)?).map_err(|e| io::Error::other(e.message))
        };
        let preset = Arc::new(fpath::Preset::of_shell(text()?, text()?));
        if automatic != 0 {
            state.automatic_fpath = fpath::Automatic::Preset(preset.clone());
        }
        if variable != 0 {
            state.variables.preset_fpath(preset);
        }
    }
    state.worker = platform::own_program();
    state.own_process_ids();
    state.isolation = privileges::Isolation::Restoring;
    state.host = install_handlers.then(Default::default);
    let mut shell = Shell {
        script: &script,
        source: &source,
        line_index: None,
        first_line: 1,
        parse_options: Default::default(),
        encoding: source.encoding(),
        name: "zsh",
        state: ShellState::Borrowed(&mut state),
        widget_refresh: None,
    };
    if matches!(mode, ASYNC_SUBSTITUTION | ASYNC_STANDBY) {
        shell
            .ignore_substitution_signals()
            .map_err(|e| io::Error::other(e.message))?;
    }
    {
        key_span!(Worker);
        // The prelude declares the parent's parameters, so no autoload of the
        // same name may be waiting that the parent had used up.
        shell.modules.restore(modules);
        restore_worker_associations(&mut shell, associations)?;
        shell.restore_state(prelude, &fds)?;
        shell.jobs = jobs;
    }
    shell.history.restore_entries(history)?;
    restore_worker_functions(&mut shell, definitions)?;
    shell.styles = Shared::new(styles);
    zle::Carried::restore(&mut shell, editor)?;
    #[cfg(feature = "trace-keys")]
    crate::keytrace::flush();
    #[cfg(any(windows, target_os = "linux"))]
    if let Some((control, ack, _)) = control {
        match ack.as_ref().write_all(&[1]) {
            // Linux: the shell dropped this standby (its baseline went stale)
            // before the restore finished. Nobody will send a job.
            Err(e) if cfg!(target_os = "linux") && e.kind() == io::ErrorKind::BrokenPipe => {
                return Ok(0);
            }
            result => result?,
        }
        drop(ack);
        return standby::run_job(&mut shell, fds, &control, shell_pid);
    }
    shell.options = options
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    #[cfg(unix)]
    if matches!(mode, ASYNC_SUBSTITUTION | MONITORED_SUBSTITUTION) {
        shell.environment.substitution_dispositions = substitution_dispositions(&shell);
        shell
            .sync_substitution_dispositions()
            .map_err(|e| io::Error::other(e.message))?;
    }
    shell.owns_process = pipeline_result.is_none();
    shell.isolation = privileges::Isolation::Own;
    shell.pipeline_result = pipeline_result;
    shell.invocation_name = invocation.into();
    shell.argzero = argzero.into();
    shell.subshell_level = level;
    shell.exiting = exiting;
    shell.eval_context = String::from_utf8_lossy(contexts)
        .split(':')
        .map(eval_context_entry)
        .collect();
    shell.last = status;
    shell.shell_pid = shell_pid;
    shell.last_pid = last_pid;
    #[cfg(windows)]
    if let Some(ready) = pty_ready {
        // The parent may have stopped waiting on a slow startup.
        let _ = ready.as_ref().write_all(&[1]);
    }
    let reparse = worker_expands_aliases(mode);
    // A shell of `zpty` is its own: it sees to traps and errors itself.
    shell.job_command = !reparse && !matches!(mode, 1 | 2);
    // This process is there for the one command, as the one that zsh forks.
    shell.job_redirections = mode == 0
        && matches!(script.list.as_slice(), [item] if item.rest.is_empty()
            && item.first.prefix.is_none()
            && matches!(item.first.commands.as_slice(), [cmd] if !cmd.redirections.is_empty()));
    Ok(crate::run_with(&script, &source, "zsh", &mut shell.state, fds, reparse).last)
}
// A substitution body is read again when it runs, so its aliases are those
// current then. Any other job is text the parent already alias-expanded.
pub(crate) fn worker_expands_aliases(mode: u8) -> bool {
    matches!(mode, ASYNC_SUBSTITUTION | MONITORED_SUBSTITUTION)
}
#[cfg(test)]
pub(crate) const WORKER_MODES: [(u8, bool); 4] = [
    (0, false),
    (1, false),
    (ASYNC_SUBSTITUTION, true),
    (MONITORED_SUBSTITUTION, true),
];
fn eval_context_entry(name: &str) -> std::borrow::Cow<'static, str> {
    match name {
        "toplevel" => "toplevel".into(),
        "cmdarg" => "cmdarg".into(),
        "shfunc" => "shfunc".into(),
        "eval" => "eval".into(),
        "file" => "file".into(),
        "trap" => "trap".into(),
        "globqual" => "globqual".into(),
        "equalsubst" => "equalsubst".into(),
        "cmdsubst" => "cmdsubst".into(),
        other => other.to_owned().into(),
    }
}

pub(super) fn read_number(bytes: &mut &[u8]) -> io::Result<u32> {
    let mut n = [0; 4];
    bytes.read_exact(&mut n)?;
    Ok(u32::from_le_bytes(n))
}
pub(super) fn read_field<'a>(bytes: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let size = read_number(bytes)? as usize;
    let (field, rest) = bytes
        .split_at_checked(size)
        .ok_or(io::ErrorKind::UnexpectedEof)?;
    *bytes = rest;
    Ok(field)
}
pub(super) fn write_field(out: &mut Vec<u8>, data: &[u8]) -> io::Result<()> {
    let size = u32::try_from(data.len()).map_err(|_| io::Error::other("worker field too large"))?;
    out.extend(size.to_le_bytes());
    out.extend_from_slice(data);
    Ok(())
}

// Carry ordinary definitions by name without executing an eval or autoload
// command for each inherited entry. The prelude handles sticky modes, traces,
// traps and attached here-documents.
pub(super) fn write_parser_options(out: &mut Vec<u8>, opts: zeta_parse::Options) {
    out.extend(opts.disabled_words.to_le_bytes());
    out.extend(
        [
            opts.interactive,
            opts.interactive_comments,
            opts.sh_glob,
            opts.ksh_glob,
            opts.ignore_braces,
            opts.ignore_close_braces,
            opts.csh_junkie_quotes,
            opts.csh_junkie_loops,
            opts.rc_quotes,
            opts.posix_identifiers,
            opts.short_loops,
            opts.short_repeat,
            opts.multi_func_def,
        ]
        .map(u8::from),
    );
}

fn read_parser_options(input: &mut &[u8]) -> io::Result<zeta_parse::Options> {
    let mut words = [0; 8];
    input.read_exact(&mut words)?;
    let mut flags = [0; 13];
    input.read_exact(&mut flags)?;
    let [
        interactive,
        interactive_comments,
        sh_glob,
        ksh_glob,
        ignore_braces,
        ignore_close_braces,
        csh_junkie_quotes,
        csh_junkie_loops,
        rc_quotes,
        posix_identifiers,
        short_loops,
        short_repeat,
        multi_func_def,
    ] = flags.map(|v| v != 0);
    Ok(zeta_parse::Options {
        disabled_words: u64::from_le_bytes(words),
        asks: false,
        interactive,
        interactive_comments,
        sh_glob,
        ksh_glob,
        ignore_braces,
        ignore_close_braces,
        csh_junkie_quotes,
        csh_junkie_loops,
        rc_quotes,
        posix_identifiers,
        short_loops,
        short_repeat,
        multi_func_def,
    })
}

impl Table {
    /// For another process, where it is only to look at.
    fn encode(&self) -> io::Result<Vec<u8>> {
        fn state(out: &mut Vec<u8>, state: JobState) {
            let (kind, value) = match state {
                JobState::Running => (0, 0),
                JobState::Stopped(sig) => (1, sig),
                JobState::Signaled(sig) => (2, sig),
                JobState::Done(status) => (3, status),
            };
            out.push(kind);
            out.extend(value.to_le_bytes());
        }
        let mut out = vec![u8::from(self.own) | u8::from(self.inherited) << 1];
        for id in [self.current, self.previous] {
            out.extend((id.unwrap_or(0) as u32).to_le_bytes());
        }
        out.extend((self.recent.len() as u32).to_le_bytes());
        for job in &self.recent {
            for n in [job.pid, job.last_pid, job.status as u32] {
                out.extend(n.to_le_bytes());
            }
        }
        for (&id, job) in &self.entries {
            let process = job.process.lock().unwrap();
            for n in [id as u32, job.pid, job.last_pid] {
                out.extend(n.to_le_bytes());
            }
            write_field(&mut out, job.text.as_bytes())?;
            write_field(&mut out, &word::directory_bytes(&job.cwd))?;
            state(&mut out, process.state);
            out.extend((process.finished_stages.len() as u32).to_le_bytes());
            for stage in &process.finished_stages {
                out.extend(stage.pid.to_le_bytes());
                write_field(&mut out, stage.text.as_bytes())?;
                state(&mut out, stage.state);
            }
        }
        Ok(out)
    }

    fn decode(mut bytes: &[u8]) -> io::Result<Self> {
        fn flag(bytes: &mut &[u8]) -> io::Result<u8> {
            let (&first, rest) = bytes.split_first().ok_or(io::ErrorKind::UnexpectedEof)?;
            *bytes = rest;
            Ok(first)
        }
        fn text(bytes: &mut &[u8]) -> io::Result<String> {
            Ok(String::from_utf8_lossy(read_field(bytes)?).into_owned())
        }
        fn state(bytes: &mut &[u8]) -> io::Result<JobState> {
            let kind = flag(bytes)?;
            let value = read_number(bytes)? as i32;
            Ok(match kind {
                0 => JobState::Running,
                1 => JobState::Stopped(value),
                2 => JobState::Signaled(value),
                _ => JobState::Done(value),
            })
        }
        let bytes = &mut bytes;
        let flags = flag(bytes)?;
        let mut mark =
            || Ok::<_, io::Error>(Some(read_number(bytes)? as usize).filter(|&n| n != 0));
        let mut table = Self {
            own: flags & 1 != 0,
            inherited: flags & 2 != 0,
            current: mark()?,
            previous: mark()?,
            ..Self::default()
        };
        for _ in 0..read_number(bytes)? {
            table.recent.push_back(FinishedJob {
                id: 0,
                pid: read_number(bytes)?,
                last_pid: read_number(bytes)?,
                status: read_number(bytes)? as i32,
                outer: true,
            });
        }
        while !bytes.is_empty() {
            let id = read_number(bytes)? as usize;
            let (pid, last_pid) = (read_number(bytes)?, read_number(bytes)?);
            let name = text(bytes)?;
            let cwd = word::native(read_field(bytes)?).map_err(|e| io::Error::other(e.message))?;
            let cwd = PathBuf::from(cwd);
            let now = state(bytes)?;
            let mut stages = Vec::new();
            for _ in 0..read_number(bytes)? {
                stages.push(platform::JobStage {
                    pid: read_number(bytes)?,
                    text: text(bytes)?,
                    state: state(bytes)?,
                });
            }
            let job = Job {
                cwd,
                pid,
                last_pid,
                text: name,
                subjob: None,
                no_hup: false,
                reported: now,
                seen: now,
                #[cfg(windows)]
                child_event_reported: true,
                modes: None,
                process: Arc::new(Mutex::new(Process::snapshot(stages, now))),
            };
            table.entries.insert(id, job);
            table.order.push(id);
        }
        Ok(table)
    }
}

fn write_worker_function(
    out: &mut Vec<u8>,
    name: &[u8],
    function: &functions::Function,
) -> io::Result<bool> {
    use functions::FunctionKind;
    match &function.kind {
        FunctionKind::Defined(d)
            if d.plain_worker_definition()
                && !name.starts_with(b"TRAP")
                && function.sticky.is_none()
                && function.trace == functions::Trace::default() =>
        {
            out.push(u8::from(d.no_alias));
            write_field(out, name)?;
            write_field(out, d.location.0.as_bytes())?;
            out.extend((d.location.1 as u64).to_le_bytes());
            write_parser_options(out, d.parse_options);
            write_field(out, &d.definition)?;
        }
        FunctionKind::Pending {
            path,
            ksh,
            no_alias,
            explicit_style,
            fallback,
        } => {
            // A pending function has no definition to evaluate. Preserve the
            // selected native path even if fpath has changed since registration.
            out.push(2);
            write_field(out, name)?;
            out.extend(
                [
                    *no_alias,
                    *ksh,
                    function.trace.local,
                    function.trace.nested,
                    function.trace.warn_nested,
                    *explicit_style,
                    *fallback,
                ]
                .map(u8::from),
            );
            write_field(
                out,
                path.as_deref()
                    .map_or(&[], |p| p.as_os_str().as_encoded_bytes()),
            )?;
            if let Some(spec) = &function.sticky {
                write_field(out, spec.mode.as_bytes())?;
                out.push(u8::from(spec.reset));
                for (key, enabled) in &spec.overrides {
                    write_field(out, key.as_bytes())?;
                    out.push(u8::from(*enabled));
                }
            }
            write_field(out, &[])?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}
fn restore_worker_associations(sh: &mut Shell<'_>, mut input: &[u8]) -> io::Result<()> {
    while !input.is_empty() {
        let name = std::str::from_utf8(read_field(&mut input)?).map_err(io::Error::other)?;
        let mut hidden = [0];
        input.read_exact(&mut hidden)?;
        let count = read_number(&mut input)?;
        let mut entries = BTreeMap::new();
        for _ in 0..count {
            entries.insert(
                read_field(&mut input)?.to_vec(),
                read_field(&mut input)?.to_vec(),
            );
        }
        sh.variables.insert(
            name.into(),
            Parameter {
                data: Data::association(entries),
                hide_value: hidden[0] != 0,
                ..Default::default()
            },
        );
    }
    Ok(())
}

pub(super) fn restore_worker_functions(shell: &mut Shell<'_>, mut input: &[u8]) -> io::Result<()> {
    use functions::{Function, FunctionCode, FunctionKind};
    while let Some((&tag, rest)) = input.split_first() {
        input = rest;
        let name = read_field(&mut input)?;
        let mut sticky = None;
        let mut trace = functions::Trace::default();
        let kind = match tag {
            0..=1 => {
                let file =
                    std::str::from_utf8(read_field(&mut input)?).map_err(io::Error::other)?;
                let mut line = [0; 8];
                input.read_exact(&mut line)?;
                FunctionKind::Defined(Definition {
                    location: (
                        file.into(),
                        usize::try_from(u64::from_le_bytes(line)).map_err(io::Error::other)?,
                    ),
                    no_alias: tag == 1,
                    parse_options: read_parser_options(&mut input)?,
                    definition: read_field(&mut input)?.into(),
                    tree: FunctionCode::Inherited(Default::default()),
                })
            }
            2 => {
                let mut flags = [0; 7];
                input.read_exact(&mut flags)?;
                let [
                    no_alias,
                    ksh,
                    local,
                    nested,
                    warn_nested,
                    explicit_style,
                    fallback,
                ] = flags.map(|v| v != 0);
                trace = functions::Trace {
                    local,
                    nested,
                    warn_nested,
                };
                let path = read_field(&mut input)?;
                let path = if path.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(
                        word::native(path).map_err(|e| io::Error::other(e.message))?,
                    ))
                };
                let mode = read_field(&mut input)?;
                if !mode.is_empty() {
                    let mut flag = [0];
                    input.read_exact(&mut flag)?;
                    let reset = flag[0] != 0;
                    let mut overrides = BTreeMap::new();
                    loop {
                        let key = std::str::from_utf8(read_field(&mut input)?)
                            .map_err(io::Error::other)?;
                        if key.is_empty() {
                            break;
                        }
                        input.read_exact(&mut flag)?;
                        overrides.insert(key.into(), flag[0] != 0);
                    }
                    sticky = Some(Arc::new(functions::Emulation {
                        mode: functions::Emulation::mode(mode)
                            .ok_or_else(|| io::Error::other("invalid emulation"))?,
                        reset,
                        overrides,
                    }));
                }
                FunctionKind::Pending {
                    path,
                    ksh,
                    no_alias,
                    explicit_style,
                    fallback,
                }
            }
            _ => return Err(io::Error::other("invalid worker function record")),
        };
        shell.functions.insert(
            name.into(),
            Function {
                kind,
                sticky,
                trace,
            },
        );
    }
    Ok(())
}

fn literal(buf: &mut Vec<u8>, value: &[u8]) {
    buf.push(b'\'');
    for &c in value {
        if c == b'\'' {
            buf.extend_from_slice(b"'\\''");
        } else {
            buf.push(c);
        }
    }
    buf.push(b'\'');
}

impl Shell<'_> {
    fn local_job_table(&mut self) {
        if self.jobs.inherited {
            let own = self.jobs.own;
            self.jobs.for_subshell(false);
            self.jobs.own = own;
        }
    }

    /// Whether a subshell of this shell can list its jobs (Src/jobs.c,
    /// clearjobtab).
    pub(super) fn passes_jobs_on(&self) -> bool {
        !self.options.contains_id(opt!("posixjobs"))
            && (self.jobs.inherited || self.options.contains_id(opt!("monitor")))
    }

    /// The job table of a subshell of this shell.
    fn subshell_jobs(&self) -> Table {
        let mut jobs = self.jobs.clone();
        jobs.for_subshell(self.passes_jobs_on());
        jobs
    }

    /// Whether the job that `cmd` is, or whose first stage it is, leaves its
    /// subshell no entry for itself. The entry of a builtin is the job it runs
    /// as, which it does not see. That of a group or a function ends with the
    /// group's own job, unless this was job 1 (Src/exec.c, execcursh).
    pub(super) fn hides_own_job(&self, cmd: &Command<'_>, first: bool) -> bool {
        let group = || first && self.subshell_level == 0 && self.jobs.free_slot() != OWN;
        match &cmd.form {
            Form::Group(_) => group(),
            Form::Simple(parts) => match parts.first() {
                Some(Part::Word(name)) if self.functions.contains_key(name.as_bytes()) => group(),
                Some(Part::Word("jobs" | "wait" | "kill" | "disown")) => true,
                _ => false,
            },
            _ => false,
        }
    }

    /// Run text that gives this shell the state of another one. DEBUG and ZERR
    /// are not for that.
    fn restore_state(&mut self, text: &[u8], fds: &Descriptors) -> io::Result<()> {
        let active = std::mem::replace(&mut self.active_traps, !signals::SIGNAL_TRAPS & !1);
        let result = self.evaluate(text, "zsh", fds);
        self.active_traps = active;
        result.map(|_| ()).map_err(|e| io::Error::other(e.message))
    }
    fn ignore_substitution_signals(&mut self) -> Result<()> {
        for (sig, trap_fn) in [("INT", b"TRAPINT".as_slice()), ("QUIT", b"TRAPQUIT")] {
            self.functions.remove(trap_fn);
            self.traps.insert(sig.into(), Vec::new());
            self.sync_trap(sig)?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn sync_substitution_dispositions(&self) -> Result<()> {
        for sig in &signals::NAMES[1..] {
            self.sync_trap(sig)?;
        }
        Ok(())
    }

    pub(super) fn substitution_reader(
        &mut self,
        code: &[u8],
        fds: &Descriptors,
    ) -> Result<std::fs::File> {
        self.eval_context.push("outsubst".into());
        let result = self.start_substitution_reader(code, fds);
        self.eval_context.pop();
        result
    }

    fn start_substitution_reader(
        &mut self,
        code: &[u8],
        fds: &Descriptors,
    ) -> Result<std::fs::File> {
        #[cfg(windows)]
        if self.editor.is_some() {
            return self.editor_substitution(code, fds);
        }
        // A fork here would make the rest of the key pay a copy-on-write
        // fault for each page it touches. Without a ready worker, fork.
        #[cfg(target_os = "linux")]
        if self.editor.is_some() {
            if let Some(reader) = self.standby_substitution(code, fds) {
                return Ok(reader);
            }
            self.finish_standby_launches();
        }
        let (reader, writer) = platform::pipe()?;
        let mut output = fds.clone();
        output.insert(1, Some(Arc::new(writer)));
        let group = self.options.contains_id(opt!("monitor"));
        let terminal = substitution_terminal(fds, &self.environment);
        substitution_stdin(&mut output, group, terminal)?;
        let (child, reader) = self.launch_substitution(code, reader, output, group)?;
        self.substitution_child(child);
        Ok(reader)
    }

    pub(super) fn launch_substitution(
        &mut self,
        code: &[u8],
        outer: std::fs::File,
        output: Descriptors,
        group: bool,
    ) -> Result<(platform::Child, std::fs::File)> {
        #[cfg(unix)]
        if self.owns_process && platform::single_threaded() {
            key_span!(Worker);
            let mut jobs = Some(self.subshell_jobs());
            return Ok(platform::fork_substitution(
                outer,
                &output,
                &self.substitution_pipes,
                group,
                self.cwd_anchor.as_deref(),
                |blocked, fds| {
                    // Keep the interrupted runtime alive until _exit. Its destructors
                    // own the parent's fd numbers, jobs, PTYs and temporary paths.
                    let mut child = self.clone();
                    child.widget_refresh = None;
                    // The parent's idle workers and launch threads stay its own.
                    #[cfg(target_os = "linux")]
                    {
                        child.standby.clear();
                        child.standby_launches = Default::default();
                    }
                    child.subshell_level += 1;
                    child.first_fd_revision = self.fd_revision;
                    child.jobs = jobs.take().unwrap_or_default();
                    child.substitutions = Table::default();
                    child.output_substitutions = Table::default();
                    child.ptys = Default::default();
                    child.substitution_files.clear();
                    child.coprocess = None;
                    child.pipeline_result = None;
                    child.source_trace_fd = None;
                    if child.cwd_anchor.is_some() {
                        child.stand_here();
                    }
                    // The child remapped its descriptors before resuming here.
                    child.compile_dirs = Default::default();
                    child.fd_handlers = Default::default();
                    child.permanent_fds = Default::default();
                    child.persistent_relays = Default::default();
                    child.math_fds.clear();
                    child.defer_exit = false;
                    child.options.remove_id(opt!("monitor"));
                    child.options.remove_id(opt!("interactive"));
                    child.options.remove_id(opt!("zle"));
                    child.ancestor_loops |= child.loops != 0;
                    child.loops = 0;
                    child.explicit_exit_status = None;
                    let posix = child.options.contains_id(opt!("posixtraps"));
                    child.environment.substitution_dispositions = substitution_dispositions(self);
                    child.environment.inherited_ignores = 0;
                    child
                        .traps
                        .retain_by(|name, body| substitution_trap(name, body, posix));
                    child.functions.remove(b"TRAPEXIT".as_slice());
                    if let Some(host) = &child.host {
                        // Restore the parent's original dispositions in the child.
                        *host.lock().unwrap() = Default::default();
                    }
                    if !group && child.ignore_substitution_signals().is_err() {
                        return 1;
                    }
                    signals::clear_pending();
                    if child.sync_substitution_dispositions().is_err() {
                        return 1;
                    }
                    drop(blocked);
                    child.last = child
                        .evaluate_substitution(code, fds)
                        .unwrap_or_else(|e| child.report(e, fds, None));
                    child.exit_hooks(fds);
                    if child.close_redirections().is_err() {
                        1
                    } else {
                        child.last
                    }
                },
            )?);
        }
        let launch = if group || cfg!(windows) {
            platform::Launch::Group
        } else {
            platform::Launch::Inherited
        };
        #[cfg(unix)]
        let output = {
            let mut inherited = output;
            self.inherit_substitution_pipes(&mut inherited)?;
            inherited
        };
        let child = WorkerLaunch::capture(self, true)?.spawn(code, output, launch, None)?;
        Ok((child, outer))
    }
    #[cfg(unix)]
    pub(super) fn output_child(&mut self, child: platform::Child) {
        self.modules.procsubst_pid = child.pid();
        let runtime = &mut *self.state;
        runtime.output_substitutions.insert(
            &runtime.cwd,
            String::new(),
            Box::new(child),
            JobState::Running,
        );
    }
    pub(super) fn substitution_child(&mut self, child: platform::Child) {
        self.modules.procsubst_pid = child.pid();
        let finished: Vec<_> = self
            .substitutions
            .entries
            .iter()
            .filter(|(_, j)| {
                !matches!(j.state(false), Ok(JobState::Running | JobState::Stopped(_)))
            })
            .map(|(&i, _)| i)
            .collect();
        for i in finished {
            self.substitutions.remove(i);
        }
        let runtime = &mut *self.state;
        runtime.substitutions.insert(
            &runtime.cwd,
            String::new(),
            Box::new(child),
            JobState::Running,
        );
    }
    /// Whether the jobs are this shell's to end. A subshell has no job control,
    /// and neither has a script without a terminal, whatever it has set: zsh
    /// refuses MONITOR there.
    fn controls_jobs(&self) -> bool {
        self.options.contains_id(opt!("monitor"))
            && self.jobs.count() != 0
            && (self.options.contains_id(opt!("interactive"))
                || platform::current_terminal_modes().is_some())
    }

    pub(super) fn warn_jobs(&mut self, fds: &Descriptors) -> Result<bool> {
        if self.job_warning_delay > 0
            || !self.options.contains_id(opt!("checkjobs"))
            || !self.controls_jobs()
        {
            return Ok(false);
        }
        let running = self.options.contains_id(opt!("checkrunningjobs"));
        for job in self.jobs.entries.values() {
            let what = match job.state(false)? {
                JobState::Stopped(_) => "suspended",
                JobState::Running if running => "running",
                _ => continue,
            };
            let warning = Fault::error(format!("you have {what} jobs."));
            self.report_at(warning, fds, self.line);
            self.job_warning_delay = 2;
            return Ok(true);
        }
        Ok(false)
    }
    /// The end of the input: a warning about jobs changes nothing any more.
    pub(super) fn end_jobs(&mut self, fds: &Descriptors) {
        let _ = self.warn_jobs(fds);
        self.hangup_jobs(fds);
    }

    #[cfg(windows)]
    pub(super) fn update_job_hup(&self, enabled: bool) {
        if !self.jobs.inherited {
            for job in self.jobs.entries.values().filter(|j| !j.no_hup) {
                platform::protect_programs(&job.stages(), !enabled);
            }
        }
    }
    // Src/signals.c killrunjobs: only running jobs get SIGHUP. A stopped
    // job is left to the kernel, which hangs up and continues an orphaned
    // stopped process group when the shell exits. It happens once: a job that
    // a hook starts goes on.
    pub(super) fn hangup_jobs(&mut self, fds: &Descriptors) {
        if std::mem::replace(&mut self.jobs.hung_up, true) {
            return;
        }
        if self.options.contains_id(opt!("hup")) && self.controls_jobs() {
            let mut signalled = 0;
            for job in self.jobs.entries.values().filter(|j| !j.no_hup) {
                if matches!(job.state(false), Ok(JobState::Running)) && job.signal(1).is_ok() {
                    signalled += 1;
                }
            }
            if signalled > 0 {
                let warning = Fault::error(format!("warning: {signalled} jobs SIGHUPed"));
                self.report_at(warning, fds, self.line);
            }
        }
    }
    pub(super) fn notify_jobs(&mut self, fds: &Descriptors) {
        #[cfg(unix)]
        crate::signals::collect_quietly();
        self.report_jobs(fds, true);
    }
    fn report_jobs(&mut self, fds: &Descriptors, retire: bool) {
        if !self.options.contains_id(opt!("interactive"))
            || !self.options.contains_id(opt!("monitor"))
        {
            return;
        }
        let long = self.options.contains_id(opt!("longlistjobs"));
        self.jobs.observe();
        let mut changed = Vec::new();
        for (&id, j) in &mut self.jobs.entries {
            if let Ok(state) = j.state(false)
                && j.reported != state
            {
                j.reported = state;
                // update_job prints nothing for a job that was continued.
                if state != JobState::Running {
                    changed.push((id, state));
                }
            }
        }
        for (id, state) in changed {
            let view = View {
                long,
                state: Some(state),
                columns: self.columns(),
                ..View::default()
            };
            if let Ok(mut out) = platform::file(fds, 2) {
                let _ = writeln!(out, "{}", self.jobs.render(id, &view));
            }
        }
        if retire {
            let finished = self
                .jobs
                .entries
                .iter()
                .filter_map(|(&id, j)| Some((id, j.reported.exit_status()?)))
                .collect::<Vec<_>>();
            for (id, status) in finished {
                self.jobs.retire(id, status);
            }
        }
    }
    #[cfg(test)]
    pub(super) fn worker_source(&self, definitions: &mut Vec<u8>) -> Result<Vec<u8>> {
        WorkerState::capture(self, false).source(false, definitions, &mut Vec::new())
    }
    pub(super) fn spawn_worker(
        &self,
        source: &[u8],
        child_fds: Descriptors,
        launch: platform::Launch<'_>,
    ) -> Result<platform::Child> {
        self.spawn_stage(source, None, child_fds, launch, None)
    }

    /// `cmd` is the command that `source` is all of, if it is one alone, and
    /// whether it is the first of its pipeline.
    fn spawn_stage(
        &self,
        source: &[u8],
        cmd: Option<(&Command<'_>, bool)>,
        #[allow(unused_mut)] mut child_fds: Descriptors,
        launch: platform::Launch<'_>,
        pipeline_result: Option<&Arc<std::fs::File>>,
    ) -> Result<platform::Child> {
        #[cfg(unix)]
        self.inherit_substitution_pipes(&mut child_fds)?;
        let mut worker = WorkerLaunch::capture(self, false)?;
        if cmd.is_some_and(|(cmd, first)| self.hides_own_job(cmd, first)) {
            worker.state.jobs.hide_own();
        }
        if matches!(launch, platform::Launch::Pty(_)) {
            worker.state.jobs.for_subshell(false);
        }
        worker.spawn(source, child_fds, launch, pipeline_result)
    }
    /// Start a background job. BG_NICE lowers the priority of its processes.
    pub(super) fn background(&mut self, item: &ListItem<'_>, fds: &Descriptors) -> Result<()> {
        self.environment.lower_priority = self.options.contains_id(opt!("bgnice"));
        self.environment.background_job = true;
        let result = self.background_job(item, fds);
        self.environment.lower_priority = false;
        self.environment.background_job = false;
        result
    }
    fn background_job(&mut self, item: &ListItem<'_>, fds: &Descriptors) -> Result<()> {
        if item.rest.is_empty()
            && item.first.prefix.is_none()
            && let [cmd] = item.first.commands.as_slice()
            && let Form::Simple(parts) = &cmd.form
            && matches!(parts.first(), Some(Part::Word(name)) if name.starts_with('%'))
        {
            let prepared = self.prepare(
                parts,
                !cmd.redirections.is_empty(),
                fds,
                &mut HashMap::new(),
                &mut None,
            )?;
            let mut io = Redirections::new(fds.clone(), Connected::new());
            io.apply(self, &cmd.redirections)?;
            let disown = item.end == Terminator::Disown;
            let restore = disown && self.options.insert_id(opt!("autocontinue"));
            let result = self.job_builtin(
                if disown { "disown" } else { "bg" },
                &prepared.words,
                &io.fds,
            );
            if restore {
                self.options.remove_id(opt!("autocontinue"));
            }
            io.finish()?;
            return result.map(|_| ());
        }
        let mut source = word::bytes(item.source, self.encoding);
        source.push(b'\n');
        for &i in &item.pending_documents {
            let doc = &self.script.documents[i];
            source.extend(word::bytes(&doc.text, self.encoding));
            source.extend(word::bytes(&doc.delimiter, self.encoding));
            source.push(b'\n');
        }
        let mut child_fds = fds.clone();
        if !self.options.contains_id(opt!("monitor")) {
            let null = std::fs::File::open(if cfg!(windows) { "NUL" } else { "/dev/null" })?;
            child_fds.insert(0, Some(Arc::new(null)));
        }
        let child: Box<dyn JobBackend> = if item.rest.is_empty()
            && item.first.prefix.is_none()
            && self.script.documents.is_empty()
            && (self.worker.is_some()
                || item
                    .first
                    .commands
                    .iter()
                    .all(|cmd| self.native_command(cmd)))
        {
            let group = self.launch_pipeline(&item.first, &child_fds)?;
            if group.pid() == 0 {
                let code = match group.event(false)? {
                    Some(JobState::Done(n)) => n,
                    _ => 1,
                };
                Box::new(self.spawn_worker(
                    format!("exit {code}").as_bytes(),
                    child_fds,
                    platform::Launch::Group,
                )?)
            } else {
                Box::new(group)
            }
        } else {
            Box::new(self.spawn_worker(&source, child_fds, platform::Launch::Group)?)
        };
        self.last_pid = child.last_pid();
        self.local_job_table();
        self.job_warning_delay = 0;
        let runtime = &mut *self.state;
        let id = runtime.jobs.insert(
            &runtime.cwd,
            functions::job_item_text(item, &self.script.documents),
            child,
            JobState::Running,
        );
        self.jobs.spawned(id);
        #[cfg(windows)]
        if item.end == Terminator::Disown || !self.options.contains_id(opt!("hup")) {
            platform::protect_programs(&self.jobs.entries[&id].stages(), true);
        }
        if item.end == Terminator::Disown {
            self.jobs.remove(id);
        } else if self.options.contains_id(opt!("monitor")) {
            self.announce_job(id, fds)?;
        }
        Ok(())
    }
    fn announce_job(&self, id: usize, fds: &Descriptors) -> io::Result<()> {
        // spawnjob uses the interactive shell's terminal stream, otherwise stdout.
        let fd = if self.options.contains_id(opt!("interactive")) {
            2
        } else {
            1
        };
        writeln!(platform::file(fds, fd)?, "{}", self.jobs.spawn_line(id))
    }

    /// A hangup does not wait for the job in the foreground. The error has no
    /// text, since nobody is to read one.
    fn leave_foreground(&self) -> io::Result<()> {
        if self.hung_up {
            return Err(io::Error::other(""));
        }
        Ok(())
    }

    fn restore_frozen_tty(&self) {
        if self.tty_frozen
            && let Some(modes) = &self.saved_tty
        {
            let _ = platform::restore_terminal_modes(modes);
        }
    }

    #[cfg(unix)]
    fn foreground_signal_fds<'a>(&self, fds: Option<&'a Descriptors>) -> Option<&'a Descriptors> {
        fds.filter(|_| {
            self.host
                .as_ref()
                .is_some_and(|host| host.lock().unwrap().has_watches())
        })
    }

    pub(super) fn foreground_child(
        &mut self,
        child: platform::Child,
        text: &str,
        trap_fds: Option<&Descriptors>,
    ) -> io::Result<(i32, Option<timing::ProcessUsage>)> {
        let result = if !self.monitor_foreground() {
            // A signal host without callbacks has no traps to run while waiting.
            #[cfg(unix)]
            let trap_fds = if self.signal_ready() {
                trap_fds
            } else {
                self.foreground_signal_fds(trap_fds)
            };
            let code = if let Some(fds) = trap_fds {
                loop {
                    if let Some(code) = child.wait_usage(false)? {
                        break Ok(code);
                    }
                    if self.signal_ready() {
                        self.foreground_signals(fds);
                        self.leave_foreground()?;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            } else {
                // The program is in the group of a shell that ^Z does not stop.
                #[cfg(unix)]
                if let Some(host) = self.host.as_ref().or(self.process_host.as_ref())
                    && host.lock().unwrap().ignores(libc::SIGTSTP)
                {
                    child.outlast_stops();
                }
                child.wait_usage(true).and_then(|outcome| {
                    outcome.ok_or_else(|| io::Error::other("invalid process wait result"))
                })
            };
            self.ungrouped_job_ended();
            code
        } else {
            self.foreground(child, text, trap_fds, |_, state| match state {
                JobState::Done(code) => code,
                JobState::Stopped(sig) | JobState::Signaled(sig) => 128 + sig,
                JobState::Running => unreachable!(),
            })
            .map(|code| (code, None))
        };
        self.restore_frozen_tty();
        result
    }
    fn foreground<C: JobBackend + 'static, T>(
        &mut self,
        child: C,
        text: &str,
        trap_fds: Option<&Descriptors>,
        result: impl FnOnce(&C, JobState) -> T,
    ) -> io::Result<T> {
        self.foreground_with(child, text, trap_fds, Foreground::take, result)
    }
    fn foreground_with<C: JobBackend + 'static, L: TerminalLease, T>(
        &mut self,
        child: C,
        text: &str,
        trap_fds: Option<&Descriptors>,
        take: impl FnOnce(u32) -> io::Result<Option<L>>,
        result: impl FnOnce(&C, JobState) -> T,
    ) -> io::Result<T> {
        let mut tty = None;
        let wait = (|| {
            tty = take(child.pid())?;
            // The child may have read or written the tty before the handoff
            // and stopped for it (SIGTTIN, SIGTTOU): continue it once. Any
            // other stop, even one before the handoff, is the job's own
            // (`kill -TSTP 0` in a quick child), as zsh's child takes the
            // terminal itself before it runs.
            let mut woken = false;
            let mut nap = Duration::from_micros(200);
            loop {
                if let Some(
                    state @ (JobState::Done(_) | JobState::Signaled(_) | JobState::Stopped(_)),
                ) = child.event(trap_fds.is_none())?
                {
                    if matches!(state, JobState::Stopped(21 | 22)) && tty.is_some() && !woken {
                        woken = true;
                        child.signal(18)?;
                        continue;
                    }
                    return Ok(state);
                }
                if let Some(fds) = trap_fds {
                    if self.signal_ready() {
                        self.foreground_signals(fds);
                        self.leave_foreground()?;
                    }
                    thread::sleep(nap);
                    nap = (nap * 2).min(Duration::from_millis(5));
                }
            }
        })();
        let state = match wait {
            Ok(state) => state,
            Err(e) => {
                let runtime = &mut *self.state;
                let id = runtime.jobs.insert(
                    &runtime.cwd,
                    text.into(),
                    Box::new(child),
                    JobState::Running,
                );
                self.jobs.spawned(id);
                return Err(e);
            }
        };
        #[cfg(unix)]
        let continuation = if matches!(state, JobState::Stopped(_))
            && self.current_shell_depth > 0
            // The rest of a widget belongs to the line, and goes on.
            && self.editor.is_none()
            && self.owns_process
            && tty.is_some()
        {
            use std::os::unix::net::UnixStream;
            match UnixStream::pair().and_then(|(reader, writer)| {
                platform::fork_continuation(child.pid()).map(|c| (c, reader, writer))
            }) {
                Ok((None, reader, writer)) => {
                    // The parent owns the tty lease and is the only process
                    // that can waitpid the original pipeline.
                    drop(writer);
                    std::mem::forget(tty);
                    std::mem::forget(std::mem::take(&mut self.jobs));
                    self.continuation = true;
                    self.options.remove_id(opt!("monitor"));
                    self.subshell_level += 1;
                    // zsh's continuation keeps the stop statuses ($? is
                    // 128+signal), after waiting for the subjob to end.
                    pipeline::Superjob::wait_subjob(reader);
                    return Ok(result(&child, state));
                }
                Ok((Some(shell), _, writer)) => Some((shell, writer, self.function_depth > 0)),
                // Keep the stopped child manageable if fork failed.
                Err(_) => None,
            }
        } else {
            None
        };
        let value = result(&child, state);
        let mut stages = child.stages();
        if stages.is_empty() {
            stages.push(platform::JobStage {
                pid: child.pid(),
                text: text.into(),
                state,
            });
        }
        let leader = child.pid();
        let mut id = None;
        if matches!(state, JobState::Stopped(_)) {
            let child: Box<dyn JobBackend> = Box::new(child);
            #[cfg(unix)]
            let continuation = continuation.map(|(shell, writer, in_function)| {
                (
                    Box::new(shell) as Box<dyn JobBackend>,
                    Box::new(writer) as Box<dyn Write + Send + Sync>,
                    in_function,
                )
            });
            #[cfg(not(unix))]
            let continuation = None;
            let runtime = &mut *self.state;
            let new = if let Some((shell, writer, in_function)) = continuation {
                runtime.jump = Some(Jump::EndInput);
                let job = pipeline::Superjob::new(child, shell, writer, in_function);
                let text = if in_function { "" } else { text };
                let id = runtime
                    .jobs
                    .insert_superjob(&runtime.cwd, text, Box::new(job), state);
                stages = runtime.jobs.entries[&id].stages();
                id
            } else {
                runtime.jobs.insert(&runtime.cwd, text.into(), child, state)
            };
            self.jobs.stopped(new);
            if let Some(t) = &tty {
                t.save(self.jobs.entries.get_mut(&new).unwrap())?;
            }
            id = Some(new);
        } else {
            if let Some(t) = &mut tty
                && matches!(state, JobState::Done(_))
            {
                t.adopt();
            }
            self.job_ended(leader, &stages, state);
        }
        if let Some(fds) = trap_fds {
            self.foreground_notice(fds, id, leader, stages, state)?;
        }
        // Unix releases the tty before frozen modes are put back. Windows
        // foreground is a marker with no destructor.
        #[cfg(unix)]
        drop(tty);
        self.restore_frozen_tty();
        if id.is_none() {
            self.refresh_window();
        }
        Ok(value)
    }
    /// The process that leads the job tells how a key ended it.
    fn job_ended(&mut self, leader: u32, stages: &[platform::JobStage], state: JobState) {
        let state = stages
            .iter()
            .find(|stage| stage.pid == leader)
            .map_or(state, |stage| stage.state);
        if let JobState::Signaled(sig @ (2 | 3)) = state {
            self.job_interrupted = Some(sig);
        }
    }
    // The terminal width printjob fits a line of processes into.
    fn columns(&self) -> usize {
        String::from_utf8(self.current("COLUMNS").data.scalar())
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&c| c > 0)
            .unwrap_or(80)
    }
    // Src/jobs.c printjob for the job that held the terminal: a stop, or an
    // end by a signal other than SIGINT and SIGPIPE, gets its `zsh: ` line.
    // After ^C or ^Z the next output starts on a new line.
    fn foreground_notice(
        &mut self,
        fds: &Descriptors,
        id: Option<usize>,
        leader: u32,
        stages: Vec<platform::JobStage>,
        state: JobState,
    ) -> io::Result<()> {
        if !self.options.contains_id(opt!("interactive"))
            || !self.options.contains_id(opt!("monitor"))
        {
            return Ok(());
        }
        let states = || std::iter::once(state).chain(stages.iter().map(|s| s.state));
        // A stop inside a compound command or function is printed for zsh's
        // superjob (handle_sub, synchronous): no extra line break.
        let newline = self.current_shell_depth == 0
            && states().any(|s| matches!(s, JobState::Signaled(2) | JobState::Stopped(20)));
        let show = matches!(state, JobState::Stopped(_))
            || states().any(|s| matches!(s, JobState::Signaled(sig) if sig != 2 && sig != 13));
        let mut out = platform::file(fds, 2)?;
        if newline {
            writeln!(out)?;
        }
        if show {
            let view = self.this_view(Some(state));
            let (number, mark) = id.map_or((0, ' '), |id| (id, self.jobs.mark(id)));
            writeln!(out, "{}", format_job(number, mark, leader, stages, &view))?;
            if let Some(job) = id.and_then(|id| self.jobs.entries.get_mut(&id)) {
                job.reported = state;
            }
        }
        Ok(())
    }
    // The current job's own line: `zsh: suspended  text`.
    fn this_view(&self, state: Option<JobState>) -> View {
        View {
            long: self.options.contains_id(opt!("longlistjobs")),
            this: true,
            state,
            columns: self.columns(),
            ..View::default()
        }
    }
    pub(super) fn acquire_job_terminal<T>(
        &mut self,
        acquire: impl FnOnce() -> io::Result<Option<T>>,
    ) -> io::Result<Option<T>> {
        if !self.options.contains_id(opt!("monitor")) {
            return Ok(None);
        }
        let terminal = acquire()?;
        if terminal.is_none() {
            self.options.remove_id(opt!("monitor"));
        }
        Ok(terminal)
    }

    pub(super) fn monitor_foreground(&self) -> bool {
        cfg!(unix)
            && self.options.contains_id(opt!("monitor"))
            && self.options.contains_id(opt!("interactive"))
            && !self.in_pipeline
            // There is no terminal left to hand to a program of a last hook.
            && !self.hung_up
    }
    pub(super) fn job_builtin(
        &mut self,
        name: &'static str,
        argv: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        self.job_builtin_with(name, argv, fds, Foreground::take, Self::restore_frozen_tty)
    }
    fn job_builtin_with<T: TerminalLease>(
        &mut self,
        name: &'static str,
        argv: &[Vec<u8>],
        fds: &Descriptors,
        take: impl Fn(u32) -> io::Result<Option<T>>,
        restore: impl FnOnce(&Self),
    ) -> Result<i32> {
        let result = self.run_job_builtin(name, argv, fds, take);
        if name == "fg" {
            restore(self);
        }
        result
    }
    fn run_job_builtin<T: TerminalLease>(
        &mut self,
        name: &'static str,
        argv: &[Vec<u8>],
        fds: &Descriptors,
        take: impl Fn(u32) -> io::Result<Option<T>>,
    ) -> Result<i32> {
        let args = argv
            .iter()
            .map(|s| String::from_utf8_lossy(s))
            .collect::<Vec<_>>();
        let args = args.iter().map(|s| s.as_ref()).collect::<Vec<&str>>();
        if matches!(name, "fg" | "bg") && !self.options.contains_id(opt!("monitor")) {
            return Err(Fault {
                builtin: Some(name),
                ..Fault::error("no job control in this shell")
            });
        }
        if name == "kill" {
            return self.kill_builtin(&args, fds);
        }
        let mut flags = String::new();
        let mut args = args.as_slice();
        while let Some((s, rest)) = args.split_first() {
            if !s.starts_with('-') || (name == "wait" && !matches!(*s, "-n" | "--")) {
                break;
            }
            args = rest;
            if *s == "--" {
                break;
            }
            let allowed = match name {
                "jobs" => "dlprsZ",
                "disown" => "ahr",
                "wait" => "n",
                "suspend" => "f",
                _ => "",
            };
            for c in s[1..].chars() {
                if !allowed.contains(c) {
                    return Err(Fault::error(format!("bad option: -{c}")));
                }
                flags.push(c);
            }
        }
        if name == "suspend" {
            if !args.is_empty() {
                return Err(Fault {
                    builtin: Some(name),
                    ..Fault::error("too many arguments")
                });
            }
            // The shell waits for a subshell in a process of its own, so both
            // have to stop. zsh always stops the whole group.
            #[cfg(unix)]
            if self.subshell_level != 0
                && self.isolation == privileges::Isolation::Own
                && !self.owns_process
                && self.pipeline_result.is_none()
            {
                platform::send_signal(0, libc::SIGTSTP)?;
                return Ok(0);
            }
            platform::send_signal(std::process::id() as i32, 19)?;
            return Ok(0);
        }
        if flags.contains('Z') {
            let [s] = args else {
                return Err(Fault {
                    builtin: Some("jobs"),
                    ..Fault::error("-Z requires one argument")
                });
            };
            platform::set_title(s)?;
            return Ok(0);
        }
        if name == "jobs" {
            self.job_warning_delay = 2;
        }
        self.jobs.observe();
        let interactive = self.options.contains_id(opt!("interactive"));
        // Noninteractive shells have no prompt loop to collect completed
        // jobs. Keep their PID statuses when listing or resolving jobspecs.
        if !interactive
            && !self.jobs.inherited
            && (name == "jobs" || name == "wait" && args.iter().any(|s| s.parse::<u32>().is_err()))
        {
            let finished = self
                .jobs
                .entries
                .iter()
                .filter_map(|(&id, job)| Some((id, job.seen.exit_status()?)))
                .collect::<Vec<_>>();
            for (id, status) in finished {
                self.jobs.retire(id, status);
            }
        }
        if name != "jobs" || !self.jobs.inherited {
            self.jobs.set_current();
        }
        let refused = || Fault {
            builtin: Some(name),
            ..Fault::error("can't manipulate jobs in subshell")
        };
        // bin_fg consumes operands in order. A disown or wait can change
        // the meaning of the next jobspec, even when repeated verbatim.
        enum Target<'a> {
            Live(usize),
            Spec(&'a str),
        }
        let next = name == "wait" && flags.contains('n');
        let ids: Vec<_> = if !args.is_empty() {
            args.iter().map(|s| Target::Spec(s)).collect()
        } else if matches!(name, "jobs" | "wait") || flags.contains(['a', 'r']) {
            if next
                && let Some(i) = self.jobs.recent.iter().position(|job| !job.outer)
                && let Some(job) = self.jobs.recent.remove(i)
            {
                return Ok(job.status);
            }
            if name == "jobs" && self.jobs.inherited && self.options.contains_id(opt!("monitor")) {
                return Ok(0);
            }
            self.jobs
                .entries
                .keys()
                .copied()
                .map(Target::Live)
                .collect()
        } else {
            vec![Target::Live(self.jobs.current.ok_or_else(|| Fault {
                builtin: Some(name),
                ..Fault::error("no current job")
            })?)]
        };
        let mut poll = Vec::new();
        let mut result = 0;
        for target in ids {
            if self.jobs.inherited
                && (name == "disown"
                    || name == "wait"
                        && matches!(target, Target::Spec(s) if s.parse::<u32>().is_err()))
            {
                return Err(refused());
            }
            let id = match target {
                Target::Live(id) => id,
                Target::Spec(s) => match self.jobs.resolve(s) {
                    Ok(id) => id,
                    Err(error) => {
                        let pid = (name == "wait").then(|| s.parse::<u32>().ok()).flatten();
                        if name == "wait"
                            && (interactive || pid.is_some())
                            && let Some(job) = self.jobs.recent_job(s)
                        {
                            self.jobs.recent.retain(|j| j.pid != job.pid);
                            if next {
                                return Ok(job.status);
                            }
                            result = job.status;
                            continue;
                        }
                        result = 127;
                        if !self.options.contains_id(opt!("posixbuiltins")) {
                            let message = match (pid, name, s) {
                                (Some(pid), _, _) => {
                                    format!("pid {pid} is not a child of this shell")
                                }
                                // A05execution pins zsh's wait diagnostics.
                                (_, "wait", "%") => "%%: no such job".into(),
                                (_, "wait", "%%" | "%+" | "%-") => format!("{s}: no such job"),
                                _ => error.message,
                            };
                            self.report_at(
                                Fault {
                                    builtin: Some(name),
                                    code: result,
                                    ..Fault::error(message)
                                },
                                fds,
                                self.line,
                            );
                        }
                        if pid.is_none() || next {
                            return Ok(result);
                        }
                        continue;
                    }
                },
            };
            if self.jobs.is_own(id) {
                if matches!(name, "wait" | "disown") {
                    self.jobs.own = false;
                }
                result = 0;
                continue;
            }
            // Nothing to wait for (Src/jobs.c, bin_fg after entersubsh).
            let inherited = self.jobs.inherited;
            #[cfg(unix)]
            let inherited = inherited || self.jobs.is_parents(id);
            if name == "wait" && inherited {
                result = 0;
                if let Target::Spec(s) = target
                    && let Ok(pid) = s.parse::<u32>()
                {
                    result = 127;
                    if !self.options.contains_id(opt!("posixbuiltins")) {
                        let fault = Fault {
                            builtin: Some(name),
                            ..Fault::error(format!("pid {pid} is not a child of this shell"))
                        };
                        self.report_at(fault, fds, self.line);
                    }
                }
                continue;
            }
            if next {
                poll.push(id);
                continue;
            }
            let Some(job) = self.jobs.entries.get(&id).cloned() else {
                continue;
            };
            let state = job.state(false)?;
            match name {
                "jobs" => {
                    // -r and -s filter the implicit list only. Together they select both states.
                    if !args.is_empty()
                        || flags.contains('r') == flags.contains('s')
                        || flags.contains('s') == matches!(state, JobState::Stopped(_))
                    {
                        // `jobs` ignores LONG_LIST_JOBS (bin_fg sets lng from -l and -p).
                        let view = View {
                            long: flags.contains('l'),
                            group: !flags.contains('l') && flags.contains('p'),
                            state: Some(state),
                            columns: self.columns(),
                            ..View::default()
                        };
                        writeln!(platform::file(fds, 1)?, "{}", self.jobs.render(id, &view))?;
                        if flags.contains('d') {
                            let home = self.current("HOME").data.scalar();
                            let home = PathBuf::from(word::native(&home)?);
                            let pwd = job.cwd.to_string_lossy();
                            let display = match job.cwd.strip_prefix(&home) {
                                Ok(tail) if tail.as_os_str().is_empty() => "~".into(),
                                Ok(tail) if !home.as_os_str().is_empty() => {
                                    format!("~/{}", tail.to_string_lossy().replace('\\', "/"))
                                }
                                _ => pwd.into_owned(),
                            };
                            writeln!(platform::file(fds, 1)?, "(pwd : {display})")?;
                        }
                        if let Some(status) = state.exit_status() {
                            // A child can finish between observe() and this
                            // listing. Printing it must not consume wait's PID.
                            self.jobs.retire(id, status);
                        } else {
                            self.jobs.entries.get_mut(&id).unwrap().reported = state;
                        }
                    }
                }
                "disown" => {
                    if flags.contains('r') && state != JobState::Running {
                        continue;
                    }
                    #[cfg(windows)]
                    platform::protect_programs(&job.stages(), true);
                    if flags.contains('h') {
                        self.jobs.entries.get_mut(&id).unwrap().no_hup = true;
                    } else {
                        // AUTO_CONTINUE makes this a bg before the job is dropped.
                        if matches!(state, JobState::Stopped(_))
                            && self.options.contains_id(opt!("autocontinue"))
                        {
                            self.resume_job(id, "bg", fds)?;
                            job.signal(18)?;
                        }
                        self.jobs.remove(id);
                    }
                }
                "bg" => {
                    if !matches!(state, JobState::Stopped(_)) {
                        return Err(Fault::error("job already in background"));
                    }
                    self.resume_job(id, "bg", fds)?;
                    self.last_pid = job.last_pid;
                    job.signal(18)?;
                }
                "wait" | "fg" => {
                    let mut tty = if name == "fg"
                        && self.options.contains_id(opt!("monitor"))
                        && state.exit_status().is_none()
                    {
                        // No child starts here that would bring them back.
                        platform::user_terminal_modes();
                        take(job.pid)?
                    } else {
                        None
                    };
                    if state.exit_status().is_none() {
                        self.resume_job(id, name, fds)?;
                    }
                    if name == "fg" && matches!(state, JobState::Stopped(_)) {
                        if let Some(t) = &tty {
                            t.resume(&job)?;
                        }
                        job.signal(18)?;
                        // A second stop may have exactly the same signal.
                        let entry = self.jobs.entries.get_mut(&id).unwrap();
                        entry.reported = JobState::Running;
                        entry.seen = JobState::Running;
                    }
                    loop {
                        match job.state(false)? {
                            JobState::Running => {
                                if tty.is_some() {
                                    // The job keeps the terminal until it ends.
                                    if self.signal_ready() {
                                        self.foreground_signals(fds);
                                    }
                                } else {
                                    if let Some(sig) = self.pending_signals(fds) {
                                        return Ok(128 + sig);
                                    }
                                    if self.jump.is_some() {
                                        return Ok(self.last);
                                    }
                                }
                                thread::sleep(Duration::from_millis(5));
                            }
                            finished @ (JobState::Done(_) | JobState::Signaled(_)) => {
                                if let Some(t) = &mut tty
                                    && matches!(finished, JobState::Done(_))
                                {
                                    t.adopt();
                                }
                                if name == "wait" {
                                    self.report_jobs(fds, false);
                                } else {
                                    if tty.is_some() {
                                        self.job_ended(job.pid, &job.stages(), finished);
                                    }
                                    self.foreground_notice(
                                        fds,
                                        Some(id),
                                        job.pid,
                                        job.stages(),
                                        finished,
                                    )?;
                                }
                                #[cfg(windows)]
                                self.child_trap(fds);
                                result = finished.exit_status().unwrap();
                                if matches!(target, Target::Spec(s) if s.parse::<u32>().is_ok()) {
                                    self.jobs.remove(id);
                                } else if self.jobs.entries.contains_key(&id) {
                                    // A job-based wait reaps the job, but leaves
                                    // its exit status available to a later PID wait.
                                    self.jobs.retire_with_status(id, result, 0);
                                }
                                if name == "fg" && self.options.contains_id(opt!("monitor")) {
                                    self.refresh_window();
                                }
                                break;
                            }
                            state @ JobState::Stopped(sig) => {
                                if let Some(t) = &tty {
                                    t.save(self.jobs.entries.get_mut(&id).unwrap())?;
                                }
                                if name == "fg" {
                                    // The resumed job stopped in the foreground.
                                    self.jobs.stopped(id);
                                    self.jobs.entries.get_mut(&id).unwrap().seen = state;
                                    self.foreground_notice(
                                        fds,
                                        Some(id),
                                        job.pid,
                                        job.stages(),
                                        state,
                                    )?;
                                }
                                result = 128 + sig;
                                break;
                            }
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        if next {
            if poll.is_empty() {
                return Ok(127);
            }
            loop {
                if let Some(sig) = self.pending_signals(fds) {
                    return Ok(128 + sig);
                }
                if self.jump.is_some() {
                    return Ok(self.last);
                }
                let mut remaining = false;
                for &id in &poll {
                    let Some(job) = self.jobs.entries.get(&id) else {
                        continue;
                    };
                    remaining = true;
                    if let Some(code) = job.state(false)?.exit_status() {
                        self.report_jobs(fds, false);
                        #[cfg(windows)]
                        self.child_trap(fds);
                        self.jobs.remove(id);
                        return Ok(code);
                    }
                }
                if !remaining {
                    return Ok(127);
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(if name == "wait" && args.is_empty() {
            self.jobs.own = false;
            0
        } else {
            result
        })
    }
    // Src/jobs.c bin_fg for fg, bg and wait: reorder %+ and %-, then
    // show fg and bg's job (`continued` when it was stopped).
    fn resume_job(&mut self, id: usize, name: &str, fds: &Descriptors) -> Result<()> {
        let stopped = self.jobs.is_stopped(Some(id));
        self.jobs.resumed(id, name == "bg");
        if name != "wait" {
            let view = View {
                long: self.options.contains_id(opt!("longlistjobs")),
                continued: stopped,
                plain: self.options.contains_id(opt!("posixjobs")),
                columns: self.columns(),
                ..View::default()
            };
            writeln!(platform::file(fds, 2)?, "{}", self.jobs.render(id, &view))?;
        }
        Ok(())
    }
    fn kill_builtin(&mut self, mut args: &[&str], fds: &Descriptors) -> Result<i32> {
        if args.first() == Some(&"-L") {
            let columns = self
                .get("COLUMNS")
                .and_then(|v| String::from_utf8(v.scalar()).ok()?.parse::<usize>().ok())
                .unwrap_or(80);
            let per_line = if columns < 30 {
                1
            } else {
                (columns / 15).min(6)
            };
            let mut out = platform::file(fds, 1)?;
            let mut signals = signals::listed_signals().enumerate().peekable();
            while let Some((index, (number, name))) = signals.next() {
                if signals.peek().is_none() {
                    writeln!(out, "{number:2} {name}")?;
                } else {
                    write!(
                        out,
                        "{number:2} {name:10}{}",
                        if (index + 1).is_multiple_of(per_line) {
                            '\n'
                        } else {
                            ' '
                        }
                    )?;
                }
            }
            return Ok(0);
        }
        if let Some(operands) = args.strip_prefix(&["-l"]) {
            let mut out = platform::file(fds, 1)?;
            if operands.is_empty() {
                writeln!(
                    out,
                    "{}",
                    signals::listed_signals()
                        .map(|(_, s)| s)
                        .collect::<Vec<_>>()
                        .join(" ")
                )?;
            }
            let mut errors = 0;
            for operand in operands {
                if let Ok(status) = operand.parse::<i64>() {
                    let number = status & !128;
                    if let Some(name) = i32::try_from(number).ok().and_then(signals::signal_name) {
                        writeln!(out, "{name}")?;
                    } else {
                        writeln!(out, "{status}")?;
                    }
                } else {
                    let upper = operand.to_ascii_uppercase();
                    let name = upper.strip_prefix("SIG").unwrap_or(&upper);
                    if let Some(number) = signals::number(name) {
                        writeln!(out, "{number}")?;
                    } else {
                        self.kill_error(format!("unknown signal: SIG{name}"), fds);
                        errors += 1;
                    }
                }
            }
            return Ok(errors);
        }
        let mut signal = None;
        let mut value = None;
        while let [flag, rest @ ..] = args {
            let Some(spec) = flag.strip_prefix('-') else {
                break;
            };
            if spec == "q" && value.is_none() {
                let Some((raw, tail)) = rest.split_first() else {
                    self.kill_error("-q: argument expected".into(), fds);
                    return Ok(1);
                };
                let Ok(number) = raw.parse::<i64>() else {
                    self.kill_error(format!("invalid number: {raw}"), fds);
                    return Ok(1);
                };
                value = Some(number);
                args = tail;
                continue;
            }
            if signal.is_some() {
                break;
            }
            args = rest;
            if spec == "-" {
                break;
            }
            let raw = if matches!(spec, "s" | "n") {
                let Some((raw, tail)) = args.split_first() else {
                    self.kill_error(format!("{flag}: argument expected"), fds);
                    return Ok(1);
                };
                args = tail;
                *raw
            } else {
                spec
            };
            if spec == "n" || spec.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                let Ok(n) = raw.parse::<i32>() else {
                    let bad = if spec == "n" { raw } else { *flag };
                    self.kill_error(format!("invalid signal number: {bad}"), fds);
                    return Ok(1);
                };
                signal = Some(n);
            } else if raw.is_empty() {
                self.kill_error("-: signal name expected".into(), fds);
                return Ok(1);
            } else {
                let upper = raw.to_ascii_uppercase();
                let name = upper.strip_prefix("SIG").unwrap_or(&upper);
                signal = if name == "0" {
                    Some(0)
                } else {
                    signals::number(name)
                };
                if signal.is_none() {
                    self.kill_error(format!("unknown signal: SIG{name}"), fds);
                    self.kill_error("type kill -L for a list of signals".into(), fds);
                    return Ok(1);
                }
            }
        }
        let sig = signal.unwrap_or(15);
        if matches!(args.first(), Some(&"-" | &"--")) {
            args = &args[1..];
        }
        if args.is_empty() {
            self.kill_error("not enough arguments".into(), fds);
            return Ok(1);
        }
        let mut errors = 0;
        for target in args {
            let failed = |e| {
                let error = platform::signal_failure(target, e);
                Fault::error(match error.kind() {
                    // Windows has no process of that number.
                    io::ErrorKind::InvalidInput if error.raw_os_error().is_some() => {
                        format!("kill {target} failed: No such process")
                    }
                    io::ErrorKind::InvalidInput => {
                        format!("kill {target} failed: Invalid argument")
                    }
                    _ if error.raw_os_error().is_some() => {
                        format!("kill {target} failed: {}", system_text(&error))
                    }
                    _ => error.to_string(),
                })
            };
            let result = if target.starts_with('%') {
                self.jobs.set_current();
                let id = self.jobs.resolve(target);
                if id.is_err() && self.options.contains_id(opt!("posixbuiltins")) {
                    errors += 1;
                    continue;
                }
                id.and_then(|id| {
                    // Src/jobs.c, bin_kill: the entry it finds in the
                    // subshell's own table has no process.
                    if self.jobs.inherited || self.jobs.is_own(id) {
                        return Ok(());
                    }
                    let job = &self.jobs.entries[&id];
                    let stopped = matches!(job.state(false), Ok(JobState::Stopped(_)));
                    job.signal(sig).map_err(failed)?;
                    // bin_kill continues a stopped job so a terminating
                    // signal takes effect.
                    if stopped && !matches!(sig, 0 | 9 | 18 | 19 | 20 | 21 | 22) {
                        let _ = job.signal(18);
                    }
                    Ok(())
                })
            } else if let Ok(pid) = target.parse::<i32>() {
                #[cfg(unix)]
                if self.queue_parent_signal(pid as u32, sig) {
                    continue;
                }
                // The others end or stop the shell, but not this subshell.
                #[cfg(unix)]
                if pid as u32 == self.shell_pid
                    && sig != 0
                    && !matches!(
                        sig,
                        libc::SIGCHLD | libc::SIGCONT | libc::SIGWINCH | libc::SIGURG
                    )
                {
                    self.leave_shell_process();
                }
                if pid == self.signal_pid(std::process::id()) as i32
                    && sig > 0
                    && let Some(&name) = signals::NAMES.get(sig as usize)
                    && (self.dispatch_trap(name, fds)
                        || sig == 3
                        || sig == 15
                            && pid == std::process::id() as i32
                            && self.options.contains_id(opt!("interactive"))
                        || matches!(sig, 20..=22) && self.options.contains_id(opt!("monitor")))
                {
                    if self.jump.is_some() {
                        return Ok(self.last);
                    }
                    continue;
                }
                #[cfg(windows)]
                if let Some(result) = self.signal_editor_substitution(pid.unsigned_abs(), sig) {
                    if let Err(error) = result {
                        let error = platform::signal_failure(target, error);
                        self.kill_error(error.to_string(), fds);
                        errors += 1;
                    }
                    continue;
                }
                if sig != 0
                    && let Some(value) = value
                {
                    queued_signal(pid, sig, value).map_err(failed)
                } else if let Some(job) = self
                    .jobs
                    .entries
                    .values()
                    .chain(self.substitutions.entries.values())
                    .find(|j| j.pid == pid.unsigned_abs())
                    && cfg!(windows)
                {
                    job.signal(sig).map_err(failed)
                } else {
                    platform::send_signal(pid, sig).map_err(failed)
                }
            } else {
                Err(Fault::error(format!("invalid pid: {target}")))
            };
            if let Err(error) = result {
                self.kill_error(error.message, fds);
                errors += 1;
            }
        }
        Ok(if errors < 126 { errors } else { 1 })
    }
    fn kill_error(&mut self, message: String, fds: &Descriptors) {
        self.report_at(
            Fault {
                builtin: Some("kill"),
                ..Fault::error(message)
            },
            fds,
            self.line,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use JobState::{Done, Running, Signaled, Stopped};

    fn monitored_session() -> Interactive {
        let fds = (0..3)
            .map(|n| (n, Some(Arc::new(crate::tests::tempfile().unwrap()))))
            .collect();
        let mut session = Interactive::with_io(env::current_dir().unwrap(), fds, false).unwrap();
        for opt in ["interactive", "monitor", "hup"] {
            session.shell.options.insert(opt);
        }
        session
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_of_the_shell_forgets_what_the_first_one_started() {
        let mut session = monitored_session();
        let sh = &mut session.shell;
        let children = [
            Simulated::insert(&mut sh.jobs, 71, "job", None),
            Simulated::insert(&mut sh.substitutions, 72, "in", None),
            Simulated::insert(&mut sh.output_substitutions, 73, "out", None),
        ];
        sh.worker = Some(PathBuf::from("zeta"));
        sh.owns_process = true;
        let (standby, _launch) = sh.plan_standby(&Descriptors::new()).unwrap();
        sh.standby.push_back(Arc::new(standby));
        sh.pipeline_result = Some(Arc::new(crate::tests::tempfile().unwrap()));
        sh.leave_first_shell();
        assert_eq!(sh.jobs.count(), 0);
        assert_eq!(sh.substitutions.count(), 0);
        assert_eq!(sh.output_substitutions.count(), 0);
        assert!(sh.standby.is_empty() && sh.pipeline_result.is_none());
        // Nobody waited for one of them or sent it a signal.
        for child in children {
            assert!(child.trace.lock().unwrap().is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn foreground_wait_can_block_with_an_idle_signal_host() {
        let mut session = monitored_session();
        session.shell.host = Some(Default::default());
        assert!(session.shell.polls_signals());
        assert!(
            session
                .shell
                .foreground_signal_fds(Some(&session.fds))
                .is_none()
        );
    }

    #[test]
    fn monitor_needs_a_terminal_only_when_being_enabled() {
        let mut session = monitored_session();
        let (shell, fds) = (&mut session.shell, &session.fds);
        shell
            .option_with_tty("MONITOR", true, fds, || false)
            .unwrap();
        shell
            .option_with_tty("nomonitor", true, fds, || false)
            .unwrap();
        for (name, value) in [("MONITOR", true), ("no_monitor", false)] {
            assert!(shell.option_with_tty(name, value, fds, || false).is_err());
            assert!(!shell.options.contains_id(opt!("monitor")));
            shell.option_with_tty(name, value, fds, || true).unwrap();
            assert!(shell.options.contains_id(opt!("monitor")));
            shell
                .option_with_tty("monitor", false, fds, || false)
                .unwrap();
        }
    }

    fn transcript(fds: &Descriptors, fd: i32) -> String {
        let mut file = platform::file(fds, fd).unwrap();
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    }

    #[derive(Clone)]
    pub(super) struct Simulated {
        pid: u32,
        event: Arc<Mutex<Option<JobState>>>,
        trace: Arc<Mutex<Vec<&'static str>>>,
        on_resume: Option<JobState>,
    }
    impl Simulated {
        pub(super) fn insert(
            table: &mut Table,
            pid: u32,
            name: &str,
            on_resume: Option<JobState>,
        ) -> Self {
            let child = Self {
                pid,
                event: Arc::default(),
                trace: Arc::default(),
                on_resume,
            };
            let id = table.insert(
                Path::new("."),
                name.into(),
                Box::new(child.clone()),
                Running,
            );
            table.spawned(id);
            child
        }
        pub(super) fn emit(&self, state: JobState) {
            assert!(self.event.lock().unwrap().replace(state).is_none());
        }
    }
    impl JobBackend for Simulated {
        fn pid(&self) -> u32 {
            self.pid
        }
        fn event(&self, block: bool) -> io::Result<Option<JobState>> {
            assert!(!block);
            Ok(self.event.lock().unwrap().take())
        }
        fn signal(&self, sig: i32) -> io::Result<()> {
            match sig {
                0 => (),
                1 => {
                    self.trace.lock().unwrap().push("hup");
                    self.emit(Signaled(1));
                }
                18 => {
                    self.trace.lock().unwrap().push("continue");
                    self.emit(
                        self.on_resume
                            .ok_or_else(|| io::Error::other("resume failed"))?,
                    );
                }
                _ => panic!("unexpected signal {sig}"),
            }
            Ok(())
        }
    }

    fn jobstates(table: &Table) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let Data::Association(states) = table.parameter("jobstates") else {
            panic!()
        };
        states
            .sorted_iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    #[test]
    fn script_jobs_list_only_live_children_and_keep_wait_status() {
        for (pid, status) in [(63, 7), (172, 0)] {
            let mut session = monitored_session();
            let (sh, fds) = (&mut session.shell, &session.fds);
            sh.options.remove_id(opt!("interactive"));
            let child = Simulated::insert(&mut sh.jobs, pid, "producer", None);
            sh.announce_job(1, fds).unwrap();
            child.emit(Done(status));
            sh.job_builtin("jobs", &[b"-l".to_vec()], fds).unwrap();
            assert_eq!(transcript(fds, 1), format!("[1] {pid}\n"));
            assert_eq!(transcript(fds, 2), "");
            assert_eq!(
                sh.job_builtin("wait", &[pid.to_string().into_bytes()], fds)
                    .unwrap(),
                status
            );
        }
    }

    #[test]
    fn wait_for_all_jobs_preserves_each_pid_status_for_one_wait() {
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        sh.options.remove_id(opt!("interactive"));
        sh.options.remove_id(opt!("monitor"));
        for (pid, status) in [(81, 4), (82, 7)] {
            Simulated::insert(&mut sh.jobs, pid, "producer", None).emit(Done(status));
        }

        sh.evaluate(b"wait; wait 82; print $?; wait 81; print $?", "zsh", fds)
            .unwrap();
        assert_eq!(transcript(fds, 1), "7\n4\n");
        assert_eq!(transcript(fds, 2), "");
        assert_eq!(sh.job_builtin("wait", &[b"82".to_vec()], fds).unwrap(), 127);
        assert!(transcript(fds, 2).contains("pid 82 is not a child of this shell"));
    }

    #[test]
    fn unmonitored_subshells_do_not_list_parent_jobs() {
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        sh.options.remove_id(opt!("interactive"));
        sh.options.remove_id(opt!("monitor"));
        let parent = Simulated::insert(&mut sh.jobs, 47, "outer", None);
        sh.evaluate(
            b"(jobs); jobs | { read -r line; print -r -- \"$line\"; }
              print ${#$(jobs)}; jobs -p | { read -r line; print -r -- \"$line\"; }
              jobs %1 | :; jobs -p",
            "zsh",
            fds,
        )
        .unwrap();
        assert_eq!(transcript(fds, 1), "\n0\n\n[1]  + 47 running    outer\n");
        assert!(transcript(fds, 2).contains("%1: no such job"));
        parent.emit(Done(0));
    }

    /// Recorded with zsh 5.9.3. Only a shell with job control passes its jobs
    /// on, and those may be listed but not disowned.
    #[test]
    fn disown_in_a_subshell_refuses_the_jobs_of_the_parent() {
        let refused = "disown: can't manipulate jobs in subshell\n";
        let none = "disown: no current job\n";
        for (monitor, job, script, want) in [
            (true, true, "( disown )", refused),
            (true, true, "( disown %1 )", refused),
            (true, false, "( disown )", none),
            (false, false, "( disown )", none),
        ] {
            let mut session = monitored_session();
            let (sh, fds) = (&mut session.shell, &session.fds);
            sh.options.remove_id(opt!("interactive"));
            if !monitor {
                sh.options.remove_id(opt!("monitor"));
            }
            let parent = job.then(|| Simulated::insert(&mut sh.jobs, 47, "outer", None));
            sh.evaluate(format!("{script}; print $?").as_bytes(), "zsh", fds)
                .unwrap();
            assert_eq!(transcript(fds, 1), "1\n", "{script}");
            let error = transcript(fds, 2);
            assert!(error.ends_with(want), "{monitor} {job} {script}: {error}");
            if let Some(parent) = parent {
                parent.emit(Done(0));
            }
        }
    }

    #[test]
    fn jobdirs_keeps_each_jobs_starting_directory() {
        let mut session = monitored_session();
        let sh = &mut session.shell;
        let first = sh.cwd.clone();
        Simulated::insert(&mut sh.jobs, 47, "one", None);
        let second = first.join("elsewhere");
        Simulated::insert(&mut sh.jobs, 48, "two", None);
        sh.jobs.entries.get_mut(&1).unwrap().cwd = first.clone();
        sh.jobs.entries.get_mut(&2).unwrap().cwd = second.clone();
        let expected = [(b"1", first), (b"2", second)]
            .map(|(id, dir)| (id.to_vec(), word::directory_bytes(&dir).to_vec()));
        assert_eq!(
            sh.get("jobdirs"),
            Some(Data::association(BTreeMap::from(expected)))
        );
    }

    #[test]
    fn worker_state_carries_the_directory_stack() {
        let mut session = monitored_session();
        let sh = &mut session.shell;
        sh.dir_stack = Shared::new(vec![b"/a b".to_vec(), b"/c".to_vec()]);
        let prelude = WorkerState::capture(sh, true)
            .source(false, &mut Vec::new(), &mut Vec::new())
            .unwrap();
        sh.dir_stack = Shared::default();
        let line = prelude
            .split(|&b| b == b'\n')
            .find(|line| line.starts_with(b"dirs "))
            .unwrap();
        sh.evaluate(line, "zsh", &session.fds).unwrap();
        assert_eq!(*sh.dir_stack, [b"/a b".to_vec(), b"/c".to_vec()]);
    }

    #[test]
    fn subshell_sees_parent_jobs_until_its_first_local_job() {
        let mut session = monitored_session();
        let sh = &mut session.shell;
        let parent = Simulated::insert(&mut sh.jobs, 47, "outer", None);
        let mut sub = sh.subshell(false);
        let inherited = jobstates(&sub.jobs);
        assert_eq!(inherited[b"1".as_slice()], b"running:+:47=running");
        sub.local_job_table();
        let local = Simulated::insert(&mut sub.jobs, 125, "inner", None);
        let states = jobstates(&sub.jobs);
        assert_eq!(states.len(), 1);
        assert_eq!(states[b"2".as_slice()], b"running:+:125=running");
        assert_eq!(jobstates(&sh.jobs), inherited);
        local.emit(Done(7));
        parent.emit(Done(0));
        assert_eq!(sub.jobs.entries[&2].state(false).unwrap(), Done(7));
        assert_eq!(sh.jobs.entries[&1].state(false).unwrap(), Done(0));
    }

    #[test]
    fn jobstates_and_notices_follow_stops_continues_hangups_and_exits() {
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        let first = Simulated::insert(&mut sh.jobs, 71, "reader", None);
        let second = Simulated::insert(&mut sh.jobs, 94, "writer", None);
        let third = Simulated::insert(&mut sh.jobs, 105, "helper", None);
        sh.job_builtin("disown", &[b"-h".to_vec(), b"%3".to_vec()], fds)
            .unwrap();
        let states = jobstates(&sh.jobs);
        assert_eq!(states[b"2".as_slice()], b"running:-:94=running");
        assert_eq!(states[b"3".as_slice()], b"running:+:105=running");
        // A job that stops becomes current (update_job), the old one previous.
        first.emit(Stopped(20));
        let states = jobstates(&sh.jobs);
        assert_eq!(states[b"1".as_slice()], b"suspended:+:71=suspended");
        assert_eq!(states[b"2".as_slice()], b"running::94=running");
        assert_eq!(states[b"3".as_slice()], b"running:-:105=running");
        sh.job_builtin("jobs", &[b"-s".to_vec()], fds).unwrap();
        assert_eq!(transcript(fds, 1), "[1]  + suspended  reader\n");
        sh.notify_jobs(fds);
        assert_eq!(transcript(fds, 2), "");
        sh.options.remove_id(opt!("checkjobs"));
        #[cfg(unix)]
        sh.job_builtin("disown", &[b"-h".to_vec(), b"%1".to_vec()], fds)
            .unwrap();
        sh.hangup_jobs(fds);
        assert!(first.trace.lock().unwrap().is_empty());
        assert!(third.trace.lock().unwrap().is_empty());
        assert_eq!(*second.trace.lock().unwrap(), ["hup"]);
        assert_eq!(jobstates(&sh.jobs)[b"2".as_slice()], b"done::94=hangup");
        sh.notify_jobs(fds);
        first.emit(Running);
        sh.notify_jobs(fds);
        sh.notify_jobs(fds);
        third.emit(Done(0));
        first.emit(Done(129));
        sh.notify_jobs(fds);
        sh.notify_jobs(fds);
        assert_eq!(
            transcript(fds, 2),
            concat!(
                "zsh: warning: 1 jobs SIGHUPed\n",
                "[2]    hangup     writer\n",
                // No notice when a job is continued.
                "[1]  + exit 129   reader\n",
                "[3]  - done       helper\n",
            )
        );
        assert!(jobstates(&sh.jobs).is_empty());
        for status in [129, 129, 0, 127] {
            assert_eq!(
                sh.job_builtin("wait", &[b"-n".to_vec()], fds).unwrap(),
                status
            );
        }
    }

    struct FakeTerminal(Arc<Mutex<Vec<&'static str>>>);
    impl TerminalLease for FakeTerminal {
        fn save(&self, _: &mut Job) -> io::Result<()> {
            self.0.lock().unwrap().push("save");
            Ok(())
        }
        fn resume(&self, _: &Job) -> io::Result<()> {
            self.0.lock().unwrap().push("restore job");
            Ok(())
        }
        fn adopt(&mut self) {
            self.0.lock().unwrap().push("adopt");
        }
    }
    impl Drop for FakeTerminal {
        fn drop(&mut self) {
            self.0.lock().unwrap().push("restore shell");
        }
    }

    #[test]
    fn superjobs_hide_subjobs_and_wait_for_the_shell_status() {
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        let mut results = vec![];
        for (pid, status, tail) in [(71, 7, 31), (93, 0, 42)] {
            let sub = Simulated {
                pid,
                event: Arc::default(),
                trace: Arc::default(),
                on_resume: Some(Done(status)),
            };
            let shell = Simulated {
                pid: pid + 1,
                event: Arc::default(),
                ..sub.clone()
            };
            shell.emit(Done(tail));
            let file = crate::tests::tempfile().unwrap();
            let job = pipeline::Superjob::new(
                Box::new(sub),
                Box::new(shell),
                Box::new(file.try_clone().unwrap()),
                true,
            );
            let id = sh
                .jobs
                .insert_superjob(Path::new("."), "", Box::new(job), Stopped(20));
            sh.jobs.stopped(id);
            results.push((file, status, tail));
        }
        assert!(sh.jobs.resolve("%2").is_err());
        assert_eq!(sh.jobs.resolve("%-").unwrap(), 1);
        assert_eq!(sh.jobs.resolve("%+").unwrap(), 3);
        sh.job_builtin("jobs", &[], fds).unwrap();
        assert_eq!(
            transcript(fds, 1),
            "[1]  - suspended  \n[3]  + suspended  \n"
        );
        for ((mut file, _, tail), spec) in results.into_iter().zip(["%-", "%+"]) {
            let result = sh
                .job_builtin_with(
                    "fg",
                    &[spec.as_bytes().to_vec()],
                    fds,
                    |_| Ok(None::<FakeTerminal>),
                    |_| {},
                )
                .unwrap();
            assert_eq!(result, tail);
            file.rewind().unwrap();
            let mut bytes = vec![];
            file.read_to_end(&mut bytes).unwrap();
            // The continuation was released once, after the subjob ended.
            assert_eq!(bytes, [0]);
        }
        assert_eq!(sh.jobs.free_slot(), 1);
        assert_eq!(
            transcript(fds, 2),
            "[1]    continued  \n[3]  + continued  \n"
        );
    }

    #[test]
    fn foreground_returns_terminal_and_reports_a_repeated_stop_once() {
        for outcome in [Some(Stopped(20)), Some(Done(37)), Some(Signaled(1)), None] {
            let mut session = monitored_session();
            let (sh, fds) = (&mut session.shell, &session.fds);
            let child = Simulated::insert(&mut sh.jobs, 83, "filter", outcome);
            child.emit(Stopped(20));
            sh.notify_jobs(fds);
            let result = sh.job_builtin_with(
                "fg",
                &[],
                fds,
                |pid| {
                    assert_eq!(pid, child.pid);
                    child.trace.lock().unwrap().push("take");
                    Ok(Some(FakeTerminal(child.trace.clone())))
                },
                |_| child.trace.lock().unwrap().push("restore frozen modes"),
            );
            let mut trace = vec!["take", "restore job", "continue"];
            // fg shows the job it resumes (bin_fg printjob); the job that
            // then stops or is killed in the foreground gets its `zsh:` line,
            // after a line break for ^Z.
            let mut expected = "[1]  + suspended  filter\n[1]  + continued  filter\n".to_string();
            if let Some(state) = outcome {
                if state == Stopped(20) {
                    trace.push("save");
                    expected.push_str("\nzsh: suspended  filter\n");
                    assert_eq!(result.unwrap(), 148);
                } else {
                    // The job ended: its terminal modes stay (update_job),
                    // unless something killed it.
                    if state == Signaled(1) {
                        expected.push_str("zsh: hangup     filter\n");
                    } else {
                        trace.push("adopt");
                    }
                    assert_eq!(result.unwrap(), state.exit_status().unwrap());
                    assert_eq!(sh.jobs.count(), 0);
                }
            } else {
                assert!(result.is_err());
                assert_eq!(sh.jobs.count(), 1);
            }
            trace.push("restore shell");
            trace.push("restore frozen modes");
            assert_eq!(*child.trace.lock().unwrap(), trace);
            sh.notify_jobs(fds);
            sh.notify_jobs(fds);
            assert_eq!(transcript(fds, 2), expected);
            if sh.jobs.count() != 0 {
                child.emit(Done(0));
                sh.notify_jobs(fds);
            }
        }
    }

    struct Finished(u32, i32);
    struct Controlled {
        pid: u32,
        state: Mutex<JobState>,
        signals: Arc<Mutex<Vec<i32>>>,
    }
    impl JobBackend for Controlled {
        fn pid(&self) -> u32 {
            self.pid
        }
        fn event(&self, block: bool) -> io::Result<Option<JobState>> {
            Ok(Some(if block {
                JobState::Done(0)
            } else {
                *self.state.lock().unwrap()
            }))
        }
        fn signal(&self, sig: i32) -> io::Result<()> {
            self.signals.lock().unwrap().push(sig);
            let mut state = self.state.lock().unwrap();
            *state = match sig {
                18 => JobState::Running,
                19 => JobState::Stopped(sig),
                0 => *state,
                sig => JobState::Done(128 + sig),
            };
            Ok(())
        }
    }
    // `stop[n]` jobs are spawned and then stopped, as `kill -STOP` makes them.
    fn marked_table(stop: &[bool]) -> Table {
        let mut table = Table::default();
        for n in 0..stop.len() {
            let id = table.insert(
                Path::new("."),
                format!("job{n}"),
                Box::new(Controlled {
                    pid: 70 + n as u32,
                    state: Mutex::new(JobState::Running),
                    signals: Arc::default(),
                }),
                JobState::Running,
            );
            table.spawned(id);
        }
        for (n, &stopped) in stop.iter().enumerate() {
            if stopped {
                let id = n + 1;
                table.entries[&id].signal(19).unwrap();
                table.entries.get_mut(&id).unwrap().seen = JobState::Stopped(19);
                table.stopped(id);
            }
        }
        table
    }
    fn marks(table: &Table) -> String {
        table.entries.keys().map(|&id| table.mark(id)).collect()
    }
    // zsh 5.9.999 (Src/jobs.c bin_fg, setprevjob, deletejob).
    #[test]
    fn fg_and_bg_reorder_current_and_previous_as_zsh_does() {
        // One stopped job: `fg %+` keeps it current.
        let mut table = marked_table(&[true]);
        table.resumed(1, false);
        assert_eq!(marks(&table), "+");
        // Two stopped: `fg %+` makes job 1 current, no previous is left.
        let mut table = marked_table(&[true, true]);
        assert_eq!(marks(&table), "-+");
        table.resumed(2, false);
        assert_eq!(marks(&table), "+ ");
        // It ends in the foreground: job 1 stays current.
        table.remove(2);
        assert_eq!(marks(&table), "+");
        // One running, two stopped: `fg %-` moves `-` to job 1 (W02).
        let mut table = marked_table(&[false, true, true]);
        assert_eq!(marks(&table), " -+");
        table.resumed(2, false);
        assert_eq!(marks(&table), "- +");
        table.remove(2);
        assert_eq!(marks(&table), "-+");
        // `bg %-` with three stopped: the continued job no longer counts as
        // stopped, so the other stopped job takes `-`.
        let mut table = marked_table(&[true, true, true]);
        assert_eq!(marks(&table), " -+");
        table.resumed(2, true);
        assert_eq!(marks(&table), "- +");
        // `bg %+` keeps the marks.
        table.resumed(3, true);
        assert_eq!(marks(&table), "- +");
        // Deleting %+ makes %- current and picks a new %-.
        table.remove(3);
        assert_eq!(marks(&table), "+-");
    }
    #[test]
    fn notified_jobs_release_text_and_keep_only_recent_wait_statuses() {
        let log = Arc::new(crate::tests::tempfile().unwrap());
        let fds = Descriptors::from([(2, Some(log.clone()))]);
        let mut session =
            Interactive::with_io(env::current_dir().unwrap(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        sh.options.insert_id(opt!("monitor"));
        sh.options.insert_id(opt!("interactive"));
        for n in 0..=SAVED_STATUSES {
            sh.jobs.insert(
                Path::new("work"),
                "finished".into(),
                Box::new(Finished(1000 + n as u32, 7)),
                JobState::Running,
            );
            sh.notify_jobs(&fds);
        }
        let length = log.metadata().unwrap().len();
        assert!(length > 0);
        sh.notify_jobs(&fds);
        assert_eq!(log.metadata().unwrap().len(), length);
        assert_eq!(sh.jobs.count(), 0);
        assert_eq!(sh.jobs.recent.len(), SAVED_STATUSES);
        assert!(sh.jobs.recent_job("1000").is_none());
        assert!(sh.jobs.recent_job("%0").is_none());
        assert_eq!(
            sh.job_builtin("wait", &[b"1001".to_vec()], &fds).unwrap(),
            7
        );
        assert_eq!(sh.job_builtin("wait", &[b"%1".to_vec()], &fds).unwrap(), 7);
        assert!(sh.jobs.recent_job("1001").is_none());
        assert!(sh.jobs.recent_job("%1").is_none());
    }
    #[test]
    fn exit_warns_once_then_honors_status_and_no_hup() {
        let mut session = monitored_session();
        let job = Simulated::insert(&mut session.shell.jobs, 71, "reader", None);
        session.shell.options.remove_id(opt!("hup"));
        assert!(matches!(
            session.submit(b"exit 7\n", false).unwrap(),
            InputResult::Complete
        ));
        assert!(matches!(
            session.submit(b"exit 7\n", false).unwrap(),
            InputResult::Exit
        ));
        assert_eq!(transcript(&session.fds, 2), "zsh: you have running jobs.\n");
        assert_eq!(session.close().unwrap(), 7);
        assert!(job.trace.lock().unwrap().is_empty());
    }

    #[test]
    fn eof_checks_stopped_jobs_even_without_check_running_jobs() {
        let mut session = monitored_session();
        let job = Simulated::insert(&mut session.shell.jobs, 71, "reader", None);
        session.shell.options.remove_id(opt!("checkrunningjobs"));
        assert!(session.confirm_eof().unwrap());
        job.emit(Stopped(20));
        session.shell.options.remove_id(opt!("checkjobs"));
        assert!(session.confirm_eof().unwrap());
        session.shell.options.insert_id(opt!("checkjobs"));
        assert!(!session.confirm_eof().unwrap());
        assert!(session.confirm_eof().unwrap());
        assert_eq!(
            transcript(&session.fds, 2),
            "zsh: you have suspended jobs.\n"
        );
        job.emit(Done(0));
        session.close().unwrap();
        assert!(job.trace.lock().unwrap().is_empty());
    }

    #[test]
    fn exit_hangup_signals_only_running_owned_jobs() {
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        let signals = Arc::new(Mutex::new(Vec::new()));
        for (pid, state) in [
            (30, Stopped(19)),
            (31, Running),
            (32, Stopped(19)),
            (33, Done(0)),
        ] {
            sh.jobs.insert(
                Path::new("."),
                pid.to_string(),
                Box::new(Controlled {
                    pid,
                    state: Mutex::new(state),
                    signals: signals.clone(),
                }),
                state,
            );
        }
        sh.job_builtin("disown", &[b"%3".to_vec()], fds).unwrap();
        sh.hangup_jobs(fds);
        // zsh's killrunjobs skips stopped jobs: no HUP, no CONT, no count.
        assert_eq!(*signals.lock().unwrap(), [1]);
        assert_eq!(transcript(fds, 2), "zsh: warning: 1 jobs SIGHUPed\n");
    }

    #[test]
    fn job_builtins_filter_resume_wait_and_disown() {
        use crate::tests::tempfile;
        let fds = (0..3)
            .map(|n| (n, Some(Arc::new(tempfile().unwrap()))))
            .collect();
        let mut session = Interactive::with_io(env::current_dir().unwrap(), fds, false).unwrap();
        let shell = &mut session.shell;
        shell.options.insert_id(opt!("monitor"));
        let fds = &session.fds;
        let signals = Arc::new(Mutex::new(Vec::new()));
        for (pid, state, name) in [
            (30, JobState::Stopped(19), "first"),
            (31, JobState::Running, "second"),
        ] {
            let id = shell.jobs.insert(
                Path::new("launch"),
                name.into(),
                Box::new(Controlled {
                    pid,
                    state: Mutex::new(state),
                    signals: signals.clone(),
                }),
                state,
            );
            shell.jobs.spawned(id);
        }
        assert!(shell.warn_jobs(fds).unwrap());
        assert!(!shell.warn_jobs(fds).unwrap());
        shell.job_warning_delay = 0;
        assert_eq!(
            shell.job_builtin("jobs", &[b"-sd".to_vec()], fds).unwrap(),
            0
        );
        assert!(!shell.warn_jobs(fds).unwrap());
        let mut output = String::new();
        let mut file = platform::file(fds, 1).unwrap();
        file.rewind().unwrap();
        file.read_to_string(&mut output).unwrap();
        assert!(output.ends_with("(pwd : launch)\n"), "{output}");
        assert!(
            output.contains("suspended") && output.contains("first") && !output.contains("second")
        );
        // A stopped current job keeps %+; the running one became %- (spawnjob).
        assert!(shell.job_builtin("bg", &[b"%-".to_vec()], fds).is_err());
        shell.job_builtin("bg", &[b"%+".to_vec()], fds).unwrap();
        shell
            .job_builtin("disown", &[b"-h".to_vec(), b"%second".to_vec()], fds)
            .unwrap();
        shell.hangup_jobs(fds);
        assert_eq!(
            shell.job_builtin("wait", &[b"-n".to_vec()], fds).unwrap(),
            129
        );
        shell
            .job_builtin("disown", &[b"-ar".to_vec()], fds)
            .unwrap();
        assert!(shell.jobs.entries.is_empty());
        assert_eq!(*signals.lock().unwrap(), [18, 1]);
        assert_eq!(
            shell.job_builtin("wait", &[b"-n".to_vec()], fds).unwrap(),
            127
        );
    }
    impl JobBackend for Finished {
        fn pid(&self) -> u32 {
            self.0
        }
        fn event(&self, _: bool) -> io::Result<Option<JobState>> {
            Ok(Some(JobState::Done(self.1)))
        }
        fn signal(&self, _: i32) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn signal_notifications_distinguish_signals_from_exit_codes() {
        assert_eq!(JobState::Signaled(15).exit_status(), Some(143));
        assert_eq!(state_name(JobState::Signaled(15)), "terminated");
        assert_eq!(state_name(JobState::Done(143)), "exit 143");
    }

    fn stage(pid: u32, text: &str, state: JobState) -> platform::JobStage {
        platform::JobStage {
            pid,
            text: text.into(),
            state,
        }
    }

    // Src/jobs.c printjob layouts, each line checked against zsh 5.9.
    #[test]
    fn printjob_layouts_follow_zsh() {
        let pipe = || vec![stage(11, "sleep 3", Running), stage(12, "cat", Running)];
        let view = |f: fn(&mut View)| {
            let mut v = View {
                columns: 80,
                ..View::default()
            };
            f(&mut v);
            v
        };
        let cases: Vec<(View, Vec<platform::JobStage>, &str)> = vec![
            (view(|_| {}), pipe(), "[1]  + running    sleep 3 | cat"),
            (
                view(|v| v.long = true),
                pipe(),
                "[1]  + 11 running    sleep 3 | \n       12 running    cat",
            ),
            (
                view(|v| v.group = true),
                pipe(),
                "[1]  + 11 running    sleep 3 | cat",
            ),
            (
                view(|v| v.this = true),
                pipe(),
                "zsh: running    sleep 3 | cat",
            ),
            (view(|v| v.plain = true), pipe(), "sleep 3 | cat"),
            (
                view(|v| v.continued = true),
                vec![
                    stage(11, "sleep 3", Stopped(20)),
                    stage(12, "cat", Stopped(20)),
                ],
                "[1]  + continued  sleep 3 | cat",
            ),
            (
                view(|_| {}),
                vec![
                    stage(11, "sleep 3", Signaled(10)),
                    stage(12, "cat", Done(0)),
                ],
                "[1]  + user-defined signal 1  sleep 3 | \n       done                   cat",
            ),
            (
                view(|_| {}),
                vec![stage(11, "x", Done(1))],
                "[1]  + exit 1     x",
            ),
            (
                view(|v| v.columns = 20),
                vec![stage(11, "aaaa", Running), stage(12, "bbbbbbb", Running)],
                "[1]  + running    aaaa | \n       running    bbbbbbb",
            ),
        ];
        for (view, stages, expected) in cases {
            assert_eq!(format_job(1, '+', 11, stages, &view), expected);
        }
        for (sig, message) in [
            (1, "hangup"),
            (10, "user-defined signal 1"),
            (16, "SIGSTKFLT"),
            (19, "suspended (signal)"),
            (20, "suspended"),
            (21, "suspended (tty input)"),
            (22, "suspended (tty output)"),
            (29, "i/o ready"),
            (200, "unknown signal"),
        ] {
            assert_eq!(signal_message(sig), message);
        }
        assert_eq!(state_name(Done(3)), "exit 3");
    }

    #[test]
    fn job_lines_name_every_process_and_kill_continues_a_stopped_job() {
        struct Piped(Controlled);
        impl JobBackend for Piped {
            fn pid(&self) -> u32 {
                self.0.pid()
            }
            fn event(&self, block: bool) -> io::Result<Option<JobState>> {
                self.0.event(block)
            }
            fn signal(&self, sig: i32) -> io::Result<()> {
                self.0.signal(sig)
            }
            fn stages(&self) -> Vec<platform::JobStage> {
                let state = *self.0.state.lock().unwrap();
                vec![stage(40, "sleep 9", state), stage(41, "cat", state)]
            }
        }
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        let signals = Arc::new(Mutex::new(Vec::new()));
        let id = sh.jobs.insert(
            Path::new("."),
            "sleep 9 | cat".into(),
            Box::new(Piped(Controlled {
                pid: 40,
                state: Mutex::new(Stopped(19)),
                signals: signals.clone(),
            })),
            Stopped(19),
        );
        sh.jobs.spawned(id);
        assert_eq!(sh.jobs.spawn_line(id), "[1] 40 41");
        // A stopping signal leaves the job stopped; another one is followed
        // by SIGCONT so it takes effect.
        sh.job_builtin("kill", &[b"-STOP".to_vec(), b"%1".to_vec()], fds)
            .unwrap();
        assert_eq!(*signals.lock().unwrap(), [19]);
        sh.job_builtin("kill", &[b"%1".to_vec()], fds).unwrap();
        assert_eq!(*signals.lock().unwrap(), [19, 15, 18]);
    }

    #[test]
    fn fg_and_bg_show_the_job_and_reorder_current_and_previous() {
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        let signals = Arc::new(Mutex::new(Vec::new()));
        for (pid, state) in [(50, Running), (51, Running)] {
            let id = sh.jobs.insert(
                Path::new("."),
                format!("job{pid}"),
                Box::new(Controlled {
                    pid,
                    state: Mutex::new(state),
                    signals: signals.clone(),
                }),
                state,
            );
            sh.jobs.spawned(id);
        }
        sh.job_builtin("kill", &[b"-STOP".to_vec(), b"%1".to_vec()], fds)
            .unwrap();
        sh.notify_jobs(fds);
        assert_eq!((sh.jobs.mark(1), sh.jobs.mark(2)), ('+', '-'));
        sh.job_builtin("bg", &[], fds).unwrap();
        assert_eq!((sh.jobs.mark(1), sh.jobs.mark(2)), ('+', '-'));
        // bg sets $! (bin_fg); `jobs` ignores LONG_LIST_JOBS; -p shows the
        // group leader.
        assert_eq!(sh.last_pid, 50);
        sh.options.insert_id(opt!("longlistjobs"));
        sh.job_builtin("jobs", &[b"%2".to_vec()], fds).unwrap();
        sh.options.remove_id(opt!("longlistjobs"));
        sh.job_builtin("jobs", &[b"-p".to_vec(), b"%2".to_vec()], fds)
            .unwrap();
        assert_eq!(
            transcript(fds, 2),
            "[1]  + suspended (signal)  job50\n[1]  + continued  job50\n"
        );
        assert_eq!(
            transcript(fds, 1),
            "[2]  - running    job51\n[2]  - 51 running    job51\n"
        );
        assert!(sh.job_builtin("bg", &[b"%2".to_vec()], fds).is_err());
    }

    #[test]
    fn foreground_notice_breaks_the_line_only_for_its_own_stop_or_interrupt() {
        for (depth, state, expected) in [
            (0, Stopped(20), "\nzsh: suspended  cmd\n"),
            (1, Stopped(20), "zsh: suspended  cmd\n"),
            (0, Stopped(19), "zsh: suspended (signal)  cmd\n"),
            (0, Signaled(2), "\n"),
            (1, Signaled(2), ""),
            (0, Signaled(13), ""),
            (0, Signaled(15), "zsh: terminated  cmd\n"),
            (0, Done(1), ""),
        ] {
            let mut session = monitored_session();
            let (sh, fds) = (&mut session.shell, &session.fds);
            sh.current_shell_depth = depth;
            sh.foreground_notice(fds, None, 7, vec![stage(7, "cmd", state)], state)
                .unwrap();
            assert_eq!(transcript(fds, 2), expected, "{depth} {state:?}");
        }
        let mut session = monitored_session();
        let (sh, fds) = (&mut session.shell, &session.fds);
        sh.options.remove_id(opt!("interactive"));
        sh.foreground_notice(
            fds,
            None,
            7,
            vec![stage(7, "cmd", Signaled(15))],
            Signaled(15),
        )
        .unwrap();
        assert_eq!(transcript(fds, 2), "");
    }

    // A new foreground job: the terminal comes back with the shell's modes
    // after a stop, and with the job's modes after it ended.
    #[test]
    fn foreground_job_keeps_its_modes_only_when_it_ended() {
        for (first, outcome, trace) in [
            (Done(0), Done(0), vec!["take", "adopt", "restore shell"]),
            // What a killed program left is no use to the next one.
            (Signaled(15), Signaled(15), vec!["take", "restore shell"]),
            // A stop of its own, even before the handoff, is reported as is.
            (
                Stopped(20),
                Stopped(20),
                vec!["take", "save", "restore shell"],
            ),
            // A stop for tty input before the handoff is continued once.
            (
                Stopped(21),
                Done(0),
                vec!["take", "continue", "adopt", "restore shell"],
            ),
        ] {
            let mut session = monitored_session();
            let (sh, fds) = (&mut session.shell, &session.fds);
            let child = Simulated {
                pid: 90,
                event: Arc::default(),
                trace: Arc::default(),
                on_resume: Some(outcome),
            };
            child.emit(first);
            let lease = child.trace.clone();
            let code = sh
                .foreground_with(
                    child.clone(),
                    "cmd",
                    Some(fds),
                    |_| {
                        lease.lock().unwrap().push("take");
                        Ok(Some(FakeTerminal(lease.clone())))
                    },
                    |_, state| state,
                )
                .unwrap();
            assert_eq!(code, outcome);
            assert_eq!(*child.trace.lock().unwrap(), trace, "{outcome:?}");
            if outcome == Stopped(20) {
                child.emit(Done(0));
                sh.notify_jobs(fds);
            }
        }
    }

    // NOTIFY: a job that ends while the shell waits for a line is reported
    // before the line arrives, on every platform.
    #[test]
    fn cooked_input_wait_reports_a_finished_job() {
        let (reader, _writer) = platform::pipe().unwrap();
        let fds = Descriptors::from([
            (0, Some(Arc::new(reader))),
            (2, Some(Arc::new(crate::tests::tempfile().unwrap()))),
        ]);
        let mut session = Interactive::with_io(env::current_dir().unwrap(), fds, false).unwrap();
        for opt in ["interactive", "monitor", "notify"] {
            session.shell.options.insert(opt);
        }
        let id = session.shell.jobs.insert(
            Path::new("."),
            "job".into(),
            Box::new(Controlled {
                pid: 60,
                state: Mutex::new(Running),
                signals: Arc::default(),
            }),
            Running,
        );
        session.shell.jobs.spawned(id);
        *session.shell.jobs.entries[&id].process.lock().unwrap() = Process {
            #[cfg(unix)]
            parents: false,
            child: None,
            finished_stages: vec![],
            state: Done(0),
        };
        session.wait_for_cooked_input().unwrap();
        assert_eq!(transcript(&session.fds, 2), "[1]  + done       job\n");
        assert_eq!(session.shell.jobs.count(), 0);
    }

    #[test]
    fn jobspecs_track_recency_when_numbers_are_reused() {
        let mut table = Table::default();
        for (id, name) in ["sleep 2", "sleep 1", "cat"].into_iter().enumerate() {
            let id = table.insert(
                Path::new("."),
                name.into(),
                Box::new(Finished(id as u32 + 80, 7)),
                JobState::Running,
            );
            table.spawned(id);
        }
        // getjob's messages; findjobnam takes the newest match.
        for (spec, message) in [
            ("%9", "%9: no such job"),
            ("%zz", "job not found: zz"),
            ("%?zz", "job not found: ?zz"),
        ] {
            assert_eq!(table.resolve(spec).unwrap_err().message, message);
        }
        for (spec, id) in [
            ("%sleep", 2),
            ("%", 3),
            ("%%", 3),
            ("%+", 3),
            ("%-", 2),
            ("%cat", 3),
            ("%?p 1", 2),
            ("%1", 1),
            ("82", 3),
        ] {
            assert_eq!(table.resolve(spec).unwrap(), id);
        }
        table.remove(2);
        // deletejob: the removed %- is replaced by the newest other job.
        assert_eq!(table.resolve("%-").unwrap(), 1);
        let id = table.insert(
            Path::new("."),
            "new".into(),
            Box::new(Finished(99, 19)),
            JobState::Running,
        );
        table.spawned(id);
        assert_eq!(table.resolve("%%").unwrap(), 2);
        assert_eq!(table.resolve("%-").unwrap(), 3);
        let job = &table.entries[&2];
        assert_eq!(job.state(false).unwrap(), JobState::Done(19));
        assert_eq!(job.state(true).unwrap(), JobState::Done(19));
    }
}

#[cfg(test)]
#[test]
fn asynchronous_substitution_ignores_terminal_signals_and_only_detaches_a_tty() {
    let dir = tempfile::tempdir().unwrap();
    let mut fds = Descriptors::new();
    let original = Arc::new(crate::tests::tempfile().unwrap());
    fds.insert(0, Some(original.clone()));
    for (monitor, tty) in [(true, true), (false, false)] {
        substitution_stdin(&mut fds, monitor, tty).unwrap();
        assert!(Arc::ptr_eq(fds[&0].as_ref().unwrap(), &original));
    }
    substitution_stdin(&mut fds, false, true).unwrap();
    assert!(!Arc::ptr_eq(fds[&0].as_ref().unwrap(), &original));
    assert_eq!(platform::file(&fds, 0).unwrap().read(&mut [0]).unwrap(), 0);
    let mut session = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    session
        .shell
        .evaluate(
            b"TRAPINT() { :; }; TRAPQUIT() { :; }",
            "test",
            &Descriptors::new(),
        )
        .unwrap();
    let mut child = session.shell.subshell(false);
    child.ignore_substitution_signals().unwrap();
    for sig in ["INT", "QUIT"] {
        assert_eq!(
            child.traps.get(sig).map(Vec::as_slice),
            Some(b"".as_slice())
        );
    }
    #[cfg(unix)]
    {
        let env = child.child_environment();
        assert!(env.ignore_interrupt && env.ignore_quit);
    }
    for sig in [b"TRAPINT".as_slice(), b"TRAPQUIT"] {
        assert!(!child.functions.contains_key(sig));
        assert!(session.shell.functions.contains_key(sig));
    }
}

#[cfg(test)]
mod substitution_routes {
    use super::*;
    const SCRIPT: &[u8] = b"true <&0 || exit 17; trap >&9; print -r -- ${+functions[TRAPINT]}:${+functions[TRAPQUIT]} >&9";
    const EXPECTED: &str = "trap -- '' INT\ntrap -- '' QUIT\n0:0\n";

    fn parent() -> Interactive {
        let mut session =
            Interactive::with_io(env::current_dir().unwrap(), Descriptors::new(), false).unwrap();
        let sh = &mut session.shell;
        sh.host = None;
        sh.options.remove_id(opt!("monitor"));
        sh.worker = Some("unused".into());
        sh.environment.substitution_tty = Some(true);
        sh.evaluate(
            b"TRAPINT() { :; }; TRAPQUIT() { :; }",
            "test",
            &Descriptors::new(),
        )
        .unwrap();
        session
    }

    fn check_output(mut file: &std::fs::File) {
        file.rewind().unwrap();
        let mut output = String::new();
        file.read_to_string(&mut output).unwrap();
        assert_eq!(output, EXPECTED);
    }

    fn check_spawned_route(editor: bool) {
        let mut shell = parent();
        let sh = &mut shell.shell;
        sh.owns_process = false; // Select the spawn route on Unix too.
        let capture = Arc::new(crate::tests::tempfile().unwrap());
        let fds = Descriptors::from([(9, Some(capture.clone()))]);
        #[cfg(unix)]
        let sibling = {
            use std::os::fd::AsRawFd;
            let file =
                platform::substitution_fd(&capture, &Descriptors::from([(32, None)])).unwrap();
            let fd = file.as_raw_fd();
            sh.substitution_pipes.push(Arc::new(file));
            fd
        };
        sh.environment.worker_probe = Some(Arc::new(move |args, _, fds, env, launch| {
            #[cfg(unix)]
            {
                assert!(fds.get(&sibling).is_some_and(Option::is_some));
                assert!(env.ignore_interrupt && env.ignore_quit);
                assert!(matches!(launch, platform::Launch::Inherited));
            }
            #[cfg(windows)]
            {
                let _ = env;
                assert!(matches!(launch, platform::Launch::Group));
            }
            assert_eq!(platform::file(fds, 0).unwrap().read(&mut [0]).unwrap(), 0);
            let fd = args[1].to_str().unwrap().parse().unwrap();
            assert_eq!(execute_worker_with(fd, fds.clone(), false).unwrap(), 0);
            Err(io::Error::other("simulated worker launch"))
        }));
        if editor {
            #[cfg(windows)]
            {
                // Closing the writer at the simulated process boundary also
                // synchronizes the capture with the launcher's completion.
                let mut reader = sh.editor_substitution(SCRIPT, &fds).unwrap();
                reader.read_to_end(&mut Vec::new()).unwrap();
            }
        } else {
            let script = SCRIPT;
            #[cfg(unix)]
            let script = &[format!("true <&{sibling} || exit 18; ").as_bytes(), script].concat();
            let error = sh.substitution_reader(script, &fds).unwrap_err();
            assert!(error.message.contains("simulated worker launch"));
        }
        check_output(&capture);
        assert!(sh.functions.contains_key(b"TRAPINT".as_slice()));
    }

    #[test]
    fn spawned_substitution_carries_the_launch_dispositions_and_worker_mode() {
        check_spawned_route(false);
    }

    #[test]
    fn substitution_worker_captures_one_extra_context_without_changing_parent() {
        let mut session = parent();
        let sh = &mut session.shell;
        sh.owns_process = false;
        let outer = sh.eval_context.clone();
        sh.environment.worker_probe = Some(Arc::new(|args, _, fds, _, _| {
            let state = args[1].to_str().unwrap().parse().unwrap();
            assert_eq!(execute_worker_with(state, fds.clone(), false).unwrap(), 0);
            Err(io::Error::other("simulated worker launch"))
        }));
        for op in ["<"].into_iter().chain(cfg!(unix).then_some(">")) {
            let log = Arc::new(crate::tests::tempfile().unwrap());
            let fds = Descriptors::from([(9, Some(log.clone()))]);
            let code = "print -rl -- $zsh_eval_context >&9";
            let error = if op == "<" {
                sh.substitution_reader(code.as_bytes(), &fds).unwrap_err()
            } else {
                sh.fields(
                    &format!(">({code})"),
                    &fds,
                    crate::expansion::Mode::Argument,
                )
                .err()
                .unwrap()
            };
            assert!(error.message.contains("simulated worker launch"));
            assert_eq!(sh.eval_context, outer);
            log.as_ref().rewind().unwrap();
            let mut output = String::new();
            log.as_ref().read_to_string(&mut output).unwrap();
            let frames = output.lines().collect::<Vec<_>>();
            assert_eq!(frames.len(), outer.len() + 1);
            assert_eq!(frames[..outer.len()], outer);
        }
    }

    #[test]
    fn substitution_worker_closes_an_unrequested_inherited_descriptor() {
        let mut session = parent();
        let sh = &mut session.shell;
        sh.environment.worker_probe = Some(Arc::new(|args, _, fds, _, _| {
            let state = args[1].to_str().unwrap().parse().unwrap();
            let mut inherited = fds.clone();
            let file = inherited[&9].clone();
            inherited.insert(31, file);
            assert_eq!(execute_worker_with(state, inherited, false).unwrap(), 0);
            Err(io::Error::other("simulated worker launch"))
        }));
        let log = Arc::new(crate::tests::tempfile().unwrap());
        let fds = Descriptors::from([(9, Some(log.clone()))]);
        let error = sh
            .substitution_reader(b"print leaked >&31; print kept >&9", &fds)
            .unwrap_err();
        assert!(error.message.contains("simulated worker launch"));
        log.as_ref().rewind().unwrap();
        let mut output = String::new();
        log.as_ref().read_to_string(&mut output).unwrap();
        assert_eq!(output, "kept\n");
    }

    #[test]
    fn substitution_trap_listing_matches_zsh_entersubsh() {
        // zsh -f: trap '' HUP INT QUIT TERM ZERR; trap ':' USR1; cat <(trap)
        // MONITOR controls the new terminal ignores independently of POSIXTRAPS.
        const POSIX: &str =
            "trap -- '' HUP\ntrap -- '' INT\ntrap -- '' QUIT\ntrap -- '' TERM\ntrap -- '' ZERR\n";
        for (monitor, posix, expected) in [
            (false, true, POSIX),
            (true, true, POSIX),
            (
                false,
                false,
                "trap -- '' INT\ntrap -- '' QUIT\ntrap -- '' ZERR\n",
            ),
            (true, false, "trap -- '' ZERR\n"),
        ] {
            for fork in [false].into_iter().chain(cfg!(unix).then_some(true)) {
                let mut session = parent();
                let sh = &mut session.shell;
                sh.owns_process = fork;
                #[cfg(unix)]
                platform::SIMULATE_FORK.set(fork);
                sh.evaluate(
                    b"trap '' HUP INT QUIT TERM ZERR; trap ':' USR1",
                    "test",
                    &Descriptors::new(),
                )
                .unwrap();
                if posix {
                    sh.options.insert_id(opt!("posixtraps"));
                }
                if monitor {
                    sh.options.insert_id(opt!("monitor"));
                }
                sh.environment.worker_probe = Some(Arc::new(|args, _, fds, _, _| {
                    let fd = args[1].to_str().unwrap().parse().unwrap();
                    assert_eq!(execute_worker_with(fd, fds.clone(), false).unwrap(), 0);
                    Err(io::Error::other("simulated worker launch"))
                }));
                let log = Arc::new(crate::tests::tempfile().unwrap());
                let fds = Descriptors::from([(9, Some(log.clone()))]);
                let error = sh.substitution_reader(b"trap >&9", &fds).unwrap_err();
                assert!(error.message.contains("simulated"), "{}", error.message);
                let mut out = String::new();
                log.as_ref().rewind().unwrap();
                log.as_ref().read_to_string(&mut out).unwrap();
                assert_eq!(out, expected, "monitor={monitor} posix={posix} fork={fork}");
                assert!(sh.traps.contains_key("TERM"));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn cold_editor_launch_carries_the_async_worker_mode_and_null_input() {
        check_spawned_route(true);
    }

    #[cfg(windows)]
    #[test]
    fn standby_substitution_carries_the_async_worker_mode_through_restore() {
        let mut shell = parent();
        let sh = &mut shell.shell;
        sh.owns_process = true;
        let capture = Arc::new(crate::tests::tempfile().unwrap());
        let output = capture.clone();
        let job = standby::Baseline::capture(sh)
            .job(sh, SCRIPT)
            .unwrap()
            .unwrap();
        let (done, completed) = std::sync::mpsc::channel();
        sh.environment.worker_probe = Some(Arc::new(move |args, _, fds, _, launch| {
            assert!(matches!(launch, platform::Launch::Group));
            let mut fds = fds.clone();
            let mut control = crate::tests::tempfile().unwrap();
            write_field_to_file(&mut control, &job);
            fds.insert(10, Some(Arc::new(control)));
            fds.insert(9, Some(output.clone()));
            assert_eq!(platform::file(&fds, 0).unwrap().read(&mut [0]).unwrap(), 0);
            let fd = args[1].to_str().unwrap().parse().unwrap();
            let done = done.clone();
            thread::spawn(move || done.send(execute_worker_with(fd, fds, false)).unwrap());
            Ok(platform::Child::test_process())
        }));
        let (_standby, launch) = sh.plan_standby(&Descriptors::new()).unwrap();
        launch().unwrap();
        assert_eq!(
            completed
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            0
        );
        check_output(&capture);
    }

    #[cfg(windows)]
    fn write_field_to_file(file: &mut std::fs::File, job: &[u8]) {
        file.write_all(&(job.len() as u32).to_le_bytes()).unwrap();
        file.write_all(job).unwrap();
        file.rewind().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn output_substitution_enters_the_child_with_stdin_open() {
        let mut session = parent();
        let sh = &mut session.shell;
        sh.owns_process = true;
        sh.environment.substitution_tty = Some(false);
        let fds = Descriptors::from([(0, None)]);
        platform::SIMULATE_FORK.set(true);
        let error = sh.expand_words(&[">(true <&0)"], &fds).unwrap_err();
        assert!(error.message.contains("simulated substitution fork"));
    }

    #[cfg(unix)]
    #[test]
    fn output_substitution_waits_only_for_the_current_command() {
        struct Consumer(u32, Arc<Mutex<Vec<u32>>>);
        impl JobBackend for Consumer {
            fn pid(&self) -> u32 {
                self.0
            }
            fn signal(&self, _: i32) -> io::Result<()> {
                unreachable!()
            }
            fn event(&self, block: bool) -> io::Result<Option<JobState>> {
                assert!(block);
                self.1.lock().unwrap().push(self.0);
                Ok(Some(JobState::Done(7)))
            }
        }
        let mut table = Table::default();
        let waited = Arc::new(Mutex::new(Vec::new()));
        for pid in 1..=2 {
            table.insert(
                Path::new("."),
                String::new(),
                Box::new(Consumer(pid, waited.clone())),
                JobState::Running,
            );
        }
        table.finish_outputs(1);
        assert_eq!(table.count(), 1);
        assert_eq!(*waited.lock().unwrap(), [2]);
        table.finish_outputs(0);
        assert_eq!(table.count(), 0);
        assert_eq!(*waited.lock().unwrap(), [2, 1]);
    }

    #[cfg(unix)]
    #[test]
    fn forked_substitution_removes_inherited_trap_functions() {
        let mut shell = parent();
        let sh = &mut shell.shell;
        sh.owns_process = true;
        let output = Arc::new(crate::tests::tempfile().unwrap());
        let fds = Descriptors::from([(9, Some(output.clone()))]);
        platform::SIMULATE_FORK.set(true);
        let error = sh.substitution_reader(SCRIPT, &fds).unwrap_err();
        assert!(error.message.contains("simulated substitution fork"));
        check_output(&output);
    }
}

#[cfg(test)]
#[path = "tests/columns_lines.rs"]
mod columns_lines;

#[cfg(test)]
#[path = "tests/a05_execution.rs"]
mod a05_execution;
