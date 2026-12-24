//! The widgets that the user names after what happens in the editor, and the
//! prompts of the searches, which call most of them. Order and arguments follow
//! Src/Zle/zle_{main,hist,keymap,utils}.c.
//! Copyright (c) 1992-1997 Paul Falstad. See THIRD-PARTY-NOTICES.md.
use super::{
    Decoder, Descriptors, Duration, Editor, Outcome, Redisplay, Result, Shell, Terminal,
    editor::{Hook, Memory, SearchEnd, SearchKey},
};
use crate::{Jump, history::History};
use std::io;

pub(super) const REDRAW: &str = "zle-line-pre-redraw";

/// Those that a builtin widget calls while it runs.
const INNER: [&str; 4] = [
    "zle-history-line-set",
    "zle-isearch-exit",
    "zle-isearch-update",
    "zle-keymap-select",
];

/// Frequent widgets that change neither the keymap nor the line of the history.
pub(super) fn quiet(w: &str) -> bool {
    matches!(
        w.trim_start_matches('.'),
        "self-insert" | "backward-delete-char" | "forward-char" | "backward-char"
    )
}

/// What a key of a search leaves to do.
#[derive(Default)]
pub(super) struct SearchStep {
    pub ring: bool,
    pub end: SearchEnd,
    /// The number of waiting keys that are left when the search is over.
    pub keep: Option<usize>,
}

impl Editor {
    /// Whether the redraw hook runs now: when the widget of a key has ended,
    /// or when a new line `begins` with text. Until then a widget may read
    /// more keys, which it does here in several steps.
    pub(super) fn redraws(&mut self, begins: bool) -> bool {
        let reads = self.pending.is_some()
            || self.operator.is_some()
            || self.named.is_some()
            || self.search.as_ref().is_some_and(|search| search.vi);
        if reads {
            return false;
        }
        let ran = std::mem::take(&mut self.key_ran);
        matches!(self.result, Outcome::Editing | Outcome::Accept)
            && (ran || begins && !self.line.text.is_empty())
    }
}

impl Shell<'_> {
    /// Whether the user, or `zle -A`, gave the name a widget.
    pub(super) fn has_hook(&self, name: &str) -> bool {
        self.widgets.contains_key(name)
            || self.completion_widgets.contains_key(name)
            || self.widget_links.get(name).is_some_and(Option::is_some)
            // `vared -i` and `vared -f` take any widget.
            || !name.starts_with("zle-") && self.builtin_widget(name).is_some()
    }

    /// Whether a hook runs when a new line is on the screen.
    pub(super) fn begins_line(&self) -> bool {
        let text = &self.editor.as_ref().unwrap().line.text;
        self.has_hook("zle-line-init") || !text.is_empty() && self.has_hook(REDRAW)
    }

    /// The widgets changed. Without a hook a key looks for none of them.
    pub(super) fn count_hooks(&mut self) {
        self.widget_hooks = INNER.iter().any(|name| self.has_hook(name));
    }

    /// Call a hook, which leaves `$?` alone. An interrupt keeps the others from
    /// running, as it does in zsh.
    pub(super) fn call_hook(&mut self, name: &str, arg: Option<&str>, fds: &Descriptors) {
        if self.jump.is_some() || !self.has_hook(name) {
            return;
        }
        let status = (self.last, self.pipeline.clone());
        let editor = self.editor.as_ref().unwrap();
        let last = editor.last.clone();
        // What the hook does with keys has nothing to do with this search.
        let search = editor.search.clone();
        let args: Vec<_> = arg.map(|arg| arg.as_bytes().to_vec()).into_iter().collect();
        if let Err(error) = self.invoke(name, &args, fds) {
            self.report(error, fds, None);
        }
        if !self.exits() {
            (self.last, self.pipeline) = status;
        }
        // It becomes $LASTWIDGET, except the one for each redraw.
        let last = if name == REDRAW { last } else { name.into() };
        let editor = self.editor.as_mut().unwrap();
        editor.last = last;
        if search.is_some() {
            editor.search = search;
        }
        // An error ends the hook only, but an interrupt all that runs.
        if editor.result != Outcome::Interrupt {
            self.forget_error();
        }
    }

    /// An error in a widget does not end what the shell does next.
    pub(super) fn forget_error(&mut self) {
        if let Some(Jump::Unsupported | Jump::TooDeep | Jump::EndInput) = self.jump {
            self.jump = None;
        }
    }

    /// Call a hook between two keys, with the terminal lent to it.
    pub(super) fn editor_hook(
        &mut self,
        name: &str,
        fds: &Descriptors,
        term: &mut impl Terminal,
        paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
        input: Option<(&mut Decoder, Option<Duration>)>,
    ) {
        if !self.has_hook(name) {
            return;
        }
        let arg = (name == REDRAW).then_some(name);
        let run = |sh: &mut Shell<'_>| {
            sh.call_hook(name, arg, fds);
            Ok(0)
        };
        if let Err(error) = self.with_refresh_input(run, term, paint, input) {
            self.report(error, fds, None);
        }
        self.forget_error();
    }

    /// Run what may call hooks in the middle, with the terminal lent if there
    /// are any.
    pub(super) fn with_terminal<T: Default + Send>(
        &mut self,
        run: impl FnOnce(&mut Shell<'_>) -> T + Send,
        fds: &Descriptors,
        term: &mut impl Terminal,
        paint: impl FnMut(&mut dyn Terminal, &Redisplay) -> io::Result<()> + Send,
        input: Option<(&mut Decoder, Option<Duration>)>,
    ) -> T {
        if !self.widget_hooks {
            return run(self);
        }
        let mut result = T::default();
        let run = |sh: &mut Shell<'_>| {
            result = run(sh);
            Ok(0)
        };
        if let Err(error) = self.with_refresh_input(run, term, paint, input) {
            self.report(error, fds, None);
        }
        self.forget_error();
        result
    }

    /// Run a part of the editor, which calls hooks where it changes the keymap
    /// or the line of the history. The editor is the shell's meanwhile.
    pub(super) fn with_hooks<T>(
        &mut self,
        fds: &Descriptors,
        run: impl FnOnce(&mut Editor, &History, &mut Hook<'_>) -> T,
    ) -> T {
        if !self.widget_hooks {
            let state = &mut *self.state;
            let editor = state.editor.as_mut().unwrap();
            return run(editor, &state.history, &mut |_, _, _| {});
        }
        let history = self.history.clone();
        let mut editor = self.take_editor();
        let result = run(&mut editor, &history, &mut |editor, name, arg| {
            if self.has_hook(name) {
                let stand_in = Editor::new("", "", 0, Memory::default(), false, false);
                let running = std::mem::replace(editor, stand_in);
                self.editor = Some(crate::Shared::new(running));
                self.call_hook(name, arg, fds);
                *editor = self.take_editor();
            }
        });
        self.editor = Some(crate::Shared::new(editor));
        result
    }

    pub(super) fn take_editor(&mut self) -> Editor {
        std::sync::Arc::unwrap_or_clone(self.editor.take().unwrap().0)
    }

    pub(super) fn select_keymap(&mut self, name: &str, fds: &Descriptors) {
        self.with_hooks(fds, |editor, _, hook| editor.select_keymap(name, hook));
    }

    /// An assignment to HISTNO. An event that does not exist changes nothing.
    pub(crate) fn set_history_line(&mut self, event: &crate::Data, fds: &Descriptors) {
        let event = String::from_utf8_lossy(&event.clone().scalar()).parse();
        if let Ok(event) = event {
            self.with_hooks(fds, |editor, history, hook| {
                editor.visit(history, event, hook)
            });
        }
    }

    /// A key while text to search for is typed. `text` is what it types.
    pub(super) fn search_key(
        &mut self,
        w: &str,
        text: Option<String>,
        fds: &Descriptors,
    ) -> SearchStep {
        let editor = self.editor.as_mut().unwrap();
        let search = editor.search.as_mut().unwrap();
        let keep = search.keep;
        if search.vi {
            return self.vi_search_key(w, text, fds);
        }
        let stay = |ring| SearchStep {
            ring,
            ..Default::default()
        };
        let key = match (w, text) {
            (_, Some(text)) => SearchKey::Text(text),
            ("quoted-insert" | "vi-quoted-insert", None) => return stay(true),
            ("backward-delete-char" | "vi-backward-delete-char", _) => {
                SearchKey::Delete { word: false }
            }
            ("backward-kill-word" | "vi-backward-kill-word" | "backward-delete-word", _) => {
                SearchKey::Delete { word: true }
            }
            ("vi-repeat-search" | "vi-rev-repeat-search", _) => SearchKey::Repeat {
                reverse: w == "vi-rev-repeat-search",
            },
            ("clear-screen" | "redisplay", _) => {
                editor.builtin(w, &[], &History::default(), "", false);
                self.call_hook("zle-isearch-update", None, fds);
                return stay(false);
            }
            // The keymap changes, and the search goes on.
            ("vi-cmd-mode", _) => {
                let map = if editor.map == "vicmd" {
                    "main"
                } else {
                    "vicmd"
                };
                self.select_keymap(map, fds);
                self.call_hook("zle-isearch-update", None, fds);
                return stay(false);
            }
            _ if w.starts_with("history-incremental-") => SearchKey::Go {
                forward: w.ends_with("forward"),
            },
            _ => {
                let end = match w {
                    "send-break" | "accept-search" => SearchEnd::Taken,
                    "accept-line"
                    | "accept-and-hold"
                    | "accept-and-infer-next-history"
                    | "accept-line-and-down-history" => SearchEnd::Run,
                    _ => SearchEnd::Again,
                };
                return SearchStep {
                    ring: self.end_search(w != "send-break", fds) != 0,
                    end,
                    keep,
                };
            }
        };
        let found = self.with_hooks(fds, |editor, history, hook| {
            editor.search_key(key, history, hook)
        });
        self.call_hook("zle-isearch-update", None, fds);
        stay(!found)
    }

    /// Leave an incremental search, and return its status.
    fn end_search(&mut self, accept: bool, fds: &Descriptors) -> i32 {
        self.with_hooks(fds, |editor, _, hook| editor.end_search(accept, hook));
        self.call_hook("zle-isearch-exit", None, fds);
        self.call_hook(REDRAW, Some(REDRAW), fds);
        let Some(search) = self.editor.as_mut().unwrap().search.take() else {
            return 0;
        };
        self.select_keymap(&search.map, fds);
        let editor = self.editor.as_mut().unwrap();
        editor.last = search.widget;
        editor.read_status = if accept { i32::from(search.failed) } else { 3 };
        editor.read_status
    }

    /// The same for the text after `/` and `?` in vi command mode.
    fn vi_search_key(&mut self, w: &str, text: Option<String>, fds: &Descriptors) -> SearchStep {
        let editor = self.editor.as_mut().unwrap();
        let query = &mut editor.search.as_mut().unwrap().query;
        let ring = match (w, text) {
            (_, Some(text)) => {
                query.push_str(&text);
                false
            }
            ("backward-delete-char" | "vi-backward-delete-char", _) => query.pop().is_none(),
            ("backward-kill-word" | "vi-backward-kill-word", _) => {
                let blank = |c: char| matches!(c, ' ' | '\t');
                let ident = |c: char| c.is_alphanumeric() || c == '_';
                let word = query.trim_end_matches(blank);
                let rest = match word.chars().next_back() {
                    Some(c) if ident(c) => word.trim_end_matches(ident),
                    _ => word.trim_end_matches(|c| !ident(c) && !blank(c)),
                };
                query.truncate(rest.len());
                false
            }
            ("clear-screen" | "redisplay", _) => {
                editor.builtin(w, &[], &History::default(), "", false);
                false
            }
            ("accept-line" | "vi-cmd-mode" | "send-break", _) => {
                let search = editor.search.take().unwrap();
                self.select_keymap(&search.map, fds);
                let found = w != "send-break"
                    && self.with_hooks(fds, |editor, history, hook| {
                        editor.finish_vi_search(history, search.query, search.forward, hook)
                    });
                let editor = self.editor.as_mut().unwrap();
                editor.last = search.widget;
                editor.read_status = i32::from(!found);
                return SearchStep {
                    ring: !found,
                    end: SearchEnd::Taken,
                    keep: search.keep,
                };
            }
            _ => true,
        };
        SearchStep {
            ring,
            ..Default::default()
        }
    }

    /// A key where the name of a widget is typed. Returns whether it ends the
    /// name, and whether the bell is to ring.
    pub(super) fn name_key(&mut self, w: &str, name: &mut String) -> (bool, bool) {
        let editor = self.editor.as_mut().unwrap();
        let keys = String::from_utf8_lossy(&editor.keys).into_owned();
        let ends = matches!(w, "accept-line" | "vi-cmd-mode");
        match w {
            "send-break" => return (true, false),
            "clear-screen" | "redisplay" => {
                editor.builtin(w, &[], &History::default(), "", false);
            }
            "backward-delete-char" | "vi-backward-delete-char" => {
                name.pop();
            }
            "kill-region" | "backward-kill-word" | "vi-backward-kill-word" => {
                while !matches!(name.pop(), None | Some('-')) {}
            }
            "kill-whole-line" | "vi-kill-line" | "backward-kill-line" => name.clear(),
            _ if ends && self.widget_exists(name) => return (true, false),
            "list-choices"
            | "delete-char-or-list"
            | "expand-or-complete"
            | "complete-word"
            | "expand-or-complete-prefix"
            | "accept-line"
            | "vi-cmd-mode" => return self.complete_name(name, ends),
            _ if matches!(keys.as_str(), " " | "\t") => return self.complete_name(name, false),
            "self-insert" if !keys.contains(char::is_control) => name.push_str(&keys),
            _ => return (false, true),
        }
        (false, false)
    }

    /// Go on with the name as far as all widgets do that begin with it.
    fn complete_name(&self, name: &mut String, ends: bool) -> (bool, bool) {
        let names = self.widget_names();
        let mut names = names.iter().filter(|w| w.starts_with(name.as_str()));
        let Some(first) = names.next() else {
            return (false, true);
        };
        let mut common = first.as_str();
        let mut only = true;
        for other in names {
            only = false;
            let same = common
                .chars()
                .zip(other.chars())
                .take_while(|(a, b)| a == b);
            common = &common[..same.map(|(c, _)| c.len_utf8()).sum()];
        }
        *name = common.into();
        (ends && only, false)
    }

    /// ^C came while a widget read keys, and its trap has run: the widget and
    /// the line end too.
    pub(super) fn end_widget(&mut self) {
        self.last = 130;
        self.jump = Some(Jump::TrapInterrupt);
    }

    /// A widget began a search: it goes on when the search is over.
    pub(super) fn search_in_widget(&mut self, fds: &Descriptors) -> Result<i32> {
        self.read_keys(false, fds, |editor| editor.search.is_none())?;
        let editor = self.editor.as_mut().unwrap();
        if editor.read_status < 0 {
            // ^C ends the widget too.
            editor.read_status = 0;
            self.end_widget();
            return Ok(1);
        }
        if let Some(search) = editor.search.take() {
            // There are no more keys.
            editor.map = search.map;
            editor.line = search.origin;
            if editor.result == Outcome::Eof {
                editor.result = Outcome::Editing;
            }
            return Ok(1);
        }
        Ok(editor.read_status)
    }
}
