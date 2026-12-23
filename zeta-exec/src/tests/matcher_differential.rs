//! Each row contains the input (@ marks the cursor), completion function body,
//! match count, common text and optional probe, completed buffer with cursor,
//! and the list-choices output with column padding collapsed.
//! To check snapshots on Unix, compile this file with rustc --edition=2024
//! and run the resulting binary with ZETA_ORACLE_ZSH pointing to zsh 5.9.3.
//! Only the standalone checker starts processes.

#[cfg(test)]
#[test]
fn matcher_differential() {
    use super::super::editor::{Editor, Memory};
    use crate::{Descriptors, Interactive, Shared};
    use std::{fs, sync::Arc};

    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("base/dir")).unwrap();
    fs::write(dir.path().join("base/file"), "").unwrap();
    let mut failures = vec![];
    for (i, row) in CASES.trim_start().lines().enumerate() {
        let mut fields = row.splitn(3, '\t');
        let input = fields.next().unwrap();
        let body = fields.next().unwrap();
        let expected = fields.next().unwrap();
        let (left, right) = input.split_once('@').unwrap();
        let line = format!("{left}{right}");
        let mut actual = String::new();
        for widget in ["complete-word", "list-choices"] {
            let fds: Descriptors = (0..3)
                .map(|i| (i, Some(Arc::new(crate::tests::tempfile().unwrap()))))
                .collect();
            let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
            let sh = &mut session.shell;
            let setup = format!(
                r#"setopt completeinword
COLUMNS=80 LINES=24
_offer() {{
local probe=''
{body}
print -r -- "${{compstate[nmatches]}}:${{compstate[unambiguous]}}:$probe" >state
}}"#
            );
            assert_eq!(
                sh.evaluate(setup.as_bytes(), "test", &fds).unwrap(),
                0,
                "{row}"
            );
            sh.editor = Some(Shared::new(Editor::new(
                &line,
                "",
                1,
                Memory::default(),
                false,
                false,
            )));
            sh.editor.as_mut().unwrap().line.cursor = left.chars().count();
            fs::write(dir.path().join("state"), "missing").unwrap();
            sh.complete(widget, Some(b"_offer"), &fds).unwrap();
            let e = sh.editor.as_ref().unwrap();
            if widget == "complete-word" {
                let state = fs::read_to_string(dir.path().join("state")).unwrap();
                let mut buffer = e.line.text.clone();
                buffer.insert(e.line.cursor, '@');
                actual = format!(
                    "{}\t{}\t",
                    state.trim_end_matches('\n'),
                    buffer.iter().collect::<String>().replace('\t', "\\t")
                );
            } else {
                actual.push_str(
                    &e.listing
                        .lines()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                        .collect::<Vec<_>>()
                        .join(" / "),
                );
            }
        }
        actual.push('|');
        if actual != expected {
            failures.push(format!(
                "{} {input} {body} WANT {expected:?} GOT {actual:?}",
                i + 1
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differed\n{}",
        failures.len(),
        CASES.trim_start().lines().count(),
        failures.join("\n")
    );
}

#[cfg(not(test))]
fn main() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut checker=Command::new("python3").args(["-c",r###"
import os,pty,re,tempfile,sys,shlex,select,subprocess
rows=sys.stdin.read().strip().splitlines()
errors=0
zsh=os.environ['ZETA_ORACLE_ZSH']
assert subprocess.check_output([zsh,'--version']).startswith(b'zsh 5.9.3 ')
def run(text,body):
    line,_,tail=text.partition('@')
    cmd="""setopt completeinword; unsetopt listbeep beep; COLUMNS=80 LINES=24; PS1=''; PS2='';
_offer() { local probe=''
BODY
print -r -- "<state>${compstate[nmatches]}:${compstate[unambiguous]}:$probe</state>"
}
zle -C offer .complete-word _offer
zle -C show .list-choices _offer
_driver() {
BUFFER=LINE; CURSOR=POS
print -rn -- '<offer>'
zle offer
print -rn -- "<done>$BUFFER:$CURSOR</done>"
BUFFER=LINE; CURSOR=POS
print -rn -- '<show>'
zle show
print -rn -- '</show>'
BUFFER=exit
zle .accept-line
}
zle -N zle-line-init _driver
""".replace("LINE;",shlex.quote(line+tail)+";").replace("POS",str(len(line))).replace("BODY",body)
    with open('driver','w') as f: f.write(cmd)
    pid,fd=pty.fork()
    if pid==0:
        os.environ.update(TERM='dumb',LC_ALL='C.UTF-8')
        os.execv(zsh,[zsh,'-fi'])
    data=b''
    os.write(fd,b'source driver\n')
    try:
        while select.select([fd],[],[],2)[0]:
            data+=os.read(fd,8192)
            if len(data)>65536: break
    except OSError: pass
    os.close(fd)
    os.waitpid(pid,0)
    return data.decode(errors='replace')
with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    os.makedirs('base/dir')
    open('base/file','w').close()
    for line in rows:
        text,body=line.split('\t')[:2]
        data=run(text,body)
        try:
            state=re.search('<state>(.*?)</state>',data).group(1)
            buf,pos=re.search('<done>(.*):([0-9]+)</done>',data).groups()
            buf=buf.replace('\r','\t')
            pos=int(pos)
            listing=data.partition('</show>exit')[2].split('exit\x1b')[0].split('\x1b')[0]
            actual=('\t'.join([text,body,state,(buf[:pos]+'@'+buf[pos:]).replace('\t',r'\t'),' / '.join(' '.join(s.split()) for s in listing.splitlines() if s.strip())])+'|')
            if line!=actual:
                print('expected',repr(line),'found',repr(actual))
                errors+=1
        except Exception:
            errors+=1
            print('ERROR',text,body,repr(data[-500:]))
print(len(rows)-errors,'/',len(rows),'matched')
sys.exit(int(errors!=0))
"###]).stdin(Stdio::piped()).spawn().unwrap();
    checker
        .stdin
        .take()
        .unwrap()
        .write_all(CASES.as_bytes())
        .unwrap();
    assert!(checker.wait().unwrap().success());
}

const CASES: &str = r###"
demo fo@	compadd -M 'm:{[:lower:]}={[:upper:]}' -- FOO food Bar	2:fo:	demo fo@	FOO food|
demo fo@	compadd -M 'M:{[:lower:]}={[:upper:]}' -- FOO food Bar	2:fo:	demo fo@	foO food|
demo FO@	compadd -M 'm:{[:upper:]}={[:lower:]}' -- food	1:food:	demo food @	food|
demo Fo@	compadd -M 'M:{[:lower:][:upper:]}={[:upper:][:lower:]}' -- fOO	1:FoO:	demo FoO @	FoO|
demo aa@	compadd -M 'm:[[:lower:]]=[[:upper:]]' -- XYZ	1:XYZ:	demo XYZ @	XYZ|
demo ab@	compadd -M 'm:[a-c]=[A-Z]' -- XYZ	1:XYZ:	demo XYZ @	XYZ|
demo ab@	compadd -M 'M:[a-c]=[A-Z]' -- XYZ	1:abZ:	demo abZ @	abZ|
demo ab@	compadd -M 'm:{a-c}={X-Z}' -- XYZ XZ	1:XYZ:	demo XYZ @	XYZ|
demo az@	compadd -M 'm:{a-z}={A-B}' -- ABZ	0::	demo az@	|
demo ab@	compadd -M 'm:{a-c}={A-Z}' -- ABC	1:ABC:	demo ABC @	ABC|
demo a@	compadd -M 'm:{a-c}={1-3}' -- 1one 2two	1:1one:	demo 1one @	1one|
demo 1@	compadd -M 'm:{0-9}={a-j}' -- ball ace	1:ball:	demo ball @	ball|
demo ab@	compadd -M 'm:{abc}={bca}' -- bcde	1:bcde:	demo bcde @	bcde|
demo ab@	compadd -M 'm:{abc}={bca}' -- acde	1:acde:	demo acde @	acde|
demo ab@	compadd -M 'm:[!x]=[0-9]' -- 12xyz	1:12xyz:	demo 12xyz @	12xyz|
demo az@	compadd -M 'm:?=[0-9]' -- 42end	1:42end:	demo 42end @	42end|
demo ab@	compadd -M 'M:??=XY' -- XYZ	1:abZ:	demo abZ @	abZ|
demo ab@	compadd -M 'm:ab=xy' -- xyz	1:xyz:	demo xyz @	xyz|
demo ab@	compadd -M 'M:ab=xy' -- xyz	1:abz:	demo abz @	abz|
demo ab@	compadd -M 'm:ab=XYZ' -- XYZ123	1:XYZ123:	demo XYZ123 @	XYZ123|
demo abc@	compadd -M 'm:ab=X' -- Xcde	1:Xcde:	demo Xcde @	Xcde|
demo ab@	compadd -M 'm:ab=' -- foo	1:foo:	demo foo @	foo|
demo a_b@	compadd -M 'm:_=' -- abcd	1:abcd:	demo abcd @	abcd|
demo a_b@	compadd -M 'M:_=' -- abcd	1:a_bcd:	demo a_bcd @	a_bcd|
demo a__b@	compadd -M 'M:__=' -- abcd	1:a__bcd:	demo a__bcd @	a__bcd|
demo a-b@	compadd -M 'm:[_-]=' -- abcd	1:abcd:	demo abcd @	abcd|
demo a-b@	compadd -M 'M:[_-]=' -- abcd	1:a-bcd:	demo a-bcd @	a-bcd|
demo a-b@	compadd -M 'M:-=_' -- a_bc	1:a-bc:	demo a-bc @	a-bc|
demo a-b@	compadd -M 'm:-=_' -- a_bc	1:a_bc:	demo a_bc @	a_bc|
demo a-b@	compadd -M 'm:-=?' -- aXbc	1:aXbc:	demo aXbc @	aXbc|
demo a.b@	compadd -M 'm:\.=x' -- axbc	1:axbc:	demo axbc @	axbc|
demo ab@	compadd -M 'm:=_' -- a_bc	1:a_bc:	demo a_bc @	a_bc|
demo ab@	compadd -M 'M:=_' -- a_bc	1:abc:	demo abc @	abc|
demo ab@	compadd -M 'm:a=A M:a=A' -- Abc	1:Abc:	demo Abc @	Abc|
demo ab@	compadd -M 'M:a=A m:a=A' -- Abc	1:abc:	demo abc @	abc|
demo ab@	compadd -M 'm:a=A m:b=B' -- ABC	1:ABC:	demo ABC @	ABC|
demo ab@	compadd -M 'm:a=A x: m:b=B' -- ABC	0::	demo ab@	|
demo ab@	compadd -M 'm:a=A x: m:b=B' -- Abc	1:Abc:	demo Abc @	Abc|
demo ab@	compadd -M 'x: m:a=A' -- Abc	0::	demo ab@	|
demo ab@	compadd -M 'x:' -- abc	1:abc:	demo abc @	abc|
demo ab@	compadd -M 'm:a=A M:b=B' -- ABC	1:AbC:	demo AbC @	AbC|
demo ab@	compadd -M 'M:a=A m:b=B' -- ABC	1:aBC:	demo aBC @	aBC|
demo noa@	compadd -M 'l:|no=' -- apple	1:apple:	demo apple @	apple|
demo noa@	compadd -M 'L:|no=' -- apple	1:noapple:	demo noapple @	noapple|
demo noa@	compadd -M 'L:|no=yes' -- yesapple	1:noapple:	demo noapple @	noapple|
demo noa@	compadd -M 'l:|no=yes' -- yesapple	1:yesapple:	demo yesapple @	yesapple|
demo --no-f@	compadd -M 'L:--|no-=' -- --foo	1:--no-foo:	demo --no-foo @	--no-foo|
demo --no-f@	compadd -M 'l:--|no-=' -- --foo	1:--foo:	demo --foo @	--foo|
demo a_b@	compadd -M 'l:a|_=-' -- a-bc	1:a-bc:	demo a-bc @	a-bc|
demo a_b@	compadd -M 'L:a|_=-' -- a-bc	1:a_bc:	demo a_bc @	a_bc|
demo a_b@	compadd -M 'r:_|b=-' -- a-bc	1:a-bc:	demo a-bc @	a-bc|
demo a_b@	compadd -M 'R:_|b=-' -- a-bc	1:a_bc:	demo a_bc @	a_bc|
demo a_b@	compadd -M 'R:_|b=' -- abcd	1:a_bcd:	demo a_bcd @	a_bcd|
demo a_b@	compadd -M 'r:_|b=' -- abcd	1:abcd:	demo abcd @	abcd|
demo af@	compadd -M 'l:a||f=bc' -- abcfire	0::	demo af@	|
demo af@	compadd -M 'L:a||f=bc' -- abcfire	0::	demo af@	|
demo af@	compadd -M 'r:a||f=bc' -- abcfire	0::	demo af@	|
demo af@	compadd -M 'R:a||f=bc' -- abcfire	0::	demo af@	|
demo pass.n@	compadd -M 'L:.||[[:alpha:]]=by' -- pass.byname	1:pass.name:	demo pass.name @	pass.name|
demo fB@	compadd -M 'r:?||[[:upper:]]=*' -- fooBar fooHooBar	1:fooBar:	demo fooBar @	fooBar|
demo fB@	compadd -M 'r:?||[[:upper:]]=**' -- fooBar fooHooBar	2:fooBar:	demo foo@Bar	fooBar fooHooBar|
demo fB@	compadd -M 'R:?||[[:upper:]]=*' -- fooBar	1:fBar:	demo fBar @	fBar|
demo fB@	compadd -M 'l:f|=*' -- fooBar	1:fooBar:	demo fooBar @	fooBar|
demo fB@	compadd -M 'L:f|=*' -- fooBar	1:fBar:	demo fBar @	fBar|
demo fB@	compadd -M 'l:f||B=*' -- fooBar	1:fooBar:	demo fooBar @	fooBar|
demo ..u@	compadd -M 'r:|.=*' -- comp.sources.unix	1:comp.sources.unix:	demo comp.sources.unix @	comp.sources.unix|
demo .u@	compadd -M 'r:|.=*' -- comp.sources.unix	0::	demo .u@	|
demo .u@	compadd -M 'r:|.=**' -- comp.sources.unix	1:comp.sources.unix:	demo comp.sources.unix @	comp.sources.unix|
demo .u@	compadd -M 'R:|.=**' -- comp.sources.unix	1:.unix:	demo .unix @	.unix|
demo a.b@	compadd -M 'r:|.=*' -- alpha.beta	1:alpha.beta:	demo alpha.beta @	alpha.beta|
demo a.b@	compadd -M 'R:|.=*' -- alpha.beta	1:a.beta:	demo a.beta @	a.beta|
demo a.b@	compadd -M 'l:.|=*' -- a.zzbeta	1:a.zzbeta:	demo a.zzbeta @	a.zzbeta|
demo a.b@	compadd -M 'L:.|=*' -- a.zzbeta	1:a.beta:	demo a.beta @	a.beta|
demo a::b@	compadd -M 'r:|::=*' -- alpha::beta	1:alpha::beta:	demo alpha::beta @	alpha::beta|
demo b@	compadd -M 'l:|=*' -- foobar	1:foobar:	demo foobar @	foobar|
demo b@	compadd -M 'L:|=*' -- foobar	1:bar:	demo bar @	bar|
demo b@	compadd -M 'b:=*' -- foobar	1:foobar:	demo foobar @	foobar|
demo b@	compadd -M 'B:=*' -- foobar	1:bar:	demo bar @	bar|
demo -a@	compadd -M 'b:-=+' -- +abc	1:+abc:	demo +abc @	+abc|
demo --a@	compadd -M 'b:-=+' -- ++abc	0::	demo --a@	|
demo --a@	compadd -M 'B:-=+' -- ++abc	0::	demo --a@	|
demo 00a@	compadd -M 'B:0=' -- abc	1:00abc:	demo 00abc @	00abc|
demo 00a@	compadd -M 'b:0=' -- abc	0::	demo 00a@	|
demo a-a@	compadd -M 'b:-=+' -- a+abc	0::	demo a-a@	|
demo ab@	compadd -M 'b:{a-z}={A-Z}' -- ABC	0::	demo ab@	|
demo ab@	compadd -M 'B:{a-z}={A-Z}' -- ABC	0::	demo ab@	|
demo a@-	compadd -M 'e:-=+' -- abc+	1:abc+:	demo abc+ @	abc+|
demo a@-	compadd -M 'E:-=+' -- abc+	1:abc-:	demo abc- @	abc-|
demo a@--	compadd -M 'e:-=+' -- abc++	0::	demo a@--	|
demo a@--	compadd -M 'E:-=+' -- abc++	0::	demo a@--	|
demo a@0	compadd -M 'e:0=' -- abc	1:abc:	demo abc @	abc|
demo a@0	compadd -M 'E:0=' -- abc	1:abc0:	demo abc0 @	abc0|
demo a@x	compadd -M 'r:x|=z' -- abcz	1:abcz:	demo abcz @	abcz|
demo a@x	compadd -M 'R:x|=z' -- abcz	1:abcx:	demo abcx @	abcx|
demo a@x	compadd -M 'r:|=*' -- abcxyz	1:abcxyz:	demo abcxyz @	abcxyz|
demo a@x	compadd -M 'R:|=*' -- abcxyz	1:abcx:	demo abcx @	abcx|
demo a@x	compadd -M 'e:=*' -- abcxyz	1:abcxyz:	demo abcxyz @	abcxyz|
demo a@x	compadd -M 'E:=*' -- abcxyz	1:abcx:	demo abcx @	abcx|
demo a@xy	compadd -M 'e:{a-z}={A-Z}' -- abcXY	0::	demo a@xy	|
demo a@xy	compadd -M 'E:{a-z}={A-Z}' -- abcXY	0::	demo a@xy	|
demo a@b	compadd -M 'm:b=B' -- abcB	1:abcB:	demo abcB @	abcB|
demo a@b	compadd -M 'M:b=B' -- abcB	1:abcb:	demo abcb @	abcb|
demo ab@	compadd -M 'm:a=A' -M 'm:b=B' -- ABC Abc	2:Ab:	demo Ab@	ABC Abc|
demo ab@	compadd -M 'M:a=A' -M 'm:b=B' -- ABC Abc	2:ab:	demo ab@	aBC abc|
demo ab@	compadd -M 'm:a=A x:' -M 'm:b=B' -- ABC Abc	1:Abc:	demo Abc @	Abc|
demo ab@	compadd -M 'x:' -M 'm:b=B' -- ABC Abc	0::	demo ab@	|
demo @	compadd -o numeric -- a10 a2 a3	3:a:	demo a@	a10 a2 a3|
demo @	compadd -o reverse -- a b c	3::	demo @	a b c|
demo @	compadd -o nosort -- c a b	3::	demo @	a b c|
demo @	compadd -o numeric,reverse -- a10 a2 a3	3:a:	demo a@	a10 a2 a3|
demo @	compadd -V raw -- c b a	3::	demo @	c b a|
demo @	compadd -J sorted -- c b a	3::	demo @	a b c|
demo @	compadd -X header -- a b	2::	demo @	header / a b|
demo @	compadd -x note -- a b	2::	demo @	note / a b|
demo @	compadd -x note	0::	demo @	note|
demo @	compadd -X header	0::	demo @	|
demo @	compadd -E 2 -- a b	3::	demo @	a b|
demo @	compadd -E 1	0::	demo @	|
demo @	compadd -C; compadd -- a b	3::	demo @	a b / a b|
demo @	compadd -C -- a b	3::	demo @	a b / a b|
demo @	compadd -F '(*2 b*)' -- a1 a2 b3; probe=$compstate[ignored]	1:a1:2	demo a1 @	a1|
demo @	compadd -W base -f -- dir	1:dir:	demo dir@	dir|
demo @	compadd -W base -f -- dir file	2::	demo @	dir file|
demo @	compadd -e -- pname	1:pname:	demo pname @	pname|
demo @	compadd -S : -R cleanup -- apple	1:apple:	demo apple:@	apple|
demo nof@	out=(one two three); compadd -O out -M 'L:|no=' -- foo bar fog; probe="${(j.,.)out}"	0::foo,fog	demo nof@	|
demo nof@	out=(one two three); compadd -O out -M 'l:|no=' -P pre -S end -- foo bar fog; probe="${(j.,.)out}"	0::foo,fog	demo nof@	|
demo nof@	out=(one two three); compadd -A out -M 'L:|no=' -- foo bar fog; probe="${(j.,.)out}"	0::nofoo,nofog	demo nof@	|
demo nof@	out=(one two three); compadd -A out -M 'l:|no=' -P pre -S end -- foo bar fog; probe="${(j.,.)out}"	0::foo,fog	demo nof@	|
demo nof@	out=(one two three); compadd -D out -M 'L:|no=' -- foo bar fog; probe="${(j.,.)out}"	0::one,three	demo nof@	|
demo nof@	out=(one two three); compadd -D out -M 'l:|no=' -P pre -S end -- foo bar fog; probe="${(j.,.)out}"	0::one,three	demo nof@	|
demo @	typeset -A keys; keys=(apple one pear two); compadd -k keys	2::	demo @	apple pear|
demo @	ds=(three one two); compadd -d ds -l -- c a b	3::	demo @	one / three / two|
demo @	ds=(one two); compadd -d ds -E 2	0::	demo @	|
demo @	ds=(everything); compadd -C -d ds; compadd -- a b	3::	demo @	everything a b|
demo @	bad=('b*'); compadd -F bad -- a b c; probe=$compstate[ignored]	2::1	demo @	a c|
demo @	names=(. base); ign=(other); compfiles -i names ign pwd ''; probe="${(j.,.)ign}"	0::other,.	demo @	|
demo a-b-c@x-y-z	compset -p 1; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0:a:-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -p 2; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0:a-:b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -p 9; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -p 0; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -p -1; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -s 2; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x-y:-z	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -s 9; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -s 0; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -s -1; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -P '*-'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0:a-b-:c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -P 1 '*-'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0:a-:b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -P 2 '*-'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0:a-b-:c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -P -1 '*-'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0:a-b-:c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -P -2 '*-'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0:a-:b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -P 0 '*-'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -P 3 '*-'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -S '-*'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x:-y-z	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -S 1 '-*'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x-y:-z	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -S 2 '-*'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x:-y-z	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -S -1 '-*'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x:-y-z	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -S -2 '-*'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::0::a-b-c:x-y:-z	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -S 0 '-*'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo a-b-c@x-y-z	compset -S 3 '-*'; probe="$?:$IPREFIX:$PREFIX:$SUFFIX:$ISUFFIX"	0::1::a-b-c:x-y-z:	demo a-b-c@x-y-z	|
demo start mid f@ end last	compset -n 1; probe="$?:$CURRENT:${(j.,.)words}"	0::0:4:demo,start,mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -n 2; probe="$?:$CURRENT:${(j.,.)words}"	0::0:3:start,mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -n -3; probe="$?:$CURRENT:${(j.,.)words}"	0::0:1:f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -n 4 5; probe="$?:$CURRENT:${(j.,.)words}"	0::0:1:f,end	demo start mid f@ end last	|
demo start mid f@ end last	compset -n 3 -2; probe="$?:$CURRENT:${(j.,.)words}"	0::0:2:mid,f,end	demo start mid f@ end last	|
demo start mid f@ end last	compset -n 0; probe="$?:$CURRENT:${(j.,.)words}"	0::0:4:demo,start,mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -n 5; probe="$?:$CURRENT:${(j.,.)words}"	0::1:4:demo,start,mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -N start; probe="$?:$CURRENT:${(j.,.)words}"	0::0:2:mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -N start end; probe="$?:$CURRENT:${(j.,.)words}"	0::0:2:mid,f	demo start mid f@ end last	|
demo start mid f@ end last	compset -N start mid; probe="$?:$CURRENT:${(j.,.)words}"	0::1:4:demo,start,mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -N start absent; probe="$?:$CURRENT:${(j.,.)words}"	0::0:2:mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -N absent; probe="$?:$CURRENT:${(j.,.)words}"	0::1:4:demo,start,mid,f,end,last	demo start mid f@ end last	|
demo start mid f@ end last	compset -N 's*' 'e*'; probe="$?:$CURRENT:${(j.,.)words}"	0::0:2:mid,f	demo start mid f@ end last	|
demo 'a b@ c'	compset -q; probe="$?:$CURRENT:${(j.,.)words}:$QIPREFIX:$PREFIX:$SUFFIX:$QISUFFIX"	0::0:2:a,b,c:'a :b:: c'	demo 'a b@ c'	|
demo "a b@ c"	compset -q; probe="$?:$CURRENT:${(j.,.)words}:$QIPREFIX:$PREFIX:$SUFFIX:$QISUFFIX"	0::0:2:a,b,c:"a :b:: c"	demo "a b@ c"	|
demo 'aa b@c dd'	compset -q; probe="$?:$CURRENT:${(j.,.)words}:$QIPREFIX:$PREFIX:$SUFFIX:$QISUFFIX"	0::0:2:aa,bc,dd:'aa :b:c: dd'	demo 'aa b@c dd'	|
demo word@	compset -q; probe="$?:$CURRENT:${(j.,.)words}:$QIPREFIX:$PREFIX:$SUFFIX:$QISUFFIX"	0::0:1:word::word::	demo word@	|
demo a@	compadd -- apple apricot apex; compstate[insert]='menu'	3:ap:	demo apex@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='menu:2'	3:ap:	demo apple@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='automenu:2'	3:ap:	demo apple@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='automenu'	3:ap:	demo apex@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='unambiguous'	3:ap:	demo ap@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='automenu-unambiguous'	3:ap:	demo ap@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='1'	3:ap:	demo apex@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='2 '	3:ap:	demo apple @	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='-1'	3:ap:	demo a@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='-2'	3:ap:	demo a@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='0'	3:ap:	demo apricot@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='4'	3:ap:	demo apex@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='all'	3:ap:	demo apex apple apricot @	|
demo a@	compadd -- apple apricot apex; compstate[insert]=''	3:ap:	demo a@	apex apple apricot|
demo a@	compadd -- apple apricot apex; compstate[insert]='tab'	3:ap:	demo a\t@	|
demo a?@	compstate[pattern_match]='*'; compadd -- ab abc acd	3:a:	demo ab@	ab abc acd|
demo a?@	compstate[pattern_match]='yes'; compadd -- ab abc acd	1:ab:	demo ab @	ab|
demo a?@	compstate[pattern_match]=''; compadd -- ab abc acd	0::	demo a?@	|
demo a*@	compstate[pattern_match]='*'; compstate[pattern_insert]=menu; compadd -- apple apricot	2:ap:	demo apple@	apple apricot|
demo a*@	compstate[pattern_match]='*'; compstate[pattern_insert]=yes; compadd -- apple apricot	2:ap:	demo ap@	apple apricot|
demo a@	compadd -- apple apricot; probe="$compstate[unambiguous_cursor]:$compstate[unambiguous_positions]:$compstate[insert_positions]:$compstate[all_quotes]:$compstate[quote]:$compstate[quoting]"	2:ap:3:2:7:\::	demo ap@	apple apricot|
demo ap@	compadd -- apple apricot; probe="$compstate[unambiguous_cursor]:$compstate[unambiguous_positions]:$compstate[insert_positions]:$compstate[all_quotes]:$compstate[quote]:$compstate[quoting]"	2:ap:3:2:7:\::	demo ap@	apple apricot|
demo appl@	compadd -- apple apricot; probe="$compstate[unambiguous_cursor]:$compstate[unambiguous_positions]:$compstate[insert_positions]:$compstate[all_quotes]:$compstate[quote]:$compstate[quoting]"	1:apple:6:5:10:\::	demo apple @	apple|
demo z@	compadd -- apple apricot; probe="$compstate[unambiguous_cursor]:$compstate[unambiguous_positions]:$compstate[insert_positions]:$compstate[all_quotes]:$compstate[quote]:$compstate[quoting]"	0::1:::\::	demo z@	|
demo 'a@	compadd -- apple apricot; probe="$compstate[unambiguous_cursor]:$compstate[unambiguous_positions]:$compstate[insert_positions]:$compstate[all_quotes]:$compstate[quote]:$compstate[quoting]"	2:'ap:4:3:8:':':single	demo 'ap@	apple apricot|
demo "a@	compadd -- apple apricot; probe="$compstate[unambiguous_cursor]:$compstate[unambiguous_positions]:$compstate[insert_positions]:$compstate[all_quotes]:$compstate[quote]:$compstate[quoting]"	2:"ap:4:3:8:":":double	demo "ap@	apple apricot|
demo a@	compadd -- apple apricot; probe="$compstate[exact_string]:$compstate[ignored]:$compstate[list_lines]:$compstate[restore]:$compstate[pattern_insert]:$compstate[last_prompt]"	2:ap::0:1:auto:menu:yes	demo ap@	apple apricot|
demo ap@	compadd -- apple apricot; probe="$compstate[exact_string]:$compstate[ignored]:$compstate[list_lines]:$compstate[restore]:$compstate[pattern_insert]:$compstate[last_prompt]"	2:ap::0:1:auto:menu:yes	demo ap@	apple apricot|
demo apple@	compadd -- apple apricot; probe="$compstate[exact_string]:$compstate[ignored]:$compstate[list_lines]:$compstate[restore]:$compstate[pattern_insert]:$compstate[last_prompt]"	1:apple:apple:0:1:auto:menu:yes	demo apple @	apple|
demo z@	compadd -- apple apricot; probe="$compstate[exact_string]:$compstate[ignored]:$compstate[list_lines]:$compstate[restore]:$compstate[pattern_insert]:$compstate[last_prompt]"	0:::0:0:auto:menu:yes	demo z@	|
demo a@	probe="$compstate[insert]:$compstate[list]:$compstate[to_end]:$compstate[context]:$compstate[old_list]:$compstate[old_insert]:$compstate[vared]:$compstate[pattern_match]:$compstate[list_max]"	0::automenu-unambiguous:ambiguous:match:command:::::100	demo a@	|
demo a@b	probe="$compstate[insert]:$compstate[list]:$compstate[to_end]:$compstate[context]:$compstate[old_list]:$compstate[old_insert]:$compstate[vared]:$compstate[pattern_match]:$compstate[list_max]"	0::automenu-unambiguous:ambiguous:single:command:::::100	demo a@b	|
demo @	probe="$compstate[insert]:$compstate[list]:$compstate[to_end]:$compstate[context]:$compstate[old_list]:$compstate[old_insert]:$compstate[vared]:$compstate[pattern_match]:$compstate[list_max]"	0::automenu-unambiguous:ambiguous:match:command:::::100	demo @	|
demo @x	probe="$compstate[insert]:$compstate[list]:$compstate[to_end]:$compstate[context]:$compstate[old_list]:$compstate[old_insert]:$compstate[vared]:$compstate[pattern_match]:$compstate[list_max]"	0::automenu-unambiguous:ambiguous:single:command:::::100	demo @x	|
demo @	compstate[list]='list explanations'; compadd -X header -- a b; compadd -x message	2::	demo @	header|
demo @	compstate[list]='list messages'; compadd -X header -- a b; compadd -x message	2::	demo @	message|
demo @	compstate[list]='list explanations messages'; compadd -X header -- a b; compadd -x message	2::	demo @	header / message|
demo @	compstate[list]='list force'; compadd -X header -- a b; compadd -x message	2::	demo @	header / message / a b|
demo @	compstate[list]=''; compadd -X header -- a b; compadd -x message	2::	demo @	|
demo fo@	compctl -M 'm:{a-z}={A-Z}'; compadd -M 'm:o=0' -- F00 FOO f00	1:f00:	demo f00 @	f00|
demo fo@	compctl -M 'm:{a-z}={A-Z}'; compadd -- FOO	0::	demo fo@	|
demo a@	compadd -M 'm:{a-z}={A-Z}' -- Abc; compadd -M 'm:b=B' -- Able	1:Abc:	demo Abc @	Abc|
demo a@	compadd -- apple apricot; compstate[insert]=''	2:ap:	demo a@	apple apricot|
demo a@	compadd -- apple; compstate[insert]=''	1:apple:	demo a@	apple|
demo @	compadd -onum,rev -J versions -- a10 a2 a3	3:a:	demo a@	a10 a3 a2|
demo @	compadd -onum,rev -- a10 a2 a3	3:a:	demo a@	a10 a2 a3|
demo @	compadd -W base/ -f -- dir	1:dir:	demo dir/@	dir/|
demo @	compadd -f -- base	1:base:	demo base/@	base/|
demo @	compadd -E 3 -- a b	3::	demo @	a b|
demo @	ds=(one two three four); compadd -E 2 -d ds -- a b	4::	demo @	four one three two|
demo @	compadd -C; compadd -- a b; compstate[insert]=1	3::	demo a b@	a b / a b|
demo @	compadd -V raw -E 3 -- c b	5::	demo @	c b|
demo @	compadd -J ord -o reverse -- a b c	3::	demo @	c b a|
demo @	compadd -o numeric -J ord -- a10 a2 a1	3:a:	demo a@	a1 a2 a10|
demo @	compadd -P pre -S post -- alpha	1:prealpha:	demo prealphapost@	alpha|
demo @	compadd -C; compadd -- beta alpha; compstate[insert]=2	3::	demo alpha@	alpha beta / alpha beta|
demo @	compadd -S . -- apple	1:apple:	demo apple.@	apple|
demo @	compadd -F "(ab*)" -- abc abd; probe=$compstate[ignored]	0::2	demo @	|
demo @	compadd -M 'm:a=A' -O orig -A actual -- Apple; probe="$orig:$actual"	0::Apple:Apple	demo @	|
foo=a@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::value:foo::::a::1	foo=a@	|
p=a@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::value:p::::a::1	p=a@	|
${PA@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::brace_parameter:::::PA:${:1	${PA@	|
$PA@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::parameter:::::PA:$:1	$PA@	|
a[ke@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::subscript:a::::ke::0	a[ke@	|
[[ -f a@ ]]	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::condition:::::a::3	[[ -f a@ ]]	|
(( a@ ))	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::math::::: a::0	(( a@ ))	|
echo >a@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::redirect::>:::a::2	echo >a@	|
a=(x y@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::array_value:a::::y::1	a=(x y@	|
echo `ab@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::command:::`:backtick:ab::1	echo `ab@	|
foo=$PA@	probe="$compstate[context]:$compstate[parameter]:$compstate[redirect]:$compstate[quote]:$compstate[quoting]:$PREFIX:$IPREFIX:$CURRENT"	0::parameter:::::PA:$:1	foo=$PA@	|
demo a@e	compadd -- apple arrive; compstate[to_end]='always'	2:ae:	demo ae@	apple arrive|
demo a@e	compadd -- apple arrive; compstate[to_end]='single'	2:ae:	demo a@e	apple arrive|
demo a@e	compadd -- apple arrive; compstate[to_end]=''	2:ae:	demo a@e	apple arrive|
demo a@e	compadd -- apple arrive; compstate[to_end]='match'	2:ae:	demo a@e	apple arrive|
demo a@	compadd -F '(b*)' -- banana apple; probe=$compstate[ignored]	1:apple:1	demo apple @	apple|
demo a@	compadd -P pre -S post -- apple apricot	2:preap:	demo preap@	apple apricot|
demo a@	compadd -M 'm:{a-z}={A-Z}' -- Apple Apricot	2:Ap:	demo Ap@	Apple Apricot|
demo a@	_matcher='m:a=A'; compadd -M 'm:p=P' -- APPLE Apple	0::	demo a@	|
demo a@	_matcher='m:a=A'; compadd -M 'm:p=P' -M "$_matcher" -- APPLE Apple	2:App:	demo App@	APPLE Apple|
demo p@	pname=base; compadd -e -- pname	1:pname:	demo pname @	pname|
demo p@	pname=base; compadd  -- pname	1:pname:	demo pname @	pname|
demo $p@	pname=base; compadd -e -- pname	1:$pname:	demo $pname/@	pname|
demo $p@	pname=base; compadd  -- pname	1:$pname:	demo $pname @	pname|
demo ${p@	pname=base; compadd -e -- pname	1:${pname:	demo ${pname}/@	pname|
demo ${p@	pname=base; compadd  -- pname	1:${pname:	demo ${pname @	pname|
demo abc@	compadd -E 2 -- abc; probe="$compstate[unambiguous_positions]"	2:abc:3	demo abc@	abc|
demo ab@	compadd -E 2 -- abc; probe="$compstate[unambiguous_positions]"	2:abc:3	demo abc@	abc|
demo a@	compadd -E 2 -- abc; probe="$compstate[unambiguous_positions]"	2:abc:3	demo abc@	abc|
demo @	args=('=arg' 'a b'); compquote -p args; probe="${(j.,.)args}"	0::=arg,a\ b	demo @	|
demo '@	args=('=arg' 'a b'); compquote -p args; probe="${(j.,.)args}"	0::=arg,a b	demo '@	|
demo b@	compadd -M 'm:{a-cx}={A-CX}' -- Xfoo	0::	demo b@	|
demo x@	compadd -M 'm:{a-cx}={A-CX}' -- Xfoo	1:Xfoo:	demo Xfoo @	Xfoo|
demo a@	compadd -M 'r:|=*x' -- abc; probe=$?	0::1	demo a@	|
demo a@	compadd -M 'b:=*x' -- abc; probe=$?	0::1	demo a@	|
"###;
