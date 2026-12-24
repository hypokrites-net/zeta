// Follows zsh Src/params.c (getindex, getarg) and Src/utils.c (findword).
// Paul Falstad's zsh notice applies. See THIRD-PARTY-NOTICES.md.
use super::*;

/// The flags in front of a subscript, as in `${x[(ws.:.)2]}`.
#[derive(Default)]
struct Flags {
    /// Count words, not characters.
    word: bool,
    /// What ends a word. IFS does without one.
    separator: Option<Vec<u8>>,
    /// One of `r`, `R`, `i`, `I`, `k` and `K`.
    search: Option<char>,
    exact: bool,
    count: Option<i64>,
    begin: Option<i64>,
}

impl Flags {
    /// The flags and what follows them. Without valid flags the parentheses
    /// belong to the expression.
    fn split(sub: &str) -> (Self, &str) {
        Self::parse(sub, &mut Vec::new()).unwrap_or((Self::default(), sub))
    }

    /// The same, or nothing. The text of each number, that of `n` and `b`,
    /// goes to `numbers` even when a later letter is no flag.
    fn parse<'a>(sub: &'a str, numbers: &mut Vec<(char, &'a str)>) -> Option<(Self, &'a str)> {
        let mut rest = sub.strip_prefix('(')?;
        let mut flags = Self::default();
        let mut escapes = false;
        loop {
            let letter = rest.chars().next()?;
            rest = &rest[letter.len_utf8()..];
            match letter {
                ')' => return Some((flags, rest)),
                'r' | 'R' | 'i' | 'I' | 'k' | 'K' => flags.search = Some(letter),
                'w' => flags.word = true,
                'f' => {
                    flags.word = true;
                    flags.separator = Some(b"\n".to_vec());
                }
                'e' => flags.exact = true,
                'p' => escapes = true,
                'n' | 'b' | 's' => {
                    let open = rest.chars().next()?;
                    let close = match open {
                        '(' => ')',
                        '[' => ']',
                        '{' => '}',
                        '<' => '>',
                        other => other,
                    };
                    let (text, tail) = rest[open.len_utf8()..].split_once(close)?;
                    rest = tail;
                    match letter {
                        'n' | 'b' => numbers.push((letter, text)),
                        _ if escapes => {
                            let mut separator = Vec::new();
                            output::escapes(text.as_bytes(), &mut separator, false);
                            flags.separator = Some(separator);
                        }
                        _ => flags.separator = Some(text.into()),
                    }
                }
                _ => return None,
            }
        }
    }
}

/// A subscript led by a search flag such as (i) or (r).
pub(super) fn searches(sub: &str) -> bool {
    Flags::split(sub).0.search.is_some()
}

/// (R), (I) and (K) select every match.
pub(super) fn matches_many(sub: &str) -> bool {
    let search = Flags::split(sub).0.search;
    search.is_some_and(|letter| letter.is_ascii_uppercase())
}

pub(super) fn has_flags(sub: &str) -> bool {
    Flags::parse(sub, &mut Vec::new()).is_some()
}

/// Whether text in parentheses at the start of a subscript, tried as flags,
/// has numbers in it.
pub(super) fn has_flag_numbers(sub: &str) -> bool {
    let mut numbers = Vec::new();
    Flags::parse(sub, &mut numbers);
    !numbers.is_empty()
}

/// What the flags of `${(k)x[...]}` and `${(kv)x[...]}` ask for.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Want {
    #[default]
    Default,
    Keys,
    Values,
    Both,
}

impl Want {
    pub(super) fn from_flags(flags: &str) -> Self {
        match (flags.contains('k'), flags.contains('v')) {
            (true, true) => Self::Both,
            (true, false) => Self::Keys,
            (false, true) => Self::Values,
            (false, false) => Self::Default,
        }
    }

    /// The words that an association gives.
    pub(super) fn words(self, map: &params::Association) -> Vec<Vec<u8>> {
        let keys = matches!(self, Self::Keys | Self::Both);
        let values = self != Self::Keys;
        map.iter()
            .flat_map(|(key, value)| [keys.then_some(key), values.then_some(value)])
            .flatten()
            .cloned()
            .collect()
    }

    /// Whether a subscript yields its number and not the element.
    fn number(self, flags: &Flags) -> bool {
        let index = matches!(flags.search, Some('i' | 'I'));
        match self {
            Self::Default | Self::Both => index,
            Self::Keys => true,
            Self::Values => false,
        }
    }
}

/// The part that a subscript selects. Positions start at zero, the end is one
/// past the last element, and negative ones count from the end of the value.
pub(super) struct Reach {
    start: i64,
    end: i64,
    kind: Kind,
}

#[derive(PartialEq)]
enum Kind {
    Element,
    Range,
    /// The number itself is the result. An assignment uses its element.
    Number,
    /// Before the first element, where nothing can be assigned.
    Nowhere,
}

/// Positions of words in the characters of a scalar, found as zsh finds them.
struct Words<'a> {
    text: &'a [Vec<u8>],
    separator: Option<Vec<Vec<u8>>>,
    ifs: Vec<Vec<u8>>,
}

impl Words<'_> {
    fn ifs_at(&self, at: usize) -> bool {
        self.text.get(at).is_some_and(|c| self.ifs.contains(c))
    }

    fn skip_blanks(&self, mut at: usize) -> usize {
        // White space that IFS lists twice is an ordinary separator.
        while self.ifs_at(at)
            && matches!(self.text[at].as_slice(), b" " | b"\t" | b"\n")
            && self.ifs.iter().filter(|&c| *c == self.text[at]).count() == 1
        {
            at += 1;
        }
        at
    }

    /// The next separator at or after `at`, or the end and `false`.
    fn separator_from(&self, mut at: usize) -> (usize, bool) {
        match &self.separator {
            Some(separator) if separator.is_empty() => {
                let more = at < self.text.len();
                (at + usize::from(more), more)
            }
            Some(separator) => {
                while at < self.text.len() {
                    if self.text[at..].starts_with(separator) {
                        return (at, true);
                    }
                    at += 1;
                }
                (at, false)
            }
            None => {
                while at < self.text.len() && !self.ifs_at(at) {
                    at += 1;
                }
                (at, at < self.text.len())
            }
        }
    }

    /// How many words an index can name.
    fn count(&self) -> i64 {
        let len = self.text.len();
        if let Some(separator) = &self.separator {
            let mut count = 1;
            let mut at = 0;
            loop {
                let (end, found) = self.separator_from(at);
                if !found {
                    return count;
                }
                if end > at && (!separator.is_empty() || end < len) {
                    count += 1;
                }
                at = end + separator.len();
            }
        }
        let mut at = self.skip_blanks(0);
        let mut count = i64::from(self.ifs_at(at));
        while at < len {
            if self.ifs_at(at) {
                at = self.skip_blanks(at + 1);
            }
            at = self.skip_blanks(self.separator_from(at).0);
            count += 1;
        }
        count
    }

    /// The word at or after `at`, passing over empty ones.
    fn next(&self, mut at: usize) -> Option<std::ops::Range<usize>> {
        if at >= self.text.len() {
            return None;
        }
        match &self.separator {
            Some(separator) => loop {
                let (end, found) = self.separator_from(at);
                if end > at || !found {
                    return Some(at..end);
                }
                at = end + separator.len();
            },
            None => {
                while self.ifs_at(at) {
                    at += 1;
                }
                Some(at..self.separator_from(at).0)
            }
        }
    }

    fn iter(&self) -> impl Iterator<Item = std::ops::Range<usize>> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let word = self.next(at)?;
            at = word.end;
            Some(word)
        })
    }

    /// Every field, the empty ones too. A search goes through these.
    fn fields(&self) -> Vec<Vec<u8>> {
        let len = self.text.len();
        let mut fields = Vec::new();
        if let Some(separator) = &self.separator {
            let mut at = 0;
            loop {
                let (end, found) = self.separator_from(at);
                fields.push(self.text[at..end].concat());
                at = end + separator.len();
                if !found || separator.is_empty() && at >= len {
                    return fields;
                }
            }
        }
        let mut at = self.skip_blanks(0);
        if self.ifs_at(at) {
            fields.push(Vec::new());
        }
        while at < len {
            if self.ifs_at(at) {
                at = self.skip_blanks(at + 1);
            }
            let end = self.separator_from(at).0;
            fields.push(self.text[at..end].concat());
            at = self.skip_blanks(end);
        }
        fields
    }
}

const OPERAND_MISSING: &str = "bad math expression: operand expected at end of string";

/// One side of a subscript.
struct Side<'a> {
    flags: Flags,
    expr: &'a str,
    /// The one after the comma.
    last: bool,
    /// The only one, so that the end of its word matters.
    alone: bool,
}

/// Whether working out an index can change a parameter.
pub(super) fn changes_something(index: &str) -> bool {
    let bytes = index.as_bytes();
    bytes.iter().enumerate().any(|(at, b)| match b {
        b'=' | b'(' => true,
        b'+' | b'-' => bytes.get(at + 1) == Some(b),
        _ => false,
    })
}

/// Whether zsh expands the text of an index rather than take it as it is.
fn expands(text: &str) -> bool {
    text.contains(|c| "#$^*()=|{}[]`<>?~;&\n\t \\'\"".contains(c))
}

impl Shell<'_> {
    /// What `sub` selects from an array or a scalar.
    pub(super) fn reach(
        &mut self,
        data: &Data,
        sub: &str,
        want: Want,
        fds: &Descriptors,
    ) -> Result<Reach> {
        self.reach_or_number(data, sub, want, fds, &mut Data::default())
    }

    /// The same. A number cannot begin a range, and an error can end the search
    /// for it; `number_found` tells what there is when that error is forgotten.
    fn reach_or_number(
        &mut self,
        data: &Data,
        sub: &str,
        want: Want,
        fds: &Descriptors,
        number_found: &mut Data,
    ) -> Result<Reach> {
        let range = params::subscript_range(sub);
        let (first, last) = range.map_or((sub, None), |(first, last)| (first, Some(last)));
        let flags = Flags::split(first).0;
        let number = if matches!(data, Data::Array(_)) {
            want.number(&flags)
        } else {
            Want::Default.number(&flags)
        };
        let found = self.side(first, false, last.is_none());
        let found = found.and_then(|side| self.position(data, &side, fds));
        if number && found.is_err() {
            *number_found = Data::Scalar(b"0".to_vec());
        }
        let (mut start, word_end) = self.before(found, last)?;
        if number {
            start = i64::from(start as i32);
            if start > 0 && self.options.contains_id(opt!("ksharrays")) {
                start -= 1;
            }
            let reach = Reach {
                start,
                end: start.saturating_add(1),
                kind: Kind::Number,
            };
            if last.is_some() {
                *number_found = reach.read(data).unwrap_or_default();
                return Err(Fault::error("invalid subscript"));
            }
            return Ok(reach);
        }
        let mut end = match last {
            Some(last) => {
                let next = params::subscript_range(last);
                let overlong = next.is_some();
                let last = next.map_or(last, |(last, _)| last);
                let side = self.side(last, true, false)?;
                let end = self.position(data, &side, fds)?.0;
                if overlong {
                    // The parameter as a whole stands for the odd subscript.
                    return Ok(Reach {
                        start: 0,
                        end: -1,
                        kind: Kind::Range,
                    });
                }
                end
            }
            None => word_end.unwrap_or(start),
        };
        // zsh keeps them in 32 bits.
        start = i64::from(start as i32);
        end = i64::from(end as i32);
        let mut kind = if last.is_none() && start == end {
            Kind::Element
        } else {
            Kind::Range
        };
        if start > 0 {
            start -= 1;
        } else if start == 0 && end == 0 {
            // KSH_ZERO_SUBSCRIPT takes the first element for element zero.
            if self.options.contains_id(opt!("kshzerosubscript")) {
                end = 1;
            } else {
                start = -1;
                kind = Kind::Nowhere;
            }
        }
        Ok(Reach { start, end, kind })
    }

    /// A subscript that may change its own parameter, as `a[a[1]++]` does,
    /// with its numbers worked out. zsh looks at the parameter after that.
    pub(super) fn settled(
        &mut self,
        name: &str,
        sub: &str,
        fds: &Descriptors,
    ) -> Result<Option<String>> {
        if !changes_something(sub)
            || has_flags(sub)
            || !self.variables.get(name).is_some_and(|p| {
                p.stands_alone() && matches!(p.data, Data::Array(_) | Data::Scalar(_))
            })
        {
            return Ok(None);
        }
        // An index has 32 bits. KSH_ARRAYS looks at its sign before that.
        let index = |n: i64| match n as i32 {
            0 if n < 0 => (i64::from(i32::MIN) * 2).to_string(),
            n => n.to_string(),
        };
        let Some((first, last)) = params::subscript_range(sub) else {
            return Ok(Some(index(self.flagless_integer(sub, fds)?)));
        };
        if has_flags(last) || params::subscript_range(last).is_some() {
            return Ok(None);
        }
        let found = self.flagless_integer(first, fds).map(|n| (n, None));
        let first = index(self.before(found, Some(last))?.0);
        let last = index(self.flagless_integer(last, fds)?);
        Ok(Some(format!("{first},{last}")))
    }

    /// Read the flags of a subscript and work out their numbers. zsh tries
    /// text in parentheses as flags first, letter by letter: in `(b - 5)` it
    /// works out `-` as the number of `b` before it finds no flags there. It
    /// forgets an error in a number when it goes on to expand the text behind
    /// the flags, and works out no more numbers after one.
    fn take_flags<'a>(&mut self, sub: &'a str) -> Result<(Flags, &'a str)> {
        if !sub.starts_with('(') {
            return Ok((Flags::default(), sub));
        }
        let mut numbers = Vec::new();
        let found = Flags::parse(sub, &mut numbers);
        let (mut flags, text) = found.unwrap_or((Flags::default(), sub));
        let mut wrong = None;
        for (letter, expr) in numbers {
            let number = match &wrong {
                // Its text is not expanded.
                None => match self.math_argument(expr) {
                    Ok(number) => number.integer(),
                    Err(error) => {
                        wrong = Some(error);
                        0
                    }
                },
                Some(_) => 0,
            };
            *match letter {
                'n' => &mut flags.count,
                _ => &mut flags.begin,
            } = Some(number);
        }
        if let Some(error) = wrong {
            if error.fatal || self.jump.is_some() || !expands(text) {
                return Err(error);
            }
            self.forget(error);
        }
        Ok((flags, text))
    }

    fn side<'a>(&mut self, sub: &'a str, last: bool, alone: bool) -> Result<Side<'a>> {
        let (flags, expr) = self.take_flags(sub)?;
        Ok(Side {
            flags,
            expr,
            last,
            alone,
        })
    }

    /// The number of a subscript that has no flags, after the attempt to find
    /// some.
    pub(super) fn flagless_integer(&mut self, sub: &str, fds: &Descriptors) -> Result<i64> {
        let (_, expr) = self.take_flags(sub)?;
        self.integer(expr, fds)
    }

    /// The key that follows the flags of a subscript.
    pub(super) fn flagless_key(&mut self, sub: &str, fds: &Descriptors) -> Result<Vec<u8>> {
        let (_, key) = self.take_flags(sub)?;
        self.association_key(key, fds)
    }

    /// Where a part starts. zsh forgets an error in that too when it goes on
    /// to expand the text behind the comma.
    fn before(
        &mut self,
        found: Result<(i64, Option<i64>)>,
        last: Option<&str>,
    ) -> Result<(i64, Option<i64>)> {
        let expanded = last.is_some_and(|last| expands(Flags::split(last).1));
        match found {
            Err(error) if !error.fatal && self.jump.is_none() && expanded => {
                self.forget(error);
                Ok((0, None))
            }
            result => result,
        }
    }

    pub(super) fn integer(&mut self, expr: &str, fds: &Descriptors) -> Result<i64> {
        let (expr, rest) = params::index_expression(expr);
        let text = self.scalar_in_mode(expr, fds, expansion::Mode::HereDoc)?;
        let text = String::from_utf8_lossy(&text);
        // A comma from an expansion ends the expression and makes no range.
        let first = params::subscript_range(&text).map_or(&*text, |(first, _)| first);
        let Some(rest) = rest else {
            return Ok(self.math_argument(first)?.integer());
        };
        self.scalar_in_mode(rest, fds, expansion::Mode::HereDoc)?;
        let found = if first.is_empty() {
            Err(Fault::error(OPERAND_MISSING))
        } else {
            self.math_argument(first)
        };
        match found {
            Err(error) if error.message == OPERAND_MISSING => {
                let multibyte = self.options.contains_id(opt!("multibyte"));
                Err(arithmetic::expected("operand", rest, multibyte))
            }
            found => Ok(found?.integer()),
        }
    }

    /// One endpoint, counted from one, and where a word ends.
    fn position(
        &mut self,
        data: &Data,
        side: &Side<'_>,
        fds: &Descriptors,
    ) -> Result<(i64, Option<i64>)> {
        let Side { flags, last, .. } = side;
        let word = flags.word && matches!(data, Data::Scalar(_));
        if let Some(search) = flags.search {
            return self.search(data, side, search, word, fds);
        }
        let mut index = self.integer(side.expr, fds)?;
        if index >= 0 && self.options.contains_id(opt!("ksharrays")) {
            index = index.saturating_add(1);
        }
        let Data::Scalar(value) = data else {
            return Ok((index, None));
        };
        if !word {
            // zsh keeps an index before the start apart from a valid offset.
            let len = data.length() as i64;
            let outside = index < 0 && index.saturating_add(len) < 0;
            return Ok((index.saturating_sub(if outside { len } else { 0 }), None));
        }
        let text = params::characters(value);
        let words = self.words(&text, flags);
        let count = words.count();
        if index < 0 {
            index = index.saturating_add(count + 1);
        }
        // An index outside the words takes the nearest one.
        let index = index.clamp(1, count.max(1)) as usize;
        let found = words.iter().nth(index - 1).filter(|w| w.start < text.len());
        Ok(match found {
            None => (0, None),
            Some(word) if *last => (word.end as i64, None),
            Some(word) => (word.start as i64 + 1, side.alone.then_some(word.end as i64)),
        })
    }

    fn words<'t>(&mut self, text: &'t [Vec<u8>], flags: &Flags) -> Words<'t> {
        Words {
            text,
            separator: flags.separator.as_deref().map(params::characters),
            ifs: params::characters(&self.ifs()),
        }
    }

    fn search(
        &mut self,
        data: &Data,
        side: &Side<'_>,
        search: char,
        word: bool,
        fds: &Descriptors,
    ) -> Result<(i64, Option<i64>)> {
        let flags = &side.flags;
        let count = flags.count.unwrap_or(1);
        let reverse = search.is_ascii_uppercase() != (count < 0);
        let nth = count.unsigned_abs().max(1) - 1;
        let begin = flags.begin.map(|n| if n > 0 { n - 1 } else { n });
        let mut key = self.search_pattern(side.expr, flags.exact, fds)?;
        let scalar = match data {
            Data::Scalar(value) if !word => Some(value),
            _ => None,
        };
        if scalar.is_some() {
            key.insert(if side.last { 0 } else { key.len() }, b'*');
        }
        // A pattern that does not compile matches nothing.
        let pattern = self.compile_pattern(&key).ok();
        let matches = |text: &[u8]| pattern.as_ref().is_some_and(|p| p.matches(text));

        if let Some(value) = scalar {
            let text = params::characters(value);
            let len = text.len() as i64;
            let missing = if reverse { 0 } else { len + 1 };
            let begin = match begin {
                Some(n) if n < 0 => n.saturating_add(len),
                Some(n) => n,
                None if reverse => len,
                None => 0,
            };
            // Only the default start of a reverse search is the end itself.
            if begin < 0 || len == 0 || begin >= len && !(reverse && flags.begin.is_none()) {
                return Ok((missing, None));
            }
            let begin = begin as usize;
            // Decode once where possible: each candidate is then a slice.
            let decoded = std::str::from_utf8(value)
                .is_ok()
                .then(|| pattern::chars(value));
            let test = |&at: &usize| match (&decoded, &pattern) {
                (_, None) => false,
                (Some(all), Some(pattern)) if all.len() == text.len() => {
                    pattern.matches_chars(if side.last { &all[..at] } else { &all[at..] })
                }
                _ if side.last => matches(&text[..at].concat()),
                _ => matches(&text[at..].concat()),
            };
            let found = if reverse {
                (0..=begin).rev().filter(test).nth(nth as usize)
            } else {
                (begin..=text.len()).filter(test).nth(nth as usize)
            };
            return Ok((
                found.map_or(missing, |at| at as i64 + i64::from(!side.last)),
                None,
            ));
        }

        let text;
        let fields;
        let (elements, words) = match data {
            Data::Array(values) => (values, None),
            data => {
                text = params::characters(&data.clone().scalar());
                let words = self.words(&text, flags);
                fields = words.fields();
                (&fields, Some(words))
            }
        };
        let len = elements.len() as i64;
        if len == 0 && words.is_none() {
            return Ok((i64::from(!reverse), None));
        }
        let begin = match begin {
            Some(n) if n < 0 => n.saturating_add(len),
            Some(n) => n,
            None if reverse => len - 1,
            None => 0,
        };
        if begin < 0 && reverse {
            return Ok((0, None));
        }
        if begin >= len && !reverse {
            return Ok((len + 1, None));
        }
        let hit = |&at: &usize| matches(&elements[at]);
        let found = if !(0..len).contains(&begin) {
            None
        } else if reverse {
            (0..=begin as usize).rev().filter(hit).nth(nth as usize)
        } else {
            (begin as usize..elements.len())
                .filter(hit)
                .nth(nth as usize)
        };
        let Some(words) = words else {
            let missing = if reverse || begin < 0 { 0 } else { len + 1 };
            return Ok((found.map_or(missing, |at| at as i64 + 1), None));
        };
        // zsh counts the empty fields in the search, and not in this walk.
        let word = |n: usize| words.iter().nth(n).filter(|w| w.start < words.text.len());
        let Some(at) = found else {
            // A search that starts outside the fields goes through none.
            let outside = side.last && !(0..len).contains(&begin);
            let end = word(0).filter(|_| outside);
            return Ok((end.map_or(0, |w| w.start as i64 - 1), None));
        };
        if side.last {
            // The range ends just before the next word.
            return Ok((word(at + 1).map_or(-1, |w| w.start as i64 - 1), None));
        }
        Ok(word(at).map_or((0, None), |w| {
            let len = params::characters(&elements[at]).len();
            (
                w.start as i64 + 1,
                side.alone.then_some((w.start + len) as i64),
            )
        }))
    }

    fn search_pattern(&mut self, expr: &str, exact: bool, fds: &Descriptors) -> Result<Vec<u8>> {
        if !exact {
            return Ok(self
                .parameter_pattern(expr, fds, expansion::PatternUse::Subscript)?
                .0);
        }
        Ok(self
            .scalar_in_mode(expr, fds, expansion::Mode::HereDoc)?
            .into_iter()
            .flat_map(|byte| [b'\\', byte])
            .collect())
    }

    /// Whether a search of an association finds an entry.
    pub(super) fn finds_entry(
        &mut self,
        map: Arc<params::Association>,
        sub: &str,
        fds: &Descriptors,
    ) -> Result<bool> {
        let found = self.association_subscript(map, sub, Want::Keys, fds)?;
        Ok(found.is_some_and(|found| !matches!(found, Data::Scalar(_)) && found.length() > 0))
    }

    pub fn subscript(&mut self, data: Data, sub: &str, fds: &Descriptors) -> Result<Option<Data>> {
        self.subscript_as(data, sub, Want::Default, fds, &mut Data::default())
    }

    /// `absent` becomes what the place counts as when there is nothing.
    pub(super) fn subscript_as(
        &mut self,
        data: Data,
        sub: &str,
        want: Want,
        fds: &Descriptors,
        absent: &mut Data,
    ) -> Result<Option<Data>> {
        if matches!(sub, "@" | "*") {
            return Ok(Some(data));
        }
        if let Data::Association(map) = data {
            return self.association_subscript(map, sub, want, fds);
        }
        // An index whose error is forgotten counts as zero.
        *absent = nothing_at(&data);
        let reach = self.reach_or_number(&data, sub, want, fds, absent)?;
        *absent = reach.absent(&data);
        Ok(reach.read(&data))
    }

    /// What the first subscript of `${(P)name[...]}` selects as the name. A
    /// range of an array stands for the whole of it.
    pub(super) fn name_subscript(
        &mut self,
        data: Data,
        sub: &str,
        fds: &Descriptors,
    ) -> Result<Option<Data>> {
        if !matches!(data, Data::Array(_)) || matches!(sub, "@" | "*") {
            return self.subscript(data, sub, fds);
        }
        let reach = self.reach(&data, sub, Want::Default, fds)?;
        Ok(match reach.kind {
            Kind::Element | Kind::Number => reach.read(&data),
            Kind::Range | Kind::Nowhere => Some(data),
        })
    }

    fn association_subscript(
        &mut self,
        map: Arc<params::Association>,
        sub: &str,
        want: Want,
        fds: &Descriptors,
    ) -> Result<Option<Data>> {
        let (flags, sub) = self.take_flags(sub)?;
        let Some(mut search) = flags.search else {
            let key = self.association_key(sub, fds)?;
            return Ok(map
                .get(&key)
                .cloned()
                .map(|value| Data::Scalar(if want == Want::Keys { key } else { value })));
        };
        if flags.count.is_some_and(|count| count < 0) {
            search = if search.is_ascii_lowercase() {
                search.to_ascii_uppercase()
            } else {
                search.to_ascii_lowercase()
            };
        }
        let many = search.is_ascii_uppercase();
        let limit = if many { usize::MAX } else { 1 };
        if matches!(search, 'k' | 'K') {
            let key = self.association_key(sub, fds)?;
            let mut selected = Vec::new();
            for (k, v) in map.iter() {
                let hit = if pattern::plain(k) {
                    k == &key
                } else {
                    self.compile_pattern(k).is_ok_and(|pat| pat.matches(&key))
                };
                if hit {
                    selected.push((k.clone(), v.clone()));
                    if !many {
                        break;
                    }
                }
            }
            return Ok(Some(if many || !selected.is_empty() {
                Data::user_association(map.subset(selected))
            } else {
                Data::default()
            }));
        }
        let key = self.search_pattern(sub, flags.exact, fds)?;
        let Ok(pattern) = self.compile_pattern(&key) else {
            // zsh falls back to the first value without an error.
            let first = map.values().next().cloned().unwrap_or_default();
            return Ok(Some(Data::Scalar(first)));
        };
        let by_value = matches!(search, 'r' | 'R');
        let selected: Vec<_> = map
            .iter()
            .filter(|(field, value)| pattern.matches(if by_value { value } else { field }))
            .take(limit)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // Uppercase searches return a collection even for zero hits.
        // RC_EXPAND_PARAM distinguishes that from an empty scalar.
        if !many && selected.is_empty() {
            return Ok(Some(Data::default()));
        }
        Ok(Some(
            if by_value || matches!(want, Want::Values | Want::Both) {
                Data::user_association(map.subset(selected))
            } else {
                Data::Array(selected.into_iter().map(|(k, _)| k).collect())
            },
        ))
    }
}

/// What a place in front of `data` counts as.
pub(super) fn nothing_at(data: &Data) -> Data {
    Reach {
        start: -1,
        end: 0,
        kind: Kind::Nowhere,
    }
    .absent(data)
}

/// The element at `at`, which counts from the end when it is negative.
fn from_end(at: i64, len: usize) -> i64 {
    if at < 0 {
        at.saturating_add(len as i64)
    } else {
        at
    }
}

impl Reach {
    /// The first element, when there is one.
    pub(super) fn element(&self, len: usize) -> Option<usize> {
        let at = from_end(self.start - i64::from(self.kind == Kind::Number), len);
        usize::try_from(at)
            .ok()
            .filter(|&at| at < len && self.kind != Kind::Nowhere)
    }

    pub(super) fn is_number(&self) -> bool {
        self.kind == Kind::Number
    }

    /// The same part as a subscript that has nothing to work out.
    pub(super) fn text(&self, ksh: bool) -> String {
        let start = self.start + i64::from(self.start >= 0 && !ksh);
        match self.kind {
            Kind::Nowhere => "0".into(),
            Kind::Number => self.start.to_string(),
            Kind::Element => start.to_string(),
            Kind::Range => format!("{start},{}", self.end - i64::from(self.end > 0 && ksh)),
        }
    }

    /// Before an array there are no words, after it there is an empty one.
    pub(super) fn absent(&self, data: &Data) -> Data {
        match data {
            Data::Array(values) if self.kind == Kind::Nowhere => {
                Data::Array(vec![Vec::new(); usize::from(values.is_empty())])
            }
            _ => Data::default(),
        }
    }

    /// Whether the part starts before the end of an array.
    pub(super) fn begins_within(&self, len: usize) -> bool {
        // zsh compares without a sign: only -1 passes among the negatives.
        (-1..len as i64).contains(&(self.start - i64::from(self.kind == Kind::Number)))
    }

    /// Whether `name` has something to assign here.
    pub(super) fn check(&self, name: &str) -> Result<()> {
        if self.kind == Kind::Nowhere {
            return Err(Fault::error(format!(
                "{name}: assignment to invalid subscript range"
            )));
        }
        Ok(())
    }

    pub(super) fn read(&self, data: &Data) -> Option<Data> {
        if self.kind == Kind::Number {
            let mut start = self.start;
            if start < 0 && matches!(data, Data::Array(_)) {
                start = from_end(start, data.length() + 1);
            }
            return Some(Data::Scalar(start.to_string().into_bytes()));
        }
        if self.kind == Kind::Nowhere {
            return None;
        }
        Some(match data {
            Data::Array(values) => {
                let len = values.len();
                let start = from_end(self.start, len);
                if self.kind == Kind::Element {
                    let value = values.get(usize::try_from(start).ok()?)?;
                    return Some(Data::Scalar(value.clone()));
                }
                let end = if self.end < 0 {
                    from_end(self.end, len) + 1
                } else {
                    self.end
                };
                // A range outside the array still gives one empty element.
                Data::Array(if end <= start {
                    Vec::new()
                } else if start < 0 {
                    vec![Vec::new()]
                } else if start >= len as i64 {
                    vec![Vec::new(); usize::from(end > start + 1)]
                } else {
                    values[start as usize..end.min(len as i64) as usize].to_vec()
                })
            }
            data => {
                let Data::Scalar(value) = data else {
                    return None;
                };
                let text = std::str::from_utf8(value).ok().filter(|t| !t.is_ascii());
                let len = text.map_or(value.len(), |text| text.chars().count());
                let start = from_end(self.start, len).max(0);
                let mut end = from_end(self.end, len);
                if self.end < 0 {
                    end += 1;
                }
                let end = end.min(len as i64);
                if end <= start {
                    return Some(Data::Scalar(Vec::new()));
                }
                let offset = |at: i64| match text {
                    Some(text) => text
                        .char_indices()
                        .nth(at as usize)
                        .map_or(value.len(), |(at, _)| at),
                    None => at as usize,
                };
                Data::Scalar(value[offset(start)..offset(end)].to_vec())
            }
        })
    }

    /// Put `data` in the place of the selected part of `current`.
    pub(super) fn write(
        &self,
        name: &str,
        current: &mut Data,
        data: Data,
        append: bool,
        ksh: bool,
    ) -> Result<()> {
        let invalid = || Fault::error(format!("{name}: assignment to invalid subscript range"));
        self.check(name)?;
        let numbered = self.kind == Kind::Number && !ksh;
        let (mut start, mut end) = (self.start, self.end);
        if let Data::Scalar(value) = current {
            let text = params::characters(value);
            let len = text.len() as i64;
            if append {
                if end <= 0 {
                    end = end.saturating_add(len + 1);
                }
                start = end;
            }
            if numbered {
                start -= 1;
                end -= 1;
            }
            let start = from_end(start, text.len()).clamp(0, len) as usize;
            let end = if end < 0 {
                match from_end(end, text.len()) {
                    at if at < 0 => 0,
                    at => at + 1,
                }
            } else {
                end
            }
            .min(len) as usize;
            *value = [text[..start].concat(), data.scalar(), text[end..].concat()].concat();
            return Ok(());
        }
        let Data::Array(values) = current else {
            return Err(invalid());
        };
        let len = values.len();
        let mut replacement = match data {
            Data::Scalar(value) => {
                let mut value = value;
                if append {
                    // The slice stands for its last element.
                    start = if end > 0 { end - 1 } else { end };
                    if self.kind == Kind::Number {
                        value.splice(0..0, self.start.to_string().into_bytes());
                    } else if let Ok(at) = usize::try_from(from_end(start, len))
                        && let Some(old) = values.get(at)
                    {
                        value.splice(0..0, old.iter().copied());
                    }
                }
                vec![value]
            }
            data => {
                if append {
                    if end > 0 {
                        start = end;
                        end -= 1;
                    } else {
                        end = end.saturating_add(len as i64);
                        start = end + 1;
                    }
                }
                data.fields()
            }
        };
        if numbered {
            if start > 0 {
                start -= 1;
            }
            end -= 1;
        }
        let start = from_end(start, len).max(0);
        let end = if end < 0 {
            (from_end(end, len) + 1).max(0)
        } else {
            end
        }
        .max(start);
        let start = start as usize;
        if !bounds::room_for_elements(len, start) {
            return Err(invalid());
        }
        if start > values.len() {
            values.resize(start, Vec::new());
        }
        let end = end.min(values.len() as i64) as usize;
        values.splice(start..end.max(start), replacement.drain(..));
        Ok(())
    }
}
