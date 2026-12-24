# Resolve build targets with cycle detection.
typeset -A needs marks
typeset -a order
needs=(
    app 'ui core'
    ui 'icons core'
    icons ''
    core 'utils'
    utils ''
    bad 'loop'
    loop 'bad'
)

visit() {
    local node=$1 child
    case $marks[$node] in
        ready) return 0 ;;
        active)
            print -u2 "cycle at $node"
            return 2 ;;
    esac
    if (( ! ${+needs[$node]} )); then
        print -u2 "missing $node"
        return 1
    fi
    marks[$node]=active
    for child in ${=needs[$node]}; do
        visit "$child" || return $?
    done
    order+=("$node")
    marks[$node]=ready
}

for target in app core bad other; do
    if visit "$target"; then
        print "ready $target"
    else
        print "cannot build $target ($?)"
    fi
done
print -l -- $order > plan
print "order ${(j:,:)order}"
