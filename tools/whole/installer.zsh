# Install a local command bundle, keeping existing configuration.
setopt errreturn
mkdir -p dist
print 'print ready' > dist/check
print 'print unpack' > dist/unpack
print 'color=auto' > dist/defaults

install_bundle() {
    emulate -L zsh
    setopt errreturn
    local prefix=$1 name
    local -a installed commands
    commands=(check unpack)
    [[ -n $prefix ]] || return 2
    mkdir -p "$prefix/bin" "$prefix/etc"
    for name in $commands; do
        if [[ ! -s dist/$name ]]; then
            print -u2 "missing $name"
            return 3
        fi
    done
    for name in $commands; do
        if [[ -e $prefix/bin/$name ]]; then
            cp "$prefix/bin/$name" "$prefix/bin/$name.previous"
        fi
        cp "dist/$name" "$prefix/bin/$name.new"
        chmod +x "$prefix/bin/$name.new"
        mv "$prefix/bin/$name.new" "$prefix/bin/$name"
        installed+=("bin/$name")
    done
    if [[ ! -e $prefix/etc/preferences ]]; then
        cp dist/defaults "$prefix/etc/preferences"
        print initialized
    fi
    print -rl -- $installed > "$prefix/manifest"
    print "installed $#installed"
}

dest='local tools'
install_bundle "$dest"
print 'color=always' > "$dest/etc/preferences"
print 'print updated' > dist/check
install_bundle "$dest"
while read -r entry; do
    print "checking $entry"
    source "$dest/$entry"
done < "$dest/manifest"
print -r -- "$(<"$dest/etc/preferences")"

# Simulate a broken distribution. A failed preflight must leave the
# current installation and its rollback copy usable.
print 'print broken' > dist/check
: > dist/unpack
if install_bundle "$dest"; then
    print -u2 'unexpected success'
    exit 1
fi
source "$dest/bin/check"
for command_file in "$dest"/bin/*.previous; do
    print "rolling back $command_file:t:r"
    mv "$command_file" "$command_file:r"
done
source "$dest/bin/check"
