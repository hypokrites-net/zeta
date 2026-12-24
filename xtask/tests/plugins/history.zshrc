source "$ZETA_PLUGIN_DIR/zsh-history-substring-search/zsh-history-substring-search.plugin.zsh" || exit 1
print -s 'echo needle first'
print -s 'echo needle second'
print -s 'echo unrelated'
bindkey '^P' history-substring-search-up
_registered() {
  (( $+functions[history-substring-search-up] && $+functions[history-substring-search-down] &&
     $+widgets[history-substring-search-up] && $+widgets[history-substring-search-down] )) &&
  _check_hooks _history-substring-search-
}
