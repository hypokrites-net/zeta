# Compare baseline and candidate feature lists.
typeset -aU old new
old=(help list check check format build test)
new=(list help lint build test test publish)
typeset -a removed added common

classify() {
    removed=(${old:|new})
    added=(${new:|old})
    common=(${old:*new})
}

emit() {
    local heading=$1
    shift
    printf '%s (%d)\n' "$heading" "$#"
    if (( $# )); then
        print -rl -- "${(@o)@}"
    else
        print none
    fi
}

classify
emit removed $removed
emit added $added
emit unchanged $common
for feature in $added; do
    print "+ $feature" >> delta
done
for feature in $removed; do
    print -r -- "- $feature" >> delta
done

old=("$new[@]")
classify
if (( $#removed || $#added )); then
    exit 2
fi
emit outstanding $removed $added
[[ -s delta ]]
