# Resume a staged import after a recoverable error.
typeset -a steps
steps=(load parse verify publish)
integer fail_once=1

perform() {
    print "begin $1"
    if [[ $1 == verify ]] && (( fail_once )); then
        fail_once=0
        return 9
    fi
    print "$1" >> completed
}

resume() {
    emulate -L zsh
    setopt errreturn
    integer start=1 i
    if [[ -s cursor ]]; then
        read -r start < cursor
    fi
    for ((i=start; i<=$#steps; i++)); do
        {
            perform "$steps[i]" || return $?
            print "$((i+1))" > cursor
        } always {
            print "end $steps[i] $?"
        }
    done
    return 0
}

resume || print -u2 "paused $?"
resume || exit 2
resume
print "next $(<cursor)"
print 'finished stages'
while read -r name; do
    print "$name"
done < completed
[[ -s completed ]]
