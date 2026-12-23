//! The order that associative arrays give their entries in: that of zsh's hash
//! tables. Every answer here is one that zsh 5.9.3 printed.

use super::expect;

#[test]
fn keys_and_values_come_in_the_order_of_the_hash_table() {
    expect(
        "typeset -A a; a=(one 1 two 2 three 3 four 4 five 5 six 6 seven 7 eight 8)
         print -r -- ${(k)a} / $a / ${(kv)a}
         a[nine]=9; unset 'a[three]'; a[three]=33; a+=(ten 10 one 11); print -r -- ${(kv)a}
         for k in ${(k)a}; do print -rn -- $k,; done; print
         print -r -- ${(ok)a}; typeset -p a",
        0,
        "one five seven four two three eight six / 1 5 7 4 2 3 8 6 / one 1 five 5 seven 7 four 4 two 2 three 3 eight 8 six 6\n\
         one 11 nine 9 five 5 seven 7 ten 10 four 4 two 2 three 33 eight 8 six 6\n\
         one,nine,five,seven,ten,four,two,three,eight,six,\n\
         eight five four nine one seven six ten three two\n\
         typeset -A a=( [eight]=8 [five]=5 [four]=4 [nine]=9 [one]=11 [seven]=7 [six]=6 [ten]=10 [three]=33 [two]=2 )\n",
    );
}

#[test]
fn a_table_that_grew_keeps_its_size_until_it_is_assigned_anew() {
    expect(
        "typeset -A b; for i in {1..40}; do b[k$i]=$i; done; print -r -- ${(k)b}
         for i in {1..30}; do unset \"b[k$i]\"; done; print -r -- ${(k)b}
         b=(); for i in {1..12}; do b[k$i]=$i; done; print -r -- ${(k)b}",
        0,
        "k30 k31 k10 k32 k11 k33 k12 k34 k35 k13 k36 k14 k37 k15 k38 k16 k39 k17 k18 k19 k40 k20 k21 k22 k23 k24 k25 k26 k1 k27 k2 k28 k3 k29 k4 k5 k6 k7 k8 k9\n\
         k31 k32 k33 k34 k35 k36 k37 k38 k39 k40\n\
         k8 k9 k10 k11 k12 k1 k2 k3 k4 k5 k6 k7\n",
    );
}

#[test]
fn keys_outside_ascii_hash_as_zsh_keeps_them() {
    expect(
        "typeset -A c; c=('é' 1 'a b' 2 '' 3 $'\\x83' 4 $'\\xa0' 5 $'\\n' 6 日本 7 ü 8); print -r -- $c",
        0,
        "3 1 8 6 2 7 5 4\n",
    );
}

#[test]
fn searches_keep_the_order_and_a_copy_reverses_a_bucket() {
    expect(
        "typeset -A a; a=(one 11 two 2 four 4 five 5 six 6 seven 7 eight 8 nine 9 three 33 ten 10)
         print -r -- ${(k)a[(I)*e*]} / ${a[(R)1*]} / ${a[(r)*]} / ${a[(i)*]} / ${(k)a[(R)[0-9]]}
         f() { local -A a; a=(z 1 y 2 x 3 w 4 v 5); print -r -- ${(k)a}; a=(\"${(@kv)a}\"); print -r -- ${(k)a}; }; f
         : ${(AA)=m::=p 1 q 2 r 3 s 4 t 5 u 6 v 7 w 8 x 9 aa 1 bb 2 cc 3}; print -r -- ${(k)m}",
        0,
        "one nine five seven ten three eight / 11 10 / 11 / one / nine five seven four two eight six\n\
         w x y z v\n\
         w x y z v\n\
         cc bb aa w x p q r s t u v\n",
    );
}

#[test]
fn builtins_fill_a_table_in_the_order_that_zsh_does() {
    expect(
        "zmodload zsh/zutil
         set -- -a -b x -c -d -e y -r -s; zparseopts -D -A o a b: c d e: f g r s; print -r -- ${(k)o}
         typeset -A o; o=(q 1 -z 2 -a 9); set -- -g -a -f; zparseopts -K -A o a b: c d e: f g; print -r -- ${(kv)o}
         zmodload -F zsh/stat b:zstat; zstat -H s .; print -r -- ${(k)s}",
        0,
        "-a -r -b -s -c -d -e\n\
         -a -f -g -z 2 q 1\n\
         blksize nlink size rdev mode mtime inode blocks device atime uid link ctime gid\n",
    );
}

#[test]
fn a_table_that_a_module_gave_goes_on_in_that_order() {
    expect(
        "zmodload zsh/zselect; zselect -A r -w 1; r[one]=1; r[two]=2; r[three]=3; r[four]=4; print -r -- ${(k)r}",
        0,
        "one four two three 1\n",
    );
}
