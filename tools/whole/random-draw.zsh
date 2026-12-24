# Seeded raffle for reproducible seating assignments.
integer seed=417
typeset -a people picked
people=(Ash Jo Ren Cal Kit Kay Lin)
integer seats=3

draw() {
    emulate -L zsh
    integer index
    RANDOM=$seed
    picked=()
    local -a remaining
    remaining=("$@")
    while (( $#picked < seats && $#remaining )); do
        (( index = RANDOM % $#remaining + 1 ))
        picked+=("$remaining[index]")
        remaining[index]=()
    done
    print -rl -- "$picked[@]"
    print "waiting ${(j:,:)remaining}"
}

draw $people > first
draw $people > second
read -r lead < first
read -r repeated < second
if [[ $lead != "$repeated" ]]; then
    print -u2 'seed mismatch'
    exit 2
fi

integer table=1
for guest in $picked; do
    printf '%d %s\n' "$table" "$guest"
    (( ++table ))
done
print "lead $lead"
print "$#picked seated"
print "$(( $#people - $#picked )) waiting"
(( $#picked == seats ))
