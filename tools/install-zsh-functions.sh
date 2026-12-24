#!/bin/sh
# Write the folder `functions`: the shell functions of zsh 5.9.3 and zsh's
# licence. They come from a clone of https://github.com/zsh-users/zsh,
# unchanged. zsh-functions.list names them; functions/README.md says which ones
# are left out and why. Run with sh, on Windows Git's.
set -eu
: "${1:?usage: sh install-zsh-functions.sh ZSH_CLONE [FOLDER]}"
# The tag zsh-5.9.3.
revision=b028730f2476139d657ff4e329ff5c9a6f9781f7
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
git -C "$clone" -c core.autocrlf=false archive "$revision" LICENCE Completion Functions > "$tmp/zsh.tar"
mkdir "$tmp/zsh" "$tmp/functions"
tar -xf "$tmp/zsh.tar" -C "$tmp/zsh"
cp "$tmp/zsh/LICENCE" "$tools/../functions/README.md" "$tmp/functions"
# As zsh's own `make install` does it: all in one folder.
(cd "$tmp/zsh" && xargs sh -c 'cp "$@" "$0"' "$tmp/functions") < "$tools/zsh-functions.list"
chmod 644 "$tmp/functions"/*
# The two more are the licence and the page about the folder.
if [ $(($(ls "$tmp/functions" | wc -l))) -ne $(($(wc -l < "$tools/zsh-functions.list") + 2)) ]; then
    echo "two files of zsh have one name" >&2
    exit 1
fi
rm -rf "$folder"
mkdir -p "$folder"
cp "$tmp/functions"/* "$folder"
