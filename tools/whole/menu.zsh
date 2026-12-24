# Drive the operator menu from a recorded set of choices.
typeset -a services running
services=(index renderer mail)
PS3='service> '

toggle() {
    local name=$1
    if (( $running[(I)$name] )); then
        running=(${running:#$name})
        print "$name stopped"
    else
        running+=("$name")
        print "$name started"
    fi
}

menu() {
    local choice
    select choice in $services list quit; do
        case $choice in
            '') print -u2 "bad choice $REPLY" ;;
            quit) break ;;
            list)
                if (( $#running )); then
                    print -l -- ${(o)running}
                else
                    print idle
                fi
                ;;
            *) toggle "$choice" ;;
        esac
    done
}

menu <<'KEYS'
4
1
9
3
4
1
5
KEYS
print -l -- $running > active
