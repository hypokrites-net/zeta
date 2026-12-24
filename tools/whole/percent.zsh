# Parse percent escapes in a small query log.
setopt extendedglob
typeset -A params
typeset -a order

decode() {
    local tail=${1//+/ } hex char
    REPLY=''
    while [[ $tail == *%[[:xdigit:]][[:xdigit:]]* ]]; do
        REPLY+=${tail%%\%*}
        tail=${tail#*\%}
        hex=$tail[1,2]
        printf -v char '%b' "\\x$hex"
        REPLY+=$char
        tail=$tail[3,-1]
    done
    REPLY+=$tail
}

query='q=green+tea&sort=price%3Adesc&tag=a%2Fb&tag=c&empty=&note=50%25'
for pair in ${(s:&:)query}; do
    key=${pair%%=*}
    raw=${pair#*=}
    decode "$raw"
    if (( ${+params[$key]} )); then
        params[$key]+=",$REPLY"
    else
        order+=("$key")
        params[$key]=$REPLY
    fi
done

for key in $order; do
    printf '%s=<%s>\n' "$key" "$params[$key]"
done
print "fields $#order"
if [[ -z $params[q] ]]; then
    print -u2 'query required'
    exit 1
fi
