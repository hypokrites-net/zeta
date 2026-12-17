//! Minimal binding to the 8-bit PCRE2 API. All lengths and spans are bytes.
use std::{
    ptr::{self, NonNull},
    slice,
};

use pcre2_sys as sys;
pub use sys::{
    PCRE2_ANCHORED as ANCHORED, PCRE2_CASELESS as CASELESS, PCRE2_DOTALL as DOTALL,
    PCRE2_EXTENDED as EXTENDED, PCRE2_MULTILINE as MULTILINE, PCRE2_UTF as UTF,
};

fn message(error: i32) -> String {
    let mut buf = [0; 256];
    // SAFETY: buffer has the advertised writable capacity.
    let n = unsafe { sys::pcre2_get_error_message_8(error, buf.as_mut_ptr(), buf.len()) };
    if n < 0 {
        format!("PCRE2 error {error}")
    } else {
        String::from_utf8_lossy(&buf[..n as usize]).into_owned()
    }
}

pub struct Code(NonNull<sys::pcre2_code_8>);
// SAFETY: PCRE2 compiled patterns are immutable after compilation. Each
// invocation below allocates its own match data and DFA workspace.
unsafe impl Send for Code {}
unsafe impl Sync for Code {}
impl Drop for Code {
    fn drop(&mut self) {
        // SAFETY: unique owner of a successful compile result.
        unsafe { sys::pcre2_code_free_8(self.0.as_ptr()) }
    }
}
struct MatchData(NonNull<sys::pcre2_match_data_8>);
impl Drop for MatchData {
    fn drop(&mut self) {
        // SAFETY: unique owner of a successful match data allocation.
        unsafe { sys::pcre2_match_data_free_8(self.0.as_ptr()) }
    }
}
pub type Span = Option<(usize, usize)>;
impl Code {
    pub fn compile(pattern: &[u8], flags: u32) -> Result<Self, String> {
        let mut err = 0;
        let mut offset = 0;
        // SAFETY: explicit length permits embedded NUL and no terminator.
        let raw = unsafe {
            sys::pcre2_compile_8(
                pattern.as_ptr(),
                pattern.len(),
                flags,
                &mut err,
                &mut offset,
                ptr::null_mut(),
            )
        };
        NonNull::new(raw)
            .map(Self)
            .ok_or_else(|| format!("{} at offset {offset}", message(err)))
    }
    fn info(&self, field: u32) -> u32 {
        let mut n = 0u32;
        // SAFETY: only query uint32_t fields.
        assert!(matches!(
            field,
            sys::PCRE2_INFO_CAPTURECOUNT
                | sys::PCRE2_INFO_NAMECOUNT
                | sys::PCRE2_INFO_NAMEENTRYSIZE
        ));
        unsafe {
            sys::pcre2_pattern_info_8(self.0.as_ptr(), field, (&mut n as *mut u32).cast());
        }
        n
    }
    pub fn names(&self) -> Vec<(Vec<u8>, usize)> {
        let count = self.info(sys::PCRE2_INFO_NAMECOUNT) as usize;
        if count == 0 {
            return vec![];
        }
        let width = self.info(sys::PCRE2_INFO_NAMEENTRYSIZE) as usize;
        let mut table: *const u8 = ptr::null();
        // SAFETY: NAMECOUNT entries of NAMEENTRYSIZE bytes belong to this
        // live pattern. NAMETABLE returns a pointer, unlike integer fields.
        let bytes = unsafe {
            let rc = sys::pcre2_pattern_info_8(
                self.0.as_ptr(),
                sys::PCRE2_INFO_NAMETABLE,
                (&mut table as *mut *const u8).cast(),
            );
            if rc != 0 || table.is_null() {
                return vec![];
            }
            slice::from_raw_parts(table, width * count)
        };
        bytes
            .chunks_exact(width)
            .map(|entry| {
                let name = entry[2..].split(|&c| c == 0).next().unwrap();
                (
                    name.to_vec(),
                    u16::from_be_bytes([entry[0], entry[1]]) as usize,
                )
            })
            .collect()
    }
    pub fn captures(&self, text: &[u8], offset: usize, dfa: bool) -> Result<Vec<Span>, String> {
        let size = if dfa {
            1024
        } else {
            self.info(sys::PCRE2_INFO_CAPTURECOUNT) + 1
        };
        // SAFETY: default allocator, sized for all captures.
        let data = MatchData(
            NonNull::new(unsafe { sys::pcre2_match_data_create_8(size, ptr::null_mut()) })
                .ok_or("PCRE2 allocation failed")?,
        );
        let code = self.0.as_ptr();
        let out = data.0.as_ptr();
        // SAFETY: live code, subject and exclusive output, with checked
        // lengths. PCRE2 validates UTF and the requested starting offset.
        let rc = unsafe {
            if dfa {
                let mut work = vec![0; 4096];
                sys::pcre2_dfa_match_8(
                    code,
                    text.as_ptr(),
                    text.len(),
                    offset,
                    0,
                    out,
                    ptr::null_mut(),
                    work.as_mut_ptr(),
                    work.len(),
                )
            } else {
                sys::pcre2_match_8(
                    code,
                    text.as_ptr(),
                    text.len(),
                    offset,
                    0,
                    out,
                    ptr::null_mut(),
                )
            }
        };
        match rc {
            sys::PCRE2_ERROR_NOMATCH => return Ok(vec![]),
            0 => return Err("too many PCRE2 matches".into()),
            n if n < 0 => return Err(message(n)),
            _ => {}
        }
        // SAFETY: rc positive pairs are initialized. Unmatched trailing
        // groups beyond rc are padded separately.
        let pairs = unsafe {
            slice::from_raw_parts(sys::pcre2_get_ovector_pointer_8(out), rc as usize * 2)
        };
        let mut spans: Vec<_> = pairs
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| (p[0] <= p[1] && p[1] <= text.len()).then_some((p[0], p[1])))
            .collect();
        if !dfa {
            spans.resize(size as usize, None);
        }
        Ok(spans)
    }
}
