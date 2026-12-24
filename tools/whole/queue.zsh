# Implement a bounded recent-items list with move-to-front.
typeset -a recent
integer limit=4

remember() {
    local item=$1
    integer pos=$recent[(Ie)$item]
    if (( pos )); then
        recent[pos]=()
    fi
    recent=("$item" "$recent[@]")
    if (( $#recent > limit )); then
        print -r -- "expired $recent[-1]"
        shift -p recent
    fi
}

while IFS= read -r item; do
    remember "$item"
done <<'ITEMS'
quick start
news
release
notes
news
example*
release
more
example*
ITEMS

integer i
for ((i=1; i<=$#recent; ++i)); do
    print -r -- "$i $recent[i]"
done
print -rl -- "$recent[@]" > recent
print "head $recent[1]"
print "tail $recent[-1]"
if (( $#recent > limit )); then
    exit 1
fi
