# Count words and report ties in alphabetical order.
setopt extendedglob
typeset -A freq
typeset -a words keys
integer total=0 top=0

while IFS= read -r sentence; do
    sentence=${(L)sentence}
    sentence=${sentence//[^[:alpha:]]##/ }
    words=(${=sentence})
    for word in $words; do
        (( ++freq[$word] ))
        (( ++total ))
        if (( freq[$word] > top )); then
            top=$freq[$word]
        fi
    done
done <<'LINES'
Wind and rain.
Sun, wind, and snow.
RAIN! Rain!
Wind and fog.
Sun and cloud.
LINES

keys=(${(ok)freq})
print "tokens $total"
print "unique $#keys"
integer level
for ((level=top; level>0; --level)); do
    for word in $keys; do
        if (( freq[$word] == level )); then
            printf '%4d %s\n' "$level" "$word"
            if (( level == top )); then
                print -r -- "$word" >> leaders
            fi
        fi
    done
done
print "peak $top"
[[ -s leaders ]]
