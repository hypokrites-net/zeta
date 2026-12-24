// Follows zsh Src/Zle/compctl.c. Paul Falstad's notice applies.
// See THIRD-PARTY-NOTICES.md.
//! Command-specific completion rules shared by ordinary ZLE and compcall.
use super::*;

/// The flags without an argument, in the order a listing prints them.
const PLAIN: &str = "fcqovbAIFpEjrzBRGudeNOZUnQmw/";
/// The flags with an argument, in the order a listing prints them.
const VALUED: &str = "MVJkKXYyPSgslhW";

#[derive(Clone, Default)]
pub(crate) struct Control {
    /// One bit for each letter of `PLAIN`.
    plain: u32,
    values: BTreeMap<char, String>,
    /// -H: how many events back, and the pattern.
    history: Option<(i32, String)>,
    /// -1 or -2.
    unique: Option<char>,
    /// -t: when the rules after this one are tried as well.
    retry: Option<char>,
    branches: Vec<(Vec<Vec<Test>>, Control)>,
    alternative: Option<Alternative>,
}

#[derive(Clone)]
enum Alternative {
    Default,
    Rule(Box<Control>),
}

/// The rules of the shell. An unset special rule is the one zsh starts with.
#[derive(Clone, Default)]
pub(crate) struct Controls {
    names: BTreeMap<String, Arc<Control>>,
    /// The newest pattern comes first.
    patterns: Vec<(String, Arc<Control>)>,
    command: Option<Arc<Control>>,
    default: Option<Arc<Control>>,
    first: Option<Arc<Control>>,
    /// The global match specifications, `compctl -M`.
    matchers: Vec<String>,
}

fn bit(flag: char) -> u32 {
    PLAIN.find(flag).map_or(0, |i| 1 << i)
}

fn quote(s: &str) -> String {
    String::from_utf8_lossy(&expansion::display_quoted(s.as_bytes(), true, false)).into_owned()
}

/// A command name is shown with backslashes before its special characters.
fn quote_name(s: &str) -> String {
    quote(&String::from_utf8_lossy(&expansion::quote_bytes(
        s.as_bytes(),
    )))
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            _ => out.push(c),
        }
    }
    out
}

fn failure(text: impl Into<String>) -> Fault {
    Fault {
        builtin: Some("compctl"),
        ..Fault::error(text)
    }
}

impl Control {
    fn has(&self, flag: char) -> bool {
        self.plain & bit(flag) != 0
    }

    /// The flags as a listing shows them: -e only next to -d.
    fn shown(&self) -> u32 {
        if self.has('d') {
            self.plain
        } else {
            self.plain & !bit('e')
        }
    }

    fn listing(&self, list: bool) -> String {
        let mut line = String::new();
        let mut plain = self.shown();
        if plain != 0 || self.unique.is_some() {
            line.push_str(" -");
            let both = bit('R') | bit('G');
            if plain & both == both {
                line.push('a');
                plain &= !both;
            }
            line.extend(PLAIN.chars().filter(|&c| plain & bit(c) != 0));
            line.extend(self.unique);
        }
        if let Some(retry) = self.retry {
            line.push_str(" -t");
            line.push(retry);
        }
        for flag in VALUED.chars() {
            if let Some(value) = self.values.get(&flag) {
                line.push_str(&format!(" -{flag} {}", quote(value)));
            }
        }
        if let Some((events, pattern)) = &self.history {
            line.push_str(&format!(" -H {events} {}", quote(pattern)));
        }
        for (i, (condition, rule)) in self.branches.iter().enumerate() {
            line.push_str(if i == 0 { " -x '" } else { " - '" });
            for (i, all) in condition.iter().enumerate() {
                if i > 0 {
                    line.push_str(" , ");
                }
                for (i, test) in all.iter().enumerate() {
                    if i > 0 {
                        line.push(' ');
                    }
                    test.show(&mut line);
                }
            }
            line.push('\'');
            line.push_str(&rule.listing(list));
        }
        if list && !self.branches.is_empty() {
            line.push_str(" --")
        }
        match &self.alternative {
            None => {}
            Some(Alternative::Default) => line.push_str(" +"),
            Some(Alternative::Rule(rule)) => {
                line.push_str(" +");
                line.push_str(&rule.listing(list));
            }
        }
        line
    }
}

impl Controls {
    pub(crate) fn keys(&self) -> impl Iterator<Item = &String> {
        self.names.keys().chain(self.patterns.iter().map(|p| &p.0))
    }

    fn special(&self, flag: char) -> Arc<Control> {
        let (rule, plain) = match flag {
            'C' => (&self.command, bit('c')),
            'D' => (&self.default, bit('f')),
            _ => (&self.first, 0),
        };
        rule.clone().unwrap_or_else(|| {
            Arc::new(Control {
                plain,
                retry: (plain != 0).then_some('n'),
                ..Control::default()
            })
        })
    }

    fn remove_pattern(&mut self, pattern: &str) {
        self.patterns.retain(|(name, _)| name != pattern);
    }
}

/// The words of a compctl call while its flags are read.
struct Reader<'a> {
    words: &'a [&'a str],
    at: usize,
    list: bool,
    list_matchers: bool,
    remove: bool,
    /// The special rules named: C, D, T.
    special: Vec<char>,
    warnings: Vec<String>,
}

impl<'a> Reader<'a> {
    fn word(&self) -> Option<&'a str> {
        self.words.get(self.at).copied()
    }

    /// Read the flags of one rule. A rule of an extended completion
    /// (`nested`) ends at its `-` or `--`.
    fn rule(&mut self, sh: &Shell<'_>, nested: bool, mut default: bool) -> Result<Control> {
        if !nested
            && self.word() == Some("+")
            && !self
                .words
                .get(self.at + 1)
                .is_some_and(|w| w.len() > 1 && w.starts_with('-'))
        {
            self.at += 1;
            self.at += usize::from(self.word().is_some_and(|w| w.starts_with('-')));
            self.remove = true;
            return Ok(Control::default());
        }
        let mut done: Vec<Control> = vec![];
        let mut rule = Control::default();
        let mut to_default = false;
        let mut ready = false;
        'words: while !ready
            && let Some(word) = self.word()
            && word.starts_with('-')
            && (word.len() > 1 || nested)
        {
            // The end of a nested rule stays for the caller.
            if nested && matches!(word, "-" | "-+" | "--") {
                ready = true;
                break;
            }
            let mut flags = word[1..].chars();
            while let Some(flag) = flags.next() {
                let mut value = |missing: &str| -> Result<String> {
                    let rest = std::mem::replace(&mut flags, "".chars()).as_str();
                    if !rest.is_empty() {
                        return Ok(rest.to_owned());
                    }
                    self.at += 1;
                    self.words
                        .get(self.at)
                        .map(|w| w.to_string())
                        .ok_or_else(|| failure(format!("{missing} expected after -{flag}")))
                };
                match flag {
                    'a' => rule.plain |= bit('R') | bit('G'),
                    _ if PLAIN.contains(flag) => rule.plain |= bit(flag),
                    't' => {
                        let value = value("retry specification")?;
                        let mut chars = value.chars();
                        rule.retry = match chars.next() {
                            Some(c @ ('+' | 'n' | '-' | 'x')) => Some(c),
                            c => {
                                let c = c.map(String::from).unwrap_or_default();
                                return Err(failure(format!(
                                    "invalid retry specification character `{c}'"
                                )));
                            }
                        };
                        if !chars.as_str().is_empty() {
                            return Err(failure(format!(
                                "too many retry specification characters: `{}'",
                                chars.as_str()
                            )));
                        }
                    }
                    'k' | 'K' | 'P' | 'S' | 'g' | 's' | 'l' | 'h' | 'W' => {
                        let value = value(match flag {
                            'k' => "variable name",
                            'K' => "function name",
                            'g' => "glob pattern",
                            's' => "command string",
                            'l' | 'h' => "command name",
                            'W' => "path",
                            _ => "string",
                        })?;
                        rule.values.insert(flag, value);
                    }
                    'X' | 'Y' | 'J' | 'V' => {
                        let value = value(if matches!(flag, 'X' | 'Y') {
                            "string"
                        } else {
                            "group name"
                        })?;
                        // -V marks the group unsorted, whatever -J follows.
                        let flag = if flag == 'J' && rule.values.contains_key(&'V') {
                            'V'
                        } else {
                            flag
                        };
                        for other in match flag {
                            'X' => "Y",
                            'Y' => "X",
                            _ => "JV",
                        }
                        .chars()
                        {
                            rule.values.remove(&other);
                        }
                        rule.values.insert(flag, value);
                    }
                    'y' => match value("function/variable") {
                        Ok(value) => {
                            rule.values.insert(flag, value);
                        }
                        Err(e) => {
                            self.at -= 1;
                            self.warnings.push(e.message);
                        }
                    },
                    '1' | '2' => rule.unique = Some(flag),
                    'M' if self.list => self.list_matchers = true,
                    'M' => {
                        let value = value("matching specification")?;
                        check_matcher(sh, &value)?;
                        rule.values.insert(flag, value);
                    }
                    'H' => {
                        let events = value("number")?;
                        self.at += 1;
                        let Some(pattern) = self.word() else {
                            return Err(failure("missing pattern after -H"));
                        };
                        let pattern = if pattern == "*" { "" } else { pattern };
                        rule.history = Some((leading_number(&events).max(0), pattern.into()));
                    }
                    'C' | 'D' | 'T' => {
                        if nested || !done.is_empty() {
                            let kind = match flag {
                                'C' => "command",
                                'D' => "default",
                                _ => "first",
                            };
                            return Err(failure(format!(
                                "misplaced {kind} completion (-{flag}) flag"
                            )));
                        }
                        default |= flag == 'D';
                        if !self.special.contains(&flag) {
                            self.special.push(flag);
                        }
                    }
                    'L' if nested || !done.is_empty() => {
                        return Err(failure("invalid use of -L flag"));
                    }
                    'L' => self.list = true,
                    'x' => {
                        self.at += 1;
                        if self.word().is_none() {
                            return Err(failure("condition expected after -x"));
                        }
                        if nested {
                            return Err(failure("recursive extended completion not allowed"));
                        }
                        self.branches(sh, &mut rule, default)?;
                        ready = true;
                        break;
                    }
                    _ => return Err(failure(format!("bad option: -{flag}"))),
                }
            }
            self.at += 1;
            if self.word() == Some("+") {
                // Another rule, for when this one finds nothing.
                self.at += 1;
                ready = false;
                self.check_special(nested || !done.is_empty())?;
                done.push(std::mem::take(&mut rule));
                if self
                    .word()
                    .is_none_or(|w| !w.starts_with('-') || matches!(w, "-" | "--"))
                {
                    if default {
                        self.warnings
                            .push("recursive xor'd default completions not allowed".into());
                    } else {
                        to_default = true;
                    }
                    break 'words;
                }
            }
        }
        if !ready && !nested && self.word().is_some_and(|w| w.starts_with('-')) {
            self.at += 1;
        }
        self.check_special(nested || !done.is_empty())?;
        let mut alternative = None;
        if to_default {
            alternative = Some(Alternative::Default);
        } else if done.is_empty() || !default || rule.plain != 0 || !rule.values.is_empty() {
            done.push(rule);
        }
        for mut rule in done.into_iter().rev() {
            if rule.plain & (bit('e') | bit('d')) == 0 {
                rule.plain |= bit('e');
            }
            rule.alternative = alternative;
            alternative = Some(Alternative::Rule(Box::new(rule)));
        }
        match alternative {
            Some(Alternative::Rule(rule)) => Ok(*rule),
            _ => Ok(Control::default()),
        }
    }

    fn check_special(&self, later: bool) -> Result<()> {
        if !later && !self.list && self.special.len() > 1 {
            return Err(failure("can't set -D, -T, and -C simultaneously"));
        }
        Ok(())
    }

    /// Read `condition flags - condition flags ... --` after -x.
    fn branches(&mut self, sh: &Shell<'_>, rule: &mut Control, default: bool) -> Result<()> {
        loop {
            let condition = parse_condition(self.word().unwrap_or(""))?;
            self.at += 1;
            let branch = self.rule(sh, true, default)?;
            rule.branches.push((condition, branch));
            let last = self.at + 1 >= self.words.len();
            match self.word() {
                None if !self.special.is_empty() => return Ok(()),
                Some("--") => break,
                Some("-" | "-+") if !last => {
                    self.at += 1;
                    if self.word() == Some("--") {
                        break;
                    }
                }
                _ => return Err(failure("missing command names")),
            }
        }
        // The caller steps over the `--`.
        Ok(())
    }
}

fn check_matcher(sh: &Shell<'_>, value: &str) -> Result<()> {
    let mut matchers = Matchers::default();
    for spec in value.split_ascii_whitespace() {
        matchers.add(sh, spec).map_err(|e| Fault {
            builtin: Some("compctl"),
            ..e
        })?;
    }
    Ok(())
}

#[derive(Default)]
struct LegacyMatches {
    matches: Matches,
    found: bool,
    unconditional: bool,
}

struct Search<'a> {
    fds: &'a Descriptors,
    result: &'a mut LegacyMatches,
    remaining: usize,
    count: usize,
    entries: usize,
}

impl Search<'_> {
    fn add(&mut self, group: Group) -> bool {
        for entry in &group.entries {
            if retain_candidate(
                self.entries,
                &mut self.remaining,
                entry.word.len() + entry.display.len(),
            )
            .is_none()
            {
                return false;
            }
            self.entries += 1;
            self.count += usize::from(!display_only(entry));
        }
        self.result.matches.add(group);
        true
    }
}

fn candidate(word: String) -> Candidate {
    Candidate {
        alignment: None,
        ignored_suffix: String::new(),
        quoted: false,
        auto_slash: word.ends_with('/'),
        add_space: !word.ends_with(['/', '\\']),
        display: word.clone(),
        quoted_display: None,
        explicit_display: false,
        kind: "no",
        target_kind: "no",
        hidden: false,
        line: false,
        ending: super::Ending::default(),
        raw: super::Raw::default(),
        keep_quote: false,
        word,
    }
}

pub(super) fn plain_matches(words: Vec<String>) -> Matches {
    Matches {
        groups: vec![Group {
            name: "default".into(),
            legacy_duplicates: Some(Duplicates::Remove),
            entries: words.into_iter().map(candidate).collect(),
            ..Group::default()
        }],
    }
}

fn matcher_context(ctx: &Context, matchers: &Matchers, files: bool) -> Context {
    let mut probe = ctx.clone();
    if !matchers.rules.is_empty() || !matchers.anchors.is_empty() {
        let keep = if files {
            probe
                .prefix
                .rfind(|c| c == '/' || cfg!(windows) && c == '\\')
                .map_or(0, |i| i + 1)
        } else {
            0
        };
        probe.prefix.truncate(keep);
        probe.suffix.clear();
    }
    probe
}

fn nested_context(ctx: &Context, range: &Range<usize>, cmd: &str) -> Option<Context> {
    if !range.contains(&ctx.current) {
        return None;
    }
    let mut inner = ctx.clone();
    inner.words = ctx.words[range.clone()].to_vec();
    inner.current -= range.start;
    if !cmd.is_empty() {
        inner.words.insert(0, cmd.into());
        inner.current += 1;
    }
    Some(inner)
}

impl Shell<'_> {
    pub(crate) fn compctl(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let words = args
            .iter()
            .map(|v| std::str::from_utf8(v).map_err(|_| failure("invalid compctl argument")))
            .collect::<Result<Vec<_>>>()?;
        if let Some((&"-M", specs)) = words.split_first()
            && !specs.iter().any(|w| w.starts_with('-'))
        {
            for spec in specs {
                check_matcher(self, spec)?;
            }
            self.controls.matchers = specs.iter().map(|w| w.to_string()).collect();
            // zsh 5.9.3 gives 1 for a definition it accepted, too.
            return Ok(1);
        }
        let mut reader = Reader {
            words: &words,
            at: 0,
            list: false,
            list_matchers: false,
            remove: false,
            special: vec![],
            warnings: vec![],
        };
        let rule = reader.rule(self, false, false);
        for warning in std::mem::take(&mut reader.warnings) {
            self.warn_builtin("compctl", warning, fds);
        }
        let rule = rule?;
        let names = words.get(reader.at..).unwrap_or_default();
        let Reader {
            list,
            list_matchers,
            remove,
            special,
            ..
        } = reader;
        let extended = self.options.contains_id(opt!("extendedglob"));
        let is_pattern = |name: &str| glob::magic(name.as_bytes(), extended);
        if !list && (!names.is_empty() || !special.is_empty()) {
            let controls = &mut *self.controls;
            if remove {
                for name in names {
                    if is_pattern(name) {
                        controls.remove_pattern(name);
                    } else {
                        controls.names.remove(&unescape(name));
                    }
                }
                return Ok(0);
            }
            let rule = Some(Arc::new(rule));
            match special.first() {
                Some('C') => controls.command = rule,
                Some('D') => controls.default = rule,
                Some(_) => controls.first = rule,
                None => {
                    for name in names {
                        let rule = rule.clone().unwrap_or_default();
                        if is_pattern(name) {
                            controls.remove_pattern(name);
                            controls.patterns.insert(0, (name.to_string(), rule));
                        } else {
                            controls.names.insert(unescape(name), rule);
                        }
                    }
                }
            }
            if !special.is_empty() && !names.is_empty() {
                self.warn_builtin("compctl", "extraneous commands ignored".into(), fds);
            }
            return Ok(0);
        }

        let mut out = String::new();
        let mut show = |name: &str, rule: &Control, pattern: bool| {
            let flags = rule.listing(list);
            let shown = if pattern {
                quote(name)
            } else {
                quote_name(name)
            };
            if list {
                let dash = if name.starts_with(['-', '+']) {
                    " -"
                } else {
                    ""
                };
                out.push_str(&format!("compctl{flags}{dash} {shown}\n"));
            } else {
                out.push_str(&format!("{shown}{flags}\n"));
            }
        };
        let mut missing = vec![];
        let every = names.is_empty() && special.is_empty() && !list_matchers;
        let mask = if every { rule.shown() } else { 0 };
        let wanted = |rule: &Control| mask == 0 || rule.shown() & mask != 0;
        if every {
            for (name, rule) in self.controls.patterns.iter().filter(|(_, r)| wanted(r)) {
                show(name, rule, true);
            }
            for (name, rule) in self.controls.names.iter().filter(|(_, r)| wanted(r)) {
                show(name, rule, false);
            }
        }
        for name in names {
            if is_pattern(name) {
                match self.controls.patterns.iter().find(|(n, _)| n == name) {
                    Some((name, rule)) => show(name, rule, true),
                    None => missing.push(name.to_string()),
                }
            } else {
                let name = unescape(name);
                match self.controls.names.get(&name) {
                    Some(rule) => show(&name, rule, false),
                    None => missing.push(name),
                }
            }
        }
        for (flag, name) in [('C', "COMMAND"), ('D', "DEFAULT"), ('T', "FIRST")] {
            let rule = self.controls.special(flag);
            if special.contains(&flag) || every && wanted(&rule) {
                let flags = rule.listing(list);
                out.push_str(&if list {
                    format!("compctl -{flag}{flags}\n")
                } else {
                    format!("{name}{flags}\n")
                });
            }
        }
        if (every || list_matchers) && !self.controls.matchers.is_empty() {
            out.push_str(if list { "compctl -M" } else { "MATCH" });
            for spec in &self.controls.matchers {
                out.push_str(&format!(" '{spec}'"));
            }
            out.push('\n');
        }
        if !out.is_empty() {
            platform::file(fds, 1)?.write_all(out.as_bytes())?;
        }
        for name in &missing {
            self.warn_builtin("compctl", format!("no compctl defined for {name}"), fds);
        }
        Ok(i32::from(!missing.is_empty()))
    }

    pub(crate) fn compcall(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let Some(editor) = self.editor.as_ref().filter(|e| e.matches.is_some()) else {
            return Err(Fault {
                builtin: Some("compcall"),
                ..Fault::error("can only be called from completion function")
            });
        };
        let mut ctx = self.completion_context(&editor.line, false);
        ctx.prefix = self.setting("PREFIX", "");
        ctx.suffix = self.setting("SUFFIX", "");
        let (mut top, mut default) = (false, false);
        for flag in args.iter().flat_map(|a| a.iter().skip(1)) {
            match flag {
                b'T' => top = true,
                b'D' => default = true,
                _ => {}
            }
        }
        let (found, matches, _) = self.legacy_matches(&ctx, top, default, fds)?;
        if let Some(matches) = matches
            && let Some(editor) = self.editor.as_mut()
            && let Some(active) = editor.matches.as_mut()
        {
            let mut added = false;
            for group in matches.groups {
                added |= !group.entries.is_empty();
                active.add(group);
            }
            if added {
                self.update_completion_state(&ctx.prefix, &ctx.suffix, "");
            }
        }
        Ok(i32::from(found))
    }

    /// The rules for the command of `ctx`: every pattern that matches it, up
    /// to one without -t-, then the one with its name.
    fn command_rules(&self, command: &str) -> Vec<Arc<Control>> {
        let base = command.rsplit('/').next().unwrap_or(command);
        let mut rules = vec![];
        for (pattern, rule) in &self.controls.patterns {
            if let Ok(pattern) = self.compile_pattern(pattern.as_bytes())
                && (pattern.matches(command.as_bytes()) || pattern.matches(base.as_bytes()))
            {
                rules.push(rule.clone());
                if rule.retry != Some('-') {
                    return rules;
                }
            }
        }
        let named = self.controls.names.get(command);
        rules.extend(named.or_else(|| self.controls.names.get(base)).cloned());
        rules
    }

    pub(super) fn legacy_matches(
        &mut self,
        ctx: &Context,
        top: bool,
        default: bool,
        fds: &Descriptors,
    ) -> Result<(bool, Option<Matches>, bool)> {
        let specs = self.controls.matchers.clone();
        let mut result = LegacyMatches::default();
        for spec in if specs.is_empty() {
            vec![String::new()]
        } else {
            specs
        } {
            let mut matchers = Matchers::default();
            matchers.add(self, &spec)?;
            result = LegacyMatches::default();
            let mut search = Search {
                fds,
                result: &mut result,
                remaining: CANDIDATE_BYTES,
                count: 0,
                entries: 0,
            };
            if !self.legacy_search(ctx, top, default, &matchers, &mut search, 0)? {
                return Ok((result.found, None, false));
            }
            if search.count != 0 {
                break;
            }
        }
        Ok((result.found, Some(result.matches), result.unconditional))
    }

    fn legacy_search(
        &mut self,
        ctx: &Context,
        top: bool,
        default: bool,
        matchers: &Matchers,
        search: &mut Search<'_>,
        depth: usize,
    ) -> Result<bool> {
        if depth >= 32 {
            return Ok(true);
        }
        let command = ctx.words.first().map_or("", String::as_str);
        let mut rules = if ctx.current == 0 {
            self.controls.command.iter().cloned().collect()
        } else {
            self.command_rules(command)
        };
        if default && ctx.current != 0 && rules.is_empty() {
            rules.extend(self.controls.default.clone());
        }
        if let Some(rule) = self.controls.first.clone().filter(|_| top) {
            search.result.found = true;
            let start = search.count;
            if !self.rule_matches(&rule, ctx, matchers, search, depth)? {
                return Ok(false);
            }
            if search.count != start {
                return Ok(true);
            }
        }
        if rules.is_empty() {
            return Ok(!default || self.add_default(ctx, matchers, search));
        }
        search.result.found = true;
        for rule in rules {
            if !self.rule_matches(&rule, ctx, matchers, search, depth)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn add_default(&self, ctx: &Context, matchers: &Matchers, search: &mut Search<'_>) -> bool {
        let source = if ctx.command_position(None) {
            Some('c')
        } else {
            None
        };
        let probe = matcher_context(ctx, matchers, source != Some('c'));
        let Some(mut words) = self.default_matches(&probe, source) else {
            return false;
        };
        if probe.prefix != ctx.prefix || probe.suffix != ctx.suffix {
            words.retain_mut(|word| {
                if let Some(matched) = matchers.complete(&ctx.prefix, &ctx.suffix, word) {
                    *word = matched;
                    true
                } else {
                    false
                }
            });
        }
        let mut group = plain_matches(words);
        search.add(group.groups.pop().unwrap_or_default())
    }

    fn rule_matches(
        &mut self,
        mut rule: &Control,
        ctx: &Context,
        matchers: &Matchers,
        search: &mut Search<'_>,
        depth: usize,
    ) -> Result<bool> {
        let start = search.count;
        loop {
            let mut selected = Condition::new(ctx);
            let mut active = rule;
            for (test, branch) in &rule.branches {
                if let Some(condition) = condition(self, ctx, test)? {
                    selected = condition;
                    active = branch;
                    break;
                }
            }
            let mut local = ctx.clone();
            let ignored = &ctx.prefix[..selected.offset];
            local.prefix.drain(..selected.offset);
            let mut chain = active;
            loop {
                let mut attempts = matchers.clone();
                if let Some(spec) = chain.values.get(&'M') {
                    attempts.add(self, spec)?;
                }
                let Some(mut group) = self.flag_matches(chain, &local, &attempts, search.fds)?
                else {
                    return Ok(false);
                };
                for entry in &mut group.entries {
                    if !display_only(entry) {
                        entry.word.insert_str(0, ignored);
                    }
                }
                if chain.has('U') && group.entries.iter().any(|entry| !display_only(entry)) {
                    search.result.unconditional = true;
                }
                if !search.add(group) {
                    return Ok(false);
                }
                if let Some(cmd) = chain.values.get(&'l')
                    && let Some(nested) = nested_context(&local, &selected.words, cmd)
                    && !self.legacy_search(&nested, true, true, &attempts, search, depth + 1)?
                {
                    return Ok(false);
                }
                if let Some(cmd) = chain.values.get(&'h')
                    && !self.quoted_rule(cmd, &local, &attempts, search, depth + 1)?
                {
                    return Ok(false);
                }
                match &chain.alternative {
                    Some(Alternative::Rule(next))
                        if !std::ptr::eq(chain, rule)
                            && (search.count == start || chain.retry == Some('+')) =>
                    {
                        chain = next;
                    }
                    _ => break,
                }
            }
            if search.count != start && rule.retry != Some('+') {
                return Ok(true);
            }
            match &rule.alternative {
                None => return Ok(true),
                Some(Alternative::Rule(next)) => rule = next,
                Some(Alternative::Default) => {
                    return if let Some(default) = self
                        .controls
                        .default
                        .clone()
                        .filter(|d| !std::ptr::eq(rule, &**d))
                    {
                        if depth >= 32 {
                            Ok(true)
                        } else {
                            self.rule_matches(&default, ctx, matchers, search, depth + 1)
                        }
                    } else {
                        Ok(self.add_default(ctx, matchers, search))
                    };
                }
            }
        }
    }

    fn quoted_rule(
        &mut self,
        cmd: &str,
        ctx: &Context,
        matchers: &Matchers,
        search: &mut Search<'_>,
        depth: usize,
    ) -> Result<bool> {
        let mut inner = ctx.clone();
        let start = ctx.prefix.rfind(char::is_whitespace).map_or(0, |i| {
            i + ctx.prefix[i..].chars().next().unwrap().len_utf8()
        });
        let end = ctx
            .suffix
            .find(char::is_whitespace)
            .unwrap_or(ctx.suffix.len());
        let before = &ctx.prefix[..start];
        let after = &ctx.suffix[end..];
        inner.prefix = ctx.prefix[start..].into();
        inner.suffix = ctx.suffix[..end].into();
        inner.words = before.split_whitespace().map(str::to_owned).collect();
        inner.current = inner.words.len();
        inner
            .words
            .push(format!("{}{}", inner.prefix, inner.suffix));
        inner
            .words
            .extend(after.split_whitespace().map(str::to_owned));
        let len = inner.words.len();
        let Some(inner) = nested_context(&inner, &(0..len), cmd) else {
            return Ok(true);
        };
        let mut result = LegacyMatches::default();
        let mut nested = Search {
            fds: search.fds,
            result: &mut result,
            remaining: search.remaining,
            count: 0,
            entries: search.entries,
        };
        if !self.legacy_search(&inner, true, true, matchers, &mut nested, depth)? {
            return Ok(false);
        }
        search.result.unconditional |= result.unconditional;
        for mut group in result.matches.groups {
            for entry in &mut group.entries {
                if !display_only(entry) {
                    entry.word.insert_str(0, before);
                    entry.word.push_str(after);
                    entry.keep_quote = ctx.quote.is_some();
                    entry.add_space = ctx.quote.is_none() && after.is_empty() && entry.add_space;
                    if !after.is_empty() {
                        entry.ending = super::Ending::default();
                    }
                }
            }
            if !search.add(group) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn flag_matches(
        &mut self,
        rule: &Control,
        ctx: &Context,
        matchers: &Matchers,
        fds: &Descriptors,
    ) -> Result<Option<Group>> {
        let value = |flag: char| rule.values.get(&flag).map(String::as_str);
        let (before, after) = (value('P').unwrap_or(""), value('S').unwrap_or(""));
        // What is typed may already hold the words of -P and -S.
        let mut inner = ctx.clone();
        if let Some(rest) = ctx.prefix.strip_prefix(before) {
            inner.prefix = rest.to_owned();
        } else if before.starts_with(&ctx.prefix) {
            inner.prefix.clear();
        } else if !rule.has('U') {
            return Ok(Some(Group::default()));
        }
        if let Some(rest) = ctx.suffix.strip_suffix(after) {
            inner.suffix = rest.to_owned();
        }
        let unconditional = rule.has('U');
        let mut probe = matcher_context(&inner, matchers, true);
        if unconditional {
            probe.prefix.clear();
            probe.suffix.clear();
        }
        let filtered =
            probe.prefix == inner.prefix && probe.suffix == inner.suffix && !unconditional;
        let mut results = Vec::new();

        // Files come from the directories of -W, or from the current one.
        let home = self.cwd.clone();
        let mut places = vec![home.clone()];
        if let Some(place) = value('W') {
            let listed = self.word_list(place)?;
            let named = match self.get(place) {
                Some(Data::Array(list)) => Some(list.to_vec()),
                Some(Data::Scalar(value)) if !value.is_empty() => Some(vec![value.to_vec()]),
                _ => None,
            };
            places = listed
                .or(named)
                .unwrap_or_else(|| vec![place.as_bytes().to_vec()])
                .iter()
                .map(|p| Ok(home.join(word::native(p)?)))
                .collect::<Result<_>>()?;
        }
        let mut words: Vec<Vec<u8>> = vec![];
        if rule.has('c') {
            let Some(names) = self.default_matches(&probe, Some('c')) else {
                return Ok(None);
            };
            if filtered {
                results.extend(names);
            } else {
                words.extend(names.into_iter().map(String::into_bytes));
            }
        }
        for place in places {
            self.cwd = place;
            let anchor = self.cwd_anchor.take();
            let mut run = || -> Result<Option<()>> {
                if rule.has('f') || rule.has('/') {
                    let Some(mut names) = self.default_matches(&probe, Some('f')) else {
                        return Ok(None);
                    };
                    if !rule.has('f') {
                        names.retain(|name| name.ends_with(['/', '\\']));
                    }
                    if filtered {
                        results.extend(names);
                    } else {
                        words.extend(names.into_iter().map(String::into_bytes));
                    }
                }
                for pattern in value('g').unwrap_or("").split_whitespace() {
                    self.generate(
                        pattern.as_bytes().into(),
                        pattern.as_bytes().into(),
                        &mut glob::Group::default(),
                        &mut words,
                        fds,
                    )?;
                }
                Ok(Some(()))
            };
            let done = run();
            self.cwd = home.clone();
            self.cwd_anchor = anchor;
            if done?.is_none() {
                return Ok(None);
            }
        }
        if let Some(list) = value('k') {
            words.extend(match self.word_list(list)? {
                Some(list) => list,
                None => self.get(list).unwrap_or_default().fields(),
            });
        }
        if let Some(source) = value('s') {
            let source = zeta_parse::decode_source(source.as_bytes());
            words.extend(self.expand_words(&zeta_parse::parameter_words(&source, ""), fds)?);
        }
        if let Some(function) = value('K')
            && self.functions.contains_key(function.as_bytes())
        {
            let typed = [ctx.prefix.clone().into(), ctx.suffix.clone().into()];
            self.legacy_function(function, &typed, ctx, fds)?;
            words.extend(self.get("reply").unwrap_or_default().fields());
        }
        if let Some((count, pattern)) = &rule.history {
            let pattern = if pattern.is_empty() {
                None
            } else {
                Some(self.compile_pattern(pattern.as_bytes())?)
            };
            words.extend(
                self.history
                    .completion_words(*count as usize)
                    .into_iter()
                    .filter(|word| {
                        !word.starts_with(b"'")
                            && !word.starts_with(b"\"")
                            && !word.starts_with(b"`")
                            && !word.starts_with(b"$")
                            && pattern.as_ref().is_none_or(|pattern| pattern.matches(word))
                    }),
            );
        }
        words.extend(self.shell_names(rule));
        for word in words {
            let word = String::from_utf8_lossy(&word);
            if unconditional {
                results.push(word.into_owned());
            } else if let Some(word) = matchers.complete(&inner.prefix, &inner.suffix, &word) {
                results.push(word);
            }
        }
        let mut entries: Vec<_> = results
            .into_iter()
            .map(|word| {
                let mut entry = candidate(format!("{before}{word}{after}"));
                entry.display = word;
                entry.quoted = rule.has('Q');
                if !after.is_empty() {
                    entry.add_space = false;
                    entry.auto_slash = false;
                    entry.ending.explicit = Some(after.chars().count());
                    entry.ending.remove = rule.has('q');
                }
                entry
            })
            .collect();
        let count = entries.len();
        if count == 0 {
            return Ok(Some(Group::default()));
        }
        if let Some(list) = value('y')
            && let Some(display) = self.legacy_display(list, &entries, ctx, fds)?
        {
            for entry in &mut entries {
                entry.hidden = true;
            }
            let lines = display.iter().any(|text| text.contains(&b'\n'));
            entries.extend(
                display.into_iter().map(|text| {
                    display_candidate(String::from_utf8_lossy(&text).into_owned(), lines)
                }),
            );
        }
        let explanation = if let Some(text) = value('Y') {
            let source = format!("\"{text}\"");
            Some(String::from_utf8_lossy(&self.scalar(&source, fds)?).into_owned())
        } else {
            value('X').map(str::to_owned)
        };
        let unsorted = value('V').is_some();
        let name = value('V').or_else(|| value('J'));
        let duplicates = match (rule.unique, unsorted, name.is_some()) {
            (Some('1'), true, _) => Duplicates::Consecutive,
            (Some('2'), _, true) => Duplicates::Keep,
            _ => Duplicates::Remove,
        };
        Ok(Some(Group {
            name: name.unwrap_or("default").into(),
            unsorted,
            legacy_duplicates: Some(duplicates),
            explanations: explanation
                .into_iter()
                .map(|text| (text, Some(count)))
                .collect(),
            entries,
            ..Group::default()
        }))
    }

    fn legacy_display(
        &mut self,
        list: &str,
        entries: &[Candidate],
        ctx: &Context,
        fds: &Descriptors,
    ) -> Result<Option<Vec<Vec<u8>>>> {
        if let Some(name) = list.strip_prefix('$') {
            return Ok(self.get(name).map(Data::fields));
        }
        if list.starts_with('(') {
            return self.word_list(list);
        }
        if self.functions.contains_key(list.as_bytes()) {
            let words: Vec<_> = entries
                .iter()
                .map(|entry| entry.word.as_bytes().to_vec())
                .collect();
            self.legacy_function(list, &words, ctx, fds)?;
            return Ok(self.get("reply").map(Data::fields));
        }
        Ok(None)
    }

    fn legacy_function(
        &mut self,
        name: &str,
        args: &[Vec<u8>],
        ctx: &Context,
        fds: &Descriptors,
    ) -> Result<i32> {
        let values = [
            (
                "words",
                Data::Array(
                    ctx.words
                        .iter()
                        .map(|word| word.as_bytes().to_vec())
                        .collect(),
                ),
            ),
            (
                "CURRENT",
                Data::Scalar((ctx.current + 1).to_string().into_bytes()),
            ),
        ];
        let saved = values
            .iter()
            .map(|&(name, _)| (name.to_owned(), self.snapshot(name)))
            .collect();
        for (name, data) in values {
            self.variables.insert(
                name.into(),
                Parameter {
                    data,
                    ..Parameter::default()
                },
            );
        }
        let started = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.matches.is_none());
        if started {
            self.editor.as_mut().unwrap().matches = Some(Matches::default());
        }
        let result = self.call_function(name.as_bytes(), args, fds);
        if started && let Some(editor) = self.editor.as_mut() {
            editor.matches = None;
        }
        self.restore(saved);
        result
    }

    /// The words of a literal `(a b c)`, or None for the name of something.
    fn word_list(&self, value: &str) -> Result<Option<Vec<Vec<u8>>>> {
        let Some(list) = value.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
            return Ok(None);
        };
        let source = zeta_parse::decode_source(list.as_bytes());
        zeta_parse::parameter_words(&source, "")
            .into_iter()
            .map(|v| expansion::unquote(v.as_bytes(), false))
            .collect::<Result<Vec<_>>>()
            .map(Some)
    }

    /// The keys or elements of a parameter of zsh/parameter.
    fn table_words(&self, table: &str) -> Vec<Vec<u8>> {
        match self.module_parameter(table) {
            Some(Data::Association(map)) => map.keys().map(|k| k.to_vec()).collect(),
            Some(data) => data.fields(),
            None => vec![],
        }
    }

    /// The names of shell objects the flags without an argument ask for.
    fn shell_names(&self, rule: &Control) -> Vec<Vec<u8>> {
        let mut words = vec![];
        // -d asks for disabled names, -e for enabled ones as well.
        let (enabled, disabled) = (rule.has('e') || !rule.has('d'), rule.has('d'));
        for (flag, table) in [
            ('F', "functions"),
            ('B', "builtins"),
            ('w', "reswords"),
            ('R', "aliases"),
            ('G', "galiases"),
        ] {
            if rule.has(flag) {
                if enabled {
                    words.extend(self.table_words(table));
                }
                if disabled {
                    words.extend(self.table_words(&format!("dis_{table}")));
                }
            }
        }
        for (flag, table) in [
            ('m', "commands"),
            ('o', "options"),
            ('u', "userdirs"),
            ('n', "nameddirs"),
        ] {
            if rule.has(flag) {
                words.extend(self.table_words(table));
            }
        }
        if rule.has('b') {
            words.extend(self.widget_names().into_iter().map(String::into_bytes));
        }
        if rule.has('v') {
            let names = self.parameter_names();
            words.extend(names.into_iter().map(|n| n.as_bytes().to_vec()));
        }
        if "AIENOZp".chars().any(|flag| rule.has(flag))
            && let Some(Data::Association(kinds)) = self.module_parameter("parameters")
        {
            for (name, kind) in kinds.iter() {
                let kind = String::from_utf8_lossy(kind);
                let mut kinds = kind.split('-');
                let base = kinds.next().unwrap_or("");
                let marks: Vec<_> = kinds.collect();
                if rule.has('A') && base == "array"
                    || rule.has('I') && base == "integer"
                    || rule.has('N') && base == "scalar"
                    || rule.has('E') && marks.contains(&"export")
                    || rule.has('O') && marks.contains(&"readonly")
                    || rule.has('Z') && marks.contains(&"special")
                    || rule.has('p') && !marks.contains(&"export")
                {
                    words.push(name.to_vec());
                }
            }
        }
        if ['j', 'r', 'z'].into_iter().any(|flag| rule.has(flag))
            && let (Some(Data::Association(states)), Some(Data::Association(texts))) = (
                self.module_parameter("jobstates"),
                self.module_parameter("jobtexts"),
            )
        {
            for (job, state) in states.iter() {
                if (rule.has('j')
                    || rule.has('r') && state.starts_with(b"running")
                    || rule.has('z') && state.starts_with(b"suspended"))
                    && let Some(text) = texts.get(job)
                {
                    let end = text.iter().position(|&b| b == b' ').unwrap_or(text.len());
                    words.push(text[..end].to_vec());
                }
            }
        }
        words
    }
}

/// One bracket of a condition. What counts depends on the letter: two
/// numbers, a number and a string, a string, or one or two strings.
#[derive(Clone, Debug, Default, PartialEq)]
struct Operand {
    numbers: (i32, i32),
    text: String,
    until: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Test {
    kind: char,
    alternatives: Vec<Operand>,
}

impl Test {
    fn show(&self, line: &mut String) {
        let quoted = |s: &str| s.replace('\'', "'\\''");
        line.push(self.kind);
        for operand in &self.alternatives {
            let text = quoted(&operand.text);
            line.push_str(&match self.kind {
                'p' | 'm' => format!("[{},{}]", operand.numbers.0, operand.numbers.1),
                's' | 'S' | 'q' => format!("[{text}]"),
                'r' | 'R' => {
                    format!(
                        "[{text},{}]",
                        quoted(operand.until.as_deref().unwrap_or(""))
                    )
                }
                _ => format!("[{},{text}]", operand.numbers.0),
            });
        }
    }
}

/// The number a string starts with, as atoi reads it.
fn leading_number(s: &str) -> i32 {
    let s = s.trim_start();
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    let value = digits[..end].parse::<i32>().unwrap_or(0);
    if s.starts_with('-') { -value } else { value }
}

/// `s[a][b] p[1] , c[1,x]`: groups of tests, one of which has to hold.
fn parse_condition(mut input: &str) -> Result<Vec<Vec<Test>>> {
    let mut groups = vec![vec![]];
    loop {
        input = input.trim_start_matches(' ');
        let Some(kind) = input.chars().next() else {
            return Err(failure("unknown condition code: "));
        };
        if !"qsSpcCwWnNmrR".contains(kind) {
            return Err(failure(format!("unknown condition code: {kind}")));
        }
        input = &input[1..];
        if !input.starts_with('[') {
            return Err(failure(format!(
                "expected condition after condition code: {kind}"
            )));
        }
        let mut alternatives = vec![];
        while let Some(body) = input.strip_prefix('[') {
            // Only the commas outside inner brackets separate operands.
            let mut depth = 0;
            let mut comma = None;
            let mut end = None;
            let mut chars = body.char_indices();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        chars.next();
                    }
                    '[' => depth += 1,
                    ']' if depth == 0 => {
                        end = Some(i);
                        break;
                    }
                    ']' => depth -= 1,
                    ',' if depth == 0 && comma.is_none() => comma = Some(i),
                    _ => {}
                }
            }
            let end = end.ok_or_else(|| failure("error after condition code: ["))?;
            let whole = &body[..end];
            let split = comma.map(|i| (&whole[..i], &whole[i + 1..]));
            let first = |s: &str| s.trim_start_matches(' ').to_owned();
            alternatives.push(match kind {
                'p' | 'm' => {
                    let (from, to) = split.unwrap_or((whole, whole));
                    Operand {
                        numbers: (leading_number(from), leading_number(to)),
                        ..Operand::default()
                    }
                }
                's' | 'S' | 'q' => Operand {
                    text: first(whole),
                    ..Operand::default()
                },
                'r' | 'R' => {
                    let (from, to) = split.map_or((whole, None), |(a, b)| (a, Some(b)));
                    Operand {
                        text: first(from),
                        until: to.map(str::to_owned),
                        ..Operand::default()
                    }
                }
                _ => {
                    let (number, text) = split.ok_or_else(|| failure("error in condition"))?;
                    Operand {
                        numbers: (leading_number(number), 0),
                        text: text.to_owned(),
                        ..Operand::default()
                    }
                }
            });
            input = &body[end + 1..];
        }
        groups.last_mut().into_iter().for_each(|group| {
            group.push(Test {
                kind,
                alternatives: std::mem::take(&mut alternatives),
            })
        });
        input = input.trim_start_matches(' ');
        if input.is_empty() {
            return Ok(groups);
        }
        if let Some(rest) = input.strip_prefix(',') {
            groups.push(vec![]);
            input = rest;
        }
    }
}

struct Condition {
    offset: usize,
    words: Range<usize>,
}

impl Condition {
    fn new(ctx: &Context) -> Self {
        Self {
            offset: 0,
            words: 1..ctx.words.len().max(1),
        }
    }
}

fn condition(sh: &Shell<'_>, ctx: &Context, groups: &[Vec<Test>]) -> Result<Option<Condition>> {
    let count = ctx.words.len() as i64 - 1;
    let pos = ctx.current as i64;
    let absolute = |i: i32| {
        let i = i64::from(i);
        if i < 0 { count + 1 + i } else { i }
    };
    'or: for group in groups {
        let mut condition = Condition::new(ctx);
        for Test { kind, alternatives } in group {
            let kind = *kind;
            let mut matched = false;
            for operand in alternatives {
                let (number, last) = operand.numbers;
                let text = operand.text.as_str();
                let compare = |word: &str, pattern: &str| -> Result<bool> {
                    Ok(if kind.is_uppercase() {
                        sh.compile_pattern(pattern.as_bytes())?
                            .matches(word.as_bytes())
                    } else if kind == 'r' {
                        word.starts_with(pattern)
                    } else {
                        word == pattern
                    })
                };
                matched = match kind {
                    's' | 'S' => {
                        let yes = ctx.prefix.starts_with(text);
                        if yes && kind == 's' {
                            condition.offset = text.len()
                        }
                        yes
                    }
                    'p' | 'm' => {
                        let n = if kind == 'p' { pos } else { count };
                        let start = absolute(number);
                        let end = absolute(last);
                        if kind == 'p' {
                            condition.words =
                                start.max(1) as usize..(end + 1).clamp(1, count + 1) as usize;
                        }
                        (start..=end).contains(&n)
                    }
                    'w' | 'W' | 'c' | 'C' => {
                        let i = if matches!(kind, 'w' | 'W') {
                            absolute(number)
                        } else {
                            pos + i64::from(number)
                        };
                        if let Some(w) = ctx.words.get(i as usize) {
                            compare(w, text)?
                        } else {
                            false
                        }
                    }
                    'n' | 'N' => {
                        let mut hits = if kind == 'n' {
                            ctx.prefix
                                .match_indices(text)
                                .map(|(i, s)| i + s.len())
                                .collect::<Vec<_>>()
                        } else {
                            ctx.prefix
                                .char_indices()
                                .filter(|(_, c)| text.contains(*c))
                                .map(|(i, c)| i + c.len_utf8())
                                .collect()
                        };
                        if number < 0 {
                            hits.reverse()
                        }
                        let index = (number.unsigned_abs() as usize).wrapping_sub(1);
                        if let Some(&end) = hits.get(index) {
                            condition.offset = end;
                            true
                        } else {
                            false
                        }
                    }
                    'r' | 'R' => {
                        let mut start = None;
                        for i in (1..ctx.current).rev() {
                            if compare(&ctx.words[i], text)? {
                                start = Some(i + 1);
                                break;
                            }
                        }
                        if let Some(start) = start {
                            let mut end = ctx.words.len();
                            if let Some(until) = &operand.until {
                                for (i, word) in ctx.words.iter().enumerate().skip(start) {
                                    if compare(word, until)? {
                                        end = i;
                                        break;
                                    }
                                }
                            }
                            condition.words = start..end;
                            ctx.current < end
                        } else {
                            false
                        }
                    }
                    _ => matches!(
                        (ctx.quote, text.chars().next()),
                        (Some('\''), Some('s'))
                            | (Some('"'), Some('d'))
                            | (Some('\x60'), Some('b'))
                    ),
                };
                if matched {
                    break;
                }
            }
            if !matched {
                continue 'or;
            }
        }
        return Ok(Some(condition));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zle::editor::Line;

    fn match_words(
        (found, matches, _): (bool, Option<Matches>, bool),
    ) -> (bool, Option<Vec<String>>) {
        (
            found,
            matches.map(|m| m.words().map(str::to_owned).collect()),
        )
    }

    fn args(words: &[&str]) -> Vec<Vec<u8>> {
        words.iter().map(|word| word.as_bytes().to_vec()).collect()
    }

    fn context(text: &str) -> Context {
        Context::new(&Line {
            text: text.chars().collect(),
            cursor: text.chars().count(),
            ..Line::default()
        })
    }

    #[test]
    fn conditions_parse_groups_and_reject_malformed_input() {
        let groups = parse_condition("s[pre][alt] p[1,3], W[-1,a[b,c]] r[x]").unwrap();
        assert_eq!(groups.len(), 2);
        let mut shown = String::new();
        for test in groups.iter().flatten() {
            test.show(&mut shown);
        }
        assert_eq!(shown, "s[pre][alt]p[1,3]W[-1,a[b,c]]r[x,]");
        for (invalid, message) in [
            ("", "unknown condition code: "),
            (",", "unknown condition code: ,"),
            ("z[x]", "unknown condition code: z"),
            ("s", "expected condition after condition code: s"),
            ("s[", "error after condition code: ["),
            ("c[1]", "error in condition"),
        ] {
            assert_eq!(
                parse_condition(invalid).unwrap_err().message,
                message,
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn control_operations_and_conditions() {
        let dir = tempfile::tempdir().unwrap();
        let fds: Descriptors = (0..3)
            .map(|i| (i, Some(Arc::new(crate::tests::tempfile().unwrap()))))
            .collect();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        assert!(sh.compcall(&[], &fds).is_err());
        for bad in [
            vec!["-k"],
            vec!["-@"],
            vec!["-f", "--", "cmd"],
            vec!["-x", "s["],
            vec!["-x", "p[1]", "-f"],
            vec!["-C", "-D", "-f"],
        ] {
            assert!(sh.compctl(&args(&bad), &fds).is_err(), "{bad:?}");
        }
        assert!(sh.compctl(&[vec![0xff]], &fds).is_err());
        assert_eq!(
            sh.compctl(&args(&["-k", "(alpha alpine beta)", "demo"]), &fds)
                .unwrap(),
            0
        );
        assert_eq!(sh.compctl(&args(&["-L", "demo"]), &fds).unwrap(), 0);
        assert_eq!(sh.compctl(&args(&["-L", "missing"]), &fds).unwrap(), 1);
        let ctx = context("demo al");
        assert_eq!(
            match_words(sh.legacy_matches(&ctx, false, false, &fds).unwrap()),
            (true, Some(vec!["alpha".into(), "alpine".into()]))
        );
        for (text, want) in [
            ("s[a]p[1]", Some(1)),
            ("s[z],s[al]", Some(2)),
            ("w[0,demo]m[1]", Some(0)),
            ("p[2]", None),
        ] {
            let test = parse_condition(text).unwrap();
            assert_eq!(
                condition(sh, &ctx, &test).unwrap().map(|c| c.offset),
                want,
                "{text}"
            );
        }
        assert_eq!(sh.compctl(&args(&["+", "demo"]), &fds).unwrap(), 0);
        assert_eq!(
            match_words(sh.legacy_matches(&ctx, false, false, &fds).unwrap()),
            (false, Some(vec![]))
        );
    }

    #[test]
    fn rules_name_shell_objects_alternatives_and_affixes() {
        let dir = tempfile::tempdir().unwrap();
        let fds: Descriptors = (0..3)
            .map(|i| (i, Some(Arc::new(crate::tests::tempfile().unwrap()))))
            .collect();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/inside"), b"").unwrap();
        std::fs::write(dir.path().join("surface"), b"").unwrap();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;
        let setup = b"t1788_fn() { reply=(from$1) }; integer t1788_int=1; alias t1788_al=x";
        assert_eq!(sh.evaluate(setup, "test", &fds).unwrap(), 0);
        for (rule, line, want) in [
            (vec!["-F"], "demo t1788", vec!["t1788_fn"]),
            (vec!["-I"], "demo t1788", vec!["t1788_int"]),
            (vec!["-a"], "demo t1788", vec!["t1788_al"]),
            (vec!["-FIa"], "demo t1788_a", vec!["t1788_al"]),
            (vec!["-K", "t1788_fn"], "demo f", vec!["fromf"]),
            (vec!["-/"], "demo su", vec!["sub/"]),
            (vec!["-f", "-W", "sub"], "demo i", vec!["inside"]),
            (
                vec!["-P", "@", "-S", "%", "-k", "(a b)"],
                "demo @a",
                vec!["@a%"],
            ),
            (vec!["-k", "(a)", "+", "-k", "(b)"], "demo b", vec!["b"]),
            (vec!["-k", "(ab)", "+", "-k", "(ac)"], "demo a", vec!["ab"]),
            (
                vec!["-t+", "-k", "(ab)", "+", "-k", "(ac)"],
                "demo a",
                vec!["ab", "ac"],
            ),
        ] {
            let mut words = rule.clone();
            words.push("dem*");
            assert_eq!(sh.compctl(&args(&words), &fds).unwrap(), 0, "{rule:?}");
            let found = sh.legacy_matches(&context(line), false, false, &fds);
            let want = want.iter().map(|w| w.to_string()).collect();
            assert_eq!(match_words(found.unwrap()), (true, Some(want)), "{rule:?}");
        }
    }
}
