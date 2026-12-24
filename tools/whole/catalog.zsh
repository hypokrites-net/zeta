# Extract headings and line numbers from multiple input files.
print -rl -- '# Intro' 'text' '## Setup' > intro.md
print -rl -- '# Guide' '## Part 1' '### Note' '## Part 2' > guide.md
print no-headings > blank.md
setopt extendedglob
typeset -A totals

extract() {
    local file=$1 line title hashes
    integer no=0 depth
    totals[$file]=0
    while IFS= read -r line; do
        (( ++no ))
        if [[ $line == (#b)(\###)' '(*) ]]; then
            hashes=$match[1]
            title=$match[2]
            depth=$#hashes
            (( ++totals[$file] ))
            printf '%s:%d:%d:%s\n' "$file" "$no" "$depth" "$title"
        fi
    done < "$file"
}

for file in *.md(.); do
    extract "$file" >> headings
done

integer total=0
for file in ${(ok)totals}; do
    if (( totals[$file] )); then
        print "$file $totals[$file]"
    else
        print -u2 "no headings in $file"
    fi
    (( total += totals[$file] ))
done

print "headings $total"
while read -r row; do
    print -r -- "$row"
done < headings
