# Bounded spooler. Poll completion markers before collecting child status.
typeset -A pid
typeset -a todo
todo=(oak pine bad ash)
integer width=2 failed=0 tick=0
trap 'print "failed=$failed" > summary' EXIT
trap 'todo=()' INT TERM

worker() {
    local task=$1
    print -r -- "building $task" > $task.log
    if [[ $task == bad ]]; then
        print skipped >> $task.log
        print done > $task.done
        return 7
    fi
    print built >> $task.log
    print done > $task.done
}

while (( $#todo || $#pid )); do
    while (( $#todo && $#pid < width )); do
        task=$todo[1]
        shift todo
        worker "$task" &
        child=$!
        pid[$task]=$child
    done
    for task in ${(k)pid}; do
        [[ -e $task.done ]] || continue
        wait "$pid[$task]"
        rc=$?
        (( rc )) && (( ++failed ))
        print "$rc" > $task.rc
        unset "pid[$task]"
    done
    (( ++tick > 100 )) && exit 124
    sleep 0.02
done
for result in *.rc; do
    print "$result $(<$result)"
done
exit $failed
