//! `clone` of zsh/clone for real: a shell on one terminal and its copy on a
//! second one. `cargo run -p xtask -- terminals` runs the cases with zeta and
//! `terminals --oracle` with zsh. The tests of zeta run them one by one.
//!
//! What the cases expect was recorded with zsh 5.9.3. Each shell writes what it
//! has to say to files, so nothing depends on how a terminal shows it.
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_millis(5);
/// The editor of either shell switches this on when it starts to read a line.
const READS: &[u8] = b"\x1b[?2004h";

/// `role` says which shell runs, by its process and not by its terminal. `P`
/// writes a line to the file of that shell, and `M` makes a file as a sign.
/// `W` waits for one. `turn` succeeds once for each number: a loop that makes copies ends even if
/// the copies do not know what they are.
const SETUP: &str = r#"zmodload zsh/clone
unsetopt banghist promptsp
F=$$ T1=$TTY
role() { [[ $$ == $F ]] && print first || print second }
P() { print -r -- "$*" >> $D/$(role) }
M() { : > $D/$1.$(role) }
W() { local -i n; while [[ ! -e $D/$1 ]] && (( n++ < 1000 )); do sleep .01; done; [[ -e $D/$1 ]] || P no $1 }
turn() { setopt localoptions noclobber; { print -n > turn.$1 } 2> /dev/null }
line() { case $TTY in ($T1) print T1;; ($T2) print T2;; (*) print "[$TTY]";; esac }
cd $D
"#;

enum On {
    /// A line for the prompt of the first shell, or of the second.
    First(&'static str),
    Second(&'static str),
    /// Keys, whether a prompt waits for them or not.
    KeysFirst(&'static str),
    KeysSecond(&'static str),
    /// The files that must exist before the next step.
    Wait(&'static [&'static str]),
}
use On::*;

pub struct Case {
    pub name: &'static str,
    /// Arguments for a shell that runs `$D/script` in place of the terminal's
    /// lines, and that script.
    script: Option<(&'static [&'static str], &'static str)>,
    steps: &'static [On],
    /// What the two shells write.
    first: &'static str,
    second: &'static str,
    /// Other files, or None for one that must not exist.
    files: &'static [(&'static str, Option<&'static str>)],
    /// What only the screen can tell: text that the second terminal shows.
    screen: &'static [&'static str],
    /// zsh 5.9.3 answers otherwise, for a reason that docs/COMPATIBILITY.md gives.
    pub differs: bool,
}

/// A command for keys to end or to stop. It says so once it has the terminal.
const SLEEP: &str = "sh -c 'until read a b c d group s t front r < /proc/$$/stat; [ $group = $front ]; do :; done; : > run; exec sleep 20'";

const CASE: Case = Case {
    name: "",
    script: None,
    steps: &[],
    first: "",
    second: "",
    files: &[],
    screen: &[],
    differs: false,
};

pub const CASES: &[Case] = &[
    Case {
        name: "state_of_the_shell",
        steps: &[
            First(
                r#"typeset -i 16 i=255; typeset -a a=(x "y z"); typeset -A h=(k v); typeset -r R=ro; set -- p1 "p 2"; setopt extendedglob"#,
            ),
            First(
                r#"g() { print hello $1 }; alias ll="ls -l"; hash -d nn=/usr; mkdir -p s/t; pushd s; cd t; umask 027"#,
            ),
            First("RANDOM=5"),
            First(
                r#"clone $T2; P "$i ${(t)i} ${#a} $h[k] ${(t)R} $#/$2"; P "$options[extendedglob] $options[monitor] $(g x) $aliases[ll] $nameddirs[nn]"; P "$PWD:t $OLDPWD:t $#dirstack $(umask) $RANDOM $(fc -ln -1)"; M done"#,
            ),
            Wait(&["done.first", "done.second"]),
            // Each of the two goes its own way from here.
            Second("i=1; cd /; M left"),
            Wait(&["left.second"]),
            First(r#"P "$i $PWD:t"; M end"#),
            Second(r#"P "$i $PWD $(fc -ln -1)"; M end"#),
            Wait(&["end.first", "end.second"]),
        ],
        first: "16#FF integer 2 v scalar-readonly 2/p 2\non on hello x ls -l /usr\nt s 1 027 23835 RANDOM=5\n16#FF t\n",
        second: "16#FF integer 2 v scalar-readonly 2/p 2\non on hello x ls -l /usr\nt s 1 027 23835 RANDOM=5\n16#1 / i=1; cd /; M left\n",
        ..CASE
    },
    Case {
        name: "process_ids_terminal_and_session",
        steps: &[
            First("zmodload zsh/system; O=$PPID SHLVL=7"),
            First(
                r#"clone $T2; st=$?; print $$ > pid.$(role); s=(${=$(</proc/$$/stat)}); P "$st $(line) same $(( $$ == F )) $(( PPID == O )) child $(( PPID == F )) last0 $(( $! == 0 )) own $(( $$ == sysparams[pid] )) $SHLVL leads $(( s[5] == $$ )) $(( s[6] == $$ ))"; M done"#,
            ),
            Wait(&["done.first", "done.second"]),
            First("P $(( $! == $(<pid.second) )); M end"),
            Wait(&["end.first"]),
        ],
        first: "0 T1 same 1 1 child 0 last0 0 own 1 7 leads 1 1\n1\n",
        second: "0 T2 same 0 0 child 1 last0 1 own 1 7 leads 1 1\n",
        ..CASE
    },
    Case {
        name: "the_rest_of_every_command_around_it",
        steps: &[
            First("print 'clone $T2 && P in $ZSH_EVAL_CONTEXT' > file"),
            First(
                r#"f() { local l=in; for i in 1 2 3; do (( i == 2 )) && { . ./file } always { P always }; P "$i $l $#funcstack"; done; return 5 }; f; P "after $?"; M done"#,
            ),
            Wait(&["done.first", "done.second"]),
            Second("P own; M end"),
            Wait(&["end.second"]),
        ],
        first: "1 in 1\nin toplevel:shfunc:file\nalways\n2 in 1\n3 in 1\nafter 5\n",
        second: "in toplevel:shfunc:file\nalways\n2 in 1\n3 in 1\nafter 5\nown\n",
        ..CASE
    },
    Case {
        name: "deep_functions_and_output_to_several_files",
        steps: &[
            First(
                r#"f() { if (( $1 )); then f $(( $1 - 1 )); else clone $T2; fi; (( $1 % 10 )) || P $1 }; { f 30; print to } > a > b; P after; M done"#,
            ),
            Wait(&["done.first", "done.second"]),
            Second("P own; exit"),
            // A stage of a pipeline is a process, however deep it is.
            First(
                r#"g() { if (( $1 )); then g $(( $1 - 1 )); else clone /dev/null | :; P $pipestatus; fi }; unsetopt monitor; g 400; setopt monitor; M end"#,
            ),
            Wait(&["end.first"]),
        ],
        first: "0\n10\n20\n30\nafter\n0 0\n",
        second: "0\n10\n20\n30\nafter\nown\n",
        files: &[("a", Some("to\n")), ("b", Some("to\n"))],
        ..CASE
    },
    Case {
        name: "functions_that_use_up_the_stack",
        steps: &[
            First(
                r#"f() { if (( $1 )); then f $(( $1 - 1 )); else clone /dev/null 2> err; r=$?; fi }; f 400; (( r )) && P "$r $(<err)" || P goes on; M done"#,
            ),
            Wait(&["done.first"]),
            First("(( r )) || W done.second; M end"),
            Wait(&["end.first"]),
        ],
        first: "1 f:clone: too many functions and lists around it\n",
        // zsh has one stack for all of them.
        differs: true,
        ..CASE
    },
    Case {
        name: "jobs_stay_with_the_first_shell",
        steps: &[
            First(r#"sleep 1 & j=$!; clone $T2; P $#jobstates; wait $j 2> err; P $?; M done"#),
            Wait(&["done.first", "done.second"]),
            Second(r#"sleep .1 & wait $!; P "own $?"; M end"#),
            Wait(&["end.second"]),
            // The first copy still runs, and is not the second one's child.
            First(
                "clone /dev/null; (( $! )) || { W trap.second; exit }; clone /dev/null; trap 'P child' CHLD; sleep .1 & wait; trap - CHLD; M trap",
            ),
            Wait(&["trap.first", "trap.second"]),
        ],
        first: "1\n0\nchild\n",
        second: "0\n127\nown 0\nchild\n",
        ..CASE
    },
    Case {
        name: "the_end_of_the_copy",
        steps: &[
            First("zmodload zsh/zselect; trap 'P \"bye $?\"' EXIT"),
            First("clone $T2; print $$ > pid.$(role); M done"),
            Wait(&["done.first", "done.second"]),
            Second("W go; exit 7"),
            // It is no job, runs no trap and leaves no zombie. Nothing in this
            // line starts another process before the trap is gone.
            First(
                r#"read p < pid.second; trap ': > chld' CHLD; : > go; n=0; while [[ -e /proc/$p ]] && (( n++ < 500 )); do zselect -t 1; done; trap - CHLD; [[ -e /proc/$p ]]; P "gone $?""#,
            ),
            First(r#"wait $p 2> err; P "$? $#jobstates"; M end; trap - EXIT"#),
            Wait(&["end.first"]),
            First("clone /dev/null; (( $! )) || { M z; exit }"),
            Wait(&["z.second"]),
            First("sleep .3"),
            First(r#"[[ -e /proc/$! ]]; P "gone $?"; M last"#),
            Wait(&["last.first"]),
            // A job that ends at the same time does run it.
            First(
                "trap ': > job' CHLD; clone /dev/null; (( $! )) || exit; sleep .1 & sleep .3; trap - CHLD; M both",
            ),
            Wait(&["both.first"]),
        ],
        first: "gone 1\n127 0\ngone 1\n",
        second: "bye 7\n",
        files: &[("chld", None), ("job", Some(""))],
        ..CASE
    },
    Case {
        name: "the_end_of_the_first_shell",
        steps: &[
            First("x=1; clone $T2; M done"),
            Wait(&["done.first", "done.second"]),
            First("exit 0"),
            // The test has not collected it yet.
            Second(
                r#"while [[ "$(</proc/$F/stat)" != *") Z "* ]]; do sleep .02; done; P "$x $(( PPID == F )) $(line)"; M end"#,
            ),
            Wait(&["end.second"]),
            Second("x=2; P $x; M more"),
            Wait(&["more.second"]),
        ],
        second: "1 1 T2\n2\n",
        ..CASE
    },
    Case {
        name: "interrupts_reach_one_of_them",
        steps: &[
            First("clone $T2; M done"),
            Wait(&["done.first", "done.second"]),
            Second(SLEEP),
            Wait(&["run"]),
            KeysFirst("\x03"),
            First("P $?; M one"),
            Wait(&["one.first"]),
            KeysSecond("\x03"),
            Second("P $?; M end"),
            Wait(&["end.second"]),
        ],
        first: "130\n",
        second: "130\n",
        ..CASE
    },
    Case {
        name: "job_control_on_the_second_terminal",
        steps: &[
            First("clone $T2; M done"),
            Wait(&["done.first", "done.second"]),
            Second(SLEEP),
            Wait(&["run"]),
            KeysSecond("\x1a"),
            Second("P ${jobstates[1]%%:*} $options[monitor]; bg; P $?; kill %1; wait; M end"),
            Wait(&["end.second"]),
        ],
        second: "suspended on\n0\n",
        // zsh loses job control there: "can't set tty pgrp".
        differs: true,
        ..CASE
    },
    Case {
        name: "descriptors_and_redirections",
        steps: &[
            First("exec 5> five; coproc cat"),
            First(
                r#"f() { { { clone $T2; [[ $(role) == first ]] || P $(ls -l /proc/$$/fd | grep -c -- "$T1\$") } > a; print mid $(role) } > b; print low $(role) }; f > c; print end $(role); print -u5 $(role); print -p co 2> /dev/null; P $?; M done"#,
            ),
            Wait(&["done.first", "done.second"]),
            Second("P $(ls -l /proc/$$/fd | grep -c -- \"$T1\\$\"); M end"),
            Wait(&["end.second"]),
            First("coproc exit"),
        ],
        first: "0\n",
        second: "0\n1\n0\n",
        files: &[
            ("a", Some("")),
            ("b", Some("mid first\n")),
            ("c", Some("low first\n")),
        ],
        screen: &["mid second", "low second", "end second"],
        ..CASE
    },
    Case {
        name: "pipes_end_for_the_first_shell",
        steps: &[
            First(
                r#"{ { clone $T2 } > a; print x; M done; [[ $(role) == first ]] || { W go; M end } } | cat > cat.out; P "$? $(<cat.out)"; : > go"#,
            ),
            Wait(&["done.first", "done.second", "first", "end.second"]),
            // The copy is still inside of everything that writes to the pipe.
            First(
                r#"f() { { clone /dev/null; [[ $(role) == first ]] || { W went; P waited; M in; exit } } > a; print x }; { f; print y } | cat > cat.out; P $(<cat.out); : > went"#,
            ),
            Wait(&["went", "in.second"]),
        ],
        first: "0 x\nx y\n",
        second: "waited\n",
        ..CASE
    },
    Case {
        name: "process_substitutions_end_for_the_first_shell",
        steps: &[
            First(
                r#"f() { clone /dev/null; [[ $(role) == second ]] && { M f; exit }; W f.second; P "$(<$1)" }; f <(sleep .3; print in); M a"#,
            ),
            Wait(&["a.first"]),
            // It can read from one as well.
            First(
                r#"h() { clone /dev/null; [[ $(role) == second ]] && { P "$(<$1)"; M h; exit }; W h.second }; h <(print two); M c"#,
            ),
            Wait(&["c.first"]),
            First(
                r#"g() { clone /dev/null; [[ $(role) == second ]] && { M g; exit }; W g.second; print out }; g > >(sleep .3; cat > got; M got); M b"#,
            ),
            Wait(&["b.first", "got.first"]),
        ],
        first: "in\n",
        second: "two\n",
        files: &[("got", Some("out\n"))],
        ..CASE
    },
    Case {
        name: "idle_workers_run_no_trap",
        steps: &[
            First("zmodload zsh/zselect; trap ': > chld' CHLD; M a"),
            First("cd /; f() { : }"),
            First("cd $D; g() { : }"),
            First("zselect -t 30"),
            First("trap - CHLD; M b"),
            Wait(&["b.first"]),
        ],
        files: &[("chld", None)],
        ..CASE
    },
    Case {
        name: "a_lock_belongs_to_the_first_shell",
        steps: &[
            First("zmodload zsh/system; print > lock; zsystem flock -f fd lock"),
            First("clone $T2; M done"),
            Wait(&["done.first", "done.second"]),
            First("zsystem flock -u $fd; M free"),
            Wait(&["free.first"]),
            Second(
                "print -u$fd x; P $?; zsystem flock -u $fd; P $?; zsystem flock -t 0 lock; P $?; M end",
            ),
            Wait(&["end.second"]),
            // A subshell gives it up with its end, while the copy is still
            // inside of everything that has the file.
            First(
                r#"g() { clone /dev/null; [[ $(role) == first ]] || { W left; zsystem flock -t 0 other; P $?; M in; exit } }"#,
            ),
            First("print > other; (zsystem flock other; { g } > c); : > left; W in.second; M last"),
            Wait(&["last.first"]),
        ],
        second: "1\n1\n0\n0\n",
        ..CASE
    },
    Case {
        name: "a_session_of_zpty_outlives_the_copy",
        steps: &[
            // The shell still waits for a deleted one that does not end.
            First("zmodload zsh/zpty; zpty q 'trap : HUP; M on; W go; sleep .2'"),
            Wait(&["on.first"]),
            First("zpty -d q; zpty pt cat; clone $T2; P $?; M done; : > go"),
            Wait(&["done.first", "done.second"]),
            Second("trap 'M end' EXIT; exit"),
            Wait(&["end.second"]),
            First(r#"zpty -w pt alive; zpty -r -m pt l "*alive*"; P $?; zpty -d; M end"#),
            Wait(&["end.first"]),
        ],
        first: "0\n0\n",
        second: "0\n",
        // In zsh the copy ends the session of the first shell when it exits.
        differs: true,
        ..CASE
    },
    Case {
        name: "temporary_files_are_the_first_shells",
        steps: &[
            First(
                r#"f() { clone $T2; [[ $(role) == second ]] || { W done.second; sleep .2; P "$(<$1)"; [[ -e $1 ]]; P $? } }; f =(print text); M done"#,
            ),
            Wait(&["done.first", "done.second"]),
        ],
        first: "text\n0\n",
        ..CASE
    },
    Case {
        name: "the_file_that_fc_edits",
        steps: &[
            First("true"),
            First(
                r#"ed() { clone /dev/null; [[ $(role) == second ]] || { W fc.second; sleep .2; P "$(<$1)" }; }; fc -e ed; M fc"#,
            ),
            Wait(&["fc.first", "fc.second"]),
        ],
        first: "true\n",
        // In zsh the copy removes it, and fc of the first shell fails.
        differs: true,
        ..CASE
    },
    Case {
        name: "a_subshell_goes_on_twice",
        steps: &[
            First(r#"(clone $T2; P "$(line) $? $ZSH_SUBSHELL"; M a); P after; M b"#),
            Wait(&["a.first", "a.second", "b.first"]),
            First(r#"v=$(clone /dev/null; P "in $?"; print val; M c); P $v; M d"#),
            Wait(&["c.first", "c.second", "d.first"]),
            First(r#"{ clone /dev/null; P "bg $?"; M e } & wait; P after; M f"#),
            Wait(&["e.first", "e.second", "f.first"]),
        ],
        first: "T1 0 1\nafter\nin 0\nval\nbg 0\nafter\n",
        second: "T2 0 1\nin 0\nbg 0\n",
        ..CASE
    },
    Case {
        name: "a_pipeline_goes_on_in_its_last_stage",
        steps: &[
            First(
                r#"print hey | { read l; clone $T2; P "$l $ZSH_SUBSHELL" }; P "$pipestatus"; M done"#,
            ),
            Wait(&["done.first", "done.second"]),
            Second("print two | read l; P $l; M end"),
            Wait(&["end.second"]),
            // The other stage goes on, and the result is the first shell's.
            First(
                r#"{ print hey; W on.second; print there } | { read l; clone /dev/null; if [[ $(role) == second ]]; then read l <<< bad; P $l; M on; exit; fi; read l; W on.second }; P $l; M last"#,
            ),
            Wait(&["last.first"]),
        ],
        first: "hey 0\n0 0\nthere\n",
        second: "hey 0\n0\ntwo\nbad\n",
        ..CASE
    },
    Case {
        name: "from_hooks_widgets_and_traps",
        steps: &[
            First(r#"precmd() { unfunction precmd; clone $T2; P "hook $(line)"; M a }"#),
            Wait(&["a.first", "a.second"]),
            Second("P two; exit"),
            First("w() { clone $T2; LBUFFER+=\"$(role)\"; M b }; zle -N w; bindkey '^T' w"),
            First("P w-\x14"),
            Wait(&["b.first", "b.second"]),
            KeysSecond("\r"),
            Second("P line; M c; exit"),
            Wait(&["c.second"]),
            First(r#"trap "clone /dev/null; P trap" USR1; kill -USR1 $$; P after; M d"#),
            Wait(&["d.first", "d.second"]),
        ],
        first: "hook T1\nw-first\ntrap\nafter\n",
        second: "hook T2\ntwo\nw-second\nline\ntrap\nafter\n",
        ..CASE
    },
    Case {
        name: "terminals_that_are_none",
        steps: &[
            First("trap - EXIT; e() { clone \"$@\" 2> err; P \"$? $! $(<err)\" }"),
            First("e /no/such; e ''; e; e a b; e /; e -x; M a"),
            Wait(&["a.first"]),
            First("print -n > reg; clone reg; M b"),
            Wait(&["b.first", "b.second"]),
            First(
                "P $(grep -c 'clone: could not make reg my controlling tty, job control disabled' reg); M c",
            ),
            Wait(&["c.first"]),
            First("clone -- $T2; P $?; M d"),
            Wait(&["d.first", "d.second"]),
            // Another session has it now.
            First("clone $T2; P $?; M end"),
            Wait(&["end.first"]),
            // The rest of a file is the copy's input. Its first line is longer
            // than the message that goes there.
            First(
                "print -l ${(r:200:):-:} 'P $options[zle]' 'M typed; exit' > lines; PS1=; clone lines; M more",
            ),
            Wait(&["more.first", "typed.second"]),
            First("P $(grep -c $'\\e' lines); M last"),
            Wait(&["last.first"]),
        ],
        first: "1 0 e:clone: /no/such: no such file or directory\n1 0 e:clone: : no such file or directory\n1 0 e:clone: not enough arguments\n1 0 e:clone: too many arguments\n1 0 e:clone: /: is a directory\n1 0 e:clone: -x: no such file or directory\n1\n0\n0\n0\n",
        second: "0\n0\non\n",
        screen: &["my controlling tty, job control disabled"],
        ..CASE
    },
    Case {
        name: "a_script_in_a_file",
        script: Some((
            &["-f", "$D/script"],
            r#"clone $T2
P "$(line) $options[monitor] $options[interactive]"
M done
[[ $(role) == second ]] && { W go; M end; exit 3 }
W done.second
P last
: > go
W end.second
"#,
        )),
        first: "T1 off off\nlast\n",
        second: "T2 off off\n",
        ..CASE
    },
    Case {
        name: "a_script_on_standard_input",
        script: Some((
            &["-f", "-c", "$SHELL_UNDER_TEST -f < $D/script"],
            "clone $T2\nM done\nP one\nP two\nW end.second\n",
        )),
        steps: &[
            Wait(&["done.first"]),
            // The copy has another standard input, and commands come from there.
            KeysSecond("P typed\rM end; exit\r"),
            Wait(&["end.second"]),
        ],
        first: "one\ntwo\n",
        second: "typed\n",
        ..CASE
    },
    Case {
        name: "a_signal_for_the_first_shells_group",
        // It comes right after each fork, when the copy may not have left yet.
        steps: &[
            First("trap '(( $! )) || : > caught' INT USR1"),
            First(
                "for i in {1..25}; do turn $i || exit; clone /dev/null; (( $! )) || { P $i; exit }; kill -INT 0; done; M done",
            ),
            Wait(&["done.first"]),
            // One that arrives just before `fork()`.
            First(
                "repeat 100000 kill -USR1 $F & for i in {26..50}; do turn $i || exit; clone /dev/null; (( $! )) || { P $i; exit }; done; kill %1; wait; trap - INT USR1; M more",
            ),
            Wait(&["more.first"]),
            // One that ends the first shell, here a subshell.
            First(
                "for i in {51..200}; do (turn $i || exit; clone /dev/null; (( $! )) || { P $i; exit }; kill -TERM 0; sleep 9) & wait; done; M last",
            ),
            Wait(&["last.first"]),
            First(
                "n=0; until [[ $(wc -l < second) -ge 200 ]] || (( n++ > 99 )); do sleep .05; done; P $(sort -u second | wc -l); M end",
            ),
            Wait(&["end.first"]),
        ],
        first: "200\n",
        second: "*",
        files: &[("caught", None)],
        // zsh does not hold such a signal back from the copy.
        differs: true,
        ..CASE
    },
    Case {
        name: "many_copies_of_a_busy_shell",
        steps: &[
            // PATH is scanned in the background while the first line is typed.
            First(
                r#"rehash; for i in {1..25}; do turn $i || exit; clone /dev/null; (( $! )) || { P $i; exit }; done; M done"#,
            ),
            Wait(&["done.first"]),
            First(
                "n=0; until [[ $(wc -l < second) -ge 25 ]] || (( n++ > 99 )); do sleep .05; done; M end",
            ),
            Wait(&["end.first"]),
            First("print -l $(sort -n second) > sorted; P ${$(<sorted)[1]} ${$(<sorted)[25]}"),
        ],
        first: "1 25\n",
        second: "*",
        ..CASE
    },
];

/// What a terminal has shown so far, collected by a thread of its own.
struct Screen {
    text: Arc<Mutex<Vec<u8>>>,
    /// Where the answer to the last keys starts.
    mark: usize,
}
impl Screen {
    fn read(mut from: File, ended: Arc<AtomicBool>) -> Self {
        let text = Arc::new(Mutex::new(Vec::new()));
        let shown = text.clone();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while !ended.load(Ordering::Relaxed) {
                match from.read(&mut buf) {
                    Ok(n) if n > 0 => shown.lock().unwrap().extend_from_slice(&buf[..n]),
                    // A terminal without a process says so. The next shell
                    // may come.
                    _ => std::thread::sleep(PAUSE),
                }
            }
        });
        Self { text, mark: 0 }
    }
    fn shows(&self, text: &[u8], from: usize) -> bool {
        self.text.lock().unwrap()[from..]
            .windows(text.len())
            .any(|w| w == text)
    }
    fn type_keys(&mut self, keys: &str, to: &mut File) -> io::Result<()> {
        self.mark = self.text.lock().unwrap().len();
        to.write_all(keys.as_bytes())
    }
    fn type_line(&mut self, line: &str, to: &mut File) -> io::Result<()> {
        until("a prompt", || self.shows(READS, self.mark))?;
        self.type_keys(&format!("{line}\r"), to)
    }
}

fn until(what: &str, mut ready: impl FnMut() -> bool) -> io::Result<()> {
    let start = Instant::now();
    while !ready() {
        if start.elapsed() > PATIENCE {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("no sign of {what}"),
            ));
        }
        std::thread::sleep(PAUSE);
    }
    Ok(())
}

/// Run a case. The error says what differs.
pub fn run(shell: &Path, case: &Case) -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    fs::write(home.join("setup"), SETUP)?;
    let mut args = vec!["-f".into(), "-i".into()];
    if let Some((given, script)) = case.script {
        fs::write(home.join("script"), format!(". $D/setup\n{script}"))?;
        args = given
            .iter()
            .map(|arg| {
                arg.replace("$D", &home.to_string_lossy())
                    .replace("$SHELL_UNDER_TEST", &shell.to_string_lossy())
            })
            .collect();
    }
    let args: Vec<_> = args.iter().map(OsStr::new).collect();
    let spare = zeta_exec::SpareTerminal::open()?;
    let ended = Arc::new(AtomicBool::new(false));
    let mut second = Screen::read(spare.screen.try_clone()?, ended.clone());
    let mut second_keys = spare.keys.try_clone()?;
    let mut shown = Arc::default();
    let ran = zeta_exec::drive_pty_with_args(
        shell.as_os_str(),
        &args,
        home,
        &[
            ("HOME", Some(home.as_os_str())),
            ("ZDOTDIR", None),
            ("D", Some(home.as_os_str())),
            ("T2", Some(spare.path.as_os_str())),
            ("TERM", Some(OsStr::new("dumb"))),
            ("PS1", Some(OsStr::new("> "))),
            ("LC_ALL", Some(OsStr::new("C.UTF-8"))),
        ],
        |output, keys| {
            let mut first = Screen::read(output, ended.clone());
            shown = first.text.clone();
            if case.script.is_none() {
                first.type_line(". $D/setup", keys)?;
            }
            for step in case.steps {
                match step {
                    First(line) => first.type_line(line, keys)?,
                    Second(line) => second.type_line(line, &mut second_keys)?,
                    KeysFirst(text) => first.type_keys(text, keys)?,
                    KeysSecond(text) => second.type_keys(text, &mut second_keys)?,
                    Wait(files) => {
                        for file in *files {
                            until(file, || home.join(file).exists())?;
                        }
                    }
                }
            }
            for text in case.screen {
                until(text, || second.shows(text.as_bytes(), 0))?;
            }
            // Twice, as the first can be answered with a warning about jobs.
            // The shell may have ended already.
            if case.script.is_none() {
                let _ = keys.write_all(b"\rexit 0\rexit 0\r");
            }
            Ok(())
        },
    );
    ended.store(true, Ordering::Relaxed);
    // The copy ends with its terminal.
    drop((spare, second_keys));
    let mut wrong = Vec::new();
    if let Err(error) = ran {
        wrong.push(error.to_string());
    }
    let texts = [("first", Some(case.first)), ("second", Some(case.second))];
    for (name, want) in texts.iter().chain(case.files) {
        let found = fs::read_to_string(home.join(name)).ok();
        // A shell with nothing to say makes no file.
        let found = if texts.iter().any(|(text, _)| text == name) {
            Some(found.unwrap_or_default())
        } else {
            found
        };
        if found.as_deref() != *want && *want != Some("*") {
            let who = if case.differs { "zeta" } else { "zsh" };
            wrong.push(format!("{name}: {found:?}\n  where {who} has: {want:?}"));
        }
    }
    if wrong.is_empty() {
        return Ok(());
    }
    let screen = |text: &Mutex<Vec<u8>>| {
        String::from_utf8_lossy(&text.lock().unwrap())
            .escape_debug()
            .to_string()
    };
    wrong.push(format!("first terminal: {}", screen(&shown)));
    wrong.push(format!("second terminal: {}", screen(&second.text)));
    Err(io::Error::other(wrong.join("\n")))
}
