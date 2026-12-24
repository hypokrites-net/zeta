# liminal-net

A copy of the Rust crate `liminal-net` 0.2.5 from <https://github.com/pcxmac-dev/liminal> at commit
384d9872918c3fa3d5d20dbebb82f1da084b0188, under its own licence, 0BSD (see [LICENSE](LICENSE)). zeta delivers
signals with it: on Unix it passes them on to `kill(2)`, on Windows it carries them over named pipes.

Left out here: its Python bridge, its command line program with the module `wrap` that only that program uses, and
its documents. The comments name two of those documents, `NETWORK.md` and `SIGNALS.md`, and `host.py`, the older
Python side of the same protocol; the documents are in that repository's `docs` folder.
