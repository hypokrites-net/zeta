# zeta

zeta is a command shell that behaves like [zsh](https://www.zsh.org) 5.9.3. It is written in Rust and runs on
Windows and Linux as a native program. It is for people who know zsh and want the same shell on both. Scripts, startup
files, completion functions and plugins written for zsh are meant to work in it unchanged. The
[plugins that were tried](docs/PLUGINS.md) do.

zeta is a project of its own. The developers of zsh do not make it and do not answer for it.

**This is an alpha, version 1.0.0a.** It is good enough to try, and it still has faults. Keep your present shell at
hand, and do not give it work that you cannot repeat.

## How far it is

zeta is measured with zsh's own test suites: 81 suites with 2,887 cases, taken from zsh's development version. A
suite passes when each of its cases gives what zsh expects.

| | Suites passed | Cases as expected | Cases that differ | Cases that cannot apply | Cases not run |
|---|---:|---:|---:|---:|---:|
| Linux | 71 of 81 | 2,793 | 82 | 0 | 12 |
| Windows | 64 of 81 | 2,750 | 112 | 14 | 11 |

All cases that differ but one ask for something newer than zsh 5.9.3.
[docs/COMPATIBILITY.md](docs/COMPATIBILITY.md) has each suite, each difference and what Windows cannot do.

It was tried on Windows 11 and on Ubuntu 24.04 inside WSL 2, both on x86-64. Other versions of Windows, other Linux
distributions, macOS and ARM computers were not tried.

## Main limits

- The folder `functions` has 1,199 of the 1,241 functions of zsh, with the completions of `git`, `ssh`, `tar` and more
  than 1,500 other commands. zsh itself has none for `cargo` or `docker`; such programs
  [bring their own](docs/GUIDE.md#completions-of-programs).
- On Windows zeta brings no `ls`, `sed` and the like. It uses those on `PATH`, for example the ones of Git for Windows.
- On Windows a running program cannot be suspended: `^Z` does nothing. There are no FIFOs, and `<(...)` goes through a
  temporary file.
- `exec >file` inside a function lets go of the old output only when the function ends. A program that waits for the
  end of that output waits as long.
- There is no restricted mode, and compiled modules made for zsh (`.so`, `.dll`) cannot be loaded.
- The hook `zshaddhistory` is not called.
- Making zeta the default shell was tested only with made-up settings, not yet on a real account.

## Building

There are no ready-made programs yet, so you build zeta yourself. You need Git, Rust 1.95 or newer from
[rustup](https://rustup.rs) and a C compiler: on Windows the "Desktop development with C++" part of the Visual Studio
Build Tools, on Linux `gcc`. It was built with Rust 1.99 and 1.100. The first build fetches the libraries that zeta
uses from crates.io. It took three to five minutes on the computer it was tried on.

On Linux type this first, in the same terminal. zeta does not take functions from a folder that others may change, and
on some systems your group may change each new folder:

```sh
umask 022
```

Then, on both systems:

```sh
git clone https://github.com/hypokrites-net/zeta
cd zeta
cargo build --release --locked -p zeta
```

On Windows clone into a folder below your home folder. On other drives every account can often change what is there.

## Trying it

This starts zeta without your startup files and without your history. It leaves your files alone and makes two small
folders of its own ([which](docs/GUIDE.md#what-zeta-writes)). Leave it with `exit`.

Linux:

```sh
target/release/zeta -f
```

Windows:

```powershell
target\release\zeta.exe -f
```

Without `-f` it reads the startup files of zsh, `.zshenv` and `.zshrc`, in your home folder, and uses the history file
that they name.

## Installing

Copy the program into a folder `bin` and the folder `functions` into `share/zeta` beside that `bin`.

Linux:

```sh
umask 022
mkdir -p ~/.local/bin ~/.local/share/zeta
cp target/release/zeta ~/.local/bin/
cp -r functions ~/.local/share/zeta/
```

Windows, in PowerShell:

```powershell
$zeta = "$env:LOCALAPPDATA\Programs\zeta"
mkdir -Force "$zeta\bin", "$zeta\share\zeta"
copy target\release\zeta.exe "$zeta\bin"
copy -Recurse functions "$zeta\share\zeta"
```

Then start `zeta` from that `bin`, or add the folder to your `PATH`. To remove zeta, delete what you copied
and [what it wrote](docs/GUIDE.md#what-zeta-writes).
To make it the shell that opens by default, and to go back, see
[the guide](docs/GUIDE.md#7-making-zeta-the-default-shell-and-going-back).

## Reporting a fault

Open an issue at <https://github.com/hypokrites-net/zeta/issues> with

- what `zeta --version` prints, and your system,
- a small script that shows the fault, run with `zeta -f`,
- what you got, and what zsh 5.9.3 gives if you have it.

For a security fault see [SECURITY.md](SECURITY.md).

## More

- [docs/GUIDE.md](docs/GUIDE.md): using zeta, Windows, startup files, history, the line editor
- [docs/PLUGINS.md](docs/PLUGINS.md), [docs/MODULES.md](docs/MODULES.md), [docs/CACHE.md](docs/CACHE.md)
- [CONTRIBUTING.md](CONTRIBUTING.md), [docs/TESTING.md](docs/TESTING.md), [docs/SOURCE-MAP.md](docs/SOURCE-MAP.md)
- [CHANGELOG.md](CHANGELOG.md)

## Licence

BSD 3-Clause, see [LICENSE](LICENSE). The library in `liminal-net` comes with zeta under its own licence, 0BSD
([liminal-net/LICENSE](liminal-net/LICENSE)). The files in `functions` are zsh's, under
[zsh's licence](functions/LICENCE). [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) has the notices of all others.
