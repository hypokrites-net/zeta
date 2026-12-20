insert-suffix() { LBUFFER+=' world' }
zle -N insert-suffix
bindkey '^Xs' insert-suffix
