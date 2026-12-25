# Plugins

Plugins written for zsh are loaded in zeta as in zsh: source the plugin's own file in `~/.zshrc`. Nothing has to be
changed in them. Scripts see `ZSH_NAME=zsh` and `ZSH_VERSION=5.9.3`; `ZETA_VERSION` tells zeta apart.

```sh
fpath=(~/plugins/zsh-completions/src $fpath)
autoload -Uz compinit && compinit
source ~/plugins/zsh-autosuggestions/zsh-autosuggestions.zsh
source ~/plugins/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh
```

## What was tried

Each of these was started on Windows and on Linux in a fresh interactive shell. It had to load without a message and
set up its functions, widgets and hooks. Those with "used" in the table were also used in a terminal, with keys.

| Plugin | Result |
|---|---|
| [zsh-autosuggestions](https://github.com/zsh-users/zsh-autosuggestions) | used: typing shows the suggestion from the history. On Linux also with `ZSH_AUTOSUGGEST_STRATEGY=(history completion)`. On Windows the second strategy cannot work, for the console drops the NUL characters around the plugin's answer |
| [zsh-syntax-highlighting](https://github.com/zsh-users/zsh-syntax-highlighting) | used: a builtin is coloured while it is typed |
| [zsh-completions](https://github.com/zsh-users/zsh-completions) | used: Tab completes with one of its functions |
| [zsh-history-substring-search](https://github.com/zsh-users/zsh-history-substring-search) | used: a key finds an older command |
| plugins laid out as for Oh My Zsh, `plugins/NAME/NAME.plugin.zsh` | used, with two made-up plugins. Oh My Zsh itself was not tried |
| [zaw](https://github.com/zsh-users/zaw) | used on Linux: a key lists the history, and typing narrows the list |
| [fizsh](https://github.com/zsh-users/fizsh) | loads and sets up |
| [antigen](https://github.com/zsh-users/antigen) | loads and tells its version. Fetching plugins with it was not tried |
| [Powerline](https://github.com/powerline/powerline)'s file for zsh | used on Linux: its program draws the prompt, and the sign for the vi mode follows the keymap |
| zsh-apple-touchbar | not tried, it needs macOS |

In vi mode a prompt can show the mode with `zle-keymap-select`, alone or through `add-zle-hook-widget`. That was tried with
the first, the second and the fourth plugin of the table loaded together.

Other plugins were not tried. One that needs a compiled module of its own (`.so`) cannot work.

## When a plugin does not work

- `function definition file not found`: zeta did not find or did not take its folder of zsh's functions. See
  [the guide](GUIDE.md#8-when-something-goes-wrong).
- On Windows many plugins need programs such as `git`, `sed` or `awk` on `PATH`. Git for Windows brings them.
- Try `zeta -f` and source only that plugin. If zsh 5.9.3 does something else then, please report it.

[Testing](TESTING.md#plugins) says how to run these checks yourself.
