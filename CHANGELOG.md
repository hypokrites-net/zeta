## Unreleased

- xtask `--suites` fails a timed-out suite and continues after 300 seconds by default. Set `ZETA_SUITE_TIMEOUT_SECS` to a positive whole number of seconds. Native and zeta share the limit.

- `print -f` takes precedence over column layout, including when the format is attached to a clustered option, and the format is reused for the remaining arguments.

- Writing to a closed stdout that the command did not itself redirect reports `write error: bad file descriptor` and keeps status 0. Closing stdout on that command stays quiet.

- Builtin gaps are classified by required workflow in `docs/1.0-BUILTINS.md`. Each optional, platform-only and deferred row has a proposed disposition marked owner to confirm. `.zwc` stays with the private compile cache.

- Locked package licences and the staged function and notice files are checked against D21 in `docs/1.0-LICENCES.md`.

- The public build string is defined once (`0.1.1.0`); `target-*/` scratch directories stay untracked, and `REPORT.md` and `*.patch` handoff files stay out of release archives.

- Zeta now reads the default function library override (`ZETA_FPATH`) from the shell's startup environment so autoload can find functions such as `is-at-least`.
