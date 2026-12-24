# Split one CSV record at a time. A doubled quote escapes a quote.
decode() {
    local row=$1 cell='' c
    integer i quoted=0
    reply=()
    for ((i=1; i<=${#row}; i++)); do
        c=$row[i]
        if [[ $c == '"' ]]; then
            if (( quoted )) && [[ $row[i+1] == '"' ]]; then
                cell+='"'
                (( ++i ))
            else
                (( quoted = !quoted ))
            fi
        elif [[ $c == , ]] && (( !quoted )); then
            reply+=("$cell")
            cell=''
        else
            cell+=$c
        fi
    done
    (( quoted )) && return 1
    reply+=("$cell")
}

cat > order.csv <<'ROWS'
sku,description,count
A1,"green, dark",4
B2,"12"" shelf",2
C3,,3
D2,"two
lines",1
A1,"green, dark",1
Z9,damaged,?
D4,"missing
ROWS

typeset -a reply
typeset -A units
integer total=0
record=''
while IFS= read -r line; do
    record+=$line
    if ! decode "$record"; then
        record+=$'\n'
        continue
    fi
    record=''
    [[ $reply[1] == sku ]] && continue
    if (( $#reply != 3 )) || [[ -z $reply[1] || $reply[3] != <-> ]]; then
        print -u2 "bad row $line"
        continue
    fi
    sku=$reply[1]
    printf '%s\t%s\t%d\n' "$sku" "$reply[2]" "$reply[3]"
    (( units[$sku] += reply[3] ))
    (( total += reply[3] ))
done < order.csv
[[ -n $record ]] && print -ru2 -- "incomplete row ${record%$'\n'}"
for sku in ${(ok)units}; do
    print "$sku $units[$sku]"
done > totals
print "units $total"
