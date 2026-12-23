//! Completion state from Src/Zle/complete.c (compkparams, compunsetfn)
//! and compcore.c. Each row gives the initial presence and value in a
//! complete-word widget, a sample assignment, and the setter's type.
//! Outside a widget, a user association has ordinary string elements.
//! The standalone checker in completion_ends_differential.rs also runs
//! these rows with --leftovers. Unit tests use only the recorded answers.
#[cfg(test)]
use super::completion_ends_differential::answer;

const STATE: &[(&str, &str, &str, &str)] = &[
    ("nmatches", "1:0", "7", "ro"),
    ("context", "1:command", "value", "str"),
    ("parameter", "0:", "path", "str"),
    ("redirect", "0:", ">", "str"),
    ("quote", "0:", "x", "ro"),
    ("quoting", "0:", "double", "ro"),
    ("restore", "1:auto", "none", "str"),
    ("list", "1:autolist", "list", "str"),
    ("insert", "1:automenu-unambiguous", "all", "str"),
    ("exact", "0:", "accept", "str"),
    ("exact_string", "0:", "foo", "str"),
    ("pattern_match", "0:", "*", "str"),
    ("pattern_insert", "1:menu", "all", "str"),
    ("unambiguous", "1:", "abc", "ro"),
    ("unambiguous_cursor", "1:1", "2", "ro"),
    ("unambiguous_positions", "1:", "2:3", "ro"),
    ("insert_positions", "1:", "3:4", "ro"),
    ("list_max", "1:37", "6*7", "int"),
    ("last_prompt", "1:yes", "yes", "str"),
    ("to_end", "1:match", "single", "str"),
    ("old_list", "0:", "keep", "str"),
    ("old_insert", "0:", "keep", "str"),
    ("vared", "1:", "other", "str"),
    ("list_lines", "1:0", "3", "ro"),
    ("all_quotes", "1:\\", "x", "ro"),
    ("ignored", "1:0", "3", "ro"),
];

pub(super) fn widget_cases() -> Vec<String> {
    let mut rows = vec![];
    for &(key, initial, good, kind) in STATE {
        let set = format!("compstate[{key}]='{good}'");
        let unset = format!("unset 'compstate[{key}]'");
        let bad = format!("compstate[{key}]=nonsense");
        let written = format!("1:{good}");
        let cleared = match (kind, key) {
            ("int", _) | (_, "list") => initial,
            _ if initial.starts_with('0') => "0:",
            _ => "1:",
        };
        for (action, want) in [
            (":", initial),
            (&set, if kind == "int" { "1:42" } else { &written }),
            (&unset, cleared),
            (&bad, if kind == "int" { "1:0" } else { "1:nonsense" }),
        ] {
            let body = format!(
                r#"LISTMAX=37; setopt autolist nolistambiguous automenu alwayslastprompt; _c() {{ {action}; note "${{+compstate[{key}]}}:$compstate[{key}]" }}"#
            );

            let expected = if kind == "ro" && action != ":" {
                "a|1|".to_owned()
            } else {
                format!("a|1|[{want}]")
            };
            rows.push(format!("S\t{body}\ta\t^T\t{expected}"));
        }
        for (action, want) in [
            (String::from(":"), String::from("0:")),
            (format!("compstate[{key}]='{good}'"), written),
            (
                format!("compstate[{key}]=first; unset 'compstate[{key}]'"),
                "0:".into(),
            ),
            (format!("compstate[{key}]=nonsense"), "1:nonsense".into()),
        ] {
            // The widget must return the caller's parameter untouched.
            let body = format!(
                r#"typeset -A compstate; {action}; _c() {{ : }}; snap() {{ note "${{+compstate[{key}]}}:$compstate[{key}]" }}"#
            );
            rows.push(format!("S\t{body}\ta\t^O^T^O\ta|1|[{want}][{want}]"));
        }
    }
    for (args, line) in [
        ("-E 1 -- b a", " a b "),
        ("-E 3 -- a", " a "),
        ("-V group -E 2 -- b a", "b a   "),
        ("-J group -E 3 -- a", "a    "),
    ] {
        rows.push(format!(
            "S\t_c() {{ compadd {args} }}\t\t^P\t{line}|{}|",
            line.len()
        ));
    }
    rows.push("V\t_c() { unset 'compstate[vared]'; note \"${+compstate[vared]}:$compstate[vared]\" }; a=f\ta\t^T\tf|1|[1:]".into());
    rows.extend([
        "S\t_c() { note ${+compstate[insert]} }\ta\t^L\ta|1|[0]",
        "S\tunsetopt autolist; _c() { note ${+compstate[list]} }\ta\t^T\ta|1|[0]",
        "S\t_c() { compadd -- ax ay; note $compstate[nmatches] $compstate[unambiguous]; compstate[insert]= }\ta\t^T\ta|1|[2 a]",
    ].map(str::to_owned));
    rows
}

#[test]
fn completion_elements_and_empty_matches() {
    let rows = widget_cases();
    assert_eq!(rows.len(), 216);
    let mut wrong = vec![];
    for row in rows {
        let [kind, body, line, keys, want] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{row}")
        };
        let actual = answer(kind, body, line, keys);
        if actual != want {
            wrong.push(format!("{body}: {actual:?}, expected {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// Intentional difference from zsh. Bound recursion in the test itself.
#[test]
fn callback_does_not_reenter_on_self_insert() {
    let body = r#"calls=0; again() { note "$1"; (( ++calls == 1 )) && zle .self-insert }; _c() { compadd -S / -R again -- foo }"#;
    assert_eq!(answer("S", body, "f", "^Tx"), "foo/xx|6|[1]");
}

// Other complete listings (including the default main and viins aliases)
// are already recorded in builtins_5_9_3.txt.
#[test]
fn complete_keymaps() {
    for (map, want) in [
        ("vicmd", include_str!("vicmd_5_9_3.txt")),
        (
            "command",
            "\"^G\" send-break\n\"^J\" accept-line\n\"^M\" accept-line\n",
        ),
        (
            "menuselect",
            r#""^I" complete-word
"^J" accept-line
"^M" accept-line
"^[OA" up-line-or-history
"^[OB" down-line-or-history
"^[OC" forward-char
"^[OD" backward-char
"^[[A" up-line-or-history
"^[[B" down-line-or-history
"^[[C" forward-char
"^[[D" backward-char
"#,
        ),
        (
            "listscroll",
            r#""^I" complete-word
"^J" accept-line
"^M" accept-line
"^[OB" down-line-or-history
"^[[B" down-line-or-history
" " complete-word
"#,
        ),
    ] {
        let (status, out, err) = crate::tests::eval(&format!(
            "TERM=xterm; zmodload zsh/complist; bindkey -M {map}"
        ));
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, want.replace("\r\n", "\n").as_str(), ""),
            "{map}"
        );
    }
}

// Run keys through the normal decoder, then draw a fresh frame to the
// scripted terminal. Repainting from scratch keeps cursor optimisations
// out of the check of which characters are styled.
#[cfg(test)]
fn paint(config: &str, keys: &[u8]) -> String {
    use super::*;
    let mut s = session();
    eval(
        &mut s,
        &format!(
            r#"bindkey -e; _one() {{ compadd -S / -q -- violet }}; zle -C one complete-word _one; bindkey '^I' one
bindkey '^T' deactivate-region
{config}"#
        ),
    );
    let mut t = Scripted::default();
    t.keys(keys);
    s.shell.editor = Some(crate::Shared::new(Editor::new(
        "",
        "",
        1,
        Memory::default(),
        false,
        false,
    )));
    let mut decoder = Decoder::default();
    while !t.events.is_empty() || decoder.queued() > 0 {
        perform(
            &mut s.shell,
            &s.fds,
            &mut t,
            &mut decoder,
            Some(Duration::from_millis(20)),
            |_, _| Ok(()),
        )
        .unwrap();
    }
    let palette = s.shell.region_palette();
    let options = s.shell.options;
    let frame = Redisplay::take(s.shell.editor.as_mut().unwrap(), options, None, palette);
    t.output.clear();
    frame
        .paint(&mut t, &mut Display::default(), "", "")
        .unwrap();
    String::from_utf8(t.output).unwrap()
}

#[test]
fn highlight_contexts_and_clearing() {
    for (config, keys, expected) in [
        ("", b"v\t".as_slice(), "violet\x1b[1m/"),
        ("zle_highlight=(suffix:underline)", b"v\t", "violet\x1b[4m/"),
        ("zle_highlight=(suffix:none)", b"v\t", "violet/"),
        ("zle_highlight=(none)", b"v\t", "violet/"),
        ("zle_highlight=(none suffix:bold)", b"v\t", "violet\x1b[1m/"),
        ("", b"v\tx", "violet/x"),
        ("", b"v\t ", "violet "),
        ("", b"abc\0\x02", "\x1b[7mc"),
        ("", b"abc\0\x02\x14", "abc"),
        // An active region does not take letters for the visual keymap.
        ("", b"abc\0\x02x", "abx\x1b[7mc"),
        ("", b"abc\x18\x18", "\x1b[7mabc"),
        ("", b"abc\x12b", "a\x1b[4mb"),
        ("", b"abc\x12b\x07", "abc"),
        ("", b"\x1b[200~abc\x1b[201~", "\x1b[7mabc"),
        ("", b"\x1b[200~abc\x1b[201~x", "abcx"),
        ("", b"a\x16\x01", "a\x1b[7m^A"),
        ("zle_highlight=(special:none)", b"a\x16\x01", "a^A"),
        ("zle_highlight=(default:italic)", b"abc", "\x1b[3mabc"),
    ] {
        let actual = paint(config, keys);
        assert!(
            actual.contains(expected),
            "{config} {keys:?}: {actual:?}, wanted {expected:?}"
        );
    }
}

#[test]
fn terminfo_cursor_keys_are_installed_before_bindkey() {
    let dir = tempfile::tempdir().unwrap();
    // A minimal compiled terminfo with cuu1, kcud1 and kcuu1. Padding
    // in an output string is not part of the input sequence.
    let strings = b"\x1b[A\0DOWN\0\x1bOx$<2>\0";
    let mut data = Vec::new();
    for v in [0x11au16, 4, 0, 0, 88, strings.len() as u16] {
        data.extend(v.to_le_bytes());
    }
    data.extend(b"xyz\0");
    let mut offsets = [u16::MAX; 88];
    offsets[19] = 0;
    offsets[61] = 4;
    offsets[87] = 9;
    for offset in offsets {
        data.extend(offset.to_le_bytes());
    }
    data.extend(strings);
    std::fs::create_dir(dir.path().join("x")).unwrap();
    std::fs::write(dir.path().join("x/xyz"), data).unwrap();
    let (status, out, err) = crate::tests::eval_at(
        r#"export TERMINFO=. TERM=xyz
bindkey -M emacs '^[Ox'
bindkey -M viins '^[[x'
bindkey -M visual DOWN
bindkey -M emacs '^[[A'
bindkey -M emacs '^[[x' end-of-line
bindkey -M emacs '^[[x'"#,
        dir.path(),
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(
        out,
        "\"^[Ox\" up-line-or-history\n\"^[[x\" up-line-or-history\n\"DOWN\" down-line\n\"^[[A\" undefined-key\n\"^[[x\" end-of-line\n"
    );
}
