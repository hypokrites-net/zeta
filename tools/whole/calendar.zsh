# Render one UTC work week with event labels.
zmodload zsh/datetime
typeset -A events
integer monday=1708905600
integer seconds=86400

add() {
    local key=$1
    shift
    if [[ -n $events[$key] ]]; then
        events[$key]+=", $*"
    else
        events[$key]="$*"
    fi
}

add 02-26 triage
add 02-29 leap lunch
add 02-29 show
add 03-01 release

week() {
    integer i stamp
    local key day when
    for i in {0..6}; do
        (( stamp = monday + seconds*i ))
        strftime -s key '%m-%d' $stamp
        strftime -s day '%a' $stamp
        strftime -s when '%Y-%m-%d' $stamp
        if (( i >= 5 )); then
            print "$day off"
        else
            printf '%s %s %s\n' "$day" "$when" "${events[$key]:-free}"
        fi
    done
}

strftime 'Week %V' $monday
week > agenda
while read -r item; do
    print -r -- "$item"
done < agenda
