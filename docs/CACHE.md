# The cache of parsed files

Reading a large `.zshrc` with plugins means parsing thousands of lines at each start. zeta keeps the parsed form of
startup files, of files read by `source` and `.`, and of functions found through `fpath`. The next shell takes that form
and does not parse the file again. What the file does is still done each time.

Some commands are parsed at each start all the same: one with a word that is the name of an alias at that moment, and
all that follow a command which changes how text is read, such as `setopt RC_QUOTES`. zsh and zeta begin with the
aliases `run-help` and `which-command`.

There is nothing to set up. A changed file is noticed at the next reading, because its content is part of the key
under which its parsed form is kept. So are the version of zeta, the options that change how text is parsed, and the
aliases.

| System | Folder |
|---|---|
| Linux | `$XDG_CACHE_HOME/zeta`, otherwise `~/.cache/zeta` |
| Windows | `%LOCALAPPDATA%\zeta\cache` |

It grows up to 64 MiB. Then the entries that were not used for the longest time go.

| Command | What it does |
|---|---|
| `zeta --clear-cache` | empties it and prints where it is |
| `zeta --no-cache` | starts a shell that neither reads nor writes it |
| `export ZETA_NO_CACHE=1` | the same for all shells started from here |
| `unsetopt ZETA_COMPILE_CACHE` | switches it off in this shell from here on |
| `ZETA_PARSE_STATS=1 zeta -c 'source file'` | tells at the end how often text of files was parsed |

`--clear-cache` looks for the folder as the environment says at that moment. If your `.zshrc` sets `XDG_CACHE_HOME`,
export it and run the command from that shell.

The folder belongs to you alone, and an entry is used only if its checksum is right. When something is wrong with an
entry or the folder, zeta parses the file as if there were no cache.

## Files made by zcompile

`zcompile file` writes `file.zwc`, as in zsh, and zeta reads such files, those of zsh 5.9.3 too. If `file.zwc` is not
older than `file`, it is used. These files have nothing to do with the cache, and the switches above do not change
what happens with them.
