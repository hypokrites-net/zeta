# Send batches to a line-oriented calculator.
calculator() {
    local op number
    integer sum=0
    while read -r op number; do
        case $op in
            add) (( sum += number )) ;;
            reset) sum=0 ;;
            total) print "total $sum" ;;
            quit) print bye; break ;;
            *) print unknown ;;
        esac
    done
}

exchange() {
    local answer
    print -rp -- "$*" || return 1
    if read -r -p answer; then
        print "reply $answer"
    else
        print -u2 disconnected
        return 2
    fi
}

coproc calculator
worker=$!
for batch in '2 4 6' '8 10' '9 -2'; do
    print -p reset
    for n in ${=batch}; do
        print -p "add $n"
    done
    exchange total || exit 3
done
exchange help
exchange quit
wait $worker
rc=$?
print "worker $rc"
exit $rc
