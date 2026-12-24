# A command file stores quoted tool arguments without evaluation.
setopt extendedglob
typeset -A permitted
permitted=(render yes pack yes)
integer accepted=0
typeset -a words

parse_line() {
    local line=$1
    words=("${(@z)line}")
    words=("${(@Q)words}")
    (( $#words )) || return 1
    [[ $words[1] == \#* ]] && return 1
    if [[ -z $permitted[$words[1]] ]]; then
        print -ru2 -- "ignored $words[1]"
        return 2
    fi
    return 0
}

while IFS= read -r text; do
    parse_line "$text" || continue
    (( ++accepted ))
    cmd=$words[1]
    shift words
    print "$cmd $#words"
    for arg in "$words[@]"; do
        print -r -- "<$arg>"
    done
    print -r -- "$cmd ${(j: :)${(q)words}}" >> queue
done <<'PLAN'
# nightly
render --name 'my book' "a b"
render --title "" chapter\ one
remove 'old copy'
pack "archive.tar" '*.txt'
pack --tag '$BUILD'
PLAN

print "$accepted accepted"
[[ -s queue ]]
