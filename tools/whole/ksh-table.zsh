# Render a zero-based table of rack slots.
emulate ksh
typeset -i count=0
set -A rack -- idle idle idle idle
set -A labels -- north south east west

reserve() {
    typeset -i slot=$1
    typeset name=$2
    if (( slot < 0 || slot >= ${#rack[@]} )); then
        print -u2 'bad slot'
        return 2
    fi
    if [[ ${rack[slot]} != idle ]]; then
        print -u2 "busy ${labels[slot]}"
        return 1
    fi
    rack[slot]=$name
    (( count += 1 ))
}

reserve 0 blue
reserve 2 orange
reserve 0 pink
reserve 9 red

typeset -i i=0
while (( i < ${#rack[@]} )); do
    printf '%d %-8s %s\n' "$i" "${labels[i]}" "${rack[i]}"
    (( i += 1 ))
done > slots
print "reserved $count"
while read -r entry; do
    print -r -- "$entry"
done < slots
if (( count == 2 )); then
    print ready
else
    exit 1
fi
