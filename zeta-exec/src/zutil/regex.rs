// zregexparse grammar and matching semantics follow Src/Modules/zutil.c.
// Copyright (c) 1999 Sven Wischnowsky. See LICENSE.md.
use super::*;
use pattern::{End, Flags, Pattern, Subject};

enum Node<'a> {
    Branch(Vec<usize>),
    Action(&'a [u8], usize),
    Match {
        pattern: Option<Pattern>,
        look: Option<Pattern>,
        guard: Option<&'a [u8]>,
        fail: Option<&'a [u8]>,
        cut: u8,
        next: usize,
    },
    Accept,
}

struct Grammar<'a> {
    nodes: Vec<Node<'a>>,
    tokens: &'a [Vec<u8>],
}
impl<'a> Grammar<'a> {
    fn push(&mut self, node: Node<'a>) -> usize {
        let i = self.nodes.len();
        self.nodes.push(node);
        i
    }
    fn prefixed(&mut self, prefix: u8) -> Option<&'a [u8]> {
        let (word, tail) = self.tokens.split_first()?;
        let arg = word.strip_prefix(&[prefix])?;
        self.tokens = tail;
        Some(arg)
    }
    // Each fragment ends in an epsilon branch which its caller connects.
    fn parse(&mut self, depth: usize) -> Result<(usize, usize)> {
        if depth > 64 {
            return Err(Fault::error("regex nested too deeply"));
        }
        let start = self.push(Node::Branch(vec![]));
        let end = self.push(Node::Branch(vec![]));
        loop {
            let seq = self.push(Node::Branch(vec![]));
            if let Node::Branch(v) = &mut self.nodes[start] {
                v.push(seq);
            }
            let mut tail = seq;
            while let Some((token, rest)) = self.tokens.split_first() {
                if matches!(token.as_slice(), b"|" | b")") {
                    break;
                }
                self.tokens = rest;
                let (entry, exit) = if token == b"(" {
                    let sub = self.parse(depth + 1)?;
                    if self.prefixed(b')') != Some(&[][..]) {
                        return Err(Fault::error("missing ')'"));
                    }
                    sub
                } else if let Some(action) =
                    token.strip_prefix(b"{").and_then(|s| s.strip_suffix(b"}"))
                {
                    let exit = self.push(Node::Branch(vec![]));
                    (self.push(Node::Action(action, exit)), exit)
                } else {
                    let cut = *token.last().unwrap_or(&0);
                    let raw = if matches!(cut, b'+' | b'-') {
                        &token[..token.len() - 1]
                    } else {
                        token.as_slice()
                    };
                    let raw = raw
                        .strip_prefix(b"/")
                        .and_then(|s| s.strip_suffix(b"/"))
                        .ok_or_else(|| Fault::error("invalid regex element"))?;
                    let pat = |s: &[u8]| Pattern::compile(s, true, Flags::default());
                    let pattern = if raw == b"[]" { None } else { Some(pat(raw)?) };
                    let look = self
                        .prefixed(b'%')
                        .map(|s| {
                            pat(s
                                .strip_suffix(b"%")
                                .ok_or_else(|| Fault::error("invalid lookahead"))?)
                        })
                        .transpose()?;
                    let guard = self.prefixed(b'-');
                    let fail = self.prefixed(b':');
                    let exit = self.push(Node::Branch(vec![]));
                    (
                        self.push(Node::Match {
                            pattern,
                            look,
                            guard,
                            fail,
                            cut,
                            next: exit,
                        }),
                        exit,
                    )
                };
                let repeat = self.tokens.first().is_some_and(|a| a == b"#");
                if let Node::Branch(v) = &mut self.nodes[tail] {
                    v.push(entry);
                    if repeat {
                        v.push(exit);
                    }
                }
                if repeat {
                    if let Node::Branch(v) = &mut self.nodes[exit] {
                        v.push(entry);
                    }
                    while self.tokens.first().is_some_and(|a| a == b"#") {
                        self.tokens = &self.tokens[1..];
                    }
                }
                tail = exit;
            }
            if let Node::Branch(v) = &mut self.nodes[tail] {
                v.push(end);
            }
            if self.tokens.first().is_none_or(|t| t != b"|") {
                break;
            }
            self.tokens = &self.tokens[1..];
        }
        Ok((start, end))
    }
    fn frontier(&self, start: usize) -> Vec<(usize, Vec<&'a [u8]>)> {
        let mut stack = vec![(start, vec![])];
        let mut seen = HashSet::new();
        let mut out = vec![];
        while let Some((i, mut actions)) = stack.pop() {
            if !seen.insert(i) {
                continue;
            }
            match &self.nodes[i] {
                Node::Branch(to) => stack.extend(to.iter().rev().map(|&j| (j, actions.clone()))),
                Node::Action(a, next) => {
                    actions.push(*a);
                    stack.push((*next, actions));
                }
                _ => out.push((i, actions)),
            }
        }
        out
    }
}
impl Shell<'_> {
    pub(crate) fn zregexparse(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let comp = args.first().is_some_and(|v| v == b"-c");
        let [p1, p2, subject, tokens @ ..] = &args[usize::from(comp)..] else {
            return Err(Fault::error("not enough arguments"));
        };
        let mut grammar = Grammar {
            nodes: vec![],
            tokens,
        };
        let (mut state, end) = match grammar.parse(0) {
            Ok(s) if grammar.tokens.is_empty() => s,
            _ => return Ok(3),
        };
        grammar.nodes[end] = Node::Accept;
        let (p1, p2) = (text(p1)?, text(p2)?);
        let subject = Subject::new(subject);
        let mut pos = 0;
        for n in [p1, p2] {
            self.assign(n, Data::Scalar(b"0".into()), false, fds)?;
        }
        let mut failures = vec![];
        let mut empty = HashSet::new();
        let mut previous = None;
        loop {
            let frontier = grammar.frontier(state);
            // Completion actions belong to every alternative since the last
            // cut, including alternatives after the first successful match.
            failures.extend(
                frontier
                    .iter()
                    .filter_map(|(i, _)| match &grammar.nodes[*i] {
                        Node::Match { fail, .. } => *fail,
                        _ => None,
                    }),
            );
            let mut transition = None;
            let mut terminal = false;
            let mut accept = None;
            for (i, actions) in frontier {
                let Node::Match {
                    pattern,
                    look,
                    guard,
                    cut,
                    next,
                    ..
                } = &grammar.nodes[i]
                else {
                    accept = Some(actions);
                    continue;
                };
                terminal = true;
                let Some(pat) = pattern else {
                    continue;
                };
                let Some(len) = self.match_at(
                    pat,
                    &Subject::new(subject.slice(pos..subject.len())),
                    0,
                    End::Longest,
                    fds,
                )?
                else {
                    continue;
                };
                let after = pos + len;
                if let Some(look) = look
                    && self
                        .match_at(
                            look,
                            &Subject::new(subject.slice(after..subject.len())),
                            0,
                            End::Longest,
                            fds,
                        )?
                        .is_none()
                {
                    continue;
                }
                if len == 0 && !empty.insert(i) {
                    continue;
                }
                let value = subject.slice(pos..after).to_vec();
                self.assign("match", Data::Array(vec![value.clone()]), false, fds)?;
                if let Some(g) = guard
                    && self.evaluate(g, "zregexparse-guard", fds)? != 0
                {
                    continue;
                }
                if let Some(old) = previous {
                    self.assign("match", Data::Array(vec![old]), false, fds)?;
                }
                for a in actions {
                    self.evaluate(a, "zregexparse-action", fds)?;
                }
                self.assign("match", Data::Array(vec![value.clone()]), false, fds)?;
                previous = Some(value);
                if len > 0 {
                    empty.clear();
                }
                pos = after;
                self.assign(p2, Data::Scalar(pos.to_string().into_bytes()), false, fds)?;
                if *cut == b'-' || *cut == b'/' && len > 0 {
                    failures.clear();
                    self.assign(p1, Data::Scalar(pos.to_string().into_bytes()), false, fds)?;
                }
                transition = Some(*next);
                break;
            }
            if let Some(next) = transition {
                state = next;
                continue;
            }
            if !comp
                && pos == subject.len()
                && let Some(actions) = accept
            {
                for a in actions {
                    self.evaluate(a, "zregexparse-action", fds)?;
                }
                return Ok(0);
            }
            for f in failures {
                self.evaluate(f, "zregexparse-action", fds)?;
            }
            return Ok(if terminal { 1 } else { 2 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(items: &[&str]) -> Vec<Vec<u8>> {
        items.iter().map(|t| t.as_bytes().to_vec()).collect()
    }

    fn grammar<'a>(tokens: &'a [Vec<u8>]) -> Grammar<'a> {
        Grammar {
            nodes: vec![],
            tokens,
        }
    }

    fn parse_ok(owned: &[Vec<u8>]) -> (Grammar<'_>, usize, usize) {
        let mut g = grammar(owned);
        let (start, end) = g.parse(0).expect("parse should succeed");
        assert!(g.tokens.is_empty(), "all tokens should be consumed");
        (g, start, end)
    }

    fn node_kind(g: &Grammar<'_>, i: usize) -> &'static str {
        match &g.nodes[i] {
            Node::Branch(_) => "branch",
            Node::Action(..) => "action",
            Node::Match { .. } => "match",
            Node::Accept => "accept",
        }
    }

    fn first_match<'a>(g: &'a Grammar<'a>) -> &'a Node<'a> {
        g.nodes
            .iter()
            .find(|n| matches!(n, Node::Match { .. }))
            .expect("a Match node should exist")
    }

    fn match_index(g: &Grammar<'_>) -> usize {
        g.nodes
            .iter()
            .position(|n| matches!(n, Node::Match { .. }))
            .expect("a Match node should exist")
    }

    #[test]
    fn parse_single_match() {
        let owned = toks(&["/abc/"]);
        let (g, start, end) = parse_ok(&owned);
        assert_eq!(node_kind(&g, start), "branch");
        assert_eq!(node_kind(&g, end), "branch");
        assert!(matches!(
            first_match(&g),
            Node::Match {
                pattern: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn parse_alternation_has_two_sequences() {
        let owned = toks(&["/a/", "|", "/b/"]);
        let (g, start, _end) = parse_ok(&owned);
        let Node::Branch(seqs) = &g.nodes[start] else {
            panic!("start must be a Branch");
        };
        assert_eq!(seqs.len(), 2);
    }

    #[test]
    fn parse_group_inlines_subgrammar() {
        let owned = toks(&["(", "/a/", ")"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(matches!(
            first_match(&g),
            Node::Match {
                pattern: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn parse_missing_close_paren_is_an_error() {
        let owned = toks(&["(", "/a/"]);
        let mut g = grammar(&owned);
        let e = g.parse(0).expect_err("missing ')' must fail");
        assert!(e.message.contains("missing ')'"));
    }

    #[test]
    fn parse_depth_limit_rejects_65_nesting() {
        let owned = toks(&["("; 65]);
        let mut g = grammar(&owned);
        let e = g.parse(0).expect_err("65 levels must fail");
        assert!(e.message.contains("nested too deeply"));
    }

    #[test]
    fn parse_action_node() {
        let owned = toks(&["{echo hi}"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(
            g.nodes
                .iter()
                .any(|n| matches!(n, Node::Action(a, _) if *a == b"echo hi")),
            "the action body must be stored verbatim"
        );
    }

    #[test]
    fn parse_invalid_element_needs_slashes() {
        let owned = toks(&["abc"]);
        let mut g = grammar(&owned);
        let e = g.parse(0).expect_err("unslashed element must fail");
        assert!(e.message.contains("invalid regex element"));
    }

    #[test]
    fn parse_empty_bracket_has_no_pattern() {
        let owned = toks(&["/[]/"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(matches!(first_match(&g), Node::Match { pattern: None, .. }));
    }

    #[test]
    fn parse_lookahead_compiled() {
        let owned = toks(&["/a/", "%b%"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(matches!(
            first_match(&g),
            Node::Match { look: Some(_), .. }
        ));
    }

    #[test]
    fn parse_lookahead_missing_trailing_percent_is_an_error() {
        let owned = toks(&["/a/", "%b"]);
        let mut g = grammar(&owned);
        let e = g.parse(0).expect_err("lookahead must close with %");
        assert!(e.message.contains("invalid lookahead"));
    }

    #[test]
    fn parse_guard_and_fail_after_element() {
        let owned = toks(&["/a/", "-g", ":f"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(matches!(
            first_match(&g),
            Node::Match {
                guard: Some(guard),
                fail: Some(fail),
                ..
            } if *guard == b"g" && *fail == b"f"
        ));
    }

    #[test]
    fn parse_cut_suffixes_stripped_and_recorded() {
        let owned = toks(&["/a/+"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(matches!(first_match(&g), Node::Match { cut: b'+', .. }));
        let owned = toks(&["/b/-"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(matches!(first_match(&g), Node::Match { cut: b'-', .. }));
        let owned = toks(&["/c/"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert!(matches!(first_match(&g), Node::Match { cut: b'/', .. }));
    }

    #[test]
    fn parse_repeat_links_exit_back_to_entry() {
        let owned = toks(&["/a/", "#"]);
        let (g, _start, end) = parse_ok(&owned);
        let entry = match_index(&g);
        let Node::Match { next, .. } = first_match(&g) else {
            panic!("expected a Match");
        };
        assert!(
            matches!(&g.nodes[*next], Node::Branch(v) if v == &vec![entry, end]),
            "the repeat exit must branch back to the element entry before the end"
        );
    }

    #[test]
    fn parse_extra_repeats_consumed() {
        let owned = toks(&["/a/", "#", "#", "#"]);
        let (g, _start, _end) = parse_ok(&owned);
        assert_eq!(g.nodes.len(), 5);
    }

    #[test]
    fn parse_empty_tokens_yields_empty_alternation() {
        let owned: Vec<Vec<u8>> = vec![];
        let (g, start, end) = parse_ok(&owned);
        let Node::Branch(seqs) = &g.nodes[start] else {
            panic!("start must be a Branch");
        };
        assert_eq!(seqs.len(), 1);
        let Node::Branch(v) = &g.nodes[seqs[0]] else {
            panic!("sequence must be a Branch");
        };
        assert_eq!(v, &vec![end]);
    }

    #[test]
    fn parse_trailing_alternation_marker_is_empty_second_branch() {
        let owned = toks(&["/a/", "|"]);
        let (g, start, _end) = parse_ok(&owned);
        let Node::Branch(seqs) = &g.nodes[start] else {
            panic!("start must be a Branch");
        };
        assert_eq!(seqs.len(), 2);
    }

    #[test]
    fn prefixed_consumes_and_strips_on_match() {
        let owned = toks(&["-guard", "rest"]);
        let mut g = grammar(&owned);
        assert_eq!(g.prefixed(b'-'), Some(&b"guard"[..]));
        assert_eq!(g.tokens.len(), 1);
    }

    #[test]
    fn prefixed_leaves_tokens_on_mismatch() {
        let owned = toks(&["x"]);
        let mut g = grammar(&owned);
        assert_eq!(g.prefixed(b'-'), None);
        assert_eq!(g.tokens.len(), 1);
    }

    #[test]
    fn prefixed_on_empty_tokens() {
        let owned: Vec<Vec<u8>> = vec![];
        let mut g = grammar(&owned);
        assert_eq!(g.prefixed(b'%'), None);
    }

    #[test]
    fn frontier_stops_at_match_and_accept_is_reachable_from_exit() {
        let owned = toks(&["/a/"]);
        let (mut g, start, end) = parse_ok(&owned);
        g.nodes[end] = Node::Accept;
        let out = g.frontier(start);
        assert_eq!(out.len(), 1);
        let Node::Match { next, .. } = &g.nodes[out[0].0] else {
            panic!("frontier must stop at the Match");
        };
        assert!(out[0].1.is_empty());
        let after = g.frontier(*next);
        assert!(
            after.iter().any(|(i, _)| *i == end),
            "the Accept node must be reachable from the element exit"
        );
    }

    #[test]
    fn frontier_accumulates_actions_along_a_sequence() {
        let owned = toks(&["{a}", "{b}"]);
        let (mut g, start, end) = parse_ok(&owned);
        g.nodes[end] = Node::Accept;
        let out = g.frontier(start);
        assert!(
            out.iter().any(|(i, a)| *i == end && a.len() == 2),
            "both actions must accumulate in order: {out:?}"
        );
    }

    #[test]
    fn frontier_dedupes_reachable_nodes() {
        let owned = toks(&["(", "/a/", ")", "|", "/a/"]);
        let (mut g, start, end) = parse_ok(&owned);
        g.nodes[end] = Node::Accept;
        let out = g.frontier(start);
        let mut seen = HashSet::new();
        for (i, _) in &out {
            assert!(seen.insert(i), "each node index must appear once");
        }
    }

    #[test]
    fn zregexparse_matches_and_assigns_positions() {
        let dir = tempfile::tempdir().unwrap();
        let state = new_runtime("zsh", dir.path().into(), &[]);
        let (status, out, err) = crate::tests::eval_in(
            "zregexparse p1 p2 hell /hell/ && print $p1 $p2 $match[1]",
            state,
        );
        assert_eq!(err, "");
        assert_eq!(status.last, 0);
        assert_eq!(out, "4 4 hell\n");
    }
}
