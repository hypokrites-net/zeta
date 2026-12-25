"""Look through a tree that is about to become public for what must not be in it.

    python tools/check_public_tree.py TREE REPOSITORY

TREE is what tools/public-tree.sh wrote. REPOSITORY is the private one: a hash
that names a commit there is one of ours. Each find is a line
`file:line: kind: text`. The exit status is 1 when there is any.
"""

import os
import pathlib
import re
import subprocess
import sys
import urllib.parse

LIMIT = 1_000_000


def own_names():
    """The name of this account and of its home folder, asked of the system: none is written here."""
    names = {os.environ.get("USERNAME", ""), os.environ.get("USER", ""), pathlib.Path.home().name}
    shared = {"root", "user", "runner", "runneradmin", "admin", "administrator"}
    return sorted(re.escape(n) for n in names if len(n) > 2 and n.lower() not in shared)


# Kind, what it looks like. zsh's own suites are named D04parameter and the like:
# a word goes on behind the number there, so \b does not match.
WORDS = [
    ("task number", re.compile(r"\bT\d{2,4}[a-z]?(?![0-9A-Za-z])|\bt\d{3,4}(?=[_-])|(?<=[_-])t\d{3,4}\b")),
    ("decision number", re.compile(r"\bD(?:[1-9]\d?|\d{3})\b|\bO1\d\b|\(R\d\)|\bZ1-|[Oo]wner(?:'s)? decision")),
    (
        "name of an agent or another program",
        re.compile(
            r"\b(?i:aeon|aibtop|xiu|orinoco|arca|codex|grok|gemini|claude|anthropic|openai|openrouter|nemotron|copilot"
            r"|chatgpt|gpt-\d[\w.]*|fable)\b|\bLiminal\b"
        ),
    ),
    ("home folder", re.compile(r"[A-Za-z]:[/\\]+Users[/\\]+[\w.-]+|/mnt/[a-z]/Users/[\w.-]+|/home/[\w.-]+|\bOneDrive\b", re.I)),
    ("user name", re.compile("|".join(["pcxmac", "300025796", *own_names()]), re.I)),
    # Zeta is under the BSD 3-Clause licence.
    ("header with another licence", re.compile(r"SPDX-License-Identifier: *(?!BSD-3-Clause\b)[\w(]\S*")),
    ("link to a private repository", re.compile(r"github\.com[/:]+pcxmac-dev/[\w.-]*", re.I)),
    (
        "word of our own work",
        re.compile(r"zsh-forks|\b[Tt]he fork\b(?![/-]| fallback)|\bworktrees? of\b|target-(?:z\d|gemini|codex|claude)|option-consumers|docs/T\d|1\.0-[A-Z]{3}"),
    ),
]
# Where a find is right: kind, file, find. `liminal-net` is a library that zeta
# uses, and its licence says whose it is. Its repository is not public: no link.
ALLOWED = [
    ("user name", r"liminal-net/LICENSE", r"pcxmac"),
    ("name of an agent or another program", r"liminal-net/.*|THIRD-PARTY-NOTICES\.md", r"Liminal"),
    # Homes of nobody in tests and examples.
    ("home folder", r".*", r".*[/\\](?:me|you|user|ana|test|example|project(?:-area)?)"),
    # A test of the check for licences.
    ("header with another licence", r"xtask/tests/functions\.rs", r".*MPL-2\.0\",?"),
    # Rows of a table in a script.
    ("decision number", r"tools/whole/csv\.zsh", r"D[24]"),
    # Functions of zsh: an option, characters in hexadecimal and programs of others.
    ("decision number", r"functions/(?:_valgrind|define-composed-chars)", r"D[1-9]"),
    ("home folder", r"functions/_rclone", r"onedrive"),
    ("name of an agent or another program", r"functions/_htop", r"CoPilot"),
]
HASH = re.compile(r"(?<![0-9A-Za-z_#])[0-9a-f]{7,40}(?![0-9A-Za-z_])")
# Commits of zsh that the texts name.
ZSH_COMMITS = (
    "a37653f18db2cc0cc05378b3d6d21d95bcd6f7de",
    "83fbf204730b4f0900c40f5ef10a71edf929319e",
    "b028730f2476139d657ff4e329ff5c9a6f9781f7",
)
LINK = re.compile(r"!?\[[^\]\n]*\]\(\s*<?([^)\s>]+)>?[^)\n]*\)|^\s*\[[^\]\n]+\]:\s*<?([^\s>]+)")
# A file named in a comment or in backticks.
NAMED = re.compile(r"(?<![\w/.-])((?:docs|tools|functions|xtask|zeta|zeta-exec|zeta-lex|zeta-parse)/[\w./-]*\.(?:md|py|sh|rs|toml|list|tsv|txt))(?![\w*{/])")


def files(tree):
    return sorted(p for p in tree.rglob("*") if p.is_file() or p.is_symlink())


def text_of(path):
    data = path.read_bytes()
    try:
        return data.decode()
    except UnicodeDecodeError:
        return data.decode("latin-1")


def allowed(kind, name, found):
    return any(kind == k and re.fullmatch(where, name) and re.fullmatch(what, found) for k, where, what in ALLOWED)


def anchors(text):
    """The names GitHub gives to the headings of a page."""
    seen, out, fenced = {}, set(), False
    for line in text.split("\n"):
        if line.lstrip().startswith("```"):
            fenced = not fenced
        heading = None if fenced else re.match(r"#{1,6}\s+(.*?)\s*#*\s*$", line)
        if heading:
            words = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading[1])
            slug = re.sub(r"[^\w\- ]", "", words.lower()).replace(" ", "-")
            number = seen.get(slug, 0)
            seen[slug] = number + 1
            out.add(f"{slug}-{number}" if number else slug)
    return out


def dead_links(tree, path, text):
    """`(line, target)` of each link that leads nowhere in the tree."""
    fenced = False
    for number, line in enumerate(text.split("\n"), 1):
        if path.suffix == ".md":
            if line.lstrip().startswith("```"):
                fenced = not fenced
            # What stands in backticks is an example, not a link.
            plain = "" if fenced else re.sub(r"`[^`]*`", "", line)
            for link in LINK.finditer(plain):
                target = link[1] or link[2]
                if re.match(r"[a-z][a-z0-9+.-]*:", target, re.I):
                    continue
                place, _, anchor = target.partition("#")
                goal = path if not place else path.parent / urllib.parse.unquote(place)
                if not goal.exists() or not goal.resolve().is_relative_to(tree.resolve()):
                    yield number, target
                elif anchor and goal.suffix == ".md" and anchor not in anchors(text_of(goal)):
                    yield number, target
        for named in NAMED.finditer(line):
            inside = path.relative_to(tree).parts
            crate = tree / inside[0]
            # A crate names its own files from its own folder too.
            if not (tree / named[1]).exists() and not (crate / named[1]).exists():
                yield number, named[1]


def commits(repository, hashes):
    """Those of `hashes` that name a commit of the repository."""
    if not hashes:
        return set()
    asked = sorted(hashes)
    answer = subprocess.run(
        ["git", "-C", str(repository), "cat-file", "--batch-check=%(objecttype)"],
        input="\n".join(asked) + "\n", capture_output=True, text=True, check=True,
    )
    lines = answer.stdout.split("\n")
    # An abbreviation that several objects share counts as ours as well.
    return {h for h, line in zip(asked, lines) if line == "commit" or line == "tag" or line.endswith("ambiguous")}


def finds(tree, repository):
    out = []
    hashes = {}
    for path in files(tree):
        name = path.relative_to(tree).as_posix()
        if path.is_symlink():
            out.append((name, 0, "symbolic link", str(path.readlink())))
            continue
        size = path.stat().st_size
        if size > LIMIT:
            out.append((name, 0, "file over 1 MB", str(size)))
        text = text_of(path)
        for number, line in enumerate([name, *text.split("\n")]):
            for kind, pattern in WORDS:
                for found in pattern.finditer(line):
                    if not allowed(kind, name, found[0]):
                        out.append((name, number, kind, found[0]))
            for found in HASH.finditer(line):
                if not any(c.startswith(found[0]) for c in ZSH_COMMITS):
                    hashes.setdefault(found[0], []).append((name, number))
        for number, target in dead_links(tree, path, text):
            out.append((name, number, "dead link", target))
    ours = commits(repository, hashes)
    for found, places in hashes.items():
        for name, number in places:
            # In a page a hash that is not one of zsh's is suspect, whoever made it.
            page = name.endswith(".md") and name != "THIRD-PARTY-NOTICES.md"
            if found in ours or (page and re.search("[a-f]", found) and re.search(r"\d", found)):
                out.append((name, number, "commit hash", found))
    return sorted(set(out))


def main():
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    tree, repository = map(pathlib.Path, sys.argv[1:])
    found = finds(tree, repository)
    for name, number, kind, text in found:
        print(f"{name}:{number}: {kind}: {text}")
    total = files(tree)
    print(f"{len(total)} files, {sum(p.lstat().st_size for p in total)} bytes, {len(found)} finds")
    return 1 if found or not total else 0


if __name__ == "__main__":
    sys.exit(main())
