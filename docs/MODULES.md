# Modules

zsh keeps some of its commands in modules that `zmodload` loads. In zeta they are part of the program. A command of a
module still exists only once the module is loaded, as in zsh:

```sh
zmodload zsh/stat
zstat +size file
```

`zmodload` alone lists the loaded modules, and `zmodload -Fl zsh/datetime` what one of them has.

Some modules load by themselves when one of their commands or parameters is used. They are marked with "itself".

| Module | What for | Remarks |
|---|---|---|
| `zsh/attr` | extended attributes of files | |
| `zsh/cap` | capabilities of files | Linux only |
| `zsh/clone` | `clone`: a copy of the running shell on another terminal | Linux only |
| `zsh/compctl` | the older way to define completions | itself |
| `zsh/complete`, `zsh/computil` | what the completion system is made of | itself |
| `zsh/complist` | a menu of the completions, its colours and keys | |
| `zsh/curses` | windows in the terminal | |
| `zsh/datetime` | `strftime`, `$EPOCHSECONDS`, `$EPOCHREALTIME` | |
| `zsh/db/gdbm` | associations kept in a file | zeta has a format of its own, see below |
| `zsh/debug`, `zsh/example` | `mem` and others, and the example module | |
| `zsh/deltochar` | widgets that delete up to a character | |
| `zsh/files` | `mkdir`, `rm`, `mv`, `ln`, `chmod` and others as builtins | no `chown` and `chgrp` on Windows; `chmod` takes numbers only, as in zsh |
| `zsh/hlgroup` | groups of highlighting | |
| `zsh/langinfo` | names of days and months, the character set | |
| `zsh/mapfile` | files as an association | |
| `zsh/mathfunc` | `sin`, `sqrt`, `rand48` and others | |
| `zsh/nearcolor` | nearest colour of a terminal with few | |
| `zsh/net/socket`, `zsh/net/tcp` | local sockets and TCP | |
| `zsh/param/private` | `private` parameters | itself |
| `zsh/parameter` | `$functions`, `$commands`, `$options` and others | itself |
| `zsh/pcre`, `zsh/regex` | regular expressions | PCRE2 is part of zeta; `=~` loads the one it needs |
| `zsh/rlimits` | `limit`, `ulimit` | itself; Windows has three of the limits |
| `zsh/sched` | commands at a set time | itself |
| `zsh/stat` | `zstat` | |
| `zsh/system` | `sysread`, `syswrite`, `sysopen`, `zsystem flock` | |
| `zsh/termcap`, `zsh/terminfo` | what the terminal can do | itself |
| `zsh/watch` | who logs in and out | itself; nothing to see on Windows |
| `zsh/zftp` | an FTP client | |
| `zsh/zle`, `zsh/zleparameter` | the line editor | itself |
| `zsh/zprof` | how long functions take | |
| `zsh/zpty` | programs on a terminal of their own | |
| `zsh/zselect` | waiting for descriptors | |
| `zsh/zutil` | `zstyle`, `zformat`, `zparseopts`, `zregexparse` | itself |

## What is not there

- `zsh/newuser`, the questions that zsh asks at the first start without startup files.
- `zsh/ksh93` and `zsh/random`, which are newer than zsh 5.9.3. A third new one, `zsh/sleep` with the builtin `sleep`, is
  there.
- Modules of others. zeta cannot load `.so` or `.dll` files made for zsh.

## Databases

`ztie -d db/gdbm -f FILE NAME` ties an association to a file, but the file is in a format of zeta's own, not GDBM's.
zeta does not read databases that zsh made, and says so. A file may have 16 MiB and 100,000 keys.
