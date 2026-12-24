# Prioritize daily reminders. Accept dates and relative day numbers.
zmodload zsh/datetime
integer today=1709164800
typeset -A buckets
typeset -a missed

schedule() {
    local date=$1 item=$2 key
    integer stamp
    if [[ $date == +<-> ]]; then
        stamp=$(( today + 86400 * ${date#+} ))
    else
        strftime -r -s stamp '%Y-%m-%d' "$date" || return 2
    fi
    if (( stamp < today )); then
        missed+=("$item")
        return 1
    fi
    strftime -s key '%F' $stamp
    buckets[$key]+="  $item"$'\n'
}

while IFS='|' read -r date item; do
    schedule "$date" "$item"
done <<'DATES'
+0|open desk
2024-03-02|plant sale
+2|water plants
2024-02-28|order soil
2024-02-29|check seeds
+1|delivery
DATES

for date in ${(ok)buckets}; do
    print "$date"
    print -rn -- "$buckets[$date]"
done

if (( $#missed )); then
    print -rlu2 -- 'overdue' $missed
fi
print "$#missed missed" > backlog
