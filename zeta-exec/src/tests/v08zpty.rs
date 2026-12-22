#![cfg(windows)]

use std::ffi::OsStr;

pub(crate) fn check_native_arguments(command_line: impl Fn(&str, &[&OsStr]) -> String) {
    let switches = ["/d", "/c", "exit", "37"].map(OsStr::new);
    assert_eq!(
        command_line("CMD.EXE", &switches),
        r#""tool" /d /c exit 37"#
    );

    for (argument, encoded) in [
        ("\r", "\"\r\""),
        ("\n", "\"\n\""),
        ("\u{b}", "\"\u{b}\""),
        ("\u{c}", "\"\u{c}\""),
        ("\t", "\"\t\""),
        ("", r#""""#),
        (r"tail\", r#""tail\\""#),
        (r#"\""#, r#""\\\"""#),
        (r#"a"b"#, r#""a\"b""#),
        ("*.toml", r#""*.toml""#),
        ("[ab]?", r#""[ab]?""#),
    ] {
        assert_eq!(
            command_line(
                "actual.exe",
                &[OsStr::new(argument), OsStr::new("--next=1")]
            ),
            format!(r#""tool" {encoded} --next=1"#),
            "{argument:?}"
        );
    }
}
