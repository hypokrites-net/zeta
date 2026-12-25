// Function lookup and invocation follow zsh Src/builtin.c and Src/exec.c.
// Paul Falstad's zsh notice applies. See THIRD-PARTY-NOTICES.md.
use super::*;

pub(super) struct FunctionSource {
    text: Box<str>,
    newlines: Vec<usize>,
    encoding: SourceEncoding,
}
impl ParseSource for FunctionSource {
    fn newline_offsets(&self) -> Option<&[usize]> {
        Some(&self.newlines)
    }

    fn source(&self) -> (&str, SourceEncoding) {
        (&self.text, self.encoding)
    }
}
self_cell::self_cell! {
    pub(super) struct FunctionTree {
        owner: FunctionSource,
        #[covariant]
        dependent: Script,
    }
}
impl FunctionTree {
    fn unpack(raw: &[u8], code: &[u8]) -> Option<Arc<Self>> {
        let source = zeta_parse::decode_source(raw);
        Self::try_new(Self::source(&source, source.encoding()), |owner| {
            zeta_parse::binary::decode(&owner.text, code).ok_or(())
        })
        .ok()
        .map(Arc::new)
    }

    fn source(text: &str, encoding: SourceEncoding) -> FunctionSource {
        FunctionSource {
            text: text.into(),
            newlines: text.match_indices('\n').map(|(i, _)| i).collect(),
            encoding,
        }
    }

    pub(super) fn from_command(
        cmd: &Command<'_>,
        text: &str,
        encoding: SourceEncoding,
        options: zeta_parse::Options,
        docs: &[zeta_lex::heredoc::HereDoc],
    ) -> zeta_parse::Result<Arc<Self>> {
        Self::try_new(Self::source(text, encoding), |source| {
            if let Some(script) = zeta_parse::binary::detach_function(cmd, &source.text, docs) {
                return Ok(script);
            }
            let mut script = zeta_parse::parse_with(source, options)?;
            script.documents = docs.to_vec();
            Ok(script)
        })
        .map(Arc::new)
    }

    pub(super) fn compile(
        text: &str,
        encoding: SourceEncoding,
        options: zeta_parse::Options,
    ) -> zeta_parse::Result<Arc<Self>> {
        key_span!(Compile);
        Self::try_new(Self::source(text, encoding), |source| {
            zeta_parse::parse_with(source, options)
        })
        .map(Arc::new)
    }
}

pub(super) struct FileSyntax {
    pub line: usize,
    pub message: String,
}
pub(super) struct CompiledFile {
    pub bytes: Vec<u8>,
    pub tree: std::result::Result<Arc<FunctionTree>, FileSyntax>,
}

impl Shell<'_> {
    pub(super) fn compile_file(
        &mut self,
        raw: Vec<u8>,
        name: &str,
        no_alias: bool,
    ) -> Result<CompiledFile> {
        let entry = cache::Entry::for_file(self, &raw, no_alias);
        let bytes = zeta_lex::normalize_script(raw);
        let cached = {
            key_span!(CacheLoad);
            entry.as_ref().and_then(cache::Entry::load).and_then(|hit| {
                // Replay only expansions needed for these spans. A malformed
                // payload falls through to normal alias processing and parsing.
                let tree = match hit.payload() {
                    [0, code @ ..] => FunctionTree::unpack(&bytes, code),
                    [1, code @ ..] if !no_alias => {
                        let input = self.alias_input(&bytes).ok()?;
                        FunctionTree::unpack(&input, code)
                    }
                    _ => None,
                }?;
                hit.touch();
                Some(tree)
            })
        };
        if let Some(tree) = cached {
            return Ok(CompiledFile {
                bytes,
                tree: Ok(tree),
            });
        }
        let input = if no_alias {
            bytes.as_slice().into()
        } else {
            self.alias_input(&bytes)?
        };
        let source = zeta_parse::decode_source(&input);
        let tree = {
            let _ = name;
            key_span!(Parse);
            cache::FILE_PARSES.set(cache::file_parse_count() + 1);
            FunctionTree::compile(&source, source.encoding(), self.parser_options())
        };
        if let (Some(entry), Ok(tree)) = (entry, &tree)
            && let Some(code) =
                zeta_parse::binary::encode(&tree.borrow_owner().text, tree.borrow_dependent())
        {
            let mut payload = vec![u8::from(matches!(input, std::borrow::Cow::Owned(_)))];
            payload.extend(code);
            let _ = entry.store(&payload);
        }
        let tree = tree.map_err(|e| FileSyntax {
            line: 1 + source[..e.offset].bytes().filter(|&b| b == b'\n').count(),
            message: e.message,
        });
        Ok(CompiledFile { bytes, tree })
    }
}

// A worker receives validated definition text in its private launch packet.
// Materialize only the functions that process actually inspects or executes.
#[derive(Clone)]
pub(super) enum FunctionCode {
    Parsed(Arc<FunctionTree>),
    Inherited(Arc<std::sync::OnceLock<zeta_parse::Result<Arc<FunctionTree>>>>),
}
impl Definition {
    pub(super) fn tree(&self) -> Result<&Arc<FunctionTree>> {
        match &self.tree {
            FunctionCode::Parsed(tree) => Ok(tree),
            FunctionCode::Inherited(slot) => slot
                .get_or_init(|| {
                    let decoded = zeta_parse::decode_source(&self.definition);
                    let tree =
                        FunctionTree::compile(&decoded, decoded.encoding(), self.parse_options)?;
                    if !tree
                        .borrow_dependent()
                        .list
                        .first()
                        .and_then(|item| item.first.commands.first())
                        .is_some_and(|cmd| matches!(cmd.form, Form::Function { .. }))
                    {
                        return Err(zeta_parse::Error::new(
                            0,
                            "invalid worker function definition",
                        ));
                    }
                    Ok(tree)
                })
                .as_ref()
                .map_err(|e| Fault::error(e.message.clone())),
        }
    }
    pub(super) fn plain_worker_definition(&self) -> bool {
        match &self.tree {
            FunctionCode::Inherited(_) => true,
            FunctionCode::Parsed(tree) => {
                tree.borrow_dependent().documents.is_empty()
                    && tree.borrow_owner().encoding == SourceEncoding::Utf8
            }
        }
    }
}
#[derive(PartialEq, Eq)]
pub(super) struct Emulation {
    pub mode: &'static str,
    pub reset: bool,
    pub overrides: BTreeMap<String, bool>,
}

impl Emulation {
    pub(super) fn mode(bytes: &[u8]) -> Option<&'static str> {
        ["zsh", "sh", "ksh", "csh"]
            .into_iter()
            .find(|m| m.as_bytes() == bytes)
    }
}

#[derive(Clone)]
pub(super) struct MathFunction {
    pub handler: Vec<u8>,
    pub explicit_handler: bool,
    pub min: usize,
    pub max: Option<usize>,
    pub string: bool,
}

#[derive(Clone, Default)]
pub(super) struct Functions {
    entries: Arc<BTreeMap<Vec<u8>, Arc<Function>>>,
    trap_count: usize,
}

impl std::ops::Deref for Functions {
    type Target = BTreeMap<Vec<u8>, Arc<Function>>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}
impl Functions {
    // On Windows a shell function can supply group records to callers
    // that otherwise fall back to reading a Unix group file. Keep a real
    // getent on PATH authoritative. Parse only on first use, like a
    // function received from the parent shell.
    #[cfg(windows)]
    pub(super) fn install_group_lookup(&mut self) {
        let definition = br#"getent() {
    emulate -L zsh
    if [[ $1 != group ]] || (( $+commands[getent] )); then
        command getent "$@"
        return
    fi
    shift
    local name id key
    local -i missing=0
    if (( ! $# )); then
        for name id in "${(@kv)usergroups}"; do
            print -r -- "${name}:x:${id}:"
        done
        return 0
    fi
    for key; do
        for name id in "${(@kv)usergroups}"; do
            if [[ $key == "$name" || $key == "$id" ]]; then
                print -r -- "${name}:x:${id}:"
                continue 2
            fi
        done
        missing=2
    done
    return $missing
}"#;
        self.insert(
            b"getent".to_vec(),
            Function {
                kind: FunctionKind::Defined(Definition {
                    location: ("".into(), 0),
                    no_alias: true,
                    parse_options: Default::default(),
                    definition: definition.as_slice().into(),
                    tree: FunctionCode::Inherited(Default::default()),
                }),
                sticky: None,
                trace: Trace::default(),
            },
        );
    }

    pub(super) fn has_traps(&self) -> bool {
        self.trap_count != 0
    }
    #[cfg(test)]
    pub(super) fn trap_count(&self) -> usize {
        self.trap_count
    }
    pub(super) fn sources(&self) -> Data {
        Data::association(
            self.iter()
                .map(|(name, function)| {
                    let source = match &function.kind {
                        FunctionKind::Pending { path, .. } => path
                            .as_deref()
                            .map(word::directory_bytes)
                            .unwrap_or_default(),
                        FunctionKind::Defined(def) => def.location.0.as_bytes().to_vec(),
                        FunctionKind::Body { location, .. } => location.0.as_bytes().to_vec(),
                    };
                    (name.clone(), source)
                })
                .collect(),
        )
    }

    pub(super) fn insert(
        &mut self,
        key: Vec<u8>,
        function: impl Into<Arc<Function>>,
    ) -> Option<Arc<Function>> {
        let trap = key.starts_with(b"TRAP");
        let prev = Arc::make_mut(&mut self.entries).insert(key, function.into());
        if trap && prev.is_none() {
            self.trap_count += 1;
        }
        prev
    }
    pub(super) fn remove(&mut self, key: &[u8]) -> Option<Arc<Function>> {
        let trap = key.starts_with(b"TRAP");
        if trap && !self.has_traps() {
            return None;
        }
        if self.contains_key(key) {
            if trap {
                self.trap_count -= 1;
            }
            Arc::make_mut(&mut self.entries).remove(key)
        } else {
            None
        }
    }
    pub(super) fn extend(&mut self, items: impl IntoIterator<Item = (Vec<u8>, Arc<Function>)>) {
        for (name, function) in items {
            self.insert(name, function);
        }
    }
    pub(super) fn get_mut(&mut self, key: &[u8]) -> Option<&mut Function> {
        if !self.entries.contains_key(key) {
            return None;
        }
        Arc::make_mut(&mut self.entries)
            .get_mut(key)
            .map(Arc::make_mut)
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.entries, &other.entries)
    }
}

#[derive(Clone)]
pub(super) struct Function {
    pub kind: FunctionKind,
    pub sticky: Option<Arc<Emulation>>,
    pub trace: Trace,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Trace {
    pub nested: bool,
    pub local: bool,
    pub warn_nested: bool,
}

impl Trace {
    pub fn set(&mut self, flags: &str, on: bool) {
        if flags.contains('t') {
            self.nested = on;
        }
        if flags.contains('T') {
            self.local = on;
        }
        if flags.contains('W') {
            self.warn_nested = on;
        }
    }
}

#[derive(Clone)]
pub(super) enum FunctionKind {
    Defined(Definition),
    Pending {
        path: Option<PathBuf>,
        ksh: bool,
        no_alias: bool,
        explicit_style: bool,
        fallback: bool,
    },
    Body {
        location: SourceLocation,
        source: Arc<[u8]>,
        tree: Arc<FunctionTree>,
        options: zeta_parse::Options,
        ksh: bool,
        no_alias: bool,
    },
}

impl Function {
    pub(super) fn print_definition(
        &self,
        name: &[u8],
        indent: &str,
        ascii: bool,
        out: &mut impl Write,
    ) -> Result<()> {
        let (tree, function) = match &self.kind {
            FunctionKind::Defined(def) => (def.tree()?, true),
            // zsh prints a loaded file's body from its wordcode (getpermtext).
            FunctionKind::Body { tree, .. } => (tree, false),
            FunctionKind::Pending { .. } => {
                out.write_all(&expansion::quote_bytes(name))?;
                out.write_all(b" () {\n")?;
                out.write_all(indent.as_bytes())?;
                out.write_all(b"# undefined\n")?;
                if self.trace.nested || self.trace.local {
                    out.write_all(indent.as_bytes())?;
                    out.write_all(b"# traced\n")?;
                }
                out.write_all(indent.as_bytes())?;
                out.write_all(&self.mark())?;
                out.write_all(b"\n}")?;
                return Ok(());
            }
        };
        let script = tree.borrow_dependent();
        let (body, redirects) = if function {
            let command = &script.list[0].first.commands[0];
            match &command.form {
                Form::Function { body, .. } => (body, command.redirections.as_slice()),
                _ => {
                    out.write_all(&self.raw_listing())?;
                    return Ok(());
                }
            }
        } else {
            (&script.list, &[][..])
        };
        match nice_quote(name, ascii) {
            Some(nice) => out.write_all(&nice)?,
            None => out.write_all(&expansion::quote_bytes(name))?,
        }
        let mut source = String::from(" () {");
        let mut documents: Vec<_> = script.documents.iter().map(Some).collect();
        let mut text = Text {
            out: &mut source,
            unit: indent,
            indent: 1,
            documents: &mut documents,
            pending: vec![],
            job: false,
        };
        if self.trace.local || self.trace.nested {
            text.newline();
            text.push("# traced");
        }
        text.newline();
        text.list(body);
        text.indent = 0;
        text.newline();
        text.push("}");
        text.redirects(redirects);
        text.flush();
        out.write_all(&word::bytes(&source, tree.borrow_owner().encoding))?;
        Ok(())
    }

    /// The body alone, laid out as zsh/parameter shows a function's value.
    pub(super) fn body_text(&self) -> Vec<u8> {
        let (tree, function) = match &self.kind {
            FunctionKind::Defined(def) => match def.tree() {
                Ok(tree) => (tree, true),
                Err(_) => return self.raw_listing(),
            },
            FunctionKind::Body { tree, .. } => (tree, false),
            FunctionKind::Pending { .. } => return self.raw_listing(),
        };
        let script = tree.borrow_dependent();
        let (body, redirects) = if function {
            let command = &script.list[0].first.commands[0];
            match &command.form {
                Form::Function { body, .. } => (body, command.redirections.as_slice()),
                _ => return self.raw_listing(),
            }
        } else {
            (&script.list, &[][..])
        };
        // The braces show only when redirections follow them.
        let mut source = String::from(if redirects.is_empty() { "\t" } else { "{\n\t" });
        let mut documents: Vec<_> = script.documents.iter().map(Some).collect();
        let mut text = Text {
            out: &mut source,
            unit: "\t",
            indent: 1,
            documents: &mut documents,
            pending: vec![],
            job: false,
        };
        text.list(body);
        if !redirects.is_empty() {
            text.indent = 0;
            text.newline();
            text.push("}");
            text.redirects(redirects);
        }
        text.flush();
        word::bytes(&source, tree.borrow_owner().encoding).to_vec()
    }

    pub(super) fn listing(&self) -> Vec<u8> {
        self.body_text()
    }

    fn raw_listing(&self) -> Vec<u8> {
        match &self.kind {
            FunctionKind::Defined(d) => d.definition.to_vec(),
            FunctionKind::Body { source, .. } => source.to_vec(),
            // zsh/parameter names these two marks and no more.
            FunctionKind::Pending { no_alias, .. } => {
                let mut out = b"builtin autoload -X".to_vec();
                out.extend(no_alias.then_some(b'U'));
                out.extend(self.trace.nested.then_some(b't'));
                out
            }
        }
    }

    /// The command that marks a function that is not loaded yet as it is. Its
    /// folder is quoted, unlike in zsh, so that the text can be run again.
    fn mark(&self) -> Vec<u8> {
        match &self.kind {
            FunctionKind::Defined(_) | FunctionKind::Body { .. } => Vec::new(),
            FunctionKind::Pending {
                path,
                ksh,
                no_alias,
                explicit_style,
                fallback,
            } => {
                let mut out = b"builtin autoload -X".to_vec();
                for (include, flag) in [
                    (*no_alias, b'U'),
                    (self.trace.nested, b't'),
                    (self.trace.local, b'T'),
                    (*explicit_style && *ksh, b'k'),
                    (*explicit_style && !*ksh, b'z'),
                    (*fallback, b'c'),
                ] {
                    if include {
                        out.push(flag);
                    }
                }
                if let Some(dir) = path.as_deref().and_then(|p| {
                    if zwc::is_digest(p) {
                        Some(p)
                    } else {
                        p.parent().filter(|parent| !parent.as_os_str().is_empty())
                    }
                }) {
                    let dir = word::directory_bytes(dir);
                    out.push(b' ');
                    out.extend(expansion::quote_parameter(&dir, false, ""));
                }
                out
            }
        }
    }
}

// Function text follows zsh Src/text.c (getpermtext): the parsed tree is
// printed in zsh's layout, words keep their source spelling.
struct Text<'s, 'd> {
    out: &'s mut String,
    unit: &'s str,
    indent: usize,
    documents: &'s mut [Option<&'d zeta_lex::heredoc::HereDoc>],
    pending: Vec<String>,
    // getjobtext: one line, a function body shown as `{ ... }`, no
    // here-document bodies.
    job: bool,
}

impl Text<'_, '_> {
    // taddnl: pending here-documents go out before the line break.
    fn newline(&mut self) {
        if self.job {
            self.push("; ");
            return;
        }
        self.flush();
        self.out.push('\n');
        for _ in 0..self.indent {
            self.out.push_str(self.unit);
        }
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            self.out.push('\n');
            self.out.push_str(&self.pending.join("\n"));
            self.pending.clear();
        }
    }

    fn push(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn list(&mut self, list: &[ListItem<'_>]) {
        for (i, item) in list.iter().enumerate() {
            if i > 0 && self.job {
                let after_async = list[i - 1].end != Terminator::Sync;
                self.push(if after_async { " " } else { "; " });
            } else if i > 0 {
                self.newline();
            }
            self.item(item);
        }
    }

    fn item(&mut self, item: &ListItem<'_>) {
        self.pipeline(&item.first);
        for (logic, pipe) in &item.rest {
            self.push(if *logic == Logic::And { " && " } else { " || " });
            self.pipeline(pipe);
        }
        match item.end {
            Terminator::Async => self.push(" &"),
            Terminator::Disown => self.push(" &|"),
            Terminator::Sync => {}
        }
    }

    fn pipeline(&mut self, pipe: &Pipeline<'_>) {
        if let Some(prefix) = &pipe.prefix {
            self.push(match prefix {
                Prefix::Not => "!",
                Prefix::Coproc => "coproc",
            });
            if !pipe.commands.is_empty() {
                self.push(" ");
            }
        }
        for (i, cmd) in pipe.commands.iter().enumerate() {
            if i > 0 {
                self.push(" | ");
            }
            // `a |& b` is `a 2>&1 | b` in the tree.
            let merge = pipe.pipes.get(i) == Some(&Pipe::StdoutStderr);
            self.command(cmd, merge);
        }
    }

    fn block(&mut self, open: &str, body: &[ListItem<'_>], close: &str) {
        self.push(open);
        self.indent += 1;
        // taddnl(1) after an opening ( or {: no semicolon on one line.
        if self.job && matches!(open, "(" | "{" | "() {" | " () {" | " {") {
            self.push(" ");
        } else {
            self.newline();
        }
        self.list(body);
        self.indent -= 1;
        self.newline();
        self.push(close);
    }

    fn do_done(&mut self, body: &[ListItem<'_>]) {
        self.newline();
        self.block("do", body, "done");
    }

    fn command(&mut self, cmd: &Command<'_>, merge: bool) {
        if self.indent >= 32 {
            // Deep nesting keeps the source text rather than the stack.
            self.push(cmd.source);
            return;
        }
        match &cmd.form {
            Form::Simple(parts) => self.simple(parts),
            Form::Group(body) => self.block("{", body, "}"),
            Form::Subshell(body) => self.block("(", body, ")"),
            Form::Always { body, cleanup } => {
                // WC_TRY puts a semicolon after its brace (taddnl(0)).
                self.push("{");
                self.indent += 1;
                self.newline();
                self.list(body);
                self.indent -= 1;
                self.newline();
                self.push("} always {");
                self.indent += 1;
                self.newline();
                self.list(cleanup);
                self.indent -= 1;
                self.newline();
                self.push("}");
            }
            Form::If {
                branches,
                otherwise,
            } => {
                for (i, (condition, body)) in branches.iter().enumerate() {
                    if i > 0 {
                        self.newline();
                    }
                    self.push(if i == 0 { "if " } else { "elif " });
                    self.indent += 1;
                    self.list(condition);
                    self.indent -= 1;
                    self.newline();
                    self.push("then");
                    self.indent += 1;
                    self.newline();
                    self.list(body);
                    self.indent -= 1;
                }
                if let Some(otherwise) = otherwise {
                    self.newline();
                    self.push("else");
                    self.indent += 1;
                    self.newline();
                    self.list(otherwise);
                    self.indent -= 1;
                }
                self.newline();
                self.push("fi");
            }
            Form::While {
                until,
                condition,
                body,
            } => {
                self.push(if *until { "until " } else { "while " });
                self.indent += 1;
                self.list(condition);
                self.indent -= 1;
                self.do_done(body);
            }
            Form::Repeat { count, body } => {
                self.push("repeat ");
                self.push(count);
                self.do_done(body);
            }
            Form::For { header, body } => {
                self.push("for ");
                match header {
                    Iteration::Words { names, words } => {
                        self.push(&names.join(" "));
                        if let Some(words) = words {
                            self.push(" in ");
                            self.push(&words.join(" "));
                        }
                        self.do_done(body);
                    }
                    Iteration::Arithmetic([init, test, step]) => {
                        self.push("((");
                        self.push(init.trim_start());
                        self.push("; ");
                        self.push(test.trim_start());
                        self.push("; ");
                        self.push(step.trim_start());
                        self.block(")) do", body, "done");
                    }
                }
            }
            Form::Select { name, words, body } => {
                self.push("select ");
                self.push(name);
                if let Some(words) = words {
                    self.push(" in ");
                    self.push(&words.join(" "));
                }
                // zsh indents the body only after its first line.
                self.newline();
                self.push("do");
                self.newline();
                self.indent += 1;
                self.list(body);
                self.indent -= 1;
                self.newline();
                self.push("done");
            }
            Form::Case { subject, arms } => {
                self.push("case ");
                self.push(subject);
                self.push(" in");
                if arms.is_empty() {
                    self.newline();
                } else {
                    self.indent += 1;
                    for arm in arms {
                        self.newline();
                        self.push("(");
                        self.push(&arm.patterns.join(" | "));
                        self.push(") ");
                        self.indent += 1;
                        self.list(&arm.body);
                        self.indent -= 1;
                        self.push(match arm.action {
                            CaseAction::Stop => " ;;",
                            CaseAction::FallThrough => " ;&",
                            CaseAction::Retest => " ;|",
                        });
                    }
                    self.indent -= 1;
                    self.newline();
                }
                self.push("esac");
            }
            Form::Test(condition) => {
                self.push("[[ ");
                self.condition(condition);
                self.push(" ]]");
            }
            Form::Arithmetic(expr) => {
                self.push("((");
                self.push(expr);
                self.push("))");
            }
            Form::Time(pipe) => {
                self.push("time");
                if let Some(pipe) = pipe {
                    self.push(" ");
                    self.indent += 1;
                    self.pipeline(pipe);
                    self.indent -= 1;
                }
            }
            Form::Function {
                names,
                body,
                traced: false,
                arguments,
                ..
            } => {
                if names.len() > 1 {
                    self.push("function ");
                }
                self.push(&names.join(" "));
                if self.job {
                    self.push(match names.len() {
                        0 => "() { ... }",
                        1 => " () { ... }",
                        _ => " { ... }",
                    });
                    return;
                }
                let open = match names.len() {
                    0 => "() {",
                    1 => " () {",
                    _ => " {",
                };
                self.block(open, body, "}");
                for arg in arguments {
                    self.push(" ");
                    self.push(arg);
                }
            }
            Form::Function { .. } => self.push(cmd.source),
        }
        self.redirects(&cmd.redirections);
        if merge {
            self.push(" 2>&1");
        }
    }

    // Assignments end in a blank (taddassign); so does a typeset with any.
    fn simple(&mut self, parts: &[Part<'_>]) {
        let mut declaration = false;
        let mut assigned = false;
        let mut first = true;
        let mut trailing = false;
        for part in parts {
            let word = match part {
                Part::Precommand(w)
                    if *w == "nocorrect" || w.replace("\\\n", "") == "nocorrect" =>
                {
                    continue;
                }
                Part::Word(w) | Part::Precommand(w) => {
                    if !declaration && !assigned {
                        declaration = matches!(
                            *w,
                            "typeset"
                                | "local"
                                | "integer"
                                | "float"
                                | "export"
                                | "readonly"
                                | "declare"
                                | "private"
                        );
                    }
                    trailing = false;
                    w.to_string()
                }
                Part::Assignment {
                    name,
                    append,
                    value,
                } => {
                    if declaration {
                        assigned = true;
                    }
                    trailing = true;
                    let mut text = format!("{name}{}=", if *append { "+" } else { "" });
                    match value {
                        Value::Scalar(v) => text.push_str(v),
                        Value::Array(words) => {
                            text.push('(');
                            text.push_str(&words.join(" "));
                            text.push(')');
                        }
                    }
                    text
                }
            };
            if !first {
                self.push(" ");
            }
            first = false;
            self.push(&word);
        }
        if trailing || assigned {
            self.push(" ");
        }
    }

    fn redirects(&mut self, redirections: &[Redirect<'_>]) {
        for redir in redirections {
            self.push(" ");
            self.redirect(redir);
        }
    }

    fn redirect(&mut self, redir: &Redirect<'_>) {
        let (op, input) = match redir.operator {
            ">!" | ">|" => (">|", false),
            ">>!" | ">>|" => (">>|", false),
            "&>" => ("&>", false),
            "&>!" | "&>|" | ">&!" | ">&|" => ("&>|", false),
            "&>>" | ">>&" => ("&>>", false),
            "&>>!" | "&>>|" | ">>&!" | ">>&|" => ("&>>|", false),
            "<<" | "<<-" => ("<<", true),
            op @ ("<" | "<>" | "<<<" | "<&") => (op, true),
            op => (op, false),
        };
        if let Some(fd) = redir.fd
            && (fd.starts_with('{') || fd != if input { "0" } else { "1" })
        {
            self.push(fd);
        }
        self.push(op);
        if !matches!(op, "<&" | ">&") {
            self.push(" ");
        }
        if op == "<<" {
            // `<<X` keeps the delimiter word as written.
            self.out.pop();
            self.push(redir.target);
            if self.job {
                // getjobtext shows a here-document as a here-string.
                self.out.truncate(self.out.len() - redir.target.len() - 2);
                self.push("<<<");
                let doc = redir
                    .document
                    .and_then(|i| self.documents.get(i).copied().flatten());
                let body = doc.map_or("", |d| d.text.strip_suffix('\n').unwrap_or(&d.text));
                if doc.is_some_and(|d| d.quoted) || !body.contains(['$', '`', '\\']) {
                    self.push("'");
                    self.push(&body.replace('\'', r"'\''"));
                    self.push("'");
                } else {
                    self.push("\"");
                    self.push(&body.replace('"', "\\\""));
                    self.push("\"");
                }
                return;
            }
            if let Some(doc) = redir.document.and_then(|i| self.documents[i].take()) {
                let mut text = doc.text.clone();
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&doc.delimiter);
                self.pending.push(text);
            }
            return;
        }
        self.push(redir.target);
    }

    // text.c parenthesizes an && under || (and the reverse) and whatever
    // follows `!` when it is itself a !, && or ||.
    fn condition(&mut self, condition: &Condition<'_>) {
        match condition {
            Condition::Word(w) => {
                self.push("-n ");
                self.push(w);
            }
            Condition::Prefix {
                operator,
                arguments,
            } => {
                self.push(operator);
                for arg in arguments {
                    self.push(" ");
                    self.push(arg);
                }
            }
            Condition::Binary {
                left,
                operator,
                right,
            } => {
                self.push(left);
                self.push(" ");
                self.push(operator);
                self.push(" ");
                self.push(right);
            }
            Condition::Not(inner) => {
                self.push("! ");
                if matches!(
                    **inner,
                    Condition::Not(_) | Condition::And(_) | Condition::Or(_)
                ) {
                    self.push("( ");
                    self.condition(inner);
                    self.push(" )");
                } else {
                    self.condition(inner);
                }
            }
            Condition::And(items) | Condition::Or(items) => {
                let and = matches!(condition, Condition::And(_));
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        self.push(if and { " && " } else { " || " });
                    }
                    let other = if and {
                        matches!(item, Condition::Or(_))
                    } else {
                        matches!(item, Condition::And(_))
                    };
                    if other {
                        self.push("( ");
                        self.condition(item);
                        self.push(" )");
                    } else {
                        self.condition(item);
                    }
                }
            }
        }
    }
}

fn list_text(
    list: &[ListItem<'_>],
    indent: &str,
    depth: usize,
    documents: &mut [Option<&zeta_lex::heredoc::HereDoc>],
    out: &mut String,
) {
    let mut text = Text {
        out,
        unit: indent,
        indent: depth,
        documents,
        pending: vec![],
        job: false,
    };
    text.newline();
    text.list(list);
    text.flush();
}

// zsh's JOBTEXTSIZE buffer keeps 79 bytes of a job's text.
const JOB_TEXT_LIMIT: usize = 79;

type Documents = [zeta_lex::heredoc::HereDoc];

fn job_text(documents: &Documents, write: impl FnOnce(&mut Text<'_, '_>)) -> String {
    let mut out = String::new();
    let mut documents = documents.iter().map(Some).collect::<Vec<_>>();
    let mut text = Text {
        out: &mut out,
        unit: "",
        indent: 0,
        documents: &mut documents,
        pending: vec![],
        job: true,
    };
    write(&mut text);
    if out.len() > JOB_TEXT_LIMIT {
        let mut end = JOB_TEXT_LIMIT;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
    out
}

/// The text `jobs` shows for a list run in the background (Src/text.c getjobtext).
pub(crate) fn job_item_text(item: &ListItem<'_>, documents: &Documents) -> String {
    job_text(documents, |t| {
        t.pipeline(&item.first);
        for (logic, pipe) in &item.rest {
            t.push(if *logic == Logic::And { " && " } else { " || " });
            t.pipeline(pipe);
        }
    })
}

/// The commands that the shell runs next, on one line and in full.
pub(crate) fn event_text(script: &Script<'_>) -> (String, String) {
    let short = job_text(&script.documents, |t| t.list(&script.list));
    let mut documents = script.documents.iter().map(Some).collect::<Vec<_>>();
    let mut full = String::new();
    list_text(&script.list, "\t", 0, &mut documents, &mut full);
    let full = full.strip_prefix('\n').map(str::to_owned).unwrap_or(full);
    (short, full)
}

/// The text of one pipeline as a job.
pub(crate) fn job_pipeline_text(pipe: &Pipeline<'_>, documents: &Documents) -> String {
    job_text(documents, |t| t.pipeline(pipe))
}

/// The text of one process of a job.
pub(crate) fn job_command_text(cmd: &Command<'_>, documents: &Documents) -> String {
    job_text(documents, |t| t.command(cmd, false))
}

pub(super) fn debug_command(
    item: &ListItem<'_>,
    script: &Script<'_>,
    encoding: SourceEncoding,
) -> Vec<u8> {
    let mut docs = script.documents.iter().map(Some).collect::<Vec<_>>();
    let mut source = String::new();
    list_text(std::slice::from_ref(item), "\t", 0, &mut docs, &mut source);
    let mut text = source.strip_prefix('\n').unwrap_or(&source);
    // How the command is started is no part of it.
    for end in [" &", " &|"] {
        if item.end != Terminator::Sync {
            text = text.strip_suffix(end).unwrap_or(text);
        }
    }
    word::bytes(text, encoding)
}

pub(super) fn function_indent(width: &[u8]) -> Result<String> {
    let width = std::str::from_utf8(width)
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .ok_or_else(|| Fault::error("invalid tab width"))?;
    Ok(" ".repeat(usize::from(width)))
}

pub(super) fn missing_definition(name: &[u8]) -> Fault {
    Fault::error(format!(
        "{}: function definition file not found",
        String::from_utf8_lossy(name)
    ))
}

impl Shell<'_> {
    pub(super) fn define_function(
        &mut self,
        name: Vec<u8>,
        function: impl Into<Arc<Function>>,
    ) -> Result<()> {
        if let Some(sig) = name
            .strip_prefix(b"TRAP")
            .and_then(|s| std::str::from_utf8(s).ok())
        {
            self.install_trap(sig, false)?;
            self.traps.remove(sig);
        }
        self.disabled.functions.remove(&name);
        self.functions.insert(name, function);
        Ok(())
    }
    // An assignment to $functions[name] parses the value as the body,
    // as zsh/parameter does, without disturbing $?.
    pub(super) fn define_from_text(
        &mut self,
        name: &[u8],
        body: &[u8],
        fds: &Descriptors,
    ) -> Result<()> {
        let mut source = b"function '".to_vec();
        for &b in name {
            if b == b'\'' {
                source.extend_from_slice(b"'\\''");
            } else {
                source.push(b);
            }
        }
        source.extend_from_slice(b"' {\n");
        source.extend_from_slice(body);
        source.extend_from_slice(b"\n}");
        let last = self.last;
        let status = self.evaluate(&source, "functions", fds)?;
        self.last = last;
        if status != 0 {
            return Err(Fault::error(format!(
                "invalid function definition: {}",
                String::from_utf8_lossy(body)
            )));
        }
        // Text from a parameter comes from no file.
        if let Some(function) = self.functions.get_mut(name)
            && let FunctionKind::Defined(def) = &mut function.kind
        {
            def.location = ("".into(), 0);
        }
        Ok(())
    }
    pub(super) fn function_file(
        &mut self,
        name: &[u8],
        fds: &Descriptors,
    ) -> Result<(PathBuf, zwc::Code)> {
        let native = word::native(name)?;
        let path = std::path::Path::new(native);
        if path.is_absolute() {
            let path = self.locate(path);
            let file = fpath::open(&path, &self.automatic_fpath)?;
            return Ok((path, zwc::Code::Plain(file)));
        }
        let dirs = self.get("fpath").unwrap_or_default().fields();
        let mut refused = None;
        'dirs: for dir in dirs {
            let base = zwc::normalize_dir(&self.place(), std::path::Path::new(word::native(&dir)?));
            let plain = base.join(path);
            let mut zwc_name = name.to_vec();
            zwc_name.extend_from_slice(b".zwc");
            let name_zwc = base.join(word::native(&zwc_name)?);
            let shown = String::from_utf8_lossy(&dir);
            for dump in zwc::candidates(name_zwc.clone(), zwc::directory_digest(&base)) {
                // Messages name the file by the fpath entry as written.
                let label = if dump == name_zwc {
                    let slash = if shown.is_empty() { "" } else { "/" };
                    format!("{shown}{slash}{}.zwc", path.display())
                } else if shown.ends_with(".zwc") {
                    shown.to_string()
                } else {
                    format!("{shown}.zwc")
                };
                match self.prefer(&dump, &label, &plain, name, true, fds) {
                    zwc::Hit::Use(source, ksh) => {
                        return Ok((dump, zwc::Code::Compiled(source, ksh)));
                    }
                    zwc::Hit::Refuse(message) => {
                        refused.get_or_insert(message);
                        continue 'dirs;
                    }
                    zwc::Hit::Miss => {}
                }
            }
            if plain.is_file()
                && let Ok(file) = fpath::open(&plain, &self.automatic_fpath)
            {
                return Ok((plain, zwc::Code::Plain(file)));
            }
        }
        if let Some(message) = refused {
            return Err(Fault::error(message));
        }
        Err(missing_definition(name))
    }

    pub(super) fn load_function(
        &mut self,
        name: &[u8],
        fds: &Descriptors,
    ) -> Result<Arc<Function>> {
        let Some(entry) = self.functions.get(name).cloned() else {
            return Err(Fault::error(format!(
                "no such function: {}",
                String::from_utf8_lossy(name)
            )));
        };
        self.resolve_function(name, entry, fds)
    }

    fn resolve_function(
        &mut self,
        name: &[u8],
        entry: Arc<Function>,
        fds: &Descriptors,
    ) -> Result<Arc<Function>> {
        let FunctionKind::Pending {
            path,
            ksh,
            no_alias,
            explicit_style,
            fallback,
        } = &entry.kind
        else {
            return Ok(entry);
        };
        let ksh = if *explicit_style {
            *ksh
        } else {
            self.options.contains_id(opt!("kshautoload"))
        };
        let no_alias = *no_alias;
        let resolved;
        let lookup = match path.as_deref() {
            Some(p) if !p.is_absolute() => {
                resolved = self.locate(p);
                Some(resolved.as_path())
            }
            other => other,
        };
        let (path, code) = self.autoload_file(name, lookup, *fallback, fds)?;
        let (raw, ksh) = code.read(&path, ksh)?;
        let compiled = self.compile_file(raw, &path.to_string_lossy(), no_alias)?;
        let bytes = compiled.bytes;
        let options = self.parser_options();
        let tree = compiled.tree.map_err(|e| Fault {
            location: Some((String::from_utf8_lossy(name).into(), e.line)),
            ..Fault::error(e.message)
        })?;
        // A file containing just its own definition is accepted in both styles.
        let file: Arc<str> =
            Arc::from(String::from_utf8_lossy(&word::directory_bytes(&path)).as_ref());
        let script = tree.borrow_dependent();
        let mut loaded = FunctionKind::Body {
            location: (file.clone(), 0),
            source: bytes.into(),
            tree: tree.clone(),
            options,
            no_alias,
            ksh,
        };
        if script.list.len() == 1
            && script.list[0].rest.is_empty()
            && let [cmd] = script.list[0].first.commands.as_slice()
            && let Form::Function {
                names, definition, ..
            } = &cmd.form
            && names.len() == 1
            && names[0].as_bytes() == name
        {
            loaded = FunctionKind::Defined(Definition {
                location: (
                    file,
                    1 + tree.borrow_owner().text[..definition.as_ptr() as usize
                        - tree.borrow_owner().text.as_ptr() as usize]
                        .bytes()
                        .filter(|&b| b == b'\n')
                        .count(),
                ),
                no_alias,
                parse_options: options,
                definition: word::bytes(definition, tree.borrow_owner().encoding).into(),
                tree: FunctionCode::Parsed(tree.clone()),
            });
        }
        let loaded = Arc::new(Function {
            kind: loaded,
            sticky: entry.sticky.clone(),
            trace: entry.trace,
        });
        self.functions.insert(name.into(), loaded.clone());
        Ok(loaded)
    }

    pub(super) fn call_function(
        &mut self,
        name: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        self.call_function_as(name, name, args, fds)
    }

    pub(super) fn call_function_as(
        &mut self,
        handler: &[u8],
        name: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        key_span!(Function);
        let Some(entry) = self.functions.get(handler).cloned() else {
            return Err(Fault::error(format!(
                "no such function: {}",
                String::from_utf8_lossy(handler)
            )));
        };
        let mut saved_mode = None;
        if let Some(sticky) = entry.sticky.clone()
            && self.sticky.as_ref() != Some(&sticky)
        {
            saved_mode = Some((
                self.options,
                self.emulation,
                self.sticky.clone(),
                self.disabled.patterns,
            ));
            self.install_emulation(&sticky);
            self.sticky = Some(sticky);
        }
        let started = self.profile_enter();
        // zsh runs the body of a function file it has just loaded in the
        // loadautofunc context (execautofn_basic); later calls are shfunc only.
        let loading = matches!(entry.kind, FunctionKind::Pending { .. });
        let result = self
            .resolve_function(handler, entry, fds)
            .and_then(|loaded| {
                let loading = loading && matches!(loaded.kind, FunctionKind::Body { .. });
                let (no_alias, location) = match &loaded.kind {
                    FunctionKind::Defined(d) => (d.no_alias, d.location.clone()),
                    FunctionKind::Body {
                        no_alias, location, ..
                    } => (*no_alias, location.clone()),
                    FunctionKind::Pending { .. } => unreachable!(),
                };
                let previous = std::mem::replace(&mut self.no_alias, no_alias);
                let file = loading.then(|| location.0.clone());
                let result = self.with_completion_parameters(|sh| {
                    sh.function_scope(Some(name), location, args, fds, loaded.trace, |sh| {
                        let result = if loading {
                            sh.eval_context.push("loadautofunc".into());
                            let outer = std::mem::replace(&mut sh.script_file, file);
                            let result = sh.run_function(name, &loaded, fds);
                            sh.script_file = outer;
                            sh.eval_context.pop();
                            result
                        } else {
                            sh.run_function(name, &loaded, fds)
                        };
                        #[cfg(windows)]
                        if name == b"compdump" {
                            sh.drop_unmoved_dump();
                        }
                        result
                    })
                });
                self.no_alias = previous;
                result
            });
        if let Some(start) = started {
            self.profile_leave(name, start);
        }
        if let Some((options, mode, sticky, patterns)) = saved_mode {
            self.disabled.patterns = patterns;
            self.options = options;
            self.emulation = mode;
            self.sticky = sticky;
        }
        result
    }
    fn run_function(&mut self, name: &[u8], function: &Function, fds: &Descriptors) -> Result<i32> {
        self.current_shell_depth += 1;
        self.function_depth += 1;
        let result = self.run_function_body(name, function, fds);
        self.function_depth -= 1;
        self.current_shell_depth -= 1;
        if !self.history_stack.is_empty() {
            self.pop_function_history(fds);
        }
        result
    }
    fn run_function_body(
        &mut self,
        name: &[u8],
        function: &Function,
        fds: &Descriptors,
    ) -> Result<i32> {
        let label = String::from_utf8_lossy(name);
        match &function.kind {
            FunctionKind::Defined(def) => {
                self.run_tree(def.tree()?, def.parse_options, &label, fds, None)
            }
            FunctionKind::Body {
                tree, options, ksh, ..
            } => {
                let status = self.run_tree(tree, *options, &label, fds, Some(1))?;
                if *ksh {
                    let Some(loaded) = self.functions.get(name).cloned() else {
                        return Err(Fault::error(format!(
                            "{label}: function not defined by file"
                        )));
                    };
                    let FunctionKind::Defined(def) = &loaded.kind else {
                        return Err(Fault::error(format!(
                            "{label}: function not defined by file"
                        )));
                    };
                    return self.run_tree(def.tree()?, def.parse_options, &label, fds, None);
                }
                Ok(status)
            }
            FunctionKind::Pending { .. } => unreachable!(),
        }
    }

    pub(super) fn run_tree(
        &mut self,
        tree: &FunctionTree,
        options: zeta_parse::Options,
        label: &str,
        fds: &Descriptors,
        start: Option<usize>,
    ) -> Result<i32> {
        let line = self.line;
        let result = self.evaluate_script(
            tree.borrow_dependent(),
            tree.borrow_owner(),
            label,
            fds,
            start,
            options,
        );
        self.line = line;
        result
    }

    pub(super) fn function_builtin(
        &mut self,
        command: &'static str,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let error = |message| Fault {
            builtin: Some(command),
            ..Fault::error(message)
        };
        let mut flags = String::new();
        let mut disabled = String::new();
        let mut names_only = false;
        let mut indent = "\t".to_string();
        let mut indent_set = false;
        while let Some((arg, tail)) = args.split_first() {
            if !arg.starts_with(b"-") && !arg.starts_with(b"+") {
                break;
            }
            args = tail;
            if matches!(arg.as_slice(), b"--" | b"-" | b"+") {
                names_only = arg == b"+";
                break;
            }
            if command == "functions"
                && let Some(mut width) = arg.strip_prefix(b"-x")
            {
                if width.is_empty() {
                    let Some((value, tail)) = args.split_first() else {
                        return Err(error("argument expected: -x".into()));
                    };
                    width = value;
                    args = tail;
                }
                indent =
                    function_indent(width).map_err(|_| error("number expected after -x".into()))?;
                indent_set = true;
                continue;
            }
            let (active, other) = if arg.starts_with(b"+") {
                (&mut disabled, &mut flags)
            } else {
                (&mut flags, &mut disabled)
            };
            for flag in String::from_utf8_lossy(&arg[1..]).chars() {
                other.retain(|c| c != flag);
                if !active.contains(flag) {
                    active.push(flag);
                }
            }
        }
        let patterned = flags.contains('m') || disabled.contains('m');
        let copy = flags.contains('c') || disabled.contains('c');
        if disabled.contains('u')
            || flags.contains('k') && flags.contains('z')
            || copy && (indent_set || patterned)
            || flags.contains('X') && patterned
        {
            return Err(error("invalid option(s)".into()));
        }
        let math_remove = disabled.contains('M');
        if flags.contains('M') || math_remove {
            if indent_set
                || flags
                    .chars()
                    .chain(disabled.chars())
                    .any(|c| !"Mms".contains(c))
            {
                return Err(error("invalid option(s)".into()));
            }
            if patterned || args.is_empty() || math_remove {
                let mut selected = Vec::new();
                let mut status = 0;
                if args.is_empty() {
                    selected.extend(self.math_functions.keys().cloned());
                } else if patterned {
                    for arg in args {
                        match self.compile_pattern(arg) {
                            Ok(pattern) => selected.extend(
                                self.math_functions
                                    .keys()
                                    .filter(|name| pattern.matches(name.as_bytes()))
                                    .cloned(),
                            ),
                            Err(_) => {
                                status = self.report_at(
                                    error(format!(
                                        "bad pattern : {}",
                                        String::from_utf8_lossy(arg)
                                    )),
                                    fds,
                                    self.line,
                                );
                            }
                        }
                    }
                } else {
                    selected.extend(
                        args.iter()
                            .map(|arg| String::from_utf8_lossy(arg).into_owned()),
                    );
                }
                let mut out = Vec::new();
                for name in selected {
                    if math_remove && !args.is_empty() {
                        self.math_functions.remove(&name);
                    } else if let Some(f) = self.math_functions.get(&name) {
                        write!(
                            out,
                            "functions -M{} {name}",
                            if f.string { "s" } else { "" }
                        )?;
                        if f.string || f.min != 0 || f.max.is_some() || f.explicit_handler {
                            write!(out, " {}", f.min)?;
                        }
                        if f.explicit_handler || !f.string && f.max.is_some() {
                            write!(out, " {}", f.max.map_or(-1, |v| v as i64))?;
                        }
                        if f.explicit_handler {
                            out.push(b' ');
                            out.extend(expansion::quote_bytes(&f.handler));
                        }
                        out.push(b'\n');
                    }
                }
                crate::redirect::write_fd(self, fds, 1, &out)?;
                return Ok(status);
            }
            let (name, bounds) = args.split_first().unwrap();
            let count = |part, raw: &[u8]| -> Result<usize> {
                let value = String::from_utf8_lossy(raw);
                value
                    .parse()
                    .map_err(|_| error(format!("-M: invalid {part} number of arguments: {value}")))
            };
            let math_name = String::from_utf8_lossy(name);
            if !params::identifier(&math_name) {
                return Err(error(format!("-M {math_name}: bad math function name")));
            }
            let string = flags.contains('s');
            if bounds.len() > 3 {
                return Err(error("-M: too many arguments".into()));
            }
            let min = bounds
                .first()
                .map(|v| count("min", v))
                .transpose()?
                .unwrap_or(usize::from(string));
            if string && min != 1 {
                return Err(error("-Ms: must take a single string argument".into()));
            }
            let max = match bounds.get(1) {
                Some(v) if v == b"-1" => None,
                Some(v) => Some(count("max", v)?),
                None if bounds.is_empty() && !string => None,
                None => Some(min),
            };
            if max.is_some_and(|n| n < min) {
                return Err(error(format!(
                    "-M: invalid max number of arguments: {}",
                    String::from_utf8_lossy(&bounds[1]),
                )));
            }
            if string && (min != 1 || max != Some(1)) {
                return Err(error("-Ms: must take a single string argument".into()));
            }
            self.math_functions.insert(
                math_name.into_owned(),
                MathFunction {
                    handler: bounds.get(2).unwrap_or(name).clone(),
                    explicit_handler: bounds.get(2).is_some(),
                    min,
                    max,
                    string,
                },
            );
            return Ok(0);
        }
        if copy {
            let [source, destination] = args else {
                return Err(error("-c: requires two arguments".into()));
            };
            if !self.functions.contains_key(source) {
                return Err(error(format!(
                    "no such function: {}",
                    String::from_utf8_lossy(source)
                )));
            }
            let function = self.load_function(source, fds)?;
            self.define_function(destination.clone(), function)?;
            return Ok(0);
        }
        let registering = command == "autoload" || flags.contains(['u', 'U']);
        let preload = disabled.contains('X');
        let mut selection = Vec::new();
        let mut pattern_status = 0;
        if patterned {
            for arg in args {
                let pattern = match self.compile_pattern(arg) {
                    Ok(pattern) => pattern,
                    Err(_) => {
                        pattern_status = self.report_at(
                            error(format!("bad pattern : {}", String::from_utf8_lossy(arg))),
                            fds,
                            self.line,
                        );
                        continue;
                    }
                };
                selection.extend(
                    self.functions
                        .iter()
                        .filter(|(name, function)| {
                            pattern.matches(name)
                                && (!preload
                                    || matches!(function.kind, FunctionKind::Pending { .. }))
                        })
                        .map(|(name, _)| name.clone()),
                );
            }
            selection.sort();
            selection.dedup();
        }
        let args = if patterned {
            selection.as_slice()
        } else {
            args
        };
        let tracing = flags.contains(['t', 'T', 'W']) || disabled.contains(['t', 'T', 'W']);
        if tracing && (!registering || patterned && !preload) && !args.is_empty() {
            let mut missing = false;
            for name in args {
                if let Some(f) = self.functions.get_mut(name) {
                    f.trace.set(&flags, true);
                    f.trace.set(&disabled, false);
                } else {
                    missing = true;
                }
            }
            return Ok(pattern_status | i32::from(missing));
        }
        if registering && patterned && flags.contains(['U', 'k', 'z']) {
            // The flags go to the functions that wait to be loaded.
            for name in args {
                if let Some(FunctionKind::Pending { .. }) =
                    self.functions.get(name).map(|f| &f.kind)
                {
                    self.register_autoload(name, None, &flags, fds)?;
                }
            }
            return Ok(pattern_status);
        }
        if !registering || (patterned || args.is_empty()) && !flags.contains('X') && !preload {
            let mut names: Vec<_> = if args.is_empty() && !patterned {
                self.functions.keys().cloned().collect()
            } else {
                args.to_vec()
            };
            names.sort();
            let mut status = pattern_status;
            let ascii = self.ascii_locale();
            let mut out = Vec::new();
            names_only |= disabled.contains(['t', 'T', 'W', 'U', 'k', 'z', 'd']);
            for name in names {
                let Some(f) = self.functions.get(&name) else {
                    status = 1;
                    continue;
                };
                if registering && !patterned && !matches!(f.kind, FunctionKind::Pending { .. })
                    || flags.contains('t') && !f.trace.nested
                    || flags.contains('T') && !f.trace.local
                    || flags.contains('W') && !f.trace.warn_nested
                    || disabled.contains('t') && !f.trace.nested
                    || disabled.contains('T') && !f.trace.local
                    || disabled.contains('W') && !f.trace.warn_nested
                {
                    continue;
                }
                if names_only {
                    out.write_all(&name)?;
                } else {
                    f.print_definition(&name, &indent, ascii, &mut out)?;
                }
                out.write_all(b"\n")?;
            }
            crate::redirect::write_fd(self, fds, 1, &out)?;
            return Ok(status);
        }
        if flags.contains('X') {
            let name = self
                .callstack
                .iter()
                .rev()
                .find(|frame| frame.function)
                .map(|frame| frame.name.clone());
            let Some(name) = name else {
                self.abort_expansion();
                return Err(error("bad autoload".into()));
            };
            let path = match args {
                [] => None,
                [dir] => {
                    let base = std::path::Path::new(word::native(dir)?);
                    let base = if base.is_absolute() || dir.starts_with(b"/") {
                        base.to_path_buf()
                    } else {
                        self.locate(base)
                    };
                    Some(base.join(word::native(&name)?))
                }
                _ => return Err(error("-X: too many arguments".into())),
            };
            self.register_autoload(&name, path, &flags, fds)?;
            // zsh's eval_autoload invokes the stub through a one-line eval.
            let f = self.load_function(&name, fds).map_err(|mut error| {
                if error.location.is_none() && self.options.contains_id(opt!("evallineno")) {
                    error.location = Some(("(eval)".into(), 1));
                }
                error
            })?;
            let previous = std::mem::replace(&mut self.no_alias, flags.contains('U'));
            let result = self.run_function(&name, &f, fds);
            self.no_alias = previous;
            return result;
        }
        if flags.contains('w') {
            return Ok(self.autoload_wordcode(args, &flags, preload, command, fds));
        }
        let mut status = pattern_status;
        for arg in args {
            // Only an absolute path names a file; other text is a name.
            let file = std::path::Path::new(word::native(arg)?);
            let absolute = file.is_absolute() || arg.starts_with(b"/");
            let file = Some(file).filter(|f| absolute && f.file_name().is_some());
            let name = match file.and_then(std::path::Path::file_name) {
                Some(name) => name.as_encoded_bytes(),
                None => arg,
            };
            if let Some(f) = self.functions.get_mut(name)
                && !matches!(f.kind, FunctionKind::Pending { .. })
            {
                f.trace.set(&flags, true);
                status |= i32::from(preload);
                continue;
            }
            let path = file.map(PathBuf::from);
            self.register_autoload(name, path, &flags, fds)?;
            if preload && let Err(error) = self.load_function(name, fds) {
                // +X tries every name and leaves unsuccessful entries pending.
                status = self.report_at(error, fds, self.line);
                if self.jump.is_some() {
                    break;
                }
            }
        }
        Ok(status)
    }

    fn register_autoload(
        &mut self,
        name: &[u8],
        mut path: Option<PathBuf>,
        flags: &str,
        fds: &Descriptors,
    ) -> Result<()> {
        let mut explicit_style = flags.contains(['k', 'z']);
        let mut ksh = flags.contains('k');
        let mut no_alias = flags.contains('U');
        let mut fallback = flags.contains('d');
        let mut sticky = self.sticky.clone();
        let mut trace = Trace::default();
        if let Some(f) = self.functions.get(name) {
            trace = f.trace;
            if let FunctionKind::Pending {
                path: old,
                ksh: style,
                no_alias: unaliased,
                explicit_style: explicit,
                fallback: old_fallback,
            } = &f.kind
            {
                if path.is_none() {
                    path = old.clone();
                    fallback |= old_fallback;
                }
                if !explicit_style {
                    ksh = *style;
                    explicit_style = *explicit;
                }
                no_alias |= unaliased;
                sticky = f.sticky.clone();
            }
        }
        if flags.contains(['r', 'R']) {
            let resolved;
            let lookup = match path.as_deref() {
                Some(p) if !p.is_absolute() => {
                    resolved = self.locate(p);
                    Some(resolved.as_path())
                }
                other => other,
            };
            match self.autoload_file(name, lookup, fallback, fds) {
                Ok((resolved, _)) => path = Some(resolved),
                Err(e) if flags.contains('R') => {
                    // A required lookup aborts this input even in an OR list.
                    self.abort_expansion();
                    return Err(e);
                }
                Err(_) => {}
            }
        }
        trace.set(flags, true);
        self.functions.insert(
            name.to_vec(),
            Function {
                kind: FunctionKind::Pending {
                    path,
                    ksh,
                    no_alias,
                    explicit_style,
                    fallback,
                },
                sticky,
                trace,
            },
        );
        Ok(())
    }

    pub(super) fn emulate(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let error = |message| Fault {
            builtin: Some("emulate"),
            ..Fault::error(message)
        };
        let mut local = false;
        let mut reset = false;
        let mut list = false;
        while let Some((a, tail)) = args.split_first() {
            if !a.starts_with(b"-") {
                break;
            }
            args = tail;
            if matches!(a.as_slice(), b"-" | b"--") {
                break;
            }
            for &flag in &a[1..] {
                match flag {
                    b'L' => local = true,
                    b'R' => reset = true,
                    b'l' => list = true,
                    _ => return Err(error(format!("bad option: -{}", flag as char))),
                }
            }
        }
        let Some((name, rest)) = args.split_first() else {
            if local || reset {
                return Err(error("not enough arguments".into()));
            }
            let report = format!("{}\n", self.emulation);
            crate::redirect::write_fd(self, fds, 1, report.as_bytes())?;
            return Ok(0);
        };
        let mode = Emulation::mode(name)
            .or(compat::invocation_name(word::native(name)?).0)
            .unwrap_or("zsh");
        let mut overrides = BTreeMap::new();
        let mut rest = rest;
        let mut command = None;
        if list && !rest.is_empty() {
            return Err(error("too many arguments for -l".into()));
        }
        while let Some((arg, tail)) = rest.split_first() {
            let [sign @ (b'-' | b'+'), letters @ ..] = arg.as_slice() else {
                return Err(error(format!(
                    "unknown argument {}",
                    String::from_utf8_lossy(arg)
                )));
            };
            rest = tail;
            if letters == b"-" {
                if let Some(arg) = rest.first() {
                    return Err(error(format!(
                        "unknown argument {}",
                        String::from_utf8_lossy(arg)
                    )));
                }
                break;
            }
            for (i, &letter) in letters.iter().enumerate() {
                if letter == b'c' && *sign == b'-' {
                    command = Some(
                        rest.split_off_first()
                            .ok_or_else(|| error("string expected after -c".into()))?,
                    );
                    if let Some(arg) = rest.first() {
                        return Err(error(format!(
                            "unknown argument {}",
                            String::from_utf8_lossy(arg)
                        )));
                    }
                    break;
                }
                let option = if letter == b'o' {
                    let operand = &letters[i + 1..];
                    let operand = if operand.is_empty() {
                        rest.split_off_first()
                            .ok_or_else(|| error("string expected after -o".into()))?
                    } else {
                        operand
                    };
                    String::from_utf8_lossy(operand)
                        .to_ascii_lowercase()
                        .replace('_', "")
                } else {
                    builtins::option_letter(letter as char, matches!(mode, "sh" | "ksh"))
                        .ok_or_else(|| {
                            error(format!("bad option: {}{}", *sign as char, letter as char))
                        })?
                        .to_owned()
                };
                let (key, invert) = builtins::option_key(&option);
                if key == "restricted" && (*sign == b'-') ^ invert {
                    self.option(key, true, fds)
                        .map_err(|fault| error(fault.message))?;
                }
                if !builtins::OPTION_NAMES.contains(&key) {
                    return Err(error(format!("no such option: {option}")));
                }
                if matches!(key, "emacs" | "vi") {
                    self.report_at(
                        error(format!("can't change option: {option}")),
                        fds,
                        self.line,
                    );
                } else {
                    let on = (*sign == b'-') ^ invert;
                    if key == "privileged" && !on && !self.drop_privileges(fds, self.line) {
                        let option = if letter == b'o' {
                            option
                        } else {
                            format!("-{}", letter as char)
                        };
                        let fault = error(format!("can't change option: {option}"));
                        self.report_at(fault, fds, self.line);
                    } else {
                        overrides.insert(key.to_owned(), on);
                    }
                }
                if letter == b'o' {
                    break;
                }
            }
        }
        if local && command.is_some() {
            return Err(error("option -L incompatible with -c".into()));
        }
        let saved = command.map(|_| {
            (
                self.options,
                self.emulation,
                self.sticky.clone(),
                self.disabled.patterns,
            )
        });
        let spec = Arc::new(Emulation {
            mode,
            reset,
            overrides,
        });
        let local_options = [
            opt!("localoptions"),
            opt!("localpatterns"),
            opt!("localtraps"),
        ];
        if list {
            let (mut mask, mut values) = Self::emulation_options(&spec);
            if local {
                for option in local_options {
                    mask.insert_id(option);
                    values.insert_id(option);
                }
            }
            let mut report = String::new();
            for key in mask.iter() {
                let (name, invert) = builtins::option_name(key);
                if values.contains(key) == invert {
                    report.push_str("no");
                }
                report.push_str(name);
                report.push('\n');
            }
            crate::redirect::write_fd(self, fds, 1, report.as_bytes())?;
            return Ok(0);
        }
        self.install_emulation(&spec);
        if self.callstack.last().is_some_and(|frame| {
            frame.function
                && self
                    .functions
                    .get(&frame.name)
                    .is_some_and(|f| f.trace.nested)
        }) {
            self.options.insert_id(opt!("xtrace"));
        }
        if local {
            for option in local_options {
                self.options.insert_id(option);
            }
        }
        if let (Some(code), Some((options, mode, sticky, patterns))) = (command, saved) {
            self.sticky = Some(spec);
            // Enter the eval frame after installing the mode so EVALLINENO
            // and nested control flow follow the temporary options.
            let result = self
                .builtin(b"eval", std::slice::from_ref(code), fds)
                .expect("eval is a core builtin");
            self.disabled.patterns = patterns;
            self.options = options;
            self.emulation = mode;
            self.sticky = sticky;
            return result;
        }
        Ok(0)
    }

    fn install_emulation(&mut self, spec: &Emulation) {
        let (mask, values) = Self::emulation_options(spec);
        self.disabled.patterns = 0;
        self.options.apply(mask, values);
        for (name, on) in &spec.overrides {
            if *on {
                self.options.insert(name);
            } else {
                self.options.remove(name);
            }
        }
        self.emulation = spec.mode;
    }

    fn emulation_options(spec: &Emulation) -> (builtins::ShellOptions, builtins::ShellOptions) {
        let mode = spec.mode;
        // emulate -L is common in widgets. The base mask and values depend
        // only on the emulation and -R. Overrides remain per invocation.
        type Masks = (builtins::ShellOptions, builtins::ShellOptions);
        static MODES: [std::sync::OnceLock<Masks>; 8] = [const { std::sync::OnceLock::new() }; 8];
        let index = match mode {
            "zsh" => 0,
            "sh" => 1,
            "ksh" => 2,
            "csh" => 3,
            _ => unreachable!(),
        };
        *MODES[index + 4 * usize::from(spec.reset)].get_or_init(|| {
            let (mut mask, mut values) = Masks::default();
            for (i, &key) in builtins::OPTION_NAMES.iter().enumerate() {
                let reset = if spec.reset {
                    !matches!(
                        key,
                        "interactive"
                            | "login"
                            | "monitor"
                            | "privileged"
                            | "shinstdin"
                            | "singlecommand"
                            | "zle"
                    )
                } else {
                    matches!(
                        key,
                        "aliases"
                            | "aliasfuncdef"
                            | "allexport"
                            | "appendcreate"
                            | "autocd"
                            | "badpattern"
                            | "bareglobqual"
                            | "bgnice"
                            | "braceccl"
                            | "bsdecho"
                            | "cprecedences"
                            | "cdablevars"
                            | "chasedots"
                            | "chaselinks"
                            | "checkjobs"
                            | "checkrunningjobs"
                            | "clobber"
                            | "cshjunkiehistory"
                            | "cshjunkieloops"
                            | "cshjunkiequotes"
                            | "cshnullcmd"
                            | "cshnullglob"
                            | "equals"
                            | "errexit"
                            | "errreturn"
                            | "extendedglob"
                            | "evallineno"
                            | "functionargzero"
                            | "glob"
                            | "globalexport"
                            | "globassign"
                            | "globdots"
                            | "globstarshort"
                            | "globsubst"
                            | "histsubstpattern"
                            | "hup"
                            | "ignorebraces"
                            | "ignoreclosebraces"
                            | "ksharrays"
                            | "kshautoload"
                            | "kshglob"
                            | "kshoptionprint"
                            | "localoptions"
                            | "localloops"
                            | "localpatterns"
                            | "localtraps"
                            | "magicequalsubst"
                            | "multifuncdef"
                            | "multios"
                            | "nomatch"
                            | "nullglob"
                            | "numericglobsort"
                            | "octalzeroes"
                            | "pathdirs"
                            | "pathscript"
                            | "pipefail"
                            | "posixaliases"
                            | "posixargzero"
                            | "posixbuiltins"
                            | "posixcd"
                            | "posixidentifiers"
                            | "posixjobs"
                            | "posixstrings"
                            | "posixtraps"
                            | "pushdignoredups"
                            | "pushdminus"
                            | "pushdtohome"
                            | "rcexpandparam"
                            | "rcquotes"
                            | "shfileexpansion"
                            | "shglob"
                            | "shnullcmd"
                            | "shoptionletters"
                            | "shortloops"
                            | "shortrepeat"
                            | "shwordsplit"
                            | "typesetsilent"
                            | "typesettounset"
                            | "nounset"
                            | "warncreateglobal"
                            | "warnnestedvar"
                    )
                };
                if reset {
                    let (name, invert) = builtins::option_name(key);
                    let enabled = builtins::option_default(name, mode) ^ invert;
                    let id = builtins::OptionId::from_index(i);
                    mask.insert_id(id);
                    if enabled {
                        values.insert_id(id);
                    }
                }
            }
            (mask, values)
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::eval_at;

    // zsh 5.9 `jobs` text for each line (getjobtext), checked against zsh.
    #[test]
    fn job_text_is_the_parsed_command_on_one_line() {
        for (source, expected) in [
            (
                "sleep </dev/null >/dev/null 2>&1 5",
                "sleep 5 < /dev/null > /dev/null 2>&1",
            ),
            ("echo   a    b>x", "echo a b > x"),
            ("a && b || c", "a && b || c"),
            ("{ a; b } >x", "{ a; b; } > x"),
            ("( a\nb )", "( a; b; )"),
            ("( a & b )", "( a & b; )"),
            ("a | b |& c", "a | b 2>&1 | c"),
            ("if a; then b; else c; fi", "if a; then; b; else; c; fi"),
            ("for i in 1 2; do :; done", "for i in 1 2; do; :; done"),
            ("f() { a; b }", "f () { ... }"),
            ("() { a } x", "() { ... }"),
            ("{ a } always { b }", "{; a; } always {; b; }"),
            ("cat <<E\nit's\nE", r"cat <<<'it'\''s'"),
            ("cat <<E\n$x\nE", "cat <<<\"$x\""),
            ("cat <<'E'\n$x\nE", "cat <<<'$x'"),
        ] {
            let script = zeta_parse::parse(source).unwrap();
            let text = super::job_item_text(&script.list[0], &script.documents);
            assert_eq!(text, expected, "{source:?}");
        }
        let long = format!("print {}", "x".repeat(100));
        let script = zeta_parse::parse(&long).unwrap();
        assert_eq!(super::job_item_text(&script.list[0], &[]), long[..79]);
        let script = zeta_parse::parse("a; b & c").unwrap();
        let [_, b, _] = script.list.as_slice() else {
            panic!()
        };
        assert_eq!(super::job_pipeline_text(&b.first, &[]), "b");
    }

    #[test]
    fn autoload_preload_attempts_each_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("available"), "print loaded").unwrap();
        let (status, out, err) = eval_at(
            "fpath=(.); autoload +X missing available || print failed; fpath=(); (( $+functions[available] )) && available",
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "failed\nloaded\n");
        assert!(err.contains("missing"), "{err}");
    }

    #[test]
    fn autoload_x_inside_eval_loads_the_enclosing_function() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("oops"), "print oops loaded\n").unwrap();
        let (status, out, err) = eval_at(
            "fpath=(.); oops() { eval autoload -X }; oops; which -x2 oops",
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(
            out, "oops loaded\noops () {\n  print oops loaded\n}\n",
            "{err}"
        );
    }

    #[test]
    fn loaded_file_body_prints_from_its_parse_tree() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("f"),
            "print   a  # c\nif true; then print b; fi\n",
        )
        .unwrap();
        let (status, out, err) = eval_at("fpath=(.); autoload f; f; functions -x 3 f", dir.path());
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(
            out, "a\nb\nf () {\n   print a\n   if true\n   then\n      print b\n   fi\n}\n",
            "{err}"
        );
    }

    #[test]
    fn autoload_by_path_lists_its_folder_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let expected_frame = "abs () {\n\t# undefined\n\tbuiltin autoload -XUz /nosuch\n}\n";
        let (status, out, err) = eval_at(
            r#"zmodload zsh/parameter
autoload -Uz /nosuch/abs
functions abs
print -- ---
functions
print -- ---
functions -u
print -- ---
which abs
print -- ---
print -r -- "$functions[abs]""#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(err, "");
        assert_eq!(
            out,
            format!(
                "{expected_frame}---\n{expected_frame}---\n{expected_frame}---\n{expected_frame}---\nbuiltin autoload -XU\n"
            )
        );

        // Name-only autoload omits any folder.
        let (status, out, err) = eval_at(
            r#"zmodload zsh/parameter
autoload -Uz plain
functions plain
functions -u
which plain
print -r -- "$functions[plain]""#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(err, "");
        let plain_frame = "plain () {\n\t# undefined\n\tbuiltin autoload -XUz\n}\n";
        let expected = format!("{plain_frame}{plain_frame}{plain_frame}builtin autoload -XU\n");
        assert_eq!(out, expected);

        // Special characters in the folder are quoted as ${(q)...} does.
        let (status, out, err) = eval_at(
            r#"folder="/nosuch/a b/c'd\$e#f*g"
autoload -Uz "$folder/abs"
expected="builtin autoload -XUz ${(q)folder}"
[[ "$(functions abs)" == *"$expected"* ]] && print match
functions abs
autoload -Uz /nosuch/abs plain
whence -v abs plain"#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(err, "");
        assert_eq!(
            out,
            "match\nabs () {\n\t# undefined\n\tbuiltin autoload -XUz /nosuch/a\\ b/c\\'d\\$e\\#f\\*g\n}\n\
             abs is an autoload shell function from /nosuch/abs\nplain is an autoload shell function\n"
        );

        // Re-evaluating the printed text marks the function with the same folder.
        let (status, out, err) = eval_at(
            r#"autoload -Uz /nosuch/abs
saved=$(functions abs)
unfunction abs
eval "$saved"
abs 2>/dev/null
functions abs"#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(err, "");
        assert_eq!(out, expected_frame);

        // A real folder with special characters round-trips through eval and clears once loaded.
        let special = dir.path().join("a b'c");
        std::fs::create_dir(&special).unwrap();
        std::fs::write(special.join("myfn"), "print loaded:$1\n").unwrap();
        let (status, out, err) = eval_at(
            r#"zmodload zsh/parameter
fpath=()
autoload -Uz "$PWD/a b'c/myfn"
saved=$(functions myfn)
unfunction myfn
eval "$saved"
myfn ok
functions myfn
print -- ---
functions -u
print -- ---
which myfn
print -- ---
print -r -- "$functions[myfn]""#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(err, "");
        let loaded_frame = "myfn () {\n\tprint loaded:$1\n}\n";
        assert_eq!(
            out,
            format!("loaded:ok\n{loaded_frame}---\n---\n{loaded_frame}---\n\tprint loaded:$1\n")
        );
    }

    #[test]
    fn autoload_stub_directory_and_preload() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("lib")).unwrap();
        std::fs::write(dir.path().join("lib/stub"), "print $1").unwrap();
        std::fs::write(dir.path().join("lib/lazy"), "print loaded").unwrap();
        let (status, out, err) = eval_at(
            r#"fpath=()
stub() { autoload -X "$PWD/lib" }
stub first
stub second
fpath=(lib)
autoload +X lazy
autoload +X lazy || print defined
lazy"#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "first\nsecond\ndefined\nloaded\n", "{err}");
        assert_eq!(err, "");
    }

    #[test]
    fn autoload_copy_preserves_alias_style_and_trace() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("original"), "print ARG $1").unwrap();
        std::fs::write(
            dir.path().join("wrapped"),
            "print init; wrapped() { print $1 }",
        )
        .unwrap();
        let (status, out, err) = eval_at(
            r#"fpath=(.)
alias -g ARG=expanded
setopt kshautoload
autoload original
autoload -Uz original
functions -t original
functions -c original copied
functions +t original
original quiet
copied loud
unsetopt kshautoload
autoload -k wrapped
autoload +X wrapped
print ready
wrapped one
wrapped two"#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "ARG quiet\nARG loud\nready\ninit\none\ntwo\n", "{err}");
        assert!(err.contains("loud") && !err.contains("quiet"), "{err}");
    }

    #[test]
    fn emulate_flags_require_a_mode() {
        let dir = tempfile::tempdir().unwrap();
        for flag in ["-L", "-R", "-LR"] {
            let (status, out, err) = eval_at(&format!("emulate {flag}"), dir.path());
            assert_eq!(status.last, 1);
            assert!(out.is_empty());
            assert!(err.contains("not enough arguments"));
        }
    }

    #[test]
    fn emulate_command_uses_mode_eval_context_and_restores_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            r#"unsetopt beep
emulate -R sh -c 'emulate; print "$ZSH_EVAL_CONTEXT $LINENO"; [[ -o beep && -o shwordsplit ]] && print reset; false'
print "$? $ZSH_EVAL_CONTEXT"
emulate
[[ ! -o beep && ! -o shwordsplit ]]"#,
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "sh\ntoplevel:eval 2\nreset\n1 toplevel\nzsh\n");
        assert!(err.is_empty());
    }

    #[test]
    fn emulate_local_restores_options_and_traps_after_return() {
        let dir = tempfile::tempdir().unwrap();
        for (mode, defaults) in [
            ("zsh", "on off off off"),
            ("sh", "off on off off"),
            ("ksh", "off on on off"),
            ("csh", "off off off on"),
        ] {
            let code = format!(
                r#"setopt extendedglob
unsetopt beep
trap 'print outer' ZERR
f() {{
    emulate -L {mode}
    print "${{options[bareglobqual]}} ${{options[shwordsplit]}} ${{options[kshglob]}} ${{options[cshnullglob]}}"
    [[ ! -o extendedglob && ! -o beep && -o localpatterns ]] && print local
    trap 'print inner' ZERR
    false
    return 0
}}
f
false
emulate
[[ -o extendedglob && ! -o beep && ! -o localoptions && ! -o localtraps ]]"#
            );
            let (status, out, err) = eval_at(&code, dir.path());
            assert_eq!(status.last, 0, "{mode}: {err}");
            assert_eq!(
                out,
                format!("{defaults}\nlocal\ninner\nouter\nzsh\n"),
                "{mode}"
            );
            assert!(err.is_empty(), "{err}");
        }
    }
}

#[cfg(test)]
mod speed_tests {
    use super::*;

    #[test]
    fn function_bodies_are_shared_via_arc_and_support_self_redefinition() {
        let dir = tempfile::tempdir().unwrap();
        let fds = Descriptors::new();
        let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
        let sh = &mut session.shell;

        sh.evaluate(
            b"out=''; f() { f() { out+=new:; }; out+=old:; }; g() { out+=g:; }; functions -c g h; function m1 m2 { :; }",
            "test",
            &fds,
        )
        .unwrap();

        // Multi-name definitions and `functions -c` share the same Arc<Function>.
        assert!(Arc::ptr_eq(
            &sh.functions[b"m1".as_slice()],
            &sh.functions[b"m2".as_slice()]
        ));
        assert!(Arc::ptr_eq(
            &sh.functions[b"g".as_slice()],
            &sh.functions[b"h".as_slice()]
        ));

        // Mutating trace attributes copies on write without altering the original.
        sh.evaluate(b"functions -t h", "test", &fds).unwrap();
        assert!(!Arc::ptr_eq(
            &sh.functions[b"g".as_slice()],
            &sh.functions[b"h".as_slice()]
        ));
        assert!(sh.functions[b"h".as_slice()].trace.nested);
        assert!(!sh.functions[b"g".as_slice()].trace.nested);

        // Redefining a function inside its own body finishes executing the
        // original body via its held Arc<Function> and uses the new body next.
        let original = Arc::clone(&sh.functions[b"f".as_slice()]);
        sh.evaluate(b"f; f", "test", &fds).unwrap();
        assert!(!Arc::ptr_eq(&original, &sh.functions[b"f".as_slice()]));
        assert_eq!(sh.get("out").unwrap().scalar(), b"old:new:");
    }
}

#[cfg(test)]
#[path = "tests/assignment_functions.rs"]
mod assignment_functions;

/// utils.c's quotedzputs: a word with a character the locale cannot print
/// is written as $'...' with nicechar's \M- and \C- escapes.
pub(super) fn nice_quote(word: &[u8], ascii: bool) -> Option<Vec<u8>> {
    let printable = |c: char| !c.is_control() && (!ascii || c.is_ascii());
    let plain = word
        .utf8_chunks()
        .all(|chunk| chunk.invalid().is_empty() && chunk.valid().chars().all(printable));
    if plain {
        return None;
    }
    let mut out = b"$'".to_vec();
    for chunk in word.utf8_chunks() {
        for c in chunk.valid().chars() {
            if printable(c) {
                if matches!(c, '\'' | '\\') {
                    out.push(b'\\');
                }
                out.extend(c.to_string().bytes());
            } else {
                let mut buf = [0; 4];
                c.encode_utf8(&mut buf)
                    .bytes()
                    .for_each(|b| nice_byte(b, &mut out));
            }
        }
        chunk.invalid().iter().for_each(|&b| nice_byte(b, &mut out));
    }
    out.push(b'\'');
    Some(out)
}

/// utils.c's nicechar_sel with a quotable result.
fn nice_byte(byte: u8, out: &mut Vec<u8>) {
    let mut c = byte;
    if c & 0x80 != 0 {
        out.extend_from_slice(b"\\M-");
        c &= 0x7f;
    }
    match c {
        0x7f => out.extend_from_slice(b"\\C-?"),
        b'\n' => out.extend_from_slice(b"\\n"),
        b'\t' => out.extend_from_slice(b"\\t"),
        0..0x20 => out.extend_from_slice(&[b'\\', b'C', b'-', c + 0x40]),
        _ => out.push(c),
    }
}

#[cfg(test)]
#[path = "tests/c04_autoload_errors.rs"]
mod c04_autoload_errors;
