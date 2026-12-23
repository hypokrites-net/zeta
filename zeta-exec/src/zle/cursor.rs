//! Cursor properties changed by one invocation of the line editor.
use super::{Shell, Terminal};
use std::{collections::HashMap, io};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Form {
    // Steady DECSCUSR code. The corresponding blinking code is one less.
    shape: Option<u8>,
    blink: Option<bool>,
    hidden: bool,
    // "none" clears the color flag but leaves the RGB channels for a reset.
    color: bool,
    rgb: u32,
}

impl Form {
    fn parse(properties: &str) -> Self {
        let mut form = Self::default();
        for property in properties.split(',') {
            if let Some(rgb) = property.strip_prefix("color=#") {
                let digits = rgb.bytes().take_while(u8::is_ascii_hexdigit).count();
                if !matches!(digits, 4 | 6) {
                    continue;
                }
                let value = u32::from_str_radix(&rgb[..digits], 16).unwrap();
                // ZLE accepts four hex digits, expanding the low three
                // nibbles with the high nibble folded into red.
                if digits == 4 {
                    let [_, _, red, gb] = value.to_be_bytes();
                    form.rgb =
                        u32::from_be_bytes([0, red | (red << 4), (gb >> 4) * 17, (gb & 15) * 17]);
                } else {
                    form.rgb |= value;
                }
                form.color = true;
                if digits != rgb.len() {
                    break;
                }
                continue;
            }
            // An unknown component is skipped. A recognized prefix followed
            // by junk applies that property and stops the list.
            let Some(name) = [
                "block",
                "underline",
                "bar",
                "blink",
                "steady",
                "hidden",
                "none",
            ]
            .into_iter()
            .find(|name| property.starts_with(name)) else {
                continue;
            };
            match name {
                "block" => form.shape = Some(2),
                "underline" => form.shape = Some(4),
                "bar" => form.shape = Some(6),
                "blink" => form.blink = Some(true),
                "steady" => form.blink = Some(false),
                "hidden" => form.hidden = true,
                "none" => {
                    form = Self {
                        rgb: form.rgb,
                        ..Self::default()
                    }
                }
                _ => unreachable!(),
            }
            if name != property {
                break;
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
        forms.insert("insert".into(), Form::parse("bar"));
        forms.insert("pending".into(), Form::parse("underline"));
        if let Some(crate::Data::Array(entries)) = shell.get("zle_cursorform") {
            for entry in entries {
                if entry == b"none" {
                    forms.clear();
                    break;
                }
                if let Ok(text) = std::str::from_utf8(&entry)
                    && let Some((context, properties)) = text.split_once(':')
                {
                    let form = Form::parse(properties);
                    if context == "region" {
                        forms.insert("regionstart".into(), form);
                        forms.insert("regionend".into(), form);
                    } else {
                        forms.insert(context.to_owned(), form);
                    }
                }
            }
        }
        // Visibility is a terminal capability independent of cursor extensions.
        let enabled = !disabled(b"-cursor");
        Self {
            outer_context,
            base: forms
                .remove("base")
                .unwrap_or_else(|| Form::parse("steady")),
            forms,
            current: Form::default(),
            shape: enabled && !disabled(b"-cursor-shape"),
            color: enabled && !disabled(b"-cursor-color"),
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
        let context = if e.overwrite {
            "overwrite"
        } else if e.pending.is_some() || e.operator.is_some() {
            "pending"
        } else if e.visual.is_some() {
            if active("vicmd") {
                "visual"
            } else if e.line.cursor < e.line.mark {
                "regionstart"
            } else {
                "regionend"
            }
        } else if active("vicmd") {
            "command"
        } else if active("viins") {
            "insert"
        } else {
            "edit"
        };
        let form = self.forms.get(context).copied().unwrap_or_default();
        self.apply(term, form)
    }

    // Reset on the editing line, before the display advances to command output.
    pub(super) fn reset(&mut self, term: &mut dyn Terminal) -> io::Result<()> {
        self.apply(term, Form::default())
    }

    /// Reset the cursor and leave the terminal with `leave`.
    pub(super) fn finish<T: Terminal>(
        mut self,
        shell: &mut Shell,
        term: &mut T,
        leave: impl FnOnce(&mut T) -> io::Result<()>,
    ) -> io::Result<()> {
        // A read or paint error can bypass the normal end-of-line reset.
        let reset = self.reset(term);
        shell.restore(HashMap::from([("CURSOR_FORM".into(), self.outer_context)]));
        reset.and(leave(term))?;
        // User-supplied terminal restoration must follow ZLE's own reset.
        if let Some(crate::Data::Scalar(bytes)) = shell.get("POSTEDIT") {
            term.write(&bytes)?;
        }
        Ok(())
    }

    fn apply(&mut self, term: &mut dyn Terminal, mut next: Form) -> io::Result<()> {
        let old = self.current;
        // A base attribute only takes effect after ZLE has changed it.
        // Compare effective terminal values, even when the context changed.
        next.hidden |= old.hidden && self.base.hidden;
        next.shape = next.shape.or(old.shape.and(self.base.shape));
        if !self.shape {
            next.shape = None;
        }
        let show = old.hidden && !next.hidden;
        let reshape = old.shape != next.shape;
        if !self.shape && !show {
            next.blink = old.blink;
        } else if reshape || show || old.blink.is_some() {
            next.blink = next.blink.or(self.base.blink);
            if !reshape && !show {
                next.blink = next.blink.or(old.blink);
            }
        }
        let restore_color = !next.color && (old.color || old.rgb != 0);
        if restore_color && self.base.color {
            next.color = true;
            next.rgb = self.base.rgb;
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
        if reshape && let Some(code) = next.shape {
            let code = code - u8::from(next.blink.unwrap_or(false));
            term.write(&[0x1b, b'[', b'0' + code, b' ', b'q'])?;
        } else {
            if reshape {
                term.write(b"\x1b[0 q")?;
            }
            // Showing the cursor and resetting its shape can both change blink.
            if (show || reshape || old.blink != next.blink)
                && let Some(on) = next.blink
            {
                term.write(if on { b"\x1b[?12h" } else { b"\x1b[?12l" })?;
            }
        }
        if self.color && (old.color != next.color || old.rgb != next.rgb) {
            if next.color {
                let [_, r, g, b] = next.rgb.to_be_bytes();
                term.write(format!("\x1b]12;rgb:{r:02x}00/{g:02x}00/{b:02x}00\x1b\\").as_bytes())?;
            } else if restore_color {
                term.write(b"\x1b]112;\x1b\\")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zle::{Editor, Input, test_editor};
    use crate::{Descriptors, Interactive};

    #[derive(Default)]
    struct Capture(Vec<u8>);

    impl Terminal for Capture {
        fn enter(&mut self) -> io::Result<()> {
            unreachable!()
        }
        fn restore(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<(usize, usize)> {
            unreachable!()
        }
        fn read(&mut self, _: Option<std::time::Duration>) -> io::Result<Input> {
            unreachable!()
        }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.0.extend_from_slice(bytes);
            Ok(())
        }
    }

    // Cursor bytes from vared under WSL's X07 zsh 5.9.999.3-test, with
    // vi/ve normalized as in X07termcontrol. Stock 5.9 lacks this feature.
    fn render(setup: &str, steps: &[fn(&mut Editor)]) -> String {
        let fds = Descriptors::new();
        let mut session =
            Interactive::with_io(std::env::current_dir().unwrap(), fds, false).unwrap();
        let shell = &mut session.shell;
        assert_eq!(
            shell
                .evaluate(setup.as_bytes(), "test", &session.fds)
                .unwrap(),
            0
        );
        shell.editor = Some(test_editor());
        let mut cursor = Cursor::new(shell);
        let mut term = Capture::default();
        for step in steps {
            step(shell.editor.as_mut().unwrap());
            cursor.update(shell, &mut term).unwrap();
        }
        cursor.finish(shell, &mut term, Terminal::restore).unwrap();
        String::from_utf8(term.0).unwrap()
    }

    fn insert(e: &mut Editor) {
        e.map = "viins".into();
    }

    fn command(e: &mut Editor) {
        e.map = "vicmd".into();
    }

    #[test]
    fn cursor_styles_are_array_entries_with_ordered_properties() {
        for (setup, expected) in [
            ("zle_cursorform=insert:block", "\x1b[6 q\x1b[0 q\x1b[?12l"),
            (
                "zle_cursorform=(insert:barred,blink)",
                "\x1b[6 q\x1b[0 q\x1b[?12l",
            ),
            (
                "zle_cursorform=(insert:bar,blink,steady,unknown,underline)",
                "\x1b[4 q\x1b[0 q\x1b[?12l",
            ),
            (
                "zle_cursorform=(insert:bar,hidden,none,block,blink)",
                "\x1b[1 q\x1b[0 q\x1b[?12l",
            ),
            (
                "zle_cursorform=(insert:hidden,bar,blink,color=#001122); .term.extensions=(-cursor)",
                "\x1b[?25l\x1b[?25h\x1b[?12l",
            ),
        ] {
            assert_eq!(render(setup, &[insert]), expected, "{setup}");
        }
    }

    #[test]
    fn cursor_color_components_and_resets() {
        for (style, expected) in [
            (
                "color=#0123",
                "\x1b]12;rgb:1100/2200/3300\x1b\\\x1b]112;\x1b\\",
            ),
            (
                "color=#1234",
                "\x1b]12;rgb:3200/3300/4400\x1b\\\x1b]112;\x1b\\",
            ),
            ("color=#abc,blink", "\x1b[?12h\x1b[?12l"),
            (
                "color=#FF0099,color=#111222",
                "\x1b]12;rgb:ff00/1200/bb00\x1b\\\x1b]112;\x1b\\",
            ),
            (
                "color=#abcdefg,blink",
                "\x1b]12;rgb:ab00/cd00/ef00\x1b\\\x1b]112;\x1b\\",
            ),
            (
                "color=#001122,none,bar",
                "\x1b[6 q\x1b[0 q\x1b[?12l\x1b]112;\x1b\\",
            ),
            (
                "color=#abc123 base:color=#abc123",
                "\x1b]12;rgb:ab00/c100/2300\x1b\\",
            ),
        ] {
            let setup = format!("zle_cursorform=(insert:{style})");
            assert_eq!(render(&setup, &[insert]), expected, "{style}");
        }
    }

    #[test]
    fn cursor_only_changes_attributes_that_differ() {
        for (forms, expected) in [
            (
                "insert:bar command:bar,blink",
                "\x1b[6 q\x1b[?12h\x1b[0 q\x1b[?12l",
            ),
            ("insert:bar command:bar,steady", "\x1b[6 q\x1b[0 q\x1b[?12l"),
            ("insert:bar,blink command:bar base:none", "\x1b[5 q\x1b[0 q"),
            (
                "insert:hidden,bar command:bar",
                "\x1b[?25l\x1b[6 q\x1b[?25h\x1b[?12l\x1b[0 q\x1b[?12l",
            ),
            ("insert:bar command:block base:block", "\x1b[6 q\x1b[2 q"),
            (
                "insert:blink,bar base:bar,steady command:bar",
                "\x1b[5 q\x1b[?12l",
            ),
        ] {
            let setup = format!("zle_cursorform=({forms})");
            assert_eq!(render(&setup, &[insert, command]), expected, "{forms}");
        }
    }

    #[test]
    fn cursor_region_order_and_mark_boundary() {
        for (forms, expected) in [
            (
                "region:bar regionstart:block",
                "\x1b[4 q\x1b[6 q\x1b[2 q\x1b[6 q\x1b[0 q\x1b[?12l",
            ),
            (
                "regionstart:block region:bar",
                "\x1b[4 q\x1b[6 q\x1b[0 q\x1b[?12l",
            ),
        ] {
            let setup = format!("bindkey -e; zle_cursorform=(edit:underline {forms})");
            let output = render(
                &setup,
                &[
                    |e| {
                        e.line.text = vec!['a', 'b'];
                        e.line.cursor = 2;
                    },
                    |e| {
                        e.visual = Some(false);
                        e.line.mark = 2;
                    },
                    |e| e.line.cursor = 1,
                    |e| e.line.cursor = 2,
                ],
            );
            assert_eq!(output, expected, "{forms}");
        }
    }

    #[test]
    fn cursor_overwrite_takes_priority_over_active_region() {
        let output = render(
            "bindkey -e; zle_cursorform=(edit:underline region:bar overwrite:block)",
            &[
                |_| {},
                |e| e.visual = Some(false),
                |e| e.overwrite = true,
                |e| e.overwrite = false,
            ],
        );
        assert_eq!(output, "\x1b[4 q\x1b[6 q\x1b[2 q\x1b[6 q\x1b[0 q\x1b[?12l");
    }
}
