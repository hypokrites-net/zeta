# POSIX-style usage summary for a spool directory.
emulate sh
set -f
limit=10
while getopts 'l:v' opt -l 7 -v; do
    case $opt in
        l) limit=$OPTARG ;;
        v) verbose=yes ;;
        *) exit 2 ;;
    esac
done

report() {
    total=0
    count=0
    while IFS=: read -r label units; do
        case "$units" in
            ''|*[!0-9]*)
                echo "bad entry $label" >&2
                continue ;;
        esac
        total=$((total + units))
        count=$((count + 1))
        if [ "$units" -ge "$limit" ]; then
            echo "large $label"
        elif [ "$verbose" = yes ]; then
            echo "small $label"
        fi
    done
    echo "$count files"
    echo "$total units"
}

report <<'DATA'
alpha:8
beta:4
old notes:7
temp:unknown
plain:1
DATA
[ "$total" -gt 0 ]
