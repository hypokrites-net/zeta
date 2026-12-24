# Build a frequent-command list from an isolated session history.
HISTSIZE=50
SAVEHIST=50
fc -p session.hist 50 50
print -s 'compile all'
print -s 'test fast'
print -s 'compile docs'
print -s 'inspect "test log"'
print -s 'test full'
print -s 'compile all'
fc -ln 1 > session.txt

typeset -A uses
typeset -a recent
for event in ${(Onk)history}; do
    row=$history[$event]
    cmd=${row%% *}
    (( ++uses[$cmd] ))
    if (( $#recent < 3 )); then
        recent+=("$row")
    fi
done

print 'most recent'
print -rl -- "$recent[@]"
print 'counts'
for cmd in ${(ok)uses}; do
    printf '%s %d\n' "$cmd" "$uses[$cmd]"
done

fc -ln -m 'compile*' 1 > builds
fc -P
print 'build history'
while IFS= read -r command_line; do
    print -r -- "> $command_line"
done < builds

if [[ ! -s session.txt ]]; then
    print -u2 'history was not saved'
    exit 1
fi
