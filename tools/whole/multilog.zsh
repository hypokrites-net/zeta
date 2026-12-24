# Route normal messages to two files and warnings to a third.
setopt multios
typeset -a stages
stages=(fetch build test package)
integer errors=0

step() {
    local name=$1
    print "start $name"
    case $name in
        fetch) print cached ;;
        test)
            print -u2 "warning $name"
            (( ++errors ))
            ;;
        *) print ok ;;
    esac
    print "end $name"
}

{
    for stage in $stages; do
        step $stage
    done
} > current > mirror 2> warnings

exec 3<current
exec 4<mirror
integer count=0
while read -ru3 left; do
    read -ru4 right || exit 2
    [[ $left == "$right" ]] || exit 3
    (( ++count ))
done
exec 3<&-
exec 4<&-
print "$count lines"
print "$errors warnings"
while read -r msg; do
    print -u2 -- "$msg"
done <warnings
[[ $count == 11 ]]
