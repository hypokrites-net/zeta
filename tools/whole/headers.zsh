# Normalize folded metadata headers before indexing a document.
setopt extendedglob
typeset -A headers
typeset -a keys
current=''

while IFS= read -r line; do
    [[ -n $line ]] || break
    if [[ $line == [[:space:]]* && -n $current ]]; then
        headers[$current]+=" ${line##[[:space:]]#}"
        continue
    fi
    if [[ $line != *:* ]]; then
        print -u2 "skipped $line"
        continue
    fi
    current=${(L)${line%%:*}}
    value=${line#*:}
    value=${value##[[:space:]]#}
    if (( ${+headers[$current]} )); then
        headers[$current]+="; $value"
    else
        keys+=("$current")
        headers[$current]=$value
    fi
done <<'META'
Title: Orchard maps
Author: Tess
Tag: apples
tag: trees
Summary: Survey
  of the north field
Date: 2025-06-02

Body text
META

for key in $keys; do
    print -r -- "$key=$headers[$key]"
done
print "indexed $#keys"
