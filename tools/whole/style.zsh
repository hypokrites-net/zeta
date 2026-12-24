# Load display preferences for several tool contexts.
zmodload zsh/zutil
zstyle ':report:*' palette grey
zstyle ':report:night:*' palette blue cyan
zstyle ':report:*:errors' palette red
zstyle ':report:*' compact false
zstyle ':report:night:*' compact yes
zstyle ':report:day:summary' columns 3
zstyle ':report:*' columns 1

describe() {
    local context=":report:$1:$2"
    local -a colors
    local width mode
    zstyle -a "$context" palette colors
    zstyle -s "$context" columns width
    if zstyle -t "$context" compact; then
        mode=short
    else
        mode=long
    fi
    print "$1/$2 $mode $width ${(j:,:)colors}"
}

for period in day night; do
    for section in summary errors; do
        describe $period $section
    done
done

zstyle -d ':report:night:*' palette
describe night summary
if zstyle -m ':report:day:errors' palette 'r*'; then
    print alert
fi

zstyle -s ':report:day:summary' columns cols
if (( cols > 1 )); then
    print 'wide layout' > layout
else
    print narrow > layout
fi
