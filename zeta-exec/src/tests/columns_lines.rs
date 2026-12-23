// COLUMNS and LINES follow the terminal (Src/utils.c, adjustwinsize), each
// time with a made-up terminal.
use super::*;
use crate::params;
use crate::tests::{eval_in, expect};
use std::cell::Cell;
use std::io::{Read, Seek};

thread_local!(static SIZE: Cell<Option<(usize, usize)>> = const { Cell::new(None) });
fn window() -> Option<(usize, usize)> {
    SIZE.get()
}

/// A child whose first state is already known. A stopped one ends when it is
/// continued.
struct Child(Mutex<Option<JobState>>);
impl JobBackend for Child {
    fn pid(&self) -> u32 {
        90
    }
    fn event(&self, _: bool) -> io::Result<Option<JobState>> {
        Ok(self.0.lock().unwrap().take())
    }
    fn signal(&self, _: i32) -> io::Result<()> {
        *self.0.lock().unwrap() = Some(JobState::Done(0));
        Ok(())
    }
}

/// A shell with job control on the made-up terminal of 100 by 30.
fn monitored(interactive: bool, environment: &[(&str, &str)]) -> Interactive {
    let fds = (0..3)
        .map(|n| (n, Some(Arc::new(crate::tests::tempfile().unwrap()))))
        .collect();
    let mut s = Interactive::with_io(env::current_dir().unwrap(), fds, false).unwrap();
    s.shell.options.insert("monitor");
    if !interactive {
        s.shell.options.remove("interactive");
    }
    for name in ["COLUMNS", "LINES"] {
        s.shell.environment.remove(name);
    }
    for (name, value) in environment {
        s.shell.environment.set(name, value.as_ref());
    }
    for (name, value) in params::startup_specials(&s.shell.environment, None) {
        s.shell.variables.insert(name.into(), value);
    }
    SIZE.set(Some((100, 30)));
    s.shell.start_window(window());
    s.shell.window_source = Some(window);
    s
}
fn run(s: &mut Interactive, source: &str) {
    s.submit(format!("{source}\n").as_bytes(), true).unwrap();
}
fn job(s: &mut Interactive, state: JobState) {
    let child = Child(Mutex::new(Some(state)));
    s.shell
        .foreground_with(
            child,
            "cmd",
            Some(&s.fds),
            |_| Ok(None::<Foreground>),
            |_, _| (),
        )
        .unwrap();
}
fn output(s: &Interactive) -> String {
    let mut file = platform::file(&s.fds, 1).unwrap();
    file.rewind().unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
}

#[test]
fn the_end_of_a_foreground_job_applies_the_size_at_once() {
    for state in [JobState::Done(0), JobState::Signaled(15)] {
        let mut s = monitored(true, &[]);
        run(&mut s, "print $COLUMNS $LINES");
        SIZE.set(Some((70, 20)));
        run(&mut s, "print $COLUMNS $((LINES + 0))");
        job(&mut s, state);
        run(
            &mut s,
            "print $COLUMNS $((LINES + 1)); COLUMNS=40; print $COLUMNS",
        );
        // zsh gives up an assigned value here as well.
        job(&mut s, state);
        run(&mut s, "print $COLUMNS; unset COLUMNS");
        job(&mut s, state);
        run(&mut s, "print ${+COLUMNS}");
        assert_eq!(output(&s), "100 30\n100 30\n70 21\n40\n70\n0\n");
    }
}

#[test]
fn a_stopped_job_leaves_an_assigned_size_until_fg_ends_it() {
    let mut s = monitored(true, &[]);
    run(&mut s, "COLUMNS=40");
    job(&mut s, JobState::Stopped(20));
    // The next prompt finds the terminal unchanged.
    s.shell.editor_dimensions((100, 30));
    run(&mut s, "print $COLUMNS");
    let take = |_| Ok(None::<Foreground>);
    s.shell
        .job_builtin_with("fg", &[], &s.fds, take, |_| {})
        .unwrap();
    run(&mut s, "print $COLUMNS");
    assert_eq!(output(&s), "40\n100\n");
}

#[test]
fn a_shell_in_another_program_waits_for_its_own_terminal() {
    let mut s = monitored(true, &[]);
    s.shell.window_source = None;
    run(&mut s, "COLUMNS=40");
    job(&mut s, JobState::Done(0));
    run(&mut s, "print $COLUMNS");
    s.shell.editor_dimensions((100, 30));
    run(&mut s, "print $COLUMNS");
    assert_eq!(output(&s), "40\n100\n");
    s.allow_process_replacement();
    assert!(s.shell.window_source.is_some());
}

#[test]
fn a_subshell_and_a_pipeline_are_jobs_too() {
    let mut s = monitored(false, &[]);
    // Builtins only: these run without a process.
    run(&mut s, "COLUMNS=40; (:); print $COLUMNS");
    run(&mut s, "COLUMNS=40; : | :; print $COLUMNS");
    run(&mut s, "COLUMNS=40; :; print $COLUMNS");
    run(&mut s, "(COLUMNS=41; (:); print $COLUMNS)");
    run(
        &mut s,
        "unsetopt monitor; COLUMNS=40; (:); : | :; print $COLUMNS",
    );
    assert_eq!(output(&s), "100\n100\n40\n41\n40\n");
}

#[test]
fn a_noninteractive_shell_keeps_the_size_of_its_environment() {
    let mut s = monitored(false, &[("COLUMNS", "47")]);
    run(&mut s, "print $COLUMNS $LINES; COLUMNS=74 LINES=75");
    job(&mut s, JobState::Done(0));
    run(&mut s, "print $COLUMNS $LINES; COLUMNS=0; print $COLUMNS");
    assert_eq!(output(&s), "47 30\n74 30\n100\n");
    // An interactive shell takes the terminal's, and so does one whose
    // environment holds no size.
    for (interactive, value) in [(true, "47"), (false, "0"), (false, "4x")] {
        let mut s = monitored(interactive, &[("COLUMNS", value)]);
        run(&mut s, "print $COLUMNS");
        assert_eq!(output(&s), "100\n", "{value}");
    }
}

#[test]
fn a_command_string_starts_with_the_size_of_the_terminal() {
    let start = |size, interactive| {
        SIZE.set(size);
        let mut environment = platform::Environment::inherited();
        environment.remove("COLUMNS");
        environment.remove("LINES");
        let cwd = env::current_dir().unwrap();
        let state = crate::runtime_from_environment("zsh", cwd, &[], environment);
        let mut options = StartupOptions::default().session(false, false, false);
        options.window = window;
        let (state, _, _) = options
            .start_cli(state, "zsh", interactive, None, true, || Ok(None::<()>))
            .unwrap();
        assert!(state.window_source.is_some());
        let (_, out, err) = eval_in(
            "print $COLUMNS $((LINES - 1)) ${(t)LINES}; COLUMNS=0; print $COLUMNS",
            state,
        );
        assert_eq!(err, "");
        out
    };
    assert_eq!(
        start(Some((100, 30)), false),
        "100 29 integer-special\n100\n"
    );
    // Without a terminal both stay 0.
    assert_eq!(start(None, false), "0 -1 integer-special\n0\n");
}

#[test]
fn the_terminal_dimensions_keep_their_type() {
    for (source, place) in [
        ("typeset +i COLUMNS", "zsh:typeset:1"),
        ("typeset +i LINES", "zsh:typeset:1"),
        ("typeset +i LINES=5", "zsh:typeset:1"),
        ("typeset +i +x COLUMNS", "zsh:typeset:1"),
        ("typeset -F 2 COLUMNS", "zsh:typeset:1"),
        ("typeset -A COLUMNS", "zsh:typeset:1"),
        ("typeset -a LINES", "zsh:typeset:1"),
        ("float LINES", "zsh:float:1"),
        ("readonly +i COLUMNS", "zsh:readonly:1"),
        ("unset COLUMNS; typeset +i COLUMNS", "zsh:typeset:1"),
        ("f() { local +i COLUMNS; print no }; f", "f:local"),
        ("f() { local LINES; typeset +i LINES }; f", "f:typeset"),
    ] {
        let name = if source.contains("LINES") {
            "LINES"
        } else {
            "COLUMNS"
        };
        let (status, out, err) = crate::tests::eval(&format!("{source}; print no"));
        assert_eq!((status.last, out.as_str()), (1, ""), "{source}");
        assert_eq!(
            err,
            format!("{place}: {name}: can't change type of a special parameter\n"),
            "{source}"
        );
    }
    expect(
        "typeset -i COLUMNS=5; typeset -x LINES=6; typeset +x LINES; typeset +F LINES; \
         print $COLUMNS $LINES; f() { local -h +i COLUMNS; print ${${(t)COLUMNS}%%-*} }; f",
        0,
        "5 6\nscalar\n",
    );
}
