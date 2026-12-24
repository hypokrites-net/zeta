# Keep the last three snapshots, newest first.
setopt errreturn
mkdir -p notes archive
integer keep=3

save_notes() {
    local tag=$1 file
    local -a files
    files=(notes/*(.N))
    if (( ! $#files )); then
        print -u2 'nothing to save'
        return 1
    fi
    mkdir archive/pending
    for file in $files; do
        cp "$file" archive/pending/
    done
    print "$tag" > archive/pending/stamp
    integer i
    for ((i=keep; i>=1; --i)); do
        [[ -d archive/$i ]] || continue
        if (( i == keep )); then
            mv archive/$i "archive/expired-$tag"
        else
            mv archive/$i archive/$((i+1))
        fi
    done
    mv archive/pending archive/1
    history_tags+=("$tag")
}

typeset -a history_tags
for day in mon tue wed thu fri; do
    print "$day" >> notes/week
    print "$day" > "notes/current day"
    save_notes $day
done
for slot in archive/<->(/n); do
    print "$slot $(<$slot/stamp)"
done
print "saved ${(j:,:)history_tags}"

restore_notes() {
    local stamp=$1 slot file
    local -a files
    for slot in archive/<->(/n); do
        [[ $(<$slot/stamp) == "$stamp" ]] || continue
        files=($slot/*(.))
        mkdir -p restored
        for file in $files; do
            [[ $file:t == stamp ]] && continue
            cp "$file" restored/
        done
        print "restored $stamp from $slot"
        return 0
    done
    print -u2 "expired $stamp"
    return 1
}

restore_notes mon || print 'choose a newer snapshot'
restore_notes wed
print -r -- "$(<restored/week)"
[[ $(<"restored/current day") == wed ]]
