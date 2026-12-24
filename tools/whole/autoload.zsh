# Load converters lazily, preserving aliases defined by the caller.
mkdir converters
cat > converters/upper <<'BODY'
emulate -L zsh
print -r -- "${(U)1}"
BODY
cat > converters/reverse <<'BODY'
emulate -L zsh
local -a tokens
tokens=(${(s: :)1})
tokens=(${(Oa)tokens})
print -r -- "${(j: :)tokens}"
BODY

fpath=(converters $fpath)
autoload -Uz upper reverse
typeset -A modes
modes=(heading upper caption reverse)

format_line() {
    local key=$1
    shift
    local transform=$modes[$key]
    if [[ -n $transform ]]; then
        "$transform" "$*"
    else
        print -r -- "$*"
    fi
}

while read -r kind text; do
    format_line "$kind" "$text"
done <<'TEXT'
heading field guide
caption under the hill
body normal text
heading index
caption leaf and twig
TEXT

whence -w upper reverse
unfunction upper reverse
print "loaded $+functions[upper]"
