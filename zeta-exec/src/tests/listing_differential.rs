// Captured from the zsh 5.9.999 fork's list-choices widget in a PTY. The
// snapshots omit prompt redraws, terminal clearing and echoed query answers.
// Custom list-colors codes are retained, as is trailing column padding.
use super::super::editor::{Editor, Memory};
use crate::{Descriptors, Interactive, Shared};
use std::{fs, io, sync::Arc};

struct Case {
    name: &'static str,
    setup: &'static str,
    body: &'static str,
    keys: &'static [u8],
    height: usize,
    status: i32,
    error: &'static str,
    files: bool,
    expected: [Expected; 3],
}

#[derive(Clone, Copy)]
struct Expected {
    state: &'static str,
    question: &'static str,
    pages: &'static [(&'static str, &'static str)],
}

fn without_sgr(text: &str) -> String {
    let mut chars = text.chars();
    let mut plain = String::new();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.as_str().starts_with('[') {
            chars.by_ref().find(|c| c.is_ascii_alphabetic());
        } else {
            plain.push(c);
        }
    }
    plain
}

#[test]
fn listing_differential() {
    let mut failures = vec![];
    for case in CASES {
        if case.files && !cfg!(unix) {
            continue;
        }
        for (width, expected) in [20, 80, 200].into_iter().zip(&case.expected) {
            let dir = tempfile::tempdir().unwrap();
            #[cfg(unix)]
            if case.files {
                use std::os::unix::fs::{PermissionsExt, symlink};
                fs::create_dir(dir.path().join("adir")).unwrap();
                fs::write(dir.path().join("plain.txt"), "").unwrap();
                let exe = dir.path().join("run.txt");
                fs::write(&exe, "").unwrap();
                fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).unwrap();
                symlink("plain.txt", dir.path().join("link.txt")).unwrap();
            }
            let stderr = Arc::new(crate::tests::tempfile().unwrap());
            let fds: Descriptors = (0..3)
                .map(|fd| {
                    (
                        fd,
                        Some(if fd == 2 {
                            stderr.clone()
                        } else {
                            Arc::new(crate::tests::tempfile().unwrap())
                        }),
                    )
                })
                .collect();
            let mut session = Interactive::with_io(dir.path().into(), fds.clone(), false).unwrap();
            let shell = &mut session.shell;
            let setup = format!(
                "COLUMNS={width}; LINES={}\n{}\n_offer() {{\n{}\nprint -r -- \"${{compstate[list_lines]}}:${{compstate[nmatches]}}\" >state\n}}",
                case.height, case.setup, case.body
            );
            assert_eq!(shell.evaluate(setup.as_bytes(), "test", &fds).unwrap(), 0);
            shell.editor = Some(Shared::new(Editor::new(
                "",
                "",
                1,
                Memory::default(),
                false,
                false,
            )));
            let status = shell
                .complete("list-choices", Some(b"_offer"), &fds)
                .unwrap();
            let editor = shell.editor.as_mut().unwrap();
            let question = if editor.message.starts_with("zsh: do you wish") {
                editor.message.clone()
            } else {
                String::new()
            };
            let mut pages = vec![];
            let mut record = |editor: &mut Editor| {
                let listing = std::mem::take(&mut editor.listing);
                if !listing.is_empty() {
                    pages.push((without_sgr(&listing), without_sgr(&editor.message)));
                }
            };
            record(editor);
            for &key in case.keys {
                if editor.listmax_asking() {
                    editor.answer_listmax(Some(key));
                    record(editor);
                }
            }
            let pages: Vec<_> = pages
                .iter()
                .map(|(text, msg)| (text.as_str(), msg.as_str()))
                .collect();
            let state = fs::read_to_string(dir.path().join("state")).unwrap();
            let mut read = stderr.try_clone().unwrap();
            io::Seek::rewind(&mut read).unwrap();
            let mut diagnostic = String::new();
            io::Read::read_to_string(&mut read, &mut diagnostic).unwrap();
            if (
                status,
                state.as_str(),
                question.as_str(),
                pages.as_slice(),
                diagnostic.as_str(),
            ) != (
                case.status,
                expected.state,
                expected.question,
                expected.pages,
                case.error,
            ) {
                failures.push(format!(
                    "{} at {width}\n  got      ({status}, {state:?}, {question:?}, {pages:?}, {diagnostic:?})\n  expected ({}, {:?}, {:?}, {:?}, {:?})",
                    case.name, case.status, expected.state, expected.question, expected.pages, case.error
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const CASES: &[Case] = &[
    Case {
        name: "columns",
        setup: "",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "",
                pages: &[("a     dddd  ggg\nbb    e     hhhh\nccc   ff    ", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "rows",
        setup: "setopt listrowsfirst",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "",
                pages: &[("a     bb    ccc\ndddd  e     ff\nggg   hhhh  ", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "packed",
        setup: "setopt listpacked",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "2:8\n",
                question: "",
                pages: &[("a   ccc   e   ggg\nbb  dddd  ff  hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "packed_rows",
        setup: "setopt listpacked listrowsfirst",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "2:8\n",
                question: "",
                pages: &[("a  bb  ccc  dddd\ne  ff  ggg  hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "state_rows",
        setup: "",
        body: "compstate[list]=\"list packed rows\"; compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "2:8\n",
                question: "",
                pages: &[("a  bb  ccc  dddd\ne  ff  ggg  hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "unicode",
        setup: "",
        body: "compadd -V native -- 一 二三 é 語語語 a bb ccc dddd",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "4:8\n",
                question: "",
                pages: &[("一      a\n二三    bb\né       ccc\n語語語  dddd", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[(
                    "一      二三    é       語語語  a       bb      ccc     dddd",
                    "",
                )],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[(
                    "一      二三    é       語語語  a       bb      ccc     dddd",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "unicode_packed",
        setup: "setopt listpacked listrowsfirst",
        body: "compadd -V native -- 一 二三 é 語語語 a bb ccc dddd",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "",
                pages: &[("一      二三  é\n語語語  a     bb\nccc     dddd  ", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[(
                    "一      二三    é       語語語  a       bb      ccc     dddd",
                    "",
                )],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[(
                    "一      二三    é       語語語  a       bb      ccc     dddd",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "wide_many",
        setup: "setopt listrowsfirst",
        body: "compadd -V native -- 界{01..24}",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "8:24\n",
                question: "",
                pages: &[(
                    "界01  界02  界03\n界04  界05  界06\n界07  界08  界09\n界10  界11  界12\n界13  界14  界15\n界16  界17  界18\n界19  界20  界21\n界22  界23  界24",
                    "",
                )],
            },
            Expected {
                state: "2:24\n",
                question: "",
                pages: &[(
                    "界01  界02  界03  界04  界05  界06  界07  界08  界09  界10  界11  界12  界13\n界14  界15  界16  界17  界18  界19  界20  界21  界22  界23  界24  ",
                    "",
                )],
            },
            Expected {
                state: "1:24\n",
                question: "",
                pages: &[(
                    "界01  界02  界03  界04  界05  界06  界07  界08  界09  界10  界11  界12  界13  界14  界15  界16  界17  界18  界19  界20  界21  界22  界23  界24",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "wide_wrap",
        setup: "",
        body: "compadd -V native -- 界界界界界界界界界界 界界界界界界界界界界界 abcdefghijklmnopqrstuvwxyz",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "5:3\n",
                question: "",
                pages: &[(
                    "界界界界界界界界界界\n界界界界界界界界界界界\nabcdefghijklmnopqrstuvwxyz",
                    "",
                )],
            },
            Expected {
                state: "2:3\n",
                question: "",
                pages: &[(
                    "界界界界界界界界界界        abcdefghijklmnopqrstuvwxyz\n界界界界界界界界界界界      ",
                    "",
                )],
            },
            Expected {
                state: "1:3\n",
                question: "",
                pages: &[(
                    "界界界界界界界界界界        界界界界界界界界界界界      abcdefghijklmnopqrstuvwxyz",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "two_groups",
        setup: "",
        body: "compadd -J alpha -- a bb ccc dddd; compadd -J beta -- A BBBBBBB CC; compadd -J alpha -- e ff",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "4:9\n",
                question: "",
                pages: &[("a     ccc   e\nbb    dddd  ff\nA        CC\nBBBBBBB  ", "")],
            },
            Expected {
                state: "2:9\n",
                question: "",
                pages: &[(
                    "a     bb    ccc   dddd  e     ff\nA           BBBBBBB     CC",
                    "",
                )],
            },
            Expected {
                state: "2:9\n",
                question: "",
                pages: &[(
                    "a     bb    ccc   dddd  e     ff\nA           BBBBBBB     CC",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "headers",
        setup: "",
        body: "compadd -J a -X \"First %n\" -- a b c; compadd -J b -X Second -- d e; compadd -J a -X Extra -- f g",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "5:7\n",
            question: "",
            pages: &[("First 3\nExtra\na  b  c  f  g\nSecond\nd      e", "")],
        }; 3],
    },
    Case {
        name: "hidden",
        setup: "",
        body: "compadd -J a -n -X Hidden -- a b; compadd -J b -- x y",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "2:4\n",
            question: "",
            pages: &[("Hidden\nx  y", "")],
        }; 3],
    },
    Case {
        name: "message",
        setup: "",
        body: "compadd -x \"No results\"; false",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "1:0\n",
            question: "",
            pages: &[("No results", "")],
        }; 3],
    },
    Case {
        name: "displays",
        setup: "",
        body: "local -a d=(third first second); compadd -d d -- a b c",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "2:3\n",
                question: "",
                pages: &[("first   third\nsecond  ", "")],
            },
            Expected {
                state: "1:3\n",
                question: "",
                pages: &[("first   second  third", "")],
            },
            Expected {
                state: "1:3\n",
                question: "",
                pages: &[("first   second  third", "")],
            },
        ],
    },
    Case {
        name: "display_lines",
        setup: "",
        body: "local -a d=(third first second); compadd -ld d -- a b c",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "3:3\n",
            question: "",
            pages: &[("first\nsecond\nthird", "")],
        }; 3],
    },
    Case {
        name: "types",
        setup: "",
        body: "compadd -f -- adir plain.txt run.txt link.txt",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: true,
        expected: [
            Expected {
                state: "4:4\n",
                question: "",
                pages: &[("adir/\nlink.txt@\nplain.txt\nrun.txt*", "")],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[("adir/      link.txt@  plain.txt  run.txt*", "")],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[("adir/      link.txt@  plain.txt  run.txt*", "")],
            },
        ],
    },
    Case {
        name: "no_types",
        setup: "unsetopt listtypes",
        body: "compadd -f -- adir plain.txt run.txt link.txt",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: true,
        expected: [
            Expected {
                state: "4:4\n",
                question: "",
                pages: &[("adir\nlink.txt\nplain.txt\nrun.txt", "")],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[("adir       link.txt   plain.txt  run.txt", "")],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[("adir       link.txt   plain.txt  run.txt", "")],
            },
        ],
    },
    Case {
        name: "positive_yes",
        setup: "LISTMAX=8",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"y",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "zsh: do you wish to see all 8 possibilities (3 lines)? ",
                pages: &[("a     dddd  ggg\nbb    e     hhhh\nccc   ff    ", "")],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "positive_no",
        setup: "LISTMAX=8",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"n",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "zsh: do you wish to see all 8 possibilities (3 lines)? ",
                pages: &[],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[],
            },
        ],
    },
    Case {
        name: "positive_tab",
        setup: "LISTMAX=8",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"\t",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "zsh: do you wish to see all 8 possibilities (3 lines)? ",
                pages: &[("a     dddd  ggg\nbb    e     hhhh\nccc   ff    ", "")],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "positive_space",
        setup: "LISTMAX=8",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b" ",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "zsh: do you wish to see all 8 possibilities (3 lines)? ",
                pages: &[],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[],
            },
        ],
    },
    Case {
        name: "negative",
        setup: "LISTMAX=-1",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"n",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "",
                pages: &[("a     dddd  ggg\nbb    e     hhhh\nccc   ff    ", "")],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[],
            },
            Expected {
                state: "1:8\n",
                question: "zsh: do you wish to see all 8 possibilities (1 lines)? ",
                pages: &[],
            },
        ],
    },
    Case {
        name: "zero",
        setup: "LISTMAX=0",
        body: "compadd -- a bb ccc dddd e ff ggg hhhh",
        keys: b"n",
        height: 3,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "3:8\n",
                question: "zsh: do you wish to see all 8 possibilities (3 lines)? ",
                pages: &[],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
            Expected {
                state: "1:8\n",
                question: "",
                pages: &[("a     bb    ccc   dddd  e     ff    ggg   hhhh", "")],
            },
        ],
    },
    Case {
        name: "pattern",
        setup: "zmodload zsh/complist; ZLS_COLORS='lc=<:rc=>:ec=;:no=N:=<->=D:=(a*|b*)=A:=*=F'",
        body: "compadd -- 22 a bb ccc",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "1:4\n",
            question: "",
            pages: &[(
                "<D>22;<0> ;<0>  ;<A>a;<0>  ;<0>  ;<A>bb;<0> ;<0>  ;<F>ccc;",
                "",
            )],
        }; 3],
    },
    Case {
        name: "group_color",
        setup: "zmodload zsh/complist; ZLS_COLORS='lc=<:rc=>:ec=;:no=N:(a*)=*=A:(b*)no=B'",
        body: "compadd -J alpha -- a b; compadd -J beta -- c d; compadd -J gamma -- e f",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "3:6\n",
            question: "",
            pages: &[("<A>a;<0>  ;<A>b;\n<N>c;<0>  ;<N>d;\n<N>e;<0>  ;<N>f;", "")],
        }; 3],
    },
    Case {
        name: "capture",
        setup: "zmodload zsh/complist; ZLS_COLORS='lc=<:rc=>:ec=;:no=N:=(#b)(?)*(?)=Z=A=B'",
        body: "compadd -- a ab abc abcd",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "2:4\n",
                question: "",
                pages: &[(
                    "<N>a;<0>   ;<0>  ;<Z><N><A>a<N><Z>b<N><B>c;<0> ;<0>  ;<0>    ;\n<Z><N><A>a<N><Z><N><B>b;<0>  ;<0>  ;<Z><N><A>a<N><Z>bc<N><B>d;<0>  ;<0>    ;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<N>a;<0>   ;<0>  ;<Z><N><A>a<N><Z><N><B>b;<0>  ;<0>  ;<Z><N><A>a<N><Z>b<N><B>c;<0> ;<0>  ;<Z><N><A>a<N><Z>bc<N><B>d;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<N>a;<0>   ;<0>  ;<Z><N><A>a<N><Z><N><B>b;<0>  ;<0>  ;<Z><N><A>a<N><Z>b<N><B>c;<0> ;<0>  ;<Z><N><A>a<N><Z>bc<N><B>d;",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "extension",
        setup: "zmodload zsh/complist; ZLS_COLORS='lc=<:rc=>:ec=;:no=N:di=D:tc=T:ex=X:*.txt=E'",
        body: "compadd -f -- adir plain.txt run.txt link.txt",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: true,
        expected: [
            Expected {
                state: "4:4\n",
                question: "",
                pages: &[(
                    "<D>adir;<T>/;<0>    ;\n<1;36>link.txt;<T>@;\n<E>plain.txt;\n<X>run.txt;<T>*;<0> ;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<D>adir;<T>/;<0>    ;<0>  ;<1;36>link.txt;<T>@;<0>  ;<E>plain.txt;<0>  ;<X>run.txt;<T>*;<0> ;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<D>adir;<T>/;<0>    ;<0>  ;<1;36>link.txt;<T>@;<0>  ;<E>plain.txt;<0>  ;<X>run.txt;<T>*;<0> ;",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "pager",
        setup: "zmodload zsh/complist; LISTMAX=1; LISTPROMPT='P %l %m %p'",
        body: "local -a d=(a b c d e f g h i j k); compadd -ld d -- $d",
        keys: b"\r\t\x07",
        height: 5,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "11:11\n",
            question: "",
            pages: &[
                ("a\nb\nc\nd", "P 4/11 4/11 Top"),
                ("e", "P 5/11 5/11 45%"),
                ("f\ng\nh\ni", "P 9/11 9/11 81%"),
            ],
        }; 3],
    },
    Case {
        name: "pager_empty",
        setup: "zmodload zsh/complist; LISTMAX=0; LISTPROMPT=''",
        body: "local -a d=(a b c d e f g h i j k); compadd -ld d -- $d",
        keys: b"\t\t",
        height: 5,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "11:11\n",
                question: "",
                pages: &[
                    ("a\nb\nc\nd", "At Top: Hit TAB f"),
                    ("e\nf\ng\nh", "At 72%: Hit TAB f"),
                    ("i\nj\nk", ""),
                ],
            },
            Expected {
                state: "11:11\n",
                question: "",
                pages: &[
                    (
                        "a\nb\nc\nd",
                        "At Top: Hit TAB for more, or the character to insert",
                    ),
                    (
                        "e\nf\ng\nh",
                        "At 72%: Hit TAB for more, or the character to insert",
                    ),
                    ("i\nj\nk", ""),
                ],
            },
            Expected {
                state: "11:11\n",
                question: "",
                pages: &[
                    (
                        "a\nb\nc\nd",
                        "At Top: Hit TAB for more, or the character to insert",
                    ),
                    (
                        "e\nf\ng\nh",
                        "At 72%: Hit TAB for more, or the character to insert",
                    ),
                    ("i\nj\nk", ""),
                ],
            },
        ],
    },
    Case {
        name: "empty",
        setup: "",
        body: "compadd --",
        keys: b"",
        height: 24,
        status: 1,
        error: "",
        files: false,
        expected: [Expected {
            state: "0:0\n",
            question: "",
            pages: &[],
        }; 3],
    },
    Case {
        name: "quoted_file_displays",
        setup: "ZLS_COLORS='lc=[:rc=]:ec=;:fi=file'",
        body: "local -a names=(bfoo '|foo' '\\foo' '!foo' Afoo '~foo' '#foo'); compquote names; compadd -Qlf -a names",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [
            Expected {
                state: "4:7\n",
                question: "",
                pages: &[("\\!foo  bfoo\n\\#foo  \\|foo\nAfoo   \\~foo\n\\\\foo  ", "")],
            },
            Expected {
                state: "1:7\n",
                question: "",
                pages: &[("\\!foo  \\#foo  Afoo   \\\\foo  bfoo   \\|foo  \\~foo", "")],
            },
            Expected {
                state: "1:7\n",
                question: "",
                pages: &[("\\!foo  \\#foo  Afoo   \\\\foo  bfoo   \\|foo  \\~foo", "")],
            },
        ],
    },
    Case {
        name: "file_pattern",
        setup: "zmodload zsh/complist; ZLS_COLORS='lc=<:rc=>:ec=;:=adir=DIR:*.txt=EXT'",
        body: "compadd -f -- adir plain.txt run.txt link.txt",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: true,
        expected: [
            Expected {
                state: "4:4\n",
                question: "",
                pages: &[(
                    "<DIR>adir;<0>/;<0>    ;\n<1;36>link.txt;<0>@;\n<EXT>plain.txt;\n<1;32>run.txt;<0>*;<0> ;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<DIR>adir;<0>/;<0>    ;<0>  ;<1;36>link.txt;<0>@;<0>  ;<EXT>plain.txt;<0>  ;<1;32>run.txt;<0>*;<0> ;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<DIR>adir;<0>/;<0>    ;<0>  ;<1;36>link.txt;<0>@;<0>  ;<EXT>plain.txt;<0>  ;<1;32>run.txt;<0>*;<0> ;",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "file_palette",
        setup: "zmodload zsh/complist; ZLS_COLORS='lc=<:rc=>:ec=;:sp=P'",
        body: "compadd -f -- adir plain.txt run.txt link.txt",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: true,
        expected: [
            Expected {
                state: "4:4\n",
                question: "",
                pages: &[(
                    "<1;31>adir;<0>/;<P>    ;\n<1;36>link.txt;<0>@;\n<0>plain.txt;\n<1;32>run.txt;<0>*;<P> ;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<1;31>adir;<0>/;<P>    ;<P>  ;<1;36>link.txt;<0>@;<P>  ;<0>plain.txt;<P>  ;<1;32>run.txt;<0>*;<P> ;",
                    "",
                )],
            },
            Expected {
                state: "1:4\n",
                question: "",
                pages: &[(
                    "<1;31>adir;<0>/;<P>    ;<P>  ;<1;36>link.txt;<0>@;<P>  ;<0>plain.txt;<P>  ;<1;32>run.txt;<0>*;<P> ;",
                    "",
                )],
            },
        ],
    },
    Case {
        name: "character_class",
        setup: "zmodload zsh/complist; ZLS_COLORS='lc=<:rc=>:ec=;:=[[:digit:]]##=DIGIT:=*=OTHER'",
        body: "compadd -- 22 4a a9 z",
        keys: b"",
        height: 24,
        status: 0,
        error: "",
        files: false,
        expected: [Expected {
            state: "1:4\n",
            question: "",
            pages: &[(
                "<DIGIT>22;<0>  ;<OTHER>4a;<0>  ;<OTHER>a9;<0>  ;<OTHER>z;<0> ;",
                "",
            )],
        }; 3],
    },
];
