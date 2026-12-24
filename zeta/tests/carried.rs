//! What a shell in a process of its own knows of the shell that started it.
//! The scripts give the same in zsh 5.9.3.
use std::process::{Command, Stdio};
mod common;

fn output(script: &str) -> String {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeta"));
    common::isolate(&mut command, home.path());
    let result = command
        .current_dir(home.path())
        .args(["-f", "-c", script])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace('\r', "");
    assert_eq!(text(&result.stderr), "", "{script}");
    text(&result.stdout)
}

#[test]
fn styles_are_known_in_every_process_of_the_shell() {
    let script = r#"
        zmodload zsh/zpty
        zstyle ':c:*' one 'a b' '' c; zstyle ':c:x' one d; zstyle -e ':e' two 'reply=(x$n y)'
        n=7
        show() {
          local -a r; local t
          zstyle -L; zstyle -a ':c:y' one r; zstyle -s ':e' two t; print -r -- "${(j:,:)r} $t"
        }
        show >direct; print -r -- "$(<direct)"
        same() { [[ $(<out) == $(<direct) ]] && print -r -- same $1 }
        show >out & wait; same '&'
        (show) >out & wait; same '()&'
        while read -r line; do print -r -- $line; done >out < <(show); same '<()'
        coproc show; while read -rp line; do print -r -- $line; done >out; same coproc
        zpty z 'show >out; print'; zpty -r z line; same zpty
        { zstyle -d; zstyle -L } & wait
        zstyle -L ':e'
    "#;
    assert_eq!(
        output(script),
        "zstyle :c:x one d
zstyle ':c:*' one 'a b' '' c
zstyle -e :e two 'reply=(x$n y)'
a b,,c x7 y
same &\nsame ()&\nsame <()\nsame coproc\nsame zpty
zstyle -e :e two 'reply=(x$n y)'\n"
    );
}
