# Catalog source files, including dotfiles but excluding build products.
setopt extendedglob
mkdir -p src/lib src/test build .ci empty
print 'fn main' > src/main.rs
print 'fn lib' > src/lib/mod.rs
print 'check' > src/test/spec.rs
print 'skip' > build/out.rs
print 'guide' > 'src/user guide.md'
print 'job' > .ci/test.yml
: > src/placeholder.rs

typeset -A counts
typeset -a files
files=(**/*~build/*(.DN))
for file in ${(o)files}; do
    if [[ ! -s $file ]]; then
        print -u2 "empty $file"
        continue
    fi
    ext=$file:e
    (( ++counts[$ext] ))
    printf '%s\t%s\n' "$file:h" "$file:t" >> index
done

for ext in ${(ok)counts}; do
    print "$ext $counts[$ext]"
done
print 'directories'
for dir in **/*(/DN); do
    children=($dir/*(DN))
    print "$dir $#children"
done
print 'test cases'
tests=(src/**/spec.*(.N))
if (( $#tests )); then
    print -rl -- $tests
else
    print -u2 'no specs'
    exit 1
fi
