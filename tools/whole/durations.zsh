# Convert timed race laps into a compact leaderboard.
zmodload zsh/mathfunc
typeset -A best
typeset -a ranks
float -F 2 elapsed
integer errors=0

lap() {
    local name=$1 stamp=$2
    local -a parts
    parts=(${(s.:.)stamp})
    if (( $#parts != 2 )); then
        print -u2 "invalid $stamp"
        (( ++errors ))
        return
    fi
    (( elapsed = 60 * parts[1] + parts[2] ))
    if [[ -z $best[$name] ]] || (( elapsed < best[$name] )); then
        best[$name]=$elapsed
    fi
}

while read -r runner timecode; do
    lap $runner $timecode
done <<'LAPS'
jay 2:13.50
kim 1:59.12
lee 2:01.25
jay 1:58.86
kim -
lee 2:03.50
LAPS

for runner in ${(k)best}; do
    printf -v row '%06.2f %s' "$best[$runner]" "$runner"
    ranks+=("$row")
done
integer place=0
for row in ${(o)ranks}; do
    printf '%d. %s\n' "$(( ++place ))" "$row"
done
print "rejected $errors"
