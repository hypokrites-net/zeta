# Merge two sorted item streams using process substitutions.
old=(ash birch cedar fir)
new=(ash cedar elm oak)
integer added=0 removed=0

emit_sorted() {
    print -rl -- "${(@o)@}"
}

exec 3< <(emit_sorted $old)
exec 4< <(emit_sorted $new)
read -ru3 a
read -ru4 b
while [[ -n $a || -n $b ]]; do
    if [[ $a == "$b" ]]; then
        print "  $a"
        read -ru3 a || a=''
        read -ru4 b || b=''
    elif [[ -z $b || ( -n $a && $a < $b ) ]]; then
        print -r -- "- $a"
        (( ++removed ))
        read -ru3 a || a=''
    else
        print "+ $b"
        (( ++added ))
        read -ru4 b || b=''
    fi
done > changes
exec 3<&-
exec 4<&-

while IFS= read -r row; do
    print -r -- "$row"
done < changes
print "added $added"
print "removed $removed"
if (( added + removed )); then
    exit 1
fi
print identical
