// Follows zsh Src/parse.c; zsh's licence applies, see THIRD-PARTY-NOTICES.md.
use zeta_lex::heredoc::HereDoc;

#[derive(Debug, PartialEq, Eq)]
pub struct Script<'a> {
    pub list: List<'a>,
    /// Here-documents in lexical order. Redirections refer to their index.
    pub documents: Vec<HereDoc>,
}

pub type List<'a> = Vec<ListItem<'a>>;
#[derive(Debug, PartialEq, Eq)]
pub struct ListItem<'a> {
    pub source: &'a str,
    /// Here-documents following the terminator, omitted from the source slice.
    pub pending_documents: Vec<usize>,
    pub first: Pipeline<'a>,
    pub rest: Vec<(Logic, Pipeline<'a>)>,
    pub end: Terminator,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Logic {
    And,
    Or,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Terminator {
    Sync,
    Async,
    Disown,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Pipeline<'a> {
    pub source: &'a str,
    pub prefix: Option<Prefix>,
    pub commands: Vec<Command<'a>>,
    pub pipes: Vec<Pipe>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Prefix {
    Not,
    Coproc,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Pipe {
    Stdout,
    StdoutStderr,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Command<'a> {
    pub source: &'a str,
    pub form: Form<'a>,
    pub redirections: Vec<Redirect<'a>>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Form<'a> {
    Simple(Vec<Part<'a>>),
    If {
        branches: Vec<(List<'a>, List<'a>)>,
        otherwise: Option<List<'a>>,
    },
    While {
        until: bool,
        condition: List<'a>,
        body: List<'a>,
    },
    Repeat {
        count: &'a str,
        body: List<'a>,
    },
    For {
        header: Iteration<'a>,
        body: List<'a>,
    },
    Select {
        name: &'a str,
        words: Option<Vec<&'a str>>,
        body: List<'a>,
    },
    Case {
        subject: &'a str,
        arms: Vec<CaseArm<'a>>,
    },
    Test(Condition<'a>),
    Group(List<'a>),
    Subshell(List<'a>),
    Always {
        body: List<'a>,
        cleanup: List<'a>,
    },
    Arithmetic(&'a str),
    Time(Option<Box<Pipeline<'a>>>),
    Function {
        /// Original definition, including call-time redirections, for dynamic evaluation.
        definition: &'a str,
        documents: std::ops::Range<usize>,
        names: Vec<&'a str>,
        traced: bool,
        body: List<'a>,
        arguments: Vec<&'a str>,
    },
}
#[derive(Debug, PartialEq, Eq)]
pub enum Iteration<'a> {
    Words {
        names: Vec<&'a str>,
        words: Option<Vec<&'a str>>,
    },
    Arithmetic([&'a str; 3]),
}
#[derive(Debug, PartialEq, Eq)]
pub struct CaseArm<'a> {
    pub patterns: Vec<std::borrow::Cow<'a, str>>,
    pub body: List<'a>,
    pub action: CaseAction,
}
#[derive(Debug, PartialEq, Eq)]
pub enum CaseAction {
    Stop,
    FallThrough,
    Retest,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Condition<'a> {
    Word(&'a str),
    Prefix {
        operator: &'a str,
        arguments: Vec<&'a str>,
    },
    Binary {
        left: &'a str,
        operator: &'a str,
        right: &'a str,
    },
    Not(Box<Self>),
    And(Vec<Self>),
    Or(Vec<Self>),
}
/// TODO(expansion): decode parameter flags and compile glob qualifiers from the raw word.
#[derive(Debug, PartialEq, Eq)]
pub enum Part<'a> {
    Word(&'a str),
    Precommand(&'a str),
    Assignment {
        name: &'a str,
        append: bool,
        value: Value<'a>,
    },
}
#[derive(Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Scalar(&'a str),
    Array(Vec<&'a str>),
}
#[derive(Debug, PartialEq, Eq)]
pub struct Redirect<'a> {
    pub fd: Option<&'a str>,
    pub operator: &'a str,
    pub target: &'a str,
    pub document: Option<usize>,
}

// Walk command bodies and conditions explicitly. Rust's default recursive
// drop glue for nested vectors can exceed the Windows main thread's stack.
impl Drop for Script<'_> {
    fn drop(&mut self) {
        let mut pending = vec![Subtree::List(std::mem::take(&mut self.list))];
        while let Some(subtree) = pending.pop() {
            match subtree {
                Subtree::List(list) => {
                    for item in list {
                        enqueue_children(item.first, &mut pending);
                        for (_, pipeline) in item.rest {
                            enqueue_children(pipeline, &mut pending);
                        }
                    }
                }
                Subtree::Timed(pipe) => enqueue_children(*pipe, &mut pending),
                Subtree::Conditions(terms) => {
                    for term in terms {
                        enqueue_condition(term, &mut pending);
                    }
                }
            }
        }
    }
}

enum Subtree<'a> {
    List(List<'a>),
    Timed(Box<Pipeline<'a>>),
    Conditions(Vec<Condition<'a>>),
}

fn enqueue_condition<'a>(mut condition: Condition<'a>, pending: &mut Vec<Subtree<'a>>) {
    while let Condition::Not(inner) = condition {
        condition = *inner;
    }
    if let Condition::And(terms) | Condition::Or(terms) = condition {
        pending.push(Subtree::Conditions(terms));
    }
}

fn enqueue_children<'a>(pipeline: Pipeline<'a>, pending: &mut Vec<Subtree<'a>>) {
    for command in pipeline.commands {
        match command.form {
            Form::If {
                branches,
                otherwise,
            } => {
                for (condition, body) in branches {
                    pending.push(Subtree::List(condition));
                    pending.push(Subtree::List(body));
                }
                pending.extend(otherwise.map(Subtree::List));
            }
            Form::While {
                condition, body, ..
            } => {
                pending.push(Subtree::List(condition));
                pending.push(Subtree::List(body));
            }
            Form::Repeat { body, .. }
            | Form::For { body, .. }
            | Form::Select { body, .. }
            | Form::Function { body, .. }
            | Form::Group(body)
            | Form::Subshell(body) => {
                pending.push(Subtree::List(body));
            }
            Form::Case { arms, .. } => {
                pending.extend(arms.into_iter().map(|arm| Subtree::List(arm.body)))
            }
            Form::Always { body, cleanup } => {
                pending.push(Subtree::List(body));
                pending.push(Subtree::List(cleanup));
            }
            Form::Time(Some(pipe)) => pending.push(Subtree::Timed(pipe)),
            Form::Test(condition) => enqueue_condition(condition, pending),
            Form::Time(None) | Form::Arithmetic(_) | Form::Simple(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MAX_NESTING, parse};

    fn pipeline(source: &str) -> Pipeline<'_> {
        let mut script = parse(source).unwrap();
        assert_eq!(script.list.len(), 1);
        let item = script.list.pop().unwrap();
        assert!(item.rest.is_empty());
        item.first
    }

    #[test]
    fn compound_commands_queue_each_owned_list() {
        let cases: &[(&str, &[&str])] = &[
            ("if a; then b; fi", &["a", "b"]),
            (
                "if x; then one; elif y; then two; else three; fi",
                &["x", "one", "y", "two", "three"],
            ),
            ("until ready; do wait; done", &["ready", "wait"]),
            ("repeat 3 tick", &["tick"]),
            ("for i in a b; do next; done", &["next"]),
            ("select j in x y; do choose; done", &["choose"]),
            ("f() { run; }", &["run"]),
            ("{ left; } | cat |& (right)", &["left", "right"]),
            ("{ work; } always { clean; }", &["work", "clean"]),
            (
                "case x in a) red ;& b) blue ;| *) green ;; esac",
                &["red", "blue", "green"],
            ),
        ];
        for &(source, expected) in cases {
            let mut pending = Vec::new();
            enqueue_children(pipeline(source), &mut pending);
            let mut sources = Vec::new();
            for subtree in pending {
                let Subtree::List(list) = subtree else {
                    panic!("expected a list for {source}");
                };
                assert_eq!(list.len(), 1, "{source}");
                sources.push(list[0].source);
            }
            assert_eq!(sources, expected, "{source}");
        }
    }

    #[test]
    fn time_queues_the_whole_pipeline_and_leaves_preserve_pending_work() {
        let mut pending = Vec::new();
        enqueue_children(pipeline("time read |& (write)"), &mut pending);
        for source in ["time", "echo hi", "((1 + 2))", "[[ -n x ]]"] {
            enqueue_children(pipeline(source), &mut pending);
        }
        let [Subtree::Timed(timed)] = pending.as_slice() else {
            panic!("expected just the timed pipeline");
        };
        assert_eq!(**timed, pipeline("read |& (write)"));
    }

    #[test]
    fn only_compound_conditions_queue_more_work() {
        let mut pending = Vec::new();
        enqueue_children(pipeline("[[ ! ! ( a && b ) ]]"), &mut pending);
        assert_eq!(pending.len(), 1);
        enqueue_children(pipeline("[[ ! x = y ]]"), &mut pending);
        assert_eq!(pending.len(), 1);
        enqueue_children(pipeline("[[ x || y || z ]]"), &mut pending);
        assert_eq!(pending.len(), 2);
    }

    #[test]
    fn empty_and_incomplete_trees_need_no_valid_pipe_or_document_indices() {
        drop(parse("").unwrap());
        let mut script = parse("cat <<EOF\nbody\nEOF\n").unwrap();
        script.documents.clear();
        let item = &mut script.list[0];
        item.pending_documents.push(usize::MAX);
        item.first.pipes.push(Pipe::Stdout);
        let mut empty = pipeline("unused");
        empty.commands.clear();
        item.rest.push((Logic::Or, empty));
        drop(script);
    }

    #[test]
    fn drop_handles_timed_groups_at_the_nesting_limit() {
        let depth = MAX_NESTING - 1;
        let source = format!(
            "time {}leaf{}",
            "{ try || ".repeat(depth),
            "; }".repeat(depth)
        );
        let script = parse(&source).unwrap();
        assert!(matches!(
            script.list[0].first.commands[0].form,
            Form::Time(Some(_))
        ));
        drop(script);
    }

    #[test]
    fn drop_handles_deep_conditions_in_a_following_pipeline() {
        // Public AST constructors can bypass the parser's nesting limit.
        let mut script = parse("first && second || [[ leaf ]]").unwrap();
        let mut condition = Condition::Word("leaf");
        for _ in 0..32_768 {
            condition = Condition::Or(vec![
                Condition::Word("left"),
                Condition::And(vec![
                    Condition::Not(Box::new(condition)),
                    Condition::Word("right"),
                ]),
            ]);
        }
        script.list[0].rest[1].1.commands[0].form = Form::Test(condition);
        drop(script);
    }
}
