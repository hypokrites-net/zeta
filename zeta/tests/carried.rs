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

#[test]
fn zpty_has_the_widgets_and_the_keys_of_the_shell() {
    let script = r#"
        zmodload zsh/zpty
        w() { BUFFER="<$BUFFER>"; CURSOR=$#BUFFER }; zle -N w; zle -N other w; zle -A w copy
        zle -C fill complete-word words; words() { compadd -- $PREFIX-done }
        zle -A undo again; zle -D redo
        bindkey -v; bindkey '^T' w; bindkey -s '^X1' '1\t'; bindkey -r '^A'
        bindkey -N mine emacs; bindkey -A mine yours; bindkey -M mine '^F' fill
        show() {
          zle -lL; print -r -- ${widgets[w]} ${widgets[copy]} ${widgets[again]} ${widgets[redo]-none}
          bindkey '^T'; bindkey '^X1'; bindkey '^A'; bindkey -lL
          bindkey -M mine '^F'; bindkey -M yours '^K'; bindkey -M emacs '^F'
        }
        show >direct; print -r -- "$(<direct)"
        zpty z 'show >out; print'; zpty -r z line; zpty -d z
        [[ $(<out) == $(<direct) ]] && print same
        inner() { zpty z 'show >out; print'; zpty -r z line; zpty -d z; print }
        read -r line < <(inner); [[ $(<out) == $(<direct) ]] && print same
        edit() { local v=ab; vared "$@" v; print -r -- "$v" >out; print -r end: }
        for keys in 'edit' $'\x14\r' 'edit -M mine' $'\x06\r'; do
          [[ $keys == edit* ]] && { zpty z $keys; continue }
          zpty -wn z $keys; zpty -r z line $'*end:'; zpty -d z; print -r -- "$(<out)"
        done
    "#;
    assert_eq!(
        output(script),
        r#"zle -N copy w
zle -C fill complete-word words
zle -N other w
zle -N w
user:w user:w builtin none
"^T" w
"^X1" "1^I"
"^A" undefined-key
bindkey -N command
bindkey -N emacs
bindkey -N isearch
bindkey -A viins main
bindkey -N mine
bindkey -N vicmd
bindkey -N viins
bindkey -N viopp
bindkey -N visual
bindkey -A mine yours
"^F" fill
"^K" kill-line
"^F" forward-char
same
same
<ab>
ab-done
"#
    );
}

/// A listing leaves out hidden values and digits, and shows a tie from one side.
#[test]
fn parameters_are_whole_in_every_process_of_the_shell() {
    let script = r#"
        typeset -H x=5; typeset -HA m; m=(a 1); typeset -Ha r=(1 2); typeset -Hx ex=9
        typeset -Hr ro=7; typeset -Hi 16 n=255
        typeset -F 3 third; (( third = 1 / 3. )); typeset -E 4 small=-1e-7
        typeset -T TT tt; tt=(a b); typeset -xT TX tx ,; tx=(a b); typeset -T RT rt '|'; rt=(x y); typeset -r rt
        show() {
          print -r -- "$x|$m[a]|$r|$ex|$ro|$n|${(t)x}|${(t)m}|${(t)r}|${(t)ex}|${(t)ro}|${(t)n}"
          print -r -- "$third|$(( third * 3 ))|$small|$(( small * 1e7 ))|${(t)third}|${(t)small}"
          print -r -- "$RT|$#rt|${(t)TT}|${(t)tt}|${(t)TX}|${(t)rt}"
          tt+=(c); TX+=,c; print -r -- "$TT|$TX|$#tx"
        }
        show >out & wait; print -r -- "$(<out)"
        tt=(a b); tx=(a b); [[ $(show) == $(<out) ]] && print same
    "#;
    assert_eq!(
        output(script),
        "5|1|1 2|9|7|16#FF|scalar-hideval|association-hideval|array-hideval|scalar-export-hideval|\
scalar-readonly-hideval|integer-hideval
0.333|1.|-1.000e-07|-1.|float|float
x|y|2|scalar-tied|array-tied|scalar-tied-export|array-readonly-tied
a:b:c|a,b,c|3\nsame\n"
    );
}
