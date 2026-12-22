use crate::tests::{eval, expect};

// zsh 5.9 -f in the same fresh directory with one subdirectory named sub.
#[test]
fn condition_globs_filter_and_join_matches() {
    expect(
        r#"setopt extendedglob
        : >apple; : >apricot
        [[ -n *(#qN) && -z missing*(#qN) ]] && print present
        [[ -z a*(#q/N) && -d *(#q/) ]] && print directories
        [[ a*(#q.) = 'apple apricot' && ! -f a*(#q.) ]] && print joined
        IFS=:
        [[ *(#q.)(#qOn) = apricot:apple ]] && print ordered
        [[ -f a*(#q.[1]) && -z a*(#q.[3]) ]] && print selected
        [[ missing*(#qN) ]] || print empty
        setopt nonomatch
        [[ missing*(#q) = 'missing*(#q)' && -n missing*(#q) ]] && print fallback"#,
        0,
        "present\ndirectories\njoined\nordered\nselected\nempty\nfallback\n",
    );
}

#[test]
fn condition_globs_compare_files_and_use_the_first_ifs_character() {
    expect(
        r#"setopt extendedglob
        : >apple; : >apricot
        [[ apple -ef *(#q.[1]) && ! apple -ef *(#q.[2]) ]] && print same
        IFS=$'\u00e9:'
        [[ *(#q.) = "apple"$'\u00e9'"apricot" ]] && print multibyte
        IFS=''
        [[ *(#q.) = appleapricot ]] && print empty
        setopt kshglob
        [[ -z absent*(#qN) && -n a*(#q.) ]] && print ksh"#,
        0,
        "same\nmultibyte\nempty\nksh\n",
    );
}

#[test]
fn condition_globs_empty_file_operands_do_not_name_the_current_directory() {
    expect(
        r#"setopt extendedglob
        [[ -d s*(#q/N) ]] && print found
        [[ -e missing*(#qN) ]] || print absent
        [[ -d missing*(#q/N) ]] || print nodir
        [[ . -ef missing*(#qN) ]] || print different
        [[ -r missing*(#qN) ]] || print unreadable
        [[ missing*(#qN) -ef missing*(#qN) ]] || print neither"#,
        0,
        "found\nabsent\nnodir\ndifferent\nunreadable\nneither\n",
    );
    // The first group excludes sub, the second allows an empty result.
    expect(
        "setopt extendedglob; [[ ! -d *(#q.)(#qN) && ! sub -ef *(#q.)(#qN) ]]",
        0,
        "",
    );
}

#[test]
fn condition_globs_respect_nomatch() {
    let (status, out, err) = eval("setopt extendedglob; [[ -n missing*(#q) ]]; print after");
    assert_eq!((status.last, out.as_str()), (1, ""));
    assert_eq!(err, "zsh:1: no matches found: missing*(#q)\n");
}

#[test]
fn condition_globs_require_an_active_explicit_suffix() {
    expect(
        r#"[[ -n absent*(#qN) ]] && print disabled
        setopt extendedglob nullglob
        [[ -n absent* && -n absent*(N) ]] && print ordinary
        [[ -n "absent*(#qN)" && -n absent*'(#qN)' ]] && print quoted
        pat='absent*(#qN)'
        [[ -n $pat && -n ${~pat} ]] && print data
        unsetopt bareglobqual
        [[ -z absent*(#q) ]] && print explicit
        prefix='s*'
        [[ -z $prefix(#qN) && -d ${~prefix}(#q/) ]] && print substitution
        unsetopt glob
        [[ -n absent*(#qN) ]] && print noglob"#,
        0,
        "disabled\nordinary\nquoted\ndata\nexplicit\nsubstitution\nnoglob\n",
    );
    expect(
        "setopt extendedglob kshglob; [[ -z absent*(#qN) && -n absent*(N) ]]",
        0,
        "",
    );
}

#[test]
fn condition_pattern_qualifiers_do_not_filter_or_capture() {
    expect(
        r#"setopt extendedglob
        : >note
        [[ note(#q.) = note && note(#q/N) != note ]] && print left
        [[ nowhere == n*(#q/) && nowhere != x*(#q.) ]] && print right
        [[ 'part-12' = (#b)(*)-<->(#q./) ]] && print -r -- $match[1]
        [[ 'lit(#q.)' = 'lit(#q.)' ]] && print literal"#,
        0,
        "left\nright\npart\nliteral\n",
    );
    expect(
        "setopt extendedglob; : >note; [[ *(#q.)(#qN) = (#b)(n*)e(#q/) ]] && print -r -- $match[1]",
        0,
        "not\n",
    );
}
