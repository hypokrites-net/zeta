# Where things are

The code follows the structure of zsh's, so it helps to have zsh's sources beside it.

| Folder | What it holds |
|---|---|
| `zeta-lex` | from text to words and signs |
| `zeta-parse` | from words to a tree of commands |
| `zeta-exec` | the shell: runs the tree, with parameters, builtins, jobs, history and the line editor |
| `zeta` | the program: its options, and what makes it the default shell |
| `liminal-net` | a library for signals between processes; zeta needs it on Windows, which has none |
| `functions` | zsh's shell functions for completion, hooks and git prompts, unchanged |
| `xtask` | tools for the developer: zsh's test suites, comparisons, measurements, notices |
| `tools` | scripts that make up shell code and compare two shells |

| Source of zsh | Here | What for |
|---|---|---|
| `Src/lex.c` | `zeta-lex/src/lib.rs`, `zeta-lex/src/word.rs` | words, quotes, substitutions, redirections |
| `Src/exec.c` (`gethere`) | `zeta-lex/src/heredoc.rs` | here-documents |
| `Src/parse.c` | `zeta-parse/src/lib.rs`, `zeta-parse/src/ast.rs`, `zeta-parse/src/compound.rs`, `zeta-parse/src/condition.rs` | the tree, loops and conditions |
| `Src/parse.c` (compiled files) | `zeta-exec/src/zwc.rs`, `zeta-exec/src/cache.rs` | `.zwc` files, and zeta's own cache |
| `Src/exec.c`, `Src/loop.c` | `zeta-exec/src/lib.rs`, `zeta-exec/src/redirect.rs` | running commands, redirections |
| `Src/jobs.c`, `Src/signals.c` | `zeta-exec/src/jobs.rs`, `zeta-exec/src/signals.rs`, `zeta-exec/src/netsig.rs` | jobs, pipelines, signals, traps |
| `Src/params.c` | `zeta-exec/src/params.rs`, `zeta-exec/src/subscript.rs` | parameters and indexes |
| `Src/subst.c` | `zeta-exec/src/expansion.rs`, `zeta-exec/src/modifiers.rs` | expansions |
| `Src/pattern.c`, `Src/glob.c` | `zeta-exec/src/pattern.rs`, `zeta-exec/src/glob.rs` | patterns and file names |
| `Src/math.c` | `zeta-exec/src/arithmetic.rs` | arithmetic |
| `Src/builtin.c` | `zeta-exec/src/builtins.rs`, `zeta-exec/src/output.rs` | builtins |
| `Src/hist.c` | `zeta-exec/src/history/mod.rs`, `zeta-exec/src/fc.rs` | history |
| `Src/init.c` | `zeta/src/main.rs`, `zeta-exec/src/session.rs` | start, startup files, the interactive loop |
| `Src/module.c`, `Src/Modules/` | `zeta-exec/src/modules.rs` and the folder of that name | modules |
| `Src/Zle/`, `Src/prompt.c` | `zeta-exec/src/zle/mod.rs` and its folder | the line editor, completion, prompts |
| the C library's time zones | `zeta-exec/src/zone.rs` | the zone that `TZ` names |
| the system | `zeta-exec/src/platform/mod.rs`, `zeta-exec/src/platform/unix.rs`, `zeta-exec/src/platform/windows.rs` | starting programs, files, terminals |
| `Test/` | `xtask/src/terminal.rs`, `xtask/src/execution.rs` | running zsh's suites |

## Two things that differ from zsh inside

- **Subshells.** zsh makes a copy of its process with `fork`. zeta runs `( ... )`, `$( ... )` and shell code in pipelines
  inside the same process, with a copy of the shell's state, or in another process that gets that state. Windows
  has no `fork`, and both systems use the same way.
- **Redirections.** They live in a table of the shell and are handed to a program when it starts. The descriptors of
  the shell's own process stay as they are.
