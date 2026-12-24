// Follows zsh Src/Zle/computil.c. Sven Wischnowsky's notice applies.
// See THIRD-PARTY-NOTICES.md.
use super::{Specs, split_spec, unescape_spec};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Default, Clone)]
struct Scope {
    set: String,
    group: String,
}
impl Scope {
    /// The set or group name in front of tags and opt_args keys.
    fn label(&self, name: &str) -> String {
        [self.group.as_str(), self.set.as_str()]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or_else(|| name.to_owned(), |s| format!("{s}-{name}"))
    }
    fn excluded(&self, used: &BTreeSet<&str>, name: &str, all: &str) -> bool {
        used.contains(name)
            || used.contains(all)
            || [self.set.as_str(), self.group.as_str()]
                .iter()
                .filter(|s| !s.is_empty())
                .any(|s| {
                    // "set--x" addresses option "-x" in "set", even if
                    // another group has the literal name "set--x".
                    !s.contains("--") && used.contains(*s)
                        || used.contains(format!("{s}-{name}").as_str())
                        || used.contains(format!("{s}-{all}").as_str())
                })
    }
}

#[derive(Clone)]
struct Argument {
    scope: Scope,
    description: String,
    action: String,
    optional: bool,
    restrict: usize,
    until: Option<String>,
    exclude: Vec<String>,
    /// The words it can stand for: from `min`, when every optional argument
    /// before it is missing, to its own number.
    min: usize,
    /// Its number is written in the rule, so nothing moves it.
    direct: bool,
}

fn arguments(mut tail: &str) -> Vec<Argument> {
    let mut args = Vec::new();
    while let Some(rest) = tail.strip_prefix(':') {
        let (until, rest) = if let Some(pattern) = rest.strip_prefix('*') {
            let (pat, tail) = split_spec(pattern, ":");
            (Some(pat.to_owned()), tail.strip_prefix(':').unwrap_or(tail))
        } else {
            (None, rest)
        };
        let body = rest.trim_start_matches(':');
        let restrict = rest.len() - body.len();
        let optional = restrict > 0 && until.is_none();
        let (description, rest) = split_spec(body, ":");
        let body = rest.strip_prefix(':').unwrap_or(rest);
        let (action, next) = match body.chars().next() {
            Some(open @ ('{' | '(')) => {
                crate::expansion::balanced(body, open, if open == '{' { '}' } else { ')' })
                    .ok()
                    .map(|n| body.split_at(n))
                    .unwrap_or_else(|| split_spec(body, ":"))
            }
            _ => split_spec(body, ":"),
        };
        args.push(Argument {
            scope: Scope::default(),
            description: unescape_spec(description),
            action: action.replace("\\:", ":"),
            optional,
            restrict,
            until,
            exclude: vec![],
            min: 0,
            direct: false,
        });
        tail = next;
    }
    args
}

#[derive(Clone, Copy, PartialEq)]
enum Attachment {
    Next,
    Direct,
    Either,
    OptionalEquals,
    Equals,
}

#[derive(Clone)]
struct OptionRule {
    scope: Scope,
    attachment: Attachment,
    description: String,
    args: Vec<Argument>,
    hidden: bool,
    repeat: bool,
    exclude: Vec<String>,
    /// The place among the rules: options are offered in this order.
    place: usize,
}

impl OptionRule {
    /// The tag of its argument `index`, which counts from 0.
    fn argument_tag(&self, name: &str, index: usize) -> String {
        let name = name.replace(':', "\\:");
        self.scope.label(&if self.args[index].until.is_some() {
            format!("option{name}-rest")
        } else {
            format!("option{name}-{}", index + 1)
        })
    }

    fn bucket(&self) -> usize {
        match self.attachment {
            Attachment::Next => 0,
            Attachment::Direct => 1,
            Attachment::Either => 2,
            Attachment::OptionalEquals | Attachment::Equals => 3,
        }
    }

    fn accepts_next(&self) -> bool {
        !matches!(self.attachment, Attachment::Direct | Attachment::Equals)
    }
}

#[derive(Default, Clone)]
struct Rules {
    options: BTreeMap<String, OptionRule>,
    alternate: BTreeMap<String, Vec<OptionRule>>,
    positional: BTreeMap<usize, Argument>,
    rest: Option<Argument>,
    next: usize,
    count: usize,
}

impl Rules {
    fn add(&mut self, s: &str, scope: &Scope, mutually_exclusive: &[String]) {
        let (exclude, s) = s
            .strip_prefix('(')
            .and_then(|s| s.split_once(')'))
            .unwrap_or(("", s));
        let hidden = s.starts_with('!');
        let s = s.strip_prefix('!').unwrap_or(s);
        let repeat = s.starts_with('*');
        let s = s.strip_prefix('*').unwrap_or(s);
        let exclude = exclude
            .split_whitespace()
            .map(str::to_owned)
            .chain(mutually_exclusive.iter().cloned())
            .collect::<Vec<_>>();
        if s.starts_with(['+', '-']) && s.len() > 1 {
            let (name, tail) = split_spec(s, "[:");
            let (description, tail) = tail
                .strip_prefix('[')
                .and_then(|tail| tail.split_once(']'))
                .unwrap_or(("", tail));
            let (name, attachment) = [
                ("=-", Attachment::Equals),
                ("=", Attachment::OptionalEquals),
                ("+", Attachment::Either),
                ("-", Attachment::Direct),
            ]
            .into_iter()
            .find_map(|(suffix, kind)| {
                name.strip_suffix(suffix)
                    .filter(|n| n.len() > 1 && !n.ends_with('\\'))
                    .map(|n| (n, kind))
            })
            .unwrap_or((name, Attachment::Next));
            let names =
                if let Some(rest) = name.strip_prefix("-+").or_else(|| name.strip_prefix("+-")) {
                    vec![format!("-{rest}"), format!("+{rest}")]
                } else {
                    vec![name.to_string()]
                };
            for name in names {
                let rule = OptionRule {
                    scope: scope.clone(),
                    attachment,
                    description: description.into(),
                    args: arguments(tail),
                    hidden,
                    repeat,
                    exclude: exclude.clone(),
                    place: self.count,
                };
                self.count += 1;
                let name = unescape_spec(&name);
                match self.options.entry(name) {
                    std::collections::btree_map::Entry::Occupied(entry) => {
                        self.alternate
                            .entry(entry.key().clone())
                            .or_default()
                            .push(rule);
                    }
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(rule);
                    }
                }
            }
        } else {
            let (pos, tail) = split_spec(s, ":");
            let Some(mut arg) = arguments(tail).into_iter().next() else {
                return;
            };
            arg.scope = scope.clone();
            arg.exclude = exclude;
            if repeat {
                self.rest = Some(arg);
            } else {
                let direct = !pos.is_empty();
                let Some(pos) = (if pos.is_empty() {
                    self.next.checked_add(1)
                } else {
                    pos.parse().ok()
                }) else {
                    return;
                };
                self.next = pos;
                arg.direct = direct;
                self.positional.insert(pos, arg);
                let mut optional = 0;
                for (number, arg) in &mut self.positional {
                    arg.min = if arg.direct {
                        *number
                    } else {
                        number - optional
                    };
                    optional += usize::from(arg.optional);
                }
            }
        }
    }

    /// The rule for the argument `number`. One that is excluded passes its
    /// words on to the next.
    fn positional_at(
        &self,
        mut number: usize,
        used: &BTreeSet<&str>,
    ) -> Option<(usize, &Argument)> {
        for (&n, arg) in &self.positional {
            if arg.scope.excluded(used, &n.to_string(), ":") {
                number += 1;
            } else if arg.min <= number && number <= n {
                return Some((n, arg));
            }
        }
        None
    }

    /// What can stand at the argument `number`: its rule, those after it as
    /// long as the ones before are optional, and then the rest.
    fn candidates(&self, number: usize, used: &BTreeSet<&str>) -> Vec<(Option<usize>, &Argument)> {
        let rest = self
            .rest
            .as_ref()
            .filter(|arg| !arg.scope.excluded(used, "*", ":"))
            .map(|arg| (None, arg));
        let Some((first, _)) = self.positional_at(number, used) else {
            return rest.into_iter().collect();
        };
        let mut found = vec![];
        let mut with_rest = true;
        for (&n, arg) in self.positional.range(first..) {
            if arg.min > first {
                break;
            }
            found.push((Some(n), arg));
            // The last one can have been given already, in the place of an
            // optional one before it.
            let given =
                n == number && arg.min < n && self.positional.range(n + 1..).next().is_none();
            with_rest &= arg.optional || given;
        }
        if with_rest {
            found.extend(rest);
        }
        found
    }

    // Decode a complete option word. Prefer the full name over a possible stack.
    fn options_in<'a>(&'a self, word: &str, stacking: bool) -> Vec<(&'a str, usize)> {
        // A lone `-` is an argument, also when it is an option of the rules.
        if !word.starts_with(['-', '+']) || word.len() < 2 {
            return vec![];
        }
        if let Some((name, _)) = self.options.get_key_value(word) {
            return vec![(name, word.len())];
        }
        if let Some((name, _)) = self.options.iter().rev().find(|(name, rule)| {
            word.strip_prefix(name.as_str())
                .is_some_and(|rest| match rule.attachment {
                    Attachment::Direct | Attachment::Either => true,
                    Attachment::Equals | Attachment::OptionalEquals => rest.starts_with('='),
                    Attachment::Next => false,
                })
        }) {
            return vec![(name, name.len())];
        }
        let mut options = vec![];
        if stacking && !word.starts_with("--") {
            let sign = &word[..1];
            for (i, c) in word[1..].char_indices() {
                let Some((name, rule)) = self.options.get_key_value(&format!("{sign}{c}")) else {
                    return vec![];
                };
                options.push((name.as_str(), i + 1 + c.len_utf8()));
                // The argument of any other kind is the rest of the word.
                if !rule.args.is_empty() && rule.attachment != Attachment::Next {
                    break;
                }
            }
        }
        options
    }

    fn resolve(&self, line: &CommandLine, all: &Rules, spec: &mut Specs) -> bool {
        let CommandLine {
            words,
            current,
            prefix,
            stacking,
            terminators,
            nonarg,
        } = *line;
        let mut used = BTreeSet::new();
        let mut positional = 1;
        let mut pending: VecDeque<(Vec<u8>, String, &Argument)> = VecDeque::new();
        let mut after_option = 1;
        let mut rest_start = 1;
        let mut active = true;
        let mut after_optional = false;
        for (i, w) in words
            .iter()
            .enumerate()
            .take(current.saturating_sub(1))
            .skip(1)
        {
            if let Some((name, _, arg)) = pending.front() {
                spec.option_values
                    .entry(name.clone())
                    .or_default()
                    .push(w.clone());
                after_optional = arg.optional;
                if arg.until.as_ref().is_none_or(|p| pattern_matches(p, w)) {
                    pending.pop_front();
                }
                if pending.is_empty() {
                    after_option = i + 1;
                    rest_start = after_option;
                }
                continue;
            }
            after_optional = false;
            let word = String::from_utf8_lossy(w);
            if active && (terminators > 0 && word == "--" || terminators > 1 && word == "-") {
                active = false;
                continue;
            }
            let opts = if active {
                self.options_in(&word, stacking)
            } else {
                vec![]
            };
            if opts.is_empty() {
                if active && !all.options_in(&word, stacking).is_empty() {
                    return false;
                }
                if active && nonarg.is_some_and(|p| p.matches(w)) {
                    continue;
                }
                if self.positional.is_empty()
                    && self.rest.is_none()
                    && !word.starts_with(['-', '+'])
                {
                    return false;
                }
                if nonarg.is_some() {
                    active = false;
                }
                if let Some(arg) = self.positional.get(&positional).or(self.rest.as_ref()) {
                    used.extend(arg.exclude.iter().map(String::as_str));
                    if self.positional.contains_key(&positional) {
                        rest_start = i + 1;
                    }
                }
                positional += 1;
                spec.line.push(w.clone());
            }
            for (name, end) in opts {
                after_option = i + 1;
                rest_start = after_option;
                let rule = &self.options[name];
                let rule = if rule.scope.excluded(&used, name, "-") {
                    self.alternate
                        .get(name)
                        .and_then(|alts| {
                            alts.iter()
                                .find(|opt| !opt.scope.excluded(&used, name, "-"))
                        })
                        .unwrap_or(rule)
                } else {
                    rule
                };
                if !rule.repeat {
                    used.insert(name);
                }
                used.extend(rule.exclude.iter().map(String::as_str));
                let values = spec
                    .option_values
                    .entry(rule.scope.label(name).into_bytes())
                    .or_default();
                let inline = &word[end..];
                let mut args = rule.args.iter().enumerate();
                if !inline.is_empty() && !rule.args.is_empty() {
                    args.next();
                    values.push(
                        inline
                            .strip_prefix('=')
                            .filter(|_| {
                                matches!(
                                    rule.attachment,
                                    Attachment::Equals | Attachment::OptionalEquals
                                )
                            })
                            .unwrap_or(inline)
                            .as_bytes()
                            .to_vec(),
                    );
                } else if !rule.accepts_next() {
                    continue;
                }
                pending.extend(args.map(|(i, a)| {
                    (
                        rule.scope.label(name).into_bytes(),
                        rule.argument_tag(name, i),
                        a,
                    )
                }));
            }
        }
        spec.has_positional = !self.positional.is_empty() || self.rest.is_some();
        let mut normal = true;
        let mut offer = active;
        let mut no_letters = false;
        let mut own = None;
        let mut current_opts = self.options_in(prefix, stacking);
        // `--file` alone, where `--file=` takes the value in the same word or
        // in the next one, is an argument as long as no word follows it.
        if let [(name, _)] = current_opts[..]
            && name == prefix
            && (!stacking || name.chars().count() > 2)
            && self.options[name].attachment == Attachment::OptionalEquals
            && words.len() <= current
        {
            current_opts.clear();
        }
        if current_opts.is_empty()
            && all
                .options_in(prefix, stacking)
                .iter()
                .any(|(_, end)| *end < prefix.len())
            && pending.is_empty()
        {
            return false;
        }
        let current_word = words.get(current.saturating_sub(1));
        if let Some((name, tag, arg)) = pending.front() {
            if let Some(w) = current_word {
                let values = spec.option_values.entry(name.clone()).or_default();
                values.push(w.clone());
            }
            spec.actions
                .push((arg.description.clone(), arg.action.clone(), tag.clone()));
            // An optional argument can be left out: the next may stand here.
            for (arg, (_, tag, next)) in pending.iter().zip(pending.iter().skip(1)) {
                if !arg.2.optional {
                    break;
                }
                spec.actions
                    .push((next.description.clone(), next.action.clone(), tag.clone()));
            }
            if arg.restrict > 0 && arg.until.is_some() {
                let end = words
                    .iter()
                    .skip(current.saturating_sub(1))
                    .position(|w| arg.until.as_ref().is_some_and(|p| pattern_matches(p, w)))
                    .map_or(words.len(), |i| current + i);
                spec.range = Some(after_option..end);
            }
            offer = arg.optional || after_optional;
            normal = pending.iter().all(|(_, _, arg)| arg.optional);
        } else if active && let Some(&(name, end)) = current_opts.last() {
            normal = false;
            let exact = current_opts.len() == 1;
            let full = matches!(&prefix[end..], "" | "=");
            for &(name, _) in &current_opts {
                let rule = &self.options[name];
                let label = rule.scope.label(name).into_bytes();
                spec.option_values.entry(label).or_default();
                // The word can still become a longer option, so it takes only
                // options of one letter away.
                used.extend(rule.exclude.iter().map(String::as_str).filter(|name| {
                    let long = name.starts_with(['-', '+']) && name.chars().count() > 2;
                    !long && *name != "-"
                }));
                no_letters |= rule.exclude.iter().any(|name| name == "-");
                let long = name.chars().count() != 2;
                let value = !rule.args.is_empty()
                    && (rule.attachment != Attachment::Equals || prefix[end..].starts_with('='));
                let again = exact
                    && (long
                        || if value {
                            rule.attachment == Attachment::Next
                        } else {
                            !stacking
                        });
                if again {
                    own = Some(name);
                } else if !rule.repeat {
                    used.insert(name);
                }
            }
            let rule = &self.options[name];
            if stacking && full && name.chars().count() == 2 && name != "--" {
                let next = exact && rule.attachment == Attachment::Next && !rule.args.is_empty();
                spec.single = Some(if next { "next" } else { "" });
            }
            let direct = matches!(rule.attachment, Attachment::Direct | Attachment::Either)
                || rule.attachment == Attachment::OptionalEquals
                    && (stacking || words.len() > current);
            let equal = matches!(
                rule.attachment,
                Attachment::Equals | Attachment::OptionalEquals
            ) && prefix[end..].starts_with('=');
            if (direct || equal)
                && let Some(arg) = rule.args.first()
            {
                spec.ignored = end + usize::from(equal);
                let label = rule.scope.label(name).into_bytes();
                let values = spec.option_values.entry(label).or_default();
                values.push(prefix[spec.ignored..].into());
                spec.actions.push((
                    arg.description.clone(),
                    arg.action.clone(),
                    rule.argument_tag(name, 0),
                ));
            }
        }
        // The word that is completed is an argument as well.
        if pending.is_empty()
            && (!active || current_opts.is_empty())
            && let Some(w) = current_word
        {
            spec.line.push(w.clone());
        }
        let candidates = if normal {
            self.candidates(positional, &used)
        } else {
            vec![]
        };
        for (number, arg) in candidates {
            if number.is_none() && arg.restrict > 0 {
                let start = if arg.restrict == 1 {
                    after_option
                } else {
                    rest_start
                };
                spec.range = Some(start..words.len());
                offer &= start >= current.saturating_sub(1);
            }
            let tag = number.map_or_else(
                || "argument-rest".to_owned(),
                |number| format!("argument-{number}"),
            );
            spec.actions.push((
                arg.description.clone(),
                arg.action.clone(),
                arg.scope.label(&tag),
            ));
        }
        let mut any_left = false;
        if offer && !used.contains("-") {
            let mut rules: Vec<_> = self
                .options
                .iter()
                .flat_map(|(name, rule)| {
                    let more = self.alternate.get(name).into_iter().flatten();
                    std::iter::once(rule)
                        .chain(more)
                        .map(move |rule| (name, rule))
                })
                .collect();
            rules.sort_by_key(|(_, rule)| rule.place);
            for (name, rule) in rules {
                let extends =
                    spec.single.is_some() && name.len() > prefix.len() && name.starts_with(prefix);
                if own != Some(name.as_str())
                    && (no_letters && name.chars().count() == 2
                        || !extends && rule.scope.excluded(&used, name, "-"))
                {
                    continue;
                }
                any_left = true;
                if !rule.hidden {
                    let mut row = name.replace(':', "\\:");
                    if !rule.description.is_empty() {
                        row = format!("{row}:{}", rule.description);
                    }
                    let bucket = &mut spec.buckets[rule.bucket()];
                    if !bucket.contains(&row.as_bytes().to_vec()) {
                        bucket.push(row.into_bytes());
                    }
                    if let Some(arg) = rule.args.first() {
                        spec.option_actions.insert(
                            name.as_bytes().into(),
                            (
                                arg.description.clone(),
                                arg.action.clone(),
                                rule.argument_tag(name, 0),
                            ),
                        );
                    }
                }
            }
        }
        // Every option is used up: the word is as long as it can get.
        if spec.single.is_some() && !any_left {
            spec.single = None;
            spec.complete = true;
        }
        true
    }
}

pub(super) struct CommandLine<'a> {
    pub words: &'a [Vec<u8>],
    pub current: usize,
    pub prefix: &'a str,
    pub stacking: bool,
    pub terminators: usize,
    pub nonarg: Option<&'a crate::pattern::Pattern>,
}

pub(super) fn resolve(raw: &[Vec<u8>], line: CommandLine, spec: &mut Specs) -> crate::Result<bool> {
    let mut shared = Rules::default();
    let mut sets = vec![];
    let mut all = Rules::default();
    let mut scope = Scope::default();
    let mut exclusions = vec![];
    let mut rules = raw.iter();
    while let Some(token) = rules.next() {
        let token = super::text(token)?;
        if matches!(token, "-" | "+") {
            let Some(label) = rules.next() else {
                return Ok(false);
            };
            let label = super::text(label)?;
            let exclusive = label.strip_prefix('(').and_then(|s| s.strip_suffix(')'));
            let name = exclusive.unwrap_or(label);
            if token == "-" {
                sets.push(shared.clone());
                scope = Scope {
                    set: name.into(),
                    group: String::new(),
                };
                exclusions.clear();
            } else {
                exclusions.clear();
                scope.set.clear();
                scope.group = name.into();
            }
            if exclusive.is_some() {
                exclusions.push(name.to_string());
            }
        } else if token != ":" {
            if scope.set.is_empty() {
                shared.add(token, &scope, &exclusions);
                for set in &mut sets {
                    set.add(token, &scope, &exclusions);
                }
            } else {
                sets.last_mut().unwrap().add(token, &scope, &exclusions);
            }
            all.add(token, &scope, &exclusions);
        }
    }
    if sets.is_empty() {
        sets.push(shared);
    }
    let mut any = false;
    for set in sets.iter().rev() {
        let mut result = Specs::default();
        if !set.resolve(&line, &all, &mut result) {
            continue;
        }
        any = true;
        for (bucket, rows) in spec.buckets.iter_mut().zip(result.buckets) {
            for row in rows {
                if !bucket.contains(&row) {
                    bucket.push(row);
                }
            }
        }
        for action in result.actions {
            if !spec.actions.contains(&action) {
                spec.actions.push(action);
            }
        }
        spec.range = spec.range.take().or(result.range);
        spec.single = spec.single.or(result.single);
        spec.ignored = spec.ignored.max(result.ignored);
        spec.has_positional |= result.has_positional;
        spec.complete |= result.complete;
        spec.option_values.extend(result.option_values);
        spec.option_actions.extend(result.option_actions);
        spec.line = result.line;
    }
    Ok(any)
}

fn pattern_matches(pattern: &str, word: &[u8]) -> bool {
    crate::pattern::Pattern::compile(pattern.as_bytes(), true, Default::default())
        .is_ok_and(|p| p.matches(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(rules: &[&str], words: &[&str]) -> Specs {
        complete_at(rules, words, words.len(), true)
    }

    fn complete_at(rules: &[&str], words: &[&str], current: usize, stacking: bool) -> Specs {
        let bytes = |v: &[&str]| {
            v.iter()
                .map(|s| s.as_bytes().to_owned())
                .collect::<Vec<_>>()
        };
        let mut spec = Specs::default();
        let line = CommandLine {
            words: &bytes(words),
            current,
            prefix: words[current - 1],
            stacking,
            terminators: 1,
            nonarg: None,
        };
        assert!(resolve(&bytes(rules), line, &mut spec).unwrap());
        spec
    }

    #[test]
    fn a_stack_selects_its_set_and_excludes_options_of_either_sign() {
        let rules = [
            "-v",
            "-",
            "build",
            "(+q)-c",
            "+q",
            "-o=:[output]:_files",
            "-",
            "query",
            "-l",
        ];
        let spec = complete(&rules, &["tool", "-vc", "-"]);
        assert!(spec.buckets[0].is_empty());
        assert_eq!(spec.buckets[3], [b"-o".to_vec()]);
        let spec = complete(&rules, &["tool", "-vc", "-o=dir"]);
        assert_eq!(spec.ignored, 3);
        assert_eq!(spec.actions[0].1, "_files");
    }

    fn tags(spec: &Specs) -> Vec<&str> {
        spec.actions.iter().map(|(_, _, tag)| &**tag).collect()
    }

    fn lines(rows: &[Vec<u8>]) -> Vec<&str> {
        rows.iter()
            .map(|row| std::str::from_utf8(row).unwrap())
            .collect()
    }

    #[test]
    fn an_optional_argument_lets_the_next_ones_stand_in_its_place() {
        let rules = ["::first:_a", "::step:_b", "::last:_c"];
        let spec = complete(&rules, &["seq", ""]);
        assert_eq!(tags(&spec), ["argument-1", "argument-2", "argument-3"]);
        let spec = complete(&rules, &["seq", "1", ""]);
        assert_eq!(tags(&spec), ["argument-2", "argument-3"]);
        let rules = ["1::signal:_s", "*:process:_p"];
        let spec = complete(&rules, &["kill", ""]);
        assert_eq!(tags(&spec), ["argument-1", "argument-rest"]);
        let spec = complete(&["1:one:_1", "2:two:_2", "*:more:_m"], &["x", ""]);
        assert_eq!(tags(&spec), ["argument-1"]);
        // An excluded argument passes its words on.
        let spec = complete(&["(1)-n", "1:one:_1", "2:two:_2"], &["x", "-n", ""]);
        assert_eq!(tags(&spec), ["argument-2"]);
        // The last one was given in the place of the optional one before it.
        let rules = ["::one:_1", ":two:_2", "*:more:_m"];
        let spec = complete(&rules, &["x", "1", ""]);
        assert_eq!(tags(&spec), ["argument-2", "argument-rest"]);
        // Of an option as well.
        let rules = ["-o::one:_1::two:_2", "-q", ":first:_a"];
        let spec = complete(&rules, &["x", "-o", ""]);
        assert_eq!(tags(&spec), ["option-o-1", "option-o-2", "argument-1"]);
        assert_eq!(spec.range, None);
        let rules = ["-o::one:_1:two:_2", "-q", ":first:_a"];
        let spec = complete(&rules, &["x", "-o", "a", ""]);
        assert_eq!(tags(&spec), ["option-o-2"]);
        assert_eq!(lines(&spec.buckets[0]), ["-q"]);
    }

    #[test]
    fn the_completed_word_is_in_line_and_opt_args() {
        let rules = ["-u:user:_u", "-n", "*: :->normal"];
        let spec = complete(&rules, &["sudo", "gi"]);
        assert_eq!(lines(&spec.line), ["gi"]);
        let spec = complete(&rules, &["sudo", "-n", "git", "com"]);
        assert_eq!(lines(&spec.line), ["git", "com"]);
        let spec = complete(&rules, &["sudo", "-u", "me"]);
        assert!(spec.line.is_empty());
        assert_eq!(spec.option_values[&b"-u"[..]], [b"me".to_vec()]);
        let spec = complete(&rules, &["sudo", "-n"]);
        assert!(spec.option_values.contains_key(&b"-n"[..]));
    }

    #[test]
    fn a_whole_option_is_no_argument_and_takes_others_away() {
        let rules = ["-a[A]", "-b[B]", "(-a)-c[C]", "*:file:_f"];
        let spec = complete(&rules, &["x", "-c"]);
        assert!(spec.actions.is_empty());
        assert_eq!(lines(&spec.buckets[0]), ["-b:B"]);
        assert_eq!(spec.single, Some(""));
        let spec = complete(&rules, &["x", "-bc"]);
        assert_eq!(spec.single, None);
        assert!(spec.complete);
        // Letters go on after one whose argument is the next word.
        let spec = complete(&["-a:arg:_a", "-b[B]", "-c[C]"], &["x", "-ab"]);
        assert_eq!(spec.single, Some(""));
        assert_eq!(lines(&spec.buckets[0]), ["-c:C"]);
    }

    #[test]
    fn an_option_with_an_equals_sign_takes_the_word_when_another_follows() {
        let rules = ["--file=:file:_f", "*:rest:_r"];
        for stacking in [false, true] {
            let spec = complete_at(&rules, &["x", "--file"], 2, stacking);
            assert_eq!(tags(&spec), ["argument-rest"]);
            let spec = complete_at(&rules, &["x", "--file", "y"], 2, stacking);
            assert_eq!(tags(&spec), ["option--file-1"]);
        }
    }

    #[test]
    fn an_option_that_excludes_all_options_leaves_the_longer_ones() {
        let rules = ["(-)-h[H]", "-b[B]", "--long[L]"];
        let spec = complete(&rules, &["x", "-h"]);
        assert_eq!(lines(&spec.buckets[0]), ["--long:L"]);
    }

    #[test]
    fn options_with_a_colon_twice_and_hidden_ones() {
        let rules = [
            "-d[plain]",
            "-d\\:-[with]:module:_m",
            "!-r",
            "-r[run]",
            "-a[one]",
            "-a[two]",
        ];
        let spec = complete(&rules, &["perl", "-"]);
        assert_eq!(
            lines(&spec.buckets[0]),
            ["-d:plain", "-r:run", "-a:one", "-a:two"]
        );
        assert_eq!(lines(&spec.buckets[1]), ["-d\\::with"]);
        let spec = complete(&rules, &["perl", "-d:De"]);
        assert_eq!(tags(&spec), ["option-d\\:-1"]);
        assert_eq!(spec.ignored, 3);
        let spec = complete(&["-[login]", "1:user:_u"], &["su", "-"]);
        assert_eq!(tags(&spec), ["argument-1"]);
        assert_eq!(lines(&spec.buckets[0]), ["-:login"]);
        let spec = complete(&["-x:*:command:_c"], &["x", "-x", ""]);
        assert_eq!(tags(&spec), ["option-x-rest"]);
    }

    #[test]
    fn rest_action_sees_its_word_range_and_preserves_inner_colons() {
        let spec = complete(
            &["-v", "1:target:_targets", "*:::file:{print \"$a:$b\"}"],
            &["tool", "-v", "project", "a", ""],
        );
        assert_eq!(spec.range, Some(3..5));
        assert_eq!(
            spec.actions,
            [(
                "file".into(),
                "{print \"$a:$b\"}".into(),
                "argument-rest".into()
            )]
        );
    }

    #[test]
    fn tags_and_option_values_name_their_set() {
        let rules = [
            "-e",
            "-",
            "one",
            "-o:file:_files",
            "*:number:(1 2)",
            "-",
            "two",
            "*:letter:(a b)",
        ];
        let tags = |words: &[&str]| -> Vec<String> {
            let actions = complete(&rules, words).actions;
            actions.into_iter().map(|(_, _, tag)| tag).collect()
        };
        assert_eq!(
            tags(&["tool", ""]),
            ["two-argument-rest", "one-argument-rest"]
        );
        assert_eq!(tags(&["tool", "-o", ""]), ["one-option-o-1"]);
        let spec = complete(&rules, &["tool", "-e", "-o", "x", ""]);
        let keys: Vec<_> = spec.option_values.into_keys().collect();
        assert_eq!(keys, [b"-e".to_vec(), b"one--o".to_vec()]);
    }
}
