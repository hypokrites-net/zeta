# liminal-net

A copy of the Rust library `liminal-net` 0.2.5, under its own licence, 0BSD (see [LICENSE](LICENSE)). The library
is kept in a repository that is not public; what zeta uses of it is all here. zeta delivers signals with it: on Unix
it passes them on to `kill(2)`, on Windows it carries them over named pipes.

Left out here: its Python bridge, its command line program with the module `wrap` that only that program uses, and
its documents. The comments name two of those documents, `NETWORK.md` and `SIGNALS.md`, and `host.py`, the older
Python side of the same protocol. They are not public.
