source "$ZETA_PLUGIN_DIR/zsh-autosuggestions/zsh-autosuggestions.plugin.zsh" || exit 1
# Use the synchronous history strategy so no background worker is needed.
unset ZSH_AUTOSUGGEST_USE_ASYNC
print -s 'echo hello'
print -s 'echo help'
_registered() {
  (( $+functions[_zsh_autosuggest_start] && $+functions[_zsh_autosuggest_bound_1_self-insert] &&
     $+widgets[autosuggest-accept] )) &&
  [[ $precmd_functions == *_zsh_autosuggest_start* &&
     $widgets[self-insert] == user:_zsh_autosuggest_bound_1_self-insert ]]
}
_observe() { print -r -- "$BUFFER|$POSTDISPLAY" }
