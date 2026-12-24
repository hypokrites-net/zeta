"""Tests for tools/public-tree.sh: each kind of mark is planted once.

    python -m unittest discover -s tools -p test_public_tree.py

A scratch repository with the script, its check and a few clean files stands
for the real one. It needs git, sh and tar.
"""

import pathlib
import shutil
import subprocess
import tempfile
import unittest

TOOLS = pathlib.Path(__file__).resolve().parent
CLEAN = {
    "README.md": "# Zeta\n\nSee [the guide](docs/GUIDE.md#first-steps) and `docs/GUIDE.md`.\n"
    "[The web](https://example.org/gone.md) is not looked at, `[a](b)` is code.\n",
    "docs/GUIDE.md": "# Guide\n\n## First steps\n\nSuites D04parameter and T.\nzsh a37653f18db2cc0cc05378b3d6d21d95bcd6f7de.\n",
    "zeta/src/main.rs": "// Like docs/GUIDE.md, src/main.rs and 0xdeadbeef.\nfn main() {}\n",
    # Left out of the public tree, so what they say does not matter.
    "docs/T62.md": "T62, D105\n",
    "docs/1.0-COMPAT.md": "T62, D105\n",
    "docs/1.0-CHANGELOG.md": "T62, D105\n",
    "docs/MAP.md": "Xiu\n",
    "docs/option-consumers.md": "T62\n",
    "tools/remove_marks.py": "# T62\n",
    "xtask/tests/internal_docs.rs": "// T62\n",
}


class PublicTree(unittest.TestCase):
    def setUp(self):
        self.folder = pathlib.Path(tempfile.mkdtemp(prefix="zeta-public-tree-"))
        self.addCleanup(shutil.rmtree, self.folder, ignore_errors=True)
        self.repo = self.folder / "repo"
        self.count = 0
        for name, text in CLEAN.items():
            self.put(name, text)
        (self.repo / "tools").mkdir(exist_ok=True)
        for name in ("public-tree.sh", "check_public_tree.py", "test_public_tree.py"):
            (self.repo / "tools" / name).write_bytes((TOOLS / name).read_bytes().replace(b"\r\n", b"\n"))
        self.git("init", "-q")
        self.commit()

    def git(self, *words):
        own = ["-c", "user.name=test", "-c", "user.email=test@example.org", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=true",
               "-c", "core.safecrlf=false"]
        done = subprocess.run(["git", *own, *words], cwd=self.repo, capture_output=True, text=True, check=True)
        return done.stdout.strip()

    def put(self, name, text):
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode())

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")

    def write_tree(self, out=None):
        self.count += 1
        out = out or self.folder / f"out{self.count}"
        done = subprocess.run(["sh", "tools/public-tree.sh", out.as_posix()], cwd=self.repo, capture_output=True, text=True)
        return done.returncode, done.stdout + done.stderr, out

    def test_a_clean_tree_holds_all_but_the_internal_files(self):
        status, said, out = self.write_tree()
        self.assertEqual(status, 0, said)
        here = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file()}
        self.assertEqual(here, {"README.md", "docs/GUIDE.md", "zeta/src/main.rs"})
        self.assertEqual((out / "README.md").read_bytes(), CLEAN["README.md"].encode())

    def test_only_what_is_committed_is_written(self):
        self.put("docs/new.md", "new\n")
        self.put("README.md", "changed\n")
        status, said, out = self.write_tree()
        self.assertEqual(status, 0, said)
        self.assertFalse((out / "docs/new.md").exists())
        self.assertEqual((out / "README.md").read_bytes(), CLEAN["README.md"].encode())

    def test_the_folder_must_be_new_or_empty(self):
        empty = self.folder / "empty"
        empty.mkdir()
        self.assertEqual(self.write_tree(empty)[0], 0)
        full = self.folder / "full"
        full.mkdir()
        (full / "mine").write_text("kept")
        self.assertEqual(self.write_tree(full)[0], 2)
        self.assertEqual([p.name for p in full.iterdir()], ["mine"])
        self.assertEqual(self.write_tree(full / "mine")[0], 2)
        self.assertEqual((full / "mine").read_text(), "kept")

    def test_each_mark_is_found(self):
        ours = self.git("rev-parse", "HEAD")
        agent = "name of an agent or another program"
        planted = [
            ("task number", "// T507: the first key"),
            ("task number", "fn t1914_answers() {}"),
            ("decision number", "// as D105 says"),
            (agent, "// Xiu starts it"),
            (agent, "// AEON"),
            (agent, "// asked Codex"),
            (agent, "// by Grok"),
            (agent, "// by Gemini"),
            (agent, "// Orinoco"),
            (agent, "// Co-Authored-By: Claude"),
            (agent, "// Liminal"),
            ("home folder", "// /home/jane/zsh"),
            ("home folder", "// C:/Users/jane/zsh"),
            ("home folder", "// C:\\\\Users\\\\jane"),
            ("home folder", "// /mnt/c/Users/jane"),
            ("user name", "// github.com/pcxmac-dev"),
            ("header with another licence", "// SPDX-License-Identifier: 0BSD"),
            ("link to a private repository", "// github.com/pcxmac-dev/liminal"),
            ("commit hash", f"// since {ours}"),
            ("commit hash", f"// since {ours[:7]}"),
            ("dead link", "// see docs/GONE.md"),
            ("dead link", "// see docs/MAP.md"),
        ]
        for number, (kind, line) in enumerate(planted):
            with self.subTest(line):
                name = f"zeta/src/planted{number}.rs"
                self.put(name, f"// one\n{line}\n")
                self.commit()
                status, said, _ = self.write_tree()
                self.assertEqual(status, 1, said)
                self.assertIn(f"{name}:2: {kind}: ", said)
                self.git("rm", "-q", "-f", name)
        pages = [
            ("dead link", "[a](GONE.md)"),
            ("dead link", "[a](GUIDE.md#second-steps)"),
            ("dead link", "[a](1.0-COMPAT.md)"),
            ("dead link", "[a](../../outside.md)"),
            ("dead link", "[a]: GONE.md"),
            ("commit hash", "since 0a1b2c3"),
        ]
        for kind, line in pages:
            with self.subTest(line):
                self.put("docs/planted.md", f"# A\n{line}\n")
                self.commit()
                status, said, _ = self.write_tree()
                self.assertEqual(status, 1, said)
                self.assertIn(f"docs/planted.md:2: {kind}: ", said)
                self.git("rm", "-q", "-f", "docs/planted.md")
        with self.subTest("a link to a private repository where its name is allowed"):
            for name in ("liminal-net/README.md", "liminal-net/Cargo.toml", "liminal-net/LICENSE", "THIRD-PARTY-NOTICES.md"):
                self.put(name, "by pcxmac-dev\n<https://github.com/pcxmac-dev/liminal>\n")
            self.commit()
            said = self.write_tree()[1]
            for name in ("liminal-net/README.md", "liminal-net/Cargo.toml", "liminal-net/LICENSE", "THIRD-PARTY-NOTICES.md"):
                self.assertIn(f"{name}:2: link to a private repository: ", said)
                self.assertEqual(f"{name}:1: user name: " in said, name != "liminal-net/LICENSE", said)
            self.git("rm", "-q", "-r", "-f", "liminal-net", "THIRD-PARTY-NOTICES.md")
        with self.subTest("a name of a file"):
            self.put("zeta/tests/t1234_keys.rs", "\n")
            self.commit()
            self.assertIn("zeta/tests/t1234_keys.rs:0: task number: ", self.write_tree()[1])
            self.git("rm", "-q", "-f", "zeta/tests/t1234_keys.rs")
        with self.subTest("a large file"):
            self.put("zeta/large.txt", "a line of text\n" * 70_000)
            self.commit()
            status, said, _ = self.write_tree()
            self.assertEqual(status, 1, said)
            self.assertIn("zeta/large.txt:0: file over 1 MB: ", said)


if __name__ == "__main__":
    unittest.main()
