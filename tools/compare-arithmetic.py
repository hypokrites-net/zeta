"""Compare made-up arithmetic between two shells, a reference zsh and zeta.

    python3 compare-arithmetic.py SEED COUNT ZSH ZETA [--show GROUP] [--limit N]

Both shells run the same lines, each in a subshell of its own, and the answers
on both outputs are compared. The same seed makes the same lines. A line stands
alone or in a loop of three rounds, so that zeta works it out from the text and
from the tree that it keeps. It is a tool to run by hand; no test uses it.

Left out: lines that zsh does not end within a second, the last digits of a
floating point number (both are cut to twelve), the spelling "illegal" for
"invalid", and the status of a `let` that reports something. It needs a Unix.
"""

import argparse
import collections
import random
import re
import resource
import subprocess
import tempfile

SETUP = r'''zmodload zsh/mathfunc
a=(1 2 3 4); n=(3 010 0x1f 2.5); typeset -A h=(k 5); none=()
integer i=2 j=1; integer -i 16 hex=26; float f=1.5; typeset -E 3 e=2.25
b=7; s=0x1f; t='i + 1'; w='3 apples'; u=; z='b++'; readonly r=4
functions -M twice 1 1 two; two() { (( $1 * 2 )) }
functions -M any 0 -1 all; all() { print -r -- "any $*"; (( $# )) }
functions -Ms raw 1 1 text; text() { print -r -- "raw $1"; (( i += 10 )) }
functions -M grow 0 0 more; more() { (( i += 10, j )) }
'''
STATE = 'print -r -- "$?" ${(q)a} $n $i $j $hex $f $e ${(q)b} $s $u ${(kv)h[@]} ${none} $new'
PLACES = (
    'i i i j j b f e hex s u new a[i] a[i] a[i++] a[++i] a[i--] a[j] a[1] a[-1] a[$i] '
    'a[5] a[i=3] a[j+1] h[k] h[q] h[$i] n[2] n[i] none[1] new[2] b[1] f[1] r a a[2,3]'
).split()
READ = PLACES + 't z a[(i)3] a[(r)3] a[0] nope a[b[1]] a[a[i]] w'.split()
NUMBERS = (
    '0 1 2 3 4 5 7 10 2.5 .5 1. 0. 1e3 1e-3 1_000 010 08 0x1f 0X1F 0b101 16#ff 2#101 36#z 8#17 '
    '16#-1 9223372036854775807 9223372036854775808 99999999999999999999 1e300 1e-300 '
    '1e400 4294967296 -1 -2 - -3 $i $j ${#a} $b $f $? ? $s ${a[2]} #b #a ##a Inf NaN '
    '[#16]3 [16]ff 37#1 1#0 12#c 0x 1e 1.2.3 2#3 $(print 3)'
).split()
BINARY = '+ - * / % << >> < > <= >= == != & | ^ && || ^^ , + - * / % , && ||'.split()
ASSIGN = '= = = += -= *= /= %= &= |= ^= <<= >>= &&= ||= ^^= &&= ||= ^^='.split()
CALLS = [
    'sqrt({})', 'abs({})', 'int({})', 'float({})', 'floor({})', 'atan({},{})', 'atan({})',
    'ldexp({},{})', 'copysign({},{})', 'fmod({},{})', 'max({},{})', 'twice({})', 'any({},{})',
    'any()', 'any({})', 'raw({})', 'raw({},{})', 'grow()', 'nofunction({})', 'sqrt()',
    'sqrt({},{})', 'twice()', 'ilogb({})',
]
BROKEN = ['+', '*', ')', '(', ':', '?', '@', '1 2', '=', 'i j', '3 = ', '{', ',', '++', ';']


class Maker:
    def __init__(self, seed):
        self.random = random.Random(seed)

    def pick(self, items):
        return self.random.choice(items)

    def atom(self):
        return self.pick(READ if self.random.random() < .6 else NUMBERS)

    def expression(self, depth):
        kind = self.random.random()
        if depth == 0 or kind < .2:
            return self.atom()
        inner = lambda: self.expression(depth - 1)
        if kind < .5:
            return f'{inner()} {self.pick(BINARY)} {inner()}'
        if kind < .53:
            # A great power takes zsh a round for each. `<<` binds more tightly.
            power = self.pick(['2', '3', '0', '-1', '-2', '.5', '2.0', '-.5', '(j)', '64'])
            return f'({inner()} ** {power})'
        if kind < .57:
            return f'{inner()} {self.pick(["<<", ">>"])} {self.pick(["63", "64", "65", "-1", "1", "100"])}'
        if kind < .62:
            return f'({inner()})'
        if kind < .68:
            return self.pick(['-', '!', '~', '+', '- ', '! ']) + inner()
        if kind < .73:
            place = self.pick(PLACES)
            return self.pick([f'{place}++', f'{place}--', f'++{place}', f'--{place}'])
        if kind < .8:
            text = f'{inner()} ? {inner()} : {inner()}'
            return self.pick([text, f'({text})'])
        if kind < .86:
            call = self.pick(CALLS)
            return call.format(*(self.expression(0) for _ in range(call.count('{}'))))
        text = f'{self.pick(PLACES)} {self.pick(ASSIGN)} {inner()}'
        return self.pick([text, f'({text})', f'({text})'])

    def whole(self):
        text = self.expression(self.pick([1, 1, 2, 2, 3]))
        if self.random.random() < .06:
            at = self.pick([m.start() for m in re.finditer(' |$', text)])
            text = text[:at] + ' ' + self.pick(BROKEN) + text[at:]
        return text

    def line(self):
        text = self.whole()
        quoted = "'" + text.replace("'", "'\\''") + "'"
        kind = self.random.randrange(20)
        if kind < 6:
            body = f'x=$(( {text} )); print -r -- "$x"'
        elif kind < 9:
            body = f'(( {text} ))'
        elif kind < 11:
            body = f'let {quoted}'
        elif kind < 12:
            body = f'print -r -- $[ {text} ] $[{self.whole()}]'
        elif kind < 14:
            name = self.pick(['integer m', 'integer -i 8 m', 'float m', 'typeset -F 3 m', 'typeset -i 2 m'])
            body = f'{name}; m={quoted}; print -r -- $m; typeset -p m'
        elif kind < 15:
            body = f'integer m; (( m {self.pick(ASSIGN)} {text} )); print -r -- $m'
        elif kind < 16:
            body = f'for (( q = 0; q < 2; q++, {text} )); do print -r -- $q $i; [[ $i -gt 90 ]] && break; done'
        elif kind < 17:
            body = f'print -r -- ${{a[{text}]}}'
        elif kind < 18:
            text = text.replace(' ', '')
            body = f': ${{a[{text}]::=9}}' if re.search('[&|;<>()#^]', text) else f'a[{text}]=9'
        elif kind < 19:
            body = f'[[ {quoted} -gt 1 ]]'
        else:
            body = f'print -r -- $(( {text} )) $(( {self.whole()} ))'
        body = f'{body}; {STATE}'
        if self.random.random() < .4:
            body = f'for y in 1 2 3; do {body}; done'
        option = self.pick([''] * 10 + [
            'forcefloat', 'forcefloat', 'octalzeroes', 'cprecedences', 'cbases', 'ksharrays',
            'nounset', 'kshzerosubscript', 'posixidentifiers', 'warncreateglobal',
        ])
        return f'setopt {option}; {body}' if option else body


MESSAGE = re.compile(
    '(command not found|number truncated|invalid base|bad base|bad output|unknown function|'
    'wrong number|division|imaginary|recursi|invalid subscript|parameter not set|invalid character|'
    'bad float|opera[a-z]+ expected|lvalue|expected|without|unexpected|read-only|range|slice|'
    'not an identifier|created|not found|parse error|[a-z][a-z ]*)'
)


def group(line, pair):
    """The first rule that a differing line falls under."""
    said = ' '.join(text for answer in pair for text in answer)
    messages = [MESSAGE.search(answer[1], answer[1].find(': ') + 1) for answer in pair]
    messages = [found[1] if found else '-' for found in messages]
    if messages[0] != messages[1]:
        return 'message: ' + ' / '.join(messages)
    if 'nan' in said.lower() or 'inf' in said.lower():
        return 'infinite'
    option = re.match(r'setopt (\w+)', line)
    if option:
        return option[1]
    for name, pattern in [
        ('logical assignment', r'(&&|\|\||\^\^)='), ('assignment', r'[^=!<>]=[^=]'),
        ('choice', r'\?'), ('logic', r'&&|\|\||\^\^'), ('base', '#'), ('function', r'[a-z]\('),
        ('step', r'\+\+|--'), ('shift', '<<|>>'), ('subscript', r'\['),
    ]:
        if re.search(pattern, line.split(STATE)[0].removeprefix('for y in 1 2 3; do x=')):
            return name
    return 'other'


def floats(text):
    """Floating point numbers with twelve digits."""
    return re.sub(
        r'(?<![\w#.])-?(\d+\.\d*(e[-+]\d+)?|\d+e[-+]\d+)(?![\w.])',
        lambda m: f'{float(m[0]):.12g}f', text,
    )


def limits():
    """zsh takes a round for each power and room for each element of an array."""
    resource.setrlimit(resource.RLIMIT_CPU, (1, 1))
    resource.setrlimit(resource.RLIMIT_AS, (1 << 30, 1 << 30))


def run(shell, lines, folder, limit=None):
    parts = [SETUP]
    for number, line in lines:
        quoted = "'" + line.replace("'", "'\\''") + "'"
        parts.append(
            f"print -r -- '@@{number}'; print -ru2 -- '@@{number}'; ( eval {quoted} )"
            "; (( $? > 128 )) && print KILLED"
        )
    done = subprocess.run(
        [shell, '-f', '-c', '\n'.join(parts)], cwd=folder, stdin=subprocess.DEVNULL,
        capture_output=True, timeout=60, preexec_fn=limit,
        env={'HOME': folder, 'PATH': folder, 'LC_ALL': 'C.UTF-8', 'TERM': 'xterm'},
    )
    streams = []
    for raw in (done.stdout, done.stderr):
        text = raw.decode('utf8', 'replace').replace('zeta:', 'zsh:')
        text = text.replace('illegal', 'invalid')
        answers = {}
        for part in re.split(r'^@@(?=\d+$)', text, flags=re.M)[1:]:
            number, _, answer = part.partition('\n')
            answers[int(number)] = floats(answer)
        streams.append(answers)
    out, err = streams
    answers = {}
    for number, line in lines:
        text, error = out.get(number, 'NONE'), err.get(number, 'NONE').lower()
        if 'let ' in line and error:
            text = re.sub('^[012] ', '', text, flags=re.M)
        answers[number] = text, error
    return answers


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('seed', type=int)
    parser.add_argument('count', type=int)
    parser.add_argument('zsh')
    parser.add_argument('zeta')
    parser.add_argument('--show', help='print the lines of the groups that start so, or "all"')
    parser.add_argument('--limit', type=int, default=40)
    options = parser.parse_args()
    maker = Maker(options.seed)
    lines = list(enumerate(maker.line() for _ in range(options.count)))
    found = collections.defaultdict(list)
    with tempfile.TemporaryDirectory() as folder:
        for start in range(0, len(lines), 200):
            block = lines[start:start + 200]
            left = run(options.zsh, block, folder, limits)
            right = run(options.zeta, block, folder)
            for number, line in block:
                pair = left[number], right[number]
                if pair[0] != pair[1] and 'KILLED' not in pair[0][0]:
                    found[group(line, pair)].append((line, *pair))
    for name, entries in sorted(found.items(), key=lambda item: -len(item[1])):
        print(f'{len(entries):5} {name}')
        if options.show and (options.show == 'all' or name.startswith(options.show)):
            for line, zsh, zeta in sorted(entries, key=lambda e: len(e[0]))[:options.limit]:
                line = line.replace(STATE, 'STATE')
                print(f'      {line}\n        zsh  {zsh}\n        zeta {zeta}')
    print(f'{sum(map(len, found.values())):5} of {options.count} differ')


if __name__ == '__main__':
    main()
