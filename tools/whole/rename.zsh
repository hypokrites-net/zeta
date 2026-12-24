# Group scan batches by date, preview the changes, then rename.
autoload -Uz zmv
setopt extendedglob
mkdir -p scans
cd scans || exit 2
for day in 03 05; do
    for page in 01 02 10; do
        print "image $page" > "scan-$day-$page.raw"
    done
done
print preserve > notes.txt

rename_batch() {
    local day=$1
    local -a inputs
    inputs=(scan-$day-*.raw(N))
    if (( !$#inputs )); then
        print -u2 "empty batch $day"
        return 1
    fi
    mkdir -p "day-$day"
    local pattern="scan-$day-(<->).raw"
    local destination="day-$day/"'page-$1.img'
    zmv -n "$pattern" "$destination" || return
    zmv "$pattern" "$destination"
}

for day in 03 04 05; do
    rename_batch "$day" || print "skipped $day"
done
integer count=0
for page in day-*/*.img(Nn); do
    if [[ -s $page ]]; then
        print "$page"
        (( ++count ))
    else
        print -u2 "empty $page"
    fi
done
print "archived $count"
[[ $count == 6 ]]
