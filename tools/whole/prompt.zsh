# Preview a two-part build prompt, including the no-repository case.
autoload -Uz vcs_info
zstyle ':vcs_info:*' enable git
zstyle ':vcs_info:git:*' formats '(%b)'
zstyle ':vcs_info:git:*' actionformats '(%b|%a)'
zstyle ':vcs_info:*' nvcsformats '(plain)'
typeset -a badges

refresh() {
    local rc=$1
    badges=()
    vcs_info
    if [[ -n $vcs_info_msg_0_ ]]; then
        badges+=("$vcs_info_msg_0_")
    fi
    if (( rc )); then
        badges+=("exit=$rc")
    fi
    if [[ -n $BUILD_LABEL ]]; then
        badges+=("${BUILD_LABEL//\%/%%}")
    fi
    PROMPT="${(j: :)badges} > "
    print -Pr -- "$PROMPT"
}

# An unborn branch is enough for a preview. No git writes.
mkdir -p sample/.git/refs/heads sample/.git/objects
print 'ref: refs/heads/feature/menu' > sample/.git/HEAD
(
    cd sample || exit 1
    refresh 0
    BUILD_LABEL='test 80%'
    refresh 17
)
mkdir empty
(
    cd empty || exit 1
    unset BUILD_LABEL
    refresh 0
    refresh 2
)
