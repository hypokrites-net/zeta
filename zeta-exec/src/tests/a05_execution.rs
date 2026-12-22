use super::*;
use crate::tests::{eval_at, eval_in};

#[test]
fn wait_rejects_expired_jobspecs_but_remembers_the_pid() {
    for posix in [false, true] {
        let mut state = new_runtime("zsh", PathBuf::from("."), &[]);
        if posix {
            state.options.insert_id(opt!("posixbuiltins"));
        }
        let child = tests::Simulated::insert(&mut state.jobs, 42, "producer", None);
        child.emit(JobState::Done(7));
        let (status, out, err) = eval_in(
            "wait 1; print $?\nwait %%; print $?\nwait %+; print $?\nwait %-; print $?\nwait %1; print $?\nwait %producer; print $?\nwait %\\?ducer; print $?\nwait 42",
            state,
        );
        assert_eq!((status.last, out.as_str()), (7, "127\n".repeat(7).as_str()));
        if posix {
            assert!(err.is_empty(), "{err}");
        } else {
            assert_eq!(
                err,
                "zsh:wait:1: pid 1 is not a child of this shell\n\
                 zsh:wait:2: %%: no such job\n\
                 zsh:wait:3: %+: no such job\n\
                 zsh:wait:4: %-: no such job\n\
                 zsh:wait:5: %1: no such job\n\
                 zsh:wait:6: job not found: producer\n\
                 zsh:wait:7: job not found: ?ducer\n"
            );
        }
    }
}

#[test]
fn repeat_count_can_use_the_previous_status() {
    let (status, out, err) = eval_at(
        "(exit 3); repeat '?' print loop\nfalse; repeat '?' false",
        Path::new("."),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (1, "loop\nloop\nloop\n", "")
    );
}

#[test]
fn repeat_count_distinguishes_the_previous_status_from_a_conditional() {
    let (status, out, err) = eval_at("(exit 2); repeat '? ? ? : 0' print loop", Path::new("."));
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (0, "loop\nloop\n", "")
    );
}
