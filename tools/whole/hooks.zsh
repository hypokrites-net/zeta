# Run a chain of hooks around an export, collecting vetoes.
typeset -a hooks
hooks=(check_label check_count stamp)
integer rejected=0

check_label() {
    [[ -n $1 && $1 != *' '* ]]
}

check_count() {
    (( $2 > 0 ))
}

stamp() {
    print -r -- "$1 $2" >> approved
}

publish() {
    local hook
    for hook in $hooks; do
        if ! "$hook" "$@"; then
            print -ru2 -- "veto $hook <$1>"
            (( ++rejected ))
            return 1
        fi
    done
    print "accepted $1"
}

publish alpha 2
publish 'bad name' 1
publish beta 0
publish stable 7
functions -c check_label old_check
check_label() {
    [[ -n $1 ]]
}
publish 'new name' 4
old_check 'new name' || print 'policy changed'
print "$rejected rejected"
[[ -s approved ]]
