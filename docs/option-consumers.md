# Option consumers

At T354, 110 of 185 canonical names in `zeta-exec/src/builtins.rs` had
direct reads (including the history helper in `session.rs`). One more,
`aliasfuncdef`, contributes to the compile-cache key in `cache.rs` but
had no corresponding alias parser behavior. A read alone does not
establish full compatibility.

The audit compared literal `ShellOptions::contains` calls, including the
saved `opts` snapshot, and the history `opt` closure against `OPTION_NAMES`.
Indirect reads include cache flags, trap restoration, and the short option
letters in `params.rs`. Option listing, serialization, scope restoration,
defaults and user queries such as `[[ -o name ]]` count as bookkeeping.
User-supplied names can be unknown. Aliases and negations map through
`option_key` before lookup.

Before T354, `chaselinks` was one of 75 names without a specific read.
It now selects physical paths by default for `cd`, `pushd`, `popd` and
`pwd`. The last explicit `-L` or `-P` wins for that call where supported.
Changing the option affects the next `pwd` without rewriting `$PWD`.
On Windows, physical traversal resolves the target before taking its parent.

Directory option tests at T1192 confirmed existing reads for `posixcd`,
`pushdignoredups`, `pushdminus`, `pushdsilent`, and `pushdtohome`.
`autocd` now handles bare directory commands, and `chasedots` selects
physical resolution for directory operands containing `..`.

T1572 activated `printexitvalue` (builtin and function failures on
standard input), `verbose` (input lines echoed as read), `sourcetrace`,
`shnullcmd` and `warncreateglobal`. T1587 extended `warncreateglobal`
to parameters a function creates through arithmetic assignment (`(( x = 1 ))`,
`let`), reported as numeric like zsh setnparam; `read` and `for` loop
variables already warned through the ordinary assignment path.
T1592 activated `warnnestedvar`: a function that sets a parameter from an
enclosing scope warns as zsh check_warn_pm does (not for specials,
subscripted elements or typeset).

T1613r extended `continueonerror` to resume at the next input event after an
expansion error in a script or on standard input. `pathscript` searches PATH
for a bare script operand after checking the current directory.
`printexitvalue` reports failures from standard input, including foreground
external commands on Windows.

T1760 checked the 51 names that [GAPS](1.0-GAPS.md) called state only against
the code and zsh 5.9.3. Fifteen were already read: `appendcreate`,
`continueonerror`, `histlexwords`, `incappendhistorytime`, `listambiguous`,
`listpacked`, `listrowsfirst`, `listtypes`, `magicequalsubst`, `pathscript`,
`promptbang`, `rmstarsilent`, `rmstarwait`, `shfileexpansion` and
`warnnestedvar`. Thirty more now act, and so does `aliasfuncdef`:

| Options | Read in |
|---|---|
| `promptcr` `promptsp` `ignoreeof` `transientrprompt` `flowcontrol` | `zle/mod.rs`, `session.rs`, `zle/terminal/unix.rs` |
| `alwaystoend` `autoparamkeys` `autoparamslash` `autoremoveslash` `completealiases` `completeinword` `listbeep` `menucomplete` `recexact` | `zle/completion.rs` |
| `emacs` `vi` `privileged` `shoptionletters` `singlecommand` | `builtins.rs`, `session.rs`, `params.rs` |
| `cshjunkiehistory` `histallowclobber` `histbeep` `histfcntllock` | `history/`, `zle/editor/history.rs` |
| `autoresume` `bgnice` `trapsasync` | `lib.rs`, `jobs.rs`, `signals.rs` |
| `aliasfuncdef` `casepaths` `dvorak` `printeightbit` `sunkeyboardhack` | `alias_scan.rs`, `glob.rs`, `session/correction.rs`, `expansion.rs`, `session.rs` |

Without `aliasfuncdef` zsh 5.9.3 prints a second line, ``parse error near `()'``, after
``defining function based on alias``. zsh's current sources and test suite dropped
that line, and zeta prints the first one only.

The tests are `zeta/tests/option_effects.rs` (run it with `ZETA_ORACLE_ZSH`
set to a zsh to check the expected text) and `zeta-exec/src/zle/tests/options.rs`.
Three of these have no effect on Windows, whose system lacks the means:
`flowcontrol` (the console gives ^S to the editor), `histfcntllock` (the lock
file is always used) and `trapsasync` outside subshells (no signals from
other programs reach a waiting shell). `privileged` there only skips the
user's startup files. With an empty prompt on piped input, `promptsp` writes
no mark because zeta shows no prompt there either.

T1771 added four consumers checked against zsh 5.9.3.

- With `globcomplete`, Tab cycles through pattern matches. With
  `completeinword` the extra wildcard goes at the cursor. Without
  `globcomplete`, expand-or-complete inserts the expanded filenames together.
- `singlelinezle` scrolls the buffer horizontally and marks the hidden
  parts with `<` and `>`.
- `combiningchars` joins a base character and its marks for display,
  character motion and deletion. Otherwise a mark appears as e.g. `<0301>`.
- Before a prompt, `MAILCHECK` controls checks of `MAILPATH` or, if empty,
  `MAIL`. New mail is reported with either setting of `mailwarning`.
  Enabling it also reports mail accessed since the last check.

These 2 names remain state only. Scripts can inspect their values, but
setting them does not activate the corresponding shell behavior.

```text
autonamedirs pathdirs
```

| Name | zsh 5.9.3 | Why it is left |
|---|---|---|
| `autonamedirs` | A parameter set to an absolute path names that directory at once | T1645 |
| `pathdirs` | A command with a slash is also looked up below the `path` directories | T1645 |
