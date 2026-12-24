# Extract compiler diagnostics, grouping by source.
unsetopt rematchpcre
typeset -A errors
typeset -a sources
pattern='^(.+):([0-9]+):([0-9]+): (warning|error): (.+)$'
integer warnings=0

while IFS= read -r row; do
    if [[ $row =~ $pattern ]]; then
        file=$match[1]
        message=$match[5]
        if [[ $match[4] == warning ]]; then
            (( ++warnings ))
        else
            (( ++errors[$file] ))
        fi
        printf '%s [%s,%s] %s\n' "$file" "$match[2]" "$match[3]" "$message"
        sources+=("$file")
    else
        print -ru2 -- "unparsed $row"
    fi
done <<'LOG'
test.cc:2:8: warning: unused
lib/a.cc:12:20: error: bad name
some file.cc:3:2: error: missing brace
test.cc:3:11: warning: dead code
lib/a.cc:13:1: error: expected ;
build stopped
LOG

print "warnings $warnings"
for file in ${(ou)sources}; do
    print "$file ${errors[$file]:-0}"
done
if (( $#errors )); then
    print -l -- ${(ok)errors} > retry
    exit 1
else
    print clean
fi
