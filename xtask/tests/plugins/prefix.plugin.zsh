autoload -Uz add-zsh-hook
prepare_prefix() { prefix='echo ' }
add-zsh-hook precmd prepare_prefix
insert-prefix() { BUFFER="$prefix$BUFFER"; CURSOR=$#BUFFER }
zle -N insert-prefix
bindkey '^Xp' insert-prefix
