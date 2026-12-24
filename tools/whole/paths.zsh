# Resolve a manifest into source, target and suffix columns.
setopt extendedglob
typeset -A outputs
typeset -a paths
paths=(
    'manual/en/start.md'
    'manual/en/index.md'
    'manual/es/start.md'
    'manual/en/old draft.md'
    'images/cover.png'
    'manual/en/start.txt'
)

route() {
    local src=$1
    case $src:e in
        md|txt) REPLY="site/${src:h:t}/${src:t:r}.html" ;;
        png|jpg) REPLY="site/static/$src:t" ;;
        *) return 2 ;;
    esac
    if [[ -n $outputs[$REPLY] ]]; then
        print -u2 "collision $REPLY"
        return 1
    fi
    outputs[$REPLY]=$src
}

for src in $paths; do
    route "$src" || print -u2 "skipping $src"
done

for dest in ${(ok)outputs}; do
    src=$outputs[$dest]
    printf '%s\t%s\t%s\n' "$src" "$dest" "$src:e"
    print -r -- "${(q)src} ${(q)dest}" >> routes
done
print "routes $#outputs"
if (( $#outputs != $#paths )); then
    exit 1
fi
print clean
