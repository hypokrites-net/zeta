use crate::tests::expect;

#[test]
fn wrapped_case_patterns_trim_only_outer_blanks() {
    expect(
        r#"case grumph in
          ( no | (grumph) ) print 1 OK ;;
        esac
        case snruf in
          ( fleer | (|snr(|[au]f)) ) print 2 OK ;;
        esac
        case ' value ' in
          ( no | ( value ) ) print 3 OK ;;
        esac
        case value in
          ( no | ( value ) ) print unexpected ;;
        esac
        case 'a string with separate words' in
          (*with separate*) print 4 OK ;;
        esac"#,
        0,
        "1 OK\n2 OK\n3 OK\n4 OK\n",
    );
}

#[test]
fn unwrapped_case_alternatives_keep_groups_and_empty_patterns() {
    expect(
        r#"case grumph in
          no | (grumph) ) print group ;;
        esac
        case '' in
          no | ) print empty ;;
          * ) print unexpected ;;
        esac"#,
        0,
        "group\nempty\n",
    );
}

#[test]
fn case_patterns_keep_quoted_blanks_and_delimiters() {
    expect(
        r#"case ' quoted | value ' in
          ( ' quoted | value ' | (other) ) print quoted ;;
        esac
        case '(value)' in
          ( other | \(value\) ) print escaped ;;
        esac
        case 'space ' in
          ( no | "space " ) print trailing ;;
        esac"#,
        0,
        "quoted\nescaped\ntrailing\n",
    );
}

#[test]
fn sh_glob_case_parses_delimiters_as_separate_tokens() {
    expect(
        r#"setopt sh_glob
        eval 'case "(value)" in
          ( other | \(value\) ) print wrapped ;;
        esac
        case " quoted | value " in
          other | " quoted | value " ) print unwrapped ;;
        esac'"#,
        0,
        "wrapped\nunwrapped\n",
    );
    assert!(
        zeta_parse::parse_with(
            "case x in ( x | (other) ) : ;; esac",
            zeta_parse::Options {
                sh_glob: true,
                ..Default::default()
            }
        )
        .is_err()
    );
}
