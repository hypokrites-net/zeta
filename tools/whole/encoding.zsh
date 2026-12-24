# Show a table with a character budget and byte totals.
setopt multibyte
typeset -a labels
labels=(
    'naïve'
    'café au lait'
    '東京駅'
    'élève'
    'coöperate'
    'one two'
    'plain'
)
integer limit=6

row() {
    local original=$1 display=$1
    integer chars=$#original
    if (( chars > limit )); then
        display="$original[1,limit-1]…"
    fi
    printf '%-10s %2d %s\n' "$display" "$chars" "${(U)original}"
    print -r -- "$display" >> labels
}

for label in $labels; do
    row "$label"
done

count_bytes() {
    emulate -L zsh
    unsetopt multibyte
    local line
    integer total=0
    while IFS= read -r line; do
        (( total += $#line ))
    done < labels
    print "$total bytes"
}
count_bytes
print "$#labels labels"
