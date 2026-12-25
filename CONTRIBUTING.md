# Contributing

Reports are as welcome as code. A good report is a script of a few lines that gives one answer in zsh 5.9.3 and another
in zeta.

## The rule

zeta does what zsh 5.9.3 does. Where the manual and the program differ, the program counts. Where zsh's own test suites
ask for something newer than 5.9.3, the suites count. A difference on purpose needs a reason, and a line in
[docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).

## Before you send a change

The branch `main` holds the current release, `dev` the work on the next one. Start from `dev`, and send a pull request to it.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run --locked -p xtask -- exec-corpus
cargo run --locked -p xtask -- exec-corpus --recorded
```

GitHub runs these five for each pull request and each push to `main` or `dev`, the first two with Rust 1.99.1. The
last two run zsh's own tests, which [docs/TESTING.md](docs/TESTING.md) says how to get.

- Each change of behaviour has a test that fails without it. Take the expected answer from zsh 5.9.3, not from zeta.
- No code may look for a test: no name of a test, no special case that only a test meets.
- Try it on Windows and on Linux, or say which one you could not try.
- A new library needs a good reason and a permissive licence. Run `cargo run -p xtask -- notices` after a change of
  `Cargo.lock`.
- `functions` holds files of zsh and stays as zsh has it. `liminal-net` is a copy of another project's library: please
  open an issue in place of a change.
- zsh's sources may be followed; they are under a permissive licence. Do not copy from shells under the GPL.

[docs/SOURCE-MAP.md](docs/SOURCE-MAP.md) shows where things are, [docs/TESTING.md](docs/TESTING.md) how to run zsh's own
suites and compare with zsh. With your change you agree to its publication under the licence of this repository,
[BSD 3-Clause](LICENSE).
