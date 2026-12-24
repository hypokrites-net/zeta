# Shell functions of zsh

These are the shell functions of [zsh](https://github.com/zsh-users/zsh) 5.9.3, tag `zsh-5.9.3`, commit
`b028730f2476139d657ff4e329ff5c9a6f9781f7`: completion with the completions of more than 1,500 commands, `vcs_info`, `zmv`,
`zcalc`, `run-help`, the prompt themes and more. They are copied unchanged and keep zsh's names. zeta finds this folder
by itself ([how](../docs/GUIDE.md#3-plugins-modules-and-zshs-functions)).

They are under zsh's licence, see [LICENCE](LICENCE). [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md#shell-functions-of-zsh)
names the files that say something about copyright or licence themselves.

zsh keeps them in some 40 folders below `Completion` and `Functions`, and its installer puts them all into the one
folder `share/zsh/5.9.3/functions`. So it is here: no two of them have one name.

## What is left out

zsh installs 1,241 of these files, on every system the same. 1,199 of them are here. Left out are:

| Files | Why |
|---|---|
| `_darcs`, `_osc`, `_qdbus`, `_zypper` | They are under the GNU General Public License. |
| `_bittorrent` | Most of its descriptions come from manual pages of Debian, whose licence it does not name. |
| `_initctl` | It is based on a script of someone else, whose licence it does not name. |
| The 11 files of `Completion/AIX` | They are for programs of AIX, where zeta does not run. |
| 23 of the 25 files of `Completion/Solaris` | They are for programs of Solaris, where zeta does not run. `_dtrace` is here, since macOS has that program too, and `_zones`, since the completions of `ps`, `pgrep` and `lsof` name it. |
| `test-repo-git-rebase-apply`, `test-repo-git-rebase-merge` | They are scripts for testing `vcs_info`, not functions. |

`Functions/Example` and `Functions/Compctl` hold examples that zsh does not install either.

## How the folder is made

`sh tools/install-zsh-functions.sh ZSH_CLONE` writes it anew from a clone of zsh. `tools/zsh-functions.list` names the
files.
