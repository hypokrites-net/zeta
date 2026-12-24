"""Take the marks of our own planning out of the code: task and decision
numbers, names of our other programs, "the fork" for zsh.

    python tools/remove_marks.py          change the files of this checkout
    python tools/remove_marks.py --check  change nothing, list what is left

It can run again after a merge: a rule whose text is not there does nothing.
Run `cargo fmt` afterwards. The exit status is 1 when a mark is left.
Files that stay internal are in INTERNAL and are not looked at.
"""

import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
FOLDERS = ["zeta", "zeta-exec", "zeta-lex", "zeta-parse", "xtask", "liminal-net", "tools", ".github"]
FILES = ["Cargo.toml", ".gitignore", ".gitattributes"]
INTERNAL = {
    "tools/remove_marks.py",
    "tools/public-tree.sh",
    "tools/check_public_tree.py",
    "tools/test_public_tree.py",
    "xtask/tests/internal_docs.rs",
}
TASK = r"T\d{2,4}[a-z]?"

# Test files named after rounds of work: old name, new name.
RENAMES = {
    "p4_case_patterns": "case_patterns",
    "p4_dot_status": "dot_status",
    "p5_assignment_functions": "assignment_functions",
    "p6b_listings": "function_listings",
    "p7_dev_fd": "dev_fd",
    "p11_home_tilde": "home_tilde",
}

# By hand: file, text, new text. A line break in the text stands for the one
# of the file with its indentation and comment sign.
BY_HAND = [
    ("xtask/src/keybench.rs", "Worst per key across two runs on 006628b with", "Worst per key across two runs with"),
    ("xtask/src/keybench.rs", "Keep D44 wherever already achieved. Else allow", "LIMIT holds wherever a key kept to it. Else allow"),
    ("xtask/src/keybench.rs", "(D44 {}, gate", "(goal {}, gate"),
    ("xtask/src/operator_bench.rs", "Offline operator series from docs/1.0-GAPS.md. Not", "Offline operator series. Not"),
    ("xtask/src/operator_bench.rs", "T384. Operator series from the performance proposal in [1.0-GAPS.md](1.0-GAPS.md). This file", "Operator series. This file"),
    ("xtask/src/operator_bench.rs", '"T77 Windows release', '"Windows release'),
    ("xtask/src/operator_bench.rs", "are the T77 single-shot", "are the single-shot"),
    ("xtask/src/operator_bench.rs", "T77_COLD_US", "COMPINIT_COLD_US"),
    ("xtask/src/operator_bench.rs", "T77_WARM_US", "COMPINIT_WARM_US"),
    ("xtask/src/operator_bench.rs", "zeta-t384-glob", "zeta-bench-glob"),
    ("xtask/src/operator_bench.rs", "Fork checkout:", "zsh checkout:"),
    ("xtask/src/operator_bench.rs", "fork_revision", "zsh_revision"),
    ("xtask/src/operator_bench.rs", 'zsh_revision: "fork"', 'zsh_revision: "zsh"'),
    ("xtask/src/operator_bench.rs", "The fork's newer compinit and compdump use substitutions that zsh 5.9\nrejects.", "The newer compinit and compdump of zsh's development version use\nsubstitutions that zsh 5.9 rejects."),
    ("xtask/src/plugins.rs", "T76-PASS", "PLUGIN-PASS"),
    ("xtask/src/plugins.rs", "T76_ENTRY", "PLUGIN_ENTRY"),
    ("xtask/src/plugins/startup.rs", "Z1-PLUG. The shell", "The shell"),
    ("xtask/src/terminal.rs", "Windows exceptions recorded in docs/1.0-COMPAT.md, including decision D107.", "Cases that cannot apply on Windows, each with the reason."),
    ("xtask/src/terminal.rs", "in the fork.\n", "in zsh's tree.\n"),
    ("xtask/tests/keybench/zshrc.reference", "(the fork, not pip-installed)", "(a checkout, not pip-installed)"),
    ("xtask/tests/keybench/zshenv.reference", "Where the zsh plugin forks live (zsh-users forks + powerline).", "Where the checkouts of the zsh plugins and of powerline live."),
    ("xtask/tests/keybench/zshenv.reference", "$HOME/zsh-forks", "$HOME/zsh-plugins"),
    ("xtask/tests/noexec.tsv", "diagnostics from the T59 comparison. IDs", "diagnostics. IDs"),
    ("zeta/src/default_shell.rs", "Z1-DEFAULT on Linux: `zeta", "On Linux `zeta"),
    ("zeta/src/migrate.rs", "Z1-DEFAULT migration (T1005): `zeta", "What a user of zsh brings along: `zeta"),
    ("zeta/tests/job_tree.rs", "an ordinary (non-Liminal) pipeline stage", "an ordinary pipeline stage, which is not zeta"),
    ("zeta-exec/src/arithmetic.rs", "t1914_second_round_math_answers_match_zsh", "more_math_answers_match_zsh"),
    ("zeta-exec/src/builtins.rs", "T986 (owner decision): Windows", "Windows"),
    ("zeta-exec/src/builtins.rs", 'group SIDs (docs/1.0-COMPAT.md, "Windows file conditions").', "group SIDs."),
    ("zeta-exec/src/jobs.rs", "for both native and Liminal delivery.", "for both ways of delivery: the system's\nand that of liminal-net."),
    ("zeta-exec/src/jobs.rs", "zsh 5.9.999 (the fork's Src/jobs.c bin_fg", "zsh 5.9.999 (Src/jobs.c bin_fg"),
    ("zeta-exec/src/modules.rs", "gives them on the fork build.", "gives them on zsh's development version."),
    ("zeta-exec/src/netsig.rs", "through the Liminal Net signal client (T997b).", "through the signal client of liminal-net."),
    ("zeta-exec/src/netsig.rs", "is not a Liminal party;", "is not registered with liminal-net;"),
    ("zeta-exec/src/platform/mod.rs", "events; a future Liminal Net job can implement\n", "events. Another backend can implement\n"),
    ("zeta-exec/src/platform/unix.rs", "Through the Liminal Net client,", "Through the client of liminal-net,"),
    ("zeta-exec/src/platform/unix.rs", "(T567's PATH stamps under WSL)", "(stamps of PATH directories under WSL)"),
    ("zeta-exec/src/platform/unix.rs", "(standby workers, T575)", "(standby workers)"),
    ("zeta-exec/src/platform/windows.rs", "A registered zeta or Liminal process runs", "A process registered with liminal-net, such as zeta, runs"),
    ("zeta-exec/src/platform/windows.rs", "nor a Liminal target cannot take HUP, so it ends as on TERM (the\nowner's decision for T995: HUP falls back like TERM).", "registered with liminal-net cannot take HUP, so it ends as on TERM."),
    ("zeta-exec/src/platform/windows/permissions.rs", "on Windows (T986, owner decision): the", "on Windows: the"),
    ("zeta-exec/src/session/tests.rs", "t77_list", "tied_list"),
    ("zeta-exec/src/session/tests.rs", "T77_LIST", "TIED_LIST"),
    ("zeta-exec/src/tests.rs", "t77-runner", "fixture-runner"),
    ("zeta-exec/src/tests.rs", "T502_DIR", "FIXTURE_DIR"),
    ("zeta-exec/src/tests.rs", "unset t62; print ${t62:=hi} ${t62:+yes} ${t62:-no}", "unset v62; print ${v62:=hi} ${v62:+yes} ${v62:-no}"),
    ("zeta-exec/src/tests.rs", 'conditions (docs/1.0-COMPAT.md,\n"Windows file conditions"). Every', "conditions. Every"),
    ("zeta-exec/src/tests.rs", "shared by zsh 5.9 and the fork.", "shared by zsh 5.9 and its development version."),
    ("zeta-exec/src/tests/assignment_subscript_differential.rs", "of what T1815 changed: quotes", "of quotes"),
    ("zeta-exec/src/tests/quotes_alias_readonly_differential.rs", "of what T1803 changed: quotes", "of quotes"),
    ("zeta-exec/src/tests/script_reading_differential.rs", "as a whole. Also what\nT1840 changed besides: names", "as a whole. Also\nof names"),
    ("zeta-exec/src/tests/builtin_differential.rs", "expects capitalization from\nthe fork, C02cond accepts ordered string comparisons, and the fork returns\nstatus 2 for let evaluation failures.", "expects the capitalization\nof zsh's development version, C02cond accepts ordered string comparisons,\nand that version returns status 2 for let evaluation failures."),
    ("zeta-exec/src/tests/expansion_differential.rs", "The fork supports these flags and modifiers. The 5.9.3 oracle rejects them.", "zsh's development version has these flags and modifiers. 5.9.3 rejects them."),
    ("zeta-exec/src/tests/listing_differential.rs", "the zsh 5.9.999 fork's list-choices", "zsh 5.9.999's list-choices"),
    ("zeta-exec/src/tests/local_specials_differential.rs", "have their own Liminal Net PID (T1069).", "have a PID of their own, from liminal-net."),
    ("zeta-exec/src/tests/services_differential.rs", "The fork extends or changes these zutil interfaces. Its corpus and existing\ncallers exercise", "zsh's development version extends or changes these zutil interfaces. Its\ntests and existing callers exercise"),
    ("zeta-exec/src/tests/zwc_corrupt.rs", "Dump files written by the fork", "Dump files written by zsh"),
    ("zeta-exec/src/tests/sched_watch_time.rs", "definitely_missing_t1682", "definitely_missing_command"),
    ("zeta-exec/src/tests/startup_differential.rs", "T1680_", "Zeta_"),
    ("zeta-exec/src/tests/trap_noexec_cases.rs", "T2000 snapshots recorded", "Snapshots of traps and NO_EXEC, recorded"),
    ("zeta-exec/src/tests/trap_noexec_cases.rs", "Zeta still runs the child TRAPEXIT function. See the T2000 gap.", "Not the same yet: zeta still runs the TRAPEXIT function of the child."),
    ("zeta-exec/src/zle/completion/legacy.rs", "t1788", "zzq"),
    ("zeta-exec/src/zle/terminal.rs", "Xiu can supply the same interface.", "Another program can supply the same interface."),
    ("zeta-exec/src/zle/tests.rs", "so it is painted (T503\nskips the paint while keys are pending).", "so it is painted (the\neditor skips the paint while keys are pending)."),
    ("liminal-net/src/functions.rs", "in the right logical order (R7).", "in the right logical order."),
]

# In every file: pattern, replacement.
RULES = [
    # `// T507: the first key` becomes `// The first key`.
    (rf"((?://[/!]?|#) ){TASK}: (zsh|zeta)\b", r"\1\2"),
    (rf"((?://[/!]?|#) ){TASK}: (\w?)", lambda m: m[1] + m[2].upper()),
    (rf"\({TASK}: ", "("),
    (rf" \(owner decision [\d-]+(, {TASK})?\)", ""),
    (rf" \({TASK}\)", ""),
    (r"\bfn t\d{3,4}_", "fn "),
    (r'"zeta-t\d{4}-\{\}"', '"zeta-snapshots-{}"'),
    (r"\bT2000\b", "TRAPS_AND_NOEXEC"),
    (r"\bT2000_UNIX\b", "TRAPS_AND_NOEXEC_UNIX"),
    (r"\bT2000_(?=[A-Z])", ""),
    (r"--t2000\b", "--traps-and-noexec"),
    (r"\b[Tt]he fork's\b", "zsh's"),
    (r"\b[Tt]he fork\b(?![/-]| fallback| build)", "zsh"),
    (r"_the_fork_", "_zsh_"),
]

# What must not be left. Suite names such as D03 are zsh's own.
MARKS = re.compile(
    rf"\b{TASK}\b|\b{TASK}[-_]|\bt\d{{3,4}}[_-]|_t\d{{3,4}}\b|\bD(?:[1-9]\d|\d{{3}})\b|\bO1\d\b|\(R\d\)|Z1-"
    r"|[Oo]wner('s)? decision|\bXiu\b|Liminal Net|Liminal's|\bLiminal\b|[Cc]odex|[Gg]emini|[Gg]rok|\b[Cc]laude\b"
    r"|Orinoco|\b[Aa]eon\b|target-(?:z|gemini|codex|claude)|REPORT\.md|\.patch\b|dispatch (?:layout|worktree)"
    r"|1\.0-[A-Z]|option-consumers|docs/T\d|LICENSE\.md|\b[Tt]he fork\b(?![/-]| fallback)|zsh-forks"
    r"|[A-Z]:[/\\]Users[/\\](?!test|me|you|user|example|a\b|u\b)"
)
# The crate tells where it comes from.
ALLOWED = re.compile(r"\bLiminal\b|Liminal's")


def tracked():
    listed = subprocess.run(
        ["git", "ls-files", "-co", "--exclude-standard", *FOLDERS, *FILES], cwd=ROOT, capture_output=True, text=True, check=True
    )
    for name in sorted(set(listed.stdout.split("\n"))):
        if name and name not in INTERNAL and (ROOT / name).is_file():
            yield name


def by_hand(text, old, new):
    """Replace `old`, whose line breaks may carry indentation and a comment sign."""
    pattern = r"(\n[ \t]*(?://[/!]?|#)? ?)".join(re.escape(part) for part in old.split("\n"))

    def put(match):
        breaks = [b for b in match.groups() if b is not None]
        if not breaks and "\n" in new:
            start = text.rfind("\n", 0, match.start()) + 1
            breaks = ["\n" + re.match(r"[ \t]*(?://[/!]?|#)? ?", text[start:])[0]]
        lines = new.split("\n")
        out = lines[0]
        for i, line in enumerate(lines[1:]):
            out += breaks[min(i, len(breaks) - 1)] + line
        return out

    return re.sub(pattern, put, text)


def cleaned(name, text):
    for file, old, new in BY_HAND:
        if file == name:
            text = by_hand(text, old, new)
    for old, new in RULES:
        text = re.sub(old, new, text)
    for old, new in RENAMES.items():
        text = re.sub(rf"\b{old}\b", new, text)
    return text


def read(name):
    try:
        return (ROOT / name).read_bytes().decode()
    except UnicodeDecodeError:
        return None


def main():
    change = "--check" not in sys.argv[1:]
    if change:
        for name in list(tracked()):
            stem = pathlib.PurePosixPath(name).stem
            if stem in RENAMES and name.endswith(".rs"):
                subprocess.run(["git", "mv", name, name.replace(stem, RENAMES[stem])], cwd=ROOT, check=True)
        for name in tracked():
            text = read(name)
            if text is None:
                continue
            crlf = "\r\n" in text
            plain = text.replace("\r\n", "\n")
            new = cleaned(name, plain)
            if new != plain:
                (ROOT / name).write_bytes((new.replace("\n", "\r\n") if crlf else new).encode())
                print("changed", name)
    left = 0
    for name in tracked():
        for number, line in enumerate((read(name) or "").split("\n"), 1):
            for mark in MARKS.finditer(line):
                if name.startswith("liminal-net/") and ALLOWED.fullmatch(mark[0]):
                    continue
                left += 1
                print(f"{name}:{number}: {mark[0]}: {line.strip()[:120]}")
    print(f"{left} marks left")
    return left > 0


if __name__ == "__main__":
    sys.exit(main())
