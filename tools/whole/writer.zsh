# Generate an environment fragment and a reusable build step.
typeset -a stages
stages=(prepare build check)
version='1.3 rc2'
label='local build'
cat > settings.zsh <<VARS
release=${(q)version}
title=${(q)label}
steps=(${(j: :)stages})
VARS

cat > runner.zsh <<'BODY'
source ./settings.zsh
run_step() {
    local target=$1
    case $target in
        prepare) print "start $release" ;;
        build) print "building $title" ;;
        check) print "checking $release" ;;
        *) return 2 ;;
    esac
}
for step in $steps; do
    run_step "$step" || return 1
done
BODY

cat >> runner.zsh <<TAIL
print "made by $label"
print "steps \$#steps"
TAIL
(
    unset label version stages
    source ./runner.zsh
) > transcript
while IFS= read -r row; do
    print -r -- "  $row"
done < transcript
print "version $version"
[[ -s transcript ]]
