# Several shift rosters keyed by team name.
typeset -A roster
typeset -a early late standby
early=('A Jay' Kim Jo)
late=(Lee Kim)
standby=(Cal)
roster=(day early night late float standby)

show_shift() {
    local label=$1 ref=$roster[$1]
    local -a members
    members=("${(@P)ref}")
    print "$label ($#members)"
    print -rl -- "${(@o)members}"
}

add_member() {
    local ref=$roster[$1]
    [[ -n $ref ]] || return 2
    local -a members
    members=("${(@P)ref}")
    members+=("$2")
    set -A "$ref" "$members[@]"
}

add_member night 'Dee S'
add_member float Jo
add_member noon X || print -u2 'unknown shift'
typeset -aU everyone
for label in ${(ok)roster}; do
    show_shift $label
    ref=$roster[$label]
    everyone+=("${(@P)ref}")
done

print "headcount $#everyone"
for person in ${(o)everyone}; do
    print -r -- "$person"
done > badges
[[ -s badges ]]
