use super::*;

#[test]
fn empty_coprocess_is_a_noop() {
    for source in [
        "coproc",
        "false; coproc",
        "f() { coproc; }; f",
        ": && coproc",
    ] {
        let (status, out, err) = eval(source);
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "", ""),
            "{source}"
        );
    }
    expect("false | true; coproc; print -l $pipestatus", 0, "1\n0\n");
    expect("false | true; !; print -l $? $pipestatus", 0, "1\n1\n0\n");
}

#[test]
fn nocorrect_at_end_of_input_keeps_the_previous_status() {
    expect("nocorrect", 0, "");
    let (status, out, err) = eval("false; nocorrect");
    assert_eq!((status.last, out.as_str(), err.as_str()), (1, "", ""));
}

#[test]
fn lone_condition_operators_have_no_operand() {
    for operator in ["-f", "-n", "-t", "-S", "-q"] {
        let (status, out, err) = eval(&format!("[[ {operator} ]]"));
        assert_eq!((status.last, out.as_str()), (2, ""), "{operator}");
        assert_eq!(err, format!("zsh:1: unknown condition: {operator}\n"));
    }
    expect(r#"v=-f; [[ '-f' && \-f && $v && -nt ]]"#, 0, "");
    expect("test -f && [ -n ]", 0, "");
}

#[test]
fn empty_loops_preserve_the_interrupt_status() {
    for source in ["until", "while", "until do done"] {
        let script = zeta_parse::parse(source).unwrap();
        let mut state = new_runtime("zsh", ".".into(), &[]);
        state.jump = Some(Jump::Exit);
        state.last = 130;
        let mut shell = Shell {
            script: &script,
            source,
            script_aliases: None,
            line_index: None,
            first_line: 1,
            parse_options: state.parser_options(),
            encoding: SourceEncoding::Utf8,
            name: "zsh",
            state: ShellState::Borrowed(&mut state),
            widget_refresh: None,
        };
        let cmd = &script.list[0].first.commands[0];
        assert_eq!(
            shell.form(cmd, &mut Descriptors::new()).unwrap(),
            130,
            "{source}"
        );
    }
}

#[test]
fn select_uses_columns_without_a_terminal() {
    for (columns, lines, menu) in [
        (0, 0, "1) a  2) b  3) c  4) d  \n"),
        (7, 0, "1) a  \n2) b  \n3) c  \n4) d  \n"),
        (13, 3, "1) a  3) c  \n"),
    ] {
        let (status, out, err) = eval(&format!(
            "COLUMNS={columns} LINES={lines} PS3='pick '; select v in a b c d; do print $v; break; done <<<2"
        ));
        assert_eq!((status.last, out.as_str()), (0, "b\n"));
        assert_eq!(err, format!("{menu}pick "), "{columns} x {lines}");
    }
}
