use super::*;
use std::io::{Read, Seek};
use tempfile::{tempdir, tempfile};

fn run_stdin(source: &str) -> (i32, String, String) {
    let dir = tempdir().unwrap();
    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut input = platform::file(&fds, 0).unwrap();
    input.write_all(source.as_bytes()).unwrap();
    input.rewind().unwrap();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    session.shell.options.remove_id(opt!("interactive"));
    session.read_script_input().unwrap();
    let read = |fd| {
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    };
    (session.shell.last, read(1), read(2))
}

#[test]
fn continue_on_error_discards_one_input_event_and_preserves_its_status() {
    let source = "setopt continue_on_error\nset -u\n\
                  for item in $zeta_missing; do print skipped; done; print skipped\n\
                  print after:$?\n\
                  { print $zeta_missing; print skipped; }; \\\nprint skipped\n\
                  print after:$?";
    let (status, out, err) = run_stdin(source);
    assert_eq!((status, out.as_str()), (0, "after:1\nafter:1\n"), "{err}");
    assert_eq!(err.matches("zeta_missing: parameter not set").count(), 2);

    let dir = tempdir().unwrap();
    let mut state = new_runtime("input", dir.path().into(), &[]);
    state.file_input = true;
    let (status, out, err) = tests::eval_in(source, state);
    assert_eq!(
        (status.last, out.as_str()),
        (0, "after:1\nafter:1\n"),
        "{err}"
    );
    assert_eq!(err.matches("zeta_missing: parameter not set").count(), 2);

    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    state.eval_context = vec!["cmdarg".into()];
    let (status, out, err) = tests::eval_in(source, state);
    assert_eq!((status.last, out.as_str()), (1, ""), "{err}");
    assert_eq!(err.matches("zeta_missing: parameter not set").count(), 1);
}

#[test]
fn continue_on_error_preserves_explicit_exits() {
    for line in ["exit 7", "print ${zeta_missing:?required}"] {
        let (status, out, _) =
            run_stdin(&format!("setopt continue_on_error\n{line}\nprint skipped"));
        assert_eq!(status, if line.starts_with("exit") { 7 } else { 1 });
        assert!(out.is_empty());
    }
}

#[test]
fn path_script_searches_literal_files_current_directory_first() {
    use std::{ffi::OsStr, fs, path::Path};
    let dir = tempdir().unwrap();
    let cwd = dir.path();
    fs::create_dir_all(cwd.join("first/tool")).unwrap();
    fs::create_dir(cwd.join("second")).unwrap();
    fs::write(cwd.join("second/tool"), b"print second\n").unwrap();
    let find = |name: &str, enabled: bool| {
        commands::script_path(
            cwd,
            OsStr::new(name),
            enabled
                .then_some([PathBuf::from("first"), cwd.join("second")])
                .into_iter()
                .flatten(),
        )
    };
    assert_eq!(find("tool", false), None);
    assert_eq!(find("./tool", true), None);
    assert_eq!(find("tool", true), Some(cwd.join("second/tool")));
    fs::write(cwd.join("tool"), b"print local\n").unwrap();
    assert_eq!(find("tool", true), Some(cwd.join("tool")));
    assert_eq!(find("tool", false), Some(cwd.join("tool")));
    assert_eq!(find("./tool", true).unwrap(), cwd.join(Path::new("./tool")));
}

#[test]
fn stdin_script_reports_named_and_anonymous_function_statuses() {
    let (status, out, err) =
        run_stdin("setopt printexitvalue\nf() { false; return 7 }\nf\n() { return 5 }\nprint $?");
    assert_eq!(
        (status, out.as_str(), err.as_str()),
        (0, "5\n", "zsh: exit 7\nzsh: exit 5\n")
    );
}

#[cfg(windows)]
#[test]
fn windows_foreground_external_status_uses_the_shell_stderr() {
    let fds = Descriptors::from([(2, Some(Arc::new(tempfile().unwrap())))]);
    let mut err = platform::file(&fds, 2).unwrap();
    let dir = tempdir().unwrap();
    let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    let shell = &mut session.shell;
    shell.options.remove_id(opt!("shinstdin"));
    shell.options.insert_id(opt!("printexitvalue"));
    assert!(shell.external_exit_diagnostic(&fds).is_none());
    shell.options.insert_id(opt!("shinstdin"));
    let diagnostic = shell.external_exit_diagnostic(&fds).unwrap();
    assert_eq!(shell.report_external_exit(Ok(0), Some(&diagnostic)), 0);
    assert_eq!(shell.report_external_exit(Ok(7), Some(&diagnostic)), 7);
    assert_eq!(
        shell.report_external_exit(Err(io::Error::other("wait failed")), Some(&diagnostic)),
        1
    );
    shell.replaced = true;
    assert_eq!(shell.report_external_exit(Ok(3), Some(&diagnostic)), 3);
    err.rewind().unwrap();
    let mut text = String::new();
    err.read_to_string(&mut text).unwrap();
    assert_eq!(text, "zsh: exit 7\n");
}
