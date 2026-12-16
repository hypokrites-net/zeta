## Unreleased

- Builtin gaps are classified by required workflow in `docs/1.0-BUILTINS.md`. Each optional, platform-only and deferred row has a proposed disposition marked owner to confirm. `.zwc` stays with the private compile cache.

- Locked package licences and the staged function and notice files are checked against D21 in `docs/1.0-LICENCES.md`.

- The public build string is defined once (`0.1.1.0`); `target-*/` scratch directories stay untracked, and `REPORT.md` and `*.patch` handoff files stay out of release archives.

- Zeta now reads the default function library override (`ZETA_FPATH`) from the shell's startup environment so autoload can find functions such as `is-at-least`.
