#![cfg(windows)]

use std::ffi::OsStr;

#[test]
fn silent_cooked_enter_finishes_the_input_line() {
    use super::SilentLine;
    use windows_sys::Win32::System::Console::{ENABLE_ECHO_INPUT, ENABLE_PROCESSED_INPUT};

    assert!(SilentLine::for_mode(ENABLE_PROCESSED_INPUT | ENABLE_ECHO_INPUT).is_none());
    let mut input = SilentLine::for_mode(ENABLE_PROCESSED_INPUT).unwrap();
    for unit in "a🦀z".encode_utf16() {
        input.push_key(0, unit, 1, 0);
    }
    input.push_key(0x25, 0, 2, 0); // Left twice
    input.push_key(0, u16::from(b'X'), 1, 0);
    assert!(input.bytes.as_slice().is_empty());
    input.push_key(0x0d, u16::from(b'\r'), 1, 0);
    assert_eq!(input.bytes.as_slice(), "aX🦀z\r\n".as_bytes());
    input.bytes.by_ref().for_each(drop);
    input.push_key(0x0d, u16::from(b'\r'), 1, 0);
    assert_eq!(input.bytes.as_slice(), b"\r\n");
}

#[test]
fn conpty_output_keeps_a_printed_blank_line() {
    let mut output = super::ConsoleOutput::default();
    // ConPTY can paint a blank row as CRLF or skip it with a cursor move.
    for wire in [
        b"first\r\n\r\nsecond\r\n".as_slice(),
        b"first\x1b[3;1Hsecond\r\n",
    ] {
        for &byte in wire {
            output.push(byte);
        }
        output.eof();
        assert_eq!(
            Vec::from(std::mem::take(&mut output.ready)),
            b"first\r\n\r\nsecond\r\n"
        );
        output = super::ConsoleOutput::default();
    }
}

pub(crate) fn check_native_arguments(command_line: impl Fn(&str, &[&OsStr]) -> String) {
    let switches = ["/d", "/c", "exit", "37"].map(OsStr::new);
    assert_eq!(
        command_line("CMD.EXE", &switches),
        r#""tool" /d /c exit 37"#
    );

    for (argument, encoded) in [
        ("\r", "\"\r\""),
        ("\n", "\"\n\""),
        ("\u{b}", "\"\u{b}\""),
        ("\u{c}", "\"\u{c}\""),
        ("\t", "\"\t\""),
        ("", r#""""#),
        (r"tail\", r#""tail\\""#),
        (r#"\""#, r#""\\\"""#),
        (r#"a"b"#, r#""a\"b""#),
        ("*.toml", r#""*.toml""#),
        ("[ab]?", r#""[ab]?""#),
    ] {
        assert_eq!(
            command_line(
                "actual.exe",
                &[OsStr::new(argument), OsStr::new("--next=1")]
            ),
            format!(r#""tool" {encoded} --next=1"#),
            "{argument:?}"
        );
    }
}
