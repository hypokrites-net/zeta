//! Cursor properties changed by one invocation of the line editor.
use super::{Shell, Terminal};
use std::{collections::HashMap, io};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Form {
    // Steady DECSCUSR code. The corresponding blinking code is one less.
    shape: Option<u8>,
    blink: Option<bool>,
    hidden: bool,
    color: Option<[u8; 3]>,
}

impl Form {
    fn parse(properties: &str) -> Self {
        let mut form = Self::default();
        for property in properties.split(',') {
            match property {
                "block" => form.shape = Some(2),
                "underline" => form.shape = Some(4),
                "bar" => form.shape = Some(6),
                "blink" => form.blink = Some(true),
                "steady" => form.blink = Some(false),
                "hidden" => form.hidden = true,
                "none" => form = Self::default(),
                _ => {
                    if let Some(rgb) = property.strip_prefix("color=#")
                        && rgb.len() == 6
                        && rgb.bytes().all(|b| b.is_ascii_hexdigit())
                        && let Ok(value) = u32::from_str_radix(rgb, 16)
                    {
                        let [_, r, g, b] = value.to_be_bytes();
                        form.color = Some([r, g, b]);
                    }
                }
            }
        }
        form
    }
}

pub(super) struct Cursor {
    outer_context: crate::params::Saved,
    forms: HashMap<String, Form>,
    base: Form,
    current: Form,
    shape: bool,
    color: bool,
}

impl Cursor {
    pub(super) fn new(shell: &mut Shell) -> Self {
        // CURSOR_FORM belongs to one editor invocation, including vared.
        let outer_context = shell.snapshot("CURSOR_FORM");
        shell.variables.remove("CURSOR_FORM");
        shell.environment.remove("CURSOR_FORM");
        let extensions = shell
            .get(".term.extensions")
            .map(|d| d.fields())
            .unwrap_or_default();
        let disabled = |name: &[u8]| extensions.iter().any(|s| s == name);
        let mut forms = HashMap::new();
        if !disabled(b"-cursor") {
            forms.insert("insert".into(), Form::parse("bar"));
            forms.insert("pending".into(), Form::parse("underline"));
            if let Some(config) = shell.get("zle_cursorform") {
                for entry in config.fields() {
                    if entry == b"none" {
                        forms.clear();
                        break;
                    }
                    if let Ok(text) = std::str::from_utf8(&entry)
                        && let Some((context, properties)) = text.split_once(':')
                    {
                        forms.insert(context.to_owned(), Form::parse(properties));
                    }
                }
            }
        }
        Self {
            outer_context,
            base: forms
                .remove("base")
                .unwrap_or_else(|| Form::parse("steady")),
            forms,
            current: Form::default(),
            shape: !disabled(b"-cursor-shape"),
            color: !disabled(b"-cursor-color"),
        }
    }

    pub(super) fn custom(&mut self, name: &str, term: &mut dyn Terminal) -> io::Result<()> {
        if let Some(&form) = self.forms.get(name) {
            self.apply(term, form)?;
        }
        Ok(())
    }

    pub(super) fn update(&mut self, shell: &mut Shell, term: &mut dyn Terminal) -> io::Result<()> {
        if !self.forms.is_empty()
            && let Some(crate::Data::Scalar(name)) = shell.get("CURSOR_FORM")
            && let Ok(name) = std::str::from_utf8(&name)
            && let Some(&form) = self.forms.get(name)
        {
            return self.apply(term, form);
        }
        let e = shell.editor.as_ref().unwrap();
        // ESC can be the prefix of a longer binding. If the decoder already
        // read the next key, let it resolve the mode before changing the cursor.
        if e.last == "vi-cmd-mode" && e.queued != 0 {
            return Ok(());
        }
        let map = shell.keymaps.map_id(&e.map);
        let active = |name| map.is_some() && map == shell.keymaps.map_id(name);
        let context = if e.pending.is_some() || e.operator.is_some() {
            "pending"
        } else if e.visual.is_some() {
            if active("vicmd") {
                "visual"
            } else if e.line.cursor <= e.line.mark {
                "regionstart"
            } else {
                "regionend"
            }
        } else if active("vicmd") {
            "command"
        } else if e.overwrite {
            "overwrite"
        } else if active("viins") {
            "insert"
        } else {
            "edit"
        };
        let form = self
            .forms
            .get(context)
            .or_else(|| match context {
                "regionstart" | "regionend" => self.forms.get("region"),
                _ => None,
            })
            .copied()
            .unwrap_or_default();
        self.apply(term, form)
    }

    // Reset on the editing line, before the display advances to command output.
    pub(super) fn reset(&mut self, term: &mut dyn Terminal) -> io::Result<()> {
        self.apply(term, Form::default())
    }

    pub(super) fn finish(mut self, shell: &mut Shell, term: &mut dyn Terminal) -> io::Result<()> {
        // A read or paint error can bypass the normal end-of-line reset.
        let reset = self.reset(term);
        shell.restore(HashMap::from([("CURSOR_FORM".into(), self.outer_context)]));
        reset.and(term.restore())?;
        // User-supplied terminal restoration must follow ZLE's own reset.
        if let Some(crate::Data::Scalar(bytes)) = shell.get("POSTEDIT") {
            term.write(&bytes)?;
        }
        Ok(())
    }

    fn apply(&mut self, term: &mut dyn Terminal, next: Form) -> io::Result<()> {
        let old = self.current;
        if old == next {
            return Ok(());
        }
        // Record the attempted change so cleanup can undo a partial write.
        self.current = next;
        if old.hidden != next.hidden {
            term.write(if next.hidden {
                b"\x1b[?25l"
            } else {
                b"\x1b[?25h"
            })?;
        }
        // Base values only restore properties we previously changed.
        let show = old.hidden && !next.hidden;
        let blink = next.blink.or(self.base.blink);
        let shape = next.shape.or(old.shape.and(self.base.shape));
        if self.shape
            && let Some(code) = shape
        {
            if old.shape != next.shape || old.blink != next.blink || show {
                let code = code - u8::from(blink.unwrap_or(false));
                term.write(&[0x1b, b'[', b'0' + code, b' ', b'q'])?;
            }
        } else {
            if self.shape && old.shape.is_some() {
                term.write(b"\x1b[0 q")?;
            }
            // Showing the cursor and resetting the shape can both change blink.
            if (show || (self.shape && (old.shape.is_some() || old.blink != next.blink)))
                && let Some(on) = blink
            {
                term.write(if on { b"\x1b[?12h" } else { b"\x1b[?12l" })?;
            }
        }
        if self.color && old.color != next.color {
            if let Some([r, g, b]) = next.color.or(self.base.color) {
                term.write(format!("\x1b]12;rgb:{r:02x}00/{g:02x}00/{b:02x}00\x1b\\").as_bytes())?;
            } else {
                term.write(b"\x1b]112;\x1b\\")?;
            }
        }
        Ok(())
    }
}
