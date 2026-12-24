// Transcripts from zsh 5.9.999.3-test with TZ=UTC0 and TERM=dumb.
// Oracle fixture: epoch 1700000000 and glibc utmp rows ordered by (time, tty).
// Bare time uses the fixed RUSAGE_SELF values below and zero RUSAGE_CHILDREN.
// The measured child fixture has zero CPU use and a 2468 KiB peak.
use crate::{
    platform::{FixtureLogins, LoginRecord},
    tests::{prompt, service_transcript},
    timing::Usage,
};
use std::collections::BTreeMap;

fn logins() -> Vec<LoginRecord> {
    [
        ("alice", "ttyS0", "desk.example", 1700000000),
        ("bob", "pts/2", "10.1.2.3", 1700000002),
        ("local", "tty", "", 1699999999),
        ("cara", "pts/3", "node.23.example", 1700000003),
        ("", "tty9", "empty.example", 1700000004),
    ]
    .into_iter()
    .map(|(user, line, host, time)| LoginRecord {
        user: user.as_bytes().to_vec(),
        line: line.as_bytes().to_vec(),
        host: host.as_bytes().to_vec(),
        time,
    })
    .collect()
}

fn usage() -> Usage {
    Usage {
        cpu: [3661.125, 61.25, 0., 0.],
        counters: [
            BTreeMap::from([
                ('M', 2468),
                ('X', 223342),
                ('D', 167506),
                ('K', 390848),
                ('F', 11),
                ('R', 12),
                ('W', 13),
                ('I', 14),
                ('O', 15),
                ('s', 16),
                ('r', 17),
                ('k', 18),
                ('w', 19),
                ('c', 20),
            ]),
            "MXDKFRWIOsrkwc".chars().map(|key| (key, 0)).collect(),
        ],
    }
}

fn compare(module: &str, cases: &[(&str, i32, &str, &str)]) {
    let mut mismatches = Vec::new();
    for &(source, status, out, err) in cases {
        let (actual_status, actual_out, actual_err) =
            service_transcript(&format!("{module}{source}"), logins(), usage());
        let actual = (actual_status, actual_out.as_str(), actual_err.as_str());
        if actual != (status, out, err) {
            mismatches.push(format!(
                "{source}\n  fork: {:?}\n  zeta: {actual:?}",
                (status, out, err)
            ));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn due_command_can_remove_another_due_event() {
    let mut shell = prompt(None);
    assert_eq!(
        shell.eval(
            "sched +10 'sched -1; print first'; sched +10 print removed; print -rl -- \"$zsh_scheduled_events[@]\"",
        ),
        0
    );
    shell.precmd();
    assert_eq!(
        shell.take_out(),
        "1700000010::sched -1; print first\n1700000010::print removed\n"
    );
    shell.clock.add_wall(10);
    shell.precmd();
    assert_eq!(shell.eval("print -r -- $#zsh_scheduled_events"), 0);
    assert_eq!(shell.take_out(), "first\n0\n");
    assert_eq!(shell.take_err(), "");
}

#[test]
fn logcheck_reports_changes_after_the_interval() {
    let records = logins();
    let mut shell = prompt(Some(FixtureLogins::ready(records.clone())));
    assert_eq!(
        shell.eval(
            "export TZ=UTC0; watch=(all); LOGCHECK=10; WATCHFMT='%n %(a.in.out) %D{%H:%M:%S}'",
        ),
        0
    );
    shell.precmd();
    shell.set_logins(vec![records[1].clone()]);
    shell.clock.add_wall(10);
    shell.precmd();
    assert_eq!(shell.eval("print at-boundary"), 0);
    shell.clock.add_wall(1);
    shell.precmd();
    assert_eq!(shell.eval("print after-boundary; log"), 0);
    assert_eq!(
        shell.take_out(),
        "at-boundary\nlocal out 22:13:31\nalice out 22:13:31\ncara out 22:13:31\nafter-boundary\nbob in 22:13:22\n"
    );
    assert_eq!(shell.take_err(), "");
}

#[test]
fn sched_transcripts() {
    compare(
        "zmodload zsh/sched; ",
        &[
            (r##"sched"##, 0, "", ""),
            (r##"sched -o"##, 0, "", ""),
            (r##"sched --"##, 0, "", ""),
            (r##"sched -"##, 1, "", "zsh:sched:1: option expected\n"),
            (r##"sched -x"##, 1, "", "zsh:sched:1: bad option: -x\n"),
            (r##"sched -oops"##, 1, "", "zsh:sched:1: bad option: -o\n"),
            (
                r##"sched -0"##,
                1,
                "",
                "zsh:sched:1: usage for delete: sched -<item#>.\n",
            ),
            (
                r##"sched -9"##,
                1,
                "",
                "zsh:sched:1: not that many entries\n",
            ),
            (
                r##"sched -0oops"##,
                1,
                "",
                "zsh:sched:1: usage for delete: sched -<item#>.\n",
            ),
            (
                r##"sched +10"##,
                1,
                "",
                "zsh:sched:1: not enough arguments\n",
            ),
            (
                r##"sched invalid echo x"##,
                1,
                "",
                "zsh:sched:1: bad time specifier\n",
            ),
            (
                r##"sched +2x echo x"##,
                1,
                "",
                "zsh:sched:1: bad time specifier\n",
            ),
            (
                r##"sched ++3 echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700000003::echo x\n",
                "",
            ),
            (
                r##"sched +-5 echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1699999995::echo x\n",
                "",
            ),
            (
                r##"sched +:2 echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700000120::echo x\n",
                "",
            ),
            (
                r##"sched +1:70:80 echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700007880::echo x\n",
                "",
            ),
            (
                r##"sched 24:00 echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700006400::echo x\n",
                "",
            ),
            (
                r##"sched 9:12am echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700039520::echo x\n",
                "",
            ),
            (
                r##"sched 9:12PMstuff echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700082720::echo x\n",
                "",
            ),
            (
                r##"sched 12:00pm echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700006400::echo x\n",
                "",
            ),
            (
                r##"sched 1:2:3p echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700053323::echo x\n",
                "",
            ),
            (
                r##"sched 22:00:X echo x"##,
                1,
                "",
                "zsh:sched:1: bad time specifier\n",
            ),
            (
                r##"sched 22:00: echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700085600::echo x\n",
                "",
            ),
            (
                r##"sched ' 12' echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "12::echo x\n",
                "",
            ),
            (
                r##"sched '' echo x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "0::echo x\n",
                "",
            ),
            (
                r##"sched -- -1 echo x"##,
                1,
                "",
                "zsh:sched:1: not that many entries\n",
            ),
            (
                r##"sched -- -2:00 echo x"##,
                1,
                "",
                "zsh:sched:1: not that many entries\n",
            ),
            (
                r##"sched 1700000009 print x; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700000009::print x\n",
                "",
            ),
            (
                r##"sched -o -o +1 print 'hi there' ''; print -rC1 -- "$zsh_scheduled_events[@]""##,
                0,
                "1700000001:-o:print hi there \n",
                "",
            ),
            (
                r##"sched +10 '-print' abc; sched"##,
                0,
                "  1 Tue Nov 14 22:13:30 -- -print abc\n",
                "",
            ),
            (
                r##"sched 1700000000 print a; sched 1700000000 print b; sched 1700000000 print c; sched"##,
                0,
                "  1 Tue Nov 14 22:13:20 print a\n  2 Tue Nov 14 22:13:20 print c\n  3 Tue Nov 14 22:13:20 print b\n",
                "",
            ),
            (
                r##"sched +2 echo a; sched +4 echo b; sched -01abc ignored; sched"##,
                0,
                "  1 Tue Nov 14 22:13:24 echo b\n",
                "",
            ),
            (
                r##"sched +2 echo a; sched +4 echo b; sched -o -2; sched"##,
                0,
                "  1 Tue Nov 14 22:13:22 echo a\n",
                "",
            ),
            (
                r##"sched +3 echo a; sched -1; print -r -- $#zsh_scheduled_events"##,
                0,
                "0\n",
                "",
            ),
            (
                r##"sched +5 echo a; zsh_scheduled_events=(x)"##,
                1,
                "",
                "zsh:1: read-only variable: zsh_scheduled_events\n",
            ),
            (
                r##"sched -o +3 echo x; zmodload -u zsh/sched; print -r -- ${+zsh_scheduled_events}"##,
                0,
                "1\n",
                "",
            ),
            (
                r##"sched +3600 'print one; print two'; sched"##,
                0,
                "  1 Tue Nov 14 23:13:20 print one; print two\n",
                "",
            ),
            (
                r##"sched +2 echo 'x  y' '' '$z'; sched"##,
                0,
                "  1 Tue Nov 14 22:13:22 echo x  y  $z\n",
                "",
            ),
            (
                r##"sched 1700000000 echo x; sched"##,
                0,
                "  1 Tue Nov 14 22:13:20 echo x\n",
                "",
            ),
            (
                r##"sched 1700001000 echo x; TZ=EST5; sched"##,
                0,
                "  1 Tue Nov 14 17:30:00 echo x\n",
                "",
            ),
        ],
    );
}

#[test]
fn watch_transcripts() {
    compare(
        "zmodload zsh/watch; ",
        &[
            (r##"log"##, 0, "", ""),
            (r##"log extra"##, 1, "", "zsh:log:1: too many arguments\n"),
            (r##"log --"##, 0, "", ""),
            (r##"watch=(); log"##, 0, "", ""),
            (r##"WATCH=; log"##, 0, "", ""),
            (
                r##"watch=(all); log"##,
                0,
                "local has logged on  from .\nalice has logged on S0 from desk.\nbob has logged on pts/2 from 10.1.2.3.\ncara has logged on pts/3 from node.23.\n",
                "",
            ),
            (r##"watch=(nobody all); log"##, 0, "", ""),
            (
                r##"watch=(notme); log"##,
                0,
                "local has logged on  from .\nalice has logged on S0 from desk.\nbob has logged on pts/2 from 10.1.2.3.\ncara has logged on pts/3 from node.23.\n",
                "",
            ),
            (r##"watch=(nobody notme); log"##, 0, "", ""),
            (
                r##"watch=('*'); log"##,
                0,
                "local has logged on  from .\nalice has logged on S0 from desk.\nbob has logged on pts/2 from 10.1.2.3.\ncara has logged on pts/3 from node.23.\n",
                "",
            ),
            (
                r##"watch=('%ttyS0'); log"##,
                0,
                "alice has logged on S0 from desk.\n",
                "",
            ),
            (r##"watch=('@desk'); log"##, 0, "", ""),
            (
                r##"watch=('@desk*'); log"##,
                0,
                "alice has logged on S0 from desk.\n",
                "",
            ),
            (r##"watch=('@desk.examplex'); log"##, 0, "", ""),
            (r##"watch=('alice%ttyS0@desk'); log"##, 0, "", ""),
            (r##"watch=('alice@desk%ttyS0'); log"##, 0, "", ""),
            (r##"watch=('alice@desk%0'); log"##, 0, "", ""),
            (r##"watch=('bob@'); log"##, 0, "", ""),
            (
                r##"watch=('local@'); log"##,
                0,
                "local has logged on  from .\n",
                "",
            ),
            (
                r##"WATCH=:alice::bob:; print -r -- $#watch "<$WATCH>"; log"##,
                0,
                "5 <:alice::bob:>\nalice has logged on S0 from desk.\nbob has logged on pts/2 from 10.1.2.3.\n",
                "",
            ),
            (
                r##"watch=(alice); unset WATCH; print -r -- ${+WATCH} ${+watch}; log"##,
                0,
                "0 0\n",
                "",
            ),
            (
                r##"watch=(all); log; log"##,
                0,
                "local has logged on  from .\nalice has logged on S0 from desk.\nbob has logged on pts/2 from 10.1.2.3.\ncara has logged on pts/3 from node.23.\nlocal has logged on  from .\nalice has logged on S0 from desk.\nbob has logged on pts/2 from 10.1.2.3.\ncara has logged on pts/3 from node.23.\n",
                "",
            ),
            (
                r##"watch=(all); log x"##,
                1,
                "",
                "zsh:log:1: too many arguments\n",
            ),
            (
                r##"watch=(all); unset WATCHFMT; log"##,
                0,
                "local has logged on  from .\nalice has logged on S0 from desk.\nbob has logged on pts/2 from 10.1.2.3.\ncara has logged on pts/3 from node.23.\n",
                "",
            ),
            (r##"watch=(all); WATCHFMT=; log"##, 0, "\n\n\n\n", ""),
            (
                r##"watch=(all); WATCHFMT='%n|%a|%l|%m|%M|%%|%q'; log"##,
                0,
                "local|logged on||||%|%q\nalice|logged on|S0|desk|desk.example|%|%q\nbob|logged on|pts/2|10.1.2.3|10.1.2.3|%|%q\ncara|logged on|pts/3|node.23|node.23.example|%|%q\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%m/%M'; log"##,
                0,
                "/\ndesk/desk.example\n10.1.2.3/10.1.2.3\nnode.23/node.23.example\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%t|%@|%T|%w|%W|%D'; log"##,
                0,
                "10:13PM|10:13PM|22:13|Tue 14|11/14/23|23-11-14\n10:13PM|10:13PM|22:13|Tue 14|11/14/23|23-11-14\n10:13PM|10:13PM|22:13|Tue 14|11/14/23|23-11-14\n10:13PM|10:13PM|22:13|Tue 14|11/14/23|23-11-14\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%D{%Y/%m/%d %H:%M:%S} %D{X\}Y}'; log"##,
                0,
                "2023/11/14 22:13:19 X}Y\n2023/11/14 22:13:20 X}Y\n2023/11/14 22:13:22 X}Y\n2023/11/14 22:13:23 X}Y\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%D{%Y'; log"##,
                0,
                "23-11-14{%Y\n23-11-14{%Y\n23-11-14{%Y\n23-11-14{%Y\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%(n.yes.no)|%(l.yes.no)'; log"##,
                0,
                "yes|no\nyes|yes\nyes|yes\nyes|yes\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%(a!on!off)|%(m:host:local)|%(M|remote|local)'; log"##,
                0,
                "on|local|local\non|host|remote\non|host|remote\non|host|remote\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%(z:true:false)end'; log"##,
                0,
                "end\nend\nend\nend\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%(m:%(l.a\.b.c):\(local\))'; log"##,
                0,
                "(local)\na.b\na.b\na.b\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='\%n\\\(\)'; log"##,
                0,
                "%n\\()\n%n\\()\n%n\\()\n%n\\()\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='abc\'; log"##,
                0,
                "abc\nabc\nabc\nabc\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%Bbold%b|%Uunder%u|%Sstand%s'; log"##,
                0,
                "bold|under|stand\nbold|under|stand\nbold|under|stand\nbold|under|stand\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%F{red}fg%f|%K{blue}bg%k|%H'; log"##,
                0,
                "fg|bg|\nfg|bg|\nfg|bg|\nfg|bg|\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%Fliteral%Ktext'; log"##,
                0,
                "literaltext\nliteraltext\nliteraltext\nliteraltext\n",
                "",
            ),
            (
                r##"watch=(all); WATCHFMT='%F{bogus}text%f'; log"##,
                0,
                "text\ntext\ntext\ntext\n",
                "",
            ),
            (
                r##"watch=(alice); WATCHFMT='%H{missing}:x'; log"##,
                0,
                ":x\n",
                "",
            ),
            (
                r##"TERM=xterm; watch=(alice); WATCHFMT='%Bbold%b%F{red}fg%f'; log"##,
                0,
                "boldfg\n",
                "",
            ),
            (
                r##"watch=(alice); WATCHFMT='%D{a:b}:%(a.%D{x.y}.z)'; log"##,
                0,
                "a:b:x.y\n",
                "",
            ),
            (
                r##"watch=(alice); TZ=EST5; WATCHFMT='%t|%T|%D{%Y-%m-%d %Z %z}'; log"##,
                0,
                "5:13PM|17:13|2023-11-14 EST -0500\n",
                "",
            ),
            (r##"log -x"##, 1, "", "zsh:log:1: too many arguments\n"),
            (r##"log -"##, 1, "", "zsh:log:1: too many arguments\n"),
            (
                r##"log -- extra"##,
                1,
                "",
                "zsh:log:1: too many arguments\n",
            ),
            (r##"watch=(); log >&-"##, 0, "", ""),
            (r##"watch=(alice); log >&-"##, 0, "", ""),
            (
                r##"watch=(alice); WATCHFMT=keep; LOGCHECK=3; zmodload -u zsh/watch; print -r -- $WATCHFMT $LOGCHECK"##,
                0,
                "keep 3\n",
                "",
            ),
            (
                r##"unset WATCHFMT LOGCHECK; print -r -- ${+WATCHFMT} ${+LOGCHECK}"##,
                0,
                "0 0\n",
                "",
            ),
            (
                r##"watch=('alice%ttyS0@desk.example'); log"##,
                0,
                "alice has logged on S0 from desk.\n",
                "",
            ),
            (
                r##"watch=('alice@desk.example%ttyS0'); log"##,
                0,
                "alice has logged on S0 from desk.\n",
                "",
            ),
        ],
    );
}

#[test]
fn time_transcripts() {
    compare(
        "",
        &[
            (r##"TIMEFMT=%J; time"##, 0, "", "shell\nchildren\n"),
            (r##"TIMEFMT=%J; time :"##, 0, "", "shell\nchildren\n"),
            (r##"TIMEFMT=%J; time false"##, 1, "", "shell\nchildren\n"),
            (
                r##"TIMEFMT=%J; time { print a; false; }"##,
                1,
                "a\n",
                "shell\nchildren\n",
            ),
            (
                r##"TIMEFMT=%J; time (print a)"##,
                0,
                "a\n",
                "( print a; )\n",
            ),
            (r##"TIMEFMT=%J; time : | :"##, 0, "", "shell\nchildren\n:\n"),
            (r##"TIMEFMT=%J; time ! true"##, 1, "", "shell\nchildren\n"),
            (
                r##"TIMEFMT=%J; time print -r -- test"##,
                0,
                "test\n",
                "shell\nchildren\n",
            ),
            (
                r##"TIMEFMT='%J|%E|%U|%S'; time"##,
                0,
                "",
                "shell|0.00s|3661.12s|61.25s\nchildren|0.00s|0.00s|0.00s\n",
            ),
            (
                r##"TIMEFMT='%*E|%*U|%*S'; time"##,
                0,
                "",
                "0.000|1:01:01.12|1:01.25\n0.000|0.000|0.000\n",
            ),
            (
                r##"TIMEFMT='%mE|%mU|%mS'; time"##,
                0,
                "",
                "0ms|3661125ms|61250ms\n0ms|0ms|0ms\n",
            ),
            (
                r##"TIMEFMT='%uE|%uU|%uS'; time"##,
                0,
                "",
                "0us|3661125000us|61250000us\n0us|0us|0us\n",
            ),
            (
                r##"TIMEFMT='%nE|%nU|%nS'; time"##,
                0,
                "",
                "0ns|3661125000000ns|61250000000ns\n0ns|0ns|0ns\n",
            ),
            (
                r##"TIMEFMT='%P'; time"##,
                0,
                "",
                "-2147483648%\n-2147483648%\n",
            ),
            (
                r##"TIMEFMT='%W|%X|%D|%K|%M'; time"##,
                0,
                "",
                "13|59|44|104|2468\n0|0|0|0|0\n",
            ),
            (
                r##"TIMEFMT='%F|%R|%I|%O|%r|%s|%k|%w|%c'; time"##,
                0,
                "",
                "11|12|14|15|17|16|18|19|20\n0|0|0|0|0|0|0|0|0\n",
            ),
            (
                r##"TIMEFMT='%%|%q|%m|%u|%n|%*|%'; time"##,
                0,
                "",
                "%|%q|%m|%u|%n|%*|\n%|%q|%m|%u|%n|%*|\n",
            ),
            (r##"TIMEFMT='%%%J'; time"##, 0, "", "%shell\n%children\n"),
            (r##"TIMEFMT=''; time"##, 0, "", "\n\n"),
            (
                r##"TIMEFMT='%s|%U|%S|%E|%E'; time"##,
                0,
                "",
                "16|3661.12s|61.25s|0.00s|0.00s\n0|0.00s|0.00s|0.00s|0.00s\n",
            ),
            (r##"TIMEFMT=%J; REPORTTIME=0; :"##, 0, "", ""),
            (r##"TIMEFMT=%J; REPORTMEMORY=0; :"##, 0, "", ""),
            (r##"TIMEFMT=%J; REPORTTIME=0; ( : )"##, 0, "", ""),
            (r##"TIMEFMT=%J; REPORTMEMORY=0; ( : )"##, 0, "", ""),
            (r##"TIMEFMT=%J; REPORTTIME=1; ( : )"##, 0, "", ""),
            (r##"TIMEFMT=%J; REPORTMEMORY=-1; ( : )"##, 0, "", ""),
            (
                r##"TIMEFMT=%J; REPORTTIME=0; true | true"##,
                0,
                "",
                "true\n",
            ),
            (
                r##"TIMEFMT='%J:%U:%M'; time :"##,
                0,
                "",
                "shell:0.00s:2468\nchildren:0.00s:0\n",
            ),
            (
                r##"TIMEFMT='%J:%U:%M'; time (print x)"##,
                0,
                "x\n",
                "( print x; ):0.00s:2468\n",
            ),
            (
                r##"TIMEFMT=%J; REPORTTIME=0; false | true | :"##,
                0,
                "",
                "false\ntrue\n",
            ),
            (
                r##"TIMEFMT=%J; REPORTTIME=-1; false | true | :"##,
                0,
                "",
                "",
            ),
            (
                r##"TIMEFMT=%J; REPORTMEMORY=0; false | true | :"##,
                0,
                "",
                "false\ntrue\n",
            ),
            (
                r##"TIMEFMT=%J; time false | true | :"##,
                0,
                "",
                "shell\nchildren\nfalse\ntrue\n",
            ),
            (
                r##"TIMEFMT=%J; time (print a) | :"##,
                0,
                "",
                "shell\nchildren\n( print a; )\n",
            ),
            (
                r##"TIMEFMT=%J; time : | (print a)"##,
                0,
                "a\n",
                ":\n( print a; )\n",
            ),
            (
                r##"TIMEFMT=%J; time { print a; } | { read line; print $line; }"##,
                0,
                "a\n",
                "shell\nchildren\n{ print a; }\n",
            ),
            (
                r##"TIMEFMT=%J; time definitely_missing_command"##,
                127,
                "",
                "zsh:1: command not found: definitely_missing_command\ndefinitely_missing_command\n",
            ),
            (r##"TIMEFMT=%J; time ( : ); :"##, 0, "", "( :; )\n"),
            (r##"TIMEFMT=%J; REPORTTIME=0; ( : ); :"##, 0, "", "\n"),
            (r##"TIMEFMT=%J; REPORTMEMORY=0; ( : ); :"##, 0, "", "\n"),
            (
                r##"TIMEFMT=%J; REPORTTIME=0; REPORTMEMORY=0; : | :"##,
                0,
                "",
                ":\n",
            ),
            (
                r##"TIMEFMT=%J; REPORTTIME=1000; REPORTMEMORY=0; : | :"##,
                0,
                "",
                ":\n",
            ),
        ],
    );
}
