# Walk project folders without losing the caller's directory stack.
setopt pushdsilent
mkdir -p packages/{parser,web,runner}/src
print yes > packages/web/disabled
print 'use lib' > packages/parser/src/main
print start > packages/runner/src/exec
base=$PWD

check_package() {
    local dir=$1
    pushd "$dir" || return 1
    {
        if [[ -e disabled ]]; then
            print "skipped $PWD:t"
            return 0
        fi
        local -a files
        files=(src/*(.N))
        print "$PWD:t $#files"
        pushd src
        print "parent $dirstack[1]:t"
        popd
        print -rl -- $files > manifest
    } always {
        popd
    }
}

for dir in packages/*(/); do
    check_package "$dir"
done
if [[ $base != "$PWD" ]]; then
    print -u2 'directory leak'
    exit 1
fi
print "remaining $#dirstack"
for file in packages/*/manifest(N); do
    print "$file"
    print -r -- "$(<$file)"
done
