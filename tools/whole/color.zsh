# Produce a printable status board with two color policies.
typeset -A palette
palette=(pass green warn yellow fail red)
typeset -a lines
lines=(
    'pass|lint'
    'pass|unit 100%'
    'warn|docs'
    'fail|build'
)
integer colors=1

badge() {
    local state=$1 text=$2
    local tag=${(U)state}
    local color=$palette[$state]
    if (( colors )); then
        tag="%F{$color}%B$tag%b%f"
    fi
    local safe=${text//\%/%%}
    print -Pr -- "[$tag] $safe"
}

display() {
    local row
    for row in $lines; do
        badge "${row%%|*}" "${row#*|}"
    done
}

display
colors=0
display > plain
integer number=0
while read -r line; do
    (( ++number ))
    printf '%02d %s\n' "$number" "$line"
done < plain
print "$number checks"
(( number == $#lines ))
