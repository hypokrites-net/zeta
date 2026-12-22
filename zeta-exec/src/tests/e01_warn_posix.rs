use crate::tests::{eval, eval_at};

#[test]
fn warn_create_global_distinguishes_unset_local_and_global_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let (status, stdout, stderr) = eval_at(
        "setopt warncreateglobal
         check() {
           local label=initial
           unset label
           label=local_value
           item=first
           unset item
           item=second
         }
         check
         print -r -- ${label-unset} $item",
        dir.path(),
    );
    assert_eq!(
        (status.last, stdout.as_str(), stderr.as_str()),
        (
            0,
            "unset second\n",
            concat!(
                "check:4: scalar parameter item created globally in function check\n",
                "check:6: scalar parameter item created globally in function check\n",
            ),
        )
    );
}

#[test]
fn non_posix_prefix_warnings_skip_only_the_temporary_binding() {
    let (status, out, err) = eval(
        "setopt warncreateglobal warnnestedvar
         label=original
         check() {
           label=temporary fresh=value :
           print $label ${fresh-missing}
           fresh=saved
         }
         check",
    );
    assert_eq!((status.last, out.as_str()), (0, "original missing\n"));
    assert_eq!(
        err,
        "check:3: scalar parameter fresh created globally in function check\n"
    );
}

#[test]
fn posix_readonly_keeps_the_prefix_and_rejects_a_temporary_overwrite() {
    let (status, out, err) = eval(
        "setopt posixbuiltins
         item=initial
         item=final readonly item
         print $item
         item=temporary true",
    );
    assert_eq!((status.last, out.as_str()), (1, "final\n"));
    assert_eq!(err, "zsh:5: read-only variable: item\n");
}

#[test]
fn temporary_prefixes_are_quiet_but_persistent_assignments_warn() {
    let (status, out, err) = eval(
        "setopt warncreateglobal warnnestedvar posixbuiltins
         outer=original
         check() {
           scratch=one outer=two true
           scratch=three command :
           outer=kept :
           scratch=kept :
         }
         check
         typeset -p outer scratch",
    );
    assert_eq!(status.last, 0);
    assert_eq!(
        err,
        concat!(
            "check:3: scalar parameter outer set in enclosing scope in function check\n",
            "check:4: scalar parameter scratch created globally in function check\n",
        )
    );
    assert_eq!(out, "typeset outer=kept\ntypeset scratch=kept\n");
}

#[test]
fn nested_warning_attribute_is_local_to_the_marked_function() {
    let (status, out, err) = eval(
        "value=0
         inner() { value=1 }
         outer() {
           value=2
           inner
           (( value=3 ))
           () { value=4 }
         }
         functions -W outer
         outer
         functions +W outer
         outer
         print $options[warnnestedvar] $value",
    );
    assert_eq!((status.last, out.as_str()), (0, "off 4\n"));
    assert_eq!(
        err,
        concat!(
            "outer:1: scalar parameter value set in enclosing scope in function outer\n",
            "outer:3: numeric parameter value set in enclosing scope in function outer\n",
            "(anon): scalar parameter value set in enclosing scope in function (anon)\n",
        )
    );
}

#[test]
fn posix_prefixes_preserve_attributes_and_respect_command_and_shadowing() {
    let (status, out, err) = eval(
        "setopt posixbuiltins
         export item=initial
         item=kept :
         item=temporary command :
         item=temporary true
         typeset -p item
         times() { print $item; readonly item=inside }
         item=temporary times
         typeset -p item",
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(out, "export item=kept\ntemporary\nexport -r item=inside\n");
}

#[test]
fn command_queries_include_builtins_but_execution_requires_posix_mode() {
    let (status, out, err) = eval(
        "PATH=
         command -v print
         setopt posixbuiltins
         command print enabled
         unsetopt posixbuiltins
         command print disabled",
    );
    assert_eq!((status.last, out.as_str()), (127, "print\nenabled\n"));
    assert_eq!(err, "zsh:6: command not found: print\n");
}

#[test]
fn posix_prefixes_before_a_function_stay_and_are_exported() {
    let (status, out, err) = eval(
        "setopt posixbuiltins
         f() { : }
         unsets() { unset gone }
         export old=1
         old=2 new=3 f
         typeset -p old new
         gone=4 unsets
         print ${gone-unset}
         command=5 command :
         print ${command-unset}
         new=6 exec
         typeset -p new
         unsetopt posixbuiltins
         new=7 f
         print $new",
    );
    assert_eq!((status.last, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "export old=2\nexport new=3\nunset\nunset\nexport new=6\n6\n"
    );
}
