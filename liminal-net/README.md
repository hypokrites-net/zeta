# liminal-net

A copy of the Rust library `liminal-net` 0.2.5, under its own licence, 0BSD (see [LICENSE](LICENSE)). The library
is not public elsewhere; all that zeta uses of it is here. zeta delivers signals with it: on Unix it passes them on to
`kill(2)`, on Windows it carries them over named pipes. The library calls its nodes and connections by names from
biology, such as hillock, dendrite, axon and synapse.

Left out here: its Python bridge, its command line program with the module `wrap` that only that program uses, and
its documents. Some comments name what is not here: the documents `NETWORK.md` and `SIGNALS.md`, and `host.py`, which
speaks the same protocol in Python.
