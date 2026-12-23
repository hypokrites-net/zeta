//! What completion leaves for the next key, the name `vared` edits and the
//! order of matches, against zsh 5.9.3.
//! `completion_ends_5_9_3.txt` has one case a line: its kind, what is run
//! before the editor starts (`_c` is the completion function), the line, the
//! keys and what that release answered.
//! S types the line and the keys. V gives the line to `vared` as arguments.
//! Both record buffer, cursor and the notes the functions took. G lists the
//! matches, then inserts all of them, so the listing comes first.
//! To check the recorded text, compile this file with rustc --edition=2024
//! and run the binary with ZETA_ORACLE_ZSH naming a zsh 5.9.3.
//! Only that standalone checker starts processes.

const CASES: &str = include_str!("completion_ends_5_9_3.txt");
const COMMON: &str = r###"
unsetopt beep listbeep; COLUMNS=80 LINES=24; PS1='' PS2='' RPS1='' HISTSIZE=100
bindkey -e; bindkey '^G' send-break
note() { log+="[$*]" }
keep() { note $1 "${(V)KEYS}" $BUFFER $CURSOR }
drop() { keep $1; LBUFFER=${LBUFFER[1,-$1-1]} }
snap() { note $BUFFER $CURSOR }
dump() { [[ -n $saved ]] || saved="$BUFFER|$CURSOR|$log" }
zle -N snap; zle -N dump
zle -C comp complete-word _c; bindkey '^T' comp
zle -C menu menu-complete _c; bindkey '^N' menu
zle -C choices list-choices _c; bindkey '^L' choices
_all() { _c; compstate[insert]=all }
zle -C all complete-word _all; bindkey '^P' all
bindkey '^O' snap; bindkey '^F' dump; bindkey -a '^F' dump
zle -N zle-line-finish dump
log='' saved=''
"###;

#[cfg(test)]
use super::*;

#[cfg(test)]
fn typed(keys: &str) -> Vec<u8> {
    let mut out = vec![];
    let mut bytes = keys.replace("\\e", "\x1b").into_bytes().into_iter();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'^' => match bytes.next().unwrap() {
                b'?' => 127,
                c => c & 31,
            },
            _ => b,
        });
    }
    out
}

#[cfg(test)]
pub(super) fn answer(kind: &str, body: &str, line: &str, keys: &str) -> String {
    let dir = tempdir().unwrap();
    for name in ["base/dir", "sub"] {
        fs::create_dir_all(dir.path().join(name)).unwrap();
    }
    for name in ["base/file", "plain"] {
        fs::write(dir.path().join(name), "").unwrap();
    }
    let fds = (0..3)
        .map(|i| (i, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut s = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    eval(&mut s, COMMON);
    eval(&mut s, &format!("{body}\n:"));
    let mut t = Scripted::default();
    let mut listing = String::new();
    if kind == "V" {
        eval(&mut s, &format!("operands=({line})"));
        let operands = s.shell.get("operands").unwrap().fields();
        t.keys(&typed(keys));
        t.keys(&[6]);
        s.shell.vared_on(&operands, &s.fds, Some(&mut t)).unwrap();
    } else {
        if kind == "G" {
            t.keys(&[12]);
        }
        t.keys(&typed(keys));
        let over = s.shell.options.contains("overstrike");
        let e = Editor::new(line, "", 1, Memory::default(), false, over);
        s.shell.editor = Some(crate::Shared::new(e));
        let mut decoder = Decoder::default();
        let mut first = true;
        while !t.events.is_empty() || decoder.queued() > 0 {
            let wait = Some(Duration::from_millis(20));
            perform(&mut s.shell, &s.fds, &mut t, &mut decoder, wait, |_, _| {
                Ok(())
            })
            .unwrap();
            let e = s.shell.editor.as_mut().unwrap();
            if std::mem::take(&mut first) && kind == "G" {
                listing = std::mem::take(&mut e.listing)
                    .lines()
                    .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / ")
                    + "||";
            }
            match e.result {
                Outcome::Editing => {}
                Outcome::Accept => break,
                _ => {
                    // The next prompt starts with an empty line.
                    e.line = Editor::new("", "", 1, Memory::default(), false, false).line;
                    break;
                }
            }
        }
        s.shell.invoke("dump", &[], &s.fds).unwrap();
    }
    let saved = s.shell.get("saved").unwrap_or_default().scalar();
    listing
        + &String::from_utf8_lossy(&saved)
            .replace('\t', "\\t")
            .replace('\n', "\\n")
}

#[cfg(test)]
#[test]
fn completion_ends_as_in_zsh_5_9_3() {
    let mut failures = vec![];
    for row in CASES.lines() {
        let [kind, body, line, keys, expected] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{row}");
        };
        let found = answer(kind, body, line, keys);
        if found != expected {
            failures.push(format!(
                "{kind} {body} ⟨{line}⟩ {keys}\n  want {expected}\n  got  {found}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ\n{}",
        failures.len(),
        CASES.lines().count(),
        failures.join("\n")
    );
}

#[cfg(not(test))]
mod completion_leftovers_differential;

#[cfg(not(test))]
fn main() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut checker = Command::new("python3")
        .args(["-c", ORACLE])
        .env("COMMON", COMMON)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = checker.stdin.take().unwrap();
    if std::env::args().nth(1).as_deref() == Some("--leftovers") {
        for row in completion_leftovers_differential::widget_cases() {
            writeln!(input, "{row}").unwrap();
        }
    } else {
        input.write_all(CASES.as_bytes()).unwrap();
    }
    drop(input);
    assert!(checker.wait().unwrap().success());
}

#[cfg(not(test))]
const ORACLE: &str = r###"
import os,pty,re,sys,select,tempfile,subprocess,signal,time
from concurrent.futures import ThreadPoolExecutor
zsh=os.environ['ZETA_ORACLE_ZSH']
assert subprocess.check_output([zsh,'--version']).startswith(b'zsh 5.9.3 ')
COMMON=os.environ['COMMON']
DRIVER=r'''ready() { print -rn "<rdy>" }; zle -N zle-line-init ready
OUT=$PWD/out
functions[dump]+=$'\nprint -rn -- "$saved" >$OUT.t; mv $OUT.t $OUT'
'''
def unkey(s):
    return re.sub(rb'\^(.)',lambda m: b'^' if m[1]==b'^' else (b'\x7f' if m[1]==b'?' else bytes([m[1][0]&31])),s.encode()).replace(b'\\e',b'\x1b')
def rd(fd,until,t=5):
    data=b''
    end=time.time()+t
    while time.time()<end:
        if until and re.search(until,data): break
        r=select.select([fd],[],[],0.25 if until is None else 0.05)[0]
        if not r:
            if until is None: break
            continue
        try: data+=os.read(fd,65536)
        except OSError: break
    return data
def run(row):
    kind,body,line,keys=row.split('\t')[:4]
    with tempfile.TemporaryDirectory() as tmp:
        os.makedirs(tmp+'/base/dir'); os.makedirs(tmp+'/sub'); open(tmp+'/base/file','w').close(); open(tmp+'/plain','w').close()
        src=COMMON+DRIVER
        src+=body+'\n'
        if kind=='V': src+='vared '+line+'\nexit\n'
        open(tmp+'/driver','w').write(src)
        pid,fd=pty.fork()
        if pid==0:
            os.chdir(tmp)
            os.environ.update(TERM='dumb',LC_ALL='C.UTF-8',PATH='/usr/bin:/bin',HOME=tmp)
            os.execv(zsh,[zsh,'-fi'])
        import fcntl,termios,struct
        fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack('HHHH',24,80,0,0))
        time.sleep(0.15)
        os.write(fd,b'. ./driver\n')
        rd(fd,b'<rdy>')
        if kind!='V': os.write(fd,line.encode()); time.sleep(0.05)
        res='?'
        if kind=='G':
            out=[]
            os.write(fd,b'\x0c')
            data=rd(fd,None).decode(errors='replace')
            text=re.sub(r'\x1b\[[0-9;?]*[a-zA-Z]','',data)
            listing=text.partition('\n')[2]
            parts=[' '.join(s.split()) for s in listing.replace('\r','\n').split('\n')]
            parts=[p for p in parts if p]
            lst=' / '.join(parts[:-1])
        for part in [unkey(keys),b'\x06']:
            os.write(fd,part); time.sleep(0.12)
        for _ in range(60):
            if os.path.exists(tmp+'/out'): time.sleep(0.05); break
            time.sleep(0.05)
        try: res=open(tmp+'/out').read()
        except OSError: res='?'+repr(rd(fd,None)[-300:])
        if kind=='G': res=lst+'||'+res
        os.kill(pid,signal.SIGKILL); os.close(fd); os.waitpid(pid,0)
        return '\t'.join([kind,body,line,keys,res.replace('\t','\\t').replace('\n','\\n')])
rows=[l for l in sys.stdin.read().split('\n') if l.strip() and not l.startswith('#')]
with ThreadPoolExecutor(6) as ex:
    found=list(ex.map(run,rows))
bad=[(r,f) for r,f in zip(rows,found) if r!=f]
for r,f in bad: print('expected',repr(r),'found',repr(f))
print(len(rows)-len(bad),'/',len(rows),'matched')
sys.exit(bool(bad))
"###;
