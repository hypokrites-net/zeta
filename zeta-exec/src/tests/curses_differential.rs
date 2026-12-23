//! Shell observations from the zsh 5.9.999.3-test fork, with an 80x24
//! xterm and a UTF-8 locale. Descriptor 4 carries the terminal render stream.
use crate::tests::tempfile;
use crate::{Descriptors, new_runtime, platform, run};
use std::{
    io::{Read, Seek, Write},
    sync::Arc,
};
use tempfile::tempdir;

type Case = (&'static str, &'static [u8], i32, &'static str, &'static str);

const RAW: &[Case] = &[
    (
        "zcurses",
        b"",
        1,
        "",
        "zsh:zcurses:1: not enough arguments\n",
    ),
    (
        "zcurses --",
        b"",
        1,
        "",
        "zsh:zcurses:1: not enough arguments\n",
    ),
    ("zcurses -x", b"", 1, "", "zsh:zcurses:1: bad option: -x\n"),
    (
        "zcurses wat",
        b"",
        1,
        "",
        "zsh:zcurses:1: unknown subcommand: wat\n",
    ),
    (
        "zcurses refresh",
        b"",
        1,
        "",
        "zsh:zcurses:1: command `refresh' can't be used before `zcurses init'\n",
    ),
    ("zcurses end", b"", 0, "", ""),
    (
        "zcurses move",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: move\n",
    ),
    (
        "zcurses move stdscr 0 0",
        b"",
        1,
        "",
        "zsh:zcurses:1: command `move' can't be used before `zcurses init'\n",
    ),
    (
        "zcurses addwin",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: addwin\n",
    ),
    (
        "zcurses init extra",
        b"",
        1,
        "",
        "zsh:zcurses:1: too many arguments for subcommand: init\n",
    ),
    (
        "zcurses mouse",
        b"",
        1,
        "",
        "zsh:zcurses:1: command `mouse' can't be used before `zcurses init'\n",
    ),
    (
        "print -r -- ${+zcurses_attrs} ${+ZCURSES_ATTRS} ${+zcurses_windows} ${+ZCURSES_WINDOWS}; print -r -- $zcurses_attrs",
        b"",
        0,
        "1 0 1 0\nblink bold dim reverse standout underline\n",
        "",
    ),
    (
        "print -r -- ${+zcurses_colors} ${+zcurses_color_pairs} ${+ZCURSES_COLORS} ${+ZCURSES_COLOR_PAIRS}",
        b"",
        0,
        "1 0 1 1\n",
        "",
    ),
    (
        "zcurses init >&4; print -r -- $zcurses_windows; zcurses end >&4",
        b"",
        0,
        "stdscr\n",
        "",
    ),
    (
        "print -r -- $zcurses_colors; print -r -- $zcurses_keycodes; print -r -- $ZCURSES_COLORS $ZCURSES_COLOR_PAIRS",
        b"",
        0,
        "black red green yellow blue magenta cyan white default\nBREAK SRESET RESET DOWN UP LEFT RIGHT HOME BACKSPACE F0 DL IL DC IC EIC CLEAR EOS EOL SF SR NPAGE PPAGE STAB CTAB CATAB ENTER PRINT LL A1 A3 B2 C1 C3 BTAB BEG CANCEL CLOSE COMMAND COPY CREATE END EXIT FIND HELP MARK MESSAGE MOVE NEXT OPEN OPTIONS PREVIOUS REDO REFERENCE REFRESH REPLACE RESTART RESUME SAVE SBEG SCANCEL SCOMMAND SCOPY SCREATE SDC SDL SELECT SEND SEOL SEXIT SFIND SHELP SHOME SIC SLEFT SMESSAGE SMOVE SNEXT SOPTIONS SPREVIOUS SPRINT SREDO SREPLACE SRIGHT SRSUME SSAVE SSUSPEND SUNDO SUSPEND UNDO MOUSE RESIZE\n0 0\n",
        "",
    ),
    (
        "zcurses +x",
        b"",
        1,
        "",
        "zsh:zcurses:1: unknown subcommand: +x\n",
    ),
    (
        "zcurses -",
        b"",
        1,
        "",
        "zsh:zcurses:1: not enough arguments\n",
    ),
    (
        "zcurses +",
        b"",
        1,
        "",
        "zsh:zcurses:1: unknown subcommand: +\n",
    ),
    (
        "zcurses +abc",
        b"",
        1,
        "",
        "zsh:zcurses:1: unknown subcommand: +abc\n",
    ),
    (
        "zcurses -- -bad",
        b"",
        1,
        "",
        "zsh:zcurses:1: unknown subcommand: -bad\n",
    ),
    (
        "zcurses -- --",
        b"",
        1,
        "",
        "zsh:zcurses:1: unknown subcommand: --\n",
    ),
];

const INIT: &[Case] = &[
    ("zcurses init >&4", b"", 0, "", ""),
    ("zcurses end >&4; zcurses end >&4", b"", 0, "", ""),
    (
        "zcurses end >&4; zcurses refresh >&4",
        b"",
        1,
        "",
        "zsh:zcurses:1: command `refresh' can't be used before `zcurses init'\n",
    ),
    (
        "zcurses end extra >&4",
        b"",
        1,
        "",
        "zsh:zcurses:1: too many arguments for subcommand: end\n",
    ),
    ("zcurses refresh >&4", b"", 0, "", ""),
    ("zcurses refresh stdscr >&4", b"", 0, "", ""),
    (
        "zcurses refresh bogus >&4",
        b"",
        1,
        "",
        "zsh:zcurses:1: window undefined: bogus\n",
    ),
    (
        "zcurses touch",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: touch\n",
    ),
    ("zcurses touch stdscr stdscr", b"", 0, "", ""),
    (
        "zcurses touch stdscr bogus",
        b"",
        1,
        "",
        "zsh:zcurses:1: window undefined: bogus\n",
    ),
    (
        "zcurses addwin a 2 3 1 2; print -r -- $zcurses_windows",
        b"",
        0,
        "stdscr a\n",
        "",
    ),
    (
        "zcurses addwin a 2 3 1 2; zcurses addwin a 2 3 1 2",
        b"",
        1,
        "",
        "zsh:zcurses:1: window already defined: a\n",
    ),
    (
        "zcurses addwin '' 2 3 1 2",
        b"",
        1,
        "",
        "zsh:zcurses:1: window name invalid: \n",
    ),
    ("zcurses addwin a x 3 1 2", b"", 0, "", ""),
    (
        "zcurses addwin a 2 3 -1 2",
        b"",
        1,
        "",
        "zsh:zcurses:1: failed to create window `a'\n",
    ),
    ("zcurses addwin a 3 3 23 79", b"", 0, "", ""),
    (
        "zcurses addwin a 3 3 0 0 bogus",
        b"",
        1,
        "",
        "zsh:zcurses:1: window undefined: bogus\n",
    ),
    (
        "zcurses addwin a 3 3 0",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: addwin\n",
    ),
    (
        "zcurses addwin a 7 9 2 3; zcurses addwin b 4 5 3 4 a; zcurses addwin c 0 0 4 5 b; zcurses position c p; print -r -- $p",
        b"",
        0,
        "0 0 4 5 3 4\n",
        "",
    ),
    (
        "zcurses addwin a 3 3 1 1; zcurses addwin b 3 3 2 2 a",
        b"",
        1,
        "",
        "zsh:zcurses:1: failed to create window `b'\n",
    ),
    (
        "zcurses addwin a 3 3 1 1; zcurses addwin b 2 2 1 1 a; zcurses delwin a",
        b"",
        1,
        "",
        "zsh:zcurses:1: window `a' has subwindows, delete those first\n",
    ),
    (
        "zcurses addwin a 3 3 1 1; zcurses addwin b 2 2 1 1 a; zcurses delwin b; zcurses delwin a; print -r -- $zcurses_windows",
        b"",
        0,
        "stdscr\n",
        "",
    ),
    (
        "zcurses delwin stdscr",
        b"",
        1,
        "",
        "zsh:zcurses:1: window `stdscr' can't be deleted\n",
    ),
    (
        "zcurses delwin bogus",
        b"",
        1,
        "",
        "zsh:zcurses:1: window undefined: bogus\n",
    ),
    (
        "zcurses delwin stdscr x",
        b"",
        1,
        "",
        "zsh:zcurses:1: too many arguments for subcommand: delwin\n",
    ),
    (
        "zcurses move stdscr 2 3; zcurses position stdscr pos; print -r -- $pos",
        b"",
        0,
        "2 3 0 0 24 80\n",
        "",
    ),
    (
        "zcurses move bogus 0 0",
        b"",
        1,
        "",
        "zsh:zcurses:1: window undefined: bogus\n",
    ),
    ("zcurses move stdscr 100 0", b"", 1, "", ""),
    ("zcurses move stdscr junk 0", b"", 0, "", ""),
    (
        "zcurses move stdscr 2x +3; print -r -- $?; zcurses position stdscr pos; print -r -- $pos",
        b"",
        0,
        "0\n2 3 0 0 24 80\n",
        "",
    ),
    ("zcurses move stdscr -1 0", b"", 1, "", ""),
    (
        "zcurses position stdscr",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: position\n",
    ),
    (
        "zcurses querychar stdscr; print -r -- \"${(j:|:)reply}\"",
        b"",
        0,
        " |default/default\n",
        "",
    ),
    (
        "zcurses querychar stdscr q extra",
        b"",
        1,
        "",
        "zsh:zcurses:1: too many arguments for subcommand: querychar\n",
    ),
    (
        "zcurses char stdscr ABC; zcurses position stdscr p; print -r -- $p; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "0 1 0 0 24 80\nA default/default\n",
        "",
    ),
    ("zcurses char stdscr ''", b"", 1, "", ""),
    (
        "zcurses char stdscr $'\\t'; zcurses position stdscr p; print -r -- $p",
        b"",
        0,
        "0 0 0 0 24 80\n",
        "",
    ),
    (
        "zcurses string stdscr abc; zcurses position stdscr p; print -r -- $p",
        b"",
        0,
        "0 3 0 0 24 80\n",
        "",
    ),
    ("zcurses string stdscr ''", b"", 0, "", ""),
    (
        "zcurses string stdscr",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: string\n",
    ),
    (
        "zcurses border stdscr; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "l default/default\n",
        "",
    ),
    (
        "zcurses border stdscr border",
        b"",
        1,
        "",
        "zsh:zcurses:1: too many arguments for subcommand: border\n",
    ),
    (
        "zcurses border stdscr x",
        b"",
        1,
        "",
        "zsh:zcurses:1: too many arguments for subcommand: border\n",
    ),
    (
        "zcurses move stdscr 2 3; zcurses clear stdscr; zcurses position stdscr p; print -r -- $p",
        b"",
        0,
        "0 0 0 0 24 80\n",
        "",
    ),
    (
        "zcurses move stdscr 2 3; zcurses clear stdscr redraw; zcurses position stdscr p; print -r -- $p",
        b"",
        0,
        "0 0 0 0 24 80\n",
        "",
    ),
    (
        "zcurses move stdscr 2 3; zcurses clear stdscr eol; zcurses position stdscr p; print -r -- $p",
        b"",
        0,
        "2 3 0 0 24 80\n",
        "",
    ),
    (
        "zcurses move stdscr 2 3; zcurses clear stdscr bot; zcurses position stdscr p; print -r -- $p",
        b"",
        0,
        "2 3 0 0 24 80\n",
        "",
    ),
    (
        "zcurses clear stdscr bad",
        b"",
        1,
        "",
        "zsh:zcurses:1: `clear' expects `redraw', `eol' or `bot'\n",
    ),
    (
        "zcurses attr stdscr",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: attr\n",
    ),
    (
        "zcurses attr stdscr bold underline red/blue; zcurses char stdscr Q; zcurses move stdscr 0 0; zcurses querychar stdscr q; print -r -- $q",
        b"",
        0,
        "Q red/blue bold underline\n",
        "",
    ),
    (
        "zcurses attr stdscr +bold -bold +blink; zcurses string stdscr Q; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "Q default/default blink\n",
        "",
    ),
    (
        "zcurses attr stdscr bold bad; print -r -- $?; zcurses string stdscr Q; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "1\nQ default/default bold\n",
        "zsh:zcurses:1: attribute `bad' not known\n",
    ),
    (
        "zcurses attr stdscr red/nope",
        b"",
        1,
        "",
        "zsh:zcurses:1: background color `nope' not known\n",
    ),
    ("zcurses attr stdscr 128/200", b"", 1, "", ""),
    (
        "zcurses attr stdscr 1/2; zcurses string stdscr Q; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "Q 1/2\n",
        "",
    ),
    (
        "zcurses attr stdscr default/blue; zcurses string stdscr Q; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "Q default/blue\n",
        "",
    ),
    (
        "zcurses attr stdscr +red/blue",
        b"",
        1,
        "",
        "zsh:zcurses:1: foreground color `+red' not known\n",
    ),
    (
        "zcurses bg stdscr",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: bg\n",
    ),
    (
        "zcurses bg stdscr @. bold red/blue; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        ". red/blue bold\n",
        "",
    ),
    ("zcurses bg stdscr @ab", b"", 0, "", ""),
    ("zcurses bg stdscr @", b"", 0, "", ""),
    ("zcurses bg stdscr @Ω", b"", 0, "", ""),
    ("zcurses bg stdscr -bold", b"", 0, "", ""),
    (
        "zcurses attr stdscr bold; zcurses string stdscr Q; zcurses bg stdscr @. underline; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "Q default/default bold underline\n",
        "",
    ),
    (
        "zcurses scroll stdscr",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: scroll\n",
    ),
    ("zcurses scroll stdscr on", b"", 0, "", ""),
    ("zcurses scroll stdscr off", b"", 0, "", ""),
    ("zcurses scroll stdscr 1", b"", 0, "", ""),
    ("zcurses scroll stdscr -1", b"", 0, "", ""),
    (
        "zcurses scroll stdscr bad",
        b"",
        1,
        "",
        "zsh:zcurses:1: scroll requires `on', `off' or integer: bad\n",
    ),
    (
        "zcurses scroll stdscr on; zcurses scroll stdscr 1",
        b"",
        0,
        "",
        "",
    ),
    ("zcurses scroll stdscr 0", b"", 0, "", ""),
    ("zcurses timeout stdscr 0", b"", 0, "", ""),
    ("zcurses timeout stdscr -2", b"", 0, "", ""),
    (
        "zcurses timeout stdscr ab",
        b"",
        1,
        "",
        "zsh:zcurses:1: timeout requires an integer: ab\n",
    ),
    (
        "zcurses timeout stdscr",
        b"",
        1,
        "",
        "zsh:zcurses:1: too few arguments for subcommand: timeout\n",
    ),
    (
        "zcurses input stdscr a b c d >&4",
        b"",
        1,
        "",
        "zsh:zcurses:1: too many arguments for subcommand: input\n",
    ),
    (
        "zcurses timeout stdscr 0; REPLY=old; c=old; k=old; m=(old); zcurses input stdscr c k m >&4; s=$?; print -r -- $c $k $m $REPLY; exit $s",
        b"",
        1,
        "old old old old\n",
        "",
    ),
    ("zcurses mouse", b"", 0, "", ""),
    ("zcurses mouse motion", b"", 0, "", ""),
    ("zcurses mouse +motion -motion", b"", 0, "", ""),
    ("zcurses mouse delay 0", b"", 0, "", ""),
    ("zcurses mouse delay -1", b"", 0, "", ""),
    (
        "zcurses mouse delay",
        b"",
        1,
        "",
        "zsh:zcurses:1: mouse delay requires an integer argument\n",
    ),
    (
        "zcurses mouse delay bad",
        b"",
        1,
        "",
        "zsh:zcurses:1: mouse delay requires an integer argument\n",
    ),
    (
        "zcurses mouse madeup",
        b"",
        1,
        "",
        "zsh:zcurses:1: unrecognised mouse command: madeup\n",
    ),
    ("zcurses resize 0 0 >&4", b"", 0, "", ""),
    (
        "zcurses resize 3 4 nosave >&4; zcurses position stdscr p; print -r -- $p",
        b"",
        0,
        "0 0 0 0 3 4\n",
        "",
    ),
    ("zcurses resize 3 4 endwin >&4", b"", 0, "", ""),
    ("zcurses resize 3 4 endwin_nosave >&4", b"", 0, "", ""),
    (
        "zcurses resize 3 4 bogus >&4",
        b"",
        0,
        "",
        "zsh:zcurses:1: `resize' expects `endwin', `nosave' or `endwin_nosave' for third argument, if given\n",
    ),
    ("zcurses resize 3 x >&4", b"", 1, "", ""),
    ("zcurses resize 0 4 >&4", b"", 1, "", ""),
    ("zcurses resize -1 4 >&4", b"", 1, "", ""),
    (
        "zcurses addwin w 5 6 1 1; zcurses resize 3 4 >&4; zcurses position w p; print -r -- $p",
        b"",
        0,
        "0 0 1 1 3 4\n",
        "",
    ),
    (
        "zcurses attr stdscr nonsense; s=$?; zcurses end >&4; exit $s",
        b"",
        1,
        "",
        "zsh:zcurses:1: attribute `nonsense' not known\n",
    ),
    (
        "zcurses addwin p 5 6 2 3; zcurses addwin c 2 3 3 4 p; zcurses char c Q; zcurses move p 1 1; zcurses querychar p; print -r -- $reply",
        b"",
        0,
        "Q default/default\n",
        "",
    ),
    (
        "zcurses char stdscr X; zcurses move stdscr 0 0; zcurses char stdscr ' '; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- \"${(j:|:)reply}\"",
        b"",
        0,
        " |default/default\n",
        "",
    ),
    (
        "print -r -- $ZCURSES_COLORS $ZCURSES_COLOR_PAIRS",
        b"",
        0,
        "8 64\n",
        "",
    ),
    (
        "zcurses end >&4; print -r -- $zcurses_windows $ZCURSES_COLORS $ZCURSES_COLOR_PAIRS",
        b"",
        0,
        "8 64\n",
        "",
    ),
    (
        "zcurses end >&4; zcurses position stdscr p; print -r -- $? $p",
        b"",
        0,
        "1\n",
        "zsh:zcurses:1: command `position' can't be used before `zcurses init'\n",
    ),
    (
        "zcurses addwin a 2 3 1 2; zcurses end >&4; zcurses init >&4; print -r -- $zcurses_windows",
        b"",
        0,
        "stdscr\n",
        "",
    ),
    (
        "zcurses move '' 0 0",
        b"",
        1,
        "",
        "zsh:zcurses:1: window name invalid: \n",
    ),
    (
        "zcurses attr stdscr -bad green/no red/blue +oops; zcurses char stdscr Q; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "Q red/blue\n",
        "zsh:zcurses:1: attribute `bad' not known\nzsh:zcurses:1: background color `no' not known\nzsh:zcurses:1: attribute `oops' not known\n",
    ),
    (
        "zcurses bg stdscr @Ω; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "Î default/default\n",
        "",
    ),
    (
        "zcurses bg stdscr @ab; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "a default/default\n",
        "",
    ),
    (
        "zcurses bg stdscr @; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "  default/default\n",
        "",
    ),
    (
        "zcurses bg stdscr @. red/blue bad; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "  default/default\n",
        "zsh:zcurses:1: attribute `bad' not known\n",
    ),
    (
        "zcurses attr stdscr 1x/2foo; zcurses char stdscr Q; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $reply",
        b"",
        0,
        "Q 1x/2foo\n",
        "",
    ),
    ("zcurses resize 0 0 nosave >&4", b"", 1, "", ""),
    ("zcurses scroll stdscr ''", b"", 0, "", ""),
    ("zcurses timeout stdscr ''", b"", 0, "", ""),
    (
        "zcurses addwin a 1 2 0 0; zcurses char a A; zcurses char a B; print -r -- $?; zcurses querychar a; print -r -- $reply",
        b"",
        0,
        "1\nB default/default\n",
        "",
    ),
    (
        "zcurses addwin a 1 2 2 3; zcurses end >&4; zcurses init >&4; zcurses position a p",
        b"",
        1,
        "",
        "zsh:zcurses:1: window undefined: a\n",
    ),
    (
        "zcurses timeout stdscr 500; REPLY=old; c=old; k=old; m=(old); zcurses input stdscr c k m >&4; s=$?; zcurses end >&4; print -r -- \"${(j:|:)m}:$c:$k:$REPLY\"; exit $s",
        b"q",
        0,
        ":q::old\n",
        "",
    ),
    (
        "zcurses timeout stdscr 500; zcurses input stdscr >&4; s=$?; zcurses end >&4; print -r -- $REPLY; exit $s",
        "Ω".as_bytes(),
        0,
        "Ω\n",
        "",
    ),
    (
        "zcurses timeout stdscr 500; zcurses mouse delay 0 +motion; zcurses input stdscr c k m >&4; s=$?; zcurses end >&4; print -r -- $k $m; exit $s",
        b"\x1b[<28;4;7M",
        0,
        "MOUSE 0 3 6 0 PRESSED1 SHIFT CTRL ALT\n",
        "",
    ),
    (
        "zcurses timeout stdscr 500; zcurses input stdscr c k >&4; s=$?; zcurses end >&4; print -r -- $k; exit $s",
        b"\x1bOA",
        0,
        "UP\n",
        "",
    ),
    (
        "zcurses timeout stdscr 500; zcurses input stdscr c k >&4; s=$?; zcurses end >&4; print -r -- \"$c:$k\"; exit $s",
        b"\x1b[A",
        0,
        "\x1b:\n",
        "",
    ),
    (
        "zcurses addwin a 2 4 0 0; zcurses char a 好; zcurses move a 0 1; zcurses querychar a; print -r -- \"${(j:|:)reply}\"",
        b"",
        0,
        "好|89\n",
        "",
    ),
    (
        "zcurses string stdscr $'a\\x01b'; zcurses position stdscr p; print $p; zcurses move stdscr 0 1; zcurses querychar stdscr; print $reply",
        b"",
        0,
        "0 4 0 0 24 80\n^ default/default\n",
        "",
    ),
    (
        "zcurses string stdscr $'a\\0b'; zcurses position stdscr p; print $p; zcurses move stdscr 0 1; zcurses querychar stdscr; print $reply",
        b"",
        0,
        "0 1 0 0 24 80\n  default/default\n",
        "",
    ),
    ("zcurses char stdscr $'\\xff'", b"", 1, "", ""),
    (
        "zcurses char stdscr $'\\x01'; zcurses position stdscr p; zcurses move stdscr 0 0; zcurses querychar stdscr; print -r -- $p \\\"${(j:|:)reply}\\\"",
        b"",
        0,
        "0 0 0 0 24 80 \" |default/default\"\n",
        "",
    ),
    (
        "zcurses addwin a 1 1 1 1; zcurses border a; zcurses querychar a; print $reply",
        b"",
        0,
        "j default/default\n",
        "",
    ),
    (
        "zcurses addwin a 1 3 1 1; zcurses border a; zcurses querychar a; print $reply",
        b"",
        0,
        "m default/default\n",
        "",
    ),
    (
        "zcurses addwin a 2 1 1 1; zcurses border a; zcurses querychar a; print $reply",
        b"",
        0,
        "k default/default\n",
        "",
    ),
    (
        "TERM=dumb; zcurses end >&4; zcurses init >&4; zcurses querychar stdscr; print -r -- \"${(j:|:)reply}\" $ZCURSES_COLORS $ZCURSES_COLOR_PAIRS; zcurses attr stdscr red/blue",
        b"",
        0,
        " |default/default 8 64\n",
        "",
    ),
    (
        "zcurses attr stdscr nope/bad",
        b"",
        1,
        "",
        "zsh:zcurses:1: foreground color `nope' not known\nzsh:zcurses:1: background color `bad' not known\n",
    ),
    ("zcurses timeout stdscr ' 5'", b"", 0, "", ""),
    (
        "zcurses timeout stdscr --1",
        b"",
        1,
        "",
        "zsh:zcurses:1: timeout requires an integer: --1\n",
    ),
    ("zcurses scroll stdscr +01", b"", 0, "", ""),
    (
        "zcurses move stdscr 0 0; zcurses position stdscr 'bad var'; print -r -- $?",
        b"",
        1,
        "",
        "zsh:1: not an identifier: bad var\n",
    ),
    (
        "zcurses querychar stdscr 'bad var'; print -r -- $?",
        b"",
        1,
        "",
        "zsh:1: not an identifier: bad var\n",
    ),
    (
        "readonly p; zcurses position stdscr p; print -r -- $?",
        b"",
        0,
        "",
        "zsh:1: read-only variable: p\n",
    ),
    (
        "zcurses_windows=x; print -r -- $?",
        b"",
        1,
        "",
        "zsh:1: read-only variable: zcurses_windows\n",
    ),
    (
        "ZCURSES_COLORS=x; print -r -- $?",
        b"",
        1,
        "",
        "zsh:1: read-only variable: ZCURSES_COLORS\n",
    ),
    (
        "print -r -- ${(t)zcurses_colors} ${(t)ZCURSES_COLORS}",
        b"",
        0,
        "array-readonly-hide-hideval-special integer-readonly-hide-hideval-special\n",
        "",
    ),
    (
        "zcurses addwin a 2 2 22 78; zcurses resize 30 90 nosave >&4; zcurses position a p; print $p",
        b"",
        0,
        "0 0 22 78 2 2\n",
        "",
    ),
    (
        "zcurses addwin a 2 2 22 78; zcurses resize 3 4 nosave >&4; zcurses position a p; print $p",
        b"",
        0,
        "0 0 22 78 2 2\n",
        "",
    ),
    (
        "zcurses addwin a 0 0 2 3; zcurses addwin b 0 0 3 4 a; zcurses resize 31 92 nosave >&4; zcurses position b p; print $p",
        b"",
        0,
        "0 0 3 4 21 76\n",
        "",
    ),
    (
        "zcurses mouse delay 0 +motion; zcurses timeout stdscr 400; zcurses input stdscr c k m >&4; s=$?; zcurses end >&4; print -r -- $k $m; exit $s",
        b"\x1b[<32;4;7M",
        0,
        "MOUSE 0 3 6 0 PRESSED1\n",
        "",
    ),
    (
        "zcurses mouse delay 0 -motion; zcurses timeout stdscr 400; zcurses input stdscr c k m >&4; s=$?; zcurses end >&4; print -r -- $k $m; exit $s",
        b"\x1b[<32;4;7M",
        0,
        "MOUSE 0 3 6 0 PRESSED1\n",
        "",
    ),
    (
        "zcurses mouse delay 50; zcurses timeout stdscr 400; zcurses input stdscr c k m >&4; s=$?; zcurses end >&4; print -r -- $k $m; exit $s",
        b"\x1b[<0;4;7M\x1b[<0;4;7m",
        0,
        "MOUSE 0 3 6 0 CLICKED1\n",
        "",
    ),
    (
        "zcurses addwin a 2 2 10 10; zcurses mouse delay 0; zcurses timeout a 400; zcurses input a c k m >&4; s=$?; zcurses end >&4; print -r -- $k $m; exit $s",
        b"\x1b[<0;4;7M",
        0,
        "MOUSE 0 3 6 0 PRESSED1\n",
        "",
    ),
    (
        "zcurses mouse delay 0; zcurses timeout stdscr 400; zcurses input stdscr c k m >&4; s=$?; zcurses end >&4; print -r -- $k $m; exit $s",
        b"\x1b[<65;4;7M",
        0,
        "MOUSE 0 3 6 0 PRESSED5\n",
        "",
    ),
    (
        "zcurses mouse delay 0; zcurses timeout stdscr 400; zcurses input stdscr c k m >&4; s=$?; zcurses end >&4; print -r -- $k $m; exit $s",
        b"\x1b[<0;4;7m",
        0,
        "MOUSE\n",
        "",
    ),
    (
        "zmodload -u zsh/curses >&4; print -r -- ${+zcurses_windows}",
        b"",
        0,
        "0\n",
        "",
    ),
];

fn observe(body: &str, initialized: bool, input: &[u8]) -> (i32, String, String, String) {
    let dir = tempdir().unwrap();
    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    let mut stdin = tempfile().unwrap();
    stdin.write_all(input).unwrap();
    stdin.rewind().unwrap();
    let fds: Descriptors = [
        (0, stdin),
        (1, tempfile().unwrap()),
        (2, tempfile().unwrap()),
        (4, tempfile().unwrap()),
    ]
    .into_iter()
    .map(|(fd, file)| (fd, Some(Arc::new(file))))
    .collect();
    let prefix = "TERM=xterm; LINES=24; COLUMNS=80; zmodload zsh/curses; ";
    let init = if initialized {
        "zcurses init >&4; "
    } else {
        ""
    };
    let source = format!("{prefix}{init}{body}");
    let script = zeta_parse::parse(&source).unwrap();
    let status = run(&script, source.as_str(), "zsh", &mut state, fds.clone());
    let read = |fd| {
        let mut text = String::new();
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        file.read_to_string(&mut text).unwrap();
        text
    };
    (status.last, read(1), read(2), read(4))
}

fn check(cases: &[Case], initialized: bool) {
    let mut failures = Vec::new();
    for &(body, input, status, stdout, stderr) in cases {
        let (actual_status, out, err, _) = observe(body, initialized, input);
        if (actual_status, out.as_str(), err.as_str()) != (status, stdout, stderr) {
            failures.push(format!(
                "{body}\n  fork: {:?}\n  zeta: {:?}",
                (status, stdout, stderr),
                (actual_status, out, err)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn before_init() {
    check(RAW, false);
}

#[test]
fn initialized() {
    check(INIT, true);
}

#[test]
fn end_restores_the_display_after_an_error() {
    let (status, stdout, stderr, terminal) = observe(
        "zcurses attr stdscr nonsense; s=$?; zcurses end >&4; exit $s",
        true,
        b"",
    );
    assert_eq!(status, 1);
    assert!(stdout.is_empty());
    assert_eq!(stderr, "zsh:zcurses:1: attribute `nonsense' not known\n");
    assert!(terminal.starts_with("\x1b[?1049h"));
    assert!(terminal.ends_with("\x1b[?1049l"));
}

#[test]
fn term_trap_can_end_the_session() {
    let dir = tempdir().unwrap();
    let fds: Descriptors = [0, 1, 2, 4]
        .into_iter()
        .map(|fd| (fd, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut session = crate::Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
    session.shell.evaluate(
        b"TERM=xterm; zmodload zsh/curses; zcurses init >&4; trap 'zcurses end >&4; exit 7' TERM",
        "zsh",
        &fds,
    ).unwrap();
    assert!(session.shell.dispatch_trap("TERM", &fds));
    assert_eq!(session.shell.last, 7);
    assert!(session.exited());
    let mut terminal = String::new();
    let mut file = platform::file(&fds, 4).unwrap();
    file.rewind().unwrap();
    file.read_to_string(&mut terminal).unwrap();
    assert!(terminal.starts_with("\x1b[?1049h"));
    assert!(terminal.ends_with("\x1b[?1049l"));
}

#[test]
fn termination_releases_the_display_without_an_end_command() {
    use super::{Console, Display, Mutex};

    let dir = tempdir().unwrap();
    let mut output = tempfile().unwrap();
    let mut session =
        crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    let screen = Arc::make_mut(&mut session.shell.modules.curses);
    screen.active = true;
    screen.console = Some(Arc::new(Mutex::new(Console::default())));
    screen.display = Some(Arc::new(Display(Mutex::new(Some(
        output.try_clone().unwrap(),
    )))));

    assert!(session.shell.terminate_curses("TERM"));
    assert!(session.exited());
    assert_eq!(session.shell.last, 1);
    assert!(!session.shell.curses_owns_terminal());
    output.rewind().unwrap();
    let mut terminal = String::new();
    output.read_to_string(&mut terminal).unwrap();
    assert!(terminal.ends_with("\x1b[?1049l"));
}
