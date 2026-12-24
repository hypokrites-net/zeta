# Expand a test matrix, subtract exclusions, and shard round-robin.
typeset -a engines modes suites matrix blocked
engines=(native portable)
modes=(debug release)
suites=(unit smoke stress)
blocked=(portable-debug-stress native-release-smoke)
matrix=(${^engines}-${^modes}-${^suites})
matrix=(${matrix:|blocked})
integer shards=3 current=0

assign() {
    local job=$1 dest
    printf -v dest 'shard-%d' "$current"
    print -r -- "$job" >> "$dest"
    (( current = (current + 1) % shards ))
}

for job in "$matrix[@]"; do
    assign "$job"
done

integer seen=0
for shard in shard-*(n); do
    typeset -a entries
    entries=()
    while IFS= read -r job; do
        entries+=("$job")
    done < "$shard"
    print "$shard $#entries"
    (( seen += $#entries ))
    print "first $entries[1]"
    print "last $entries[-1]"
done

print "$seen scheduled"
if (( seen != $#matrix )); then
    print -u2 lost
    exit 1
fi
print complete
