//! Snapshots from zsh 5.9.3 of what T1815 changed: quotes in subscripts,
//! parameters in `:s`, assignments that end the command list, EXIT traps after
//! an error, results that cannot be stored, messages of a script on standard
//! input, and messages of expressions.
//! To verify the snapshots, compile this file with `rustc --edition=2024`
//! and run it with ZETA_ORACLE_ZSH pointing to the pinned release.

type Case = (&'static str, i32, &'static str, &'static str);

/// Where the shell reads the script.
#[derive(Clone, Copy, PartialEq)]
enum Input {
    String,
    File,
    Stdin,
}

/// Cases of a table that differ, each run by `run`, which returns the status
/// and both outputs.
fn differences(cases: &[Case], mut run: impl FnMut(&str) -> (i32, String, String)) -> Vec<String> {
    let mut found = Vec::new();
    for &(script, status, stdout, stderr) in cases {
        let actual = run(script);
        if (actual.0, actual.1.as_str(), actual.2.as_str()) != (status, stdout, stderr) {
            found.push(format!(
                "{script}\n  expected {:?}\n       got {actual:?}",
                (status, stdout, stderr)
            ));
        }
    }
    found
}

#[cfg(not(test))]
fn main() {
    use std::{env, fs, io::Write, process::Command, process::Stdio};

    let oracle = env::var_os("ZETA_ORACLE_ZSH").expect("set ZETA_ORACLE_ZSH");
    let version = Command::new(&oracle).arg("--version").output().unwrap();
    assert!(version.status.success() && version.stdout.starts_with(b"zsh 5.9.3 "));
    let root = env::temp_dir().join(format!("zeta-t1815-{}", std::process::id()));
    let mut found = Vec::new();
    let mut total = 0;
    for (cases, input) in [
        (SUBSCRIPTS, Input::String),
        (MODIFIERS, Input::String),
        (ARITHMETIC, Input::String),
        (ASSIGNMENTS, Input::String),
        (READ_ONLY_RESULTS, Input::String),
        (EXIT_TRAPS, Input::String),
        (FILES, Input::File),
        (STDIN, Input::Stdin),
    ] {
        total += cases.len();
        found.extend(differences(cases, |script| {
            fs::create_dir(&root).unwrap();
            let mut command = Command::new(&oracle);
            match input {
                Input::String => command.args(["-fc", script, "zsh"]),
                Input::File => {
                    fs::write(root.join("s"), script).unwrap();
                    command.args(["-f", "s"])
                }
                Input::Stdin => command.arg("-f"),
            };
            let mut child = command
                .current_dir(&root)
                .env_clear()
                .env("LC_ALL", "C.UTF-8")
                .env("TERM", "xterm")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            if input == Input::Stdin {
                stdin.write_all(script.as_bytes()).unwrap();
            }
            drop(stdin);
            let output = child.wait_with_output().unwrap();
            fs::remove_dir_all(&root).unwrap();
            let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
            (
                output.status.code().unwrap_or(-1),
                text(&output.stdout),
                text(&output.stderr),
            )
        }));
    }
    println!(
        "{}/{total} match\n{}",
        total - found.len(),
        found.join("\n")
    );
    assert!(found.is_empty());
}

/// Quotes in a subscript belong to the key, and what a subscript cannot be.
#[rustfmt::skip]
const SUBSCRIPTS: &[Case] = &[
    ("typeset -A h; h[a]=1; h[\"'a'\"]=2; h['\"a\"']=3; echo \"${h['a']}\"", 0, "\n", ""),
    ("typeset -A h; h[a]=1; h+=(\"'a'\" 2 '\"a\"' 3); echo \"${h['a']}\"", 0, "2\n", ""),
    ("typeset -A h; h=(a 1 \"'a'\" 2 '\"a\"' 3); echo ${h['a']} ${h[\"a\"]} $h['a'] $h[\"a\"]", 0, "2 3 2 3\n", ""),
    ("typeset -A h; h=(a 1 \"'a'\" 2 '\"a\"' 3); echo \"$h['a']\" \"$h[\"a\"]\"", 0, "2 3\n", ""),
    ("typeset -A h; h=(a 1 \"'a'\" 2 '\"a\"' 3 \"a'\" 4); echo \"${h[a\\']}\"", 0, "\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 '\"a\"' 3); echo \"${+h['a']}\" ${+h['a']} \"$+h['a']\" $+h['a']", 0, "1 1 1 1\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); echo $(( h['a'] )) \"$(( h['a'] ))\" $(( ${h['a']} )) \"$(( ${h['a']} ))\"", 0, "2 2 2 2\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); (( x = h['a'] )); echo $x; (( h['a'] = 7 )); typeset -p h", 0, "2\ntypeset -A h=( [\\''a'\\']=7 [a]=5 )\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5 '\"a\"' 9); (( x = h[\"a\"] )); echo $x; (( h[\"a\"] = 7 )); typeset -p h", 0, "9\ntypeset -A h=( ['\"a\"']=7 [\\''a'\\']=2 [a]=5 )\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5 '\"a\"' 9); let \"x = h['a']\"; echo $x; let \"h['a'] = 7\"; typeset -p h", 0, "2\ntypeset -A h=( ['\"a\"']=9 [\\''a'\\']=7 [a]=5 )\n", ""),
    ("typeset -A h; h['a']=1; h[\"b\"]=2; h[\\'c\\']=3; typeset -p h", 0, "typeset -A h=( ['\"b\"']=2 [\\''a'\\']=1 ['\\'\\''c\\'\\']=3 )\n", ""),
    ("typeset -A h; h[\"'a'\"]=1; h['\"b\"']=2; typeset -p h", 0, "typeset -A h=( ['\"'\\''a'\\''\"']=1 [\\''\"b\"'\\']=2 )\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); x=\"${h['a']:-none}\"; y=\"${h['b']:-none}\"; echo $x $y", 0, "2 none\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); echo \"${(k)h['a']}\" \"${(kv)h['a']}\" \"${(v)h['a']}\" \"${#h['a']}\"", 0, "'a' 2 2 1\n", ""),
    ("typeset -A h; h=(\"'a b'\" 2 \"a b\" 5); echo \"${h['a b']}\" ${h['a b']} \"$h['a b']\"", 0, "2 2 2\n", ""),
    ("typeset -A h; h=(\"'a]'\" 2 \"a]\" 5); echo \"${h['a]']}\"", 1, "", "zsh:1: bad substitution\n"),
    ("typeset -A h; h=(\"'a]'\" 2 \"a]\" 5); echo ${h['a]']}", 1, "", "zsh:1: bad substitution\n"),
    ("typeset -A h; h=(\"a]\" 5 \"'a\\\\]'\" 6 \"'a]'\" 7); echo \"${h['a\\]']}\" \"${h[a\\]]}\"", 0, "7 5\n", ""),
    ("typeset -A h; k=x; h=(\"'x'\" 2 x 5 '$k' 6 \"'\\$k'\" 7); echo \"${h['$k']}\" ${h['$k']} \"${h[\"$k\"]}\" ${h[\"$k\"]}", 0, "2 2 \n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); echo \"${h[(i)'a']}\" \"${h[(r)'2']}\" \"${h[(I)'a']}\" \"${h[(k)'a']}\"", 0, "'a'  'a' 2\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); echo ${h[(i)'a']} ${h[(r)'2']} ${h[(I)'a']} ${h[(k)'a']}", 0, "'a' 'a' 2\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); echo \"${h[(e)'a']}\" ${h[(e)'a']} \"${h[(I)'*']}\" ${h[(I)'*']}", 0, "2 2 'a' 'a'\n", ""),
    ("x=(a \"'a'\" b '\"a\"'); echo \"${x[(i)'a']}\" \"${x[(r)'a']}\" ${x[(i)'a']} \"${x[(i)\"a\"]}\"", 0, "2 'a' 2 4\n", ""),
    ("x=(a b c); echo \"${x['1']}\"", 1, "", "zsh:1: bad math expression: operand expected at `'1''\n"),
    ("x=(a b c); echo ${x['1']} ${x[\"2\"]}", 1, "", "zsh:1: bad math expression: operand expected at `'1''\n"),
    ("x=abc; echo \"${x[(i)'b']}\" ${x[(i)'b']} \"${x[(i)b]}\"", 0, "4 4 2\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); [[ \"${h['a']}\" == 2 ]] && echo yes; case \"${h['a']}\" in 2) echo two;; esac", 0, "yes\ntwo\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); [[ ${h['a']} == 5 && -n \"${h['a']}\" ]] && echo yes; [[ -v h['a'] ]]; echo $?", 0, "0\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); unset \"h['a']\"; typeset -p h", 0, "typeset -A h=( [a]=5 )\n", ""),
    ("typeset -A h; h=(\"'a'\" 2 a 5); unset \"h[a]\"; typeset -p h", 0, "typeset -A h=( [\\''a'\\']=2 )\n", ""),
    ("typeset -A h; h=(); read \"h['a']\" <<< x; typeset -p h", 0, "typeset -A h=( [\\''a'\\']=x )\n", ""),
    ("typeset -A h; h=(); : \"${h['a']:=x}\"; typeset -p h; : ${h['b']:=x}; typeset -p h", 0, "typeset -A h=( [\\''a'\\']=x )\ntypeset -A h=( [\\''a'\\']=x [\\''b'\\']=x )\n", ""),
    ("typeset -A h; h=(); : \"${h[\"a\"]:=x}\"; typeset -p h; : ${h[\"b\"]::=x}; typeset -p h", 0, "typeset -A h=( ['\"a\"']=x )\ntypeset -A h=( ['\"a\"']=x ['\"b\"']=x )\n", ""),
    ("typeset -A h; h=(); : \"${h['a']::=x}\"; typeset -p h", 0, "typeset -A h=( [\\''a'\\']=x )\n", ""),
    ("typeset -A h g; h=(\"'a'\" b a c); g=(b B c C \"'b'\" BB); echo \"${g[${h['a']}]}\" ${g[${h['a']}]} \"${g[\"${h['a']}\"]}\"", 0, "B B \n", ""),
    ("typeset -A h; h=(\"'a'\" xay a 5); echo \"${h['a']/a/b}\" \"${h['a']:u}\" \"${(U)h['a']}\" \"${h['a']#x}\"", 0, "xby XAY XAY ay\n", ""),
    ("typeset -A h; h=(\"'a'\" xay a 5); echo \"${h['a'][1]}\" \"${h['a'][2,3]}\"", 0, "x ay\n", ""),
    ("typeset -A h; h=(\"'a'\" xay a 5); echo \"${${h['a']}[1]}\" \"${${(k)h['a']}}\"", 0, "x 'a'\n", ""),
    ("typeset -A h; h=(\"\\\\'a\" 1 \"'a\" 2 \"a\" 3); echo \"${h[\\'a]}\"", 0, "1\n", ""),
    ("typeset -A h; h=('$a' 1 '\\$a' 2); echo \"${h[\\$a]}\" ${h[\\$a]} \"${h['$a']}\"", 0, "1 1 \n", ""),
    ("typeset -A h; h=(\"\\$'a'\" 1 a 2); echo \"${h[$'a']}\" ${h[$'a']}", 0, "1 1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); eval 'echo \"${h['\"'a'\"']}\"'", 0, "1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); echo \"$(echo \"${h['a']}\" ${h['a']})\"", 0, "1 1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); echo \"`echo ${h['a']}`\"", 0, "1\n", ""),
    ("typeset -A h; h=(a b); echo \"${h['a']}|${h[\"a\"]}|\"", 0, "||\n", ""),
    ("typeset -A h; f() { echo \"$1\"; }; h=(\"'a'\" 1 a 2); f \"${h['a']}\" \"x\"", 0, "1\n", ""),
    ("typeset -A h; h[a]=1; h['a']+=2; h[\"a\"]+=3; typeset -p h; (( h[a]++ )); (( h['a']++ )); typeset -p h", 0, "typeset -A h=( ['\"a\"']=3 [\\''a'\\']=2 [a]=1 )\ntypeset -A h=( ['\"a\"']=3 [\\''a'\\']=3 [a]=2 )\n", ""),
    ("typeset -A h; typeset h['a']=1; typeset \"h['b']=2\"; typeset -p h", 0, "typeset -A h=( [\\''b'\\']=2 [a]=1 )\n", ""),
    ("typeset -A h; h=(\"''\" 1 '' 2 '\"\"' 3); echo \"${h['']}\" \"${h[\"\"]}\" ${h['']} ${h[\"\"]}", 0, "1 3 1 3\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); print -r -- \"${(P)${:-h['a']}}\" \"${(e):-\\${h['a']\\}}\"", 0, "1 1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); echo \"${h['a']}${h['b']}\" \"x${h['a']}y$h['a']z\"", 0, "1 x1y1z\n", ""),
    ("typeset -A h; h=(\"a'b\" 1); echo \"${h[a'b]}\"", 0, "1\n", ""),
    ("typeset -A h; h=(\"a'b\" 1); echo \"$h[a'b]\"", 0, "1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); echo \"$((h['a']+1))\" \"$[h['a']+1]\" $[h['a']+1]", 0, "2 2 2\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); y=(1 2 3); echo \"${y[h['a']]}\" ${y[h['a']]} $y[h['a']] \"$y[h['a']]\"", 0, "1 1 1 1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); y=(1 2 3); echo \"${y[${h['a']}]}\" \"${y[$h['a']]}\"", 0, "1 1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); setopt ksharrays; echo \"${h['a']}\" ${h['a']}", 0, "1 1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); emulate ksh -c 'echo \"${h['\"'a'\"']}\"'", 0, "1\n", ""),
    ("typeset -A h; h=(\"'a'\" 1 a 2); echo \"${(q)h['a']}\" \"${(qq)${(k)h[(I)'a']}}\"", 0, "1 ''\\''a'\\'''\n", ""),
    ("typeset -A h; h=(a 1 \"'a'\" 2); print \"${(@k)h[(R)'1']}\" \"${(@k)h[(R)1]}\"", 0, "a\n", ""),
    ("typeset -A h; h=(\"a b\" 1 '\"a b\"' 2); echo \"${h[\"a b\"]}\" \"$h[\"a b\"]\"", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h; h=(\"*\" 1 \"'*'\" 2); echo \"${h['*']}\" ${h['*']} \"${h[*]}\" \"${h[\"*\"]}\"", 0, "2 2 2 1 \n", ""),
    ("typeset -A h; h=(\"@\" 1 \"'@'\" 2); echo \"${h['@']}\" ${h['@']}", 0, "2 2\n", ""),
    ("typeset -A a; a['one ] two']=first; typeset -p a", 1, "", "zsh:1: not an identifier: a['one ] two']\n"),
    ("typeset -A a; a['one [ two']=first; typeset -p a", 1, "", "zsh:1: not an identifier: a['one [ two']\n"),
    ("typeset -A a; a[\"one\"]=first; a[one\\ two]=2; a[one two]=3; typeset -p a", 1, "", "zsh:1: bad pattern: a[one\n"),
    ("typeset -A a; a[\"three ] four\"]=second; typeset -p a", 1, "", "zsh:1: not an identifier: a[\"three ] four\"]\n"),
    ("typeset -A a; key='five ] six'; a[\"$key\"]=third; a[$key]=x; typeset -p a; echo $a[$key] $a[\"$key\"] \"$a[$key]\"", 0, "typeset -A a=( ['\"five ] six\"']=third ['five ] six']=x )\nx third x\n", ""),
    ("typeset -A a; a=('a ] b' 1); echo $a['a ] b']", 0, " b]\n", ""),
    ("typeset -A a; a=(\"'a ] b'\" 1); echo $a['a ] b'] x", 0, " b] x\n", ""),
    ("typeset -A a; a=(\"'a \\\\] b'\" 1 \"'a ] b'\" 2); echo $a['a \\] b'] x", 0, "2 x\n", ""),
    ("typeset -A a; a=(\"a(b\" 1 \"a)b\" 2 \"a[b\" 3 \"a{b\" 4 \"a}b\" 5); echo \"${a[a(b]}\" ", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A a; a=(\"a(b\" 1 \"a)b\" 2 \"a[b\" 3 \"a{b\" 4 \"a}b\" 5); echo \"${a[a)b]}\" ", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A a; a=(\"a(b\" 1 \"a)b\" 2 \"a[b\" 3 \"a{b\" 4 \"a}b\" 5); echo \"${a[a[b]}\" ", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A a; a=(\"a(b\" 1 \"a)b\" 2 \"a[b\" 3 \"a{b\" 4 \"a}b\" 5); echo $a[a\\(b] $a[a\\)b] $a[a\\[b] $a[a\\{b] $a[a\\}b]", 0, "1 2 3 4 5\n", ""),
    ("typeset -A a; k='(b)'; a[$k]=1; echo $? $a[$k] \"${a[$k]}\"; typeset -p a", 0, "0 1 1\ntypeset -A a=( ['(b)']=1 )\n", ""),
    ("typeset -A a; a[a\\\\b]=1; a[a\\b]=2; a[a\\ b]=3; a[a\\`b]=4; typeset -p a", 0, "typeset -A a=( ['a\\ b']=3 ['a\\b']=2 ['a`b']=4 )\n", ""),
    ("typeset -A a; a[$'a\\tb']=1; a[$(echo q)]=2; a[`echo r`]=3; a[x$((1+1))]=4; typeset -p a", 0, "typeset -A a=( ['$'\\''a\\tb'\\']=1 [q]=2 [r]=3 [x2]=4 )\n", ""),
    ("typeset -A a; k=z; a[${k}y]=1; a[\"${k}w\"]=2; a['${k}v']=3; a[\"${k}\"'$k']=4; typeset -p a", 0, "typeset -A a=( ['\"z\"'\\''z'\\']=4 ['\"zw\"']=2 [\\''zv'\\']=3 [zy]=1 )\n", ""),
    ("typeset -A a; a[a,b]=1; a['a,b']=2; echo ${a[a,b]} ${a['a,b']} \"${a['a,b']}\"; typeset -p a", 0, "1 2 2\ntypeset -A a=( [\\''a,b'\\']=2 [a,b]=1 )\n", ""),
    ("x=(a b c d); echo \"${x['1',2]}\"", 1, "", "zsh:1: bad math expression: operand expected at `'1''\n"),
    ("x=(a b c d); echo ${x[1,'2']}", 1, "", "zsh:1: bad math expression: operand expected at `'2''\n"),
    ("x=(a b c d); n=2; echo ${x[$n]} \"${x[$n,-1]}\" ${x[${n}]} \"${x[$((n+1))]}\" ${x[$[n]]} ${x[n]}", 0, "b b c d b c b b\n", ""),
    ("x=(a b c d); x['1']=q; echo $?", 1, "", "zsh:1: bad math expression: operand expected at `'1''\n"),
    ("x=(a b c d); x[1,'2']=q; echo $? $x", 1, "", "zsh:1: bad math expression: operand expected at `'2''\n"),
    ("x=(a \"b c\" 'd*' '\"e\"' \"'f'\" 'g\\h'); echo ${x[(i)b c]} ${x[(i)b\\ c]} ${x[(i)'b c']} ${x[(i)\"b c\"]} ${x[(i)d\\*]} ${x[(i)d*]} ${x[(i)'e']} ${x[(i)\"e\"]} ${x[(i)\\\"e\\\"]} ${x[(i)g\\\\h]} ${x[(i)g\\\\\\\\h]}", 0, "2 7 7 7 3 3 7 4 7 6 6\n", ""),
    ("x=(a \"b c\" 'd*' '\"e\"' \"'f'\" 'g\\h'); echo \"${x[(i)b c]} ${x[(i)b\\ c]} ${x[(i)'b c']} ${x[(i)\"b c\"]} ${x[(i)d\\*]} ${x[(i)d*]}\"", 0, "2 7 7 7 3 3\n", ""),
    ("x=(a \"b c\" 'd*' '\"e\"' \"'f'\" 'g\\h'); echo \"${x[(i)'e']} ${x[(i)\"e\"]} ${x[(i)\\\"e\\\"]} ${x[(i)g\\\\h]} ${x[(i)g\\\\\\\\h]}\"", 0, "7 4 7 6 6\n", ""),
    ("x=(a \"b c\" 'd*' '\"e\"' \"'f'\" 'g\\h'); echo \"$x[(i)'f'] $x[(i)\\'f\\'] $x[(ie)'f'] $x[(ie)d*] $x[(ie)d\\*] $x[(ie)b\\ c]\"", 0, "5 7 5 3 7 7\n", ""),
    ("x=(a 'a[b]' 'a(b)' 'a{b}'); echo ${x[(i)a\\[b\\]]} \"${x[(i)a\\[b\\]]}\" ${x[(i)a[b]]} ${x[(i)a\\(b\\)]} \"${x[(i)a\\(b\\)]}\" ${x[(i)a{b}]} ${x[(i)a\\{b\\}]} \"${x[(i)a\\{b\\}]}\" ${x[(ie)a\\[b\\]]} \"${x[(ie)a[b]]}\"", 0, "2 2 5 3 3 4 5 5 5 2\n", ""),
    ("x=\"one 'two' three\"; echo \"${x[(w)2]}\" \"${x[(wr)'two']}\" \"${x[(wi)'t*]}\" ", 0, "'two' 'two' 5\n", ""),
    ("x=\"one 'two' three\"; echo \"${x[(r)',(r)' ]}\" \"${x[(i)' ]}\" \"${x[(r)',(i)t]}\"", 0, "'two'  9 't\n", ""),
    ("typeset -A h=(a 1); echo ${h[a} ", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a 1); echo \"${h[a}\"", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a 1); echo \"$h[a\"", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a 1); echo $h[a", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a 1); echo \"$h[a b\" c]", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(1 2); echo ${x[} ", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(1 2); echo ${x[]}", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(1 2); echo \"$x[]\" ", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a 1); echo ${h[]} \"$h[]\"", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h; h[a\"b\"c]=1; h[a'b'c]=2; typeset -p h; echo ${h[a\"b\"c]} \"${h[a'b'c]}\"", 0, "typeset -A h=( ['a\"b\"c']=1 ['a'\\''b'\\''c']=2 )\n1 2\n", ""),
    ("typeset -A h=(a b '' e); echo \"${h[]}\"; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' e); echo $((h[])); echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' e); h[]=x; echo after $? \"${(kv)h[@]}\"", 1, "", "zsh:1: not an identifier: h[]\n"),
    ("typeset -A h=(a b '' e); unset 'h[]'; echo after $? \"${(kv)h[@]}\"", 0, "after 0 a b\n", ""),
    ("typeset -A h=(a b '' e); [[ -v h[] ]]; echo after $?", 0, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' e); [[ -v 'h[]' ]]; echo after $?", 0, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' e); read 'h[]' <<<v; echo after $? \"${(kv)h[@]}\"", 1, "", "zsh:1: not an identifier: h[]\n"),
    ("typeset -A h=(a b '' e); echo ${h[(e)]}; echo after $?", 0, "e\nafter 0\n", ""),
    ("a=(1 2); [[ -v a[] ]]; echo after $?", 0, "", "zsh:1: invalid subscript\n"),
    ("a=(1 2); echo ${+a[]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("a=(1 2); echo ${+a[1,]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("a=(1 2); echo ${a[ ,1]}; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("a=(1 2); echo ${a[1, ]}; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("a=(1 2); echo ${a[\"\"]}; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at `\"\"'\n"),
    ("a=(1 2); y=' '; echo ${a[$y]}; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("a=(1 2); echo $((a[ ])); echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("a=(1 2); echo $((a[$y])); echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("a=(1 2); a[1, ]=3; echo after $? $a", 1, "", "zsh:1: bad pattern: a[1,\n"),
    ("s=abc; s[]=x; echo after $? $s", 1, "", "zsh:1: not an identifier: s[]\n"),
    ("s=abc; y=; s[$y]=x; echo after $? $s", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("s=abc; echo ${s[(w)]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("a=(1 2); echo ${a[(e)]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("unset u; u[]=1; echo after $?", 1, "", "zsh:1: not an identifier: u[]\n"),
    ("setopt ksharrays; a=(1 2); echo ${a[]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("setopt ksharrays; a=(1 2); y=; echo ${a[$y]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("f() { local -r OPTIND=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: OPTIND\n"),
    ("f() { local -r OPTARG=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: OPTARG\n"),
    ("f() { typeset -r OPTARG=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: OPTARG\n"),
    ("f() { local -r PATH=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: PATH\n"),
    ("f() { local -r IFS=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: IFS\n"),
    ("f() { local -r HOME=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: HOME\n"),
    ("f() { local -r SECONDS=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: SECONDS\n"),
    ("f() { readonly OPTARG=1; echo in; }; f; echo after $?", 0, "", "f: read-only variable: OPTARG\n"),
    ("f() { local -r path=(1); echo in; }; f; echo after $?", 0, "", "f: read-only variable: path\n"),
    ("f() { local OPTIND=1; typeset -r OPTIND; echo in $OPTIND; getopts a x -a; echo $? $OPTIND; }; f; echo after $?", 0, "in 1\n0 1\nafter 0\n", ""),
    ("f() { local OPTARG; typeset -r OPTARG; getopts a: x -a v; echo $? $OPTARG; }; f; echo after $?", 0, "0 v\nafter 0\n", ""),
    ("typeset -r OPTIND=1; echo $OPTIND", 0, "1\n", ""),
    ("readonly OPTIND; echo $OPTIND", 0, "1\n", ""),
    ("readonly OPTIND; f() { echo in $OPTIND; }; f; echo $OPTIND", 0, "in 1\n1\n", ""),
    ("readonly OPTIND; f() { getopts a x -a; echo in $OPTIND; }; f; echo $OPTIND", 0, "in 1\n1\n", ""),
    ("[b=1; echo after $?", 1, "", "zsh:1: bad pattern: [b=1\n"),
    ("[() 1; echo after $?", 0, "after 0\n", ""),
    ("echo x[()1; echo after $?", 1, "", "zsh:1: bad pattern: x[\n"),
    ("echo x[()1]; echo after $?", 1, "", "zsh:1: bad pattern: x[\n"),
    ("x[()1] y; echo after $?", 1, "", "zsh:1: bad pattern: x[\n"),
    ("echo x[()a; echo after $?", 1, "", "zsh:1: bad pattern: x[\n"),
    ("echo x[(a)1; echo after $?", 1, "", "zsh:1: bad pattern: x[(a)1\n"),
    ("echo a[; echo after $?", 1, "", "zsh:1: bad pattern: a[\n"),
    ("a=(1 2); echo \"${a[1,]}\"; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("a=(1 2); y=; echo \"${a[$y]}\"; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("a=(1 2); echo \"${a[ ]}\"; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("s=abc; echo \"${s[]}\"; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("unset u; echo \"${u[]}\"; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' e); echo \"$h[]\"; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' e); echo \"${+h[]}\"; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("a=(1 2 '' 4); x=${a[]}; echo after $? $x", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("typeset -A h=(a b '' e); case ${h[]} in e) echo yes;; esac; echo after $?", 0, "yes\nafter 0\n", ""),
    ("typeset -A h=(a b '' e); : ${h[]::=q}; echo after $? \"${(kv)h[@]}\"", 1, "", "zsh:1: not an identifier: h[]\n"),
    ("typeset -A h=(a b '' e); echo $((${h[]}+1)); echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' 3); echo $((${h[]}+1)); echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("typeset -A h=(a b '' 3); [[ ${h[]} = 3 ]]; echo after $?", 0, "after 0\n", ""),
];

/// `${x:s/b/$y/}` and the words of `${(j:,:)y:-$a[@]}`.
#[rustfmt::skip]
const MODIFIERS: &[Case] = &[
    ("x=abc; y=Z; echo ${x:s/b/$y/}", 0, "a\n", ""),
    ("x=abc; y=Z; echo \"${x:s/b/$y/}\" ${x:s/b/\"$y\"/} ${x:s/b/'$y'/}", 0, "a$yc a a$yc\n", ""),
    ("x=abc; y=Z; echo \"${x:s/b/${y}/}\"", 0, "a${y}c\n", ""),
    ("x='a$yc'; y=b; echo ${x:s/$y/Q/}", 0, "aQc\n", ""),
    ("x='abc'; y=b; echo ${x:s/$y/Q/}", 0, "abc\n", ""),
    ("x=abcb; y=Z; echo ${x:gs/b/$y/} \"${x:gs/b/$y/}\" ${x:s/b/$y/:s/c/$x/}", 0, "aZ a$yc$y aZ\n", ""),
    ("x=abc; y=Z; echo ${x:s/b/`echo q`/}", 0, "aqc\n", ""),
    ("x=abc; y=Z; echo ${x:s/b/&$y&/}", 0, "ab\n", ""),
    ("x=abc; y=Z; echo ${x:s/b/$y}", 0, "a\n", ""),
    ("x=(abc bcd); y=Z; echo ${x:s/b/$y/} \"${x[@]:s/b/$y/}\"", 0, "a a \n", ""),
    ("x=abc; y=Z; echo ${(e)x:s/b/$y/}", 0, "a\n", ""),
    ("x=abc; y=Z; echo ${x:s/b/$y/:u} $x:s/b/$y/ ", 0, "A a\n", ""),
    ("x=abc; y=Z; echo ${x:s:b:$y:}", 0, "a\n", ""),
    ("x=abc; y=Z; echo ${${x}:s/b/$y/}", 0, "a\n", ""),
    ("x=abc; y=Z; setopt extendedglob; echo ${x:s/b/~$y=/} ", 0, "a~Z=c\n", ""),
    ("x='a b'; y=Z; echo ${x:s/ /$y/} ${x:s/ /' '/}", 0, "a a b\n", ""),
    ("x=abc; y='x$z'; z=q; echo ${x:s/b/$y/} ${x:&}", 0, "a a\n", ""),
    ("y=(1 2); a=(3 4); echo \"${(j:,:)y:-$a[@]}\"", 0, "1,2\n", ""),
    ("y=(); a=(3 4); print -rl -- \"${(j:,:)y:-$a[@]}\"", 0, "3,4\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)y:-$a[@]}\"", 0, "3,4\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)y:-${a[@]}}\"", 0, "3,4\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)y:-b$a[@]c}\"", 0, "b3,4c\n", ""),
    ("a=(3 4); print -rl -- \"${(@j:,:)y:-$a[@]}\"", 0, "3,4\n", ""),
    ("a=(3 4); print -rl -- ${(j:,:)y:-$a[@]}", 0, "3,4\n", ""),
    ("a=(3 4); print -rl -- ${(j:,:)y:-$a}", 0, "3,4\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)y-$a[@]}\" \"${(j:,:)y:=$a[@]}\" \"$y\"", 0, "3,4\n3 4\n3 4\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)a:+$a[@]}\" \"${(j:,:)a+$a[@]}\"", 0, "3,4\n3,4\n", ""),
    ("a=(3 4); print -rl -- \"${(F)y:-$a[@]}\" \"${(U)y:-$a[@]}\"", 0, "3\n4\n3\n4\n", ""),
    ("a=(3 4); print -rl -- \"x${(j:,:)y:-$a[@]}z\"", 0, "x3,4z\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)${y:-$a[@]}}\" \"${(j:,:)${(@)y:-$a[@]}}\"", 0, "3,4\n3,4\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)y:-\"$a[@]\"}\"", 0, "3,4\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)y:-${(@)a}}\"", 0, "3,4\n", ""),
    ("a=(3 4); set -- 5 6; print -rl -- \"${(j:,:)y:-$@}\" \"${(j:,:)y:-$*}\"", 0, "5,6\n5 6\n", ""),
    ("a=(3 4); print -rl -- \"${(j:,:)y:-${(j:-:)a[@]}}\"", 0, "3-4\n", ""),
    ("a=(c a b); print -rl -- \"${(oj:,:)y:-$a[@]}\" \"${(oj:,:)a}\" \"${(j:,:)y:-$a[@] $a[@]}\"", 0, "c,a,b\nc,a,b\nc,a,b c,a,b\n", ""),
    ("a=(3 4); IFS=:; print -rl -- \"${(j:,:)y:-$a[@]}\" \"${y:-$a[*]}\"", 0, "3,4\n3:4\n", ""),
    ("a=(\"x y\" z); print -rl -- \"${(j:,:q)y:-$a[@]}\"", 0, "x\\ y,z\n", ""),
    ("a=(3 4); x=\"${(j:,:)y:-$a[@]}\"; print -r -- \"$x\"; [[ \"${(j:,:)y:-$a[@]}\" == *4* ]]; echo $?", 0, "3,4\n0\n", ""),
    ("x=(abc bcd); y=Z; print -rl -- \"${x[@]:s/b/$y/}\" - \"${(@)x:s/b/$y/}\" - \"${x:s/b/$y/}\"", 0, "a\n\n-\na\n\n-\na$yc bcd\n", ""),
    ("x=(abc bcd); y=Z; print -rl -- \"${x[1]:s/b/$y/}\" \"${x[*]:s/b/$y/}\"", 0, "a$yc\na$yc bcd\n", ""),
    ("x=ab; y=(1 2); print -rl -- ${x:s/b/$y/} \"${x:s/b/$y/}\" - ${x:s/b/\\$y/}", 0, "a1\n2\na$y\n-\na$y\n", ""),
    ("x=ab; y='*'; print -rl -- ${x:s/b/$y/} ${x:s/b/${y}/}", 0, "a*\na*\n", ""),
    ("x='$y'; y=Z; print -rl -- \"${x:s/$y/Q/}\" ${x:s/$y/Q/} ${x:s/'$y'/Q/} \"${x:s/'$y'/Q/}\" ${x:s/\"$y\"/Q/} ${x:s/\\$y/Q/} \"${x:s/\\$y/Q/}\"", 0, "Q\nQ\nQ\n$y\nQ\nQ\nQ\n", ""),
    ("x=abab; y=Z; print -r -- ${x:gs/b/$y/:s/a/Q/} ${x:gs/b/${y}/:s/Z/Q/} ${x:gs/b/${y}/:gs/y/x/}", 0, "QZ aZaZ aababaabab\n", ""),
    ("x=ab; y=Z; print -r -- ${${x:s/b/$y/}} \"${${x:s/b/$y/}}\" ${${x:s/b/$y/}/a/q}", 0, "aZ aZ qZ\n", ""),
    ("x=ab; y=Z; : ${q:=${x:s/b/$y/}}; print -r -- $q; w=${x:s/b/$y/}; print -r -- \"$w\"; w=\"${x:s/b/$y/}\"; print -r -- \"$w\"", 0, "aZ\naZ\na$y\n", ""),
    ("x=ab; y=Z; print -r -- ${x:s/b/$y/:&} ${x:s/a/$y/} ${x:&}", 0, "aZ\n", ""),
    ("x=abc; y=b; print -r -- ${x:s/$y/Q/} \"${x:s/$y/Q/}\"; echo $?", 0, "abc abc\n0\n", ""),
    ("x=abc; y=b; print -r -- ${x:s/${y}/Q/} \"${x:s/${y}/Q/}\"; echo $?", 0, "abc abc\n0\n", ""),
    ("x=(ab cb); y=Z; print -rl -- ${x:s/b/$y/} ${^x:s/b/$y/}", 0, "aZ\ncZ\naZ\ncZ\n", ""),
    ("x=ab; y=Z; print -r -- $x:s/b/$y/ \"$x:s/b/$y/\" $x:s/b/${y}/ \"$x:s/b/${y}/\"", 0, "aZ a$y aZ a${y}\n", ""),
    ("x=foo.bar; y=baz; print -r -- \"${x:s/bar/$y/}\" ${x:s/bar/$y/} ${x:s/bar/${y}/} ${x/bar/$y}", 0, "foo.$y foo.baz foo.baz foo.baz\n", ""),
    ("x=(a/b c/d); echo \"${x:t}\" \"${x[@]:t}\" \"${x:h}\" ${x:t}", 0, "d b d a/b c b d\n", ""),
    ("x=(a/b c/d); IFS=:; echo \"${x:t}\" \"${x:u}\" \"${(j:,:)x:t}\" \"${(@)x:t}\"", 0, "d A/B:C/D d b d\n", ""),
    ("a=(3 4); print -rl -- \"${${y:-$a[@]}}\" \"${(U)${y:-$a[@]}}\" \"${y:-$a[@]}x\" \"${#${y:-$a[@]}}\" \"${#${(@)y:-$a[@]}}\"", 0, "3 4\n3 4\n3\n4x\n2\n2\n", ""),
    ("a=(3 4); print -rl -- ${#y:-$a[@]} \"${#y:-$a[@]}\" ${#y:-abc}", 0, "2\n2\n3\n", ""),
    ("a=(3 4); print -rl -- \"${${y:-$a[@]}[1]}\" \"${${y:-$a[@]}[2]}\" ${${y:-$a[@]}[2]}", 0, "3\n4\n4\n", ""),
    ("a=(3 4); print -rl -- ${(U)y:-$a[@]} ${(U)y:-a b} ${(U)y:-{a,b}} \"${(U)y:-{a,b}}\"", 0, "3\n4\nA B\nA\nB\n{A,B}\n", ""),
    ("a=(3 '' 4); print -rl -- \"${(j:,:)y:-$a[@]}\" ${(j:,:)y:-$a[@]} \"${(U)y:-$a[@]}\"", 0, "3,,4\n3,4\n3\n\n4\n", ""),
    ("a=(b a); print -rl -- \"${(o)y:-$a[@]}\" ${(o)y:-$a[@]} \"${(@o)y:-$a[@]}\"", 0, "a\nb\na\nb\na\nb\n", ""),
    ("a=(3 4); setopt shwordsplit; print -rl -- \"${(j:,:)y:-$a[@]}\" ${(j:,:)y:-1 2} ${(U)y:-a b}", 0, "3,4\n1,2\nA\nB\n", ""),
    ("a=(3 4); print -rl -- ${(j:,:)y:-$(echo 1 2)} \"${(j:,:)y:-$(echo 1 2)}\" ${(j:,:)y:-`echo 1 2`}", 0, "1,2\n1 2\n1,2\n", ""),
    ("a=(3 4); print -rl -- \"${(s:,:)y:-1,2$a[@]}\" ${(s:,:)y:-1,2$a[@]} \"${(@s:,:)y:-1,2$a[@]}\"", 0, "1\n23 4\n1\n23 4\n1\n23\n4\n", ""),
    ("a=(3 4); print -rl -- \"${(z)y:-$a[@] x}\" \"${(l:4:)y:-$a[@]}\" \"${(l:4:)y:-$a}\"", 0, "3\n4\nx\n   3\n   4\n 3 4\n", ""),
    ("typeset -A h; k=q; typeset h[$k]=1 h[\"$k r\"]=2; typeset -g h['$k']=3; typeset -p h", 0, "typeset -A h=( [q]=3 ['q r']=2 )\n", ""),
    ("typeset -A h; k=q; h[q]=1; h['$k']=2; unset 'h[$k]'; typeset -p h; unset \"h[$k]\"; typeset -p h", 0, "typeset -A h=( [\\''q'\\']=2 [q]=1 )\ntypeset -A h=( [\\''q'\\']=2 )\n", ""),
    ("typeset -A h; h[a]=1; unset 'h[(i)a]' 'h[]'; echo $?; typeset -p h", 0, "0\ntypeset -A h=( [a]=1 )\n", ""),
    ("typeset -A h; h=(\"a]\" 1 b 2); unset 'h[a\\]]'; echo $?; typeset -p h; unset \"h[a]]\"; echo $?", 0, "0\ntypeset -A h=( ['a]']=1 [b]=2 )\n0\n", ""),
    ("typeset -A h; h[]=1; echo $?", 1, "", "zsh:1: not an identifier: h[]\n"),
    ("x=$'a\\'b'; y=(\"$x\" $'\\'' \"''\" \"a''b\" \"'a\"); typeset -p x y; typeset -A h=(\"$x\" \"$x\"); typeset -p h", 0, "typeset x='a'\\''b'\ntypeset -a y=( 'a'\\''b' \\' \\'\\' 'a'\\'\\''b' \\''a' )\ntypeset -A h=( ['a'\\''b']='a'\\''b' )\n", ""),
    ("alias q=\\'a\\'; alias q; f() { echo \\'a\\' \"'b'\"; }; functions f; set -x; echo \"'a'\" \"a'b\"", 0, "q=\\''a'\\'\nf () {\n\techo \\'a\\' \"'b'\"\n}\n'a' a'b\n", "+zsh:1> echo \\''a'\\' 'a'\\''b'\n"),
    ("x=abcdef; n=2; echo ${x:$n} ${x:n:n} ${x:${n}:1} \"${x:$n}\" ${x:\\1}", 1, "", "zsh:1: unrecognized modifier `n'\n"),
];

/// Messages of expressions and patterns; `. directory`.
#[rustfmt::skip]
const ARITHMETIC: &[Case] = &[
    ("x=3; echo $(( \"$x\" + 1 )) $(( \"x\" + 1 )) $(( x\"\" + 1 ))", 0, "4 4 4\n", ""),
    ("x=(4 5); echo $(( x['1'] ))", 1, "", "zsh:1: bad math expression: operand expected at `'1''\n"),
    ("x=(4 5); echo $(( x[\\1] ))", 1, "", "zsh:1: bad math expression: operand expected at `\\1'\n"),
    ("typeset -A h=('\"$k\"' 1 '\"k\"' 2 \"'k'\" 3 '\\\"k\\\"' 4); k=k; echo $(( h[\"$k\"] )) $(( h['$k'] )) $(( h[\\\"k\\\"] ))", 0, "2 3 4\n", ""),
    ("typeset -A h=('\"$k\"' 1 '\"k\"' 2 \"'k'\" 3 '\\\"k\\\"' 4); k=k; (( x = h[\"$k\"], y = h['$k'], z= h[\\\"k\\\"] )); echo $x $y $z", 0, "2 3 4\n", ""),
    ("typeset -A h=(\"'k'\" 3); k=\"'k'\"; echo $(( h[$k] )) $(( h[\"$k\"] )); k='$z'; h[\\$z]=7; echo $(( h[$k] ))", 0, "3 0\n0\n", ""),
    ("typeset -A h=(a 3); echo $(( ${h[a]} + ${h[\"a\"]:-9} )) $(( ${h['a']:-8} ))", 0, "12 8\n", ""),
    ("(( x = '5' )); echo $? $x", 0, "2\n", "zsh:1: bad math expression: operand expected at `'5' '\n"),
    ("let 'x = \"5\"'; echo $? $x", 0, "0 5\n", ""),
    ("echo $(( \"\" ))", 0, "0\n", ""),
    ("integer i='\"5\"'; echo $i", 0, "5\n", ""),
    ("[[ '\"5\"' -eq 5 ]]; echo $?", 0, "0\n", ""),
    ("typeset -A h=(\"'a'\" 2 a 5); repeat 'h[a]' echo x; repeat \"2\" echo y", 0, "x\nx\nx\nx\nx\ny\ny\n", ""),
    ("echo $((1++2)); echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("echo $((1--2)); echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("echo $((1 ++ 2)); echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("echo $((1+ +2)); echo after $?", 0, "3\nafter 0\n", ""),
    ("echo $((x+++y)); echo after $?", 0, "0\nafter 0\n", ""),
    ("echo $((2 (3))); echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `(3)'\n"),
    ("echo $((++(x))); echo after $?", 0, "1\nafter 0\n", ""),
    ("echo $((()1)); echo after $?", 1, "", "zsh:1: bad math expression: operand expected at `)1'\n"),
    ("echo $(( )); echo after $?", 0, "0\nafter 0\n", ""),
    ("echo $((1 ? 2 : )); echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("echo $((1 2 3)); echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `2 3'\n"),
    ("echo $((99#1)); echo after $?", 1, "", "zsh:1: invalid base (must be 2 to 36 inclusive): 99\n"),
    ("echo $((~)); echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("((1++2)); echo after $?", 0, "after 2\n", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("x=(a b c); echo $x[()1]; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c); echo $x[()]; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c); echo \"$x[()1]\"; echo after $?", 0, "a\nafter 0\n", ""),
    ("x=(a b c); x[()1]=q; echo after $? $x", 1, "", "zsh:1: bad pattern: x[\n"),
    ("x=(a b c); echo $x[(x)1]; echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `1'\n"),
    ("x=(a b c); echo $x[(r]; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c); echo $x[(rn<2>)a]; echo after $?", 1, "", "zsh:1: parse error near `>'\n"),
    ("x=(a b c a); echo $x[(rn:2:)a]; echo after $?", 0, "a\nafter 0\n", ""),
    ("x=(a b c a); echo ${x[(in[2])a]}; echo after $?", 0, "4\nafter 0\n", ""),
    ("x=(a b c a); echo ${x[(rn:2)a]}; echo after $?", 1, "", "zsh:1: bad math expression: ':' without '?'\n"),
    ("x=(a b c a); echo ${x[(n:2:)a]}; echo after $?", 0, "\nafter 0\n", ""),
    ("x=\"a:b:c\"; echo ${x[(ws.:.)2]}; echo after $?", 0, "b\nafter 0\n", ""),
    ("x=\"a:b:c\"; echo ${x[(ws:::)2]}; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at `::)2'\n"),
    ("x=(a b c); echo $x[1++2]; echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("x=(a b c); echo $x[1 2]; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c); echo ${x[1 2]}; echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `2'\n"),
    ("x=(a b c); echo ${x[,2]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo ${x[1,]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo ${x[)]}; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c); echo ${x[(]}; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; . ./d; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; source ./d; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; . ./d x y; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; trap 'echo z' ZERR; . ./d; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; setopt posixbuiltins; . ./d; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; setopt errexit; . ./d; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; . ./d/; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; false; . ./d; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; eval '. ./d; echo in $?'; echo after $?", 0, "in 0\nafter 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; (. ./d; echo in $?); echo after $?", 0, "in 0\nafter 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; f() { . ./d; echo in $?; }; f; echo after $?", 0, "in 0\nafter 0\n", ""),
    ("echo $((1 : )); echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("echo $(((1 : 2))); echo after $?", 1, "", "zsh:1: bad math expression: ':' without '?'\n"),
    ("echo $(((1 : ))); echo after $?", 1, "", "zsh:1: bad math expression: operand expected at `)'\n"),
    ("echo $((1++(2))); echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `(2)'\n"),
    ("echo $((x++*2)) $x; echo after $?", 0, "0 1\nafter 0\n", ""),
    ("echo $((x++!2)) $x; echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `!2'\n"),
    ("echo $((x++.5)) $x; echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `.5'\n"),
    ("echo $((x++++y)) $x; echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `y'\n"),
    ("x=(a b c); echo ${x[]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo $x[]; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo ${x[ ]}; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("x=(a b c); echo $x[1,]; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo $x[,1]; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo $x[,]; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo \"$x[,]\"; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); echo $((x[])); echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c); echo $((x[,1])); echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); x[]=1; echo after $? $x", 1, "", "zsh:1: not an identifier: x[]\n"),
    ("x=(a b c); x[,1]=q; echo after $? $x", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); x[1,]=q; echo after $? $x", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); x[ ]=q; echo after $? $x", 1, "", "zsh:1: bad pattern: x[\n"),
    ("x=(a b c); unset 'x[,2]'; echo after $? $x", 0, "after 1 a b c\n", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); y=; echo ${x[$y]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); y=; echo ${x[1,$y]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); y=; echo ${x[$y,1]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("x=(a b c); y=; x[$y]=1; echo after $? $x", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("s=abc; echo ${s[]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("s=abc; echo ${s[,2]}; echo after $?", 1, "", "zsh:1: bad math expression: empty string\n"),
    ("typeset -A h=(a,b c); echo ${h[a,b]}; echo after $?", 0, "c\nafter 0\n", ""),
    ("echo x[(; echo after $?", 1, "", "zsh:1: bad pattern: x[(\n"),
    ("x[(]=1; echo after $?", 1, "", "zsh:1: not an identifier: x[(]\n"),
    ("x[()1; echo after $?", 1, "", "zsh:1: bad pattern: x[\n"),
    ("echo < 2>x; echo after", 1, "", "zsh:1: parse error near `>'\n"),
    ("echo > 2>x; echo after", 1, "", "zsh:1: parse error near `>'\n"),
    ("echo < 2>>x; echo after", 1, "", "zsh:1: parse error near `>>'\n"),
    ("echo > <x; echo after", 1, "", "zsh:1: parse error near `<'\n"),
    ("echo > 3<&1; echo after", 1, "", "zsh:1: parse error near `<&'\n"),
    ("echo < 2<<<x; echo after", 1, "", "zsh:1: parse error near `<<<'\n"),
    ("x=(a b c a); echo ${x[(rz)a]}; echo after $?", 1, "", "zsh:1: bad math expression: operator expected at `a'\n"),
    ("x=(a b c a); echo ${x[(r:2:)a]}; echo after $?", 1, "", "zsh:1: bad math expression: operand expected at `)a'\n"),
    ("x=(a b c a); echo ${x[(rn:2:]}; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("x=(a b c a); echo $x[(rn>2>)a]; echo after $?", 1, "", "zsh:1: parse error near `>'\n"),
    ("x=(a b c a); echo $x[(rn 2 )a]; echo after $?", 0, "a\nafter 0\n", ""),
    (". ./; echo after $?", 0, "after 0\n", ""),
    ("zmodload -F zsh/files b:zf_mkdir; zf_mkdir d; . ./d; print -r - $?", 0, "0\n", ""),
    ("f() { local -r OPTARG=q OPTIND=1; getopts a: x -a v; echo in $? $OPTARG $OPTIND $x; }; f; echo after $? $OPTARG $OPTIND", 0, "", "f: read-only variable: OPTARG\n"),
    ("readonly OPTARG OPTIND; f() { getopts a: x -a v; echo in $? $OPTARG $OPTIND $x; }; f; echo after $? $OPTARG $OPTIND", 0, "in 0 v 3 a\nafter 0 v 1\n", ""),
    ("readonly OPTIND=0; getopts a: x -a v; echo after $? $OPTARG $OPTIND $x", 0, "after 0 v 3 a\n", ""),
    ("readonly OPTIND=3; getopts a: x -a v; echo after $? $OPTARG $OPTIND $x", 0, "after 1 3\n", ""),
    ("readonly OPTARG; setopt posixbuiltins; getopts a: x -a v; echo after $? $OPTARG $OPTIND $x", 0, "after 0 v 3 a\n", ""),
    ("readonly r=1; [[ -n $((r=2)) ]]; echo after $?", 1, "", "zsh:1: read-only variable: r\n"),
    ("x=(a b c); echo \"$x[)]\"; echo after $?", 1, "", "zsh:1: invalid subscript\n"),
    ("{ . ''; } 2> e; echo $?; [[ \"$(<e)\" == *[Nn]o\\ such\\ file* ]]; echo $?", 0, "127\n0\n", ""),
    ("{ . .; } 2> e; echo $?; [[ \"$(<e)\" == *[Nn]o\\ such\\ file* ]]; echo $?", 0, "127\n0\n", ""),
    ("{ source ..; } 2> e; echo $?; [[ \"$(<e)\" == *[Nn]o\\ such\\ file* ]]; echo $?", 0, "127\n0\n", ""),
];

/// `set -A 1a`, odd key/value lists, `typeset y+=2`, `typeset -T`.
#[rustfmt::skip]
const ASSIGNMENTS: &[Case] = &[
    ("x=\"'a'\"; typeset -p x; typeset x; y=(\"'a'\" \"a'b\" \"'\"); typeset -p y; print -r -- ${(qq)x}", 0, "typeset x=\\''a'\\'\nx=\\''a'\\'\ntypeset -a y=( \\''a'\\' 'a'\\''b' \\' )\n''\\''a'\\'''\n", ""),
    ("typeset -A h=(\"'a'\" \"'b'\"); typeset -p h; typeset h; print -r -- \"${(kv)h}\" \"${(qkv)h}\"", 0, "typeset -A h=( [\\''a'\\']=\\''b'\\' )\nh=( [\\''a'\\']=\\''b'\\' )\n'a' 'b' \\'a\\'\\ \\'b\\'\n", ""),
    ("set -A 1a; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("f() { set -A 1a; echo inf $?; }; f; echo after $?", 0, "", "f: not an identifier: 1a\n"),
    ("(set -A 1a; echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: not an identifier: 1a\n"),
    ("eval 'set -A 1a; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: not an identifier: 1a\n"),
    ("{ set -A 1a; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: not an identifier: 1a\n"),
    ("set -A 1a x y; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("f() { set -A 1a x y; echo inf $?; }; f; echo after $?", 0, "", "f: not an identifier: 1a\n"),
    ("(set -A 1a x y; echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: not an identifier: 1a\n"),
    ("eval 'set -A 1a x y; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: not an identifier: 1a\n"),
    ("{ set -A 1a x y; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: not an identifier: 1a\n"),
    ("set -A a-b x; echo after $?", 0, "", "zsh:1: not an identifier: a-b\n"),
    ("f() { set -A a-b x; echo inf $?; }; f; echo after $?", 0, "", "f: not an identifier: a-b\n"),
    ("(set -A a-b x; echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: not an identifier: a-b\n"),
    ("eval 'set -A a-b x; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: not an identifier: a-b\n"),
    ("{ set -A a-b x; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: not an identifier: a-b\n"),
    ("set +A 1a x; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("f() { set +A 1a x; echo inf $?; }; f; echo after $?", 0, "", "f: not an identifier: 1a\n"),
    ("(set +A 1a x; echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: not an identifier: 1a\n"),
    ("eval 'set +A 1a x; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: not an identifier: 1a\n"),
    ("{ set +A 1a x; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: not an identifier: 1a\n"),
    ("eval 'typeset -A h; h=(a); echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h; h=(a 1 b); echo sub $?); echo after $?", 0, "after 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h; h+=(a); echo inf $?; }; f; echo after $?", 1, "", "f: bad set of key/value pairs for associative array\n"),
    ("typeset -A h; set -A h a; echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h; set -A h a; echo inf $?; }; f; echo after $?", 0, "", "f: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h; set -A h a; echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'typeset -A h; set -A h a; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("{ typeset -A h; set -A h a; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("typeset -A h; set -A h a 1 b; echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h; set -A h a 1 b; echo inf $?; }; f; echo after $?", 0, "", "f: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h; set -A h a 1 b; echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'typeset -A h; set -A h a 1 b; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("{ typeset -A h; set -A h a 1 b; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("typeset -A h=(a); echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h=(a); echo inf $?; }; f; echo after $?", 0, "", "f: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h=(a); echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'typeset -A h=(a); echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("{ typeset -A h=(a); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("typeset -A h=(a 1 b); echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h=(a 1 b); echo inf $?; }; f; echo after $?", 0, "", "f: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h=(a 1 b); echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'typeset -A h=(a 1 b); echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("{ typeset -A h=(a 1 b); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("local -A h=(a); echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { local -A h=(a); echo inf $?; }; f; echo after $?", 0, "", "f: bad set of key/value pairs for associative array\n"),
    ("(local -A h=(a); echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'local -A h=(a); echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("{ local -A h=(a); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("typeset -A h; typeset h=(a); echo after $?", 1, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h; typeset h=(a); echo inf $?; }; f; echo after $?", 1, "", "f: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h; typeset h=(a); echo sub $?); echo after $?", 0, "after 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'typeset -A h; typeset h=(a); echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("{ typeset -A h; typeset h=(a); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("typeset y+=2; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("f() { typeset y+=2; echo inf $?; }; f; echo after $?", 1, "", "f:typeset: not valid in this context: y+\n"),
    ("(typeset y+=2; echo sub $?); echo after $?", 0, "after 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("eval 'typeset y+=2; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: not valid in this context: y+\n"),
    ("{ typeset y+=2; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("y=1; typeset y+=2; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("f() { y=1; typeset y+=2; echo inf $?; }; f; echo after $?", 1, "", "f:typeset: not valid in this context: y+\n"),
    ("(y=1; typeset y+=2; echo sub $?); echo after $?", 0, "after 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("eval 'y=1; typeset y+=2; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: not valid in this context: y+\n"),
    ("{ y=1; typeset y+=2; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("typeset -i y+=2; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("f() { typeset -i y+=2; echo inf $?; }; f; echo after $?", 1, "", "f:typeset: not valid in this context: y+\n"),
    ("(typeset -i y+=2; echo sub $?); echo after $?", 0, "after 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("eval 'typeset -i y+=2; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: not valid in this context: y+\n"),
    ("{ typeset -i y+=2; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("typeset -T P p=2; echo after $?", 0, "after 1\n", "zsh:typeset:1: second argument of tie must be array: p\n"),
    ("f() { typeset -T P p=2; echo inf $?; }; f; echo after $?", 0, "inf 1\nafter 0\n", "f:typeset: second argument of tie must be array: p\n"),
    ("(typeset -T P p=2; echo sub $?); echo after $?", 0, "sub 1\nafter 0\n", "zsh:typeset:1: second argument of tie must be array: p\n"),
    ("eval 'typeset -T P p=2; echo ine $?'; echo after $?", 0, "ine 1\nafter 0\n", "(eval):typeset:1: second argument of tie must be array: p\n"),
    ("{ typeset -T P p=2; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 0, "t 1\nal 0 0\nafter 0\n", "zsh:typeset:1: second argument of tie must be array: p\n"),
    ("typeset -T P p=(1 2); echo after $?", 0, "after 0\n", ""),
    ("{ typeset -T P p=(1 2); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 0, "t 0\nal 0 0\nafter 0\n", ""),
    ("eval 'typeset -T P; echo ine $?'; echo after $?", 0, "ine 1\nafter 0\n", "(eval):typeset:1: -T requires names of scalar and array\n"),
    ("(typeset -T P p : x; echo sub $?); echo after $?", 0, "sub 1\nafter 0\n", "zsh:typeset:1: too many arguments for -T\n"),
    ("typeset -T P=1 P; echo after $?", 1, "", "zsh:typeset:1: can't tie a variable to itself: P\n"),
    ("f() { typeset -T P=1 P; echo inf $?; }; f; echo after $?", 1, "", "f:typeset: can't tie a variable to itself: P\n"),
    ("(typeset -T P=1 P; echo sub $?); echo after $?", 0, "after 1\n", "zsh:typeset:1: can't tie a variable to itself: P\n"),
    ("eval 'typeset -T P=1 P; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: can't tie a variable to itself: P\n"),
    ("{ typeset -T P=1 P; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: can't tie a variable to itself: P\n"),
    ("f() { typeset -T P 1a; echo inf $?; }; f; echo after $?", 1, "", "f:typeset: not an identifier: 1a\n"),
    ("typeset -T 1a P; echo after $?", 1, "", "zsh:typeset:1: not an identifier: 1a\n"),
    ("{ typeset -T 1a P; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: not an identifier: 1a\n"),
    ("eval 'typeset 1a; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: not an identifier: 1a\n"),
    ("(typeset 1a=2; echo sub $?); echo after $?", 0, "after 1\n", "zsh:typeset:1: not an identifier: 1a\n"),
    ("typeset a-b=2; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: a-b\n"),
    ("f() { typeset a-b=2; echo inf $?; }; f; echo after $?", 1, "", "f:typeset: not valid in this context: a-b\n"),
    ("(typeset a-b=2; echo sub $?); echo after $?", 0, "after 1\n", "zsh:typeset:1: not valid in this context: a-b\n"),
    ("eval 'typeset a-b=2; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: not valid in this context: a-b\n"),
    ("{ typeset a-b=2; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: not valid in this context: a-b\n"),
    ("f() { integer 1a; echo inf $?; }; f; echo after $?", 1, "", "f:integer: not an identifier: 1a\n"),
    ("readonly a-b; echo after $?", 1, "", "zsh:readonly:1: not valid in this context: a-b\n"),
    ("f() { readonly a-b; echo inf $?; }; f; echo after $?", 1, "", "f:readonly: not valid in this context: a-b\n"),
    ("(readonly a-b; echo sub $?); echo after $?", 0, "after 1\n", "zsh:readonly:1: not valid in this context: a-b\n"),
    ("eval 'readonly a-b; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):readonly:1: not valid in this context: a-b\n"),
    ("{ readonly a-b; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:readonly:1: not valid in this context: a-b\n"),
    ("typeset -a y=1; echo after $?", 1, "", "zsh:typeset:1: y: inconsistent type for assignment\n"),
    ("{ typeset -a y=1; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: y: inconsistent type for assignment\n"),
    ("eval 'typeset -A y=1; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: y: inconsistent type for assignment\n"),
    ("typeset \"x[1\"=2; echo after $?", 1, "", "zsh:1: not an identifier: x[1\n"),
    ("(typeset \"x[1\"=2; echo sub $?); echo after $?", 0, "after 1\n", "zsh:1: not an identifier: x[1\n"),
    ("eval 'typeset \"x[1\"=2; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: not an identifier: x[1\n"),
    ("{ typeset \"x[1\"=2; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:1: not an identifier: x[1\n"),
    ("f() { a-b=(1); echo inf $?; }; f; echo after $?", 1, "", "f: unknown file attribute: 1\n"),
    ("1a=(1); echo after $?", 1, "", "zsh:1: unknown file attribute: 1\n"),
    ("{ 1a=(1); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:1: unknown file attribute: 1\n"),
    ("typeset -A h; read -A h <<< a; echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h; read -A h <<< a; echo inf $?; }; f; echo after $?", 0, "", "f: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h; read -A h <<< a; echo sub $?); echo after $?", 0, "after 0\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'typeset -A h; read -A h <<< a; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("{ typeset -A h; read -A h <<< a; echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 0 1\n", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("eval 'typeset -A h; : ${(AA)h::=a}; echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad set of key/value pairs for associative array\n"),
    ("(typeset -A h; h=(a 1); h[a]=(1 2); echo sub $?); echo after $?", 0, "after 1\n", "zsh:1: h: attempt to set slice of associative array\n"),
    ("f() { x=1; x[1]=(1 2); echo inf $?; }; f; echo after $?", 1, "", "f: x: attempt to assign array value to non-array\n"),
    ("typeset -i i; i=(1 2); echo after $?", 0, "after 0\n", ""),
    ("{ typeset -i i; i=(1 2); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 0, "t 0\nal 0 0\nafter 0\n", ""),
    ("eval 'typeset -A h; h=([a]=1 b); echo ine $?'; echo after $?", 0, "after 1\n", "(eval):1: bad [key]=value syntax for associative array\n"),
    ("typeset y+=(1); echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("f() { typeset y+=(1); echo inf $?; }; f; echo after $?", 1, "", "f:typeset: not valid in this context: y+\n"),
    ("(typeset y+=(1); echo sub $?); echo after $?", 0, "after 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("eval 'typeset y+=(1); echo ine $?'; echo after $?", 0, "after 1\n", "(eval):typeset:1: not valid in this context: y+\n"),
    ("{ typeset y+=(1); echo t $?; } always { echo al $? $TRY_BLOCK_ERROR; }; echo after $?", 1, "al 1 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("(typeset -T P p; typeset -T P q; echo sub $?); echo after $?", 0, "sub 1\nafter 0\n", "zsh:typeset:1: can't tie already tied scalar: P\n"),
    ("f() { typeset a-b; echo inf $?; }; f; echo after $?", 1, "", "f:typeset: not valid in this context: a-b\n"),
    ("eval 'typeset y+=2; echo e'; echo after $?", 0, "after 1\n", "(eval):typeset:1: not valid in this context: y+\n"),
    ("typeset +x y+=2; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("typeset 'y+=2'; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("typeset \"y+\"=2; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("readonly y+=2; echo after $?", 1, "", "zsh:readonly:1: not valid in this context: y+\n"),
    ("local y+=2; echo after $?", 1, "", "zsh:local:1: not valid in this context: y+\n"),
    ("integer y+=2; echo after $?", 1, "", "zsh:integer:1: not valid in this context: y+\n"),
    ("float y+=2; echo after $?", 1, "", "zsh:float:1: not valid in this context: y+\n"),
    ("typeset y+=(1 2); echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("typeset y+; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: y+\n"),
    ("typeset +y; echo after $?", 0, "after 1\n", "zsh:typeset:1: bad option: +y\n"),
    ("typeset y=1 z+=2 w=3; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: z+\n"),
    ("{ typeset y+=2; echo t; } always { echo $? $TRY_BLOCK_ERROR; TRY_BLOCK_ERROR=0; }; echo after $? $y", 0, "1 1\nafter 1\n", "zsh:typeset:1: not valid in this context: y+\n"),
    ("typeset a:b=1; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: a:b\n"),
    ("typeset ''; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: \n"),
    ("typeset é-b; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: é-b\n"),
    ("typeset 'a b=1'; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: a b\n"),
    ("typeset -T P p=2; echo after $? $P $p", 0, "after 1\n", "zsh:typeset:1: second argument of tie must be array: p\n"),
    ("typeset -T P 'p=2'; echo after $? $P $p", 0, "after 1\n", "zsh:typeset:1: second argument of tie must be array: p\n"),
    ("typeset -T P 'p=(1 2)'; echo after $? $P $p", 0, "after 1\n", "zsh:typeset:1: second argument of tie must be array: p\n"),
    ("typeset -T P=a:b p; echo after $? $P $p", 0, "after 0 a:b a b\n", ""),
    ("typeset -T P=a:b p=(1 2); echo after $? $P $p", 1, "", "zsh:typeset:1: only one tied parameter can have value: P\n"),
    ("typeset -T P=(1 2) p; echo after $? $P $p", 0, "after 1\n", "zsh:typeset:1: first argument of tie must be scalar: P\n"),
    ("typeset -T P P; echo after $?", 1, "", "zsh:typeset:1: can't tie a variable to itself: P\n"),
    ("typeset -T P=1 p=2; echo after $? $P $p", 0, "after 1\n", "zsh:typeset:1: second argument of tie must be array: p\n"),
    ("typeset -T a-b p; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: a-b\n"),
    ("typeset -T P a-b; echo after $?", 1, "", "zsh:typeset:1: not valid in this context: a-b\n"),
    ("typeset -T P=x P=y; echo after $?", 0, "after 1\n", "zsh:typeset:1: second argument of tie must be array: P\n"),
    ("typeset -T P 1a=2; echo after $?", 0, "after 1\n", "zsh:typeset:1: second argument of tie must be array: 1a\n"),
    ("set -A x y; echo $x; set -A x; echo ${#x}; set -A 1; echo after $?", 0, "y\n0\nafter 0\n", ""),
    ("set -A 'x[1' a b; echo after $? $x", 0, "", "zsh:1: not an identifier: x[1\n"),
    ("set -A argv 1 2; echo $@", 0, "1 2\n", ""),
    ("integer i; set -A i 1; echo after $? $i", 0, "after 0 1\n", ""),
    ("set -A 1a; set -A 2b; echo after", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("integer i=1/0; echo after $?", 0, "", "zsh:1: division by zero\n"),
    ("integer i; integer i=1/0; echo after $?", 1, "", "zsh:1: division by zero\n"),
    ("float f=x+; echo after $?", 0, "", "zsh:1: bad math expression: operand expected at end of string\n"),
    ("f() { integer i=1/0; echo in; }; f; echo after $?", 0, "", "f: division by zero\n"),
    ("integer i; read i <<< 1/0; echo after $?", 1, "", "zsh:1: division by zero\n"),
    ("integer i; : ${i::=1/0}; echo after $?", 1, "", "zsh:1: division by zero\n"),
    ("integer i=(1 2); echo after $?", 1, "", "zsh:integer:1: i: inconsistent type for assignment\n"),
    ("typeset -A h=(a 1); typeset -A h=(a); echo after $?", 1, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("typeset -A h=(a 1); typeset -A h=(b); typeset h=(c); echo after $?", 1, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h=(a 1); local -A h=(a); echo in; }; f; echo after $?", 1, "", "f: bad set of key/value pairs for associative array\n"),
    ("f() { typeset -A h=(a 1); g() { local -A h=(a); echo in; }; g; }; f; echo after $?", 0, "", "g: bad set of key/value pairs for associative array\n"),
    ("unset h; typeset -gA h=(a); echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("readonly -A h=(a); echo after $?", 0, "", "zsh:1: bad set of key/value pairs for associative array\n"),
    ("typeset -A h; typeset h[a]=(1 2); echo after $?", 1, "", "zsh:1: h: attempt to set slice of associative array\n"),
    ("typeset -A h; typeset 'h[]=1'; echo after $?", 1, "", "zsh:1: not an identifier: h[]\n"),
    ("getopts a 1a -a; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("getopts a a-b -a; echo after $?", 0, "", "zsh:1: not an identifier: a-b\n"),
    ("print -v 1a x; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("printf -v a-b x; echo after $?", 0, "", "zsh:1: not an identifier: a-b\n"),
    ("zmodload zsh/zutil; zparseopts -a 1a -- a; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("zmodload zsh/zutil; zstyle x y z; zstyle -s x y 1a; echo after $?; zstyle -a x y 1a; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("zmodload zsh/system; sysread -s 1 1a <<< x; echo after $?", 0, "after 1\n", "zsh:sysread:1: not an identifier: 1a\n"),
    ("x=1 1a=2; echo after $?", 0, "after 127\n", "zsh:1: command not found: 1a=2\n"),
];

/// Results of getopts, `[[ ]]` and read that a parameter refuses.
#[rustfmt::skip]
const READ_ONLY_RESULTS: &[Case] = &[
    ("readonly OPTARG; getopts a:b x -a v; echo after $? $x $OPTIND", 0, "after 0 a 3\n", ""),
    ("readonly OPTIND; getopts a:b x -a v; echo after $? $x $OPTIND", 0, "after 0 a 3\n", ""),
    ("readonly OPTIND=1; getopts a:b x -b; echo after $? $x $OPTIND", 0, "after 0 b 1\n", ""),
    ("readonly OPTARG=q; getopts a:b x -b; echo after $? $x $OPTARG", 0, "after 0 b\n", ""),
    ("readonly OPTARG=q; getopts :a:b x -a; echo after $? $x $OPTARG", 0, "after 0 : a\n", ""),
    ("readonly OPTARG=q; getopts a:b x -a; echo after $? $x $OPTARG", 0, "after 0 ?\n", "zsh:1: argument expected after -a option\n"),
    ("readonly OPTARG=q; getopts :a:b x -z; echo after $? $x $OPTARG", 0, "after 0 ? z\n", ""),
    ("readonly OPTIND; getopts a:b x; echo after $? $x $OPTIND", 0, "after 1 1\n", ""),
    ("readonly OPTIND; getopts a:b x foo; echo after $? $x $OPTIND", 0, "after 1 1\n", ""),
    ("readonly OPTIND; getopts ab x -ab; echo after $? $x; getopts ab x -ab; echo after $? $x", 0, "after 0 a\nafter 0 b\n", ""),
    ("getopts ab 1a -a; echo after $?", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("getopts ab 'x[1]' -a; echo after $? $x", 0, "after 0 a\n", ""),
    ("getopts ab '' -a; echo after $?", 0, "", "zsh:1: not an identifier: \n"),
    ("f() { readonly OPTARG; getopts a: x -a v; echo in $?; }; f; echo after $?", 0, "in 0\nafter 0\n", ""),
    ("readonly OPTARG; eval 'getopts a: x -a v; echo in $?'; echo after $?", 0, "in 0\nafter 0\n", ""),
    ("readonly OPTARG; (getopts a: x -a v; echo in $?); echo after $?", 0, "in 0\nafter 0\n", ""),
    ("readonly OPTARG; while getopts a:b x -b -a v; do echo $x; done; echo after $?", 0, "b\na\nafter 0\n", ""),
    ("readonly MATCH; [[ abc =~ b ]]; echo after $? $MATCH", 0, "", "zsh:1: read-only variable: MATCH\n"),
    ("readonly MBEGIN; [[ abc =~ b ]]; echo after $? $MATCH $MBEGIN", 0, "", "zsh:1: read-only variable: MBEGIN\n"),
    ("readonly MEND; [[ abc =~ b ]]; echo after $? $MATCH $MEND", 0, "", "zsh:1: read-only variable: MEND\n"),
    ("readonly match; [[ abc =~ (b) ]]; echo after $? $MATCH $match", 0, "", "zsh:1: read-only variable: match\n"),
    ("readonly -a match; [[ abc =~ (b) ]]; echo after $? $MATCH $match", 0, "", "zsh:1: read-only variable: match\n"),
    ("readonly mbegin; [[ abc =~ (b) ]]; echo after $? $MATCH $match $mbegin", 0, "", "zsh:1: read-only variable: mbegin\n"),
    ("readonly mend; [[ abc =~ (b) ]]; echo after $? $MATCH $match $mend", 0, "", "zsh:1: read-only variable: mend\n"),
    ("setopt extendedglob; readonly MATCH; [[ abc = (#m)a* ]]; echo after $? $MATCH", 0, "", "zsh:1: read-only variable: MATCH\n"),
    ("setopt extendedglob; readonly MBEGIN; [[ abc = (#m)a* ]]; echo after $? $MATCH $MBEGIN", 0, "", "zsh:1: read-only variable: MBEGIN\n"),
    ("setopt extendedglob; readonly MEND; [[ abc = (#m)a* ]]; echo after $? $MATCH $MEND", 0, "", "zsh:1: read-only variable: MEND\n"),
    ("setopt extendedglob; readonly match; [[ abc = (#b)(a)* ]]; echo after $? $match", 0, "", "zsh:1: read-only variable: match\n"),
    ("setopt extendedglob; readonly mbegin; [[ abc = (#b)(a)* ]]; echo after $? $match $mbegin", 0, "", "zsh:1: read-only variable: mbegin\n"),
    ("setopt extendedglob; readonly mend; [[ abc = (#b)(a)* ]]; echo after $? $match $mend", 0, "", "zsh:1: read-only variable: mend\n"),
    ("setopt extendedglob; readonly match; [[ abc = (#b)(z)* ]]; echo after $? $match", 0, "after 1\n", ""),
    ("setopt extendedglob; readonly match; x=abc; echo ${x/(#b)(b)/<$match>}; echo after $?", 1, "", "zsh:1: read-only variable: match\n"),
    ("setopt extendedglob; readonly match; f() { [[ abc = (#b)(a)* ]]; echo in $?; }; f; echo after $?", 0, "", "f: read-only variable: match\n"),
    ("setopt extendedglob; readonly match; ([[ abc = (#b)(a)* ]]; echo in $?); echo after $?", 0, "after 0\n", "zsh:1: read-only variable: match\n"),
    ("setopt extendedglob; readonly match; if [[ abc = (#b)(a)* ]]; then echo yes; else echo no; fi; echo after $?", 0, "", "zsh:1: read-only variable: match\n"),
    ("setopt extendedglob; readonly match; [[ abc = (#b)(a)* && -n 1 ]]; echo after $?", 0, "", "zsh:1: read-only variable: match\n"),
    ("setopt bashrematch; readonly BASH_REMATCH; [[ abc =~ (b) ]]; echo after $? $BASH_REMATCH", 0, "", "zsh:1: read-only variable: BASH_REMATCH\n"),
    ("readonly REPLY; read <<<a; echo after $? $REPLY", 1, "", "zsh:1: read-only variable: REPLY\n"),
    ("a=(1 2); read 'a[0]' <<<v; echo after $? $a", 1, "", "zsh:1: a: assignment to invalid subscript range\n"),
    ("a=(1 2); read 'a[4]' <<<v; echo after $? \"$a[@]\"", 0, "after 0 1 2  v\n", ""),
    ("s=abc; read 's[0]' <<<v; echo after $? $s", 1, "", "zsh:1: s: assignment to invalid subscript range\n"),
    ("read 'n[0]' <<<v; echo after $? $n", 1, "", "zsh:1: n: assignment to invalid subscript range\n"),
    ("a=(1 2); read 'a[1/0]' <<<v; echo after $? $a", 1, "", "zsh:1: division by zero\n"),
    ("a=(1 2); read 'a[1' <<<v; echo after $? $a", 1, "", "zsh:1: not an identifier: a[1\n"),
    ("a=(1 2); read 'a[]' <<<v; echo after $? $a", 1, "", "zsh:1: not an identifier: a[]\n"),
    ("typeset -A h; read 'h[k]' <<<v; echo after $? $h", 0, "after 0 v\n", ""),
    ("typeset -A h; read 'h[]' <<<v; echo after $? $h", 1, "", "zsh:1: not an identifier: h[]\n"),
    ("a=(1 2); read -A 'a[0]' <<<v; echo after $? $a", 0, "", "zsh:1: a: assignment to invalid subscript range\n"),
    ("a=(1 2); read b 'a[0]' c <<<'v w z'; echo after $? $a $b $c", 1, "", "zsh:1: a: assignment to invalid subscript range\n"),
    ("a=(1 2); read 'a[0]' b <<<'v w z'; echo after $? $a $b", 1, "", "zsh:1: a: assignment to invalid subscript range\n"),
    ("f() { read 'a[0]' <<<v; echo in $?; }; f; echo after $?", 1, "", "f: a: assignment to invalid subscript range\n"),
    ("a=(1 2); eval \"read 'a[0]' <<<v; echo in\"; echo after $?", 0, "after 1\n", "(eval):1: a: assignment to invalid subscript range\n"),
    ("a=(1 2); (read 'a[0]' <<<v; echo in); echo after $?", 0, "after 1\n", "zsh:1: a: assignment to invalid subscript range\n"),
    ("read 'a b' <<<v; echo after $?", 1, "", "zsh:1: not an identifier: a b\n"),
    ("a=(1 2); read -d x 'a[0]' <<<v; echo after $?", 1, "", "zsh:1: a: assignment to invalid subscript range\n"),
    ("a=(1 2); read -E 'a[0]' <<<v; echo after $?", 1, "v\n", "zsh:1: a: assignment to invalid subscript range\n"),
    ("a=(1 2); print -v 'a[0]' v; echo after $? $a", 0, "", "zsh:1: a: assignment to invalid subscript range\n"),
    ("a=(1 2); printf -v 'a[0]' v; echo after $? $a", 0, "", "zsh:1: a: assignment to invalid subscript range\n"),
];

/// EXIT traps after an error, `exit`, ERR_EXIT and a failed `exec`.
#[rustfmt::skip]
const EXIT_TRAPS: &[Case] = &[
    ("readonly r=1; trap 'echo bye $?' EXIT; r=2; echo after", 1, "", "zsh:1: read-only variable: r\n"),
    ("trap 'echo bye $?' EXIT; echo ${(X)y@}; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; echo nomatch*; echo after", 1, "", "zsh:1: no matches found: nomatch*\n"),
    ("trap 'echo bye $?' EXIT; echo $((1/0)); echo after", 1, "", "zsh:1: division by zero\n"),
    ("trap 'echo bye $?' EXIT; set -A 1a; echo after", 0, "", "zsh:1: not an identifier: 1a\n"),
    ("trap 'echo bye $?' EXIT; typeset 1a; echo after", 1, "", "zsh:typeset:1: not an identifier: 1a\n"),
    ("trap 'echo bye $?' EXIT; case ${(X)y@} in x) ;; esac; echo after", 0, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; setopt errexit; false; echo after", 1, "bye 1\n", ""),
    ("trap 'echo bye $?' EXIT; exec nosuch", 127, "", "zsh:1: command not found: nosuch\n"),
    ("trap 'echo bye $?' EXIT; setopt nounset; echo $x; echo after", 1, "", "zsh:1: x: parameter not set\n"),
    ("trap 'echo bye $?' EXIT; f() { echo ${(X)y@}; }; f; echo after $?", 1, "", "f: bad substitution\n"),
    ("f() { trap 'echo fbye $?' EXIT; echo ${(X)y@}; echo in; }; f; echo after $?", 1, "", "f: bad substitution\n"),
    ("f() { trap 'echo fbye $?' EXIT; exit 3; }; trap 'echo bye $?' EXIT; f; echo after $?", 3, "fbye 0\nbye 3\n", ""),
    ("f() { trap 'echo fbye $?' EXIT; echo ${(X)y@}; }; trap 'echo bye $?' EXIT; f; echo after $?", 1, "", "f: bad substitution\n"),
    ("f() { trap 'echo fbye $?' EXIT; set -A 1a; }; trap 'echo bye $?' EXIT; f; echo after $?", 0, "", "f: not an identifier: 1a\n"),
    ("f() { trap 'echo fbye $?' EXIT; setopt errexit; false; echo in; }; trap 'echo bye $?' EXIT; f; echo after $?", 1, "fbye 1\n", ""),
    ("(trap 'echo sbye $?' EXIT; echo ${(X)y@}; echo in); echo after $?", 0, "after 1\n", "zsh:1: bad substitution\n"),
    ("(trap 'echo sbye $?' EXIT; false); echo after $?", 0, "sbye 1\nafter 1\n", ""),
    ("(trap 'echo sbye $?' EXIT; set -A 1a; echo in); echo after $?", 0, "after 0\n", "zsh:1: not an identifier: 1a\n"),
    ("(trap 'echo sbye $?' EXIT; f() { r=${(X)y@}; }; f; echo in); echo after $?", 0, "after 1\n", "f: bad substitution\n"),
    ("(trap 'echo sbye $?' EXIT; echo ${x?no}; echo in); echo after $?", 0, "after 1\n", "zsh:1: x: no\n"),
    ("x=$(trap 'echo sbye $?' EXIT; echo ${(X)y@}; echo in); echo after $? $x", 0, "after 1\n", "zsh:1: bad substitution\n"),
    ("echo a | { trap 'echo sbye $?' EXIT; echo ${(X)y@}; }; echo after $?", 1, "", "zsh:1: bad substitution\n"),
    ("TRAPEXIT() { echo tbye $?; }; echo ${(X)y@}; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("TRAPEXIT() { echo tbye $?; }; exit 3", 3, "tbye 3\n", ""),
    ("f() { TRAPEXIT() { echo tbye $?; }; echo ${(X)y@}; }; f; echo after", 1, "", "f: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; { echo ${(X)y@}; } always { echo al; }; echo after", 1, "al\n", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; trap 'echo zerr $?' ZERR; echo ${(X)y@}; echo after", 1, "zerr 1\n", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; setopt errexit; echo ${(X)y@}; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; setopt errreturn; echo ${(X)y@}; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("setopt posixtraps; trap 'echo bye $?' EXIT; echo ${(X)y@}; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("setopt posixtraps; f() { trap 'echo bye $?' EXIT; echo ${(X)y@}; }; f; echo after", 1, "", "f: bad substitution\n"),
    ("setopt posixtraps; f() { trap 'echo bye $?' EXIT; }; f; echo ${(X)y@}; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("setopt posixbuiltins; trap 'echo bye $?' EXIT; readonly r=1; r=2 :; echo after", 1, "", "zsh:1: read-only variable: r\n"),
    ("trap 'echo bye $?' EXIT; print 'echo ${(X)y@}; echo src' > src; . ./src; echo after $?", 0, "after 126\nbye 0\n", "./src:1: bad substitution\n"),
    ("trap 'echo ${(X)y@}; echo t' EXIT; exit 3", 3, "", "zsh:1: bad substitution\n"),
    ("f() { trap 'echo ${(X)y@}; echo t' EXIT; echo last; }; f; echo after $?", 0, "last\nafter 1\n", "zsh:1: bad substitution\n"),
    ("trap 'trap \"echo two\" EXIT; echo one' EXIT; echo ${(X)y@}", 1, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; print 'echo \"' > src; . ./src; echo after $?", 0, "after 126\nbye 0\n", "./src:2: unmatched \"\n"),
    ("trap 'echo bye $?' EXIT; f() { f; }; FUNCNEST=5; f; echo after", 1, "", "f: maximum nested function level reached; increase FUNCNEST?\n"),
    ("trap 'echo bye $?' EXIT; [[ a = ${(X)y@} ]]; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; for x in ${(X)y@}; do :; done; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; : > ${(X)y@}; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; if true; then echo ${(X)y@}; fi; echo after", 1, "", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; set -o nosuch; echo after $?", 1, "", "zsh:set:1: no such option: nosuch\n"),
    ("trap 'echo bye $?' EXIT; set -u; : $x; echo after $?", 1, "", "zsh:1: x: parameter not set\n"),
    ("trap 'echo bye $?' EXIT; f() { setopt errexit; false; echo in; }; f; echo after $?", 1, "", ""),
    ("trap 'echo bye $?' EXIT; f() { false; echo in; }; setopt errexit; f; echo after $?", 1, "", ""),
    ("trap 'echo bye $?' EXIT; f() { g; echo in; }; g() { trap 'echo gbye $?' EXIT; false; }; setopt errexit; f; echo after $?", 1, "gbye 1\n", ""),
    ("f() { trap 'echo fbye $?' EXIT; g; echo in; }; g() { false; }; setopt errexit; f; echo after $?", 1, "", ""),
    ("f() { trap 'echo fbye $?' EXIT; g; echo in; }; g() { trap 'echo gbye $?' EXIT; false; }; trap 'echo bye' EXIT; setopt errexit; f; echo after $?", 1, "gbye 1\n", ""),
    ("f() { trap 'echo fbye $?' EXIT; echo ${x?no}; }; trap 'echo bye $?' EXIT; f; echo after $?", 1, "fbye 1\n", "f: x: no\n"),
    ("f() { trap 'echo fbye $?' EXIT; g; }; g() { echo ${x?no}; }; trap 'echo bye $?' EXIT; f; echo after $?", 1, "", "g: x: no\n"),
    ("f() { trap 'echo fbye $?' EXIT; exec nosuch; }; trap 'echo bye $?' EXIT; f; echo after $?", 127, "", "f: command not found: nosuch\n"),
    ("trap 'echo bye $?' EXIT; { exec nosuch; } always { echo al; exit 3; }", 127, "", "zsh:1: command not found: nosuch\n"),
    ("trap 'echo bye $?' EXIT; f() { trap 'echo ${(X)y@}' EXIT; echo ok; }; f; echo after $?", 0, "ok\nafter 1\nbye 0\n", "zsh:1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; f() { trap 'set -A 1a; echo t' EXIT; false; }; f; echo after $?", 0, "after 1\nbye 0\n", "zsh:1: not an identifier: 1a\n"),
    ("trap 'set -A 1a; echo t' EXIT; exit 3", 3, "", "zsh:1: not an identifier: 1a\n"),
    ("trap 'set -A 1a; echo t' EXIT; false", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("trap 'return 7' EXIT; exit 3", 7, "", ""),
    ("setopt posixtraps; trap 'echo bye $?' EXIT; f() { exec nosuch; }; f; echo after $?", 127, "", "f: command not found: nosuch\n"),
    ("f() { (trap 'echo sbye $?' EXIT; setopt errexit; false; echo in); echo in $?; }; f; echo after $?", 0, "sbye 1\nin 1\nafter 0\n", ""),
    ("f() { (trap 'echo sbye $?' EXIT; echo ${(X)y@}; echo in); echo in $?; }; f; echo after $?", 0, "in 1\nafter 0\n", "f: bad substitution\n"),
    ("f() { trap 'echo ${(X)y@}' EXIT; true; }; f; echo after $?", 0, "after 1\n", "zsh:1: bad substitution\n"),
    ("f() { trap 'set -A 1a' EXIT; true; }; f; echo after $?", 0, "after 1\n", "zsh:1: not an identifier: 1a\n"),
    ("f() { trap 'set -A 1a' EXIT; return 5; }; f; echo after $?", 0, "after 1\n", "zsh:1: not an identifier: 1a\n"),
    ("trap 'set -A 1a; echo t' EXIT; true", 1, "", "zsh:1: not an identifier: 1a\n"),
    ("f() { TRAPEXIT() { echo ${(X)y@}; echo t; }; true; }; f; echo after $?", 0, "after 1\n", "TRAPEXIT: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; () { false; }; echo after $?", 0, "after 1\nbye 0\n", ""),
    ("trap 'echo bye $?' EXIT; setopt errexit; () { false; }; echo after $?", 1, "", ""),
    ("trap 'echo bye $?' EXIT; setopt errexit; f() { { false; } always { echo al; }; }; f; echo after $?", 1, "", ""),
    ("trap 'echo bye $?' EXIT; setopt errexit; f() { { false; } always { exit 5; }; }; f; echo after $?", 1, "", ""),
    ("trap 'echo bye $?' EXIT; setopt errexit; x=$(false); echo after $?", 1, "bye 1\n", ""),
    ("trap 'echo bye $?' EXIT; trap 'echo zerr' ZERR; setopt errexit; f() { false; }; f; echo after $?", 1, "zerr\n", ""),
    ("trap 'echo bye $?' EXIT; f() { logout; }; f; echo after $?", 1, "", "f:logout: not login shell\n"),
    ("trap 'echo bye $?' EXIT; setopt nounset; f() { trap 'echo fbye $?' EXIT; echo $x; }; f; echo after $?", 1, "", "f: x: parameter not set\n"),
    ("trap 'echo bye $?' EXIT; f() { trap 'echo fbye $?' EXIT; FUNCNEST=3; g; }; g() { g; }; f; echo after $?", 1, "", "g: maximum nested function level reached; increase FUNCNEST?\n"),
    ("trap 'echo bye $?' EXIT; f() { trap 'echo fbye $?' EXIT; { echo ${(X)y@}; } always { TRY_BLOCK_ERROR=0; }; echo in; }; f; echo after $?", 0, "in\nfbye 0\nafter 0\nbye 0\n", "f: bad substitution\n"),
    ("trap 'echo bye $?' EXIT; f() { trap 'echo fbye $?' EXIT; eval 'g'; echo in $?; }; g() { trap 'echo gbye $?' EXIT; echo ${(X)y@}; }; f; echo after $?", 0, "in 1\nfbye 0\nafter 0\nbye 0\n", "g: bad substitution\n"),
];

/// The same in a script file named `s`.
#[rustfmt::skip]
const FILES: &[Case] = &[
    (":\nset -A 1a\necho after $?", 1, "", "s:2: not an identifier: 1a\n"),
    (":\nset -A 1a x y\necho after $?", 1, "", "s:2: not an identifier: 1a\n"),
    (":\nset -A a-b x\necho after $?", 1, "", "s:2: not an identifier: a-b\n"),
    (":\nset +A 1a x\necho after $?", 1, "", "s:2: not an identifier: 1a\n"),
    (":\ntypeset -A h; h=(a 1 b)\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h; set -A h a\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h; set -A h a 1 b\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h=(a)\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h=(a 1 b)\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\nlocal -A h=(a)\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h; typeset h=(a)\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\ntypeset y+=2\necho after $?", 1, "", "s:typeset:2: not valid in this context: y+\n"),
    (":\ny=1; typeset y+=2\necho after $?", 1, "", "s:typeset:2: not valid in this context: y+\n"),
    (":\ntypeset -i y+=2\necho after $?", 1, "", "s:typeset:2: not valid in this context: y+\n"),
    (":\ntypeset -T P p=2\necho after $?", 0, "after 1\n", "s:typeset:2: second argument of tie must be array: p\n"),
    (":\ntypeset -T P p : x\necho after $?", 0, "after 1\n", "s:typeset:2: too many arguments for -T\n"),
    (":\ntypeset -T P=1 P\necho after $?", 1, "", "s:typeset:2: can't tie a variable to itself: P\n"),
    (":\ntypeset 1a=2\necho after $?", 1, "", "s:typeset:2: not an identifier: 1a\n"),
    (":\ntypeset a-b=2\necho after $?", 1, "", "s:typeset:2: not valid in this context: a-b\n"),
    (":\nreadonly a-b\necho after $?", 1, "", "s:readonly:2: not valid in this context: a-b\n"),
    (":\ntypeset \"x[1\"=2\necho after $?", 1, "", "s:2: not an identifier: x[1\n"),
    (":\na-b=(1)\necho after $?", 1, "", "s:2: unknown file attribute: 1\n"),
    (":\ntypeset -A h; read -A h <<< a\necho after $?", 1, "", "s:2: bad set of key/value pairs for associative array\n"),
    (":\nx=1; x[1]=(1 2)\necho after $?", 1, "", "s:2: x: attempt to assign array value to non-array\n"),
    (":\ntypeset y+=(1)\necho after $?", 1, "", "s:typeset:2: not valid in this context: y+\n"),
    ("a=(1 2)\nread 'a[0]' <<<v\necho after $?", 1, "", "s:2: a: assignment to invalid subscript range\n"),
    ("readonly OPTARG\ngetopts a: x -a v\necho after $?", 0, "after 0\n", ""),
    ("setopt extendedglob\nreadonly match\n[[ abc = (#b)(a)* ]]\necho after $?", 1, "", "s:3: read-only variable: match\n"),
    ("trap 'echo bye $?' EXIT\necho ${(X)y@}\necho after", 1, "bye 1\n", "s:2: bad substitution\n"),
    ("trap 'echo bye $?' EXIT\nset -A 1a\necho after", 1, "bye 1\n", "s:2: not an identifier: 1a\n"),
    ("trap 'echo bye $?' EXIT; f() { setopt errexit; false; echo in; }\nf; echo after $?", 1, "", ""),
    ("f() { trap 'echo fbye $?' EXIT; echo ${(X)y@}; }\ntrap 'echo bye $?' EXIT\nf; echo after $?", 1, "bye 1\n", "f: bad substitution\n"),
    ("f() { trap 'echo fbye $?' EXIT; setopt errexit; false; }\ntrap 'echo bye $?' EXIT\nf; echo after $?", 1, "fbye 1\n", ""),
    ("trap 'echo bye $?' EXIT\nexec nosuch\necho after", 127, "", "s:2: command not found: nosuch\n"),
    ("trap 'echo bye $?' EXIT\neval 'echo ${(X)y@}'\necho after $?", 0, "after 1\nbye 0\n", "(eval):1: bad substitution\n"),
    ("trap 'echo bye $?' EXIT\ntypeset -A h=(a)\necho after $?", 1, "bye 1\n", "s:2: bad set of key/value pairs for associative array\n"),
    ("echo a; f() {\necho b", 1, "", "s:2: parse error near `b'\n"),
];

/// Scripts read from standard input, whose messages name no line.
#[rustfmt::skip]
const STDIN: &[Case] = &[
    (":\nset -A 1a; echo same $?\necho after $?", 1, "", "zsh: not an identifier: 1a\n"),
    (":\nset -A 1a x y; echo same $?\necho after $?", 1, "", "zsh: not an identifier: 1a\n"),
    (":\nset -A a-b x; echo same $?\necho after $?", 1, "", "zsh: not an identifier: a-b\n"),
    (":\nset +A 1a x; echo same $?\necho after $?", 1, "", "zsh: not an identifier: 1a\n"),
    (":\ntypeset -A h; h=(a); echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h; set -A h a; echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h; set -A h a 1 b; echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h=(a); echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h=(a 1 b); echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\nlocal -A h=(a); echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h; typeset h=(a); echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\ntypeset y+=2; echo same $?\necho after $?", 1, "", "typeset: not valid in this context: y+\n"),
    (":\ny=1; typeset y+=2; echo same $?\necho after $?", 1, "", "typeset: not valid in this context: y+\n"),
    (":\ntypeset -i y+=2; echo same $?\necho after $?", 1, "", "typeset: not valid in this context: y+\n"),
    (":\ntypeset -T P p=2; echo same $?\necho after $?", 0, "same 1\nafter 0\n", "typeset: second argument of tie must be array: p\n"),
    (":\ntypeset -T P; echo same $?\necho after $?", 0, "same 1\nafter 0\n", "typeset: -T requires names of scalar and array\n"),
    (":\ntypeset -T P p : x; echo same $?\necho after $?", 0, "same 1\nafter 0\n", "typeset: too many arguments for -T\n"),
    (":\ntypeset -T P=1 P; echo same $?\necho after $?", 1, "", "typeset: can't tie a variable to itself: P\n"),
    (":\ntypeset -T P 1a; echo same $?\necho after $?", 1, "", "typeset: not an identifier: 1a\n"),
    (":\ntypeset a-b=2; echo same $?\necho after $?", 1, "", "typeset: not valid in this context: a-b\n"),
    (":\ninteger 1a; echo same $?\necho after $?", 1, "", "integer: not an identifier: 1a\n"),
    (":\nreadonly a-b; echo same $?\necho after $?", 1, "", "readonly: not valid in this context: a-b\n"),
    (":\ntypeset -a y=1; echo same $?\necho after $?", 1, "", "typeset: y: inconsistent type for assignment\n"),
    (":\ntypeset -A y=1; echo same $?\necho after $?", 1, "", "typeset: y: inconsistent type for assignment\n"),
    (":\ntypeset \"x[1\"=2; echo same $?\necho after $?", 1, "", "zsh: not an identifier: x[1\n"),
    (":\ntypeset -A h; read -A h <<< a; echo same $?\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    (":\ntypeset -A h; h=(a 1); h[a]=(1 2); echo same $?\necho after $?", 1, "", "zsh: h: attempt to set slice of associative array\n"),
    (":\ntypeset y+=(1); echo same $?\necho after $?", 1, "", "typeset: not valid in this context: y+\n"),
    (":\ntypeset -T P p; typeset -T P q; echo same $?\necho after $?", 0, "same 1\nafter 0\n", "typeset: can't tie already tied scalar: P\n"),
    ("a=(1 2)\nread 'a[0]' <<<v\necho after $?", 1, "", "zsh: a: assignment to invalid subscript range\n"),
    ("readonly OPTARG\ngetopts a: x -a v\necho after $?", 0, "after 0\n", ""),
    ("a=(1 2)\nread 'a[0]'\nv\necho after $?", 1, "", "zsh: a: assignment to invalid subscript range\n"),
    ("logout\necho after $?", 1, "", "logout: not login shell\n"),
    ("f() { logout }; f\necho after $?", 1, "", "f:logout: not login shell\n"),
    ("f() { eval logout }; f; echo same $?\necho after $?", 0, "same 1\nafter 0\n", "(eval):logout:1: not login shell\n"),
    ("eval logout; echo same $?\necho after $?", 0, "same 1\nafter 0\n", "logout: not login shell\n"),
    ("(logout; echo in); echo after $?", 0, "after 1\n", "logout: not login shell\n"),
    ("trap 'echo bye $?' EXIT\necho ${(X)y@}\necho after", 1, "bye 1\n", "zsh: bad substitution\n"),
    ("trap 'echo bye $?' EXIT\nset -A 1a\necho after", 1, "bye 1\n", "zsh: not an identifier: 1a\n"),
    ("trap 'echo bye $?' EXIT\nif true; then", 1, "bye 1\n", "zsh: parse error near `then'\n"),
    ("f() { trap 'echo bye $?' EXIT\necho ${(X)y@}\necho after }\nf\necho x", 1, "", "f:1: bad substitution\n"),
    ("nosuch; echo $?\n\nnosuch2 a", 127, "127\n", "zsh: command not found: nosuch\nzsh: command not found: nosuch2\n"),
    ("(( 1 / 0 )); echo $?\n(( 1 + )); echo $?", 0, "2\n2\n", "zsh: division by zero\nzsh: bad math expression: operand expected at end of string\n"),
    ("eval 'nosuch'; eval 'let 1/0'; eval '((1/0))'; echo $?", 0, "2\n", "zsh: command not found: nosuch\nzsh: division by zero\nzsh: division by zero\n"),
    ("f() {\nnosuch\nlet 1/0\n(( 1/0 )) }\n\nf; echo $?", 0, "2\n", "f:1: command not found: nosuch\nf:2: division by zero\nf:3: division by zero\n"),
    ("echo ${x?no}\necho after", 1, "", "zsh: x: no\n"),
    ("alias -x; unalias nosuch; unfunction nosuch; hash -x; echo $?", 0, "1\n", "alias: bad option: -x\nunalias: no such hash table element: nosuch\nunfunction: no such hash table element: nosuch\nhash: bad option: -x\n"),
    ("printf '%d' x; echo; print -u9 x; echo $?", 0, "0\n1\n", "print: bad file number: 9\n"),
    ("getopts; getopts a; echo $?; autoload -Q; nosuchauto() { autoload -X }; echo $?", 0, "1\n0\n", "getopts: not enough arguments\ngetopts: not enough arguments\nautoload: bad option: -Q\n"),
    ("exec nosuch", 127, "", "zsh: command not found: nosuch\n"),
    ("command nosuch; builtin nosuch; echo $?; noglob nosuch", 127, "1\n", "zsh: command not found: nosuch\nzsh: no such builtin: nosuch\nzsh: command not found: nosuch\n"),
    ("for x in a; do nosuch; done; while nosuch; do :; done; if nosuch; then :; fi", 0, "", "zsh: command not found: nosuch\nzsh: command not found: nosuch\nzsh: command not found: nosuch\n"),
    ("trap 'nosuch; let 1/0' EXIT; true", 0, "", "zsh: command not found: nosuch\nzsh: division by zero\n"),
    ("f() { trap 'nosuch; let 1/0' EXIT; true }; f", 0, "", "zsh: command not found: nosuch\nzsh: division by zero\n"),
    ("typeset -A h; h=(a)\necho after $?", 1, "", "zsh: bad set of key/value pairs for associative array\n"),
    ("set -A 1a\necho after $?", 1, "", "zsh: not an identifier: 1a\n"),
    ("echo `nosuch`; echo =nosuch\necho after", 1, "\n", "zsh: command not found: nosuch\nzsh: nosuch not found\n"),
    ("disable nosuch; enable nosuch; echo $?; whence -x; which; type; echo $?", 0, "1\n1\n", "disable: no such hash table element: nosuch\nenable: no such hash table element: nosuch\nwhence: argument expected: -x\n"),
    ("sched x; zstyle -x; zformat; echo $?; local x; private y", 0, "1\n", "sched: not enough arguments\nzstyle: invalid option: -x\nzformat: not enough arguments\n"),
    ("setopt err_exit; nosuch; echo no", 127, "", "zsh: command not found: nosuch\n"),
    ("float f=x+; integer i=1/0\necho after", 1, "", "zsh: bad math expression: operand expected at end of string\n"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Descriptors, Interactive, platform, run, runtime_from_environment};
    use std::{
        io::{Read, Seek, Write},
        sync::Arc,
    };

    fn read(fds: &Descriptors, fd: i32) -> String {
        let mut file = platform::file(fds, fd).unwrap();
        file.rewind().unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn evaluate(script: &str, input: Input) -> (i32, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let name = if input == Input::File { "s" } else { "zsh" };
        let fds: Descriptors = (0..3)
            .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
            .collect();
        let status = if input == Input::Stdin {
            let mut stdin = platform::file(&fds, 0).unwrap();
            stdin.write_all(script.as_bytes()).unwrap();
            stdin.rewind().unwrap();
            let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
            for option in [opt!("interactive"), opt!("hashdirs")] {
                session.shell.options.remove_id(option);
            }
            session.read_script_input().unwrap();
            session.close().unwrap()
        } else {
            let mut env = platform::Environment::default();
            env.set("ZETA_NO_CACHE", "1".as_ref());
            env.set("TERM", "xterm".as_ref());
            let mut state = runtime_from_environment(name, dir.path().to_owned(), &[], env);
            if input == Input::File {
                let status = crate::session::run_script(script, name, &mut state, fds.clone());
                return (status, read(&fds, 1), read(&fds, 2));
            }
            let ast = match zeta_parse::parse(script) {
                Ok(ast) => ast,
                Err(error) => {
                    let line = script[..error.offset].matches('\n').count() + 1;
                    let message = format!("{name}:{line}: {}\n", error.message);
                    return (1, String::new(), message);
                }
            };
            run(&ast, script, name, &mut state, fds.clone()).last
        };
        (status, read(&fds, 1), read(&fds, 2))
    }

    fn check(cases: &[Case], input: Input) {
        let found = differences(cases, |script| evaluate(script, input));
        assert!(
            found.is_empty(),
            "{}/{} differed\n{}",
            found.len(),
            cases.len(),
            found.join("\n")
        );
    }

    #[test]
    fn quotes_and_errors_in_subscripts() {
        check(SUBSCRIPTS, Input::String);
    }

    #[test]
    fn replacements_and_defaults_with_parameters() {
        check(MODIFIERS, Input::String);
    }

    #[test]
    fn messages_of_expressions_and_directories_as_scripts() {
        check(ARITHMETIC, Input::String);
    }

    #[test]
    fn assignments_that_end_the_list() {
        check(ASSIGNMENTS, Input::String);
    }

    #[test]
    fn results_that_cannot_be_stored() {
        check(READ_ONLY_RESULTS, Input::String);
    }

    #[test]
    fn exit_traps_after_an_error() {
        check(EXIT_TRAPS, Input::String);
    }

    #[test]
    fn scripts_from_a_file() {
        check(FILES, Input::File);
    }

    #[test]
    fn scripts_from_standard_input() {
        check(STDIN, Input::Stdin);
    }
}
