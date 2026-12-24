//! `clone` of zsh/clone on two terminals. The cases are those of
//! `cargo run -p xtask -- terminals`, which can run them with zsh as well.
#![cfg(target_os = "linux")]

#[path = "../../xtask/src/two_terminals.rs"]
mod two_terminals;

macro_rules! cases {
    ($($name:ident)*) => {
        $(
            #[test]
            fn $name() {
                let case = two_terminals::CASES
                    .iter()
                    .find(|case| case.name == stringify!($name))
                    .unwrap();
                if let Err(error) =
                    two_terminals::run(env!("CARGO_BIN_EXE_zeta").as_ref(), case)
                {
                    panic!("{error}");
                }
            }
        )*
        #[test]
        fn every_case_is_a_test() {
            let names: Vec<_> = two_terminals::CASES.iter().map(|case| case.name).collect();
            assert_eq!(names, [$(stringify!($name)),*]);
        }
    };
}
cases! {
    state_of_the_shell
    process_ids_terminal_and_session
    the_rest_of_every_command_around_it
    deep_functions_and_output_to_several_files
    functions_that_use_up_the_stack
    jobs_stay_with_the_first_shell
    the_end_of_the_copy
    the_end_of_the_first_shell
    interrupts_reach_one_of_them
    job_control_on_the_second_terminal
    descriptors_and_redirections
    pipes_end_for_the_first_shell
    process_substitutions_end_for_the_first_shell
    idle_workers_run_no_trap
    a_lock_belongs_to_the_first_shell
    a_session_of_zpty_outlives_the_copy
    temporary_files_are_the_first_shells
    the_file_that_fc_edits
    a_subshell_goes_on_twice
    a_pipeline_goes_on_in_its_last_stage
    from_hooks_widgets_and_traps
    terminals_that_are_none
    a_script_in_a_file
    a_script_on_standard_input
    a_signal_for_the_first_shells_group
    many_copies_of_a_busy_shell
}
