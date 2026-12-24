# Trace the route by which a validation error arrived.
typeset -a reports
integer errors=0

complain() {
    local where=${(j:/:)${(Oa)funcstack}}
    local from=$functrace[1]
    reports+=("$where at $from $*")
    (( ++errors ))
    return 1
}

check_name() {
    [[ -n $1 ]] || complain empty
    [[ $1 != *' '* ]] || complain 'contains spaces'
}

check_port() {
    [[ $1 == <1-65535> ]] || complain "invalid number $1"
}

validate() {
    local entry=$1
    check_name "${entry%:*}"
    check_port "${entry##*:}"
}

read_config() {
    local row
    while IFS= read -r row; do
        validate "$row"
    done
}

read_config <<'CONFIG'
local:8780
:8781
bad name:0
remote:overflow
CONFIG
print -rlu2 -- "$reports[@]"
print "issues $errors"
exit $errors
