source "$ZETA_PLUGIN_DIR/zsh-completions/zsh-completions.plugin.zsh" || exit 1
[[ ${fpath[-1]:t} == src && -f ${fpath[-1]}/_hello ]] || exit 1
autoload -Uz compinit
compinit -C -D || exit 1
_registered() {
  (( $+functions[_hello] && $+functions[compdef] && $+widgets[complete-word] )) &&
  [[ $_comps[hello] == _hello ]]
}
