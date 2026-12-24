# Split work into chunks, flushing on cost or item limit.
typeset -a pending
integer budget=8 cost=0 seq=0

flush() {
    (( $#pending )) || return 0
    (( ++seq ))
    local name
    printf -v name 'job-%03d' $seq
    print -rl -- "$pending[@]" > "$name"
    print "$name cost=$cost items=$#pending"
    pending=()
    cost=0
}

enqueue() {
    local item=$1
    integer weight=$2
    if (( cost+weight > budget || $#pending >= 3 )); then
        flush
    fi
    if (( weight > budget )); then
        print -u2 "heavy $item"
    fi
    pending+=("$item")
    (( cost += weight ))
}

while read -r weight label; do
    enqueue "$label" "$weight"
done <<'WORK'
2 compile util
2 compile core
3 link
1 docs
7 test
10 benchmark suite
2 publish
WORK
flush
print "$seq batches"
