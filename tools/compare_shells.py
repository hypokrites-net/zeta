"""What compare-expansions.py and compare-scripts.py share.

Both make shell code up from a seed, run it in a reference zsh and in zeta and
list what differs. The scripts import this file from their own folder.
"""

import argparse
import collections


def options(description, extra=None):
    """The arguments of both tools: SEED COUNT ZSH ZETA."""
    parser = argparse.ArgumentParser(description=description.split('\n')[0])
    parser.add_argument('seed', type=int)
    parser.add_argument('count', type=int)
    parser.add_argument('zsh')
    parser.add_argument('zeta')
    parser.add_argument('--show', help='print the lines of this group, or "all"')
    parser.add_argument('--limit', type=int, default=40)
    if extra:
        extra(parser)
    return parser.parse_args()


def environment(folder, path):
    """Nothing of the caller's environment reaches either shell."""
    return {'HOME': folder, 'PATH': path, 'LC_ALL': 'C.UTF-8', 'TERM': 'xterm'}


def text(raw, shell):
    """An output of `shell` with the names of both shells made equal."""
    # The shell itself is named by $0 and by ${(P)x} of a number.
    answer = raw.decode('utf8', 'replace').replace(shell, 'SHELL')
    return answer.replace('zeta:', 'zsh:')


def report(found, chosen, count):
    """`found` holds, for each group, tuples (code, answer of zsh, of zeta)."""
    for name, entries in sorted(found.items(), key=lambda item: -len(item[1])):
        print(f'{len(entries):5} {name}')
        if chosen.show in (name, 'all'):
            for code, zsh, zeta in sorted(entries, key=lambda e: len(e[0]))[:chosen.limit]:
                code = code.replace('\n', '\n      ')
                print(f'      {code}\n        zsh  {zsh}\n        zeta {zeta}')
    print(f'{sum(map(len, found.values())):5} of {count} differ')


def groups():
    return collections.defaultdict(list)
