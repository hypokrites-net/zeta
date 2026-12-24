# Interleave two input files and write a separate audit channel.
print -l a b c d > codes
print -l 10 20 30 > prices
exec {left}<codes
exec {right}<prices
exec {audit}>audit

integer processed=0 missing=0
while read -r -u $left code; do
    if read -r -u $right price; then
        printf '%s,%03d\n' "$code" "$price"
    else
        print -u $audit -- "missing $code"
        (( ++missing ))
        continue
    fi
    (( ++processed ))
done > export.csv

exec {left}<&-
exec {right}<&-
print -u $audit "wrote $processed"
exec {audit}>&-

show() {
    local row
    while IFS= read -r row; do
        print -r -- "$1 $row"
    done < "$1"
}

show audit
show export.csv
print "missing $missing"
if (( missing )); then
    print -u2 'partial export'
    exit 1
fi
print finished
exit 0
