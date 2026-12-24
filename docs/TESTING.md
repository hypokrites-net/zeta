# Testing zeta

`cargo test --workspace --locked` needs nothing but this repository and the crates in `Cargo.lock`. Some tests read
zsh's own tests as well. Without that folder each of them passes and prints one line on the error stream:

```text
skipped upstream_chunks: ZETA_ZSH_TEST_DIR is not set: it names the folder Test of a zsh source tree (docs/TESTING.md)
```

## Variables

| Variable | What it names | Who reads it |
|---|---|---|
| `ZETA_ZSH_TEST_DIR` | the folder `Test` of a zsh source tree | the tests, `xtask exec-corpus`, `xtask oracle`, and zeta itself, which finds the shell functions of that tree through it when it has none of its own |
| `ZETA_ORACLE_ZSH` | the zsh to compare zeta with; on Windows a path inside WSL, in the distribution named `Ubuntu`. Otherwise `zsh` from the path | `xtask oracle`, `xtask plugins --zshrc --oracle`, the test `option_effects`, and the programs named `*_differential.rs` when they are built on their own |
| `ZETA_PLUGIN_DIR` | a folder with checkouts of zsh plugins, such as `zsh-autosuggestions` and `zsh-syntax-highlighting`, each under the name of its repository | `xtask plugins`, `xtask bench`, `xtask keybench`, and one test that runs only with `--ignored` |
| `ZETA_SUITE_TIMEOUT_SECS` | how long one suite of zsh may take | `xtask exec-corpus --suites`, `xtask oracle --exec --suites` |

zsh's tests change with zsh. zeta is checked against those of one commit, and the counts that some tests expect are
those of that commit:

```sh
git clone https://github.com/zsh-users/zsh
git -C zsh checkout a37653f18db2cc0cc05378b3d6d21d95bcd6f7de
export ZETA_ZSH_TEST_DIR="$PWD/zsh/Test"
```

On Windows, clone with `git -c core.autocrlf=false clone`, or the tests get the wrong line ends.

## zsh's suites

zeta runs the suites of zsh with zsh's own test driver:

```sh
cargo run --locked -p xtask -- exec-corpus
cargo run --locked -p xtask -- exec-corpus --suites all
cargo run --locked -p xtask -- oracle --exec --suites A01grammar
```

The first runs selected cases and needs no zsh, the second whole suites, the third one suite in zsh and in zeta.

The suites `Y*`, `W02jobs` and `W03jobparameters` run in a second shell that drives zeta in a terminal. On Windows that
shell is zeta; on Linux it is `ZETA_ORACLE_ZSH`. A release up to 5.9.3 cannot do it for `Y*` and `W02jobs`: it has no
named references, which the driver uses. Set the variable to a zsh built from the development version, installed or in
its build tree after `make MODDIR="$PWD/Test/Modules" install.modules` there.

## Comparing with zsh on made-up scripts

Three scripts make shell code up, run it in a zsh and in zeta, and list what differs. They were used on Linux with zsh 5.9.3.
The first number chooses the scripts, the second says how many:

```sh
python3 tools/compare-arithmetic.py 7 200 /path/to/zsh target/debug/zeta
python3 tools/compare-expansions.py 7 200 /path/to/zsh target/debug/zeta
python3 tools/compare-scripts.py 7 200 /path/to/zsh target/debug/zeta
```

`tools/compare-scripts.py --whole --help` tells how to do the same with the longer scripts in `tools/whole`.

## Function folders

zeta takes the shell functions from `functions` only when no other account may change that folder or replace one above
it. An interactive shell names a folder that it refused. After a clone with a umask of 002 `chmod -R go-w` helps, and a
folder on a Windows drive where all users may write does not pass.

`functions` is made by `sh tools/install-zsh-functions.sh ZSH_CLONE` from `tools/zsh-functions.list`. The clone needs the
tag `zsh-5.9.3`. `functions/README.md` is ours and stays.

`xtask/tests/functions.rs` compares the list with the folder and fails when a file names a licence that is not allowed
here: GPL, LGPL, MPL and others that ask for the same licence, OFL, and those that forbid commercial use. A line that only
looks like that, such as a completion that offers `gpl2` as a word, stands there in a list with the reason.

## Notices

`THIRD-PARTY-NOTICES.md` names every crate of `Cargo.lock`. After a change of `Cargo.lock` a test fails until
`cargo run -p xtask -- notices` has written that part of the file anew. It reads the sources that cargo keeps in its
home folder and uses no network.
