# Watch a growing log. Queue a periodic check in interactive shells.
zmodload zsh/sched
integer last=0 errors=0
log=build.log
: > $log

scan_log() {
    local line
    integer seen=0
    while IFS= read -r line; do
        (( ++seen <= last )) && continue
        case $line in
            ERROR*)
                (( ++errors ))
                print -u2 -- "line $seen $line"
                ;;
            WARN*) print -r -- "$line" ;;
        esac
    done < $log
    last=$seen
    print "$seen $errors" > checkpoint
}

watch_build() {
    scan_log
    sched +0:05 watch_build
}

print 'INFO starting' >> $log
watch_build
print 'WARN retry' >> $log
print 'ERROR no space' >> $log
scan_log
scan_log
print 'INFO cleaned' >> $log
print 'ERROR bad output' >> $log
scan_log
print "read $last"
print "errors $errors"
sched -1
sched
