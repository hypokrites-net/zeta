//! What the shell opens, closes and hands on, seen from outside: its standard
//! input is a file that none of the scripts may read or change by accident.
mod common;
use std::{
    fs::{self, File},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use tempfile::{TempDir, tempdir};

const SHELL: &str = env!("CARGO_BIN_EXE_zeta");
const DATA: &str = "precious one\nprecious two\n";

struct Place(TempDir);

impl Place {
    fn new() -> Self {
        let place = Self(tempdir().unwrap());
        fs::write(place.path().join("data"), DATA).unwrap();
        place
    }
    fn path(&self) -> &Path {
        self.0.path()
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path().join(name)).unwrap()
    }
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        common::isolate(&mut command, self.path());
        command
            .env("ZETA_NO_CACHE", "1")
            .current_dir(self.path())
            .stdin(File::open(self.path().join("data")).unwrap());
        command
    }
    /// What `script` writes to standard output. The data must stay as it is.
    fn run(&self, script: &str) -> String {
        let output = self.command(SHELL).args(["-fc", script]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{script}");
        assert_eq!(self.read("data"), DATA, "{script}");
        String::from_utf8(output.stdout).unwrap()
    }
    /// The same for a shell that /bin/sh starts as `$0`.
    #[cfg(target_os = "linux")]
    fn run_from_sh(&self, script: &str) -> (String, String) {
        let output = self
            .command("/bin/sh")
            .args(["-c", script, SHELL])
            .output()
            .unwrap();
        (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }
}

#[test]
fn a_redirection_to_a_descriptor_name_means_the_shells_own() {
    let place = Place::new();
    place.run("{ print hello >/dev/fd/3 } 3>log; :");
    assert_eq!(place.read("log"), "hello\n");
    place.run("{ print more >>/dev/fd/3 } 3>>log; :");
    assert_eq!(place.read("log"), "hello\nmore\n");
    let out = place.run("print one; { print two >/dev/stdout } >log; print three");
    assert_eq!(
        (out.as_str(), &*place.read("log")),
        ("one\nthree\n", "two\n")
    );
    place.run("{ print oops >/dev/stderr } 2>log; :");
    assert_eq!(place.read("log"), "oops\n");
    let out = place.run("f() { print hi >/dev/stdout }; x=$(f); print -r -- \"[$x]\"");
    assert_eq!(out, "[hi]\n");
    // NO_CLOBBER protects the file behind the name as well.
    let out = place.run(
        "setopt noclobber; { print a >/dev/fd/3 } 3>|log 2>/dev/null; print $?
         { print b >/dev/stdout } | { read -r x; print -r -- $x }",
    );
    assert_eq!((out.as_str(), &*place.read("log")), ("1\nb\n", ""));
    let out =
        place.run("{ print a >/dev/fd/9 } 2>log; print $?; { read x </dev/fd/3 } 2>>log; print $?");
    assert_eq!(out, "1\n1\n");
    let missing = "zsh:1: No such file or directory: /dev/fd/";
    assert_eq!(place.read("log"), format!("{missing}9\n{missing}3\n"));
}

#[test]
fn reading_and_sourcing_a_descriptor_name_takes_the_shells_own() {
    let place = Place::new();
    for (script, expected) in [
        ("print 'print sourced' | source /dev/stdin; :", "sourced\n"),
        ("source /dev/stdin <<< 'print here'", "here\n"),
        ("print 'print sub' | (source /dev/stdin)", "sub\n"),
        ("f() { source /dev/stdin }; print 'print fn' | f", "fn\n"),
        ("{ . /dev/fd/3 } 3<<< 'print three'", "three\n"),
        ("print 'print $1' | { . /dev/fd/0 argument }", "argument\n"),
        ("print hello | { read x </dev/stdin; print $x }", "hello\n"),
        ("print hello | { x=$(</dev/stdin); print $x }", "hello\n"),
        ("source <(print print process); :", "process\n"),
    ] {
        assert_eq!(place.run(script), expected, "{script}");
    }
    // The script itself.
    fs::write(place.path().join("script"), "print script\n").unwrap();
    let output = place
        .command(SHELL)
        .args(["-f", "/dev/stdin"])
        .stdin(File::open(place.path().join("script")).unwrap())
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"script\n", "{output:?}");
}

#[test]
fn module_builtins_open_a_descriptor_name_from_the_shells_table() {
    let place = Place::new();
    let out = place.run(
        "zmodload zsh/system zsh/mapfile zsh/stat
         { sysopen -w -u 5 /dev/fd/3; print -u5 opened } 3>log
         { print -r -- \"[$mapfile[/dev/fd/3]]\"; zstat -A size +size /dev/fd/3; print $size } 3<log
         { mapfile[/dev/fd/3]=written } 3>log
         { zsystem flock -f lock /dev/fd/3 && print locked } 3<>log",
    );
    assert_eq!(out, "[opened\n]\n7\nlocked\n");
    assert_eq!(place.read("log"), "written");
}

/// Files and links that lead to a descriptor, and other spellings.
#[cfg(target_os = "linux")]
#[test]
fn links_and_other_spellings_reach_the_same_descriptor() {
    let place = Place::new();
    std::os::unix::fs::symlink("/dev/stdout", place.path().join("link")).unwrap();
    for target in [
        "link",
        "/proc/self/fd/1",
        "/proc/$$/fd/1",
        "//dev/./stdout",
        "/dev//fd/1",
    ] {
        place.run(&format!("{{ print hello >{target} }} >log; :"));
        assert_eq!(place.read("log"), "hello\n", "{target}");
    }
    place.run("cd /dev/fd; { print relative >3 } 3>$OLDPWD/log; :");
    assert_eq!(place.read("log"), "relative\n");
    // Each opening starts anew, and what the system opens by name works too.
    let out = place.run(
        "{ print longer >&3; print x >/dev/fd/3 } 3>log; print -r -- $(<log)
         print -l one two >log; { read a </dev/fd/3; read b </dev/fd/3; print $a $b } 3<log
         print 'echo old' >log; { fc -R /dev/fd/3 } 3<log; fc -ln",
    );
    assert_eq!(out, "x\none one\necho old\n");
}

/// Whoever reads the caller's pipe sees its end as soon as the shell has let
/// go of it, not when the shell or its job ends.
fn ends_early(place: &Place, mut command: Command) {
    let hold = place.path().join("hold");
    let done = place.path().join("done");
    let _ = fs::remove_file(&done);
    fs::write(&hold, "").unwrap();
    let (mut reader, writer) = std::io::pipe().unwrap();
    let text = format!("{command:?}");
    let mut child = command
        .stdout(writer.try_clone().unwrap())
        .stderr(writer)
        .spawn()
        .unwrap();
    // The command has copies of the pipe too.
    drop(command);
    let (send, ended) = std::sync::mpsc::channel();
    let watch = std::thread::spawn(move || {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut reader, &mut text).unwrap();
        let _ = send.send(text);
    });
    let early = ended.recv_timeout(Duration::from_secs(20));
    let waits = !done.exists();
    // Let the script end in any case, and leave no process behind.
    fs::remove_file(&hold).unwrap();
    child.wait().unwrap();
    watch.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done.exists() {
        assert!(Instant::now() < deadline, "{text} did not end");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(early.as_deref(), Ok(""), "{text}");
    assert!(waits, "{text} ended before its reader");
}

/// Runs in the shell itself until the test has seen the end of the pipe.
const WAIT: &str = "zmodload zsh/zselect; while [[ -e hold ]]; do zselect -t 2; done; : >done";

#[test]
fn replaced_and_closed_descriptors_do_not_keep_a_reader_waiting() {
    let place = Place::new();
    for script in [
        format!("exec >/dev/null 2>&1; {WAIT}"),
        format!("exec >&- 2>&-; {WAIT}"),
        format!("alias other=true; exec >/dev/null 2>&1; {WAIT}"),
        format!("eval 'exec >/dev/null 2>&1'; {{ {WAIT} }}"),
        format!("f() {{ exec >/dev/null 2>&1 }}; f; {WAIT}"),
        format!("{{ exec >/dev/null 2>&1; {WAIT} }} &"),
        format!("f() {{ {WAIT} }}; f >/dev/null 2>&1 &"),
        format!("{{ {WAIT} }} >/dev/null 2>&1 </dev/null &!"),
        format!("( {WAIT} ) >/dev/null 2>&1 &"),
    ] {
        let mut command = place.command(SHELL);
        command.args(["-fc", &script]);
        ends_early(&place, command);
    }
    let script = format!("exec >/dev/null 2>&1; {WAIT}\n");
    fs::write(place.path().join("script"), script).unwrap();
    let mut command = place.command(SHELL);
    command.args(["-f", "script"]);
    ends_early(&place, command);
    let mut command = place.command(SHELL);
    command
        .arg("-f")
        .stdin(File::open(place.path().join("script")).unwrap());
    ends_early(&place, command);
}

#[cfg(unix)]
#[test]
fn a_closed_numbered_descriptor_does_not_keep_a_reader_waiting() {
    let place = Place::new();
    let mut command = place.command("/bin/sh");
    let script = format!("exec 3>&-; {WAIT}");
    command.args([
        "-c",
        "exec \"$0\" -fc \"$1\" 3>&1 >/dev/null 2>&1",
        SHELL,
        &script,
    ]);
    ends_early(&place, command);
}

/// The redirections of a job's command stay to its end, as in the process
/// zsh forks for it, and what the job starts afterwards still finds them.
#[test]
fn a_background_command_keeps_its_redirections_to_the_end() {
    let place = Place::new();
    let out = place.run(
        "{ trap 'print bye' EXIT; print in; (print sub); eval 'print eval' } >log 2>&1 & wait
         print out; { print a } >one >two & wait; { print b } > >(read -r x; print $x >three) & wait
         { missing } >four 2>&1 & wait $!; print $?",
    );
    assert_eq!(out, "out\n127\n");
    assert_eq!(place.read("log"), "in\nsub\neval\nbye\n");
    assert_eq!((&*place.read("one"), &*place.read("two")), ("a\n", "a\n"));
    assert_eq!(place.read("three"), "b\n");
    assert!(place.read("four").contains("command not found: missing"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_standard_descriptor_closed_by_the_caller_stays_closed() {
    let place = Place::new();
    // The program is the shell of the system. Some systems have an `echo` and
    // a `cat` that open /dev/null when they are started without a descriptor.
    let (_, err) = place.run_from_sh(
        "\"$0\" -fc 'print hi; print -u1 x; print -u2 $?
             /bin/sh -c \"echo external\"; print -u2 $?' >&-",
    );
    let lines: Vec<_> = err.lines().collect();
    assert_eq!(lines.len(), 5, "{err}");
    assert!(lines[0].starts_with("zsh:1: write error: "), "{err}");
    assert!(lines[1].starts_with("zsh:print:1: "), "{err}");
    assert_eq!((lines[2], lines[4]), ("1", "1"), "{err}");
    let (out, err) = place.run_from_sh(
        "\"$0\" -fc 'read x; print $?; [[ -e /dev/stdin ]]; print $?
             /bin/sh -c \"test -e /proc/self/fd/0\"; print $?
             { /bin/sh -c \"test -e /proc/self/fd/0\"; print $? } &; wait' <&-",
    );
    // A job without job control gets /dev/null.
    assert_eq!((out.as_str(), err.as_str()), ("1\n1\n1\n0\n", ""));
}

#[cfg(target_os = "linux")]
#[test]
fn commands_run_in_the_directory_itself_after_it_was_renamed_or_removed() {
    let place = Place::new();
    let root = place.path().canonicalize().unwrap();
    let root = root.to_str().unwrap();
    let out = place.run(
        "/bin/mkdir gone old; cd gone; /bin/rmdir ../gone; /bin/echo external; ( /bin/echo sub )
         { /bin/echo job } & wait; x=$(/bin/echo capture); print $x; read y < <(/bin/echo process)
         print $y; cd .; print $?; cd ..; print $? ${PWD:t}
         cd old; /bin/mv ../old ../new; /bin/mkdir ../old; /bin/pwd
         read y < <(/bin/pwd); print ${y:t}; print text >file; print *
         [[ -f file ]] && print there; print 'print sourced' >script; . ./script
         print 'echo ran' >tool; /bin/chmod +x tool; ./tool; umask 077; /bin/pwd
         print ${PWD:t}; exec /bin/pwd",
    );
    let expected = format!(
        "external\nsub\njob\ncapture\nprocess\n0\n0 {}\n{root}/new\nnew\nfile\nthere\nsourced\nran\n\
         {root}/new\nold\n{root}/new\n",
        root.rsplit_once('/').unwrap().1
    );
    assert_eq!(out, expected);
    assert_eq!(fs::read_dir(place.path().join("old")).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn the_shell_starts_in_a_directory_that_is_gone() {
    let place = Place::new();
    let (out, err) = place.run_from_sh(
        "mkdir gone; cd gone; rmdir ../gone; echo 'print script' >../script
         \"$0\" -fc '/bin/echo external; cd ..; print $? ${PWD:t}'; \"$0\" -f ../script
         echo 'print input' | \"$0\" -f",
    );
    let name = place.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(
        (out, err.as_str()),
        (format!("external\n0 {name}\nscript\ninput\n"), "")
    );
}

/// What the shell holds on to is the directory that a startup file left it in.
#[cfg(target_os = "linux")]
#[test]
fn a_startup_file_can_change_the_directory() {
    let place = Place::new();
    let (out, err) = place.run_from_sh(
        "mkdir sub; echo 'print sourced' >sub/script; echo 'cd sub' >.zshenv
         commands='print *; . ./script; /bin/ls'; export ZDOTDIR=$PWD
         echo \"$commands\" | \"$0\"; \"$0\" -c \"$commands\"
         \"$0\" -ic \"$commands\" </dev/null",
    );
    assert_eq!(
        (&*out, &*err),
        (&*"script\nsourced\nscript\n".repeat(3), "")
    );
}

/// A directory that a program cannot enter is not the command's fault.
#[cfg(target_os = "linux")]
#[test]
fn a_directory_that_cannot_be_entered_is_named_as_the_reason() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let place = Place::new();
    if place.path().metadata().unwrap().uid() == 0 {
        return;
    }
    let shut = place.path().join("shut");
    // The second way starts programs without posix_spawn.
    for before in ["", "exec 40</dev/null; ulimit -Sn 32;"] {
        fs::create_dir(&shut).unwrap();
        let script = "cd shut; /bin/chmod 0 .; /bin/echo x 2>&1; print $?";
        let output = place
            .command("/bin/bash")
            .args(["-c", &format!("{before} \"$0\" -fc '{script}'"), SHELL])
            .output()
            .unwrap();
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir(&shut).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "zsh:1: cannot enter the current directory: Permission denied\n126\n",
            "{before}"
        );
    }
    // It is open already, so what lies above it does not count.
    let out = place.run(
        "/bin/mkdir -p top/sub; cd top/sub; /bin/chmod 0 $OLDPWD/top; /bin/echo x; (/bin/echo y)
         /bin/chmod 700 $OLDPWD/top",
    );
    assert_eq!(out, "x\ny\n");
}

#[cfg(target_os = "linux")]
#[test]
fn a_descriptor_near_the_limit_leaves_room_to_start_programs() {
    let place = Place::new();
    let commands = "/bin/echo one; (/bin/echo two); /bin/echo three & wait; exec /bin/echo four";
    let expected = ("one\ntwo\nthree\nfour\n".to_owned(), String::new());
    // As many open files as a third of the limit did not leave room for before.
    let many = "for i in {1..40}; do exec {f}</dev/null; done;";
    for script in [
        format!("ulimit -Sn 64; \"$0\" -fc '{commands}' 9</dev/null 63</dev/null"),
        format!("ulimit -Sn 64; \"$0\" -fc '{many} {commands}'"),
        // Handed on from a time with a higher limit.
        format!("exec 40</dev/null; ulimit -Sn 32; \"$0\" -fc '{commands}'"),
    ] {
        // dash takes one digit for a descriptor.
        let output = place
            .command("/bin/bash")
            .args(["-c", &script, SHELL])
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        assert_eq!(
            (text(output.stdout), text(output.stderr)),
            expected,
            "{script}"
        );
    }
}

/// A job is handed the numbered descriptors of its shell.
#[test]
fn a_job_can_close_a_numbered_descriptor() {
    let place = Place::new();
    let mut command = place.command(SHELL);
    let script = format!("exec 3>&1; {{ exec 3>&-; {WAIT} }} >/dev/null 2>&1 &");
    command.args(["-fc", &script]);
    ends_early(&place, command);
}

/// The numbers that the shell uses for itself while it starts a program may be
/// the user's as well.
#[cfg(target_os = "linux")]
#[test]
fn a_job_starts_while_many_numbers_are_in_use() {
    let place = Place::new();
    let script = "for i in {10..60}; do exec {f}<&0; done
         for i in {3..9}; do eval \"exec $i<&0\"; done; /bin/echo one & wait; /bin/echo two";
    let output = place
        .command("timeout")
        .args(["20", SHELL, "-fc", script])
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"one\ntwo\n", "{output:?}");
    // Why a program did not start is still told.
    let script = script.replace("/bin/echo one", "./bad");
    place.run("print '#!/nonexistent/x' >bad; /bin/chmod +x bad");
    let output = place
        .command("timeout")
        .args(["20", SHELL, "-fc", &script])
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(err.contains("bad interpreter: /nonexistent/x"), "{err}");
}

/// Descriptors that trade places, and one that stands for several.
#[test]
fn a_program_gets_exchanged_descriptors() {
    let place = Place::new();
    let inner = "print -u1 one; print -u2 two; print -u5 five";
    let program = SHELL.replace('\\', "/");
    place.run(&format!(
        "{{ '{program}' -fc '{inner}' 3>&1 1>&2 2>&3 3>&- 5>&1 }} >left 2>right"
    ));
    assert_eq!(place.read("left"), "two\n");
    assert_eq!(place.read("right"), "one\nfive\n");
}

#[cfg(target_os = "linux")]
#[test]
fn the_shell_starts_with_room_for_few_descriptors() {
    let place = Place::new();
    // Whatever started the tests can leave them descriptors of its own, as the
    // first line does. The shell is to have the standard ones only.
    let close = "exec 4</dev/null 8</dev/null 11</dev/null
         for fd in /proc/$$/fd/*; do
             fd=${fd##*/}; if ((fd > 2)); then eval \"exec $fd<&-\"; fi
         done";
    for limit in [4, 5, 6, 8] {
        let script = format!("ulimit -Sn {limit}; \"$0\" -fc 'print ok; /bin/echo external'");
        let output = place
            .command("/bin/bash")
            .args(["-c", &format!("{close}; {script}"), SHELL])
            .output()
            .unwrap();
        assert_eq!(output.stdout, b"ok\nexternal\n", "{limit}: {output:?}");
    }
}
