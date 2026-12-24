# Serialize argument groups so another shell function can read them.
typeset -a original decoded
original=(
    'two words'
    'a"b'
    "it's"
    'cost $5'
    '*'
    ''
    'back\slash'
    'one;two'
    'a=b'
)

write_args() {
    local arg
    for arg in "$@"; do
        print -r -- "${(qq)arg}"
    done
}

write_args "$original[@]" > arguments
while IFS= read -r encoded; do
    decoded+=("${(Q)encoded}")
done < arguments
integer i bad=0
for ((i=1; i<=$#original; ++i)); do
    if [[ $decoded[i] != "$original[i]" ]]; then
        print -u2 "changed $i"
        (( ++bad ))
    fi
    printf '%02d %q\n' "$i" "$decoded[i]"
done

print "round trip $#decoded"
if (( $#decoded != $#original )); then
    exit 2
fi
print "$bad differences"
exit $bad
