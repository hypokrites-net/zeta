# Using zeta

zeta is a shell for Windows and Linux that behaves like zsh 5.9.3. This page tells how to use it, where it keeps things,
and what is special on Windows. It does not explain the zsh language: the [manual of zsh](https://zsh.sourceforge.io/Doc/)
holds for zeta too, apart from [these differences](COMPATIBILITY.md).

## 1. Starting and trying zeta

Run `zeta` in a terminal for an interactive shell, `zeta script.zsh` to run a file, or `zeta -c 'echo hi'` to run a command string. With `-c`, the first argument after the string becomes `$0` and the rest become positional parameters.

To try zeta without your startup files and your history:

```sh
zeta -f
zeta -f -c 'echo $ZSH_VERSION'
```

`zeta -n script.zsh` checks the syntax of a file and runs nothing. `zeta --version` prints the version of zsh it follows
and its own, `zeta --help` all options.

Leave zeta with `exit`, or with `Ctrl-D` on an empty line.

### What zeta writes

zeta leaves your files alone, apart from the history file that you name in `HISTFILE`. It makes these of its own:

- `~/.liminal/ipc`: a key for signals between shells, on Linux only once a signal is sent, and on Windows a small file for
  each running shell. The name is that of the library [liminal-net](../liminal-net/README.md), which carries the signals,
- `~/.cache/zeta`, on Windows `%LOCALAPPDATA%\zeta\cache`: the [cache](CACHE.md) of parsed files, 64 MiB at most,
- beside the history file one with `.zeta-lock` after its name, such as `~/.zsh_history.zeta-lock`,
- `.zcompdump` in your home folder when `compinit` runs, as with zsh.

All can be deleted while no zeta runs. zeta makes a new key when it finds none; another program that contains
`liminal-net` may use the same one.

[Making zeta the default shell](#7-making-zeta-the-default-shell-and-going-back) writes more:

- the name of the old shell or profile, into `~/.local/state/zeta/default-shell`, on Windows
  `%LOCALAPPDATA%\zeta\default-shell`,
- on Linux a line in `/etc/shells`,
- on Windows a profile in each `settings.json` of Windows Terminal and a copy of the file as it was,
  `settings.json.zeta-backup`, and with `--import-psreadline` the file `%LOCALAPPDATA%\zeta\psreadline_history`.

`zeta --revert-default` undoes that, except for the line in `/etc/shells` and the copies.

Use `--emulate sh` (or `ksh`, `csh`, `zsh`) before other options to start in another mode, `-l` or `--login` for a login shell, and `+Z` to disable the line editor.

## 2. Startup and exit files

zeta reads startup files one command at a time, in zsh's order:

1. Global `zshenv` (always read, even with `-f` or `-d`).
2. User `.zshenv` (skipped with `-f` / `--no-rcs` or `PRIVILEGED`).
3. Login shells (`-l`, `--login`, or leading `-` in `argv[0]`): global `zprofile`, then user `.zprofile`.
4. Interactive shells: global `zshrc`, then user `.zshrc`.
5. Login shells: global `zlogin`, then user `.zlogin`.

Interactive login shells read user `.zlogout` then global `zlogout` before any `EXIT` trap, and `zshexit` last. By then the history is saved. Closing the terminal ends an interactive shell in the same way, with status 1. On Unix, `exec` replaces the shell without running logout files; on Windows, `exec` cannot replace the process, so logout files still run.

- **User directory:** `$ZDOTDIR` if set, otherwise `$HOME`. `ZDOTDIR` is re-read before each file, so `.zshenv` can redirect the rest. On Windows, if `HOME` is unset, zeta sets it from `USERPROFILE` with forward slashes (`USER` and `LOGNAME` default to `USERNAME`).
- **Global directory:** `/etc` on Linux. The zsh of Debian and Ubuntu has its files in `/etc/zsh`; zeta does not read those. On Windows the folder `zeta` in the folder for program data, normally `C:\ProgramData\zeta`; see below. Use `-d` / `--no-global-rcs` to skip global files after `zshenv`, or unset `RCS` / `GLOBAL_RCS` inside an earlier file.
- **sh / ksh mode:** login shells read `/etc/profile` and `~/.profile`; interactive shells read `$ENV` (or `/etc/suid_profile` when privileged).
- **Global files on Windows** (`zshenv`, `zprofile`, `zshrc`, `zlogin`, `zlogout`, `profile`) run for every user, so zeta reads them only if administrators own the folder and all that is in it and nobody else can change them. Otherwise it says so once and reads none. The folder does not exist until an administrator makes it, in a Command Prompt (`cmd`, not PowerShell) that was started as administrator:
  ```bat
  mkdir "%ProgramData%\zeta"
  icacls "%ProgramData%\zeta" /setowner *S-1-5-32-544
  icacls "%ProgramData%\zeta" /inheritance:r /grant *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F *S-1-5-32-545:(OI)(CI)RX
  ```
  The three numbers are the system, the administrators and the users in every language of Windows. zeta asks the system for the place and does not look at the variable `ProgramData`. A folder `\etc` on a drive or share is never read.
- **Compiled files** (`.zwc`, made by `zcompile`): if `file.zwc` exists and is not older than `file` (or `file` is missing), zeta reads it.

## 3. Plugins, modules and zsh's functions

**Plugins and themes** are loaded as in zsh: source their file in `.zshrc`, and add a folder with completion functions
to `fpath` before `compinit`:

```sh
fpath=(/path/to/zsh-completions/src $fpath)
autoload -Uz compinit && compinit
source /path/to/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh
```

Scripts see `ZSH_NAME=zsh` and `ZSH_VERSION=5.9.3`, and zeta's own `ZETA_VERSION`. [PLUGINS.md](PLUGINS.md) lists the
plugins that were tried.

**Modules** are part of the program and are loaded with `zmodload`. Modules of others, `.so` and `.dll` files, cannot be
loaded. [MODULES.md](MODULES.md) lists what there is.

**Shell functions.** At the start zeta looks for zsh's functions in this order:

1. in `FPATH`, if it is set, even to nothing, or else in `ZETA_FPATH` (with `;` between folders on Windows, `:` on Linux),
2. in `share/zeta/functions`, where `share` lies beside the folder of the program,
3. in `functions` beside the program, and in the source tree it was built in,
4. in `share/zsh` beside a `zsh` on `PATH`.

It takes a folder only if no other account can change it, the functions in it, or a folder above. An interactive shell
names a folder that it refused, with the reason. Links are passed over, such as those of Homebrew or NixOS. A folder that you
trust can always be added to `fpath` in `.zshrc`. Its functions are used then, and the shell
no longer names it, nor when `fpath` has another folder of yours with `compinit`.

The folder `functions` that comes with zeta has the functions of zsh 5.9.3: completion with the completions of more than
1,500 commands, `vcs_info`, `zmv`, `zcalc`, `run-help`, `edit-command-line`, `promptinit` with its themes and more. Load them
with `autoload -Uz NAME`, as in zsh. [Its page](../functions/README.md#what-is-left-out) lists the few that are left out.

### Completions of programs

Many programs are not known to zsh, such as `cargo`, `docker`, `gh`, `kubectl` or `systemctl`. They bring their own
completion. Often the program itself writes it. Put it into a folder of yours, in a file named after the command with `_`
in front:

```sh
mkdir -p ~/.zsh/completions
rustup completions zsh cargo > ~/.zsh/completions/_cargo
gh completion -s zsh > ~/.zsh/completions/_gh
```

Then add that folder to `fpath` in `.zshrc`, before `compinit`. On Debian and Ubuntu the packages put theirs into
`/usr/share/zsh/vendor-completions`:

```sh
fpath=(~/.zsh/completions /usr/share/zsh/vendor-completions(N) $fpath)
autoload -Uz compinit && compinit
```

## 4. History, completion and line editor

### History
- Defaults match zsh: `HISTSIZE=30`, `SAVEHIST=0`, and `HISTFILE` is unset until you set it in `.zshrc`.
- Set `HISTFILE=~/.zsh_history`, `HISTSIZE=5000`, and `SAVEHIST=5000` to keep history across sessions.
- Common options work: `APPEND_HISTORY`, `INC_APPEND_HISTORY`, `INC_APPEND_HISTORY_TIME`, `SHARE_HISTORY`, `EXTENDED_HISTORY`, `HIST_IGNORE_DUPS`, `HIST_IGNORE_ALL_DUPS`, `HIST_IGNORE_SPACE`, `HIST_REDUCE_BLANKS`, `HIST_EXPIRE_DUPS_FIRST`.
- `fc`, `history`, `r`, and `!` history expansion (`BANG_HIST`) work as in zsh.
- To choose which lines the history keeps, see [below](#keeping-lines-out-of-the-history).
- History files are saved privately and must be owned by your user account. On Windows, a file owned by `Administrators` (for example after an elevated session) is refused; point `HISTFILE` at a user-owned file.
- A history that cannot be locked is read without the lock, and one that cannot be read or saved is reported with its name. The shell starts all the same, and keeps its exit status. A file that could not be read is not replaced.
- Of a history over 64 MiB or 1,000,000 lines zeta reads the newest part.

### Keeping lines out of the history
Define a function `zshaddhistory`. It gets each line that you type, with its newline, before the line runs:

```zsh
# no very short lines, and none with a password
zshaddhistory() {
  emulate -L zsh
  local line=${1%$'\n'}
  (( $#line > 3 )) && [[ $line != *(password|token)* ]]
}
```

Its status decides:

| Status | The line |
|---|---|
| 0 | goes into the history |
| 1 | can be recalled until you type the next one, then it is gone |
| 2 | is in the history of this session, but is not added to the file |

- For several functions use `autoload -Uz add-zsh-hook; add-zsh-hook zshaddhistory NAME`. The first status that is not 0 counts.
- Use status 1 for secrets. `fc -W` and `fc -A` write the lines with status 2 too, and so does the end of the shell
  under `NO_APPEND_HISTORY`. That is so in zsh as well.
- An error in the function counts as status 1. `^C` while it runs takes the line back.
- `fc -p FILE` in the function sends this one line to another file, if `INC_APPEND_HISTORY`,
  `INC_APPEND_HISTORY_TIME` or `SHARE_HISTORY` is set.

### Completion
- Load zsh's completion system with `autoload -Uz compinit && compinit`. The first time that reads all functions, which can take ten seconds on Windows; later starts take what it wrote into `.zcompdump`. It has the completions of `git`, `ssh`, `tar` and more than 1,500 other commands; for those of `cargo` and others see [above](#completions-of-programs).
- Some completions run the program or tools such as `sed` and `awk` to learn what there is. On Windows they offer more with the Unix
  tools of Git on `PATH`. [Section 5](#5-on-windows) says what works without.
- Tab completes commands, paths, options, and variables; `COMPLETE_IN_WORD`, `AUTO_PARAM_SLASH`, `LIST_BEEP`, and `GLOB_COMPLETE` work as in zsh.
- Menu selection (`zmodload zsh/complist`), `zstyle`, `compadd`, `compset`, `compstate`, and legacy `compctl` are supported.
- Completed suffixes are highlighted in bold until kept or removed (`zle_highlight` defaults match zsh 5.9.3).
- When `LISTMAX` is exceeded, press `y`, `Space`, or `Tab` to show the list, or any other key to cancel.

### Line editor (ZLE)
- Uses the `emacs` keymap by default, or `viins` if `VISUAL` or `EDITOR` contains `vi` (unless `-o emacs` or `-o vi` is passed).
- Switch anytime with `bindkey -e` (emacs) or `bindkey -v` (vi); `bindkey` and `zle` manage bindings and custom widgets.
- Standard shortcuts work: `Ctrl-A`/`Ctrl-E`, `Ctrl-R` incremental search, `Ctrl-W`/`Ctrl-U`/`Ctrl-K`, `Ctrl-Y` yank, `Ctrl-_` undo, and arrow keys.
- `Home`, `End`, and `Delete` are unbound by default, as in zsh 5.9.3; bind them in `.zshrc` if you want them.
- Bracketed paste treats a pasted block as one undoable edit; `vared` edits a parameter inline, and `pushln`/`getln` manage the line stack.

## 5. On Windows

zeta brings no programs such as `ls`, `sed` or `grep`. It runs those of Windows and what is on `PATH`; Git for Windows has the
usual ones in its folder `usr\bin`.

If the folder of Git with `git.exe` (`cmd`, `bin` or `mingw64\bin`) is on `PATH` and no `ls` is, an interactive shell adds
that `usr\bin` as the last entry of `PATH` before it reads the startup files, also with `-f`. So `find`, `sort`, `tar`, `ssh`
and `curl` stay those of Windows, and scripts and `-c` keep the `PATH` they get. Programs started from the shell get the
longer `PATH`: a `make` that looks for `sh` finds the one of Git. `ZETA_NO_GIT_TOOLS=1`, set before zeta starts, switches
this off.

- **zsh's functions without Unix tools:** `compinit`, `compinstall`, `zmv` and the others that come with zeta call `mv`, `rm`,
  `mkdir`, `cat`, `grep` and a few more. When there is no such program on `PATH`, zeta does it itself, for these functions only and only
  in the forms that they use. In `compinstall` answer the question for the file with `~/.zshrc`: it takes a path that starts with a
  drive letter as one below your home folder.
- **Paths and lists:** zeta writes `HOME` with forward slashes and accepts drive-letter paths (`C:/...`). Path lists such as `PATH` and `FPATH` use `;` instead of `:`. A line for Unix such as `PATH=$HOME/bin:$PATH` works all the same.
- **`.exe` and scripts:** Native programs run via `CreateProcessW` and batch files via `cmd.exe`, using `PATHEXT` (`.EXE`, `.CMD`, `.BAT`, ...). Extensionless scripts run by their shebang, or with `sh` if none is present. Missing `/bin/sh`, `/bin/bash`, `/usr/bin/sh`, `/usr/bin/bash`, and `/usr/bin/env` fall back to the same program on `PATH`.
- **Arguments of `cmd`:** What follows `cmd /c` is cmd's own command text, as in PowerShell. A word without spaces reaches it bare, so `&`, `|`, `<`, `>`, `^` and `%` in it act there, even if they were quoted for zeta: `cmd /c echo 'a&b'` runs `b`. Put cmd's own `^` before them, as in `cmd /c echo 'a^&b'`, and take care with file names that hold such characters. Arguments of a batch file that is called by its name arrive as text.
- **Executable mark:** `chmod 755 file` of the module `zsh/files` marks files without an extension using a hidden part of the file (`file:zeta.x`, an alternate data stream of NTFS) for `[[ -x ]]` and command lookup; Windows itself ignores it, and non-NTFS copies or git checkouts drop it.
- **`/dev/null` and `/dev/tty`** work in redirections. The second is the console: `read x </dev/tty` in a widget of the line editor reads a line that is typed.
- **Time zone:** Without `TZ` zeta shows the time of the zone that is set in Windows. An exported `TZ` such as
  `CET-1CEST,M3.5.0,M10.5.0/3` or `UTC0` counts as in zsh. For a name such as `Europe/Berlin` Windows has no table, and zeta
  keeps to the zone of Windows.
- **Links:** `[[ -h ]]` and `[[ -L ]]` match symbolic links and junctions. `[[ -ef ]]` compares volume and file index (so hard links match). The search for zsh's functions passes over both.
- **Folder rights and globs:** `[[ -r ]]` and `[[ -w ]]` check Windows ACLs (and the read-only attribute for `-w`), and `[[ -O ]]`/`[[ -G ]]` check the owner and the primary group. Windows normally lets every account pass through a folder that it cannot read, so a pattern with a known name such as `*/file` can find a file in there, while `*/*` cannot list the folder.
- **Signals and `~/.liminal`:** Windows has no signals between processes, so zeta delivers them itself, with the library
  `liminal-net`. For that it keeps, on Linux too, a key in `~/.liminal/ipc/key`, which other programs with that library share, and while it
  runs a small file under `~/.liminal/ipc/signal-groups`. The file goes when the shell ends; what a killed shell leaves is
  removed by later ones. `LIMINAL_IPC_DIR` names another folder.
- **What Windows does not have:**
  - Signals that stop and continue a program: `^Z` does nothing while a program runs, and `kill -STOP` cannot stop one. Start a long job with `&` instead.
  - POSIX file types and bits: `[[ -b ]]`, `-c`, `-p`, `-S`, `-g`, `-u`, `-k` are always false, and there are no native FIFOs (`mkfifo`).
  - Streaming process substitution: `<(...)` and `>(...)` work via temporary files rather than `/dev/fd` pipes, so producers finish before consumers run.
  - `/bin/sh`, `/bin/bash` and `/usr/bin/env` are looked up on `PATH`, never in a folder `\bin` or `\usr` of the current drive.
  - Some Unix-only features: `getcap`, `clone`, `chown` and `chgrp` are unavailable, and `log` and `watch` see no logins. `$usergroups` holds the groups of the present user, with short numbers in place of the long ones of Windows. `FLOW_CONTROL`, `HIST_FCNTL_LOCK`, and `TRAPS_ASYNC` have no effect.

## 6. Differences from zsh 5.9.3

[COMPATIBILITY.md](COMPATIBILITY.md) has those that are known and that a user can meet. The most likely ones:

1. **`exec >file` inside a function** lets go of the old output only when the function ends. A program that reads that
   output through a pipe waits until then.
2. **An error in `let` gives status 2**, in 5.9.3 it is 1: `let '1/0'; echo $?`.
3. **Taking the read-only mark off a parameter ends the script**, 5.9.3 allows it: `typeset -r r=1; typeset +r r`.
4. **A negated function or `eval` does not trigger `ERR_EXIT` and `ZERR`**, in 5.9.3 it does: `setopt ERR_EXIT; f() { :; }; ! f`.
5. **Quotes in a pattern protect `/`:** `x=a/b; print -r -- ${x/'/'/q}` prints `aqb`, in 5.9.3 `a/b`.
6. **Some messages have the wording of newer versions of zsh**, such as `No such file or directory` with a capital letter.
7. **No restricted mode.** `zeta -r`, a program name that begins with `r`, and `setopt restricted` end the shell with
   `no support for restricted mode`, so that no shell only seems to be confined.
8. **Databases of `ztie -d db/gdbm`** are in a format of zeta's own. zeta does not read those that zsh made.

## 7. Making zeta the default shell (and going back)

These commands were tested with made-up settings and accounts, not yet on a real one. Look at what they would do first,
with `--dry-run`, and keep a terminal with your old shell open. They do not change your startup files or your history. They read them and list by file and line which modules, options or syntax zeta does not have.

**Linux:**

| Command | What it does |
|---|---|
| `zeta --install-default --dry-run` | says what would change and changes nothing |
| `zeta --install-default` | adds zeta to `/etc/shells`, saves the name of the old shell and runs `chsh` |
| `zeta --revert-default` | runs `chsh` with the saved shell |

If you may not write to `/etc/shells`, zeta prints a `sudo` command that adds the line and ends without changing anything. Run that command, then `zeta --install-default` again. The previous shell is saved in `$XDG_STATE_HOME/zeta/default-shell` (default `~/.local/state/zeta/default-shell`). Reverting leaves the `/etc/shells` entry for other users.

Run it as yourself: under `sudo` it would change the login shell of root, so it stops. The zeta binary and every folder above it must belong to you or to root and not be writable by everyone. For root itself they must belong to root and be writable by nobody else.

**Windows:**

| Command | What it does |
|---|---|
| `zeta --install-default --dry-run` | says what would change and changes nothing |
| `zeta --install-default` | adds a profile for zeta to the settings of Windows Terminal and makes it the default |
| `zeta --install-default --import-psreadline` | the same, and makes a history file from that of PowerShell, to load with `fc -R` |
| `zeta --revert-default` | puts the default profile from before back and removes that history file |

zeta changes the `settings.json` of every Windows Terminal it finds (from the Store, the preview, or installed without the Store) and keeps the comments in it, writes a `settings.json.zeta-backup` beside each file, and saves state in `%LOCALAPPDATA%\zeta\default-shell`.

## 8. When something goes wrong

- **Bad config or plugin:** start with `zeta -f` to skip your startup files, or run `zeta -n ~/.zshrc` to find syntax errors without executing anything.
- **Stale parse cache:** zeta caches parsed startup, sourced, and autoloaded files (`~/.cache/zeta` on Linux, `%LOCALAPPDATA%\zeta\cache` on Windows, 64 MiB cap). Test without it using `zeta --no-cache` (or `ZETA_NO_CACHE=1`), or clear it with `zeta --clear-cache`.
- **Missing module builtins:** module commands (`zstat`, `zpty`, `zselect`, `zsocket`, ...) only exist after `zmodload <module>`, as in zsh 5.9.3.
- **`function definition file not found`:** look at `print -l $fpath`. If it is empty, zeta found no functions or refused the folder; an interactive shell says why. On Linux `chmod -R go-w` helps, on the whole folder that you cloned or installed, for the folders above the functions count too. If it is not empty, the function may be one of [the few that are left out](../functions/README.md#what-is-left-out), or its plugin is not loaded.
- **History will not save on Windows:** check that `HISTFILE` is owned by your user account, not `Administrators`.
- **Terminal or display glitches:** run `ttyctl -u` if terminal modes are frozen, or start with `zeta +Z` to read lines without the editor. For odd characters around the prompt there is [a line for `.zshrc`](COMPATIBILITY.md#different-on-purpose). On Windows, `zpty -df NAME` ends a program started with `zpty` that hangs.
- **Performance or parse debugging:** set `ZETA_PARSE_STATS=1` to see at the end how often text of files was parsed, or load `zsh/zprof` (`zprof`) to profile shell functions.
- **Going back:** run `zeta --revert-default`. Without zeta: on Linux `chsh -s` with your old shell, for example
  `chsh -s /bin/bash`; its name is in `~/.local/state/zeta/default-shell`. On Windows choose another default profile in the
  settings of Windows Terminal, or put `settings.json.zeta-backup` back.
- **zeta is your login shell and does not start:** log in with another account or as root and run
  `chsh -s /bin/bash YOURNAME`. On Windows open another profile from the menu of Windows Terminal.
