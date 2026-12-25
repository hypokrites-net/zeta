# How close zeta is to zsh

zeta follows zsh 5.9.3. `zeta --version` and `$ZSH_VERSION` say so to scripts and plugins. This page has the numbers of
zsh's own test suites, what is different on purpose, what is not the same yet, and what Windows cannot do.

The target is 5.9.3. Where the suites of a newer zsh changed the answer of something that 5.9.3 has, zeta follows the
suites ([examples](#different-on-purpose)). What is new since 5.9.3 is missing or unfinished.

## zsh's test suites

zsh comes with 81 test suites, 2,887 cases in all. They were taken from zsh's development version of 6 September 2026
(commit `a37653f18`), which is newer than 5.9.3, and run by zsh's own test driver in zeta 1.0.0a, on Ubuntu 24.04
in WSL 2 and on Windows 11.

| | Linux | Windows |
|---|---:|---:|
| Suites passed | 71 | 64 |
| Suites that differ | 9 | 9 |
| Suites whose other cases cannot apply | 0 | 7 |
| Suites not run, for they need root | 1 | 1 |
| Cases as zsh expects | 2,793 | 2,752 |
| Cases that differ | 82 | 110 |
| Cases that cannot apply on Windows | | 14 |
| Cases not run | 12 | 11 |

A case that zsh itself expects to fail, and that fails in zeta too, counts as expected. All cases that differ but one
ask for something that zsh 5.9.3 does not have or does not do. The one is in D03procsubst: zsh leaves a temporary file
behind and its suite knows that, zeta removes it.

The numbers in the columns Linux and Windows are the cases as zsh expects.

<!-- suites -->
| Suite | Cases | Linux | Windows | What differs |
|---|---:|---:|---:|---|
| A01grammar | 113 | all | 110 | Windows: a path starts with a drive letter and a program ends in `.exe` |
| A02alias | 19 | all | all |  |
| A03quoting | 11 | all | all |  |
| A04redirect | 78 | all | all |  |
| A05execution | 39 | all | 38 | Windows: no stopped jobs |
| A06assign | 111 | 110 | 110 | newer than 5.9.3 |
| A07control | 19 | all | all |  |
| A08time | 16 | all | all |  |
| A09zwc | 2 | all | all |  |
| B01cd | 7 | all | all |  |
| B02typeset | 98 | 86 | 86 | newer than 5.9.3: which parameters a local one hides |
| B03print | 66 | all | all |  |
| B04read | 18 | all | all |  |
| B05eval | 4 | all | all |  |
| B06fc | 4 | all | all |  |
| B07emulate | 20 | all | all |  |
| B08shift | 4 | all | all |  |
| B09hash | 10 | all | all |  |
| B10getopts | 23 | all | all |  |
| B11kill | 10 | all | all |  |
| B12limit | 7 | all | all |  |
| B13whence | 3 | all | all |  |
| C01arith | 74 | all | all |  |
| C02cond | 62 | all | 57 | Windows: file types and modes it does not have |
| C03traps | 94 | all | all |  |
| C04funcdef | 53 | all | all |  |
| C05debug | 8 | all | all |  |
| D01prompt | 20 | 16 | 18 | newer than 5.9.3: fewer escape sequences for the same colours; Linux: the suite skips two cases for the kind of its terminal |
| D02glob | 75 | all | all |  |
| D03procsubst | 20 | 19 | 18 | zeta removes a temporary file that zsh leaves; Windows: no FIFOs |
| D04parameter | 257 | all | 256 | Windows: a path starts with a drive letter |
| D05array | 20 | all | all |  |
| D06subscript | 39 | 38 | 38 | newer than 5.9.3 |
| D07multibyte | 57 | all | all |  |
| D08cmdsubst | 26 | all | all |  |
| D09brace | 28 | all | all |  |
| D10nofork | 63 | all | all |  |
| E01options | 103 | all | 102 | Windows: its console moves the bell to another place in the output |
| E02xtrace | 14 | all | all |  |
| E03posix | 18 | all | all |  |
| K01nameref | 133 | 95 | 95 | newer than 5.9.3: named references |
| K02parameter | 26 | 18 | 18 | newer than 5.9.3: names with a namespace |
| P01privileged | 8 | 0 | 0 | needs root and skips itself without. As root on Linux all 8 were as expected |
| V01zmodload | 41 | all | all |  |
| V02zregexparse | 61 | all | all |  |
| V03mathfunc | 12 | all | all |  |
| V04features | 24 | all | all |  |
| V05styles | 23 | all | all |  |
| V06parameter | 5 | all | all |  |
| V07pcre | 15 | all | all |  |
| V08zpty | 3 | all | all |  |
| V09datetime | 17 | 15 | 14 | zsh's suite skips the rest itself |
| V10private | 45 | 29 | 29 | newer than 5.9.3: private named references |
| V11db_gdbm | 30 | all | all |  |
| V12zparseopts | 32 | all | all |  |
| V13zformat | 35 | all | all |  |
| V14system | 16 | all | all |  |
| V15nearcolor | 4 | all | all |  |
| V16sleep | 6 | all | all |  |
| W01history | 9 | all | all |  |
| W02jobs | 26 | all | 25 | Windows: no stopped jobs |
| W03jobparameters | 3 | all | all |  |
| X01zleemacs | 7 | all | all |  |
| X02zlevi | 95 | all | all |  |
| X03zlebindkey | 12 | all | all |  |
| X04zlehighlight | 20 | all | all |  |
| X05zleincarg | 95 | all | all |  |
| X06termquery | 12 | all | all |  |
| X07termcontrol | 33 | 30 | 2 | newer than 5.9.3: shape and colour of the cursor, marks around the prompt; Windows: its console puts sequences of its own in place of most of them |
| X08isearch | 39 | all | all |  |
| Y01completion | 38 | all | 37 | Windows: `\` and `\|` cannot be in a file name |
| Y02compmatch | 58 | all | all |  |
| Y03arguments | 107 | all | all |  |
| Y04regexargs | 6 | all | all |  |
| Y05describe | 8 | all | all |  |
| Y06values | 26 | all | all |  |
| Y07call_program | 5 | all | all |  |
| Z01is-at-least | 3 | all | all |  |
| Z02zmathfunc | 6 | all | all |  |
| Z03run-help | 12 | all | all |  |
| Z04zgetopt | 18 | all | all |  |
<!-- end of suites -->

[TESTING.md](TESTING.md) says how to run them.

## Different on purpose

Where a suite of the development version asks for another answer than 5.9.3 gives, zeta gives the newer one:

| Example | zeta | zsh 5.9.3 |
|---|---|---|
| `let '1/0'; echo $?` | `2` | `1` |
| `typeset -r r=1; typeset +r r` | an error that ends the script | makes `r` writable |
| `setopt ERR_EXIT; f() { :; }; ! f; echo on` | prints `on` | ends |
| `x=a/b; print -r -- ${x/'/'/q}` | `aqb` | `a/b` |
| `kill a` | `invalid pid: a` | `illegal pid: a` |
| `a=(1); shift 5 a` | `shift count must be <= ${#a}` | `shift count must be <= $#` |
| the text for a missing file | `No such file or directory` | `no such file or directory` |
| `(sleep 1 & jobs)` | `[2]  + running    sleep 1` | `[2]    running    sleep 1` |

These are zeta's own:

- At the start of an interactive shell zeta asks the terminal for its kind and its colours, and it marks the prompt and
  the output of commands for terminals that use such marks. Versions of zsh after 5.9.3 do the same. If your terminal
  shows odd characters because of it, put this line into `.zshrc`. zsh 5.9.3 passes over it:
  `[[ -n $ZETA_VERSION ]] && typeset -a .term.extensions=(-query -integration)`
- On Windows an interactive shell without an `ls` on `PATH` adds the Unix tools of Git for Windows to the end of `PATH`
  ([more](GUIDE.md#5-on-windows)). Where there is no such Git, the first `command not found: ls` or the like is followed by a
  line that says where to get them.
- `cat =(echo hi) | cat` removes the temporary file afterwards. zsh leaves it.
- `autoload -w file.zwc` loads the functions of that file, as zsh's manual says. zsh only marks them and searches
  `fpath` later.
- A redirection that fails is always reported. zsh says nothing when the error output of that command was redirected.
- There is no restricted mode. `zeta -r`, `setopt restricted` and a program name that begins with `r` end the shell with
  a message, so that no shell only seems to be confined.
- If the hook `zshaddhistory` itself runs `exit`, `fc -W` or `fc -A`, the newest line before it is written to the file too.
  zsh leaves that one out. `^C` in the hook always keeps its line out of the history. In zsh the line can stay when the
  hook was in a loop.
- Very large results end with a message such as `brace expansion too large`, where zsh goes on until memory is used up.
  The limit for one expansion is 1 GiB. Functions may call each other 500 deep as in zsh, and up to 5000 deep with
  `FUNCNEST`.

## Not the same yet

What a user can meet. Each was tried in this version, except where the line says otherwise.

- `exec >file` inside a function, a sourced file or `eval` lets go of the old output only when that function, file or
  `eval` ends. Who reads that output through a pipe waits as long. At the top of a script it is let go at once.
- The line editor does not call the widgets `zle-keymap-select`, `zle-isearch-update`, `zle-isearch-exit` and
  `zle-history-line-set`.
- A widget of the line editor reads its standard input from the terminal, where zsh gives it `/dev/null`. One that runs
  `cat` without a file waits until `^C`.
- A signal that comes while the trap of another signal runs has its trap run after that one. zsh runs it at once.
- On Linux `(/bin/kill $$; print x)` ends the subshell too, as it is a part of the shell's process. With the builtin `kill`
  it goes on, as in zsh, but can then no longer `wait` for jobs that it started before.
- `^Z` does nothing on a subshell whose output goes to several files, as in `( sleep 20 ) >a >b`.
- `wait %1` in a subshell, for a job of the shell around it, says at once that the job is done, as in zsh. The status is
  always 0. In zsh it is that of the program that ran last.
- `ztie -d db/gdbm` keeps files in a format of zeta's own and cannot read those of zsh ([modules](MODULES.md#databases)).
- `zsh/newuser` and compiled modules of others cannot be loaded.
- Named references (`typeset -n`), namespaces and `zsh/random` belong to the version of zsh after 5.9.3. A part of the
  first two is there and is unfinished. Do not use them.
- `setopt CORRECT` asks about the names of commands, and `CORRECT_ALL` about those of files in the present folder. zsh
  asks about words with a path, such as `/usr/bni/id`, as well. Where several names are as near to the typed one, zeta
  can offer another than zsh.
- A shell in a process of its own, for `&`, `coproc` or `zpty`, on Windows also for `<( )`, does not know the table of
  `hash`, the list of `sched`, what `disable` took away, and the definitions of `compctl`.
- When the prompt on the left is wider than the screen, the one on the right (`RPROMPT`) is not shown. zsh puts it into the
  last line of the prompt.
- `zeta -lic 'COMMAND'` reads `.zlogout` before it runs an `EXIT` trap of the command, zsh after it.
- A completion function does not get the parameter `redirections`, and in `$((name` it is told of a command instead of an
  expression.

Completion was tried on 150 command lines that begin with 119 different words, `git`, `ssh`, `rsync`, `tar`, `make`, `grep`,
`find`, `kill`, `systemctl`, `apt` and `pip` among them. On Linux zeta offered the same as zsh 5.9.3 on all but four of them, and there
the difference is its own, such as an option or a parameter that only zeta has. The completion of `systemctl` and some
others came from the packages of Ubuntu. On Windows, where many of these programs are missing or
have fewer options, the lists were not compared with zsh.

Programs compared zeta with zsh 5.9.3 on thousands of made-up scripts, and some rare differences are known that are not
in this list. If one matters to you, please report it.

## What Windows cannot do

- **Stopped jobs.** Windows has no signals to stop and continue a program. `^Z` does nothing while a program runs, and
  `kill -STOP` on a program fails with `operation not supported`. Background jobs work.
- **Copies of a running shell.** `clone` says `not supported on this system`.
- **Signals from a subshell to the shell.** `$$` in `( )` is a number of the subshell's own, so `(kill $$)` ends only that.
- **FIFOs, device files, sticky bits.** `[[ -p ]]`, `[[ -b ]]`, `[[ -c ]]`, `[[ -S ]]`, `[[ -g ]]`, `[[ -u ]]` and `[[ -k ]]` are
  false. A FIFO that `mkfifo` of Git for Windows makes is known to the programs of Git only.
- **`<(...)` and `>(...)`** use temporary files: the command inside ends before the one outside starts.
- **Completions that ask a program.** The completion of `npm` comes from `npm` itself. On Windows it can end its lines with a
  carriage return, and then it says `parse error near 'elif'`. Without the Unix tools of Git on `PATH` some lists are shorter, those of
  `ls` and `grep` for example.
- **NUL characters from `zpty`.** The console drops them.
- **Shape of the cursor and marks around the prompt.** The console of Windows stands between zeta and the terminal and can
  replace such sequences by its own.
- **Names of time zones.** `TZ=Europe/Berlin` stands for the zone that is set in Windows. The long form
  `TZ=CET-1CEST,M3.5.0,M10.5.0/3` works.
- **Users and groups.** No `chown`, `chgrp` and `getcap`, and `~name` knows the present user only. Of `ulimit` there are
  the limits for time, memory and processes.
- **Names of files.** Windows does not allow `\`, `|`, `*`, `?` and some others in them. Paths start with a drive letter:
  `C:/Users`. Lists such as `PATH` are separated by `;`.

[The guide](GUIDE.md#5-on-windows) tells how zeta behaves there.
