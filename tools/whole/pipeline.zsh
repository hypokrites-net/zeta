# Keep all stage statuses in a streaming quality check.
setopt pipefail
produce() {
    print -l -- alpha beta ignored gamma
    return $1
}

filter() {
    local line
    while read -r line; do
        [[ $line == ignored ]] && continue
        print -r -- "${(U)line}"
    done
    return $1
}

store_result() {
    local line
    integer size=0
    while read -r line; do
        (( ++size ))
        print -r -- "$line" >> "$1"
    done
    (( size >= 3 ))
}

audit() {
    local -a result
    produce $1 | filter $2 | store_result "$3"
    result=($? $pipestatus)
    print "$3 ${(j:,:)result}"
    if (( result[1] )); then
        print -u2 "retry $3"
        return 1
    fi
}

audit 0 0 good
audit 4 0 upstream
audit 0 3 middle
audit 4 3 both
print "last $?"
