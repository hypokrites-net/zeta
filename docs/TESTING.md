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
| `ZETA_ORACLE_ZSH` | the zsh to compare zeta with, called the oracle here; on Windows a path inside WSL, in the distribution named `Ubuntu`. Otherwise `zsh` from the path | `xtask oracle`, `xtask plugins --zshrc --oracle`, `xtask terminals --oracle`, `xtask keybench`, the programs `*_differential.rs` below, and the tests `option_effects` and `interrupts`, which then run that zsh in place of zeta |
| `ZETA_PLUGIN_DIR` | a folder with checkouts of zsh plugins, such as `zsh-autosuggestions` and `zsh-syntax-highlighting`, each under the name of its repository | `xtask plugins`, `xtask bench`, `xtask keybench`, and one test that runs only with `--ignored` |
| `ZETA_SUITE_TIMEOUT_SECS` | how long one suite of zsh may take | `xtask exec-corpus --suites`, `xtask exec-corpus --recorded`, `xtask oracle --exec --suites` |
| `ZETA_SUITE_JOBS` | how many suites of zsh run side by side. Otherwise as many as the computer has processors | `xtask exec-corpus --recorded` |

zsh's tests change with zsh. zeta is checked against those of one commit, and the counts that some tests expect are
those of that commit:

```sh
git clone https://github.com/zsh-users/zsh
git -C zsh checkout 83fbf204730b4f0900c40f5ef10a71edf929319e
export ZETA_ZSH_TEST_DIR="$PWD/zsh/Test"
```

On Windows, clone with `git -c core.autocrlf=false clone`, or the tests get the wrong line ends.

## zsh's suites

zeta runs the suites of zsh with zsh's own test driver:

```sh
cargo run --locked -p xtask -- exec-corpus
cargo run --locked -p xtask -- exec-corpus --suites all
cargo run --locked -p xtask -- exec-corpus --recorded
cargo run --locked -p xtask -- oracle --exec --suites A01grammar
```

The first runs selected cases and needs no zsh, the second whole suites, the third whole suites side by side against
their recorded results, the fourth one suite in zsh and in zeta. A zsh 5.9.3 fails some cases itself, those that ask for
something newer.

The suites `Y*`, `W02jobs` and `W03jobparameters` run in a second shell that drives zeta in a terminal. On Windows that
shell is zeta; on Linux it is `ZETA_ORACLE_ZSH`. A release up to 5.9.3 cannot do it for `Y*` and `W02jobs`: it has no
named references, which the driver uses. Set the variable to a zsh built from the development version, installed or in
its build tree after `make MODDIR="$PWD/Test/Modules" install.modules` there.

### The recorded results

`xtask/tests/suites.tsv` has a line for each suite: its cases, and how many of them give what zsh expects on Linux and
on Windows. `exec-corpus --recorded` runs all suites and ends with a line for each. It fails when a suite has fewer such
cases than its line says, when one did not finish, and when the suites and the lines are not the same ones. For a suite
with more such cases it names the line and the figure to change and does not fail. The table in
[COMPATIBILITY.md](COMPATIBILITY.md#zshs-test-suites) shows the same figures, and a test compares the two.

`exec-corpus --suites A06assign,B01cd --recorded` takes these suites only, and a file after `--recorded` is read in
place of the table. The suites that drive a terminal run one at a time, the others side by side. A suite that comes
out worse runs once more when the others have ended, alone, and that run counts.

Some cases of `W01history`, six of the selected ones among them, write to the terminal that the shell belongs to. Where
there is none, as in a job of a build server, they fail. On Linux
`script -q -e -c 'cargo run --locked -p xtask -- exec-corpus --recorded' /dev/null` gives them one.

## Plugins

Put checkouts of the plugins side by side into one folder, each under the name of its repository: `zsh-autosuggestions`,
`zsh-syntax-highlighting`, `zsh-completions`, `zsh-history-substring-search`, `zaw`, `zsh-apple-touchbar`, `fizsh`,
`antigen` and `powerline`. One that is missing counts as failed.

```sh
export ZETA_PLUGIN_DIR=/path/to/that/folder
cargo run --locked -p xtask -- plugins
cargo run --locked -p xtask -- plugins --zshrc
```

The first loads each plugin in a fresh shell, the second starts shells with a `.zshrc` that uses them.

## Measuring

`cargo run --release --locked -p xtask -- bench` measures operators of the language, `bench --plugins` the start with
plugins, and `keybench` how fast the line editor answers a key. Nothing else should run meanwhile: `keybench` ends with an
error when it cannot tell the answer to one key from that to the next.

## Comparing with zsh on made-up scripts

Three scripts make shell code up, run it in a zsh and in zeta, and list what differs. They were used on Linux with zsh 5.9.3.
The first number chooses the scripts, the second says how many:

```sh
python3 tools/compare-arithmetic.py 7 200 /path/to/zsh target/debug/zeta
python3 tools/compare-expansions.py 7 200 /path/to/zsh target/debug/zeta
python3 tools/compare-scripts.py 7 200 /path/to/zsh target/debug/zeta
```

`tools/compare-scripts.py --whole --help` tells how to do the same with the longer scripts in `tools/whole`. The
comparison itself has a test: `python3 tools/test_whole_scripts.py`.

The files `zeta-exec/src/tests/*_differential.rs` are programs of their own that ask zsh for the answers which the unit
tests expect. The head of each says how to build and run it.

## Function folders

zeta takes the shell functions from `functions` only when no other account may change that folder or replace one above
it. An interactive shell names a folder that it refused. After a clone with a umask of 002 `chmod -R go-w` helps, and a
folder on a Windows drive where all users may write does not pass.

`functions` is made by `sh tools/install-zsh-functions.sh ZSH_CLONE` from `tools/zsh-functions.list`. The clone needs the
tag `zsh-5.9.3`. `functions/README.md` is not from zsh, and the script leaves it alone.

`xtask/tests/functions.rs` compares the list with the folder and fails when a file names a licence that is not allowed
here: GPL, LGPL, MPL and others that ask for the same licence, OFL, and those that forbid commercial use. A line that only
looks like that, such as a completion that offers `gpl2` as a word, stands there in a list with the reason.

## Notices

`THIRD-PARTY-NOTICES.md` names every crate of `Cargo.lock`. After a change of `Cargo.lock` a test fails until
`cargo run -p xtask -- notices` has written that part of the file anew. It reads the sources that cargo keeps in its
home folder and uses no network.
