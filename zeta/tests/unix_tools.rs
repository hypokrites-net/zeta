//! On Windows an interactive shell finds `ls` and the like in Git for Windows,
//! here in made-up ones, or says where to get them.
#![cfg(windows)]
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};
mod common;

const ZETA: &str = env!("CARGO_BIN_EXE_zeta");

/// A home with a Git for Windows whose `ls` is zeta itself, and with a `sort`
/// both there and in the folder `system`. The path does not lead to that `ls`.
fn home() -> (tempfile::TempDir, OsString) {
    let home = tempfile::tempdir().unwrap();
    let at = |name: &str| home.path().join(name);
    for folder in [r"Git\cmd", r"Git\usr\bin", "system"] {
        fs::create_dir_all(at(folder)).unwrap();
    }
    for file in [
        r"Git\cmd\git.exe",
        r"Git\usr\bin\sort.exe",
        r"system\sort.exe",
    ] {
        fs::write(at(file), "").unwrap();
    }
    let ls = at(r"Git\usr\bin\ls.exe");
    fs::hard_link(ZETA, &ls)
        .or_else(|_| fs::copy(ZETA, &ls).map(drop))
        .unwrap();
    let path = env::join_paths([at("system"), at(r"Git\cmd")]).unwrap();
    (home, path)
}

/// What a shell prints that reads `input`, and its messages.
fn run(home: &Path, path: &OsStr, switch: Option<&str>, args: &[&str], input: &str) -> String {
    fs::write(home.join("input"), input).unwrap();
    let mut command = Command::new(ZETA);
    common::isolate(&mut command, home);
    if let Some(value) = switch {
        command.env("ZETA_NO_GIT_TOOLS", value);
    }
    let result = command
        .env("PATH", path)
        .env("LIMINAL_IPC_DIR", home)
        .current_dir(home)
        .args(args)
        .stdin(File::open(home.join("input")).unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let text = [result.stdout, result.stderr].concat();
    String::from_utf8_lossy(&text).replace('\r', "")
}

#[test]
fn an_interactive_shell_lists_a_folder_with_the_ls_of_git() {
    let (home, path) = home();
    let home = home.path();
    let mut longer = path.clone();
    longer.push(";");
    longer.push(home.join(r"Git\usr\bin"));
    let longer = longer.into_string().unwrap();
    let input = "print -r -- $PATH\nls --version\nprint -r -- ${commands[sort]:h:t}\n";
    fs::write(home.join(".zshrc"), "PS1= PS2=\n").unwrap();
    for args in [["-di"], ["-if"]] {
        let text = run(home, &path, None, &args, input);
        assert!(text.contains(&longer), "{args:?} {text}");
        assert!(text.contains("zsh 5.9.3 (zeta "), "{args:?} {text}");
        assert!(text.contains("system\n"), "{args:?} {text}");
    }
    // The startup files have the programs, and can take the entry out.
    fs::write(home.join(".zshenv"), "ls --version\n").unwrap();
    fs::write(home.join(".zshrc"), "PS1= PS2= path[-1]=()\n").unwrap();
    let text = run(home, &path, None, &["-di"], input);
    let path = path.to_str().unwrap();
    assert_eq!(text.matches("zsh 5.9.3 (zeta ").count(), 1, "{text}");
    assert!(text.contains(&format!("\n{path}\n")), "{text}");
}

#[test]
fn scripts_and_the_switch_keep_the_path() {
    let (home, path) = home();
    let home = home.path();
    let input = "print -r -- $PATH\n";
    fs::write(home.join("script"), input).unwrap();
    fs::write(home.join(".zshrc"), "PS1= PS2=\n").unwrap();
    let alone = format!("{}\n", path.to_str().unwrap());
    for args in [
        &["-d"][..],
        &["-dc", input],
        &["-dic", input],
        &["-d", "script"],
        &["-di", "script"],
    ] {
        assert_eq!(run(home, &path, None, args, input), alone, "{args:?}");
    }
    assert_eq!(run(home, &path, Some("1"), &["-di"], input), alone);
    // As with ZETA_NO_CACHE only 1 is the switch.
    assert_ne!(run(home, &path, Some("0"), &["-di"], input), alone);
}

/// What the terminal shows of an interactive shell in which `lines` are typed.
fn typed(home: &Path, path: &OsStr, switch: Option<&str>, lines: &str) -> String {
    let home = Some(home.as_os_str());
    let screen = zeta_exec::drive_pty_with_args(
        OsStr::new(ZETA),
        &[OsStr::new("-if"), OsStr::new("+Z")],
        Path::new(home.unwrap()),
        &[
            ("HOME", home),
            ("USERPROFILE", home),
            ("LOCALAPPDATA", home),
            ("LIMINAL_IPC_DIR", home),
            ("PATH", Some(path)),
            ("ZETA_NO_GIT_TOOLS", switch.map(OsStr::new)),
        ],
        |mut screen, keys| {
            let shown = std::thread::spawn(move || {
                let mut bytes = vec![];
                let _ = screen.read_to_end(&mut bytes);
                String::from_utf8_lossy(&bytes).into_owned()
            });
            for line in lines.lines().chain(["exit 0"]) {
                write!(keys, "{line}\r")?;
            }
            Ok(shown)
        },
    );
    screen.unwrap().join().unwrap()
}

#[test]
fn a_missing_tool_is_followed_once_by_the_place_to_get_it() {
    const PLACE: &str = "https://gitforwindows.org";
    let (home, path) = home();
    let home = home.path();
    let bare = home.join("system");
    // Not for other names, not where nobody reads it, not before a handler of
    // the user, and then once, also when a subshell says it.
    let text = typed(
        home,
        bare.as_os_str(),
        None,
        "nosuch; ls 2>nul.txt; print a:$((1+1))\n\
         command_not_found_handler() { print h:$1; return 5 }; ls; print b:$?\n\
         unfunction command_not_found_handler; print c:$((1+1))\n\
         (grep x); print d:$?; ls; print e:$?; sed; print f:$((1+1))",
    );
    let place = |word| {
        text.find(word)
            .unwrap_or_else(|| panic!("no {word:?}: {text}"))
    };
    assert_eq!(text.matches(PLACE).count(), 1, "{text}");
    let order = [
        "a:2",
        "h:ls",
        "b:5",
        "c:2",
        "command not found: grep",
        PLACE,
        "d:127",
        "command not found: ls",
        "e:127",
        "command not found: sed",
        "f:2",
    ]
    .map(place);
    assert!(order.is_sorted(), "{order:?} {text}");
    // With a Git, even one whose tools were taken off the path, it is no help.
    let text = typed(home, &path, None, "nano; path[-1]=(); ls; print g:$?");
    assert!(text.contains("g:127") && !text.contains(PLACE), "{text}");
    let text = typed(home, bare.as_os_str(), Some("1"), "ls; print g:$?");
    assert!(text.contains("g:127") && !text.contains(PLACE), "{text}");
}
