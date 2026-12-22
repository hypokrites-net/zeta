//! Replay the Windows console's input after the initial VT query.
#![cfg(windows)]
use super::*;
use std::collections::VecDeque;

const LOCAL_DA: &[u8] = b"\x1b[?61;6;7;21;22;23;24;28;32;42c";

#[derive(Default)]
struct Replay(VecDeque<Input>);

impl Terminal for Replay {
    fn supports_queries(&self) -> bool {
        true
    }
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        Ok((80, 24))
    }
    fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn read(&mut self, _: Option<Duration>) -> io::Result<Input> {
        Ok(self.0.pop_front().unwrap_or(Input::Eof))
    }
}

fn replay(reply: &[u8]) -> Interactive {
    let fds = (0..3)
        .map(|fd| (fd, Some(std::sync::Arc::new(tempfile::tempfile().unwrap()))))
        .collect();
    let mut shell = Interactive::with_io(std::env::current_dir().unwrap(), fds, false).unwrap();
    let mut term = Replay::default();
    term.0.extend(LOCAL_DA.iter().copied().map(Input::Byte));
    term.0.push_back(Input::Resize);
    term.0.extend(reply.iter().copied().map(Input::Byte));
    term.0.push_back(Input::Timeout);
    // Cancel any unconsumed input, even with the fix undone.
    term.0.extend([Input::Byte(3), Input::Byte(4)]);
    shell.edit(&mut term).unwrap();
    shell
}

#[test]
fn local_attributes_do_not_end_outer_terminal_negotiation() {
    // ConPTY delivered the OSC and DCS strings but consumed both private CSIs.
    let mut s = replay(b"\x1b]11;rgb:ffff/ffff/dddd\x1b\\\x1b]10;rgb:0000/0000/0000\x1b\\\x1bP1+r524742=38\x1b\\\x1bP>|foot(1.20.2)\x1b\\");
    assert_eq!(s.shell.setting(".term.id", ""), "foot");
    assert_eq!(s.shell.setting(".term.version", ""), "1.20.2");
    assert_eq!(s.shell.setting(".term.bg", ""), "#ffffdd");
    assert_eq!(s.shell.setting(".term.fg", ""), "#000000");
    assert_eq!(s.shell.setting(".term.extensions", ""), "truecolor");
}

#[test]
fn only_the_local_attributes_are_ignored() {
    let mut s = replay(b"\x1b]10;rgb:a/b/c\x07\x1b[?63;1;4c\x1b]10;rgb:ff/ff/ff\x07");
    assert_eq!(s.shell.setting(".term.fg", ""), "#0a0b0c");
}
