use super::expect;

#[test]
fn case_patterns_keep_spaced_nested_groups_and_quoted_parts() {
    expect(
        r#"case grumph in
          ( no | (grumph) ) print 1 OK ;;
        esac
        case snruf in
          ( fleer | (|snr(|[au]f)) ) print 2 OK ;;
        esac
        case 'quoted value' in
          ( 'quoted value' | (other) ) print 3 OK ;;
        esac
        setopt sh_glob
        case '(value)' in
          ( \(value\) | (other) ) print 4 OK ;;
        esac"#,
        0,
        "1 OK\n2 OK\n3 OK\n4 OK\n",
    );
}
