# Reconcile stock movements and flag back orders.
typeset -A stock rate
typeset -a warnings
integer revenue=0
rate=(ink 5 paper 3 clip 1)
stock=(ink 4 paper 12 clip 50)

move_stock() {
    local sku=$1
    integer n=$2
    if (( ! ${+rate[$sku]} )); then
        warnings+=("unknown $sku")
        return 2
    fi
    if (( stock[$sku] < n )); then
        warnings+=("short $sku by $(( n-stock[$sku] ))")
        return 1
    fi
    (( stock[$sku] -= n ))
    (( revenue += n*rate[$sku] ))
    print "$sku $n" >> journal
}

while read -r item units; do
    move_stock "$item" "$units"
done <<'SALES'
paper 10
ink 5
clip 4
paper -3
ink 4
pen 1
paper 5
SALES

for item in ${(ok)stock}; do
    printf '%-8s %3d\n' "$item" "$stock[$item]"
done
print "revenue $revenue"
(( $#warnings )) && print -rlu2 -- $warnings
exit $#warnings
