## Unreleased

- The public build string is defined once (`0.1.1.0`); `target-*/` scratch directories stay untracked, and `REPORT.md` and `*.patch` handoff files stay out of release archives.

- Zeta now reads the default function library override (`ZETA_FPATH`) from the shell's startup environment so autoload can find functions such as `is-at-least`.
