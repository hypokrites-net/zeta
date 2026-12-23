"""Compare made-up expansions between two shells, a reference zsh and zeta.

    python3 compare-expansions.py SEED COUNT ZSH ZETA [--show GROUP] [--limit N]

Both shells run the same lines, each in a subshell of its own, and the answers
on both outputs are compared. The same seed makes the same lines. It is a tool
to run by hand; no test uses it. The order of an association, prompts and
printf are left out: the association here has one entry.
"""

import argparse
import collections
import random
import re
import subprocess
import tempfile

SETUP = r'''s="a b:c  d"; t="Foo-bar_baz.TXT"; e=""; p="/usr/lib/x.y.z"
a=(b a "c d" "" a B 10 9); n=(3 10 2); typeset -A h=(k1 "v 1"); u="é界x"
q="it's \"q\" \$x"; i=3; one=(x); none=(); nul=("")
setopt extendedglob
'''
NAMES = 's t e p a n h u q i one none nul nope'.split()
FLAGS = (
    'o O n i u a k v kv U L C q qq qqq qqqq q- q+ Q V w W c f F z P t b e % @ A '
    's.:. j:,: j.-. l:5: r:5: l:6::*: r:6::*: l:4::-::>: ps:\\t: pj:\\n: M S I:2: '
    'B E N R g:e: Z+c+ m # ~ D X'
).split() + ['s: :']
PATTERNS = [
    'a', '*b', 'b*', '?', '[a-c]', '*', 'a##', '(a|b)*', '^a*', '(#i)FOO', '*.',
    '/*', '*/', '[[:alpha:]]##', '(#b)(?)(*)', '(#s)?', '?(#e)', '*~*b*', ' ',
    '(#c1,2)a', '<->', '(#a1)Foa',
]
PLAIN_OPERATORS = [
    ':h', ':t', ':r', ':e', ':u', ':l', ':q', ':1', ':1:2', ': -2', ': -3:2',
    ':-w', ':+w', '-w', '+w', ':h:t', ':s/b/Q/', ':gs/a/Q/', ':0:1', ':^n',
    ':|n', ':*n', ':t2', ':h1', ':Q', ':A', ':P',
]
SUBSCRIPTS = [
    '[1]', '[-1]', '[2,3]', '[@]', '[*]', '[(r)a*]', '[(i)b*]', '[(I)?]',
    '[(R)*b*]', '[(w)2]', '[(k)k*]', '[(K)k1]', '[k1]', '[0]', '[(e)a]',
    '[(f)1]', '[(s:b:w)2]', '[2,-1]', '[-3,2]', '[(n:2:r)a*]', '[(b:3:i)?]', '[9]',
]


class Maker:
    def __init__(self, seed):
        self.random = random.Random(seed)

    def pick(self, items):
        return self.random.choice(items)

    def flags(self):
        count = self.random.choices([0, 1, 2, 3], [3, 5, 3, 1])[0]
        text = ''.join(self.pick(FLAGS) for _ in range(count))
        return f'({text})' if count else ''

    def operator(self):
        kind = self.random.randrange(40)
        if kind < 4:
            return ''
        if kind < 13:
            before, after = self.pick([
                ('#', ''), ('##', ''), ('%', ''), ('%%', ''), ('/', '/X'),
                ('//', '/<>'), (':#', ''), ('/#', '/Y'), ('/%', '/Y'),
            ])
            return before + self.pick(PATTERNS) + after
        return self.pick(PLAIN_OPERATORS)

    def expansion(self):
        name = self.pick(NAMES)
        if self.random.random() < .15:
            name = '${' + self.flags() + name + self.pick(['', '', '[@]', ':h', '-w']) + '}'
            name = self.pick([name, name, f'"{name}"'])
        text = (
            '${' + self.flags() + self.pick([''] * 6 + ['#', '=', '~', '^', '+', '=='])
            + name + self.pick([''] * len(SUBSCRIPTS) + SUBSCRIPTS)
            + self.operator() + '}'
        )
        return f'"{text}"' if self.random.random() < .4 else text

    def condition(self):
        subject = self.pick(['abc', 'foobar', '"a b"', '""', 'Foo', 'é', 'a/b', '10'])
        flag = self.pick(['', '(#i)', '(#l)', '(#b)', '(#m)'])
        pattern = flag + self.pick(PATTERNS) + self.pick(['', self.pick(PATTERNS)])
        operator = self.pick(['==', '!=', '=~'])
        return f'[[ {subject} {operator} {pattern} ]]; print $? $match $MATCH'

    def line(self):
        if self.random.random() < .1:
            return self.condition()
        words = [self.expansion() for _ in range(self.random.randint(1, 2))]
        return 'print -rl -- ' + ' '.join(words)


def group(line, answers):
    """The first rule that a differing line falls under."""
    if re.search(r'\$\{[^ ]*\$\{', line):
        return 'nested'
    names = r'(\([^ ]*\))?'
    if line.startswith('[['):
        return 'condition'
    if any('bad math expression' in text for pair in answers for text in pair):
        return 'math error'
    if re.search(r'\$\{' + names + r'[=~^]*[#+][a-z]', line):
        return 'count or set test'
    if re.search(r'\$\{\([^)]*t', line):
        return '(t)'
    if re.search(r'\$\{\([^)]*P', line):
        return '(P)'
    if re.search(r'\$\{\([^)]*[sfzZj]', line):
        return 'split or join'
    if re.search(r'\$\{\([^)]*(q|D|V|Q|b|l:|r:)', line):
        return 'quote or pad'
    if re.search(r':[-+^|*]|[a-z\]][-+]w', line):
        return 'default or set operator'
    if re.search(r'[a-z\]](#|%|/|:#)', line):
        return 'pattern operator'
    if re.search(r'[a-z\]]:', line):
        return 'modifier or slice'
    return 'other'


def run(shell, lines, folder):
    parts = [SETUP]
    for number, line in lines:
        quoted = "'" + line.replace("'", "'\\''") + "'"
        parts.append(
            f"print -r -- '@@{number}'; print -ru2 -- '@@{number}'; ( eval {quoted} )"
        )
    done = subprocess.run(
        [shell, '-f', '-c', '\n'.join(parts)], cwd=folder, stdin=subprocess.DEVNULL,
        capture_output=True, timeout=300,
        env={'HOME': folder, 'PATH': folder, 'LC_ALL': 'C.UTF-8', 'TERM': 'xterm'},
    )
    streams = []
    for raw in (done.stdout, done.stderr):
        text = raw.decode('utf8', 'replace').replace('zeta:', 'zsh:')
        # ${(P)x} of a number can name the shell itself.
        text = text.replace(shell, 'SHELL')
        answers = {}
        for part in text.split('@@')[1:]:
            number, _, answer = part.partition('\n')
            answers[int(number)] = answer
        streams.append(answers)
    out, err = streams
    return {n: (out.get(n, 'NONE'), err.get(n, 'NONE').lower()) for n, _ in lines}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('seed', type=int)
    parser.add_argument('count', type=int)
    parser.add_argument('zsh')
    parser.add_argument('zeta')
    parser.add_argument('--show', help='print the lines of this group, or "all"')
    parser.add_argument('--limit', type=int, default=40)
    options = parser.parse_args()
    maker = Maker(options.seed)
    lines = list(enumerate(maker.line() for _ in range(options.count)))
    found = collections.defaultdict(list)
    with tempfile.TemporaryDirectory() as folder:
        for start in range(0, len(lines), 200):
            block = lines[start:start + 200]
            left = run(options.zsh, block, folder)
            right = run(options.zeta, block, folder)
            for number, line in block:
                pair = left[number], right[number]
                if pair[0] != pair[1]:
                    found[group(line, pair)].append((line, *pair))
    for name, entries in sorted(found.items(), key=lambda item: -len(item[1])):
        print(f'{len(entries):5} {name}')
        if options.show in (name, 'all'):
            for line, zsh, zeta in sorted(entries, key=lambda e: len(e[0]))[:options.limit]:
                print(f'      {line}\n        zsh  {zsh}\n        zeta {zeta}')
    print(f'{sum(map(len, found.values())):5} of {options.count} differ')


if __name__ == '__main__':
    main()
