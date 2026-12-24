# Generate document anchors with collision suffixes.
setopt extendedglob
typeset -A used
typeset -a index
integer section=0

anchor() {
    local base=${(L)1}
    base=${base//[^a-z0-9]##/-}
    base=${base#-}
    base=${base%-}
    : ${base:=untitled}
    integer n=1
    REPLY=$base
    while (( ${+used[$REPLY]} )); do
        (( ++n ))
        REPLY=$base-$n
    done
    used[$REPLY]=1
}

while IFS= read -r heading; do
    [[ $heading == '## '* ]] || continue
    title=${heading#\#\# }
    anchor "$title"
    (( ++section ))
    printf '%2d %s\n' "$section" "$REPLY"
    index+=("- [$title](#$REPLY)")
done <<'DOC'
# Handbook
## Welcome!
Some prose.
## Build + Test
## Welcome
## Welcome-2
## Welcome
## ???
## Packaging (v2)
DOC

print -rl -- "$index[@]" > contents.md
