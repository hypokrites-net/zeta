ZSH="$HOME/oh-my-zsh"
plugins=(prefix suffix)
for plugin in "${plugins[@]}"; do
  fpath=("$ZSH/plugins/$plugin" $fpath)
  source "$ZSH/plugins/$plugin/$plugin.plugin.zsh" || exit 1
done
_registered() {
  (( $+functions[insert-prefix] && $+functions[insert-suffix] && $+widgets[insert-prefix] &&
     $+widgets[insert-suffix] )) && [[ $precmd_functions == *prepare_prefix* ]]
}
