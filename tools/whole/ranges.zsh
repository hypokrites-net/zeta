# Expand page selections and remove duplicates, preserving first occurrence.
setopt extendedglob
typeset -aU pages
integer last=20

add_range() {
    local spec=$1
    integer lo hi
    case $spec in
        <->) lo=$spec; hi=$lo ;;
        <->-<->) lo=${spec%-*}; hi=${spec#*-} ;;
        <->-) lo=${spec%-}; hi=$last ;;
        -<->) lo=1; hi=${spec#-} ;;
        *) print -u2 "invalid $spec"; return 2 ;;
    esac
    if (( lo < 1 || hi > last || lo > hi )); then
        print -u2 "out of bounds $spec"
        return 1
    fi
    integer n
    for ((n=lo; n<=hi; ++n)); do
        pages+=($n)
    done
}

selection='3-7,12,5,18-,-3,24,odd,10-9'
integer rejected=0
for item in ${(s:,:)selection}; do
    add_range "$item" || (( ++rejected ))
done
print "accepted $#pages"
print "ignored $rejected"
print "print order ${(j:,:)pages}"
pages=(${(on)pages})
print "index ${(j:,:)pages}"
for number in $pages; do
    printf 'page-%03d\n' "$number"
done > jobs
if (( !$#pages )); then
    exit 1
fi
