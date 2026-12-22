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

`autonamedirs` registers global scalar paths in interactive shells.
`pathdirs` searches PATH for eligible relative command and source paths.

These 44 names remain state only. Scripts can inspect their values, but
setting them does not activate the corresponding shell behavior.

```text
alwaystoend appendcreate autoparamkeys autoparamslash
autoremoveslash autoresume bgnice casepaths combiningchars
completealiases completeinword cshjunkiehistory dvorak
emacs flowcontrol globcomplete histallowclobber histbeep histfcntllock
ignoreeof listambiguous listbeep
listpacked listrowsfirst listtypes magicequalsubst mailwarning
menucomplete printeightbit privileged promptbang
promptcr promptsp recexact rmstarsilent rmstarwait shfileexpansion
shoptionletters singlecommand singlelinezle sunkeyboardhack
transientrprompt trapsasync vi
```
