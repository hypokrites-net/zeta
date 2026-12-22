use super::*;
use crate::tests::eval_in;
use std::cell::Cell;

#[test]
fn cli_monitor_follows_the_terminal_and_the_last_explicit_option() {
    for (interactive, tty, flags, expect_probe, expect_monitor) in [
        (true, true, &[][..], true, true),
        (true, false, &[][..], true, false),
        (true, true, &[("monitor", false)][..], false, false),
        (true, true, &[("nomonitor", true)][..], false, false),
        (
            true,
            true,
            &[("monitor", false), ("monitor", true)][..],
            true,
            true,
        ),
        (true, false, &[("monitor", true)][..], true, false),
        (false, true, &[][..], false, false),
    ] {
        for input in ["ZSH_EXECUTION_STRING", "ZSH_SCRIPT"] {
            let mut options = StartupOptions::default().session(false, false, false);
            options.options = flags
                .iter()
                .map(|&(name, enabled)| (name.to_owned(), enabled))
                .collect();
            options.window = || None;
            let state = new_runtime("zsh", env::current_dir().unwrap(), &[]);
            let probed = Cell::new(false);
            let (state, _, terminal) = options
                .start_cli(
                    state,
                    "zsh",
                    interactive,
                    Some((input, b":".to_vec())),
                    true,
                    || {
                        probed.set(true);
                        Ok(tty.then_some(()))
                    },
                )
                .unwrap();
            assert_eq!(probed.get(), expect_probe, "{input} {flags:?}");
            assert_eq!(terminal.is_some(), expect_monitor, "{input} {flags:?}");
            let (_, out, err) = eval_in("print $options[monitor]", state);
            assert_eq!(err, "");
            assert_eq!(out, if expect_monitor { "on\n" } else { "off\n" });
        }
    }
}

#[test]
fn cli_keeps_environment_dimensions_when_the_terminal_size_is_unknown() {
    for (window, expected) in [
        ((|| Some((0, 0))) as WindowSource, "100 50\n"),
        ((|| Some((0, 43))) as WindowSource, "100 50\n"),
        ((|| Some((72, 0))) as WindowSource, "72 50\n"),
        ((|| Some((72, 43))) as WindowSource, "72 43\n"),
    ] {
        let mut environment = platform::Environment::inherited();
        environment.set("COLUMNS", "100".as_ref());
        environment.set("LINES", "50".as_ref());
        let state =
            crate::runtime_from_environment("zsh", env::current_dir().unwrap(), &[], environment);
        let mut options = StartupOptions::default().session(false, false, false);
        options.window = window;
        let (state, _, _) = options
            .start_cli(state, "zsh", true, None, true, || Ok(None::<()>))
            .unwrap();
        let (_, out, err) = eval_in("print $COLUMNS $LINES", state);
        assert_eq!(err, "");
        assert_eq!(out, expected);
    }
}
