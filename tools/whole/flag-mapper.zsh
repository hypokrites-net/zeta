# Offer both short and long names to a search front end.
zmodload zsh/zutil

search() {
    emulate -L zsh
    local -a flags
    local -A opts
    zparseopts -D -F -M -a flags -A opts -- \
        q -quiet=q t: -type:=t m: -max:=m || return 2
    local ext=${opts[-t]:-txt}
    integer max=${opts[-m]:-3}
    local file
    integer count=0
    if (( ! ${+opts[-q]} )); then
        print "scan $ext up to $max"
    fi
    for file in "$@"; do
        [[ $file:e == "$ext" ]] || continue
        print -r -- "$file"
        (( ++count >= max )) && break
    done
    if (( !count )); then
        print -u2 "no $ext"
        return 1
    fi
    return 0
}

typeset -a names
names=(
    intro.txt
    cover.png
    back.png
    guide.txt
    'file list.txt'
)
search --type png --max 1 $names
search -q -t txt -m2 $names
search --quiet $names
search -t rs $names || print 'none'
print "inputs $#names"
