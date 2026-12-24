# A compact contact sheet with width and alignment options.
typeset -a names
names=(north east south west center)
integer columns=2

sheet() {
    local -a titles
    local label
    for label in "$@"; do
        titles+=("${(C)label}")
    done
    print -C $columns -- $titles
}

sheet $names
columns=3
sheet $names

make_labels() {
    local -Z 3 serial=1
    local -L 8 label
    local -R 5 size
    local name
    for name in "$@"; do
        label=$name
        size=$#name
        print -r -- "$serial|$label|$size"
        (( ++serial ))
    done
}

make_labels $names 'service desk' > list
while IFS='|' read -r number title size; do
    printf '%s [%s] (%s)\n' "$number" "$title" "$size"
done < list

print 'alphabetical'
print -aC 2 -- ${(o)names}
print 'reverse index'
print -rl -- ${(O)names} > reverse
[[ -s reverse ]]
