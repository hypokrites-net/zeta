_registered() {
  (( $+functions[_zsh_highlight_highlighter_main_paint] && $+functions[_zsh_highlight_preexec_hook] )) &&
  [[ $preexec_functions == *_zsh_highlight_preexec_hook* ]] &&
  _check_hooks _zsh_highlight__
}
_observe() {
  [[ $region_highlight == *"0 5 fg=green"* ]] && print -r -- "$BUFFER|green"
}
source "$ZETA_PLUGIN_DIR/zsh-syntax-highlighting/zsh-syntax-highlighting.plugin.zsh" || exit 1
