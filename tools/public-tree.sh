#!/bin/sh
# Write the tree of the public repository from HEAD into a folder.
#
#     sh tools/public-tree.sh DIR
#
# DIR must be new or empty. Only what is committed goes in. The files named
# below stay out, and tools/check_public_tree.py then looks through the rest.
# The exit status is 1 when it finds something; the folder stays, to look at.
# Nothing is published. Python 3 is needed (PYTHON names another one).
set -eu

usage() {
    echo "usage: public-tree.sh DIR (new or empty)" >&2
    exit 2
}
[ $# -eq 1 ] && [ -n "$1" ] || usage
out=$1
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)

if [ -e "$out" ] || [ -L "$out" ]; then
    if [ ! -d "$out" ] || [ -n "$(ls -A "$out")" ]; then
        echo "public-tree.sh: $out is not an empty folder" >&2
        exit 2
    fi
fi
if [ -z "${PYTHON:-}" ]; then
    # On Windows `python3` can be a stub that only opens the store.
    for PYTHON in python3 python; do
        "$PYTHON" -c '' 2>/dev/null && break
    done
fi
"$PYTHON" -c '' || { echo "public-tree.sh: Python 3 is needed" >&2; exit 2; }

mkdir -p "$out"
out=$(cd "$out" && pwd)
# The tar goes through a file: in a pipe a failure of git would be lost.
tar=$(mktemp)
trap 'rm -f "$tar"' EXIT
# The bytes of the repository, whatever line ends this computer likes. The
# attribute files are honoured, and every one of them says LF.
git -C "$root" -c core.autocrlf=false -c core.eol=lf archive --format=tar HEAD -- . \
    ':(exclude)docs/T[0-9]*.md' \
    ':(exclude)docs/1.0-*.md' \
    ':(exclude)docs/MAP.md' \
    ':(exclude)docs/option-consumers.md' \
    ':(exclude)tools/remove_marks.py' \
    ':(exclude)tools/public-tree.sh' \
    ':(exclude)tools/check_public_tree.py' \
    ':(exclude)tools/test_public_tree.py' \
    ':(exclude)xtask/tests/internal_docs.rs' > "$tar"
(cd "$out" && tar -xf -) < "$tar"

"$PYTHON" "$here/check_public_tree.py" "$out" "$root"
