bindkey -e
HISTSIZE=100
PS1='ready> '
# A separate key samples the editor after redisplay. Never execute the edit.
_snapshot() {
  if _registered; then
    print -r -- registered > "$HOME/state"
    _observe >> "$HOME/state"
  else
    print -r -- missing > "$HOME/state"
  fi
  BUFFER='exit 0'
  zle .accept-line
}
zle -N _snapshot
bindkey '^Xq' _snapshot
_observe() { print -r -- "$BUFFER" }
_check_hooks() {
  local hook
  local -a handlers
  for hook in zle-line-pre-redraw zle-line-finish; do
    (( $+widgets[$hook] && $+widgets[$1$hook] && $+functions[$1$hook] )) || return 1
    zstyle -a "$hook" widgets handlers || return 1
    [[ $handlers == *":$1$hook" ]] || return 1
  done
}
