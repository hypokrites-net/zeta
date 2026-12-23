//! `.`, `source` and startup files with compiled files beside them. The
//! outcomes are those of zsh 5.9.3, with its `no such file or directory`
//! written as the system writes it and `toplevel` for its `cmdarg`.
use crate::tests::eval_at;
use std::{
    fs::{self, File},
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

/// Files, how they are prepared, the ones the script finds (the oldest first),
/// the script, and its status, output and errors.
type Case = (
    &'static [(&'static str, &'static str)],
    &'static str,
    &'static str,
    &'static str,
    i32,
    &'static str,
    &'static str,
);

fn write(root: &Path, name: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn set_age(path: &Path, seconds: u64) {
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000 + seconds))
        .unwrap();
}

fn prepare(root: &Path, commands: &str) {
    for command in commands.split("; ").filter(|c| !c.is_empty()) {
        if let Some(names) = command.strip_prefix("mv ") {
            let (from, to) = names.split_once(' ').unwrap();
            fs::rename(root.join(from), root.join(to)).unwrap();
        } else {
            let (status, _, err) = eval_at(command, root);
            assert_eq!((status.last, err.as_str()), (0, ""), "{command}");
        }
    }
}

#[test]
fn sourcing_prefers_the_newer_of_file_and_wordcode() {
    let mut differences = Vec::new();
    for &(files, commands, kept, script, status, out, err) in CASES {
        let (made, used) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for (name, text) in files {
            write(made.path(), name, text);
        }
        prepare(made.path(), commands);
        for (age, name) in kept.split(' ').enumerate() {
            if let Some(directory) = name.strip_suffix('/') {
                fs::create_dir(used.path().join(directory)).unwrap();
                continue;
            }
            write(used.path(), name, fs::read(made.path().join(name)).unwrap());
            set_age(&used.path().join(name), 10 * age as u64);
        }
        let (actual, stdout, stderr) = eval_at(script, used.path());
        if (actual.last, stdout.as_str(), stderr.as_str()) != (status, out, err) {
            differences.push(format!(
                "{files:?} {commands}: {kept}\n  {script}\n  expected {status} {out:?} {err:?}\n       got {} {stdout:?} {stderr:?}",
                actual.last
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[cfg(unix)]
#[test]
fn a_dump_file_that_cannot_be_read_is_not_there() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "f", "echo hi\n");
    prepare(dir.path(), "zcompile f; mv f g");
    let dump = dir.path().join("f.zwc");
    fs::set_permissions(&dump, fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(&dump).is_ok() {
        return; // root reads everything
    }
    let (status, out, err) = eval_at(". ./f", dir.path());
    let missing = "zsh:.:1: No such file or directory: ./f\n";
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (127, "", missing)
    );
}

/// The dump file is zsh 5.9.3's own.
#[test]
fn wordcode_of_zsh_runs_as_its_source_does() {
    let zsh = include_bytes!("data/every_command.zwc");
    let run = |name: &str, bytes: &[u8]| {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(name), bytes).unwrap();
        let (status, out, err) = eval_at(". ./every; print $?", dir.path());
        (status.last, out.replace("every.zwc\n", "every\n"), err)
    };
    let source = run("every", EVERY_COMMAND.as_bytes());
    assert_eq!(source.1, EVERY_OUTPUT.replacen("filecode", "file", 1));
    assert_eq!(source.2, EVERY_ERRORS);
    let compiled = run("every.zwc", zsh);
    assert_eq!(compiled.1, EVERY_OUTPUT);
    assert_eq!(compiled.2, EVERY_ERRORS);
}

/// Reuse both kinds of document from the release dump as a function
/// body. Listing the definition must preserve the delimiter and quoting.
#[test]
fn compiled_documents_list_like_source() {
    let mut dump = std::io::Cursor::new(include_bytes!("data/every_command.zwc").as_slice());
    let digest = crate::zwc::read_directory(&mut dump).ok().unwrap();
    let program = digest.entries[0]
        .program(&mut dump, digest.base, u32::from_le_bytes)
        .ok()
        .unwrap();
    let decoded = String::from_utf8(program.decode(false).unwrap()).unwrap();
    for script in [EVERY_COMMAND, &decoded] {
        let start = script.find("while read -r i").unwrap();
        let end = script.find("read -r i <<<").unwrap();
        let body = &script[start..end];
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            &format!("zmodload zsh/parameter\nf() {{\n{body}\n}}\nprint -r -- \"$functions[f]\""),
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert!(
            out.contains("<<X\nhere $c $((1 + 1)) \\$no \"q\"\nX"),
            "{out}"
        );
        assert!(out.contains("<<\\X"), "{out}");
        assert!(out.contains("raw $c `x`\nX"), "{out}");
    }
}

/// Any word of the code may be anything. Each change must end in a refusal or
/// in text of bounded size, and never in a panic.
#[test]
fn changed_wordcode_of_zsh_is_refused_or_bounded() {
    let zsh = include_bytes!("data/every_command.zwc");
    let mut file = std::io::Cursor::new(&zsh[..]);
    let digest = crate::zwc::read_directory(&mut file).ok().unwrap();
    let program = || {
        digest.entries[0]
            .program(
                &mut std::io::Cursor::new(&zsh[..]),
                digest.base,
                u32::from_le_bytes,
            )
            .ok()
            .unwrap()
    };
    assert!(program().decode(false).is_some());
    let mut refused = 0;
    let words = program().code.len();
    for at in 0..words {
        for change in [1, 1 << 5, 1 << 8, 1 << 11, 1 << 31, u32::MAX] {
            let mut changed = program();
            changed.code[at] ^= change;
            match changed.decode(false) {
                Some(text) => assert!(text.len() <= 1 << 21, "{at} {change:#x}"),
                None => refused += 1,
            }
        }
    }
    assert!(refused > words, "{refused} of {words}");
}

#[rustfmt::skip]
const CASES: &[Case] = &[
    (&[("f", "echo hi $*\n")], "zcompile f", "f.zwc",
        ". ./f 1 2",
        0, "hi 1 2\n", ""),
    (&[("f", "echo hi $*\n")], "zcompile f", "f.zwc",
        "source ./f; source $PWD/f 4",
        0, "hi\nhi 4\n", ""),
    (&[("f", "echo hi $*\n")], "zcompile f", "f.zwc",
        ". f; echo $?; source f",
        127, "127\n", "zsh:.:1: No such file or directory: f\nzsh:source:1: No such file or directory: f\n"),
    (&[("f", "echo hi $*\n")], "zcompile f", "f.zwc",
        "path=(.); . f; echo $?; source f; setopt pathdirs; . f",
        127, "127\n", "zsh:.:1: No such file or directory: f\nzsh:source:1: No such file or directory: f\nzsh:.:1: No such file or directory: f\n"),
    (&[("f", "echo hi $*\n")], "zcompile f", "f.zwc",
        "path=(..); setopt pathdirs; . ./f a; source ./f b",
        0, "hi a\nhi b\n", ""),
    (&[("d/a", "echo A $0 $*\n")], "zcompile d/a", "d/a.zwc",
        ". d/a; echo $?; cd d; . ./a x; . a",
        127, "A d/a\n0\nA ./a x\n", "zsh:.:1: No such file or directory: a\n"),
    (&[("d/a", "echo A\n")], "zcompile d/a", "d/a.zwc",
        "path=(.); setopt pathdirs; . d/a; source d/a",
        0, "A\nA\n", ""),
    (&[("f", "echo old\n"), ("g", "echo new\n")], "zcompile f; mv g f", "f.zwc f",
        "source f; . ./f; path=(.); . f",
        0, "new\nnew\nnew\n", ""),
    (&[("f", "echo old\n"), ("g", "echo new\n")], "zcompile f; mv g f", "f f.zwc",
        "source f; . ./f; path=(.); . f",
        0, "old\nold\nold\n", ""),
    (&[("d/f", "echo old\n"), ("g", "echo new\n")], "zcompile d/f; mv g d/f", "d/f d/f.zwc",
        "path=(d); . f; source f; path=(.); . d/f; setopt pathdirs; . d/f",
        0, "old\nold\nold\nold\n", ""),
    (&[("d/f", "echo old\n"), ("g", "echo new\n")], "zcompile d/f; mv g d/f", "d/f.zwc d/f",
        "path=(d); . f; source f; path=(.); . d/f",
        0, "new\nnew\nnew\n", ""),
    (&[("a", "echo A\n"), ("b", "echo B\n")], "zcompile a.zwc b a", "a.zwc",
        ". ./a; . ./b; echo $?",
        0, "A\n127\n", "zsh:.:1: No such file or directory: ./b\n"),
    (&[("a", "echo A\n"), ("b", "echo B\n")], "zcompile all a b", "all.zwc",
        ". ./a; echo $?; . ./all; echo $?",
        0, "127\n127\n", "zsh:.:1: No such file or directory: ./a\nzsh:.:1: No such file or directory: ./all\n"),
    (&[("a", "echo A\n"), ("b", "echo B\n")], "zcompile b.zwc a", "b b.zwc",
        ". ./b; source b",
        0, "B\nB\n", ""),
    (&[("a", "echo A\n"), ("b", "echo B\n")], "zcompile b.zwc a", "b.zwc",
        ". ./b; echo $?",
        0, "127\n", "zsh:.:1: No such file or directory: ./b\n"),
    (&[("d/a", "echo A\n")], "zcompile d.zwc d/a", "d.zwc d/",
        ". d/a; echo $?",
        0, "127\n", "zsh:.:1: No such file or directory: d/a\n"),
    (&[("d/a", "echo A\n"), ("e", "echo plain\n")], "zcompile d.zwc d/a; mv e d/a", "d/a d.zwc",
        ". d/a; path=(d); . a",
        0, "plain\nplain\n", ""),
    (&[("f", "return 3\necho no\n"), ("g", "exit 4\n")], "zcompile f; zcompile g", "f.zwc g.zwc",
        ". ./f; echo $?; . ./g; echo no",
        4, "3\n", ""),
    (&[("f", "nosuch1\n\nfalse || nosuch2\necho $LINENO\n")], "zcompile f", "f.zwc",
        ". ./f",
        0, "4\n", "./f:1: command not found: nosuch1\n./f:3: command not found: nosuch2\n"),
    (&[("f", "f() { nosuch\n\nnosuch; echo $LINENO }\nf\n")], "zcompile f", "f.zwc",
        ". ./f; which f",
        0, "2\nf () {\n\tnosuch\n\tnosuch\n\techo $LINENO\n}\n", "f: command not found: nosuch\nf:2: command not found: nosuch\n"),
    (&[("f", "echo $ZSH_EVAL_CONTEXT $0; eval 'echo $ZSH_EVAL_CONTEXT'\n")], "zcompile f", "f f.zwc",
        ". ./f; h() { source ./f }; h",
        0, "toplevel:filecode ./f\ntoplevel:filecode:eval\ntoplevel:shfunc:filecode ./f\ntoplevel:shfunc:filecode:eval\n", ""),
    (&[("f", "echo $ZSH_EVAL_CONTEXT\n")], "", "f",
        ". ./f",
        0, "toplevel:file\n", ""),
    (&[("f", "echo ${(%):-%N:%i:%x:%I} $funcfiletrace $funcsourcetrace $functrace\n")], "zcompile f", "f.zwc",
        ". ./f; k() { . ./f }; k",
        0, "./f:1:./f:1 zsh:1 ./f:0 zsh:1\n./f:1:./f:1 zsh:1 zsh:1 ./f:0 zsh:1 k:0 zsh:1\n", ""),
    (&[("f", "echo $#: $*; set -- x; shift\n")], "zcompile f", "f.zwc",
        "set -- a b; . ./f; echo $*; . ./f c; echo $#",
        0, "2: a b\n\n1: c\n0\n", ""),
    (&[("f", "setopt xtrace\necho hi\n\necho ho\nunsetopt xtrace\n")], "zcompile f", "f.zwc",
        ". ./f",
        0, "hi\nho\n", "+./f:2> echo hi\n+./f:4> echo ho\n+./f:5> unsetopt xtrace\n"),
    (&[("f", "")], "zcompile f", "f.zwc",
        "false; . ./f; echo $?",
        0, "0\n", ""),
    (&[("f", "# nothing\n")], "zcompile f", "f.zwc",
        "false; . ./f; echo $?",
        0, "0\n", ""),
    (&[("f", "alias foo='echo aliased'\nfoo\n")], "", "f",
        ". ./f",
        0, "aliased\n", ""),
    (&[("f", "alias foo='echo aliased'\nfoo\n")], "zcompile f", "f.zwc",
        ". ./f; . ./f",
        127, "", "./f:2: command not found: foo\n./f:2: command not found: foo\n"),
    (&[("f", "echo hi\n")], "zcompile -U f", "f.zwc",
        "alias echo='print no'; . ./f",
        0, "hi\n", ""),
    (&[("f", "echo a; echo *none*; echo b\necho c\n")], "", "f",
        ". ./f; echo $?; g() { . ./f; echo g $? }; g; echo $?",
        0, "a\n126\na\ng 126\n0\n", "./f:1: no matches found: *none*\n./f:1: no matches found: *none*\n"),
    (&[("f", "echo a; echo *none*; echo b\necho c\n")], "zcompile f", "f.zwc",
        ". ./f; echo $?; g() { . ./f; echo g $? }; g; echo $?",
        0, "a\n126\na\ng 126\n0\n", "./f:1: no matches found: *none*\n./f:1: no matches found: *none*\n"),
    (&[("f", "echo $(( 1 + ))\necho c\n")], "zcompile f", "f f.zwc",
        ". ./f; echo $?; { . ./f } always { echo $TRY_BLOCK_ERROR }",
        126, "126\n0\n", "./f:1: bad math expression: operand expected at end of string\n./f:1: bad math expression: operand expected at end of string\n"),
    (&[("f", "r=2; echo b\n")], "", "f",
        "readonly r; . ./f; echo $?",
        0, "126\n", "./f:1: read-only variable: r\n"),
    (&[("f", "echo *none*\n")], "", "f",
        ". ./f || echo no; setopt errexit; . ./f; echo d",
        1, "no\n", "./f:1: no matches found: *none*\n./f:1: no matches found: *none*\n"),
    (&[("f", "echo ${x:?bad}\n")], "zcompile f", "f.zwc",
        ". ./f; echo $?",
        1, "", "./f:1: x: bad\n"),
    (&[("f", "setopt errexit; false; echo no\n")], "zcompile f", "f.zwc",
        ". ./f; echo $?",
        1, "", ""),
    (&[("f", "for i in 1 2; do echo $i; break; done\n")], "zcompile f", "f.zwc",
        "for j in 1 2; do . ./f; done",
        0, "1\n1\n", ""),
    (&[("f", "garbage\n")], "mv f f.zwc", "f.zwc",
        ". ./f; echo $?",
        0, "127\n", "zsh:.:1: No such file or directory: ./f\n"),
    (&[("f", "garbage\n"), ("g", "echo plain\n")], "mv f f.zwc; mv g f", "f f.zwc",
        ". ./f; echo $?; source f; path=(.); . f",
        0, "plain\n0\nplain\nplain\n", ""),
    (&[("e", ""), ("g", "echo plain\n")], "mv e f.zwc; mv g f", "f f.zwc",
        ". ./f",
        0, "plain\n", ""),
    (&[("f", "break; echo no\n")], "", "f",
        "for i in 1 2; do . ./f 2>/dev/null; echo $i $?; done",
        0, "1 126\n2 126\n", ""),
];

const EVERY_COMMAND: &str = r##"print -r -- top $LINENO $ZSH_EVAL_CONTEXT $0
a=(one 'two words' "$LINENO") b= c=x; a+=(\* \[c]) b+='it'\''s'
typeset -a t=(1 2); local u=3 w=$c; readonly q
print -rl -- $a $b $t $u $w "a\eb\\ \"q\" \$x" $'tab\t\'' \$x \" \\ '`' *(N) {1..3} $((1 + 2)) "$(print -r -- "in \"$c\"")" `print -r -- \`print b\``
print -r -- "${a[2]}" ${a[(r)t*]} "${(j:,:)a}" ${c/x/y z} ${none:-"d f"} "${none:-q}"
if (( ${#a} > 9 )); then
  print no
elif [[ $c == (y|z) && ! -n $c || $c = "x" ]]; then
  print elif $LINENO
else
  print else
fi
for i j in 1 2 3 4; do print $i$j $LINENO; done
for (( i = 0; i < 2; i++ )) do print $i; done
for i; do print never; done
select i in; do print never; done
while (( i-- > 1 )); do print while; done
until true; do print never; done
repeat 2 print again
case "$c d" in
  (y|z) print no;;
  x*) print one $LINENO;&
  a | b) print two;|
  (*' 'd) print three;;
  *) print four
esac
{ print try; false } always { print always $TRY_BLOCK_ERROR }
( print sub $LINENO; exit 3 ) || print status $?
! true && print no || print yes
f() {
  print f $1 $LINENO

  [[ -z $1 ]] || return 4
}
f arg; print $?
function g h { print $0 $LINENO }; g; h
() { print anon $* $LINENO } x "y z"
function { print plain }
while read -r i; do print "<$i>"; done <<X
here $c $((1 + 1)) \$no "q"
X
read -r i <<\X; print -r -- $i
raw $c `x`
X
read -r i <<< "string $c"; print $i
print out > out; print more >> out; print err >&2; { print both; print both >&2 } &>> out
while read i; do print $i; done < out
exec {fd}< out; read -u $fd i; print $i; exec {fd}<&-
print one two | while read i j; do print $j $LINENO; done
noglob print *
"print" quoted; \print backslash
[[ 3 -gt 2 && a < b && -d . ]] && print tests
nosuch-command; print $? $LINENO
print -r -- é ü\ x "ñ"
u() {
  a &&
    ! b
  time c | d; time
  time ! e
  coproc g; h & i &!
  j |& k
  ( l; m ) 2> o
  { n } always { o } > p
  print $$ "$$ a$" $'\\n' "\\" ${x:-\ y}
  (( 2 <= 3 && x[1] ))
  for (( x = 1; x < 2; x++ )); do q; done
  case $x in ("a b"|c\ d) r;; (|s) ;; p | q) ;; esac
  [[ ! ( -f a || b < c ) && $d -nt 'e f' ]]
  local a=(1 2) b= c
  x[1]=a x[$i]+=b
  exec {fd}>&- 3<&1 4<> q >| r >>| s &> t
}
functions f g u
return 5
"##;

const EVERY_OUTPUT: &str = r##"top 1 toplevel:filecode ./every
one
two words
2
*
[c]
it's
1
2
3
x
a\eb\ "q" $x
tab	'
$x
"
\
`
every
1
2
3
3
in "x"
b
two words two words one,two words,2,*,[c] y z d f q
elif 9
12 13
34 13
0
1
while
again
again
one 22
two
three
try
always 0
sub 28
status 3
yes
f arg 1
4
g 0
h 0
anon x y z 0
plain
<here x 2 $no "q">
raw $c `x`
string x
out
more
both
both
out
two 49
*
quoted
backslash
tests
127 53
é ü x ñ
f () {
	print f $1 $LINENO
	[[ -z $1 ]] || return 4
}
g () {
	print $0 $LINENO
}
u () {
	a && ! b
	time c | d
	time
	time ! e
	coproc g
	h &
	i &|
	j 2>&1 | k
	(
		l
		m
	) 2> o
	{
		n
	} always {
		o
	} > p
	print $$ "$$ a$" $'\\n' "\\" ${x:-\ y}
	(( 2 <= 3 && x[1] ))
	for ((x = 1; x < 2; x++ )) do
		q
	done
	case $x in
		("a b"|c\ d) r ;;
		(|s)  ;;
		(p | q)  ;;
	esac
	[[ ! ( -f a || b < c ) && $d -nt 'e f' ]]
	local a=(1 2) b= c 
	x[1]=a x[$i]+=b 
	exec {fd}>&- 3<&1 4<> q >| r >>| s &> t
}
5
"##;

const EVERY_ERRORS: &str = "err\n./every:53: command not found: nosuch-command\n";
