//! Words that read a parameter of the script's own, and nothing more.
//!
//! `$name`, `${name}`, `$name[1]`, `${name[$key]}`, `"${name[@]}"`,
//! `$+name[key]`, `$#name` and `$1` are most of what scripts expand. Their
//! value lies in the parameter itself, so it is read from there. So is that
//! of `${name:t}`, `${name:h}`, `${name:r}`, `${name:e}` and `${(qq)name}`,
//! which prompts and completion functions are full of: one part of a path,
//! or the value between quotes. Whatever means more goes the long way: other
//! flags and modifiers, operators, ranges, expressions as subscripts,
//! KSH_ARRAYS, a name the shell, the editor or a module knows, and a
//! parameter that is unset, a reference, padded, in a case of its own, or
//! kept in a database.

use super::{Data, Parameter, Shell, expansion, glob, modules, params, zle};
use std::{cell::RefCell, sync::Arc};

#[cfg(test)]
thread_local! {
    /// Parameters that were expanded the long way.
    pub(crate) static LONG_WAYS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether the shell gives this name no meaning of its own, so that a set
/// parameter of this name is nothing but its table entry.
pub(super) fn plain_name(name: &str) -> bool {
    params::identifier(name)
        && !params::special_name(name)
        && !zle::Editor::has_parameter(name)
        && !modules::has_parameter(name)
}

type Known = Option<(Arc<String>, bool)>;

thread_local! {
    /// Answers of `plain_name`. They depend on the name alone.
    static KNOWN: RefCell<[Known; 256]> = const { RefCell::new([const { None }; 256]) };
}

/// The same for a name that comes back, as a local does with each call.
pub(super) fn known_plain_name(name: &Arc<String>, hash: u32) -> bool {
    KNOWN.with_borrow_mut(|known| {
        let slot = &mut known[hash as usize % 256];
        match slot {
            Some((other, plain)) if other == name => *plain,
            _ => {
                let plain = plain_name(name);
                *slot = Some((name.clone(), plain));
                plain
            }
        }
    })
}

#[test]
fn a_known_name_is_compared_whole() {
    let name = |text: &str| Arc::new(text.to_owned());
    for _ in 0..2 {
        // One slot for all of them.
        assert!(known_plain_name(&name("files"), 1));
        assert!(!known_plain_name(&name("path"), 1));
        assert!(!known_plain_name(&name("BUFFER"), 1));
        assert!(known_plain_name(&name("files"), 1 + 256));
        assert!(!known_plain_name(&name("functions"), 1));
        assert!(!known_plain_name(&name("status"), 1));
    }
}

impl Parameter {
    /// A set parameter whose value nothing but itself holds.
    pub(super) fn stands_alone(&self) -> bool {
        !self.unset && self.reference_depth.is_none() && self.database.is_none()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Value,
    /// `$+name`
    Exists,
    /// `$#name`
    Length,
}

/// What is made of a value before the word gets it.
#[derive(Clone, Copy)]
enum Change {
    /// `${name:t}` and `h`, `r`, `e`: a part of a path.
    Path(u8),
    /// `${(qq)name}`
    Quotes,
}

/// The change, the name and the length of `{name:t}` and the like, or of
/// `{(qq)name}`, behind a dollar. Only a whole value is changed, and one
/// modifier with nothing behind it is all that is read here.
fn changed_form(tail: &str) -> Option<(Change, &str, usize)> {
    let rest = tail.strip_prefix('{')?;
    let (quotes, rest) = match rest.strip_prefix("(qq)") {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let length = if rest.starts_with(|c: char| c.is_ascii_digit()) {
        rest.bytes().take_while(u8::is_ascii_digit).count()
    } else {
        name_length(rest)
    };
    let (name, rest) = rest.split_at(length);
    if name.is_empty() {
        return None;
    }
    let length = tail.len() - rest.len();
    match (quotes, rest.as_bytes()) {
        (true, [b'}', ..]) => Some((Change::Quotes, name, length + 1)),
        (false, [b':', m @ (b't' | b'h' | b'r' | b'e'), b'}', ..]) => {
            Some((Change::Path(*m), name, length + 3))
        }
        _ => None,
    }
}

/// A `$` form, read up to its end.
struct Short<'a> {
    form: Form,
    name: &'a str,
    sub: Option<&'a str>,
    len: usize,
}

/// What a word gets from a parameter.
pub(super) enum Read<'a> {
    Text(&'a [u8]),
    Count(usize),
    /// An array of which every element is a word of its own.
    Words(&'a [Vec<u8>]),
}

fn name_length(text: &str) -> usize {
    text.bytes()
        .take_while(|b| *b == b'_' || b.is_ascii_alphanumeric())
        .count()
}

impl<'a> Short<'a> {
    /// Of the text behind a dollar.
    fn parse(tail: &'a str) -> Option<Self> {
        let braced = tail.starts_with('{');
        let mut at = usize::from(braced);
        let form = match tail.as_bytes().get(at)? {
            b'+' => Form::Exists,
            b'#' => Form::Length,
            _ => Form::Value,
        };
        at += usize::from(form != Form::Value);
        let mut end = at;
        let digits = tail[at..].starts_with(|c: char| c.is_ascii_digit());
        end += if digits {
            tail[at..].bytes().take_while(u8::is_ascii_digit).count()
        } else {
            name_length(&tail[at..])
        };
        let name = &tail[at..end];
        if name.is_empty() || digits && form != Form::Value {
            return None;
        }
        let mut sub = None;
        if !digits && tail[end..].starts_with('[') {
            let length = tail[end + 1..].find(']')?;
            sub = Some(&tail[end + 1..end + 1 + length]);
            end += length + 2;
        }
        match (braced, tail.as_bytes().get(end)) {
            (true, Some(b'}')) => end += 1,
            (true, _) => return None,
            // A modifier, or a letter that ASCII lacks.
            (false, Some(b':' | 0x80..)) => return None,
            (false, _) => {}
        }
        Some(Self {
            form,
            name,
            sub,
            len: end,
        })
    }
}

impl Shell<'_> {
    /// A parameter that is nothing but its entry in the table, and whose
    /// value is its text.
    fn own_parameter(&self, name: &str) -> Option<&Parameter> {
        self.variables
            .own(name)
            .filter(|p| p.case.is_none() && p.justification.is_none())
            .filter(|p| !p.number.follows_options())
    }

    fn own_text(&self, name: &str) -> Option<&[u8]> {
        match &self.own_parameter(name)?.data {
            Data::Scalar(text) => Some(text),
            _ => None,
        }
    }

    /// The key that a subscript spells or names. In the double quotes that
    /// surround a key only `$`, a backquote and a backslash mean anything.
    fn own_key<'a>(&'a self, sub: &'a str) -> Option<&'a [u8]> {
        if let Some(name) = sub.strip_prefix('$') {
            if name_length(name) != name.len() {
                return None;
            }
            return self.own_text(name);
        }
        (!sub.is_empty()
            && sub
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b)))
        .then_some(sub.as_bytes())
    }

    /// The place of one element, counted from zero.
    fn own_index(&self, sub: &str, len: usize) -> Option<usize> {
        let number = super::arithmetic::decimal;
        let n = number(sub.as_bytes()).or_else(|| {
            let name = sub.strip_prefix('$').unwrap_or(sub);
            if name_length(name) != name.len() {
                return None;
            }
            number(self.own_text(name)?)
        })?;
        let n = if n < 0 { n + len as i64 } else { n - 1 };
        usize::try_from(n).ok().filter(|&n| n < len)
    }

    /// Put a part of a path, or the value between single quotes, behind
    /// `into`, if the `$` form at the start of `tail` asks for that of a
    /// scalar of the script's own or of a positional parameter, and say how
    /// long the form is. The value is one text, so nothing is done word by
    /// word. This stands apart from `read_own`, which most words go through.
    #[inline(never)]
    pub(super) fn read_changed(
        &self,
        tail: &str,
        quoted: bool,
        into: &mut Vec<u8>,
    ) -> Option<usize> {
        let (change, name, length) = changed_form(tail)?;
        if self.options.contains_id(opt!("ksharrays"))
            || !quoted && self.options.contains_id(opt!("shwordsplit"))
        {
            return None;
        }
        let text = if name.as_bytes()[0].is_ascii_digit() {
            let place = name.parse::<usize>().ok()?.checked_sub(1)?;
            self.positional.get(place)?
        } else {
            self.own_text(name)?
        };
        match change {
            Change::Path(m) => {
                let mut value = text.to_vec();
                #[cfg(windows)]
                value
                    .iter_mut()
                    .filter(|b| **b == b'\\')
                    .for_each(|b| *b = b'/');
                glob::path_modifier(&mut value, m, 0, self).ok()?;
                into.extend(value);
            }
            Change::Quotes => into.extend(expansion::single_quoted(text)),
        }
        Some(length)
    }

    /// Read the `$` form at the start of `tail`, the text behind the dollar,
    /// with its length. `separate` says that a word may become several.
    /// None leaves it to the general expansion, which then finds everything
    /// as it was.
    pub(super) fn read_own(
        &self,
        tail: &str,
        quoted: bool,
        separate: bool,
    ) -> Option<(Read<'_>, usize)> {
        let short = Short::parse(tail)?;
        if self.options.contains_id(opt!("ksharrays"))
            || !quoted && self.options.contains_id(opt!("shwordsplit"))
            || short.form == Form::Length && self.options.contains_id(opt!("posixidentifiers"))
        {
            return None;
        }
        let read = |read| Some((read, short.len));
        if short.name.as_bytes()[0].is_ascii_digit() {
            let place = short.name.parse::<usize>().ok()?.checked_sub(1)?;
            return read(Read::Text(self.positional.get(place)?));
        }
        let data = &self.own_parameter(short.name)?.data;
        let words = separate && !self.options.contains_id(opt!("rcexpandparam"));
        match (short.form, data, short.sub) {
            (Form::Value, Data::Scalar(text), None) => read(Read::Text(text)),
            (Form::Value, Data::Array(values), None) if !quoted && words => {
                read(Read::Words(values))
            }
            (Form::Value, Data::Array(values), Some("@")) if quoted && words => {
                read(Read::Words(values))
            }
            (Form::Value, Data::Array(values), Some(sub)) => {
                read(Read::Text(&values[self.own_index(sub, values.len())?]))
            }
            (form, Data::Association(entries), Some(sub)) => {
                let entry = entries.get(self.own_key(sub)?);
                match (form, entry) {
                    (Form::Exists, entry) => read(Read::Count(entry.is_some().into())),
                    (Form::Value, Some(text)) => read(Read::Text(text)),
                    (Form::Value, None) if !self.options.contains_id(opt!("nounset")) => {
                        read(Read::Text(b""))
                    }
                    _ => None,
                }
            }
            (Form::Exists, _, None) => read(Read::Count(1)),
            (Form::Length, Data::Array(values), None) => read(Read::Count(values.len())),
            (Form::Length, Data::Association(entries), None) => read(Read::Count(entries.len())),
            _ => None,
        }
    }

    /// A parameter of the script's own, to be changed: no attribute shapes its
    /// new value, nothing else has to learn of it, and nobody is to be warned.
    fn own_target(
        &mut self,
        name: &str,
        test: impl FnOnce(&Data) -> bool,
    ) -> Option<&mut Parameter> {
        for option in [
            opt!("warnnestedvar"),
            opt!("allexport"),
            opt!("autonamedirs"),
        ] {
            if self.options.contains_id(option) {
                return None;
            }
        }
        self.variables.own_mut(name, |p| {
            test(&p.data)
                && p.number == params::Numeric::None
                && p.justification.is_none()
                && p.tied_to.is_none()
                && !p.readonly
                && !p.exported
                && !p.named_directory
                && !p.unique
        })
    }

    /// Take elements off an array of the script's own, or off the positional
    /// parameters. False, with nothing done, when there are too few or when
    /// more has to be looked at.
    pub(super) fn shift_own(&mut self, name: &str, count: usize, from_end: bool) -> bool {
        let values = if name == "argv" && !self.variables.contains_key(name) {
            Arc::make_mut(&mut self.positional)
        } else {
            match self.own_target(name, |data| matches!(data, Data::Array(_))) {
                Some(Parameter {
                    data: Data::Array(values),
                    ..
                }) => values,
                _ => return false,
            }
        };
        let Some(left) = values.len().checked_sub(count) else {
            return false;
        };
        if from_end {
            values.truncate(left);
        } else {
            values.drain(..count);
        }
        true
    }

    /// Give a parameter of the script's own a new value of the same kind.
    /// False leaves everything as it was.
    pub(super) fn write_own(&mut self, name: &str, data: &mut Data, append: bool) -> bool {
        let same = |old: &Data| {
            matches!(
                (old, &*data),
                (Data::Scalar(_), Data::Scalar(_)) | (Data::Array(_), Data::Array(_))
            )
        };
        let Some(p) = self.own_target(name, same) else {
            return false;
        };
        match (&mut p.data, std::mem::take(data)) {
            (Data::Scalar(old), Data::Scalar(new)) if append => old.extend(new),
            (Data::Array(old), Data::Array(new)) if append => old.extend(new),
            (old, new) => *old = new,
        }
        true
    }

    /// An element, counted from zero, of an array of the script's own, to be
    /// changed where it lies.
    pub(super) fn own_element(&mut self, name: &str, at: usize) -> Option<&mut Vec<u8>> {
        let within = |data: &Data| matches!(data, Data::Array(values) if at < values.len());
        match &mut self.own_target(name, within)?.data {
            Data::Array(values) => values.get_mut(at),
            _ => None,
        }
    }
}
