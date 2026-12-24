// T2000 snapshots recorded with zsh 5.9.3.

#[rustfmt::skip]
const T2000: &[(&[Case], Input)] = &[
    (T2000_EXIT_FILE, Input::File),
    (T2000_EXIT_COMMAND, Input::String),
    (T2000_EXIT_STDIN, Input::Stdin),
    (T2000_EVAL_FILE, Input::File),
    (T2000_EVAL_COMMAND, Input::String),
    (T2000_EVAL_STDIN, Input::Stdin),
    (T2000_SUBSTITUTION_FILE, Input::File),
    (T2000_SUBSTITUTION_COMMAND, Input::String),
    (T2000_SUBSTITUTION_STDIN, Input::Stdin),
    (T2000_NOEXEC_FILE, Input::File),
    (T2000_NOEXEC_COMMAND, Input::String),
    (T2000_NOEXEC_STDIN, Input::Stdin),
];

#[rustfmt::skip]
const T2000_EXIT_FILE: &[Case] = &[
    ("TRAPEXIT() { echo exit:$?; return 0 }\n:\n", 0, "exit:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 0 }\nreturn 5\n", 5, "exit:5\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 0 }\nf() { TRAPEXIT() { echo local:$?; return 5 }; false }; f; echo final:$?\n", 5, "local:1\nexit:5\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 0 }; return 3 }\neval 'f; echo bad'; echo final:$?\n", 0, "local:3\nbad\nfinal:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\n:\n", 0, "exit:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\nreturn 5\n", 5, "exit:5\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\nf() { TRAPEXIT() { echo local:$?; return 5 }; false }; f; echo final:$?\n", 5, "local:1\nexit:5\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 7 }; return 3 }\neval 'f; echo bad'; echo final:$?\n", 7, "local:3\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\n:\n", 0, "exit:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\nreturn 5\n", 5, "exit:5\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\nf() { TRAPEXIT() { echo local:$?; return 5 }; false }; f; echo final:$?\n", 5, "local:1\nexit:5\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 42 }; return 3 }\neval 'f; echo bad'; echo final:$?\n", 42, "local:3\n", ""),
];

#[rustfmt::skip]
const T2000_EXIT_COMMAND: &[Case] = &[
    ("TRAPEXIT() { echo exit:$?; return 0 }\nfalse\n", 1, "exit:1\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 0 }\nexit 6\n", 6, "exit:6\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 0 }; return 3 }\n{ f; echo bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 0, "local:3\nbad\ntry:0:0\nfinal:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\nfalse\n", 7, "exit:1\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\nexit 6\n", 6, "exit:6\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 7 }; return 3 }\n{ f; echo bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 7, "local:3\ntry:1:7\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\nfalse\n", 42, "exit:1\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\nexit 6\n", 6, "exit:6\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 42 }; return 3 }\n{ f; echo bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 42, "local:3\ntry:1:42\n", ""),
];

#[rustfmt::skip]
const T2000_EXIT_STDIN: &[Case] = &[
    ("TRAPEXIT() { echo exit:$?; return 0 }\n(exit 4)\n", 4, "exit:4\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 0 }\nfalse; exit\n", 1, "exit:1\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 0 }; return 3 }\nf; echo final:$?\n", 0, "local:3\nfinal:3\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 0 }; return 3 }\nsetopt continueonerror\nf; echo bad\necho final:$?\n", 0, "local:3\nbad\nfinal:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\n(exit 4)\n", 4, "exit:4\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\nfalse; exit\n", 1, "exit:1\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 7 }; return 3 }\nf; echo final:$?\n", 7, "local:3\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 7 }; return 3 }\nsetopt continueonerror\nf; echo bad\necho final:$?\n", 0, "local:3\nfinal:7\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\n(exit 4)\n", 4, "exit:4\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\nfalse; exit\n", 1, "exit:1\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 42 }; return 3 }\nf; echo final:$?\n", 42, "local:3\n", ""),
    ("f() { TRAPEXIT() { echo local:$?; return 42 }; return 3 }\nsetopt continueonerror\nf; echo bad\necho final:$?\n", 0, "local:3\nfinal:42\n", ""),
];

// These scripts rely on the subshell and parent sharing the value of $$.
#[cfg(any(unix, not(test)))]
#[rustfmt::skip]
const T2000_UNIX: &[(&[Case], Input)] = &[
    (T2000_PARENT_SIGNAL_FILE, Input::File),
    (T2000_EVAL_SUBSHELL_FILE, Input::File),
    (T2000_PARENT_SIGNAL_COMMAND, Input::String),
    (T2000_EVAL_SUBSHELL_COMMAND, Input::String),
    (T2000_PARENT_SIGNAL_STDIN, Input::Stdin),
    (T2000_EVAL_SUBSHELL_STDIN, Input::Stdin),
];

#[cfg(any(unix, not(test)))]
#[rustfmt::skip]
const T2000_PARENT_SIGNAL_FILE: &[Case] = &[
    ("TRAPUSR1() { echo trap:$? }\n(kill -USR1 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 0 }\n(kill -USR1 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\n(kill -USR1 $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' USR1\n(kill -USR1 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' USR1\n(kill -USR1 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' USR1\n(kill -USR1 $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("TRAPUSR2() { echo trap:$? }\n(kill -USR2 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR2() { echo trap:$?; return 0 }\n(kill -USR2 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR2() { echo trap:$?; return 7 }\n(kill -USR2 $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' USR2\n(kill -USR2 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' USR2\n(kill -USR2 $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' USR2\n(kill -USR2 $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("TRAPTERM() { echo trap:$? }\n(kill -TERM $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 0 }\n(kill -TERM $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\n(kill -TERM $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' TERM\n(kill -TERM $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' TERM\n(kill -TERM $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' TERM\n(kill -TERM $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("TRAPINT() { echo trap:$? }\n(kill -INT $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 0 }\n(kill -INT $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\n(kill -INT $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' INT\n(kill -INT $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' INT\n(kill -INT $$; echo child:$?)\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' INT\n(kill -INT $$; echo child:$?)\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
];

#[cfg(any(unix, not(test)))]
#[rustfmt::skip]
const T2000_PARENT_SIGNAL_COMMAND: &[Case] = &[
    ("TRAPUSR1() { echo trap:$? }\n(kill -USR1 $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 0 }\n(kill -USR1 $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\n(kill -USR1 $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
    ("trap 'echo trap:$?' USR1\n(kill -USR1 $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("trap 'echo trap:$?; return 0' USR1\n(kill -USR1 $$; exit 4)\necho final:$?\n", 0, "trap:4\n", ""),
    ("trap 'echo trap:$?; return 7' USR1\n(kill -USR1 $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
    ("TRAPUSR2() { echo trap:$? }\n(kill -USR2 $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPUSR2() { echo trap:$?; return 0 }\n(kill -USR2 $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPUSR2() { echo trap:$?; return 7 }\n(kill -USR2 $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
    ("trap 'echo trap:$?' USR2\n(kill -USR2 $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("trap 'echo trap:$?; return 0' USR2\n(kill -USR2 $$; exit 4)\necho final:$?\n", 0, "trap:4\n", ""),
    ("trap 'echo trap:$?; return 7' USR2\n(kill -USR2 $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
    ("TRAPTERM() { echo trap:$? }\n(kill -TERM $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPTERM() { echo trap:$?; return 0 }\n(kill -TERM $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\n(kill -TERM $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
    ("trap 'echo trap:$?' TERM\n(kill -TERM $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("trap 'echo trap:$?; return 0' TERM\n(kill -TERM $$; exit 4)\necho final:$?\n", 0, "trap:4\n", ""),
    ("trap 'echo trap:$?; return 7' TERM\n(kill -TERM $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
    ("TRAPINT() { echo trap:$? }\n(kill -INT $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPINT() { echo trap:$?; return 0 }\n(kill -INT $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\n(kill -INT $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
    ("trap 'echo trap:$?' INT\n(kill -INT $$; exit 4)\necho final:$?\n", 0, "trap:4\nfinal:4\n", ""),
    ("trap 'echo trap:$?; return 0' INT\n(kill -INT $$; exit 4)\necho final:$?\n", 0, "trap:4\n", ""),
    ("trap 'echo trap:$?; return 7' INT\n(kill -INT $$; exit 4)\necho final:$?\n", 7, "trap:4\n", ""),
];

#[cfg(any(unix, not(test)))]
#[rustfmt::skip]
const T2000_PARENT_SIGNAL_STDIN: &[Case] = &[
    ("TRAPUSR1() { echo trap:$? }\n((1)); ( (kill -USR1 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 0 }\n((1)); ( (kill -USR1 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\n((1)); ( (kill -USR1 $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' USR1\n((1)); ( (kill -USR1 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' USR1\n((1)); ( (kill -USR1 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' USR1\n((1)); ( (kill -USR1 $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("TRAPUSR2() { echo trap:$? }\n((1)); ( (kill -USR2 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR2() { echo trap:$?; return 0 }\n((1)); ( (kill -USR2 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPUSR2() { echo trap:$?; return 7 }\n((1)); ( (kill -USR2 $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' USR2\n((1)); ( (kill -USR2 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' USR2\n((1)); ( (kill -USR2 $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' USR2\n((1)); ( (kill -USR2 $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("TRAPTERM() { echo trap:$? }\n((1)); ( (kill -TERM $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 0 }\n((1)); ( (kill -TERM $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\n((1)); ( (kill -TERM $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' TERM\n((1)); ( (kill -TERM $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' TERM\n((1)); ( (kill -TERM $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' TERM\n((1)); ( (kill -TERM $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("TRAPINT() { echo trap:$? }\n((1)); ( (kill -INT $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 0 }\n((1)); ( (kill -INT $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\n((1)); ( (kill -INT $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?' INT\n((1)); ( (kill -INT $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\nfinal:0\n", ""),
    ("trap 'echo trap:$?; return 0' INT\n((1)); ( (kill -INT $$); echo child:$? )\necho final:$?\n", 0, "child:0\ntrap:0\n", ""),
    ("trap 'echo trap:$?; return 7' INT\n((1)); ( (kill -INT $$); echo child:$? )\necho final:$?\n", 7, "child:0\ntrap:0\n", ""),
];

#[rustfmt::skip]
const T2000_EVAL_FILE: &[Case] = &[
    ("TRAPUSR1() { echo trap:$?; return 7 }\neval 'kill -USR1 $$; echo eval-bad'; echo final:$?\n", 1, "trap:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\n{ eval 'kill -USR1 $$; echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 1, "trap:0\ntry:0:1\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\nsetopt continueonerror\neval 'eval '\"'\"'kill -USR1 $$'\"'\"'; echo eval-bad'\necho final:$?\n", 0, "trap:0\nfinal:1\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\neval 'kill -TERM $$; echo eval-bad'; echo final:$?\n", 1, "trap:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\n{ eval 'kill -TERM $$; echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 1, "trap:0\ntry:0:1\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\nsetopt continueonerror\neval 'eval '\"'\"'kill -TERM $$'\"'\"'; echo eval-bad'\necho final:$?\n", 0, "trap:0\nfinal:1\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\neval 'kill -INT $$; echo eval-bad'; echo final:$?\n", 7, "trap:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\n{ eval 'kill -INT $$; echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 7, "trap:0\ntry:0:7\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\nsetopt continueonerror\neval 'eval '\"'\"'kill -INT $$'\"'\"'; echo eval-bad'\necho final:$?\n", 7, "trap:0\n", ""),
];

#[rustfmt::skip]
const T2000_EVAL_COMMAND: &[Case] = &[
    ("TRAPUSR1() { echo trap:$?; return 7 }\nsetopt continueonerror\neval 'kill -USR1 $$; echo eval-bad'\necho final:$?\n", 1, "trap:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\nf() { eval 'eval '\"'\"'kill -USR1 $$'\"'\"'; echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 0, "trap:0\nfinal:1\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\nsetopt continueonerror\neval 'kill -TERM $$; echo eval-bad'\necho final:$?\n", 1, "trap:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\nf() { eval 'eval '\"'\"'kill -TERM $$'\"'\"'; echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 0, "trap:0\nfinal:1\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\nsetopt continueonerror\neval 'kill -INT $$; echo eval-bad'\necho final:$?\n", 7, "trap:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\nf() { eval 'eval '\"'\"'kill -INT $$'\"'\"'; echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 7, "trap:0\n", ""),
];

#[rustfmt::skip]
const T2000_EVAL_STDIN: &[Case] = &[
    ("TRAPUSR1() { echo trap:$?; return 7 }\nf() { eval 'kill -USR1 $$; echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 0, "trap:0\nfinal:1\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\neval 'eval '\"'\"'kill -USR1 $$'\"'\"'; echo eval-bad'; echo final:$?\n", 1, "trap:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\n{ eval 'eval '\"'\"'kill -USR1 $$'\"'\"'; echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 1, "trap:0\ntry:0:1\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\nf() { eval 'kill -TERM $$; echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 0, "trap:0\nfinal:1\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\neval 'eval '\"'\"'kill -TERM $$'\"'\"'; echo eval-bad'; echo final:$?\n", 1, "trap:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\n{ eval 'eval '\"'\"'kill -TERM $$'\"'\"'; echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 1, "trap:0\ntry:0:1\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\nf() { eval 'kill -INT $$; echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 7, "trap:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\neval 'eval '\"'\"'kill -INT $$'\"'\"'; echo eval-bad'; echo final:$?\n", 7, "trap:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\n{ eval 'eval '\"'\"'kill -INT $$'\"'\"'; echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 7, "trap:0\ntry:0:7\n", ""),
];

#[rustfmt::skip]
const T2000_SUBSTITUTION_FILE: &[Case] = &[
    ("echo before\necho $(if\n:)\necho after\n", 1, "before\n", "s:3: parse error near `:'\ns:2: parse error in command substitution\n"),
    ("echo before\nfalse && echo $(if\n:)\necho after\n", 0, "before\nafter\n", ""),
    ("echo before\necho \"$(if\ntrue)\" || echo fallback\necho after\n", 1, "before\n", "s:3: parse error near `true'\ns:2: parse error in command substitution\n"),
    ("echo before\nv=`if\n:`\necho after\n", 1, "before\n", "s:3: parse error near `:'\ns:2: parse error in command substitution\n"),
    ("echo before\necho \"`if\nfalse`\"\necho after\n", 1, "before\n", "s:3: parse error near `false'\ns:2: parse error in command substitution\n"),
    ("echo before\nfalse && echo \"`if\nfalse`\"\necho after\n", 0, "before\nafter\n", ""),
    ("false\necho $(if\n:) || echo fallback\necho after\n", 1, "", "s:3: parse error near `:'\ns:2: parse error in command substitution\n"),
    ("false\nv=\"$(if\ntrue)\"\necho after\n", 1, "", "s:3: parse error near `true'\ns:2: parse error in command substitution\n"),
    ("false\necho `if\n:`\necho after\n", 1, "", "s:3: parse error near `:'\ns:2: parse error in command substitution\n"),
    ("false\nfalse && echo `if\n:`\necho after\n", 0, "after\n", ""),
    ("false\necho \"`if\nfalse`\" || echo fallback\necho after\n", 1, "", "s:3: parse error near `false'\ns:2: parse error in command substitution\n"),
    ("setopt continueonerror\nv=$(if\n:)\necho after\n", 0, "after\n", "s:3: parse error near `:'\ns:2: parse error in command substitution\n"),
    ("setopt continueonerror\necho \"$(if\ntrue)\"\necho after\n", 0, "after\n", "s:3: parse error near `true'\ns:2: parse error in command substitution\n"),
    ("setopt continueonerror\nfalse && echo \"$(if\ntrue)\"\necho after\n", 0, "after\n", ""),
    ("setopt continueonerror\necho `if\n:` || echo fallback\necho after\n", 0, "after\n", "s:3: parse error near `:'\ns:2: parse error in command substitution\n"),
    ("setopt continueonerror\nv=\"`if\nfalse`\"\necho after\n", 0, "after\n", "s:3: parse error near `false'\ns:2: parse error in command substitution\n"),
];

#[rustfmt::skip]
const T2000_SUBSTITUTION_COMMAND: &[Case] = &[
    ("echo before\nv=$(if\n:)\necho after\n", 1, "before\n", "zsh:3: parse error near `:'\nzsh:2: parse error in command substitution\n"),
    ("echo before\necho \"$(if\ntrue)\"\necho after\n", 1, "before\n", "zsh:3: parse error near `true'\nzsh:2: parse error in command substitution\n"),
    ("echo before\nfalse && echo \"$(if\ntrue)\"\necho after\n", 0, "before\nafter\n", ""),
    ("echo before\necho `if\n:` || echo fallback\necho after\n", 1, "before\n", "zsh:3: parse error near `:'\nzsh:2: parse error in command substitution\n"),
    ("echo before\nv=\"`if\nfalse`\"\necho after\n", 1, "before\n", "zsh:3: parse error near `false'\nzsh:2: parse error in command substitution\n"),
    ("false\necho $(if\n:)\necho after\n", 1, "", "zsh:3: parse error near `:'\nzsh:2: parse error in command substitution\n"),
    ("false\nfalse && echo $(if\n:)\necho after\n", 0, "after\n", ""),
    ("false\necho \"$(if\ntrue)\" || echo fallback\necho after\n", 1, "", "zsh:3: parse error near `true'\nzsh:2: parse error in command substitution\n"),
    ("false\nv=`if\n:`\necho after\n", 1, "", "zsh:3: parse error near `:'\nzsh:2: parse error in command substitution\n"),
    ("false\necho \"`if\nfalse`\"\necho after\n", 1, "", "zsh:3: parse error near `false'\nzsh:2: parse error in command substitution\n"),
    ("false\nfalse && echo \"`if\nfalse`\"\necho after\n", 0, "after\n", ""),
    ("setopt continueonerror\necho $(if\n:) || echo fallback\necho after\n", 1, "", "zsh:3: parse error near `:'\nzsh:2: parse error in command substitution\n"),
    ("setopt continueonerror\nv=\"$(if\ntrue)\"\necho after\n", 1, "", "zsh:3: parse error near `true'\nzsh:2: parse error in command substitution\n"),
    ("setopt continueonerror\necho `if\n:`\necho after\n", 1, "", "zsh:3: parse error near `:'\nzsh:2: parse error in command substitution\n"),
    ("setopt continueonerror\nfalse && echo `if\n:`\necho after\n", 0, "after\n", ""),
    ("setopt continueonerror\necho \"`if\nfalse`\" || echo fallback\necho after\n", 1, "", "zsh:3: parse error near `false'\nzsh:2: parse error in command substitution\n"),
];

#[rustfmt::skip]
const T2000_SUBSTITUTION_STDIN: &[Case] = &[
    ("echo before\necho $(if\n:) || echo fallback\necho after\n", 1, "before\n", "zsh: parse error near `:'\nzsh: parse error in command substitution\n"),
    ("echo before\nv=\"$(if\ntrue)\"\necho after\n", 1, "before\n", "zsh: parse error near `true'\nzsh: parse error in command substitution\n"),
    ("echo before\necho `if\n:`\necho after\n", 1, "before\n", "zsh: parse error near `:'\nzsh: parse error in command substitution\n"),
    ("echo before\nfalse && echo `if\n:`\necho after\n", 0, "before\nafter\n", ""),
    ("echo before\necho \"`if\nfalse`\" || echo fallback\necho after\n", 1, "before\n", "zsh: parse error near `false'\nzsh: parse error in command substitution\n"),
    ("false\nv=$(if\n:)\necho after\n", 1, "", "zsh: parse error near `:'\nzsh: parse error in command substitution\n"),
    ("false\necho \"$(if\ntrue)\"\necho after\n", 1, "", "zsh: parse error near `true'\nzsh: parse error in command substitution\n"),
    ("false\nfalse && echo \"$(if\ntrue)\"\necho after\n", 0, "after\n", ""),
    ("false\necho `if\n:` || echo fallback\necho after\n", 1, "", "zsh: parse error near `:'\nzsh: parse error in command substitution\n"),
    ("false\nv=\"`if\nfalse`\"\necho after\n", 1, "", "zsh: parse error near `false'\nzsh: parse error in command substitution\n"),
    ("setopt continueonerror\necho $(if\n:)\necho after\n", 0, "after\n", "zsh: parse error near `:'\nzsh: parse error in command substitution\n"),
    ("setopt continueonerror\nfalse && echo $(if\n:)\necho after\n", 0, "after\n", ""),
    ("setopt continueonerror\necho \"$(if\ntrue)\" || echo fallback\necho after\n", 0, "after\n", "zsh: parse error near `true'\nzsh: parse error in command substitution\n"),
    ("setopt continueonerror\nv=`if\n:`\necho after\n", 0, "after\n", "zsh: parse error near `:'\nzsh: parse error in command substitution\n"),
    ("setopt continueonerror\necho \"`if\nfalse`\"\necho after\n", 0, "after\n", "zsh: parse error near `false'\nzsh: parse error in command substitution\n"),
    ("setopt continueonerror\nfalse && echo \"`if\nfalse`\"\necho after\n", 0, "after\n", ""),
];

#[rustfmt::skip]
const T2000_NOEXEC_FILE: &[Case] = &[
    ("setopt noexec\necho ${(X)y@}\n:\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho pre${(X)y@}post\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\n! : ${(X)y@}\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho ${y!}\n:\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho pre${y!}post\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\n! : ${y!}\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho ${(U)name@}\n:\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho pre${(U)name@}post\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\n! : ${(U)name@}\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho ${(z)array!}\n:\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho pre${(z)array!}post\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\n! : ${(z)array!}\n", 1, "", "s:2: bad substitution\n"),
    ("setopt noexec\necho ${(X)name?message}\n:\n", 0, "", ""),
    ("setopt noexec\necho pre${(X)name?message}post\n", 0, "", ""),
    ("setopt noexec\n! : ${(X)name?message}\n", 1, "", ""),
    ("setopt noexec\necho ${(?)y}\n:\n", 1, "", "s:2: error in flags near position 4 in '${(?)y}'\n"),
    ("setopt noexec\necho pre${(?)y}post\n", 1, "", "s:2: error in flags near position 4 in '${(?)y}post'\n"),
    ("setopt noexec\n! : ${(?)y}\n", 1, "", "s:2: error in flags near position 4 in '${(?)y}'\n"),
    ("setopt noexec\necho ${(U?)abc}\n:\n", 1, "", "s:2: error in flags near position 5 in '${(U?)abc}'\n"),
    ("setopt noexec\necho pre${(U?)abc}post\n", 1, "", "s:2: error in flags near position 5 in '${(U?)abc}post'\n"),
    ("setopt noexec\n! : ${(U?)abc}\n", 1, "", "s:2: error in flags near position 5 in '${(U?)abc}'\n"),
    ("setopt noexec\necho ${(X)y+value}\n:\n", 0, "", ""),
    ("setopt noexec\necho pre${(X)y+value}post\n", 0, "", ""),
    ("setopt noexec\n! : ${(X)y+value}\n", 1, "", ""),
    ("setopt noexec\necho ${(X)y=alt}\n:\n", 0, "", ""),
    ("setopt noexec\necho pre${(X)y=alt}post\n", 0, "", ""),
    ("setopt noexec\n! : ${(X)y=alt}\n", 1, "", ""),
    ("setopt noexec\necho ${(X)@}\n:\n", 0, "", ""),
    ("setopt noexec\necho pre${(X)@}post\n", 0, "", ""),
    ("setopt noexec\n! : ${(X)@}\n", 1, "", ""),
    ("setopt noexec\necho ${(q+)y}\n:\n", 0, "", ""),
    ("setopt noexec\necho pre${(q+)y}post\n", 0, "", ""),
    ("setopt noexec\n! : ${(q+)y}\n", 1, "", ""),
    ("setopt noexec\necho ${unset_var?ignored}\n:\n", 0, "", ""),
    ("setopt noexec\necho pre${unset_var?ignored}post\n", 0, "", ""),
    ("setopt noexec\n! : ${unset_var?ignored}\n", 1, "", ""),
    ("print -r -- 'setopt noexec\nfi' > fixture\n. ./fixture\necho after\n", 126, "", "./fixture:2: parse error near `fi'\n"),
    ("print -r -- 'setopt noexec\nfi' > fixture\n! . ./fixture\necho after\n", 0, "", "./fixture:2: parse error near `fi'\n"),
    ("print -r -- 'setopt noexec\necho ${(X)y@}' > fixture\n. ./fixture || echo failed\n", 126, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\necho ${(U)sample!}' > fixture\n. ./fixture; echo after\n", 126, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\n! :' > fixture\n. ./fixture\necho after\n", 1, "", ""),
    ("print -r -- 'setopt noexec\n! :' > fixture\n! . ./fixture\necho after\n", 0, "", ""),
    ("print -r -- 'setopt noexec\n:' > fixture\n. ./fixture || echo failed\n", 0, "", ""),
    ("print -r -- 'setopt noexec\necho ${(?)y}' > fixture\n. ./fixture; echo after\n", 126, "", "./fixture:2: error in flags near position 4 in '${(?)y}'\n"),
    ("setopt noexec\n. ./missing\n", 0, "", ""),
    ("setopt noexec\n! :; . ./missing\n", 1, "", ""),
];

#[rustfmt::skip]
const T2000_NOEXEC_COMMAND: &[Case] = &[
    ("setopt noexec\necho \"${(X)y@}\"\n", 1, "", "zsh:2: bad substitution\n"),
    ("setopt noexec\necho \\${(X)y@}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(X)y@}\n", 0, "", ""),
    ("setopt noexec\necho \"${y!}\"\n", 1, "", "zsh:2: bad substitution\n"),
    ("setopt noexec\necho \\${y!}\n", 0, "", ""),
    ("setopt noexec\n: || : ${y!}\n", 0, "", ""),
    ("setopt noexec\necho \"${(U)name@}\"\n", 1, "", "zsh:2: bad substitution\n"),
    ("setopt noexec\necho \\${(U)name@}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(U)name@}\n", 0, "", ""),
    ("setopt noexec\necho \"${(z)array!}\"\n", 1, "", "zsh:2: bad substitution\n"),
    ("setopt noexec\necho \\${(z)array!}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(z)array!}\n", 0, "", ""),
    ("setopt noexec\necho \"${(X)name?message}\"\n", 0, "", ""),
    ("setopt noexec\necho \\${(X)name?message}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(X)name?message}\n", 0, "", ""),
    ("setopt noexec\necho \"${(?)y}\"\n", 1, "", "zsh:2: error in flags near position 4 in '${(?)y}\"'\n"),
    ("setopt noexec\necho \\${(?)y}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(?)y}\n", 0, "", ""),
    ("setopt noexec\necho \"${(U?)abc}\"\n", 1, "", "zsh:2: error in flags near position 5 in '${(U?)abc}\"'\n"),
    ("setopt noexec\necho \\${(U?)abc}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(U?)abc}\n", 0, "", ""),
    ("setopt noexec\necho \"${(X)y+value}\"\n", 0, "", ""),
    ("setopt noexec\necho \\${(X)y+value}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(X)y+value}\n", 0, "", ""),
    ("setopt noexec\necho \"${(X)y=alt}\"\n", 0, "", ""),
    ("setopt noexec\necho \\${(X)y=alt}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(X)y=alt}\n", 0, "", ""),
    ("setopt noexec\necho \"${(X)@}\"\n", 0, "", ""),
    ("setopt noexec\necho \\${(X)@}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(X)@}\n", 0, "", ""),
    ("setopt noexec\necho \"${(q+)y}\"\n", 0, "", ""),
    ("setopt noexec\necho \\${(q+)y}\n", 0, "", ""),
    ("setopt noexec\n: || : ${(q+)y}\n", 0, "", ""),
    ("setopt noexec\necho \"${unset_var?ignored}\"\n", 0, "", ""),
    ("setopt noexec\necho \\${unset_var?ignored}\n", 0, "", ""),
    ("setopt noexec\n: || : ${unset_var?ignored}\n", 0, "", ""),
    ("print -r -- 'setopt noexec\nfi' > fixture\n. ./fixture; echo after\n", 126, "", "./fixture:2: parse error near `fi'\n"),
    ("print -r -- 'setopt noexec\necho ${(X)y@}' > fixture\n. ./fixture\necho after\n", 126, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\necho ${(X)y@}' > fixture\n! . ./fixture\necho after\n", 0, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\necho ${(U)sample!}' > fixture\n. ./fixture || echo failed\n", 126, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\n! :' > fixture\n. ./fixture; echo after\n", 1, "", ""),
    ("print -r -- 'setopt noexec\n:' > fixture\n. ./fixture\necho after\n", 0, "", ""),
    ("print -r -- 'setopt noexec\n:' > fixture\n! . ./fixture\necho after\n", 1, "", ""),
    ("print -r -- 'setopt noexec\necho ${(?)y}' > fixture\n. ./fixture || echo failed\n", 126, "", "./fixture:2: error in flags near position 4 in '${(?)y}'\n"),
    ("setopt noexec\nsource ./missing\n", 0, "", ""),
];

#[rustfmt::skip]
const T2000_NOEXEC_STDIN: &[Case] = &[
    ("setopt noexec\necho '${(X)y@}'\n", 0, "", ""),
    ("setopt noexec\n: >${(X)y@}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\n: && : ${(X)y@}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\necho '${y!}'\n", 0, "", ""),
    ("setopt noexec\n: >${y!}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\n: && : ${y!}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\necho '${(U)name@}'\n", 0, "", ""),
    ("setopt noexec\n: >${(U)name@}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\n: && : ${(U)name@}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\necho '${(z)array!}'\n", 0, "", ""),
    ("setopt noexec\n: >${(z)array!}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\n: && : ${(z)array!}\n", 1, "", "zsh: bad substitution\n"),
    ("setopt noexec\necho '${(X)name?message}'\n", 0, "", ""),
    ("setopt noexec\n: >${(X)name?message}\n", 0, "", ""),
    ("setopt noexec\n: && : ${(X)name?message}\n", 0, "", ""),
    ("setopt noexec\necho '${(?)y}'\n", 0, "", ""),
    ("setopt noexec\n: >${(?)y}\n", 1, "", "zsh: error in flags near position 4 in '${(?)y}'\n"),
    ("setopt noexec\n: && : ${(?)y}\n", 1, "", "zsh: error in flags near position 4 in '${(?)y}'\n"),
    ("setopt noexec\necho '${(U?)abc}'\n", 0, "", ""),
    ("setopt noexec\n: >${(U?)abc}\n", 1, "", "zsh: error in flags near position 5 in '${(U?)abc}'\n"),
    ("setopt noexec\n: && : ${(U?)abc}\n", 1, "", "zsh: error in flags near position 5 in '${(U?)abc}'\n"),
    ("setopt noexec\necho '${(X)y+value}'\n", 0, "", ""),
    ("setopt noexec\n: >${(X)y+value}\n", 0, "", ""),
    ("setopt noexec\n: && : ${(X)y+value}\n", 0, "", ""),
    ("setopt noexec\necho '${(X)y=alt}'\n", 0, "", ""),
    ("setopt noexec\n: >${(X)y=alt}\n", 0, "", ""),
    ("setopt noexec\n: && : ${(X)y=alt}\n", 0, "", ""),
    ("setopt noexec\necho '${(X)@}'\n", 0, "", ""),
    ("setopt noexec\n: >${(X)@}\n", 0, "", ""),
    ("setopt noexec\n: && : ${(X)@}\n", 0, "", ""),
    ("setopt noexec\necho '${(q+)y}'\n", 0, "", ""),
    ("setopt noexec\n: >${(q+)y}\n", 0, "", ""),
    ("setopt noexec\n: && : ${(q+)y}\n", 0, "", ""),
    ("setopt noexec\necho '${unset_var?ignored}'\n", 0, "", ""),
    ("setopt noexec\n: >${unset_var?ignored}\n", 0, "", ""),
    ("setopt noexec\n: && : ${unset_var?ignored}\n", 0, "", ""),
    ("print -r -- 'setopt noexec\nfi' > fixture\n. ./fixture || echo failed\n", 126, "", "./fixture:2: parse error near `fi'\n"),
    ("print -r -- 'setopt noexec\necho ${(X)y@}' > fixture\n. ./fixture; echo after\n", 126, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\necho ${(U)sample!}' > fixture\n. ./fixture\necho after\n", 126, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\necho ${(U)sample!}' > fixture\n! . ./fixture\necho after\n", 0, "", "./fixture:2: bad substitution\n"),
    ("print -r -- 'setopt noexec\n! :' > fixture\n. ./fixture || echo failed\n", 1, "", ""),
    ("print -r -- 'setopt noexec\n:' > fixture\n. ./fixture; echo after\n", 0, "", ""),
    ("print -r -- 'setopt noexec\necho ${(?)y}' > fixture\n. ./fixture\necho after\n", 126, "", "./fixture:2: error in flags near position 4 in '${(?)y}'\n"),
    ("print -r -- 'setopt noexec\necho ${(?)y}' > fixture\n! . ./fixture\necho after\n", 0, "", "./fixture:2: error in flags near position 4 in '${(?)y}'\n"),
    ("setopt noexec\n! . ./missing\n", 1, "", ""),
];

// Zeta still runs the child TRAPEXIT function. See the T2000 gap.
#[cfg(not(test))]
#[rustfmt::skip]
const T2000_NESTED_EXIT: &[Case] = &[
    ("TRAPEXIT() { echo exit:$?; return 0 }\n(TRAPEXIT() { echo child:$?; return 9 }; false); echo final:$?\n", 0, "final:1\nexit:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 7 }\n(TRAPEXIT() { echo child:$?; return 9 }; false); echo final:$?\n", 7, "final:1\nexit:0\n", ""),
    ("TRAPEXIT() { echo exit:$?; return 42 }\n(TRAPEXIT() { echo child:$?; return 9 }; false); echo final:$?\n", 42, "final:1\nexit:0\n", ""),
];

#[cfg(any(unix, not(test)))]
#[rustfmt::skip]
const T2000_EVAL_SUBSHELL_FILE: &[Case] = &[
    ("TRAPUSR1() { echo trap:$?; return 7 }\nf() { eval '(kill -USR1 $$); echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 0, "trap:0\nfinal:7\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\nf() { eval '(kill -TERM $$); echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 0, "trap:0\nfinal:7\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\nf() { eval '(kill -INT $$); echo eval-bad'; echo inner-bad }; f; echo final:$?\n", 7, "trap:0\n", ""),
];

#[cfg(any(unix, not(test)))]
#[rustfmt::skip]
const T2000_EVAL_SUBSHELL_COMMAND: &[Case] = &[
    ("TRAPUSR1() { echo trap:$?; return 7 }\neval '(kill -USR1 $$); echo eval-bad'; echo final:$?\n", 7, "trap:0\n", ""),
    ("TRAPUSR1() { echo trap:$?; return 7 }\n{ eval '(kill -USR1 $$); echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 7, "trap:0\ntry:0:7\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\neval '(kill -TERM $$); echo eval-bad'; echo final:$?\n", 7, "trap:0\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\n{ eval '(kill -TERM $$); echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 7, "trap:0\ntry:0:7\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\neval '(kill -INT $$); echo eval-bad'; echo final:$?\n", 7, "trap:0\n", ""),
    ("TRAPINT() { echo trap:$?; return 7 }\n{ eval '(kill -INT $$); echo eval-bad'; echo inner-bad } always { echo try:$TRY_BLOCK_ERROR:$?; TRY_BLOCK_ERROR=0 }; echo final:$?\n", 7, "trap:0\ntry:0:7\n", ""),
];

#[cfg(any(unix, not(test)))]
#[rustfmt::skip]
const T2000_EVAL_SUBSHELL_STDIN: &[Case] = &[
    ("TRAPUSR1() { echo trap:$?; return 7 }\nsetopt continueonerror\neval '(kill -USR1 $$); echo eval-bad'\necho final:$?\n", 0, "trap:0\nfinal:7\n", ""),
    ("TRAPTERM() { echo trap:$?; return 7 }\nsetopt continueonerror\neval '(kill -TERM $$); echo eval-bad'\necho final:$?\n", 0, "trap:0\nfinal:7\n", ""),
];
