# Summarize request times using nearest-rank percentiles.
typeset -a samples
integer count=0 total=0

while read -r ms; do
    if [[ $ms == <-> ]]; then
        samples+=("$ms")
        (( total += ms ))
    else
        print -u2 "ignored $ms"
    fi
done <<'TIMES'
8
11
17
5
3
timeout
99
4
7
12
23
TIMES

samples=(${(on)samples})
count=$#samples
(( count )) || exit 2
float -F 2 mean
(( mean = total / (count * 1.0) ))
print "mean $mean"
print "min $samples[1]"
print "max $samples[-1]"

for p in 50 75 90 95 99; do
    rank=$(( (count * p + 99) / 100 ))
    print "p$p $samples[rank]"
done
if (( samples[-1] > 80 )); then
    print -u2 'slow requests'
fi
