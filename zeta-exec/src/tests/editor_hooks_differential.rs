//! The widgets the editor calls by itself, `zle-keymap-select` and its like,
//! against zsh 5.9.3: when each runs, and what it sees. And the operators of
//! vi with motions, some of them the user's, and widgets that read keys.
//! `editor_hooks_5_9_3.txt` and `editor_motions_5_9_3.txt` have blocks: a name
//! after `#`, what is run before after `:`, the keys that are typed at once
//! after `>`, and after `=` what the widgets of that release wrote.
//! To check the recorded text, compile this file with rustc --edition=2024
//! and run the binary with ZETA_ORACLE_ZSH naming a zsh 5.9.3.
//! Only that standalone checker starts processes.

const CASES: &str = concat!(
    include_str!("editor_hooks_5_9_3.txt"),
    "\n",
    include_str!("editor_motions_5_9_3.txt")
);
const COMMON: &str = r###"
unsetopt beep listbeep; PS1='' PS2='' RPS1='' HISTSIZE=100 KEYTIMEOUT=2
OUT=$PWD/out
note() { print -r -- "$*" >>$OUT }
hook() { note "${WIDGET#zle-} $LASTWIDGET $KEYMAP ($*) ${(qqqq)BUFFER} $CURSOR $((HISTNO-HISTCMD))" }
snap() { hook "$@" }
zle -N snap; bindkey '^F' snap; bindkey -a '^F' snap; bindkey -M viins '^F' snap
all() { local w; for w; do zle -N zle-$w hook; done }
print -s 'echo one'; print -s 'echo two'; print -s 'print three'
"###;

#[cfg(test)]
use super::*;

#[cfg(test)]
fn answer(setup: &str, bursts: &[&str]) -> String {
    let dir = tempdir().unwrap();
    let fds = (0..3)
        .map(|i| (i, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    let mut s = Interactive::with_io(dir.path().into(), fds, false).unwrap();
    let functions = concat!(env!("CARGO_MANIFEST_DIR"), "/../functions");
    eval(&mut s, &format!("fpath=('{functions}')"));
    // The line that ran this is the first event.
    eval(&mut s, "print -s '. ./driver'");
    eval(&mut s, &format!("{COMMON}{setup}\n:>$OUT"));
    s.shell.last_widget = "accept-line".into();
    let mut t = Scripted::default();
    for keys in bursts {
        t.keys(&typed(keys));
        t.events.push_back(Input::Timeout);
    }
    s.edit(&mut t).unwrap();
    let text = fs::read_to_string(dir.path().join("out")).unwrap();
    text.replace('\r', "")
}

#[cfg(test)]
fn typed(keys: &str) -> Vec<u8> {
    if keys == "INT" {
        return vec![3];
    }
    let mut out = vec![];
    let mut bytes = keys.replace("\\e", "\x1b").into_bytes().into_iter();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'^' => match bytes.next().unwrap() {
                b'^' => b'^',
                b'?' => 127,
                c => c & 31,
            },
            _ => b,
        });
    }
    out
}

#[cfg(test)]
#[test]
fn the_editor_calls_the_users_widgets_as_zsh_5_9_3_does() {
    let mut failures = vec![];
    let cases = CASES.replace('\r', "");
    let blocks: Vec<_> = cases.trim_end().split("\n\n").collect();
    let count = blocks.len();
    for block in blocks {
        let part = |mark| {
            let lines = block.lines();
            lines.filter_map(move |line| line.strip_prefix(mark))
        };
        let setup = part(": ").collect::<Vec<_>>().join("\n");
        let keys = part("> ").collect::<Vec<_>>();
        let expected = part("= ").collect::<Vec<_>>().join("\n");
        let found = answer(&setup, &keys);
        if found.trim_end() != expected {
            let name = block.lines().next().unwrap();
            failures.push(format!("{name}\nwant\n{expected}\ngot\n{found}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {count} differ\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[cfg(not(test))]
fn main() {
    use std::process::Command;
    let status = Command::new("python3")
        .args(["-c", ORACLE])
        .env("COMMON", COMMON)
        .env("CASES", CASES.replace('\r', ""))
        .status();
    assert!(status.unwrap().success());
}

#[cfg(not(test))]
const ORACLE: &str = r###"
import os,pty,re,sys,select,tempfile,subprocess,signal,time,fcntl,termios,struct
from concurrent.futures import ThreadPoolExecutor
zsh=os.environ['ZETA_ORACLE_ZSH']
assert subprocess.check_output([zsh,'--version']).startswith(b'zsh 5.9.3 ')
def unkey(s):
    if s=='INT': return b'\x03'
    return re.sub(rb'\^(.)',lambda m: b'^' if m[1]==b'^' else (b'\x7f' if m[1]==b'?' else bytes([m[1][0]&31])),s.encode()).replace(b'\\e',b'\x1b')
def run(block):
    part=lambda mark: [l[2:] for l in block.split('\n') if l.startswith(mark)]
    with tempfile.TemporaryDirectory() as tmp:
        open(tmp+'/driver','w').write(os.environ['COMMON']+'\n'.join(part(': '))+'\n:>$OUT\n')
        pid,fd=pty.fork()
        if pid==0:
            os.chdir(tmp)
            os.execve(zsh,[zsh,'-fi'],dict(TERM='xterm',LC_ALL='C.UTF-8',PATH='/usr/bin:/bin',HOME=tmp,ZDOTDIR=tmp))
        fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack('HHHH',24,80,0,0))
        def pump(t):
            end=time.time()+t
            while time.time()<end:
                if select.select([fd],[],[],0.02)[0]:
                    try: os.read(fd,65536)
                    except OSError: return
        size=lambda: os.path.getsize(tmp+'/out')
        pump(0.5); os.write(fd,b'. ./driver\r')
        for _ in range(300):
            pump(0.05)
            if os.path.exists(tmp+'/out'): break
        pump(0.15)
        for keys in part('> '):
            os.write(fd,unkey(keys)); last=size(); pump(0.12)
            while size()!=last: last=size(); pump(0.1)
        found=open(tmp+'/out').read().rstrip('\n').split('\n')
        os.kill(pid,signal.SIGKILL); os.close(fd); os.waitpid(pid,0)
        return part('= '),found
blocks=os.environ['CASES'].strip('\n').split('\n\n')
bad=0
with ThreadPoolExecutor(6) as ex:
    for block,(want,found) in zip(blocks,ex.map(run,blocks)):
        if want!=found: bad+=1; print(block.split('\n')[0],'\nexpected',want,'\nfound',found)
print(len(blocks)-bad,'/',len(blocks),'matched')
sys.exit(bool(bad))
"###;
