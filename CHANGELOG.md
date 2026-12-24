# Changes

## 1.0.0a

The first public version, an alpha. It follows zsh 5.9.3.

- Runs scripts, command strings and standard input, with functions, pipelines, traps, arrays, arithmetic, expansions
  and file patterns as in zsh. `emulate` and `--emulate` switch to the ways of `sh`, `ksh` and `csh`.
- An interactive shell with zsh's line editor in emacs and vi mode, prompts, history and job control.
- zsh's completion system, `compinit`, runs unchanged. The folder `functions` has it with the completions of more than
  1,500 commands, and `vcs_info`, `zmv`, `zcalc`, `run-help` and the prompt themes
  ([what is left out](functions/README.md#what-is-left-out)).
- The modules of zsh 5.9.3 are built in, except `zsh/newuser` ([list](docs/MODULES.md)).
- Plugins written for zsh are loaded as they are ([those that were tried](docs/PLUGINS.md)).
- Parsed startup files and functions are kept in a cache, so the next start is faster ([how](docs/CACHE.md)).
- `zeta --install-default` makes zeta the default shell and `zeta --revert-default` goes back. Both were tested with
  made-up settings only.
- Runs natively on Windows and Linux. The numbers of zsh's own suites are in
  [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).

Known limits:

- Windows cannot suspend a program (`^Z`), has no FIFOs, and `<(...)` goes through a temporary file.
- `exec >file` inside a function lets go of the old output only when the function ends.
- No restricted mode, no compiled third-party modules, no `zshaddhistory` hook, and no databases of GDBM itself.
- Named references and other features newer than zsh 5.9.3 are unfinished.
- Tried on Windows 11 and on Ubuntu 24.04 in WSL 2 only.
