#!/bin/sh
# Write the folder `functions`: zsh's own shell functions that completion,
# prompts and hooks need, and zsh's licence. They come from a clone of
# https://github.com/zsh-users/zsh, unchanged. zsh-functions.list names them:
# each file on it is under that licence. Run with sh, on Windows Git's.
set -eu
: "${1:?usage: sh install-zsh-functions.sh ZSH_CLONE [FOLDER]}"
# The state of zsh's repository on 2026-09-06, a development version after
# release 5.9.3.
revision=a37653f18db2cc0cc05378b3d6d21d95bcd6f7de
tools=$(cd "$(dirname "$0")" && pwd)
clone=$1
folder=${2:-$tools/../functions}
# The folder is replaced: only one that this script made, or a new one.
if [ -e "$folder" ] && [ ! -f "$folder/is-at-least" ]; then
    echo "$folder is there and holds no shell functions of zsh" >&2
    exit 1
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
set --
while IFS= read -r path; do
    set -- "$@" "$path"
done < "$tools/zsh-functions.list"
git -C "$clone" -c core.autocrlf=false archive "$revision" LICENCE "$@" > "$tmp/functions.tar"
tar -xf "$tmp/functions.tar" -C "$tmp"
rm -rf "$folder"
mkdir -p "$folder"
for path in LICENCE "$@"; do
    cp "$tmp/$path" "$folder/${path##*/}"
done
