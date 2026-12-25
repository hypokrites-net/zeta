use super::*;
use crate::Data;
use crate::tests::tempfile;
use std::{
    collections::VecDeque,
    fs,
    io::{Read, Seek},
    sync::Arc,
};
use tempfile::tempdir;

#[derive(Default)]
struct Scripted {
    queries: bool,
    size: Option<(usize, usize)>,
    events: VecDeque<Input>,
    on_paint: Option<Box<dyn Fn() + Send>>,
    output: Vec<u8>,
    transcript: Option<fs::File>,
    direct: bool,
    raw: bool,
    entries: usize,
    fail: bool,
    waits: Vec<Option<Duration>>,
    modes: Vec<&'static str>,
}
impl Scripted {
    fn keys(&mut self, bytes: &[u8]) {
        self.events.extend(bytes.iter().copied().map(Input::Byte));
    }
}
impl Terminal for Scripted {
    fn supports_queries(&self) -> bool {
        self.queries
    }
    fn pending_input(&self) -> (usize, fn() -> usize) {
        (
            self.events
                .iter()
                .take_while(|e| matches!(e, Input::Byte(_)))
                .count(),
            || 0,
        )
    }
    fn widget_writer(&mut self) -> Option<&mut (dyn Terminal + Send)> {
        if self.direct { Some(self) } else { None }
    }
    fn enter(&mut self) -> io::Result<()> {
        assert!(!self.raw);
        self.raw = true;
        self.entries += 1;
        self.modes.push("enter");
        Ok(())
    }
    fn pause(&mut self) -> io::Result<()> {
        self.modes.push("pause");
        self.restore()
    }
    fn release(&mut self) -> io::Result<()> {
        assert!(!self.raw);
        self.modes.push("release");
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        assert!(self.raw);
        self.raw = false;
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        self.reported_size().map(drawing_size)
    }
    fn reported_size(&self) -> io::Result<(usize, usize)> {
        Ok(self.size.unwrap_or((40, 8)))
    }
    fn write(&mut self, b: &[u8]) -> io::Result<()> {
        if let Some(check) = &self.on_paint {
            check();
        }
        if let Some(transcript) = &mut self.transcript {
            transcript.write_all(b)?;
        }
        self.output.extend(b);
        Ok(())
    }
    fn read(&mut self, wait: Option<Duration>) -> io::Result<Input> {
        self.waits.push(wait);
        if self.fail && self.events.is_empty() {
            return Err(io::Error::other("lost terminal"));
        }
        Ok(self.events.pop_front().unwrap_or(Input::Eof))
    }
}
fn assert_cursor_reset(output: &str, reset: &str, postedit: &str) {
    let (line, tail) = output.rsplit_once("\r\n").unwrap();
    assert_eq!(tail, postedit, "{output:?}");
    assert!(line.trim_end_matches('\r').ends_with(reset), "{output:?}");
}

#[test]
fn cursor_form_follows_prompt_and_resets_before_postedit() {
    let mut s = session();
    eval(&mut s, "bindkey -v; PS1=ready; POSTEDIT=done");
    let mut t = Scripted::default();
    t.events.push_back(Input::Resize);
    t.keys(b"exit\r");
    s.edit(&mut t).unwrap();
    let output = String::from_utf8_lossy(&t.output);
    let (prompt, editing) = output.split_once("\x1b[6 q").unwrap();
    assert!(prompt.contains("ready"), "{output:?}");
    assert!(!editing.contains("\x1b[6 q"));
    assert_cursor_reset(editing, "\x1b[0 q\x1b[?12l", "done");
}

#[test]
fn vared_resets_cursor_before_newline() {
    let mut s = session();
    eval(&mut s, "bindkey -v; POSTEDIT=done");
    let edit = VaredEdit {
        name: b"",
        allow_eof: false,
        allow_history: false,
        prompt: None,
        rprompt: None,
        init_map: None,
        vicmd_map: None,
        init_widget: None,
        finish_widget: None,
    };
    let mut t = Scripted::default();
    t.keys(b"abc\r");
    let value = s.shell.vared_edit(b"", &edit, &s.fds, &mut t).unwrap();
    assert_eq!(value.as_deref(), Some(&b"abc"[..]));
    assert_cursor_reset(
        &String::from_utf8_lossy(&t.output),
        "\x1b[0 q\x1b[?12l",
        "done",
    );
}

#[test]
fn cursor_form_resets_even_on_read_error() {
    let mut s = session();
    eval(&mut s, "TERM=xterm; bindkey -v");
    let mut t = Scripted {
        fail: true,
        ..Default::default()
    };
    t.keys(b"abc");
    assert!(s.edit(&mut t).is_err());
    let output = String::from_utf8_lossy(&t.output);
    assert_eq!(output.matches("\x1b[6 q").count(), 1);
    assert!(output.ends_with("\x1b[0 q\x1b[?12l"));
    assert!(!t.raw);
}

#[test]
fn cursor_form_skips_transient_command_mode_on_escape_lookahead() {
    let mut s = session();
    eval(&mut s, "bindkey -v; zle_cursorform=(overwrite:underline)");
    let mut t = Scripted::default();
    t.keys(b"exit\x1bR\r");
    s.edit(&mut t).unwrap();
    let output = String::from_utf8_lossy(&t.output);
    assert!(output.contains("\x1b[6 q\x1b[4 q"), "{output:?}");
    assert_eq!(output.matches("\x1b[0 q").count(), 1);
}

#[test]
fn cursor_form_local_to_nested_widget() {
    for (forms, keys, expected) in [
        (
            "inspect:underline command:block",
            "\x1bhgi",
            "\x1b[6 q\x1b[2 q\x1b[4 q\x1b[2 q",
        ),
        (
            "inspect:none command:underline",
            "\x1bgi",
            "\x1b[6 q\x1b[0 q\x1b[?12l\x1b[4 q",
        ),
        ("command:underline", "\x1bhgia", "\x1b[6 q\x1b[4 q\x1b[6 q"),
    ] {
        let mut s = session();
        eval(
            &mut s,
            &format!(
                r#"
            bindkey -v
            unsetopt promptcr promptsp
            PS1=
            examine() {{ () {{ local CURSOR_FORM=inspect }} }}
            zle -N examine
            bindkey -a gi examine
            zle_cursorform=( {forms} )
        "#
            ),
        );
        for direct in [true, false] {
            let mut t = Scripted {
                direct,
                ..Default::default()
            };
            t.keys(keys.as_bytes());
            s.edit(&mut t).unwrap();
            let output = String::from_utf8_lossy(&t.output);
            // The line's first paint resets attributes between the forms.
            let forms_only = without_attributes(&t.output);
            assert!(forms_only.starts_with(expected), "{forms}: {output:?}");
            assert_cursor_reset(&output, "\x1b[0 q\x1b[?12l", "");
        }
    }
}

#[test]
fn clipboard_yanks_use_selected_register() {
    let mut s = session();
    eval(&mut s, "bindkey -v; .term.extensions=( -query )");
    let mut t = Scripted {
        queries: true,
        ..Scripted::default()
    };
    t.keys(b"123 hello\x1b\"*ybh\"+y0\x03");
    s.edit(&mut t).unwrap();
    let output = String::from_utf8_lossy(&t.output);
    assert!(output.contains("\x1b]52;p;aGVsbA==\x1b\\"), "{output:?}");
    assert!(output.contains("\x1b]52;c;MTIz\x1b\\"), "{output:?}");
}

#[test]
fn terminal_integration_marks_commands_and_prompts() {
    let mut s = session();
    eval(
        &mut s,
        // A short PS1 keeps the right prompt on the first row; an inherited
        // multi-line PS1 from the environment would push RPROMPT off the line.
        "PS1=; .term.extensions=( -query modkeys-xterm -cursor ); RPROMPT=r; POSTEDIT=end",
    );
    let mut t = Scripted {
        queries: true,
        ..Scripted::default()
    };
    t.keys(b"\r:|\r:\rcd ..\r");
    s.edit(&mut t).unwrap();
    let out = String::from_utf8_lossy(&t.output);
    // Each prompt starts with the same application ID and a style reset,
    // including the continuation between the two halves of the pipeline.
    let markers: Vec<_> = out
        .split("\x1b]133;")
        .skip(1)
        .map(|part| {
            let (marker, tail) = part.split_once("\x1b\\").unwrap();
            if let Some(id) = marker.strip_prefix("A;cl=m;aid=z") {
                assert_eq!(id.len(), 6);
                assert!(tail.starts_with("\x1b[0m"));
            }
            marker
        })
        .collect();
    let start = markers[0];
    assert!(start.starts_with("A;cl=m;aid=z"));
    let primary = [start, "P;k=i", "P;k=r", "B"];
    assert_eq!(
        markers,
        [
            &primary[..],
            &primary,
            &[start, "P;k=s", "B", "C", "D"],
            &primary,
            &["C", "D"],
            &primary,
        ]
        .concat()
    );
    assert!(out.contains("\x1b]133;P;k=r\x1b\\r\x1b8"));
    assert!(out.contains("\x1b]133;B\x1b\\\x1b[>4;1m"));
    assert!(out.contains("\x1b[>4mend"));
    assert!(out.contains("\x1b]7;file://"));

    eval(&mut s, ".term.extensions=( -query -integration )");
    t.output.clear();
    t.keys(b"cd ..\r");
    s.edit(&mut t).unwrap();
    let out = String::from_utf8_lossy(&t.output);
    assert!(!out.contains("\x1b]133;") && !out.contains("\x1b]7;") && !out.contains("\x1b[>4"));
}

// X07termcontrol's two-line builtin pipeline returns to a fresh primary prompt.
// Only the six base64 characters of the application ID vary between runs.
fn assert_x07_prompts(setup: &str, keys: &[u8], edits: [&str; 3]) {
    let mut s = session();
    eval(
        &mut s,
        "unsetopt promptcr promptsp; bindkey -v; PS1='> '; RPS1=r; PS2='+ '; RPS2=",
    );
    eval(&mut s, setup);
    let mut t = Scripted {
        queries: true,
        size: Some((10, 4)),
        ..Default::default()
    };
    t.keys(keys);
    s.edit(&mut t).unwrap();

    let out = std::str::from_utf8(&t.output).unwrap();
    let start = "\x1b]133;A;cl=m;aid=z";
    let (id, _) = out
        .strip_prefix(start)
        .unwrap()
        .split_once("\x1b\\")
        .unwrap();
    assert_eq!(id.len(), 6);
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(&b))
    );
    let prompt = format!("{start}{id}\x1b\\\x1b[0m\x1b]133;P;k=");
    let primary = format!("{prompt}i\x1b\\> \x1b7      \x1b]133;P;k=r\x1b\\r\x1b8\x1b]133;B\x1b\\");
    let secondary = format!("{prompt}s\x1b\\+ \x1b]133;B\x1b\\");
    let command = "\x1b]133;C\x1b\\\x1b]133;D\x1b\\";
    let [first, continuation, eof] = edits;
    assert_eq!(
        out,
        format!(
            "{primary}{first}\r\r\n{secondary}{continuation}\r\r\n{command}{primary}{eof}\r\r\n"
        )
    );
}

#[test]
fn x07_right_prompt_restores_position_before_hiding_cursor() {
    // Disabling cursor extensions still permits hiding and showing the cursor.
    assert_x07_prompts(
        ".term.extensions=(-query -bracketed-paste -cursor); zle_cursorform=(insert:hidden,bar)",
        b":|\r:\r",
        [
            "\x1b[?25l:|\x1b[?25h\x1b[?12l",
            "\x1b[?25l:\x1b[?25h\x1b[?12l",
            "\x1b[?25l\x1b[?25h\x1b[?12l",
        ],
    );
}

#[test]
fn x07_secondary_prompt_changes_blink_without_reselecting_bar() {
    // Toggle overwrite only at PS2. Both modes use the same shape.
    assert_x07_prompts(
        ".term.extensions=(-query -bracketed-paste); bindkey '^O' overwrite-mode; \
         zle_cursorform=(insert:bar overwrite:bar,blink)",
        b":|\r\x0f:\r",
        [
            "\x1b[6 q:|\x1b[0 q\x1b[?12l",
            "\x1b[6 q\x1b[?12h:\x1b[0 q\x1b[?12l",
            "\x1b[6 q\x1b[0 q\x1b[?12l",
        ],
    );
}

// A widget refresh can put prompt and input bytes between cursor changes.
fn cursor_forms(output: &[u8]) -> Vec<u8> {
    output
        .windows(5)
        .filter(|s| s.starts_with(b"\x1b[") && s.ends_with(b" q"))
        .map(|s| s[2])
        .collect()
}

#[test]
fn cursor_form_uses_widget_context_until_unset() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        bindkey -v
        CURSOR_FORM=outer
        zle_cursorform=( review:underline )
        review() { CURSOR_FORM=review }
        resume() { unset CURSOR_FORM }
        zle -N review
        zle -N resume
        bindkey "^Xr" review
        bindkey "^Xf" resume
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b"\x18rex\x18fit\r");
    s.edit(&mut t).unwrap();
    let output = String::from_utf8_lossy(&t.output);
    assert_eq!(cursor_forms(&t.output), b"6460", "{output:?}");
    assert_eq!(s.shell.setting("CURSOR_FORM", ""), "outer");
}

#[test]
fn cursor_form_tracks_keymaps_and_pending_input() {
    let mut s = session();
    eval(
        &mut s,
        "bindkey -v; POSTEDIT=done; zle_cursorform=(command:block overwrite:blink,underline)",
    );
    let mut t = Scripted::default();
    t.keys(b"exit\x1b");
    t.events.push_back(Input::Timeout);
    t.keys(b"FiR\r");
    s.edit(&mut t).unwrap();
    let output = String::from_utf8_lossy(&t.output);
    assert_eq!(cursor_forms(&t.output), b"624230", "{output:?}");
    assert_cursor_reset(&output, "\x1b[0 q\x1b[?12l", "done");
}

#[test]
fn cursor_form_respects_base_and_extensions() {
    for (config, extensions, start, end) in [
        ("base:blink", "", "\x1b[5 q", "\x1b[0 q\x1b[?12h"),
        ("base:none", "", "\x1b[6 q", "\x1b[0 q"),
        (
            "insert:hidden,underline,color=#803030",
            "-cursor-shape",
            "\x1b[?25l\x1b]12;rgb:8000/3000/3000\x1b\\",
            "\x1b[?25h\x1b[?12l\x1b]112;\x1b\\",
        ),
        (
            "insert:hidden,underline,blink,color=#803030",
            "-cursor-color",
            "\x1b[?25l\x1b[3 q",
            "\x1b[?25h\x1b[0 q\x1b[?12l",
        ),
        ("none", "", "", ""),
        ("insert:bar", "-cursor", "", ""),
    ] {
        let mut s = session();
        eval(
            &mut s,
            &format!(
                "unsetopt promptcr promptsp; bindkey -v; zle_cursorform=( {config} ); .term.extensions=( {extensions} )"
            ),
        );
        let mut t = Scripted::default();
        t.keys(b"exit\r");
        s.edit(&mut t).unwrap();
        let output = String::from_utf8_lossy(&t.output);
        assert!(output.starts_with(start), "{output:?}");
        assert_cursor_reset(&output, end, "");
        if start.is_empty() {
            assert!(!output.contains(" q"), "{output:?}");
        }
    }
}

fn session() -> Interactive {
    let fds = (0..3)
        .map(|i| (i, Some(Arc::new(tempfile().unwrap()))))
        .collect();
    Interactive::with_io(std::env::current_dir().unwrap(), fds, false).unwrap()
}
fn eval(s: &mut Interactive, source: &str) {
    let result = s
        .shell
        .evaluate(source.as_bytes(), "test", &s.fds)
        .unwrap_or_else(|err| panic!("{source}: {err:?}"));
    assert_eq!(result, 0, "{source}: {}", output(s, 2));
}
fn output(s: &Interactive, fd: i32) -> String {
    let mut f = platform::file(&s.fds, fd).unwrap();
    f.rewind().unwrap();
    let mut text = String::new();
    f.read_to_string(&mut text).unwrap();
    text
}
fn play(s: &mut Interactive, t: &mut Scripted, vi: bool) -> (String, usize) {
    let result = play_on(s, t, vi);
    assert!(t.waits.len() < 10_000);
    result
}
fn play_on(s: &mut Interactive, t: &mut impl Terminal, vi: bool) -> (String, usize) {
    s.shell.history_settings();
    let initial = s
        .shell
        .buffer_stack
        .pop()
        .map_or(String::new(), |(line, _)| {
            String::from_utf8_lossy(&line).into_owned()
        });
    let e = Editor::new(
        &initial,
        "",
        s.history().number + 1,
        Memory::default(),
        vi,
        s.shell.options.contains("overstrike"),
    );
    s.shell.editor = Some(crate::Shared::new(e));
    let mut decoder = Decoder::default();
    loop {
        perform(
            &mut s.shell,
            &s.fds,
            t,
            &mut decoder,
            Some(Duration::from_millis(20)),
            |_, _| Ok(()),
        )
        .unwrap();
        if s.shell.editor.as_ref().unwrap().result != Outcome::Editing {
            break;
        }
    }
    let e = s.shell.editor.take().unwrap();
    (e.line.text.iter().collect(), e.line.cursor)
}
#[test]
fn menu_style_accepts_the_selection_before_accepting_the_line() {
    let mut s = session();
    eval(
        &mut s,
        "zmodload zsh/complist; zstyle ':completion:*' menu select; rc_choice_a() { : }; rc_choice_b() { : }",
    );
    let mut t = Scripted::default();
    t.keys(b"rc_choice_\t\t\r!\r");
    assert_eq!(play(&mut s, &mut t, false).0, "rc_choice_a!");
}
#[test]
fn widget_pushed_bytes_precede_pending_terminal_input() {
    let mut s = session();
    eval(
        &mut s,
        "push() { zle -U -- xy; zle -U ab; }; zle -N push; bindkey '^T' push",
    );
    let mut t = Scripted::default();
    t.keys(b"\x14!\r");
    assert_eq!(play(&mut s, &mut t, false).0, "abxy!");
}
#[test]
fn readable_fd_dispatches_without_typing_and_can_unregister_itself() {
    let mut s = session();
    let (read, mut write) = platform::pipe().unwrap();
    write.write_all(b"hello\n").unwrap();
    s.fds.insert(11, Some(Arc::new(read)));
    eval(
        &mut s,
        "got_data() { read -u $1 result; zle -F $1; }; zle -F 11 got_data",
    );
    let mut term = Scripted::default();
    term.events.push_back(Input::Timeout);
    play(&mut s, &mut term, false);
    assert_eq!(s.shell.get("result").unwrap().scalar(), b"hello");
    assert!(s.shell.fd_handlers.is_empty());
    assert_eq!(term.waits.first(), Some(&Some(Duration::ZERO)));
    assert_eq!(output(&s, 2), "");
}
#[test]
fn fd_registration_listing_preserves_a_handler_until_hangup() {
    let mut s = session();
    let (read, write) = platform::pipe().unwrap();
    s.fds.insert(12, Some(Arc::new(read)));
    drop(write);
    eval(
        &mut s,
        "ended() { reason=$2; zle -F $1; }; zle -F 12 ended; zle -FL 12",
    );
    assert!(output(&s, 1).contains("12"));
    play(&mut s, &mut Scripted::default(), false);
    assert_eq!(s.shell.get("reason").unwrap().scalar(), b"hup");
    assert!(s.shell.fd_handlers.is_empty());
}
#[test]
fn filename_completion_keeps_substitutions_and_backslashes_literal() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    fs::write(dir.path().join("x`probe` file"), []).unwrap();
    eval(
        &mut s,
        "probe() { print -u2 called }; bindkey '^T' menu-complete",
    );
    for quote in ["", "\"", "'"] {
        let mut terminal = Scripted::default();
        terminal.keys(format!("print -r -- {quote}x\t").as_bytes());
        let line = play(&mut s, &mut terminal, false).0;
        eval(&mut s, &line);
    }
    assert_eq!(output(&s, 2), "");
    assert_eq!(output(&s, 1), "x`probe` file\n".repeat(3));
    eval(&mut s, r"print -r -- C:\`probe\`");
    assert!(output(&s, 1).ends_with("C:`probe`\n"));

    // A synthetic candidate can contain a literal backslash on Windows too.
    eval(
        &mut s,
        r#"_paths_test() { compadd -- 'x\`probe`a' 'x\`probe`b' }
        zle -C paths-test complete-word _paths_test
        zle -C paths-menu menu-complete _paths_test
        bindkey '^I' paths-test
        bindkey '^T' paths-menu"#,
    );
    for (keys, expected) in [(b'\t', r"x\\\`probe\`"), (0x14, r"x\\\`probe\`a")] {
        let mut terminal = Scripted::default();
        terminal.keys(&[b'x', keys]);
        assert_eq!(play(&mut s, &mut terminal, false).0, expected);
    }
}
#[test]
fn completion_edits_commands_files_parameters_and_cycles_menu() {
    let mut s = session();
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("two words.txt"), b"").unwrap();
    s.shell.cwd = dir.path().into();
    eval(
        &mut s,
        "bindkey -e; zmodload zsh/complist; bindkey '^G' menu-select; bindkey '^T' menu-complete; zeta_test_cmd() { : }; zeta_test_param=hello; zeta_aa() { : }; zeta_ab() { : }",
    );
    for (keys, expected) in [
        (&b"zeta_test_c\t"[..], "zeta_test_cmd "),
        (b"print two\t", "print two\\ words.txt "),
        (b"print $zeta_test_p\t", "print $zeta_test_param "),
        (b"zeta_a\x14\x14", "zeta_ab"),
        (b"zeta_a\x07\x1b[C\r!", "zeta_ab!"),
    ] {
        let mut t = Scripted::default();
        t.keys(keys);
        assert_eq!(play(&mut s, &mut t, false).0, expected);
    }
}
#[test]
fn file_list_and_menu_survive_a_reporting_widget_redraw() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    fs::create_dir(dir.path().join("folder")).unwrap();
    fs::write(dir.path().join("note"), b"").unwrap();
    eval(
        &mut s,
        r#"
        PS1='>'
        setopt noalwayslastprompt
        zmodload zsh/complist
        ZLS_COLORS='lc=[:rc=]:ec=;:fi=file:di=dir'
        _fileset() { compadd -f -J files -X 'File choices' -- note folder }
        zle -C pick complete-word _fileset
        report() { zle pick; print -r -- "<$LBUFFER>|<$RBUFFER>"; zle clear-screen; zle -R }
        zle -N report
        bindkey '^I' report
        save_line() { saved=$BUFFER; zle accept-line }
        zle -N save_line
        bindkey '^T' save_line
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b": \t\t\t\t \x14\x04");
    s.edit(&mut t).unwrap();
    assert_eq!(
        output(&s, 1),
        "<: >|<>\n<: folder/>|<>\n<: note>|<>\n<: folder/>|<>\n"
    );
    let screen = String::from_utf8(t.output).unwrap();
    assert_eq!(
        screen
            .matches("File choices\r\n[dir]folder;[0]/;[0]  ;[file]note;[0]   ;")
            .count(),
        1,
        "{screen:?}"
    );
    assert_eq!(s.shell.get("saved").unwrap().scalar(), b": folder ");
    assert_eq!(s.shell.get("COLUMNS").unwrap().scalar(), b"40");
    assert_eq!(s.shell.get("LINES").unwrap().scalar(), b"8");
}

#[test]
fn terminal_dimensions_stay_integers_with_their_attributes() {
    let mut s = session();
    let size = |s: &mut Interactive, size| s.shell.editor_dimensions(size);
    size(&mut s, (80, 24));
    eval(
        &mut s,
        "print $((COLUMNS-5)) $((LINES-1)) ${(t)COLUMNS} ${(t)LINES}; \
         typeset -x COLUMNS; typeset -i16 LINES",
    );
    size(&mut s, (100, 30));
    eval(
        &mut s,
        "print $COLUMNS $LINES $((LINES-1)) ${(t)COLUMNS}; typeset +x COLUMNS; typeset -i10 LINES",
    );
    assert_eq!(s.shell.environment.get("COLUMNS"), None);
    size(&mut s, (90, 31));
    assert_eq!(s.shell.environment.get("COLUMNS"), None);
    assert_eq!(
        output(&s, 1),
        "75 23 integer-special integer-special\n100 16#1E 29 integer-export-special\n"
    );
}

#[test]
fn an_exported_terminal_dimension_reaches_the_environment() {
    let mut s = session();
    s.shell.editor_dimensions((80, 24));
    eval(&mut s, "export COLUMNS");
    s.shell.editor_dimensions((100, 24));
    assert_eq!(s.shell.environment.get("COLUMNS"), Some("100".as_ref()));
}

#[test]
fn an_assigned_terminal_dimension_stands_until_a_resize_or_a_foreground_job() {
    let mut s = session();
    s.shell.editor_dimensions((80, 24));
    eval(&mut s, "COLUMNS=30+10; LINES=0; print $COLUMNS $LINES");
    s.shell.editor_dimensions((80, 24));
    eval(
        &mut s,
        "print $COLUMNS; COLUMNS=-3; print $COLUMNS; COLUMNS=41",
    );
    s.shell.editor_dimensions((80, 25));
    eval(&mut s, "print $COLUMNS $LINES; COLUMNS=42");
    s.shell.window_stale = true;
    s.shell.editor_dimensions((80, 25));
    eval(&mut s, "print $COLUMNS");
    assert_eq!(output(&s, 1), "40 24\n40\n80\n80 25\n80\n");
}

#[test]
fn an_unset_terminal_dimension_stays_unset_and_keeps_its_type() {
    let mut s = session();
    s.shell.editor_dimensions((80, 24));
    eval(&mut s, "export COLUMNS; unset COLUMNS");
    s.shell.editor_dimensions((100, 24));
    eval(
        &mut s,
        "print ${+COLUMNS} \"$COLUMNS\"; COLUMNS=30; print $COLUMNS ${(t)COLUMNS}",
    );
    assert_eq!(output(&s, 1), "0 \n30 integer-export-special\n");
}

#[test]
fn a_local_terminal_dimension_is_an_integer_with_the_outer_value() {
    let mut s = session();
    s.shell.editor_dimensions((80, 24));
    eval(
        &mut s,
        "f() { local COLUMNS=3+4 LINES; print $COLUMNS $LINES ${(t)LINES}; }; f; print $COLUMNS; \
         g() { local -h COLUMNS=q; print $COLUMNS ${(t)COLUMNS}; }; g; print $COLUMNS",
    );
    assert_eq!(
        output(&s, 1),
        "7 24 integer-local-special\n80\nq scalar-local-hide\n80\n"
    );
}

#[test]
fn terminfo_gives_the_size_of_the_terminal() {
    let mut s = session();
    s.shell.editor_dimensions((101, 33));
    eval(
        &mut s,
        "zmodload zsh/terminfo; TERM=xterm; print $terminfo[cols] $terminfo[lines]",
    );
    assert_eq!(output(&s, 1), "101 33\n");
}

#[test]
fn precmd_sees_the_terminal_size_at_the_first_prompt() {
    let mut s = session();
    eval(&mut s, "precmd() { print $((COLUMNS-1)) $((LINES-1)) }");
    let mut t = Scripted::default();
    t.keys(b"\x04");
    s.edit(&mut t).unwrap();
    assert_eq!(output(&s, 1), "39 7\n");
}

#[test]
fn an_unsized_editor_preserves_the_shell_dimensions() {
    let mut s = session();
    eval(
        &mut s,
        "COLUMNS=100 LINES=50; precmd() { print $COLUMNS $LINES }",
    );
    let mut t = Scripted {
        size: Some((0, 0)),
        ..Default::default()
    };
    t.events.push_back(Input::Resize);
    t.keys(b"print $COLUMNS $LINES; exit\r");
    s.edit(&mut t).unwrap();
    assert_eq!(output(&s, 1), "100 50\n100 50\n");
}

#[test]
fn ignored_suffix_stays_right_of_the_cursor_when_menu_completion_starts() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        setopt completeinword
        _prefixes() { ISUFFIX=$SUFFIX SUFFIX=''; compadd -- file1 file2 }
        zle -C prefixes complete-word _prefixes
        bindkey '^I' prefixes
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b"x suf\x1bbf\t\t\t");
    assert_eq!(play(&mut s, &mut t, false), ("x file1suf".into(), 7));
}

#[test]
fn compvalues_tracks_separated_values_and_argument_actions() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        _values_test() {
            local -a plain required optional
            local -A used
            compvalues -i -w -s , desc '(b)a' b 'c:key:(x y)' '*d'
            compvalues -V plain required optional
            compvalues -D descr action
            compvalues -v used
            print -r -- "$IPREFIX|$PREFIX|${(j:,:)plain}|${(j:,:)required}|$descr|$action|${+used[a]}"
        }
        zle -C value complete-word _values_test
        bindkey '^I' value
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b"x a d,c=x\t");
    play(&mut s, &mut t, false);
    assert_eq!(output(&s, 1), "d,c=|x|d|c|key|(x y)|1\n");
}

// All answers are those of zsh 5.9.3.
#[test]
fn compadd_takes_arrays_with_k_and_gives_quoted_matches() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        _given() {
          local -a arr=('b file' 'b$x' "b'q" c) w
          local -A as=(b1 v1 c1 v2)
          local sc=bscalar o
          for o in "-A w -a arr" "-A w -Q -a arr" "-O w -a arr" "-O w -k arr" "-O w -k as" \
              "-O w -a sc" "-O w -k sc" "-O w -a arr[2,3]" "-O w -a arr[2]" "-O w -k as[(I)b*]" \
              "-O w -a as[b1]" "-O w -a arr[9]"; do
            w=(unset)
            compadd ${=o}
            print -r -- "$? ${(j:|:)w}"
          done
          print --
        }
        zle -C given complete-word _given
        bindkey '^I' given
    "#,
    );
    for keys in [&b"x b\t"[..], b"x 'b\t", b"x \"b\t"] {
        let mut t = Scripted::default();
        t.keys(keys);
        play(&mut s, &mut t, false);
    }
    let shown = output(&s, 1);
    let runs: Vec<_> = shown.split_terminator("\n\n").collect();
    assert_eq!(
        runs[0],
        "1 b\\ file|b\\$x|b\\'q\n1 b file|b$x|b'q\n1 b file|b$x|b'q\n1 b file|b$x|b'q\n1 b1\n1 \n1 \n1 b$x|b'q\n1 b$x\n1 b1\n1 \n1 "
    );
    assert_eq!(runs[1].lines().next(), Some("1 b file|b$x|b'\\''q"));
    assert_eq!(runs[2].lines().next(), Some("1 b file|b\\$x|b'q"));
}

#[test]
fn an_open_parameter_expansion_gives_the_context_of_a_completion() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        observe() {
            print -r -- "$compstate[context]|$compstate[parameter]|$IPREFIX|$PREFIX"
        }
        zle -C observe-word complete-word observe
        bindkey '^I' observe-word
    "#,
    );
    for (word, found) in [
        ("$pa", "parameter||$|pa"),
        ("a$pa", "parameter||$|pa"),
        ("$#pa", "parameter|||pa"),
        ("${pa", "brace_parameter||${|pa"),
        ("${(", "brace_parameter|||${("),
        ("${(k", "brace_parameter|||${(k"),
        ("${(s.:.)pa", "brace_parameter|||pa"),
        ("${+pa", "brace_parameter|||pa"),
        ("${(k)${pa", "brace_parameter||${|pa"),
        ("${pa:h", "brace_parameter|||${pa:h"),
        ("\"${(k)pa", "brace_parameter|||pa"),
        ("${pa}x", "command|||${pa}x"),
        ("'${(", "command|||${("),
        ("\\$pa", "command|||$pa"),
        ("$(pa", "command|||pa"),
    ] {
        let mut t = Scripted::default();
        t.keys(format!("echo {word}\t").as_bytes());
        play(&mut s, &mut t, false);
        let shown = output(&s, 1);
        assert_eq!(shown.lines().last(), Some(found), "{word}");
    }
}

#[test]
fn the_parameters_of_a_completion_are_local_and_special() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        zmodload zsh/parameter
        types() {
            local name
            for name in words CURRENT PREFIX QIPREFIX compstate; do
                print -r -- "$parameters[$name]"
            done
            print -r -- $+parameters[compquote]
        }
        zle -C types complete-word types
        bindkey '^I' types
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b"x a\t");
    play(&mut s, &mut t, false);
    assert_eq!(
        output(&s, 1),
        "array-local-special\ninteger-local-special\nscalar-local-special\n\
         scalar-local-readonly-special\nassociation-local-special\n0\n"
    );
}

#[test]
fn compadd_filter_keeps_parallel_descriptions_aligned() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        _items() {
          local -a names=(a bee boat) descriptions=(skip striped blue)
          compadd -D descriptions -O names -a names
          print -l -- "$descriptions[@]" "$names[@]"
          compadd -d descriptions -a names
        }
        zle -C items complete-word _items
        bindkey '^I' items
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b"x b\t\r");
    play(&mut s, &mut t, false);
    assert_eq!(output(&s, 1), "striped\nblue\nbee\nboat\n");
}

#[test]
fn completion_lists_equal_labels_and_sorts_their_insertions_numerically() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        labels=(kit kit addon)
        _kits() { compadd -l -X '100%% ready' -J kits -omatch,num -d labels -- pkg11 pkg2 pkg10 }
        zle -C kits list-choices _kits
        bindkey '^I' kits
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b": \t\r\x04");
    s.edit(&mut t).unwrap();
    let screen = String::from_utf8(t.output).unwrap().replace('\r', "");
    assert!(screen.contains("100% ready\nkit\naddon\nkit"), "{screen:?}");
}

#[test]
fn moving_left_after_completion_removes_only_the_generated_space() {
    let mut s = session();
    eval(
        &mut s,
        "_one() { compadd -- violet }; zle -C one complete-word _one; bindkey '^I' one",
    );
    let mut t = Scripted::default();
    t.keys(b": vi  tail\x01\x1b[C\x1b[C\x1b[C\x1b[C\t\x02");
    assert_eq!(play(&mut s, &mut t, false), (": violet  tail".into(), 7));
}

#[test]
fn combined_matchers_keep_typed_case_and_complete_at_anchors() {
    let mut s = session();
    eval(
        &mut s,
        r#"_item() { compadd -M 'M:{a-z}={A-Z}' -M 'r:|[-]=*' -- FOO-Bar; }; zle -C item .complete-word _item; bindkey '^I' item"#,
    );
    let mut t = Scripted::default();
    t.keys(b"pick f-b\t");
    assert_eq!(play(&mut s, &mut t, false).0, "pick fOO-bar ");
    eval(
        &mut s,
        r#"_item() { compadd -M 'L:|[nN][oO]= M:_= M:{A-Z}={a-z}' -- listbeep; }"#,
    );
    let mut t = Scripted::default();
    t.keys(b"pick NOList_Bee\t");
    assert_eq!(play(&mut s, &mut t, false).0, "pick NOList_Beep ");
    eval(
        &mut s,
        r#"_item() { compadd -M 'B:[nN][oO]= M:_=' -- list; }"#,
    );
    let mut t = Scripted::default();
    t.keys(b"pick no_no_li\t");
    assert_eq!(play(&mut s, &mut t, false).0, "pick no_no_list ");
}

#[test]
fn interrupt_character_dispatches_trap_in_raw_mode() {
    let mut s = session();
    eval(&mut s, "trap 'answer=handled' INT");
    let mut t = Scripted::default();
    t.keys(b"x\x03");
    play(&mut s, &mut t, false);
    assert_eq!(s.shell.get("answer").unwrap().scalar(), b"handled");
}

#[test]
fn completion_function_receives_context_and_filters_its_own_matches() {
    let mut s = session();
    eval(
        &mut s,
        r#"PREFIX=outer
    _fruit() { print "$words[1]|$CURRENT|$PREFIX|$SUFFIX"; [[ -after pick && -prefix '=' ]] || return 1; compset -P '='; compadd -M 'm:{a-z}={A-Z}' -- Apple Berry; }
    zle -C fruit .complete-word _fruit
    bindkey '^I' fruit"#,
    );
    let mut t = Scripted::default();
    t.keys(b"pick =ap\t");
    assert_eq!(play(&mut s, &mut t, false).0, "pick =Apple ");
    assert_eq!(output(&s, 1), "pick|2|=ap|\n");
    assert_eq!(s.shell.get("PREFIX").unwrap().scalar(), b"outer");
}

/// _path_files asks for the parameter that a path names. zsh on Windows has no
/// drives in its paths; here one gives no word, but only to a completion.
#[test]
fn a_path_with_a_drive_names_nothing_in_a_completion() {
    let mut s = session();
    eval(
        &mut s,
        r#"look() {
            local drive=c:/some/where rooted=/some/where
            local -a found=( ${(P)^drive%/}/ ) other=( ${(P)^rooted%/}/ )
            print -r -- $#found $#other
        }
        zle -C look complete-word look
        bindkey '^I' look
        look"#,
    );
    let outside = output(&s, 1);
    assert!(outside.ends_with("1 1\n"), "{outside}");
    let mut t = Scripted::default();
    t.keys(b"cmd \t");
    play(&mut s, &mut t, false);
    let inside = output(&s, 1);
    let found = if cfg!(windows) { "0 1\n" } else { "1 1\n" };
    assert!(inside.ends_with(found), "{inside}");
}

#[test]
fn completion_preserves_redirection_array_and_raw_argument_contexts() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        observe() {
            print -r -- "$compstate[context]|$compstate[redirect]|$compstate[parameter]|$PREFIX|$words[2]"
        }
        zle -C observe-word complete-word observe
        bindkey '^I' observe-word
    "#,
    );
    for keys in [
        b"for f in xs; do < file\x02\x02\x02\x02\x02\t".as_slice(),
        b"x=() files=(abc def\t",
        b"cmd \\2 \t",
    ] {
        let mut t = Scripted::default();
        t.keys(keys);
        play(&mut s, &mut t, false);
    }
    assert_eq!(
        output(&s, 1),
        "redirect|<|||\narray_value||files|def|def\ncommand||||\\2\n"
    );
}

#[test]
fn file_listing_sorts_literal_names_before_display_quoting() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        names=(bfoo '|foo' '\foo' '!foo' Afoo '~foo' '#foo')
        offer() {
            local -a quoted=("$names[@]" hidden) omit=(hid\*)
            compquote quoted
            compadd -Qlf -F omit -a quoted
            rows=$compstate[list_lines]
        }
        zle -C show-files list-choices offer
        bindkey '^I' show-files
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b": \t\r\x04");
    s.edit(&mut t).unwrap();
    let screen = String::from_utf8(t.output).unwrap().replace('\r', "");
    assert_eq!(s.shell.get("rows").unwrap().scalar(), b"2");
    let rows = "\\!foo  Afoo   bfoo   \\~foo  \n\\#foo  \\\\foo  \\|foo  ";
    assert!(screen.contains(rows), "{screen:?}");
}
#[test]
fn plugin_entry_points_use_local_fixtures() {
    // Exercise the same registration, asynchronous response and widget checks
    // without running files from any plugin checkout.
    let tmp = tempdir().unwrap();
    for (name, setup) in [
        (
            "zsh-autosuggestions",
            r#"
            _zsh_autosuggest_strategy_history() { suggestion=${history[(r)$1*]} }
            _zsh_autosuggest_async_response() {
                local line
                read -u "$1" line
                POSTDISPLAY=${line#$BUFFER}
                zle -F "$1"
            }
            _zsh_autosuggest_bound_1_self-insert() {
                zle .self-insert
                _zsh_autosuggest_strategy_history "$BUFFER"
                POSTDISPLAY=${suggestion#$BUFFER}
            }
            _zsh_autosuggest_start() { zle -N self-insert _zsh_autosuggest_bound_1_self-insert }
        "#,
        ),
        (
            "zsh-syntax-highlighting",
            r#"
            _zsh_highlight_highlighter_main_paint() { region_highlight=('0 5 fg=green') }
            zle -N zle-line-pre-redraw _zsh_highlight_highlighter_main_paint
            preexec_functions+=(_zsh_highlight_preexec_hook)
        "#,
        ),
        ("zsh-completions", "fpath+=(zsh-completions/src)"),
    ] {
        let dir = tmp.path().join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join(format!("{name}.plugin.zsh")), setup).unwrap();
    }
    plugin_entry_points(tmp.path());
}

#[test]
#[ignore = "explicit integration with trusted sibling plugin checkouts"]
fn plugin_entry_points_from_the_sibling_checkouts() {
    let name = "plugin_entry_points_from_the_sibling_checkouts";
    let Some(forks) = xtask::or_skip(name, xtask::plugin_dir()) else {
        return;
    };
    let forks = forks.canonicalize().unwrap();
    plugin_entry_points(&forks);
    compinit_with_plugin(&forks.join("zsh-completions"));
}

fn plugin_session(home: &std::path::Path) -> Interactive {
    let mut s = session();
    let mut env = platform::Environment::inherited();
    for name in env.names().map(str::to_owned).collect::<Vec<_>>() {
        env.remove(&name);
    }
    for key in ["HOME", "ZDOTDIR", "XDG_CACHE_HOME", "LOCALAPPDATA"] {
        env.set(key, home.as_os_str());
    }
    env.set("ZETA_NO_CACHE", "1".as_ref());
    *s.shell = crate::runtime_from_environment("zsh", home.into(), &[], env);
    s.shell.options.insert("interactive");
    s.shell.options.insert("shinstdin");
    s.shell.options.insert("hashdirs");
    s
}

fn plugin_entry_points(forks: &std::path::Path) {
    for (plugin, checks) in [
        (
            "zsh-autosuggestions",
            r#"
            _zsh_autosuggest_start &&
            (( $+functions[_zsh_autosuggest_bound_1_self-insert] )) &&
            print -s 'echo hello' && print -s 'echo help' &&
            _zsh_autosuggest_strategy_history 'echo he' &&
            [[ $suggestion == 'echo help' ]]"#,
        ),
        (
            "zsh-syntax-highlighting",
            r#"
            (( $+functions[_zsh_highlight_highlighter_main_paint] && $+widgets[zle-line-pre-redraw] )) &&
            [[ $preexec_functions == *_zsh_highlight_preexec_hook* ]]"#,
        ),
        (
            "zsh-completions",
            "[[ ${fpath[-1]:t} == src && -d ${fpath[-1]} ]]",
        ),
    ] {
        let entry = forks.join(plugin).join(format!("{plugin}.plugin.zsh"));
        assert!(entry.is_file(), "missing plugin fixture for {plugin}");
        let home = tempdir().unwrap();
        let mut s = plugin_session(home.path());
        // Windows writes the folder with backslashes, the shell with slashes.
        assert_eq!(
            s.shell.environment.get("HOME").map(std::path::Path::new),
            Some(home.path())
        );
        assert!(s.shell.environment.get("HISTFILE").is_none());
        s.shell.cwd = forks.into();
        eval(
            &mut s,
            &format!("setopt zle; zmodload zsh/zle; source {plugin}/{plugin}.plugin.zsh"),
        );
        eval(&mut s, checks);
        if plugin == "zsh-autosuggestions" {
            let (read, mut write) = platform::pipe().unwrap();
            write.write_all(b"echo hello").unwrap();
            drop(write);
            s.fds.insert(12, Some(Arc::new(read)));
            eval(
                &mut s,
                r#"receive_offer() { BUFFER='echo he'; _zsh_autosuggest_async_response "$@"; shown=$POSTDISPLAY; }; zle -F 12 receive_offer"#,
            );
            play(&mut s, &mut Scripted::default(), false);
            assert_eq!(s.shell.get("shown").unwrap().scalar(), b"llo");
            assert!(s.shell.fd_handlers.is_empty());
            eval(
                &mut s,
                r#"unset ZSH_AUTOSUGGEST_USE_ASYNC; save_suggestion() { shown=$POSTDISPLAY }; zle -N save_suggestion; bindkey '^Xq' save_suggestion"#,
            );
            let mut t = Scripted::default();
            t.keys(b"echo he");
            t.events.push_back(Input::Timeout);
            t.keys(b"\x18q");
            let _ = play(&mut s, &mut t, false);
            assert_eq!(
                s.shell.get("shown").unwrap_or_default().scalar(),
                b"lp",
                "{}",
                output(&s, 2)
            );
        }
        if plugin == "zsh-syntax-highlighting" {
            let mut t = Scripted::default();
            eval(&mut s, "PS1='> '");
            t.keys(b"print");
            t.events.push_back(Input::Timeout);
            t.keys(b"\x03\x04");
            s.edit(&mut t).unwrap();
            assert!(
                t.output.windows(5).any(|s| s == b"\x1b[32m"),
                "term={:?}, stderr={}",
                String::from_utf8_lossy(&t.output),
                output(&s, 2)
            );
        }
        assert_eq!(output(&s, 2), "", "{plugin}");
    }
}
#[test]
fn nobeep_silences_an_editor_error() {
    let mut s = session();
    for (option, expected) in [("setopt beep", true), ("setopt nobeep", false)] {
        eval(&mut s, option);
        let mut term = Scripted::default();
        eval(
            &mut s,
            "failed_widget() { return 1 }; zle -N failed_widget; bindkey x failed_widget",
        );
        term.keys(b"x\r");
        play(&mut s, &mut term, false);
        assert_eq!(term.output.contains(&7), expected);
    }
}

#[test]
fn editor_draws_shared_prompt_values_even_when_the_short_names_are_unset() {
    let mut s = session();
    eval(
        &mut s,
        "unset RPROMPT; print ${+RPS1}; unset PS1 PS2; PROMPT=L; PROMPT2=C; RPROMPT=R; RPROMPT2=S; print ${+RPS1} ${+RPS2}",
    );
    assert_eq!(output(&s, 1), "0\n0 0\n");
    assert_eq!(s.shell.prompts(false, 80, &s.fds), ("L".into(), "R".into()));
    assert_eq!(s.shell.prompts(true, 80, &s.fds), ("C".into(), "S".into()));
}

#[test]
fn prompt_substitution_and_percent_escapes_can_be_controlled_independently() {
    let mut s = session();
    eval(
        &mut s,
        r#"label=hello; PS1='$label "$(print ok)" %%'; setopt promptsubst"#,
    );
    assert_eq!(s.shell.prompts(false, 80, &s.fds).0, "hello \"ok\" %");
    eval(&mut s, "unsetopt promptpercent promptsubst");
    assert_eq!(
        s.shell.prompts(false, 80, &s.fds).0,
        "$label \"$(print ok)\" %%"
    );
}

#[test]
fn installed_compinit_registers_widgets_and_dispatches_a_completion_function() {
    let plugin = tempdir().unwrap();
    let src = plugin.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(
        plugin.path().join("zsh-completions.plugin.zsh"),
        "fpath+=(./src)",
    )
    .unwrap();
    fs::write(
        src.join("_hello"),
        "_arguments '--traditional[use traditional mode]'",
    )
    .unwrap();
    compinit_with_plugin(plugin.path());
}

fn completion_session(home: &std::path::Path) -> Interactive {
    let dir = xtask::workspace_root().join("functions");
    let dir = dir
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .trim_start_matches("//?/")
        .replace('\'', "'\\''");
    let mut s = plugin_session(home);
    eval(
        &mut s,
        &format!("ZDOTDIR=.; fpath=('{dir}'); autoload -Uz compinit; compinit -D -C"),
    );
    s
}

// The zsh 5.9 PTY shows the typed command before the reporting widget
// prints, even when Tab and the remaining keys arrive in the same burst.
// Record the terminal and the widget's stdout in order, without a PTY.
fn completion_burst(s: &mut Interactive, keys: &str) -> String {
    eval(
        s,
        r#"
        bindkey -e
        PS1='>'
        setopt noalwayslastprompt listrowsfirst completeinword
        zstyle ':completion:*' group-name ''
        zstyle ':completion:*:descriptions' format 'DESCRIPTION:{%d}'
        zstyle ':completion:*:messages' format 'MESSAGE:{%d}'

        report() {
            print -r -- '<tab>'
            zle complete-word
            print -r -- "line: {$LBUFFER}{$RBUFFER}"
            zle clear-screen
            zle -R
        }
        zle -N report
        bindkey '^I' report
        "#,
    );
    let mut t = Scripted {
        direct: true,
        size: Some((80, 24)),
        transcript: Some(platform::file(&s.fds, 1).unwrap().try_clone().unwrap()),
        ..Default::default()
    };
    t.events.push_back(Input::Timeout); // first prompt, then the burst
    t.keys(keys.as_bytes());
    t.keys(b"\x03\x04"); // discard the line without executing it
    s.edit(&mut t).unwrap();
    let transcript = output(s, 1).replace("\r\n", "\n");
    let (before, records) = transcript.split_once("<tab>").unwrap();
    assert!(
        before.ends_with(keys.split_once('\t').unwrap().0),
        "{transcript:?}"
    );
    records.to_owned()
}

fn completion_lines(records: &str) -> Vec<&str> {
    records
        .lines()
        .filter_map(|l| l.strip_prefix("line: "))
        .collect()
}

// The functions that come with zeta complete common programs. None of these
// lines asks a program that may be missing.
#[test]
fn the_shipped_functions_complete_common_commands() {
    let mut failed = vec![];
    for (keys, line) in [
        ("colon -d:al\t", "colon -d:alpha "),
        ("gzip --decomp\t", "gzip --decompress "),
        // Every letter is there.
        ("letters -ab\t", "letters -ab "),
        ("setopt noautoremoves\t", "setopt noautoremoveslash "),
        ("which forea\t", "which foreach "),
        ("ssh -o StrictHostK\t", "ssh -o StrictHostKeyChecking="),
        ("rsync --delete-befo\t", "rsync --delete-before "),
        ("kill -s TER\t", "kill -s TERM "),
        ("print ${#HISTCH\t", "print ${#HISTCHARS}"),
        ("print \"a $HISTCH\t", "print \"a $HISTCHARS "),
        ("print \"$HISTCH\t", "print \"$HISTCHARS "),
        ("print ${${HISTCH\t", "print ${${HISTCHARS}}"),
        ("print $mydirec\t", "print $mydirectory/"),
        ("print ${mydirec\t", "print ${mydirectory}/"),
        ("print a$mydirec\t", "print a$mydirectory "),
        ("print \"${mydirec\t", "print \"${mydirectory} "),
    ] {
        let dir = tempdir().unwrap();
        let mut s = completion_session(dir.path());
        eval(
            &mut s,
            "_colon() { _arguments '-d\\:-[a]:b:(alpha)' '-d[c]' }; compdef _colon colon
             _letters() { _arguments -s '-a[x]' '-b[y]' }; compdef _letters letters
             mydirectory=$PWD",
        );
        let records = completion_burst(&mut s, keys);
        let lines = completion_lines(&records);
        failed.extend((!lines[0].starts_with(&format!("{{{line}"))).then(|| lines[0].to_owned()));
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn completion_burst_y01_files_and_menu() {
    let dir = tempdir().unwrap();
    let mut s = completion_session(dir.path());
    for i in 1..=2 {
        fs::create_dir(dir.path().join(format!("dir{i}"))).unwrap();
        fs::write(dir.path().join(format!("file{i}")), []).unwrap();
    }
    let records = completion_burst(&mut s, ": \t\t\t\t\t\t\t");
    assert_eq!(
        completion_lines(&records),
        [
            "{: }{}",
            "{: dir1/}{}",
            "{: dir2/}{}",
            "{: file1}{}",
            "{: file2}{}",
            "{: dir1/}{}",
            "{: dir2/}{}"
        ]
    );
    let list = "DESCRIPTION:{file}\ndir1/  dir2/  file1  file2";
    assert!(
        records.split("<tab>").next().unwrap().contains(list),
        "{records:?}"
    );
    assert_eq!(records.matches(list).count(), 1);
}

#[test]
fn completion_burst_y02_invalid_matcher() {
    let dir = tempdir().unwrap();
    let mut s = completion_session(dir.path());
    eval(
        &mut s,
        r#"_tst() {
        compadd -M 'z:' - IndianRed IndianRed2 IndianRed3 IndianRed4
        print -r -- "INSERT_POSITIONS:{$compstate[insert_positions]}"
    }
    compdef _tst tst"#,
    );
    let records = completion_burst(&mut s, "tst \t");
    assert_eq!(completion_lines(&records), ["{tst }{}"]);
    assert!(records.contains("INSERT_POSITIONS:{}\n"));
    assert_eq!(
        output(&s, 2).trim(),
        "_tst:compadd: unknown match specification character `z'"
    );
}

#[test]
fn completion_burst_y03_non_option_argument() {
    let dir = tempdir().unwrap();
    let mut s = completion_session(dir.path());
    eval(
        &mut s,
        "_tst() { _arguments ':desc1:(arg1)' }; compdef _tst tst",
    );
    let records = completion_burst(
        &mut s,
        "tst \t\x17a\t\x17ar\t\x17arg\t\x17arg1\t\x17r\t\x17x\t \ty \t",
    );
    assert_eq!(
        completion_lines(&records),
        [
            "{tst arg1 }{}",
            "{tst arg1 }{}",
            "{tst arg1 }{}",
            "{tst arg1 }{}",
            "{tst arg1 }{}",
            "{tst r}{}",
            "{tst x}{}",
            "{tst x }{}",
            "{tst x y }{}"
        ]
    );
    assert_eq!(records.matches("MESSAGE:{no more arguments}").count(), 2);
}

#[test]
fn completion_burst_y04_standalone_regex() {
    let dir = tempdir().unwrap();
    let mut s = completion_session(dir.path());
    eval(
        &mut s,
        r#"setopt extendedglob
        _regex_arguments _tst /$'[^\0]#\0'/ /one/ ':first:first:(one)'
        compdef _tst tst"#,
    );
    assert_eq!(
        completion_lines(&completion_burst(&mut s, "tst \t")),
        ["{tst one }{}"]
    );
}

#[test]
fn completion_burst_y05_escaped_colon() {
    let dir = tempdir().unwrap();
    let mut s = completion_session(dir.path());
    eval(
        &mut s,
        r#"_tst() { _describe desc '(a b:descb "c\:c:descc")' }; compdef _tst tst"#,
    );
    let records = completion_burst(&mut s, "tst \t");
    assert_eq!(completion_lines(&records), ["{tst }{}"]);
    assert!(
        records.contains("DESCRIPTION:{desc}\nb    -- descb\nc:c  -- descc\na"),
        "{records:?}"
    );
}

#[test]
fn completion_burst_y06_values() {
    let dir = tempdir().unwrap();
    let mut s = completion_session(dir.path());
    eval(&mut s, "_tst() { _values desc a b }; compdef _tst tst");
    let records = completion_burst(&mut s, "tst \t");
    assert_eq!(completion_lines(&records), ["{tst }{}"]);
    assert!(records.contains("DESCRIPTION:{desc}\na  b"), "{records:?}");
}

#[test]
fn completion_burst_y07_call_program() {
    // Stock 5.9 uses $() for the capture. Use shell functions for both
    // the command being completed and _comp_locale's locale probe.
    for (args, expected) in [
        ("a b c", "<a><b><c>"),
        ("'a b c'", "<a><b><c>"),
        ("'\"a b c\"'", "<a b c>"),
    ] {
        let dir = tempdir().unwrap();
        let mut s = completion_session(dir.path());
        eval(
            &mut s,
            &format!(
                r#"
            locale() {{ return 1 }}
            pp() {{ printf '<%s>' "$@"; print }}
            _tst() {{ local ret=${{ _call_program tag pp {args} }}; _message - "$ret" }}
            compdef _tst tst"#
            ),
        );
        let records = completion_burst(&mut s, "tst \t");
        assert_eq!(completion_lines(&records), ["{tst }{}"]);
        assert!(
            records.contains(&format!("MESSAGE:{{{expected}}}")),
            "{records:?}"
        );
    }
}

fn compinit_with_plugin(plugins: &std::path::Path) {
    let tmp = tempdir().unwrap();
    let mut s = completion_session(tmp.path());
    eval(
        &mut s,
        "_sample() { compadd amber azure }; compdef _sample sample",
    );
    let mut t = Scripted::default();
    t.keys(b"sample am\t");
    let line = play(&mut s, &mut t, false).0;
    let err = output(&s, 2);
    assert_eq!(line, "sample amber ", "{err}");
    assert_eq!(err, "");
    eval(
        &mut s,
        "_switches() { _arguments '--verbose[show details]' '--version[show version]' }; compdef _switches switches",
    );
    let mut t = Scripted::default();
    t.keys(b"switches --verb\t");
    assert_eq!(
        play(&mut s, &mut t, false).0,
        "switches --verbose ",
        "{}",
        output(&s, 2)
    );
    let mut t = Scripted::default();
    t.keys(b"command -p\t");
    assert_eq!(
        play(&mut s, &mut t, false).0,
        "command -p ",
        "{}",
        output(&s, 2)
    );
    assert_eq!(output(&s, 2), "");
    fs::write(tmp.path().join("fixture-note.txt"), b"").unwrap();
    eval(&mut s, "zeta_cmdprobe() { : }; zeta_varprobe=1");
    fs::write(tmp.path().join("two words.txt"), b"").unwrap();
    fs::create_dir_all(tmp.path().join("draft(v2)/chapter")).unwrap();
    eval(
        &mut s,
        r#"_pair() { _arguments '-p:first: :second' ':value:{compadd -Q - $opt_args[-p]}' }; compdef _pair pair"#,
    );

    for (keys, expected) in [
        (b"zeta_cmdp\t".as_slice(), "zeta_cmdprobe "),
        (b"print $zeta_varp\t", "print $zeta_varprobe "),
        (b"cat fixture-no\t", "cat fixture-note.txt "),
        (b"cat two\t", "cat two\\ words.txt "),
        (b"pair -p a:b \\1 \t", r"pair -p a:b \1 a\:b:\\1 "),
        (b"cd \"draft(v2)\t\t", "cd \"draft(v2)/chapter/"),
    ] {
        let mut t = Scripted::default();
        t.keys(keys);
        let got = play(&mut s, &mut t, false).0;
        assert_eq!(got, expected, "{}", output(&s, 2));
    }
    #[cfg(windows)]
    {
        fs::create_dir(tmp.path().join("subdir")).unwrap();
        fs::write(tmp.path().join("subdir/file.txt"), b"").unwrap();
        let mut t = Scripted::default();
        t.keys(b"cat subdir\\fil\t");
        assert_eq!(
            play(&mut s, &mut t, false).0,
            "cat subdir/file.txt ",
            "{}",
            output(&s, 2)
        );
    }
    assert_eq!(output(&s, 2), "");
    s.shell.cwd = plugins.into();
    eval(
        &mut s,
        "source ./zsh-completions.plugin.zsh; autoload -Uz _hello; compdef _hello hello",
    );
    let mut t = Scripted::default();
    t.keys(b"hello --trad\t");
    assert_eq!(play(&mut s, &mut t, false).0, "hello --traditional ");
    assert_eq!(output(&s, 2), "");
}
#[test]
fn user_widget_parameters_are_live_and_scoped() {
    let mut s = session();
    eval(
        &mut s,
        r#"BUFFER=outer
fix() {
 print -r -- "$BUFFER|$LBUFFER|$RBUFFER|$CURSOR|$MARK|$KEYS|$WIDGET|$LASTWIDGET|$NUMERIC|$PREBUFFER|$HISTNO"
 CURSOR=0
 LBUFFER='pre'
 zle forward-char
 RBUFFER='!'
 MARK=2
 print -r -- "$BUFFER|$CURSOR|$MARK"
}
zle -N edit fix
bindkey '^Xk' edit"#,
    );
    let mut t = Scripted::default();
    t.keys("a界b".as_bytes());
    t.keys(b"\x02\x18k");
    assert_eq!(play(&mut s, &mut t, false), ("prea!".into(), 4));
    assert_eq!(
        output(&s, 1),
        "a界b|a界|b|2|0|\x18k|edit|backward-char|||1\nprea!|4|2\n"
    );
    assert_eq!(s.shell.get("BUFFER").unwrap().scalar(), b"outer");
}
#[test]
fn bindkey_listing_can_be_sourced_again() {
    let mut s = session();
    eval(
        &mut s,
        r#"bindkey -N custom; bindkey -s -M custom '^X' '\x27^A\\\^\$'; bindkey -L -M custom"#,
    );
    let bindings = output(&s, 1);
    let original = s.shell.keymaps.get("custom").unwrap().clone();
    eval(&mut s, "bindkey -D custom; bindkey -N custom");
    eval(&mut s, &bindings);
    assert!(s.shell.keymaps.get("custom") == Some(&original));
}
#[test]
fn negative_numeric_argument_reverses_character_motion() {
    let mut s = session();
    eval(&mut s, "bindkey -e; bindkey '^X-' neg-argument");
    let mut t = Scripted::default();
    t.keys(b"abcd\x18-\x1b2\x06X");
    assert_eq!(play(&mut s, &mut t, false), ("abXcd".into(), 3));
}
#[test]
fn multibyte_key_rebind_and_remove() {
    for (key, neighbor, replacement) in [("é", "è", "one"), ("ホ", "ボ", "二x"), ("🦀", "🦁", "Ω")]
    {
        let mut s = session();
        eval(&mut s, "bindkey -e; bindkey -A main shared");
        eval(
            &mut s,
            &format!("alias unbind='bindkey -M shared -r {key}'"),
        );
        eval(
            &mut s,
            &format!("bindkey -s {neighbor} Z {key} {replacement}"),
        );
        eval(&mut s, "bindkey -N snapshot main");
        let original = Binding::String(replacement.as_bytes().to_vec());
        for (command, binding, inserted) in [
            (String::new(), Some(original.clone()), replacement),
            ("unbind".into(), None, key),
            (
                format!("bindkey -M shared {key} self-insert"),
                Some(Binding::name("self-insert")),
                key,
            ),
            ("unbind".into(), None, key),
            (
                format!("bindkey -s {key} again"),
                Some(Binding::String(b"again".to_vec())),
                "again",
            ),
        ] {
            if !command.is_empty() {
                eval(&mut s, &command);
            }
            // Explicit self-insert and fallback produce identical text.
            for map in ["main", "shared"] {
                assert!(
                    s.shell.keymaps.get(map).unwrap().get(key.as_bytes()) == binding.as_ref(),
                    "{map} {key} after {command}"
                );
            }
            assert!(
                s.shell.keymaps.get("snapshot").unwrap().get(key.as_bytes()) == Some(&original)
            );

            let mut t = Scripted::default();
            t.keys(format!("a{key}{neighbor}").as_bytes());
            t.events.push_back(Input::Timeout);
            t.keys(format!("{key}{key}!\x02\r").as_bytes());
            let expected = format!("a{inserted}Z{inserted}{inserted}!");
            let cursor = expected.chars().count() - 1;
            assert_eq!(
                play(&mut s, &mut t, false),
                (expected, cursor),
                "{key} after {command}"
            );
            assert!(t.events.is_empty());
            assert!(!t.output.contains(&7));
        }
    }
}

#[test]
fn multibyte_self_insert_completes_a_bound_byte_prefix() {
    let mut s = session();
    for (prefix, burst) in [
        (r"\xe3\x83", "ホボ!"),
        (r"\xf0\x9f", "🦀🌱?"),
        (r"\xf0\x9f\xa6", "🦁🦀."),
    ] {
        eval(&mut s, &format!("bindkey '{prefix}' self-insert"));
        let mut t = Scripted::default();
        t.keys(burst.as_bytes());
        t.keys(b"\r");
        assert_eq!(play(&mut s, &mut t, false), (burst.into(), 3), "{prefix}");
        eval(&mut s, &format!("bindkey -r '{prefix}'"));
    }
}
#[test]
fn right_prompt_stays_in_place_until_resize() {
    let mut t = Scripted::default();
    let mut display = Display::default();
    display.draw(&mut t, "> ", "right", &['a'], 1, "").unwrap();
    t.output.clear();
    display.draw(&mut t, "> ", "right", &['b'], 1, "").unwrap();
    assert!(!String::from_utf8_lossy(&t.output).contains("right"));
    t.size = Some((4, 2));
    display
        .draw(&mut t, "> ", "right", &['b', '界'], 2, "")
        .unwrap();
    assert_eq!(display.at, (1, 2));
    assert!(!String::from_utf8_lossy(&t.output).contains("right"));
}
#[test]
fn ambiguous_binding_times_out_and_replays_unmatched_input() {
    let mut s = session();
    eval(
        &mut s,
        r#"bindkey -s aa GOOD
bindkey -s a Z"#,
    );
    let mut t = Scripted::default();
    t.keys(b"a");
    t.events.push_back(Input::Timeout);
    t.keys(b"aaab");
    assert_eq!(play(&mut s, &mut t, false).0, "ZGOODZb");
    assert!(t.waits.contains(&Some(Duration::from_millis(20))));
}
#[test]
fn paste_is_literal_and_one_undo_record() {
    let mut s = session();
    eval(&mut s, "bindkey '^Xy' redo");
    let mut t = Scripted::default();
    t.keys("a\x1b[200~界\r\n\x03\x1b[D\x1b[201~\x1f\x18y".as_bytes());
    assert_eq!(play(&mut s, &mut t, false), ("a界\n\x03\x1b[D".into(), 7));
}
/// Bytes that arrive in pieces. A read that waits only so long times out in
/// the pauses, which pass in invented time.
struct Paced {
    pieces: VecDeque<(Duration, Vec<u8>)>,
    direct: bool,
}
impl Terminal for Paced {
    fn widget_writer(&mut self) -> Option<&mut (dyn Terminal + Send)> {
        if self.direct { Some(self) } else { None }
    }
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        Ok((40, 8))
    }
    fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn read(&mut self, wait: Option<Duration>) -> io::Result<Input> {
        while self
            .pieces
            .front()
            .is_some_and(|(_, bytes)| bytes.is_empty())
        {
            self.pieces.pop_front();
        }
        let Some((pause, bytes)) = self.pieces.front_mut() else {
            return Ok(Input::Eof);
        };
        if let Some(wait) = wait
            && wait < *pause
        {
            // A look without waiting takes its time too: another test's signal
            // makes the editor look again and again.
            *pause = pause.saturating_sub(wait.max(Duration::from_millis(1)));
            return Ok(Input::Timeout);
        }
        *pause = Duration::ZERO;
        Ok(Input::Byte(bytes.remove(0)))
    }
}

const PASTE_WIDGET: &str = r#"
magic() {
    local PASTED
    zle .bracketed-paste PASTED
    zle -U - "$PASTED"$'\e[201~'
    zle .bracketed-paste
    zle .split-undo
    zle -R
    zle .read-command && zle -U - "$KEYS"
}
zle -N bracketed-paste magic"#;

#[test]
fn a_paste_is_one_change_however_its_bytes_arrive() {
    let paste = "\x1b[200~a\u{754c}c\x1b[201~".as_bytes();
    let long = Duration::from_secs(1);
    // ESC is bound by itself in viins: until the third byte the mark could
    // be typed, and KEYTIMEOUT decides as in zsh.
    for (keymap, vi, first) in [("", false, 1), ("bindkey -v; bindkey '^_' undo", true, 3)] {
        for (widget, direct) in [("", false), (PASTE_WIDGET, false), (PASTE_WIDGET, true)] {
            let every: Vec<usize> = (first..=paste.len()).collect();
            let mut cuts: Vec<Vec<usize>> = every.iter().map(|&n| vec![n]).collect();
            cuts.push(every);
            cuts.push(vec![]);
            for cuts in cuts {
                for (tail, expected) in [("!", ("xya\u{754c}c!", 6)), ("\x1f", ("xy", 2))] {
                    let mut s = session();
                    eval(&mut s, &format!("{keymap}\n{widget}"));
                    let mut pieces = VecDeque::from([(Duration::ZERO, b"xy".to_vec())]);
                    let mut from = 0;
                    for &to in cuts.iter().chain([&paste.len()]) {
                        let pause = if from == 0 { Duration::ZERO } else { long };
                        pieces.push_back((pause, paste[from..to].to_vec()));
                        from = to;
                    }
                    let late = if cuts.contains(&paste.len()) {
                        long
                    } else {
                        Duration::ZERO
                    };
                    pieces.push_back((late, tail.into()));
                    let mut t = Paced { pieces, direct };
                    let (text, cursor) = play_on(&mut s, &mut t, vi);
                    assert_eq!(
                        (text.as_str(), cursor),
                        expected,
                        "cut at {cuts:?}, {keymap:?}, {widget}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_escape_waits_for_its_rest_only_where_it_is_no_binding() {
    let split = || Paced {
        pieces: VecDeque::from([
            (Duration::ZERO, b"ab\x1b".to_vec()),
            (Duration::from_secs(1), b"bX".to_vec()),
        ]),
        direct: false,
    };
    // backward-word in emacs; vi-cmd-mode, vi-backward-word and the
    // deletion before the cursor in vi.
    assert_eq!(
        play_on(&mut session(), &mut split(), false),
        ("Xab".into(), 1)
    );
    let mut s = session();
    eval(&mut s, "bindkey -v; bindkey -a X vi-insert");
    assert_eq!(play_on(&mut s, &mut split(), true), ("ab".into(), 0));
}

#[test]
fn a_signal_during_a_widgets_paste_does_not_end_the_read() {
    let mut s = session();
    let fds = s.fds.clone();
    s.shell.editor = Some(test_editor());
    let calls = std::sync::Mutex::new(vec![]);
    let paint = |_: &Redisplay| Ok(());
    let reader = |read: WidgetRead, pushed: Vec<u8>| {
        assert!(matches!(read, WidgetRead::Paste));
        let mut calls = calls.lock().unwrap();
        calls.push(pushed);
        if calls.len() < 3 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(WidgetGot::Paste("abc".into()))
    };
    let mut shell = Shell {
        script: s.shell.script,
        source: s.shell.source,
        line_index: None,
        first_line: 1,
        parse_options: s.shell.parse_options,
        encoding: s.shell.encoding,
        name: s.shell.name,
        state: crate::ShellState::Borrowed(&mut s.shell.state),
        widget_refresh: Some(Refresh::Direct(&paint, Some(&reader))),
    };
    let e = shell.editor.as_mut().unwrap();
    e.keys = b"\x1b[200~".to_vec();
    e.pushed_keys.push(b"z".to_vec());
    assert!(matches!(
        shell.widget_read(WidgetRead::Paste, &fds),
        Ok(WidgetGot::Paste(text)) if text == "abc"
    ));
    assert_eq!(*calls.lock().unwrap(), [b"z".to_vec(), vec![], vec![]]);
    // An interrupt ends the line. The paste is read again with its mark.
    calls.lock().unwrap().clear();
    shell.jump = Some(Jump::Return);
    assert!(shell.widget_read(WidgetRead::Paste, &fds).is_err());
    assert_eq!(
        shell.editor.as_ref().unwrap().pushed_keys,
        [b"\x1b[200~".to_vec()]
    );
}

#[test]
fn the_terminal_is_released_only_before_something_runs() {
    let modes = |setup: &str, keys: &[u8]| {
        let mut s = session();
        eval(&mut s, setup);
        let mut t = Scripted::default();
        t.keys(keys);
        s.edit(&mut t).unwrap();
        t.modes.join(" ")
    };
    // Nothing runs after a blank line, half a command or a wrong one.
    assert_eq!(
        modes("", b"\r  \r\x04"),
        "enter pause enter pause enter pause release"
    );
    assert_eq!(
        modes("", b"if :\rthen :; fi\r\x04"),
        "enter pause enter pause release enter pause release"
    );
    assert_eq!(modes("", b")\r\x04"), "enter pause enter pause release");
    for setup in [
        "precmd() { : }",
        "f() { : }; precmd_functions=(f)",
        "trap : USR1",
        "zmodload zsh/sched; sched +1:00 :",
    ] {
        assert_eq!(
            modes(setup, b"\r\x04"),
            "release enter pause release enter pause release",
            "{setup}"
        );
    }
}
#[test]
fn history_search_abort_and_draft_round_trip() {
    let mut s = session();
    eval(&mut s, "print -s print old; print -s print new");
    let mut t = Scripted::default();
    t.keys(b"draft\x12old\x07\x10\x0e");
    assert_eq!(play(&mut s, &mut t, false).0, "draft");
    let mut t = Scripted::default();
    t.keys(b"\x12old");
    assert_eq!(play(&mut s, &mut t, false), ("print old".into(), 6));
}
#[test]
fn wordchars_kill_ring_and_yank_pop() {
    let mut s = session();
    eval(&mut s, "WORDCHARS=''");
    let mut t = Scripted::default();
    t.keys(b"a-b\x17X\x17\x19\x1by");
    assert_eq!(play(&mut s, &mut t, false).0, "a-b");
}
#[test]
fn session_continues_recalls_and_restores_terminal_on_errors() {
    let mut s = session();
    eval(&mut s, "setopt histverify; PS2=more");
    let mut t = Scripted::default();
    t.keys(b"print 'one\rtwo'\r!!\r\r\x04");
    s.edit(&mut t).unwrap();
    assert!(!t.raw);
    assert!(t.entries >= 5);
    assert_eq!(output(&s, 1), "one\ntwo\none\ntwo\n");
    assert_eq!(output(&s, 2), "");
    assert!(String::from_utf8_lossy(&t.output).contains("more"));
    t.fail = true;
    assert!(s.edit(&mut t).is_err());
    assert!(!t.raw);
    assert!(s.shell.editor.is_none());
}
#[test]
fn startup_rereads_zdotdir_and_skips_rc_for_scripts() {
    let d = tempdir().unwrap();
    fs::create_dir(d.path().join("next")).unwrap();
    fs::write(d.path().join(".zshenv"), "ZDOTDIR=next; marker=env").unwrap();
    fs::write(
        d.path().join("next/.zshrc"),
        "marker+=rc; bindkey -v; HISTFILE=history",
    )
    .unwrap();
    let mut s = session();
    s.shell.cwd = d.path().to_owned();
    eval(&mut s, "ZDOTDIR=.");
    s.shell.startup(&mut s.fds).unwrap();
    assert_eq!(s.shell.get("marker").unwrap().scalar(), b"envrc");
    assert!(std::ptr::eq(
        s.shell.keymaps.get("main").unwrap(),
        s.shell.keymaps.get("viins").unwrap()
    ));
    s.shell.options.remove("interactive");
    eval(&mut s, "ZDOTDIR=.");
    s.shell.startup(&mut s.fds).unwrap();
    assert_eq!(s.shell.get("marker").unwrap().scalar(), b"env");
    eval(&mut s, "marker=skip; setopt norcs");
    s.shell.startup(&mut s.fds).unwrap();
    assert_eq!(s.shell.get("marker").unwrap().scalar(), b"skip");
}
#[test]
fn prompts_expand_nested_conditions_and_styles() {
    let p = Prompt {
        cwd: "/work/a",
        home: "/work",
        user: "user",
        host: "host.domain",
        status: 7,
        psvar: vec![b"x".to_vec()],
        level: 2,
        ..Default::default()
    };
    assert_eq!(
        p.expand("%B%n@%m%b %~ %# %(7?.%F{red}%?%f.%(?.ok.fail)) %%"),
        "\x1b[1muser@host\x1b[0m ~/a % \x1b[31m7\x1b[39m %"
    );
    assert_eq!(p.expand("%(?.ok.%(1~.+.-))"), "+");
    assert_eq!(
        p.expand("%(2L.%(1V.y.n).n) %F{#01ab03}x%f"),
        "y \x1b[38;2;1;171;3mx\x1b[39m"
    );
}
#[test]
fn widget_refresh_paints_before_the_widget_replaces_the_buffer() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        report() {
            BUFFER=intermediate
            zle clear-screen
            zle -R
            print -rn -- '<painted>'
            zle -R
            print -rn -- '<unchanged>'
            BUFFER=finished
        }
        zle -N report
        bindkey '^T' report
        "#,
    );
    let mut t = Scripted {
        direct: true,
        transcript: Some(platform::file(&s.fds, 1).unwrap().try_clone().unwrap()),
        ..Default::default()
    };
    t.keys(b"\x14\x03\x04");
    s.edit(&mut t).unwrap();
    let transcript = output(&s, 1);
    let (before, after) = transcript.split_once("<painted><unchanged>").unwrap();
    let (_, cleared) = before.split_once("\x1b[2J").unwrap();
    assert!(cleared.contains("intermediate"));
    assert!(after.contains("finished"));
    assert_eq!(transcript.matches("\x1b[2J").count(), 1);
}
#[test]
fn widget_refresh_paints_a_temporary_region_before_read() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        flash() {
            BUFFER=abc
            region_highlight=('0 3 bg=magenta,fg=white,bold,memo=temporary')
            zle -R
            read -k -t 1 'key?<reading>'
            region_highlight=()
        }
        zle -N flash
        bindkey '^T' flash
        "#,
    );
    let mut t = Scripted {
        transcript: Some(platform::file(&s.fds, 2).unwrap().try_clone().unwrap()),
        ..Default::default()
    };
    t.keys(b"\x14\x03\x04");
    s.edit(&mut t).unwrap();
    let transcript = output(&s, 2);
    let (before, after) = transcript.split_once("<reading>").unwrap();
    assert!(before.contains("\x1b[1m\x1b[37m\x1b[45ma"), "{before:?}");
    assert!(!after.contains("\x1b[45m"));
}
#[test]
fn colored_prompt_is_not_repainted_when_highlighted_input_grows() {
    let mut term = Scripted::default();
    let mut d = Display::default();
    d.set_regions(&[b"0 3 bg=magenta,fg=white,bold".to_vec()]);
    let prompt = "\x1b[32mgreen\x1b[39m ";
    d.draw(&mut term, prompt, "", &['x'], 1, "").unwrap();
    assert!(String::from_utf8_lossy(&term.output).contains("\x1b[1m\x1b[37m\x1b[45mx"));
    term.output.clear();
    d.draw(&mut term, prompt, "", &['x', 'y'], 2, "").unwrap();
    let out = String::from_utf8_lossy(&term.output);
    assert!(out.contains('y') && !out.contains("green") && !out.contains('x'));
    let right = "\x1b[34mright\x1b[39m";
    d.draw(&mut term, prompt, right, &['x', 'y'], 2, "")
        .unwrap();
    term.output.clear();
    d.draw(&mut term, prompt, right, &['x', 'z'], 2, "")
        .unwrap();
    let out = String::from_utf8_lossy(&term.output);
    assert!(out.contains('z') && !out.contains("right") && !out.contains("green"));
}

#[test]
fn refresh_only_writes_changed_cells_and_places_wide_cursor() {
    let mut t = Scripted::default();
    let mut d = Display::default();
    let buf: Vec<_> = "界ab\nx".chars().collect();
    d.draw(&mut t, "> ", "", &buf, 1, "").unwrap();
    assert_eq!(d.at, (0, 4));
    t.output.clear();
    d.draw(&mut t, "> ", "", &buf, 1, "").unwrap();
    assert!(t.output.is_empty());
    let mut buf = buf;
    buf.push('y');
    d.draw(&mut t, "> ", "", &buf, buf.len(), "").unwrap();
    assert!(!String::from_utf8_lossy(&t.output).contains("界"));
    assert_eq!(d.at, (1, 2));
    let mut right = Display::default();
    t.output.clear();
    right.draw(&mut t, "L", "R", &[], 0, "").unwrap();
    assert!(String::from_utf8_lossy(&t.output).contains('R'));
    assert_eq!(right.at, (0, 1));
}

// Run zsh's actual keystrokes and expected BUFFER/CURSOR/BEEP records.
// zpty_run evaluates setup in the session. Each zletest argument is a burst,
// with a key timeout between bursts, as in the upstream comptest driver.
fn upstream(suite: &str, titles: &[&str], vi: bool, setup: &str) {
    let name = std::thread::current();
    let name = name.name().unwrap_or(suite);
    let Some(tests) = xtask::or_skip(name, xtask::test_dir()) else {
        return;
    };
    let contents = fs::read_to_string(tests.join(suite)).unwrap();
    let lines: Vec<_> = contents.lines().collect();
    let all: Vec<_> = lines.iter().filter_map(|s| s.strip_prefix("0:")).collect();
    let titles = if titles.is_empty() {
        all.as_slice()
    } else {
        titles
    };
    let mut differences = vec![];
    for title in titles {
        let end = lines
            .iter()
            .position(|s| s.strip_prefix("0:") == Some(title))
            .unwrap();
        let start = lines[..end]
            .iter()
            .rposition(|s| s.is_empty())
            .map_or(0, |i| i + 1);
        let mut expected = Vec::new();
        for line in &lines[end + 1..] {
            // `*>` lines are patterns; zsh's `[ ]` only quotes a space.
            if let Some(v) = line.strip_prefix('>') {
                expected.push(v.to_owned());
            } else if let Some(v) = line.strip_prefix("*>") {
                expected.push(v.replace("[ ]", " "));
            } else if !line.starts_with('#') {
                break;
            }
        }
        let mut s = session();
        // ztst.zsh puts every Functions directory of the source tree on fpath.
        let functions = tests.join("..").join("Functions");
        let mut fpath: Vec<_> = fs::read_dir(functions)
            .unwrap()
            .filter_map(|d| d.ok().map(|d| d.path()))
            .filter(|d| d.is_dir())
            .map(|d| format!("'{}'", d.to_string_lossy().replace('\\', "/")))
            .collect();
        fpath.sort();
        eval(&mut s, &format!("fpath=( {} )", fpath.join(" ")));
        eval(&mut s, if vi { "bindkey -v" } else { "bindkey -e" });
        if !setup.is_empty() {
            eval(&mut s, setup);
        }
        let mut seen = Vec::new();
        let mut driver = session();
        eval(
            &mut driver,
            r#"actions=(); ZSH_TEST_LANG=C.UTF-8; ZTST_fd=2
zpty_run() { actions+=(run 1 "$1"); }
zletest() { actions+=(edit "$#" "$@"); }"#,
        );
        let source = lines[start..end]
            .iter()
            .filter(|s| !s.starts_with('#'))
            .copied()
            .collect::<Vec<_>>()
            .join("\n");
        eval(&mut driver, &source);
        let Data::Array(actions) = driver.shell.get("actions").unwrap() else {
            panic!()
        };
        let mut actions = actions.iter();
        while let Some(action) = actions.next() {
            let n = std::str::from_utf8(actions.next().unwrap())
                .unwrap()
                .parse::<usize>()
                .unwrap();
            if action == b"run" {
                eval(
                    &mut s,
                    std::str::from_utf8(actions.next().unwrap()).unwrap(),
                );
            } else {
                let mut t = Scripted::default();
                for key in actions.by_ref().take(n) {
                    t.keys(key);
                    t.events.push_back(Input::Timeout);
                }
                t.keys(b"\r");
                let (text, cursor) = play(&mut s, &mut t, vi);
                let beeps = t.output.iter().filter(|b| **b == 7).count();
                if beeps != 0 {
                    seen.push(format!("BEEP: {beeps}"));
                }
                seen.extend(format!("BUFFER: {text}").split('\n').map(str::to_owned));
                seen.push(format!("CURSOR: {cursor}"));
            }
        }
        if seen != expected {
            differences.push(format!("{title}: got {seen:?}, expected {expected:?}"));
        }
    }
    assert!(
        differences.is_empty(),
        "{suite}\n{}",
        differences.join("\n")
    );
}
#[test]
fn upstream_x01_undo() {
    upstream(
        "X01zleemacs.ztst",
        &[
            "undo a paste on an empty line",
            "redo the first paste only once",
            "undo a paste on an unedited history line",
            "undo to a saved change number succeeds after undoing all edits",
            "ordinary undo still fails when there is no previous edit",
            "Undo history line changes",
            "bracketed-paste-magic preserves the command line with ALLEXPORT",
        ],
        false,
        "",
    );
}
#[test]
fn upstream_x02_vi() {
    upstream(
        "X02zlevi.ztst",
        &[],
        true,
        "bindkey -a '^P' yank-pop; bindkey -a '^K' redo; bindkey '^Y' redo; bindkey '^_' undo",
    );
}
#[test]
fn upstream_x03_sequences() {
    upstream(
        "X03zlebindkey.ztst",
        &[
            "bindkey -s",
            "bindkey -s multibyte characters",
            "bindkey with multiple definitions associated with prefix",
            "binding to CSI introduction is not used if a full sequence arrives",
            "binding to longer prefix of a CSI sequence is used",
            "use prefix binding where we don't have a CSI sequence",
            "history expansion of failed command substitution using magic-space binding",
        ],
        false,
        "",
    );
}
#[test]
fn upstream_x08_search() {
    upstream(
        "X08isearch.ztst",
        &[],
        false,
        r#"setopt extendedglob
d4() { zle history-incremental-search-backward d4; }
zle -N d4
bindkey '\ed' d4
bindkey -a / history-incremental-search-backward
bindkey '^Xr' history-incremental-pattern-search-backward
bindkey '^Xs' history-incremental-pattern-search-forward
bindkey -M isearch '^^' accept-search
bindkey -M isearch '^\\' vi-repeat-search
bindkey -M isearch '^?' vi-rev-repeat-search
print -s r__R
print -s $'cont\C-rol'
for s in twin intw E5F6 twin c3d4 a1b2 a1 b2; do print -s $s; done"#,
    );
}

#[test]
fn anchored_completion_keeps_common_suffix_and_reports_character_positions() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        _packages() {
            before=$compstate[unambiguous]
            compadd -M 'r:|[.-]=**' -- libé-2.pkg libé-extra-2.pkg
            common=$before:$compstate[unambiguous]
            positions=$compstate[insert_positions]
        }
        zle -C packages complete-word _packages
        bindkey '^I' packages
    "#,
    );
    let mut t = Scripted::default();
    t.keys(": libé-2\t".as_bytes());
    assert_eq!(play(&mut s, &mut t, false), (": libé-2.pkg".into(), 6));
    assert_eq!(s.shell.get("positions").unwrap().scalar(), b"6:12");
    let common = s.shell.get("common").unwrap().scalar();
    assert_eq!(common, ":libé-2.pkg".as_bytes());
    eval(
        &mut s,
        "setopt completeinword; _packages() { compadd -M 'r:|[.-]=**' -- notes-paper.pdf }",
    );
    let mut t = Scripted::default();
    t.keys(b": ndf\x02\x02\t");
    assert_eq!(play(&mut s, &mut t, false).0, ": notes-paper.pdf ");
}

#[test]
fn a_second_tab_lists_the_original_case_variants_at_the_split_cursor() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        _codes() {
            compadd -M 'm:{a-zA-Z}={A-Za-z}' -- XYZ Xyz xyz
            print -r -- $compstate[insert_positions]
        }
        zle -C codes complete-word _codes
        bindkey '^I' codes
    "#,
    );
    let mut t = Scripted::default();
    t.keys(b": xY\t\t");
    assert_eq!(play(&mut s, &mut t, false), (": xYZ".into(), 3));
    assert_eq!(output(&s, 1), "3:5\n3:5\n");
}

#[test]
fn transferable_widget_writer_evaluates_on_the_editor_thread() {
    let mut session = session();
    let owner = std::thread::current().id();
    let mut term = Scripted {
        direct: true,
        ..Default::default()
    };
    session
        .shell
        .with_refresh(
            |shell| {
                assert!(matches!(shell.widget_refresh, Some(Refresh::Direct(..))));
                assert_eq!(std::thread::current().id(), owner);
                Ok(0)
            },
            &mut term,
            |_, _| Ok(()),
        )
        .unwrap();
}

#[cfg(windows)]
#[test]
fn queued_input_refills_standby_while_an_fd_handler_is_pending() {
    let mut session = session();
    session.fds.clear();
    let (reader, _writer) = platform::pipe().unwrap();
    session.fds.insert(17, Some(Arc::new(reader)));
    session
        .shell
        .fd_handlers
        .insert(17, (b"callback".to_vec(), false));
    session.shell.owns_process = true;
    session.shell.worker = Some("unused".into());
    // Fail encoding before the launch syscall.
    session.shell.automatic_fpath =
        std::collections::HashSet::from([std::path::PathBuf::from("invalid\"component")]).into();
    let mut term = Scripted::default();
    term.keys(b"x\r");
    assert_eq!(play(&mut session, &mut term, false).0, "x");
    assert!(!session.shell.standby.is_empty());
}

#[cfg(windows)]
#[test]
fn cold_request_completes_while_standby_launch_is_blocked() {
    use std::sync::{Mutex, mpsc};
    let mut session = session();
    session.fds.clear();
    let sh = &mut session.shell;
    sh.editor = Some(crate::Shared::new(Editor::new(
        "",
        "",
        1,
        Memory::default(),
        false,
        false,
    )));
    sh.owns_process = true;
    sh.worker = Some("unused".into());
    let editor = std::thread::current().id();
    let (started, entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let (finished, order) = mpsc::channel();
    sh.environment.worker_probe = Some(Arc::new(move |args, _, fds, _, _| {
        assert_ne!(std::thread::current().id(), editor);
        if args[1] == "11" {
            started.send(()).unwrap();
            let _ = released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5));
            let _ = finished.send("standby");
        } else {
            finished.send("cold").unwrap();
            platform::file(fds, 1)
                .unwrap()
                .write_all(b"fallback")
                .unwrap();
        }
        Err(io::Error::other("simulated launch failure"))
    }));
    sh.prepare_substitution(&session.fds);
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut pipe = sh.substitution_reader(b":", &session.fds).unwrap();
    let mut output = Vec::new();
    pipe.read_to_end(&mut output).unwrap();
    assert_eq!(output, b"fallback");
    assert_eq!(order.recv().unwrap(), "cold");
    release.send(()).unwrap();
}

#[test]
fn widgets_observe_terminal_and_pushed_input_separately() {
    let mut s = session();
    eval(
        &mut s,
        r#"sample() { counts+=("$PENDING,$KEYS_QUEUED_COUNT"); zle .self-insert; }; zle -N sample; bindkey x sample; bindkey -s q xx"#,
    );
    let mut t = Scripted::default();
    t.keys(b"qx\r");
    assert_eq!(play(&mut s, &mut t, false).0, "xxx");
    assert_eq!(
        s.shell.get("counts").unwrap().fields(),
        [b"2,1".to_vec(), b"2,0".to_vec(), b"1,0".to_vec()]
    );
}

#[cfg(windows)]
#[test]
fn first_paint_precedes_standby_preparation() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut s = session();
    s.fds.clear();
    s.shell.worker = Some("simulated".into());
    s.shell.owns_process = true;
    let painted = Arc::new(AtomicBool::new(false));
    let seen = painted.clone();
    let (tx, observed) = std::sync::mpsc::channel();
    s.shell.environment.worker_probe = Some(Arc::new(move |_, _, _, _, _| {
        tx.send(seen.load(Ordering::Acquire)).unwrap();
        Err(io::Error::other("simulated"))
    }));
    let mut t = Scripted {
        on_paint: Some(Box::new(move || painted.store(true, Ordering::Release))),
        ..Default::default()
    };
    // Nothing is typed ahead at the first prompt, so it is painted (the
    // editor skips the paint while keys are pending). With all keys queued up front
    // the preparation thread raced the paint of the accepted line.
    t.events.push_back(Input::Timeout);
    t.keys(b":\r:\r\x04");
    s.edit(&mut t).unwrap();
    assert!(t.entries >= 3);
    assert!(observed.recv_timeout(Duration::from_secs(5)).unwrap());
}

#[test]
fn user_bindings_can_continue_past_an_interrupted_csi() {
    let mut s = session();
    eval(
        &mut s,
        r#"bindkey -e; bindkey -s '^[[^X^Y' first; bindkey -s '^[[^Xab' second"#,
    );
    let mut t = Scripted::default();
    t.keys(b"\x1b[\x18\x19\x1b[\x18ab\r");
    assert_eq!(play(&mut s, &mut t, false).0, "firstsecond");
}

#[test]
fn csi_followed_immediately_by_the_finish_widget() {
    let mut s = session();
    eval(
        &mut s,
        r#"bindkey -e; bindkey -s '\e[' altbracket; bindkey '^Zz' accept-line; ZBEEP='<BEEP>'; unsetopt beep"#,
    );
    for (keys, expected, rings) in [
        (b"$\x01\x1b[17~\x1az".as_slice(), "$", 1),
        (b"$\x01\x1b[177\x1az".as_slice(), "altbracket177$", 0),
    ] {
        let mut t = Scripted::default();
        t.keys(keys);
        assert_eq!(play(&mut s, &mut t, false).0, expected);
        assert_eq!(
            t.output.windows(6).filter(|s| *s == b"<BEEP>").count(),
            rings
        );
    }
}

#[test]
fn deltochar_widgets_delete_and_zap_forward_backward_and_with_counts() {
    let mut s = session();
    eval(
        &mut s,
        r#"bindkey -e
        bindkey '^Xd' delete-to-char
        bindkey '^Xz' zap-to-char
        bindkey '^X-' neg-argument
        setopt beep
        print -r -- "${+widgets[delete-to-char]} ${+widgets[zap-to-char]}"
        zle -la delete-to-char || print absent"#,
    );
    assert_eq!(output(&s, 1), "0 0\nabsent\n");
    let mut t = Scripted::default();
    t.keys(b"ab\x01\x18d\r");
    assert_eq!(play(&mut s, &mut t, false), ("ab".into(), 0));
    assert_eq!(t.output.iter().filter(|&&b| b == 7).count(), 1);

    eval(
        &mut s,
        r#"zmodload zsh/deltochar
        zmodload -e zsh/deltochar && zmodload -e zsh/zle && zle -la delete-to-char zap-to-char && print loaded
        print -r -- "${widgets[delete-to-char]}|${widgets[zap-to-char]}""#,
    );
    assert!(output(&s, 1).ends_with("loaded\nbuiltin|builtin\n"));

    for (keys, expected, cursor, beeps) in [
        (&b"abcdef\x01\x18dc\r"[..], "def", 0, 0),
        (b"abcdef\x01\x18zc\r", "cdef", 0, 0),
        (b"abacada\x01\x1b2\x18da\r", "cada", 0, 0),
        (b"abacada\x01\x1b2\x18za\r", "acada", 0, 0),
        (b"abcbde\x18-\x18db\r", "abc", 3, 0),
        (b"abcbde\x18-\x18zb\r", "abcb", 4, 0),
        (b"abcbde\x18-\x1b2\x18db\r", "a", 1, 0),
        (b"abcbde\x18-\x1b2\x18zb\r", "ab", 2, 0),
        (b"abcdef\x01\x18dz\r", "abcdef", 0, 1),
        (b"abcdef\x01\x18dc\x19\r", "abcdef", 3, 0),
        (b"abcdef\x01\x18zc\x1f\r", "abcdef", 0, 0),
        ("a界b\x01\x18z界\r".as_bytes(), "界b", 0, 0),
        ("a界b\x01\x18d界\r".as_bytes(), "b", 0, 0),
    ] {
        let mut t = Scripted::default();
        t.keys(keys);
        let got = play(&mut s, &mut t, false);
        assert_eq!(got, (expected.to_owned(), cursor), "{keys:?}");
        let rings = t.output.iter().filter(|&&b| b == 7).count();
        assert_eq!(rings, beeps, "{keys:?}");
    }

    eval(
        &mut s,
        r#"zmodload -u zsh/deltochar
        print -r -- "${+widgets[delete-to-char]} ${+widgets[zap-to-char]}"
        zle -la zap-to-char || print unloaded"#,
    );
    assert!(output(&s, 1).ends_with("0 0\nunloaded\n"));
}

#[test]
fn nearcolor_and_hlgroup_apply_to_region_highlight_redraw() {
    let mut s = session();
    eval(
        &mut s,
        r#"unset COLORTERM
        TERM=xterm-256color
        PS1='> '
        zmodload zsh/hlgroup
        zmodload zsh/nearcolor
        .zle.hlgroups[brand]='fg=#ff0000,bold'
        paint_brand() { region_highlight=('0 3 hl=brand'); }
        zle -N zle-line-pre-redraw paint_brand"#,
    );
    let mut t = Scripted::default();
    t.keys(b"abc\x03\x04");
    s.edit(&mut t).unwrap();
    let screen = String::from_utf8_lossy(&t.output);
    let err = output(&s, 2);
    let found = screen.contains("\x1b[1m\x1b[38;5;196ma");
    assert!(found, "screen={screen:?}, stderr={err}");
}

#[test]
fn compctl_routes_tab_and_compcall() {
    for (setup, input, output) in [
        (
            "colors=(violet yellow); compctl -k colors paint",
            "paint vi",
            "paint violet ",
        ),
        (
            "compctl -k '(red blue)' -x 'p[2] c[-1,--mode]' -s 'fast slow' -- paint",
            "paint --mode fa",
            "paint --mode fast ",
        ),
        ("compctl -D -k '(white green)'", "paint wh", "paint white "),
        (
            "compctl -T -x 's[--]' -k '(color size)' --",
            "paint --co",
            "paint --color ",
        ),
        ("compctl -C -k '(paint draw)'", "pai", "paint "),
        (
            "compctl -k '(red blue)' paint; _old() { compcall }; zle -C old complete-word _old; bindkey '^I' old",
            "paint bl",
            "paint blue ",
        ),
    ] {
        let mut s = session();
        eval(&mut s, setup);
        let mut t = Scripted::default();
        t.keys(format!("{input}\t").as_bytes());
        assert_eq!(play(&mut s, &mut t, false).0, output, "{setup}");
    }
}

#[test]
fn compctl_file_glob_command_and_live_expansion() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    for file in ["note.txt", "note.log"] {
        fs::write(dir.path().join(file), b"").unwrap();
    }
    eval(
        &mut s,
        "compctl -g '*.txt' readme; compctl -f open; compctl -c invoke; compctl -s '$choice' pick; choice=yellow; example_command() { : }",
    );
    for (input, want) in [
        ("readme no", "readme note.txt "),
        ("open note.l", "open note.log "),
        ("invoke example_c", "invoke example_command "),
        ("pick ye", "pick yellow "),
    ] {
        let mut t = Scripted::default();
        t.keys(format!("{input}\t").as_bytes());
        assert_eq!(play(&mut s, &mut t, false).0, want);
    }
}

#[test]
fn y01_explicit_hash_after_separators_with_executables_only() {
    let mut s = session();
    eval(
        &mut s,
        "path=(); setopt HASH_EXECUTABLES_ONLY; hash ztst.zsh=missing.zsh",
    );
    for sep in [";", "&&", "||", "|", "\n"] {
        for space in ["", " "] {
            let before = format!("print arg{sep}{space}");
            let mut t = Scripted::default();
            s.shell
                .buffer_stack
                .push((format!("{before}zt").into_bytes(), 0));
            t.keys(b"\t");
            assert_eq!(play(&mut s, &mut t, false).0, format!("{before}ztst.zsh "));
        }
    }
}

#[test]
fn y01_quoted_commands_and_separators() {
    let mut s = session();
    eval(
        &mut s,
        "path=(); setopt HASH_EXECUTABLES_ONLY; hash 'zt tool=missing'",
    );
    for quote in ['\'', '"'] {
        let mut t = Scripted::default();
        t.keys(format!("true;{quote}zt{quote}\t").as_bytes());
        assert_eq!(
            play(&mut s, &mut t, false).0,
            format!("true;{quote}zt tool{quote} ")
        );
    }
    for before in [
        "print '; && || |\n' ",
        "print \"; && || |\n\" ",
        "print x\\; ",
    ] {
        let mut t = Scripted::default();
        s.shell
            .buffer_stack
            .push((format!("{before}zt").into_bytes(), 0));
        t.keys(b"\t");
        assert_eq!(play(&mut s, &mut t, false).0, format!("{before}zt"));
    }
}

#[test]
fn y01_path_executables_only() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    fs::write(dir.path().join("zt.txt"), b"").unwrap();
    fs::write(dir.path().join("ztTool.ExE"), b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            dir.path().join("ztTool.ExE"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    eval(
        &mut s,
        "path=($PWD); PATHEXT=.EXE; setopt HASH_EXECUTABLES_ONLY; rehash",
    );
    let mut t = Scripted::default();
    t.keys(b"true|zt\t");
    #[cfg(unix)]
    assert_eq!(play(&mut s, &mut t, false).0, "true|ztTool.ExE ");
    #[cfg(windows)]
    {
        assert_eq!(play(&mut s, &mut t, false).0, "true|ztTool ");
        let mut t = Scripted::default();
        t.keys(b"true|zttool.e\t");
        assert_eq!(play(&mut s, &mut t, false).0, "true|ztTool.ExE ");
    }
}
#[test]
fn command_completion_ignores_unloaded_module_builtins() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    fs::write(dir.path().join("ztst.zsh"), b"").unwrap();
    eval(
        &mut s,
        r#"
        path=($PWD)
        rehash
        zmodload zsh/parameter
        print -r -- ${builtins[ztcp]-absent} ${builtins[ztie]-absent} ${builtins[zstyle]}
        "#,
    );
    assert_eq!(output(&s, 1), "absent absent undefined\n");
    let mut t = Scripted::default();
    t.keys(b"zt\t");
    assert_eq!(play(&mut s, &mut t, false).0, "ztst.zsh ");
    eval(
        &mut s,
        "zmodload zsh/net/tcp; print -r -- ${builtins[ztcp]}",
    );
    assert!(output(&s, 1).ends_with("defined\n"), "{}", output(&s, 1));
}

#[test]
fn vi_repeat_repeats_a_widget_marked_as_a_change() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        bindkey -v
        inc() { zle -f vichange; BUFFER=${BUFFER}1; }
        zle -N inc
        bindkey -a '^N' inc
        "#,
    );
    let mut t = Scripted::default();
    t.keys(b"0\x1b\x0e.\r");
    assert_eq!(play(&mut s, &mut t, true).0, "011");
}
#[test]
fn status_message_is_cleared_before_a_widget_prints_the_buffer() {
    let mut s = session();
    eval(
        &mut s,
        r#"
        ZBEEP='<BEEP>'
        PS1='<PROMPT>'
        bad() {
          zle -M "[$WIDGET] unsupported terminal"
          return 1
        }
        zle-finish() {
          local buffer="$BUFFER" cursor="$CURSOR"
          BUFFER=""
          zle -I
          zle clear-screen
          zle redisplay
          print -lr "<WIDGET><finish>" "BUFFER: $buffer" "CURSOR: $cursor"
          zle accept-line
        }
        zle -N bad
        zle -N zle-finish
        bindkey -v '^F' bad
        bindkey -v '^Zz' zle-finish
        "#,
    );
    let mut t = Scripted {
        size: Some((80, 24)),
        direct: true,
        transcript: Some(platform::file(&s.fds, 1).unwrap().try_clone().unwrap()),
        ..Default::default()
    };
    t.keys(b"0\x06\x1az");
    s.edit(&mut t).unwrap();
    let transcript = output(&s, 1);
    let beep = transcript.find("<BEEP>").expect("beep");
    let status = transcript.find("unsupported").expect("status");
    let erase = status
        + transcript[status..]
            .find("\x1b[K")
            .expect("status erased before the report");
    let marker = "<WIDGET><finish>";
    let finish = transcript.find(marker).expect("finish");
    assert!(beep < status && status < erase && erase < finish);
    let after = &transcript[finish + marker.len()..];
    let prompt = after.find("<PROMPT>").expect("prompt after the report");
    let region = after[..prompt].replace("\r\n", "\n");
    let fields: Vec<_> = region.split('\n').collect();
    let kept = &fields[1..fields.len() - 1];
    assert_eq!(kept, ["BUFFER: 0", "CURSOR: 1"]);
    assert!(!region.contains("unsupported"));
}

/// As in zsh 5.9.3, whose terminal gets `\e[1m/\e[0m` and `\e[4mab\e[24m`
/// before what a widget prints. Suite Y01 reads such output on Windows.
#[test]
fn what_a_widget_prints_is_not_styled_like_the_end_of_the_line() {
    for direct in [true, false] {
        let mut s = session();
        eval(
            &mut s,
            r#"
            PS1='<P>'
            words() { compadd -S / dir1; }
            zle -C words complete-word words
            show() { print -n "<A>"; }
            zle -N show
            line() { region_highlight=("0 $#BUFFER underline"); zle -R; print -n "<B>"; }
            zle -N line
            bindkey '^I' words; bindkey '^Xa' show; bindkey '^Xb' line
            "#,
        );
        let mut t = Scripted {
            size: Some((80, 24)),
            direct,
            transcript: Some(platform::file(&s.fds, 1).unwrap().try_clone().unwrap()),
            ..Default::default()
        };
        t.keys(b": \t\x18a\x15ab\x18b\r");
        s.edit(&mut t).unwrap();
        let transcript = output(&s, 1);
        for (marker, style) in [("<A>", "\x1b[1m"), ("<B>", "\x1b[4m")] {
            let (before, _) = transcript.split_once(marker).expect(marker);
            let on = before.rfind(style).expect(style);
            let off = before.rfind("\x1b[0m").unwrap();
            assert!(on < off, "{marker} {transcript:?}");
        }
    }
}

#[test]
fn vi_clipboard_paste_after() {
    check_clipboard_output("echo \x1b\"*p", "YWZ0ZXI=", "after");
}

#[test]
fn vi_clipboard_paste_before() {
    check_clipboard_output("echo X\x1b\"*P", "YmVmb3Jl", "beforeX");
}

#[test]
fn vi_clipboard_paste_over() {
    check_clipboard_output("echo X\x1bv\"*p", "cmVwbGFjZQ==", "replace");
}

fn check_clipboard_output(keys: &str, payload: &str, expected: &str) {
    let mut s = session();
    eval(
        &mut s,
        "unsetopt promptcr promptsp; export PS1= PS2= TERM=; .term.extensions=( -bracketed-paste -integration )",
    );
    let mut t = Scripted {
        queries: true,
        transcript: Some(platform::file(&s.fds, 1).unwrap().try_clone().unwrap()),
        ..Default::default()
    };
    t.keys(b"\x1b[?0;cbindkey -v\n");
    t.keys(format!("{keys}\x1b]52;p;{payload}\x07a\n").as_bytes());
    t.keys(b"typeset -p -m .term.\\*\nexit\n");
    s.edit(&mut t).unwrap();

    // On a shared terminal, editor control sequences must stay off output lines.
    let transcript = output(&s, 1);
    let (_, editing) = transcript.split_once('\r').unwrap();
    let mut lines = editing.replace('\r', "");
    if cfg!(windows) {
        // The blank cell belongs to the prompt there. It follows a clipboard
        // query and a reset, which the console takes and does not print.
        lines = lines
            .replace("\x1b]52;p;?\x1b\\", "")
            .replace("\x1b[0m ", " ");
    }
    let output: Vec<_> = lines
        .lines()
        .filter(|line| !line.starts_with(' '))
        .collect();
    assert_eq!(
        output,
        [
            expected,
            "typeset -a .term.extensions=( -bracketed-paste -integration )"
        ],
        "{transcript:?}"
    );
}

#[test]
fn vi_clipboard_paste() {
    for (keys, selection, expected) in [
        ("\"*p", "p", "echo abc"),
        ("\"*P", "p", "echoabc "),
        ("v\"*p", "p", "echoabc"),
        ("\"+p", "c", "echo abc"),
    ] {
        for fragmented in [false, true] {
            let mut s = session();
            eval(
                &mut s,
                r#"capture() { print -r -- "[$BUFFER]"; BUFFER=''; zle accept-line; }
                zle -N capture
                bindkey -M vicmd '^F' capture"#,
            );
            let mut t = Scripted {
                queries: true,
                ..Default::default()
            };
            t.keys(b"\x1b[?0;cbindkey -v\necho \x1b");
            t.keys(keys.as_bytes());
            let reply = format!("\x1b]52;{selection};YWJj\x07");
            for chunk in reply
                .as_bytes()
                .chunks(if fragmented { 2 } else { reply.len() })
            {
                if fragmented {
                    t.events.push_back(Input::Resize);
                }
                t.keys(chunk);
            }
            t.keys(b"\x06exit\n");
            s.edit(&mut t).unwrap();
            assert_eq!(output(&s, 1), format!("[{expected}]\n"), "{keys}");
            assert_eq!(
                String::from_utf8_lossy(&t.output)
                    .matches(&format!("\x1b]52;{selection};?"))
                    .count(),
                1
            );
        }
    }
}

#[test]
fn vi_clipboard_typeahead_and_timeout() {
    for (reply, expected) in [
        (&b"\x1b]52;p;w6k=\x1b\\"[..], "aé!"),
        (&b"\x1b]52;p;bad!\x07"[..], "a!"),
        (&b""[..], "a!"),
    ] {
        let mut s = session();
        eval(&mut s, "bindkey -v; .term.querywait=5");
        let mut t = Scripted {
            queries: true,
            ..Default::default()
        };
        t.keys(b"a\x1b\"*pa!");
        t.keys(reply);
        if reply.is_empty() {
            t.events.push_back(Input::Timeout);
        }
        t.keys(b"\r");
        assert_eq!(play(&mut s, &mut t, true).0, expected);
        let waits = &t.waits[5..t.waits.len() - 1];
        assert!(
            waits
                .iter()
                .all(|d| d.is_some_and(|v| v <= Duration::from_millis(50)))
        );
        assert!(waits.windows(2).all(|pair| pair[1] <= pair[0]));
    }
}

#[test]
fn terminal_query_at_start_preserves_interleaved_typing() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    eval(&mut s, ".term.extensions=( -bracketed-paste -integration )");
    let mut t = Scripted {
        queries: true,
        ..Default::default()
    };
    t.keys(b"echo ab\x1b]11;rgb:ff00/ffff/aaaa\x1b\\c\x1b]10;rgb:A/B/C\x07d\n\x1b[?0u\x1bP1+r524742=38\x1b\\\x1bP>|Example(2.3)\x1b\\\x1b[?62;4c");
    t.keys(b"typeset -p -m .term.\\*\nexit\n");
    s.edit(&mut t).unwrap();
    assert_eq!(
        output(&s, 1),
        "abcd\ntypeset .term.id=Example\ntypeset .term.fg='#0a0b0c'\ntypeset .term.bg='#ffffaa'\ntypeset .term.version=2.3\ntypeset .term.mode=light\ntypeset -a .term.extensions=( -bracketed-paste -integration modkeys-kitty truecolor )\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&t.output).matches("\x1b[c").count(),
        1
    );
}

#[test]
fn terminal_query_timeout_preserves_input_and_uses_one_deadline() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    eval(
        &mut s,
        ".term.querywait=2; .term.extensions=( -query-bg query-modkeys-kitty )",
    );
    let mut t = Scripted {
        queries: true,
        ..Default::default()
    };
    t.keys(b"echo waiting\n");
    t.events.push_back(Input::Timeout);
    t.keys(b"exit\n");
    s.edit(&mut t).unwrap();
    assert_eq!(output(&s, 1), "waiting\n");
    let waits = &t.waits[..=b"echo waiting\n".len()];
    assert!(
        waits
            .iter()
            .all(|d| d.is_some_and(|v| v <= Duration::from_millis(20)))
    );
    assert!(waits.windows(2).all(|pair| pair[1] <= pair[0]));
    let out = String::from_utf8_lossy(&t.output);
    assert!(!out.contains("\x1b]11;?"));
    assert!(out.contains("\x1b[?u"));
    assert!(s.shell.get(".term.id").is_none());
}

#[test]
fn terminal_query_accepts_short_colors_missing_st_and_negative_rgb() {
    let mut s = session();
    let dir = tempdir().unwrap();
    s.shell.cwd = dir.path().into();
    let mut t = Scripted {
        queries: true,
        ..Default::default()
    };
    t.keys(b"\x1b]11;rgb:0/0/0\x1b\x1b]10;rgb:ff/ee/dd\x1b\x1bP0+r524742\x1b\\\x1bP>|Demo 2026-04\x1b\\\x1b[?1;2c");
    t.keys(b"exit\n");
    s.edit(&mut t).unwrap();
    assert_eq!(s.shell.setting(".term.mode", ""), "dark");
    assert_eq!(s.shell.setting(".term.fg", ""), "#ffeedd");
    assert_eq!(s.shell.setting(".term.version", ""), "2026-04");
    assert!(s.shell.get(".term.extensions").is_none());
}

const FOOT: &[u8] = b"\x1b]11;rgb:ffff/ffff/dddd\x1b\\\x1b]10;rgb:0000/0000/0000\x1b\\\x1b[?0u\x1bP1+r524742=38\x1b\\\x1bP>|foot(1.20.2)\x1b\\\x1b[?62;4;22;28c";

#[test]
fn terminal_query_commits_each_reply_before_the_next_read() {
    let mut s = session();
    let mut t = Scripted {
        fail: true,
        ..Default::default()
    };
    let mut rest = FOOT;
    for (suffix, name, value) in [
        (&b"\x1b\\"[..], ".term.bg", "#ffffdd"),
        (b"\x1b\\", ".term.fg", "#000000"),
        (b"u", ".term.extensions", "modkeys-kitty"),
        (b"\x1b\\", ".term.extensions", "truecolor"),
        (b"\x1b\\", ".term.version", "1.20.2"),
    ] {
        let end = rest
            .windows(suffix.len())
            .position(|w| w == suffix)
            .unwrap()
            + suffix.len();
        t.keys(&rest[..end]);
        rest = &rest[end..];
        let extensions = s
            .shell
            .get(".term.extensions")
            .map(|d| d.fields())
            .unwrap_or_default();
        let result = terminal::query(
            &mut t,
            &mut s.shell,
            &s.fds,
            &mut Decoder::default(),
            extensions,
        );
        assert!(result.is_err());
        assert_eq!(
            s.shell.get(name).unwrap().fields().last().unwrap(),
            value.as_bytes()
        );
    }
}

#[test]
fn terminal_query_foot_and_fragmented_console_input() {
    for width in [FOOT.len(), 7, 1] {
        let mut s = session();
        let dir = tempdir().unwrap();
        s.shell.cwd = dir.path().into();
        s.disable_editor();
        eval(
            &mut s,
            "export PS1= PS2= COLORTERM= TERM=; .term.extensions=( -bracketed-paste -integration ); setopt zle nopromptcr",
        );
        assert!(s.editor_enabled());
        let mut t = Scripted {
            queries: true,
            ..Default::default()
        };
        for fragment in FOOT.chunks(width) {
            t.keys(fragment);
            if width < FOOT.len() {
                t.events.push_back(Input::Resize);
            }
        }
        t.keys(b"typeset -p -m .term.\\*\nexit\n");
        s.edit(&mut t).unwrap();
        let (_, transcript) = t
            .output
            .split_at(t.output.iter().position(|&b| b == b'\r').unwrap() + 1);
        let blank: &[u8] = if cfg!(windows) { b"\x1b[0m " } else { b" \r" };
        assert!(transcript.starts_with(blank));
        assert_eq!(
            output(&s, 1),
            "typeset .term.id=foot\ntypeset .term.fg='#000000'\ntypeset .term.bg='#ffffdd'\ntypeset .term.version=1.20.2\ntypeset .term.mode=light\ntypeset -a .term.extensions=( -bracketed-paste -integration modkeys-kitty truecolor )\n"
        );
    }
}

// Observed with a zsh 5.9 complete-word widget and COMPLETE_IN_WORD.
#[test]
fn completion_specs_at_word_edges() {
    for (spec, candidate, keys) in [
        ("b:x=f", "foo", "xoo"),
        ("b:{a-z}={A-Z}", "Foo", "fo"),
        ("e:{a-z}={A-Z}", "foO", "foo\x02\x02"),
        ("e:x=", "foo", "fox\x02\x02"),
        ("b:=*", "fofoo", "foo"),
        ("e:x=o", "foo", "fox\x02\x02"),
        ("b:=*", "zoofoo", "fo"),
        ("e:=*", "foobar", "foo\x02\x02"),
        ("l:|=*", "zoofoo", "fo"),
        ("b:=foo", "foobar", "bar"),
        ("e:=bar", "foobar", "foo\x02\x02"),
        ("m:{a-z}={A-Z} r:|[._-]=*", "FOO.bar", "f.b"),
    ] {
        let mut s = session();
        eval(
            &mut s,
            &format!(
                "setopt completeinword; _item() {{ compadd -M '{spec}' -- {candidate}; }}; zle -C item .complete-word _item; bindkey '^I' item"
            ),
        );
        let mut t = Scripted::default();
        t.keys(format!("pick {keys}\t").as_bytes());
        assert_eq!(
            play(&mut s, &mut t, false).0,
            format!("pick {candidate} "),
            "{spec}"
        );
    }
}

#[test]
fn compset_ranges_and_occurrences() {
    for (op, expected) in [
        ("-p -1", "1|4|pick one two abc end||a:b:c|x:y:z|"),
        ("-s -1", "1|4|pick one two abc end||a:b:c|x:y:z|"),
        ("-P 1 '*:'", "0|4|pick one two abc end|a:|b:c|x:y:z|"),
        ("-P 0 '*:'", "1|4|pick one two abc end||a:b:c|x:y:z|"),
        ("-S -2 ':*'", "0|4|pick one two abc end||a:b:c|x:y|:z"),
        ("-S 1 ':*'", "0|4|pick one two abc end||a:b:c|x:y|:z"),
        ("-n -2 -2", "0|1|abc||a:b:c|x:y:z|"),
        ("-n 2 3", "1|4|pick one two abc end||a:b:c|x:y:z|"),
        ("-N one end", "0|2|two abc||a:b:c|x:y:z|"),
        ("-N one abc", "1|4|pick one two abc end||a:b:c|x:y:z|"),
        ("-N one z", "0|2|two abc end||a:b:c|x:y:z|"),
    ] {
        let mut s = session();
        eval(
            &mut s,
            &format!(
                r#"_item() {{
            words=(pick one two abc end); CURRENT=4; PREFIX=a:b:c; SUFFIX=x:y:z
            compset {op}
            print -r -- "$?|$CURRENT|$words|$IPREFIX|$PREFIX|$SUFFIX|$ISUFFIX"
        }}; zle -C item .complete-word _item; bindkey '^I' item"#
            ),
        );
        let mut t = Scripted::default();
        t.keys(b"pick one two abc\t");
        play(&mut s, &mut t, false);
        assert_eq!(output(&s, 1), format!("{expected}\n"), "{op}");
    }
}

#[test]
fn compset_quoted_words() {
    let mut s = session();
    eval(
        &mut s,
        r#"_item() {
        compset -q
        print -r -- "$?|$CURRENT|$words|$PREFIX|$QIPREFIX"
        compadd -- checkout
    }; zle -C item .complete-word _item; bindkey '^I' item"#,
    );
    let mut t = Scripted::default();
    t.keys(b"pick \"git che\t");
    let line = play(&mut s, &mut t, false).0;
    assert_eq!(output(&s, 1), "0|2|git che|che|\"git \n");
    assert_eq!(line, "pick \"git checkout");
    let mut t = Scripted::default();
    t.keys(b"pick \"git che\"\x02\t");
    assert_eq!(play(&mut s, &mut t, false).0, "pick \"git checkout\"");
}

fn without_attributes(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let mut out = String::new();
    let mut rest = text.as_ref();
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 2..];
        let end = tail
            .find(|c: char| ('@'..='~').contains(&c))
            .unwrap_or(tail.len() - 1);
        if !tail[end..].starts_with('m') {
            out.push_str(&rest[at..at + 3 + end]);
        }
        rest = &tail[end + 1..];
    }
    out + rest
}

#[test]
fn tc_transformation_replaces_each_terminal_capability() {
    let mut s = session();
    eval(
        &mut s,
        r#"PS1=; tcfunc() { REPLY="<$1${2:+:$2}>" }; zle -T tc tcfunc"#,
    );
    let mut t = Scripted::default();
    t.keys(b": abcd\x02\x02\x02x\r");
    s.edit(&mut t).unwrap();
    let painted = without_attributes(&t.output);
    assert!(!painted.contains("\x1b["), "{painted:?}");
    assert!(
        painted.contains("<RI:") || painted.contains("<nd>"),
        "{painted:?}"
    );
    eval(&mut s, "zle -LT >&2; zle -Tr tc; zle -LT");
    assert_eq!(output(&s, 2), "zle -T tc tcfunc\n");
    assert_eq!(output(&s, 1), "");
}

#[test]
fn redraw_hook_waits_for_the_first_key() {
    let mut s = session();
    eval(
        &mut s,
        "PS1=; zle-line-pre-redraw() { BUFFER=hooked }; zle -N zle-line-pre-redraw",
    );
    let mut t = Scripted::default();
    t.keys(b"\x04");
    s.edit(&mut t).unwrap();
    let painted = String::from_utf8_lossy(&t.output);
    assert!(!painted.contains("hooked"), "{painted:?}");
}

#[test]
fn widget_lists_region_highlight_at_its_own_level() {
    let mut s = session();
    eval(
        &mut s,
        "PS1=; w() { region_highlight=( '0 1 bold memo=m,x' ); typeset -p region_highlight }
         zle -N w; bindkey '^A' w",
    );
    let mut t = Scripted::default();
    t.keys(b"\x01\x15\r");
    s.edit(&mut t).unwrap();
    assert_eq!(
        output(&s, 1),
        "typeset -a region_highlight=( '0 1 bold memo=m' )\n"
    );
}

#[test]
fn vared_redraw_hook_follows_each_executed_key() {
    // The nested editor loop vared uses runs zle-line-pre-redraw as the main
    // one does: after each executed key, Enter too, and not at the first
    // refresh.
    let mut s = session();
    eval(
        &mut s,
        "typeset -gi n=0; zle-line-pre-redraw() { (( ++n )) }; zle -N zle-line-pre-redraw",
    );
    let edit = VaredEdit {
        name: b"",
        allow_eof: false,
        allow_history: false,
        prompt: None,
        rprompt: None,
        init_map: None,
        vicmd_map: None,
        init_widget: None,
        finish_widget: None,
    };
    let mut t = Scripted::default();
    t.keys(b"ab\r");
    let value = s.shell.vared_edit(b"", &edit, &s.fds, &mut t).unwrap();
    assert_eq!(value.as_deref(), Some(&b"ab"[..]));
    eval(&mut s, "print -r -- $n");
    assert_eq!(output(&s, 1), "3\n");
}

#[test]
fn called_widget_becomes_lastwidget_unless_nolast() {
    let mut s = session();
    eval(
        &mut s,
        r#"PS1=
        g() { }; zle -N g
        f() {
            zle beginning-of-line
            zle g -f nolast
            print -r -- "1:$LASTWIDGET" >&2
            zle g
            print -r -- "2:$LASTWIDGET" >&2
            zle g -f bogus || print -r -- "3:$LASTWIDGET" >&2
        }
        zle -N f; bindkey '^A' f"#,
    );
    let mut t = Scripted::default();
    t.keys(b"\x01\x04");
    s.edit(&mut t).unwrap();
    let err = output(&s, 2);
    assert!(err.contains("1:beginning-of-line\n2:g\n"), "{err:?}");
    assert!(err.contains("'nolast' expected after -f"), "{err:?}");
    assert!(err.contains("3:g\n"), "{err:?}");
}

#[test]
fn a_widget_can_repeat_the_last_vi_change() {
    let mut session = session();
    eval(
        &mut session,
        "w() { zle vi-repeat-change }; zle -N w; bindkey -v; bindkey -a Q w",
    );
    let mut terminal = Scripted::default();
    terminal.keys(b"abcdef\x1b0xQ");
    assert_eq!(play(&mut session, &mut terminal, false).0, "cdef");
}
mod options;
mod second_prompt;

#[path = "../tests/compctl_differential.rs"]
mod compctl_differential;

/// `P` counts from the start of $PREDISPLAY, other highlights from the line's.
#[test]
fn what_stands_before_the_line_is_shown_and_highlighted() {
    let mut s = session();
    let setup = r#"PS1='> '; zle -N a; bindkey '^Y' a
        a() { PREDISPLAY=$'ab\ncd: ' POSTDISPLAY=' z'
            region_highlight=("P0 2 bold" "0 1 underline" "P3 5 standout") }"#;
    eval(&mut s, setup);
    let mut t = Scripted::default();
    t.keys(b"one two");
    t.events.push_back(Input::Timeout);
    t.keys(b"\x19");
    t.events.push_back(Input::Timeout);
    s.edit(&mut t).unwrap();
    let output = String::from_utf8_lossy(&t.output);
    let plain = without_attributes(&t.output);
    assert!(plain.contains("cd: one two z"), "{output:?}");
    for part in ["\x1b[1mab", "\x1b[7mcd", "\x1b[4mo\x1b[0mne two z"] {
        assert!(output.contains(part), "{part:?} in {output:?}");
    }
}

/// What the user's widgets draw, in the order that zsh 5.9.3 shows it.
#[test]
fn a_prompt_shows_the_keymap_at_once() {
    let mode = "PS1='${${KEYMAP/vicmd/[N]}/(main|viins)/[I]}> '
        zle-keymap-select() { zle reset-prompt }; zle -N zle-line-init zle-keymap-select";
    let right = "RPS1='$MODE'; PS1='> '
        zle-keymap-select() { MODE=\"<$KEYMAP from $1>\"; zle reset-prompt; zle -R; MODE= }
        zle-line-init() { MODE='<new>'; zle reset-prompt; zle -R }; zle -N zle-line-init";
    let message = "PS1='> '; bindkey '^R' history-incremental-search-backward; print -s old line
        zle-isearch-update() { zle -M \"at $CURSOR\" }; zle -N zle-isearch-update";
    for (setup, keys, shown) in [
        // The first prompt is drawn before `zle-line-init` runs.
        (
            mode,
            &["ab", "\x1b", "i", "\x1b"][..],
            &["> ", "[I]> ", "[N]> ", "[I]> ", "[N]> "][..],
        ),
        (
            right,
            &["ab", "\x1b", "i", "\x1b"],
            &[
                "> ",
                "<new>",
                "<vicmd from main>",
                "<main from vicmd>",
                "<vicmd from main>",
            ],
        ),
        // A message stands below the text that is looked for.
        (message, &["\x12"], &["bck-i-search: _", "at 0"]),
    ] {
        for direct in [true, false] {
            let mut s = session();
            eval(
                &mut s,
                &format!("bindkey -v; setopt promptsubst; {setup}; zle -N zle-keymap-select"),
            );
            let mut t = Scripted {
                direct,
                ..Default::default()
            };
            for keys in keys {
                t.keys(keys.as_bytes());
                t.events.push_back(Input::Timeout);
            }
            s.edit(&mut t).unwrap();
            let output = without_attributes(&t.output);
            let mut rest = output.as_str();
            for text in shown {
                let at = rest.find(text);
                rest = &rest[at.unwrap_or_else(|| panic!("{text}: {output:?}"))..];
                rest = &rest[text.len()..];
            }
        }
    }
}

#[path = "../tests/editor_hooks_differential.rs"]
mod editor_hooks_differential;

#[path = "../tests/completion_ends_differential.rs"]
mod completion_ends_differential;
#[path = "../tests/completion_leftovers_differential.rs"]
mod completion_leftovers_differential;
/// A terminal where a second passes at each look once `typed` has been read.
/// A quiet descriptor with a handler makes the editor look while it waits.
struct Unattended {
    typed: VecDeque<u8>,
    clock: Arc<crate::clock::ManualClock>,
    screen: fs::File,
    looks: usize,
}
impl Terminal for Unattended {
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<(usize, usize)> {
        Ok((40, 8))
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.screen.write_all(bytes)
    }
    fn read(&mut self, _: Option<Duration>) -> io::Result<Input> {
        if let Some(byte) = self.typed.pop_front() {
            return Ok(Input::Byte(byte));
        }
        self.looks += 1;
        assert!(self.looks < 100, "nothing ended the wait");
        self.clock.add_wall(1);
        Ok(Input::Timeout)
    }
}
#[test]
fn scheduled_commands_run_during_the_wait_and_leave_the_line_alone() {
    let mut s = session();
    let (read, _write) = platform::pipe().unwrap();
    s.fds.insert(11, Some(Arc::new(read)));
    let clock = crate::clock::ManualClock::new(100);
    s.shell.install_clock(clock.clone());
    eval(
        &mut s,
        "never() { : }; zle -F 11 never; PS1='ready '; zmodload zsh/sched
sched +1 'print a$?; return 4'; sched +2 nosuch
sched -o +3 'print b$?'; sched +4 'exit 5'",
    );
    s.shell.last = 3;
    // What the commands print and the line go to one file, in order.
    let screen = platform::file(&s.fds, 1).unwrap().try_clone().unwrap();
    s.edit(&mut Unattended {
        typed: b"abc".iter().copied().collect(),
        clock,
        screen,
        looks: 0,
    })
    .unwrap();
    // `return` and errors end the event, neither the line nor the next one.
    assert_eq!(output(&s, 2), "zsh: command not found: nosuch\n");
    assert!(s.shell.exits());
    assert_eq!(s.shell.last, 5);
    // -o clears the line before the command and draws it again.
    let shown = output(&s, 1);
    let (line, rest) = shown.split_once("a3\n").expect(&shown);
    assert!(line.contains("ready") && line.ends_with("abc"), "{shown:?}");
    let (_, line) = rest.split_once("\r\nb3\n").expect(&shown);
    assert!(line.contains("ready abc"), "{shown:?}");
}
#[test]
fn a_key_puts_off_the_end_of_an_idle_shell() {
    let mut s = session();
    eval(&mut s, "TMOUT=60");
    let editor = Editor::new("", "", 1, Memory::default(), false, false);
    s.shell.editor = Some(crate::Shared::new(editor));
    s.shell.start_alarm();
    let fds = s.fds.clone();
    let past = Instant::now();
    let e = s.shell.editor.as_mut().unwrap();
    let start = e.last_key;
    assert_eq!(e.alarm, start.checked_add(Duration::from_secs(60)));
    // The time since the prompt has run out, that since the last key has not.
    e.alarm = Some(past);
    e.key_arrived();
    let key = e.last_key;
    assert!(key >= past);
    s.shell.check_idle(&fds);
    assert!(s.shell.jump.is_none());
    let e = s.shell.editor.as_mut().unwrap();
    assert_eq!(e.alarm, key.checked_add(Duration::from_secs(60)));
    // A trap runs all the same, and the time then starts anew.
    eval(&mut s, "TRAPALRM() { ran=$1; TMOUT=0 }");
    s.shell.editor.as_mut().unwrap().alarm = Some(past);
    s.shell.check_idle(&fds);
    assert_eq!(s.shell.get("ran").unwrap().scalar(), b"14");
    assert!(s.shell.jump.is_none());
    assert_eq!(s.shell.editor.as_ref().unwrap().alarm, None);
    for limit in ["-1", "0", "", "nosuch"] {
        eval(&mut s, &format!("TMOUT={limit}"));
        s.shell.start_alarm();
        assert_eq!(s.shell.editor.as_ref().unwrap().alarm, None, "{limit}");
    }
}
#[test]
fn a_paste_at_the_named_command_prompt_stays_in_the_name() {
    let mut s = session();
    // A program can have the name that is typed: `ab` comes with Apache.
    eval(&mut s, "path=()");
    let mut t = Scripted::default();
    t.keys(b"a\x1bx\x1b[200~accept-line\recho \x1b]0;b\x07\r\x1b[201~");
    t.events.push_back(Input::Resize);
    // Enter finds no such widget, and ^G leaves the prompt.
    t.keys(b"\r\x07b\r");
    s.edit(&mut t).unwrap();
    let shown = String::from_utf8_lossy(&t.output);
    let name = r"accept-line\necho ^[]0;b^G\n";
    assert!(shown.contains(&format!("execute: {name}_")), "{shown:?}");
    assert!(!shown.contains("\x1b]0;b"), "{shown:?}");
    assert_eq!(output(&s, 2), "zsh: command not found: ab\n");
}
/// A trap function that returns an error interrupts the line, not the next.
#[test]
fn a_failed_alarm_trap_ends_only_the_line() {
    let mut s = session();
    let (read, _write) = platform::pipe().unwrap();
    s.fds.insert(11, Some(Arc::new(read)));
    eval(
        &mut s,
        "never() { : }; zle -F 11 never; TRAPALRM() { TMOUT=0; zle -F 11; return 1 }; TMOUT=1",
    );
    let start = Instant::now();
    struct Later(Instant, VecDeque<u8>);
    impl Terminal for Later {
        fn enter(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn restore(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<(usize, usize)> {
            Ok((40, 8))
        }
        fn write(&mut self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn read(&mut self, wait: Option<Duration>) -> io::Result<Input> {
            if let Some(wait) = wait {
                std::thread::sleep(wait);
                assert!(self.0.elapsed() < Duration::from_secs(30));
                return Ok(Input::Timeout);
            }
            Ok(self.1.pop_front().map_or(Input::Eof, Input::Byte))
        }
    }
    let keys = b"print next\r".iter().copied().collect();
    s.edit(&mut Later(start, keys)).unwrap();
    assert_eq!(output(&s, 1), "next\n");
}
