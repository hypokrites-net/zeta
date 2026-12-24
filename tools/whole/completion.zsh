# Completion for a release tool with a help page generated from its specs.
typeset -a specs
specs=(
    '(-h --help)'{-h,--help}'[show usage]'
    '--dry-run[preview only]'
    '-o[write to file]:destination:_files'
    '1:command:->commands'
    '*:operand:->operands'
)

_release() {
    local context state line
    typeset -A opt_args
    _arguments -C "$specs[@]" && return
    case $state in
        commands)
            _values action build publish inspect ;;
        operands)
            case $line[1] in
                publish) _values channel edge stable ;;
                *) _files ;;
            esac ;;
    esac
}

if (( $+functions[compdef] )); then
    compdef _release release
else
    print 'release [options] command'
    for spec in "$specs[@]"; do
        [[ $spec == *'['* ]] || continue
        label=${spec%%\[*}
        desc=${spec#*\[}
        printf '%-12s %s\n' "${label##*\)}" "${desc%%\]*}"
    done
    # Check the actual completer's diagnostic outside a completion widget.
    autoload -Uz _arguments
    _release
    print "preview status $?"
fi
