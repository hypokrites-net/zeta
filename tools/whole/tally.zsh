# Read fixed-width meter records and report per-zone deltas.
typeset -A first last
typeset -a zones
integer dropped=0
while IFS= read -r record; do
    zone=$record[1,3]
    value=$record[4,8]
    if [[ $value != <-> || $#record != 8 ]]; then
        print -u2 "bad meter $record"
        (( ++dropped ))
        continue
    fi
    if (( ! ${+first[$zone]} )); then
        first[$zone]=$value
        zones+=("$zone")
    fi
    last[$zone]=$value
done <<'METERS'
ABC00008
XYZ00231
ABC00013
DEF00001
XYZ00233
XYZ00260
ABC00029
broken
METERS

integer delta total=0
for zone in $zones; do
    delta=$(( 10#$last[$zone] - 10#$first[$zone] ))
    printf '%-3s %5d\n' "$zone" "$delta"
    (( total += delta ))
    if (( ! delta )); then
        print "$zone" >> idle
    fi
done

print "total $total"
print "rejected $dropped"
[[ $total -ge 0 ]]
