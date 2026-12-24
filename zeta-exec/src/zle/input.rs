// Longest binding, pushback and KEYTIMEOUT follow Src/Zle/zle_keymap.c.
// Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::{
    keymap::{Binding, Map},
    terminal::{Input, Terminal},
};
use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

/// What a terminal sends in front of a paste.
const PASTE: &[u8] = b"\x1b[200~";

#[derive(Default)]
pub(super) struct Decoder {
    queue: VecDeque<u8>,
    /// A key that came right behind ^C, for the line after this one.
    behind: Option<u8>,
    macros: usize,
    pub signal_aware: bool,
    /// When a read without a time limit must end for TMOUT.
    pub alarm: Option<Instant>,
}
pub(crate) enum Key {
    Bound(Vec<u8>, Binding),
    Resize,
    Poll,
    Eof,
}
/// The end of input for a widget reading what `zle -U` pushed: nothing past
/// the pushed keys is read.
pub(super) struct Exhausted;
impl Terminal for Exhausted {
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        Ok((80, 24))
    }
    fn read(&mut self, _: Option<Duration>) -> io::Result<Input> {
        Ok(Input::Eof)
    }
    fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }
}
impl Decoder {
    /// Take back the bytes not yet read.
    pub fn take_queue(&mut self) -> Vec<u8> {
        self.queue.drain(..).chain(self.behind.take()).collect()
    }
    /// An aborted line takes the keys along that wait for it. A paste that has
    /// begun stays one, or the rest of it would be typed as commands.
    pub fn line_aborted(&mut self) {
        if self.queue.len() < PASTE.len() || !self.queue.iter().zip(PASTE).all(|(a, b)| a == b) {
            self.queue.clear();
        }
    }
    pub fn queued(&self) -> usize {
        self.queue.len() + usize::from(self.behind.is_some())
    }
    pub fn push(&mut self, s: &[u8]) {
        for &b in s.iter().rev() {
            self.queue.push_front(b);
        }
    }
    pub fn expand(&mut self, s: &[u8]) -> bool {
        self.macros += 1;
        if self.macros > 20 {
            self.queue.clear();
            false
        } else {
            self.push(s);
            true
        }
    }
    fn read(&mut self, t: &mut impl Terminal, wait: Option<Duration>) -> io::Result<Input> {
        if let Some(b) = self.queue.pop_front().or_else(|| self.behind.take()) {
            return Ok(Input::Byte(b));
        }
        let start = Instant::now();
        let input = loop {
            let slice = if self.signal_aware {
                let alarm = self.alarm.filter(|_| wait.is_none());
                if crate::signals::pending() || alarm.is_some_and(|at| Instant::now() >= at) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let quantum = Duration::from_millis(25);
                Some(wait.map_or(quantum, |d| d.saturating_sub(start.elapsed()).min(quantum)))
            } else {
                wait
            };
            match t.read(slice) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(Input::Timeout)
                    if self.signal_aware && wait.is_none_or(|d| start.elapsed() < d) =>
                {
                    continue;
                }
                Ok(Input::Byte(b)) if self.signal_aware && crate::signals::pending() => {
                    self.behind = Some(b);
                    return Err(io::ErrorKind::Interrupted.into());
                }
                result => break result?,
            }
        };
        if matches!(input, Input::Byte(_)) {
            self.macros = 0;
        }
        Ok(input)
    }
    pub fn raw(&mut self, t: &mut impl Terminal, wait: Option<Duration>) -> io::Result<Input> {
        loop {
            let i = self.read(t, wait)?;
            if i != Input::Resize {
                return Ok(i);
            }
        }
    }
    pub fn character(
        &mut self,
        t: &mut impl Terminal,
        b: u8,
        wait: Option<Duration>,
    ) -> io::Result<Vec<u8>> {
        self.finish_character(t, vec![b], wait)
    }
    fn finish_character(
        &mut self,
        t: &mut impl Terminal,
        mut bytes: Vec<u8>,
        wait: Option<Duration>,
    ) -> io::Result<Vec<u8>> {
        let n = match bytes[0] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        // A binding may already contain several bytes of one character.
        // Never extend a sequence that isn't a UTF-8 prefix.
        if bytes.len() < n && bytes[1..].iter().any(|b| b & 0xc0 != 0x80) {
            return Ok(bytes);
        }
        while bytes.len() < n {
            let next = self.raw(t, wait).inspect_err(|_| self.push(&bytes))?;
            if let Input::Byte(c) = next {
                if c & 0xc0 != 0x80 {
                    self.queue.push_front(c);
                    break;
                }
                bytes.push(c);
            } else {
                break;
            }
        }
        Ok(bytes)
    }
    pub fn paste(&mut self, t: &mut impl Terminal, trigger: &[u8]) -> io::Result<String> {
        self.paste_limited(t, trigger, 1024 * 1024)
    }
    fn paste_limited(
        &mut self,
        t: &mut impl Terminal,
        trigger: &[u8],
        limit: usize,
    ) -> io::Result<String> {
        const END: &[u8] = b"\x1b[201~";
        // The end mark can be lost with a connection. Every key would then be
        // text of the paste, ^C included, so a pause ends it too.
        const PAUSE: Duration = Duration::from_secs(1);
        let mut data = Vec::new();
        let mut matched = 0;
        let mut oversized = false;
        while let Input::Byte(b) = self.raw(t, Some(PAUSE)).inspect_err(|_| {
            if !oversized {
                self.push(&data);
                self.push(trigger);
            }
        })? {
            // Drain oversized pastes all the way through the closing
            // sequence. Never interpret their tail as editor commands.
            matched = if b == END[matched] {
                matched + 1
            } else {
                usize::from(b == END[0])
            };
            if !oversized {
                data.push(b);
                oversized = data.len() - matched > limit;
            }
            if matched == END.len() {
                break;
            }
        }
        data.truncate(data.len().saturating_sub(matched));
        if oversized || data.len() > limit {
            // Reject this paste without turning a size limit into a terminal
            // failure that would end the interactive session.
            t.write(b"\x07")?;
            return Ok(String::new());
        }
        Ok(String::from_utf8_lossy(&data)
            .replace("\r\n", "\n")
            .replace('\r', "\n"))
    }
    pub fn key(
        &mut self,
        t: &mut impl Terminal,
        base: &Map,
        local: Option<&Map>,
        wait: Option<Duration>,
        poll: Option<Duration>,
    ) -> io::Result<Key> {
        let b = loop {
            match self.read(t, poll)? {
                Input::Byte(b) => break b,
                Input::Eof => return Ok(Key::Eof),
                Input::Resize => return Ok(Key::Resize),
                Input::Timeout if poll.is_some() => return Ok(Key::Poll),
                Input::Timeout => {}
            }
        };
        let mut seq = vec![b];
        let mut best = None;
        let mut csi = false;
        loop {
            let get = |m: &Map| m.get(&seq).cloned();
            let longer = |m: &Map| {
                m.range(seq.clone()..)
                    .take_while(|(k, _)| k.starts_with(&seq))
                    .any(|(k, _)| k.len() > seq.len())
            };
            if let Some(binding) = local.and_then(get).or_else(|| get(base)) {
                best = Some((seq.len(), binding));
            }
            if best.as_ref().is_some_and(|(n, _)| *n > 2) {
                csi = false;
            }
            let interrupted = csi && !matches!(seq.last(), Some(0x20..=0x7e));
            if interrupted {
                csi = false;
            } else if csi && matches!(seq.last(), Some(0x40..=0x7e)) {
                return Ok(Key::Bound(seq, Binding::name("undefined-key")));
            }
            if !longer(base) && !local.is_some_and(longer) && !(csi && seq.len() < 128) {
                if interrupted {
                    self.queue.push_front(seq.pop().unwrap());
                }
                break;
            }
            csi |= seq == b"\x1b[";
            // As in getkeymapcmd, the time only runs once a binding matched:
            // the start of a longer one waits for its rest. Three bytes of
            // the mark before a paste are no typed ESC, so they wait too
            // where ESC is bound by itself.
            let marks = |m: &Map| {
                m.range(seq.clone()..)
                    .take_while(|(k, _)| k.starts_with(&seq))
                    .any(|(_, b)| matches!(b, Binding::Widget(w) if w == "bracketed-paste"))
            };
            let paste = seq.len() > 2 && (marks(base) || local.is_some_and(marks));
            match self
                .raw(t, if best.is_some() && !paste { wait } else { None })
                .inspect_err(|_| self.push(&seq))?
            {
                Input::Byte(b) => seq.push(b),
                _ => break,
            }
        }
        let (n, value) = best.unwrap_or_else(|| (seq.len(), Binding::name("undefined-key")));
        self.push(&seq[n..]);
        seq.truncate(n);
        if b >= 0x80 && matches!(&value,Binding::Widget(w) if w=="self-insert") {
            seq = self.finish_character(t, seq, wait)?;
        }
        Ok(Key::Bound(seq, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_order_and_macro_limit() {
        let mut d = Decoder::default();
        d.push(b"ab");
        assert_eq!(d.queued(), 2);
        assert!(d.expand(b"cd"));
        for _ in 0..19 {
            assert!(d.expand(b"x"));
        }
        assert!(!d.expand(b"y"));
        assert_eq!(d.queued(), 0);
    }

    #[test]
    fn an_aborted_line_drops_its_keys_but_no_paste() {
        let mut d = Decoder::default();
        for (keys, left) in [
            (b"ls\r".as_slice(), 0),
            (b"\x1b[200~ls\r", 9),
            (b"\x1b[20", 0),
        ] {
            d.push(keys);
            d.line_aborted();
            assert_eq!(d.take_queue().len(), left, "{keys:?}");
        }
    }

    #[test]
    fn character_preserves_non_continuation_and_builds_utf8() {
        struct Bytes(&'static [u8]);
        impl Terminal for Bytes {
            fn enter(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn restore(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn size(&self) -> io::Result<(usize, usize)> {
                unreachable!()
            }
            fn write(&mut self, _: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn read(&mut self, _: Option<Duration>) -> io::Result<Input> {
                let (&b, r) = self.0.split_first().ok_or(io::ErrorKind::UnexpectedEof)?;
                self.0 = r;
                Ok(Input::Byte(b))
            }
        }
        let mut d = Decoder::default();
        let mut t = Bytes(b"\xa9Z");
        assert_eq!(d.character(&mut t, 0xc3, None).unwrap(), [0xc3, 0xa9]);
        assert_eq!(d.character(&mut t, 0xe2, None).unwrap(), [0xe2]);
        assert!(matches!(d.raw(&mut t, None).unwrap(), Input::Byte(b'Z')));
    }

    #[test]
    fn paste_normalizes_lines_and_handles_empty_input() {
        struct Bytes(&'static [u8]);
        impl Terminal for Bytes {
            fn enter(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn restore(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn size(&self) -> io::Result<(usize, usize)> {
                unreachable!()
            }
            fn write(&mut self, _: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn read(&mut self, _: Option<Duration>) -> io::Result<Input> {
                let (&b, r) = self.0.split_first().ok_or(io::ErrorKind::UnexpectedEof)?;
                self.0 = r;
                Ok(Input::Byte(b))
            }
        }
        let mut d = Decoder::default();
        assert_eq!(
            d.paste(&mut Bytes(b"a\r\nb\rc\x1b[201~"), b"paste")
                .unwrap(),
            "a\nb\nc"
        );
        assert!(
            d.paste(&mut Bytes(b"\x1b[201~"), b"paste")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_paste_that_never_ends_is_text_after_a_pause() {
        // A terminal that shows no more input only when it may time out.
        struct Silent(&'static [u8]);
        impl Terminal for Silent {
            fn enter(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn restore(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn size(&self) -> io::Result<(usize, usize)> {
                unreachable!()
            }
            fn write(&mut self, _: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn read(&mut self, wait: Option<Duration>) -> io::Result<Input> {
                let Some((&b, rest)) = self.0.split_first() else {
                    assert!(wait.is_some_and(|d| d >= Duration::from_millis(500)));
                    return Ok(Input::Timeout);
                };
                self.0 = rest;
                Ok(Input::Byte(b))
            }
        }
        let mut decoder = Decoder::default();
        for (typed, limit, text) in [
            (b"echo X\recho Y\r".as_slice(), 100, "echo X\necho Y\n"),
            // Half an end mark is no text.
            (b"echo X\x1b[20", 100, "echo X"),
            (b"echo X", 3, ""),
        ] {
            let pasted = decoder.paste_limited(&mut Silent(typed), b"start", limit);
            assert_eq!(pasted.unwrap(), text);
            assert_eq!(decoder.queued(), 0);
        }
    }

    #[test]
    fn oversized_paste_drains_through_the_delimiter_and_never_replays() {
        struct Bytes(&'static [u8]);
        impl Terminal for Bytes {
            fn enter(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn restore(&mut self) -> io::Result<()> {
                unreachable!()
            }
            fn size(&self) -> io::Result<(usize, usize)> {
                unreachable!()
            }
            fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
                assert_eq!(bytes, b"\x07");
                Ok(())
            }
            fn read(&mut self, _: Option<Duration>) -> io::Result<Input> {
                let (&b, rest) = self.0.split_first().ok_or(io::ErrorKind::UnexpectedEof)?;
                self.0 = rest;
                Ok(Input::Byte(b))
            }
        }
        let mut decoder = Decoder::default();
        let mut t = Bytes(b"12345\r\x1b\x1b[201~Z");
        assert!(
            decoder
                .paste_limited(&mut t, b"start", 4)
                .unwrap()
                .is_empty()
        );
        assert_eq!(t.0, b"Z");
        assert_eq!(
            decoder
                .paste_limited(&mut Bytes(b"1234\x1b[201~"), b"start", 4)
                .unwrap(),
            "1234"
        );
        assert!(
            decoder
                .paste_limited(&mut Bytes(b"1234567"), b"start", 4)
                .is_err()
        );
        assert_eq!(decoder.queued(), 0);
    }
}
