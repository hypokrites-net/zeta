# Option consumers at T354

Of 185 canonical names in `zeta-exec/src/builtins.rs`, 110 have direct
reads (including the history helper in `session.rs`). One more,
`aliasfuncdef`, contributes to the compile-cache key in `cache.rs` but
has no corresponding alias parser behavior. No fixed read names are
missing from the table. A read alone does not establish full compatibility.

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

These 74 names remain state only. Scripts can inspect their values, but
setting them does not activate the corresponding shell behavior.

```text
alwaystoend appendcreate autocd autonamedirs autoparamkeys autoparamslash
autoremoveslash autoresume bgnice caseglob casepaths chasedots
combiningchars completealiases completeinword continueonerror correctall cshjunkiehistory
dvorak emacs flowcontrol globalrcs globcomplete globstarshort
histallowclobber histbeep histfcntllock histlexwords histnofunctions histsavebycopy
histsavenodups ignoreeof incappendhistorytime kshtypeset listambiguous listbeep
listpacked listrowsfirst listtypes magicequalsubst mailwarning markdirs
menucomplete pathdirs pathscript posixcd posixjobs printeightbit
printexitvalue privileged promptbang promptcr promptsp pushdignoredups
pushdminus pushdsilent pushdtohome recexact rmstarsilent rmstarwait
shfileexpansion shinstdin shnullcmd shoptionletters singlecommand singlelinezle
sourcetrace sunkeyboardhack transientrprompt trapsasync verbose vi
warncreateglobal warnnestedvar
```
