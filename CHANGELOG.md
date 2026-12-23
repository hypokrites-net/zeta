## Unreleased

- T1920: Failed redirections report the command's starting line on the shell's inherited stderr. Multiple outputs write in order so a later append to the same file keeps both copies.

- T1922r: `return` outside every function and sourced file is an `exit`, so no `always` block runs; typed at a prompt it only ends the line. An `always` block sees, and can clear, the error of a `break` or `continue` outside a loop or with a count below 1. `$pipestatus` is written by commands and pipelines that have ended: tests, arithmetic, assignments and jobs in the background leave it. An assignment as the last part of a pipeline takes the status before it.
- T1918: `whence -f` prints function definitions across output modes, `local` lists attributes and quoted values like `typeset`, empty tied arrays keep their listing spaces, and `print` accepts a second dash on option clusters.
- T1911: speed. The shell starts in 0.73 ms where it took 1.26 ms on Linux (zsh 5.9.3: 0.67 ms) and 1.3 ms sooner on Windows, more with a long `PATH`: the default `fpath` is searched for when something first asks for it, the default keymaps are built when an editor or `bindkey` needs them, and Windows loads its sockets library with the first connection. Loops with float parameters and math functions run two to four times as fast. No answer changes.
- T1921: a repeat behind a bare `*` (`*(#c1)`, `*#`, `a*(#c2)`) is a bad pattern, as in zsh 5.9.3; before, it matched.
- T1916: associative arrays give their keys and values in the order that zsh 5.9.3 gives them, that of its hash tables; before, they were sorted. `typeset -p` stays sorted, as in zsh.
- T1914: second round of arithmetic answers as in zsh 5.9.3: integer parameters keep the base of the last constant assigned with one, `^^=` leaves its parameter unchanged, an unexpanded `$` in math is an error (while `$` alone is the shell PID), `FORCE_FLOAT` makes unset names `0.`, and binary operators read a deferred left operand after the right operand.
- T1910: `CDPATH`/`cdpath`, `MODULE_PATH`/`module_path`, `FIGNORE`/`fignore`, `MAILPATH`/`mailpath` and `PSVAR`/`psvar` are colon-tied specials that keep the array and join the scalar from it, so an element may hold a colon. They are set empty when first asked for. An assignment that is the whole command applies its redirections while its values are expanded, so a math function's output goes to the file of `x=$(( g() )) > file`.
- T1917: prompt path escapes and printf follow zsh 5.9.3. A directory directly under the root keeps its slash (`%C` in `/tmp` is `/tmp`; `%-1C` in `/usr/lib` is `/usr`; `%0C` is the last part), `%x`/`%N` count path parts the same way, `%I`/`%i` inside `eval` match 5.9.3, a precision `*` with no argument means no precision, and only the first bad `%n` name is reported.
- T1915: parameter expansion takes its steps in the order of zsh 5.9.3. A count, a type and a test for being set are values that flags and operators go on with: `${(l:5:)#s}`, `${+s:+w}`, `${(U)+s}`, `${(Ut)a}`, `${#s:h}`. In double quotes `(j)` joins before an operator works (`"${(j:,:)a/1/x}"`), and `"${nope:-${(s.,.)y}}"` keeps its words. Empty words that `(qq)` or `(l:4:)` turn into text stay, `:q` leaves an empty value empty, and the first and last empty word of a split end the text beside them (`x${(s.,.)s}y`). `(q)`, `(b)` and `(Q)` count as in zsh and refuse the same mixtures, `(Q)` and `:Q` leave text with an open quote as it is, `(~)` makes the padding of `(l)` and `(r)` a pattern, padding comes before `(e)`, offsets can be followed by modifiers (`${s:2:h}`), and `${(P)a}` of an array takes the first name. An excerpt in a mathematics error has ten characters and then three dots. `tools/compare-expansions.py` compares made-up expansions of two shells: for three seeds 820, 869 and 875 of 4,000 differed from zsh, now 16, 27 and 35. 467 recorded cases.

- T1909: small arithmetic answers as in zsh 5.9.3: in `(( a[i++] += i ))` the right side is evaluated before the subscript's side effect, and `FORCE_FLOAT` makes plain numbers floating point, in `x=$(( 4 ))` too.

- T1913: a paste is one change, whatever pauses its bytes arrive with. On Windows a paste sent as soon as an empty line was accepted lost its marks, so it was inserted key by key and undo took back its last character alone; the console now passes escape sequences on until something runs. In the `emacs` keymap the start of an escape sequence waits for its rest, as in zsh 5.9.3; before, a pause of `KEYTIMEOUT` inside the mark of a paste typed the mark into the line. A signal during a paste that a widget reads runs its trap and the paste goes on.
- T1898: speed. Loops with arithmetic run four to seven times as fast as before on Linux and three times on Windows, array elements ten times, function calls twice, a cold `compinit` twice on Linux and 1.3 times on Windows, globs 1.3 times, and `read` over a file twice. Against zsh 5.9.3 arithmetic and cold `compinit` are level, arrays, globs and function calls faster, startup and warm `compinit` still slower. A shell without a prompt no longer watches the directories of `PATH`; it looks at their time stamps. Three answers are now those of zsh 5.9.3: `T[$x]=...` keeps an entry that the expansion of its key makes, `p$a` with an empty first element gives `p` as a word of its own, and in `$1[2]` the bracket is text.
- T1848: keys and highlights are as in zsh 5.9.3. Home, End and Delete are no longer bound by default (bind them in `.zshrc`), and `_` in `vicmd` is not bound either. Arrow keys follow the terminal's description and work in both keypad modes. The end of a completed word is bold until the suffix is kept or removed, and `zle_highlight` has zsh's defaults. `compstate[insert]=all` inserts the empty matches of `compadd -E` as spaces, unsetting `compstate[vared]` leaves the key, and a function from a compiled file is listed with its here-document as written.
- T1840: a script file, a sourced file and standard input are read and run command by command, as in zsh 5.9.3. A script with a syntax error on a later line runs what stands before it; before, it ran nothing. Aliases, options and functions of one line count for the next, `exit` ends a script before a broken line, and a file that grows or changes while it runs is followed. `-c` is parsed after the startup files, whose aliases and options count, and `preexec` runs in scripts. `unset 1a`, `${(P)x::=2}` with a bad name and `typeset a.b=1` are errors, `$x[1,2,3]` is no subscript, what `:s` inserts counts as in zsh, and only `return` gives a trap function a status that counts. On Linux a carriage return on standard input stays, as it did in files. 674 recorded cases.
- T1849: security: `unsetopt privileged` in a stage of a pipeline, as in `(unsetopt privileged; command) | cat`, gives up the rights of that stage alone. Before, the whole shell lost them, and `(UID=1; command) | cat` was refused. A shell with rights now starts a process for each stage but the last, as zsh does; a subshell that can have none is refused with a message and the shell keeps its rights. A privileged shell does not take `PS4` from the environment, and as `sh` or `ksh` it reads `/etc/suid_profile` and neither `.profile` nor `$ENV`. `UID`, `EUID`, `GID`, `EGID` and `USERNAME` are empty after `unset` until they are assigned, commands see the new value of an exported one, and the message about a local that could not be put back names its function. A subshell in its own process has its own traps and leaves the shell's jobs to the shell. On Linux `zpty -t` leaves the output unread, so a reader in another process misses nothing.
- T1841: security: `unsetopt privileged` gives up the rights of a setuid or setgid shell for good, in every spelling, and reports what it could not give up, as in zsh 5.9.3. Before, `emulate zsh +p` only turned the option off, and a setuid zeta took the rights back in background jobs. `UID`, `EUID`, `GID`, `EGID` and `USERNAME` make the system call of their name; before, all but `UID` did nothing. `(UID=1; command)` changes the subshell alone.
- T1796: the suffixes of completion behave as in zsh 5.9.3. `compadd -q`, `-r` and `-R` have their effect: a suffix goes away before the characters that `-r` lists, or the function of `-R` decides at the next key. Every widget keeps, settles or removes a suffix as zsh's does, `ZLE_REMOVE_SUFFIX_CHARS`, `ZLE_SPACE_SUFFIX_CHARS`, `SUFFIX_ACTIVE`, `SUFFIX_START` and `SUFFIX_END` work, and the text of `-P`, `-S`, `-i` and `-I` goes into the line unquoted. `compstate[vared]` holds the name that `vared` edits. Matches without a group are sorted whatever `-o` says and come before the other groups, `-1` and `-2` decide about repeated matches, and of an option given twice the first counts. The vi commands that start inserting switch to the keymap `main`, which may be `emacs`. 569 recorded cases.
- T1803: single quotes in the word of a double-quoted expansion stay (`"${x:-'a'}"`), and the words of `a=(name)` are no aliases, as in zsh 5.9.3. Assigning to a read-only parameter, a value of the wrong type in `typeset` and similar errors end the script, or the line typed at a prompt, where zeta went on with the next command. `ERR_RETURN` returns for an error inside `eval`. A search such as `${h[(I)[*]}` with a pattern that does not compile is no error. 889 recorded cases.
- T1795: subscripts work as in zsh 5.9.3 with every flag (`w`, `s`, `p`, `f`, `r`, `R`, `i`, `I`, `k`, `K`, `n`, `b`, `e`) on scalars, arrays and associations, in values, assignments, arithmetic, `unset` and `[[ -v ]]`: 335 recorded cases. `.`, `source` and startup files read `file.zwc` when it is not older than `file` or `file` is missing, including files that zsh compiled. An error in a sourced file ends that file with status 126 and no longer the script that sources it. A `break` in a sourced file no longer leaves a loop of the caller.
- T1793: an invalid parameter name (`integer 1a`, `read 1a`), `enable -p` with an unknown pattern and `logout` outside a login shell end a script, as in zsh 5.9.3; before, zeta went on with status 1. The flags of `compctl` change the matches.
- T1792: the fifteen widgets that were listed without an effect work, among them `recursive-edit`, `reset-prompt`, `run-help`, `where-is` and `accept-and-menu-complete`; `zle -R` shows its text and list.
- T1789: on Windows `zpty -d` ends a worker that ignores the close, with its children, after two seconds.
- T1788: a builtin of a module exists only once the module is loaded, as in zsh 5.9.3: without `zmodload` names such as `getcap`, `stat`, `clone` and `zselect` run the system's command. Scripts that relied on zeta loading `zsh/stat`, `zsh/system`, `zsh/datetime`, `zsh/zpty` and others by itself need a `zmodload` line. `alias`, `unalias`, `hash`, `umask`, `bindkey`, `zle`, `compctl`, `zmodload`, `echotc`, `vared`, `enable`, `zstat` and the builtins of the system, datetime, net, attr and files modules agree with 5.9.3 in 302 recorded cases, and new shells have the aliases `run-help` and `which-command`. `zlistattr` shows names with their `user.` prefix, and `zsetattr f x v` no longer adds it. On Windows a shell that ends while it starts a worker no longer leaves a suspended process that keeps the console open.
- T1782: `strftime`, `sysopen` and the other `sys` builtins, `zselect`, `zsystem`, `echotc`, `echoti`, `zformat`, `zstyle` and `zparseopts` checked against zsh 5.9.3 in 362 cases, 148 differences fixed.
- T1783: match specifications of completion read in full: several in one string and their order, anchors, ranges and classes, `x:`. With `compadd`, `compset` and `compstate` 271 cases agree with zsh 5.9.3.
- T1642: on Windows `/bin/sh`, `/bin/bash`, `/usr/bin/sh`, `/usr/bin/bash` and `/usr/bin/env` run the program of that name found on the path when no such file exists, also in a shebang line. `whence -p`, `type` and `[ -x ]` agree.
- T1772: `print`, `source`, `functions`, `autoload`, `unfunction`, `test`, `let`, `set`, `setopt` and `emulate` checked against zsh 5.9.3 in 372 cases: `set -s` and `-A`, patterns with `-m`, `functions -M`, listings of functions not loaded yet, options of `emulate`, and the messages of `test`.
- T1780: parameter expansion checked against zsh 5.9.3 in 697 cases, 110 differences fixed: errors in flags with their position, nested and indirect names, joining, splitting, quoting, sorting, padding, `(AA)=` and history modifiers.
- T1779: `jobs`, `wait`, `disown`, `kill`, `suspend` and `trap` checked against zsh 5.9.3 in 260 cases, 103 differences fixed: operands taken one by one, `wait` for a finished process after `jobs` or `wait`, `kill -q`, real-time signal names, how `trap` lists and resets, and the error messages.
- T1774: a hidden parameter keeps `-h` when declared again with the same type and loses it with another one.

- T1781: glob qualifiers and patterns checked against zsh 5.9.3 in 460 cases, 104 differences fixed: size units, ages cut down to whole units (they were rounded up), mode specifications, `T`, `n`, `p`, `=`, `%`, `l`, `d`, sorting by every key, `:u` and `:l`, and the error messages.
- `cd old new` goes to the current directory with the first `old` replaced by `new`, `chdir` is another name for `cd`, and `cd -` prints nothing in scripts, all as in zsh 5.9.3. `echotc cm` takes the line before the column. On Windows a script without a shebang runs with `sh` whatever `PATH` says, and `zpty` no longer reports empty lines when the console repaints a screen that was just cleared.

- On Windows, `usergroups` lists the groups of the user's token, `$GID` is the primary group's relative ID, a database tied with `ztie` is replaced while others read it, and `>(...)` works in every stage of a pipeline.

- `GLOB_COMPLETE`, `SINGLE_LINE_ZLE`, `COMBINING_CHARS` and `MAIL_WARNING` act as in zsh, so every option name has its effect. With `COMBINING_CHARS` off, as by default, a combining mark is shown as `<0301>`. New mail in `MAIL` or `MAILPATH` is reported before a prompt.

- `AUTO_NAME_DIRS` names the directory of a parameter set to an absolute path, and `PATH_DIRS` looks for `dir/command` below the `path` directories. Any option can be given as `--name` on the command line. Special parameters keep their type (`typeset +i UID` is refused) unless they are local and hidden with `-h`.

- Startup files run one command at a time as in zsh: an error skips the rest of its command or file, an alias or option takes effect from the next line, and a file with one very long command starts quickly. `sh` and `ksh` read `profile`, `.profile` and `$ENV`; `-s`, `+i` and other single letters work in any order and with `+`. Completion functions see `compstate[unambiguous]`.

- `alias +g`, `+r`, `+s`, `+m` and `alias +` list only the names, and an unknown option of `alias` or `unalias` is named in the error. `alias -L` warns about a name that cannot be written as a definition. A function whose name comes from an alias is refused unless `ALIAS_FUNC_DEF` is set. `nocorrect` with no command after it is a syntax error in `then` and `do` bodies too.

- Thirty options that only kept their value now act as in zsh 5.9.3. Some are on by default, so an interactive shell changes: output without a final newline is followed by an inverse `%` and the prompt starts on a new line (`PROMPT_SP`, `PROMPT_CR`), Tab inside a word completes the whole word (`COMPLETE_IN_WORD`), an ambiguous completion rings (`LIST_BEEP`), a completed `$name` that holds a directory gets a slash (`AUTO_PARAM_SLASH`), background jobs run at a lower priority (`BG_NICE`), a trap waits for the foreground command (`TRAPS_ASYNC`), and ^S stops the output of a Unix terminal (`FLOW_CONTROL`). `docs/option-consumers.md` lists them all.

- `COLUMNS` and `LINES` follow the terminal as in zsh: right after a foreground job ends (over a value you assigned), and from the start in `zeta -c` and scripts. A noninteractive shell keeps a size from its environment. `typeset +i COLUMNS` and other changes of their type are refused.

- Zeta reports the zsh release it follows, 5.9.3, in `ZSH_VERSION`, `ZSH_PATCHLEVEL`, `--version` and compiled files. `--version` shows no patch level, as zsh's releases do. The packaged functions are in `share/zeta/5.9.3`, and the library of zeta's own version comes before any other beside it. Conflicting options of `alias`, `zcompile` and `zmodload -A` and unknown options of `zsystem flock` give the text of 5.9.3.

- On Windows a temporary file whose random name belongs to a directory gets another name, up to 16 times. This covers the compile cache, `=(...)`, `<(...)`, `>(...)`, `fc` and the last stage of a pipeline. The error for a folder that cannot be written names the folder and the system's reason.

- Added `zselect` for descriptor readiness, `zsystem flock` and `zsystem supports`, expanded `sysparams`, and added `errnos` and named errors in `syserror`. Added `zsh/example` with its builtin, parameters and conditions.

- Added legacy ZLE completion rules with `compctl`, widget delegation with `compcall`, and `echotc` for termcap names. Added `hashinfo`, `mem` and `patdebug` for inspecting zeta tables and compiled patterns.

- Added `zsh/db/gdbm` with `ztie`, `zuntie`, `zgdbmpath` and `zgdbm_tied`. Tied associative arrays use zeta's own file format. Existing gdbm databases are incompatible.

- `zcompile` writes versioned `.zwc` digests (`-U`, `-z`, `-k`, `-R`, `-M`, `-c`, `-m`, `-a`). `zcompile -t` lists their functions and rejects a foreign or stale file. Autoload searches `name.zwc` and `dir.zwc` before a plain file when the digest is not older, and `autoload -w` loads a digest.

- Damaged `.zwc` files give zsh's errors and status, and never stop or exhaust the shell. Digests carry the version `5.9.3`. Files from zsh 5.9 to 5.9.3 and from the fork (`5.9.999.3-test`) load in zeta. A directory's digest comes before `name.zwc` unless it is older. `source` names damage in a sidecar as zsh does and stays silent about one of another version.

- Added `zsh/net/socket`, `zsh/net/tcp` and `zsh/zftp`. `zsocket` and `ztcp` return shell descriptors in `REPLY`. `zftp` supports named sessions, `ZFTP_*` parameters, directory operations and streamed file transfers.

- Added `zsh/curses` with `zcurses`, `ZCURSES_WINDOWS` and `ZCURSES_ATTRS`. The module draws buffered windows with VT escapes and uses the ZLE console for interactive input without linking ncurses.
- Added timed keypad input, SGR mouse reports and the lowercase `zcurses_windows` and `zcurses_attrs` array names.
- Added `zsh/pcre` with `pcre_compile`, `pcre_study`, `pcre_match`, byte offsets and named captures. The build links bundled 8-bit PCRE2 statically.
- Added `[[ string -pcre-match pattern ]]` and PCRE2 matching for `=~` under `RE_MATCH_PCRE`. Scalar subscripts now support `(w)` word selection.
- `bye` and `logout` leave the shell like `exit`. `logout` outside a login shell prints an error and returns status 1.
- `pushln` pushes a line onto the editor buffer stack. `getln` reads that stack (status 1 when it is empty) and accepts `-A`, `-c`, `-l`, `-n`, `-e` and `-E`.
- `vared` edits a parameter. When stdin is not a terminal it reads one line. Options include `-a`, `-A`, `-c`, `-e`, `-h`, `-p`, `-r`, `-M`, `-m`, `-i` and `-f`.
- `ttyctl -f` freezes the terminal settings and `ttyctl -u` unfreezes them. With no option, `ttyctl` reports whether the terminal is frozen.

- Added the `zsh/files` module with `chgrp`, `chmod`, `chown`, `ln`, `mkdir`, `mv`, `rm`, `rmdir`, `sync` and their `zf_` variants.
- Windows uses owner ACLs for modes and flushes open disk files for `sync`. Ownership changes report unsupported.
- Added `zsh/watch` (`log`, `watch`/`WATCH`, `WATCHFMT`, `LOGCHECK`), `zsh/sched` (`sched`) and `zsh/zprof` (`zprof`, `zprof -c`). Linux login records come from utmp. Windows `log` reports that login records are not supported. Scheduled commands run before the prompt. `zprof` reports per-function call counts and self and total time.

- Windows `umask` controls shell-created files. `limit`, `ulimit` and `unlimit` use job objects for child CPU time, process count and committed memory. Both platforms accept symbolic masks and `umask -S`.
- Added `zsh/cap` for Linux process and file capabilities. Windows reports `cap`, `getcap` and `setcap` as unsupported.
- Added the `zsh/attr` module (`zgetattr`, `zsetattr`, `zdelattr`, `zlistattr`). Names without a namespace are stored in `user.`. `-h` operates on a symlink itself. Linux uses the xattr syscalls. Windows uses NTFS alternate data streams.

- Added the `zsh/clone` module. On Linux `clone` opens a tty and starts an attached subshell in a new session. Windows reports that `clone` is not supported.

- xtask `--suites` fails a timed-out suite and continues after 300 seconds by default. Set `ZETA_SUITE_TIMEOUT_SECS` to a positive whole number of seconds. Native and zeta share the limit.

- Redirection targets expand braces when MULTIOS is set, and each name receives the output, including a nested empty alternative. With MULTIOS unset, the target is one literal filename.

- Aliases expand at token boundaries while a command is read, so an alias can open a command substitution that the caller closes. A quoted word does not match the unquoted alias, and POSIX_ALIASES leaves reserved words such as `!` as syntax.

- `print -f` takes precedence over column layout, including when the format is attached to a clustered option, and the format is reused for the remaining arguments.

- Writing to a closed stdout that the command did not itself redirect reports `write error: bad file descriptor` and keeps status 0. Closing stdout on that command stays quiet.

- Builtin gaps are classified by required workflow in `docs/1.0-BUILTINS.md`. All workflows remain in scope for 1.0. The gap list excludes implemented builtins, including `where` (equivalent to `whence -ca`). `.zwc` stays with the private compile cache.

- Locked package licences and the staged function and notice files are checked against D21 in `docs/1.0-LICENCES.md`.

- The public build string is defined once (`0.1.1.0`); `target-*/` scratch directories stay untracked, and `REPORT.md` and `*.patch` handoff files stay out of release archives.

- Zeta now reads the default function library override (`ZETA_FPATH`) from the shell's startup environment so autoload can find functions such as `is-at-least`.

- Added the `zsh/mapfile` module providing the special associative array `mapfile` to read, write, append, enumerate and unlink files by key.

- Added the `zsh/nearcolor` module to map `#RRGGBB` hex colours to the nearest 256- or 88-colour terminal palette entry in CIE Lab space when the terminal lacks truecolor support.

- Added the `zsh/hlgroup` module providing `.zle.hlgroups`, `.zle.sgr` and `.zle.esc` for named highlight groups, SGR parameter formatting, escape sequences, prompt `%H{group}` expansion and `region_highlight` styling.

- Added the `zsh/deltochar` module providing the `delete-to-char` and `zap-to-char` ZLE widgets with forward/backward repeat counts, kill-ring integration and undo support.

- Added the `zsh/param/private` module providing the `private` builtin for function-local parameters invisible to called functions, with `typeset` option support and rejection of `-g`, `-f` and `-x`.

- Added the `zsh/stat` module providing `zstat` and `stat` over Windows and Linux `std::fs` metadata with `-A`, `-H`, `-L`, `-n`, `-N`, `-o`, `-r`, `-s`, `-t`, `-T`, `-F`, `-g`, `-l`, `-f` and `+element` selection.
