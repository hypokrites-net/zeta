# Collect the first section of release notes and group its entries.
typeset -A groups
typeset -a categories
categories=(fix add change)
release=''
integer n=0

while IFS= read -r line; do
    case $line in
        '## '*)
            [[ -n $release ]] && break
            release=${line#\#\# }
            ;;
        '- '*)
            [[ -n $release ]] || continue
            body=${line#- }
            kind=${body%%:*}
            [[ -n $categories[(r)$kind] ]] || kind=change
            groups[$kind]+="* ${body#*: }"$'\n'
            (( ++n ))
            ;;
    esac
done <<'NOTES'
# News
## 2.3
- add: filters
- fix: order
- docs: install
- fix: display
## 2.2
- add: logging
NOTES

print "$release ($n)"
for category in $categories; do
    [[ -n $groups[$category] ]] || continue
    print "${(C)category}"
    print -rn -- "$groups[$category]"
done
print "$release" > current
