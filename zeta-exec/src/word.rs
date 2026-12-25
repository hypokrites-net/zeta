//! Convert source and argument bytes at the native process boundary.
use crate::Fault;
use crate::Result;
use std::ffi::OsStr;
use zeta_lex::SourceEncoding;

/// The message for a missing command begins with this, before the name.
pub(crate) const NOT_FOUND: &str = "command not found: ";

pub(crate) fn command_not_found(name: &[u8]) -> Fault {
    let mut text = String::from(NOT_FOUND);
    for chunk in name.utf8_chunks() {
        text.push_str(chunk.valid());
        for &byte in chunk.invalid() {
            text.extend(
                crate::expansion::visible_byte(byte)
                    .into_iter()
                    .map(char::from),
            );
        }
    }
    Fault {
        code: 127,
        ..Fault::error(text)
    }
}

pub(crate) fn native(bytes: &[u8]) -> Result<&OsStr> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(OsStr::from_bytes(bytes))
    }
    #[cfg(windows)]
    {
        std::str::from_utf8(bytes)
            .map(OsStr::new)
            .map_err(|_| Fault::unsupported("non-Unicode Windows path or argument"))
    }
}

pub(crate) fn directory_bytes(dir: &std::path::Path) -> Vec<u8> {
    let mut path = dir.as_os_str().as_encoded_bytes().to_vec();
    if cfg!(windows) {
        for b in &mut path {
            if *b == b'\\' {
                *b = b'/';
            }
        }
    }
    path
}

pub(crate) fn file_path(dir: &std::path::Path, name: &OsStr) -> std::path::PathBuf {
    #[cfg(windows)]
    if name == "/dev/null" {
        return "NUL".into();
    }
    // The console: its input for a reader, the screen for a writer.
    #[cfg(windows)]
    if name == "/dev/tty" {
        return "CON".into();
    }
    dir.join(name)
}

pub fn push(out: &mut Vec<u8>, c: char, encoding: SourceEncoding) {
    match encoding {
        SourceEncoding::Utf8 => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        SourceEncoding::SingleByte => out.push(c as u8),
    }
}

pub fn bytes(s: &str, encoding: SourceEncoding) -> Vec<u8> {
    match encoding {
        SourceEncoding::Utf8 => s.as_bytes().into(),
        SourceEncoding::SingleByte => s.chars().map(|c| c as u8).collect(),
    }
}

#[cfg(test)]
#[path = "tests/case_patterns.rs"]
mod case_patterns;
