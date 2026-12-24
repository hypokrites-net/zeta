# Collect repeatable include patterns and optional destination.
zmodload zsh/zutil

pack() {
    emulate -L zsh
    local -a includes dest verbose dry
    zparseopts -D -E -F -- \
        i+:=includes o:=dest v+=verbose n=dry || return 2
    local target=${dest[2]:-bundle}
    integer i
    if (( !$# )); then
        print -u2 'missing source'
        return 1
    fi
    if (( $#verbose )); then
        print "output $target"
        print "verbosity $#verbose"
    fi
    local -a list
    for ((i=2; i<=$#includes; i+=2)); do
        list+=("$includes[i]")
    done
    if (( $#dry )); then
        print -rl -- "$list[@]" "$@"
        return 0
    fi
    {
        print "patterns $#list"
        print -rl -- "$list[@]"
        print "inputs $#"
        print -rl -- "$@"
    } > "$target"
}

pack -vv -i '*.rs' src -i '*.toml' -o crates
pack -n -v -i '*.txt' 'release notes'
pack -o empty || print 'empty skipped'
pack docs assets
for archive in crates bundle; do
    [[ -s $archive ]] && print "made $archive"
done
