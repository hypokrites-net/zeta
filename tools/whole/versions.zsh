# Choose the latest compatible release by numeric segments.
autoload -Uz is-at-least
typeset -a versions
versions=(1.9 1.10 2.0 2.0.1 2.1 2.12 3.0)

choose() {
    local minimum=$1 ceiling=$2 candidate
    local -a accepted
    for candidate in $versions; do
        if ! is-at-least "$minimum" "$candidate"; then
            continue
        fi
        if is-at-least "$ceiling" "$candidate"; then
            continue
        fi
        accepted+=("$candidate")
    done
    if (( !$#accepted )); then
        print -u2 "nothing in $minimum..$ceiling"
        return 1
    fi
    accepted=(${(on)accepted})
    REPLY=$accepted[-1]
    print "$minimum -> $REPLY"
}

integer missing=0
while read -r app low high; do
    if choose "$low" "$high"; then
        print "$app=$REPLY" >> resolved
    else
        (( ++missing ))
    fi
done <<'RANGES'
old 1.8 2.0
stable 2.0 3.0
preview 3.1 4.0
patch 2.0 2.1
RANGES
print "$missing unresolved"
exit $missing
