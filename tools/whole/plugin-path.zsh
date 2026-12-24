# Maintain a unique, tied list of plugin search roots.
typeset -TU ROOTS roots ':'
ROOTS='core:extra:core:vendor'
typeset -a loaded
typeset -A found
mkdir -p core extra vendor custom
print 'print built-in' > core/base
print 'print dark' > extra/theme
print 'print fallback' > vendor/theme
print 'print custom' > custom/keymap

lookup() {
    local dir name=$1
    for dir in $roots; do
        if [[ -f $dir/$name ]]; then
            found[$name]="$dir/$name"
            return 0
        fi
    done
    print -u2 "missing $name"
    return 1
}

roots=(custom $roots extra)
print "$ROOTS"
for name in theme keymap base extra; do
    if lookup "$name"; then
        source "./$found[$name]"
        loaded+=("$name")
    fi
done

print "loaded ${(j:,:)loaded}"
roots[(r)extra]=()
print "restricted $ROOTS"
lookup theme
print "using $found[theme]"
for name in ${(ok)found}; do
    print "$name=$found[$name]"
done > registry
[[ -s registry ]]
