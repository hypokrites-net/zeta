# Find duplicated sizes before a more expensive file comparison.
zmodload zsh/stat
mkdir parts
print -n 'abc' > parts/a
print -n 'abc' > parts/b
print -n 'def' > parts/c
print -n 'unique' > parts/d
: > parts/empty
typeset -A meta sizes
integer bytes=0

for file in parts/*(.); do
    zstat -H meta "$file" || continue
    if (( meta[size] == 0 )); then
        print -u2 "empty $file"
        continue
    fi
    sizes[$meta[size]]+="$file "
    (( bytes += meta[size] ))
done

for size in ${(onk)sizes}; do
    candidates=(${=sizes[$size]})
    (( $#candidates > 1 )) || continue
    print "size $size"
    while (( $#candidates )); do
        base=$candidates[1]
        shift candidates
        for file in $candidates; do
            if cmp -s "$base" "$file"; then
                print "$base = $file"
                print "$file" >> duplicates
            fi
        done
    done
done
print "total $bytes"
if [[ -s duplicates ]]; then
    print 'review duplicates'
fi
