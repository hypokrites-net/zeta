# Flatten sections, retaining '=' in values and the last duplicate.
setopt extendedglob
typeset -A settings
typeset section=general
integer lineno=0

trim() {
    REPLY=${1##[[:space:]]#}
    REPLY=${REPLY%%[[:space:]]#}
}

parse() {
    local line key
    while IFS= read -r line; do
        (( ++lineno ))
        trim "$line"
        line=$REPLY
        case $line in
            ''|\#*|\;*) continue ;;
            \[*\]) section=${line[2,-2]} ;;
            *=*)
                trim "${line%%=*}"
                key=$section.$REPLY
                trim "${line#*=}"
                settings[$key]=$REPLY
                ;;
            *) print -u2 "ignored line $lineno" ;;
        esac
    done
}
cat > project.ini <<'END'
# project settings
theme = warm
[preview]
 zoom=2
 ; disabled
query = scale=fit
zoom = 3
broken
[export]
type=pdf
END
cat > local.ini <<'END'
[preview]
zoom=4
grid = off
[export]
quality=90
END
for file in project.ini local.ini; do
    section=general
    lineno=0
    parse < "$file"
    print "$file $lineno lines"
done
for key in ${(ok)settings}; do
    print -r -- "$key=$settings[$key]"
done

write_section() {
    local section=$1 key
    print "[$section]"
    for key in ${(ok)settings}; do
        [[ $key == $section.* ]] || continue
        print -r -- "${key#*.} = $settings[$key]"
    done
}
for section in general preview export; do
    write_section "$section"
done > merged.ini
