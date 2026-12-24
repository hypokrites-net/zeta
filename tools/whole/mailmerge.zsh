# Expand a small allowlist of fields in message templates.
typeset -A fields
typeset -a templates
templates=(
    'Hello {{name}},'
    'Your order {{order}} is {{stage}}.'
    'Reference {{order}}'
    'Regards, {{team}}'
)

render() {
    local line key
    for line in "$templates[@]"; do
        for key in ${(ok)fields}; do
            line=${line//\{\{$key\}\}/$fields[$key]}
        done
        if [[ $line == *'{{'* ]]; then
            print -ru2 -- "unresolved $line"
            return 1
        fi
        print -r -- "$line"
    done
}

integer written=0
fields[team]='Books & Maps'
while IFS=: read -r id person stage; do
    fields[name]=$person
    fields[order]=$id
    fields[stage]=$stage
    if render > "$id.txt"; then
        (( ++written ))
        print "made $id"
    fi
done <<'BATCH'
A03:Lee:ready
A04:Jo Smith:on hold
A05:Ren:in transit
B01:Sam:printed
B02:Bo:shipped
BATCH
print "$written messages"
