# Tiny test driver with a captured output and status per assertion.
integer planned=0 failures=0
typeset -a notes

check() {
    local label=$1 expect=$2 want=$3
    shift 3
    local got
    integer rc
    got=$("$@")
    rc=$?
    (( ++planned ))
    if [[ $expect == "$got" && $want == $rc ]]; then
        print "ok $planned - $label"
    else
        print "not ok $planned - $label"
        notes+=("$label returned $rc, output <$got>")
        (( ++failures ))
    fi
}

slug() {
    emulate -L zsh
    setopt extendedglob
    [[ -n $1 ]] || return 2
    local text=${(L)1}
    print -r -- "${text//[[:space:]]##/-}"
}

check 'empty' '' 2 slug ''
check 'words' red-fox 0 slug 'Red Fox'
check 'tabs' a-b 0 slug $'a\t b'
check 'accent' café 0 slug café
check 'trim' a 0 slug ' a '
print "1..$planned"
if (( failures )); then
    print -rlu2 -- "$notes[@]"
    print -rl -- "$notes[@]" > failures.txt
    exit 1
fi
print passed
