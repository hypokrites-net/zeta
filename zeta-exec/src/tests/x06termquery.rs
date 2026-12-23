//! Replay the Windows console's input after the initial VT query.
#![cfg(windows)]
use super::*;
use std::collections::VecDeque;

const LOCAL_DA: &[u8] = b"\x1b[?61;6;7;21;22;23;24;28;32;42c";

#[derive(Default)]
struct Replay(VecDeque<Input>, Vec<u8>);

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
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.1.extend_from_slice(bytes);
        Ok(())
    }
    fn pending_input(&self) -> (usize, fn() -> usize) {
        (
            self.0
                .iter()
                .take_while(|b| matches!(b, Input::Byte(_)))
                .count(),
            || 0,
        )
    }
    fn read(&mut self, wait: Option<Duration>) -> io::Result<Input> {
        // A zero-time poll can encounter the preceding key-up record and
        // time out even with the next key-down queued behind it.
        if wait == Some(Duration::ZERO) {
            return Ok(Input::Timeout);
        }
        Ok(self.0.pop_front().unwrap_or(Input::Eof))
    }
}

fn replay(reply: &[u8]) -> Interactive {
    replay_with_da(LOCAL_DA, reply)
}

fn session() -> Interactive {
    let fds = (0..3)
        .map(|fd| {
            (
                fd,
                Some(std::sync::Arc::new(crate::tests::tempfile().unwrap())),
            )
        })
        .collect();
    Interactive::with_io(std::env::current_dir().unwrap(), fds, false).unwrap()
}

#[test]
fn blank_prompt_survives_buffered_edits_in_vi_and_emacs() {
    for keys in ["bindkey -e", "bindkey -v"] {
        let mut s = session();
        let setup = format!(
            "{keys}; unsetopt promptcr; TERM= PS1= PS2= RPS1=; .term.extensions=( -query -integration -bracketed-paste )"
        );
        s.shell.evaluate(setup.as_bytes(), "test", &s.fds).unwrap();
        let mut terminal = Replay::default();
        terminal
            .0
            .extend(b"echo painted\rexit\r".iter().copied().map(Input::Byte));
        s.edit(&mut terminal).unwrap();
        // ConPTY paints only the final contents of each line. A space
        // overwritten by CR followed by a command does not survive.
        let mut lines = terminal.1.split(|&b| b == b'\n');
        for command in ["echo painted", "exit"] {
            let line = String::from_utf8_lossy(lines.next().unwrap()).replace("\x1b[0m", "");
            assert!(line.starts_with(&format!(" {command}")), "{line:?}");
        }
    }
}

#[test]
fn closing_a_windows_pipe_is_silent() {
    for code in [109, 232] {
        let mut s = session();
        let e = io::Error::from_raw_os_error(code);
        assert!(crate::closed_windows_pipe(&e));
        assert_eq!(s.shell.report(e.into(), &s.fds, None), 141);
        assert!(s.exited());
        assert_eq!(
            crate::platform::file(&s.fds, 2)
                .unwrap()
                .metadata()
                .unwrap()
                .len(),
            0
        );
    }
    assert!(!crate::closed_windows_pipe(&io::Error::from_raw_os_error(
        5
    )));
}

fn replay_with_da(da: &[u8], reply: &[u8]) -> Interactive {
    let mut shell = session();
    let mut term = Replay::default();
    for chunk in da.chunks(3) {
        term.0.extend(chunk.iter().copied().map(Input::Byte));
        term.0.push_back(Input::Resize);
    }
    term.0.extend(reply.iter().copied().map(Input::Byte));
    term.0.push_back(Input::Timeout);
    // Cancel any unconsumed input, even with the fix undone.
    term.0.extend([Input::Byte(3), Input::Byte(4)]);
    shell.edit(&mut term).unwrap();
    shell
}

#[test]
fn local_attributes_do_not_end_outer_terminal_negotiation() {
    // Earlier capture where ConPTY consumed both private CSIs. On the
    // current console only CSI ? u and CSI > 0 q pass out to the host.
    // OSC 10/11/12/52 and DCS +q524742 disappear, CSI c gets LOCAL_DA,
    // and zpty delivers all the host's injected replies, including CSI.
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

#[test]
fn conpty_attributes_vary_but_the_next_da_ends_the_exchange() {
    for da in [
        b"\x1b[?1;2c".as_slice(),
        b"\x1b[?61;6;7;21;22;23;24;28;32;42;52c",
    ] {
        let mut s = replay_with_da(
            da,
            b"\x1b]11;rgb:0/0/0\x1b\\\x1b]10;rgb:ff/ff/ff\x1b\\\x1bP>|Wayst(0.0.0)\x1b\\\x1b[?63;1;4c\x1b]10;rgb:0/0/0\x07",
        );
        assert_eq!(s.shell.setting(".term.id", ""), "Wayst");
        assert_eq!(s.shell.setting(".term.fg", ""), "#ffffff");
    }
}

#[test]
fn conpty_typeahead_can_end_just_before_the_host_attributes() {
    let mut s = session();
    let mut term = Replay::default();
    let typed = b"echo type\x1b]11;rgb:0/0/0\x07ah\x1b]10;rgb:A/B/C\x07ea\x1b[?0u\x1bP0+r\x1b\\d\n\x1b[?0;c";
    term.0
        .extend(LOCAL_DA.iter().chain(typed).copied().map(Input::Byte));
    term.0.push_back(Input::Byte(b'x'));
    let mut decoder = Decoder::default();
    terminal::query(&mut term, &mut s.shell, &s.fds, &mut decoder, vec![]).unwrap();
    assert_eq!(decoder.take_queue(), b"echo typeahead\n");
    assert!(matches!(term.read(None).unwrap(), Input::Byte(b'x')));
    assert_eq!(s.shell.setting(".term.extensions", ""), "modkeys-kitty");
}

#[test]
fn input_after_a_submitted_line_ends_the_exchange() {
    // What follows the line belongs to the command or to a later widget.
    for (typed, rest) in [
        (b"\nab".as_slice(), b"b".as_slice()),
        (b"\n\x1b]10;rgb:A/B/C\x07", b"10;rgb:A/B/C\x07"),
        (b"\n\x1bP1+r524742=38\x1b\\", b"1+r524742=38\x1b\\"),
    ] {
        let mut s = session();
        let mut term = Replay::default();
        term.0
            .extend(LOCAL_DA.iter().chain(typed).copied().map(Input::Byte));
        let mut decoder = Decoder::default();
        terminal::query(&mut term, &mut s.shell, &s.fds, &mut decoder, vec![]).unwrap();
        let left: Vec<u8> = std::iter::from_fn(|| match term.read(None).unwrap() {
            Input::Byte(b) => Some(b),
            _ => None,
        })
        .collect();
        assert_eq!(left, rest);
        assert_eq!(decoder.take_queue(), &typed[..typed.len() - rest.len()]);
        assert_eq!(s.shell.setting(".term.fg", ""), "");
    }
}

#[test]
fn conpty_blank_repaint_does_not_print_lines() {
    use crate::zpty::replay_console_output;
    let home = b"\x1b[>0q\x1b[?25l  \x1b[H\x1b[?25h";
    assert_eq!(
        replay_console_output(home),
        b"\x1b[>0q\x1b[?25l\r  \r\x1b[?25h"
    );
    for body in [b"  \x1b[31mred".as_slice(), b"  \x1b[", b"text\x1b[H"] {
        let frame = [b"\x1b[?25l".as_slice(), body].concat();
        assert_eq!(replay_console_output(&frame), frame);
    }
    let query = b"\x1b[>0q\x1b[?25l\x1b[4;1H  \r\x1b[?25h";
    assert_eq!(
        replay_console_output(query),
        b"\x1b[>0q\x1b[?25l\r  \r\x1b[?25h"
    );
    // Actual indented text still needs both the skipped rows and indentation.
    assert_eq!(
        replay_console_output(b"one\x1b[?25l\x1b[3;1H  two"),
        b"one\x1b[?25l\r\n\r\n  two"
    );
    assert_eq!(
        replay_console_output(b"one\x1b[3;1H  \r\n"),
        b"one\r\n\r\n  \r\n"
    );
}

#[test]
fn only_conpty_framing_is_removed() {
    use crate::zpty::replay_console_output;
    let start =
        b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[2;1H\x1b]0;worker.exe\x07\x1b[?25h";
    let end = b"\x1b[?9001l\x1b[?1004l";
    let body = b" \rexit\r\n";
    let frame = [start.as_slice(), body, end].concat();
    assert_eq!(replay_console_output(&frame), body);
    assert_eq!(replay_console_output(end), end);
    let overlap = [start.as_slice(), body, &end[..8], end].concat();
    assert_eq!(
        replay_console_output(&overlap),
        [body.as_slice(), &end[..8]].concat()
    );
    for extra in [b"x".as_slice(), &end[..8]] {
        let more = [frame.as_slice(), extra].concat();
        assert_eq!(replay_console_output(&more), &more[start.len()..]);
    }
}
