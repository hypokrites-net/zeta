use super::*;

#[test]
fn prompt_bang_obeys_percent_and_parameter_expansion_modes() {
    let (status, out, err) = tests::eval(
        r#"v='! !! !!! %! %!!'
           setopt promptbang
           print -P "$v"
           print -r -- "${(%)v}" "${(%%)v}"
           unsetopt promptpercent
           print -P "$v"
           unsetopt promptbang
           print -P "$v""#,
    );
    assert_eq!(status.last, 0, "{err}");
    assert_eq!(
        out,
        "0 ! !0 0 00\n! !! !!! 0 0! 0 ! !0 0 00\n0 ! !0 %0 %!\n! !! !!! %! %!!\n"
    );
}

#[test]
fn prompt_bang_uses_the_history_event_in_both_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
    let shell = &mut session.shell;
    shell.history.number = 42;
    shell.options.insert_id(opt!("promptbang"));
    shell.options.remove_id(opt!("promptpercent"));
    shell
        .assign(
            "PS1",
            Data::Scalar(b"%h:!!:!".to_vec()),
            false,
            &session.fds,
        )
        .unwrap();
    shell
        .assign("RPS1", Data::Scalar(b"!!!".to_vec()), false, &session.fds)
        .unwrap();
    assert_eq!(
        shell.prompts(false, 80, &session.fds),
        ("%h:!:42".into(), "!42".into())
    );
}

#[test]
fn interactive_rm_requires_confirmation_only_for_an_active_star() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one"), b"").unwrap();
    let mut state = new_runtime("zsh", dir.path().into(), &[]);
    state.options.insert_id(opt!("interactive"));
    state.options.insert_id(opt!("shinstdin"));
    // With no terminal to confirm, the last command must fail closed.
    let (status, out, err) = tests::eval_in(
        r#"rm() { print -r -- "called $@" }
           rm '*'
           noglob rm *
           rm o*
           setopt rmstarsilent
           rm *
           unsetopt rmstarsilent
           rm *"#,
        state,
    );
    assert_eq!(out, "called *\ncalled *\ncalled one\ncalled one\n", "{err}");
    assert_eq!(status.last, 1);
}

#[test]
fn rm_star_counts_visible_entries_and_requires_a_fresh_answer() {
    struct Query {
        key: u8,
        queued: usize,
        before_read: Vec<u8>,
        output: Vec<u8>,
        raw: bool,
    }
    impl zle::Terminal for Query {
        fn enter(&mut self) -> io::Result<()> {
            self.raw = true;
            Ok(())
        }
        fn restore(&mut self) -> io::Result<()> {
            self.raw = false;
            Ok(())
        }
        fn size(&self) -> io::Result<(usize, usize)> {
            Ok((80, 24))
        }
        fn pending_input(&self) -> (usize, fn() -> usize) {
            (self.queued, || 0)
        }
        fn read(&mut self, timeout: Option<std::time::Duration>) -> io::Result<zle::Input> {
            assert!(self.raw);
            assert_eq!(self.output, self.before_read);
            if self.queued > 0 {
                assert!(timeout.is_some_and(|d| !d.is_zero()));
                self.queued -= 1;
            }
            Ok(zle::Input::Byte(self.key))
        }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.output.extend_from_slice(bytes);
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    for file in ["a", "b", ".hidden"] {
        std::fs::write(dir.path().join(file), b"").unwrap();
    }
    let path = String::from_utf8(word::directory_bytes(dir.path())).unwrap();
    let here = std::path::Path::new("");
    let question = rm_star_question(dir.path(), here, false);
    assert_eq!(
        question,
        format!("zsh: sure you want to delete all 2 files in {path}")
    );
    assert!(rm_star_question(dir.path(), here, true).contains("all 3 files"));
    for (key, queued, yes) in [(b'n', 0, false), (b'Y', 0, true), (b'y', 1, false)] {
        let mut term = Query {
            key,
            queued,
            before_read: format!("{question} [yn]? \x07").into_bytes(),
            output: vec![],
            raw: false,
        };
        assert_eq!(
            zle::confirm_removal(&mut term, &question, true, false, || false).unwrap(),
            yes
        );
        let answer = if yes { 'y' } else { 'n' };
        assert_eq!(
            term.output,
            format!("{question} [yn]? \x07{answer}\r\n").as_bytes()
        );
        assert!(!term.raw);
        assert_eq!(term.queued, 0);
    }
}

#[test]
fn prompt_line_numbers_inside_eval_match_zsh() {
    tests::expect("eval 'print -P %I %i'", 0, "2 0\n");
    tests::expect(
        "print 1\neval \"print -P '%I %i'\"\nf(){\nprint -P \"%I %i %N %x\"\n}\nf",
        0,
        "1\n3 0\n4 1 f zsh\n",
    );
    tests::expect(
        "eval 'print -P %i\nprint -P %i %I %i %I\nprint -P %i'",
        0,
        "1\n2 3 1 2\n3\n",
    );
}
