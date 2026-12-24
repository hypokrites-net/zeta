"""Compare made-up scripts between two shells, a reference zsh and zeta.

    python3 compare-scripts.py SEED COUNT ZSH ZETA [--show GROUP] [--limit N]
                               [--only GROUP] [--jobs N]
    python3 compare-scripts.py --whole --help

Each script runs with -c in a folder of its own that is deleted afterwards, and
is stopped after a few seconds. The status and both outputs are compared. The
same seed makes the same scripts. It is a tool to run by hand; no test uses it.

A script is a template of GROUPS in which each @name is replaced by one of the
choices of SLOTS, until none is left, inside one of the frames of WRAPS. Left
out are redirections that fail, glob qualifiers, `return` and `break` outside of
what they leave, $pipestatus, and listings of all parameters.
"""

import concurrent.futures
import os
import random
import re
import subprocess
import sys
import tempfile

import compare_shells

LIMIT = 6
# What the suites of the development version ask for in the place of what 5.9.3
# says, and what differs from one run to the next.
EQUAL = [
    (r'invalid character', 'illegal character'),
    (r'not in for, while', 'not in while'),
    (r'(shift count must be <= )\S+', r'\1$#'),
    (r'(no job control in this shell)\.', r'\1'),
    (r'(malformed format string): .*', r'\1'),
    (r'[^ \n]+: (missing argument for option)', r'\1'),
    (r'no such file or directory', 'no such file or directory'),
    (r'/proc/self/fd/\d*|/dev/fd/\d*', 'FD'),
    (r'\b\d{4,8}\b', 'PID'),
    (r'\d+\.\d+s user.*total', 'TIME'),
]

SLOTS = {
    'word': [
        'a', 'b', 'foo', 'bar', '"a b"', "'c  d'", '""', '$v', '"$v"', '$e', '"$e"', '$sp', '"$sp"',
        r'a\ b', r'$v', "$'x\\ty'", '${v}z', '$(print q)', '`print q`', '$((1+2))', '"${a[@]}"', '$a',
        '$a[2]', '${a[-1]}', 'x"$v"y', '-', '--', '-n', '10', '007', 'é', "'*'", '{x,y}', '{1..3}', '"$#"',
        '"$@"', '$*', '=', 'a=b', '~', '$h[k]', "''", '\\\\', "$'\\n'", '"\\n"', "'a\\tb'",
    ],
    'words': ['', '@word', '@word @word', '@word @word @word', '@word @word @word @word'],
    'some': ['@word', '@word @word', '@word @word @word'],
    'plain': ['a', 'b', 'ab', 'abc', 'foo', 'x', '12', 'A', '""', '"a b"', 'a.c', '-x', '[', '"*"', 'é'],
    'num': ['0', '1', '2', '3', '-1', '10', '$i', 'i', '$((i+1))', '1+1', '$#'],
    'small': ['0', '1', '2', '3', '$i', '1+1'],
    'pat': [
        'a', '*', 'a*', '?', '??', '[ab]*', '[^a]*', '"*"', '\\*', '$v', '$~pt', '$pt', '(a|b)*', '<1-20>', '*b',
        '[[:upper:]]', '[[:digit:]]##', '(#i)a*', '^a*', '*.c', '""', '(foo|x)', 'a(b|)c', '*~a*', '(#b)(?)*',
        '$a[1]', "'a b'", '-*', '[a-',
    ],
    'term': [';;', ';&', ';|'],
    'act': [
        'print 1', 'print two; false', 'v=z; print $v', ':', 'print $match', 'print -r -- $v', '(exit 3)', '',
        'x=$?; print $x', 'print $?',
    ],
    'loopact': ['@act', '@act', 'break', 'continue'],
    'show': ['print -r -- "$?"', 'print -rl -- $?', 'print $?'],
    'body': ['print $x', 'print -n $x,', 'print -r -- "<$x>"', '(( n += 1 ))', '[[ $x = b ]] && break',
             '[[ $x = b ]] && continue; print $x', 'print $x $?', 'false', '{ print $x }', '( x=9 ); print $x',
             'case $x in (a) continue;; esac; print $x', 'eval "print $x"', 'print $x | cat'],
    # Text of here-documents.
    'line': ['a b', '\tt $v', '$v and ${a[2]}', '$(print sub)', '`print old`', 'back\\\\slash \\$v \\`',
             'joined \\\nline', '"q" \'s\'', '$((i*2))', '', ' lead', '${v:-${e:-z}}', '\\n \\t \\"', '$', '~ *',
             '${(U)v}', '${v/f/\\}}', "${v:-'x'}", '"${v:-"y z"}"', 'é', '\t\ttwo', '${e:-a\\b}', '!x', '$(cat <<IN\nin $v\nIN\n)'],
    'lines': ['@line\n', '@line\n@line\n', '@line\n@line\n@line\n', ''],
    'reader': ['cat', 'read x; print -r -- "[$x]"', 'while read -r l; do print -r -- "($l)"; done', 'IFS= read -r x; print -r -- "[$x]"',
               'read -d "" x; print -r -- "[$x]"', 'f', '{ read x; cat }', '( cat )', 'sed s/a/A/', 'wc -l | tr -d " "'],
    'ifs': ['', 'IFS=: ', 'IFS=, ', 'IFS= ', "IFS=$'\\n' ", "IFS=' :' ", 'IFS=x ', "IFS='::' ", "IFS=$'\\t' ", "IFS='  ' "],
    'data': ['a b c', ' a  b ', 'a:b:c', ':a::b:', 'a\\ b c', 'a\\\\b', 'a,b , c', 'x', '', 'a\\', 'é ü', 'a\\tb\\tc', '\\ta b\\t',
             'a\\nb c\\nd', 'one two\\nthree', 'a\\0b\\0c', '1 2 3 4 5', 'a:b c:d', '\\\\x41', '  ', '::', 'a\\\\\\nb', '"a b" c'],
    'readopt': ['', '-r', '-r', '-A', '-rA', '-d :', '-k 2', '-k1', '-rk 3', '-t 1', '-E', '-e', '-rE', '-d ""', '-u 0', '-rd x', '-k 2 -u 0', '-q', '-s', '-Ar'],
    'names': ['x', 'x y', 'x y z', '', 'x', 'REPLY', 'reply', 'a', '"x?hi"', 'x "y?hi"'],
    'optstr': ['ab:c', ':ab:c', 'ab', 'a:b:', '+ab:c', ':a', '', 'ab:c?', '1:x', 'a-:'],
    'optarg': ['-a', '-b', '-b v', '-bv', '-ab', '-abv', '-c', '-z', '--', '+a', '-ac x', 'x', '-', '-b ""', '--long', '-1 q', '-x', '+b w', '-a-', '"-b v"'],
    'optargs': ['@optarg', '@optarg @optarg', '@optarg @optarg @optarg', '@optarg @optarg @optarg @optarg', ''],
    'file': ['f1', 'd', 'none', 'ln', 'ex', 'empty', '""', '/dev/null', '.', 'd/', 'dang'],
    'fileop': ['-e', '-f', '-d', '-r', '-w', '-x', '-s', '-L', '-h', '-p', '-S', '-b', '-c', '-g', '-u', '-k', '-O', '-G', '-N', '-a'],
    'numop': ['-eq', '-ne', '-lt', '-le', '-gt', '-ge'],
    'strop': ['=', '==', '!=', '<', '>', '=~'],
    'value': ['a', 'b', 'abc', '""', '$v', '"$v"', '$e', '"$e"', '10', '9', '1+1', '"a b"', '-n', '!', '"("', '$a', '-1', '0x10', 'i', '" 3"', '3.5', '1e2', '-f', '='],
    'testexpr': ['@value', '-z @value', '-n @value', '@value @tstrop @value', '@value @numop @value', '@fileop @file', '! @testexpr', '\\( @testexpr \\)',
                 '@testexpr -a @testexpr', '@testexpr -o @testexpr', '', '-t 0', '-o extendedglob', '-v v', '-v nope', '@file -nt @file', '@file -ot @file', '@file -ef @file',
                 '@value @value', '@value @value @value', '-n', '-z', '! @value', '-o', '-t', '@value -a', '-x @value @value'],
    'tstrop': ['=', '==', '!='],
    'condexpr': ['@value', '-z @value', '-n @value', '@value @strop @pat', '@value @numop @num', '@fileop @file', '! @condexpr', '( @condexpr )',
                 '@condexpr && @condexpr', '@condexpr || @condexpr', '-o extendedglob', '-o nosuchopt', '-v v', '-v "a[2]"', '-v "a[9]"', '-v "h[k]"', '@file -nt @file', '@file -ef @file',
                 '-prefix a', 'abc =~ "(b)(c)"', '$v = (#b)(?)(?)*', '-t 7', '@value -regex-match b'],
    # Options of functions and subshells.
    'opt': ['extendedglob', 'shwordsplit', 'ksharrays', 'nullglob', 'noglob', 'rcquotes', 'errexit', 'errreturn', 'nounset', 'shortloops', 'ignorebraces', 'globsubst',
            'rcexpandparam', 'braceccl', 'noexec', 'printexitvalue', 'localtraps', 'kshglob', 'shglob', 'posixbuiltins', 'cshnullglob', 'octalzeroes', 'warncreateglobal', 'functionargzero', 'bsdecho', 'multios', 'cbases', 'evallineno', 'pipefail', 'aliases', 'typesetsilent', 'bareglobqual', 'magicequalsubst', 'cshjunkieloops', 'cshjunkiequotes', 'kshtypeset', 'posixstrings', 'interactivecomments', 'numericglobsort', 'xtrace', 'verbose'],
    'optshow': ['print ${options[@opt]}', '[[ -o @opt ]]; print $?', 'print -r -- $a', 'print -r -- ${a[1]} $sp', 'print *', 'x=(@words); print $#x', 'print -r -- @some'],
    'emul': ['zsh', 'sh', 'ksh', 'csh'],
    # Bodies for traps, eval and functions.
    'sig': ['EXIT', 'ZERR', 'DEBUG', 'USR1', '0', 'ERR', 'INT', 'TERM'],
    'trapbody': ['print T', 'print T$?', 'print "$1"', 'print -r -- "T $0"', 'x=trap', 'print T; false', 'return 5', 'exit 7', 'print $funcstack', 'print L$LINENO', 'v=t; print $v', ''],
    'cmd': ['true', 'false', 'print c', '(exit 4)', 'f', 'x=1', ': $(false)', '! true', 'false || true', 'true && false', '{ false; print in }', 'if false; then :; fi', 'return 3',
            'eval false', '[[ a = b ]]', '(( 0 ))', 'false | true', 'print $x', 'nosuchcmd', 'command true', 'g', 'while false; do :; done', '( false ); print s$?', 'local q=$(false)', 'exit 2'],
    # printf, print, echo.
    'fmt': ['%s', '%d', '%5s', '%-5s|', '%05d', '%x', '%#x', '%o', '%c', '%b', '%q', '%%', '%.2f', '%e', '%g', '%s\\n', '%s,%s;', '%2$s %1$s', '%*s', '%-*d|', '%.3s', '%+d', '% d', '%u',
            '%i', '%X', '\\t%s', '\\101', '\\x41%s', '%5.1f', '%z', '%', 'abc', '%s%', '%(x)', '%1$s', '%3$s', '%.*f', "%'d", '%ld', '\\e[m', '\\c', '%s\\0', '\\u00e9', '%.0s', '%05s', '%n', '%a', '%G', '%s\\', '%hhd', '%-05d|', '%+.2e'],
    'fmts': ['@fmt', '@fmt@fmt', '@fmt @fmt\\n', '[@fmt]\\n', '@fmt\\n'],
    'farg': ['a', 'abc', '12', '-5', '3.7', '0x1f', '010', '"a b"', '""', "'\\n\\t'", '"a\\\\nb"', 'é', '1+2', '"\'A"', '\'"B\'', '99999999999999999999', 'i', '$a', '-', '--', '1e3', 'abc123', "'\\c'x", '2#101', '" 7"', '"7 "', '"*"', '-n', "$'\\t'", 'x\\ y', '~', '16#ff', '1.', '.5', '"5x"', 'inf', 'nan', "'\\0101'"],
    'fargs': ['', '@farg', '@farg @farg', '@farg @farg @farg', '@farg @farg @farg @farg'],
    'popt': ['-n', '-r', '-l', '-N', '-R', '-c', '-C 2', '-C 3', '-a', '-o', '-O', '-i', '-m "a*"', '-P', '-D', '-b', '-e', '-E', '-u1', '-u2', '-s', '-S', '-z', '-f "%s-\\n"', '-f "%d,"', '-v pv',
             '-x 4', '-X 4', '-ac', '-rl', '-ro', '-lO', '-rn', '-oi', '-nr', '-rC2', '-raC 2', '-on', '-q', '-', '--', '-Rn', '-Re', '-rN', '-p', '-w', '-lx4', '-M'],
    'popts': ['', '@popt', '@popt', '@popt @popt', '@popt @popt @popt'],
    'parg': ['a', 'b', 'abc', '"a b"', "'a\\tb'", "'\\n'", '""', "'%B%Fx'", "'%n'", '"\\\\"', "'\\e'", "'a\\cb'", '10', '9', 'B', 'é', '$PWD', '-x', '-', '--', "'\\0101'", "'\\x41'", "'\\M-a'", "'\\C-a'", "'%%'", "'%(?.y.n)'",
             "$'\\t'", "$'a\\nb'", "'\\u41'", "'\\1'", "'\\q'", '-n', '-e', "'\\'", '"$a[@]"', "'*'", "'\\a'", "'%{x%}'", "'a\\'$'\\n''b'"],
    'pargs': ['', '@parg', '@parg @parg', '@parg @parg @parg', '@parg @parg @parg @parg @parg'],
    # typeset.
    'tcmd': ['typeset', 'local', 'integer', 'float', 'export', 'readonly', 'declare', 'typeset -g', 'typeset -i', 'typeset -a', 'typeset -A', 'typeset -U', 'local -a', 'typeset -x', 'typeset -r', 'typeset -l', 'typeset -u',
             'typeset -L 3', 'typeset -R 4', 'typeset -Z 4', 'typeset -E 3', 'typeset -F 2', 'typeset -i 16', 'typeset -T', 'typeset -gx', 'typeset +x', 'typeset +i', 'typeset -gi', 'local -h', 'typeset -aU', 'typeset -t', 'typeset -LZ 3', 'typeset -Ri 5'],
    'tval': ['x=1', 'x=abc', 'x', 'x=(1 2 1)', 'x=(k v)', 'x=', 'x="a b"', 'x=$v y=2', 'x=1 x=2', 'x+=5', 'X=q x', 'x=1.5', 'x=$a', 'x=(@words)', 'x[2]=q', 'x=07', 'x=-3', 'X x=a:b', 'x=(a b c d)', 'x=~', 'x=0x10', 'x=2+3', 'x=$(print 1; false)', 'x=([a]=1 [b]=2)', 'x=*', 'x={a,b}', 'x=ABC y'],
    'tshow': ['print -r -- "<$x>" $#x ${(t)x}', 'print -rl -- "$x[@]"', 'print ${+x} $y', 'typeset -p x', 'print $x[1]', 'print ${(kv)x}', 'print "$x"; x=5; print "$x"', 'x+=3; print "$x"', 'print $X ${(t)X}', 'typeset x', 'x=(7 8 7); print $x ${(t)x}', 'unset x; print ${+x}', 'env | grep "^x="'],
    # Aliases.
    'aname': ['al', 'foo', 'ls', 'print', '-- -x', 'if', 'al2', '"a b"', '=x', 'G', '\\*'],
    'aopt': ['', '', '', '-g', '-s', '-r', '-L', '-m', '+g', '+r', '-gL', '-rL', '-s', '+m', '-Lm', '+'],
    'aval': ['al=print', 'al="print a "', 'foo=bar', 'G="| cat"', 'txt=cat', 'al="print x; print"', 'al=', 'al', "al='print \"q r\"'", 'al="echo \\$v"', 'al=al', 'al="al y"', 'print="print -r pre"', 'al2="al "',  'al="if true; then print t; fi"', 'nope', 'end=done', 'al="for x in"', 'al="{ print"', 'al="print #c"', 'al="a=1"', 'al="noglob print"'],
    'ause': ['al 1', 'al G', 'al al2', 'print G', 'al2 G', './f1.txt', 'a.txt', 'alias al', 'al\\\n 5', '\\al 1', "'al' 1", 'eval al 3', 'eval "al 3"', '$(al 5)', 'print $(al 5)', 'al 1 2; al 3', 'x=al; $x', 'command al', 'unalias al; al 1', 'alias', 'alias -L', 'alias -m "a*"', 'print ${aliases[al]}', 'print $galiases', 'unalias -m "a*"; alias',
             'f() { al in }; f', 'whence al', 'whence -v al', 'whence -c al', 'which al', 'type al', 'noglob al 1', '- al 1', 'al a b; end', 'al a b; do print $x; end', 'al }', 'unalias -a; alias', 'unalias nope', 'disable -a al; al 1', 'print -r - G', 'unalias -s txt; alias -s', 'saliases[x]=print; ./b.x', 'x=1 al 2', 'al>f9; cat f9', '! al; print $?', 'al; al | al2 1'],
    # Positional parameters.
    'set': ['set -- @words', 'set @some', 'set --', 'shift', 'shift @small', 'shift a', 'shift @small a', 'shift -p', 'shift -p @small', 'set -A a @words', 'set -A a', 'set +A a @word', 'argv=(@words)', 'argv[2]=z', 'argv[5]=z', '1=q', '3=t', 'argv[2]=()', 'set -s @words', 'set -', 'set - @words', 'set -x -- q', 'set +x', 'a[2]=()', 'a[2,3]=(@words)', 'shift 5', 'shift -- 1', 'argv+=(@words)', 'unset 1', "set -A a -- @words", 'set -sA a c b a', 'shift 1 1', 'a=("$@")', 'shift a a', 'set -o extendedglob q', '*=(m n)', 'set -y'],
    'sets': ['@set', '@set; @set', '@set; print $#; @set', '@set\n@set\n@set'],
    # Descriptors.
    'fd': ['3', '4', '5', '9'],
    'io': ['exec @fd>o1; print a >&@fd; exec @fd>&-; cat o1', 'exec {fd}>o1; print b >&$fd; print $(( fd > 9 )); exec {fd}>&-; cat o1', 'exec 3<f1; read -u3 x; print $x; read -u 3 x; print $x; exec 3<&-',
           'exec 3>&1; print z >&3 | cat; exec 3>&-', '{ print e >&2 } 2>&1 | cat', 'print a >o1 >o2; cat o1 o2', 'print a | tee o1 >o2; cat o1 o2', 'cat <f1 <f1', 'exec 3<>o1; print rw >&3; cat o1', 'print q >&2 2>o1; cat o1', 'print q 2>&1 >o1; cat o1',
           '{ print 1; print 2 >&2 } >o1 2>&1; cat o1', 'print a >>o1; print b >>o1; cat o1', 'print -u3 x 3>o1; cat o1', 'f >o1; cat o1', 'f() { print in; print err >&2 } 2>o1; f; cat o1', 'exec 1>o1; print hid; exec 1>&2; print c', 'x=$(exec 3>&1; print i >&3); print $x', 'print a >&-; print $?',
           'exec 5<<<here; read -u5 x; print $x; exec 5<&-', '(exec >o1; print sub); cat o1', 'print a &>o1; cat o1', 'print a >&o1; cat o1', 'print a >! o1; print b >| o1; cat o1', 'setopt noclobber; print a >o1; print b >|o1; print c >>o1; cat o1', 'print a > o1 | cat; cat o1', 'read x <f1; print $x', '<f1', '<f1 | cat', '>o1; ls', 'exec {fd}<f1; read -u $fd y; print $y; exec {fd}<&-; print $?',
           '{ print a; exec >&-; } always { : }; print $?', 'print -u 7 x; print $?', 'print {fd}>o1 a; cat o1', ': {fd}>o1; print x >&$fd; cat o1; exec {fd}>&-', 'while read -r l; do print "[$l]"; done <f1', 'for x in 1 2; do print $x; done >o1; cat o1', 'if true; then print y; fi >o1 2>&1; cat o1', 'cat <<<$v >o1; cat o1', 'print a 1>&2 2>&1 | cat', 'exec 3>o1 4>&3; print x >&4; exec 3>&- 4>&-; cat o1', 'f 3>&1', 'cat <&0 <f1', 'repeat 2 print r >>o1; cat o1', 'coproc cat; print -p hi; coproc exit; read -p x; print $x', 'print a 3>&1 >&3 | cat', 'case a in a) print m;; esac >o1; cat o1', 'x=1 >o1; print $x; ls', 'read -u 8 x; print $?'],
    'psub': ['cat <(print a)', 'cat <(print a) <(print b)', 'print x > >(cat); sleep .05', 'cat =(print a)', '[[ -f =(print a) ]]; print $?', 'read x < <(print r s); print $x', 'while read l; do print "<$l>"; done < <(print -l 1 2)', 'f() { cat $1 }; f <(print q)', 'diff <(print a) <(print a); print $?', 'x=(<(:)); print $#x', 'cat <(cat <(print deep))', 'paste -d, <(print -l 1 2) <(print -l a b)',
             'cat =(print -l b a) | sort', 'exec 3< <(print z); read -u3 x; print $x', 'print -r ${$(cat <(print w))}', 'cat <<<$(cat <(print h))', 'cat <(print $v; exit 3); print $?', 'print a | tee >(cat >o1) >/dev/null; sleep .05; cat o1', 'print <(:) | sed "s/[0-9]*//g"', 'x==(print n); print ${#x}'],
    'job': ['(exit 3) & wait $!; print $?', 'true & wait; print $?', 'false & wait $!; print $?', '(print bg) & wait', 'f & wait $!; print $?', '{ print a; exit 5 } & p=$!; wait $p; print $?', 'coproc { read x; print "got $x" }; print -p hey; read -p y; print $y; wait; print $?', 'coproc cat; print -p 1; read -pr z; print $z; exec 3>&p; exec 3>&-; coproc :; wait; print done',
            'sleep .01 & sleep .02 & wait; print $? ${#jobstates}', 'wait 99999; print $?', 'wait %1; print $?', 'x=$( (exit 2) & wait $!; print $?); print $x', '(sleep .01; exit 6) & wait $! ; print $?', 'true & p=$!; wait $p; wait $p; print $?', 'print $(( $! )); : & print $(( $! > 0 )); wait', '( trap "print T" EXIT; exit 4 ) & wait $!; print $?', 'print a & wait; print b', '(exit 1) & (exit 2) & wait $!; print $?', 'coproc print one; cat <&p; print $?', '{ sleep .01; print late } & print early; wait', 'wait nope; print $?', 'f() { (exit 9) & wait $!; return $? }; f; print $?', 'print x | (cat; exit 3) & wait $!; print $?', 'jobs; print $?', 'fg; print $?', 'bg %1; print $?', 'disown; print $?', 'true &| ; wait; print $?', 'true &!; print $?'],
    'hash': ['hash foo=/x/foo; hash -m "foo*"', 'hash foo=/x/foo; whence foo', 'hash foo=/x/foo; print $commands[foo]', 'hash -d nd=/usr; print ~nd; cd ~nd; print -P %~', 'hash -d nd=/usr; hash -d', 'hash -dL nd=/usr', 'hash -r; hash; print $?', 'hash nosuchcmd; print $?', 'hash cat; print $?', 'hash cat; hash | grep cat', 'hash -v cat', 'hash -L foo=/x/y; hash -L | grep foo', 'unhash foo; print $?', 'hash foo=/x/y; unhash foo; whence foo; print $?', 'hash foo=./ex; foo a', 'hash -d a=/x b=/y; hash -d a; print ~b', 'hash -dm "n*"', 'rehash; print $?', 'whence -v cat print f if', 'whence -c f', 'whence -w cat print f if nosuch al', 'whence -a print', 'whence -p print; print $?', 'whence -m "whe*"', 'whence -s cat', 'whence nosuch; print $?', 'command -v print cat f; print $?', 'command -V print if', 'which print; which f', 'where print', 'type f print cat', 'PATH=; cat f1; print $?', 'PATH=.; ex 1; print $?', 'path=(. $path); ex 2', './ex 3 4', './f1; print $?', 'nosuchcmd a; print $?', '/no/such; print $?', './d; print $?', 'd; print $?', 'command ex; print $?', 'builtin print a; builtin cat; print $?', 'command print a', 'command f; print $?', 'exec ./ex 5; print no', '(exec nosuch; print no); print $?', 'command_not_found_handler() { print "nf $*"; return 5 }; zork 1; print $?', '=cat f1', 'print =cat', 'print =nosuch; print $?', 'disable print; print a; print $?', 'enable print; print a', 'disable -f f; f; enable -f f; f', 'disable -r if; if; print $?', 'print() { builtin print "[$@]" }; print a', 'unfunction f; f; print $?', 'unset -f f; f; print $?', 'cat() { print fn }; cat; command cat f1', 'exec -a nm ./ex 1', 'noglob print *', '- print a', 'builtin nosuch; print $?', 'FOO=1 ./ex $FOO', 'whence -x 2 f', 'functions f', 'functions -t f; f'],
    'auto': ['autoload af; af 1 2', 'autoload -U af; af 1', 'autoload -Uz af bf; bf; af', 'autoload nofn; nofn; print $?', 'autoload +X af; functions af', 'autoload +X nofn; print $?', 'autoload af; whence -v af', 'autoload af; functions af', 'autoload kf; kf 1; kf 2', 'autoload -k kf; kf 1; kf 2', 'autoload -z kf; kf 1', 'autoload ./fp/af; af 3', 'autoload $PWD/fp/af; af 3', 'autoload -r af; af 1', 'autoload -R nofn; print $?', 'autoload -X; print $?', 'autoload af; unfunction af; af; print $?', 'autoload af; print $+functions[af] $functions[af]', 'fpath=(); autoload af; af; print $?', 'autoload -w none.zwc; print $?', 'autoload af; af() { print mine }; af', 'autoload sf; sf; print $?; sf', 'autoload af; (af 7); af 8', 'autoload rf; rf; print $?', 'autoload -m "a*"; print $?', 'autoload af; x=$(af q); print $x', 'autoload nf; nf; whence -v inner; nf', 'autoload -Uz af; whence -w af; af; whence -w af', 'autoload -d ./fp/af; af 1', 'autoload -t af; af 2', 'autoload +X -U af; af 4', 'autoload tf; tf; print $?'],
    'mod': ['zmodload zsh/zutil\n@zutil'],
    'zutil': ["zstyle ':a:*' st @some; zstyle -s ':a:b' st x; print -r -- $? $x", "zstyle ':a:*' st @some; zstyle -a ':a:b' st x; print -r -- $? $#x $x", "zstyle ':a:*' st yes; zstyle -b ':a:b' st x; print $? $x; zstyle -t ':a:b' st; print $?", "zstyle ':a:*' s1 @some; zstyle ':a:b*' s2 q; zstyle -L", "zstyle ':a:*' s1 @some; zstyle ':a:b*' s1 q; zstyle",
              "zstyle ':*' st 1; zstyle ':a:*' st 2; zstyle ':a:b' st 3; zstyle -s ':a:b' st x; print $x; zstyle -d ':a:b' st; zstyle -s ':a:b' st x; print $x", "zstyle -e ':a' st 'reply=($v e)'; zstyle -a ':a' st x; print $x", "zstyle ':a' st @some; zstyle -m ':a' st '@pat'; print $?", "zstyle ':a' st @word; zstyle -T ':a' st @word; print $?; zstyle -T ':b' st; print $?", "zstyle ':a' st @some; zstyle -g x ':a' st; print $x; zstyle -g x; print $x; zstyle -g x ':a'; print $x",
              "zstyle ':a' st @some; zstyle -s ':a' st x '@parg'; print -r -- $x", "zstyle -q ':a' st; print $?", "zstyle -s ':a' st x; print $? ${+x}", "zstyle -d; zstyle -L; print $?", "zstyle ':a' st x; zstyle -d ':b'; zstyle -d ':a'; zstyle -L", "zstyle -x a; print $?", "zstyle ':a' ; print $?", "zstyle -L ':a' ':b' s; print $?",
              'set -- @zpargs; zparseopts @zpopts @zpspecs; print $? "$@"; print -r -- $oa / $ob; print -r -- ${(kv)oh}', 'typeset -A oh; set -- @zpargs; zparseopts @zpopts -A oh @zpspecs; print $? "$@"; print -r -- ${(kv)oh} $oa', 'f() { zparseopts -D -E -- @zpspecs; print $? "$@" / $oa / $ob }; f @zpargs',
              'zformat -f x "@zf" a:@zfv b:@zfv; print -r -- "$? <$x>"', 'zformat -f x "@zf@zf" a:@zfv b:@zfv c:@num; print -r -- "$? <$x>"', 'zformat -a x " @plain " @zfa @zfa @zfa; print -rl -- $x', 'zformat -F x "@zf" a:@zfv b:@zfv; print -r -- "$? <$x>"', 'zformat -q x; print $?', 'zformat -f x "%a"; print -r -- "<$x>" $?', 'zregexparse; print $?'],
    'zpopts': ['', '-D', '-E', '-D -E', '-K', '-a oa', '-D -K', '-M', '-F', '-D -F', '-a oa -D', '-D -E -a oa'],
    'zpspecs': ['a=oa b:=ob', 'a b: c::', 'a+=oa b+:=ob', 'a -long=oa -name:=ob', 'a=oa -all=a b:=ob', 'a b c', 'v+ a:', 'a:-=oa', 'v -lo=oa -long:=ob', 'x', 'a=oa a=ob', '+a=oa', 'a: -opt=oa'],
    'zparg': ['-a', '-b', 'v', '-ab', '-bv', '--long', '--name', '--name=x', '--long=5', '-c', '-c1', '--', '-', 'x', '-z', '-vv', '-a -a', '""', '--all', '-b -a', '--opt', '+a', '-b ""'],
    'zpargs': ['', '@zparg', '@zparg @zparg', '@zparg @zparg @zparg', '@zparg @zparg @zparg @zparg'],
    'zf': ['%a', '%b', '[%a|%b]', '%5a|', '%-5a|', '%.2a', '%5.2b|', '%(a.yes.no)', '%(b,Y,N)', '%3(a.y.n)', '%-3(a.y.n)', '%%', '%c', '%z', '%(z.y.n)', '%(a:%b:no)', '%', '%(a', '%a%', '%-5.3b|', '%((a.x.y)', '%(a.%(b.1.2).3)', '%0a', '%(1a.y.n)', '%(c.t.f)'],
    'zfv': ['1', 'foo', 'abcdef', '3', '', '0', '"a b"', 'é', '-2', '%b', 'a:b'],
    'zfa': ['a:1', 'foo:bar', 'long:x', '"a b:c"', 'nocolon', 'é:e', ':v', 'k:', 'a\\:b:c', 'x:y:z', '"a\\\\:b:c"'],
    'hist': ['fc -l', 'fc -ln', 'fc -lr', 'fc -l 1', 'fc -l 2 3', 'fc -l -2', 'fc -l -1', 'fc -l p', 'fc -l nosuch; print $?', 'fc -lm "p*"', 'fc -l 1 -2', 'fc -ln -3 -1', 'fc -l 3 1', 'fc -l a=b', 'fc -ln print=echo 1 2', 'fc -l 99; print $?', 'print $history[2]', 'print ${(k)history}', 'print $HISTCMD', 'history', 'history 2', 'history -n', 'fc -e - p; print $?', 'r; print $?', 'fc -p; fc -l; print $?', 'fc -P; print $?', 'fc -W h1; cat h1', 'fc -A h1; cat h1', 'fc -R h0; fc -l', 'fc -l 0; print $?', 'fc -lr 1 2', 'fc -l -- -1', 'fc -lL', 'fc -lI', 'fc -s; print $?', 'print -s; fc -l', 'print -S "a b  c"; fc -l', 'print -s "x"; fc -l -1', 'print $historywords[1,4]', 'fc -l -5 -3', 'fc -l "?rep"', 'fc -ln "ech" "ech"', 'setopt histignoredups; print -s same; print -s same; fc -l -2', 'fc -nl -r', 'fc -lx; print $?', 'fc -l 1 2 3; print $?'],
    'bang': ['!!', '!1', '!-2', '!e', '!?rep?', '!$', '!!:1', '!!:*', '!!:^', '!!:$', '!1:s/a/X/', '!!:gs/o/0/', '!!:1-2', '!!:0', '!!:p', '!nosuch', '!!:h', '!!:t', '!#', 'print a !#:1', '^a^b^', '^a^b', '!{1}', '\\!!', "'!!'", '"!!"', '!!:q', '!!:x', '!1:2*', '!1:2-', '!1:-2', '!:2', '!*', '!^', '!%', '!?z?:%', '!!:r', '!!:e', '!!:u', '!!:&', '!=x', '! x', '!!:9', '!99', '!e:1:s/a/b/:p'],
}

SETUP = '''v=foo e= sp="p q" i=3 pt='f*'; a=(b "c d" a); typeset -A h=(k val)
f() { print "f $# $1"; return 2 }
'''

FILES = '''print -l l1 'l 2' >f1; mkdir d fp; ln -s f1 ln; ln -s gone dang; : >empty; print -r -- '#!/bin/sh
echo "ex $*"' >ex; chmod +x ex; print t >f1.txt; print u >a.txt; print w >b.x
'''

AUTOFILES = r'''mkdir fp; fpath=($PWD/fp); print -r 'print "af $0 $*"; return 4' >fp/af; print -r 'bf() { print "bf $0" }; bf "$@"' >fp/bf
print -r 'kf() { print "k $1" }; print load' >fp/kf; print -r 'print ${(j:,:)funcstack}; if' >fp/sf; print -r 'return 6' >fp/rf
print -r 'inner() { print i }; inner; print o' >fp/nf; print -r 'trap "print X" EXIT; print $LINENO; false' >fp/tf
'''

HISTORY = '''HISTSIZE=50 SAVEHIST=50; print -s 'echo one two'; print -s 'print a b c'; print -s -- 'ls -l /usr/lib/x.y'; print -s 'echo "q r" z'
print -r 'old one
old two' >h0
'''

GROUPS = {
    'here-document': [
        'cat <<@eof\n@lines@eof', '@reader <<EOF\n@linesEOF\n', "@reader <<'EOF'\n@linesEOF\n", '@reader <<-EOF\n@lines\tEOF\n', "@reader <<-\\EOF\n@lines\tEOF\n", 'cat <<A <<B\n@linesA\n@linesB\n',
        'cat <<A; cat <<"B"\n@linesA\n@linesB\n', 'x=$(cat <<EOF\n@linesEOF\n); print -r -- "$x"', 'for x in 1 2; do cat <<EOF\n$x @lineEOF\nEOF\ndone', 'for x in 1 2; do\ncat <<EOF\n$x @line\nEOF\ndone', 'g() {\ncat <<-EOF\n@lines\tEOF\n}\ng 1; functions g', 'cat <<EOF | sort\n@linesEOF\n',
        'cat <<EOF && print ok\n@linesEOF\n', 'if cat <<EOF; then print y; fi\n@linesEOF\n', '( cat <<EOF\n@linesEOF\n)', 'eval "cat <<EOF\n@linesEOF\n"', "eval 'cat <<EOF\n@linesEOF'", 'cat <<EOF\n@lines', "cat <<'E F'\n@linesE F\n", 'cat <<$v\n@lines$v\n', 'while read x; do print "$x"; done <<EOF\n@linesEOF\n', 'x=`cat <<EOF\n@linesEOF\n`; print -r -- "$x"', 'case x in x) cat <<EOF;;\n@linesEOF\nesac', '{ cat <<A; read x } <<B\n@linesA\n@linesB\nprint $x', 'f <<EOF >o1; cat o1\n@linesEOF\n', 'cat <<EOF - <<<$v\n@linesEOF\n', 'cat 3<<EOF <&3\n@linesEOF\n',
    ],
    'here-string': ['@reader <<<@word', '@reader <<< @word', 'cat <<<@word@word', 'cat <<<$a', 'cat <<<"$a"', 'cat <<<@word <<<@word', 'x=$(<<<@word); print -r -- $x', '<<<@word', 'g() { cat <<<$1 }; g @word; functions g', "read x y <<<@word; print -r -- $x/$y", '@ifs read -A x <<<"$sp:@word"; print -rl -- $x', 'cat <<<$(print -l 1 2)', 'cat <<<"a\nb"', '@reader <<<$h', 'cat <<<*', 'cat <<<{a,b}', 'cat <<<~'],
    'case': [
        'case @plain in @pat) @act @term @pat) @act @term *) @act;; esac; @show', 'case @plain in (@pat) @act@term (@pat|@pat) @act;; esac; @show', 'case @word in\n@pat | @pat )\n@act\n@term\n@pat)\n@act\nesac\n@show', 'for x in a b c; do case $x in @pat) @loopact@term b) @loopact@term *) @loopact;; esac; done; @show', 'case @plain { @pat) @act;; (@pat) @act;; }; @show', 'case @plain in esac; @show', 'setopt extendedglob\ncase @plain in @pat) @act@term @pat) @act;; esac; @show', 'g() { case @plain in (@pat) @act@term (@pat|@pat) @act;; esac }; g; functions g', 'case "$v" in f*) print 1 ;| *o) print 2 ;& nope) print 3 ;| x) print 4;; foo) print 5; esac', 'x=$(case @plain in @pat) @act;; esac); print -r -- $x', 'case $(false) in *) print $?;; esac; @show', 'false; case x in y) ;; esac; print $?', 'case @plain in (@pat)) @act;; esac; @show',
    ],
    'for': [
        'for x in @words; do @body; done; @show', 'for x (@words) @body', 'for x in @words; { @body }; @show', 'for x in @words\ndo\n@body\ndone', 'for x y in @words @word; do print -r -- "$x-$y"; done', 'for x; do @body; done', 'for x\ndo @body; done', 'for ((i=0; i<3; i++)); do print $i; done; print $i', 'for ((i=0; i<@num; i++)) print $i', 'for ((;;)); do (( ++i > 6 )) && break; print $i; done', 'for ((i=@num; i; i--)) { print $i }', 'foreach x (@words)\n@body\nend', 'for 1 in a b; do print $1; done; print $1', 'for x y z (@words) print -r $x,$y,$z', 'g() { for x; do @body; done }; g @words; functions g', 'for x in a b; do for y in 1 2; do [[ $y = 1 ]] && @brk; print $x$y; done; done; @show', 'g() { for x y in $@; do print $x$y; done; for ((i=0;i<2;i++)) { print $i } }; functions g; g 1 2 3', 'for x in; do print no; done; @show', 'for x in $(print a b) $nope "$e"; do print "[$x]"; done', 'x=0; for x in a b; do :; done | cat; print $x', 'for x in a b; do ( [[ $x = b ]] && exit 4; print $x ); done; print $?', 'for x ( a b ) { @body } always { print A }', 'integer x; for x in 1 2 1+1; do print $x; done', 'typeset -r x=1; for x in a; do print $x; done; print n', 'for ((i=0,j=5; i<j; i++,j--)); do print $i$j; done',
    ],
    'loop': [
        'repeat @small; do print r; done; @show', 'repeat @small print r', 'repeat 3 { (( n++ )) }; print $n', 'n=0; while (( n < 3 )); do (( n++ )); @brk2; print $n; done; @show', 'n=0; until (( n >= 3 )); do (( n++ )); @brk2; print $n; done; @show', 'while false; do :; done; print $?', 'n=0; while (( n++ < 2 )) { print $n }', 'n=0; while (( n++ < 2 )) print $n', 'repeat 2; do repeat 2; do print x; @brk; done; done; @show', 'n=3; while (( n-- )); do false; done; print $?', 'repeat $(print 2) print q', 'repeat -1 print q; print $?', 'repeat x print q; print $?', 'n=0; while { (( n++ )); (( n < 3 )) }; do print $n; done', 'while :; do while :; do break @small; done; print o; break; done; @show', 'n=0; while (( n < 3 )) do (( n++ )); continue @small; print no; done; print $n', 'n=0; until false; do print $n; (( n++ > 1 )) && { @brk } done', 'g() { while true; do return 4; done }; g; @show', 'g() { repeat 2 { print a }; while (( n )) { : }; until true; do :; done }; functions g', 'repeat 2 repeat 2 print n', 'n=0; do_it() { while (( n < 2 )); do (( n++ )); done; print $n }; do_it',
    ],
    'select': [
        'print -l @plain @small @plain | select x in @words; do print -r -- "[$x] $REPLY"; done; @show', 'print -l 1 2 9 | select x (@words) { print "<$x>"; break }', 'PROMPT3="? "; print -l "" 1 | select x in a b c; do print $x; done', 'select x in a b </dev/null; do print n; done; @show', 'print 2 | { select x in a b c d e f g h i j k l m; do print $x; break; done }; @show', 'set -- p q; print 2 | select x; do print $x; break; done', 'print 1 | select x in; do print n; done; @show', 'print -l 1 1 | select x in a "b c" d; do [[ -n $n ]] && break; n=1; print $x; done; @show', 'COLUMNS=20; print 1 | select x in aaaa bbbb cccc dddd eeee ffff; do print $x; done', 'print " 2 " | select x in a b; do print "<$x>" "<$REPLY>"; done',
    ],
    'read': [
        "print '@data' | @ifs@rd", "printf '@data' | @ifs@rd", "print -r '@data' | @ifs@rd", "printf '@data\\n' | while @ifsread @readopt x y; do print -r -- \"<$x|$y>\"; done", "print '@data' | { @ifs@rd; @rd }", "printf '@data' >r1; exec 3<r1; read -u 3 @readopt @names; print -r -- $? \"<$x|$y|$z>\"", 'print "@data" | read -d @plain x; print -r -- "$? <$x>"', "x=(1 2); print '@data' | read 'x[1]' y; print -r -- $? $x $y", "print '@data' | { read -k @small x; print -r -- \"$? <$x>\"; read y; print -r -- \"$y\" }", 'read x </dev/null; print $? "<$x>"', 'read -t 0 x </dev/null; print $?', 'read -t 0.01 x < <(sleep .1); print $?', 'typeset -A x; print a b | read -A x; print $? ${(kv)x}', 'integer x; print 2+3 | read x; print $? $x', "typeset -r x=1; print 5 | read x; print n $?", 'print abc | read -A 1a; print $?', 'print y | read -q x; print $? $x', 'print n | read -q; print $? $REPLY', 'print "a b" | read -r -A -E x; print $x', 'print -n "a b" | (read x y; print $? $x $y)', 'read -u 9 x; print $?', 'read -z x; print $?', 'print "l1\\nl2" | (read; print -r $REPLY; read -r x; print $x)',
    ],
    'getopts': [
        'while getopts @optstr o @optargs; do print -r -- "$? $o <$OPTARG> $OPTIND"; done; print -r -- "$? $o $OPTIND"', 'set -- @optargs\nwhile getopts @optstr o; do print -r -- "$o ${OPTARG-unset} $OPTIND"; done; shift $((OPTIND-1)); print -r -- "$@"', 'g() { local o; while getopts @optstr o; do print "$o $OPTARG"; done; print $OPTIND }; g @optargs; g @optargs; print $OPTIND', 'g() { local OPTIND=1 OPTARG; getopts @optstr o "$@"; print "$? $o $OPTARG $OPTIND" }; g @optargs; g @optargs', 'getopts @optstr o @optargs; print $? $o $OPTIND; OPTIND=1; getopts @optstr o @optargs; print $? $o $OPTARG $OPTIND', 'getopts a; print $?', 'getopts a 1x -a; print $?', 'OPTIND=2; getopts ab o -a -b; print $o $OPTIND', 'OPTERR=0; getopts a o -z; print $? $o $OPTARG', 'getopts ab o -ab; getopts ab o -ab; print $o $OPTIND; getopts ab o -ab; print $? $o $OPTIND', 'getopts; print $?',
    ],
    'test': ['test @testexpr; print $?', '[ @testexpr ]; print $?', '[ @testexpr; print $?', '[ @testexpr ] && print y || print n', 'if [ @testexpr ]; then print y; else print n$?; fi', 'setopt extendedglob; test @testexpr; print $?'],
    '[[': ['[[ @condexpr ]]; print $? $match $MATCH', 'if [[ @condexpr ]]; then print y; else print n; fi', 'setopt extendedglob; [[ @condexpr ]]; print $? $match $mbegin', '[[ @condexpr ]] && print y || print n', 'g() { [[ @condexpr ]] }; g; print $?; functions g', '[[ @value\n = @pat\n]]; print $?', '[[ @condexpr && \n @condexpr ]]; print $?'],
    'eval and source': [
        "eval '@nest'; @show", 'eval "@nest"; @show', "print -r '@nest' >s1; source ./s1 @words; @show", "print -r '@nest' >s1; . ./s1 @words; print $# $?", "print -r '@nest' >s1; path=(. $path); source s1 q; . s1; @show", 'eval @some; @show', 'eval; print $?', 'false; eval ""; print $?', "eval 'print a' 'b;' print c", "g() { eval 'local z=1; print $z'; print $z }; g", 'source nosuch; print $?', '. ./nosuch; print $?', "print -r 'return 3; print n' >s1; source ./s1; print $?", "print 'print $0 $1 $#; shift' >s1; set -- p q; source ./s1; print $#; source ./s1 z; print $#", "print 'if' >s1; source ./s1; print $?", "eval 'if'; print $?", "eval 'print $(( 1/0 )); print n'; print $?", "print 'exit 3' >s1; (source ./s1; print n); print $?", "print 'print $funcstack $funcfiletrace' >s1; g() { . ./s1 }; g", "eval 'print $LINENO\n print $LINENO'", "g() {\n eval 'print $LINENO'\n print $LINENO\n}\ng", "print 'print $ZSH_EVAL_CONTEXT' >s1; . ./s1; eval '. ./s1'; g() { eval 'print $ZSH_EVAL_CONTEXT' }; g; print $(. ./s1)", "eval 'print a; false'; print $?", "eval 'g() { print $0 }'; g", "eval \"x='@word'\"; print -r -- $x", "source d; print $?", 'source; print $?', "print -n 'print nonl' >s1; . ./s1", "eval 'for x in 1 2; do' 'print $x' '; done'",
    ],
    'function': [
        '() { print "$# $1 $0"; return 3 } @words; print $?', 'function { print an $1 } @word', 'g() print one; g; functions g', 'function g h { print $0 }; g; h', 'g() { print $0; h() { print $0 }; h }; g; h; functions g h', 'g () { return @num }; g; print $?', 'g() { print $@; shift; (( $# )) && g "$@"; print r$# }; g a b c', 'g() { local x=1; h; print $x }; h() { print $x; x=2 }; g; print "<$x>"', 'g() { local x; print "<$x>"; x=5; h; print $x }; h() { local x=$x; x+=1; print $x }; x=o; g; print $x', '() { () { print $funcstack } }', 'g() { @nest }; g @words; print $?', 'function g() { print a } always { print b }; g', 'g() { { return 2 } always { print A$? } }; g; print $?', 'g() { print -- $1 }; g x > o1; cat o1', 'g() ( x=5; print $x ); x=1; g; print $x', 'g() { FOO=2 h; print $FOO }; h() { print $FOO }; FOO=1; g', 'x=1 () { print $x } ; print $x', 'g() { unset v; print "<$v>" }; g; print "<$v>"', 'g() { local v; unset v; v=new; print $v }; g; print $v', 'function a-b.c { print odd }; a-b.c', 'g(){ print x;}; g', 'g() { exit 3 }; (g); print $?', 'unfunction g; print $?', 'functions[g]="print fg \\$1"; g 1; functions g', 'g() { h() { print new }; print old }; g; h; g', 'g() { g() { print second }; print first }; g; g', 'FUNCNEST=5; g() { g }; g; print $?', 'g() { print ${funcstack[1]} $LINENO ${functrace[1]} }\n\ng', 'functions -c f g; g 1', 'g() { [[ -n $1 ]] || return; print $1 }; g; print $?; g z', 'functions nosuch; print $?', 'g() { print a } 2>&1 >o1; g; cat o1; functions g',
        '() { local -a x; x=(@words); print $#x }; print $+x', 'function g { @cmd; @cmd }; g; print $?', 'g() { @cmd; @cmd; @cmd }; functions g',
    ],
    'function options': [
        'g() { emulate -L @emul; @optshow }; g; @optshow', 'g() { setopt localoptions @opt; @optshow }; g; @optshow', 'g() { emulate -L zsh; setopt @opt; @optshow }; setopt @opt; g; @optshow', 'g() { setopt @opt; @optshow }; g; @optshow', 'emulate @emul -c "@optshow"; @optshow', 'emulate -R @emul; @optshow', 'emulate @emul; emulate; @optshow', 'g() { unsetopt localoptions @opt; }; setopt @opt; g; [[ -o @opt ]]; print $?', 'g() { setopt local_options no_@opt; @optshow }; g; @optshow', 'g() { emulate -L sh; h }; h() { @optshow }; g', 'emulate -L @emul; @optshow', 'emulate sh -c "g() { @optshow }"; g; @optshow', '(setopt @opt; @optshow); @optshow', 'setopt nosuch; print $?', 'set -o @opt; @optshow; set +o @opt; @optshow', 'g() { emulate -L zsh -o @opt; @optshow }; g', 'setopt @opt; f @words; g() { @cmd }; g; print $?', 'emulate -l @emul | head -4', 'g() { setopt localoptions; set -@letter; @cmd; @cmd }; g; print $?', 'setopt @opt; @optshow; @nest',
    ],
    'trap': [
        "trap '@trapbody' @sig; @cmd; @cmd; print e", "g() { trap '@trapbody' @sig; @cmd; @cmd }; g; print $?", "g() { trap '@trapbody' EXIT; h; print b }; h() { trap '@trapbody' EXIT; print h }; g; print $?", "(trap '@trapbody' @sig; @cmd; @cmd); print $?", "TRAP@tsig() { print F$1; return @small }; @cmd; @cmd; print e", "g() { TRAPEXIT() { @trapbody }; @cmd }; g; print $?", "trap '@trapbody' @sig; (@cmd; @cmd); print $?", "trap '@trapbody' USR1; kill -USR1 $$; @cmd; print e", "trap 'print T' EXIT; trap - EXIT; print n", "trap 'print T' @sig; trap", "trap 'print a' EXIT ZERR; false; trap; trap - ZERR; false", "g() { setopt localtraps; trap 'print in' ZERR; false }; trap 'print out' ZERR; g; false", "x=$(trap 'print T' EXIT; print a); print $x", "trap 'print T' EXIT; exec true", "trap 'print D' DEBUG; x=1; print $x", "g() { false; print x }; trap 'print Z' ZERR; g; g || true", "set -e; trap 'print T$?' EXIT; @cmd; print n", "g() { setopt localoptions errreturn; trap 'print Z' ZERR; @cmd; print n }; g; print $?", "trap 'print T' nosuch; print $?", "trap '' USR1; kill -USR1 $$; print ok", "trap 'print P' USR1; ( kill -USR1 $$ ); print q", "trap; print $?", "f() { false }; trap 'print Z$?' ZERR; f; if f; then :; fi; ! f; f && :; print e", "trap 'print D$ZSH_DEBUG_CMD' DEBUG; @cmd; @cmd",
    ],
    'printf': ["printf '@fmts' @fargs; print \" $?\"", "printf '@fmts' @fargs; print \" $?\"", "printf '@fmts' @fargs; print \" $?\"", "printf -v x '@fmts' @fargs; print -r -- \"$? <$x>\"", 'printf; print $?', "printf -- '@fmt' @farg; print", "printf -v x '%s ' @fargs; print -rl -- $x", "a=(); printf -v a '%s ' @fargs; print -rl -- $a", "x=(@fargs); printf '%s,' $x; print", "printf @farg; print"],
    'print': ['print @popts @pargs; print "|$?"', 'print @popts @pargs; print "|$?"', 'print @popts @pargs; print "|$?"', 'print @popts -- @pargs; print "|$?"', 'print @popts @pargs @pargs >o1; cat o1', 'print @popts -f "@fmts" @fargs; print "|$?"', 'print @popts -v pv @pargs; print -r -- "$? <$pv>"', 'print -aC 2 @popts @pargs @pargs'],
    'echo': ['echo @eopts @pargs', 'echo @eopts @pargs; print $?', 'setopt bsdecho; echo @eopts @pargs', 'emulate sh; echo @eopts @pargs', 'echo @eopts @word @word', 'pushln x; print $?'],
    'typeset': ['g() { @tcmd @tval; @tshow }; g; @tshow', 'g() { @tcmd @tval; @tshow }; x=out; g; print "<$x>"', '@tcmd @tval; print $?; @tshow', '@tcmd @tval; @tcmd @tval; @tshow', 'g() { @tcmd @tval; h; print "$x" }; h() { @tcmd @tval; @tshow }; g; print "$x"', 'typeset x=1; g() { typeset -g x=2; local x=3; typeset -g x=4; print $x }; g; print $x', 'x=(1 2); g() { @tcmd x; @tshow }; g; @tshow', 'export x=1; g() { local x=2; env | grep "^x=" }; g', 'g() { local a=(@words) b=@word c; print $#a "<$b>" "$c" }; g', 'typeset -T XP xp :; xp=(@words); print $XP; XP=q:r; print $#xp', 'local x=5; print $x', 'readonly x=1; x=2; print n', 'readonly x=1; g() { local x=2; print $x }; g', 'typeset -f f', 'typeset +f', 'typeset -m "x*"', 'x=1; typeset +m "x*"', 'unset x y; print $?', 'unset "a[2]"; print $a', 'unset "h[k]"; print $#h', 'unset -m "sp*"; print "<$sp>"', 'unset 1x; print $?'],
    'alias': ['alias @aopt @aval\n@ause', 'alias @aopt @aval\n@ause', 'alias @aopt @aval @aval\n@ause\n@ause', 'alias @aopt @aval; al 1\nal 2', 'alias -g @aval\n@ause', "alias al=print; g() { al x }\nunalias al; g; functions g", 'alias @aopt @aname; print $?', 'unalias @aopt @aname; print $?', 'aliases[@aname]=print; alias', 'setopt noaliases; alias al=print\nal 1', 'alias @aopt @aval\nx=$(@ause); print -r -- $x', "alias al='print a'\neval 'al'; (al); { al }; if al; then al; fi; al && al"],
    'positional': ['set -- @words; @sets; print -rl -- $# "$@"; print -rl -- "$a[@]"', 'g() { @sets; print -r -- $# "$1" $2 $* }; g @words; print $#', 'set -- @words; print -r -- $#* ${#} $#@ "$*" $1 ${2} ${10} $argv[1] ${@[2]} ${*:1:1} "${@:2}"', 'set -- a b c; x=("${(@)argv[2,-1]}"); @set; print $? $x / $@', '@sets; print $?; print -rl -- "$@"', 'set -- "a b" c; IFS=@plain; print "$*"; print $*; x=$*; print $x', 'set -- @words; for x; do print "[$x]"; done; while (( $# )); do print $1; shift; done'],
    'descriptor': ['@io', '@io', '@io\n@io', 'g() { @io }; g', '( @io )', '{ @io } 2>&1'],
    'process substitution': ['@psub', '@psub', '@psub\n@psub', 'g() { @psub }; g', 'x=$(@psub); print -r -- $x'],
    'job': ['@job', '@job', '@job\n@job', 'g() { @job }; g; print $?', '( @job ); print $?', 'x=$(@job); print -r -- $x'],
    'lookup': ['@hash', '@hash', '@hash\n@hash', 'g() { @hash }; g', '( @hash ); print $?'],
    'autoload': ['@auto', '@auto\n@auto', 'g() { @auto }; g', '( @auto ); print $?'],
    'zutil': ['zmodload zsh/zutil\n@zutil'],
    'history': ['@hist', '@hist', '@hist\n@hist', '@hist; print $?'],
    # Read as typed by an interactive shell, see Maker.script.
    'history expansion': ['print -r -- @bang\n', 'print -r -- @bang\nprint -r -- @bang\n', 'print -r x@bang\n', '@bang\n', '@bang z\n@bang\n'],
    'control': [
        '@cmd && @cmd || @cmd; print $?', '{ @cmd } always { @cmd }; print $?', 'if @cmd; then print y; elif @cmd; then print z; else print n; fi; print $?', 'if @cmd { print y } else { print n }', '! { @cmd }; print $?', '@cmd | @cmd; print $?', 'x=$(@cmd); print $? "<$x>"', 'time ( @cmd ) 2>/dev/null; print $?', '(@cmd; @cmd) | cat; print $?', 'set -e; @cmd; print n', 'setopt errexit; g() { @cmd; print i }; g || print o; g; print n', 'setopt errreturn; g() { @cmd; print i }; g; print n', 'if [[ a = a ]] { print y }', 'if (( 1 )) print y', 'g() { { @cmd; print t } always { print a; @cmd }; print e }; g; print $?', '@cmd; print $?; print $_', 'exit @num', '(exit @num); print $?', 'x=5 y=$x; print $y; x=1 z=$x f $z', '- @cmd; print $?', '@cmd &>/dev/null; print $?', 'print $? $_ $# $0', 'x=1 @cmd; print $? $x', 'set -x; @cmd; x=(a b); [[ a = b ]]; (( 1 ))',
    ],
}
SLOTS['eof'] = ['EOF', "'EOF'", '"EOF"', '\\EOF', "E'O'F"]
SLOTS['brk'] = ['break', 'continue', 'break 2', 'continue 2', 'break 1', 'break 3', ':']
SLOTS['brk2'] = ['(( n == 2 )) && break', '(( n == 2 )) && continue', ':', '[[ $n = 1 ]] && continue']
SLOTS['ifsread'] = [text + 'read' for text in SLOTS['ifs']]
SLOTS['rd'] = ['read @readopt @names; print -r -- "$? <$x|$y|$z>" "$REPLY" $reply', 'read -A x; print -rl -- $? $#x $x', 'read @readopt x y; print -r -- "$? <$x|$y>"']
SLOTS['nest'] = ['g() { print g$1; h() { print h$0 }; h }; g 1; h', 'print $1; f 2', 'x=5; return 4; print n', 'local x=3; print $x', 'print @word; false', '@cmd; @cmd', 'g() { print $LINENO; @cmd }\ng; @cmd', 'for x in 1 2; do @cmd; done', 'trap "print T" EXIT; print b', 'set -- n m; print $#', 'print $0 $#', '() { print $1 $0; @cmd } z']
SLOTS['tsig'] = ['EXIT', 'ZERR', 'DEBUG', 'USR1']
SLOTS['letter'] = list('eufnxvk')
SLOTS['eopts'] = ['', '-n', '-e', '-E', '-ne', '-nE', '-x', '--', '-', '-en -n', '-ee', '-e -E']

WRAPS = [
    '{0}', '{0}', '{0}', '{0}', '{0}', 'wr() {{\n{0}\n}}\nwr one two', '(\n{0}\n)\nprint -r -- $?', '{{\n{0}\n}} | cat', '{{\n{0}\n}} always {{ print always }}', 'for wr in 1 2; do\n{0}\ndone', 'print -r -- "$(\n{0}\n)"', 'if true; then\n{0}\nfi',
]
# These read the lines of the script itself, or must begin one.
BARE = {'history expansion', 'alias', 'here-document'}
# Left out besides: `wait -n`, which 5.9.3 lacks; a process substitution in a
# condition, which zsh refuses; a job of the shell above named by its number in
# a subshell; `kill $$` in a subshell, which has no process of its own; `fc -s` in
# a subshell, which ends with it in zsh; and what 5.9.3 and the development version answer differently: the
# traps after an `always` list and the order of the options of zparseopts.
SKIP = re.compile(
    r'(^|[ ;{])wait -|bareglobqual|\[\[[^\n]*[=<]\(|(?s:\(.*\bwait %)'
    r'|(?s:(ERR|errexit|errreturn).*\balways\b|\balways\b.*(ERR|errexit|errreturn))'
)


class Maker:
    def __init__(self, seed, only):
        self.random = random.Random(seed)
        self.names = [name for name in GROUPS if not only or name in only]

    def fill(self, template):
        while match := re.search(r'@([a-z]+)', template):
            name = match[1]
            while name not in SLOTS:
                name = name[:-1]
                if not name:
                    raise ValueError(template)
            choice = self.random.choice(SLOTS[name])
            template = template[:match.start()] + choice + template[match.start() + 1 + len(name):]
            if len(template) > 3000:
                return self.fill(':')
        return template

    def script(self):
        name = self.random.choice(self.names)
        while True:
            template = self.random.choice(GROUPS[name])
            code = self.fill(template)
            if name == 'history expansion':
                code = f"PS1= PS2= PROMPT4= HISTSIZE=9 $0 -f -i +o promptsp +o promptcr <<'TYPED' 2>&1\nsetopt nozle; echo one two\nprint a b c\nls /usr/lib/x.y\n{code}TYPED\n"
            elif name not in BARE:
                code = self.random.choice(WRAPS).format(code)
            loose = 'return' in code and '()' not in code
            own = re.search(r'\$\$|\bfc -(s|e -)|\br;', code)
            loose |= bool(own and re.search(r'^\(|\$\(|\( kill|\| cat', code))
            if not loose and not SKIP.search(code):
                break
        setup = SETUP
        if name in ('test', '[[', 'lookup', 'alias', 'eval and source', 'descriptor'):
            setup += FILES
        elif name == 'autoload':
            setup += AUTOFILES
        elif name.startswith('history'):
            setup += HISTORY
        return name, setup, code


def quote(text):
    return "'" + text.replace("'", "'\\''") + "'"


def run(shell, setup, code):
    # The start of the name is what the excerpt in an error shows.
    with tempfile.TemporaryDirectory(prefix='compare-', ignore_cleanup_errors=True) as folder:
        try:
            done = subprocess.run(
                [shell, '-f', '-c', setup + code], cwd=folder, stdin=subprocess.DEVNULL,
                capture_output=True, timeout=LIMIT, start_new_session=True,
                env=compare_shells.environment(folder, os.defpath),
            )
        except subprocess.TimeoutExpired:
            return 'TIMEOUT', '', ''
        answers = []
        for raw in (done.stdout, done.stderr):
            answer = compare_shells.text(raw, shell).replace(folder, 'DIR')
            for pattern, same in EQUAL:
                answer = re.sub(pattern, same, answer, flags=re.IGNORECASE)
            answers.append(answer)
        return done.returncode, *answers


def main():
    def extra(parser):
        parser.add_argument('--only', action='append', help='make scripts of this group')
        parser.add_argument('--jobs', type=int, default=4)

    options = compare_shells.options(__doc__, extra)
    maker = Maker(options.seed, options.only)
    scripts = [maker.script() for _ in range(options.count)]
    found = compare_shells.groups()

    def both(entry):
        """Twice when they differ: processes that run side by side may race."""
        _, setup, code = entry
        for _ in range(2):
            left, right = run(options.zsh, setup, code), run(options.zeta, setup, code)
            if (*left[:2], left[2].lower()) == (*right[:2], right[2].lower()):
                break
        return left, right

    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        for (name, _, code), (left, right) in zip(scripts, pool.map(both, scripts)):
            if left[:2] != right[:2]:
                found[name].append((code, left, right))
            elif left[2].lower() != right[2].lower():
                found[name + ' (message)'].append((code, left, right))
    compare_shells.report(found, options, options.count)


if __name__ == '__main__':
    if sys.argv[1:2] == ['--whole']:
        import whole_scripts
        sys.exit(whole_scripts.main(sys.argv[2:]))
    else:
        main()
